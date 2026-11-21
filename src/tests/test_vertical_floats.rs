//! Floats and absolute positioning in vertical writing modes: line-relative
//! `left`/`right` along the inline axis, block-start stacking and `clear`
//! along the block axis, and static positions on the physical block axis.
//! Expected offsets are Chrome 154's, relative to the container's border box.

use crate::{Document, WebCore};

fn node<'a>(doc: &'a Document, id: &str) -> &'a WebCore {
    crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap()
}

/// Each float's (x, y) relative to the container `#c`.
fn float_offsets(container_style: &str, floats: &[&str]) -> Vec<(f32, f32)> {
    let children: String = floats.iter().enumerate()
        .map(|(index, style)| format!("<div id=f{index} class=f style=\"{style}\"></div>"))
        .collect();
    let doc = super::harness::parse_and_layout(&format!(r#"<!doctype html><style>
        body{{margin:0}}#c{{width:200px;height:150px;margin:10px}}
        .f{{width:30px;height:20px}}
        </style><div id=c style="{container_style}">{children}</div>"#), 1280.0);
    let origin = node(&doc, "c").layout.border_rect;
    (0..floats.len()).map(|index| {
        let rect = node(&doc, &format!("f{index}")).layout.border_rect;
        (rect.x - origin.x, rect.y - origin.y)
    }).collect()
}

fn assert_offsets(actual: &[(f32, f32)], expected: &[(f32, f32)], case: &str) {
    for (index, (a, e)) in actual.iter().zip(expected).enumerate() {
        assert!((a.0 - e.0).abs() < 0.5 && (a.1 - e.1).abs() < 0.5,
            "{case}: float {index} at {a:?}, expected {e:?}");
    }
}

#[test]
fn vertical_floats_take_line_relative_sides_at_block_start() {
    for (mode, expected) in [
        ("vertical-rl", [(170.0, 0.0), (170.0, 130.0)]),
        ("sideways-rl", [(170.0, 0.0), (170.0, 130.0)]),
        ("vertical-lr", [(0.0, 0.0), (0.0, 130.0)]),
        // Line-left is the bottom edge in sideways-lr.
        ("sideways-lr", [(0.0, 130.0), (0.0, 0.0)]),
    ] {
        let actual = float_offsets(&format!("writing-mode:{mode}"), &["float:left", "float:right"]);
        assert_offsets(&actual, &expected, mode);
    }
}

#[test]
fn vertical_floats_stack_inline_and_clear_along_the_block_axis() {
    let actual = float_offsets("writing-mode:vertical-rl",
        &["float:left", "float:left", "float:left;clear:left"]);
    assert_offsets(&actual, &[(170.0, 0.0), (170.0, 20.0), (140.0, 0.0)], "vertical-rl clear");
}

#[test]
fn vertical_in_flow_block_ignores_float_and_clears_past_it() {
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>
        body{margin:0}#c{width:200px;height:150px;writing-mode:vertical-rl}
        .f{float:left;width:30px;height:20px}.b{width:10px;height:10px}
        </style><div id=c><div class=f></div><div id=a class=b></div>
        <div id=b class=b style="clear:left"></div></div>"#, 1280.0);
    let origin = node(&doc, "c").layout.border_rect;
    let a = node(&doc, "a").layout.border_rect;
    let b = node(&doc, "b").layout.border_rect;
    // In-flow blocks overlap the float; clearance moves the next one past it.
    assert!((a.x - origin.x - 190.0).abs() < 0.5 && (a.y - origin.y).abs() < 0.5, "{a:?}");
    assert!((b.x - origin.x - 160.0).abs() < 0.5 && (b.y - origin.y).abs() < 0.5, "{b:?}");
}

#[test]
fn vertical_logical_floats_follow_the_containing_block_direction() {
    let actual = float_offsets("writing-mode:vertical-rl;direction:rtl",
        &["float:inline-start", "float:inline-end"]);
    assert_offsets(&actual, &[(170.0, 130.0), (170.0, 0.0)], "vertical-rl rtl");
    // The float's own direction does not pick the side.
    let actual = float_offsets("direction:rtl", &["float:inline-start;direction:ltr"]);
    assert_offsets(&actual, &[(170.0, 0.0)], "horizontal rtl container");
}

#[test]
fn vertical_auto_width_formatting_root_contains_its_floats() {
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>
        body{margin:0}#c{height:150px;writing-mode:vertical-rl;display:flow-root}
        #d{writing-mode:vertical-rl;display:flow-root}
        .f{float:left;width:30px;height:20px}
        </style><div id=c><div class=f></div><div class=f style="clear:left"></div></div>
        <div id=d><div class=f></div><div class=f style="float:right"></div></div>"#, 1280.0);
    let c = node(&doc, "c").layout.border_rect;
    assert!((c.w - 60.0).abs() < 0.5 && (c.h - 150.0).abs() < 0.5, "{c:?}");
    // An auto inline size fits the floats set side by side.
    let d = node(&doc, "d").layout.border_rect;
    assert!((d.w - 30.0).abs() < 0.5 && (d.h - 40.0).abs() < 0.5, "{d:?}");
}

/// The absolutely positioned `#a` relative to its vertical containing block.
fn absolute_offset(container_style: &str, absolute_style: &str) -> (f32, f32, f32, f32) {
    let doc = super::harness::parse_and_layout(&format!(r#"<!doctype html><style>
        body{{margin:0}}#c{{position:relative;width:200px;height:150px}}
        #a{{position:absolute;width:30px;height:20px}}.b{{width:10px;height:10px}}
        </style><div id=c style="{container_style}"><div class=b></div>
        <div id=a style="{absolute_style}"></div></div>"#), 1280.0);
    let origin = node(&doc, "c").layout.border_rect;
    let rect = node(&doc, "a").layout.border_rect;
    (rect.x - origin.x, rect.y - origin.y, rect.w, rect.h)
}

#[test]
fn vertical_absolute_static_position_follows_the_block_axis() {
    for (container, expected) in [
        ("writing-mode:vertical-rl", (160.0, 0.0)),
        ("writing-mode:vertical-lr", (10.0, 0.0)),
        ("writing-mode:vertical-rl;direction:rtl", (160.0, 130.0)),
        // Inline-start is the bottom edge in sideways-lr.
        ("writing-mode:sideways-lr", (10.0, 130.0)),
    ] {
        let (x, y, ..) = absolute_offset(container, "");
        assert!((x - expected.0).abs() < 0.5 && (y - expected.1).abs() < 0.5,
            "{container}: ({x}, {y}), expected {expected:?}");
    }
}

#[test]
fn vertical_absolute_static_position_skips_hidden_absolute_siblings() {
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>
        body{margin:0}#c{position:relative;width:200px;height:150px;writing-mode:vertical-rl}
        #a{position:absolute;width:30px;height:20px}.b{width:10px;height:10px}
        </style><div id=c><div style="position:absolute;display:none"></div><div class=b></div>
        <div id=a></div></div>"#, 1280.0);
    let origin = node(&doc, "c").layout.border_rect;
    let rect = node(&doc, "a").layout.border_rect;
    assert!((rect.x - origin.x - 160.0).abs() < 0.5 && (rect.y - origin.y).abs() < 0.5, "{rect:?}");
}

#[test]
fn vertical_absolute_logical_insets_map_to_physical_sides() {
    let (x, y, ..) = absolute_offset("writing-mode:vertical-rl",
        "inset-inline-start:5px;inset-block-start:7px");
    assert!((x - 163.0).abs() < 0.5 && (y - 5.0).abs() < 0.5, "({x}, {y})");
    let (x, y, w, h) = absolute_offset("writing-mode:vertical-rl",
        "width:auto;height:auto;left:10px;right:20px;top:5px;bottom:15px");
    assert!((x - 10.0).abs() < 0.5 && (y - 5.0).abs() < 0.5
        && (w - 170.0).abs() < 0.5 && (h - 130.0).abs() < 0.5, "({x}, {y}, {w}, {h})");
}

#[test]
fn vertical_overconstrained_insets_drop_the_containing_block_end_sides() {
    let all = "left:10px;right:10px;top:10px;bottom:10px";
    for (container, expected) in [
        ("writing-mode:vertical-rl", (160.0, 10.0)),
        ("writing-mode:vertical-lr", (10.0, 10.0)),
        ("writing-mode:vertical-rl;direction:rtl", (160.0, 120.0)),
        ("writing-mode:sideways-lr", (10.0, 120.0)),
    ] {
        let (x, y, ..) = absolute_offset(container, all);
        assert!((x - expected.0).abs() < 0.5 && (y - expected.1).abs() < 0.5,
            "{container}: ({x}, {y}), expected {expected:?}");
    }
    // The containing block's writing mode decides, not the box's own.
    let (x, y, ..) = absolute_offset("writing-mode:vertical-rl", &format!("{all};writing-mode:horizontal-tb"));
    assert!((x - 160.0).abs() < 0.5 && (y - 10.0).abs() < 0.5, "({x}, {y})");
    let (x, y, ..) = absolute_offset("", &format!("{all};writing-mode:vertical-rl"));
    assert!((x - 10.0).abs() < 0.5 && (y - 10.0).abs() < 0.5, "({x}, {y})");
}

/// `#b` relative to a 200x150 vertical-rl container after a 30x20 left float.
fn beside_float(container_style: &str, floats: &str, style: &str) -> (f32, f32, f32, f32) {
    let doc = super::harness::parse_and_layout(&format!(r#"<!doctype html><style>
        body{{margin:0}}#c{{width:200px;height:150px;writing-mode:vertical-rl}}
        .f{{float:left;width:30px;height:20px}}.r{{float:right;width:30px;height:20px}}
        </style><div id=c style="{container_style}">{floats}<div id=b style="{style}"></div></div>"#), 1280.0);
    let origin = node(&doc, "c").layout.border_rect;
    let rect = node(&doc, "b").layout.border_rect;
    (rect.x - origin.x, rect.y - origin.y, rect.w, rect.h)
}

fn assert_rect(actual: (f32, f32, f32, f32), expected: (f32, f32, f32, f32), case: &str) {
    assert!((actual.0 - expected.0).abs() < 0.5 && (actual.1 - expected.1).abs() < 0.5
        && (actual.2 - expected.2).abs() < 0.5 && (actual.3 - expected.3).abs() < 0.5,
        "{case}: {actual:?}, expected {expected:?}");
}

#[test]
fn vertical_formatting_roots_avoid_floats_along_the_inline_axis() {
    let left = "<div class=f></div>";
    assert_rect(beside_float("", left, "display:flow-root;width:10px"), (190.0, 20.0, 10.0, 130.0), "auto height");
    assert_rect(beside_float("", left, "display:flow-root;width:10px;height:140px"),
        (160.0, 0.0, 10.0, 140.0), "too tall moves past the float");
    assert_rect(beside_float("", "<div class=f></div><div class=r></div>", "overflow:hidden;width:50px"),
        (150.0, 20.0, 50.0, 110.0), "between floats");
    assert_rect(beside_float("", left, "writing-mode:horizontal-tb;width:50px;height:30px"),
        (150.0, 20.0, 50.0, 30.0), "orthogonal box");
    // The margin may overlap the float; the border box may not.
    assert_rect(beside_float("", left, "display:flow-root;width:10px;margin-top:5px"),
        (190.0, 20.0, 10.0, 130.0), "inline-start margin");
}

#[test]
fn vertical_lines_shorten_beside_floats() {
    // CSS 2.1 §9.5: line boxes beside a float shorten along the inline axis.
    // Chrome 154: the first three 20px columns (x=278, 258, 238) start at
    // y=60 below the 50x60 float; the fourth (x=218) passes it.
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>
        body{margin:0}#c{width:300px;height:200px;writing-mode:vertical-rl;font:20px/20px monospace}
        #f{float:left;width:50px;height:60px}p{margin:0}</style>
        <div id=c><div id=f></div><p id=p>ああああああああああああああああああああああああ</p></div>"#, 1280.0);
    let p = crate::dom::query_selector(&doc.root, "#p").unwrap();
    // Line boxes are stored in the flow's logical axes: x along the inline
    // axis from line-left, y along the block axis from block-start.
    let lines: Vec<_> = p.layout.line_cache.iter()
        .map(|line| (line.x, line.y, line.width)).collect();
    assert_eq!(lines, [(60.0, 0.0, 140.0), (60.0, 20.0, 140.0), (60.0, 40.0, 140.0), (0.0, 60.0, 60.0)]);
}

/// CSS 2.1 §9.5: a float inside a block child that does not establish a
/// formatting context is in its parent's flow, so a later flow-root sibling
/// is placed beside it. Chrome 155 (`wm5/fesc.html`, `fesc_lr.html`): the
/// float is 50x60 at the block-start, so the 30px flow-root starts 60px down
/// and is 140px tall; a cleared sibling follows the float.
#[test]
fn floats_escape_nested_non_formatting_context_vertical_blocks() {
    for (mode, expected) in [("vertical-rl", [(250.0, 60.0, 30.0, 140.0), (240.0, 0.0, 10.0, 200.0)]),
        ("vertical-lr", [(20.0, 60.0, 30.0, 140.0), (50.0, 0.0, 10.0, 200.0)])]
    {
        let doc = super::harness::parse_and_layout(&format!(r#"<!doctype html><style>
            body{{margin:0;font:20px/20px monospace}}#c{{writing-mode:{mode};height:200px;width:300px}}</style>
            <div id=c><div id=n1><div id=fl style="float:left;width:50px;height:60px"></div></div>
            <div id=n2 style="width:20px">abc</div><div id=n3 style="display:flow-root;width:30px">x</div>
            <div id=n4 style="clear:both;width:10px"></div></div>"#), 1280.0);
        for (id, (x, y, w, h)) in ["n3", "n4"].iter().zip(expected) {
            let r = node(&doc, id).layout.border_rect;
            assert_eq!((r.x, r.y, r.w, r.h), (x, y, w, h), "{mode} {id}");
        }
    }
}

/// A vertical float holding text formats it in vertical columns and takes
/// their block size as its width (Chrome 155 `wm6/fl.html`, 50px Ahem: a
/// `float:right` "R" in a 100x100 vertical-rl box is 50x50 at 50,50; it was
/// formatted horizontally and stretched across the box).
#[test]
fn vertical_floats_with_text_shrink_to_their_columns() {
    let mut doc = crate::html::parse_html("<!doctype html><style>body{margin:0}\
        #w{writing-mode:vertical-rl;height:100px;width:300px;font:20px/1 monospace}\
        #r{float:right}</style><div id=w><div id=r>R</div></div>");
    crate::layout::LayoutEngine::new().layout(&mut doc, 800.0);
    let id = doc.get_element_by_id("r").unwrap();
    let r = doc.get_node(id).unwrap().layout.border_rect;
    assert_eq!(r.w, 20.0, "{r:?}");
    assert_eq!(r.right(), 300.0, "block-start (right) edge: {r:?}");
    assert!((r.bottom() - 100.0).abs() < 0.01, "line-right (bottom) edge: {r:?}");
    assert!(r.h < 20.0, "shrink-to-fit inline size: {r:?}");
}

/// An orthogonal (horizontal) float in a vertical flow keeps its physical
/// scrollable overflow: its slot in the logical pass turns, and so do its
/// scroll extents, so the flow's inline-axis extent does not read the
/// float's physical width past its inline position (WPT css-writing-modes
/// `float-rgt-orthog-htb-in-v{lr,rl}-003`: a 240px-wide "HTB floated
/// right" at line-right of a 300px-tall vertical box overflows nothing, and
/// the document shows no scrollbar).
#[test]
fn an_orthogonal_float_at_line_right_adds_no_inline_overflow_to_a_vertical_flow() {
    for mode in ["vertical-lr", "vertical-rl", "sideways-lr", "sideways-rl"] {
        let mut doc = super::harness::parse_and_layout(&format!(r#"<!doctype html><style>
            body{{margin:0;font:32px/1.25 sans-serif}}
            #c{{writing-mode:{mode};height:300px;border:8px solid orange;overflow:auto;scrollbar-width:none}}
            #f{{writing-mode:horizontal-tb;float:right;background:blue}}
            </style><div id=c>VLR parent<div id=f>HTB floated right</div></div>"#), 800.0);
        let id = doc.get_element_by_id("c").unwrap();
        let float = node(&doc, "f").layout.border_rect;
        let container = node(&doc, "c").layout.content_rect;
        assert!(float.w > 150.0 && float.h < 50.0, "{mode}: the float is a horizontal box: {float:?}");
        assert!(float.bottom() <= container.bottom() + 0.5 && float.y >= container.y - 0.5,
            "{mode}: the float sits inside the inline extent: {float:?} in {container:?}");
        let (width, height) = (doc.element_scroll_width(id), doc.element_scroll_height(id));
        assert!((height - container.h).abs() < 0.5,
            "{mode}: scroll height {height}, expected the 300px inline size");
        assert!(width <= container.w.max(float.w) + 0.5, "{mode}: scroll width {width} for a {} wide box", container.w);
    }
}
