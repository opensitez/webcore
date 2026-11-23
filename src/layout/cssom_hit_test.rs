//! Request-local paint-order hit collection for CSSOM View.

use super::{
    HitTestContext, accepts_pointer_events, capture_suppresses_hit, child_hit_point,
    children_clipped_at, creates_hit_stacking_context, in_split_block_fragment,
    hidden_behind_parent_plane, inert_box, is_hit_stacking_order_candidate, is_non_atomic_inline_box,
    participant_depth, point_inside_clip_path, scoped_overlay_hit, to_local_with_context,
};
use crate::renderer::display_list_builder::{PaintChildren, out_of_flow_bypassed_ancestors, stacking_order_level};
use crate::types::{Display, Direction, Float, Position, WebCore};

/// One query's topmost-first candidate list, before DOM tree-scope retargeting.
pub(crate) fn ordered_boxes_at<'tree>(
    root: &'tree WebCore,
    document_point: (f32, f32),
    viewport_point: (f32, f32),
    context: &HitTestContext<'tree>,
) -> Vec<OrderedBox> {
    let mut query = Collector {
        document_point,
        viewport_point,
        context,
        next: 0,
        path: Vec::new(),
        candidates: Vec::new(),
    };
    query.walk(root, root.node_id, &[], 0, None, true);
    query.candidates.sort_by(|a, b| b.0.cmp(&a.0));
    query.candidates.into_iter().map(|(_, hit)| hit).collect()
}

/// Keep generated and originating boxes distinct through paint ordering.
#[derive(Clone, Copy)]
pub(crate) struct OrderedBox {
    pub source: Option<u32>,
    pub owner: u32,
    pub emit_owner: bool,
    pub svg_container: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Phase {
    BehindPlane,
    Background,
    Negative,
    Block,
    Float,
    Inline,
    Positioned,
    Positive,
    ScopedOverlay,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Slot {
    phase: Phase,
    level: i32,
    depth: u32,
    order: usize,
}

fn sortable_depth(depth: f32) -> u32 {
    // Finite projected depths sort from the farthest to the nearest plane.
    let bits = depth.to_bits();
    if depth < 0.0 { !bits } else { bits | (1 << 31) }
}

struct Collector<'tree, 'context> {
    document_point: (f32, f32),
    viewport_point: (f32, f32),
    context: &'context HitTestContext<'tree>,
    next: usize,
    path: Vec<&'tree WebCore>,
    candidates: Vec<(Vec<Slot>, OrderedBox)>,
}

impl<'tree> Collector<'tree, '_> {
    fn walk(
        &mut self, node: &'tree WebCore, ancestor_owner: u32, order: &[Slot],
        scope: usize, parent_child_point: Option<(f32, f32)>, root: bool,
    ) {
        let Some(_depth) = crate::layout::stack_guard::enter(crate::layout::stack_guard::Pass::HitTest) else { return };
        let display = node.used_display();
        if display == Display::None || node.layout.clamp_hidden
            || node.layout.ruby_autohidden || inert_box(node)
            || (!root && node.rendered_in_top_layer())
            || node.style.rare().position_visibility_hidden
        {
            return;
        }

        let own = !node.tag.starts_with("::") && !node.tag.starts_with('#') && node.node_id != 0;
        let owner = if own { node.node_id } else { ancestor_owner };
        let context = Some(self.context);
        let captured = capture_suppresses_hit(node, context);
        if !root && display == Display::Contents {
            if !captured {
                for child in node.rendered_children() {
                    self.walk(child, owner, order, scope, parent_child_point, false);
                }
            }
            return;
        }
        let scoped = self.context.has_scoped_overlay(node);
        let stacking = !root && (scoped || is_hit_stacking_order_candidate(node, context));
        let isolation = stacking && (scoped || creates_hit_stacking_context(node, context));
        let float = node.style.box_.float != Float::None;
        let inline = node.style.is_inline_level();
        let atomic = inline && !is_non_atomic_inline_box(node);
        let order = if stacking { &order[..scope] } else { order };
        let level = if stacking { stacking_order_level(node) } else { 0 };
        let parent = self.path.last().copied();
        self.path.push(node);
        let point = if root || matches!(node.style.box_.position, Position::Absolute | Position::Fixed) {
            self.positioned_point()
        } else {
            parent_child_point.zip(parent).and_then(|(point, parent)| {
                let point = child_hit_point(node, parent, point, self.viewport_point, context);
                self.in_clip(node, point).then_some(point)
            })
        };
        let plane = parent.zip(point).filter(|(parent, _)| {
            stacking && level == 0 && crate::renderer::transform_3d::used_preserve_3d(parent)
        });
        let depth = plane.and_then(|(parent, point)| participant_depth(parent, node, point));
        let behind = plane.zip(parent_child_point).is_some_and(|((parent, local), (px, py))| {
            let parent_local = (px - parent.layout.scroll_left, py - parent.layout.scroll_top);
            hidden_behind_parent_plane(parent, parent_local, node, local)
        });
        let phase = match (root, stacking, level, float, inline, behind) {
            (_, _, _, _, _, true) => Phase::BehindPlane,
            (true, _, _, _, _, _) => Phase::Background,
            (_, true, level, _, _, _) if level < 0 => Phase::Negative,
            (_, true, level, _, _, _) if level > 0 => Phase::Positive,
            (_, true, _, _, _, _) => Phase::Positioned,
            (_, _, _, true, _, _) => Phase::Float,
            (_, _, _, _, true, _) => Phase::Inline,
            _ => Phase::Block,
        };
        let index = self.next;
        self.next += 1;
        let slot = Slot { phase, level, depth: sortable_depth(depth.unwrap_or(0.0)), order: index };
        let slot_path = || order.iter().copied().chain([slot]).collect::<Vec<_>>();
        let section = (root || stacking || float || atomic).then(slot_path);

        if owner != 0 && (own || node.tag.starts_with("::")) {
            let contains = point.is_some_and(|pt| self.contains(node, pt));
            let svg_container = !captured && contains && node.tag == "svg";
            let emit_owner = !captured && contains && node.style.text.visibility
                && accepts_pointer_events(node) && display != Display::Contents;
            if emit_owner || svg_container {
                let source = (node.node_id != 0).then_some(node.node_id);
                let mut hit_path = section.clone().unwrap_or_else(slot_path);
                if root || isolation {
                    hit_path.push(Slot { phase: Phase::Background, level: 0, depth: 0, order: index });
                }
                self.candidates.push((hit_path, OrderedBox { source, owner, emit_owner, svg_container }));
            }
            if scoped && scoped_overlay_hit(node, self.viewport_point, 0, context) {
                let mut overlay_path = section.clone().unwrap_or_else(slot_path);
                overlay_path.push(Slot { phase: Phase::ScopedOverlay, level: 0, depth: 0, order: index });
                let overlay = OrderedBox { source: None, owner, emit_owner: true, svg_container: false };
                self.candidates.push((overlay_path, overlay));
            }
        }

        if !captured && !node.skips_contents() && !node.has_css_replacement_image() {
            let child_order = section.as_deref().unwrap_or(order);
            let child_scope = if root || isolation { child_order.len() } else { scope };
            let child_point = point.filter(|&(x, y)| !children_clipped_at(node, x, y, context))
                .map(|(x, y)| (x + node.layout.scroll_left, y + node.layout.scroll_top));
            let visit = |child| {
                self.walk(child, owner, child_order, child_scope, child_point, false);
            };
            match PaintChildren::of(node) {
                PaintChildren::Document(children) => children.iter().for_each(visit),
                PaintChildren::Ordered(children) => children.into_iter().for_each(visit),
            }
        }
        self.path.pop();
    }

    fn positioned_point(&self) -> Option<(f32, f32)> {
        let (&root, rest) = self.path.split_first()?;
        let context = Some(self.context);
        let bypassed = out_of_flow_bypassed_ancestors(&self.path);
        let root_point = if root.is_viewport_fixed() { self.viewport_point } else { self.document_point };
        let mut point = to_local_with_context(root, root_point, context);
        let mut previous = root;
        for (index, &node) in rest.iter().enumerate() {
            if !self.in_clip(previous, point) {
                return None;
            }
            if !bypassed[index] {
                if children_clipped_at(previous, point.0, point.1, context) {
                    return None;
                }
                point.0 += previous.layout.scroll_left;
                point.1 += previous.layout.scroll_top;
            }
            point = child_hit_point(node, previous, point, self.viewport_point, context);
            previous = node;
        }
        self.in_clip(previous, point).then_some(point)
    }

    fn in_clip(&self, node: &WebCore, (x, y): (f32, f32)) -> bool {
        x.is_finite() && y.is_finite() && point_inside_clip_path(node, x, y, Some(self.context))
    }

    fn contains(&self, node: &WebCore, (x, y): (f32, f32)) -> bool {
        if is_non_atomic_inline_box(node) && !node.layout.box_fragments.is_empty() {
            let rtl = node.style.text.direction == Direction::RTL;
            return node.layout.box_fragments.iter().enumerate().any(|(i, fragment)| {
                node.layout.inline_fragment_border_rect(*fragment, i, rtl).contains(x, y)
            });
        }
        node.layout.border_rect.contains(x, y) || in_split_block_fragment(node, x, y)
    }
}
