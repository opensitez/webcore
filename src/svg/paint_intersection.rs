//! DOM intersection queries reuse the SVG painter's geometry and cascade.

use super::*;
use crate::svg::intersection::{self, Outline};
use crate::types::{Document, PointerEvents};

pub(crate) fn element_intersection_list(
    doc: &Document, id: u32, rect: tiny_skia::Rect, reference: Option<u32>,
) -> Vec<u32> {
    with_element_paint_state(doc, id, |node, state, styles, ancestors, dom, _| {
        let dom = dom?;
        if !matches!(node.kind, SvgElementKind::Svg) || !state.displayed
            || ancestors.iter().any(|node| !condition::switch_accepts(node))
            || !condition::switch_accepts(node)
        {
            return None;
        }
        let mut parent = doc.parent_element(id);
        while let Some(id) = parent {
            if doc.get_node(id).is_some_and(|node| node.style.box_.display == crate::types::Display::None) {
                return None;
            }
            parent = doc.parent_element(id);
        }
        let (ids, _) = document_svg_resources(&doc.root);
        let mut query = IntersectionQuery {
            doc, rect, reference, styles, ids, result: Vec::new(),
            clips: Vec::new(), uses: Vec::new(), instance_trees: None,
        };
        let mut state = state.clone();
        if let Some(view_box) = view_box_for_intersection(node) {
            if view_box.width == 0.0 || view_box.height == 0.0 { return Some(Vec::new()); }
            state.viewport_width = view_box.width;
            state.viewport_height = view_box.height;
        } else if !ancestors.is_empty() {
            let (w, h) = viewport_extent(node, &state, [None; 2]);
            state.viewport_width = w;
            state.viewport_height = h;
        }
        query.push_clip(node, &state, Transform::identity(), ancestors, Some(dom));
        ancestors.push(node);
        for (index, child) in node.children.iter().enumerate() {
            query.visit(child, &state, Transform::identity(), ancestors, svg_dom_child(dom, index), None, [None; 2], false);
        }
        ancestors.pop();
        Some(query.result)
    }).unwrap_or_default()
}

struct IntersectionQuery<'a, 's> {
    doc: &'a Document,
    rect: tiny_skia::Rect,
    reference: Option<u32>,
    styles: &'s [CssRule],
    ids: HashMap<String, &'a SvgNode>,
    result: Vec<u32>,
    clips: Vec<Vec<Outline>>,
    uses: Vec<*const SvgNode>,
    instance_trees: Option<crate::svg::instance::InstanceTrees>,
}

impl IntersectionQuery<'_, '_> {
    fn push_clip<'n>(&mut self, node: &'n SvgNode, state: &PaintState, transform: Transform,
        ancestors: &mut Vec<&'n SvgNode>, dom: Option<&WebCore>) {
        let value = state.clip_path.as_deref().or_else(|| node.attr("clip-path"))
            .or_else(|| dom.and_then(|dom| dom.style.effects.clip_path.source.as_deref()));
        let Some(value) = value else { return; };
        let Some(id) = parse_url_id(value) else {
            if let Some((path, rule)) = css_shape_clip_outline(node, state, value, self.styles, ancestors) {
                self.clips.push(Outline::new(path, rule, transform, self.rect).into_iter().collect());
            }
            return;
        };
        let Some(clip) = self.ids.get(id).copied()
            .filter(|clip| matches!(clip.kind, SvgElementKind::ClipPath))
        else { return; };
        let mut transform = transform;
        if clip.attr_ascii_case_insensitive("clipPathUnits") == Some("objectBoundingBox") {
            let Some(bounds) = svg_bbox(node, state, self.styles, ancestors, 0, BBoxKind::Fill, dom) else {
                self.clips.push(Vec::new());
                return;
            };
            transform = transform.pre_translate(bounds.x(), bounds.y())
                .pre_scale(bounds.width(), bounds.height());
        }
        let mut clip_ancestors = ancestors.clone();
        let clip_dom = resource_definition_state(clip, state, self.styles, &mut clip_ancestors).2;
        let clip_state = boxed_clip_state(clip, state, true, self.styles, &clip_ancestors, clip_dom);
        let children = clip_children(clip, &clip_state, clip_dom, transform, self.styles, &mut clip_ancestors);
        let mut outlines = Vec::new();
        for child in children {
            if let Some(path) = intersection_shape(child.node, &child.state, child.dom)
                && let Some(outline) = Outline::new(path, child.state.clip_rule, child.transform, self.rect)
            {
                outlines.push(outline);
            }
        }
        self.clips.push(outlines);
    }

    fn visit<'n>(&mut self, node: &'n SvgNode, inherited: &PaintState, matrix: Transform,
        ancestors: &mut Vec<&'n SvgNode>, dom: Option<&WebCore>, public: Option<u32>,
        viewport_override: [Option<f32>; 2], instance_root: bool) {
        if !condition::switch_accepts(node) || is_foreign_namespace_element(node, dom) { return; }
        let mut state = boxed_child_state(node, inherited, self.styles, ancestors, dom);
        if !state.displayed { return; }

        let mut matrix = if matches!(node.kind, SvgElementKind::Symbol) && instance_root { matrix }
            else { svg_local_transform_with_bbox(node, &state, self.styles, ancestors, None, dom)
                .map_or(matrix, |local| matrix.pre_concat(local)) };
        let clip_count = self.clips.len();
        if matches!(node.kind, SvgElementKind::Svg)
            || matches!(node.kind, SvgElementKind::Symbol) && instance_root
        {
            let (width, height) = viewport_extent(node, &state, viewport_override);
            if !(width > 0.0 && height > 0.0) { return; }
            let view_box = view_box_for_intersection(node);
            if view_box.is_some_and(|view| view.width == 0.0 || view.height == 0.0) { return; }
            if matches!(node.kind, SvgElementKind::Svg) {
                matrix = matrix.pre_translate(
                    attr_length(node, "x", LengthAxis::X, &state).unwrap_or(0.0),
                    attr_length(node, "y", LengthAxis::Y, &state).unwrap_or(0.0));
            }
            if !state.overflow_visible && let Some(rect) = tiny_skia::Rect::from_xywh(0.0, 0.0, width, height) {
                self.clips.push(Outline::new(PathBuilder::from_rect(rect), FillRule::Winding, matrix, self.rect)
                    .into_iter().collect());
            }
            (state.viewport_width, state.viewport_height) = view_box.map_or((width, height), |view| {
                matrix = matrix.pre_concat(view_box_transform(view, width, height,
                    parse_preserve_aspect_ratio(node.attr_ascii_case_insensitive("preserveAspectRatio"))));
                (view.width, view.height)
            });
        }
        self.push_clip(node, &state, matrix, ancestors, dom);
        let dom_id = dom.map(|node| node.node_id);
        let target = public.or(dom_id);
        match node.kind {
            SvgElementKind::Use => {
                if let Some(target) = target {
                    self.visit_use(node, &state, matrix, ancestors, dom, target);
                }
            }
            SvgElementKind::Svg | SvgElementKind::Group | SvgElementKind::Symbol
                if node.kind != SvgElementKind::Symbol || instance_root =>
            {
                ancestors.push(node);
                for (index, child) in node.children.iter().enumerate() {
                    self.visit(child, &state, matrix, ancestors, dom.and_then(|dom| svg_dom_child(dom, index)),
                        public, [None; 2], false);
                }
                ancestors.pop();
            }
            SvgElementKind::Anchor | SvgElementKind::Switch => {
                ancestors.push(node);
                for (index, child) in node.children.iter().enumerate() {
                    if !condition::switch_accepts(child) { continue; }
                    self.visit(child, &state, matrix, ancestors, dom.and_then(|dom| svg_dom_child(dom, index)),
                        target, [None; 2], false);
                    if matches!(node.kind, SvgElementKind::Switch) { break; }
                }
                ancestors.pop();
            }
            _ => if let Some(target) = target && self.admits_reference(target)
                && self.result.last() != Some(&target)
            {
                let outlines = hit_outlines(node, &state, dom, matrix, self.rect);
                if intersection::overlaps(self.rect, &outlines, &self.clips) {
                    self.result.push(target);
                }
            }
        }
        self.clips.truncate(clip_count);
    }

    fn admits_reference(&self, id: u32) -> bool {
        self.reference.is_none_or(|reference| reference != id && self.doc.contains(reference, id))
    }

    fn visit_use<'n>(&mut self, node: &SvgNode, state: &PaintState, matrix: Transform,
        ancestors: &mut Vec<&'n SvgNode>, dom: Option<&WebCore>, host: u32) {
        if self.result.last() == Some(&host) || !self.admits_reference(host) { return; }
        let Some(fragment) = node.reference_href().and_then(|href| href.trim().strip_prefix('#')) else { return; };
        let decoded;
        let fragment = if self.ids.contains_key(fragment) { fragment }
            else { decoded = decode_fragment(fragment); &decoded };
        let Some(source) = self.ids.get(fragment).copied() else { return; };
        if self.uses.contains(&(source as *const SvgNode))
            || ancestors.iter().any(|ancestor| std::ptr::eq(*ancestor, source))
            || matches!(source.kind, SvgElementKind::Tspan | SvgElementKind::TextPath)
        {
            return;
        }
        let original = state.dom_root.and_then(|root| svg_dom_node_with_id(root, fragment));
        let instance = dom.and_then(|dom| {
            if state.use_instance {
                dom.style.rare().use_instance.as_ref().and_then(|paint| paint.tree.clone())
            } else {
                let doc = self.doc;
                let trees = self.instance_trees.get_or_insert_with(|| {
                    let mut trees = crate::svg::instance::InstanceTrees::default();
                    trees.trees(&doc.root, &crate::svg::instance::InstanceEnv {
                        stylesheet: &doc.stylesheet, viewport: [doc.viewport_w, doc.viewport_h],
                        root_font_px: doc.root_font_px(), base_url: &doc.base_url,
                    }, doc.svg_use_hover_path());
                    trees
                });
                trees.tree_for(dom.node_id).cloned()
            }
        });
        let view = instance.as_deref().zip(original)
            .and_then(|(tree, original)| crate::svg::instance::instance_view(original, tree));
        let matrix = matrix.pre_translate(
            attr_length(node, "x", LengthAxis::X, state).unwrap_or(0.0),
            attr_length(node, "y", LengthAxis::Y, state).unwrap_or(0.0));
        let mut inherited = Box::new(state.clone());
        inherited.use_instance = true;
        inherited.instance_styled = view.is_some();
        inherited.instance_depth = u16::try_from(ancestors.len()).unwrap_or(u16::MAX);
        let viewport = [attr_length(node, "width", LengthAxis::X, state),
            attr_length(node, "height", LengthAxis::Y, state)];
        self.uses.push(source);
        // A use can refer to graphics outside the receiver's descendants.
        // The source's native tree has its own ancestors, not the caller's.
        let mut source_ancestors = ancestors.clone();
        self.visit(source, &inherited, matrix, &mut source_ancestors, view.as_deref().or(original),
            Some(host), viewport, true);
        self.uses.pop();
    }
}

fn view_box_for_intersection(node: &SvgNode) -> Option<super::super::geometry::SvgViewBox> {
    parse_view_box(node.attr_ascii_case_insensitive("viewBox"))
        .filter(|view| view.width >= 0.0 && view.height >= 0.0)
}

fn viewport_extent(node: &SvgNode, state: &PaintState, override_size: [Option<f32>; 2]) -> (f32, f32) {
    (override_size[0].or_else(|| attr_length(node, "width", LengthAxis::X, state)).unwrap_or(state.viewport_width),
        override_size[1].or_else(|| attr_length(node, "height", LengthAxis::Y, state)).unwrap_or(state.viewport_height))
}

fn intersection_shape(node: &SvgNode, state: &PaintState, dom: Option<&WebCore>) -> Option<Path> {
    match node.kind {
        SvgElementKind::Text => {
            let text = dom?.layout.svg_text_box()?;
            tiny_skia::Rect::from_xywh(text.x, text.y, text.w, text.h).map(PathBuilder::from_rect)
        }
        SvgElementKind::Image | SvgElementKind::ForeignObject => rect_path(node, state),
        _ => node_path(node, state),
    }
}

fn hit_outlines(node: &SvgNode, state: &PaintState, dom: Option<&WebCore>, matrix: Transform, query: tiny_skia::Rect)
    -> Vec<Outline> {
    let pointer = dom.map_or(PointerEvents::Auto, |dom| dom.style.text.pointer_events);
    use PointerEvents as P;
    let (mut fill, mut stroke) = match pointer {
        P::None => return Vec::new(),
        P::BoundingBox => {
            return intersection_shape(node, state, dom).and_then(|path| path.compute_tight_bounds())
                .and_then(|bounds| Outline::new(PathBuilder::from_rect(bounds), FillRule::Winding, matrix, query))
                .into_iter().collect();
        }
        P::Auto | P::VisiblePainted | P::VisibleFill | P::VisibleStroke | P::Visible if !state.visible =>
            return Vec::new(),
        P::Auto | P::VisiblePainted | P::Painted => (state.fill.is_some(), state.stroke.is_some()),
        P::VisibleFill | P::Fill => (true, false),
        P::VisibleStroke | P::Stroke => (false, true),
        P::Visible | P::All => (true, true),
    };
    if matches!(node.kind, SvgElementKind::Text | SvgElementKind::Image | SvgElementKind::ForeignObject) {
        // Text pointer areas are character cells, and the replaced graphics'
        // geometric pointer area is the rectangular object.
        fill |= stroke || matches!(node.kind, SvgElementKind::Image | SvgElementKind::ForeignObject);
        stroke = false;
    }
    let Some(path) = intersection_shape(node, state, dom) else { return Vec::new(); };
    let mut outlines = Vec::new();
    if stroke {
        let outline = SvgTextCanvas::stroke_geometry(state);
        let stroked = if state.non_scaling_stroke {
            path.clone().transform(matrix).and_then(|path| path.stroke(&outline, 1.0))
                .and_then(|path| Outline::new(path, FillRule::Winding, Transform::identity(), query))
        } else {
            path.stroke(&outline, 1.0).and_then(|path| Outline::new(path, FillRule::Winding, matrix, query))
        };
        outlines.extend(stroked);
    }
    if fill { outlines.extend(Outline::new(path, state.fill_rule, matrix, query)); }
    outlines
}
