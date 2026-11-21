//! motion-1 `offset-path: <coord-box>`: the containing block's box,
//! rounded by its `border-radius` and shaped by its `corner-shape`
//! (css-borders-4 §3.9; WPT `corner-shape-offset-path-coord-box-001/002`).

use super::harness::parse_and_layout as layout_html;
use super::test_grid::find_by_id;
use crate::types::{OffsetPath, WebCore};

/// The point a box's center moves to, in layout coordinates.
pub(crate) fn moved_center(node: &WebCore) -> (f32, f32) {
    let rect = crate::types::transform_reference_rect(node);
    let ctx = crate::types::TransformCtx { font_px: 16.0, root_font_px: 16.0, viewport_w: 800.0, viewport_h: 600.0 };
    let [a, b, c, d, e, f] = crate::renderer::display_list_builder::node_transform_matrix(node, &node.style, &rect, &ctx);
    let (x, y) = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
    (a * x + c * y + e, b * x + d * y + f)
}

pub(crate) fn page(shape: &str, distance: &str) -> String {
    format!("<style>body {{ margin: 0 }}
        #outer {{ position: relative; top: 100px; left: 100px; border-radius: 105px; corner-shape: {shape};
                  border: 10px solid black; width: 400px; height: 400px }}
        #box {{ position: relative; top: 100px; left: 100px; width: 100px; height: 100px;
                offset-path: border-box; offset-distance: {distance} }}
        </style><div id=outer><div id=box></div></div>")
}

fn near(found: (f32, f32), expected: (f32, f32)) -> bool {
    (found.0 - expected.0).abs() < 0.5 && (found.1 - expected.1).abs() < 0.5
}

#[test]
fn coord_box_parses_alone() {
    assert!(matches!(crate::types::motion::parse_offset_path("border-box"), Some(OffsetPath::Box(_))));
    assert!(matches!(crate::types::motion::parse_offset_path("Fill-Box"), Some(OffsetPath::Box(_))));
    assert!(crate::types::motion::parse_offset_path("border-box border-box").is_none());
}

#[test]
fn coord_box_path_follows_bevel_and_notch_corners() {
    // 210px of top edge after the 105px corner, then into the top-right
    // corner: along the bevel's chord, or down and out along the notch.
    for (shape, distance, expected) in [("bevel", "273.63961px", (360.0, 45.0)), ("notch", "367px", (367.0, 105.0)),
        ("square", "260px", (260.0, 0.0))] {
        let doc = layout_html(&page(shape, distance), 800.0);
        let outer = find_by_id(&doc.root, "outer").unwrap().layout.border_rect;
        let center = moved_center(find_by_id(&doc.root, "box").unwrap());
        let relative = (center.0 - outer.x, center.1 - outer.y);
        assert!(near(relative, expected), "{shape}: {relative:?}, expected {expected:?}");
    }
}
