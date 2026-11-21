//! Script changes to an inline `<svg>` subtree (insertions, removals, class
//! changes) must repaint like a fresh load of the resulting markup: the
//! native SVG tree the painter walks is rebuilt from the DOM (WPT
//! filter-effects `svg-sourcegraphic-invalidation-001`,
//! `svg-empty-container-with-filter-content-added`,
//! `filter-effect-remove-unattached`, `drop-shadow-currentcolor-dynamic-002`).

use crate::{Document, Renderer};
use tiny_skia::Pixmap;

const W: u32 = 160;
const H: u32 = 120;

fn paint(renderer: &mut Renderer, doc: &mut Document) -> Pixmap {
    renderer.layout_engine().layout(doc, W as f32);
    let mut pixels = Pixmap::new(W, H).unwrap();
    renderer.render(doc, &mut pixels, 1.0);
    pixels
}

fn load(html: &str) -> (Renderer, Document, Pixmap) {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, W as f32, H as f32);
    let pixels = paint(&mut renderer, &mut doc);
    (renderer, doc, pixels)
}

fn rgb(pixels: &Pixmap, x: u32, y: u32) -> [u8; 3] {
    let p = pixels.pixel(x, y).unwrap();
    [p.red(), p.green(), p.blue()]
}

/// The mutated page, serialized and loaded from scratch, paints the same.
fn assert_matches_fresh(doc: &Document, incremental: &Pixmap, context: &str) {
    let markup = format!("<!doctype html>{}", doc.outer_html(doc.document_element().unwrap()));
    let (_, _, fresh) = load(&markup);
    let differing = incremental.data().chunks_exact(4).zip(fresh.data().chunks_exact(4))
        .filter(|(a, b)| a.iter().zip(b.iter()).any(|(x, y)| x.abs_diff(*y) > 8)).count();
    assert_eq!(differing, 0, "{context}: incremental paint differs from a fresh load of {markup}");
}

const GREEN: [u8; 3] = [0, 128, 0];

#[test]
fn reinserted_filtered_svg_child_repaints_with_its_detached_attribute_change() {
    let (mut renderer, mut doc, before) = load("<!doctype html><style>body{margin:0}</style><svg>\
        <filter id='f'><feMerge><feMergeNode/></feMerge></filter>\
        <rect width='100' height='100' fill='red'/>\
        <rect id='target' width='50' height='100' fill='green' filter='url(#f)'/></svg>");
    assert_eq!(rgb(&before, 75, 50), [255, 0, 0]);
    let target = doc.get_element_by_id("target").unwrap();
    let svg = doc.parent_node(target);
    doc.remove(target);
    doc.set_attribute(target, "width", "100");
    doc.append_child(svg, target);
    let after = paint(&mut renderer, &mut doc);
    assert_eq!(rgb(&after, 25, 50), GREEN);
    assert_eq!(rgb(&after, 75, 50), GREEN);
    assert_matches_fresh(&doc, &after, "reinserted child");
}

#[test]
fn content_added_to_an_empty_filtered_svg_group_paints() {
    let (mut renderer, mut doc, before) = load("<!doctype html><style>body{margin:0}</style><svg>\
        <filter id='f' color-interpolation-filters='sRGB'><feComponentTransfer><feFuncA/></feComponentTransfer></filter>\
        <rect width='100' height='100' fill='red'/><g id='target' filter='url(#f)'/></svg>");
    assert_eq!(rgb(&before, 50, 50), [255, 0, 0]);
    let rect = doc.create_element_ns("http://www.w3.org/2000/svg", "rect");
    doc.set_attribute(rect, "fill", "green");
    doc.set_attribute(rect, "width", "100");
    doc.set_attribute(rect, "height", "100");
    let group = doc.get_element_by_id("target").unwrap();
    doc.append_child(group, rect);
    let after = paint(&mut renderer, &mut doc);
    assert_eq!(rgb(&after, 50, 50), GREEN);
    assert_matches_fresh(&doc, &after, "appended rect");
    // Removing it again shows the red rect underneath.
    doc.remove(rect);
    let removed = paint(&mut renderer, &mut doc);
    assert_eq!(rgb(&removed, 50, 50), [255, 0, 0]);
    assert_matches_fresh(&doc, &removed, "removed rect");
}

#[test]
fn removing_a_filter_primitive_repaints_an_html_element_that_references_it() {
    // A filter element without primitives disables the element's rendering
    // (Filter Effects 1 §7.1 / `filter-effect-remove-unattached-ref`, which
    // keeps the empty filter).
    let (mut renderer, mut doc, before) = load("<!doctype html><style>body{margin:0}</style>\
        <svg width='0' height='0' style='position:absolute'><defs style='display:none'><filter id='blurY' color-interpolation-filters='sRGB'>\
        <feGaussianBlur id='blurEffect' stdDeviation='0 5'/></filter></defs></svg>\
        <div style='width:60px;height:60px;background:blue;filter:url(#blurY)'></div>");
    let blurred = rgb(&before, 30, 2);
    assert_ne!(blurred, [255, 255, 255], "the blurred top edge");
    let effect = doc.get_element_by_id("blurEffect").unwrap();
    doc.remove(effect);
    let after = paint(&mut renderer, &mut doc);
    assert_ne!(rgb(&after, 30, 2), blurred, "the blur must be gone");
    assert_matches_fresh(&doc, &after, "removed primitive");
}

#[test]
fn drop_shadow_currentcolor_on_svg_content_follows_an_ancestor_color_change() {
    let (mut renderer, mut doc, before) = load("<!doctype html><style>body{margin:0}\
        #target{fill:green;filter:drop-shadow(50px 0px 0px currentcolor)}.red{color:red}.green{color:green}</style>\
        <svg id='container' class='red'><rect id='target' width='50' height='100'/></svg>");
    assert_eq!(rgb(&before, 75, 50), [255, 0, 0]);
    let container = doc.get_element_by_id("container").unwrap();
    doc.class_list_toggle(container, "red");
    doc.class_list_toggle(container, "green");
    let after = paint(&mut renderer, &mut doc);
    assert_eq!(rgb(&after, 75, 50), GREEN);
    assert_matches_fresh(&doc, &after, "currentcolor change");
}

/// Changing the data of a text node inside inline SVG `<text>` rebuilds the
/// root's native tree (the painter walks it), so the text repaints with the
/// new characters, as a fresh load of the markup does.
#[test]
fn text_data_change_inside_svg_text_repaints() {
    // Ahem from the WPT corpus: each glyph is a 50px square at this size.
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    let _ = fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf"));
    let mut renderer = Renderer::from_font_system(fonts);
    let mut doc = renderer.load_html_vp("<!doctype html><style>body{margin:0}</style>\
        <svg width='160' height='100'><text id='text' y='40' font-family='Ahem' font-size='50' fill='green'>XX</text></svg>",
        W as f32, H as f32);
    let before = paint(&mut renderer, &mut doc);
    assert_eq!(rgb(&before, 75, 20), GREEN, "the second glyph paints");
    let text = doc.get_element_by_id("text").unwrap();
    let data = doc.first_child(text).unwrap();
    doc.set_text_data(data, "X");
    let after = paint(&mut renderer, &mut doc);
    assert_eq!(rgb(&after, 25, 20), GREEN, "the first glyph still paints");
    assert_eq!(rgb(&after, 75, 20), [255, 255, 255], "the second glyph is gone");
}
