use crate::layout::LayoutEngine;
use crate::tests::harness::{find_box, parse, parse_and_layout};
use crate::types::*;

#[test]
fn grid_named_span_occupancy_covers_the_whole_probed_extent() {
    for flow in ["row", "column"] {
        let html = format!("<!doctype html><style>body{{margin:0}}\
            #g{{display:grid;grid-template-columns:1px;grid-template-rows:[R]1px;\
                grid-auto-rows:1px;grid-auto-flow:{flow}}}\
            #a{{grid-column:1;grid-row:R / span 200 R}}\
            #b,#c{{grid-column:1;grid-row:span 200}}</style>\
            <div id=g><div id=a></div><div id=b></div><div id=c></div></div>");
        let doc = parse_and_layout(&html,400.0);
        let a = crate::dom::query_selector(&doc.root,"#a").unwrap().layout.border_rect;
        let b = crate::dom::query_selector(&doc.root,"#b").unwrap().layout.border_rect;
        let c = crate::dom::query_selector(&doc.root,"#c").unwrap().layout.border_rect;
        assert_eq!((a.y,a.h,b.y,b.h,c.y,c.h),
            (0.0,200.0,200.0,200.0,400.0,200.0),"{flow}");
    }
}

#[test]
fn grid_auto_spans_grow_past_individual_span_limits_without_overlap() {
    for (flow, placement, expected) in [
        ("row", "grid-row:span 200", [(0.0,0.0),(0.0,200.0),(0.0,400.0)]),
        ("column", "grid-row:span 200", [(0.0,0.0),(1.0,0.0),(2.0,0.0)]),
        ("column", "grid-column:span 200", [(0.0,0.0),(200.0,0.0),(400.0,0.0)]),
    ] {
        let html = format!("<!doctype html><style>body{{margin:0}}\
            #g{{display:grid;grid-template-columns:1px;grid-template-rows:1px;\
                grid-auto-columns:1px;grid-auto-rows:1px;grid-auto-flow:{flow}}}\
            #g>div{{{placement}}}</style>\
            <div id=g><div id=a></div><div id=b></div><div id=c></div></div>");
        let doc = parse_and_layout(&html,800.0);
        for (id, expected) in ["a","b","c"].into_iter().zip(expected) {
            let rect = crate::dom::query_selector(&doc.root,&format!("#{id}")).unwrap().layout.border_rect;
            assert_eq!((rect.x,rect.y),expected,"{flow}; {placement}; {id}: {rect:?}");
        }
    }
}

#[test]
fn grid_named_span_chrome_fixture_geometry() {
    let html = include_str!("../../examples/html/grid_line_math.html");
    for width in [1000.0, 500.0] {
        let doc = parse_and_layout(html, width);
        for (name, x, y, w, h) in [
            ("forward", 64.0, 0.0, 96.0, 24.0),
            ("backward", 160.0, 0.0, 96.0, 24.0),
            ("forward-two", 64.0, 0.0, 192.0, 24.0),
            ("backward-two", 64.0, 0.0, 192.0, 24.0),
            ("both-spans", 0.0, 0.0, 32.0, 24.0),
            ("unanchored", 0.0, 0.0, 32.0, 24.0),
            ("positive-implicit", 288.0, 0.0, 32.0, 24.0),
            ("negative-implicit", 0.0, 0.0, 32.0, 24.0),
            ("absent-positive", 320.0, 0.0, 32.0, 24.0),
            ("absent-negative", 0.0, 0.0, 32.0, 24.0),
            ("search-side", 0.0, 0.0, 128.0, 24.0),
            ("row-forward", 0.0, 48.0, 128.0, 72.0),
            ("row-backward", 0.0, 120.0, 128.0, 72.0),
        ] {
            let parent = crate::dom::query_selector(&doc.root, &format!("#case-{name}")).unwrap();
            let child = crate::dom::query_selector(&doc.root, &format!("#named-{name}")).unwrap();
            let p = parent.layout.content_rect;
            let r = child.layout.border_rect;
            for (actual, expected) in [(r.x-p.x,x), (r.y-p.y,y), (r.w,w), (r.h,h)] {
                assert!((actual-expected).abs() < 0.01,
                    "{name} viewport {width}: {r:?} relative to {p:?}; expected {x},{y},{w},{h}");
            }
        }
    }
}

#[test]
fn grid_named_end_only_is_definite_in_both_auto_flows() {
    for flow in ["row", "column"] {
        for (placement, expected) in [
            ("grid-column-end:3 N", (32.0,0.0)),
            ("grid-row-end:3 N", (0.0,24.0)),
        ] {
            let html = format!("<!doctype html><style>body{{margin:0}}#grid{{display:grid;width:96px;\
                grid-template-columns:[N]32px [N]32px [N]32px [N];\
                grid-template-rows:[N]24px [N]24px [N]24px [N];grid-auto-flow:{flow}}}\
                #block{{grid-area:1/1/2/2}}#item{{{placement}}}</style>\
                <div id=grid><div id=block></div><div id=item></div></div>");
            let doc = parse_and_layout(&html,400.0);
            let rect = crate::dom::query_selector(&doc.root,"#item").unwrap().layout.border_rect;
            assert_eq!((rect.x,rect.y,rect.w,rect.h),(expected.0,expected.1,32.0,24.0),"{flow}: {placement}");
        }
    }
}

#[test]
fn grid_named_subgrid_searches_stay_within_inherited_tracks() {
    for (placement,x,w) in [
        ("N / span 2 N",0.0,64.0),
        ("span 2 N / -1 N",64.0,64.0),
        ("4 N / span 3 N",96.0,32.0),
        ("-6 N / span 2 N",0.0,32.0),
    ] {
        let html = format!("<!doctype html><style>body{{margin:0}}#grid{{display:grid;width:128px;\
            grid-template-columns:[N]32px [N]32px [N]32px [N]32px [N];grid-template-rows:24px}}\
            #sub{{display:grid;grid-column:1/-1;grid-template-columns:subgrid;grid-template-rows:24px}}\
            #item{{grid-column:{placement};grid-row:1}}</style>\
            <div id=grid><div id=sub><div id=item></div></div></div>");
        let doc = parse_and_layout(&html,400.0);
        let sub = crate::dom::query_selector(&doc.root,"#sub").unwrap().layout.content_rect;
        let rect = crate::dom::query_selector(&doc.root,"#item").unwrap().layout.border_rect;
        assert_eq!((rect.x-sub.x,rect.w),(x,w),"{placement}");
        assert!(rect.x >= sub.x && rect.x+rect.w <= sub.x+sub.w,"{placement}: {rect:?} in {sub:?}");
    }
}

#[test]
fn grid_named_span_warm_mutation_resize_pixels_match_fresh() {
    use crate::layout::inline_layout::cache_test_font_system;
    fn html(placement: &str) -> String {
        format!("<!doctype html><style>body{{margin:0;background:white}}#grid{{display:grid;\
            width:100%;grid-template-columns:[N]32px [N]32px [N]32px [N]32px [N];\
            grid-auto-columns:32px;grid-auto-rows:24px}}#item{{grid-column:{placement};\
            height:24px;min-width:0;background:#a6d9ca}}</style><div id=grid><div id=item></div></div>")
    }
    for dpr in [1.0,2.0] {
        for tiled in [false,true] {
            let mut warm = crate::Renderer::from_font_system(cache_test_font_system(false));
            warm.use_tiles = tiled;
            let mut doc = warm.load_html_vp(&html("N / span 2 N"),400.0,120.0);
            let id = doc.get_element_by_id("item").unwrap();
            for (placement,width) in [("N / span 2 N",400.0),("-6 N / span 2 N",320.0),
                ("6 N / span 1",400.0),("span 2 N / -1 N",320.0),("N / span N",400.0)] {
                doc.set_style_property(id,"grid-column",placement);
                let engine = warm.layout_engine();
                engine.viewport_h = 120.0;
                engine.layout(&mut doc,width);
                let mut actual = tiny_skia::Pixmap::new((width*dpr) as u32,(120.0*dpr) as u32).unwrap();
                warm.render(&mut doc,&mut actual,dpr);
                let mut fresh = crate::Renderer::from_font_system(cache_test_font_system(false));
                fresh.use_tiles = tiled;
                let mut cold = fresh.load_html_vp(&html(placement),width,120.0);
                let a = crate::dom::query_selector(&doc.root,"#item").unwrap().layout.border_rect;
                let b = crate::dom::query_selector(&cold.root,"#item").unwrap().layout.border_rect;
                assert_eq!(a,b,"{placement}, {width}");
                let mut expected = tiny_skia::Pixmap::new(actual.width(),actual.height()).unwrap();
                fresh.render(&mut cold,&mut expected,dpr);
                let difference = actual.data().chunks_exact(4).zip(expected.data().chunks_exact(4))
                    .enumerate().find(|(_, (a,b))| a != b)
                    .map(|(i,(a,b))| (i % actual.width() as usize,i / actual.width() as usize,a,b));
                assert!(difference.is_none(),"{placement}, width={width}, DPR={dpr}, tiles={tiled}: {difference:?}");
            }
        }
    }
}

fn subgrid_stretch_fixture(parent: &str, subgrid: &str, children: &str) -> String {
    format!("<!doctype html><style>body{{margin:0}}\
        #grid{{display:grid;width:400px;max-width:100%;grid-template-columns:120px 1fr;\
        grid-template-rows:30px;column-gap:8px;{parent}}}\
        #sub{{display:grid;grid-column:1/-1;grid-template-columns:subgrid;min-width:0;{subgrid}}}\
        #sub>div{{{children}}}</style><div id=grid><div id=sub><div id=a></div><div id=b></div></div></div>")
}

#[test]
fn subgrid_item_stretch_allocates_independent_auto_and_flexible_rows() {
    for rows in ["", "grid-template-rows:minmax(0,1fr)"] {
        let document = parse_and_layout(&subgrid_stretch_fixture("", rows, ""), 800.0);
        for selector in ["#sub", "#a", "#b"] {
            let node = crate::dom::query_selector(&document.root, selector).unwrap();
            assert_eq!(node.layout.border_rect.h, 30.0, "{rows}: {selector}");
        }
        assert_eq!(crate::dom::query_selector(&document.root, "#a").unwrap().layout.border_rect.w, 120.0);
        assert_eq!(crate::dom::query_selector(&document.root, "#b").unwrap().layout.border_rect.w, 272.0);
    }
}

#[test]
fn subgrid_item_stretch_respects_self_items_explicit_height_and_auto_margins() {
    for (parent, subgrid, height, y) in [
        ("align-items:start", "", 10.0, 0.0),
        ("align-items:center", "", 10.0, 10.0),
        ("align-items:start", "align-self:stretch", 30.0, 0.0),
        ("", "align-self:end", 10.0, 20.0),
        ("", "height:12px", 12.0, 0.0),
        ("", "margin-top:auto", 10.0, 20.0),
        ("", "margin-top:auto;margin-bottom:auto", 10.0, 10.0),
        ("", "min-height:40px", 40.0, 0.0),
        ("", "max-height:20px", 20.0, 0.0),
    ] {
        let document = parse_and_layout(&subgrid_stretch_fixture(parent, subgrid, "height:10px"), 800.0);
        let node = crate::dom::query_selector(&document.root, "#sub").unwrap();
        assert_eq!((node.layout.border_rect.h, node.layout.border_rect.y), (height, y),
            "{parent}; {subgrid}: {:?}", node.layout);
        let child = crate::dom::query_selector(&document.root, "#a").unwrap();
        assert_eq!((child.layout.border_rect.h, child.layout.border_rect.y), (10.0, y));
    }
}

#[test]
fn subgrid_item_stretch_accounts_for_box_sizing_and_independent_content_alignment() {
    for (style, outer, inner) in [
        ("box-sizing:content-box;padding-block:3px;border-block:2px solid", 30.0, 20.0),
        ("box-sizing:border-box;padding-block:3px;border-block:2px solid", 30.0, 20.0),
        ("box-sizing:content-box;padding-block:3px;border-block:2px solid;max-height:20px", 30.0, 20.0),
        ("box-sizing:border-box;padding-block:3px;border-block:2px solid;max-height:20px", 20.0, 10.0),
    ] {
        let document = parse_and_layout(&subgrid_stretch_fixture("", style, ""), 800.0);
        let node = crate::dom::query_selector(&document.root, "#sub").unwrap();
        assert_eq!((node.layout.border_rect.h, node.layout.content_rect.h), (outer, inner), "{style}");
        assert_eq!(crate::dom::query_selector(&document.root, "#a").unwrap().layout.border_rect.h, inner, "{style}");
    }
    for (align, y) in [("start", 0.0), ("center", 10.0), ("end", 20.0)] {
        let document = parse_and_layout(&subgrid_stretch_fixture("",
            &format!("grid-template-rows:10px;align-content:{align}"), ""), 800.0);
        assert_eq!(crate::dom::query_selector(&document.root, "#sub").unwrap().layout.border_rect.h, 30.0);
        let child = crate::dom::query_selector(&document.root, "#a").unwrap();
        assert_eq!((child.layout.border_rect.h, child.layout.border_rect.y), (10.0, y), "{align}");
    }
}

#[test]
fn subgrid_item_stretch_row_subgrid_honors_independent_inline_allocation() {
    for (style, width, x) in [
        ("width:60px;justify-self:center", 60.0, 120.0),
        ("width:60px;margin-left:auto", 60.0, 240.0),
        ("width:60px;margin-inline:auto", 60.0, 120.0),
        ("max-width:100px", 100.0, 0.0),
        ("min-width:350px", 350.0, 0.0),
    ] {
        let document = parse_and_layout(&format!("<style>body{{margin:0}}\
            #grid{{display:grid;grid-template-columns:300px;grid-template-rows:30px}}\
            #sub{{display:grid;grid-template-rows:subgrid;height:3px;min-height:90px;\
            align-self:start;{style}}}</style><div id=grid><div id=sub><div id=a></div></div></div>"), 800.0);
        let node = crate::dom::query_selector(&document.root, "#sub").unwrap();
        assert_eq!((node.layout.border_rect.w, node.layout.border_rect.x), (width, x), "{style}");
        assert_eq!(node.layout.border_rect.h, 30.0, "subgridded-axis size/alignment constraints are ignored");
        let child = crate::dom::query_selector(&document.root, "#a").unwrap();
        assert_eq!((child.layout.border_rect.w, child.layout.border_rect.h), (width, 30.0), "{style}");
    }
}

#[test]
fn subgrid_item_stretch_warm_resize_matches_cold_and_preserves_owner_style_identity() {
    for style in ["", "max-height:20px", "align-self:center", "margin-block:auto"] {
        let html = subgrid_stretch_fixture("", style, "");
        let mut warm = parse_and_layout(&html, 800.0);
        let owner = crate::dom::query_selector(&warm.root, "#sub").unwrap().style.clone();
        let canonical = owner.as_ref().clone();
        let child_styles = ["#a", "#b"].map(|selector|
            crate::dom::query_selector(&warm.root, selector).unwrap().style.as_ref().clone());
        let mut engine = LayoutEngine::new();
        for viewport in [800.0, 260.0, 260.0, 800.0] {
            crate::dom::mark_layout_dirty(&mut warm.root);
            engine.layout_no_cascade(&mut warm, viewport);
            let cold = parse_and_layout(&html, viewport);
            for selector in ["#grid", "#sub", "#a", "#b"] {
                let actual = crate::dom::query_selector(&warm.root, selector).unwrap();
                let expected = crate::dom::query_selector(&cold.root, selector).unwrap();
                assert_eq!(actual.layout.border_rect, expected.layout.border_rect, "{style}, {viewport}: {selector}");
                assert_eq!(actual.layout.content_rect, expected.layout.content_rect, "{style}, {viewport}: {selector}");
            }
            let current = crate::dom::query_selector(&warm.root, "#sub").unwrap();
            assert_eq!(current.style.as_ref(), &canonical);
            assert!(std::sync::Arc::ptr_eq(&owner, &current.style), "allocation must not rewrite the owner's canonical style");
            for (selector, expected) in ["#a", "#b"].into_iter().zip(&child_styles) {
                assert_eq!(crate::dom::query_selector(&warm.root, selector).unwrap().style.as_ref(), expected);
            }
        }
    }
}

fn grid_cyclic_maximum_fixture(tracks: &str, item: &str) -> String {
    format!("<!doctype html><style>body{{margin:24px}}\
        #stage{{position:relative;width:600px;max-width:100%;height:90px}}\
        #grid{{position:absolute;top:0;right:0;display:grid;max-width:50%;{tracks}}}\
        #item{{width:240px;max-width:100%;height:40px;{item}}}\
        </style><div id=stage><div id=grid><div id=item></div></div></div>")
}

#[test]
fn grid_cyclic_maximum_contribution_preserves_auto_track_floor() {
    for item in ["", "max-width:calc(100% + 0px)", "min-width:10px",
        "min-width:10px;max-width:calc(100% + 0px)"] {
        for (viewport, grid_width) in [(500.0, 226.0), (800.0, 240.0)] {
            let document = parse_and_layout(&grid_cyclic_maximum_fixture("", item), viewport);
            let grid = crate::dom::query_selector(&document.root, "#grid").unwrap();
            let child = crate::dom::query_selector(&document.root, "#item").unwrap();
            assert!((grid.layout.content_rect.w - grid_width).abs() < 0.01,
                "viewport {viewport}, {item}: {:?}", grid.layout.content_rect);
            assert!((child.layout.border_rect.w - 240.0).abs() < 0.01,
                "cyclic maximum must not shrink the auto track: viewport {viewport}, {item}: {:?}",
                child.layout.border_rect);
        }
    }
}

#[test]
fn grid_cyclic_maximum_contribution_uses_auto_area_not_definite_container() {
    for (maximum, expected) in [("100%", 240.0), ("50%", 120.0), ("0%", 0.0)] {
        let html = format!("<style>body{{margin:0}}#grid{{display:grid;width:226px}}\
            #item{{width:240px;max-width:{maximum};height:40px}}#probe{{height:1px}}\
            </style><div id=grid><div id=item></div><div id=probe></div></div>");
        let document = parse_and_layout(&html, 500.0);
        let item = crate::dom::query_selector(&document.root, "#item").unwrap();
        let probe = crate::dom::query_selector(&document.root, "#probe").unwrap();
        assert!((probe.layout.border_rect.w - 240.0).abs() < 0.01,
            "auto area must retain the unbounded intrinsic contribution: {maximum}: {:?}", probe.layout.border_rect);
        assert!((item.layout.border_rect.w - expected).abs() < 0.01,
            "final maximum must resolve against the 240px area: {maximum}: {:?}", item.layout.border_rect);
    }
}

#[test]
fn grid_cyclic_maximum_contribution_keeps_definite_maxima_and_final_clamps() {
    for (tracks, item, grid_width, child_width) in [
        ("", "max-width:200px", 200.0, 200.0),
        ("", "min-width:10px;max-width:200px", 200.0, 200.0),
        ("grid-template-columns:minmax(0,1fr)", "", 226.0, 226.0),
        ("grid-template-columns:180px", "", 180.0, 180.0),
    ] {
        let document = parse_and_layout(&grid_cyclic_maximum_fixture(tracks, item), 500.0);
        let grid = crate::dom::query_selector(&document.root, "#grid").unwrap();
        let child = crate::dom::query_selector(&document.root, "#item").unwrap();
        assert!((grid.layout.content_rect.w - grid_width).abs() < 0.01,
            "{tracks}, {item}: {:?}", grid.layout.content_rect);
        assert!((child.layout.border_rect.w - child_width).abs() < 0.01,
            "final percentage must use the resolved area: {tracks}, {item}: {:?}", child.layout.border_rect);
    }
}

#[test]
fn grid_cyclic_maximum_contribution_resize_matches_cold_without_style_mutation() {
    for item in ["", "min-width:10px;max-width:calc(100% + 0px)"] {
        let html = grid_cyclic_maximum_fixture("", item);
        let mut document = parse_and_layout(&html, 800.0);
        let owners = ["#stage", "#grid", "#item"].map(|selector| {
            let style = crate::dom::query_selector(&document.root, selector).unwrap().style.clone();
            let value = style.as_ref().clone();
            (style, value)
        });
        let mut engine = LayoutEngine::new();
        for viewport in [800.0, 500.0, 500.0, 800.0] {
            crate::dom::mark_layout_dirty(&mut document.root);
            engine.layout_no_cascade(&mut document, viewport);
            let cold = parse_and_layout(&html, viewport);
            for (selector, (owner, value)) in ["#stage", "#grid", "#item"].into_iter().zip(&owners) {
                let warm = crate::dom::query_selector(&document.root, selector).unwrap();
                let fresh = crate::dom::query_selector(&cold.root, selector).unwrap();
                assert_eq!(warm.layout.border_rect, fresh.layout.border_rect, "{selector}, {viewport}, {item}");
                assert_eq!(warm.layout.content_rect, fresh.layout.content_rect, "{selector}, {viewport}, {item}");
                assert_eq!(warm.style.as_ref(), value, "canonical style changed: {selector}");
                assert!(std::sync::Arc::ptr_eq(&warm.style, owner), "style owner replaced: {selector}");
            }
        }
    }
}

#[test]
fn grid_auto_track_lists_repeat_on_both_axes() {
    for (axis, template, flow, auto, expected) in [
        ("columns", "grid-template-rows:20px", "column", "40px 80px", [40.0, 80.0, 40.0, 80.0]),
        ("rows", "grid-template-columns:20px", "row", "30px 50px", [30.0, 50.0, 30.0, 50.0]),
    ] {
        let doc = parse_and_layout(&format!("<style>body{{margin:0}}#grid{{display:grid;width:400px;{template};grid-auto-flow:{flow};grid-auto-{axis}:{auto};align-content:start;justify-content:start}}</style><div id=grid><div id=a></div><div id=b></div><div id=c></div><div id=d></div></div>"), 800.0);
        for (id, expected) in ["a", "b", "c", "d"].into_iter().zip(expected) {
            let rect = crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().layout.border_rect;
            let size = if axis == "columns" { rect.w } else { rect.h };
            assert!((size - expected).abs() < 0.1, "{axis}: {id}: {rect:?}");
        }
    }
}

#[test]
fn grid_auto_track_lists_cycle_backwards_before_explicit_grid() {
    let doc = parse_and_layout("<style>body{margin:0}#grid{display:grid;width:500px;grid-template-columns:100px;grid-auto-columns:40px 80px;grid-template-rows:20px;justify-content:start}#a{grid-column:-4}#b{grid-column:-3}#c{grid-column:1}#d{grid-column:2}#e{grid-column:3}#grid>div{grid-row:1}</style><div id=grid><div id=a></div><div id=b></div><div id=c></div><div id=d></div><div id=e></div></div>", 800.0);
    for (id, expected) in [("a", 40.0), ("b", 80.0), ("c", 100.0), ("d", 40.0), ("e", 80.0)] {
        let rect = crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().layout.border_rect;
        assert!((rect.w - expected).abs() < 0.1, "{id}: {rect:?}");
    }
}

#[test]
fn grid_auto_track_list_combines_flexible_and_math_sizes() {
    let doc = parse_and_layout("<style>body{margin:0}#grid{display:grid;width:804px;grid-auto-flow:column;grid-auto-columns:1fr max(119px,33.33% - 16px);grid-template-rows:120px}</style><div id=grid><div id=a></div><div id=b></div></div>", 1000.0);
    let a = crate::dom::query_selector(&doc.root, "#a").unwrap().layout.border_rect;
    let b = crate::dom::query_selector(&doc.root, "#b").unwrap().layout.border_rect;
    let second = 804.0 * 0.3333 - 16.0;
    assert!((b.w - second).abs() < 0.1, "{b:?}");
    assert!((a.w - (804.0 - second)).abs() < 0.1, "{a:?}");
}

#[test]
fn grid_auto_items_do_not_resolve_nested_percentages_against_all_columns() {
    let doc = parse_and_layout(
        "<style>body{margin:0}#grid{display:grid;width:1248px;grid-template-columns:repeat(4,1fr);gap:32px}.card img{display:block;width:100%;height:100%}</style><div id=grid><div id=first class=card><figure style='margin:0'><img width=288 height=192></figure></div><div id=second>short</div><div>short</div><div>short</div></div>",
        1280.0,
    );
    let first = crate::dom::query_selector(&doc.root, "#first").unwrap().layout.border_rect;
    let second = crate::dom::query_selector(&doc.root, "#second").unwrap().layout.border_rect;
    assert!((first.w - 288.0).abs() < 0.1, "{first:?}");
    assert!((second.x - 320.0).abs() < 0.1, "{second:?}");
}

#[test]
fn grid_minmax_keeps_nested_math_arguments() {
    for (minimum, maximum, expected_min, expected_max) in [
        ("max(200px,275px)", "1fr", 275.0, 0.0),
        ("clamp(100px,50%,300px)", "min(400px,500px)", 300.0, 400.0),
    ] {
        let track = crate::css::parse_single_track(&format!("minmax({minimum},{maximum})"));
        assert_eq!(track.kind, GridTrackKind::MinMax);
        assert_eq!(track.min_kind, GridTrackKind::Calc);
        assert!((track.min_calc_length.unwrap().resolve(16.0, 690.0, 16.0) - expected_min).abs() < 0.01);
        if expected_max > 0.0 {
            assert_eq!(track.max_kind, GridTrackKind::Calc);
            assert!((track.max_calc_length.unwrap().resolve(16.0, 690.0, 16.0) - expected_max).abs() < 0.01);
        } else {
            assert_eq!(track.max_kind, GridTrackKind::Fractional);
        }
    }
}

#[test]
fn grid_auto_fit_nested_math_minimum_wraps_list_items() {
    let doc = parse_and_layout(
        "<style>body{margin:0}ul{display:grid;width:690px;padding:0;margin:0;gap:12.8px;--minimum:200px;--preferred:275px;grid-template-columns:repeat(auto-fit,minmax(max(var(--minimum),var(--preferred)),1fr))}li{min-width:200px;height:28px;list-style:none}</style><ul><li id=a></li><li id=b></li><li id=c></li><li></li><li></li><li></li><li></li><li></li><li></li><li></li><li></li></ul>",
        1280.0,
    );
    let a = crate::dom::query_selector(&doc.root, "#a").unwrap().layout.border_rect;
    let b = crate::dom::query_selector(&doc.root, "#b").unwrap().layout.border_rect;
    let c = crate::dom::query_selector(&doc.root, "#c").unwrap().layout.border_rect;
    assert!((a.w - 338.6).abs() < 0.1, "{a:?}");
    assert!((b.x - 351.4).abs() < 0.1, "{b:?}");
    assert!((c.x - a.x).abs() < 0.1);
    assert!((c.y - a.y - 40.8).abs() < 0.1, "{c:?}");
}

#[test]
fn spanning_rows_respect_single_item_intrinsic_growth_limits() {
    let doc = parse_and_layout(
        "<style>body{margin:0}#grid{display:grid;width:300px;grid-template-columns:100px 200px;grid-template-rows:max-content;gap:32px 0;align-items:start}\
         .left{grid-column:1;height:100%}#first>div{height:235px}#second>div{height:66px}\
         #image{grid-column:2;grid-row:1/span 3;height:442px}</style>\
         <div id=grid><div id=first class=left><div></div></div><div id=second class=left><div></div></div><div id=image></div></div>",
        600.0,
    );
    let first = crate::dom::query_selector(&doc.root, "#first").unwrap().layout.border_rect;
    let second = crate::dom::query_selector(&doc.root, "#second").unwrap().layout.border_rect;
    let grid = crate::dom::query_selector(&doc.root, "#grid").unwrap().layout.border_rect;
    assert_eq!(first.h, 235.0);
    assert_eq!(second.h, 66.0);
    assert_eq!(second.y, 267.0);
    assert_eq!(grid.h, 442.0);
}

#[test]
fn dense_keyword_backfills_a_late_spanning_sidebar() {
    for flow in ["dense", "row dense", "dense row"] {
        let doc = parse_and_layout(&format!(
            "<style>body{{margin:0}}#grid{{display:grid;width:300px;grid-template-columns:repeat(3,100px);grid-template-rows:repeat(3,40px);grid-auto-flow:{flow}}}\
             .story{{grid-column:1/span 2;height:40px}}#sidebar{{grid-column:3;grid-row:span 3;height:120px}}</style>\
             <div id=grid><div class=story></div><div class=story></div><div class=story></div><div id=sidebar></div></div>"
        ), 600.0);
        let sidebar = crate::dom::query_selector(&doc.root, "#sidebar").unwrap();
        assert_eq!(sidebar.layout.border_rect.x, 200.0, "{flow}");
        assert_eq!(sidebar.layout.border_rect.y, 0.0, "{flow}");
    }
}

#[test]
fn grid_repeat_count_uses_dimensionless_integer_math() {
    for (expression, expected) in [("calc(5 - 1)", 4), ("calc(2.5)", 3), ("min(4, 6)", 4)] {
        let tracks = crate::css::parse_track_list(
            &format!("repeat({expression}, 100px) 1fr"), &mut Vec::new());
        assert_eq!(tracks.len(), expected + 1, "{expression}");
    }
    let doc = parse_and_layout(
        "<style>body{margin:0}#grid{display:grid;width:500px;--count:5;grid-template-columns:repeat(calc(var(--count) - 1),100px) 1fr}#grid>div{height:20px}</style><div id=grid><div id=a></div><div id=b></div><div id=c></div><div id=d></div><div id=e></div></div>",
        800.0,
    );
    for (i, id) in ["a", "b", "c", "d", "e"].iter().enumerate() {
        let rect = crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().layout.border_rect;
        assert_eq!(rect.y, 0.0);
        assert_eq!(rect.x, i as f32 * 100.0);
        assert_eq!(rect.w, 100.0);
    }
}

#[test]
fn grid_inline_alignment_preserves_signed_end_and_center_overflow() {
    for (alignment, expected) in [
        ("end", -60.0),
        ("center", -30.0),
        ("unsafe end", -60.0),
        ("unsafe center", -30.0),
        ("start", 0.0),
    ] {
        let doc = parse_and_layout(&format!(
            "<style>body{{margin:0}}#grid{{display:grid;width:40px;grid-template-columns:40px}}#item{{width:100px;min-width:0;height:10px;justify-self:{alignment}}}</style><div id=grid><div id=item></div></div>"
        ), 800.0);
        let grid = crate::dom::query_selector(&doc.root, "#grid").unwrap().layout.border_rect;
        let item = crate::dom::query_selector(&doc.root, "#item").unwrap().layout.border_rect;
        assert!((item.w - 100.0).abs() < 0.1, "{alignment}: {item:?}");
        assert!((item.x - grid.x - expected).abs() < 0.1,
            "{alignment}: grid {grid:?}, item {item:?}");
    }
}

#[test]
fn grid_inline_safe_alignment_falls_back_only_for_overflow() {
    for (parent, child, width, expected) in [
        ("start", "safe end", 100.0, 0.0),
        ("start", "safe center", 100.0, 0.0),
        ("safe end", "auto", 100.0, 0.0),
        ("safe center", "auto", 100.0, 0.0),
        ("safe end", "unsafe end", 100.0, -60.0),
        ("safe center", "center", 100.0, -30.0),
        ("end", "safe center", 100.0, 0.0),
        ("start", "safe end", 20.0, 20.0),
        ("start", "safe center", 20.0, 10.0),
        ("safe end", "auto", 20.0, 20.0),
        ("safe center", "auto", 20.0, 10.0),
        ("start", "safe end;justify-self:end", 100.0, -60.0),
    ] {
        let doc = parse_and_layout(&format!(
            "<style>body{{margin:0}}#grid{{display:grid;width:40px;grid-template-columns:40px;justify-items:{parent}}}#item{{width:{width}px;min-width:0;height:10px;justify-self:{child}}}</style><div id=grid><div id=item></div></div>"
        ), 800.0);
        let grid = crate::dom::query_selector(&doc.root, "#grid").unwrap().layout.border_rect;
        let item = crate::dom::query_selector(&doc.root, "#item").unwrap().layout.border_rect;
        assert!((item.x - grid.x - expected).abs() < 0.1,
            "{parent}/{child}/{width}: grid {grid:?}, item {item:?}");
    }
}

#[test]
fn grid_block_safe_alignment_honors_overflow_overrides_and_margins() {
    for direction in ["ltr", "rtl"] {
        for (parent, child, height, margins, expected) in [
            ("start", "safe center", 100, "", 0.0),
            ("safe end", "auto", 100, "", 0.0),
            ("safe center", "auto", 100, "", 0.0),
            ("safe center", "unsafe center", 100, "", -30.0),
            ("safe end", "end", 100, "", -60.0),
            ("start", "safe end", 20, "", 20.0),
            ("safe center", "auto", 20, "", 10.0),
            ("start", "safe center", 100, "margin-top:2px;margin-bottom:4px", 2.0),
            ("start", "unsafe center", 100, "margin-top:2px;margin-bottom:4px", -31.0),
            ("center", "auto", 20, "margin-top:auto", 20.0),
            ("end", "auto", 20, "margin-bottom:auto", 0.0),
            ("end", "auto", 20, "margin-top:auto;margin-bottom:auto", 10.0),
            ("center", "auto", 100, "margin-top:auto;margin-bottom:auto", 0.0),
            ("start", "safe center;align-self:center", 100, "", -30.0),
        ] {
            let doc = parse_and_layout(&format!(r#"<!doctype html><style>
                body{{margin:0}}#grid{{display:grid;width:80px;height:40px;
                grid-template-columns:80px;grid-template-rows:40px;direction:{direction};align-items:{parent}}}
                #item{{height:{height}px;min-height:0;align-self:{child};{margins}}}
                </style><div id=grid><div id=item></div></div>"#), 400.0);
            let grid = crate::dom::query_selector(&doc.root, "#grid").unwrap().layout.content_rect;
            let item = crate::dom::query_selector(&doc.root, "#item").unwrap().layout.border_rect;
            assert!((item.y - grid.y - expected).abs() < 0.1,
                "{direction} {parent}/{child}/{height}/{margins}: {grid:?}, {item:?}");
        }
    }
}

#[test]
fn grid_block_safe_alignment_mutations_match_fresh_layout() {
    let html = |alignment: &str| format!(r#"<!doctype html><style>
        body{{margin:0}}#grid{{display:grid;width:80px;height:40px;
        grid-template-columns:80px;grid-template-rows:40px;align-items:safe center}}
        #item{{height:100px;min-height:0;align-self:{alignment}}}
        </style><div id=grid><div id=item></div></div>"#);
    let mut warm = parse_and_layout(&html("safe center"), 400.0);
    let item = warm.get_element_by_id("item").unwrap();
    let mut engine = crate::layout::LayoutEngine::new();
    for alignment in ["unsafe center", "safe center", "unsafe end", "safe end", "auto"] {
        warm.set_style_property(item, "align-self", alignment);
        for width in [400.0, 240.0, 400.0] {
            engine.layout(&mut warm, width);
            let fresh = parse_and_layout(&html(alignment), width);
            for selector in ["#grid", "#item"] {
                let actual = crate::dom::query_selector(&warm.root, selector).unwrap().layout.border_rect;
                let expected = crate::dom::query_selector(&fresh.root, selector).unwrap().layout.border_rect;
                assert_eq!(actual, expected, "{alignment}/{width}/{selector}");
            }
        }
    }
}

#[test]
fn grid_block_safe_alignment_applies_to_subgrid_and_subgrid_descendants() {
    for inherited_rows in [false, true] {
        for (alignment, expected) in [("safe center", 0.0), ("safe end", 0.0),
            ("unsafe center", -30.0), ("unsafe end", -60.0)] {
            let (rows, item_style, child_style, subject) = if inherited_rows {
                ("subgrid", format!("align-items:{alignment}"), "height:100px", "#child")
            } else {
                ("auto", format!("height:100px;align-self:{alignment}"), "height:10px", "#sub")
            };
            let doc = parse_and_layout(&format!(r#"<!doctype html><style>
                body{{margin:0}}#grid{{display:grid;width:80px;height:40px;
                grid-template-columns:80px;grid-template-rows:40px}}
                #sub{{display:grid;grid-template-columns:subgrid;grid-template-rows:{rows};{item_style}}}
                #child{{{child_style}}}</style>
                <div id=grid><div id=sub><div id=child></div></div></div>"#), 400.0);
            let grid = crate::dom::query_selector(&doc.root, "#grid").unwrap().layout.content_rect;
            let item = crate::dom::query_selector(&doc.root, subject).unwrap().layout.border_rect;
            assert!((item.y - grid.y - expected).abs() < 0.1,
                "rows={rows}, {alignment}: {grid:?}, {item:?}");
        }
    }
}

#[test]
fn grid_block_safe_alignment_applies_to_positioned_static_rectangles() {
    for (parent, own, x, y) in [
        ("safe center", "auto", 0.0, 0.0),
        ("center", "safe center", 0.0, 0.0),
        ("safe center", "unsafe center", -20.0, -30.0),
    ] {
        let doc = parse_and_layout(&format!(r#"<!doctype html><style>
            body{{margin:0}}#grid{{position:relative;display:grid;width:80px;height:40px;
            grid-template-columns:80px;grid-template-rows:40px;place-items:{parent}}}
            #item{{position:absolute;width:120px;height:100px;place-self:{own}}}
            </style><div id=grid><div id=item></div></div>"#), 400.0);
        let grid = crate::dom::query_selector(&doc.root, "#grid").unwrap().layout.content_rect;
        let item = crate::dom::query_selector(&doc.root, "#item").unwrap().layout.border_rect;
        assert!((item.x - grid.x - x).abs() < 0.1 && (item.y - grid.y - y).abs() < 0.1,
            "{parent}/{own}: {grid:?}, {item:?}");
    }
}

#[test]
fn grid_inline_alignment_safety_inherit_and_initial_preserve_other_flags() {
    use crate::css::property_defs::{
        SAFETY_ALIGN_ITEMS, SAFETY_JUSTIFY_ITEMS, SAFETY_JUSTIFY_SELF,
    };
    let doc = parse(
        "<style>#parent{justify-items:safe center;justify-self:safe end}#inherited{justify-items:inherit;justify-self:inherit;align-items:safe center}#reset{justify-items:safe end;justify-self:safe end;justify-items:initial;justify-self:initial;align-items:safe center}</style><div id=parent><div id=inherited></div><div id=reset></div></div>"
    );
    let inherited = crate::dom::query_selector(&doc.root, "#inherited").unwrap();
    assert_eq!(inherited.style.layout.justify_items, AlignItems::Center);
    assert_eq!(inherited.style.layout.justify_self, AlignSelf::FlexEnd);
    let horizontal = SAFETY_JUSTIFY_ITEMS | SAFETY_JUSTIFY_SELF;
    assert_eq!(inherited.style.layout.align_safety & horizontal, horizontal);
    assert_ne!(inherited.style.layout.align_safety & SAFETY_ALIGN_ITEMS, 0);
    let reset = crate::dom::query_selector(&doc.root, "#reset").unwrap();
    assert_eq!(reset.style.layout.align_safety & horizontal, 0);
    assert_ne!(reset.style.layout.align_safety & SAFETY_ALIGN_ITEMS, 0);
}

#[test]
fn grid_inline_auto_margins_distribute_only_positive_free_space() {
    for (left, right, width, expected) in [
        ("auto", "auto", 100.0, 0.0),
        ("auto", "0", 100.0, 0.0),
        ("0", "auto", 100.0, 0.0),
        ("auto", "auto", 20.0, 10.0),
        ("auto", "0", 20.0, 20.0),
        ("0", "auto", 20.0, 0.0),
    ] {
        for alignment in ["end", "center", "safe end"] {
            let doc = parse_and_layout(&format!(
                "<style>body{{margin:0}}#grid{{display:grid;width:40px;grid-template-columns:40px}}#item{{width:{width}px;min-width:0;height:10px;margin-left:{left};margin-right:{right};justify-self:{alignment}}}</style><div id=grid><div id=item></div></div>"
            ), 800.0);
            let grid = crate::dom::query_selector(&doc.root, "#grid").unwrap().layout.border_rect;
            let item = crate::dom::query_selector(&doc.root, "#item").unwrap().layout.border_rect;
            assert!((item.x - grid.x - expected).abs() < 0.1,
                "{left}/{right}/{width}/{alignment}: grid {grid:?}, item {item:?}");
        }
    }
}

#[test]
fn grid_zero_fraction_inline_layout_clips_resting_label_and_reveals_full_track() {
    for (tracks, expected_width, icon_offset) in [
        ("0fr auto", 16.0, 0.0),
        ("1fr auto", 116.0, 100.0),
    ] {
        let doc = parse_and_layout(&format!(
            "<style>body{{margin:0}}#host{{width:300px}}#grid{{display:inline-grid;grid-template-columns:{tracks};overflow:hidden;column-gap:0;align-items:center}}#label{{display:flex;min-width:0;white-space:nowrap;justify-self:end}}#content{{display:block;width:100px;height:16px;background:red}}#icon{{display:inline-flex;width:16px;height:16px;background:blue}}#after{{display:inline-block;width:12px;height:16px}}</style><div id=host><span id=grid><span id=label><span id=content></span></span><span id=icon></span></span><span id=after></span></div>"
        ), 800.0);
        let node = |id| crate::dom::query_selector(&doc.root, id).unwrap();
        let grid = node("#grid");
        let grid_rect = grid.layout.border_rect;
        let label = node("#label").layout.border_rect;
        let content = node("#content").layout.border_rect;
        let icon = node("#icon").layout.border_rect;
        let after = node("#after").layout.border_rect;
        assert_eq!(grid.style.box_.display, Display::InlineGrid);
        assert_eq!(grid.style.box_.overflow_x, Overflow::Hidden);
        assert!((grid_rect.w - expected_width).abs() < 0.1,
            "{tracks}: inline-grid used size {grid_rect:?}");
        assert!((icon.x - grid_rect.x - icon_offset).abs() < 0.1,
            "{tracks}: icon {icon:?}, grid {grid_rect:?}");
        assert!((icon.w - 16.0).abs() < 0.1);
        assert!((after.x - grid_rect.right()).abs() < 0.1,
            "{tracks}: following inline {after:?} must use the actual grid width");
        assert!((content.w - 100.0).abs() < 0.1,
            "{tracks}: label content must not be shrunk into the icon");
        if tracks == "0fr auto" {
            assert!(label.right() <= grid_rect.x + 0.1,
                "resting label must lie outside the grid's overflow clip: {label:?}");
            assert!(content.right() <= grid_rect.x + 0.1,
                "resting content must not overlap the visible icon: {content:?} {icon:?}");
        } else {
            assert!((label.x - grid_rect.x).abs() < 0.1);
            assert!((content.x - grid_rect.x).abs() < 0.1);
            assert!(content.right() <= icon.x + 0.1,
                "revealed label must precede rather than overlap the icon: {content:?} {icon:?}");
        }
    }
}

#[test]
fn grid_zero_fraction_intrinsics_use_track_base_not_overflowing_label() {
    for (tracks, label_minimum, minimum, maximum) in [
        ("0fr auto", "0", 16.0, 16.0),
        ("0fr auto", "auto", 116.0, 116.0),
        ("minmax(24px,0fr) auto", "0", 40.0, 40.0),
        ("1fr auto", "0", 16.0, 116.0),
        ("0fr 16px", "0", 16.0, 16.0),
    ] {
        let doc = parse(&format!(
            "<style>#grid{{display:inline-grid;grid-template-columns:{tracks};overflow:hidden}}#label{{display:flex;min-width:{label_minimum};white-space:nowrap;justify-self:end}}#content{{width:100px;height:16px}}#icon{{width:16px;height:16px}}</style><div id=grid><span id=label><span id=content></span></span><span id=icon></span></div>"
        ));
        let grid = crate::dom::query_selector(&doc.root, "#grid").unwrap();
        let engine = LayoutEngine::new();
        let sizes = crate::layout::grid::intrinsic_column_sizes(&engine, grid, 16.0, 16.0).unwrap();
        assert!((sizes.min_content - minimum).abs() < 0.1,
            "{tracks}/{label_minimum}: {sizes:?}");
        assert!((sizes.max_content - maximum).abs() < 0.1,
            "{tracks}/{label_minimum}: {sizes:?}");
    }
}

#[test]
fn grid_zero_fraction_intrinsics_preserve_gaps_edges_and_complex_fallback() {
    let doc = parse(
        "<style>#grid{display:inline-grid;grid-template-columns:0fr auto;column-gap:7px}#label{display:flex;min-width:0;padding:3px;border:1px solid;white-space:nowrap}#content{width:100px;height:16px}#icon{width:16px;height:16px}</style><div id=grid><span id=label><span id=content></span></span><span id=icon></span></div>"
    );
    let grid = crate::dom::query_selector(&doc.root, "#grid").unwrap();
    let engine = LayoutEngine::new();
    let sizes = crate::layout::grid::intrinsic_column_sizes(&engine, grid, 16.0, 16.0).unwrap();
    assert!((sizes.min_content - 31.0).abs() < 0.1, "{sizes:?}");
    assert!((sizes.max_content - 31.0).abs() < 0.1, "{sizes:?}");
    // A span over the flexible column leaves the fast path for the full
    // column sizing (`grid_lanes::grid_intrinsic_fallback`): the 30px item
    // sets the `0fr` column's base, and css-grid-1 §11.5 step 4 grows it to
    // the 40px span, the `auto` column staying empty: 40px either way.
    let doc = parse("<style>#grid{display:inline-grid;grid-template-columns:0fr auto}#item{grid-column:span 2;\
        width:40px;height:5px}#icon{width:30px;height:5px}</style><div id=grid><span id=item></span><span id=icon></span></div>");
    let grid = crate::dom::query_selector(&doc.root, "#grid").unwrap();
    let sizes = crate::layout::grid::intrinsic_column_sizes(&engine, grid, 16.0, 16.0).unwrap();
    assert!((sizes.min_content - 40.0).abs() < 0.1 && (sizes.max_content - 40.0).abs() < 0.1, "{sizes:?}");
}

#[test]
fn grid_cyclic_percent_width_zero_minimum_keeps_spanning_controls_in_container() {
    for width in ["100%", "calc(100% - 0px)"] {
        let doc = parse_and_layout(&format!(
            "<style>body{{margin:0}}#grid{{display:grid;width:240px;grid-template-columns:repeat(12,1fr)}}#item{{grid-column:span 12;width:{width};min-width:0}}#strip{{white-space:nowrap}}#strip>span{{display:inline-block;width:180px;height:20px}}#controls{{width:60px;height:20px;margin-inline:auto}}</style><div id=grid><div id=item><div id=strip><span></span><span></span><span></span><span></span><span></span></div><div id=controls>1 / 5</div></div></div>"
        ), 800.0);
        let rect = |id| crate::dom::query_selector(&doc.root, id).unwrap().layout.border_rect;
        let grid = rect("#grid");
        let item = rect("#item");
        let controls = rect("#controls");
        assert!((item.w - 240.0).abs() < 0.1, "{width}: {item:?}");
        assert!((controls.x + controls.w / 2.0 - grid.x - grid.w / 2.0).abs() < 0.1,
            "{width}: controls {controls:?}, grid {grid:?}");
        assert!(controls.x >= grid.x && controls.right() <= grid.right());
    }
}

#[test]
fn grid_cyclic_percent_zero_minimum_does_not_erase_definite_or_auto_minimums() {
    for (width, minimum, expected_first, expected_second) in [
        ("100%", "0", 120.0, 120.0),
        ("100%", "auto", 600.0, 0.0),
        ("300px", "0", 300.0, 0.0),
    ] {
        let doc = parse_and_layout(&format!(
            "<style>body{{margin:0}}#grid{{display:grid;width:240px;grid-template-columns:1fr 1fr}}#item{{width:{width};min-width:{minimum}}}#wide{{width:600px;height:20px}}</style><div id=grid><div id=item><div id=wide></div></div><div id=second></div></div>"
        ), 800.0);
        let item = crate::dom::query_selector(&doc.root, "#item").unwrap().layout.border_rect;
        let second = crate::dom::query_selector(&doc.root, "#second").unwrap().layout.border_rect;
        assert!((item.w - expected_first).abs() < 0.1, "{width}/{minimum}: {item:?}");
        assert!((second.w - expected_second).abs() < 0.1, "{width}/{minimum}: {second:?}");
    }
}

#[test]
fn grid_spanning_flexible_auto_minimum_keeps_nowrap_strip_controls_centered() {
    for width in ["auto", "100%", "calc(100% - 0px)"] {
        let doc = parse_and_layout(&format!(
            "<style>body{{margin:0}}#grid{{display:grid;width:1280px;grid-template-columns:repeat(12,1fr);gap:32px}}#item{{grid-column:span 12;width:{width};min-width:auto}}#stack{{display:flex;flex-direction:column-reverse}}#strip{{white-space:nowrap}}#strip>span{{display:inline-block;width:86vw;height:40px;vertical-align:top}}#controls{{width:168px;height:44px;margin:16px auto 0}}</style><div id=grid><div id=item><div id=stack><div id=controls>1 / 5</div><div id=strip><span id=tile></span><span></span><span></span><span></span><span></span></div></div></div></div>"
        ), 1280.0);
        let rect = |id| crate::dom::query_selector(&doc.root, id).unwrap().layout.border_rect;
        let grid = rect("#grid");
        let item = rect("#item");
        let stack = rect("#stack");
        let controls = rect("#controls");
        assert!((item.w - 1280.0).abs() < 0.1, "{width}: item {item:?}");
        assert!((stack.w - 1280.0).abs() < 0.1, "{width}: stack {stack:?}");
        assert!((controls.x - grid.x - 556.0).abs() < 0.1,
            "{width}: controls {controls:?}, grid {grid:?}");
        assert!((rect("#tile").w - 1100.8).abs() < 0.1,
            "nowrap content must still overflow rather than shrink");
    }
}

#[test]
fn picture_grid_item_keeps_its_named_area_and_image_constraints() {
    let doc = parse_and_layout(r"<style>
        #figure{display:grid;width:280px;grid-template-areas:'image'}
        #figure>*{grid-area:image}
        #image{display:block;width:auto;height:auto;max-width:100%;aspect-ratio:2/1;object-fit:cover}
        #overlay{width:40px;height:40px;align-self:end;justify-self:start}
        </style><div id=figure><picture id=picture><source srcset=''><img id=image width=1000 height=563></picture><a id=overlay></a></div>", 800.0);
    let rect = |selector| crate::dom::query_selector(&doc.root, selector).unwrap().layout.border_rect;
    let figure = rect("#figure");
    let picture = rect("#picture");
    let image = rect("#image");
    let overlay = rect("#overlay");
    assert!((image.w - 280.0).abs() < 0.1, "image: {image:?}");
    assert!((image.h - 140.0).abs() < 0.1, "image: {image:?}");
    assert!((picture.h - 140.0).abs() < 0.1, "picture: {picture:?}");
    assert!((figure.h - 140.0).abs() < 0.1, "figure: {figure:?}");
    assert!((overlay.y + overlay.h - image.y - image.h).abs() < 0.1,
        "overlay: {overlay:?}, image: {image:?}");
}

#[test]
fn image_auto_ratio_keeps_natural_dimensions_after_max_width() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(r"<style>
        #parent{width:280px}img{display:block;width:auto;height:auto;max-width:100%;aspect-ratio:auto 2/1}
        </style><div id=parent><img id=image src='data:image/svg+xml,%3Csvg%20xmlns=%22http://www.w3.org/2000/svg%22%20width=%221000%22%20height=%22400%22/%3E' width=1000 height=400></div>", 800.0);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        doc.poll_pending_images();
        if crate::dom::query_selector(&doc.root, "#image").unwrap().svg_document.is_some() { break; }
        assert!(std::time::Instant::now() < deadline,
            "inline SVG never decoded: {:?}", doc.image_load_errors);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    renderer.layout_engine().layout(&mut doc, 800.0);
    let image = crate::dom::query_selector(&doc.root, "#image").unwrap();
    assert!(image.svg_document.is_some() && !image.image_load_failed,
        "the natural-ratio test must provide a decoded image, not dimension attributes alone");
    assert!(image.style.box_.aspect_ratio_auto);
    assert!((image.layout.content_rect.w - 280.0).abs() < 0.1);
    assert!((image.layout.content_rect.h - 112.0).abs() < 0.1);
}

#[test]
fn image_specified_ratio_transfers_definite_height_using_sizing_box() {
    for sizing in ["content-box", "border-box"] {
        let doc = parse_and_layout(&format!(r"<style>
            img{{display:block;width:auto;height:40px;padding:10px;aspect-ratio:2/1;box-sizing:{sizing}}}
            </style><img id=image width=1000 height=400>"), 800.0);
        let image = crate::dom::query_selector(&doc.root, "#image").unwrap();
        let rect = if sizing == "border-box" {image.layout.border_rect} else {image.layout.content_rect};
        assert!((rect.w - 80.0).abs() < 0.1 && (rect.h - 40.0).abs() < 0.1,
            "{sizing}: {rect:?}");
    }
}

#[test]
fn inline_variable_repeat_grid_keeps_nested_flex_cards_equal() {
    let doc = parse_and_layout(r"<style>
        .container{width:590px;container:card-content/inline-size}
        #grid{display:grid;width:590px;grid-auto-flow:column;grid-template-columns:1fr;gap:10px 20px;justify-content:space-between}
        @container card-content (width > 313px){#grid{grid-template-columns:repeat(var(--count),1fr)}}
        .card{display:flex;flex-direction:column;flex-grow:1;gap:8px;min-width:auto}
        .column{display:flex;flex-direction:column;gap:8px}
        h2{font:22px/22px sans-serif;margin:0}p{font:12px/16px sans-serif;margin:0}
        </style><div class=container><div id=grid style='--count:2'><div class=card id=first><div class=column><h2>Several words form the first headline about today's news</h2><p>Opinion | Author</p></div></div><div class=card id=second><div class=column><h2>Another headline about public calls for reimbursement</h2><p>News | Author</p></div></div></div></div>", 800.0);
    for id in ["#first", "#second"] {
        let rect = crate::dom::query_selector(&doc.root, id).unwrap().layout.border_rect;
        assert!((rect.w - 285.0).abs() < 0.1, "{id}: {rect:?}");
        assert!(rect.h < 150.0, "{id}: {rect:?}");
    }
}

#[test]
fn row_subgrid_normal_and_zero_gaps_remain_distinct() {
    for (gap, offset) in [("", 120.0), ("row-gap:normal", 120.0), ("row-gap:0", 110.0)] {
        let doc = parse_and_layout(&format!(r"<style>
            #grid{{display:grid;width:300px;grid-template-rows:100px 100px;row-gap:20px}}
            #card{{display:grid;grid-row:1/3;grid-template-rows:subgrid;{gap}}}
            #card>div{{height:20px;align-self:start}}
            </style><div id=grid><div id=card><div id=first></div><div id=second></div></div></div>"), 500.0);
        let first = crate::dom::query_selector(&doc.root, "#first").unwrap().layout.border_rect;
        let second = crate::dom::query_selector(&doc.root, "#second").unwrap().layout.border_rect;
        assert!((second.y - first.y - offset).abs() < 0.01, "{gap}: {first:?} {second:?}");
    }
}

#[test]
fn row_subgrid_cards_keep_box_edges_and_descendant_row_contributions() {
    let doc = parse_and_layout(r"<style>
        #grid{display:grid;width:600px;grid-template-columns:1fr 1fr;grid-template-rows:auto 1fr;gap:24px}
        .card{box-sizing:border-box;display:grid;grid-template-rows:subgrid;grid-row:span 2;gap:8px;padding:40px;border-top:6px solid;border-right:6px solid}
        .number{height:66px}.description{height:27px}
        </style><div id=grid><div id=a class=card><div id=number class=number></div><div id=description class=description></div></div>
        <div id=b class=card><div class=number></div><div class=description></div></div></div>", 800.0);
    let rect = |id: &str| crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().layout.border_rect;
    let a = rect("a");
    let b = rect("b");
    assert!((a.w - 288.0).abs() < 0.01, "card width: {a:?}");
    assert!((a.h - 187.0).abs() < 0.01, "card height: {a:?}");
    assert!((b.x - a.x - a.w - 24.0).abs() < 0.01, "column gap: {a:?} {b:?}");
    let number = rect("number");
    let description = rect("description");
    assert!((number.w - 202.0).abs() < 0.01, "number width: {number:?}");
    assert!((number.y - a.y - 46.0).abs() < 0.01, "top inset: {number:?}");
    assert!((description.y - number.y - number.h - 8.0).abs() < 0.01,
        "subgrid row gap: {number:?} {description:?}");
    assert!((a.y + a.h - description.y - description.h - 40.0).abs() < 0.01,
        "bottom inset: {a:?} {description:?}");
}

#[test]
fn spanning_base_growth_uses_nonaffected_track_capacity_before_exceeding_limits() {
    for axis in ["columns", "rows"] {
        for (tracks, expected) in [
            ("minmax(auto,50px) minmax(0,auto)", [50.0, 150.0]),
            ("minmax(0,auto) minmax(auto,50px)", [150.0, 50.0]),
            ("minmax(auto,50px) minmax(20px,50px)", [150.0, 50.0]),
        ] {
            let placement = if axis == "columns" { "column" } else { "row" };
            let minimum = if axis == "columns" { "width" } else { "height" };
            let doc = parse_and_layout(&format!(
                "<style>#grid{{display:grid;width:200px;grid-template-{axis}:{tracks};justify-content:start;align-content:start}}#span{{grid-{placement}:1/3;min-{minimum}:200px}}#first{{grid-{placement}:1}}#second{{grid-{placement}:2}}</style><div id=grid><div id=span></div><div id=first></div><div id=second></div></div>"
            ), 800.0);
            for (id, expected) in ["first", "second"].into_iter().zip(expected) {
                let rect = crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().layout.border_rect;
                let actual = if axis == "columns" { rect.w } else { rect.h };
                assert!((actual - expected).abs() < 0.01, "{axis}/{tracks}/{id}: {actual} != {expected}");
            }
        }
    }
}

#[test]
fn finite_grid_maxima_freeze_then_accommodate_required_spanning_minimums() {
    for axis in ["columns", "rows"] {
        for (tracks, gap, expected) in [
            ("minmax(auto,50px) auto", 0, [50.0, 150.0]),
            ("auto minmax(auto,50px)", 0, [150.0, 50.0]),
            ("minmax(auto,50px) minmax(auto,50px)", 0, [100.0, 100.0]),
            ("minmax(auto,50px) auto", 20, [50.0, 130.0]),
        ] {
            let placement = if axis == "columns" { "column" } else { "row" };
            let minimum = if axis == "columns" { "width" } else { "height" };
            let doc = parse_and_layout(&format!(
                "<style>#grid{{display:grid;width:200px;grid-template-{axis}:{tracks};gap:{gap}px;justify-content:start;align-content:start}}#span{{grid-{placement}:1/3;min-{minimum}:200px}}#first{{grid-{placement}:1}}#second{{grid-{placement}:2}}</style><div id=grid><div id=span></div><div id=first></div><div id=second></div></div>"
            ), 800.0);
            for (id, expected) in ["first", "second"].into_iter().zip(expected) {
                let rect = crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().layout.border_rect;
                let actual = if axis == "columns" { rect.w } else { rect.h };
                assert!((actual - expected).abs() < 0.01, "{axis}/{tracks}/{gap}/{id}: {actual} != {expected}");
            }
        }
    }
}

#[test]
fn unequal_flexible_spans_commit_together_on_both_axes() {
    for axis in ["columns", "rows"] {
        for reversed in [false, true] {
            let placement = if axis == "columns" { "column" } else { "row" };
            let minimum = if axis == "columns" { "width" } else { "height" };
            let short = format!("<div style='grid-{placement}:1/3;min-{minimum}:100px'></div>");
            let long = format!("<div style='grid-{placement}:1/4;min-{minimum}:200px'></div>");
            let items = if reversed { format!("{long}{short}") } else { format!("{short}{long}") };
            let doc = parse_and_layout(&format!(
                "<style>#grid{{display:grid;width:100px;height:100px;grid-template-{axis}:20px 1fr 3fr;justify-content:start;align-content:start}}#first{{grid-{placement}:2}}#second{{grid-{placement}:3}}</style><div id=grid>{items}<div id=first></div><div id=second></div></div>"
            ), 800.0);
            for (id, expected) in [("first", 80.0), ("second", 135.0)] {
                let rect = crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().layout.border_rect;
                let actual = if axis == "columns" { rect.w } else { rect.h };
                assert!((actual - expected).abs() < 0.01, "{axis}/{reversed}/{id}: {actual} != {expected}");
            }
        }
    }
}

#[test]
fn single_flexible_track_initializes_automatic_minimum_before_spanning_growth() {
    for (minimum, expected) in [("auto", [400.0, 352.0]), ("0", [376.0, 376.0])] {
        let doc = parse_and_layout(&format!(
            "<style>#grid{{display:grid;width:768px;grid-template-columns:1fr 1fr;gap:16px}}#first{{min-width:{minimum}}}</style><div id=grid><div id=first><div style='width:400px'></div></div><div id=second></div></div>"
        ), 900.0);
        for (id, width) in ["first", "second"].into_iter().zip(expected) {
            let actual = crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().layout.border_rect.w;
            assert!((actual - width).abs() < 0.01, "{minimum}/{id}: {actual} != {width}");
        }
    }
}

#[test]
fn flexible_spanning_minimums_use_factors_on_both_axes() {
    for axis in ["columns", "rows"] {
        for (tracks, expected) in [
            ("20px 1fr 3fr", [45.0, 135.0]),
            ("20px .1fr .3fr", [72.0, 108.0]),
            ("20px 0fr 0fr", [90.0, 90.0]),
            ("20px 3fr 1fr", [135.0, 45.0]),
        ] {
            let placement = if axis == "columns" { "column" } else { "row" };
            let minimum = if axis == "columns" { "width" } else { "height" };
            let doc = parse_and_layout(&format!(
                "<style>#grid{{display:grid;width:100px;height:100px;grid-template-{axis}:{tracks};justify-content:start;align-content:start}}#span{{grid-{placement}:1/4;min-{minimum}:200px}}#first{{grid-{placement}:2}}#second{{grid-{placement}:3}}</style><div id=grid><div id=span></div><div id=first></div><div id=second></div></div>"
            ), 800.0);
            for (id, expected) in ["first", "second"].into_iter().zip(expected) {
                let rect = crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().layout.border_rect;
                let actual = if axis == "columns" { rect.w } else { rect.h };
                assert!((actual - expected).abs() < 0.01, "{axis}/{tracks}/{id}: {actual} != {expected}");
            }
        }
    }
}

#[test]
fn flexible_spanning_explicit_minimum_includes_its_outer_box() {
    for (item_style, expected) in [
        ("min-width:200px;padding:0 10px;box-sizing:border-box", [45.0, 135.0]),
        ("min-width:200px;padding:0 10px;box-sizing:content-box", [50.0, 150.0]),
        ("min-width:200px;max-width:50px", [45.0, 135.0]),
    ] {
        let doc = parse_and_layout(&format!(
            "<style>#grid{{display:grid;width:100px;grid-template-columns:20px 1fr 3fr}}#span{{grid-column:1/4;{item_style}}}#first{{grid-column:2}}#second{{grid-column:3}}</style><div id=grid><div id=span></div><div id=first></div><div id=second></div></div>"
        ), 800.0);
        for (id, expected) in ["first", "second"].into_iter().zip(expected) {
            let width = crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().layout.border_rect.w;
            assert!((width - expected).abs() < 0.01, "{item_style}/{id}: {width} != {expected}");
        }
    }
}

#[test]
fn intrinsic_grid_functions_keep_content_contributions_separate_from_auto_minimums() {
    for (columns, expected) in [
        ("min-content auto", [200.0, 0.0]),
        ("max-content auto", [200.0, 0.0]),
        ("auto max-content", [0.0, 200.0]),
        ("minmax(min-content,max-content) auto", [200.0, 0.0]),
        ("minmax(0,min-content) auto", [100.0, 100.0]),
        ("min-content max-content", [100.0, 100.0]),
    ] {
        let doc = parse_and_layout(&format!(
            "<style>body{{margin:0}}#grid{{display:grid;width:300px;grid-template-columns:{columns};justify-content:start}}#span{{grid-column:1/3;grid-row:1;min-width:0}}#first{{grid-column:1;grid-row:1}}#second{{grid-column:2;grid-row:1}}</style><div id=grid><div id=span><div style='width:200px;height:20px'></div></div><div id=first></div><div id=second></div></div>"
        ), 800.0);
        for (id, width) in ["first", "second"].into_iter().zip(expected) {
            assert_eq!(crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().layout.border_rect.w,
                width, "{columns}/{id}");
        }
    }
}

#[test]
fn nonspanning_intrinsic_tracks_preserve_min_content_even_with_zero_item_minimum() {
    for columns in ["min-content", "max-content", "minmax(0,min-content)", "minmax(min-content,max-content)"] {
        let doc = parse_and_layout(&format!(
            "<style>#grid{{display:grid;width:300px;grid-template-columns:{columns};justify-content:start}}#item{{min-width:0}}</style><div id=grid><div id=item><div style='width:200px;height:20px'></div></div></div>"
        ), 800.0);
        assert_eq!(crate::dom::query_selector(&doc.root, "#item").unwrap().layout.border_rect.w, 200.0, "{columns}");
    }
}

#[test]
fn fit_content_row_growth_respects_caps_without_clamping_automatic_minimums() {
    for (height, rows, item_style, expected) in [
        ("auto", "fit-content(50px)", "min-height:0", 50.0),
        ("auto", "fit-content(50px)", "overflow:hidden", 50.0),
        ("auto", "fit-content(50px)", "min-height:80px", 80.0),
        ("auto", "fit-content(50px)", "", 200.0),
        ("100px", "fit-content(50px)", "min-height:0", 50.0),
        ("60px", "fit-content(50px)", "min-height:0", 40.0),
        ("auto", "fit-content(50px)", "min-height:80px;padding:10px 0;box-sizing:border-box", 80.0),
        ("auto", "fit-content(50px)", "min-height:80px;padding:10px 0;box-sizing:content-box", 100.0),
        ("200px", "fit-content(25%)", "min-height:0", 50.0),
        ("200px", "fit-content(calc(20px + 15%))", "min-height:0", 50.0),
    ] {
        let doc = parse_and_layout(&format!(
            "<style>body{{margin:0}}#grid{{display:grid;width:200px;height:{height};grid-template-rows:{rows} 20px;align-content:start}}#item{{{item_style}}}</style><div id=grid><div id=item><div style='height:200px'></div></div><div id=next></div></div>"
        ), 800.0);
        let grid = crate::dom::query_selector(&doc.root, "#grid").unwrap();
        let item = crate::dom::query_selector(&doc.root, "#item").unwrap();
        let next = crate::dom::query_selector(&doc.root, "#next").unwrap();
        assert_eq!(item.layout.border_rect.h, expected, "{height}/{rows}/{item_style}");
        assert_eq!(next.layout.border_rect.y - grid.layout.content_rect.y, expected);
    }
}

#[test]
fn fit_content_spanning_contributions_count_gutters_once_in_both_axes() {
    for axis in ["rows", "columns"] {
        let doc = parse_and_layout(&format!(
            "<style>body{{margin:0}}#grid{{display:grid;width:300px;grid-template-{axis}:fit-content(50px) auto;gap:20px;align-content:start;justify-content:start}}#span{{grid-{placement}:1/3;min-width:0;min-height:0}}#first{{grid-{placement}:1}}#second{{grid-{placement}:2}}</style><div id=grid><div id=span><div style='width:{width}px;height:{height}px'></div></div><div id=first></div><div id=second></div></div>",
            placement = if axis == "rows" { "row" } else { "column" },
            width = if axis == "rows" { 20 } else { 200 },
            height = if axis == "rows" { 200 } else { 20 },
        ), 800.0);
        for (id, size) in [("first", 50.0), ("second", 130.0)] {
            let item = crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap();
            let actual = if axis == "rows" { item.layout.border_rect.h } else { item.layout.border_rect.w };
            assert_eq!(actual, size, "{axis}/{id}");
        }
    }
}

#[test]
fn fit_content_spanning_growth_freezes_capped_rows_and_redistributes_space() {
    for (rows, minimum, expected) in [
        ("fit-content(50px) auto", "0", [50.0, 150.0]),
        ("auto fit-content(50px)", "0", [150.0, 50.0]),
        ("fit-content(50px) fit-content(50px)", "0", [50.0, 50.0]),
        ("fit-content(50px) auto", "200px", [100.0, 100.0]),
    ] {
        let doc = parse_and_layout(&format!(
            "<style>body{{margin:0}}#grid{{display:grid;width:200px;grid-template-rows:{rows};align-content:start}}#span{{grid-row:1/3;grid-column:1;min-height:{minimum}}}#first{{grid-row:1;grid-column:1}}#second{{grid-row:2;grid-column:1}}</style><div id=grid><div id=span><div style='height:200px'></div></div><div id=first></div><div id=second></div></div>"
        ), 800.0);
        for (id, height) in ["first", "second"].into_iter().zip(expected) {
            assert_eq!(crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().layout.border_rect.h,
                height, "{rows}/{minimum}/{id}");
        }
    }
}

#[test]
fn implicit_fit_content_rows_apply_the_same_growth_limits() {
    let doc = parse_and_layout(
        "<style>body{margin:0}#grid{display:grid;width:200px;grid-auto-rows:fit-content(50px)}.item{min-height:0}</style><div id=grid><div id=first class=item><div style='height:200px'></div></div><div id=second class=item><div style='height:30px'></div></div></div>",
        800.0,
    );
    for (id, height) in [("first", 50.0), ("second", 30.0)] {
        assert_eq!(crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().layout.border_rect.h, height);
    }
}

#[test]
fn nested_grid_none_template_keeps_implicit_fit_content_tracks() {
    let doc = parse_and_layout(
        "<style>body{margin:0}.outer{display:grid;grid-template-columns:200px;align-items:start}.grid{display:grid;width:200px;grid-template-rows:fit-content(50px) 20px}#implicit{grid-template-rows:none;grid-auto-rows:fit-content(50px)}.item{min-height:0}</style><div class=outer><div id=implicit class=grid><div id=first class=item><div style='height:200px'></div></div><div id=second style='min-height:20px'></div></div></div>",
        800.0,
    );
    let grid = crate::dom::query_selector(&doc.root, "#implicit").unwrap();
    assert_eq!(grid.style.layout.grid_auto_rows.kind, GridTrackKind::FitContent);
    assert!(grid.style.rare().grid_template_rows.is_empty(), "none must remove explicit tracks");
    assert_eq!(grid.layout.border_rect.h, 70.0);
    assert_eq!(crate::dom::query_selector(&doc.root, "#first").unwrap().layout.border_rect.h, 50.0);
}

#[test]
fn none_grid_templates_remove_explicit_tracks_in_both_axes() {
    for keyword in ["none", "NONE", "  NoNe  "] {
        let doc = parse_and_layout(&format!(
            "<style>#grid{{display:grid;width:200px;grid-template-rows:100px 100px;grid-template-columns:[old] 100px 100px}}#grid{{grid-template-rows:{keyword};grid-template-columns:{keyword};grid-auto-rows:fit-content(50px);grid-auto-columns:40px}}#item{{min-height:0}}</style><div id=grid><div id=item><div style='height:200px'></div></div></div>"
        ), 800.0);
        let grid = crate::dom::query_selector(&doc.root, "#grid").unwrap();
        assert!(grid.style.rare().grid_template_rows.is_empty());
        assert!(grid.style.rare().grid_template_columns.is_empty());
        assert!(grid.style.layout.grid_col_line_names.is_empty());
        let item = crate::dom::query_selector(&doc.root, "#item").unwrap();
        assert_eq!(item.layout.border_rect.w, 40.0);
        assert_eq!(item.layout.border_rect.h, 50.0);
    }
}

#[test]
fn fit_content_column_spans_redistribute_capped_growth() {
    for (columns, minimum, expected) in [
        ("fit-content(50px) auto", "0", [50.0, 150.0]),
        ("auto fit-content(50px)", "0", [150.0, 50.0]),
        ("fit-content(50px) fit-content(50px)", "0", [50.0, 50.0]),
        ("fit-content(50px) auto", "200px", [100.0, 100.0]),
    ] {
        let doc = parse_and_layout(&format!(
            "<style>body{{margin:0}}#grid{{display:grid;width:300px;grid-template-columns:{columns};justify-content:start}}#span{{grid-column:1/3;grid-row:1;min-width:{minimum}}}#first{{grid-column:1;grid-row:1}}#second{{grid-column:2;grid-row:1}}</style><div id=grid><div id=span><div style='width:200px;height:20px'></div></div><div id=first></div><div id=second></div></div>"
        ), 800.0);
        for (id, width) in ["first", "second"].into_iter().zip(expected) {
            assert_eq!(crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().layout.border_rect.w,
                width, "{columns}/{minimum}/{id}");
        }
    }
}

#[test]
fn negative_lines_create_preceding_implicit_tracks_without_losing_span() {
    for (columns, placement) in [("none", "2 / -2"), ("100px", "1 / -3"), ("none", "-2 / 2")] {
        let doc = parse_and_layout(
            &format!("<style>body{{margin:0}}#grid{{display:grid;width:200px;column-gap:20px;grid-template-columns:{columns}}}#item{{grid-column:{placement};height:20px}}</style><div id=grid><div id=item></div></div>"),
            800.0,
        );
        let grid = crate::dom::query_selector(&doc.root, "#grid").unwrap();
        let item = crate::dom::query_selector(&doc.root, "#item").unwrap();
        assert_eq!(item.layout.border_rect.x, grid.layout.content_rect.x, "{columns}/{placement}");
        let expected = if columns == "none" { 200.0 } else { 80.0 };
        assert!((item.layout.border_rect.w - expected).abs() < 0.01, "{columns}/{placement}: {}", item.layout.border_rect.w);
    }
}

#[test]
fn preceding_implicit_tracks_preserve_positive_and_absolute_grid_lines() {
    let doc = parse_and_layout(
        "<style>body{margin:0}#grid{display:grid;position:relative;width:200px;column-gap:20px;grid-template-rows:30px}#full{grid-column:2/-2;grid-row:1/2}#positive{grid-column:1/2;grid-row:1/2}#absolute{position:absolute;grid-column:1/2;grid-row:1/2;width:10px;height:10px}</style><div id=grid><div id=full></div><div id=positive></div><div id=absolute></div></div>",
        800.0,
    );
    let full = crate::dom::query_selector(&doc.root, "#full").unwrap();
    let positive = crate::dom::query_selector(&doc.root, "#positive").unwrap();
    let absolute = crate::dom::query_selector(&doc.root, "#absolute").unwrap();
    assert_eq!(full.layout.border_rect.w, 200.0);
    assert_eq!(positive.layout.border_rect.x, 110.0);
    assert_eq!(positive.layout.border_rect.w, 90.0);
    assert_eq!(absolute.layout.border_rect.x, positive.layout.border_rect.x);
}

#[test]
fn definite_auto_rows_grow_from_item_minimums_not_max_content() {
    for (minimum, overflow, expected) in [
        ("0", "visible", 100.0),
        ("30px", "visible", 100.0),
        ("auto", "hidden", 100.0),
        ("auto", "visible", 300.0),
    ] {
        let doc = parse_and_layout(
            &format!("<style>body{{margin:0}}#grid{{display:grid;width:200px;height:100px;grid-template-columns:1fr}}#item{{min-height:{minimum};overflow:{overflow}}}#content{{height:300px}}</style><div id=grid><div id=item><div id=content></div></div></div>"),
            800.0,
        );
        let item = crate::dom::query_selector(&doc.root, "#item").unwrap();
        assert_eq!(item.layout.border_rect.h, expected, "min={minimum}, overflow={overflow}");
    }
}

#[test]
fn auto_row_growth_limits_freeze_short_rows_and_share_remaining_space() {
    for (tracks, first_height, expected) in [
        ("auto auto", 20, [20.0, 80.0]),
        ("auto auto", 300, [50.0, 50.0]),
        ("25px auto", 300, [25.0, 75.0]),
        ("max-content auto", 20, [20.0, 80.0]),
        ("minmax(0px, auto) auto", 300, [50.0, 50.0]),
        ("minmax(0px, max-content) auto", 300, [50.0, 50.0]),
        ("minmax(0px, min-content) auto", 300, [50.0, 50.0]),
    ] {
        let doc = parse_and_layout(
            &format!("<style>body{{margin:0}}#grid{{display:grid;width:200px;height:100px;grid-template-rows:{tracks}}}.item{{min-height:0}}</style><div id=grid><div id=first class=item><div style='height:{first_height}px'></div></div><div id=second class=item><div style='height:300px'></div></div></div>"),
            800.0,
        );
        for (id, height) in ["first", "second"].into_iter().zip(expected) {
            let item = crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap();
            assert_eq!(item.layout.border_rect.h, height, "{tracks}/{first_height}/{id}");
        }
    }
}

#[test]
fn grid_and_subgrid_items_keep_descendant_margins_inside() {
    for layout in [
        "display:grid",
        "display:inline-grid",
        "display:grid;grid-template-columns:subgrid",
    ] {
        let doc = parse_and_layout(
            &format!(
                "<style>body{{margin:0}}.outer{{display:grid;grid-template-columns:100px;justify-items:start}}.grid{{{layout};width:100px;align-items:start;justify-items:start}}p{{margin:16px 0;height:20px}}</style><div class=outer><div class=grid><div id=item><p id=first>first</p><p id=last>last</p></div></div></div>"
            ),
            800.0,
        );
        let item = crate::dom::query_selector(&doc.root, "#item").unwrap();
        let first = crate::dom::query_selector(&doc.root, "#first").unwrap();
        let last = crate::dom::query_selector(&doc.root, "#last").unwrap();
        assert_eq!(
            first.layout.border_rect.y - item.layout.content_rect.y,
            16.0,
            "{layout}"
        );
        assert_eq!(
            item.layout.content_rect.bottom() - last.layout.border_rect.bottom(),
            16.0,
            "{layout}"
        );
        assert_eq!(item.layout.content_rect.h, 88.0, "{layout}");
        assert_eq!(item.layout.collapsed_margin_top, 0.0, "{layout}");
        assert_eq!(item.layout.collapsed_margin_bottom, 0.0, "{layout}");
    }
}

#[test]
fn grid_item_contains_its_own_floats() {
    for layout in [
        "display:grid",
        "display:inline-grid",
        "display:grid;grid-template-columns:subgrid",
    ] {
        let doc = parse_and_layout(
            &format!(
                "<style>body{{margin:0}}.outer{{display:grid;grid-template-columns:100px}}.grid{{{layout};width:100px}}.float{{float:left;width:60px;height:40px}}</style><div class=outer><div class=grid><div id=item><div class=float></div></div></div></div>"
            ),
            800.0,
        );
        let item = crate::dom::query_selector(&doc.root, "#item").unwrap();
        assert_eq!(item.layout.content_rect.h, 40.0, "{layout}");
    }
}

#[test]
fn independent_layout_cache_reuses_only_matching_context_and_forced_sizes() {
    use crate::layout::Constraints;
    struct RestorePerf(bool);
    impl Drop for RestorePerf {
        fn drop(&mut self) {
            if !self.0 {
                crate::layout::perf::disable();
            }
        }
    }
    let _restore_perf = RestorePerf(crate::layout::perf::is_enabled());
    crate::layout::perf::enable();
    let mut doc = parse("<div id=item><p style='margin:16px 0;height:20px'>text</p></div>");
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 800.0);
    let id = doc.get_element_by_id("item").unwrap();
    let node = doc.get_box_by_id_mut(id).unwrap();
    let mut constraints = Constraints::new(100.0, 0.0, 0.0, 16.0, 16.0);
    constraints.force_independent_formatting_context = true;
    constraints.forced_width = Some(100.0);
    constraints.forced_height = Some(80.0);
    node.layout.layout_dirty = true;
    engine.layout_box(node, &constraints);
    engine.reset_layout_call_count();
    crate::layout::perf::reset();
    engine.layout_box(node, &constraints);
    assert_eq!(
        engine.layout_call_count(),
        1,
        "unchanged independent subtree should reuse geometry"
    );
    assert_eq!(crate::layout::perf::counters().layout_skipped, 1);
    constraints.forced_height = Some(120.0);
    engine.layout_box(node, &constraints);
    assert_eq!(node.layout.content_rect.h, 120.0);
    constraints.forced_height = None;
    engine.layout_box(node, &constraints);
    assert_eq!(node.layout.content_rect.h, 52.0);
    constraints.forced_width = Some(150.0);
    engine.layout_box(node, &constraints);
    assert_eq!(node.layout.content_rect.w, 150.0);
    constraints.forced_width = None;
    engine.layout_box(node, &constraints);
    assert_eq!(node.layout.content_rect.w, 100.0);
    constraints.force_independent_formatting_context = false;
    engine.layout_box(node, &constraints);
    assert_eq!(node.layout.collapsed_margin_top, 16.0);
    std::sync::Arc::make_mut(&mut node.style).box_.width = CssLength::Px(50.0);
    node.layout.layout_dirty = true;
    engine.layout_box(node, &constraints);
    std::sync::Arc::make_mut(&mut node.style).box_.width = CssLength::Auto;
    engine.layout_box(node, &constraints);
    assert_eq!(
        node.layout.content_rect.w, 100.0,
        "restored auto width must not reuse a temporary pixel width"
    );
    std::sync::Arc::make_mut(&mut node.style).box_.height = CssLength::Px(70.0);
    node.layout.layout_dirty = true;
    engine.layout_box(node, &constraints);
    std::sync::Arc::make_mut(&mut node.style).box_.height = CssLength::Auto;
    engine.layout_box(node, &constraints);
    assert_eq!(
        node.layout.content_rect.h, 20.0,
        "restored auto height must not reuse a temporary pixel height"
    );
    let child = node
        .children
        .iter_mut()
        .find(|child| child.tag == "p")
        .unwrap();
    std::sync::Arc::make_mut(&mut child.style).box_.height = CssLength::Px(40.0);
    child.layout.layout_dirty = true;
    node.has_dirty_layout_descendant = true;
    engine.layout_box(node, &constraints);
    assert_eq!(
        node.layout.content_rect.h, 40.0,
        "a clean parent must not prune over dirty descendant geometry"
    );
}

#[test]
fn grid_bare_named_rows_preserve_hero_spacer_tracks() {
    let doc = parse_and_layout(
        r#"<style>
          * { margin:0; padding:0 }
          #grid { display:grid; width:400px; grid-template-columns:1fr;
            grid-template-rows:40px [logo] auto 8px [heading] auto 24px [download] auto 64px }
          #grid > div { grid-column:1 / -1 }
          #logo { grid-row:logo; height:63px }
          #heading { grid-row:heading; height:168px }
          #download { grid-row:download }
          #download > div { height:198px }
        </style><div id=grid><div id=logo></div><div id=heading></div>
          <div id=download><div></div></div></div>"#,
        500.0,
    );
    for (id, y, h) in [
        ("logo", 40.0, 63.0),
        ("heading", 111.0, 168.0),
        ("download", 303.0, 198.0),
    ] {
        let item = find_by_id(&doc.root, id).unwrap();
        let rect = item.layout.border_rect;
        assert!(
            (rect.y - y).abs() < 0.1 && (rect.h - h).abs() < 0.1,
            "{id}: {rect:?}"
        );
        assert_eq!(item.style.layout.grid_row_start_name, id);
        assert_eq!(item.style.layout.grid_row_end_name, id);
    }
    let grid = find_by_id(&doc.root, "grid").unwrap().layout.border_rect;
    assert!((grid.h - 565.0).abs() < 0.1, "{grid:?}");
}

#[test]
fn grid_bare_named_lines_lock_rows_and_columns_during_auto_placement() {
    let doc = parse_and_layout(
        r#"<style>* { margin:0; padding:0 }
          #grid { display:grid; width:100px;
            grid-template-columns:20px [content] 80px;
            grid-template-rows:30px [heading] 40px }
          #row { grid-row:heading }
          #column { grid-column:content }
        </style><div id=grid><div id=row></div><div id=column></div></div>"#,
        200.0,
    );
    let row = find_by_id(&doc.root, "row").unwrap().layout.border_rect;
    let column = find_by_id(&doc.root, "column").unwrap().layout.border_rect;
    assert!(
        (row.x - 0.0).abs() < 0.1 && (row.y - 30.0).abs() < 0.1,
        "{row:?}"
    );
    assert!(
        (column.x - 20.0).abs() < 0.1 && (column.y - 0.0).abs() < 0.1,
        "{column:?}"
    );
}

#[test]
fn grid_named_area_edges_precede_same_named_explicit_lines() {
    for placement in [
        "grid-row:heading;grid-column:heading",
        "grid-row-start:heading;grid-row-end:heading;grid-column-start:heading;grid-column-end:heading",
        "grid-area:heading",
    ] {
        for earlier_edge in [false, true] {
            let edge = if earlier_edge { "[heading-start]" } else { "" };
            let doc = parse_and_layout(
                &format!(
                    r#"<style>* {{ margin:0; padding:0 }}
                  #grid {{ display:grid; width:90px;
                    grid-template-columns:[heading] 20px {edge} 30px 40px;
                    grid-template-rows:[heading] 20px {edge} 30px 40px;
                    grid-template-areas:'. . .' '. . .' '. . heading' }}
                  #item {{ {placement} }}
                </style><div id=grid><div id=item></div></div>"#
                ),
                200.0,
            );
            let rect = find_by_id(&doc.root, "item").unwrap().layout.border_rect;
            let (offset, size) = if earlier_edge {
                (20.0, 70.0)
            } else {
                (50.0, 40.0)
            };
            assert!(
                (rect.x - offset).abs() < 0.1
                    && (rect.y - offset).abs() < 0.1
                    && (rect.w - size).abs() < 0.1
                    && (rect.h - size).abs() < 0.1,
                "{placement}, earlier_edge={earlier_edge}: {rect:?}"
            );
        }
    }
}

#[test]
fn grid_literal_suffixed_identifiers_keep_their_own_edge_precedence() {
    for nested_edges in [false, true] {
        let nested_start = if nested_edges {
            "[heading-start-start]"
        } else {
            ""
        };
        let nested_end = if nested_edges {
            "[heading-end-end]"
        } else {
            ""
        };
        let doc = parse_and_layout(
            &format!(
                r#"<style>* {{ margin:0; padding:0 }}
              #grid {{ display:grid; width:100px; grid-template-columns:1fr;
                grid-template-rows:[heading] 10px [heading-start] 20px {nested_start}
                  30px [heading-end] 40px {nested_end} }}
              #item {{ grid-column:1; grid-row:heading-start / heading-end }}
            </style><div id=grid><div id=item></div></div>"#
            ),
            200.0,
        );
        let item = find_by_id(&doc.root, "item").unwrap();
        assert_eq!(item.style.layout.grid_row_start_name, "heading-start");
        assert_eq!(item.style.layout.grid_row_end_name, "heading-end");
        let rect = item.layout.border_rect;
        let (y, h) = if nested_edges {
            (30.0, 70.0)
        } else {
            (10.0, 50.0)
        };
        assert!(
            (rect.y - y).abs() < 0.1 && (rect.h - h).abs() < 0.1,
            "{rect:?}"
        );
    }
}

#[test]
fn grid_numbered_names_bypass_area_edges_and_default_end_to_auto() {
    for (name, offset, size) in [
        ("heading 2", 10.0, 20.0),
        ("2 heading", 10.0, 20.0),
        ("heading -2", 60.0, 40.0),
        ("-2 heading", 60.0, 40.0),
    ] {
        let doc = parse_and_layout(
            &format!(
                r#"<style>* {{ margin:0; padding:0 }}
              #grid {{ display:grid; width:100px;
                grid-template-columns:[heading heading-start] 10px [heading] 20px [heading]
                  30px [heading] 40px [heading heading-end];
                grid-template-rows:[heading heading-start] 10px [heading] 20px [heading]
                  30px [heading] 40px [heading heading-end] }}
              #item {{ grid-row:{name}; grid-column:{name} }}
            </style><div id=grid><div id=item></div></div>"#
            ),
            200.0,
        );
        let item = find_by_id(&doc.root, "item").unwrap();
        let canonical = if name.contains("-2") { "-2 heading" } else { "2 heading" };
        assert_eq!(item.style.layout.grid_row_start_name, canonical);
        assert_eq!(item.style.layout.grid_column_start_name, canonical);
        assert_eq!(item.style.layout.grid_row_end, 0);
        assert_eq!(item.style.layout.grid_column_end, 0);
        assert!(item.style.layout.grid_row_end_name.is_empty());
        assert!(item.style.layout.grid_column_end_name.is_empty());
        let rect = item.layout.border_rect;
        assert!(
            (rect.x - offset).abs() < 0.1
                && (rect.y - offset).abs() < 0.1
                && (rect.w - size).abs() < 0.1
                && (rect.h - size).abs() < 0.1,
            "{name}: {rect:?}"
        );
    }
}

#[test]
fn nested_grid_measurement_reuses_unchanged_child_layout() {
    let mut html = String::from(
        "<style>*{margin:0;padding:0}.nest{display:grid;grid-template-columns:1fr;grid-template-rows:1fr;width:400px}</style>",
    );
    for _ in 0..8 {
        html.push_str("<div class=nest>");
    }
    html.push_str("<div id=leaf style='height:24px'></div>");
    for _ in 0..8 {
        html.push_str("</div>");
    }

    crate::layout::perf::enable();
    let doc = parse_and_layout(&html, 500.0);
    let calls = crate::layout::perf::counters().layout_calls;
    crate::layout::perf::disable();
    assert_eq!(
        find_by_id(&doc.root, "leaf").unwrap().layout.border_rect.h,
        24.0
    );
    assert!(calls < 180, "nested grid layout calls grew to {calls}");
}

#[test]
fn grid_percentage_height_descendant_relayouts_with_final_cell_height() {
    let doc = parse_and_layout(
        "<style>*{margin:0;padding:0}#grid{display:grid;grid-template-columns:1fr;grid-template-rows:40px;width:100px}#item{display:grid}#leaf{height:100%}</style><div id=grid><div id=item><div id=leaf></div></div></div>",
        200.0,
    );
    let leaf = find_by_id(&doc.root, "leaf").unwrap();
    assert!((leaf.layout.border_rect.h - 40.0).abs() < 0.1, "{leaf:?}");
}

#[test]
fn nested_relative_grids_reuse_measurements_below_fixed_percentage_boxes() {
    let mut html = String::from(
        "<style>*{margin:0;padding:0}.nest{position:relative;left:2px;top:3px;display:grid;grid-template-columns:1fr;grid-template-rows:1fr;width:400px}#icon{height:24px}#leaf{height:100%}</style>",
    );
    for _ in 0..8 {
        html.push_str("<div class=nest>");
    }
    html.push_str("<div id=icon><div id=leaf></div></div>");
    for _ in 0..8 {
        html.push_str("</div>");
    }
    let mut doc = parse(&html);
    let mut engine = LayoutEngine::new();
    for _ in 0..3 {
        crate::dom::mark_layout_dirty(&mut doc.root);
        crate::layout::perf::enable();
        engine.layout(&mut doc, 500.0);
        let calls = crate::layout::perf::counters().layout_calls;
        crate::layout::perf::disable();
        let leaf = find_by_id(&doc.root, "leaf").unwrap().layout.border_rect;
        assert!(
            (leaf.x - 16.0).abs() < 0.1 && (leaf.y - 24.0).abs() < 0.1,
            "offsets accumulated: {leaf:?}"
        );
        assert!(
            (leaf.h - 24.0).abs() < 0.1,
            "fixed percentage basis changed: {leaf:?}"
        );
        assert!(
            calls < 180,
            "nested relative grid layout calls grew to {calls}"
        );
    }
}

#[test]
fn relative_grid_percentage_item_still_uses_final_stretched_height() {
    let doc = parse_and_layout(
        "<style>*{margin:0;padding:0}#grid{display:grid;width:100px;grid-template-columns:1fr;grid-template-rows:40px}#item{position:relative;left:3px;top:5px;display:grid}#leaf{height:100%}</style><div id=grid><div id=item><div id=leaf></div></div></div>",
        200.0,
    );
    let leaf = find_by_id(&doc.root, "leaf").unwrap().layout.border_rect;
    assert!(
        (leaf.h - 40.0).abs() < 0.1 && (leaf.x - 3.0).abs() < 0.1 && (leaf.y - 5.0).abs() < 0.1,
        "{leaf:?}"
    );
}

#[test]
fn nested_auto_grids_do_not_remeasure_percentages_in_auto_block_descendants() {
    let mut html = String::from(
        "<style>*{margin:0;padding:0}.nest{display:grid;grid-template-columns:1fr;grid-template-rows:1fr;width:400px}#leaf{height:50%}</style>",
    );
    for _ in 0..8 {
        html.push_str("<div class=nest>");
    }
    html.push_str("<div><div id=leaf><div style='height:24px'></div></div></div>");
    for _ in 0..8 {
        html.push_str("</div>");
    }
    crate::layout::perf::enable();
    let doc = parse_and_layout(&html, 500.0);
    let calls = crate::layout::perf::counters().layout_calls;
    crate::layout::perf::disable();
    let leaf = find_by_id(&doc.root, "leaf").unwrap().layout.border_rect;
    // css-grid-1 §11 note: the innermost item is stretched to its 24px row,
    // which makes its height definite, so `#leaf`'s 50% resolves to 12px
    // (Chrome 154 agrees). Only that item is laid out again.
    assert!(
        (leaf.h - 12.0).abs() < 0.1,
        "stretched containing block percentage: {leaf:?}"
    );
    assert!(
        calls < 180,
        "irrelevant percentage descendant caused {calls} layouts"
    );
}

#[test]
fn auto_width_grid_respects_max_width_and_centers_tracks() {
    for direction in ["ltr", "rtl"] {
        let doc = parse_and_layout(
            &format!(
                "<style>*{{margin:0;padding:0;box-sizing:border-box}}\
             #grid{{display:grid;direction:{direction};max-width:600px;\
             margin:0 auto;padding:0 20px;column-gap:20px;grid-template-columns:1fr 1fr}}\
             #grid>div{{height:30px}}</style>\
             <div id='grid'><div id='first'></div><div id='second'></div></div>"
            ),
            1000.0,
        );
        let grid = find_by_id(&doc.root, "grid").unwrap().layout.border_rect;
        let first = find_by_id(&doc.root, "first").unwrap().layout.border_rect;
        let second = find_by_id(&doc.root, "second").unwrap().layout.border_rect;
        assert!((grid.w - 600.0).abs() < 0.1, "{direction}: {grid:?}");
        assert!((grid.x - 200.0).abs() < 0.1, "{direction}: {grid:?}");
        assert!((first.w - 270.0).abs() < 0.1, "{direction}: {first:?}");
        assert!((second.w - 270.0).abs() < 0.1, "{direction}: {second:?}");
        let expected_first = if direction == "rtl" { 510.0 } else { 220.0 };
        assert!(
            (first.x - expected_first).abs() < 0.1,
            "{direction}: {first:?}"
        );
    }
}

pub fn find_by_id<'a>(node: &'a WebCore, id: &str) -> Option<&'a WebCore> {
    find_box(node, &|b| {
        b.attributes.get("id").map(|s| s == id).unwrap_or(false)
    })
}

fn find_by_id_mut<'a>(node: &'a mut WebCore, id: &str) -> Option<&'a mut WebCore> {
    if node.attributes.get("id").map(|s| s == id).unwrap_or(false) {
        return Some(node);
    }
    for child in &mut node.children {
        if let Some(found) = find_by_id_mut(child, id) {
            return Some(found);
        }
    }
    None
}

#[test]
fn test_grid_auto_tracks() {
    let html = r#"
        <div style="display: grid; grid-template-columns: auto auto; width: 400px; font-size: 16px;">
            <div id="c1" style="background: red;">Longer Text Content</div>
            <div id="c2" style="background: blue;">Short</div>
        </div>
    "#;
    let doc = parse_and_layout(html, 400.0);
    let c1 = find_by_id(&doc.root, "c1").unwrap();
    let c2 = find_by_id(&doc.root, "c2").unwrap();

    // With auto auto, items should take their content width.
    // "Longer Text Content" is ~19 chars. "Short" is 5 chars.
    // In current buggy implementation, they might get 200px each (equal share).
    assert!(c1.layout.border_rect.w > c2.layout.border_rect.w);
}

#[test]
fn later_fixed_column_item_does_not_precede_auto_item_in_row_flow() {
    let doc = parse_and_layout(
        "<div style='display:grid;grid-template-columns:200px 100px;width:300px'>\
           <div id='first' style='height:100px'></div>\
           <aside id='aside' style='grid-column:2;grid-row:1 / span 2'></aside>\
           <div id='later' style='grid-column:1;height:50px'></div>\
         </div>",
        400.0,
    );
    let first = find_by_id(&doc.root, "first").unwrap().layout.border_rect;
    let aside = find_by_id(&doc.root, "aside").unwrap().layout.border_rect;
    let later = find_by_id(&doc.root, "later").unwrap().layout.border_rect;
    assert_eq!(first.y, aside.y);
    assert!(
        later.y >= first.bottom(),
        "later item must follow first row: {later:?}"
    );
}

#[test]
fn auto_track_respects_grid_item_min_width_zero() {
    let doc = parse_and_layout(
        "<div id='grid' style='display:grid;width:200px'>\
           <div id='item' style='min-width:0'>SuperLongUnbreakableTextThatExceedsTheGridTrack</div>\
         </div>",
        400.0,
    );
    let grid = find_by_id(&doc.root, "grid").unwrap();
    let item = find_by_id(&doc.root, "item").unwrap();
    assert!((grid.layout.border_rect.w - 200.0).abs() < 1.0);
    assert!(
        (item.layout.border_rect.w - 200.0).abs() < 1.0,
        "{:?}",
        item.layout.border_rect
    );
}

#[test]
fn two_part_grid_area_places_items_on_the_same_row() {
    let doc = parse_and_layout(
        "<div style='display:grid;grid-template-columns:128px;width:128px'>\
           <div id='first' style='grid-area:1 / -1;width:128px;height:128px'></div>\
           <div id='second' style='grid-area:1 / -1;width:128px;height:128px'></div>\
         </div>",
        400.0,
    );
    let first = find_by_id(&doc.root, "first").unwrap();
    let second = find_by_id(&doc.root, "second").unwrap();
    assert!((first.layout.border_rect.y - second.layout.border_rect.y).abs() < 1.0);
    assert!((first.layout.border_rect.x - second.layout.border_rect.x).abs() < 1.0);
}

/// `grid-area: 1 / -1` puts both items at column line -1 (line 2), in an
/// implicit `auto` column after the explicit 128px one, so the fit-content
/// grid is 256px wide (Chrome 154: width 256 at x 130). It used to measure
/// 128px when the intrinsic pass fell back to block-like measurement.
#[test]
fn fit_content_grid_container_shrinks_to_its_track() {
    let doc = parse_and_layout(
        "<div style='width:500px;display:flex;flex-direction:column;align-items:center'>\
           <div id='grid' style='display:grid;width:fit-content;grid-template-columns:128px'>\
             <div style='grid-area:1 / -1;width:128px;height:128px'></div>\
             <div style='grid-area:1 / -1;width:128px;height:128px'></div>\
           </div></div>",
        600.0,
    );
    let grid = find_by_id(&doc.root, "grid").unwrap();
    assert!(
        (grid.layout.border_rect.w - 256.0).abs() < 1.0,
        "{:?}",
        grid.layout.border_rect
    );
    assert!(
        (grid.layout.border_rect.x - 130.0).abs() < 1.0,
        "{:?}",
        grid.layout.border_rect
    );
}

#[test]
fn block_level_flex_container_auto_margins_center_max_width() {
    let doc = parse_and_layout(
        "<div id='outer' style='width:1280px'>\
           <div id='inner' style='display:flex;max-width:1128px;margin-inline:auto;height:52px'></div>\
         </div>",
        1280.0,
    );
    let outer = find_by_id(&doc.root, "outer").unwrap();
    let inner = find_by_id(&doc.root, "inner").unwrap();
    assert!((inner.layout.border_rect.w - 1128.0).abs() < 1.0);
    assert!((inner.layout.border_rect.x - outer.layout.content_rect.x - 76.0).abs() < 1.0);
}

#[test]
fn stretched_nested_grid_relayouts_its_children_at_final_width() {
    let doc = parse_and_layout(
        "<style>*{margin:0;padding:0}</style>\
         <div style='display:grid;width:216px'>\
           <div id='inner' style='display:grid'>\
             <div id='cover' style='grid-area:1 / -1;display:grid;height:56px;min-width:0'></div>\
             <div style='grid-area:1 / -1;display:grid;width:fit-content;margin:32px 0 0 16px'>\
               <div style='width:80px;height:80px'></div>\
             </div>\
           </div>\
         </div>",
        400.0,
    );
    let inner = find_by_id(&doc.root, "inner").unwrap();
    let cover = find_by_id(&doc.root, "cover").unwrap();
    assert!((inner.layout.border_rect.w - 216.0).abs() < 1.0);
    assert!(
        (cover.layout.border_rect.w - 216.0).abs() < 1.0,
        "{:?}",
        cover.layout.border_rect
    );
}

#[test]
fn percentage_height_grid_item_uses_final_row_height() {
    let doc = parse_and_layout(
        "<style>*{margin:0;padding:0}</style>\
         <div style='display:grid;width:216px;height:56px'>\
           <div id='cover' style='height:100%;background:#edf3f8'></div>\
         </div>",
        400.0,
    );
    let cover = find_by_id(&doc.root, "cover").unwrap();
    assert!(
        (cover.layout.border_rect.h - 56.0).abs() < 1.0,
        "{:?}",
        cover.layout.border_rect
    );
}

#[test]
fn justify_self_end_auto_width_grid_item_uses_content_width() {
    let doc = parse_and_layout(
        "<style>
          #grid { display:grid; grid-template-columns:1fr 1fr 1fr; width:600px; }
          #right { grid-column:3; justify-self:end; }
          #right ul { display:flex; margin:0; padding:0; list-style:none; }
        </style>
        <div id=grid><div id=right><ul><li>Europe</li><li>Pro</li></ul></div></div>",
        600.0,
    );
    let grid = find_by_id(&doc.root, "grid").unwrap();
    let right = find_by_id(&doc.root, "right").unwrap();
    assert!(right.layout.border_rect.w < 200.0);
    assert!((right.layout.border_rect.right() - grid.layout.content_rect.right()).abs() < 1.0);
}

#[test]
fn unresolved_var_in_calc_resets_winning_width_to_initial() {
    let html = r#"
        <style>#box { width: 120px; }</style>
        <div id="box" style="width: calc(100% / (2 + var(--missing)) - 8px); height: 10px"></div>
    "#;
    let doc = parse_and_layout(html, 800.0);
    let b = find_by_id(&doc.root, "box").unwrap();

    // Invalid at computed-value time uses the initial value, not an earlier cascade winner.
    assert!(b.style.box_.width.is_auto());
    assert!((b.layout.border_rect.w - 784.0).abs() < 0.1);
}

#[test]
fn grid_display_contents_flex_items_stretch_to_track_width() {
    let html = r#"
        <style>
          .grid { display: grid; grid-template-columns: 1fr 1fr; gap: 16px; width: 768px; }
          .wrap { display: contents; }
          h3 { display: flex; min-width: 0; margin: 0; font: 16px/24px sans-serif; }
        </style>
        <div class="grid">
          <div class="wrap">
            <h3 id="title"><a>IntroducingTheMDNMCPServerWithoutConvenientBreakpoints</a></h3>
          </div>
          <div class="wrap">
            <h3 id="title2"><a>UnderTheHoodOfMDNsNewFrontendWithoutConvenientBreakpoints</a></h3>
          </div>
        </div>
    "#;
    let doc = parse_and_layout(html, 900.0);
    let first = find_by_id(&doc.root, "title").unwrap();
    let second = find_by_id(&doc.root, "title2").unwrap();
    let expected_track = (768.0 - 16.0) / 2.0;

    assert!(
        (first.layout.border_rect.w - expected_track).abs() < 1.0,
        "first flex grid item should stretch to one track, got {:?}",
        first.layout.border_rect
    );
    assert!(
        (second.layout.border_rect.w - expected_track).abs() < 1.0,
        "second flex grid item should stretch to one track, got {:?}",
        second.layout.border_rect
    );
}

#[test]
fn grid_spanning_item_prefers_flexible_track_over_max_content_track() {
    let html = r#"
        <style>
          .card {
            display: grid;
            grid-template-areas:
              "source date"
              "title title"
              "summary summary";
            grid-template-columns: 1fr max-content;
            width: 342px;
            font: 16px/24px sans-serif;
          }
          #source { grid-area: source; }
          #date { grid-area: date; }
          #title { grid-area: title; display: flex; margin: 0; }
          #summary { grid-area: summary; margin: 0; }
        </style>
        <article class="card">
          <a id="source">MDN</a>
          <time id="date">3 months ago</time>
          <h3 id="title"><a>Introducing the MDN MCP server for every editor</a></h3>
          <p id="summary">A summary with enough text to wrap inside the card instead of widening it.</p>
        </article>
    "#;
    let doc = parse_and_layout(html, 900.0);
    let card = find_box(&doc.root, &|b: &WebCore| {
        b.attributes
            .get("class")
            .map(|c| c.split_whitespace().any(|w| w == "card"))
            .unwrap_or(false)
    })
    .unwrap();
    let title = find_by_id(&doc.root, "title").unwrap();
    let date = find_by_id(&doc.root, "date").unwrap();

    assert!(
        title.layout.border_rect.w <= card.layout.content_rect.w + 1.0,
        "spanning title must stay inside the card, title={:?} card={:?}",
        title.layout.border_rect,
        card.layout.content_rect
    );
    assert!(
        date.layout.border_rect.w < 160.0,
        "max-content date column should size to the date, not absorb title width: {:?}",
        date.layout.border_rect
    );
}

#[test]
fn column_flow_without_explicit_rows_places_items_across_one_row() {
    let doc = parse_and_layout(
        r#"<style>
          .channels { display:grid; grid-auto-flow:column; grid-auto-columns:200px; width:400px; overflow-x:auto }
          .channels > div { height:56px }
        </style>
        <div class="channels" id="channels"><div id="a"></div><div id="b"></div><div id="c"></div></div>"#,
        800.0,
    );
    let a = find_by_id(&doc.root, "a").unwrap().layout.border_rect;
    let b = find_by_id(&doc.root, "b").unwrap().layout.border_rect;
    let c = find_by_id(&doc.root, "c").unwrap().layout.border_rect;
    assert!((a.y - b.y).abs() < 1.0 && (b.y - c.y).abs() < 1.0);
    assert!((b.x - a.x - 200.0).abs() < 1.0);
    assert!((c.x - b.x - 200.0).abs() < 1.0);
    assert!(
        (find_by_id(&doc.root, "channels")
            .unwrap()
            .layout
            .border_rect
            .h
            - 56.0)
            .abs()
            < 1.0
    );
}

#[test]
fn grid_column_flow_auto_columns_with_vars_constrains_absolute_ratio_images() {
    let html = r#"
        <style>
          .carousel {
            --peek: 0;
            --gap: 16px;
            display: grid;
            grid-auto-flow: column;
            grid-template-rows: 1fr;
            grid-auto-columns: calc(100% / (2 + var(--peek)) - var(--gap));
            gap: var(--gap);
            width: 1000px;
          }
          .card { position: relative; display: block; }
          .ph { position: relative; display: block; padding-bottom: 50%; background: #ddd; }
          .ph img { position: absolute; inset: 0; width: 100%; height: 100%; }
        </style>
        <ul class="carousel">
          <li id="a" class="card"><span class="ph"><img id="img-a"></span></li>
          <li id="b" class="card"><span class="ph"><img id="img-b"></span></li>
          <li id="c" class="card"><span class="ph"><img id="img-c"></span></li>
        </ul>
    "#;
    let doc = parse_and_layout(html, 1200.0);
    let a = find_by_id(&doc.root, "a").unwrap();
    let img = find_by_id(&doc.root, "img-a").unwrap();

    assert!(
        (a.layout.border_rect.w - 484.0).abs() < 1.0,
        "grid-auto-columns should resolve against the carousel width, got {}",
        a.layout.border_rect.w
    );
    assert!(
        (img.layout.border_rect.w - a.layout.border_rect.w).abs() < 1.0,
        "absolute image should resolve percentage width against the card, got image {} card {}",
        img.layout.border_rect.w,
        a.layout.border_rect.w
    );
    assert!(
        img.layout.border_rect.h < 300.0,
        "ratio image should not expand to viewport-sized height, got {}",
        img.layout.border_rect.h
    );
}

#[test]
fn test_grid_item_stretch_background() {
    let html = r#"
        <div style="display: grid; grid-template-columns: 100px 100px; width: 200px; font-size: 16px;">
            <div id="c1" style="background: red; display: inline-block;">Small</div>
            <div id="c2" style="background: blue;">Block</div>
        </div>
    "#;
    let doc = parse_and_layout(html, 200.0);
    let c1 = find_by_id(&doc.root, "c1").unwrap();
    let c2 = find_by_id(&doc.root, "c2").unwrap();

    // Default justify-self is stretch.
    // c1 is inline-block, so it might shrink to fit if not forced to stretch.
    // c2 is block, so it should stretch naturally.
    assert_eq!(c1.layout.border_rect.w, 100.0);
    assert_eq!(c2.layout.border_rect.w, 100.0);
}

#[test]
fn test_grid_fr_with_auto() {
    let html = r#"
        <div style="display: grid; grid-template-columns: auto 1fr; width: 400px; gap: 0;">
            <div id="c1" style="width: 100px;">Fixed</div>
            <div id="c2">Flexible</div>
        </div>
    "#;
    let doc = parse_and_layout(html, 400.0);
    let c1 = find_by_id(&doc.root, "c1").unwrap();
    let c2 = find_by_id(&doc.root, "c2").unwrap();

    // c1 should be 100px, c2 should be 300px.
    // In current buggy implementation, if there is an 'fr', 'auto' gets 0.
    assert_eq!(c1.layout.border_rect.w, 100.0);
    assert_eq!(c2.layout.border_rect.w, 300.0);
}

#[test]
fn grid_gap_single_length_shorthand_applies_to_columns() {
    let html = r#"
        <style>
            body { margin: 0; }
            .g {
                display: grid;
                grid-template-columns: repeat(4, 1fr);
                gap: 16px;
                width: 1008px;
            }
            .g > div { height: 20px; }
        </style>
        <div class="g">
            <div id="a"></div>
            <div id="b"></div>
            <div id="c"></div>
            <div id="d"></div>
        </div>
    "#;
    let doc = parse_and_layout(html, 1200.0);
    let a = find_by_id(&doc.root, "a").unwrap();
    let b = find_by_id(&doc.root, "b").unwrap();
    let c = find_by_id(&doc.root, "c").unwrap();
    let d = find_by_id(&doc.root, "d").unwrap();

    assert!(
        (a.layout.border_rect.w - 240.0).abs() < 0.5,
        "four 1fr tracks in 1008px with three 16px gaps should be 240px, got {}",
        a.layout.border_rect.w
    );
    assert!((b.layout.border_rect.x - 256.0).abs() < 0.5);
    assert!((c.layout.border_rect.x - 512.0).abs() < 0.5);
    assert!((d.layout.border_rect.x - 768.0).abs() < 0.5);
}

#[test]
fn grid_gap_legacy_alias_applies_to_grid_tracks() {
    let html = r#"
        <style>
            body { margin: 0; }
            .g {
                display: grid;
                grid-template-columns: repeat(4, 1fr);
                grid-gap: 1rem;
                width: 1008px;
            }
            .g > div { height: 20px; }
        </style>
        <div class="g">
            <div id="a"></div>
            <div id="b"></div>
            <div id="c"></div>
            <div id="d"></div>
        </div>
    "#;
    let doc = parse_and_layout(html, 1200.0);
    let a = find_by_id(&doc.root, "a").unwrap();
    let b = find_by_id(&doc.root, "b").unwrap();
    let c = find_by_id(&doc.root, "c").unwrap();
    let d = find_by_id(&doc.root, "d").unwrap();

    assert!((a.layout.border_rect.w - 240.0).abs() < 0.5);
    assert!((b.layout.border_rect.x - 256.0).abs() < 0.5);
    assert!((c.layout.border_rect.x - 512.0).abs() < 0.5);
    assert!((d.layout.border_rect.x - 768.0).abs() < 0.5);
}

#[test]
fn grid_minmax_zero_fr_keeps_block_container_width() {
    let html = r#"
        <style>
            body { margin: 0; }
            .wrap {
                box-sizing: border-box;
                width: 1248px;
            }
            .grid {
                display: grid;
                grid-gap: 16px;
                grid-template-columns: minmax(0, 1fr) 18.75rem;
            }
            .main {
                max-width: 50rem;
                height: 20px;
            }
            .side {
                height: 20px;
            }
        </style>
        <div class="wrap">
            <div id="grid" class="grid">
                <main id="main" class="main"></main>
                <aside id="side" class="side"></aside>
            </div>
        </div>
    "#;
    let doc = parse_and_layout(html, 1366.0);
    let grid = find_by_id(&doc.root, "grid").unwrap();
    let main = find_by_id(&doc.root, "main").unwrap();
    let side = find_by_id(&doc.root, "side").unwrap();

    assert!(
        (grid.layout.content_rect.w - 1248.0).abs() < 0.5,
        "block-level grid with auto width should fill its containing block, got {}",
        grid.layout.content_rect.w
    );
    assert!(
        main.layout.border_rect.w > 700.0,
        "minmax(0,1fr) track should not collapse, got {}",
        main.layout.border_rect.w
    );
    assert!(
        (side.layout.border_rect.w - 300.0).abs() < 0.5,
        "18.75rem sidebar should resolve to 300px, got {}",
        side.layout.border_rect.w
    );
}

#[test]
fn grid_auto_track_percentage_image_does_not_expand_page_to_natural_width() {
    let html = r#"
        <style>
            body { margin: 0; }
            #root { display: grid; width: 1366px; }
            #main { display: grid; width: 100%; }
            img { display: block; width: 100%; height: auto; }
        </style>
        <div id="root">
            <main id="main">
                <img id="hero" width="3456" height="2158">
            </main>
        </div>
    "#;
    let doc = parse_and_layout(html, 1366.0);
    let root = find_by_id(&doc.root, "root").unwrap();
    let main = find_by_id(&doc.root, "main").unwrap();
    let hero = find_by_id(&doc.root, "hero").unwrap();

    assert!(
        (root.layout.content_rect.w - 1366.0).abs() < 0.5,
        "auto grid track should stay at available width, got {}",
        root.layout.content_rect.w
    );
    assert!(
        (main.layout.content_rect.w - 1366.0).abs() < 0.5,
        "width:100% grid item should resolve against the grid, got {}",
        main.layout.content_rect.w
    );
    assert!(
        (hero.layout.content_rect.w - 1366.0).abs() < 0.5,
        "width:100% image should not contribute natural width to the page, got {}",
        hero.layout.content_rect.w
    );
}

#[test]
fn grid_minmax_auto_tracks_measure_percent_sized_item_from_its_content() {
    let doc = parse_and_layout(
        r#"<style>
            * { box-sizing: border-box; margin: 0; padding: 0; }
            #grid { display: grid; width: 985px;
                grid-template-columns: minmax(520px, auto) minmax(355px, auto); }
            #media { width: 100%; }
            #media img { display: block; width: 100%; height: auto; }
            #info { margin-left: 24px; }
            #title { font-size: 44.6px; font-weight: 900; word-break: break-word; }
        </style>
        <div id="grid">
            <div id="media"><img width="520" height="293"></div>
            <div id="info"><h2 id="title">Judge orders Trump admin must restore White House access to banned media outlets</h2></div>
        </div>"#,
        1366.0,
    );
    let media = find_by_id(&doc.root, "media").unwrap();
    let info = find_by_id(&doc.root, "info").unwrap();
    assert!(
        (media.layout.border_rect.w - 520.0).abs() < 1.0,
        "media track should use 520px intrinsic image width, got {}",
        media.layout.border_rect.w
    );
    assert!(
        (info.layout.margin_rect.w - 465.0).abs() < 1.0,
        "info track should take remaining 465px, got {}",
        info.layout.margin_rect.w
    );
}

#[test]
fn media_grid_minmax_rem_track_keeps_block_container_width() {
    let html = r#"
        <style>
            body { margin: 0; }
            .wrap {
                box-sizing: border-box;
                margin: 0 auto;
                max-width: 80rem;
                padding: 0 16px;
            }
            @media (min-width: 56.25rem) {
                .grid {
                    display: grid;
                    grid-gap: 16px;
                    grid-template-columns: minmax(0, 1fr) 18.75rem;
                }
            }
            .main { max-width: 50rem; height: 20px; }
            .side { height: 20px; }
        </style>
        <div class="wrap">
            <div id="grid" class="grid">
                <main id="main" class="main"></main>
                <aside id="side" class="side"></aside>
            </div>
        </div>
    "#;
    let doc = parse_and_layout(html, 1366.0);
    let grid = find_by_id(&doc.root, "grid").unwrap();
    let main = find_by_id(&doc.root, "main").unwrap();
    let side = find_by_id(&doc.root, "side").unwrap();

    assert!(
        (grid.layout.content_rect.w - 1248.0).abs() < 0.5,
        "media-matched block grid should fill wrapper content width, got {}",
        grid.layout.content_rect.w
    );
    assert!(
        main.layout.border_rect.w > 700.0,
        "media minmax(0,1fr) track should not collapse, got {}",
        main.layout.border_rect.w
    );
    assert!(
        (side.layout.border_rect.w - 300.0).abs() < 0.5,
        "media 18.75rem sidebar should resolve to 300px, got {}",
        side.layout.border_rect.w
    );
}

#[test]
fn rtl_grid_auto_placement_uses_inline_start_order_and_column_gaps() {
    let html = r#"
        <style>
            body { margin: 0; }
            .g {
                direction: rtl;
                display: grid;
                grid-template-columns: repeat(4, 1fr);
                column-gap: 16px;
                width: 1008px;
            }
            .g > div { height: 20px; }
        </style>
        <div class="g">
            <div id="a"></div>
            <div id="b"></div>
            <div id="c"></div>
            <div id="d"></div>
        </div>
    "#;
    let doc = parse_and_layout(html, 1200.0);
    let a = find_by_id(&doc.root, "a").unwrap();
    let b = find_by_id(&doc.root, "b").unwrap();
    let c = find_by_id(&doc.root, "c").unwrap();
    let d = find_by_id(&doc.root, "d").unwrap();

    assert!((a.layout.border_rect.w - 240.0).abs() < 0.5);
    assert!((a.layout.border_rect.x - 768.0).abs() < 0.5);
    assert!((b.layout.border_rect.x - 512.0).abs() < 0.5);
    assert!((c.layout.border_rect.x - 256.0).abs() < 0.5);
    assert!((d.layout.border_rect.x - 0.0).abs() < 0.5);
}

// ── Subgrid tests ─────────────────────────────────────────────────────────────

#[test]
fn subgrid_columns_parsed() {
    use crate::css::parse_track_list;
    let mut dummy = Vec::new();
    let tracks = parse_track_list("subgrid", &mut dummy);
    assert_eq!(tracks.len(), 1);
    assert!(
        tracks[0].is_subgrid(),
        "subgrid keyword should produce a Subgrid sentinel"
    );
}

#[test]
fn subgrid_columns_flag_set_in_style() {
    let doc = parse_and_layout(
        r#"<html><body>
          <div style="display:grid; grid-template-columns: 100px 200px; width:400px">
            <div id="sub" style="display:grid; grid-template-columns:subgrid; grid-column:1/3">
              <div id="a">A</div>
              <div id="b">B</div>
            </div>
          </div>
        </body></html>"#,
        400.0,
    );
    let sub = find_by_id(&doc.root, "sub").expect("sub");
    assert!(
        sub.style.layout.subgrid_columns,
        "subgrid_columns flag must be set"
    );
    assert!(!sub.style.layout.subgrid_rows, "subgrid_rows must not be set");
}

#[test]
fn grid_repeat_count_can_come_from_same_rule_custom_property() {
    let doc = parse_and_layout(
        r#"<html><body style="margin:0">
          <style>
            .grid {
              --cols: 12;
              display: grid;
              grid-template-columns: repeat(var(--cols), 1fr);
              column-gap: 24px;
              width: 888px;
            }
            .hero {
              display: grid;
              grid-template-columns: subgrid;
              grid-column: 1 / -1;
            }
            .lead { grid-column: 1 / 9; height: 20px; }
            .rail { grid-column: 9 / 13; height: 20px; }
          </style>
          <section class="grid">
            <div id="hero" class="hero">
              <div id="lead" class="lead"></div>
              <div id="rail" class="rail"></div>
            </div>
          </section>
        </body></html>"#,
        1000.0,
    );

    let hero = find_by_id(&doc.root, "hero").expect("hero");
    let lead = find_by_id(&doc.root, "lead").expect("lead");
    let rail = find_by_id(&doc.root, "rail").expect("rail");

    assert!(
        (hero.layout.content_rect.w - 888.0).abs() < 0.5,
        "subgrid item should inherit the 12-column parent width, got {}",
        hero.layout.content_rect.w
    );
    assert!(
        (lead.layout.content_rect.w - 584.0).abs() < 0.5,
        "lead spans 8 tracks plus 7 gaps: got {}",
        lead.layout.content_rect.w
    );
    assert!(
        (rail.layout.content_rect.x - 608.0).abs() < 0.5,
        "rail should start after 8 tracks plus 8 gaps: got x={}",
        rail.layout.content_rect.x
    );
}

#[test]
fn grid_named_lines_can_come_from_custom_property_track_list() {
    let doc = parse_and_layout(
        r#"<html><body style="margin:0">
          <style>
            :root {
              --page-grid: [full-start] minmax(16px, 1fr)
                           [content-start] minmax(0, 768px)
                           [content-end] minmax(16px, 1fr)
                           [full-end];
            }
            .page {
              display: grid;
              grid-template-columns: var(--page-grid);
              width: 1366px;
            }
            #content { grid-column: content; height: 10px; }
            #full { grid-column: full; height: 10px; }
          </style>
          <main class="page">
            <section id="content"></section>
            <section id="full"></section>
          </main>
        </body></html>"#,
        1366.0,
    );

    let content = find_by_id(&doc.root, "content").expect("content");
    let full = find_by_id(&doc.root, "full").expect("full");

    assert!(
        (content.layout.content_rect.x - 299.0).abs() < 1.0,
        "named content track should start after the flexible side rail, got x={}",
        content.layout.content_rect.x
    );
    assert!(
        (content.layout.content_rect.w - 768.0).abs() < 1.0,
        "named content track should keep its max width, got {}",
        content.layout.content_rect.w
    );
    assert!(
        (full.layout.content_rect.x - 0.0).abs() < 1.0
            && (full.layout.content_rect.w - 1366.0).abs() < 1.0,
        "named full span should cover the full grid, got x={} w={}",
        full.layout.content_rect.x,
        full.layout.content_rect.w
    );
}

#[test]
fn grid_named_area_shorthand_spans_brave_style_layout_tracks() {
    let doc = parse_and_layout(
        r#"<html><body style="margin:0">
          <style>
            .layout {
              display: grid;
              grid-template-columns:
                minmax(0, calc((100% - calc(1280px + (2rem * 2))) / 2))
                [main-content-start]
                minmax(0, 1fr)
                [article-start]
                minmax(0, 45.7375rem)
                [article-end]
                minmax(0, 1fr)
                [main-content-end]
                minmax(0, calc((100% - calc(1280px + (2rem * 2))) / 2));
              column-gap: 2rem;
              width: 100%;
            }
            .layout > * { grid-column: main-content; height: 10px; }
          </style>
          <main class="layout"><section id="hero"></section></main>
        </body></html>"#,
        1366.0,
    );

    let hero = find_by_id(&doc.root, "hero").expect("hero");
    assert!(
        (hero.layout.content_rect.x - 43.0).abs() < 2.0,
        "main-content should start after the outer rail and gap, got x={}",
        hero.layout.content_rect.x
    );
    assert!(
        (hero.layout.content_rect.w - 1280.0).abs() < 2.0,
        "main-content should span the two flexible tracks, center track, and inner gaps, got w={}",
        hero.layout.content_rect.w
    );
}

#[test]
fn grid_named_area_shorthand_survives_multiline_nested_calc_tracks() {
    let doc = parse_and_layout(
        r#"<html><body style="margin:0">
          <style>
            .layout {
              display: grid;
              grid-template-columns: minmax(0, calc((100% - calc(
                1280px + (2rem * 2)
              )) / 2)) [main-content-start] minmax(0,1fr) [article-start]
              minmax(0,45.7375rem) [article-end] minmax(0,1fr)
              [main-content-end] minmax(0, calc((100% - calc(
                1280px + (2rem * 2)
              )) / 2));
              column-gap: 2rem;
              width: 100%;
            }
            .layout > * { grid-column: main-content; height: 10px; }
          </style>
          <main class="layout"><section id="hero"></section></main>
        </body></html>"#,
        1366.0,
    );

    let hero = find_by_id(&doc.root, "hero").expect("hero");
    assert!(
        (hero.layout.content_rect.x - 43.0).abs() < 2.0,
        "main-content should start after the outer rail and gap, got x={}",
        hero.layout.content_rect.x
    );
    assert!(
        (hero.layout.content_rect.w - 1280.0).abs() < 2.0,
        "main-content should span the intended tracks, got w={}",
        hero.layout.content_rect.w
    );
}

#[test]
fn grid_full_span_subgrid_with_fluid_image_does_not_inflate_fr_tracks() {
    let mut doc = parse(
        r#"<html><body style="margin:0">
          <style>
            .grid {
              --cols: 12;
              display: grid;
              grid-template-columns: repeat(var(--cols), 1fr);
              column-gap: 24px;
              width: 888px;
            }
            .hero.yf-1nj5315 {
              --img-aspect-ratio: 16 / 9;
              --img-object-fit: cover;
              --img-width: 100%;
              display: grid;
              grid-template-columns: subgrid;
              grid-column: 1 / -1;
            }
            @media only screen and (min-width: 768px) {
              .lead.yf-1nj5315 { grid-column: 1 / 7; grid-row: 1; }
            }
            @media only screen and (min-width: 1050px) {
              .lead.yf-1nj5315 { grid-column: 1 / 13; }
            }
            @media only screen and (min-width: 1280px) {
              .lead.yf-1nj5315 { grid-column: 1 / 9; }
            }
            .lead-story.yf-mr8u9k {
              display: grid;
              grid-template-columns: 1fr;
              gap: 16px;
            }
            @media only screen and (min-width: 768px) {
              .lead-story.yf-mr8u9k {
                grid-template-columns: 1fr 1fr;
                gap: 24px;
                align-items: start;
              }
            }
            @media only screen and (min-width: 1280px) {
              .lead-story.yf-mr8u9k {
                grid-template-columns: 1fr;
                gap: 24px;
                align-items: unset;
              }
            }
            .story-img-wrapper {
              position: relative;
              height: min-content;
              width: 100%;
            }
            .story-img { display: block; width: var(--img-width, unset); height: auto; }
            img.yf-1ev0m0b {
              aspect-ratio: var(--img-aspect-ratio, unset);
              object-fit: var(--img-object-fit, unset);
            }
            .rail { grid-column: 9 / 13; height: 20px; }
          </style>
          <section id="grid" class="grid">
            <div id="hero" class="hero yf-1nj5315">
              <section id="lead" class="section lead yf-1nj5315">
                <div id="lead-story" class="lead-story yf-mr8u9k">
                  <div id="visual" class="visual">
                    <a id="wrap" class="story-img-wrapper">
                      <img id="pic" class="story-img yf-1ev0m0b" src="" width="1312" height="738">
                    </a>
                  </div>
                </div>
              </section>
              <div id="rail" class="rail"></div>
            </div>
          </section>
        </body></html>"#,
    );
    let pic = find_by_id_mut(&mut doc.root, "pic").expect("pic");
    pic.image_width = 1312;
    pic.image_height = 738;
    pic.image_data_width = 1312;
    pic.image_data_height = 738;
    pic.image_data = Some(std::sync::Arc::new(vec![0xff; 1312 * 738 * 4]));
    LayoutEngine::new().layout(&mut doc, 1280.0);

    let grid = find_by_id(&doc.root, "grid").expect("grid");
    let hero = find_by_id(&doc.root, "hero").expect("hero");
    let lead = find_by_id(&doc.root, "lead").expect("lead");
    let lead_story = find_by_id(&doc.root, "lead-story").expect("lead story");
    let visual = find_by_id(&doc.root, "visual").expect("visual");
    let wrap = find_by_id(&doc.root, "wrap").expect("wrap");
    let pic = find_by_id(&doc.root, "pic").expect("pic");
    let rail = find_by_id(&doc.root, "rail").expect("rail");

    assert!(
        (grid.layout.content_rect.w - 888.0).abs() < 0.5,
        "outer grid should keep its definite width, got {}",
        grid.layout.content_rect.w
    );
    assert!(
        (hero.layout.content_rect.w - 888.0).abs() < 0.5,
        "full-span subgrid should not grow to image natural width, got {}",
        hero.layout.content_rect.w
    );
    assert!(
        (lead.layout.content_rect.w - 584.0).abs() < 0.5,
        "lead should use 8 inherited tracks plus 7 gaps, got {}",
        lead.layout.content_rect.w
    );
    assert!(
        (lead_story.layout.content_rect.w - lead.layout.content_rect.w).abs() < 0.5,
        "inner lead-story grid should stay constrained by the lead column, got {} vs {}",
        lead_story.layout.content_rect.w,
        lead.layout.content_rect.w
    );
    assert!(
        (visual.layout.content_rect.w - lead.layout.content_rect.w).abs() < 0.5,
        "visual grid item should stay constrained by the lead column, got {} vs {}",
        visual.layout.content_rect.w,
        lead.layout.content_rect.w
    );
    assert!(
        (wrap.layout.content_rect.w - lead.layout.content_rect.w).abs() < 0.5,
        "fluid image wrapper should stay constrained by the lead column, got {} vs {}",
        wrap.layout.content_rect.w,
        lead.layout.content_rect.w
    );
    assert!(
        (pic.layout.content_rect.w - lead.layout.content_rect.w).abs() < 0.5,
        "fluid image should resolve against the lead column span, got {} vs {}",
        pic.layout.content_rect.w,
        lead.layout.content_rect.w
    );
    assert!(
        (rail.layout.content_rect.x - 608.0).abs() < 0.5,
        "rail should start in column 9, got x={}",
        rail.layout.content_rect.x
    );
}

#[test]
fn subgrid_children_align_to_parent_tracks() {
    // Parent: 3 columns of 100px each. Subgrid spans all 3 and also has 3 children.
    // Each child should be 100px wide (inheriting parent track sizes).
    let doc = parse_and_layout(
        r#"<html><body style="margin:0">
          <div id="parent" style="display:grid; grid-template-columns:100px 100px 100px;
                                  column-gap:0; width:300px; margin:0">
            <div id="sub" style="display:grid; grid-template-columns:subgrid;
                                  grid-column:1/4; margin:0; padding:0">
              <div id="a" style="margin:0">A</div>
              <div id="b" style="margin:0">B</div>
              <div id="c" style="margin:0">C</div>
            </div>
          </div>
        </body></html>"#,
        400.0,
    );
    let a = find_by_id(&doc.root, "a").expect("a");
    let b = find_by_id(&doc.root, "b").expect("b");
    let c = find_by_id(&doc.root, "c").expect("c");

    assert!(
        (a.layout.border_rect.w - 100.0).abs() < 2.0,
        "subgrid child a width should be 100px, got {}",
        a.layout.border_rect.w
    );
    assert!(
        (b.layout.border_rect.w - 100.0).abs() < 2.0,
        "subgrid child b width should be 100px, got {}",
        b.layout.border_rect.w
    );
    assert!(
        (c.layout.border_rect.w - 100.0).abs() < 2.0,
        "subgrid child c width should be 100px, got {}",
        c.layout.border_rect.w
    );

    // Children should be horizontally sequential
    assert!(
        b.layout.border_rect.x > a.layout.border_rect.x,
        "b should be right of a"
    );
    assert!(
        c.layout.border_rect.x > b.layout.border_rect.x,
        "c should be right of b"
    );
}

#[test]
fn subgrid_children_x_positions_match_parent_tracks() {
    // Parent columns: 50px, 150px, 100px with 0 gap.
    // Subgrid spans columns 1-3, its children should align at x=0, x=50, x=200.
    let doc = parse_and_layout(
        r#"<html><body style="margin:0">
          <div id="parent" style="display:grid; grid-template-columns:50px 150px 100px;
                                  column-gap:0; width:300px; margin:0">
            <div id="sub" style="display:grid; grid-template-columns:subgrid;
                                  grid-column:1/4; margin:0; padding:0">
              <div id="a" style="margin:0">A</div>
              <div id="b" style="margin:0">B</div>
              <div id="c" style="margin:0">C</div>
            </div>
          </div>
        </body></html>"#,
        400.0,
    );
    let a = find_by_id(&doc.root, "a").expect("a");
    let b = find_by_id(&doc.root, "b").expect("b");
    let c = find_by_id(&doc.root, "c").expect("c");

    assert!(
        (a.layout.border_rect.w - 50.0).abs() < 2.0,
        "a width={}",
        a.layout.border_rect.w
    );
    assert!(
        (b.layout.border_rect.w - 150.0).abs() < 2.0,
        "b width={}",
        b.layout.border_rect.w
    );
    assert!(
        (c.layout.border_rect.w - 100.0).abs() < 2.0,
        "c width={}",
        c.layout.border_rect.w
    );
}

#[test]
fn subgrid_rows_flag_set_in_style() {
    let doc = parse_and_layout(
        r#"<html><body>
          <div style="display:grid; grid-template-rows:50px 50px; width:200px">
            <div id="sub" style="display:grid; grid-template-rows:subgrid; grid-row:1/3;
                                  grid-template-columns:1fr">
              <div id="x">X</div>
              <div id="y">Y</div>
            </div>
          </div>
        </body></html>"#,
        400.0,
    );
    let sub = find_by_id(&doc.root, "sub").expect("sub");
    assert!(sub.style.layout.subgrid_rows, "subgrid_rows flag must be set");
}

#[test]
fn subgrid_both_axes() {
    // Subgrid can inherit both column and row tracks simultaneously.
    let doc = parse_and_layout(
        r#"<html><body style="margin:0">
          <div id="parent" style="display:grid;
                                  grid-template-columns:100px 100px;
                                  grid-template-rows:80px 80px;
                                  column-gap:0; row-gap:0; width:200px; margin:0">
            <div id="sub" style="display:grid;
                                  grid-template-columns:subgrid;
                                  grid-template-rows:subgrid;
                                  grid-column:1/3; grid-row:1/3;
                                  margin:0; padding:0">
              <div id="a" style="margin:0">A</div>
              <div id="b" style="margin:0">B</div>
              <div id="c" style="margin:0">C</div>
              <div id="d" style="margin:0">D</div>
            </div>
          </div>
        </body></html>"#,
        400.0,
    );
    let sub = find_by_id(&doc.root, "sub").expect("sub");
    assert!(sub.style.layout.subgrid_columns, "subgrid_columns must be set");
    assert!(sub.style.layout.subgrid_rows, "subgrid_rows must be set");

    let a = find_by_id(&doc.root, "a").expect("a");
    let b = find_by_id(&doc.root, "b").expect("b");
    assert!(
        (a.layout.border_rect.w - 100.0).abs() < 2.0,
        "a width={}",
        a.layout.border_rect.w
    );
    assert!(
        (b.layout.border_rect.w - 100.0).abs() < 2.0,
        "b width={}",
        b.layout.border_rect.w
    );
    // a and b should be in the same row, b to the right of a
    assert!(
        b.layout.border_rect.x > a.layout.border_rect.x,
        "b must be right of a"
    );
    assert!(
        (a.layout.border_rect.y - b.layout.border_rect.y).abs() < 2.0,
        "a and b same row"
    );
}

#[test]
fn subgrid_row_list_pattern() {
    // Classic "table via subgrid" pattern:
    // Parent: 4 fixed columns. Each row is a subgrid spanning all 4.
    let doc = parse_and_layout(
        r#"<html><body style="margin:0">
          <div id="parent" style="display:grid;
                grid-template-columns:48px 200px 100px 80px;
                column-gap:0; width:428px; margin:0">
            <div id="row1" style="display:grid; grid-template-columns:subgrid;
                                  grid-column:1/5; margin:0; padding:0">
              <div id="a">A</div>
              <div id="b">B</div>
              <div id="c">C</div>
              <div id="d">D</div>
            </div>
          </div>
        </body></html>"#,
        800.0,
    );
    let a = find_by_id(&doc.root, "a").expect("a");
    let b = find_by_id(&doc.root, "b").expect("b");
    let c = find_by_id(&doc.root, "c").expect("c");
    let d = find_by_id(&doc.root, "d").expect("d");

    assert!(
        (a.layout.border_rect.w - 48.0).abs() < 2.0,
        "a={}",
        a.layout.border_rect.w
    );
    assert!(
        (b.layout.border_rect.w - 200.0).abs() < 2.0,
        "b={}",
        b.layout.border_rect.w
    );
    assert!(
        (c.layout.border_rect.w - 100.0).abs() < 2.0,
        "c={}",
        c.layout.border_rect.w
    );
    assert!(
        (d.layout.border_rect.w - 80.0).abs() < 2.0,
        "d={}",
        d.layout.border_rect.w
    );

    assert!(
        (a.layout.border_rect.x - 0.0).abs() < 2.0,
        "ax={}",
        a.layout.border_rect.x
    );
    assert!(
        (b.layout.border_rect.x - 48.0).abs() < 2.0,
        "bx={}",
        b.layout.border_rect.x
    );
    assert!(
        (c.layout.border_rect.x - 248.0).abs() < 2.0,
        "cx={}",
        c.layout.border_rect.x
    );
    assert!(
        (d.layout.border_rect.x - 348.0).abs() < 2.0,
        "dx={}",
        d.layout.border_rect.x
    );
}

#[test]
fn subgrid_multi_row_alignment() {
    // Two subgrid rows both using the same 3 parent columns.
    // All cells in column 0 should share the same x=0; column 1 → x=100; column 2 → x=260.
    let doc = parse_and_layout(
        r#"<html><body style="margin:0">
          <div id="parent" style="display:grid;
                grid-template-columns:100px 160px 80px;
                column-gap:0; width:340px; margin:0">
            <div id="r1" style="display:grid; grid-template-columns:subgrid;
                                grid-column:1/4; margin:0; padding:0">
              <div id="r1a">R1A</div><div id="r1b">R1B</div><div id="r1c">R1C</div>
            </div>
            <div id="r2" style="display:grid; grid-template-columns:subgrid;
                                grid-column:1/4; margin:0; padding:0">
              <div id="r2a">R2A</div><div id="r2b">R2B</div><div id="r2c">R2C</div>
            </div>
          </div>
        </body></html>"#,
        800.0,
    );
    let r1a = find_by_id(&doc.root, "r1a").expect("r1a");
    let r1b = find_by_id(&doc.root, "r1b").expect("r1b");
    let r2a = find_by_id(&doc.root, "r2a").expect("r2a");
    let r2b = find_by_id(&doc.root, "r2b").expect("r2b");

    // Both rows' first cells should be at x=0
    assert!(
        (r1a.layout.border_rect.x - 0.0).abs() < 2.0,
        "r1a.x={}",
        r1a.layout.border_rect.x
    );
    assert!(
        (r2a.layout.border_rect.x - 0.0).abs() < 2.0,
        "r2a.x={}",
        r2a.layout.border_rect.x
    );
    // Both rows' second cells should be at x=100
    assert!(
        (r1b.layout.border_rect.x - 100.0).abs() < 2.0,
        "r1b.x={}",
        r1b.layout.border_rect.x
    );
    assert!(
        (r2b.layout.border_rect.x - 100.0).abs() < 2.0,
        "r2b.x={}",
        r2b.layout.border_rect.x
    );
    // Row 2 should be below row 1
    assert!(
        r2a.layout.border_rect.y > r1a.layout.border_rect.y,
        "r2 must be below r1"
    );
}

// ── Placement algorithm regression tests ─────────────────────────────────────

#[test]
fn span_only_column_is_not_explicitly_placed() {
    // `grid-column: span 1` must NOT count as an explicit column placement.
    // Without this fix all items were treated as explicitly placed and stacked
    // on top of each other at (col=0, row=0).
    // Two items with `grid-column: span 1` in a 2-column grid should end up
    // side-by-side (different x positions), not overlapping.
    let doc = parse_and_layout(
        r#"<html><body style="margin:0">
          <div style="display:grid; grid-template-columns:100px 100px;
                      column-gap:0; width:200px; margin:0">
            <div id="a" style="grid-column:span 1">A</div>
            <div id="b" style="grid-column:span 1">B</div>
          </div>
        </body></html>"#,
        800.0,
    );
    let a = find_by_id(&doc.root, "a").expect("a");
    let b = find_by_id(&doc.root, "b").expect("b");
    assert!(
        (a.layout.border_rect.x - 0.0).abs() < 2.0,
        "a.x={}",
        a.layout.border_rect.x
    );
    assert!(
        (b.layout.border_rect.x - 100.0).abs() < 2.0,
        "b.x={}",
        b.layout.border_rect.x
    );
    // Same row
    assert!(
        (a.layout.border_rect.y - b.layout.border_rect.y).abs() < 2.0,
        "must be same row"
    );
}

#[test]
fn span_col_with_four_items_wraps_to_two_rows() {
    // Four items each `grid-column: span 1` in a 2-column grid.
    // Before the fix all four were placed at (0,0) and only the last was visible.
    // After the fix: items 1&2 in row 0, items 3&4 in row 1.
    let doc = parse_and_layout(
        r#"<html><body style="margin:0">
          <div style="display:grid; grid-template-columns:100px 100px;
                      column-gap:0; width:200px; margin:0">
            <div id="a" style="grid-column:span 1; height:50px">A</div>
            <div id="b" style="grid-column:span 1; height:50px">B</div>
            <div id="c" style="grid-column:span 1; height:50px">C</div>
            <div id="d" style="grid-column:span 1; height:50px">D</div>
          </div>
        </body></html>"#,
        800.0,
    );
    let a = find_by_id(&doc.root, "a").expect("a");
    let b = find_by_id(&doc.root, "b").expect("b");
    let c = find_by_id(&doc.root, "c").expect("c");
    let d = find_by_id(&doc.root, "d").expect("d");
    // Row 0: a at x=0, b at x=100
    assert!(
        (a.layout.border_rect.x - 0.0).abs() < 2.0,
        "a.x={}",
        a.layout.border_rect.x
    );
    assert!(
        (b.layout.border_rect.x - 100.0).abs() < 2.0,
        "b.x={}",
        b.layout.border_rect.x
    );
    assert!(
        (a.layout.border_rect.y - b.layout.border_rect.y).abs() < 2.0,
        "a,b same row"
    );
    // Row 1: c at x=0, d at x=100, both below row 0
    assert!(
        (c.layout.border_rect.x - 0.0).abs() < 2.0,
        "c.x={}",
        c.layout.border_rect.x
    );
    assert!(
        (d.layout.border_rect.x - 100.0).abs() < 2.0,
        "d.x={}",
        d.layout.border_rect.x
    );
    assert!(
        c.layout.border_rect.y > a.layout.border_rect.y,
        "c must be below a"
    );
    assert!(
        (c.layout.border_rect.y - d.layout.border_rect.y).abs() < 2.0,
        "c,d same row"
    );
}

#[test]
fn row_locked_auto_column_step2_placement() {
    // CSS Grid spec §8.5 step 2: items with a definite row (`grid-row: 1/2`)
    // but auto column should be locked to that row and auto-placed only in the
    // column axis — creating implicit columns if the explicit ones are full.
    // Two items with `grid-row: 1/2; grid-column: span 1` in a 1-column grid:
    // item 1 → col 1 (explicit), item 2 → col 2 (implicit).
    // Before the fix both were treated as explicitly placed and stacked at (0,0).
    let doc = parse_and_layout(
        r#"<html><body style="margin:0">
          <div style="display:grid; grid-template-columns:100px;
                      column-gap:0; width:300px; margin:0">
            <div id="a" style="grid-row:1/2; grid-column:span 1; height:40px">A</div>
            <div id="b" style="grid-row:1/2; grid-column:span 1; height:40px">B</div>
          </div>
        </body></html>"#,
        800.0,
    );
    let a = find_by_id(&doc.root, "a").expect("a");
    let b = find_by_id(&doc.root, "b").expect("b");
    // Both locked to row 0 → same y
    assert!(
        (a.layout.border_rect.y - b.layout.border_rect.y).abs() < 2.0,
        "both must be in the same row; a.y={} b.y={}",
        a.layout.border_rect.y,
        b.layout.border_rect.y
    );
    // Must be in different columns → different x
    assert!(
        (b.layout.border_rect.x - a.layout.border_rect.x).abs() > 50.0,
        "must be in different columns; a.x={} b.x={}",
        a.layout.border_rect.x,
        b.layout.border_rect.x
    );
}

// ─── col-span-full (grid-column: 1 / -1) in grids and subgrids ──────────────

#[test]
fn grid_col_span_full_spans_all_columns() {
    // grid-column: 1 / -1 should span all explicit columns
    let html = r#"
        <div style="display:grid; grid-template-columns: repeat(6, 1fr); width:600px; gap:0;">
            <div id="full" style="grid-column: 1 / -1; height:20px;"></div>
            <div id="one" style="height:20px;"></div>
        </div>
    "#;
    let doc = parse_and_layout(html, 600.0);
    let full = find_by_id(&doc.root, "full").unwrap();
    assert!(
        full.layout.content_rect.w > 500.0,
        "col-span-full must span all 6 columns, got width={}",
        full.layout.content_rect.w
    );
}

#[test]
fn subgrid_col_span_full_spans_inherited_columns() {
    // A subgrid child with grid-column: 1 / -1 should span ALL inherited columns,
    // not just 1.
    let html = r#"
        <div style="display:grid; grid-template-columns: repeat(6, 1fr); width:600px; gap:0;">
            <div id="sub" style="grid-column: 1 / -1; display:grid; grid-template-columns: subgrid;">
                <div id="inner-full" style="grid-column: 1 / -1; height:30px;"></div>
            </div>
        </div>
    "#;
    let doc = parse_and_layout(html, 600.0);
    let sub = find_by_id(&doc.root, "sub").unwrap();
    let inner = find_by_id(&doc.root, "inner-full").unwrap();
    assert!(
        sub.layout.content_rect.w > 500.0,
        "subgrid must span all 6 columns, got width={}",
        sub.layout.content_rect.w
    );
    assert!(
        inner.layout.content_rect.w > 500.0,
        "inner col-span-full in subgrid must span all inherited columns, got width={}",
        inner.layout.content_rect.w
    );
}

#[test]
fn subgrid_col_span_full_with_sibling() {
    // In a subgrid spanning 7 of 12 columns, a child with col-span-full
    // should span all 7 inherited columns, not just 1.
    let html = r#"
        <div style="display:grid; grid-template-columns: repeat(12, 1fr); width:1200px; gap:0;">
            <div style="grid-column: span 5; height:50px;"></div>
            <div id="sub" style="grid-column: span 7; display:grid; grid-template-columns: subgrid;">
                <div id="first" style="grid-column: span 3; height:30px;"></div>
                <div id="rest" style="grid-column: 1 / -1; height:30px;"></div>
            </div>
        </div>
    "#;
    let doc = parse_and_layout(html, 1200.0);
    let sub = find_by_id(&doc.root, "sub").unwrap();
    let rest = find_by_id(&doc.root, "rest").unwrap();
    // sub spans 7 columns = 700px
    assert!(
        sub.layout.content_rect.w > 600.0,
        "subgrid spanning 7 columns should be ~700px, got {}",
        sub.layout.content_rect.w
    );
    // rest with col-span-full should also span all 7 inherited columns
    assert!(
        rest.layout.content_rect.w > 600.0,
        "col-span-full in subgrid must span all 7 inherited columns, got {}",
        rest.layout.content_rect.w
    );
}

#[test]
fn subgrid_column_locked_item_uses_explicit_columns() {
    // Item with explicit grid-column-start but auto row should be column-locked,
    // not auto-placed with span=1.
    let html = r#"
        <div style="display:grid; grid-template-columns: repeat(6, 1fr); width:600px; gap:0;">
            <div id="sub" style="grid-column: 1 / -1; display:grid; grid-template-columns: subgrid;">
                <div id="a" style="grid-column: span 2; height:30px;"></div>
                <div id="b" style="grid-column: 3 / 6; height:30px;"></div>
            </div>
        </div>
    "#;
    let doc = parse_and_layout(html, 600.0);
    let a = find_by_id(&doc.root, "a").unwrap();
    let b = find_by_id(&doc.root, "b").unwrap();
    // a: spans 2 columns = 200px
    assert!(
        a.layout.content_rect.w > 150.0,
        "a spanning 2 columns should be ~200px, got {}",
        a.layout.content_rect.w
    );
    // b: columns 3..6 = 3 columns = 300px
    assert!(
        b.layout.content_rect.w > 250.0,
        "b spanning columns 3-6 should be ~300px, got {}",
        b.layout.content_rect.w
    );
}

#[test]
fn nested_subgrid_col_span_full() {
    // Two levels of subgrid, innermost has col-span-full
    let html = r#"
        <div style="display:grid; grid-template-columns: repeat(12, 1fr); width:1200px; gap:0;">
            <div id="outer-sub" style="grid-column: span 6; display:grid; grid-template-columns: subgrid;">
                <div id="inner-sub" style="grid-column: 1 / -1; display:grid; grid-template-columns: subgrid;">
                    <div id="deep" style="grid-column: 1 / -1; height:20px;"></div>
                </div>
            </div>
        </div>
    "#;
    let doc = parse_and_layout(html, 1200.0);
    let outer = find_by_id(&doc.root, "outer-sub").unwrap();
    let inner = find_by_id(&doc.root, "inner-sub").unwrap();
    let deep = find_by_id(&doc.root, "deep").unwrap();
    // Each should span 6 columns = 600px
    assert!(
        outer.layout.content_rect.w > 500.0,
        "outer subgrid must be ~600px, got {}",
        outer.layout.content_rect.w
    );
    assert!(
        inner.layout.content_rect.w > 500.0,
        "inner subgrid with col-span-full must be ~600px, got {}",
        inner.layout.content_rect.w
    );
    assert!(
        deep.layout.content_rect.w > 500.0,
        "deep col-span-full in nested subgrid must be ~600px, got {}",
        deep.layout.content_rect.w
    );
}

#[test]
fn aol_trending_layout_pattern() {
    // Mimics the netscape.com trending section:
    // 12-col grid > [span-5] [span-7 subgrid > [span-3] [col-span-full subgrid]]
    let html = r#"
        <div style="display:grid; grid-template-columns: repeat(12, 1fr); width:1200px; column-gap:40px;">
            <div id="left" style="grid-column: span 5; height:100px;"></div>
            <div id="right" style="grid-column: span 7; display:grid; grid-template-columns: subgrid;">
                <div id="col3" style="grid-column: span 3; height:80px;"></div>
                <div id="articles" style="grid-column: 1 / -1; display:grid; grid-template-columns: subgrid;">
                    <div id="art1" style="grid-column: span 3; height:40px;"></div>
                    <div id="art2" style="grid-column: span 3; height:40px;"></div>
                </div>
            </div>
        </div>
    "#;
    let doc = parse_and_layout(html, 1200.0);
    let right = find_by_id(&doc.root, "right").unwrap();
    let articles = find_by_id(&doc.root, "articles").unwrap();
    let art1 = find_by_id(&doc.root, "art1").unwrap();

    // right spans 7 columns
    assert!(
        right.layout.content_rect.w > 400.0,
        "right panel (7 cols) too narrow: {}",
        right.layout.content_rect.w
    );
    // articles with col-span-full should span all 7 inherited columns
    assert!(
        articles.layout.content_rect.w > 400.0,
        "articles col-span-full in subgrid too narrow: {} (should match right={})",
        articles.layout.content_rect.w,
        right.layout.content_rect.w
    );
    // art1 with span 3 should be ~3/7 of articles width
    assert!(
        art1.layout.content_rect.w > 100.0,
        "art1 span-3 in nested subgrid too narrow: {}",
        art1.layout.content_rect.w
    );
}

// ── Spanning items must not inflate the tracks they cross ───────────────────

/// **CSS Grid §12.5 — a spanning item contributes its EXCESS, not its size
/// divided by its span.** Tracks are sized from single-span items first; a
/// spanning item then adds only what the tracks it crosses do not already
/// provide, shared among them. The old code divided the item's whole size by
/// its span and used that as a FLOOR on every crossed track, so one tall item
/// inflated unrelated short rows — on fr.wikipedia a 6810px sidebar pushed two
/// ~40px rows to 1811px each and shoved the page below the fold.
///
/// Numbers checked against Chrome on this exact fixture: head/tool 106,
/// body 300, grid 600. The old floor gave head/tool 200 and a 700px grid.
#[test]
fn grid_a_tall_spanning_item_does_not_inflate_short_rows() {
    let doc = parse_and_layout(
        r#"
        <style>
          * { margin: 0; padding: 0 }
          .g { display: grid; grid-template-columns: 800px 200px; }
          #head { grid-column: 1; grid-row: 1 }
          #tool { grid-column: 1; grid-row: 2 }
          #rail { grid-column: 2; grid-row: 1 / span 3; height: 600px }
          #body { grid-column: 1; grid-row: 3; height: 300px }
        </style>
        <div class="g">
          <div id="head">h</div>
          <div id="tool">t</div>
          <div id="rail">rail</div>
          <div id="body">b</div>
        </div>
    "#,
        1000.0,
    );
    let h = |id: &str| find_by_id(&doc.root, id).unwrap().layout.margin_rect.h;
    let y = |id: &str| find_by_id(&doc.root, id).unwrap().layout.margin_rect.y;
    assert!(
        (h("head") - h("tool")).abs() < 0.5,
        "the two auto rows share the excess equally: {} vs {}",
        h("head"),
        h("tool")
    );
    assert!(
        h("head") < 150.0,
        "row 1 must not take span-height/3 as a floor, got {}",
        h("head")
    );
    assert!(
        (h("head") - 106.0).abs() < 2.0,
        "Chrome gives 106, got {}",
        h("head")
    );
    assert_eq!(h("body"), 300.0, "row 3 keeps its explicit height");
    assert!(
        (y("body") - 212.0).abs() < 2.0,
        "Chrome puts row 3 at y=212, got {}",
        y("body")
    );
    assert_eq!(h("rail"), 600.0, "the spanning item keeps its height");
}

/// The spanning item still gets the room it needs: the grid as a whole must be
/// tall enough for it.
#[test]
fn grid_a_spanning_item_still_gets_its_height() {
    let doc = parse_and_layout(
        r#"
        <style>
          * { margin: 0; padding: 0 }
          .g { display: grid; grid-template-columns: 100px 100px; }
          #a { grid-column: 1; grid-row: 1 }
          #b { grid-column: 1; grid-row: 2 }
          #tall { grid-column: 2; grid-row: 1 / span 2; height: 400px }
        </style>
        <div class="g"><div id=a>a</div><div id=b>b</div><div id=tall>t</div></div>
    "#,
        400.0,
    );
    let g = find_box(&doc.root, &|b: &WebCore| {
        b.attributes
            .get("class")
            .map(|c| c.split_whitespace().any(|w| w == "g"))
            .unwrap_or(false)
    })
    .unwrap()
    .layout
    .margin_rect
    .h;
    assert!(
        g >= 400.0,
        "the grid must be tall enough for the spanning item, got {g}"
    );
}

// ── Column-axis track sizing (CSS Grid §12.5-12.7) ───────────────────────────

#[test]
fn grid_equal_span_growth_is_independent_of_item_order() {
    for gap in [0.0, 10.0] {
        for reversed in [false, true] {
            for rows in [false, true] {
                let axis = if rows { "row" } else { "column" };
                let dimension = if rows { "height" } else { "width" };
                let other_axis = if rows { "column" } else { "row" };
                let spans = [
                    format!(
                        "<div style='grid-{axis}:1/3;grid-{other_axis}:2;{dimension}:100px'></div>"
                    ),
                    format!(
                        "<div style='grid-{axis}:2/4;grid-{other_axis}:3;{dimension}:100px'></div>"
                    ),
                ];
                let mut items = String::new();
                for index in 1..=3 {
                    items.push_str(&format!(
                        "<div style='grid-{axis}:{index};grid-{other_axis}:1;{dimension}:10px'></div>\
                         <div id='marker{index}' style='grid-{axis}:{index};grid-{other_axis}:4'></div>"
                    ));
                }
                for index in if reversed { [1, 0] } else { [0, 1] } {
                    items.push_str(&spans[index]);
                }
                let html = format!(
                    "<style>*{{margin:0;padding:0}}.grid{{display:grid;width:300px;\
                     grid-template-{axis}s:auto auto auto;gap:{gap}px;\
                     justify-content:start;align-content:start}}</style>\
                     <div class='grid'>{items}</div>"
                );
                let doc = parse_and_layout(&html, 1000.0);
                let expected = (100.0 - gap) / 2.0;
                let origin = find_by_id(&doc.root, "marker1").unwrap().layout.border_rect;
                for index in 1..=3 {
                    let rect = find_by_id(&doc.root, &format!("marker{index}"))
                        .unwrap()
                        .layout
                        .border_rect;
                    let (size, offset) = if rows {
                        (rect.h, rect.y - origin.y)
                    } else {
                        (rect.w, rect.x - origin.x)
                    };
                    assert!(
                        (size - expected).abs() < 0.5,
                        "{axis}, gap={gap}, reversed={reversed}, track={index}: {size} != {expected}"
                    );
                    let expected_offset = (index - 1) as f32 * (expected + gap);
                    assert!(
                        (offset - expected_offset).abs() < 0.5,
                        "{axis}, gap={gap}, reversed={reversed}, track={index}: offset {offset} != {expected_offset}"
                    );
                }
            }
        }
    }
}

#[test]
fn grid_spanning_growth_accounts_for_fixed_tracks() {
    for tracks in [
        "100px auto",
        "25% auto",
        "calc(50px + 50px) auto",
        "auto 100px",
    ] {
        let doc = parse_and_layout(
            &format!(
                "<style>*{{margin:0;padding:0}}.grid{{display:grid;width:400px;\
             grid-template-columns:{tracks};justify-content:start}}</style>\
             <div class='grid'><div style='grid-column:1/3;width:300px;height:10px'></div>\
             <div id='first' style='grid-column:1;height:10px'></div>\
             <div id='second' style='grid-column:2;height:10px'></div></div>"
            ),
            1000.0,
        );
        let expected = if tracks.starts_with("auto") {
            [200.0, 100.0]
        } else {
            [100.0, 200.0]
        };
        for (id, width) in ["first", "second"].into_iter().zip(expected) {
            let actual = find_by_id(&doc.root, id).unwrap().layout.border_rect.w;
            assert!(
                (actual - width).abs() < 0.5,
                "{tracks}: {id} {actual} != {width}"
            );
        }
    }
}

#[test]
fn grid_spanning_row_growth_accounts_for_fixed_tracks() {
    for (tracks, gap, expected) in [
        ("100px auto", 0.0, [100.0, 200.0]),
        ("25% auto", 0.0, [100.0, 200.0]),
        ("calc(50px + 50px) auto", 0.0, [100.0, 200.0]),
        ("auto 100px", 0.0, [200.0, 100.0]),
        ("100px auto", 10.0, [100.0, 190.0]),
        ("0px auto", 0.0, [0.0, 300.0]),
    ] {
        let doc = parse_and_layout(
            &format!(
                "<style>*{{margin:0;padding:0}}.grid{{display:grid;width:100px;height:400px;\
             grid-template-columns:20px 20px;grid-template-rows:{tracks};gap:{gap}px;align-content:start}}</style>\
             <div class='grid'><div style='grid-row:1/3;grid-column:1;height:300px'></div>\
             <div id='first' style='grid-row:1;grid-column:2'></div>\
             <div id='second' style='grid-row:2;grid-column:2'></div></div>"
            ),
            1000.0,
        );
        for (id, height) in ["first", "second"].into_iter().zip(expected) {
            let actual = find_by_id(&doc.root, id).unwrap().layout.border_rect.h;
            assert!(
                (actual - height).abs() < 0.5,
                "{tracks}, gap={gap}: {id} {actual} != {height}"
            );
        }
    }
}

#[test]
fn grid_fixed_implicit_rows_do_not_expand_for_content() {
    for height in [0.0, 25.0] {
        let doc = parse_and_layout(
            &format!(
                "<style>*{{margin:0;padding:0}}.grid{{display:grid;width:100px;\
             grid-auto-rows:{height}px;grid-template-columns:50px 50px}}</style>\
             <div class='grid'><div style='height:100px'></div><div id='marker'></div></div>"
            ),
            1000.0,
        );
        let actual = find_by_id(&doc.root, "marker")
            .unwrap()
            .layout
            .border_rect
            .h;
        assert!(
            (actual - height).abs() < 0.5,
            "fixed implicit row {height}: {actual}"
        );
    }
}

#[test]
fn grid_cyclic_row_calculations_use_intrinsic_then_used_sizing() {
    for (tracks, spanning, height, expected) in [
        (
            "grid-template-rows:calc(50px + 50%) auto",
            false,
            200.0,
            [150.0, 100.0],
        ),
        (
            "grid-auto-rows:calc(50px + 50%)",
            false,
            200.0,
            [150.0, 150.0],
        ),
        (
            "grid-template-rows:calc(50px + 50%) auto",
            true,
            300.0,
            [200.0, 100.0],
        ),
        ("grid-template-rows:50% auto", true, 300.0, [150.0, 150.0]),
        (
            "grid-template-rows:calc(50px + 50%) auto;min-height:300px",
            false,
            300.0,
            [200.0, 100.0],
        ),
        (
            "grid-template-rows:calc(50px + 50%) auto;max-height:150px",
            false,
            150.0,
            [125.0, 100.0],
        ),
    ] {
        let content = if spanning {
            "<div style='grid-row:1/3;grid-column:1;height:300px'></div>"
        } else {
            "<div style='grid-row:1;grid-column:1;height:100px'></div>\
             <div style='grid-row:2;grid-column:1;height:100px'></div>"
        };
        let doc = parse_and_layout(
            &format!(
                "<style>*{{margin:0;padding:0}}.grid{{display:grid;width:100px;\
             grid-template-columns:50px 50px;align-content:start;{tracks}}}</style>\
             <div id='grid' class='grid'>{content}\
             <div id='first' style='grid-row:1;grid-column:2'></div>\
             <div id='second' style='grid-row:2;grid-column:2'></div></div>"
            ),
            1000.0,
        );
        let grid = find_by_id(&doc.root, "grid").unwrap().layout.border_rect;
        assert!(
            (grid.h - height).abs() < 0.5,
            "{tracks}: container {} != {height}",
            grid.h
        );
        for (index, id) in ["first", "second"].into_iter().enumerate() {
            let actual = find_by_id(&doc.root, id).unwrap().layout.border_rect;
            assert!(
                (actual.h - expected[index]).abs() < 0.5,
                "{tracks}, spanning={spanning}: {id} {} != {}",
                actual.h,
                expected[index]
            );
            let offset = if index == 0 { 0.0 } else { expected[0] };
            assert!(
                (actual.y - grid.y - offset).abs() < 0.5,
                "{tracks}: {id} offset {} != {offset}",
                actual.y - grid.y
            );
        }
    }
}

/// **§12.5 — a spanning item contributes its EXCESS on the COLUMN axis too.**
/// The row axis already did this; columns divided the item's max-content width
/// by its span and used the quotient as a FLOOR on every spanned track, which
/// inflated a narrow column and squeezed a wide one.
/// Chrome on this fixture: 180px / 120px. The floor gave 150 / 150.
#[test]
fn grid_a_spanning_item_contributes_only_its_column_excess() {
    let doc = parse_and_layout(
        r#"
        <style>
          * { margin:0; padding:0 }
          .g { display:grid; grid-template-columns: auto auto; width:300px }
        </style>
        <div class="g">
          <div id="a1" style="width:100px;height:10px;grid-column:1"></div>
          <div id="a2" style="width:40px;height:10px;grid-column:2"></div>
          <div id="a3" style="width:300px;height:10px;grid-column:1/3"></div>
        </div>
    "#,
        1000.0,
    );
    let x = |id: &str| find_by_id(&doc.root, id).unwrap().layout.margin_rect.x;
    // Column 1 is 180 wide, so column 2 starts at x=180 (Chrome: 180 / 120).
    assert!(
        (x("a2") - 180.0).abs() < 0.5,
        "column 1 must be 180 (100 + half the 160px excess), got col2 x={}",
        x("a2")
    );
}

/// **§12.5 — a `min-content` track uses the MIN-content contribution.**
/// Both track kinds used the item's max-content width, so `min-content` was a
/// synonym for `max-content`. Chrome on this fixture: 50px / 60px.
#[test]
fn grid_min_content_track_uses_the_min_content_contribution() {
    let doc = parse_and_layout(
        r#"
        <style>
          * { margin:0; padding:0 }
          .g { display:grid; grid-template-columns: min-content max-content; width:400px }
          .s { display:inline-block; height:10px }
        </style>
        <div class="g">
          <div id="b1" style="height:10px"><span class="s" style="width:50px"></span><span class="s" style="width:50px"></span></div>
          <div id="b2" style="height:10px"><span class="s" style="width:30px"></span><span class="s" style="width:30px"></span></div>
        </div>
    "#,
        1000.0,
    );
    let w = |id: &str| find_by_id(&doc.root, id).unwrap().layout.border_rect.w;
    let x = |id: &str| find_by_id(&doc.root, id).unwrap().layout.border_rect.x;
    assert!(
        (w("b1") - 50.0).abs() < 0.5,
        "min-content track = the widest unbreakable piece (50), got {}",
        w("b1")
    );
    assert!(
        (x("b2") - 50.0).abs() < 0.5,
        "column 2 starts after a 50px column 1, got {}",
        x("b2")
    );
    assert!(
        (w("b2") - 60.0).abs() < 0.5,
        "max-content track = 60, and §12.7 stretches only `auto` tracks, got {}",
        w("b2")
    );
}

#[test]
fn absolute_grid_item_uses_its_named_area_as_containing_block() {
    let doc = parse_and_layout(
        r#"<style>
          * { margin: 0; padding: 0 }
          .grid { position: relative; display: grid; width: 300px;
                  grid-template-columns: 100px 100px 100px;
                  grid-template-rows: 100px 50px;
                  grid-template-areas: 'left logo right' 'nav nav nav' }
          #logo { position: absolute; grid-area: logo; top: 50%; left: 50%;
                  width: 20px; height: 20px }
        </style><div class="grid"><div id="logo"></div><div style="grid-area:nav"></div></div>"#,
        600.0,
    );
    let logo = find_by_id(&doc.root, "logo").unwrap();
    assert!((logo.layout.border_rect.x - 150.0).abs() < 0.5);
    assert!((logo.layout.border_rect.y - 50.0).abs() < 0.5);
}

#[test]
fn grid_item_auto_inline_margins_center_fixed_width_child() {
    let doc = parse_and_layout(
        r#"<style>
          * { margin: 0; padding: 0 }
          .grid { display: grid; width: 1280px }
          #child { width: 1128px; margin-inline: auto; height: 10px }
        </style><div class="grid"><div id="child"></div></div>"#,
        1280.0,
    );
    let child = find_by_id(&doc.root, "child").unwrap();
    assert!((child.layout.border_rect.x - 76.0).abs() < 0.5);
}

#[test]
fn repeated_named_grid_lines_place_three_columns() {
    let doc = parse_and_layout(
        r#"<style>
          * { margin: 0; padding: 0 }
          .grid { display: grid; width: 1128px; column-gap: 24px;
                  grid-template-columns: repeat(24, [col-start] 1fr [col-end]) }
          #left { grid-column: 1 / col-end 5 }
          #center { grid-column: 6 / col-end 17 }
          #right { grid-column: 18 / -1 }
        </style><div class="grid"><aside id="left"></aside><section id="center"></section><aside id="right"></aside></div>"#,
        1280.0,
    );
    let rect = |id: &str| find_by_id(&doc.root, id).unwrap().layout.border_rect;
    assert!((rect("left").x - 0.0).abs() < 0.5);
    assert!((rect("left").w - 216.0).abs() < 0.5);
    assert!((rect("center").x - 240.0).abs() < 0.5);
    assert!((rect("center").w - 552.0).abs() < 0.5);
    assert!((rect("right").x - 816.0).abs() < 0.5);
    assert!((rect("right").w - 312.0).abs() < 0.5);
}

/// **§12.6/§12.7 — a `max-content` track freezes at its growth limit; only
/// `auto` tracks take the leftover space.** Every intrinsic track used to get
/// an equal share of the free space unconditionally.
/// Chrome on this fixture: 100px / 300px. The equal share gave 230 / 170.
#[test]
fn grid_only_auto_tracks_take_the_leftover_space() {
    let doc = parse_and_layout(
        r#"
        <style>
          * { margin:0; padding:0 }
          .g { display:grid; grid-template-columns: max-content auto; width:400px }
        </style>
        <div class="g">
          <div id="c1" style="width:100px;height:10px;grid-column:1;grid-row:1"></div>
          <div id="c2" style="width:40px;height:10px;grid-column:2;grid-row:1"></div>
          <div id="c3" style="grid-column:2;grid-row:2;height:10px"></div>
        </div>
    "#,
        1000.0,
    );
    let w = |id: &str| find_by_id(&doc.root, id).unwrap().layout.border_rect.w;
    let x = |id: &str| find_by_id(&doc.root, id).unwrap().layout.border_rect.x;
    assert!(
        (x("c2") - 100.0).abs() < 0.5,
        "the max-content track stays at 100, got column 2 x={}",
        x("c2")
    );
    // c3 has no width of its own, so it stretches to the track and reports it.
    assert!(
        (w("c3") - 300.0).abs() < 0.5,
        "the auto track takes all 300 of the leftover space, got {}",
        w("c3")
    );
}

// ── Row-axis track sizing ────────────────────────────────────────────────────

/// **§12.7 "Stretch auto Tracks" applies to the BLOCK axis too.**
/// `align-content`'s initial value IS `stretch`, so a grid with a definite
/// height and `auto` rows must divide the leftover space equally among them.
/// It never did: the rows stayed at content height and the rest of the box was
/// wasted. Chrome on this fixture: rows 190 / 210 (30+160 and 50+160).
#[test]
fn grid_align_content_stretch_grows_auto_rows() {
    let doc = parse_and_layout(
        r#"
        <style>
          * { margin:0; padding:0 }
          .g { display:grid; grid-template-rows: auto auto; height:400px; width:200px }
        </style>
        <div class="g">
          <div id="d1" style="height:30px"></div>
          <div id="d2" style="height:50px"></div>
        </div>
    "#,
        1000.0,
    );
    let y = |id: &str| find_by_id(&doc.root, id).unwrap().layout.margin_rect.y;
    assert!(
        (y("d2") - 190.0).abs() < 0.5,
        "row 1 stretches from 30 to 190, so row 2 starts at y=190, got {}",
        y("d2")
    );
}

/// The same stretch with no `grid-template-rows` at all — the implicit rows
/// take `grid-auto-rows: auto`, whose max sizing function is `auto`.
#[test]
fn grid_align_content_stretch_grows_implicit_auto_rows() {
    let doc = parse_and_layout(
        r#"
        <style>
          * { margin:0; padding:0 }
          .g { display:grid; height:400px; width:200px }
        </style>
        <div class="g">
          <div id="e1" style="height:30px"></div>
          <div id="e2" style="height:50px"></div>
        </div>
    "#,
        1000.0,
    );
    let y = |id: &str| find_by_id(&doc.root, id).unwrap().layout.margin_rect.y;
    assert!(
        (y("e2") - 190.0).abs() < 0.5,
        "Chrome puts row 2 at y=190, got {}",
        y("e2")
    );
}

/// A fixed row does not stretch; the single `auto` row absorbs everything.
/// Chrome on this fixture: rows 100 / 300.
#[test]
fn grid_stretch_skips_a_fixed_row() {
    let doc = parse_and_layout(
        r#"
        <style>
          * { margin:0; padding:0 }
          .g { display:grid; grid-template-rows: 100px auto; height:400px; width:200px }
        </style>
        <div class="g"><div id="i1"></div><div id="i2" style="height:50px"></div></div>
    "#,
        1000.0,
    );
    let y = |id: &str| find_by_id(&doc.root, id).unwrap().layout.margin_rect.y;
    let h = |id: &str| find_by_id(&doc.root, id).unwrap().layout.margin_rect.h;
    assert!(
        (y("i2") - 100.0).abs() < 0.5,
        "the fixed row stays 100 tall, got y={}",
        y("i2")
    );
    assert!(
        (h("i1") - 100.0).abs() < 0.5,
        "i1 stretches to the 100px row, got {}",
        h("i1")
    );
}

/// **`align-content: center` must NOT stretch** — §12.7 runs only for
/// `normal`/`stretch`. Chrome: rows stay 30/50 and the pair is centred in 400.
#[test]
fn grid_align_content_center_does_not_stretch() {
    let doc = parse_and_layout(
        r#"
        <style>
          * { margin:0; padding:0 }
          .g { display:grid; grid-template-rows: auto auto; height:400px; width:200px;
               align-content: center }
        </style>
        <div class="g">
          <div id="h1" style="height:30px"></div>
          <div id="h2" style="height:50px"></div>
        </div>
    "#,
        1000.0,
    );
    let y = |id: &str| find_by_id(&doc.root, id).unwrap().layout.margin_rect.y;
    let h = |id: &str| find_by_id(&doc.root, id).unwrap().layout.margin_rect.h;
    assert!(
        (h("h1") - 30.0).abs() < 0.5,
        "centred content keeps its row height, got {}",
        h("h1")
    );
    assert!(
        (y("h2") - y("h1") - 30.0).abs() < 0.5,
        "rows stay adjacent, got {} {}",
        y("h1"),
        y("h2")
    );
    assert!(
        (y("h1") - 160.0).abs() < 0.5,
        "the 80px of rows is centred in 400, got y={}",
        y("h1")
    );
}

/// **§7.2.3 — a percentage ROW resolves against the grid's HEIGHT, never its
/// width.** The code passed the column measure, so `grid-template-rows: 50%` in
/// an auto-height grid became half the grid's WIDTH. With an indefinite height
/// the percentage contributes nothing to the container size (§11.1 step 2), so
/// Chrome's grid here is 80 tall — 30 + 50 — not 30 + half of 200.
#[test]
fn grid_percentage_row_resolves_against_height_not_width() {
    let doc = parse_and_layout(
        r#"
        <style>
          * { margin:0; padding:0 }
          .g { display:grid; grid-template-rows: 50% auto; width:200px }
        </style>
        <div class="g">
          <div id="f1" style="height:30px"></div>
          <div id="f2" style="height:50px"></div>
        </div>
    "#,
        1000.0,
    );
    let g = find_box(&doc.root, &|b: &WebCore| {
        b.attributes
            .get("class")
            .map(|c| c.split_whitespace().any(|w| w == "g"))
            .unwrap_or(false)
    })
    .unwrap();
    assert!(
        (g.layout.border_rect.h - 80.0).abs() < 0.5,
        "the percentage row contributes nothing to an indefinite height: Chrome gives 80, got {}",
        g.layout.border_rect.h
    );
    // Step 3 then resolves the percentage against that 80: row 1 becomes 40.
    let y = |id: &str| find_by_id(&doc.root, id).unwrap().layout.margin_rect.y;
    assert!(
        (y("f2") - 40.0).abs() < 0.5,
        "Chrome puts row 2 at y=40, got {}",
        y("f2")
    );
}

/// **A grid area spans the gutters between its tracks, including the extra a
/// `justify-content: space-*` value puts there.** The span width used the bare
/// `column-gap`, so a spanning item came up short by `extra_gap * (span-1)`.
/// Chrome on this fixture: the span-2 item is 175 wide (50 + 75 + 50).
#[test]
fn grid_a_spanning_item_covers_the_distributed_gap() {
    let doc = parse_and_layout(
        r#"
        <style>
          * { margin:0; padding:0 }
          .g { display:grid; grid-template-columns: 50px 50px 50px; width:300px;
               justify-content: space-between }
        </style>
        <div class="g">
          <div id="j1" style="grid-column:1/3; height:10px"></div>
          <div id="j2" style="grid-column:3; height:10px"></div>
        </div>
    "#,
        1000.0,
    );
    let w = |id: &str| find_by_id(&doc.root, id).unwrap().layout.border_rect.w;
    let x = |id: &str| find_by_id(&doc.root, id).unwrap().layout.border_rect.x;
    assert!(
        (w("j1") - 175.0).abs() < 0.5,
        "the span-2 area covers 50 + 75 of distributed gap + 50, got {}",
        w("j1")
    );
    assert!(
        (x("j2") - 250.0).abs() < 0.5,
        "the last column is flush right, got {}",
        x("j2")
    );
}

// ── Baseline alignment (CSS Box Alignment §9) ────────────────────────────────

/// **`align-items: baseline` must actually align baselines.** It was parsed and
/// then mapped to `0.0`, silently equivalent to `start`. Two items in one row
/// share a baseline: each is pushed down by the group's largest ascent minus
/// its own. Chrome on this fixture: the un-padded item sits 20px lower, exactly
/// the padding that lifted its neighbour's text.
#[test]
fn grid_baseline_auto_margins_override_alignment_without_shifting_peers() {
    for subgrid in [false, true] {
        for (margins, y) in [("margin-top:auto", 80.0), ("margin-bottom:auto", 0.0),
            ("margin-block:auto", 40.0)] {
            let extra = if subgrid { "display:grid;grid-template-columns:subgrid" } else { "" };
            let doc = parse_and_layout(&format!(r#"<style>
                body{{margin:0}}#grid{{display:grid;width:200px;grid-template-columns:100px 100px;
                grid-template-rows:100px;align-items:baseline;font:16px/20px monospace}}
                #peer{{padding-top:20px}}#subject{{height:20px;{margins};{extra}}}
                </style><div id=grid><div id=peer>x</div><div id=subject><span>x</span></div></div>"#), 500.0);
            let subject = find_by_id(&doc.root, "subject").unwrap().layout.border_rect;
            let peer = find_by_id(&doc.root, "peer").unwrap().layout.border_rect;
            assert!((subject.y - y).abs() < 0.1, "subgrid={subgrid}/{margins}: {subject:?}");
            assert_eq!(peer.y, 0.0, "auto-margin item must not shift its baseline peer");
        }
    }
    let doc = parse_and_layout(r#"<style>
        body{margin:0}#grid{display:grid;width:200px;grid-template-columns:100px 100px;
            align-items:baseline;font:16px/20px monospace}
        #subject{padding-top:20px;margin-bottom:auto}#peer{padding-bottom:20px}
        </style><div id=grid><div id=subject>x</div><div id=peer>x</div></div>"#, 500.0);
    assert_eq!(find_by_id(&doc.root, "grid").unwrap().layout.content_rect.h, 40.0);
    assert_eq!(find_by_id(&doc.root, "peer").unwrap().layout.border_rect.y, 0.0,
        "an auto-margin item must not inflate its neighbour's baseline group");
}

#[test]
fn grid_align_items_baseline_aligns_the_baselines() {
    let doc = parse_and_layout(
        r#"
        <style>
          * { margin:0; padding:0 }
          .g { display:grid; grid-template-columns:auto auto; align-items:baseline;
               width:400px; font:16px/20px monospace }
        </style>
        <div class="g">
          <div id="k1" style="padding-top:20px">x</div>
          <div id="k2">x</div>
        </div>
    "#,
        1000.0,
    );
    let y = |id: &str| find_by_id(&doc.root, id).unwrap().layout.margin_rect.y;
    assert!(
        (y("k2") - y("k1") - 20.0).abs() < 0.5,
        "the unpadded item drops by its neighbour's 20px padding, got {} vs {}",
        y("k2"),
        y("k1")
    );
}

/// The row grows to hold the whole baseline group: max-ascent + max-descent,
/// which is taller than either item when they lean opposite ways.
/// Chrome on this fixture: the grid is 60 tall, not 40.
#[test]
fn grid_a_baseline_group_makes_its_row_tall_enough() {
    let doc = parse_and_layout(
        r#"
        <style>
          * { margin:0; padding:0 }
          .g { display:grid; grid-template-columns:auto auto; align-items:baseline;
               width:400px; font:16px/20px monospace }
        </style>
        <div class="g">
          <div id="l1" style="padding-top:20px">x</div>
          <div id="l2" style="padding-bottom:20px">x</div>
        </div>
    "#,
        1000.0,
    );
    let g = find_box(&doc.root, &|b: &WebCore| {
        b.attributes
            .get("class")
            .map(|c| c.split_whitespace().any(|w| w == "g"))
            .unwrap_or(false)
    })
    .unwrap();
    let y = |id: &str| find_by_id(&doc.root, id).unwrap().layout.margin_rect.y;
    assert!(
        (y("l2") - y("l1") - 20.0).abs() < 0.5,
        "l2 drops 20px onto l1's baseline, got {} vs {}",
        y("l2"),
        y("l1")
    );
    assert!(
        (g.layout.border_rect.h - 60.0).abs() < 0.5,
        "the row is max-ascent + max-descent = 60, got {}",
        g.layout.border_rect.h
    );
}

/// `align-self: baseline` on the items reaches the same code path.
#[test]
fn grid_align_self_baseline_aligns_one_item() {
    let doc = parse_and_layout(
        r#"
        <style>
          * { margin:0; padding:0 }
          .g { display:grid; grid-template-columns:auto auto; width:400px; font:16px/20px monospace }
        </style>
        <div class="g">
          <div id="m1" style="align-self:baseline; padding-top:20px">x</div>
          <div id="m2" style="align-self:baseline">x</div>
        </div>
    "#,
        1000.0,
    );
    let y = |id: &str| find_by_id(&doc.root, id).unwrap().layout.margin_rect.y;
    assert!(
        (y("m2") - y("m1") - 20.0).abs() < 0.5,
        "align-self:baseline drops m2 by 20, got {} vs {}",
        y("m2"),
        y("m1")
    );
}

/// **`fit-content(X)` is a CEILING on a track, never a floor.** On the row axis
/// the clamp was fed through `track_to_px` into the "raise the row to this"
/// branch, so `fit-content(200px)` FORCED a 50px row to 200px.
/// Chrome on this fixture: rows 50 / 30, grid 80 tall.
#[test]
fn grid_fit_content_row_does_not_raise_the_row() {
    let doc = parse_and_layout(
        r#"
        <style>
          * { margin:0; padding:0 }
          .g { display:grid; grid-template-rows: fit-content(200px) auto; width:200px }
        </style>
        <div class="g">
          <div id="n1" style="height:50px"></div>
          <div id="n2" style="height:30px"></div>
        </div>
    "#,
        1000.0,
    );
    let y = |id: &str| find_by_id(&doc.root, id).unwrap().layout.margin_rect.y;
    let g = find_box(&doc.root, &|b: &WebCore| {
        b.attributes
            .get("class")
            .map(|c| c.split_whitespace().any(|w| w == "g"))
            .unwrap_or(false)
    })
    .unwrap();
    assert!(
        (y("n2") - 50.0).abs() < 0.5,
        "the fit-content row keeps its 50px of content, got row 2 at y={}",
        y("n2")
    );
    assert!(
        (g.layout.border_rect.h - 80.0).abs() < 0.5,
        "Chrome gives an 80px grid, got {}",
        g.layout.border_rect.h
    );
}

/// …and it does not clamp a track below the content either: an item taller than
/// the limit keeps its height, because the track's MIN sizing function is
/// `auto`. Chrome on this fixture: rows 100 / 30.
#[test]
fn grid_fit_content_row_does_not_cut_off_taller_content() {
    let doc = parse_and_layout(
        r#"
        <style>
          * { margin:0; padding:0 }
          .g { display:grid; grid-template-rows: fit-content(40px) auto; width:200px }
        </style>
        <div class="g">
          <div id="o1" style="height:100px"></div>
          <div id="o2" style="height:30px"></div>
        </div>
    "#,
        1000.0,
    );
    let y = |id: &str| find_by_id(&doc.root, id).unwrap().layout.margin_rect.y;
    assert!(
        (y("o2") - 100.0).abs() < 0.5,
        "the 100px item sets the row, the 40px limit cannot cut it, got y={}",
        y("o2")
    );
}

/// `fit-content()` on a COLUMN: the track is the content width clamped by the
/// limit, and it takes no part in §12.7 stretch — the `auto` sibling takes all
/// the leftover. Chrome on this fixture: 50px / 350px.
#[test]
fn grid_fit_content_column_does_not_stretch() {
    let doc = parse_and_layout(
        r#"
        <style>
          * { margin:0; padding:0 }
          .g { display:grid; grid-template-columns: fit-content(200px) auto; width:400px }
        </style>
        <div class="g">
          <div id="p1" style="width:50px;height:10px"></div>
          <div id="p2" style="height:10px"></div>
        </div>
    "#,
        1000.0,
    );
    let w = |id: &str| find_by_id(&doc.root, id).unwrap().layout.border_rect.w;
    let x = |id: &str| find_by_id(&doc.root, id).unwrap().layout.border_rect.x;
    assert!(
        (x("p2") - 50.0).abs() < 0.5,
        "the fit-content column stays 50 wide, got {}",
        x("p2")
    );
    assert!(
        (w("p2") - 350.0).abs() < 0.5,
        "the auto column takes the other 350, got {}",
        w("p2")
    );
}

/// The same ceiling rule for `grid-auto-rows: fit-content(X)` on the implicit
/// rows. Chrome on this fixture: rows 50 / 30, grid 80 tall.
#[test]
fn grid_auto_rows_fit_content_does_not_raise_the_rows() {
    let doc = parse_and_layout(
        r#"
        <style>
          * { margin:0; padding:0 }
          .g { display:grid; grid-auto-rows: fit-content(200px); width:200px }
        </style>
        <div class="g">
          <div id="q1" style="height:50px"></div>
          <div id="q2" style="height:30px"></div>
        </div>
    "#,
        1000.0,
    );
    let y = |id: &str| find_by_id(&doc.root, id).unwrap().layout.margin_rect.y;
    assert!(
        (y("q2") - 50.0).abs() < 0.5,
        "the implicit fit-content rows keep their content heights, got y={}",
        y("q2")
    );
}

#[test]
fn non_replaced_width_attribute_does_not_constrain_grid_container() {
    let doc = parse_and_layout(
        r#"
        <style>
          body { margin:0; }
          .wrap { width:1248px; }
          .grid {
            display:grid;
            grid-template-columns:minmax(0, 1fr) 18.75rem;
            column-gap:16px;
          }
          .main { height:10px; }
          .side { height:10px; }
        </style>
        <div class="wrap">
          <div id="grid" class="grid" width="300">
            <div id="main" class="main"></div>
            <div id="side" class="side"></div>
          </div>
        </div>
    "#,
        1366.0,
    );
    let grid = find_by_id(&doc.root, "grid").unwrap();
    let main = find_by_id(&doc.root, "main").unwrap();
    let side = find_by_id(&doc.root, "side").unwrap();
    assert!(
        (grid.layout.border_rect.w - 1248.0).abs() < 0.5,
        "width attr on div must not become CSS width; got {}",
        grid.layout.border_rect.w
    );
    assert!(
        (side.layout.border_rect.w - 300.0).abs() < 0.5,
        "18.75rem sidebar should resolve to 300px, got {}",
        side.layout.border_rect.w
    );
    assert!(
        (main.layout.border_rect.w - 932.0).abs() < 0.5,
        "main track should receive remaining space, got {}",
        main.layout.border_rect.w
    );
}

#[test]
fn grid_fractional_rows_auto_height_and_overflow_minimums() {
    let doc = parse_and_layout(
        r#"<style>
        body { margin:0 }
        .grid { display:grid; width:200px }
        .item { padding:1px; overflow:hidden }
        .content { height:100px }
        </style>
        <div id="closed" class="grid" style="grid-template-rows:0fr"><div class="item"><div class="content"></div></div></div>
        <div id="visible" class="grid" style="grid-template-rows:0fr"><div style="padding:1px"><div class="content"></div></div></div>
        <div id="fixed-min" class="grid" style="grid-template-rows:minmax(0px,0fr)"><div class="item"><div class="content"></div></div></div>
        <div id="partial" class="grid" style="grid-template-rows:0.5fr"><div style="overflow:hidden"><div class="content"></div></div></div>
        <div id="unequal" class="grid" style="grid-template-rows:1fr 2fr"><div style="overflow:hidden"><div class="content"></div></div><div style="overflow:hidden"><div class="content"></div></div></div>"#,
        1000.0,
    );
    for (id, expected) in [
        ("closed", 2.0),
        ("visible", 102.0),
        ("fixed-min", 0.0),
        ("partial", 50.0),
        ("unequal", 300.0),
    ] {
        let height = find_by_id(&doc.root, id).unwrap().layout.border_rect.h;
        assert!(
            (height - expected).abs() < 0.5,
            "{id}: expected {expected}, got {height}"
        );
    }
    let partial = find_by_id(&doc.root, "partial").unwrap();
    let item = &partial.effective_children()[0];
    assert!(
        (item.layout.border_rect.h - 25.0).abs() < 0.5,
        "the used half-fraction row is 25px inside its 50px intrinsic container, got {}",
        item.layout.border_rect.h
    );
}

#[test]
fn grid_spanning_rows_respect_minmax_sizing_functions() {
    for (tracks, first, second) in [
        ("minmax(100px,100px) auto", 100.0, 200.0),
        ("minmax(100px,200px) auto", 200.0, 200.0),
        ("minmax(0px,100px) auto", 100.0, 300.0),
        ("minmax(auto,100px) auto", 100.0, 200.0),
        ("minmax(100px,auto) auto", 100.0, 200.0),
    ] {
        let doc = parse_and_layout(
            &format!(
                r#"<style>
            body {{ margin:0 }}
            #grid {{ display:grid; width:120px; grid-template-rows:{tracks}; grid-template-columns:1fr }}
            </style><div id="grid">
            <div style="grid-row:1/3;grid-column:1;height:300px"></div>
            <div id="first" style="grid-row:1;grid-column:1"></div>
            <div id="second" style="grid-row:2;grid-column:1"></div>
            </div>"#
            ),
            1000.0,
        );
        for (id, expected) in [
            ("first", first),
            ("second", second),
            ("grid", first + second),
        ] {
            let actual = find_by_id(&doc.root, id).unwrap().layout.border_rect.h;
            assert!(
                (actual - expected).abs() < 0.5,
                "{tracks}, {id}: expected {expected}, got {actual}"
            );
        }
    }
}

#[test]
fn grid_definite_rows_maximize_to_growth_limits_before_flex_and_alignment() {
    for (tracks, height, gap, alignment, span_height, first, second) in [
        (
            "minmax(100px,200px) auto",
            500,
            0,
            "start",
            300,
            200.0,
            200.0,
        ),
        (
            "minmax(100px,200px) auto",
            350,
            0,
            "start",
            300,
            150.0,
            200.0,
        ),
        (
            "minmax(100px,200px) auto",
            500,
            0,
            "stretch",
            300,
            200.0,
            300.0,
        ),
        (
            "minmax(50px,100px) minmax(50px,300px)",
            300,
            20,
            "start",
            100,
            100.0,
            180.0,
        ),
        (
            "minmax(100px,200px) 1fr",
            500,
            0,
            "start",
            300,
            200.0,
            300.0,
        ),
        (
            "minmax(100px,200px) auto",
            250,
            0,
            "start",
            300,
            100.0,
            200.0,
        ),
        (
            "minmax(100px,200px) minmax(50px,200px)",
            180,
            0,
            "start",
            100,
            115.0,
            65.0,
        ),
        (
            "minmax(100px,50px) auto",
            300,
            0,
            "start",
            300,
            100.0,
            200.0,
        ),
    ] {
        let doc = parse_and_layout(
            &format!(
                r#"<style>
        body {{ margin:0 }}
        #grid {{ display:grid; width:120px; height:{height}px; row-gap:{gap}px;
        grid-template-rows:{tracks}; grid-template-columns:1fr; align-content:{alignment} }}
        </style><div id="grid">
        <div style="grid-row:1/3;grid-column:1;height:{span_height}px"></div>
        <div id="first" style="grid-row:1;grid-column:1"></div>
        <div id="second" style="grid-row:2;grid-column:1"></div></div>"#
            ),
            1000.0,
        );
        for (id, expected) in [("first", first), ("second", second)] {
            let actual = find_by_id(&doc.root, id).unwrap().layout.border_rect.h;
            assert!(
                (actual - expected).abs() < 0.5,
                "{tracks}, height:{height}, gap:{gap}, align:{alignment}, {id}: expected {expected}, got {actual}"
            );
        }
    }
}

#[test]
fn grid_fractional_tracks_freeze_minimums_and_leave_partial_space() {
    let doc = parse_and_layout(
        r#"<style>body { margin:0 } .grid { display:grid; width:300px }</style>
        <div class="grid" style="grid-template-columns:minmax(200px,1fr) minmax(0px,1fr)"><div></div><div id="column"></div></div>
        <div class="grid" style="grid-template-columns:minmax(0px,0.25fr) minmax(0px,0.25fr)"><div></div><div id="partial-column"></div></div>
        <div class="grid" style="height:300px;grid-template-rows:minmax(200px,1fr) minmax(0px,1fr)"><div></div><div id="row"></div></div>
        <div class="grid" style="height:300px;grid-template-rows:minmax(0px,0.25fr) minmax(0px,0.25fr)"><div></div><div id="partial-row"></div></div>"#,
        1000.0,
    );
    for (id, expected, vertical) in [
        ("column", 100.0, false),
        ("partial-column", 75.0, false),
        ("row", 100.0, true),
        ("partial-row", 75.0, true),
    ] {
        let rect = find_by_id(&doc.root, id).unwrap().layout.border_rect;
        let size = if vertical { rect.h } else { rect.w };
        assert!(
            (size - expected).abs() < 0.5,
            "{id}: expected {expected}, got {size}"
        );
    }
}

#[test]
fn grid_height_limits_redistribute_fractional_rows() {
    let doc = parse_and_layout(
        r#"<style>
        body { margin:0 } .grid { display:grid; width:200px;grid-template-rows:1fr 2fr }
        .item { overflow:hidden } .content { height:100px }
        </style>
        <div id="minimum" class="grid" style="min-height:600px"><div class="item"><div class="content"></div></div><div class="item"><div class="content"></div></div></div>
        <div id="maximum" class="grid" style="max-height:150px"><div class="item"><div class="content"></div></div><div class="item"><div class="content"></div></div></div>
        <div id="visible-limit" class="grid" style="max-height:150px"><div><div class="content"></div></div><div><div class="content"></div></div></div>
        <div id="conflict" style="display:grid;grid-template-rows:1fr;min-height:200px;max-height:100px"><div></div></div>
        <div id="border-limit" style="display:grid;grid-template-rows:1fr;box-sizing:border-box;padding:10px;border:2px solid;height:500px;max-height:200px"><div></div></div>
        <div id="empty-limit" style="display:grid;min-height:75px;max-height:10px"></div>
        <div><div id="unresolved-limit" style="display:grid;grid-template-rows:1fr;max-height:50%"><div class="content"></div></div></div>"#,
        1000.0,
    );
    for (id, height, first, second) in [
        ("minimum", 600.0, 200.0, Some(400.0)),
        ("maximum", 150.0, 50.0, Some(100.0)),
        ("visible-limit", 150.0, 100.0, Some(100.0)),
        ("conflict", 200.0, 200.0, None),
        ("border-limit", 200.0, 176.0, None),
        ("unresolved-limit", 100.0, 100.0, None),
    ] {
        let node = find_by_id(&doc.root, id).unwrap();
        assert!(
            (node.layout.border_rect.h - height).abs() < 0.5,
            "{id}: height {} vs {height}",
            node.layout.border_rect.h
        );
        let items = node.effective_children();
        assert!(
            (items[0].layout.border_rect.h - first).abs() < 0.5,
            "{id}: first row {} vs {first}",
            items[0].layout.border_rect.h
        );
        if let Some(second) = second {
            assert!(
                (items[1].layout.border_rect.h - second).abs() < 0.5,
                "{id}: second row {} vs {second}",
                items[1].layout.border_rect.h
            );
        }
    }
    assert!(
        (find_by_id(&doc.root, "empty-limit")
            .unwrap()
            .layout
            .border_rect
            .h
            - 75.0)
            .abs()
            < 0.5
    );
}

#[test]
fn grid_string_api_uses_typed_tracks_and_shared_fractions() {
    use crate::layout::grid::parse_track_sizes;
    for (value, expected) in [
        ("minmax(200px, 1fr) minmax(0px, 1fr)", vec![200.0, 100.0]),
        ("repeat(2, minmax(0px, 0.25fr))", vec![75.0, 75.0]),
        (
            "[start] calc(2em + 10px) [middle] 1fr [end]",
            vec![50.0, 250.0],
        ),
        ("repeat(auto-fill, 100px)", vec![100.0, 100.0, 100.0]),
    ] {
        let actual = parse_track_sizes(value, 300.0, 20.0, 20.0);
        assert_eq!(actual.len(), expected.len(), "{value}: {actual:?}");
        for (actual, expected) in actual.iter().zip(expected) {
            assert!(
                (actual - expected).abs() < 0.5,
                "{value}: {actual} vs {expected}"
            );
        }
    }
}

fn grid_test_rects(html: &str, ids: &[&str]) -> Vec<(String, [f32; 4])> {
    let doc = parse_and_layout(html, 1280.0);
    ids.iter().map(|id| {
        let r = crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().layout.border_rect;
        (id.to_string(), [r.x, r.y, r.w, r.h])
    }).collect()
}

fn assert_grid_sizes(html: &str, expected: &[(&str, [f32; 2])]) {
    let ids: Vec<&str> = expected.iter().map(|(id, _)| *id).collect();
    for ((id, got), (_, want)) in grid_test_rects(html, &ids).into_iter().zip(expected) {
        assert!((got[2] - want[0]).abs() < 0.6 && (got[3] - want[1]).abs() < 0.6,
            "{id}: {got:?} vs Chrome size {want:?}");
    }
}

/// css-grid-2 §6.2: `normal` stretches an item only when it has no preferred
/// aspect ratio and, if replaced, no natural size in that axis; otherwise the
/// item is sized as a block-level box (Chrome 154 sizes in a 300x200 area).
#[test]
fn normal_self_alignment_does_not_stretch_replaced_or_ratio_items() {
    let html = "<!doctype html><style>body{margin:0}.g{display:inline-grid;grid-template:200px / 300px;vertical-align:top}</style>\
        <div class=g><div id=a style='aspect-ratio:2/1'></div></div>\
        <div class=g><div id=b style='aspect-ratio:2/1;height:50px'></div></div>\
        <div class=g><div id=c style='aspect-ratio:1/1;width:50px'></div></div>\
        <div class=g><div id=d style='aspect-ratio:1/1;align-self:stretch'></div></div>\
        <div class=g style='align-items:stretch'><div id=e style='aspect-ratio:1/1'></div></div>\
        <div class=g><svg id=h viewBox='0 0 1 1'></svg></div>\
        <div class=g><svg id=i viewBox='0 0 1 1' style='height:100px'></svg></div>\
        <div class=g><svg id=k width=30></svg></div>\
        <div class=g><canvas id=l width=30 height=10 style='align-self:stretch'></canvas></div>\
        <div class=g style='justify-items:stretch'><canvas id=m width=30 height=10></canvas></div>\
        <div class=g><canvas id=n width=30 height=10 style='align-self:normal;justify-self:normal'></canvas></div>\
        <div class=g><canvas id=s width=30 height=10 style='align-self:stretch;justify-self:stretch'></canvas></div>\
        <div class=g><div id=o></div></div>";
    assert_grid_sizes(html, &[("a", [300.0, 150.0]), ("b", [100.0, 50.0]), ("c", [50.0, 50.0]), ("d", [200.0, 200.0]),
        ("e", [200.0, 200.0]), ("h", [300.0, 300.0]), ("i", [100.0, 100.0]), ("k", [30.0, 150.0]),
        ("l", [600.0, 200.0]), ("m", [300.0, 100.0]), ("n", [30.0, 10.0]), ("s", [300.0, 200.0]), ("o", [300.0, 200.0])]);
}

/// css-grid-1 §6.6: an item's grid area is indefinite while its auto row is
/// sized, so a percentage `min-height` counts as 0 there; the auto row then
/// takes the 7px left by `1px auto 2px` in a 10px grid (Chrome 154, WPT
/// `grid-items/grid-item-percentage-sizes-*`).
#[test]
fn percentage_min_height_counts_as_zero_while_sizing_auto_rows() {
    let html = "<!doctype html><style>body{margin:0}.g{display:inline-grid;height:10px;width:10px;\
        grid:1px auto 2px / 3px auto 4px;place-items:start;vertical-align:top;margin-right:30px}\
        .i{grid-area:2/2}.c{height:30px;width:30px}</style>\
        <div class=g><div id=a class=i style='min-height:100%;height:100%;min-width:100%;width:100%'><div class=c></div></div>\
        <div id=r style='grid-area:2/1;align-self:stretch'></div></div>\
        <div class=g><div id=b class=i style='min-height:100%'><div class=c></div></div></div>\
        <div class=g><div id=c class=i style='min-height:100%;height:100%'><div class=c></div></div></div>\
        <div class=g><div id=d class=i style='min-width:100%;width:100%'><div class=c></div></div></div>\
        <div class=g style='height:auto'><div id=e class=i style='min-height:100%;height:100%'><div class=c></div></div></div>";
    assert_grid_sizes(html, &[("a", [3.0, 7.0]), ("r", [0.0, 7.0]), ("b", [30.0, 30.0]), ("c", [30.0, 7.0]),
        ("d", [3.0, 30.0]), ("e", [30.0, 30.0])]);
}

/// css-grid-2 §9.1: an absolutely positioned descendant whose containing
/// block is a grid container (not a grid item itself) takes its grid area
/// as containing block; an `auto` end line is the padding edge, so
/// `grid-area: 1/1` runs from line 1 to it (Chrome 154, WPT
/// `abspos/positioned-grid-descendant-containing-block-009…015`).
#[test]
fn abspos_grid_descendants_use_their_grid_area() {
    let html = "<!doctype html><style>body{margin:0}.g{position:relative;display:grid;width:200px;height:200px;\
        grid-template-columns:100px 100px;grid-template-rows:100px 100px}.a{position:absolute;background:green}</style>\
        <div class=g style='padding:20px'><div style='grid-area:1/1'><div id=a class=a style='grid-area:1/1;width:50%;height:50%'></div></div></div>\
        <div class=g><div style='grid-area:1/1'><div id=b class=a style='grid-column:1/3;grid-row:1/2;width:50%;height:100%'></div></div></div>\
        <div class=g><div style='grid-area:1/1'><div id=c class=a style='grid-column:2;grid-row:1/3;top:0;left:0;width:100%;height:50%'></div></div></div>\
        <div class=g><div style='grid-area:2/2'><div id=d class=a style='width:50%;height:50%'></div></div></div>";
    let want = [("a", [20.0, 20.0, 110.0, 110.0]), ("b", [0.0, 240.0, 100.0, 100.0]), ("c", [100.0, 440.0, 100.0, 100.0]),
        ("d", [100.0, 740.0, 100.0, 100.0])];
    let ids: Vec<&str> = want.iter().map(|(id, _)| *id).collect();
    for ((id, got), (_, want)) in grid_test_rects(html, &ids).into_iter().zip(want) {
        assert!(got.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.6), "{id}: {got:?} vs Chrome {want:?}");
    }
}

/// Intrinsic column sizing with definite rows (css-grid-1 §6.6, §12.4):
/// a `height: 100%` item in a 50px row resolves against the row, so its 2:1
/// `height: 100%` canvas makes the column 100px; an orthogonal item
/// stretched over a 100px row wraps its two 100px-tall spans into one
/// 100px-wide column; and a `vertical-rl` grid's auto width includes an
/// item's `margin-left: 50%` of its 100px inline size. `.5fr` takes half
/// of the item it holds (§12.7.1). Chrome 154 (WPT `grid-items/grid-item-
/// inline-contribution-001`, `grid-size-with-orthogonal-child-002`,
/// `grid-items-percentage-margins-vertical-rl-001`).
#[test]
fn intrinsic_columns_use_definite_rows_and_fractional_flex() {
    let html = "<!doctype html><style>body{margin:0}.g{display:inline-grid;vertical-align:top;margin-right:10px}</style>\
        <div class=g id=g1 style='grid-template-columns:minmax(0,.5fr);grid-template-rows:minmax(0,.5fr)'>\
        <div style='width:200px;height:200px'></div></div>\
        <div class=g id=g2 style='height:100px;grid-template-rows:50px'><div id=i2 style='height:100%'>\
        <canvas width=20 height=10 style='height:100%;display:block'></canvas></div></div>\
        <div class=g id=g3 style='grid-template-rows:100px'><div style='writing-mode:vertical-lr'>\
        <span style='display:inline-block;inline-size:100px;block-size:50px'></span>\
        <span style='display:inline-block;inline-size:100px;block-size:50px'></span></div></div>\
        <div class=g id=g4 style='writing-mode:vertical-rl;grid-template-columns:100px;height:500px;justify-items:start'>\
        <div id=i4 style='margin-left:50%;width:10px;height:10px'></div><div id=j4 style='width:10px;height:100%'></div></div>";
    let rects = grid_test_rects(html, &["g1", "g2", "i2", "g3", "g4", "i4", "j4"]);
    let size = |i: usize| [rects[i].1[2], rects[i].1[3]];
    assert_eq!(size(0), [100.0, 100.0], "g1");
    assert_eq!(size(1), [100.0, 100.0], "g2");
    assert_eq!(size(2), [100.0, 50.0], "i2");
    assert_eq!(size(3), [100.0, 100.0], "g3");
    assert_eq!(size(4), [70.0, 500.0], "g4");
    let g4x = rects[4].1[0];
    assert_eq!((rects[5].1[0] - g4x, rects[6].1[0] - g4x), (60.0, 0.0), "vertical-rl item offsets");
}

/// `grid-template-areas` only names lines: an inline grid whose items are all
/// auto-placed is as wide as its four 50px columns (Chrome 154: 200px).
#[test]
fn template_areas_with_auto_placed_items_keep_the_track_width() {
    let html = "<!doctype html><style>body{margin:0}.g{display:inline-grid;vertical-align:top;grid-auto-rows:50px;\
        grid-template-columns:[col] 50px [col] 50px [col] 50px [col] 50px;grid-template-areas:'A . . .'}</style>\
        <div class=g id=g><div></div><div></div><div></div><div></div><div id=e style='grid-column:col'></div></div>";
    let rects = grid_test_rects(html, &["g", "e"]);
    assert_eq!([rects[0].1[2], rects[0].1[3]], [200.0, 100.0], "grid");
    assert_eq!([rects[1].1[0], rects[1].1[1], rects[1].1[2]], [0.0, 50.0, 50.0], "item on the first `col` line");
}

/// css-grid-1 §12.1 step 3: an item whose column contribution depends on
/// the row size (a `height: 100%` item holding a square `height: 100%`
/// canvas) is measured again once the rows are sized: the 100px row from
/// the other column makes its column 100px (Chrome 154, WPT
/// `grid-items/grid-item-inline-contribution-002`).
#[test]
fn columns_are_resolved_again_against_the_sized_rows() {
    let html = "<!doctype html><style>body{margin:0}</style>\
        <div style='display:grid;width:0;grid-template:auto / auto auto'>\
        <div id=a style='height:100%'><canvas id=c width=10 height=10 style='height:100%'></canvas></div>\
        <div id=b><div style='height:100px'></div></div></div>";
    let rects = grid_test_rects(html, &["a", "c", "b"]);
    assert_eq!(rects[0].1, [0.0, 0.0, 100.0, 100.0], "item");
    assert_eq!([rects[1].1[2], rects[1].1[3]], [100.0, 100.0], "canvas");
    assert_eq!(rects[2].1[0], 100.0, "second column");
}

/// css-align-3 §6.1: `stretch` (and `normal`) leave an item with an auto
/// margin in that axis unstretched: it is fit-content (or, replaced, sized
/// through its ratio) and the auto margins take the free space (Chrome 154,
/// WPT `alignment/replaced-alignment-with-aspect-ratio-006/007`).
#[test]
fn auto_margins_disable_grid_item_stretch() {
    let html = "<!doctype html><style>body{margin:0}.g{display:grid;grid-template:100px / 300px;width:300px;\
        margin-bottom:10px}.c{width:20px;height:10px}</style>\
        <div class=g><div id=a style='margin-left:auto'><div class=c></div></div></div>\
        <div class=g><div id=b style='margin-top:auto'><div class=c></div></div></div>\
        <div class=g><div id=c style='justify-self:stretch;margin-right:auto;align-self:stretch'><div class=c></div></div></div>\
        <div class=g><canvas id=d width=50 height=50 style='align-self:stretch;justify-self:stretch;margin-right:auto'></canvas></div>\
        <div class=g><canvas id=e width=50 height=50 style='align-self:stretch;justify-self:stretch;margin-bottom:auto'></canvas></div>\
        <div class=g><div id=f style='margin:auto'><div class=c></div></div></div>";
    let want = [("a", [280.0, 0.0, 20.0, 100.0]), ("b", [0.0, 200.0, 300.0, 10.0]), ("c", [0.0, 220.0, 20.0, 100.0]),
        ("d", [0.0, 330.0, 100.0, 100.0]), ("e", [0.0, 440.0, 300.0, 300.0]), ("f", [140.0, 595.0, 20.0, 10.0])];
    let ids: Vec<&str> = want.iter().map(|(id, _)| *id).collect();
    for ((id, got), (_, want)) in grid_test_rects(html, &ids).into_iter().zip(want) {
        assert!(got.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.6), "{id}: {got:?} vs Chrome {want:?}");
    }
}

/// css-grid-1 §7.2.1: while a shrink-to-fit grid's width depends on its
/// tracks, a percentage column counts as `auto`; it then resolves against
/// the resulting width (Chrome 154: 100px grid, columns 40/20/40).
#[test]
fn percentage_columns_count_as_auto_in_the_intrinsic_width() {
    let html = "<!doctype html><style>body{margin:0}.grid{display:grid;float:left;grid-template-columns:auto 20% auto}\
        .grid>div{height:10px}</style><div class=grid id=g><div id=a style='width:20px'></div>\
        <div id=b style='width:20px;grid-column:3'></div><div id=c style='width:60px;grid-column:2'></div></div>";
    let want = [("g", [0.0, 0.0, 100.0, 20.0]), ("a", [0.0, 0.0, 20.0, 10.0]),
        ("b", [60.0, 0.0, 20.0, 10.0]), ("c", [40.0, 10.0, 60.0, 10.0])];
    let ids: Vec<&str> = want.iter().map(|(id, _)| *id).collect();
    for ((id, got), (_, want)) in grid_test_rects(html, &ids).into_iter().zip(want) {
        assert!(got.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.6), "{id}: {got:?} vs Chrome {want:?}");
    }
}

/// css-grid-1 §7.1: template areas extend the explicit grid, so negative
/// lines count from the areas' end, for grid items and positioned
/// descendants alike (Chrome 154; WPT `subgrid/abs-pos-001`).
#[test]
fn template_areas_extend_the_explicit_grid_for_negative_lines() {
    let html = "<!doctype html><style>body{margin:0}.g{display:grid;grid:auto / repeat(3,30px);\
        grid-template-areas:'. . . . .';grid-auto-columns:100px;width:500px;position:relative;place-content:start}</style>\
        <div class=g><div id=a style='grid-column:2/-1;height:10px'></div></div>\
        <div class=g><div><i id=b style='position:absolute;left:0;right:0;grid-column:2/-1;height:10px'></i></div></div>";
    let want = [("a", [30.0, 0.0, 260.0, 10.0]), ("b", [30.0, 10.0, 260.0, 10.0])];
    let ids: Vec<&str> = want.iter().map(|(id, _)| *id).collect();
    for ((id, got), (_, want)) in grid_test_rects(html, &ids).into_iter().zip(want) {
        assert!(got.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.6), "{id}: {got:?} vs Chrome {want:?}");
    }
}

/// css-grid-1 §12.5: a span over `minmax(auto, 0)` tracks grows their base
/// sizes by its minimum contribution (here its 100px of borders, with
/// `min-width: 0`), not its max-content width (WPT `layout-algorithm/
/// grid-intrinsic-track-sizes-min-size-001`; Chrome 154: 100px).
#[test]
fn spans_over_auto_minimum_tracks_size_the_intrinsic_width() {
    let html = "<!doctype html><style>body{margin:0}</style><div id=g style='display:inline-grid;\
        grid-template-columns:minmax(auto,0) minmax(auto,0);height:100px'><div id=t style='grid-column:1/span 2;\
        border-inline:50px solid green;min-width:0'><div style='display:inline-block;width:100px;height:10px'></div></div></div>";
    assert_grid_sizes(html, &[("g", [100.0, 100.0]), ("t", [100.0, 100.0])]);
}

/// css-position-3 §4.1: with both horizontal insets `auto`, an abspos box
/// shrinks into the space from its static position to the containing
/// block's far edge, also when that position lies before its grid area
/// (WPT `abspos/descendant-static-position-003`; Chrome 154).
#[test]
fn auto_inset_abspos_shrinks_from_its_static_position() {
    let html = "<!doctype html><style>body{margin:0}.f{float:left;width:20px;height:40px}</style>\
        <div style='position:relative;display:grid;grid:40px/10px 33px;width:100px;justify-content:end;padding-left:8px'>\
        <div style='padding-left:3px'><div id=a style='position:absolute;grid-column:2/3'><div class=f></div><div class=f></div></div></div></div>\
        <div style='position:relative;width:200px'><div style='padding-left:170px'><div id=b style='position:absolute'>\
        <div class=f></div><div class=f></div></div></div></div>";
    let want = [("a", [68.0, 0.0, 40.0, 40.0]), ("b", [170.0, 40.0, 30.0, 80.0])];
    let ids: Vec<&str> = want.iter().map(|(id, _)| *id).collect();
    for ((id, got), (_, want)) in grid_test_rects(html, &ids).into_iter().zip(want) {
        assert!(got.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.6), "{id}: {got:?} vs Chrome {want:?}");
    }
}

/// css-grid-1 §7.1, §9.1: a grid with no tracks still has line 1 in each
/// axis, at its content box's start, which abspos items can name (WPT
/// `abspos/positioned-grid-items-022`; Chrome 154).
#[test]
fn abspos_items_find_line_one_of_a_trackless_grid() {
    let html = "<!doctype html><style>body{margin:0}#g{display:grid;width:100px;height:100px;position:relative;padding:5px}\
        #g>div{position:absolute;inset:0;width:100%;height:100%}</style>\
        <div id=g><div id=a style='grid-area:1/1/auto/auto'></div><div id=b style='grid-area:auto/auto/1/1'></div></div>";
    let want = [("a", [5.0, 5.0, 105.0, 105.0]), ("b", [0.0, 0.0, 5.0, 5.0])];
    let ids: Vec<&str> = want.iter().map(|(id, _)| *id).collect();
    for ((id, got), (_, want)) in grid_test_rects(html, &ids).into_iter().zip(want) {
        assert!(got.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.6), "{id}: {got:?} vs Chrome {want:?}");
    }
}

/// css-grid-1 §7.2.3.2 with css-sizing-4 §5.1: an auto-width grid counts
/// its `auto-fill` columns against the block-axis limits carried over by
/// `aspect-ratio` (WPT `grid-definition/grid-auto-repeat-aspect-ratio-001`;
/// Chrome 154: 100px square).
#[test]
fn auto_repeat_columns_count_against_ratio_transferred_limits() {
    let html = "<!doctype html><div id=g style='display:inline-grid;aspect-ratio:1/1;min-height:60px;\
        grid-template-columns:repeat(auto-fill,50px)'></div>";
    assert_grid_sizes(html, &[("g", [100.0, 100.0])]);
}

/// CSS 2.1 §11.1.1 / css-overflow-3 §3.3: `body { overflow: hidden }`
/// propagates to the viewport, so the body's used overflow is `visible`: it
/// is no BFC, and a child's top margin collapses through it.
#[test]
fn propagated_body_overflow_is_not_a_formatting_context() {
    for (html_style, body_bfc) in [("", false), ("html{overflow:auto}", true)] {
        let source = format!("<!doctype html><style>{html_style}body{{overflow:hidden;margin:0}}\
            #c{{margin-top:20px;height:10px}}</style><div id=c></div>");
        let doc = parse_and_layout(&source, 400.0);
        let body = crate::dom::query_selector(&doc.root, "body").unwrap();
        let child = crate::dom::query_selector(&doc.root, "#c").unwrap();
        assert_eq!(body.layout.overflow_to_viewport, !body_bfc, "{html_style}");
        assert_eq!(body.used_overflow().1 == Overflow::Visible, !body_bfc, "{html_style}");
        let expected_body_y = if body_bfc { 0.0 } else { 20.0 };
        assert_eq!((body.layout.border_rect.y, child.layout.border_rect.y), (expected_body_y, 20.0),
            "{html_style}");
    }
}

/// css-grid-2 §9: a subgrid's line-name list takes integer and `auto-fill`
/// repeats. `auto-fill` repeats as often as the fixed name sets leave room
/// for in the span's lines; names past the last line are ignored (the
/// expected names are the comments in WPT `subgrid/repeat-auto-fill-001`).
#[test]
fn subgrid_line_name_repeats_fill_the_span() {
    for (list, expected) in [
        ("repeat(auto-fill, [y]) [z] [z] [z] [z] [z]", "z z z z z"),
        ("[x] [x] repeat(auto-fill, [y]) [z] [z] [z]", "x x z z z"),
        ("[x] [x] [x] [x] [x] repeat(auto-fill, [y]) [z] [z]", "x x x x x"),
        ("repeat(auto-fill, [y]) [z] [z] [z] [z]", "y z z z z"),
        ("[x] [x] repeat(auto-fill, [y]) [z]", "x x y y z"),
        ("[x] repeat(auto-fill, [y]) [z]", "x y y y z"),
        ("repeat(auto-fill, [y])", "y y y y y"),
        ("[x] repeat(auto-fill, [y]) repeat(100, [z])", "x z z z z"),
        ("repeat(100, [x]) repeat(auto-fill, [y])", "x x x x x"),
        ("repeat(2, [x] [y]) [z]", "x y x y z"),
    ] {
        let source = format!("<!doctype html><style>body{{margin:0}}\
            #g{{display:grid;grid-auto-columns:15px}}\
            #s{{display:grid;grid-column:3 / span 4;grid-template-columns:subgrid {list}}}</style>\
            <div id=g><div id=s></div></div>");
        let doc = parse_and_layout(&source, 400.0);
        let s = crate::dom::query_selector(&doc.root, "#s").unwrap();
        assert!(s.style.layout.subgrid_columns, "{list}");
        let names = crate::layout::grid::subgrid_axis_line_names_for_test(&s.style, 0, 4);
        let actual = (0..5).map(|line| {
            let mut at: Vec<&str> = names.iter().filter(|(_, lines)| lines.contains(&line))
                .map(|(name, _)| name.as_str()).collect();
            at.sort();
            at.join(",")
        }).collect::<Vec<_>>().join(" ");
        assert_eq!(actual, expected, "{list}");
    }
    // An invalid repeat inside the list makes the declaration invalid.
    for invalid in ["subgrid repeat(auto-fill, [a]) repeat(auto-fill, [b])", "subgrid repeat(2, 10px)",
        "subgrid repeat(0, [a])"] {
        assert!(crate::css::grid_parse::parse_track_list_checked(invalid).is_none(), "{invalid}");
    }
}

/// css-grid-2 §9: the subgrid's own `column-gap` replaces the parent's
/// inside it, each gutter stays centred on the parent's, and the edge
/// tracks lose the subgrid's margin, border and padding (WPT
/// `subgrid/grid-gap-*`).
#[test]
fn subgrid_columns_use_their_own_gap_and_edges() {
    let source = "<!doctype html><style>body{margin:0}\
        #g{display:grid;grid-template-columns:100px 100px 100px;column-gap:20px;width:340px}\
        #s{display:grid;grid-column:1 / 4;grid-template-columns:subgrid;column-gap:10px;padding:0 5px;height:10px}\
        #s>div{height:10px}</style>\
        <div id=g><div id=s><div id=a></div><div id=b></div><div id=c></div></div></div>";
    let doc = parse_and_layout(source, 400.0);
    let rect = |id: &str| crate::dom::query_selector(&doc.root, id).unwrap().layout.border_rect;
    // Parent columns sit at 0, 120 and 240. Gutters are 10px, centred on the
    // parent's (110..120 becomes 115..125 minus 5 on each side).
    assert_eq!((rect("#a").x, rect("#a").w), (5.0, 100.0));
    assert_eq!((rect("#b").x, rect("#b").w), (115.0, 110.0));
    assert_eq!((rect("#c").x, rect("#c").w), (235.0, 100.0));
}

/// css-grid-2 §9: a column subgrid's items size the parent's columns, with
/// the subgrid's padding as extra margin on its edge items and half the gap
/// difference on items beside an inner gutter. A nested column subgrid
/// shares the same tracks and passes its items up.
#[test]
fn column_subgrid_items_size_the_parent_columns() {
    let source = "<!doctype html><style>body{margin:0}\
        #g{display:inline-grid;grid-template-columns:auto auto auto;column-gap:20px}\
        #s{display:grid;grid-column:1 / 4;grid-template-columns:subgrid;column-gap:10px;padding:0 7px}\
        #n{display:grid;grid-column:2 / 4;grid-template-columns:subgrid}\
        i{display:block;height:10px}</style>\
        <div id=g><div id=s><i id=a style='width:50px'></i>\
        <div id=n><i id=b style='width:60px'></i><i id=c style='width:30px'></i></div></div></div>";
    let doc = parse_and_layout(source, 800.0);
    let rect = |id: &str| crate::dom::query_selector(&doc.root, id).unwrap().layout.border_rect;
    // Column 1: 7 + 50 - 5 = 52. Column 2: 60 - 5 - 5 = 50. Column 3: 30 - 5 + 7 = 32.
    assert_eq!(rect("#g").w, 52.0 + 50.0 + 32.0 + 40.0);
    assert_eq!((rect("#a").x, rect("#a").w), (7.0, 50.0));
    assert_eq!((rect("#b").x, rect("#b").w), (67.0, 60.0));
    assert_eq!((rect("#c").x, rect("#c").w), (137.0, 30.0));
}

/// css-grid-2 §9: a row subgrid's columns are a standalone axis sized by
/// the whole grid algorithm (WPT `subgrid/standalone-axis-size-001`), and
/// a subgridded axis has no implicit tracks: an item past the span clamps
/// into it.
#[test]
fn row_subgrid_sizes_its_standalone_columns_and_clamps_rows() {
    let source = "<!doctype html><style>body{margin:0}\
        #g{display:grid;grid-template-rows:40px 60px;grid-template-columns:200px}\
        #s{display:grid;grid-row:1 / 3;grid-template-rows:subgrid;width:min-content;\
            grid-template-columns:auto auto;align-items:start;justify-self:start}\
        i{display:block;height:10px}</style>\
        <div id=g><div id=s><i id=a style='width:30px'></i><i id=b style='width:50px'></i>\
        <i id=c style='width:20px;grid-column:1;grid-row:5'></i></div></div>";
    let doc = parse_and_layout(source, 400.0);
    let rect = |id: &str| crate::dom::query_selector(&doc.root, id).unwrap().layout.border_rect;
    assert_eq!((rect("#s").w, rect("#s").h), (80.0, 100.0));
    assert_eq!((rect("#a").x, rect("#b").x), (0.0, 30.0));
    // `grid-row: 5` clamps to the last of the two subgridded rows.
    assert_eq!((rect("#c").x, rect("#c").y), (0.0, 40.0));
}

/// css-grid-2 §9.1: a grid item forced to establish an independent
/// formatting context (layout containment here) is no subgrid; its
/// `subgrid` rows behave as `none` (WPT `subgrid/independent-formatting-context`).
#[test]
fn contained_grid_items_are_not_subgrids() {
    let source = "<!doctype html><style>body{margin:0}\
        #g{display:grid;grid-template-rows:30px 70px;width:100px}\
        #s{display:grid;grid-template-rows:subgrid;grid-row:1 / 3;height:100px;align-content:start}\
        #f{grid-row:2;height:10px}</style>\
        <div id=g><div id=s style='contain:layout'><div id=f></div></div></div>";
    let doc = parse_and_layout(source, 400.0);
    let f = crate::dom::query_selector(&doc.root, "#f").unwrap().layout.border_rect;
    // As a subgrid, row 2 would start at the parent's 30px; as a plain grid
    // its implicit rows pack at the top and the empty first one is 0px.
    assert_eq!(f.y, 0.0);
    let s = crate::dom::query_selector(&doc.root, "#s").unwrap();
    assert!(!s.style.layout.subgrid_rows);
}

/// css-grid-2 §9: a subgrid gap wider than the parent's leaves a negative
/// share for a 0px parent track; the item beside that gutter still sits
/// half the gap difference past the parent's line (WPT `subgrid/grid-gap-010`).
#[test]
fn subgrid_gap_wider_than_an_empty_parent_track_keeps_line_positions() {
    let source = "<!doctype html><style>body{margin:0}</style>\
        <div id=g style='display:grid;grid-template-columns:auto 200px;width:200px'>\
        <div id=s style='display:grid;grid-template-columns:subgrid;gap:100px;grid-column:span 2'>\
        <div id=i style='width:100px;height:100px;grid-column:2'></div></div></div>";
    let doc = parse_and_layout(source, 400.0);
    let rect = |id: &str| crate::dom::query_selector(&doc.root, id).unwrap().layout.border_rect;
    assert_eq!((rect("#s").x, rect("#s").w, rect("#i").x), (0.0, 200.0, 50.0));
}

/// css-position-3 §3.1 with css-grid-1 §9: a relatively positioned grid
/// item's percentage insets resolve against its grid area, whose height is
/// definite: `top: 50%` in a 40px row moves it 20px, not half the width.
#[test]
fn relative_grid_item_percentage_top_uses_the_area_height() {
    let source = "<!doctype html><style>body{margin:0}</style>\
        <div style='display:grid;grid-template-columns:200px 100px;grid-template-rows:40px'>\
        <div id=a style='position:relative;top:50%;left:10%;height:10px'></div></div>";
    let doc = parse_and_layout(source, 400.0);
    let a = crate::dom::query_selector(&doc.root, "#a").unwrap().layout.border_rect;
    assert_eq!((a.x, a.y), (20.0, 20.0));
}

/// css-grid-1 §11 note: a stretched grid item's height is definite, so a
/// percentage height inside it resolves even when stretching leaves the
/// item at its content height (WPT css-flexbox `dynamic-grid-flex-abspos`).
#[test]
fn stretched_grid_item_gives_percentage_children_a_definite_height() {
    let source = "<!doctype html><style>body{margin:0}</style><div style='display:grid'>\
        <div style='display:flex'><div style='height:20px;width:5px'></div>\
        <div id=p style='height:50%;width:5px'></div></div></div>";
    let doc = parse_and_layout(source, 400.0);
    assert_eq!(crate::dom::query_selector(&doc.root, "#p").unwrap().layout.border_rect.h, 10.0);
}

/// css-grid-1 §11 note: a stretched grid item's height is definite, so a
/// relatively positioned child's percentage `top` resolves against it (WPT
/// css-grid `relative-grandchild`).
#[test]
fn stretched_grid_item_resolves_percentage_top_of_relative_child() {
    let source = "<!doctype html><style>body{margin:0}</style>\
        <div style='display:grid;width:100px;height:100px'><div>\
        <div id=r style='position:relative;height:100px;top:-50%'></div></div></div>";
    let doc = parse_and_layout(source, 400.0);
    assert_eq!(crate::dom::query_selector(&doc.root, "#r").unwrap().layout.border_rect.y, -50.0);
}

/// css-grid-1 §7.2.3.2, css-grid-2 §9: a subgrid inside a parent whose
/// empty `auto-fit` rows collapsed inherits only the names of its own lines:
/// the `[x y]` line of the collapsed track before it is not its start line
/// (WPT `subgrid/parent-repeat-auto-fit-002`).
#[test]
fn subgrid_after_collapsed_auto_fit_tracks_keeps_its_own_line_names() {
    let source = "<!doctype html><style>body{margin:0}\
        #g{display:grid;width:50px;height:50px;grid-template-columns:repeat(auto-fit,10px);\
        grid-template-rows:[x] 2px [x] repeat(auto-fit,[y] 10px) [z] 1px [z]}\
        #s{display:grid;grid:subgrid/subgrid;grid-column:1/-1;grid-row:3/span 4}</style>\
        <div id=g><div id=s><div id=a style='grid-row:y 2'></div><div id=b style='grid-row:x'></div></div></div>";
    let doc = parse_and_layout(source, 400.0);
    let rect = |id: &str| crate::dom::query_selector(&doc.root, id).unwrap().layout.border_rect;
    // Rows: 2px, the collapsed y track, y 10px ×3 (the subgrid's first
    // three), 1px. `y 2` is the subgrid's second line; `x` names no line of
    // the subgrid, so it clamps to the last track.
    assert_eq!((rect("#s").y, rect("#s").h), (2.0, 31.0));
    assert_eq!((rect("#a").x, rect("#a").y, rect("#a").h), (0.0, 12.0, 10.0));
    assert_eq!((rect("#b").x, rect("#b").y, rect("#b").h), (0.0, 32.0, 1.0));
}

/// css-grid-2 §9: definite lines past a subgridded axis clamp into it
/// before auto-placement, so a later column-locked item does not overlap a
/// clamped one (WPT `subgrid/repeat-auto-fill-001`, `placement-implicit-001`).
#[test]
fn subgrid_clamps_definite_lines_before_auto_placement() {
    let source = "<!doctype html><style>body{margin:0}\
        #g{display:inline-grid;grid-auto-columns:15px}\
        #s{display:grid;grid-template-columns:subgrid;grid-column:1/span 4;grid-auto-rows:8px}</style>\
        <div id=g><div id=s><div id=a style='grid-column:6'></div><div id=b style='grid-column:4'></div></div></div>";
    let doc = parse_and_layout(source, 400.0);
    let rect = |id: &str| crate::dom::query_selector(&doc.root, id).unwrap().layout.border_rect;
    // Relative to the inline grid, whose line position follows its first
    // item's synthesized baseline (css-grid-1 §10.10).
    let top = rect("#g").y;
    assert_eq!((rect("#a").x, rect("#a").y - top), (45.0, 0.0));
    assert_eq!((rect("#b").x, rect("#b").y - top), (45.0, 8.0));
}

/// css-sizing-3 §5.1: a `width: min-content` grid item contributes its
/// min-content width to a max-content column (WPT
/// `subgrid/standalone-axis-size-005`). css-grid-1 §6.6: a percentage
/// width caps the content-based minimum, resolved against zero while the
/// column is sized (`standalone-axis-size-004`).
#[test]
fn keyword_and_percentage_widths_shape_grid_item_contributions() {
    let source = "<!doctype html><style>body{margin:0}\
        #g{display:grid;width:max-content;grid-template-columns:minmax(min-content,max-content)}\
        #i{width:min-content;font-size:0}#i>b{display:inline-block;width:100px;height:50px}\
        #h{display:inline-grid;grid-template:100px/minmax(auto,100px)}#p{width:100%}</style>\
        <div id=g><div id=i><b></b><b></b></div></div>\
        <div id=h><div id=p><div style='width:200px'></div></div></div>";
    let doc = parse_and_layout(source, 800.0);
    let rect = |id: &str| crate::dom::query_selector(&doc.root, id).unwrap().layout.border_rect;
    assert_eq!((rect("#g").w, rect("#i").h), (100.0, 100.0));
    assert_eq!((rect("#h").w, rect("#p").w), (100.0, 100.0));
}

/// css-grid-2 §9: a row subgrid contributes to the parent's rows through
/// its items and edges only, not as one spanning item (WPT
/// `subgrid/grid-gap-002`).
#[test]
fn row_subgrid_does_not_contribute_its_own_height() {
    let source = "<!doctype html><style>body{margin:0}\
        #g{display:grid;grid-template-rows:repeat(3,auto);place-content:start}\
        #s{display:grid;grid:subgrid/auto;grid-row:1/span 3;row-gap:10px}\
        #s>div{height:20px}</style>\
        <div id=g><div id=s><div></div><div></div></div></div>";
    let doc = parse_and_layout(source, 400.0);
    let rect = |id: &str| crate::dom::query_selector(&doc.root, id).unwrap().layout.border_rect;
    // Rows: 20 + 5 and 5 + 20 + 5 (items beside a gutter carry half the
    // gap difference); the empty last row gets nothing.
    assert_eq!(rect("#g").h, 55.0);
}

/// css-grid-2 §9: a subgrid whose direction differs from its parent's takes
/// the parent's columns in reverse, with the line names reversed too (WPT
/// `subgrid/line-names-012`, `repeat-auto-fill-004`).
#[test]
fn reversed_direction_subgrid_takes_columns_in_reverse() {
    let source = "<!doctype html><style>body{margin:0}\
        #g{display:grid;grid-template-columns:[p] 10px 20px 30px;width:60px}\
        #s{display:grid;grid-template-columns:subgrid;grid-column:1/4;direction:rtl}</style>\
        <div id=g><div id=s><div id=a style='height:5px'></div><div id=b style='grid-column:p;height:5px'></div></div></div>";
    let doc = parse_and_layout(source, 400.0);
    let rect = |id: &str| crate::dom::query_selector(&doc.root, id).unwrap().layout.border_rect;
    // Subgrid column 1 is the parent's right 30px column; parent line `p`
    // (its left edge) is the subgrid's last line, so `p` starts there and
    // clamps into the last (leftmost, 10px) track.
    assert_eq!((rect("#a").x, rect("#a").w), (30.0, 30.0));
    assert_eq!((rect("#b").x, rect("#b").w), (0.0, 10.0));
}

/// css-grid-1 §8.5 step 2 inside a row subgrid: an item locked to the
/// subgrid's second row contributes to the parent's second row (WPT
/// `subgrid/overflow-hidden-does-not-prohibit-subgrid`).
#[test]
fn row_subgrid_row_locked_item_sizes_its_own_row() {
    let source = "<!doctype html><style>body{margin:0}\
        #g{display:grid;width:200px;grid-template:auto auto/100px 100px}\
        #s{grid-row:span 2;grid-column:2;display:grid;grid-template-rows:subgrid;overflow:hidden}\
        #i{width:50px;height:50px;grid-row:2}</style>\
        <div id=g><div id=s><div id=i></div></div></div>";
    let doc = parse_and_layout(source, 400.0);
    let rect = |id: &str| crate::dom::query_selector(&doc.root, id).unwrap().layout.border_rect;
    assert_eq!((rect("#g").h, rect("#s").h, rect("#i").y), (50.0, 50.0, 0.0));
}

/// css-grid-2 §9: baseline-aligned items of a row subgrid share the
/// parent's baseline groups (WPT `subgrid/subgrid-baseline-*`): a small
/// parent item moves down to the large subgrid item's baseline.
#[test]
fn row_subgrid_items_share_the_parent_row_baseline() {
    let source = "<!doctype html><style>body{margin:0}\
        #g{display:grid;grid:auto auto/auto auto;place-items:baseline start}\
        #s{display:grid;grid:subgrid/auto;grid-row:1/span 2;grid-column:2;place-items:inherit}\
        #y{grid-area:2/1;font-size:10px;line-height:1}#x{grid-row:2;font-size:40px;line-height:1}</style>\
        <div id=g><div id=y>a</div><div id=s><div id=x>a</div></div></div>";
    let doc = parse_and_layout(source, 400.0);
    let rect = |id: &str| crate::dom::query_selector(&doc.root, id).unwrap().layout.border_rect;
    let (x, y) = (rect("#x"), rect("#y"));
    // Both bottoms sit near the shared baseline: `#y` is pushed down by
    // about 3/4 of the 30px ascent difference.
    assert!(y.y > x.y + 15.0, "x {x:?} y {y:?}");
    assert!((y.y + y.h - (x.y + x.h)).abs() < 8.0, "x {x:?} y {y:?}");
}

/// css-grid-1 §8.5 in the intrinsic column pass: a row-locked item with an
/// auto column (step 2) and a column-locked item spanning two auto rows both
/// size an inline grid's columns (WPT
/// `subgrid/overflow-hidden-does-not-prohibit-subgrid`).
#[test]
fn intrinsic_columns_place_row_locked_and_row_spanning_items() {
    let source = "<!doctype html><style>body{margin:0}\
        .g{display:inline-grid;grid-template:auto auto/auto auto}.g>div{width:50px;height:50px}</style>\
        <div class=g id=a><div style='grid-row:1'></div><div style='grid-row:span 2;grid-column:2'></div></div><br>\
        <div class=g id=c><div style='grid-row:1'></div><div style='grid-column:2'></div></div>";
    let doc = parse_and_layout(source, 800.0);
    let rect = |id: &str| crate::dom::query_selector(&doc.root, id).unwrap().layout.border_rect;
    assert_eq!(rect("#a").w, 100.0);
    assert_eq!(rect("#c").w, 100.0);
}

/// css-align-3 §8.3, css-grid-2 §9: a row subgrid's percentage `row-gap`
/// refers to its content height, the span of its parent rows, not its
/// width (WPT `subgrid/grid-gap-003`; Chrome 154: `10%` of 100px is 10px,
/// half of it taken from each track beside a gutter).
#[test]
fn row_subgrid_percentage_gap_uses_its_height() {
    let source = "<!doctype html><style>body{margin:0}\
        #g{display:grid;grid-template-rows:20px 30px 50px;grid-template-columns:100px}\
        #s{display:grid;grid-row:1/4;grid-template-rows:subgrid;row-gap:10%;width:200px}</style>\
        <div id=g><div id=s><div id=a></div><div id=b></div><div id=c></div></div></div>";
    let doc = parse_and_layout(source, 400.0);
    let rect = |id: &str| crate::dom::query_selector(&doc.root, id).unwrap().layout.border_rect;
    assert_eq!([rect("#a").y, rect("#a").h, rect("#b").y, rect("#b").h, rect("#c").y, rect("#c").h],
        [0.0, 15.0, 25.0, 20.0, 55.0, 45.0]);
}


/// css-grid-1 §9.1: an absolutely positioned descendant of a subgrid whose
/// containing block is an ancestor grid takes that grid's lines; names that
/// only the subgrid has are unknown there, so the box spans the padding box
/// and its `auto` block insets keep its static position inside the subgrid
/// (WPT `subgrid/line-names-007`; Chrome 154).
#[test]
fn abspos_in_subgrid_resolves_against_the_ancestor_grid_with_static_block_position() {
    let source = "<!doctype html><style>body{margin:0;font:12px/1 monospace}\
        .g{position:relative;display:grid;grid:10px/repeat(10,30px);grid-auto-rows:20px;border:1px solid;padding:1px 2px}\
        .s{display:grid;grid-column:2/span 2;grid:auto/subgrid;padding:4px 33px 1px 10px;border:3px solid}\
        x{position:absolute;left:0;right:0;height:5px}</style>\
        <div class=g><n style='grid-row:1'></n><div class=s style=\"grid-template-areas:'. a a a a'\"><x id=x1 style='grid-column:a-end -1'></x></div></div>\
        <div class=g><n style='grid-row:1'></n><div class=s style='grid-template-columns:subgrid [a]'><x id=x2 style='grid-column:a -1'></x></div></div>\
        <div class=g><n style='grid-row:1'></n><div class=s><x id=x3></x></div></div>";
    let doc = parse_and_layout(source, 1280.0);
    let rect = |id: &str| crate::dom::query_selector(&doc.root, id).unwrap().layout.border_rect;
    for (id, y) in [("#x1", 9.0), ("#x2", 23.0), ("#x3", 37.0)] {
        let r = rect(id);
        assert_eq!([r.x, r.y, r.w], [1.0, y, 1278.0], "{id}");
    }
}

/// css-grid-1 §9.1, css-grid-2 §9: absolutely positioned children of a
/// relatively positioned subgrid take their area from the subgrid's own
/// lines, at its final position, and the subgrid still spans its parent
/// columns when an edge is wider than its track (WPT `subgrid/abs-pos-002`,
/// whose reference puts line 3 at 57px from the padding edge; Chrome 154
/// gives 57.75 and a 47.75px area for 3/5, so the WPT reference is followed).
#[test]
fn abspos_children_of_a_relative_subgrid_use_its_lines() {
    let source = "<!doctype html><style>body{margin:0}\
        .g{display:grid;grid:repeat(2,auto)/repeat(10,30px);border:1px solid;padding:1px 2px}\
        .s{position:relative;display:grid;grid:auto/subgrid;grid-column:2/span 8;grid-row:2;\
        padding:4px 33px 1px 10px;border:3px solid;min-height:12px}\
        x{position:absolute;top:0;bottom:0;left:0;right:0}</style>\
        <div class=g><i style='grid-row:1;height:10px'></i><div class=s id=s1><x id=x1 style='grid-column:3/5'></x></div></div>\
        <div class=g><i style='grid-row:1;height:10px'></i><div class=s id=s2><x id=x2 style='grid-column:auto/3'></x></div></div>";
    let doc = parse_and_layout(source, 800.0);
    let rect = |id: &str| crate::dom::query_selector(&doc.root, id).unwrap().layout.border_rect;
    for (id, want) in [("#s1", [33.0, 12.0, 240.0, 23.0]), ("#x1", [93.0, 15.0, 60.0, 17.0]),
        ("#s2", [33.0, 49.0, 240.0, 23.0]), ("#x2", [36.0, 52.0, 57.0, 17.0])] {
        let r = rect(id);
        assert!([r.x, r.y, r.w, r.h].iter().zip(want).all(|(a, b)| (a - b).abs() < 1.0), "{id}: {r:?} vs {want:?}");
    }
}

/// css-grid-1 §7.2: a relative-length track (`1em`) is a fixed breadth, so a
/// shrink-to-fit grid is its tracks and gaps wide, not its widest item, and
/// an auto track grows for an auto-placed item spanning it (WPT
/// `subgrid/grid-gap-004-ref`; Chrome 154: 176px and 190px).
#[test]
fn relative_length_tracks_and_auto_spans_size_an_inline_grid() {
    let source = "<!doctype html><style>body{margin:0}</style>\
        <div id=a style='display:inline-grid;font-size:16px;grid:100px 1em/100px 1em;gap:60px'><i style='grid-area:2/2'>c</i></div>\
        <div id=b style='display:inline-grid;grid:100px auto/100px auto;gap:20px;border:3px solid'>\
        <div style='grid-area:span 2/span 2;display:grid;font-size:24px;grid:100px 1em/100px 1em;gap:60px'><i style='grid-area:2/2'></i></div></div>";
    let doc = parse_and_layout(source, 800.0);
    let width = |id: &str| crate::dom::query_selector(&doc.root, id).unwrap().layout.border_rect.w;
    assert!((width("#a") - 176.0).abs() < 0.5, "a: {}", width("#a"));
    assert!((width("#b") - 190.0).abs() < 0.5, "b: {}", width("#b"));
}

/// A placed item's percentage `max-height` cannot change its width, so the
/// grid's intrinsic width still comes from its tracks: a 100px column gives a
/// 100px flex item (WPT `grid-items/grid-item-overflow-auto-max-height-
/// percentage`; Chrome 154).
#[test]
fn percentage_max_height_item_keeps_the_grid_intrinsic_width() {
    let source = "<!doctype html><style>body{margin:0}</style><div style='display:flex'>\
        <div id=g style='display:grid;grid-template-columns:100px;grid-template-rows:50px 1fr;overflow:hidden'>\
        <div></div><div style='grid-row:2/3;overflow:auto;max-height:100%'><div style='height:400px'></div></div></div></div>";
    let doc = parse_and_layout(source, 800.0);
    let r = crate::dom::query_selector(&doc.root, "#g").unwrap().layout.border_rect;
    assert!((r.w - 100.0).abs() < 0.5, "{r:?}");
}

/// css-grid-2 §9.3: a named area that only partly overlaps a subgrid gives
/// it the area's implicit lines at its first and last lines (WPT
/// `subgrid/line-names-005`).
#[test]
fn partly_overlapping_area_names_clamp_to_the_subgrid() {
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}</style>\
        <div style='display:grid;grid-template-columns:repeat(10,50px);grid-template-areas:\"a a a a a a a a a a\"'>\
        <div style='display:grid;grid-template-columns:subgrid;grid-column:6 / span 5;grid-row:2'>\
        <div id=x style='grid-column:a'>x</div></div></div>", 800.0);
    let x = crate::dom::query_selector(&doc.root, "#x").unwrap().layout.border_rect;
    assert_eq!((x.x, x.w), (250.0, 250.0), "{x:?}");
}

/// A vertical-rl `overflow: scroll` subgrid starts its own (x) axis beside
/// its vertical scrollbar, as a block scroller does (WPT
/// `subgrid/scrollbar-gutter-001`).
#[test]
fn vertical_scroll_subgrid_keeps_items_clear_of_its_scrollbar() {
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}</style>\
        <div style='display:inline-grid;inline-size:75px;writing-mode:vertical-rl'>\
        <div id=s style='display:grid;grid:auto / subgrid;block-size:75px;overflow:scroll'>\
        <div id=i style='inline-size:50px;block-size:50px'></div></div></div>", 800.0);
    let s = crate::dom::query_selector(&doc.root, "#s").unwrap();
    let i = crate::dom::query_selector(&doc.root, "#i").unwrap().layout.border_rect;
    let right = s.layout.border_rect.right();
    assert!(i.right() <= right - 1.0, "item under the bar: {i:?} in {:?}", s.layout.border_rect);
}

/// css-grid-1 §8.5 step 4, column flow: the cursor moves down the rows of
/// the implicit grid, which the items placed in steps 1 and 2 extend, before
/// it opens a new column. Only the explicit row tracks used to count, so a
/// grid without a row template put every auto item in a new column; a
/// vertical grid, laid out transposed, places its auto items the same way
/// (WPT `alignment/self-baseline/grid-self-baseline-two-dimensional`:
/// Chrome 154 fills row 4 of a vertical-lr grid left to right).
#[test]
fn column_flow_cursor_runs_down_the_rows_placed_items_opened() {
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}\
        #g{display:grid;grid-auto-flow:column;grid-auto-columns:10px;grid-auto-rows:10px}\
        #g>div{width:10px;height:10px}</style>\
        <div id=g><div style='grid-column:1;grid-row:1'></div><div style='grid-column:1;grid-row:2'></div>\
        <div style='grid-column:1;grid-row:3'></div><div id=a></div><div id=b></div><div id=c></div>\
        <div id=d></div></div>\
        <div id=v style='display:grid;writing-mode:vertical-lr;grid-auto-columns:10px;grid-auto-rows:10px'>\
        <div style='grid-column:1;grid-row:1'></div><div style='grid-column:2;grid-row:1'></div>\
        <div style='grid-column:3;grid-row:1'></div><div id=e></div><div id=f></div><div id=h></div>\
        <div id=i></div></div>", 400.0);
    let rect = |id: &str| crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().layout.border_rect;
    // Column 2 holds rows 1–3, then column 3 starts.
    assert_eq!((rect("a").x, rect("a").y), (10.0, 0.0));
    assert_eq!((rect("b").x, rect("b").y), (10.0, 10.0));
    assert_eq!((rect("c").x, rect("c").y), (10.0, 20.0));
    assert_eq!((rect("d").x, rect("d").y), (20.0, 0.0));
    // The vertical grid's row flow runs down its logical columns (y) before
    // opening a logical row (x): row 2 is filled top to bottom.
    let top = rect("v").y;
    assert_eq!((rect("e").x, rect("e").y - top), (10.0, 0.0));
    assert_eq!((rect("f").x, rect("f").y - top), (10.0, 10.0));
    assert_eq!((rect("h").x, rect("h").y - top), (10.0, 20.0));
    assert_eq!((rect("i").x, rect("i").y - top), (20.0, 0.0));
}

/// css-grid-1 §7.2.3.2: with only a definite minimum, `auto-fill` repeats
/// the fewest times that reach it. A shrink-to-fit inline or floated grid
/// with `min-width: 60%` of a 100px block resolves that minimum against
/// the block (WPT `grid-definition/grid-auto-repeat-dynamic-001`, Chrome
/// 154: two 50px columns make a 100px grid, not one column in a 60px one).
#[test]
fn percentage_min_width_of_a_shrink_to_fit_grid_bounds_its_auto_repetitions() {
    let doc = crate::tests::harness::parse_and_layout("<!doctype html><body style='margin:0'>\
        <div style='width:100px'><div id=a style='display:inline-grid;min-width:60%;height:20px;\
        grid-template-columns:repeat(auto-fill,50px)'></div></div>\
        <div style='width:100px'><div id=b style='float:left;display:grid;min-width:60%;height:20px;\
        grid-template-columns:repeat(auto-fill,50px)'></div></div>", 800.0);
    for id in ["a", "b"] {
        let r = find_by_id(&doc.root, id).unwrap().layout.border_rect;
        assert!((r.w - 100.0).abs() < 0.5, "#{id}: {r:?}");
    }
}

/// css-sizing-4 §5.1: an auto-height grid with `aspect-ratio` has the
/// height its width transfers, so its `auto-fill` rows fit that height
/// instead of reaching the `min-height` (WPT grid-lanes `track-sizing/
/// auto-repeat/row-auto-repeat-003`; Chrome 154: a 1/1 inline grid 60px
/// wide from `min-height: 60px` holds one 50px row and stays 60px tall).
#[test]
fn aspect_ratio_height_fits_the_auto_repeated_rows() {
    let doc = crate::tests::harness::parse_and_layout("<!doctype html><body style='margin:0'>\
        <div id=a style='display:inline-grid;aspect-ratio:1/1;min-height:60px;\
        grid-template-rows:repeat(auto-fill,50px)'></div>", 800.0);
    let r = find_by_id(&doc.root, "a").unwrap().layout.border_rect;
    assert!((r.w - 60.0).abs() < 0.5 && (r.h - 60.0).abs() < 0.5, "{r:?}");
}

/// Under a min-content constraint, an item spanning a flexible track and a
/// fixed one contributes only its minimum (zero for `min-width: auto`,
/// css-grid-2 §6.6), so the `1fr` column stays empty and the grid is as
/// wide as its 30px column; under max-content the fraction takes the rest
/// (WPT `grid-flex-spanning-items-001`; Chrome 154: 50px and 320px wide
/// with 10px borders).
#[test]
fn min_content_grid_ignores_a_spanning_items_contribution_across_a_flexible_track() {
    let doc = crate::tests::harness::parse_and_layout("<!doctype html><body style='margin:0'>\
        <div id=a style='display:grid;grid-template-columns:1fr 30px;border:10px solid;width:min-content'>\
        <div style='grid-column:1/span 2'><div style='width:300px;height:50px'></div></div></div>\
        <div id=b style='display:grid;grid-template-columns:1fr 30px;border:10px solid;width:max-content'>\
        <div style='grid-column:1/span 2'><div style='width:300px;height:50px'></div></div></div>\
        <div id=c style='display:grid;grid-template-columns:1fr 30px;border:10px solid;width:min-content'>\
        <div style='grid-column:1/span 2'><div style='width:300px;height:50px'></div></div>\
        <div style='width:100px'></div></div>", 800.0);
    let widths: Vec<f32> = ["a", "b", "c"].iter().map(|id| find_by_id(&doc.root, id).unwrap().layout.border_rect.w).collect();
    assert_eq!(widths.iter().map(|w| w.round()).collect::<Vec<_>>(), vec![50.0, 320.0, 150.0], "{widths:?}");
}

/// css-grid-2 §6.6: an automatic minimum in a row whose maximum is fixed clamps
/// the item's content to that maximum but keeps its margins, padding and a
/// specified height (WPT `grid-minimum-size-grid-items-022/023`, Chrome 154).
#[test]
fn fixed_maximum_rows_clamp_only_the_content_of_an_automatic_minimum() {
    let doc = crate::tests::harness::parse_and_layout("<!doctype html><style>body{margin:0}\
        .grid{display:grid;width:50px;height:50px;grid-template-columns:25px 25px;grid-template-rows:minmax(auto,0px)}\
        </style>\
        <div class=grid id=a><div style='height:10px'>X</div><div></div></div>\
        <div class=grid id=c><div style='margin:5px 0'></div><div></div></div>\
        <div class=grid id=e><div style='padding:5px 0;writing-mode:vertical-lr'></div><div></div></div>\
        <div class=grid id=f><div style='font:10px/1 Ahem'>XXXXX</div><div></div></div>", 800.0);
    let second = |id: &str| find_by_id(&doc.root, id).unwrap().children.last().unwrap().layout.border_rect.h.round();
    assert_eq!(second("a"), 10.0, "a `height: 10px` item sizes the row");
    assert_eq!(second("c"), 10.0, "5px margins stay in the minimum");
    assert_eq!(second("e"), 10.0, "5px padding stays in the minimum");
    assert_eq!(second("f"), 0.0, "a 10px line of text is clamped to the 0px maximum");
}

/// css-grid-2 §6.6: a span over columns whose maximums are all fixed clamps
/// the content-based minimum to their sum with the gutters (WPT
/// `grid-minimum-size-grid-items-024/025`).
#[test]
fn fixed_maximum_column_spans_clamp_the_automatic_minimum() {
    let doc = crate::tests::harness::parse_and_layout("<!doctype html><style>body{margin:0}\
        .grid{display:grid;width:50px;height:50px;font:10px/1 Ahem}</style>\
        <div class=grid id=a style='grid-template-columns:minmax(auto,0px) minmax(auto,0px)'>\
        <div style='grid-column:1/span 2'>XXXXXXXXXX</div></div>\
        <div class=grid id=b style='grid-template-columns:minmax(auto,20px) minmax(auto,20px)'>\
        <div style='grid-column:1/span 2'>XXXXXXXXXX</div></div>\
        <div class=grid id=c style='grid-template-columns:minmax(auto,20px) minmax(auto,20px);column-gap:10px'>\
        <div style='grid-column:1/span 2'>XXXXXXXXXX</div></div>", 800.0);
    let item = |id: &str| find_by_id(&doc.root, id).unwrap().children[0].layout.border_rect.w.round();
    assert_eq!(item("a"), 0.0);
    assert_eq!(item("b"), 40.0);
    assert_eq!(item("c"), 50.0, "the gutter joins the two 20px maximums");
}

/// css-grid-1 §12.1 step 3: a stretched `auto`-height item holding a
/// `height: 100%` canvas changes its min-content contribution once the
/// (auto) row is sized, so the columns are re-resolved once (WPT
/// `grid-item-inline-contribution-003/005`: the canvas and its column are
/// 100px, as in Chrome 154).
#[test]
fn stretched_items_with_percentage_height_canvases_re_resolve_the_columns() {
    let doc = crate::tests::harness::parse_and_layout("<!doctype html><style>body{margin:0}</style>\
        <div id=a style='display:grid;width:0;grid-template:auto / auto auto'>\
        <div><canvas width=10 height=10 style='height:100%'></canvas></div><div><div style='height:100px'></div></div></div>\
        <div id=b style='display:grid;width:0;grid-template:auto / auto auto'>\
        <div style='grid-row:1 / 2'><canvas width=10 height=10 style='height:100%'></canvas></div>\
        <div style='grid-row:1 / 2'><div style='height:100px'></div></div></div>", 800.0);
    for id in ["a", "b"] {
        let grid = find_by_id(&doc.root, id).unwrap();
        let item = grid.children[0].layout.border_rect;
        let canvas = grid.children[0].children[0].layout.border_rect;
        assert_eq!((item.w, item.h), (100.0, 100.0), "{id}: {item:?}");
        assert_eq!((canvas.w, canvas.h), (100.0, 100.0), "{id}: {canvas:?}");
    }
}

/// css-grid-2 §6.6 with baseline shims: a `minmax(auto, <length>)` row
/// clamps an item's automatic minimum to the length, but never below its
/// edges plus its baseline shim (WPT `grid-minimum-contribution-baseline-
/// shim`: 25px of padding and a 50px shim need 75px of a `minmax(auto,
/// 0px)` row, 88px of a `minmax(auto, 88px)` one and 100px past that).
#[test]
fn baseline_shims_stay_outside_the_fixed_maximum_clamp_of_rows() {
    let item = "<div class=item1></div><div class=item2></div><div class=area></div>";
    let doc = crate::tests::harness::parse_and_layout(&format!("<!doctype html><style>body{{margin:0}}\
        .grid{{display:grid;font-size:0;height:0;width:0;margin-bottom:125px;grid-template-columns:50px 50px;align-items:baseline}}\
        .item1{{padding-top:25px}}.item2{{padding-bottom:25px}}\
        .item1::before,.item2::before{{content:'';display:inline-block;width:25px;height:25px;vertical-align:bottom}}\
        .item2::before{{vertical-align:top}}.grid{{position:relative}}\
        .area{{position:absolute;left:0;right:0;top:0;bottom:0;grid-column:1 / 3;grid-row:1 / 2}}</style>\
        <div class=grid id=a style='grid-template-rows:minmax(auto,0px)'>{item}</div>\
        <div class=grid id=b style='grid-template-rows:minmax(auto,75px)'>{item}</div>\
        <div class=grid id=c style='grid-template-rows:minmax(auto,88px)'>{item}</div>\
        <div class=grid id=d style='grid-template-rows:minmax(auto,100px)'>{item}</div>\
        <div class=grid id=e style='grid-template-rows:minmax(auto,150px)'>{item}</div>"), 800.0);
    let row = |id: &str| {
        let grid = find_by_id(&doc.root, id).unwrap();
        let (a, b, area) = (grid.children[0].layout.border_rect, grid.children[1].layout.border_rect,
            grid.children[2].layout.border_rect);
        (a.y - grid.layout.border_rect.y, b.y - grid.layout.border_rect.y, area.h)
    }; // (item 1 top, item 2 top, row height)
    assert_eq!(row("a"), (0.0, 50.0, 75.0));
    assert_eq!(row("b"), (0.0, 50.0, 75.0));
    assert_eq!(row("c"), (0.0, 50.0, 88.0));
    assert_eq!(row("d"), (0.0, 50.0, 100.0));
    assert_eq!(row("e"), (0.0, 50.0, 100.0));
}

/// css-writing-modes-4 §7.3: a vertical grid's auto width is its block
/// size, the rows' total, also when an item's percentage block size keeps
/// the intrinsic pass from sizing it (WPT `grid-row-axis-self-baseline-
/// synthesized-003`: a vertical-rl `100px 200px` grid is 300px wide with
/// its first row at the right).
#[test]
fn vertical_grids_with_percentage_items_are_as_wide_as_their_rows() {
    let doc = crate::tests::harness::parse_and_layout("<!doctype html><style>body{margin:0}\
        .grid{display:grid;grid:100px 200px / 200px 100px;position:relative;writing-mode:vertical-rl}</style>\
        <div class=grid id=a><div style='grid-column:1;grid-row:1;height:50%'></div></div>\
        <div class=grid id=b><div style='grid-column:1;grid-row:1'></div></div>", 800.0);
    for id in ["a", "b"] {
        let grid = find_by_id(&doc.root, id).unwrap();
        let item = grid.children[0].layout.border_rect;
        assert_eq!((grid.layout.border_rect.w, grid.layout.border_rect.h), (300.0, 300.0), "{id}");
        assert_eq!((item.x, item.w), (200.0, 100.0), "{id}: first row at the right: {item:?}");
    }
    let a = find_by_id(&doc.root, "a").unwrap().children[0].layout.border_rect;
    assert_eq!(a.h, 100.0, "50% of the 200px column");
}

/// css-grid-2 §12.5: a baseline shim is part of an item's contributions,
/// so it also raises the growth limit of a row whose minimum is fixed:
/// `minmax(0px, auto)` rows hold their shifted items (WPT `grid-lanes-
/// baseline-alignment-affects-intrinsic-size-002-ref`; Chrome 154: 40,
/// 110, 50 and 70px rows).
#[test]
fn baseline_shims_raise_the_growth_limit_of_fixed_minimum_rows() {
    let doc = crate::tests::harness::parse_and_layout("<!doctype html><style>body{margin:0}\
        .g{display:grid;grid-template-columns:repeat(3,50px);width:200px;align-items:baseline;font-family:Ahem;line-height:1}\
        .g > div{width:50px;font-size:20px}</style>\
        <div class=g id=a style='grid-template-rows:minmax(0px,auto)'><div style='padding-top:20px'>É</div><div>É</div></div>\
        <div class=g id=b style='grid-template-rows:minmax(0px,min-content)'>\
        <div style='padding-top:20px;align-self:last baseline'>É<br>É<br>É</div><div style='padding-bottom:30px'>É</div>\
        <div style='padding-bottom:30px;align-self:last baseline'>É</div></div>\
        <div class=g id=c style='grid-template-rows:minmax(0px,auto)'><div style='margin-top:10px'>É</div>\
        <div style='padding-bottom:20px'>É</div></div>\
        <div class=g id=d style='grid-template-rows:minmax(0px,auto)'><div style='margin-top:20px;padding-top:10px'>É</div>\
        <div style='margin-top:10px;padding-bottom:20px'>É</div></div>", 800.0);
    let heights: Vec<f32> = ["a", "b", "c", "d"].iter()
        .map(|id| find_by_id(&doc.root, id).unwrap().layout.border_rect.h).collect();
    assert_eq!(heights, [40.0, 110.0, 50.0, 70.0]);
}

/// css-grid-2 §12.5: spanning baseline-aligned items add their shims to
/// their contributions too (WPT `grid-lanes-baseline-alignment-affects-
/// intrinsic-size-004-ref`: Ahem items of 36px and 24px ascents spanning two
/// `minmax(0px, auto)` rows need 36 + 6 = 42px; Chrome 154 gives 41 with its
/// Ahem rounding).
#[test]
fn spanning_baseline_items_add_their_shims_to_the_rows_they_span() {
    let doc = crate::tests::harness::parse_and_layout("<!doctype html><style>body{margin:0}\
        .g{display:grid;grid-template-columns:repeat(3,50px);grid-template-rows:minmax(0px,auto) minmax(0px,auto);\
        width:200px;align-items:baseline;font-family:Ahem;line-height:1}.g > div{width:50px;grid-row:1 / span 2}</style>\
        <div class=g id=a><div style='font-size:20px;padding-top:20px'>É</div><div style='font-size:30px'>É</div></div>",
        800.0);
    assert_eq!(find_by_id(&doc.root, "a").unwrap().layout.border_rect.h, 42.0);
}
