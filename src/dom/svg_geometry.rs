//! SVG geometry interfaces on the DOM.

use crate::types::{Document, Rect};

impl Document {
    /// SVG 2 §5.13.2: the painted hit regions intersecting a rectangle in
    /// the receiver's user space. Callers synchronize DOM, style and layout
    /// first, as with getBBox().
    pub fn svg_get_intersection_list(&self, svg: u32, rect: Rect, reference: Option<u32>) -> Vec<u32> {
        let Some(rect) = tiny_skia::Rect::from_xywh(rect.x, rect.y, rect.w, rect.h) else {
            return Vec::new();
        };
        crate::svg::paint::element_intersection_list(self, svg, rect, reference)
    }

    /// `SVGGraphicsElement.getBBox()` (SVG 2 §5.10.1, default options:
    /// fill only): the element's object bounding box in its own user
    /// space, from the SVG painter's geometry
    /// (`svg::paint::element_object_bbox`). An element with no geometry (not
    /// in a rendered inline `<svg>`) gives the empty rect at the origin, as
    /// Chrome and Gecko do. Callers bring style and layout up to date first.
    pub fn svg_get_bbox(&self, id: u32) -> Rect {
        crate::svg::paint::element_object_bbox(self, id)
            .map_or(Rect::new(0.0, 0.0, 0.0, 0.0), |r| Rect::new(r.x(), r.y(), r.width(), r.height()))
    }

    /// `SVGGraphicsElement.getBBox({stroke:true})` (SVG 2 §5.10.1): the
    /// stroke shape's bounding box in the element's own user space.
    pub fn svg_get_stroke_bbox(&self, id: u32) -> Rect {
        crate::svg::paint::element_stroke_bbox(self, id)
            .map_or(Rect::new(0.0, 0.0, 0.0, 0.0), |r| Rect::new(r.x(), r.y(), r.width(), r.height()))
    }

    /// The fill and stroke components selected by SVG 2 bounding box options.
    pub(crate) fn svg_get_bbox_with_fill_stroke(&self, id: u32, fill: bool, stroke: bool) -> Rect {
        crate::svg::paint::element_bbox_with_fill_stroke(self, id, fill, stroke)
            .map_or_else(Rect::default, |rect| Rect::new(rect.x(), rect.y(), rect.width(), rect.height()))
    }

    /// `SVGGeometryElement.getTotalLength()` (SVG 2 §9.3.1): the length of
    /// the element's shape path in user units, from the painter's geometry
    /// (`svg::paint::element_total_length`); `None` when the element is not
    /// a shape in a rendered inline `<svg>`. Callers bring style and layout
    /// up to date first.
    pub fn svg_total_length(&self, id: u32) -> Option<f32> {
        crate::svg::paint::element_total_length(self, id)
    }

    /// SVG 2 §4.4.3 `getPointAtLength()`: the shape's point in user units.
    /// Callers bring style and layout up to date first.
    pub fn svg_point_at_length(&self, id: u32, distance: f32) -> Option<(f32, f32)> {
        crate::svg::paint::element_point_at_length(self, id, distance)
    }

    /// SVG 2 §4.4.3 `isPointInFill()` checks the equivalent path and fill rule.
    /// Callers bring style and layout up to date first.
    pub fn svg_is_point_in_fill(&self, id: u32, point: (f64, f64)) -> Option<bool> {
        crate::svg::paint::element_is_point_in_fill(self, id, point)
    }

    /// SVG 2 §4.4.3 `isPointInStroke()` checks the equivalent stroked outline.
    /// Callers bring style and layout up to date first.
    pub fn svg_is_point_in_stroke(&self, id: u32, point: (f64, f64)) -> Option<bool> {
        crate::svg::paint::element_is_point_in_stroke(self, id, point)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(source: &str) -> (crate::Renderer, Document) {
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_svg_document_with_base(source, "file:///intersection.svg", 500.0, 500.0);
        (renderer, doc)
    }

    #[test]
    fn svg_point_at_length_uses_visible_or_hidden_local_shape_geometry() {
        let (_, doc) = load(r#"<svg xmlns="http://www.w3.org/2000/svg" width="500" height="500">
          <g transform="translate(50,50)" display="none">
            <path id="shape" d="M20 70H100V100" pathLength="440" transform="scale(2)"/>
          </g>
          <line id="stationary" x1="30" x2="30" y1="15" y2="15"/>
          <ellipse id="oval" cx="50" cy="60" rx="20" ry="10"/>
          <path id="empty"/>
        </svg>"#);
        let id = |name| doc.get_element_by_id(name).unwrap();
        let point = |name, distance| doc.svg_point_at_length(id(name), distance);
        assert_eq!(point("shape", -1.0), Some((20.0, 70.0)));
        assert_eq!(point("shape", 90.0), Some((100.0, 80.0)));
        assert_eq!(point("shape", 440.0), Some((100.0, 100.0)));
        assert_eq!(point("stationary", 25.0), Some((30.0, 15.0)));
        assert_eq!(point("oval", 0.0), Some((70.0, 60.0)));
        assert_eq!(point("empty", 0.0), None);
        assert_eq!(point("shape", f32::INFINITY), None);
    }

    #[test]
    fn svg_intersection_uses_painted_outlines_and_clip_not_bounding_boxes() {
        let (_, doc) = load(r##"<svg xmlns="http://www.w3.org/2000/svg" width="500" height="500">
          <defs><clipPath id="clip"><rect x="170" y="140" width="15" height="30"/></clipPath></defs>
          <rect id="background" x="110" y="100" width="100" height="100"/>
          <rect id="hidden" x="160" y="130" width="40" height="40" display="none"/>
          <rect id="ignored" x="160" y="130" width="40" height="40" pointer-events="none"/>
          <path id="stroke" stroke="blue" fill="none" stroke-width="2" d="M100 200 120 110 220 100"/>
          <rect id="clipped" x="160" y="130" width="40" height="40" clip-path="url(#clip)"/>
          <path id="ring" fill-rule="evenodd" d="M250 100H350V200H250Z M260 110H340V190H260Z"/>
          <rect id="rounded" x="360" y="100" width="100" height="100" rx="50"/>
          <rect id="basic-clip" x="360" y="250" width="100" height="100" style="clip-path:circle(20px)"/>
          <rect id="transparent" x="380" y="210" width="20" height="20" fill="transparent"/>
          <rect id="unpainted-fill" x="420" y="210" width="20" height="20" fill="none" pointer-events="fill"/>
        </svg>"##);
        let svg = doc.document_element().unwrap();
        let id = |name| doc.get_element_by_id(name).unwrap();
        let query = |x, y, w, h| doc.svg_get_intersection_list(svg, Rect::new(x, y, w, h), None);
        assert_eq!(query(160.0, 130.0, 40.0, 40.0), [id("background"), id("clipped")]);
        assert_eq!(query(160.0, 130.0, 5.0, 5.0), [id("background")]);
        assert_eq!(query(114.0, 118.0, 8.0, 5.0), [id("background"), id("stroke")]);
        assert!(query(290.0, 140.0, 5.0, 5.0).is_empty());
        assert_eq!(query(252.0, 140.0, 5.0, 5.0), [id("ring")]);
        assert!(query(361.0, 101.0, 5.0, 5.0).is_empty());
        assert!(query(361.0, 251.0, 5.0, 5.0).is_empty());
        assert_eq!(query(409.0, 299.0, 2.0, 2.0), [id("basic-clip")]);
        assert_eq!(query(387.0, 217.0, 2.0, 2.0), [id("transparent")]);
        assert_eq!(query(427.0, 217.0, 2.0, 2.0), [id("unpainted-fill")]);
    }

    #[test]
    fn svg_intersection_obeys_receiver_space_reference_scope_and_use_hosts() {
        let (_, doc) = load(r##"<svg xmlns="http://www.w3.org/2000/svg" width="500" height="500">
          <defs><g id="template"><circle id="source" r="20"/></g></defs>
          <circle id="front" cx="65" cy="50" r="20"/>
          <use id="instance" href="#template" x="50" y="50"/>
          <svg id="nested" x="100" y="0" width="100" height="100" viewBox="0 0 50 50">
            <rect id="direct" x="10" y="10" width="20" height="20"/>
            <g id="group"><rect id="child" x="10" y="10" width="20" height="20"/></g>
            <g display="none"><rect width="50" height="50"/></g>
            <g requiredFeatures="#Never"><rect width="50" height="50"/></g>
          </svg>
        </svg>"##);
        let root = doc.document_element().unwrap();
        let id = |name| doc.get_element_by_id(name).unwrap();
        let peer = Rect::new(50.0, 60.0, 1.0, 1.0);
        assert_eq!(doc.svg_get_intersection_list(root, peer, None), [id("front"), id("instance")]);
        assert!(doc.svg_get_intersection_list(root, peer, Some(id("template"))).is_empty());
        let local = Rect::new(12.0, 12.0, 2.0, 2.0);
        assert_eq!(doc.svg_get_intersection_list(id("nested"), local, Some(id("nested"))), [id("direct"), id("child")]);
        assert_eq!(doc.svg_get_intersection_list(id("nested"), local, Some(id("group"))), [id("child")]);
        assert!(doc.svg_get_intersection_list(id("nested"), local, Some(id("child"))).is_empty());
        assert_eq!(doc.svg_get_intersection_list(root, Rect::new(124.0, 24.0, 4.0, 4.0), None),
            [id("direct"), id("child")]);
    }

    #[test]
    fn svg_point_in_fill_uses_closed_boundaries_and_computed_winding() {
        let (_, doc) = load(r#"<svg xmlns="http://www.w3.org/2000/svg" width="500" height="500">
          <g visibility="hidden" pointer-events="none">
            <path id="ring" style="fill-rule:evenodd" fill="none"
                d="M10 10H90V90H10Z M30 30H70V70H30Z"/>
          </g>
          <clipPath><path id="nonzero" clip-rule="evenodd"
              d="M10 10H90V90H10Z M30 30H70V70H30Z"/></clipPath>
          <path id="open" d="M0 0H20V20"/>
        </svg>"#);
        let contains = |name, x, y| doc.svg_is_point_in_fill(doc.get_element_by_id(name).unwrap(), (x, y));
        assert_eq!(contains("ring", 20.0, 20.0), Some(true));
        assert_eq!(contains("ring", 50.0, 50.0), Some(false));
        assert_eq!(contains("ring", 50.0, 70.0), Some(true));
        assert_eq!(contains("ring", 90.0, 60.0), Some(true));
        assert_eq!(contains("ring", 90.0 + 1e-9, 60.0), Some(false));
        assert_eq!(contains("nonzero", 50.0, 50.0), Some(true));
        assert_eq!(contains("open", 10.0, 10.0), Some(true));
        assert_eq!(contains("open", 10.0, 10.0 + 1e-9), Some(false));
        assert_eq!(contains("open", f64::INFINITY, 0.0), Some(false));
    }

    #[test]
    fn svg_point_in_stroke_obeys_calibrated_dashes_and_host_scale() {
        let (_, doc) = load(r#"<svg xmlns="http://www.w3.org/2000/svg" width="500" height="500">
          <rect id="dashed" width="100" height="50" stroke="green" stroke-width="6"
              stroke-dasharray="50" pathLength="150"/>
          <g transform="scale(10 2)">
            <line id="nonuniform" x1="1" x2="10" y1="5" y2="5" stroke="green"
                stroke-width="2" vector-effect="non-scaling-stroke"/>
          </g>
          <svg width="200" height="100" viewBox="0 0 200 100">
            <g transform="scale(10)">
              <circle id="uniform" cx="20" cy="20" r="10" stroke="green"
                  stroke-width="1" vector-effect="non-scaling-stroke"/>
            </g>
          </svg>
        </svg>"#);
        let contains = |name, x, y| doc.svg_is_point_in_stroke(doc.get_element_by_id(name).unwrap(), (x, y));
        assert_eq!(contains("dashed", 50.0, -2.0), Some(true));
        assert_eq!(contains("dashed", 102.0, 25.0), Some(false));
        assert_eq!(contains("nonuniform", 5.0, 5.4), Some(true));
        assert_eq!(contains("nonuniform", 5.0, 5.6), Some(false));
        assert_eq!(contains("uniform", 9.975, 20.0), Some(true));
        assert_eq!(contains("uniform", 9.9, 20.0), Some(false));
    }

    #[test]
    fn svg_move_only_bbox_preserves_its_svg_position() {
        let (_, doc) = load(r#"<svg xmlns="http://www.w3.org/2000/svg" width="500" height="500">
          <path id="onlyMove" d="M10 20" stroke="green" stroke-width="4" stroke-linecap="round"/>
          <path id="relative" d="M10 20 m5 6"/>
        </svg>"#);
        let only_move = doc.get_element_by_id("onlyMove").unwrap();
        assert_eq!(doc.svg_get_bbox(only_move), Rect::new(10.0, 20.0, 0.0, 0.0));
        assert_eq!(doc.svg_get_stroke_bbox(only_move), Rect::new(10.0, 20.0, 0.0, 0.0));
        assert_eq!(doc.svg_get_bbox_with_fill_stroke(only_move, false, true), Rect::default());
        let relative = doc.get_element_by_id("relative").unwrap();
        assert_eq!(doc.svg_get_bbox(relative), Rect::new(15.0, 26.0, 0.0, 0.0));
    }

    #[test]
    fn svg_bbox_stroke_only_filters_unpainted_descendants() {
        let (_, doc) = load(r#"<svg xmlns="http://www.w3.org/2000/svg" width="500" height="500">
          <g id="group">
            <line x1="10" y1="20" x2="50" y2="20" stroke="green" stroke-width="4"
                stroke-dasharray="2 6" stroke-opacity="0"/>
            <rect x="100" y="30" width="20" height="20" stroke="none"/>
          </g>
        </svg>"#);
        let group = doc.get_element_by_id("group").unwrap();
        let bounds = |fill, stroke| doc.svg_get_bbox_with_fill_stroke(group, fill, stroke);
        assert_eq!(bounds(true, false), Rect::new(10.0, 20.0, 110.0, 30.0));
        assert_eq!(bounds(true, true), Rect::new(10.0, 18.0, 110.0, 32.0));
        assert_eq!(bounds(false, true), Rect::new(10.0, 18.0, 40.0, 4.0));
        assert_eq!(bounds(false, false), Rect::default());
    }

    #[test]
    fn svg_client_rects_exclude_nonrendered_geometry() {
        let (_, doc) = load(r#"<svg xmlns="http://www.w3.org/2000/svg" width="500" height="500">
          <style>
            .hidden { display: none; }
            .shown { display: inline; }
          </style>
          <g id="group">
            <g class="hidden"><rect id="hiddenAncestor" x="100" width="20" height="15"/></g>
            <rect id="hiddenSelf" x="200" width="30" height="15" display="none"/>
            <rect id="shown" x="10" y="10" width="12" height="20" display="none" class="shown"/>
            <rect id="visibilityHidden" x="20" y="5" width="15" height="20" visibility="hidden"/>
            <defs><rect id="definition" x="400" width="40" height="40"/></defs>
          </g>
        </svg>"#);
        let id = |name| doc.get_element_by_id(name).unwrap();
        for (name, width) in [("hiddenAncestor", 20.0), ("hiddenSelf", 30.0), ("definition", 40.0)] {
            let node = id(name);
            assert_eq!(doc.get_bounding_client_rect(node), Some(Rect::default()), "{name}");
            assert!(doc.get_client_rects(node).is_empty(), "{name}");
            assert_eq!(doc.svg_get_bbox(node).w, width, "{name}");
        }
        assert_eq!(doc.get_bounding_client_rect(id("group")), Some(Rect::new(10.0, 5.0, 25.0, 25.0)));
        assert_eq!(doc.get_bounding_client_rect(id("shown")), Some(Rect::new(10.0, 10.0, 12.0, 20.0)));
        assert_eq!(doc.get_bounding_client_rect(id("visibilityHidden")), Some(Rect::new(20.0, 5.0, 15.0, 20.0)));
    }

    #[test]
    fn svg_geometry_percentages_follow_the_nearest_nested_viewport() {
        let (_, doc) = load(r#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="200">
          <svg width="120" height="40" viewBox="0 0 60 20">
            <rect id="viewBoxShape" width="50%" height="50%"/>
            <svg width="50%" height="50%">
              <rect id="widthShape" width="50%" height="50%"/>
            </svg>
          </svg>
        </svg>"#);
        for (name, width, height) in [("viewBoxShape", 30.0, 10.0), ("widthShape", 15.0, 5.0)] {
            let id = doc.get_element_by_id(name).unwrap();
            assert_eq!(doc.svg_get_bbox(id), Rect::new(0.0, 0.0, width, height));
            assert_eq!(doc.svg_total_length(id), Some(2.0 * (width + height)));
        }
    }

    #[test]
    fn svg_intersection_empty_query_preserves_mutated_svg_transforms() {
        let (mut renderer, mut doc) = load(r#"<svg xmlns="http://www.w3.org/2000/svg" width="500" height="500">
          <g transform="translate(100,100) rotate(135)"><rect id="square" transform="rotate(45)" width="100" height="100"/></g>
        </svg>"#);
        let root = doc.document_element().unwrap();
        let text = doc.create_element_ns("http://www.w3.org/2000/svg", "text");
        doc.append_child(root, text);
        doc.update_computed_style(renderer.layout_engine());
        assert!(doc.svg_get_intersection_list(root, Rect::new(0.0, 0.0, 0.0, 0.0), None).is_empty());
        assert_eq!(doc.svg_get_intersection_list(root, Rect::new(75.0, 75.0, 5.0, 5.0), None),
            [doc.get_element_by_id("square").unwrap()]);
        assert!(doc.svg_get_intersection_list(root, Rect::new(120.0, 120.0, 5.0, 5.0), None).is_empty());
    }
}
