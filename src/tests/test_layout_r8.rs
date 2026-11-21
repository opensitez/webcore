//! Positioning and normal-flow single failures (tracker row "Positioning and
//! normal-flow single failures", data/wcdoc/cssgaps.md), layout r8.
//! Scroller numbers are Chrome 157's with 10px classic scrollbars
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

fn width(doc: &Document, id: &str) -> f32 {
    let node = doc.get_element_by_id(id).unwrap();
    doc.get_box_by_id(node).unwrap().layout.border_rect.w
}

/// The shape of WPT css-flexbox `scrollbars*`: a `flex: none` item of a row
/// flex container holds a `max-width: 100px; overflow: scroll` box. The
/// item's automatic minimum is its min-content size (css-flexbox-1 §4.5),
/// so the scroller's min-content contribution decides the item's width.
const STYLE: &str = "<!doctype html><style>body{margin:0}\
    .r{display:flex;align-items:flex-start}.c{flex:none;margin:5px}\
    .f{border:2px solid red;overflow:scroll;max-width:100px;max-height:100px}\
    .i{flex:none;width:30px;height:30px;border:2px solid blue;margin:3px}</style>";

/// css-sizing-3 §5.2: a length `max-width` caps the min-content
/// contribution, not only the max-content one. 120px of unbreakable flex
/// items in a `max-width: 100px` scroller contribute 100px plus borders
/// (Chrome 157: 104; it was 134, the content and the bar uncapped).
#[test]
fn a_max_width_caps_a_scrollers_min_content_contribution() {
    let doc = render(&format!("{STYLE}<div class=r><div class=c id=c><div class=f style='display:flex'>\
        <div class=i></div><div class=i></div><div class=i></div></div></div></div>"), 400, 300);
    assert_eq!(width(&doc, "c"), 104.0);
    // The same through `width: min-content` on a plain block.
    let doc = render(&format!("{STYLE}<div id=m style='width:min-content'><div class=f style='display:flex'>\
        <div class=i></div><div class=i></div><div class=i></div></div></div>"), 400, 300);
    assert_eq!(width(&doc, "m"), 104.0);
}

/// A `white-space: nowrap` block takes its min-content size from its
/// max-content measurement, which already holds the scrollbar gutter; the
/// gutter is counted once. Two 40px flex blocks in a `nowrap` scroller are
/// 40 + 10 (bar) + 4 (borders) = 54px at min-content (Chrome 157; it was 64),
/// and three 40px inline-flex boxes are capped at 104 (it was 144).
#[test]
fn a_nowrap_scroller_counts_its_bar_once_at_min_content() {
    let doc = render(&format!("{STYLE}<div class=r><div class=c id=c><div class=f style='white-space:nowrap'>\
        <div class=i style='display:flex'></div><div class=i style='display:flex'></div></div></div></div>"), 400, 300);
    assert_eq!(width(&doc, "c"), 54.0);
    let doc = render(&format!("{STYLE}<div class=r><div class=c id=c><div class=f style='white-space:nowrap'>\
        <div class=i style='display:inline-flex'></div><div class=i style='display:inline-flex'></div>\
        <div class=i style='display:inline-flex'></div></div></div></div>"), 400, 300);
    assert_eq!(width(&doc, "c"), 104.0);
}

/// A `vertical-rl` block scroller (WPT css-flexbox `scrollbars*`
/// references, `.flipped-blocks > .column-reverse`): its auto width is its
/// block size, which `max-width` caps with the vertical bar inside it, as
/// in horizontal-tb. Its block children overflow to the left, and
/// `scrollLeft = -10000` reaches the left end (Chrome 157: border box
/// 104x54, clientWidth 90, scrollWidth 114, children at x 55 and -19,
/// scrollLeft -24).
#[test]
fn a_vertical_rl_block_scroller_caps_its_bar_and_scrolls_to_its_left_end() {
    let page = "<!doctype html><style>body{margin:0}\
        .f{writing-mode:vertical-rl;border:2px solid red;overflow:scroll;max-width:100px;max-height:100px;white-space:nowrap}\
        .i{display:flex;width:30px;height:30px;border:2px solid blue;margin:3px}</style>\
        <div class=f id=a><div class=i id=k1></div><div class=i></div><div class=i id=k3></div></div>";
    let mut doc = render(page, 400, 300);
    let id = doc.get_element_by_id("a").unwrap();
    let dump = |doc: &Document| {
        let node = doc.get_box_by_id(id).unwrap();
        let kids: Vec<_> = node.effective_children().iter().map(|k| k.layout.margin_rect).collect();
        format!("border {:?} content {:?} port {} scroll {}x{} sl {} kids {kids:?}", node.layout.border_rect,
            node.layout.content_rect, node.scrollport_content_width(), node.layout.scroll_width,
            node.layout.scroll_height, node.layout.scroll_left)
    };
    let node = doc.get_box_by_id(id).unwrap();
    let info = dump(&doc);
    assert_eq!((node.layout.border_rect.w, node.layout.border_rect.h), (104.0, 54.0), "{info}");
    assert_eq!(node.scrollport_content_width(), 90.0, "{info}");
    assert_eq!(node.layout.scroll_width, 114.0, "{info}");
    let k1 = doc.get_box_by_id(doc.get_element_by_id("k1").unwrap()).unwrap().layout.border_rect.x;
    let k3 = doc.get_box_by_id(doc.get_element_by_id("k3").unwrap()).unwrap().layout.border_rect.x;
    assert_eq!((k1, k3), (55.0, -19.0), "{info}");
    doc.element_scroll_to(id, 10000.0, 10000.0);
    doc.element_scroll_to(id, -10000.0, 0.0);
    assert_eq!(doc.element_scroll_left(id), -24.0, "{}", dump(&doc));
}

/// css-position-3 §3.5.1 with css-align-3 §4.4 (WPT css-flexbox
/// `flex-abspos-align-self-safe-outer-cb-001`): an abspos child of a flex
/// container whose containing block is an outer box, with `align-self:
/// safe center`, is centred in an inset-modified containing block placed
/// symmetrically around the flex content box's centre within the outer
/// box; overflowing it, the child is aligned at its cross-start edge.
/// Chrome 157: `top: 0` in the row case (the 79px child overflows the
/// 56px block around the centre), `left: 106px` in the column case (the
/// block spans 106..200 around the centre at 153).
#[test]
fn a_safe_centred_abspos_flex_child_overflowing_the_outer_block_aligns_at_its_start() {
    let page = "<!doctype html><style>body{margin:0}\
        .container{border:3px solid blue;position:relative;width:200px;margin:50px}\
        .flex{display:flex;height:50px;width:50px;border:3px solid black;margin-left:125px}\
        .child{border:2px dotted purple;width:225px;height:75px;align-self:safe center;position:absolute}</style>\
        <div class=container id=c1><div class=flex><div class=child id=a></div></div></div>\
        <div class=container id=c2><div class=flex style='flex-direction:column'><div class=child id=b></div></div></div>";
    let doc = render(page, 600, 400);
    let rect = |id: &str| doc.get_box_by_id(doc.get_element_by_id(id).unwrap()).unwrap().layout.border_rect;
    let (c1, a) = (rect("c1"), rect("a"));
    assert_eq!((a.x - c1.x - 3.0, a.y - c1.y - 3.0), (128.0, 0.0), "{a:?} {c1:?}");
    let (c2, b) = (rect("c2"), rect("b"));
    assert_eq!((b.x - c2.x - 3.0, b.y - c2.y - 3.0), (106.0, 3.0), "{b:?} {c2:?}");
}

/// The flex form of the previous test (WPT css-flexbox `scrollbars*`
/// tests, vertical-rl `column`): the container's auto width is its main
/// size, and `max-width` caps the items and the vertical bar together
/// (Chrome 157: 104px wide, clientWidth 90, scrollWidth 120). A vertical-rl
/// `row` container's auto width is its cross size, capped the same way.
#[test]
fn a_vertical_rl_flex_scroller_caps_its_bar_with_max_width() {
    let page = "<!doctype html><style>body{margin:0}\
        .f{writing-mode:vertical-rl;display:flex;border:2px solid red;overflow:scroll;max-width:100px;max-height:100px}\
        .i{flex:none;width:30px;height:30px;border:2px solid blue;margin:3px}</style>\
        <div class=f id=a style='flex-direction:column'><div class=i></div><div class=i></div><div class=i></div></div>\
        <div class=f id=b style='flex-wrap:wrap;height:40px'><div class=i></div><div class=i></div><div class=i></div></div>";
    let doc = render(page, 400, 400);
    let a = doc.get_box_by_id(doc.get_element_by_id("a").unwrap()).unwrap();
    assert_eq!((a.layout.border_rect.w, a.scrollport_content_width(), a.layout.scroll_width), (104.0, 90.0, 120.0),
        "{:?}", a.layout.border_rect);
    let b = doc.get_box_by_id(doc.get_element_by_id("b").unwrap()).unwrap();
    assert_eq!(b.layout.border_rect.w, 104.0, "{:?}", b.layout.border_rect);
}
