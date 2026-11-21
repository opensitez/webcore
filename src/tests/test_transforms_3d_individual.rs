//! css-transforms-2 §6 3D forms of the individual transform properties
//! (`translate` z, `scale` z, `rotate` about an axis), their interpolation and
//! composition, 3D `animation-composition: accumulate` of transform lists,
//! font-relative `perspective()` depths, and scrollIntoView on 3D-transformed
//! targets. Expected values are WPT `css-transforms/parsing/*-computed.html`
//! and Chrome 154 (`$S/p3d/a.html`, `b.html`).

use crate::layout::LayoutEngine;
use crate::html::parse_html;
use std::time::Instant;

fn computed(css: &str, property: &str) -> String {
    let mut doc = parse_html(&format!("<style>#b {{ width: 100px; height: 100px; {css} }}</style><div id=b></div>"));
    LayoutEngine::new().layout(&mut doc, 800.0);
    let id = doc.get_element_by_id("b").unwrap();
    doc.computed_style_property(id, property)
}

#[test]
fn individual_transform_3d_forms_compute_like_wpt() {
    for (property, value, expected) in [
        ("rotate", "100 200 300 400grad", "100 200 300 360deg"),
        ("rotate", "400grad 100 200 300", "100 200 300 360deg"),
        ("rotate", "0 0 0 400grad", "0 0 0 360deg"),
        ("rotate", "x 400grad", "x 360deg"),
        ("rotate", "400grad x", "x 360deg"),
        ("rotate", "0.5 0 0 400grad", "x 360deg"),
        ("rotate", "y 400grad", "y 360deg"),
        ("rotate", "0 0.5 0 400grad", "y 360deg"),
        ("rotate", "-0.5 0 0 400grad", "x -360deg"),
        ("rotate", "0 -1 0 400grad", "y -360deg"),
        ("rotate", "400grad z", "360deg"),
        ("rotate", "0 0 0.5 400grad", "360deg"),
        ("rotate", "0 0 -1 400grad", "-360deg"),
        ("rotate", "Y 30deg", "y 30deg"),
        ("rotate", "30deg 0 1 0", "y 30deg"),
        ("translate", "100px 200px 0px", "100px 200px"),
        ("translate", "100px 0px 300px", "100px 0px 300px"),
        ("translate", "100px 0px 0px", "100px"),
        ("translate", "100px 200px 300px", "100px 200px 300px"),
        ("translate", "100% 0% 200px", "100% 0% 200px"),
        ("translate", "0em 0em 100px", "0px 0px 100px"),
        ("translate", "1px 2px 0", "1px 2px"),
        ("scale", "100 100 1", "100"),
        ("scale", "100 200 1", "100 200"),
        ("scale", "100 200 300", "100 200 300"),
        ("scale", "100 100 2", "100 100 2"),
        ("scale", "100% 200% 300%", "1 2 3"),
    ] {
        assert_eq!(computed(&format!("{property}: {value}"), property), expected, "{property}: {value}");
    }
    for (property, invalid) in [
        ("rotate", "100 400deg"), ("rotate", "100 200 400deg"), ("rotate", "100 200 300 500 400deg"),
        ("rotate", "x y 45deg"), ("rotate", "45deg x y"), ("rotate", "z"), ("rotate", "1 2 3"),
        ("rotate", "w 45deg"), ("translate", "100px 200px 300%"),
        ("translate", "100px 200px calc(30px + 30%)"), ("scale", "100 200 300 400"),
    ] {
        assert!(!crate::css::supports_condition_matches(&format!("({property}: {invalid})")), "{property}: {invalid}");
        assert_eq!(computed(&format!("{property}: {invalid}"), property), "none", "{property}: {invalid}");
    }
}

#[test]
fn individual_3d_transforms_project_under_perspective_like_chrome() {
    // Chrome 154: `rotate: y 30deg` paints exactly like `transform:
    // rotateY(30deg)`; `translate: 0 0 50px` under `perspective:200px`
    // magnifies by 4/3; a z scale leaves the z=0 plane alone.
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<style>body{margin:0}.p{position:absolute;top:0;width:300px;height:300px;perspective:200px}\
        .p>div{width:100px;height:100px;margin:50px;background:red}</style>\
        <div class=p style='left:0'><div id=a style='rotate:y 30deg'></div></div>\
        <div class=p style='left:300px'><div id=b style='transform:rotateY(30deg)'></div></div>\
        <div class=p style='left:600px;top:300px'><div id=c style='translate:0 0 50px;scale:1 1 2'></div></div>", 1000.0);
    let rect = |name: &str| {
        let r = doc.get_bounding_client_rect(doc.get_element_by_id(name).unwrap()).unwrap();
        [r.x, r.y, r.right(), r.bottom()]
    };
    for (name, expected) in [("a", [43.37, 35.71, 144.05, 150.0]), ("b", [343.37, 35.71, 444.05, 150.0]),
        ("c", [616.67, 316.67, 750.0, 450.0])] {
        let actual = rect(name);
        assert!(actual.iter().zip(expected).all(|(a, e)| (a - e).abs() < 0.6), "{name}: {actual:?} vs {expected:?}");
    }
}

#[test]
fn font_relative_perspective_function_depths_project() {
    // Chrome 154: `perspective(10em)` at 10px is a 100px depth, so
    // `translateZ(50px)` doubles the box.
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<style>body{margin:0}#b{margin:100px;width:100px;height:100px;font-size:10px;\
        transform:perspective(10em) translateZ(50px)}</style><div id=b></div>", 800.0);
    let id = doc.get_element_by_id("b").unwrap();
    let r = doc.get_bounding_client_rect(id).unwrap();
    assert!((r.w - 200.0).abs() < 0.6 && (r.h - 200.0).abs() < 0.6, "{r:?}");
    let matrix = doc.computed_style_property(id, "transform");
    assert!(matrix.starts_with("matrix3d(") && matrix.contains("-0.01"), "{matrix}");
}

fn sampled(property: &str, from: &str, to: &str, composition: &str, base: &str) -> String {
    let base = if base.is_empty() { String::new() } else { format!("{property}: {base};") };
    let mut doc = parse_html(&format!(
        "<style>@keyframes effect {{ from {{ {property}: {from} }} to {{ {property}: {to} }} }}
        #box {{ width: 100px; height: 100px; {base} animation: effect 1s linear -.5s paused;
            animation-composition: {composition}; }}</style><div id=box></div>"));
    LayoutEngine::new().layout(&mut doc, 800.0);
    let id = doc.get_element_by_id("box").unwrap();
    doc.tick_animations(Instant::now());
    let restore = crate::css::apply_animation_overrides_scoped(&mut doc.root, &doc.animation_overrides);
    LayoutEngine::new().layout(&mut doc, 800.0);
    let actual = doc.computed_style_property(id, property);
    crate::css::restore_animation_overrides(&mut doc.root, restore);
    actual
}

fn assert_close(actual: &str, expected: &str, what: &str) {
    let numbers = |value: &str| crate::css::numeric_components(value).iter().map(|t| t.value).collect::<Vec<_>>();
    let words = |value: &str| value.split(|c: char| !c.is_ascii_alphabetic()).filter(|w| !w.is_empty())
        .map(str::to_owned).collect::<Vec<_>>();
    let (a, e) = (numbers(actual), numbers(expected));
    assert!(a.len() == e.len() && a.iter().zip(&e).all(|(a, e)| (a - e).abs() < 2e-3) && words(actual) == words(expected),
        "{what}: {actual} vs {expected}");
}

#[test]
fn individual_3d_transforms_interpolate_and_compose_like_chrome() {
    // Chrome 154 computed values halfway through paused animations.
    for (property, from, to, composition, base, expected) in [
        ("rotate", "x 0deg", "x 90deg", "replace", "", "x 45deg"),
        ("rotate", "none", "y 90deg", "replace", "", "y 45deg"),
        ("rotate", "x 90deg", "y 90deg", "replace", "", "0.707107 0.707107 0 70.5288deg"),
        ("rotate", "45deg", "x 90deg", "replace", "", "0.879465 0 0.475963 52.4834deg"),
        ("rotate", "1 1 0 90deg", "2 2 0 30deg", "replace", "", "0.707107 0.707107 0 60deg"),
        ("rotate", "none", "90deg", "replace", "", "45deg"),
        ("translate", "0px", "0px 0px 100px", "replace", "", "0px 0px 50px"),
        ("scale", "1", "1 1 3", "replace", "", "1 1 2"),
        ("rotate", "x 20deg", "x 20deg", "add", "x 10deg", "x 30deg"),
        ("rotate", "y 90deg", "y 90deg", "add", "x 90deg", "0.57735 0.57735 0.57735 120deg"),
        ("rotate", "y 90deg", "y 90deg", "accumulate", "x 90deg", "0.57735 0.57735 0.57735 120deg"),
        ("translate", "0 0 10px", "0 0 10px", "add", "5px 0 7px", "5px 0px 17px"),
        ("scale", "1 1 2", "1 1 2", "add", "1 1 3", "1 1 6"),
        ("scale", "1 1 2", "1 1 2", "accumulate", "1 1 3", "1 1 6"),
    ] {
        assert_close(&sampled(property, from, to, composition, base), expected,
            &format!("{property}: {base} {composition} {from} -> {to}"));
    }
}

#[test]
fn three_d_transform_lists_accumulate_like_chrome() {
    for (base, effect, expected) in [
        ("rotateX(10deg)", "rotateX(20deg)", "matrix3d(1, 0, 0, 0, 0, 0.866025, 0.5, 0, 0, -0.5, 0.866025, 0, 0, 0, 0, 1)"),
        ("translate3d(10px,20px,30px)", "translate3d(1px,2px,3px)", "matrix3d(1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 11, 22, 33, 1)"),
        ("scale3d(3,3,3)", "scale3d(2,2,2)", "matrix3d(4, 0, 0, 0, 0, 4, 0, 0, 0, 0, 4, 0, 0, 0, 0, 1)"),
        ("rotateX(30deg)", "rotateY(30deg)",
            "matrix3d(0.866025, 0.25, -0.433013, 0, 0, 0.866025, 0.5, 0, 0.5, -0.433013, 0.75, 0, 0, 0, 0, 1)"),
        ("scale(2)", "translateZ(10px)", "matrix3d(2, 0, 0, 0, 0, 2, 0, 0, 0, 0, 1, 0, 0, 0, 10, 1)"),
        ("rotate3d(2,2,0,10deg)", "rotate3d(1,1,0,20deg)",
            "matrix3d(0.933013, 0.0669873, -0.353553, 0, 0.0669873, 0.933013, 0.353553, 0, 0.353553, -0.353553, 0.866025, 0, 0, 0, 0, 1)"),
        ("perspective(200px)", "perspective(100px)", "matrix3d(1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, -0.015, 0, 0, 0, 1)"),
        ("rotateX(10deg) translateZ(10px)", "rotateX(20deg) translateZ(5px)",
            "matrix3d(1, 0, 0, 0, 0, 0.866025, 0.5, 0, 0, -0.5, 0.866025, 0, 0, -7.5, 12.9904, 1)"),
    ] {
        assert_close(&sampled("transform", effect, effect, "accumulate", base), expected,
            &format!("{base} accumulate {effect}"));
    }
}

#[test]
fn scroll_into_view_aligns_the_projected_border_box() {
    // Chrome 154: the target lies at 500px in its scroller, but
    // `translateY(300px) rotateX(60deg)` draws it 50px tall at 825px, and
    // scrollIntoView aligns that box (CSSOM View: the bounding border box is
    // getBoundingClientRect()).
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<style>body{margin:0}#s{position:absolute;left:400px;top:0;width:200px;\
        height:200px;overflow:auto}#t{margin-top:500px;margin-left:20px;width:100px;height:100px;\
        transform:translateY(300px) rotateX(60deg)}#u{height:2000px}</style>\
        <div id=s><div id=t></div><div id=u></div></div>", 1000.0);
    let target = doc.get_element_by_id("t").unwrap();
    doc.scroll_into_view(target);
    let scroller = doc.get_element_by_id("s").unwrap();
    let top = doc.element_scroll_top(scroller);
    assert!((top - 825.0).abs() < 0.6, "scrollTop {top}");
}

#[test]
fn individual_transform_specified_values_serialize_like_wpt() {
    for (property, value, expected) in [
        ("rotate", "400grad 100 200 300", "100 200 300 400grad"),
        ("rotate", "0 0 0 400grad", "0 0 0 400grad"),
        ("rotate", "400grad x", "x 400grad"),
        ("rotate", "0.5 0 0 400grad", "x 400grad"),
        ("rotate", "-1 0 0 400grad", "x -400grad"),
        ("rotate", "0 -0.5 0 400grad", "y -400grad"),
        ("rotate", "400grad z", "400grad"),
        ("rotate", "0 0 -0.5 400grad", "-400grad"),
        ("translate", "100px 0px", "100px"),
        ("translate", "100px 0%", "100px 0%"),
        ("translate", "100px 200px 0px", "100px 200px"),
        ("translate", "100px 0px 300px", "100px 0px 300px"),
        ("translate", "100px 0px 0px", "100px"),
        ("translate", "0em 0em 100px", "0em 0em 100px"),
        ("translate", "0", "0px"),
        ("translate", "1px 2px 0", "1px 2px"),
        ("scale", "1%", "0.01"),
        ("scale", "100% 100%", "1"),
        ("scale", "100 100 1", "100"),
        ("scale", "-100% -100% 1", "-1"),
        ("scale", "100% 200% 1", "1 2"),
        ("scale", "100 100 2", "100 100 2"),
        ("scale", "100% 200% 300%", "1 2 3"),
    ] {
        let doc = parse_html(&format!("<div id=b style='{property}: {value}'></div>"));
        let id = doc.get_element_by_id("b").unwrap();
        assert_eq!(doc.get_style_property(id, property).as_deref(), Some(expected), "{property}: {value}");
    }
}

#[test]
fn perspective_and_preserve_3d_establish_containing_blocks_like_chrome() {
    // Chrome 154 (`$S/p3d/cb.html`): absolute and fixed children of each box
    // sit at its padding box (110, top + 10), even when `overflow:hidden`
    // flattens `preserve-3d`; a non-replaced inline establishes nothing.
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<style>body{margin:0}.c{margin-left:100px;margin-top:50px;width:200px;height:100px}\
        .a{position:absolute;left:10px;top:10px;width:20px;height:20px}.f{position:fixed;left:10px;top:10px;width:20px;height:20px}</style>\
        <div class=c style='perspective:100px'><div class=a id=a1></div><div class=f id=f1></div></div>\
        <div class=c style='transform-style:preserve-3d'><div class=a id=a2></div><div class=f id=f2></div></div>\
        <div class=c style='will-change:perspective'><div class=a id=a3></div><div class=f id=f3></div></div>\
        <div class=c style='will-change:transform-style'><div class=a id=a4></div><div class=f id=f4></div></div>\
        <div class=c style='transform-style:preserve-3d;overflow:hidden'><div class=a id=a5></div><div class=f id=f5></div></div>\
        <div class=c style='display:inline;transform-style:preserve-3d'><span class=a id=a6></span><span class=f id=f6></span></div>", 1000.0);
    for (index, top) in [60.0, 210.0, 360.0, 510.0, 660.0].into_iter().enumerate() {
        for kind in ["a", "f"] {
            let name = format!("{kind}{}", index + 1);
            let r = doc.get_bounding_client_rect(doc.get_element_by_id(&name).unwrap()).unwrap();
            assert!((r.x - 110.0).abs() < 0.6 && (r.y - top).abs() < 0.6, "{name}: {r:?}");
        }
    }
    for name in ["a6", "f6"] {
        let r = doc.get_bounding_client_rect(doc.get_element_by_id(name).unwrap()).unwrap();
        assert!((r.x - 10.0).abs() < 0.6 && (r.y - 10.0).abs() < 0.6, "{name}: {r:?}");
    }
}

#[test]
fn hit_testing_reaches_planes_projected_beyond_their_layout_bounds() {
    // `translateZ(50px)` under `perspective:100px` (origin top left) doubles
    // the child, so it covers 0..200 although every layout box ends at 100.
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<style>body{margin:0}#p{width:100px;height:100px;perspective:100px;\
        perspective-origin:0 0}#c{width:100px;height:100px;transform:translateZ(50px);transform-origin:0 0}\
        #d{width:100px;height:100px;translate:0 0 50px;transform-origin:0 0}</style>\
        <div id=p><div id=c></div></div><div style='height:300px'></div>\
        <div id=p style='position:absolute;left:400px;top:0'><div id=d></div></div>", 1000.0);
    assert_eq!(doc.element_from_point(150.0, 150.0), doc.get_element_by_id("c"));
    assert_eq!(doc.element_from_point(550.0, 190.0), doc.get_element_by_id("d"));
}

#[test]
fn preserve_3d_siblings_paint_back_to_front_by_depth() {
    // Chrome 154 (`$S/p3d/sort.html`): the near plane (first in tree order)
    // covers the far one; the perpendicular plane between them shows in
    // its gap (blue 82-127, green 128-133, red 134-228 on row 150).
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<style>body{margin:0}#s{position:absolute;left:50px;top:50px;width:200px;\
        height:200px;perspective:400px}#c{width:200px;height:200px;transform-style:preserve-3d;transform:rotateY(30deg)}\
        #c>div{position:absolute;left:50px;top:50px;width:100px;height:100px}\
        #n{transform:translateZ(60px);background:rgb(255,0,0)}#f{transform:translateZ(-60px);background:rgb(0,0,255)}\
        #m{transform:rotateY(90deg);background:rgb(0,255,0)}</style>\
        <div id=s><div id=c><div id=n></div><div id=m></div><div id=f></div></div></div>", 300.0);
    let mut pm = tiny_skia::Pixmap::new(300, 300).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let rgb = |x: u32| { let p = pm.pixel(x, 150).unwrap(); (p.red(), p.green(), p.blue()) };
    for x in [90, 110, 120] { assert_eq!(rgb(x), (0, 0, 255), "far plane at {x}"); }
    assert_eq!(rgb(131), (0, 255, 0), "perpendicular plane at 131");
    for x in [140, 150, 200, 220] { assert_eq!(rgb(x), (255, 0, 0), "near plane at {x}"); }
    // Hit testing takes the same order: the near plane wins where it covers.
    let id = |name: &str| doc.get_element_by_id(name);
    assert_eq!(doc.element_from_point(150.0, 150.0), id("n"));
    assert_eq!(doc.element_from_point(200.0, 150.0), id("n"));
    assert_eq!(doc.element_from_point(100.0, 150.0), id("f"));
}
