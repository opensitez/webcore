//! Paint conformance fixes found by the local WPT reftests (css-transforms,
//! css-backgrounds, css-masking, css-images, filter-effects). Each test
//! renders a reduced test/reference pair and requires identical pixels.

use crate::renderer::Renderer;
use tiny_skia::Pixmap;

fn render(html: &str, w: u32, h: u32) -> Pixmap {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(html, w as f32);
    let mut pixmap = Pixmap::new(w, h).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    pixmap
}

fn differing(a: &Pixmap, b: &Pixmap) -> usize {
    a.data().chunks_exact(4).zip(b.data().chunks_exact(4))
        .filter(|(x, y)| x.iter().zip(y.iter()).any(|(p, q)| p.abs_diff(*q) > 8)).count()
}

/// WPT css-transforms `transform-translate-002` / `transform-input-001`:
/// `rotate(360deg)` is the identity. A float `sin(2π)` left a ~1e-7 shear
/// that sent text down the rotated glyph path, so it no longer matched the
/// untransformed reference.
#[test]
fn quarter_turn_rotations_stay_axis_aligned() {
    let page = |transform: &str| render(&format!(
        "<style>body{{margin:0;background:white}} div{{font:16px sans-serif;transform:{transform}}}</style>\
         <div>Test Text</div>"), 200, 60);
    let plain = page("translate(20px, 10px)");
    for turns in ["rotate(360deg)", "rotate(-360deg)", "rotate(720deg)", "rotate(1turn)",
        "rotate3d(0, 0, 1, 360deg)", "rotate3d(1, 1, 1, -720deg)", "rotateX(360deg)", "rotateY(1turn)",
        "rotateZ(-360deg)"] {
        let rotated = page(&format!("translate(20px, 10px) {turns}"));
        assert_eq!(differing(&plain, &rotated), 0, "{turns}");
    }
    // The 3D matrix itself is exact, not merely close.
    assert_eq!(crate::types::rotate3d_matrix(1.0, 2.0, 3.0, 360.0), crate::types::MATRIX4_IDENTITY);
    // SVG `rotate(360)` and `rotate(360 cx cy)` in the transform attribute too.
    for attribute in ["rotate(360)", "rotate(-720 40 40)"] {
        assert_eq!(crate::svg::path::parse_transform_list(attribute), Some(tiny_skia::Transform::identity()),
            "{attribute}");
    }
}

/// WPT css-transforms `transform-rotate-007`: `rotate(-90deg)` turns a
/// 100×200 bordered box into the 200×100 one exactly, as Blink's snapped
/// quarter-turn matrices do (the reftest allows four corner pixels).
#[test]
fn quarter_turn_rotation_keeps_box_edges_on_whole_pixels() {
    let test = render("<style>div{width:100px;height:200px;border:1px solid black;\
        transform:translate(50px, -50px) rotate(-90deg)}</style><div></div>", 260, 160);
    let reference = render("<style>div{width:200px;height:100px;border:1px solid black}</style><div></div>", 260, 160);
    let worst = test.data().chunks_exact(4).zip(reference.data().chunks_exact(4))
        .filter(|(x, y)| x.iter().zip(y.iter()).any(|(p, q)| p.abs_diff(*q) > 64)).count();
    assert_eq!(worst, 0);
    assert!(differing(&test, &reference) <= 4, "{}", differing(&test, &reference));
    for turn in ["90deg", "180deg", "270deg", "-0.25turn"] {
        let page = |transform: &str| render(&format!(
            "<style>body{{margin:0}}div{{margin:40px;width:60px;height:60px;border:1px solid black;transform:{transform}}}\
             </style><div></div>"), 160, 160);
        assert_eq!(differing(&page(&format!("rotate({turn})")), &page("none")), 0, "{turn}");
    }
}

/// WPT css-transforms `transform-transformed-{tr,tbody,thead,tfoot}-contains-fixed-position`:
/// a transformed row or row group is the containing block of a fixed box
/// inside its cell, which then paints like the same box in a transformed div.
#[test]
fn transformed_table_parts_contain_fixed_descendants() {
    let css = "table,tbody,thead,tfoot,tr,td{margin:0;padding:0;border-spacing:0}\
        body{margin:0;font:16px sans-serif}.pad{height:50px}\
        .container{transform:translateX(20px) rotate(45deg);transform-origin:left}\
        .fixed{position:fixed;top:15px;left:10px;width:40px;height:20px;background:blue}";
    let reference = render(&format!("<style>{css}</style><div class=pad></div>\
        <div class=container><div class=fixed></div></div>"), 200, 200);
    for (open, close) in [("<tr class=container>", "</tr>"),
        ("<tbody class=container><tr>", "</tr></tbody>"),
        ("<thead class=container><tr>", "</tr></thead>"),
        ("<tfoot class=container><tr>", "</tr></tfoot>")] {
        let test = render(&format!("<style>{css}</style><div class=pad></div>\
            <table>{open}<td><div class=fixed></div></td>{close}</table>"), 200, 200);
        assert!(differing(&test, &reference) <= 30, "{open}: {}", differing(&test, &reference));
    }
}

/// WPT css-transforms `transform-transformable-table*` / `transform-abspos-006`:
/// anonymous table boxes inherit only inherited properties (CSS 2.1
/// §17.2.1). They used to clone their parent's whole style, so a
/// `display:table` div's transform applied again on its anonymous row and
/// cell (three times in all), and a `display:table-row` twice.
#[test]
fn anonymous_table_boxes_do_not_repeat_the_parents_transform() {
    for display in ["table", "inline-table", "table-row", "table-cell", "table-row-group"] {
        let test = render(&format!(
            "<style>body{{margin:0;background:white}} div{{display:{display};font:16px sans-serif;\
             transform:translate(30px,20px)}}</style><div>Some text</div>"), 240, 80);
        let reference = render(&format!(
            "<style>body{{margin:0;background:white}} .o{{position:relative;left:30px;top:20px}}\
             .o>div{{display:{display};font:16px sans-serif}}</style><div class=o><div>Some text</div></div>"), 240, 80);
        assert_eq!(differing(&test, &reference), 0, "display:{display}");
    }
}

/// css-transforms-1 §transform-origin-property: `transform-origin` is an SVG
/// presentation attribute, and SVG attributes take unitless user lengths.
/// WPT `svg-origin-relative-length-001` rotates a fill-box rect about 75.
#[test]
fn svg_transform_origin_presentation_attribute_moves_the_rotation_center() {
    let page = |rect: &str| render(&format!(
        "<style>body{{margin:0;background:white}} svg{{display:block}} rect{{transform-box:fill-box}}</style>\
         <svg width=200 height=200>{rect}</svg>"), 200, 200);
    // A 150×50 bar rotated 90° about (75, 25) of its fill box.
    let test = page("<rect width='150' height='50' fill='green' transform='rotate(90)' transform-origin='75 25'/>");
    let reference = page("<rect x='50' y='-50' width='50' height='150' fill='green'/>");
    assert_eq!(differing(&test, &reference), 0);
    // Author CSS wins over the attribute.
    let css = page("<rect width='150' height='50' fill='green' transform='rotate(90)' transform-origin='75 25' \
        style='transform-origin:50px 50px'/>");
    let at_origin = page("<rect x='50' y='0' width='50' height='150' fill='green'/>");
    assert_eq!(differing(&css, &at_origin), 0);
}

/// SVG 2 transform attribute grammar: invalid lists (CSS units, percentages,
/// a two-argument `rotate`) apply no transform at all, while commas between
/// functions are valid. WPT `svg-translate-with-units`,
/// `svg-rotate-3args-invalid-*`, `svg-transform-list-separations-*`.
#[test]
fn svg_transform_attribute_lists_follow_the_svg_grammar() {
    use crate::svg::path::parse_transform_list as parse;
    let identity = tiny_skia::Transform::identity();
    for invalid in ["translate(10px 10px)", "translate(10% 10)", "matrix(50% 0 0 -0.5 100 100)",
        "rotate(90 20)", "rotate()", "translate(1,)", "translate(1),", "scale(1 2 3)", "foo(1)",
        "translate(1,,2)", "translate(1)) "] {
        assert_eq!(parse(invalid), None, "{invalid}");
    }
    let valid = |value: &str, expected: tiny_skia::Transform| {
        let parsed = parse(value).unwrap_or_else(|| panic!("{value} should parse"));
        for (a, b) in [(parsed.sx, expected.sx), (parsed.kx, expected.kx), (parsed.ky, expected.ky),
            (parsed.sy, expected.sy), (parsed.tx, expected.tx), (parsed.ty, expected.ty)] {
            assert!((a - b).abs() < 1e-4, "{value}: {parsed:?} vs {expected:?}");
        }
    };
    valid("translate(200 0),translate(0 100)", tiny_skia::Transform::from_translate(200.0, 100.0));
    valid("translate(10-5)scale(2)", tiny_skia::Transform::from_row(2.0, 0.0, 0.0, 2.0, 10.0, -5.0));
    valid(" translate( 1e1 , .5 ) , scale(2) ", tiny_skia::Transform::from_row(2.0, 0.0, 0.0, 2.0, 10.0, 0.5));
    valid("rotate(90 10 10)", tiny_skia::Transform::from_rotate_at(90.0, 10.0, 10.0));
    valid("", identity);
}

/// Renders after pending images have decoded (data: URLs still go through
/// the async image pipeline for replaced elements).
fn render_loaded(html: &str, w: u32, h: u32) -> Pixmap {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(html, w as f32);
    // Decodes may not have started on a loaded machine, so wait until at
    // least one image has arrived (pages without images wait out the loop).
    // A request issued by the layout after an arrival (a mask or a nested
    // image) starts a moment later, so the page must stay quiet for a few
    // polls, not one, before it counts as loaded.
    // On a loaded machine a decode can take seconds: while an image is in
    // flight the wait extends to 20 s; a page whose images never start
    // waits out 2 s, as before.
    let mut arrived = false;
    let mut quiet = 0;
    let mut in_flight_seen = false;
    for round in 0..4000 {
        // Zero in flight is read before the poll (results are sent before
        // the count drops).
        let idle = doc.images_in_flight.load(std::sync::atomic::Ordering::Acquire) == 0;
        in_flight_seen |= !idle;
        let changed = doc.poll_pending_images();
        if changed { arrived = true; renderer.layout_engine().layout(&mut doc, w as f32); }
        quiet = if !changed && idle { quiet + 1 } else { 0 };
        if arrived && quiet >= 8 { break; }
        if !arrived && !in_flight_seen && round >= 400 { break; }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let mut pixmap = Pixmap::new(w, h).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    pixmap
}

const PNG_4X2: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAQAAAACCAIAAADwyuo0AAAAEklEQVR4nGP4z8DAAMNMDEgAAD71AwBmIMGbAAAAAElFTkSuQmCC";

/// WPT css-images `object-fit-*-{e,o,p}` (132 tests): `<embed src>` and
/// `<object data>` naming an image represent that image (HTML §4.8.7–8), and
/// a `<video poster>` paints its poster with `object-fit`/`object-position`
/// and `image-rendering`, with no dark backdrop or rounded clip. All three
/// must match the `<img>` rendering.
#[test]
fn object_embed_and_video_poster_paint_their_image_like_img() {
    let page = |element: &str| render_loaded(&format!(
        "<style>body{{margin:0;background:white}} .x{{display:block;width:40px;height:20px;margin:4px;\
         object-fit:none;object-position:top 2px right 3px;image-rendering:pixelated}}\
         .c{{object-fit:contain;object-position:left}}</style>{element}"), 80, 70);
    let img = page(&format!("<img class=x src='{PNG_4X2}'><img class='x c' src='{PNG_4X2}'>"));
    let ink = img.data().chunks_exact(4).filter(|p| p[0] < 200 || p[1] < 200 || p[2] < 200).count();
    assert!(ink > 100, "the <img> reference paints its image ({ink} px)");
    for (name, markup) in [
        ("embed", format!("<embed class=x src='{PNG_4X2}'><embed class='x c' src='{PNG_4X2}'>")),
        ("object", format!("<object class=x data='{PNG_4X2}'></object><object class='x c' data='{PNG_4X2}'></object>")),
        ("video", format!("<video class=x poster='{PNG_4X2}'></video><video class='x c' poster='{PNG_4X2}'></video>")),
    ] {
        assert_eq!(differing(&page(&markup), &img), 0, "{name}");
    }
    // A non-image object keeps its fallback content.
    let fallback = render("<style>body{margin:0;background:white}</style>\
        <object data='movie.swf'><div style='width:30px;height:30px;background:black'></div></object>", 60, 60);
    assert_eq!(fallback.pixel(10, 10).unwrap().red(), 0, "fallback content renders");
}

/// A uniform square solid border strokes one closed rectangle. The path used
/// to end with an explicit line back to its start, so the stroke's closing
/// join at the top-left corner was a zero-length segment without a miter and
/// that corner pixel was only 75% covered (WPT css-backgrounds
/// `background-size/vector/*cover*`, whose 1px black border sits over a
/// different background in test and reference).
#[test]
fn uniform_square_solid_borders_cover_all_four_corner_pixels() {
    for width in [1, 2, 3] {
        let pm = render(&format!("<style>body{{margin:0;background:white}} div{{margin:4px;width:40px;\
            height:20px;background:lime;border:{width}px solid black}}</style><div></div>"), 80, 50);
        let (right, bottom) = (4 + 40 + 2 * width - 1, 4 + 20 + 2 * width - 1);
        for (x, y) in [(4, 4), (right, 4), (4, bottom), (right, bottom)] {
            let c = pm.pixel(x, y).unwrap();
            assert_eq!((c.red(), c.green(), c.blue()), (0, 0, 0), "{width}px corner ({x},{y})");
        }
    }
}

/// css-masking-1 §5.1: `clip-path: url(#id)` on an HTML box clips it with a
/// same-document SVG `<clipPath>` (user space at the border box, or the unit
/// square with `clipPathUnits=objectBoundingBox`); the reference must not
/// be dropped as an invalid declaration. WPT `clip-path-path-001-ref` and
/// the `clip-path-shape-00x` family use it as their reference.
#[test]
fn clip_path_url_references_clip_html_boxes() {
    let page = |clip: &str, units: &str, shape: &str| render(&format!(
        "<style>body{{margin:0;background:white}} #b{{margin:10px;width:100px;height:80px;background:green;\
         clip-path:{clip}}}</style><div id=b></div>\
         <svg width=0 height=0 style='position:absolute'><clipPath id=c clipPathUnits={units}>{shape}</clipPath></svg>"), 140, 120);
    let reference = render("<style>body{margin:0;background:white} div{position:absolute;left:30px;top:20px;\
        width:50px;height:40px;background:green}</style><div></div><p style='margin:10px;height:80px'></p>", 140, 120);
    let user = page("url(#c)", "userSpaceOnUse", "<rect x=20 y=10 width=50 height=40/>");
    assert_eq!(differing(&user, &reference), 0, "userSpaceOnUse");
    let bbox = page("url(\"#c\")", "objectBoundingBox", "<rect x=.2 y=.125 width=.5 height=.5/>");
    assert_eq!(differing(&bbox, &reference), 0, "objectBoundingBox");
    // A reference to a missing element leaves the box unclipped.
    let missing = page("url(#nope)", "userSpaceOnUse", "<rect width=1 height=1/>");
    assert_eq!(missing.pixel(15, 15).unwrap().green(), 128);
    assert!(crate::css::property_defs::valid_clip_path("url(#c)"));
    assert!(!crate::css::property_defs::valid_clip_path("url(#c) border-box"));
}

/// WPT css-backgrounds `clip-text-stacking-context-child{,-002}`
/// (css-backgrounds-4, csswg-drafts#9563): the glyphs of children that
/// establish stacking contexts join the parent's `background-clip: text`
/// mask. They paint in an ancestor's z-order phase, so the parent records
/// their glyphs into its own mask, at full strength and without the child's
/// opacity, blending or filter (a `lighten` child over white must not wash
/// the revealed green out).
#[test]
fn clip_text_includes_glyphs_of_stacking_context_children() {
    let page = |child: &str| render(&format!(
        "<style>body{{margin:0;background:white}} .clip{{font:30px/1 sans-serif;color:transparent;\
         background-color:green;background-clip:text}}</style>\
         <div class=clip>XXXXX<div style='{child}'>XXXXX</div></div>"), 220, 80);
    let reference = page("");
    let ink = reference.data().chunks_exact(4).skip(30 * 220).filter(|p| p[1] > 100 && p[0] < 50).count();
    assert!(ink > 100, "the reference reveals green through the child's glyphs ({ink})");
    for child in ["opacity:.99", "transform:translateX(0)", "will-change:opacity", "filter:opacity(1)",
        "isolation:isolate", "mix-blend-mode:lighten", "scale:1", "clip-path:inset(0)", "contain:paint",
        "position:relative;z-index:1"] {
        assert_eq!(differing(&page(child), &reference), 0, "{child}");
    }
}

/// WPT filter-effects `filter-region-units-001`, `effect-reference-on-span`
/// and the other `filter: url(#f)` tests: an HTML box's filter list may name
/// an SVG `<filter>`. User space has its origin at the border box and
/// `objectBoundingBox` units span it; a primitive can paint without input
/// (`feFlood`); a reference to a missing element drops the whole chain.
#[test]
fn svg_filter_references_filter_html_boxes() {
    let page = |filter: &str, defs: &str| render(&format!(
        "<style>body{{margin:0;background:white}} #t{{margin:10px;width:100px;height:60px;background:red;\
         filter:{filter}}}</style><div id=t></div><svg width=0 height=0 style='position:absolute'>{defs}</svg>"),
        140, 100);
    let flood = page("url(#f)", "<filter id=f x=0 y=0 width=1 height=1 color-interpolation-filters=sRGB>\
        <feFlood flood-color=green/></filter>");
    let green = |pm: &Pixmap, x: u32, y: u32| { let c = pm.pixel(x, y).unwrap(); (c.red(), c.green(), c.blue()) };
    assert_eq!(green(&flood, 15, 15), (0, 128, 0), "feFlood covers the filter region");
    assert_eq!(green(&flood, 108, 68), (0, 128, 0));
    assert_eq!(green(&flood, 5, 5), (255, 255, 255), "the region is the border box");
    let matrix = page("url(\"#m\")", "<filter id=m color-interpolation-filters=sRGB>\
        <feColorMatrix values='0 0 0 0 0, 0 0 0 0 0, 1 0 0 0 0, 0 0 0 1 0'/></filter>");
    assert_eq!(green(&matrix, 50, 40), (0, 0, 255), "red becomes blue");
    let chained = page("url(#m) invert(1)", "<filter id=m color-interpolation-filters=sRGB>\
        <feColorMatrix values='0 0 0 0 0, 0 0 0 0 0, 1 0 0 0 0, 0 0 0 1 0'/></filter>");
    assert_eq!(green(&chained, 50, 40), (255, 255, 0), "CSS functions run after the reference");
    let missing = page("url(#nope) invert(1)", "");
    assert_eq!(green(&missing, 50, 40), (255, 0, 0), "a missing reference drops the chain");
}

/// WPT filter-effects `visibility-hidden-element-with-filter-001` and
/// `svg-visibility-hidden-element-with-filter-002`: a `visibility: hidden`
/// box paints none of its own layers but still runs its `url()` filter, so an
/// `feFlood` covers the region; a hidden `<svg>` root still paints a shape's
/// filter. Without a filter the hidden box paints nothing.
#[test]
fn hidden_boxes_still_run_reference_filters() {
    let defs = "<svg width=0 height=0 style='position:absolute'><filter id=f x=0 y=0 width=1 height=1>\
        <feFlood flood-color=green/></filter></svg>";
    let color = |pm: &Pixmap, x: u32, y: u32| { let c = pm.pixel(x, y).unwrap(); (c.red(), c.green(), c.blue()) };
    let html = render(&format!("<style>body{{margin:0;background:white}}</style>\
        <div style='width:50px;height:50px;background:red;visibility:hidden;filter:url(#f)'></div>\
        <div style='width:50px;height:50px;background:red;visibility:hidden'></div>{defs}"), 100, 120);
    assert_eq!(color(&html, 25, 25), (0, 128, 0), "the flood paints");
    assert_eq!(color(&html, 25, 75), (255, 255, 255), "a hidden box without a filter paints nothing");
    let svg = render("<style>body{margin:0;background:white}</style><svg style='position:relative;\
        visibility:hidden;display:block' width=100 height=100><filter id=g filterUnits=userSpaceOnUse x=0 y=0 \
        width=100 height=100><feFlood flood-color=green/></filter>\
        <rect fill=red width=100 height=100 filter='url(#g)'/></svg>", 100, 100);
    assert_eq!(color(&svg, 50, 50), (0, 128, 0));
}

/// WPT filter-effects `effect-reference-rename-001`,
/// `reference-filter-update-on-attribute-change-001`: `filter: url(#id)`
/// resolves against the live SVG DOM, including ids and attributes changed
/// after the first paint. The probe harness runs no scripts, so this drives
/// the DOM API directly.
#[test]
fn svg_filter_references_follow_dom_mutations() {
    fn find_id(node: &crate::types::WebCore, id: &str) -> Option<u32> {
        if node.attributes.get("id").map(String::as_str) == Some(id) { return Some(node.node_id); }
        node.children.iter().find_map(|child| find_id(child, id))
    }
    let color = |pm: &Pixmap| { let c = pm.pixel(20, 20).unwrap(); (c.red(), c.green(), c.blue()) };
    let html = |reference: &str| format!("<style>body{{margin:0;background:white}}</style>\
        <svg width=0 height=0><filter id=Other x=0 y=0 width=1 height=1>\
        <feFlood id=flood flood-color=red/></filter></svg>\
        <div style='width:50px;height:50px;background:blue;filter:url(#{reference})'></div>");
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(&html("Mine"), 100.0);
    let mut pixmap = Pixmap::new(100, 100).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    assert_eq!(color(&pixmap), (0, 0, 255), "a missing reference drops the chain");
    let filter = find_id(&doc.root, "Other").unwrap();
    doc.set_attribute(filter, "id", "Mine");
    renderer.layout_engine().layout(&mut doc, 100.0);
    renderer.invalidate_display_list();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    assert_eq!(color(&pixmap), (255, 0, 0), "the renamed filter applies");

    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(&html("Other"), 100.0);
    renderer.render(&mut doc, &mut pixmap, 1.0);
    assert_eq!(color(&pixmap), (255, 0, 0));
    let flood = find_id(&doc.root, "flood").unwrap();
    doc.set_attribute(flood, "flood-color", "lime");
    renderer.layout_engine().layout(&mut doc, 100.0);
    renderer.invalidate_display_list();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    assert_eq!(color(&pixmap), (0, 255, 0), "the changed primitive applies");
}

/// css-images-3 §5.3 / WPT `image-orientation-none`: with
/// `image-orientation: none`, an `<img>` and a `content: url()` box use the
/// pixels as stored and ignore the EXIF orientation, while a background
/// image still rotates. Uses the WPT support JPEG (orientation 6, 50×100
/// stored) and is skipped when the WPT checkout is missing.
#[test]
fn image_orientation_none_ignores_exif_for_content_images() {
    use base64::Engine;
    let path = concat!(env!("CARGO_MANIFEST_DIR"),
        "/data/wpt/wpt/css/css-images/image-orientation/support/exif-orientation-6-ru.jpg");
    let Ok(bytes) = std::fs::read(path) else { return };
    let url = format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(&bytes));
    fn find<'a>(node: &'a crate::types::WebCore, id: &str) -> Option<&'a crate::types::WebCore> {
        if node.attributes.get("id").map(String::as_str) == Some(id) { return Some(node); }
        node.children.iter().find_map(|child| find(child, id))
    }
    let dir = std::path::Path::new(path).parent().unwrap().canonicalize().unwrap();
    let base = format!("file://{}/", dir.display());
    // `on` styles the image itself or (inherited) the body; `src` is a
    // `data:` URL or a same-origin `file:` URL relative to the base.
    let layout = |on: &str, orientation: &str, src: &str| {
        let html = format!("<style>body{{margin:0}} {on}{{image-orientation:{orientation}}}</style>\
            <img id=i src='{src}'>");
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_with_base(&html, &base, 400.0, 400.0);
        for _ in 0..400 {
            let idle = doc.images_in_flight.load(std::sync::atomic::Ordering::Acquire) == 0;
            let changed = doc.poll_pending_images();
            if changed { renderer.layout_engine().layout(&mut doc, 400.0); }
            if !changed && idle { break; }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        renderer.layout_engine().layout(&mut doc, 400.0);
        let r = find(&doc.root, "i").unwrap().layout.content_rect;
        (r.w.round() as u32, r.h.round() as u32)
    };
    for (on, src) in [("img", url.as_str()), ("body", "exif-orientation-6-ru.jpg")] {
        let (rotated, stored) = (layout(on, "from-image", src), layout(on, "none", src));
        assert_eq!((rotated.0, rotated.1), (stored.1, stored.0), "none keeps the stored size ({on}, {src:.20})");
        assert_ne!(rotated, stored, "{on}");
    }
}

/// css-images-3 §5.3 / WPT `image-orientation-from-image-dynamic1/2`:
/// changing `image-orientation` after the image committed re-commits it,
/// the stored pixels for `none` and the rotated ones for `from-image`, and
/// lays the box out again (orientation 6 swaps the natural size).
#[test]
fn image_orientation_changes_recommit_committed_images() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"),
        "/data/wpt/wpt/css/css-images/image-orientation/support/exif-orientation-6-ru.jpg");
    if std::fs::metadata(path).is_err() { return; }
    let dir = std::path::Path::new(path).parent().unwrap().canonicalize().unwrap();
    let base = format!("file://{}/", dir.display());
    for initial in ["none", "from-image"] {
        let html = format!("<style>body{{margin:0}} img{{image-orientation:{initial}}}</style>\
            <img id=i src='exif-orientation-6-ru.jpg'>");
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_with_base(&html, &base, 400.0, 400.0);
        for _ in 0..400 {
            let idle = doc.images_in_flight.load(std::sync::atomic::Ordering::Acquire) == 0;
            let changed = doc.poll_pending_images();
            if changed { renderer.layout_engine().layout(&mut doc, 400.0); }
            if !changed && idle { break; }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        renderer.layout_engine().layout(&mut doc, 400.0);
        let id = doc.get_element_by_id("i").unwrap();
        let size = |doc: &crate::types::Document| {
            let r = doc.get_bounding_client_rect(id).unwrap();
            (r.w.round() as u32, r.h.round() as u32)
        };
        let before = size(&doc);
        let other = if initial == "none" { "from-image" } else { "none" };
        doc.set_attribute(id, "style", &format!("image-orientation:{other}"));
        renderer.layout_engine().layout(&mut doc, 400.0);
        let after = size(&doc);
        assert_eq!(after, (before.1, before.0), "{initial} -> {other} swaps the size");
        doc.set_attribute(id, "style", &format!("image-orientation:{initial}"));
        renderer.layout_engine().layout(&mut doc, 400.0);
        assert_eq!(size(&doc), before, "{other} -> {initial} restores it");
    }
}

/// WPT `background-clip-content-box-002`, `box-shadow-039`…`042`,
/// css-animations `translation-animation-subpixel-offset`: box decorations
/// at fractional positions paint from one pixel-snapped border box, so the
/// background, border and box-shadow keep solid edges that agree with each
/// other and with an integer-positioned reference.
#[test]
fn fractional_box_decorations_snap_together() {
    let page = |x: f32, y: f32| render(&format!(
        "<style>body{{margin:0;background:white}} #t{{position:absolute;left:{x}px;top:{y}px;\
         width:40px;height:30px;background:green;border:2px solid blue;\
         box-shadow:50px 0 0 0 red}}</style><div id=t></div>"), 120, 60);
    let snapped = page(1.0, 11.0);
    for (x, y) in [(1.2, 10.8), (0.6, 11.4), (1.4, 10.6)] {
        assert_eq!(differing(&snapped, &page(x, y)), 0, "({x}, {y}) paints like (1, 11)");
    }
    let c = snapped.pixel(10, 20).unwrap();
    assert_eq!((c.red(), c.green(), c.blue()), (0, 128, 0));
    let shadow = snapped.pixel(51, 11).unwrap();
    assert_eq!((shadow.red(), shadow.green(), shadow.blue()), (255, 0, 0), "the shadow's edge is solid");
}

/// css-backgrounds-4 `background-clip: border-area` (WPT
/// `background-clip/clip-border-area-*`): backgrounds paint only where the
/// border does, the border box minus the padding box. It is not a valid
/// `background-origin`.
#[test]
fn background_clip_border_area_paints_only_the_border_ring() {
    let pm = render("<style>body{margin:0;background:white}\
        #t{margin:10px;width:60px;height:40px;border:10px solid transparent;\
        background:green;background-clip:border-area}</style><div id=t></div>", 120, 100);
    let rgb = |x: u32, y: u32| { let c = pm.pixel(x, y).unwrap(); (c.red(), c.green(), c.blue()) };
    assert_eq!(rgb(15, 15), (0, 128, 0), "the border area is painted");
    assert_eq!(rgb(85, 65), (0, 128, 0));
    assert_eq!(rgb(50, 40), (255, 255, 255), "the padding box is cut out");
    let mut style = crate::types::ComputedStyle::default();
    crate::css::apply_property(&mut style, "background-clip", "border-area");
    assert_eq!(style.background.background_clip, crate::types::BackgroundClip::BorderArea);
    crate::css::apply_property(&mut style, "background-origin", "border-area");
    assert_ne!(style.background.background_origin, crate::types::BackgroundClip::BorderArea);
}

/// HTML §4.8.7: an `<object>` whose image cannot be decoded represents its
/// fallback content, so its children render once the load fails.
#[test]
fn failed_object_image_renders_its_fallback_children() {
    let html = "<style>body{margin:0;background:white}</style>\
        <object type='image/png' data='data:image/png;base64,AAAA' width=80 height=40>\
        <div style='width:60px;height:30px;background:green'></div></object>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(html, 200.0);
    for _ in 0..400 {
        // Zero in flight is read before the poll: results are sent before
        // the count drops, so a later read could miss the failed decode.
        let idle = doc.images_in_flight.load(std::sync::atomic::Ordering::Acquire) == 0;
        let changed = doc.poll_pending_images();
        if changed { renderer.layout_engine().layout(&mut doc, 200.0); }
        if !changed && idle { break; }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let mut pixmap = Pixmap::new(200, 80).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    let c = pixmap.pixel(20, 10).unwrap();
    assert_eq!((c.red(), c.green(), c.blue()), (0, 128, 0), "the fallback child paints");
}

/// css-masking-1 §5: a shape `clip-path` clips the element's finished paint
/// once. Clipping each draw separately let the antialiased edge of a red
/// background show through the green painted over it.
#[test]
fn clip_path_shapes_clip_the_composited_element_once() {
    let pm = render("<style>body{margin:0;background:white}</style>\
        <div style='width:100px;height:100px;background:red;clip-path:polygon(0 0,100% 10%,60% 100%)'>\
        <div style='width:100px;height:100px;background:green'></div></div>", 120, 120);
    for (i, p) in pm.pixels().iter().enumerate() {
        let c = p.demultiply();
        assert!(!(c.red() > c.green() && c.red() > 20), "red fringe at {i}: ({}, {}, {})", c.red(), c.green(), c.blue());
    }
}

/// css-backgrounds-3 §3.9 / css-images-3 §5.3: an SVG background with only a
/// natural width (no height, no ratio) keeps that width and takes the
/// positioning area's height; with `16px auto` the missing height also comes
/// from the area; a natural height alone keeps its height.
#[test]
fn svg_background_sizes_fill_missing_natural_dimensions_from_the_area() {
    let svg = |attrs: &str| format!("data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' {attrs}>\
        <rect width='100%' height='100%' fill='lime'/></svg>").replace('\'', "%27").replace('<', "%3C").replace('>', "%3E");
    let page = |attrs: &str, size: &str| render_loaded(&format!("<style>body{{margin:0;background:white}}\
        div{{width:100px;height:60px;background:url(\"{}\") no-repeat;background-size:{size}}}</style><div></div>",
        svg(attrs)), 120, 80);
    let lime_extent = |pm: &Pixmap| {
        let lime = |x: u32, y: u32| { let c = pm.pixel(x, y).unwrap(); c.green() > 200 && c.red() < 50 };
        ((0..120).filter(|x| lime(*x, 1)).count(), (0..80).filter(|y| lime(1, *y)).count())
    };
    assert_eq!(lime_extent(&page("width='8px'", "auto")), (8, 60), "width only, auto");
    assert_eq!(lime_extent(&page("width='8px'", "16px auto")), (16, 60), "width only, 16px auto");
    assert_eq!(lime_extent(&page("height='8px'", "16px auto")), (16, 8), "height only, 16px auto");
    assert_eq!(lime_extent(&page("width='8px' height='4px'", "16px auto")), (16, 8), "ratio from both");
    assert_eq!(lime_extent(&page("viewBox='0 0 2 1'", "auto")), (100, 50), "ratio only: contain");
}

/// SVG 2 §16.2: a background URL fragment naming a `<view>` gives the image
/// that view's `viewBox`, so the ratio (2:1 here) sizes `cover` (WPT
/// `background-size-cover-svg-view`). Without it the root has no ratio and
/// `cover` filled the area with the whole red-edged symbol.
#[test]
fn svg_background_view_fragment_sets_the_view_box() {
    let svg = "<svg xmlns='http://www.w3.org/2000/svg'><symbol id='s' viewBox='0 0 16 8'>\
        <rect width='16' height='8' fill='red'/><rect x='4' width='8' height='8' fill='lime'/></symbol>\
        <use href='#s'/><view id='v' viewBox='0 0 16 8'/></svg>";
    let url = format!("data:image/svg+xml,{}#v", svg.replace('\'', "%27").replace('<', "%3C")
        .replace('>', "%3E").replace('#', "%23"));
    let pm = render_loaded(&format!("<style>body{{margin:0;background:white}}\
        div{{width:100px;height:100px;background:url(\"{url}\") 50% no-repeat;background-size:cover}}</style>\
        <div></div>"), 120, 120);
    for (x, y) in [(1, 1), (98, 1), (50, 50), (1, 98), (98, 98)] {
        let c = pm.pixel(x, y).unwrap();
        assert!(c.green() > 200 && c.red() < 50, "lime at ({x}, {y}): {c:?}");
    }
}

/// css-backgrounds-3 §3.9: `cover` over a 2147483647:1 `viewBox` gives a
/// concrete width near 1.6e12 px; only the visible window is rasterized, so
/// the area is filled instead of the oversized raster being dropped (WPT
/// `background-size/vector/tall--cover--height`).
#[test]
fn svg_background_cover_with_an_extreme_view_box_paints_the_visible_part() {
    for (attrs, size) in [("width='8px' viewBox='0 0 2147483647 1'", (60, 100)),
        ("height='8px' viewBox='0 0 1 2147483647'", (100, 60))] {
        let url = format!("data:image/svg+xml,%3Csvg xmlns=%27http://www.w3.org/2000/svg%27 {} \
            preserveAspectRatio=%27none%27%3E%3Crect width=%27100%25%27 height=%27100%25%27 fill=%27lime%27/%3E%3C/svg%3E",
            attrs.replace('\'', "%27"));
        let pm = render_loaded(&format!("<style>body{{margin:0;background:white}}\
            div{{width:{}px;height:{}px;background:url(\"{url}\") no-repeat;background-size:cover}}</style>\
            <div></div>", size.0, size.1), 120, 120);
        for (x, y) in [(1, 1), (size.0 - 2, 1), (1, size.1 - 2), (size.0 - 2, size.1 - 2)] {
            let c = pm.pixel(x, y).unwrap();
            assert!(c.green() > 200 && c.red() < 50, "{attrs}: lime at ({x}, {y}): {c:?}");
        }
        let outside = pm.pixel(size.0 + 2, size.1 + 2).unwrap();
        assert!(outside.red() > 240, "{attrs}: nothing outside the box");
    }
}

/// css-images-3 §5.3 `image-orientation: from-image` (initial): decoded
/// rasters take their EXIF orientation. Orientation 6 turns a 2×1 image a
/// quarter turn clockwise, so it decodes as 1×2.
#[test]
fn exif_orientation_rotates_decoded_rasters() {
    use crate::images::{apply_exif_orientation, exif_orientation};
    // A minimal TIFF block: little-endian, one IFD0 entry, tag 0x0112 = 6.
    let tiff = [b'I', b'I', 42, 0, 8, 0, 0, 0, 1, 0, 0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    let mut jpeg = vec![0xff, 0xd8, 0xff, 0xe1];
    let segment_len = (2 + 6 + tiff.len()) as u16;
    jpeg.extend_from_slice(&segment_len.to_be_bytes());
    jpeg.extend_from_slice(b"Exif\0\0");
    jpeg.extend_from_slice(&tiff);
    jpeg.extend_from_slice(&[0xff, 0xd9]);
    assert_eq!(exif_orientation(&jpeg), 6);
    assert_eq!(exif_orientation(&[0xff, 0xd8, 0xff, 0xd9]), 1);
    // Left pixel red, right pixel blue: after a clockwise quarter turn red is on top.
    let pixels = std::sync::Arc::new(vec![255, 0, 0, 255, 0, 0, 255, 255]);
    let (out, w, h) = apply_exif_orientation(pixels.clone(), 2, 1, 6);
    assert_eq!((w, h), (1, 2));
    assert_eq!(&out[..4], &[255, 0, 0, 255]);
    let (out, w, h) = apply_exif_orientation(pixels, 2, 1, 8);
    assert_eq!((w, h, &out[..4]), (1, 2, &[0, 0, 255, 255][..]), "counter-clockwise puts blue on top");
}

/// css-images-3 §5.3 (url-metadata): a PNG's EXIF counts only before the
/// image data, so a late `eXIf` is ignored; ImageMagick's text-chunk profile
/// ("Raw profile type exif", zTXt) is read like an `eXIf` chunk (WPT
/// `image-orientation-exif-png`, `-2`, `-3`).
#[test]
fn png_exif_orientation_counts_only_before_the_image_data() {
    use crate::images::exif_orientation;
    let tiff = [b'I', b'I', 42, 0, 8, 0, 0, 0, 1, 0, 0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    let encode = |profile: bool| {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, 1, 1);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        if profile {
            let mut payload = b"Exif\0\0".to_vec();
            payload.extend_from_slice(&tiff);
            let hex: String = payload.iter().map(|b| format!("{b:02x}")).collect();
            encoder.add_ztxt_chunk("Raw profile type exif".into(),
                format!("\nexif\n    {}\n{hex}\n", payload.len())).unwrap();
        }
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[255, 0, 0, 255]).unwrap();
        drop(writer);
        out
    };
    assert_eq!(exif_orientation(&encode(true)), 6, "zTXt raw profile before IDAT");
    let plain = encode(false);
    assert_eq!(exif_orientation(&plain), 1);
    let chunk = {
        let mut chunk = (tiff.len() as u32).to_be_bytes().to_vec();
        chunk.extend_from_slice(b"eXIf");
        chunk.extend_from_slice(&tiff);
        chunk.extend_from_slice(&[0; 4]);
        chunk
    };
    let insert = |at: usize| { let mut bytes = plain.clone(); bytes.splice(at..at, chunk.iter().copied()); bytes };
    assert_eq!(exif_orientation(&insert(8 + 25)), 6, "eXIf after IHDR");
    assert_eq!(exif_orientation(&insert(plain.len() - 12)), 1, "eXIf after IDAT is ignored");
}

/// css-masking-1 §mask-image with css-images-3 §5.3: an SVG mask image with
/// no natural size takes the mask positioning area as its concrete size and
/// renders at that size (WPT `mask-composite-1a`, `mask-clip-1`). It was
/// rasterized at 300×150 and stretched, which smeared the edge between its
/// halves; an explicit `mask-size` must size the vector, not the raster.
#[test]
fn svg_mask_images_without_natural_size_fill_the_positioning_area() {
    let svg = "data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg'>\
        <rect width='100%' height='50%' fill-opacity='0'/><rect y='50%' width='100%' height='50%'/></svg>"
        .replace('\'', "%27").replace('<', "%3C").replace('>', "%3E");
    let page = |size: &str| render_loaded(&format!("<style>body{{margin:0;background:white}}\
        div{{width:100px;height:100px;background:blue;mask-image:url(\"{svg}\");mask-size:{size};\
        mask-repeat:no-repeat}}</style><div></div>"), 120, 120);
    let blue = |pm: &Pixmap, x: u32, y: u32| { let c = pm.pixel(x, y).unwrap(); c.blue() > 240 && c.red() < 10 };
    let white = |pm: &Pixmap, x: u32, y: u32| { let c = pm.pixel(x, y).unwrap(); c.red() > 245 && c.blue() > 245 };
    let auto = page("auto");
    assert!(white(&auto, 50, 10) && white(&auto, 50, 48), "top half masked away");
    assert!(blue(&auto, 50, 51) && blue(&auto, 99, 99), "bottom half kept");
    let half = page("50px 50px");
    assert!(white(&half, 25, 24) && blue(&half, 25, 26) && white(&half, 75, 75), "explicit size");
}

/// HTML §13.2.6.5 (foreign content): inline SVG end tags match open elements
/// by lowercased name, so `</clippath>` closes `<clipPath>` and a stray end
/// tag is ignored. Our XML-strict SVG parser rejected the whole `<svg>`, so
/// WPT `clip-path-shape-control-points-ref` lost its clip path.
#[test]
fn inline_svg_end_tags_match_case_insensitively() {
    let page = |close: &str| render(&format!("<style>body{{margin:0;background:white}}\
        #s{{width:100px;height:100px;background:green;clip-path:url(#c)}}</style><div id=s></div>\
        <svg width=0 height=0><defs><clipPath id=c><rect width=50 height=50 />{close}</defs></svg>"), 120, 120);
    let strict = page("</clipPath>");
    let green = |pm: &Pixmap, x, y| pm.pixel(x, y).unwrap().green() > 100 && pm.pixel(x, y).unwrap().red() < 50;
    assert!(green(&strict, 25, 25) && !green(&strict, 75, 75), "camel-case end tag clips");
    for close in ["</clippath>", "</CLIPPATH></nonexistent>", "</nonexistent></clipPath>"] {
        assert_eq!(differing(&strict, &page(close)), 0, "{close}");
    }
}

/// css-backgrounds-4 `background-clip: border-area` clips to the area the
/// border paints, honoring its style (WPT `clip-border-area-double`): a
/// double border leaves its middle third and the padding box unpainted, and
/// dots leave the gaps between them.
#[test]
fn background_clip_border_area_follows_the_border_style() {
    let page = |style: &str| render(&format!("<style>body{{margin:0;background:white}}\
        div{{width:120px;height:90px;border:30px {style} transparent;background:blue;\
        background-clip:border-area}}</style><div></div>"), 200, 160);
    let blue = |pm: &Pixmap, x: u32, y: u32| { let c = pm.pixel(x, y).unwrap(); c.blue() > 240 && c.red() < 10 };
    let white = |pm: &Pixmap, x: u32, y: u32| { let c = pm.pixel(x, y).unwrap(); c.red() > 245 && c.blue() > 245 };
    let double = page("double");
    assert!(blue(&double, 5, 75) && white(&double, 15, 75) && blue(&double, 25, 75), "double stripes and gap");
    assert!(white(&double, 90, 75), "padding box");
    let solid = page("solid");
    assert!(blue(&solid, 15, 75) && white(&solid, 90, 75), "solid ring");
    let dotted = page("dotted");
    let row: Vec<bool> = (0..180).map(|x| blue(&dotted, x, 15)).collect();
    assert!(row.iter().any(|b| *b) && row.iter().filter(|b| !**b).count() > 30, "dots and gaps along the top");
}

/// Filter Effects 1 §tainted-filter-primitives: a `currentcolor` flood or
/// drop-shadow taints its result, tainting propagates to the primitives
/// that read it, and `feDisplacementMap` ignores a tainted `in2` (it passes
/// `in` through). WPT `tainting-feflood-002`, `tainting-css-dropshadow-currentcolor`.
#[test]
fn tainted_displacement_maps_pass_their_input_through() {
    let green = |pm: &Pixmap, x, y| { let c = pm.pixel(x, y).unwrap(); c.green() > 100 && c.red() < 30 && c.alpha() == 255 };
    let svg = |flood: &str| render(&format!("<style>body{{margin:0;background:white}}</style>\
        <svg width=100 height=100 style='display:block'><filter id=f color-interpolation-filters=sRGB filterUnits=userSpaceOnUse>\
        <feFlood flood-color='{flood}' style='color: rgb(0%, 100%, 50%)'/><feBlend/>\
        <feDisplacementMap in='SourceGraphic' xChannelSelector='G' yChannelSelector='B' scale='100'/></filter>\
        <rect width=100 height=100 fill=green filter='url(#f)'/></svg>"), 100, 100);
    assert!(green(&svg("currentcolor"), 75, 50), "tainted map: input unchanged");
    assert!(green(&svg("color-mix(in srgb, currentcolor 99.9%, black)"), 75, 50), "currentcolor inside a function");
    assert!(!green(&svg("rgb(0%, 100%, 50%)"), 75, 50), "untainted map displaces by half the box");
    let css = |shadow: &str| render(&format!("<style>body{{margin:0;background:white}}\
        div{{width:100px;height:100px;background:green;color:green;filter:{shadow} url(#d)}}</style>\
        <svg style='display:none'><filter id=d color-interpolation-filters=sRGB>\
        <feDisplacementMap in='SourceGraphic' in2='SourceGraphic' xChannelSelector='R' scale='200'/></filter></svg>\
        <div></div>"), 100, 100);
    assert!(green(&css("drop-shadow(0px 0px 0px currentColor)"), 50, 50), "currentColor shadow taints the chain");
    assert!(green(&css("drop-shadow(0px 0px 0px)"), 50, 50), "omitted shadow color is currentcolor");
    assert!(!green(&css("drop-shadow(0px 0px 0px green)"), 50, 50), "a literal color does not taint");
}

/// css-masking-1 §mask-image applies to SVG elements, positioned in the
/// object bounding box for `fill-box` and the stroke box for the initial
/// `border-box` origin (WPT `mask-repeat-1-svg`, `mask-position-1a-svg`).
/// SVG 2 geometry properties set from CSS (`x`, `width`, ...) override the
/// attributes.
#[test]
fn css_mask_images_and_geometry_properties_apply_to_svg_elements() {
    let blue = "data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='50' height='50'>\
        <rect width='50' height='50' fill='blue'/></svg>".replace('\'', "%27").replace('<', "%3C").replace('>', "%3E");
    let page = |rule: &str| render_loaded(&format!("<style>body{{margin:0;background:white}} svg{{display:block}}\
        rect{{fill:purple;{rule}}}</style><svg width=200 height=200><rect x=10 y=10 width=100 height=100 /></svg>"),
        200, 200);
    let purple = |pm: &Pixmap, x, y| { let c = pm.pixel(x, y).unwrap(); c.red() > 100 && c.green() < 30 && c.blue() > 100 };
    let masked = page(&format!("mask-image:url(\"{blue}\");mask-repeat:no-repeat"));
    assert!(purple(&masked, 30, 30) && !purple(&masked, 80, 30) && !purple(&masked, 30, 80), "one 50px tile");
    let repeated = page(&format!("mask-image:url(\"{blue}\")"));
    assert!(purple(&repeated, 80, 80), "repeat fills the box");
    let positioned = page(&format!("mask-image:url(\"{blue}\");mask-repeat:no-repeat;mask-position:right bottom"));
    assert!(!purple(&positioned, 30, 30) && purple(&positioned, 100, 100), "positioned at the far corner");
    // Document rules reach `width`/`height`; `x`/`y` come from the style attribute.
    let geometry = render(&format!("<style>body{{margin:0;background:white}} svg{{display:block}}\
        rect{{fill:purple;width:20px;height:30px}}</style><svg width=200 height=200>\
        <rect x=10 y=10 width=100 height=100 style='x:5px;y:5px'/></svg>"), 200, 200);
    assert!(purple(&geometry, 6, 33) && !purple(&geometry, 26, 20) && !purple(&geometry, 50, 50), "CSS geometry");
}

/// WPT css-ui `box-sizing-007`..`025`: an `<img>` at a fractional inline
/// position snaps its content (and the content-box clip around it) like the
/// box background, so no antialiased column shows at its edge.
#[test]
fn replaced_images_at_fractional_positions_snap_like_backgrounds() {
    let svg = "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='100' height='100'%3E\
        %3Crect width='100' height='100' fill='green'/%3E%3C/svg%3E";
    let test = render_loaded(&format!("<style>body{{margin:0;background:white}}\
        img{{position:absolute;left:10.45px;top:0;box-sizing:border-box;height:auto;width:auto;\
        max-height:50px;padding-bottom:10px;background:white}}</style><img src=\"{svg}\">"), 100, 80);
    let reference = render("<style>body{margin:0;background:white}\
        div{position:absolute;left:10px;top:0;width:40px;height:40px;background:green}</style><div></div>", 100, 80);
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(&format!("<style>body{{margin:0}}img{{position:absolute;left:10.45px;\
        width:40px;height:40px}}</style><img src=\"{svg}\">"), 100.0);
    for _ in 0..400 {
        let idle = doc.images_in_flight.load(std::sync::atomic::Ordering::Acquire) == 0;
        if doc.poll_pending_images() { renderer.layout_engine().layout(&mut doc, 100.0); } else if idle { break; }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 100.0, 80.0);
    let rects: Vec<String> = list.commands.iter().filter_map(|cmd| match cmd {
        crate::renderer::display_list::PaintCmd::Image { rect, .. } => Some(format!("image {rect:?}")),
        crate::renderer::display_list::PaintCmd::PushClip { rect, .. } => Some(format!("clip {rect:?}")),
        _ => None,
    }).collect();
    assert!(!rects.is_empty() && list.commands.iter().all(|cmd| match cmd {
        crate::renderer::display_list::PaintCmd::Image { rect, .. }
        | crate::renderer::display_list::PaintCmd::PushClip { rect, .. } => rect.x.fract() == 0.0 && rect.w.fract() == 0.0,
        _ => true,
    }), "{rects:?}");
    assert_eq!(differing(&test, &reference), 0);
}

/// WPT css-pseudo `first-letter-001`: inline-box backgrounds snap to whole
/// pixels like block ones (Chrome 156 snaps a `::first-letter` or `<span>`
/// background at x 10.3 to 10). An unsnapped white `<span>` after a floated
/// letter left a red column of its snapped block at the right edge and
/// bled into the float's last column. `::first-line` backgrounds snap too.
#[test]
fn inline_box_backgrounds_snap_like_block_boxes() {
    let test = render("<style>body{margin:0;background:white}\
        div{font-size:50px;position:absolute;left:30px;top:20px;background:red}span{background:white}\
        div::first-letter{color:green;background:green;float:left}</style><div>a<span>&nbsp;</span></div>", 120, 100);
    let reference = render("<style>body{margin:0;background:white}\
        div{font-size:50px;position:absolute;left:30px;top:20px}\
        span{color:green;background:green;float:left}</style><div><span>a</span></div>", 120, 100);
    assert_eq!(differing(&test, &reference), 0);
    let mut renderer = Renderer::new();
    let doc = renderer.load_html("<style>body{margin:0;font:17px serif}div{margin-left:10.3px}\
        div::first-line{background:rgb(0,255,255)}b{background:rgb(255,255,0)}</style>\
        <div>ab <b>cd</b> ef</div>", 300.0);
    let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 300.0, 100.0);
    let fills: Vec<_> = list.commands.iter().filter_map(|cmd| match cmd {
        crate::renderer::display_list::PaintCmd::FillRect { rect, color, .. } if color.b == 0 || color.r == 0 => Some(*rect),
        _ => None,
    }).collect();
    assert_eq!(fills.len(), 2, "{fills:?}");
    assert!(fills.iter().all(|rect| [rect.x, rect.y, rect.w, rect.h].iter().all(|v| v.fract() == 0.0)), "{fills:?}");
}

/// WPT css-tables/tentative `collapsed-borders-painting-order-001…003, 007,
/// 008, 011` (csswg-drafts#11570): a collapsed table's borders, including the
/// edges its cells win, paint in front of the borders of block descendants
/// and of nested collapsed tables. A cell's edges used to paint with the
/// cell's own border, under its contents.
#[test]
fn collapsed_table_borders_paint_over_block_descendants() {
    let reference = render("<style>body{margin:0;background:white}</style>\
        <div style='width:100px;height:100px;background:green'></div>", 160, 140);
    let inner_div = "<div style='border:50px solid red;margin:-50px'></div>";
    let inner_table = "<table style='border-collapse:collapse;margin:-50px'>\
        <td style='border:50px solid red;padding:0'></td></table>";
    for table in ["", "position:relative", "display:inline-table;vertical-align:top"] {
        for inner in [inner_div, inner_table] {
            let test = render(&format!("<style>body{{margin:0;background:white}}</style>\
                <table style='border-collapse:collapse;{table}'><td style='border:50px solid green;padding:0'>\
                {inner}</td></table>"), 160, 140);
            assert_eq!(differing(&test, &reference), 0, "{table} {inner}");
        }
    }
    // Inline content still paints over them (`collapsed-border-paint-phase-001`).
    let test = render("<style>body{margin:0;background:white}</style>\
        <table style='border-collapse:collapse;border-spacing:0'><td style='border-right:50px solid red;padding:0'>\
        <div style='width:50px;line-height:0'><div style='display:inline-block;width:100px;height:100px;background:green'></div>\
        </div></td></table>", 160, 140);
    assert_eq!(differing(&test, &reference), 0, "inline-block over the border");
    // Also when the cell holds a decorated block: the edges go between the
    // block backgrounds and the inline content (csswg-drafts#11570).
    let test = render("<style>body{margin:0;background:white}</style>\
        <table style='border-collapse:collapse;border-spacing:0'><td style='border-right:50px solid red;padding:0'>\
        <div style='width:50px;height:0;background:green'></div>\
        <div style='width:50px;line-height:0'><div style='display:inline-block;width:100px;height:100px;background:green'></div>\
        </div></td></table>", 160, 140);
    assert_eq!(differing(&test, &reference), 0, "inline-block over the border beside a decorated block");
}

/// A positioned, transformed or translucent row or row group paints its
/// cells in its own layer, so their collapsed edges stay with them: above
/// the cell backgrounds, and under the row's opacity or transform.
#[test]
fn layered_rows_keep_their_cells_collapsed_borders() {
    for (row, group) in [("position:relative", ""), ("opacity:0.5", ""), ("transform:translateX(0)", ""),
        ("", "position:relative"), ("", "opacity:0.5"), ("position:relative;z-index:1", "")]
    {
        let page = render(&format!("<style>body{{margin:0;background:white}}</style>\
            <table style='border-collapse:collapse'><tbody style='{group}'><tr style='{row}'>\
            <td style='border:10px solid rgb(0,128,0);background:yellow;padding:0;width:50px;height:50px'></td>\
            </tr></tbody></table>"), 120, 120);
        for (x, y) in [(4u32, 35u32), (35, 4), (66, 35), (35, 66)] {
            let pixel = page.pixel(x, y).unwrap();
            assert!(pixel.green() > pixel.red().saturating_add(40) && pixel.blue() < 200,
                "{row}/{group} at {x},{y}: {pixel:?}");
        }
        let inside = page.pixel(35, 35).unwrap();
        assert!(inside.red() > 200 && inside.blue() < 160, "{row}/{group}: {inside:?}");
    }
}

/// CSS 2 Appendix E: floats paint after the backgrounds of in-flow blocks,
/// so a block running under a float leaves it visible, in a multicol
/// container too (WPT css-multicol `float-and-block`).
#[test]
fn floats_paint_over_following_block_backgrounds() {
    let reference = render("<style>body{margin:0;background:white}</style>\
        <div style='width:100px;height:100px;background:green'></div>", 160, 140);
    for (container, float_width, height) in [("width:100px", 100, 100), ("columns:2;column-gap:0;width:100px", 50, 200)] {
        let test = render(&format!("<style>body{{margin:0;background:white}}</style><div style='{container}'>\
            <div style='float:left;width:{float_width}px;height:{height}px;background:green'></div>\
            <div style='height:{height}px;background:red'></div></div>"), 160, 140);
        assert_eq!(differing(&test, &reference), 0, "{container}");
    }
}

/// WPT css-content `quotes-005`: in a right-to-left paragraph whose Arabic
/// letters come from a fallback face, a quote mark from the primary face
/// sits on the logical side of its word, as the generated `<q>` marks do.
#[test]
fn rtl_plain_text_quote_marks_match_generated_quotes() {
    let page = |body: &str| format!("<style>body{{margin:0;background:white;font:32px serif}}</style><p dir=rtl>{body}</p>");
    let generated = render(&page("<q>\u{648}\u{627}\u{62d}\u{62f}</q>"), 300, 80);
    let literal_html = page("\u{201c}\u{648}\u{627}\u{62d}\u{62f}\u{201d}");
    let literal = render(&literal_html, 300, 80);
    let mut renderer = Renderer::new();
    let doc = renderer.load_html(&literal_html, 300.0);
    let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 300.0, 80.0);
    let texts: Vec<String> = list.commands.iter().filter_map(|cmd| match cmd {
        crate::renderer::display_list::PaintCmd::Text { text, x, font_family, .. } => Some(format!("{x:.1} {text:?} {font_family:?}")),
        _ => None,
    }).collect();
    let glyphs = {
        use cosmic_text::{Attrs, Buffer, Family, Metrics, Shaping};
        let fonts = &mut renderer.font_system;
        let text = "\u{201c}\u{648}\u{627}\u{62d}\u{62f}\u{201d}";
        let attrs = Attrs::new().family(Family::Serif);
        let spans = crate::layout::inline_layout::resolved_css_font_spans(fonts, text, "serif", &attrs, Default::default());
        let mut buffer = Buffer::new(fonts, Metrics::new(32.0, 37.0));
        buffer.set_rich_text(spans.iter().map(|span| (span.text, span.attrs.as_attrs())), &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(fonts, false);
        let run = buffer.layout_runs().next().unwrap();
        let fixed = crate::layout::inline_layout::bidi_visual_glyphs(run.glyphs);
        format!("{:?} -> {:?}", run.glyphs.iter().map(|g| (g.start, g.x.round(), g.level.number())).collect::<Vec<_>>(),
            fixed.iter().map(|g| (g.start, g.x.round())).collect::<Vec<_>>())
    };
    let ink = |pixmap: &Pixmap| (0..300u32).filter(|x| (0..80u32).any(|y| {
        let p = pixmap.pixel(*x, y).unwrap(); p.red() < 128 })).collect::<Vec<_>>();
    assert_eq!(differing(&generated, &literal), 0, "{texts:?} {glyphs} gen {:?} lit {:?}", ink(&generated), ink(&literal));
}

/// Filter Effects 1 §FilterCSSImageValue / WPT `filter-function-001`..`007`:
/// `filter(url(...), <filters>)` runs the list over the image at the size it
/// paints at, so a 50px `drop-shadow()` of a 20×10 image stretched to
/// 100×100 fills the other half (background shorthand and `content`). A
/// border image is filtered at the scale its slices are drawn at. Masks do
/// not run the list, so `filter()` over a URL stays invalid there. Uses the
/// WPT support PNGs (left half green, right half transparent) and is
/// skipped when the WPT checkout is missing.
#[test]
fn filter_function_runs_over_url_images_at_their_painted_size() {
    use base64::Engine;
    let dir = concat!(env!("CARGO_MANIFEST_DIR"),
        "/data/wpt/wpt/css/filter-effects/filter-function/resources/");
    let url = |name: &str| std::fs::read(format!("{dir}{name}")).ok().map(|bytes|
        format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(&bytes)));
    let (Some(small), Some(big), Some(square)) = (url("green-transparent-20x10.png"),
        url("green-transparent-200x200.png"), url("green-transparent-80x80.png")) else { return };
    let green = |pixmap: &Pixmap, label: &str, offset: u32| {
        for (x, y) in [(5, 5), (45, 50), (55, 50), (95, 95), (75, 20)] {
            let p = pixmap.pixel(x + offset, y + offset).unwrap();
            assert!(p.red() < 10 && (p.green() as i32 - 128).abs() < 10 && p.alpha() == 255,
                "{label} at ({x},{y}): {p:?}");
        }
    };
    let background = render_loaded(&format!("<style>body{{margin:0}} div{{width:100px;height:100px;\
        image-rendering:crisp-edges;background:filter(url({small}), drop-shadow(50px 0 0 green)) \
        top left / 100px 100px no-repeat, red}}</style><div></div>"), 120, 120);
    green(&background, "background", 0);
    let content = render_loaded(&format!("<style>body{{margin:0}} div{{width:100px;height:100px;\
        background:red;image-rendering:crisp-edges;\
        content:filter(url({small}), drop-shadow(50px 0 0 green))}}</style><div></div>"), 120, 120);
    green(&content, "content", 0);
    for (image, slice) in [(&big, 75), (&square, 30)] {
        let border = render_loaded(&format!("<style>body{{margin:0}} .t{{position:relative;left:25px;top:25px;\
            width:50px;height:100px;box-sizing:border-box;border:25px solid black;image-rendering:crisp-edges;\
            border-image:filter(url({image}), drop-shadow(50px 0 0 green)) {slice} / 75px / 50px}}\
            .r{{position:absolute;left:-25px;top:-25px;width:100px;height:100px;background:red;z-index:-1}}\
            </style><div class=t><div class=r></div></div>"), 160, 160);
        green(&border, &format!("border-image slice {slice}"), 25);
    }
    let style = |value: &str| {
        let mut style = crate::types::ComputedStyle::default();
        crate::css::apply_property(&mut style, "mask-image", value);
        style.rare().mask_image_url.clone()
    };
    // Mask layers run the list too (WPT `filter-function-004`), so it parses.
    assert_eq!(style(&format!("filter(url({small}), invert(1))")), small);
}

/// filter-effects-2 §BackdropFilterProperty / WPT `backdrop-filter-edge-clipping`:
/// the backdrop a filter reads is the element's own bounds, with samples
/// beyond them mirrored back in, so green just outside a blurred box does
/// not bleed into it.
#[test]
fn backdrop_filter_mirrors_its_input_at_the_element_edges() {
    let page = render("<style>body{margin:0;background:white} div{position:absolute;top:0;height:100px}\
        </style><div style='left:70px;width:30px;background:green'></div>\
        <div style='left:100px;width:100px;backdrop-filter:blur(10px)'></div>", 240, 120);
    let p = page.pixel(101, 50).unwrap();
    assert!(p.red() > 250 && p.blue() > 250, "{p:?}");
}

/// web-animations-1 §side-effects: an in-effect opacity animation (paused,
/// or finished with a forwards fill) acts as `will-change: opacity`, so the
/// element is a backdrop root (filter-effects-2 §backdrop-root) and its
/// child's `backdrop-filter: invert(1)` reads only the root's own empty
/// content: the black page stays black (WPT
/// `backdrop-filter-backdrop-root-animation-in-effect`). Without the
/// animation the child inverts the page to white.
#[test]
fn an_in_effect_opacity_animation_makes_a_backdrop_root() {
    let markup = |animation: &str| format!("<style>body{{margin:0;background:black}} \
        @keyframes keep{{from,to{{opacity:1}}}} .c{{width:100px;height:100px;{animation}}} \
        .f{{width:100%;height:100%;backdrop-filter:invert(1)}}</style><div class=c><div class=f></div></div>");
    for animation in ["animation:keep 1s -0.5s paused", "animation:keep 1s -2s forwards"] {
        let page = render(&markup(animation), 120, 120);
        let p = page.pixel(50, 50).unwrap();
        assert!(p.red() < 5 && p.green() < 5 && p.blue() < 5, "{animation}: {p:?}");
    }
    let plain = render(&markup(""), 120, 120);
    let p = plain.pixel(50, 50).unwrap();
    assert!(p.red() > 250 && p.green() > 250 && p.blue() > 250, "{p:?}");
}

/// filter-effects-2 §BackdropFilterProperty on an SVG `foreignObject`: it is
/// a CSS box whose backdrop is the page beneath the SVG, not the SVG's own
/// transparent raster (WPT `backdrop-filter-svg-foreignObject`): inverting
/// over green gives #ff7fff and over white gives black. A `transform` on the
/// `foreignObject` moves its box, and an `opacity` halves the result.
#[test]
fn foreign_object_backdrop_filter_samples_the_page() {
    // The SVG is positioned by `.c`, so the 100px `foreignObject` covers
    // (60,150)-(160,250) and overlaps the green box's lower right quarter.
    let page = render("<style>body{margin:0;background:white} .c{position:absolute;background:green;\
        width:100px;height:100px;left:10px;top:100px} svg{position:absolute;width:200px;height:200px;\
        left:50px;top:50px} .f{width:100px;height:100px;backdrop-filter:invert(1)}</style>\
        <div class=c><svg><foreignObject class=f></foreignObject></svg></div>", 260, 260);
    let over_green = page.pixel(80, 170).unwrap();
    assert!(over_green.red() > 250 && (over_green.green() as i32 - 127).abs() < 3 && over_green.blue() > 250,
        "{over_green:?}");
    let over_white = page.pixel(130, 170).unwrap();
    assert!(over_white.red() < 5 && over_white.green() < 5 && over_white.blue() < 5, "{over_white:?}");
    let outside = page.pixel(30, 120).unwrap();
    assert!(outside.red() < 5 && (outside.green() as i32 - 128).abs() < 3, "{outside:?}");
    let beyond = page.pixel(165, 245).unwrap();
    assert!(beyond.red() > 250 && beyond.green() > 250, "{beyond:?}");
    let moved = render("<style>body{margin:0;background:white} svg{position:absolute;width:200px;\
        height:200px;left:0;top:0} .f{width:50px;height:50px;backdrop-filter:invert(1);\
        transform:translate(100px,100px)}</style><svg><foreignObject class=f></foreignObject></svg>", 200, 200);
    let shifted = moved.pixel(125, 125).unwrap();
    assert!(shifted.red() < 5 && shifted.green() < 5, "{shifted:?}");
    let origin = moved.pixel(25, 25).unwrap();
    assert!(origin.red() > 250 && origin.green() > 250, "{origin:?}");
    let faded = render("<style>body{margin:0;background:white} svg{position:absolute;width:100px;\
        height:100px;left:0;top:0} .f{width:50px;height:50px;backdrop-filter:invert(1);opacity:0.5}\
        </style><svg><foreignObject class=f></foreignObject></svg>", 100, 100);
    let half = faded.pixel(25, 25).unwrap();
    assert!((half.red() as i32 - 128).abs() < 3 && (half.green() as i32 - 128).abs() < 3, "{half:?}");
}

/// css-will-change-1 §will-change: a property whose non-initial value makes a
/// stacking context (css-masking-1 `mask`, `mask-image`) does so when named;
/// the box is then a backdrop root, so a child's backdrop-filter reads only
/// the box's own content (WPT `backdrop-filter-backdrop-root-mask`).
#[test]
fn will_change_mask_makes_a_backdrop_root() {
    for property in ["mask", "mask-image"] {
        let page = render(&format!("<style>body{{margin:0;background:#00ffff}} div{{width:50px;height:50px;\
            position:relative;box-sizing:border-box}} .o{{background:green;will-change:{property}}}\
            .o>div{{left:50px;backdrop-filter:invert(1)}}</style><div class=o><div></div></div>"), 120, 60);
        let p = page.pixel(75, 25).unwrap();
        assert!(p.red() < 10 && p.green() > 245 && p.blue() > 245, "{property}: {p:?}");
    }
}

/// Filter Effects 1 §typedef-filter-url: `filter: url()` may name a
/// `<filter>` in another document, here a `data:` SVG (WPT `blur-text`,
/// `filter-external-002-test`). Percentages in a `userSpaceOnUse` region
/// resolve against the element's own border box (WPT
/// `filter-region-html-content-viewport.tentative`, Chrome), not its
/// descendants' union.
#[test]
fn css_filter_url_reads_external_documents_and_box_relative_percentages() {
    // Paint reads the external document from the decoded-image cache only
    // (`external_filter_document`), so wait for the paint input to arrive.
    let external = render_loaded("<style>body{margin:0}</style><div style=\"width:50px;height:50px;background:red;\
        filter:url(&quot;data:image/svg+xml;utf8,<svg xmlns='http://www.w3.org/2000/svg'><filter id='f' x='0' y='0' width='1' height='1'>\
        <feFlood flood-color='green'/></filter></svg>#f&quot;)\"></div>", 60, 60);
    let p = external.pixel(25, 25).unwrap();
    assert!(p.red() < 10 && (p.green() as i32 - 128).abs() < 5, "{p:?}");
    let region = render("<style>body{margin:0} #t{width:105px;height:105px;background:red;position:relative;\
        border:10px solid orange;filter:url(#f)} #t>div{width:100px;height:100px;background:yellow;\
        position:absolute;top:50px;left:50px}</style><div id=t><div></div></div><svg height=0>\
        <filter id=f filterUnits=userSpaceOnUse x=0% y=0% width=80% height=80%><feFlood flood-color=green/>\
        </filter></svg>", 200, 200);
    let inside = region.pixel(90, 90).unwrap();
    let outside = region.pixel(110, 110).unwrap();
    assert!(inside.red() < 10 && (inside.green() as i32 - 128).abs() < 5, "{inside:?}");
    assert!(outside.alpha() == 0 || (outside.red() > 250 && outside.green() > 250), "{outside:?}");
}

fn rgba(pixmap: &Pixmap, x: u32, y: u32) -> (u8, u8, u8, u8) {
    let p = pixmap.pixel(x, y).unwrap();
    (p.red(), p.green(), p.blue(), p.alpha())
}

/// WPT css-masking `clip-path-inset-round-percent`: `round` percentages in
/// `inset()` resolve against the reference box, not the inset rectangle.
#[test]
fn clip_path_inset_round_percentages_resolve_against_the_reference_box() {
    let page = |clip: &str| render(&format!(
        "<style>body{{margin:0;background:white}} div{{width:100px;height:100px;background:rgb(0,128,0);\
         clip-path:{clip}}}</style><div></div>"), 120, 120);
    assert_eq!(differing(&page("inset(80% 0 0 round 8%)"), &page("inset(80px 0 0 round 8px)")), 0);
}

/// SVG 2 presentation attributes take unitless lengths
/// (`clip-path-viewBox-1d`, `clip-path-shape-foreignobject-non-zero-xy`), and
/// an HTML sheet's `clip-path` reaches SVG shapes (`svg-clip-path-fixed-values`).
#[test]
fn svg_clip_path_attribute_lengths_and_document_rules_clip_shapes() {
    let page = |style: &str, rect: &str| render(&format!(
        "<style>body{{margin:0;background:white}} svg{{display:block}} {style}</style>\
         <svg width=200 height=100><rect width=100 height=100 fill='rgb(0,128,0)' {rect}/></svg>"), 200, 100);
    let reference = page("", "style='clip-path:inset(0 50px 0 0)'");
    assert_eq!(rgba(&reference, 75, 50), (255, 255, 255, 255));
    assert_eq!(differing(&page("", "clip-path='inset(0 50 0 0)'"), &reference), 0);
    assert_eq!(differing(&page(".c{clip-path:inset(0 50px 0 0)}", "class=c"), &reference), 0);
}

/// css-masking-1 §mask-image on SVG content: `url(#id)` naming a `<mask>`
/// masks with that definition (`mask-mode` overrides `mask-type`); a lone
/// failed image layer or a missing `mask` reference is ignored
/// (`mask-mode-to-mask-type-svg`, `bad-mask-image-svg-2`, `mask-image-1d`).
#[test]
fn svg_mask_image_references_and_failed_layers_on_svg_shapes() {
    let page = |rect: &str| render(&format!(
        "<style>body{{margin:0;background:white}} svg{{display:block}}</style>\
         <svg width=200 height=100><mask id=m maskUnits=userSpaceOnUse x=0 y=0 width=200 height=100>\
         <rect width=50 height=100 fill=white /></mask>\
         <rect width=100 height=100 fill='rgb(0,128,0)' {rect}/></svg>"), 200, 100);
    let masked = page("style='mask-image:url(#m)'");
    assert_eq!(rgba(&masked, 25, 50), (0, 128, 0, 255));
    assert_eq!(rgba(&masked, 75, 50), (255, 255, 255, 255));
    // White is opaque in alpha mode too, so it still shows the left half.
    let alpha = page("style='mask-image:url(#m);mask-mode:alpha'");
    assert_eq!(rgba(&alpha, 25, 50), (0, 128, 0, 255));
    assert_eq!(rgba(&alpha, 75, 50), (255, 255, 255, 255));
    for ignored in ["mask='url(#missing)'", "style='mask-image:url(invalid://nonexistent)'"] {
        assert_eq!(rgba(&page(ignored), 75, 50), (0, 128, 0, 255), "{ignored}");
    }
    let both = page("style='mask-image:url(invalid://nonexistent), url(invalid://nonexistent)'");
    assert_eq!(rgba(&both, 25, 50), (255, 255, 255, 255));
}

/// A container's mask/clip reference boxes are the union of its children
/// (`mask-position-8`, `clip-path-strokeBox-1c`): the stroke box of a `<g>`
/// grows by its children's strokes.
#[test]
fn svg_container_reference_boxes_union_their_children() {
    let page = |g: &str| render(&format!(
        "<style>body{{margin:0;background:white}} svg{{display:block}}</style>\
         <svg width=200 height=100><g {g}><rect width=100 height=100 fill='rgb(0,128,0)'/>\
         <rect x=100 width=100 height=100 fill='rgb(0,0,255)'/></g></svg>"), 200, 100);
    let masked = page("style='mask-image:linear-gradient(90deg, black 50%, transparent 50%)'");
    assert_eq!(rgba(&masked, 50, 50), (0, 128, 0, 255));
    assert_eq!(rgba(&masked, 150, 50), (255, 255, 255, 255));
    let stroked = render("<style>body{margin:0;background:white} svg{display:block}</style>\
        <svg width=200 height=200><g clip-path='inset(0) stroke-box'><rect x=50 y=50 width=100 height=100 \
        fill='rgb(0,128,0)' stroke='rgb(0,128,0)' stroke-width=20 /></g></svg>", 200, 200);
    assert_eq!(rgba(&stroked, 45, 100), (0, 128, 0, 255), "the stroke lies inside the stroke box");
}

/// SVG 2 geometry properties (`x`, `y`, `cx`, `cy`, `r`, `rx`, `ry`) cascade
/// from document sheets onto inline SVG shapes (WPT `mask-composite-2d`,
/// `mask-mode-e`, `mask-repeat-*-svg` style their rects from HTML `<style>`).
#[test]
fn svg_geometry_properties_cascade_from_document_rules() {
    let page = |rule: &str, shapes: &str| render(&format!(
        "<style>body{{margin:0;background:white}} svg{{display:block}} {rule}</style>\
         <svg width=200 height=100>{shapes}</svg>"), 200, 100);
    let styled = page("rect{x:100px;y:10px;width:50px;height:50px} circle{cx:30px;cy:30%;r:10px}",
        "<rect fill='rgb(0,128,0)'/><circle cx=150 cy=80 r=5 fill='rgb(0,0,255)'/>");
    let reference = page("", "<rect x=100 y=10 width=50 height=50 fill='rgb(0,128,0)'/>\
        <circle cx=30 cy=30 r=10 fill='rgb(0,0,255)'/>");
    assert_eq!(rgba(&styled, 120, 30), (0, 128, 0, 255));
    assert_eq!(differing(&styled, &reference), 0);
    let invalid = page("rect{x:10;r:-5px} rect{rx:-1px}", "<rect x=100 width=50 height=50 fill='rgb(0,128,0)'/>");
    assert_eq!(rgba(&invalid, 120, 30), (0, 128, 0, 255), "unitless or negative values are invalid in CSS");
}

/// css-masking-1 §6: the mask covers the element's outer box-shadow too, so
/// the initial `mask-clip: border-box` hides it (Chrome 155), while an SVG
/// `<mask>` region reaching over the shadow reveals it (WPT `mask-image-3f`).
#[test]
fn masks_apply_to_the_outer_box_shadow() {
    let page = |mask: &str| render(&format!(
        "<style>body{{margin:0;background:white}} div{{position:absolute;left:50px;top:50px;width:50px;height:50px;\
         background:rgb(0,128,0);box-shadow:0 0 0 20px rgb(255,0,0);mask-image:{mask}}}</style>\
         <svg width=0 height=0><mask id=m maskUnits=userSpaceOnUse x=-20 y=-20 width=90 height=90>\
         <rect x=-20 y=-20 width=10 height=10 fill=white /></mask></svg><div></div>"), 200, 200);
    let gradient = page("linear-gradient(black,black)");
    assert_eq!(rgba(&gradient, 40, 40), (255, 255, 255, 255), "shadow outside the border box is masked");
    assert_eq!(rgba(&gradient, 75, 75), (0, 128, 0, 255));
    let svg = page("url(#m)");
    assert_eq!(rgba(&svg, 35, 35), (255, 0, 0, 255), "the <mask> region covers the shadow");
    assert_eq!(rgba(&svg, 75, 75), (255, 255, 255, 255));
}

/// css-masking-1 §mask-image: `url(image.svg#id)` where `#id` is not a
/// `<mask>` is an image, and the fragment selects `:target` inside it (WPT
/// `mask-image-url-image-hash`).
#[test]
fn mask_image_fragment_naming_a_non_mask_element_is_an_image_target() {
    let svg = "data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='100' height='100'>\
        <style>g{display:none} g:target{display:inline}</style><g id='ref'>\
        <rect width='50' height='100' fill='black'/></g></svg>"
        .replace('\'', "%27").replace('<', "%3C").replace('>', "%3E").replace('{', "%7B").replace('}', "%7D");
    let page = render_loaded(&format!("<style>body{{margin:0;background:white}} div{{width:100px;height:100px;\
        background:rgb(0,128,0);mask-image:url(\"{svg}#ref\")}}</style><div></div>"), 120, 120);
    assert_eq!(rgba(&page, 25, 50), (0, 128, 0, 255), "the targeted group masks the left half in");
    assert_eq!(rgba(&page, 75, 50), (255, 255, 255, 255));
}

/// Viewport units in basic shapes resolve against the viewport (WPT
/// `clip-path-polygon-013`); they used to resolve to zero.
#[test]
fn clip_path_shapes_resolve_viewport_units() {
    let page = |clip: &str| render(&format!(
        "<style>body{{margin:0;background:white}} div{{height:20px;background:rgb(0,128,0);{clip}}}</style><div></div>"),
        200, 40);
    let reference = page("width:50vw");
    assert_eq!(rgba(&reference, 50, 10), (0, 128, 0, 255));
    assert_eq!(differing(&page("clip-path:polygon(0 0, 50vw 0, 50vw 20px, 0 20px)"), &reference), 0);
    assert_eq!(differing(&page("clip-path:inset(0 50vw 0 0)"), &reference), 0);
}

/// A `<foreignObject>` is its content's containing block: `height: 100%`
/// fills it (WPT `mask-clip-5`).
#[test]
fn foreign_object_content_percentage_heights_fill_the_object() {
    let page = render("<style>body{margin:0;background:white} svg{display:block}</style><svg width=100 height=100>\
        <foreignObject x=0 y=0 width=50 height=50><div style='width:100%;height:100%;background:rgb(0,0,255)'></div>\
        </foreignObject></svg>", 100, 100);
    assert_eq!(rgba(&page, 25, 40), (0, 0, 255, 255));
    assert_eq!(rgba(&page, 75, 75), (255, 255, 255, 255));
}

/// Dashed collapsed edges lay their dashes over Chrome's span: an edge
/// reaches into a junction it wins against its collinear neighbor (or at the
/// table's edge), whatever the crossing edges, and the next edge starts after
/// it. Runs down x = 65 / x = 66 of Chrome 155 (`tables2/d/d2.html`).
#[test]
fn dashed_collapsed_edges_lay_dashes_like_chrome() {
    let page = render("<style>body{margin:0;background:white} table{border-collapse:collapse;margin:10px}\
        td{padding:0;width:50px;height:30px;border:4px dashed red}</style>\
        <table><tr><td></td><td></td><td></td></tr><tr><td></td><td></td><td></td></tr></table>\
        <table><col style='border-left:6px solid #888'><col style='border-left:3px solid #888'><col>\
        <tr><td style='border:5px dashed blue'></td><td style='border:5px dashed blue'></td><td style='border:none'></td></tr>\
        <tr><td style='border:none'></td><td style='border:none'></td><td style='border:none'></td></tr></table>", 300, 200);
    let runs = |x: u32, y0: u32, y1: u32| -> String {
        let mut out: Vec<(char, u32)> = Vec::new();
        for y in y0..y1 {
            let p = page.pixel(x, y).unwrap();
            let c = if p.red() > 200 && p.green() > 200 && p.blue() > 200 { 'w' }
                else if p.red() > 150 && p.green() < 100 { 'r' }
                else if p.blue() > 150 && p.red() < 100 { 'b' } else { 'k' };
            match out.last_mut() { Some((last, n)) if *last == c => *n += 1, _ => out.push((c, 1)) }
        }
        out.iter().map(|(c, n)| format!("{c}{n}")).collect::<Vec<_>>().join(" ")
    };
    for x in [12, 65, 120] {
        assert_eq!(runs(x, 0, 90), "w10 r8 w2 r8 w2 r8 w2 r16 w5 r8 w5 r8 w8", "x = {x}");
    }
    assert_eq!(runs(66, 90, 160), "w2 b10 w5 b10 w5 b10 w28");
}

/// css-transforms-1 §transform-box: a group's stroke box is the union of its
/// children's stroke boxes (WPT `stroke-box-mutation-003`/`-004`), and a
/// non-scaling stroke has no stroke box of its own, so `stroke-box` and
/// `border-box` fall back to the fill box, also inside a group
/// (csswg-drafts#9640, WPT `svgbox-stroke-box-003..005`).
#[test]
fn svg_stroke_box_unions_children_and_ignores_non_scaling_strokes() {
    let page = |style: &str, body: &str| render(&format!(
        "<style>body{{margin:0;background:white}} svg{{display:block}} {style}</style>\
         <svg width=400 height=300>{body}</svg>"), 400, 300);
    let reference = page("#t{fill:green;stroke:black;stroke-width:20}",
        "<rect id=t width=50 height=100 x=50 y=80 />");
    for (style, body) in [
        ("#t{fill:green;stroke:black;stroke-width:20;vector-effect:non-scaling-stroke;\
          transform-box:stroke-box;transform:scale(0.5) translateY(-100%)}",
         "<rect id=t width=100 height=200 x=50 y=180 />"),
        ("#t{fill:green;stroke:black;stroke-width:20;vector-effect:non-scaling-stroke;\
          transform-box:border-box;transform:scale(0.5) translateY(-100%)}",
         "<rect id=t width=100 height=200 x=50 y=180 />"),
        ("#c{fill:green;stroke:black;stroke-width:20;transform-box:border-box;\
          transform:scale(0.5) translateY(-100%)} #i{vector-effect:non-scaling-stroke}",
         "<a id=c><rect id=i width=100 height=200 x=50 y=180 /></a>"),
    ] {
        assert_eq!(differing(&page(style, body), &reference), 0, "{style}");
    }
    // The rotation centre (20, 0) of the group's stroke box comes from the
    // child's stroke, not the group's (it has none).
    let group = page("#g{transform-box:stroke-box;transform-origin:20px 0;transform:rotate(90deg)}\
        #g>rect{fill:green;stroke:black;stroke-width:20}",
        "<g id=g><rect width=100 height=50 x=100 y=100 /></g>");
    assert_eq!(differing(&group, &reference), 0);
}

/// SVG 2 §8.10: the stroke bounding box is the stroke shape's bounds, so a
/// butt-capped line's box ends at its end points (100 wide, not 120) and a
/// square cap reaches half the width past them (Chrome 158 agrees,
/// `agent-tools/svgr11/chrome/sb2.html`).
#[test]
fn svg_stroke_box_follows_caps_and_joins() {
    let page = |body: &str| render(&format!(
        "<style>body{{margin:0;background:white}} svg{{display:block}}</style>\
         <svg width=400 height=100>{body}</svg>"), 400, 100);
    for (cap, width) in [("butt", 100), ("square", 120)] {
        let test = page(&format!("<line x1=200 y1=50 x2=300 y2=50 stroke=green stroke-width=20 stroke-linecap={cap} \
            style='transform-box:stroke-box;transform:translateX(-100%)'/>"));
        let reference = page(&format!("<line x1={} y1=50 x2={} y2=50 stroke=green stroke-width=20 stroke-linecap={cap}/>",
            200 - width, 300 - width));
        assert_eq!(differing(&test, &reference), 0, "{cap}");
    }
}

/// css-transforms-1 §transform-box: `view-box` inside a nested `<svg>` with
/// a `viewBox` is that viewBox's size, so `translate(-50%, -50%)` moves by
/// half of 200 user units (WPT `view-box-viewbox-nested`).
#[test]
fn svg_view_box_uses_the_nested_viewbox_size() {
    let page = |body: &str| render(&format!(
        "<style>body{{margin:0;background:white}} svg{{display:block}}</style>{body}"), 400, 200);
    let test = page("<svg width=400 height=200><rect width=200 height=200 fill=red />\
        <svg viewBox='0 0 200 200' preserveAspectRatio=xMinYMin>\
        <rect style='transform-box:view-box;transform:translate(-50%,-50%)' x=100 y=100 width=200 height=200 fill=green />\
        </svg></svg>");
    let reference = page("<div style='width:200px;height:200px;background:green'></div>");
    assert_eq!(differing(&test, &reference), 0);
}

/// A clipPath child's CSS `transform` applies to the clip, and a group's
/// object bounding box unions its children after their CSS transforms, as
/// painting does (css-transforms-1 §transform-rendering).
#[test]
fn svg_clip_children_and_group_bboxes_use_css_transforms() {
    let page = |body: &str| render(&format!(
        "<style>body{{margin:0;background:white}} svg{{display:block}}</style>\
         <svg width=200 height=100>{body}</svg>"), 200, 100);
    let clipped = page("<clipPath id=c><rect style='transform:translate(50px,0)' width=50 height=50 /></clipPath>\
        <rect width=200 height=100 fill=green clip-path='url(#c)' />");
    let reference = page("<rect x=50 width=50 height=50 fill=green />");
    assert_eq!(differing(&clipped, &reference), 0);
    // The group's fill box is x 50..100 once the child moves, so scaling
    // about its centre (75, 25) doubles the square in place.
    let group = page("<g style='transform-box:fill-box;transform-origin:center;transform:scale(2)'>\
        <rect style='transform:translate(50px,0)' width=50 height=50 fill=green /></g>");
    let reference = page("<rect x=25 y=-25 width=100 height=100 fill=green />");
    assert_eq!(differing(&group, &reference), 0);
    // The same through the page's stylesheet, which reaches inline SVG only
    // through the shared cascade of the projected DOM elements.
    let sheet = |body: &str| render(&format!(
        "<style>body{{margin:0;background:white}} svg{{display:block}} .m{{transform:translate(50px,0)}}\
         .g{{transform-box:fill-box;transform-origin:center;transform:scale(2)}}</style>\
         <svg width=200 height=100>{body}</svg>"), 200, 100);
    let clipped = sheet("<clipPath id=c><rect class=m width=50 height=50 /></clipPath>\
        <rect width=200 height=100 fill=green clip-path='url(#c)' />");
    assert_eq!(differing(&clipped, &page("<rect x=50 width=50 height=50 fill=green />")), 0);
    let group = sheet("<g class=g><rect class=m width=50 height=50 fill=green /></g>");
    assert_eq!(differing(&group, &reference), 0);
}

/// SVG 2 §VectorEffects: `vector-effect` is a CSS property (presentation
/// attribute), not inherited, with Chrome 155's `none | non-scaling-stroke`.
#[test]
fn vector_effect_is_a_non_inherited_css_property() {
    let mut doc = crate::parse_html("<style>#a{vector-effect:non-scaling-stroke} #c{vector-effect:non-rotation}</style>\
        <svg><g id=a><rect id=b width=1 height=1 /></g><rect id=c vector-effect=non-scaling-stroke width=1 height=1 />\
        <rect id=d vector-effect=non-scaling-stroke width=1 height=1 /></svg>");
    let mut value = |id: &str| { let id = doc.get_element_by_id(id).unwrap(); doc.computed_style_property(id, "vector-effect") };
    assert_eq!(value("a"), "non-scaling-stroke");
    assert_eq!(value("b"), "none");
    // An unsupported keyword is invalid, so the attribute hint stays.
    assert_eq!(value("c"), "non-scaling-stroke");
    assert_eq!(value("d"), "non-scaling-stroke");
}

/// css-transforms-1 §transform-rendering: the SVG `transform` attribute is a
/// presentation attribute, so any author `transform` declaration, including
/// `none`, overrides it in inline SVG styled by the document cascade.
#[test]
fn css_transform_none_overrides_the_svg_transform_attribute() {
    let page = |rect: &str| render(&format!(
        "<style>body{{margin:0;background:white}} svg{{display:block}} .n{{transform:none}}</style>\
         <svg width=200 height=100>{rect}</svg>"), 200, 100);
    let reference = page("<rect width=50 height=50 fill=green />");
    for rect in ["<rect class=n transform='translate(100 0)' width=50 height=50 fill=green />",
        "<rect style='transform:none' transform='translate(100 0)' width=50 height=50 fill=green />",
        "<rect style='transform:initial' transform='translate(100 0)' width=50 height=50 fill=green />",
        "<rect style='transform:unset' transform='translate(100 0)' width=50 height=50 fill=green />"] {
        assert_eq!(differing(&page(rect), &reference), 0, "{rect}");
    }
    // Without a declaration the attribute still applies.
    let moved = page("<rect transform='translate(100 0)' width=50 height=50 fill=green />");
    assert_ne!(differing(&moved, &reference), 0);
}

/// css-values-4 §6.1.2: viewport units in an inline SVG child's CSS
/// `transform` are the page's initial containing block, not the SVG
/// viewport (Chrome 155: `translate(10vw)` in a 200-unit viewBox shown at
/// 400px moves by 10% of the window in user units).
#[test]
fn inline_svg_transform_viewport_units_use_the_page_viewport() {
    let page = |rect: &str| render(&format!(
        "<style>body{{margin:0;background:white}} svg{{display:block}} .v{{transform:translate(10vw,0)}}</style>\
         <svg width=400 height=100 viewBox='0 0 200 50'>{rect}</svg>"), 400, 100);
    // 10vw of the 400px page is 40 user units (80px), not 20 (10% of the viewBox).
    let test = page("<rect class=v width=10 height=10 fill=green />");
    let reference = page("<rect x=40 width=10 height=10 fill=green />");
    assert_eq!(differing(&test, &reference), 0);
}

/// css-transforms-1 §transform-box: a `<text>`'s `fill-box` is its glyph
/// cells, so mirroring it about its box centre keeps it in place. With a
/// collapsed box the mirror axis was x = 0 and the text left the canvas.
#[test]
fn svg_text_fill_box_is_its_glyph_cells() {
    let pixmap = render("<style>body{margin:0;background:white} svg{display:block}\
        text{transform-box:fill-box;transform-origin:center;transform:scale(-1,1);font:20px sans-serif}</style>\
        <svg width=300 height=60><text x=100 y=40 fill=black>Mirror</text></svg>", 300, 60);
    let dark: Vec<usize> = pixmap.data().chunks_exact(4).enumerate()
        .filter(|(_, p)| p[0] < 128).map(|(i, _)| i % 300).collect();
    assert!(!dark.is_empty(), "the mirrored text paints");
    let (min, max) = (*dark.iter().min().unwrap(), *dark.iter().max().unwrap());
    assert!(min >= 95 && max <= 200, "ink {min}..{max} stays over the text's own box");
}

/// The same glyph-cell `fill-box` for text in a standalone SVG document
/// (an SVG image: no projected DOM elements), from the text's own shaping.
#[test]
fn standalone_svg_text_fill_box_is_its_glyph_cells() {
    let doc = crate::svg::parse_svg_document("<svg xmlns='http://www.w3.org/2000/svg' width='300' height='60'>\
        <style>text{transform-box:fill-box;transform-origin:center;transform:scale(-1,1);font:20px sans-serif}</style>\
        <text x='100' y='40'>Mirror</text></svg>").unwrap();
    let pixels = crate::svg::rasterize_svg_document_to_rgba_with_fonts(&doc, 300, 60, (300.0, 60.0),
        crate::types::Color::BLACK, Some(crate::types::Color::BLACK), None,
        &crate::types::var_map::VarMap::new(), None, None, None, None).unwrap();
    let ink: Vec<usize> = pixels.chunks_exact(4).enumerate().filter(|(_, p)| p[3] > 128).map(|(i, _)| i % 300).collect();
    assert!(!ink.is_empty(), "the mirrored text paints");
    let (min, max) = (*ink.iter().min().unwrap(), *ink.iter().max().unwrap());
    assert!(min >= 95 && max <= 200, "ink {min}..{max} stays over the text's own box");
}

/// Filter Effects 1 §FilterCSSImageValue over gradients: a list with
/// `blur()`, `drop-shadow()` or `url()` runs over the gradient rasterized at
/// its concrete size, clipped to it, in backgrounds, `content`, masks and
/// border images. A 50px green `drop-shadow()` of a half-transparent 100px
/// gradient fills its other half; a `url()` flood fills the whole image; a
/// missing reference leaves the gradient unfiltered.
#[test]
fn filter_function_runs_spatial_and_url_filters_over_gradients() {
    const HALF: &str = "linear-gradient(to right, green 50%, transparent 50%)";
    const SVG: &str = "<svg height=0><filter id=f x=0 y=0 width=1 height=1>\
        <feFlood flood-color=green/></filter></svg>";
    let green = |pixmap: &Pixmap, label: &str, points: &[(u32, u32)]| {
        for &(x, y) in points {
            let (r, g, b, a) = rgba(pixmap, x, y);
            assert!(r < 10 && (g as i32 - 128).abs() < 10 && b < 10 && a == 255, "{label} at ({x},{y}): {:?}",
                (r, g, b, a));
        }
    };
    let page = |style: &str| render(&format!("<style>body{{margin:0;background:white}} \
        .t{{width:100px;height:100px;{style}}}</style><div class=t></div>{SVG}"), 120, 120);
    let shadow = format!("filter({HALF}, drop-shadow(50px 0 0 green))");
    green(&page(&format!("background:{shadow} 0 0 / 100px 100px no-repeat")), "background", &[(25, 50), (75, 50)]);
    // The shadow is clipped to the image: past a 50px tile it is gone.
    let clipped = page(&format!("background:{shadow} 0 0 / 50px 50px no-repeat"));
    green(&clipped, "clipped", &[(10, 10)]);
    assert_eq!(rgba(&clipped, 60, 10), (255, 255, 255, 255), "the shadow stays inside the image");
    // Tiles repeat the filtered image.
    let tiled = page(&format!("background:filter({HALF}, drop-shadow(25px 0 0 green)) 0 0 / 50px 50px"));
    green(&tiled, "tiled", &[(40, 10), (60, 60), (90, 90)]);
    green(&page(&format!("background-image:{shadow}")), "background-image", &[(75, 50)]);
    green(&page(&format!("background:linear-gradient(red, red) 0 0 / 1px 1px no-repeat, {shadow}")),
        "second layer", &[(75, 50)]);
    green(&page(&format!("content:{shadow}")), "content", &[(25, 50), (75, 50)]);
    green(&page(&format!("background:green;mask-image:filter(linear-gradient(to right, black 50%, \
        transparent 50%), drop-shadow(50px 0 0 black))")), "mask", &[(25, 50), (75, 50)]);
    green(&page(&format!("box-sizing:border-box;border:50px solid red;border-image:{shadow} 50 / 50px")),
        "border-image", &[(25, 25), (75, 75)]);
    green(&page("background:filter(linear-gradient(red, red), url(#f))"), "url()", &[(5, 5), (95, 95)]);
    green(&page("background:filter(linear-gradient(green, green), url(#missing))"), "missing url()",
        &[(50, 50)]);
    let blurred = page("background:filter(linear-gradient(to right, black 50%, white 50%), blur(10px))");
    let (edge, ..) = rgba(&blurred, 50, 50);
    let (dark, ..) = rgba(&blurred, 10, 50);
    assert!(edge > 60 && edge < 200 && dark < 20, "blur crosses the stop: {edge} at 50, {dark} at 10");
    // A per-pixel list is still folded into the stops; a spatial one keeps
    // its source, which computed values serialize.
    let parsed = |value: &str| {
        let mut style = crate::types::ComputedStyle::default();
        crate::css::apply_property(&mut style, "background-image", value);
        (style.background.gradient_type, style.rare().gradient_filter.clone())
    };
    assert_eq!(parsed("filter(linear-gradient(red, blue), invert(1))").1, None);
    let blur = "filter(linear-gradient(red, blue), blur(2px))";
    assert_eq!(parsed(blur), (crate::types::GradientType::Linear, Some(blur.to_string())));
    assert_eq!(parsed("filter(linear-gradient(red, blue), url(#f))").1.as_deref(),
        Some("filter(linear-gradient(red, blue), url(#f))"));
}

/// Filter Effects 1 §FilterCSSImageValue: `filter(url(…), url(#f))` runs an
/// SVG filter over a URL image with the image's concrete box as user space
/// and `objectBoundingBox` (background, `content`); `::before`, `::after`
/// and `::marker` images run their `filter()` list too. The WPT support PNG
/// (20×10, left half green) gets a 10px green drop-shadow, so its green
/// spans 20 columns instead of 10. Skipped without the WPT checkout.
#[test]
fn filter_function_runs_url_filters_and_filters_generated_images() {
    use base64::Engine;
    let path = concat!(env!("CARGO_MANIFEST_DIR"),
        "/data/wpt/wpt/css/filter-effects/filter-function/resources/green-transparent-20x10.png");
    let Ok(bytes) = std::fs::read(path) else { return };
    let small = format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(&bytes));
    const SVG: &str = "<svg height=0><filter id=f x=0 y=0 width=1 height=1>\
        <feFlood flood-color=green/></filter></svg>";
    for (label, style) in [("background", format!("background:filter(url({small}), url(#f)) 0 0 / 100px 100px")),
        ("content", format!("content:filter(url({small}), url(#f))"))]
    {
        let page = render_loaded(&format!("<style>body{{margin:0;background:white}} div{{width:100px;\
            height:100px;{style}}}</style><div></div>{SVG}"), 120, 120);
        for (x, y) in [(5, 5), (95, 95), (75, 20)] {
            let (r, g, b, a) = rgba(&page, x, y);
            assert!(r < 10 && (g as i32 - 128).abs() < 10 && b < 10 && a == 255, "{label} at ({x},{y})");
        }
    }
    let green_columns = |pixmap: &Pixmap| (0..pixmap.width()).filter(|&x| (0..pixmap.height()).any(|y| {
        let (r, g, b, _) = rgba(pixmap, x, y);
        r < 60 && g > 90 && b < 60
    })).count();
    let filter = format!("filter(url({small}), drop-shadow(10px 0 0 green))");
    for (label, markup) in [
        ("::before", format!("<style>body{{margin:0;background:white;image-rendering:crisp-edges}} \
            div::before{{content:{filter}}}</style><div></div>")),
        ("::after", format!("<style>body{{margin:0;background:white;image-rendering:crisp-edges}} \
            div::after{{content:'' {filter}}}</style><div></div>")),
        ("::marker", format!("<style>body{{margin:0;background:white;image-rendering:crisp-edges}} \
            li{{list-style-position:inside;margin-left:20px}} li::marker{{content:{filter}}}</style>\
            <ul style='margin:0;padding:0'><li></li></ul>")),
    ] {
        let filtered = render_loaded(&markup, 80, 40);
        let plain = render_loaded(&markup.replace(&filter, &format!("url({small})")), 80, 40);
        assert_eq!((green_columns(&plain), green_columns(&filtered)), (10, 20), "{label}");
    }
}

/// Filter Effects 1 §tainted-filter-primitives / WPT
/// `tainting-css-dropshadow-001`: a `drop-shadow()` colour naming
/// `currentcolor` inside `color-mix()` parses (with the element's colour)
/// and taints what a following `url()` filter gets as `SourceGraphic`, so a
/// displacement map reading it passes its input through unchanged.
#[test]
fn color_mix_currentcolor_drop_shadow_parses_and_taints() {
    let filters = crate::css::parse_css_filter_with_current_color(
        "drop-shadow(0px 0px 0px color-mix(in srgb, currentcolor 50%, black)) url(#f)",
        crate::types::Color::rgb(0, 200, 0));
    assert_eq!(filters.ops.len(), 2, "{filters:?}");
    assert_eq!(filters.current_color_shadows, 1);
    let page = render("<style>body{margin:0}</style><svg width=100 height=100>\
        <filter id=t color-interpolation-filters=sRGB><feFlood flood-color=green result=g/>\
        <feDisplacementMap in=g in2=SourceGraphic xChannelSelector=G yChannelSelector=B scale=100/></filter>\
        <rect width=100 height=100 fill=red/><rect width=100 height=100 fill='rgb(0%, 100%, 50%)' \
        style='color: rgb(0%, 100%, 50%); filter: drop-shadow(0px 0px 0px color-mix(in srgb, currentcolor 99.9%, \
        black)) url(#t)'/></svg>", 100, 100);
    let (r, g, b, a) = rgba(&page, 50, 50);
    assert!(r < 10 && (g as i32 - 128).abs() < 5 && b < 10 && a == 255, "{:?}", (r, g, b, a));
}
