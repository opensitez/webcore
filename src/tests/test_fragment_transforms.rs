//! Transforms of boxes split between columns (css-break-3 §5: each fragment
//! is transformed on its own, around its own origin;
//! `renderer::fragment_transform`). Geometry follows the spec; Chrome 157
//! paints the same (WPT css-break `transform-006`, `-007`, and a headless
//! screenshot of the scale case below), but its `getClientRects` for such
//! boxes reports other positions (35,87.5 / 95,62.5 for the scale case),
//! which this engine does not copy.

use crate::renderer::display_list::PaintCmd;

const COLUMNS: &str = "columns:2;column-fill:auto;width:220px;column-gap:20px;height:100px";

fn load(html: &str) -> (crate::Renderer, crate::Document) {
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base(&format!("<!doctype html><body style=margin:0>{html}"), "", 800.0, 600.0);
    (r, doc)
}

fn rects(doc: &crate::Document, id: &str) -> Vec<(f32, f32, f32, f32)> {
    let round = |v: f32| (v * 10.0).round() / 10.0;
    let node = doc.get_element_by_id(id).unwrap();
    doc.get_client_rects(node).iter().map(|b| (round(b.x), round(b.y), round(b.w), round(b.h))).collect()
}

/// A scaled box split 50/100: each fragment shrinks around its own centre.
#[test]
fn each_fragment_scales_around_its_own_origin() {
    let (_r, doc) = load(&format!("<div style='{COLUMNS}'><div style='height:50px'></div>\
        <div id=t style='transform:translateX(10px) scale(0.5);height:150px'><div id=c style='height:150px'></div>\
        </div></div>"));
    // Fragments (0,50,100,50) and (120,0,100,100), centres (50,75) and (170,50).
    assert_eq!(rects(&doc, "t"), [(35.0, 62.5, 50.0, 25.0), (155.0, 25.0, 50.0, 50.0)]);
}

/// A quarter turn about each fragment's centre, with fragments of
/// different heights (100 and 50).
#[test]
fn each_fragment_rotates_around_its_own_origin() {
    let (_r, doc) = load(&format!("<div style='{COLUMNS}'>\
        <div id=r style='transform:rotate(90deg);height:150px'></div></div>"));
    assert_eq!(rects(&doc, "r"), [(0.0, 0.0, 100.0, 100.0), (145.0, -25.0, 50.0, 100.0)]);
}

/// Paint records the box once per fragment, each under its own matrix and
/// clipped to its part of the plane.
#[test]
fn paint_records_one_transform_per_fragment() {
    let (_r, doc) = load(&format!("<div style='{COLUMNS}'><div style='height:50px'></div>\
        <div id=t style='transform:scale(0.5);height:150px;background:lime'></div></div>"));
    let id = doc.get_element_by_id("t").unwrap();
    let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 800.0, 600.0);
    let transforms: Vec<[f32; 6]> = list.commands.iter().filter_map(|cmd| match cmd {
        PaintCmd::PushTransform { node_id, transform } if *node_id == id => Some(*transform),
        _ => None,
    }).collect();
    assert_eq!(transforms.len(), 2, "{transforms:?}");
    // scale(0.5) about (50,75), then about (170,50).
    assert_eq!(transforms[0], [0.5, 0.0, 0.0, 0.5, 25.0, 37.5]);
    assert_eq!(transforms[1], [0.5, 0.0, 0.0, 0.5, 85.0, 25.0]);
}

/// Hit testing maps a point through the matrix of the fragment drawn there:
/// inside the second fragment's drawn box it finds the child, beside it
/// (where the untransformed fragment lies) nothing of the box.
#[test]
fn hit_testing_follows_the_fragment_drawn_at_the_point() {
    let (_r, doc) = load(&format!("<div style='{COLUMNS}'><div style='height:50px'></div>\
        <div id=t style='transform:translateX(10px) scale(0.5);height:150px'><div id=c style='height:150px'></div>\
        </div></div>"));
    let child = doc.get_element_by_id("c").unwrap();
    let box_ = doc.get_element_by_id("t").unwrap();
    assert_eq!(crate::layout::hit_test::hit_test_box_at(&doc.root, (180.0, 40.0), 0), child);
    let beside = crate::layout::hit_test::hit_test_box_at(&doc.root, (130.0, 90.0), 0);
    assert!(beside != child && beside != box_, "{beside}");
}

/// A 3D transform keeps the box whole: one fragment, one rect.
#[test]
fn three_d_transform_keeps_the_box_whole() {
    let (_r, doc) = load(&format!("<div style='{COLUMNS}'>\
        <div id=r style='transform:rotateX(10deg);height:150px'></div></div>"));
    let id = doc.get_element_by_id("r").unwrap();
    assert!(doc.get_node(id).unwrap().layout.box_fragments.len() <= 1);
    assert_eq!(rects(&doc, "r").len(), 1);
}

fn render(html: &str, w: u32, h: u32) -> tiny_skia::Pixmap {
    let mut renderer = crate::renderer::Renderer::new();
    let mut doc = renderer.load_html(&format!("<!doctype html><body style=margin:0>{html}"), w as f32);
    let mut pixmap = tiny_skia::Pixmap::new(w, h).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    pixmap
}

fn rgb(pm: &tiny_skia::Pixmap, x: u32, y: u32) -> (u8, u8, u8) {
    let c = pm.pixel(x, y).unwrap();
    (c.red(), c.green(), c.blue())
}

const FOUR: &str = "columns:4;column-fill:auto;width:460px;column-gap:20px;height:100px;margin-top:100px";

/// A box that ends exactly at a column end has an empty last fragment in
/// the next column (Chrome 157 reports it: `getClientRects` gives
/// (360,100,100,0) here). It holds none of the box, so rotated about its own
/// origin it draws nothing: no sliver along its rotated top edge (WPT
/// css-break `transform-006`).
#[test]
fn an_empty_last_fragment_draws_no_sliver() {
    let pm = render(&format!("<div style='{FOUR}'><div style='transform:rotate(25deg);\
        transform-origin:bottom right;margin-top:50px;height:175px;background:#f00'>\
        <div style='height:300px'></div></div></div>"), 480, 260);
    // The empty fragment (360,100,100,0) turned about (460,100).
    let slope = 25f32.to_radians().tan();
    for x in 372..456 {
        let y = (100.0 - (460.0 - x as f32) * slope).round() as u32;
        for y in y - 1..=y + 1 {
            assert_eq!(rgb(&pm, x, y), (255, 255, 255), "({x},{y})");
        }
    }
    let doc_rects = {
        let (_r, doc) = load(&format!("<div style='{FOUR}'><div id=t style='margin-top:50px;height:175px'>\
            <div style='height:300px'></div></div></div>"));
        rects(&doc, "t")
    };
    assert_eq!(doc_rects.last(), Some(&(360.0, 100.0, 100.0, 0.0)));
}

/// Content that overflows a box ending at a column end still paints in
/// the next column, transformed or not: the empty fragment's slice is
/// dropped, not the column its overflow runs into.
#[test]
fn overflow_past_an_empty_last_fragment_paints_in_the_next_column() {
    for transform in ["none", "translateX(0)"] {
        let pm = render(&format!("<div style='{FOUR}'><div style='transform:{transform};margin-top:50px;\
            height:175px'><div style='height:300px;background:#0f0'></div></div></div>"), 480, 260);
        assert_eq!(rgb(&pm, 410, 125), (0, 255, 0), "{transform}");
        assert_eq!(rgb(&pm, 410, 175), (255, 255, 255), "{transform}");
    }
}

const OOF_PAST: &str = "<div style='columns:3;column-fill:auto;gap:0;width:150px;height:100px;margin-top:100px'>\
    <div id=t style='transform:rotate(180deg);transform-origin:bottom center;height:77px'>\
    <div id=a style='position:absolute;top:100px;width:100%;height:200px;background:#0f0'></div></div></div>";

/// An abspos descendant that runs past its transformed containing block's
/// only fragment into two more columns: in each, that part turns around
/// an empty fragment of the block at the part's top (WPT css-break
/// `transform-012`, `-013`). The parts at (50..100, 100..200) and
/// (100..150, 100..200), turned 180 degrees about (75,100) and (125,100),
/// land above the columns.
#[test]
fn abspos_parts_past_the_containing_block_turn_around_their_own_column() {
    let pm = render(OOF_PAST, 200, 300);
    for x in [60, 75, 90, 110, 125, 140] {
        assert_eq!(rgb(&pm, x, 50), (0, 255, 0), "({x},50)");
        assert_eq!(rgb(&pm, x, 150), (255, 255, 255), "({x},150)");
    }
}

/// Those extra fragments are for paint and hit testing only: the block's
/// client rects are its own fragments (Chrome 157 reports one rect here,
/// and two for `transform-009`'s block), while a point on a turned part
/// hits the abspos box.
#[test]
fn extra_transform_fragments_stay_out_of_client_rects_but_hit() {
    let (_r, doc) = load(OOF_PAST);
    // Its one fragment (0,100,50,77), turned about its bottom centre.
    assert_eq!(rects(&doc, "t"), [(0.0, 177.0, 50.0, 77.0)]);
    let abspos = doc.get_element_by_id("a").unwrap();
    assert_eq!(crate::layout::hit_test::hit_test_box_at(&doc.root, (75.0, 50.0), 0), abspos);
    assert_eq!(crate::layout::hit_test::hit_test_box_at(&doc.root, (125.0, 50.0), 0), abspos);
    // transform-009: the block splits over two columns; the abspos reaches
    // four more, two of them before the block.
    let (_r, doc) = load("<div style='columns:5;column-gap:0;column-fill:auto;width:500px;height:100px'>\
        <div style='height:250px'></div><div style='position:relative;width:30px;top:50px;left:50px'>\
        <div id=t style='transform:rotate(45deg);height:150px'>\
        <div style='position:absolute;width:100%;height:500px;top:-200px'></div></div></div></div>");
    assert_eq!(rects(&doc, "t").len(), 2);
    let id = doc.get_element_by_id("t").unwrap();
    let node = doc.get_node(id).unwrap();
    assert_eq!(node.layout.box_fragments.len(), 2);
    assert_eq!(crate::renderer::fragment_transform::fragments(node).len(), 6);
}
