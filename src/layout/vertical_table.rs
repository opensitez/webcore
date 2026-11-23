//! Table grids in vertical writing modes (css-writing-modes-4 §7.1, css-tables-3).
//!
//! The table algorithm is the horizontal one in logical axes: columns are
//! inline-axis tracks (physical rows of cells stacked top to bottom, or bottom
//! to top when inline-start is the bottom edge), rows are block-axis tracks
//! stepping from the block-start side (the right in `-rl` modes, the left in
//! `-lr` modes). The first `border-spacing` value is the inline-axis spacing
//! (WPT `border-spacing-vrl-002`; Chrome 154 `border-spacing:2px 7px` puts 7px
//! between physical columns). Cells and captions lay their content out in the
//! vertical flow formatter with a forced inline size (physical height); their
//! natural physical width is their block-axis contribution.
//!
//! Rows take the table's writing mode (`finalize_box_display`); cells and
//! block-axis (top/bottom) captions may be in any writing mode. Collapsed borders
//! run the shared conflict model in logical axes (`collapsed_model_sides`)
//! and map its segments to physical rectangles. Percentage `height`s on
//! columns and cells are percentage inline-axis tracks; `visibility: collapse`
//! rows and columns are sized as if visible, then removed with their spacing
//! (CSS 2.1 §17.5.5). `vertical-align: baseline` cells align their first
//! baselines (central under `mixed`/`upright`) along the block axis.

use super::*;

/// The table is in a vertical mode and inside the supported subset.
pub(super) fn supported(node: &WebCore, row_refs: &[RowRef], caption_indices: &[usize]) -> bool {
    let mode = node.style.text.writing_mode;
    if inline_axis_is_horizontal(mode) {
        return false;
    }
    let same_mode = |child: &WebCore| child.style.text.writing_mode == mode;
    let captions_ok = caption_indices.iter().all(|&ci| {
        let caption = &node.children[ci];
        matches!(caption_physical_side(caption.style.text.caption_side, &node.style),
            PhysicalSide::Left | PhysicalSide::Right)
    });
    captions_ok && row_refs.iter().all(|rr| same_mode(row_ref(node, rr)))
}

/// A definite length (not auto, a percentage or an intrinsic keyword).
fn definite(length: &CssLength) -> bool {
    !length.is_auto() && !length.is_none() && !length.has_percentage() && length.intrinsic().is_none()
}

/// Min/max-content inline contribution (physical height) of a box's content,
/// excluding its own edges.
fn content_inline_sizes(engine: &LayoutEngine, node: &WebCore, font: f32, root_font: f32) -> (f32, f32) {
    if let Some(sizes) = crate::layout::inline_layout::vertical_intrinsic_inline_sizes(engine, node, font, root_font) {
        return sizes;
    }
    let own_font = node.style.font_size_px(font, root_font);
    let mut sizes = (0.0f32, 0.0f32);
    let mut blocks_only = true;
    for child in node.effective_children() {
        if child.used_display() == Display::None
            || matches!(child.style.box_.position, Position::Absolute | Position::Fixed)
            || (child.is_text_node() && child.text.chars().all(char::is_whitespace))
        {
            continue;
        }
        if child.is_text_node() || child.style.is_inline_level() || child.style.box_.float != Float::None {
            blocks_only = false;
            break;
        }
        let (min, max) = outer_inline_sizes(engine, child, own_font, root_font);
        sizes = (sizes.0.max(min), sizes.1.max(max));
    }
    if blocks_only { return sizes; }
    // Other content (orthogonal or replaced boxes among inline content):
    // lay a copy out at the viewport's height and take its inline extent.
    let mut copy = node.clone();
    copy.layout.layout_dirty = true;
    engine.layout_box(&mut copy, &Constraints::new(engine.viewport_w, 0.0, 0.0, font, root_font));
    let extent = copy.layout.content_rect.h;
    (extent, extent)
}

/// A child's min/max-content inline contribution including its vertical edges.
fn outer_inline_sizes(engine: &LayoutEngine, node: &WebCore, font: f32, root_font: f32) -> (f32, f32) {
    let rb = engine.res_box(&node.style, font, 0.0, root_font);
    let own_font = node.style.font_size_px(font, root_font);
    let (min, max) = if node.style.text.writing_mode != node.style.box_parent_writing_mode
        || node.is_atomic_inline_replaced()
    {
        // An orthogonal or replaced child: its physical height as laid out.
        let mut copy = node.clone();
        copy.layout.layout_dirty = true;
        engine.layout_box(&mut copy, &Constraints::new(engine.viewport_w, 0.0, 0.0, font, root_font));
        let h = copy.layout.border_rect.h;
        return (h + rb.margin_top + rb.margin_bottom, h + rb.margin_top + rb.margin_bottom);
    } else if definite(&node.style.box_.height) {
        let h = engine.res_len(&node.style.box_.height, own_font, 0.0, root_font);
        let h = if node.style.box_.box_sizing == BoxSizing::BorderBox { (h - rb.inner_v_space()).max(0.0) } else { h };
        (h, h)
    } else {
        content_inline_sizes(engine, node, font, root_font)
    };
    (min + rb.v_space(), max + rb.v_space())
}

/// A cell's (min, max) outer inline contribution and whether its inline
/// size (`height`) is a definite length.
fn cell_inline_contribution(engine: &LayoutEngine, cell: &WebCore, font: f32, root_font: f32) -> (f32, f32, bool) {
    let cell_font = cell.style.font_size_px(font, root_font);
    let rb = engine.res_box_for_node(cell, cell_font, 0.0, root_font);
    let edges = rb.inner_v_space();
    let (min, max) = content_inline_sizes(engine, cell, font, root_font);
    let constrained = definite(&cell.style.box_.height);
    let specified = constrained.then(|| {
        let h = engine.res_len_for_style(&cell.style, &cell.style.box_.height, cell_font, 0.0, root_font);
        if cell.style.box_.box_sizing == BoxSizing::BorderBox { (h - edges).max(0.0) } else { h }
    });
    let floor = if definite(&cell.style.box_.min_height) {
        engine.res_len_for_style(&cell.style, &cell.style.box_.min_height, cell_font, 0.0, root_font)
    } else { 0.0 };
    let min = min.max(floor);
    let max = specified.map_or(max, |h| h.max(min)).max(min);
    (min + edges, max + edges, constrained)
}

/// A percentage `height` (and `max-height` cap): the box's share of the
/// table's inline size, as `percentage_contribution` is for `width`.
fn percentage_inline_contribution(style: &ComputedStyle) -> f32 {
    let size = match style.box_.height { CssLength::Percent(percent) => percent.max(0.0), _ => 0.0 };
    let maximum = match style.box_.max_height { CssLength::Percent(percent) => percent.max(0.0), _ => f32::INFINITY };
    size.min(maximum)
}

/// Offsets of consecutive tracks from the grid content edge, spacing
/// included before each. A collapsed track takes no size or spacing and sits
/// at the preceding visible track's end, as in `table.rs`.
fn track_offsets(sizes: &[f32], collapsed: &[bool], spacing: f32) -> Vec<f32> {
    let mut offset = spacing;
    let mut visible_before = false;
    sizes.iter().enumerate().map(|(t, size)| {
        if collapsed[t] { return if visible_before { offset - spacing } else { offset }; }
        let start = offset;
        visible_before = true;
        offset += size + spacing;
        start
    }).collect()
}

fn span_extent(sizes: &[f32], start: usize, span: usize, spacing: f32) -> f32 {
    let end = (start + span).min(sizes.len());
    sizes[start..end].iter().sum::<f32>() + spacing * end.saturating_sub(start + 1) as f32
}

#[allow(clippy::too_many_arguments)]
pub(super) fn layout(
    engine: &LayoutEngine, node: &mut WebCore, rbox: &ResolvedBox, c: &Constraints,
    row_refs: &[RowRef], grid: &[Vec<TableCellSlot>], origins: &TableOriginRows,
    col_indices: &[(usize, Option<usize>)], caption_indices: &[usize], abs_children: &[usize],
) -> f32 {
    let mode = node.style.text.writing_mode;
    let font_px = c.parent_font_px;
    let root_font_px = c.root_font_px;
    let num_rows = row_refs.len();
    let num_cols = grid.first().map_or(0, Vec::len);
    // First value: inline axis (physical vertical here); second: block axis.
    let collapse = node.style.text.border_collapse;
    let [spacing_i, spacing_b] = if collapse { [0.0; 2] } else {
        crate::css::table_spacing::used_pair_for_layout(&node.style, engine, font_px, root_font_px)
    };
    // Collapsed borders: the shared model in logical slots; the table keeps
    // half its winning outer edges as borders and no padding, cells half
    // their winning edges (css-tables-3 §"Border collapsing").
    let model = (collapse && num_cols > 0 && num_rows > 0).then(|| CollapsedBorderModel::new_with_sides(
        engine, node, row_refs, grid, col_indices, font_px, root_font_px, c.available_width,
        Some(origins), collapsed_model_sides(&node.style)));
    let mut used_rbox = *rbox;
    if collapse {
        let widths = model.as_ref().map_or([0.0; 4], |model| model.physical(model.used_table_borders));
        used_rbox.use_border_widths(widths, node.style.box_.box_sizing == BoxSizing::BorderBox);
        used_rbox.padding_top = 0.0;
        used_rbox.padding_right = 0.0;
        used_rbox.padding_bottom = 0.0;
        used_rbox.padding_left = 0.0;
    }
    let rbox = &used_rbox;
    let used_borders = |path: (usize, usize)| model.as_ref()
        .and_then(|model| model.used_cell_borders.get(&path).map(|&widths| model.physical(widths)));
    let spacing_i = if num_cols > 0 { spacing_i } else { 0.0 };
    let spacing_b = if num_rows > 0 { spacing_b } else { 0.0 };

    // ── Inline-axis tracks (the horizontal algorithm's columns) ──────────────
    let mut col_min = vec![0.0f32; num_cols];
    let mut col_max = vec![0.0f32; num_cols];
    let mut tracks = vec![ColumnDistribution::default(); num_cols];
    // Inline sizes named by column elements, for the fixed algorithm.
    let mut col_specified: Vec<Option<f32>> = vec![None; num_cols];
    let mut c_index = 0;
    for &(i, j) in col_indices {
        let group = &node.children[i];
        let column = j.map_or(group, |j| &group.children[j]);
        for _ in 0..column_span_attribute(column, "span") {
            if c_index >= num_cols { break; }
            for source in [group, column] {
                tracks[c_index].percent = tracks[c_index].percent.max(percentage_inline_contribution(&source.style));
                if definite(&source.style.box_.height) {
                    let size = engine.res_len_for_style(&source.style, &source.style.box_.height,
                        source.style.font_size_px(font_px, root_font_px), 0.0, root_font_px);
                    col_min[c_index] = col_min[c_index].max(size);
                    col_max[c_index] = col_max[c_index].max(size);
                    tracks[c_index].constrained = true;
                    col_specified[c_index] = Some(size);
                }
            }
            c_index += 1;
        }
    }
    let mut min_spans = Vec::new();
    let mut max_spans = Vec::new();
    let mut percent_spans = Vec::new();
    for r in 0..num_rows {
        for col in origins.columns(grid, r) {
            let slot = &grid[r][col];
            let Some((row_idx, ci)) = slot.box_path else { continue };
            tracks[col].originating = true;
            let cell = &row_ref(node, &row_refs[row_idx]).children[ci];
            let _borders = used_borders((row_idx, ci)).map(|widths| engine.enter_used_borders(cell, widths));
            let (min, max, constrained) = cell_inline_contribution(engine, cell, font_px, root_font_px);
            if slot.colspan == 1 {
                col_min[col] = col_min[col].max(min);
                col_max[col] = col_max[col].max(max);
                tracks[col].constrained |= constrained;
                tracks[col].percent = tracks[col].percent.max(percentage_inline_contribution(&cell.style));
            } else {
                if matches!(cell.style.box_.height, CssLength::Percent(_)) {
                    percent_spans.push((col, slot.colspan, percentage_inline_contribution(&cell.style)));
                }
                min_spans.push((col, slot.colspan, min));
                max_spans.push((col, slot.colspan, max));
            }
        }
    }
    let weights = col_max.clone();
    distribute_spanned_percentages(&mut tracks, &weights, &mut percent_spans);
    clamp_column_percentages(&mut tracks);
    distribute_column_spans(&mut col_min, &weights, &tracks, &mut min_spans, spacing_i);
    distribute_column_spans(&mut col_max, &weights, &tracks, &mut max_spans, spacing_i);
    let total_spacing_i = if num_cols > 0 { spacing_i * (num_cols + 1) as f32 } else { 0.0 };
    let mut preferred_min = col_min.iter().sum::<f32>() + total_spacing_i;
    let mut preferred_max = col_max.iter().sum::<f32>() + total_spacing_i;
    // Percentage columns widen the max-content inline size so that each gets
    // its share of it: a column's max-content over its percentage, and the
    // other columns' over what the percentages leave (Chrome 155
    // `tables2/c5.html`: a 25% "xx" column makes a 4x taller table).
    let percent_total: f32 = tracks.iter().map(|track| track.percent).sum();
    if percent_total > 0.0 {
        let mut content = 0.0f32;
        let mut other = 0.0f32;
        for (track, &max) in tracks.iter().zip(&col_max) {
            if track.percent > 0.0 { content = content.max(max * 100.0 / track.percent); }
            else { other += max; }
        }
        if percent_total < 100.0 { content = content.max(other * 100.0 / (100.0 - percent_total)); }
        preferred_max = preferred_max.max(content + total_spacing_i);
    }
    // Captions span the grid's inline size; their min-content floors it.
    for &ci in caption_indices {
        let caption = &node.children[ci];
        let (min, _) = outer_inline_sizes(engine, caption, font_px, root_font_px);
        let floor = (min - rbox.inner_v_space()).max(0.0);
        preferred_min = preferred_min.max(floor);
        preferred_max = preferred_max.max(floor);
    }
    let (min_inline, max_inline) = engine.resolved_content_height_limits(
        &node.style, rbox, c.available_height, font_px, root_font_px);
    let definite_inline = rbox.content_height
        .filter(|_| !node.style.box_.height.is_auto() || c.forced_height.is_some());
    let mut grid_inline = match definite_inline {
        Some(height) => height,
        None => {
            // Shrink-to-fit in the inline axis (CSS 2.1 §10.3.5); an
            // orthogonal table takes the viewport's height as available.
            let available = (c.available_height.unwrap_or(engine.viewport_h) - rbox.v_space()).max(0.0);
            preferred_min.max(available).min(preferred_max)
        }
    };
    // The fixed algorithm ignores cell content (CSS 2.1 §17.5.2.1).
    let fixed_layout = node.style.table_layout_fixed && definite_inline.is_some();
    grid_inline = grid_inline.min(max_inline).max(min_inline)
        .max(if fixed_layout { 0.0 } else { preferred_min });
    let mut col_sizes = vec![0.0f32; num_cols];
    // CSS 2.1 §17.5.2.1 along the inline axis: with `table-layout: fixed`
    // and a definite inline size (physical height), column elements and the
    // first row's cells set the column sizes, the other columns share what
    // is left, extra space goes to the columns in proportion, and the table
    // grows to fit them. An auto inline size uses the automatic algorithm,
    // as in Chrome 155 (`wm5/vfix.html`).
    if fixed_layout && num_cols > 0 {
        let available = (grid_inline - total_spacing_i).max(0.0);
        let mut fixed = col_specified;
        if num_rows > 0 {
            for col in origins.columns(grid, 0) {
                let slot = &grid[0][col];
                let Some((row_idx, ci)) = slot.box_path else { continue };
                let cell = &row_ref(node, &row_refs[row_idx]).children[ci];
                if !definite(&cell.style.box_.height) { continue; }
                let _borders = used_borders((row_idx, ci)).map(|widths| engine.enter_used_borders(cell, widths));
                let cell_font = cell.style.font_size_px(font_px, root_font_px);
                let edges = engine.res_box_for_node(cell, cell_font, c.available_width, root_font_px).inner_v_space();
                let size = engine.res_len_for_style(&cell.style, &cell.style.box_.height, cell_font, 0.0, root_font_px)
                    + if cell.style.box_.box_sizing == BoxSizing::BorderBox { 0.0 } else { edges };
                let span = slot.colspan.max(1).min(num_cols - slot.owner_col);
                let share = ((size - spacing_i * (span - 1) as f32) / span as f32).max(0.0);
                for track in fixed.iter_mut().skip(slot.owner_col).take(span) {
                    track.get_or_insert(share);
                }
            }
        }
        let assigned: f32 = fixed.iter().flatten().sum();
        let unset = fixed.iter().filter(|size| size.is_none()).count();
        let rest = (available - assigned).max(0.0);
        for (size, track) in col_sizes.iter_mut().zip(&fixed) {
            *size = track.unwrap_or(rest / unset.max(1) as f32);
        }
        if unset == 0 && assigned < available {
            let extra = available - assigned;
            for size in &mut col_sizes {
                *size += if assigned > 0.0 { extra * *size / assigned } else { extra / num_cols as f32 };
            }
        }
        grid_inline = grid_inline.max(col_sizes.iter().sum::<f32>() + total_spacing_i);
    } else if num_cols > 0 {
        distribute_used_column_widths(&mut col_sizes, &col_min, &col_max, &mut tracks,
            (grid_inline - total_spacing_i).max(0.0));
    }
    // Collapsed columns keep their size for the cells laid out below, then
    // give up their size and spacing (CSS 2.1 §17.5.5).
    let collapsed_cols = collapsed_column_tracks(node, col_indices, num_cols);
    grid_inline -= (0..num_cols).filter(|&c| collapsed_cols[c]).map(|c| col_sizes[c] + spacing_i).sum::<f32>();
    grid_inline = grid_inline.max(0.0);
    let col_offsets = track_offsets(&col_sizes, &collapsed_cols, spacing_i);

    // ── Lay cells out at their inline size; natural block sizes ──────────────
    let content_x = c.x + rbox.margin_left + rbox.border_left + rbox.padding_left;
    let content_y = c.y + rbox.margin_top + rbox.border_top + rbox.padding_top;
    let mut row_sizes = vec![0.0f32; num_rows];
    let mut rowspans = Vec::new();
    let mut natural = Vec::new();
    // Baseline-aligned cells (CSS 2.1 §17.5.3 along the block axis): each
    // cell's baseline offset from its block-start border edge, and per row
    // the largest offset and the largest extent past it.
    let rl_flow = block_start_side(mode) == PhysicalSide::Right;
    let mut cell_baselines = Vec::new();
    let mut row_baselines = vec![(0.0f32, 0.0f32); num_rows];
    for r in 0..num_rows {
        for col in origins.columns(grid, r) {
            let slot = grid[r][col].clone();
            let Some((row_idx, ci)) = slot.box_path else { continue };
            let inline = span_extent(&col_sizes, slot.owner_col, slot.colspan, spacing_i);
            let widths = used_borders((row_idx, ci));
            let cell = &mut row_ref_mut(node, &row_refs[row_idx]).children[ci];
            let _borders = widths.map(|widths| engine.enter_used_borders(cell, widths));
            let cell_font = cell.style.font_size_px(font_px, root_font_px);
            let rb = engine.res_box_for_node(cell, cell_font, c.available_width, root_font_px);
            cell.layout.layout_dirty = true;
            // An orthogonal (horizontal) cell's block size is its width,
            // shrink-to-fit like an orthogonal inline-block (Chrome 154: an
            // "abc" cell in a vertical-rl table is 36.13px wide).
            let fit = (inline_axis_is_horizontal(cell.style.text.writing_mode) && cell.style.box_.width.is_auto())
                .then(|| engine.max_content_width(cell, font_px, root_font_px)
                    .min((c.available_width - rb.h_space()).max(0.0)));
            let mut constraints = Constraints::with_forced(c.available_width, content_x, content_y,
                font_px, root_font_px, fit, Some((inline - rb.inner_v_space()).max(0.0)));
            constraints.available_height = Some(inline);
            engine.layout_box(cell, &constraints);
            let size = cell.layout.border_rect.w;
            natural.push(size);
            let baseline = (slot.rowspan == 1 && matches!(cell.style.box_.vertical_align, VerticalAlign::Baseline)
                && !inline_axis_is_horizontal(cell.style.text.writing_mode))
                .then(|| cell_baseline_offset(cell, rl_flow));
            cell_baselines.push(baseline);
            if let Some(offset) = baseline {
                let (before, after) = &mut row_baselines[r];
                *before = before.max(offset);
                *after = after.max(size - offset);
            }
            if slot.rowspan == 1 { row_sizes[r] = row_sizes[r].max(size); }
            else { rowspans.push((r, slot.rowspan, size)); }
        }
        let (before, after) = row_baselines[r];
        row_sizes[r] = row_sizes[r].max(before + after);
        let row = row_ref(node, &row_refs[r]);
        if definite(&row.style.box_.width) {
            let size = engine.res_len(&row.style.box_.width, row.style.font_size_px(font_px, root_font_px),
                0.0, root_font_px);
            row_sizes[r] = row_sizes[r].max(size);
        }
    }
    // Spanning cells grow the rows they cross, shortest spans first, in
    // proportion to the rows' sizes (evenly when they are all empty).
    rowspans.sort_by_key(|&(r, span, _)| (span, r));
    for (r, span, size) in rowspans {
        let end = (r + span).min(num_rows);
        let current = span_extent(&row_sizes, r, span, spacing_b);
        if size <= current { continue; }
        let extra = size - current;
        let total: f32 = row_sizes[r..end].iter().sum();
        let count = (end - r) as f32;
        for row in &mut row_sizes[r..end] {
            *row += if total > 0.0 { extra * *row / total } else { extra / count };
        }
    }
    let total_spacing_b = if num_rows > 0 { spacing_b * (num_rows + 1) as f32 } else { 0.0 };
    let natural_block = row_sizes.iter().sum::<f32>() + total_spacing_b;
    let grid_block = rbox.content_width
        .filter(|_| !node.style.box_.width.is_auto() || c.forced_width.is_some())
        .map_or(natural_block, |width| width.max(natural_block));
    if grid_block > natural_block && num_rows > 0 {
        let extra = grid_block - natural_block;
        let total: f32 = row_sizes.iter().sum();
        for row in &mut row_sizes {
            *row += if total > 0.0 { extra * *row / total } else { extra / num_rows as f32 };
        }
    }
    let collapsed_rows: Vec<bool> = row_refs.iter().map(|rr| row_is_collapsed(node, rr)).collect();
    let grid_block = (grid_block - (0..num_rows).filter(|&r| collapsed_rows[r])
        .map(|r| row_sizes[r] + spacing_b).sum::<f32>()).max(0.0);
    let row_offsets = track_offsets(&row_sizes, &collapsed_rows, spacing_b);
    let used = |sizes: &[f32], collapsed: &[bool]| -> Vec<f32> {
        sizes.iter().zip(collapsed).map(|(&size, &gone)| if gone { 0.0 } else { size }).collect()
    };
    let (used_rows, used_cols) = (used(&row_sizes, &collapsed_rows), used(&col_sizes, &collapsed_cols));

    // ── Captions: laid out at the grid's inline size ────────────────────────
    let grid_border_inline = grid_inline + rbox.inner_v_space();
    let mut caption_widths = [0.0f32; 2]; // [left, right]
    for &ci in caption_indices {
        let caption = &mut node.children[ci];
        let caption_font = caption.style.font_size_px(font_px, root_font_px);
        let rb = engine.res_box_for_node(caption, caption_font, c.available_width, root_font_px);
        caption.layout.layout_dirty = true;
        // An auto inline size fills the grid's; a definite one keeps its
        // size and is aligned along the grid below (`align_caption_inline`).
        let fill = caption.style.box_.height.is_auto().then(|| (grid_border_inline - rb.v_space()).max(0.0));
        // An orthogonal (horizontal) caption still fills the grid's inline
        // size (its height) and shrinks to fit in its own inline axis
        // (Chrome 155 `tables2/c8.html`: "cap tion" beside a 60px-tall
        // vertical-rl grid is 96.33x60).
        let fit = (inline_axis_is_horizontal(caption.style.text.writing_mode) && caption.style.box_.width.is_auto())
            .then(|| engine.max_content_width(caption, font_px, root_font_px)
                .min((c.available_width - rb.h_space()).max(0.0)));
        // Its available width is its own margin box, so its inline-axis
        // margins are not stretched to fill the table's containing block.
        let available = fit.map_or(c.available_width, |fit| fit + rb.h_space());
        let mut constraints = Constraints::with_forced(available, 0.0, 0.0, font_px, root_font_px,
            fit, fill);
        constraints.available_height = Some(grid_border_inline);
        engine.layout_box(caption, &constraints);
        let right = caption_physical_side(caption.style.text.caption_side, &node.style) == PhysicalSide::Right;
        caption_widths[usize::from(right)] += caption_margin_box_width(caption);
    }
    let grid_border_x = c.x + rbox.margin_left + caption_widths[0];
    let grid_border_y = c.y + rbox.margin_top;
    let grid_content_x = grid_border_x + rbox.border_left + rbox.padding_left;
    let grid_content_y = grid_border_y + rbox.border_top + rbox.padding_top;
    let grid_border_rect = Rect::new(grid_border_x, grid_border_y,
        grid_block + rbox.inner_h_space(), grid_border_inline);
    // Place captions outward from the grid in source order: block-start ones
    // stack away from it starting at the outer edge, as top captions do.
    let block_start = block_start_side(mode);
    let mut used = [0.0f32; 2];
    for &ci in caption_indices {
        let caption = &mut node.children[ci];
        let side = caption_physical_side(caption.style.text.caption_side, &node.style);
        let right = side == PhysicalSide::Right;
        let index = usize::from(right);
        let width = caption_margin_box_width(caption);
        let outer_first = side == block_start;
        let margin_x = match (right, outer_first) {
            (false, true) => grid_border_rect.x - caption_widths[0] + used[0],
            (false, false) => grid_border_rect.x - used[0] - width,
            (true, true) => grid_border_rect.right() + caption_widths[1] - used[1] - width,
            (true, false) => grid_border_rect.right() + used[1],
        };
        used[index] += width;
        let dx = margin_x + caption.layout.resolved_margin_left - caption.layout.border_rect.x;
        let dy = grid_border_y + caption.layout.resolved_margin_top - caption.layout.border_rect.y;
        shift_rects(caption, dx, dy);
        align_caption_inline(caption, &node.style, grid_border_rect);
        let offset = if matches!(caption.style.box_.position, Position::Relative | Position::Sticky) {
            let caption_font = caption.style.font_size_px(font_px, root_font_px);
            // Percentage `top`/`bottom` resolve against the wrapper's height
            // (the table's inline size) only when the table's height is
            // specified; otherwise they behave as `auto` (CSS 2.1 §9.3.2).
            let table_h = &node.style.box_.height;
            let basis = (!table_h.is_auto() && !table_h.has_percentage()).then_some(grid_border_rect.h);
            let (dx, dy) = crate::layout::block::relative_offset_in(engine, caption, caption_font,
                grid_border_rect.w, basis, node.style.text.direction == Direction::RTL, root_font_px);
            if dx != 0.0 || dy != 0.0 { shift_rects(caption, dx, dy); }
            (dx, dy)
        } else { (0.0, 0.0) };
        caption.layout.set_caption_relative_offset(offset);
    }

    // ── Place cells, rows and row groups physically ─────────────────────────
    let rl = block_start == PhysicalSide::Right;
    let direction = vertical_table_direction(&node.style);
    let node_rtl = direction == Direction::RTL;
    let bottom_start = inline_start_side(mode, direction) == PhysicalSide::Bottom;
    let block_x = |offset: f32, extent: f32| if rl { grid_content_x + grid_block - offset - extent }
        else { grid_content_x + offset };
    let inline_y = |offset: f32, extent: f32| if bottom_start { grid_content_y + grid_inline - offset - extent }
        else { grid_content_y + offset };
    let mut natural = natural.into_iter();
    let mut cell_baselines = cell_baselines.into_iter();
    for r in 0..num_rows {
        for col in origins.columns(grid, r) {
            let slot = grid[r][col].clone();
            let Some((row_idx, ci)) = slot.box_path else { continue };
            let natural_w = natural.next().unwrap_or(0.0);
            let baseline = cell_baselines.next().flatten();
            let cell_w = spanned_track_extent(&row_sizes, &collapsed_rows, r, slot.rowspan, spacing_b);
            let cell_h = spanned_track_extent(&col_sizes, &collapsed_cols, slot.owner_col, slot.colspan, spacing_i);
            let x = block_x(row_offsets[r], cell_w);
            let y = inline_y(col_offsets[slot.owner_col], cell_h);
            let row_basis = specified_height_basis(engine, row_ref(node, &row_refs[row_idx]), font_px, root_font_px);
            let widths = used_borders((row_idx, ci));
            let cell = &mut row_ref_mut(node, &row_refs[row_idx]).children[ci];
            // An orthogonal (horizontal) cell's inline size is its row's
            // width: its lines are laid out again at that size, so
            // `text-align` aligns them within it (WPT css-writing-modes
            // `table-cell-align-006`, `table.h`).
            let natural_w = if inline_axis_is_horizontal(cell.style.text.writing_mode)
                && (cell_w - natural_w).abs() > 0.01
            {
                let _borders = widths.map(|widths| engine.enter_used_borders(cell, widths));
                let cell_font = cell.style.font_size_px(font_px, root_font_px);
                let rb = engine.res_box_for_node(cell, cell_font, c.available_width, root_font_px);
                let inline = span_extent(&col_sizes, slot.owner_col, slot.colspan, spacing_i);
                cell.layout.layout_dirty = true;
                let mut constraints = Constraints::with_forced(c.available_width, content_x, content_y,
                    font_px, root_font_px, Some((cell_w - rb.h_space()).max(0.0)),
                    Some((inline - rb.inner_v_space()).max(0.0)));
                constraints.available_height = Some(inline);
                engine.layout_box(cell, &constraints);
                cell.layout.border_rect.w
            } else { natural_w };
            // `vertical-align` aligns in the cell's block axis: the table's
            // for a cell in its writing mode (top is block-start), physical
            // y for an orthogonal horizontal cell (WPT css-writing-modes
            // `table-cell-valign-001`).
            let (offset_x, offset_y) = if inline_axis_is_horizontal(cell.style.text.writing_mode) {
                let layout = &cell.layout;
                let edges = layout.resolved_pad_top + layout.resolved_pad_bottom
                    + layout.resolved_border_top + layout.resolved_border_bottom;
                let free = (cell_h - edges - natural_content_height(cell)).max(0.0);
                (0.0, match cell.style.box_.vertical_align {
                    VerticalAlign::Middle => free / 2.0,
                    VerticalAlign::Bottom => free,
                    _ => 0.0,
                })
            } else {
                let free = (cell_w - natural_w).max(0.0);
                let start_offset = if rl { free } else { 0.0 };
                let end_offset = free - start_offset;
                // A baseline cell puts its baseline at the row's, measured
                // from the block-start (right in -rl) edge.
                let shift = baseline.map_or(0.0, |offset| (row_baselines[r].0 - offset).max(0.0));
                (match cell.style.box_.vertical_align {
                    VerticalAlign::Middle => free / 2.0,
                    VerticalAlign::Bottom => end_offset,
                    _ if rl => (start_offset - shift).max(0.0),
                    _ => (start_offset + shift).min(free),
                }, 0.0)
            };
            let dx = x + offset_x - cell.layout.border_rect.x;
            let dy = y + offset_y - cell.layout.border_rect.y;
            shift_rects(cell, dx, dy);
            // Like horizontal cells, the boxes take the allocated size; the
            // content keeps the position alignment gave it.
            let layout = &mut cell.layout;
            layout.border_rect = Rect::new(x, y, cell_w, cell_h);
            layout.margin_rect = layout.border_rect;
            layout.padding_rect = Rect::new(x + layout.resolved_border_left, y + layout.resolved_border_top,
                (cell_w - layout.resolved_border_left - layout.resolved_border_right).max(0.0),
                (cell_h - layout.resolved_border_top - layout.resolved_border_bottom).max(0.0));
            // A vertical flow maps its logical lines against the content
            // box, so it keeps its natural block size where alignment put it;
            // only its inline size takes the allocated track.
            layout.content_rect.y = layout.padding_rect.y + layout.resolved_pad_top;
            layout.content_rect.h = (layout.padding_rect.h - layout.resolved_pad_top - layout.resolved_pad_bottom).max(0.0);
            if inline_axis_is_horizontal(cell.style.text.writing_mode) {
                layout.content_rect.x = layout.padding_rect.x + layout.resolved_pad_left;
                layout.content_rect.w = (layout.padding_rect.w - layout.resolved_pad_left - layout.resolved_pad_right).max(0.0);
            }
            layout.baseline = layout.border_rect.bottom();
            if matches!(cell.style.box_.position, Position::Relative | Position::Sticky) {
                // Percentage `top`/`bottom` resolve against the row's
                // specified height, `auto` without one (as in `table.rs`).
                crate::layout::block::apply_relative_offset_in(engine, cell,
                    cell.style.font_size_px(font_px, root_font_px), grid_block, row_basis,
                    node_rtl, root_font_px);
            }
            if crate::layout::establishes_positioned_containing_block(cell) {
                let containing_rect = cell.layout.padding_rect;
                let cell_font = cell.style.font_size_px(font_px, root_font_px);
                crate::layout::relayout_positioned_descendants_against_final_cb(
                    engine, cell, containing_rect, cell_font, root_font_px, true);
            }
        }
        let rect = Rect::new(block_x(row_offsets[r], used_rows[r]), grid_content_y + spacing_i,
            used_rows[r], (grid_inline - 2.0 * spacing_i).max(0.0));
        let group_basis = row_refs[r].grandchild_idx.and_then(|_|
            specified_height_basis(engine, &node.children[row_refs[r].child_idx], font_px, root_font_px));
        let row = row_ref_mut(node, &row_refs[r]);
        assign_track_box(row, rect);
        row.layout.baseline = rect.bottom();
        if matches!(row.style.box_.position, Position::Relative | Position::Sticky) {
            crate::layout::block::apply_relative_offset_in(engine, row,
                row.style.font_size_px(font_px, root_font_px), grid_block, group_basis, node_rtl, root_font_px);
        }
        publish_table_scroll_extents(engine, row);
    }
    for child in node.children.iter_mut() {
        if !matches!(child.used_display(),
            Display::TableRowGroup | Display::TableHeaderGroup | Display::TableFooterGroup) { continue; }
        let rows: Vec<Rect> = child.children.iter().filter(|row| row.used_display() == Display::TableRow)
            .map(|row| row.layout.border_rect).collect();
        let rect = rows.iter().copied().reduce(|a, b| {
            let (x, y) = (a.x.min(b.x), a.y.min(b.y));
            Rect::new(x, y, a.right().max(b.right()) - x, a.bottom().max(b.bottom()) - y)
        }).unwrap_or(Rect::new(grid_content_x, grid_content_y, 0.0, 0.0));
        child.layout.content_rect = rect;
        child.layout.padding_rect = rect;
        child.layout.border_rect = rect;
        child.layout.margin_rect = rect;
        publish_table_scroll_extents(engine, child);
    }
    // Column boxes: inline-axis strips across the block-axis tracks.
    let strip_x = grid_content_x + spacing_b;
    let strip_w = (grid_block - 2.0 * spacing_b).max(0.0);
    let mut col = 0;
    let mut active_group = None;
    let mut group_start = 0;
    for &(i, j) in col_indices {
        if active_group != Some(i) { active_group = Some(i); group_start = col; }
        let column = j.map_or(&node.children[i], |j| &node.children[i].children[j]);
        let end = (col + column_span_attribute(column, "span")).min(num_cols);
        let extent = if end > col { spanned_track_extent(&col_sizes, &collapsed_cols, col, end - col, spacing_i) } else { 0.0 };
        let rect = Rect::new(strip_x, inline_y(col_offsets.get(col).copied().unwrap_or(spacing_i), extent),
            strip_w, extent);
        if let Some(j) = j {
            assign_track_box(&mut node.children[i].children[j], rect);
            let group_extent = if end > group_start {
                spanned_track_extent(&col_sizes, &collapsed_cols, group_start, end - group_start, spacing_i)
            } else { 0.0 };
            let group_y = inline_y(col_offsets.get(group_start).copied().unwrap_or(spacing_i), group_extent);
            assign_track_box(&mut node.children[i], Rect::new(strip_x, group_y, strip_w, group_extent));
        } else {
            assign_track_box(&mut node.children[i], rect);
        }
        col = end;
    }
    assign_table_background_cells(node, row_refs, grid, col_indices, num_cols);
    if let Some(model) = &model {
        // Logical rectangles: x along the inline axis, y along the block axis.
        let rows: Vec<Rect> = (0..num_rows)
            .map(|r| Rect::new(0.0, row_offsets[r], grid_inline, used_rows[r])).collect();
        emit_collapsed_border_segments(node, row_refs, &rows, &used_cols, &col_offsets, model);
        let to_physical = |segments: &mut Vec<CollapsedBorderSegment>| for segment in segments {
            let r = segment.rect;
            segment.rect = Rect::new(block_x(r.y, r.h), inline_y(r.x, r.w), r.h, r.w);
            // Logical x (inline) is physical y, logical y (block) physical x.
            segment.pattern = segment.pattern.map(|(a, b)| {
                let start = if segment.axis == 0 { inline_y(a, b - a) } else { block_x(a, b - a) };
                (start, start + b - a)
            });
            segment.axis = 1 - segment.axis.min(1);
        };
        to_physical(&mut node.layout.collapsed_border_segments);
        for &(ri, ci) in &model.paths {
            to_physical(&mut row_ref_mut(node, &row_refs[ri]).children[ci].layout.collapsed_border_segments);
        }
    }

    clear_dirty(node);
    let total_w = caption_widths[0] + grid_border_rect.w + caption_widths[1];
    let captions_h = caption_indices.iter().map(|&ci| caption_margin_box_height(&node.children[ci]))
        .fold(0.0f32, f32::max);
    let total_h = grid_border_inline.max(captions_h);
    let result = finish_table(node, rbox,
        c.x + rbox.margin_left + rbox.border_left + rbox.padding_left,
        c.y + rbox.margin_top + rbox.border_top + rbox.padding_top,
        (total_w - rbox.inner_h_space()).max(0.0), (total_h - rbox.inner_v_space()).max(0.0));
    node.layout.baseline = grid_border_rect.bottom();
    if !caption_indices.is_empty() {
        node.layout.box_fragments.reserve_exact(1);
        node.layout.box_fragments.push(grid_border_rect);
    }
    let containing_rect = if crate::layout::establishes_positioned_containing_block(node) {
        node.layout.padding_rect
    } else { engine.pos_cb.get() };
    for &i in abs_children {
        layout_positioned(engine, &mut node.children[i], containing_rect, font_px, root_font_px);
    }
    node.layout.set_collapsed_margins(rbox.margin_top, rbox.margin_bottom);
    publish_table_scroll_extents(engine, node);
    node.layout.layout_dirty = false;
    result
}

/// How far a vertical cell's first baseline lies from its block-start border
/// edge: its first line's (central, or alphabetic for sideways text), or the
/// block-end content edge when it has no line (CSS 2.1 §17.5.3).
fn cell_baseline_offset(cell: &WebCore, rl: bool) -> f32 {
    let border = cell.layout.border_rect;
    let content = cell.layout.content_rect;
    match crate::layout::flex::vertical_first_baseline_x(cell) {
        Some(x) if rl => border.right() - x,
        Some(x) => x - border.x,
        None if rl => border.right() - content.x,
        None => content.right() - border.x,
    }
}

/// A horizontal cell's in-flow content height from its content edge: its last
/// line or lowest child (as `table.rs` measures middle/bottom alignment).
fn natural_content_height(cell: &WebCore) -> f32 {
    let top = cell.layout.content_rect.y;
    let mut height = cell.layout.line_cache.last().map_or(0.0, |line| line.y - top + line.height);
    for child in &cell.children {
        if child.used_display() == Display::None
            || (child.is_text_node() && child.layout.margin_rect.w == 0.0 && child.layout.margin_rect.h == 0.0)
        {
            continue;
        }
        height = height.max(child.layout.margin_rect.bottom() - top);
    }
    if height <= 0.0 { cell.layout.content_rect.h } else { height }
}

/// The table's min- and max-content width: its block size, from a layout of
/// a copy at the supplied or natural inline size.
pub(super) fn intrinsic_width(engine: &LayoutEngine, table: &WebCore, font_px: f32,
    root_font_px: f32, max_content: bool, forced_height: Option<f32>) -> f32 {
    let mut copy = table.clone();
    copy.layout.layout_dirty = true;
    if !max_content {
        // A content minimum measures the grid's own tracks. The caller
        // handles the table's preferred width and flex min/max constraints.
        let style = std::sync::Arc::make_mut(&mut copy.style);
        style.box_.width = CssLength::Auto;
        style.box_.min_width = CssLength::Auto;
        style.box_.max_width = CssLength::None;
    }
    let mut constraints = Constraints::new(engine.viewport_w, 0.0, 0.0, font_px, root_font_px);
    constraints.forced_height = forced_height;
    constraints.available_height = forced_height;
    engine.layout_box(&mut copy, &constraints);
    copy.layout.content_rect.w
}
