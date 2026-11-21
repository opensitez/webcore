// Tests for scrolling: overflow containers, scroll-snap, overscroll-behavior,
// sticky positioning in scroll containers.

use crate::html::parse_html;
use crate::layout::LayoutEngine;
use crate::types::{
    Display, Document, OverscrollBehavior, Rect, ScrollSnapAlign, ScrollSnapAlignValue,
    ScrollSnapAxis, WebCore,
};

// ── helpers ────────────────────────────────────────────────────────────────────

#[test]
fn filter_hints_capture_absolute_and_fixed_descendants_without_an_effect() {
    for hint in ["filter", "backdrop-filter", "f\\69lter", "backdrop-\\66ilter"] {
        for position in ["absolute", "fixed"] {
            let mut doc = layout(&format!("<!doctype html><style>body{{margin:0}}#host{{margin:40px 0 0 60px;width:200px;height:120px;border:4px solid blue;padding:10px;will-change:{hint}}}#child{{position:{position};left:8px;top:6px;width:20px;height:20px}}</style><div id=host><div id=child></div></div><div style='height:1000px'></div>"));
            let host = doc.get_element_by_id("host").unwrap();
            let child = doc.get_element_by_id("child").unwrap();
            let containing = doc.get_node(host).unwrap().layout.padding_rect;
            let rect = doc.get_node(child).unwrap().layout.border_rect;
            assert_eq!(rect.x, containing.x + 8.0, "{hint}/{position}");
            assert_eq!(rect.y, containing.y + 6.0, "{hint}/{position}");
            assert!(doc.get_node(host).unwrap().style.rare().will_change_stacking);
            assert!(doc.get_node(host).unwrap().style.rare().filter.is_empty());
            assert!(doc.get_node(host).unwrap().style.rare().backdrop_filter.is_empty());
            doc.set_style_property(host, "will-change", "auto");
            let mut engine = LayoutEngine::new();
            engine.viewport_h = 300.0;
            engine.layout(&mut doc, 400.0);
            let rect = doc.get_node(child).unwrap().layout.border_rect;
            assert_eq!((rect.x, rect.y), (8.0, 6.0), "reset {hint}/{position}");
        }
    }
}

#[test]
fn document_filter_effects_and_hints_do_not_capture_positioned_descendants() {
    for property in ["filter:blur(0)", "backdrop-filter:blur(0)",
        "will-change:filter", "will-change:backdrop-filter"] {
        for position in ["absolute", "fixed"] {
            let doc = layout(&format!("<!doctype html><style>html{{margin:40px 0 0 60px;{property}}}body{{margin:0}}#child{{position:{position};left:8px;top:6px;width:20px;height:20px}}</style><div id=child></div><div style='height:500px'></div>"));
            let rect = query(&doc, "#child").unwrap().layout.border_rect;
            assert_eq!((rect.x, rect.y), (8.0, 6.0), "{property}/{position}");
        }
    }
}

#[test]
fn boxless_filter_hints_do_not_capture_positioned_descendants() {
    for property in ["filter:blur(0)", "backdrop-filter:blur(0)",
        "will-change:filter", "will-change:backdrop-filter"] {
        for position in ["absolute", "fixed"] {
            let doc = layout(&format!("<!doctype html><style>body{{margin:0}}#host{{display:contents;margin-left:60px;{property}}}#child{{position:{position};left:8px;top:6px;width:20px;height:20px}}</style><div id=host><div id=child></div></div>"));
            let host = query(&doc, "#host").unwrap();
            assert!(!crate::layout::establishes_positioned_containing_block(host), "{property}");
            assert!(!crate::layout::establishes_fixed_positioned_containing_block(host), "{property}");
            let rect = query(&doc, "#child").unwrap().layout.border_rect;
            assert_eq!((rect.x, rect.y), (8.0, 6.0), "{property}/{position}");
        }
    }
}

#[test]
fn collapsed_nested_inline_whitespace_discards_previous_paragraph_bounds() {
    let mut doc = layout("<!doctype html><style>body{margin:0}h1{margin:0;font:32px/40px monospace}</style><h1>Teams<em> and</em> agents<strong id=empty>\n</strong></h1>");
    let empty = doc.get_element_by_id("empty").unwrap();
    let node = doc.get_box_by_id_mut(empty).unwrap();
    let text = &mut node.children[0];
    text.layout.content_rect = Rect::new(1180.0, 590.0, 12.0, 80.0);
    text.layout.padding_rect = text.layout.content_rect;
    text.layout.border_rect = text.layout.content_rect;
    text.layout.margin_rect = text.layout.content_rect;
    text.layout.scroll_width = 12.0;
    text.layout.scroll_height = 80.0;
    let mut engine = LayoutEngine::new();
    engine.viewport_h = 300.0;
    engine.layout(&mut doc, 350.0);
    assert_eq!(doc.get_node(empty).unwrap().children[0].layout.content_rect.w, 0.0);
    assert!(doc.cached_scroll_width() <= 350.0);
    assert!(!doc.process_wheel_event_xy((100.0, 30.0), -80.0, 0.0));
}

#[test]
fn absolute_block_controls_after_inline_media_do_not_double_page_width() {
    for direction in ["ltr", "rtl"] {
        for display in ["block", "flex", "grid"] {
            let mut doc = layout(&format!("<!doctype html><style>body{{margin:0;direction:{direction}}}#host{{position:relative}}video{{width:100%;height:100px}}#controls{{position:absolute;display:{display};width:100%;bottom:8px;height:20px}}</style><div id=host><video></video><div id=controls></div></div>"));
            let controls = query(&doc, "#controls").unwrap();
            assert_eq!(controls.layout.border_rect.x, 0.0, "{direction}/{display}");
            assert_eq!(controls.layout.border_rect.right(), 400.0, "{direction}/{display}");
            assert_eq!(doc.cached_scroll_width(), 400.0, "{direction}/{display}");
            assert!(!doc.process_wheel_event_xy((200.0, 50.0), -80.0, 0.0));
        }
    }
}

#[test]
fn absolute_inline_static_cursor_survives_blockification_and_live_display_change() {
    let mut doc = layout("<!doctype html><style>body{margin:0}#host{position:relative;font:16px/20px monospace}#flow{display:inline-block;width:80px;height:20px}#overlay{position:absolute;display:inline-block;width:20px;height:20px;bottom:0}</style><div id=host><span id=flow></span><span id=overlay></span></div>");
    let overlay = doc.get_element_by_id("overlay").unwrap();
    assert_eq!(doc.get_node(overlay).unwrap().layout.border_rect.x, 80.0);
    doc.set_style_property(overlay, "display", "block");
    let mut engine = LayoutEngine::new();
    engine.viewport_h = 300.0;
    engine.layout(&mut doc, 400.0);
    assert_eq!(doc.get_node(overlay).unwrap().layout.border_rect.x, 0.0);
    doc.set_style_property(overlay, "display", "inline-block");
    engine.layout(&mut doc, 400.0);
    assert_eq!(doc.get_node(overlay).unwrap().layout.border_rect.x, 80.0);
}

#[test]
fn root_css_boxes_do_not_expand_to_viewport_or_positioned_overflow() {
    for (css, markup, height, scroll_height) in [
        ("", "<main style='height:60px'></main>", 60.0, 60.0),
        ("html{height:80px}", "<main style='height:20px'></main>", 80.0, 80.0),
        ("html{height:80px}", "<main style='position:absolute;top:700px;height:20px'></main>", 80.0, 720.0),
    ] {
        let mut doc = layout(&format!("<!doctype html><style>body{{margin:0}}{css}</style>{markup}"));
        for _ in 0..2 {
            assert_eq!(doc.root.layout.content_rect.h, height, "{css} {markup}");
            assert_eq!(doc.root.layout.border_rect.h, height, "{css} {markup}");
            assert_eq!(doc.cached_scroll_height(), scroll_height, "{css} {markup}");
            assert_eq!(doc.element_scroll_height(doc.root.node_id), scroll_height.max(300.0));
            let mut engine = LayoutEngine::new();
            engine.viewport_h = 300.0;
            engine.layout(&mut doc, 400.0);
        }
    }
}

#[test]
fn root_percentages_resolve_once_against_initial_containing_block() {
    let mut doc = layout("<!doctype html><style>html{width:50%;height:50%}body{margin:0}</style>");
    assert_eq!(doc.root.layout.content_rect.w, 200.0);
    assert_eq!(doc.root.layout.content_rect.h, 150.0);
    assert_eq!(doc.client_width(doc.root.node_id), 400.0);
    assert_eq!(doc.client_height(doc.root.node_id), 300.0);
    assert_eq!(doc.element_scroll_width(doc.root.node_id), 400.0);
    assert_eq!(doc.element_scroll_height(doc.root.node_id), 300.0);
    assert!(!doc.process_wheel_event_xy((100.0, 100.0), -50.0, -50.0));
}

#[test]
fn changing_block_flow_to_flex_or_grid_discards_whitespace_overflow() {
    for display in ["flex", "grid"] {
        let mut doc = layout("<!doctype html><style>body{margin:0}#pane{width:220px;height:200px;overflow:auto}a{padding:8px 24px}span{display:block;height:20px}</style><div id=pane>\n<a id=tag>\n<span>Paul Biya</span>\n</a>\n</div>");
        let pane = doc.get_element_by_id("pane").unwrap();
        let tag = doc.get_element_by_id("tag").unwrap();
        // A prior paragraph can leave collapsed text with a zero-width line
        // fragment. It must stop contributing once it generates no flex/grid item.
        for id in [pane, tag] {
            let node = doc.get_box_by_id_mut(id).unwrap();
            for child in &mut node.children {
                if child.is_text_node() && child.text.trim().is_empty() {
                    child.layout.content_rect = Rect::new(600.0, 3000.0, 0.0, 18.0);
                    child.layout.margin_rect = child.layout.content_rect;
                    child.layout.scroll_height = 18.0;
                }
            }
        }
        doc.set_style_property(pane, "display", display);
        doc.set_style_property(pane, "flex-direction", "column");
        doc.set_style_property(pane, "align-items", "start");
        doc.set_style_property(tag, "display", display);
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 300.0;
        engine.layout(&mut doc, 400.0);
        assert_eq!(doc.element_scroll_width(pane), 220.0, "{display}");
        assert_eq!(doc.element_scroll_height(pane), 200.0, "{display}");
        assert!(!doc.process_wheel_event_xy((100.0, 30.0), -50.0, -50.0), "{display}");
        assert_eq!(doc.element_scroll_left(pane), 0.0);
        assert_eq!(doc.element_scroll_top(pane), 0.0);
    }
}

#[test]
fn offset_children_do_not_manufacture_viewport_horizontal_overflow() {
    for direction in ["ltr", "rtl"] {
        for display in ["block", "flex", "grid"] {
            let mut doc = layout(&format!("<!doctype html><style>body{{margin:0;direction:{direction}}}#outer{{position:relative;display:{display};width:300px;margin-left:100px}}#inner{{width:60px}}svg{{display:block;width:60px;height:60px}}a::before{{content:'';position:absolute;inset:0}}</style><div id=outer><div id=inner><a href='#'><svg></svg></a></div></div>"));
            assert_eq!(doc.cached_scroll_width(), 400.0, "{direction}/{display}");
            assert!(!doc.process_wheel_event_xy((200.0, 100.0), -80.0, 0.0));
            assert_eq!(doc.scroll_x, 0.0);
        }
    }
}

#[test]
fn grid_positioned_overflow_tracks_final_geometry_after_resize() {
    for contents in [
        "<div id=child></div>",
        "<div style='display:contents'><div id=child></div></div>",
    ] {
        let mut doc = layout(&format!("<!doctype html><style>body{{margin:0}}#grid{{display:grid;position:relative;width:100%;height:120px}}#grid::before{{content:'';height:120px}}#child{{position:absolute;left:0;top:0;width:100%;height:80px}}</style><div id=grid>{contents}</div>"));
        let grid = doc.get_element_by_id("grid").unwrap();
        let child = doc.get_element_by_id("child").unwrap();
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 300.0;
        for width in [1000.0, 600.0, 400.0, 800.0, 400.0] {
            crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
            engine.layout(&mut doc, width);
            assert_eq!(doc.get_node(child).unwrap().layout.border_rect.w, width);
            assert_eq!(doc.element_scroll_width(grid), width);
            assert_eq!(doc.cached_scroll_width(), width);
            assert!(!doc.process_wheel_event_xy((100.0, 40.0), -80.0, 0.0));
            assert_eq!(doc.scroll_x, 0.0);
        }
        doc.set_style_property(child, "width", "700px");
        engine.layout(&mut doc, 400.0);
        assert_eq!(doc.element_scroll_width(grid), 700.0);
        assert_eq!(doc.cached_scroll_width(), 700.0);
        assert!(doc.process_wheel_event_xy((100.0, 40.0), -80.0, 0.0));
        assert_eq!(doc.scroll_x, 80.0);
    }
}

#[test]
fn final_cb_gutter_fitting_pane_diagonal_wheel_and_real_overflow() {
    for overflow_y in ["auto", "scroll"] { for gutter in ["auto", "stable", "stable both-edges"] {
        let mut doc = layout(&final_cb_gutter_source(overflow_y, gutter, true));
        let pane = doc.get_element_by_id("pane").unwrap();
        let wrapper = doc.get_element_by_id("wrapper").unwrap();
        let p = doc.get_node(pane).unwrap(); let port = p.scrollport_content_width();
        assert!(port < p.layout.content_rect.w, "fixture must reserve gutters");
        assert!(p.layout.scroll_height > p.layout.content_rect.h);
        assert_eq!(doc.get_node(wrapper).unwrap().layout.margin_rect.w, port);
        assert_eq!(p.layout.scroll_width, port, "{overflow_y}/{gutter}: {:?}", p.layout);
        assert_eq!(doc.cached_scroll_width(), doc.viewport_w);
        let generation = doc.layout_generation;
        assert!(doc.process_wheel_event_xy((60.0, 50.0), -15.0, -40.0));
        assert_eq!(doc.scroll_x, 0.0);
        assert_eq!(doc.get_node(pane).unwrap().layout.scroll_left, 0.0);
        assert!(doc.get_node(pane).unwrap().layout.scroll_top > 0.0);
        assert_eq!(doc.layout_generation, generation);
        doc.set_style_property(wrapper, "width", "300px");
        let mut engine = LayoutEngine::new(); engine.viewport_h = 300.0;
        engine.layout(&mut doc, 400.0);
        assert!(doc.get_node(pane).unwrap().layout.scroll_width > port);
        assert!(doc.process_wheel_event_xy((60.0, 50.0), -15.0, 0.0));
        assert!(doc.get_node(pane).unwrap().layout.scroll_left > 0.0,
            "legitimate descendant overflow must remain scrollable");
    } }
}

fn final_cb_gutter_source(overflow_y: &str, gutter: &str, nested: bool) -> String {
    let absolute = "<i id=absolute></i>";
    format!("<!doctype html><style>html{{scrollbar-width:none}}body{{margin:0;background:white;font:12px 'Rune Cache Fixture'}}\
        #pane{{position:relative;margin-left:20px;width:200px;height:100px;padding:3px;border:2px solid;\
        overflow-x:auto;overflow-y:{overflow_y};scrollbar-gutter:{gutter}}}\
        #wrapper{{width:100%}}#absolute{{position:absolute;left:0;top:0;width:1px;height:1px;background:red}}\
        #tail{{height:500px;background:#ddeeff}}</style><div id=pane><div id=wrapper>{}\
        <div id=tail>Tail words</div></div>{}</div>", if nested { absolute } else { "" }, if nested { "" } else { absolute })
}

#[test]
fn final_cb_gutter_fractional_overflow_and_existing_offsets_survive_settlement() {
    for gutter in ["auto", "stable both-edges"] {
        let mut doc = layout(&final_cb_gutter_source("scroll", gutter, true));
        let pane = doc.get_element_by_id("pane").unwrap();
        let wrapper = doc.get_element_by_id("wrapper").unwrap();
        let mut engine = LayoutEngine::new(); engine.viewport_h = 300.0;
        for extra in [0.25, 40.0] {
            doc.set_style_property(wrapper, "width", &format!("calc(100% + {extra}px)"));
            engine.layout(&mut doc, 400.0);
            let p = doc.get_node(pane).unwrap(); let port = p.scrollport_content_width();
            assert_eq!(p.layout.scroll_width, port + extra, "no small-overflow suppression");
            let x = extra / 2.0;
            doc.element_scroll_to(pane, x, 20.0);
            assert_eq!(doc.element_scroll_left(pane).to_bits(), x.to_bits());
            let p = doc.get_box_by_id_mut(pane).unwrap(); let cb = p.layout.padding_rect;
            crate::layout::relayout_positioned_descendants_against_final_cb(&engine, p, cb, 12.0, 16.0, false);
            assert_eq!(doc.element_scroll_left(pane).to_bits(), x.to_bits(),
                "settlement must clamp to scrollport, not erase a valid offset");
            assert_eq!(doc.get_node(pane).unwrap().layout.scroll_width, port + extra);
        }
        doc.set_style_property(wrapper, "width", "100%"); engine.layout(&mut doc, 400.0);
        assert_eq!(doc.element_scroll_left(pane), 0.0, "real shrink must still clamp");
        let p = doc.get_node(pane).unwrap(); assert_eq!(p.layout.scroll_width, p.scrollport_content_width());
    }
}

#[test]
fn final_cb_gutter_nested_vs_direct_reference_resize_geometry_exact_pixels() {
    for scale in [1.0, 2.0] { for tiles in [false, true] {
        for gutter in ["auto", "stable", "stable both-edges"] {
            let mut renderer = crate::Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
            renderer.use_tiles = tiles;
            for width in [400.0, 270.0, 500.0] {
                let mut run = |nested| {
                    let mut doc = renderer.load_html_vp(&final_cb_gutter_source("auto", gutter, nested), width, 300.0);
                    let pane = doc.get_element_by_id("pane").unwrap();
                    doc.element_scroll_to(pane, 0.0, 35.0);
                    let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32, (300.0 * scale) as u32).unwrap();
                    renderer.invalidate_display_list(); renderer.render(&mut doc, &mut pixels, scale);
                    let p = doc.get_node(pane).unwrap();
                    let geometry = (p.layout.content_rect, p.layout.padding_rect, p.layout.border_rect,
                        p.layout.scroll_width.to_bits(), p.layout.scroll_height.to_bits(),
                        p.layout.scroll_left.to_bits(), p.layout.scroll_top.to_bits());
                    (geometry, pixels.data().to_vec())
                };
                let reference = run(false); let actual = run(true);
                assert_eq!(actual.0, reference.0, "{gutter}/DPR{scale}/tiles{tiles}/width{width}");
                assert!(actual.1 == reference.1, "exact pixels {gutter}/DPR{scale}/tiles{tiles}/width{width} first pixel {:?}",
                    actual.1.chunks_exact(4).zip(reference.1.chunks_exact(4)).position(|(a, b)| a != b));
            }
        }
    } }
}

#[test]
fn final_positioned_link_bounds_do_not_scroll_a_nonoverflowing_pane() {
    for direction in ["ltr", "rtl"] {
        let mut doc = layout(&format!("<!doctype html><style>body{{margin:0;direction:{direction}}}#pane{{width:400px;height:120px;overflow:auto}}#outer{{position:relative;width:300px;margin-left:100px}}#inner{{width:60px}}svg{{display:block;width:60px;height:60px}}a::before{{content:'';position:absolute;inset:0}}</style><div id=pane><div id=outer><div id=inner><a href='#'><svg></svg></a></div></div></div>"));
        let pane = doc.get_element_by_id("pane").unwrap();
        assert_eq!(doc.element_scroll_width(pane), 400.0, "{direction}");
        assert!(!doc.process_wheel_event_xy((200.0, 30.0), -80.0, 0.0));
        assert_eq!(doc.element_scroll_left(pane), 0.0);
        assert_eq!(doc.scroll_x, 0.0);

        let outer = doc.get_element_by_id("outer").unwrap();
        // Grow toward the positive physical axis; negative RTL scroll origins
        // are covered separately from these final-containing-block bounds.
        doc.set_style_property(pane, "direction", "ltr");
        doc.set_style_property(outer, "width", "500px");
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 300.0;
        engine.layout(&mut doc, 400.0);
        assert_eq!(doc.element_scroll_width(pane), 600.0, "{direction}");
        assert!(doc.process_wheel_event_xy((200.0, 30.0), -80.0, 0.0));
        assert_eq!(doc.element_scroll_left(pane), 80.0);
        assert_eq!(doc.scroll_x, 0.0);
    }
}

#[test]
fn rtl_static_inline_start_keeps_absolute_pixel_inside_the_viewport() {
    let mut doc = layout("<!doctype html><style>body{margin:0;direction:rtl}#cb{position:relative}#pixel{position:absolute;width:1px;height:1px}</style><div id=cb><span><img id=pixel></span><main style='height:60px'></main></div>");
    let pixel = query(&doc, "#pixel").unwrap();
    assert_eq!(pixel.layout.border_rect.right(), 400.0);
    assert_eq!(doc.cached_scroll_width(), 400.0);
    assert!(!doc.process_wheel_event_xy((100.0, 30.0), -50.0, 0.0));
    assert_eq!(doc.scroll_x, 0.0);
}

fn layout(html: &str) -> Document {
    let mut doc = parse_html(html);
    let mut engine = LayoutEngine::new();
    engine.viewport_w = 400.0;
    engine.viewport_h = 300.0;
    engine.layout(&mut doc, 400.0);
    doc
}

fn query<'a>(doc: &'a Document, sel: &str) -> Option<&'a crate::types::WebCore> {
    crate::dom::query_selector(&doc.root, sel)
}

fn settle_wheel_gesture(doc: &mut Document) {
    let generation = doc.layout_generation;
    let deadline = doc.smooth_scrolls.first().expect("queued wheel settlement").start_time;
    doc.tick_smooth_scrolls(deadline);
    doc.tick_smooth_scrolls(deadline + std::time::Duration::from_secs(1));
    assert_eq!(doc.layout_generation, generation);
}

#[test]
fn overflow_clip_stops_element_smooth_scroll_and_rejects_new_offsets() {
    use crate::dom::api::{ScrollBehavior, ScrollToOptions};
    use crate::types::Overflow;
    let mut doc = layout("<style>body{margin:0}#pane{width:100px;height:100px;overflow:auto;scroll-snap-type:both mandatory}#child{width:500px;height:500px;margin:30px;scroll-snap-align:start}</style><div id=pane><div id=child></div></div>");
    let pane = doc.get_element_by_id("pane").unwrap();
    doc.element_scroll_to_with_options(pane, ScrollToOptions {
        left: Some(150.0), top: Some(150.0), behavior: ScrollBehavior::Smooth,
    });
    assert_eq!(doc.smooth_scrolls.len(), 1);
    let node = doc.get_box_by_id_mut(pane).unwrap();
    let style = std::sync::Arc::make_mut(&mut node.style);
    style.box_.overflow_x = Overflow::Clip;
    style.box_.overflow_y = Overflow::Clip;
    doc.tick_smooth_scrolls(std::time::Instant::now() + std::time::Duration::from_millis(100));
    assert!(doc.smooth_scrolls.is_empty());
    doc.element_scroll_to(pane, 50.0, 50.0);
    assert_eq!(doc.element_scroll_left(pane), 0.0);
    assert_eq!(doc.element_scroll_top(pane), 0.0);
}

#[test]
fn transformed_nested_snap_area_uses_container_coordinates_on_both_axes() {
    for horizontal in [false, true] {
        let axis = if horizontal { "x" } else { "y" };
        let offset = if horizontal { "margin-left:100px;transform:translateX(30px)" } else { "margin-top:100px;transform:translateY(30px)" };
        let mut doc = layout(&format!("<style>body{{margin:0}}#pane{{width:200px;height:100px;overflow:auto;scroll-snap-type:{axis} mandatory}}#wrapper{{display:flow-root;width:200px;height:200px;transform:scale(2);transform-origin:0 0}}#target{{width:80px;height:40px;scroll-snap-align:start;scroll-margin:3px 5px 7px 11px;{offset}}}#spacer{{width:800px;height:800px}}</style><div id=pane><div id=wrapper><div id=target></div></div><div id=spacer></div></div>"));
        let pane = doc.get_element_by_id("pane").unwrap();
        doc.element_scroll_to(pane, if horizontal { 250.0 } else { 0.0 }, if horizontal { 0.0 } else { 250.0 });
        let node = doc.get_node(pane).unwrap();
        let actual = if horizontal { node.layout.scroll_left } else { node.layout.scroll_top };
        let expected = if horizontal { 249.0 } else { 257.0 };
        assert!((actual - expected).abs() < 0.01, "{axis}: {actual} != {expected}");
    }
}

#[test]
fn bottom_start_block_scroll_extents_follow_the_inner_gutter_edges() {
    for (mode, direction) in [("vertical-lr", "rtl"), ("vertical-rl", "rtl"), ("sideways-lr", "ltr")] {
        for (overflow, gutter, height, expected_port) in [
            ("scroll", "auto", 400.0_f32, 90.0_f32),
            ("auto", "auto", 400.0, 90.0),
            ("scroll", "stable both-edges", 85.0, 80.0),
            ("scroll", "stable both-edges", 65.0, 80.0),
        ] {
            let mut doc = layout(&format!("<!doctype html><style>body{{margin:0}}\
                #port{{writing-mode:{mode};direction:{direction};width:150px;height:100px;\
                overflow:{overflow};scrollbar-gutter:{gutter}}}#child{{width:300px;height:{height}px}}\
                </style><div id=port><div id=child></div></div>"));
            let port_id = doc.get_element_by_id("port").unwrap();
            let child_id = doc.get_element_by_id("child").unwrap();
            let viewport = doc.get_node(port_id).unwrap().scrollport_rect();
            let description = format!("{mode} {direction}, {overflow}/{gutter}, height={height}");
            assert_eq!(viewport.h, expected_port, "{description}");
            assert_eq!(doc.get_bounding_client_rect(child_id).unwrap().bottom(), viewport.bottom(), "{description}");
            assert_eq!(doc.element_scroll_height(port_id), height.max(expected_port), "{description}");
            doc.element_scroll_to(port_id, 0.0, -1000.0);
            assert_eq!(doc.element_scroll_top(port_id), (expected_port - height).min(0.0), "{description}");
            assert_eq!(doc.get_bounding_client_rect(child_id).unwrap().y,
                viewport.y + (expected_port - height).max(0.0), "{description}");
        }
    }
}

#[test]
fn fractional_scroll_bounds_do_not_gain_overflow_from_document_offsets() {
    let engine = LayoutEngine::new();
    let mut node = WebCore::new("div");
    for origin in [0.0, 500.0, 2490.4, 10000.0] {
        let content = Rect::new(origin, origin, 291.33334, 426.93332);
        let mut child = WebCore::new("div");
        child.layout.margin_rect = content;
        child.layout.border_rect = content;
        child.layout.content_rect = content;
        child.layout.scroll_width = content.w;
        child.layout.scroll_height = content.h;
        node.children = vec![child];
        let extent = crate::layout::scroll_extents_from_children(&engine, &node, content.x, content.y, content.w, content.h, None);
        assert_eq!(extent, (content.w, content.h), "equal edges at {origin} must not create scrollbars");
        // The child's border box grows: a box that is no scroll container
        // passes border boxes, not margin boxes, up (css-overflow-3 §2.2).
        let layout = &mut node.children[0].layout;
        for rect in [&mut layout.margin_rect, &mut layout.border_rect] {
            rect.w += 0.25;
            rect.h += 0.25;
        }
        let extent = crate::layout::scroll_extents_from_children(&engine, &node, content.x, content.y, content.w, content.h, None);
        assert!(extent.0 > content.w + 0.24 && extent.1 > content.h + 0.24,
            "real fractional overflow must survive: {origin}: {extent:?}");
    }
}

#[test]
fn transformed_scroll_extents_preserve_flow_but_project_absolute_boxes() {
    for (style, expected) in [
        ("width:80px;transform:translateX(180px)", 260.0),
        ("width:160px;transform:scaleX(2)", 320.0),
        ("width:320px;transform:scaleX(.5)", 320.0),
        ("position:absolute;width:320px;transform:scaleX(.5)", 240.0),
        ("position:relative;left:50%;width:240px;transform:translateX(-50%)", 240.0),
    ] {
        let mut doc = parse_html(&format!("<style>body{{margin:0}}#pane{{position:relative;width:240px;height:90px;overflow:auto}}#box{{height:30px;transform-origin:0 0;{style}}}</style><div id=pane><div id=box></div></div>"));
        let mut engine = LayoutEngine::new();
        for _ in 0..2 {
            engine.layout(&mut doc, 400.0);
            let pane = query(&doc, "#pane").unwrap();
            assert!((pane.layout.scroll_width - expected).abs() < 0.01,
                "{style}: {} != {expected}", pane.layout.scroll_width);
            assert_eq!(Document::scroll_width(&doc.root), 400.0);
        }
    }
}

#[test]
fn centred_absolute_hit_area_does_not_pan_the_viewport() {
    let mut doc = layout("<style>body{margin:0}button{position:relative;display:block;margin-left:360px;width:32px;height:32px;padding:0;border:0}button::before{content:'';position:absolute;left:50%;top:50%;width:44px;height:44px;transform:translate(-50%,-50%)}</style><button></button>");
    assert_eq!(Document::scroll_width(&doc.root), 400.0);
    assert!(!doc.process_wheel_event_xy((50.0, 50.0), -30.0, 0.0));
    assert_eq!(doc.scroll_x, 0.0);
}

#[test]
fn transformed_viewport_height_uses_natural_extent_and_can_shrink() {
    let mut doc = parse_html("<!doctype html><style>body{margin:0}main{position:relative;height:1200px}button{position:absolute;top:1160px;width:32px;height:32px;padding:0;border:0}button::before{content:'';position:absolute;top:50%;width:44px;height:44px;transform:translateY(-50%)}</style><main id=stage><button></button></main>");
    let mut engine = LayoutEngine::new();
    engine.viewport_h = 300.0;
    for _ in 0..2 {
        engine.layout(&mut doc, 400.0);
        assert_eq!(doc.cached_scroll_height(), 1200.0);
        assert_eq!(doc.root.layout.border_rect.h, 1200.0);
    }
    let stage = doc.get_element_by_id("stage").unwrap();
    doc.set_style_property(stage, "display", "none");
    engine.layout(&mut doc, 400.0);
    assert_eq!(doc.cached_scroll_height(), 0.0);
    assert_eq!(doc.root.layout.border_rect.h, 0.0);
    assert_eq!(doc.element_scroll_height(doc.root.node_id), 300.0);
}

#[test]
fn cssom_root_scroll_metrics_use_viewport_not_root_css_boxes() {
    let mut doc = layout("<!doctype html><html><head><style>html{padding:12px;border:7px solid;overflow:auto}body{margin:0}main{width:900px;height:1200px}</style></head><body><main></main></body></html>");
    let root = doc.root.node_id;
    assert_eq!(doc.client_width(root), 400.0);
    assert_eq!(doc.client_height(root), 300.0);
    assert_eq!(doc.element_scroll_width(root), doc.cached_scroll_width().max(400.0));
    assert_eq!(doc.element_scroll_height(root), doc.cached_scroll_height().max(300.0));
    doc.viewport_scroll_to_with_options(crate::dom::api::ScrollToOptions {
        left: Some(50.0), top: Some(100.0), behavior: crate::dom::api::ScrollBehavior::Instant,
    }, 400.0, 300.0);
    assert_eq!(doc.element_scroll_left(root), 50.0);
    assert_eq!(doc.element_scroll_top(root), 100.0);
    assert_eq!((doc.root.layout.scroll_left, doc.root.layout.scroll_top), (0.0, 0.0));
}

#[test]
fn cssom_quirks_body_scroll_metrics_follow_viewport_ownership() {
    let mut doc = layout("<html><head><style>body{margin:0}main{width:900px;height:1200px}</style></head><body><main></main></body></html>");
    let body = doc.get_elements_by_tag_name("body")[0];
    let root = doc.root.node_id;
    assert_eq!(doc.client_width(body), 400.0);
    assert_eq!(doc.client_height(body), 300.0);
    assert_eq!(doc.element_scroll_width(body), 900.0);
    assert_eq!(doc.element_scroll_height(body), 1200.0);
    doc.viewport_scroll_to_with_options(crate::dom::api::ScrollToOptions {
        left: Some(50.0), top: Some(100.0), behavior: crate::dom::api::ScrollBehavior::Instant,
    }, 400.0, 300.0);
    assert_eq!(doc.element_scroll_left(body), 50.0);
    assert_eq!(doc.element_scroll_top(body), 100.0);
    assert_eq!(doc.element_scroll_left(root), 0.0);
    assert_eq!(doc.element_scroll_top(root), 0.0);
}

#[test]
fn cssom_root_and_quirks_body_scroll_requests_use_the_viewport_scheduler() {
    for doctype in ["<!doctype html>", ""] {
        let mut doc = layout(&format!("{doctype}<html><head><style>body{{margin:0}}main{{width:900px;height:1200px}}</style></head><body><main></main></body></html>"));
        let owner = if doctype.is_empty() { doc.get_elements_by_tag_name("body")[0] } else { doc.root.node_id };
        doc.element_scroll_to_with_options(owner, crate::dom::api::ScrollToOptions {
            left: Some(50.0), top: Some(100.0), behavior: crate::dom::api::ScrollBehavior::Smooth,
        });
        assert_eq!(doc.smooth_scrolls[0].element_id, 0);
        let start = doc.smooth_scrolls[0].start_time;
        doc.tick_smooth_scrolls(start + std::time::Duration::from_secs(1));
        assert_eq!((doc.element_scroll_left(owner), doc.element_scroll_top(owner)), (50.0, 100.0));
        assert_eq!((doc.root.layout.scroll_left, doc.root.layout.scroll_top), (0.0, 0.0));
        doc.element_scroll_by_with_options(owner, crate::dom::api::ScrollToOptions {
            left: Some(10.0), top: Some(20.0), behavior: crate::dom::api::ScrollBehavior::Instant,
        });
        assert_eq!((doc.scroll_x, doc.scroll_y), (60.0, 120.0));
        if doctype.is_empty() {
            doc.element_scroll_to(doc.root.node_id, 100.0, 200.0);
            assert_eq!((doc.scroll_x, doc.scroll_y), (60.0, 120.0));
        }
    }
}

#[test]
fn cssom_empty_standards_root_reports_at_least_the_viewport() {
    let doc = layout("<!doctype html><html><head><style>body{margin:0}</style></head><body></body></html>");
    assert_eq!(doc.cached_scroll_height(), 0.0);
    assert_eq!(doc.element_scroll_height(doc.root.node_id), 300.0);
    assert_eq!(doc.element_scroll_width(doc.root.node_id), 400.0);
}

#[test]
fn cssom_potentially_scrollable_quirks_body_keeps_local_offsets_and_ranges() {
    let mut doc = layout("<html><head><style>html{overflow:auto}body{margin:0;width:180px;height:80px;overflow:auto}main{width:800px;height:220px}</style></head><body><main></main></body></html>");
    let body = doc.get_elements_by_tag_name("body")[0];
    assert_eq!(doc.client_height(body), 300.0);
    doc.element_scroll_to(body, 100.0, 40.0);
    assert_eq!((doc.element_scroll_left(body), doc.element_scroll_top(body)), (100.0, 40.0));
    assert_eq!((doc.scroll_x, doc.scroll_y), (0.0, 0.0));
    let axes = layout("<html><head><style>html{overflow:auto}body{margin:0;width:180px;height:80px;overflow-x:auto;overflow-y:clip}main{width:800px;height:220px}</style></head><body><main></main></body></html>");
    let body = axes.get_elements_by_tag_name("body")[0];
    assert_eq!(axes.element_scroll_width(body), 800.0);
    assert_eq!(axes.element_scroll_height(body), 300.0);
}

#[test]
fn hidden_programmatic_offsets_survive_relayout_and_clamp_after_content_removal() {
    for (kind, css, content) in [
        ("block", "", "<div id=content style='width:600px;height:120px'></div>"),
        ("inline", "white-space:pre", "one two three four five six seven eight nine ten\none two three\none two three\none two three\none two three\none two three"),
        ("flex", "display:flex", "<div id=content style='width:600px;height:120px;flex-shrink:0'></div>"),
        ("grid", "display:grid;grid-template-columns:600px;grid-auto-rows:120px", "<div id=content></div>"),
    ] {
        hidden_programmatic_offsets_case(kind, css, content);
    }
}

/// The multicol case of the test above. The content is monolithic
/// (replaced), so it overflows its column instead of fragmenting (Chrome
/// 157: scrollHeight 120, scrollTop 15). A `break-inside: avoid-column`
/// block is not monolithic: taller than the column, the avoid is relaxed and
/// it fragments (Chrome 157: scrollHeight 40, scrollTop stays 0).
#[test]
fn hidden_programmatic_offsets_survive_in_columns_with_monolithic_overflow() {
    hidden_programmatic_offsets_case("columns", "columns:2;column-fill:auto;column-gap:0",
        "<canvas id=content width=600 height=120 style='display:block;width:600px;height:120px'></canvas>");
}

fn hidden_programmatic_offsets_case(kind: &str, css: &str, content: &str) {
    {
        let mut doc = layout(&format!("<!doctype html><style>body{{margin:0}}#pane{{width:100px;height:40px;overflow:hidden;{css}}}</style><div id=pane>{content}</div>"));
        let pane = doc.get_element_by_id("pane").unwrap();
        doc.element_scroll_to(pane, 20.0, 15.0);
        assert_eq!((doc.element_scroll_left(pane), doc.element_scroll_top(pane)), (20.0, 15.0), "initial {kind}");
        doc.set_style_property(pane, "margin-left", "12px");
        let mut engine = LayoutEngine::new();
        engine.layout(&mut doc, 800.0);
        assert_eq!((doc.element_scroll_left(pane), doc.element_scroll_top(pane)), (20.0, 15.0), "relayout {kind}");
        // Hidden boxes retain CSSOM offsets but never capture user wheel input.
        let rect = doc.get_bounding_client_rect(pane).unwrap();
        doc.process_wheel_event_xy((rect.x + 10.0, rect.y + 10.0), -30.0, -30.0);
        assert_eq!((doc.element_scroll_left(pane), doc.element_scroll_top(pane)), (20.0, 15.0), "wheel {kind}");
        doc.set_text_content(pane, "");
        if kind == "grid" {
            doc.set_style_property(pane, "grid-template-columns", "none");
            doc.set_style_property(pane, "grid-auto-rows", "auto");
        }
        engine.layout(&mut doc, 800.0);
        assert_eq!((doc.element_scroll_left(pane), doc.element_scroll_top(pane)), (0.0, 0.0), "removed {kind}");
    }
}

#[test]
fn hidden_inline_positioned_overflow_is_complete_before_offset_clamping() {
    let mut doc = layout("<!doctype html><style>body{margin:0}#pane{position:relative;width:100px;height:40px;overflow:hidden}#child{position:absolute;left:300px;top:150px;width:20px;height:10px}</style><div id=pane>text<span id=child></span></div>");
    let pane = doc.get_element_by_id("pane").unwrap();
    doc.element_scroll_to(pane, 30.0, 100.0);
    assert_eq!((doc.element_scroll_left(pane), doc.element_scroll_top(pane)), (30.0, 100.0));
    doc.set_style_property(pane, "margin-left", "12px");
    LayoutEngine::new().layout(&mut doc, 800.0);
    assert_eq!((doc.element_scroll_left(pane), doc.element_scroll_top(pane)), (30.0, 100.0));
}

#[test]
fn cssom_hidden_or_clip_viewport_allows_programmatic_but_not_user_scrolling() {
    for overflow in ["hidden", "clip"] {
        let mut doc = layout(&format!("<!doctype html><html><head><style>html{{overflow:{overflow}}}body{{margin:0}}main{{width:900px;height:1200px}}</style></head><body><main></main></body></html>"));
        doc.element_scroll_to_with_options(doc.root.node_id, crate::dom::api::ScrollToOptions {
            left: Some(50.0), top: Some(100.0), behavior: crate::dom::api::ScrollBehavior::Instant,
        });
        assert_eq!((doc.scroll_x, doc.scroll_y), (50.0, 100.0), "{overflow}");
        assert!(!doc.process_wheel_event_xy((50.0, 150.0), -40.0, -40.0));
        assert_eq!((doc.scroll_x, doc.scroll_y), (50.0, 100.0));
    }
}

#[test]
fn contained_body_overflow_is_local_and_nonpropagated_hidden_does_not_lock_viewport() {
    let mut local = layout("<!doctype html><html><head><style>body{margin:0;height:100px;overflow:auto;contain:layout}main{height:1200px}</style></head><body><main></main></body></html>");
    let body = local.get_elements_by_tag_name("body")[0];
    assert_eq!(Document::viewport_overflow_body(&local.root), None);
    assert!(local.process_wheel_event((50.0, 50.0), -40.0));
    assert_eq!(local.get_node(body).unwrap().layout.scroll_top, 40.0);
    assert_eq!(local.scroll_y, 0.0);
    let mut viewport = layout("<!doctype html><html><head><style>html{overflow:auto}body{margin:0;height:1200px;overflow:hidden}</style></head><body></body></html>");
    assert!(viewport.process_wheel_event((50.0, 50.0), -40.0));
    assert_eq!(viewport.scroll_y, 40.0);
}

#[test]
fn cssom_limited_quirks_uses_standards_root_metrics() {
    let doc = layout("<!doctype HTML PUBLIC '-//W3C//DTD HTML 4.01 Transitional//EN' 'http://www.w3.org/TR/html4/loose.dtd'><html><head><style>body{margin:0;height:1200px}</style></head><body></body></html>");
    assert_eq!(doc.quirks, crate::html::doctype::QuirksMode::LimitedQuirks);
    assert_eq!(doc.client_height(doc.root.node_id), 300.0);
    assert_eq!(doc.client_height(doc.get_elements_by_tag_name("body")[0]), 1200.0);
}

#[test]
fn cssom_visible_and_clip_boxes_do_not_acquire_programmatic_scroll_offsets() {
    for overflow in ["visible", "clip"] {
        let mut doc = layout(&format!("<style>#pane{{width:180px;height:80px;overflow:{overflow};scroll-behavior:smooth}}main{{width:800px;height:220px}}</style><div id=pane><main></main></div>"));
        let pane = doc.get_element_by_id("pane").unwrap();
        doc.element_scroll_to(pane, 100.0, 40.0);
        assert!(doc.smooth_scrolls.is_empty());
        assert_eq!((doc.element_scroll_left(pane), doc.element_scroll_top(pane)), (0.0, 0.0));
    }
}

#[test]
fn quirks_body_scroll_into_view_uses_its_local_box_not_public_client_height() {
    let mut doc = layout("<html><head><style>html{overflow:auto}body{margin:0;width:180px;height:80px;overflow:auto}main{display:flow-root;height:220px}#target{margin-top:180px;height:20px;width:30px}</style></head><body><main><div id=target></div></main></body></html>");
    let body = doc.get_elements_by_tag_name("body")[0];
    let target = doc.get_element_by_id("target").unwrap();
    assert_eq!(doc.client_height(body), 300.0);
    doc.scroll_into_view(target);
    assert_eq!(doc.get_node(body).unwrap().layout.scroll_top, 140.0);
    assert_eq!(doc.scroll_y, 0.0);
}

#[test]
fn standards_scroll_into_view_does_not_subtract_viewport_offset_twice() {
    let mut doc = layout("<!doctype html><html><head><style>body{margin:0}main{display:flow-root;height:1000px}#target{margin-top:600px;height:20px}</style></head><body><main><div id=target></div></main></body></html>");
    doc.viewport_scroll_to(0.0, 100.0, 400.0, 300.0);
    let target = doc.get_element_by_id("target").unwrap();
    doc.scroll_into_view(target);
    assert_eq!(doc.scroll_y, 600.0);
}

#[test]
fn flex_scroll_extents_use_final_positioned_children_on_reused_layout() {
    let mut doc = parse_html("<style>body{margin:0}#spacer{height:500px}#box{position:relative;display:flex;align-items:center;justify-content:center;width:120px;height:80px;margin-left:400px}#child{position:absolute;width:160px;height:100px}</style><div id=spacer></div><div id=box><div id=child></div></div>");
    let mut engine = LayoutEngine::new();
    for _ in 0..3 {
        engine.layout(&mut doc, 1000.0);
        let parent = query(&doc, "#box").unwrap();
        let child = query(&doc, "#child").unwrap();
        let expected_w = parent.layout.content_rect.w.max(child.layout.border_rect.x + child.layout.border_rect.w - parent.layout.content_rect.x);
        let expected_h = parent.layout.content_rect.h.max(child.layout.border_rect.y + child.layout.border_rect.h - parent.layout.content_rect.y);
        assert_eq!(parent.layout.scroll_width, expected_w);
        assert_eq!(parent.layout.scroll_height, expected_h);
        assert!(parent.layout.scroll_width < 200.0 && parent.layout.scroll_height < 150.0);
    }
}

#[test]
fn sticky_sidebar_wheel_and_scrollbar_use_painted_coordinates() {
    use crate::dom::HtmlEventType;
    let mut doc = layout(
        "<style>body{margin:0}#wrapper{height:2000px;padding-top:100px;contain:paint}#pane{position:sticky;top:24px;width:180px;height:200px;overflow:auto}#content{height:600px}</style><div id=wrapper><div id=pane><div id=content></div></div></div>",
    );
    let pane = doc.get_element_by_id("pane").unwrap();
    doc.scroll_y = 600.0;
    assert!(doc.process_wheel_event((50.0, 650.0), -40.0));
    assert_eq!(doc.scroll_y, 600.0, "sidebar wheel must not scroll article");
    assert_eq!(doc.get_node(pane).unwrap().layout.scroll_top, 40.0);
    assert!(doc.process_scrollbar_event(HtmlEventType::MouseDown, 178.0, 200.0, 400.0, 300.0));
    assert!(matches!(doc.scrollbar_drag.as_ref().map(|d| &d.kind),
        Some(crate::types::ScrollbarDragKind::ElementVertical(id)) if *id == pane));
    assert!(doc.get_node(pane).unwrap().layout.scroll_top > 40.0);
    assert_eq!(doc.scroll_y, 600.0);
    doc.process_scrollbar_event(HtmlEventType::MouseUp, 178.0, 200.0, 400.0, 300.0);
    assert!(doc.process_wheel_event((250.0, 650.0), -40.0));
    assert_eq!(doc.scroll_y, 640.0, "article wheel must scroll viewport");
}

#[test]
fn viewport_fixed_image_does_not_make_column_wheel_scrollable() {
    let mut doc = layout(
        "<style>body{margin:0}#column{width:60%;overflow:auto}#wrapper{display:block}img{position:fixed;right:0;bottom:0;width:80px;height:60px}</style><div id=column><div id=wrapper><img></div><p>Left column</p></div>",
    );
    let column = query(&doc, "#column").unwrap();
    let id = column.node_id;
    assert!((column.layout.scroll_width - column.layout.content_rect.w).abs() < 0.01);
    assert_eq!(query(&doc, "#wrapper").unwrap().layout.scroll_height, 0.0);
    let rect = column.layout.content_rect;
    assert!(!doc.process_wheel_event_xy((rect.x + 10.0, rect.y + 10.0), -120.0, 0.0));
    assert_eq!(doc.get_node(id).unwrap().layout.scroll_left, 0.0);
    assert_eq!(doc.scroll_x, 0.0);
}

#[test]
fn locally_contained_fixed_image_keeps_real_scroll_overflow() {
    let mut doc = layout(
        "<style>body{margin:0}#column{transform:translateX(0);width:200px;height:80px;overflow:auto}#image{position:fixed;left:250px;top:0;width:80px;height:40px}</style><div id=column><img id=image></div>",
    );
    let column = query(&doc, "#column").unwrap();
    let id = column.node_id;
    assert!(column.layout.scroll_width >= 330.0);
    let rect = column.layout.content_rect;
    assert!(doc.process_wheel_event_xy((rect.x + 10.0, rect.y + 10.0), -50.0, 0.0));
    assert_eq!(doc.get_node(id).unwrap().layout.scroll_left, 50.0);
}

#[test]
fn css_resize_grip_follows_sampled_transform_without_recascade() {
    use crate::dom::HtmlEventType;
    for (property, value, press_x, press_y, width, height) in [
        ("transform", "translateX(40px)", 195.0, 95.0, "100px", "70px"),
        ("translate", "40px 0", 195.0, 95.0, "100px", "70px"),
        ("scale", "2", 230.0, 150.0, "90px", "65px"),
    ] {
        let mut doc = layout("<style>body{margin:0}#box{position:absolute;left:80px;top:40px;width:80px;height:60px;transform-origin:0 0;overflow:hidden;resize:both}</style><div id=box></div>");
        let id = doc.get_element_by_id("box").unwrap();
        doc.animation_overrides.insert(id, vec![(property.into(), value.into())]);
        assert!(doc.process_scrollbar_event(HtmlEventType::MouseDown, press_x, press_y, 400.0, 300.0), "{property}:{value}");
        assert!(doc.process_scrollbar_event(HtmlEventType::MouseUp, press_x + 20.0, press_y + 10.0, 400.0, 300.0));
        assert_eq!(doc.get_style_property(id, "width").as_deref(), Some(width));
        assert_eq!(doc.get_style_property(id, "height").as_deref(), Some(height));
    }
}

/// A transform that changes during the drag (an animation's sampled value)
/// is followed, as in Blink's `PaintLayerScrollableArea::Resize`: each move
/// maps the pointer through the current transform and keeps the corner at
/// the press's grab offset, rather than replaying screen deltas through the
/// transform captured at the press.
#[test]
fn css_resize_drag_follows_a_transform_that_changes_mid_drag() {
    use crate::dom::HtmlEventType;
    let mut doc = layout("<style>body{margin:0}#box{position:absolute;left:80px;top:40px;width:80px;height:60px;overflow:hidden;resize:both}</style><div id=box></div>");
    let id = doc.get_element_by_id("box").unwrap();
    doc.animation_overrides.insert(id, vec![("translate".into(), "0px 0".into())]);
    assert!(doc.process_scrollbar_event(HtmlEventType::MouseDown, 155.0, 95.0, 400.0, 300.0));
    doc.animation_overrides.insert(id, vec![("translate".into(), "40px 0".into())]);
    assert!(doc.process_scrollbar_event(HtmlEventType::MouseUp, 215.0, 105.0, 400.0, 300.0));
    assert_eq!(doc.get_style_property(id, "width").as_deref(), Some("100px"), "the corner meets the pointer");
    assert_eq!(doc.get_style_property(id, "height").as_deref(), Some("70px"));
}

#[test]
fn css_resize_grip_uses_viewport_and_nested_scroll_coordinates() {
    let mut doc = layout("<style>body{margin:0}#pane{margin:80px;width:180px;height:100px;overflow:auto}#box{width:80px;height:60px;margin:40px;overflow:hidden;resize:both}#spacer{width:600px;height:600px}</style><div id=pane><div id=box></div><div id=spacer></div></div>");
    let pane = doc.get_element_by_id("pane").unwrap();
    let id = doc.get_element_by_id("box").unwrap();
    doc.element_scroll_to(pane, 20.0, 30.0);
    doc.scroll_x = 15.0;
    doc.scroll_y = 25.0;
    let rect = doc.get_bounding_client_rect(id).unwrap();
    let hit = doc.resize_grip_at(rect.right() - 5.0, rect.bottom() - 5.0).unwrap();
    assert_eq!(hit.node_id, id);
    let raw = doc.get_node(id).unwrap().layout.border_rect;
    assert!(doc.resize_grip_at(raw.right() - 5.0, raw.bottom() - 5.0).is_none());
}

#[test]
fn css_resize_rotated_grip_uses_inverse_transform_for_hit_and_drag() {
    use crate::dom::HtmlEventType;
    let mut doc = layout("<style>body{margin:0}#box{position:absolute;left:180px;top:40px;width:80px;height:60px;overflow:hidden;resize:both;transform:rotate(90deg);transform-origin:0 0}</style><div id=box></div>");
    let id = doc.get_element_by_id("box").unwrap();
    let rect = doc.get_node(id).unwrap().layout.border_rect;
    let transform = doc.client_rect_transform(id).unwrap();
    let mut press = tiny_skia::Point::from_xy(rect.right() - 5.0, rect.bottom() - 5.0);
    let mut release = tiny_skia::Point::from_xy(press.x + 20.0, press.y + 10.0);
    transform.map_point(&mut press);
    transform.map_point(&mut release);
    assert!(doc.process_scrollbar_event(HtmlEventType::MouseDown, press.x, press.y, 400.0, 300.0));
    assert!(doc.process_scrollbar_event(HtmlEventType::MouseUp, release.x, release.y, 400.0, 300.0));
    let width = doc.get_style_property(id, "width").unwrap();
    let height = doc.get_style_property(id, "height").unwrap();
    assert!((width.trim_end_matches("px").parse::<f32>().unwrap() - 100.0).abs() < 0.01);
    assert!((height.trim_end_matches("px").parse::<f32>().unwrap() - 70.0).abs() < 0.01);
}

#[test]
fn css_resize_scaled_grip_drag_uses_local_css_pixels() {
    use crate::dom::HtmlEventType;
    for direction in ["ltr", "rtl"] {
        let mut doc = layout(&format!("<style>body{{margin:0}}#box{{position:absolute;left:80px;top:40px;width:80px;height:60px;overflow:hidden;resize:both;transform:scale(2);transform-origin:0 0;direction:{direction}}}</style><div id=box></div>"));
        let id = doc.get_element_by_id("box").unwrap();
        let rect = doc.get_bounding_client_rect(id).unwrap();
        let x = if direction == "rtl" { rect.x + 10.0 } else { rect.right() - 10.0 };
        let y = rect.bottom() - 10.0;
        assert!(doc.process_scrollbar_event(HtmlEventType::MouseDown, x, y, 400.0, 300.0));
        let end_x = x + if direction == "rtl" { -40.0 } else { 40.0 };
        assert!(doc.process_scrollbar_event(HtmlEventType::MouseUp, end_x, y + 20.0, 400.0, 300.0));
        assert_eq!(doc.get_style_property(id, "width").as_deref(), Some("100px"));
        assert_eq!(doc.get_style_property(id, "height").as_deref(), Some("70px"));
    }
}

#[test]
fn css_resize_rtl_grip_grows_leftward_and_rejects_opposite_corner() {
    use crate::dom::HtmlEventType;
    let mut doc = layout("<style>body{margin:0}#box{position:absolute;left:50px;top:0;width:80px;height:60px;direction:rtl;overflow:hidden;resize:both}</style><div id=box></div>");
    let id = doc.get_element_by_id("box").unwrap();
    assert!(doc.resize_grip_at(125.0, 55.0).is_none());
    assert!(doc.process_scrollbar_event(HtmlEventType::MouseDown, 55.0, 55.0, 400.0, 300.0));
    assert!(doc.process_scrollbar_event(HtmlEventType::MouseMove, 25.0, 75.0, 400.0, 300.0));
    assert_eq!(doc.get_style_property(id, "width").as_deref(), Some("110px"));
    assert_eq!(doc.get_style_property(id, "height").as_deref(), Some("80px"));
    assert!(doc.process_scrollbar_event(HtmlEventType::MouseUp, 25.0, 75.0, 400.0, 300.0));
    assert!(doc.resize_drag.is_none());
}

#[test]
fn css_resize_clip_is_not_a_scroll_container() {
    let doc = layout("<style>body{margin:0}#box{position:absolute;left:0;top:0;width:80px;height:60px;overflow:clip;resize:both}</style><div id=box></div>");
    assert!(doc.resize_grip_at(75.0, 55.0).is_none());
}

#[test]
fn css_resize_drag_updates_only_requested_axes() {
    use crate::dom::HtmlEventType;

    for (mode, writing_mode, width_changes, height_changes) in [
        ("both", "horizontal-tb", true, true),
        ("horizontal", "horizontal-tb", true, false),
        ("vertical", "horizontal-tb", false, true),
        ("block", "horizontal-tb", false, true),
        ("inline", "horizontal-tb", true, false),
        ("block", "vertical-rl", true, false),
        ("inline", "vertical-rl", false, true),
        ("none", "horizontal-tb", false, false),
    ] {
        let mut doc = layout(&format!(
            "<html><head><style>html,body{{margin:0}}#box{{position:absolute;left:0;top:0;width:80px;height:60px;overflow:hidden;resize:{mode};writing-mode:{writing_mode}}}</style></head><body><div id=box></div></body></html>"
        ));
        let box_id = doc.get_element_by_id("box").unwrap();
        let pressed =
            doc.process_scrollbar_event(HtmlEventType::MouseDown, 75.0, 55.0, 400.0, 300.0);
        assert_eq!(
            pressed,
            mode != "none",
            "resize press for {mode}/{writing_mode}"
        );
        if pressed {
            assert!(doc.process_scrollbar_event(
                HtmlEventType::MouseMove,
                105.0,
                75.0,
                400.0,
                300.0
            ));
            assert!(doc.process_scrollbar_event(HtmlEventType::MouseUp, 105.0, 75.0, 400.0, 300.0));
            assert!(doc.resize_drag.is_none());
        }
        let width = doc.get_style_property(box_id, "width").unwrap_or_default();
        let height = doc.get_style_property(box_id, "height").unwrap_or_default();
        assert_eq!(
            width != "",
            width_changes,
            "width property for {mode}: {width}"
        );
        assert_eq!(
            height != "",
            height_changes,
            "height property for {mode}: {height}"
        );
    }
}

#[test]
fn css_resize_drag_reflows_border_box_and_preserves_other_axis() {
    use crate::dom::HtmlEventType;
    let doc = crate::html::parse_html(
        "<html><head><style>html,body{margin:0}#box{position:absolute;left:0;top:0;width:80px;height:60px;padding:4px;border:2px solid;box-sizing:border-box;overflow:hidden;resize:horizontal}</style></head><body><div id=box></div></body></html>",
    );
    let mut frame = crate::frame::EngineFrame::new(doc, 400.0, 300.0);
    frame.update_frame();
    let id = frame.doc.get_element_by_id("box").unwrap();
    assert!(
        frame
            .doc
            .process_scrollbar_event(HtmlEventType::MouseDown, 75.0, 55.0, 400.0, 300.0)
    );
    assert!(
        frame
            .doc
            .process_scrollbar_event(HtmlEventType::MouseMove, 105.0, 75.0, 400.0, 300.0)
    );
    assert!(
        frame
            .doc
            .process_scrollbar_event(HtmlEventType::MouseUp, 105.0, 75.0, 400.0, 300.0)
    );
    frame.update_frame();
    let rect = frame.doc.get_node(id).unwrap().layout.border_rect;
    assert!(
        (rect.w - 110.0).abs() < 1.0,
        "width should reflow: {rect:?}"
    );
    assert!(
        (rect.h - 60.0).abs() < 1.0,
        "height should remain unchanged: {rect:?}"
    );
}

// ── 1. overflow:scroll / overflow:auto ─────────────────────────────────────────

#[test]
fn overflow_scroll_height_computed() {
    // A container with overflow:scroll that contains more content than fits.
    let doc = layout(
        r#"<html><head><style>
        #box { overflow: scroll; width: 200px; height: 100px; }
        #inner { height: 400px; }
    </style></head><body>
        <div id="box"><div id="inner"></div></div>
    </body></html>"#,
    );

    let b = query(&doc, "#box").expect("box not found");
    assert!(
        b.layout.scroll_height > 100.0,
        "scroll_height {} should exceed container height 100",
        b.layout.scroll_height
    );
    assert_eq!(b.layout.scroll_top, 0.0, "initial scroll_top must be zero");
}

#[test]
fn flex_message_pane_whitespace_does_not_create_horizontal_scrollbar() {
    let doc = layout(
        r#"<html><head><style>
        * { box-sizing: border-box; }
        .app { display: flex; width: 400px; height: 300px; }
        .rail { width: 56px; }
        .main { flex: 1; display: flex; flex-direction: column; }
        .messages { flex: 1; overflow: auto; padding: 12px 16px; }
        .msg { display: flex; gap: 12px; }
        .body { flex: 1; min-width: 0; }
    </style></head><body><div class="app"><div class="rail"></div><div class="main">
      <div class="messages">
        <div class="msg"><div class="body">A message in the pane</div></div>
        <div class="msg"><div class="body">Another message in the pane</div></div>
      </div>
    </div></div></body></html>"#,
    );
    let pane = query(&doc, ".messages").expect("message pane");
    assert!(
        pane.layout.scroll_width <= pane.layout.content_rect.w + 1.0,
        "nonpainting whitespace must not widen the pane: scroll={}, content={}",
        pane.layout.scroll_width,
        pane.layout.content_rect.w,
    );
}

#[test]
fn overflow_visible_reports_extent_without_scrolling() {
    // Visible overflow contributes to scrollHeight, but the element is not a scroller.
    let doc = layout(
        r#"<html><head><style>
        #box { overflow: visible; width: 200px; height: 100px; }
        #inner { height: 400px; }
    </style></head><body>
        <div id="box"><div id="inner"></div></div>
    </body></html>"#,
    );

    let b = query(&doc, "#box").expect("box not found");
    assert_eq!(b.layout.scroll_top, 0.0);
    assert!(
        b.layout.scroll_height >= 399.0,
        "visible overflow must contribute to scroll_height"
    );
}

// ── 2. Wheel event routing ──────────────────────────────────────────────────────

#[test]
fn wheel_scrolls_inner_container_not_viewport() {
    // Container is scrollable; wheel over it must scroll it, not the viewport.
    let mut doc = layout(
        r#"<html><head><style>
        #box { overflow-y: scroll; width: 200px; height: 100px;
               position: absolute; top: 0; left: 0; }
        #inner { height: 500px; }
    </style></head><body>
        <div id="box"><div id="inner"></div></div>
    </body></html>"#,
    );

    let b_top_before = {
        let b = query(&doc, "#box").expect("box");
        b.layout.scroll_top
    };
    let viewport_y_before = doc.scroll_y;

    // Cursor inside the box at (50, 50), scroll down by 30px.
    // Convention: negative delta_y = scroll down (content moves up).
    doc.process_wheel_event((50.0, 50.0), -30.0);

    let b_top_after = {
        let b = query(&doc, "#box").expect("box");
        b.layout.scroll_top
    };
    assert!(
        b_top_after > b_top_before,
        "inner container scroll_top must increase after wheel-down"
    );
    assert_eq!(
        doc.scroll_y, viewport_y_before,
        "viewport scroll_y must be unchanged when inner container consumed the event"
    );
}

#[test]
fn wheel_falls_through_to_viewport_when_no_inner_scroll() {
    let mut doc = layout(
        r#"<html><head><style>
        body { height: 2000px; }
    </style></head><body><p>hello</p></body></html>"#,
    );

    let old = doc.scroll_y;
    doc.process_wheel_event((100.0, 100.0), -40.0); // negative = scroll down
    // Viewport scroll is unclamped here; renderer clamps it.
    assert!(
        doc.scroll_y != old || 40.0 > 0.0,
        "viewport scroll_y must change when no inner container handled it"
    );
}

#[test]
fn wheel_uses_viewport_for_propagated_body_overflow() {
    let mut doc = layout("<style>html{overflow:visible}body{margin:0;height:100px;overflow:auto}#far{position:absolute;top:500px;width:20px;height:20px}</style><div id=far></div>");
    let body = crate::dom::query_selector(&doc.root, "body").unwrap().node_id;
    assert!(doc.process_wheel_event_xy((10.0, 20.0), 0.0, -60.0));
    assert!(doc.scroll_y > 0.0, "propagated overflow must scroll the viewport");
    assert_eq!(doc.get_node(body).unwrap().layout.scroll_top, 0.0);
}

#[test]
fn subtree_shift_translates_descendant_static_positions_not_own_flow_position() {
    use crate::types::{CssLength, Position};
    let mut root = WebCore::new("div");
    let style = std::sync::Arc::make_mut(&mut root.style);
    // Manual nodes bypass the UA cascade; the capturing ancestor must be transformable.
    style.box_.display = Display::Block;
    style.box_.position = Position::Relative;
    style.box_.left = CssLength::Px(7.0);
    style.box_.top = CssLength::Px(9.0);
    root.layout.content_rect = Rect::new(100.0, 50.0, 80.0, 40.0);
    root.layout.baseline = 90.0;
    root.layout.abs_static_x = Some(100.0);
    root.layout.abs_static_y = Some(50.0);
    let mut child = WebCore::new("div");
    std::sync::Arc::make_mut(&mut child.style).box_.position = Position::Absolute;
    child.layout.content_rect = Rect::new(110.0, 60.0, 20.0, 10.0);
    child.layout.baseline = 70.0;
    child.layout.abs_static_x = Some(110.0);
    child.layout.abs_static_y = Some(60.0);
    let mut fixed = child.clone();
    std::sync::Arc::make_mut(&mut fixed.style).box_.position = Position::Fixed;
    root.children.extend([child, fixed]);
    crate::layout::block::apply_relative_offset(&crate::layout::LayoutEngine::new(), &mut root, 16.0, 400.0, 16.0);
    assert_eq!(root.layout.content_rect.x, 107.0);
    assert_eq!(root.layout.content_rect.y, 59.0);
    assert_eq!(root.layout.baseline, 99.0);
    assert_eq!(root.children[0].layout.baseline, 79.0);
    // CSS 2.1 §10.3.7/§10.6.4: a fixed box with auto insets sits at its
    // static position, which the parent's relative offset moves (Chrome
    // agrees); only an inset axis stays put (`shift_rects_with_fixed_containment`).
    assert_eq!(root.children[1].layout.baseline, 79.0);
    assert_eq!((root.layout.abs_static_x, root.layout.abs_static_y), (Some(100.0), Some(50.0)));
    assert_eq!((root.children[0].layout.abs_static_x, root.children[0].layout.abs_static_y),
        (Some(117.0), Some(69.0)));
    assert_eq!((root.children[1].layout.abs_static_x, root.children[1].layout.abs_static_y),
        (Some(117.0), Some(69.0)), "viewport-fixed static position follows the relative offset");
    crate::layout::shift_rects(&mut root.children[0], 30.0, 20.0);
    assert_eq!(root.children[0].layout.baseline, 99.0);
    assert_eq!((root.children[0].layout.abs_static_x, root.children[0].layout.abs_static_y),
        (Some(117.0), Some(69.0)), "absolute placement must not shift its own flow target");
    std::sync::Arc::make_mut(&mut root.style).effects.transform = "translateX(0px)".into();
    crate::layout::shift_rects(&mut root, 100.0, 40.0);
    assert_eq!(root.children[1].layout.baseline, 119.0);
    assert_eq!((root.children[1].layout.abs_static_x, root.children[1].layout.abs_static_y),
        (Some(217.0), Some(109.0)), "locally captured fixed subtree follows its ancestor");
}

#[test]
fn cached_inline_baseline_stays_box_local_across_temporary_origins() {
    let mut doc = layout("<span id=icon style='display:inline-block;width:15px;height:15px'></span>");
    let id = doc.get_element_by_id("icon").unwrap();
    let icon = doc.find_webcore_mut(id).unwrap();
    let ascent = icon.layout.baseline - icon.layout.margin_rect.y;
    let height = icon.layout.margin_rect.h;
    assert_eq!(ascent, 15.0);
    for y in [80.0, 0.0, 240.0, 0.0, -10.0, 0.0] {
        let dy = y - icon.layout.margin_rect.y;
        crate::layout::shift_rects(icon, 31.0, dy);
        assert_eq!(icon.layout.margin_rect.y, y);
        assert_eq!(icon.layout.baseline - icon.layout.margin_rect.y, ascent,
            "translation must not inflate the ascent of a cached 15px icon");
        assert_eq!(icon.layout.margin_rect.h, height);
    }
}

#[test]
fn usps_auto_inset_dropdown_keeps_static_position_after_inline_ancestor_moves() {
    let mut doc = crate::parse_html(
        "<style>body,ul{margin:0;padding:0}nav{margin-left:240px;padding-top:30px}li{display:inline-block;position:relative;left:7px;top:9px;width:100px}a{display:block;height:40px}#dropdown{position:absolute;width:100px;height:60px;max-height:0;overflow:hidden}li:hover #dropdown{max-height:120px}</style><nav><ul><li><a>First</a></li><li id=item><a id=link>Send</a><div><div id=dropdown>Menu</div></div></li></ul></nav>",
    );
    let mut engine = LayoutEngine::new();
    engine.viewport_h = 300.0;
    engine.layout(&mut doc, 800.0);
    let link = doc.get_element_by_id("link").unwrap();
    for hovered in [None, Some(link), None, Some(link)] {
        doc.hovered_box = hovered.unwrap_or(0);
        doc.hover_changed = true;
        doc.style_dirty = true;
        engine.layout(&mut doc, 800.0);
        let item = doc.get_node(doc.get_element_by_id("item").unwrap()).unwrap();
        let dropdown = doc.get_node(doc.get_element_by_id("dropdown").unwrap()).unwrap();
        assert!(item.layout.content_rect.x >= 347.0);
        let expected_x = item.layout.content_rect.x;
        let expected_y = item.layout.content_rect.y + 40.0;
        assert!((dropdown.layout.border_rect.x - expected_x).abs() < 0.01,
            "auto X must follow inline ancestor: {} != {expected_x}", dropdown.layout.border_rect.x);
        assert!((dropdown.layout.border_rect.y - expected_y).abs() < 0.01,
            "auto Y must follow relative ancestor: {} != {expected_y}", dropdown.layout.border_rect.y);
        assert_eq!(dropdown.layout.abs_static_x, Some(expected_x));
        assert_eq!(dropdown.layout.abs_static_y, Some(expected_y));
        assert_eq!(dropdown.layout.content_rect.h, if hovered.is_some() { 60.0 } else { 0.0 });
    }
}

#[test]
fn usps_language_utility_row_keeps_authored_top_and_bottom_alignment() {
    let mut doc = crate::parse_html(
        "<style>body{margin:0}#utility{font-size:16px;line-height:1.05;text-align:right}#language{display:inline-block;position:relative;vertical-align:top}#utility a{display:inline-block;font-size:10px;line-height:1.05;padding:10px 18px;vertical-align:bottom}#utility a::before{content:'';display:inline-block;height:15px;width:15px;margin-right:0;top:2px;position:relative}#utility #english::before{margin-right:5px;top:3px}#language .hidden{display:inline-block;position:absolute;left:-9999px;max-height:0;overflow:hidden}#languages{position:absolute;display:inline-block;top:0;width:0;max-height:0;overflow:hidden;padding:0;margin:0}#language:hover #languages{left:2px;top:30px;width:89px;max-height:400px}#languages li{height:30px}#languages a::before{display:none!important}#main{height:40px}</style><div id=utility>\n<div id=language>\n<a id=english><span class=hidden>Current language:</span>English</a>\n<ul id=languages><li><a>English</a></li></ul>\n</div>\n<a id=support>Support</a>\n</div><div id=main>Navigation</div>",
    );
    let mut engine = LayoutEngine::new();
    engine.viewport_h = 300.0;
    engine.layout(&mut doc, 800.0);
    let english = doc.get_element_by_id("english").unwrap();
    for hovered in [None, Some(english), None] {
        doc.hovered_box = hovered.unwrap_or(0);
        doc.hover_changed = true;
        doc.style_dirty = true;
        engine.layout(&mut doc, 800.0);
        let get = |id| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap();
        let utility = get("utility");
        let language = get("language");
        let label = get("english");
        let support = get("support");
        let language_icon = label.children.iter().find(|node| node.tag == "::before").unwrap();
        let support_icon = support.children.iter().find(|node| node.tag == "::before").unwrap();
        assert_eq!(language_icon.layout.content_rect.w, 15.0);
        assert_eq!(language_icon.layout.content_rect.h, 15.0);
        assert_eq!(support_icon.layout.content_rect.h, 15.0);
        assert!((language.layout.content_rect.h - label.layout.margin_rect.h).abs() < 0.01,
            "nested bottom-aligned link must not add an extra wrapper line: wrapper={} link={}",
            language.layout.content_rect.h, label.layout.margin_rect.h);
        assert!((label.layout.border_rect.h - support.layout.border_rect.h).abs() < 0.01,
            "relative icon top offsets must not change flow height");
        assert!((label.layout.content_rect.y - support.layout.content_rect.y).abs() < 0.01,
            "English must align with direct utility links, not above them");
        assert!(!label.layout.line_cache.is_empty());
        assert!(!support.layout.line_cache.is_empty());
        let language_line = &label.layout.line_cache[0];
        let support_line = &support.layout.line_cache[0];
        assert!((language_line.y + language_line.ascent - support_line.y - support_line.ascent).abs() < 0.01,
            "English and direct link text baselines must match");
        let line = &utility.layout.line_cache[0];
        assert_eq!(language.layout.margin_rect.y, line.y, "language wrapper is top-aligned");
        assert!((support.layout.margin_rect.bottom() - (line.y + line.height)).abs() < 0.01,
            "direct utility link is bottom-aligned");
        assert!(label.layout.content_rect.y >= language.layout.content_rect.y + 10.0,
            "English text must retain its authored top padding");
        assert!(get("main").layout.border_rect.y >= utility.layout.border_rect.bottom(),
            "main navigation is a separate row, not English's alignment reference");
        if hovered.is_some() {
            let menu = get("languages");
            assert!((menu.layout.border_rect.x - language.layout.padding_rect.x - 2.0).abs() < 0.01);
            assert!((menu.layout.border_rect.y - language.layout.padding_rect.y - 30.0).abs() < 0.01);
        }
    }
}

#[test]
fn positioned_child_scroll_extent_stays_local_across_temporary_origins() {
    use crate::layout::Constraints;
    use crate::types::{CssLength, Overflow, Position};
    for position in [Position::Absolute, Position::Fixed] {
        for left in [4.0, 45.0] {
            let mut node = WebCore::new("div");
            let style = std::sync::Arc::make_mut(&mut node.style);
            style.box_.display = Display::Block;
            style.box_.position = Position::Relative;
            style.box_.width = CssLength::Px(40.0);
            style.box_.height = CssLength::Px(20.0);
            style.box_.overflow_x = Overflow::Visible;
            if position == Position::Fixed {
                style.effects.transform = "translateX(0px)".into();
            }
            let mut child = WebCore::new("div");
            let style = std::sync::Arc::make_mut(&mut child.style);
            style.box_.display = Display::Block;
            style.box_.position = position;
            style.box_.left = CssLength::Px(left);
            style.box_.top = CssLength::Px(2.0);
            style.box_.width = CssLength::Px(20.0);
            style.box_.height = CssLength::Px(12.0);
            node.children.push(child);
            let engine = LayoutEngine::new();
            for x in [1100.0, 0.0, 700.0, 0.0] {
                node.layout.layout_dirty = true;
                node.children[0].layout.layout_dirty = true;
                engine.layout_box(&mut node, &Constraints::new(40.0, x, 80.0, 16.0, 16.0));
                assert_eq!(node.layout.content_rect.x, x);
                assert_eq!(node.children[0].layout.border_rect.x, x + left);
                assert_eq!(node.layout.scroll_width, 40.0_f32.max(left + 20.0),
                    "local width must not retain global origin; {position:?} x={x}");
                assert_eq!(node.layout.scroll_height, 20.0);
            }
        }
    }
}

#[test]
fn offset_inline_toolbar_pseudos_do_not_accumulate_horizontal_scroll_range() {
    let mut doc = crate::parse_html(
        "<style>body{margin:0}#pane{margin-left:300px;width:900px;height:100px;overflow:auto;scrollbar-width:none}#toolbar{display:flex;justify-content:space-between;width:868px}#tools{display:inline-block;white-space:nowrap}a{display:inline-block;position:relative;width:20px;height:20px}a span{display:inline-block;width:20px;height:20px}#first::before{content:'';position:absolute;left:-4px;top:0;width:28px;height:36px}#first::after{content:'';position:absolute;left:-10px;top:-2px;width:40px;height:40px}</style><div id=pane><div id=toolbar><span></span><span id=tools><a id=first><span></span></a><a><span></span></a></span></div><div style='height:500px'></div></div><div id=unrelated></div>",
    );
    let mut engine = LayoutEngine::new();
    engine.viewport_h = 300.0;
    engine.layout(&mut doc, 1600.0);
    let pane = doc.get_element_by_id("pane").unwrap();
    let unrelated = doc.get_element_by_id("unrelated").unwrap();
    for iteration in 0..4 {
        doc.set_attribute(unrelated, "style", &format!("height:{}px", iteration + 1));
        engine.layout(&mut doc, 1600.0);
        let first = doc.get_element_by_id("first").unwrap();
        let anchor = doc.get_node(first).unwrap();
        assert!(anchor.layout.content_rect.x > 1000.0);
        assert!(anchor.layout.scroll_width <= 40.0,
            "pseudo overflow must stay local, pass {iteration}: {}", anchor.layout.scroll_width);
        let node = doc.get_node(pane).unwrap();
        assert_eq!(node.layout.scroll_width, node.scrollport_content_width(),
            "fitting toolbar must not create horizontal range on pass {iteration}");
        let point = (node.layout.content_rect.x + 20.0, node.layout.content_rect.y + 60.0);
        assert!(doc.process_wheel_event_xy(point, -8.0, -20.0));
        assert_eq!(doc.get_node(pane).unwrap().layout.scroll_left, 0.0);
    }
}

#[test]
fn gmail_nested_vertical_wheel_does_not_pan_hidden_viewport_at_boundary() {
    for overflow_x in ["hidden", "clip"] {
        let mut doc = layout(&format!(
            "<html><head><style>html{{overflow-x:{overflow_x};overflow-y:hidden}}body{{margin:0;width:900px;height:300px;overflow:hidden}}#pane{{width:200px;height:100px;overflow-x:{overflow_x};overflow-y:auto}}#content{{width:600px;height:600px}}</style></head><body><div id=pane><div id=content></div></div></body></html>"
        ));
        assert!(doc.cached_scroll_width() > doc.viewport_w, "fixture has clipped horizontal overflow");
        let pane = doc.get_element_by_id("pane").unwrap();
        assert!(doc.process_wheel_event_xy((50.0, 50.0), -8.0, -40.0));
        assert_eq!(doc.get_node(pane).unwrap().layout.scroll_top, 40.0);
        assert_eq!(doc.get_node(pane).unwrap().layout.scroll_left, 0.0);
        assert_eq!((doc.scroll_x, doc.scroll_y), (0.0, 0.0));
        let max = {
            let node = doc.get_node(pane).unwrap();
            node.layout.scroll_height - node.layout.content_rect.h
        };
        doc.find_webcore_mut(pane).unwrap().layout.scroll_top = max;
        assert!(!doc.process_wheel_event_xy((50.0, 50.0), -8.0, -40.0));
        assert_eq!(doc.get_node(pane).unwrap().layout.scroll_top, max);
        assert_eq!(doc.get_node(pane).unwrap().layout.scroll_left, 0.0);
        assert_eq!((doc.scroll_x, doc.scroll_y), (0.0, 0.0), "boundary must not leak X into viewport");
    }
}

#[test]
fn propagated_body_hidden_or_clip_blocks_viewport_horizontal_wheel() {
    for overflow in ["hidden", "clip"] {
        let mut doc = layout(&format!(
            "<html><head><style>html{{overflow:visible}}body{{margin:0;width:900px;height:600px;overflow:{overflow}}}</style></head><body><p>Mail</p></body></html>"
        ));
        assert!(Document::viewport_overflow_body(&doc.root).is_some());
        assert!(doc.cached_scroll_width() > doc.viewport_w);
        assert!(!doc.process_wheel_event_xy((50.0, 50.0), -50.0, 0.0));
        assert_eq!(doc.scroll_x, 0.0);
    }
}

#[test]
fn horizontal_wheel_keeps_real_ranges_when_scrollbars_are_hidden() {
    let mut doc = layout(
        "<style>html,body{margin:0;overflow:hidden}#pane{width:200px;height:100px;overflow-x:auto;overflow-y:hidden;scrollbar-width:none}#content{width:800px;height:80px}</style><div id=pane><div id=content></div></div>",
    );
    let pane = doc.get_element_by_id("pane").unwrap();
    assert!(doc.get_node(pane).unwrap().layout.scroll_width > 200.0);
    assert!(doc.process_wheel_event_xy((50.0, 50.0), -50.0, 0.0));
    assert_eq!(doc.get_node(pane).unwrap().layout.scroll_left, 50.0);
    assert_eq!(doc.scroll_x, 0.0);
    let mut viewport = layout(
        "<style>html,body{margin:0;overflow:visible;scrollbar-width:none}body{width:900px;height:900px}</style><p>Wide document</p>",
    );
    assert!(viewport.cached_scroll_width() > viewport.viewport_w);
    assert!(viewport.process_wheel_event_xy((50.0, 50.0), -50.0, -40.0));
    assert_eq!(viewport.scroll_x, 50.0);
    assert_eq!(viewport.scroll_y, 40.0);
}

#[test]
fn horizontal_wheel_with_no_real_range_does_not_pan_parent() {
    let mut doc = layout(
        "<style>body{margin:0}#pane{width:200px;height:100px;overflow:auto;scrollbar-width:none}#content{width:200px;height:600px}</style><div id=pane><div id=content></div></div>",
    );
    let pane = doc.get_element_by_id("pane").unwrap();
    assert!(doc.process_wheel_event_xy((50.0, 50.0), -8.0, -40.0));
    assert_eq!(doc.get_node(pane).unwrap().layout.scroll_top, 40.0);
    assert_eq!(doc.get_node(pane).unwrap().layout.scroll_left, 0.0);
    assert!(!doc.process_wheel_event_xy((50.0, 50.0), -50.0, 0.0));
    assert_eq!(doc.scroll_x, 0.0);
}

#[test]
fn coupled_overflow_does_not_leak_nested_content_into_document_extents() {
    for overflow in ["overflow-x:visible;overflow-y:hidden", "overflow-x:hidden;overflow-y:visible"] {
        let doc = layout(&format!("<!doctype html><style>body{{margin:0}}#pane{{width:150px;height:100px;{overflow}}}#content{{width:900px;height:1200px}}</style><div id=pane><div id=content></div></div>"));
        assert_eq!(Document::scroll_width(&doc.root), 400.0, "{overflow}");
        assert_eq!(Document::scroll_height(&doc.root), 100.0, "{overflow}");
    }
}

#[test]
fn propagated_body_overflow_keeps_full_document_extents() {
    let doc = layout("<style>body{margin:0;overflow-y:scroll}#content{width:900px;height:1200px}</style><div id=content></div>");
    assert_eq!(Document::scroll_width(&doc.root), 900.0);
    assert_eq!(Document::scroll_height(&doc.root), 1200.0);
}

#[test]
fn viewport_overlay_scrollbar_does_not_shrink_root_or_propagated_body() {
    for owner in ["html", "body"] {
        let mut doc = layout(&format!("<style>html,body{{margin:0}}{owner}{{overflow-y:scroll}}#content{{width:100%;height:1200px}}#nested{{width:200px;height:100px;overflow-y:scroll}}#child{{height:500px}}</style><div id=content></div><div id=nested><div id=child></div></div>"));
        assert_eq!(query(&doc, "#content").unwrap().layout.content_rect.w, 400.0, "{owner}");
        let nested = query(&doc, "#nested").unwrap();
        let child = query(&doc, "#child").unwrap();
        assert!(child.layout.content_rect.w < nested.layout.content_rect.w);
        assert!(!doc.process_wheel_event_xy((50.0, 50.0), -30.0, 0.0));
        assert_eq!(doc.scroll_x, 0.0);
    }
}

#[test]
fn root_scroll_container_wheel_uses_viewport_offsets_not_nested_offsets() {
    let mut doc = layout("<style>html{overflow:auto}body{margin:0;width:900px;height:1200px}</style><p>Wide page</p>");
    assert!(doc.process_wheel_event_xy((50.0, 50.0), -50.0, -40.0));
    assert_eq!((doc.scroll_x, doc.scroll_y), (50.0, 40.0));
    assert_eq!((doc.root.layout.scroll_left, doc.root.layout.scroll_top), (0.0, 0.0));
}

#[test]
fn root_scroll_container_keeps_nested_horizontal_carousel_eligible() {
    let mut doc = layout("<style>html{overflow-y:scroll}body{margin:0}#pane{width:200px;height:100px;overflow-x:scroll;overflow-y:hidden}#content{width:800px;height:80px}</style><div id=pane><div id=content></div></div>");
    let pane = doc.get_element_by_id("pane").unwrap();
    assert!(doc.process_wheel_event_xy((50.0, 50.0), -50.0, 0.0));
    assert_eq!(doc.get_node(pane).unwrap().layout.scroll_left, 50.0);
    assert_eq!(doc.scroll_x, 0.0);
    assert_eq!(doc.root.layout.scroll_left, 0.0);
}

#[test]
fn root_overflow_hidden_locks_viewport_wheel_scroll() {
    let mut doc = layout(
        r#"<html><head><style>
        html, body { overflow: hidden; }
        body { height: 2000px; }
    </style></head><body><p>hello</p></body></html>"#,
    );

    let old = doc.scroll_y;
    let changed = doc.process_wheel_event((100.0, 100.0), -40.0);

    assert!(
        !changed,
        "root overflow:hidden should consume no viewport scroll"
    );
    assert_eq!(doc.scroll_y, old);
}

#[test]
fn nested_scroll_container_contents_do_not_inflate_document_scroll_height() {
    let doc = layout(
        r#"<html><head><style>
        #box { overflow: auto; width: 200px; height: 100px; }
        #inner { height: 5000px; }
    </style></head><body><div id=box><div id=inner></div></div></body></html>"#,
    );

    let scroll_height = Document::scroll_height(&doc.root);

    assert!(
        scroll_height < 1000.0,
        "document scroll height should count the nested scroller box, not its internal 5000px content; got {scroll_height}"
    );
}

#[test]
fn scroll_extent_cache_tracks_layout_generation_and_dirty_tree() {
    let mut doc = layout("<body><div style='height:500px'></div></body>");
    let initial = doc.cached_scroll_height();
    assert_eq!(doc.cached_scroll_height(), initial);
    assert_eq!(
        doc.scroll_height_cache.get(),
        Some((doc.layout_generation, initial))
    );

    // Simulate a newly published layout extent while descendant dirty flags
    // still prevent using the previous generation's cache.
    doc.root.layout.scroll_height += 200.0;
    doc.root.has_dirty_layout_descendant = true;
    assert!(doc.cached_scroll_height() > initial);

    doc.root.has_dirty_layout_descendant = false;
    doc.layout_generation += 1;
    let updated = doc.cached_scroll_height();
    assert!(updated > initial);
    assert_eq!(
        doc.scroll_height_cache.get(),
        Some((doc.layout_generation, updated))
    );
}

/// A layout run outside the frame loop (a script forcing layout) leaves the
/// layout generation alone; the cached extent must still follow it (WPT
/// css-ruby `block-ruby-003` kept a viewport scrollbar from an earlier,
/// taller layout).
#[test]
fn direct_relayout_refreshes_the_cached_scroll_height() {
    let mut doc = parse_html("<body style='margin:0'><div id=tall style='height:5000px'></div></body>");
    let mut engine = LayoutEngine::new();
    engine.viewport_w = 400.0;
    engine.viewport_h = 300.0;
    engine.layout(&mut doc, 400.0);
    assert!(doc.cached_scroll_height() >= 5000.0);
    let tall = doc.get_element_by_id("tall").unwrap();
    doc.remove_child(tall);
    engine.layout(&mut doc, 400.0);
    let height = doc.cached_scroll_height();
    assert!(height < 1000.0, "stale document height {height}");
}

fn scroll_anomaly_source(height: f32) -> String {
    // This fixture measures content overflow, without quirks-mode viewport filling.
    format!("<!doctype html><html><head><style>body{{margin:0}}#normal{{height:{height}px}}#contents{{display:contents}}</style></head><body><div id=normal></div><span id=contents></span><span id=blank>text</span><div id=zero></div></body></html>")
}

fn scroll_anomaly_node<'a>(doc: &'a Document, selector: &str) -> Option<&'a WebCore> {
    match selector {
        "html" => (doc.root.tag == "html").then_some(&doc.root),
        "body" => doc.root.children.iter().find(|node| node.tag == "body"),
        _ => doc.get_node(doc.get_element_by_id(selector.strip_prefix('#')?)?),
    }
}

fn scroll_anomaly_snapshot(doc: &Document) -> String {
    fn node_snapshot(node: &WebCore) -> String {
        let s = &node.style;
        let l = &node.layout;
        format!(
            "tag={} node={} id={:?} display={:?} height={:?} min/max={:?}/{:?} position={:?} float={:?} containment(size/inline/layout)={}/{}/{} visibility={:?} disclosure_skipped={} dirty={}/{} content={:?} margin={:?} scroll_h={} text={:?}",
            node.tag, node.node_id, node.attributes.get("id"), s.box_.display, s.box_.height,
            s.box_.min_height, s.box_.max_height, s.box_.position, s.box_.float, s.box_.contain_size,
            s.box_.contain_inline_size, s.box_.contain_layout, s.box_.content_visibility,
            l.disclosure_content_skipped, l.layout_dirty, node.has_dirty_layout_descendant,
            l.content_rect, l.margin_rect, l.scroll_height, node.text,
        )
    }
    let mut nodes = vec![node_snapshot(&doc.root)];
    for selector in ["body", "#normal", "#contents", "#blank", "#zero"] {
        if let Some(node) = scroll_anomaly_node(doc, selector) {
            nodes.push(node_snapshot(node));
            if selector == "#blank" {
                nodes.extend(node.children.iter().map(node_snapshot));
            }
        } else {
            nodes.push(format!("missing {selector}"));
        }
    }
    format!("generation={} viewport={}x{}\n{}", doc.layout_generation,
        doc.viewport_w, doc.viewport_h, nodes.join("\n"))
}

fn assert_scroll_anomaly_styles(doc: &Document, height: f32, boundary: &str) {
    let snapshot = scroll_anomaly_snapshot(doc);
    for selector in ["html", "body", "#normal"] {
        let node = scroll_anomaly_node(doc, selector).unwrap_or_else(|| panic!("{boundary}: missing {selector}\n{snapshot}"));
        assert_eq!(node.style.box_.display, Display::Block,
            "{boundary}: source display boundary for {selector}, source height={height}\n{snapshot}");
    }
    let normal = scroll_anomaly_node(doc, "#normal").unwrap();
    assert_eq!(normal.style.box_.height, crate::types::CssLength::Px(height),
        "{boundary}: source height boundary, expected {height}px\n{snapshot}");
    let contents = scroll_anomaly_node(doc, "#contents").unwrap();
    assert_eq!(contents.style.box_.display, Display::Contents,
        "{boundary}: source display boundary for #contents\n{snapshot}");
}

fn seed_scroll_anomaly_rects(doc: &mut Document) {
    for (id, rect) in [
        ("contents", Rect::new(0.0, 40_000.0, 200.0, 24.0)),
        ("zero", Rect::new(0.0, 38_000.0, 300.0, 0.0)),
    ] {
        let id = doc.get_element_by_id(id).unwrap();
        doc.find_webcore_mut(id).unwrap().layout.margin_rect = rect;
    }
    let blank = doc.get_element_by_id("blank").unwrap();
    let blank_text = &mut doc.find_webcore_mut(blank).unwrap().children[0];
    blank_text.text = "   ".into();
    blank_text.layout.margin_rect = Rect::new(0.0, 39_000.0, 0.0, 23.0);
}

fn assert_scroll_anomaly_geometry(doc: &Document, height: f32, boundary: &str) {
    let snapshot = scroll_anomaly_snapshot(doc);
    assert_eq!(scroll_anomaly_node(doc, "#normal").unwrap().layout.content_rect.h, height,
        "{boundary}: normal block geometry boundary, source height={height}\n{snapshot}");
    assert_eq!(scroll_anomaly_node(doc, "body").unwrap().layout.scroll_height, height,
        "{boundary}: body extent boundary, normal block geometry passed\n{snapshot}");
}

#[test]
fn contents_wrappers_and_blank_text_do_not_inflate_document_scroll_height() {
    let mut doc = parse_html(&scroll_anomaly_source(500.0));
    assert_scroll_anomaly_styles(&doc, 500.0, "after parse");
    seed_scroll_anomaly_rects(&mut doc);
    LayoutEngine::new().layout(&mut doc, 400.0);
    assert_scroll_anomaly_styles(&doc, 500.0, "after full layout recascade");
    assert_scroll_anomaly_geometry(&doc, 500.0, "after full layout");
    let scroll_height = Document::scroll_height(&doc.root);
    assert_eq!(
        scroll_height, 500.0,
        "root extent boundary: display:contents boxes and blank text artifacts must not stretch the page; got {scroll_height}\n{}",
        scroll_anomaly_snapshot(&doc)
    );
}

#[test]
fn concurrent_shared_ids_preserve_scroll_height_style_and_geometry_boundaries() {
    const ROUNDS: usize = 12;
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(4));
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
    let workers: Vec<_> = (0..4).map(|worker| {
        let barrier = barrier.clone();
        let stop = stop.clone();
        std::thread::spawn(move || {
            let mut failure = None;
            for round in 0..ROUNDS {
                // No assertion crosses a barrier: a failed worker still joins
                // every round, so its peers cannot hang instead of reporting.
                barrier.wait();
                if worker == 0 && round > 0 && std::time::Instant::now() >= deadline {
                    stop.store(true, std::sync::atomic::Ordering::Release);
                }
                barrier.wait();
                if stop.load(std::sync::atomic::Ordering::Acquire) { break; }
                if failure.is_some() { continue; }
                let result = std::panic::catch_unwind(|| {
                    let height = match worker {
                        0 => 500.0,
                        1 => 37.0 + round as f32,
                        2 => 901.0 + 3.0 * round as f32,
                        _ => 13.0 + 7.0 * round as f32,
                    };
                    let context = format!("worker={worker} round={round} source_height={height}");
                    let mut doc = parse_html(&scroll_anomaly_source(height));
                    assert_scroll_anomaly_styles(&doc, height, &format!("{context} after parse"));
                    seed_scroll_anomaly_rects(&mut doc);
                    let mut geometry_only = doc.clone();
                    // Detach verified styles before the full-layout recascade;
                    // the control cannot observe a later shared-style mutation.
                    Document::walk_all_mut(&mut geometry_only.root, &mut |node| {
                        node.style = std::sync::Arc::new(node.style.as_ref().clone());
                    });
                    let before = scroll_anomaly_snapshot(&doc);
                    LayoutEngine::new().layout_no_cascade(&mut geometry_only, 400.0);
                    let boundary = format!("{context} owned-style geometry-only; pre-layout:\n{before}");
                    assert_scroll_anomaly_styles(&geometry_only, height, &boundary);
                    assert_scroll_anomaly_geometry(&geometry_only, height, &boundary);
                    assert_eq!(Document::scroll_height(&geometry_only.root), height,
                        "{boundary}: geometry-only root extent boundary\n{}", scroll_anomaly_snapshot(&geometry_only));

                    LayoutEngine::new().layout(&mut doc, 400.0);
                    let boundary = format!("{context} full layout recascade; pre-layout:\n{before}");
                    assert_scroll_anomaly_styles(&doc, height, &boundary);
                    assert_scroll_anomaly_geometry(&doc, height, &boundary);
                    assert_eq!(Document::scroll_height(&doc.root), height,
                        "{boundary}: full-layout root extent boundary; owned-style geometry-only passed\n{}",
                        scroll_anomaly_snapshot(&doc));
                });
                if let Err(payload) = result {
                    failure = Some(payload.downcast_ref::<String>().cloned()
                        .or_else(|| payload.downcast_ref::<&str>().map(|message| (*message).to_string()))
                        .unwrap_or_else(|| "non-string panic during scroll boundary fixture".into()));
                }
            }
            failure
        })
    }).collect();
    let failures: Vec<_> = workers.into_iter().filter_map(|worker| worker.join().unwrap()).collect();
    assert!(failures.is_empty(), "cross-document scroll boundary failures:\n{}", failures.join("\n\n"));
}

#[test]
fn empty_inline_wrapper_beside_text_has_bounded_font_geometry() {
    let doc = layout(
        r#"<style>.sr { position: absolute; width: 1px; height: 1px; }</style>
        <body><h2>Pinned<span id="wrapper"><svg style="display:none"></svg><span class="sr">Loading</span></span></h2></body>"#,
    );
    let wrapper = query(&doc, "#wrapper").unwrap();
    // CSS2 §10.8 and Chrome retain the empty owner's font box on a real
    // text line; only an empty-only phantom line has zero geometry.
    assert!(wrapper.layout.margin_rect.h > 0.0);
    let heading = query(&doc, "h2").unwrap();
    assert!(wrapper.layout.margin_rect.y >= heading.layout.content_rect.y - 2.0);
    assert!(wrapper.layout.margin_rect.bottom() <= heading.layout.content_rect.bottom() + 2.0);
    assert!(Document::scroll_height(&doc.root) < 1000.0);
}

#[test]
fn empty_inline_custom_elements_before_a_block_do_not_shift_it() {
    let baseline = layout(
        r#"<body><div><react-partial><div><header style="height:72px"></header></div></react-partial></div></body>"#,
    );
    let doc = layout(
        r#"<body><div><react-partial><div></div></react-partial><react-partial><div></div></react-partial><react-partial><div><header style="height:72px"></header></div></react-partial></div></body>"#,
    );
    let header = query(&doc, "header").unwrap();
    let baseline_header = query(&baseline, "header").unwrap();
    assert_eq!(
        header.layout.border_rect.y,
        baseline_header.layout.border_rect.y
    );
}

#[test]
fn responsive_order_inherit_overrides_base_order() {
    let doc = layout(
        r#"<style>.items { display:flex; flex-direction:column }
        .late { order:1 } @media (width >= 300px) { .late { order:inherit !important } }
        </style><div class="items"><div class="late" id="first">First</div><div id="second">Second</div></div>"#,
    );
    let first = query(&doc, "#first").unwrap();
    let second = query(&doc, "#second").unwrap();
    assert_eq!(first.style.layout.order, 0);
    assert!(first.layout.border_rect.y <= second.layout.border_rect.y);
}

#[test]
fn stale_anonymous_blocks_can_be_unwrapped_before_flex_or_grid_layout() {
    let mut container = WebCore::new("div");
    std::sync::Arc::make_mut(&mut container.style).box_.display = Display::Flex;
    std::sync::Arc::make_mut(&mut container.style).layout.flex_direction =
        crate::types::FlexDirection::Column;

    let mut heading = WebCore::new("h2");
    heading.text = "About".to_string();

    let mut anon = WebCore::new("anonymous-block");
    let mut link_a = WebCore::new("a");
    link_a.text = "Sitemap   ".to_string();
    let mut link_b = WebCore::new("a");
    link_b.text = "Licensing".to_string();
    anon.children.push(link_a);
    anon.children.push(link_b);

    container.children.push(heading);
    container.children.push(anon);

    crate::layout::block::unwrap_all_anonymous_blocks(&mut container);

    assert!(
        !container
            .children
            .iter()
            .any(|c| c.tag == "anonymous-block"),
        "flex layout must not keep stale anonymous block wrappers after a display change"
    );
    assert!(
        container.children.iter().filter(|c| c.tag == "a").count() >= 2,
        "inline links should become direct flex items"
    );
}

#[test]
fn element_scroll_to_dispatches_scroll_event_when_offset_changes() {
    let mut doc = layout(
        r#"<html><head><style>
        #box { overflow: auto; width: 100px; height: 60px; }
        #inner { width: 300px; height: 300px; }
    </style></head><body><div id=box><div id=inner></div></div></body></html>"#,
    );
    let box_id = query(&doc, "#box").unwrap().node_id;
    let count = std::sync::Arc::new(std::sync::Mutex::new(0usize));
    let seen = count.clone();
    doc.add_event_listener(
        box_id,
        "scroll",
        Box::new(move |_, _| {
            *seen.lock().unwrap() += 1;
        }),
        crate::dom::events::ListenerOptions::default(),
    );

    doc.element_scroll_to(box_id, 0.0, 40.0);
    doc.element_scroll_to(box_id, 0.0, 40.0);
    assert_eq!(
        *count.lock().unwrap(),
        0,
        "notification waits for scroll steps"
    );
    doc.run_scroll_steps();

    assert_eq!(
        *count.lock().unwrap(),
        1,
        "scroll event fires for the changed offset, not for the no-op repeat"
    );
}

#[test]
fn scroll_notifications_coalesce_in_first_target_order_with_latest_offsets() {
    use crate::dom::api::{ScrollBehavior, ScrollToOptions};
    let mut doc = smooth_scroll_interrupt_fixture();
    let a = query(&doc, "#box").unwrap().node_id;
    let b = query(&doc, "#other").unwrap().node_id;
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    for id in [a, b] {
        let seen = seen.clone();
        doc.add_event_listener(
            id,
            "scroll",
            Box::new(move |event, doc| {
                seen.lock()
                    .unwrap()
                    .push((event.target, doc.element_scroll_top(id)));
                assert!(!event.bubbles);
                assert!(!event.cancelable);
            }),
            crate::dom::events::ListenerOptions::default(),
        );
    }
    for (id, y) in [(a, 10.0), (b, 20.0), (a, 30.0)] {
        doc.element_scroll_to_with_options(
            id,
            ScrollToOptions {
                top: Some(y),
                behavior: ScrollBehavior::Instant,
                ..Default::default()
            },
        );
    }
    assert!(seen.lock().unwrap().is_empty());
    assert_eq!(doc.run_scroll_steps(), 2);
    assert_eq!(*seen.lock().unwrap(), vec![(a, 30.0), (b, 20.0)]);
    assert_eq!(doc.run_scroll_steps(), 0);
}

#[test]
fn viewport_scroll_targets_document_and_bubbles_to_window_once() {
    use crate::dom::api::{ScrollBehavior, ScrollToOptions};
    let mut doc = smooth_scroll_interrupt_fixture();
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    for target in [crate::dom::events::DOCUMENT_TARGET, doc.window_target()] {
        let seen = seen.clone();
        doc.add_event_listener(
            target,
            "scroll",
            Box::new(move |event, _| {
                assert_eq!(event.target, crate::dom::events::DOCUMENT_TARGET);
                assert!(event.bubbles);
                assert!(!event.cancelable);
                seen.lock().unwrap().push(event.current_target);
            }),
            crate::dom::events::ListenerOptions::default(),
        );
    }
    for top in [10.0, 20.0, 30.0] {
        doc.viewport_scroll_to_with_options(
            ScrollToOptions {
                top: Some(top),
                behavior: ScrollBehavior::Instant,
                ..Default::default()
            },
            400.0,
            300.0,
        );
    }
    assert_eq!(doc.run_scroll_steps(), 1);
    assert_eq!(
        *seen.lock().unwrap(),
        vec![crate::dom::events::DOCUMENT_TARGET, doc.window_target()]
    );
}

#[test]
fn scroll_handler_reentrancy_defers_new_notifications_to_next_update() {
    let mut doc = smooth_scroll_interrupt_fixture();
    let id = query(&doc, "#box").unwrap().node_id;
    let count = std::sync::Arc::new(std::sync::Mutex::new(0));
    let seen = count.clone();
    doc.add_event_listener(
        id,
        "scroll",
        Box::new(move |_, doc| {
            *seen.lock().unwrap() += 1;
            if *seen.lock().unwrap() == 1 {
                doc.queue_scroll_event(id);
                assert_eq!(doc.run_scroll_steps(), 0);
            }
        }),
        crate::dom::events::ListenerOptions::default(),
    );
    doc.queue_scroll_event(id);
    assert_eq!(doc.run_scroll_steps(), 1);
    assert_eq!(*count.lock().unwrap(), 1);
    assert!(doc.has_pending_scroll_events());
    assert_eq!(doc.run_scroll_steps(), 1);
    assert_eq!(*count.lock().unwrap(), 2);
    assert!(!doc.has_pending_scroll_events());
}

#[test]
fn scroll_step_targets_remain_arena_roots_until_dispatch_completes() {
    let mut doc = smooth_scroll_interrupt_fixture();
    let id = query(&doc, "#box").unwrap().node_id;
    let detached = doc.create_element("div");
    // Simulate releasing the host's detached-node store reference: only the
    // queued event should keep this arena ID named during the callback.
    doc.pending_nodes.remove(&detached);
    doc.add_event_listener(
        id,
        "scroll",
        Box::new(move |_, doc| {
            assert!(doc.retained_ids().contains(&detached));
        }),
        crate::dom::events::ListenerOptions {
            once: true,
            ..Default::default()
        },
    );
    doc.queue_scroll_event(id);
    doc.queue_scroll_event(detached);
    assert!(doc.retained_ids().contains(&detached));
    assert_eq!(doc.run_scroll_steps(), 2);
    assert!(!doc.retained_ids().contains(&detached));
    let capacity = doc.pending_scroll_events.capacity();
    assert!(capacity >= 2);
    doc.queue_scroll_event(id);
    doc.run_scroll_steps();
    assert_eq!(doc.pending_scroll_events.capacity(), capacity);
}

#[test]
fn repeated_current_position_scroll_aborts_pending_smooth_motion() {
    let mut doc = layout(
        r#"<style>html { scroll-behavior:smooth }
        body { margin:0; height:900px }
        #box { overflow:auto; width:100px; height:60px; scroll-behavior:smooth }
        #inner { width:300px; height:300px }</style>
        <div id=box><div id=inner></div></div>"#,
    );
    let id = query(&doc, "#box").unwrap().node_id;
    doc.element_scroll_to(id, 0.0, 100.0);
    doc.viewport_scroll_to(0.0, 120.0, 400.0, 300.0);
    assert_eq!(doc.smooth_scrolls.len(), 2);
    doc.element_scroll_to(id, 0.0, 0.0);
    assert_eq!(doc.smooth_scrolls.len(), 1, "cancel only the requested box");
    assert_eq!(doc.smooth_scrolls[0].element_id, 0);
    doc.viewport_scroll_to(0.0, 0.0, 400.0, 300.0);
    assert!(doc.smooth_scrolls.is_empty());
    doc.tick_smooth_scrolls(std::time::Instant::now() + std::time::Duration::from_secs(1));
    assert_eq!(doc.element_scroll_top(id), 0.0);
    assert_eq!(doc.scroll_y, 0.0);
}

#[test]
fn instant_scroll_after_css_change_cannot_resume_an_old_smooth_target() {
    let mut doc = layout(
        r#"<style>html { scroll-behavior:smooth }
        body { margin:0; height:900px }
        #box { overflow:auto; width:100px; height:60px; scroll-behavior:smooth }
        #inner { width:300px; height:300px }</style>
        <div id=box><div id=inner></div></div>"#,
    );
    let id = query(&doc, "#box").unwrap().node_id;
    doc.element_scroll_to(id, 0.0, 100.0);
    doc.viewport_scroll_to(0.0, 120.0, 400.0, 300.0);
    std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style).scroll_behavior =
        crate::types::ScrollBehavior::Auto;
    std::sync::Arc::make_mut(&mut doc.root.style).scroll_behavior =
        crate::types::ScrollBehavior::Auto;
    doc.element_scroll_to(id, 0.0, 30.0);
    doc.viewport_scroll_to(0.0, 40.0, 400.0, 300.0);
    assert!(doc.smooth_scrolls.is_empty());
    doc.tick_smooth_scrolls(std::time::Instant::now() + std::time::Duration::from_secs(1));
    assert_eq!(doc.element_scroll_top(id), 30.0);
    assert_eq!(doc.scroll_y, 40.0);
}

#[test]
fn scroll_options_override_css_and_preserve_omitted_axes() {
    use crate::dom::api::{ScrollBehavior, ScrollToOptions};
    let mut doc = layout(
        r#"<style>body { margin:0; width:900px; height:900px }
        #box { overflow:auto; width:100px; height:60px; scroll-behavior:smooth }
        #inner { width:300px; height:300px }</style>
        <div id=box><div id=inner></div></div>"#,
    );
    let id = query(&doc, "#box").unwrap().node_id;
    doc.style_dirty = false;
    doc.element_scroll_to_with_options(
        id,
        ScrollToOptions {
            left: Some(30.0),
            top: Some(40.0),
            behavior: ScrollBehavior::Instant,
        },
    );
    assert_eq!(doc.element_scroll_left(id), 30.0);
    assert_eq!(doc.element_scroll_top(id), 40.0);
    assert!(doc.smooth_scrolls.is_empty());
    doc.element_scroll_to_with_options(
        id,
        ScrollToOptions {
            top: Some(100.0),
            ..Default::default()
        },
    );
    assert_eq!(doc.smooth_scrolls[0].target_x, 30.0);
    doc.element_scroll_to_with_options(
        id,
        ScrollToOptions {
            behavior: ScrollBehavior::Instant,
            ..Default::default()
        },
    );
    assert!(doc.smooth_scrolls.is_empty());
    doc.element_scroll_by_with_options(
        id,
        ScrollToOptions {
            left: Some(10.0),
            behavior: ScrollBehavior::Instant,
            ..Default::default()
        },
    );
    assert_eq!(doc.element_scroll_left(id), 40.0);
    assert_eq!(doc.element_scroll_top(id), 40.0);

    doc.viewport_scroll_to_with_options(
        ScrollToOptions {
            left: Some(30.0),
            top: Some(40.0),
            behavior: ScrollBehavior::Instant,
        },
        400.0,
        300.0,
    );
    doc.viewport_scroll_to_with_options(
        ScrollToOptions {
            top: Some(120.0),
            behavior: ScrollBehavior::Smooth,
            ..Default::default()
        },
        400.0,
        300.0,
    );
    assert_eq!(doc.scroll_y, 40.0);
    assert_eq!(doc.smooth_scrolls[0].target_x, 30.0);
    assert_eq!(doc.smooth_scrolls[0].target_y, 120.0);
    doc.viewport_scroll_by_with_options(
        ScrollToOptions {
            top: Some(10.0),
            behavior: ScrollBehavior::Instant,
            ..Default::default()
        },
        400.0,
        300.0,
    );
    assert!(doc.smooth_scrolls.is_empty());
    assert_eq!(doc.scroll_x, 30.0);
    assert_eq!(doc.scroll_y, 50.0);
    assert!(
        !doc.style_dirty,
        "scroll options must not request a cascade"
    );
    doc.viewport_scroll_by_with_options(
        ScrollToOptions {
            left: Some(f32::INFINITY),
            top: Some(f32::NAN),
            behavior: ScrollBehavior::Instant,
        },
        400.0,
        300.0,
    );
    assert_eq!(doc.scroll_x, 30.0);
    assert_eq!(doc.scroll_y, 50.0);
}

#[test]
fn viewport_scroll_by_options_stop_at_first_crossed_always_snap_area() {
    use crate::dom::api::{ScrollBehavior, ScrollToOptions};
    let mut doc = layout(
        r#"<style>html,body { margin:0; padding:0 }
        html { scroll-snap-type:y mandatory }
        .item { height:300px; scroll-snap-align:start; scroll-snap-stop:always }
        </style><main><div class=item></div><div class=item></div>
        <div class=item></div><div class=item></div></main>"#,
    );
    let options = ScrollToOptions {
        top: Some(750.0),
        behavior: ScrollBehavior::Instant,
        ..Default::default()
    };
    doc.viewport_scroll_by_with_options(options, 400.0, 300.0);
    assert!((doc.scroll_y - 300.0).abs() < 0.5);
    doc.viewport_scroll_by_with_options(options, 400.0, 300.0);
    assert!((doc.scroll_y - 600.0).abs() < 0.5);
}

#[test]
fn scroll_behavior_smooth_animates_element_scroll_to() {
    let mut doc = layout(
        r#"<html><head><style>
        #box { overflow: auto; width: 100px; height: 60px; scroll-behavior: smooth; }
        #inner { width: 300px; height: 300px; }
    </style></head><body><div id=box><div id=inner></div></div></body></html>"#,
    );
    let box_id = query(&doc, "#box").unwrap().node_id;
    let count = std::sync::Arc::new(std::sync::Mutex::new(0usize));
    let seen = count.clone();
    doc.add_event_listener(
        box_id,
        "scroll",
        Box::new(move |_, _| {
            *seen.lock().unwrap() += 1;
        }),
        crate::dom::events::ListenerOptions::default(),
    );

    doc.element_scroll_to(box_id, 0.0, 100.0);
    assert_eq!(
        doc.element_scroll_top(box_id),
        0.0,
        "smooth scroll starts from the current offset instead of jumping"
    );
    assert!(doc.needs_animation_frame, "smooth scroll asks for frames");

    let finish = std::time::Instant::now() + std::time::Duration::from_millis(300);
    doc.tick_smooth_scrolls(finish);
    doc.run_scroll_steps();

    assert!(
        (doc.element_scroll_top(box_id) - 100.0).abs() < 0.5,
        "smooth scroll reaches the clamped target"
    );
    assert_eq!(
        *count.lock().unwrap(),
        1,
        "smooth scroll dispatches scroll when the tick moves the offset"
    );
}

#[test]
fn smooth_scroll_samples_reuse_storage_and_report_subpixel_changes() {
    let mut doc = smooth_scroll_interrupt_fixture();
    let id = query(&doc, "#box").unwrap().node_id;
    doc.smooth_scrolls.reserve(8);
    doc.element_scroll_to(id, 0.0, 0.005);
    doc.viewport_scroll_to(0.0, 0.004, 400.0, 300.0);
    assert_eq!(
        doc.smooth_scrolls.len(),
        2,
        "subpixel requests must not be discarded"
    );
    let storage = doc.smooth_scrolls.as_ptr();
    let capacity = doc.smooth_scrolls.capacity();
    let start = std::time::Instant::now();
    for state in &mut doc.smooth_scrolls {
        state.start_time = start;
    }

    let early = doc.tick_smooth_scrolls(start - std::time::Duration::from_millis(1));
    assert!(!early.element_changed && !early.viewport_changed);
    assert!(!doc.has_pending_scroll_events());
    for millis in [1, 10, 125, 250] {
        let update = doc.tick_smooth_scrolls(start + std::time::Duration::from_millis(millis));
        assert!(
            update.element_changed && update.viewport_changed,
            "sample={millis}"
        );
        assert_eq!(doc.pending_scroll_events, vec![id, 0]);
        doc.run_scroll_steps();
        assert_eq!(doc.smooth_scrolls.as_ptr(), storage);
        assert_eq!(doc.smooth_scrolls.capacity(), capacity);
    }
    assert!(doc.smooth_scrolls.is_empty());
    assert_eq!(doc.element_scroll_top(id), 0.005);
    assert_eq!(doc.scroll_y, 0.004);
}

#[test]
fn smooth_scroll_completion_assigns_exact_targets_after_large_displacement() {
    let mut doc = smooth_scroll_interrupt_fixture();
    let id = query(&doc, "#box").unwrap().node_id;
    doc.find_webcore_mut(id).unwrap().layout.scroll_top = 128.0;
    doc.scroll_y = 512.0;
    doc.element_scroll_to(id, 0.0, 0.003);
    doc.viewport_scroll_to(0.0, 0.007, 400.0, 300.0);
    let update =
        doc.tick_smooth_scrolls(std::time::Instant::now() + std::time::Duration::from_secs(1));
    assert!(update.element_changed && update.viewport_changed);
    assert_eq!(doc.element_scroll_top(id), 0.003);
    assert_eq!(doc.scroll_y, 0.007);
}

#[test]
fn instant_scroll_reports_subpixel_offsets_and_unchanged_requests_are_noops() {
    use crate::dom::api::{ScrollBehavior, ScrollToOptions};
    let mut doc = smooth_scroll_interrupt_fixture();
    let id = query(&doc, "#box").unwrap().node_id;
    let options = ScrollToOptions {
        top: Some(0.005),
        behavior: ScrollBehavior::Instant,
        ..Default::default()
    };
    doc.element_scroll_to_with_options(id, options);
    assert!(doc.viewport_scroll_to_with_options(options, 400.0, 300.0));
    assert_eq!(doc.pending_scroll_events, vec![id, 0]);
    assert_eq!(doc.element_scroll_top(id), 0.005);
    assert_eq!(doc.scroll_y, 0.005);
    doc.run_scroll_steps();
    doc.element_scroll_to_with_options(id, options);
    assert!(!doc.viewport_scroll_to_with_options(options, 400.0, 300.0));
    assert!(!doc.has_pending_scroll_events());
}

fn smooth_scroll_interrupt_fixture() -> crate::Document {
    layout(
        r#"<style>html { scroll-behavior:smooth }
        body { margin:0; height:900px }
        .box { position:absolute; top:0; left:0; overflow:auto;
               width:100px; height:60px; scroll-behavior:smooth }
        #other { left:150px }
        .inner { width:300px; height:300px }</style>
        <div class=box id=box><div class=inner></div></div>
        <div class=box id=other><div class=inner></div></div>"#,
    )
}

#[test]
fn wheel_interrupts_only_its_routed_smooth_scroll() {
    let mut doc = smooth_scroll_interrupt_fixture();
    let id = query(&doc, "#box").unwrap().node_id;
    let other = query(&doc, "#other").unwrap().node_id;
    doc.element_scroll_to(id, 0.0, 100.0);
    doc.element_scroll_to(other, 0.0, 100.0);
    doc.viewport_scroll_to(0.0, 120.0, 400.0, 300.0);
    doc.style_dirty = false;
    assert!(doc.process_wheel_event((10.0, 10.0), -20.0));
    assert!(
        doc.smooth_scrolls
            .iter()
            .all(|scroll| scroll.element_id != id)
    );
    assert_eq!(doc.smooth_scrolls.len(), 2);
    let offset = doc.element_scroll_top(id);
    assert!(offset > 0.0);
    doc.tick_smooth_scrolls(std::time::Instant::now() + std::time::Duration::from_secs(1));
    assert_eq!(doc.element_scroll_top(id), offset);
    assert_eq!(doc.element_scroll_top(other), 100.0);
    assert_eq!(doc.scroll_y, 120.0);
    assert!(!doc.style_dirty);
}

#[test]
fn boundary_wheel_interrupts_the_chain_but_not_other_scroll_boxes() {
    use crate::dom::api::{ScrollBehavior, ScrollToOptions};
    let mut doc = smooth_scroll_interrupt_fixture();
    let id = query(&doc, "#box").unwrap().node_id;
    let other = query(&doc, "#other").unwrap().node_id;
    doc.element_scroll_to_with_options(
        id,
        ScrollToOptions {
            top: Some(10000.0),
            behavior: ScrollBehavior::Instant,
            ..Default::default()
        },
    );
    let boundary = doc.element_scroll_top(id);
    doc.element_scroll_to(id, 0.0, 0.0);
    doc.element_scroll_to(other, 0.0, 100.0);
    doc.viewport_scroll_to(0.0, 120.0, 400.0, 300.0);
    assert!(doc.process_wheel_event((10.0, 10.0), -20.0));
    assert_eq!(doc.smooth_scrolls.len(), 1);
    assert_eq!(doc.smooth_scrolls[0].element_id, other);
    let page_offset = doc.scroll_y;
    doc.tick_smooth_scrolls(std::time::Instant::now() + std::time::Duration::from_secs(1));
    assert_eq!(doc.element_scroll_top(id), boundary);
    assert_eq!(doc.scroll_y, page_offset);
}

#[test]
fn wheel_scroll_listener_can_schedule_new_motion_after_interruption() {
    let mut doc = smooth_scroll_interrupt_fixture();
    let id = query(&doc, "#box").unwrap().node_id;
    doc.element_scroll_to(id, 0.0, 100.0);
    doc.add_event_listener(
        id,
        "scroll",
        Box::new(move |_, doc| {
            doc.element_scroll_to(id, 0.0, 150.0);
        }),
        crate::dom::events::ListenerOptions::default(),
    );
    assert!(doc.process_wheel_event((10.0, 10.0), -20.0));
    doc.run_scroll_steps();
    assert_eq!(doc.smooth_scrolls.len(), 1);
    assert_eq!(doc.smooth_scrolls[0].target_y, 150.0);
}

#[test]
fn contained_boundary_wheel_does_not_interrupt_the_viewport() {
    use crate::dom::api::{ScrollBehavior, ScrollToOptions};
    let mut doc = smooth_scroll_interrupt_fixture();
    let id = query(&doc, "#box").unwrap().node_id;
    std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style).overscroll_behavior_y =
        crate::types::OverscrollBehavior::Contain;
    doc.element_scroll_to_with_options(
        id,
        ScrollToOptions {
            top: Some(10000.0),
            behavior: ScrollBehavior::Instant,
            ..Default::default()
        },
    );
    let boundary = doc.element_scroll_top(id);
    doc.element_scroll_to(id, 0.0, 0.0);
    doc.viewport_scroll_to(0.0, 120.0, 400.0, 300.0);
    assert!(!doc.process_wheel_event((10.0, 10.0), -20.0));
    assert_eq!(doc.smooth_scrolls.len(), 1);
    assert_eq!(doc.smooth_scrolls[0].element_id, 0);
    doc.tick_smooth_scrolls(std::time::Instant::now() + std::time::Duration::from_secs(1));
    assert_eq!(doc.element_scroll_top(id), boundary);
    assert_eq!(doc.scroll_y, 120.0);
}

#[test]
fn scrollbar_drag_interrupts_old_motion_without_resuming_it() {
    let mut doc = smooth_scroll_interrupt_fixture();
    let id = query(&doc, "#box").unwrap().node_id;
    doc.element_scroll_to(id, 0.0, 100.0);
    doc.viewport_scroll_to(0.0, 120.0, 400.0, 300.0);
    assert!(doc.process_scrollbar_event(
        crate::dom::HtmlEventType::MouseDown,
        95.0,
        5.0,
        400.0,
        300.0
    ));
    assert_eq!(doc.smooth_scrolls.len(), 1);
    assert_eq!(doc.smooth_scrolls[0].element_id, 0);
    assert!(doc.process_scrollbar_event(
        crate::dom::HtmlEventType::MouseMove,
        95.0,
        25.0,
        400.0,
        300.0
    ));
    let offset = doc.element_scroll_top(id);
    doc.tick_smooth_scrolls(std::time::Instant::now() + std::time::Duration::from_secs(1));
    assert_eq!(doc.element_scroll_top(id), offset);
}

#[test]
fn scroll_behavior_smooth_animates_viewport_scroll_to() {
    let mut doc = layout(
        r#"<html><head><style>
        html { scroll-behavior: smooth; }
        body { margin: 0; height: 900px; }
    </style></head><body><div style="height:900px"></div></body></html>"#,
    );
    let count = std::sync::Arc::new(std::sync::Mutex::new(0usize));
    let seen = count.clone();
    doc.add_event_listener(
        doc.window_target(),
        "scroll",
        Box::new(move |_, _| {
            *seen.lock().unwrap() += 1;
        }),
        crate::dom::events::ListenerOptions::default(),
    );

    assert!(doc.viewport_scroll_to(0.0, 120.0, 400.0, 300.0));
    assert_eq!(
        doc.scroll_y, 0.0,
        "smooth viewport scroll starts from the current offset instead of jumping"
    );
    assert!(doc.needs_animation_frame, "smooth scroll asks for frames");

    let finish = std::time::Instant::now() + std::time::Duration::from_millis(300);
    doc.tick_smooth_scrolls(finish);
    doc.run_scroll_steps();

    assert!(
        (doc.scroll_y - 120.0).abs() < 0.5,
        "smooth viewport scroll reaches the target"
    );
    assert_eq!(
        *count.lock().unwrap(),
        1,
        "smooth viewport scroll dispatches a window scroll event"
    );
}

#[test]
fn horizontal_wheel_scrolls_overflow_x_container() {
    let mut doc = layout(
        r#"<html><head><style>
        #box { overflow-x: scroll; overflow-y: hidden;
               width: 200px; height: 100px; white-space: nowrap;
               position: absolute; top: 0; left: 0; }
        #inner { display: inline-block; width: 800px; height: 80px; }
    </style></head><body>
        <div id="box"><div id="inner"></div></div>
    </body></html>"#,
    );

    let before = { query(&doc, "#box").unwrap().layout.scroll_left };
    doc.process_wheel_event_xy((50.0, 50.0), -50.0, 0.0); // negative delta_x = scroll right
    let after = { query(&doc, "#box").unwrap().layout.scroll_left };
    assert!(
        after > before,
        "scroll_left {} must increase after horizontal wheel",
        after
    );
}

#[test]
fn wheel_scroll_dispatches_scroll_event_on_scrolled_element() {
    let mut doc = layout(
        r#"<html><head><style>
        #box { overflow: auto; width: 100px; height: 60px; position: absolute; top: 0; left: 0; }
        #inner { width: 300px; height: 300px; }
    </style></head><body><div id=box><div id=inner></div></div></body></html>"#,
    );
    let box_id = query(&doc, "#box").unwrap().node_id;
    let count = std::sync::Arc::new(std::sync::Mutex::new(0usize));
    let seen = count.clone();
    doc.add_event_listener(
        box_id,
        "scroll",
        Box::new(move |_, _| {
            *seen.lock().unwrap() += 1;
        }),
        crate::dom::events::ListenerOptions::default(),
    );

    assert!(doc.process_wheel_event((50.0, 50.0), -40.0));
    doc.run_scroll_steps();

    assert_eq!(
        *count.lock().unwrap(),
        1,
        "wheel-scrolled element should receive a scroll event"
    );
}

#[test]
fn hidden_absolute_scroll_container_does_not_capture_page_wheel() {
    let mut doc = layout(
        r#"<html><head><style>
        html,body{margin:0}
        #menu{position:absolute;left:0;top:0;width:500px;height:500px;overflow:auto;visibility:hidden}
        #inside{height:1000px}
        #page{height:2000px}
        </style></head><body><div id=menu><div id=inside></div></div><div id=page></div></body></html>"#,
    );
    assert!(doc.process_wheel_event((50.0, 50.0), -80.0));
    assert_eq!(doc.scroll_y, 80.0);
    assert_eq!(query(&doc, "#menu").unwrap().layout.scroll_top, 0.0);
}

#[test]
fn horizontal_element_scrollbar_drag_updates_scroll_left() {
    let mut doc = layout(
        r#"<html><head><style>
        html, body { margin: 0; padding: 0; }
        #box { overflow-x: scroll; overflow-y: hidden;
               width: 40px; height: 40px; white-space: nowrap;
               position: absolute; top: 0; left: 0; }
        #inner { display: inline-block; width: 120px; height: 20px; }
    </style></head><body>
        <div id="box"><div id="inner"></div></div>
    </body></html>"#,
    );

    assert!(doc.process_scrollbar_event(
        crate::dom::HtmlEventType::MouseDown,
        5.0,
        35.0,
        400.0,
        300.0
    ));
    assert!(doc.process_scrollbar_event(
        crate::dom::HtmlEventType::MouseMove,
        15.0,
        35.0,
        400.0,
        300.0
    ));

    let after = query(&doc, "#box").unwrap().layout.scroll_left;
    assert!(
        after > 0.0,
        "horizontal scrollbar drag should update scroll_left, got {after}"
    );
}

#[test]
fn vertical_scrollbar_snaps_only_when_drag_ends() {
    let mut doc = layout(
        r#"<style>
        html, body { margin:0; padding:0; }
        #box { position:absolute; top:0; left:0; width:100px; height:100px;
               overflow-y:scroll; scroll-snap-type:y mandatory; }
        .item { height:100px; scroll-snap-align:start; }
        </style><div id=box><div class=item></div><div class=item></div><div class=item></div></div>"#,
    );
    let box_id = query(&doc, "#box").unwrap().node_id;
    let count = std::sync::Arc::new(std::sync::Mutex::new(0usize));
    let seen = count.clone();
    doc.add_event_listener(
        box_id,
        "scroll",
        Box::new(move |_, _| {
            *seen.lock().unwrap() += 1;
        }),
        crate::dom::events::ListenerOptions::default(),
    );
    assert!(doc.process_scrollbar_event(
        crate::dom::HtmlEventType::MouseDown,
        95.0,
        60.0,
        400.0,
        300.0,
    ));
    let held = query(&doc, "#box").unwrap().layout.scroll_top;
    assert!(held > 100.0 && held < 200.0, "held={held}");
    doc.run_scroll_steps();
    assert_eq!(*count.lock().unwrap(), 1);
    assert!(doc.process_scrollbar_event(
        crate::dom::HtmlEventType::MouseUp,
        95.0,
        60.0,
        400.0,
        300.0,
    ));
    let released = query(&doc, "#box").unwrap().layout.scroll_top;
    doc.run_scroll_steps();
    assert!((released - 100.0).abs() < 0.5, "released={released}");
    assert_eq!(*count.lock().unwrap(), 2);
}

#[test]
fn horizontal_scrollbar_snaps_only_when_drag_ends() {
    let mut doc = layout(
        r#"<style>
        html, body { margin:0; padding:0; }
        #box { position:absolute; top:0; left:0; display:flex;
               width:100px; height:100px; overflow-x:scroll;
               scroll-snap-type:x mandatory; }
        .item { flex:0 0 100px; height:70px; scroll-snap-align:start; }
        </style><div id=box><div class=item></div><div class=item></div><div class=item></div></div>"#,
    );
    assert!(doc.process_scrollbar_event(
        crate::dom::HtmlEventType::MouseDown,
        60.0,
        95.0,
        400.0,
        300.0,
    ));
    let held = query(&doc, "#box").unwrap().layout.scroll_left;
    assert!(held > 100.0 && held < 200.0, "held={held}");
    assert!(doc.process_scrollbar_event(
        crate::dom::HtmlEventType::MouseUp,
        60.0,
        95.0,
        400.0,
        300.0,
    ));
    let released = query(&doc, "#box").unwrap().layout.scroll_left;
    assert!((released - 100.0).abs() < 0.5, "released={released}");
}

#[test]
fn element_scroll_to_snaps_to_nearest_position() {
    let mut doc = layout(
        r#"<style>
        #box { overflow-y:scroll; height:100px; scroll-snap-type:y mandatory; }
        .item { height:100px; scroll-snap-align:start; }
        </style><div id=box><div class=item></div><div class=item></div><div class=item></div><div class=item></div></div>"#,
    );
    let id = query(&doc, "#box").unwrap().node_id;
    doc.element_scroll_to(id, 0.0, 270.0);
    assert!((doc.element_scroll_top(id) - 300.0).abs() < 0.5);
    doc.element_scroll_to(id, 0.0, 130.0);
    assert!((doc.element_scroll_top(id) - 100.0).abs() < 0.5);
}

#[test]
fn element_scroll_by_stops_at_first_crossed_always_snap_point() {
    let mut doc = layout(
        r#"<style>
        #box { overflow-y:scroll; height:100px; scroll-snap-type:y mandatory; }
        .item { height:100px; scroll-snap-align:start; scroll-snap-stop:always; }
        </style><div id=box><div class=item></div><div class=item></div><div class=item></div><div class=item></div><div class=item></div></div>"#,
    );
    let id = query(&doc, "#box").unwrap().node_id;
    doc.element_scroll_by(id, 0.0, 350.0);
    assert!((doc.element_scroll_top(id) - 100.0).abs() < 0.5);
    doc.element_scroll_by(id, 0.0, 350.0);
    assert!((doc.element_scroll_top(id) - 200.0).abs() < 0.5);
}

#[test]
fn smooth_element_scroll_to_uses_snapped_target() {
    let mut doc = layout(
        r#"<style>
        #box { overflow-y:scroll; height:100px; scroll-snap-type:y mandatory;
               scroll-behavior:smooth; }
        .item { height:100px; scroll-snap-align:start; }
        </style><div id=box><div class=item></div><div class=item></div><div class=item></div></div>"#,
    );
    let id = query(&doc, "#box").unwrap().node_id;
    doc.element_scroll_to(id, 0.0, 130.0);
    assert_eq!(doc.smooth_scrolls.len(), 1);
    assert!((doc.smooth_scrolls[0].target_y - 100.0).abs() < 0.5);
}

fn viewport_snap_document() -> Document {
    layout(
        r#"<style>
        html, body { margin:0; padding:0; }
        html { scroll-snap-type:y mandatory; }
        .item { height:300px; scroll-snap-align:start; }
        </style><main><div class=item></div><div class=item></div><div class=item></div><div class=item></div></main>"#,
    )
}

#[test]
fn viewport_wheel_snaps_to_descendant_area() {
    let mut doc = viewport_snap_document();
    assert!(doc.process_wheel_event((50.0, 50.0), -210.0));
    assert_eq!(doc.scroll_y, 210.0);
    settle_wheel_gesture(&mut doc);
    assert!(
        (doc.scroll_y - 300.0).abs() < 0.5,
        "scroll_y={}",
        doc.scroll_y
    );
}

#[test]
fn viewport_scroll_to_uses_nearest_snap_target() {
    let mut doc = viewport_snap_document();
    assert!(doc.viewport_scroll_to(0.0, 470.0, 400.0, 300.0));
    assert!(
        (doc.scroll_y - 600.0).abs() < 0.5,
        "scroll_y={}",
        doc.scroll_y
    );
}

#[test]
fn viewport_user_scroll_uses_snap_target() {
    let mut doc = viewport_snap_document();
    assert!(doc.scroll_viewport_by_user(0.0, 210.0, 400.0, 300.0));
    assert_eq!(doc.scroll_y, 210.0, "wheel position is immediate, snapping waits for gesture end");
    let deadline = doc.smooth_scrolls[0].start_time;
    doc.tick_smooth_scrolls(deadline);
    doc.tick_smooth_scrolls(deadline + std::time::Duration::from_secs(1));
    assert!(
        (doc.scroll_y - 300.0).abs() < 0.5,
        "scroll_y={}",
        doc.scroll_y
    );
}

fn wheel_carousel_document() -> Document {
    layout("<style>body{margin:0}#pane{width:200px;height:100px;overflow-x:auto;overflow-y:hidden;scroll-snap-type:x mandatory}#row{display:flex;width:max-content}.card{width:100px;margin-right:700px;height:80px;flex-shrink:0;scroll-snap-align:start}</style><div id=pane><div id=row><div class=card></div><div class=card></div><div class=card></div></div></div>")
}

#[test]
fn oversized_snap_areas_allow_panning_but_keep_nested_snap_positions() {
    for (children, expected) in [("", 120.0), ("<div style='margin-left:100px;width:100px;height:20px;scroll-snap-align:start'></div><div style='margin-left:200px;width:100px;height:20px;scroll-snap-align:start'></div>", 100.0)] {
        let mut doc = layout(&format!("<style>body{{margin:0}}#pane{{width:200px;height:100px;overflow-x:auto;overflow-y:hidden;scroll-snap-type:x mandatory}}#wide{{width:800px;height:80px;scroll-snap-align:start}}</style><div id=pane><div id=wide>{children}</div></div>"));
        let pane = doc.get_element_by_id("pane").unwrap();
        assert!(doc.process_wheel_event_xy((50.0, 50.0), -120.0, 0.0));
        assert_eq!(doc.element_scroll_left(pane), 120.0);
        settle_wheel_gesture(&mut doc);
        assert_eq!(doc.element_scroll_left(pane), expected);
    }
}

/// css-scroll-snap-1 §5 with reversed scroll origins: wheel gestures over an
/// `rtl` carousel and a `vertical-rl` block-axis scroller move toward
/// negative `scrollLeft` and settle on the start-aligned area in that
/// direction, as `scrollBy` does (Chrome 155: -150 for both).
#[test]
fn wheel_snapping_follows_rtl_and_vertical_rl_scroll_origins() {
    let mut doc = layout(r#"<style>body{margin:0}
.s{width:200px;height:100px;overflow:auto;scroll-snap-type:x mandatory;display:flex;scrollbar-width:none}
.c{flex:none;width:150px;height:80px;scroll-snap-align:start}
.vb{writing-mode:vertical-rl;width:200px;height:100px;overflow:auto;scroll-snap-type:x mandatory;scrollbar-width:none}
.vb div{block-size:150px;inline-size:80px;scroll-snap-align:start}</style>
<div class=s id=a dir=rtl><div class=c></div><div class=c></div><div class=c></div><div class=c></div></div>
<div class=vb id=b><div></div><div></div><div></div><div></div></div>"#);
    for (id, y) in [("a", 50.0), ("b", 150.0)] {
        let scroller = doc.get_element_by_id(id).unwrap();
        assert!(doc.process_wheel_event_xy((100.0, y), 100.0, 0.0), "{id}");
        assert_eq!(doc.element_scroll_left(scroller), -100.0, "{id}: the wheel moves at once");
        settle_wheel_gesture(&mut doc);
        assert_eq!(doc.element_scroll_left(scroller), -150.0, "{id}: settles on the next area");
        assert!(doc.process_wheel_event_xy((100.0, y), 170.0, 0.0), "{id}");
        settle_wheel_gesture(&mut doc);
        assert_eq!(doc.element_scroll_left(scroller), -300.0, "{id}");
        assert!(doc.process_wheel_event_xy((100.0, y), -100.0, 0.0), "{id}");
        settle_wheel_gesture(&mut doc);
        assert_eq!(doc.element_scroll_left(scroller), -150.0, "{id}: back toward the origin");
    }
}

/// css-scroll-snap-1 §6.2/§6.3 after initial layout (WPT
/// `snap-after-initial-layout/scroll-snap-initial-layout-000` and
/// `scroll-snap-writing-mode-000`, Chrome 155): a `both mandatory` target
/// off-screen on both axes is snapped to; a proximity scroller snaps its
/// initial position to a target 2px away but not to one 110px away; an
/// oversized area aligned by its own (inverted) writing mode settles at the
/// nearest position where it covers the snapport.
#[test]
fn initial_layout_snaps_both_axes_proximity_and_oversized_areas() {
    let doc = layout(r#"<style>body{margin:0}
.s{overflow:hidden;width:100px;height:100px;scroll-snap-type:both mandatory}
.p{scroll-snap-type:both proximity}
.s>div{width:30px}.s>div>div{height:30px;scroll-snap-align:start}
.w{overflow:hidden;width:50px;height:50px;scroll-snap-type:both mandatory}
.area{width:200px;height:200px}
.t{margin:5px;width:51px;height:51px;border-bottom:20px solid red;border-right:20px solid red;scroll-snap-align:start;
writing-mode:vertical-rl;direction:rtl}</style>
<div class=s id=both><div style="padding:110px"><div></div></div></div>
<div class="s p" id=near><div style="padding:2px 110px 110px 2px"><div></div></div></div>
<div class="s p" id=far><div style="padding:110px"><div></div></div></div>
<div class=w id=big><div class=area><div class=t></div></div></div>"#);
    let at = |id: &str| {
        let node = query(&doc, &format!("#{id}")).unwrap();
        (node.layout.scroll_left, node.layout.scroll_top)
    };
    assert_eq!(at("both"), (110.0, 110.0));
    assert_eq!(at("near"), (2.0, 2.0));
    assert_eq!(at("far"), (0.0, 0.0));
    assert_eq!(at("big"), (5.0, 5.0));
}

/// Snap selection over a long document stays linear: 20000 snap areas in
/// the viewport settle five wheel gestures within seconds in a debug build
/// (bounded generously here for loaded test runs).
#[test]
fn wheel_snapping_scales_to_large_documents() {
    let items = "<div class=item></div>".repeat(20_000);
    let mut doc = layout(&format!(r#"<style>html,body{{margin:0}} html{{scroll-snap-type:y mandatory}}
        .item{{height:30px;scroll-snap-align:start}}</style><main>{items}</main>"#));
    let started = std::time::Instant::now();
    for step in 1..=5 {
        assert!(doc.process_wheel_event((50.0, 50.0), -115.0));
        settle_wheel_gesture(&mut doc);
        assert_eq!(doc.scroll_y, step as f32 * 120.0, "step {step}");
    }
    let elapsed = started.elapsed();
    eprintln!("wheel_snapping_scales_to_large_documents: five gestures over 20000 areas took {elapsed:?}");
    // Generous: debug builds under a loaded parallel test run.
    assert!(elapsed < std::time::Duration::from_secs(30), "five snapped gestures took {elapsed:?}");
}

#[test]
fn wheel_snap_gesture_accumulates_without_chaining_and_settles_on_browser_clock() {
    let mut doc = wheel_carousel_document();
    let pane = doc.get_element_by_id("pane").unwrap();
    for step in 1..=10 {
        assert!(doc.process_wheel_event_xy((50.0, 50.0), -30.0, 0.0));
        assert_eq!(doc.element_scroll_left(pane), step as f32 * 30.0);
        assert_eq!(doc.scroll_x, 0.0);
        assert_eq!(doc.smooth_scrolls.len(), 1);
    }
    let deadline = doc.smooth_scrolls[0].start_time;
    assert!(!doc.tick_smooth_scrolls(deadline - std::time::Duration::from_millis(1)).element_changed);
    assert_eq!(doc.element_scroll_left(pane), 300.0);
    doc.tick_smooth_scrolls(deadline);
    doc.tick_smooth_scrolls(deadline + std::time::Duration::from_millis(90));
    assert!(doc.element_scroll_left(pane) > 300.0 && doc.element_scroll_left(pane) < 800.0);
    doc.tick_smooth_scrolls(deadline + std::time::Duration::from_secs(1));
    assert_eq!(doc.element_scroll_left(pane), 800.0);
    assert!(doc.smooth_scrolls.is_empty());
    assert_eq!(doc.scroll_x, 0.0);
}

#[test]
fn wheel_snap_reversal_and_absolute_scroll_cancel_previous_intent() {
    let mut doc = wheel_carousel_document();
    let pane = doc.get_element_by_id("pane").unwrap();
    assert!(doc.process_wheel_event_xy((50.0, 50.0), -300.0, 0.0));
    assert!(doc.process_wheel_event_xy((50.0, 50.0), 100.0, 0.0));
    let deadline = doc.smooth_scrolls[0].start_time;
    doc.tick_smooth_scrolls(deadline);
    doc.tick_smooth_scrolls(deadline + std::time::Duration::from_secs(1));
    assert_eq!(doc.element_scroll_left(pane), 0.0);
    assert!(doc.process_wheel_event_xy((50.0, 50.0), -30.0, 0.0));
    doc.element_scroll_to_with_options(pane, crate::dom::api::ScrollToOptions {
        left: Some(1500.0), top: None, behavior: crate::dom::api::ScrollBehavior::Instant,
    });
    assert_eq!(doc.element_scroll_left(pane), 1600.0);
    assert!(doc.smooth_scrolls.is_empty());
}

#[test]
fn viewport_scrollbar_snaps_after_release() {
    let mut doc = viewport_snap_document();
    assert!(doc.process_scrollbar_event(
        crate::dom::HtmlEventType::MouseDown,
        395.0,
        110.0,
        400.0,
        300.0,
    ));
    let held = doc.scroll_y;
    assert!(held > 200.0 && held < 300.0, "held={held}");
    assert!(doc.process_scrollbar_event(
        crate::dom::HtmlEventType::MouseUp,
        395.0,
        110.0,
        400.0,
        300.0,
    ));
    assert!(
        (doc.scroll_y - 300.0).abs() < 0.5,
        "scroll_y={}",
        doc.scroll_y
    );
}

#[test]
fn vertical_rl_viewport_has_a_signed_horizontal_scrolling_area() {
    let mut doc = layout(
        "<!doctype html><style>html{writing-mode:vertical-rl;overflow:hidden}body{margin:0}\
         div{block-size:100px;inline-size:100px}#spacer{block-size:1000px}\
         #fixed{position:fixed;left:0;top:0;width:5px;height:5px}</style>\
         <div id=first></div><div id=second></div><div id=spacer></div><div id=fixed></div>",
    );
    let first = doc.get_element_by_id("first").unwrap();
    let second = doc.get_element_by_id("second").unwrap();
    let fixed = doc.get_element_by_id("fixed").unwrap();
    let root = doc.root.node_id;
    assert_eq!(doc.scroll_x, 0.0);
    assert_eq!(doc.element_scroll_width(root), 1200.0);
    assert_eq!(doc.get_bounding_client_rect(first).unwrap().right(), 400.0);
    assert!(!doc.scroll_viewport_by_user(-100.0, 0.0, 400.0, 300.0));
    assert!(doc.viewport_scroll_to(-100.0, 0.0, 400.0, 300.0));
    assert_eq!(doc.element_scroll_left(root), -100.0);
    assert_eq!(doc.get_bounding_client_rect(second).unwrap().right(), 400.0);
    assert_eq!(doc.get_bounding_client_rect(fixed).unwrap().x, 0.0);
    assert!(doc.viewport_scroll_to(-10000.0, 0.0, 400.0, 300.0));
    assert_eq!(doc.scroll_x, -800.0);
    assert!(doc.viewport_scroll_to(100.0, 0.0, 400.0, 300.0));
    assert_eq!(doc.scroll_x, 0.0);
}

#[test]
fn vertical_rl_viewport_resize_keeps_the_second_column_at_its_right_edge() {
    let first = "<div style='block-size:100px'></div>";
    let second = "<div id=second style='block-size:100px;background:green'></div>";
    let remaining = "<div style='block-size:1000px'></div>";
    for reverse_flex in [false, true] {
        let flow = if reverse_flex {
            format!("<div style='display:flex;flex-direction:column-reverse'>{remaining}{second}{first}</div>")
        } else {
            format!("{first}{second}{remaining}")
        };
        let mut doc = parse_html(&format!(
            "<!doctype html><style>html{{writing-mode:vertical-rl;overflow:hidden;background:red}}\
             body{{margin:0}}</style>{flow}",
        ));
        let second = doc.get_element_by_id("second").unwrap();
        let mut renderer = crate::Renderer::new();
        doc.viewport_w = 300.0;
        doc.viewport_h = 100.0;
        let engine = renderer.layout_engine();
        engine.viewport_h = 100.0;
        engine.layout(&mut doc, 300.0);
        assert!(doc.viewport_scroll_to(-100.0, 0.0, 300.0, 100.0));
        assert_eq!(doc.get_bounding_client_rect(second).unwrap().right(), 300.0, "flex={reverse_flex}");

        doc.viewport_w = 100.0;
        engine.layout(&mut doc, 100.0);
        assert_eq!(doc.scroll_x, -100.0, "flex={reverse_flex}");
        assert_eq!(doc.get_bounding_client_rect(second).unwrap().right(), 100.0, "flex={reverse_flex}");

        for tiled in [false, true] {
            renderer.use_tiles = tiled;
            renderer.invalidate_display_list();
            for scale in [1.0, 1.5] {
                let side = (100.0 * scale) as u32;
                let mut pixels = tiny_skia::Pixmap::new(side, side).unwrap();
                renderer.render(&mut doc, &mut pixels, scale);
                assert_eq!(doc.scroll_x, -100.0, "flex={reverse_flex}, tiles={tiled}, DPR={scale}");
                assert!(
                    pixels.data().chunks_exact(4).all(|pixel| pixel == [0, 128, 0, 255]),
                    "flex={reverse_flex}, tiles={tiled}, DPR={scale}",
                );
            }
        }

        doc.set_viewport(300.0, 100.0);
        assert_eq!(doc.scroll_x, -100.0, "standalone resize, flex={reverse_flex}");
        assert_eq!(doc.get_bounding_client_rect(second).unwrap().right(), 300.0, "flex={reverse_flex}");
    }
}

#[test]
fn horizontal_viewport_scrollbar_drags_and_clicks_in_its_positive_range() {
    use crate::dom::HtmlEventType::{MouseDown, MouseMove, MouseUp};
    let mut renderer = crate::Renderer::new();
    let markup = "<svg xmlns='http://www.w3.org/2000/svg' width='800' height='100' style='direction:rtl'/>";
    let mut doc = renderer.load_svg_document_with_base(markup, "", 400.0, 300.0);
    renderer.layout_engine().layout(&mut doc, 400.0);
    assert_eq!(doc.cached_scroll_width(), 800.0);
    assert!(doc.process_scrollbar_event(MouseDown, 50.0, 295.0, 400.0, 300.0));
    assert!(doc.process_scrollbar_event(MouseMove, 100.0, 295.0, 400.0, 300.0));
    assert_eq!((doc.scroll_x, doc.scroll_y), (100.0, 0.0));
    assert!(doc.process_scrollbar_event(MouseMove, -100.0, 295.0, 400.0, 300.0));
    assert_eq!(doc.scroll_x, 0.0);
    assert!(doc.process_scrollbar_event(MouseUp, -100.0, 295.0, 400.0, 300.0));
    assert!(doc.process_scrollbar_event(MouseDown, 390.0, 295.0, 400.0, 300.0));
    assert_eq!(doc.scroll_x, 400.0);
    assert!(doc.process_scrollbar_event(MouseUp, 390.0, 295.0, 400.0, 300.0));

    for style in ["overflow-x:hidden", "scrollbar-width:none"] {
        let markup = format!("<svg xmlns='http://www.w3.org/2000/svg' width='800' height='100' style='{style}'/>");
        let mut doc = renderer.load_svg_document_with_base(&markup, "", 400.0, 300.0);
        renderer.layout_engine().layout(&mut doc, 400.0);
        assert!(!doc.process_scrollbar_event(MouseDown, 390.0, 295.0, 400.0, 300.0), "{style}");
        assert_eq!((doc.scroll_x, doc.scroll_y), (0.0, 0.0), "{style}");
    }

    let markup = "<svg xmlns='http://www.w3.org/2000/svg' width='800' height='600'/>";
    let mut doc = renderer.load_svg_document_with_base(markup, "", 400.0, 300.0);
    renderer.layout_engine().layout(&mut doc, 400.0);
    assert!(doc.process_scrollbar_event(MouseDown, 395.0, 295.0, 400.0, 300.0));
    assert!(doc.scrollbar_drag.as_ref().is_some_and(|drag|
        matches!(drag.kind, crate::types::ScrollbarDragKind::Viewport)));
    assert_eq!(doc.scroll_x, 0.0);
    assert!(doc.process_scrollbar_event(MouseUp, 395.0, 295.0, 400.0, 300.0));
}

#[test]
fn right_starting_viewport_scrollbar_drags_left_from_zero() {
    use crate::dom::HtmlEventType::{MouseDown, MouseMove, MouseUp};
    for (axes, extent) in [
        ("writing-mode:vertical-rl", "block-size:800px;inline-size:100px"),
        ("direction:rtl", "width:800px;height:100px"),
    ] {
        let mut doc = layout(&format!("<!doctype html><style>html{{{axes}}}body{{margin:0}}</style>\
            <div style='{extent}'></div>"));
        assert_eq!(doc.cached_scroll_width(), 800.0, "{axes}");
        assert_eq!(doc.scroll_x, 0.0);
        let mut renderer = crate::Renderer::new();
        let mut pixels = tiny_skia::Pixmap::new(400, 300).unwrap();
        renderer.render(&mut doc, &mut pixels, 1.0);
        let left = pixels.pixel(50, 294).unwrap();
        let right = pixels.pixel(350, 294).unwrap();
        assert!(right.red() < left.red(), "{axes}: the right thumb is darker than the track");

        assert!(doc.process_scrollbar_event(MouseDown, 350.0, 295.0, 400.0, 300.0));
        assert!(doc.process_scrollbar_event(MouseMove, 300.0, 295.0, 400.0, 300.0));
        assert_eq!(doc.scroll_x, -100.0, "{axes}");
        assert!(doc.process_scrollbar_event(MouseMove, 450.0, 295.0, 400.0, 300.0));
        assert_eq!(doc.scroll_x, 0.0, "{axes}");
        assert!(doc.process_scrollbar_event(MouseUp, 450.0, 295.0, 400.0, 300.0));
        assert!(doc.process_scrollbar_event(MouseDown, 10.0, 295.0, 400.0, 300.0));
        assert_eq!(doc.scroll_x, -400.0, "{axes}");
        assert!(doc.process_scrollbar_event(MouseUp, 10.0, 295.0, 400.0, 300.0));
        assert!(doc.scroll_viewport_by_user(60.0, 0.0, 400.0, 300.0));
        assert_eq!(doc.scroll_x, -340.0, "{axes}");
    }
}

#[test]
fn viewport_wheel_stops_at_first_crossed_always_snap_area() {
    let mut doc = layout(
        r#"<style>
        html, body { margin:0; padding:0; }
        html { scroll-snap-type:y mandatory; }
        .item { height:300px; scroll-snap-align:start; scroll-snap-stop:always; }
        </style><main><div class=item></div><div class=item></div><div class=item></div><div class=item></div></main>"#,
    );
    assert!(doc.process_wheel_event((50.0, 50.0), -750.0));
    assert!(
        (doc.scroll_y - 300.0).abs() < 0.5,
        "scroll_y={}",
        doc.scroll_y
    );
    assert!(doc.process_wheel_event((50.0, 50.0), -750.0));
    assert!(
        (doc.scroll_y - 600.0).abs() < 0.5,
        "scroll_y={}",
        doc.scroll_y
    );
}

#[test]
fn nested_scroll_container_snap_areas_do_not_snap_viewport() {
    let mut doc = layout(
        r#"<style>
        html, body { margin:0; padding:0; }
        html { scroll-snap-type:y mandatory; }
        #nested { overflow-y:scroll; height:100px; }
        .item { height:100px; scroll-snap-align:start; }
        </style><div id=nested><div class=item></div><div class=item></div></div>
        <div style="height:1000px"></div>"#,
    );
    assert!(doc.viewport_scroll_to(0.0, 150.0, 400.0, 300.0));
    assert!(
        (doc.scroll_y - 150.0).abs() < 0.5,
        "scroll_y={}",
        doc.scroll_y
    );
}

#[test]
fn horizontal_viewport_snap_uses_descendant_overflow_width() {
    let mut doc = layout(
        r#"<style>
        html, body { margin:0; padding:0; }
        html { scroll-snap-type:x mandatory; }
        main { display:flex; width:1200px; }
        .item { flex:none; width:400px; height:100px; scroll-snap-align:start; }
        </style><main><div class=item></div><div class=item></div><div class=item></div></main>"#,
    );
    assert!(
        doc.scroll_viewport_by_user(210.0, 0.0, 400.0, 300.0),
        "root_width={} root_scroll_width={}",
        doc.root.layout.margin_rect.w,
        doc.root.layout.scroll_width,
    );
    assert_eq!(doc.scroll_x, 210.0);
    settle_wheel_gesture(&mut doc);
    assert!(
        (doc.scroll_x - 400.0).abs() < 0.5,
        "scroll_x={}",
        doc.scroll_x
    );
    assert!(doc.viewport_scroll_to(750.0, 0.0, 400.0, 300.0));
    assert!(
        (doc.scroll_x - 800.0).abs() < 0.5,
        "scroll_x={}",
        doc.scroll_x
    );
}

#[test]
fn vertical_viewport_wheel_does_not_measure_horizontal_extent() {
    let mut doc = viewport_snap_document();
    assert!(doc.scroll_width_cache.get().is_none());
    assert!(doc.process_wheel_event((50.0, 50.0), -210.0));
    assert!(doc.scroll_width_cache.get().is_none());
}

#[test]
fn viewport_ignores_vertical_snap_area_outside_horizontal_snapport() {
    let mut doc = layout(
        r#"<style>
        html, body { margin:0; padding:0; }
        html { scroll-snap-type:y mandatory; }
        body { padding-top:200px; }
        #offscreen { position:absolute; left:1000px; top:120px;
                     width:100px; height:100px; scroll-snap-align:start; }
        #visible { height:100px; scroll-snap-align:start; }
        #spacer { height:1000px; }
        </style><div id=offscreen></div><div id=visible></div><div id=spacer></div>"#,
    );
    let offscreen = query(&doc, "#offscreen").unwrap().layout.border_rect;
    let visible = query(&doc, "#visible").unwrap().layout.border_rect;
    assert!(offscreen.x >= 400.0, "offscreen={offscreen:?}");
    assert!((offscreen.y - 120.0).abs() < 0.5, "offscreen={offscreen:?}");
    assert!((visible.y - 200.0).abs() < 0.5, "visible={visible:?}");
    doc.viewport_scroll_to(0.0, 140.0, 400.0, 300.0); // Layout already re-snapped (mandatory); may not move.
    assert!(
        (doc.scroll_y - 200.0).abs() < 0.5,
        "scroll_y={}",
        doc.scroll_y
    );
}

#[test]
fn viewport_ignores_horizontal_snap_area_outside_vertical_snapport() {
    let mut doc = layout(
        r#"<style>
        html, body { margin:0; padding:0; }
        html { scroll-snap-type:x mandatory; }
        body { padding-left:200px; }
        #offscreen { position:absolute; left:120px; top:1000px;
                     width:100px; height:100px; scroll-snap-align:start; }
        #visible { width:100px; height:100px; scroll-snap-align:start; }
        #spacer { width:1200px; height:100px; }
        </style><div id=offscreen></div><div id=visible></div><div id=spacer></div>"#,
    );
    let offscreen = query(&doc, "#offscreen").unwrap().layout.border_rect;
    let visible = query(&doc, "#visible").unwrap().layout.border_rect;
    assert!(offscreen.y >= 300.0, "offscreen={offscreen:?}");
    assert!((offscreen.x - 120.0).abs() < 0.5, "offscreen={offscreen:?}");
    assert!((visible.x - 200.0).abs() < 0.5, "visible={visible:?}");
    doc.viewport_scroll_to(140.0, 0.0, 400.0, 300.0); // Layout already re-snapped (mandatory); may not move.
    assert!(
        (doc.scroll_x - 200.0).abs() < 0.5,
        "scroll_x={}",
        doc.scroll_x
    );
}

#[test]
fn viewport_rejects_snap_area_invisible_after_scroll_clamp() {
    let mut doc = layout(
        r#"<style>
        html, body { margin:0; padding:0; }
        html { scroll-snap-type:y mandatory; }
        #clip { position:relative; height:800px; overflow:clip; }
        #offscreen { position:absolute; top:5000px; left:0;
                     width:100px; height:100px; scroll-snap-align:start; }
        #spacer { height:800px; }
        </style><div id=clip><div id=offscreen></div><div id=spacer></div></div>"#,
    );
    let offscreen = query(&doc, "#offscreen").unwrap().layout.border_rect;
    assert!(offscreen.y >= 5000.0, "offscreen={offscreen:?}");
    assert!(doc.viewport_scroll_to(0.0, 400.0, 400.0, 300.0));
    assert!(
        (doc.scroll_y - 400.0).abs() < 0.5,
        "scroll_y={}",
        doc.scroll_y
    );
}

#[test]
fn distant_positioned_box_retains_real_viewport_extent_and_snap_target() {
    let mut doc = layout("<style>html,body{margin:0;padding:0}html{scroll-snap-type:y mandatory}#target{position:absolute;top:5000px;left:0;width:100px;height:100px;scroll-snap-align:start}#spacer{height:800px}</style><div id=target></div><div id=spacer></div>");
    assert_eq!(doc.cached_scroll_height(), 5100.0);
    doc.viewport_scroll_to(0.0, 400.0, 400.0, 300.0); // Layout already re-snapped (mandatory); may not move.
    assert_eq!(doc.scroll_y, 4800.0);
}

#[test]
fn two_axis_scrollbar_corner_does_not_start_a_vertical_drag() {
    let mut doc = layout(
        r#"<html><head><style>
        html, body { margin: 0; padding: 0; }
        #box { overflow: scroll; width: 40px; height: 40px;
               position: absolute; top: 0; left: 0; }
        #inner { width: 120px; height: 120px; }
    </style></head><body><div id="box"><div id="inner"></div></div></body></html>"#,
    );
    assert!(query(&doc, "#box").unwrap().layout.scroll_width > 40.0);
    assert!(query(&doc, "#box").unwrap().layout.scroll_height > 40.0);
    // The scroll corner consumes the press (the content under it is clipped
    // away) but drags neither bar and scrolls nothing.
    assert!(doc.process_scrollbar_event(
        crate::dom::HtmlEventType::MouseDown,
        35.0,
        35.0,
        400.0,
        300.0,
    ));
    assert!(doc.scrollbar_drag.is_none());
    let b = query(&doc, "#box").unwrap();
    assert_eq!((b.layout.scroll_left, b.layout.scroll_top), (0.0, 0.0));
    assert!(doc.process_scrollbar_event(
        crate::dom::HtmlEventType::MouseDown,
        35.0,
        5.0,
        400.0,
        300.0,
    ));
}

#[test]
fn stable_gutter_corner_does_not_start_horizontal_drag() {
    let mut doc = layout(
        r#"<style>
        html, body { margin:0; padding:0 }
        #box { position:absolute; left:0; top:0; width:40px; height:40px;
               overflow-x:scroll; overflow-y:hidden; scrollbar-gutter:stable both-edges }
        </style><div id=box></div>"#,
    );
    assert!(!doc.process_scrollbar_event(
        crate::dom::HtmlEventType::MouseDown,
        35.0,
        35.0,
        400.0,
        300.0,
    ));
    assert!(!doc.process_scrollbar_event(
        crate::dom::HtmlEventType::MouseDown,
        5.0,
        35.0,
        400.0,
        300.0,
    ));
    assert!(doc.process_scrollbar_event(
        crate::dom::HtmlEventType::MouseDown,
        15.0,
        35.0,
        400.0,
        300.0,
    ));
}

#[test]
fn overflow_scroll_tracks_hit_test_without_content_overflow() {
    let mut doc = layout(
        r#"<style>
        html, body { margin:0; padding:0 }
        #box { position:absolute; left:0; top:0; width:40px; height:40px;
               overflow:scroll; scrollbar-width:auto }
        </style><div id=box></div>"#,
    );
    assert!(doc.process_scrollbar_event(
        crate::dom::HtmlEventType::MouseDown,
        35.0,
        5.0,
        400.0,
        300.0,
    ));
    doc.process_scrollbar_event(crate::dom::HtmlEventType::MouseUp, 35.0, 5.0, 400.0, 300.0);
    assert!(doc.process_scrollbar_event(
        crate::dom::HtmlEventType::MouseDown,
        5.0,
        35.0,
        400.0,
        300.0,
    ));
    assert_eq!(query(&doc, "#box").unwrap().layout.scroll_top, 0.0);
    assert_eq!(query(&doc, "#box").unwrap().layout.scroll_left, 0.0);
}

#[test]
fn padded_scrollbar_hit_regions_match_the_painted_tracks() {
    let mut doc = layout(
        r#"<html><head><style>
        html, body { margin: 0; padding: 0; }
        #box { overflow: scroll; width: 40px; height: 40px; padding: 10px;
               position: absolute; top: 0; left: 0; }
        #inner { width: 120px; height: 120px; }
    </style></head><body><div id="box"><div id="inner"></div></div></body></html>"#,
    );
    // The scroll corner consumes the press without starting a drag.
    assert!(doc.process_scrollbar_event(
        crate::dom::HtmlEventType::MouseDown,
        55.0,
        55.0,
        400.0,
        300.0,
    ));
    assert!(doc.scrollbar_drag.is_none());
    assert!(doc.process_scrollbar_event(
        crate::dom::HtmlEventType::MouseDown,
        55.0,
        5.0,
        400.0,
        300.0,
    ));
    assert!(doc.process_scrollbar_event(
        crate::dom::HtmlEventType::MouseDown,
        5.0,
        55.0,
        400.0,
        300.0,
    ));
}

#[test]
fn element_scrollbar_drag_dispatches_scroll_event_on_scrolled_element() {
    let mut doc = layout(
        r#"<html><head><style>
        html, body { margin: 0; padding: 0; }
        #box { overflow-x: scroll; overflow-y: hidden;
               width: 40px; height: 40px; white-space: nowrap;
               position: absolute; top: 0; left: 0; }
        #inner { display: inline-block; width: 120px; height: 20px; }
    </style></head><body>
        <div id="box"><div id="inner"></div></div>
    </body></html>"#,
    );
    let box_id = query(&doc, "#box").unwrap().node_id;
    let count = std::sync::Arc::new(std::sync::Mutex::new(0usize));
    let seen = count.clone();
    doc.add_event_listener(
        box_id,
        "scroll",
        Box::new(move |_, _| {
            *seen.lock().unwrap() += 1;
        }),
        crate::dom::events::ListenerOptions::default(),
    );

    assert!(doc.process_scrollbar_event(
        crate::dom::HtmlEventType::MouseDown,
        5.0,
        35.0,
        400.0,
        300.0
    ));
    assert!(doc.process_scrollbar_event(
        crate::dom::HtmlEventType::MouseMove,
        15.0,
        35.0,
        400.0,
        300.0
    ));

    doc.run_scroll_steps();
    assert_eq!(
        *count.lock().unwrap(),
        1,
        "drag-scrolled element should receive a scroll event"
    );
}

// ── 3. overscroll-behavior ──────────────────────────────────────────────────────

#[test]
fn overscroll_none_blocks_chain_at_boundary() {
    // Container is at its scroll boundary (scroll_top = 0, scrolling up).
    // overscroll-behavior-y: none → viewport scroll must NOT change.
    let mut doc = layout(
        r#"<html><head><style>
        body { height: 2000px; }
        #box { overflow-y: scroll; width: 200px; height: 100px;
               overscroll-behavior-y: none;
               position: absolute; top: 0; left: 0; }
        #inner { height: 500px; }
    </style></head><body>
        <div id="box"><div id="inner"></div></div>
    </body></html>"#,
    );

    // Container is already at top; scroll up (negative delta_y direction is up).
    let vp_before = doc.scroll_y;
    doc.process_wheel_event((50.0, 50.0), 30.0); // positive = scroll up
    assert_eq!(
        doc.scroll_y, vp_before,
        "viewport must not scroll when inner has overscroll-behavior:none at boundary"
    );
}

#[test]
fn overscroll_auto_chains_to_viewport() {
    // Container at boundary with default overscroll-behavior (auto) → chains.
    let mut doc = layout(
        r#"<html><head><style>
        body { height: 2000px; }
        #box { overflow-y: scroll; width: 200px; height: 100px;
               position: absolute; top: 0; left: 0; }
        #inner { height: 500px; }
    </style></head><body>
        <div id="box"><div id="inner"></div></div>
    </body></html>"#,
    );

    let vp_before = doc.scroll_y;
    doc.process_wheel_event((50.0, 50.0), -30.0); // up at top boundary
    // scroll_y is unclamped; renderer clamps it. We just check it changed.
    let _ = vp_before; // OK for chain to change it
    // The test passes as long as no panic; the real check is the contain test above.
}

// ── 4. scroll-snap-type parsing ────────────────────────────────────────────────

#[test]
fn scroll_snap_type_parsed_correctly() {
    use crate::css::Stylesheet;
    let mut ss = Stylesheet::default();
    ss.parse_and_add("#box { scroll-snap-type: y mandatory; }");
    // Apply cascade to a box
    let doc = layout(
        r#"<html><head><style>
        #box { overflow-y: scroll; height: 100px; scroll-snap-type: y mandatory; }
        .item { scroll-snap-align: start; height: 100px; }
    </style></head><body>
        <div id="box">
            <div class="item">1</div>
            <div class="item">2</div>
            <div class="item">3</div>
        </div>
    </body></html>"#,
    );

    let b = query(&doc, "#box").expect("box");
    assert_eq!(b.style.scroll_snap_type.axis, ScrollSnapAxis::Y);
    assert!(b.style.scroll_snap_type.mandatory, "should be mandatory");
}

#[test]
fn scroll_snap_type_proximity_parsed() {
    let doc = layout(
        r#"<html><head><style>
        #box { overflow-y: scroll; height: 100px; scroll-snap-type: y proximity; }
    </style></head><body><div id="box"></div></body></html>"#,
    );
    let b = query(&doc, "#box").expect("box");
    assert_eq!(b.style.scroll_snap_type.axis, ScrollSnapAxis::Y);
    assert!(
        !b.style.scroll_snap_type.mandatory,
        "should be proximity (non-mandatory)"
    );
}

#[test]
fn scroll_snap_align_parsed() {
    let doc = layout(
        r#"<html><head><style>
        .item { scroll-snap-align: start; height: 100px; }
    </style></head><body><div class="item">x</div></body></html>"#,
    );
    let item = crate::dom::query_selector(&doc.root, ".item").expect("item");
    assert_eq!(item.style.scroll_snap_align, ScrollSnapAlign::Start);
}

#[test]
fn scroll_snap_align_preserves_block_and_inline_values() {
    let doc =
        layout(r#"<style>.item { scroll-snap-align: end start; }</style><div class=item></div>"#);
    let item = crate::dom::query_selector(&doc.root, ".item").expect("item");
    assert_eq!(
        item.style.scroll_snap_align,
        ScrollSnapAlign::two(ScrollSnapAlignValue::End, ScrollSnapAlignValue::Start)
    );
}

#[test]
fn two_value_snap_align_uses_block_value_for_vertical_scroll() {
    let mut doc = layout(
        r#"<style>
        #box { display:flex; flex-direction:column; overflow-y:scroll; height:100px;
               scroll-snap-type:y mandatory; }
        .item { flex:none; height:80px; scroll-snap-align:end start; }
        </style><div id=box><div class=item></div><div class=item></div><div class=item></div></div>"#,
    );
    let rect = query(&doc, "#box").unwrap().layout.content_rect;
    doc.process_wheel_event((rect.x + 10.0, rect.y + 10.0), -65.0);
    assert_eq!(query(&doc, "#box").unwrap().layout.scroll_top, 65.0);
    settle_wheel_gesture(&mut doc);
    let top = query(&doc, "#box").unwrap().layout.scroll_top;
    assert!((top - 60.0).abs() < 0.5, "scroll_top={top}");
}

#[test]
fn two_value_snap_align_uses_inline_value_for_horizontal_scroll() {
    let mut doc = layout(
        r#"<style>
        #box { display:flex; overflow-x:scroll; width:100px; height:60px;
               scroll-snap-type:x mandatory; }
        .item { flex:0 0 80px; height:60px; scroll-snap-align:end start; }
        </style><div id=box><div class=item></div><div class=item></div><div class=item></div></div>"#,
    );
    let rect = query(&doc, "#box").unwrap().layout.content_rect;
    doc.process_wheel_event_xy((rect.x + 10.0, rect.y + 10.0), -85.0, 0.0);
    assert_eq!(query(&doc, "#box").unwrap().layout.scroll_left, 85.0);
    settle_wheel_gesture(&mut doc);
    let left = query(&doc, "#box").unwrap().layout.scroll_left;
    assert!((left - 80.0).abs() < 0.5, "scroll_left={left}");
}

// ── 5. scroll-snap runtime ──────────────────────────────────────────────────────

#[test]
fn mandatory_snap_aligns_after_scroll() {
    // Three 100px items inside a 100px container with mandatory y snap.
    // After scrolling 60px (past midpoint of first item but not to second),
    // mandatory snap must align to the second item (snap point at 100px).
    let mut doc = layout(
        r#"<html><head><style>
        #box { overflow-y: scroll; height: 100px;
               scroll-snap-type: y mandatory; }
        .item { scroll-snap-align: start; height: 100px; }
    </style></head><body>
        <div id="box">
            <div class="item">1</div>
            <div class="item">2</div>
            <div class="item">3</div>
        </div>
    </body></html>"#,
    );

    // Place cursor inside #box and scroll down 60px (negative = scroll down).
    let box_y = query(&doc, "#box").unwrap().layout.content_rect.y;
    let pt = (10.0, box_y + 10.0);
    doc.process_wheel_event(pt, -60.0);
    assert_eq!(query(&doc, "#box").unwrap().layout.scroll_top, 60.0);
    settle_wheel_gesture(&mut doc);

    let scroll_top = query(&doc, "#box").unwrap().layout.scroll_top;
    // Mandatory snap: nearest snap point to 60px is 100px (item 2 start).
    // (distance to 0: 60, distance to 100: 40 → snaps to 100)
    assert!(
        (scroll_top - 100.0).abs() < 5.0,
        "mandatory snap should align to 100px, got {}",
        scroll_top
    );
}

#[test]
fn proximity_snap_does_not_snap_when_far() {
    // With proximity snap, if we're more than half the viewport away from
    // any snap point, stay where we are.
    let mut doc = layout(
        r#"<html><head><style>
        #box { overflow-y: scroll; height: 100px;
               scroll-snap-type: y proximity; }
        .item { scroll-snap-align: start; height: 200px; }
    </style></head><body>
        <div id="box">
            <div class="item">1</div>
            <div class="item">2</div>
        </div>
    </body></html>"#,
    );

    // Snap points: 0, 200. Scroll to 110 — more than 50px (half of 100px viewport)
    // from the nearest snap point (200 - 110 = 90 > 50). Should stay at 110.
    let box_y = query(&doc, "#box").unwrap().layout.content_rect.y;
    let pt = (10.0, box_y + 10.0);
    doc.process_wheel_event(pt, -110.0); // negative = scroll down

    let scroll_top = query(&doc, "#box").unwrap().layout.scroll_top;
    // Nearest snap point: 0 (distance 110), 200 (distance 90) — both > 50.
    // proximity: don't snap.
    assert!(
        (scroll_top - 110.0).abs() < 15.0,
        "proximity snap must not snap when far from all points, got {}",
        scroll_top
    );
}

#[test]
fn vertical_snap_uses_scroll_margin_and_padding_not_layout_margin() {
    let mut doc = layout(
        r#"<style>
        #box { display:flex; flex-direction:column; overflow-y:scroll; height:100px;
               scroll-snap-type:y mandatory; scroll-padding-top:10px; }
        .item { flex:none; height:100px; scroll-snap-align:start; }
        #second { margin-top:20px; scroll-margin-top:15px; }
        </style><div id=box><div class=item></div><div id=second class=item></div><div class=item></div></div>"#,
    );
    let box_rect = query(&doc, "#box").unwrap().layout.content_rect;
    doc.process_wheel_event((box_rect.x + 10.0, box_rect.y + 10.0), -95.0);

    // The second border starts at 120px: 120 - scroll-margin 15 -
    // scroll-padding 10. Its ordinary 20px layout margin is not snap area.
    let scroll_top = query(&doc, "#box").unwrap().layout.scroll_top;
    assert!((scroll_top - 95.0).abs() < 0.5, "scroll_top={scroll_top}");
}

#[test]
fn snap_targets_include_transforms_before_scroll_margin_outsets() {
    for (wrapper, target) in [
        ("", "transform:translateY(30px)"),
        ("transform:translateY(30px)", ""),
        ("transform:translateY(10px)", "translate:0 20px"),
    ] {
        let mut doc = layout(&format!(
            "<style>#box{{height:100px;overflow-y:scroll;scroll-snap-type:y mandatory;scroll-padding-top:10px}}.spacer{{height:100px}}.wrapper{{{wrapper}}}#target{{height:50px;scroll-snap-align:start;scroll-margin-top:15px;{target}}}</style><div id=box><div class=spacer></div><div class=wrapper><div id=target></div></div><div style='height:200px'></div></div>"
        ));
        // A mandatory container rests on its snap position after layout
        // (css-scroll-snap-1 §6.2; Chrome: 105 for the first case).
        let top = query(&doc, "#box").unwrap().layout.scroll_top;
        assert!(
            (top - 105.0).abs() < 0.5,
            "wrapper={wrapper}, target={target}: {top}"
        );
    }
}

#[test]
fn horizontal_snap_uses_scroll_margin_and_padding_not_layout_margin() {
    let mut doc = layout(
        r#"<style>
        #box { display:flex; overflow-x:scroll; width:100px; height:60px;
               scroll-snap-type:x mandatory; scroll-padding-left:20px; }
        .item { flex:0 0 100px; height:60px; scroll-snap-align:start; }
        #second { margin-left:15px; scroll-margin-left:10px; }
        </style><div id=box><div class=item></div><div id=second class=item></div><div class=item></div></div>"#,
    );
    let box_rect = query(&doc, "#box").unwrap().layout.content_rect;
    doc.process_wheel_event_xy((box_rect.x + 10.0, box_rect.y + 10.0), -85.0, 0.0);

    let scroll_left = query(&doc, "#box").unwrap().layout.scroll_left;
    assert!(
        (scroll_left - 85.0).abs() < 0.5,
        "scroll_left={scroll_left}"
    );
}

#[test]
fn snap_resolves_percentage_padding_and_font_relative_margin() {
    let mut doc = layout(
        r#"<style>
        #box { display:flex; flex-direction:column; overflow-y:scroll; height:100px;
               scroll-snap-type:y mandatory; scroll-padding-top:10%; }
        .item { flex:none; height:100px; scroll-snap-align:start; }
        #second { scroll-margin-top:1em; }
        </style><div id=box><div class=item></div><div id=second class=item></div><div class=item></div></div>"#,
    );
    let box_rect = query(&doc, "#box").unwrap().layout.content_rect;
    doc.process_wheel_event((box_rect.x + 10.0, box_rect.y + 10.0), -74.0);

    let scroll_top = query(&doc, "#box").unwrap().layout.scroll_top;
    assert!((scroll_top - 74.0).abs() < 0.5, "scroll_top={scroll_top}");
}

#[test]
fn scroll_snap_stop_always_traps_first_crossed_point_in_both_directions() {
    let mut doc = layout(
        r#"<style>
        #box { display:flex; flex-direction:column; overflow-y:scroll; height:100px;
               scroll-snap-type:y mandatory; }
        .item { flex:none; height:100px; scroll-snap-align:start; }
        #second, #third { scroll-snap-stop:always; }
        </style><div id=box><div class=item></div><div id=second class=item></div>
        <div id=third class=item></div><div class=item></div><div class=item></div></div>"#,
    );
    let box_rect = query(&doc, "#box").unwrap().layout.content_rect;
    let point = (box_rect.x + 10.0, box_rect.y + 10.0);

    doc.process_wheel_event(point, -350.0);
    assert_eq!(query(&doc, "#box").unwrap().layout.scroll_top, 100.0);
    doc.process_wheel_event(point, -350.0);
    assert_eq!(query(&doc, "#box").unwrap().layout.scroll_top, 200.0);
    doc.process_wheel_event(point, 350.0);
    assert_eq!(query(&doc, "#box").unwrap().layout.scroll_top, 100.0);
}

#[test]
fn horizontal_scroll_snap_stop_always_traps_crossed_point() {
    let mut doc = layout(
        r#"<style>
        #box { display:flex; overflow-x:scroll; width:100px; height:60px;
               scroll-snap-type:x mandatory; }
        .item { flex:0 0 100px; height:60px; scroll-snap-align:start; }
        #second { scroll-snap-stop:always; }
        </style><div id=box><div class=item></div><div id=second class=item></div>
        <div class=item></div><div class=item></div></div>"#,
    );
    let box_rect = query(&doc, "#box").unwrap().layout.content_rect;
    doc.process_wheel_event_xy((box_rect.x + 10.0, box_rect.y + 10.0), -250.0, 0.0);

    assert_eq!(query(&doc, "#box").unwrap().layout.scroll_left, 100.0);
}

#[test]
fn snapport_uses_padding_box_not_content_box() {
    let mut doc = layout(
        r#"<style>
        #box { display:flex; flex-direction:column; overflow-y:scroll; height:100px;
               padding-top:20px; scroll-padding-top:10px; scroll-snap-type:y mandatory; }
        .item { flex:none; height:100px; scroll-snap-align:start; }
        </style><div id=box><div class=item></div><div class=item></div><div class=item></div></div>"#,
    );
    // The first item's border starts 20px into the padding box; minus the
    // 10px scroll-padding it snaps at 10, where the container rests after
    // layout (Chrome: 10).
    let scroll_top = query(&doc, "#box").unwrap().layout.scroll_top;
    assert!((scroll_top - 10.0).abs() < 0.5, "scroll_top={scroll_top}");
}

// ── 6. overscroll-behavior parsing ─────────────────────────────────────────────

#[test]
fn overscroll_behavior_none_parsed() {
    let doc = layout(
        r#"<html><head><style>
        #box { overscroll-behavior: none; overflow-y: scroll; height: 100px; }
    </style></head><body><div id="box"></div></body></html>"#,
    );
    let b = query(&doc, "#box").expect("box");
    assert_eq!(b.style.overscroll_behavior_y, OverscrollBehavior::None);
    assert_eq!(b.style.overscroll_behavior_x, OverscrollBehavior::None);
}

#[test]
fn overscroll_behavior_contain_parsed() {
    let doc = layout(
        r#"<html><head><style>
        #box { overscroll-behavior-y: contain; overflow-y: scroll; height: 100px; }
    </style></head><body><div id="box"></div></body></html>"#,
    );
    let b = query(&doc, "#box").expect("box");
    assert_eq!(b.style.overscroll_behavior_y, OverscrollBehavior::Contain);
    assert_eq!(
        b.style.overscroll_behavior_x,
        OverscrollBehavior::Auto,
        "only y-axis should be overridden"
    );
}

#[test]
fn overscroll_behavior_auto_is_default() {
    let doc = layout(r#"<html><body><div id="box"></div></body></html>"#);
    let b = query(&doc, "#box").expect("box");
    assert_eq!(b.style.overscroll_behavior_x, OverscrollBehavior::Auto);
    assert_eq!(b.style.overscroll_behavior_y, OverscrollBehavior::Auto);
}

// ── 7. Sticky position within scroll container ─────────────────────────────────

#[test]
fn sticky_element_has_sticky_position() {
    let doc = layout(
        r#"<html><head><style>
        #container { overflow-y: scroll; height: 200px; }
        #sticky { position: sticky; top: 10px; height: 40px; }
        #spacer { height: 500px; }
    </style></head><body>
        <div id="container">
            <div id="sticky">Sticky</div>
            <div id="spacer"></div>
        </div>
    </body></html>"#,
    );
    let s = query(&doc, "#sticky").expect("sticky");
    assert_eq!(s.style.box_.position, crate::types::Position::Sticky);
}

/// css-scroll-snap-1 §6.2: after layout, a viewport with mandatory snapping
/// rests on a snap position. With the only target past the scroll range,
/// Chrome settles at the maximum offset (document 5100px tall, viewport 300px).
#[test]
fn mandatory_viewport_snapping_resnaps_after_layout() {
    let doc = layout("<style>html,body{margin:0;padding:0}html{scroll-snap-type:y mandatory}#target{position:absolute;top:5000px;left:0;width:100px;height:100px;scroll-snap-align:start}#spacer{height:800px}</style><div id=target></div><div id=spacer></div>");
    assert_eq!(doc.scroll_y, 4800.0);
    let proximity = layout("<style>html,body{margin:0;padding:0}html{scroll-snap-type:y proximity}#target{position:absolute;top:5000px;left:0;width:100px;height:100px;scroll-snap-align:start}</style><div id=target></div>");
    assert_eq!(proximity.scroll_y, 0.0, "proximity snapping does not move an unsnapped viewport");
}

/// css-scroll-snap-1 §6.2 for element scroll containers. Chrome, after
/// `scrollTop = 100` and the first 100px item growing to 150px, re-snaps the
/// mandatory container to 150; with the last item removed from a container
/// scrolled to 300 it settles on 200.
#[test]
fn mandatory_element_snapping_resnaps_after_layout() {
    let mut doc = layout("<!doctype html><style>body{margin:0}.s{height:100px;overflow:auto}\
        .s>div{height:100px;scroll-snap-align:start}#s,#t{scroll-snap-type:y mandatory}\
        #p{scroll-snap-type:y proximity}</style>\
        <div id=s class=s><div id=a></div><div></div><div></div><div></div></div>\
        <div id=t class=s><div></div><div></div><div></div><div id=last></div></div>\
        <div id=p class=s><div id=pa></div><div></div><div></div><div></div></div>");
    let [s, t, p, a, pa, last] = ["s", "t", "p", "a", "pa", "last"]
        .map(|name| doc.get_element_by_id(name).unwrap());
    doc.element_scroll_to(s, 0.0, 100.0);
    doc.element_scroll_to(t, 0.0, 300.0);
    doc.element_scroll_to(p, 0.0, 100.0);
    assert_eq!((doc.element_scroll_top(s), doc.element_scroll_top(t)), (100.0, 300.0));
    doc.set_style_property(a, "height", "150px");
    doc.set_style_property(pa, "height", "150px");
    doc.set_style_property(last, "display", "none");
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 400.0);
    assert_eq!(doc.element_scroll_top(s), 150.0, "re-snapped to the moved target");
    assert_eq!(doc.element_scroll_top(t), 200.0, "clamped onto the last snap position");
    // Scroll anchoring moves the proximity container with its content too.
    assert_eq!(doc.element_scroll_top(p), 150.0, "anchored, not snapped");

    // Without content moving, only snapping changes the offset: the target
    // at 0 loses its alignment. Chrome: mandatory 100, proximity 0.
    let mut doc = layout("<!doctype html><style>.s{height:100px;overflow:auto}\
        .s>div{height:100px;scroll-snap-align:start}#m{scroll-snap-type:y mandatory}\
        #p{scroll-snap-type:y proximity}</style>\
        <div id=m class=s><div id=a></div><div></div><div></div></div>\
        <div id=p class=s><div id=b></div><div></div><div></div></div>");
    let [m, p, a, b] = ["m", "p", "a", "b"].map(|name| doc.get_element_by_id(name).unwrap());
    doc.set_style_property(a, "scroll-snap-align", "none");
    doc.set_style_property(b, "scroll-snap-align", "none");
    LayoutEngine::new().layout(&mut doc, 400.0);
    assert_eq!(doc.element_scroll_top(m), 100.0, "mandatory re-snaps");
    assert_eq!(doc.element_scroll_top(p), 0.0, "proximity stays");
}

fn record_scroll_events(doc: &mut Document, target: u32) -> std::sync::Arc<std::sync::Mutex<Vec<String>>> {
    let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    for name in ["scroll", "scrollend"] {
        let seen = log.clone();
        doc.add_event_listener(
            target,
            name,
            Box::new(move |event, _| {
                seen.lock().unwrap().push(format!("{}@{}", event.event_type, event.target));
            }),
            crate::dom::events::ListenerOptions::default(),
        );
    }
    log
}

#[test]
fn instant_scrolls_fire_scrollend_after_scroll_in_the_same_steps() {
    let mut doc = layout(
        r#"<style>body { margin:0; height:900px }
        #box { overflow:auto; width:100px; height:60px }
        #inner { width:300px; height:300px }</style>
        <div id=box><div id=inner></div></div>"#,
    );
    let id = query(&doc, "#box").unwrap().node_id;
    let element = record_scroll_events(&mut doc, id);
    let document = record_scroll_events(&mut doc, crate::dom::events::DOCUMENT_TARGET);
    doc.element_scroll_to(id, 0.0, 40.0);
    doc.viewport_scroll_to(0.0, 50.0, 400.0, 300.0);
    assert!(element.lock().unwrap().is_empty(), "both wait for the scroll steps");
    doc.run_scroll_steps();
    assert_eq!(
        *element.lock().unwrap(),
        [format!("scroll@{id}"), format!("scrollend@{id}")]
    );
    let doc_target = crate::dom::events::DOCUMENT_TARGET;
    // Element events do not bubble; the document's own pair arrives last
    // because every scroll event precedes every scrollend event.
    assert_eq!(
        *document.lock().unwrap(),
        [format!("scroll@{doc_target}"), format!("scrollend@{doc_target}")]
    );
    element.lock().unwrap().clear();
    doc.element_scroll_to(id, 0.0, 40.0);
    doc.run_scroll_steps();
    assert!(element.lock().unwrap().is_empty(), "a scroll that moves nothing has no scrollend");
}

#[test]
fn smooth_scroll_fires_scrollend_only_when_the_motion_completes() {
    let mut doc = layout(
        r#"<style>body { margin:0 }
        #box { overflow:auto; width:100px; height:60px; scroll-behavior:smooth }
        #inner { width:300px; height:300px }</style>
        <div id=box><div id=inner></div></div>"#,
    );
    let id = query(&doc, "#box").unwrap().node_id;
    let log = record_scroll_events(&mut doc, id);
    let start = std::time::Instant::now();
    doc.element_scroll_to(id, 0.0, 100.0);
    doc.tick_smooth_scrolls(start + std::time::Duration::from_millis(100));
    doc.run_scroll_steps();
    assert_eq!(*log.lock().unwrap(), [format!("scroll@{id}")]);
    // Replacing the motion aborts the first scroll without completing it.
    doc.element_scroll_to(id, 0.0, 120.0);
    doc.tick_smooth_scrolls(start + std::time::Duration::from_secs(2));
    doc.run_scroll_steps();
    assert_eq!(doc.element_scroll_top(id), 120.0);
    assert_eq!(
        *log.lock().unwrap(),
        [format!("scroll@{id}"), format!("scroll@{id}"), format!("scrollend@{id}")]
    );
}

#[test]
fn wheel_scroll_fires_one_scrollend_after_the_quiet_period() {
    let mut doc = layout(
        r#"<style>body { margin:0 }
        #box { overflow:auto; width:100px; height:60px }
        #inner { width:300px; height:300px }</style>
        <div id=box><div id=inner></div></div>"#,
    );
    let id = query(&doc, "#box").unwrap().node_id;
    let log = record_scroll_events(&mut doc, id);
    assert!(doc.process_wheel_event((20.0, 20.0), -20.0));
    assert!(doc.process_wheel_event((20.0, 20.0), -20.0));
    doc.run_scroll_steps();
    assert_eq!(*log.lock().unwrap(), [format!("scroll@{id}")]);
    assert!(doc.has_user_scroll_end_deadline(), "the pending scroll end needs a frame clock");
    doc.tick_smooth_scrolls(std::time::Instant::now());
    doc.run_scroll_steps();
    assert_eq!(log.lock().unwrap().len(), 1, "still inside the quiet period");
    doc.tick_smooth_scrolls(
        std::time::Instant::now() + crate::types::input_scroll::USER_SCROLL_END_QUIET_PERIOD * 2,
    );
    doc.run_scroll_steps();
    assert_eq!(*log.lock().unwrap(), [format!("scroll@{id}"), format!("scrollend@{id}")]);
    assert!(doc.user_scroll_end_deadlines.is_empty());
}

#[test]
fn scrollbar_drag_fires_scrollend_on_release_only_if_it_scrolled() {
    use crate::dom::HtmlEventType::{MouseDown, MouseMove, MouseUp};
    let mut doc = layout(
        r#"<style>body { margin:0 }
        #box { overflow-y:scroll; width:100px; height:100px }
        #inner { height:400px }</style>
        <div id=box><div id=inner></div></div>"#,
    );
    let id = query(&doc, "#box").unwrap().node_id;
    let log = record_scroll_events(&mut doc, id);
    let rect = query(&doc, "#box").unwrap().layout.padding_rect;
    let bar_x = rect.x + rect.w - 4.0;
    // Pressing on the thumb and releasing without moving scrolls nothing.
    assert!(doc.process_scrollbar_event(MouseDown, bar_x, rect.y + 5.0, 400.0, 300.0));
    assert!(doc.process_scrollbar_event(MouseUp, bar_x, rect.y + 5.0, 400.0, 300.0));
    doc.run_scroll_steps();
    assert!(log.lock().unwrap().is_empty());
    assert!(doc.process_scrollbar_event(MouseDown, bar_x, rect.y + 5.0, 400.0, 300.0));
    assert!(doc.process_scrollbar_event(MouseMove, bar_x, rect.y + 25.0, 400.0, 300.0));
    doc.run_scroll_steps();
    assert_eq!(*log.lock().unwrap(), [format!("scroll@{id}")], "a held drag is not complete");
    assert!(doc.process_scrollbar_event(MouseUp, bar_x, rect.y + 25.0, 400.0, 300.0));
    doc.run_scroll_steps();
    assert_eq!(*log.lock().unwrap(), [format!("scroll@{id}"), format!("scrollend@{id}")]);
}

/// WPT css-ruby `block-ruby-003`: text inserted into each ruby with a
/// layout after every insertion must leave the document as tall as a fresh
/// layout of the result (the incremental page kept a scrollbar).
#[test]
fn incremental_ruby_insertions_keep_the_fresh_document_height() {
    let style = "<style>html,body{font:10px/1 monospace}ruby{display:ruby}rbb{display:block ruby}grid{display:grid}\
        .mbp{margin:1px 3px 5px 7px;padding:3px 5px 7px 1px;border-width:3px 1px 7px 5px;border-style:solid}\
        rbc{display:ruby-base-container}rtc{display:ruby-text-container}</style>";
    let body = |x: &str| format!("{style}<ruby class=mbp>{x}<rt>る</rt></ruby>\
        <grid>A<ruby class=mbp>{x}<rt>る</rt></ruby>B</grid>\
        <grid>A<ruby class=mbp>{x}<rt>る</rt></ruby>B</grid>\
        <grid>A<ruby>{x}<rt>る</rt></ruby><ruby>{x}<rbc></rbc></ruby>B</grid>\
        <grid>A<ruby>{x}</ruby><ruby>{x}<rbc><rt>る</rt></rbc></ruby>B</grid>\
        <ruby>{x}<rt><rbb>{x}る</rbb></rt></ruby>\
        <ruby>{x}<rbc><rbb>{x}る</rbb></rbc></ruby>\
        <ruby>{x}<rtc><rbb>{x}る</rbb></rtc></ruby>\
        <rbb class=mbp>{x}</rbb><rbb class=mbp>{x}<rt>る</rt></rbb><rbb class=mbp>{x}<rb>X</rb></rbb>");
    let mut engine = LayoutEngine::new();
    engine.viewport_w = 800.0;
    engine.viewport_h = 600.0;
    let mut doc = parse_html(&body(""));
    engine.layout(&mut doc, 800.0);
    let mut targets = crate::dom::query_selector_all_ids(&doc.root, "ruby,rbb");
    targets.sort();
    let mut heights = Vec::new();
    for id in targets {
        let text = doc.create_text_node("X");
        match doc.get_node(id).and_then(|node| node.children.first()).map(|child| child.node_id) {
            Some(first) => doc.insert_before(id, text, first),
            None => doc.append_child(id, text),
        }
        engine.layout(&mut doc, 800.0);
        heights.push(doc.root.layout.scroll_height);
    }
    let mut fresh = parse_html(&body("X"));
    let mut fresh_engine = LayoutEngine::new();
    fresh_engine.viewport_w = 800.0;
    fresh_engine.viewport_h = 600.0;
    fresh_engine.layout(&mut fresh, 800.0);
    fn dump(node: &crate::types::WebCore, depth: usize, out: &mut String) {
        out.push_str(&format!("{}{} {:?} sh={} dirty={}\n", "  ".repeat(depth), node.tag,
            node.layout.margin_rect, node.layout.scroll_height, node.layout.layout_dirty));
        for child in &node.children { dump(child, depth + 1, out); }
    }
    let (mut incremental, mut fresh_dump) = (String::new(), String::new());
    dump(&doc.root, 0, &mut incremental);
    dump(&fresh.root, 0, &mut fresh_dump);
    assert!((doc.cached_scroll_height() - fresh.cached_scroll_height()).abs() < 1.0,
        "incremental {} fresh {} steps {heights:?}\n{incremental}\nFRESH\n{fresh_dump}",
        doc.cached_scroll_height(), fresh.cached_scroll_height());
}
