//! css-transforms-2 functions out of the plane under `transform-style: flat`
//! without perspective: the 4x4 product flattens to its x/y part, and
//! `backface-visibility: hidden` reads the facing of the full matrix.
//! Expected geometry is Chrome 154's (`getBoundingClientRect`,
//! `getComputedStyle().transform`) for 100x50 boxes with `transform-origin: 0 0`.

use crate::renderer::display_list_builder::compute_transform_matrix_raw;
use crate::types::{ComputedStyle, TransformCtx};

fn flat(transform: &str) -> [f32; 6] {
    let mut style = ComputedStyle::default();
    crate::css::apply_property(&mut style, "transform", transform);
    compute_transform_matrix_raw(&style, 100.0, 50.0, &TransformCtx::default())
}

fn assert_close(actual: [f32; 6], expected: [f32; 6], source: &str) {
    assert!(actual.iter().zip(expected).all(|(a, e)| (a - e).abs() < 1e-4),
        "{source}: {actual:?} vs {expected:?}");
}

#[test]
fn out_of_plane_functions_flatten_their_4x4_product() {
    // Chrome: rotateY(60deg) is 50px wide, rotateX(60deg) 25px tall.
    assert_close(flat("rotateY(60deg)"), [0.5, 0.0, 0.0, 1.0, 0.0, 0.0], "rotateY");
    assert_close(flat("rotateX(60deg)"), [1.0, 0.0, 0.0, 0.5, 0.0, 0.0], "rotateX");
    // Depth rotated into x moves the box; depth applied last does not.
    assert_close(flat("rotateY(90deg) translateZ(100px)"), [0.0, 0.0, 0.0, 1.0, 100.0, 0.0], "Ry Tz");
    assert_close(flat("translateZ(100px) rotateY(90deg)"), [0.0, 0.0, 0.0, 1.0, 0.0, 0.0], "Tz Ry");
    assert_close(flat("rotate3d(1, 1, 0, 45deg)"), [0.853553, 0.146447, 0.146447, 0.853553, 0.0, 0.0], "rotate3d");
    assert_close(flat("rotate3d(0, 0, 1, 30deg)"), flat("rotate(30deg)"), "z rotate3d");
    assert_close(flat("rotate3d(0, 0, 0, 30deg)"), [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], "zero axis");
    assert_close(flat("scale3d(2, 2, 3) rotateY(45deg)"), [1.41421, 0.0, 0.0, 2.0, 0.0, 0.0], "scale3d");
    assert_close(flat("rotateX(30deg) rotateY(40deg) rotate(10deg)"),
        [0.754407, 0.466895, -0.133022, 0.797059, 0.0, 0.0], "composed");
    assert_close(flat("matrix3d(1,0,0,0, 0,1,0,0, 0,0,1,0, 7,8,9,1)"), [1.0, 0.0, 0.0, 1.0, 7.0, 8.0], "matrix3d");

    let mut doc = crate::tests::harness::parse_and_layout(
        "<div id=t style='width:100px;height:50px;transform:rotateY(180deg)'></div>", 800.0);
    let id = doc.get_element_by_id("t").unwrap();
    assert_eq!(doc.computed_style_property(id, "transform"),
        "matrix3d(-1, 0, 0, 0, 0, 1, 0, 0, 0, 0, -1, 0, 0, 0, 0, 1)");
}

#[test]
fn a_back_facing_element_with_backface_visibility_hidden_does_not_paint() {
    let render = |transform: &str, backface: &str| {
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html(&format!(
            "<style>*{{margin:0}}body{{background:white}}</style>
             <div style='position:absolute;left:0;top:0;width:100px;height:100px;background:red;
                 transform:{transform};backface-visibility:{backface}'>
               <div style='width:50px;height:50px;background:blue'></div></div>"), 200.0);
        let mut pm = tiny_skia::Pixmap::new(200, 160).unwrap();
        renderer.render(&mut doc, &mut pm, 1.0);
        let at = |x: u32, y: u32| { let p = pm.pixel(x, y).unwrap(); (p.red(), p.green(), p.blue()) };
        (at(75, 75), at(25, 25))
    };
    let white = (255, 255, 255);
    // The flip card: the back face and the descendants in its plane vanish.
    assert_eq!(render("rotateY(180deg)", "hidden"), (white, white));
    assert_eq!(render("rotateX(180deg)", "hidden"), (white, white));
    // Facing the viewer, or merely mirrored in the plane, it still paints.
    assert_eq!(render("rotateY(180deg)", "visible").0, (255, 0, 0));
    assert_eq!(render("rotateY(60deg)", "hidden").1, (0, 0, 255));
    assert_eq!(render("scale(-1, 1)", "hidden").0, (255, 0, 0));
}
