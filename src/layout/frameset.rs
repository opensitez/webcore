//! HTML rendering: frames and framesets (data/ecma/html/source).

use super::{
    Constraints, LayoutEngine, ResolvedBox, block, clear_layout_children, clear_layout_subtree,
};
use crate::types::{BorderStyle, CollapsedBorderSegment, Color, Display, Rect, WebCore};

#[derive(Clone, Copy)]
struct FrameBorder {
    enabled: bool,
    color: Color,
}

impl Default for FrameBorder {
    fn default() -> Self {
        Self {
            enabled: true,
            color: Color::rgb(128, 128, 128),
        }
    }
}

fn frame_border(node: &WebCore, inherited: FrameBorder) -> FrameBorder {
    FrameBorder {
        enabled: node
            .attributes
            .get("frameborder")
            .map_or(inherited.enabled, |value| {
                matches!(value.as_bytes().first(), Some(b'1' | b'y' | b'Y'))
            }),
        color: node
            .attributes
            .get("bordercolor")
            .and_then(|value| crate::css::parse_color(value))
            .filter(|color| color.a == 255)
            .unwrap_or(inherited.color),
    }
}

// Existing border segments paint legacy cell borders without changing the
// partition surface or mutating the computed CSS style.
fn outline(node: &mut WebCore, rect: Rect, color: Color, inset: f32) {
    let w = (rect.w - 2.0 * inset).max(0.0);
    let h = (rect.h - 2.0 * inset).max(0.0);
    let thickness = 1.0_f32.min(w / 2.0).min(h / 2.0);
    if thickness <= 0.0 {
        return;
    }
    let x = rect.x + inset;
    let y = rect.y + inset;
    for (rect, axis) in [
        (Rect::new(x, y, w, thickness), 0),
        (Rect::new(x, y + h - thickness, w, thickness), 0),
        (Rect::new(x, y, thickness, h), 1),
        (Rect::new(x + w - thickness, y, thickness, h), 1),
    ] {
        node.layout
            .collapsed_border_segments
            .push(CollapsedBorderSegment {
                rect,
                width: thickness,
                color,
                style: BorderStyle::Solid,
                axis,
                pattern: None,
            });
    }
}

fn clear_surface(node: &mut WebCore) {
    clear_layout_subtree(node);
    fn clear_segments(node: &mut WebCore) {
        node.layout.collapsed_border_segments.clear();
        for child in &mut node.children {
            clear_segments(child);
        }
    }
    clear_segments(node);
}

#[derive(Clone, Copy, PartialEq)]
enum Unit {
    Absolute,
    Percentage,
    Relative,
}

fn partitions(input: Option<&str>, dimension: f32) -> Vec<f32> {
    let entries: Vec<(f64, Unit)> = match input {
        None => vec![(1.0, Unit::Relative)],
        Some(input) => input
            .strip_suffix(',')
            .unwrap_or(input)
            .split(',')
            .map(|token| {
                let token =
                    token.trim_matches(|c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c'));
                let digits = token.bytes().take_while(u8::is_ascii_digit).count();
                let mut value = token[..digits]
                    .parse::<f64>()
                    .unwrap_or(0.0)
                    .min(f32::MAX as f64);
                let mut position = digits;
                if token.as_bytes().get(position) == Some(&b'.') {
                    position += 1;
                    let mut place = 0.1;
                    while let Some(&byte) = token.as_bytes().get(position) {
                        if byte.is_ascii_digit() {
                            value += (byte - b'0') as f64 * place;
                            place *= 0.1;
                        } else if !matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | b'\x0c') {
                            break;
                        }
                        position += 1;
                    }
                }
                let suffix = token[position..]
                    .trim_start_matches(|c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c'));
                let unit = if token.is_empty() || suffix.starts_with('*') {
                    Unit::Relative
                } else if suffix.starts_with('%') {
                    Unit::Percentage
                } else {
                    Unit::Absolute
                };
                (
                    if unit == Unit::Relative && value == 0.0 {
                        1.0
                    } else {
                        value
                    },
                    unit,
                )
            })
            .collect(),
    };
    let mut output = vec![0.0; entries.len()];
    let dimension = dimension.max(0.0) as f64;
    let mut remaining = dimension;
    // Absolute tracks have priority over percentages; stars share the rest.
    for unit in [Unit::Absolute, Unit::Percentage, Unit::Relative] {
        let total: f64 = entries
            .iter()
            .filter(|(_, u)| *u == unit)
            .map(|(v, _)| v)
            .sum();
        if total == 0.0 {
            continue;
        }
        let requested = match unit {
            Unit::Absolute => total,
            Unit::Percentage => total * dimension / 100.0,
            Unit::Relative => remaining,
        };
        let allocated = requested.min(remaining);
        for (i, (value, entry_unit)) in entries.iter().enumerate() {
            if *entry_unit == unit {
                output[i] = (value / total * allocated) as f32;
            }
        }
        remaining = (remaining - allocated).max(0.0);
    }
    output
}

pub(super) fn layout(
    engine: &LayoutEngine,
    node: &mut WebCore,
    c: &Constraints,
    font_px: f32,
) -> f32 {
    layout_surface(engine, node, c, font_px, None, engine.layout_depth.get())
}

fn layout_surface(
    engine: &LayoutEngine,
    node: &mut WebCore,
    c: &Constraints,
    font_px: f32,
    parent_border: Option<FrameBorder>,
    depth: usize,
) -> f32 {
    if node.used_display() == Display::None || depth >= super::stack_guard::max_tree_depth() {
        clear_surface(node);
        return 0.0;
    }
    let nested = c.forced_width.is_some() && c.forced_height.is_some();
    let (x, y, width, height) = if nested {
        (
            c.x,
            c.y,
            c.forced_width.unwrap().max(0.0),
            c.forced_height.unwrap().max(0.0),
        )
    } else {
        (
            0.0,
            0.0,
            engine.viewport_w.max(0.0),
            engine.viewport_h.max(0.0),
        )
    };
    // Legacy frameset surfaces are not CSS normal-flow content boxes.
    block::build_box_rects(node, &ResolvedBox::default(), x, y, width, height, 0.0, 0.0);
    node.layout.line_cache.clear();
    node.layout.inline_runs.clear();
    node.layout.collapsed_border_segments.clear();
    let border = frame_border(node, parent_border.unwrap_or_default());
    let visible = node.style.text.visibility;
    if parent_border.is_some() && border.enabled && visible {
        outline(
            node,
            node.layout.border_rect,
            border.color,
            if parent_border.is_some_and(|border| border.enabled) {
                1.0
            } else {
                0.0
            },
        );
    }
    if node.tag == "frame" {
        clear_layout_children(node);
    } else {
        let cols = partitions(node.attributes.get("cols").map(String::as_str), width);
        let rows = partitions(node.attributes.get("rows").map(String::as_str), height);
        if border.enabled && visible {
            let mut row_y = y;
            for &row_h in &rows {
                let mut col_x = x;
                for &col_w in &cols {
                    outline(
                        node,
                        Rect::new(col_x, row_y, col_w, row_h),
                        border.color,
                        0.0,
                    );
                    col_x += col_w;
                }
                row_y += row_h;
            }
        }
        let mut slot = 0;
        let mut cell_x = x;
        let mut cell_y = y;
        for child in &mut node.children {
            if !matches!(child.tag.as_str(), "frame" | "frameset")
                || slot / cols.len() >= rows.len()
            {
                clear_surface(child);
                continue;
            }
            let col = slot % cols.len();
            let row = slot / cols.len();
            let mut child_c = Constraints::with_forced(
                cols[col],
                cell_x,
                cell_y,
                font_px,
                c.root_font_px,
                Some(cols[col]),
                Some(rows[row]),
            );
            child_c.available_height = Some(rows[row]);
            let child_font = child.style.font_size_px(font_px, c.root_font_px);
            layout_surface(engine, child, &child_c, child_font, Some(border), depth + 1);
            cell_x += cols[col];
            slot += 1;
            if slot % cols.len() == 0 {
                cell_x = x;
                cell_y += rows[row];
            }
        }
    }
    node.layout.scroll_width = width;
    node.layout.scroll_height = height;
    node.layout.scroll_left = 0.0;
    node.layout.scroll_top = 0.0;
    node.layout.baseline = y + height;
    node.layout.resolved_content_width = width;
    node.layout.layout_dirty = false;
    node.layout.intrinsic_dirty = false;
    node.layout.last_containing_width = c.available_width;
    node.layout.last_containing_height = c.available_height;
    node.has_dirty_descendant = false;
    node.has_dirty_layout_descendant = false;
    height
}
