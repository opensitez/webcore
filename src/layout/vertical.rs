//! Logical-axis adapter for sideways text. Line breaking and shaping remain
//! owned by the ordinary inline formatter; only sizing and publication differ.

use super::*;

pub(super) fn supports(node: &WebCore) -> bool {
    if node.style.text.writing_mode == WritingMode::HorizontalTB { return false; }
    let sideways_mode = matches!(node.style.text.writing_mode, WritingMode::SidewaysRL | WritingMode::SidewaysLR);
    // Generated `::before`/`::after` boxes lay out like elements; other
    // pseudo-elements (markers, placeholders, first-letter) stay physical.
    // An outside `::marker` is an absolutely placed box beside the item's
    // first line (`place_outside_marker`); its text flows vertically too.
    let outside_marker = node.tag == "::marker" && is_out_of_flow(node);
    let other_pseudo = node.is_pseudo_element() && !matches!(node.tag.as_str(), "::before" | "::after") && !outside_marker;
    if node.is_text_node() || other_pseudo || node.is_atomic_inline_replaced()
        // Cells and captions of vertical tables (`table/vertical_table.rs`)
        // lay their content out in the same logical pass.
        || !matches!(node.used_display(), Display::Block | Display::InlineBlock | Display::FlowRoot
            | Display::TableCell | Display::TableHeaderCell | Display::TableCaption | Display::ListItem)
        // A multicol container with inline-only content fragments its lines
        // in the logical pass, whose columns map to the physical inline axis
        // (css-multicol-1 §2; WPT css-position `position-absolute-in-inline-008a`).
        // Block children keep the physical column path.
        || (crate::layout::block::establishes_column_context(&node.style) && !inline_columns(node))
        // Size containment and container types keep the logical flow: the
        // block code sizes a contained block axis from `contain-intrinsic-*`
        // (Chrome 155 `wm6/cvt.html`: `container-type: inline-size` text in a
        // vertical-rl box stands in 60px of columns, `contain: size` with
        // `width: 50px` overflows its three 20px columns to the left).
        || node.style.box_.aspect_ratio.is_some()
        // Scroll containers lay out in their own writing mode too: the flow
        // lays out between the physical scrollbar gutters (`scroll_gutters`)
        // and its logical scroll extents map back (css-writing-modes-4 §3).
        || node.layout.authored_inline_runs.is_some()
        // A keyword `height` is the inline size, which `inline_size` sizes
        // (WPT css-ruby `ruby-overhang-spaces-vertical-*`: `height:
        // max-content` spans); keyword block sizes stay physical.
        // A keyword `width` (the block size) behaves as `auto` (css-sizing-3
        // §3.1: intrinsic block sizes of a block container are its content's;
        // WPT `ruby-overhang-spaces-vertical-002`: `width: max-content`).
        || [ &node.style.box_.min_width,
            &node.style.box_.max_width, &node.style.box_.min_height, &node.style.box_.max_height ]
            .iter().any(|length| length.intrinsic().is_some())
    {
        return false;
    }
    let sideways = sideways_mode || node.style.text.text_orientation == TextOrientation::Sideways;
    // Atomic boxes lay out physically in their own writing mode and stand in
    // the logical pass as transposed slots (`prepare_atomics`).
    let mode = node.style.text.writing_mode;
    let simple = node.effective_children().iter().all(|child| simple_flow_child(child, mode));
    // Sideways text, or `mixed` text whose East Asian graphemes paint upright
    // between sideways runs; `upright` takes text that is entirely upright.
    simple && (sideways || flow_orientation(node).is_some())
}

/// A vertical multicol container whose lines and prepared blocks the
/// logical pass can place in its columns.
fn inline_columns(node: &WebCore) -> bool {
    if node.style.is_line_clamp_container() { return false; }
    if crate::layout::inline_layout::has_split_inline_flow(node) {
        return split_inline_columns(node);
    }
    crate::layout::inline_layout::inline_column_contents(node)
}

/// The fixed-height auto-fill path can place leaf blocks inside an inline
/// as indivisible slots in the same plan as the surrounding lines.
fn split_inline_columns(node: &WebCore) -> bool {
    let style = &node.style;
    if style.layout.column_fill != ColumnFill::Auto
        || style.box_.width.is_auto() || style.box_.width.intrinsic().is_some()
        || crate::layout::block::column_wrap_applies(style)
    {
        return false;
    }
    fn supported_children(node: &WebCore, mode: WritingMode, inside_inline: bool) -> bool {
        node.effective_children().iter().all(|child| {
            if child.used_display() == Display::None || child.is_text_node() || is_out_of_flow(child) {
                return true;
            }
            if child.style.box_.float != Float::None || child.style.layout.column_span_all { return false; }
            if child.tag == "br" || is_opaque_atomic(child) { return true; }
            let inline = child.used_display() == Display::Inline;
            if inline || child.used_display() == Display::Contents {
                return supported_children(child, mode, inside_inline || inline);
            }
            inside_inline && is_split_block(child) && child.style.text.writing_mode == mode
                && !child.style.box_.width.is_auto() && !crate::layout::block::establishes_column_context(&child.style)
                && !child.style.break_before.forces(FragmentKind::Column)
                && !child.style.break_after.forces(FragmentKind::Column)
                && child.effective_children().iter().all(|descendant| descendant.used_display() == Display::None)
        })
    }
    supported_children(node, style.text.writing_mode, false)
}

/// Text, `<br>`, and in-flow inline elements whose own children are the same:
/// the inline formatter lays them out in logical axes like the direct text,
/// edges and generated text included.
fn simple_flow_child(child: &WebCore, mode: WritingMode) -> bool {
    if child.used_display() == Display::None { return true; }
    if matches!(child.style.box_.position, Position::Absolute | Position::Fixed) {
        // Out of flow: the flow only supplies its static position
        // (`map_static_position`).
        let _ = mode;
        // Generated `::before`/`::after` boxes are elements here too (WPT
        // css-inline `text-box-trim-inline-box-001-ref`: an absolutely
        // positioned `::before` inside a relative span).
        return !child.is_text_node()
            && (!child.is_pseudo_element() || matches!(child.tag.as_str(), "::marker" | "::before" | "::after"));
    }
    // Relative offsets are physical; the logical pass lays these boxes out
    // as static ones (`StaticRelatives`) and the offset moves them after.
    // An inline box's glyphs belong to its container's lines: paint moves
    // them by the offset turned into the line's logical axes (WPT
    // css-position `static-position/v{rl,lr}-*`).
    // A sticky inline box is in flow like a static one: its offset is
    // applied at paint, physically, to the runs recorded for it
    // (css-position `position-sticky-writing-modes`).
    if child.style.box_.position != Position::Static
        && !(matches!(child.style.box_.position, Position::Relative | Position::Sticky)
            && (is_opaque_atomic(child) || child.used_display() == Display::Inline))
    {
        return false;
    }
    if child.style.box_.float != Float::None {
        // Floats take the same opaque slots and the formatter's float
        // context. An orthogonal (horizontal) float lays out physically in
        // its own mode first, shrink-to-fit against the flow's physical
        // width (`prepare_atomics`), and floats to line-left/right (top or
        // bottom) at the block-start of its line (WPT css-writing-modes
        // `float-lft-orthog-htb-in-vrl-002`).
        let _ = mode;
        return !child.is_text_node() && !child.is_pseudo_element();
    }
    if child.is_text_node() || child.tag == "br" { return child.effective_children().is_empty(); }
    if is_opaque_atomic(child) {
        // Inline-blocks and annotations in any writing mode, and replaced
        // elements. An orthogonal inline-block lays out physically in its
        // own mode, its inline size shrink-to-fit against the flow's
        // physical width (Chrome 154: a horizontal "xyz" inline-block in a
        // vertical-rl line is 36.13x20 and widens the line to 36.13px; a long
        // one stays one 565.94px line).
        // A generated `::before`/`::after` inline-block is one too (WPT
        // css-grid `grid-minimum-contribution-baseline-shim-vertical-lr`: a
        // `font-size: 0` vertical item holding only a 25px `::before`
        // inline-block is 25px wide, Chrome 157 `wmr1/s6.html`); without it
        // the box fell back to the physical path and filled its parent.
        return !child.is_pseudo_element() || matches!(child.tag.as_str(), "::before" | "::after");
    }
    // Generated `::before`/`::after` inline text flows like an element's
    // (WPT `wm-propagation-body-042`: `html::after` text in a vertical root).
    // An inside `::marker` is an inline box ahead of the list item's text
    // (css-lists-3 §3.1), so it flows in the item's lines like `::before`
    // (Chrome 156 vertical-rl: "1. " stands 22.25px above "abc" at 20px
    // Arial). An outside marker is absolutely positioned and stays physical.
    let other_pseudo = child.is_pseudo_element() && !matches!(child.tag.as_str(), "::before" | "::after" | "::marker");
    // `display: contents` children flow as their own children do (the
    // inline formatter flattens them; WPT `text-orientation-021`).
    // An in-flow block inside an inline box splits it (CSS 2.1 §9.2.1.1):
    // the logical pass places it as one slot between the lines
    // (`prepare_split_blocks`).
    let inline = child.used_display() == Display::Inline;
    matches!(child.used_display(), Display::Inline | Display::Contents) && !child.is_atomic_inline_replaced()
        && !child.layout.replaced_component() && !other_pseudo
        && child.effective_children().iter().all(|grandchild|
            simple_flow_child(grandchild, mode) || (inline && is_split_block(grandchild)))
}

/// An in-flow block-level box inside one of the flow's inline boxes
/// (block-in-inline, CSS 2.1 §9.2.1.1).
fn is_split_block(child: &WebCore) -> bool {
    !child.is_text_node() && !child.is_pseudo_element() && !child.is_layout_wrapper()
        && child.used_display() != Display::None && !is_out_of_flow(child)
        && child.style.box_.float == Float::None && child.style.is_block_level()
}

/// An atomic inline the vertical flow places as one opaque slot: replaced
/// elements, inline-blocks and ruby annotations (used display inline-block).
fn is_opaque_atomic(child: &WebCore) -> bool {
    !child.is_text_node() && child.tag != "br" && child.used_display() != Display::None
        && !is_out_of_flow(child)
        && (child.is_atomic_inline_replaced() || child.layout.replaced_component()
            // Inline-level flex, grid and table boxes are atomic too
            // (css-display-3 §2.4); they lay out physically in their own mode.
            || matches!(child.used_display(), Display::InlineBlock | Display::InlineFlex
                | Display::InlineGrid | Display::InlineTable)
            || child.style.box_.float != Float::None)
}

fn is_out_of_flow(child: &WebCore) -> bool {
    matches!(child.style.box_.position, Position::Absolute | Position::Fixed)
}

/// The formatter recorded an out-of-flow child's static position in logical
/// axes. Its block-start edge is its line's (the right edge in the -rl
/// modes, the left one in vertical-lr) and its inline-start edge the
/// position along the line (Chrome 154: after "aaaa" in a vertical-rl box
/// a 30x15 box sits at the first column's right edge, 48px down).
///
/// The formatter marks a static position taken at the box's line-right edge
/// (rtl). Line-left is the top edge in `vertical-*`/`sideways-rl` and the
/// bottom edge in sideways-lr, so the box's bottom edge sits on the point
/// when that edge is the bottom one (Chrome 154: in sideways-lr after
/// "aaaa" the margin box ends 48.17px above the content bottom; in
/// vertical-rl rtl Hebrew text it ends at the run's top). Returns whether
/// the point is the box's bottom edge (`place_static_bottom_edge`).
fn map_static_position(child: &mut WebCore, mapping: &InlineFlowGeometry, content: Rect, lines: &[Rect]) -> bool {
    let (Some(x), Some(y)) = (child.layout.abs_static_x, child.layout.abs_static_y) else { return false };
    let line_right = child.layout.abs_static_x_is_right_edge;
    let bottom_edge = line_right != (mapping.writing_mode == WritingMode::SidewaysLR);
    let line = lines.iter().find(|line| y >= line.y - 0.01 && y < line.bottom() - 0.01).copied()
        .unwrap_or(Rect::new(x, y, 0.0, 0.0));
    let line = mapping.physical_rect(content, Rect::new(x, line.y, 0.0, line.h));
    let right_edge = matches!(mapping.writing_mode, WritingMode::VerticalRL | WritingMode::SidewaysRL);
    child.layout.abs_static_x = Some(if right_edge { line.right() } else { line.x });
    child.layout.abs_static_x_is_right_edge = right_edge;
    child.layout.abs_static_y = Some(line.y);
    bottom_edge
}

/// Moves a box positioned from its static inline-axis point so
/// its bottom margin edge, not its top one, sits on the point.
fn place_static_bottom_edge(child: &mut WebCore) {
    if child.style.box_.top.is_auto() && child.style.box_.bottom.is_auto() {
        let height = child.layout.margin_rect.h;
        crate::layout::shift_rects(child, 0.0, -height);
        // Record the box's top edge, as `place_vertical_static_position`
        // does, so a containing block that lays it out again once its own
        // size is final keeps it bottom-aligned (WPT css-position
        // `static-position/vrl-rtl-rtl`: a block-level box after `<br>` in
        // an rtl container ends at the content bottom, not 80px below it).
        child.layout.abs_static_y = child.layout.abs_static_y.map(|y| y - height);
    }
}

/// Lays out each opaque atomic of the flow physically, as the vertical box it
/// is, saves that layout in document order, and leaves a transposed slot of
/// the same size for the logical pass: its logical width is the physical
/// height, and its logical top is the line-over side (physical right, or left
/// in sideways-lr), so the formatter's baseline and ruby code see logical
/// extents.
fn prepare_atomics(engine: &LayoutEngine, node: &mut WebCore, mode: WritingMode, width: f32,
    height: Option<f32>, font: f32, root_font: f32, saved: &mut Vec<LayoutBox>, shapes: &mut Vec<LogicalFloatShape>,
    baselines: &mut Vec<(usize, f32)>)
{
    for child in node.effective_children_mut() {
        if child.used_display() == Display::None || child.is_text_node() || is_out_of_flow(child) { continue; }
        if is_opaque_atomic(child) {
            let mut constraints = match height {
                Some(height) => Constraints::with_height(width, height, 0.0, 0.0, font, root_font),
                None => Constraints::new(width, 0.0, 0.0, font, root_font),
            };
            // An orthogonal (horizontal) inline-block shrinks to fit the
            // flow's physical width, its own inline axis.
            if inline_axis_is_horizontal(child.style.text.writing_mode) && !child.is_atomic_inline_replaced()
                && child.style.box_.width.is_auto()
            {
                let rb = engine.res_box(&child.style, font, width, root_font);
                let available = (width - rb.h_space()).max(0.0);
                let min = engine.min_content_width_of_content(child, font, root_font);
                let max = engine.max_content_width(child, font, root_font);
                constraints.forced_width = Some(available.max(min).min(max));
            }
            engine.layout_box(child, &constraints);
            saved.push(child.layout.clone());
            // The float area comes from the physical box, before its slot
            // is transposed (`logical_float_shape`).
            if child.style.box_.float != Float::None
                && !child.style.shape_outside.trim().eq_ignore_ascii_case("none")
            {
                let child_font = child.style.font_size_px(font, root_font);
                let shape = crate::layout::logical_float_shape(engine, child, mode, child_font, root_font);
                shapes.push((&*child as *const WebCore as usize, shape));
            }
            if let Some(baseline) = parallel_atomic_baseline(child, mode) {
                baselines.push((&*child as *const WebCore as usize, baseline));
            }
            transpose_slot(&mut child.layout, mode);
        } else if !is_split_block(child) {
            let child_font = child.style.font_size_px(font, root_font);
            prepare_atomics(engine, child, mode, width, height, child_font, root_font, saved, shapes, baselines);
        }
    }
}

/// CSS 2.1 §9.2.1.1 in a vertical flow: each block inside an inline box is
/// laid out physically in its own writing mode before the logical pass and
/// stands in it as one transposed slot spanning the flow's inline size; the
/// formatter places that slot between the lines along the block axis
/// (`InlineItemKind::Block`, `is_prepared_slot`) and `restore_slot` moves the
/// physical box there. A parallel (vertical) block stretches to the inline
/// size `inline`, as a horizontal block fills its width; an orthogonal one
/// fits its content within `width` (css-writing-modes-4 §7.3). Chrome 157:
/// in a 200px-tall vertical-rl box, `aa<br><i>bb<div>ccc</div>dd</i>` gives
/// four 20px columns, the block third and 200px tall.
fn prepare_split_blocks(engine: &LayoutEngine, node: &mut WebCore, mode: WritingMode, width: f32,
    inline: f32, font: f32, root_font: f32, saved: &mut Vec<LayoutBox>, slots: &mut Vec<PreparedSlot>)
{
    let rtl = matches!(mode, WritingMode::VerticalRL | WritingMode::SidewaysRL);
    for child in node.effective_children_mut() {
        if child.used_display() == Display::None || child.is_text_node() || is_out_of_flow(child)
            || is_opaque_atomic(child) { continue; }
        if !is_split_block(child) {
            let child_font = child.style.font_size_px(font, root_font);
            prepare_split_blocks(engine, child, mode, width, inline, child_font, root_font, saved, slots);
            continue;
        }
        // A clamp of this flow may have hidden or flagged it last time.
        crate::layout::block::clear_descendant_clamp_flags(std::slice::from_mut(child));
        child.layout.has_clearance = false;
        let mut constraints = Constraints::new(width, 0.0, 0.0, font, root_font);
        constraints.available_height = Some(inline);
        engine.layout_box(child, &constraints);
        let style = &child.style.box_;
        let keyword = |length: &CssLength| matches!(length, CssLength::MinContent | CssLength::MaxContent
            | CssLength::FitContent | CssLength::FitContentArg(_));
        if !inline_axis_is_horizontal(child.style.text.writing_mode) {
            if style.height.is_auto() && !keyword(&style.height) {
                let edges = child.layout.margin_rect.h - child.layout.content_rect.h;
                let stretched = (inline - edges).max(0.0);
                if (child.layout.content_rect.h - stretched).abs() > 0.01 {
                    constraints.forced_height = Some(stretched);
                    engine.layout_box(child, &constraints);
                }
            }
        } else if style.width.is_auto() && !keyword(&style.width) {
            let edges = child.layout.margin_rect.w - child.layout.content_rect.w;
            let min = engine.min_content_width(child, font, root_font);
            let max = engine.max_content_width(child, font, root_font);
            let fitted = max.min(min.max(width - edges)).max(0.0);
            if (child.layout.content_rect.w - fitted).abs() > 0.01 {
                constraints.forced_width = Some(fitted);
                engine.layout_box(child, &constraints);
            }
        }
        saved.push(child.layout.clone());
        // The block-end offsets of its lines from its margin-box block-start
        // edge, in the order a line clamp counts them.
        let margin = child.layout.margin_rect;
        let mut line_ends = Vec::new();
        collect_line_ends(child, if rtl { margin.right() } else { margin.x }, rtl, 0.0, &mut line_ends);
        slots.push(PreparedSlot { address: &*child as *const WebCore as usize, line_ends });
        // Its block-axis margins are the ones that collapse with the lines'
        // and siblings' along the flow (the slot's top and bottom).
        let (start, end) = if rtl { (child.layout.resolved_margin_right, child.layout.resolved_margin_left) }
            else { (child.layout.resolved_margin_left, child.layout.resolved_margin_right) };
        transpose_slot(&mut child.layout, mode);
        child.layout.set_collapsed_margins(start, end);
    }
}

/// Physical block-end offsets (from `edge`, the box's block-start margin
/// edge) of the clamp-counted lines of `child`, plus the block-end padding
/// and border of the boxes around each (`block::vertical_clamp_end`).
fn collect_line_ends(child: &WebCore, edge: f32, rtl: bool, extra: f32, out: &mut Vec<f32>) {
    if !crate::layout::block::clamp_participant(child) { return; }
    let end_edges = extra + if rtl { child.layout.content_rect.x - child.layout.border_rect.x }
        else { child.layout.border_rect.right() - child.layout.content_rect.right() };
    if !child.layout.line_cache.is_empty() {
        let Some(mapping) = child.layout.inline_flow_geometry().copied() else { return };
        for line in &child.layout.line_cache {
            let rect = mapping.physical_rect(child.layout.content_rect, Rect::new(line.x, line.y, line.width, line.height));
            out.push(if rtl { edge - rect.x } else { rect.right() - edge } + end_edges);
        }
        return;
    }
    for grandchild in &child.children { collect_line_ends(grandchild, edge, rtl, end_edges, out); }
}

/// A block of the flow placed as a slot (by address, valid for one logical
/// pass) with its lines' block-end offsets (`collect_line_ends`).
struct PreparedSlot { address: usize, line_ends: Vec<f32> }

thread_local! {
    static PREPARED_SLOTS: std::cell::RefCell<Vec<PreparedSlot>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Publishes the flow's prepared block slots for its logical pass.
struct PreparedSlots(Vec<PreparedSlot>);

impl PreparedSlots {
    fn enter(slots: Vec<PreparedSlot>) -> Self {
        Self(PREPARED_SLOTS.with(|slot| slot.replace(slots)))
    }
}

impl Drop for PreparedSlots {
    fn drop(&mut self) {
        let previous = std::mem::take(&mut self.0);
        PREPARED_SLOTS.with(|slot| *slot.borrow_mut() = previous);
    }
}

/// `node` is a block inside an inline box of the vertical flow in its
/// logical pass, already laid out and transposed (`prepare_split_blocks`):
/// the formatter places it without laying it out again.
pub(crate) fn is_prepared_slot(node: &WebCore) -> bool {
    if !in_logical_flow() { return false; }
    let key = node as *const WebCore as usize;
    PREPARED_SLOTS.with(|slot| slot.borrow().iter().any(|prepared| prepared.address == key))
}

/// The block-axis offset, from a prepared slot's block-start margin edge,
/// where a clamp at its `line`-th counted line (1-based) ends it: the
/// slot's lines are physical, not in the flow's logical space.
pub(crate) fn prepared_slot_line_end(node: &WebCore, line: usize) -> Option<f32> {
    if !in_logical_flow() || line == 0 { return None; }
    let key = node as *const WebCore as usize;
    PREPARED_SLOTS.with(|slot| slot.borrow().iter().find(|prepared| prepared.address == key)
        .and_then(|prepared| prepared.line_ends.get(line - 1).copied()))
}

/// A float of the flow (by address, valid for one logical pass) and its
/// float area in the flow's logical axes.
type LogicalFloatShape = (usize, Option<crate::layout::FloatShape>);

thread_local! {
    static LOGICAL_FLOAT_SHAPES: std::cell::RefCell<Vec<LogicalFloatShape>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Publishes the flow's logical float areas for its logical pass.
struct LogicalFloatShapes(Vec<LogicalFloatShape>);

impl LogicalFloatShapes {
    fn enter(shapes: Vec<LogicalFloatShape>) -> Self {
        Self(LOGICAL_FLOAT_SHAPES.with(|slot| slot.replace(shapes)))
    }
}

impl Drop for LogicalFloatShapes {
    fn drop(&mut self) {
        let previous = std::mem::take(&mut self.0);
        LOGICAL_FLOAT_SHAPES.with(|slot| *slot.borrow_mut() = previous);
    }
}

/// A float's area in the current vertical flow's logical axes, when the
/// flow recorded one (`prepare_atomics`): line preparation uses it in place
/// of the shape resolved against the transposed slot.
pub(crate) fn logical_float_shape_for(node: &WebCore) -> Option<Option<crate::layout::FloatShape>> {
    if !in_logical_flow() { return None; }
    let key = node as *const WebCore as usize;
    LOGICAL_FLOAT_SHAPES.with(|slot| slot.borrow().iter().find(|(address, _)| *address == key)
        .map(|(_, shape)| shape.clone()))
}

fn has_opaque_atomics(node: &WebCore) -> bool {
    node.effective_children().iter().any(|child| child.used_display() != Display::None && !child.is_text_node()
        && !is_out_of_flow(child) && (is_opaque_atomic(child) || has_opaque_atomics(child)))
}

fn transpose_slot(layout: &mut LayoutBox, mode: WritingMode) {
    let margin = layout.margin_rect;
    let sideways_lr = mode == WritingMode::SidewaysLR;
    let logical = |rect: Rect| if sideways_lr {
        Rect::new(margin.bottom() - rect.bottom(), rect.x - margin.x, rect.h, rect.w)
    } else {
        Rect::new(rect.y - margin.y, margin.right() - rect.right(), rect.h, rect.w)
    };
    layout.content_rect = logical(layout.content_rect);
    layout.padding_rect = logical(layout.padding_rect);
    layout.border_rect = logical(layout.border_rect);
    layout.margin_rect = logical(margin);
    // The slot's scrollable overflow turns with it: the flow's extents read
    // `content_rect.x + scroll_width` along its inline axis (WPT
    // css-writing-modes `float-rgt-orthog-htb-in-v{lr,rl}-003`: a 240px-wide
    // horizontal float at line-right of a vertical-lr box reached 260 + 240
    // along the inline axis and opened a viewport scrollbar).
    (layout.scroll_width, layout.scroll_height) = (layout.scroll_height, layout.scroll_width);
    // [inline-start, inline-end, over, under] from [top, right, bottom, left].
    let edges = |[top, right, bottom, left]: [f32; 4]| if sideways_lr {
        [bottom, top, left, right]
    } else { [top, bottom, right, left] };
    let [l, r, t, b] = edges([layout.resolved_margin_top, layout.resolved_margin_right,
        layout.resolved_margin_bottom, layout.resolved_margin_left]);
    (layout.resolved_margin_left, layout.resolved_margin_right,
        layout.resolved_margin_top, layout.resolved_margin_bottom) = (l, r, t, b);
    let [l, r, t, b] = edges([layout.resolved_border_top, layout.resolved_border_right,
        layout.resolved_border_bottom, layout.resolved_border_left]);
    (layout.resolved_border_left, layout.resolved_border_right,
        layout.resolved_border_top, layout.resolved_border_bottom) = (l, r, t, b);
    let [l, r, t, b] = edges([layout.resolved_pad_top, layout.resolved_pad_right,
        layout.resolved_pad_bottom, layout.resolved_pad_left]);
    (layout.resolved_pad_left, layout.resolved_pad_right,
        layout.resolved_pad_top, layout.resolved_pad_bottom) = (l, r, t, b);
    layout.baseline = layout.margin_rect.bottom();
}

/// Maps a logical rectangle to physical. In vertical-lr, a rectangle no
/// taller than the line holding its centre mirrors within that line, as text paint turns each line so its over
/// side is the right edge (`line_paint_transform`); inline boxes, text
/// rectangles and atomics then agree with the glyphs (Chrome 154: a ruby
/// annotation sits right of its base in vertical-lr as in vertical-rl).
fn physical_in_line(mapping: &InlineFlowGeometry, content: Rect, lines: &[Rect], rect: Rect) -> Rect {
    let mut physical = mapping.physical_rect(content, rect);
    if mapping.writing_mode == WritingMode::VerticalLR
        && let Some(line) = lines.iter().find(|line| rect.h <= line.h + 0.01
            && (line.y..=line.bottom()).contains(&(rect.y + rect.h / 2.0)))
    {
        let line_physical = mapping.physical_rect(content, *line);
        physical.x = line_physical.right() - (rect.y - line.y) - rect.h;
    }
    physical
}

/// css-lists-3 §3.1 in a vertical list item: the outside marker stands on
/// the inline-start side of the item's border box (above it, or below when
/// inline-start is the bottom edge), its first line's central baseline on
/// the item's first line's (else the two centred). `first_line` is logical.
fn place_outside_marker(marker: &mut WebCore, mapping: &InlineFlowGeometry, content: Rect,
    first_line: Option<Rect>, border: Rect, rtl: bool)
{
    let line = first_line.map_or(content, |line| mapping.physical_rect(content, line));
    let margin = marker.layout.margin_rect;
    let marker_centre = central_line_x(marker, true).unwrap_or(margin.x + margin.w / 2.0);
    let dx = (line.x + line.w / 2.0) - marker_centre;
    let start_is_bottom = (mapping.writing_mode == WritingMode::SidewaysLR) != rtl;
    let y = if start_is_bottom { border.bottom() } else { border.y - margin.h };
    crate::layout::shift_rects(marker, dx, y - margin.y);
}

/// Moves an opaque atomic from its logical slot back to its saved physical
/// layout at the slot's physical position.
fn place_atomic(child: &mut WebCore, saved: LayoutBox, mapping: &InlineFlowGeometry, content: Rect, lines: &[Rect]) {
    let slot = child.layout.margin_rect;
    // An atomic's offset inside its vertical-lr line mirrors with the glyphs
    // (`physical_in_line`); floats are not in a line, and their block-start
    // edge maps directly.
    let physical = if child.style.box_.float == Float::None { physical_in_line(mapping, content, lines, slot) }
        else { mapping.physical_rect(content, slot) };
    let stretch_annotation = physical.h > saved.margin_rect.h + 0.01 && child.lays_out_as_ruby_annotation();
    restore_slot(child, saved, slot, physical, false);
    if stretch_annotation {
        super::align_ruby_annotation(child, physical.y, physical.bottom(), true);
    }
}

/// The formatter moved the slot (and the physical subtree below it) from
/// the origin; undo that, restore the physical box, then move it whole to
/// `physical`. With `carry_clamp`, the clamp flags the logical pass set on
/// the box itself (`split_flow_clamp`) carry over.
fn restore_slot(child: &mut WebCore, mut saved: LayoutBox, slot: Rect, physical: Rect, carry_clamp: bool) {
    crate::layout::shift_rects(child, -slot.x, -slot.y);
    if carry_clamp { carry_clamp_flags(&child.layout, &mut saved); }
    let origin = saved.margin_rect;
    child.layout = saved;
    crate::layout::shift_rects(child, physical.x - origin.x, physical.y - origin.y);
}

fn carry_clamp_flags(slot: &LayoutBox, saved: &mut LayoutBox) {
    saved.clamp_hidden = slot.clamp_hidden;
    if saved.line_cache.len() == slot.line_cache.len() {
        for (line, flagged) in saved.line_cache.iter_mut().zip(&slot.line_cache) {
            line.has_clamped_continuation = flagged.has_clamped_continuation;
        }
    }
}

thread_local! {
    /// Atomics of the flow being laid out (by address, valid for one logical
    /// pass) with their own central baseline: its distance from the
    /// margin box's line-over edge (`parallel_atomic_baseline`).
    static ATOMIC_BASELINES: std::cell::RefCell<Vec<(usize, f32)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Publishes the flow's atomic baselines for its logical pass.
struct AtomicBaselines(Vec<(usize, f32)>);

impl AtomicBaselines {
    fn enter(baselines: Vec<(usize, f32)>) -> Self {
        Self(ATOMIC_BASELINES.with(|slot| slot.replace(baselines)))
    }
}

impl Drop for AtomicBaselines {
    fn drop(&mut self) {
        let previous = std::mem::take(&mut self.0);
        ATOMIC_BASELINES.with(|slot| *slot.borrow_mut() = previous);
    }
}

/// The physical x of the dominant baseline of `node`'s first (or last)
/// line box in `mode`, searching in-flow descendants in tree order: the
/// middle of that line in the central-baseline `vertical-*` modes, its
/// alphabetic baseline in the sideways modes. Boxes in another writing mode
/// (orthogonal or not parallel) have no such baseline to export.
fn line_baseline_x(node: &WebCore, mode: WritingMode, first: bool) -> Option<f32> {
    if node.used_display() == Display::None || node.style.text.writing_mode != mode { return None; }
    if let Some(x) = multicol_baseline_x(node, first) { return x; }
    if let Some(mapping) = node.layout.inline_flow_geometry()
        && !node.layout.line_cache.is_empty()
    {
        // The last line is the clamped one when a `line-clamp` hides later
        // lines (`block::last_visible_line`; WPT css-grid
        // `grid-align-baseline-line-clamp-002`, `-003`).
        let line = if first { node.layout.line_cache.first() } else { crate::layout::block::last_visible_line(node) }?;
        let central = matches!(mode, WritingMode::VerticalRL | WritingMode::VerticalLR)
            && node.style.text.text_orientation != TextOrientation::Sideways;
        let over = if central { line.height / 2.0 } else { line.ascent };
        // A line's over side is its physical right, except in sideways-lr;
        // in vertical-lr that is the line's block-end side, so the block
        // offset alone would measure the ascent from the wrong edge
        // (`InlineFlowGeometry::line_paint_transform` turns each line
        // clockwise about its right edge; Chrome 154: sideways Ahem
        // inline-blocks in a vertical-lr line share the baseline 0.8em from
        // their right content edges, WPT css-grid `grid-self-baseline-001-ref`).
        let physical = mapping.physical_rect(node.layout.content_rect,
            Rect::new(line.x, line.y, line.width, line.height));
        return Some(if mode == WritingMode::SidewaysLR { physical.x + over } else { physical.right() - over });
    }
    let in_flow = |child: &&WebCore| !is_out_of_flow(child) && child.style.box_.float == Float::None
        && child.tag != "::marker" && !child.layout.clamp_hidden;
    let children = node.effective_children();
    if first { children.iter().filter(in_flow).find_map(|child| line_baseline_x(child, mode, true)) }
    else { children.iter().rev().filter(in_flow).find_map(|child| line_baseline_x(child, mode, false)) }
}

/// A vertical multicol container's first or last baseline (physical x)
/// over all its columns: the line nearest its block-start edge, or the
/// one furthest from it (css-align-3 §9.1: a multicol container's
/// baseline set comes from its columns), as `block::multicol_baseline` takes the highest
/// first and lowest last line of horizontal columns (Chrome 154; WPT
/// css-flexbox `flex-align-baseline-multicol-002`). `None` for other boxes,
/// `Some(None)` for a container without lines.
pub(crate) fn multicol_baseline_x(node: &WebCore, first: bool) -> Option<Option<f32>> {
    let mode = node.style.text.writing_mode;
    if mode == WritingMode::HorizontalTB || !crate::layout::block::establishes_column_context(&node.style)
        || node.has_layout_containment()
    {
        return None;
    }
    let rl = matches!(mode, WritingMode::VerticalRL | WritingMode::SidewaysRL);
    // Nearer the block start is larger x in the -rl modes.
    let pick = |best: Option<f32>, x: f32| Some(best.map_or(x, |b| if first == rl { b.max(x) } else { b.min(x) }));
    let line_extreme = |owner: &WebCore, mapping: &InlineFlowGeometry, last_visible: Option<&LayoutLine>| {
        let central = matches!(mode, WritingMode::VerticalRL | WritingMode::VerticalLR)
            && owner.style.text.text_orientation != TextOrientation::Sideways;
        let mut best = None;
        for line in &owner.layout.line_cache {
            if line.height > 0.0 {
                let over = if central { line.height / 2.0 } else { line.ascent };
                let physical = mapping.physical_rect(owner.layout.content_rect,
                    Rect::new(line.x, line.y, line.width, line.height));
                let x = if mode == WritingMode::SidewaysLR { physical.x + over }
                    else { physical.right() - over };
                best = pick(best, x);
            }
            if last_visible.is_some_and(|last| std::ptr::eq(last, line)) { break; }
        }
        best
    };
    if let Some(mapping) = node.layout.inline_flow_geometry() && !node.layout.line_cache.is_empty() {
        return Some(line_extreme(node, mapping, None));
    }
    Some(node.effective_children().iter()
        .filter(|child| !is_out_of_flow(child) && child.style.box_.float == Float::None && !child.layout.clamp_hidden)
        .filter_map(|child| {
            // A split child's retained lines already have their column
            // positions. Its last source line can be in a shallower column.
            if !first && child.layout.box_fragments.len() > 1
                && child.used_display() != Display::None && child.style.text.writing_mode == mode
                && !crate::layout::block::establishes_column_context(&child.style)
                && let Some(mapping) = child.layout.inline_flow_geometry()
                && let Some(last) = crate::layout::block::last_visible_line(child)
                && let Some(x) = line_extreme(child, mapping, Some(last))
            {
                return Some(x);
            }
            line_baseline_x(child, mode, first)
        }).fold(None, pick))
}

/// The physical rectangle and logical ascent of `node`'s first line box in
/// its own writing mode, searching in-flow descendants in tree order.
pub(super) fn first_line_rect(node: &WebCore) -> Option<(Rect, f32)> {
    fn search(node: &WebCore, mode: WritingMode) -> Option<(Rect, f32)> {
        if node.used_display() == Display::None || node.style.text.writing_mode != mode { return None; }
        if let Some(mapping) = node.layout.inline_flow_geometry()
            && let Some(line) = node.layout.line_cache.first()
        {
            let rect = mapping.physical_rect(node.layout.content_rect, Rect::new(line.x, line.y, line.width, line.height));
            return Some((rect, line.ascent));
        }
        node.effective_children().iter().filter(|child| !is_out_of_flow(child)
            && child.style.box_.float == Float::None && child.tag != "::marker")
            .find_map(|child| search(child, mode))
    }
    search(node, node.style.text.writing_mode)
}

/// The central (in the -rl/-lr modes) or alphabetic baseline of `node`'s
/// first line box, by `line_baseline_x`.
pub(super) fn central_line_x(node: &WebCore, first: bool) -> Option<f32> {
    line_baseline_x(node, node.style.text.writing_mode, first)
}

/// css-inline-3 §4.1, CSS 2.1 §10.8.1: an inline-block in the flow's own
/// vertical writing mode exports the baseline of its last line box (unless
/// its overflow is not visible), an inline-table that of its first row; that
/// baseline, not the box's middle (central) or under edge (alphabetic),
/// aligns with the line's (WPT `inline-block-alignment-002`–`009`,
/// `inline-table-alignment-002`–`005`). The distance is from the margin
/// box's line-over edge: the physical right, the left in sideways-lr.
fn parallel_atomic_baseline(child: &WebCore, mode: WritingMode) -> Option<f32> {
    if child.style.text.writing_mode != mode || mode == WritingMode::HorizontalTB {
        return None;
    }
    if child.is_atomic_inline_replaced() {
        let sideways = matches!(mode, WritingMode::SidewaysLR | WritingMode::SidewaysRL)
            || child.style.text.text_orientation == TextOrientation::Sideways;
        if !sideways { return None; }
        let native_choice = child.tag == "input" && !child.style.primitive_appearance()
            && !child.has_css_replacement_image() && !child.has_layout_containment()
            && child.attributes.get("type").is_some_and(|kind| {
                match crate::html::forms::normalized_input_type(kind) {
                    "checkbox" => !child.attributes.contains_key("switch"),
                    "radio" => true,
                    _ => false,
                }
            });
        if !native_choice { return None; }
        // The native choice control's alphabetic baseline is its line-under
        // border edge. Unthemed atomics use margin-edge synthesis.
        let margin = child.layout.margin_rect;
        let border = child.layout.border_rect;
        return Some(if mode == WritingMode::SidewaysLR {
            border.right() - margin.x
        } else {
            margin.right() - border.x
        });
    }
    let x = match child.used_display() {
        // A parallel inline grid or flex container exports its first
        // baseline (css-grid-1 §10.10, css-flexbox-1 §8.5), found the same
        // way through its items (WPT css-grid `grid-inline-baseline`).
        Display::InlineTable | Display::InlineGrid | Display::InlineFlex => crate::layout::grid::grid_container_baseline_x(child, false)
            .or_else(|| line_baseline_x(child, mode, true))?,
        Display::InlineBlock if matches!(child.style.box_.overflow_x, Overflow::Visible | Overflow::Clip)
            && matches!(child.style.box_.overflow_y, Overflow::Visible | Overflow::Clip) => line_baseline_x(child, mode, false)?,
        _ => return None,
    };
    let margin = child.layout.margin_rect;
    Some(if mode == WritingMode::SidewaysLR { x - margin.x } else { margin.right() - x })
}

/// The logical-flow ascent and descent of an atomic inline of `height`.
/// css-inline-3 §4: in `vertical-*` modes under `mixed`/`upright` the
/// dominant baseline is central, so an atomic box (whose own baseline is not
/// synthesized from its writing mode) centres on the parent's central
/// baseline, half the ascent-descent difference over the alphabetic one.
/// Chrome 154: a 16x12 image in a 23px vertical-rl line sits 7px from each
/// side, and a 30px inline-block widens the line to exactly 30px. Sideways
/// flows stay on the alphabetic baseline with the box's under edge on it.
/// `middle` lifts the centre by half the parent's x-height (≈0.25em) toward
/// the over side (Chrome: 2.61px at 10px).
pub(crate) fn logical_atomic_metrics(engine: &LayoutEngine, node: &WebCore, parent_font: f32,
    root_font: f32, height: f32) -> Option<(f32, f32)>
{
    LOGICAL_FLOW.with(|flow| flow.get())?;
    let central = central_flow() && node.style.text.text_orientation != TextOrientation::Sideways;
    let shift = match &node.style.box_.vertical_align {
        VerticalAlign::Length(length) => {
            let own_font = node.style.font_size_px(parent_font, root_font);
            let line = resolve_line_height(engine, &node.style, own_font, root_font).unwrap_or(own_font * 1.2);
            length.resolve(own_font, line, own_font)
        }
        VerticalAlign::Middle if central => crate::layout::inline_layout::half_x_height(engine, &node.style, parent_font),
        VerticalAlign::Middle => return None,
        _ => 0.0,
    };
    let key = node as *const WebCore as usize;
    let own = ATOMIC_BASELINES.with(|slot| slot.borrow().iter().find(|(address, _)| *address == key)
        .map(|&(_, baseline)| baseline));
    let ascent = if central {
        own.unwrap_or(height / 2.0) + central_offset(engine, &node.style, parent_font, root_font)
    } else { own.unwrap_or(height) };
    Some((ascent + shift, height - ascent - shift))
}

/// css-inline-3 §4.1 / css-writing-modes-4 §4.2: in `vertical-rl` and
/// `vertical-lr` under `mixed` or `upright`, the dominant baseline is
/// central, so text of different sizes and fonts centres on one line
/// (Chrome 155: a 30px Ahem glyph after a 60px one in a 180px vertical-rl
/// line spans 83–113 beside 68–128). True while that flow's logical pass
/// measures text of `style`; sideways text keeps the alphabetic baseline.
pub(crate) fn central_text(style: &ComputedStyle) -> bool {
    central_flow() && style.text.text_orientation != TextOrientation::Sideways
}

thread_local! {
    /// How far the flow container's central baseline lies over its
    /// alphabetic one, (ascent - descent) / 2 of its first available font.
    static CENTRAL_ROOT: std::cell::Cell<f32> = const { std::cell::Cell::new(0.0) };
}

/// Scopes `central_root_offset` to a vertical flow container's font.
struct CentralRoot(f32);

impl CentralRoot {
    fn enter(engine: &LayoutEngine, node: &WebCore, parent_font: f32, root_font: f32) -> Self {
        let fonts = engine.font_system.map(|fonts| unsafe { &mut *fonts });
        let own = node.style.font_size_px(parent_font, root_font);
        let (ascent, descent, _) = crate::layout::inline_layout::font_metrics_for_style_alphabetic(fonts, &node.style, own);
        Self(CENTRAL_ROOT.with(|offset| offset.replace((ascent - descent) / 2.0)))
    }
}

impl Drop for CentralRoot {
    fn drop(&mut self) { CENTRAL_ROOT.with(|offset| offset.set(self.0)); }
}

/// css-inline-3 §4: aligning central baselines, a box of content-area
/// `ascent` + `descent` centres on the container's central baseline. The
/// logical pass keeps the container's alphabetic baseline as the line's
/// baseline (so its own text and strut are unchanged) and gives every other
/// font metrics centred on the central one: (ascent', descent') with
/// ascent' - descent' equal to the container's ascent - descent.
pub(crate) fn centred_metrics(ascent: f32, descent: f32) -> (f32, f32) {
    let half = (ascent + descent) / 2.0;
    let offset = CENTRAL_ROOT.with(|offset| offset.get());
    (half + offset, half - offset)
}

/// How far the current vertical flow's central baseline lies over its
/// alphabetic one (`CentralRoot`).
pub(crate) fn central_root_offset() -> f32 {
    CENTRAL_ROOT.with(|offset| offset.get())
}

fn central_flow() -> bool {
    matches!(LOGICAL_FLOW.with(|flow| flow.get()), Some(WritingMode::VerticalRL | WritingMode::VerticalLR))
}

/// How far the central baseline lies over the alphabetic one: the middle of
/// the parent's strut, whose half-leading splits as `half_leading` does, so an
/// atomic as tall as the strut adds no extent.
fn central_offset(engine: &LayoutEngine, style: &ComputedStyle, font: f32, root_font: f32) -> f32 {
    let fonts = engine.font_system.map(|fonts| unsafe { &mut *fonts });
    let (ascent, descent, natural) = font_metrics_for_style(fonts, style, font);
    let line = resolve_line_height(engine, style, font, root_font).unwrap_or(natural);
    let (over, under) = half_leading(ascent, descent, line);
    (over - under) / 2.0
}

/// Content-area metrics for stacking a ruby annotation in a central-baseline
/// vertical flow: (annotation ascent, descent, base ascent, descent). Upright
/// text there has a 1em content area centred on the central baseline, so the
/// annotation's 1em content area sits on the base's em box. Chrome 154: a
/// 20px base box 23px wide with its 10px annotation's box starting 2.5px inside
/// it (the base's half-leading minus the annotation's).
pub(crate) fn logical_ruby_metrics(engine: &LayoutEngine, node: &WebCore, font: f32, parent_font: f32,
    root_font: f32) -> Option<(f32, f32, f32, f32)>
{
    if !central_flow() || node.style.text.text_orientation == TextOrientation::Sideways { return None; }
    let centre = central_offset(engine, &node.style, parent_font, root_font);
    Some((font / 2.0, font / 2.0, parent_font / 2.0 + centre, parent_font / 2.0 - centre))
}

/// An inline descendant (or generated content) whose own style stands every
/// grapheme upright (`text-orientation` applies per inline).
fn has_upright_inline(node: &WebCore) -> bool {
    let generated = |style: Option<&ComputedStyle>, content: &str|
        !content.is_empty() && style.is_some_and(is_all_upright);
    if generated(node.style.before_style.as_deref(), &node.style.before_content)
        || generated(node.style.after_style.as_deref(), &node.style.after_content) { return true; }
    node.effective_children().iter().any(|child| child.used_display() != Display::None
        && !is_opaque_atomic(child) && !is_out_of_flow(child) && !is_split_block(child)
        && ((!child.text.is_empty() && is_all_upright(&child.style)) || has_upright_inline(child)))
}

/// Text of the flow and of its inline descendants, in order, with their
/// transform settings so orientation can follow the displayed widths.
fn flow_texts(node: &WebCore) -> Vec<(&str, crate::css::case_mapping::TextTransformSpec)> {
    use crate::css::case_mapping::TextTransformSpec;
    fn walk<'a>(node: &'a WebCore, out: &mut Vec<(&'a str, TextTransformSpec)>) {
        for child in node.effective_children() {
            if child.used_display() == Display::None || is_opaque_atomic(child) || is_out_of_flow(child)
                || is_split_block(child) { continue; }
            out.push((child.text.as_str(), TextTransformSpec::of(&child.style)));
            walk(child, out);
        }
    }
    let mut out = vec![(node.text.as_str(), TextTransformSpec::of(&node.style))];
    walk(node, &mut out);
    out
}

/// `Some(false)`: every glyph turns with the line. `Some(true)`: some glyphs
/// stand upright (UAX #50 U/Tu/Tr); under `mixed` the others stay sideways,
/// and under `upright` every glyph stands.
fn flow_orientation(node: &WebCore) -> Option<bool> {
    if node.style.text.text_orientation == TextOrientation::Upright || has_upright_inline(node) { return Some(true); }
    let texts = flow_texts(node);
    let mixed = node.style.text.text_orientation == TextOrientation::Mixed;
    let mut upright = false;
    // Orientation follows the transformed text: `full-width` Latin stands
    // upright (css-writing-modes-4 §5.1.1; WPT `text-transform-fullwidth-002`).
    let chars = texts.into_iter().flat_map(|(text, transform)| text.chars()
        .map(move |ch| transform.width_char(ch)));
    for ch in chars.filter(|ch| !ch.is_whitespace() || (mixed && *ch == '\u{3000}')) {
        let stands = if mixed { is_mixed_upright(ch) } else { is_upright_east_asian(ch) };
        if stands { upright = true; }
        else if !mixed { return None; }
    }
    Some(upright)
}

/// Characters whose UAX #50 vertical orientation is U, Tu or Tr. The latter two
/// take their vertical forms from the font's `vert` feature at paint.
/// Only ranges whose glyphs advance 1em are listed: an upright cell keeps the
/// horizontal advance, so narrower U symbols (`©`, `×`, `■`) stay sideways
/// until layout uses vertical advances.
pub(crate) fn is_upright_east_asian(ch: char) -> bool {
    matches!(ch as u32,
        0x1100..=0x11FF | 0x2E80..=0x2FDF
        | 0x2FF0..=0x303F | 0x3040..=0x31FF
        | 0x3200..=0x4DBF | 0x4E00..=0x9FFF | 0xA960..=0xA97F | 0xAC00..=0xD7FF
        | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF01..=0xFF60 | 0xFFE0..=0xFFE6
        | 0x1F000..=0x1FAFF | 0x20000..=0x3FFFD)
}

/// In mixed text the fullwidth symbols with Vertical_Orientation=R
/// turn with the line, even though most of their block stands upright.
pub(crate) fn is_mixed_upright(ch: char) -> bool {
    is_upright_east_asian(ch) && !matches!(ch, '\u{ff0d}' | '\u{ff1c}'..='\u{ff1e}')
}

/// `text-orientation: upright` in a vertical typographic mode: every
/// grapheme stands in its own cell, Latin included.
pub(crate) fn is_all_upright(style: &ComputedStyle) -> bool {
    style.text.text_orientation == TextOrientation::Upright
        && matches!(style.text.writing_mode, WritingMode::VerticalRL | WritingMode::VerticalLR)
}

pub(crate) fn vertical_text_orientation(style: &ComputedStyle) -> TextOrientation {
    if matches!(style.text.writing_mode, WritingMode::VerticalRL | WritingMode::VerticalLR) {
        style.text.text_orientation
    } else {
        TextOrientation::Sideways
    }
}

thread_local! {
    static MEASURED_TEXT_ORIENTATION: std::cell::Cell<TextOrientation> =
        const { std::cell::Cell::new(TextOrientation::Sideways) };
}

pub(crate) struct VerticalAdvances(TextOrientation);

impl VerticalAdvances {
    pub(crate) fn enter(orientation: TextOrientation) -> Self {
        Self(MEASURED_TEXT_ORIENTATION.with(|current| current.replace(orientation)))
    }
}

impl Drop for VerticalAdvances {
    fn drop(&mut self) {
        MEASURED_TEXT_ORIENTATION.with(|current| current.set(self.0));
    }
}

pub(crate) fn measured_text_orientation() -> TextOrientation {
    MEASURED_TEXT_ORIENTATION.with(|current| current.get())
}

/// css-writing-modes-4 §5.1: an upright typographic character unit advances
/// by its vertical advance. Without vertical metrics Chrome synthesizes it as
/// ascent + descent, spaces included (Chrome 154: 23px per grapheme for 20px
/// sans-serif, 24px for monospace). East Asian glyphs fall back to their
/// horizontal advance when the selected glyph has no vertical metrics.
///
/// Runs of a vertical script (see `upright_clusters`) keep their sideways
/// layout and are measured as one shaped run.
pub(crate) fn upright_advance(
    text: &str,
    ascent_descent: f32,
    mut measure: impl FnMut(&str, bool) -> Option<f32>,
) -> f32 {
    let mut total = 0.0;
    let mut native: Option<(usize, usize)> = None;
    for (offset, cluster, vertical_script) in upright_clusters(text) {
        if vertical_script {
            let run = native.get_or_insert((offset, offset));
            run.1 = offset + cluster.len();
            continue;
        }
        if let Some((start, end)) = native.take() {
            total += measure(&text[start..end], false).unwrap_or(0.0);
        }
        if cluster.chars().all(is_bidi_formatting_control) { continue; }
        total += measure(cluster, true).unwrap_or_else(|| {
            if cluster.chars().next().is_some_and(is_upright_east_asian) {
                measure(cluster, false).unwrap_or(ascent_descent)
            } else { ascent_descent }
        });
    }
    if let Some((start, end)) = native { total += measure(&text[start..end], false).unwrap_or(0.0); }
    total
}

/// Unicode Bidi_Control. These affect ordering without occupying a glyph cell.
pub(crate) fn is_bidi_formatting_control(ch: char) -> bool {
    matches!(ch as u32, 0x061C | 0x200E..=0x200F | 0x202A..=0x202E | 0x2066..=0x2069)
}

/// Scripts whose native orientation is vertical (Mongolian, Phags-pa).
/// css-writing-modes-4 §5.1: `upright` stands the characters of
/// horizontal-only scripts; vertical scripts keep their intrinsic vertical
/// orientation, which with horizontal-form fonts is the sideways (90°
/// clockwise) setting `mixed` gives them (WPT `mongolian-orientation-001`).
pub(crate) fn is_vertical_script(ch: char) -> bool {
    matches!(ch as u32, 0x1800..=0x18AF | 0x11660..=0x1167F | 0xA840..=0xA87F)
}

/// The graphemes of `text` with whether each stays sideways under
/// `text-orientation: upright`: vertical-script clusters, and white space
/// following one (UAX #24 script extension: common characters take the
/// script of the text before them).
pub(crate) fn upright_clusters(text: &str) -> impl Iterator<Item = (usize, &str, bool)> {
    use unicode_segmentation::UnicodeSegmentation;
    let mut previous = false;
    text.grapheme_indices(true).map(move |(offset, cluster)| {
        let first = cluster.chars().next().unwrap_or(' ');
        let native = is_vertical_script(first) || (previous && cluster.chars().all(char::is_whitespace));
        previous = native;
        (offset, cluster, native)
    })
}

fn is_upright_flow(node: &WebCore) -> bool {
    (!matches!(node.style.text.writing_mode, WritingMode::SidewaysRL | WritingMode::SidewaysLR)
        && node.style.text.text_orientation != TextOrientation::Sideways
        && flow_orientation(node) == Some(true))
        || has_combined_inline(node)
}

/// css-writing-modes-4 §9.1 `text-combine-upright: all`: in a vertical
/// typographic mode (not the sideways modes, where it has no effect; WPT
/// `text-combine-upright-sideways-001`), the text of the box is set
/// horizontally as one upright composition taking a 1em cell of the line.
pub(crate) fn is_combined_upright(style: &ComputedStyle) -> bool {
    style.text.text_combine_upright == "all"
        && matches!(style.text.writing_mode, WritingMode::VerticalRL | WritingMode::VerticalLR)
}

/// Some inline text or generated content of the flow is combined upright.
fn has_combined_inline(node: &WebCore) -> bool {
    let generated = |style: Option<&ComputedStyle>, content: &str|
        !content.is_empty() && style.is_some_and(is_combined_upright);
    if (!node.text.is_empty() && is_combined_upright(&node.style))
        || generated(node.style.before_style.as_deref(), &node.style.before_content)
        || generated(node.style.after_style.as_deref(), &node.style.after_content) { return true; }
    node.effective_children().iter().any(|child| child.used_display() != Display::None
        && !is_opaque_atomic(child) && !is_out_of_flow(child)
        && ((!child.text.is_empty() && is_combined_upright(&child.style)) || has_combined_inline(child)))
}

/// css-writing-modes-4 §9.1.2: combined text is one unbreakable unit of
/// 1em advance, "as if it were a single upright glyph". The text items the
/// tokenizer made of one run (`items[first..]`) become one item spanning it,
/// so no line breaks inside (WPT `text-combine-upright-break-inside-001`)
/// and neither letter- nor word-spacing widen it (`-letter-spacing-001`).
/// Only in a vertical flow's logical pass; elsewhere the text is ordinary.
pub(crate) fn combine_upright_items(items: &mut Vec<InlineItem>, first: usize, style: &ComputedStyle, font_px: f32) {
    if first >= items.len() || !in_logical_flow() || !is_combined_upright(style) { return; }
    let tail = &items[first..];
    // White space alone still makes a 1em composition (WPT
    // `tcy-white-space-processing-003`: a combined " " is as long as a 1em
    // inline-block, and is not trimmed at the end of the line).
    // Preserved newlines of the run stay inside the composition: combined
    // text never breaks (WPT `text-combine-upright-break-inside-001a`:
    // `white-space: pre` "X\nX" is one 1em cell).
    if tail.iter().any(|item| !matches!(item.kind, InlineItemKind::Text { .. } | InlineItemKind::Break)) { return; }
    // Collapsible white space with no content before it in the flow is
    // removed at the start of the first line (css-text-3 §4.1.2, which runs
    // before combination), so it makes no composition (WPT
    // `text-combine-upright-inherit-all-002`: the inherited `all` of an
    // inline-block whose source starts with a newline).
    if !style.text.white_space.preserves_spaces() && tail.iter().all(|item| item.is_space)
        && items[..first].iter().all(|item| match item.kind {
            InlineItemKind::Text { .. } => item.is_space,
            InlineItemKind::Atomic { .. } | InlineItemKind::Block { .. } => false,
            _ => true,
        })
    { return; }
    let InlineItemKind::Text { text_start, .. } = tail[0].kind else { return };
    let Some(InlineItemKind::Text { text_start: last_start, text_len: last_len, .. }) = tail.iter().rev()
        .map(|item| &item.kind).find(|kind| matches!(kind, InlineItemKind::Text { .. })).cloned() else { return };
    let ascent = tail.iter().map(|item| item.ascent).fold(f32::MIN, f32::max);
    let descent = tail.iter().map(|item| item.descent).fold(f32::MIN, f32::max);
    let height = tail.iter().map(|item| item.height).fold(f32::MIN, f32::max);
    let (break_after, inline_box_end) = (tail[tail.len() - 1].break_after, tail[tail.len() - 1].inline_box_end);
    items.truncate(first + 1);
    let item = &mut items[first];
    if let InlineItemKind::Text { text_len, tab_stop, .. } = &mut item.kind {
        *text_len = (last_start + last_len).saturating_sub(text_start);
        *tab_stop = None;
    }
    item.advance = font_px;
    (item.ascent, item.descent, item.height) = (ascent, descent, height);
    item.is_space = false;
    item.breakable = false;
    item.break_after = break_after;
    item.hang_at_line_end = false;
    item.inline_box_end = inline_box_end;
    item.emergency_break = EmergencyBreak::None;
    item.edge_trim = EdgeTrim::None;
}

fn items(engine: &LayoutEngine, node: &WebCore, font: f32, root_font: f32) -> Vec<InlineItem> {
    let _central = CentralRoot::enter(engine, node, font, root_font);
    let _flow = LogicalFlow::enter(node.style.text.writing_mode);
    let _orientation = VerticalAdvances::enter(vertical_text_orientation(&node.style));
    let mut items = Vec::new();
    let mut runs = Vec::new();
    let mut offset = 0;
    let mut previous_space = false;
    // Generated text paints but is not a source of runs here.
    let generated = |content: &str, style: Option<&ComputedStyle>, items: &mut Vec<InlineItem>,
        offset: &mut usize, previous_space: &mut bool|
    {
        if content.is_empty() { return; }
        crate::layout::inline_layout::emit_generated_inline_content(engine, content,
            style.unwrap_or(&node.style), font, root_font, items, &mut Vec::new(), offset, &[], previous_space);
    };
    generated(&node.style.before_content, node.style.before_style.as_deref(),
        &mut items, &mut offset, &mut previous_space);
    if !node.text.is_empty() {
        let mut text = WebCore::new("#text");
        text.text = node.text.clone();
        text.style = node.style.clone();
        collect_items_inner_impl::<false>(engine, &text, font, root_font,
            &mut items, &mut runs, &mut offset, None, false, &[], None, &mut previous_space);
    }
    for (index, child) in node.effective_children().iter().enumerate() {
        crate::layout::inline_layout::collect_intrinsic_items_continuing(engine, child, font, root_font,
            &mut items, &mut offset, index, true, &[], &mut previous_space);
    }
    generated(&node.style.after_content, node.style.after_style.as_deref(),
        &mut items, &mut offset, &mut previous_space);
    crate::layout::inline_layout::suppress_trailing_word_space_separators(&mut items);
    // Annotations overhang as on a line, so the inline size counts them so
    // (WPT `ruby-overhang-spaces-vertical-001`: `height: max-content`).
    let _ = crate::layout::inline_layout::apply_ruby_overhang(engine, node, &mut items,
        node.style.font_size_px(font, root_font), root_font, 0);
    items
}

fn inline_size(engine: &LayoutEngine, node: &WebCore, items: &[InlineItem],
    font: f32, root_font: f32, available: f32, definite: Option<f32>) -> f32
{
    if let Some(size) = definite { return size; }
    // Contained in its inline axis (the physical height), the box sizes it
    // as if empty, from `contain-intrinsic-height` (css-contain-2 §3.3).
    if node.has_height_containment() {
        return engine.contained_intrinsic_height_for_node(node, node.style.font_size_px(font, root_font), root_font);
    }
    let indent = engine.res_len(&node.style.text.text_indent, font, available, root_font);
    let max = crate::layout::inline_items_max_content_advance(items, indent, node.style.text.text_indent_flags);
    let min = if !node.style.text.white_space.allows_wrap() || node.lays_out_as_ruby_annotation() { max }
        else { crate::layout::inline_items_min_content_advance(items) };
    // css-sizing-3 §3.2 keywords on the inline size (the physical height).
    match &node.style.box_.height {
        CssLength::MaxContent => max,
        CssLength::MinContent => min.min(max),
        CssLength::FitContentArg(limit) => max.min(engine.res_len(limit, font, available, root_font).max(min)),
        _ => max.min(available.max(min)),
    }
}

/// The min- and max-content inline sizes (physical heights) of a vertical
/// flow's content, or `None` when the flow takes another path. Vertical
/// table track sizing (`table/vertical_table.rs`) sizes its inline-axis
/// tracks from these, as horizontal tables use min/max-content widths.
pub(in crate::layout) fn intrinsic_inline_sizes(engine: &LayoutEngine, node: &WebCore,
    font: f32, root_font: f32) -> Option<(f32, f32)>
{
    if !supports(node) { return None; }
    let mut baselines = Vec::new();
    let prepared;
    let node = if has_opaque_atomics(node) {
        let mut copy = node.clone();
        let own_font = node.style.font_size_px(font, root_font);
        prepare_atomics(engine, &mut copy, node.style.text.writing_mode,
            engine.viewport_w, None, own_font, root_font, &mut Vec::new(), &mut Vec::new(), &mut baselines);
        prepared = copy;
        &prepared
    } else { node };
    let _baselines = AtomicBaselines::enter(baselines);
    if node.has_height_containment() {
        let size = engine.contained_intrinsic_height_for_node(node, node.style.font_size_px(font, root_font), root_font);
        return Some((size, size));
    }
    // The inline-axis gutters an always-present bar or a stable gutter
    // reserves (`scroll_gutters`) add to both.
    let (top, bottom) = node.vertical_mode_inline_gutters();
    let items = items(engine, node, font, root_font);
    if items.is_empty() { return Some((top + bottom, top + bottom)); }
    let indent = engine.res_len(&node.style.text.text_indent, font, 0.0, root_font);
    let max = crate::layout::inline_items_max_content_advance(&items, indent, node.style.text.text_indent_flags);
    let min = if !node.style.text.white_space.allows_wrap() || node.lays_out_as_ruby_annotation() { max }
        else { crate::layout::inline_items_min_content_advance(&items).min(max) };
    Some((min + top + bottom, max + top + bottom))
}

/// css-writing-modes-4 §7.3: a percentage `height` (inline size) of a
/// vertical box in a horizontal parent whose height is indefinite resolves
/// against the initial containing block's height, the same fallback as the
/// available inline space (WPT `sizing-orthog-prct-vrl-in-htb-001`:
/// `height: 50%` is 50vh).
fn orthogonal_percentage_inline(engine: &LayoutEngine, node: &WebCore, physical: &ResolvedBox,
    limit: Option<f32>, font: f32, root_font: f32) -> Option<f32>
{
    let height = &node.style.box_.height;
    if physical.content_height.is_some() || !height.has_percentage() || height.intrinsic().is_some()
        || !inline_axis_is_horizontal(node.style.box_parent_writing_mode)
        || matches!(node.used_display(), Display::TableCell | Display::TableHeaderCell | Display::TableCaption)
        || matches!(node.style.box_.position, Position::Absolute | Position::Fixed)
        // A flex or grid item's percentage resolves against its area, and a
        // cyclic one behaves as auto (css-sizing-3 §5.2.1; WPT css-grid
        // `alignment/grid-baseline-align-cycles-001`): the fallback is only
        // for an orthogonal block in a block container's auto height.
        || node.style.is_flex_or_grid_item
    {
        return None;
    }
    // The basis is the fallback available inline size itself: a definite
    // parent max-height (or scrollport) below the ICB, else the ICB (Chrome
    // 156: `height:50%` under a `max-height:100px` auto parent is 50px).
    let basis = limit.unwrap_or_else(|| {
        crate::types::length::note_layout_viewport_read();
        engine.viewport_h
    });
    let extra = if node.style.box_.box_sizing == BoxSizing::BorderBox { physical.inner_v_space() } else { 0.0 };
    Some((engine.res_len(height, font, basis, root_font) - extra).max(0.0))
}

/// `max-height` limits the inline size of a vertical table cell that its
/// table does not size in that axis (a vertical cell of a horizontal table,
/// whose inline size its row takes from it), as `max-width` limits a
/// horizontal cell's max-content contribution (css-tables-3 §3.9.2; WPT
/// css-writing-modes `table-cell-002`: "xx xx" under `max-height: 100px`
/// wraps into a 100px square). A cell's block-axis `max-height` does not
/// apply (`resolved_content_height_limits`).
#[allow(clippy::too_many_arguments)]
fn orthogonal_cell_inline_max(engine: &LayoutEngine, style: &ComputedStyle, physical: &ResolvedBox,
    basis: Option<f32>, font: f32, root_font: f32, minimum: f32, maximum: f32) -> f32
{
    let length = &style.box_.max_height;
    if !matches!(style.box_.display, Display::TableCell | Display::TableHeaderCell)
        || length.is_none() || length.is_auto() || basis.is_none() && length.has_percentage()
    {
        return maximum;
    }
    let extra = if style.box_.box_sizing == BoxSizing::BorderBox { physical.inner_v_space() } else { 0.0 };
    let limit = (engine.res_len(length, font, basis.unwrap_or(0.0), root_font) - extra).max(0.0);
    maximum.min(limit).max(minimum)
}

pub(in crate::layout) fn intrinsic_physical_width(engine: &LayoutEngine, node: &WebCore,
    font: f32, root_font: f32, height: Option<f32>, height_basis: Option<f32>) -> Option<f32>
{
    if !supports(node) { return None; }
    let original = node;
    let mut baselines = Vec::new();
    // Atomics are measured on a copy so the box's own layout is untouched;
    // their previous rectangles may be stale on a cold layout.
    let prepared;
    let node = if has_opaque_atomics(node) {
        let mut copy = node.clone();
        let own_font = node.style.font_size_px(font, root_font);
        let rb = engine.res_box(&node.style, font, 0.0, root_font);
        let inline = height.or_else(|| height_basis.map(|basis| (basis - rb.v_space()).max(0.0)));
        prepare_atomics(engine, &mut copy, node.style.text.writing_mode,
            engine.viewport_w, inline, own_font, root_font, &mut Vec::new(), &mut Vec::new(), &mut baselines);
        prepared = copy;
        &prepared
    } else { node };
    let _baselines = AtomicBaselines::enter(baselines);
    let items = items(engine, node, font, root_font);
    if items.is_empty() {
        let (ascent, descent) = if is_empty_editing_host(node) {
            strut_metrics(engine, node, font, root_font)
        } else { (0.0, 0.0) };
        return Some((ascent + descent).max(0.0));
    }
    let rb = engine.res_box(&node.style, font, 0.0, root_font);
    let available = height.unwrap_or((height_basis.unwrap_or(engine.viewport_h) - rb.v_space()).max(0.0));
    let (minimum, maximum) = engine.resolved_content_height_limits(
        &node.style, &rb, height_basis, font, root_font);
    let maximum = if height.is_none() {
        orthogonal_cell_inline_max(engine, &node.style, &rb, height_basis, font, root_font, minimum, maximum)
    } else { maximum };
    // The lines run between the inline-axis gutters (`layout_pass`).
    let (top, bottom) = node.vertical_mode_inline_gutters();
    let used = match height {
        Some(size) => size,
        None => inline_size(engine, node, &items, font, root_font, (available - top - bottom).max(0.0), None)
            + top + bottom,
    }.clamp(minimum, maximum);
    let width = (used - top - bottom).max(0.0);
    // An annotation keeps one line (css-ruby-1 §3.4.2; it breaks only with its pair).
    let nowrap = !node.style.text.white_space.allows_wrap() || node.lays_out_as_ruby_annotation();
    let (strut_ascent, strut_descent) = strut_metrics(engine, node, font, root_font);
    // CSS 2.1 §10.6.7: the block size of a formatting-context root includes
    // its floats, and lines beside them (shaped ones included) shorten and
    // wrap, so a flow with floats takes its block size from a layout at the
    // used inline size (Chrome 154: an absolutely positioned vertical-rl box
    // holding a 120px float and inline-blocks wrapped around its
    // `shape-outside` is as wide as its 148px of columns, WPT css-shapes
    // `shape-outside-circle-048`'s reference box).
    // A block inside an inline box adds its own block size between the
    // lines (`prepare_split_blocks`), so such a flow is measured the same way.
    let split = crate::layout::inline_layout::has_split_inline_flow(original);
    if split || items.iter().any(|item| matches!(item.kind, InlineItemKind::Float { .. })) {
        let mut copy = original.clone();
        let mut physical = engine.res_box(&original.style, font, 0.0, root_font);
        physical.content_width = None;
        physical.content_height = Some(used);
        let mut constraints = Constraints::new(engine.viewport_w, 0.0, 0.0, font, root_font);
        constraints.available_height = Some(used + physical.v_space());
        layout(engine, &mut copy, &physical, &constraints, split);
        // The block-axis gutters are the caller's (`intrinsic_scrollbar_gutter`).
        let (left, right) = copy.scrollbar_gutter_widths();
        return Some((copy.layout.content_rect.w - left - right).max(0.0));
    }
    let mut extent = 0.0;
    let mut next = 0;
    // css-overflow-4 §5.4: a line-clamp container's block size ends after
    // its `limit`-th line, as it lays out (WPT css-grid
    // `grid-align-baseline-line-clamp-002`: a vertical-rl `-webkit-line-clamp:
    // 3` box of five 40px lines sizes its grid track to 120px of columns).
    let mut lines_left = original.style.clamp_lines().filter(|&limit| limit > 0).map_or(usize::MAX, |limit| limit as usize);
    while next < items.len() && lines_left > 0 {
        engine.check_geometry_cancellation();
        let indent = if next == 0 {
            engine.res_len(&node.style.text.text_indent, font, width, root_font)
        } else { 0.0 };
        let available = if nowrap { f32::MAX } else { (width - indent).max(0.0) };
        let (start, end, after, forced) =
            break_one_line_at_origin(&items, next, available, indent, None, true);
        if after <= next { break; }
        if start < end || forced {
            let mut ascent = strut_ascent;
            let mut descent = strut_descent;
            let mut edge_extent: f32 = 0.0;
            for item in &items[start..end] {
                if atomic_line_edge_alignment(node, item).is_some() {
                    edge_extent = edge_extent.max(item.height);
                } else {
                    ascent = ascent.max(item.ascent);
                    descent = descent.max(item.descent);
                }
            }
            extent += (ascent + descent).max(edge_extent);
            lines_left -= 1;
        }
        next = after;
    }
    Some(extent)
}

thread_local! {
    /// The writing mode of the vertical flow being laid out in logical axes.
    static LOGICAL_FLOW: std::cell::Cell<Option<WritingMode>> = const { std::cell::Cell::new(None) };
}

/// Scopes a logical-axes pass: inline boxes inside it take their inline-axis
/// edges from the physical sides that are inline-start/end in `mode`.
struct LogicalFlow(Option<WritingMode>);

thread_local! {
    static PARENT_FLOATS: std::cell::Cell<Option<FloatContext>> = const { std::cell::Cell::new(None) };
}

/// Runs `layout` with floats from the parent's logical block formatting
/// context for the next vertical flow to take; it is cleared afterwards.
pub(crate) fn with_parent_floats(floats: FloatContext, layout: impl FnOnce()) {
    PARENT_FLOATS.with(|slot| slot.set(Some(floats)));
    layout();
    PARENT_FLOATS.with(|slot| slot.set(None));
}

/// The floats `with_parent_floats` left for the next vertical flow, taken
/// by a same-mode block container for its own block children
/// (`block::finish_vertical_flow`) before any descendant flow could.
pub(crate) fn take_parent_floats() -> Option<FloatContext> {
    PARENT_FLOATS.with(|slot| slot.take())
}

thread_local! {
    static ESCAPING_FLOATS: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

/// Whether `node`'s logical pass runs in a box that does not establish a
/// block formatting context, so its floats escape into the parent's vertical
/// flow (`collect_escaped_vertical_floats`) and do not extend its block size
/// (CSS 2.1 §10.6.3; WPT css-writing-modes `float-lft-orthog-htb-in-vrl-002`:
/// a 40px vertical-rl block holding a 220px horizontal float stays 40px wide).
pub(crate) fn floats_escape(node: &WebCore) -> bool {
    ESCAPING_FLOATS.with(|slot| slot.get()) == Some(node.node_id)
}

/// A logical-axes pass is running, so geometry is not yet physical.
pub(crate) fn in_logical_flow() -> bool {
    LOGICAL_FLOW.with(|flow| flow.get()).is_some()
}

impl LogicalFlow {
    fn enter(mode: WritingMode) -> Self {
        Self(LOGICAL_FLOW.with(|flow| flow.replace(Some(mode))))
    }
}

impl Drop for LogicalFlow {
    fn drop(&mut self) {
        LOGICAL_FLOW.with(|flow| flow.set(self.0));
    }
}

/// An inline box's resolved edges in the current flow's logical axes.
pub(crate) fn logical_inline_box(physical: ResolvedBox) -> ResolvedBox {
    let Some(mode) = LOGICAL_FLOW.with(|flow| flow.get()) else { return physical };
    let edges = |values: [f32; 4]| logical_edges(mode, values);
    let [mt, mr, mb, ml] = edges([physical.margin_top, physical.margin_right, physical.margin_bottom, physical.margin_left]);
    let [pt, pr, pb, pl] = edges([physical.padding_top, physical.padding_right, physical.padding_bottom, physical.padding_left]);
    let [bt, br, bb, bl] = edges([physical.border_top, physical.border_right, physical.border_bottom, physical.border_left]);
    ResolvedBox {
        margin_top: mt, margin_right: mr, margin_bottom: mb, margin_left: ml,
        padding_top: pt, padding_right: pr, padding_bottom: pb, padding_left: pl,
        border_top: bt, border_right: br, border_bottom: bb, border_left: bl,
        ..physical
    }
}

fn logical_edges(mode: WritingMode, physical: [f32; 4]) -> [f32; 4] {
    let [top, right, bottom, left] = physical;
    match mode {
        WritingMode::VerticalRL | WritingMode::SidewaysRL => [right, bottom, left, top],
        WritingMode::VerticalLR => [left, bottom, right, top],
        WritingMode::SidewaysLR => [left, top, right, bottom],
        WritingMode::HorizontalTB => physical,
    }
}

/// The scrollbar gutters of a vertical flow, physical `[top, right, bottom,
/// left]`, from the same sources as every other formatter: the vertical
/// bar's on the right (`vertical_scrollbar_gutters`), which take block-axis
/// space, and the horizontal bar's and the stable inline-axis gutters at the
/// top and bottom (`WebCore::vertical_mode_inline_gutters_with`), which take
/// inline-axis space. Scrollbars stay physical in every writing mode
/// (css-overflow-3 §3; CSS 2.1 §11.1.1). `auto_bars` says whether the
/// `overflow-x`/`overflow-y: auto` bars show.
fn scroll_gutters(engine: &LayoutEngine, node: &WebCore, (auto_x, auto_y): (bool, bool)) -> [f32; 4] {
    let (left, right) = crate::layout::vertical_scrollbar_gutters(engine, node, auto_y);
    let (top, bottom) = node.vertical_mode_inline_gutters_with(auto_x);
    [top, right, bottom, left]
}

/// `split`: an inline box of the flow holds a block (`prepare_split_blocks`).
///
/// An `overflow: auto` bar shows once the laid-out flow overflows its
/// scrollport (`WebCore::auto_inline_bar_shown`, `scrollbar_gutter_widths`,
/// the readers paint and scrolling use); the flow is laid out again between
/// the gutters it then needs. A bar only shortens the flow, so it is never
/// taken away again, and two more passes settle both bars.
pub(super) fn layout(engine: &LayoutEngine, node: &mut WebCore, physical: &ResolvedBox, c: &Constraints,
    split: bool) -> f32 {
    let overflow = node.used_overflow();
    let auto = (overflow.0 == Overflow::Auto, overflow.1 == Overflow::Auto);
    let parent_floats = (auto.0 || auto.1).then(|| PARENT_FLOATS.with(|slot| slot.take())).flatten();
    let mut bars = (false, false);
    for pass in 0.. {
        if auto.0 || auto.1 { PARENT_FLOATS.with(|slot| slot.set(parent_floats.clone())); }
        let height = layout_pass(engine, node, physical, c, split, bars);
        // The horizontal bar is judged against the port this pass laid the
        // flow out in; the vertical bar takes block-axis space here, so it
        // goes first when both turn on (`settle_auto_bars`). Judged in the
        // same pass, the never-removed bottom gutter shortened the inline
        // axis of a vertical-rl `rtl` scroller and lifted its line 10px off
        // its inline-start (bottom) edge with no bar painted (WPT
        // css-flexbox `scrollbars-auto` reference; Chrome 157 puts the
        // first box at y 65 = 2 + 100 - 3 - 34).
        let shown = crate::layout::settle_auto_bars(bars,
            (bars.0 || (auto.0 && node.auto_inline_bar_shown()),
                bars.1 || (auto.1 && node.scrollbar_gutter_widths() != (0.0, 0.0))),
            false);
        if shown == bars || pass == 2 { return height; }
        bars = shown;
    }
    unreachable!()
}

fn layout_pass(engine: &LayoutEngine, node: &mut WebCore, physical: &ResolvedBox, c: &Constraints,
    split: bool, auto_bars: (bool, bool)) -> f32 {
    node.layout.set_inline_flow_geometry(None);
    let mode = node.style.text.writing_mode;
    let font = c.parent_font_px;
    let root_font = c.root_font_px;
    // css-writing-modes-4 §7.3: an indefinite containing height leaves the
    // limit its parent derived from max-height and the ICB.
    let available_inline = (c.available_height.or(c.orthogonal_inline_limit).unwrap_or_else(|| {
        // The ICB fallback reads the viewport: a resize relays this box out.
        crate::types::length::note_layout_viewport_read();
        engine.viewport_h
    }) - physical.v_space()).max(0.0);
    // A keyword block size resolved physically against horizontal content.
    let block_size = physical.content_width.filter(|_| node.style.box_.width.intrinsic().is_none());
    // The flow lays out between the scrollbar gutters, which stand in its
    // logical padding edges (the engine keeps them inside `content_rect`,
    // between the padding and the content).
    let gutters = scroll_gutters(engine, node, auto_bars);
    let [gutter_bs, gutter_ie, gutter_be, gutter_is] = logical_edges(mode, gutters);
    let (inline_gutters, block_gutters) = (gutter_is + gutter_ie, gutter_bs + gutter_be);
    let flow_block_basis = (block_size.unwrap_or((c.available_width - physical.h_space()).max(0.0))
        - block_gutters).max(0.0);
    let mut atomics = Vec::new();
    let mut float_shapes = Vec::new();
    let mut baselines = Vec::new();
    prepare_atomics(engine, node, mode, flow_block_basis,
        Some((physical.content_height.unwrap_or(available_inline) - inline_gutters).max(0.0)),
        node.style.font_size_px(font, root_font), root_font, &mut atomics, &mut float_shapes, &mut baselines);
    let _baselines = AtomicBaselines::enter(baselines);
    let items = items(engine, node, font, root_font);
    // A keyword height resolved physically against horizontal content; the
    // logical inline size comes from the vertical items instead.
    let definite = physical.content_height.filter(|_| node.style.box_.height.intrinsic().is_none())
        .or_else(|| orthogonal_percentage_inline(engine, node, physical, c.orthogonal_inline_limit, font, root_font));
    // An auto inline size fits the content and grows by the inline-axis
    // gutters; a definite one gives them up.
    let natural_inline = match definite {
        Some(size) => size,
        None => inline_size(engine, node, &items, font, root_font, (available_inline - inline_gutters).max(0.0), None)
            + inline_gutters,
    };
    let (minimum, maximum) = engine.resolved_content_height_limits(
        &node.style, physical, c.available_height, font, root_font);
    let maximum = if definite.is_none() {
        orthogonal_cell_inline_max(engine, &node.style, physical, c.available_height, font, root_font, minimum, maximum)
    } else { maximum };
    let used_inline = natural_inline.clamp(minimum, maximum);
    let flow_inline = (used_inline - inline_gutters).max(0.0);
    let mut split_blocks = Vec::new();
    let mut prepared_slots = Vec::new();
    if split {
        let child_font = node.style.font_size_px(font, root_font);
        let slot_inline = if crate::layout::block::establishes_column_context(&node.style) && split_inline_columns(node) {
            crate::layout::block::column_metrics(engine, &node.style, flow_inline, child_font, root_font).width
        } else { flow_inline };
        prepare_split_blocks(engine, node, mode, flow_block_basis, slot_inline,
            child_font, root_font, &mut split_blocks, &mut prepared_slots);
    }
    let [mt, mr, mb, ml] = logical_edges(mode,
        [physical.margin_top, physical.margin_right, physical.margin_bottom, physical.margin_left]);
    let [pt, pr, pb, pl] = logical_edges(mode,
        [physical.padding_top, physical.padding_right, physical.padding_bottom, physical.padding_left]);
    let [bt, br, bb, bl] = logical_edges(mode,
        [physical.border_top, physical.border_right, physical.border_bottom, physical.border_left]);
    let logical = ResolvedBox {
        margin_top: mt, margin_right: mr, margin_bottom: mb, margin_left: ml,
        padding_top: pt + gutter_bs, padding_right: pr + gutter_ie,
        padding_bottom: pb + gutter_be, padding_left: pl + gutter_is,
        border_top: bt, border_right: br, border_bottom: bb, border_left: bl,
        content_width: Some(flow_inline), content_height: block_size.map(|size| (size - block_gutters).max(0.0)),
        minimum_content_height: 0.0,
    };
    // Only box sizing is projected. Typography, viewport units and computed
    // CSS stay in the original writing-mode context throughout shaping.
    let mut sizing = node.style.as_ref().clone();
    let box_ = &mut *sizing.box_;
    std::mem::swap(&mut box_.width, &mut box_.height);
    std::mem::swap(&mut box_.min_width, &mut box_.min_height);
    std::mem::swap(&mut box_.max_width, &mut box_.max_height);
    if box_.width.intrinsic().is_some() { box_.width = CssLength::Px(flow_inline); }
    if box_.height.intrinsic().is_some() { box_.height = CssLength::Auto; }
    // Percentage inline constraints were resolved above against the actual
    // physical height basis, not the orthogonal-flow fallback.
    sizing.box_.min_width = CssLength::Px(0.0);
    sizing.box_.max_width = CssLength::None;
    let border_box_extra = if node.style.box_.box_sizing == BoxSizing::BorderBox {
        physical.inner_h_space()
    } else { 0.0 };
    let physical_limit = |length: &CssLength| {
        (engine.res_len(length, font, c.available_width, root_font) - border_box_extra - block_gutters).max(0.0)
    };
    // The horizontal formatter resolves height constraints without a width
    // percentage basis. Resolve physical-width constraints before projection.
    sizing.box_.min_height = CssLength::Px(physical_limit(&node.style.box_.min_width));
    sizing.box_.max_height = if node.style.box_.max_width.is_none() || node.style.box_.max_width.is_auto() {
        CssLength::None
    } else { CssLength::Px(physical_limit(&node.style.box_.max_width)) };
    sizing.box_.box_sizing = BoxSizing::ContentBox;
    let margins = [&node.style.spacing.margin_top, &node.style.spacing.margin_right,
        &node.style.spacing.margin_bottom, &node.style.spacing.margin_left];
    let indices = if mode == WritingMode::SidewaysLR { [3, 0, 1, 2] }
        else if mode == WritingMode::VerticalLR { [3, 2, 1, 0] } else { [1, 2, 3, 0] };
    sizing.spacing.margin_top = margins[indices[0]].clone();
    sizing.spacing.margin_right = margins[indices[1]].clone();
    sizing.spacing.margin_bottom = margins[indices[2]].clone();
    sizing.spacing.margin_left = margins[indices[3]].clone();
    let mut constraints = Constraints::new(available_inline, 0.0, 0.0, font, root_font);
    constraints.available_height = Some(c.available_width);
    // Floats of the parent's flow shorten these lines (`with_parent_floats`);
    // otherwise the pass is its own formatting context.
    let mut parent_floats = PARENT_FLOATS.with(|slot| slot.take());
    constraints.force_independent_formatting_context = parent_floats.is_none();
    constraints.table_cell_measurement = c.table_cell_measurement;
    // The logical pass clamps offsets against logical extents; physical
    // offsets are clamped again once the extents are mapped below.
    let scroll_offsets = (node.layout.scroll_left, node.layout.scroll_top);
    let relatives;
    {
        let _central = CentralRoot::enter(engine, node, font, root_font);
        let _flow = LogicalFlow::enter(mode);
        let _float_shapes = LogicalFloatShapes::enter(float_shapes);
        let _slots = PreparedSlots::enter(prepared_slots);
        let all_upright = is_all_upright(&node.style);
        let _orientation = VerticalAdvances::enter(vertical_text_orientation(&node.style));
        // css-writing-modes-4 §5.1: `upright` makes the used direction ltr
        // and every character strong LTR for bidi. Chrome 154 keeps the
        // computed direction (rtl upright text sits at the bottom and Hebrew
        // still runs bottom-up); this follows the spec.
        // The scrollbar gutters stand in the logical edges above, so the
        // pass reserves none of its own: its horizontal-tb gutters would
        // land on the wrong axes.
        let gutterless = node.style.scrollbar_width_px() > 0.0
            && node.used_overflow() != (Overflow::Visible, Overflow::Visible);
        let computed = (all_upright || gutterless).then(|| {
            let computed = node.style.clone();
            let used = std::sync::Arc::make_mut(&mut node.style);
            if all_upright {
                used.text.direction = crate::types::Direction::LTR;
                used.box_.unicode_bidi = UnicodeBidi::Override;
            }
            if gutterless { used.scrollbar_width = "none".into(); }
            computed
        });
        relatives = StaticRelatives::take(node);
        let escapes = parent_floats.is_none() && !c.force_independent_formatting_context && node.tag != "html"
            && matches!(node.used_display(), Display::Block | Display::ListItem)
            && !crate::layout::block::node_establishes_bfc(node);
        let previous = ESCAPING_FLOATS.with(|slot| slot.replace(escapes.then_some(node.node_id)));
        layout_inline_pass(engine, node, &logical, &constraints, parent_floats.as_mut(), false, split, Some(&sizing));
        // css-text-4 §7.3 `text-group-align`: a second pass aligns the lines as a group.
        if let Some(guard) = crate::layout::inline_layout::TextGroupPass::after(node) {
            layout_inline_pass(engine, node, &logical, &constraints, parent_floats.as_mut(), false, split, Some(&sizing));
            drop(guard);
        }
        ESCAPING_FLOATS.with(|slot| slot.set(previous));
        if let Some(computed) = computed { node.style = computed; }
    }
    // css-inline-3 §4: trim the first/last line while the geometry is logical.
    if node.style.rare().text_box_trim != 0 {
        crate::layout::text_box_trim::trim_logical_flow(engine, node, &sizing, block_size.is_some());
    }
    // The content box holds the gutters around the flow; the one mapping
    // places the flow between them.
    let flow = node.layout.content_rect;
    let logical_content = Rect::new(flow.x - gutter_is, flow.y - gutter_bs,
        flow.w + inline_gutters, flow.h + block_gutters);
    let mapping = InlineFlowGeometry { writing_mode: mode, logical_content, upright: is_upright_flow(node) };
    // Measured from the flow and floored at its size: the scrollport's.
    let scroll_inline = node.layout.scroll_width;
    let scroll_block = node.layout.scroll_height;
    crate::layout::block::build_box_rects(node, physical,
        c.x + physical.margin_left + physical.border_left + physical.padding_left,
        c.y + physical.margin_top + physical.border_top + physical.padding_top,
        logical_content.h, logical_content.w, physical.margin_left, physical.margin_right);
    let content = node.layout.content_rect;
    for fragment in &mut node.layout.box_fragments { *fragment = mapping.physical_rect(content, *fragment); }
    if let Some(geometry) = node.layout.multicol.as_deref_mut() { map_column_geometry(geometry, &mapping, content); }
    let stitch = ColumnStitch::of(node, &mapping);
    let lines: Vec<Rect> = node.layout.line_cache.iter()
        .map(|line| Rect::new(line.x, line.y, line.width, line.height)).collect();
    let mut atomics = atomics.into_iter();
    // Out-of-flow boxes were positioned inside the logical pass; position
    // them again physically from their mapped static positions. A scroll
    // container's padding box ends at its scrollbars (CSS 2.1 §11.1.1).
    let positioned_cb = if crate::layout::establishes_positioned_containing_block(node) {
        let [top, right, bottom, left] = gutters;
        let padding = node.layout.padding_rect;
        Rect::new(padding.x + left, padding.y + top, (padding.w - left - right).max(0.0),
            (padding.h - top - bottom).max(0.0))
    } else { engine.pos_cb.get() };
    let flow = Flow { engine, mapping: &mapping, content, lines: &lines, positioned_cb, root_font,
        border: node.layout.border_rect, rtl: node.style.text.direction == crate::types::Direction::RTL,
        relatives: &relatives, columns: stitch.as_ref(), stitched_cb: false };
    struct Flow<'a> {
        engine: &'a LayoutEngine, mapping: &'a InlineFlowGeometry, content: Rect, lines: &'a [Rect],
        positioned_cb: Rect, root_font: f32, border: Rect, rtl: bool,
        /// The flow's columns (an inline-only vertical multicol), and
        /// whether `positioned_cb` is in their stitched frame.
        columns: Option<&'a ColumnStitch>, stitched_cb: bool,
        /// Relative boxes laid out as static ones until `StaticRelatives::restore`.
        relatives: &'a StaticRelatives,
    }
    fn map_descendants(node: &mut WebCore, flow: &Flow<'_>, font: f32, atomics: &mut std::vec::IntoIter<LayoutBox>,
        blocks: &mut std::vec::IntoIter<LayoutBox>) {
        let (mapping, content, lines) = (flow.mapping, flow.content, flow.lines);
        for child in node.effective_children_mut() {
            if child.used_display() == Display::None { continue; }
            if child.tag == "::marker" && is_out_of_flow(child) {
                crate::layout::layout_positioned(flow.engine, child, flow.positioned_cb, font, flow.root_font);
                place_outside_marker(child, flow.mapping, flow.content, flow.lines.first().copied(), flow.border, flow.rtl);
                continue;
            }
            if !child.is_text_node() && is_out_of_flow(child) {
                let bottom_edge = map_static_position(child, mapping, content, lines);
                match flow.columns.filter(|_| flow.stitched_cb) {
                    Some(columns) => columns.position(flow.engine, child, flow.positioned_cb, font, flow.root_font),
                    None => crate::layout::layout_positioned(flow.engine, child, flow.positioned_cb, font, flow.root_font),
                }
                if bottom_edge { place_static_bottom_edge(child); }
                continue;
            }
            if !child.is_text_node() && is_opaque_atomic(child) {
                if let Some(saved) = atomics.next() { place_atomic(child, saved, mapping, content, lines); }
                continue;
            }
            if is_split_block(child) {
                // Spans the flow's inline size between lines: its slot maps
                // directly, without the vertical-lr in-line mirroring.
                if let Some(saved) = blocks.next() {
                    let slot = child.layout.margin_rect;
                    restore_slot(child, saved, slot, mapping.physical_rect(content, slot), true);
                    if child.style.box_.position == Position::Relative {
                        let child_font = child.style.font_size_px(font, flow.root_font);
                        crate::layout::block::apply_relative_offset_in(flow.engine, child, child_font,
                            content.w, Some(content.h), flow.rtl, flow.root_font);
                    }
                }
                continue;
            }
            let layout = &mut child.layout;
            let physical = |rect: Rect| physical_in_line(mapping, content, lines, rect);
            layout.content_rect = physical(layout.content_rect);
            layout.padding_rect = physical(layout.padding_rect);
            layout.border_rect = physical(layout.border_rect);
            layout.margin_rect = physical(layout.margin_rect);
            for fragment in &mut layout.box_fragments { *fragment = physical(*fragment); }
            // The formatter grew an inline box by its physical left/right edges
            // along the logical inline axis; grow the mapped content areas by
            // their physical edges instead.
            if child.used_display() == Display::Inline && !child.is_text_node() {
                // Inline edges are the top and bottom; the logical left is
                // the bottom in sideways-lr.
                child.layout.vertical_inline_edges = true;
                child.layout.vertical_inline_edges_flipped = mapping.writing_mode == WritingMode::SidewaysLR;
                let rtl = child.style.text.direction == crate::types::Direction::RTL;
                let layout = &child.layout;
                let border = layout.box_fragments.iter().enumerate()
                    .map(|(index, fragment)| layout.inline_fragment_border_rect(*fragment, index, rtl))
                    .reduce(|a, b| {
                        let (x, y) = (a.x.min(b.x), a.y.min(b.y));
                        Rect::new(x, y, a.right().max(b.right()) - x, a.bottom().max(b.bottom()) - y)
                    });
                if let Some(border) = border {
                    let padding = Rect::new(border.x + layout.resolved_border_left, border.y + layout.resolved_border_top,
                        (border.w - layout.resolved_border_left - layout.resolved_border_right).max(0.0),
                        (border.h - layout.resolved_border_top - layout.resolved_border_bottom).max(0.0));
                    let margin = Rect::new(border.x - layout.resolved_margin_left, border.y - layout.resolved_margin_top,
                        border.w + layout.resolved_margin_left + layout.resolved_margin_right,
                        border.h + layout.resolved_margin_top + layout.resolved_margin_bottom);
                    let layout = &mut child.layout;
                    (layout.border_rect, layout.padding_rect, layout.margin_rect) = (border, padding, margin);
                }
            }
            let child_font = child.style.font_size_px(font, flow.root_font);
            // A positioned inline box is the containing block of its
            // out-of-flow descendants (CSS 2.1 §10.1 item 4), its padding
            // box as just mapped.
            if child.used_display() == Display::Inline && (crate::layout::establishes_positioned_containing_block(child)
                || flow.relatives.0.iter().any(|(id, _)| *id == child.node_id))
            {
                let stitched = flow.columns.and_then(|columns|
                    columns.inline_containing_rect(child, mapping.writing_mode, flow.rtl));
                let inner = Flow { stitched_cb: stitched.is_some(),
                    positioned_cb: stitched.unwrap_or_else(|| inline_containing_rect(child, mapping.writing_mode)), ..*flow };
                map_descendants(child, &inner, child_font, atomics, blocks);
            } else {
                map_descendants(child, flow, child_font, atomics, blocks);
            }
        }
    }
    map_descendants(node, &flow, node.style.font_size_px(font, root_font), &mut atomics,
        &mut split_blocks.into_iter());
    relatives.restore(engine, node, content, physical.content_height.map(|_| content.h),
        node.style.font_size_px(font, root_font), root_font);
    node.layout.scroll_width = scroll_block;
    node.layout.scroll_height = scroll_inline;
    (node.layout.scroll_left, node.layout.scroll_top) = scroll_offsets;
    // A `vertical-rl` scroller's origin is its right edge (block-start), so
    // offsets run negative and 0 shows the first columns
    // (`WebCore::scroll_origin_reversed`).
    crate::layout::clamp_scroll_offsets(engine, node, node.scrollport_content_width(),
        node.scrollport_content_height());
    node.layout.baseline = node.layout.border_rect.bottom();
    node.layout.resolved_content_width = content.w;
    node.layout.last_containing_width = c.available_width;
    node.layout.last_containing_height = c.available_height;
    node.layout.set_collapsed_margins(physical.margin_top, physical.margin_bottom);
    node.layout.set_inline_flow_geometry(Some(mapping));
    node.layout.margin_rect.h
}

/// The containing block a positioned inline box of a vertical flow gives
/// its out-of-flow descendants when it is split over lines (CSS 2.1 §10.1
/// item 4, css-position-3 §2.1): block-start and inline-start padding edges
/// of its first fragment, block-end and inline-end ones of its last, not
/// the union of the fragments (WPT css-position
/// `position-absolute-in-inline-006`; the horizontal case is
/// `inline_layout::inline_containing_rect`).
#[inline(never)]
fn inline_containing_rect(child: &WebCore, mode: WritingMode) -> Rect {
    let rtl = child.style.text.direction == Direction::RTL;
    inline_containing_rect_of(child, mode, &child.layout.box_fragments, rtl)
}

fn inline_containing_rect_of(child: &WebCore, mode: WritingMode, box_fragments: &[Rect], line_rtl: bool) -> Rect {
    let layout = &child.layout;
    let rtl = child.style.text.direction == Direction::RTL;
    let fragments: Vec<(usize, Rect)> = box_fragments.iter().copied().enumerate()
        .filter(|(_, rect)| rect.h > 0.0).collect();
    if fragments.len() < 2 { return layout.padding_rect; }
    let padding = |(index, fragment): (usize, Rect)| {
        let border = layout.inline_fragment_border_rect(fragment, index, rtl);
        let (top, bottom) = if line_rtl == rtl {
            (layout.resolved_border_top, layout.resolved_border_bottom)
        } else { (0.0, 0.0) };
        Rect::new(border.x + layout.resolved_border_left, border.y + top,
            (border.w - layout.resolved_border_left - layout.resolved_border_right).max(0.0),
            (border.h - top - bottom).max(0.0))
    };
    let (first, last) = (padding(fragments[0]), padding(fragments[fragments.len() - 1]));
    let (left, right) = if matches!(mode, WritingMode::VerticalRL | WritingMode::SidewaysRL) {
        (last.x, first.right())
    } else { (first.x, last.right()) };
    // Fragment edges are expressed in the line direction before applying the
    // out-of-flow box's insets in its own direction.
    let start_is_bottom = (mode == WritingMode::SidewaysLR) != line_rtl;
    let (top, bottom) = if start_is_bottom { (last.y, first.bottom()) } else { (first.y, last.bottom()) };
    Rect::new(left, top, (right - left).max(0.0), (bottom - top).max(0.0))
}

/// The columns of an inline-only vertical multicol, for its out-of-flow
/// boxes whose containing block is a positioned inline split over them
/// (css-break-3 §6, css-position-3 §2.1): that containing block is taken in
/// the stitched flow (each column continued past the previous one along
/// the block axis), the box is positioned there and then cut back into the
/// columns, one border-box fragment per column (WPT css-position
/// `position-absolute-in-inline-008a`; the horizontal flow does this in
/// `block::fragment_inline_column_oofs`).
struct ColumnStitch {
    /// Block-start edge of the first column (its right edge in -rl).
    origin: f32,
    /// Physical top of the first column, its inline length, and the signed
    /// y step to the next column.
    top: f32,
    length: f32,
    advance: f32,
    /// Block size of a column.
    height: f32,
    rl: bool,
}

impl ColumnStitch {
    fn of(node: &WebCore, mapping: &InlineFlowGeometry) -> Option<Self> {
        let row = node.layout.multicol.as_deref()?.rows.first()?;
        if row.column_axis != 1 || row.first_column.w <= 0.0 || row.column_advance[1] == 0.0 { return None; }
        let content = node.layout.content_rect;
        let first = Rect::new(content.x + row.first_column.x, content.y + row.first_column.y,
            row.first_column.w, row.first_column.h);
        let rl = matches!(mapping.writing_mode, WritingMode::VerticalRL | WritingMode::SidewaysRL);
        // A balanced row's fragmentainers are as long as its longest column
        // of lines, not the content box (WPT css-position
        // `position-absolute-in-inline-012`: three 40px columns in a 60px box).
        let balanced = (node.style.layout.column_fill != ColumnFill::Auto)
            .then(|| row.line_ranges.as_deref()).flatten().and_then(|ranges| ranges.iter()
                .filter_map(|range| node.layout.line_cache.get(range.end.checked_sub(1)?))
                .map(|line| line.y + line.height - mapping.logical_content.y).reduce(f32::max));
        let height = balanced.map_or(first.w, |height| height.min(first.w));
        if height <= 0.0 { return None; }
        Some(Self { origin: if rl { first.right() } else { first.x }, top: first.y, length: first.h,
            advance: row.column_advance[1], height, rl })
    }

    fn column_at(&self, y: f32) -> usize {
        let along = if self.advance > 0.0 { y - self.top } else { self.top + self.length - y };
        (along / self.advance.abs()).floor().max(0.0) as usize
    }

    /// The move from column `column` into the stitched flow.
    fn to_stitched(&self, column: usize) -> (f32, f32) {
        let k = column as f32;
        (if self.rl { -k * self.height } else { k * self.height }, -k * self.advance)
    }

    /// `child`'s containing rectangle in the stitched flow, when its
    /// fragments lie in more than one column.
    #[inline(never)]
    fn inline_containing_rect(&self, child: &WebCore, mode: WritingMode, line_rtl: bool) -> Option<Rect> {
        let columns: Vec<usize> = child.layout.box_fragments.iter()
            .map(|fragment| self.column_at(fragment.y + fragment.h / 2.0)).collect();
        if columns.iter().all(|column| *column == columns[0]) { return None; }
        let stitched: Vec<Rect> = child.layout.box_fragments.iter().zip(&columns).map(|(fragment, &column)| {
            let (dx, dy) = self.to_stitched(column);
            Rect::new(fragment.x + dx, fragment.y + dy, fragment.w, fragment.h)
        }).collect();
        Some(inline_containing_rect_of(child, mode, &stitched, line_rtl))
    }

    /// Lays `child` out against the stitched `cb`, then cuts it into the
    /// columns its block range reaches.
    #[inline(never)]
    fn position(&self, engine: &LayoutEngine, child: &mut WebCore, cb: Rect, font: f32, root_font: f32) {
        if let (Some(x), Some(y)) = (child.layout.abs_static_x, child.layout.abs_static_y) {
            let (dx, dy) = self.to_stitched(self.column_at(y));
            child.layout.abs_static_x = Some(x + dx);
            child.layout.abs_static_y = Some(y + dy);
        }
        crate::layout::layout_positioned(engine, child, cb, font, root_font);
        let rect = child.layout.border_rect;
        let start = if self.rl { self.origin - rect.right() } else { rect.x - self.origin };
        let end = start + rect.w;
        let first = ((start + 0.01) / self.height).floor().max(0.0) as usize;
        let last = (((end - 0.01) / self.height).floor().max(0.0) as usize).max(first);
        let back = |column: usize| { let (dx, dy) = self.to_stitched(column); (-dx, -dy) };
        let fragments: Vec<Rect> = (first..=last).filter_map(|column| {
            let lo = start.max(column as f32 * self.height);
            let hi = end.min((column + 1) as f32 * self.height);
            (hi > lo).then(|| {
                let (dx, dy) = back(column);
                let x = if self.rl { self.origin - hi } else { self.origin + lo };
                Rect::new(x + dx, rect.y + dy, hi - lo, rect.h)
            })
        }).collect();
        let (dx, dy) = back(first);
        crate::layout::shift_rects(child, dx, dy);
        child.layout.box_fragments = if fragments.len() > 1 { fragments } else { Vec::new() };
    }
}

#[cfg(test)]
#[test]
fn stitched_mixed_direction_inline_containing_block_uses_line_edges() {
    for (mode, rl) in [(WritingMode::VerticalLR, false), (WritingMode::VerticalRL, true)] {
        let (first_x, last_x, origin, box_x) = if rl { (40.0, 0.0, 60.0, -60.0) }
            else { (0.0, 40.0, 0.0, 0.0) };
        let columns = ColumnStitch { origin, top: 0.0, length: 80.0, advance: 80.0, height: 60.0, rl };
        for line_rtl in [false, true] {
            let mut relative = WebCore::new("span");
            let style = std::sync::Arc::make_mut(&mut relative.style);
            style.text.direction = if line_rtl { Direction::LTR } else { Direction::RTL };
            relative.layout.vertical_inline_edges = true;
            let (first_y, first_h, last_y, last_h) = if line_rtl { (20.0, 60.0, 120.0, 40.0) }
                else { (40.0, 40.0, 80.0, 80.0) };
            relative.layout.box_fragments = vec![Rect::new(first_x, first_y, 20.0, first_h),
                Rect::new(last_x, last_y, 20.0, last_h)];
            let area = columns.inline_containing_rect(&relative, mode, line_rtl).unwrap();
            assert_eq!(area, Rect::new(box_x, 40.0, 120.0, 40.0), "{mode:?}/{line_rtl}");
        }
    }
}

/// The logical pass recorded its column boxes relative to the logical
/// content origin, side by side along the logical x axis; turn them to the
/// physical frame, where they progress along y (down, or up in sideways-lr)
/// and the rules between them are horizontal.
#[inline(never)]
fn map_column_geometry(geometry: &mut MulticolGeometry, mapping: &InlineFlowGeometry, content: Rect) {
    let origin = mapping.logical_content;
    let relative = |rect: Rect| {
        let physical = mapping.physical_rect(content,
            Rect::new(rect.x + origin.x, rect.y + origin.y, rect.w, rect.h));
        Rect::new(physical.x - content.x, physical.y - content.y, physical.w, physical.h)
    };
    let sign = if mapping.writing_mode == WritingMode::SidewaysLR { -1.0 } else { 1.0 };
    for row in geometry.rows.iter_mut() {
        if row.column_axis != 0 { continue; }
        row.first_column = relative(row.first_column);
        row.column_advance = [0.0, sign * row.column_advance[0]];
        row.column_axis = 1;
    }
    if let Some(bounds) = &mut geometry.inline_bounds { *bounds = relative(*bounds); }
}

/// The in-flow `position: relative` boxes of a vertical flow, by node id in
/// tree order, with their computed styles. The logical pass would apply
/// their offsets along the logical axes; it lays them out as static boxes
/// instead, and the physical offsets apply once the flow is mapped back
/// (CSS 2.1 §9.4.3; WPT css-writing-modes `box-offsets-rel-pos-*`: relative
/// images in a vertical-rl line move by their physical `left`/`top`).
struct StaticRelatives(Vec<(u32, std::sync::Arc<ComputedStyle>)>);

impl StaticRelatives {
    fn take(node: &mut WebCore) -> Self {
        fn walk(node: &mut WebCore, out: &mut Vec<(u32, std::sync::Arc<ComputedStyle>)>) {
            for child in node.effective_children_mut() {
                if child.is_text_node() || child.used_display() == Display::None || is_out_of_flow(child) { continue; }
                if child.style.box_.position == Position::Relative
                    && (is_opaque_atomic(child) || child.used_display() == Display::Inline)
                {
                    out.push((child.node_id, child.style.clone()));
                    std::sync::Arc::make_mut(&mut child.style).box_.position = Position::Static;
                }
                // Split blocks were laid out before the pass with their descendants' offsets.
                if !is_opaque_atomic(child) && !is_split_block(child) { walk(child, out); }
            }
        }
        let mut out = Vec::new();
        walk(node, &mut out);
        Self(out)
    }

    fn restore(self, engine: &LayoutEngine, node: &mut WebCore, content: Rect, content_h: Option<f32>,
        font: f32, root_font: f32)
    {
        if self.0.is_empty() { return; }
        fn walk(engine: &LayoutEngine, node: &mut WebCore, saved: &mut std::iter::Peekable<std::vec::IntoIter<(u32, std::sync::Arc<ComputedStyle>)>>,
            content: Rect, content_h: Option<f32>, cb_rtl: bool, font: f32, root_font: f32)
        {
            for child in node.effective_children_mut() {
                if child.is_text_node() || child.used_display() == Display::None || is_out_of_flow(child) { continue; }
                let relative = saved.next_if(|(id, _)| *id == child.node_id).map(|(_, style)| child.style = style);
                let child_font = child.style.font_size_px(font, root_font);
                if !is_opaque_atomic(child) && !is_split_block(child) {
                    walk(engine, child, saved, content, content_h, cb_rtl, child_font, root_font);
                }
                if relative.is_some() {
                    crate::layout::block::apply_relative_offset_in(engine, child, child_font,
                        content.w, content_h, cb_rtl, root_font);
                }
            }
        }
        let cb_rtl = node.style.text.direction == Direction::RTL && !is_all_upright(&node.style);
        let mut saved = self.0.into_iter().peekable();
        walk(engine, node, &mut saved, content, content_h, cb_rtl, font, root_font);
    }
}

/// The column flow of a vertical multicol container with block children
/// (css-multicol-1 §2 with css-writing-modes-4 §7: columns progress along
/// the inline axis, physical y; the column height is the block size, the
/// physical width). The content is laid out once as an ordinary vertical
/// flow whose inline size is the column width. Its break opportunities
/// (each box's block-start edge, and each line start inside a box whose
/// lines the logical pass formats) cut the flow into pieces, which the same
/// planner the inline column flow uses (`inline_columns::fragment_lines_with_edges`:
/// fill or balance, `column-height`, forced breaks between runs) places in
/// columns. Each piece's content then moves to its column; a box with lines
/// over several columns is laid out again with that plan
/// (`PlannedLineColumns`, as the horizontal flow does for its split
/// children), and every box over several columns gets one border-box
/// fragment per column (css-break-3 §5.4 `slice`; WPT css-position
/// `multicol/static-position/vrl-*`). Direct screen spanners split column rows.
#[inline(never)]
pub(crate) fn layout_block_columns(engine: &LayoutEngine, node: &mut WebCore, rbox: &ResolvedBox, c: &Constraints,
    preferred_inline: Option<f32>, (auto_scrollbar_present, auto_inline_bar): (bool, bool), used_rule_width: f32) -> f32 {
    let mode = node.style.text.writing_mode;
    let font = c.parent_font_px;
    let root_font = c.root_font_px;
    let inline = preferred_inline.unwrap_or_else(|| {
        crate::types::length::note_layout_viewport_read();
        (c.available_height.unwrap_or(engine.viewport_h) - rbox.v_space()).max(0.0)
    });
    let crate::layout::block::ColumnMetrics { count, width: column_w, gap } =
        crate::layout::block::column_metrics(engine, &node.style, inline, font, root_font);
    let explicit_column_height = crate::layout::block::used_column_height(engine, &node.style, font, root_font);
    let column_limit = explicit_column_height.or(rbox.content_width);
    let balance = node.style.layout.column_fill != ColumnFill::Auto;
    let kind = engine.fragment_kind_of(node);
    let _fragmentation = engine.enter_fragmentation(kind);
    let pages = (kind == FragmentKind::Page).then(|| {
        engine.page_areas.borrow().clone().unwrap_or_else(|| {
            std::sync::Arc::new(crate::layout::paged::PageAreas::new(vec![
                (column_limit.unwrap_or(c.available_width), column_w),
            ]))
        })
    });
    // One pass as a plain vertical flow, the column width as its inline size.
    let computed = node.style.clone();
    {
        let flow = std::sync::Arc::make_mut(&mut node.style);
        flow.layout.column_count = None;
        flow.layout.column_width = CssLength::Auto;
        flow.layout.column_height = CssLength::Auto;
        let box_ = &mut *flow.box_;
        box_.box_sizing = BoxSizing::ContentBox;
        box_.height = CssLength::Px(column_w);
        box_.min_height = CssLength::Px(0.0);
        box_.max_height = CssLength::None;
        box_.width = CssLength::Auto;
        box_.min_width = CssLength::Px(0.0);
        box_.max_width = CssLength::None;
    }
    // Boxes an earlier pass sliced or planned into columns keep that
    // geometry; lay them out whole again.
    let can_layout_direct_spanners = kind == FragmentKind::Column && engine.paged.is_none()
        && explicit_column_height.is_none()
        && (rbox.content_width.is_none() || !crate::layout::block::column_wrap_applies(&computed));
    let mut has_direct_spanner = false;
    for child in node.effective_children_mut() {
        dirty_fragmented(child, 0);
        has_direct_spanner |= can_layout_direct_spanners && crate::layout::block::is_column_spanner(child);
    }
    let mut flow_box = *rbox;
    flow_box.content_height = Some(column_w);
    flow_box.content_width = None;
    node.layout.layout_dirty = true;
    crate::layout::block::layout_block_pass(engine, node, &flow_box, c, None, auto_scrollbar_present, auto_inline_bar);
    node.style = computed;
    let content = node.layout.content_rect;
    let rl = matches!(mode, WritingMode::VerticalRL | WritingMode::SidewaysRL);
    let start_is_bottom = (mode == WritingMode::SidewaysLR) != (node.style.text.direction == crate::types::Direction::RTL);
    let mut flow = ColumnFlow {
        rl, rtl: node.style.text.direction == crate::types::Direction::RTL,
        flow_start: if rl { content.right() } else { content.x },
        column_w, gap, column_h: column_limit.unwrap_or_default(), base_dx: 0.0,
        base_dy: if start_is_bottom { inline - column_w } else { 0.0 },
        advance: if start_is_bottom { -(column_w + gap) } else { column_w + gap },
        pages,
        kind,
        boundaries: Vec::new(), forced: Vec::new(), fluid: Vec::new(), placements: Vec::new(),
        overflowing_children: None,
        nested_flex_parts: None,
        absolute_spill_limit: None,
        writing_mode: mode,
        trailing_margins: Vec::new(), forced_sides: Vec::new(), blanks: Vec::new(),
        first_page_left: if kind == FragmentKind::Page { engine.page_side_at(0) } else { None },
    };
    let wrapper = if can_layout_direct_spanners && !has_direct_spanner {
        single_vertical_spanner_wrapper(node)
    } else { None };
    let plain_row = !has_direct_spanner && wrapper.is_none();
    if !plain_row
        && let Some(height) = layout_direct_column_spanners(
            engine, node, rbox, c, inline, count, balance, used_rule_width, &flow, wrapper,
        )
    {
        return height;
    }
    if kind == FragmentKind::Column && engine.paged.is_none() && !balance && column_limit.is_some() {
        flow.absolute_spill_limit = Some(count as usize);
    }
    let relative_moves = if plain_row && kind == FragmentKind::Column
        && engine.paged.is_none() && column_limit.is_some()
    {
        take_column_relative_moves(engine, node, font, root_font)
    } else { Vec::new() };
    let (used, longest) = plan_block_column_row(
        engine, node.effective_children().iter(), &mut flow, count as usize, balance, column_limit, None,
    );
    if kind == FragmentKind::Page {
        engine.record_blank_pages(flow.blanks.iter().copied());
    }
    let column_h = flow.column_h;
    let block_size = rbox.content_width.unwrap_or(if column_limit.is_some() { column_h } else { longest.min(column_h) });
    flow.base_dx = if rl { block_size - content.w } else { 0.0 };
    if !flow.placements.is_empty() {
        place_in_columns(engine, node, &flow, font, root_font, 0, kind == FragmentKind::Page, None);
    }
    if !relative_moves.is_empty() {
        restore_column_relative_moves(node, 0, true, &mut relative_moves.into_iter().peekable());
    }
    let margin_left = node.layout.border_rect.x - node.layout.margin_rect.x;
    let margin_right = node.layout.margin_rect.right() - node.layout.border_rect.right();
    crate::layout::block::build_box_rects(node, rbox, content.x, content.y, block_size, inline, margin_left, margin_right);
    // Out-of-flow children: their static positions move with the piece
    // holding them; the containing block is the final box.
    let containing = if crate::layout::establishes_positioned_containing_block(node) { node.layout.padding_rect }
        else { engine.pos_cb.get() };
    let own_font = node.style.font_size_px(font, root_font);
    for child in node.effective_children_mut() {
        if child.is_text_node() || child.used_display() == Display::None || !is_out_of_flow(child) { continue; }
        if let (Some(x), Some(y)) = (child.layout.abs_static_x, child.layout.abs_static_y) {
            let (dx, dy) = flow.shift_at(flow.offset_of(x), false);
            child.layout.abs_static_x = Some(x + dx);
            child.layout.abs_static_y = Some(y + dy);
        }
        crate::layout::layout_positioned(engine, child, containing, own_font, root_font);
    }
    node.layout.multicol = Some(Box::new(MulticolGeometry {
        nominal_column_count: count,
        used_rule_width,
        used_row_rule_width: 0.0,
        inline_bounds: None,
        rows: vec![MulticolRow {
            first_column: Rect::new(0.0, flow.base_dy, block_size, column_w),
            column_advance: [0.0, flow.advance],
            column_axis: 1,
            column_count: used.max(count as usize),
            row_gap_before: false,
            positioned_rule_height: 0.0,
            occupied_columns: vec![0..used].into_boxed_slice(),
            line_ranges: None,
        }].into_boxed_slice(),
    }));
    let content = node.layout.content_rect;
    crate::layout::update_scroll_extents_from_children(engine, node, content.x, content.y, content.w, content.h);
    node.layout.layout_dirty = false;
    node.layout.last_containing_width = c.available_width;
    node.layout.last_containing_height = c.available_height;
    node.layout.margin_rect.h
}

#[cfg(test)]
thread_local! {
    /// Clone layouts `multicol_block_extent` ran (`test_vertical_multicol`).
    pub(crate) static MULTICOL_EXTENT_LAYOUTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The block size (physical width) of a vertical multicol container with
/// block children, for intrinsic sizing: the extent of its planned columns
/// (css-multicol-1 §3.4, css-writing-modes-4 §7.3), from a layout of a clone
/// at `inline` (its content height, or the containing one). Memoized per
/// document pass by (node, inline size) on the engine; `None` for other boxes.
#[inline(never)]
pub(in crate::layout) fn multicol_block_extent(engine: &LayoutEngine, node: &WebCore, parent_font: f32,
    root_font: f32, containing_inline: Option<f32>) -> Option<f32>
{
    if node.style.text.writing_mode == WritingMode::HorizontalTB
        || !crate::layout::block::establishes_column_context(&node.style) || inline_columns(node)
        || node.has_layout_containment()
        || !matches!(node.used_display(), Display::Block | Display::FlowRoot | Display::ListItem | Display::InlineBlock)
    {
        return None;
    }
    let mut rbox = engine.res_box(&node.style, parent_font, 0.0, root_font);
    let inline = rbox.content_height.unwrap_or_else(|| containing_inline.map(|h| (h - rbox.v_space()).max(0.0))
        .unwrap_or_else(|| {
            crate::types::length::note_layout_viewport_read();
            (engine.viewport_h - rbox.v_space()).max(0.0)
        }));
    let key = (node.node_id, inline.to_bits());
    if let Some(&width) = engine.vertical_multicol_extent_memo.borrow().get(&key) { return Some(width); }
    #[cfg(test)]
    MULTICOL_EXTENT_LAYOUTS.with(|count| count.set(count.get() + 1));
    let mut copy = Box::new(node.clone());
    rbox.content_width = None;
    rbox.content_height = Some(inline);
    let mut c = Constraints::new(engine.viewport_w, 0.0, 0.0, parent_font, root_font);
    c.available_height = Some(inline + rbox.v_space());
    layout_block_columns(engine, &mut copy, &rbox, &c, Some(inline), (false, false), 0.0);
    let width = copy.layout.content_rect.w;
    engine.vertical_multicol_extent_memo.borrow_mut().insert(key, width);
    Some(width)
}

/// Marks a box sliced into column fragments, and the boxes holding one,
/// for layout (as `block::dirty_split_fragments` does for horizontal columns).
fn dirty_fragmented(node: &mut WebCore, depth: usize) -> bool {
    let mut found = (!node.layout.box_fragments.is_empty() || !node.layout.transform_fragments().is_empty())
        && !node.is_text_node() && node.used_display() != Display::Inline;
    if depth < 32 && node.layout.line_cache.is_empty() {
        for child in node.effective_children_mut() { found |= dirty_fragmented(child, depth + 1); }
    }
    if found { node.layout.layout_dirty = true; }
    found
}

#[derive(Clone, Copy)]
enum NestedFlexPart {
    ColumnFlex,
    MulticolItem { span: usize },
}

/// The planned vertical column flow (`layout_block_columns`). Offsets are
/// block-axis distances from the flow's block-start edge in the one-pass
/// layout; piece `k` runs from `boundaries[k]` to the next boundary and is
/// placed in column `placements[k].0`, `placements[k].1` below its top.
#[derive(Clone)]
struct ColumnFlow {
    rl: bool,
    rtl: bool,
    flow_start: f32,
    column_w: f32,
    gap: f32,
    column_h: f32,
    /// Moves the one-pass flow to the final block-start edge (-rl: right).
    base_dx: f32,
    /// The first column's offset from the content top (bottom-start flows).
    base_dy: f32,
    /// Signed physical y step from one column to the next.
    advance: f32,
    /// Pages retain the renderer's stacked sheet origins while their
    /// break capacity follows the vertical block axis.
    pages: Option<std::sync::Arc<crate::layout::paged::PageAreas>>,
    kind: FragmentKind,
    boundaries: Vec<f32>,
    /// Offsets of forced breaks (`break-before`/`break-after: column`).
    forced: Vec<f32>,
    forced_sides: Vec<(f32, bool)>,
    first_page_left: Option<bool>,
    blanks: Vec<usize>,
    /// Page-only adjoining margin ends and the corresponding border ends.
    trailing_margins: Vec<(f32, f32)>,
    /// Block ranges of empty boxes, which break wherever a column ends.
    fluid: Vec<(f32, f32)>,
    placements: Vec<(usize, f32)>,
    // The block end reached by in-flow descendants of an unfragmented box.
    // Addresses identify children only within this layout and placement pass.
    overflowing_children: Option<std::collections::HashMap<usize, f32>>,
    /// This plan's simple flex sequences and the nested items they split.
    nested_flex_parts: Option<std::collections::HashMap<usize, NestedFlexPart>>,
    /// Ordinary fixed-capacity columns already available for absolute spill.
    absolute_spill_limit: Option<usize>,
    writing_mode: WritingMode,
}

struct PlannedVerticalRow {
    children: std::ops::Range<usize>,
    flow: ColumnFlow,
    occupied_columns: usize,
    block_extent: f32,
}

/// An undecorated in-flow block can expose its direct spanners to the
/// owner without changing the DOM or starting a separate column flow.
fn single_vertical_spanner_wrapper(node: &WebCore) -> Option<usize> {
    let children = node.effective_children();
    let mut boxes = children.iter().enumerate().filter(|(_, child)|
        child.used_display() == Display::Block
            && child.effective_children().iter().any(crate::layout::block::is_column_spanner));
    let (index, wrapper) = boxes.next()?;
    if boxes.next().is_some() { return None; }
    let style = &wrapper.style;
    let sizes = &style.box_;
    if style.text.writing_mode != node.style.text.writing_mode || style.text.direction != node.style.text.direction
        || (sizes.position != Position::Static
            && column_absolute_containing_block(wrapper, node.style.text.writing_mode).is_none())
        || wrapper.has_css_replacement_image()
        || !matches!(sizes.width, CssLength::Auto) || !matches!(sizes.height, CssLength::Auto)
        || !matches!(sizes.min_width, CssLength::Auto) || !matches!(sizes.min_height, CssLength::Auto)
        || !sizes.max_width.is_none() || !sizes.max_height.is_none() || sizes.aspect_ratio.is_some()
        || wrapper.used_overflow() != (Overflow::Visible, Overflow::Visible)
        || crate::layout::block::node_establishes_bfc(wrapper)
        || crate::layout::establishes_fixed_positioned_containing_block(wrapper)
        || wrapper.has_width_containment() || wrapper.has_height_containment()
        || style.spacing != crate::types::SpacingStyle::initial()
        || style.border != crate::types::BorderGroup::initial()
        || style.background != crate::types::BackgroundGroup::initial()
        || style.effects != crate::types::EffectsGroup::initial() || !style.rare().filter.is_empty()
        || style.break_before.forces(FragmentKind::Column) || style.break_after.forces(FragmentKind::Column)
        || style.break_inside.avoids(FragmentKind::Column)
        || wrapper.shadow_root.is_some() || wrapper.skips_contents() || !wrapper.layout.line_cache.is_empty()
    {
        return None;
    }
    Some(index)
}

fn spanner_item_container(node: &WebCore, wrapper: Option<usize>) -> &WebCore {
    match wrapper { Some(index) => &node.effective_children()[index], None => node }
}

fn spanner_item_container_mut(node: &mut WebCore, wrapper: Option<usize>) -> &mut WebCore {
    match wrapper { Some(index) => &mut node.effective_children_mut()[index], None => node }
}

/// The row order exposes one wrapper's items in place. It carries no
/// ownership of render boxes and leaves the DOM paths unchanged.
#[derive(Clone, Copy)]
struct VerticalSpannerItems {
    nested: Option<(usize, usize)>,
    len: usize,
}

impl VerticalSpannerItems {
    fn new(node: &WebCore, wrapper: Option<usize>) -> Self {
        let outer = node.effective_children();
        let nested = wrapper.map(|index| (index, outer[index].effective_children().len()));
        let len = outer.len() + nested.map_or(0, |(_, count)| count - 1);
        Self { nested, len }
    }

    /// The original container, its child slot, and the end of that run.
    fn location(self, index: usize) -> (Option<usize>, usize, usize) {
        let Some((wrapper, count)) = self.nested else { return (None, index, self.len); };
        if index < wrapper { (None, index, wrapper) }
        else if index < wrapper + count { (Some(wrapper), index - wrapper, wrapper + count) }
        else { (None, index - count + 1, self.len) }
    }

    fn runs(self, mut indices: std::ops::Range<usize>)
        -> impl Iterator<Item = (Option<usize>, std::ops::Range<usize>)>
    {
        std::iter::from_fn(move || {
            if indices.is_empty() { return None; }
            let (parent, first, boundary) = self.location(indices.start);
            let end = boundary.min(indices.end);
            let slots = first..first + (end - indices.start);
            indices.start = end;
            Some((parent, slots))
        })
    }

    fn item(self, node: &WebCore, index: usize) -> &WebCore {
        let (parent, slot, _) = self.location(index);
        &spanner_item_container(node, parent).effective_children()[slot]
    }

    fn item_mut(self, node: &mut WebCore, index: usize) -> &mut WebCore {
        let (parent, slot, _) = self.location(index);
        &mut spanner_item_container_mut(node, parent).effective_children_mut()[slot]
    }
}

/// A direct spanner occupies the full inline span and separates column rows.
/// This screen path uses the natural column-width geometry for ordinary
/// children. Its row-local coordinates discard the preceding column-width
/// spanner measurement before the spanner is laid out at full inline size.
fn layout_direct_column_spanners(
    engine: &LayoutEngine,
    node: &mut WebCore,
    rbox: &ResolvedBox,
    c: &Constraints,
    inline: f32,
    count: u32,
    balance: bool,
    used_rule_width: f32,
    prototype: &ColumnFlow,
    wrapper: Option<usize>,
) -> Option<f32> {
    let items = VerticalSpannerItems::new(node, wrapper);
    let is_spanner = crate::layout::block::is_column_spanner;
    let participates = |child: &WebCore| !child.is_text_node()
        && child.used_display() != Display::None && !is_out_of_flow(child);
    let spanners: Vec<_> = (0..items.len)
        .filter(|&index| {
            let child = items.item(node, index);
            participates(child) && is_spanner(child)
        }).collect();
    if spanners.is_empty() { return None; }

    // Test the absolute descendants of an ordinary row item before
    // committing to the row-local placement path.
    fn contains_positioned_descendant(child: &WebCore) -> bool {
        let mut pending: Vec<_> = child.effective_children().iter().collect();
        while let Some(descendant) = pending.pop() {
            if descendant.used_display() == Display::None { continue; }
            if is_out_of_flow(descendant) { return true; }
            pending.extend(descendant.effective_children());
        }
        false
    }

    // A neutral relative block establishes the containing block for its
    // direct absolute boxes. They can share the stitched row coordinates
    // when their borders are wholly within that containing block.
    fn supports_positioned_children(child: &WebCore, mode: WritingMode) -> bool {
        let Some(containing) = column_absolute_containing_block(child, mode) else { return false; };
        if !has_breakable_children(child, FragmentKind::Column) { return false; }
        child.effective_children().iter().all(|descendant| {
            if descendant.used_display() == Display::None { return true; }
            if !is_out_of_flow(descendant) { return !contains_positioned_descendant(descendant); }
            column_absolute_fits(descendant, containing, mode)
        })
    }

    // Non-stretch spans need the block owner's full inline positioning
    // rule. This branch can keep the physical y origin for full-span boxes.
    if spanners.iter().any(|&index| {
        let child = items.item(node, index);
        let sizes = &child.style.box_;
        let margins = &child.style.spacing;
        !matches!(sizes.height, CssLength::Auto)
            || !matches!(sizes.min_height, CssLength::Auto)
            || !sizes.max_height.is_none()
            || sizes.aspect_ratio.is_some()
            || margins.margin_top.is_auto()
            || margins.margin_bottom.is_auto()
            || child.layout.resolved_margin_top != 0.0
            || child.layout.resolved_margin_bottom != 0.0
            || child.is_atomic_inline_replaced()
            || child.has_height_containment()
    }) { return None; }

    let mode = node.style.text.writing_mode;
    let wrapper_absolute_cb = wrapper.and_then(|index|
        column_absolute_containing_block(&node.effective_children()[index], mode));
    let mut positioned = Vec::new();
    for index in 0..items.len {
        let child = items.item(node, index);
        if child.used_display() == Display::None || !is_out_of_flow(child) { continue; }
        let (parent, _, _) = items.location(index);
        let containing = wrapper_absolute_cb.filter(|_| parent == wrapper)?;
        if !column_absolute_fits(child, containing, mode) { return None; }
        // Pick the row using the already positioned, unfragmented border
        // rect. Tree order alone cannot tell which side of a spanner
        // contains an absolute child.
        let (start, end) = prototype.block_range(child.layout.border_rect);
        let row = spanners.partition_point(|&index|
            prototype.block_range(items.item(node, index).layout.border_rect).1 <= start + 0.01);
        if start >= end - 0.01 || spanners.get(row).is_some_and(|&index|
            prototype.block_range(items.item(node, index).layout.border_rect).0 < end - 0.01)
        {
            return None;
        }
        positioned.push((index, row));
    }
    if (0..items.len).any(|index| {
        let child = items.item(node, index);
        if child.is_text_node() { return !child.text.chars().all(char::is_whitespace); }
        participates(child) && (
            child.style.text.writing_mode != mode
                || !matches!(child.used_display(), Display::Block | Display::FlowRoot | Display::ListItem)
                || child.style.box_.float != Float::None
                || child.layout.resolved_margin_left != 0.0
                || child.layout.resolved_margin_right != 0.0
                || if child.style.box_.position == Position::Static {
                    contains_positioned_descendant(child)
                } else {
                    wrapper.is_some() || is_spanner(child) || !supports_positioned_children(child, mode)
                }
        )
    }) { return None; }

    let content = node.layout.content_rect;
    let owner_font = node.style.font_size_px(c.parent_font_px, c.root_font_px);
    let wrapper_font = wrapper.map_or(owner_font, |index|
        node.effective_children()[index].style.font_size_px(owner_font, c.root_font_px));
    let font_for = |parent: Option<usize>| if parent.is_some() { wrapper_font } else { owner_font };
    let wrapper_border = wrapper.map(|index| node.effective_children()[index].layout.border_rect);
    let mut spanner_extents = Vec::with_capacity(spanners.len());
    for &index in &spanners {
        let child = items.item_mut(node, index);
        let item_font = font_for(items.location(index).0);
        let mut constraints = Constraints::new(
            c.available_width, child.layout.margin_rect.x, content.y, item_font, c.root_font_px,
        );
        constraints.available_height = Some(inline);
        // The spanner fills the owner’s inline span while its percentage
        // basis remains the full containing inline size.
        let child_font = child.style.font_size_px(item_font, c.root_font_px);
        let mut child_box = engine.res_box_for_node(child, child_font, c.available_width, c.root_font_px);
        if child.style.box_parent_writing_mode != WritingMode::HorizontalTB {
            engine.resolve_percentage_edges_against(child, &mut child_box, child_font, c.root_font_px, inline);
        }
        constraints.forced_height = Some((inline - child_box.inner_v_space()).max(0.0));
        constraints.force_independent_formatting_context = true;
        child.layout.layout_dirty = true;
        engine.layout_box(child, &constraints);
        spanner_extents.push(child.layout.margin_rect.w);
    }
    let block_start = |rect: Rect| if prototype.rl { rect.right() } else { rect.x };
    let mut rows = Vec::with_capacity(spanners.len() + 1);
    let mut start = 0;
    let mut offset = 0.0;
    for end in spanners.iter().copied().chain(std::iter::once(items.len)) {
        let children_range = start..end;
        let source = &*node;
        let children = || items.runs(children_range.clone()).flat_map(move |(parent, slots)|
            spanner_item_container(source, parent).effective_children()[slots].iter());
        let mut flow = prototype.clone();
        let (occupied_columns, block_extent) = if let Some(first) = children().find(|child| participates(child)) {
            flow.flow_start = block_start(first.layout.margin_rect);
            let row_balance = balance || end < items.len;
            // A span consumes block space in the owner. When nothing is
            // left, use the same minimum progress as horizontal columns.
            let remaining = rbox.content_width.map(|width|
                (width - offset).max(crate::layout::block::MIN_SPLIT_COLUMN_HEIGHT));
            let (fill_height, balance_cap) = if row_balance { (None, remaining) }
                else { (remaining, None) };
            let (used, longest) = plan_block_column_row(
                engine, children(), &mut flow, count as usize, row_balance, fill_height, balance_cap,
            );
            (used, longest.min(flow.column_h))
        } else {
            (0, 0.0)
        };
        offset += block_extent;
        offset += spanner_extents.get(rows.len()).copied().unwrap_or(0.0);
        rows.push(PlannedVerticalRow { children: children_range, flow, occupied_columns, block_extent });
        start = end + 1;
    }
    let block_size = rbox.content_width.unwrap_or_else(||
        rows.iter().map(|row| row.block_extent).sum::<f32>() + spanner_extents.iter().sum::<f32>());
    let absolute_start = |offset| if prototype.rl { content.x + block_size - offset } else { content.x + offset };
    let mut offset = 0.0;
    let mut geometry_rows = Vec::with_capacity(rows.len());
    let mut wrapper_fragments = Vec::new();
    for (index, mut row) in rows.into_iter().enumerate() {
        let start = absolute_start(offset);
        let column_x = if prototype.rl { start - row.block_extent } else { start };
        if row.occupied_columns != 0 {
            row.flow.base_dx = start - row.flow.flow_start;
            if let Some(border) = wrapper_border {
                let covered = items.runs(row.children.clone())
                    .filter(|(parent, _)| parent.is_some())
                    .flat_map(|(parent, slots)| spanner_item_container(node, parent).effective_children()[slots].iter())
                    .filter(|child| participates(child))
                    .map(|child| row.flow.block_range(child.layout.margin_rect))
                    .reduce(|(start, end), (next_start, next_end)| (start.min(next_start), end.max(next_end)));
                if let Some((start, end)) = covered {
                    let fragments = row.flow.fragments(border, start, end);
                    if fragments.is_empty() && start < end {
                        let (dx, dy) = row.flow.shift_at(start, false);
                        let x = row.flow.flow_start + dx + if prototype.rl { -end } else { start };
                        wrapper_fragments.push(Rect::new(x, border.y + dy, end - start, border.h));
                    } else {
                        wrapper_fragments.extend(fragments);
                    }
                }
            }
            for (parent, slots) in items.runs(row.children) {
                let children = &mut spanner_item_container_mut(node, parent).effective_children_mut()[slots];
                let font = font_for(parent);
                if parent.is_some() && !positioned.is_empty() {
                    for ordinary in children.split_mut(is_out_of_flow) {
                        place_column_children(engine, ordinary, &row.flow, font, c.root_font_px, 0, false, None);
                    }
                } else {
                    place_column_children(engine, children, &row.flow, font, c.root_font_px, 0, false, None);
                }
            }
            for &(item, _) in positioned.iter().filter(|(_, row_index)| *row_index == index) {
                let child = std::slice::from_mut(items.item_mut(node, item));
                place_column_children(engine, child, &row.flow, wrapper_font, c.root_font_px,
                    0, false, wrapper_absolute_cb);
            }
        }
        geometry_rows.push(MulticolRow {
            first_column: Rect::new(column_x - content.x, row.flow.base_dy, row.block_extent, row.flow.column_w),
            column_advance: [0.0, row.flow.advance],
            column_axis: 1,
            column_count: row.occupied_columns.max(count as usize),
            row_gap_before: false,
            positioned_rule_height: 0.0,
            occupied_columns: if row.occupied_columns == 0 { Box::new([]) }
                else { vec![0..row.occupied_columns].into_boxed_slice() },
            line_ranges: None,
        });
        offset += row.block_extent;
        if let Some(&spanner) = spanners.get(index) {
            let child = items.item_mut(node, spanner);
            let dx = absolute_start(offset) - block_start(child.layout.margin_rect);
            crate::layout::shift_rects(child, dx, 0.0);
            offset += spanner_extents[index];
        }
    }
    if let Some(wrapper) = wrapper {
        let (_, first_span, _) = items.location(spanners[0]);
        publish_vertical_spanner_wrapper(engine, &mut node.effective_children_mut()[wrapper],
            wrapper_fragments, first_span, prototype.rl);
    }
    let margin_left = node.layout.border_rect.x - node.layout.margin_rect.x;
    let margin_right = node.layout.margin_rect.right() - node.layout.border_rect.right();
    crate::layout::block::build_box_rects(
        node, rbox, content.x, content.y, block_size, inline, margin_left, margin_right,
    );
    node.layout.multicol = Some(Box::new(MulticolGeometry {
        nominal_column_count: count,
        used_rule_width,
        used_row_rule_width: 0.0,
        inline_bounds: None,
        rows: geometry_rows.into_boxed_slice(),
    }));
    crate::layout::update_scroll_extents_from_children(
        engine, node, content.x, content.y, block_size, inline,
    );
    node.layout.layout_dirty = false;
    node.layout.last_containing_width = c.available_width;
    node.layout.last_containing_height = c.available_height;
    Some(node.layout.margin_rect.h)
}

/// Rebuild the wrapper's own fragments around, rather than across, spans.
fn publish_vertical_spanner_wrapper(engine: &LayoutEngine, wrapper: &mut WebCore,
    fragments: Vec<Rect>, first_span: usize, rl: bool) {
    let first = fragments.first().copied().unwrap_or_else(|| {
        let span = wrapper.effective_children()[first_span].layout.border_rect;
        Rect::new(if rl { span.right() } else { span.x }, span.y, 0.0, span.h)
    });
    let layout = &mut wrapper.layout;
    for rect in [&mut layout.content_rect, &mut layout.padding_rect, &mut layout.border_rect,
        &mut layout.margin_rect] { *rect = first; }
    layout.resolved_content_width = first.w;
    layout.box_fragments = if fragments.len() > 1 { fragments } else { Vec::new() };
    layout.layout_dirty = false;
    crate::layout::update_scroll_extents_from_children(engine, wrapper, first.x, first.y, first.w, first.h);
}

/// Plans the fragments of one unfragmented child range. The result is the
/// number of occupied columns and their maximum occupied block extent.
fn plan_block_column_row<'a>(
    engine: &LayoutEngine,
    children: impl Iterator<Item = &'a WebCore>,
    flow: &mut ColumnFlow,
    count: usize,
    balance: bool,
    column_limit: Option<f32>,
    balance_cap: Option<f32>,
) -> (usize, f32) {
    let mut total = 0.0f32;
    collect_breaks(engine, children, flow, &mut total, 0, false);
    flow.trailing_margins.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| b.1.total_cmp(&a.1)));
    // An empty box may break anywhere inside (css-break-3 §4.4 does not
    // make it monolithic): opportunities every 1/64 of it let the balancer
    // see it as divisible; the plan below adds the exact column ends.
    for &(start, end) in &flow.fluid.clone() {
        let step = ((end - start) / 64.0).max(1.0);
        let mut offset = start + step;
        while offset < end - 0.01 { flow.boundaries.push(offset); offset += step; }
    }
    // A balanced row may split a fluid box at the exact equal-share cut,
    // even when none of its sampled break opportunities lands there.
    if flow.kind == FragmentKind::Column && balance && column_limit.is_none()
        && flow.forced.is_empty() && count > 1 && total > 0.0
    {
        let share = total / count as f32;
        for &(start, end) in &flow.fluid {
            let first = ((start / share).floor() as usize).saturating_add(1);
            let last = ((end / share).ceil() as usize).min(count);
            for column in first..last {
                let cut = column as f32 * share;
                if cut > start && cut < end { flow.boundaries.push(cut); }
            }
        }
    }
    flow.boundaries.push(0.0);
    flow.forced.sort_by(f32::total_cmp);
    let mut column_h = None;
    let mut used = 1usize;
    for _ in 0..64 {
        flow.boundaries.sort_by(f32::total_cmp);
        flow.boundaries.dedup_by(|a, b| (*a - *b).abs() < 0.01);
        flow.boundaries.retain(|offset| *offset < total - 0.01 || *offset == 0.0);
        let height = *column_h.get_or_insert_with(|| {
            let height = plan_column_height(flow, total, count, balance, column_limit);
            balance_cap.map_or(height, |cap| height.min(cap))
        });
        flow.column_h = height;
        used = plan_columns(flow, total, count);
        // An empty box crossing a column end breaks there.
        let mut added = false;
        for index in 0..flow.fluid.len() {
            let (start, end) = flow.fluid[index];
            let (mut column, top) = flow.planned(start, false);
            let mut cut = start + (flow.capacity(column) - top);
            while flow.capacity(column) > 0.01 && cut < end - 0.01 {
                if !flow.boundaries.iter().any(|offset| (offset - cut).abs() < 0.01) {
                    flow.boundaries.push(cut);
                    added = true;
                    break;
                }
                column += 1;
                cut += flow.capacity(column);
            }
        }
        if !added { break; }
    }
    // An unconstrained block size is the longest column: with forced
    // breaks and `column-fill: auto` the flow is not one column long
    // (css-multicol-1 §7.1; WPT css-flexbox `flex-align-baseline-multicol-002`).
    let longest = {
        let pieces = flow_pieces(flow, total);
        flow.placements.iter().zip(&pieces).map(|(&(_, top), piece)| top + piece.height).fold(0.0f32, f32::max)
    };
    (used, longest)
}

/// The flow cut at its boundaries, one planner line per piece.
fn flow_pieces(flow: &ColumnFlow, total: f32) -> Vec<crate::types::LayoutLine> {
    flow.boundaries.iter().enumerate().map(|(index, &start)| {
        let end = flow.boundaries.get(index + 1).copied().unwrap_or(total);
        crate::types::LayoutLine { y: start, height: (end - start).max(0.0), ..Default::default() }
    }).collect()
}

/// Runs of pieces between forced breaks (css-break-3 §4.1); each starts a column.
fn flow_runs(flow: &ColumnFlow, pieces: &[crate::types::LayoutLine]) -> Vec<std::ops::Range<usize>> {
    let mut runs = Vec::new();
    let mut run_start = 0;
    for index in 1..pieces.len() {
        if flow.forced.iter().any(|offset| (offset - pieces[index].y).abs() < 0.01) {
            runs.push(run_start..index);
            run_start = index;
        }
    }
    runs.push(run_start..pieces.len());
    runs
}

/// The column height: the limit, the whole flow when filling, else the
/// tallest run balanced over its share of the columns.
fn plan_column_height(flow: &ColumnFlow, total: f32, count: usize, balance: bool, limit: Option<f32>) -> f32 {
    limit.unwrap_or_else(|| {
        if !balance { return total; }
        let pieces = flow_pieces(flow, total);
        let runs = flow_runs(flow, &pieces);
        let share = (count / runs.len()).max(1);
        runs.iter().map(|range| super::super::inline_columns::fragment_lines_with_edges(&pieces[range.clone()],
            share, true, None, 1, 1, Default::default()).height).fold(0.0f32, f32::max)
    }).max(0.0)
}

/// Places every piece with the shared column planner at `flow.column_h`;
/// returns the number of columns used.
fn plan_columns(flow: &mut ColumnFlow, total: f32, count: usize) -> usize {
    let pieces = flow_pieces(flow, total);
    let runs = flow_runs(flow, &pieces);
    flow.placements.clear();
    flow.blanks.clear();
    let mut first_column = 0usize;
    for range in runs {
        if flow.pages.is_some() {
            let side = flow.forced_sides.iter().rev().find(|(offset, _)|
                (*offset - pieces[range.start].y).abs() < 0.01).map(|&(_, left)| left);
            if first_column != 0 && crate::layout::paged::skips_page_side(flow.first_page_left, first_column, side) {
                flow.blanks.push(first_column);
                first_column += 1;
            }
            let mut column = first_column;
            let mut offset = 0.0;
            for index in range {
                let piece = &pieces[index];
                let capacity = flow.capacity(column);
                let mut height = piece.height;
                if offset > 0.0 && offset + height > capacity + 0.01 {
                    if flow.boundaries.get(index + 1).is_some_and(|&next| {
                        let at = flow.trailing_margins.partition_point(|&(end, _)| end < next - 0.01);
                        flow.trailing_margins.get(at).is_some_and(|&(end, border)| {
                            (end - next).abs() <= 0.01 && border >= piece.y - 0.01
                                && offset + border - piece.y <= capacity + 0.01
                        })
                    }) {
                        // Keep the preceding content when only its adjoining
                        // margin reaches beyond the page (CSS Break 3 §5.2).
                        height = capacity - offset;
                    } else {
                        column += 1;
                        offset = 0.0;
                    }
                }
                flow.placements.push((column, offset));
                offset += height;
            }
            first_column = column + 1;
            continue;
        }
        let plan = super::super::inline_columns::fragment_lines_with_edges(&pieces[range], count, false,
            Some(flow.column_h.max(0.01)), 1, 1, Default::default());
        let mut last = first_column;
        for placement in &plan.placements {
            last = last.max(first_column + placement.column);
            flow.placements.push((first_column + placement.column, placement.block_offset));
        }
        first_column = last + 1;
    }
    first_column.max(1)
}

impl ColumnFlow {
    fn capacity(&self, column: usize) -> f32 {
        self.pages.as_ref().map_or(self.column_h, |pages| pages.area(column).0.max(0.0))
    }

    fn origin(&self, column: usize) -> (f32, f32) {
        if let Some(pages) = &self.pages {
            let dx = if self.rl { pages.area(column).0 - pages.area(0).0 } else { 0.0 };
            (self.base_dx + dx, self.base_dy + pages.top(column))
        } else {
            (self.base_dx, self.base_dy + column as f32 * self.advance)
        }
    }

    fn block_range(&self, rect: Rect) -> (f32, f32) {
        if self.rl { (self.flow_start - rect.right(), self.flow_start - rect.x) }
        else { (rect.x - self.flow_start, rect.right() - self.flow_start) }
    }

    /// The block offset of a physical block-axis coordinate.
    fn offset_of(&self, x: f32) -> f32 {
        if self.rl { self.flow_start - x } else { x - self.flow_start }
    }

    /// The piece holding `offset` (its start; its end with `at_end`).
    fn piece(&self, offset: f32, at_end: bool) -> usize {
        let probe = if at_end { offset - 0.01 } else { offset + 0.01 };
        self.boundaries.partition_point(|start| *start <= probe).saturating_sub(1)
            .min(self.placements.len().saturating_sub(1))
    }

    /// Column and offset below its top where `offset` lands.
    fn planned(&self, offset: f32, at_end: bool) -> (usize, f32) {
        let piece = self.piece(offset, at_end);
        let (column, top) = self.placements[piece];
        (column, top + offset - self.boundaries[piece])
    }

    /// The physical move of the content of the piece holding `offset`.
    fn shift_at(&self, offset: f32, at_end: bool) -> (f32, f32) {
        let piece = self.piece(offset, at_end);
        let (column, top) = self.placements[piece];
        let back = self.boundaries[piece] - top;
        let (x, y) = self.origin(column);
        (x + if self.rl { back } else { -back }, y)
    }

    /// One border-box fragment per column a box from `start` to `end`
    /// reaches; `border` is its unmoved border box.
    fn fragments(&self, border: Rect, start: f32, end: f32) -> Vec<Rect> {
        let (first, from) = self.planned(start, false);
        let (last, to) = self.planned(end, true);
        if last <= first { return Vec::new(); }
        (first..=last).map(|column| {
            let lo = if column == first { from } else { 0.0 };
            let hi = if column == last { to } else { self.capacity(column).max(lo) };
            self.fragment_rect(border, column, lo, hi)
        }).collect()
    }

    fn fragment_rect(&self, border: Rect, column: usize, lo: f32, hi: f32) -> Rect {
        let (dx, dy) = self.origin(column);
        let x = self.flow_start + dx + if self.rl { -hi } else { lo };
        Rect::new(x, border.y + dy, (hi - lo).max(0.0), border.h)
    }

    /// Absolute overflow continues after the last occupied normal column
    /// while keeping normal-flow break opportunities untouched.
    fn absolute_spill_fragments(&self, border: Rect, start: f32, limit: usize) -> Vec<Rect> {
        let (column, from) = self.planned(start, false);
        let capacity = self.column_h;
        let end = from + border.w;
        let available = limit.saturating_sub(column);
        if !self.forced.is_empty() || !capacity.is_finite() || capacity <= 0.01
            || !end.is_finite() || from < 0.0 || from >= capacity
            || !self.placements.last().is_some_and(|&(last, _)| last == column)
            || end <= capacity + 0.01 || end > available as f32 * capacity + 0.01
        {
            return Vec::new();
        }
        let columns = ((end - 0.01) / capacity).ceil() as usize;
        (0..columns.min(available)).map(|index| {
            let lo = if index == 0 { from } else { 0.0 };
            let hi = (end - index as f32 * capacity).min(capacity);
            self.fragment_rect(border, column + index, lo, hi)
        }).collect()
    }
}

/// A vertical box: an orthogonal (horizontal) one is monolithic in a
/// vertical fragmentation context (css-writing-modes-4 §7.4).
fn parallel(child: &WebCore) -> bool {
    child.style.text.writing_mode != WritingMode::HorizontalTB
}

/// A box whose lines the logical pass formats, which may break between them.
fn has_breakable_lines(child: &WebCore, kind: FragmentKind) -> bool {
    parallel(child) && child.layout.inline_flow_geometry().is_some() && child.layout.line_cache.len() >= 2
        && !child.style.break_inside.avoids(kind)
        && matches!(child.used_display(), Display::Block | Display::FlowRoot | Display::ListItem)
}

/// A textless inline split around ordinary block children can share the
/// same column fragmentation as those blocks. Its relative position keeps
/// the absolute descendants in the inline's unbroken padding coordinates.
fn has_column_split_inline_children(child: &WebCore) -> bool {
    let mode = child.style.text.writing_mode;
    column_absolute_containing_block(child, mode)
        .is_some_and(|containing| column_split_inline_children_fit(child, containing))
}

fn column_split_inline_children_fit(child: &WebCore, containing: Rect) -> bool {
    let mode = child.style.text.writing_mode;
    if child.style.spacing != crate::types::SpacingStyle::initial()
        || child.style.border != crate::types::BorderGroup::initial()
        || child.style.text.white_space.preserves_spaces()
        || child.shadow_root.is_some() || child.skips_contents()
    {
        return false;
    }
    let mut has_block = false;
    for descendant in child.effective_children() {
        if descendant.used_display() == Display::None { continue; }
        if descendant.is_text_node() {
            if !descendant.text.chars().all(char::is_whitespace) { return false; }
        } else if is_out_of_flow(descendant) {
            if !column_absolute_fits(descendant, containing, mode) { return false; }
        } else {
            if descendant.style.text.writing_mode != mode
                || descendant.style.box_.position != Position::Static
                || descendant.style.box_.float != Float::None || descendant.style.layout.column_span_all
                || !is_empty_block(descendant, FragmentKind::Column)
            {
                return false;
            }
            has_block = true;
        }
    }
    has_block
}

/// A box whose block children may break between columns.
fn has_breakable_children(child: &WebCore, kind: FragmentKind) -> bool {
    if kind == FragmentKind::Column && child.used_display() == Display::Inline {
        return parallel(child) && child.layout.line_cache.is_empty()
            && child.layout.inline_flow_geometry().is_none()
            && !child.style.break_inside.avoids(kind) && has_column_split_inline_children(child);
    }
    parallel(child) && child.layout.line_cache.is_empty() && child.layout.inline_flow_geometry().is_none()
        && !child.style.break_inside.avoids(kind)
        && !crate::layout::block::establishes_column_context(&child.style)
        && matches!(child.used_display(), Display::Block | Display::FlowRoot | Display::ListItem)
        && child.effective_children().iter().any(|grandchild| !grandchild.is_text_node() && !is_out_of_flow(grandchild))
}

/// Line rectangles of a logical flow, as block-axis offset ranges.
fn line_offsets(child: &WebCore, flow: &ColumnFlow) -> Vec<(f32, f32)> {
    let Some(mapping) = child.layout.inline_flow_geometry() else { return Vec::new() };
    let content = child.layout.content_rect;
    child.layout.line_cache.iter().map(|line| flow.block_range(
        mapping.physical_rect(content, Rect::new(line.x, line.y, line.width, line.height)))).collect()
}

/// The last span of a nested multicol can start in the next outer column.
/// Keep the already laid-out leading row balanced and move it as a unit.
fn trailing_nested_column_span(child: &WebCore, flow: &ColumnFlow) -> Option<usize> {
    if !child.style.box_.width.is_auto() || child.style.break_inside.avoids_column()
        || child.style.spacing != SpacingStyle::initial() || child.style.border != BorderGroup::initial()
        || child.has_paint_containment() || child.has_width_containment()
        || child.used_overflow() != (Overflow::Visible, Overflow::Visible)
        || child.style.has_transform()
    {
        return None;
    }
    let [leading, trailing] = child.layout.multicol.as_ref()?.rows.as_ref() else {
        return None;
    };
    if leading.column_axis != 1 || leading.occupied_columns.is_empty()
        || !trailing.occupied_columns.is_empty() || leading.first_column.w > flow.column_h
    {
        return None;
    }
    let (index, span) = child.effective_children().iter().enumerate().rev().find(|(_, item)|
        !item.is_text_node() && item.used_display() != Display::None)?;
    if !crate::layout::block::is_column_spanner(span) || !span.style.break_inside.avoids_column()
        || span.style.text.writing_mode != flow.writing_mode
        || span.style.break_before != BreakValue::Auto || span.style.break_after != BreakValue::Auto
        || span.layout.margin_rect.w > flow.column_h
    {
        return None;
    }
    let (start, end) = flow.block_range(child.layout.border_rect);
    let (span_start, span_end) = flow.block_range(span.layout.margin_rect);
    (span_start > start + 0.01 && (span_start - start - leading.first_column.w).abs() < 0.01
        && (span_end - end).abs() < 0.01).then_some(index)
}

/// Admit a single in-order column flex sequence in screen columns. Its
/// nested multicol row and span supply a break opportunity within the item.
fn column_flex_has_nesting(child: &WebCore, flow: &ColumnFlow) -> bool {
    let style = &child.style;
    if flow.absolute_spill_limit.is_none() || child.used_display() != Display::Flex
        || style.layout.flex_direction != FlexDirection::Column || style.layout.flex_wrap != FlexWrap::Nowrap
        || !matches!(style.layout.justify_content, JustifyContent::Normal | JustifyContent::FlexStart)
        || !matches!(style.layout.row_gap, CssLength::Auto | CssLength::Zero | CssLength::Px(0.0))
        || !matches!(style.layout.gap, CssLength::Zero | CssLength::Px(0.0))
        || style.text.writing_mode != flow.writing_mode || style.break_inside.avoids_column()
        || style.box_.position != Position::Static || !style.box_.width.is_auto()
        || style.has_transform() || child.has_paint_containment() || child.has_width_containment()
        || style.spacing != SpacingStyle::initial() || style.border != BorderGroup::initial()
        || child.used_overflow() != (Overflow::Visible, Overflow::Visible)
    {
        return false;
    }
    let mut has_spanning_item = false;
    for item in child.effective_children() {
        if item.used_display() == Display::None { continue; }
        if item.is_text_node() {
            if item.text.chars().all(char::is_whitespace) { continue; }
            return false;
        }
        if item.style.layout.order != 0 || item.style.box_.position != Position::Static
            || item.style.text.writing_mode != flow.writing_mode
            || item.layout.resolved_margin_left != 0.0 || item.layout.resolved_margin_right != 0.0
        {
            return false;
        }
        has_spanning_item |= trailing_nested_column_span(item, flow).is_some();
    }
    has_spanning_item
}

/// The separate-border table can slice its existing geometry when its
/// rows all exceed a column and its cells have no content to reflow.
fn freely_fragmentable_column_table(table: &WebCore, flow: &ColumnFlow) -> bool {
    if flow.absolute_spill_limit.is_none() || table.used_display() != Display::Table
        || table.style.text.border_collapse || table.layout.border_rect.w <= flow.column_h
    {
        return false;
    }
    let mut pending = vec![table];
    let mut has_row = false;
    while let Some(part) = pending.pop() {
        let display = part.used_display();
        if display == Display::None { continue; }
        if part.is_text_node() {
            if part.text.chars().all(char::is_whitespace) { continue; }
            return false;
        }
        if part.style.text.writing_mode != flow.writing_mode
            || part.style.box_.position != Position::Static || part.style.box_.float != Float::None
            || part.used_overflow() != (Overflow::Visible, Overflow::Visible)
            || part.style.has_transform() || part.has_paint_containment()
            || part.style.break_before != BreakValue::Auto || part.style.break_after != BreakValue::Auto
            || part.style.break_inside.avoids_column() || part.style.layout.column_span_all
        {
            return false;
        }
        match display {
            Display::Table if std::ptr::eq(part, table) => {},
            Display::TableRowGroup | Display::TableColumnGroup | Display::TableColumn => {},
            Display::TableRow if part.layout.border_rect.w > flow.column_h => { has_row = true; }
            Display::TableCell | Display::TableHeaderCell | Display::TableCaption
                if part.effective_children().iter().all(|child| child.used_display() == Display::None
                    || child.is_text_node() && child.text.chars().all(char::is_whitespace))
                    && ["rowspan", "colspan"].iter().all(|name| !part.attributes.contains_key(*name)) => {},
            _ => return false,
        }
        pending.extend(part.effective_children().iter());
    }
    has_row
}

fn collect_breaks<'a>(engine: &LayoutEngine, children: impl Iterator<Item = &'a WebCore>,
    flow: &mut ColumnFlow, total: &mut f32, depth: usize, in_column_flex: bool) -> bool {
    let mut prior: Option<(f32, f32)> = None;
    let mut contains_out_of_flow = false;
    for child in children {
        if child.is_text_node() || child.used_display() == Display::None { continue; }
        if is_out_of_flow(child) {
            contains_out_of_flow = true;
            continue;
        }
        let (start, end) = flow.block_range(child.layout.border_rect);
        let (margin_start, margin_end) = flow.block_range(child.layout.margin_rect);
        if flow.kind == FragmentKind::Page {
            if let Some((previous_border, previous_margin)) = prior
                && previous_margin > previous_border + 0.01
                && (start - previous_margin).abs() <= 0.01
            {
                flow.trailing_margins.push((start, previous_border));
            }
            prior = Some((end, margin_end));
        }
        *total = total.max(margin_end).max(end);
        flow.boundaries.push(start);
        if engine.forced_break_before(child, flow.kind) {
            // A forced page break preserves the following block-start margin.
            let boundary = if flow.kind == FragmentKind::Page { margin_start.min(start) } else { start };
            flow.boundaries.push(boundary);
            flow.forced.push(boundary);
            if let Some(left) = engine.requested_page_side(flow.kind, child.style.break_before) {
                flow.forced_sides.push((boundary, left));
            }
        }
        if child.style.break_after.forces(flow.kind) {
            flow.forced.push(margin_end);
            flow.boundaries.push(margin_end);
            if let Some(left) = engine.requested_page_side(flow.kind, child.style.break_after) {
                flow.forced_sides.push((margin_end, left));
            }
        }
        let part = if in_column_flex {
            trailing_nested_column_span(child, flow).map(|span| NestedFlexPart::MulticolItem { span })
        } else if depth < 32 && column_flex_has_nesting(child, flow) {
            Some(NestedFlexPart::ColumnFlex)
        } else {
            None
        };
        if let Some(part) = part {
            flow.nested_flex_parts.get_or_insert_with(Default::default)
                .insert(std::ptr::from_ref(child).addr(), part);
        }
        if let Some(NestedFlexPart::MulticolItem { span }) = part {
            flow.boundaries.push(flow.block_range(child.effective_children()[span].layout.margin_rect).0);
        } else if has_breakable_lines(child, flow.kind) {
            for (line_start, _) in line_offsets(child, flow).into_iter().skip(1) { flow.boundaries.push(line_start); }
        } else if depth < 32 && (has_breakable_children(child, flow.kind) || part.is_some()) {
            let mut child_reach = start;
            let positioned = collect_breaks(engine, child.effective_children().iter(), flow, &mut child_reach,
                depth + 1, matches!(part, Some(NestedFlexPart::ColumnFlex)));
            contains_out_of_flow |= positioned;
            *total = total.max(child_reach);
            if flow.kind == FragmentKind::Column && !child.style.box_.width.is_auto()
                && child.used_overflow() == (Overflow::Visible, Overflow::Visible) && !child.has_paint_containment()
            {
                let (content_start, content_end) = flow.block_range(child.layout.content_rect);
                let tail = child_reach.max(content_start);
                if tail < content_end - 0.01 {
                    flow.boundaries.push(tail);
                    flow.fluid.push((tail, content_end));
                }
            }
            if flow.kind == FragmentKind::Column && !positioned && child_reach > end + 0.01
                && child.used_overflow() == (Overflow::Visible, Overflow::Visible) && !child.has_paint_containment()
            {
                flow.overflowing_children.get_or_insert_with(Default::default)
                    .insert(std::ptr::from_ref(child).addr(), child_reach);
            }
        } else if is_empty_block(child, flow.kind) || freely_fragmentable_column_table(child, flow) {
            flow.fluid.push((start, end));
        }
    }
    contains_out_of_flow
}

/// A block-level box with no in-flow content can break across columns.
fn is_empty_block(child: &WebCore, kind: FragmentKind) -> bool {
    let display = child.used_display();
    parallel(child) && child.layout.line_cache.is_empty() && !child.is_atomic_inline_replaced()
        && !child.style.break_inside.avoids(kind)
        && (matches!(display, Display::Block | Display::FlowRoot | Display::ListItem)
            || kind == FragmentKind::Column && display == Display::Flex)
        && child.effective_children().iter().all(|grandchild| grandchild.used_display() == Display::None
            || is_out_of_flow(grandchild)
            || (grandchild.is_text_node() && grandchild.text.chars().all(|c| c.is_ascii_whitespace())))
}

/// This pre-translation padding rect still shares the row coordinates of
/// the absolute children. Relative offsets and transformed subtrees need
/// their own coordinate mapping.
fn column_absolute_containing_block(child: &WebCore, mode: WritingMode) -> Option<Rect> {
    let sides = &child.style.box_;
    if !sides.left.is_auto() || !sides.right.is_auto() || !sides.top.is_auto() || !sides.bottom.is_auto() {
        return None;
    }
    column_relative_padding_rect(child, mode)
}

fn column_relative_padding_rect(child: &WebCore, mode: WritingMode) -> Option<Rect> {
    let style = &child.style;
    (style.box_.position == Position::Relative && style.text.writing_mode == mode
        && !style.has_transform() && child.used_overflow() == (Overflow::Visible, Overflow::Visible)
        && !child.has_paint_containment()).then_some(child.layout.padding_rect)
}

struct ColumnRelativeMove {
    id: u32,
    inline_style: Option<std::sync::Arc<ComputedStyle>>,
    offset: (f32, f32),
}

/// Plan with the in-flow border boxes, then apply the visual relative
/// offset to every published fragment (CSS Break 3, transforms and relative positioning).
fn take_column_relative_moves(
    engine: &LayoutEngine,
    node: &mut WebCore,
    font: f32,
    root_font: f32,
) -> Vec<ColumnRelativeMove> {
    fn walk(
        engine: &LayoutEngine,
        node: &mut WebCore,
        font: f32,
        root_font: f32,
        depth: usize,
        allow_inline: bool,
        out: &mut Vec<ColumnRelativeMove>,
    ) {
        let containing = node.layout.content_rect;
        let rtl = node.style.text.direction == Direction::RTL && !is_all_upright(&node.style);
        let own_font = node.style.font_size_px(font, root_font);
        for child in node.effective_children_mut() {
            if child.is_text_node() || child.used_display() == Display::None
                || is_out_of_flow(child) || !parallel(child)
            { continue; }
            let sides = &child.style.box_;
            let insets = [&sides.top, &sides.right, &sides.bottom, &sides.left];
            let mode = child.style.text.writing_mode;
            let inline = allow_inline && child.used_display() == Display::Inline
                && child.layout.line_cache.is_empty() && child.layout.inline_flow_geometry().is_none()
                && !child.style.break_inside.avoids(FragmentKind::Column);
            if sides.position == Position::Relative
                && insets.iter().any(|length| !length.is_auto())
                && insets.iter().all(|length| matches!(length, CssLength::Auto | CssLength::Zero | CssLength::Px(_)))
                && let Some(padding) = column_relative_padding_rect(child, mode)
                && (inline && column_split_inline_children_fit(child, padding)
                    || matches!(child.used_display(), Display::Block | Display::FlowRoot)
                        && sides.float == Float::None && !child.style.layout.column_span_all
                        && !crate::layout::block::establishes_column_context(&child.style)
                        && is_column_positioned_leaf(child, mode, Position::Relative))
            {
                let child_font = child.style.font_size_px(own_font, root_font);
                let (x, y) = crate::layout::block::relative_offset_in(
                    engine, child, child_font, containing.w, Some(containing.h), rtl, root_font);
                let inline_style = inline.then(|| {
                    // The split inline's absolute padding geometry shares
                    // these unshifted coordinates until the plan is published.
                    let saved = child.style.clone();
                    let style = &mut *std::sync::Arc::make_mut(&mut child.style).box_;
                    style.top = CssLength::Auto;
                    style.right = CssLength::Auto;
                    style.bottom = CssLength::Auto;
                    style.left = CssLength::Auto;
                    saved
                });
                out.push(ColumnRelativeMove { id: child.node_id, inline_style, offset: (x, y) });
                if x != 0.0 || y != 0.0 { crate::layout::shift_rects(child, -x, -y); }
            } else if allow_inline && depth + 1 < 32 && column_relative_ancestor(child) {
                // A transform maps the in-flow geometry in paint. Admit
                // only direct relative block leaves through this boundary.
                let allow_inline = !child.style.has_transform();
                walk(engine, child, own_font, root_font, depth + 1, allow_inline, out);
            }
        }
    }

    let mut moves = Vec::new();
    walk(engine, node, font, root_font, 0, true, &mut moves);
    moves
}

fn restore_column_relative_moves(
    node: &mut WebCore,
    depth: usize,
    allow_descend: bool,
    moves: &mut std::iter::Peekable<std::vec::IntoIter<ColumnRelativeMove>>,
) {
    for child in node.effective_children_mut() {
        if moves.peek().is_none() { return; }
        if child.is_text_node() || child.used_display() == Display::None
            || is_out_of_flow(child) || !parallel(child)
        { continue; }
        if let Some(movement) = moves.next_if(|next| next.id == child.node_id) {
            if let Some(style) = movement.inline_style { child.style = style; }
            let (x, y) = movement.offset;
            if x != 0.0 || y != 0.0 { crate::layout::shift_rects(child, x, y); }
        } else if allow_descend && depth + 1 < 32 && column_relative_ancestor(child) {
            let allow_descend = !child.style.has_transform();
            restore_column_relative_moves(child, depth + 1, allow_descend, moves);
        }
    }
}

fn column_relative_ancestor(child: &WebCore) -> bool {
    matches!(child.used_display(), Display::Block | Display::FlowRoot | Display::ListItem)
        && child.style.box_.position == Position::Static
        && child.used_overflow() == (Overflow::Visible, Overflow::Visible)
        && !child.has_paint_containment()
        && !crate::layout::block::establishes_column_context(&child.style)
}

fn is_column_positioned_leaf(child: &WebCore, mode: WritingMode, position: Position) -> bool {
    child.style.box_.position == position && child.style.text.writing_mode == mode
        && !child.style.has_transform() && is_empty_block(child, FragmentKind::Column)
        && child.effective_children().iter().all(|descendant| descendant.used_display() == Display::None
            || (descendant.is_text_node() && descendant.text.chars().all(char::is_whitespace)))
}

fn column_absolute_fits(child: &WebCore, containing: Rect, mode: WritingMode) -> bool {
    let border = child.layout.border_rect;
    is_column_positioned_leaf(child, mode, Position::Absolute)
        && border.x >= containing.x - 0.01 && border.right() <= containing.right() + 0.01
        && border.y >= containing.y - 0.01 && border.bottom() <= containing.bottom() + 0.01
}

/// A breakable parent with only absolute leaves can be laid out piece
/// by piece when each leaf fits in the unbroken containing block.
fn has_only_contained_absolute_children(child: &WebCore, containing: Rect, mode: WritingMode) -> bool {
    if !is_empty_block(child, FragmentKind::Column) { return false; }
    let mut children = child.effective_children().iter()
        .filter(|descendant| !descendant.is_text_node() && descendant.used_display() != Display::None);
    children.next().is_some_and(|first| column_absolute_fits(first, containing, mode))
        && children.all(|descendant| column_absolute_fits(descendant, containing, mode))
}

fn publish_positioned_spill(leaf: &mut WebCore, flow: &ColumnFlow, padding: Rect,
    (dx, dy): (f32, f32), limit: usize) {
    let style = &leaf.style.box_;
    if style.left.is_auto() && style.right.is_auto() { return; }
    let shifted = leaf.layout.border_rect;
    if shifted.y < padding.y - 0.01 || shifted.bottom() > padding.bottom() + 0.01 { return; }
    let (containing_start, containing_end) = flow.block_range(padding);
    let (shifted_start, shifted_end) = flow.block_range(shifted);
    if shifted_start < containing_start - 0.01 || shifted_start >= containing_end
        || shifted_end <= containing_end + 0.01 { return; }
    let border = Rect::new(shifted.x - dx, shifted.y - dy, shifted.w, shifted.h);
    let (start, _) = flow.block_range(border);
    let fragments = flow.absolute_spill_fragments(border, start, limit);
    if !fragments.is_empty() {
        leaf.layout.box_fragments = fragments;
    }
}

#[inline(never)]
fn place_absolute_spill(child: &mut WebCore, flow: &ColumnFlow, shift: (f32, f32), limit: usize) {
    let Some(padding) = column_absolute_containing_block(child, flow.writing_mode) else { return; };
    for leaf in child.effective_children_mut() {
        if leaf.used_display() != Display::None
            && is_column_positioned_leaf(leaf, flow.writing_mode, Position::Absolute)
        {
            publish_positioned_spill(leaf, flow, padding, shift, limit);
        }
    }
}

/// A direct absolute leaf can occupy later columns even when its 2D
/// transformed containing block fits entirely in the first one. The later
/// regions supply transform origins, and are separate from its border fragments.
#[inline(never)]
fn place_transformed_absolute_spill(
    owner: &mut WebCore,
    flow: &ColumnFlow,
    (dx, dy): (f32, f32),
    limit: usize,
) {
    if !matches!(owner.used_display(), Display::Block | Display::FlowRoot)
        || owner.style.box_.position != Position::Static || owner.style.text.writing_mode != flow.writing_mode
        || owner.used_overflow() != (Overflow::Visible, Overflow::Visible) || owner.has_paint_containment()
        || crate::layout::block::transform_keeps_whole(owner)
        || !owner.layout.line_cache.is_empty() || !flow.forced.is_empty()
    {
        return;
    }
    let owner_border = owner.layout.border_rect;
    let source_rect = |rect: Rect| Rect::new(rect.x - dx, rect.y - dy, rect.w, rect.h);
    let unshifted_owner = source_rect(owner_border);
    let (owner_start, _) = flow.block_range(unshifted_owner);
    let (owner_column, owner_offset) = flow.planned(owner_start, false);
    let padding = owner.layout.padding_rect;
    let mut children = owner.effective_children_mut().iter_mut()
        .filter(|child| !child.is_text_node() && child.used_display() != Display::None);
    let Some(leaf) = children.next() else { return };
    if children.next().is_some() || !is_column_positioned_leaf(leaf, flow.writing_mode, Position::Absolute) {
        return;
    }
    let leaf_border = leaf.layout.border_rect;
    if leaf_border.y < padding.y - 0.01 || leaf_border.bottom() > padding.bottom() + 0.01 {
        return;
    }
    let unshifted_leaf = source_rect(leaf_border);
    let (leaf_start, _) = flow.block_range(unshifted_leaf);
    let capacity = flow.column_h;
    let offset = owner_offset + leaf_start - owner_start;
    let available = limit.saturating_sub(owner_column);
    if !capacity.is_finite() || capacity <= 0.01 || !offset.is_finite() || offset < capacity
        || !leaf_border.w.is_finite() || leaf_border.w <= 0.01
        || offset + leaf_border.w > available as f32 * capacity + 0.01
    {
        return;
    }
    let skip = (offset / capacity).floor() as usize;
    let first_column = owner_column + skip;
    let leading = offset - skip as f32 * capacity;
    let end = leading + leaf_border.w;
    let count = ((end - 0.01) / capacity).ceil() as usize;
    if count == 0 || count >= u16::MAX as usize || count > limit.saturating_sub(first_column) {
        return;
    }

    let mut pieces = Vec::with_capacity(count);
    let mut transforms = Vec::with_capacity(count + 1);
    transforms.push(owner_border);
    for index in 0..count {
        let column = first_column + index;
        let start = if index == 0 { leading } else { 0.0 };
        let stop = (end - index as f32 * capacity).min(capacity);
        pieces.push(flow.fragment_rect(unshifted_leaf, column, start, stop));
        transforms.push(flow.fragment_rect(unshifted_owner, column, 0.0, capacity));
    }
    let first = pieces[0];
    let left = if flow.rl { first.right() - leaf_border.right() } else { first.x - leaf_border.x };
    crate::layout::shift_rects(leaf, left, first.y - leaf_border.y);
    leaf.layout.box_fragments = if pieces.len() > 1 { pieces } else { Vec::new() };
    owner.layout.set_transform_fragments(transforms);
}

#[inline(never)]
fn place_fixed_spill(engine: &LayoutEngine, child: &mut WebCore, flow: &ColumnFlow,
    shift: (f32, f32), limit: usize, (font_px, root_font_px): (f32, f32)) {
    if child.style.text.writing_mode != flow.writing_mode
        || child.used_overflow() != (Overflow::Visible, Overflow::Visible)
        || child.has_paint_containment()
        || !crate::layout::establishes_fixed_positioned_containing_block(child)
    {
        return;
    }
    // An identity transform establishes the containing block but has no
    // per-fragment transform origin to remap.
    let ctx = crate::types::TransformCtx {
        font_px, root_font_px,
        viewport_w: engine.viewport_w, viewport_h: engine.viewport_h,
    };
    if crate::renderer::transform_3d::local_matrix4(child, &child.style, &child.layout.border_rect, &ctx)
        != crate::types::MATRIX4_IDENTITY
    {
        return;
    }
    let padding = child.layout.padding_rect;
    let mut descendants: Vec<_> = child.effective_children_mut().iter_mut().collect();
    while let Some(descendant) = descendants.pop() {
        if descendant.is_text_node() || descendant.used_display() == Display::None
            || descendant.used_overflow() != (Overflow::Visible, Overflow::Visible)
            || crate::layout::establishes_fixed_positioned_containing_block(descendant)
        {
            continue;
        }
        if descendant.style.box_.position == Position::Fixed {
            if is_column_positioned_leaf(descendant, flow.writing_mode, Position::Fixed) {
                publish_positioned_spill(descendant, flow, padding, shift, limit);
            }
        } else {
            descendants.extend(descendant.effective_children_mut().iter_mut());
        }
    }
}

fn place_in_columns(engine: &LayoutEngine, node: &mut WebCore, flow: &ColumnFlow, font: f32, root_font: f32,
    depth: usize, inherited_page_icb: bool, absolute_containing: Option<Rect>) {
    let own_font = node.style.font_size_px(font, root_font);
    let page_icb = inherited_page_icb && !crate::layout::establishes_positioned_containing_block(node);
    place_column_children(engine, node.effective_children_mut(), flow, own_font, root_font, depth, page_icb,
        absolute_containing);
}

fn shift_column_box(node: &mut WebCore, dx: f32, dy: f32) {
    let layout = &mut node.layout;
    for rect in [&mut layout.content_rect, &mut layout.padding_rect, &mut layout.border_rect,
        &mut layout.margin_rect] {
        rect.x += dx;
        rect.y += dy;
    }
}

/// Use the table's already resolved box coordinates for the split. Its
/// caption and grid pieces are published separately, as in ordinary
/// table layout. Cell clips stay in the unsliced part's local coordinates.
fn place_column_table_parts(node: &mut WebCore, flow: &ColumnFlow) {
    let border = node.layout.border_rect;
    let (start, end) = flow.block_range(border);
    let fragments = if node.used_display() == Display::Table
        && let Some(&grid) = node.layout.box_fragments.first()
    {
        let (grid_start, grid_end) = flow.block_range(grid);
        let fragments = flow.fragments(grid, grid_start, grid_end);
        if fragments.is_empty() {
            let (dx, dy) = flow.shift_at(grid_start, false);
            vec![Rect::new(grid.x + dx, grid.y + dy, grid.w, grid.h)]
        } else {
            fragments
        }
    } else {
        flow.fragments(border, start, end)
    };
    let (dx, dy) = flow.shift_at(start, false);
    shift_column_box(node, dx, dy);
    node.layout.box_fragments = fragments;
    for child in node.effective_children_mut() {
        if !child.is_text_node() && child.used_display() != Display::None {
            place_column_table_parts(child, flow);
        }
    }
}

fn place_column_children(engine: &LayoutEngine, children: &mut [WebCore], flow: &ColumnFlow,
    own_font: f32, root_font: f32, depth: usize, page_icb: bool, absolute_containing: Option<Rect>)
{
    for child in children {
        if child.is_text_node() || child.used_display() == Display::None { continue; }
        let border = child.layout.border_rect;
        let (start, end) = flow.block_range(border);
        if is_out_of_flow(child) {
            // Explicit block-axis insets on the page ICB are already in
            // first-page coordinates. Static positions follow their flow.
            let style = &child.style.box_;
            if page_icb && style.position == Position::Absolute
                && !(style.left.is_auto() && style.right.is_auto())
            {
                continue;
            }
            let split = absolute_containing.is_some_and(|containing|
                column_absolute_fits(child, containing, flow.writing_mode));
            let (dx, dy) = flow.shift_at(start, false);
            crate::layout::shift_rects(child, dx, dy);
            if split {
                // Use the same capacities and inline column origins as the
                // containing row. The box occupies no in-flow space.
                child.layout.box_fragments = flow.fragments(border, start, end);
            }
            continue;
        }
        let fragments = flow.fragments(border, start, end);
        if !fragments.is_empty() && freely_fragmentable_column_table(child, flow) {
            place_column_table_parts(child, flow);
            continue;
        }
        let overflows_into_later_column = fragments.is_empty() && flow.overflowing_children.as_ref()
            .and_then(|children| children.get(&std::ptr::from_ref(&*child).addr()))
            .is_some_and(|&reach| flow.planned(reach, true).0 > flow.planned(end, true).0);
        if fragments.is_empty() && !overflows_into_later_column {
            let (dx, dy) = flow.shift_at(start, false);
            crate::layout::shift_rects(child, dx, dy);
            if let Some(limit) = flow.absolute_spill_limit {
                if child.style.box_.position == Position::Relative {
                    place_absolute_spill(child, flow, (dx, dy), limit);
                }
                if child.style.has_transform() {
                    place_transformed_absolute_spill(child, flow, (dx, dy), limit);
                    let font_px = child.style.font_size_px(own_font, root_font);
                    place_fixed_spill(engine, child, flow, (dx, dy), limit, (font_px, root_font));
                }
            }
            child.layout.box_fragments.clear();
            continue;
        }
        let part = flow.nested_flex_parts.as_ref()
            .and_then(|parts| parts.get(&std::ptr::from_ref(&*child).addr()));
        if let Some(&NestedFlexPart::MulticolItem { span }) = part {
            // The leading inner columns keep their balanced axis geometry.
            // Only the trailing span follows the next outer fragmentainer.
            let (dx, dy) = flow.shift_at(start, false);
            let span_start = flow.block_range(child.effective_children()[span].layout.margin_rect).0;
            let (span_dx, span_dy) = flow.shift_at(span_start, false);
            crate::layout::shift_rects(child, dx, dy);
            crate::layout::shift_rects(&mut child.effective_children_mut()[span], span_dx - dx, span_dy - dy);
            child.layout.box_fragments = fragments;
            continue;
        }
        let absolute_containing = if flow.kind == FragmentKind::Column {
            column_absolute_containing_block(child, flow.writing_mode)
        } else {
            None
        };
        let place_children = depth < 32 && (has_breakable_children(child, flow.kind)
            || matches!(part, Some(NestedFlexPart::ColumnFlex))
            || absolute_containing.is_some_and(|containing|
                has_only_contained_absolute_children(child, containing, flow.writing_mode)));
        if has_breakable_lines(child, flow.kind) {
            relayout_with_line_plan(engine, child, flow, (start, end), own_font, root_font);
        } else if place_children {
            // Its children move piece by piece; only its own box moves here.
            let (dx, dy) = flow.shift_at(start, false);
            shift_column_box(child, dx, dy);
            place_in_columns(engine, child, flow, own_font, root_font, depth + 1, page_icb,
                absolute_containing);
        } else {
            // Unbreakable and longer than its column: it overflows the column
            // it starts in (css-break-3 §4.4), sliced for paint.
            let (dx, dy) = flow.shift_at(start, false);
            crate::layout::shift_rects(child, dx, dy);
        }
        child.layout.box_fragments = fragments;
        if !place_children {
            stitch_out_of_flow(child, flow.rl);
        }
    }
}

/// css-break-3 §6 with css-position-3 §3: an out-of-flow box is positioned
/// in its fragmented containing block as if unfragmented, its fragments
/// stitched end to end, then moves into the fragment holding it. The box
/// was laid out against `fragmented`'s unbroken border box, which sits in
/// its first fragment; one placed past that fragment's block end moves to
/// the fragment its block-start edge falls in (WPT css-position
/// `multicol/vrl-*-in-multicols`: `inset-block-end: 0` in a 120px box over
/// two 60px columns lands at the end of the second).
#[inline(never)]
fn stitch_out_of_flow(fragmented: &mut WebCore, rl: bool) {
    let border = fragmented.layout.border_rect;
    let fragments = std::mem::take(&mut fragmented.layout.box_fragments);
    fn walk(node: &mut WebCore, border: Rect, fragments: &[Rect], rl: bool) {
        for child in node.effective_children_mut() {
            if child.is_text_node() || child.used_display() == Display::None { continue; }
            if !is_out_of_flow(child) {
                walk(child, border, fragments, rl);
                continue;
            }
            let rect = child.layout.border_rect;
            let offset = if rl { border.right() - rect.right() } else { rect.x - border.x };
            let mut stitched = 0.0f32;
            for (index, fragment) in fragments.iter().enumerate() {
                let end = stitched + fragment.w;
                if offset < end - 0.01 || index + 1 == fragments.len() {
                    if index > 0 {
                        let dx = if rl { fragment.right() - border.right() + stitched }
                            else { fragment.x - border.x - stitched };
                        crate::layout::shift_rects(child, dx, fragment.y - border.y);
                    }
                    break;
                }
                stitched = end;
            }
        }
    }
    walk(fragmented, border, &fragments, rl);
    fragmented.layout.box_fragments = fragments;
}

/// Lays a box with lines out again with each line's planned column and
/// offset (`PlannedLineColumns`; the logical pass places them), then moves
/// it to its first column.
#[inline(never)]
fn relayout_with_line_plan(engine: &LayoutEngine, child: &mut WebCore, flow: &ColumnFlow, (start, end): (f32, f32),
    font: f32, root_font: f32) {
    let lines = line_offsets(child, flow);
    let (first_column, first_top) = flow.planned(start, false);
    let border = child.layout.border_rect;
    let content = child.layout.content_rect;
    let (content_start, content_end) = flow.block_range(content);
    let planned: Vec<(usize, f32)> = lines.iter().map(|&(line_start, _)| {
        let (column, top) = flow.planned(line_start, false);
        (column - first_column, top)
    }).collect();
    let origins = flow.pages.as_ref().map(|_| {
        let (first_x, first_y) = flow.origin(first_column);
        let last = planned.last().map_or(0, |line| line.0);
        let inline_sign = if child.style.text.writing_mode == WritingMode::SidewaysLR { -1.0 } else { 1.0 };
        let block_sign = if flow.rl { -1.0 } else { 1.0 };
        (0..=last).map(|relative| {
            let (x, y) = flow.origin(first_column + relative);
            (inline_sign * (y - first_y), block_sign * (x - first_x))
        }).collect::<Vec<_>>().into_boxed_slice()
    });
    let previous = engine.multicol_line_plan.replace(Some(std::sync::Arc::new(crate::layout::block::PlannedLineColumns {
        owner: child.node_id, count: (planned.last().map_or(0, |line| line.0) + 1) as u32,
        width: flow.column_w, gap: flow.gap, rtl: flow.rtl, origins,
        column_height: flow.capacity(first_column),
        leading: first_top + (content_start - start),
        trailing: (end - content_end).max(0.0),
        lines: planned.into_boxed_slice(),
        outer_oof_paths: Box::new([]),
    })));
    let mut constraints = Constraints::new(child.layout.last_containing_width,
        child.layout.margin_rect.x, child.layout.margin_rect.y, font, root_font);
    constraints.available_height = child.layout.last_containing_height;
    if child.style.box_.height.is_auto() { constraints.forced_height = Some(content.h); }
    child.layout.layout_dirty = true;
    engine.layout_box(child, &constraints);
    *engine.multicol_line_plan.borrow_mut() = previous;
    // Keep the block-start edge and the inline position, then move to the
    // first column.
    let moved = child.layout.border_rect;
    let (dx, dy) = flow.shift_at(start, false);
    let anchor = if flow.rl { border.right() - moved.right() } else { border.x - moved.x };
    crate::layout::shift_rects(child, anchor + dx, border.y - moved.y + dy);
}
