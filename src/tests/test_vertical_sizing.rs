//! Percentage resolution against vertical containing blocks. Expected
//! values are Chrome 154's.

use crate::{Document, WebCore};

fn node<'a>(doc: &'a Document, id: &str) -> &'a WebCore {
    crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap()
}

/// `#a`'s border box relative to the 400x100 container `#c`.
fn child(container_style: &str, child_style: &str) -> (f32, f32, f32, f32) {
    let doc = super::harness::parse_and_layout(&format!(r#"<!doctype html><style>
        body{{margin:0}}#c{{width:400px;height:100px;display:flow-root}}
        </style><div id=c style="{container_style}"><div id=a style="{child_style}"></div></div>"#), 1280.0);
    let origin = node(&doc, "c").layout.border_rect;
    let rect = node(&doc, "a").layout.border_rect;
    (rect.x - origin.x, rect.y - origin.y, rect.w, rect.h)
}

fn assert_rect(actual: (f32, f32, f32, f32), expected: (f32, f32, f32, f32), case: &str) {
    assert!((actual.0 - expected.0).abs() < 0.5 && (actual.1 - expected.1).abs() < 0.5
        && (actual.2 - expected.2).abs() < 0.5 && (actual.3 - expected.3).abs() < 0.5,
        "{case}: {actual:?}, expected {expected:?}");
}

#[test]
fn vertical_percentage_edges_resolve_against_the_inline_size() {
    // css-box-4 §3/§4: percentage margins and padding refer to the
    // containing block's inline size, its physical height here.
    let edges = "width:20px;height:20px;padding-left:10%;margin-top:10%";
    assert_rect(child("writing-mode:vertical-rl", edges), (370.0, 10.0, 30.0, 20.0), "vertical child");
    assert_rect(child("writing-mode:vertical-rl", &format!("{edges};writing-mode:horizontal-tb")),
        (370.0, 10.0, 30.0, 20.0), "orthogonal child");
    // Width and height percentages stay physical.
    assert_rect(child("writing-mode:vertical-rl", "width:50%;height:50%"), (200.0, 0.0, 200.0, 50.0), "sizes");
    // A horizontal containing block: its width is the basis.
    assert_rect(child("", &format!("{edges};writing-mode:vertical-rl")), (0.0, 40.0, 60.0, 20.0), "horizontal parent");
}

#[test]
fn vertical_absolute_percentage_edges_resolve_against_the_inline_size() {
    // Chrome 154: inside a 400x100 vertical-rl containing block, 10% is 10px.
    assert_rect(child("writing-mode:vertical-rl;position:relative",
        "position:absolute;top:0;right:0;width:20px;height:20px;padding-left:10%;margin-top:10%"),
        (370.0, 10.0, 30.0, 20.0), "absolute child");
}

#[test]
fn vertical_float_percentage_edges_resolve_against_the_inline_size() {
    assert_rect(child("writing-mode:vertical-rl", "float:left;width:20px;height:20px;padding-left:10%"),
        (370.0, 0.0, 30.0, 20.0), "float");
}

/// Scroll offsets and the child's offset from its scroller after
/// `scrollLeft`/`scrollTop` are set to `set` (Chrome 154 probe `ov1`).
fn scrolled(mode: &str, child_style: &str, set: (f32, f32)) -> ((f32, f32), (f32, f32), (f32, f32)) {
    let mut doc = super::harness::parse_and_layout(&format!(r#"<!doctype html><style>
        body{{margin:0}}#c{{width:200px;height:100px;overflow:auto;scrollbar-width:none}}
        </style><div id=c style="{mode}"><div id=a style="{child_style}"></div></div>"#), 1280.0);
    let id = doc.get_element_by_id("c").unwrap();
    let origin = node(&doc, "c").layout.border_rect;
    let rect = node(&doc, "a").layout.border_rect;
    let extent = (doc.element_scroll_width(id), doc.element_scroll_height(id));
    doc.element_scroll_to(id, set.0, set.1);
    (extent, (rect.x - origin.x, rect.y - origin.y), (doc.element_scroll_left(id), doc.element_scroll_top(id)))
}

#[test]
fn vertical_rl_scrollers_overflow_left_with_negative_scroll_left() {
    // css-overflow-3 §2.2: the scroll origin is the block-start (right) edge.
    let wide = "width:500px;height:50px";
    let (extent, offset, scroll) = scrolled("writing-mode:vertical-rl", wide, (-100.0, -50.0));
    assert_eq!(extent, (500.0, 100.0));
    assert_eq!(offset, (-300.0, 0.0));
    assert_eq!(scroll, (-100.0, 0.0));
    let (_, _, scroll) = scrolled("writing-mode:vertical-rl", wide, (100.0, 50.0));
    assert_eq!(scroll, (0.0, 0.0), "positive offsets clamp to the origin");
    let (_, _, scroll) = scrolled("writing-mode:vertical-rl", wide, (-1000.0, 0.0));
    assert_eq!(scroll, (-300.0, 0.0));
    // vertical-lr keeps the left origin.
    let (extent, offset, scroll) = scrolled("writing-mode:vertical-lr", wide, (100.0, 50.0));
    assert_eq!((extent, offset, scroll), ((500.0, 100.0), (0.0, 0.0), (100.0, 0.0)));
}

#[test]
fn vertical_rtl_scrollers_overflow_upward_with_negative_scroll_top() {
    // The inline-start edge is the bottom in vertical rtl.
    let tall = "width:50px;height:300px";
    let (extent, offset, scroll) = scrolled("writing-mode:vertical-rl", tall, (-100.0, 50.0));
    assert_eq!((extent, offset, scroll), ((200.0, 300.0), (150.0, 0.0), (0.0, 50.0)));
    let (extent, offset, scroll) = scrolled("writing-mode:vertical-rl;direction:rtl", tall, (-100.0, -50.0));
    assert_eq!((extent, offset, scroll), ((200.0, 300.0), (150.0, -200.0), (0.0, -50.0)));
    let (_, _, scroll) = scrolled("writing-mode:vertical-rl;direction:rtl", tall, (0.0, 50.0));
    assert_eq!(scroll, (0.0, 0.0));
}

#[test]
fn vertical_auto_inline_size_is_the_percentage_basis_of_its_children() {
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>body{margin:0}</style>
        <div style="display:flow-root"><div id=c style="writing-mode:vertical-rl;float:left">
        <div id=a style="height:100px;width:20px;padding-top:10%;margin-left:10%"></div>
        <div id=b style="height:150px;width:20px"></div></div></div>
        <div style="display:flow-root"><div id=c2 style="writing-mode:vertical-rl;float:left">
        <div id=a2 style="height:100px;width:20px;padding-bottom:20%"></div></div></div>
        <div id=c3 style="writing-mode:vertical-rl;display:inline-block">
        <div id=a3 style="height:100px;width:20px;padding-bottom:20%"></div></div>"#, 1280.0);
    let rect = |id: &str| node(&doc, id).layout.border_rect;
    // Chrome 154: the 150px sibling sets the float's height, and 10% of it
    // is 15px of padding and of block-start margin.
    let (c, a) = (rect("c"), rect("a"));
    assert!((c.h - 150.0).abs() < 0.5 && (c.w - 55.0).abs() < 0.5, "container {c:?}");
    assert!((a.h - 115.0).abs() < 0.5 && (a.x - c.x - 35.0).abs() < 0.5, "child {a:?}");
    // A percentage contributes nothing: the parent is 100px tall and the
    // child's 20% padding (20px) overflows it.
    let (c2, a2) = (rect("c2"), rect("a2"));
    assert!((c2.h - 100.0).abs() < 0.5, "container {c2:?}");
    assert!((a2.h - 120.0).abs() < 0.5, "child {a2:?}");
    // The same in an inline-block (Chrome 154: 20x100 holding a 20x120 child).
    let (c3, a3) = (rect("c3"), rect("a3"));
    assert!((c3.h - 100.0).abs() < 0.5 && (a3.h - 120.0).abs() < 0.5, "{c3:?} holding {a3:?}");
}

/// HTML §15.3 gives paragraphs, headings, lists, blockquote, figure, pre and
/// hr logical UA margins (`margin-block`/`margin-inline`), so they rotate
/// with the writing mode while author physical margins still win (probe
/// `vtab/ua.html`, Chrome 154 computed margins).
#[test]
fn ua_block_margins_are_logical_and_rotate_in_vertical_modes() {
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>
        body{margin:0;font:16px/20px monospace}.v{writing-mode:vertical-rl;height:200px}
        </style><div class=v><p id=p1>x</p><p id=p3 style="margin-top:0;margin-left:2px">x</p><blockquote id=q>z</blockquote></div>
        <p id=p4 style="margin-right:3px">x</p>"#, 1280.0);
    let margins = |id: &str| {
        let l = &crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().layout;
        [l.resolved_margin_top, l.resolved_margin_right, l.resolved_margin_bottom, l.resolved_margin_left]
    };
    assert_eq!(margins("p1"), [0.0, 16.0, 0.0, 16.0]);
    assert_eq!(margins("p3"), [0.0, 16.0, 0.0, 2.0]);
    assert_eq!(margins("q"), [40.0, 16.0, 40.0, 16.0]);
    assert_eq!(margins("p4"), [16.0, 3.0, 16.0, 0.0]);
}

/// HTML §15.3.13: the fieldset's UA margins/padding and the legend's padding
/// are logical, and so are a list's `padding-inline-start` (§15.3.8). Chrome
/// 155 (`wm5/fs.html`): a vertical-rl fieldset at 20px computes margins
/// 2/0/2/0, padding 15/7/15/12.5 and its legend padding 2/0/2/0.
#[test]
fn ua_fieldset_legend_and_list_spacing_rotates_in_vertical_modes() {
    let mut doc = super::harness::parse_and_layout(r#"<!doctype html><div style="writing-mode:vertical-rl;font-size:20px">
        <fieldset id=f><legend id=l>Leg</legend>x</fieldset><ul id=u><li>a</ul></div><fieldset id=h>y</fieldset>"#, 800.0);
    let mut sides = |id: &str, prefix: &str| {
        let node = doc.get_element_by_id(id).unwrap();
        ["top", "right", "bottom", "left"].map(|side| doc.computed_style_property(node, &format!("{prefix}-{side}")))
    };
    assert_eq!(sides("f", "margin"), ["2px", "0px", "2px", "0px"]);
    assert_eq!(sides("f", "padding"), ["15px", "7px", "15px", "12.5px"]);
    assert_eq!(sides("l", "padding"), ["2px", "0px", "2px", "0px"]);
    assert_eq!(sides("u", "padding"), ["40px", "0px", "0px", "0px"]);
    assert_eq!(sides("h", "margin"), ["0px", "2px", "0px", "2px"]);
    assert_eq!(sides("h", "padding"), ["5.6px", "12px", "10px", "12px"]);
}

/// CSS 2.1 §8.3.1 along the block axis of a vertical flow: adjoining sibling
/// margins collapse (also through an empty box), and a cleared box's border
/// edge sits at the float's block end. Chrome 155 (`wm5/mc.html`) x offsets.
#[test]
fn vertical_sibling_margins_collapse_along_the_block_axis() {
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>body{margin:0;font:16px/20px monospace}
        .v{writing-mode:vertical-rl;height:100px;border:1px solid}p{margin-block:16px}</style>
        <div class=v id=c1><p id=a1>a</p><p id=a2>b</p><div id=a3 style="margin-right:30px;margin-left:-5px">c</div><div id=a4 style="margin-right:-10px;margin-left:4px">d</div><div id=a5 style="margin-right:7px">e</div></div>
        <div class=v id=c2><p id=b1>a</p><div id=b2 style="margin-inline:0;margin-block:10px 20px"></div><p id=b3>b</p></div>
        <div class=v id=c4><p id=e1>a</p><div id=e2 style="float:left;width:5px;height:5px"></div><p id=e3 style="clear:both">b</p></div>"#, 800.0);
    let x = |id: &str| {
        let r = crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().layout.border_rect;
        (r.x, r.w)
    };
    for (id, expected) in [("c1", (0.0, 161.0)), ("a1", (124.0, 20.0)), ("a2", (88.0, 20.0)), ("a3", (38.0, 20.0)),
        ("a4", (28.0, 20.0)), ("a5", (1.0, 20.0)), ("c2", (0.0, 94.0)), ("b1", (57.0, 20.0)), ("b2", (41.0, 0.0)),
        ("b3", (17.0, 20.0)), ("c4", (0.0, 95.0)), ("e1", (58.0, 20.0)), ("e2", (37.0, 5.0)), ("e3", (17.0, 20.0))]
    {
        assert_eq!(x(id), expected, "{id}");
    }
}

/// The border-box height of an orthogonal vertical-rl `#a` with far more
/// text than fits, inside a horizontal `#c` styled `container_style`, in an
/// 800x400 viewport.
fn orthogonal_inline_size(container_style: &str, child_style: &str) -> f32 {
    let words = "abcde fghij ".repeat(80);
    let mut doc = crate::html::parse_html(&format!(r#"<!doctype html><style>
        body{{margin:0}} #a{{writing-mode:vertical-rl;width:20px;font:10px/1 sans-serif;word-break:break-all}}
        </style><div id=c style="{container_style}"><div id=a style="{child_style}">{words}</div></div>"#));
    let mut engine = crate::layout::LayoutEngine::new();
    engine.viewport_h = 400.0;
    engine.layout(&mut doc, 800.0);
    node(&doc, "a").layout.border_rect.h
}

#[test]
fn orthogonal_child_available_inline_size_is_the_parent_max_height_or_the_icb() {
    // css-writing-modes-4 §7.3 (WPT `available-size-020`/`-021`): with an
    // indefinite parent height, a definite max-height below the ICB limits
    // the orthogonal child's available inline size; otherwise the ICB does.
    let cases = [
        ("", "", 400.0, "no limit: the ICB"),
        ("min-height:30px;max-height:100px", "", 100.0, "max-height"),
        ("min-height:150px;max-height:100px", "", 150.0, "min-height above max-height wins"),
        ("min-height:600px;max-height:100px", "", 400.0, "limit above the ICB"),
        ("max-height:50%", "", 400.0, "percentage max-height of an auto parent is indefinite"),
        ("height:50px;max-height:100px", "", 50.0, "a definite height wins"),
        ("max-height:100px;contain:layout size", "", 100.0, "contained parent"),
        ("max-height:100px", "padding:10px 0", 100.0, "child edges come off the limit"),
        // The limit is also the basis of a percentage inline size (WPT
        // `sizing-orthog-prct-*`; Chrome 156 gives 50px here).
        ("max-height:100px", "height:50%", 50.0, "percentage height resolves against the limit"),
    ];
    for (container, child, expected, case) in cases {
        let actual = orthogonal_inline_size(container, child);
        assert!((actual - expected).abs() < 0.5, "{case}: {actual}, expected {expected}");
    }
}

#[test]
fn orthogonal_horizontal_child_uses_the_clamped_inner_width_fallback() {
    // CSS Writing Modes 3 §7.3.1 floors the containing block's inner
    // maximum by its inner minimum for auto and percentage widths.
    let cases = [
        ("max-width:120px", 120.0),
        ("max-width:120px;min-width:160px", 160.0),
        ("box-sizing:border-box;max-width:120px;border:10px solid;padding:10px", 80.0),
        ("width:100px;max-width:120px", 100.0),
    ];
    let words = "M".repeat(100);
    for (container, expected) in cases {
        for (child, fraction) in [("", 1.0), ("width:50%", 0.5)] {
            let doc = super::harness::parse_and_layout(&format!(r#"<!doctype html><style>
                #c{{writing-mode:vertical-rl;height:100px}}
                #a{{writing-mode:horizontal-tb;word-break:break-all;font:10px/10px monospace}}
                </style><div id=c style="{container}"><div id=a style="{child}">{words}</div></div>"#), 800.0);
            assert_eq!(node(&doc, "a").layout.border_rect.w, expected * fraction,
                "containing block {container:?}, child {child:?}");
        }
    }
}

#[test]
fn orthogonal_horizontal_child_reuses_the_nearest_scrollport_width_after_mutation() {
    let words = "M".repeat(100);
    let mut doc = crate::html::parse_html(&format!(r#"<!doctype html><style>
        #scroller {{ width:160px; height:170px; overflow:hidden }}
        #wrapper {{ width:300px }}
        #vertical {{ writing-mode:vertical-rl; height:120px }}
        #child {{ writing-mode:horizontal-tb; word-break:break-all; font:10px/10px monospace }}
        #nested {{ writing-mode:vertical-lr; width:20px; word-break:break-all; font:10px/10px monospace }}
        </style><div id=scroller><div id=wrapper><div id=vertical><div id=child>{words}
        <div id=nested>{words}</div></div></div></div></div>"#));
    let mut engine = crate::layout::LayoutEngine::new();
    engine.viewport_h = 600.0;
    engine.layout(&mut doc, 800.0);
    assert_eq!(node(&doc, "child").layout.border_rect.w, 160.0);
    assert_eq!(node(&doc, "nested").layout.border_rect.h, 170.0);

    let scroller = doc.get_element_by_id("scroller").unwrap();
    doc.set_attribute(scroller, "style", "width:120px;height:130px");
    engine.layout(&mut doc, 800.0);
    assert_eq!(node(&doc, "wrapper").layout.border_rect.w, 300.0);
    assert_eq!(node(&doc, "child").layout.border_rect.w, 120.0);
    assert_eq!(node(&doc, "nested").layout.border_rect.h, 130.0);

    doc.set_attribute(scroller, "style", "width:120px;overflow:visible");
    engine.layout(&mut doc, 800.0);
    assert!(node(&doc, "child").layout.border_rect.w > 300.0);
}

#[test]
fn orthogonal_child_available_inline_size_is_capped_by_the_nearest_scrollport() {
    // css-writing-modes-4 §7.3.1: the smallest of the containing block's max
    // size, the nearest ancestor scrollport's inner size (fixed, or its max
    // floored by its min) and the ICB (WPT `available-size-003/013/022`).
    fn size(scroller: &str, container: &str) -> f32 {
        let words = "abcde fghij ".repeat(80);
        let mut doc = crate::html::parse_html(&format!(r#"<!doctype html><style>
            body{{margin:0}} #a{{writing-mode:vertical-rl;width:20px;font:10px/1 sans-serif;word-break:break-all}}
            </style><div style="{scroller}"><div id=c style="{container}"><div id=a>{words}</div></div></div>"#));
        let mut engine = crate::layout::LayoutEngine::new();
        engine.viewport_h = 400.0;
        engine.layout(&mut doc, 800.0);
        node(&doc, "a").layout.border_rect.h
    }
    let cases = [
        ("overflow:hidden;height:80px;padding:10px 0", "padding-bottom:20px", 80.0, "fixed scrollport content height"),
        ("overflow:hidden;min-height:30px;max-height:100px", "", 100.0, "scrollport max-height"),
        ("overflow:hidden;min-height:150px;max-height:100px", "", 150.0, "scrollport min over max"),
        ("overflow:hidden;min-height:30px", "", 400.0, "an auto scrollport: the ICB"),
        ("overflow:hidden;height:80px", "max-height:60px", 60.0, "a smaller containing block max wins"),
        ("height:80px", "", 400.0, "a definite non-scrolling ancestor is not a scrollport"),
        ("max-height:80px", "", 400.0, "a non-scrolling grandparent's max-height (WPT available-size-002)"),
        ("overflow:hidden;height:600px", "", 400.0, "a scrollport above the ICB"),
    ];
    for (scroller, container, expected, case) in cases {
        let actual = size(scroller, container);
        assert!((actual - expected).abs() < 0.5, "{case}: {actual}, expected {expected}");
    }
}

#[test]
fn vertical_rtl_line_overflow_counts_toward_the_top() {
    // WPT css-overflow `text-overflow-scroll-vertical-{rl,lr}-rtl-001`: a
    // vertical rtl line starts at the bottom and overflows upward, so its
    // text is scrollable overflow there and `scrollTop` runs negative.
    for mode in ["vertical-rl", "vertical-lr"] {
        let mut doc = super::harness::parse_and_layout(&format!(r#"<!doctype html><style>body{{margin:0}}
            #c{{display:inline-block;writing-mode:{mode};direction:rtl;font:20px/1 monospace;
            white-space:pre;height:100px;overflow:hidden}}</style>
            <div id=c>ppp pp p ppp pp p</div><div id=p style="writing-mode:{mode};direction:rtl;height:100px;width:40px;overflow:hidden;font:20px/1 monospace"><span style="padding-inline-start:100px">ppp pp p ppp pp p</span></div>"#), 1280.0);
        for id in ["c", "p"] {
            let element = doc.get_element_by_id(id).unwrap();
            let extent = doc.element_scroll_height(element);
            let n = node(&doc, id);
            let lines: Vec<_> = n.layout.line_cache.iter().map(|l| (l.x, l.y, l.width, l.height, l.text_x_offset)).collect();
            let kids: Vec<_> = n.children.iter().map(|c| (c.tag.clone(), c.layout.margin_rect)).collect();
            assert!(extent > 120.0, "{mode} {id}: overflow upward counts: {extent} vertical={} content={:?} lines={lines:?} kids={kids:?}",
                n.layout.inline_flow_geometry().is_some(), n.layout.content_rect);
            doc.element_scroll_to(element, 0.0, -20.0);
            assert_eq!(doc.element_scroll_top(element), -20.0, "{mode} {id}");
        }
    }
}

#[test]
fn absolutely_positioned_margins_do_not_extend_the_scrollable_overflow() {
    // css-overflow-3 §2.2: positioned boxes contribute their border boxes
    // (WPT css-writing-modes `sizing-orthog-vlr-in-htb-007-ref`: an abspos
    // `<p>` ending at 600px with a 16px bottom margin needs no scrollbar).
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>
        body{margin:0}
        #c{position:relative;width:200px;height:200px;overflow:auto}
        #b{position:absolute;top:150px;left:150px;height:50px;width:50px;margin:0 40px 40px 0}
        </style><div id=c><div id=b></div></div>"#, 1280.0);
    let c = node(&doc, "c");
    assert!((c.layout.scroll_height - 200.0).abs() < 0.5 && (c.layout.scroll_width - 200.0).abs() < 0.5,
        "scroller extents {}x{}", c.layout.scroll_width, c.layout.scroll_height);
}

#[test]
fn orthogonal_percentage_sizes_fall_back_to_the_initial_containing_block() {
    // css-writing-modes-4 §7.3 (WPT `sizing-orthog-prct-vrl-in-htb-001`,
    // `-htb-in-vrl-001`): a percentage inline size of an orthogonal box whose
    // containing block's size in that axis is indefinite resolves against
    // the initial containing block (50vh, 50vw).
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html_vp(r#"<!doctype html><style>body{margin:0;font:16px/20px monospace}</style>
        <div><div id=v style="writing-mode:vertical-rl;height:50%">ab cd</div></div>"#, 800.0, 600.0);
    let v = node(&doc, "v").layout.border_rect;
    assert!((v.h - 300.0).abs() < 0.5, "vertical-rl height:50% in an auto-height parent: {v:?}");
    let doc = renderer.load_html_vp(r#"<!doctype html><style>html{writing-mode:vertical-rl}
        body{margin:0;font:16px/20px monospace}</style>
        <div><div id=h style="writing-mode:horizontal-tb;width:50%">ab cd</div></div>"#, 800.0, 600.0);
    let h = node(&doc, "h").layout.border_rect;
    assert!((h.w - 400.0).abs() < 0.5, "horizontal width:50% in an auto-width vertical parent: {h:?}");
}

#[test]
fn the_root_padding_box_is_part_of_the_document_scroll_height() {
    // WPT `sizing-orthog-vlr-in-htb-004-ref`: a `height: 100%` root with
    // 100px padding above and below is 800px tall in a 600px viewport.
    for mode in ["horizontal-tb", "vertical-lr"] {
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html_vp(&format!("<!doctype html><style>html{{height:100%;padding:100px 0;\
            writing-mode:{mode}}}body{{margin:0;height:100%}}</style>x"), 800.0, 600.0);
        assert_eq!(crate::types::Document::scroll_height(&doc.root), 800.0, "{mode}");
    }
}

#[test]
fn rtl_block_level_static_position_after_a_break_stays_bottom_aligned() {
    // css-position-3 §4.1 (WPT css-position `static-position/vrl-rtl-rtl`
    // cases 3/4): in an rtl vertical-rl container, a block-level abspos box
    // inside an inline, followed by `<br>`, has its inline-start (bottom)
    // edge on the content bottom, also after the positioned container lays
    // it out again at its final size.
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>
        body{margin:0;writing-mode:vertical-rl}
        .c{position:relative;direction:rtl;font:16px/1 monospace;border:3px solid;height:400px;padding:2px}
        </style><div class=c>XXX<span>XX<div id=a style="position:absolute">XXXXX</div><br>XXXXX</span></div>"#, 800.0);
    let r = node(&doc, "a").layout.margin_rect;
    assert!((r.bottom() - 405.0).abs() < 0.5, "{r:?}");
}

#[test]
fn inset_sized_vertical_abspos_boxes_shrink_to_their_wrapped_columns() {
    // css-position-3 §5.1: `top:0; bottom:100px` in a 200px containing block
    // makes a vertical-lr box 100px tall, so text longer than 100px wraps into
    // two 10px columns and the shrink-to-fit width is 20px, not one column's
    // (WPT css-grid `abspos/orthogonal-positioned-grid-items-015`).
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>body{margin:0}</style>
        <div style="writing-mode:vertical-lr;position:relative;width:100px;height:200px;font:10px/1 monospace">
        <div id=a style="position:absolute;top:0;bottom:100px">XXX XX X XX XXX XXX XX X XX XXX</div></div>"#, 800.0);
    // 31 monospace characters (186px) wrap into two 10px columns.
    let r = node(&doc, "a").layout.border_rect;
    assert!((r.h - 100.0).abs() < 0.5 && (r.w - 20.0).abs() < 0.5, "{r:?}");
}

#[test]
fn orthogonal_grid_item_cyclic_percentage_height_behaves_as_auto() {
    // css-sizing-3 §5.2.1: an orthogonal grid item's `height:20%` in an
    // auto-height grid row is cyclic and behaves as auto; the ICB fallback
    // of `sizing-orthog-prct-*` is for blocks in block containers only (WPT
    // css-grid `alignment/grid-baseline-align-cycles-001`).
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>body{margin:0}</style>
        <div style="display:grid"><div id=g style="writing-mode:vertical-rl;height:20%;font:10px/1 monospace">ab</div></div>"#, 800.0);
    let r = node(&doc, "g").layout.border_rect;
    assert!(r.h < 40.0, "{r:?}");
}

#[test]
fn one_block_inset_comes_off_a_vertical_abspos_box_inline_size() {
    // css-position-3 §5.3: `bottom:100px` with `top:auto` leaves 100px of the
    // 200px containing block for a vertical-lr box's auto height, so 186px
    // of text wraps into two 10px columns (WPT css-grid
    // `abspos/orthogonal-positioned-grid-items-015`, the fourth item).
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>body{margin:0}</style>
        <div style="writing-mode:vertical-lr;position:relative;width:100px;height:200px;font:10px/1 monospace">
        <div id=a style="position:absolute;bottom:100px">XXX XX X XX XXX XXX XX X XX XXX</div></div>"#, 800.0);
    let r = node(&doc, "a").layout.border_rect;
    assert!(r.h <= 100.5 && (r.w - 20.0).abs() < 0.5, "{r:?}");
}

#[test]
fn vertical_abspos_box_without_insets_shrinks_to_its_wrapped_columns() {
    // css-position-3 §5.1: with all insets auto, a vertical-lr box wraps at
    // its containing block's 100px height and its shrink-to-fit width is its
    // two columns (WPT css-grid `abspos/positioned-grid-items-sizing-001`).
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>body{margin:0}</style>
        <div style="writing-mode:vertical-lr;position:relative;width:100px;height:100px;font:10px/1 monospace">
        <div id=a style="position:absolute">XXX XX X XX XXX XXX XX X XX XXX</div></div>"#, 800.0);
    let r = node(&doc, "a").layout.border_rect;
    assert!(r.h <= 100.5 && (r.w - 20.0).abs() < 0.5, "{r:?}");
}

/// css-position-3 §4.1 in vertical boxes (Chrome 156, WPT css-writing-modes
/// `abs-pos-border-offset-001`/`-003`): an absolutely positioned child of a
/// vertical box with no in-flow content takes its static position at the
/// box's block-start edge on its inline-start side, and a `vertical-lr` child
/// of a `vertical-rl` box is parallel, so its auto inline size stretches.
#[test]
fn vertical_static_positions_in_empty_and_parallel_vertical_boxes() {
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>body{margin:0}
        .cb{position:relative;inline-size:45px;block-size:40px;border:solid gray;border-width:1px 2px 3px 4px;
            float:left;margin-right:5px}
        .parent{inline-size:35px;block-size:30px}.abspos{position:absolute;inline-size:20px;block-size:15px}
        .vrl{writing-mode:vertical-rl}.vlr{writing-mode:vertical-lr}.rtl{direction:rtl}
        .c{position:relative;width:80px;height:100px;margin-bottom:10px}
        .p{border:solid transparent;border-width:10px 15px 20px 25px}.s{width:10px;height:20px}
        .i{position:absolute;width:30px;height:35px}</style>
        <div class=cb><div class="parent vlr rtl"><div class=abspos id=a1></div></div></div>
        <div class=cb><div class="parent vrl"><div class=abspos id=a2></div></div></div>
        <div class=cb><div class="parent vrl rtl"><div class=abspos id=a3></div></div></div>
        <div style="clear:both"></div>
        <div class="c vrl"><div class="p vlr rtl" id=p5><div class=s></div><div class="i vrl" id=b5></div></div></div>"#,
        800.0);
    for (id, x, y, w, h) in [("a1", 4.0, 16.0, 15.0, 20.0), ("a2", 75.0, 1.0, 15.0, 20.0),
        ("a3", 131.0, 16.0, 15.0, 20.0), ("p5", 30.0, 44.0, 50.0, 100.0), ("b5", 65.0, 89.0, 30.0, 35.0)]
    {
        let r = node(&doc, id).layout.border_rect;
        assert_rect((r.x, r.y, r.w, r.h), (x, y, w, h), id);
    }
}

#[test]
fn relative_insets_preserve_the_auto_inline_size_of_a_vertical_block() {
    for mode in ["vertical-lr", "vertical-rl", "sideways-lr", "sideways-rl"] {
        for direction in ["ltr", "rtl"] {
            let parent = format!("writing-mode:{mode};direction:{direction}");
            let origin = child(&parent, "block-size:70px;position:relative");
            let case = format!("{mode}/{direction}");
            assert_eq!((origin.2, origin.3), (70.0, 100.0), "{case}");
            for (inset, dx, dy) in [
                ("top:-60px", 0.0, -60.0), ("bottom:16px", 0.0, -16.0),
                ("left:-14px", -14.0, 0.0), ("right:9px", -9.0, 0.0),
            ] {
                let relative = child(&parent, &format!("block-size:70px;position:relative;{inset}"));
                assert_rect(relative, (origin.0 + dx, origin.1 + dy, 70.0, 100.0), &format!("{case} {inset}"));
            }
            let fixed = child(&parent, "block-size:70px;position:relative;top:-60px;inline-size:25px");
            let intrinsic = child(&parent, "block-size:70px;position:relative;top:-60px;inline-size:min-content");
            assert_eq!((fixed.3, intrinsic.3), (25.0, 0.0), "{case}");
        }
    }
}

/// css-position-3 §3.4: with both insets of an axis set, the one on the
/// containing block's start side wins: `right` in vertical-rl (block start),
/// `bottom` when the inline start is the bottom edge (Chrome 156; WPT
/// css-writing-modes `overconstrained-rel-pos-*`).
#[test]
fn overconstrained_relative_insets_follow_the_vertical_containing_block() {
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>body{margin:0}
        .c{width:200px;height:100px;position:relative;margin-bottom:10px}
        .r{position:relative;width:20px;height:20px;left:10px;right:30px;top:5px;bottom:15px}</style>
        <div class=c style="writing-mode:vertical-rl"><div class=r id=r1></div></div>
        <div class=c style="writing-mode:vertical-rl;direction:rtl"><div class=r id=r2></div></div>
        <div class=c style="writing-mode:vertical-lr;direction:rtl"><div class=r id=r3></div></div>
        <div class=c style="writing-mode:sideways-lr"><div class=r id=r4></div></div>
        <div class=c style="writing-mode:vertical-lr"><div class=r id=r5></div></div>"#, 800.0);
    for (id, x, y) in [("r1", 150.0, 5.0), ("r2", 150.0, 175.0), ("r3", 10.0, 285.0), ("r4", 10.0, 395.0),
        ("r5", 10.0, 445.0)]
    {
        let r = node(&doc, id).layout.border_rect;
        assert_rect((r.x, r.y, r.w, r.h), (x, y, 20.0, 20.0), id);
    }
}

/// css-position-3 §3.3: an orthogonal inline-block uses its containing
/// block's writing mode and direction to resolve opposing relative insets.
#[test]
fn vertical_relative_atomics_use_the_containing_direction() {
    for (mode, parent_direction, child_direction, block_start, inline_start) in [
        ("vertical-rl", "ltr", "rtl", "right: 7px", "top: 4px"),
        ("vertical-lr", "ltr", "rtl", "left: 3px", "top: 4px"),
        ("vertical-rl", "rtl", "ltr", "right: 7px", "bottom: 9px"),
        ("vertical-lr", "rtl", "ltr", "left: 3px", "bottom: 9px"),
    ] {
        let doc = super::harness::parse_and_layout(&format!(r#"<!doctype html><style>
            .flow {{ position:relative; width:90px; height:90px; line-height:36px; font-size:0;
                writing-mode:{mode}; direction:{parent_direction} }}
            .atom {{ position:relative; display:inline-block; width:27px; height:21px;
                writing-mode:horizontal-tb; direction:{child_direction} }}
            #both {{ left:3px; right:7px; top:4px; bottom:9px }}
            #starts {{ {block_start}; {inline_start} }}
            </style><div id=a class=flow><span id=both class=atom></span></div>
            <div id=b class=flow><span id=starts class=atom></span></div>"#), 800.0);
        let a = node(&doc, "a").layout.content_rect;
        let b = node(&doc, "b").layout.content_rect;
        let both = node(&doc, "both").layout.border_rect;
        let starts = node(&doc, "starts").layout.border_rect;
        assert_rect((both.x - a.x, both.y - a.y, both.w, both.h),
            (starts.x - b.x, starts.y - b.y, starts.w, starts.h), mode);
    }
}

/// The viewport stays still while the editor handles typing in a vertical
/// text control, as in `text-input-vertical-overflow-no-scroll`.
#[test]
fn typing_into_vertical_text_controls_keeps_the_viewport_still() {
    for mode in ["vertical-lr", "vertical-rl", "sideways-lr", "sideways-rl"] {
        for input_type in ["text", "password", "search", "number"] {
            let mut renderer = crate::Renderer::new();
            let mut doc = renderer.load_html_vp(&format!(r#"<!doctype html><style>
                body {{ margin:0 }} .spacer {{ height:300px }}
                input {{ writing-mode:{mode}; height:200px; font:16px monospace }}
                </style><div class=spacer></div><input id=edit type={input_type}>
                <div class=spacer></div>"#), 400.0, 300.0);
            let id = doc.get_element_by_id("edit").unwrap();
            doc.scroll_into_view(id);
            let viewport_y = doc.scroll_y;
            assert!(viewport_y > 0.0, "{mode} {input_type}");
            assert!(doc.set_focus_target(id, false));
            for _ in 0..48 {
                assert!(doc.process_key_event(crate::dom::HtmlEventType::KeyDown,
                    49, Some('1'), false, false, false, false), "{mode} {input_type}");
                assert_eq!(doc.scroll_y, viewport_y, "{mode} {input_type}");
            }
            assert_eq!(crate::types::input_value(doc.find_webcore(id).unwrap()), "1".repeat(48),
                "{mode} {input_type}");
            renderer.reveal_native_control_caret(&mut doc);
            let mut pixels = tiny_skia::Pixmap::new(400, 300).unwrap();
            renderer.render(&mut doc, &mut pixels, 1.0);
            assert_eq!(doc.scroll_y, viewport_y, "{mode} {input_type}");
        }
    }
}

/// CSS 2.1 §10.6.3 along the vertical block axis: a block that does not
/// establish a formatting context does not grow to contain a float of its
/// inline content; the float overflows it (Chrome 156; WPT css-writing-modes
/// `float-lft-orthog-htb-in-vrl-002`, `float-rgt-orthog-htb-in-v*-003`).
#[test]
fn floats_of_vertical_inline_content_escape_a_non_formatting_context_block() {
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>body{margin:0}
        #r{writing-mode:vertical-rl;width:400px;height:200px;display:flow-root;font:20px/1 monospace}
        #p{border:5px solid orange}#f{float:left;writing-mode:horizontal-tb;width:120px;height:30px}</style>
        <div id=r><div id=p>ab cd<div id=f></div></div></div>"#, 800.0);
    let p = node(&doc, "p").layout.border_rect;
    let f = node(&doc, "f").layout.border_rect;
    assert_rect((p.x, p.y, p.w, p.h), (370.0, 0.0, 30.0, 200.0), "parent");
    assert_rect((f.x, f.y, f.w, f.h), (275.0, 5.0, 120.0, 30.0), "float");
}

/// An orthogonal auto-width child that is fitted to its content keeps the
/// vertical parent's definite height as the basis of its percentage padding
/// (css-box-4 §4; WPT css-writing-modes `percent-padding-vrl-006`: 31.25% and
/// 12.5% of 160px are 50px and 20px).
#[test]
fn fitted_orthogonal_children_keep_the_inline_size_percentage_basis() {
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>body{margin:0}
        #o{writing-mode:vertical-rl;height:160px}
        #a{writing-mode:horizontal-tb;height:50px;padding:12.5% 31.25% 0 0}
        #a span{display:inline-block;width:50px;height:50px}</style>
        <div id=o><div id=a><span></span></div></div>"#, 800.0);
    let a = &node(&doc, "a").layout;
    assert!((a.border_rect.w - 100.0).abs() < 0.5 && (a.border_rect.h - 70.0).abs() < 0.5, "{:?}", a.border_rect);
}

/// A vertical box's `overflow-x: auto` bar appears when its block children
/// stack past its definite width, crosses the inline axis at the bottom and
/// takes its space from the children's inline size, as an `overflow-x:
/// scroll` bar does (CSS 2.1 §11.1.1). An auto inline size grows by it.
#[test]
fn a_vertical_auto_inline_bar_takes_its_space_from_the_children_inline_size() {
    let layout = |container: &str, child: &str| {
        let doc = super::harness::parse_and_layout(&format!(r#"<!doctype html><style>body{{margin:0}}</style>
            <div id=c style="width:100px;height:100px;{container}"><div id=a style="{child}"></div></div>"#), 1280.0);
        let sbw = node(&doc, "c").style.scrollbar_width_px();
        assert!(sbw > 0.0, "{container}: classic scrollbars expected");
        (sbw, node(&doc, "c").layout.border_rect, node(&doc, "a").layout.border_rect)
    };
    for mode in ["vertical-rl", "vertical-lr", "sideways-lr"] {
        for overflow in ["auto", "scroll"] {
            let container = format!("writing-mode:{mode};overflow-x:{overflow}");
            let (sbw, _, child) = layout(&container, "width:300px");
            assert!((child.h - (100.0 - sbw)).abs() < 0.5,
                "{container}: an overflowing child is {} tall, expected {}", child.h, 100.0 - sbw);
            assert!(child.y.abs() < 0.5, "{container}: the child starts at y={}", child.y);
        }
        // Nothing overflows the block axis: no bar, the children keep the
        // whole inline size.
        let container = format!("writing-mode:{mode};overflow-x:auto");
        let (_, _, child) = layout(&container, "width:50px");
        assert!((child.h - 100.0).abs() < 0.5, "{container}: a fitting child is {} tall", child.h);
        // An auto inline size (the physical height) grows by the bar.
        let container = format!("writing-mode:{mode};overflow-x:auto;height:auto");
        let (sbw, container_rect, child) = layout(&container, "width:300px;height:40px");
        assert!((container_rect.h - (40.0 + sbw)).abs() < 0.5 && (child.h - 40.0).abs() < 0.5,
            "{container}: the box is {} tall with a {} tall child, expected {} and 40", container_rect.h, child.h, 40.0 + sbw);
    }
}

/// HTML §15.3.13 in a vertical fieldset: the rendered legend sits over the
/// block-start border (the right edge in vertical-rl, the left in
/// vertical-lr), flush with the border-box edge when thicker than the
/// border, and the content starts after max(border, legend) plus the
/// padding, wherever the legend comes in the source (Chrome 157: a 20px
/// legend in a 10px-bordered vertical-rl fieldset holding two 20px lines
/// makes a 90px-wide fieldset whose legend ends at its right edge; WPT
/// css-grid `grid-align-baseline-fieldset-002/003`, trailing legends).
#[test]
fn a_vertical_fieldsets_legend_sits_over_the_block_start_border() {
    for (mode, trailing, legend_x, a_x, b_x) in [
        ("vertical-rl", false, 70.0, 40.0, 20.0),
        ("vertical-rl", true, 70.0, 40.0, 20.0),
        ("vertical-lr", true, 0.0, 30.0, 50.0),
    ] {
        let legend = "<legend id=l><span></span></legend>";
        let content = "<span id=a></span><br><span id=b></span>";
        let inner = if trailing { format!("{content}{legend}") } else { format!("{legend}{content}") };
        let doc = super::harness::parse_and_layout(&format!(r#"<!doctype html><style>body{{margin:0}}
            #w{{writing-mode:{mode};line-height:0;height:64px}}
            fieldset{{padding:10px;border:solid 10px;margin:0;font-size:20px}}
            span{{display:inline-block;width:1em;height:1em}}</style>
            <div id=w><fieldset id=f>{inner}</fieldset></div>"#), 800.0);
        let case = format!("{mode}, trailing legend: {trailing}");
        let f = node(&doc, "f").layout.border_rect;
        assert!((f.w - 90.0).abs() < 0.5 && (f.h - 64.0).abs() < 0.5, "{case}: fieldset {}x{}, expected 90x64", f.w, f.h);
        let rel = |id: &str| { let r = node(&doc, id).layout.border_rect; (r.x - f.x, r.y - f.y, r.w) };
        let l = rel("l");
        assert!((l.0 - legend_x).abs() < 0.5 && (l.1 - 20.0).abs() < 0.5 && (l.2 - 20.0).abs() < 0.5,
            "{case}: legend at {l:?}, expected ({legend_x}, 20, 20)");
        let (a, b) = (rel("a"), rel("b"));
        assert!((a.0 - a_x).abs() < 0.5 && (a.1 - 20.0).abs() < 0.5, "{case}: first line at {a:?}, expected ({a_x}, 20)");
        assert!((b.0 - b_x).abs() < 0.5 && (b.1 - 20.0).abs() < 0.5, "{case}: second line at {b:?}, expected ({b_x}, 20)");
        assert!((node(&doc, "f").layout.fieldset_legend_space() - 20.0).abs() < 0.01, "{case}: legend space");
    }
}

/// HTML §15.3.13 in intrinsic sizing: the rendered legend of a vertical
/// fieldset adds only what it exceeds the block-start border by, as it lays
/// out, so a `min-content`/`max-content` grid track or an inline-block
/// holding the fieldset is as wide as the fieldset (90px: 20px legend over a
/// 10px border, two 20px lines, 10px padding); the inline runs' anonymous
/// block made `vertical_block_stack_width` count the whole legend (100px;
/// WPT css-grid `grid-align-baseline-fieldset-002`, the vertical rows).
#[test]
fn a_vertical_fieldsets_intrinsic_block_size_counts_its_legend_once() {
    for mode in ["vertical-rl", "vertical-lr"] {
        for trailing in [false, true] {
            for (container, keyword) in [("grid", "min-content"), ("grid", "max-content"), ("inline-block", "auto")] {
                let legend = "<legend><span></span></legend>";
                let content = "<span></span><br><span></span>";
                let inner = if trailing { format!("{content}{legend}") } else { format!("{legend}{content}") };
                let doc = super::harness::parse_and_layout(&format!(r#"<!doctype html><style>body{{margin:0}}
                    #w{{display:{container};width:{keyword};writing-mode:{mode};line-height:0;height:64px}}
                    fieldset{{padding:10px;border:solid 10px;margin:0;font-size:20px}}
                    span{{display:inline-block;width:1em;height:1em}}</style>
                    <div id=w><fieldset id=f>{inner}</fieldset></div>"#), 800.0);
                let case = format!("{mode}, {container} {keyword}, trailing legend: {trailing}");
                let (w, f) = (node(&doc, "w").layout.border_rect, node(&doc, "f").layout.border_rect);
                assert!((w.w - 90.0).abs() < 0.5, "{case}: container {}px wide, expected 90", w.w);
                assert!((f.w - 90.0).abs() < 0.5 && (f.x - w.x).abs() < 0.5,
                    "{case}: fieldset {}px wide at {}, expected 90 at {}", f.w, f.x, w.x);
            }
        }
    }
}

/// css-overflow-3 §2.2: descendants contribute their border boxes to the
/// scrollable overflow; only a scroll container takes its own in-flow
/// children's margin boxes (Chrome 157: a 100px `overflow: auto` box
/// holding a 150px child with `margin-bottom: 20px` scrolls 170, but 150
/// when a 50px `overflow: visible` wrapper holds that child). WPT
/// css-writing-modes `sizing-orthog-vlr-in-htb-008`: the horizontal test and
/// its vertical-lr-root reference end the document at the same border edge.
#[test]
fn scrollable_overflow_takes_margins_only_from_a_scroll_containers_own_children() {
    for (mode, direct, expected) in [
        ("horizontal-tb", true, 170.0), ("horizontal-tb", false, 150.0),
        ("vertical-lr", true, 170.0), ("vertical-lr", false, 150.0),
    ] {
        let child = r#"<div id=a style="height:150px;width:150px;margin-bottom:20px;margin-right:20px"></div>"#;
        let inner = if direct { child.to_owned() } else { format!("<div style=\"height:50px;width:50px\">{child}</div>") };
        let mut doc = super::harness::parse_and_layout(&format!(r#"<!doctype html><style>body{{margin:0}}
            #c{{width:100px;height:100px;overflow:auto;scrollbar-width:none;writing-mode:{mode}}}</style>
            <div id=c>{inner}</div>"#), 800.0);
        let id = doc.get_element_by_id("c").unwrap();
        let (width, height) = (doc.element_scroll_width(id), doc.element_scroll_height(id));
        assert!((height - expected).abs() < 0.5 && (width - expected).abs() < 0.5,
            "{mode}, direct child {direct}: scroll extents {width}x{height}, expected {expected}");
    }
}

#[test]
fn inline_axis_auto_margins_share_the_free_space_in_vertical_blocks() {
    // CSS 2.1 §10.3.3 along a vertical box's inline axis (physical y): auto
    // top/bottom margins take the free space; over-constrained, the box keeps
    // its inline-start edge. Chrome 157 probe `vertical4/am.html`, 20px-wide
    // children of a 400x100 container (WPT css-text `text-group-align-*-vlr`).
    for (mode, x) in [("vertical-rl", 380.0), ("vertical-lr", 0.0), ("sideways-lr", 0.0)] {
        for direction in ["ltr", "rtl"] {
            // Inline-start is the bottom edge in vertical rtl and sideways-lr ltr.
            let start_bottom = (direction == "rtl") != (mode == "sideways-lr");
            let cases = [
                ("height:40px;margin-top:auto;margin-bottom:auto", 30.0),
                ("height:40px;margin-inline:auto", 30.0),
                ("height:40px;margin-top:auto", 60.0),
                ("height:40px;margin-bottom:auto", 0.0),
                ("height:40px", if start_bottom { 60.0 } else { 0.0 }),
                ("height:150px;margin-top:auto;margin-bottom:auto", if start_bottom { -50.0 } else { 0.0 }),
            ];
            for (style, y) in cases {
                let height = if style.starts_with("height:150px") { 150.0 } else { 40.0 };
                assert_rect(child(&format!("writing-mode:{mode};direction:{direction}"), &format!("width:20px;{style}")),
                    (x, y, 20.0, height), &format!("{mode} {direction} {style}"));
            }
        }
    }
    // An odd free space centres on a whole pixel, floored as a horizontal
    // block's auto margins are here (and `text-group-align: center`, whose
    // WPT references centre with them). Chrome 157 keeps the fraction (29.5).
    assert_rect(child("writing-mode:vertical-lr", "width:20px;height:41px;margin-block:0;margin-inline:auto"),
        (0.0, 29.0, 20.0, 41.0), "odd free space");
}

#[test]
fn a_sticky_inline_box_flows_vertically_in_a_vertical_line() {
    // A sticky inline box is in flow like a static one (css-position-3 §3.4),
    // so the vertical formatter keeps it: its text runs down its line
    // instead of sending the flow to the horizontal formatter (WPT css-position
    // `position-sticky-writing-modes`: 30px "XXX" in a vertical-lr scroller).
    for mode in ["vertical-lr", "vertical-rl"] {
        let doc = super::harness::parse_and_layout(&format!(r#"<!doctype html><style>
            body{{margin:0}}#c{{writing-mode:{mode};width:130px;height:200px;overflow:hidden;font:30px/1 monospace}}
            </style><div id=c><div><span id=s style="position:sticky;top:50px">XXX</span></div></div>"#), 1280.0);
        let rect = node(&doc, "s").layout.border_rect;
        assert!(rect.h > rect.w + 10.0 && (rect.w - 30.0).abs() < 0.5, "{mode}: the sticky text runs down one 30px column: {rect:?}");
    }
}

#[test]
fn vertical_abspos_box_with_block_content_wraps_at_the_containing_block_height() {
    // css-position-3 §4.1/§5.3 (OG-wm, Chrome 157 `wmr1/c1.html`): with both
    // block-axis insets `auto`, a vertical box's auto height (its inline
    // size) is shrink-to-fit in the room from its static position to the
    // containing block's bottom edge, also when its text sits in a block
    // child: 31 monospace glyphs (186px) wrap at 120px into two 10px columns,
    // and a box statically 50px down wraps at 70px.
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>body{margin:0}
        .o{position:relative;width:120px;height:120px;font:10px/1 monospace}p{margin:0}</style>
        <div class=o style="writing-mode:vertical-rl"><div id=a style="position:absolute"><p>XXX XX X XX XXX XXX XX X XX XXX</p></div></div>
        <div class=o><div style="height:50px"></div><div id=b style="position:absolute;writing-mode:vertical-rl"><p>XXX XX X XX XXX XXX XX X XX XXX</p></div></div>
        <div class=o><div id=c style="position:absolute;writing-mode:vertical-rl;margin-top:20px;padding-bottom:5px"><p>XXX XX X XX XXX XXX XX X XX XXX</p></div></div>"#, 800.0);
    let a = node(&doc, "a").layout.border_rect;
    assert!(a.h <= 120.5 && a.h > 60.0 && a.w >= 19.5, "a {a:?}");
    let b = node(&doc, "b").layout.border_rect;
    assert!(b.h <= 70.5 && b.h > 40.0 && b.w >= 19.5, "b {b:?}");
    let c = node(&doc, "c").layout.border_rect;
    assert!(c.h <= 100.5 && c.h > 60.0 && c.w >= 19.5, "c {c:?}");
}

#[test]
fn a_generated_inline_block_keeps_an_orthogonal_vertical_block_shrink_wrapped() {
    // css-writing-modes-3 §7.3 (OG-wm; Chrome 157 `wmr1/s6.html`): a
    // vertical-lr block in a 300px horizontal parent whose content is a
    // 25px `::before` inline-block is 25px wide, as with a span.
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>body{margin:0}
        .b{writing-mode:vertical-lr;font-size:0}
        #a::before{content:'';display:inline-block;width:25px;height:25px;vertical-align:top}</style>
        <div style="width:300px"><div class=b id=a></div></div>
        <div style="width:300px"><div class=b id=s><span style="display:inline-block;width:25px;height:25px"></span></div></div>"#, 800.0);
    let a = node(&doc, "a").layout.border_rect;
    let s = node(&doc, "s").layout.border_rect;
    assert!((a.w - 25.0).abs() < 0.5 && (a.h - 25.0).abs() < 0.5, "a {a:?}");
    assert!((s.w - 25.0).abs() < 0.5, "s {s:?}");
}

#[test]
fn an_empty_editable_flex_container_has_a_line_in_either_mode() {
    // WPT css-flexbox `flex-container-line-if-empty-vertical-writing-mode`
    // (Chrome 157 `wmr1/e1.html`): one 20px line of block size, its width
    // when vertical, its height when horizontal.
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>body{margin:0}
        .t{display:flex;font:20px/1 monospace}</style>
        <div class=t id=h contenteditable></div>
        <div class=t id=v style="writing-mode:vertical-rl;height:100px" contenteditable></div>
        <div class=t id=n style="writing-mode:vertical-rl;height:100px"></div>"#, 800.0);
    let h = node(&doc, "h").layout.border_rect;
    let v = node(&doc, "v").layout.border_rect;
    let n = node(&doc, "n").layout.border_rect;
    assert!((h.h - 20.0).abs() < 0.5, "h {h:?}");
    assert!((v.w - 20.0).abs() < 0.5 && (v.h - 100.0).abs() < 0.5, "v {v:?}");
    assert!(n.w < 0.5, "n {n:?}");
}

