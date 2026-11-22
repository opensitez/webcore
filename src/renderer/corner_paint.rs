//! css-borders-4 §3.9 corner shapes in paint.
//!
//! The display-list builder records a box's decorations with plain rounded
//! radii; when the box has a non-`round` `corner-shape`
//! (`ComputedStyle::corner_shapes`), [`reshape_corner_commands`] rewrites
//! the commands it just recorded so each paints through the shaped contour
//! of `types::corner_geometry::contour`, the single geometry shared with hit
//! testing. Background fills, background images and gradients, the overflow
//! clip and replaced-content clips take a path clip at their own box; the
//! border paints as the ring between its outer and inner contours; box
//! shadows and outlines paint their contour at the spread or offset.
//!
//! The rewrite runs only for shaped boxes, so other pages pay nothing, and
//! it is out of line so the recursive paint frames stay lean.

use super::display_list::{DisplayList, PaintCmd};
use crate::types::corner_geometry::contour;
use crate::types::{Color, Rect, WebCore};
use std::sync::Arc;

/// Insets (top, right, bottom, left) of `rect` inside the border box.
fn insets(border: Rect, rect: Rect) -> [f32; 4] {
    [rect.y - border.y, border.right() - rect.right(), border.bottom() - rect.bottom(), rect.x - border.x]
}

struct Shape {
    border: Rect,
    radii: [f32; 4],
    radii_y: [f32; 4],
    shapes: [f32; 4],
}

impl Shape {
    fn polygon(&self, inset: [f32; 4]) -> Vec<(f32, f32)> {
        contour((self.border.x, self.border.y, self.border.w, self.border.h),
            self.radii, self.radii_y, self.shapes, inset)
    }
}

fn add_polygon(builder: &mut tiny_skia::PathBuilder, points: &[(f32, f32)], dx: f32, dy: f32) {
    let Some((&(x, y), rest)) = points.split_first() else { return };
    builder.move_to(x + dx, y + dy);
    for &(x, y) in rest {
        builder.line_to(x + dx, y + dy);
    }
    builder.close();
}

fn rect_polygon(rect: Rect) -> Vec<(f32, f32)> {
    vec![(rect.x, rect.y), (rect.right(), rect.y), (rect.right(), rect.bottom()), (rect.x, rect.bottom())]
}

fn clip(polygons: &[(&[(f32, f32)], f32, f32)], even_odd: bool) -> Option<PaintCmd> {
    let mut builder = tiny_skia::PathBuilder::new();
    for &(points, dx, dy) in polygons {
        add_polygon(&mut builder, points, dx, dy);
    }
    let path = builder.finish()?;
    Some(PaintCmd::PushClipSvgPath {
        path: Arc::new(path),
        fill_rule: if even_odd { tiny_skia::FillRule::EvenOdd } else { tiny_skia::FillRule::Winding },
        origin: (0.0, 0.0),
    })
}

fn fill(rect: Rect, color: Color) -> PaintCmd {
    PaintCmd::FillRect { rect, color, radius: [0.0; 4], radius_y: [0.0; 4] }
}

fn bounds(points: &[(f32, f32)]) -> Rect {
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for &(x, y) in points {
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    }
    if x1 < x0 { Rect::new(0.0, 0.0, 0.0, 0.0) } else { Rect::new(x0, y0, x1 - x0, y1 - y0) }
}

fn grow(rect: Rect, by: f32) -> Rect {
    Rect::new(rect.x - by, rect.y - by, rect.w + 2.0 * by, rect.h + 2.0 * by)
}

/// `command` drawn through `area`'s clip, with its own radii cleared.
fn clipped(out: &mut Vec<PaintCmd>, area: &[(f32, f32)], command: PaintCmd) {
    match clip(&[(area, 0.0, 0.0)], false) {
        Some(push) => {
            out.push(push);
            out.push(command);
            out.push(PaintCmd::PopClip);
        }
        None => {}
    }
}

fn border_ring(out: &mut Vec<PaintCmd>, shape: &Shape, rect: Rect, widths: [f32; 4], colors: [Color; 4],
    opacity: f32) {
    let outer_inset = insets(shape.border, rect);
    let inner_inset = [0, 1, 2, 3].map(|side| outer_inset[side] + widths[side].max(0.0));
    let outer = shape.polygon(outer_inset);
    let inner = shape.polygon(inner_inset);
    let Some(ring) = clip(&[(&outer, 0.0, 0.0), (&inner, 0.0, 0.0)], true) else { return };
    ring_fill(out, ring, rect, widths, colors, opacity);
}

/// The ring inside a group masked by the outer contour already: only its
/// inner edge clips, and only when `inner_clip` (the group's mask stops at
/// another edge).
fn border_ring_inner(out: &mut Vec<PaintCmd>, shape: &Shape, rect: Rect, widths: [f32; 4], colors: [Color; 4],
    opacity: f32, inner_clip: bool) {
    let outer_inset = insets(shape.border, rect);
    let inner = shape.polygon([0, 1, 2, 3].map(|side| outer_inset[side] + widths[side].max(0.0)));
    let push = if inner_clip {
        let Some(push) = clip(&[(&rect_polygon(grow(rect, 1.0)), 0.0, 0.0), (&inner, 0.0, 0.0)], true) else { return };
        push
    } else {
        PaintCmd::PushClip { rect: grow(rect, 1.0), radius: [0.0; 4], radius_y: [0.0; 4] }
    };
    ring_fill(out, push, rect, widths, colors, opacity);
}

fn ring_fill(out: &mut Vec<PaintCmd>, ring: PaintCmd, rect: Rect, widths: [f32; 4], colors: [Color; 4],
    opacity: f32) {
    let color = |c: Color| Color { a: (c.a as f32 * opacity.clamp(0.0, 1.0)).round() as u8, ..c };
    out.push(ring);
    if colors.iter().all(|c| *c == colors[0]) {
        out.push(fill(rect, color(colors[0])));
    } else {
        // Each side owns the wedge from the outer to the inner box corners
        // (css-backgrounds-3 §4.4 color transitions at the corners).
        let (o, i) = (rect, Rect::new(rect.x + widths[3], rect.y + widths[0],
            (rect.w - widths[1] - widths[3]).max(0.0), (rect.h - widths[0] - widths[2]).max(0.0)));
        let wedges = [
            [(o.x, o.y), (o.right(), o.y), (i.right(), i.y), (i.x, i.y)],
            [(o.right(), o.y), (o.right(), o.bottom()), (i.right(), i.bottom()), (i.right(), i.y)],
            [(o.right(), o.bottom()), (o.x, o.bottom()), (i.x, i.bottom()), (i.right(), i.bottom())],
            [(o.x, o.bottom()), (o.x, o.y), (i.x, i.y), (i.x, i.bottom())],
        ];
        for side in 0..4 {
            if widths[side] <= 0.0 || colors[side].a == 0 { continue; }
            if let Some(push) = clip(&[(&wedges[side], 0.0, 0.0)], false) {
                out.push(push);
                out.push(fill(rect, color(colors[side])));
                out.push(PaintCmd::PopClip);
            }
        }
    }
    out.push(PaintCmd::PopClip);
}

#[allow(clippy::too_many_arguments)]
/// `blur` is the command's standard deviation (the builder already halved
/// the CSS blur radius, css-backgrounds-3 §6.1.1), used as is.
/// An inset shadow is clipped inside its padding contour unless
/// `clip_inside` is false (the caller's group mask is that contour).
fn shadow(out: &mut Vec<PaintCmd>, shape: &Shape, rect: Rect, color: Color, offset: (f32, f32), blur: f32,
    spread: f32, inset: bool, clip_inside: bool) {
    let reach = blur * 3.0 + spread.abs() + offset.0.abs().max(offset.1.abs()) + 2.0;
    let area = grow(shape.border, reach);
    let filter = |out: &mut Vec<PaintCmd>| if blur > 0.0 {
        out.push(PaintCmd::PushFilter { filters: vec![(0, blur, 0.0, 0.0, Color::TRANSPARENT)] });
    };
    let unfilter = |out: &mut Vec<PaintCmd>| if blur > 0.0 { out.push(PaintCmd::PopFilter); };
    let base = insets(shape.border, rect);
    if !inset {
        // Cast outside the border box only (css-backgrounds-3 §6.1).
        let border = shape.polygon([0.0; 4]);
        let cast = shape.polygon(base.map(|v| v - spread));
        let (Some(outside), Some(cast_clip)) = (clip(&[(&rect_polygon(area), 0.0, 0.0), (&border, 0.0, 0.0)], true),
            clip(&[(&cast, offset.0, offset.1)], false)) else { return };
        out.push(outside);
        filter(out);
        out.push(cast_clip);
        out.push(fill(area, color));
        out.push(PaintCmd::PopClip);
        unfilter(out);
        out.push(PaintCmd::PopClip);
    } else {
        let padding = shape.polygon(base);
        let hole = shape.polygon(base.map(|v| v + spread));
        let (Some(inside), Some(around)) = (clip(&[(&padding, 0.0, 0.0)], false),
            clip(&[(&rect_polygon(area), 0.0, 0.0), (&hole, offset.0, offset.1)], true)) else { return };
        if clip_inside {
            out.push(inside);
        }
        filter(out);
        out.push(around);
        out.push(fill(area, color));
        out.push(PaintCmd::PopClip);
        unfilter(out);
        if clip_inside {
            out.push(PaintCmd::PopClip);
        }
    }
}

fn has_radius(radii: &[f32; 4], radii_y: &[f32; 4]) -> bool {
    radii.iter().chain(radii_y).any(|r| *r > 0.0)
}

/// Rewrite `list.commands[start..]` (one box's own decorations, or its
/// outline) through the box's shaped contour. `border` is the snapped border
/// box in list coordinates and `radii`/`radii_y` its used radii;
/// `overflow_clip` the index of the box's own overflow `PushClip`, if any.
#[inline(never)]
pub(crate) fn reshape_corner_commands(node: &WebCore, list: &mut DisplayList, start: usize, border: Rect,
    (radii, radii_y): ([f32; 4], [f32; 4]), overflow_clip: Option<usize>) -> ContentGroup {
    // Sticky patches address commands by index; a rewrite would shift them.
    if start >= list.commands.len()
        || list.sticky_patches.iter().any(|patch| patch.command >= start || patch.end.is_some_and(|end| end >= start)) {
        return ContentGroup::None;
    }
    if let Some(border_shape) = node.style.border_shape() {
        reshape_border_shape(node, border_shape, list, start, border, overflow_clip);
        return ContentGroup::None;
    }
    let Some(shapes) = node.style.corner_shapes() else { return ContentGroup::None };
    if !has_radius(&radii, &radii_y) {
        return ContentGroup::None;
    }
    let shape = Shape { border, radii, radii_y, shapes };
    // `background-clip: border-area`: the builder's ring (or, with rounded
    // corners, its rasterized border coverage) becomes the contour ring.
    use crate::types::BackgroundClip;
    let border_area = |clip: BackgroundClip| matches!(clip, BackgroundClip::BorderArea | BackgroundClip::BorderAreaText);
    let clips_border_area = border_area(node.style.background.background_clip)
        || node.style.rare.as_ref().is_some_and(|rare| rare.additional_background_layers.iter()
            .any(|layer| border_area(layer.clip)));
    let layout = &node.layout;
    let widths = [layout.resolved_border_top, layout.resolved_border_right, layout.resolved_border_bottom,
        layout.resolved_border_left];
    let (ring_outer, ring_inner) = if clips_border_area { (shape.polygon([0.0; 4]), shape.polygon(widths)) }
        else { (Vec::new(), Vec::new()) };
    let ring_clip = || clip(&[(&ring_outer, 0.0, 0.0), (&ring_inner, 0.0, 0.0)], true);
    let overflow_index = overflow_clip.map(|index| index.checked_sub(start));
    if !clips_border_area && overflow_index != Some(None)
        && let Some(group) = content_group(&shape, &list.commands[start..], overflow_index.flatten(), widths)
    {
        list.commands.truncate(start);
        list.commands.extend(group.0);
        return group.1;
    }
    let mut mask_pops = 0usize;
    let mut seen_border = false;
    let tail = list.commands.split_off(start);
    let mut out = Vec::with_capacity(tail.len() + 8);
    for command in tail {
        if clips_border_area && !seen_border {
            match command {
                PaintCmd::PushClipSvgPath { fill_rule: tiny_skia::FillRule::EvenOdd, .. } => {
                    if let Some(ring) = ring_clip() { out.push(ring); continue; }
                }
                PaintCmd::PushMask { .. } => {
                    if let Some(ring) = ring_clip() {
                        out.push(ring);
                        mask_pops += 1;
                        continue;
                    }
                }
                PaintCmd::PopMask if mask_pops > 0 => {
                    mask_pops -= 1;
                    out.push(PaintCmd::PopClip);
                    continue;
                }
                PaintCmd::Border { .. } => seen_border = true,
                _ => {}
            }
        }
        match command {
            PaintCmd::FillRect { rect, color, radius, radius_y } if has_radius(&radius, &radius_y) => {
                clipped(&mut out, &shape.polygon(insets(border, rect)), fill(rect, color));
            }
            PaintCmd::BackgroundColor { rect, color, radius, radius_y, space } if has_radius(&radius, &radius_y) => {
                clipped(&mut out, &shape.polygon(insets(border, rect)), PaintCmd::BackgroundColor {
                    rect, color, radius: [0.0; 4], radius_y: [0.0; 4], space });
            }
            PaintCmd::Gradient { radii: r, radii_y: ry, clip: area, .. } if has_radius(&r, &ry) => {
                let mut command = command;
                if let PaintCmd::Gradient { radii, radii_y, .. } = &mut command {
                    *radii = [0.0; 4];
                    *radii_y = [0.0; 4];
                }
                clipped(&mut out, &shape.polygon(insets(border, area)), command);
            }
            PaintCmd::BackgroundImage { radii: r, radii_y: ry, clip: area, .. } if has_radius(&r, &ry) => {
                let mut command = command;
                if let PaintCmd::BackgroundImage { radii, radii_y, .. } = &mut command {
                    *radii = [0.0; 4];
                    *radii_y = [0.0; 4];
                }
                clipped(&mut out, &shape.polygon(insets(border, area)), command);
            }
            PaintCmd::PushClip { rect, radius, radius_y } if has_radius(&radius, &radius_y) => {
                match clip(&[(&shape.polygon(insets(border, rect)), 0.0, 0.0)], false) {
                    Some(push) => out.push(push),
                    None => out.push(PaintCmd::PushClip { rect, radius: [0.0; 4], radius_y: [0.0; 4] }),
                }
            }
            PaintCmd::BackdropFilter { source_depth, rect, radii: r, radii_y: ry, filters } if has_radius(&r, &ry) => {
                // The filtered backdrop shows through the contour; replay
                // intersects the backdrop mask with the current clip.
                clipped(&mut out, &shape.polygon(insets(border, rect)), PaintCmd::BackdropFilter {
                    source_depth, rect, radii: [0.0; 4], radii_y: [0.0; 4], filters });
            }
            PaintCmd::Border { rect, widths, colors, radii: r, radii_y: ry, opacity, .. } if has_radius(&r, &ry) => {
                border_ring(&mut out, &shape, rect, widths, colors, opacity);
            }
            PaintCmd::BoxShadow { rect, color, offset_x, offset_y, blur, spread, inset, .. } => {
                shadow(&mut out, &shape, rect, color, (offset_x, offset_y), blur, spread, inset, true);
            }
            PaintCmd::Outline { rect, width, color, .. } => {
                // The outline's outer edge is `rect`; its inner edge the
                // contour `width` inside it (css-ui-4 §3.4 follows the shape).
                let outer_inset = insets(border, rect);
                let outer = shape.polygon(outer_inset);
                let inner = shape.polygon(outer_inset.map(|v| v + width));
                if let Some(ring) = clip(&[(&outer, 0.0, 0.0), (&inner, 0.0, 0.0)], true) {
                    out.push(ring);
                    out.push(fill(bounds(&outer), color));
                    out.push(PaintCmd::PopClip);
                }
            }
            command => out.push(command),
        }
    }
    list.commands.extend(out);
    ContentGroup::None
}

/// What a shaped box's overflow clip opened (see [`content_group`]); the
/// builder closes it after the box's content with [`close_content_group`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ContentGroup {
    #[default]
    None,
    /// The content area alone, masked once by its contour.
    Content,
    /// The ring area and the content area, each masked once and added.
    RingAndContent,
}

/// The commands that close a [`ContentGroup`], after the overflow clip's
/// own `PopClip`.
#[inline(never)]
pub(crate) fn close_content_group(list: &mut DisplayList, group: ContentGroup) {
    close_content_group_into(&mut list.commands, group);
}

fn close_content_group_into(out: &mut Vec<PaintCmd>, group: ContentGroup) {
    match group {
        ContentGroup::None => {}
        ContentGroup::Content => out.extend([PaintCmd::PopFilter, PaintCmd::PopClip]),
        ContentGroup::RingAndContent => out.extend([PaintCmd::PopFilter, PaintCmd::PopClip,
            PaintCmd::PopBlendMode, PaintCmd::PopFilter]),
    }
}

fn same_insets(a: [f32; 4], b: [f32; 4]) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.01)
}

/// A shaped box whose content is clipped at its contour (replaced content,
/// `overflow: clip`): drawing the background, the ring and the content each
/// through its own antialiased mask composited their partial coverages
/// twice where they meet, so the page showed through as a seam (WPT
/// `corner-shape-img-border`) and a background bled past clipped content
/// (`corner-shape-bevel-overflow`; Chrome draws neither). The box is split
/// into two areas whose coverages sum to one at every pixel: the ring area
/// (outer contour minus the content contour) holding the backgrounds and the
/// border, and the content area holding the backgrounds, inset shadows and
/// content. Each is an unclipped group masked once (`PushClipSvgPath` around
/// an identity `PushFilter`, as `clip-path` groups do), and the content area
/// adds onto the ring area (`plus`) inside one isolated layer, so an edge
/// pixel is ring × (1 − c) + content × c. Only shaped boxes take these
/// layers. Returns `None` (the per-draw rewrite applies) when the
/// decorations hold anything else.
fn content_group(shape: &Shape, commands: &[PaintCmd], overflow: Option<usize>, widths: [f32; 4])
    -> Option<(Vec<PaintCmd>, ContentGroup)>
{
    let border = shape.border;
    // Without content the areas meet at the padding edge, and the groups
    // close right after the decorations: the background no longer bleeds
    // past the ring's antialiased outer edge (Chrome's bleed-avoidance clip
    // layer; WPT `corner-shape-img-border-ref`).
    let clip_rect = match overflow {
        Some(index) => match commands.get(index)? {
            PaintCmd::PushClip { rect, .. } => Some(*rect),
            _ => return None,
        },
        None => None,
    };
    let decorations = overflow.unwrap_or(commands.len());
    let content_insets = match clip_rect {
        Some(rect) => insets(border, rect),
        None => {
            // Only a ring over a background reaching under it bleeds.
            let bled = commands.iter().any(|command| matches!(command, PaintCmd::Border { .. }))
                && commands.iter().any(|command| match command {
                    PaintCmd::FillRect { rect, .. } | PaintCmd::BackgroundColor { rect, .. }
                    | PaintCmd::Gradient { clip: rect, .. } | PaintCmd::BackgroundImage { clip: rect, .. } =>
                        insets(border, *rect).iter().zip(widths).any(|(a, w)| *a < w - 0.01),
                    _ => false,
                });
            if !bled || widths.iter().all(|w| *w <= 0.0) {
                return None;
            }
            widths.map(|w| w.max(0.0))
        }
    };
    let content = shape.polygon(content_insets);
    let outer = shape.polygon([0.0; 4]);
    if content.len() < 3 || outer.len() < 3 {
        return None;
    }
    let has_ring = !same_insets(content_insets, [0.0; 4]);
    let (mut before, mut ring, mut inside) = (Vec::new(), Vec::new(), Vec::new());
    // Clips other than the area's own mask, per draw.
    let own_clip = |out: &mut Vec<PaintCmd>, area_insets: [f32; 4], mask_insets: [f32; 4], command: PaintCmd| {
        if same_insets(area_insets, mask_insets) {
            out.push(command);
        } else {
            clipped(out, &shape.polygon(area_insets), command);
        }
    };
    for command in &commands[..decorations] {
        match command.clone() {
            PaintCmd::BoxShadow { rect, color, offset_x, offset_y, blur, spread, inset: false, .. } => {
                if !ring.is_empty() || !inside.is_empty() {
                    return None;
                }
                shadow(&mut before, shape, rect, color, (offset_x, offset_y), blur, spread, false, true);
            }
            PaintCmd::BoxShadow { rect, color, offset_x, offset_y, blur, spread, inset: true, .. } => {
                // Inside the padding edge: the content area's mask clips it
                // when the two edges are one.
                let clip_inside = !same_insets(insets(border, rect), content_insets);
                shadow(&mut inside, shape, rect, color, (offset_x, offset_y), blur, spread, true, clip_inside);
            }
            command @ (PaintCmd::FillRect { .. } | PaintCmd::BackgroundColor { .. } | PaintCmd::Gradient { .. }
                | PaintCmd::BackgroundImage { .. }) => {
                let mut command = command;
                let area = match &mut command {
                    PaintCmd::FillRect { rect, radius, radius_y, .. }
                    | PaintCmd::BackgroundColor { rect, radius, radius_y, .. } => {
                        *radius = [0.0; 4];
                        *radius_y = [0.0; 4];
                        *rect
                    }
                    PaintCmd::Gradient { clip, radii, radii_y, .. }
                    | PaintCmd::BackgroundImage { clip, radii, radii_y, .. } => {
                        *radii = [0.0; 4];
                        *radii_y = [0.0; 4];
                        *clip
                    }
                    _ => return None,
                };
                let area_insets = insets(border, area);
                if area_insets.iter().any(|v| *v < -0.01) {
                    return None;
                }
                // A background reaching under the ring paints in both areas.
                if has_ring && content_insets.iter().zip(area_insets).any(|(c, a)| a < c - 0.01) {
                    own_clip(&mut ring, area_insets, [0.0; 4], command.clone());
                }
                own_clip(&mut inside, area_insets, content_insets, command);
            }
            PaintCmd::Border { rect, widths: border_widths, colors, radii: r, radii_y: ry, opacity, .. }
                if has_radius(&r, &ry) =>
            {
                if !has_ring || !same_insets(insets(border, rect), [0.0; 4]) {
                    return None;
                }
                // The ring area's mask is the ring itself when its inner
                // edge is the content edge.
                let ring_inner = border_widths.map(|w| w.max(0.0));
                let own = !same_insets(ring_inner, content_insets);
                border_ring_inner(&mut ring, shape, rect, border_widths, colors, opacity, own);
            }
            command @ (PaintCmd::PushClip { .. } | PaintCmd::PopClip) => {
                if let PaintCmd::PushClip { radius, radius_y, .. } = &command
                    && has_radius(radius, radius_y) {
                    return None;
                }
                ring.push(command.clone());
                inside.push(command);
            }
            _ => return None,
        }
    }
    let mask = clip;
    let mut out = before;
    let group = if has_ring && !ring.is_empty() {
        out.push(PaintCmd::PushFilter { filters: Vec::new() });
        out.push(mask(&[(&outer, 0.0, 0.0), (&content, 0.0, 0.0)], true)?);
        out.push(PaintCmd::PushFilter { filters: Vec::new() });
        out.extend(ring);
        out.push(PaintCmd::PopFilter);
        out.push(PaintCmd::PopClip);
        out.push(PaintCmd::PushBlendMode { mode: super::display_list::BLEND_MODE_PLUS });
        ContentGroup::RingAndContent
    } else {
        ContentGroup::Content
    };
    out.push(mask(&[(&content, 0.0, 0.0)], false)?);
    out.push(PaintCmd::PushFilter { filters: Vec::new() });
    out.extend(inside);
    let Some(clip_rect) = clip_rect else {
        close_content_group_into(&mut out, group);
        debug_assert_eq!(layer_depth(&out), layer_depth(commands), "a closed content group is balanced");
        return Some((out, ContentGroup::None));
    };
    out.push(PaintCmd::PushClip { rect: clip_rect, radius: [0.0; 4], radius_y: [0.0; 4] });
    out.extend(commands[decorations + 1..].iter().cloned());
    // The rewrite leaves open exactly the layers `close_content_group`
    // pops after the overflow clip's own `PopClip`, no more and no fewer.
    debug_assert_eq!(layer_depth(&out), layer_depth(commands) + open_layers(group),
        "a content group leaves open only what close_content_group closes");
    Some((out, group))
}

/// The layers a [`ContentGroup`] leaves open for `close_content_group`.
fn open_layers(group: ContentGroup) -> isize {
    match group {
        ContentGroup::None => 0,
        ContentGroup::Content => 2,
        ContentGroup::RingAndContent => 4,
    }
}

/// Net clip, filter, blend and opacity pushes over `commands`.
fn layer_depth(commands: &[PaintCmd]) -> isize {
    commands.iter().map(|command| match command {
        PaintCmd::PushClip { .. } | PaintCmd::PushClipPath { .. } | PaintCmd::PushClipSvgPath { .. }
        | PaintCmd::PushFilter { .. } | PaintCmd::PushBlendMode { .. } | PaintCmd::PushOpacity { .. } => 1,
        PaintCmd::PopClip | PaintCmd::PopFilter | PaintCmd::PopBlendMode | PaintCmd::PopOpacity => -1,
        _ => 0,
    }).sum()
}

fn path_clip(paths: &[&tiny_skia::Path], around: Option<Rect>, even_odd: bool) -> Option<PaintCmd> {
    let mut builder = tiny_skia::PathBuilder::new();
    if let Some(rect) = around.and_then(|r| tiny_skia::Rect::from_xywh(r.x, r.y, r.w, r.h)) {
        builder.push_rect(rect);
    }
    for path in paths {
        builder.push_path(path);
    }
    Some(PaintCmd::PushClipSvgPath {
        path: Arc::new(builder.finish()?),
        fill_rule: if even_odd { tiny_skia::FillRule::EvenOdd } else { tiny_skia::FillRule::Winding },
        origin: (0.0, 0.0),
    })
}

fn stroked(path: &tiny_skia::Path, width: f32) -> Option<tiny_skia::Path> {
    (width > 0.0).then(|| path.stroke(&tiny_skia::Stroke { width,
        miter_limit: crate::css::border_shape::STROKE_MITER_LIMIT,
        line_join: tiny_skia::LineJoin::Miter, ..Default::default() }, 1.0)).flatten()
}

fn path_rect(path: &tiny_skia::Path) -> Rect {
    let b = path.bounds();
    Rect::new(b.x(), b.y(), b.width(), b.height())
}

/// Fill `color` over the area of `path` (and its stroke of `width`), each
/// through its own clip, so the union paints once per pixel at most twice.
fn fill_shape(out: &mut Vec<PaintCmd>, shape: &tiny_skia::Path, color: Color) {
    if let Some(push) = path_clip(&[shape], None, false) {
        out.push(push);
        out.push(fill(grow(path_rect(shape), 1.0), color));
        out.push(PaintCmd::PopClip);
    }
}

/// Clip away the area of `shape`.
fn clip_out_shape(out: &mut Vec<PaintCmd>, shape: Option<&tiny_skia::Path>, area: Rect) -> usize {
    match shape.and_then(|shape| path_clip(&[shape], Some(area), true)) {
        Some(push) => {
            out.push(push);
            1
        }
        None => 0,
    }
}

/// css-borders-4 §7.6 relevant side of a `border-shape`: block-start,
/// inline-start, block-end, inline-end; the first whose style is not
/// `none`. Its width strokes a single shape and its colour fills the border.
fn relevant_side(node: &WebCore) -> (f32, Color) {
    let layout = &node.layout;
    use crate::types::logical::{block_start_side, inline_start_side, opposite, PhysicalSide};
    let b = &node.style.border;
    let side = |side: PhysicalSide| match side {
        PhysicalSide::Top => (b.border_top_style, layout.resolved_border_top, b.border_top_color),
        PhysicalSide::Left => (b.border_left_style, layout.resolved_border_left, b.border_left_color),
        PhysicalSide::Bottom => (b.border_bottom_style, layout.resolved_border_bottom, b.border_bottom_color),
        PhysicalSide::Right => (b.border_right_style, layout.resolved_border_right, b.border_right_color),
    };
    let (wm, dir) = (node.style.text.writing_mode, node.style.text.direction);
    let (block_start, inline_start) = (block_start_side(wm), inline_start_side(wm, dir));
    let sides = [side(block_start), side(inline_start), side(opposite(block_start)), side(opposite(inline_start))];
    let visible = |style: crate::types::BorderStyle| !matches!(style,
        crate::types::BorderStyle::None | crate::types::BorderStyle::Hidden);
    let (width, color) = sides.iter().find(|(style, ..)| visible(*style))
        .map_or((0.0, b.border_top_color), |(_, width, color)| (*width, *color));
    (width, color)
}

/// The overflow clip of a box with shaped corners or a `border-shape`, for
/// a clip pushed again away from the box's own paint (positioned descendants
/// painted later through their ancestors' clips). `rect` is the clip rect in
/// list coordinates and `scroll` the offset from layout coordinates.
#[inline(never)]
pub(crate) fn shaped_overflow_clip(node: &WebCore, rect: Rect, (sx, sy): (f32, f32)) -> Option<PaintCmd> {
    let layout = &node.layout;
    let root_font_px = crate::types::ComputedStyle::INITIAL_FONT_SIZE_PX;
    if let Some(shape) = node.style.border_shape() {
        let moved = |r: Rect| Rect::new(r.x - sx, r.y - sy, r.w, r.h);
        let boxes = crate::css::border_shape::ShapeBoxes { margin: moved(layout.margin_rect),
            border: moved(layout.border_rect), padding: moved(layout.padding_rect), content: moved(layout.content_rect) };
        let font_px = node.style.font_size_px(root_font_px, root_font_px);
        let edge = if shape.is_single() {
            shape.outer_path(&boxes, font_px, root_font_px, -0.5 * relevant_side(node).0)
        } else {
            shape.paths(&boxes, font_px, root_font_px).into_iter().nth(1)
        };
        return edge.and_then(|edge| path_clip(&[&edge], None, false));
    }
    let target = Rect::new(rect.x + sx, rect.y + sy, rect.w, rect.h);
    let contour = crate::types::corner_geometry::style_contour(&node.style, layout, target, root_font_px)?;
    clip(&[(&contour, -sx, -sy)], false)
}

/// css-borders-4 §7.5 interactions of `border-shape`: backgrounds fill the
/// (outer) shape, the border strokes the single shape with the relevant
/// side's width or fills between two shapes, shadows and outlines follow the
/// outer edge, and the overflow clip is the (inner) shape. `border-radius`
/// and `corner-shape` do not apply.
fn reshape_border_shape(node: &WebCore, shape: &crate::css::border_shape::BorderShape, list: &mut DisplayList,
    start: usize, border: Rect, overflow_clip: Option<usize>) {
    let layout = &node.layout;
    let (dx, dy) = (border.x - layout.border_rect.x, border.y - layout.border_rect.y);
    let moved = |r: Rect| Rect::new(r.x + dx, r.y + dy, r.w, r.h);
    let boxes = crate::css::border_shape::ShapeBoxes { margin: moved(layout.margin_rect), border,
        padding: moved(layout.padding_rect), content: moved(layout.content_rect) };
    let root_font_px = crate::types::ComputedStyle::INITIAL_FONT_SIZE_PX;
    let font_px = node.style.font_size_px(root_font_px, root_font_px);
    let paths = shape.paths(&boxes, font_px, root_font_px);
    let single = shape.is_single();
    if paths.len() < if single { 1 } else { 2 } {
        // A shape that collapses to nothing has no area to paint or show
        // through: the box's backgrounds, border and shadows go, and its
        // overflow clip shows nothing.
        let overflow_clip = overflow_clip.and_then(|index| index.checked_sub(start));
        let tail = list.commands.split_off(start);
        let mut seen_border = false;
        for (index, command) in tail.into_iter().enumerate() {
            match command {
                PaintCmd::PushClip { .. } if Some(index) == overflow_clip => list.commands.push(PaintCmd::PushClip {
                    rect: Rect::new(0.0, 0.0, 0.0, 0.0), radius: [0.0; 4], radius_y: [0.0; 4] }),
                PaintCmd::FillRect { .. } | PaintCmd::BackgroundColor { .. } | PaintCmd::Gradient { .. }
                | PaintCmd::BackgroundImage { .. } if !seen_border => {}
                PaintCmd::Border { .. } => seen_border = true,
                PaintCmd::BoxShadow { .. } => {}
                command => list.commands.push(command),
            }
        }
        return;
    }
    let (Some(outer), inner) = (paths.first(), paths.get(1)) else { return };
    let (width, color) = relevant_side(node);
    let stroke_width = if single { width } else { 0.0 };
    let grown = |by: f32| shape.outer_path(&boxes, font_px, root_font_px, by);
    let overflow_clip = overflow_clip.and_then(|index| index.checked_sub(start));
    let tail = list.commands.split_off(start);
    // The outline is rewritten on its own, after the box's decorations:
    // that pass paints no border ring.
    let outline_only = tail.iter().all(|command| matches!(command, PaintCmd::Outline { .. }));
    let mut out = Vec::with_capacity(tail.len() + 8);
    let mut border_at = None;
    let mut after_backgrounds = 0;
    let far = grow(path_rect(outer), 1.0e4);
    // css-backgrounds-4 `background-clip: border-area` is the area the
    // border paints, which under a `border-shape` is the stroke (one shape)
    // or the area between the shapes (two).
    use crate::types::BackgroundClip;
    let border_area = |clip: BackgroundClip| matches!(clip, BackgroundClip::BorderArea | BackgroundClip::BorderAreaText);
    let clips_border_area = border_area(node.style.background.background_clip)
        || node.style.rare.as_ref().is_some_and(|rare| rare.additional_background_layers.iter()
            .any(|layer| border_area(layer.clip)));
    let border_area_clip = || if single {
        stroked(outer, stroke_width).and_then(|ring| path_clip(&[&ring], None, false))
    } else {
        inner.and_then(|inner| path_clip(&[outer, inner], None, true))
    };
    // Two shapes: the area between them is the border, and the background
    // fills the inner shape (WPT `border-shape-outline-double-path`: a
    // translucent border shows the page, not the background, beneath it).
    // It reaches a pixel under the ring so the two antialiased edges leave
    // no seam of the page between them.
    let background_edge = if single { None } else { background_edge(shape, &boxes, font_px, root_font_px) };
    let mut mask_pops = 0usize;
    // Inside a rewritten border-area clip: its layers paint the whole ring,
    // which a shape may carry past the border box.
    let mut in_border_area = false;
    let ring_bounds = grow(stroked(outer, stroke_width).as_ref().map_or_else(|| path_rect(outer), path_rect), 1.0);
    for (index, command) in tail.into_iter().enumerate() {
        if clips_border_area && border_at.is_none() {
            match command {
                PaintCmd::PushClipSvgPath { fill_rule: tiny_skia::FillRule::EvenOdd, .. } => {
                    out.push(border_area_clip().unwrap_or(PaintCmd::PushClip {
                        rect: Rect::new(0.0, 0.0, 0.0, 0.0), radius: [0.0; 4], radius_y: [0.0; 4] }));
                    in_border_area = true;
                    continue;
                }
                PaintCmd::PopClip if in_border_area => {
                    in_border_area = false;
                    out.push(PaintCmd::PopClip);
                    continue;
                }
                PaintCmd::PushMask { .. } => {
                    // The border's coverage mask (styled sides): its pop
                    // becomes the clip's.
                    out.push(border_area_clip().unwrap_or(PaintCmd::PushClip {
                        rect: Rect::new(0.0, 0.0, 0.0, 0.0), radius: [0.0; 4], radius_y: [0.0; 4] }));
                    mask_pops += 1;
                    in_border_area = true;
                    continue;
                }
                PaintCmd::PopMask if mask_pops > 0 => {
                    mask_pops -= 1;
                    in_border_area = false;
                    out.push(PaintCmd::PopClip);
                    continue;
                }
                _ => {}
            }
        }
        let background = border_at.is_none() && matches!(command, PaintCmd::FillRect { .. }
            | PaintCmd::BackgroundColor { .. } | PaintCmd::Gradient { .. } | PaintCmd::BackgroundImage { .. });
        match command {
            _ if Some(index) == overflow_clip && matches!(command, PaintCmd::PushClip { .. }) => {
                let edge = if single { grown(-0.5 * stroke_width) } else { inner.cloned() };
                match edge.as_ref().and_then(|edge| path_clip(&[edge], None, false)) {
                    Some(push) => out.push(push),
                    None => out.push(PaintCmd::PushClip { rect: Rect::new(0.0, 0.0, 0.0, 0.0),
                        radius: [0.0; 4], radius_y: [0.0; 4] }),
                }
            }
            mut command if background => {
                match &mut command {
                    PaintCmd::FillRect { radius, radius_y, .. } | PaintCmd::BackgroundColor { radius, radius_y, .. } => {
                        *radius = [0.0; 4];
                        *radius_y = [0.0; 4];
                    }
                    PaintCmd::Gradient { radii, radii_y, .. } | PaintCmd::BackgroundImage { radii, radii_y, .. } => {
                        *radii = [0.0; 4];
                        *radii_y = [0.0; 4];
                    }
                    _ => {}
                }
                if in_border_area {
                    match &mut command {
                        PaintCmd::FillRect { rect, .. } | PaintCmd::BackgroundColor { rect, .. } => *rect = ring_bounds,
                        PaintCmd::Gradient { clip, .. } | PaintCmd::BackgroundImage { clip, .. } => *clip = ring_bounds,
                        _ => {}
                    }
                    out.push(command);
                } else if let Some(push) = path_clip(&[background_edge.as_ref().unwrap_or(outer)], None, false) {
                    out.push(push);
                    out.push(command);
                    out.push(PaintCmd::PopClip);
                }
                after_backgrounds = out.len();
            }
            PaintCmd::Border { opacity, .. } => {
                border_at = Some(out.len());
                border_ring_shape(&mut out, outer, inner, single, stroke_width,
                    Color { a: (color.a as f32 * opacity.clamp(0.0, 1.0)).round() as u8, ..color });
            }
            PaintCmd::BoxShadow { color: shadow, offset_x, offset_y, blur, spread, inset: false, .. } => {
                // A rounded-rectangle shape casts the rounded box's shadow.
                if let Some((rect, radii, radii_y)) = shape.part_rounded_rect(0, &boxes, font_px, root_font_px,
                    0.5 * stroke_width)
                {
                    out.push(PaintCmd::BoxShadow { rect, color: shadow, offset_x, offset_y, blur, spread,
                        inset: false, radii, radii_y });
                    continue;
                }
                let pushed = clip_out_shape(&mut out, grown(0.5 * stroke_width).as_ref(), far);
                if blur > 0.0 {
                    out.push(PaintCmd::PushFilter { filters: vec![(0, blur, 0.0, 0.0, Color::TRANSPARENT)] });
                }
                if let Some(cast) = grown(0.5 * stroke_width + spread)
                    .and_then(|cast| cast.transform(tiny_skia::Transform::from_translate(offset_x, offset_y)))
                {
                    fill_shape(&mut out, &cast, shadow);
                }
                if blur > 0.0 {
                    out.push(PaintCmd::PopFilter);
                }
                out.extend((0..pushed).map(|_| PaintCmd::PopClip));
            }
            PaintCmd::BoxShadow { color: shadow, offset_x, offset_y, blur, spread, inset: true, .. } => {
                // Inside the inner edge (inside the stroke of a single
                // shape, or the inner shape), around that edge shrunk by the
                // spread and moved by the offset.
                let inner_edge = |by: f32| if single { grown(-0.5 * stroke_width - by) }
                    else { shape.part_path(1, &boxes, font_px, root_font_px, -by) };
                let (Some(inside), hole) = (inner_edge(0.0), inner_edge(spread)
                    .and_then(|hole| hole.transform(tiny_skia::Transform::from_translate(offset_x, offset_y))))
                else { continue };
                let area = grow(path_rect(&inside), blur * 3.0 + spread.abs() + offset_x.abs().max(offset_y.abs()) + 2.0);
                let Some(push) = path_clip(&[&inside], None, false) else { continue };
                out.push(push);
                if blur > 0.0 {
                    out.push(PaintCmd::PushFilter { filters: vec![(0, blur, 0.0, 0.0, Color::TRANSPARENT)] });
                }
                let around = match &hole {
                    Some(hole) => path_clip(&[hole], Some(area), true),
                    None => clip(&[(&rect_polygon(area), 0.0, 0.0)], false),
                };
                if let Some(around) = around {
                    out.push(around);
                    out.push(fill(area, shadow));
                    out.push(PaintCmd::PopClip);
                }
                if blur > 0.0 {
                    out.push(PaintCmd::PopFilter);
                }
                out.push(PaintCmd::PopClip);
            }
            PaintCmd::Outline { rect, width: outline_width, color: outline_color, style, offset, .. } => {
                // The command's rect is the border box grown by the outline's
                // offset plus width (an `auto` ring included); the ring
                // follows the shape's outer edge grown the same way. A
                // `double` outline keeps its outer and inner thirds.
                let reach = border.x - rect.x;
                // A rounded-rectangle shape (circle, ellipse, `inset()`) rings
                // with the rounded box's own outline, true arcs rather than
                // the contour polygon, so it matches a `border-radius` box's
                // outline pixel for pixel (WPT `border-shape-outline-auto-
                // with-border`), as its shadow does.
                if let Some((rect, radii, radii_y)) = shape.part_rounded_rect(0, &boxes, font_px, root_font_px,
                    0.5 * stroke_width + reach)
                {
                    out.push(PaintCmd::Outline { rect, width: outline_width, color: outline_color, style, offset,
                        radii, radii_y });
                    continue;
                }
                let rings: &[(f32, f32)] = if style == 4 && outline_width >= 3.0 {
                    &[(0.0, 1.0 / 3.0), (2.0 / 3.0, 1.0)]
                } else {
                    &[(0.0, 1.0)]
                };
                for &(from, to) in rings {
                    let inner_reach = reach - outline_width * (1.0 - from);
                    let outer_reach = reach - outline_width * (1.0 - to);
                    let mut pushed = clip_out_shape(&mut out, grown(0.5 * stroke_width + inner_reach).as_ref(), far);
                    if let Some(push) = grown(0.5 * stroke_width + outer_reach)
                        .and_then(|edge| path_clip(&[&edge], None, false)) {
                        out.push(push);
                        pushed += 1;
                        out.push(fill(far, outline_color));
                    }
                    out.extend((0..pushed).map(|_| PaintCmd::PopClip));
                }
            }
            command => out.push(command),
        }
    }
    // Two shapes paint the area between them even without a border style.
    if border_at.is_none() && !single && !outline_only {
        let mut ring = Vec::new();
        border_ring_shape(&mut ring, outer, inner, false, 0.0, color);
        out.splice(after_backgrounds..after_backgrounds, ring);
    }
    list.commands.extend(out);
}

/// The area a `border-shape` box's background fills: the shape (one), or
/// the inner shape reaching a pixel under the ring (two).
fn background_edge(shape: &crate::css::border_shape::BorderShape, boxes: &crate::css::border_shape::ShapeBoxes,
    font_px: f32, root_font_px: f32) -> Option<tiny_skia::Path> {
    if shape.is_single() {
        return shape.paths(boxes, font_px, root_font_px).into_iter().next();
    }
    shape.part_path(1, boxes, font_px, root_font_px, 1.0)
        .or_else(|| shape.paths(boxes, font_px, root_font_px).into_iter().nth(1))
}

/// The clip of a table part's background (css-tables-3 §drawing-
/// backgrounds) when one of its cells has a `border-shape`: each such cell
/// shows the part's background in its own background area (css-borders-4
/// §7.5), the others in their snapped border boxes. `origin` is the part's
/// border box in list coordinates. `None` when no cell is shaped.
#[inline(never)]
pub(crate) fn table_part_shaped_clip(cells: &[crate::types::layout_box::TableBackgroundCell], origin: Rect,
    snap: impl Fn(Rect) -> Rect) -> Option<PaintCmd> {
    if cells.iter().all(|cell| cell.shape.is_none()) {
        return None;
    }
    let moved = |r: Rect| Rect::new(origin.x + r.x, origin.y + r.y, r.w, r.h);
    let root_font_px = crate::types::ComputedStyle::INITIAL_FONT_SIZE_PX;
    let mut builder = tiny_skia::PathBuilder::new();
    for cell in cells {
        match &cell.shape {
            Some(shaped) => {
                let boxes = crate::css::border_shape::ShapeBoxes { margin: moved(shaped.margin),
                    border: moved(cell.rect), padding: moved(shaped.padding), content: moved(shaped.content) };
                // A rounded-rectangle shape clips as the rounded box does
                // (the arcs a `clip-path: circle()` box clips with).
                let rounded = shaped.shape.is_single().then(|| shaped.shape.part_rounded_rect(0, &boxes,
                    shaped.font_px, root_font_px, 0.0)).flatten()
                    .and_then(|(r, rx, ry)| super::display_list_replay::rounded_rect_path_corners_xy(
                        r.x, r.y, r.w, r.h, rx, ry));
                if let Some(path) = rounded.or_else(|| background_edge(&shaped.shape, &boxes, shaped.font_px,
                    root_font_px)) {
                    builder.push_path(&path);
                }
            }
            None => {
                let r = snap(moved(cell.rect));
                if let Some(rect) = tiny_skia::Rect::from_xywh(r.x, r.y, r.w, r.h) {
                    builder.push_rect(rect);
                }
            }
        }
    }
    // Nothing left to show through: an empty clip.
    let empty = || PaintCmd::PushClip { rect: Rect::new(0.0, 0.0, 0.0, 0.0), radius: [0.0; 4], radius_y: [0.0; 4] };
    Some(builder.finish().and_then(|path| path_clip(&[&path], None, false)).unwrap_or_else(empty))
}

fn border_ring_shape(out: &mut Vec<PaintCmd>, outer: &tiny_skia::Path, inner: Option<&tiny_skia::Path>, single: bool,
    width: f32, color: Color) {
    let clip = if single {
        stroked(outer, width).and_then(|ring| path_clip(&[&ring], None, false))
    } else {
        inner.and_then(|inner| path_clip(&[outer, inner], None, true))
    };
    if let Some(push) = clip {
        // The fill covers the clip's own bounds: a sharp mitre reaches
        // several widths past the shape (WPT `border-shape-polygon-miter-
        // limit`), beyond the shape's box grown by the width.
        let area = match &push {
            PaintCmd::PushClipSvgPath { path, .. } => path_rect(path),
            _ => path_rect(outer),
        };
        out.push(push);
        out.push(fill(grow(area, 1.0), color));
        out.push(PaintCmd::PopClip);
    }
}
