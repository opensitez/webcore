//! css-inline-3 §4 `text-box-trim` on block containers.
//!
//! A box with `trim-start` trims the block-start side of its first formatted
//! line to the root inline box's over edge (`text-box-edge`), and `trim-end`
//! trims the block-end side of its last formatted line to its under edge.
//! The first (last) formatted line may sit in a descendant block reached
//! through first (last) in-flow block-level children with no block-start
//! (block-end) border or padding (CSS 2.1 §5.12.1; WPT `new-fc-001`,
//! `border-padding-*`). The edge metrics are those of that line's own root
//! inline box: the holder's `text-box-edge` (WPT
//! `text-box-trim-not-ignore-nested-text-box-edge`).
//!
//! Trimming runs when the trimming box finishes its own layout, before its
//! parent reads its height. It edits the laid-out geometry:
//! - in the box holding the line, the line's ascent (start) or descent (end)
//!   shrinks to the edge metric, and everything after the line's top moves up;
//! - every box on the path to the trimming box whose height is `auto` shrinks
//!   by the trimmed amount (clamped by `min-height`/`max-height`), and moves
//!   its later children up; a definite height absorbs the trim, so its
//!   content just moves (WPT `text-box-trim-height-001`).
//! Content taller than the root inline box overflows the trimmed edge (WPT
//! `text-box-trim-tall-line-001`). A trim amount can be negative when the
//! line is shorter than the edge metrics; the box then grows.
//!
//! The edits are idempotent: the trimmed amount is measured from the line's
//! current ascent/descent, so a line trimmed already measures zero. Boxes
//! edited below the trimming box are marked `laid_out_beside_floats` and
//! `lines_trimmed` (in `RareGeometry`), which
//! makes their parent lay them out again (not reuse them) on its next
//! layout, so removing the trim restores them.
//!
//! Not yet handled: vertical writing modes, multi-column fragments, inline
//! boxes split around blocks whose block comes before the first line.

use crate::css::text_box::{TextEdge, TRIM_END, TRIM_START};
use crate::types::{CssLength, Display, Float, Position, WebCore, WritingMode};
use super::{Constraints, LayoutEngine};

/// The box's resolved font size: computed `font-size` is absolute.
fn font_px(node: &WebCore) -> f32 {
    match node.style.font.font_size {
        CssLength::Px(px) => px,
        _ => node.style.font_size_px(16.0, 16.0),
    }
}

/// Distances from the alphabetic baseline to the root inline box's over and
/// under edges for `holder`'s `text-box-edge`.
pub(crate) fn edge_metrics(engine: &LayoutEngine, holder: &WebCore) -> (f32, f32) {
    edge_metrics_for(engine, &holder.style, font_px(holder))
}

pub(crate) fn edge_metrics_for(engine: &LayoutEngine, style: &crate::types::ComputedStyle, font_px: f32) -> (f32, f32) {
    let (over, under) = style.rare().text_box_edge.used();
    let (ascent, descent, _) = super::inline_layout::font_metrics_for_style_alphabetic(
        engine.font_system.map(|fs| unsafe { &mut *fs }), style, font_px);
    // In a central-baseline vertical flow's logical pass a non-root font's
    // metrics are centred on the container's central baseline
    // (`vertical::centred_metrics`); the edges move with them.
    let (centred_ascent, _, _) = super::inline_layout::font_metrics_for_style(
        engine.font_system.map(|fs| unsafe { &mut *fs }), style, font_px);
    let shift = centred_ascent - ascent;
    let ideographic = if matches!(over, TextEdge::Ideographic | TextEdge::IdeographicInk)
        || matches!(under, TextEdge::Ideographic | TextEdge::IdeographicInk)
    {
        engine.font_system.and_then(|fs| ideographic_edges(unsafe { &mut *fs }, style))
    } else { None };
    // css-inline-3 §4.1: the ideographic edges are the font's BASE `idtp`
    // and `ideo` baselines (the ink ones `icft`/`icfb`); without them, the
    // em box, its over/under split in the ratio of the ascent and descent
    // (css-inline-3 §2.4.1 synthesis).
    let total = ascent + descent;
    let em_over = if total > 0.0 { font_px * ascent / total } else { font_px * 0.8 };
    let em_under = font_px - em_over;
    let ideographic_edge = |ink: bool, over_side: bool| -> f32 {
        let Some(edges) = ideographic else { return if over_side { em_over } else { em_under } };
        let (top, bottom, ink_top, ink_bottom) = edges;
        let value = if over_side { if ink { ink_top.unwrap_or(top) } else { top } }
            else if ink { -ink_bottom.unwrap_or(bottom) } else { -bottom };
        value * font_px
    };
    let needs_ratios = matches!(over, TextEdge::Cap | TextEdge::Ex);
    let ratios = if needs_ratios {
        let fs = engine.font_system.map(|fs| unsafe { &mut *fs });
        fs.map(|fs| super::inline_layout::font_relative_ratios(fs, style))
    } else { None };
    let over = match over {
        TextEdge::Cap => ratios.and_then(|r| r.cap).map_or(ascent, |r| r * font_px),
        TextEdge::Ex => ratios.and_then(|r| r.ex).map_or(font_px * 0.5, |r| r * font_px),
        TextEdge::Ideographic => ideographic_edge(false, true),
        TextEdge::IdeographicInk => ideographic_edge(true, true),
        TextEdge::Text | TextEdge::Alphabetic => ascent,
    };
    let under = match under {
        TextEdge::Alphabetic => 0.0,
        TextEdge::Ideographic => ideographic_edge(false, false),
        TextEdge::IdeographicInk => ideographic_edge(true, false),
        _ => descent,
    };
    (over + shift, under - shift)
}

/// The primary face's horizontal BASE baselines in em units over the
/// alphabetic origin: (ideographic top, ideographic bottom, ink top, ink
/// bottom), from `idtp`, `ideo`, `icft`, `icfb` (OpenType BASE). `idtp`
/// defaults to `ideo` plus one em. `None` without an `ideo` baseline.
fn ideographic_edges(fs: &mut cosmic_text::FontSystem, style: &crate::types::ComputedStyle)
    -> Option<(f32, f32, Option<f32>, Option<f32>)>
{
    if fs.db().is_empty() { return None; }
    let family = super::inline_layout::resolve_css_family(fs, &style.font.font_family);
    let weight = cosmic_text::Weight(style.used_font_weight().value());
    let font_style = match style.font.font_style {
        crate::types::FontStyle::Normal => cosmic_text::Style::Normal,
        crate::types::FontStyle::Italic => cosmic_text::Style::Italic,
        crate::types::FontStyle::Oblique => cosmic_text::Style::Oblique,
    };
    let stretch = super::inline_layout::stretch_from_percent(style.font.font_stretch);
    let id = fs.db().query(&fontdb::Query { families: &[family.as_family()], weight, style: font_style, stretch })?;
    fs.db().with_face_data(id, |data, index| {
        let font = swash::FontRef::from_index(data, index as usize)?;
        let units = f32::from(font.metrics(&[]).units_per_em);
        if units <= 0.0 { return None; }
        let base = font.table(swash::tag_from_bytes(b"BASE"))?;
        let values = base_values(base)?;
        let get = |tag: &[u8; 4]| values.iter().find(|(t, _)| t == tag).map(|(_, v)| f32::from(*v) / units);
        let bottom = get(b"ideo")?;
        Some((get(b"idtp").unwrap_or(bottom + 1.0), bottom, get(b"icft"), get(b"icfb")))
    }).flatten()
}

/// The default baseline coordinates of the BASE table's horizontal axis,
/// for the `DFLT`, `latn` or first script, as (tag, design units).
fn base_values(base: &[u8]) -> Option<Vec<([u8; 4], i16)>> {
    let u16_at = |at: usize| base.get(at..at + 2).map(|b| u16::from_be_bytes([b[0], b[1]]));
    let axis = usize::from(u16_at(4)?);
    if axis == 0 { return None; }
    let tag_list = axis + usize::from(u16_at(axis)?);
    let script_list = axis + usize::from(u16_at(axis + 2)?);
    if tag_list == axis || script_list == axis { return None; }
    let tag_count = usize::from(u16_at(tag_list)?);
    let tags: Vec<[u8; 4]> = (0..tag_count)
        .map(|i| base.get(tag_list + 2 + 4 * i..tag_list + 6 + 4 * i).map(|b| [b[0], b[1], b[2], b[3]]))
        .collect::<Option<_>>()?;
    let script_count = usize::from(u16_at(script_list)?);
    let scripts: Vec<([u8; 4], usize)> = (0..script_count).map(|i| {
        let at = script_list + 2 + 6 * i;
        let tag = base.get(at..at + 4)?;
        Some(([tag[0], tag[1], tag[2], tag[3]], script_list + usize::from(u16_at(at + 4)?)))
    }).collect::<Option<_>>()?;
    let script = scripts.iter().find(|(tag, _)| tag == b"DFLT")
        .or_else(|| scripts.iter().find(|(tag, _)| tag == b"latn"))
        .or_else(|| scripts.first())?.1;
    let values_offset = usize::from(u16_at(script)?);
    if values_offset == 0 { return None; }
    let values = script + values_offset;
    let count = usize::from(u16_at(values + 2)?);
    let mut out = Vec::with_capacity(count);
    for (i, tag) in tags.iter().enumerate().take(count) {
        let coord = values + usize::from(u16_at(values + 4 + 2 * i)?);
        out.push((*tag, u16_at(coord + 2)? as i16));
    }
    Some(out)
}

fn holds_lines(node: &WebCore) -> bool {
    !node.layout.line_cache.is_empty() && node.layout.inline_flow_geometry().is_none()
}

fn out_of_flow(child: &WebCore) -> bool {
    matches!(child.style.box_.position, Position::Absolute | Position::Fixed)
        || child.style.box_.float != Float::None
}

fn skipped(child: &WebCore) -> bool {
    child.is_text_node() || child.tag.starts_with('#') || matches!(child.used_display(), Display::None | Display::Contents)
}

/// A block-level block container the first/last formatted line can be
/// inside of (CSS 2.1 §5.12.1).
fn is_block_container_child(child: &WebCore) -> bool {
    matches!(child.used_display(), Display::Block | Display::FlowRoot | Display::ListItem)
        && !super::block::establishes_column_context(&child.style)
}

fn horizontal(node: &WebCore) -> bool {
    node.style.text.writing_mode == WritingMode::HorizontalTB
}

/// Child indices (into `effective_children`) from `node` to the box whose
/// first (`start`) or last line is the formatted line, or `None` when there
/// is none or border/padding intervenes.
fn line_path(node: &WebCore, start: bool) -> Option<Vec<usize>> {
    let mut path = Vec::new();
    let mut current = node;
    for _ in 0..64 {
        if !horizontal(current) { return None; }
        if holds_lines(current) { return Some(path); }
        let children = current.effective_children();
        // Content a line clamp hid is past the last formatted line.
        let in_flow = |child: &&WebCore| !skipped(child) && !out_of_flow(child) && !child.layout.clamp_hidden;
        let found = if start {
            children.iter().enumerate().find(|(_, child)| in_flow(child))
        } else {
            children.iter().enumerate().rev().find(|(_, child)| in_flow(child))
        };
        let (index, child) = found?;
        // An inline box split around blocks is laid out as their wrapper
        // (CSS 2.1 §9.2.1.1): its lines and blocks are the formatted lines
        // (WPT `text-box-trim-block-in-inline-*`).
        let inline_wrapper = child.used_display() == Display::Inline && !child.effective_children().is_empty();
        if !is_block_container_child(child) && !inline_wrapper { return None; }
        let l = &child.layout;
        let edges = if start {
            (l.padding_rect.y - l.border_rect.y) + (l.content_rect.y - l.padding_rect.y)
        } else {
            (l.border_rect.bottom() - l.padding_rect.bottom()) + (l.padding_rect.bottom() - l.content_rect.bottom())
        };
        if edges.abs() > 0.001 { return None; }
        path.push(index);
        current = child;
    }
    None
}

fn node_at_mut<'a>(node: &'a mut WebCore, path: &[usize]) -> &'a mut WebCore {
    let mut current = node;
    for &index in path {
        current = &mut current.effective_children_mut()[index];
    }
    current
}

/// The content-box height limits of `node`, in px.
fn height_limits(engine: &LayoutEngine, node: &WebCore, style: &crate::types::ComputedStyle) -> (f32, Option<f32>) {
    let basis = node.layout.last_containing_height;
    let font = font_px(node);
    let resolve = |length: &CssLength| -> Option<f32> {
        if length.is_auto() || length.is_none() { return None; }
        if length.has_percentage() && basis.is_none() { return None; }
        Some(engine.res_len_for_style(style, length, font, basis.unwrap_or(0.0), engine.root_font_px))
    };
    let l = &node.layout;
    let edges = l.border_rect.h - l.content_rect.h;
    let border_box = style.box_.box_sizing == crate::types::BoxSizing::BorderBox;
    let adjust = |v: f32| if border_box { (v - edges).max(0.0) } else { v };
    (resolve(&style.box_.min_height).map_or(0.0, adjust), resolve(&style.box_.max_height).map(adjust))
}

/// Shrink `node`'s auto height by `amount` (negative grows it). Returns the
/// height change applied, 0 when a definite height absorbs it.
fn shrink_auto(engine: &LayoutEngine, node: &mut WebCore, amount: f32, forced: bool) -> f32 {
    if amount == 0.0 { return 0.0; }
    let style = node.style.clone();
    shrink_auto_as(engine, node, &style, amount, forced)
}

/// [`shrink_auto`] with the sizing properties of `style`: a vertical flow's
/// logical pass sizes its block axis by the swapped ones (`vertical::layout`).
fn shrink_auto_as(engine: &LayoutEngine, node: &mut WebCore, style: &crate::types::ComputedStyle, amount: f32,
    forced: bool) -> f32
{
    if amount == 0.0 || forced || !style.box_.height.is_auto() || node.layout.last_forced_height.is_some() {
        return 0.0;
    }
    let old = node.layout.content_rect.h;
    let (min, max) = height_limits(engine, node, style);
    // A box held at its `max-height` shrinks only once its trimmed content
    // (already edited) fits below it (WPT `text-box-trim-line-clamp-auto-*`:
    // three 100px lines under `max-height: 285px` end at 275px).
    let held = max.is_some_and(|max| old >= max - 0.01) && amount > 0.0;
    let mut new = if held { content_extent(node).max(min) } else { (old - amount).max(min) };
    if held && new >= old { return 0.0; }
    if let Some(max) = max { new = new.min(max.max(min)); }
    let applied = old - new;
    let l = &mut node.layout;
    l.content_rect.h -= applied;
    l.padding_rect.h -= applied;
    l.border_rect.h -= applied;
    l.margin_rect.h -= applied;
    l.scroll_height = (l.scroll_height - applied).max(l.padding_rect.h);
    applied
}

/// A trimmed holder's scrollable overflow below: its lines and children
/// as they now stand. A trim absorbed by a definite or clamped height left
/// the old, untrimmed extent behind (WPT `text-box-trim-height-002`: the
/// `max-height: 10px` box would scroll the page). Only ever lowers it.
fn refresh_scroll_height(node: &mut WebCore) {
    let l = &node.layout;
    let padding_bottom = l.padding_rect.bottom() - l.content_rect.bottom();
    let mut bottom = l.padding_rect.bottom();
    for line in &l.line_cache { bottom = bottom.max(line.y + line.height + padding_bottom); }
    for child in node.effective_children() {
        if skipped(child) || child.layout.clamp_hidden { continue; }
        let c = &child.layout;
        bottom = bottom.max(c.margin_rect.bottom() + padding_bottom).max(c.border_rect.y + c.scroll_height);
    }
    let height = bottom - node.layout.padding_rect.y;
    if height < node.layout.scroll_height { node.layout.scroll_height = height; }
}

/// The block extent of `node`'s in-flow content: its lines and the margin
/// boxes of its in-flow children that a line clamp left visible.
fn content_extent(node: &WebCore) -> f32 {
    let mut top = f32::INFINITY;
    let mut bottom = f32::NEG_INFINITY;
    for line in &node.layout.line_cache {
        top = top.min(line.y);
        bottom = bottom.max(line.y + line.height);
    }
    for child in node.effective_children() {
        if skipped(child) || out_of_flow(child) || is_marker(child) || child.layout.clamp_hidden { continue; }
        top = top.min(child.layout.margin_rect.y);
        bottom = bottom.max(child.layout.margin_rect.bottom());
    }
    if bottom >= top { bottom - top } else { 0.0 }
}

/// How much `node`'s own `text-box-trim` takes off its content when the
/// line of `ascent`/`height` in `holder` is its last formatted line and
/// one of `first_ascent` its first: a height clamp's last kept line is the
/// last formatted line (css-overflow-4 §5.4.1 with css-inline-3 §4; WPT
/// `text-box-trim-line-clamp-auto-001/002`), so it fits the limit trimmed.
pub(crate) fn clamp_allowance(engine: &LayoutEngine, node: &crate::types::ComputedStyle, holder: &WebCore,
    first_ascent: Option<f32>, ascent: f32, height: f32) -> f32
{
    let flags = node.rare().text_box_trim;
    if flags == 0 || node.text.writing_mode != WritingMode::HorizontalTB { return 0.0; }
    let (over, under) = edge_metrics(engine, holder);
    let mut allowance = 0.0;
    if flags & TRIM_START != 0 && let Some(first) = first_ascent {
        let over = first_line_edge_metrics(engine, holder).map_or(over, |edges| edges.0);
        allowance += first - over;
    }
    if flags & TRIM_END != 0 { allowance += height - ascent - under; }
    allowance
}

/// How far a list item's first line baseline moved up under a start trim:
/// a trimmed line's ascent is below its strut's. Paint centres an outside marker in its own
/// line height from the line's top, which puts its baseline on the
/// untrimmed one, so the marker moves by this much (css-lists-3 §3.1; WPT
/// `text-box-trim-list-001`).
/// Zero unless a box on the way to that line trims it: one with
/// `text-box-trim`, or one an ancestor's trim edited (`lines_trimmed`).
pub(crate) fn marker_baseline_shift(item: &WebCore) -> f32 {
    fn trims(node: &WebCore) -> bool {
        node.style.rare().text_box_trim != 0
            || node.layout.rare_geometry.as_ref().is_some_and(|rare| rare.lines_trimmed)
    }
    fn first_line(node: &WebCore, depth: usize, trimmed: bool) -> Option<(&crate::types::LayoutLine, bool)> {
        let trimmed = trimmed || trims(node);
        if let Some(line) = node.layout.line_cache.first() { return Some((line, trimmed)); }
        if depth > 64 || node.is_atomic_inline_replaced() { return None; }
        node.children.iter().filter(|child| !is_marker(child) && !child.is_text_node()
            && child.used_display() != Display::None && !out_of_flow(child))
            .find_map(|child| first_line(child, depth + 1, trimmed))
    }
    match first_line(item, 0, false) {
        Some((line, true)) => line.strut.map_or(0.0, |strut| (line.ascent - strut.ascent).min(0.0)),
        _ => 0.0,
    }
}

/// The box holding the last line in `node`'s subtree, reached through its
/// last in-flow children with no block-end border or padding (the last
/// formatted line, CSS 2.1 §5.12.1), with that line: where a height clamp
/// that ends `node` would leave its container's last formatted line.
pub(crate) fn last_formatted_line(node: &WebCore) -> Option<(&WebCore, &crate::types::LayoutLine)> {
    let mut current = node;
    for _ in 0..64 {
        let l = &current.layout;
        if (l.border_rect.bottom() - l.content_rect.bottom()).abs() > 0.01 { return None; }
        if let Some(line) = l.line_cache.last() { return Some((current, line)); }
        current = current.effective_children().iter().rev()
            .find(|child| !skipped(child) && !out_of_flow(child) && !is_marker(child) && !child.layout.clamp_hidden)?;
    }
    None
}

fn is_marker(child: &WebCore) -> bool { child.tag == "::marker" }

/// An outside `::marker` sits on the first line's baseline (css-lists-3
/// §3.1), so it follows a trimmed first line (WPT `text-box-trim-list-001`).
fn shift_markers(node: &mut WebCore, dy: f32) {
    if dy == 0.0 { return; }
    for child in node.effective_children_mut() {
        if is_marker(child) { super::shift_rects(child, 0.0, -dy); }
    }
}

/// Move the in-flow content after child `after` (or all of it) up by `dy`.
fn shift_children_after(node: &mut WebCore, after: Option<usize>, dy: f32) {
    if dy == 0.0 { return; }
    for (index, child) in node.effective_children_mut().iter_mut().enumerate() {
        if after.is_some_and(|after| index <= after) { continue; }
        if is_marker(child) { continue; }
        // An absolutely positioned box keeps its insets; one placed at its
        // static position (both block insets auto) moves with the flow.
        // `shift_rects` moves `abs_static_y` too, for placement done later.
        if matches!(child.style.box_.position, Position::Absolute | Position::Fixed)
            && !(child.style.box_.top.is_auto() && child.style.box_.bottom.is_auto())
        {
            continue;
        }
        super::shift_rects(child, 0.0, -dy);
    }
}

/// Trim the start of the holder's first line; returns the height change of
/// the holder (0 when its height is definite).
/// The factor `text-fit` scaled `line`'s font size by (css-text-5 §3), read
/// back from the fitted run the line starts in; the edge metrics scale with
/// it (WPT css-text `text-fit/text-box`).
fn line_fit_factor(engine: &LayoutEngine, holder: &WebCore, line: &crate::types::LayoutLine) -> f32 {
    if crate::css::text_spacing::TextFit::is_none(holder.style.rare().text_fit) { return 1.0; }
    holder.layout.inline_runs.iter()
        .find(|run| run.text_offset <= line.text_start && line.text_start < run.text_offset + run.length.max(1))
        .and_then(|run| {
            // The computed size; `used_font_size` already reads the fitted metrics.
            let used = run.style.font_size_px(font_px(holder), engine.root_font_px);
            run.metrics.filter(|_| used > 0.0).map(|metrics| metrics.font_size / used)
        })
        .filter(|factor| factor.is_finite() && *factor > 0.0)
        .unwrap_or(1.0)
}

/// Whether `holder` is being laid out under a multicol flow's plan for its
/// lines (`block::PlannedLineColumns`).
fn planned(engine: &LayoutEngine, holder: &WebCore) -> bool {
    engine.multicol_line_plan.borrow().as_ref().is_some_and(|plan| plan.owner == holder.node_id)
}

fn trim_holder_start(engine: &LayoutEngine, holder: &mut WebCore, forced: bool) -> (f32, f32) {
    let (over, _) = first_line_edge_metrics(engine, holder).unwrap_or_else(|| edge_metrics(engine, holder));
    let Some(first) = holder.layout.line_cache.first() else { return (0.0, 0.0); };
    let over = over * line_fit_factor(engine, holder, first);
    let gap = annotation_space(holder, true);
    let line_amount = first.ascent - over;
    let amount = line_amount + gap;
    if amount.abs() < 0.001 { return (0.0, 0.0); }
    // Laid out again under a multicol flow's line plan (`PlannedLineColumns`)
    // made from the trimmed first layout: the later lines already sit where
    // that trim put them, each in its column; only the first line's own
    // ascent is trimmed again (css-break-3 §5.4, `slice`).
    if planned(engine, holder) {
        let first = &mut holder.layout.line_cache[0];
        first.ascent -= line_amount;
        first.height -= line_amount;
        holder.layout.baseline -= line_amount;
        return (line_amount, 0.0);
    }
    for (index, line) in holder.layout.line_cache.iter_mut().enumerate() {
        if index == 0 {
            line.y -= gap;
            line.ascent -= line_amount;
            line.height -= line_amount;
        } else {
            line.y -= amount;
        }
    }
    shift_children_after(holder, None, amount);
    shift_markers(holder, amount);
    holder.layout.baseline -= amount;
    let applied = shrink_auto(engine, holder, amount, forced);
    realign_absorbed(holder, amount - applied);
    refresh_scroll_height(holder);
    (amount, applied)
}

/// Trim the end of the holder's last line.
fn trim_holder_end(engine: &LayoutEngine, holder: &mut WebCore, forced: bool) -> (f32, f32) {
    let (_, under) = edge_metrics(engine, holder);
    let tail = annotation_space(holder, false);
    let under = holder.layout.line_cache.last().map_or(under, |last| under * line_fit_factor(engine, holder, last));
    let planned = planned(engine, holder);
    let Some(last) = holder.layout.line_cache.last_mut() else { return (0.0, 0.0); };
    let line_amount = (last.height - last.ascent) - under;
    let amount = line_amount + tail;
    if amount.abs() < 0.001 { return (0.0, 0.0); }
    // Under a line plan the box's fragments follow the trimmed first layout
    // already (`trim_holder_start`).
    if planned {
        last.height -= line_amount;
        return (0.0, 0.0);
    }
    let baseline = last.y + last.ascent;
    last.height -= line_amount;
    // Floats placed after the last line follow its trimmed bottom (WPT
    // `out-of-flow-002`).
    for child in holder.effective_children_mut() {
        if child.style.box_.float != Float::None && child.layout.margin_rect.y >= baseline {
            super::shift_rects(child, 0.0, -amount);
        }
    }
    let applied = shrink_auto(engine, holder, amount, forced);
    realign_absorbed(holder, amount - applied);
    refresh_scroll_height(holder);
    (0.0, applied)
}

/// The room the formatter left before the holder's first line (`start`) or
/// after its last one for ruby annotations and emphasis marks that
/// overflow the line (`inline_layout` `ruby_push`, `ruby_tail`): it lies
/// past the root inline box's edges, so the trim removes it too (WPT
/// `text-box-trim-ruby-end-001`). Only where nothing else can account for
/// the space: no split blocks or floats, unaligned content, and (end) an
/// auto height with no minimum.
fn annotation_space(holder: &WebCore, start: bool) -> f32 {
    use crate::types::AlignContent;
    let l = &holder.layout;
    let (Some(first), Some(last)) = (l.line_cache.first(), l.line_cache.last()) else { return 0.0 };
    if !matches!(holder.style.layout.align_content, AlignContent::Stretch | AlignContent::FlexStart
        | AlignContent::SpaceBetween)
        || has_block_or_float(holder)
    {
        return 0.0;
    }
    if start { return (first.y - l.content_rect.y).max(0.0); }
    let style = &holder.style.box_;
    if !style.height.is_auto() || !matches!(style.min_height, CssLength::Auto | CssLength::Zero | CssLength::Px(0.0))
        || l.last_forced_height.is_some()
    {
        return 0.0;
    }
    (l.content_rect.bottom() - (last.y + last.height)).max(0.0)
}

/// A float or an in-flow block-level box among `node`'s inline content.
fn has_block_or_float(node: &WebCore) -> bool {
    node.effective_children().iter().any(|child| !child.is_text_node() && !is_marker(child)
        && !matches!(child.style.box_.position, Position::Absolute | Position::Fixed)
        && (child.style.box_.float != Float::None || child.style.is_block_level()
            || (child.used_display() == Display::Inline && has_block_or_float(child))))
}

/// The block extent of the holder's line boxes.
fn lines_extent(holder: &WebCore) -> f32 {
    let lines = &holder.layout.line_cache;
    match (lines.first(), lines.last()) {
        (Some(first), Some(last)) => last.y + last.height - first.y,
        _ => 0.0,
    }
}

/// css-align-3 §5.1 `align-content` on a block container whose definite
/// (or clamped) height absorbed part of a trim (`absorbed`): the content was
/// aligned for its untrimmed extent, so move it to where the trimmed extent
/// aligns (WPT `text-box-trim-height-002`). The lines' current offset from
/// the content top is the alignment applied so far, so a start trim and an
/// end trim realigning in turn land where one realignment of both would.
fn realign_absorbed(holder: &mut WebCore, absorbed: f32) {
    use crate::types::AlignContent;
    if absorbed.abs() < 0.001 { return; }
    let factor = match holder.style.layout.align_content {
        AlignContent::Center | AlignContent::SpaceAround | AlignContent::SpaceEvenly => 0.5,
        AlignContent::FlexEnd => 1.0,
        _ => return,
    };
    let Some(first) = holder.layout.line_cache.first() else { return };
    let current = first.y - holder.layout.content_rect.y;
    // The safety bit set means `safe`; unset is `unsafe` or the default,
    // which `block::align_flow_content` treats as safe before trimming.
    let unsafe_overflow = holder.style.layout.align_safety & crate::css::property_defs::SAFETY_ALIGN_CONTENT == 0;
    let spare = holder.layout.content_rect.h - lines_extent(holder);
    let dy = factor * if unsafe_overflow { spare } else { spare.max(0.0) } - current;
    if dy.abs() < 0.001 { return; }
    for line in &mut holder.layout.line_cache { line.y += dy; }
    for child in holder.effective_children_mut() {
        if !matches!(child.style.box_.position, Position::Absolute | Position::Fixed) {
            super::shift_rects(child, 0.0, dy);
        }
    }
}

/// The over/under edges of the first line's root inline box when the holder
/// has a `::first-line` style changing its font (css-pseudo-4 §3.1; WPT
/// `text-box-trim-first-line-pseudo-*`).
fn first_line_edge_metrics(engine: &LayoutEngine, holder: &WebCore) -> Option<(f32, f32)> {
    let first = super::inline_layout::first_line_style_for(holder)?;
    let properties = super::inline_layout::first_line_properties(&first, true);
    if properties.is_empty() { return None; }
    let mut style = (*holder.style).clone();
    for (name, _) in properties {
        crate::css::inherit::copy_property_from_style(&mut style, &first, name);
    }
    let size = font_px(holder);
    let font = style.font_size_px(size, engine.root_font_px);
    Some(edge_metrics_for(engine, &style, font))
}

/// css-inline-3 §4 on a multicol container: how far its first formatted
/// line (CSS 2.1 §5.12.1) is trimmed at the block-start (0 without one, or
/// when a box on the way trimmed it already). The column flow starts that
/// much higher (`block::layout_columns`), since the container's own trim
/// pass does not run on fragmented content (WPT css-inline
/// `text-box-trim-multicol-001`).
pub(crate) fn first_line_start_trim(engine: &LayoutEngine, node: &WebCore) -> f32 {
    if node.style.rare().text_box_trim & TRIM_START == 0 || !horizontal(node) { return 0.0; }
    let Some(path) = line_path(node, true) else { return 0.0 };
    let mut holder = node;
    for &index in &path { holder = &holder.effective_children()[index]; }
    line_trim_amounts(engine, holder, 0).0.max(0.0)
}

/// The amounts line `index` of `holder` loses when trimmed at its
/// block-start and block-end sides: its over and under sides down to the
/// root inline box's `text-box-edge` (0 when already trimmed).
pub(crate) fn line_trim_amounts(engine: &LayoutEngine, holder: &WebCore, index: usize) -> (f32, f32) {
    let Some(line) = holder.layout.line_cache.get(index) else { return (0.0, 0.0) };
    let (over, under) = if index == 0 {
        first_line_edge_metrics(engine, holder).unwrap_or_else(|| edge_metrics(engine, holder))
    } else { edge_metrics(engine, holder) };
    let factor = line_fit_factor(engine, holder, line);
    ((line.ascent - over * factor).max(0.0), (line.height - line.ascent - under * factor).max(0.0))
}

/// Apply `node`'s `text-box-trim` to its laid-out content. `h` is its
/// margin-box height as its formatter returned it; returns the trimmed one.
pub(super) fn trim_block_container(engine: &LayoutEngine, node: &mut WebCore, c: &Constraints, h: f32) -> f32 {
    let flags = node.style.rare().text_box_trim;
    if !matches!(node.used_display(), Display::Block | Display::FlowRoot | Display::ListItem
        | Display::InlineBlock | Display::TableCell)
        || super::block::establishes_column_context(&node.style)
    {
        return h;
    }
    let forced = c.forced_height.is_some();
    let mut total = 0.0;
    if flags & TRIM_START != 0 && let Some(path) = line_path(node, true) {
        total += trim_along(engine, node, &path, true, forced);
    }
    if flags & TRIM_END != 0 && let Some(path) = line_path(node, false) {
        total += trim_along(engine, node, &path, false, forced);
    }
    h - total
}

/// css-inline-3 §4 in a vertical flow's logical pass (`vertical::layout`,
/// before its geometry is mapped): lines, children and the content box are
/// in logical axes, block-start on top. Each line keeps its over side on
/// its logical top (vertical-lr's per-line paint transform turns it to the
/// right), so in vertical-lr, whose block-start is the line-under side,
/// `trim-start` trims the first line's under side to the under edge and
/// `trim-end` the last line's over side to the over edge (WPT
/// `text-box-trim-start-001` `vlr` variants). `sizing` is the pass's
/// logical sizing style; `definite` a definite block size, which absorbs
/// the trim. The shrunk logical height becomes the physical width.
pub(crate) fn trim_logical_flow(engine: &LayoutEngine, node: &mut WebCore, sizing: &crate::types::ComputedStyle,
    definite: bool)
{
    let flags = node.style.rare().text_box_trim;
    let count = node.layout.line_cache.len();
    if count == 0 { return; }
    let flipped = node.style.text.writing_mode == WritingMode::VerticalLR;
    let edges = edge_metrics(engine, node);
    let first_edges = first_line_edge_metrics(engine, node).unwrap_or(edges);
    let line_edges = |index: usize| if index == 0 { first_edges } else { edges };
    let mut sides = Vec::with_capacity(2);
    if flags & TRIM_START != 0 { sides.push((0, !flipped)); }
    if flags & TRIM_END != 0 { sides.push((count - 1, flipped)); }
    for (index, over_side) in sides {
        let (over, under) = line_edges(index);
        let line = &node.layout.line_cache[index];
        let amount = if over_side { line.ascent - over } else { line.height - line.ascent - under };
        if amount.abs() < 0.001 { continue; }
        trim_logical_line(node, index, over_side, amount);
        shrink_auto_as(engine, node, sizing, amount, definite);
    }
}

/// Trim `amount` off the over (`over_side`) or under side of logical line
/// `index`: later lines and the content in them move up, and with the over
/// side the content of the line itself.
fn trim_logical_line(node: &mut WebCore, index: usize, over_side: bool, amount: f32) {
    let line = &node.layout.line_cache[index];
    let (line_y, line_h) = (line.y, line.height);
    // Children from this line on (over side) or after it (under side).
    let from = if over_side { line_y } else { line_y + line_h };
    for (i, other) in node.layout.line_cache.iter_mut().enumerate() {
        if i == index {
            if over_side { other.ascent -= amount; }
            other.height -= amount;
        } else if i > index {
            other.y -= amount;
        }
    }
    for child in node.effective_children_mut() {
        if is_marker(child) { continue; }
        if matches!(child.style.box_.position, Position::Absolute | Position::Fixed)
            && !(child.style.box_.top.is_auto() && child.style.box_.bottom.is_auto())
        {
            continue;
        }
        if child.layout.margin_rect.bottom() <= from + 0.01 && child.layout.margin_rect.h > 0.0 { continue; }
        if !over_side && child.layout.margin_rect.y < from - 0.01 { continue; }
        super::shift_rects(child, 0.0, -amount);
    }
}

/// Its parent must lay `node` out again rather than reuse it.
fn mark_edited(node: &mut WebCore) {
    node.layout.laid_out_beside_floats = true;
    node.layout.mark_lines_trimmed();
}

/// Trim the line at the end of `path` and propagate the height change up to
/// `node`; returns `node`'s own height change.
fn trim_along(engine: &LayoutEngine, node: &mut WebCore, path: &[usize], start: bool, forced: bool) -> f32 {
    let depth = path.len();
    let (line_shift, mut change) = {
        let holder = node_at_mut(node, path);
        let holder_forced = if depth == 0 { forced } else { false };
        if depth > 0 { mark_edited(holder); }
        if start { trim_holder_start(engine, holder, holder_forced) } else { trim_holder_end(engine, holder, holder_forced) }
    };
    // Up the path: the child at `path[level]` changed height by `change`;
    // a trimmed first line also raises each box's first baseline.
    for level in (0..depth).rev() {
        let ancestor = node_at_mut(node, &path[..level]);
        if start {
            ancestor.layout.baseline -= line_shift;
            shift_markers(ancestor, line_shift);
        }
        if level > 0 { mark_edited(ancestor); }
        if change == 0.0 { continue; }
        shift_children_after(ancestor, Some(path[level]), change);
        let ancestor_forced = if level == 0 { forced } else { false };
        change = shrink_auto(engine, ancestor, change, ancestor_forced);
    }
    change
}

/// css-inline-3 §4 on a non-root inline box: each fragment's content area
/// (its font's ascent and descent) is trimmed to the `text-box-edge`
/// metrics on the trimmed sides. Line layout is unaffected (WPT
/// `text-box-trim-inline-box-003`: every fragment of a wrapped box).
pub(crate) fn trim_inline_fragments(engine: &LayoutEngine, node: &WebCore, rects: &mut [crate::types::Rect],
    parent_font_px: f32, root_font_px: f32) {
    // In a vertical flow's logical pass the rects are logical, the over
    // side on top; vertical-lr's block-start is the line-under side.
    let logical = super::inline_layout::vertical::in_logical_flow();
    if !horizontal(node) && !logical { return; }
    let flipped = logical && node.style.text.writing_mode == WritingMode::VerticalLR;
    let (trim_over, trim_under) = if flipped { (TRIM_END, TRIM_START) } else { (TRIM_START, TRIM_END) };
    let flags = node.style.rare().text_box_trim;
    let font_px = node.style.font_size_px(parent_font_px, root_font_px);
    let fs = engine.font_system.map(|fs| unsafe { &mut *fs });
    let (ascent, descent, _) = super::inline_layout::font_metrics_for_style(fs, &node.style, font_px);
    let (over, under) = edge_metrics_for(engine, &node.style, font_px);
    for rect in rects {
        if flags & trim_over != 0 {
            let amount = (ascent - over).min(rect.h);
            rect.y += amount;
            rect.h -= amount;
        }
        if flags & trim_under != 0 {
            rect.h = (rect.h - (descent - under)).max(0.0);
        }
    }
}

#[cfg(test)]
mod reuse_tests {
    use crate::types::WebCore;

    fn any_trimmed(node: &WebCore) -> bool {
        node.layout.rare_geometry.as_ref().is_some_and(|rare| rare.lines_trimmed) || node.children.iter().any(any_trimmed)
    }

    /// Without `text-box-trim` nothing sets `lines_trimmed`, so the reuse
    /// rules for boxes beside floats are unchanged: a box beside a float
    /// that is still there keeps `laid_out_beside_floats`, and each unchanged
    /// relayout reuses the same boxes as the one before (no lost reuse).
    #[test]
    fn floats_keep_their_reuse_without_text_box_trim() {
        let mut fonts = webcanvas::fonts::new_font_system();
        let _ = fonts.db_mut().load_font_file(std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("data/wpt/wpt/fonts/Ahem.ttf"));
        let mut r = crate::renderer::Renderer::from_font_system(fonts);
        let mut doc = r.load_html("<!doctype html><style>body{margin:0;font:20px/30px Ahem}</style>\
            <div style='display:flow-root'><div style='float:left;width:50px;height:90px'></div>\
            <p id=p style='margin:0'>beside the float</p><p style='margin:0'>more</p></div>\
            <div><p style='margin:0'>below</p></div><div id=after>z</div>", 800.0);
        let p = doc.get_element_by_id("p").unwrap();
        let after = doc.get_element_by_id("after").unwrap();
        let mut relayout = |doc: &mut crate::types::Document, width: &str| {
            doc.set_style_property(after, "width", width);
            let ((), hits) = super::super::subpixel_width_reuse_tests::counting(||
                doc.update_computed_style(r.layout_engine()));
            hits
        };
        let first = relayout(&mut doc, "300px");
        let second = relayout(&mut doc, "301px");
        let third = relayout(&mut doc, "302px");
        assert!(doc.get_box_by_id(p).unwrap().layout.laid_out_beside_floats);
        assert!(!any_trimmed(&doc.root));
        assert!(first.iter().sum::<usize>() > 0, "{first:?}");
        assert_eq!(first, second);
        assert_eq!(second, third);
    }
}
