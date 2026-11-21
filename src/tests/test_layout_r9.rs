//! Positioning and normal-flow single failures (tracker row "Positioning and
//! normal-flow single failures", data/wcdoc/cssgaps.md), layout r9.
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

fn node<'a>(doc: &'a Document, id: &str) -> &'a crate::types::WebCore {
    doc.get_box_by_id(doc.get_element_by_id(id).unwrap()).unwrap()
}

fn info(doc: &Document, id: &str) -> String {
    let n = node(doc, id);
    format!("{id}: border {:?} content {:?} scroll {}x{} at {},{} hbar {} gutters {:?}", n.layout.border_rect,
        n.layout.content_rect, n.layout.scroll_width, n.layout.scroll_height, n.layout.scroll_left,
        n.layout.scroll_top, n.horizontal_scrollbar_height(), n.scrollbar_gutter_widths())
}

/// The shape of WPT css-flexbox `scrollbars-auto`: `max-width/max-height:
/// 100px; overflow: auto` scrollers holding three 40px boxes.
const STYLE: &str = "<!doctype html><style>body{margin:0}\
    .r{display:flex;align-items:flex-start}.c{flex:none;margin:5px}\
    .f{border:2px solid red;overflow:auto;max-width:100px;max-height:100px}\
    .i{flex:none;width:30px;height:30px;border:2px solid blue;margin:3px}</style>";

/// CSS 2.1 §11.1.1 and css-overflow-3 §3: a shown `overflow: auto` bar
/// takes its space from the content box, so an auto cross size grows by it,
/// as for `overflow: scroll`. Chrome 157: a horizontal-tb row and a
/// vertical-rl column whose 120px of items overflow the 100px main size
/// are 104x54 (40 + 10 bar + 4), clientHeight 40; a `column-reverse`
/// scroller lays its items out above its auto horizontal bar (first item
/// at 55). They were 44px tall, the bar overlaying the items.
#[test]
fn an_auto_bar_grows_a_flex_scrollers_auto_cross_size() {
    let three = "<div class=i></div><div class=i></div><div class=i></div>";
    let doc = render(&format!("{STYLE}<div class=r>\
        <div class=c><div class=f id=a style='display:flex'>{three}</div></div>\
        <div class=c style='writing-mode:vertical-rl'><div class=f id=b style='display:flex;flex-direction:column'>{three}</div></div>\
        <div class=c><div class=f id=d style='display:flex;flex-direction:column-reverse'>\
        <div class=i id=d1></div><div class=i></div><div class=i></div></div></div></div>"), 600, 300);
    for id in ["a", "b"] {
        let n = node(&doc, id);
        assert_eq!((n.layout.border_rect.w, n.layout.border_rect.h), (104.0, 54.0), "{}", info(&doc, id));
        assert_eq!((n.horizontal_scrollbar_height(), n.scrollport_content_height()), (10.0, 40.0), "{}", info(&doc, id));
        assert_eq!(n.scrollbar_gutter_widths(), (0.0, 0.0), "{}", info(&doc, id));
    }
    let d = node(&doc, "d");
    let d1 = node(&doc, "d1");
    assert_eq!(d.horizontal_scrollbar_height(), 10.0, "{}", info(&doc, "d"));
    assert_eq!(d1.layout.border_rect.y - d.layout.border_rect.y, 55.0, "{}", info(&doc, "d"));
    // The horizontal bar turning on does not also reserve a vertical gutter
    // before the auto height has grown for it: items that start at the
    // right edge (rtl `row`, ltr `row-reverse`) stay against it (Chrome
    // 157: first item at x 65 = 2 + 100 - 3 - 34, not 55).
    let doc = render(&format!("{STYLE}<div class=r>\
        <div class=c style='direction:rtl'><div class=f id=p style='display:flex'><div class=i id=p1></div>\
        <div class=i></div><div class=i></div></div></div>\
        <div class=c><div class=f id=q style='display:flex;flex-direction:row-reverse'><div class=i id=q1></div>\
        <div class=i></div><div class=i></div></div></div></div>"), 600, 300);
    for (id, item) in [("p", "p1"), ("q", "q1")] {
        let (n, k) = (node(&doc, id), node(&doc, item));
        assert_eq!(n.layout.border_rect.h, 54.0, "{}", info(&doc, id));
        assert_eq!(k.layout.border_rect.x - n.layout.border_rect.x, 65.0, "{}", info(&doc, id));
    }
}

/// The `auto` bar is reserved only once the content overflows (css-overflow-3
/// §3): an `overflow-x: auto` flex scroller whose two 40px items fit its
/// 100px width keeps its 44px height and shows no bar, in both writing
/// modes (Chrome 157: 84x44 / 44x84, clientHeight equal to the content).
#[test]
fn an_auto_bar_without_overflow_leaves_a_flex_scroller_unchanged() {
    let two = "<div class=i></div><div class=i></div>";
    let doc = render(&format!("{STYLE}<div class=r>\
        <div class=c><div class=f id=a style='display:flex'>{two}</div></div>\
        <div class=c style='writing-mode:vertical-rl'><div class=f id=b style='display:flex;flex-direction:column'>{two}</div></div>\
        <div class=c><div class=f id=s style='display:flex;overflow-y:hidden'>{two}</div></div></div>"), 600, 300);
    for id in ["a", "b", "s"] {
        let n = node(&doc, id);
        assert_eq!((n.layout.border_rect.w, n.layout.border_rect.h), (84.0, 44.0), "{}", info(&doc, id));
        assert_eq!(n.horizontal_scrollbar_height(), 0.0, "{}", info(&doc, id));
        assert_eq!(n.scrollbar_gutter_widths(), (0.0, 0.0), "{}", info(&doc, id));
    }
}

/// An `rtl` block's `nowrap` line overflows to the left (its scroll origin
/// is the right edge), and that overflow shows the `auto` horizontal bar,
/// which an auto height makes room for as in `ltr` (CSS 2.1 §11.1.1). The
/// WPT `scrollbars-auto` reference's rtl block stayed as tall as its line,
/// so the bar shortened the port and brought in a vertical bar (Chrome 157:
/// 104x58 in both directions, clientHeight 44, no vertical bar).
#[test]
fn an_rtl_lines_leftward_overflow_grows_an_auto_height_for_the_bar() {
    let line = "<div class=i style='display:inline-flex'></div>".repeat(3);
    let doc = render(&format!("{STYLE}<div class=r>\
        <div class=c><div class=f id=l style='white-space:nowrap'>{line}</div></div>\
        <div class=c style='direction:rtl'><div class=f id=r style='white-space:nowrap'>{line}</div></div></div>"),
        600, 300);
    let (l, r) = (node(&doc, "l"), node(&doc, "r"));
    assert_eq!(l.horizontal_scrollbar_height(), 10.0, "{}", info(&doc, "l"));
    assert_eq!(r.horizontal_scrollbar_height(), 10.0, "{}", info(&doc, "r"));
    assert_eq!(r.layout.border_rect.h, l.layout.border_rect.h, "{} / {}", info(&doc, "r"), info(&doc, "l"));
    assert_eq!(r.scrollbar_gutter_widths(), (0.0, 0.0), "{}", info(&doc, "r"));
}

/// Probe (ignored): lays out each file in `WC_R9_DUMP` (`:`-separated, no
/// scripts) at 800x600 and prints every scroller's geometry.
#[test]
#[ignore]
fn probe_r9_scroller_dump() {
    for path in std::env::var("WC_R9_DUMP").unwrap_or_default().split(':').filter(|p| !p.is_empty()) {
        let html = std::fs::read_to_string(path).unwrap();
        let doc = render(&html, 800, 600);
        eprintln!("FILE {path}");
        fn walk(node: &crate::types::WebCore, depth: usize) {
            use crate::types::Overflow;
            if !node.is_text_node() && !matches!(node.used_overflow(), (Overflow::Visible, Overflow::Visible)) {
                let class = node.attributes.get("class").cloned().unwrap_or_default();
                let title = node.attributes.get("title").cloned().unwrap_or_default();
                eprintln!("{} {class} [{title}] border {:?} content {:?} scroll {}x{} at {},{} hbar {} gutters {:?}",
                    node.tag, node.layout.border_rect, node.layout.content_rect, node.layout.scroll_width,
                    node.layout.scroll_height, node.layout.scroll_left, node.layout.scroll_top,
                    node.horizontal_scrollbar_height(), node.scrollbar_gutter_widths());
                for child in node.effective_children().iter().filter(|child| !child.is_text_node()) {
                    eprintln!("    child {:?}", child.layout.border_rect);
                }
            }
            for child in node.effective_children() { walk(child, depth + 1); }
        }
        walk(&doc.root, 0);
    }
}

#[test]
fn horizontal_textarea_cssom_extents_include_padding_without_changing_scroll_range() {
    let ahem = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt/fonts/Ahem.ttf");
    if !ahem.is_file() { return; }
    for (style, client, extent, end) in [
        ("", (132.0, 78.0), (132.0, 128.0), (0.0, 50.0)),
        ("padding:0", (100.0, 50.0), (100.0, 100.0), (0.0, 50.0)),
        ("direction:rtl;white-space:nowrap", (132.0, 78.0), (612.0, 78.0), (-480.0, 0.0)),
        ("overflow:auto", (122.0, 78.0), (122.0, 228.0), (0.0, 150.0)),
    ] {
        let html = format!("<!doctype html><textarea id=editor style='width:100px;height:50px;
            padding:11px 13px 17px 19px;font:20px/1 Ahem;border:0;overflow:hidden;{style}'>\
            XXXXX XXXXX XXXXX XXXXX XXXXX</textarea>");
        let mut doc = render(&html, 800, 600);
        let id = doc.get_element_by_id("editor").unwrap();
        assert_eq!((doc.client_width(id), doc.client_height(id)), client, "{style}");
        assert_eq!((doc.element_scroll_width(id), doc.element_scroll_height(id)), extent, "{style}");
        doc.element_scroll_to(id, -999.0, 999.0);
        assert_eq!((doc.element_scroll_left(id), doc.element_scroll_top(id)), end, "{style}");
    }
}

/// WPT css-flexbox `overflow-auto-005`, vertical `row-reverse`: the main
/// axis runs up, so the 200px item overflows the top and the scroll origin
/// is the bottom of the port above the shown `auto` horizontal bar. Its
/// extent is measured from that edge (Chrome 157: scrollHeight 200, the
/// item at -110 in both vertical-rl and vertical-lr); measured from the
/// content box's bottom it was 210, which shrank and shifted the thumb.
#[test]
fn a_reversed_vertical_flex_scroller_measures_its_extent_above_the_auto_bar() {
    let doc = render("<!doctype html><style>body{margin:0}.r{display:flex}\
        .o{display:flex;width:100px;height:100px;overflow:auto;flex:none;flex-direction:row-reverse}\
        .o>div{width:200px;height:200px;flex:none}</style>\
        <div class=r><div class=o id=e style='writing-mode:vertical-rl'><div id=e1></div></div>\
        <div class=o id=g style='writing-mode:vertical-lr'><div id=g1></div></div></div>", 600, 300);
    for (id, item) in [("e", "e1"), ("g", "g1")] {
        let (n, k) = (node(&doc, id), node(&doc, item));
        assert_eq!(n.horizontal_scrollbar_height(), 10.0, "{}", info(&doc, id));
        assert_eq!((n.layout.scroll_width, n.layout.scroll_height), (200.0, 200.0), "{}", info(&doc, id));
        assert_eq!(k.layout.border_rect.y - n.layout.border_rect.y, -110.0, "{}", info(&doc, id));
    }
}

/// A vertical `rtl` block scroller's line starts at its bottom edge and
/// overflows upward, showing only the `auto` vertical bar (Chrome 157:
/// 54x104, the first box at y 65 = 2 + 100 - 3 - 34, x 5, no horizontal
/// bar). The horizontal bar was judged in the pass that first found the
/// vertical one, against a port its gutter had already narrowed, so a
/// never-removed bottom gutter lifted the line by 10px (WPT css-flexbox
/// `scrollbars-auto` reference, rtl vertical-rl/-lr `row`).
#[test]
fn a_vertical_rtl_block_scroller_keeps_its_line_on_its_inline_start_edge() {
    let two = "<div class=i style='display:inline-flex'></div>".repeat(2);
    for mode in ["vertical-rl", "vertical-lr"] {
        let doc = render(&format!("{STYLE}<div class=r><div class=c style='direction:rtl;writing-mode:{mode}'>\
            <div class=f id=v style='white-space:nowrap'><div class=i id=v1 style='display:inline-flex'></div>{two}\
            </div></div></div>"), 600, 300);
        let (v, k) = (node(&doc, "v"), node(&doc, "v1"));
        assert_eq!((v.layout.border_rect.w, v.layout.border_rect.h), (54.0, 104.0), "{mode} {}", info(&doc, "v"));
        assert_eq!(v.horizontal_scrollbar_height(), 0.0, "{mode} {}", info(&doc, "v"));
        assert_eq!((k.layout.border_rect.x - v.layout.border_rect.x, k.layout.border_rect.y - v.layout.border_rect.y),
            (5.0, 65.0), "{mode} {} item {:?}", info(&doc, "v"), k.layout.border_rect);
    }
}

/// Content that overflows both ways shows both `auto` bars, whichever the
/// settling loops judge first (`flex::settle_flex_auto_bars` and the
/// vertical flow's pass loop defer one bar for a pass and always lay out
/// again after a bar turns on). Chrome 157: every scroller is 104x104 with a
/// 90x90 port and 120x120 of overflow; the first box sits at 5,5 in a
/// horizontal-tb flex row, -25,5 in a vertical-rl one, and -25,55 in a
/// vertical-rl `rtl` block (its line starts above the horizontal bar).
#[test]
fn content_overflowing_both_ways_shows_both_auto_bars() {
    let tall = "<div class=i style='height:110px'></div>";
    let wide = "<div class=i style='width:110px;height:30px'></div>";
    let line = "<div class=i style='display:inline-flex;width:110px;height:30px'></div>";
    let doc = render(&format!("{STYLE}<div class=r>\
        <div class=c><div class=f id=a style='display:flex'><div class=i id=a1 style='height:110px'></div>{tall}{tall}</div></div>\
        <div class=c style='writing-mode:vertical-rl'><div class=f id=g style='display:flex'>\
        <div class=i id=g1 style='width:110px;height:30px'></div>{wide}{wide}</div></div>\
        <div class=c style='writing-mode:vertical-rl;direction:rtl'><div class=f id=b style='white-space:nowrap'>\
        <div class=i id=b1 style='display:inline-flex;width:110px;height:30px'></div>{line}{line}</div></div></div>"),
        600, 400);
    for (id, item, at) in [("a", "a1", (5.0, 5.0)), ("g", "g1", (-25.0, 5.0)), ("b", "b1", (-25.0, 55.0))] {
        let (n, k) = (node(&doc, id), node(&doc, item));
        assert_eq!((n.layout.border_rect.w, n.layout.border_rect.h), (104.0, 104.0), "{}", info(&doc, id));
        assert_eq!(n.horizontal_scrollbar_height(), 10.0, "{}", info(&doc, id));
        assert_eq!(n.scrollbar_gutter_widths(), (0.0, 10.0), "{}", info(&doc, id));
        assert_eq!((n.scrollport_content_width(), n.scrollport_content_height()), (90.0, 90.0), "{}", info(&doc, id));
        assert_eq!((k.layout.border_rect.x - n.layout.border_rect.x, k.layout.border_rect.y - n.layout.border_rect.y),
            at, "{} item {:?}", info(&doc, id), k.layout.border_rect);
    }
}

/// WPT css-flexbox `flexbox-overflow-vert-001` and its block reference: a
/// 70x70 `overflow: auto` box whose 200px-wide child shows the horizontal
/// bar lays its children out in the 60px port above it; nothing then
/// overflows vertically, so no vertical gutter narrows them (Chrome 157:
/// clientWidth 70, clientHeight 60, children 45 and 15 tall, the second
/// 60px wide). The vertical bar is judged only after a pass laid out with
/// the newly shown horizontal one: judged before, the 70px of children
/// overflowed the 60px threshold and reserved a gutter paint never shows.
#[test]
fn a_new_horizontal_auto_bar_does_not_bring_a_premature_vertical_gutter() {
    let doc = render("<!doctype html><style>body{margin:0}\
        .f{width:70px;height:70px;overflow:auto;margin-bottom:5px}\
        .big{width:200px;background:blue}.small{background:teal;margin-right:10px}</style>\
        <div class=f id=b><div class=big id=b1 style='height:75%'></div><div class=small id=b2 style='height:25%'></div></div>\
        <div class=f id=x style='display:flex;flex-direction:column'><div class=big id=x1 style='flex:3'></div>\
        <div class=small id=x2 style='flex:1'></div></div>", 400, 300);
    for (id, big, small) in [("b", "b1", "b2"), ("x", "x1", "x2")] {
        let n = node(&doc, id);
        assert_eq!(n.scrollbar_gutter_widths(), (0.0, 0.0), "{}", info(&doc, id));
        assert_eq!((n.scrollport_content_width(), n.scrollport_content_height()), (70.0, 60.0), "{}", info(&doc, id));
        let (b, s) = (node(&doc, big).layout.border_rect, node(&doc, small).layout.border_rect);
        assert_eq!((b.h, s.w, s.h), (45.0, 60.0, 15.0), "{} {b:?} {s:?}", info(&doc, id));
    }
}

/// The one rule the flex, block and vertical-flow settling loops share: of
/// two `auto` bars turning on in the same pass only the first is taken;
/// one already shown, or turning on alone, is taken at once.
#[test]
fn settle_auto_bars_defers_only_the_second_of_two_new_bars() {
    use crate::layout::settle_auto_bars as settle;
    assert_eq!(settle((false, false), (true, true), true), (true, false));
    assert_eq!(settle((false, false), (true, true), false), (false, true));
    assert_eq!(settle((true, false), (true, true), true), (true, true));
    assert_eq!(settle((false, true), (true, true), false), (true, true));
    assert_eq!(settle((false, false), (false, true), true), (false, true));
    assert_eq!(settle((false, false), (true, false), false), (true, false));
}

/// `br { clear: both }` between floats (WPT css-images
/// `object-fit-dyn-aspect-ratio-001`, test and reference): the content
/// after the break, floats included, goes below the floats, and a trailing
/// cleared break makes its box reach past them. Chrome 157: the second row
/// of floats starts at x 1, y 27; the boxes are 60px and 54px tall; text
/// after the break starts at y 26.
#[test]
fn a_cleared_br_puts_the_following_content_below_the_floats() {
    let doc = render("<!doctype html><style>body{margin:0}\
        .f{float:left;margin:1px;width:24px;height:24px;background:green}br{clear:both}</style>\
        <div id=a><div class=f id=f1></div><div class=f></div><br><div class=f id=f3 style='width:48px;height:32px'></div>\
        <div class=f></div><br></div>\
        <div id=b style='border:1px solid'><div class=f style='height:50px'></div>text<br></div>\
        <div id=c><span class=f></span>abc<br><span id=d>def</span></div>", 600, 400);
    let rect = |id: &str| node(&doc, id).layout.border_rect;
    let (a, b, c) = (rect("a"), rect("b"), rect("c"));
    assert_eq!((rect("f1").x, rect("f1").y), (1.0, 1.0));
    assert_eq!((rect("f3").x, rect("f3").y - a.y), (1.0, 27.0), "{:?}", rect("f3"));
    assert_eq!((a.h, b.h), (60.0, 54.0), "{a:?} {b:?}");
    assert_eq!(rect("d").y - c.y, 26.0, "{:?} {c:?}", rect("d"));
}
