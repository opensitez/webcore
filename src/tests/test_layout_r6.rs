//! Positioning and normal-flow single failures (tracker row "Positioning and
//! normal-flow single failures", data/wcdoc/cssgaps.md), layout r6.

use crate::{Document, Renderer};
use tiny_skia::Pixmap;

fn render(html: &str, w: u32, h: u32) -> (Renderer, Document, Pixmap) {
    // Ahem from the WPT corpus, as `probe_wpt_reftests` loads it.
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    let _ = fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf"));
    let mut renderer = Renderer::from_font_system(fonts);
    let mut doc = renderer.load_html_vp(html, w as f32, h as f32);
    let mut pixels = Pixmap::new(w, h).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    (renderer, doc, pixels)
}

fn dark(pixels: &Pixmap, x: u32, y: u32) -> bool {
    let p = pixels.pixel(x, y).unwrap();
    p.red() < 80 && p.green() < 80 && p.blue() < 80
}

/// The dark columns of row `y`, as `[start, end)` runs.
fn dark_runs(pixels: &Pixmap, y: u32) -> Vec<(u32, u32)> {
    let mut runs = Vec::new();
    let mut start = None;
    for x in 0..pixels.width() {
        match (dark(pixels, x, y), start) {
            (true, None) => start = Some(x),
            (false, Some(s)) => { runs.push((s, x)); start = None; }
            _ => {}
        }
    }
    if let Some(s) = start { runs.push((s, pixels.width())); }
    runs
}

fn has_child_tagged(doc: &Document, owner: u32, tag: &str) -> bool {
    doc.get_box_by_id(owner).is_some_and(|node| node.children.iter().any(|child| child.tag == tag))
}

/// CSS 2.1 §9.3.1/§12.1 (WPT css-contain `contain-paint-008`): a relatively
/// positioned `::after` is a box of its own, so its offset moves the
/// generated text and not the owner's.
#[test]
fn relatively_positioned_after_moves_only_its_own_text() {
    let page = "<!doctype html><style>body{margin:0}div{font:20px/20px Ahem}\
        div::after{content:'P';position:relative;left:40px}</style><div id=d>X</div>";
    let (_, doc, pixels) = render(page, 200, 40);
    let owner = doc.get_element_by_id("d").unwrap();
    assert!(has_child_tagged(&doc, owner, "::after"));
    assert_eq!(dark_runs(&pixels, 10), vec![(0, 20), (60, 80)]);
    // A relative owner moves both its text and the generated box once.
    let page = "<!doctype html><style>body{margin:0}div{font:20px/20px Ahem;position:relative;left:10px}\
        div::after{content:'P';position:relative;left:40px}</style><div>X</div>";
    let (_, _, pixels) = render(page, 200, 40);
    assert_eq!(dark_runs(&pixels, 10), vec![(10, 30), (70, 90)]);
}

/// Inside ruby text, the WPT case itself.
#[test]
fn relatively_positioned_after_of_ruby_text_is_offset() {
    let page = "<!doctype html><style>body{margin:0}rt{display:ruby-text;font:20px/20px Ahem}\
        rt::after{content:'PA';position:relative;left:4ch}</style><div><ruby><rt></rt></ruby></div>";
    let (_, _, pixels) = render(page, 200, 60);
    let runs: Vec<(u32, u32)> = (0..60).flat_map(|y| dark_runs(&pixels, y)).collect();
    assert!(!runs.is_empty(), "the generated text paints");
    assert!(runs.iter().all(|&(start, _)| start >= 80), "{runs:?}");
}

/// The generated text keeps counters, quotes and `attr()`, and a relative
/// `::before` of an inline that wraps moves only its own glyph.
#[test]
fn relative_before_keeps_generated_values_and_wraps_with_its_inline() {
    let page = "<!doctype html><style>body{margin:0;quotes:'<' '>'}\
        div{font:20px/20px Ahem;width:60px;counter-reset:c 4}\
        span::before{content:open-quote attr(data-x) counter(c);position:relative;top:20px}\
        </style><div><span id=s data-x=Q>AA BB</span></div>";
    let (_, doc, pixels) = render(page, 200, 100);
    let span = doc.get_element_by_id("s").unwrap();
    let before = doc.get_box_by_id(span).unwrap().children.iter()
        .find(|child| child.tag == "::before").expect("relative ::before is materialized");
    let text: String = std::iter::once(before.text.as_str())
        .chain(before.children.iter().map(|child| child.text.as_str())).collect();
    assert_eq!(text, "<Q4");
    // `<Q4AA` is one unbreakable 100px word on line 1 and `BB` wraps to
    // line 2; only the generated `<Q4` moves 20px down, over `BB`.
    assert_eq!(dark_runs(&pixels, 10), vec![(60, 100)]);
    assert_eq!(dark_runs(&pixels, 30), vec![(0, 60)]);
    // getComputedStyle of the owner is unchanged.
    assert_eq!(doc.get_computed_style(span).unwrap().box_.position, crate::types::Position::Static);
}

/// A sticky `::after` is a box too, and hit-testing it finds its owner.
#[test]
fn sticky_after_is_a_box_and_hits_its_owner() {
    let page = "<!doctype html><style>body{margin:0}#sc{overflow:auto;height:60px;width:200px}\
        p{margin:0;font:20px/20px Ahem}p::after{content:'S';position:sticky;top:0}\
        </style><div id=sc><p id=p>X</p><div style='height:300px'></div></div>";
    let (_, doc, pixels) = render(page, 200, 60);
    let p = doc.get_element_by_id("p").unwrap();
    assert!(has_child_tagged(&doc, p, "::after"));
    assert_eq!(dark_runs(&pixels, 10), vec![(0, 40)]);
    let hit = doc.element_from_point(30.0, 10.0);
    assert_eq!(hit, Some(p));
}

/// An out-of-flow placeholder adds no advance, so trailing collapsible
/// white space that hangs past a shrink-to-fit line does not push it to a
/// line of its own (CSS 2.1 §10.3.7 static position; css-text-3 §4.1.3;
/// WPT css-multicol `multicol-oof-inline-cb-001`, its non-multicol half).
#[test]
fn abspos_after_hanging_space_in_an_inline_block_stays_on_the_line() {
    let page = "<!doctype html><style>body{margin:0}div{font:20px/20px Ahem}\
        b{position:absolute;width:10px;height:10px}</style>\
        <div><span id=ib style='display:inline-block'>7 <b id=a></b> <b id=c></b> </span></div>";
    let (_, doc, _) = render(page, 200, 100);
    let a = doc.get_bounding_client_rect(doc.get_element_by_id("a").unwrap()).unwrap();
    let c = doc.get_bounding_client_rect(doc.get_element_by_id("c").unwrap()).unwrap();
    let ib = doc.get_bounding_client_rect(doc.get_element_by_id("ib").unwrap()).unwrap();
    assert_eq!((a.x, a.y), (20.0, 0.0));
    assert_eq!((c.x, c.y), (20.0, 0.0));
    assert_eq!((ib.w, ib.h), (20.0, 20.0));
}

/// css-position-3 §2.1 (WPT css-position `position-absolute-dynamic-relayout-005/006`):
/// a positioned inline holding only blocks is a zero-width containing block
/// at its start edge, so a `width: 80%` abspos inside it is 0 wide (Chrome
/// 157); one with text before and after its block spans its first
/// fragment's start to its last fragment's end (19.27px of `xx`..`zz`).
#[test]
fn positioned_inline_around_blocks_is_its_fragments_containing_block() {
    let page = "<!doctype html><style>body{margin:0;font:20px/20px Ahem}.cb{position:relative}\
        .abs{position:absolute;width:80%;height:10px}</style>\
        <div style='width:400px'><span class=cb>\n  <div><div id=a class=abs></div></div>\n</span></div>\
        <div style='width:400px'><span class=cb>xx<div><div id=b class=abs></div>yy</div>zz</span></div>";
    let (_, doc, _) = render(page, 400, 200);
    let a = doc.get_bounding_client_rect(doc.get_element_by_id("a").unwrap()).unwrap();
    let b = doc.get_bounding_client_rect(doc.get_element_by_id("b").unwrap()).unwrap();
    assert_eq!((a.x, a.w), (0.0, 0.0));
    assert_eq!((b.x, b.w), (0.0, 32.0));
}

/// A baseline-aligned cell with no line box has no baseline to align: it
/// does not set its row's baseline while another cell has one (WPT
/// css-tables `baseline-empty-cell-001`, CSS2 `width-applies-to-006`;
/// Chrome 157). An all-empty row keeps the content-bottom stand-in.
#[test]
fn an_empty_cell_does_not_set_the_row_baseline() {
    let page = "<!doctype html><style>body{margin:0;font:16px/20px Ahem}.t{display:table;width:192px}\
        .r{display:table-row}.c{display:table-cell;height:48px}</style>\
        <div class=t id=a><div class=r><div class=c>a</div><div class=c></div></div></div>\
        <div class=t id=b><div class=r><div class=c></div><div class=c></div></div></div>";
    let (_, doc, _) = render(page, 300, 200);
    let a = doc.get_bounding_client_rect(doc.get_element_by_id("a").unwrap()).unwrap();
    let b = doc.get_bounding_client_rect(doc.get_element_by_id("b").unwrap()).unwrap();
    assert_eq!((a.h, b.h), (48.0, 48.0));
    // A layout-contained cell synthesizes its baseline and still aligns.
    let page = "<!doctype html><style>body{margin:0}.t{display:table;font:100px/1 Ahem}\
        .t>*{display:table-cell}</style><div class=t id=t><div>X</div><div style='contain:layout'>X</div></div>";
    let (_, doc, _) = render(page, 400, 400);
    let t = doc.get_bounding_client_rect(doc.get_element_by_id("t").unwrap()).unwrap();
    assert!(t.h > 110.0, "{}", t.h);
}

/// CSS 2.1 §10.4: a cell's `max-width` limits its specified `width` in
/// the auto table algorithm (WPT CSS2 `max-width-applies-to-007`; Chrome
/// 157), also with `table-layout: fixed` on an auto-width table.
#[test]
fn cell_max_width_limits_its_specified_width() {
    let page = "<!doctype html><style>body{margin:0}.t{display:table}.r{display:table-row}\
        .c{display:table-cell;height:10px;width:288px;max-width:96px}</style>\
        <div class=t id=a><div class=r><div class=c></div></div></div>\
        <div class=t id=b style='table-layout:fixed'><div class=r><div class=c></div></div></div>";
    let (_, doc, _) = render(page, 400, 100);
    let a = doc.get_bounding_client_rect(doc.get_element_by_id("a").unwrap()).unwrap();
    let b = doc.get_bounding_client_rect(doc.get_element_by_id("b").unwrap()).unwrap();
    assert_eq!((a.w, b.w), (96.0, 96.0));
}

fn scroll_height(doc: &Document, id: &str) -> f32 {
    doc.find_webcore(doc.get_element_by_id(id).unwrap()).unwrap().layout.scroll_height
}

/// An anchored box adds to its scroll container's scrollable overflow once,
/// at its anchored rect, not also at the static position its layout gave
/// it before anchoring (WPT css-anchor-position
/// `anchor-scroll-position-try-012`; Chrome 157 scrolls 800, not 900).
/// A box whose anchor does not exist still counts, at its fallback rect.
#[test]
fn anchored_boxes_count_in_scroll_extents_only_where_placed() {
    let page = "<!doctype html><style>body{margin:0}#sc{position:relative;width:400px;height:400px;overflow-y:scroll}\
        .b{height:100px}#a{anchor-name:--a}\
        #q{position:absolute;top:anchor(bottom);width:100px;height:100px;position-anchor:--a}</style>\
        <div id=sc><div class=b></div><div class=b></div><div class=b></div><div class=b id=a></div>\
        <div class=b></div><div class=b></div><div class=b></div><div class=b></div><div id=q></div></div>";
    let (_, doc, _) = render(page, 500, 500);
    let q = doc.get_bounding_client_rect(doc.get_element_by_id("q").unwrap()).unwrap();
    assert_eq!(q.y, 400.0);
    assert_eq!(scroll_height(&doc, "sc"), 800.0);
    // Placed below the flow by its anchor: the extent follows it.
    let page = page.replace("top:anchor(bottom)", "top:calc(anchor(bottom) + 500px)");
    let (_, doc, _) = render(&page, 500, 500);
    assert_eq!(scroll_height(&doc, "sc"), 1000.0);
    // A missing anchor: the fallback inset places it, and it still counts.
    let page = "<!doctype html><style>body{margin:0}#sc{position:relative;width:400px;height:400px;overflow-y:scroll}\
        #q{position:absolute;top:anchor(--nope bottom, 900px);width:100px;height:100px}</style>\
        <div id=sc><div style='height:100px'></div><div id=q></div></div>";
    let (_, doc, _) = render(page, 500, 500);
    assert_eq!(scroll_height(&doc, "sc"), 1000.0);
}

/// CSS 2.1 §10.8.1: an atomic inline's baseline sits on its line's baseline
/// whatever its margins; a negative top margin only shrinks its line-height
/// contribution (WPT css-flexbox `flexbox_inline`; Chrome 157).
#[test]
fn a_negative_top_margin_does_not_lift_an_atomic_inline_off_its_line() {
    let page = "<!doctype html><style>body{margin:0;font:20px/20px Ahem}p{margin:0}\
        span{margin-top:-20em}</style>\
        <p><span id=f style='display:inline-flex'>HELLO</span></p>\
        <p><span id=b style='display:inline-block'>HELLO</span></p>";
    let (_, doc, _) = render(page, 300, 200);
    let f = doc.get_bounding_client_rect(doc.get_element_by_id("f").unwrap()).unwrap();
    let b = doc.get_bounding_client_rect(doc.get_element_by_id("b").unwrap()).unwrap();
    assert_eq!((f.y, b.y), (0.0, 20.0));
}

/// Current behaviour, documented (containment row, 2026-11-14): the
/// document's scroll offset is clamped to its scroll range at the start of
/// a render (`Renderer::render_in_viewport`), against the extent the last
/// layout left. Layout does not clamp it, so after the page shrinks the
/// stale offset survives layout and is clamped by the next render. A layout-time clamp would also clamp a scroll offset restored
/// while the document is still loading, which this order leaves alone.
#[test]
fn a_shrunk_page_clamps_its_scroll_offset_on_the_next_render() {
    let page = "<!doctype html><style>body{margin:0}</style><div id=d style='height:3000px'></div>";
    let (mut renderer, mut doc, mut pixels) = render(page, 200, 100);
    doc.scroll_y = 2000.0;
    let d = doc.get_element_by_id("d").unwrap();
    doc.set_attribute(d, "style", "height:300px");
    renderer.layout_engine().layout(&mut doc, 200.0);
    assert_eq!(doc.scroll_y, 2000.0, "layout leaves the stale offset");
    renderer.render(&mut doc, &mut pixels, 1.0);
    assert_eq!(doc.scroll_y, 200.0, "the next render clamps it");
}

/// A flex scroller lays its items out beside its `overflow: auto` bars, in
/// every writing mode (CSS 2.1 §11.1.1; Chrome 157 with 10px classic bars:
/// a 200px item of a 100px `column-reverse` scroller at y=-110, and of a
/// vertical-rl `row` one at x=-110; WPT css-flexbox `overflow-auto-005`,
/// `scrollbars*`).
#[test]
fn flex_items_sit_beside_auto_scrollbars_in_every_writing_mode() {
    let page = "<!doctype html><style>body{margin:0}.f{display:flex;height:100px;width:100px;overflow:auto;margin-bottom:10px}\
        .f>div{width:200px;height:200px;flex:none}</style>\
        <div class=f id=a style='flex-direction:column-reverse'><div id=ai></div></div>\
        <div class=f id=b style='writing-mode:vertical-rl'><div id=bi></div></div>";
    let (_, doc, _) = render(page, 300, 300);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    let (a, ai, b, bi) = (rect("a"), rect("ai"), rect("b"), rect("bi"));
    assert_eq!(ai.y - a.y, -110.0);
    assert_eq!(bi.x - b.x + (bi.w - 200.0), -110.0);
}

/// Re-laying a flex scroller out for its `auto` bars stays bounded in a
/// deep chain of nested auto scrollers (no pass per bar per ancestor).
#[test]
fn nested_flex_auto_scrollers_do_not_relayout_exponentially() {
    let mut page = String::from("<!doctype html><style>body{margin:0}.f{display:flex;overflow:auto;width:300px;height:300px}\
        .f .f{width:auto;height:auto;min-width:0;flex:1}.leaf{width:900px;height:900px;flex:none}</style>");
    for _ in 0..10 { page.push_str("<div class=f>"); }
    page.push_str("<div class=leaf></div>");
    for _ in 0..10 { page.push_str("</div>"); }
    let before = crate::layout::flex::flex_passes_for_test();
    let _ = render(&page, 400, 400);
    let passes = crate::layout::flex::flex_passes_for_test() - before;
    assert!(passes < 400, "{passes} flex passes for 10 nested scrollers");
}

/// A horizontal-tb block's `overflow-x: auto` bar comes out of the basis its
/// children's percentage heights resolve against (CSS 2.1 §11.1.1). Chrome
/// 157 with classic 10px bars: client 70x60, `height:75%` gives 45px, so no
/// vertical bar appears (WPT css-flexbox `flexbox-overflow-vert-001-ref`).
#[test]
fn an_auto_horizontal_bar_shrinks_the_percentage_height_basis() {
    let page = "<!doctype html><style>body{margin:0}.c{width:70px;height:70px;overflow:auto}\
        .big{width:200px;height:75%}.small{height:25%}</style>\
        <div class=c id=c><div class=big id=big></div><div class=small></div></div>";
    let (_, doc, _) = render(page, 300, 300);
    let big = doc.get_bounding_client_rect(doc.get_element_by_id("big").unwrap()).unwrap();
    let sbw = 70.0 - doc.find_webcore(doc.get_element_by_id("c").unwrap()).unwrap().scrollport_rect().h;
    assert!(sbw > 0.0);
    assert_eq!(big.h, (70.0 - sbw) * 0.75);
}

/// Nested `overflow: auto` blocks with horizontal bars re-lay each level out
/// once for its bar, not once per bar per ancestor.
#[test]
fn nested_block_auto_scrollers_lay_out_in_bounded_time() {
    let mut page = String::from("<!doctype html><style>body{margin:0}.b{overflow:auto}\
        .leaf{width:2000px;height:50%}</style>");
    // Each level is 12px shorter than its parent (above its 10px bar, so no
    // vertical bar) and 40px wider than its parent's port (a horizontal bar
    // on every level). Two passes per level per ancestor pass would be 2^20.
    for level in 0..20 { page.push_str(&format!("<div class=b style='height:{}px;width:{}px'>", 600 - 12 * level, 300 + 40 * level)); }
    page.push_str("<div class=leaf></div>");
    for _ in 0..20 { page.push_str("</div>"); }
    let before = crate::layout::block::block_passes_for_test();
    let _ = render(&page, 400, 400);
    let passes = crate::layout::block::block_passes_for_test() - before;
    // Linear in the depth (63 on 2026-11-19: about 3 per scroller, as its
    // bar's re-pass and each ancestor's re-pass reuse the bar state).
    assert!(passes <= 4 * 20 + 16, "{passes} block passes for 20 nested horizontal-bar scrollers");
}

/// A top-layer box with all insets `auto` sits at the initial containing
/// block's corner where its block-start and inline-start edges meet, in rtl
/// vertical modes too (css-position-3 §4.1; WPT css-position
/// `static-position/top-layer-box-uses-icb-{vrl,vlr,srl,slr}-rtl`).
#[test]
fn a_top_layer_box_takes_its_icb_start_corner_in_vertical_rtl() {
    for (mode, right) in [("vertical-rl", true), ("vertical-lr", false), ("sideways-rl", true), ("sideways-lr", false)] {
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html(&format!("<!doctype html><style>:root{{writing-mode:{mode};direction:rtl}}\
            body{{margin:0}}#r{{width:100px;height:100px}}\
            #d{{width:100px;height:100px;border:0;padding:0;margin:0;inset:auto}}</style>\
            <div id=r></div><dialog id=d></dialog>"), 400.0);
        let d = doc.get_element_by_id("d").unwrap();
        doc.show_dialog(d, true);
        doc.recascade();
        renderer.layout_engine().layout(&mut doc, 400.0);
        let (w, h) = (doc.viewport_w, doc.viewport_h);
        let rect = doc.get_bounding_client_rect(d).unwrap();
        // sideways-lr's inline start is the bottom in ltr, so rtl puts it on top.
        let bottom = mode != "sideways-lr";
        let expected = (if right { w - 100.0 } else { 0.0 }, if bottom { h - 100.0 } else { 0.0 });
        assert_eq!((rect.x, rect.y), expected, "{mode} rtl (viewport {w}x{h})");
    }
}

/// An out-of-flow box inside a relatively positioned ltr span of an rtl
/// vertical paragraph takes its static position where its next sibling
/// starts, offset with the span (css-position-3 §4.1, §3.4; WPT css-position
/// `static-position/vrl-rtl-ltr.tentative`, `vlr-rtl-ltr.tentative`: the
/// `.cb` cases).
#[test]
fn a_static_position_in_a_relative_ltr_span_of_a_vertical_rtl_line_moves_with_the_span() {
    for mode in ["vertical-rl", "vertical-lr"] {
        for (block, indent) in [(false, 0), (true, 0), (false, 20), (true, 20)] {
            let (abs, after) = if block { ("block", "<br>") } else { ("inline", "") };
            let page = format!("<!doctype html><style>body{{margin:0;writing-mode:{mode}}}\
                .c{{position:relative;font:16px/1 Ahem;height:400px;margin:0 16px;padding:2px;direction:rtl;\
                border:3px solid;text-indent:{indent}px}}*{{text-indent:initial}}\
                .cb{{position:relative;inset-block-start:2px;inset-inline-start:2px;direction:ltr}}\
                #a{{position:absolute;display:{abs}}}</style>\
                <div class=c>XXX<span class=cb>XX<div id=a>XXXXX</div>{after}<span id=r>XXXXX</span></span></div>");
            let (_, doc, _) = render(&page, 800, 600);
            let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
            let (a, r) = (rect("a"), rect("r"));
            assert_eq!((a.x, a.y), (r.x, r.y), "{mode}, {abs}, indent {indent}: abs {a:?} over the red run {r:?}");
        }
    }
}
