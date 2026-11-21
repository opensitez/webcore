//! css-transforms-2 §6 3D rendering beyond a single plane: the parent's
//! `perspective` in hit testing and client rects, `preserve-3d` rendering
//! contexts (accumulated 4x4 matrices), and projection layers that hold
//! content which lies off the surface before projection. Expected values are
//! Chrome 154's (`$S/transforms3d/scroll.html`, `off.html`).

fn rect_of(doc: &crate::Document, id: &str) -> [f32; 4] {
    let r = doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    [r.x, r.y, r.right(), r.bottom()]
}

fn assert_rect(actual: [f32; 4], expected: [f32; 4], what: &str) {
    assert!(actual.iter().zip(expected).all(|(a, e)| (a - e).abs() < 0.6), "{what}: {actual:?} vs {expected:?}");
}

const SCENE: &str = "<style>body{margin:0}#s{position:absolute;left:0;top:0;width:400px;height:200px;\
    overflow:auto;perspective:100px}#c{margin-left:100px;margin-top:100px;width:100px;height:100px;\
    transform:translateZ(-100px);background:green}#sp{height:1000px}\
    #p{position:absolute;left:500px;top:0;width:300px;height:300px;perspective:200px;transform-style:preserve-3d}\
    #q{width:200px;height:200px;margin:50px;transform:rotateY(30deg);transform-style:preserve-3d;background:#ccc}\
    #r{width:100px;height:100px;margin:50px;transform:rotateY(30deg);background:red}</style>\
    <div id=s><div id=c></div><div id=sp></div></div>\
    <div id=p><div id=q><div id=r></div></div></div>\
    <div style='position:absolute;left:0;top:400px;width:300px;height:300px;perspective:200px'>\
    <div style='width:200px;height:200px;margin:50px;transform:rotateY(30deg)'>\
    <div id=r2 style='width:100px;height:100px;margin:50px;transform:rotateY(30deg)'></div></div></div>";

#[test]
fn preserve_3d_accumulates_the_4x4_matrices_of_its_context() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(SCENE, 1000.0);
    // Chrome: the inner plane turns 60deg in the shared context, so it is
    // narrower than the flattened one (r2, 107.95-183.84 at x offset 0).
    assert_rect(rect_of(&doc, "q"), [534.53, 16.67, 719.28, 283.33], "q");
    assert_rect(rect_of(&doc, "r"), [618.09, 22.37, 670.55, 150.0], "r");
    assert_rect(rect_of(&doc, "r2"), [107.95, 437.86, 183.84, 550.0], "flat r2");
    let id = |name: &str| doc.get_element_by_id(name);
    assert_eq!(doc.element_from_point(640.0, 100.0), id("r"), "inside the 60deg plane");
    assert_ne!(doc.element_from_point(678.0, 100.0), id("r"), "where only the flattened plane lies");
    assert_eq!(doc.element_from_point(600.0, 200.0), id("q"));
}

#[test]
fn preserve_3d_paints_children_from_their_accumulated_plane() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(SCENE, 1000.0);
    let mut pm = tiny_skia::Pixmap::new(1000, 700).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let red = |x: u32, y: u32| { let p = pm.pixel(x, y).unwrap(); p.red() > 200 && p.green() < 60 };
    assert!(red(644, 90), "inside the 60deg plane");
    assert!(!red(678, 100), "the flattened plane would cover this");
    assert!(!red(612, 90), "left of the 60deg plane");
    // The parent's plane still paints around it.
    let p = pm.pixel(560, 200).unwrap();
    assert!((p.red(), p.green(), p.blue()) == (204, 204, 204), "{p:?}");
}

#[test]
fn parent_perspective_applies_to_hit_testing_and_client_rects() {
    // Chrome: `perspective:200px; perspective-origin:0 0` over a
    // `rotateY(45deg)` child at (50,50) spans x 78.53-115.02, y 42.49-182.21.
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<style>body{margin:0}</style><div style='position:absolute;left:0;\
        top:0;width:300px;height:200px;perspective:200px;perspective-origin:0 0'><div id=c \
        style='margin:50px 0 0 50px;width:100px;height:100px;transform:rotateY(45deg)'></div></div>", 800.0);
    assert_rect(rect_of(&doc, "c"), [78.53, 42.49, 115.02, 182.21], "c");
    let c = doc.get_element_by_id("c");
    for (x, y, inside) in [(80.0, 65.0, true), (80.0, 55.0, false), (80.0, 175.0, true),
        (80.0, 185.0, false), (110.0, 50.0, true), (118.0, 100.0, false), (75.0, 100.0, false)]
    {
        assert_eq!(doc.element_from_point(x, y) == c, inside, "hit ({x},{y})");
    }
}

#[test]
fn perspective_origin_stays_on_a_scrolling_parent_box() {
    // Chrome: `translateZ(-100px)` under `perspective:100px` halves about the
    // scroller's centre (200,100), before and after `scrollTop = 100`.
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(SCENE, 1000.0);
    assert_rect(rect_of(&doc, "c"), [150.0, 100.0, 200.0, 150.0], "unscrolled");
    let scroller = doc.get_element_by_id("s").unwrap();
    doc.element_scroll_to(scroller, 0.0, 100.0);
    assert_rect(rect_of(&doc, "c"), [150.0, 50.0, 200.0, 100.0], "scrolled");
    assert_eq!(doc.element_from_point(175.0, 75.0), doc.get_element_by_id("c"));
    assert_eq!(doc.element_from_point(125.0, 75.0), Some(scroller));
}

#[test]
fn a_projection_keeps_content_that_is_off_the_surface_before_projection() {
    // The plane spans x -600..300 and is halved toward x = 300 (Chrome:
    // -151.97..300), so content at x < 0 lands on the 300px surface.
    let html = "<style>body{margin:0;background:#fff}</style><div style='position:absolute;left:0;top:0;\
        width:300px;height:200px;perspective:100px;perspective-origin:300px 100px'><div id=c \
        style='position:absolute;left:-600px;top:0;width:900px;height:200px;background:#0f0;\
        transform:translateZ(-100px) rotateX(0.5deg)'></div></div>";
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(html, 300.0);
    assert_rect(rect_of(&doc, "c"), [-151.97, 50.22, 300.0, 150.22], "c");
    let mut pm = tiny_skia::Pixmap::new(300, 200).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    for x in [5u32, 60, 140, 250] {
        let p = pm.pixel(x, 100).unwrap();
        assert!(p.green() > 200 && p.red() < 60, "x={x}: {p:?}");
    }
    let above = pm.pixel(20, 40).unwrap();
    assert!(above.red() > 200, "above the plane: {above:?}");
}

#[test]
fn a_projection_keeps_descendants_that_are_off_the_surface_before_projection() {
    // A small grandchild at x -250..-150 is outside the unprojected band but
    // lands at about x 25..75 once the plane is halved toward x = 300.
    let html = "<style>body{margin:0;background:#fff}</style><div style='position:absolute;left:0;top:0;\
        width:300px;height:200px;perspective:100px;perspective-origin:300px 100px'><div \
        style='position:absolute;left:-600px;top:0;width:900px;height:200px;\
        transform:translateZ(-100px) rotateX(0.5deg)'><div style='position:absolute;left:350px;top:50px;\
        width:100px;height:100px;background:#00f'></div></div></div>";
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(html, 300.0);
    let mut pm = tiny_skia::Pixmap::new(300, 200).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let p = pm.pixel(50, 100).unwrap();
    assert!(p.blue() > 200 && p.red() < 60, "{p:?}");
}

#[test]
fn preserve_3d_plane_splits_keep_paint_scopes_balanced() {
    // Positioned, z-indexed and inline-block participants each close and
    // reopen their parent's projection layer; every scope must still nest.
    let html = "<style>body{margin:0}#p{position:absolute;left:50px;top:20px;width:300px;height:300px;\
        perspective:300px}#q{width:250px;height:250px;transform:rotateY(25deg);transform-style:preserve-3d;\
        background:#ccc}.c{width:60px;height:60px;transform:rotateX(30deg);background:#f00}</style>\
        <div id=p><div id=q>text <span class=c style='display:inline-block'></span>\
        <div class=c style='position:relative;z-index:2'></div><div class=c style='position:absolute;\
        left:150px;top:150px'></div><div class=c></div></div></div>";
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(html, 500.0);
    let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 500.0, 400.0);
    use crate::renderer::display_list::PaintCmd;
    let mut stack = Vec::new();
    let mut splits = 0;
    for cmd in &list.commands {
        let push = match cmd {
            PaintCmd::PushClip { .. } | PaintCmd::PushClipPath { .. } | PaintCmd::PushClipSvgPath { .. } => Some(0),
            PaintCmd::PushOpacity { .. } => Some(1),
            PaintCmd::BeginStackingContext { .. } => Some(2),
            PaintCmd::PushTransform { .. } => Some(4),
            PaintCmd::PushFilter { .. } => Some(5),
            _ => None,
        };
        let pop = match cmd {
            PaintCmd::PopClip => Some(0), PaintCmd::PopOpacity => Some(1),
            PaintCmd::EndStackingContext => Some(2), PaintCmd::PopTransform => Some(4),
            PaintCmd::PopFilter => Some(5), _ => None,
        };
        if let PaintCmd::PushFilter { filters } = cmd && filters.first().is_some_and(|f| f.0 == 10) {
            splits += 1;
        }
        if let Some(kind) = push { stack.push(kind); }
        if let Some(kind) = pop { assert_eq!(stack.pop(), Some(kind), "unbalanced scopes in {:?}", list.commands); }
    }
    assert!(stack.is_empty());
    assert!(splits >= 5, "each participant has its own plane: {splits}");
}

#[test]
fn scrolling_a_perspective_parent_reprojects_its_children() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(SCENE, 1000.0);
    let mut pm = tiny_skia::Pixmap::new(1000, 700).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let green = |pm: &tiny_skia::Pixmap, x: u32, y: u32| { let p = pm.pixel(x, y).unwrap(); p.green() > 100 && p.red() < 60 };
    assert!(green(&pm, 175, 125) && !green(&pm, 175, 75));
    let scroller = doc.get_element_by_id("s").unwrap();
    doc.element_scroll_to(scroller, 0.0, 100.0);
    // As the host does after an element scroll moves (browser_view).
    renderer.invalidate_scroll_display_list();
    renderer.render(&mut doc, &mut pm, 1.0);
    // Chrome: (150,50)-(200,100) after scrollTop = 100.
    assert!(green(&pm, 175, 75), "re-projected about the fixed origin");
    assert!(!green(&pm, 175, 125));
}

/// css-transforms-2 §6: a `preserve-3d` child whose whole subtree lies behind
/// its parent's plane paints before that plane, also when the child is an
/// empty `preserve-3d` box (WPT `preserve3d-and-flattening-z-order-005`), and
/// depth is measured along the parent's normal after its own transform
/// (WPT `transform3d-sorting-005`: `translateZ(10px)` under `rotateX(180deg)`).
#[test]
fn planes_behind_the_parent_paint_before_its_content() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<style>body{margin:0}div{width:100px;height:100px}\
        .o{transform-style:preserve-3d}.s{transform-style:preserve-3d;transform:translateZ(-10px);\
        background:rgb(255,0,0);margin-top:-100px}.f{background:rgb(0,128,0)}\
        #r{transform-style:preserve-3d;transform:rotateX(180deg);background:rgb(0,255,0);margin-top:20px}\
        #r>div{background:rgb(255,0,0);transform:translateZ(10px)}\
        #q{transform-style:preserve-3d;transform:rotateX(180deg);background:rgb(0,255,0);margin-top:20px}\
        .k{transform-style:preserve-3d;transform:translateZ(-5px);background:rgb(0,0,255)}\
        .g{transform:translateZ(15px);width:50px;background:rgb(255,255,0)}</style>\
        <div class=o><div class=f></div><div class=s></div></div><div id=r><div></div></div>\
        <div id=q><div class=k><div class=g></div></div></div>", 300.0);
    let mut pm = tiny_skia::Pixmap::new(300, 400).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let rgb = |x: u32, y: u32| { let p = pm.pixel(x, y).unwrap(); (p.red(), p.green(), p.blue()) };
    assert_eq!(rgb(50, 50), (0, 128, 0), "the empty preserve-3d sibling at z=-10 is under the flat box");
    assert_eq!(rgb(50, 170), (0, 255, 0), "the child turned behind the rotated plane");
    // Planes at -5 and +10 flip to +5 and -10: the +5 one stays in front.
    assert_eq!(rgb(75, 290), (0, 0, 255), "a flipped subtree with a plane in front is not hoisted");
}

/// css-transforms-1 §transform-property: `transform: inherit` takes the
/// parent's computed lengths, so its `1em` is the parent's 25px, not the
/// child's 100px (WPT `transform-inherit-001`).
#[test]
fn inherited_transform_keeps_the_parents_em_lengths() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<style>body{margin:0}#p{font-size:25px;transform:translate(1em,1em)}\
        #c{font-size:100px;transform:inherit;width:100px;height:100px}</style>\
        <div id=p><div id=c></div></div>", 400.0);
    assert_rect(rect_of(&doc, "c"), [50.0, 50.0, 150.0, 150.0], "inherited translate(1em, 1em)");
}

/// css-transforms-1 §transform-rendering: a non-invertible 4x4 transform
/// hides the element even where its 2D projection is invertible (WPT
/// `transform3d-scale-004`, `individual-transform-3`).
#[test]
fn singular_3d_transforms_are_not_rendered() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<style>body{margin:0}div{width:100px;height:20px;background:rgb(255,0,0)}</style>\
        <div style='transform:scale3d(1,1,0)'></div><div style='scale:1 1 0'></div>\
        <div style='transform:scale3d(1,1,1)'></div>", 200.0);
    let mut pm = tiny_skia::Pixmap::new(200, 100).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let red = |y: u32| pm.pixel(50, y).unwrap().red() == 255 && pm.pixel(50, y).unwrap().green() == 0;
    assert!(!red(10), "scale3d(1, 1, 0)");
    assert!(!red(30), "scale: 1 1 0");
    assert!(red(50), "scale3d(1, 1, 1) still paints");
}

/// `transform-origin: inherit` keeps the parent's `em` offsets in pixels
/// (WPT `transform-inherit-origin-001`).
#[test]
fn inherited_transform_origin_keeps_the_parents_em_lengths() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<style>#p{font-size:10px;transform-origin:5em 10em}\
        #c{font-size:20px;transform-origin:inherit;transform:rotate(90deg);width:100px;height:100px}</style>\
        <div id=p><div id=c></div></div>", 400.0);
    let id = doc.get_element_by_id("c").unwrap();
    assert_eq!(doc.computed_style_property(id, "transform-origin"), "50px 100px");
}

/// css-transforms-2 §backface-visibility-property: `hidden` on an element
/// that participates in a 3D rendering context (its box parent, through
/// `display: contents`, has used `preserve-3d`) establishes a stacking
/// context and a containing block for absolute and fixed descendants (WPT
/// `backface-visibility-hidden-003/004`). Without the context it does not.
#[test]
fn backface_hidden_participants_establish_containing_blocks_and_stacking_contexts() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<style>body{margin:0}div{width:100px;height:100px}\
        .o{transform-style:preserve-3d;background:rgb(255,0,0)}.i{backface-visibility:hidden;height:20px}\
        .p{position:absolute;top:-100px;z-index:-1;background:rgb(0,128,0)}.s{background:rgb(0,0,255)}\
        .f{position:fixed;top:10px;left:10px;width:10px;height:10px}</style>\
        <div class=o><div class=s></div><div class=i><div class=p></div></div></div>\
        <div style='margin-top:50px'><div class=i id=n><div class=f id=nf></div></div></div>\
        <div class=o style='margin-top:50px;background:none'><div style='display:contents'>\
        <div class=i id=c><div class=f id=cf></div></div></div></div>", 300.0);
    let mut pm = tiny_skia::Pixmap::new(300, 500).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let p = pm.pixel(50, 50).unwrap();
    assert_eq!((p.red(), p.green(), p.blue()), (0, 128, 0), "the z-index:-1 child stays above the blue sibling");
    let top = |id: &str| rect_of(&doc, id)[1];
    assert_eq!(top("nf"), 10.0, "no 3D context: the viewport contains the fixed box");
    assert_eq!(top("cf"), top("c") + 10.0, "through display:contents the participant contains it");
}

/// A back-facing `backface-visibility: hidden` element with used
/// `preserve-3d` hides its own layers only; its children are drawn from
/// planes of their own and stay visible (WPT
/// `composited-under-rotateY-180deg-preserve-3d`). Under `flat` the whole
/// subtree goes.
#[test]
fn back_facing_preserve_3d_owner_hides_only_its_own_layers() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<style>body{margin:0}.o{transform:rotateY(180deg);width:100px;\
        backface-visibility:hidden;background:rgb(255,0,0);padding-top:10px}\
        .c{width:100px;height:100px;background:rgb(0,128,0)}</style>\
        <div class=o style='transform-style:preserve-3d'><div class=c style='will-change:transform'></div></div>\
        <div class=o><div class=c></div></div>", 200.0);
    let mut pm = tiny_skia::Pixmap::new(200, 300).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let rgb = |x: u32, y: u32| { let p = pm.pixel(x, y).unwrap(); (p.red(), p.green(), p.blue()) };
    assert_eq!(rgb(50, 5), (255, 255, 255), "the owner's own background is hidden");
    assert_eq!(rgb(50, 60), (0, 128, 0), "its participant still paints");
    assert_eq!(rgb(50, 170), (255, 255, 255), "a flat back-facing subtree is hidden whole");
}

/// Hit testing orders intersecting participants by their depth at the hit
/// point, not at their centers (WPT `transform3d-sorting-006`: the red
/// plane is in front right of the shared center line, the green one left
/// of it), a child crossing its parent's plane hits only in front of it,
/// and a singular 3D matrix cannot be hit.
#[test]
fn intersecting_participants_hit_by_depth_at_the_point() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<style>body{margin:0}div{width:100px;height:100px}</style>\
        <div style='transform-style:preserve-3d'>\
        <div id=r style='transform:rotateX(-45deg) rotateY(-45deg)'></div>\
        <div id=g style='transform:translateY(-100px) rotateX(-45deg) rotateY(45deg)'></div></div>\
        <div id=s style='transform:scale3d(1,1,0)'></div>\
        <div id=a style='position:absolute;top:250px;left:0;transform:rotateY(-60deg);transform-style:preserve-3d;\
        background:blue'><div id=b style='transform:rotateY(120deg)'></div></div>", 300.0);
    let id = |name: &str| doc.get_element_by_id(name);
    assert_eq!(doc.element_from_point(30.0, 50.0), id("g"), "left of the intersection");
    assert_eq!(doc.element_from_point(70.0, 50.0), id("r"), "right of the intersection");
    assert_ne!(doc.element_from_point(50.0, 150.0), id("s"), "scale3d(1, 1, 0)");
    // A child turned through its parent's plane hits only where it is in
    // front of the parent's background.
    assert_eq!(doc.element_from_point(35.0, 300.0), id("b"), "the child in front");
    assert_eq!(doc.element_from_point(65.0, 300.0), id("a"), "the parent in front");
}

/// css-transforms-2 §6: intersecting planes are split along their line of
/// intersection and each piece painted in depth order (Newell's algorithm,
/// as Chrome's BSP does): sibling planes (WPT `transform3d-sorting-006`) and
/// a child turned through its parent's plane (WPT
/// `css-transform-3d-transform-style`: the parent at -60deg and the child at
/// +60deg in the shared context cross at their centers).
#[test]
fn intersecting_planes_split_and_paint_in_depth_order() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<style>body{margin:0}div{width:100px;height:100px}</style>\
        <div style='transform-style:preserve-3d'>\
        <div style='background:rgb(255,0,0);transform:rotateX(-45deg) rotateY(-45deg)'></div>\
        <div style='background:rgb(0,128,0);transform:translateY(-100px) rotateX(-45deg) rotateY(45deg)'></div></div>\
        <div style='position:absolute;top:150px;left:0;transform:rotateY(-60deg);transform-style:preserve-3d;\
        background:rgb(0,0,255)'><div style='transform:rotateY(120deg);background:rgb(0,128,0)'></div></div>",
        300.0);
    let mut pm = tiny_skia::Pixmap::new(300, 300).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let rgb = |x: u32, y: u32| { let p = pm.pixel(x, y).unwrap(); (p.red(), p.green(), p.blue()) };
    assert_eq!(rgb(30, 50), (0, 128, 0), "green is nearer left of the intersection");
    assert_eq!(rgb(70, 50), (255, 0, 0), "red is nearer right of it");
    assert_eq!(rgb(35, 200), (0, 128, 0), "the child is in front of its parent on the left");
    assert_eq!(rgb(65, 200), (0, 0, 255), "and behind it on the right");
}

/// Coplanar participants keep their slots among the other deferred
/// descendants: a positioned grandchild under a flat sibling stays below the
/// later sibling (WPT `preserve3d-and-flattening-z-order-001`).
#[test]
fn coplanar_participants_keep_their_slots_among_deferred_descendants() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<style>body{margin:0}div{position:absolute;top:0;left:0;width:100px;\
        height:100px;background:rgb(255,0,0)}.o{position:relative}.o,.s{transform-style:preserve-3d}</style>\
        <div class=o><div class=s></div><div class=f><div class=c></div></div>\
        <div class=s style='background:rgb(0,128,0)'></div></div>", 200.0);
    let mut pm = tiny_skia::Pixmap::new(200, 200).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let p = pm.pixel(50, 50).unwrap();
    assert_eq!((p.red(), p.green(), p.blue()), (0, 128, 0));
}

/// Inter-element whitespace in an otherwise empty `preserve-3d` owner paints
/// nothing, so a child crossing the owner's plane is not cut along it (the
/// cut's anti-aliased edges left a seam through the child; WPT
/// `preserve3d-and-filter-with-perspective`).
#[test]
fn whitespace_only_preserve_3d_owner_does_not_split_its_child() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<style>body{margin:0}\
        .scene{width:400px;height:400px;position:absolute;left:100px;top:100px;perspective:1300px}\
        .chair{width:400px;height:400px;transform:rotateY(88deg);transform-style:preserve-3d;transform-origin:50% 50% 50%}\
        .shadow{position:absolute;top:250px;left:0;width:200px;height:200px;filter:blur(1px);background:black;\
        transform:rotateX(90deg) translate3d(0,-60px,0)}</style>\
        <div class=scene>\n <div class=chair>\n  <div class=shadow></div>\n </div>\n</div>", 500.0);
    let mut pm = tiny_skia::Pixmap::new(500, 500).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    for (x, y) in [(297, 457), (297, 458), (296, 461), (295, 464), (294, 467), (294, 468)] {
        let p = pm.pixel(x, y).unwrap();
        assert_eq!((p.red(), p.green(), p.blue(), p.alpha()), (0, 0, 0, 255), "seam at {x},{y}");
    }
}
