// css-overflow-4 §3.2 per-side `overflow-clip-margin-*` longhands and the
// `overflow-clip-margin-inline`/`-block` shorthands. Chrome 154 supports none
// of these (CSS.supports is false for every longhand), so the expectations
// follow the specification: each side has its own `<visual-box> || <length>`,
// the flow-relative sides map through the element's final writing mode, and
// a shorthand serializes only when its sides agree.

use crate::html::parse_html;
use crate::layout::LayoutEngine;
use crate::renderer::display_list::PaintCmd;
use crate::types::*;

fn laid_out(html: &str) -> Document {
    let mut doc = parse_html(html);
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 600.0);
    doc
}

fn clip_rect(doc: &Document, id: &str) -> Rect {
    let id = doc.get_element_by_id(id).unwrap();
    let node = doc.get_box_by_id(id).unwrap();
    crate::css::overflow_clip_rect_for_node(node, 0.0, 0.0, 16.0, 16.0)
}

const BOX: &str = "position:absolute;left:0;top:0;width:100px;height:100px;padding:10px;\
    border:10px solid;overflow:clip";

#[test]
fn per_side_clip_margins_parse_and_reject_like_the_shorthand() {
    let longhands = ["top", "right", "bottom", "left", "block-start", "block-end", "inline-start",
        "inline-end", "inline", "block"];
    for side in longhands {
        let property = format!("overflow-clip-margin-{side}");
        for value in ["10px", "content-box", "border-box 5px", "5px padding-box", "0", "-4px"] {
            assert!(crate::css::parser::declaration_is_valid(&property, value), "{property}: {value}");
        }
        for value in ["10%", "1px 2px", "content-box border-box", "margin-box", "10", "auto"] {
            assert!(!crate::css::parser::declaration_is_valid(&property, value), "{property}: {value}");
        }
    }
}

#[test]
fn physical_sides_clip_from_their_own_box_and_offset() {
    // Border box 0..140, padding box 10..130, content box 20..120.
    let doc = laid_out(&format!("<div id=a style=\"{BOX};overflow-clip-margin:5px;\
        overflow-clip-margin-left:content-box;overflow-clip-margin-bottom:border-box 2px\"></div>"));
    assert_eq!(clip_rect(&doc, "a"), Rect::new(20.0, 5.0, 115.0, 137.0));
    let a = doc.get_element_by_id("a").unwrap();
    let read = |property: &str| doc.computed_style_property_current(a, property);
    assert_eq!(read("overflow-clip-margin-top"), "5px");
    assert_eq!(read("overflow-clip-margin-right"), "5px");
    assert_eq!(read("overflow-clip-margin-bottom"), "border-box 2px");
    assert_eq!(read("overflow-clip-margin-left"), "content-box");
    // Differing sides cannot be represented by the shorthand.
    assert_eq!(read("overflow-clip-margin"), "");
    assert_eq!(read("overflow-clip-margin-block"), "");
    // A later shorthand resets every side.
    let doc = laid_out(&format!("<div id=a style=\"{BOX};overflow-clip-margin-left:content-box;\
        overflow-clip-margin:4px\"></div>"));
    assert_eq!(clip_rect(&doc, "a"), Rect::new(6.0, 6.0, 128.0, 128.0));
    let a = doc.get_element_by_id("a").unwrap();
    assert_eq!(doc.computed_style_property_current(a, "overflow-clip-margin"), "4px");
    assert_eq!(doc.computed_style_property_current(a, "overflow-clip-margin-left"), "4px");
}

#[test]
fn flow_relative_sides_map_through_the_final_writing_mode() {
    // inline-start is the right side in rtl even when `direction` is declared
    // after the logical side; block-end is the left side in vertical-rl.
    let doc = laid_out(&format!("<div id=r style=\"{BOX};overflow-clip-margin-inline-start:8px;\
        direction:rtl\"></div><div id=v style=\"{BOX};overflow-clip-margin-block-end:6px;\
        writing-mode:vertical-rl\"></div>"));
    assert_eq!(clip_rect(&doc, "r"), Rect::new(10.0, 10.0, 128.0, 120.0));
    assert_eq!(clip_rect(&doc, "v"), Rect::new(4.0, 10.0, 126.0, 120.0));
    let r = doc.get_element_by_id("r").unwrap();
    assert_eq!(doc.computed_style_property_current(r, "overflow-clip-margin-right"), "8px");
    assert_eq!(doc.computed_style_property_current(r, "overflow-clip-margin-inline-start"), "8px");
    assert_eq!(doc.computed_style_property_current(r, "overflow-clip-margin-inline-end"), "0px");
    // Declaration order decides between a logical side and its physical
    // equivalent, whatever the writing mode.
    let doc = laid_out(&format!("<div id=a style=\"{BOX};overflow-clip-margin-inline-start:8px;\
        overflow-clip-margin-left:2px\"></div><div id=b style=\"{BOX};overflow-clip-margin-left:2px;\
        overflow-clip-margin-inline-start:8px\"></div><div id=c style=\"{BOX};\
        overflow-clip-margin-inline-start:8px;overflow-clip-margin:1px\"></div>"));
    assert_eq!(clip_rect(&doc, "a"), Rect::new(8.0, 10.0, 122.0, 120.0));
    assert_eq!(clip_rect(&doc, "b"), Rect::new(2.0, 10.0, 128.0, 120.0));
    assert_eq!(clip_rect(&doc, "c"), Rect::new(9.0, 9.0, 122.0, 122.0));
    // The axis shorthands set both sides of their axis and serialize them.
    let doc = laid_out(&format!("<div id=a style=\"{BOX};overflow-clip-margin-block:content-box 3px\"></div>"));
    assert_eq!(clip_rect(&doc, "a"), Rect::new(10.0, 17.0, 120.0, 106.0));
    let a = doc.get_element_by_id("a").unwrap();
    assert_eq!(doc.computed_style_property_current(a, "overflow-clip-margin-block"), "content-box 3px");
    assert_eq!(doc.computed_style_property_current(a, "overflow-clip-margin-inline"), "0px");
    assert_eq!(doc.computed_style_property_current(a, "overflow-clip-margin"), "");
}

#[test]
fn clip_margin_sides_inherit_reset_and_respect_scroll_containers() {
    let doc = laid_out(&format!("<div id=p style=\"overflow-clip-margin-top:7px;\
        overflow-clip-margin-inline-end:content-box\"><div id=c style=\"{BOX};\
        overflow-clip-margin-top:inherit;overflow-clip-margin-inline-end:inherit\"></div>\
        <div id=i style=\"{BOX};overflow-clip-margin:3px;overflow-clip-margin-top:initial\"></div></div>"));
    assert_eq!(clip_rect(&doc, "c"), Rect::new(10.0, 3.0, 110.0, 127.0));
    assert_eq!(clip_rect(&doc, "i"), Rect::new(7.0, 10.0, 126.0, 123.0));
    // Scroll containers may shrink a side's clip edge but never expand it
    // past the padding edge; a border-box side keeps the padding edge.
    let doc = laid_out(&format!("<div id=s style=\"{BOX};overflow:hidden;overflow-clip-margin-left:content-box;\
        overflow-clip-margin-right:20px;overflow-clip-margin-top:border-box -5px\"></div>"));
    assert_eq!(clip_rect(&doc, "s"), Rect::new(20.0, 10.0, 110.0, 120.0));
}

#[test]
fn per_side_clip_margin_reaches_the_painted_clip() {
    let doc = laid_out("<style>body{margin:0}</style><div style=\"width:40px;height:40px;overflow:clip;\
        overflow-clip-margin-right:20px\"><div style=\"width:100px;height:100px;background:rgb(0,128,0)\"></div></div>");
    let mut pixmap = tiny_skia::Pixmap::new(120, 120).unwrap();
    let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 120.0, 120.0);
    crate::renderer::display_list_replay::replay(&list, &mut pixmap, 1.0);
    let green = |x: u32, y: u32| pixmap.pixel(x, y).unwrap().green() > 100;
    assert!(green(55, 20), "the right side extends 20px");
    assert!(!green(65, 20), "and no further");
    assert!(!green(20, 45), "the bottom side keeps the padding edge");
}

#[test]
fn inline_style_clip_margin_declarations_round_trip() {
    // The CSSOM keeps each clip-margin declaration as authored (the axis
    // shorthands are not expanded into longhands there); the cascade still
    // reads them.
    let mut doc = laid_out(&format!("<div id=a style=\"{BOX}\"></div>"));
    let a = doc.get_element_by_id("a").unwrap();
    for (property, value) in [("overflow-clip-margin", "content-box 5px"),
        ("overflow-clip-margin-inline", "border-box 2px"), ("overflow-clip-margin-top", "3px")] {
        doc.set_style_property(a, property, value);
        assert_eq!(doc.get_style_property(a, property).as_deref(), Some(value), "{property}");
    }
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 600.0);
    // Top 10-3, left/right border box +2, bottom content box +5.
    assert_eq!(clip_rect(&doc, "a"), Rect::new(-2.0, 7.0, 144.0, 118.0));
}

/// css-overflow-3 §2.2 as Chrome 156 applies it: a scroll container's
/// scrollable overflow reaches the end of its in-flow content, so a 200px
/// child shifted up by `top: -150px` still gives `scrollHeight` 200, while a
/// box with visible overflow is only the union of its own box and its
/// children's actual rects, so the same child inside a 100px visible
/// wrapper (or a `translateY(-150px)` child) leaves a 100px scroller at
/// 100. A 20000px `top: -10000px` block in a 15000px body makes a 15016px
/// document, as in the WPT `overflow-clip-margin-007/-012` references.
#[test]
fn visible_overflow_boxes_count_shifted_children_where_they_end_up() {
    let doc = laid_out(r#"<style>.s{height:100px;width:100px;overflow:auto}.w{height:100px}</style>
        <div id=a class=s><div style="height:200px;position:relative;top:-150px"></div></div>
        <div id=b class=s><div class=w><div style="height:200px;position:relative;top:-150px"></div></div></div>
        <div id=c class=s><div class=w><div style="height:200px;transform:translateY(-150px)"></div></div></div>
        <div id=d class=s><div class=w><div style="height:200px;position:relative;top:-30px"></div></div></div>
        <div id=e class=s><div style="height:60px"><div style="height:200px"></div></div></div>"#);
    let height = |name: &str| doc.element_scroll_height(doc.get_element_by_id(name).unwrap());
    assert_eq!(height("a"), 200.0, "a scroller keeps its in-flow footprint");
    assert_eq!(height("b"), 100.0, "a visible wrapper counts the shifted rect only");
    assert_eq!(height("c"), 100.0, "a visible wrapper counts the transformed rect only");
    assert_eq!(height("d"), 170.0, "a shift that still overflows counts");
    assert_eq!(height("e"), 200.0, "an unshifted overflowing child still counts");

    let doc = laid_out(r#"<style>body{height:15000px}
        .big{width:10px;height:20000px;position:relative;top:-10000px}</style><div class=big></div>"#);
    assert_eq!(Document::scroll_height(&doc.root), 15016.0);
}

#[test]
fn clipped_children_scroll_their_parent_up_to_the_clip_edge() {
    // css-overflow-4 §3.2 (WPT `overflow-clip-margin-002`): an `overflow:
    // clip` box's contents reach an ancestor scroller's scrollable overflow
    // only up to its overflow clip edge, so the clip margin decides whether
    // the scroller shows bars; a clipped axis still stops at the border box.
    let doc = laid_out(r#"<style>.s{overflow:auto;width:100px;height:100px}
        .p{width:100px;height:100px;overflow:clip;overflow-clip-margin:10px}
        .c{width:200px;height:200px;position:relative;top:-50px;left:-50px}</style>
        <div id=a class=s><div class=p><div class=c></div></div></div>
        <div id=b class=s><div class=p style="overflow-clip-margin:100px"><div class=c></div></div></div>
        <div id=c class=s><div class=p></div></div>
        <div id=d class=s><div class=p style="overflow:clip visible;overflow-clip-margin:0"><div class=c></div></div></div>"#);
    let size = |name: &str| {
        let id = doc.get_element_by_id(name).unwrap();
        (doc.element_scroll_width(id), doc.element_scroll_height(id))
    };
    assert_eq!(size("a"), (110.0, 110.0), "a 10px clip margin overflows by 10px");
    assert_eq!(size("b"), (150.0, 150.0), "a 100px clip margin lets the child's own edge count");
    assert_eq!(size("c"), (100.0, 100.0), "an empty clipped box adds nothing");
    assert_eq!(size("d"), (100.0, 150.0), "a clipped x axis stops at the border box, the visible y axis does not");
}

#[test]
fn scroller_contents_are_clipped_to_the_scrollport_under_split_paint_phases() {
    // A later sibling float splits the body's paint into block-background
    // and foreground passes: the scroller's bars go in the first, its own
    // float in the second, so the contents clip excludes the bar areas
    // (WPT css-contain `contain-layout-overflow-002` reference).
    let doc = laid_out(r#"<style>body{margin:0}.s{overflow:auto;width:100px;height:100px}
        .f{float:left;width:200px;height:200px;background:green}</style>
        <div id=s class=s><div class=f></div></div><div style="float:left;width:95px;height:95px"></div>"#);
    let id = doc.get_element_by_id("s").unwrap();
    let node = doc.get_box_by_id(id).unwrap();
    let port = node.scrollport_rect();
    assert!(port.w < 100.0 && port.h < 100.0, "both bars take space: {port:?}");
    let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 800.0, 600.0);
    let clips: Vec<Rect> = list.commands.iter().filter_map(|cmd| match cmd {
        PaintCmd::PushClip { rect, .. } => Some(*rect),
        _ => None,
    }).collect();
    let fits = |clip: &Rect| (clip.x - port.x).abs() < 0.51 && (clip.y - port.y).abs() < 0.51
        && (clip.w - port.w).abs() < 0.51 && (clip.h - port.h).abs() < 0.51;
    assert!(clips.iter().any(fits), "a scrollport clip {port:?} among {clips:?}");
    // The green float's fill is recorded after that clip and before its pop.
    let mut depth_at_fill = None;
    let mut inside = 0;
    for cmd in &list.commands {
        match cmd {
            PaintCmd::PushClip { rect, .. } if fits(rect) => inside += 1,
            PaintCmd::PopClip if inside > 0 => inside -= 1,
            PaintCmd::FillRect { rect, color, .. } | PaintCmd::BackgroundColor { rect, color, .. }
                if rect.w >= 199.0 && color.g > 0 && color.r == 0 => {
                depth_at_fill = Some(inside);
            }
            _ => {}
        }
    }
    assert_eq!(depth_at_fill, Some(1), "the float paints inside the scrollport clip");
}
