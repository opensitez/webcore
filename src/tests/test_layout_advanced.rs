// Ported from tests/test_layout_advanced.cpp

use super::harness::*;
use crate::css::apply_property;
use crate::html::parse_html;
use crate::layout::LayoutEngine;
use crate::types::*;

#[test]
fn overfull_atomic_inline_start_aligns_in_both_directions() {
    for direction in ["ltr", "rtl"] {
        for align in ["start", "end", "left", "right", "center", "justify"] {
            for kind in ["img", "span"] {
                let html = format!(
                    "<style>body{{margin:100px}}#line{{width:200px;direction:{direction};text-align:{align}}}\
                     #atomic{{display:inline-block;width:250px;height:30px}}</style>\
                     <div id=line><{kind} id=atomic></{kind}></div>"
                );
                let mut doc = parse_html(&html);
                let mut engine = LayoutEngine::new();
                for viewport in [800.0, 600.0, 800.0] {
                    engine.layout(&mut doc, viewport);
                    let line = doc.get_node(doc.get_element_by_id("line").unwrap()).unwrap().layout.content_rect;
                    let atomic = doc.get_node(doc.get_element_by_id("atomic").unwrap()).unwrap().layout.border_rect;
                    let expected = if direction == "rtl" { line.right() - atomic.w } else { line.x };
                    assert!((atomic.x - expected).abs() < 0.1,
                        "{direction} {align} {kind}: {atomic:?}, line={line:?}");
                }
            }
        }
    }
}

#[test]
fn flex_cross_alignment_uses_min_max_clamped_auto_height() {
    for (sizing, child_height, expected_y, expected_h) in [
        ("box-sizing:border-box;padding:30px 0;max-height:80px", 40.0, 20.0, 80.0),
        ("box-sizing:content-box;padding:30px 0;max-height:80px", 110.0, 15.0, 140.0),
        ("box-sizing:border-box;padding:10px 0;min-height:70px", 10.0, 30.0, 70.0),
    ] {
        let doc = parse_and_layout(&format!("<style>body{{margin:0}}#flex{{display:flex;align-items:center;width:400px;{sizing}}}#child{{width:50px;height:{child_height}px}}</style><div id=flex><div id=child></div></div>"), 800.0);
        let flex = crate::dom::query_selector(&doc.root, "#flex").unwrap().layout.border_rect;
        let child = crate::dom::query_selector(&doc.root, "#child").unwrap().layout.border_rect;
        assert!((flex.h - expected_h).abs() < 0.1, "{sizing}: {flex:?}");
        assert!((child.y - expected_y).abs() < 0.1, "{sizing}: {child:?}");
    }
}

#[test]
fn negative_horizontal_float_margins_preserve_outer_edge_placement() {
    for preceding_inline in ["", "<a>Current Status</a>"] {
        for (side, margin, expected_x) in [
            ("right", "margin-right:-500px", 780.0),
            ("left", "margin-left:-500px", -500.0),
        ] {
            let doc = parse_and_layout(&format!("<style>body{{margin:0}}#wrap{{width:400px}}#float{{float:{side};width:120px;height:24px;{margin}}}#after{{height:30px}}</style><div id=wrap>{preceding_inline}<span id=float>Powered by</span><div id=after>Next block</div></div>"), 800.0);
            let float = doc.get_node(doc.get_element_by_id("float").unwrap()).unwrap();
            assert!((float.layout.border_rect.x - expected_x).abs() < 0.1,
                "{side}, inline={preceding_inline:?}: {:?}", float.layout.border_rect);
        }
    }
}

#[test]
fn negative_vertical_float_margins_do_not_narrow_following_bfc() {
    for inline_context in [false, true] {
        let preceding_inline = if inline_context { "<span>Info</span>" } else { "" };
        let doc = parse_and_layout(&format!("<style>body{{margin:0}}#wrap{{width:400px}}#float{{float:right;width:120px;height:24px;margin-top:-44px;margin-bottom:12px}}#box{{overflow:hidden;height:80px}}</style><div id=wrap><h3 style='margin:0;height:44px'>Heading</h3>{preceding_inline}<span id=float>Uptime</span><div id=box>Rows</div></div>"), 800.0);
        let box_node = doc.get_node(doc.get_element_by_id("box").unwrap()).unwrap();
        assert!((box_node.layout.border_rect.w - 400.0).abs() < 0.1,
            "inline context={inline_context}: {:?}", box_node.layout.border_rect);
    }
}

#[test]
fn mixed_block_rows_keep_trailing_floats_on_the_preceding_inline_line() {
    let html = "<style>body{margin:0}#row{width:400px;height:24px;overflow:hidden;font:16px/24px sans-serif}#name{display:inline-block}#status{float:right;width:110px;height:24px}#row::after{content:'';display:block}#row > #status{color:green}</style><div id=row><span id=name>Operations</span><button style='display:inline-flex;width:18px;height:18px;padding:0'>?</button><span id=status>Operational</span></div>";
    let mut doc = parse_html(html);
    let mut engine = LayoutEngine::new();
    for width in [800.0, 650.0, 800.0] {
        engine.layout(&mut doc, width);
        let row = doc.get_node(doc.get_element_by_id("row").unwrap()).unwrap().layout.content_rect;
        let status = doc.get_node(doc.get_element_by_id("status").unwrap()).unwrap();
        assert!((status.layout.border_rect.y - row.y).abs() < 0.1,
            "float moved below the line: {:?}, row={row:?}", status.layout.border_rect);
        assert!((status.layout.border_rect.x + status.layout.border_rect.w - row.x - row.w).abs() < 0.1);
        assert_eq!(status.style.text.color, Color::rgb(0, 128, 0), "source DOM child selector must survive fragment grouping");
    }
}

#[test]
fn replaced_ratio_layout_preserves_fractional_css_pixels() {
    for (sizing, width, height) in [
        ("width:160px;height:auto", 160.0, 160.0 * 160.0 / 240.0),
        ("width:auto;height:101.3px", 101.3 * 240.0 / 160.0, 101.3),
        ("width:auto;height:auto;max-width:155.5px", 155.5, 155.5 * 160.0 / 240.0),
        ("width:auto;height:auto;max-height:101.3px", 101.3 * 240.0 / 160.0, 101.3),
    ] {
        let doc = parse_and_layout(&format!("<style>body{{margin:0}}img{{display:block;{sizing}}}</style><img id=image width=240 height=160>"), 800.0);
        let image = doc.get_node(doc.get_element_by_id("image").unwrap()).unwrap();
        let rect = image.layout.content_rect;
        assert!((rect.w - width).abs() < 0.002 && (rect.h - height).abs() < 0.002,
            "{sizing}: {:?}, expected {width}x{height}", rect);
        let engine = LayoutEngine::new();
        let font = ComputedStyle::INITIAL_FONT_SIZE_PX;
        assert!((engine.max_content_width(image, font, font) - width).abs() < 0.002,
            "intrinsic {sizing}");
    }
}

#[test]
fn relative_offsets_resolve_viewport_math_in_each_formatting_context() {
    for display in ["block", "flex", "grid"] {
        for width in [500.0, 1000.0] {
            let mut renderer = crate::Renderer::new();
            let doc = renderer.load_html_vp(&format!("<style>body{{margin:0}}#host{{display:{display}}}#box{{position:relative;left:calc(100vw + 10px);top:calc(10vh + 2px);width:40px;height:40px}}</style><div id=host><div id=box></div></div>"), width, 400.0);
            let node = doc.get_node(doc.get_element_by_id("box").unwrap()).unwrap();
            assert_eq!(node.layout.border_rect.x, width + 10.0, "{display}");
            assert_eq!(node.layout.border_rect.y, 42.0, "{display}");
        }
    }
    for markup in [
        "<div><span id=box style='display:inline-block'></span></div>",
        "<table><tr><td id=box></td></tr></table>",
        "<table><tr id=box><td></td></tr></table>",
    ] {
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html_vp(&format!("<style>body{{margin:0}}table{{border-spacing:0}}td{{padding:0}}#box{{position:relative;left:calc(100vw + 10px);top:calc(10vh + 2px);width:40px;height:40px}}</style>{markup}"), 500.0, 400.0);
        let node = doc.get_node(doc.get_element_by_id("box").unwrap()).unwrap();
        assert_eq!(node.layout.border_rect.x, 510.0, "{markup}");
        assert_eq!(node.layout.border_rect.y, 42.0, "{markup}");
    }
}

#[test]
fn trailing_empty_inline_wrappers_preserve_collapsed_sibling_margins() {
    for contents in ["", "<span><span> </span></span>"] {
        let doc = parse_and_layout(&format!("<style>body{{margin:0}}#host::before{{content:'';display:block;height:1px;margin-bottom:6px}}#host{{margin-bottom:16px}}#after{{height:10px}}</style><div id=host><div>{contents}</div></div><div id=after></div>"), 500.0);
        let host = doc.get_node(doc.get_element_by_id("host").unwrap()).unwrap();
        let after = doc.get_node(doc.get_element_by_id("after").unwrap()).unwrap();
        assert_eq!(host.layout.border_rect.h, 1.0, "{contents}: {:?}", host.layout.border_rect);
        assert_eq!(after.layout.border_rect.y, 17.0, "{contents}: {:?}", after.layout.border_rect);
    }
}

#[test]
fn empty_siblings_keep_margin_groups_until_a_flow_boundary() {
    for contents in ["", "<span><span> </span></span>"] {
        for (style, expected_height) in [
            ("", 1.0),
            ("display:flow-root", 7.0),
            ("padding-bottom:2px", 9.0),
            ("border-bottom:2px solid", 9.0),
        ] {
            let doc = parse_and_layout(&format!("<style>body{{margin:0}}#rule{{height:1px;margin-bottom:6px}}#empty{{{style}}}</style><div id=host><div id=rule></div><div id=empty>{contents}</div></div><div id=after style='height:10px;margin-top:8px'></div>"), 500.0);
            let host = doc.get_node(doc.get_element_by_id("host").unwrap()).unwrap();
            let after = doc.get_node(doc.get_element_by_id("after").unwrap()).unwrap();
            assert_eq!(host.layout.border_rect.h, expected_height, "{style}: {contents}");
            assert_eq!(after.layout.border_rect.y, expected_height + 8.0, "{style}: {contents}");
        }
    }
}

#[test]
fn flow_root_phantom_inlines_preserve_real_content_and_caret_lines() {
    for contents in [
        "<span>word</span>",
        "<span style='white-space:pre'> </span>",
        "<span><br></span>",
        "<span style='padding-left:5px'></span>",
        "<span style='display:inline-block;width:10px;height:0'></span>",
        "<input value=text>",
        "<textarea></textarea>",
        "<div contenteditable=true></div>",
    ] {
        for prefix in ["", "<div style='height:1px'></div>"] {
            let doc = parse_and_layout(&format!("<!doctype html><style>body{{margin:0;font:16px/20px Arial}}#host{{display:flow-root}}</style><div id=host>{prefix}{contents}</div>"), 500.0);
            let host = doc.get_node(doc.get_element_by_id("host").unwrap()).unwrap();
            assert!(host.layout.border_rect.h > if prefix.is_empty() { 0.0 } else { 1.0 }, "{prefix}{contents}");
        }
    }
}

#[test]
fn empty_inline_decoration_updates_between_phantom_and_real_lines() {
    for prefix in ["", "<div style='height:1px'></div>"] {
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html(&format!("<!doctype html><style>body{{margin:0;font:16px/20px Arial}}#host{{display:flow-root}}</style><div id=host>{prefix}<span id=empty></span></div>"), 500.0);
        let empty = doc.get_element_by_id("empty").unwrap();
        let base = if prefix.is_empty() { 0.0 } else { 1.0 };
        for (style, expected) in [("padding-left:5px", base + 20.0), ("padding-left:0", base)] {
            doc.set_attribute(empty, "style", style);
            renderer.layout_engine().layout(&mut doc, 500.0);
            let host = doc.get_node(doc.get_element_by_id("host").unwrap()).unwrap();
            assert_eq!(host.layout.border_rect.h, expected, "{prefix}, {style}");
            let span = doc.get_node(empty).unwrap();
            if expected == base {
                assert_eq!(span.layout.border_rect.w, 0.0, "stale decoration: {prefix}");
                assert!(span.layout.box_fragments.is_empty(), "stale fragments: {prefix}");
            }
        }
    }
}

#[test]
fn zero_height_atomic_inlines_do_not_invent_font_sized_boxes() {
    for display in ["inline-block", "inline-flex", "inline-grid"] {
        for font_size in [16, 48] {
            let doc = parse_and_layout(&format!("<!doctype html><style>body{{margin:0;font:16px/20px Arial}}#box{{display:{display};width:10px;height:0;font-size:{font_size}px}}</style><div id=host><span id=box></span></div>"), 500.0);
            let host = doc.get_node(doc.get_element_by_id("host").unwrap()).unwrap();
            let atomic = doc.get_node(doc.get_element_by_id("box").unwrap()).unwrap();
            assert_eq!(atomic.layout.border_rect.h, 0.0);
            assert_eq!(host.layout.border_rect.h, 20.0, "{display}, {font_size}px");
            assert!((atomic.layout.margin_rect.bottom() - host.layout.baseline).abs() < 0.01,
                "empty baseline must be the margin-box bottom: {display}, {font_size}px");
        }
    }
}

#[test]
fn atomic_inline_advances_preserve_signed_horizontal_margins() {
    for display in ["inline-block", "inline-flex", "inline-grid"] {
        for (width, left, right) in [(40, -5, -7), (40, -30, -30), (0, -10, 0), (0, 5, 7)] {
            for direction in ["ltr", "rtl"] {
                for reversed in [false, true] {
                    let contents = if reversed { "<span id=next></span><span id=first></span>" } else { "<span id=first></span><span id=next></span>" };
                    let doc = parse_and_layout(&format!("<style>body{{margin:0;font:16px/20px Arial}}#host{{width:200px;direction:{direction}}}#first{{display:{display};width:{width}px;height:10px;margin-left:{left}px;margin-right:{right}px}}#next{{display:inline-block;width:10px;height:10px}}</style><div id=host>{contents}</div>"), 500.0);
                    let first = doc.get_node(doc.get_element_by_id("first").unwrap()).unwrap();
                    let next = doc.get_node(doc.get_element_by_id("next").unwrap()).unwrap();
                    let (first_x, next_x) = if direction == "ltr" {
                        (left + if reversed { 10 } else { 0 }, if reversed { 0 } else { width + left + right })
                    } else {
                        (200 - width - right - if reversed { 10 } else { 0 }, if reversed { 190 } else { 190 - width - left - right })
                    };
                    assert_eq!(first.layout.border_rect.x, first_x as f32, "{display}, {direction}, reverse={reversed}");
                    assert_eq!(next.layout.border_rect.x, next_x as f32,
                        "{display}, {direction}, reverse={reversed}, width={width}, margins={left}/{right}");
                }
            }
        }
    }
}

#[test]
fn signed_atomic_advances_keep_neighboring_link_geometry_hittable() {
    for direction in ["ltr", "rtl"] {
        for before in [false, true] {
            let contents = if before { "<a id=link href='#target'>X</a><span id=box></span>" } else { "<span id=box></span><a id=link href='#target'>X</a>" };
            let doc = parse_and_layout(&format!("<style>body{{margin:0;font:16px/20px Arial}}#host{{width:200px;direction:{direction}}}#box{{display:inline-block;width:40px;height:10px;margin:0 -30px}}</style><div id=host>{contents}</div>"), 500.0);
            let link = doc.get_node(doc.get_element_by_id("link").unwrap()).unwrap();
            let rect = link.layout.border_rect;
            let expected_x = if direction == "ltr" {
                if before { 0.0 } else { -20.0 }
            } else if before { 200.0 - rect.w } else { 220.0 - rect.w };
            assert!((rect.x - expected_x).abs() < 0.1,
                "{direction}, before={before}: {rect:?}, expected x={expected_x}");
            // Probe only visible points; the LTR trailing link is outside the viewport.
            if rect.x >= 0.0 {
                // The later negative-margin box can cover the lower glyph
                // area; probe above its ten-pixel baseline-aligned border.
                assert_eq!(doc.element_from_point(rect.x + rect.w / 2.0, rect.y + 0.5), Some(link.node_id),
                    "{direction}, before={before}");
            }
        }
    }
}

#[test]
fn collapsed_borders_resolve_relative_units_without_mutating_computed_style() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<style>html{font-size:20px}body{margin:0}table{border-collapse:collapse;border:.5rem solid red}td{font-size:30px;border:.2em solid blue;padding:0}</style><table id=table><tr><td id=cell>Border</td></tr></table><div id=after>After</div>", 500.0);
    for _ in 0..2 {
        let table = doc.get_node(doc.get_element_by_id("table").unwrap()).unwrap();
        assert_eq!(table.style.border.border_top_style, BorderStyle::Solid);
        // css-backgrounds-3: the computed width is an absolute length,
        // snapped as a border width.
        assert_eq!(table.style.border.border_top_width, CssLength::Px(10.0));
        let segments: Vec<_> = table.layout.collapsed_border_segments.iter()
            .chain(doc.get_node(doc.get_element_by_id("cell").unwrap()).unwrap().layout.collapsed_border_segments.iter())
            .collect();
        assert_eq!(segments.len(), 4);
        assert!(segments.iter().all(|segment| segment.width == 10.0 && segment.color == Color::rgb(255,0,0)));
        doc.set_attribute(doc.get_element_by_id("after").unwrap(), "style", "color:blue");
        renderer.layout_engine().layout(&mut doc, 500.0);
    }
    doc.set_attribute(doc.get_element_by_id("cell").unwrap(), "style", "border-width:.4em");
    renderer.layout_engine().layout(&mut doc, 500.0);
    let table = doc.get_node(doc.get_element_by_id("table").unwrap()).unwrap();
    let cell = doc.get_node(doc.get_element_by_id("cell").unwrap()).unwrap();
    let segments: Vec<_> = table.layout.collapsed_border_segments.iter()
        .chain(cell.layout.collapsed_border_segments.iter()).collect();
    assert_eq!(segments.len(), 4);
    assert!(segments.iter().all(|segment| segment.width == 12.0 && segment.color == Color::rgb(0,0,255)));
}

#[test]
fn footer_inline_block_child_wrapper_does_not_drift_on_resize() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_vp("<style>body{margin:0}#above{height:1000px}footer{display:flex;flex-direction:column}.outer{display:flex;justify-content:center}.wrapper{display:flex;width:100%;box-sizing:border-box;justify-content:space-between;padding:28px 14px}.text{height:240px;flex:1}.logo{align-self:center;text-align:right}img{display:inline-block;width:216px;height:34px;margin-right:7px}@media(max-width:1023px){.wrapper{flex-direction:column}}</style><div id=above></div><footer><div class=outer><div class=wrapper><section class=text></section><section class=text></section><section class=text></section><section class=logo><a id=logo> \n <img id=image width=216 height=34> \n </a></section></div></div></footer>", 1280.0, 820.0);
    doc.set_attribute(doc.get_element_by_id("image").unwrap(), "style", "display:block;float:right");
    for width in [1280.0, 700.0, 1280.0, 700.0, 1280.0] {
        renderer.layout_engine().layout(&mut doc, width);
        let logo = doc.get_node(doc.get_element_by_id("logo").unwrap()).unwrap();
        let image = doc.get_node(doc.get_element_by_id("image").unwrap()).unwrap();
        assert_eq!(logo.layout.border_rect.w, 0.0,
            "width {width}: wrapper {:?}, image {:?}", logo.layout.border_rect, image.layout.border_rect);
        assert_eq!(logo.layout.border_rect.h, 0.0,
            "width {width}: wrapper {:?}, image {:?}", logo.layout.border_rect, image.layout.border_rect);
        let footer = doc.get_node(doc.get_elements_by_tag_name("footer")[0]).unwrap();
        assert!((doc.cached_scroll_height() - footer.layout.border_rect.bottom()).abs() < 0.1,
            "width {width}: document {}, footer {:?}", doc.cached_scroll_height(), footer.layout.border_rect);
    }
}

#[test]
fn zero_height_inline_wrappers_preserve_visible_float_scroll_extents() {
    for overflow in ["visible", "hidden", "clip"] {
        let doc = parse_and_layout(&format!("<!doctype html><style>body{{margin:0}}#host{{height:0;overflow:{overflow}}}img{{float:right;width:30px;height:150px}}footer{{height:20px}}</style><div id=host><a id=logo><img width=30 height=150></a></div><footer></footer>"), 500.0);
        let logo = doc.get_node(doc.get_element_by_id("logo").unwrap()).unwrap();
        assert_eq!(logo.layout.border_rect.h, 0.0);
        // `overflow: clip` makes no formatting context, so the float lives
        // in the root's and the root's auto height reaches its bottom
        // (CSS 2 §10.6.7; Chrome 157: html 150px under clip, 20px under hidden).
        let expected = if overflow == "hidden" { 20.0 } else { 150.0 };
        assert_eq!(doc.cached_scroll_height(), expected, "{overflow}");
    }
}

#[test]
fn adjacent_padded_inline_links_have_nonoverlapping_border_boxes() {
    let doc = parse_and_layout("<style>body{margin:0}nav{padding:20px;font:16px/24px sans-serif}a{padding:2px 12px}</style><nav><a id=first>About</a> <a id=second>Links</a></nav>", 480.0);
    let first = doc.get_node(doc.get_element_by_id("first").unwrap()).unwrap();
    let second = doc.get_node(doc.get_element_by_id("second").unwrap()).unwrap();
    assert!(first.layout.border_rect.right() <= second.layout.border_rect.x,
        "{:?} overlaps {:?}", first.layout.border_rect, second.layout.border_rect);
}

#[test]
fn percentage_table_cells_preserve_definite_minimum_widths() {
    for sizing in ["content-box", "border-box"] {
        let doc = parse_and_layout(&format!("<style>body{{margin:0}}table{{width:600px;border-spacing:0}}td{{padding:5px;box-sizing:{sizing}}}#side{{width:15%;min-width:200px}}</style><table><tr><td>Primary content</td><td id=side>Sidebar</td></tr></table>"), 800.0);
        let side = doc.get_node(doc.get_element_by_id("side").unwrap()).unwrap();
        let expected = if sizing == "border-box" { 200.0 } else { 210.0 };
        assert!((side.layout.border_rect.w - expected).abs() < 0.1,
            "{sizing}: {:?}", side.layout.border_rect);
    }
}

#[test]
fn auto_width_inline_bfc_fits_beside_a_preceding_float() {
    for side in ["left", "right"] {
        let doc = parse_and_layout(&format!("<style>body{{margin:0}}#host{{width:400px}}img{{float:{side}}}p{{overflow:hidden;margin:0;font:16px/20px sans-serif}}</style><div id=host><a><img width=120 height=90></a><p id=text>A paragraph in its own formatting context must remain next to the image rather than drop below it.</p></div>"), 600.0);
        let text = doc.get_node(doc.get_element_by_id("text").unwrap()).unwrap();
        assert!(text.layout.border_rect.y < 30.0, "{side}: {:?}", text.layout.border_rect);
        assert!((text.layout.content_rect.w - 280.0).abs() < 0.1, "{side}: {:?}", text.layout.content_rect);
        assert!((text.layout.content_rect.x - if side == "left" { 120.0 } else { 0.0 }).abs() < 0.1);
    }
}

#[test]
fn table_used_width_retains_min_max_constraints_and_intrinsic_floor() {
    for (sizing, content, expected) in [
        ("max-width:80px", "alpha beta gamma delta epsilon zeta eta theta iota kappa", 80.0),
        ("width:40px;min-width:120px", "x", 120.0),
        ("width:200px;min-width:120px;max-width:80px", "x", 120.0),
        ("width:200px;max-width:0", "", 0.0),
        ("max-width:80px", "<div style='width:140px;height:10px'></div>", 140.0),
        ("width:40px;min-width:120px;box-sizing:border-box;padding:10px;border:5px solid", "x", 120.0),
    ] {
        let doc = parse_and_layout(&format!("<!doctype html><style>body{{margin:0}}table{{border-spacing:0;font:10px monospace;{sizing}}}td{{padding:0}}</style><table id=t><tr><td>{content}</td></tr></table>"), 800.0);
        let rect = find_by_id(&doc.root, "t").unwrap().layout.border_rect;
        assert!((rect.w - expected).abs() < 0.1, "{sizing}: {rect:?}");
    }
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}table{max-width:80px;border-spacing:0}caption{min-width:120px}td{padding:0}</style><table id=t><caption>caption</caption><tr><td>x</td></tr></table>", 800.0);
    assert_eq!(find_by_id(&doc.root, "t").unwrap().layout.border_rect.w, 120.0);
}

#[test]
fn table_wrapper_margins_are_visible_to_parent_flow_and_geometry_cache() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<style>body{margin:0}#before{height:20px}table{width:300px;margin:30px 0 15px;border-spacing:0}td{height:40px;padding:0}#after{height:10px}</style><div id=before></div><table id=table><tr><td>Row</td></tr></table><div id=after></div>", 500.0);
    for _ in 0..2 {
        let table = doc.get_node(doc.get_element_by_id("table").unwrap()).unwrap();
        assert_eq!(table.layout.resolved_margin_top, 30.0);
        assert!((table.layout.border_rect.y - 50.0).abs() < 0.1, "{:?}", table.layout.border_rect);
        let after = doc.get_node(doc.get_element_by_id("after").unwrap()).unwrap();
        assert!((after.layout.border_rect.y - table.layout.border_rect.bottom() - 15.0).abs() < 0.1);
        doc.set_attribute(doc.get_element_by_id("before").unwrap(), "style", "color:blue");
        renderer.layout_engine().layout(&mut doc, 500.0);
    }
}

#[test]
fn inline_shrink_to_fit_keeps_percentage_limits_on_the_containing_block() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(r#"<style>body{margin:0}#host{width:400px;font:16px/24px monospace}
        a{display:inline-block;max-width:70%;white-space:nowrap;overflow:hidden}
        </style><div id=host><a id=title>Release 1.2.3</a><span><a id=icon><img width=20 height=20></a></span></div>"#, 600.0);
    for _ in 0..2 {
        let title = doc.get_node(doc.get_element_by_id("title").unwrap()).unwrap();
        let intrinsic = renderer.layout_engine().max_content_width(title, 16.0, 16.0);
        assert!((title.layout.content_rect.w - intrinsic).abs() < 1.0, "{:?}, {intrinsic}", title.layout.content_rect);
        let icon = doc.get_node(doc.get_element_by_id("icon").unwrap()).unwrap();
        assert!((icon.layout.content_rect.w - 20.0).abs() < 0.1, "{:?}", icon.layout.content_rect);
        doc.set_attribute(doc.get_element_by_id("host").unwrap(), "style", "color:blue");
        renderer.layout_engine().layout(&mut doc, 600.0);
    }
}

#[test]
fn legacy_image_alignment_is_a_float_hint_below_author_css() {
    let doc = parse_and_layout(r#"<style>body{margin:0}#host{width:400px}#override{float:none}</style>
        <div id=host><a><img id=photo align=RIGHT width=120 height=90></a>
        <p>Text next to a right-aligned preview.</p></div><img id=override align=right width=20 height=20>"#, 600.0);
    let image = doc.get_node(doc.get_element_by_id("photo").unwrap()).unwrap();
    let host = doc.get_node(doc.get_element_by_id("host").unwrap()).unwrap();
    assert_eq!(image.style.box_.float, Float::Right);
    assert!((image.layout.border_rect.right() - host.layout.content_rect.right()).abs() < 0.1);
    assert_eq!(doc.get_node(doc.get_element_by_id("override").unwrap()).unwrap().style.box_.float, Float::None);
}

#[test]
fn nested_inline_wrappers_reserve_their_block_content_height() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<style>body{margin:0;font:14px/20px sans-serif}ul{margin:0;padding:0;width:320px;list-style:none}.row{display:flex;height:64px;box-sizing:border-box;padding:14px 16px}.title{display:block}</style><ul><li id=first><call-item><thread-item><div id=content class=row><div><span class=title>First caller</span><span>September 30</span></div></div></thread-item></call-item></li><li id=second><call-item><thread-item><div class=row>Second caller</div></thread-item></call-item></li></ul>", 800.0);
    for _ in 0..2 {
        let first = doc.get_node(doc.get_element_by_id("first").unwrap()).unwrap();
        let second = doc.get_node(doc.get_element_by_id("second").unwrap()).unwrap();
        let content = doc.get_node(doc.get_element_by_id("content").unwrap()).unwrap();
        assert!((first.layout.border_rect.h - content.layout.border_rect.h).abs() < 0.1,
            "row {:?}, content {:?}", first.layout.border_rect, content.layout.border_rect);
        assert!(second.layout.border_rect.y >= content.layout.border_rect.y + content.layout.border_rect.h);
        doc.set_attribute(doc.get_element_by_id("first").unwrap(), "style", "color:blue");
        renderer.layout_engine().layout(&mut doc, 800.0);
    }
}

#[test]
fn anonymous_table_cells_reserve_their_combined_flex_width() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<style>body{margin:0}header{display:flex;width:600px}.search{flex:1}.controls{flex:none}.cell{display:table-cell;overflow:hidden}.icons{display:flex}.icon{width:48px;height:48px;flex:none}.account{width:80px;flex:none}</style><header><div id=search class=search></div><div id=controls class=controls><div class=cell><div style='width:200px;height:48px'></div></div><div class=cell><div class=icons><div class=icon></div><div class=icon></div><div class=icon></div></div></div></div><div id=account class=account></div></header>", 800.0);
    for _ in 0..2 {
        let controls = doc.get_node(doc.get_element_by_id("controls").unwrap()).unwrap();
        let account = doc.get_node(doc.get_element_by_id("account").unwrap()).unwrap();
        assert!((renderer.layout_engine().max_content_width(controls, 16.0, 16.0) - 344.0).abs() < 0.1,
            "intrinsics {:?}, children {:?}", renderer.layout_engine().intrinsic_sizes(controls, 16.0, 16.0),
            controls.children.iter().map(|child| (&child.tag, child.style.box_.display)).collect::<Vec<_>>());
        assert!((controls.layout.border_rect.w - 344.0).abs() < 0.1, "{:?}", controls.layout.border_rect);
        assert!(controls.layout.border_rect.x + controls.layout.border_rect.w <= account.layout.border_rect.x + 0.1);
        doc.set_attribute(doc.get_element_by_id("search").unwrap(), "style", "color:red");
        renderer.layout_engine().layout(&mut doc, 800.0);
    }
}

#[test]
fn inline_block_child_wrapper_uses_exported_text_baseline() {
    let doc = parse_and_layout(
        "<style>body{margin:0;font:14px/20px sans-serif}.row{width:200px}.box{display:flex;flex-direction:column;box-sizing:border-box;height:36px;padding-top:8px}.wrapper{color:inherit;text-decoration:none}#reference{display:inline-block}</style><div id=actual-row class=row><a id=actual class=wrapper><div class=box><span id=actual-text>Label</span></div></a></div><div id=reference-row class=row><span id=reference class=wrapper><div class=box><span id=reference-text>Label</span></div></span></div>",
        800.0,
    );
    let rect = |id| crate::dom::query_selector(&doc.root, id).unwrap().layout.border_rect;
    let actual = rect("#actual-row");
    let reference = rect("#reference-row");
    assert!((actual.h - reference.h).abs() < 0.1,
        "inline wrapper {actual:?}, inline-block reference {reference:?}");
    assert!((rect("#actual-text").y - actual.y - rect("#reference-text").y + reference.y).abs() < 0.1);
    assert!((actual.h - 36.0).abs() < 0.1, "extra bottom-edge strut descent: {actual:?}");
}

#[test]
fn inline_flex_exports_centered_replaced_item_baseline() {
    let doc = parse_and_layout(
        "<style>body{margin:0;font:16px/24px sans-serif}button{display:block;padding:0;border:0}.inner{display:inline-flex;align-items:center;justify-content:center;box-sizing:border-box;height:40px;width:40px;font:12px/15px sans-serif}.icon{width:24px;height:24px}</style><button id=button><span class=inner><svg id=icon class=icon viewBox='0 0 24 24'><path d='M4 4L20 12L4 20Z'/></svg></span></button>",
        800.0,
    );
    let button = crate::dom::query_selector(&doc.root, "#button").unwrap();
    let icon = crate::dom::query_selector(&doc.root, "#icon").unwrap();
    assert!((button.layout.border_rect.h - 40.0).abs() < 0.1, "{:?}", button.layout.border_rect);
    assert!((icon.layout.border_rect.y - button.layout.border_rect.y - 8.0).abs() < 0.1);
}

#[test]
fn inline_block_child_wrapper_preserves_bottom_edge_baseline_guards() {
    for (guard, text) in [("overflow:hidden", "Label"), ("contain:layout", "Label"), ("", "")] {
        let doc = parse_and_layout(&format!(
            "<!doctype html><style>body{{margin:0;font:14px/20px sans-serif}}.row{{width:200px}}.box{{display:flex;height:36px}}.wrapper{{{guard}}}#reference{{display:inline-block}}</style><div id=actual-row class=row><a class=wrapper><div class=box>{text}</div></a></div><div id=reference-row class=row><span id=reference class=wrapper><div class=box>{text}</div></span></div>"
        ), 800.0);
        let row = crate::dom::query_selector(&doc.root, "#actual-row").unwrap();
        let reference_row = crate::dom::query_selector(&doc.root, "#reference-row").unwrap();
        let actual = row.layout.border_rect;
        let reference = reference_row.layout.border_rect;
        // css-contain-2 §3.3: layout containment does not apply to a non-atomic
        // inline, so the `contain: layout` wrapper is pure block flow like the
        // unguarded one (WPT css-contain
        // `contain-layout-independent-formatting-context-003`).
        if guard != "overflow:hidden" {
            // CSS 2 section 9.2.1.1 (Overview.bs:6186): block-in-inline splitting
            // leaves empty inline edges with zero line height, not a strut.
            let wrapper = crate::dom::query_selector(row, ".wrapper").unwrap();
            assert_eq!(wrapper.used_display(), Display::Inline);
            assert!(row.layout.line_cache.is_empty() && wrapper.layout.line_cache.is_empty());
            assert!(row.effective_children().iter().all(|child| child.tag != "anonymous-block"));
            let block = wrapper.effective_children().iter()
                .find(|child| child.used_display() == Display::Flex).unwrap();
            assert!((actual.y - block.layout.border_rect.y).abs() < 0.1);
            assert!((actual.bottom() - block.layout.border_rect.bottom()).abs() < 0.1);
            assert!((actual.h - 36.0).abs() < 0.1, "pure block flow: {actual:?}");
            assert!(!reference_row.layout.line_cache.is_empty());
            assert!((reference.h - 42.0).abs() < 0.1, "inline-block line: {reference:?}");
            continue;
        }
        assert!((actual.h - reference.h).abs() < 0.1,
            "{guard}/{text}: wrapper {actual:?}, reference {reference:?}");
        assert!((actual.h - 42.0).abs() < 0.1, "bottom-edge baseline must retain strut descent: {actual:?}");
    }
}

#[test]
fn tight_line_height_cannot_shrink_an_atomic_margin_box() {
    let mut renderer = crate::Renderer::new();
    for line_height in [0, 6, 24, 40] {
        let mut doc = renderer.load_html(&format!(
            "<style>body{{margin:0;font:16px/{line_height}px serif}}\
            img,.box{{width:250px;height:147px;margin:3px;border:1px solid}}\
            .box{{display:inline-block}}</style>\
            <div id=image><img width=250 height=147></div><div id=block><span class=box></span></div>"), 752.0);
        for pass in 0..2 {
            if pass != 0 {
                doc.root.layout.layout_dirty = true;
                renderer.layout_engine().layout(&mut doc, 752.0);
            }
            for (parent, child) in [("#image", "img"), ("#block", ".box")] {
                let parent = crate::dom::query_selector(&doc.root, parent).unwrap();
                let child = crate::dom::query_selector(&doc.root, child).unwrap();
                assert!(parent.layout.content_rect.h >= child.layout.margin_rect.h,
                    "line-height:{line_height} pass:{pass}: line {:?}, atomic {:?}",
                    parent.layout.content_rect, child.layout.margin_rect);
                if line_height == 0 {
                    assert_eq!(parent.layout.content_rect.h, 155.0);
                }
            }
        }
    }
}

#[test]
fn fractional_line_height_keeps_successive_baselines_exactly_apart() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(
        "<style>body{margin:0}#text{font:14px/1.4 serif}</style><div id=text>A<br>B<br>C<br>D</div>", 400.0);
    for pass in 0..2 {
        if pass != 0 {
            doc.root.layout.layout_dirty = true;
            renderer.layout_engine().layout(&mut doc, 400.0);
        }
        let text = crate::dom::query_selector(&doc.root, "#text").unwrap();
        assert_eq!(text.layout.line_cache.len(), 4);
        assert!((text.layout.content_rect.h - 78.4).abs() < 0.001);
        for pair in text.layout.line_cache.windows(2) {
            assert!((pair[1].y - pair[0].y - 19.6).abs() < 0.001);
        }
    }
}

#[test]
fn empty_float_ratio_spacer_does_not_displace_its_image() {
    fn spacer(node: &WebCore) -> Option<&WebCore> {
        if node.tag == "::before" {
            Some(node)
        } else {
            node.children.iter().find_map(spacer)
        }
    }
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(
        "<style>body{margin:0}#host{display:flow-root;width:468px;position:relative}\
         #host:before{content:'';float:left;padding-bottom:75%}\
         img{width:100%;height:auto}</style><div id=host><img width=536 height=402></div>",
        1000.0,
    );
    for _ in 0..2 {
        let host = crate::dom::query_selector(&doc.root, "#host").unwrap();
        let spacer = spacer(host).unwrap();
        let image = crate::dom::query_selector(host, "img").unwrap();
        assert_eq!(spacer.layout.border_rect.w, 0.0);
        assert!((spacer.layout.border_rect.h - 351.0).abs() < 0.01);
        assert!((image.layout.border_rect.y - host.layout.content_rect.y).abs() < 0.01);
        assert!(host.layout.content_rect.h < 360.0);
        doc.root.layout.layout_dirty = true;
        renderer.layout_engine().layout(&mut doc, 1000.0);
    }
}

#[test]
fn restyled_inline_text_releases_its_standalone_paragraph_cache() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(
        "<style>body{margin:0}#label{display:block}</style><nav id=nav><span id=label>Discover</span></nav>",
        400.0,
    );
    let label = doc.get_element_by_id("label").unwrap();
    assert!(!doc.get_node(label).unwrap().layout.line_cache.is_empty());
    doc.set_attribute(label, "style", "display:inline");
    renderer.layout_engine().layout(&mut doc, 400.0);
    let label = doc.get_node(label).unwrap();
    assert!(!label.layout.box_fragments.is_empty());
    assert!(label.layout.line_cache.is_empty(), "ancestor owns the inline paragraph");
    assert!(label.layout.inline_runs.is_empty());
    let nav = doc.get_node(doc.get_element_by_id("nav").unwrap()).unwrap();
    assert!(!nav.layout.line_cache.is_empty());
}

#[test]
fn empty_inline_owners_contribute_leading_without_creating_phantom_lines() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(
        "<!doctype html><style>body{margin:0;font:16px/20px serif}div{width:240px}\
        .large{font:32px/48px serif}.small{font:16px/20px serif}\
        .padded{padding:4px 10px;border:1px solid}#wrapped{width:80px}</style>\
        <div id=empty>A<span class=large></span>B</div>\
        <div id=padded>A<span class='large padded'></span>B</div>\
        <div id=nested>A<span class=large><span class=small>B</span></span>C</div>\
        <div id=wrapped><span class=large><span class=small>AA BB CC DD EE FF</span></span></div>\
        <div id=alone><span class=large></span></div>\
        <div id=alone-padded><span class='large padded'></span></div>\
        <div id=contents>A<span class=large style='display:contents'><span class=small>B</span></span>C</div>\
        <div id=hidden>A<span class=large style='display:none'></span>B</div>", 400.0);
    for pass in 0..2 {
        if pass != 0 {
            doc.root.layout.layout_dirty = true;
            renderer.layout_engine().layout(&mut doc, 400.0);
        }
        for id in ["empty", "padded", "nested", "alone-padded"] {
            let node = crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap();
            assert!((node.layout.content_rect.h - 48.0).abs() < 0.01,
                "{id}, pass {pass}: {:?}", node.layout.content_rect);
        }
        for id in ["contents", "hidden"] {
            let node = crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap();
            assert!((node.layout.content_rect.h - 20.0).abs() < 0.01);
        }
        let alone = crate::dom::query_selector(&doc.root, "#alone").unwrap();
        assert_eq!(alone.layout.content_rect.h, 0.0);
        let padded = crate::dom::query_selector(&doc.root, "#padded span").unwrap();
        assert!((padded.layout.border_rect.w - 22.0).abs() < 0.01);
        assert!(padded.layout.border_rect.h > 32.0);
        let wrapped = crate::dom::query_selector(&doc.root, "#wrapped").unwrap();
        assert!(wrapped.layout.line_cache.len() > 1);
        for line in &wrapped.layout.line_cache {
            assert!((line.height - 48.0).abs() < 0.01, "{line:?}");
        }
    }
}

#[test]
fn out_of_flow_marker_does_not_expand_a_zero_height_text_line() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(
        "<!doctype html><style>body{margin:0;font:16px/0 serif}.absolute{position:absolute;width:10px;height:10px}</style>\
        <div id=plain>A</div><div id=positioned>A<span class=absolute></span></div>", 400.0);
    let plain = crate::dom::query_selector(&doc.root, "#plain").unwrap();
    let positioned = crate::dom::query_selector(&doc.root, "#positioned").unwrap();
    assert!(plain.layout.content_rect.h.abs() < 0.001);
    assert!((positioned.layout.content_rect.h - plain.layout.content_rect.h).abs() < 0.001);
}

#[test]
fn anonymous_inline_flow_preserves_percentage_height_containing_block() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(
        "<style>body{margin:0}#host{position:relative;width:320px;height:320px}\
        #ratio{position:absolute;top:0;left:0;width:100%;aspect-ratio:1}\
        #wrapper,#grid,#overlay,picture,img{height:100%;width:100%}\
        #wrapper{position:relative}#grid{display:grid;position:relative;overflow:hidden}\
        #overlay{position:absolute;top:0;left:0}picture{display:block}</style>\
        <div id=host><div id=ratio><a href='#'><div id=wrapper><div id=grid>\
        <div id=overlay><picture><img width=640 height=480></picture></div>\
        </div></div></a></div></div>", 800.0);
    for pass in 0..2 {
        if pass != 0 {
            doc.root.layout.layout_dirty = true;
            renderer.layout_engine().layout(&mut doc, 800.0);
        }
        for selector in ["#ratio", "#wrapper", "#grid", "#overlay", "picture", "img"] {
            let node = crate::dom::query_selector(&doc.root, selector).unwrap();
            assert!((node.layout.content_rect.h - 320.0).abs() < 0.01,
                "{selector}, pass {pass}: {:?}", node.layout.content_rect);
        }
    }
}

#[test]
fn cyclic_percentage_text_controls_do_not_force_intrinsic_width() {
    let engine = LayoutEngine::new();
    for markup in ["<input type=search>", "<textarea></textarea>",
        "<select><option>Long selected label</option></select>"] {
        for sizing in ["width:100%", "max-width:100%", "width:calc(100% + 12px)"] {
            let doc = parse_html(&format!(
                "<style>input,textarea,select{{{sizing};padding:0;border:0}}</style><div id=host>{markup}</div>"));
            let host = crate::dom::query_selector(&doc.root, "#host").unwrap();
            let width = engine.min_content_width_of_content(host, 16.0, 16.0);
            let expected = if sizing.contains("12px") { 12.0 } else { 0.0 };
            assert!((width - expected).abs() < 0.01, "{markup}, {sizing}: {width}");
        }
    }
    let button = parse_html("<input type=submit value='Button label' style='width:100%;padding:0;border:0'>");
    let node = crate::dom::query_selector(&button.root, "input").unwrap();
    assert!(engine.min_content_width_of_content(node, 16.0, 16.0) > 0.0);
}

#[test]
fn table_percentage_columns_interpolate_without_background_overflow() {
    for direction in ["ltr", "rtl"] {
        for extra in ["", "<td>Automatic column</td>"] {
            let span = if extra.is_empty() { 2 } else { 3 };
            let doc = parse_and_layout(&format!(
                "<style>body{{margin:0}}#host{{width:500px}}table{{width:100%;border-spacing:0;direction:{direction}}}th,td{{padding:4px}}th{{white-space:nowrap;background:#ddf}}td{{background:#eef}}</style><div id=host><table id=table><tr><th colspan={span}>Authority control databases</th></tr><tr><th id=group style='width:1%'>International</th><td id=values style='width:100%'>ISNI VIAF GND FAST WorldCat</td>{extra}</tr></table></div>"
            ), 800.0);
            let table = crate::dom::query_selector(&doc.root, "#table").unwrap();
            assert!((table.layout.border_rect.w - 500.0).abs() < 0.1, "{direction}: {:?}", table.layout.border_rect);
            for id in ["group", "values"] {
                let cell = crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap();
                let rect = cell.layout.border_rect;
                assert!(rect.x >= table.layout.border_rect.x - 0.1);
                assert!(rect.x + rect.w <= table.layout.border_rect.x + table.layout.border_rect.w + 0.1);
            }
        }
    }
}

#[test]
fn block_ratio_height_is_available_to_percentage_children() {
    for (sizing, expected_outer, expected_child) in [
        ("border-box", 600.0, 520.0),
        ("content-box", 680.0, 600.0),
    ] {
        let doc = parse_and_layout(
            &format!("<style>body{{margin:0}}#parent{{width:900px;aspect-ratio:1.5;padding:40px;box-sizing:{sizing}}}#child{{display:flex;flex-direction:column;height:100%;background:black}}#bar{{height:25px;flex-shrink:0}}#rest{{flex:1}}</style><div id=parent><div id=child><div id=bar></div><div id=rest></div></div></div>"),
            1280.0,
        );
        let parent = crate::dom::query_selector(&doc.root, "#parent").unwrap();
        let child = crate::dom::query_selector(&doc.root, "#child").unwrap();
        let rest = crate::dom::query_selector(&doc.root, "#rest").unwrap();
        assert_eq!(parent.layout.border_rect.h, expected_outer, "{sizing}");
        assert_eq!(child.layout.border_rect.h, expected_child, "{sizing}");
        assert_eq!(rest.layout.border_rect.h, expected_child - 25.0, "{sizing}");
    }
}

#[test]
fn edge_aligned_atomic_boxes_do_not_reserve_baseline_descent() {
    for display in ["inline-block", "inline-flex", "inline-grid"] {
        for align in ["top", "bottom"] {
            for nested in [false, true] {
                for text in ["", "text "] {
                    let child = "<span id=atomic class=atomic></span>";
                    let inner = if nested {
                        format!("<span>{child}</span>")
                    } else {
                        child.to_owned()
                    };
                    let doc = parse_and_layout(
                        &format!(
                            "<style>body{{margin:0;font:16px Arial;line-height:20px}}.atomic{{display:{display};vertical-align:{align};width:50px;height:80px;padding:10px;border:3px solid;margin:12px}}#following{{height:10px}}</style><div id=line>{text}{inner}</div><div id=following></div>"
                        ),
                        800.0,
                    );
                    let line = crate::dom::query_selector(&doc.root, "#line").unwrap();
                    let atomic = crate::dom::query_selector(&doc.root, "#atomic").unwrap();
                    let following = crate::dom::query_selector(&doc.root, "#following").unwrap();
                    assert_eq!(
                        line.layout.content_rect.h, atomic.layout.margin_rect.h,
                        "{display}/{align}/{nested}/{text}"
                    );
                    assert_eq!(
                        following.layout.border_rect.y,
                        line.layout.content_rect.bottom(),
                        "{display}/{align}/{nested}/{text}"
                    );
                }
            }
        }
    }
}

#[test]
fn top_and_bottom_atomic_alignment_use_the_same_minimum_line_box() {
    let doc = parse_and_layout(
        "<!doctype html><style>body{margin:0;font:16px Arial;line-height:20px}span{display:inline-block;width:40px}#top{vertical-align:top;height:60px;margin:10px}#bottom{vertical-align:bottom;height:20px;margin:5px}#short{vertical-align:bottom;height:4px}</style><div id=line><span id=top></span><span id=bottom></span></div><div id=short-line><span id=short></span></div>",
        800.0,
    );
    let node = |selector| crate::dom::query_selector(&doc.root, selector).unwrap();
    let line = node("#line").layout.content_rect;
    assert_eq!(line.h, 80.0);
    assert_eq!(node("#top").layout.border_rect.y, line.y + 10.0);
    assert_eq!(
        node("#bottom").layout.border_rect.bottom(),
        line.bottom() - 5.0
    );
    let short_line = node("#short-line").layout.content_rect;
    assert_eq!(short_line.h, 20.0);
    assert_eq!(
        node("#short").layout.border_rect.bottom(),
        short_line.bottom()
    );
}

#[test]
fn vertical_block_inline_start_uses_direction_and_used_height() {
    for mode in ["vertical-rl", "vertical-lr", "sideways-rl", "sideways-lr"] {
        for direction in ["ltr", "rtl"] {
            let doc = parse_and_layout(
                &format!(
                    r#"<style>
                body{{margin:0}}#parent{{writing-mode:{mode};direction:{direction};
                    width:120px;height:180px;min-height:200px;padding:10px;border:3px solid}}
                .child{{width:30px;height:60px;margin:0}}
                #relative{{position:relative;left:3px;top:7px}}
                #absolute{{position:absolute;top:0;left:0;width:5px;height:5px}}
                </style><div id=parent><div class=child id=plain></div>
                <div class=child id=relative></div><div id=absolute></div></div>"#
                ),
                800.0,
            );
            let node = |id| crate::dom::query_selector(&doc.root, id).unwrap();
            let parent = node("#parent").layout.content_rect;
            assert_eq!(parent.h, 200.0);
            let starts_at_bottom = (direction == "rtl") != (mode == "sideways-lr");
            let target_y = if starts_at_bottom {
                parent.bottom() - 60.0
            } else {
                parent.y
            };
            assert_eq!(
                node("#plain").layout.border_rect.y,
                target_y,
                "{mode} {direction}"
            );
            assert_eq!(
                node("#relative").layout.border_rect.y,
                target_y + 7.0,
                "{mode} {direction}"
            );
            let target_x = if matches!(mode, "vertical-rl" | "sideways-rl") {
                parent.right() - 60.0
            } else {
                parent.x + 30.0
            };
            assert_eq!(
                node("#relative").layout.border_rect.x,
                target_x + 3.0,
                "{mode} {direction}"
            );
            assert_eq!(node("#absolute").layout.border_rect.y, 0.0);
        }
    }
}

#[test]
fn browsing_surface_iframe_defaults_attributes_and_css_box_model() {
    let doc = parse_and_layout(
        r#"<style>iframe{vertical-align:top}</style>
        <iframe id=default></iframe>
        <iframe id=width width=80></iframe><iframe id=height height=70></iframe>
        <iframe id=zero width=0 height=0></iframe>
        <iframe id=css width=500 height=400 style="width:120px;height:90px;padding:5px;border:3px solid;box-sizing:border-box"></iframe>
        <iframe id=content style="width:120px;height:90px;padding:5px;border:3px solid;margin:7px"></iframe>
        <iframe id=limits style="max-width:100px;max-height:50px"></iframe>"#,
        800.0,
    );
    for (id, w, h) in [
        ("default", 300.0, 150.0),
        ("width", 80.0, 150.0),
        ("height", 300.0, 70.0),
        ("zero", 0.0, 0.0),
        ("css", 104.0, 74.0),
        ("content", 120.0, 90.0),
        ("limits", 100.0, 50.0),
    ] {
        let node = find_by_id(&doc.root, id).unwrap();
        assert!(
            (node.layout.content_rect.w - w).abs() < 0.01,
            "{id}: {:?}",
            node.layout.content_rect
        );
        assert!(
            (node.layout.content_rect.h - h).abs() < 0.01,
            "{id}: {:?}",
            node.layout.content_rect
        );
    }
    assert_eq!(
        find_by_id(&doc.root, "default")
            .unwrap()
            .layout
            .border_rect
            .w,
        304.0
    );
    assert_eq!(
        find_by_id(&doc.root, "css").unwrap().layout.border_rect.w,
        120.0
    );
    assert_eq!(
        find_by_id(&doc.root, "content")
            .unwrap()
            .layout
            .margin_rect
            .w,
        150.0
    );
}

#[test]
fn browsing_surface_iframe_hidden_and_flex_intrinsics() {
    let doc = parse_and_layout(
        r#"<iframe id=hidden hidden></iframe>
        <iframe id=none style="display:none;width:500px"></iframe>
        <div style="display:flex"><iframe id=flex style="height:40px"></iframe></div>"#,
        800.0,
    );
    for id in ["hidden", "none"] {
        assert_eq!(
            find_by_id(&doc.root, id).unwrap().layout.border_rect,
            Rect::default()
        );
    }
    let node = find_by_id(&doc.root, "flex").unwrap();
    assert_eq!(node.layout.content_rect.w, 300.0);
    assert_eq!(node.layout.content_rect.h, 40.0);
    assert_eq!(
        LayoutEngine::new().max_content_width(node, 16.0, 16.0),
        300.0
    );
}

#[test]
fn browsing_surface_frameset_nested_row_major_geometry() {
    let mut doc = parse_html(
        r#"<!doctype html><html><head></head>
        <frameset id=root rows="100,*" cols="25%,*">
          <frame id=a><frameset id=nested cols="*,2*"><frame id=b><frame id=c></frameset>
          <frame id=d><frame id=e><frame id=extra><noframes>fallback</noframes>
        </frameset></html>"#,
    );
    let mut engine = LayoutEngine::new();
    engine.viewport_h = 400.0;
    engine.layout(&mut doc, 600.0);
    for (id, rect) in [
        ("root", Rect::new(0.0, 0.0, 600.0, 400.0)),
        ("a", Rect::new(0.0, 0.0, 150.0, 100.0)),
        ("nested", Rect::new(150.0, 0.0, 450.0, 100.0)),
        ("b", Rect::new(150.0, 0.0, 150.0, 100.0)),
        ("c", Rect::new(300.0, 0.0, 300.0, 100.0)),
        ("d", Rect::new(0.0, 100.0, 150.0, 300.0)),
        ("e", Rect::new(150.0, 100.0, 450.0, 300.0)),
        ("extra", Rect::default()),
    ] {
        assert_eq!(
            find_by_id(&doc.root, id).unwrap().layout.content_rect,
            rect,
            "{id}"
        );
    }
    engine.viewport_h = 500.0;
    engine.layout(&mut doc, 800.0);
    assert_eq!(
        find_by_id(&doc.root, "e").unwrap().layout.content_rect,
        Rect::new(200.0, 100.0, 600.0, 400.0)
    );
}

#[test]
fn browsing_surface_frameset_partition_priority_and_empty_defaults() {
    for (cols, expected) in [
        ("100,25%,*,2*", vec![100.0, 150.0, 350.0 / 3.0, 700.0 / 3.0]),
        ("400,400,*", vec![300.0, 300.0, 0.0]),
        ("100,80%,80%,*", vec![100.0, 250.0, 250.0, 0.0]),
        ("0*,*,", vec![300.0, 300.0]),
        ("", vec![600.0]),
        ("100,100", vec![100.0, 100.0]),
        ("12.5%,*", vec![75.0, 525.0]),
        ("-10,junk,*,*", vec![0.0, 0.0, 300.0, 300.0]),
    ] {
        let mut doc = parse_html(&format!(
            "<frameset cols='{cols}'><frame id=a><frame id=b><frame id=c><frame id=d></frameset>"
        ));
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 200.0;
        engine.layout(&mut doc, 600.0);
        let mut x = 0.0;
        for (i, w) in expected.into_iter().enumerate() {
            let node = find_by_id(&doc.root, ["a", "b", "c", "d"][i]).unwrap();
            assert!(
                (node.layout.content_rect.w - w).abs() < 0.01,
                "{cols}: {:?}",
                node.layout.content_rect
            );
            assert!((node.layout.content_rect.x - x).abs() < 0.01);
            assert_eq!(node.layout.content_rect.h, 200.0);
            x += w;
        }
    }
}

#[test]
fn browsing_surface_frameset_hidden_children_keep_slots() {
    let doc = parse_and_layout(
        "<frameset cols='*,*'><frame id=a hidden><frameset id=b hidden><frame id=c></frameset><frame id=extra></frameset>",
        600.0,
    );
    for id in ["a", "b", "c", "extra"] {
        assert_eq!(
            find_by_id(&doc.root, id).unwrap().layout.content_rect,
            Rect::default(),
            "{id}"
        );
    }
}

#[test]
fn browsing_surface_frameset_border_inheritance_and_overrides() {
    let mut doc = parse_html(
        "<frameset id=root frameborder=0 bordercolor=red cols='*,*'>\
           <frame id=off>\
           <frameset id=nested frameborder=Yes bordercolor='#123456' cols='*,*,*,*'>\
             <frame id=inherited><frame id=empty frameborder=''>\
             <frame id=space frameborder=' 1'><frame id=color bordercolor=blue>\
           </frameset>\
         </frameset>",
    );
    let mut engine = LayoutEngine::new();
    engine.viewport_h = 200.0;
    engine.layout(&mut doc, 800.0);
    for id in ["root", "off", "empty", "space"] {
        assert!(
            find_by_id(&doc.root, id)
                .unwrap()
                .layout
                .collapsed_border_segments
                .is_empty(),
            "{id}"
        );
    }
    for (id, color, count) in [
        ("nested", Color::rgb(18, 52, 86), 20),
        ("inherited", Color::rgb(18, 52, 86), 4),
        ("color", Color::rgb(0, 0, 255), 4),
    ] {
        let node = find_by_id(&doc.root, id).unwrap();
        assert_eq!(node.layout.collapsed_border_segments.len(), count, "{id}");
        assert!(
            node.layout
                .collapsed_border_segments
                .iter()
                .all(|segment| segment.color == color)
        );
    }
    assert_eq!(
        find_by_id(&doc.root, "inherited")
            .unwrap()
            .layout
            .content_rect,
        Rect::new(400.0, 0.0, 100.0, 200.0)
    );
    assert_eq!(
        find_by_id(&doc.root, "inherited")
            .unwrap()
            .layout
            .collapsed_border_segments[0]
            .rect,
        Rect::new(401.0, 1.0, 98.0, 1.0)
    );
}

#[test]
fn browsing_surface_frameset_outer_borders_include_empty_cells() {
    let doc = parse_and_layout(
        "<frameset id=root cols='*,*' rows='*,*'><frame id=inner frameborder=0></frameset>",
        200.0,
    );
    let root = find_by_id(&doc.root, "root").unwrap();
    assert_eq!(root.layout.collapsed_border_segments.len(), 16);
    assert!(
        root.layout
            .collapsed_border_segments
            .iter()
            .all(|segment| segment.color == Color::rgb(128, 128, 128))
    );
    assert!(
        find_by_id(&doc.root, "inner")
            .unwrap()
            .layout
            .collapsed_border_segments
            .is_empty()
    );
    assert_eq!(root.layout.content_rect.w, 200.0);
}

#[test]
fn browsing_surface_frameset_border_relayout_clears_stale_segments() {
    let mut doc = parse_html(
        "<frameset id=root cols='*,*' bordercolor=red><frameset id=nested><frame id=inner></frameset><frame id=sibling></frameset>",
    );
    let mut engine = LayoutEngine::new();
    engine.viewport_h = 200.0;
    engine.layout(&mut doc, 400.0);
    let root = doc.get_element_by_id("root").unwrap();
    let nested = doc.get_element_by_id("nested").unwrap();
    assert_eq!(
        find_by_id(&doc.root, "inner")
            .unwrap()
            .layout
            .collapsed_border_segments
            .len(),
        4
    );
    doc.set_attribute(root, "frameborder", "0");
    doc.set_attribute(nested, "bordercolor", "blue");
    engine.layout(&mut doc, 400.0);
    for id in ["root", "nested", "inner", "sibling"] {
        assert!(
            find_by_id(&doc.root, id)
                .unwrap()
                .layout
                .collapsed_border_segments
                .is_empty(),
            "{id}"
        );
    }
    doc.set_attribute(nested, "frameborder", "1");
    engine.layout(&mut doc, 400.0);
    assert!(
        find_by_id(&doc.root, "inner")
            .unwrap()
            .layout
            .collapsed_border_segments
            .iter()
            .all(|segment| segment.color == Color::rgb(0, 0, 255))
    );
    doc.set_attribute(nested, "hidden", "");
    engine.layout(&mut doc, 400.0);
    for id in ["nested", "inner"] {
        let node = find_by_id(&doc.root, id).unwrap();
        assert!(node.layout.collapsed_border_segments.is_empty());
        assert_eq!(node.layout.content_rect, Rect::default());
    }
}

#[test]
fn browsing_surface_frameset_nested_fractional_and_zero_surfaces() {
    let mut doc = parse_html(
        "<frameset cols='100,*'><frame><frameset id=nested rows='25%,*' cols='*,2*'><frame id=a><frame id=b><frame id=c><frame id=d></frameset></frameset>",
    );
    let mut engine = LayoutEngine::new();
    engine.viewport_h = 103.0;
    engine.layout(&mut doc, 401.0);
    let a = find_by_id(&doc.root, "a").unwrap().layout.content_rect;
    let b = find_by_id(&doc.root, "b").unwrap().layout.content_rect;
    let d = find_by_id(&doc.root, "d").unwrap().layout.content_rect;
    assert!((a.w - 301.0 / 3.0).abs() < 0.001);
    assert!((b.x - a.right()).abs() < 0.001);
    assert!((d.right() - 401.0).abs() < 0.001);
    assert_eq!(a.h, 25.75);
    assert_eq!(d.bottom(), 103.0);
    engine.viewport_h = 0.0;
    // A zero engine height otherwise falls back to the document viewport.
    doc.viewport_h = 0.0;
    engine.layout(&mut doc, 100.0);
    for id in ["nested", "a", "b", "c", "d"] {
        let node = find_by_id(&doc.root, id).unwrap();
        assert_eq!(node.layout.content_rect.w, 0.0);
        assert_eq!(node.layout.content_rect.h, 0.0);
        assert!(node.layout.collapsed_border_segments.is_empty());
    }
}

#[test]
fn long_inline_text_snapshot_keeps_offsets_and_updates_after_edits() {
    let mut renderer = crate::Renderer::new();
    let text = "alpha beta gamma delta ".repeat(100);
    let mut doc = renderer.load_html(&format!(
        "<style>*{{margin:0;padding:0}}#box{{width:160px;font:16px/20px monospace}}</style><div id=box>{text}</div>"
    ), 400.0);
    let id = doc.query_selector("#box").unwrap();
    let node = doc.get_box_by_id(id).unwrap();
    assert!(node.layout.line_cache.len() > 100);
    for line in &node.layout.line_cache {
        assert!(line.text_start + line.text_length <= text.len());
        assert!(line.width <= 160.1);
        assert!(!line.char_x.is_empty());
    }
    let original: Vec<_> = node
        .layout
        .line_cache
        .iter()
        .map(|line| {
            (
                line.text_start,
                line.text_length,
                line.width,
                line.char_x.clone(),
            )
        })
        .collect();
    renderer.layout_engine().layout(&mut doc, 400.0);
    let reused: Vec<_> = doc
        .get_box_by_id(id)
        .unwrap()
        .layout
        .line_cache
        .iter()
        .map(|line| {
            (
                line.text_start,
                line.text_length,
                line.width,
                line.char_x.clone(),
            )
        })
        .collect();
    assert_eq!(reused, original);
    doc.set_text_content(id, "replaced text");
    renderer.layout_engine().layout(&mut doc, 400.0);
    let updated = doc.get_box_by_id(id).unwrap();
    assert_eq!(updated.layout.line_cache.len(), 1);
    assert_eq!(
        crate::layout::inline_layout::collect_flat_text(updated),
        "replaced text"
    );
}

#[test]
fn break_spaces_preserves_trailing_advances_and_breaks_after_spaces() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(
        "<style>*{margin:0;padding:0}div{font:16px/20px monospace;white-space:break-spaces;width:1ch}</style><div id=box>A   </div>",
        400.0,
    );
    let node = find_box(&doc.root, &|n| {
        n.attributes.get("id").is_some_and(|id| id == "box")
    })
    .unwrap();
    assert_eq!(node.style.text.white_space, WhiteSpace::BreakSpaces);
    assert_eq!(
        node.layout.line_cache.len(),
        3,
        "{:?}",
        node.layout.line_cache
    );
    assert_eq!(node.layout.line_cache[0].text_length, 2);
    assert_eq!(node.layout.line_cache[1].text_length, 1);
    assert_eq!(node.layout.line_cache[2].text_length, 1);
    assert!(node.layout.line_cache.iter().all(|line| line.width > 0.0));
    assert!((node.layout.content_rect.h - 60.0).abs() < 0.1);
}

#[test]
fn independent_whitespace_modes_keep_hard_breaks_and_soft_wrapping_separate() {
    for collapse in ["collapse", "preserve", "preserve-breaks", "break-spaces"] {
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html(&format!(
            "<style>*{{margin:0;padding:0}}div{{font:16px/20px monospace;width:65px;white-space-collapse:{collapse};text-wrap-style:stable}}#wrap{{text-wrap-mode:wrap}}#nowrap{{text-wrap-mode:nowrap}}</style><div id=wrap>aa   bb cc\ndd ee ff</div><div id=nowrap>aa   bb cc\ndd ee ff</div>"
        ), 400.0);
        let wrapping = doc.get_box_by_id(doc.get_element_by_id("wrap").unwrap()).unwrap();
        let unwrapped = doc.get_box_by_id(doc.get_element_by_id("nowrap").unwrap()).unwrap();
        let hard_lines = if collapse == "collapse" { 1 } else { 2 };
        assert_eq!(unwrapped.layout.line_cache.len(), hard_lines, "{collapse}");
        assert!(wrapping.layout.line_cache.len() > hard_lines, "{collapse}");
        assert_eq!(wrapping.style.text.white_space.collapse, unwrapped.style.text.white_space.collapse);
        assert_eq!(wrapping.style.text.text_wrap_style, crate::types::TextWrapStyle::Stable);
        assert_eq!(unwrapped.style.text.text_wrap_style, crate::types::TextWrapStyle::Stable);
        assert!(wrapping.style.text.white_space.allows_wrap());
        assert!(!unwrapped.style.text.white_space.allows_wrap());
    }
}

#[test]
fn independent_break_spaces_nowrap_retains_trailing_space_advances() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(
        "<style>*{margin:0;padding:0}div{font:16px/20px monospace;width:10px;text-wrap-mode:nowrap}#kept{white-space-collapse:break-spaces}#collapsed{white-space-collapse:collapse}</style><div id=kept>A   </div><div id=collapsed>A   </div>",
        400.0,
    );
    let kept = doc.get_box_by_id(doc.get_element_by_id("kept").unwrap()).unwrap();
    let collapsed = doc.get_box_by_id(doc.get_element_by_id("collapsed").unwrap()).unwrap();
    assert_eq!(kept.layout.line_cache.len(), 1);
    assert_eq!(collapsed.layout.line_cache.len(), 1);
    assert!(kept.layout.line_cache[0].width > collapsed.layout.line_cache[0].width + 20.0);
    assert!(kept.style.text.white_space.is_break_spaces());
    assert!(kept.style.text.white_space.preserves_spaces());
    assert!(!kept.style.text.white_space.allows_wrap());
}

#[test]
fn break_spaces_intrinsic_sizes_include_preserved_space() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(
        "<style>*{margin:0;padding:0}div{font:16px/20px monospace;white-space:break-spaces}#min{width:min-content}#max{width:max-content}</style><div id=min>A   </div><div id=max>A   </div>",
        400.0,
    );
    let min = find_box(&doc.root, &|n| {
        n.attributes.get("id").is_some_and(|id| id == "min")
    })
    .unwrap();
    let max = find_box(&doc.root, &|n| {
        n.attributes.get("id").is_some_and(|id| id == "max")
    })
    .unwrap();
    let engine = renderer.layout_engine();
    let measure = |text| {
        engine.measure_text_cached(
            text,
            16.0,
            FontWeight::Normal,
            FontStyle::Normal,
            "monospace",
        )
    };
    assert!(
        (min.layout.content_rect.w - measure("A ")).abs() < 0.1,
        "{:?}",
        min.layout.content_rect
    );
    assert!(
        (max.layout.content_rect.w - measure("A   ")).abs() < 0.1,
        "{:?}",
        max.layout.content_rect
    );
}

#[test]
fn grid_justify_start_keeps_implicit_auto_track_at_intrinsic_width() {
    for (justify, expected) in [("normal", 600.0), ("start", 180.0)] {
        let doc = parse_and_layout(
            &format!(
                "<style>body{{margin:0}}#grid{{display:grid;width:600px;justify-content:{justify}}}#child{{width:180px}}</style><div id=grid><div id=item><div id=child>Headline</div></div></div>"
            ),
            800.0,
        );
        let item = find_box(&doc.root, &|n| {
            n.attributes.get("id").is_some_and(|id| id == "item")
        })
        .unwrap();
        assert!(
            (item.layout.border_rect.w - expected).abs() < 1.0,
            "justify={justify} item={:?}",
            item.layout.border_rect
        );
    }
}

#[test]
fn grown_nested_flex_item_uses_its_allocated_main_size() {
    let doc = parse_and_layout(
        "<style>body{margin:0}#outer{display:flex;width:600px;height:40px}#nav{width:100%;flex:1}#list{display:flex;height:40px}#list ul{display:flex;flex:1;max-width:fit-content;margin:0;padding:0}#list li{list-style:none;width:90px}#more{width:60px}#right{width:150px}</style><div id=outer><div id=nav><div id=list><ul><li>World</li><li>Politics</li><li>Sports</li></ul><div id=more>More</div></div></div><div id=right>Sign in</div></div>",
        800.0,
    );
    let list = find_box(&doc.root, &|n| {
        n.attributes.get("id").is_some_and(|id| id == "list")
    })
    .unwrap();
    let ul = find_box(list, &|n| n.tag == "ul").unwrap();
    let more = find_box(list, &|n| {
        n.attributes.get("id").is_some_and(|id| id == "more")
    })
    .unwrap();
    assert!(
        (more.layout.border_rect.x - ul.layout.border_rect.right()).abs() < 1.0,
        "ul={:?} more={:?}",
        ul.layout.border_rect,
        more.layout.border_rect
    );
}

#[test]
fn max_content_width_contributes_to_nested_flex_intrinsic_size() {
    let doc = parse_and_layout(
        "<style>body{margin:0}#outer{display:flex;width:300px}#end{display:flex}#sign{display:flex;width:max-content}#sign a{word-break:break-word}</style><div id=outer><div id=end><div id=sign><a>Sign in</a></div><span>Other</span></div></div>",
        800.0,
    );
    let sign = find_box(&doc.root, &|n| {
        n.attributes.get("id").is_some_and(|id| id == "sign")
    })
    .unwrap();
    let end = find_box(&doc.root, &|n| {
        n.attributes.get("id").is_some_and(|id| id == "end")
    })
    .unwrap();
    let engine = LayoutEngine::new();
    assert!(engine.max_content_width(sign, 16.0, 16.0) > 35.0);
    assert!(engine.intrinsic_sizes(sign, 16.0, 16.0).min_content > 35.0);
    assert!(
        end.layout.border_rect.w > 70.0,
        "end={:?} sign={:?}",
        end.layout.border_rect,
        sign.layout.border_rect
    );
    assert!(
        sign.layout.border_rect.w > 35.0,
        "sign={:?}",
        sign.layout.border_rect
    );
}

#[test]
fn percent_height_image_sets_content_sized_flex_item_width() {
    let doc = parse_and_layout(
        "<style>body{margin:0}.bar{display:flex;height:40px}.logo{height:40px}.logo img{display:block;height:100%;width:auto}</style><div class=bar><div class=logo><a><picture><img id=mark width=176 height=208></picture></a></div><span>Navigation</span></div>",
        800.0,
    );
    let mark = find_box(&doc.root, &|n| {
        n.attributes.get("id").is_some_and(|s| s == "mark")
    })
    .unwrap();
    let logo = find_box(&doc.root, &|n| {
        n.attributes.get("class").is_some_and(|s| s == "logo")
    })
    .unwrap();
    assert!(
        (mark.layout.border_rect.h - 40.0).abs() < 0.5,
        "mark={:?} height={:?} logo={:?}",
        mark.layout.border_rect,
        mark.style.box_.height,
        logo.layout.border_rect
    );
    assert!(
        (logo.layout.border_rect.w - 176.0 * 40.0 / 208.0).abs() < 0.5,
        "logo={:?} basis={:?} width={:?} height={:?}",
        logo.layout.border_rect,
        logo.style.layout.flex_basis,
        logo.style.box_.width,
        logo.style.box_.height
    );
}

#[test]
fn emergency_word_break_keeps_max_content_word_on_one_line() {
    let doc = parse_and_layout(
        "<style>body{margin:0}#label{display:flex;width:max-content;font:700 20px Georgia;word-break:break-word}</style><div id=label>AVAVAVAV</div>",
        800.0,
    );
    let label = find_box(&doc.root, &|n| {
        n.attributes.get("id").is_some_and(|id| id == "label")
    })
    .unwrap();
    let text = find_box(label, &|n| n.tag == "#text" && n.text.contains("AVAVAVAV")).unwrap();
    assert_eq!(
        text.layout.line_cache.len(),
        1,
        "max-content label must not wrap its word"
    );
}

#[test]
fn media_table_columns_restore_after_stepping_across_breakpoint() {
    let mut doc = parse_html(
        "<style>.row{display:table;width:100%}.main{display:table-cell;width:70%}.aside{display:table-cell;width:30%}@media screen and (max-width:1023px){.main,.aside{display:block;width:100%}.aside{padding-bottom:55px}}</style><div class=row><div class=main>Main</div><aside class=aside>Aside</aside></div>",
    );
    let mut engine = LayoutEngine::new();
    engine.viewport_h = 820.0;
    engine.layout(&mut doc, 900.0);
    engine.layout(&mut doc, 1280.0);
    let aside = find_box(&doc.root, &|n| {
        n.attributes.get("class").is_some_and(|s| s == "aside")
    })
    .unwrap();
    assert_eq!(aside.style.box_.display, Display::TableCell);
    assert_eq!(aside.style.box_.width, CssLength::Percent(30.0));
    assert_eq!(aside.style.spacing.padding_bottom, CssLength::Zero);
}

#[test]
fn adjacent_orphan_table_cells_share_a_row_across_whitespace() {
    let doc = parse_and_layout(
        "<style>body{margin:0}#host{width:1000px}#main{display:table-cell;width:70%;height:100px}#aside{display:table-cell;width:30%;height:50px}</style><div id=host><div class=clearfix></div>\n <div id=main>Main</div>\n <aside id=aside><div id=inner>Aside</div></aside>\n</div>",
        1200.0,
    );
    let main = find_box(&doc.root, &|n| {
        n.attributes.get("id").is_some_and(|s| s == "main")
    })
    .unwrap();
    let aside = find_box(&doc.root, &|n| {
        n.attributes.get("id").is_some_and(|s| s == "aside")
    })
    .unwrap();
    let inner = find_box(&doc.root, &|n| {
        n.attributes.get("id").is_some_and(|s| s == "inner")
    })
    .unwrap();
    assert!(
        (main.layout.border_rect.y - aside.layout.border_rect.y).abs() < 0.1,
        "main={:?} aside={:?}",
        main.layout.border_rect,
        aside.layout.border_rect
    );
    assert!((main.layout.border_rect.right() - aside.layout.border_rect.x).abs() < 0.1);
    assert!(
        (inner.layout.border_rect.w - aside.layout.content_rect.w).abs() < 0.1,
        "inner={:?} aside={:?}",
        inner.layout.border_rect,
        aside.layout.content_rect
    );
}

#[test]
fn inline_block_with_percentage_table_uses_available_width() {
    let doc = parse_and_layout(
        "<style>body{margin:0}#host{width:300px}#outer{display:inline-block;margin:0 10px}#table{width:100%}</style><div id=host><span id=outer><table id=table><tr><td>Agenda</td><td>27 Septembre</td></tr></table></span></div>",
        500.0,
    );
    let outer = find_box(&doc.root, &|n| {
        n.attributes.get("id").is_some_and(|s| s == "outer")
    })
    .unwrap();
    let table = find_box(&doc.root, &|n| {
        n.attributes.get("id").is_some_and(|s| s == "table")
    })
    .unwrap();
    let host = find_box(&doc.root, &|n| {
        n.attributes.get("id").is_some_and(|s| s == "host")
    })
    .unwrap();
    assert_eq!(table.style.box_.display, Display::Table);
    assert!(
        table.style.box_.width.has_percentage(),
        "table width={:?}",
        table.style.box_.width
    );
    assert_eq!(
        outer.children[0].style.box_.display,
        Display::Table,
        "outer first child={}",
        outer.children[0].tag
    );
    assert!(
        (outer.layout.border_rect.w - 280.0).abs() < 0.5,
        "host={:?} outer={:?} outer containing={} table={:?} table containing={}",
        host.layout.content_rect,
        outer.layout.border_rect,
        outer.layout.last_containing_width,
        table.layout.border_rect,
        table.layout.last_containing_width
    );
    assert!(
        (table.layout.border_rect.w - 280.0).abs() < 0.5,
        "table={:?}",
        table.layout.border_rect
    );
}

#[test]
fn direct_inline_children_keep_logical_end_margins() {
    let plain = parse_and_layout(
        "<style>body{margin:0}</style><div id=tags><a id=one>One</a><a id=two>Two</a></div>",
        500.0,
    );
    let doc = parse_and_layout(
        "<style>body{margin:0}#tags a{margin-inline-end:16px}</style><div id=tags><a id=one>One</a><a id=two>Two</a></div>",
        500.0,
    );
    let plain_two = find_box(&plain.root, &|n| {
        n.attributes.get("id").is_some_and(|s| s == "two")
    })
    .unwrap();
    let one = find_box(&doc.root, &|n| {
        n.attributes.get("id").is_some_and(|s| s == "one")
    })
    .unwrap();
    let two = find_box(&doc.root, &|n| {
        n.attributes.get("id").is_some_and(|s| s == "two")
    })
    .unwrap();
    assert!(
        (two.layout.border_rect.x - plain_two.layout.border_rect.x - 16.0).abs() < 0.5,
        "plain={:?}, with margin={:?}",
        plain_two.layout.border_rect,
        two.layout.border_rect
    );
    assert!((one.layout.resolved_margin_right - 16.0).abs() < 0.5);
    assert!((one.layout.border_rect.right() + 16.0 - two.layout.border_rect.x).abs() < 0.5);
}

#[test]
fn block_inside_inline_link_wraps_beside_sibling_float() {
    let doc = parse_and_layout(
        "<style>body{margin:0}#list{width:300px}li{list-style:none}p{margin:0;font-size:16px;line-height:20px}img{float:left;width:90px;height:120px;margin-right:10px}</style><ul id=list><li><div><a>\n <img id=cover>\n </a>\n <a><p id=title>Report on monetary policy for the current year</p></a></div></li></ul>",
        500.0,
    );
    let cover = find_box(&doc.root, &|n| {
        n.attributes.get("id").is_some_and(|s| s == "cover")
    })
    .unwrap();
    let title = find_box(&doc.root, &|n| {
        n.attributes.get("id").is_some_and(|s| s == "title")
    })
    .unwrap();
    // CSS 2 floats shorten line boxes, not the ordinary paragraph border box.
    assert!(
        (title.layout.border_rect.x - cover.layout.margin_rect.x).abs() < 0.5,
        "cover={:?}, title={:?}",
        cover.layout.margin_rect,
        title.layout.border_rect
    );
    assert!(
        (title.layout.border_rect.w - 300.0).abs() < 0.5,
        "cover={:?}, title={:?}",
        cover.layout.margin_rect,
        title.layout.border_rect
    );
    assert!(title.layout.line_cache.len() > 1, "text must wrap beside the float");
    for line in &title.layout.line_cache {
        if line.y < cover.layout.margin_rect.bottom()
            && line.y + line.height > cover.layout.margin_rect.y
        {
            assert!(line.x >= cover.layout.margin_rect.right() - 0.5,
                "line={line:?}, float={:?}", cover.layout.margin_rect);
            assert!(line.x + line.width <= title.layout.content_rect.right() + 0.5,
                "line={line:?}, paragraph={:?}", title.layout.content_rect);
        }
    }
    assert!(
        title.layout.border_rect.h > 20.0,
        "title={:?}",
        title.layout.border_rect
    );
}

#[test]
fn floats_from_short_rows_constrain_following_rows() {
    let doc = parse_and_layout(
        "<style>body{margin:0}ul{width:300px;padding:0}li{list-style:none}p{margin:0;font-size:16px;line-height:20px}img{float:left;width:90px;height:120px;margin-right:10px}</style><ul><li><div><a>\n<img id=cover1>\n</a><a><p id=title1>First report heading wraps here</p></a></div></li><li><div><a>\n<img id=cover2>\n</a><a><p id=title2>Second report heading wraps</p></a></div></li><li><div><a>\n<img id=cover3>\n</a><a><p id=title3>Third report heading wraps across still more lines</p></a></div></li></ul>",
        500.0,
    );
    let get = |id: &str| {
        find_box(&doc.root, &|n| {
            n.attributes.get("id").is_some_and(|s| s == id)
        })
        .unwrap()
        .layout
        .border_rect
    };
    let (cover1, title1, cover2, title2) =
        (get("cover1"), get("title1"), get("cover2"), get("title2"));
    // Ordinary block border boxes fill the containing block; floats narrow
    // their line bands, not the paragraph boxes (confirmed with exact HTML).
    assert!((title1.w - 300.0).abs() < 0.5, "title1={title1:?}");
    assert!(cover1.x.abs() < 0.5, "cover1={cover1:?}");
    assert!(
        (cover2.x - cover1.x - 100.0).abs() < 0.5,
        "cover1={cover1:?}, cover2={cover2:?}"
    );
    assert!((title2.w - 300.0).abs() < 0.5, "title2={title2:?}");
    let title3 = get("title3");
    let cover3 = get("cover3");
    assert!((title3.w - 300.0).abs() < 0.5, "title3={title3:?}");
    assert!((cover3.x - cover2.x - 100.0).abs() < 0.5,
        "cover2={cover2:?}, cover3={cover3:?}");
    let floats: Vec<_> = ["cover1", "cover2", "cover3"].into_iter().map(|id| {
        find_box(&doc.root, &|n| n.attributes.get("id").is_some_and(|s| s == id))
            .unwrap().layout.margin_rect
    }).collect();
    for (index, id) in ["title1", "title2", "title3"].into_iter().enumerate() {
        let title = find_box(&doc.root, &|n| n.attributes.get("id").is_some_and(|s| s == id)).unwrap();
        let lines: Vec<_> = title.layout.line_cache.iter().filter(|line| line.width > 0.0).collect();
        assert!(!lines.is_empty(), "{id} must paint nonempty lines");
        assert!(title.layout.border_rect.h >= 20.0, "{id}: {:?}", title.layout.border_rect);
        if index < 2 {
            assert!((lines[0].x - (index + 1) as f32 * 100.0).abs() < 0.5,
                "first band {id}: {:?}", lines[0]);
        }
        if index > 0 {
            assert!(lines.len() > 1 && title.layout.border_rect.h > 20.0,
                "{id} must wrap: {:?}", title.layout.border_rect);
        }
        for line in lines {
            assert!(line.x + line.width <= title.layout.content_rect.right() + 0.5,
                "{id}: line={line:?}, paragraph={:?}", title.layout.content_rect);
            for float in &floats {
                if line.y < float.bottom() && line.y + line.height > float.y {
                    assert!(line.x >= float.right() - 0.5,
                        "{id}: line={line:?}, float={float:?}");
                }
            }
        }
    }
}

#[test]
fn anonymous_table_wrappers_do_not_change_selectors_on_recascade() {
    let mut doc = parse_html(
        "<style>body{margin:0}nav>ul{display:table;width:600px;padding:0;margin:0}nav>ul>li{display:table-cell;width:50%;color:red}nav>ul>li+li{color:blue}</style><nav><ul><li id=a>First</li><li id=b>Second</li></ul></nav>",
    );
    let mut engine = LayoutEngine::new();
    for _ in 0..3 {
        doc.style_dirty = true;
        engine.layout(&mut doc, 800.0);
        let a = find_box(&doc.root, &|n| {
            n.attributes.get("id").is_some_and(|s| s == "a")
        })
        .unwrap();
        let b = find_box(&doc.root, &|n| {
            n.attributes.get("id").is_some_and(|s| s == "b")
        })
        .unwrap();
        assert_eq!(a.style.box_.display, Display::TableCell);
        assert_eq!(b.style.box_.display, Display::TableCell);
        assert_eq!(a.style.text.color, Color::rgb(255, 0, 0));
        assert_eq!(b.style.text.color, Color::rgb(0, 0, 255));
        assert!((a.layout.border_rect.y - b.layout.border_rect.y).abs() < 0.1);
    }
}

#[test]
fn trailing_br_does_not_add_a_caret_line_to_page_content() {
    let doc = parse_and_layout(
        "<style>body{margin:0}p{margin:0;font-size:14px;line-height:21px}span{display:block;font-size:16px;line-height:24px}</style><p id=plain>Text<br></p><p id=mixed><span>First<br>Second<br>Third</span><br></p><p id=double>Text<br><br></p>",
        800.0,
    );
    for (id, height) in [("plain", 21.0), ("mixed", 93.0), ("double", 42.0)] {
        let node = find_box(&doc.root, &|n| {
            n.attributes.get("id").is_some_and(|s| s == id)
        })
        .unwrap();
        assert!(
            (node.layout.content_rect.h - height).abs() < 0.1,
            "{id}: {:?}",
            node.layout.content_rect
        );
    }
}

#[test]
fn flex_resolves_percentage_height_against_definite_container_only() {
    // Chrome leaves the indefinite case at its 21px intrinsic minimum; the
    // percentage is not a computed `auto` size eligible for flex stretch.
    for (parent_height, expected_content) in [("", 21.0), ("height:800px", 380.0)] {
        let doc = parse_and_layout(
            &format!(
                "<style>#row{{display:flex;width:600px;{parent_height}}}#text{{width:300px;height:300px}}#column{{width:300px;height:50%;padding-bottom:20px;box-sizing:border-box}}#frame,#inner{{height:100%;min-height:21px}}#inner{{position:relative}}img{{position:absolute;width:100%;height:100%;object-fit:cover}}</style><div id=row><div id=text></div><div id=column><div id=frame><div id=inner><img id=image width=640 height=480></div></div></div></div>"
            ),
            800.0,
        );
        let column = find_box(&doc.root, &|n| {
            n.attributes.get("id").is_some_and(|s| s == "column")
        })
        .unwrap();
        let image = find_box(&doc.root, &|n| {
            n.attributes.get("id").is_some_and(|s| s == "image")
        })
        .unwrap();
        assert!(
            (column.layout.content_rect.h - expected_content).abs() < 0.1,
            "{:?}",
            column.layout
        );
        assert!(
            (image.layout.content_rect.h - expected_content).abs() < 0.1,
            "{:?}",
            image.layout
        );
    }
}

#[test]
fn positioned_shrink_to_fit_subtracts_insets_and_percentage_edges_once() {
    for (inset, content_width, x) in [
        ("left:80px", 260.0, 88.0),
        ("right:20%", 260.0, 8.0),
        ("left:-40px", 380.0, -32.0),
    ] {
        for display in ["block", "flex", "grid"] {
            let doc = parse_and_layout(&format!("<style>body{{margin:0}}\
                #cb{{position:relative;width:400px}}\
                #popup{{position:absolute;top:0;{inset};display:{display};flex-wrap:wrap;\
                padding:0 5%;border:2px solid;margin:0 2%}}\
                span{{display:inline-block;width:200px;height:20px}}</style>\
                <div id=cb><div id=popup><div><span></span> <span></span></div></div></div>"), 600.0);
            let popup = crate::dom::query_selector(&doc.root, "#popup").unwrap();
            // A grid's automatic track can overflow the narrower content box.
            assert!((popup.layout.content_rect.w - content_width).abs() < 0.1,
                "{display}/{inset}: {:?}", popup.layout.content_rect);
            assert!((popup.layout.border_rect.x - x).abs() < 0.1,
                "{display}/{inset}: {:?}", popup.layout.border_rect);
            assert_eq!(popup.layout.resolved_pad_left, 20.0);
            assert_eq!(popup.layout.resolved_pad_right, 20.0);
        }
    }
}

#[test]
fn positioned_insets_use_the_owners_real_font_metrics() {
    for display in ["block", "flex", "grid"] {
        let mut renderer = crate::Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false));
        let doc = renderer.load_html_vp(&format!("<!doctype html><style>body{{margin:0}}\
            #cb{{position:relative;width:400px;height:150px}}\
            #popup{{position:absolute;display:{display};font:20px/24px 'Rune Cache Fixture';\
            left:10ch;right:2ch;top:2ex;height:20px;padding-inline:5%}}\
            </style><div id=cb><div id=popup></div></div>"), 600.0, 200.0);
        let popup = crate::dom::query_selector(&doc.root, "#popup").unwrap();
        let style = &popup.style;
        let engine = renderer.layout_engine();
        let left = engine.res_len_for_style(style, &style.box_.left, 20.0, 400.0, doc.root_font_px());
        let right = engine.res_len_for_style(style, &style.box_.right, 20.0, 400.0, doc.root_font_px());
        let top = engine.res_len_for_style(style, &style.box_.top, 20.0, 150.0, doc.root_font_px());
        // The fixture's zero advance differs from the generic .5em fallback.
        assert!((left - 100.0).abs() > 1.0);
        assert!((popup.layout.border_rect.x - left).abs() < 0.01, "{display}");
        assert!((popup.layout.border_rect.y - top).abs() < 0.01, "{display}");
        assert!((popup.layout.border_rect.w - (400.0 - left - right)).abs() < 0.01,
            "{display}: {:?}", popup.layout.border_rect);
    }
}

#[test]
fn positioned_stretch_preserves_containing_basis_and_width_limits() {
    for display in ["block", "flex", "grid"] {
        let doc = parse_and_layout(&format!("<style>body{{margin:0}}\
            #cb{{position:relative;width:400px;height:200px}}\
            #popup{{position:absolute;left:20px;right:20px;display:{display};\
            padding:5%;max-width:50%;box-sizing:border-box}}\
            </style><div id=cb><div id=popup></div></div>"), 600.0);
        let popup = crate::dom::query_selector(&doc.root, "#popup").unwrap();
        assert!((popup.layout.border_rect.w - 200.0).abs() < 0.1,
            "{display}: {:?}", popup.layout.border_rect);
        assert_eq!(popup.layout.content_rect.w, 160.0);
        assert_eq!(popup.layout.resolved_pad_left, 20.0);
        assert_eq!(popup.layout.resolved_pad_top, 20.0);
    }
}

#[test]
fn positioned_shrink_to_fit_keeps_percentage_limits_on_original_containing_block() {
    for display in ["block", "flex", "grid"] {
        for position in ["absolute", "fixed"] {
            let doc = parse_and_layout(&format!("<style>body{{margin:0}}\
                #cb{{position:relative;width:600px}}\
                #popup{{position:{position};right:0;top:0;display:{display};\
                flex-direction:column;max-width:50%}}#child{{width:240px;height:20px}}\
                </style><div id=cb><div id=popup><div id=child></div></div></div>"), 600.0);
            let popup = crate::dom::query_selector(&doc.root, "#popup").unwrap();
            assert!((popup.layout.content_rect.w - 240.0).abs() < 0.1,
                "{display}/{position}: {:?}", popup.layout.content_rect);
            assert!((popup.layout.content_rect.x - 360.0).abs() < 0.1,
                "{display}/{position}: {:?}", popup.layout.content_rect);
        }
    }
}

#[test]
fn positioned_shrink_to_fit_can_exceed_containing_width_at_min_content() {
    for direction in ["ltr", "rtl"] {
        let doc = parse_and_layout(&format!("<style>#nav{{display:flex;position:relative;width:45px;height:24px;direction:{direction}}}#popup{{position:absolute;top:100%;padding-top:10px}}#menu{{box-sizing:border-box;min-width:200px;padding:10px 20px;border:1px solid}}</style><div id=nav><div id=popup><div id=menu>Menu</div></div></div>"), 400.0);
        let parent = crate::dom::query_selector(&doc.root, "#nav").unwrap();
        let popup = crate::dom::query_selector(&doc.root, "#popup").unwrap();
        let menu = crate::dom::query_selector(&doc.root, "#menu").unwrap();
        assert_eq!(popup.layout.content_rect.w, 200.0, "{direction}");
        assert_eq!(menu.layout.border_rect.w, 200.0, "{direction}");
        let expected = if direction == "rtl" { parent.layout.content_rect.x + 45.0 - 200.0 } else { parent.layout.content_rect.x };
        assert_eq!(popup.layout.border_rect.x, expected, "{direction}");
    }
}

#[test]
fn column_flex_preserves_replaced_cross_size_from_definite_percentage_height() {
    for alignment in ["flex-start", "center", "flex-end"] {
        for direction in ["ltr", "rtl"] {
            for markup in [
                "<svg id=child viewBox='0 0 120 60'><rect width=120 height=60 /></svg>",
                "<img id=child width=120 height=60>",
            ] {
                let mut doc = parse_html(&format!("<style>#box{{display:flex;flex-direction:column;align-items:{alignment};direction:{direction};width:60px;height:60px}}#child{{height:100%;width:auto}}</style><div id=box>{markup}</div>"));
                let mut engine = LayoutEngine::new();
                for _ in 0..3 {
                    engine.layout(&mut doc, 400.0);
                    let child = crate::dom::query_selector(&doc.root, "#child").unwrap();
                    assert_eq!(child.layout.content_rect.w, 120.0, "{alignment} {direction} {markup}");
                    assert_eq!(child.layout.content_rect.h, 60.0, "{alignment} {direction} {markup}");
                }
            }
        }
    }
}

#[test]
fn positioned_auto_margins_match_insets_and_final_margin_box() {
    for writing_mode in ["horizontal-tb", "vertical-rl", "vertical-lr"] {
        for direction in ["ltr", "rtl"] {
            for (width, height, margins, expected) in [
                (20, 20, "margin:auto", [24.0, 37.0, 24.0, 37.0]),
                (20, 20, "margin: auto auto 6px 5px", [42.0, 69.0, 6.0, 5.0]),
                (160, 100, "margin:auto", if direction == "rtl" {
                    [-16.0, 0.0, -16.0, -66.0]
                } else {
                    [-16.0, -66.0, -16.0, 0.0]
                }),
            ] {
                let mut doc = crate::html::parse_html(&format!(
                    "<style>#outer{{position:relative;width:120px;height:80px;padding:7px;writing-mode:{writing_mode};direction:{direction}}}#box{{position:absolute;left:22px;right:18px;top:12px;bottom:14px;width:{width}px;height:{height}px;{margins}}}</style><div id=outer><div id=box></div></div>"
                ));
                let mut engine = crate::layout::LayoutEngine::new();
                for _ in 0..3 {
                    engine.layout(&mut doc, 400.0);
                    let outer = find_box(&doc.root, &|n| n.attributes.get("id").is_some_and(|s| s == "outer")).unwrap();
                    let node = find_box(&doc.root, &|n| n.attributes.get("id").is_some_and(|s| s == "box")).unwrap();
                    let layout = &node.layout;
                    assert_eq!([
                        layout.resolved_margin_top, layout.resolved_margin_right,
                        layout.resolved_margin_bottom, layout.resolved_margin_left,
                    ], expected, "{writing_mode} {direction} {margins} {width}x{height}");
                    assert_eq!(layout.border_rect.x, outer.layout.padding_rect.x + 22.0 + expected[3]);
                    assert_eq!(layout.border_rect.y, outer.layout.padding_rect.y + 12.0 + expected[0]);
                    assert_eq!(layout.margin_rect.x, layout.border_rect.x - expected[3]);
                    assert_eq!(layout.margin_rect.y, layout.border_rect.y - expected[0]);
                    assert_eq!(layout.margin_rect.w, layout.border_rect.w + expected[1] + expected[3]);
                    assert_eq!(layout.margin_rect.h, layout.border_rect.h + expected[0] + expected[2]);
                }
            }
        }
    }
}

#[test]
fn absolute_stretch_accounts_for_positive_and_negative_margins() {
    let doc = parse_and_layout(
        "<style>#outer{position:relative;width:1020px;height:390px}#box{position:absolute;inset:0;display:flex;flex-direction:column;align-items:center;margin:290px 175px -95px;padding:10px 65px;border:5px solid;box-sizing:border-box}#title{width:500px;height:120px}</style><div id=outer><div id=box><div id=title></div></div></div>",
        1280.0,
    );
    let get = |id: &str| {
        find_box(&doc.root, &|n| {
            n.attributes.get("id").is_some_and(|s| s == id)
        })
        .unwrap()
    };
    let outer = get("outer").layout.content_rect;
    let rect = get("box").layout.border_rect;
    assert!((rect.w - 670.0).abs() < 0.1, "{rect:?}");
    assert!((rect.h - 195.0).abs() < 0.1, "{rect:?}");
    assert!((rect.x - outer.x - 175.0).abs() < 0.1);
    assert!((rect.y - outer.y - 290.0).abs() < 0.1);
    let title = get("title").layout.border_rect;
    assert!((title.x - (rect.x + (rect.w - title.w) / 2.0)).abs() < 0.1);
}

#[test]
fn contents_text_wraps_beside_float() {
    let doc = parse_and_layout(
        "<style>#row{width:220px}time{float:left;width:35px;height:21px;margin-right:4px}a{display:contents}</style><div id=row><time>17:30</time><a>News text wraps beside the timestamp and continues below it.</a></div>",
        500.0,
    );
    let row = find_box(&doc.root, &|n| {
        n.attributes.get("id").is_some_and(|s| s == "row")
    })
    .unwrap();
    let time = find_box(row, &|n| n.tag == "time").unwrap();
    let first = row
        .layout
        .line_cache
        .first()
        .expect("text should join the inline formatting context");
    assert!(
        first.x >= time.layout.border_rect.right() + 3.9,
        "line {:?}, float {:?}",
        first.x,
        time.layout.border_rect
    );
}

#[test]
fn malformed_selector_list_does_not_generate_global_pseudo_boxes() {
    let doc = parse_and_layout(
        "<style>* zoom 1,:after{display:table;clear:both;content:''}</style><div id=target>Visible</div>",
        500.0,
    );
    let node = find_box(&doc.root, &|n| {
        n.attributes.get("id").is_some_and(|s| s == "target")
    })
    .unwrap();
    assert!(node.style.after_content.is_empty());
    assert!(node.children.iter().all(|n| n.tag != "::after"));
    for invalid in ["1", "-1", ".1", "#1", ".", "div?"] {
        assert!(!crate::css::parse_selector(invalid).valid, "{invalid}");
    }
    for valid in [r"\31 ", r".\31 name", r"#\31 ", "--custom", ".éclair"] {
        assert!(crate::css::parse_selector(valid).valid, "{valid}");
    }
}

#[test]
fn flex_clearfix_text_survives_repeated_layout() {
    let mut doc = parse_html(
        "<style>ul{display:flex}li::after{content:'';display:table;clear:both}</style><ul><li id=item><a>Accueil</a></li></ul>",
    );
    let mut engine = LayoutEngine::new();
    for _ in 0..3 {
        engine.layout(&mut doc, 800.0);
        let item = find_box(&doc.root, &|n| {
            n.attributes.get("id").is_some_and(|s| s == "item")
        })
        .unwrap();
        fn has_lines(n: &WebCore) -> bool {
            !n.layout.line_cache.is_empty() || n.children.iter().any(has_lines)
        }
        assert!(has_lines(item), "clearfix menu item lost its text layout");
    }
}

#[test]
fn indefinite_percentage_image_height_tracks_clamped_width() {
    let doc = parse_and_layout(
        // A canvas keeps its natural 650×870 ratio without a decoded source (an
        // `<img>` without `src` represents nothing in standards mode, 0×0 in
        // Chrome). Chrome: 65×87.
        "<!doctype html><style>.cover{width:65px}canvas{display:block;width:auto;height:100%;max-width:100%}</style><div class=cover><span><canvas id=cover width=650 height=870></canvas></span></div>",
        800.0,
    );
    let image = find_box(&doc.root, &|n| {
        n.attributes.get("id").is_some_and(|s| s == "cover")
    })
    .unwrap();
    assert!((image.layout.content_rect.w - 65.0).abs() < 0.1);
    assert!(
        (image.layout.content_rect.h - 87.0).abs() < 0.1,
        "{:?}",
        image.layout.content_rect
    );
}

#[test]
fn inline_block_descendant_stays_with_positioned_container() {
    let mut doc = parse_html(
        "<style>*::after{content:'';display:table;clear:both}#outer{position:relative;margin-top:600px;width:320px;height:403px}a{position:absolute;right:0;top:6px;width:285px;height:382px}img{display:block;max-width:100%;height:auto}</style><div id=outer><a><span><img id=pic width=1181 height=1574></span></a></div>",
    );
    let mut engine = LayoutEngine::new();
    for _ in 0..3 {
        engine.layout(&mut doc, 800.0);
        let image = find_box(&doc.root, &|n| {
            n.attributes.get("id").is_some_and(|s| s == "pic")
        })
        .unwrap();
        let anchor = find_box(&doc.root, &|n| n.tag == "a").unwrap();
        assert!(
            (image.layout.content_rect.y - anchor.layout.content_rect.y).abs() < 0.1,
            "image {:?}, anchor {:?}",
            image.layout.content_rect,
            anchor.layout.content_rect
        );
    }
}

#[test]
fn empty_inline_block_does_not_split_icon_row() {
    for nested in [false, true] {
        let items = "<i id=first></i> <i></i> <span id=empty></span> <i></i> <i id=last></i>";
        let content = if nested {
            format!("<a>{items}</a>")
        } else {
            items.to_string()
        };
        let doc = parse_and_layout(
            &format!(
                "<style>body{{margin:0}}#row{{width:300px;text-align:right}}i{{display:inline-block;width:50px;height:50px}}#empty{{display:inline-block}}</style><div id=row>{content}</div>"
            ),
            500.0,
        );
        let get = |id: &str| {
            find_box(&doc.root, &|n| {
                n.attributes.get("id").is_some_and(|s| s == id)
            })
            .unwrap()
        };
        assert_eq!(get("empty").layout.content_rect.w, 0.0, "nested={nested}");
        assert!(
            (get("first").layout.border_rect.y - get("last").layout.border_rect.y).abs() < 0.1,
            "icons wrapped, nested={nested}"
        );
    }
}

#[test]
fn inline_size_containment_preserves_auto_block_size() {
    let doc = parse_and_layout(
        "<div id=box style='contain:inline-size'><div style='height:40px'></div></div>",
        400.0,
    );
    let node = find_box(&doc.root, &|node| {
        node.attributes.get("id").is_some_and(|id| id == "box")
    })
    .unwrap();
    assert_eq!(node.layout.content_rect.h, 40.0);
}

#[test]
fn vertical_contained_flex_uses_its_final_height_and_block_start() {
    for writing in ["vertical-rl", "vertical-lr"] {
        let doc = parse_and_layout(&format!("<div id=box style='display:flex;writing-mode:{writing};contain:inline-size;contain-intrinsic-height:23px;width:120px'><div id=child style='width:80px;height:60px'></div></div>"), 400.0);
        let container = crate::dom::query_selector(&doc.root, "#box").unwrap();
        let child = crate::dom::query_selector(&doc.root, "#child").unwrap();
        assert_eq!(child.layout.content_rect.h, 23.0, "{writing}");
        let offset = if writing == "vertical-rl" { 40.0 } else { 0.0 };
        assert_eq!(child.layout.margin_rect.x, container.layout.content_rect.x + offset, "{writing}");
    }
}

#[test]
fn flex_axes_follow_writing_mode_direction_and_reverse() {
    for (writing, direction, flex, x, y) in [
        ("vertical-rl", "ltr", "row", 100.0, 0.0),
        ("vertical-rl", "rtl", "row", 100.0, 60.0),
        ("vertical-rl", "ltr", "row-reverse", 100.0, 60.0),
        ("vertical-rl", "ltr", "column", 100.0, 0.0),
        ("vertical-rl", "ltr", "column-reverse", 0.0, 0.0),
        ("vertical-lr", "ltr", "row", 0.0, 0.0),
        ("vertical-lr", "rtl", "column", 0.0, 60.0),
        ("horizontal-tb", "rtl", "column", 100.0, 0.0),
    ] {
        let mut doc = parse_html(&format!("<div id=box style='display:flex;writing-mode:{writing};direction:{direction};flex-direction:{flex};width:120px;height:80px'><div id=child style='width:20px;height:20px;flex:none'></div></div>"));
        let mut engine = LayoutEngine::new();
        for _ in 0..2 {
            engine.layout(&mut doc, 400.0);
            let container = crate::dom::query_selector(&doc.root, "#box").unwrap();
            let child = crate::dom::query_selector(&doc.root, "#child").unwrap();
            assert_eq!(child.layout.margin_rect.x - container.layout.content_rect.x, x, "{writing}/{direction}/{flex}");
            assert_eq!(child.layout.margin_rect.y - container.layout.content_rect.y, y, "{writing}/{direction}/{flex}");
        }
    }
}

#[test]
fn absolute_flex_static_position_follows_logical_axes_and_content_edges() {
    for (writing, direction, flex, x, y) in [
        ("vertical-rl", "ltr", "row", 100.0, 0.0),
        ("vertical-rl", "rtl", "row", 100.0, 60.0),
        ("vertical-rl", "ltr", "row-reverse", 100.0, 60.0),
        ("vertical-rl", "ltr", "column", 100.0, 0.0),
        ("vertical-rl", "ltr", "column-reverse", 0.0, 0.0),
        ("vertical-lr", "ltr", "row", 0.0, 0.0),
        ("vertical-lr", "rtl", "column", 0.0, 60.0),
        ("horizontal-tb", "rtl", "column", 100.0, 0.0),
    ] {
        for positioned in ["", "position:relative;"] {
            for (alignment, expected_x, expected_y) in [
                ("", x, y),
                ("justify-content:center;align-items:center", 50.0, 30.0),
                ("justify-content:space-around;align-items:center", 50.0, 30.0),
                ("justify-content:space-evenly;align-items:center", 50.0, 30.0),
                ("justify-content:space-between", x, y),
                ("justify-content:flex-end;align-items:flex-end", 100.0 - x, 60.0 - y),
            ] {
                let mut doc = parse_html(&format!("<div id=box style='{positioned}display:flex;writing-mode:{writing};direction:{direction};flex-direction:{flex};width:120px;height:80px;padding:7px;border:3px solid;{alignment}'><div id=child style='position:absolute;width:20px;height:20px'></div></div>"));
                let mut engine = LayoutEngine::new();
                for _ in 0..2 {
                    engine.layout(&mut doc, 400.0);
                    let container = crate::dom::query_selector(&doc.root, "#box").unwrap();
                    let child = crate::dom::query_selector(&doc.root, "#child").unwrap();
                    assert_eq!(child.layout.border_rect.x - container.layout.content_rect.x, expected_x, "{writing}/{direction}/{flex}/{positioned}/{alignment}");
                    assert_eq!(child.layout.border_rect.y - container.layout.content_rect.y, expected_y, "{writing}/{direction}/{flex}/{positioned}/{alignment}");
                }
            }
        }
    }
}

#[test]
fn absolute_flex_static_alignment_preserves_margins_and_explicit_insets() {
    for (writing, direction, flex, x, y) in [
        ("vertical-rl", "ltr", "row", 96.0, 3.0),
        ("vertical-rl", "rtl", "row", 96.0, 55.0),
        ("vertical-rl", "ltr", "column-reverse", 6.0, 3.0),
        ("vertical-lr", "ltr", "row", 6.0, 3.0),
        ("horizontal-tb", "ltr", "row", 6.0, 3.0),
        ("horizontal-tb", "rtl", "column", 96.0, 3.0),
    ] {
        for (style, expected_x, expected_y) in [
            ("margin:3px 4px 5px 6px", x, y),
            ("margin:auto", if x == 96.0 { 100.0 } else { 0.0 }, if y == 55.0 { 60.0 } else { 0.0 }),
        ] {
            let mut doc = parse_html(&format!("<div id=box style='position:relative;display:flex;writing-mode:{writing};direction:{direction};flex-direction:{flex};width:120px;height:80px;padding:7px;border:3px solid'><div id=child style='position:absolute;width:20px;height:20px;{style}'></div></div>"));
            let mut engine = LayoutEngine::new();
            for _ in 0..2 {
                engine.layout(&mut doc, 400.0);
                let container = crate::dom::query_selector(&doc.root, "#box").unwrap();
                let child = crate::dom::query_selector(&doc.root, "#child").unwrap();
                assert_eq!(child.layout.border_rect.x - container.layout.content_rect.x, expected_x, "{writing}/{direction}/{flex}/{style}");
                assert_eq!(child.layout.border_rect.y - container.layout.content_rect.y, expected_y, "{writing}/{direction}/{flex}/{style}");
            }
        }
        let doc = parse_and_layout(&format!("<div id=box style='position:relative;display:flex;writing-mode:{writing};direction:{direction};flex-direction:{flex};justify-content:center;align-items:center;width:120px;height:80px;padding:7px;border:3px solid'><div id=child style='position:absolute;left:22px;top:12px;width:20px;height:20px'></div></div>"), 400.0);
        let container = crate::dom::query_selector(&doc.root, "#box").unwrap();
        let child = crate::dom::query_selector(&doc.root, "#child").unwrap();
        assert_eq!(child.layout.border_rect.x - container.layout.padding_rect.x, 22.0, "explicit left: {writing}/{direction}/{flex}");
        assert_eq!(child.layout.border_rect.y - container.layout.padding_rect.y, 12.0, "explicit top: {writing}/{direction}/{flex}");
    }
}

#[test]
fn flex_gaps_follow_logical_axes_in_vertical_writing() {
    for (writing, flex, pixels, percent) in [
        ("horizontal-tb", "row", 11.0, 12.0),
        ("horizontal-tb", "row-reverse", 11.0, 12.0),
        ("horizontal-tb", "column", 7.0, 16.0),
        ("horizontal-tb", "column-reverse", 7.0, 16.0),
        ("vertical-rl", "row", 11.0, 8.0),
        ("vertical-rl", "row-reverse", 11.0, 8.0),
        ("vertical-rl", "column", 7.0, 24.0),
        ("vertical-rl", "column-reverse", 7.0, 24.0),
        ("vertical-lr", "row", 11.0, 8.0),
        ("vertical-lr", "row-reverse", 11.0, 8.0),
        ("vertical-lr", "column", 7.0, 24.0),
        ("vertical-lr", "column-reverse", 7.0, 24.0),
    ] {
        for direction in ["ltr", "rtl"] {
            for (gaps, expected) in [
                ("column-gap:11px;row-gap:7px", pixels),
                ("column-gap:10%;row-gap:20%", percent),
            ] {
                let mut doc = parse_html(&format!("<div style='display:flex;writing-mode:{writing};direction:{direction};flex-direction:{flex};width:120px;height:80px;{gaps}'><div id=first style='width:20px;height:20px;flex:none'></div><div id=second style='width:20px;height:20px;flex:none'></div></div>"));
                let mut engine = LayoutEngine::new();
                for _ in 0..2 {
                    engine.layout(&mut doc, 400.0);
                    let a = crate::dom::query_selector(&doc.root, "#first").unwrap().layout.border_rect;
                    let b = crate::dom::query_selector(&doc.root, "#second").unwrap().layout.border_rect;
                    let distance = (a.x - b.x).abs() + (a.y - b.y).abs();
                    assert_eq!(distance, 20.0 + expected, "{writing}/{direction}/{flex}/{gaps}");
                }
            }
        }
    }
}

#[test]
fn wrapped_flex_line_gaps_follow_logical_cross_axes() {
    for (writing, flex, width, height, pixels, percent) in [
        ("horizontal-tb", "row", 35, 120, 7.0, 24.0),
        ("horizontal-tb", "column", 120, 35, 11.0, 12.0),
        ("vertical-rl", "row", 120, 35, 7.0, 24.0),
        ("vertical-rl", "column", 35, 120, 11.0, 12.0),
        ("vertical-lr", "row", 120, 35, 7.0, 24.0),
        ("vertical-lr", "column", 35, 120, 11.0, 12.0),
    ] {
        for (gaps, expected) in [
            ("column-gap:11px;row-gap:7px", pixels),
            ("column-gap:10%;row-gap:20%", percent),
        ] {
            let doc = parse_and_layout(&format!("<div style='display:flex;flex-wrap:wrap;align-content:flex-start;writing-mode:{writing};flex-direction:{flex};width:{width}px;height:{height}px;{gaps}'><div id=first style='width:20px;height:20px;flex:none'></div><div id=second style='width:20px;height:20px;flex:none'></div></div>"), 400.0);
            let a = crate::dom::query_selector(&doc.root, "#first").unwrap().layout.border_rect;
            let b = crate::dom::query_selector(&doc.root, "#second").unwrap().layout.border_rect;
            let distance = (a.x - b.x).abs() + (a.y - b.y).abs();
            assert_eq!(distance, 20.0 + expected, "{writing}/{flex}/{gaps}");
        }
    }
}

#[test]
fn positioned_flex_static_axes_preserve_explicit_insets_and_axis_margins() {
    for writing in ["horizontal-tb", "vertical-rl", "vertical-lr"] {
        for direction in ["ltr", "rtl"] {
            for flex in ["row", "row-reverse", "column", "column-reverse"] {
                for (insets, x, y) in [
                    ("left:22px", 15.0, 30.0),
                    ("right:18px", 89.0, 30.0),
                    ("top:12px", 50.0, 5.0),
                    ("bottom:14px", 50.0, 53.0),
                    ("left:22px;right:18px;margin:auto", 52.0, 30.0),
                    ("top:12px;bottom:14px;margin:auto", 50.0, 29.0),
                ] {
                    let mut doc = parse_html(&format!("<div id=box style='position:relative;display:flex;writing-mode:{writing};direction:{direction};flex-direction:{flex};justify-content:center;align-items:center;width:120px;height:80px;padding:7px;border:3px solid'><div id=child style='position:absolute;width:20px;height:20px;{insets}'></div></div>"));
                    let mut engine = LayoutEngine::new();
                    for _ in 0..2 {
                        engine.layout(&mut doc, 400.0);
                        let container = crate::dom::query_selector(&doc.root, "#box").unwrap();
                        let child = crate::dom::query_selector(&doc.root, "#child").unwrap();
                        assert_eq!(child.layout.border_rect.x - container.layout.content_rect.x, x, "{writing}/{direction}/{flex}/{insets}");
                        assert_eq!(child.layout.border_rect.y - container.layout.content_rect.y, y, "{writing}/{direction}/{flex}/{insets}");
                    }
                }
            }
        }
    }
}

#[test]
fn positioned_flex_safe_cross_alignment_follows_logical_start_and_self_override() {
    for (writing, direction, flex, x, y, safe_x, safe_y) in [
        ("horizontal-tb", "ltr", "row", 0.0, -10.0, 0.0, 0.0),
        ("horizontal-tb", "rtl", "column", -20.0, 0.0, -40.0, 0.0),
        ("vertical-rl", "ltr", "row", -20.0, 0.0, -40.0, 0.0),
        ("vertical-lr", "ltr", "row", -20.0, 0.0, 0.0, 0.0),
        ("vertical-rl", "ltr", "column", -40.0, -10.0, -40.0, 0.0),
        ("vertical-rl", "rtl", "column", -40.0, -10.0, -40.0, -20.0),
    ] {
        for (parent, own, expected_x, expected_y) in [
            ("center", "auto", x, y),
            ("safe center", "auto", x, y),
            ("center", "safe center", safe_x, safe_y),
            ("safe center", "unsafe center", x, y),
        ] {
            let doc = parse_and_layout(&format!("<div id=box style='position:relative;display:flex;writing-mode:{writing};direction:{direction};flex-direction:{flex};justify-content:flex-start;align-items:{parent};width:120px;height:80px'><div id=child style='position:absolute;width:160px;height:100px;align-self:{own}'></div></div>"), 400.0);
            let container = crate::dom::query_selector(&doc.root, "#box").unwrap();
            let child = crate::dom::query_selector(&doc.root, "#child").unwrap();
            assert_eq!(child.layout.border_rect.x - container.layout.content_rect.x, expected_x, "{writing}/{direction}/{flex}/{parent}/{own}");
            assert_eq!(child.layout.border_rect.y - container.layout.content_rect.y, expected_y, "{writing}/{direction}/{flex}/{parent}/{own}");
        }
    }
    for (writing, expected_x, expected_y) in [
        ("horizontal-tb", 0.0, -7.0),
        ("vertical-rl", -33.0, 0.0),
        ("vertical-lr", -7.0, 0.0),
    ] {
        let doc = parse_and_layout(&format!("<div id=box style='position:relative;display:flex;writing-mode:{writing};justify-content:flex-start;width:120px;height:80px;padding:7px'><div id=child style='position:absolute;width:160px;height:100px;align-self:safe center'></div></div>"), 400.0);
        let container = crate::dom::query_selector(&doc.root, "#box").unwrap();
        let child = crate::dom::query_selector(&doc.root, "#child").unwrap();
        assert_eq!(child.layout.border_rect.x - container.layout.content_rect.x, expected_x, "{writing}");
        assert_eq!(child.layout.border_rect.y - container.layout.content_rect.y, expected_y, "{writing}");
    }
}

#[test]
fn size_containment_auto_height_follows_the_physical_inline_axis() {
    for display in ["block", "flow-root", "inline-block", "flex", "inline-flex", "grid", "inline-grid"] {
        for writing in ["horizontal-tb", "vertical-rl", "vertical-lr"] {
            for containment in ["contain:inline-size", "container-type:inline-size", "contain:size"] {
                for contents in ["<div style='height:60px;width:80px'></div>", "text"] {
                    let html = format!("<style>body{{margin:0}}#box{{display:{display};writing-mode:{writing};{containment};width:120px;contain-intrinsic-height:23px;font:10px Arial;line-height:20px}}</style><div id=box>{contents}</div>");
                    let mut doc = parse_html(&html);
                    let mut engine = LayoutEngine::new();
                    for _ in 0..2 {
                        engine.layout(&mut doc, 400.0);
                        let node = crate::dom::query_selector(&doc.root, "#box").unwrap();
                        assert_eq!(node.layout.content_rect.w, 120.0, "definite width: {display}/{writing}/{containment}");
                        if writing != "horizontal-tb" || containment == "contain:size" {
                            assert_eq!(node.layout.content_rect.h, 23.0, "{display}/{writing}/{containment}/{contents}");
                        } else if contents != "text" {
                            assert_eq!(node.layout.content_rect.h, 60.0, "{display}/{writing}/{containment}");
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn contained_height_keeps_definite_sizes_and_min_max_constraints() {
    for display in ["block", "inline-block", "flex", "grid"] {
        for (size, expected) in [("height:45px", 45.0), ("min-height:35px", 35.0), ("max-height:15px", 15.0)] {
            let doc = parse_and_layout(&format!("<div id=box style='display:{display};contain:size;contain-intrinsic-height:23px;width:120px;{size}'>text</div>"), 400.0);
            let node = crate::dom::query_selector(&doc.root, "#box").unwrap();
            assert_eq!(node.layout.content_rect.h, expected, "{display}/{size}");
        }
    }
}

#[test]
fn anonymous_blocks_only_inherit_inherited_properties() {
    let mut parent = WebCore::new("section");
    let style = std::sync::Arc::make_mut(&mut parent.style);
    apply_property(style, "color", "red");
    apply_property(style, "font-size", "24px");
    apply_property(style, "opacity", "0.5");
    apply_property(style, "overflow", "hidden");
    apply_property(style, "transform", "translateX(10px)");
    apply_property(style, "contain", "style paint");
    style.before_content = "must not duplicate".into();
    let mut block = WebCore::new("div");
    std::sync::Arc::make_mut(&mut block.style).box_.display = Display::Block;
    let mut inline = WebCore::new("span");
    inline.text = "text".into();
    parent.children.extend([block, inline]);
    crate::layout::block::wrap_mixed_children_in_anonymous_blocks(&mut parent);
    let anon = parent
        .children
        .iter()
        .find(|node| node.tag == "anonymous-block")
        .unwrap();
    assert_eq!(anon.style.text.color, parent.style.text.color);
    assert_eq!(anon.style.font.font_size, parent.style.font.font_size);
    assert_eq!(anon.style.effects.opacity, ComputedStyle::default().effects.opacity);
    assert_eq!(anon.style.box_.overflow_x, Overflow::Visible);
    assert!(!anon.style.box_.contain_style && !anon.style.box_.contain_paint);
    assert!(anon.style.before_content.is_empty());
    assert_eq!(anon.style.effects.transform, ComputedStyle::default().effects.transform);
}

#[test]
fn anonymous_block_cleanup_handles_deep_trees_without_recursion() {
    let mut root = WebCore::new("leaf");
    for i in 0..4096 {
        if i % 3 == 0 {
            let mut wrapper = WebCore::new("anonymous-block");
            wrapper.children.push(root);
            root = wrapper;
        }
        let mut parent = WebCore::new("section");
        parent.children.push(root);
        root = parent;
    }
    crate::layout::block::unwrap_all_anonymous_blocks(&mut root);
    let mut count = 0;
    // Consume the chain iteratively as well; recursive drop is not under test.
    while let Some(child) = root.children.pop() {
        assert_eq!(root.tag, "section");
        count += 1;
        root = child;
    }
    assert_eq!(count, 4096);
    assert_eq!(root.tag, "leaf");
}

#[test]
fn rtl_table_columns_and_spanning_cells_follow_direction() {
    for collapse in ["separate", "collapse"] {
        let page = |direction| {
            format!(
                "<style>body{{margin:0}}table{{direction:{direction};width:300px;table-layout:fixed;border-collapse:{collapse};border-spacing:4px}}td{{padding:0;height:20px}}</style><table id=t><tr><td id=a>A</td><td id=b>B</td><td id=c>C</td></tr><tr><td id=span colspan=2>Span</td><td id=d>D</td></tr></table>"
            )
        };
        let ltr = parse_and_layout(&page("ltr"), 600.0);
        let rtl = parse_and_layout(&page("rtl"), 600.0);
        let get = |root: &WebCore, id: &str| {
            crate::dom::query_selector(root, &format!("#{id}"))
                .unwrap()
                .layout
                .border_rect
        };
        let table = get(&rtl.root, "t");
        for id in ["a", "b", "c", "span", "d"] {
            let left = get(&ltr.root, id);
            let right = get(&rtl.root, id);
            assert!((left.w - right.w).abs() < 0.1);
            assert!(
                (right.x - (table.x + table.w - (left.x - get(&ltr.root, "t").x) - left.w)).abs()
                    < 0.1,
                "{collapse} {id}: {left:?} -> {right:?}"
            );
        }
    }
}

#[test]
fn block_height_limits_respect_box_sizing_including_columns() {
    for columns in ["", "columns:2"] {
        for (sizing, expected_min, expected_max) in [
            ("border-box", 58.0, 60.0), ("content-box", 92.0, 94.0),
        ] {
            let html = format!("<style>body{{margin:0}}section{{width:200px;box-sizing:{sizing};padding:19px 0 15px;{columns}}}\
                #minimum{{height:50px;min-height:58px}}#maximum{{height:100px;max-height:60px}}\
                #conflict{{height:100px;min-height:58px;max-height:40px}}</style>\
                <section id=minimum><div>x</div></section><section id=maximum><div>x</div></section>\
                <section id=conflict><div>x</div></section>");
            let doc = parse_and_layout(&html, 800.0);
            for (id, expected) in [("minimum", expected_min), ("maximum", expected_max), ("conflict", expected_min)] {
                let rect = crate::dom::query_selector(&doc.root, &format!("#{id}"))
                    .unwrap().layout.border_rect;
                assert!((rect.h - expected).abs() < 0.1, "{columns} {sizing} {id}: {rect:?}");
            }
        }
    }
}

#[test]
fn floated_toolbar_keeps_nested_float_and_atomic_items_on_one_line() {
    let mut renderer = crate::Renderer::new();
    let html = "<style>body{margin:0}#outer{float:right}#label{display:inline-block;width:70px;height:20px}\
        #bar{float:right}#bar span{display:inline-block;height:20px}\
        #a{width:50px}#b{width:230px}#c{width:50px}</style>\
        <div id=outer><span id=label>Label</span><div id=bar><span id=a>A</span><span id=b>B</span><span id=c>C</span></div></div>";
    let mut doc = renderer.load_html_vp(html, 800.0, 400.0);
    for _ in 0..3 {
        renderer.layout_engine().layout(&mut doc, 800.0);
        let get = |id: &str| crate::dom::query_selector(&doc.root, &format!("#{id}"))
            .unwrap().layout.border_rect;
        let bar = get("bar");
        let outer = get("outer");
        assert!((bar.w - 330.0).abs() < 0.1, "bar: {bar:?}");
        assert!((outer.w - 400.0).abs() < 0.1, "outer: {outer:?}");
        assert!((get("a").y - get("b").y).abs() < 0.1);
        assert!((get("b").y - get("c").y).abs() < 0.1);
        assert!((get("label").y - bar.y).abs() < 0.1);
    }
}

#[test]
fn floated_auto_table_keeps_inline_images_on_one_max_content_line() {
    let mut renderer = crate::Renderer::new();
    let icon = "<span><a><img width=20 height=20></a></span>";
    let html = format!(
        "<style>body{{direction:rtl;font:14px/1.6 Arial}}table{{float:left}}td{{text-align:center}}</style><table><tr><td id=icons>{icon}<span>&nbsp;</span>{icon}<span>&nbsp;</span>{icon}<span>&nbsp;</span>{icon}</td></tr></table>"
    );
    let doc = renderer.load_html(&html, 800.0);
    let cell = crate::dom::query_selector(&doc.root, "#icons").unwrap();
    assert_eq!(
        cell.layout.line_cache.len(),
        1,
        "max-content table must not wrap its icons: {:?}",
        cell.layout
    );
}

#[test]
fn subgrid_row_placement_cannot_create_implicit_tracks() {
    let doc = parse_and_layout(
        "<style>body{margin:0}#parent{display:grid;width:200px;grid-template-rows:40px}#sub{display:grid;grid-template-rows:subgrid}#child{grid-row:2 / 7}</style><div id=parent><div id=sub><div id=child>Item</div></div></div>",
        800.0,
    );
    let sub = crate::dom::query_selector(&doc.root, "#sub").unwrap();
    let child = crate::dom::query_selector(&doc.root, "#child").unwrap();
    assert!((child.layout.border_rect.y - sub.layout.content_rect.y).abs() < 0.1);
    assert!(child.layout.border_rect.h <= sub.layout.content_rect.h + 0.1);
}

#[test]
fn single_row_select_uses_intrinsic_label_width_and_flex_stretch() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<style>body{margin:0}section{display:flex;height:40px;width:300px}select{appearance:none;padding:0 20px;border:0;font:12px/16px sans-serif}</style><section><select id=s size=1><option>All Categories</option></select></section>", 800.0);
    let select = crate::dom::query_selector(&doc.root, "#s").unwrap();
    assert!(select.style.box_.height.is_auto());
    assert!(select.style.box_.width.is_auto());
    assert!(
        (select.layout.border_rect.h - 40.0).abs() < 0.1,
        "{:?}",
        select.layout.border_rect
    );
    assert!(
        select.layout.border_rect.w > 70.0 && select.layout.border_rect.w < 150.0,
        "{:?}",
        select.layout.border_rect
    );
}

#[test]
fn block_align_content_centers_contents_as_a_unit() {
    for (alignment, offset) in [("center", 30.0), ("end", 60.0), ("space-around", 30.0)] {
        let doc = parse_and_layout(
            &format!(
                "<style>body{{margin:0}}#box{{height:100px;align-content:{alignment}}}#box div{{height:20px}}</style><section id=box><div id=a></div><div id=b></div></section>"
            ),
            800.0,
        );
        let get = |id: &str| {
            find_box(&doc.root, &|b| {
                b.attributes.get("id").is_some_and(|v| v == id)
            })
            .unwrap()
            .layout
            .border_rect
        };
        assert!(
            (get("a").y - get("box").y - offset).abs() < 0.1,
            "{alignment}"
        );
        assert!((get("b").y - get("a").y - 20.0).abs() < 0.1);
    }
    let doc = parse_and_layout(
        "<style>body{margin:0}button{display:block;width:160px;height:44px;padding:0;border:0}span{display:block;height:20px}</style><button id=box><span id=label>Search</span></button>",
        800.0,
    );
    let button = crate::dom::query_selector(&doc.root, "#box").unwrap();
    let label = crate::dom::query_selector(&doc.root, "#label").unwrap();
    assert!((label.layout.border_rect.y - button.layout.content_rect.y - 12.0).abs() < 0.1);
}

#[test]
fn button_label_wraps_by_default_in_narrow_container() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<style>body{margin:0}.parent{width:2px}button{display:flex;padding:0;border:0}span{display:flex;min-width:50px;height:40px;align-items:center}i{width:12px;flex-shrink:0}</style><div class=parent><button id=b><span id=label>Shop by category</span><i></i></button></div>", 800.0);
    let button = crate::dom::query_selector(&doc.root, "#b").unwrap();
    let label = crate::dom::query_selector(&doc.root, "#label").unwrap();
    assert_eq!(label.style.text.white_space, WhiteSpace::Normal);
    assert!(
        button.layout.border_rect.w >= 62.0 && button.layout.border_rect.w < 100.0,
        "{:?}",
        button.layout.border_rect
    );
}

#[test]
fn auto_width_flex_button_uses_fit_content_instead_of_parent_width() {
    for width in [2, 400] {
        let doc = parse_and_layout(
            &format!(
                "<style>body{{margin:0}}.parent{{width:{width}px;margin-left:100px}}\
             button{{display:flex;justify-content:flex-end;padding:0;border:0;min-width:0}}\
             span{{width:50px;flex-shrink:0}}i{{width:12px;flex-shrink:0}}</style>\
             <div class=parent><button id=button><span>Label</span><i></i></button></div>"
            ),
            800.0,
        );
        let button = find_box(&doc.root, &|b| {
            b.attributes.get("id").is_some_and(|v| v == "button")
        })
        .unwrap();
        assert!(
            (button.layout.content_rect.w - 62.0).abs() < 0.1,
            "parent {width}: {:?}",
            button.layout.content_rect
        );
        let label = find_box(button, &|b| b.tag == "span").unwrap();
        assert!((label.layout.border_rect.x - button.layout.content_rect.x).abs() < 0.1);
    }
}

#[test]
fn blockified_button_intrinsics_do_not_depend_on_previous_geometry() {
    for label in ["Add Tree", "<span>Add</span> Tree"] {
        let mut doc = parse(&format!(
            "<style>#button{{display:block;white-space:normal;padding:6px 12px;border:1px solid}}</style>\
             <button id='button'>{label}</button>"
        ));
        let mut engine = LayoutEngine::new();
        let button = find_box(&doc.root, &|b| {
            b.attributes.get("id").is_some_and(|v| v == "button")
        })
        .unwrap();
        let cold_min = engine.min_content_width(button, 16.0, 16.0);
        let cold_max = engine.max_content_width(button, 16.0, 16.0);
        assert!(
            cold_min > 0.0 && cold_max > cold_min,
            "{label}: {cold_min}, {cold_max}"
        );
        engine.layout(&mut doc, 600.0);
        let button = find_box(&doc.root, &|b| {
            b.attributes.get("id").is_some_and(|v| v == "button")
        })
        .unwrap();
        assert!((engine.min_content_width(button, 16.0, 16.0) - cold_min).abs() < 0.1);
        assert!((engine.max_content_width(button, 16.0, 16.0) - cold_max).abs() < 0.1);
    }
}

#[test]
fn nested_collapsed_bottom_margin_preserves_metadata_height() {
    for direction in ["ltr", "rtl"] {
        let html = format!(
            "<style>*{{margin:0;padding:0}}body{{direction:{direction}}}\
             li{{list-style:none}}#author{{height:26px;padding-bottom:24px}}\
             #date{{height:20px}}#reading{{height:20px;margin:8px 0 16px}}</style>\
             <section id='metadata'><ul><li id='author'>Author</li>\
             <li><div id='date'>Date</div></li>\
             <li><div id='reading'>Reading time</div></li></ul></section>\
             <p id='intro'>Opening paragraph</p>"
        );
        let doc = parse_and_layout(&html, 600.0);
        let get = |id: &str| {
            find_box(&doc.root, &|b| {
                b.attributes.get("id").is_some_and(|v| v == id)
            })
            .unwrap()
            .layout
            .border_rect
        };
        let metadata = get("metadata");
        let reading = get("reading");
        let intro = get("intro");
        assert!((metadata.h - 98.0).abs() < 0.1, "{direction}: {metadata:?}");
        assert!(
            (intro.y - reading.bottom() - 16.0).abs() < 0.1,
            "{direction}: reading={reading:?}, intro={intro:?}"
        );
    }
}

#[test]
fn flex_items_reserve_min_width_of_percentage_width_children() {
    let doc = parse_and_layout(
        "<style>*{margin:0;padding:0}ul{display:flex;width:500px;list-style:none}\
         li>a{display:flex;width:100%;min-width:80px}</style>\
         <ul><li id='one'><a>Home</a></li><li id='two'><a>Jobs</a></li></ul>",
        500.0,
    );
    let one = find_box(&doc.root, &|b| {
        b.attributes.get("id").is_some_and(|id| id == "one")
    })
    .unwrap();
    let two = find_box(&doc.root, &|b| {
        b.attributes.get("id").is_some_and(|id| id == "two")
    })
    .unwrap();
    assert!(
        one.layout.border_rect.w >= 80.0,
        "{:?}",
        one.layout.border_rect
    );
    assert!(two.layout.border_rect.x - one.layout.border_rect.x >= 80.0);
}

#[test]
fn stretch_width_fills_margin_box_and_supports_vendor_aliases() {
    for width in ["stretch", "-webkit-fill-available", "-moz-available"] {
        let html = format!(
            "<style>*{{margin:0;padding:0;box-sizing:border-box}}</style>\
             <div style='width:216px;display:grid'>\
               <div id='cover' style='grid-area:1 / -1;justify-self:start;width:{width};\
                 margin-left:16px;padding:4px;border:2px solid;height:56px'></div>\
             </div>"
        );
        let doc = parse_and_layout(&html, 400.0);
        let cover = find_box(&doc.root, &|b| {
            b.attributes.get("id").is_some_and(|id| id == "cover")
        })
        .unwrap();
        assert!(
            (cover.layout.border_rect.w - 200.0).abs() < 1.0,
            "{width}: {:?}",
            cover.layout.border_rect
        );
    }
}

#[test]
fn logical_corner_radii_follow_direction_after_cascade() {
    let doc = parse_and_layout(
        "<style>*{margin:0;padding:0}\
         #ltr,#rtl{width:100px;height:40px;border-start-start-radius:99px;\
           border-start-end-radius:15px;border-end-start-radius:8px;border-end-end-radius:4px}\
         #rtl{direction:rtl}</style><div id='ltr'></div><div id='rtl'></div>",
        200.0,
    );
    let ltr = find_box(&doc.root, &|b| {
        b.attributes.get("id").is_some_and(|id| id == "ltr")
    })
    .unwrap();
    let rtl = find_box(&doc.root, &|b| {
        b.attributes.get("id").is_some_and(|id| id == "rtl")
    })
    .unwrap();
    assert_eq!(ltr.style.border.border_top_left_radius, CssLength::Px(99.0));
    assert_eq!(ltr.style.border.border_top_right_radius, CssLength::Px(15.0));
    assert_eq!(rtl.style.border.border_top_right_radius, CssLength::Px(99.0));
    assert_eq!(rtl.style.border.border_top_left_radius, CssLength::Px(15.0));
    assert_eq!(rtl.style.border.border_bottom_right_radius, CssLength::Px(8.0));
}

#[test]
fn negative_text_indent_does_not_expand_hidden_logo_intrinsic_width() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(
        r#"
        <style>
        * { margin: 0; padding: 0; }
        #logo { display: inline-block; min-width: 64px; }
        #outer, #inner { display: block; }
        #inner { text-indent: -99999px; }
        </style>
        <div id="logo"><span id="outer"><span id="inner">Fox Nation</span></span></div>
        "#,
        1280.0,
    );
    let logo = find_box(&doc.root, &|b| {
        b.attributes.get("id").is_some_and(|id| id == "logo")
    })
    .unwrap();
    assert!((logo.layout.border_rect.w - 64.0).abs() < 1.0, "{logo:?}");
}

// ── Min-Height / Max-Height Parsing ───────────────────────────────────────────

#[test]
fn layoutadv_min_height_parsed() {
    let mut s = ComputedStyle::default();
    apply_property(&mut s, "min-height", "100px");
    assert_eq!(s.box_.min_height.resolve(16.0, 0.0, 16.0), 100.0);
}

#[test]
fn layoutadv_max_height_parsed() {
    let mut s = ComputedStyle::default();
    apply_property(&mut s, "max-height", "200px");
    assert_eq!(s.box_.max_height.resolve(16.0, 0.0, 16.0), 200.0);
}

#[test]
fn block_before_pseudo_on_flex_item_consumes_flow_height() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(
        r#"
        <style>
        * { margin: 0; padding: 0; box-sizing: border-box; }
        .bar { display: flex; width: 300px; }
        a { font: 16px/16px sans-serif; width: 200px; height: 40px; overflow: hidden; }
        a::before { content: attr(data-label); display: block; font: 10px/20px sans-serif; }
        </style>
        <div class="bar"><a id="promo" data-label="USA TODAY SPORTS">Draft. Trade. Win.</a></div>
        "#,
        320.0,
    );
    let promo = find_box(&doc.root, &|b| {
        b.attributes.get("id") == Some(&"promo".to_string())
    })
    .unwrap();
    let before = promo
        .children
        .iter()
        .find(|child| child.tag == "::before")
        .expect("block ::before on a flex item should materialize as a layout child");
    let text = find_box(promo, &|child| {
        child.tag == "#text" && child.text.contains("Draft. Trade. Win.")
    })
    .expect("authored link text should remain after generated label");
    assert!(
        text.layout.content_rect.y
            >= before.layout.content_rect.y + before.layout.content_rect.h - 0.5,
        "block ::before should occupy the first line before text; before={:?} text={:?}",
        before.layout.content_rect,
        text.layout.content_rect
    );
}

#[test]
fn negative_calc_padding_clamps_to_zero_used_value() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(
        r#"
        <style>
        * { margin: 0; padding: 0; box-sizing: border-box; }
        #logo { position: absolute; left: 0; top: 0; width: 100px; height: 20px;
                padding-left: calc(50% - 683px); }
        </style>
        <div id="logo">USA</div>
        "#,
        1365.0,
    );
    let logo = find_box(&doc.root, &|b| {
        b.attributes.get("id") == Some(&"logo".to_string())
    })
    .unwrap();
    assert_eq!(logo.layout.resolved_pad_left, 0.0);
    assert!(
        logo.layout.content_rect.x >= 0.0,
        "negative used padding must not pull content before the containing block: {:?}",
        logo.layout.content_rect
    );
}

#[test]
fn absolute_auto_width_shrinks_to_explicit_child_width() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(
        r##"
        <style>
        * { margin: 0; padding: 0; box-sizing: border-box; }
        .header { position: relative; width: 600px; }
        .branding { position: absolute; left: 24px; top: 0; z-index: 10; }
        .branding h1 { margin: 0; }
        .branding a { display: block; width: 96px; height: 96px; }
        nav { margin-left: 120px; height: 50px; }
        </style>
        <div class="header">
          <div class="branding"><h1><a href="#">Logo</a></h1></div>
          <nav><a href="#menu">Menu</a></nav>
        </div>
        "##,
        600.0,
    );
    let branding = find_box(&doc.root, &|b| {
        b.attributes
            .get("class")
            .is_some_and(|class| class == "branding")
    })
    .unwrap();
    let intrinsic = LayoutEngine::new().max_content_width(branding, 16.0, 16.0);
    let h1 = find_box(branding, &|b| b.tag == "h1").unwrap();
    let h1_width = LayoutEngine::new().max_content_width(h1, 16.0, 16.0);
    assert!(
        (intrinsic - 96.0).abs() <= 1.0,
        "intrinsic width: {intrinsic}, h1: {h1_width}"
    );
    assert!(
        (branding.layout.border_rect.w - 96.0).abs() <= 1.0,
        "absolute auto width should shrink to its child: {:?}",
        branding.layout.border_rect
    );
}

#[test]
fn whitespace_only_inline_list_drops_measurement_extent_but_preserves_preformatted_text() {
    let mut doc = parse_html(r#"<!doctype html><style>body{margin:0} #empty{display:inline;margin-bottom:16px;padding-left:32px}</style>
        <footer><a>Careers</a><ul id=empty>\n  </ul></footer>"#);
    let id = doc.get_element_by_id("empty").unwrap();
    // Simulate intrinsic measurement coordinates, which must not become page overflow.
    let node = doc.find_webcore_mut(id).unwrap();
    node.children[0].text = "\n  ".into();
    node.layout.content_rect = Rect::new(1600.0, 19000.0, 600.0, 0.0);
    node.layout.margin_rect = Rect::new(1600.0, 19000.0, 600.0, 16.0);
    LayoutEngine::new().layout(&mut doc, 800.0);
    assert!(crate::types::Document::scroll_height(&doc.root) < 100.0);
    assert!(doc.find_webcore(id).unwrap().layout.margin_rect.y < 100.0);
    for (mode, text) in [("pre", "  "), ("pre-wrap", "\n"), ("break-spaces", "  "), ("pre-line", "\n"), ("normal", "\u{a0}")] {
        let mut preserved = parse_html(&format!("<div><span id=kept style='white-space:{mode}'>{text}</span></div>"));
        LayoutEngine::new().layout(&mut preserved, 800.0);
        let kept = preserved.find_webcore(preserved.get_element_by_id("kept").unwrap()).unwrap();
        assert!(kept.layout.content_rect.w > 0.0 || kept.layout.content_rect.h > 0.0,
            "{mode} must keep meaningful whitespace: {:?}", kept.layout.content_rect);
    }
}

#[test]
fn empty_inline_custom_element_drops_stale_geometry_when_parent_has_no_items() {
    fn find_mut<'a>(node: &'a mut WebCore, tag: &str) -> Option<&'a mut WebCore> {
        if node.tag == tag {
            return Some(node);
        }
        for child in &mut node.children {
            if let Some(found) = find_mut(child, tag) {
                return Some(found);
            }
        }
        None
    }

    let mut doc = parse_html(
        r#"<style>
             body { margin: 0; }
             #box { display: block; width: 200px; height: auto; }
           </style>
           <div id="box"><x-search></x-search></div>"#,
    );
    {
        let custom = find_mut(&mut doc.root, "x-search").expect("custom element");
        custom.layout.content_rect = Rect::new(25000.0, -8000.0, 0.0, 0.0);
        custom.layout.padding_rect = custom.layout.content_rect;
        custom.layout.border_rect = custom.layout.content_rect;
        custom.layout.margin_rect = custom.layout.content_rect;
    }

    LayoutEngine::new().layout(&mut doc, 320.0);

    let box_node = find_box(&doc.root, &|b| {
        b.attributes.get("id") == Some(&"box".to_string())
    })
    .expect("parent box");
    let custom = find_box(&doc.root, &|b| b.tag == "x-search").expect("custom element");

    assert!(
        (custom.layout.content_rect.x - box_node.layout.content_rect.x).abs() < 0.5,
        "empty inline custom element should be reset to its current parent x, got child={:?} parent={:?}",
        custom.layout.content_rect,
        box_node.layout.content_rect
    );
    assert!(
        (custom.layout.content_rect.y - box_node.layout.content_rect.y).abs() < 0.5,
        "empty inline custom element should not retain stale far-away y, got child={:?} parent={:?}",
        custom.layout.content_rect,
        box_node.layout.content_rect
    );
}

#[test]
fn margin_trim_block_start_removes_first_child_margin() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(
        r#"
        <style>
        * { margin: 0; padding: 0; box-sizing: border-box; }
        .box { margin-trim: block-start; border: 1px solid black; width: 100px; }
        .child { margin-top: 20px; height: 10px; }
        </style>
        <div class="box"><div id="child" class="child"></div></div>
        "#,
        200.0,
    );
    let parent = find_box(&doc.root, &|b| {
        b.tag == "div" && b.attributes.get("class") == Some(&"box".to_string())
    })
    .unwrap();
    let child = find_box(&doc.root, &|b| {
        b.attributes.get("id") == Some(&"child".to_string())
    })
    .unwrap();
    assert!(
        (child.layout.border_rect.y - parent.layout.content_rect.y).abs() < 0.5,
        "first child top margin should be trimmed at the parent's block-start edge"
    );
}

#[test]
fn margin_trim_block_end_removes_last_child_margin_from_parent_height() {
    let mut renderer = crate::Renderer::new();
    let without_trim = renderer.load_html(
        r#"
        <style>
        * { margin: 0; padding: 0; box-sizing: border-box; }
        .box { border: 1px solid black; width: 100px; }
        .child { height: 10px; margin-bottom: 20px; }
        </style>
        <div class="box"><div class="child"></div></div>
        "#,
        200.0,
    );
    let with_trim = renderer.load_html(
        r#"
        <style>
        * { margin: 0; padding: 0; box-sizing: border-box; }
        .box { margin-trim: block-end; border: 1px solid black; width: 100px; }
        .child { height: 10px; margin-bottom: 20px; }
        </style>
        <div class="box"><div class="child"></div></div>
        "#,
        200.0,
    );
    let normal = find_box(&without_trim.root, &|b| {
        b.tag == "div" && b.attributes.get("class") == Some(&"box".to_string())
    })
    .unwrap();
    let trimmed = find_box(&with_trim.root, &|b| {
        b.tag == "div" && b.attributes.get("class") == Some(&"box".to_string())
    })
    .unwrap();
    assert!(
        normal.layout.border_rect.h - trimmed.layout.border_rect.h > 15.0,
        "block-end trimming should remove the last child bottom margin from parent height; normal={} trimmed={}",
        normal.layout.border_rect.h,
        trimmed.layout.border_rect.h
    );
}

#[test]
fn inline_replaced_image_uses_percent_width_and_css_aspect_ratio() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(
        r#"
        <style>
        * { box-sizing: border-box; }
        .wrap { width: 320px; }
        img { width: 100%; aspect-ratio: 16 / 9; display: inline; }
        </style>
        <div class="wrap"><a><img id="pic" src=""></a></div>
        "#,
        800.0,
    );
    let img = find_box(&doc.root, &|b| {
        b.tag == "img" && b.attributes.get("id") == Some(&"pic".to_string())
    })
    .unwrap();
    assert!(
        (img.layout.border_rect.w - 320.0).abs() < 0.5,
        "inline replaced image should use the containing width; got {}, computed width={:?}, last containing width={}",
        img.layout.border_rect.w,
        img.style.box_.width,
        img.layout.last_containing_width,
    );
    assert!(
        (img.layout.border_rect.h - 180.0).abs() < 0.5,
        "inline replaced image should transfer height from aspect-ratio; got {}, ratio={:?}, auto={}, height={:?}, alt-flow={}, CSS replacement={}",
        img.layout.border_rect.h, img.style.box_.aspect_ratio, img.style.box_.aspect_ratio_auto,
        img.style.box_.height, img.uses_html_image_alt_flow(), img.has_css_replacement_image()
    );
}

#[test]
fn pending_inline_image_uses_author_ratio_before_metadata() {
    for (ratio,expected) in [("16 / 9",180.0),("auto 2 / 1",160.0)] {
        for source in ["src=''", "src='memory:ratio-pending'", "src='' alt=''"] {
            let mut doc = crate::parse_html(&format!("<!doctype html><style>\
                body{{margin:0}}.wrap{{width:320px}}img{{width:100%;aspect-ratio:{ratio};display:inline}}\
                </style><div class=wrap><a><img id=pic {source}></a></div>"));
            let mut engine = crate::layout::LayoutEngine::new();
            engine.layout(&mut doc,800.0);
            let id = doc.get_element_by_id("pic").unwrap();
            let image = doc.find_webcore(id).unwrap();
            assert_eq!((image.image_width,image.image_height),(0,0));
            assert!((image.layout.border_rect.w-320.0).abs()<0.01,"{source}/{ratio}");
            assert!((image.layout.border_rect.h-expected).abs()<0.01,
                "{source}/{ratio}: {:?}",image.layout.border_rect);
        }
    }
}

#[test]
fn empty_source_inline_alternative_is_an_icon_and_text_box_without_a_fetch() {
    for (doctype,flow) in [("<!doctype html>",true),("",false)] {
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html_vp(&format!("{doctype}<style>\
            body{{margin:0;font:16px/24px sans-serif}}.wrap{{width:320px}}\
            img{{width:100%;aspect-ratio:16/9;display:inline}}</style>\
            <div class=wrap><a><img id=pic src='' alt='Alternative text'></a></div>\
            <div class=wrap><span id=reference>Alternative text</span></div>"),800.0,240.0);
        let image = doc.find_webcore(doc.get_element_by_id("pic").unwrap()).unwrap();
        assert!(image.image_load_failed && image.resolved_src.is_empty());
        assert!(!image.native_image_needs_request());
        assert_eq!(image.uses_html_image_alt_flow(),flow);
        if flow {
            // Chrome: one inline-block of the 16px icon and the text at the
            // image's line-height, ignoring the authored width and ratio.
            let reference = doc.find_webcore(doc.get_element_by_id("reference").unwrap()).unwrap();
            assert!((image.layout.border_rect.w-(reference.layout.border_rect.w+16.0)).abs()<0.01,
                "{:?} vs text {:?}",image.layout.border_rect,reference.layout.border_rect);
            assert!((image.layout.border_rect.h-24.0).abs()<0.01,
                "the line-height, not the authored aspect ratio: {:?}",image.layout.border_rect);
        } else {
            assert!((image.layout.border_rect.w-320.0).abs()<0.01);
            assert!((image.layout.border_rect.h-180.0).abs()<0.01);
        }
    }
}

#[test]
fn inline_replaced_control_keeps_explicit_size_inside_label() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(
        r#"<style>input { display:inline; box-sizing:border-box; width:80px; height:24px }</style>
           <label><input id="field" type="text"></label>"#,
        400.0,
    );
    let input = find_box(&doc.root, &|node| {
        node.tag == "input" && node.attributes.get("id") == Some(&"field".to_string())
    })
    .unwrap();
    assert!((input.layout.border_rect.w - 80.0).abs() < 0.5);
    assert!((input.layout.border_rect.h - 24.0).abs() < 0.5);
}

#[test]
fn inline_replaced_control_content_size_excludes_border_and_padding() {
    let doc = parse_and_layout(
        r#"<style>input { display:inline; box-sizing:content-box; width:80px;
            height:24px; border:2px solid; padding:3px 4px }</style>
            <label><input id=field type=text></label>"#,
        400.0,
    );
    let input = crate::dom::query_selector(&doc.root, "#field").unwrap();
    assert_eq!(input.layout.content_rect.w, 80.0);
    assert_eq!(input.layout.content_rect.h, 24.0);
    assert_eq!(input.layout.border_rect.w, 92.0);
    assert_eq!(input.layout.border_rect.h, 34.0);
}

#[test]
fn replaced_image_percent_height_in_auto_container_uses_intrinsic_ratio() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(
        r#"
        <!doctype html><style>
        * { margin: 0; padding: 0; box-sizing: border-box; }
        .card { width: 250px; }
        img { display: inline-block; width: 100%; height: 100%; }
        </style>
        <div class="card"><a><img id="pic" width="400" height="200"></a></div>
        "#,
        800.0,
    );
    let img = find_box(&doc.root, &|b| {
        b.tag == "img" && b.attributes.get("id") == Some(&"pic".to_string())
    })
    .unwrap();
    assert!(
        (img.layout.border_rect.w - 250.0).abs() < 0.5,
        "expected 250px image width, got {}",
        img.layout.border_rect.w
    );
    assert!(
        (img.layout.border_rect.h - 125.0).abs() < 0.5,
        "indefinite percentage height should preserve the image ratio; got {}",
        img.layout.border_rect.h
    );
}

#[test]
fn empty_image_ratio_uses_indefinite_percentage_but_not_definite_height() {
    for doctype in ["<!doctype html>", ""] {
        // The attribute ratio is `auto && <ratio>`, which sizes the content
        // box even under border-box (Chrome: 226/2 + 24 = 137). In quirks mode
        // the percentage skips the auto-height blocks up to the 400px viewport
        // (Chrome at 733px: 733, 376.5, 80, 733).
        let quirks = doctype.is_empty();
        for (parent_height, height, extra, expected_width, expected_height) in [
            ("", "100%", "", 250.0, if quirks { 400.0 } else { 125.0 }),
            ("", "calc(50% + 10px)", "", 250.0, if quirks { 210.0 } else { 125.0 }),
            ("height:80px", "100%", "", 250.0, 80.0),
            ("", "100%", "padding:10px;border:2px solid", 250.0, if quirks { 400.0 } else { 137.0 }),
            ("", "100%", "box-sizing:content-box;padding:10px;border:2px solid", 274.0,
                if quirks { 424.0 } else { 149.0 }),
        ] {
            let mut renderer = crate::Renderer::new();
            let doc = renderer.load_html_vp(&format!(r#"{doctype}<style>
                *{{margin:0;padding:0;box-sizing:border-box}}
                .card{{width:250px;{parent_height}}}
                img{{display:inline-block;width:100%;height:{height};{extra}}}
                </style><div class=card><a><img id=pic src='' width=400 height=200></a></div>"#),
                800.0, 400.0);
            let image = crate::dom::query_selector(&doc.root, "#pic").unwrap();
            assert!(image.image_load_failed);
            assert!((image.layout.border_rect.w - expected_width).abs() < 0.01,
                "{doctype}/{parent_height}/{height}/{extra}: {:?}", image.layout.border_rect);
            assert!((image.layout.border_rect.h - expected_height).abs() < 0.01,
                "{doctype}/{parent_height}/{height}/{extra}: {:?}", image.layout.border_rect);
        }
    }
}

#[test]
fn text_wrap_balance_rebalances_last_line_width() {
    let html = |wrap: &str| {
        format!(
            r#"
            <style>
            * {{ margin: 0; padding: 0; }}
            #box {{
                width: 165px;
                font: 16px monospace;
                text-wrap: {wrap};
            }}
            </style>
            <div id="box">aaaaaa aaaaaa aa aaaaaa aa</div>
            "#
        )
    };
    let mut renderer = crate::Renderer::new();
    let normal_doc = renderer.load_html(&html("wrap"), 400.0);
    let balanced_doc = renderer.load_html(&html("balance"), 400.0);
    let normal = find_box(&normal_doc.root, &|b| {
        b.attributes.get("id") == Some(&"box".to_string())
    })
    .unwrap();
    let balanced = find_box(&balanced_doc.root, &|b| {
        b.attributes.get("id") == Some(&"box".to_string())
    })
    .unwrap();

    assert_eq!(normal.layout.line_cache.len(), 2);
    assert_eq!(balanced.layout.line_cache.len(), 2);
    assert_eq!(balanced.style.text.text_wrap_style, crate::types::TextWrapStyle::Balance);
    let normal_last = normal.layout.line_cache.last().unwrap().width;
    let balanced_last = balanced.layout.line_cache.last().unwrap().width;
    assert!(
        balanced_last > normal_last + 20.0,
        "balanced text should avoid a short leftover line: normal={:?}, balanced={:?}",
        normal
            .layout
            .line_cache
            .iter()
            .map(|line| line.width)
            .collect::<Vec<_>>(),
        balanced
            .layout
            .line_cache
            .iter()
            .map(|line| line.width)
            .collect::<Vec<_>>()
    );
}

#[test]
fn text_wrap_pretty_avoids_single_word_last_line_when_possible() {
    let html = |wrap: &str| {
        format!(
            r#"
            <style>
            * {{ margin: 0; padding: 0; }}
            #box {{
                width: 165px;
                font: 16px monospace;
                text-wrap: {wrap};
            }}
            </style>
            <div id="box">aaaaaa aaaaaa aa aaaaaa</div>
            "#
        )
    };
    let mut renderer = crate::Renderer::new();
    let normal_doc = renderer.load_html(&html("wrap"), 400.0);
    let pretty_doc = renderer.load_html(&html("pretty"), 400.0);
    let normal = find_box(&normal_doc.root, &|b| {
        b.attributes.get("id") == Some(&"box".to_string())
    })
    .unwrap();
    let pretty = find_box(&pretty_doc.root, &|b| {
        b.attributes.get("id") == Some(&"box".to_string())
    })
    .unwrap();

    assert_eq!(normal.layout.line_cache.len(), 2);
    assert_eq!(pretty.layout.line_cache.len(), 2);
    assert_eq!(pretty.style.text.text_wrap_style, crate::types::TextWrapStyle::Pretty);
    let normal_last = normal.layout.line_cache.last().unwrap().width;
    let pretty_last = pretty.layout.line_cache.last().unwrap().width;
    assert!(
        pretty_last > normal_last + 20.0,
        "pretty text should avoid a single-word final line when it can: normal={normal_last}, pretty={pretty_last}"
    );
}

#[test]
fn percentage_line_height_uses_font_size_for_line_boxes() {
    let doc = parse_and_layout(
        r#"
        <style>
        * { margin: 0; padding: 0; }
        h2 { font-size: 22px; line-height: 140%; }
        </style>
        <h2 id="title">Eugenics and the Nihilism of Law-and-Order Politics</h2>
        <p id="after">After</p>
        "#,
        360.0,
    );
    let title = find_box(&doc.root, &|b| {
        b.attributes.get("id") == Some(&"title".to_string())
    })
    .unwrap();
    let after = find_box(&doc.root, &|b| {
        b.attributes.get("id") == Some(&"after".to_string())
    })
    .unwrap();

    assert!(
        title.layout.content_rect.h > 30.0,
        "percentage line-height should reserve font-size-based line box height, got {}",
        title.layout.content_rect.h
    );
    assert!(
        after.layout.content_rect.y >= title.layout.content_rect.y + title.layout.content_rect.h,
        "following content must be placed after the heading line box; title={:?} after={:?}",
        title.layout.content_rect,
        after.layout.content_rect
    );
}

#[test]
fn variable_percentage_line_height_uses_font_size_for_line_boxes() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(
        r#"
        <style>
        :root { --lh-title: 125%; }
        * { margin: 0; padding: 0; }
        .text { font-size: 24px; line-height: var(--lh-title); }
        </style>
        <h2 id="title" class="text">She Wrote Me a Letter</h2>
        <p id="after">After</p>
        "#,
        360.0,
    );
    let title = find_box(&doc.root, &|b| {
        b.attributes.get("id") == Some(&"title".to_string())
    })
    .unwrap();
    let after = find_box(&doc.root, &|b| {
        b.attributes.get("id") == Some(&"after".to_string())
    })
    .unwrap();

    assert!(
        title.layout.content_rect.h >= 29.0,
        "var() percentage line-height should resolve against font size, got {}",
        title.layout.content_rect.h
    );
    assert!(
        after.layout.content_rect.y >= title.layout.content_rect.y + title.layout.content_rect.h,
        "following content must not overlap a var() percentage line-height heading"
    );
}

#[test]
fn unitless_calc_line_height_reserves_multiline_heading_space() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(
        r#"
        <style>
        :root { --line-height-base: 1.6; }
        * { margin: 0; padding: 0; }
        h1 { width: 300px; font-size: 70px; line-height: calc(var(--line-height-base) * .65); }
        </style>
        <h1 id="title">People Training OpenAI's AI Fired for Using AI</h1>
        <p id="after">After</p>
        "#,
        360.0,
    );
    let title = find_box(&doc.root, &|b| {
        b.attributes.get("id") == Some(&"title".to_string())
    })
    .unwrap();
    let after = find_box(&doc.root, &|b| {
        b.attributes.get("id") == Some(&"after".to_string())
    })
    .unwrap();
    assert!(
        title.layout.content_rect.h >= 140.0,
        "unitless calc() must multiply the font size: {:?}",
        title.layout.content_rect
    );
    assert!(
        after.layout.content_rect.y >= title.layout.content_rect.y + title.layout.content_rect.h,
        "following content must clear the heading"
    );
}

#[test]
fn layoutadv_min_height_percent() {
    let mut s = ComputedStyle::default();
    apply_property(&mut s, "min-height", "50%");
    assert!(matches!(s.box_.min_height, CssLength::Percent(_)));
    assert_eq!(s.box_.min_height.resolve(16.0, 400.0, 16.0), 200.0);
}

#[test]
fn percentage_min_height_uses_definite_containing_block_height() {
    let doc = parse_and_layout(
        "<div style='position:relative;width:200px;height:300px'>\
         <span id=overlay style='position:absolute;left:0;top:0;width:100%;min-height:100%'></span>\
         <div id=child style='min-height:50%'></div>\
         </div>",
        800.0,
    );
    let overlay = find_box(&doc.root, &|node| {
        node.attributes.get("id").is_some_and(|id| id == "overlay")
    })
    .expect("absolute child");
    let child = find_box(&doc.root, &|node| {
        node.attributes.get("id").is_some_and(|id| id == "child")
    })
    .expect("normal child");
    assert!(
        (overlay.layout.content_rect.h - 300.0).abs() < 1.0,
        "absolute child: {:?}",
        overlay.layout.content_rect
    );
    assert!(
        (child.layout.content_rect.h - 150.0).abs() < 1.0,
        "normal child: {:?}",
        child.layout.content_rect
    );
}

#[test]
fn layoutadv_max_height_percent() {
    let mut s = ComputedStyle::default();
    apply_property(&mut s, "max-height", "75%");
    assert!(matches!(s.box_.max_height, CssLength::Percent(_)));
    assert_eq!(s.box_.max_height.resolve(16.0, 400.0, 16.0), 300.0);
}

// ── Min-Height / Max-Height Layout Enforcement ────────────────────────────────

#[test]
fn layoutadv_min_height_enforced() {
    let doc = parse_and_layout(r#"<div style="min-height: 200px;">Short</div>"#, 800.0);
    let b = find_box(&doc.root, &|b| {
        b.tag == "div"
            && !b.style.box_.min_height.is_auto()
            && (b.style.box_.min_height.resolve(16.0, 0.0, 16.0) - 200.0).abs() < 1.0
    });
    assert!(b.is_some());
    assert!(b.unwrap().layout.content_rect.h >= 200.0);
}

#[test]
fn layoutadv_max_height_enforced() {
    let doc = parse_and_layout(
        r#"<div style="max-height: 50px; overflow: hidden;"><p>Line1</p><p>Line2</p><p>Line3</p><p>Line4</p><p>Line5</p></div>"#,
        800.0,
    );
    let b = find_box(&doc.root, &|b| {
        b.tag == "div" && !b.style.box_.max_height.is_none()
    });
    assert!(b.is_some());
    assert!(b.unwrap().layout.content_rect.h <= 50.0);
}

// ── Margin Collapsing ─────────────────────────────────────────────────────────

#[test]
fn layoutadv_margin_collapsing_positive() {
    let doc = parse_and_layout(
        r#"<div style="margin-bottom: 30px;">A</div><div style="margin-top: 20px;">B</div>"#,
        800.0,
    );
    let divs = find_all_boxes(&doc.root, &|b| b.tag == "div");
    assert!(divs.len() >= 2);
    let content_gap = divs[1].layout.content_rect.y
        - (divs[0].layout.content_rect.y + divs[0].layout.content_rect.h);
    // Collapsed to max(30,20)=30, not 50
    assert!(
        content_gap < 45.0,
        "expected collapsed gap < 45, got {}",
        content_gap
    );
}

#[test]
fn layoutadv_margin_collapsing_equal() {
    let doc = parse_and_layout(
        r#"<div style="margin-bottom: 20px;">A</div><div style="margin-top: 20px;">B</div>"#,
        800.0,
    );
    let divs = find_all_boxes(&doc.root, &|b| b.tag == "div");
    assert!(divs.len() >= 2);
    let content_gap = divs[1].layout.content_rect.y
        - (divs[0].layout.content_rect.y + divs[0].layout.content_rect.h);
    // Should be ~20 (collapsed), not 40 (sum)
    assert!(
        content_gap < 35.0,
        "expected collapsed gap < 35, got {}",
        content_gap
    );
}

// ── Semantic HTML5 Elements ───────────────────────────────────────────────────

#[test]
fn layoutadv_article_is_block() {
    let doc = parse(r#"<article>Content</article>"#);
    let b = find_box(&doc.root, &|b| b.tag == "article");
    assert!(b.is_some());
    assert_eq!(b.unwrap().style.box_.display, Display::Block);
}

#[test]
fn layoutadv_section_is_block() {
    let doc = parse(r#"<section>Content</section>"#);
    let b = find_box(&doc.root, &|b| b.tag == "section");
    assert!(b.is_some());
    assert_eq!(b.unwrap().style.box_.display, Display::Block);
}

#[test]
fn layoutadv_header_is_block() {
    let doc = parse(r#"<header>Content</header>"#);
    let b = find_box(&doc.root, &|b| b.tag == "header");
    assert!(b.is_some());
    assert_eq!(b.unwrap().style.box_.display, Display::Block);
}

#[test]
fn layoutadv_footer_is_block() {
    let doc = parse(r#"<footer>Content</footer>"#);
    let b = find_box(&doc.root, &|b| b.tag == "footer");
    assert!(b.is_some());
    assert_eq!(b.unwrap().style.box_.display, Display::Block);
}

#[test]
fn layoutadv_nav_is_block() {
    let doc = parse(r#"<nav>Content</nav>"#);
    let b = find_box(&doc.root, &|b| b.tag == "nav");
    assert!(b.is_some());
    assert_eq!(b.unwrap().style.box_.display, Display::Block);
}

#[test]
fn layoutadv_aside_is_block() {
    let doc = parse(r#"<aside>Content</aside>"#);
    let b = find_box(&doc.root, &|b| b.tag == "aside");
    assert!(b.is_some());
    assert_eq!(b.unwrap().style.box_.display, Display::Block);
}

#[test]
fn layoutadv_main_is_block() {
    let doc = parse(r#"<main>Content</main>"#);
    let b = find_box(&doc.root, &|b| b.tag == "main");
    assert!(b.is_some());
    assert_eq!(b.unwrap().style.box_.display, Display::Block);
}

#[test]
fn layoutadv_figure_is_block() {
    let doc = parse(r#"<figure><figcaption>Caption</figcaption></figure>"#);
    let b = find_box(&doc.root, &|b| b.tag == "figure");
    assert!(b.is_some());
    assert_eq!(b.unwrap().style.box_.display, Display::Block);
}

#[test]
fn layoutadv_figcaption_is_block() {
    let doc = parse(r#"<figure><figcaption>Caption</figcaption></figure>"#);
    let b = find_box(&doc.root, &|b| b.tag == "figcaption");
    assert!(b.is_some());
    assert_eq!(b.unwrap().style.box_.display, Display::Block);
}

// ── Table VALIGN ──────────────────────────────────────────────────────────────

#[test]
fn layoutadv_table_valign_top() {
    let doc = parse(r#"<table><tr><td valign="top">Top</td></tr></table>"#);
    let cell = find_box(&doc.root, &|b| b.tag == "td");
    assert!(cell.is_some());
    assert_eq!(cell.unwrap().style.box_.vertical_align, VerticalAlign::Top);
}

#[test]
fn layoutadv_table_valign_middle() {
    let doc = parse(r#"<table><tr><td valign="middle">Mid</td></tr></table>"#);
    let cell = find_box(&doc.root, &|b| b.tag == "td");
    assert!(cell.is_some());
    assert_eq!(cell.unwrap().style.box_.vertical_align, VerticalAlign::Middle);
}

#[test]
fn layoutadv_table_valign_bottom() {
    let doc = parse(r#"<table><tr><td valign="bottom">Bot</td></tr></table>"#);
    let cell = find_box(&doc.root, &|b| b.tag == "td");
    assert!(cell.is_some());
    assert_eq!(cell.unwrap().style.box_.vertical_align, VerticalAlign::Bottom);
}

// ── Display Inline-Block/Flex/Grid Parsing ────────────────────────────────────

#[test]
fn layoutadv_inline_block_parsed() {
    let mut s = ComputedStyle::default();
    apply_property(&mut s, "display", "inline-block");
    assert_eq!(s.box_.display, Display::InlineBlock);
}

#[test]
fn layoutadv_inline_flex_parsed() {
    let mut s = ComputedStyle::default();
    apply_property(&mut s, "display", "inline-flex");
    assert_eq!(s.box_.display, Display::InlineFlex);
}

#[test]
fn layoutadv_inline_grid_parsed() {
    let mut s = ComputedStyle::default();
    apply_property(&mut s, "display", "inline-grid");
    assert_eq!(s.box_.display, Display::InlineGrid);
}

// ── Nested Layout Smoke ───────────────────────────────────────────────────────

#[test]
fn layoutadv_deeply_nested_layout() {
    let doc = parse_and_layout(
        r#"<div style="padding: 10px;"><div style="margin: 5px; border: 1px solid black;"><div style="padding: 5px;"><p>Deeply nested</p></div></div></div>"#,
        800.0,
    );
    // Just verify it doesn't panic
    let _ = &doc.root;
}

#[test]
fn layoutadv_mixed_flow_layout() {
    let doc = parse_and_layout(
        r#"<div><div style="float: left; width: 200px;">Sidebar</div><div style="display: inline-block; width: 100px;">Inline</div><div>Block content</div></div>"#,
        800.0,
    );
    // Just verify it doesn't panic
    let _ = &doc.root;
}

// ── Child combinator + flex-basis applied via "> *" ──────────────────────────

#[test]
fn layoutadv_child_combinator_flex_basis_applied() {
    // ".grid > *" with "flex: 1 1 260px" must apply flex-basis to direct children
    // so they are laid out side by side, not one per row.
    let doc = parse_and_layout(
        r#"
        <style>
            .grid { display: flex; flex-wrap: wrap; gap: 20px; }
            .grid > * { flex: 1 1 260px; }
            .card { padding: 20px; }
        </style>
        <div class="grid">
            <div class="card">A</div>
            <div class="card">B</div>
            <div class="card">C</div>
        </div>
    "#,
        1024.0,
    );

    let cards: Vec<_> = find_all_boxes(&doc.root, &|b| {
        b.attributes
            .get("class")
            .map(|c| c == "card")
            .unwrap_or(false)
    });
    assert_eq!(cards.len(), 3);

    // All three cards should be on the same row (same y position).
    let y0 = cards[0].layout.margin_rect.y;
    assert!(
        (cards[1].layout.margin_rect.y - y0).abs() < 2.0,
        "card B should be on the same row as card A (child combinator not applying flex-basis)"
    );
    assert!(
        (cards[2].layout.margin_rect.y - y0).abs() < 2.0,
        "card C should be on the same row as card A"
    );

    // They should be side-by-side (x positions increasing).
    assert!(
        cards[1].layout.margin_rect.x > cards[0].layout.margin_rect.x + 50.0,
        "card B should be to the right of card A"
    );
    assert!(
        cards[2].layout.margin_rect.x > cards[1].layout.margin_rect.x + 50.0,
        "card C should be to the right of card B"
    );
}

// ── compute_intrinsic_width: auto margins must not inflate parent width ────────

#[test]
fn layoutadv_auto_margin_does_not_inflate_intrinsic_width() {
    // An element with "margin: 0 auto" inside a flex container should not
    // cause its parent's intrinsic width to be the full container width.
    // Before the fix, flex items defaulting to auto flex-basis would call
    // compute_intrinsic_width, which used margin_rect.x + margin_rect.w
    // even for auto-margin elements, giving a ~container-width result.
    let doc = parse_and_layout(
        r#"
        <style>
            .flex { display: flex; gap: 10px; }
            .box { padding: 10px; }
            .inner { width: 80px; height: 80px; margin: 0 auto; }
        </style>
        <div class="flex">
            <div class="box"><div class="inner"></div><p>A</p></div>
            <div class="box"><div class="inner"></div><p>B</p></div>
            <div class="box"><div class="inner"></div><p>C</p></div>
        </div>
    "#,
        900.0,
    );

    let boxes: Vec<_> = find_all_boxes(&doc.root, &|b| {
        b.attributes
            .get("class")
            .map(|c| c == "box")
            .unwrap_or(false)
    });
    assert_eq!(boxes.len(), 3);

    // All three flex items should be on the same row.
    let y0 = boxes[0].layout.margin_rect.y;
    assert!(
        (boxes[1].layout.margin_rect.y - y0).abs() < 2.0,
        "box B on same row as A — auto margin in child should not inflate intrinsic width"
    );
    assert!(
        (boxes[2].layout.margin_rect.y - y0).abs() < 2.0,
        "box C on same row as A"
    );

    // Each box should be much narrower than the full container.
    for b in &boxes {
        assert!(
            b.layout.margin_rect.w < 400.0,
            "auto-margin child must not inflate flex item intrinsic width to container width"
        );
    }
}

// ── Flex-stretch height on initial layout and after viewport resize ───────────

fn find_by_id<'a>(node: &'a WebCore, id: &str) -> Option<&'a WebCore> {
    if node.attributes.get("id").map(|s| s == id).unwrap_or(false) {
        return Some(node);
    }
    for child in &node.children {
        if let Some(b) = find_by_id(child, id) {
            return Some(b);
        }
    }
    None
}

fn find_by_id_mut<'a>(node: &'a mut WebCore, id: &str) -> Option<&'a mut WebCore> {
    if node.attributes.get("id").map(|s| s == id).unwrap_or(false) {
        return Some(node);
    }
    for child in &mut node.children {
        if let Some(b) = find_by_id_mut(child, id) {
            return Some(b);
        }
    }
    None
}

/// Flex-stretch: sidebar fills the full viewport height on initial layout.
#[test]
fn flex_stretch_sidebar_fills_height_initial() {
    // A classic sidebar layout: row flex container at 100vh, sidebar stretches.
    let html = r#"<html><head><style>
        html, body { margin: 0; padding: 0; }
        .app  { display: flex; flex-direction: row; height: 100vh; }
        .side { width: 200px; background: navy; }
        .main { flex: 1; background: white; }
    </style></head><body>
        <div class="app">
            <div id="side" class="side"></div>
            <div id="main" class="main"></div>
        </div>
    </body></html>"#;

    let mut doc = parse_html(html);
    let mut engine = LayoutEngine::new();
    engine.viewport_h = 600.0;
    engine.layout(&mut doc, 800.0);

    let side = find_by_id(&doc.root, "side").expect("side");
    assert!(
        (side.layout.border_rect.h - 600.0).abs() < 2.0,
        "sidebar should stretch to 100vh=600px on initial layout, got {}",
        side.layout.border_rect.h
    );
}

/// Flex-stretch: sidebar correctly updates its height when the window is resized.
#[test]
fn flex_stretch_sidebar_updates_on_viewport_height_resize() {
    let html = r#"<html><head><style>
        html, body { margin: 0; padding: 0; }
        .app  { display: flex; flex-direction: row; height: 100vh; }
        .side { width: 200px; background: navy; }
        .main { flex: 1; background: white; }
    </style></head><body>
        <div class="app">
            <div id="side" class="side"></div>
            <div id="main" class="main"></div>
        </div>
    </body></html>"#;

    let mut doc = parse_html(html);
    let mut engine = LayoutEngine::new();

    // Initial layout at 600px tall.
    engine.viewport_h = 600.0;
    engine.layout(&mut doc, 800.0);

    {
        let side = find_by_id(&doc.root, "side").expect("side");
        assert!(
            (side.layout.border_rect.h - 600.0).abs() < 2.0,
            "initial: sidebar should be 600px, got {}",
            side.layout.border_rect.h
        );
    }

    // Simulate window resize: taller viewport. Width unchanged so pruning would
    // incorrectly skip re-layout without the viewport_h guard.
    engine.viewport_h = 900.0;
    engine.layout(&mut doc, 800.0);

    {
        let side = find_by_id(&doc.root, "side").expect("side");
        assert!(
            (side.layout.border_rect.h - 900.0).abs() < 2.0,
            "after resize to 900px: sidebar should be 900px, got {}",
            side.layout.border_rect.h
        );
    }
}

/// Fixed-width elements should still be pruned (not re-laid out) when only
/// viewport width changes within the same column (regression guard).
#[test]
fn layout_pruning_still_active_on_width_only_resize() {
    // A fixed-width card inside a fluid container. When the viewport is widened,
    // the card's content width never changes — it should be pruned (not re-laid out).
    // We verify the card's position shifts correctly without failing.
    let html = r#"<html><head><style>
        html, body { margin: 0; padding: 0; }
        .wrap { display: flex; justify-content: center; }
        .card { width: 300px; height: 200px; background: blue; }
    </style></head><body>
        <div class="wrap">
            <div id="card" class="card"></div>
        </div>
    </body></html>"#;

    let mut doc = parse_html(html);
    let mut engine = LayoutEngine::new();
    engine.viewport_h = 600.0;
    engine.layout(&mut doc, 600.0);

    {
        let card = find_by_id(&doc.root, "card").expect("card");
        assert!(
            (card.layout.border_rect.w - 300.0).abs() < 2.0,
            "initial: card 300px wide"
        );
        assert!(
            (card.layout.border_rect.h - 200.0).abs() < 2.0,
            "initial: card 200px tall"
        );
    }

    // Widen viewport; card dimensions unchanged, only centering margin shifts.
    engine.layout(&mut doc, 1000.0);

    {
        let card = find_by_id(&doc.root, "card").expect("card");
        assert!(
            (card.layout.border_rect.w - 300.0).abs() < 2.0,
            "after width resize: card still 300px"
        );
        assert!(
            (card.layout.border_rect.h - 200.0).abs() < 2.0,
            "after width resize: card still 200px"
        );
    }
}

// ── Replaced-element intrinsic contribution (CSS2.1 §10.4) ────────────────────

/// Give every `<img>` under `node` the same natural dimensions; returns how
/// many were found.
fn set_natural_size(node: &mut WebCore, w: u32, h: u32) -> usize {
    let mut n = 0;
    if node.tag == "img" {
        node.image_width = w;
        node.image_height = h;
        n += 1;
    }
    for ch in &mut node.children {
        n += set_natural_size(ch, w, h);
    }
    n
}

/// **An image with a definite height contributes `height × ratio`, not its
/// natural width.** The intrinsic walk used to early-return the natural width,
/// so a 1024×1024 photo shown at `height=150` made its container 1024px wide
/// while the image itself laid out at 150×150.
#[test]
fn layoutadv_replaced_intrinsic_width_follows_definite_height() {
    let mut doc = parse("<div id=card><a><img height='150' src='x.png'></a></div>");
    assert_eq!(set_natural_size(&mut doc.root, 1024, 1024), 1);
    let engine = LayoutEngine::new();
    let card = find_box(&doc.root, &|n: &WebCore| {
        n.attributes.get("id").map(String::as_str) == Some("card")
    })
    .expect("card");
    assert_eq!(engine.max_content_width(card, 16.0, 16.0), 150.0);
    assert_eq!(engine.min_content_width(card, 16.0, 16.0), 150.0);
}

/// A non-square ratio, so the assertion cannot pass by accident.
#[test]
fn layoutadv_replaced_intrinsic_width_uses_the_ratio() {
    let mut doc = parse("<div id=card><img height='100' src='x.png'></div>");
    assert_eq!(set_natural_size(&mut doc.root, 800, 200), 1);
    let engine = LayoutEngine::new();
    let card = find_box(&doc.root, &|n: &WebCore| {
        n.attributes.get("id").map(String::as_str) == Some("card")
    })
    .expect("card");
    assert_eq!(engine.max_content_width(card, 16.0, 16.0), 400.0);
}

/// With both dimensions auto the natural width is still the answer.
#[test]
fn layoutadv_replaced_intrinsic_width_defaults_to_natural() {
    let mut doc = parse("<div id=card><img src='x.png'></div>");
    assert_eq!(set_natural_size(&mut doc.root, 640, 480), 1);
    let engine = LayoutEngine::new();
    let card = find_box(&doc.root, &|n: &WebCore| {
        n.attributes.get("id").map(String::as_str) == Some("card")
    })
    .expect("card");
    assert_eq!(engine.max_content_width(card, 16.0, 16.0), 640.0);
}

#[test]
fn preferred_image_width_contribution_obeys_definite_limits() {
    for (sizing, minimum, expected) in [
        ("content-box", "0", 800.0),
        ("border-box", "0", 776.0),
        ("border-box", "900px", 876.0),
    ] {
        let mut doc = parse(&format!(
            "<style>body{{margin:0}}#header{{display:flex;justify-content:center;width:1280px}}#brand{{display:flex}}img{{display:block;height:auto;max-width:800px;min-width:{minimum};box-sizing:{sizing};padding:10px;border:2px solid}}</style><div id=header><div id=brand><img id=logo width=3334 height=625></div></div>"
        ));
        let mut engine = LayoutEngine::new();
        let logo = crate::dom::query_selector(&doc.root, "#logo").unwrap();
        assert_eq!(engine.min_content_width(logo, 16.0, 16.0), expected);
        assert_eq!(engine.max_content_width(logo, 16.0, 16.0), expected);
        for _ in 0..2 {
            engine.layout(&mut doc, 1280.0);
            let brand = crate::dom::query_selector(&doc.root, "#brand").unwrap();
            let logo = crate::dom::query_selector(&doc.root, "#logo").unwrap();
            assert!((brand.layout.border_rect.w - logo.layout.border_rect.w).abs() < 0.1,
                "{sizing}/{minimum}: brand {:?}, logo {:?}", brand.layout.border_rect, logo.layout.border_rect);
            assert!((logo.layout.border_rect.x - (1280.0 - logo.layout.border_rect.w) / 2.0).abs() < 0.1);
        }
    }
}

#[test]
fn inline_block_image_wrapper_obeys_max_width_percent() {
    let mut doc = parse(
        "<style>
           #lead { width: 584px; }
           #wrap { display: inline-block; max-width: 100%; position: relative; }
           img { display: block; max-width: 100%; height: auto; }
         </style>
         <div id=lead><a id=wrap><img id=pic src=x.webp></a></div>",
    );
    assert_eq!(set_natural_size(&mut doc.root, 1312, 738), 1);

    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 1280.0);

    let wrap = find_box(&doc.root, &|n: &WebCore| {
        n.attributes.get("id").map(String::as_str) == Some("wrap")
    })
    .expect("wrapper");
    assert!(
        (wrap.layout.content_rect.w - 584.0).abs() < 1.0,
        "inline-block image wrapper should be clamped by max-width:100%; got {}",
        wrap.layout.content_rect.w
    );
    assert!(
        (wrap.layout.content_rect.h - 329.0).abs() < 2.0,
        "inline-block image wrapper should keep the image aspect ratio after clamp; got {}",
        wrap.layout.content_rect.h
    );

    let pic = find_box(&doc.root, &|n: &WebCore| {
        n.attributes.get("id").map(String::as_str) == Some("pic")
    })
    .expect("pic");
    assert!(
        (pic.layout.content_rect.w - 584.0).abs() < 1.0,
        "child image should be laid out at the clamped wrapper width; got {}",
        pic.layout.content_rect.w
    );
}

#[test]
fn display_contents_picture_does_not_collapse_percent_image() {
    let mut doc = parse(
        "<style>
           #card { width: 504px; }
           #ratio { height: 0; padding-bottom: 56.25%; overflow: hidden; }
           picture { display: contents; }
           img { display: inline-block; width: 100%; height: auto; }
         </style>
         <div id=card><div id=ratio><picture><img id=pic src=x.webp></picture></div></div>",
    );
    assert_eq!(set_natural_size(&mut doc.root, 240, 135), 1);

    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 1280.0);

    let pic = find_box(&doc.root, &|n: &WebCore| {
        n.attributes.get("id").map(String::as_str) == Some("pic")
    })
    .expect("pic");
    assert!(
        (pic.layout.content_rect.w - 504.0).abs() < 1.0,
        "display:contents picture must not leave percent-width image at zero; got {}",
        pic.layout.content_rect.w
    );
    assert!(
        (pic.layout.content_rect.h - 284.0).abs() < 2.0,
        "percent-width image should preserve intrinsic ratio; got {}",
        pic.layout.content_rect.h
    );
}

#[test]
fn inline_block_nav_item_shrinks_around_flex_link() {
    let mut renderer = crate::renderer::Renderer::new();
    let doc = renderer.load_html(
        "<style>
           ul { margin:0; padding:0; list-style:none; width:1000px; }
           li { display:inline-block; position:relative; }
           li a { display:flex; flex-direction:column; justify-content:center; height:44px; padding:0 8px; }
           li::after { content:\"\"; display:inline; width:80rem; height:0; }
         </style>
         <ul><li id=item><a>Home</a></li></ul>",
        1280.0,
    );
    let item = find_box(&doc.root, &|n: &WebCore| {
        n.attributes.get("id").map(String::as_str) == Some("item")
    })
    .expect("item");
    assert!(
        item.layout.content_rect.w > 20.0 && item.layout.content_rect.w < 120.0,
        "auto inline-block should shrink around flex child text, got {}",
        item.layout.content_rect.w
    );
}

#[test]
fn auto_width_max_width_block_with_auto_margins_centers() {
    let mut renderer = crate::renderer::Renderer::new();
    let doc = renderer.load_html(
        "<style>
           body { margin:0; }
           #wrap { max-width:1008px; margin-left:auto; margin-right:auto; }
         </style>
         <div id=wrap><p>content</p></div>",
        1280.0,
    );
    let wrap = find_box(&doc.root, &|n: &WebCore| {
        n.attributes.get("id").map(String::as_str) == Some("wrap")
    })
    .expect("wrap");
    assert!(
        (wrap.layout.content_rect.x - 136.0).abs() < 1.0,
        "auto-width max-width block with auto margins should center; got x={}",
        wrap.layout.content_rect.x
    );
    assert!(
        (wrap.layout.content_rect.w - 1008.0).abs() < 1.0,
        "max-width should clamp content width; got {}",
        wrap.layout.content_rect.w
    );
}

#[test]
fn rtl_flex_row_starts_on_inline_end_edge() {
    let mut r = crate::Renderer::new();
    let d = r.load_html(
        r#"<style>
             body { margin: 0; }
             #row { display: flex; direction: rtl; width: 200px; height: 20px; }
             #between { display: flex; justify-content: space-between; direction: rtl; width: 200px; height: 20px; }
             #item { width: 50px; height: 20px; }
             #single { width: 50px; height: 20px; }
           </style>
           <div id="row"><div id="item"></div></div>
           <div id="between"><div id="single"></div></div>"#,
        300.0,
    );
    let item = d.get_element_by_id("item").unwrap();
    let rect = d.get_bounding_client_rect(item).unwrap();
    assert!(
        (rect.x - 150.0).abs() < 0.5,
        "rtl row flex-start should place first item at the right edge: {rect:?}"
    );
    let single = d.get_element_by_id("single").unwrap();
    let single_rect = d.get_bounding_client_rect(single).unwrap();
    assert!(
        (single_rect.x - 150.0).abs() < 0.5,
        "rtl space-between fallback should use flex-start for one item: {single_rect:?}"
    );
}

#[test]
fn dirty_loaded_image_reflows_fit_content_wrapper() {
    let mut doc = parse(
        "<style>
           #lead { --img-width: 100%; width: 584px; }
           #wrap { display: inline-block; position: relative; height: min-content; width: 100%; }
           img { display: block; width: var(--img-width, unset); height: auto; }
         </style>
         <div id=lead><a id=wrap><img id=pic src=x.webp></a></div>",
    );

    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 1280.0);
    assert!(
        (find_by_id(&doc.root, "wrap").unwrap().layout.content_rect.w - 584.0).abs() < 1.0,
        "width:100% wrapper should resolve against its container before image dimensions arrive"
    );

    let pic = find_by_id_mut(&mut doc.root, "pic").expect("pic");
    pic.image_width = 1312;
    pic.image_height = 738;
    pic.image_data_width = 1312;
    pic.image_data_height = 738;
    pic.image_data = Some(std::sync::Arc::new(vec![0xff; 1312 * 738 * 4]));
    pic.layout.layout_dirty = true;
    pic.layout.cached_intrinsic_w.set(f32::NAN);
    pic.layout.intrinsic_dirty = true;

    engine.layout_no_cascade(&mut doc, 1280.0);

    let wrap = find_by_id(&doc.root, "wrap").expect("wrapper");
    assert!(
        (wrap.layout.content_rect.w - 584.0).abs() < 1.0,
        "loaded image should dirty ancestors and reflow wrapper to max-width:100%; got {}",
        wrap.layout.content_rect.w
    );
}

/// The end-to-end shape of the tikshbila.com gallery: wrapping flex items whose
/// only sizeable content is a photo shown at a fixed height.
#[test]
fn layoutadv_flex_items_size_to_the_displayed_image_not_the_photo() {
    let mut doc = parse(
        "<style>.row{display:flex;flex-wrap:wrap}</style>\
         <div class=row><div id=a><img height='150' src='1.png'></div>\
         <div id=b><img height='150' src='2.png'></div></div>",
    );
    assert_eq!(
        set_natural_size(&mut doc.root, 1024, 1024),
        2,
        "both images present"
    );
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 1256.0);
    let a = find_box(&doc.root, &|n: &WebCore| {
        n.attributes.get("id").map(String::as_str) == Some("a")
    })
    .expect("a");
    let b = find_box(&doc.root, &|n: &WebCore| {
        n.attributes.get("id").map(String::as_str) == Some("b")
    })
    .expect("b");
    assert_eq!(a.layout.margin_rect.w, 150.0, "item a");
    assert_eq!(b.layout.margin_rect.w, 150.0, "item b");
    assert_eq!(
        b.layout.margin_rect.y, a.layout.margin_rect.y,
        "same flex line"
    );
}

/// **Inline nesting must not lose the spaces between words.** The max-content
/// width of `<a><span>Faire un don</span></a>` has to equal that of the bare
/// text; fr.wikipedia's header links were sized ~7px short — two space widths —
/// so each one broke onto a second line inside a box built for one.
#[test]
fn layoutadv_max_content_width_survives_inline_nesting() {
    let mut renderer = crate::renderer::Renderer::new();
    let doc = renderer.load_html(
        "<div id=plain>Faire un don</div>\
         <div id=nested><a><span>Faire un don</span></a></div>",
        800.0,
    );
    let find = |id: &str| {
        fn walk<'a>(n: &'a WebCore, id: &str) -> Option<&'a WebCore> {
            if n.attributes.get("id").map(String::as_str) == Some(id) {
                return Some(n);
            }
            for c in &n.children {
                if let Some(f) = walk(c, id) {
                    return Some(f);
                }
            }
            None
        }
        walk(&doc.root, id).unwrap()
    };
    let engine = renderer.layout_engine();
    let plain = engine.max_content_width(find("plain"), 16.0, 16.0);
    let nested = engine.max_content_width(find("nested"), 16.0, 16.0);
    assert!(plain > 40.0, "the text was measured at all: {plain}");
    assert!(
        (plain - nested).abs() < 0.5,
        "nesting changed the max-content width: plain {plain} vs nested {nested}"
    );
}

/// **The intrinsic measurement must count the spaces between words.** A
/// max-content width that measures `"Faire un don"` as if it were
/// `"Faireundon"` is two space widths short of the line the breaker then
/// builds, so the text wraps inside a box sized for exactly one line.
#[test]
fn layoutadv_max_content_width_counts_inter_word_spaces() {
    let mut renderer = crate::renderer::Renderer::new();
    let doc = renderer.load_html(
        "<div id=spaced>Faire un don</div><div id=joined>Faireundon</div>",
        800.0,
    );
    let engine = renderer.layout_engine();
    let find = |id: &str| {
        fn walk<'a>(n: &'a WebCore, id: &str) -> Option<&'a WebCore> {
            if n.attributes.get("id").map(String::as_str) == Some(id) {
                return Some(n);
            }
            for c in &n.children {
                if let Some(f) = walk(c, id) {
                    return Some(f);
                }
            }
            None
        }
        walk(&doc.root, id).unwrap()
    };
    let spaced = engine.max_content_width(find("spaced"), 16.0, 16.0);
    let joined = engine.max_content_width(find("joined"), 16.0, 16.0);
    assert!(
        spaced > joined + 4.0,
        "the two spaces were not measured: 'Faire un don' {spaced} vs 'Faireundon' {joined}"
    );
}

#[test]
fn layoutadv_max_content_width_counts_css_text_spacing() {
    let mut renderer = crate::renderer::Renderer::new();
    let doc = renderer.load_html(
        r#"
        <style>
        #plain, #spaced { display: inline-block; font-size: 16px; }
        #spaced { letter-spacing: 4px; word-spacing: 10px; }
        </style>
        <div id=plain>a b</div><div id=spaced>a b</div>
    "#,
        800.0,
    );
    let engine = renderer.layout_engine();
    let find = |id: &str| {
        fn walk<'a>(n: &'a WebCore, id: &str) -> Option<&'a WebCore> {
            if n.attributes.get("id").map(String::as_str) == Some(id) {
                return Some(n);
            }
            for c in &n.children {
                if let Some(f) = walk(c, id) {
                    return Some(f);
                }
            }
            None
        }
        walk(&doc.root, id).unwrap()
    };
    let plain = engine.max_content_width(find("plain"), 16.0, 16.0);
    let spaced = engine.max_content_width(find("spaced"), 16.0, 16.0);
    let added = spaced - plain;
    // css-text-3 §8.2: no letter-spacing after a line's last character (Chrome 157 keeps it): the last of the four characters' 4px goes.
    assert!(
        (17.5..=19.0).contains(&added),
        "three letters/spaces at 4px plus one word gap at 10px should add 18px; \
         plain={plain} spaced={spaced} added={added}"
    );
}

// ── Multi-column: a wrapper must not collapse every column into one ──────────

/// Column positions of the leaf items, left to right.
fn column_xs(root: &WebCore, class: &str) -> Vec<f32> {
    let mut xs = Vec::new();
    fn walk(n: &WebCore, class: &str, xs: &mut Vec<f32>) {
        if n.attributes
            .get("class")
            .map_or(false, |c| c.split_whitespace().any(|w| w == class))
        {
            xs.push(n.layout.margin_rect.x);
        }
        for c in &n.children {
            walk(c, class, xs);
        }
    }
    walk(root, class, &mut xs);
    xs
}

/// **Multi-column is a fragmentation container, not a round-robin over direct
/// children.** fr.wikipedia wraps both of its multicol blocks in a single
/// `<div>` — `column-count:3` over the community links and `column-count:5`
/// over the sister projects — so distributing the container's own children put
/// everything in column 1 and the lists rendered one item per line.
#[test]
fn layoutadv_multicol_distributes_through_a_wrapper() {
    let mut renderer = crate::renderer::Renderer::new();
    let mut doc = renderer.load_html(
        "<style>* { margin:0; padding:0 } .cols { column-count: 3; column-gap: 10px; width: 600px }\
         .item { height: 20px }</style>\
         <div class=cols><div class=wrap>\
           <div class=item>a</div><div class=item>b</div><div class=item>c</div>\
           <div class=item>d</div><div class=item>e</div><div class=item>f</div>\
         </div></div>",
        800.0,
    );
    let mut pm = tiny_skia::Pixmap::new(800, 300).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let xs = column_xs(&doc.root, "item");
    assert_eq!(xs.len(), 6, "all six items are present");
    let mut distinct: Vec<f32> = xs.clone();
    distinct.sort_by(|a, b| a.partial_cmp(b).unwrap());
    distinct.dedup_by(|a, b| (*a - *b).abs() < 0.5);
    assert_eq!(
        distinct.len(),
        3,
        "items should occupy 3 column positions, got {distinct:?} from {xs:?}"
    );
}

/// The direct-children case must keep working.
#[test]
fn layoutadv_multicol_still_distributes_direct_children() {
    let mut renderer = crate::renderer::Renderer::new();
    let mut doc = renderer.load_html(
        "<style>* { margin:0; padding:0 } .cols { column-count: 3; column-gap: 10px; width: 600px }\
         .item { height: 20px }</style>\
         <div class=cols>\
           <div class=item>a</div><div class=item>b</div><div class=item>c</div>\
           <div class=item>d</div><div class=item>e</div><div class=item>f</div>\
         </div>",
        800.0,
    );
    let mut pm = tiny_skia::Pixmap::new(800, 300).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let xs = column_xs(&doc.root, "item");
    let mut distinct = xs.clone();
    distinct.sort_by(|a, b| a.partial_cmp(b).unwrap());
    distinct.dedup_by(|a, b| (*a - *b).abs() < 0.5);
    assert_eq!(distinct.len(), 3, "got {distinct:?} from {xs:?}");
}

/// **`column-gap: normal` computes to 1em in a multi-column container**
/// (css-multicol-1 §4.2). Our initial value was `Zero`, indistinguishable from
/// an author writing `column-gap: 0`, so every multicol block that did not set
/// a gap rendered with its columns touching.
#[test]
fn layoutadv_multicol_default_gap_is_one_em() {
    let mut renderer = crate::renderer::Renderer::new();
    let mut doc = renderer.load_html(
        "<style>* { margin:0; padding:0 } \
         .cols { column-count: 3; width: 600px; font-size: 16px } .item { height: 20px }</style>\
         <div class=cols>\
           <div class=item>a</div><div class=item>b</div><div class=item>c</div>\
         </div>",
        800.0,
    );
    let mut pm = tiny_skia::Pixmap::new(800, 200).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let xs = {
        let mut v = column_xs(&doc.root, "item");
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        v.dedup_by(|a, b| (*a - *b).abs() < 0.5);
        v
    };
    assert_eq!(xs.len(), 3, "three columns, got {xs:?}");
    // col_w = (600 - 2*16) / 3 = 189.33; column starts 0, 205.33, 410.67.
    let step = xs[1] - xs[0];
    assert!(
        (step - 205.33).abs() < 1.0,
        "a 1em gap gives a 205.33px column pitch, got {step} from {xs:?}"
    );
}

/// **max-content is the content laid out with no soft wrap taken**
/// (css-sizing-3 §5.1), so inline-level siblings that share a line are SUMMED.
/// Taking the MAX over a block's children measured `Hello <b>World</b>` as the
/// wider single word, and any shrink-to-fit box sized from it then wrapped.
#[test]
fn layoutadv_max_content_sums_inline_siblings() {
    let mut renderer = crate::renderer::Renderer::new();
    let doc = renderer.load_html(
        "<div id=split>Hello <span>World</span></div><div id=whole>Hello World</div>",
        800.0,
    );
    let engine = renderer.layout_engine();
    let find = |id: &str| {
        fn walk<'a>(n: &'a WebCore, id: &str) -> Option<&'a WebCore> {
            if n.attributes.get("id").map(String::as_str) == Some(id) {
                return Some(n);
            }
            for c in &n.children {
                if let Some(f) = walk(c, id) {
                    return Some(f);
                }
            }
            None
        }
        walk(&doc.root, id).unwrap()
    };
    let split = engine.max_content_width(find("split"), 16.0, 16.0);
    let whole = engine.max_content_width(find("whole"), 16.0, 16.0);
    assert!(whole > 40.0, "the control measured something: {whole}");
    // Within one space width: the text node's own max-content collapses its
    // trailing space, which is a separate (known) gap in cross-node whitespace.
    assert!(
        split > whole - 6.0 && split <= whole + 1.0,
        "inline siblings must sum on one line: split={split} vs whole={whole}"
    );
}

/// A block-level child still starts a new line, so it is MAXed, not summed.
#[test]
fn layoutadv_max_content_maxes_block_siblings() {
    let mut renderer = crate::renderer::Renderer::new();
    let doc = renderer.load_html(
        "<div id=blocks><div>Hello</div><div>World</div></div><div id=one>Hello</div>",
        800.0,
    );
    let engine = renderer.layout_engine();
    let find = |id: &str| {
        fn walk<'a>(n: &'a WebCore, id: &str) -> Option<&'a WebCore> {
            if n.attributes.get("id").map(String::as_str) == Some(id) {
                return Some(n);
            }
            for c in &n.children {
                if let Some(f) = walk(c, id) {
                    return Some(f);
                }
            }
            None
        }
        walk(&doc.root, id).unwrap()
    };
    let blocks = engine.max_content_width(find("blocks"), 16.0, 16.0);
    let one = engine.max_content_width(find("one"), 16.0, 16.0);
    assert!(
        (blocks - one).abs() < 6.0,
        "two block children stack, so max-content is the wider one: {blocks} vs {one}"
    );
}

/// **`box-sizing: border-box` means the specified width ALREADY includes
/// padding and border** (css-sizing-3 §6.2). The intrinsic walk returned the
/// raw `width` and its caller then added the child's padding/border on top, so
/// a border-box child made its shrink-to-fit parent that much too wide. With
/// `* { box-sizing: border-box }` in nearly every real stylesheet, this hit
/// almost every float, inline-block and fit-content box.
#[test]
fn layoutadv_border_box_width_is_not_double_counted() {
    let mut renderer = crate::renderer::Renderer::new();
    let doc = renderer.load_html(
        "<div id=bb><div style='box-sizing:border-box;width:200px;padding:20px'>x</div></div>\
         <div id=cb><div style='box-sizing:content-box;width:160px;padding:20px'>x</div></div>",
        800.0,
    );
    let engine = renderer.layout_engine();
    let find = |id: &str| {
        fn walk<'a>(n: &'a WebCore, id: &str) -> Option<&'a WebCore> {
            if n.attributes.get("id").map(String::as_str) == Some(id) {
                return Some(n);
            }
            for c in &n.children {
                if let Some(f) = walk(c, id) {
                    return Some(f);
                }
            }
            None
        }
        walk(&doc.root, id).unwrap()
    };
    let bb = engine.max_content_width(find("bb"), 16.0, 16.0);
    let cb = engine.max_content_width(find("cb"), 16.0, 16.0);
    assert_eq!(
        bb, 200.0,
        "border-box: the 200px already includes the 40px padding"
    );
    assert_eq!(
        cb, 200.0,
        "content-box: 160 + 40 padding = 200 (the control)"
    );
}

/// **css-sizing-3 §6.1 — the `fit-content(<length>)` function form must
/// parse and clamp.** `value_parse.rs:24` only recognises the bare
/// `fit-content` keyword string; `fit-content(200px)` falls through to
/// `parse_length_inner` and comes back `Auto` (confirmed directly:
/// `parse_length("fit-content(200px)")` → `Auto` against the clean worktree).
/// As a `width` that is indistinguishable from plain `width:auto` — and a
/// block box with `width:auto` fills its containing block rather than
/// shrink-to-fitting — so the box comes out at the full available width
/// (884px in this fixture's 900px viewport) instead of clamped to 200.
///
/// The fixture's content is many short repeated words so max-content is far
/// above 200px and min-content is far below it regardless of the exact font
/// metrics — the clamp value 200 is the only number that can come out
/// correctly, so no Chrome measurement or pixel tolerance for text is
/// needed; a generous tolerance is kept only for layout rounding.
///
/// Expectation source: the fit-content(X) formula itself (X clamped between
/// min- and max-content, both of which this fixture keeps clear of 200 by a
/// wide margin), not Chrome.
/// Destination: `src/tests/test_layout_advanced.rs`.
#[test]
fn fit_content_function_form_clamps_the_box() {
    let html = r#"
        <div id="box" style="width:fit-content(200px);">
          <p style="margin:0">word word word word word word word word word word word word word word word</p>
        </div>
    "#;
    let doc = parse_and_layout(html, 900.0);
    let b = find_by_id(&doc.root, "box").unwrap();
    assert!(
        (b.layout.border_rect.w - 200.0).abs() < 3.0,
        "fit-content(200px) should clamp the box to ~200px, got {}",
        b.layout.border_rect.w
    );
}

/// **css-sizing-3 §6.1 — `min-width: max-content` must expand the box to its
/// content's max-content size, not collapse it.** `CssLength::resolve_vp`
/// (`src/types/length.rs:138`) returns `0.0` for `MinContent`/`MaxContent`/
/// `FitContent`, and `is_auto()` (`:150`) reports `true` for all three, so
/// `block.rs:404`'s `min_w` is always 0 for these keywords — a `width:0` box
/// with `min-width:max-content` stays at 0 instead of growing to fit.
///
/// Two fixed-width inline-blocks (no text) so the expected max-content is
/// exact arithmetic (50+50=100), matching the convention already used by
/// `grid_min_content_track_uses_the_min_content_contribution` in
/// `test_grid.rs` for the same reason: no font-dependent measurement.
///
/// Expectation source: spec arithmetic (sum of the two fixed widths), not Chrome.
/// Destination: `src/tests/test_layout_advanced.rs`.
///
/// Confirmed against the engine (clean worktree, HEAD 98c918e): this fixture
/// currently measures W=0.
#[test]
fn min_width_max_content_expands_a_zero_width_box() {
    let html = r#"
        <div id="box" style="width:0px; min-width:max-content;">
          <span style="display:inline-block; width:50px; height:10px"></span><span style="display:inline-block; width:50px; height:10px"></span>
        </div>
    "#;
    let doc = parse_and_layout(html, 900.0);
    let b = find_by_id(&doc.root, "box").unwrap();
    assert!(
        (b.layout.border_rect.w - 100.0).abs() < 0.5,
        "min-width:max-content on a width:0 box should give 100 (50+50), got {}",
        b.layout.border_rect.w
    );
}

// ═══════════════════════════════════════════════════════════════════════════
// Multi-column (css-multicol-1, css-break-3)
// ═══════════════════════════════════════════════════════════════════════════

/// css-multicol-1 §3.4 intrinsic sizing: min-content is the smaller of
/// column-width and the content's min-content (or, with `column-width:auto`,
/// that times column-count plus gaps); max-content is column-count times the
/// larger of column-width and the content's max-content, plus gaps. Content is
/// a 40px and a 60px inline-block (min 60, max 100). Values from Chrome 154.
#[test]
fn multicol_intrinsic_widths_multiply_columns_and_gaps() {
    let cases = [
        ("column-count:3", [320.0, 200.0, 320.0]),
        ("column-width:80px", [100.0, 60.0, 100.0]),
        ("column-width:30px", [100.0, 30.0, 100.0]),
        ("columns:3 80px", [320.0, 60.0, 320.0]),
        ("columns:2 30px", [210.0, 30.0, 210.0]),
        ("columns:2 150px", [310.0, 60.0, 310.0]),
        ("column-count:1", [100.0, 60.0, 100.0]),
    ];
    for (columns, expected) in cases {
        let doc = parse_and_layout(&format!("<!doctype html><style>body{{margin:0}}
            .c{{font-size:0;column-gap:10px;{columns}}}.c span{{display:inline-block;height:10px}}
            #a{{float:left}}#b{{width:min-content}}#c{{width:max-content}}</style>
            <div><div class=c id=a><span style=width:40px></span> <span style=width:60px></span></div></div>
            <div class=c id=b><span style=width:40px></span> <span style=width:60px></span></div>
            <div class=c id=c><span style=width:40px></span> <span style=width:60px></span></div>"),
            1000.0);
        let widths = ["a", "b", "c"].map(|id| find_by_id(&doc.root, id).unwrap().layout.border_rect.w);
        assert_eq!(widths, expected, "{columns}: float, min-content, max-content");
    }
    // A cyclic percentage width still contributes the multicol content size.
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}
        .c{font-size:0;column-gap:10px;column-count:3}.c span{display:inline-block;height:10px}</style>
        <div id=f style=float:left><div class=c id=c style=width:50%><span style=width:40px></span>
        <span style=width:60px></span></div></div>", 1000.0);
    let widths = ["f", "c"].map(|id| find_by_id(&doc.root, id).unwrap().layout.border_rect.w);
    assert_eq!(widths, [320.0, 160.0]);
}

/// A lone edge-free paragraph reached through the see-through distribution
/// fragments its lines across the columns instead of stacking in column 1
/// (Chrome 154: two equal fragments, 80px each for 24 two-letter words in
/// 100px columns at 20px monospace). Line count is font-dependent, so this
/// checks the balanced split rather than Chrome's exact height.
#[test]
fn multicol_lone_paragraph_splits_lines_across_columns() {
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}</style>
        <div id=m style='columns:2;width:200px;column-gap:0;font:20px/20px monospace'>
        <p style=margin:0 id=p>aa bb cc dd ee ff gg hh ii jj kk ll mm nn oo pp qq rr ss tt uu vv ww xx</p></div>",
        500.0);
    let m = find_by_id(&doc.root, "m").unwrap().layout.border_rect;
    let mut lines = Vec::new();
    fn collect(node: &crate::types::WebCore, out: &mut Vec<(f32, f32)>) {
        out.extend(node.layout.line_cache.iter().map(|line| (line.x, line.y)));
        for child in node.effective_children() { collect(child, out); }
    }
    collect(find_by_id(&doc.root, "m").unwrap(), &mut lines);
    assert!(lines.len() >= 4 && lines.len() % 2 == 0, "{lines:?}");
    let second = lines.iter().filter(|line| line.0 >= m.x + 100.0).count();
    assert_eq!(second * 2, lines.len(), "{lines:?}");
    assert_eq!(m.h, lines.len() as f32 * 10.0);
}

/// A lone paragraph with margins, borders and padding still fragments its
/// lines (`box-decoration-break: slice`): the collapsed top margin, border and
/// padding shorten only the first column, later columns start at the
/// container's content top, the bottom border and padding must fit in the last
/// column, and horizontal edges repeat in every column. Line boxes are 20px
/// inline-blocks; expected positions are Chrome 154's, relative to the
/// container. Balancing starts from an equal share of the whole flow, so a
/// 100px bottom margin gives (160 + 100) / 2 = 130px with six lines then two,
/// as in Chrome, although four and four would fit in 80px.
#[test]
fn multicol_paragraph_with_box_edges_splits_lines_across_columns() {
    let cases: [(&str, &str, &str, f32, &[[f32; 2]]); 6] = [
        ("", "", "margin:0 0 100px", 130.0,
            &[[0.0, 0.0], [0.0, 20.0], [0.0, 40.0], [0.0, 60.0], [0.0, 80.0], [0.0, 100.0], [100.0, 0.0], [100.0, 20.0]]),
        ("", "", "margin:10px;border:5px solid;padding:5px", 80.0,
            &[[20.0, 20.0], [20.0, 40.0], [20.0, 60.0], [120.0, 0.0], [120.0, 20.0], [120.0, 40.0]]),
        ("", "", "", 80.0,
            &[[0.0, 20.0], [0.0, 40.0], [0.0, 60.0], [100.0, 0.0], [100.0, 20.0], [100.0, 40.0]]),
        ("column-fill:auto;height:70px", "", "", 70.0,
            &[[0.0, 20.0], [0.0, 40.0], [100.0, 0.0], [100.0, 20.0], [200.0, 0.0], [200.0, 20.0]]),
        ("direction:rtl;column-gap:10px;width:210px", "", "margin:10px 5px 10px 15px;padding:0 3px", 70.0,
            &[[128.0, 10.0], [128.0, 30.0], [128.0, 50.0], [18.0, 0.0], [18.0, 20.0], [18.0, 40.0]]),
        ("", "margin:7px 0", "", 80.0,
            &[[0.0, 20.0], [0.0, 40.0], [0.0, 60.0], [100.0, 0.0], [100.0, 20.0], [100.0, 40.0]]),
    ];
    for (container, wrapper, paragraph, height, expected) in cases {
        let lines = if expected.len() == 8 { 8 } else { 6 };
        let items = "<i></i>".repeat(lines);
        let doc = parse_and_layout(&format!("<!doctype html><style>body{{margin:0}}
            #m{{columns:2;column-gap:0;width:200px;font-size:0;{container}}}
            #m i{{display:inline-block;height:20px;width:100%;vertical-align:top}}p{{margin:20px 0}}</style>
            <div id=m><div style='{wrapper}'><p id=p style='{paragraph}'>{items}</p></div></div>"), 500.0);
        let m = find_by_id(&doc.root, "m").unwrap().layout.border_rect;
        let mut actual = Vec::new();
        fn collect(node: &crate::types::WebCore, out: &mut Vec<crate::types::Rect>) {
            if node.tag == "i" { out.push(node.layout.border_rect); }
            for child in node.effective_children() { collect(child, out); }
        }
        collect(find_by_id(&doc.root, "p").unwrap(), &mut actual);
        let actual: Vec<[f32; 2]> = actual.iter().map(|r| [r.x - m.x, r.y - m.y]).collect();
        assert_eq!((m.h, actual.as_slice()), (height, expected), "{container} / {wrapper} / {paragraph}");
    }
    // The paragraph's own box is its first fragment, down to the column end.
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}
        #m{columns:2;column-gap:0;width:200px;font-size:0}
        #m i{display:inline-block;height:20px;width:100%;vertical-align:top}</style>
        <div id=m><p id=p style='margin:10px;border:5px solid;padding:5px'><i></i><i></i><i></i><i></i><i></i><i></i></p></div>",
        500.0);
    let m = find_by_id(&doc.root, "m").unwrap().layout.border_rect;
    let p = find_by_id(&doc.root, "p").unwrap().layout.border_rect;
    assert_eq!([p.x - m.x, p.y - m.y, p.w, p.h], [10.0, 10.0, 80.0, 70.0]);
    // Chrome's getClientRects(): one border box per column fragment.
    let fragments: Vec<[f32; 4]> = find_by_id(&doc.root, "p").unwrap().layout.box_fragments.iter()
        .map(|r| [r.x - m.x, r.y - m.y, r.w, r.h]).collect();
    assert_eq!(fragments, vec![[10.0, 10.0, 80.0, 70.0], [110.0, 0.0, 80.0, 70.0]]);
}

/// Column flow splits a child that straddles the column end instead of moving
/// it whole (css-break-3 §4.4): inline-only blocks break between lines
/// (respecting the default orphans/widows of 2) and empty fixed-height blocks
/// break anywhere. Balancing assumes the same splits. Expected geometry is
/// Chrome 154's, relative to the container: `lines` are the 20px
/// inline-block line boxes, `fragments` the split box's client rects.
#[test]
fn multicol_splits_straddling_paragraphs_and_tall_blocks() {
    struct Case { container: &'static str, html: &'static str, height: f32,
        lines: &'static [[f32; 2]], split: &'static str, fragments: &'static [[f32; 4]] }
    let p = |n: usize| "<i></i>".repeat(n);
    let cases = [
        Case { container: "", html: "<div class=b></div><p id=s>6</p><div class=b id=z></div>", height: 100.0,
            lines: &[[0.0, 40.0], [0.0, 60.0], [0.0, 80.0], [100.0, 0.0], [100.0, 20.0], [100.0, 40.0]],
            split: "s", fragments: &[[0.0, 40.0, 100.0, 60.0], [100.0, 0.0, 100.0, 60.0]] },
        Case { container: "", html: "<p>5</p><p id=s>5</p>", height: 115.0,
            lines: &[[0.0, 10.0], [0.0, 30.0], [0.0, 50.0], [0.0, 70.0], [0.0, 90.0],
                [100.0, 0.0], [100.0, 20.0], [100.0, 40.0], [100.0, 60.0], [100.0, 80.0]],
            split: "s", fragments: &[] },
        Case { container: "", html: "<div class=b id=s style=height:100px></div><div class=b id=z></div>", height: 65.0,
            lines: &[], split: "s", fragments: &[[0.0, 0.0, 100.0, 65.0], [100.0, 0.0, 100.0, 35.0]] },
        Case { container: "column-fill:auto;height:50px",
            html: "<div class=b id=s style=height:120px></div><div class=b id=z></div>", height: 50.0,
            lines: &[], split: "s",
            fragments: &[[0.0, 0.0, 100.0, 50.0], [100.0, 0.0, 100.0, 50.0], [200.0, 0.0, 100.0, 20.0]] },
        Case { container: "", html: "<p>3</p><div class=b id=s style=height:70px></div><p>3</p>", height: 115.0,
            lines: &[[0.0, 10.0], [0.0, 30.0], [0.0, 50.0], [100.0, 45.0], [100.0, 65.0], [100.0, 85.0]],
            split: "s", fragments: &[[0.0, 80.0, 100.0, 35.0], [100.0, 0.0, 100.0, 35.0]] },
        Case { container: "", html: "<div class=b></div><p id=s style='padding:5px;border:2px solid'>7</p>", height: 107.0,
            lines: &[[7.0, 47.0], [7.0, 67.0], [7.0, 87.0], [107.0, 0.0], [107.0, 20.0], [107.0, 40.0], [107.0, 60.0]],
            split: "s", fragments: &[[0.0, 40.0, 100.0, 67.0], [100.0, 0.0, 100.0, 87.0]] },
    ];
    for case in cases {
        let mut html = case.html.to_string();
        for n in [7, 6, 5, 3] { html = html.replace(&format!(">{n}<"), &format!(">{}<", p(n))); }
        let doc = parse_and_layout(&format!("<!doctype html><style>body{{margin:0}}
            #m{{columns:2;column-gap:0;width:200px;font-size:0;{}}}
            #m i{{display:inline-block;height:20px;width:100%;vertical-align:top}}p{{margin:10px 0}}
            .b{{height:30px}}</style><div id=m>{html}</div>", case.container), 500.0);
        let m = find_by_id(&doc.root, "m").unwrap().layout.border_rect;
        let mut lines = Vec::new();
        fn collect(node: &crate::types::WebCore, out: &mut Vec<crate::types::Rect>) {
            if node.tag == "i" { out.push(node.layout.border_rect); }
            for child in node.effective_children() { collect(child, out); }
        }
        collect(find_by_id(&doc.root, "m").unwrap(), &mut lines);
        let lines: Vec<[f32; 2]> = lines.iter().map(|r| [r.x - m.x, r.y - m.y]).collect();
        let split = find_by_id(&doc.root, case.split).unwrap();
        let fragments: Vec<[f32; 4]> = split.layout.box_fragments.iter()
            .map(|r| [r.x - m.x, r.y - m.y, r.w, r.h]).collect();
        assert_eq!((m.h, lines.as_slice(), fragments.as_slice()), (case.height, case.lines, case.fragments),
            "{}", case.html);
        if let Some(z) = find_by_id(&doc.root, "z") {
            let z = z.layout.border_rect;
            let expected = match case.height as i32 { 100 => [100.0, 70.0], 65 => [100.0, 35.0], _ => [200.0, 20.0] };
            assert_eq!([z.x - m.x, z.y - m.y], expected, "{}", case.html);
        }
        // The split box's own border box is its first fragment.
        if let Some(first) = case.fragments.first() {
            let b = split.layout.border_rect;
            assert_eq!([b.x - m.x, b.y - m.y, b.w, b.h], *first, "{}", case.html);
        }
    }
}

/// Balancing splits an empty block that straddles the balanced height, as
/// Chrome 154 does, with sibling margins collapsed (including a negative one)
/// and truncated at the break. Rects are each child's fragments relative to
/// the container.
#[test]
fn multicol_balancing_splits_the_item_straddling_the_balanced_height() {
    let cases: [(&str, f32, &[&[[f32; 4]]]); 3] = [
        ("<div style='margin:5px 0'></div><div style='margin:15px 0'></div><div style='margin:-5px 0'></div><div style='margin:30px 0'></div>",
            82.5, &[&[[0.0, 5.0, 100.0, 20.0]], &[[0.0, 40.0, 100.0, 20.0]],
                &[[0.0, 70.0, 100.0, 12.5], [100.0, 0.0, 100.0, 7.5]], &[[100.0, 32.5, 100.0, 20.0]]]),
        ("<div></div><div></div><div style='margin-bottom:30px'></div>", 60.0,
            &[&[[0.0, 10.0, 100.0, 20.0]], &[[0.0, 40.0, 100.0, 20.0]], &[[100.0, 0.0, 100.0, 20.0]]]),
        ("<div></div><div></div><div></div>", 50.0,
            &[&[[0.0, 10.0, 100.0, 20.0]], &[[0.0, 40.0, 100.0, 10.0], [100.0, 0.0, 100.0, 10.0]],
                &[[100.0, 20.0, 100.0, 20.0]]]),
    ];
    for (html, height, expected) in cases {
        let doc = parse_and_layout(&format!("<!doctype html><style>body{{margin:0}}
            #m{{columns:2;column-gap:0;width:200px}}#m>div{{height:20px;margin:10px 0}}</style>
            <div id=m>{html}</div>"), 500.0);
        let m = find_by_id(&doc.root, "m").unwrap();
        let o = m.layout.border_rect;
        let actual: Vec<Vec<[f32; 4]>> = m.effective_children().iter().filter(|c| c.tag == "div").map(|c| {
            let rects = if c.layout.box_fragments.is_empty() { vec![c.layout.border_rect] }
                else { c.layout.box_fragments.clone() };
            rects.iter().map(|r| [r.x - o.x, r.y - o.y, r.w, r.h]).collect()
        }).collect();
        let expected: Vec<Vec<[f32; 4]>> = expected.iter().map(|r| r.to_vec()).collect();
        assert_eq!((o.h, actual), (height, expected), "{html}");
    }
}

/// Fragmentation reaches into nested blocks: a wrapper whose children are a
/// block and a paragraph breaks inside the paragraph, and a bordered box
/// around a tall empty block fragments with it (slice: the wrapper's top
/// edges stay in the first column, its bottom edges in the last). Chrome 154
/// client rects relative to the container.
#[test]
fn multicol_splits_nested_block_content() {
    let lines = "<i></i>".repeat(5);
    let cases: Vec<(String, f32, Vec<(&str, Vec<[f32; 4]>)>)> = vec![
        (format!("<section id=w><div class=b id=a></div><p id=p>{lines}</p></section><div class=b id=z></div>"), 100.0,
            vec![("w", vec![[0.0, 0.0, 100.0, 100.0], [100.0, 0.0, 100.0, 40.0]]),
                ("a", vec![[0.0, 0.0, 100.0, 30.0]]),
                ("p", vec![[0.0, 40.0, 100.0, 60.0], [100.0, 0.0, 100.0, 40.0]]),
                ("z", vec![[100.0, 50.0, 100.0, 30.0]])]),
        ("<div id=w style='border:3px solid;padding:2px'><div class=b id=a style=height:120px></div></div>".into(), 65.0,
            vec![("w", vec![[0.0, 0.0, 100.0, 65.0], [100.0, 0.0, 100.0, 65.0]]),
                ("a", vec![[5.0, 5.0, 90.0, 60.0], [105.0, 0.0, 90.0, 60.0]])]),
    ];
    for (html, height, expected) in cases {
        let doc = parse_and_layout(&format!("<!doctype html><style>body{{margin:0}}
            #m{{columns:2;column-gap:0;width:200px;font-size:0}}
            #m i{{display:inline-block;height:20px;width:100%;vertical-align:top}}p{{margin:10px 0}}
            .b{{height:30px}}</style><div id=m>{html}</div>"), 500.0);
        let m = find_by_id(&doc.root, "m").unwrap().layout.border_rect;
        let actual: Vec<(&str, Vec<[f32; 4]>)> = expected.iter().map(|(id, _)| {
            let node = find_by_id(&doc.root, id).unwrap();
            let rects = if node.layout.box_fragments.is_empty() { vec![node.layout.border_rect] }
                else { node.layout.box_fragments.clone() };
            (*id, rects.iter().map(|r| [r.x - m.x, r.y - m.y, r.w, r.h]).collect())
        }).collect();
        assert_eq!((m.h, actual), (height, expected), "{html}");
    }
}

/// A wrapper taller than its children (a definite `height`) breaks in the
/// empty space below them like a childless sized block: its last child keeps
/// one fragment and the wrapper continues through the next columns (WPT
/// css-multicol `column-rule-002`). The child used to be cut with the
/// wrapper's fragments.
#[test]
fn multicol_sized_wrapper_breaks_below_its_children() {
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}</style>\
        <div id=m style='columns:3;column-gap:30px;column-fill:auto;width:180px;height:100px'>\
        <div id=w style='height:250px'><div style='height:30px'></div><div id=c style='height:40px'></div></div></div>", 500.0);
    let m = find_by_id(&doc.root, "m").unwrap().layout.border_rect;
    let rects = |id: &str| {
        let node = find_by_id(&doc.root, id).unwrap();
        let rects = if node.layout.box_fragments.is_empty() { vec![node.layout.border_rect] }
            else { node.layout.box_fragments.clone() };
        rects.iter().map(|r| [r.x - m.x, r.y - m.y, r.w, r.h]).collect::<Vec<_>>()
    };
    assert_eq!(rects("c"), vec![[0.0, 30.0, 40.0, 40.0]]);
    assert_eq!(rects("w"), vec![[0.0, 0.0, 40.0, 100.0], [70.0, 0.0, 40.0, 100.0], [140.0, 0.0, 40.0, 50.0]]);
    // A sized block holding a line balances like an empty one (Chrome 154:
    // 100/100; WPT `multicol-span-all-rule-001`), its line in the first column.
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}</style>\
        <div id=m style='columns:2;column-gap:0;width:200px'><div id=b style='height:200px'>x</div></div>", 500.0);
    let m = find_by_id(&doc.root, "m").unwrap().layout.border_rect;
    let b = find_by_id(&doc.root, "b").unwrap();
    let rects: Vec<[f32; 4]> = b.layout.box_fragments.iter().map(|r| [r.x - m.x, r.y - m.y, r.w, r.h]).collect();
    assert_eq!((m.h, rects), (100.0, vec![[0.0, 0.0, 100.0, 100.0], [100.0, 0.0, 100.0, 100.0]]));
    assert!(b.layout.line_cache[0].y - m.y < 20.0);
    // A split box's cut-off part adds no overflow below its first fragment
    // (WPT `equal-gap-and-rule` scrolled the page).
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}</style>\
        <div id=m style='columns:8;column-fill:auto;column-gap:5px;width:100px;height:100px'>\
        <div style='height:800px'></div></div>", 500.0);
    assert_eq!(find_by_id(&doc.root, "m").unwrap().layout.scroll_height, 100.0);
}

/// Column-flow children and spanners resolve percentage heights against the
/// multicol container's definite height (Chrome 154; WPT
/// `multicol-span-all-children-height-001`): two 100px halves around a 100px
/// spanner in a 200px container.
#[test]
fn multicol_children_resolve_percentage_heights_against_the_container() {
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}</style>\
        <div id=m style='columns:2;column-gap:0;width:200px;height:200px'><div id=a style='height:50%'>a</div>\
        <div id=s style='column-span:all;height:50%'></div><div id=b style='height:50%'>b</div></div>", 500.0);
    let m = find_by_id(&doc.root, "m").unwrap().layout.border_rect;
    let rects = |id: &str| {
        let node = find_by_id(&doc.root, id).unwrap();
        let rects = if node.layout.box_fragments.is_empty() { vec![node.layout.border_rect] }
            else { node.layout.box_fragments.clone() };
        rects.iter().map(|r| [r.x - m.x, r.y - m.y, r.w, r.h]).collect::<Vec<_>>()
    };
    assert_eq!(rects("a"), vec![[0.0, 0.0, 100.0, 50.0], [100.0, 0.0, 100.0, 50.0]]);
    assert_eq!(rects("s"), vec![[0.0, 50.0, 200.0, 100.0]]);
    assert_eq!(rects("b"), vec![[0.0, 150.0, 100.0, 50.0], [100.0, 150.0, 100.0, 50.0]]);
}

/// List items fragment like blocks (between and inside their lines), a lone
/// paragraph the container cannot fragment as its own line flow (negative
/// wrapper margin, `box-decoration-break: clone`) splits through the general
/// column flow with its wrappers, and cloned boxes repeat their borders and
/// padding at every break (css-break-3 §5.4). Client rects relative to the
/// container are Chrome 154's, except `clone-tall`: Chrome balances that one
/// to 59px (fragments 53/47 tall), while the shortest fitting height, which
/// css-multicol-1 §7 balancing asks for, is 56px with two equal fragments.
#[test]
fn multicol_splits_list_items_and_cloned_boxes() {
    let i = |n: usize| "<i></i>".repeat(n);
    let clone = "box-decoration-break:clone";
    let cases: Vec<(&str, String, f32, Vec<(&str, Vec<[f32; 4]>)>)> = vec![
        ("list", format!("<ul id=u style=orphans:1;widows:1><li id=a>{}</li><li id=b>{}</li><li id=c>{}</li></ul>", i(3), i(3), i(2)), 80.0,
            vec![("u", vec![[0.0, 0.0, 100.0, 80.0], [100.0, 0.0, 100.0, 80.0]]),
                ("a", vec![[20.0, 0.0, 80.0, 60.0]]),
                ("b", vec![[20.0, 60.0, 80.0, 20.0], [120.0, 0.0, 80.0, 40.0]]),
                ("c", vec![[120.0, 40.0, 80.0, 40.0]])]),
        ("lone-li", format!("<ul id=u><li id=a>{}</li></ul>", i(5)), 60.0,
            vec![("u", vec![[0.0, 0.0, 100.0, 60.0], [100.0, 0.0, 100.0, 40.0]]),
                ("a", vec![[20.0, 0.0, 80.0, 60.0], [120.0, 0.0, 80.0, 40.0]])]),
        ("negative", format!("<section id=s style=margin-top:-10px><p id=p>{}</p></section>", i(6)), 65.0,
            vec![("s", vec![[0.0, 0.0, 100.0, 65.0], [100.0, 0.0, 100.0, 60.0]]),
                ("p", vec![[0.0, 0.0, 100.0, 65.0], [100.0, 0.0, 100.0, 60.0]])]),
        ("clone-lines", format!("<p id=p style='border:3px solid;padding:2px;{clone}'>{}</p>", i(6)), 80.0,
            vec![("p", vec![[0.0, 10.0, 100.0, 70.0], [100.0, 0.0, 100.0, 70.0]])]),
        ("clone-blocks", format!("<div id=w style='border:3px solid;padding:2px;{clone}'>{}</div>",
            "<div class=b></div>".repeat(4)), 70.0,
            vec![("w", vec![[0.0, 0.0, 100.0, 70.0], [100.0, 0.0, 100.0, 70.0]])]),
        ("clone-tall", format!("<div id=w style='border:3px solid;{clone}'><div id=t style=height:100px></div></div>"), 56.0,
            vec![("w", vec![[0.0, 0.0, 100.0, 56.0], [100.0, 0.0, 100.0, 56.0]]),
                ("t", vec![[3.0, 3.0, 94.0, 50.0], [103.0, 3.0, 94.0, 50.0]])]),
    ];
    for (name, html, height, expected) in cases {
        let doc = parse_and_layout(&format!("<!doctype html><style>body{{margin:0}}
            #m{{columns:2;column-gap:0;width:200px;font-size:0}}
            #m i{{display:inline-block;height:20px;width:100%;vertical-align:top}}p{{margin:10px 0}}
            ul{{margin:0;padding:0 0 0 20px}}.b{{height:30px}}</style><div id=m>{html}</div>"), 500.0);
        let m = find_by_id(&doc.root, "m").unwrap().layout.border_rect;
        let actual: Vec<(&str, Vec<[f32; 4]>)> = expected.iter().map(|(id, _)| {
            let node = find_by_id(&doc.root, id).unwrap();
            let rects = if node.layout.box_fragments.is_empty() { vec![node.layout.border_rect] }
                else { node.layout.box_fragments.clone() };
            (*id, rects.iter().map(|r| [r.x - m.x, r.y - m.y, r.w, r.h]).collect())
        }).collect();
        assert_eq!((m.h, actual), (height, expected), "{name}");
    }
}

/// Forced breaks between nested siblings split their wrapper (css-break-3
/// §3.1), balancing starts from Chrome's per-run guess, and a lone wrapper
/// the container distributes through reports one fragment per column
/// instead of the whole container area. Chrome 154 client rects.
#[test]
fn multicol_forced_breaks_inside_nested_content_and_wrapper_fragments() {
    let b = |id: &str, style: &str| format!("<div class=b id={id} style='{style}'></div>");
    let cases: Vec<(String, f32, Vec<(&str, Vec<[f32; 4]>)>)> = vec![
        (format!("<section id=w>{}{}{}</section>", b("a", ""), b("c", "break-before:column"), b("d", "")), 60.0,
            vec![("w", vec![[0.0, 0.0, 100.0, 60.0], [100.0, 0.0, 100.0, 60.0]]),
                ("a", vec![[0.0, 0.0, 100.0, 30.0]]), ("c", vec![[100.0, 0.0, 100.0, 30.0]]),
                ("d", vec![[100.0, 30.0, 100.0, 30.0]])]),
        (format!("<section id=w>{}{}</section>{}", b("a", "break-after:column"), b("c", ""), b("d", "")), 60.0,
            vec![("w", vec![[0.0, 0.0, 100.0, 60.0], [100.0, 0.0, 100.0, 30.0]]),
                ("a", vec![[0.0, 0.0, 100.0, 30.0]]), ("c", vec![[100.0, 0.0, 100.0, 30.0]]),
                ("d", vec![[100.0, 30.0, 100.0, 30.0]])]),
        (format!("<section id=w>{}{}{}</section>", b("a", ""), b("c", ""), b("d", "")), 45.0,
            vec![("w", vec![[0.0, 0.0, 100.0, 45.0], [100.0, 0.0, 100.0, 45.0]]),
                ("c", vec![[0.0, 30.0, 100.0, 15.0], [100.0, 0.0, 100.0, 15.0]])]),
    ];
    for (html, height, expected) in cases {
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html(&format!("<!doctype html><style>body{{margin:0}}
            #m{{columns:2;column-gap:0;width:200px}}.b{{height:30px}}</style><div id=m>{html}</div>"), 500.0);
        let m = find_by_id(&doc.root, "m").unwrap().layout.border_rect;
        let actual: Vec<(&str, Vec<[f32; 4]>)> = expected.iter().map(|(id, _)| {
            let node = find_by_id(&doc.root, id).unwrap();
            let rects = if node.layout.box_fragments.is_empty() { vec![node.layout.border_rect] }
                else { node.layout.box_fragments.clone() };
            (*id, rects.iter().map(|r| [r.x - m.x, r.y - m.y, r.w, r.h]).collect())
        }).collect();
        assert_eq!((m.h, actual), (height, expected), "{html}");
        // Content in the wrapper's second fragment is still hit.
        let d = doc.get_element_by_id("d").unwrap();
        let r = doc.get_bounding_client_rect(d).unwrap();
        assert_eq!(crate::layout::hit_test::hit_test_box_at(&doc.root, (r.x + 5.0, r.y + 5.0), 0), d, "{html}");
    }
}

/// Client rects of `ids` relative to `#m`, with its height (block fragments
/// when a box has several).
fn multicol_rects(html: &str, ids: &[&str]) -> (f32, Vec<(String, Vec<[f32; 4]>)>) {
    let doc = parse_and_layout(html, 500.0);
    let m = find_by_id(&doc.root, "m").unwrap().layout.border_rect;
    (m.h, ids.iter().map(|id| {
        let node = find_by_id(&doc.root, id).unwrap();
        let rects = if node.layout.box_fragments.is_empty() { vec![node.layout.border_rect] }
            else { node.layout.box_fragments.clone() };
        (id.to_string(), rects.iter().map(|r| [r.x - m.x, r.y - m.y, r.w, r.h]).collect())
    }).collect())
}

/// Floats in the column flow (css-multicol-1 §3, CSS 2 §9.5.1) take no
/// flow space: one is placed at the cursor, or, when its margin box does not
/// fit, at the top of the next column while the flow stays, and the boxes
/// after it in that column flow beside it. A monolithic float bounds the
/// balanced height; a block float fragments at the column end. Chrome 154
/// client rects relative to the container.
#[test]
fn multicol_floats_take_no_flow_and_move_or_split_at_column_ends() {
    let b = |id: &str, style: &str| format!("<div class=b id={id} style='{style}'></div>");
    let f = |id: &str, style: &str| format!("<div class=f id={id} style='{style}'></div>");
    let canvas = |id: &str, h: u32, style: &str|
        format!("<canvas class=f id={id} width=50 height={h} style='height:{h}px;{style}'></canvas>");
    let cases: Vec<(&str, String, f32, Vec<(&str, Vec<[f32; 4]>)>)> = vec![
        ("next-column", [b("a", ""), b("b", ""), f("f", ""), b("c", ""), b("d", "")].concat(), 60.0,
            vec![("f", vec![[100.0, 0.0, 50.0, 30.0]]), ("c", vec![[100.0, 0.0, 100.0, 30.0]]),
                ("d", vec![[100.0, 30.0, 100.0, 30.0]])]),
        ("see-through", format!("<section id=w>{}</section>",
            [b("a", ""), b("b", ""), f("f", ""), b("c", ""), b("d", "")].concat()), 60.0,
            vec![("w", vec![[0.0, 0.0, 100.0, 60.0], [100.0, 0.0, 100.0, 60.0]]),
                ("f", vec![[100.0, 0.0, 50.0, 30.0]]), ("c", vec![[100.0, 0.0, 100.0, 30.0]])]),
        ("tall-monolithic", [b("a", ""), canvas("f", 80, ""), b("c", "")].concat(), 80.0,
            vec![("f", vec![[100.0, 0.0, 50.0, 80.0]]), ("c", vec![[0.0, 30.0, 100.0, 30.0]])]),
        ("margins", [b("a", ""), canvas("f", 30, "margin:5px"), b("c", ""), b("d", "")].concat(), 45.0,
            vec![("f", vec![[105.0, 5.0, 50.0, 30.0]]),
                ("c", vec![[0.0, 30.0, 100.0, 15.0], [100.0, 0.0, 100.0, 15.0]]),
                ("d", vec![[100.0, 15.0, 100.0, 30.0]])]),
        ("flow-stays", [b("a", "height:40px"), canvas("f", 30, ""), b("c", "height:10px"), b("d", "height:40px")].concat(), 45.0,
            vec![("f", vec![[100.0, 0.0, 50.0, 30.0]]),
                ("c", vec![[0.0, 40.0, 100.0, 5.0], [100.0, 0.0, 100.0, 5.0]]),
                ("d", vec![[100.0, 5.0, 100.0, 40.0]])]),
        ("right", [b("a", "height:50px"), f("f", "height:20px;float:right"), b("c", "height:20px"), b("d", "")].concat(), 50.0,
            vec![("f", vec![[150.0, 0.0, 50.0, 20.0]]), ("c", vec![[100.0, 0.0, 100.0, 20.0]]),
                ("d", vec![[100.0, 20.0, 100.0, 30.0]])]),
        ("split-first", [f("f", "height:50px"), b("a", ""), b("b", ""), b("c", "")].concat(), 45.0,
            vec![("f", vec![[0.0, 0.0, 50.0, 45.0], [100.0, 0.0, 50.0, 5.0]]),
                ("a", vec![[0.0, 0.0, 100.0, 30.0]]),
                ("b", vec![[0.0, 30.0, 100.0, 15.0], [100.0, 0.0, 100.0, 15.0]]),
                ("c", vec![[100.0, 15.0, 100.0, 30.0]])]),
        ("split-raises-height", [b("a", ""), f("f", "height:50px"), b("c", "")].concat(), 40.0,
            vec![("f", vec![[0.0, 30.0, 50.0, 10.0], [100.0, 0.0, 50.0, 40.0]]),
                ("c", vec![[0.0, 30.0, 100.0, 10.0], [100.0, 0.0, 100.0, 20.0]])]),
    ];
    for (name, html, height, expected) in cases {
        let ids: Vec<&str> = expected.iter().map(|(id, _)| *id).collect();
        let (h, actual) = multicol_rects(&format!("<!doctype html><style>body{{margin:0}}
            #m{{columns:2;column-gap:0;width:200px;font-size:0}}.b{{height:30px}}
            .f{{float:left;width:50px;height:30px}}</style><div id=m>{html}</div>"), &ids);
        let expected: Vec<(String, Vec<[f32; 4]>)> = expected.into_iter().map(|(id, r)| (id.to_string(), r)).collect();
        assert_eq!((h, actual), (height, expected), "{name}");
    }
    // With a fixed height, a paragraph after a float moved to the next
    // column wraps beside it there (Chrome 154: its first line starts at
    // the float's right edge).
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}
        #m{columns:2;column-gap:0;width:200px;column-fill:auto;height:60px;font:16px/20px monospace}
        p{margin:0}</style><div id=m><div style=height:60px></div>
        <canvas id=f width=50 height=30 style=float:left;width:50px;height:30px></canvas>
        <p id=p><span id=s>xx</span> xx xx xx</p></div>", 500.0);
    let m = find_by_id(&doc.root, "m").unwrap().layout.border_rect;
    let rect = |id: &str| { let r = find_by_id(&doc.root, id).unwrap().layout.border_rect;
        [r.x - m.x, r.y - m.y, r.w, r.h] };
    let span = doc.get_client_rects(doc.get_element_by_id("s").unwrap())[0];
    assert_eq!((rect("f"), rect("p"), span.x - m.x), ([100.0, 0.0, 50.0, 30.0], [100.0, 0.0, 100.0, 40.0], 150.0));
}

/// Spanners end a column row: the row's trailing margin truncates at its
/// balanced height, and a wrapper the container sees through reports one
/// fragment per used column of every row, its first starting where the
/// collapsed margins put its first child. Chrome 154 client rects.
#[test]
fn multicol_spanner_rows_truncate_margins_and_fragment_wrappers() {
    let lines = |n: usize| "<i></i>".repeat(n);
    let span = |id: &str| format!("<h2 id={id}></h2>");
    let b = |id: &str| format!("<div class=b id={id}></div>");
    let cases: Vec<(&str, String, f32, Vec<(&str, Vec<[f32; 4]>)>)> = vec![
        ("trailing-margin", format!("<p id=p>{}</p>{}", lines(3), span("h")), 50.0,
            vec![("p", vec![[0.0, 10.0, 100.0, 30.0], [100.0, 0.0, 100.0, 40.0]]),
                ("h", vec![[0.0, 40.0, 200.0, 10.0]])]),
        ("kept-margin", format!("<div class=b id=a style=margin-bottom:20px></div>\
            <div class=b id=c style=margin-bottom:20px></div>{}", span("h")), 60.0,
            vec![("c", vec![[100.0, 0.0, 100.0, 30.0]]), ("h", vec![[0.0, 50.0, 200.0, 10.0]])]),
        ("paragraph-rows", format!("<section id=w><p id=p>{}</p>{}<p id=q>{}</p></section>",
            lines(3), span("h"), lines(3)), 90.0,
            vec![("w", vec![[0.0, 10.0, 100.0, 30.0], [100.0, 0.0, 100.0, 40.0],
                    [0.0, 50.0, 100.0, 40.0], [100.0, 50.0, 100.0, 40.0]]),
                ("h", vec![[0.0, 40.0, 200.0, 10.0]]),
                ("q", vec![[0.0, 60.0, 100.0, 30.0], [100.0, 50.0, 100.0, 40.0]])]),
        ("block-rows", format!("<section id=w>{}{}{}{}{}{}</section>", b("a"), b("b"), b("c"), span("h"), b("d"), b("e")), 85.0,
            vec![("w", vec![[0.0, 0.0, 100.0, 45.0], [100.0, 0.0, 100.0, 45.0],
                    [0.0, 55.0, 100.0, 30.0], [100.0, 55.0, 100.0, 30.0]]),
                ("h", vec![[0.0, 45.0, 200.0, 10.0]]), ("e", vec![[100.0, 55.0, 100.0, 30.0]])]),
    ];
    for (name, html, height, expected) in cases {
        let ids: Vec<&str> = expected.iter().map(|(id, _)| *id).collect();
        let (h, actual) = multicol_rects(&format!("<!doctype html><style>body{{margin:0}}
            #m{{columns:2;column-gap:0;width:200px;font-size:0}}
            #m i{{display:inline-block;height:20px;width:100%;vertical-align:top}}
            p{{margin:10px 0;orphans:1;widows:1}}.b{{height:30px}}
            h2{{column-span:all;height:10px;margin:0}}</style><div id=m>{html}</div>"), &ids);
        let expected: Vec<(String, Vec<[f32; 4]>)> = expected.into_iter().map(|(id, r)| (id.to_string(), r)).collect();
        assert_eq!((h, actual), (height, expected), "{name}");
    }
}

/// `box-decoration-break: clone` paints every column fragment as a whole
/// box: the first column also gets the bottom border and the second the top
/// border, which `slice` leaves out.
#[test]
fn multicol_cloned_fragments_paint_all_borders() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<!doctype html><style>body{margin:0}
        #m{columns:2;column-gap:0;width:200px}#m div div{height:30px}
        #w{border:4px solid rgb(255,0,0);padding:1px;background:rgb(0,0,255);box-decoration-break:clone}</style>
        <div id=m><div id=w><div></div><div></div><div></div><div></div></div></div>", 300.0);
    let w = doc.get_element_by_id("w").unwrap();
    let rects: Vec<[f32; 4]> = doc.get_client_rects(w).iter().map(|r| [r.x, r.y, r.w, r.h]).collect();
    assert_eq!(rects, vec![[0.0, 0.0, 100.0, 70.0], [100.0, 0.0, 100.0, 70.0]]);
    let mut pixmap = tiny_skia::Pixmap::new(300, 100).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    let at = |x: u32, y: u32| {
        let p = pixmap.pixel(x, y).unwrap().demultiply();
        (p.red(), p.green(), p.blue(), p.alpha())
    };
    let (red, blue) = ((255, 0, 0, 255), (0, 0, 255, 255));
    assert_eq!([at(50, 1), at(50, 67), at(150, 1), at(150, 67), at(50, 40), at(150, 40)],
        [red, red, red, red, blue, blue]);
}

/// A sliced box's outer shadow is cut only where the box breaks: it shows
/// beside each fragment, above the first and below the last (Chrome 154
/// pixels).
#[test]
fn multicol_split_box_shadow_survives_beside_fragments() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<!doctype html><style>body{margin:0}
        #m{columns:2;column-gap:20px;width:220px;margin-top:20px}
        #s{height:100px;background:rgb(0,0,255);box-shadow:0 0 0 5px rgb(0,255,0)}</style>
        <div id=m><div id=s></div><div style=height:30px></div></div>", 300.0);
    let mut pixmap = tiny_skia::Pixmap::new(300, 150).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    let at = |x: u32, y: u32| {
        let p = pixmap.pixel(x, y).unwrap().demultiply();
        (p.red(), p.green(), p.blue())
    };
    let (green, blue, white) = ((0, 255, 0), (0, 0, 255), (255, 255, 255));
    assert_eq!([at(50, 17), at(170, 17), at(117, 30), at(3, 30), at(50, 87), at(170, 57), at(170, 52)],
        [green, white, green, blue, white, green, blue]);
}

/// A cell spanning a collapsed row keeps the content laid out at the visible
/// size but clips it to its (shorter) border box, as WPT
/// `visibility-collapse-rowspan-005` and `-colspan-003` require
/// (css-tables-3 §visibility-collapse-cell-rendering). Chrome 154 lets the
/// red block overflow into the next row; we follow the spec and WPT.
#[test]
fn spanning_cell_contents_clip_at_collapsed_tracks() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<!doctype html><style>body{margin:0;font:16px/20px Arial}
        table{border-spacing:0}td{padding:0;width:30px;height:20px}</style>
        <table><tr><td id=c rowspan=2 style=vertical-align:top><div style='height:60px;width:20px;background:rgb(255,0,0)'></div></td>
        <td>x</td></tr><tr style=visibility:collapse><td>y</td></tr><tr><td>z</td><td>w</td></tr></table>", 300.0);
    let c = doc.get_element_by_id("c").unwrap();
    let b = doc.get_bounding_client_rect(c).unwrap();
    assert_eq!([b.x, b.y, b.w, b.h], [0.0, 0.0, 30.0, 30.0]);
    let mut pixmap = tiny_skia::Pixmap::new(100, 80).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    let red = |x: u32, y: u32| {
        let p = pixmap.pixel(x, y).unwrap().demultiply();
        (p.red(), p.green(), p.blue(), p.alpha()) == (255, 0, 0, 255)
    };
    assert!(red(10, 25), "content inside the cell paints");
    assert!(!red(10, 40), "content overflowing into the collapsed track is clipped");
}

/// Collapsed column likewise narrows a colspan cell and clips its text.
#[test]
fn colspan_cell_clips_at_collapsed_column() {
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}table{border-spacing:0}td{padding:0}</style>
        <table><col><col style=visibility:collapse><col><tr><td style=width:30px>a</td><td style=width:40px>b</td>
        <td style=width:30px>c</td></tr><tr><td id=s colspan=3>x</td></tr></table>", 300.0);
    let s = find_by_id(&doc.root, "s").unwrap();
    assert_eq!(s.layout.border_rect.w, 60.0);
    assert!(s.layout.collapsed_track_clip());
}

/// A split block paints and reports each fragment (css-break-3 §5.4
/// `box-decoration-break: slice`): the first fragment has the top border, the
/// last the bottom one, and nothing paints below the first column's end.
/// `getClientRects()` lists the fragments, as in Chrome 154.
#[test]
fn multicol_split_block_slices_decorations_and_client_rects() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<!doctype html><style>body{margin:0}
        #m{columns:2;column-gap:0;width:200px}
        #s{box-sizing:border-box;height:100px;border:4px solid rgb(255,0,0);background:rgb(0,0,255)}</style>
        <div id=m><div id=s></div><div style=height:30px></div></div>", 300.0);
    let s = doc.get_element_by_id("s").unwrap();
    let rects: Vec<[f32; 4]> = doc.get_client_rects(s).iter().map(|r| [r.x, r.y, r.w, r.h]).collect();
    assert_eq!(rects, vec![[0.0, 0.0, 100.0, 65.0], [100.0, 0.0, 100.0, 35.0]]);
    // Chrome 154: the bounding rect and offset size are the fragments'
    // union; the client size stays the unfragmented box's (100 - 8 borders).
    let b = doc.get_bounding_client_rect(s).unwrap();
    assert_eq!([b.x, b.y, b.w, b.h], [0.0, 0.0, 200.0, 65.0]);
    assert_eq!((doc.offset_width(s), doc.offset_height(s)), (200.0, 65.0));
    assert_eq!((doc.client_width(s), doc.client_height(s)), (92.0, 92.0));
    // The second fragment is hit as the split box.
    assert_eq!(crate::layout::hit_test::hit_test_box_at(&doc.root, (150.0, 10.0), 0), s);
    let mut pixmap = tiny_skia::Pixmap::new(300, 120).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    let at = |x: u32, y: u32| {
        let p = pixmap.pixel(x, y).unwrap().demultiply();
        (p.red(), p.green(), p.blue(), p.alpha())
    };
    let (red, blue) = ((255, 0, 0, 255), (0, 0, 255, 255));
    assert_eq!([at(50, 2), at(50, 62), at(150, 1), at(150, 33)], [red, blue, blue, red]);
    assert_ne!(at(50, 80), blue, "the unfragmented box is clipped to its fragments");
    assert_ne!(at(150, 50), blue);
}

/// Sibling margins collapse inside a column (the content is one block flow),
/// truncate at an unforced column break and survive a forced one (css-break-3
/// §5.2). A float with `column-span:all` stays in the flow (§6.1). Border
/// boxes relative to the container, from Chrome 154.
#[test]
fn multicol_collapses_sibling_margins_and_truncates_them_at_breaks() {
    let cases: [(&str, &str, f32, [[f32; 2]; 4]); 3] = [
        ("", "", 65.0, [[0.0, 10.0], [0.0, 40.0], [100.0, 0.0], [100.0, 30.0]]),
        ("column-fill:auto;height:60px", "", 60.0,
            [[0.0, 10.0], [0.0, 40.0], [100.0, 0.0], [100.0, 30.0]]),
        ("", "break-before:column", 100.0,
            [[0.0, 10.0], [100.0, 10.0], [100.0, 40.0], [100.0, 70.0]]),
    ];
    for (container, second, height, expected) in cases {
        let doc = parse_and_layout(&format!("<!doctype html><style>body{{margin:0}}
            #m{{columns:2;column-gap:0;width:200px;{container}}}#m>div{{height:20px;margin:10px 0}}</style>
            <div id=m><div id=c0></div><div id=c1 style='{second}'></div><div id=c2></div><div id=c3></div></div>"),
            500.0);
        let m = find_by_id(&doc.root, "m").unwrap().layout.border_rect;
        let actual = ["c0", "c1", "c2", "c3"].map(|id| {
            let r = find_by_id(&doc.root, id).unwrap().layout.border_rect;
            [r.x - m.x, r.y - m.y]
        });
        assert_eq!((m.h, actual), (height, expected), "{container} / {second}");
    }
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}
        #m{columns:2;column-gap:0;width:200px}#m>div{height:20px}</style>
        <div id=m><div></div><div id=f style='column-span:all;float:left;width:50px'></div><div></div></div>",
        500.0);
    let m = find_by_id(&doc.root, "m").unwrap();
    assert_eq!(m.layout.multicol.as_ref().unwrap().rows.len(), 1, "a floated box does not span");
    assert_eq!(find_by_id(&doc.root, "f").unwrap().layout.border_rect.w, 50.0);
    // A descendant's top margin collapses through its parent (Chrome: h=40,
    // inner (0,15), then (100,0) and (100,20)).
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}
        #n{columns:2;column-gap:0;width:200px}#n div{height:20px}</style>
        <div id=n><section><div id=n0 style='margin-top:15px'></div></section>
        <div id=n1 style='margin-top:5px'></div><div id=n2></div></div>", 500.0);
    let n = find_by_id(&doc.root, "n").unwrap().layout.border_rect;
    let nested = ["n0", "n1", "n2"].map(|id| {
        let r = find_by_id(&doc.root, id).unwrap().layout.border_rect;
        [r.x - n.x, r.y - n.y]
    });
    assert_eq!((n.h, nested), (40.0, [[0.0, 15.0], [100.0, 0.0], [100.0, 20.0]]));
}

/// **css-multicol-1 §7, §8.2 — `column-fill: auto` with a constrained
/// `height` must overflow into a second column once the first is full.**
/// `layout_columns` (`block.rs:1034`) takes `_rbox` (leading underscore: truly
/// unused) and never reads any height constraint; with `balance = false`
/// (`column-fill:auto`), `target_col_h` is set to `f32::MAX`
/// (`block.rs:1090`) unconditionally, so the "does this overflow the column"
/// check at `:1119` can never fire. Content stacks in column 1 and spills
/// past the container's own height instead of flowing into column 2.
///
/// Expectation source: spec behaviour (a full column moves to the next),
/// not Chrome — this only needs the item count in column 1 vs. column 2 to
/// differ, not exact pixel positions.
/// Destination: `src/tests/test_layout_advanced.rs`.
///
/// Confirmed against the engine (clean worktree, HEAD 98c918e): all four
/// items currently land at the same x (8, 8, 8, 8) — one distinct column
/// position, not two.
#[test]
fn column_fill_auto_overflows_a_full_column() {
    let html = r#"
        <div style="column-fill:auto; column-count:2; height:50px; width:200px; column-gap:0;">
          <div class="item" style="height:20px">a</div>
          <div class="item" style="height:20px">b</div>
          <div class="item" style="height:20px">c</div>
          <div class="item" style="height:20px">d</div>
        </div>
    "#;
    let doc = parse_and_layout(html, 900.0);
    let items = crate::tests::harness::find_all_boxes(&doc.root, &|b: &WebCore| {
        b.attributes
            .get("class")
            .map(|c| c == "item")
            .unwrap_or(false)
    });
    let mut xs: Vec<f32> = items.iter().map(|b| b.layout.margin_rect.x).collect();
    xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
    xs.dedup_by(|a, b| (*a - *b).abs() < 0.5);
    assert_eq!(
        xs.len(),
        2,
        "a full first column (height:50, 2×20px items) must overflow into a second column, got {} distinct x positions",
        xs.len()
    );
}

/// **css-break-3 §3 — `break-before: column` must force a new column,
/// independent of whether the current column has room.** A grep of
/// `block.rs` for `break_inside`/`break_before`/`break_after` returns zero
/// hits — the properties are parsed and cascaded but consulted nowhere in
/// `layout_columns`.
///
/// `column-fill:auto` keeps this isolated from the balancing algorithm (a
/// separate gap, tested above/below): with no height constraint and no
/// forced break, everything would naturally stay in column 1, so any move
/// to column 2 here can only be the forced break firing.
///
/// Expectation source: spec behaviour (forced break starts a new column),
/// not Chrome.
/// Destination: `src/tests/test_layout_advanced.rs`.
///
/// Confirmed against the engine (clean worktree, HEAD 98c918e): item `b`
/// currently lands at the same x as `a` (x=8), stacked directly below it.
#[test]
fn multicol_formatting_context_avoids_external_floats() {
    let doc = parse_and_layout(r#"<!doctype html><style>body{margin:0}#host{width:400px}
        #float{float:left;width:80px;height:200px}#columns{columns:2;column-gap:0}
        #columns>div{height:30px}</style><div id=host><div id=float></div>
        <div id=columns><div>a</div><div>b</div></div></div>"#, 500.0);
    let columns = find_by_id(&doc.root, "columns").unwrap();
    assert_eq!(columns.layout.border_rect.x, 80.0);
    assert_eq!(columns.layout.border_rect.w, 320.0);
    assert_eq!(columns.layout.escaping_float_count, 0);
}

// The 60px boxes overflow their 30px columns because they are monolithic
// (`contain: size`). A `break-inside: avoid` box that tall breaks inside
// (css-break-3 §4.4; Chrome 157 splits it 30/30), so it would not overflow.
#[test]
fn multicol_finalization_preserves_outer_margins_and_inner_scroll_extents() {
    for (bottom, next_top, gap) in [(24, 16, 24), (-10, 16, 6), (-10, -4, -10)] {
        let doc = parse_and_layout(&format!("<!doctype html><style>body{{margin:0}}
            #columns{{columns:2;column-gap:0;width:200px;margin-bottom:{bottom}px}}
            #group{{break-inside:avoid-column}}#group>div{{height:30px}}
            #after{{height:10px;margin-top:{next_top}px}}</style>
            <div id=columns><div id=group><div>a</div><div>b</div><div>c</div></div></div><div id=after></div>"), 500.0);
        let columns = find_by_id(&doc.root, "columns").unwrap();
        let after = find_by_id(&doc.root, "after").unwrap();
        assert_eq!(columns.layout.collapsed_margin_bottom, bottom as f32);
        assert_eq!(after.layout.border_rect.y - columns.layout.border_rect.bottom(), gap as f32);
    }
    let doc = parse_and_layout(r#"<!doctype html><style>body{margin:0}#host{height:200px}
        #columns{columns:2;column-fill:auto;column-gap:0;width:200px;height:30px;
            overflow:auto;scrollbar-width:thin;scrollbar-gutter:stable both-edges}
        #columns>div{width:160px;height:60px;contain:size}#b{break-before:column}</style>
        <div id=host><div id=columns><div id=a>a</div><div id=b>b</div></div></div>"#, 500.0);
    let columns = find_by_id(&doc.root, "columns").unwrap();
    let a = find_by_id(&doc.root, "a").unwrap();
    let b = find_by_id(&doc.root, "b").unwrap();
    assert_eq!(columns.layout.content_rect.w, 200.0);
    assert_eq!(a.layout.border_rect.x - columns.layout.content_rect.x, 6.0);
    assert_eq!(b.layout.border_rect.x - a.layout.border_rect.x, 94.0);
    assert_eq!(columns.layout.scroll_width, 254.0);
    assert_eq!(columns.layout.scroll_height, 60.0);
    assert_eq!(columns.layout.last_containing_height, Some(200.0));
}

#[test]
fn multicol_distinguishes_page_and_column_break_contexts() {
    for (property, value, forced) in [("break-before", "column", true),
        ("break-before", "always", true), ("break-before", "all", true),
        ("break-before", "page", false), ("break-before", "recto", false),
        ("page-break-before", "always", false), ("break-after", "column", true),
        ("page-break-after", "always", false)] {
        let target = if property.ends_with("after") { "a" } else { "b" };
        let doc = parse_and_layout(&format!("<style>#host{{column-fill:auto;column-count:3;width:300px;column-gap:0}}
            #host>div{{height:10px}}#{target}{{{property}:{value}}}</style>
            <div id=host><div id=a>a</div><div id=b>b</div><div id=c>c</div></div>"), 900.0);
        let a = find_by_id(&doc.root, "a").unwrap().layout.border_rect;
        let b = find_by_id(&doc.root, "b").unwrap().layout.border_rect;
        assert_eq!((b.x - a.x).abs() > 1.0, forced, "{property}:{value}");
    }
    for (value, grouped) in [("avoid", true), ("avoid-column", true),
        ("avoid-page", false), ("avoid-region", false)] {
        let doc = parse_and_layout(&format!("<style>#host{{columns:2;column-gap:0;width:200px}}
            #group{{break-inside:{value}}}#group>div{{height:30px}}</style>
            <div id=host><div id=group><div id=a>a</div><div id=b>b</div><div id=c>c</div></div></div>"), 900.0);
        let a = find_by_id(&doc.root, "a").unwrap().layout.border_rect;
        let c = find_by_id(&doc.root, "c").unwrap().layout.border_rect;
        assert_eq!((c.x - a.x).abs() < 1.0, grouped, "break-inside:{value}");
    }
}

#[test]
fn break_before_column_forces_a_new_column() {
    let html = r#"
        <div style="column-fill:auto; column-count:3; width:300px; column-gap:0;">
          <div id="a" style="height:10px">a</div>
          <div id="b" style="break-before:column; height:10px">b</div>
          <div id="c" style="height:10px">c</div>
        </div>
    "#;
    let doc = parse_and_layout(html, 900.0);
    let a = find_by_id(&doc.root, "a").unwrap();
    let b = find_by_id(&doc.root, "b").unwrap();
    assert!(
        (b.layout.margin_rect.x - a.layout.margin_rect.x).abs() > 1.0,
        "break-before:column on b must move it to a new column (a.x={}, b.x={})",
        a.layout.margin_rect.x,
        b.layout.margin_rect.x
    );
}

#[test]
fn break_inside_avoid_keeps_plain_wrapper_in_one_column() {
    let html = r#"
        <div style="column-fill:auto; column-count:2; height:50px; width:200px; column-gap:0;">
          <div id="group" style="break-inside:avoid">
            <div id="a" style="height:30px">a</div>
            <div id="b" style="height:30px">b</div>
          </div>
          <div id="c" style="height:10px">c</div>
        </div>
    "#;
    let doc = parse_and_layout(html, 900.0);
    let a = find_by_id(&doc.root, "a").unwrap();
    let b = find_by_id(&doc.root, "b").unwrap();
    assert!(
        (a.layout.margin_rect.x - b.layout.margin_rect.x).abs() < 0.5,
        "break-inside:avoid group children must stay in the same column, got a.x={} b.x={}",
        a.layout.margin_rect.x,
        b.layout.margin_rect.x
    );
}

/// **css-multicol-1 §7 — balancing must not leave a column empty while
/// unplaced content remains.** The algorithm in `block.rs:1087`–`1132` uses
/// one global average (`total_content_h / n_cols`) with a flat 1.1 slack and
/// checks *before* placing each item whether it alone would overshoot —
/// including the very first item in a column. A single item taller than the
/// average blows the slack on the FIRST column before anything has been
/// placed there, so the whole column is skipped and every remaining item
/// (including that first, tall one) piles into the last column.
///
/// This asserts the invariant the naive-average approach violates — every
/// column receives some content — rather than a specific pixel split. A real
/// shortest-fit balance could legitimately choose several different splits
/// (and this engine is not a fragmentation container, so it cannot split the
/// 100px item across columns the way Chrome might); what no correct
/// algorithm does is leave a column at zero while content is left over.
///
/// Expectation source: the invariant itself (no starved column), not a
/// specific Chrome layout — deliberately robust to whichever correct
/// algorithm the fix picks.
/// Destination: `src/tests/test_layout_advanced.rs`.
///
/// Confirmed against the engine (clean worktree, HEAD 98c918e): all five
/// items currently land at the same x (column 2); column 1 gets nothing.
#[test]
fn multicol_height_constraints_apply_before_distribution() {
    for (sizing, step, container_height) in [
        ("max-height:30px", 1, 30.0),
        ("height:100px;max-height:30px", 1, 30.0),
        ("height:30px;min-height:50px", 2, 50.0),
        ("max-height:50px;box-sizing:border-box;padding:10px 0", 1, 50.0),
        ("max-height:30px;min-height:50px", 2, 50.0),
    ] {
        let doc = parse_and_layout(&format!("<!doctype html><style>body{{margin:0}}#cols{{columns:2;column-fill:auto;column-gap:0;width:200px;{sizing}}}#cols>div{{height:20px;break-inside:avoid}}</style><div id=cols><div id=a></div><div id=b></div><div id=c></div><div id=d></div></div>"), 800.0);
        for (index, id) in ["a", "b", "c", "d"].into_iter().enumerate() {
            let rect = find_by_id(&doc.root, id).unwrap().layout.border_rect;
            assert_eq!(rect.x, (index / step) as f32 * 100.0, "{sizing}: {id}");
        }
        assert_eq!(find_by_id(&doc.root, "cols").unwrap().layout.border_rect.h, container_height, "{sizing}");
    }
}

#[test]
fn multicol_creates_overflow_columns_in_inline_direction() {
    for direction in ["ltr", "rtl"] {
        for forced in [false, true] {
            let breaks = if forced { "#cols>div+div{break-before:column}" } else { "" };
            let doc = parse_and_layout(&format!(
                "<!doctype html><style>body{{margin:0}}#cols{{direction:{direction};columns:2;column-fill:auto;column-gap:10px;width:210px;height:30px}}#cols>div{{height:20px;break-inside:avoid}}{breaks}</style><div id=cols><div id=a></div><div id=b></div><div id=c></div><div id=d></div></div>"
            ), 800.0);
            let origin = if direction == "rtl" { 110.0 } else { 0.0 };
            let step = if direction == "rtl" { -110.0 } else { 110.0 };
            for (index, id) in ["a", "b", "c", "d"].into_iter().enumerate() {
                let rect = find_by_id(&doc.root, id).unwrap().layout.border_rect;
                assert_eq!(rect.x, origin + index as f32 * step, "{direction} forced={forced} {id}");
                assert_eq!(rect.y, 0.0, "{direction} forced={forced} {id}");
                assert_eq!(rect.h, 20.0);
            }
            assert_eq!(find_by_id(&doc.root, "cols").unwrap().layout.border_rect.h, 30.0);
        }
    }
}

#[test]
fn multicol_adjacent_forced_breaks_share_one_boundary() {
    let doc = parse_and_layout(
        r#"
        <style>body{margin:0} #cols{columns:3;column-gap:0;width:300px}
        #cols>div{height:40px;break-inside:avoid}</style>
        <div id=cols><div id=a style="break-after:column"></div>
        <div id=b style="break-before:column"></div><div id=c></div></div>"#,
        500.0,
    );
    let a = find_by_id(&doc.root, "a").unwrap().layout.border_rect;
    let b = find_by_id(&doc.root, "b").unwrap().layout.border_rect;
    let c = find_by_id(&doc.root, "c").unwrap().layout.border_rect;
    assert_eq!(b.x, a.x + 100.0);
    assert_eq!(c.x, b.x + 100.0);
    assert_eq!(a.y, b.y);
    assert_eq!(b.y, c.y);
}

#[test]
fn multicol_balances_uneven_atomic_items_without_slack() {
    let doc = parse_and_layout(
        r#"
        <style>body{margin:0} .cols{columns:2;column-gap:0;width:200px}
        .cols>div{break-inside:avoid}</style>
        <div class=cols id=cols><div id=a style="height:80px"></div>
        <div id=b style="height:40px"></div><div id=c style="height:40px"></div>
        <div id=d style="height:40px"></div></div>"#,
        500.0,
    );
    let a = find_by_id(&doc.root, "a").unwrap().layout.border_rect;
    let b = find_by_id(&doc.root, "b").unwrap().layout.border_rect;
    let c = find_by_id(&doc.root, "c").unwrap().layout.border_rect;
    assert_eq!(a.x, b.x);
    assert_eq!(b.y, a.y + 80.0);
    assert_eq!(c.x, a.x + 100.0);
    assert_eq!(c.y, a.y);
}

#[test]
fn multicol_balances_each_row_around_spanners() {
    for fill in ["balance", "balance-all", "auto"] {
        let doc = parse_and_layout(
            &format!(
                r#"
            <style>body{{margin:0}} .cols{{columns:2;column-gap:0;width:200px;column-fill:{fill}}}
            .cols>div{{break-inside:avoid}}</style>
            <div class=cols><div id=a style="height:100px"></div>
            <div id=b style="height:100px"></div><div id=span style="column-span:all;height:20px"></div>
            <div id=c style="height:10px"></div><div id=d style="height:10px"></div></div>"#
            ),
            500.0,
        );
        let a = find_by_id(&doc.root, "a").unwrap().layout.border_rect;
        let b = find_by_id(&doc.root, "b").unwrap().layout.border_rect;
        let span = find_by_id(&doc.root, "span").unwrap().layout.border_rect;
        let c = find_by_id(&doc.root, "c").unwrap().layout.border_rect;
        let d = find_by_id(&doc.root, "d").unwrap().layout.border_rect;
        assert_eq!(b.x, a.x + 100.0, "{fill}");
        assert_eq!(span.y, a.y + 100.0, "{fill}");
        assert_eq!(c.y, span.y + 20.0, "{fill}");
        if fill != "auto" {
            assert_eq!(d.x, c.x + 100.0);
            assert_eq!(d.y, c.y);
        } else {
            assert_eq!(d.x, c.x);
            assert_eq!(d.y, c.y + 10.0);
        }
    }
}

#[test]
fn retained_multicol_rows_publish_spanners_overflow_rtl_and_unused_slots() {
    for direction in ["ltr", "rtl"] {
        let doc = parse_and_layout(&format!("<!doctype html><style>body{{margin:0}}\
            #cols{{width:220px;columns:2;column-gap:20px;column-fill:auto;height:100px;direction:{direction}}}\
            #cols>div{{height:20px;break-before:column}}.span{{column-span:all;height:10px!important}}</style>\
            <section id=cols><div id=a></div><div id=b></div><div id=c></div>\
            <div class=span></div><div class=span></div><div id=d></div></section>"), 500.0);
        let cols = find_by_id(&doc.root, "cols").unwrap();
        let geometry = cols.layout.multicol.as_deref().unwrap();
        assert_eq!(geometry.nominal_column_count, 2);
        assert_eq!(geometry.rows.len(), 3);
        let first = &geometry.rows[0];
        // A forced break before the first box leaves no empty column
        // (css-break-3 §3.1; Chrome 154 puts #a at x=0 and #d below the
        // spanners in column 0).
        assert_eq!(first.column_count, 3, "leading forced break leaves no empty slot");
        assert_eq!(&*first.occupied_columns, &[0..3]);
        assert_eq!(first.first_column.h, 20.0);
        assert_eq!(first.column_advance, [if direction == "rtl" { -120.0 } else { 120.0 }, 0.0]);
        assert_eq!(first.rule_rects(3.0).count(), 2);
        assert!(geometry.rows[1].occupied_columns.is_empty());
        assert_eq!(geometry.rows[1].rule_rects(3.0).count(), 0);
        assert_eq!(geometry.rows[2].first_column.y, 40.0);
        assert_eq!(geometry.rows[2].first_column.h, 60.0);
        assert_eq!(&*geometry.rows[2].occupied_columns, &[0..1]);
        assert_eq!(geometry.rows[2].rule_rects(3.0).count(), 0);
        for (index, id) in [(0, "a"), (1, "b"), (2, "c")] {
            let child = find_by_id(&doc.root, id).unwrap();
            assert_eq!(first.column_rect(index).unwrap().x + cols.layout.content_rect.x,
                child.layout.border_rect.x);
        }
    }
}

#[test]
fn retained_multicol_rows_are_relative_compact_and_clear_on_context_changes() {
    let mut doc = parse_html("<!doctype html><style>body{margin:0}#cols{columns:1000000;width:200px;column-gap:0}#item{height:10px}</style><section id=cols><div id=item></div></section>");
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 500.0);
    let id = doc.get_element_by_id("cols").unwrap();
    let geometry = doc.get_node(id).unwrap().layout.multicol.clone().unwrap();
    assert_eq!(geometry.rows.len(), 1);
    assert_eq!(geometry.rows[0].column_count, 1_000_000);
    assert_eq!(&*geometry.rows[0].occupied_columns, &[0..1]);
    crate::layout::shift_rects(doc.find_webcore_mut(id).unwrap(), 17.0, 29.0);
    assert_eq!(doc.get_node(id).unwrap().layout.multicol.as_ref(), Some(&geometry));
    for value in ["display:flex", "display:grid", "display:contents", "display:none",
        "columns:auto", "content-visibility:hidden"] {
        doc.set_attribute(id, "style", value);
        engine.layout(&mut doc, 500.0);
        assert!(doc.get_node(id).unwrap().layout.multicol.is_none(), "{value}");
        doc.set_attribute(id, "style", "");
        engine.layout(&mut doc, 500.0);
        assert!(doc.get_node(id).unwrap().layout.multicol.is_some(), "restore after {value}");
    }
}

#[test]
fn retained_multicol_rows_resize_and_mutate_like_cold_layout() {
    let source = "<!doctype html><style>body{margin:0}#cols{columns:2;column-gap:16px}#cols>div{height:20px}</style><section id=cols><div></div><div></div><div></div><div></div></section>";
    let mut warm = parse_html(source);
    let mut engine = LayoutEngine::new();
    let id = warm.get_element_by_id("cols").unwrap();
    for (width, style) in [(400.0, ""), (240.0, "direction:rtl;height:20px"),
        (320.0, "columns:3;column-gap:0"), (400.0, "")] {
        warm.set_attribute(id, "style", style);
        engine.layout(&mut warm, width);
        let mut cold = parse_html(source);
        let cold_id = cold.get_element_by_id("cols").unwrap();
        cold.set_attribute(cold_id, "style", style);
        LayoutEngine::new().layout(&mut cold, width);
        assert_eq!(warm.get_node(id).unwrap().layout.multicol,
            cold.get_node(cold_id).unwrap().layout.multicol, "{width}/{style}");
    }
}

#[test]
fn column_fill_balance_all_balances_atomic_children_in_continuous_media() {
    for direction in ["ltr", "rtl"] {
        for fill in ["balance", "balance-all", "auto"] {
            let doc = parse_and_layout(&format!(r#"<!doctype html><style>
                body{{margin:0}}#columns{{columns:2;column-gap:0;width:200px;
                    direction:{direction};column-fill:{fill}}}
                #columns>div{{height:20px;break-inside:avoid}}
                </style><div id=columns><div id=a></div><div id=b></div>
                <div id=c></div><div id=d></div></div>"#), 400.0);
            let columns = find_by_id(&doc.root, "columns").unwrap();
            let a = find_by_id(&doc.root, "a").unwrap().layout.border_rect;
            let c = find_by_id(&doc.root, "c").unwrap().layout.border_rect;
            if fill == "auto" {
                assert_eq!(columns.layout.content_rect.h, 80.0);
                assert_eq!(c.x, a.x);
                assert_eq!(c.y, a.y + 40.0);
            } else {
                assert_eq!(columns.layout.content_rect.h, 40.0);
                assert_eq!(c.x, a.x + if direction == "rtl" { -100.0 } else { 100.0 });
                assert_eq!(c.y, a.y);
            }
        }
    }
}

#[test]
fn balance_never_starves_a_column() {
    let html = r#"
        <div style="column-count:2; width:200px; column-gap:0;">
          <div class="item" style="height:100px">a</div>
          <div class="item" style="height:1px">b</div>
          <div class="item" style="height:1px">c</div>
          <div class="item" style="height:1px">d</div>
          <div class="item" style="height:1px">e</div>
        </div>
    "#;
    let doc = parse_and_layout(html, 900.0);
    let items = crate::tests::harness::find_all_boxes(&doc.root, &|b: &WebCore| {
        b.attributes
            .get("class")
            .map(|c| c == "item")
            .unwrap_or(false)
    });
    let mut xs: Vec<f32> = items.iter().map(|b| b.layout.margin_rect.x).collect();
    xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
    xs.dedup_by(|a, b| (*a - *b).abs() < 0.5);
    assert_eq!(
        xs.len(),
        2,
        "with 104px of content over 2 columns, both columns must receive some content, got {} distinct x positions (all content in one column)",
        xs.len()
    );
}

#[test]
fn multicol_flows_inline_block_list_items_into_columns() {
    let html = r#"
        <style>
          .langlist > ul {
            column-width: 80px;
            column-gap: 0;
            width: 240px;
          }
          .langlist > ul > li {
            display: inline-block;
            width: 60px;
            height: 20px;
          }
        </style>
        <div class="langlist">
          <ul>
            <li class="item">a</li><li class="item">b</li><li class="item">c</li>
            <li class="item">d</li><li class="item">e</li><li class="item">f</li>
          </ul>
        </div>
    "#;
    let doc = parse_and_layout(html, 900.0);
    let items = crate::tests::harness::find_all_boxes(&doc.root, &|b: &WebCore| {
        b.attributes
            .get("class")
            .map(|c| c == "item")
            .unwrap_or(false)
    });
    let mut xs: Vec<f32> = items.iter().map(|b| b.layout.margin_rect.x).collect();
    xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
    xs.dedup_by(|a, b| (*a - *b).abs() < 0.5);
    assert!(
        xs.len() >= 2,
        "inline-block list items in a multicol container should be distributed across columns, got x positions {xs:?}"
    );
}

#[test]
fn multicol_flows_text_sized_inline_block_list_items_into_columns() {
    let html = r#"
        <style>
          body { margin: 0; font: 16px/20px sans-serif; }
          .langlist > ul {
            column-width: 80px;
            column-gap: 0;
            width: 240px;
          }
          .langlist > ul > li {
            display: inline-block;
            padding: 0 8px;
          }
        </style>
        <div class="langlist">
          <ul>
            <li class="item">Arabic</li><li class="item">Deutsch</li><li class="item">English</li>
            <li class="item">Spanish</li><li class="item">French</li><li class="item">Italian</li>
          </ul>
        </div>
    "#;
    let doc = parse_and_layout(html, 900.0);
    let items = crate::tests::harness::find_all_boxes(&doc.root, &|b: &WebCore| {
        b.attributes
            .get("class")
            .map(|c| c == "item")
            .unwrap_or(false)
    });
    assert!(
        items.iter().all(|b| b.layout.margin_rect.h >= 18.0),
        "text-sized inline-block list items should keep line height, got {:?}",
        items
            .iter()
            .map(|b| b.layout.margin_rect.h)
            .collect::<Vec<_>>()
    );
    let mut xs: Vec<f32> = items.iter().map(|b| b.layout.margin_rect.x).collect();
    xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
    xs.dedup_by(|a, b| (*a - *b).abs() < 0.5);
    assert!(
        xs.len() >= 2,
        "text-sized inline-block list items in a multicol container should be distributed across columns, got x positions {xs:?}"
    );
}

#[test]
fn wikipedia_language_list_stays_in_multicol_layout_under_nojs_overrides() {
    let html = r#"
        <html class="no-js">
        <head>
        <style>
          body { margin: 0; font: 16px/20px sans-serif; }
          .langlist > ul {
            column-width: 11.2rem;
            column-gap: 0;
            width: 1040px;
            margin: 0;
            padding: 0;
          }
          .langlist > ul > li {
            display: block;
            line-height: 1.7;
            break-inside: avoid;
          }
          .no-js .langlist > ul {
            text-align: center;
            list-style-type: circle;
          }
          .no-js .langlist > ul > li {
            display: inline-block;
            padding: 0 .8rem;
          }
        </style>
        </head>
        <body>
        <div class="langlist">
          <ul id="langs">
            <li class="item">Asturianu</li><li class="item">Azərbaycanca</li><li class="item">বাংলা</li>
            <li class="item">Bân-lâm-gú</li><li class="item">Беларуская</li><li class="item">Български</li>
            <li class="item">Català</li><li class="item">Čeština</li><li class="item">Dansk</li>
            <li class="item">Deutsch</li><li class="item">Eesti</li><li class="item">English</li>
            <li class="item">Español</li><li class="item">Esperanto</li><li class="item">Euskara</li>
            <li class="item">فارسی</li><li class="item">Français</li><li class="item">Galego</li>
            <li class="item">한국어</li><li class="item">Italiano</li><li class="item">עברית</li>
          </ul>
        </div>
        </body>
        </html>
    "#;
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(html, 1366.0);
    let ul_id = doc.get_element_by_id("langs").unwrap();
    assert_eq!(
        doc.computed_style_property(ul_id, "column-width"),
        "179.2px"
    );
    let ul = find_by_id(&doc.root, "langs").unwrap();
    let geometry = ul.layout.multicol.as_ref().expect("the list must retain a column context");
    let row = &geometry.rows[0];
    let ranges = row.line_ranges.as_deref().expect("inline items must publish column line ownership");
    assert!(!ul.layout.line_cache.is_empty());
    assert_eq!(ranges.first().unwrap().start, 0);
    assert_eq!(ranges.last().unwrap().end, ul.layout.line_cache.len());
    assert!(ranges.windows(2).all(|pair| pair[0].end == pair[1].start));

    let items = crate::tests::harness::find_all_boxes(&doc.root, &|b: &WebCore| {
        b.attributes
            .get("class")
            .map(|c| c == "item")
            .unwrap_or(false)
    });
    assert_eq!(items.len(), 21);

    assert_eq!(geometry.nominal_column_count, 5);
    let mut used_columns = std::collections::BTreeSet::new();
    let mut first_column_ys: Vec<f32> = items
        .iter()
        .filter_map(|item| {
            let rect = item.layout.margin_rect;
            let column = (0..ranges.len()).find(|&index| {
                let column = row.column_rect(index).unwrap();
                let left = ul.layout.content_rect.x + column.x;
                rect.x >= left - 0.5 && rect.right() <= left + column.w + 0.5
            }).expect("each centered inline item must remain within its generated column");
            used_columns.insert(column);
            (column == 0).then_some(rect.y.round())
        })
        .collect();
    assert!((2..=geometry.nominal_column_count as usize).contains(&used_columns.len()),
        "the language list must fragment into multiple nominal columns: {used_columns:?}");
    first_column_ys.sort_by(|a, b| a.partial_cmp(b).unwrap());
    first_column_ys.dedup_by(|a, b| (*a - *b).abs() < 1.0);
    assert!(
        first_column_ys.len() >= 2,
        "items should stack vertically inside the first column, got y positions {first_column_ys:?}"
    );
}

#[test]
fn relative_inline_label_can_overlap_a_one_pixel_separator_line() {
    let html = r#"
        <style>
          body { margin: 0; font: 16px/20px sans-serif; }
          .separator {
            display: block;
            width: 400px;
            height: 1px;
            margin-top: 40px;
            color: #aaa;
          }
          .rule {
            display: block;
            border-top: 1px solid currentColor;
            text-align: center;
            white-space: nowrap;
          }
          .label {
            position: relative;
            top: -16px;
            padding: 0 8px;
            background: white;
          }
        </style>
        <h2 id="separator" class="separator">
          <span class="rule">
            <span id="label" class="label">100,000+ articles</span>
          </span>
        </h2>
    "#;
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(html, 800.0);
    let separator_id = doc.get_element_by_id("separator").unwrap();
    let label_id = doc.get_element_by_id("label").unwrap();
    let separator = doc.get_bounding_client_rect(separator_id).unwrap();
    let label = doc.get_bounding_client_rect(label_id).unwrap();

    assert!(
        label.y + label.h > separator.y,
        "label should still overlap the separator line; separator={separator:?}, label={label:?}"
    );
    assert!(
        label.y < separator.y - 8.0,
        "position:relative top:-16px should move the inline label above the 1px line; separator={separator:?}, label={label:?}"
    );
}

#[test]
fn inline_query_container_unit_sizes_card_from_container_width() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(
        r#"<style>
            body { margin: 0 }
            #container { container-type: inline-size; width: 325px }
            #card { height: 143cqi; box-sizing: border-box; padding: 12px }
        </style><div id="container"><div id="card">Content</div></div>"#,
        1366.0,
    );
    let id = doc.get_element_by_id("card").unwrap();
    let rect = doc.get_bounding_client_rect(id).unwrap();
    assert!((rect.h - 464.75).abs() < 1.0, "card rect: {rect:?}");
}

/// **css-multicol-1 §3.4 step 11 — column width is `max(0, …)`, not
/// `max(1px, …)`.** `block.rs:1071`: `let col_w = ((content_w - total_gaps) /
/// n_cols as f32).max(1.0);`. With more columns/gap than available width the
/// formula goes negative and the spec floors it at 0; this floors it at 1px
/// instead, so every column paints/measures 1px wider than it should in that
/// (admittedly extreme) case.
///
/// Expectation source: spec arithmetic — `(5 - 9×10) / 10 = -8.5`, floored to
/// 0 by the spec and to 1 by the engine — not Chrome.
/// Destination: `src/tests/test_layout_advanced.rs`.
///
/// Confirmed against the engine (clean worktree, HEAD 98c918e): the column
/// items currently measure width 1.0, not 0.0.
#[test]
fn column_width_floors_at_zero_not_one_pixel() {
    let html = r#"
        <div style="column-count:10; column-gap:10px; width:5px;">
          <div id="a">a</div><div id="b">b</div><div id="c">c</div>
        </div>
    "#;
    let doc = parse_and_layout(html, 900.0);
    let a = find_by_id(&doc.root, "a").unwrap();
    assert!(
        a.layout.border_rect.w < 0.5,
        "(5 - 9×10)/10 = -8.5 must floor at 0, not 1px, got {}",
        a.layout.border_rect.w
    );
}

#[test]
fn a_tall_block_does_not_exceed_the_column_height_budget() {
    let html = r#"
        <div style="column-count:2; height:100px; width:200px; column-gap:0;">
          <div id="tall" style="height:250px">tall</div>
        </div>
    "#;
    let doc = parse_and_layout(html, 900.0);
    let tall = find_by_id(&doc.root, "tall").unwrap();
    assert!(
        tall.layout.border_rect.h <= 100.0 + 0.5,
        "a block taller than the column budget (100px) must be fragmented, not overflow whole; got height {}",
        tall.layout.border_rect.h
    );
}
#[test]
fn preserved_tab_stops_control_line_width_caret_and_wrapping() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(r#"<style>
        body {margin:0} .probe {font:16px monospace;white-space:pre;tab-size:40px}
        #wrap {white-space:pre-wrap;width:60px}
        #zero {tab-size:0}
        #indent {text-indent:20px}
        </style><div id=stops class=probe>A&#9;B&#9;C</div>
        <div id=zero class=probe>A&#9;B</div>
        <div id=wrap class=probe>A&#9;BB&#9;C</div>
        <div id=indent class=probe>A&#9;B</div>"#, 400.0);
    let line = |id: &str| {
        let id = doc.get_element_by_id(id).unwrap();
        &doc.get_box_by_id(id).unwrap().layout.line_cache[0]
    };
    let stops = line("stops");
    assert!((stops.char_x[2] - 40.0).abs() < 0.1, "{:?}", stops.char_x);
    assert!((stops.char_x[4] - 80.0).abs() < 0.1, "{:?}", stops.char_x);
    let zero = line("zero");
    assert!((zero.char_x[2] - zero.char_x[1]).abs() < 0.1);
    let indent = line("indent");
    assert!((indent.char_x[2] - 20.0).abs() < 0.1, "{:?}", indent.char_x);
    let wrap = doc.get_box_by_id(doc.get_element_by_id("wrap").unwrap()).unwrap();
    assert_eq!(wrap.layout.line_cache.len(), 2);
    assert_eq!(wrap.layout.line_cache[1].text_start, 5);
    assert_eq!(wrap.layout.line_cache[1].text_length, 1);
    assert!(wrap.layout.line_cache[1].char_x[0].abs() < 0.1);
}

fn assert_split_inline_text_indent_first_formatted_line(indent: f32) {
    use crate::layout::inline_layout::{cache_test_font_system, collect_flat_text};

    for direction in ["ltr", "rtl"] {
        let html = format!(r#"<style>
            body {{ margin:40px; font:16px/20px 'Rune Cache Fixture'; }}
            .flow {{ direction:{direction}; text-align:start; text-indent:{indent}px;
                padding:4px 12px; border:2px solid black; }}
            .middle {{ height:32px; text-indent:0; }}
            .segment {{ margin:0; }}
            #reference-after {{ text-indent:0; }}
            </style><div id=actual class=flow><span id=owner>BeforeA<div id=actual-middle class=middle>BlockB</div>AfterC</span></div>
            <div id=reference class=flow><div id=reference-before class=segment>BeforeA</div><div id=reference-middle class=middle>BlockB</div><div id=reference-after class=segment>AfterC</div></div>"#);
        let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
        let mut doc = parse_html(&html);
        for viewport in [360.0, 240.0, 360.0] {
            let engine = renderer.layout_engine();
            engine.viewport_h = 400.0;
            engine.layout(&mut doc, viewport);
            let actual = find_by_id(&doc.root, "actual").unwrap();
            let reference = find_by_id(&doc.root, "reference").unwrap();
            let context = format!("indent={indent}, direction={direction}, viewport={viewport}");
            let flat = collect_flat_text(actual);
            assert_eq!(flat, "BeforeAAfterC", "{context}");
            assert_eq!(actual.layout.line_cache.len(), 2, "two anonymous text paragraphs: {context}");
            let relative_line = |id: &str| {
                let paragraph = find_by_id(&doc.root, id).unwrap();
                let line = &paragraph.layout.line_cache[0];
                (line.x - reference.layout.content_rect.x,
                    line.y - reference.layout.content_rect.y, line.width, line.height)
            };
            for (index, (text, reference_id, expected_indent)) in [
                ("BeforeA", "reference-before", indent),
                ("AfterC", "reference-after", 0.0),
            ].into_iter().enumerate() {
                let line = &actual.layout.line_cache[index];
                assert_eq!(&flat[line.text_start..line.text_start + line.text_length], text, "{context}");
                let start_gap = if direction == "rtl" {
                    actual.layout.content_rect.right() - (line.x + line.width)
                } else { line.x - actual.layout.content_rect.x };
                // Local CSS2 Overview.bs:13194: a later anonymous paragraph
                // is not the element's first formatted line. Its inherited
                // text-indent must not be reapplied after the split block.
                assert!((start_gap - expected_indent).abs() < 0.01,
                    "{text}: start gap {start_gap} != {expected_indent}; {context}; {line:?}");
                let expected = relative_line(reference_id);
                let actual_line = (line.x - actual.layout.content_rect.x,
                    line.y - actual.layout.content_rect.y, line.width, line.height);
                for (value, expected) in [actual_line.0, actual_line.1, actual_line.2, actual_line.3]
                    .into_iter().zip([expected.0, expected.1, expected.2, expected.3])
                {
                    assert!((value - expected).abs() < 0.01, "anonymous paragraph reference: {text}; {context}");
                }
            }
            let middle = find_by_id(&doc.root, "actual-middle").unwrap().layout.border_rect;
            let expected_middle = find_by_id(&doc.root, "reference-middle").unwrap().layout.border_rect;
            assert!((middle.x - actual.layout.content_rect.x
                - (expected_middle.x - reference.layout.content_rect.x)).abs() < 0.01, "block x: {context}");
            assert!((middle.y - actual.layout.content_rect.y
                - (expected_middle.y - reference.layout.content_rect.y)).abs() < 0.01, "block y: {context}");
            assert_eq!((middle.w, middle.h), (expected_middle.w, expected_middle.h), "block size: {context}");
            assert!((actual.layout.content_rect.h - reference.layout.content_rect.h).abs() < 0.01,
                "total flow height: {context}");
        }
    }
}

#[test]
fn split_inline_text_indent_positive_only_first_formatted_line_ltr_rtl() {
    assert_split_inline_text_indent_first_formatted_line(24.0);
}

#[test]
fn split_inline_text_indent_negative_only_first_formatted_line_ltr_rtl() {
    assert_split_inline_text_indent_first_formatted_line(-24.0);
}

#[test]
fn split_inline_text_indent_after_leading_block_is_zero_ltr_rtl() {
    use crate::layout::inline_layout::{cache_test_font_system, collect_flat_text};

    for direction in ["ltr", "rtl"] {
        for indent in [-24, 24] {
            let html = format!(r#"<style>
                body {{ margin:40px; font:16px/20px 'Rune Cache Fixture'; }}
                .flow {{ direction:{direction}; text-align:start; text-indent:{indent}px;
                    padding:4px 12px; border:2px solid black; }}
                .leading {{ height:32px; text-indent:0; }}
                #reference-after {{ text-indent:0; }}
                </style><div id=actual class=flow><span><div id=actual-leading class=leading>BlockB</div>AfterC</span></div>
                <div id=reference class=flow><div id=reference-leading class=leading>BlockB</div><div id=reference-after>AfterC</div></div>"#);
            let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
            let mut doc = parse_html(&html);
            for viewport in [360.0, 240.0, 360.0] {
                let engine = renderer.layout_engine();
                engine.viewport_h = 400.0;
                engine.layout(&mut doc, viewport);
                let actual = find_by_id(&doc.root, "actual").unwrap();
                let reference = find_by_id(&doc.root, "reference").unwrap();
                let after = find_by_id(&doc.root, "reference-after").unwrap();
                let context = format!("leading block: indent={indent}, direction={direction}, viewport={viewport}");
                assert_eq!(collect_flat_text(actual), "AfterC", "{context}");
                // The only cached parent line follows a real block; an empty
                // preceding line cache does not make it the first formatted line.
                assert_eq!(actual.layout.line_cache.len(), 1, "{context}");
                let line = &actual.layout.line_cache[0];
                let expected = &after.layout.line_cache[0];
                let start_gap = if direction == "rtl" {
                    actual.layout.content_rect.right() - (line.x + line.width)
                } else { line.x - actual.layout.content_rect.x };
                assert!(start_gap.abs() < 0.01, "following anonymous line must not indent: {context}; {line:?}");
                assert!((line.x - actual.layout.content_rect.x
                    - (expected.x - reference.layout.content_rect.x)).abs() < 0.01, "line x: {context}");
                assert!((line.y - actual.layout.content_rect.y
                    - (expected.y - reference.layout.content_rect.y)).abs() < 0.01, "line y: {context}");
                assert!((line.width - expected.width).abs() < 0.01, "line width: {context}");
                assert!((actual.layout.content_rect.h - reference.layout.content_rect.h).abs() < 0.01,
                    "flow height: {context}");
                for id in ["actual-leading", "reference-leading"] {
                    let leading = find_by_id(&doc.root, id).unwrap();
                    assert_eq!(collect_flat_text(leading), "BlockB", "{context}");
                    assert!(!leading.layout.line_cache.is_empty(), "leading block owns its text: {context}");
                    let block_line = &leading.layout.line_cache[0];
                    let block_gap = if direction == "rtl" {
                        leading.layout.content_rect.right() - (block_line.x + block_line.width)
                    } else { block_line.x - leading.layout.content_rect.x };
                    assert!(block_gap.abs() < 0.01, "explicit zero indent inside block: {context}");
                }
            }
        }
    }
}

fn assert_split_inline_item_independent_context(contains_float: bool) {
    use crate::layout::inline_layout::{cache_test_font_system, collect_flat_text};

    // Grid/Flexbox require an independent context for item contents even when
    // the item itself has ordinary display:block and visible overflow.
    for kind in ["grid", "flex", "block"] {
        for side in ["left", "right"] {
            let host_style = match kind {
                "grid" => "display:grid;grid-template-columns:minmax(0,1fr);align-items:start",
                "flex" => "display:flex;flex-direction:column;align-items:stretch",
                _ => "display:flow-root",
            };
            let contents = if contains_float {
                format!("<div id=lead style='height:10px'></div><div id=floating style='float:{side};width:40px;height:80px'></div>Tail")
            } else {
                "<div id=lead style='margin-top:20px;height:30px'></div>Tail".into()
            };
            let html = format!(r#"<style>
                body {{ margin:0; font:16px/20px 'Rune Cache Fixture'; }}
                #host {{ {host_style}; }}
                #item {{ display:block; min-width:0; }}
                #next {{ height:5px; }}
                </style><div id=host><div id=item><span>{contents}</span></div><div id=next></div></div>"#);
            let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
            let mut warm = parse_html(&html);
            for viewport in [360.0, 240.0, 360.0] {
                renderer.layout_engine().layout(&mut warm, viewport);
                let mut cold_renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
                let mut cold = parse_html(&html);
                cold_renderer.layout_engine().layout(&mut cold, viewport);
                let mut snapshots = Vec::new();
                for (phase, doc) in [("warm", &warm), ("cold", &cold)] {
                    let context = format!("{kind}, float={contains_float}, {side}, width={viewport}, {phase}");
                    let item = find_by_id(&doc.root, "item").unwrap();
                    let lead = find_by_id(&doc.root, "lead").unwrap();
                    let next = find_by_id(&doc.root, "next").unwrap();
                    assert_eq!(collect_flat_text(item), "Tail", "{context}");
                    assert_eq!(item.layout.line_cache.len(), 1, "split anonymous paragraph: {context}");
                    let line = &item.layout.line_cache[0];
                    let independent = kind != "block";
                    let expected_height = if contains_float {
                        if independent { 90.0 } else { 30.0 }
                    } else if independent { 70.0 } else { 50.0 };
                    assert!((item.layout.content_rect.h - expected_height).abs() < 0.01,
                        "item height must reflect its formatting context: {context}; {:?}", item.layout.content_rect);
                    let expected_lead_offset = if !contains_float && independent { 20.0 } else { 0.0 };
                    assert!((lead.layout.border_rect.y - item.layout.content_rect.y - expected_lead_offset).abs() < 0.01,
                        "leading margin stays inside items, but collapses through the ordinary block: {context}");
                    assert!((line.y - lead.layout.border_rect.bottom()).abs() < 0.01,
                        "following anonymous line directly follows the block: {context}");
                    assert!((line.height - 20.0).abs() < 0.01, "{context}");
                    assert!((next.layout.border_rect.y - item.layout.border_rect.bottom()).abs() < 0.01,
                        "following item/block starts at the previous item's used bottom: {context}");
                    let mut snapshot = Vec::new();
                    for rect in [item.layout.border_rect, lead.layout.border_rect, next.layout.border_rect] {
                        snapshot.extend([rect.x, rect.y, rect.w, rect.h]);
                    }
                    snapshot.extend([line.x, line.y, line.width, line.height]);
                    if contains_float {
                        let floating = find_by_id(&doc.root, "floating").unwrap().layout.border_rect;
                        assert!((floating.y - lead.layout.border_rect.bottom()).abs() < 0.01, "{context}");
                        if independent {
                            assert!((floating.bottom() - item.layout.content_rect.bottom()).abs() < 0.01,
                                "item encloses its float: {context}");
                        } else {
                            assert!((floating.bottom() - item.layout.content_rect.bottom() - 60.0).abs() < 0.01,
                                "ordinary non-IFC block must still let its float escape: {context}");
                        }
                        if side == "left" {
                            assert!(line.x >= floating.right() - 0.01, "line avoids left float: {context}");
                        } else {
                            assert!(line.x + line.width <= floating.x + 0.01, "line avoids right float: {context}");
                        }
                        snapshot.extend([floating.x, floating.y, floating.w, floating.h]);
                    }
                    snapshots.push(snapshot);
                }
                for (warm_value, cold_value) in snapshots[0].iter().zip(&snapshots[1]) {
                    assert!((warm_value - cold_value).abs() < 0.01,
                        "cold/warm geometry: {kind}, float={contains_float}, {side}, width={viewport}: {snapshots:?}");
                }
            }
        }
    }
}

#[test]
fn split_inline_grid_flex_item_leading_margin_is_independent_cold_warm() {
    assert_split_inline_item_independent_context(false);
}

#[test]
fn split_inline_grid_flex_item_contains_floats_cold_warm() {
    assert_split_inline_item_independent_context(true);
}

fn assert_long_inline_source_progress(split: bool, line_height: f32, clamp: bool) {
    use crate::layout::inline_layout::{cache_test_font_system, collect_flat_text};

    const LINES: usize = 10_017;
    let first_count = if split { LINES / 2 } else { LINES };
    let paragraph = |count: usize| "x\n".repeat(count - 1) + "x";
    let first = paragraph(first_count);
    let second = if split { paragraph(LINES - first_count) } else { String::new() };
    let contents = if split {
        format!("<span>{first}<div id=middle style='height:7px'></div>{second}</span>")
    } else { first.clone() };
    let clamp_style = if clamp { "line-clamp:3" } else { "" };
    let html = format!("<style>body{{margin:0}}#flow{{font:16px/{line_height}px 'Rune Cache Fixture';white-space:pre;{clamp_style}}}</style><div id=flow>{contents}</div><div id=after style='height:1px'></div>");
    let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
    let mut doc = parse_html(&html);
    let widths: &[f32] = if !split && line_height > 0.0 && !clamp { &[320.0, 240.0, 320.0] } else { &[320.0] };
    for &width in widths {
        renderer.layout_engine().layout(&mut doc, width);
        let flow = find_by_id(&doc.root, "flow").unwrap();
        let flat = collect_flat_text(flow);
        assert_eq!(flat, first.clone() + &second);
        let expected_count = if clamp { 3 } else { LINES };
        assert_eq!(flow.layout.line_cache.len(), expected_count,
            "all source lines, not a fixed iteration budget: split={split}, line-height={line_height}, width={width}");
        for (index, line) in flow.layout.line_cache.iter().enumerate() {
            let second_paragraph = split && index >= first_count;
            let paragraph_index = if second_paragraph { index - first_count } else { index };
            let paragraph_count = if second_paragraph { LINES - first_count } else { first_count };
            let start = if second_paragraph { first.len() } else { 0 } + 2 * paragraph_index;
            let length = if paragraph_index + 1 == paragraph_count { 1 } else { 2 };
            assert_eq!((line.text_start, line.text_length), (start, length),
                "source coverage at line {index}, split={split}, width={width}");
            assert_eq!(&flat[start..start + length], if length == 1 { "x" } else { "x\n" });
            let expected_y = flow.layout.content_rect.y + index as f32 * line_height
                + if second_paragraph { 7.0 } else { 0.0 };
            assert!((line.y - expected_y).abs() < 0.01, "line {index}: {line:?}");
            assert!((line.height - line_height).abs() < 0.01, "line {index}: {line:?}");
        }
        let last = flow.layout.line_cache.last().unwrap();
        if !clamp {
            assert_eq!(last.text_start + last.text_length, flat.len(), "final source must be laid out");
        } else {
            assert!(last.has_clamped_continuation, "authored line-clamp still marks omitted continuation");
        }
        let expected_height = expected_count as f32 * line_height + if split { 7.0 } else { 0.0 };
        assert!((last.y + last.height - flow.layout.content_rect.y - expected_height).abs() < 0.01);
        assert!((flow.layout.content_rect.h - expected_height).abs() < 0.01);
        let after = find_by_id(&doc.root, "after").unwrap();
        assert!((after.layout.border_rect.y - flow.layout.border_rect.bottom()).abs() < 0.01,
            "following content must start after the full retained flow");
    }
}

#[test]
fn inline_source_progress_beyond_ten_thousand_lines_and_warm_resize() {
    assert_long_inline_source_progress(false, 20.0, false);
}

#[test]
fn split_inline_source_progress_beyond_ten_thousand_total_lines() {
    assert_long_inline_source_progress(true, 20.0, false);
}

#[test]
fn zero_height_inline_lines_progress_through_all_source() {
    assert_long_inline_source_progress(false, 0.0, false);
}

#[test]
fn long_inline_source_progress_preserves_explicit_line_clamp() {
    assert_long_inline_source_progress(false, 20.0, true);
}

#[test]
fn pre_wrap_hangs_preserved_whitespace_without_changing_other_modes() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(r#"<style>
        body{margin:0}div{font:16px/24px monospace;white-space:pre-wrap;tab-size:40px}
        #soft{width:30px} #right,#forced{width:80px;text-align:right}
        #overflow{width:20px;text-align:right}
        #minimum{width:min-content}
        #pre{white-space:pre;width:60px} #break{white-space:break-spaces;width:60px}
        </style><div id=soft>A  BC</div><div id=right>A  </div>
        <div id=forced>A  &#10;B</div><div id=pre>A&#9;BB&#9;C</div>
        <div id=break>A&#9;BB&#9;C</div><div id=overflow>A  </div>
        <div id=minimum>A&#9;BB&#9;C</div>"#, 400.0);
    let node = |id: &str| doc.get_box_by_id(doc.get_element_by_id(id).unwrap()).unwrap();
    let soft = node("soft");
    assert_eq!(soft.layout.line_cache.len(), 2);
    assert_eq!(soft.layout.line_cache[1].text_start, 3);
    let right = &node("right").layout.line_cache[0];
    let forced = &node("forced").layout.line_cache[0];
    let overflow = &node("overflow").layout.line_cache[0];
    assert!((overflow.width - 20.0).abs() < 0.1, "{:?}", overflow);
    assert!((overflow.x - node("overflow").layout.content_rect.x).abs() < 0.1);
    assert!((forced.width - right.width).abs() < 0.1, "block ends are forced breaks too");
    assert!(right.width > overflow.width + 5.0, "forced breaks conditionally hang only overflow");
    assert_eq!(node("pre").layout.line_cache.len(), 1);
    assert_eq!(node("break").layout.line_cache[1].text_start, 2);
    let minimum = node("minimum");
    assert!((minimum.layout.content_rect.w - minimum.layout.line_cache[1].width).abs() < 0.1);
    assert_eq!(minimum.layout.line_cache.len(), 3);
    assert!(minimum.layout.content_rect.w < 30.0, "a hanging tab cannot impose its 40px interval on min-content");
}

#[test]
fn pre_wrap_closing_inline_edges_stay_with_preserved_content() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(r#"<style>
        body{margin:0}.probe{font:16px/24px monospace;white-space:pre-wrap;width:20px}
        .padding{padding-right:10px}.border{border-right:10px solid green}
        .margin{margin-right:10px}.minimum{width:min-content}
        </style><div id=plain class=probe>A  </div>
        <div id=padding class=probe><span class=padding>A  </span></div>
        <div id=border class=probe><span class=border>A  </span></div>
        <div id=margin class=probe><span class=margin>A  </span></div>
        <div id=nested class=probe><span id=outer class=padding><span id=inner class=border>A  </span></span></div>
        <div id=minimum class="probe minimum"><span class=padding>A  </span></div>
        <div id=following class=probe><span class=padding>A  </span>B</div>
        <div id=minimum-split class="probe minimum"><span>A  </span><span>BB</span></div>
        <div id=minimum-next class="probe minimum">A  <span class=padding>BB  </span></div>"#, 400.0);
    let node = |id: &str| doc.get_box_by_id(doc.get_element_by_id(id).unwrap()).unwrap();
    for id in ["plain", "padding", "border", "margin", "nested", "minimum"] {
        let probe = node(id);
        assert_eq!(probe.layout.line_cache.len(), 1, "closing edge detached in {id}");
        assert_eq!(probe.layout.line_cache[0].text_length, 3);
    }
    let word_width = node("plain").layout.line_cache[0].char_x[1];
    assert!((node("minimum").layout.content_rect.w - word_width - 10.0).abs() < 0.1);
    assert!((node("outer").layout.content_rect.w - node("inner").layout.border_rect.w).abs() < 0.1);
    assert!((node("outer").layout.border_rect.w - node("inner").layout.border_rect.w - 10.0).abs() < 0.1);
    assert!((node("minimum-split").layout.content_rect.w - word_width * 2.0).abs() < 0.1);
    assert!((node("minimum-next").layout.content_rect.w - word_width * 2.0 - 10.0).abs() < 0.1);
    let following = node("following");
    assert_eq!(following.layout.line_cache.len(), 2);
    assert_eq!(following.layout.line_cache[1].text_start, 3);
    assert_eq!(following.layout.line_cache[1].text_length, 1);
}
#[test]
fn quirks_body_fill_uses_parent_content_size_without_changing_authored_height() {
    for (doctype, css, expected) in [
        ("", "body{margin:0}",300.0),
        ("", "body{margin:12px;padding:10px;border:4px solid}",276.0),
        ("", "html{margin:5px;padding:10px;border:2px solid}body{margin:12px;padding:10px;border:4px solid}",242.0),
        ("", "body{margin:0;display:flex}",300.0),
        ("", "body{margin:0;display:grid}",300.0),
        ("", "body{margin:0;display:table}",300.0),
        ("", "body{margin:0;display:flow-root}",300.0),
        ("", "html{height:80px}body{margin:0}",80.0),
        ("", "html{min-height:600px}body{margin:0}",600.0),
        ("", "body{margin:0;max-height:10px}",300.0),
        ("", "body{margin:0;height:20px}",20.0),
        ("<!doctype html>", "body{margin:0}",0.0),
        ("<!doctype html>", "html{height:80px}body{margin:0}",0.0),
        ("", "body{margin:0;position:absolute}",0.0),
        ("", "body{margin:0;float:left}",0.0),
        ("", "body{margin:0;display:inline-block}",0.0),
        ("", "body{margin:0;column-span:all}",300.0),
    ] {
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html_vp(&format!("{doctype}<html><head><style>{css}</style></head><body></body></html>"),400.0,300.0);
        let body = doc.get_node(doc.body().unwrap()).unwrap();
        assert_eq!(body.layout.border_rect.h,expected,"{doctype} {css}");
        assert_eq!(body.style.box_.height, if css.contains("height:20px") {
            crate::types::CssLength::Px(20.0)
        } else { crate::types::CssLength::Auto },"used floor must not become an authored height");
    }
}

#[test]
fn quirks_body_fill_recomputes_for_changed_root_floor_and_viewport() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_vp("<style>body{margin:0}</style><body></body>",400.0,300.0);
    let root = doc.root.node_id;
    let body = doc.body().unwrap();
    for (minimum, viewport, expected) in [(600.0,300.0,600.0),(200.0,300.0,300.0),(0.0,450.0,450.0),(0.0,200.0,200.0)] {
        doc.set_style_property(root,"min-height",&format!("{minimum}px"));
        let engine = renderer.layout_engine();
        engine.viewport_h = viewport;
        engine.layout(&mut doc,400.0);
        assert_eq!(doc.get_node(body).unwrap().layout.border_rect.h,expected);
        engine.layout(&mut doc,400.0);
        assert_eq!(doc.get_node(body).unwrap().layout.border_rect.h,expected);
    }
}

#[test]
fn quirks_body_fill_tracks_actual_column_spanner_context() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_vp("<style>body{margin:0;column-span:all}main{height:20px}</style><body><main></main></body>",400.0,300.0);
    let root = doc.root.node_id;
    let body = doc.body().unwrap();
    for (columns, expected) in [("auto",300.0),("2",20.0),("auto",300.0)] {
        doc.set_style_property(root,"column-count",columns);
        let engine = renderer.layout_engine();
        engine.viewport_h = 300.0;
        engine.layout(&mut doc,400.0);
        assert_eq!(doc.get_node(body).unwrap().layout.border_rect.h,expected,"{columns}");
    }
}


/// css-shapes-1 §3.1: `shape-outside: url(…)` naming the float's own image
/// wraps text around the image's opaque pixels (alpha > threshold 0).
#[test]
fn shape_outside_image_wraps_text_around_opaque_pixels() {
    let mut doc = parse(&format!(
        "<style>body{{margin:0;font:10px/20px monospace}}
           #p{{width:300px}}
           #pic{{float:left;width:100px;height:100px;shape-outside:url(s.png)}}
         </style>
         <div id=p><img id=pic src=s.png>{}</div>",
        "aaaa bbbb cccc ".repeat(20)
    ));
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 800.0);
    // Top half: only the left 20 columns are opaque; bottom half: fully opaque.
    let mut pixels = vec![0u8; 100 * 100 * 4];
    for y in 0..100 {
        let opaque = if y < 50 { 20 } else { 100 };
        for x in 0..opaque { pixels[(y * 100 + x) * 4 + 3] = 255; }
    }
    let pic = find_by_id_mut(&mut doc.root, "pic").expect("pic");
    pic.image_width = 100;
    pic.image_height = 100;
    pic.image_data_width = 100;
    pic.image_data_height = 100;
    pic.image_data = Some(std::sync::Arc::new(pixels));
    pic.layout.layout_dirty = true;
    find_by_id_mut(&mut doc.root, "p").unwrap().layout.layout_dirty = true;
    engine.layout_no_cascade(&mut doc, 800.0);
    let p = find_by_id(&doc.root, "p").unwrap();
    let starts: Vec<(f32, f32)> = p.layout.line_cache.iter()
        .map(|line| (line.y - p.layout.content_rect.y, line.x - p.layout.content_rect.x)).collect();
    let at = |y: f32| starts.iter().find(|(top, _)| (*top - y).abs() < 1.0).map(|(_, x)| *x)
        .unwrap_or_else(|| panic!("no line at {y}: {starts:?}"));
    assert!((at(0.0) - 20.0).abs() < 1.0, "{starts:?}");
    assert!((at(20.0) - 20.0).abs() < 1.0, "{starts:?}");
    assert!((at(40.0) - 100.0).abs() < 1.0, "{starts:?}");
    assert!(at(100.0).abs() < 1.0, "{starts:?}");
}

/// css-shapes-1 §6: a `shape-outside` URL that is neither the float's `src`
/// nor its background is fetched by image discovery (`ShapeOutside`), and the
/// decoded pixels shape the float once they load.
#[test]
fn shape_outside_fetches_its_own_image_url() {
    let url = "memory:shape-outside-own-url-test.png";
    let mut doc = parse(&format!(
        "<style>body{{margin:0;font:10px/20px monospace}}
           #p{{width:300px}}
           #f{{float:left;width:100px;height:100px;shape-outside:url({url})}}
         </style>
         <div id=p><div id=f></div>{}</div>",
        "aaaa bbbb cccc ".repeat(20)
    ));
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 800.0);
    let mut pending = Vec::new();
    crate::collect_remote_images(&doc.root, &doc.base_url.clone(), 800.0, 600.0, 1.0, &mut Vec::new(), &mut pending);
    assert!(pending.iter().any(|(_, _, target, candidate)|
        *target == crate::types::PendingImageTarget::ShapeOutside && candidate == url), "{pending:?}");
    // Before the image loads the float excludes its margin box.
    let starts = |doc: &crate::types::Document| {
        let p = find_by_id(&doc.root, "p").unwrap();
        p.layout.line_cache.iter().map(|line| line.x - p.layout.content_rect.x).collect::<Vec<f32>>()
    };
    assert!((starts(&doc)[0] - 100.0).abs() < 1.0, "{:?}", starts(&doc));
    // Only the left 30 columns are opaque.
    let mut pixels = vec![0u8; 100 * 100 * 4];
    for y in 0..100 { for x in 0..30 { pixels[(y * 100 + x) * 4 + 3] = 255; } }
    let pixels = std::sync::Arc::new(pixels);
    let decoded = crate::html::DecodedImage::Raster(pixels.clone(), 100, 100);
    let loader = move |_: &str| Some(crate::html::DecodedImage::Raster(pixels.clone(), 100, 100));
    assert!(crate::images::cache::cached_decoded_image(url, Some(&loader)).is_some());
    // The completed load asks for the float's relayout.
    let (node_id, path, target, _) = pending.into_iter()
        .find(|(_, _, target, _)| *target == crate::types::PendingImageTarget::ShapeOutside).unwrap();
    let (tx, rx) = std::sync::mpsc::sync_channel(4);
    tx.send(crate::types::PendingImageResult::Loaded { node_id, path, target, url: url.into(), decoded }).unwrap();
    drop(tx);
    doc.pending_images = Some(rx);
    assert!(doc.poll_pending_images_detailed().needs_relayout);
    engine.layout_no_cascade(&mut doc, 800.0);
    assert!((starts(&doc)[0] - 30.0).abs() < 1.0, "{:?}", starts(&doc));
}

/// css-shapes-1 §6: a cross-origin shape image is fetched in CORS mode and
/// shapes the float only when the server allows the document's origin;
/// otherwise `shape-outside` acts as `none`, also when the float's own
/// `src` already decoded the same URL in no-cors mode.
#[test]
fn cross_origin_shape_image_shapes_the_float_only_when_cors_allows_it() {
    let url = "http://images.test/cors-shape-test.png";
    let mut doc = parse(&format!(
        "<style>body{{margin:0;font:10px/20px monospace}}
           #p{{width:300px}}
           #f{{float:left;width:100px;height:100px;shape-outside:url({url})}}
         </style>
         <div id=p><img id=f src=\"{url}\">{}</div>",
        "aaaa bbbb cccc ".repeat(20)
    ));
    doc.base_url = "http://example.test/page.html".to_string();
    let mut pixels = vec![0u8; 100 * 100 * 4];
    for y in 0..100 { for x in 0..30 { pixels[(y * 100 + x) * 4 + 3] = 255; } }
    let pixels = std::sync::Arc::new(pixels);
    // The `<img>` pixels came from a no-cors load.
    let f = find_by_id_mut(&mut doc.root, "f").unwrap();
    f.image_data = Some(pixels.clone());
    f.image_data_width = 100;
    f.image_data_height = 100;
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 800.0);
    let mut pending = Vec::new();
    crate::collect_remote_images(&doc.root, &doc.base_url.clone(), 800.0, 600.0, 1.0, &mut Vec::new(), &mut pending);
    assert!(pending.iter().any(|(_, _, target, candidate)|
        *target == crate::types::PendingImageTarget::ShapeOutside && candidate == url),
        "a cross-origin shape image is fetched (in CORS mode) even when the img decoded it: {pending:?}");
    let starts = |doc: &crate::types::Document| {
        let p = find_by_id(&doc.root, "p").unwrap();
        p.layout.line_cache.iter().map(|line| line.x - p.layout.content_rect.x).collect::<Vec<f32>>()
    };
    // A CORS result relays out the float (`Document::poll_images`).
    let float_id = find_by_id(&doc.root, "f").unwrap().node_id;
    let relayout = |doc: &mut crate::types::Document, engine: &mut LayoutEngine| {
        assert!(crate::dom::propagate_dirty_to_root(&mut doc.root, float_id));
        engine.layout_no_cascade(doc, 800.0);
    };
    relayout(&mut doc, &mut engine);
    assert!((starts(&doc)[0] - 100.0).abs() < 1.0, "pending CORS fetch: margin box {:?}", starts(&doc));
    // The server refused the origin: still the margin box, and no refetch.
    crate::images::cache::set_shape_image_cors(url, false);
    relayout(&mut doc, &mut engine);
    assert!((starts(&doc)[0] - 100.0).abs() < 1.0, "refused: margin box {:?}", starts(&doc));
    let mut again = Vec::new();
    crate::collect_remote_images(&doc.root, &doc.base_url.clone(), 800.0, 600.0, 1.0, &mut Vec::new(), &mut again);
    assert!(again.iter().all(|(_, _, target, _)| *target != crate::types::PendingImageTarget::ShapeOutside), "{again:?}");
    // Allowed: the shape applies.
    crate::images::cache::set_shape_image_cors(url, true);
    crate::images::cache::publish_decoded_image(url, crate::html::DecodedImage::Raster(pixels, 100, 100));
    relayout(&mut doc, &mut engine);
    assert!((starts(&doc)[0] - 30.0).abs() < 1.0, "allowed: shaped {:?}", starts(&doc));
}

/// css-shapes-1 §6.1: only pixels whose alpha exceeds `shape-image-threshold`
/// are part of the shape.
#[test]
fn shape_image_threshold_selects_which_pixels_shape_the_float() {
    for (threshold, start) in [("0", 60.0), ("0.6", 20.0), ("60%", 20.0)] {
        let mut doc = parse(&format!(
            "<style>body{{margin:0;font:10px/20px monospace}}
               #p{{width:300px}}
               #pic{{float:left;width:100px;height:100px;shape-outside:url(s.png);shape-image-threshold:{threshold}}}
             </style>
             <div id=p><img id=pic src=s.png>{}</div>",
            "aaaa bbbb cccc ".repeat(20)
        ));
        let mut engine = LayoutEngine::new();
        engine.layout(&mut doc, 800.0);
        // Opaque left 20 columns, then half-transparent up to 60.
        let mut pixels = vec![0u8; 100 * 100 * 4];
        for y in 0..100 {
            for x in 0..60 { pixels[(y * 100 + x) * 4 + 3] = if x < 20 { 255 } else { 128 }; }
        }
        let pic = find_by_id_mut(&mut doc.root, "pic").expect("pic");
        pic.image_width = 100;
        pic.image_height = 100;
        pic.image_data_width = 100;
        pic.image_data_height = 100;
        pic.image_data = Some(std::sync::Arc::new(pixels));
        pic.layout.layout_dirty = true;
        find_by_id_mut(&mut doc.root, "p").unwrap().layout.layout_dirty = true;
        engine.layout_no_cascade(&mut doc, 800.0);
        let p = find_by_id(&doc.root, "p").unwrap();
        let first = p.layout.line_cache.first().map(|line| line.x - p.layout.content_rect.x);
        assert_eq!(first.map(|x| x.round()), Some(start), "threshold {threshold}");
    }
}

/// css-shapes-1 §3.1: a floated box whose `shape-outside` names its own
/// background image wraps lines around that image's opaque pixels, which
/// fill its content box.
#[test]
fn shape_outside_background_image_wraps_text_around_opaque_pixels() {
    let mut doc = parse(&format!(
        "<style>body{{margin:0;font:10px/20px monospace}}
           #p{{width:300px}}
           #f{{float:left;width:100px;height:100px;background-image:url(s.png);shape-outside:url(s.png)}}
         </style>
         <div id=p><div id=f></div>{}</div>",
        "aaaa bbbb cccc ".repeat(20)
    ));
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 800.0);
    // A 50×50 image: opaque left 10 columns (20px drawn) in the top half.
    let mut pixels = vec![0u8; 50 * 50 * 4];
    for y in 0..50 {
        let opaque = if y < 25 { 10 } else { 50 };
        for x in 0..opaque { pixels[(y * 50 + x) * 4 + 3] = 255; }
    }
    let f = find_by_id_mut(&mut doc.root, "f").expect("float");
    f.bg_image_width = 50;
    f.bg_image_height = 50;
    f.bg_image_data = Some(std::sync::Arc::new(pixels));
    f.layout.layout_dirty = true;
    find_by_id_mut(&mut doc.root, "p").unwrap().layout.layout_dirty = true;
    engine.layout_no_cascade(&mut doc, 800.0);
    let p = find_by_id(&doc.root, "p").unwrap();
    let starts: Vec<f32> = p.layout.line_cache.iter().map(|line| (line.x - p.layout.content_rect.x).round()).collect();
    assert_eq!(starts[..4], [20.0, 20.0, 100.0, 100.0], "{starts:?}");
    assert_eq!(starts.get(5), Some(&0.0), "{starts:?}");
}

/// css-shapes-1 §6.1: a `<gradient>` shape image fills the float's content
/// box; its alpha over `shape-image-threshold` is the shape. Chrome 154:
/// a half-opaque gradient indents five lines by 50px; a fading one with a
/// 0.5 threshold indents two lines by the full 100px.
#[test]
fn shape_outside_gradient_wraps_text_around_its_alpha() {
    let text = "aaaa bbbb cccc ".repeat(30);
    let mut doc = parse(&format!(
        "<style>body{{margin:0;font:10px/20px monospace}}
           #p,#q{{width:300px}}
           #f{{float:left;width:100px;height:100px;shape-outside:linear-gradient(to right, black 50%, transparent 50%)}}
           #g{{float:left;width:100px;height:100px;shape-outside:linear-gradient(to bottom, rgba(0,0,0,.8), transparent);shape-image-threshold:.5}}
         </style>
         <div id=p><div id=f></div>{text}</div><div id=q style='clear:both'><div id=g></div>{text}</div>"
    ));
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 800.0);
    let starts = |id: &str| {
        let node = find_by_id(&doc.root, id).unwrap();
        node.layout.line_cache.iter().map(|line| (line.x - node.layout.content_rect.x).round()).collect::<Vec<f32>>()
    };
    let (p, q) = (starts("p"), starts("q"));
    assert!(p.len() >= 6 && p[..6] == [50.0, 50.0, 50.0, 50.0, 50.0, 0.0], "{p:?}");
    assert_eq!(q[..3], [100.0, 100.0, 0.0], "{q:?}");
}

/// css-shapes-1 §6.1: a gradient (or SVG) shape image is rasterized over the
/// float's content box once; relayouts reuse the raster instead of drawing
/// the gradient again, and wrap the lines the same way.
#[test]
fn shape_outside_gradient_raster_is_reused_across_layouts() {
    let text = "aaaa bbbb cccc ".repeat(30);
    // A stop no other test uses, so the thread's cache starts cold for it.
    let mut doc = parse(&format!(
        "<style>body{{margin:0;font:10px/20px monospace}} #p{{width:300px}}
           #f{{float:left;width:100px;height:100px;shape-outside:linear-gradient(to right, black 41.25%, transparent 41.25%)}}
         </style><div id=p><div id=f></div>{text}</div>"
    ));
    let starts = |doc: &Document| {
        let node = find_by_id(&doc.root, "p").unwrap();
        node.layout.line_cache.iter().map(|line| (line.x - node.layout.content_rect.x).round()).collect::<Vec<f32>>()
    };
    let mut engine = LayoutEngine::new();
    let before = crate::layout::shape_raster_misses();
    engine.layout(&mut doc, 800.0);
    assert_eq!(crate::layout::shape_raster_misses() - before, 1, "one raster for the first layout");
    let first = starts(&doc);
    assert_eq!(first[..2], [41.0, 41.0], "{first:?}");
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 801.0);
    assert_eq!(crate::layout::shape_raster_misses() - before, 1, "the relayout reuses it");
    assert_eq!(starts(&doc), first);
}

/// css-shapes-1 §3.1: `rect()`, `xywh()` and `path()` shape floats (Chrome
/// 154 takes all three for `shape-outside`).
#[test]
fn shape_outside_rect_xywh_and_path_wrap_text() {
    for (shape, expect) in [
        ("rect(0 20px 50% 0)", [20.0, 20.0, 20.0, 0.0]),
        ("rect(auto 20px 50% auto)", [20.0, 20.0, 20.0, 0.0]),
        ("xywh(0 0 20px 50%)", [20.0, 20.0, 20.0, 0.0]),
        ("path('M0 0 L20 0 L20 50 L100 50 L100 100 L0 100 Z')", [20.0, 20.0, 100.0, 100.0]),
        ("shape(from top left, hline to 20px, vline by 50%, hline to right, vline to bottom, hline to 0, close)",
            [20.0, 20.0, 100.0, 100.0]),
        ("shape(nonzero, from 0 0, line to 20px 0, curve to 20px 50px with 20px 25px, line by 80px 0, \
            line to 100% 100%, line to 0 100%, close)", [20.0, 20.0, 100.0, 100.0]),
    ] {
        let doc = parse_and_layout(&format!(
            "<style>body{{margin:0;font:10px/20px monospace}}#p{{width:300px}}
               #f{{float:left;width:100px;height:100px;shape-outside:{shape}}}</style>
             <div id=p><div id=f></div>{}</div>",
            "aaaa bbbb cccc ".repeat(20)
        ), 800.0);
        let p = find_by_id(&doc.root, "p").unwrap();
        let starts: Vec<f32> = p.layout.line_cache.iter()
            .map(|line| (line.x - p.layout.content_rect.x).round()).collect();
        assert_eq!(starts[..4], expect, "{shape}: {starts:?}");
    }
    let mut r = crate::Renderer::new();
    let d = r.load_html("<p id=a style=\"shape-outside:xywh(1px 2px 3px 4px round 2px)\"></p>\
        <p id=b style=\"shape-outside:rect(0 auto 10px 0)\"></p><p id=c style=\"shape-outside:path('M0 0 L5 5 L0 5 Z')\"></p>\
        <p id=d style=\"shape-outside:xywh(0 0 -3px 4px)\"></p>\
        <p id=e style=\"shape-outside:shape(from 0 0, arc to 10px 10px of 5px cw, close)\"></p>\
        <p id=f style=\"shape-outside:shape(from 0 0, wiggle to 1px 1px)\"></p>", 400.0);
    for (id, set) in [("a", true), ("b", true), ("c", true), ("d", false), ("e", true), ("f", false)] {
        let node = d.get_box_by_id(d.get_element_by_id(id).unwrap()).unwrap();
        assert_eq!(node.style.shape_outside != "none", set, "{id}: {}", node.style.shape_outside);
    }
}

/// css-text-4 §6.2: `text-wrap: balance` keeps the line count and evens the
/// line lengths. Chrome 155 (300px, 24px/30px Arial) balances 16 words from
/// 25/21/22/9-character lines into four 19–21-character lines.
#[test]
fn text_wrap_balance_matches_chrome_line_breaks() {
    let words = "The quick brown fox jumps over the lazy dog and keeps running far away from here";
    let spans: String = words.split(' ').map(|word| format!("<span>{word}</span> ")).collect();
    let lines = |wrap: &str| {
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html(&format!(
            "<style>body{{margin:0}}div{{width:300px;font:24px/30px Arial;text-wrap:{wrap}}}</style><div id=d>{spans}</div>"), 400.0);
        let div = doc.get_element_by_id("d").unwrap();
        let mut rows: Vec<(f32, Vec<String>)> = Vec::new();
        for child in doc.get_node(div).unwrap().children.iter().filter(|child| child.tag == "span") {
            let y = doc.get_bounding_client_rect(child.node_id).unwrap().y.round();
            let word = child.children.first().map(|text| text.text.clone()).unwrap_or_default();
            match rows.iter_mut().find(|(row, _)| *row == y) {
                Some((_, row)) => row.push(word),
                None => rows.push((y, vec![word])),
            }
        }
        rows.into_iter().map(|(_, row)| row.join(" ")).collect::<Vec<_>>()
    };
    assert_eq!(lines("wrap"), ["The quick brown fox jumps", "over the lazy dog and", "keeps running far away", "from here"]);
    assert_eq!(lines("balance"), ["The quick brown fox", "jumps over the lazy", "dog and keeps running", "far away from here"]);
}

/// WPT css-tables `collapsed-borders-painting-order-012/013`: negative
/// vertical margins shrink an atomic inline's contribution to its line, as
/// they shrink its inline advance. A 100px inline-table with -50px margins in
/// a `line-height:0` cell adds no height, so the cell is its 100px of borders.
#[test]
fn negative_vertical_margins_shrink_an_atomic_inlines_line_contribution() {
    for outer in ["", ";display:inline-table"] {
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html(&format!("<!doctype html><style>body{{margin:0}}</style>\
            <table id=outer style='border-collapse:collapse;line-height:0{outer}'><td style='border:50px solid red;padding:0'>\
            <table id=inner style='border-collapse:collapse;margin:-50px;display:inline-table;vertical-align:top'>\
            <td style='border:50px solid green;padding:0'></td></table></td></table>"), 400.0);
        let cell = doc.get_bounding_client_rect(doc.get_element_by_id("outer").unwrap()).unwrap();
        let inner = doc.get_bounding_client_rect(doc.get_element_by_id("inner").unwrap()).unwrap();
        assert_eq!((cell.w, cell.h), (100.0, 100.0), "{outer}: outer table");
        assert_eq!((inner.x, inner.y, inner.w, inner.h), (cell.x, cell.y, 100.0, 100.0), "{outer}: inner table");
    }
    // An inline-block's baseline content keeps its ascent; only the bottom
    // margin box shrinks (line = 20px strut + 40px box - 30px margin).
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>body{margin:0;font:16px/20px Arial}</style>\
        <div id=host><span id=ib style='display:inline-block;vertical-align:top;height:40px;margin-bottom:-30px'></span></div>", 400.0);
    let host = doc.get_node(doc.get_element_by_id("host").unwrap()).unwrap().layout.border_rect;
    assert_eq!(host.h, 20.0);
}

