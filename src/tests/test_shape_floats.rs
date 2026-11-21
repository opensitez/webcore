//! css-shapes-1 §3 float areas: lines fitted in their own height beside a
//! shaped float, the pixel-step retry of a too-wide line down a shape, block
//! boxes avoiding the margin box, and SVG shape images. Expected positions
//! are the WPT `css-shapes/shape-outside` references.

use super::harness::*;
use crate::layout::LayoutEngine;
use crate::types::*;

fn find_by_id<'a>(node: &'a WebCore, id: &str) -> Option<&'a WebCore> {
    if node.attributes.get("id").is_some_and(|value| value == id) { return Some(node); }
    node.children.iter().find_map(|child| find_by_id(child, id))
}

fn find_by_id_mut<'a>(node: &'a mut WebCore, id: &str) -> Option<&'a mut WebCore> {
    if node.attributes.get("id").is_some_and(|value| value == id) { return Some(node); }
    node.children.iter_mut().find_map(|child| find_by_id_mut(child, id))
}

fn atomic_rects(doc: &Document, class: &str) -> Vec<(f32, f32)> {
    let mut out = Vec::new();
    fn walk(node: &WebCore, class: &str, out: &mut Vec<(f32, f32)>) {
        if node.attributes.get("class").is_some_and(|value| value == class) {
            out.push((node.layout.border_rect.x.round(), node.layout.border_rect.y.round()));
        }
        for child in &node.children { walk(child, class, out); }
    }
    walk(&doc.root, class, &mut out);
    out
}

/// WPT `shape-outside-border-box-border-radius-001`: with `line-height:0`
/// each line is as tall as its inline-block, and the rounded corner is
/// sampled over that whole height, not at the line's top edge.
#[test]
fn shaped_float_lines_fit_in_their_measured_height() {
    let doc = parse_and_layout("<style>body{margin:0}.c{width:200px;line-height:0}\
        .s{float:left;shape-outside:border-box;border-radius:50%;height:40px;width:40px;padding:20px;\
        border:20px solid green;margin:20px}.b{display:inline-block;width:60px}\
        .l{display:inline-block;width:200px;height:20px}</style>\
        <main class=c><div class=s></div><div class=l></div><div class=b style='height:24px'></div>\
        <div class=b style='height:36px'></div><div class=b style='height:36px'></div>\
        <div class=b style='height:24px'></div><div class=l></div></main>", 800.0);
    assert_eq!(atomic_rects(&doc, "b"), [(128.0, 20.0), (140.0, 44.0), (140.0, 80.0), (128.0, 116.0)]);
    assert_eq!(atomic_rects(&doc, "l"), [(0.0, 0.0), (0.0, 140.0)]);
}

/// WPT `shape-outside-margin-box-border-radius-002`: in a thin first band
/// two boxes fit beside the corner; in the taller second line's band only
/// one does, and that one-box line is then fitted in its own 24px.
#[test]
fn shaped_float_lines_refit_until_band_and_height_agree() {
    let doc = parse_and_layout("<style>body{margin:0}.c{width:200px;line-height:0}\
        .s{float:left;shape-outside:margin-box;border-radius:50%;height:20px;width:20px;padding:20px;\
        border:20px solid green;margin:10px}.b{display:inline-block;width:60px}</style>\
        <main class=c><div class=s></div><div class=b style='height:24px'></div>\
        <div class=b style='height:36px'></div><div class=b style='height:36px'></div>\
        <div class=b style='height:24px'></div></main>", 800.0);
    assert_eq!(atomic_rects(&doc, "b"), [(108.0, 0.0), (120.0, 24.0), (120.0, 60.0), (108.0, 96.0)]);
}

/// WPT `float-retry-push-circle`/`-polygon`: a line too wide beside a shaped
/// float moves down only until the shape leaves it room, not below the float.
#[test]
fn too_wide_line_steps_down_a_shaped_float() {
    for shape in ["circle(70.710678px at 0px 0px)", "polygon(0px 0px, 100px 0px, 0px 100px)"] {
        let doc = parse_and_layout(&format!("<style>body{{margin:0;line-height:1}}\
            .w{{display:inline-block;height:20px;width:250px}}\
            #s{{width:100px;height:100px;float:left;shape-outside:{shape}}}</style>\
            <div style='width:300px;height:100px'><div id=s></div><span class=w></span></div>"), 800.0);
        assert_eq!(atomic_rects(&doc, "w"), [(50.0, 50.0)], "{shape}");
    }
}

/// css-shapes-1 §3: the float area shapes line boxes only. A formatting
/// context root beside a shaped float avoids its margin box (WPT
/// `shape-outside-formatting-context.tentative`), and so does a later float.
#[test]
fn block_boxes_and_floats_avoid_the_margin_box_of_a_shaped_float() {
    let doc = parse_and_layout("<style>body{margin:0}.t{width:200px;overflow:hidden}\
        .f{float:left;width:50%;height:100px;shape-outside:polygon(0 0,100% 100%,0 100%)}\
        .x{display:flex;height:50px}.g{float:left;width:60px;height:10px}</style>\
        <div class=t><div class=f></div><div class=x id=x></div></div>\
        <div class=t><div class=f></div><div class=g id=g></div></div>", 800.0);
    let x = find_by_id(&doc.root, "x").unwrap().layout.border_rect;
    assert_eq!((x.x, x.w), (100.0, 100.0));
    let g = find_by_id(&doc.root, "g").unwrap().layout.border_rect;
    assert_eq!(g.x, 100.0);
}

/// css-shapes-1 §6.1: an SVG `<img>` named by its own `shape-outside` is
/// rasterized over the content box, and its alpha shapes the float (WPT
/// `shape-image-002`: the left half of a 100px square).
#[test]
fn svg_image_shapes_its_float() {
    let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='100' height='100'>\
        <rect width='50' height='100' fill='green'/></svg>";
    let mut doc = parse(&format!("<style>body{{margin:0}}#p{{width:300px;font:10px/20px monospace}}\
        #pic{{float:left;width:100px;height:100px;shape-outside:url(s.svg)}}</style>\
        <div id=p><img id=pic src=s.svg>{}</div>", "aaaa bbbb cccc ".repeat(20)));
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 800.0);
    let pic = find_by_id_mut(&mut doc.root, "pic").expect("pic");
    pic.svg_document = Some(Box::new(crate::svg::parse_svg_document(svg).expect("svg")));
    pic.layout.layout_dirty = true;
    find_by_id_mut(&mut doc.root, "p").unwrap().layout.layout_dirty = true;
    engine.layout_no_cascade(&mut doc, 800.0);
    let p = find_by_id(&doc.root, "p").unwrap();
    let starts: Vec<f32> = p.layout.line_cache.iter()
        .map(|line| (line.x - p.layout.content_rect.x).round()).collect();
    assert_eq!(starts[..6], [50.0, 50.0, 50.0, 50.0, 50.0, 0.0], "{starts:?}");
}

fn box_positions(float_css: &str, boxes: &[(u32, u32)]) -> Vec<(f32, f32)> {
    let mut html = format!("<style>body{{margin:0}}.c{{width:200px;line-height:0}}.f{{{float_css}}}\
        .b{{display:inline-block;vertical-align:top}}</style><main class=c><div class=f></div>");
    for (w, h) in boxes { html += &format!("<div class=b style='width:{w}px;height:{h}px'></div>"); }
    let doc = parse_and_layout(&(html + "</main>"), 800.0);
    atomic_rects(&doc, "b")
}

/// Edge cases of float areas against line boxes: a polygon edge that only
/// touches a line leaves it whole and percentage vertices resolve without
/// f32 noise (WPT `shape-outside-polygon-007`/`-008`); `circle(100%)` is
/// clipped to the margin box (`shape-outside-circle-041`); a zero-radius
/// ellipse and a zero-area inset are empty float areas
/// (`shape-outside-ellipse-043`, `spec-examples/shape-outside-004`); each
/// ellipse radius takes its own side keyword (`shape-outside-ellipse-015`);
/// and `shape-margin` rounds an inset's corners (`shape-outside-inset-031`).
#[test]
fn float_area_edge_cases_match_wpt() {
    let polygon = "float:left;width:200px;height:200px;\
        shape-outside:polygon(0% 20%, 60% 20%, 60% 40%, 40% 40%, 40% 60%, 80% 60%, 80% 80%, 0% 80%)";
    assert_eq!(box_positions(polygon, &[(200, 40), (80, 20), (80, 20), (120, 40)]),
        [(0.0, 0.0), (120.0, 40.0), (120.0, 60.0), (80.0, 80.0)]);
    let circle = "float:left;width:120px;height:120px;shape-outside:circle(100%)";
    assert_eq!(box_positions(circle, &[(60, 20)]), [(120.0, 0.0)]);
    let empty_ellipse = "float:right;width:120px;height:120px;\
        shape-outside:ellipse(closest-side closest-side at top right)";
    assert_eq!(box_positions(empty_ellipse, &[(160, 20)]), [(0.0, 0.0)]);
    let empty_inset = "float:left;width:200px;height:200px;shape-outside:inset(50%)";
    assert_eq!(box_positions(empty_inset, &[(200, 30), (200, 30), (200, 30), (200, 30)]),
        [(0.0, 0.0), (0.0, 30.0), (0.0, 60.0), (0.0, 90.0)]);
    // The ellipse spans x 0..150 of the 160px box: 75px from a centre at 75.
    let ellipse = "float:left;width:160px;height:160px;\
        shape-outside:ellipse(closest-side closest-side at 75px 80px)";
    assert_eq!(box_positions(ellipse, &[(40, 20)])[0].0, (75.0f32 + (75.0f32 * 75.0 - 75.0 * 75.0 * (60.0 * 60.0) / (80.0 * 80.0)).sqrt()).round());
    // inset(95px 40px 95px 150px) grown by 70px reaches x=80 at its middle,
    // but at y=25..45 only its rounded corner (radius 70, centre 150,95):
    // x = 150 - sqrt(70² - 50²) = 101, so a 100px box still fits there.
    let inset = "float:right;width:200px;height:200px;shape-margin:70px;\
        shape-outside:inset(95px 40px 95px 150px)";
    assert_eq!(box_positions(inset, &[(200, 25), (100, 20)]), [(0.0, 0.0), (0.0, 25.0)]);
}

/// A quoted `shape-outside` URL ends at its quote, not at a `)` inside a
/// data URL (WPT `shape-image-023`).
#[test]
fn quoted_shape_urls_keep_their_parentheses() {
    let svg = "data:image/svg+xml;utf8,<svg><rect fill='rgba(0,0,255, 0.5)'/></svg>";
    assert_eq!(crate::layout::shape_outside_url(&format!("url(\"{svg}\")")), Some(svg));
    assert_eq!(crate::layout::shape_outside_url("url(a.png) border-box"), Some("a.png"));
    assert_eq!(crate::layout::shape_outside_url("url( 'b.png' )"), Some("b.png"));
}

fn child_positions(doc: &Document) -> Vec<(f32, f32)> {
    fn main(node: &WebCore) -> Option<&WebCore> {
        if node.tag == "main" { return Some(node); }
        node.children.iter().find_map(main)
    }
    main(&doc.root).expect("main").children.iter().filter(|child| !child.is_text_node())
        .map(|child| (child.layout.border_rect.x, child.layout.border_rect.y)).collect()
}

/// css-shapes-1 §3 with css-writing-modes-4 §7: the float area is defined on
/// the physical box but shortens the line boxes of a vertical flow, which
/// are physical columns. Chrome 154 positions for WPT
/// `shape-outside-circle-048`'s content (`circle(50% at left 40px top 40px)
/// border-box`, line-height 0) in each vertical mode and float side.
#[test]
fn shaped_float_wraps_vertical_flow_columns() {
    let cases: [(&str, &str, [(f32, f32); 8]); 6] = [
        ("vertical-rl", "left", [(28.0, 20.0), (128.0, 0.0), (116.0, 96.0), (104.0, 108.0),
            (68.0, 120.0), (32.0, 120.0), (20.0, 108.0), (0.0, 0.0)]),
        ("vertical-rl", "right", [(68.0, 60.0), (168.0, 0.0), (156.0, 0.0), (44.0, 0.0),
            (32.0, 60.0), (32.0, 120.0), (20.0, 0.0), (0.0, 0.0)]),
        ("vertical-lr", "left", [(0.0, 20.0), (100.0, 0.0), (132.0, 0.0), (132.0, 60.0),
            (120.0, 120.0), (156.0, 0.0), (168.0, 60.0), (192.0, 0.0)]),
        ("vertical-lr", "right", [(0.0, 60.0), (100.0, 0.0), (132.0, 0.0), (132.0, 60.0),
            (120.0, 120.0), (156.0, 0.0), (168.0, 60.0), (192.0, 0.0)]),
        ("sideways-lr", "left", [(0.0, 60.0), (100.0, 0.0), (144.0, 140.0), (144.0, 80.0),
            (120.0, 20.0), (156.0, 140.0), (180.0, 80.0), (192.0, 0.0)]),
        ("sideways-rl", "right", [(68.0, 60.0), (168.0, 0.0), (156.0, 0.0), (32.0, 0.0),
            (32.0, 60.0), (32.0, 120.0), (20.0, 0.0), (0.0, 0.0)]),
    ];
    for (mode, side, expected) in cases {
        let doc = parse_and_layout(&format!("<style>body{{margin:0}}\
            .c{{writing-mode:{mode};inline-size:200px;line-height:0;position:absolute;top:0;left:0}}\
            .s{{float:{side};shape-outside:circle(50% at left 40px top 40px) border-box;\
            box-sizing:content-box;block-size:40px;inline-size:40px;padding:20px;border:20px solid green;\
            margin-inline-start:20px;margin-inline-end:20px}}.b{{display:inline-block;inline-size:60px}}\
            .l{{inline-size:200px}}</style><main class=c><div class=s></div>\
            <div class='l b' style='block-size:20px'></div><div class=b style='block-size:12px'></div>\
            <div class=b style='block-size:12px'></div><div class=b style='block-size:36px'></div>\
            <div class=b style='block-size:36px'></div><div class=b style='block-size:12px'></div>\
            <div class='l b' style='block-size:20px'></div></main>"), 800.0);
        let got = child_positions(&doc);
        let near = got.len() == 8 && got.iter().zip(expected).all(|(a, b)|
            (a.0 - b.0).abs() < 0.6 && (a.1 - b.1).abs() < 0.6);
        assert!(near, "{mode} {side}: {got:?} want {expected:?}");
    }
}

/// The vertical block flow places a shaped float by its margin box, and a
/// same-mode block child's lines wrap around its transposed float area
/// (Chrome 154: the `shaped_float_wraps_vertical_flow_columns` boxes inside
/// a `<div>` of a 300px-wide vertical-rl box).
#[test]
fn shaped_float_wraps_lines_of_a_vertical_block_child() {
    let doc = parse_and_layout("<style>body{margin:0}\
        .c{writing-mode:vertical-rl;inline-size:200px;block-size:300px;line-height:0;position:absolute;top:0;left:0}\
        .s{float:left;shape-outside:circle(50% at left 40px top 40px) border-box;box-sizing:content-box;\
        block-size:40px;inline-size:40px;padding:20px;border:20px solid green;margin-inline:20px}\
        .b{display:inline-block;inline-size:60px}.l{inline-size:200px}</style>\
        <main class=c><div class=s></div><div id=d><div class='l b' style='block-size:20px'></div>\
        <div class=b style='block-size:12px'></div><div class=b style='block-size:12px'></div>\
        <div class=b style='block-size:36px'></div><div class=b style='block-size:36px'></div>\
        <div class=b style='block-size:12px'></div><div class='l b' style='block-size:20px'></div></div></main>", 800.0);
    let d = find_by_id(&doc.root, "d").expect("d");
    let got: Vec<(f32, f32)> = d.children.iter().filter(|child| !child.is_text_node())
        .map(|child| (child.layout.border_rect.x, child.layout.border_rect.y)).collect();
    let expected = [(280.0, 0.0), (268.0, 96.0), (256.0, 108.0), (220.0, 120.0), (184.0, 120.0),
        (172.0, 108.0), (152.0, 0.0)];
    let near = got.len() == 7 && got.iter().zip(expected).all(|(a, b): (&(f32, f32), (f32, f32))|
        (a.0 - b.0).abs() < 0.6 && (a.1 - b.1).abs() < 0.6);
    assert!(near, "{got:?} want {expected:?}");
}

/// Layout tree dump for triage: WC_SHAPE_DUMP=<file>[:<file>…].
#[test]
#[ignore]
fn probe_shape_layout_dump() {
    for path in std::env::var("WC_SHAPE_DUMP").unwrap_or_default().split(':').filter(|p| !p.is_empty()) {
        let html = std::fs::read_to_string(path).unwrap();
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html(&html, 800.0);
        fn dump(node: &WebCore, depth: usize) {
            if node.is_text_node() && node.text.trim().is_empty() { return; }
            let class = node.attributes.get("class").map(|c| c.to_string()).unwrap_or_default();
            let r = node.layout.border_rect;
            eprintln!("{}{} .{} {:?} float={:?} wm={:?} b=({:.2},{:.2} {:.2}x{:.2})", "  ".repeat(depth), node.tag,
                class, node.used_display(), node.style.box_.float, node.style.text.writing_mode, r.x, r.y, r.w, r.h);
            for child in &node.children { dump(child, depth + 1); }
        }
        eprintln!("FILE {path}");
        dump(&doc.root, 0);
    }
}
