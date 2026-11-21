// CSS `transform`, the individual transform properties, `transform-origin`
// and `transform-box` on SVG elements (css-transforms-1 §transform-box,
// css-transforms-2 §ctm). Expected boxes are Chrome 154's
// getBoundingClientRect() for the same markup (`$S/svgtf/b.html`), in a
// 200×100 viewport whose viewBox starts at (10, 20).

use crate::renderer::Renderer;

/// (style rule body, element markup with `ID` for its id, Chrome box, stroke half-width).
const CASES: &[(&str, &str, [f32; 4], f32)] = &[
    ("transform:rotate(90deg);transform-box:fill-box;transform-origin:center",
        "<rect id='ID' x='20' y='30' width='40' height='20'/>", [20.0, 0.0, 20.0, 40.0], 0.0),
    ("transform:rotate(90deg)",
        "<rect id='ID' x='40' y='-60' width='40' height='20'/>", [30.0, 20.0, 20.0, 40.0], 0.0),
    ("transform:rotate(90deg);transform-origin:50% 50%",
        "<rect id='ID' x='100' y='40' width='40' height='20'/>", [80.0, 30.0, 20.0, 40.0], 0.0),
    ("transform-origin:center;transform-box:fill-box",
        "<rect id='ID' x='20' y='30' width='40' height='20' transform='rotate(90)'/>", [20.0, 0.0, 20.0, 40.0], 0.0),
    ("transform:translate(10px,0)",
        "<rect id='ID' x='20' y='30' width='40' height='20' transform='translate(100 0)'/>", [20.0, 10.0, 40.0, 20.0], 0.0),
    ("translate:10px 0",
        "<rect id='ID' x='20' y='30' width='40' height='20' transform='translate(100 0)'/>", [120.0, 10.0, 40.0, 20.0], 0.0),
    ("transform:translate(50%,0);transform-box:fill-box",
        "<rect id='ID' x='20' y='30' width='40' height='20'/>", [30.0, 10.0, 40.0, 20.0], 0.0),
    ("transform:translate(50%,0)",
        "<rect id='ID' x='20' y='30' width='40' height='20'/>", [110.0, 10.0, 40.0, 20.0], 0.0),
    ("transform:rotate(90deg);transform-box:stroke-box;transform-origin:0 0",
        "<rect id='ID' x='180' y='30' width='40' height='20' stroke='black' stroke-width='10'/>", [140.0, 10.0, 20.0, 40.0], 5.0),
    ("transform:scale(2);transform-box:fill-box;transform-origin:center",
        "<g id='ID'><rect x='20' y='30' width='40' height='20'/></g>", [-10.0, 0.0, 80.0, 40.0], 0.0),
    ("rotate:90deg;transform-origin:center;transform-box:fill-box",
        "<rect id='ID' x='20' y='30' width='40' height='20'/>", [20.0, 0.0, 20.0, 40.0], 0.0),
    ("--d:30px;transform:translateY(var(--d))",
        "<rect id='ID' x='20' y='30' width='40' height='20'/>", [10.0, 40.0, 40.0, 20.0], 0.0),
];

/// The box of dark opaque pixels (black ink over a transparent or white
/// canvas) within the 200×100 viewport, as x, y, w, h.
fn painted_box(rgba: &[u8], stride: usize) -> Option<[f32; 4]> {
    let (mut l, mut t, mut r, mut b) = (usize::MAX, usize::MAX, 0, 0);
    for y in 0..100 {
        for x in 0..200 {
            let pixel = &rgba[(y * stride + x) * 4..][..4];
            if pixel[3] > 127 && pixel[0] < 128 {
                l = l.min(x); t = t.min(y); r = r.max(x + 1); b = b.max(y + 1);
            }
        }
    }
    (l != usize::MAX).then(|| [l as f32, t as f32, (r - l) as f32, (b - t) as f32])
}

/// Chrome's box, inflated by the stroke and clipped to the viewport.
fn expected_box([x, y, w, h]: [f32; 4], half: f32) -> [f32; 4] {
    let (l, t) = ((x - half).max(0.0), (y - half).max(0.0));
    let (r, b) = ((x + w + half).min(200.0), (y + h + half).min(100.0));
    [l, t, r - l, b - t]
}

fn assert_near(actual: Option<[f32; 4]>, expected: [f32; 4], what: &str) {
    let actual = actual.unwrap_or_else(|| panic!("{what}: nothing painted"));
    assert!(actual.iter().zip(expected).all(|(a, e)| (a - e).abs() <= 1.0),
        "{what}: painted {actual:?}, Chrome {expected:?}");
}

#[test]
fn svg_document_css_transforms_use_svg_reference_boxes_like_chrome() {
    let mut cases = CASES.to_vec();
    // A valid `transform: none` replaces the presentation attribute.
    cases.push(("transform:none",
        "<rect id='ID' x='20' y='30' width='40' height='20' transform='translate(100 0)'/>", [10.0, 10.0, 40.0, 20.0], 0.0));
    for (css, element, chrome, half) in cases {
        let svg = format!("<svg xmlns='http://www.w3.org/2000/svg' width='200' height='100' viewBox='10 20 200 100'>\
            <style>#t{{{css}}}</style>{}</svg>", element.replace("ID", "t"));
        let rgba = crate::svg::rasterize_svg_to_rgba(&svg, 200, 100).expect("raster");
        assert_near(painted_box(&rgba, 200), expected_box(chrome, half), css);
    }
}

#[test]
fn inline_svg_css_transforms_use_svg_reference_boxes_like_chrome() {
    for (css, element, chrome, half) in CASES {
        let html = format!("<!doctype html><style>body{{margin:0}}svg{{display:block}}#t{{{css}}}</style>\
            <svg width=200 height=100 viewBox='10 20 200 100'>{}</svg>", element.replace("ID", "t"));
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp(&html, 300.0, 200.0);
        let mut pixels = tiny_skia::Pixmap::new(300, 200).unwrap();
        renderer.render(&mut doc, &mut pixels, 1.0);
        assert_near(painted_box(pixels.data(), 300), expected_box(*chrome, *half), css);
    }
}

#[test]
fn transform_box_initial_value_is_view_box_and_parses_one_keyword() {
    let mut doc = crate::html::parse_html("<div id=a></div><div id=b style='transform-box:FILL-BOX'></div>\
        <div id=c style='transform-box:fill-box border-box'></div>");
    let mut renderer = Renderer::new();
    renderer.layout_engine().layout(&mut doc, 400.0);
    for (id, expected) in [("a", "view-box"), ("b", "fill-box"), ("c", "view-box")] {
        let node = doc.get_element_by_id(id).unwrap();
        assert_eq!(doc.computed_style_property(node, "transform-box"), expected, "{id}");
    }
}

/// Changing an SVG child's transform properties through the DOM repaints the
/// retained inline-SVG raster (its cache key includes them), and an
/// unchanged rebuild reuses identical pixels.
#[test]
fn inline_svg_transform_mutations_invalidate_retained_pixels() {
    use crate::renderer::display_list::{ImageRef, PaintCmd};
    let mut frame = crate::EngineFrame::new(crate::html::parse_html(
        "<!doctype html><style>body{margin:0}svg{display:block}</style>\
         <svg width=40 height=20><rect id=r x=0 y=0 width=10 height=10/></svg>"), 800.0, 600.0);
    frame.update_frame();
    let rect = frame.doc.get_element_by_id("r").unwrap();
    let ink = |list: &crate::renderer::display_list::DisplayList| -> (Vec<u8>, Option<[f32; 4]>) {
        let (data, width) = list.commands.iter().find_map(|cmd| match cmd {
            PaintCmd::Image { data: ImageRef::Owned(data, w, _), .. } => Some((data.as_slice().to_vec(), *w)),
            PaintCmd::Image { data: ImageRef::Shared(data, w, _), .. } => Some((data.to_vec(), *w)),
            _ => None,
        }).expect("inline SVG raster");
        let (mut l, mut t, mut r, mut b) = (u32::MAX, u32::MAX, 0, 0);
        for (index, pixel) in data.chunks(4).enumerate() {
            if pixel[3] > 127 {
                let (x, y) = (index as u32 % width, index as u32 / width);
                l = l.min(x); t = t.min(y); r = r.max(x + 1); b = b.max(y + 1);
            }
        }
        let bounds = (l != u32::MAX).then(|| [l as f32, t as f32, (r - l) as f32, (b - t) as f32]);
        (data, bounds)
    };
    for (style, expected) in [
        ("", [0.0, 0.0, 10.0, 10.0]),
        ("transform:translate(10px,0)", [10.0, 0.0, 10.0, 10.0]),
        ("transform:translate(50%,0)", [20.0, 0.0, 10.0, 10.0]),
        ("transform:translate(50%,0);transform-box:fill-box", [5.0, 0.0, 10.0, 10.0]),
        ("transform:scale(2)", [0.0, 0.0, 20.0, 20.0]),
        ("transform:scale(2);transform-origin:10px 10px", [0.0, 0.0, 10.0, 10.0]),
        ("translate:30px 5px", [30.0, 5.0, 10.0, 10.0]),
        ("", [0.0, 0.0, 10.0, 10.0]),
    ] {
        frame.doc.set_attribute(rect, "style", style);
        frame.update_frame();
        let list = crate::renderer::display_list_builder::build_display_list(&frame.doc.root, 800.0, 600.0);
        let (data, bounds) = ink(&list);
        // The 40×20 viewport clips `scale(2)` to its bottom edge.
        let expected: [f32; 4] = expected;
        let expected = [expected[0], expected[1], expected[2], expected[3].min(20.0 - expected[1])];
        assert_eq!(bounds, Some(expected), "{style:?}");
        let again = crate::renderer::display_list_builder::build_display_list(&frame.doc.root, 800.0, 600.0);
        assert_eq!(ink(&again).0, data, "cached repeat for {style:?}");
    }
}

/// `getBoundingClientRect()` of inline SVG children follows their CSS
/// transforms as painting does: `fill-box`/`stroke-box`/`view-box` (the
/// nearest viewBox), a class rule's `translate`, `transform:none` over the
/// attribute, a `fill-box` group's union after its child's CSS transform,
/// and `vw` against the page viewport. Chrome 155 values at a 1280px window
/// (`$S/tfa/gbcr.html`); the `vw` case is scaled to this 800px viewport.
#[test]
fn svg_client_rects_follow_css_transforms_like_chrome() {
    let html = "<!doctype html><style>body{margin:0}svg{display:block}\
        #a{transform-box:fill-box;transform-origin:center;transform:rotate(90deg)}\
        .m{transform:translate(50px,0)} #c{transform:none}\
        #d{transform-box:stroke-box;transform-origin:0 0;transform:scale(2);stroke:black;stroke-width:10}\
        #e{transform-box:view-box;transform:translate(-50%,0)}\
        #g{transform-box:fill-box;transform-origin:center;transform:scale(2)}\
        #f{transform:translate(10vw,0)}</style>\
        <svg width=400 height=300 viewBox='0 0 200 150'>\
        <rect id=a x=10 y=10 width=40 height=20 /><rect id=b class=m x=10 y=40 width=10 height=10 />\
        <rect id=c transform='translate(100 0)' x=10 y=60 width=10 height=10 />\
        <rect id=d x=20 y=80 width=10 height=10 /><rect id=e x=100 y=100 width=10 height=10 />\
        <g id=g><rect id=gc class=m x=0 y=120 width=10 height=10 /></g>\
        <rect id=f x=0 y=0 width=5 height=5 /></svg>";
    let mut renderer = Renderer::new();
    let doc = renderer.load_html_vp(html, 800.0, 600.0);
    for (id, chrome) in [("a", [40.0, 0.0, 40.0, 80.0]), ("b", [120.0, 80.0, 20.0, 20.0]),
        ("c", [20.0, 120.0, 20.0, 20.0]), ("d", [50.0, 170.0, 40.0, 40.0]), ("e", [0.0, 200.0, 20.0, 20.0]),
        ("g", [90.0, 230.0, 40.0, 40.0]), ("gc", [90.0, 230.0, 40.0, 40.0]), ("f", [160.0, 0.0, 10.0, 10.0])] {
        let rect = doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
        let actual = [rect.x, rect.y, rect.w, rect.h];
        assert!(actual.iter().zip(chrome).all(|(a, b)| (a - b).abs() < 0.5), "{id}: {actual:?} vs {chrome:?}");
    }
}

/// SVG 2 §8.1: `elementFromPoint` reaches the shapes inside an inline
/// `<svg>` through their transforms (here a CSS `fill-box` rotation, a class
/// `translate` and the viewBox), tests the circle's real geometry, honours
/// `fill:none` (stroke-only hits) and `pointer-events:none`, and falls back
/// to the `<svg>` itself over empty space.
#[test]
fn element_from_point_hits_transformed_svg_shapes() {
    let html = "<!doctype html><style>body{margin:0}svg{display:block}\
        #r{transform-box:fill-box;transform-origin:center;transform:rotate(90deg)}\
        .m{transform:translate(50px,0)} #n{pointer-events:none}</style>\
        <svg id=s width=400 height=200 viewBox='0 0 200 100'>\
        <rect id=r x=10 y=10 width=40 height=10 />\
        <g><circle id=c class=m cx=50 cy=60 r=20 /></g>\
        <rect id=o x=150 y=10 width=40 height=40 fill=none stroke=black stroke-width=4 />\
        <rect id=n x=150 y=60 width=20 height=20 />\
        <defs><rect id=d width=10 height='10%' /></defs><use id=u href='#d' x=180 y=80 /></svg>";
    let mut renderer = Renderer::new();
    let doc = renderer.load_html_vp(html, 800.0, 600.0);
    let id = |name: &str| doc.get_element_by_id(name);
    // The 40x10 bar turned upright about (30, 15): x 25..35, y -5..35 (user units, ×2 on screen).
    assert_eq!(doc.element_from_point(60.0, 60.0), id("r"));
    assert_eq!(doc.element_from_point(30.0, 30.0), id("s"), "outside the rotated bar");
    // The circle moved to (100, 60): its centre hits, its bounding-box corner does not.
    assert_eq!(doc.element_from_point(200.0, 120.0), id("c"));
    assert_eq!(doc.element_from_point(164.0, 84.0), id("s"));
    // Stroke-only outline: its edge hits, its hollow middle does not.
    assert_eq!(doc.element_from_point(300.0, 50.0), id("o"));
    assert_eq!(doc.element_from_point(340.0, 60.0), id("s"));
    assert_eq!(doc.element_from_point(320.0, 140.0), id("s"), "pointer-events:none");
    // A `<use>` instance (10% of the 100-unit viewBox height = 10) reports the `<use>`.
    assert_eq!(doc.element_from_point(370.0, 170.0), id("u"));
    assert_eq!(doc.element_from_point(370.0, 186.0), id("s"));
}

/// Chrome 155 (`$S/tfa/hit.html`): markers take no hits, and a
/// `clip-path: url(#clip)` cuts the hit region to the clip's shapes.
#[test]
fn svg_hit_testing_skips_markers_and_clipped_regions() {
    let html = "<!doctype html><style>body{margin:0}svg{display:block}</style>\
        <svg id=s width=400 height=200 viewBox='0 0 200 100'>\
        <defs><marker id=m markerWidth=20 markerHeight=20 refX=10 refY=10 markerUnits=userSpaceOnUse>\
        <rect width=20 height=20 /></marker><clipPath id=c><rect x=0 y=0 width=20 height=100 /></clipPath></defs>\
        <line id=l x1=50 y1=50 x2=100 y2=50 stroke=black marker-start='url(#m)' />\
        <rect id=k x=120 y=10 width=40 height=40 clip-path='url(#c)'/>\
        <rect id=k2 x=10 y=60 width=40 height=40 clip-path='url(#c)'/></svg>";
    let mut renderer = Renderer::new();
    let doc = renderer.load_html_vp(html, 800.0, 600.0);
    let at = |x, y| doc.element_from_point(x, y).and_then(|id| doc.get_attribute(id, "id"));
    let chrome = ["s", "l", "s", "k2", "s"];
    for ((x, y), expected) in [(100.0, 94.0), (104.0, 100.0), (260.0, 40.0), (30.0, 140.0), (80.0, 140.0)].into_iter().zip(chrome) {
        assert_eq!(at(x, y).as_deref(), Some(expected), "({x}, {y})");
    }
}
