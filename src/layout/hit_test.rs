//! Hit testing: map screen coordinates ↔ text offsets.
//! Ported from C++ HitTest.cpp.

use crate::layout::inline_layout::collect_flat_text;
use crate::renderer::display_list_builder::{is_explicit_z_positioned, is_stacking_order_candidate, stacking_order_level};
use crate::types::*;
use unicode_segmentation::UnicodeSegmentation;

const COMPLETED_LAZY_BOUNDS_LIMIT: usize = 4096;
const HIT_GEOMETRY_LIMIT: usize = 4096;

#[derive(Clone, Copy, Default)]
struct HitGeometry {
    authored_transform: Option<[f32; 6]>,
    overflow_bounds: Option<(f32, f32, f32, f32)>,
    overflow_radii: Option<([f32; 4], [f32; 4])>,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct HitPreparationCounts {
    nodes: usize,
    bounds: usize,
    rectangles: usize,
    lines: usize,
    insertions: usize,
    own_interval_checks: usize,
    completed_staged: usize,
}

#[cfg(test)]
impl HitPreparationCounts {
    fn record(counts: &std::cell::Cell<Self>, update: impl FnOnce(&mut Self)) {
        let mut value = counts.get();
        update(&mut value);
        counts.set(value);
    }

    fn operations(self) -> usize {
        self.nodes + self.bounds + self.rectangles + self.lines + self.insertions
            + self.own_interval_checks + self.completed_staged
    }
}

pub(crate) struct HitTestContext<'a> {
    transforms: std::collections::HashMap<u32, [f32; 6]>,
    deferred_subtrees: std::collections::HashSet<*const WebCore>,
    inline_overflow_subtrees: std::collections::HashSet<*const WebCore>,
    pointer_vertical_bounds: std::cell::RefCell<std::collections::HashMap<*const WebCore, Option<(f32, f32)>>>,
    lazy_vertical_bounds: bool,
    document: &'a Document,
    viewport_overflow_body: Option<u32>,
    sticky_offsets: std::cell::RefCell<std::collections::HashMap<u32, (f32, f32)>>,
    hit_memo: std::cell::RefCell<std::collections::HashMap<HitMemoKey, Option<HitResult>>>,
    geometry: std::cell::RefCell<std::collections::HashMap<*const WebCore, HitGeometry>>,
    #[cfg(test)]
    hit_memo_disabled: std::cell::Cell<bool>,
    #[cfg(test)]
    traversal_visits: std::cell::Cell<(usize, usize)>,
    #[cfg(test)]
    preparation_counts: HitPreparationCounts,
    #[cfg(test)]
    preparation_display_resolutions: usize,
    #[cfg(test)]
    lazy_bounds_counts: std::cell::Cell<HitPreparationCounts>,
    #[cfg(test)]
    completed_bounds_reuse_disabled: std::cell::Cell<bool>,
    #[cfg(test)]
    geometry_reuse_disabled: std::cell::Cell<bool>,
    #[cfg(test)]
    geometry_resolutions: std::cell::Cell<[usize; 3]>,
}

impl<'a> HitTestContext<'a> {
    pub(crate) fn for_document(doc: &'a Document) -> Self {
        Self::prepare(doc, false, true)
    }

    #[cfg(test)]
    fn with_vertical_bounds(doc: &'a Document, prepare_bounds: bool) -> Self {
        Self::prepare(doc, prepare_bounds, false)
    }

    fn prepare(doc: &'a Document, prepare_bounds: bool, lazy_vertical_bounds: bool) -> Self {
        // Identity is valid for this immutable sample only, including anonymous
        // boxes that share node id zero. No pointer is dereferenced or retained
        // beyond the sample.
        let mut deferred_subtrees = std::collections::HashSet::new();
        let mut inline_overflow_subtrees = std::collections::HashSet::new();
        let mut pointer_vertical_bounds = std::collections::HashMap::new();
        #[cfg(test)]
        let preparation = std::cell::Cell::new(HitPreparationCounts::default());
        #[cfg(test)]
        let display_resolutions = std::cell::Cell::new(0usize);
        #[cfg(test)]
        let legacy_display = entry_display_tests::legacy_enabled();
        let transforms = crate::renderer::animation_transform_matrices(
            &doc.root, &doc.animation_overrides, doc.viewport_w, doc.viewport_h,
        );
        let deferred = |node: &WebCore| is_stacking_order_candidate(node)
            || (node.transform_applies() && transforms.contains_key(&node.node_id))
            || !matches!(node.style.float, Float::None);
        let bounds_for = |node: &WebCore| {
            #[cfg(test)]
            HitPreparationCounts::record(&preparation, |count| count.nodes += 1);
            if prepare_bounds {
                Self::own_vertical_bounds(node, doc, #[cfg(test)] &preparation)
            } else { None }
        };
        let visible = |node: &WebCore| {
            #[cfg(test)]
            display_resolutions.set(display_resolutions.get() + 1);
            node.used_display() != Display::None
        };
        let visible_at_entry = |node: &WebCore| {
            #[cfg(test)]
            if legacy_display { return true; }
            visible(node)
        };
        // Propagate the subtree flag on exit rather than rescanning children
        // with hash lookups. The iterative stack also handles deeply nested DOM.
        let mut pending = vec![(&doc.root, doc.root.rendered_children().iter(), deferred(&doc.root), false, bounds_for(&doc.root))];
        if !visible_at_entry(&doc.root) { pending.clear(); }
        while let Some((node, children, has_deferred, has_inline_overflow, bounds)) = pending.last_mut() {
            #[cfg(test)]
            if legacy_display && !visible(node) {
                pending.pop();
                continue;
            }
            if let Some(child) = children.next() {
                // Preserve deferred/bounds evaluation even for a hidden entry;
                // hidden descendants and exit propagation remain excluded.
                let entry = (child, child.rendered_children().iter(), deferred(child), false, bounds_for(child));
                if visible_at_entry(child) { pending.push(entry); }
                continue;
            }
            let node = *node;
            let has_deferred = *has_deferred;
            let has_inline_overflow = *has_inline_overflow;
            let bounds = *bounds;
            pending.pop();
            if has_deferred {
                deferred_subtrees.insert(node as *const WebCore);
                if let Some((_, _, parent_deferred, _, _)) = pending.last_mut() {
                    *parent_deferred = true;
                }
            }
            if has_inline_overflow {
                inline_overflow_subtrees.insert(node as *const WebCore);
            }
            if let Some(bounds) = bounds {
                pointer_vertical_bounds.insert(node as *const WebCore, Some(bounds));
                #[cfg(test)]
                HitPreparationCounts::record(&preparation, |count| count.insertions += 1);
            }
            if let Some((parent, _, _, parent_overflow, parent_bounds)) = pending.last_mut() {
                *parent_bounds = match (*parent_bounds, bounds) {
                    (Some(parent), Some(child)) => Some((parent.0.min(child.0), parent.1.max(child.1))),
                    _ => None,
                };
                let bounds = parent.layout.border_rect;
                *parent_overflow |= has_inline_overflow || node.layout.box_fragments.iter().any(|rect| {
                    rect.x < bounds.x || rect.right() > bounds.right()
                        || rect.y < bounds.y || rect.bottom() > bounds.bottom()
                });
            }
        }
        Self {
            deferred_subtrees,
            inline_overflow_subtrees,
            pointer_vertical_bounds: std::cell::RefCell::new(pointer_vertical_bounds),
            lazy_vertical_bounds,
            transforms,
            document: doc,
            viewport_overflow_body: Document::viewport_overflow_body(&doc.root),
            sticky_offsets: std::cell::RefCell::new(std::collections::HashMap::new()),
            hit_memo: std::cell::RefCell::new(std::collections::HashMap::new()),
            geometry: std::cell::RefCell::new(std::collections::HashMap::new()),
            #[cfg(test)]
            hit_memo_disabled: std::cell::Cell::new(false),
            #[cfg(test)]
            traversal_visits: std::cell::Cell::new((0, 0)),
            #[cfg(test)]
            preparation_counts: preparation.get(),
            #[cfg(test)]
            preparation_display_resolutions: display_resolutions.get(),
            #[cfg(test)]
            lazy_bounds_counts: std::cell::Cell::new(HitPreparationCounts::default()),
            #[cfg(test)]
            completed_bounds_reuse_disabled: std::cell::Cell::new(false),
            #[cfg(test)]
            geometry_reuse_disabled: std::cell::Cell::new(false),
            #[cfg(test)]
            geometry_resolutions: std::cell::Cell::new([0; 3]),
        }
    }

    fn geometry_for(&self, node: &WebCore) -> Option<HitGeometry> {
        #[cfg(test)]
        if self.geometry_reuse_disabled.get() { return None; }
        self.geometry.borrow().get(&(node as *const WebCore)).copied()
    }

    fn retain_geometry(&self, node: &WebCore, update: impl FnOnce(&mut HitGeometry)) {
        #[cfg(test)]
        if self.geometry_reuse_disabled.get() { return; }
        let mut geometry = self.geometry.borrow_mut();
        let key = node as *const WebCore;
        if geometry.len() < HIT_GEOMETRY_LIMIT || geometry.contains_key(&key) {
            update(geometry.entry(key).or_default());
        }
    }

    fn authored_transform(&self, node: &WebCore) -> [f32; 6] {
        if let Some(matrix) = self.geometry_for(node).and_then(|geometry| geometry.authored_transform) {
            return matrix;
        }
        #[cfg(test)]
        self.geometry_resolutions.set({ let mut counts = self.geometry_resolutions.get(); counts[0] += 1; counts });
        let matrix = authored_transform_matrix(node);
        self.retain_geometry(node, |geometry| geometry.authored_transform = Some(matrix));
        matrix
    }

    fn overflow_bounds(&self, node: &WebCore, resolve: impl FnOnce() -> (f32, f32, f32, f32))
        -> (f32, f32, f32, f32) {
        if let Some(bounds) = self.geometry_for(node).and_then(|geometry| geometry.overflow_bounds) {
            return bounds;
        }
        #[cfg(test)]
        self.geometry_resolutions.set({ let mut counts = self.geometry_resolutions.get(); counts[1] += 1; counts });
        let bounds = resolve();
        self.retain_geometry(node, |geometry| geometry.overflow_bounds = Some(bounds));
        bounds
    }

    fn overflow_radii(&self, node: &WebCore, resolve: impl FnOnce() -> ([f32; 4], [f32; 4]))
        -> ([f32; 4], [f32; 4]) {
        if let Some(radii) = self.geometry_for(node).and_then(|geometry| geometry.overflow_radii) {
            return radii;
        }
        #[cfg(test)]
        self.geometry_resolutions.set({ let mut counts = self.geometry_resolutions.get(); counts[2] += 1; counts });
        let radii = resolve();
        self.retain_geometry(node, |geometry| geometry.overflow_radii = Some(radii));
        radii
    }

    fn own_vertical_bounds(node: &WebCore, doc: &Document,
        #[cfg(test)] counts: &std::cell::Cell<HitPreparationCounts>,
    ) -> Option<(f32, f32)> {
        #[cfg(test)]
        HitPreparationCounts::record(counts, |count| count.bounds += 1);
        if matches!(node.style.position, Position::Fixed | Position::Sticky)
            || (node.transform_applies() && node.style.has_transform())
            || doc.animation_overrides.contains_key(&node.node_id)
            || node.layout.scroll_top != 0.0
        {
            return None;
        }
        let mut bounds = (f32::INFINITY, f32::NEG_INFINITY);
        let rtl = node.style.direction == Direction::RTL;
        let rectangles = [node.layout.border_rect, node.layout.margin_rect, node.layout.content_rect];
        for rect in rectangles.into_iter().chain(node.layout.box_fragments.iter().enumerate()
            .map(|(i, rect)| node.layout.inline_fragment_border_rect(*rect, i, rtl)))
        {
            #[cfg(test)]
            HitPreparationCounts::record(counts, |count| count.rectangles += 1);
            if !rect.y.is_finite() || !rect.h.is_finite() || rect.h < 0.0 { return None; }
            bounds.0 = bounds.0.min(rect.y);
            bounds.1 = bounds.1.max(rect.bottom());
        }
        for line in &node.layout.line_cache {
            #[cfg(test)]
            HitPreparationCounts::record(counts, |count| count.lines += 1);
            let rect = node.layout.physical_line_rect(line);
            if !rect.y.is_finite() || !rect.h.is_finite() || rect.h < 0.0 { return None; }
            bounds.0 = bounds.0.min(rect.y);
            bounds.1 = bounds.1.max(rect.bottom());
        }
        (bounds.0.is_finite() && bounds.1.is_finite()).then_some(bounds)
    }

    fn has_deferred_subtree(&self, node: &WebCore) -> bool {
        self.deferred_subtrees.contains(&(node as *const WebCore))
    }

    fn has_inline_overflow_subtree(&self, node: &WebCore) -> bool {
        self.inline_overflow_subtrees.contains(&(node as *const WebCore))
    }

    fn pointer_outside_vertical_bounds(&self, node: &WebCore, y: f32) -> bool {
        let key = node as *const WebCore;
        if let Some(bounds) = self.pointer_vertical_bounds.borrow().get(&key) {
            return bounds.is_some_and(|(top, bottom)| y < top || y >= bottom);
        }
        if !self.lazy_vertical_bounds { return false; }
        #[cfg(test)]
        HitPreparationCounts::record(&self.lazy_bounds_counts, |count| count.own_interval_checks += 1);
        // An own border interval is contained by any valid subtree aggregate.
        // Inside it, descendants cannot make this optional rejection succeed.
        let rect = node.layout.border_rect;
        if rect.y.is_finite() && rect.h.is_finite() && rect.h >= 0.0
            && rect.bottom().is_finite() && y >= rect.y && y < rect.bottom() {
            return false;
        }
        self.subtree_vertical_bounds(node, y).is_some_and(|(top, bottom)| y < top || y >= bottom)
    }

    fn subtree_vertical_bounds(&self, root: &WebCore, y: f32) -> Option<(f32, f32)> {
        if root.used_display() == Display::None { return None; }
        let own = |node: &WebCore| {
            #[cfg(test)]
            HitPreparationCounts::record(&self.lazy_bounds_counts, |count| count.nodes += 1);
            Self::own_vertical_bounds(node, self.document, #[cfg(test)] &self.lazy_bounds_counts)
        };
        let mut pending = vec![(root, root.rendered_children().iter(), own(root))];
        let reuse_completed = true;
        #[cfg(test)]
        let reuse_completed = reuse_completed && !self.completed_bounds_reuse_disabled.get();
        let reuse_existing = reuse_completed && !self.pointer_vertical_bounds.borrow().is_empty();
        let available = if reuse_completed {
            COMPLETED_LAZY_BOUNDS_LIMIT.saturating_sub(self.pointer_vertical_bounds.borrow().len())
        } else { 0 };
        let mut completed = Vec::new();
        while let Some((_, children, bounds)) = pending.last_mut() {
            if bounds.is_some() {
                if let Some(child) = children.next() {
                    // The canonical eager walk excludes display:none subtrees.
                    if child.used_display() == Display::None { continue; }
                    if reuse_existing
                        && let Some(cached) = self.pointer_vertical_bounds.borrow()
                            .get(&(child as *const WebCore)).copied()
                    {
                        *bounds = match (*bounds, cached) {
                            (Some(parent), Some(child)) => Some((parent.0.min(child.0), parent.1.max(child.1))),
                            _ => None,
                        };
                        continue;
                    }
                    pending.push((child, child.rendered_children().iter(), own(child)));
                    continue;
                }
            }
            let bounds = *bounds;
            let (node, _, _) = pending.pop().unwrap();
            if let Some((_, _, parent_bounds)) = pending.last_mut() {
                if completed.len() < available
                    && !bounds.is_some_and(|(top, bottom)| y < top || y >= bottom)
                {
                    completed.push((node as *const WebCore, bounds));
                    #[cfg(test)]
                    HitPreparationCounts::record(&self.lazy_bounds_counts, |count| count.completed_staged += 1);
                }
                *parent_bounds = match (*parent_bounds, bounds) {
                    (Some(parent), Some(child)) => Some((parent.0.min(child.0), parent.1.max(child.1))),
                    _ => None,
                };
            } else {
                let mut memo = self.pointer_vertical_bounds.borrow_mut();
                memo.insert(root as *const WebCore, bounds);
                #[cfg(test)]
                HitPreparationCounts::record(&self.lazy_bounds_counts, |count| count.insertions += 1);
                // Rejected roots never enter their descendants. Otherwise the
                // same immutable hit can reuse already-completed aggregates.
                if !bounds.is_some_and(|(top, bottom)| y < top || y >= bottom) {
                    for (node, bounds) in completed {
                        if memo.len() >= COMPLETED_LAZY_BOUNDS_LIMIT { break; }
                        if let std::collections::hash_map::Entry::Vacant(entry) = memo.entry(node) {
                            entry.insert(bounds);
                            #[cfg(test)]
                            HitPreparationCounts::record(&self.lazy_bounds_counts, |count| count.insertions += 1);
                        }
                    }
                }
                return bounds;
            }
        }
        None
    }

    fn sticky_offset(&self, id: u32) -> (f32, f32) {
        if let Some(offset) = self.sticky_offsets.borrow().get(&id) {
            return *offset;
        }
        let offset = self.document.client_rect_sticky_offsets(id).into_iter()
            .find_map(|(node_id, offset)| (node_id == id).then_some(offset))
            .unwrap_or_default();
        self.sticky_offsets.borrow_mut().insert(id, offset);
        offset
    }
}

#[cfg(test)]
mod viewport_overflow_control_tests {
    use super::*;

    fn document(extra: &str, content: &str) -> Document {
        let mut doc = crate::parse_html(&format!(
            "<style>html,body{{height:100%;width:100%;margin:0}}body{{overflow-x:hidden}}input[type=email]{{display:block;width:160px;height:32px}}{extra}</style><body><div style='height:400px'></div>{content}<div style='height:1000px'></div></body>"));
        doc.device_pixel_ratio = 2.0;
        let mut engine = crate::layout::LayoutEngine::new();
        engine.viewport_h = 200.0;
        engine.layout(&mut doc, 320.0);
        doc.scroll_y = 400.0;
        doc
    }

    fn center(doc: &Document, id: u32) -> (f32, f32) {
        let rect = doc.get_node(id).unwrap().layout.border_rect;
        (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0)
    }

    #[test]
    fn viewport_overflow_body_keeps_scrolled_text_and_checkbox_targets_interactive() {
        for position in ["static", "relative"] {
            let mut doc = document("", &format!(
                "<section style='position:{position}'><input id=email type=email><input id=check type=checkbox></section>"));
            let body = doc.query_selector("body").unwrap();
            assert_eq!(Document::viewport_overflow_body(&doc.root), Some(body));
            assert_eq!(doc.get_node(body).unwrap().layout.border_rect.h, 200.0);
            for name in ["email", "check"] {
                let id = doc.get_element_by_id(name).unwrap();
                let point = center(&doc, id);
                assert!(point.1 > 200.0 && point.1 - doc.scroll_y < 200.0);
                assert_eq!(doc.pointer_hit(point, 0), Some(id), "{position}/{name}");
                for event in [crate::dom::HtmlEventType::MouseDown, crate::dom::HtmlEventType::MouseUp] {
                    doc.process_mouse_event(event, point, 0);
                }
                assert_eq!(doc.focused_box, id, "{position}/{name}");
                if name == "check" { assert!(doc.get_node(id).unwrap().checkedness); }
            }
        }
    }

    #[test]
    fn viewport_overflow_body_keeps_deferred_positioned_controls_hittable() {
        let doc = document("", "<section style='position:relative;height:100px'><input id=email type=email style='position:absolute;top:20px;left:20px;z-index:5'></section>");
        let id = doc.get_element_by_id("email").unwrap();
        assert_eq!(doc.pointer_hit(center(&doc, id), 0), Some(id));
    }

    #[test]
    fn viewport_overflow_policy_preserves_nested_and_nonpropagated_body_clips() {
        let nested = document("", "<div style='height:20px;overflow:hidden'><input id=email type=email style='margin-top:60px'></div>");
        let id = nested.get_element_by_id("email").unwrap();
        assert_ne!(nested.pointer_hit(center(&nested, id), 0), Some(id));
        let not_propagated = document("html{overflow:auto}", "<input id=email type=email>");
        assert_eq!(Document::viewport_overflow_body(&not_propagated.root), None);
        let id = not_propagated.get_element_by_id("email").unwrap();
        assert_ne!(not_propagated.pointer_hit(center(&not_propagated, id), 0), Some(id));
    }

    fn zero_height_root(extra: &str, content: &str, scroll: f32) -> Document {
        let mut doc = crate::parse_html(&format!(
            "<!doctype html><style>html{{position:absolute;width:100%;overflow:auto}}\
             html,body{{margin:0}}body{{position:relative}}\
             main{{position:absolute;left:30px;top:{}px;width:240px;height:150px}}\
             input[type=email]{{display:block;width:160px;height:32px}}\
             a{{display:block;width:140px;height:24px}}{extra}</style>\
             <main>{content}</main>", 40.0 + scroll));
        let mut engine = crate::layout::LayoutEngine::new();
        engine.viewport_h = 200.0;
        engine.layout(&mut doc, 320.0);
        doc.scroll_y = scroll;
        assert_eq!(doc.root.tag, "html");
        assert_eq!(doc.root.layout.content_rect.h, 0.0);
        let body = doc.query_selector("body").unwrap();
        assert_eq!(doc.get_node(body).unwrap().layout.content_rect.h, 0.0);
        assert_eq!(Document::viewport_overflow_body(&doc.root), None);
        doc
    }

    #[test]
    fn viewport_overflow_root_zero_height_keeps_controls_links_and_deferred_hits() {
        for scroll in [0.0, 400.0] {
            for deferred in [false, true] {
                let mut doc = zero_height_root(if deferred { "main{z-index:5}" } else { "" },
                    "<input id=email type=email><input id=check type=checkbox>\
                     <a id=link href='https://example.test/neutral'>Neutral link</a>", scroll);
                let original_scroll = (doc.scroll_x, doc.scroll_y,
                    doc.root.layout.scroll_left, doc.root.layout.scroll_top);
                for name in ["email", "check", "link"] {
                    let id = doc.get_element_by_id(name).unwrap();
                    let point = center(&doc, id);
                    assert!(point.1 - scroll > 0.0 && point.1 - scroll < 200.0);
                    let context = HitTestContext::for_document(&doc);
                    assert_eq!(doc.pointer_hit(point, 0), Some(id), "{name}/{scroll}/{deferred}");
                    assert_eq!(hit_test_box_at_scrolled_with_context(&doc.root, point,
                        (doc.scroll_x, doc.scroll_y), 0, Some(&context)), id);
                    assert!(point_to_hit_scrolled_with_context(&doc.root, point,
                        (doc.scroll_x, doc.scroll_y), 0, Some(&context)).is_some());
                    assert_eq!((doc.scroll_x, doc.scroll_y,
                        doc.root.layout.scroll_left, doc.root.layout.scroll_top), original_scroll,
                        "hit testing must not change scroll state");
                    if name != "link" {
                        for event in [crate::dom::HtmlEventType::MouseDown, crate::dom::HtmlEventType::MouseUp] {
                            doc.process_mouse_event(event, point, 0);
                        }
                        assert_eq!(doc.focused_box, id);
                        if name == "check" { assert!(doc.get_node(id).unwrap().checkedness); }
                    }
                }
            }
        }
    }

    #[test]
    fn viewport_overflow_root_exemption_preserves_independent_and_nested_clipping() {
        let content = "<input id=email type=email style='margin-top:60px'>";
        for extra in ["html{contain:paint}", "html{clip-path:inset(0)}",
            "html{clip:rect(0px,320px,0px,0px)}", "body{overflow:hidden}",
            "main{height:20px;overflow:hidden}"] {
            let doc = zero_height_root(extra, content, 0.0);
            let id = doc.get_element_by_id("email").unwrap();
            let point = center(&doc, id);
            assert_ne!(doc.pointer_hit(point, 0), Some(id), "{extra}");
            let context = HitTestContext::for_document(&doc);
            assert_ne!(hit_test_box_at_scrolled_with_context(&doc.root, point,
                (0.0, 0.0), 0, Some(&context)), id, "{extra}");
        }
    }

    #[test]
    fn viewport_overflow_root_exemption_requires_borrowed_document_identity() {
        let doc = zero_height_root("", "<input id=email type=email>", 0.0);
        let context = HitTestContext::for_document(&doc);
        assert!(children_clip_bounds(&doc.root, Some(&context)).is_none());
        let same_id_clone = doc.root.clone();
        assert_eq!(same_id_clone.node_id, doc.root.node_id);
        assert!(children_clip_bounds(&same_id_clone, Some(&context)).is_some());
        assert!(children_clip_bounds(&doc.root, None).is_some(),
            "raw subtree callers must not acquire a document exemption");
    }
}

// ─── Character-width approximation ───────────────────────────────────────────
// Matches the renderer's approx_text_width_ls — same coefficients.

fn approx_char_width(ch: char, font_px: f32) -> f32 {
    let base = font_px * 0.55;
    if "iIlj1!|:;,.'`".contains(ch) {
        base * 0.45
    } else if "mwMW".contains(ch) {
        base * 1.20
    } else if ch == ' ' {
        base * 0.35
    } else {
        base
    }
}

fn floor_char_boundary(s: &str, mut idx: usize) -> usize {
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

// ─── Measure a range [start, end) across inline runs ─────────────────────────

fn measure_run_range(
    text: &str,
    runs: &[InlineRun],
    start: usize,
    end: usize,
    extra_per_word: f32,
) -> f32 {
    if start >= end {
        return 0.0;
    }
    let mut w = 0.0f32;
    for run in runs {
        let seg_start = start.max(run.text_offset);
        let seg_end = end.min(run.text_offset + run.length);
        if seg_start >= seg_end {
            continue;
        }

        let initial = ComputedStyle::INITIAL_FONT_SIZE_PX;
        let font_px = run.used_font_size(initial, initial);
        let (letter_s, word_s) = run.used_spacings(initial, initial);

        let s = floor_char_boundary(text, seg_start.min(text.len()));
        let e = floor_char_boundary(text, seg_end.min(text.len()));
        if s >= e {
            continue;
        }

        for ch in text[s..e].chars() {
            if ch == '\n' || ch == '\r' {
                continue;
            }
            w += approx_char_width(ch, font_px) + letter_s;
            if ch == ' ' {
                w += word_s + extra_per_word;
            }
        }
    }
    w
}

// ─── Caret X from offset ──────────────────────────────────────────────────────

/// Returns the X pixel position of the caret at `offset` within `line`.
/// `text` is the flat text of the containing box.
pub fn get_caret_x(text: &str, runs: &[InlineRun], line: &LayoutLine, offset: usize) -> f32 {
    let line_end = line.text_start + line.text_length;
    let offset = offset.min(line_end);

    // Fast path: use pre-computed char_x positions (shaped at the same physical
    // pixel size as the renderer, giving pixel-accurate caret placement).
    if !line.char_x.is_empty() {
        let idx = offset
            .saturating_sub(line.text_start)
            .min(line.char_x.len() - 1);
        return line.x + line.char_x[idx];
    }

    // BiDi path
    if !line.visual_segments.is_empty() {
        let mut x = line.x;
        for vs in &line.visual_segments {
            let seg_start = vs.logical_start;
            let seg_end = (vs.logical_start + vs.length).min(line_end);
            if seg_start >= seg_end {
                continue;
            }
            let is_rtl = (vs.level & 1) != 0;
            let seg_w =
                measure_run_range(text, runs, seg_start, seg_end, line.extra_space_per_word);
            if offset >= seg_start && offset <= seg_end {
                return if is_rtl {
                    x + measure_run_range(text, runs, offset, seg_end, line.extra_space_per_word)
                } else {
                    x + measure_run_range(text, runs, seg_start, offset, line.extra_space_per_word)
                };
            }
            x += seg_w;
        }
        return x;
    }

    // LTR path
    line.x
        + measure_run_range(
            text,
            runs,
            line.text_start,
            offset,
            line.extra_space_per_word,
        )
}

// ─── Offset from X ────────────────────────────────────────────────────────────

/// Returns the text byte-offset closest to `x` pixels within `line`.
pub fn get_offset_from_x(text: &str, runs: &[InlineRun], line: &LayoutLine, x: f32) -> usize {
    let line_end = line.text_start + line.text_length;

    // Fast path: use pre-computed char_x positions for pixel-accurate click mapping.
    // char_x[i] is the x position (relative to line.x) at byte offset line.text_start+i.
    if !line.char_x.is_empty() {
        let rel_x = x - line.x;
        let range_end = line.char_x.len() - 1; // last entry is end-of-line position
        let line_start = line.text_start;
        let measure_end = line_start + range_end;
        // Bidi boundaries need not be monotonic in logical text order.
        // Choose a valid shaped boundary rather than assuming LTR advances.
        let flat_slice_s = floor_char_boundary(text, line_start.min(text.len()));
        let flat_slice_e = floor_char_boundary(text, measure_end.min(text.len()));
        let segment_distance = |segment: &VisualSegment| {
            (segment.x - rel_x).max(0.0).max(rel_x - segment.x - segment.width)
        };
        let segment = line.visual_segments.iter()
            .filter(|segment| segment.width > 0.0 && segment.x.is_finite() && segment.width.is_finite()
                && segment.logical_start >= flat_slice_s
                && segment.logical_start + segment.length <= flat_slice_e)
            .min_by(|a, b| segment_distance(a).total_cmp(&segment_distance(b)));
        let mut nearest = flat_slice_s;
        let mut distance = f32::INFINITY;
        let mut segment_nearest = None;
        let mut segment_boundary_distance = f32::INFINITY;
        for offset in text[flat_slice_s..flat_slice_e]
            .grapheme_indices(true)
            .map(|(at, _)| flat_slice_s + at)
            .chain(std::iter::once(flat_slice_e))
        {
            let index = offset.saturating_sub(line_start).min(range_end);
            let candidate = (rel_x - line.char_x[index]).abs();
            if candidate < distance {
                distance = candidate;
                nearest = offset;
            }
            if let Some(segment) = segment {
                let end = segment.logical_start + segment.length;
                if offset < segment.logical_start || offset > end {
                    continue;
                }
                // A shared logical bidi boundary has two visual caret positions.
                // Use the clicked segment's edge, not the single cached position.
                let rtl = segment.level & 1 != 0;
                let boundary_x = if offset == segment.logical_start {
                    segment.x + if rtl { segment.width } else { 0.0 }
                } else if offset == end {
                    segment.x + if rtl { 0.0 } else { segment.width }
                } else {
                    line.char_x[index]
                };
                let candidate = (rel_x - boundary_x).abs();
                if candidate < segment_boundary_distance {
                    segment_boundary_distance = candidate;
                    segment_nearest = Some(offset);
                }
            }
        }
        return segment_nearest.unwrap_or(nearest);
    }

    if x <= line.x {
        return line.text_start;
    }

    // Strip trailing newline from measurement
    let measure_end = if line_end > line.text_start
        && line_end <= text.len()
        && text.as_bytes().get(line_end - 1) == Some(&b'\n')
    {
        line_end - 1
    } else {
        line_end
    };

    let range_len = measure_end.saturating_sub(line.text_start);
    if range_len == 0 {
        return line.text_start;
    }

    // Build per-byte-offset character widths
    let mut char_widths = vec![0.0f32; range_len];

    for run in runs {
        let seg_start = line.text_start.max(run.text_offset);
        let seg_end = measure_end.min(run.text_offset + run.length);
        if seg_start >= seg_end {
            continue;
        }

        let initial = ComputedStyle::INITIAL_FONT_SIZE_PX;
        let font_px = run.used_font_size(initial, initial);
        let (letter_s, word_s) = run.used_spacings(initial, initial);

        let s = floor_char_boundary(text, seg_start.min(text.len()));
        let e = floor_char_boundary(text, seg_end.min(text.len()));
        if s >= e {
            continue;
        }

        let mut byte_off = seg_start;
        for ch in text[s..e].chars() {
            if ch != '\n' && ch != '\r' {
                let idx = byte_off - line.text_start;
                if idx < range_len {
                    let mut cw = approx_char_width(ch, font_px) + letter_s;
                    if ch == ' ' {
                        cw += word_s;
                    }
                    char_widths[idx] = cw;
                }
            }
            byte_off += ch.len_utf8();
        }
    }

    // Add justified extra spacing on spaces
    if line.extra_space_per_word > 0.0 {
        let s = floor_char_boundary(text, line.text_start.min(text.len()));
        let e = floor_char_boundary(text, measure_end.min(text.len()));
        let mut byte_off = line.text_start;
        for ch in text[s..e].chars() {
            if ch == ' ' {
                let idx = byte_off - line.text_start;
                if idx < range_len {
                    char_widths[idx] += line.extra_space_per_word;
                }
            }
            byte_off += ch.len_utf8();
        }
    }

    let rel_x = x - line.x;

    // BiDi path
    if !line.visual_segments.is_empty() {
        let mut cur_x = 0.0f32;
        for vs in &line.visual_segments {
            let seg_start = vs.logical_start;
            let seg_end = (vs.logical_start + vs.length).min(measure_end);
            if seg_start < line.text_start || seg_start >= seg_end {
                continue;
            }
            let is_rtl = (vs.level & 1) != 0;
            let seg_w: f32 = (seg_start..seg_end)
                .map(|i| char_widths.get(i - line.text_start).copied().unwrap_or(0.0))
                .sum();

            if rel_x < cur_x + seg_w {
                let s = floor_char_boundary(text, seg_start.min(text.len()));
                let e = floor_char_boundary(text, seg_end.min(text.len()));
                if is_rtl {
                    let mut seg_x = cur_x + seg_w;
                    let mut byte_off = seg_start;
                    for ch in text[s..e].chars() {
                        let cw = char_widths
                            .get(byte_off - line.text_start)
                            .copied()
                            .unwrap_or(0.0);
                        seg_x -= cw;
                        if rel_x >= seg_x && rel_x < seg_x + cw {
                            return if rel_x < seg_x + cw / 2.0 {
                                byte_off + ch.len_utf8()
                            } else {
                                byte_off
                            };
                        }
                        byte_off += ch.len_utf8();
                    }
                    return seg_start;
                } else {
                    let mut seg_x = cur_x;
                    let mut byte_off = seg_start;
                    for ch in text[s..e].chars() {
                        let cw = char_widths
                            .get(byte_off - line.text_start)
                            .copied()
                            .unwrap_or(0.0);
                        if rel_x < seg_x + cw / 2.0 {
                            return byte_off;
                        }
                        seg_x += cw;
                        byte_off += ch.len_utf8();
                    }
                    return seg_end;
                }
            }
            cur_x += seg_w;
        }
        return measure_end;
    }

    // LTR path
    let mut cur_x = 0.0f32;
    let mut byte_off = line.text_start;
    let s = floor_char_boundary(text, line.text_start.min(text.len()));
    let e = floor_char_boundary(text, measure_end.min(text.len()));
    for ch in text[s..e].chars() {
        let cw = char_widths
            .get(byte_off - line.text_start)
            .copied()
            .unwrap_or(0.0);
        if rel_x < cur_x + cw / 2.0 {
            return byte_off;
        }
        cur_x += cw;
        byte_off += ch.len_utf8();
    }
    measure_end
}

// ─── Hit result ───────────────────────────────────────────────────────────────

/// Result of a hit test: identifies which box was hit and where within it.
#[derive(Clone, Copy)]
pub struct HitResult {
    /// Stable node identity (survives tree mutations).
    pub node_id: u32,
    /// Byte offset within that box's flat text.
    pub local_offset: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum HitPurpose {
    Text,
    Pointer,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct HitMemoKey {
    node: *const WebCore,
    doc_point: [u32; 2],
    viewport_point: [u32; 2],
    purpose: HitPurpose,
    button: u8,
}

const HIT_MEMO_LIMIT: usize = 65_536;

fn resolve_anonymous_hit(parent: &WebCore, child: &WebCore, mut hit: HitResult, purpose: HitPurpose) -> HitResult {
    if hit.node_id != 0 {
        return hit;
    }
    // Formatting fragments have no DOM identity. Express their rendered-text
    // offsets relative to the real container that owns them instead.
    hit.node_id = parent.node_id;
    if purpose == HitPurpose::Text {
        let prefix = crate::layout::inline_layout::flat_text_child_range(parent, child)
            .map_or(0, |(start, _)| start);
        hit.local_offset += prefix;
    }
    hit
}

// ─── Recursive box hit test ───────────────────────────────────────────────────
//
// NOTE: In the Rust layout engine ALL coordinates (border_rect, content_rect,
// line.x, line.y) are in ABSOLUTE document space — unlike the C++ where they
// were relative to the parent's content area.  The hit test therefore works
// entirely in absolute coordinates and does NOT subtract content_rect offsets
// when recursing into children.

/// The point mapped into `node`'s own coordinate system.
///
/// css-transforms-1 §transform-rendering: a transform establishes a new local
/// coordinate system for the element and its descendants, and a point is
/// mapped into it by pre-multiplying with the INVERSE of the matrix. Testing
/// the raw document point against the untransformed `border_rect` made every
/// translated, rotated or scaled control unclickable where it is DRAWN — and
/// clickable where it is not.
///
/// ⛔ `vw`/`vh` inside a `translate()` resolve against a zero viewport here:
/// the hit-test entry points are public API that carries no viewport, and the
/// layout engine that has one is not on this path. Percentages — the reference
/// box — and `px`/`em` are exact. Recorded in `cssgaps.md`.
pub(crate) fn to_local(node: &WebCore, pt: (f32, f32)) -> (f32, f32) {
    if !node.transform_applies() || !node.style.has_transform() {
        return pt;
    }
    point_from_authored_transform(authored_transform_matrix(node), pt)
}

fn authored_transform_matrix(node: &WebCore) -> [f32; 6] {
    crate::renderer::display_list_builder::compute_transform_matrix(
        &node.style,
        &crate::types::transform_reference_rect(node),
        &crate::types::TransformCtx {
            font_px: node.style.font_size_px(16.0, 16.0),
            root_font_px: 16.0,
            viewport_w: 0.0,
            viewport_h: 0.0,
        },
    )
}

fn point_from_authored_transform(m: [f32; 6], pt: (f32, f32)) -> (f32, f32) {
    let det = m[0] * m[3] - m[1] * m[2];
    // A singular matrix (`scale(0)`) collapses the box to nothing; there is no
    // point to map back, and the box cannot be hit.
    if det.abs() < 1e-6 {
        return pt;
    }
    let (x, y) = (pt.0 - m[4], pt.1 - m[5]);
    ((m[3] * x - m[2] * y) / det, (-m[1] * x + m[0] * y) / det)
}

fn to_local_with_context(
    node: &WebCore,
    pt: (f32, f32),
    context: Option<&HitTestContext>,
) -> (f32, f32) {
    let pt = if node.style.position == Position::Sticky {
        let offset = context.map_or((0.0, 0.0), |context| context.sticky_offset(node.node_id));
        (pt.0 - offset.0, pt.1 - offset.1)
    } else {
        pt
    };
    if !node.transform_applies() {
        return pt;
    }
    let Some(m) = context.and_then(|context| context.transforms.get(&node.node_id)) else {
        if node.style.has_transform()
            && let Some(context) = context
        {
            return point_from_authored_transform(context.authored_transform(node), pt);
        }
        return to_local(node, pt);
    };
    let det = m[0] * m[3] - m[1] * m[2];
    if !det.is_finite() || det.abs() < 1e-6 {
        return (f32::NAN, f32::NAN);
    }
    let (x, y) = (pt.0 - m[4], pt.1 - m[5]);
    ((m[3] * x - m[2] * y) / det, (-m[1] * x + m[0] * y) / det)
}

fn child_hit_point(
    child: &WebCore,
    parent_pt: (f32, f32),
    viewport_pt: (f32, f32),
    context: Option<&HitTestContext>,
) -> (f32, f32) {
    to_local_with_context(
        child,
        if child.is_viewport_fixed() {
            viewport_pt
        } else {
            parent_pt
        },
        context,
    )
}

fn hit_test_impl(
    node: &WebCore,
    doc_pt: (f32, f32),
    viewport_pt: (f32, f32),
    button: u8,
    context: Option<&HitTestContext>,
    purpose: HitPurpose,
) -> Option<HitResult> {
    let memo_context = context.filter(|_context| {
        #[cfg(test)]
        if _context.hit_memo_disabled.get() { return false; }
        true
    });
    let Some(memo_context) = memo_context else {
        return hit_test_impl_uncached(node, doc_pt, viewport_pt, button, context, purpose);
    };
    let key = HitMemoKey {
        node: node as *const WebCore,
        doc_point: [doc_pt.0.to_bits(), doc_pt.1.to_bits()],
        viewport_point: [viewport_pt.0.to_bits(), viewport_pt.1.to_bits()],
        purpose,
        button,
    };
    if let Some(result) = memo_context.hit_memo.borrow().get(&key) {
        return *result;
    }
    // The document is immutable for this sample. Release the borrow before
    // recursion; anonymous-hit remapping remains in the original callers.
    let result = hit_test_impl_uncached(node, doc_pt, viewport_pt, button, context, purpose);
    let mut memo = memo_context.hit_memo.borrow_mut();
    if memo.len() < HIT_MEMO_LIMIT { memo.insert(key, result); }
    result
}

fn hit_test_impl_uncached(
    node: &WebCore,
    doc_pt: (f32, f32),
    viewport_pt: (f32, f32),
    _button: u8,
    context: Option<&HitTestContext>,
    purpose: HitPurpose,
) -> Option<HitResult> {
    if purpose == HitPurpose::Pointer
        && context.is_some_and(|context| context.pointer_outside_vertical_bounds(node, doc_pt.1))
    {
        return None;
    }
    #[cfg(test)]
    if let Some(context) = context {
        let (hits, deferred) = context.traversal_visits.get();
        context.traversal_visits.set((hits + 1, deferred));
    }
    if !doc_pt.0.is_finite() || !doc_pt.1.is_finite() || !subtree_visible_for_hit(node) {
        return None;
    }
    // `inert` blocks pointer interaction for the whole subtree (HTML §6.7).
    // Returning here rather than checking ancestors IS the inherited rule:
    // the walk is top-down, so a subtree it never enters is one no descendant
    // of can be hit.
    if node.attributes.contains_key("inert") {
        return None;
    }
    if !point_inside_clip_path(node, doc_pt.0, doc_pt.1) {
        return None;
    }

    // Adjust for this node's own scroll offset (rare — only scrollable boxes)
    let px = doc_pt.0 + node.layout.scroll_left;
    let py = doc_pt.1 + node.layout.scroll_top;

    // Note: inline-content hit test is performed after child checks so that
    // block children (e.g. buttons) receive hits even when the parent has
    // inline text nodes. See fallback handling below.

    // The scrollport stays in place; only descendant/text coordinates scroll.
    let children_are_clipped = children_clipped_at(node, doc_pt.0, doc_pt.1, context);
    if !children_are_clipped {
        let mut z_descendants = Vec::new();
        for child in node.rendered_children() {
            if context.is_some_and(|context| !context.has_deferred_subtree(child)) {
                continue;
            }
            let child_pt = child_hit_point(child, (px, py), viewport_pt, context);
            collect_deferred_z_descendants_for_hit(
                child,
                child_pt,
                viewport_pt,
                &mut z_descendants,
                context,
            );
        }
        z_descendants.retain(|(child, _)| {
            is_hit_renderable(child) && stacking_order_level(child) >= 0
        });
        z_descendants.sort_by_key(|(child, _)| z_order_key(child));
        for (child, child_pt) in z_descendants.into_iter().rev() {
            if is_non_atomic_inline_box(child) {
                continue;
            }
            let b = &child.layout.border_rect;
            let in_border = child_pt.0 >= b.x
                && child_pt.0 < b.x + b.w
                && child_pt.1 >= b.y
                && child_pt.1 < b.y + b.h;
            if let Some(r) = hit_test_impl(child, child_pt, viewport_pt, _button, context, purpose) {
                return Some(resolve_anonymous_hit(node, child, r, purpose));
            }
            if in_border
                && accepts_pointer_events(child)
                && point_inside_clip_path(child, child_pt.0, child_pt.1)
                && (purpose == HitPurpose::Pointer || !inline_text_owned_by_parent(child))
            {
                return Some(HitResult {
                    node_id: child.node_id,
                    local_offset: 0,
                });
            }
        }

        // Pass 1: deepest child whose borderRect (absolute) contains the point
        let effective_children = node.rendered_children();

        for child in effective_children.iter().rev() {
            // ⛔ Skipped HERE, not by the recursive call: each of these loops falls
            // back to `return Some(child.node_id)` when the recursion finds nothing
            // deeper, so a child that refused the hit would be returned anyway.
            if child.attributes.contains_key("inert") {
                continue;
            }
            if is_hit_stacking_order_candidate(child, context) || !subtree_visible_for_hit(child) {
                continue;
            }
            if is_non_atomic_inline_box(child) {
                continue;
            }
            if purpose == HitPurpose::Text && inline_text_owned_by_parent(child) {
                // A split inline's text belongs to this paragraph, but real
                // block/control descendants still take precedence. Their
                // boxes may lie outside the inline continuation's font box.
                let child_pt = child_hit_point(child, (px, py), viewport_pt, context);
                if let Some(hit) = hit_test_impl(child, child_pt, viewport_pt, _button, context, purpose) {
                    return Some(resolve_anonymous_hit(node, child, hit, purpose));
                }
                continue;
            }
            // display:contents elements are transparent — recurse into their children directly
            if matches!(child.used_display(), crate::types::Display::Contents) {
                if let Some(r) = hit_test_impl(child, (px, py), viewport_pt, _button, context, purpose) {
                    return Some(resolve_anonymous_hit(node, child, r, purpose));
                }
                continue;
            }
            // Skip elements with 0 height and overflow:hidden — they're collapsed (e.g. hidden dropdowns)
            if child.layout.border_rect.h <= 0.0
                && matches!(
                    child.style.overflow_y,
                    crate::types::Overflow::Hidden | crate::types::Overflow::Clip
                )
            {
                continue;
            }
            // Skip ::before/::after pseudo-elements for hit testing — they're decorative
            if child.tag == "::before" || child.tag == "::after" {
                continue;
            }
            let (cx, cy) = child_hit_point(child, (px, py), viewport_pt, context);
            let b = &child.layout.border_rect;
            let in_border = cx >= b.x && cx < b.x + b.w && cy >= b.y && cy < b.y + b.h;
            let inline_overflow = purpose == HitPurpose::Pointer
                && context.is_none_or(|context| context.has_inline_overflow_subtree(child));
            if in_border || point_in_children_clip_area(child, cx, cy, context) || inline_overflow {
                if let Some(r) = hit_test_impl(child, (cx, cy), viewport_pt, _button, context, purpose) {
                    return Some(resolve_anonymous_hit(node, child, r, purpose));
                }
                if in_border
                    && accepts_pointer_events(child)
                    && point_inside_clip_path(child, cx, cy)
                {
                    return Some(HitResult {
                        node_id: child.node_id,
                        local_offset: 0,
                    });
                }
            }
        }

        // Pass 2: children whose marginRect contains the point (gap / margin areas)
        for child in effective_children.iter().rev() {
            // ⛔ Skipped HERE, not by the recursive call: each of these loops falls
            // back to `return Some(child.node_id)` when the recursion finds nothing
            // deeper, so a child that refused the hit would be returned anyway.
            if child.attributes.contains_key("inert") {
                continue;
            }
            if is_hit_stacking_order_candidate(child, context) || !subtree_visible_for_hit(child) {
                continue;
            }
            if is_non_atomic_inline_box(child) {
                continue;
            }
            let (cx, cy) = child_hit_point(child, (px, py), viewport_pt, context);
            let b = &child.layout.border_rect;
            let in_border = cx >= b.x && cx < b.x + b.w && cy >= b.y && cy < b.y + b.h;
            if in_border {
                continue;
            }
            let m = &child.layout.margin_rect;
            if cx >= m.x && cx < m.x + m.w && cy >= m.y && cy < m.y + m.h {
                if let Some(r) = hit_test_impl(child, (cx, cy), viewport_pt, _button, context, purpose) {
                    return Some(resolve_anonymous_hit(node, child, r, purpose));
                }
            }
        }

        // Pass 3: X-range only — handles margin-collapse overflow
        for child in effective_children.iter().rev() {
            // ⛔ Skipped HERE, not by the recursive call: each of these loops falls
            // back to `return Some(child.node_id)` when the recursion finds nothing
            // deeper, so a child that refused the hit would be returned anyway.
            if child.attributes.contains_key("inert") {
                continue;
            }
            if is_hit_stacking_order_candidate(child, context) || !subtree_visible_for_hit(child) {
                continue;
            }
            if is_non_atomic_inline_box(child) {
                continue;
            }
            let (cx, cy) = child_hit_point(child, (px, py), viewport_pt, context);
            let m = &child.layout.margin_rect;
            let in_margin = cx >= m.x && cx < m.x + m.w && cy >= m.y && cy < m.y + m.h;
            if in_margin {
                continue;
            }
            let b = &child.layout.border_rect;
            if cx >= b.x && cx < b.x + b.w {
                if let Some(r) = hit_test_impl(child, (cx, cy), viewport_pt, _button, context, purpose) {
                    return Some(resolve_anonymous_hit(node, child, r, purpose));
                }
            }
        }
    }

    // Visible inline overflow has real fragment hit areas outside the owner.
    // Its border box only gates the owner fallback, not descendant links.
    if purpose == HitPurpose::Pointer && !children_are_clipped
        && accepts_pointer_events(node) && node.tag != "button"
        && let Some(target) = inline_hit_target(node, (px, py), viewport_pt, _button, context)
    {
        return Some(HitResult { node_id: target, local_offset: 0 });
    }

    // Fallback: If no children hit, but this node contains the point
    if purpose == HitPurpose::Text && inline_text_owned_by_parent(node) {
        return None;
    }
    let b = &node.layout.border_rect;
    if accepts_pointer_events(node)
        && doc_pt.0 >= b.x
        && doc_pt.0 < b.x + b.w
        && doc_pt.1 >= b.y
        && doc_pt.1 < b.y + b.h
    {
        if purpose == HitPurpose::Pointer {
            return Some(HitResult { node_id: node.node_id, local_offset: 0 });
        }
        // If this node has inline content, return the inline hit offset
        // (caret/text hit). Otherwise select the node itself.
        if !node.layout.line_cache.is_empty() {
            let flat = collect_flat_text(node);
            let (line, inline_x) = if let Some(mapping) = node.layout.inline_flow_geometry() {
                let line = node.layout.line_cache.iter().min_by(|a, b| {
                    let distance = |line: &LayoutLine| {
                        let rect = node.layout.physical_line_rect(line);
                        (rect.x - px).max(0.0).max(px - rect.right())
                    };
                    distance(a).total_cmp(&distance(b))
                }).expect("nonempty line cache");
                let rect = Rect::new(line.x, line.y, line.width, line.height);
                (line, mapping.logical_point_in_line(node.layout.content_rect, rect, px, py).0)
            } else { (snap_to_line(&node.layout.line_cache, py), px) };
            let off = get_offset_from_x(&flat, &node.layout.inline_runs, line, inline_x);
            return Some(HitResult {
                node_id: node.node_id,
                local_offset: off,
            });
        }
        return Some(HitResult {
            node_id: node.node_id,
            local_offset: 0,
        });
    }

    None
}

fn subtree_visible_for_hit(node: &WebCore) -> bool {
    !matches!(node.used_display(), Display::None)
        && node.style.visibility
}

fn accepts_pointer_events(node: &WebCore) -> bool {
    !matches!(node.style.pointer_events, PointerEvents::None)
}

fn inline_text_owned_by_parent(node: &WebCore) -> bool {
    node.used_display() == Display::Inline
        && !node.is_atomic_inline_replaced()
        && node.layout.line_cache.is_empty()
        && !node.layout.box_fragments.is_empty()
}

fn is_non_atomic_inline_box(node: &WebCore) -> bool {
    if node.used_display() != Display::Inline {
        return false;
    }
    if matches!(
        node.tag.as_str(),
        "br" | "img" | "input" | "select" | "textarea" | "video" | "canvas" | "iframe"
    ) {
        return false;
    }
    !node
        .children
        .iter()
        .any(|child| child.style.is_block_level())
}

fn inline_hit_target(
    node: &WebCore,
    point: (f32, f32),
    viewport_pt: (f32, f32),
    button: u8,
    context: Option<&HitTestContext>,
) -> Option<u32> {
    // Only this inline formatting context: block/atomic children use the
    // normal box walk. Fragment boxes are already positioned and shaped.
    for child in node.children.iter().rev() {
        if child.attributes.contains_key("inert")
            || child.is_text_node()
            || child.tag.starts_with("::")
        {
            continue;
        }
        if !(is_non_atomic_inline_box(child) || child.used_display() == Display::Contents) {
            // Atomic inlines can paint beyond an ancestor inline's font box.
            // Use their normal geometry/transform/clip hit path, not that box.
            if child.style.is_inline_level() && !is_explicit_z_positioned(child) {
                let child_pt = child_hit_point(child, point, viewport_pt, context);
                if let Some(hit) = hit_test_impl(child, child_pt, viewport_pt, button, context, HitPurpose::Pointer) {
                    return Some(hit.node_id);
                }
            }
            continue;
        }
        if let Some(target) = inline_hit_target(child, point, viewport_pt, button, context) {
            return Some(target);
        }
        if child.node_id == 0 || !child.style.visibility || !accepts_pointer_events(child) {
            continue;
        }
        let rtl = child.style.direction == Direction::RTL;
        for (index, fragment) in child.layout.box_fragments.iter().enumerate() {
            let rect = child.layout.inline_fragment_border_rect(*fragment, index, rtl);
            if point.0 >= rect.x && point.0 < rect.x + rect.w && point.1 >= rect.y && point.1 < rect.y + rect.h {
                return Some(child.node_id);
            }
        }
    }
    None
}

fn is_hit_renderable(node: &WebCore) -> bool {
    subtree_visible_for_hit(node)
        && !node.attributes.contains_key("inert")
        && node.tag != "::before"
        && node.tag != "::after"
        && !(node.layout.border_rect.h <= 0.0
            && matches!(node.style.overflow_y, Overflow::Hidden | Overflow::Clip))
}

fn z_order_key(node: &WebCore) -> i32 {
    stacking_order_level(node)
}

fn is_hit_stacking_order_candidate(node: &WebCore, context: Option<&HitTestContext>) -> bool {
    is_stacking_order_candidate(node)
        || (node.transform_applies()
            && context.is_some_and(|context| context.transforms.contains_key(&node.node_id)))
}

fn creates_hit_stacking_context(node: &WebCore, context: Option<&HitTestContext>) -> bool {
    let style = &node.style;
    (is_explicit_z_positioned(node) && !style.z_index_is_auto)
        || style.opacity < 1.0
        || (node.transform_applies() && style.has_transform())
        || node.will_change_creates_stacking_context(style)
        || (node.transform_applies()
            && context.is_some_and(|context| context.transforms.contains_key(&node.node_id)))
        || !style.css_filter.ops.is_empty()
        || !style.rare().backdrop_filter.is_empty()
        || style.isolation
        || style.mix_blend_mode != MixBlendMode::Normal
        || matches!(style.position, Position::Fixed | Position::Sticky)
        || node.has_layout_containment()
        || node.has_paint_containment()
}

fn collect_deferred_z_descendants_for_hit<'a>(
    node: &'a WebCore,
    pt: (f32, f32),
    viewport_pt: (f32, f32),
    out: &mut Vec<(&'a WebCore, (f32, f32))>,
    context: Option<&HitTestContext>,
) {
    if context.is_some_and(|context| !context.has_deferred_subtree(node)) {
        return;
    }
    #[cfg(test)]
    if let Some(context) = context {
        let (hits, deferred) = context.traversal_visits.get();
        context.traversal_visits.set((hits, deferred + 1));
    }
    if !pt.0.is_finite()
        || !pt.1.is_finite()
        || !is_hit_renderable(node)
        || !point_inside_clip_path(node, pt.0, pt.1)
    {
        return;
    }
    if is_hit_stacking_order_candidate(node, context) {
        out.push((node, pt));
        // Auto-z positioned boxes allow descendant escape. A static context
        // is itself a zero-level candidate and keeps descendants inside it.
        if creates_hit_stacking_context(node, context) {
            return;
        }
    }
    // Floats paint as an atomic object above later in-flow block backgrounds
    // in the same stacking context. Without deferring them, a following block
    // whose border box overlaps the float's visual position can steal pointer
    // events from visible controls inside the float.
    if !matches!(node.style.float, Float::None) {
        out.push((node, pt));
        return;
    }
    if creates_hit_stacking_context(node, context) {
        return;
    }
    let px = pt.0 + node.layout.scroll_left;
    let py = pt.1 + node.layout.scroll_top;
    if children_clipped_at(node, pt.0, pt.1, context) {
        return;
    }
    for child in node.rendered_children() {
        if context.is_some_and(|context| !context.has_deferred_subtree(child)) {
            continue;
        }
        let child_pt = child_hit_point(child, (px, py), viewport_pt, context);
        collect_deferred_z_descendants_for_hit(child, child_pt, viewport_pt, out, context);
    }
}

fn children_clipped_at(node: &WebCore, px: f32, py: f32, context: Option<&HitTestContext>) -> bool {
    if node.skips_contents() || node.has_css_replacement_image() {
        return true;
    }
    let Some(bounds) = children_clip_bounds(node, context) else {
        return false;
    };
    !point_in_children_clip_bounds(node, bounds, px, py, context)
}

fn point_in_children_clip_area(node: &WebCore, px: f32, py: f32, context: Option<&HitTestContext>) -> bool {
    children_clip_bounds(node, context)
        .map(|bounds| point_in_children_clip_bounds(node, bounds, px, py, context))
        .unwrap_or(false)
}

fn point_in_children_clip_bounds(
    node: &WebCore,
    (left, right, top, bottom): (f32, f32, f32, f32),
    px: f32,
    py: f32,
    context: Option<&HitTestContext>,
) -> bool {
    if px < left || px >= right || py < top || py >= bottom {
        return false;
    }
    if !node.has_paint_containment()
        && (!matches!(
            node.style.overflow_x,
            Overflow::Hidden | Overflow::Clip | Overflow::Scroll | Overflow::Auto
        ) || !matches!(
            node.style.overflow_y,
            Overflow::Hidden | Overflow::Clip | Overflow::Scroll | Overflow::Auto
        ))
    {
        return true;
    }
    if [
        &node.style.border_top_left_radius,
        &node.style.border_top_right_radius,
        &node.style.border_bottom_right_radius,
        &node.style.border_bottom_left_radius,
        &node.style.border_top_left_radius_y,
        &node.style.border_top_right_radius_y,
        &node.style.border_bottom_right_radius_y,
        &node.style.border_bottom_left_radius_y,
    ]
    .iter()
    .all(|radius| matches!(radius, CssLength::Zero))
    {
        return true;
    }
    let resolve = || {
        let root_font_px = crate::types::ComputedStyle::INITIAL_FONT_SIZE_PX;
        let font_px = node.style.font_size_px(root_font_px, root_font_px);
        crate::css::overflow_clip_radii_for_node(node, font_px, root_font_px)
    };
    let (rx, ry) = context.map_or_else(resolve, |context| context.overflow_radii(node, resolve));
    if rx.iter().all(|radius| *radius == 0.0) && ry.iter().all(|radius| *radius == 0.0) {
        return true;
    }
    point_inside_rounded_clip_box(
        Rect::new(left, top, right - left, bottom - top),
        rx,
        ry,
        px,
        py,
    )
}

fn children_clip_bounds(node: &WebCore, context: Option<&HitTestContext>) -> Option<(f32, f32, f32, f32)> {
    // Viewport overflow does not clip to the root/body's own used box.
    // Authenticate the root by this immutable document, not its reusable id.
    if !node.has_paint_containment() && context.is_some_and(|context|
        std::ptr::eq(node, &context.document.root)
            || context.viewport_overflow_body == Some(node.node_id)) {
        return None;
    }
    let clip_x = node.has_paint_containment()
        || matches!(
            node.style.overflow_x,
            Overflow::Hidden | Overflow::Clip | Overflow::Scroll | Overflow::Auto
        );
    let clip_y = node.has_paint_containment()
        || matches!(
            node.style.overflow_y,
            Overflow::Hidden | Overflow::Clip | Overflow::Scroll | Overflow::Auto
        );
    if !clip_x && !clip_y {
        return None;
    }
    let resolve = || {
        let root_font_px = crate::types::ComputedStyle::INITIAL_FONT_SIZE_PX;
        let font_px = node.style.font_size_px(root_font_px, root_font_px);
        let p = crate::css::overflow_clip_rect_for_node(node, 0.0, 0.0, font_px, root_font_px);
        let left = if clip_x { p.x } else { f32::NEG_INFINITY };
        let right = if clip_x { p.x + p.w } else { f32::INFINITY };
        let top = if clip_y { p.y } else { f32::NEG_INFINITY };
        let bottom = if clip_y { p.y + p.h } else { f32::INFINITY };
        (left, right, top, bottom)
    };
    Some(context.map_or_else(resolve, |context| context.overflow_bounds(node, resolve)))
}

fn point_inside_clip_path(node: &WebCore, x: f32, y: f32) -> bool {
    if crate::css::legacy_clip_rect(node, 0.0, 0.0).is_some_and(|rect| {
        x < rect.x || x >= rect.x + rect.w || y < rect.y || y >= rect.y + rect.h
    }) {
        return false;
    }
    let reference = node.style.clip_path.reference_rect(&node.layout);
    let b = &reference;
    let font_px = node.style.font_size_px(16.0, 16.0);
    match node.style.clip_path.kind {
        ClipPathKind::None => true,
        ClipPathKind::Box => {
            let (rx, ry) =
                node.style
                    .clip_path
                    .reference_box_radii(&node.style, &node.layout, 16.0);
            point_inside_rounded_clip_box(*b, rx, ry, x, y)
        }
        ClipPathKind::Inset => {
            let rect = node.style.clip_path.inset_rect(*b, font_px, 16.0);
            let (rx, ry) = node
                .style
                .clip_path
                .inset_round_radii(&node.style, rect, font_px, 16.0);
            point_inside_rounded_clip_box(rect, rx, ry, x, y)
        }
        ClipPathKind::Circle => {
            let rect = node.style.clip_path.circle_rect(*b, font_px, 16.0);
            let r = rect.w * 0.5;
            let cx = rect.x + r;
            let cy = rect.y + r;
            let dx = x - cx;
            let dy = y - cy;
            dx * dx + dy * dy <= r * r
        }
        ClipPathKind::Ellipse => {
            let rect = node.style.clip_path.ellipse_rect(*b, font_px, 16.0);
            let rx = rect.w * 0.5;
            let ry = rect.h * 0.5;
            if rx <= 0.0 || ry <= 0.0 {
                return false;
            }
            let cx = rect.x + rx;
            let cy = rect.y + ry;
            let nx = (x - cx) / rx;
            let ny = (y - cy) / ry;
            nx * nx + ny * ny <= 1.0
        }
        ClipPathKind::Polygon => point_inside_clip_polygon(node, x, y, font_px),
        ClipPathKind::Path => {
            let Some((path, rule)) = node
                .style
                .rare
                .as_ref()
                .and_then(|rare| rare.clip_path_data.as_ref())
            else {
                return false;
            };
            let local_x = x - b.x;
            let local_y = y - b.y;
            let bounds = path.bounds();
            if local_x < bounds.x()
                || local_x > bounds.right()
                || local_y < bounds.y()
                || local_y > bounds.bottom()
            {
                return false;
            }
            let Some(mut mask) = tiny_skia::Mask::new(1, 1) else {
                return false;
            };
            mask.fill_path(
                path.as_ref(),
                *rule,
                false,
                tiny_skia::Transform::from_translate(0.5 - local_x, 0.5 - local_y),
            );
            mask.data()[0] != 0
        }
    }
}

fn point_inside_rounded_clip_box(b: Rect, rx: [f32; 4], ry: [f32; 4], x: f32, y: f32) -> bool {
    if x < b.x || x >= b.x + b.w || y < b.y || y >= b.y + b.h {
        return false;
    }
    for (cx, cy, corner) in [
        (b.x + rx[0], b.y + ry[0], 0),
        (b.x + b.w - rx[1], b.y + ry[1], 1),
        (b.x + b.w - rx[2], b.y + b.h - ry[2], 2),
        (b.x + rx[3], b.y + b.h - ry[3], 3),
    ] {
        let in_corner = match corner {
            0 => x < cx && y < cy,
            1 => x >= cx && y < cy,
            2 => x >= cx && y >= cy,
            _ => x < cx && y >= cy,
        };
        if in_corner && rx[corner] > 0.0 && ry[corner] > 0.0 {
            let dx = (x - cx) / rx[corner];
            let dy = (y - cy) / ry[corner];
            return dx * dx + dy * dy <= 1.0;
        }
    }
    true
}

fn point_inside_clip_polygon(node: &WebCore, x: f32, y: f32, font_px: f32) -> bool {
    let b = node.style.clip_path.reference_rect(&node.layout);
    let points = &node.style.clip_path.points;
    if points.len() < 3 {
        return false;
    }

    let root_font_px = crate::types::ComputedStyle::INITIAL_FONT_SIZE_PX;
    let rounded = node.style.clip_path.polygon_round.as_ref().map(|_| {
        node.style
            .clip_path
            .polygon_outline(b, font_px, root_font_px)
    });
    let count = rounded.as_ref().map_or(points.len(), Vec::len);
    let coordinate = |index: usize| {
        if let Some(outline) = rounded.as_ref() {
            (outline[index].0 - b.x, outline[index].1 - b.y)
        } else {
            (
                points[index].0.resolve(font_px, b.w, root_font_px),
                points[index].1.resolve(font_px, b.h, root_font_px),
            )
        }
    };

    let px = x - b.x;
    let py = y - b.y;
    let mut winding = 0i32;
    let mut prev = count - 1;
    for i in 0..count {
        let (xi, yi) = coordinate(i);
        let (xj, yj) = coordinate(prev);
        if (yi > py) != (yj > py) && (yj - yi).abs() > f32::EPSILON {
            let edge_x = (xj - xi) * (py - yi) / (yj - yi) + xi;
            if px < edge_x {
                winding += if yi > yj { 1 } else { -1 };
            }
        }
        prev = i;
    }
    if node.style.clip_path.polygon_even_odd {
        winding % 2 != 0
    } else {
        winding != 0
    }
}

fn snap_to_line(lines: &[LayoutLine], y: f32) -> &LayoutLine {
    if lines.is_empty() {
        panic!("snap_to_line called with empty lines");
    }

    let mut lo = 0usize;
    let mut hi = lines.len() - 1;

    while lo <= hi {
        let mid = (lo + hi) / 2;
        let l = &lines[mid];

        if y < l.y {
            if mid == 0 {
                return &lines[0];
            }
            hi = mid - 1;
        } else if y >= l.y + l.height {
            lo = mid + 1;
        } else {
            return l;
        }
    }

    // Snap to the closest line if we're between lines
    if lo >= lines.len() {
        return lines.last().unwrap();
    }
    &lines[lo]
}

// ─── Public API ───────────────────────────────────────────────────────────────

/// Map a document-space (x, y) point to the box and byte-offset it hits.
///
/// The point is relative to the document origin (top-left of viewport content),
/// before any scroll offset is applied — i.e. `(mouse_x + scroll_x, mouse_y + scroll_y)`.
pub fn point_to_hit(root: &WebCore, doc_pt: (f32, f32), button: u8) -> Option<HitResult> {
    point_to_hit_scrolled(root, doc_pt, (0.0, 0.0), button)
}

pub fn point_to_hit_scrolled(
    root: &WebCore,
    doc_pt: (f32, f32),
    scroll: (f32, f32),
    button: u8,
) -> Option<HitResult> {
    point_to_hit_scrolled_with_context(root, doc_pt, scroll, button, None)
}

pub(crate) fn point_to_hit_scrolled_with_context(
    root: &WebCore,
    doc_pt: (f32, f32),
    scroll: (f32, f32),
    button: u8,
    context: Option<&HitTestContext>,
) -> Option<HitResult> {
    // Coordinates are absolute — pass directly (root.layout.content_rect is always 0,0).
    // The root's OWN transform has no parent to undo it, so it is undone here.
    let viewport_pt = (doc_pt.0 - scroll.0, doc_pt.1 - scroll.1);
    hit_test_impl(
        root,
        to_local_with_context(root, doc_pt, context),
        viewport_pt,
        button,
        context,
        HitPurpose::Text,
    )
}

/// Resolve pointer identity in the same clipped/transformed traversal as text
/// hits, before anonymous text offsets are translated to their DOM owner.
pub(crate) fn pointer_target_scrolled_with_context(
    root: &WebCore,
    doc_pt: (f32, f32),
    scroll: (f32, f32),
    button: u8,
    context: Option<&HitTestContext>,
) -> Option<u32> {
    let viewport_pt = (doc_pt.0 - scroll.0, doc_pt.1 - scroll.1);
    hit_test_impl(root, to_local_with_context(root, doc_pt, context), viewport_pt,
        button, context, HitPurpose::Pointer).map(|hit| hit.node_id)
}

/// Map a (node_id, local_byte_offset) back to a document-space (x, y) point
/// for caret or selection-anchor rendering.
///
/// Pass `scroll_x = 0, scroll_y = 0` to get absolute document coordinates.
pub fn offset_to_point(
    root: &WebCore,
    target_id: u32,
    local_offset: usize,
    scroll_x: f32,
    scroll_y: f32,
) -> Option<(f32, f32)> {
    let (owner, offset) = caret_layout_owner(root, target_id, local_offset)?;
    let flat = collect_flat_text(owner);
    Some(caret_point_in_box(&flat, &owner.layout.inline_runs, &owner.layout, offset, scroll_x, scroll_y))
}

pub(crate) fn caret_layout_owner(
    node: &WebCore,
    target_id: u32,
    local_offset: usize,
) -> Option<(&WebCore, usize)> {
    if node.node_id == target_id {
        return Some((node, local_offset));
    }

    // If this box is a block container with inline content (has line_cache),
    // check whether the target is an inline descendant laid out here.
    if !node.layout.line_cache.is_empty() {
        let mut acc: usize = 0;
        if let Some(abs_off) = inline_offset_of_by_id(node, target_id, local_offset, &mut acc, true) {
            return Some((node, abs_off));
        }
    }

    for child in node.effective_children() {
        if let Some(owner) = caret_layout_owner(child, target_id, local_offset) {
            return Some(owner);
        }
    }
    None
}

/// Like inline_offset_of but matches by node_id instead of pointer.
fn inline_offset_of_by_id(
    node: &WebCore,
    target_id: u32,
    local_offset: usize,
    acc: &mut usize,
    root: bool,
) -> Option<usize> {
    if !root && !node.is_text_node() && (matches!(node.used_display(), Display::InlineBlock | Display::InlineFlex | Display::InlineGrid)
        || node.is_atomic_inline_replaced()
        || node.style.is_block_level() && node.tag != "anonymous-block"
        || node.style.float != Float::None
        || matches!(node.style.position, Position::Absolute | Position::Fixed)) {
        return None;
    }
    if matches!(node.used_display(), Display::None) {
        return None;
    }
    if node.node_id == target_id {
        return Some(*acc + local_offset);
    }
    if node.is_text_node() {
        *acc += node.text.len();
        return None;
    }
    if !node.text.is_empty() {
        *acc += node.text.len();
    }
    for child in node.effective_children() {
        if let Some(r) = inline_offset_of_by_id(child, target_id, local_offset, acc, false) {
            return Some(r);
        }
    }
    None
}

/// Preserve the editor's downstream choice at a shared forced-break boundary.
/// Both point lookup and painting must choose the same retained line.
pub(crate) fn caret_line_for_offset(lines: &[LayoutLine], offset: usize) -> Option<&LayoutLine> {
    let mut found = None;
    for line in lines {
        if offset >= line.text_start && offset <= line.text_start + line.text_length {
            found = Some(line);
            if offset == line.text_start { break; }
        }
    }
    found.or_else(|| lines.last())
}

fn caret_point_in_box(
    flat: &str,
    runs: &[InlineRun],
    layout: &LayoutBox,
    local_offset: usize,
    scroll_x: f32,
    scroll_y: f32,
) -> (f32, f32) {
    if let Some(line) = caret_line_for_offset(&layout.line_cache, local_offset) {
        let cx = get_caret_x(flat, runs, line, local_offset);
        let (x, y) = layout.caret_segment(line, cx, line.height)[0];
        return (x - scroll_x, y - scroll_y);
    }
    (0.0, 0.0)
}

/// Find the deepest box at a document-space point. Returns node_id.
pub fn hit_test_box_at(root: &WebCore, doc_pt: (f32, f32), button: u8) -> u32 {
    hit_test_box_at_scrolled(root, doc_pt, (0.0, 0.0), button)
}

pub fn hit_test_box_at_scrolled(
    root: &WebCore,
    doc_pt: (f32, f32),
    scroll: (f32, f32),
    button: u8,
) -> u32 {
    hit_test_box_at_scrolled_with_context(root, doc_pt, scroll, button, None)
}

fn hit_test_box_at_scrolled_with_context(
    root: &WebCore,
    doc_pt: (f32, f32),
    scroll: (f32, f32),
    button: u8,
    context: Option<&HitTestContext>,
) -> u32 {
    let viewport_pt = (doc_pt.0 - scroll.0, doc_pt.1 - scroll.1);
    deepest_box_at(
        root,
        to_local_with_context(root, doc_pt, context),
        viewport_pt,
        button,
        context,
    )
    .unwrap_or(root.node_id)
}

fn deepest_box_at(
    node: &WebCore,
    pt: (f32, f32),
    viewport_pt: (f32, f32),
    _button: u8,
    context: Option<&HitTestContext>,
) -> Option<u32> {
    if !pt.0.is_finite() || !pt.1.is_finite() || !subtree_visible_for_hit(node) {
        return None;
    }
    if node.attributes.contains_key("inert") {
        return None;
    }
    if !point_inside_clip_path(node, pt.0, pt.1) {
        return None;
    }
    // ⛔ The SECOND tree walker — `hit_test_impl` above is not the only road
    // in, and a guard on one of them is invisible to every test that drives
    // the other. The check is per-CHILD in the loop below rather than here:
    // this function's only caller answers `unwrap_or(root.node_id)`, so a
    // guard at this point cannot change what an inert root returns.
    let (px, py) = (
        pt.0 + node.layout.scroll_left,
        pt.1 + node.layout.scroll_top,
    );
    if children_clipped_at(node, pt.0, pt.1, context) {
        return None;
    }
    let mut z_descendants = Vec::new();
    for child in node.effective_children() {
        if context.is_some_and(|context| !context.has_deferred_subtree(child)) {
            continue;
        }
        let child_pt = child_hit_point(child, (px, py), viewport_pt, context);
        collect_deferred_z_descendants_for_hit(
            child,
            child_pt,
            viewport_pt,
            &mut z_descendants,
            context,
        );
    }
    z_descendants.retain(|(child, _)| {
        is_hit_renderable(child) && stacking_order_level(child) >= 0
    });
    z_descendants.sort_by_key(|(child, _)| z_order_key(child));
    for (child, child_pt) in z_descendants.into_iter().rev() {
        if is_non_atomic_inline_box(child) {
            continue;
        }
        let b = &child.layout.border_rect;
        let in_border = child_pt.0 >= b.x
            && child_pt.0 < b.x + b.w
            && child_pt.1 >= b.y
            && child_pt.1 < b.y + b.h;
        if let Some(r) = deepest_box_at(child, child_pt, viewport_pt, _button, context) {
            return Some(r);
        }
        if in_border
            && accepts_pointer_events(child)
            && point_inside_clip_path(child, child_pt.0, child_pt.1)
        {
            return Some(child.node_id);
        }
    }
    for child in node.children.iter().rev() {
        // ⛔ Skipped HERE, not by the recursive call: each of these loops falls
        // back to `return Some(child.node_id)` when the recursion finds nothing
        // deeper, so a child that refused the hit would be returned anyway.
        if child.attributes.contains_key("inert") {
            continue;
        }
        if is_hit_stacking_order_candidate(child, context) || !subtree_visible_for_hit(child) {
            continue;
        }
        if is_non_atomic_inline_box(child) {
            continue;
        }
        // The second walker needs the same mapping — see `to_local`.
        let (cx, cy) = child_hit_point(child, (px, py), viewport_pt, context);
        let m = &child.layout.margin_rect;
        let in_margin = cx >= m.x && cx < m.x + m.w && cy >= m.y && cy < m.y + m.h;
        if in_margin || point_in_children_clip_area(child, cx, cy, context)
            || context.is_none_or(|context| context.has_inline_overflow_subtree(child))
        {
            if let Some(r) = deepest_box_at(child, (cx, cy), viewport_pt, _button, context) {
                return Some(r);
            }
            if in_margin && accepts_pointer_events(child) && point_inside_clip_path(child, cx, cy) {
                return Some(child.node_id);
            }
        }
    }
    if accepts_pointer_events(node)
        && !node.layout.line_cache.is_empty()
    {
        if let Some(target) = inline_hit_target(node, (px, py), viewport_pt, _button, context) {
            return Some(target);
        }
    }
    None
}

/// Find a link URL at a document-space point, if any.
pub fn hit_test_link(root: &WebCore, doc_pt: (f32, f32), button: u8) -> Option<String> {
    hit_test_link_scrolled(root, doc_pt, (0.0, 0.0), button)
}

pub fn hit_test_link_scrolled(
    root: &WebCore,
    doc_pt: (f32, f32),
    scroll: (f32, f32),
    button: u8,
) -> Option<String> {
    hit_test_link_scrolled_with_context(root, doc_pt, scroll, button, None)
}

pub(crate) fn hit_test_link_scrolled_with_context(
    root: &WebCore,
    doc_pt: (f32, f32),
    scroll: (f32, f32),
    button: u8,
    context: Option<&HitTestContext>,
) -> Option<String> {
    // Selection may snap blank space to nearby text; link activation must use
    // the same geometric pointer target as hover and event dispatch.
    let target = pointer_target_scrolled_with_context(root, doc_pt, scroll, button, context)?;
    link_for_pointer_target(root, target)
}

pub(crate) fn link_for_pointer_target(root: &WebCore, target_id: u32) -> Option<String> {
    fn walk<'a>(node: &'a WebCore, target_id: u32, inherited: Option<&'a str>) -> Option<Option<&'a str>> {
        let href = node.attributes.get("href").filter(|href| !href.is_empty())
            .map(|href| href.as_str()).or(inherited);
        if node.node_id == target_id {
            return Some(href);
        }
        for child in node.effective_children() {
            if let Some(found) = walk(child, target_id, href) {
                return Some(found);
            }
        }
        None
    }
    if target_id == 0 { return None; }
    walk(root, target_id, None).flatten().map(str::to_owned)
}

#[cfg(test)]
mod sampled_transform_tests {
    use super::*;

    fn preparation_benchmark_document(html: &str) -> Document {
        let mut doc = crate::parse_html(html);
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        fonts.db_mut().set_sans_serif_family("Rune Cache Fixture");
        let mut engine = crate::layout::LayoutEngine::new();
        engine.font_system = Some(&mut fonts);
        engine.viewport_h = 240.0;
        engine.layout(&mut doc, 320.0);
        doc
    }

    fn preparation_pair(doc: &Document, point: (f32, f32), label: &str) -> (usize, usize, usize) {
        let start = std::time::Instant::now();
        let bounded = HitTestContext::with_vertical_bounds(doc, true);
        let bounded_prepare = start.elapsed();
        let start = std::time::Instant::now();
        let unbounded = HitTestContext::with_vertical_bounds(doc, false);
        let unbounded_prepare = start.elapsed();
        let start = std::time::Instant::now();
        let lazy = HitTestContext::for_document(doc);
        let lazy_prepare = start.elapsed();
        assert_eq!(bounded.deferred_subtrees, unbounded.deferred_subtrees);
        assert_eq!(bounded.inline_overflow_subtrees, unbounded.inline_overflow_subtrees);
        assert_eq!(bounded.transforms, unbounded.transforms);
        assert_eq!(bounded.viewport_overflow_body, unbounded.viewport_overflow_body);
        assert_eq!(bounded.deferred_subtrees, lazy.deferred_subtrees);
        assert_eq!(bounded.inline_overflow_subtrees, lazy.inline_overflow_subtrees);
        assert_eq!(bounded.transforms, lazy.transforms);
        assert_eq!(bounded.viewport_overflow_body, lazy.viewport_overflow_body);
        assert_eq!(bounded.preparation_counts.nodes, unbounded.preparation_counts.nodes);
        assert_eq!(bounded.preparation_counts.bounds, bounded.preparation_counts.nodes);
        assert_eq!(unbounded.preparation_counts, HitPreparationCounts {
            nodes: bounded.preparation_counts.nodes, ..HitPreparationCounts::default()
        });
        assert_eq!(lazy.preparation_counts, unbounded.preparation_counts);
        assert!(unbounded.pointer_vertical_bounds.borrow().is_empty());
        assert!(lazy.pointer_vertical_bounds.borrow().is_empty());
        let scroll = (doc.scroll_x, doc.scroll_y);
        let start = std::time::Instant::now();
        let expected = pointer_target_scrolled_with_context(&doc.root, point, scroll, 0, Some(&bounded));
        let bounded_traverse = start.elapsed();
        let start = std::time::Instant::now();
        let actual = pointer_target_scrolled_with_context(&doc.root, point, scroll, 0, Some(&unbounded));
        let unbounded_traverse = start.elapsed();
        assert_eq!(actual, expected, "{label}/{point:?}");
        let start = std::time::Instant::now();
        assert_eq!(pointer_target_scrolled_with_context(&doc.root, point, scroll, 0, Some(&lazy)),
            expected, "lazy/{label}/{point:?}");
        let lazy_traverse = start.elapsed();
        let bounded_visits = bounded.traversal_visits.get();
        let unbounded_visits = unbounded.traversal_visits.get();
        let bounded_total = bounded.preparation_counts.operations() + bounded_visits.0 + bounded_visits.1;
        let unbounded_total = unbounded.preparation_counts.operations() + unbounded_visits.0 + unbounded_visits.1;
        let lazy_visits = lazy.traversal_visits.get();
        let lazy_counts = lazy.lazy_bounds_counts.get();
        let lazy_total = lazy.preparation_counts.operations() + lazy_counts.operations()
            + lazy_visits.0 + lazy_visits.1;
        assert_eq!(lazy_visits, bounded_visits, "lazy must retain eager traversal pruning/{label}/{point:?}");
        eprintln!("hit-preparation {label} point={point:?} bounded={:?}+{bounded_visits:?} ops={bounded_total} prepare_us={} traverse_us={} unbounded={:?}+{unbounded_visits:?} ops={unbounded_total} prepare_us={} traverse_us={}",
            bounded.preparation_counts, bounded_prepare.as_micros(), bounded_traverse.as_micros(),
            unbounded.preparation_counts, unbounded_prepare.as_micros(), unbounded_traverse.as_micros());
        eprintln!("hit-preparation {label} lazy_prep={:?} lazy_bounds={lazy_counts:?}+{lazy_visits:?} ops={lazy_total} prepare_us={} traverse_us={} combined_us={}",
            lazy.preparation_counts, lazy_prepare.as_micros(), lazy_traverse.as_micros(),
            (lazy_prepare + lazy_traverse).as_micros());
        // Text snapping and fallback box selection must retain their separate
        // semantics. These oracle calls are not included in pointer work totals.
        for button in [0, 1, 2] {
            assert_eq!(hit_test_box_at_scrolled_with_context(&doc.root, point, scroll, button, Some(&bounded)),
                hit_test_box_at_scrolled_with_context(&doc.root, point, scroll, button, Some(&unbounded)), "box/{label}/{point:?}");
            assert_eq!(hit_pair(point_to_hit_scrolled_with_context(&doc.root, point, scroll, button, Some(&bounded))),
                hit_pair(point_to_hit_scrolled_with_context(&doc.root, point, scroll, button, Some(&unbounded))), "text/{label}/{point:?}");
            assert_eq!(hit_test_box_at_scrolled_with_context(&doc.root, point, scroll, button, Some(&bounded)),
                hit_test_box_at_scrolled_with_context(&doc.root, point, scroll, button, Some(&lazy)), "lazy-box/{label}/{point:?}");
            assert_eq!(hit_pair(point_to_hit_scrolled_with_context(&doc.root, point, scroll, button, Some(&bounded))),
                hit_pair(point_to_hit_scrolled_with_context(&doc.root, point, scroll, button, Some(&lazy))), "lazy-text/{label}/{point:?}");
        }
        (bounded_total, unbounded_total, lazy_total)
    }

    #[test]
    fn hit_preparation_optional_bounds_memoizes_only_queried_root_including_unknown() {
        let html = format!("<!doctype html><style>body{{margin:0}}section{{height:32px}}</style><body>{}",
            "<section><div><div><button>Target</button></div></div></section>".repeat(64));
        let mut doc = preparation_benchmark_document(&html);
        for unknown in [false, true] {
            if unknown {
                std::sync::Arc::make_mut(&mut doc.root.style).position = Position::Fixed;
            }
            let eager = HitTestContext::with_vertical_bounds(&doc, true);
            let lazy = HitTestContext::for_document(&doc);
            let y = doc.root.layout.border_rect.bottom() + 100.0;
            let expected = eager.pointer_outside_vertical_bounds(&doc.root, y);
            assert_eq!(expected, !unknown);
            assert_eq!(lazy.pointer_outside_vertical_bounds(&doc.root, y), expected);
            let counts = lazy.lazy_bounds_counts.get();
            assert_eq!(counts.insertions, 1);
            if unknown { assert_eq!(counts.nodes, 1); }
            else { assert!(counts.nodes > 64); }
            let root = &doc.root as *const WebCore;
            let memo = lazy.pointer_vertical_bounds.borrow();
            assert_eq!(memo.len(), 1);
            assert_eq!(memo[&root].is_none(), unknown);
            drop(memo);
            for _ in 0..3 {
                assert_eq!(lazy.pointer_outside_vertical_bounds(&doc.root, y), expected);
                assert_eq!(lazy.lazy_bounds_counts.get(), counts);
            }
        }
    }

    #[test]
    fn hit_preparation_optional_bounds_large_static_paired_operations() {
        let mut html = String::from("<!doctype html><style>body{margin:0;font:12px 'Rune Cache Fixture'}section{height:32px}button,input{width:50px;height:20px}a{display:inline-block;width:60px}</style><body>");
        for row in 0..4096 {
            html.push_str(&format!("<section id=r{row}><div><div><a href=/row{row}>Row</a><button>Go</button><input value=Text></div></div></section>"));
        }
        html.push_str("</body>");
        let doc = preparation_benchmark_document(&html);
        let mut totals = (0, 0, 0);
        for row in [0, 2048, 4095] {
            let id = doc.get_element_by_id(&format!("r{row}")).unwrap();
            let rect = doc.get_node(id).unwrap().layout.border_rect;
            for point in [(10.0, rect.y + 8.0), (75.0, rect.y + 8.0), (400.0, rect.y + 25.0)] {
                let counts = preparation_pair(&doc, point, "static");
                totals.0 += counts.0;
                totals.1 += counts.1;
                totals.2 += counts.2;
            }
        }
        for point in [(10.0, -100.0), (10.0, doc.root.layout.border_rect.bottom() + 100.0), (-100.0, 16.0)] {
            let counts = preparation_pair(&doc, point, "static-miss");
            totals.0 += counts.0;
            totals.1 += counts.1;
            totals.2 += counts.2;
        }
        let context = HitTestContext::with_vertical_bounds(&doc, true);
        assert!(context.preparation_counts.nodes > 4096);
        assert!(context.preparation_counts.rectangles > 4096 * 3);
        assert!(context.preparation_counts.lines > 0);
        assert!(context.preparation_counts.insertions > 4096);
        eprintln!("hit-preparation static twelve-sample combined logical operations bounded={} unbounded={} lazy={}", totals.0, totals.1, totals.2);
    }

    #[test]
    fn hit_preparation_optional_bounds_preserves_live_metadata_and_targets() {
        for display in ["block", "flex", "grid", "table"] {
            let mut doc = preparation_benchmark_document(&format!("<!doctype html><style>body{{margin:0;font:12px 'Rune Cache Fixture'}}section{{display:{display};height:100px}}#fixed{{position:fixed;left:220px;top:10px;width:40px;height:30px}}#sticky{{position:sticky;top:0}}#scroll{{height:40px;overflow:auto}}#escape{{position:absolute;left:20px;top:10px;z-index:2}}#transformed{{transform:translateX(15px)}}#float{{float:right}}span{{border:1px solid blue}}</style><body><section><div><a id=transformed href=/>Text <span>fragment</span></a><button id=sticky>Sticky</button></div></section><section id=scroll><div style='height:80px'></div><input value=Scrolled></section><section><div><a id=escape href=/>Escape</a></div><button id=fixed>Fixed</button><button id=float>Float</button><textarea dir=rtl>Text</textarea><span inert>Inert</span></section>"));
            let scroll = doc.get_element_by_id("scroll").unwrap();
            let transformed = doc.get_element_by_id("transformed").unwrap();
            for changed in [false, true] {
                doc.scroll_y = if changed { 120.0 } else { 0.0 };
                doc.get_box_by_id_mut(scroll).unwrap().layout.scroll_top = if changed { 70.0 } else { 0.0 };
                if changed {
                    doc.animation_overrides.insert(transformed, vec![("transform".into(), "translateX(25px)".into())]);
                }
                for y in [-20.0, 10.0, 50.0, 150.0, 320.0] {
                    for x in [10.0, 35.0, 225.0, 400.0] {
                        preparation_pair(&doc, (x, y), display);
                    }
                }
            }
        }
    }

    #[test]
    fn pointer_vertical_pruning_preserves_overflow_scroll_and_positioned_hits() {
        for display in ["block", "flex", "grid", "table"] {
            let mut doc = document(&format!("<style>body{{margin:0}}section{{display:{display};height:100px}}#overflow{{position:relative;top:-50px}}#fixed{{position:fixed;top:10px;left:220px}}#sticky{{position:sticky;top:0}}#scroll{{height:40px;overflow:auto}}</style><section><a href=/ id=overflow>Overflow</a></section><section><button id=sticky>Sticky</button></section><section id=scroll><div style='height:80px'></div><button>Scrolled</button></section><section><button id=fixed>Fixed</button></section>"));
            let scroll = doc.get_element_by_id("scroll").unwrap();
            doc.get_box_by_id_mut(scroll).unwrap().layout.scroll_top = 70.0;
            doc.scroll_y = 120.0;
            let bounded = HitTestContext::for_document(&doc);
            let original = HitTestContext::with_vertical_bounds(&doc, false);
            for y in [-20.0, 0.0, 10.0, 50.0, 120.0, 150.0, 220.0, 320.0, 500.0] {
                for x in [0.0, 10.0, 100.0, 225.0, 310.0] {
                    let point = (x, y);
                    assert_eq!(pointer_target_scrolled_with_context(&doc.root, point,
                        (0.0, doc.scroll_y), 0, Some(&bounded)),
                        pointer_target_scrolled_with_context(&doc.root, point,
                        (0.0, doc.scroll_y), 0, Some(&original)), "{display}/{point:?}");
                }
            }
        }
    }

    #[test]
    fn pointer_vertical_pruning_avoids_offscreen_descendant_visits() {
        let mut html = String::from("<style>body{margin:0}section{height:100px}button{display:block}</style><body>");
        for i in 0..100 {
            html.push_str(&format!("<section><div><div><button id=b{i}>Target</button></div></div></section>"));
        }
        html.push_str("</body>");
        let doc = document(&html);
        let bounded = HitTestContext::for_document(&doc);
        let original = HitTestContext::with_vertical_bounds(&doc, false);
        let point = (10.0, doc.root.layout.border_rect.bottom() + 100.0);
        let expected = pointer_target_scrolled_with_context(&doc.root, point,
            (0.0, 0.0), 0, Some(&original));
        assert_eq!(pointer_target_scrolled_with_context(&doc.root, point,
            (0.0, 0.0), 0, Some(&bounded)), expected);
        assert!(expected.is_none());
        assert!(bounded.traversal_visits.get().0 * 4 < original.traversal_visits.get().0,
            "bounded={:?}, original={:?}", bounded.traversal_visits.get(), original.traversal_visits.get());
    }

    #[test]
    fn immutable_hit_geometry_reuse_resolves_authored_transform_and_clip_once() {
        let doc = preparation_benchmark_document("<style>body{margin:0}#owner{width:100px;height:80px;\
            overflow:hidden;border-radius:12px;transform:translate(11px,7px) rotate(8deg);\
            transform-origin:25% 75%}</style><div id=owner><button>Text</button></div>");
        let id = doc.get_element_by_id("owner").unwrap();
        let node = doc.get_node(id).unwrap();
        let actual = HitTestContext::for_document(&doc);
        let reference = HitTestContext::for_document(&doc);
        reference.geometry_reuse_disabled.set(true);
        for point in [(20.0, 30.0), (50.0, 45.0), (80.0, 60.0)] {
            let a = to_local_with_context(node, point, Some(&actual));
            let b = to_local_with_context(node, point, Some(&reference));
            assert_eq!([a.0.to_bits(), a.1.to_bits()], [b.0.to_bits(), b.1.to_bits()]);
            assert_eq!(a, to_local(node, point));
            let center = node.layout.padding_rect;
            assert_eq!(point_in_children_clip_area(node, center.x + center.w / 2.0,
                center.y + center.h / 2.0, Some(&actual)),
                point_in_children_clip_area(node, center.x + center.w / 2.0,
                    center.y + center.h / 2.0, Some(&reference)));
        }
        assert_eq!(actual.geometry_resolutions.get(), [1, 1, 1]);
        assert_eq!(reference.geometry_resolutions.get(), [3, 3, 3]);
        assert_eq!(actual.geometry.borrow().len(), 1);
        assert_eq!(reference.geometry.borrow().capacity(), 0);
    }

    #[test]
    fn immutable_hit_geometry_reuse_static_untransformed_unclipped_nodes_allocate_nothing() {
        let doc = preparation_benchmark_document("<div id=owner>Static <span>text</span></div>");
        let node = doc.get_node(doc.get_element_by_id("owner").unwrap()).unwrap();
        let context = HitTestContext::for_document(&doc);
        for _ in 0..3 {
            assert_eq!(to_local_with_context(node, (10.0, 10.0), Some(&context)), (10.0, 10.0));
            assert!(children_clip_bounds(node, Some(&context)).is_none());
            assert!(!children_clipped_at(node, 10.0, 10.0, Some(&context)));
        }
        assert_eq!(context.geometry.borrow().capacity(), 0);
        assert_eq!(context.geometry_resolutions.get(), [0; 3]);
    }

    #[test]
    fn immutable_hit_geometry_reuse_matches_eager_pointer_text_box_nested_samples_and_dpr() {
        let html = "<!doctype html><style>body{margin:0;font:12px 'Rune Cache Fixture'}\
            #outer{width:140px;height:110px;overflow:hidden;border-radius:12px;\
            transform:translateX(18px) rotate(3deg);transform-origin:30% 70%}\
            #inner{height:65px;overflow:auto;transform:translateY(4px);border-radius:9px}\
            #fixed{position:fixed;left:220px;top:10px;transform:rotate(5deg)}\
            #host{display:block;height:70px;overflow:clip;border-radius:6px;transform:translateX(2px)}\
            #shape{clip-path:inset(0 round 8px);overflow:hidden;height:25px}\
            </style><div id=outer><div id=inner><a href=/ style='display:block;height:50px'>Nested text</a>\
            <button style='height:60px'>Scroll target</button></div><div id=shape>Clip path</div></div>\
            <x-host id=host><template shadowrootmode=open><style>section{transform:translateX(3px);overflow:hidden;\
            border-radius:5px;height:60px}</style><section><slot name=content></slot>\
            <button>Shadow button</button></section></template><span slot=content>Assigned slot</span></x-host>\
            <button id=fixed>Fixed</button><div style='height:600px'>Tail</div>";
        for scale in [1.0, 2.0] {
            let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
            let mut engine = crate::layout::LayoutEngine::new();
            engine.font_system = Some(&mut fonts);
            engine.scale = scale;
            engine.viewport_h = 240.0;
            let mut doc = crate::parse_html(html);
            engine.layout(&mut doc, 320.0);
            let host = doc.get_element_by_id("host").unwrap();
            assert!(doc.get_node(host).unwrap().shadow_root.is_some());
            let outer = doc.get_element_by_id("outer").unwrap();
            let inner = doc.get_element_by_id("inner").unwrap();
            for sampled in [false, true] {
                for scroll in [0.0, 35.0] {
                    doc.scroll_y = scroll;
                    doc.get_box_by_id_mut(inner).unwrap().layout.scroll_top = scroll;
                    if sampled {
                        doc.animation_overrides.insert(outer, vec![("transform".into(), "translateX(25px) rotate(7deg)".into())]);
                        doc.animation_overrides.insert(inner, vec![("transform".into(), "translateY(8px)".into())]);
                    } else { doc.animation_overrides.clear(); }
                    let actual = HitTestContext::for_document(&doc);
                    let reference = HitTestContext::for_document(&doc);
                    reference.geometry_reuse_disabled.set(true);
                    actual.hit_memo_disabled.set(true);
                    reference.hit_memo_disabled.set(true);
                    for y in [-5.0, 10.0, 35.0, 60.0, 100.0, 150.0, 220.0] {
                        for x in [0.0, 10.0, 30.0, 60.0, 130.0, 225.0, 400.0] {
                            for button in [0, 1, 2] {
                                let point = (x, y);
                                let offset = (doc.scroll_x, doc.scroll_y);
                                assert_eq!(pointer_target_scrolled_with_context(&doc.root, point, offset, button, Some(&actual)),
                                    pointer_target_scrolled_with_context(&doc.root, point, offset, button, Some(&reference)),
                                    "pointer DPR={scale} sampled={sampled} scroll={scroll}/{point:?}");
                                assert_eq!(hit_pair(point_to_hit_scrolled_with_context(&doc.root, point, offset, button, Some(&actual))),
                                    hit_pair(point_to_hit_scrolled_with_context(&doc.root, point, offset, button, Some(&reference))), "text/{point:?}");
                                assert_eq!(hit_test_box_at_scrolled_with_context(&doc.root, point, offset, button, Some(&actual)),
                                    hit_test_box_at_scrolled_with_context(&doc.root, point, offset, button, Some(&reference)), "box/{point:?}");
                            }
                        }
                    }
                    let a = actual.geometry_resolutions.get();
                    let b = reference.geometry_resolutions.get();
                    assert!(a[0] > 0 && a[0] < b[0], "authored matrix resolutions {a:?}/{b:?}");
                    assert!(a[1] > 0 && a[1] < b[1], "clip resolutions {a:?}/{b:?}");
                    assert!(actual.hit_memo.borrow().is_empty() && reference.hit_memo.borrow().is_empty(),
                        "work reduction must not come from cached targets");
                }
            }
        }
    }

    #[test]
    fn immutable_hit_geometry_reuse_is_pointer_authenticated_bounded_and_sample_fresh() {
        let mut doc = crate::parse_html("");
        doc.root.children = (0..HIT_GEOMETRY_LIMIT + 2).map(|index| {
            let mut node = WebCore::new("div");
            node.node_id = 0;
            let style = std::sync::Arc::make_mut(&mut node.style);
            style.display = Display::Block;
            crate::css::apply_property(style, "transform", &format!("translateX({index}px)"));
            node.layout.border_rect = Rect::new(0.0, 0.0, 20.0, 20.0);
            node
        }).collect();
        {
            let context = HitTestContext::for_document(&doc);
            for node in &doc.root.children {
                assert_eq!(to_local_with_context(node, (10.0, 10.0), Some(&context)), to_local(node, (10.0, 10.0)));
            }
            assert_eq!(context.geometry.borrow().len(), HIT_GEOMETRY_LIMIT);
            let last = doc.root.children.last().unwrap();
            let before = context.geometry_resolutions.get()[0];
            to_local_with_context(last, (10.0, 10.0), Some(&context));
            assert_eq!(context.geometry_resolutions.get()[0], before + 1, "capacity overflow stays canonical");
        }
        let node = &mut doc.root.children[0];
        crate::css::apply_property(std::sync::Arc::make_mut(&mut node.style), "transform", "translateX(30px)");
        let context = HitTestContext::for_document(&doc);
        assert_eq!(context.geometry.borrow().capacity(), 0);
        assert_eq!(to_local_with_context(&doc.root.children[0], (10.0, 10.0), Some(&context)), (-20.0, 10.0));
    }

    fn overflowing_bounds_chain(depth: usize) -> Document {
        let mut node = WebCore::new("button");
        node.node_id = depth as u32 + 2;
        std::sync::Arc::make_mut(&mut node.style).display = Display::Block;
        node.layout.border_rect = Rect::new(0.0, 100.0, 20.0, 20.0);
        for id in (1..=depth).rev() {
            let mut parent = WebCore::new("div");
            parent.node_id = id as u32;
            std::sync::Arc::make_mut(&mut parent.style).display = Display::Block;
            parent.layout.border_rect = Rect::new(0.0, 0.0, 20.0, 1.0);
            parent.children.push(node);
            node = parent;
        }
        let mut doc = crate::parse_html("");
        doc.root = node;
        doc
    }

    #[test]
    fn completed_lazy_bounds_reuse_reduces_overlapping_aggregate_visits() {
        let doc = overflowing_bounds_chain(32);
        let actual = HitTestContext::for_document(&doc);
        let reference = HitTestContext::for_document(&doc);
        reference.completed_bounds_reuse_disabled.set(true);
        let mut node = &doc.root;
        loop {
            assert_eq!(actual.pointer_outside_vertical_bounds(node, 110.0),
                reference.pointer_outside_vertical_bounds(node, 110.0));
            assert!(!actual.pointer_outside_vertical_bounds(node, 110.0));
            let Some(child) = node.effective_children().first() else { break; };
            node = child;
        }
        assert_eq!(actual.lazy_bounds_counts.get().nodes, 33);
        assert!(reference.lazy_bounds_counts.get().nodes > actual.lazy_bounds_counts.get().nodes * 8);
        assert!(actual.lazy_bounds_counts.get().operations() < reference.lazy_bounds_counts.get().operations());
        assert_eq!(actual.pointer_vertical_bounds.borrow().len(), 33);
        assert_eq!(actual.lazy_bounds_counts.get().completed_staged, 32);
    }

    #[test]
    fn completed_lazy_bounds_reuse_keeps_successful_rejection_root_only_and_bounds_staging() {
        let mut doc = overflowing_bounds_chain(1);
        let child = doc.root.children.pop().unwrap();
        doc.root.children = (0..COMPLETED_LAZY_BOUNDS_LIMIT + 16).map(|_| child.clone()).collect();
        let rejected = HitTestContext::for_document(&doc);
        assert!(rejected.pointer_outside_vertical_bounds(&doc.root, 1000.0));
        assert_eq!(rejected.pointer_vertical_bounds.borrow().len(), 1);
        assert_eq!(rejected.lazy_bounds_counts.get().insertions, 1);
        assert_eq!(rejected.lazy_bounds_counts.get().completed_staged, 0);
        let retained = HitTestContext::for_document(&doc);
        assert!(!retained.pointer_outside_vertical_bounds(&doc.root, 110.0));
        assert_eq!(retained.pointer_vertical_bounds.borrow().len(), COMPLETED_LAZY_BOUNDS_LIMIT);
        assert_eq!(retained.lazy_bounds_counts.get().completed_staged, COMPLETED_LAZY_BOUNDS_LIMIT);
        let reference = HitTestContext::for_document(&doc);
        reference.completed_bounds_reuse_disabled.set(true);
        assert_eq!(retained.pointer_outside_vertical_bounds(&doc.root, 110.0),
            reference.pointer_outside_vertical_bounds(&doc.root, 110.0));
    }

    #[test]
    fn completed_lazy_bounds_reuse_preserves_unknown_exclusions() {
        for exclusion in ["fixed", "sticky", "transform", "animation", "scroll"] {
            let mut doc = overflowing_bounds_chain(8);
            match exclusion {
                "fixed" => std::sync::Arc::make_mut(&mut doc.root.style).position = Position::Fixed,
                "sticky" => std::sync::Arc::make_mut(&mut doc.root.style).position = Position::Sticky,
                "transform" => crate::css::apply_property(std::sync::Arc::make_mut(&mut doc.root.style),
                    "transform", "translateY(20px)"),
                "animation" => {
                    doc.animation_overrides.insert(doc.root.node_id,
                        vec![("transform".into(), "translateY(20px)".into())]);
                }
                _ => doc.root.layout.scroll_top = 1.0,
            }
            let actual = HitTestContext::for_document(&doc);
            let reference = HitTestContext::for_document(&doc);
            reference.completed_bounds_reuse_disabled.set(true);
            assert_eq!(actual.pointer_outside_vertical_bounds(&doc.root, 1000.0),
                reference.pointer_outside_vertical_bounds(&doc.root, 1000.0), "{exclusion}");
            assert_eq!(actual.pointer_vertical_bounds.borrow().len(), 1);
            assert!(actual.pointer_vertical_bounds.borrow()[&(&doc.root as *const WebCore)].is_none());
            assert_eq!(actual.lazy_bounds_counts.get().nodes, 1);
            assert_eq!(actual.lazy_bounds_counts.get().completed_staged, 0);
        }
    }

    #[test]
    fn completed_lazy_bounds_reuse_matches_old_pointer_text_box_modal_shadow_scroll_oracles() {
        let html = "<!doctype html><style>body{margin:0;font:12px 'Rune Cache Fixture'}\
            section{height:55px}#scroll{height:35px;overflow:auto}#transform{transform:translateX(15px)}\
            #fixed{position:fixed;left:220px;top:10px}#sticky{position:sticky;top:0}\
            #host{display:block;height:60px}dialog{position:fixed;left:10px;top:20px;width:120px;height:90px}\
            </style><section><div><a id=transform href=/>Text <span>fragment</span></a></div></section>\
            <section id=scroll><div style='height:90px'></div><button>Scrolled</button></section>\
            <section><button id=sticky>Sticky</button><button id=fixed>Fixed</button><span inert>Inert</span></section>\
            <x-host id=host><template shadowrootmode=open><div style='height:10px'>\
            <slot name=content></slot><button style='position:relative;top:20px'>Shadow</button></div></template>\
            <a href=/slot slot=content>Assigned slot</a><button>Unassigned</button></x-host>\
            <dialog id=modal><button>Modal</button><span inert>Modal inert</span></dialog>\
            <div style='height:600px'>Tail</div>";
        let mut doc = preparation_benchmark_document(html);
        let host = doc.get_element_by_id("host").unwrap();
        assert!(doc.get_node(host).unwrap().shadow_root.is_some());
        let scroller = doc.get_element_by_id("scroll").unwrap();
        let transform = doc.get_element_by_id("transform").unwrap();
        let modal = doc.get_element_by_id("modal").unwrap();
        for modal_open in [false, true] {
            if modal_open {
                doc.show_dialog(modal, true);
                let mut engine = crate::layout::LayoutEngine::new();
                engine.layout(&mut doc, 320.0);
            }
            for changed in [false, true] {
                doc.scroll_y = if changed { 60.0 } else { 0.0 };
                doc.get_box_by_id_mut(scroller).unwrap().layout.scroll_top = if changed { 70.0 } else { 0.0 };
                if changed {
                    doc.animation_overrides.insert(transform, vec![("transform".into(), "translateX(25px)".into())]);
                } else { doc.animation_overrides.clear(); }
                let actual = HitTestContext::for_document(&doc);
                let reference = HitTestContext::for_document(&doc);
                reference.completed_bounds_reuse_disabled.set(true);
                for y in [-20.0, 10.0, 40.0, 80.0, 150.0, 220.0, 900.0] {
                    for x in [10.0, 35.0, 225.0, 400.0] {
                        for button in [0, 1, 2] {
                            let point = (x, y);
                            let scroll = (doc.scroll_x, doc.scroll_y);
                            let root = doc.pointer_root(point, button);
                            let pointer = |context: &HitTestContext| root.and_then(|root|
                                pointer_target_scrolled_with_context(root, point, scroll, button, Some(context)))
                                .filter(|id| !doc.is_inert(*id));
                            assert_eq!(pointer(&actual), pointer(&reference), "pointer modal={modal_open} changed={changed}/{point:?}");
                            assert_eq!(hit_pair(point_to_hit_scrolled_with_context(&doc.root, point, scroll, button, Some(&actual))),
                                hit_pair(point_to_hit_scrolled_with_context(&doc.root, point, scroll, button, Some(&reference))), "text/{point:?}");
                            assert_eq!(hit_test_box_at_scrolled_with_context(&doc.root, point, scroll, button, Some(&actual)),
                                hit_test_box_at_scrolled_with_context(&doc.root, point, scroll, button, Some(&reference)), "box/{point:?}");
                        }
                    }
                }
            }
        }
    }

    fn hit_pair(hit: Option<HitResult>) -> Option<(u32, usize)> {
        hit.map(|hit| (hit.node_id, hit.local_offset))
    }

    #[test]
    fn sample_hit_memo_matches_disabled_context_for_pointer_and_text() {
        let doc = document(r#"<style>
            body{margin:0}#scroll{width:140px;height:90px;overflow:auto}
            #wrap{position:relative;width:140px;height:300px}
            #link{position:absolute;left:10px;top:20px;transform:translateX(15px)}
            #fixed{position:fixed;left:180px;top:10px;width:40px;height:30px}
            </style><div id=scroll><div id=wrap>alpha <a id=link href='/'>beta</a>
            <div>gamma</div>delta<span inert>hidden hit</span></div></div>
            <button id=fixed>fixed</button>"#);
        let context = HitTestContext::for_document(&doc);
        for purpose in [HitPurpose::Pointer, HitPurpose::Text] {
            for button in [0, 1, 2] {
                for point in [(0.0, 0.0), (-0.0, 0.0), (30.0, 25.0),
                    (100.0, 50.0), (190.0, 20.0), (310.0, 190.0)]
                {
                    for viewport in [point, (point.0, point.1 - 40.0)] {
                        context.hit_memo_disabled.set(false);
                        let cached = hit_pair(hit_test_impl(&doc.root, point, viewport,
                            button, Some(&context), purpose));
                        context.hit_memo_disabled.set(true);
                        let expected = hit_pair(hit_test_impl(&doc.root, point, viewport,
                            button, Some(&context), purpose));
                        assert_eq!(cached, expected, "point={point:?}, viewport={viewport:?}, button={button}");
                        context.hit_memo_disabled.set(false);
                        assert_eq!(hit_pair(hit_test_impl(&doc.root, point, viewport,
                            button, Some(&context), purpose)), expected);
                    }
                }
            }
        }
        let key = |x: f32, purpose, button| HitMemoKey {
            node: &doc.root,
            doc_point: [x.to_bits(), 0.0_f32.to_bits()],
            viewport_point: [x.to_bits(), 0.0_f32.to_bits()],
            purpose, button,
        };
        let memo = context.hit_memo.borrow();
        assert!(memo.contains_key(&key(0.0, HitPurpose::Pointer, 0)));
        assert!(memo.contains_key(&key(-0.0, HitPurpose::Pointer, 0)));
        assert!(memo.contains_key(&key(0.0, HitPurpose::Text, 0)));
        assert!(memo.contains_key(&key(0.0, HitPurpose::Pointer, 1)));
    }

    #[test]
    fn sample_hit_memo_bounds_repeated_deep_negative_probes() {
        let mut doc = crate::parse_html("<body></body>");
        let depth = 12;
        let mut branch = WebCore::new("div");
        branch.node_id = 0;
        for id in 1..=depth {
            let mut parent = WebCore::new("div");
            parent.node_id = id;
            parent.children.push(branch);
            branch = parent;
        }
        fn prepare(node: &mut WebCore, position: Position) {
            let style = std::sync::Arc::make_mut(&mut node.style);
            style.display = Display::Block;
            style.position = position;
            style.z_index_is_auto = true;
            style.pointer_events = PointerEvents::None;
            node.layout.border_rect = Rect::new(0.0, 0.0, 100.0, 10.0);
            node.layout.margin_rect = Rect::new(0.0, 0.0, 100.0, 60.0);
            node.layout.box_fragments = vec![Rect::new(0.0, 40.0, 100.0, 20.0)];
            for child in &mut node.children { prepare(child, position); }
        }
        doc.root = branch;
        for position in [Position::Absolute, Position::Static] {
            prepare(&mut doc.root, position);
            let context = HitTestContext::for_document(&doc);
            let point = (20.0, 50.0);
            assert!(hit_test_impl(&doc.root, point, point, 0,
                Some(&context), HitPurpose::Pointer).is_none());
            let cached_visits = context.traversal_visits.get().0;
            assert_eq!(cached_visits, depth as usize + 1,
                "each distinct negative node/point probe executes once");
            assert_eq!(context.hit_memo.borrow().len(), cached_visits);
            context.hit_memo_disabled.set(true);
            context.traversal_visits.set((0, 0));
            assert!(hit_test_impl(&doc.root, point, point, 0,
                Some(&context), HitPurpose::Pointer).is_none());
            assert!(context.traversal_visits.get().0 > cached_visits * 4,
                "z or inline-overflow/margin passes must actually repeat negative probes");
        }
    }

    #[test]
    fn sample_hit_memo_is_fresh_after_scroll_changes() {
        let mut doc = document(r#"<style>body{margin:0}
            #scroll{width:100px;height:80px;overflow:hidden}
            #wrap{position:relative;height:300px}
            #target{position:absolute;top:100px;left:0;width:60px;height:30px}
            </style><div id=scroll><div id=wrap><button id=target>hit</button></div></div>"#);
        let scroll = doc.get_element_by_id("scroll").unwrap();
        let target = doc.get_element_by_id("target").unwrap();
        let point = (10.0, 20.0);
        {
            let context = HitTestContext::for_document(&doc);
            let before = pointer_target_scrolled_with_context(&doc.root, point,
                (0.0, 0.0), 0, Some(&context));
            assert_ne!(before, Some(target));
            assert!(!context.hit_memo.borrow().is_empty());
        }
        doc.find_webcore_mut(scroll).unwrap().layout.scroll_top = 100.0;
        let context = HitTestContext::for_document(&doc);
        assert!(context.hit_memo.borrow().is_empty());
        let after = pointer_target_scrolled_with_context(&doc.root, point,
            (0.0, 0.0), 0, Some(&context));
        context.hit_memo_disabled.set(true);
        assert_eq!(after, pointer_target_scrolled_with_context(&doc.root, point,
            (0.0, 0.0), 0, Some(&context)));
        assert_eq!(after, Some(target));
    }

    #[test]
    fn deferred_preparation_ignores_hidden_branches_without_conflating_anonymous_boxes() {
        let mut doc = crate::parse_html("<body></body>");
        let mut hidden = WebCore::new("anonymous-block");
        hidden.node_id = 0;
        std::sync::Arc::make_mut(&mut hidden.style).display = Display::None;
        let mut hidden_candidate = WebCore::new("a");
        std::sync::Arc::make_mut(&mut hidden_candidate.style).position = Position::Absolute;
        hidden.children.push(hidden_candidate);
        let mut visible = WebCore::new("anonymous-block");
        visible.node_id = 0;
        let mut visible_candidate = WebCore::new("a");
        std::sync::Arc::make_mut(&mut visible_candidate.style).float = Float::Left;
        visible.children.push(visible_candidate);
        doc.root.children = vec![hidden, visible];
        let context = HitTestContext::for_document(&doc);
        assert!(!context.has_deferred_subtree(&doc.root.children[0]));
        assert!(!context.has_deferred_subtree(&doc.root.children[0].children[0]));
        assert!(context.has_deferred_subtree(&doc.root.children[1]));
        assert!(context.has_deferred_subtree(&doc.root.children[1].children[0]));
        assert!(context.has_deferred_subtree(&doc.root));
    }

    #[test]
    fn deferred_collection_prunes_before_mapping_unrelated_sticky_children() {
        let mut doc = crate::parse_html("<body></body>");
        let mut sticky = WebCore::new("div");
        sticky.node_id = 42;
        std::sync::Arc::make_mut(&mut sticky.style).position = Position::Sticky;
        std::sync::Arc::make_mut(&mut sticky.style).display = Display::None;
        let mut candidate = WebCore::new("a");
        std::sync::Arc::make_mut(&mut candidate.style).position = Position::Absolute;
        doc.root.children = vec![sticky, candidate];
        let context = HitTestContext::for_document(&doc);
        let mut candidates = Vec::new();
        collect_deferred_z_descendants_for_hit(&doc.root, (0.0, 0.0), (0.0, 0.0),
            &mut candidates, Some(&context));
        assert_eq!(candidates.len(), 1);
        assert!(std::ptr::eq(candidates[0].0, &doc.root.children[1]));
        assert!(context.sticky_offsets.borrow().is_empty());
    }

    #[test]
    fn deferred_pruning_preserves_transformed_scroller_hits_in_both_walkers() {
        let mut doc = document(r#"<style>
            body{margin:0}#scroller{position:relative;width:100px;height:80px;
                overflow:hidden;transform:translate(20px,10px)}
            #wrapper{width:100px;height:200px}
            #target{position:absolute;left:10px;top:60px;width:40px;height:20px}
            #float{float:left;width:30px;height:20px}
            </style><div id=scroller><div id=wrapper><button id=target>Hit</button>
            <button id=float>Float</button></div></div>"#);
        let scroller = doc.get_element_by_id("scroller").unwrap();
        doc.find_webcore_mut(scroller).unwrap().layout.scroll_top = 40.0;
        let context = HitTestContext::for_document(&doc);
        for point in [(35.0, 35.0), (45.0, 45.0), (130.0, 35.0), (25.0, 15.0)] {
            assert_eq!(pointer_target_scrolled_with_context(&doc.root, point, (0.0, 0.0),
                0, Some(&context)), pointer_target_scrolled_with_context(&doc.root, point,
                (0.0, 0.0), 0, None), "pointer at {point:?}");
            assert_eq!(hit_test_box_at_scrolled_with_context(&doc.root, point, (0.0, 0.0),
                0, Some(&context)), hit_test_box_at_scrolled_with_context(&doc.root, point,
                (0.0, 0.0), 0, None), "box at {point:?}");
        }
        let target = doc.get_element_by_id("target").unwrap();
        assert_eq!(doc.pointer_hit((35.0, 35.0), 0), Some(target));
    }

    #[test]
    fn deferred_preparation_matches_legacy_postorder_and_live_style_changes() {
        let mut doc = crate::parse_html("<body></body>");
        for row in 0..128 {
            let mut wrapper = WebCore::new("anonymous-block");
            for column in 0..8 {
                let mut child = WebCore::new("div");
                let style = std::sync::Arc::make_mut(&mut child.style);
                if (row + column) % 11 == 0 { style.float = Float::Left; }
                if (row + column) % 17 == 0 { style.position = Position::Absolute; }
                wrapper.children.push(child);
            }
            doc.root.children.push(wrapper);
        }
        doc.root.children.push(WebCore::new("aside"));
        for changed in [false, true, false] {
            std::sync::Arc::make_mut(&mut doc.root.children.last_mut().unwrap().style)
                .float = if changed { Float::Right } else { Float::None };
            let mut expected = std::collections::HashSet::new();
            let mut pending = vec![(&doc.root, false)];
            while let Some((node, ready)) = pending.pop() {
                if !ready {
                    pending.push((node, true));
                    pending.extend(node.effective_children().iter().map(|child| (child, false)));
                } else if is_explicit_z_positioned(node)
                    || !matches!(node.style.float, Float::None)
                    || node.effective_children().iter()
                        .any(|child| expected.contains(&(child as *const WebCore)))
                {
                    expected.insert(node as *const WebCore);
                }
            }
            let context = HitTestContext::for_document(&doc);
            assert_eq!(context.deferred_subtrees, expected);
            assert_eq!(context.deferred_subtrees.contains(
                &(doc.root.children.last().unwrap() as *const WebCore)), changed);
        }
    }

    #[test]
    fn pointer_miss_prunes_static_nested_deferral_rescans() {
        for depth in [16usize, 32, 64] {
            let mut root = WebCore::new("div");
            for id in (1..=depth + 1).rev() {
                let mut parent = WebCore::new("div");
                parent.node_id = id as u32;
                std::sync::Arc::make_mut(&mut parent.style).display = Display::Block;
                let rect = Rect::new(0.0, 0.0, 100.0, 1.0);
                parent.layout.border_rect = rect;
                parent.layout.padding_rect = rect;
                parent.layout.content_rect = rect;
                parent.layout.margin_rect = rect;
                if id <= depth {
                    parent.children.push(root);
                }
                root = parent;
            }
            let mut doc = crate::parse_html("<body></body>");
            doc.root = root;
            let context = HitTestContext::with_vertical_bounds(&doc, false);
            // Isolate deferred-index pruning from the independent vertical bound.
            let result = pointer_target_scrolled_with_context(
                &doc.root, (50.0, 50.0), (0.0, 0.0), 0, Some(&context),
            );
            let (hits, deferred) = context.traversal_visits.get();
            assert_eq!(result, None);
            assert_eq!(hits, depth + 1);
            assert_eq!(deferred, 0);
            assert!(context.deferred_subtrees.is_empty());
            eprintln!("hit-test depth={depth} hit_visits={hits} deferral_visits={deferred}");
        }
    }

    #[test]
    fn deferred_index_preserves_escaping_candidates_and_anonymous_identity() {
        for floated in [false, true] {
            let mut root = WebCore::new("div");
            let mut wrapper = WebCore::new("anonymous-block");
            let mut candidate = WebCore::new("a");
            candidate.node_id = 42;
            candidate.layout.border_rect = Rect::new(120.0, 20.0, 50.0, 30.0);
            candidate.layout.content_rect = candidate.layout.border_rect;
            candidate.layout.padding_rect = candidate.layout.border_rect;
            let style = std::sync::Arc::make_mut(&mut candidate.style);
            style.display = Display::Block;
            if floated { style.float = Float::Left; } else { style.position = Position::Absolute; }
            wrapper.children.push(candidate);
            let mut static_sibling = WebCore::new("anonymous-block");
            std::sync::Arc::make_mut(&mut static_sibling.style).display = Display::Block;
            std::sync::Arc::make_mut(&mut wrapper.style).display = Display::Block;
            std::sync::Arc::make_mut(&mut root.style).display = Display::Block;
            root.children = vec![wrapper, static_sibling];
            let mut doc = crate::parse_html("<body></body>");
            doc.root = root;
            let context = HitTestContext::for_document(&doc);
            assert!(context.deferred_subtrees.contains(&(&doc.root.children[0] as *const WebCore)));
            assert!(!context.deferred_subtrees.contains(&(&doc.root.children[1] as *const WebCore)));
            for point in [(130.0, 25.0), (160.0, 45.0), (180.0, 80.0)] {
                let expected = pointer_target_scrolled_with_context(&doc.root, point, (0.0, 0.0), 0, None);
                let actual = pointer_target_scrolled_with_context(&doc.root, point, (0.0, 0.0), 0, Some(&context));
                assert_eq!(actual, expected, "float={floated}, point={point:?}");
                if point.1 < 50.0 { assert_eq!(actual, Some(42)); }
            }
        }
    }

    fn document(html: &str) -> Document {
        let mut doc = crate::parse_html(html);
        let mut engine = crate::layout::LayoutEngine::new();
        engine.viewport_h = 200.0;
        engine.layout(&mut doc, 320.0);
        doc
    }

    fn sample(doc: &mut Document, id: u32, value: &str) {
        doc.animation_overrides
            .insert(id, vec![("transform".into(), value.into())]);
    }

    fn target(doc: &Document, point: (f32, f32)) -> Option<u32> {
        doc.pointer_hit(point, 0)
    }

    #[test]
    fn inline_link_image_is_hit_above_its_anchors_font_box() {
        let doc = document("<body style='margin:0'><div style='font:14px/20px sans-serif'><a id=home href='/home'><span><img id=logo width=220 height=40 style='margin-top:5px'></span></a></div></body>");
        let image = doc.get_element_by_id("logo").unwrap();
        let rect = doc.get_node(image).unwrap().layout.border_rect;
        for y in [rect.y + 1.0, rect.y + rect.h / 2.0, rect.bottom() - 1.0] {
            let point = (rect.x + rect.w / 2.0, y);
            assert_eq!(doc.pointer_hit(point, 0), Some(image), "point: {point:?}");
            assert_eq!(hit_test_link(&doc.root, point, 0).as_deref(), Some("/home"));
        }
    }

    #[test]
    fn inline_link_image_hits_respect_clipping_and_pointer_overrides() {
        let doc = document("<body style='margin:0'><div style='height:20px;overflow:hidden'><a href='/home' style='pointer-events:none'><img id=logo width=100 height=40 style='pointer-events:auto'></a></div></body>");
        let image = doc.get_element_by_id("logo").unwrap();
        let rect = doc.get_node(image).unwrap().layout.border_rect;
        assert_eq!(doc.pointer_hit((rect.x + 10.0, rect.y + 10.0), 0), Some(image));
        assert_ne!(doc.pointer_hit((rect.x + 10.0, rect.y + 30.0), 0), Some(image));
    }

    #[test]
    fn inline_link_image_hit_uses_its_transform() {
        let doc = document("<body style='margin:0'><a href='/home'><img id=logo width=40 height=40 style='transform:translateX(80px)'></a></body>");
        let image = doc.get_element_by_id("logo").unwrap();
        let rect = doc.get_node(image).unwrap().layout.border_rect;
        assert_eq!(doc.pointer_hit((rect.x + 100.0, rect.y + 10.0), 0), Some(image));
        assert_ne!(doc.pointer_hit((rect.x + 20.0, rect.y + 10.0), 0), Some(image));
    }

    #[test]
    fn document_hits_sample_but_public_api_keeps_destination_transform() {
        let mut doc = document(
            "<style>body{margin:0}#card{position:absolute;left:20px;top:20px;width:40px;height:40px;transform:translateX(130px)}</style><button id=card></button>",
        );
        let id = doc.get_element_by_id("card").unwrap();
        sample(&mut doc, id, "translateX(65px)");
        assert_eq!(target(&doc, (100.0, 30.0)), Some(id));
        assert_ne!(target(&doc, (160.0, 30.0)), Some(id));
        assert_ne!(
            point_to_hit(&doc.root, (100.0, 30.0), 0).map(|hit| hit.node_id),
            Some(id)
        );
        assert_eq!(
            point_to_hit(&doc.root, (160.0, 30.0), 0).unwrap().node_id,
            id
        );
        assert_eq!(
            doc.get_node(id).unwrap().style.transform,
            "translateX(130px)"
        );
    }

    #[test]
    fn samples_use_document_viewport_and_root_font_not_document_height() {
        let mut doc = document(
            "<style>html{font-size:20px}body{margin:0}#card{position:absolute;left:20px;top:20px;width:20px;height:20px}#tall{height:900px}</style><button id=card></button><div id=tall></div>",
        );
        let id = doc.get_element_by_id("card").unwrap();
        assert!(doc.root.layout.border_rect.h > doc.viewport_h);
        sample(&mut doc, id, "translate(10vw, 10vh)");
        assert_eq!(target(&doc, (60.0, 45.0)), Some(id));
        assert_ne!(target(&doc, (60.0, 115.0)), Some(id));
        sample(&mut doc, id, "translateX(2rem)");
        assert_eq!(target(&doc, (75.0, 25.0)), Some(id));
        assert_ne!(target(&doc, (55.0, 25.0)), Some(id));
    }

    #[test]
    fn sampled_nested_transforms_keep_ancestor_scrollport_clip() {
        let mut doc = document(
            "<style>body{margin:0}#clip{position:absolute;left:20px;top:20px;width:100px;height:100px;overflow:hidden;transform:translateX(100px)}#child{position:absolute;left:80px;top:10px;width:40px;height:40px;transform:translateX(50px)}</style><div id=clip><button id=child></button></div>",
        );
        let parent = doc.get_element_by_id("clip").unwrap();
        let child = doc.get_element_by_id("child").unwrap();
        sample(&mut doc, parent, "translateX(50px)");
        sample(&mut doc, child, "translateX(10px)");
        assert_eq!(target(&doc, (165.0, 35.0)), Some(child));
        assert_ne!(target(&doc, (175.0, 35.0)), Some(child));
    }

    #[test]
    fn sampled_rotation_uses_shared_transform_origin() {
        let mut doc = document(
            "<style>body{margin:0}#card{position:absolute;left:20px;top:20px;width:100px;height:20px}</style><div id=card></div>",
        );
        let id = doc.get_element_by_id("card").unwrap();
        sample(&mut doc, id, "rotate(90deg)");
        assert_eq!(target(&doc, (70.0, 70.0)), Some(id));
        assert_ne!(target(&doc, (30.0, 30.0)), Some(id));
        assert_eq!(
            point_to_hit(&doc.root, (30.0, 30.0), 0).unwrap().node_id,
            id
        );
    }

    #[test]
    fn sample_establishes_stacking_boundary_when_base_transform_is_none() {
        let mut doc = document(
            "<style>body{margin:0}#parent{position:relative;width:100px;height:100px}#high{position:absolute;left:0;top:0;width:100px;height:100px;z-index:9}#cover{position:absolute;left:0;top:0;width:100px;height:100px;z-index:1}</style><div id=parent><button id=high></button></div><button id=cover></button>",
        );
        let parent = doc.get_element_by_id("parent").unwrap();
        let high = doc.get_element_by_id("high").unwrap();
        let cover = doc.get_element_by_id("cover").unwrap();
        assert_eq!(
            point_to_hit(&doc.root, (10.0, 10.0), 0).unwrap().node_id,
            high
        );
        sample(&mut doc, parent, "translateX(0px)");
        assert_eq!(target(&doc, (10.0, 10.0)), Some(cover));
    }

    #[test]
    fn sampled_top_layer_selection_and_link_fallback_share_context() {
        let mut doc = document(
            "<style>body{margin:0}#link{display:block;position:absolute;left:20px;top:20px;width:40px;height:40px;transform:translateX(130px)}#cover{position:absolute;left:0;top:0;width:320px;height:200px;z-index:9999}</style><a id=link href='/sample'></a><div id=cover></div>",
        );
        let id = doc.get_element_by_id("link").unwrap();
        doc.add_to_top_layer(id, crate::types::TopLayerKind::Popover);
        sample(&mut doc, id, "translateX(65px)");
        assert_eq!(doc.pointer_root((100.0, 30.0), 0).unwrap().node_id, id);
        assert_eq!(target(&doc, (100.0, 30.0)), Some(id));
        assert_eq!(
            doc.pointer_link((100.0, 30.0), 0).as_deref(),
            Some("/sample")
        );
        assert_ne!(target(&doc, (160.0, 30.0)), Some(id));
        assert_eq!(doc.pointer_link((160.0, 30.0), 0), None);
    }

    #[test]
    fn singular_sample_is_unhittable_without_mutating_base_style() {
        let mut doc = document(
            "<style>body{margin:0}#card{position:absolute;left:20px;top:20px;width:40px;height:40px}</style><button id=card></button>",
        );
        let id = doc.get_element_by_id("card").unwrap();
        sample(&mut doc, id, "scale(0)");
        assert_ne!(target(&doc, (30.0, 30.0)), Some(id));
        assert_eq!(
            point_to_hit(&doc.root, (30.0, 30.0), 0).unwrap().node_id,
            id
        );
    }
}

#[cfg(test)]
mod sticky_pointer_tests {
    use super::*;

    #[test]
    fn sticky_header_absolute_link_tracks_scroll_for_hover_and_activation() {
        let mut doc = crate::parse_html(
            "<style>body{margin:0}header{position:sticky;top:0;height:48px;z-index:10}a{position:absolute;left:20px;top:8px;width:120px;height:24px;display:block}.space{height:1800px}</style><header><a id=link href='/sticky'>News</a></header><div class=space></div>"
        );
        let mut engine = crate::layout::LayoutEngine::new();
        engine.viewport_h = 200.0;
        engine.layout(&mut doc, 400.0);
        let link = doc.get_element_by_id("link").unwrap();
        let navigations = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorded = navigations.clone();
        doc.on_navigate = Some(Box::new(move |url| {
            recorded.lock().unwrap().push(url.to_owned());
            true
        }));
        for (index, scroll) in [0.0, 200.0, 600.0, 0.0].into_iter().enumerate() {
            doc.scroll_y = scroll;
            let point = (50.0, 20.0 + scroll);
            assert_eq!(doc.pointer_link(point, 0).as_deref(), Some("/sticky"), "scroll={scroll}");
            doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
            assert_eq!(doc.query_selector_all("#link:hover"), vec![link], "scroll={scroll}");
            doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, point, 0);
            doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, point, 0);
            let recorded = navigations.lock().unwrap();
            assert_eq!(recorded.len(), index + 1, "scroll={scroll}");
            assert_eq!(recorded.last().map(String::as_str), Some("/sticky"));
        }
    }
}

#[cfg(test)]
mod overflow_clip_tests {
    use super::*;

    #[test]
    fn static_stacking_candidates_preserve_pointer_hover_link_and_warm_contexts() {
        for effect in ["transform:translateZ(0)", "opacity:.8", "filter:brightness(1)", "isolation:isolate"] {
            for unused_z in [-7, 7] {
                let html = format!("<style>body{{margin:0}}#host{{position:relative;width:200px;height:100px}}\
                    #overlay{{position:absolute;inset:0;background:red}}\
                    #card{{{effect};z-index:{unused_z};width:200px;height:100px}}\
                    #link{{display:block;position:relative;width:200px;height:100px;background:blue}}\
                    #inside{{position:absolute;left:20px;top:20px;width:40px;height:40px;z-index:99}}\
                    #negative{{position:absolute;left:80px;top:0;width:30px;height:30px;z-index:-2}}\
                    #positive{{position:absolute;left:35px;top:35px;width:20px;height:20px;z-index:2}}\
                    </style><div id=host><div id=overlay></div><div><div id=card>\
                    <a id=link href='/booking'><span id=inside></span></a></div></div>\
                    <div id=negative></div><div id=positive></div></div>");
                let mut doc = crate::parse_html(&html);
                let mut engine = crate::layout::LayoutEngine::new();
                engine.viewport_h = 160.0;
                for width in [240.0, 220.0, 240.0] {
                    engine.layout(&mut doc, width);
                    let link = doc.get_element_by_id("link").unwrap();
                    let inside = doc.get_element_by_id("inside").unwrap();
                    let positive = doc.get_element_by_id("positive").unwrap();
                    {
                        let context = HitTestContext::for_document(&doc);
                        let reference = HitTestContext::for_document(&doc);
                        reference.hit_memo_disabled.set(true);
                        reference.geometry_reuse_disabled.set(true);
                        for _ in 0..3 {
                            for (point, expected) in [((10.0, 10.0), link), ((25.0, 25.0), inside),
                                ((40.0, 40.0), positive), ((90.0, 15.0), link)]
                            {
                                let label = format!("{effect}, static z={unused_z}, width={width}, {point:?}");
                                for sample in [None, Some(&context), Some(&reference)] {
                                    assert_eq!(pointer_target_scrolled_with_context(
                                        &doc.root, point, (0.0, 0.0), 0, sample), Some(expected), "{label}");
                                }
                                assert_eq!(hit_test_box_at(&doc.root, point, 0), expected, "{label}");
                            }
                        }
                    }
                    assert_eq!(doc.pointer_link((10.0, 10.0), 0).as_deref(), Some("/booking"));
                    assert_eq!(doc.pointer_link((25.0, 25.0), 0).as_deref(), Some("/booking"));
                    assert_eq!(doc.pointer_link((40.0, 40.0), 0), None);
                    doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, (25.0, 25.0), 0);
                    assert_eq!(doc.query_selector_all("#link:hover"), vec![link]);
                    doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, (230.0, 140.0), 0);
                    assert!(doc.query_selector_all("#link:hover").is_empty());
                }
            }
        }
    }

    #[test]
    fn later_auto_positioned_content_wins_over_earlier_fixed_backdrop() {
        for position in ["relative", "sticky"] {
            let mut doc = crate::parse_html(&format!(
                "<style>body{{margin:0}}#backdrop{{position:fixed;width:100%;height:100%}}#content{{position:{position};width:200px;height:100px}}#control{{position:absolute;left:20px;top:20px;width:60px;height:40px}}</style><div id=backdrop></div><div id=content><button id=control>Click</button></div>"
            ));
            let mut engine = crate::layout::LayoutEngine::new();
            engine.viewport_h = 200.0;
            engine.layout(&mut doc, 320.0);
            let control = doc.get_element_by_id("control").unwrap();
            assert_eq!(
                point_to_hit(&doc.root, (30.0, 30.0), 0).unwrap().node_id,
                control,
                "{position}"
            );
            assert_eq!(
                hit_test_box_at(&doc.root, (30.0, 30.0), 0),
                control,
                "{position}"
            );
        }
    }

    #[test]
    fn rounded_overflow_clip_margin_excludes_corner_hits() {
        let mut node = WebCore::new("div");
        node.layout.border_rect = Rect::new(0.0, 0.0, 140.0, 140.0);
        node.layout.padding_rect = Rect::new(10.0, 10.0, 120.0, 120.0);
        node.layout.content_rect = Rect::new(20.0, 20.0, 100.0, 100.0);
        let style = std::sync::Arc::make_mut(&mut node.style);
        style.overflow_x = Overflow::Clip;
        style.overflow_y = Overflow::Clip;
        style.overflow_clip_margin = "content-box 5px".into();
        style.border_top_left_radius = CssLength::Px(20.0);
        style.border_top_left_radius_y = CssLength::Px(20.0);

        assert!(children_clipped_at(&node, 15.1, 15.1, None));
        assert!(!children_clipped_at(&node, 20.0, 16.0, None));
        assert!(!children_clipped_at(&node, 50.0, 50.0, None));
    }
}

#[cfg(test)]
mod entry_display_tests {
    use super::*;

    thread_local! {
        static LEGACY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    pub(super) fn legacy_enabled() -> bool { LEGACY.with(std::cell::Cell::get) }

    fn legacy_context(doc: &Document, bounds: bool, lazy: bool) -> HitTestContext<'_> {
        struct Restore(bool);
        impl Drop for Restore { fn drop(&mut self) { LEGACY.with(|flag| flag.set(self.0)); } }
        let _restore = Restore(LEGACY.with(|flag| flag.replace(true)));
        HitTestContext::prepare(doc, bounds, lazy)
    }

    fn layout(html: &str, scale: f32) -> Document {
        let mut doc = crate::parse_html(html);
        doc.device_pixel_ratio = scale;
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        let mut engine = crate::layout::LayoutEngine::new();
        engine.font_system = Some(&mut fonts);
        engine.viewport_h = 200.0; engine.scale = scale;
        engine.layout(&mut doc, 320.0);
        doc
    }

    fn entered_nodes(doc: &Document) -> usize {
        let mut pending = vec![&doc.root];
        let mut count = 0;
        while let Some(node) = pending.pop() {
            count += 1;
            if node.used_display() != Display::None { pending.extend(node.rendered_children()); }
        }
        count
    }

    fn pair(doc: &Document, bounds: bool, lazy: bool) -> (HitTestContext<'_>, HitTestContext<'_>) {
        let actual = HitTestContext::prepare(doc, bounds, lazy);
        let original = legacy_context(doc, bounds, lazy);
        let entries = entered_nodes(doc);
        assert_eq!(actual.preparation_display_resolutions, entries, "one gate resolution per entry");
        assert_eq!(original.preparation_display_resolutions, 2 * entries - 1,
            "original gate also resolves each visible parent once per scheduled child");
        assert_eq!(actual.preparation_counts.nodes, entries, "hidden entries still evaluate bounds_for");
        assert_eq!(actual.preparation_counts, original.preparation_counts,
            "deferred/bounds traversal and staging work must not change");
        assert_eq!(actual.deferred_subtrees, original.deferred_subtrees);
        assert_eq!(actual.inline_overflow_subtrees, original.inline_overflow_subtrees);
        assert_eq!(*actual.pointer_vertical_bounds.borrow(), *original.pointer_vertical_bounds.borrow());
        assert_eq!(actual.transforms, original.transforms);
        assert_eq!(actual.viewport_overflow_body, original.viewport_overflow_body);
        (actual, original)
    }

    #[test]
    fn hit_prepare_entry_display_exact_wide_hidden_and_root_counts() {
        for width in [0, 1, 32, 1024] {
            let html = format!("<style>body{{margin:0}}i{{display:block;width:4px;height:2px}}\
                #hidden{{display:none}}#hidden b{{position:absolute;transform:translateX(3px)}}</style>\
                <main>{}<section id=hidden>{}</section></main>",
                "<i></i>".repeat(width), "<b></b>".repeat(128));
            let mut doc = layout(&html, 1.0);
            for hidden_root in [false, true] {
                if hidden_root { std::sync::Arc::make_mut(&mut doc.root.style).display = Display::None; }
                for (bounds, lazy) in [(false, true), (false, false), (true, false)] {
                    let (actual, original) = pair(&doc, bounds, lazy);
                    if hidden_root {
                        assert_eq!(actual.preparation_display_resolutions, 1);
                        assert!(actual.deferred_subtrees.is_empty());
                        assert!(actual.inline_overflow_subtrees.is_empty());
                        assert!(actual.pointer_vertical_bounds.borrow().is_empty());
                    } else {
                        assert!(actual.preparation_display_resolutions < original.preparation_display_resolutions);
                        let hidden = doc.get_element_by_id("hidden").unwrap();
                        let hidden = doc.get_node(hidden).unwrap();
                        assert!(!actual.has_deferred_subtree(hidden), "hidden flags must not propagate");
                        assert!(!actual.pointer_vertical_bounds.borrow().contains_key(&(hidden as *const WebCore)));
                    }
                }
            }
        }
    }

    #[test]
    fn hit_prepare_entry_display_original_metadata_and_hit_parity() {
        for scale in [1.0, 2.0] {
            for variant in 0..7 {
                let style = match variant {
                    0 => "",
                    1 => "overflow:hidden;border-radius:8px;height:55px",
                    2 => "transform:translate(3px,2px);opacity:.8",
                    3 => "display:contents",
                    4 => "position:relative;z-index:2",
                    _ => "",
                };
                let mut doc = layout(&format!("<style>html,body{{margin:0}}\
                    body{{font:15px 'Rune Cache Fixture'}}#scope{{width:120px;{style}}}\
                    #float{{float:left;width:20px;height:24px}}#fixed{{position:fixed;left:80px;top:12px;width:20px;height:15px}}\
                    #hidden{{display:none}}#hidden span{{position:absolute}}\
                    </style><div id=scope><div id=float></div><a href='/'>Visible inline wrapping text words</a>\
                    <div id=fixed></div><div id=hidden><span>Hidden</span></div><div id=host></div></div>"), scale);
                if variant == 5 {
                    let host = doc.get_element_by_id("host").unwrap();
                    doc.attach_shadow(host, ShadowMode::Open).unwrap();
                    assert!(doc.set_shadow_inner_html(host, "<span style='position:relative'>Shadow</span>"));
                    let mut engine = crate::layout::LayoutEngine::new();
                    engine.viewport_h = 200.0; engine.scale = scale;
                    engine.layout(&mut doc, 320.0);
                }
                if variant == 6 {
                    let scope = doc.get_element_by_id("scope").unwrap();
                    let owner = doc.find_webcore_mut(scope).unwrap();
                    let mut duplicate = owner.children[0].clone();
                    duplicate.layout.box_fragments.push(Rect::new(-15.0, -5.0, 10.0, 20.0));
                    let mut anonymous = WebCore::new("anonymous-block");
                    anonymous.node_id = 0;
                    anonymous.children.push(duplicate);
                    owner.children.push(anonymous);
                    doc.animation_overrides.insert(scope, vec![("transform".into(), "translateX(4px)".into())]);
                }
                for scroll in [(0.0, 0.0), (7.0, 25.0)] {
                    doc.scroll_x = scroll.0; doc.scroll_y = scroll.1;
                    for (bounds, lazy) in [(false, true), (false, false), (true, false)] {
                        let (actual, original) = pair(&doc, bounds, lazy);
                        for point in [(0.0, 0.0), (5.0, 5.0), (35.0, 20.0), (90.0, 18.0),
                            (130.0, 80.0), (-20.0, -10.0), (f32::NAN, 0.0), (f32::INFINITY, 10.0)]
                        {
                            for button in [0, 1] {
                                assert_eq!(pointer_target_scrolled_with_context(&doc.root, point, scroll, button, Some(&actual)),
                                    pointer_target_scrolled_with_context(&doc.root, point, scroll, button, Some(&original)),
                                    "pointer variant={variant} DPR={scale} point={point:?}");
                                let hit = |context| point_to_hit_scrolled_with_context(&doc.root, point, scroll, button, Some(context))
                                    .map(|hit| (hit.node_id, hit.local_offset));
                                assert_eq!(hit(&actual), hit(&original), "text variant={variant} DPR={scale}");
                                assert_eq!(hit_test_box_at_scrolled_with_context(&doc.root, point, scroll, button, Some(&actual)),
                                    hit_test_box_at_scrolled_with_context(&doc.root, point, scroll, button, Some(&original)),
                                    "box variant={variant} DPR={scale}");
                            }
                        }
                        assert_eq!(*actual.pointer_vertical_bounds.borrow(), *original.pointer_vertical_bounds.borrow());
                    }
                }
            }
        }
    }
}
