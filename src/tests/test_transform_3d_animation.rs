//! css-transforms-2 §6 with a running transform animation: an element drawn
//! from a 3D plane (its parent's `perspective`, a `preserve-3d` context or
//! depth functions of its own) must paint and report client rects from the
//! sampled plane, not from replay's flattened 2D slot or the static plane.

use crate::Document;

const W: u32 = 500;
const H: u32 = 300;

fn scene(transform: &str, animation: &str) -> String {
    format!("<!doctype html><style>body{{margin:0;background:#fff}}\
        #p{{position:absolute;left:0;top:0;width:300px;height:300px;perspective:200px}}\
        #c{{width:200px;height:200px;margin:50px;background:#0a0;{transform}{animation}}}\
        #q{{position:absolute;left:300px;top:0;width:200px;height:200px;perspective:200px;transform-style:preserve-3d}}\
        #k{{width:150px;height:150px;margin:25px;background:#ccc;transform-style:preserve-3d;{transform}{animation}}}\
        #r{{width:80px;height:80px;margin:35px;background:#d00;transform:rotateY(30deg)}}\
        @keyframes spin{{from{{transform:rotateY(0deg)}}to{{transform:rotateY(60deg)}}}}\
        </style><div id=p><div id=c></div></div><div id=q><div id=k><div id=r></div></div></div>")
}

fn rect(doc: &Document, id: &str) -> [f32; 4] {
    let r = doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    [r.x, r.y, r.right(), r.bottom()]
}

fn differing(a: &tiny_skia::Pixmap, b: &tiny_skia::Pixmap) -> usize {
    a.pixels().iter().zip(b.pixels()).filter(|(a, b)| {
        let (a, b) = (a.demultiply(), b.demultiply());
        a.red().abs_diff(b.red()) > 24 || a.green().abs_diff(b.green()) > 24 || a.blue().abs_diff(b.blue()) > 24
    }).count()
}

fn reference(transform: &str) -> (tiny_skia::Pixmap, Document) {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_vp(&scene(transform, ""), W as f32, H as f32);
    let mut pixels = tiny_skia::Pixmap::new(W, H).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    (pixels, doc)
}

#[test]
fn transform_animation_under_perspective_paints_the_sampled_plane() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_vp(&scene("", "animation:spin 1s linear infinite;"), W as f32, H as f32);
    let start = doc.active_animations[0].start_time;
    for state in &mut doc.active_animations { state.start_time = start; }
    let mut pixels = tiny_skia::Pixmap::new(W, H).unwrap();
    doc.tick_animations(start);
    renderer.render(&mut doc, &mut pixels, 1.0);
    let (flat, _) = reference("transform:rotateY(0deg);");
    assert!(differing(&pixels, &flat) < 40, "first frame: {}", differing(&pixels, &flat));
    for (milliseconds, angle) in [(500u64, 30), (250, 15), (750, 45)] {
        doc.tick_animations(start + std::time::Duration::from_millis(milliseconds));
        renderer.render(&mut doc, &mut pixels, 1.0);
        let (expected, expected_doc) = reference(&format!("transform:rotateY({angle}deg);"));
        assert!(differing(&expected, &flat) > 1000, "the {angle}deg plane must differ from the flat one");
        let count = differing(&pixels, &expected);
        assert!(count < 40, "{milliseconds}ms paints rotateY({angle}deg): {count} pixels differ");
        // Hit testing maps through the sampled plane too.
        for y in (60..240).step_by(30) {
            for x in (10..500).step_by(7) {
                let (x, y) = (x as f32, y as f32);
                let name = |doc: &Document| doc.element_from_point(x, y)
                    .and_then(|id| doc.get_node(id)).and_then(|node| node.attributes.get("id").map(|value| value.to_string()));
                assert_eq!(name(&doc), name(&expected_doc), "hit ({x},{y}) at {milliseconds}ms");
            }
        }
        for id in ["c", "k", "r"] {
            let (actual, wanted) = (rect(&doc, id), rect(&expected_doc, id));
            assert!(actual.iter().zip(wanted).all(|(a, e)| (a - e).abs() < 0.6),
                "{id} at {milliseconds}ms: {actual:?} vs {wanted:?}");
        }
    }
}

#[test]
fn transform_animation_with_its_own_perspective_function_paints_the_sampled_plane() {
    let html = |transform: &str, animation: &str| format!("<!doctype html><style>body{{margin:0;background:#fff}}\
        #c{{position:absolute;left:50px;top:50px;width:200px;height:200px;background:#00c;{transform}{animation}}}\
        @keyframes tilt{{from{{transform:perspective(150px) rotateX(0deg)}}to{{transform:perspective(150px) rotateX(50deg)}}}}\
        </style><div id=c></div>");
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_vp(&html("", "animation:tilt 1s linear infinite;"), 300.0, 300.0);
    let start = doc.active_animations[0].start_time;
    let mut pixels = tiny_skia::Pixmap::new(300, 300).unwrap();
    doc.tick_animations(start);
    renderer.render(&mut doc, &mut pixels, 1.0);
    doc.tick_animations(start + std::time::Duration::from_millis(600));
    renderer.render(&mut doc, &mut pixels, 1.0);
    let mut reference_renderer = crate::Renderer::new();
    let mut reference_doc = reference_renderer.load_html_vp(
        &html("transform:perspective(150px) rotateX(30deg);", ""), 300.0, 300.0);
    let mut expected = tiny_skia::Pixmap::new(300, 300).unwrap();
    reference_renderer.render(&mut reference_doc, &mut expected, 1.0);
    let count = differing(&pixels, &expected);
    assert!(count < 40, "{count} pixels differ");
    let (actual, wanted) = (rect(&doc, "c"), rect(&reference_doc, "c"));
    assert!(actual.iter().zip(wanted).all(|(a, e)| (a - e).abs() < 0.6), "{actual:?} vs {wanted:?}");
}

fn matrix_of(value: &str) -> crate::types::Matrix4 {
    let mut style = crate::types::ComputedStyle::default();
    style.effects.css_transform = crate::css::parse_css_transform_checked(value)
        .unwrap_or_else(|| panic!("{value} parses"));
    crate::renderer::display_list_builder::transform_matrix4(&style, 100.0, 100.0, &crate::types::TransformCtx {
        font_px: 16.0, root_font_px: 16.0, viewport_w: 800.0, viewport_h: 600.0,
    })
}

/// css-transforms-2 §16: 3D primitives interpolate per function (rotate3d
/// about a shared axis, perspective by its reciprocal depth) and otherwise
/// through 4x4 decomposition with quaternion slerp. Expected matrices are
/// Chrome 154's `getComputedStyle` of paused Web Animations
/// (`$S/anim2/t3d.html`).
#[test]
fn three_d_transform_functions_interpolate_like_chrome() {
    use crate::types::animation_helpers::interpolate_property_value as lerp;
    let cases: &[(&str, &str, f32, [f32; 16])] = &[
        ("rotateY(0deg)", "rotateY(60deg)", 0.5,
            [0.866025, 0.0, -0.5, 0.0, 0.0, 1.0, 0.0, 0.0, 0.5, 0.0, 0.866025, 0.0, 0.0, 0.0, 0.0, 1.0]),
        ("rotateX(0deg)", "rotateY(90deg)", 0.5,
            [0.707107, 0.0, -0.707107, 0.0, 0.0, 1.0, 0.0, 0.0, 0.707107, 0.0, 0.707107, 0.0, 0.0, 0.0, 0.0, 1.0]),
        ("rotateX(90deg)", "rotateY(90deg)", 0.5,
            [0.666667, 0.333333, -0.666667, 0.0, 0.333333, 0.666667, 0.666667, 0.0, 0.666667, -0.666667, 0.333333, 0.0, 0.0, 0.0, 0.0, 1.0]),
        ("perspective(100px)", "perspective(400px)", 0.5,
            [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, -0.00625, 0.0, 0.0, 0.0, 1.0]),
        ("perspective(100px) rotateY(0deg)", "perspective(100px) rotateY(60deg)", 0.5,
            [0.866025, 0.0, -0.5, 0.005, 0.0, 1.0, 0.0, 0.0, 0.5, 0.0, 0.866025, -0.00866025, 0.0, 0.0, 0.0, 1.0]),
        ("translateX(10px)", "translate3d(20px,30px,40px)", 0.5,
            [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 15.0, 15.0, 20.0, 1.0]),
        ("translateZ(10px)", "translate(20px,30px)", 0.5,
            [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 10.0, 15.0, 5.0, 1.0]),
        ("scale(2)", "scale3d(1,2,3)", 0.5,
            [1.5, 0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 0.0, 1.0]),
        ("scaleZ(3)", "scale(2)", 0.5,
            [1.5, 0.0, 0.0, 0.0, 0.0, 1.5, 0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 0.0, 1.0]),
        ("rotate(90deg)", "rotateX(90deg)", 0.5,
            [0.666667, 0.666667, 0.333333, 0.0, -0.666667, 0.333333, 0.666667, 0.0, 0.333333, -0.666667, 0.666667, 0.0, 0.0, 0.0, 0.0, 1.0]),
        ("rotate3d(1,1,0,0deg)", "rotate3d(1,1,0,90deg)", 0.5,
            [0.853553, 0.146447, -0.5, 0.0, 0.146447, 0.853553, 0.5, 0.0, 0.5, -0.5, 0.707107, 0.0, 0.0, 0.0, 0.0, 1.0]),
        ("rotate3d(1,1,0,90deg)", "rotate3d(2,2,0,180deg)", 0.5,
            [0.146447, 0.853553, -0.5, 0.0, 0.853553, 0.146447, 0.5, 0.0, 0.5, -0.5, -0.707107, 0.0, 0.0, 0.0, 0.0, 1.0]),
        ("none", "rotateX(90deg)", 0.25,
            [1.0, 0.0, 0.0, 0.0, 0.0, 0.92388, 0.382683, 0.0, 0.0, -0.382683, 0.92388, 0.0, 0.0, 0.0, 0.0, 1.0]),
        ("translateZ(0px) rotateY(0deg)", "scale(2) rotateY(90deg)", 0.5,
            [0.707107, 0.0, -0.707107, 0.0, 0.0, 1.5, 0.0, 0.0, 1.06066, 0.0, 1.06066, 0.0, 0.0, 0.0, 0.0, 1.0]),
        ("matrix3d(1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1)", "rotateY(90deg) translateZ(100px)", 0.5,
            [0.707107, 0.0, -0.707107, 0.0, 0.0, 1.0, 0.0, 0.0, 0.707107, 0.0, 0.707107, 0.0, 50.0, 0.0, 0.0, 1.0]),
        ("perspective(200px) translateZ(0px)", "perspective(200px) translateZ(100px)", 0.5,
            [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, -0.005, 0.0, 0.0, 50.0, 0.75]),
        ("rotateY(0deg)", "perspective(100px) rotateY(60deg)", 0.5,
            [0.866025, 0.0, -0.5, 0.0025, 0.0, 1.0, 0.0, 0.0, 0.5, 0.0, 0.866025, -0.00433013, 0.0, 0.0, 0.0, 1.0]),
        ("perspective(100px)", "none", 0.5,
            [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, -0.005, 0.0, 0.0, 0.0, 1.0]),
        ("translate(10px, 20px) rotate(30deg)", "rotateY(45deg) scale(2)", 0.3,
            [1.17474, 0.468302, -0.301138, 0.0, -0.468302, 1.21138, 0.0569852, 0.0, 0.231645, 0.0438348, 0.971812, 0.0, 7.0, 14.0, 0.0, 1.0]),
    ];
    for (from, to, t, expected) in cases {
        let sample = lerp("transform", from, to, *t);
        let actual = matrix_of(&sample);
        assert!(actual.iter().zip(expected).all(|(a, e)| (a - e).abs() < 1e-4),
            "{from} -> {to} at {t}: {sample} = {actual:?}");
    }
    // Matching functions keep their spelling.
    assert_eq!(lerp("transform", "rotateY(0deg)", "rotateY(60deg)", 0.5), "rotateY(30deg)");
    assert_eq!(lerp("transform", "perspective(100px)", "perspective(400px)", 0.5), "perspective(160px)");
}

#[test]
fn matching_matrix_primitives_preserve_following_rotation_turns() {
    use crate::types::animation_helpers::interpolate_property_value as lerp;
    let cases = [
        (
            "matrix(1,0,0,1,0,0) rotate(0deg)",
            "matrix(2,0,0,2,0,0) rotate(360deg)",
            "scale(1.5) rotate(180deg)",
        ),
        (
            "none",
            "matrix(2,0,0,2,0,0) rotate(360deg)",
            "scale(1.5) rotate(180deg)",
        ),
        (
            "matrix3d(1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1) rotate(0deg)",
            "matrix3d(2,0,0,0,0,2,0,0,0,0,3,0,0,0,0,1) rotate(360deg)",
            "scale3d(1.5,1.5,2) rotate(180deg)",
        ),
    ];
    for (from, to, midpoint) in cases {
        let sample = lerp("transform", from, to, 0.5);
        let expected = matrix_of(midpoint);
        assert!(matrix_of(&sample).iter().zip(expected).all(|(a, b)| (a - b).abs() < 1e-5),
            "{from} -> {to}: {sample}");
    }
}

#[test]
fn different_3d_rotations_interpolate_stably_at_a_half_turn() {
    use crate::types::animation_helpers::{decompose_matrix4, interpolate_property_value as lerp, recompose_matrix4};
    let from = "rotate3d(1,1,0,90deg)";
    let cases = [
        ("rotate3d(0,1,1,180deg)", "rotate3d(.3365568,.8125199,.4759632,129.094547486deg)"),
        ("rotate3d(0,1,-1,180deg)", "rotate3d(.3365568,.8125199,-.4759632,129.094547486deg)"),
        ("rotate3d(0,-1,-1,180deg)", "rotate3d(.3365568,.8125199,.4759632,129.094547486deg)"),
    ];
    for (to, midpoint) in cases {
        let matrix = matrix_of(to);
        let recomposed = recompose_matrix4(&decompose_matrix4(&matrix).unwrap()).unwrap();
        assert!(recomposed.iter().zip(matrix).all(|(a, b)| (a - b).abs() < 1e-6), "{to}");
        let sample = lerp("transform", from, to, 0.5);
        let expected = matrix_of(midpoint);
        assert!(matrix_of(&sample).iter().zip(expected).all(|(a, b)| (a - b).abs() < 1e-5),
            "{from} -> {to}: {sample}");
    }
}

/// A card flip: `transition: transform` from `rotateY(0)` to `rotateY(180deg)`
/// starts (3D values are no longer treated as discrete) and samples the angle.
#[test]
fn transform_transition_between_3d_rotations_samples_the_angle() {
    let mut doc = crate::html::parse_html("<style>#p{perspective:400px}\
        #c{width:100px;height:100px;transform:rotateY(0deg);transition:transform 1s linear}</style>\
        <div id=p><div id=c></div></div>");
    crate::layout::LayoutEngine::new().layout(&mut doc, 400.0);
    let id = doc.get_element_by_id("c").unwrap();
    let start = std::time::Instant::now();
    doc.sync_transitions(start);
    crate::css::apply_property(std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style),
        "transform", "rotateY(180deg)");
    doc.sync_transitions(start);
    doc.tick_animations(start + std::time::Duration::from_millis(500));
    let sample = doc.animation_overrides.get(&id)
        .and_then(|values| values.iter().find(|(name, _)| name == "transform")).map(|(_, value)| value.clone());
    assert_eq!(sample.as_deref(), Some("rotateY(90deg)"));
}
