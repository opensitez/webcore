//! Vertical scroll containers lay out in their own writing mode, with the
//! scrollbar gutters kept physical (css-writing-modes-4 §3, css-overflow-3
//! §3; tracker row "Vertical scroll containers lay out physically").
//! Expected numbers are Chrome 157's with 10px classic scrollbars
//! (`::-webkit-scrollbar{width:10px;height:10px}`), the engine's
//! `scrollbar-width: auto` thickness.

use crate::{Document, Renderer};
use tiny_skia::Pixmap;

fn render(html: &str, w: u32, h: u32) -> Document {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    let _ = fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf"));
    let mut renderer = Renderer::from_font_system(fonts);
    let mut doc = renderer.load_html_vp(html, w as f32, h as f32);
    let mut pixels = Pixmap::new(w, h).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    doc
}

const STYLE: &str = "<!doctype html><style>body{margin:0;font:20px/1 Ahem}\
    .v{writing-mode:vertical-rl;overflow:scroll;border:2px solid red;font-size:0}\
    .v>span{display:inline-block;width:30px;height:30px;border:2px solid blue;margin:3px}</style>";

struct Probe {
    border: (f32, f32),
    client: (f32, f32),
    scroll: (f32, f32),
    first_dx: f32,
    range_x: (f32, f32),
    range_y: (f32, f32),
    scroll_left: f32,
}

fn probe(doc: &Document, id: &str) -> Probe {
    let node = doc.get_box_by_id(doc.get_element_by_id(id).unwrap()).unwrap();
    let port = node.scrollport_rect();
    let first = node.effective_children().into_iter()
        .find(|child| child.tag == "span").expect("span").layout.border_rect;
    Probe {
        border: (node.layout.border_rect.w, node.layout.border_rect.h),
        client: (port.w, port.h),
        scroll: (node.layout.scroll_width.max(port.w), node.layout.scroll_height.max(port.h)),
        first_dx: first.x - node.layout.border_rect.x,
        range_x: node.scroll_range_x(node.scrollport_content_width()),
        range_y: node.scroll_range_y(node.scrollport_content_height()),
        scroll_left: node.layout.scroll_left,
    }
}

fn spans(count: usize) -> String { "<span></span>".repeat(count) }

/// The tracker's repro: a `vertical-rl` scroller of inline-blocks used to
/// lay them out in one horizontal line and fill the 800px viewport. Its
/// three 40px items now stack down one column; the auto height grows by the
/// bottom bar and the auto width by the right one.
#[test]
fn a_vertical_rl_scroller_stacks_its_inline_blocks_in_a_column() {
    let doc = render(&format!("{STYLE}<div id=a class=v>{}</div>", spans(3)), 800, 600);
    let a = probe(&doc, "a");
    assert_eq!(a.border, (54.0, 134.0));
    assert_eq!(a.client, (40.0, 120.0));
    assert_eq!(a.first_dx, 5.0);
    assert_eq!((a.range_x, a.range_y), ((0.0, 0.0), (0.0, 0.0)));
    // `max-height` caps the inline size: the 120px line overflows the 90px
    // between the top edge and the bottom bar by 30px.
    let doc = render(&format!("{STYLE}<div id=b class=v style='max-width:100px;max-height:100px;\
        white-space:nowrap'>{}</div>", spans(3)), 800, 600);
    let b = probe(&doc, "b");
    assert_eq!(b.border, (54.0, 104.0));
    assert_eq!(b.client, (40.0, 90.0));
    assert_eq!(b.scroll, (40.0, 120.0));
    assert_eq!(b.range_y, (0.0, 30.0));
}

/// The vertical bar stays on the right and the horizontal one at the
/// bottom in both vertical modes: vertical-rl columns start left of the
/// right bar, vertical-lr ones at the left padding edge, and lines wrap at
/// the 90px above the bottom bar (two items per column).
#[test]
fn scrollbar_gutters_stay_physical_in_vertical_modes() {
    let doc = render(&format!("{STYLE}<div id=c class=v style='height:100px;width:60px'>{0}</div>\
        <div id=d class=v style='writing-mode:vertical-lr;height:100px;width:60px'>{0}</div>", spans(5)), 800, 600);
    let (c, d) = (probe(&doc, "c"), probe(&doc, "d"));
    for probe in [&c, &d] {
        assert_eq!(probe.border, (64.0, 104.0));
        assert_eq!(probe.client, (50.0, 90.0));
        assert_eq!(probe.scroll, (120.0, 90.0));
    }
    assert_eq!(c.first_dx, 15.0);
    assert_eq!(d.first_dx, 5.0);
}

/// css-overflow-3 §2.2, cssom-view-1 §6: the scroll origin is the
/// block-start edge, the right one in vertical-rl, so `scrollLeft` runs over
/// [-70, 0] and starts at 0 showing the first column (Chrome 157); in
/// vertical-lr it runs over [0, 70].
#[test]
fn a_vertical_rl_scroller_starts_at_its_right_edge_with_a_negative_range() {
    let doc = render(&format!("{STYLE}<div id=c class=v style='height:100px;width:60px'>{0}</div>\
        <div id=d class=v style='writing-mode:vertical-lr;height:100px;width:60px'>{0}</div>", spans(5)), 800, 600);
    let (c, d) = (probe(&doc, "c"), probe(&doc, "d"));
    assert_eq!(c.range_x, (-70.0, 0.0));
    assert_eq!(c.scroll_left, 0.0);
    assert_eq!(d.range_x, (0.0, 70.0));
    assert_eq!((c.range_y, d.range_y), ((0.0, 0.0), (0.0, 0.0)));
}

/// `overflow: auto` bars show only for the axis that overflows: columns
/// past a definite width show the bottom bar, whose space shortens the
/// lines; a line past the inline size shows the right bar, which widens an
/// auto width; content that fits shows neither.
#[test]
fn auto_bars_show_for_the_overflowing_axis_only() {
    let doc = render(&format!("{STYLE}<div id=e class=v style='overflow:auto;height:100px;width:60px'>{0}</div>\
        <div id=f class=v style='overflow:auto;height:100px'>{0}</div>\
        <div id=g class=v style='overflow:auto;height:100px;white-space:nowrap'>{1}</div>",
        spans(5), spans(3)), 800, 600);
    let (e, f, g) = (probe(&doc, "e"), probe(&doc, "f"), probe(&doc, "g"));
    assert_eq!((e.border, e.client, e.scroll), ((64.0, 104.0), (60.0, 90.0), (120.0, 90.0)));
    assert_eq!((e.first_dx, e.range_x), (25.0, (-60.0, 0.0)));
    assert_eq!((f.border, f.client, f.first_dx), ((124.0, 104.0), (120.0, 100.0), 85.0));
    assert_eq!((g.border, g.client, g.scroll), ((54.0, 104.0), (40.0, 100.0), (40.0, 120.0)));
    assert_eq!(g.range_y, (0.0, 20.0));
}
