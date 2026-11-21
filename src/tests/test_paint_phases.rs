//! CSS 2.1 Appendix E painting phases inside one stacking context: the
//! backgrounds and borders of in-flow block-level boxes (step 4) paint
//! before floats (step 5) and before in-flow inline content (step 7), even
//! when a later block overlaps an earlier block's content
//! (`BlockPaintPhase` in the display list builder).

use crate::renderer::Renderer;
use tiny_skia::Pixmap;

fn render(html: &str, w: u32, h: u32) -> Pixmap {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(html, w as f32);
    let mut pixmap = Pixmap::new(w, h).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    pixmap
}

fn pixel(pixmap: &Pixmap, x: u32, y: u32) -> [u8; 3] {
    let p = pixmap.pixel(x, y).unwrap().demultiply();
    [p.red(), p.green(), p.blue()]
}

fn near(actual: [u8; 3], expected: [u8; 3]) -> bool {
    actual.iter().zip(expected.iter()).all(|(a, b)| a.abs_diff(*b) <= 6)
}

const GREEN: [u8; 3] = [0, 128, 0];

/// WPT css-transforms `preserve3d-and-flattening-z-order-005` reduced: a
/// later block pulled up over an inline-block paints its background under it.
#[test]
fn later_block_background_paints_under_earlier_inline_block() {
    let page = render("<style>body{margin:0;background:white}\
        span{display:inline-block;vertical-align:top;width:100px;height:100px;background:green}\
        .late{height:100px;width:100px;margin-top:-100px;background:red}</style>\
        <div><span></span><div class=late></div></div>", 200, 200);
    assert!(near(pixel(&page, 50, 50), GREEN), "{:?}", pixel(&page, 50, 50));
}

/// WPT css-tables `tentative/collapsed-borders-painting-order-006` reduced:
/// an inline-table's collapsed border is inline content, over the border of
/// the following block.
#[test]
fn inline_table_border_paints_over_following_block_border() {
    let page = render("<style>body{margin:0;background:white}</style>\
        <table style='border-collapse:collapse;display:inline-table;vertical-align:top'>\
        <td style='border:50px solid green;padding:0'></td></table>\
        <div style='border:50px solid red;width:0;margin-top:-100px'></div>", 200, 200);
    for (x, y) in [(25, 25), (75, 25), (25, 75), (75, 75)] {
        assert!(near(pixel(&page, x, y), GREEN), "({x},{y}): {:?}", pixel(&page, x, y));
    }
}

/// Lines that overflow a `height: 0` block still paint over the next block's
/// background, which starts where the empty block ends.
#[test]
fn overflowing_lines_of_an_empty_block_paint_over_the_next_background() {
    let page = render("<style>body{margin:0;background:white}\
        span{display:inline-block;vertical-align:top;width:60px;height:60px;background:green}</style>\
        <div style='height:0'><span></span></div>\
        <div style='height:100px;background:red'></div>", 200, 200);
    assert!(near(pixel(&page, 30, 30), GREEN), "{:?}", pixel(&page, 30, 30));
    assert_eq!(pixel(&page, 100, 30), [255, 0, 0]);
}

/// The passes reach cousins: the overlapping content sits two blocks down.
#[test]
fn nested_inline_content_paints_over_a_later_cousin_background() {
    let page = render("<style>body{margin:0;background:white}\
        span{display:inline-block;vertical-align:top;width:60px;height:60px;background:green}</style>\
        <div style='height:0'><div style='height:0'><p style='margin:0'><span></span></p></div></div>\
        <div><div style='height:100px;background:red'></div></div>", 200, 200);
    assert!(near(pixel(&page, 30, 30), GREEN), "{:?}", pixel(&page, 30, 30));
}

/// The background pass paints a translucent block once: the foreground pass
/// must not repeat its background or border.
#[test]
fn split_passes_paint_each_block_decoration_once() {
    let page = render("<style>body{margin:0;background:white}\
        span{display:inline-block;vertical-align:top;width:50px;height:50px;background:green}</style>\
        <div style='height:0'><span></span></div>\
        <div style='height:50px;width:150px;background:rgba(0,0,255,0.5);border-left:20px solid rgba(255,0,0,0.5)'></div>",
        200, 100);
    assert!(near(pixel(&page, 40, 25), GREEN), "{:?}", pixel(&page, 40, 25));
    // One half-alpha blue layer over white.
    assert!(near(pixel(&page, 120, 25), [127, 127, 255]), "{:?}", pixel(&page, 120, 25));
}

/// Floats (step 5) paint over a later block's background and under inline
/// content of an earlier block when the passes split.
#[test]
fn split_passes_keep_floats_between_backgrounds_and_inline_content() {
    let page = render("<style>body{margin:0;background:white}\
        span{display:inline-block;vertical-align:top;width:40px;height:40px;background:green}</style>\
        <div style='height:0'><span></span></div>\
        <div style='float:left;width:80px;height:80px;background:blue'></div>\
        <div style='height:100px;background:red'></div>", 200, 200);
    assert!(near(pixel(&page, 20, 20), GREEN), "{:?}", pixel(&page, 20, 20));
    assert!(near(pixel(&page, 60, 60), [0, 0, 255]), "{:?}", pixel(&page, 60, 60));
    assert_eq!(pixel(&page, 150, 60), [255, 0, 0]);
}

/// Blocks that only touch keep painting in one tree-order walk, and still
/// paint every background, border and line.
#[test]
fn adjacent_blocks_paint_in_tree_order() {
    let page = render("<style>body{margin:0;background:white}\
        div{height:40px;width:100px}</style>\
        <div style='background:green'></div><div style='background:blue;border-top:5px solid red'></div>",
        200, 120);
    assert!(near(pixel(&page, 50, 20), GREEN));
    assert_eq!(pixel(&page, 50, 42), [255, 0, 0]);
    assert_eq!(pixel(&page, 50, 60), [0, 0, 255]);
}

/// WPT CSS2 `floats/overhanging-float-paint-order`: floats paint in tree
/// order across containers, so a float in a later block covers an earlier
/// float of its parent.
#[test]
fn floats_of_a_later_block_paint_over_an_earlier_parent_float() {
    let page = render("<style>body{margin:0;background:white}</style>\
        <div style='width:100px;height:60px;background:red;float:left'></div>\
        <div style='width:100px;height:80px'>\
        <div style='width:100px;height:60px;background:blue;float:left;margin-top:-20px'></div>\
        <div style='width:100px;height:80px;background:green;float:left;margin-top:-100px'></div></div>",
        200, 140);
    assert!(near(pixel(&page, 50, 30), GREEN), "{:?}", pixel(&page, 50, 30));
}

/// css-flexbox-1 §5.4, css-grid-1 §4.3: flex and grid items paint in
/// order-modified document order (WPT css-grid
/// `grid-order-property-painting-003`, css-flexbox `order-painting`), and
/// so do positioned descendants of the items
/// (`order/order-abs-children-painting-order`).
#[test]
fn flex_and_grid_items_paint_in_order_modified_document_order() {
    let grid = render("<style>body{margin:0;background:white}\
        #g{display:grid} #g>div{grid-area:1/1;width:50px;height:50px}</style>\
        <div id=g><div style='background:green;order:10'></div><div style='background:red;order:5'></div></div>",
        100, 100);
    assert!(near(pixel(&grid, 25, 25), GREEN), "grid {:?}", pixel(&grid, 25, 25));
    let flex = render("<style>body{margin:0;background:white}\
        #f{display:flex;position:relative;width:100px;height:100px}\
        .inner{position:absolute;inset:0}</style>\
        <div id=f><div style='order:2'><div class=inner style='background:green'></div></div>\
        <div style='order:1'><div class=inner style='background:red'></div></div></div>", 100, 100);
    assert!(near(pixel(&flex, 50, 50), GREEN), "flex {:?}", pixel(&flex, 50, 50));
}

/// WPT css-tables `tentative/collapsed-borders-painting-order-004`: a
/// block-level table's collapsed borders paint in the block-background
/// phase, under the border of a following block that overlaps them, while
/// the cell's inline content stays above that block's background.
#[test]
fn block_table_collapsed_borders_paint_under_a_following_block_border() {
    let page = render("<style>body{margin:0;background:white}</style>\
        <table style='border-collapse:collapse'><td style='border:50px solid red;padding:0'></td></table>\
        <div style='border:50px solid green;width:0;margin-top:-100px'></div>", 200, 200);
    for (x, y) in [(25, 25), (75, 25), (25, 75), (75, 75)] {
        assert!(near(pixel(&page, x, y), GREEN), "({x},{y}): {:?}", pixel(&page, x, y));
    }
    let page = render("<style>body{margin:0;background:white}\
        span{display:inline-block;vertical-align:top;width:40px;height:40px;background:green}</style>\
        <table style='border-collapse:collapse'><td style='border:2px solid blue;padding:0'><span></span></td></table>\
        <div style='height:60px;margin-top:-50px;background:red'></div>", 200, 200);
    assert!(near(pixel(&page, 20, 20), GREEN), "{:?}", pixel(&page, 20, 20));
}

/// Out-of-flow children of a flex container are not items, so `order`
/// leaves them in document order (WPT css-flexbox `flexbox-paint-ordering-003`).
#[test]
fn order_does_not_move_absolutely_positioned_flex_children() {
    let page = render("<style>body{margin:0;background:white} #c{display:flex}\
        #c>div{position:absolute;width:0;height:0} #c>div>div{width:100px;height:100px}</style>\
        <div id=c><div style='order:10'><div style='background:red'></div></div>\
        <div style='order:5'><div style='background:green'></div></div></div>", 120, 120);
    assert!(near(pixel(&page, 50, 50), GREEN), "{:?}", pixel(&page, 50, 50));
}

/// WPT CSS2 `zindex/stack-floats-004` reduced: a float pulled up over an
/// earlier block paints over that block's background and under its inline
/// content.
#[test]
fn later_float_paints_between_earlier_background_and_inline_content() {
    let page = render("<style>body{margin:0;background:white}\
        span{display:inline-block;vertical-align:top;width:40px;height:40px;background:green}</style>\
        <div style='height:100px;background:red'><span></span></div>\
        <div style='float:left;width:80px;height:80px;margin-top:-100px;background:blue'></div>", 200, 200);
    assert!(near(pixel(&page, 20, 20), GREEN), "{:?}", pixel(&page, 20, 20));
    assert!(near(pixel(&page, 60, 60), [0, 0, 255]), "{:?}", pixel(&page, 60, 60));
}
