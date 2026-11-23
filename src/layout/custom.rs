//! css-layout-api-1 §4 layout of a `layout()` box with a registered
//! layout definition (`dom/layout_worklet.rs`).
//!
//! The block pass (`block::layout_block_pass`) hands a `layout(<name>)`
//! box here once its own geometry is resolved. When the document has a
//! definition for the name and a host to run it, the host runs the
//! definition's `layout()` callback synchronously; each
//! `layoutNextFragment()` lays the child out through the engine's own
//! `layout_box`. The children are then moved to the callback's offsets (the
//! same subtree shift flex and grid use) and the box takes the block size
//! the callback gave (§4.1 "block-like" sizing). Without a definition, or
//! when the callback fails, `layout_custom` returns `None` and the block
//! pass lays the box out as a flow root (§6.2.2 "fall back to flow
//! layout").
//!
//! Cost on pages without `layout()`: one check of `RareStyle::layout_name`
//! in the block pass; everything here is out of line.
//!
//! The registry reaches the layout code through a thread-local slot set for
//! the duration of a document's geometry pass (`enter`); the host may
//! re-enter it for nested `layout()` boxes.

use super::{Constraints, LayoutEngine, ResolvedBox};
use crate::dom::layout_worklet::{
    ActiveLayoutWorklets, ChildConstraints, FragmentInfo, FragmentResult, IntrinsicSizesResult,
    LayoutCall, LayoutConstraints, LayoutDefinition, LayoutEdges, LayoutSizing,
};
use crate::types::*;
use std::cell::RefCell;
use std::rc::Rc;

thread_local! {
    static ACTIVE: RefCell<Option<Rc<ActiveLayoutWorklets>>> = const { RefCell::new(None) };
}

/// Restores the previous document's layout worklets when a geometry pass
/// ends (a nested document's pass runs inside its parent's).
pub(crate) struct ActiveScope(Option<Option<Rc<ActiveLayoutWorklets>>>);

impl Drop for ActiveScope {
    fn drop(&mut self) {
        if let Some(previous) = self.0.take() {
            ACTIVE.with(|slot| *slot.borrow_mut() = previous);
        }
    }
}

/// Make `doc`'s layout worklets visible to the layout code until the scope
/// ends. A document without any leaves the slot untouched when it is
/// already empty (the common case costs one thread-local read).
pub(crate) fn enter(doc: &Document) -> ActiveScope {
    let active = doc.worklets.as_ref().and_then(|_| doc.active_layout_worklets()).map(Rc::new);
    if active.is_none() && ACTIVE.with(|slot| slot.borrow().is_none()) {
        return ActiveScope(None);
    }
    ActiveScope(Some(ACTIVE.with(|slot| std::mem::replace(&mut *slot.borrow_mut(), active))))
}

fn active() -> Option<Rc<ActiveLayoutWorklets>> {
    ACTIVE.with(|slot| slot.borrow().clone())
}

/// The box's `layout()` name, if it has one.
#[inline]
pub(crate) fn layout_name(node: &WebCore) -> u32 {
    node.style.rare.as_deref().map_or(0, |rare| rare.layout_name)
}

/// Whether `node` is a `layout()` box with a registered definition and a
/// host to run it (its children are laid out here, not by the flow).
#[inline(never)]
pub(crate) fn is_registered(node: &WebCore) -> bool {
    let name = layout_name(node);
    name != 0 && definition_for(name).is_some()
}

fn definition_for(name: u32) -> Option<(Rc<ActiveLayoutWorklets>, usize)> {
    let active = active()?;
    active.registry.host.as_ref()?;
    let name = crate::css::layout_function::name(name)?;
    let index = active.registry.definitions.iter().position(|definition| *definition.name == *name)?;
    Some((active, index))
}

/// The block pass's resolved geometry of the `layout()` box.
pub(crate) struct PassGeometry {
    pub containing_w: f32,
    pub content_x: f32,
    pub content_y: f32,
    pub content_w: f32,
    pub child_content_w: f32,
    pub left_gutter: f32,
    pub margin_left: f32,
    pub margin_right: f32,
    pub preferred_h: Option<f32>,
}

/// Is the container's inline axis vertical?
fn vertical(mode: WritingMode) -> bool { mode != WritingMode::HorizontalTB }

/// The physical layout of one fragment: its child and the constraints it
/// was laid out with.
struct FragmentRecord {
    child: usize,
    constraints: Constraints,
    /// The physical axes (width, height) with a fixed size.
    exact: [bool; 2],
}

/// Lays a child out. A fixed size (§6.2.1 `fixedInlineSize`,
/// `fixedBlockSize`) is the child's used size: its min/max on that axis do
/// not apply (WPT `child-constraints/fixed-inline-size`: `max-width: 5px`
/// with `fixedInlineSize: 10` is 10px). The engine clamps forced sizes as
/// flex and grid need, so the child is laid out with those limits reset and
/// its computed style is restored after.
fn lay_out_child(engine: &LayoutEngine, child: &mut WebCore, constraints: &Constraints, exact: [bool; 2]) {
    let limits = &child.style.box_;
    let limited = (exact[0] && !(matches!(limits.min_width, CssLength::Auto) && matches!(limits.max_width, CssLength::None)))
        || (exact[1] && !(matches!(limits.min_height, CssLength::Auto) && matches!(limits.max_height, CssLength::None)));
    if !limited {
        engine.layout_box(child, constraints);
        return;
    }
    let computed = child.style.clone();
    let style = std::sync::Arc::make_mut(&mut child.style);
    if exact[0] {
        style.box_.min_width = CssLength::Auto;
        style.box_.max_width = CssLength::None;
    }
    if exact[1] {
        style.box_.min_height = CssLength::Auto;
        style.box_.max_height = CssLength::None;
    }
    engine.layout_box(child, constraints);
    child.style = computed;
}

/// The engine side of one callback invocation.
struct Call<'a> {
    engine: &'a LayoutEngine,
    node: &'a mut WebCore,
    /// Indices of the `LayoutChild`ren in `effective_children`.
    children: Vec<usize>,
    definition: &'a LayoutDefinition,
    active: &'a ActiveLayoutWorklets,
    constraints: LayoutConstraints,
    edges: LayoutEdges,
    mode: WritingMode,
    /// Where children are laid out before the callback places them.
    origin: (f32, f32),
    font_px: f32,
    root_font_px: f32,
    fragments: Vec<FragmentRecord>,
    /// The fragment each child was last laid out as.
    current: Vec<Option<u32>>,
    /// `intrinsicSizes()` may not lay children out.
    allow_layout: bool,
    /// The box's definite content height, against which the children's
    /// percentage heights resolve when their intrinsic sizes are measured
    /// (a `height: 100%` canvas's width follows its ratio; WPT
    /// `intrinsic-sizes/child-replaced-percentage-*`).
    height_basis: Option<f32>,
}

impl Call<'_> {
    fn child(&mut self, index: usize) -> &mut WebCore {
        let at = self.children[index];
        &mut self.node.effective_children_mut()[at]
    }

    fn child_constraints(&mut self, index: usize, options: &ChildConstraints) -> (Constraints, [bool; 2]) {
        // §6.2.1 "translate a LayoutConstraintsOptions to internal
        // constraints": non-positive available sizes are zero; a missing
        // percentage basis is the available size when positive. A block
        // basis that is neither stays indefinite (WPT
        // `child-constraints/percentage-size-invalid`).
        let positive = |value: Option<f32>| value.filter(|value| *value > 0.0 && value.is_finite());
        let available_inline = positive(options.available_inline_size).unwrap_or(0.0);
        let available_block = positive(options.available_block_size).unwrap_or(0.0);
        let percentage_inline = positive(options.percentage_inline_size).unwrap_or(available_inline);
        let percentage_block = positive(options.percentage_block_size)
            .or((available_block > 0.0).then_some(available_block));
        let fixed = |value: Option<f32>| value.filter(|value| value.is_finite()).map(|value| value.max(0.0));
        let (fixed_inline, fixed_block) = (fixed(options.fixed_inline_size), fixed(options.fixed_block_size));
        // Sizes are in the container's writing mode.
        let (available_x, available_y, percentage_x, percentage_y, fixed_x, fixed_y) = if vertical(self.mode) {
            (available_block, available_inline, percentage_block, Some(percentage_inline), fixed_block, fixed_inline)
        } else {
            (available_inline, available_block, Some(percentage_inline), percentage_block, fixed_inline, fixed_block)
        };
        let (font_px, root_font_px, origin, engine, mode) = (self.font_px, self.root_font_px, self.origin, self.engine, self.mode);
        let child = self.child(index);
        // The engine resolves percentage widths against the containing
        // width, which is the available width otherwise: a child with a
        // percentage width, min-width or max-width gets the percentage
        // basis (an auto width is then fit-content or content-sized
        // anyway; WPT `child-constraints/percentage-size-*`).
        let limits = &child.style.box_;
        let containing_w = if limits.width.has_percentage() || limits.min_width.has_percentage()
            || limits.max_width.has_percentage()
        { percentage_x.unwrap_or(available_x) } else { available_x };
        let mut constraints = Constraints::new(containing_w, origin.0, origin.1, font_px, root_font_px);
        constraints.available_height = percentage_y;
        if child.style.text.writing_mode != WritingMode::HorizontalTB {
            constraints.orthogonal_inline_limit = Some(available_y);
        }
        constraints.force_independent_formatting_context = true;
        if fixed_x.is_some() || fixed_y.is_some() {
            let child_font = child.style.font_size_px(font_px, root_font_px);
            let edges = engine.res_box(&child.style, child_font, containing_w, root_font_px);
            constraints.forced_width = fixed_x.map(|width| (width - edges.inner_h_space()).max(0.0));
            constraints.forced_height = fixed_y.map(|height| (height - edges.inner_v_space()).max(0.0));
        }
        // An auto inline size shrinks to fit the available space on the
        // child's inline axis (WPT `child-constraints/available-inline-size-htb-htb`:
        // one 10px inline-block makes a 10px child; min/max-width still
        // clamp it). For a horizontal child of a vertical box that space is
        // the available block size (`available-block-size-vrl-htb`).
        if fixed_x.is_none() && !vertical(child.style.text.writing_mode) && child.style.box_.width.is_auto() {
            let child_font = child.style.font_size_px(font_px, root_font_px);
            let edges = engine.res_box(&child.style, child_font, containing_w, root_font_px);
            let outside = edges.inner_h_space() + edges.margin_left + edges.margin_right;
            let sizes = engine.intrinsic_sizes(child, font_px, root_font_px);
            let fit = sizes.max_content.min((available_x - outside).max(sizes.min_content));
            constraints.forced_width = Some(fit.max(0.0));
        }
        (constraints, [fixed_x.is_some(), fixed_y.is_some()])
    }

    fn lay_out(&mut self, index: usize, constraints: &Constraints, exact: [bool; 2]) -> (f32, f32) {
        let engine = self.engine;
        let child = self.child(index);
        child.layout.layout_dirty = true;
        lay_out_child(engine, child, constraints, exact);
        let border = child.layout.border_rect;
        if vertical(self.mode) { (border.h, border.w) } else { (border.w, border.h) }
    }

    fn style_values(&self, style: &ComputedStyle, vars: &ComputedStyle, properties: &[String])
        -> Vec<(String, Vec<crate::css::ReifiedValue>)> {
        let font_px = style.font_size_px(self.font_px, self.root_font_px);
        properties.iter().map(|property| {
            let value = if property.starts_with("--") {
                vars.custom_props.get(property).map_or_else(String::new, |value| value.trim().to_string())
            } else {
                crate::dom::computed_style::computed_property_value(style, property,
                    crate::dom::computed_style::ComputedPropertyContext {
                        font_px, root_font_px: self.root_font_px,
                        viewport_w: self.engine.viewport_w, viewport_h: self.engine.viewport_h, base_url: None,
                    }).unwrap_or_default()
            };
            let values = match self.active.registrations.get(property) {
                Some(registration) => registration.reify(&value),
                None => crate::css::reify_unregistered(property, &value),
            };
            (property.clone(), values)
        }).collect()
    }
}

impl LayoutCall for Call<'_> {
    fn constraints(&self) -> LayoutConstraints { self.constraints }

    fn edges(&self) -> LayoutEdges { self.edges }

    fn child_count(&self) -> usize { self.children.len() }

    fn node_id(&self) -> u32 { self.node.node_id }

    fn child_node_id(&self, child: usize) -> u32 {
        self.children.get(child).map_or(0, |&at| self.node.effective_children()[at].node_id)
    }

    fn style_map(&self, child: Option<usize>) -> Vec<(String, Vec<crate::css::ReifiedValue>)> {
        match child {
            None => self.style_values(&self.node.style, &self.node.style, &self.definition.input_properties),
            Some(index) => match self.children.get(index) {
                Some(&at) => {
                    let child = &self.node.effective_children()[at];
                    let vars = if child.is_text_node() { &self.node.style } else { &child.style };
                    self.style_values(&child.style, vars, &self.definition.child_input_properties)
                }
                None => Vec::new(),
            },
        }
    }

    fn layout_child(&mut self, child: usize, options: &ChildConstraints) -> Result<FragmentInfo, ()> {
        if !self.allow_layout || child >= self.children.len() { return Err(()); }
        let (constraints, exact) = self.child_constraints(child, options);
        let (inline_size, block_size) = self.lay_out(child, &constraints, exact);
        let id = self.fragments.len() as u32;
        self.fragments.push(FragmentRecord { child, constraints, exact });
        self.current[child] = Some(id);
        // The child's first baseline, in a horizontal box only: a vertical
        // box's baselines run along x, which the engine's baseline query
        // does not give.
        let baseline = if vertical(self.mode) || vertical(self.child(child).style.text.writing_mode) { None } else {
            let child = self.child(child);
            super::flex::first_baseline_offset(child)
                .map(|offset| offset + child.layout.margin_rect.y - child.layout.border_rect.y)
        };
        Ok(FragmentInfo { id, inline_size, block_size, baseline })
    }

    fn child_intrinsic_sizes(&mut self, child: usize) -> Result<IntrinsicSizesResult, ()> {
        if child >= self.children.len() { return Err(()); }
        let (engine, font_px, root_font_px, mode) = (self.engine, self.font_px, self.root_font_px, self.mode);
        let basis = super::IntrinsicHeightBasis { containing: self.height_basis, forced_content: None };
        let child = self.child(child);
        if vertical(mode) != vertical(child.style.text.writing_mode) {
            // An orthogonal child's inline contribution is its block size
            // at its own available inline size (css-writing-modes-4 §7.3).
            let mut probe = child.clone();
            probe.layout.layout_dirty = true;
            let constraints = Constraints::new(engine.viewport_w, 0.0, 0.0, font_px, root_font_px);
            engine.layout_box(&mut probe, &constraints);
            let size = if vertical(mode) { probe.layout.border_rect.h } else { probe.layout.border_rect.w };
            return Ok(IntrinsicSizesResult { min_content_size: size, max_content_size: size });
        }
        let sizes = super::IntrinsicSizes {
            min_content: engine.min_content_width_inner(child, font_px, root_font_px, true, None, basis),
            max_content: engine.max_content_width_inner(child, font_px, root_font_px, true, None, basis),
        };
        let child_font = child.style.font_size_px(font_px, root_font_px);
        let edges = engine.res_box(&child.style, child_font, 0.0, root_font_px);
        let margins = if vertical(mode) { edges.margin_top + edges.margin_bottom }
            else { edges.margin_left + edges.margin_right };
        Ok(IntrinsicSizesResult {
            min_content_size: sizes.min_content + margins,
            max_content_size: sizes.max_content + margins,
        })
    }
}

/// css-layout-api-1 §3.1: the box's children were blockified by the
/// cascade (`blockify_for_parent`); each contiguous text sequence becomes
/// one anonymous block child, through the same path flex items take
/// (`flex::wrap_contiguous_text_runs`, unwrapped again on the next pass).
/// The anonymous boxes inherit the container's custom properties, which
/// `childInputProperties` read (WPT `layout-child/text-01`); a bare text
/// child, which stands for its own anonymous box, reads the container's
/// (`Call::style_map`).
fn wrap_text_children(node: &mut WebCore) {
    super::block::unwrap_anonymous_children(node);
    super::flex::wrap_contiguous_text_runs(node);
    let vars = node.style.custom_props.clone();
    for child in node.effective_children_mut().iter_mut().filter(|child| child.tag == "anonymous-block") {
        if !std::sync::Arc::ptr_eq(&child.style.custom_props, &vars) {
            std::sync::Arc::make_mut(&mut child.style).custom_props = vars.clone();
        }
    }
}

/// A text child that generates no box: white space only (as for flex
/// items, css-flexbox-1 §4).
fn is_blank_text(child: &WebCore) -> bool {
    child.is_text_node() && child.text.chars().all(|c| c.is_ascii_whitespace())
}

/// The `LayoutChild`ren: in-flow children, in tree order (§3.3:
/// out-of-flow children are not `LayoutChild`ren); text sequences are
/// anonymous block children (`wrap_text_children`).
fn layout_children(node: &WebCore) -> Vec<usize> {
    node.effective_children().iter().enumerate().filter(|(_, child)| !is_blank_text(child)
        && child.tag != "#comment"
        && !matches!(child.used_display(), Display::None | Display::Contents)
        && !matches!(child.style.box_.position, Position::Absolute | Position::Fixed))
        .map(|(index, _)| index).collect()
}

/// The box's logical edges: border + scrollbar + padding (§6.4).
fn logical_edges(engine: &LayoutEngine, node: &WebCore, rbox: &ResolvedBox, auto_bar: bool) -> (LayoutEdges, [f32; 4]) {
    let (left_bar, right_bar) = super::vertical_scrollbar_gutters(engine, node, auto_bar);
    let bottom_bar = if node.used_overflow().0 == Overflow::Scroll && !engine.uses_viewport_scrollbar(node) {
        node.style.scrollbar_width_px()
    } else { 0.0 };
    // Physical top, right, bottom, left.
    let physical = [
        rbox.border_top + rbox.padding_top,
        rbox.border_right + rbox.padding_right + right_bar,
        rbox.border_bottom + rbox.padding_bottom + bottom_bar,
        rbox.border_left + rbox.padding_left + left_bar,
    ];
    let [top, right, bottom, left] = physical;
    let mode = node.style.text.writing_mode;
    let rtl = node.style.text.direction == Direction::RTL;
    let edges = match mode {
        WritingMode::HorizontalTB => {
            let (start, end) = if rtl { (right, left) } else { (left, right) };
            LayoutEdges { inline_start: start, inline_end: end, block_start: top, block_end: bottom }
        }
        _ => {
            let (block_start, block_end) = if matches!(mode, WritingMode::VerticalRL | WritingMode::SidewaysRL) {
                (right, left)
            } else { (left, right) };
            // sideways-lr's inline axis runs bottom to top.
            let bottom_up = rtl != (mode == WritingMode::SidewaysLR);
            let (inline_start, inline_end) = if bottom_up { (bottom, top) } else { (top, bottom) };
            LayoutEdges { inline_start, inline_end, block_start, block_end }
        }
    };
    (edges, physical)
}

/// The content-box `min-width`/`max-width` of a box whose block axis is
/// physical width.
fn content_width_limits(engine: &LayoutEngine, node: &WebCore, rbox: &ResolvedBox, containing_w: f32,
    font_px: f32, root_font_px: f32) -> (f32, f32) {
    let extra = if node.style.box_.box_sizing == BoxSizing::BorderBox { rbox.inner_h_space() } else { 0.0 };
    let resolve = |length: &CssLength, fallback: f32| {
        if length.is_auto() || length.is_none() || length.intrinsic().is_some() { fallback }
        else { (engine.res_len(length, font_px, containing_w, root_font_px) - extra).max(0.0) }
    };
    let minimum = resolve(&node.style.box_.min_width, 0.0);
    (minimum, resolve(&node.style.box_.max_width, f32::INFINITY).max(minimum))
}

/// Whether the box's intrinsic-sizes callback failed, so that it lays out
/// as a flow box (§6.1.2). The failure is kept across passes, because a
/// later pass may reuse the intrinsic sizes it produced without calling
/// back; it holds while those sizes are valid: it was found in this pass,
/// or the box's intrinsic sizes are clean. A box whose sizes were
/// invalidated and not asked for again drops the stale failure.
fn intrinsic_failed(active: &ActiveLayoutWorklets, node: &WebCore) -> bool {
    if !active.failed_intrinsic.borrow().contains(&node.node_id) { return false; }
    if active.intrinsic_checked.borrow().contains(&node.node_id) || !node.layout.intrinsic_dirty { return true; }
    active.failed_intrinsic.borrow_mut().remove(&node.node_id);
    false
}

/// Lay out a `layout()` box through its definition: `None` when it has
/// none (or no host), or when the callback failed — the box is then laid
/// out as a flow root.
#[inline(never)]
pub(crate) fn layout_custom(engine: &LayoutEngine, node: &mut WebCore, rbox: &ResolvedBox, c: &Constraints,
    geometry: PassGeometry) -> Option<f32> {
    let active = active()?;
    active.baselines.borrow_mut().remove(&node.node_id);
    let (height, baseline) = layout_custom_inner(engine, node, rbox, c, geometry)?;
    active.baselines.borrow_mut().insert(node.node_id, baseline);
    Some(height)
}

/// The first baseline of a `layout()` box its callback laid out, as an
/// offset from its margin-box top: `Some(None)` when the callback gave
/// none, `None` when no callback laid it out (css-layout-api-1 §6.2.2
/// `baseline`; WPT `baseline/child-baseline`, `flex-baseline`).
pub(crate) fn callback_baseline(node: &WebCore) -> Option<Option<f32>> {
    let active = active()?;
    let baseline = *active.baselines.borrow().get(&node.node_id)?;
    Some(baseline.map(|baseline| baseline + node.layout.border_rect.y - node.layout.margin_rect.y))
}

fn layout_custom_inner(engine: &LayoutEngine, node: &mut WebCore, rbox: &ResolvedBox, c: &Constraints,
    geometry: PassGeometry) -> Option<(f32, Option<f32>)> {
    let (active, index) = definition_for(layout_name(node))?;
    if intrinsic_failed(&active, node) { return None; }
    let definition = &active.registry.definitions[index];
    let host = active.registry.host.clone()?;
    let font_px = c.parent_font_px;
    let root_font_px = c.root_font_px;
    let mode = node.style.text.writing_mode;
    // The block pass's vertical scrollbar, `overflow: auto`'s included (WPT
    // `edges/all`: `overflow-x: scroll` makes `overflow-y` auto, whose bar
    // shows); the content width holds it (`content_w - child_content_w`).
    let bars_h = (geometry.content_w - geometry.child_content_w).max(0.0);
    let (edges, physical) = logical_edges(engine, node, rbox, bars_h > 0.0);
    let edges_v = physical[0] + physical[2];
    let (min_h, max_h) = engine.resolved_content_height_limits(&node.style, rbox, c.available_height, font_px,
        root_font_px);
    let (min_w, max_w) = content_width_limits(engine, node, rbox, geometry.containing_w, font_px, root_font_px);
    // §4.1 "block-like" sizing: the fixed sizes are the border-box sizes
    // a block container would have; the block size only when definite.
    let (fixed_inline, fixed_block) = if vertical(mode) {
        // An auto height is fit-content against the orthogonal flow's
        // limit (css-writing-modes-4 §7.3: the containing block's height
        // when definite, as an abspos box's always is, else the initial
        // containing block's), from the `intrinsicSizes()` callback (WPT
        // `constraints/fixed-block-size-block-none-vrl`,
        // `intrinsic-sizes/absolute`, `floats`).
        let inline = match geometry.preferred_h {
            Some(height) => height.clamp(min_h, max_h),
            None => {
                let limit = (c.orthogonal_inline_limit.or(c.available_height).unwrap_or(engine.viewport_h)
                    - rbox.margin_top - rbox.margin_bottom - rbox.inner_v_space()).max(0.0);
                vertical_auto_inline_size(engine, node, rbox, font_px, root_font_px, limit)?
                    .clamp(min_h, max_h).max(0.0)
            }
        };
        let block = rbox.content_width.map(|width| width.clamp(min_w, max_w) + rbox.inner_h_space());
        (inline + rbox.inner_v_space(), block)
    } else {
        // A height that is fixed but not definite is no `fixedBlockSize`:
        // a flexed column item's in a column of indefinite height, or a
        // stretched row item's in a row of indefinite height (css-flexbox-1
        // §9.8 rule 1; WPT `constraints/fixed-block-size-flex-none`,
        // `-flex-column-none`; Chrome agrees).
        // A row item that flex re-lays "stretched" to the size it already
        // had, in a row of indefinite height, keeps the null of its
        // hypothetical pass (`LayoutEngine::indefinite_stretch_scope`;
        // Chrome does not redo that layout). A stretch that changes the size
        // is definite (css-flexbox-1 §9.4 step 11), as is a column item's
        // definite flex basis (WPT `-flex-column-basis` expects 60).
        let indefinite = c.forced_height_indefinite || engine.is_indefinite_stretch_item(node);
        let block = geometry.preferred_h.filter(|_| !indefinite)
            .map(|height| height.clamp(min_h, max_h) + rbox.inner_v_space());
        (geometry.content_w + rbox.inner_h_space(), block)
    };
    let constraints = LayoutConstraints {
        available_inline_size: fixed_inline,
        available_block_size: fixed_block.unwrap_or(0.0),
        fixed_inline_size: Some(fixed_inline),
        fixed_block_size: fixed_block,
        percentage_inline_size: fixed_inline,
        percentage_block_size: fixed_block.unwrap_or(0.0),
    };
    wrap_text_children(node);
    let children = layout_children(node);
    let child_count = children.len();
    let mut call = Call {
        engine, node: &mut *node, children, definition, active: &active, constraints, edges, mode,
        origin: (geometry.content_x, geometry.content_y), font_px, root_font_px,
        fragments: Vec::new(), current: vec![None; child_count], allow_layout: true,
        height_basis: if vertical(mode) { None } else { geometry.preferred_h },
    };
    let result = host.layout(definition, &mut call);
    let Call { fragments, mut current, children, .. } = call;
    // §6.2.2: every child fragment must come from this invocation. A
    // failure lays the box out as a flow root, without the wrappers.
    let Some(result) = result.ok()
        .filter(|result| result.child_fragments.iter().all(|placed| (placed.id as usize) < fragments.len()))
    else {
        super::block::unwrap_anonymous_children(node);
        return None;
    };
    let auto_block = if definition.sizing == LayoutSizing::Manual {
        result.block_size.unwrap_or(result.auto_block_size)
    } else { result.auto_block_size };
    let auto_block = if auto_block.is_finite() { auto_block.max(0.0) } else { 0.0 };

    // The box's own size.
    let (content_w, content_h) = if vertical(mode) {
        let width = match (definition.sizing, rbox.content_width) {
            (LayoutSizing::BlockLike, Some(width)) => width.clamp(min_w, max_w),
            (LayoutSizing::BlockLike, None) => (auto_block - rbox.inner_h_space()).max(0.0).clamp(min_w, max_w),
            (LayoutSizing::Manual, _) => (auto_block - rbox.inner_h_space()).max(0.0),
        };
        // The width holds the vertical scrollbar, as the block pass's
        // content width does.
        (width, fixed_inline - rbox.inner_v_space())
    } else {
        let height = match (definition.sizing, geometry.preferred_h) {
            (LayoutSizing::BlockLike, Some(height)) => height.clamp(min_h, max_h),
            (LayoutSizing::BlockLike, None) => (auto_block - edges_v).max(0.0).clamp(min_h, max_h),
            (LayoutSizing::Manual, _) => (auto_block - edges_v).max(0.0),
        };
        (geometry.content_w, height)
    };
    super::block::build_box_rects(node, rbox, geometry.content_x - geometry.left_gutter, geometry.content_y,
        content_w, content_h, geometry.margin_left, geometry.margin_right);

    // Place the returned fragments; children with none are not shown.
    let border = node.layout.border_rect;
    let rtl = node.style.text.direction == Direction::RTL;
    let mut placed = vec![false; child_count];
    for fragment in &result.child_fragments {
        let record = &fragments[fragment.id as usize];
        let index = record.child;
        if placed[index] { continue; }
        placed[index] = true;
        let at = children[index];
        let child = &mut node.effective_children_mut()[at];
        if current[index] != Some(fragment.id) {
            child.layout.layout_dirty = true;
            lay_out_child(engine, child, &record.constraints, record.exact);
            current[index] = Some(fragment.id);
        }
        let size = child.layout.border_rect;
        let (inline_offset, block_offset) = (fragment.inline_offset, fragment.block_offset);
        let (x, y) = match mode {
            WritingMode::HorizontalTB => {
                let x = if rtl { border.x + border.w - inline_offset - size.w } else { border.x + inline_offset };
                (x, border.y + block_offset)
            }
            _ => {
                let x = if matches!(mode, WritingMode::VerticalRL | WritingMode::SidewaysRL) {
                    border.x + border.w - block_offset - size.w
                } else { border.x + block_offset };
                let bottom_up = rtl != (mode == WritingMode::SidewaysLR);
                let y = if bottom_up { border.y + border.h - inline_offset - size.h } else { border.y + inline_offset };
                (x, y)
            }
        };
        if x.is_finite() && y.is_finite() {
            super::shift_rects(child, x - size.x, y - size.y);
        }
    }
    for (index, &at) in children.iter().enumerate() {
        if !placed[index] {
            super::clear_layout_subtree(&mut node.effective_children_mut()[at]);
        }
    }
    for child in node.effective_children_mut().iter_mut().filter(|child| is_blank_text(child)) {
        super::clear_layout_subtree(child);
    }

    // Out-of-flow children: static position at the padding box's start;
    // a scroll container's scrollbars are outside their containing block.
    let containing_rect = if super::establishes_positioned_containing_block(node) {
        super::positioned_scrollport_rect(engine, node, geometry.left_gutter, (bars_h - geometry.left_gutter).max(0.0))
    } else {
        engine.pos_cb.get()
    };
    let padding = node.layout.padding_rect;
    let right_edge = matches!(mode, WritingMode::VerticalRL | WritingMode::SidewaysRL);
    for child in node.effective_children_mut().iter_mut()
        .filter(|child| matches!(child.style.box_.position, Position::Absolute | Position::Fixed))
    {
        child.layout.abs_static_x = Some(if right_edge { padding.x + padding.w } else { padding.x });
        child.layout.abs_static_x_is_right_edge = right_edge;
        child.layout.abs_static_y = Some(padding.y);
        super::layout_positioned(engine, child, containing_rect, font_px, root_font_px);
    }
    // The fragments, placed above, are the content: the box has no in-flow
    // extent of its own, so a fixed-height box whose fragments fit its
    // scrollport shows no `auto` bar (WPT `edges/scrollbar`, `edges/all`:
    // the content height reached under the `overflow-x: scroll` bar).
    super::settle_scroll_extents(engine, node, (geometry.content_x, geometry.content_y),
        (geometry.child_content_w, content_h), geometry.child_content_w, 0.0);
    node.layout.layout_dirty = false;
    node.layout.last_containing_width = geometry.containing_w;
    node.layout.last_containing_height = c.available_height;
    node.layout.escaping_float_count = 0;
    // The box's baseline (`node.layout.baseline`, which the inline
    // formatter aligns an inline-level box by): the callback's, else the
    // one a box without a baseline synthesizes (`block::build_box_rects`).
    let baseline = result.baseline.filter(|baseline| baseline.is_finite());
    node.layout.baseline = match baseline {
        Some(baseline) => node.layout.border_rect.y + baseline,
        None if node.used_display() == Display::InlineBlock => node.layout.margin_rect.bottom(),
        None => geometry.content_y + content_h,
    };
    Some((node.layout.margin_rect.h, baseline))
}

/// css-layout-api-1 §4.2 / §6.1.2: the box's border-box min/max-content
/// inline sizes from its definition's `intrinsicSizes()` callback (a
/// negative or non-finite size is zero). `None` without a definition or
/// when the callback fails; a failure is recorded (`intrinsic_failed`).
fn intrinsic_inline_sizes(engine: &LayoutEngine, node: &WebCore, parent_font_px: f32, root_font_px: f32)
    -> Option<IntrinsicSizesResult> {
    let (active, index) = definition_for(layout_name(node))?;
    let definition = &active.registry.definitions[index];
    let host = active.registry.host.clone()?;
    let font_px = node.style.font_size_px(parent_font_px, root_font_px);
    let rbox = engine.res_box(&node.style, font_px, 0.0, root_font_px);
    let (edges, _) = logical_edges(engine, node, &rbox, false);
    // The callback sees the box's children; it cannot lay them out.
    let mut probe = node.clone();
    wrap_text_children(&mut probe);
    let children = layout_children(&probe);
    let child_count = children.len();
    let mut call = Call {
        engine, node: &mut probe, children, definition, active: &active,
        constraints: LayoutConstraints::default(), edges, mode: node.style.text.writing_mode,
        origin: (0.0, 0.0), font_px, root_font_px,
        fragments: Vec::new(), current: vec![None; child_count], allow_layout: false,
        height_basis: rbox.content_height,
    };
    let sizes = host.intrinsic_sizes(definition, &mut call);
    active.intrinsic_checked.borrow_mut().insert(node.node_id);
    let Ok(sizes) = sizes else {
        active.failed_intrinsic.borrow_mut().insert(node.node_id);
        return None;
    };
    active.failed_intrinsic.borrow_mut().remove(&node.node_id);
    let clean = |size: f32| if size.is_finite() { size.max(0.0) } else { 0.0 };
    Some(IntrinsicSizesResult {
        min_content_size: clean(sizes.min_content_size),
        max_content_size: clean(sizes.max_content_size),
    })
}

/// The content-box inline size of a vertical `layout()` box with an auto
/// height: fit-content (css-sizing-3 §5.1) between its `intrinsicSizes()`
/// sizes and `limit`, the space available on its inline axis
/// (css-writing-modes-4 §7.3: the orthogonal flow's limit). `None` when the
/// callback fails (the box falls back to flow layout).
fn vertical_auto_inline_size(engine: &LayoutEngine, node: &WebCore, rbox: &ResolvedBox, parent_font_px: f32,
    root_font_px: f32, limit: f32) -> Option<f32> {
    let sizes = intrinsic_inline_sizes(engine, node, parent_font_px, root_font_px)?;
    let inner = rbox.inner_v_space();
    let (minimum, maximum) = ((sizes.min_content_size - inner).max(0.0), (sizes.max_content_size - inner).max(0.0));
    Some(maximum.min(limit.max(minimum)))
}

/// css-layout-api-1 §4.2: the min-content (`minimum`) or max-content
/// width of a registered `layout()` box, as a content-box width. A
/// horizontal box's comes from its `intrinsicSizes()` callback. A vertical
/// box's width is its block size, which only its `layout()` callback gives
/// (both sizes are that auto block size; WPT `auto-block-size/flex`,
/// `floats`). `None` without a definition, or when the callback fails
/// (§6.1.2: fall back to flow layout's sizes).
#[inline(never)]
pub(crate) fn intrinsic_content_width(engine: &LayoutEngine, node: &WebCore, parent_font_px: f32,
    root_font_px: f32, minimum: bool, content_height: Option<f32>) -> Option<f32> {
    if vertical(node.style.text.writing_mode) {
        return vertical_block_size(engine, node, parent_font_px, root_font_px, content_height);
    }
    let sizes = intrinsic_inline_sizes(engine, node, parent_font_px, root_font_px)?;
    let font_px = node.style.font_size_px(parent_font_px, root_font_px);
    let rbox = engine.res_box(&node.style, font_px, 0.0, root_font_px);
    let (_, physical) = logical_edges(engine, node, &rbox, false);
    let size = if minimum { sizes.min_content_size } else { sizes.max_content_size };
    Some((size - physical[1] - physical[3]).max(0.0))
}

/// The content-box width of a vertical `layout()` box laid out on a probe
/// copy at its auto inline size: its callback's auto block size (the
/// sizing a block container would give it), clamped by min/max-width.
fn vertical_block_size(engine: &LayoutEngine, node: &WebCore, parent_font_px: f32, root_font_px: f32,
    content_height: Option<f32>) -> Option<f32> {
    let (active, index) = definition_for(layout_name(node))?;
    if intrinsic_failed(&active, node) { return None; }
    let definition = &active.registry.definitions[index];
    let host = active.registry.host.clone()?;
    let font_px = node.style.font_size_px(parent_font_px, root_font_px);
    let rbox = engine.res_box(&node.style, font_px, 0.0, root_font_px);
    let (edges, physical) = logical_edges(engine, node, &rbox, false);
    let (min_h, max_h) = engine.resolved_content_height_limits(&node.style, &rbox, None, parent_font_px,
        root_font_px);
    let (min_w, max_w) = content_width_limits(engine, node, &rbox, 0.0, parent_font_px, root_font_px);
    // The measured content height, else the box's own: an abspos box's
    // `top`/`bottom` insets fix it (`intrinsic_sizes_with_stretched_height`;
    // WPT `constraints/fixed-inline-size-absolute-top-bottom-vrl`).
    let inline = match content_height.or(rbox.content_height) {
        Some(height) => height,
        None => {
            let limit = (engine.viewport_h - rbox.margin_top - rbox.margin_bottom - rbox.inner_v_space()).max(0.0);
            vertical_auto_inline_size(engine, node, &rbox, parent_font_px, root_font_px, limit)?
        }
    }.clamp(min_h, max_h.max(min_h)) + rbox.inner_v_space();
    let constraints = LayoutConstraints {
        available_inline_size: inline,
        available_block_size: 0.0,
        fixed_inline_size: Some(inline),
        fixed_block_size: None,
        percentage_inline_size: inline,
        percentage_block_size: 0.0,
    };
    let mut probe = node.clone();
    wrap_text_children(&mut probe);
    let children = layout_children(&probe);
    let child_count = children.len();
    let mut call = Call {
        engine, node: &mut probe, children, definition, active: &active, constraints, edges,
        mode: node.style.text.writing_mode, origin: (0.0, 0.0), font_px: parent_font_px, root_font_px,
        fragments: Vec::new(), current: vec![None; child_count], allow_layout: true,
        height_basis: content_height.or(rbox.content_height),
    };
    let result = host.layout(definition, &mut call).ok()?;
    let auto_block = if definition.sizing == LayoutSizing::Manual {
        result.block_size.unwrap_or(result.auto_block_size)
    } else { result.auto_block_size };
    let auto_block = if auto_block.is_finite() { auto_block.max(0.0) } else { 0.0 };
    Some((auto_block - physical[1] - physical[3]).max(0.0).clamp(min_w, max_w))
}

#[cfg(test)]
#[path = "custom_tests.rs"]
mod tests;
