//! Scrollbar placement and the space it takes (css-scrollbars-1,
//! css-overflow-4 `scrollbar-gutter`, CSS 2.1 §11.1.1). Ports of the
//! script-driven WPT `css-scrollbars/scrollbar-width-00x` asserts.

use super::harness::*;
use crate::frame::EngineFrame;
use crate::html::parse_html;
use crate::layout::LayoutEngine;
use crate::renderer::display_list::PaintCmd;
use crate::renderer::display_list_builder::build_display_list;
use crate::types::*;

fn laid_out(html: &str) -> Document {
    let mut doc = parse_html(html);
    let mut engine = LayoutEngine::new();
    engine.viewport_w = 800.0;
    engine.viewport_h = 600.0;
    engine.layout(&mut doc, 800.0);
    doc
}

fn by_id<'a>(doc: &'a Document, id: &str) -> &'a WebCore {
    find_box(&doc.root, &|node| node.attributes.get("id").map(String::as_str) == Some(id)).expect(id)
}

const CONTAINER: &str = "<style>body{margin:0}.c{scrollbar-gutter:stable;overflow:auto;width:200px;\
    height:200px;margin:1px;padding:0;border:none}.n{height:300px}</style>";

#[test]
fn rtl_vertical_scrollbar_and_gutter_sit_on_the_left() {
    // WPT scrollbar-width-001: ltr content starts at the container's left
    // edge; rtl content starts right of it, and both get the same width.
    for (dir, scrollbar_width, gutter) in [("ltr", "auto", 10.0), ("rtl", "auto", 10.0),
        ("rtl", "thin", 6.0), ("rtl", "none", 0.0)] {
        let doc = laid_out(&format!("{CONTAINER}<div class=c id=c style='direction:{dir};\
            scrollbar-width:{scrollbar_width}'><div class=n id=n style='width:100%'></div></div>"));
        let (c, n) = (by_id(&doc, "c"), by_id(&doc, "n"));
        let offset = n.layout.border_rect.x - c.layout.border_rect.x;
        assert_eq!(offset, if dir == "rtl" { gutter } else { 0.0 }, "{dir} {scrollbar_width}");
        assert_eq!(n.layout.border_rect.w, 200.0 - gutter, "{dir} {scrollbar_width}");
        assert_eq!(doc.client_width(c.node_id), 200.0 - gutter, "{dir} {scrollbar_width}");
        assert_eq!(c.scrollbar_gutter_widths(), if dir == "rtl" { (gutter, 0.0) } else { (0.0, gutter) });
    }
}

#[test]
fn vertical_writing_modes_keep_the_vertical_scrollbar_on_the_right() {
    let doc = laid_out(&format!("{CONTAINER}<div class=c id=c style='writing-mode:vertical-rl;direction:rtl'>\
        <div class=n style='width:300px'></div></div>"));
    let c = by_id(&doc, "c");
    assert_eq!(c.scrollbar_gutter_widths(), (0.0, 10.0));
}

#[test]
fn rtl_scrollbar_paints_and_hits_on_the_left() {
    let html = "<style>body{margin:0}#c{position:absolute;left:0;top:0;width:100px;height:100px;\
        overflow-y:scroll;direction:rtl;scrollbar-color:red blue}</style>\
        <div id=c><div style='height:400px'></div></div>";
    let mut f = EngineFrame::new(parse_html(html), 800.0, 600.0);
    f.update_frame();
    let list = build_display_list(&f.doc.root, 800.0, 600.0);
    let track = list.commands.iter().find_map(|cmd| match cmd {
        PaintCmd::FillRect { rect, color, .. } if *color == Color::rgb(0, 0, 255) => Some(*rect),
        _ => None,
    }).expect("track");
    assert_eq!((track.x, track.w), (0.0, 10.0));
    // A press on the left strip drags the bar; the right edge is content.
    let mut doc = laid_out(html);
    assert!(doc.process_scrollbar_event(crate::dom::HtmlEventType::MouseDown, 5.0, 90.0, 800.0, 600.0));
    let mut doc2 = laid_out(html);
    assert!(!doc2.process_scrollbar_event(crate::dom::HtmlEventType::MouseDown, 95.0, 90.0, 800.0, 600.0));
}

#[test]
fn horizontal_scrollbar_takes_block_space_from_a_fixed_height() {
    // WPT scrollbar-width-003: both bars shrink both client sizes.
    let doc = laid_out(&format!("{CONTAINER}<div class=c id=c><div class=n style='width:300px'></div></div>"));
    let c = by_id(&doc, "c");
    assert_eq!(c.layout.border_rect.h, 200.0);
    assert_eq!(doc.client_width(c.node_id), 190.0);
    assert_eq!(doc.client_height(c.node_id), 190.0);
    assert_eq!(c.scrollport_content_height(), 190.0);
    // The vertical range reaches the content's end above the bar.
    assert_eq!(c.scroll_range_y(c.scrollport_content_height()), (0.0, 110.0));
    // scrollbar-width:none takes no space.
    let doc = laid_out(&format!("{CONTAINER}<div class=c id=c style='scrollbar-width:none'>\
        <div class=n style='width:300px'></div></div>"));
    assert_eq!(doc.client_height(by_id(&doc, "c").node_id), 200.0);
}

#[test]
fn auto_height_grows_by_the_horizontal_scrollbar() {
    for (overflow, child, grows) in [
        ("overflow-x:scroll", "width:50px", true),
        ("overflow-x:auto", "width:300px", true),
        ("overflow-x:auto", "width:50px", false),
        ("overflow-x:hidden", "width:300px", false),
    ] {
        let doc = laid_out(&format!("<style>body{{margin:0}}</style><div id=c style='width:200px;{overflow}'>\
            <div style='{child};height:50px'></div></div>"));
        let c = by_id(&doc, "c");
        let bar = if grows { 10.0 } else { 0.0 };
        assert_eq!(c.layout.border_rect.h, 50.0 + bar, "{overflow} {child}");
        assert_eq!(doc.client_height(c.node_id), 50.0, "{overflow} {child}");
        // Room for the bar is not scrollable overflow.
        assert_eq!(c.scroll_range_y(c.scrollport_content_height()), (0.0, 0.0), "{overflow} {child}");
    }
    // A line wider than the box shows the bar below it too.
    let doc = laid_out("<style>body{margin:0}</style><div id=c style='width:100px;overflow-x:auto;\
        white-space:nowrap;font:20px/20px monospace'>xxxxxxxxxxxxxxxxxxxx</div>");
    let c = by_id(&doc, "c");
    assert_eq!(c.layout.border_rect.h, 30.0);
    assert_eq!(c.scroll_range_y(c.scrollport_content_height()), (0.0, 0.0));
}

#[test]
fn abspos_containing_block_excludes_the_scrollbar_gutter() {
    // WPT css-overflow/scrollbar-gutter-abspos-001.
    for dir in ["ltr", "rtl"] {
        let doc = laid_out(&format!("<style>body{{margin:0}}</style><div id=c style='scrollbar-gutter:stable;\
            overflow-y:auto;width:100px;height:200px;position:relative;direction:{dir}'>\
            <div id=a style='position:absolute;left:0;width:100%;height:100px'></div></div>"));
        let (c, a) = (by_id(&doc, "c"), by_id(&doc, "a"));
        assert_eq!(a.layout.border_rect.w, 90.0, "{dir}");
        assert_eq!(a.layout.border_rect.x - c.layout.border_rect.x, if dir == "rtl" { 10.0 } else { 0.0 }, "{dir}");
    }
}

#[test]
fn scrollbar_color_inherits_and_resolves_current_color() {
    // WPT css-scrollbars/scrollbar-color-008 and -011.
    let doc = laid_out("<style>body{scrollbar-color:yellow blue}#d{color:green}\
        #e{scrollbar-color:currentColor red;color:lime}</style>\
        <div id=c><div id=d></div></div><div id=e><p id=f style='color:black'></p></div>");
    let c = by_id(&doc, "c");
    assert_eq!(c.style.scrollbar_thumb_color, Some(Color::rgb(255, 255, 0)));
    assert_eq!(c.style.scrollbar_track_color, Some(Color::rgb(0, 0, 255)));
    assert_eq!(by_id(&doc, "d").style.scrollbar_track_color, Some(Color::rgb(0, 0, 255)));
    let e = by_id(&doc, "e");
    assert_eq!(e.style.scrollbar_thumb_color, Some(Color::rgb(0, 255, 0)));
    assert_eq!(e.style.scrollbar_track_color, Some(Color::rgb(255, 0, 0)));
    // `currentColor` inherits as the keyword (css-color-4 §4.4).
    assert_eq!(by_id(&doc, "f").style.scrollbar_thumb_color, Some(Color::rgb(0, 0, 0)));
    assert_eq!(by_id(&doc, "f").style.scrollbar_track_color, Some(Color::rgb(255, 0, 0)));
}

#[test]
fn generated_content_takes_no_resize_grip() {
    // WPT css-ui/resize-generated-content.
    let html = "<style>#t::before{content:'';display:block;width:100px;height:100px;overflow:hidden;\
        resize:both;background:green}</style><div id=t></div>";
    let mut f = EngineFrame::new(parse_html(html), 800.0, 600.0);
    f.update_frame();
    let list = build_display_list(&f.doc.root, 800.0, 600.0);
    assert!(!list.commands.iter().any(|cmd| matches!(cmd, PaintCmd::ResizeGrip { .. })));
}

#[test]
fn propagated_body_overflow_paints_no_element_scrollbar() {
    // CSS 2.1 §11.1.1: `body{overflow:scroll}` scrolls the viewport; the
    // body itself is not a scroll container (WPT scrollbar-color-009).
    let html = "<style>body{overflow:scroll;scrollbar-color:red blue}</style><p>x</p>";
    let mut f = EngineFrame::new(parse_html(html), 800.0, 600.0);
    f.update_frame();
    let list = build_display_list(&f.doc.root, 800.0, 600.0);
    let body_bar = list.commands.iter().any(|cmd| matches!(cmd,
        PaintCmd::FillRect { rect, color, .. } if *color == Color::rgb(0, 0, 255) && rect.y < 100.0 && rect.h < 20.0));
    assert!(!body_bar);
}

#[test]
fn scroll_controls_paint_above_stacked_descendants() {
    // WPT css-ui/resize-child-will-change-transform: a scroller that is not
    // a stacking context still shows its resizer and scrollbar over a
    // descendant that paints in a later stacking phase.
    let html = "<style>body{margin:0}</style><div style='width:200px;height:200px;overflow:auto;resize:both;\
        scrollbar-color:red blue'><div style='width:100%;height:300px;background:yellow;will-change:transform'></div></div>";
    let mut f = EngineFrame::new(parse_html(html), 800.0, 600.0);
    f.update_frame();
    let list = build_display_list(&f.doc.root, 800.0, 600.0);
    let yellow = Color::rgb(255, 255, 0);
    let child = list.commands.iter().position(|cmd| matches!(cmd,
        PaintCmd::FillRect { color, .. } if *color == yellow)).expect("child paint");
    let last_grip = list.commands.iter().rposition(|cmd| matches!(cmd, PaintCmd::ResizeGrip { .. })).expect("grip");
    let last_track = list.commands.iter().rposition(|cmd| matches!(cmd,
        PaintCmd::FillRect { color, .. } if *color == Color::rgb(0, 0, 255))).expect("track");
    assert!(last_grip > child && last_track > child, "child {child}, grip {last_grip}, track {last_track}");
}

#[test]
fn scroll_snapping_aligns_to_the_scrollport_inside_the_scrollbars() {
    // css-scroll-snap-1 §4: the snapport is the scroll container's
    // scrollport (less scroll-padding), which excludes its scrollbars. With
    // a 10px vertical bar the end-aligned positions are 70k - 90.
    let mut doc = laid_out("<style>body{margin:0}#box{position:absolute;left:0;top:0;display:flex;\
        width:100px;height:100px;overflow:scroll;scroll-snap-type:x mandatory}\
        .item{flex:0 0 70px;height:50px;scroll-snap-align:none end}</style>\
        <div id=box><div class=item></div><div class=item></div><div class=item></div></div>");
    let box_ = by_id(&doc, "box");
    // A fixed-height flex scroller takes both bars out of its scrollport.
    assert_eq!(box_.scrollport_rect(), Rect::new(0.0, 0.0, 90.0, 90.0));
    doc.process_wheel_event_xy((20.0, 20.0), -45.0, 0.0);
    let generation = doc.layout_generation;
    let deadline = doc.smooth_scrolls.first().expect("queued wheel settlement").start_time;
    doc.tick_smooth_scrolls(deadline);
    doc.tick_smooth_scrolls(deadline + std::time::Duration::from_secs(1));
    let _ = generation;
    let left = by_id(&doc, "box").layout.scroll_left;
    assert!((left - 50.0).abs() < 0.5, "scroll_left={left}");
}

#[test]
fn vertical_scrollers_take_the_horizontal_bar_from_the_inline_size() {
    // The bar shortens the scrollport, but 50px of content still fits above
    // it: no vertical range and no vertical gutter.
    for style in ["overflow-x:scroll;writing-mode:vertical-rl;height:100px"] {
        let doc = laid_out(&format!("<style>body{{margin:0}}</style><div id=c style='width:200px;{style}'>\
            <div style='flex:none;width:300px;height:50px'></div></div>"));
        let c = by_id(&doc, "c");
        assert_eq!(c.horizontal_scrollbar_height(), 10.0, "{style}");
        assert_eq!(c.scroll_range_y(c.scrollport_content_height()), (0.0, 0.0), "{style}");
        assert_eq!(c.scrollbar_gutter_widths(), (0.0, 0.0), "{style}");
    }
}

#[test]
fn fixed_height_flex_and_grid_scrollers_take_the_bar_from_the_scrollport() {
    // A fixed block size needs no growth: the bar comes out of the
    // scrollport, so a 100px-tall item now overflows it vertically.
    for display in ["flex", "grid"] {
        for (overflow, item_w) in [("scroll", 100), ("auto", 300)] {
            let doc = laid_out(&format!("<style>body{{margin:0}}</style><div id=c style='display:{display};\
                width:200px;height:100px;overflow-x:{overflow}'>\
                <div style='flex:none;width:{item_w}px;height:100px'></div></div>"));
            let c = by_id(&doc, "c");
            let sbw = c.style.scrollbar_width_px();
            assert!(sbw > 0.0);
            let case = format!("{display} overflow-x:{overflow}");
            assert_eq!(c.horizontal_scrollbar_height(), sbw, "{case}");
            assert_eq!(c.scrollport_content_height(), 100.0 - sbw, "{case}");
            assert_eq!(c.scroll_range_y(c.scrollport_content_height()).1, sbw, "{case}");
        }
        // An item that fills the box (gutter included) is no overflow.
        let doc = laid_out(&format!("<style>body{{margin:0}}</style><div id=c style='display:{display};\
            width:200px;height:100px;overflow:auto'><div style='flex:none;width:200px;height:50px'></div></div>"));
        assert_eq!(by_id(&doc, "c").horizontal_scrollbar_height(), 0.0, "{display} fitting item");
    }
}

/// WPT css-flexbox `content-height-with-scrollbars`: always-present bars
/// come out of the box a flex container lays its items out in. An
/// `overflow-x: scroll` bar shortens a fixed height (a `height: 100%` item
/// fills the rest; a column wraps against it) and grows an auto height; an
/// `overflow-y: scroll` bar narrows the items and the abspos containing block.
#[test]
fn flex_scrollers_lay_items_out_inside_always_present_bars() {
    let doc = laid_out("<style>body{margin:0}.c{display:flex;flex-direction:column;width:200px;\
        overflow:scroll}</style>\
        <div id=a class=c style='height:100px'><div id=a1 style='flex:none;height:100%'></div></div>\
        <div id=b class=c style='height:100px;flex-wrap:wrap'><div id=b1 style='flex:none;height:50px;width:50%'></div>\
        <div id=b2 style='flex:none;height:50px;width:50%'></div></div>\
        <div id=d class=c style='flex-direction:row;position:relative'>\
        <div style='flex:none;width:300px;height:50px'></div><div id=d1 style='position:absolute;inset:0'></div></div>\
        <div id=e class=c style='flex-wrap:wrap;max-height:100px'><div style='flex:none;height:50px;width:30px'></div>\
        <div id=e2 style='flex:none;height:50px;width:30px'></div></div>");
    let sbw = by_id(&doc, "a").style.scrollbar_width_px();
    assert!(sbw > 0.0);
    // Both bars: items fill the scrollport, not the content box.
    assert_eq!(by_id(&doc, "a").layout.content_rect.h, 100.0);
    assert_eq!(by_id(&doc, "a1").layout.content_rect.h, 100.0 - sbw);
    assert_eq!(by_id(&doc, "a1").layout.content_rect.w, 200.0 - sbw);
    assert_eq!(by_id(&doc, "a").scroll_range_y(by_id(&doc, "a").scrollport_content_height()), (0.0, 0.0));
    // 50 + 50 exceeds the 100 - bar main size: two columns of (200 - bar) / 2.
    let (b1, b2) = (by_id(&doc, "b1").layout.border_rect, by_id(&doc, "b2").layout.border_rect);
    assert_eq!((b1.w, b2.y, b2.x - b1.x), ((200.0 - sbw) / 2.0, b1.y, (200.0 - sbw) / 2.0));
    // An auto height grows by the horizontal bar; abspos inset 0 stops at the gutter.
    let d = by_id(&doc, "d");
    assert_eq!(d.layout.content_rect.h, 50.0 + sbw);
    assert_eq!(d.scroll_range_y(d.scrollport_content_height()), (0.0, 0.0));
    assert_eq!(by_id(&doc, "d1").layout.border_rect.w, 200.0 - sbw);
    assert_eq!(by_id(&doc, "d1").layout.border_rect.h, 50.0, "the bar is outside the padding box");
    // `max-height` limits the wrapping main size less the bar too.
    let e = by_id(&doc, "e");
    assert_eq!(e.layout.content_rect.h, 50.0 + sbw);
    assert_eq!(by_id(&doc, "e2").layout.border_rect.y, e.layout.content_rect.y);
}

/// The always-present vertical gutter of a grid scroller is outside its
/// abspos containing block too (WPT `scrollbar-gutter-abspos-001`).
#[test]
fn grid_scroller_abspos_containing_block_excludes_the_gutter() {
    let doc = laid_out("<style>body{margin:0}</style><div id=g style='display:grid;width:200px;height:100px;\
        overflow-y:scroll;position:relative'><div id=a style='position:absolute;left:0;right:0;top:0;height:10px'></div></div>");
    let g = by_id(&doc, "g");
    assert_eq!(by_id(&doc, "a").layout.border_rect.w, 200.0 - g.style.scrollbar_width_px());
}

/// An `overflow-y: auto` flex scroller whose items overflow vertically lays
/// them out again beside the bar, as a block scroller does; one that does
/// not overflow keeps the full width.
#[test]
fn auto_flex_scroller_narrows_items_only_when_it_overflows() {
    let doc = laid_out("<style>body{margin:0}.c{display:flex;flex-direction:column;width:200px;\
        height:100px;overflow-y:auto}</style>\
        <div id=a class=c><div id=a1 style='flex:none;height:300px'></div></div>\
        <div id=b class=c><div id=b1 style='flex:none;height:50px'></div></div>");
    let sbw = by_id(&doc, "a").style.scrollbar_width_px();
    assert_eq!(by_id(&doc, "a1").layout.border_rect.w, 200.0 - sbw);
    assert_eq!(by_id(&doc, "a").layout.border_rect.w, 200.0);
    assert_eq!(by_id(&doc, "a").scrollbar_gutter_widths(), (0.0, sbw));
    assert_eq!(by_id(&doc, "b1").layout.border_rect.w, 200.0);
}

/// A percentage height inside a fixed-height `overflow-x: scroll` block
/// resolves against the scrollport above the bar (WPT css-flexbox
/// `content-height-with-scrollbars-ref`: "should not be scrollable").
#[test]
fn block_percentage_height_resolves_above_the_horizontal_bar() {
    let doc = laid_out("<style>body{margin:0}</style><div id=c style='height:100px;overflow:scroll'>\
        <div id=i style='height:100%'></div></div>");
    let c = by_id(&doc, "c");
    let sbw = c.style.scrollbar_width_px();
    assert_eq!(by_id(&doc, "i").layout.content_rect.h, 100.0 - sbw);
    assert_eq!(c.scroll_range_y(c.scrollport_content_height()), (0.0, 0.0));
}

/// css-overflow-4 §classic-scrollbars, css-sizing-3 §5.1: a shrink-to-fit
/// scroll container's intrinsic width holds its content plus the vertical
/// gutter, so the content keeps its width (WPT css-flexbox
/// `cross-axis-scrollbar` case 2; Chrome 154 agrees).
#[test]
fn intrinsic_widths_include_the_vertical_scrollbar_gutter() {
    let doc = laid_out("<style>body{margin:0}.s{overflow-y:scroll}.k{width:100px;height:10px}</style>\
        <div class=s id=ib style='display:inline-block'><div class=k id=ibk></div></div>\
        <div class=s id=fl style='float:left'><div class=k></div></div>\
        <div style='position:relative'><div class=s id=ab style='position:absolute'><div class=k></div></div></div>\
        <div class=s id=mc style='width:max-content;clear:both'><div class=k></div></div>\
        <div class=s id=fc style='width:fit-content'><div class=k></div></div>\
        <div class=s id=col style='position:absolute;top:300px;display:flex;flex-direction:column;border-right:10px solid'><div class=k id=colk></div></div>\
        <div id=row style='display:flex;width:400px'><div class=s id=item><div class=k></div></div></div>\
        <div style='display:inline-block' id=outer><div class=s style='display:grid'><div class=k></div></div></div>\
        <div class=s id=both style='display:inline-block;scrollbar-gutter:stable both-edges'><div class=k id=bothk></div></div>\
        <div class=s id=fixed style='display:inline-block;width:100px'><div class=k></div></div>\
        <div id=hid style='display:inline-block;overflow:hidden;scrollbar-gutter:stable'><div class=k></div></div>\
        <div id=auto style='display:inline-block;overflow:auto'><div class=k></div></div>");
    for id in ["ib", "fl", "ab", "mc", "fc", "item", "outer", "hid"] {
        assert_eq!(by_id(&doc, id).layout.border_rect.w, 110.0, "{id}");
    }
    assert_eq!(by_id(&doc, "ibk").layout.border_rect.w, 100.0);
    assert_eq!(by_id(&doc, "col").layout.border_rect.w, 120.0, "column flex: content, bar and border");
    assert_eq!(by_id(&doc, "colk").layout.border_rect.w, 100.0);
    assert_eq!(by_id(&doc, "both").layout.border_rect.w, 120.0, "stable both-edges reserves two gutters");
    assert_eq!(by_id(&doc, "bothk").layout.border_rect.w, 100.0);
    assert_eq!(by_id(&doc, "fixed").layout.border_rect.w, 100.0, "a specified width already holds the bar");
    assert_eq!(by_id(&doc, "auto").layout.border_rect.w, 100.0, "an auto bar that never shows adds nothing");
}

/// css-overflow-3 §3: with both axes `auto`, a horizontal bar that shows
/// first shortens the scrollport, which can bring in the vertical bar, and
/// that bar in turn narrows the port the horizontal one is judged against.
/// Chrome 154 re-lays out until both settle.
#[test]
fn auto_auto_scrollbars_settle_when_one_bar_triggers_the_other() {
    let doc = laid_out("<style>body{margin:0}.c{overflow:auto;width:100px;height:100px}</style>\
        <div class=c id=h><div style='width:120px;height:95px'></div></div>\
        <div class=c id=v><div id=vk style='height:150px;width:95px'></div></div>\
        <div class=c id=n><div style='width:100px;height:95px'></div></div>\
        <div class=c id=x><div style='width:120px;height:85px'></div></div>");
    let client = |id| { let n = by_id(&doc, id); (doc.client_width(n.node_id), doc.client_height(n.node_id)) };
    assert_eq!(client("h"), (90.0, 90.0), "the horizontal bar's 10px pushes 95px of content past the port");
    assert_eq!(client("v"), (90.0, 90.0), "the vertical bar narrows the port below the 95px child");
    assert_eq!(client("n"), (100.0, 100.0), "neither bar shows");
    assert_eq!(client("x"), (100.0, 90.0), "85px still fits above the horizontal bar");
}

/// css-tables-3 §global-style-overrides: `overflow: scroll | auto` on a
/// table box is treated as `visible`, so a table takes no scrollbars and
/// does not scroll (Chrome 154: a 100x50 `overflow: scroll` table around a
/// 200px cell grows to 202px and keeps `scrollTop` at 0).
#[test]
fn tables_ignore_scrolling_overflow() {
    let doc = laid_out("<style>body{margin:0}table{border-spacing:0}td{padding:1px}</style>\
        <table id=t style='overflow:scroll;width:100px;height:50px'><tr><td><div style='width:200px;height:200px'></div></td></tr></table>\
        <div id=d style='display:table;overflow:auto;width:100px;height:50px'><div style='width:200px;height:200px'></div></div>");
    for (id, size) in [("t", 202.0), ("d", 200.0)] {
        let n = by_id(&doc, id);
        assert_eq!(n.used_overflow(), (Overflow::Visible, Overflow::Visible), "{id}");
        assert_eq!(n.scrollbar_gutter_widths(), (0.0, 0.0), "{id}");
        assert_eq!(n.horizontal_scrollbar_height(), 0.0, "{id}");
        assert_eq!((doc.client_width(n.node_id), doc.client_height(n.node_id)), (size, size), "{id}");
    }
}

/// css-overflow-3 §3, CSS 2.1 §11.1.1: in a vertical writing mode the
/// vertical scrollbar crosses the block axis, so the children stack beside
/// it and an auto block size (the physical width) grows by it. An empty
/// vertical `overflow-y: scroll` box is one bar wide (the WPT css-flexbox
/// `cross-axis-scrollbar` reference relies on this).
#[test]
fn vertical_block_scrollers_stack_children_beside_the_vertical_bar() {
    let doc = laid_out("<style>body{margin:0}.v{writing-mode:vertical-rl;overflow-y:scroll;height:100px;float:left}\
        .k{width:30px;height:40px}.l{writing-mode:vertical-lr}</style>\
        <div class=v id=rl><div class=k id=rl1></div><div class=k id=rl2></div></div>\
        <div class='v l' id=lr><div class=k id=lr1></div><div class=k id=lr2></div></div>\
        <div class=v id=fixed style='width:100px'><div class=k id=f1></div></div>\
        <div class=v id=empty></div>");
    let x = |id| { let n = by_id(&doc, id); (n.layout.border_rect.x, n.layout.border_rect.w) };
    let rel = |id, of| x(id).0 - x(of).0;
    assert_eq!(x("rl").1, 70.0);
    assert_eq!((rel("rl1", "rl"), rel("rl2", "rl")), (30.0, 0.0), "vertical-rl stacks leftward from the bar");
    assert_eq!(x("lr").1, 70.0);
    assert_eq!((rel("lr1", "lr"), rel("lr2", "lr")), (0.0, 30.0));
    assert_eq!(x("fixed").1, 100.0);
    assert_eq!(rel("f1", "fixed"), 60.0, "the first vertical-rl child sits left of the bar");
    assert_eq!(x("empty").1, 10.0);
    let rl = by_id(&doc, "rl");
    assert_eq!(doc.client_width(rl.node_id), 60.0);
}

/// An `overflow-y: auto` grid whose tracks overflow lays them out again
/// beside the vertical bar, as blocks and flex containers do; one that fits
/// keeps the full width.
#[test]
fn auto_grid_scroller_narrows_tracks_only_when_it_overflows() {
    let doc = laid_out("<style>body{margin:0}.g{display:grid;overflow-y:auto;width:100px;height:50px}</style>\
        <div class=g><div id=tall style='height:100px'></div></div>\
        <div class=g><div id=short style='height:20px'></div></div>");
    assert_eq!(by_id(&doc, "tall").layout.border_rect.w, 90.0);
    assert_eq!(by_id(&doc, "short").layout.border_rect.w, 100.0);
}

/// In a vertical writing mode the horizontal scrollbar crosses the inline
/// axis (CSS 2.1 §11.1.1, css-overflow-3 §3): an `overflow-x: scroll` box
/// lays its children out in the height above the bar, its scrollport and
/// `clientHeight` stop there, and an auto height grows by the bar (WPT
/// css-overflow `scrollbar-gutter-vertical-lr-002` reference, whose
/// `inline-size: 100%` content is the container's height less the bar).
#[test]
fn vertical_scrollers_lay_children_out_above_the_horizontal_bar() {
    let doc = laid_out("<style>body{margin:0}.v{writing-mode:vertical-lr;overflow-x:scroll;float:left}\
        .k{width:30px}</style>\
        <div class=v id=fixed style='height:100px;width:100px'><div class=k id=fk></div><div class=k id=pk style='height:100%'></div></div>\
        <div class=v id=auto style='width:100px'><div class=k id=ak style='height:40px'></div></div>");
    let fixed = by_id(&doc, "fixed");
    assert_eq!(by_id(&doc, "fk").layout.border_rect.h, 90.0, "a stretched child stops above the bar");
    assert_eq!(by_id(&doc, "pk").layout.border_rect.h, 90.0, "100% resolves against the height above the bar");
    assert_eq!(doc.client_height(fixed.node_id), 90.0);
    assert_eq!(fixed.horizontal_scrollbar_height(), 10.0);
    assert_eq!(by_id(&doc, "auto").layout.border_rect.h, 50.0, "an auto height holds the 40px child and the bar");
}

/// css-overflow-3 §scrollbar-gutter: the property controls the gutters at
/// the inline-start and inline-end edges, which in a vertical writing mode
/// are the top and bottom, not the left and right (WPT css-overflow
/// `scrollbar-gutter-vertical-lr-002`: its reference fakes the gutters
/// with `padding-inline-start/end`). The bar itself stays at the bottom.
#[test]
fn vertical_stable_gutters_sit_on_the_inline_axis() {
    let doc = laid_out("<style>body{margin:0}.v{writing-mode:vertical-lr;overflow-x:hidden;height:100px;\
        width:100px;float:left;scrollbar-gutter:stable}.k{width:30px}</style>\
        <div class=v id=s><div class=k id=sk></div></div>\
        <div class=v id=b style='scrollbar-gutter:stable both-edges'><div class=k id=bk></div></div>");
    let (s, b) = (by_id(&doc, "s"), by_id(&doc, "b"));
    assert_eq!(s.scrollbar_gutter_widths(), (0.0, 0.0), "no physical left/right gutter");
    let sk = by_id(&doc, "sk").layout.border_rect;
    assert_eq!((sk.y - s.layout.content_rect.y, sk.h), (0.0, 90.0));
    let bk = by_id(&doc, "bk").layout.border_rect;
    assert_eq!((bk.y - b.layout.content_rect.y, bk.h), (10.0, 80.0));
    assert_eq!(doc.client_height(s.node_id), 90.0);
    assert_eq!(b.scrollport_rect().h, 80.0);
}
