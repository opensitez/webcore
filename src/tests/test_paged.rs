//! Paged media layout (css-page-3 §3, css-break-3): the root flow fragments
//! into page-area-sized pages through the multicol planner (`layout::paged`).

use crate::layout::paged::PageSetup;
use crate::renderer::Renderer;
use crate::types::{Document, Rect};

/// A 200×100 page with 10px margins: a 180×80 page area.
const SETUP: PageSetup = PageSetup { size: (200.0, 100.0), margin: [10.0; 4], inset: [0.0; 4] };

fn paged(html: &str) -> (Renderer, Document) {
    let mut renderer = Renderer::new();
    renderer.layout_engine().paged = Some(SETUP);
    let doc = renderer.load_html_vp(html, 180.0, 80.0);
    (renderer, doc)
}

fn top_of(doc: &Document, id: &str) -> f32 {
    let id = doc.get_element_by_id(id).expect("element");
    doc.get_bounding_client_rect(id).expect("box").y
}

#[test]
fn forced_page_start_wraps_beside_the_previous_floats_continuation() {
    let (_renderer, doc) = paged(r#"<style>
        body { margin: 0 }
        .line { width: 120px; height: 8px }
        .float { float: right; width: 30px }
        #first { height: 112px }
        #second { height: 10px }
        section { break-before: page }
        </style><main>
          <div class="float" id="first"></div><div class="line"></div>
          <section><div class="float" id="second"></div><div class="line"></div></section>
        </main>"#);
    let first = doc.get_element_by_id("first").unwrap();
    let fragments = doc.get_client_rects(first);
    assert_eq!(fragments.len(), 2);
    assert_eq!(fragments[1], Rect::new(150.0, 80.0, 30.0, 32.0));
    let second = doc.get_element_by_id("second").unwrap();
    assert_eq!(doc.get_bounding_client_rect(second), Some(Rect::new(120.0, 80.0, 30.0, 10.0)));
}

#[test]
fn nested_forced_page_start_drops_a_finished_floats_exclusion() {
    let (_renderer, doc) = paged(r#"<style>
        body { margin: 0 }
        main { padding-top: 1px }
        .line { width: 150px; height: 8px }
        .float { float: right; margin-top: 59px; width: 30px; height: 20px }
        section { break-before: page }
        </style><main>
          <div class="float" id="first"></div><div class="line"></div>
          <section><div class="float" id="second"></div><div class="line"></div></section>
        </main>"#);
    let first = doc.get_element_by_id("first").unwrap();
    let second = doc.get_element_by_id("second").unwrap();
    assert_eq!(doc.get_bounding_client_rect(first), Some(Rect::new(150.0, 60.0, 30.0, 20.0)));
    assert_eq!(doc.get_bounding_client_rect(second), Some(Rect::new(150.0, 139.0, 30.0, 20.0)));
}

#[test]
fn forced_page_breaks_start_pages_in_the_page_flow() {
    let (_renderer, doc) = paged(r#"<style>body{margin:0}div{height:20px;break-before:page}</style>
        <div id=a>A</div><div id=b>B</div><div id=c>C</div>"#);
    let pages = doc.paged_layout.as_deref().expect("paged layout");
    assert_eq!(pages.area, (180.0, 80.0));
    // The break before the flow's first box is ignored (css-break-3 §3.1).
    assert_eq!(pages.pages.len(), 3);
    for (k, id) in ["a", "b", "c"].into_iter().enumerate() {
        assert_eq!(top_of(&doc, id), k as f32 * 80.0, "{id}");
        assert_eq!(pages.pages[k].flow_top, k as f32 * 80.0);
        assert_eq!(pages.pages[k].size, (200.0, 100.0));
        assert_eq!(pages.pages[k].margin, [10.0; 4]);
    }
}

#[test]
fn clearance_uses_float_fragments_on_the_current_page() {
    let (_renderer, doc) = paged(r#"<style>
        body { margin: 0 }
        .line { height: 10px }
        #float { float: right; width: 60px; height: 30px }
        #clear { clear: both; height: 10px }
        </style><section><div class="line"></div>
        <div style="break-before:page"><div id="float"></div><div class="line"></div></div>
        </section><div id="clear"></div>"#);
    assert_eq!(top_of(&doc, "float"), 80.0);
    assert_eq!(top_of(&doc, "clear"), 110.0);

    let (_renderer, doc) = paged(r#"<style>
        body { margin: 0 }
        #float { float: right; width: 60px; height: 110px }
        #spacer { height: 90px }
        #clear { clear: both; height: 10px }
        </style><section><div id="float"></div><div id="spacer"></div></section>
        <div id="clear"></div>"#);
    let float = doc.get_element_by_id("float").unwrap();
    let rects = doc.get_client_rects(float);
    assert_eq!(rects.len(), 2);
    assert_eq!(rects[1].y, 80.0);
    assert_eq!(rects[1].h, 30.0);
    assert_eq!(top_of(&doc, "clear"), 110.0);
}

#[test]
fn leading_line_clearance_follows_earlier_floats_across_sheets() {
    for (before, float_height, overflow, marker_top) in [
        (0, 350, "visible", 350.0),
        (70, 60, "hidden", 160.0),
    ] {
        let html = format!(r#"<style>
            @page {{ size: 120px 120px; margin: 10px; }}
            body {{ margin: 0; font: 0/0 sans-serif; }}
            .before {{ height: {before}px; }}
            .float {{ float: left; width: 50px; height: {float_height}px; overflow: {overflow}; }}
            #marker {{ display: inline-block; width: 20px; height: 10px; vertical-align: top; }}
            </style><div class=before></div><div class=float></div>
            <div><br clear=all><span id=marker></span></div>"#);
        let (_renderer, doc) = paged_with(&html, crate::layout::paged::PageSetup::WPT_PRINT);
        assert_eq!(top_of(&doc, "marker"), marker_top, "{overflow}");
    }
}

#[test]
fn block_in_inline_edges_propagate_page_breaks() {
    let (_renderer, doc) = paged(r#"<style>
        body { margin: 0 }
        .inline { display: inline }
        .box { height: 12px }
        #after { break-after: page }
        #three { break-before: page }
        </style><div class=box id=one></div>
        <div class=inline><div id=after></div></div>
        <div class=box id=two></div>
        <div class=inline><div class=box id=three></div></div>"#);
    assert_eq!(doc.paged_layout.as_deref().unwrap().pages.len(), 3);
    assert_eq!(top_of(&doc, "one"), 0.0);
    assert_eq!(top_of(&doc, "two"), 80.0);
    assert_eq!(top_of(&doc, "three"), 160.0);
}

#[test]
fn adjacent_block_in_inline_wrappers_preserve_forced_pages() {
    let (_renderer, doc) = paged(r#"<!doctype html><style>
        h1, body { margin: 0 }
        .inline { display: inline }
        .break { break-after: page }
        </style>
        <div class=inline><h1 id=one>one</h1></div>
        <div class=inline><div class=break></div></div>
        <div class=inline><h1 id=two>two</h1></div>
        <div class=inline><div class=break></div></div>
        <div class=inline><h1 id=three>three</h1></div>
        <div class=inline><div class=break></div></div>
        <div class=inline><h1 id=four>four</h1></div>"#);
    let pages = doc.paged_layout.as_deref().unwrap();
    assert_eq!(pages.pages.len(), 4);
    for (index, id) in ["one", "two", "three", "four"].into_iter().enumerate() {
        assert_eq!(top_of(&doc, id), index as f32 * pages.area.1, "{id}");
    }
}

#[test]
fn printed_anchor_boxes_use_their_final_positions_before_fragmenting() {
    let (_renderer, doc) = paged(r#"<style>
        body { margin: 0 }
        .chapter + .chapter { break-before: page }
        .leading { height: 15px }
        .trailing { height: 35px }
        .anchor { width: 50px; height: 20px }
        .target { position: absolute; top: anchor(top); left: anchor(right); width: 30px; height: 20px }
        </style>
        <section class=chapter>
            <div class=leading></div><div class=anchor style='anchor-name:--one'></div>
            <div class=trailing></div><div id=one class=target style='position-anchor:--one'></div>
        </section>
        <section class=chapter>
            <div class=leading></div><div class=anchor style='anchor-name:--two'></div>
            <div class=trailing></div><div id=two class=target style='position-anchor:--two'></div>
        </section>"#);
    let pages = &doc.paged_layout.as_deref().unwrap().pages;
    assert_eq!(pages.len(), 2);
    for (index, id) in ["one", "two"].into_iter().enumerate() {
        let target = doc.get_element_by_id(id).unwrap();
        assert_eq!(doc.get_client_rects(target), vec![Rect::new(50.0, pages[index].flow_top + 15.0, 30.0, 20.0)]);
    }
}

#[test]
fn a_printed_anchor_box_extends_the_flow_when_its_final_box_spans_pages() {
    let (_renderer, doc) = paged(r#"<style>
        body { margin: 0 }
        .leading { height: 66px }
        .anchor { anchor-name: --target; width: 50px; height: 10px }
        #box { position: absolute; position-anchor: --target; top: anchor(top); left: anchor(right);
            width: 30px; height: 32px; background: green }
        </style><div class=leading></div><div class=anchor></div><div id=box></div>"#);
    let pages = &doc.paged_layout.as_deref().unwrap().pages;
    assert_eq!(pages.len(), 2);
    let target = doc.get_element_by_id("box").unwrap();
    assert_eq!(doc.get_client_rects(target), vec![
        Rect::new(50.0, 66.0, 30.0, 14.0),
        Rect::new(50.0, 80.0, 30.0, 18.0),
    ]);
}

#[test]
fn trailing_break_on_either_row_flex_item_moves_the_next_flex_line() {
    for item in ["three", "four"] {
        let html = format!(r#"<!doctype html><style>
            body {{ margin: 0 }}
            .flex {{ display: flex; flex-wrap: wrap }}
            .inner {{ width: 100% }}
            .item {{ width: 50%; height: 10px }}
            #{item} {{ break-after: page }}
            </style><div class=flex>
            <div class="flex inner">
                <div class=item id=one></div><div class=item id=two></div>
                <div class=item id=three></div><div class=item id=four></div>
            </div>
            <div class="flex inner">
                <div class=item id=five></div><div class=item id=six></div>
                <div class=item id=seven></div><div class=item id=eight></div>
            </div></div>"#);
        let (_renderer, doc) = paged(&html);
        let pages = doc.paged_layout.as_deref().unwrap();
        assert_eq!(pages.pages.len(), 2, "break on {item}");
        assert_eq!(top_of(&doc, "three"), 10.0);
        assert_eq!(top_of(&doc, "five"), pages.area.1);
        assert_eq!(top_of(&doc, "six"), pages.area.1);
        assert_eq!(top_of(&doc, "seven"), pages.area.1 + 10.0);
    }
}

#[test]
fn trailing_break_from_single_line_column_flex_items_reaches_the_next_item() {
    for (direction, order) in [("column", 2), ("column-reverse", -2)] {
        let html = format!(r#"<!doctype html><style>
            body {{ margin: 0 }}
            .outer {{ display: flex; flex-direction: column }}
            .inner {{ display: flex; flex-direction: {direction} }}
            .item {{ height: 12px }}
            #last {{ order: {order}; break-after: page }}
            </style><div class=outer>
              <div class=inner><div class=item id=last></div><div class=item></div></div>
              <div class=inner><div class=item id=next></div></div>
            </div>"#);
        let (_renderer, doc) = paged(&html);
        let pages = doc.paged_layout.as_deref().unwrap();
        assert_eq!(pages.pages.len(), 2, "{direction}");
        assert_eq!(top_of(&doc, "last"), 12.0, "{direction}");
        assert_eq!(top_of(&doc, "next"), pages.area.1, "{direction}");
    }
}

#[test]
fn a_column_flex_item_keeps_its_own_margin_after_an_unforced_page_break() {
    let (_renderer, doc) = paged(r#"<!doctype html><style>
        body { margin: 0 }
        .leading { height: 10px }
        .flex { display: flex; flex-direction: column; row-gap: 8px }
        .item { height: 32px; contain: size }
        #second { margin-top: 12px }
        </style><div class=leading></div><div class=flex>
        <div class=item id=first></div><div class=item id=second></div>
        </div>"#);
    let pages = doc.paged_layout.as_deref().unwrap();
    assert_eq!(pages.pages.len(), 2);
    assert_eq!(top_of(&doc, "first"), 10.0);
    assert_eq!(top_of(&doc, "second"), pages.pages[1].flow_top + 12.0);
}

#[test]
fn unforced_content_flows_onto_following_pages() {
    let (_renderer, doc) = paged(r#"<style>body{margin:0}div{height:30px;contain:size}</style>
        <div id=a></div><div id=b></div><div id=c></div><div id=d></div>"#);
    // 30 + 30 fit the 80px page; the third, monolithic, would cross it and
    // starts page 2.
    assert_eq!(top_of(&doc, "b"), 30.0);
    assert_eq!(top_of(&doc, "c"), 80.0);
    assert_eq!(top_of(&doc, "d"), 110.0);
    assert_eq!(doc.paged_layout.as_deref().unwrap().pages.len(), 2);
    // An empty block with a height has no content that is monolithic: its
    // empty space breaks anywhere (css-break-3 §4.4, the same rule column
    // flows follow), so the third slices 20/10 at the page end.
    let (_renderer, doc) = paged(r#"<style>body{margin:0}div{height:30px}</style>
        <div id=a></div><div id=b></div><div id=c></div><div id=d></div>"#);
    assert_eq!(top_of(&doc, "c"), 60.0);
    assert_eq!(top_of(&doc, "d"), 90.0);
}

#[test]
fn page_breaks_do_not_break_columns_and_column_breaks_do_not_break_pages() {
    // Screen: `break-before: page` inside a multicol does not force a
    // column break.
    let mut renderer = Renderer::new();
    let doc = renderer.load_html_vp(r#"<style>body{margin:0}</style>
        <div style="columns:2;column-gap:0;column-fill:auto;height:100px;width:200px"><div id=a>A</div>
        <div id=b style="break-before:page">B</div></div>"#, 400.0, 300.0);
    assert!(doc.paged_layout.is_none());
    let b = doc.get_bounding_client_rect(doc.get_element_by_id("b").unwrap()).unwrap();
    assert_eq!(b.x, 0.0, "B stays in the first column");
    // Paged: `break-before: column` outside a multicol does not break pages.
    let (_renderer, doc) = paged(r#"<style>body{margin:0}div{height:20px}</style>
        <div id=a></div><div id=b style="break-before:column"></div>"#);
    assert_eq!(top_of(&doc, "b"), 20.0);
    assert_eq!(doc.paged_layout.as_deref().unwrap().pages.len(), 1);
}

#[test]
fn page_area_is_the_viewport_and_at_page_rules_size_pages() {
    let html = r#"<style>@page{size:300px 200px;margin:20px 30px}body{margin:0}
        #a{height:100vh;width:100vw}</style><div id=a></div><div id=b>x</div>"#;
    let mut renderer = Renderer::new();
    renderer.layout_engine().paged = Some(SETUP);
    let probe = renderer.load_html_vp(html, 180.0, 80.0);
    // 300 − 2×30 by 200 − 2×20; undeclared descriptors would take `SETUP`.
    assert_eq!(probe.first_page_area(SETUP), (240.0, 160.0));
    let mut renderer = Renderer::new();
    renderer.layout_engine().paged = Some(SETUP);
    let doc = renderer.load_html_vp(html, 240.0, 160.0);
    assert_eq!(top_of(&doc, "b"), 160.0, "100vh is the page area height");
    let pages = doc.paged_layout.as_deref().unwrap();
    assert_eq!(pages.pages.len(), 2);
    assert_eq!(pages.pages[1].size, (300.0, 200.0));
    assert_eq!(pages.pages[1].margin, [20.0, 30.0, 20.0, 30.0]);
}

#[test]
fn logical_page_margins_follow_the_root_writing_mode() {
    let (_renderer, doc) = paged(r#"<style>
        @page { size:600px 400px; margin:0; margin-inline-start:50px }
        @page :first { margin-inline-start:0; margin-block-start:50px }
        :root { writing-mode:vertical-rl }
        body { margin:0 }
    </style><div style="height:200vh">first<br>second</div>"#);
    let setup = SETUP;
    let first = doc.resolve_page_context(0, None, setup);
    let next = doc.resolve_page_context(1, None, setup);
    // In vertical-rl LTR, block-start is the right edge and inline-start is
    // the top edge. The :first rule overrides inline-start and sets block-start.
    assert_eq!(first.margin, [0.0, 50.0, 0.0, 0.0]);
    assert_eq!(next.margin, [50.0, 0.0, 0.0, 0.0]);
}

#[test]
fn logical_page_edges_follow_page_context_axes() {
    let (_renderer, doc) = paged(r#"<style>
        @page {
            size:400px 800px;
            margin-inline:2% 6%;
            margin-block:8% 20%;
            padding:1px;
            padding-inline:2% 6%;
            padding-block:8% 20%;
            writing-mode:vertical-rl;
        }
        @page :first { margin-right:33px; padding-left:81px }
        :root { writing-mode:horizontal-tb }
        body { margin:0 }
    </style><div>content</div>"#);
    assert_eq!(doc.root.style.text.writing_mode, crate::types::WritingMode::HorizontalTB);
    let page = doc.resolve_page_context(0, None, SETUP);
    assert_eq!(page.margin, [16.0, 33.0, 48.0, 80.0]);
    let page = &doc.paged_layout.as_deref().unwrap().pages[0];
    assert_eq!(page.edges, [16.0, 32.0, 48.0, 81.0]);
}

#[test]
fn page_sides_follow_the_principal_writing_mode() {
    let sides = "@page :left { margin-left: 11px } @page :right { margin-left: 22px }";
    let margins = |axis: &str| {
        let html = format!("<style>{sides} html {{{axis}}}</style><div>Body</div>");
        let (_renderer, doc) = paged(&html);
        [0, 1].map(|index| doc.resolve_page_context(index, None, SETUP).margin[3])
    };
    assert_eq!(margins("writing-mode: vertical-rl; direction: ltr"), [11.0, 22.0]);
    assert_eq!(margins("writing-mode: vertical-lr; direction: rtl"), [22.0, 11.0]);
    assert_eq!(margins("direction: rtl"), [11.0, 22.0]);
}

#[test]
fn a_forced_first_sheet_preserves_its_side_and_first_page_selector() {
    let sides = "@page :left { margin-left: 11px } @page :right { margin-left: 22px }
        @page :first { margin-top: 7px }";
    let cases = [
        ("html { break-before: left }", "<div>Body</div>", 11.0),
        ("html { direction: rtl } #start { break-before: verso }", "<main><div id=start>Body</div></main>", 22.0),
        ("#inside { break-before: left }", "Text before<div id=inside>Body</div>", 22.0),
    ];
    for (rule, content, left) in cases {
        let (_renderer, doc) = paged(&format!("<style>{sides}{rule}</style>{content}"));
        let first = &doc.paged_layout.as_deref().unwrap().pages[0];
        assert_eq!(first.margin[0], 7.0, "{rule}");
        assert_eq!(first.margin[3], left, "{rule}");
        assert_eq!(first.flow_top, 0.0, "{rule}");
        assert_eq!(doc.first_page_area(SETUP).0, 190.0 - left, "{rule}");
    }
}

#[test]
fn forced_page_sides_insert_styled_blank_sheets_in_both_axes() {
    for (writing_mode, side) in [("horizontal-tb", "right"), ("vertical-rl", "left")] {
        let html = format!("<style>
            @page {{ size: 200px 100px; margin: 10px }}
            @page :blank {{ size: 150px 90px; margin-top: 7px }}
            html {{ writing-mode: {writing_mode} }}
            body {{ margin: 0 }}
            div {{ width: 12px; height: 16px }}
            #second {{ break-before: {side} }}
            </style><div></div><div id=second></div>");
        let (_renderer, doc) = paged(&html);
        let pages = &doc.paged_layout.as_deref().unwrap().pages;
        assert_eq!(pages.len(), 3, "{writing_mode}");
        assert_eq!(pages[0].size, (200.0, 100.0), "{writing_mode}");
        assert_eq!(pages[1].size, (150.0, 90.0), "{writing_mode}");
        assert_eq!(pages[1].margin[0], 7.0, "{writing_mode}");
        assert_eq!(pages[2].size, (200.0, 100.0), "{writing_mode}");
        assert_eq!(pages[2].flow_top, 153.0, "{writing_mode}");
        assert_eq!(top_of(&doc, "second"), pages[2].flow_top, "{writing_mode}");
    }
}

#[test]
fn nested_page_break_after_keeps_its_side_until_a_conflicting_break_before() {
    for (following, sheets) in [("page", 3), ("left", 2)] {
        let html = format!("<style>
            body {{ margin: 0 }}
            main {{ padding-top: 1px }}
            div {{ height: 16px }}
            #first {{ break-after: right }}
            #second {{ break-before: {following} }}
            </style><main><div id=first></div><div id=second></div></main>");
        let (_renderer, doc) = paged(&html);
        let pages = &doc.paged_layout.as_deref().unwrap().pages;
        assert_eq!(pages.len(), sheets, "{following}");
        assert_eq!(top_of(&doc, "second"), (sheets - 1) as f32 * 80.0, "{following}");
    }
}

#[test]
fn vertical_print_flow_advances_in_the_block_axis() {
    for mode in ["vertical-rl", "vertical-lr"] {
        let html = format!("<style>
            :root{{writing-mode:{mode}}}body{{margin:0}}
            @page{{size:200px 100px;margin:10px}}
            div{{width:180px;height:80px}}#first{{background:red}}
            #second{{background:blue;break-before:page}}
        </style><div id=first></div><div id=second></div>");
        let (mut renderer, mut doc) = paged(&html);
        let sheets = renderer.render_pages(&mut doc, 1.0);
        assert_eq!(sheets.len(), 2, "{mode}");
        assert_eq!(sheets[0].pixel(100, 50).unwrap().red(), 255, "{mode}");
        assert_eq!(sheets[0].pixel(100, 50).unwrap().blue(), 0, "{mode}");
        assert_eq!(sheets[1].pixel(100, 50).unwrap().blue(), 255, "{mode}");
        assert_eq!(sheets[1].pixel(100, 50).unwrap().red(), 0, "{mode}");
    }
}

#[test]
fn print_defaults_apply_per_undeclared_page_descriptor() {
    let mut sheet = crate::css::Stylesheet::default();
    sheet.parse_and_add("@page { margin-left: 5px } @page :first { size: auto }");
    let first = sheet.resolve_page_with(&crate::css::page::PageInfo::nth(0, false), (480.0, 288.0), [48.0; 4]);
    assert_eq!((first.width, first.height), (480.0, 288.0));
    assert_eq!(first.margin, [48.0, 48.0, 48.0, 5.0]);
    // Screen-facing resolution keeps its US Letter, zero-margin defaults.
    let plain = sheet.resolve_page(&crate::css::page::PageInfo::nth(1, false));
    assert_eq!(plain.margin, [0.0, 0.0, 0.0, 5.0]);
}

#[test]
fn render_pages_paints_each_page_area_and_repeats_fixed_boxes() {
    let (mut renderer, mut doc) = paged(r#"<style>body{margin:0}
        .p{height:80px}#one{background:rgb(255,0,0)}#two{background:rgb(0,0,255)}
        #f{position:fixed;left:0;bottom:0;width:10px;height:10px;background:rgb(0,128,0)}</style>
        <div class=p id=one></div><div class=p id=two></div><div id=f></div>"#);
    let pages = renderer.render_pages(&mut doc, 1.0);
    assert_eq!(pages.len(), 2);
    let pixel = |page: &tiny_skia::Pixmap, x: u32, y: u32| {
        let p = page.pixel(x, y).unwrap();
        (p.red(), p.green(), p.blue())
    };
    for (page, color) in pages.iter().zip([(255, 0, 0), (0, 0, 255)]) {
        assert_eq!((page.width(), page.height()), (200, 100));
        assert_eq!(pixel(page, 5, 5), (255, 255, 255), "margin");
        assert_eq!(pixel(page, 100, 20), color, "page area");
        // The fixed box sits at the bottom left of every page area.
        assert_eq!(pixel(page, 15, 85), (0, 128, 0), "fixed box");
    }
}

#[test]
fn page_orientation_rotates_fixed_content_after_layout() {
    for (direction, marked_corner) in [("rotate-left", (0, 79)), ("rotate-right", (39, 0))] {
        let (mut renderer, mut doc) = paged_with(&format!(r#"<style>
            @page {{ size: 80px 40px; margin: 0; page-orientation: {direction} }}
            body {{ margin: 0 }}
            div {{ position: fixed; inset: 0 auto auto 0; width: 8px; height: 6px; background: red }}
            </style><div></div>"#), SETUP);
        let layout = doc.paged_layout.as_deref().unwrap();
        assert_eq!(layout.pages[0].size, (80.0, 40.0));
        assert_eq!(layout.area, (80.0, 40.0));
        let pages = renderer.render_pages(&mut doc, 1.0);
        assert_eq!(pages.len(), 1);
        let page = &pages[0];
        assert_eq!((page.width(), page.height()), (40, 80));
        let pixel = |x, y| {
            let p = page.pixel(x, y).unwrap();
            (p.red(), p.green(), p.blue())
        };
        assert_eq!(pixel(marked_corner.0, marked_corner.1), (255, 0, 0), "{direction}");
        assert_eq!(pixel(0, 0), (255, 255, 255), "{direction}");
    }
}

#[test]
fn margin_box_content_uses_page_counters_and_generation_rules() {
    use crate::css::page::margin_box_content;
    use crate::types::GeneratedContentPart::Text;
    let mut sheet = crate::css::Stylesheet::default();
    sheet.parse_and_add("@counter-style stars { system: cyclic; symbols: '*'; }");
    let margin_box_content = |content: &str, page, pages, quotes| margin_box_content(content, page, pages, quotes, &sheet);
    assert_eq!(margin_box_content("counter(page, stars)", 3, 5, None), Some(vec![Text("*".into())]));
    assert_eq!(margin_box_content(r#""Page " counter(page) " of " counter(pages)"#, 2, 5, None),
        Some(vec![Text("Page 2 of 5".into())]));
    assert_eq!(margin_box_content(r#"counter(page, upper-roman)"#, 4, 5, None), Some(vec![Text("IV".into())]));
    assert_eq!(margin_box_content(r#"counters(foo, ".")"#, 1, 1, None), Some(vec![Text("0".into())]));
    // An empty string is content; `none`, `normal` and invalid values
    // generate no box (css-page-3 §4.1).
    assert_eq!(margin_box_content(r#""""#, 1, 1, None), Some(vec![]));
    for value in ["none", "normal", "bogus(", "12px"] {
        assert_eq!(margin_box_content(value, 1, 1, None), None, "{value}");
    }
}

#[test]
fn generated_margin_boxes_fill_their_page_margin_slots() {
    let (mut renderer, mut doc) = paged(r#"<style>body{margin:0}
        @page { @top-left { content: ""; background: rgb(0,0,255) }
            @bottom-right-corner { content: none; background: rgb(255,0,0) } }</style>x"#);
    let pages = renderer.render_pages(&mut doc, 1.0);
    let pixel = |x: u32, y: u32| { let p = pages[0].pixel(x, y).unwrap(); (p.red(), p.green(), p.blue()) };
    // Alone in its row, top-left takes the whole width between the corners,
    // and the page's top margin's height.
    assert_eq!(pixel(15, 5), (0, 0, 255));
    assert_eq!(pixel(185, 5), (0, 0, 255));
    assert_eq!(pixel(5, 5), (255, 255, 255), "the corner is not generated");
    assert_eq!(pixel(195, 95), (255, 255, 255), "content: none generates no box");
}

#[test]
fn named_pages_follow_anonymous_blocks_and_skip_flex_items() {
    // The inline canvas sits in an anonymous block on the body's page `a`;
    // the `page: b` block after it starts a new page (css-page-3 §5.1).
    let (_renderer, doc) = paged(r#"<style>body{margin:0;page:a}</style>
        <canvas height=1 style="page:b"></canvas><div id=b style="page:b">b</div>"#);
    assert_eq!(top_of(&doc, "b"), 80.0);
    // Named pages on flex items neither break between them nor around the
    // container (WPT page-name-flex-001).
    let (_renderer, doc) = paged(r#"<style>body{margin:0}</style><div>a</div>
        <div style="display:flex;flex-direction:column"><div style="page:b">b</div>
        <div id=c style="page:c">c</div></div><div id=d>d</div>"#);
    assert_eq!(doc.paged_layout.as_deref().unwrap().pages.len(), 1);
    assert!(top_of(&doc, "d") < 80.0);
}

#[test]
fn positioned_boxes_past_the_flow_continue_on_following_pages() {
    // Below the last page the flow filled, absolutely positioned boxes go to
    // further pages (rows of the page flow, css-multicol-2 §4.2), not beside
    // it, and the document has as many pages as they reach.
    let (_renderer, doc) = paged(r#"<style>body{margin:0}</style>
        <div id=x style="position:absolute;bottom:-100vh">x</div>
        <div id=y style="position:absolute;bottom:-200vh">y</div>"#);
    assert_eq!(doc.paged_layout.as_deref().unwrap().pages.len(), 3);
    for id in ["x", "y"] {
        let id = doc.get_element_by_id(id).unwrap();
        assert_eq!(doc.get_bounding_client_rect(id).unwrap().x, 0.0);
    }
}

#[test]
fn content_visibility_auto_boxes_on_later_pages_are_laid_out() {
    // css-contain-2 §4.1: printed content is relevant to the user, so an
    // `auto` box on page 3 keeps its contents; judging relevance once the
    // pages exist costs exactly one more page-flow layout.
    let html = |visibility: &str| format!(r#"<style>body{{margin:0}}</style><div style="height:170px"></div>
        <div style="content-visibility:{visibility}"><span id=t>Hello</span></div>"#);
    let layouts = |visibility: &str| {
        let before = crate::layout::paged::PAGE_FLOW_LAYOUTS.with(|count| count.get());
        let (_renderer, doc) = paged(&html(visibility));
        let after = crate::layout::paged::PAGE_FLOW_LAYOUTS.with(|count| count.get());
        let t = doc.get_element_by_id("t").unwrap();
        let rect = doc.get_bounding_client_rect(t).unwrap();
        assert!(rect.w > 0.0 && rect.y >= 160.0, "{visibility}: {rect:?}");
        assert_eq!(doc.paged_layout.as_deref().unwrap().pages.len(), 3);
        after - before
    };
    let visible = layouts("visible");
    assert_eq!(layouts("auto"), visible + 1);
}

#[test]
fn margin_boxes_paint_clockwise_from_the_top_left_corner() {
    // css-page-3 §4.4: right-bottom paints before bottom-right-corner, so
    // the corner covers the side box's overhang (WPT css-page
    // `margin-boxes/paint-order-001`/`-002`).
    let (mut renderer, mut doc) = paged(r#"<style>body{margin:0}
        @page { @bottom-right-corner { content: ""; background: rgb(255,0,0) }
            @right-bottom { content: ""; background: rgb(0,0,255); margin-bottom: -10px } }</style>x"#);
    let pages = renderer.render_pages(&mut doc, 1.0);
    let pixel = |x: u32, y: u32| { let p = pages[0].pixel(x, y).unwrap(); (p.red(), p.green(), p.blue()) };
    assert_eq!(pixel(195, 50), (0, 0, 255), "right-bottom fills the right margin");
    assert_eq!(pixel(195, 95), (255, 0, 0), "the corner paints over the overhang");
}

/// The first page's margin-box render tree.
fn margin_boxes(html: &str) -> crate::types::WebCore {
    let (mut renderer, doc) = paged(html);
    let paged = doc.paged_layout.as_deref().expect("paged layout");
    let page = paged.pages[0].clone();
    let count = paged.pages.len();
    let root_axes = (doc.root.style.text.writing_mode, doc.root.style.text.direction);
    crate::layout::paged::margin_box_tree(renderer.layout_engine(), &page, count,
        &doc.stylesheet, &doc.base_url, root_axes, false).expect("margin boxes")
}

fn text_runs(root: &crate::types::WebCore) -> Vec<&crate::types::WebCore> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if node.tag == "#text" { out.push(node); }
        stack.extend(node.children.iter().rev());
    }
    out
}

#[test]
fn vertical_right_margin_box_allocates_its_intrinsic_height() {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf")).expect("WPT Ahem");
    let mut renderer = Renderer::from_font_system(fonts);
    renderer.layout_engine().paged = Some(SETUP);
    let doc = renderer.load_html_vp(r#"<!doctype html><style>
        @page {
            size: 512px 432px;
            margin: 96px;
            font: 16px/1 Ahem;
            @right-top {
                text-align: left;
                vertical-align: top;
                writing-mode: vertical-rl;
                content: "x x xxxxxx x x x x x x x x x x";
            }
            @right-bottom {
                text-align: left;
                vertical-align: top;
                writing-mode: vertical-rl;
                content: "x x x x x x x x x x x x x x x x xx";
            }
        }
        </style>"#, 320.0, 240.0);
    let paged = doc.paged_layout.as_deref().unwrap();
    let axes = (doc.root.style.text.writing_mode, doc.root.style.text.direction);
    let margin_boxes = crate::layout::paged::margin_box_tree(renderer.layout_engine(),
        &paged.pages[0], paged.pages.len(), &doc.stylesheet, &doc.base_url, axes, false).unwrap();
    let rects = margin_boxes.children.iter().map(|holder| holder.layout.border_rect).collect::<Vec<_>>();
    assert_eq!(rects, [Rect::new(416.0, 96.0, 96.0, 144.0), Rect::new(416.0, 240.0, 96.0, 96.0)]);
}

#[test]
fn margin_boxes_cascade_logical_and_physical_sizes_in_order() {
    let tree = margin_boxes(r#"<style>
        @page {
            size: 320px 256px;
            margin: 0 96px 0 0;
            @right-top {
                writing-mode: vertical-rl;
                width: 12px;
                block-size: 32px;
                height: 40px;
                margin: auto;
                content: "A";
            }
            @right-bottom {
                writing-mode: vertical-rl;
                block-size: 32px;
                width: 24px;
                height: 40px;
                margin: auto;
                content: "B";
            }
        }
    </style>"#);
    let widths: Vec<_> = tree.children.iter()
        .map(|holder| holder.children[0].layout.border_rect.w)
        .collect();
    assert_eq!(widths, [32.0, 24.0]);
}

#[test]
fn margin_boxes_inherit_root_axes_and_can_override_them() {
    use crate::types::{Direction, WritingMode};
    let tree = margin_boxes(r#"<style>
        html { writing-mode: vertical-rl; direction: rtl; }
        @page {
            @top-left { content: "inherit"; }
            @top-right { writing-mode: initial; direction: ltr; content: "reset"; }
        }
    </style>"#);
    let runs = text_runs(&tree);
    let axes = |text| {
        let run = runs.iter().find(|run| run.text == text).expect("margin text");
        (run.style.text.writing_mode, run.style.text.direction)
    };
    assert_eq!(axes("inherit"), (WritingMode::VerticalRL, Direction::RTL));
    assert_eq!(axes("reset"), (WritingMode::HorizontalTB, Direction::LTR));
}

#[test]
fn margin_box_percentages_refer_to_the_margin_area_and_boxes_hug_the_page_area() {
    // css-page-3 §4.3: a top box's `width: 20%` is a fifth of the 200px
    // between the side margins, its `height: 20%` a fifth of the 50px top
    // margin, and a box shorter than the margin sits against the page area
    // (WPT css-page `margin-boxes/dimensions-001`/`-002`).
    let (mut renderer, mut doc) = paged(r#"<style>body{margin:0}
        @page { size: 300px 200px; margin: 50px;
            @top-left { content: ""; background: rgb(0,0,255); width: 20%; height: 20% } }</style>x"#);
    let pages = renderer.render_pages(&mut doc, 1.0);
    let pixel = |x: u32, y: u32| { let p = pages[0].pixel(x, y).unwrap(); (p.red(), p.green(), p.blue()) };
    assert_eq!(pixel(52, 41), (0, 0, 255));
    assert_eq!(pixel(88, 49), (0, 0, 255));
    assert_eq!(pixel(52, 38), (255, 255, 255), "10px tall, at the bottom of the margin");
    assert_eq!(pixel(92, 45), (255, 255, 255), "40px wide");
}

#[test]
fn an_auto_center_margin_box_takes_what_fixed_side_boxes_leave() {
    // The imaginary AC box of two fixed 20px side boxes is 40px and
    // inflexible: top-center takes the other 160px (css-page-3 §4.3.2; WPT
    // css-page `margin-boxes/auto-margins-001`).
    let (mut renderer, mut doc) = paged(r#"<style>body{margin:0}
        @page { size: 300px 200px; margin: 50px;
            @top-left { content: ""; width: 20px; background: rgb(255,0,0) }
            @top-center { content: ""; background: rgb(0,0,255) }
            @top-right { content: ""; width: 20px; background: rgb(255,0,0) } }</style>x"#);
    let pages = renderer.render_pages(&mut doc, 1.0);
    let pixel = |x: u32, y: u32| { let p = pages[0].pixel(x, y).unwrap(); (p.red(), p.green(), p.blue()) };
    assert_eq!(pixel(65, 25), (255, 0, 0));
    assert_eq!(pixel(75, 25), (0, 0, 255));
    assert_eq!(pixel(225, 25), (0, 0, 255));
    assert_eq!(pixel(235, 25), (255, 0, 0));
}

#[test]
fn margin_box_font_sizes_and_quotes_come_from_the_page_context_once() {
    // `font-size: 0.5em` in the page context is half the initial 16px, not
    // compounded through the margin box's nested render boxes (WPT css-page
    // `margin-boxes/alignment-001`); `quotes` on a margin box picks its
    // quote marks (`margin-boxes/content-002`).
    let tree = margin_boxes(r#"<style>body{margin:0}
        @page { font-size: 0.5em;
            @top-left { content: open-quote "a" close-quote; quotes: "[" "]" }
            @top-right { content: "b"; font-size: 2em } }</style>x"#);
    let runs = text_runs(&tree);
    let find = |text: &str| runs.iter().find(|run| &*run.text == text).unwrap_or_else(|| panic!("{text}: {:?}",
        runs.iter().map(|run| run.text.to_string()).collect::<Vec<_>>()));
    assert_eq!(find("[a]").style.font.font_size, crate::types::CssLength::Px(8.0));
    assert_eq!(find("b").style.font.font_size, crate::types::CssLength::Px(16.0));
    // A bare `monospace` page context scales the 13px fixed-pitch default
    // (alignment-001: `font-family: monospace; font-size: 0.7em`).
    let tree = margin_boxes(r#"<style>body{margin:0}
        @page { font-family: monospace; font-size: 0.5em; @top-left { content: "m" } }</style>x"#);
    let runs = text_runs(&tree);
    let run = runs.iter().find(|run| &*run.text == "m").expect("m");
    assert_eq!(run.style.font.font_size, crate::types::CssLength::Px(6.5));
}

#[test]
fn page_context_counters_carry_increments_and_keep_resets_to_their_page() {
    let counter = |page: &crate::layout::paged::PageBox, name: &str| page.counters.iter()
        .find(|(existing, _)| existing == name).map(|(_, value)| *value);
    // The root's `foo` starts at 10; every page increments it, and left
    // pages reset it for themselves only (WPT css-page
    // `margin-boxes/content-010`, `-012`).
    let (_renderer, doc) = paged(r#"<style>html{counter-reset:foo 10}body{margin:0}
        @page { counter-increment: foo } @page :left { counter-reset: foo 5 }
        div{height:20px;break-before:page}</style><div></div><div></div><div></div><div></div>"#);
    let pages = &doc.paged_layout.as_deref().unwrap().pages;
    assert_eq!(pages.iter().map(|page| counter(page, "foo")).collect::<Vec<_>>(),
        [Some(11), Some(6), Some(12), Some(6)]);
    assert_eq!(pages.iter().map(|page| counter(page, "page")).collect::<Vec<_>>(),
        [Some(1), Some(2), Some(3), Some(4)]);
    // Naming `page` in `counter-increment` replaces its automatic +1
    // (`margin-boxes/content-008`).
    let (_renderer, doc) = paged(r#"<style>body{margin:0}@page { counter-increment: page 2 }
        div{height:20px;break-before:page}</style><div></div><div></div><div></div>"#);
    let pages = &doc.paged_layout.as_deref().unwrap().pages;
    assert_eq!(pages.iter().map(|page| counter(page, "page")).collect::<Vec<_>>(), [Some(2), Some(4), Some(6)]);
    // A margin box's own operations stay in it (`margin-boxes/content-011`).
    let tree = margin_boxes(r#"<style>html{counter-reset:foo 10}body{margin:0}
        @page { counter-increment: foo;
            @top-left { content: counters(foo, "."); }
            @bottom-left { counter-reset: foo 2; counter-increment: foo; content: counters(foo, "."); } }</style>x"#);
    let texts: Vec<String> = text_runs(&tree).iter().map(|run| run.text.to_string()).collect();
    assert_eq!(texts, ["11", "3"]);
}

#[test]
fn margin_boxes_can_read_nested_document_counters_at_a_page_break() {
    let (mut renderer, doc) = paged(r#"<style>
        @page {
            size: 480px 288px;
            margin: 48px;
            @top-left { content: counters(chapter, "."); }
            @bottom-left { counter-reset: chapter 13; content: counters(chapter, "."); }
        }
        html { counter-reset: chapter 3; }
        body { margin: 0; }
        .banner, .increment { height: 24px; }
        section { counter-reset: chapter 7; }
        .increment { counter-increment: chapter 2; }
        .continued { height: 180px; }
        .after { height: 240px; }
        </style><div class="banner"></div>
        <section><div class="increment"></div><div class="continued"></div></section>
        <div class="after"></div>"#);
    let layout = doc.paged_layout.as_deref().unwrap();
    let root_axes = (doc.root.style.text.writing_mode, doc.root.style.text.direction);
    assert_eq!(layout.pages.len(), 3);
    for (page, chapter) in layout.pages.iter().zip(["3", "3.9", "3"]) {
        let tree = crate::layout::paged::margin_box_tree(renderer.layout_engine(), page,
            layout.pages.len(), &doc.stylesheet, &doc.base_url, root_axes, false).unwrap();
        let runs = text_runs(&tree);
        let values: Vec<&str> = runs.iter().map(|run| run.text.as_ref()).collect();
        assert_eq!(values, [chapter, "13"]);
    }
}

#[test]
fn margin_boxes_load_background_and_generated_images() {
    // css-page-3 §4.1, §4.4: a margin box's background image and its
    // `content` images are loaded and painted (WPT css-page
    // `margin-boxes/background-001`, `content-003`).
    let lime = "data:image/svg+xml,%3Csvg%20xmlns='http://www.w3.org/2000/svg'%20width='20'%20height='20'%3E%3Crect%20width='20'%20height='20'%20fill='lime'/%3E%3C/svg%3E";
    let (mut renderer, mut doc) = paged(&format!(r#"<style>body{{margin:0}}
        @page {{ size: 300px 200px; margin: 50px;
            @top-left {{ content: ""; background: url("{lime}") }}
            @bottom-left {{ content: url("{lime}"); text-align: left; vertical-align: top }} }}</style>x"#));
    let pages = renderer.render_pages(&mut doc, 1.0);
    let pixel = |x: u32, y: u32| { let p = pages[0].pixel(x, y).unwrap(); (p.red(), p.green(), p.blue()) };
    assert_eq!(pixel(60, 10), (0, 255, 0), "background image tiles the top margin box");
    assert_eq!(pixel(240, 40), (0, 255, 0));
    assert_eq!(pixel(55, 155), (0, 255, 0), "the generated image at the bottom box's top left");
    assert_eq!(pixel(80, 155), (255, 255, 255), "20px wide");
}

#[test]
fn page_rules_cascade_by_layer_before_specificity() {
    // css-cascade-5 §6.4.4 orders `@page` rules as style rules: the later
    // layer wins over source order and specificity, unlayered rules win
    // over layered ones, and `!important` reverses the layer order (WPT
    // css-page `layers-002`..`-004`).
    let margin = |css: &str| {
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add(css);
        let info = crate::css::page::PageInfo { name: Some("b"), ..crate::css::page::PageInfo::nth(0, false) };
        sheet.resolve_page_with(&info, (300.0, 200.0), [5.0; 4]).margin[0]
    };
    assert_eq!(margin("@layer l2, l1; @layer l1 { @page { margin: 10px } } @layer l2 { @page b:first { margin: 0 } }"), 10.0);
    assert_eq!(margin("@layer l1 { @page b { margin: 10px } } @page { margin: 20px }"), 20.0);
    assert_eq!(margin("@layer l1, l2; @layer l1 { @page { margin: 10px !important } } @layer l2 { @page { margin: 30px !important } }"), 10.0);
}

#[test]
fn the_root_box_starts_at_the_top_of_the_first_page() {
    // CSS 2.1 §8.3.1: the root's margins do not collapse with its first
    // child's, so `<body>`'s 8px margin stays inside `<html>`, which starts
    // at the page area's top as on screen; the canvas background (from
    // `<body>`) is positioned against it (WPT css-page
    // `page-background-001`/`-002`).
    let (_renderer, doc) = paged(r#"<!doctype html><style>body{margin-left:20px}</style>text"#);
    let html = &doc.root;
    let html = if html.tag == "html" { html } else { html.children.iter().find(|child| child.tag == "html").unwrap() };
    let body = html.children.iter().find(|child| child.tag == "body").unwrap();
    assert_eq!((html.layout.border_rect.x, html.layout.border_rect.y), (0.0, 0.0));
    assert_eq!((body.layout.border_rect.x, body.layout.border_rect.y), (20.0, 8.0));
}

#[test]
fn margin_boxes_ignore_positioning_transforms_and_columns() {
    // WPT css-page `margin-boxes/inapplicable-properties` (with Chrome):
    // `rotate`, `top`/`left`, `columns` and `display` do not apply to a
    // margin box; it stays a green square in its corner.
    let (mut renderer, mut doc) = paged(r#"<style>body{margin:0}
        @page { size: 300px 200px; margin: 50px;
            @top-left-corner { content: ""; position: relative; display: none; columns: 2; rotate: 45deg;
                top: 20px; left: 30px; width: 50px; height: 50px; background: rgb(0,128,0) } }</style>x"#);
    let pages = renderer.render_pages(&mut doc, 1.0);
    let pixel = |x: u32, y: u32| { let p = pages[0].pixel(x, y).unwrap(); (p.red(), p.green(), p.blue()) };
    assert_eq!(pixel(1, 1), (0, 128, 0));
    assert_eq!(pixel(48, 48), (0, 128, 0));
    assert_eq!(pixel(60, 30), (255, 255, 255));
}

#[test]
fn an_auto_center_margin_box_resolves_against_each_doubled_side() {
    use crate::layout::paged::resolve_row_for_test as row;
    // WPT css-page `margin-boxes/dimensions-007` (in em): the left side
    // doubled leaves the center 9.5 of 20, the right one 14.6; the
    // narrower center wins and the sides share the rest.
    let [left, center, right] = row(20.0, [Some((None, 9.0, 1.0)), Some((None, 17.0, 1.0)), Some((None, 3.0, 1.0))]);
    assert_eq!((left, center, right), (5.25, 9.5, 5.25));
    // Its bottom row: here the right side decides (center 5).
    let [_, center, _] = row(20.0, [Some((None, 51.0, 3.0)), Some((None, 36.0, 4.0)), Some((None, 23.0, 7.0))]);
    assert_eq!(center, 5.0);
    // Three empty boxes share the row in thirds (`dimensions-010`).
    assert_eq!(row(30.0, [Some((None, 0.0, 0.0)), Some((None, 0.0, 0.0)), Some((None, 0.0, 0.0))]),
        [10.0, 10.0, 10.0]);
}

#[test]
fn a_margin_box_keeps_its_resolved_size_when_its_content_is_taller() {
    // left-top gets the 50px left-bottom leaves of the 100px row; its 20
    // lines overflow it, not its background (WPT css-page
    // `margin-boxes/dimensions-008`).
    let (mut renderer, mut doc) = paged(r#"<style>body{margin:0}
        @page { size: 300px 200px; margin: 50px; white-space: pre-wrap;
            @left-top { content: "a\a b\a c\a d\a e\a f\a g\a h\a i\a j\a k\a l\a m\a n\a o\a p\a q\a r\a s\a t";
                background: rgb(0,0,255) }
            @left-bottom { content: ""; height: 50px; background: rgb(255,0,0) } }</style>x"#);
    let pages = renderer.render_pages(&mut doc, 1.0);
    let pixel = |x: u32, y: u32| { let p = pages[0].pixel(x, y).unwrap(); (p.red(), p.green(), p.blue()) };
    assert_eq!(pixel(45, 60), (0, 0, 255));
    assert_eq!(pixel(45, 140), (255, 0, 0));
}

#[test]
fn margin_box_z_index_orders_boxes_and_negative_ones_go_under_the_content() {
    // css-page-3 §4.4 (WPT css-page `margin-boxes/paint-order-003`): a
    // higher `z-index` paints over clockwise order, and a negative one
    // under the page area's content, which here overlaps it.
    let (mut renderer, mut doc) = paged(r#"<style>body{margin:0}div{height:80px;background:rgb(0,0,255)}
        @page { size: 300px 200px; margin: 50px;
            @top-left-corner { content: ""; background: rgb(0,128,0); z-index: 2 }
            @top-left { content: ""; background: rgb(255,0,0); margin-left: -20px; z-index: 1 }
            @bottom-left-corner { content: ""; width: 50px; height: 50px; margin-top: -30px; margin-right: -30px;
                background: rgb(255,255,0); z-index: -1 } }</style><div></div>"#);
    let pages = renderer.render_pages(&mut doc, 1.0);
    let pixel = |x: u32, y: u32| { let p = pages[0].pixel(x, y).unwrap(); (p.red(), p.green(), p.blue()) };
    assert_eq!(pixel(40, 25), (0, 128, 0), "the corner's higher z-index wins over top-left's overhang");
    // The yellow box spans x 30..80, y 120..170.
    assert_eq!(pixel(35, 165), (255, 255, 0));
    assert_eq!(pixel(60, 125), (0, 0, 255), "the content covers the negative z-index box");
}

#[test]
fn transformed_overflow_does_not_add_pages() {
    // WPT css/printing `huge-font-crash-print`: `transform: scale(50)` on
    // nested absolutely positioned boxes reaches far below the page, but a
    // transform only moves painting; pages come from where boxes are laid
    // out (css-break-3 §2: fragmentation follows the layout, and
    // transforms apply after it), so the print stays one page.
    let (_renderer, doc) = paged(r#"<style>*{position:absolute;transform:scale(50);border-style:solid dashed;border-right:none}
        </style><q id=a><font id=b><q><menu><data>"#);
    let pages = doc.paged_layout.as_deref().expect("paged layout").pages.len();
    assert!(pages <= 2, "{pages} pages");
    // An untransformed absolutely positioned box far below the flow is laid
    // out there: the pages reach it (its border box spans 300..320 of 80px
    // pages, so page 4 holds it).
    let (_renderer, doc) = paged(r#"<style>body{margin:0}</style>x
        <div style="position:absolute;top:300px;width:10px;height:20px"></div>"#);
    assert_eq!(doc.paged_layout.as_deref().expect("paged layout").pages.len(), 4);
}

#[test]
fn page_background_images_are_positioned_against_the_page_box() {
    // css-page-3 §3.3 (WPT css-page `page-background-005`): the image is
    // placed by `background-origin` within the page box (inside its
    // margins), not at the sheet's corner.
    let lime = "data:image/svg+xml,%3Csvg%20xmlns='http://www.w3.org/2000/svg'%20width='20'%20height='20'%3E%3Crect%20width='20'%20height='20'%20fill='lime'/%3E%3C/svg%3E";
    let (mut renderer, mut doc) = paged(&format!(r#"<style>body{{margin:0}}
        @page {{ size: 300px 200px; margin: 50px; border: 10px solid rgb(0,0,255);
            background: url("{lime}") no-repeat; }}</style><div style="height:1px"></div>"#));
    let pages = renderer.render_pages(&mut doc, 1.0);
    let pixel = |x: u32, y: u32| { let p = pages[0].pixel(x, y).unwrap(); (p.red(), p.green(), p.blue()) };
    assert_eq!(pixel(5, 5), (255, 255, 255));
    assert_eq!(pixel(55, 55), (0, 0, 255));
    assert_eq!(pixel(65, 65), (0, 255, 0), "padding-box origin: just inside the border");
}

#[test]
fn a_page_area_at_a_fractional_offset_paints_its_content() {
    // A 1cm page margin puts the page area at 37.8px: its content paints
    // there, clipped at the area's exact edges (WPT css-page
    // `page-name-margin-001`).
    let (mut renderer, mut doc) = paged(r#"<style>body{margin:0}@page{margin:1cm}
        div{height:80px;background:rgb(0,0,255)}</style><div></div>"#);
    let pages = renderer.render_pages(&mut doc, 1.0);
    let pixel = |x: u32, y: u32| { let p = pages[0].pixel(x, y).unwrap(); (p.red(), p.green(), p.blue()) };
    assert_eq!(pixel(36, 50), (255, 255, 255));
    assert_eq!(pixel(40, 50), (0, 0, 255));
    assert_eq!(pixel(100, 39), (0, 0, 255));
}

#[test]
fn fractional_page_margins_snap_decorations_in_sheet_coordinates() {
    let (mut renderer, mut doc) = paged(r#"<style>
        @page { size: 256px 256px; margin: 2cm }
        body { margin: 0; padding: 8px }
        div { width: 1cm; height: 1cm; border: 2px solid black; background: lime }
        </style><div></div>"#);
    let pages = renderer.render_pages(&mut doc, 1.0);

    let (mut reference_renderer, mut reference) = paged(r#"<style>
        @page { size: 256px 256px; margin: 0 }
        body { margin: 0; padding: calc(2cm + 8px) }
        div { width: 1cm; height: 1cm; border: 2px solid black; background: lime }
        </style><div></div>"#);
    let reference_pages = reference_renderer.render_pages(&mut reference, 1.0);

    assert_eq!((pages.len(), reference_pages.len()), (1, 1));
    assert!(pages[0].data() == reference_pages[0].data(),
        "the page margin and equivalent padding must paint the same border and background");
}

#[test]
fn the_canvas_background_image_starts_at_the_root_box_on_the_first_page() {
    // WPT css-page `page-background-001`: `<body>`'s background image
    // propagates to the canvas and is positioned against `<html>`, whose
    // top is the first page area's top (not `<body>`'s, 8px lower).
    let lime = "data:image/svg+xml,%3Csvg%20xmlns='http://www.w3.org/2000/svg'%20width='20'%20height='20'%3E%3Crect%20width='20'%20height='20'%20fill='lime'/%3E%3C/svg%3E";
    let (mut renderer, mut doc) = paged(&format!(r#"<!doctype html><style>body{{margin-left:100px;
        background:url("{lime}") no-repeat}}</style>x<div style="break-before:page">y</div>"#));
    let pages = renderer.render_pages(&mut doc, 1.0);
    let (left, top) = (SETUP.margin[3], SETUP.margin[0]);
    let pixel = |x: f32, y: f32| { let p = pages[0].pixel(x as u32, y as u32).unwrap(); (p.red(), p.green(), p.blue()) };
    assert_eq!(pixel(left + 5.0, top + 2.0), (0, 255, 0));
    assert_eq!(pixel(left + 5.0, top + 24.0), (255, 255, 255));
}

#[test]
fn a_fit_content_corner_box_with_auto_margins_is_centered_in_its_corner() {
    // WPT css-page `margin-boxes/dimensions-012`: `width/height:
    // fit-content; margin: auto` shrinks the corner box to its content and
    // centres it in the 50px corner.
    let tree = margin_boxes(r#"<style>body{margin:0}
        @page { size: 300px 200px; margin: 50px;
            @top-left-corner { content: "x"; width: fit-content; height: fit-content; margin: auto;
                font: 10px/1 monospace } }</style>x"#);
    let corner = &tree.children[0].children[0];
    let rect = corner.layout.border_rect;
    assert!(rect.w < 20.0 && rect.h < 20.0, "{rect:?}");
    assert!(((rect.x + rect.w / 2.0) - 25.0).abs() < 0.5 && ((rect.y + rect.h / 2.0) - 25.0).abs() < 0.5, "{rect:?}");
}

#[test]
fn zero_page_margins_keep_the_content_margins() {
    // WPT css-page `margin-boxes/background-001-print-ref`: with `@page
    // { margin: 0 }` a block's own side margins still inset it.
    let (_renderer, doc) = paged(r#"<!doctype html><style>@page{margin:0}body{margin:0}</style>
        <div id=d style="margin:0 4em"><div style="height:4em"></div>text</div>"#);
    let id = doc.get_element_by_id("d").unwrap();
    let rect = doc.get_bounding_client_rect(id).unwrap();
    // The page area is the setup's 180px (`paged` lays out at it).
    assert_eq!((rect.x, rect.w), (64.0, 180.0 - 128.0));
}

/// WPT css/printing `huge-font-crash-print`: every box nested absolutely
/// with `transform: scale(50)`, dashed borders and a blend mode.
const NESTED_SCALE_50: &str = r#"<style>* { position: absolute; transform: scale(50);
    border-style: solid dashed; border-right: none; mix-blend-mode: screen; }</style>
    <q id="a"><font id="b"><q><menu><data>"#;

#[test]
fn nested_huge_scales_paint_on_screen_without_panicking() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(NESTED_SCALE_50, 180.0, 80.0);
    let mut pixmap = tiny_skia::Pixmap::new(180, 80).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
}

#[test]
fn nested_huge_scales_paint_on_pages_without_panicking() {
    let (mut renderer, mut doc) = paged(NESTED_SCALE_50);
    let pages = renderer.render_pages(&mut doc, 1.0);
    assert!(!pages.is_empty() && pages.len() <= 2, "{} pages", pages.len());
}

#[test]
fn nested_huge_scales_paint_every_primitive_without_panicking() {
    // As `huge-font-crash-print`, with each raster primitive under the
    // 50^5 device scale: backgrounds (colour, gradient), rounded corners,
    // shadows, outlines, text decorations and text.
    let html = r#"<style>* { position: absolute; transform: scale(50); left: 1px; top: 1px;
        background: rgb(0,0,255) linear-gradient(red, blue); border: 1px dashed red; border-radius: 3px;
        box-shadow: 2px 2px 3px black, inset 1px 1px 2px red; outline: 1px dotted green;
        text-decoration: underline wavy; text-shadow: 1px 1px 1px red; mix-blend-mode: screen; }</style>
        <q>a<font>b<q>c<menu>d<data>e"#;
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 180.0, 80.0);
    let mut pixmap = tiny_skia::Pixmap::new(180, 80).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    let (mut renderer, mut doc) = paged(html);
    assert!(!renderer.render_pages(&mut doc, 1.0).is_empty());
}

#[test]
fn content_overflowing_the_page_area_is_clipped_at_its_edge() {
    // WPT css-position `position-fixed-overflow-print`: a fixed box at
    // `left: 50%; width: 100vw` overflows the page area, and nothing of it
    // shows in the right page margin.
    let (mut renderer, mut doc) = paged(r#"<!doctype html><style>body{margin:0}
        #i{position:fixed;top:0;left:50%;width:100vw;height:100vh;background:rgb(0,0,255)}</style><div id=i></div>"#);
    let pages = renderer.render_pages(&mut doc, 1.0);
    let pixel = |x: u32, y: u32| { let p = pages[0].pixel(x, y).unwrap(); (p.red(), p.green(), p.blue()) };
    assert_eq!(pixel(189, 50), (0, 0, 255));
    assert_eq!(pixel(190, 50), (255, 255, 255));
    assert_eq!(pixel(150, 90), (255, 255, 255));
}

#[test]
fn huge_local_borders_and_outlines_paint_without_panicking() {
    // WPT css-ui `outline-with-001-crash` and kin: enormous widths in local
    // px (no transform), every border style.
    for style in ["solid", "dotted", "dashed", "double", "groove", "ridge", "inset", "outset"] {
        let html = format!(r#"<div style="outline: {style} 100000000000000000px; border: {style} 1e9px;
            border-radius: 1e10px; width: 1e12px; height: 20px">x</div>
            <div style="border: {style} 1px; width: 1e12px; height: 1e12px"></div>"#);
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp(&html, 180.0, 80.0);
        let mut pixmap = tiny_skia::Pixmap::new(180, 80).unwrap();
        renderer.render(&mut doc, &mut pixmap, 1.0);
    }
}

#[test]
fn a_lone_block_keeps_its_inline_margins_in_a_column_flow() {
    // A multicol's only child, an auto-sized block holding blocks, is not
    // seen through when it has inline margins: they inset it and its
    // children (px and percentages of the 160px column; `auto` is 0).
    for (margin, x, w) in [("margin-left:20px", 20.0, 140.0), ("margin:0 10%", 16.0, 128.0),
        ("margin:0 auto", 0.0, 160.0)] {
        let html = format!(r#"<!doctype html><style>body{{margin:0}}</style>
            <div style="columns:1;width:160px"><div id=d style="{margin}"><div id=c style="height:20px"></div></div></div>"#);
        let doc = Renderer::new().load_html_vp(&html, 180.0, 80.0);
        for id in ["d", "c"] {
            let rect = doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
            assert_eq!((rect.x, rect.w), (x, w), "{margin} #{id}");
        }
    }
}

#[test]
fn an_over_constrained_margin_box_gives_up_its_outer_margin() {
    // css-page-3 §4.3 (WPT css-page `margin-boxes/auto-margins-003`): a
    // 25px top-center box with `margin-top: 90px` in a 50px top margin
    // keeps its bottom against the page area.
    let tree = margin_boxes(r#"<style>body{margin:0}
        @page { size: 300px 200px; margin: 50px;
            @top-center { content: ""; width: 25px; height: 25px; margin: auto; margin-top: 90px } }</style>x"#);
    let rect = tree.children[0].children[0].layout.border_rect;
    assert_eq!((rect.y, rect.h), (25.0, 25.0), "{rect:?}");
}

#[test]
fn a_flow_root_wrapper_keeps_its_first_childs_margin_inside_in_columns() {
    // CSS 2.1 §8.3.1: a block formatting context root's children's margins
    // do not collapse through it, so seen through or not, a lone
    // `flow-root` wrapper in a column flow starts at the column top.
    let doc = Renderer::new().load_html_vp(r#"<!doctype html><style>body{margin:0}</style>
        <div style="columns:2;column-fill:auto;height:60px;width:160px">
        <div id=w style="display:flow-root"><div style="margin-top:10px;height:100px"></div></div></div>"#,
        400.0, 300.0);
    let id = doc.get_element_by_id("w").unwrap();
    let rect = doc.get_bounding_client_rect(id).unwrap();
    assert_eq!(rect.y, 0.0, "{rect:?}");
}

/// `<html>`'s border-box top in the page flow for a given body.
fn root_top(body: &str) -> f32 {
    let (_renderer, doc) = paged(&format!(r#"<!doctype html><style>body{{margin:0}}</style>{body}
        <div style="height:150px"></div>"#));
    doc.root.layout.border_rect.y
}

#[test]
fn the_root_keeps_margins_that_reach_its_edge_inside_it_in_the_page_flow() {
    // CSS 2.1 §8.3.1, §9.4.1: the root's first block's top margin stays
    // inside the root, whether it is non-zero directly, negative, nested
    // in a margin-transparent wrapper, or after an empty self-collapsing
    // block; the root's top stays at the first page area's top.
    assert_eq!(root_top(r#"<div style="margin-top:12px">a</div>"#), 0.0);
    assert_eq!(root_top(r#"<div style="margin-top:-5px">a</div>"#), 0.0);
    assert_eq!(root_top(r#"<div><div style="margin-top:12px">a</div></div>"#), 0.0);
    assert_eq!(root_top(r#"<div></div><div style="margin-top:12px">a</div>"#), 0.0);
    assert_eq!(root_top(r#"<div style="margin-top:0">a</div>"#), 0.0);
}

#[test]
fn a_flow_root_wrapper_without_adjoining_margins_still_holds_its_floats_in_columns() {
    // WPT css-break `fragmented-float-overflowing-container`: a lone
    // `flow-root` wrapper whose content has no adjoining block margin is
    // seen through, its float fragmenting across both columns.
    let doc = Renderer::new().load_html_vp(r#"<!doctype html><style>body{margin:0}</style>
        <div style="columns:2;column-fill:auto;gap:0;width:100px;height:100px">
        <div id=w style="display:flow-root"><div><div id=f style="float:left;width:50%;height:200px"></div></div></div></div>"#,
        400.0, 300.0);
    let id = doc.get_element_by_id("f").unwrap();
    let fragments = &doc.get_node(id).unwrap().layout.box_fragments;
    assert_eq!(fragments.len(), 2, "{fragments:?}");
}

/// `<details>` and `<summary>` fragment like any block (Chrome; WPT html
/// `the-details-element/details-page-break-{after,before}-{1,2}-print`): a
/// forced break on the summary, or inside it, starts a page, also with the
/// body's margins in the way.
#[test]
fn forced_breaks_inside_open_details_start_pages() {
    for summary in ["<summary style='break-after:page'>S</summary>",
        "<summary>S<div style='break-before:page'></div></summary>"] {
        let (_renderer, doc) = paged(&format!("<style>body{{margin:8px}}summary{{list-style:none}}</style>\
            <details open>{summary}<p id=p style='margin:0'>P</p></details>"));
        assert_eq!(doc.paged_layout.as_deref().unwrap().pages.len(), 2, "{summary}");
        assert!(top_of(&doc, "p") >= 80.0, "{summary}: {}", top_of(&doc, "p"));
    }
}

/// An `overflow: clip` grid one page tall whose flex item's lines overflow
/// it ends the flow at its own end: the clipped lines make no more pages
/// (WPT css-page `margin-boxes/dimensions-008-print` reference).
#[test]
fn clipped_grid_with_overflowing_lines_makes_one_page() {
    let lines = "x<br>".repeat(30);
    let (_renderer, doc) = paged(&format!("<style>body{{margin:0}}</style>\
        <div style='display:grid;height:80px;overflow:clip'><div style='display:flex;flex-flow:column'>\
        <div style='height:20px'>{lines}</div></div></div>"));
    assert_eq!(doc.paged_layout.as_deref().unwrap().pages.len(), 1);
}

/// The margin a forced break keeps (css-break-3 §5.2) is the next box's top
/// margin collapsed with its first child's (CSS 2.1 §8.3.1): the `<p>`'s
/// margin collapses through `::details-content` (WPT html
/// `the-details-element/details-page-break-after-1-print`).
#[test]
fn forced_break_keeps_the_margin_collapsed_through_details_content() {
    let (_renderer, doc) = paged("<style>body{margin:0}summary{list-style:none}</style>\
        <details open><summary style='break-after:page'>S</summary><p id=p style='margin:16px 0'>P</p></details>");
    assert_eq!(doc.paged_layout.as_deref().unwrap().pages.len(), 2);
    assert_eq!(top_of(&doc, "p"), 96.0);
}

/// A block cleared below a float that splits over pages follows the float's
/// last fragment: the clearance is space beside the float that breaks
/// anywhere (CSS 2.1 §9.5.2, css-break-3 §4.1; WPT html
/// `tables/table-row-pagination-002-print`).
#[test]
fn cleared_block_follows_a_float_split_over_pages() {
    for margin in [0, 8] {
        let (_renderer, doc) = paged(&format!("<style>body{{margin:{margin}px}}</style>\
            <div style='float:left'><div style='height:100px'>T</div><div id=end style='height:10px'></div></div>\
            <div id=c style='clear:left;height:10px'>C</div>"));
        // The float's 110px split at the page end: the cleared block starts
        // where its last fragment ends, not at the top of page 2 (80).
        assert_eq!(top_of(&doc, "c"), 110.0 + margin as f32, "margin {margin}");
    }
}

/// A float alone before an in-flow box at the page top leaves no break
/// before it (css-break-3 §4.1), so the box's monolithic first child taller
/// than the page overflows from page 1 rather than moving to page 2 (WPT
/// css-page `monolithic-overflow-020-print`).
#[test]
fn monolithic_child_after_a_float_at_the_page_top_stays() {
    let (_renderer, doc) = paged("<style>body{margin:0}</style>\
        <div style='float:right;width:20%;height:30px'></div>\
        <div id=y><div id=m style='contain:size;width:20%;height:180px'></div><div style='height:20px'></div></div>");
    assert_eq!(top_of(&doc, "y"), 0.0);
    assert_eq!(top_of(&doc, "m"), 0.0);
}

#[test]
fn row_after_monolithic_overflow_clears_the_repeated_header() {
    let (_renderer, doc) = paged_with(r#"<style>
        @page { size: 600px; margin: 0 }
        body { margin: 0 }
        .table { display: table }
        .header { display: table-header-group; break-inside: avoid }
        .row { display: table-row }
        </style><div class="table">
        <div class="header"><div style="width:100px;height:100px"></div></div>
        <div class="row"><div id="monolithic" style="height:530px;contain:size">First row</div></div>
        <div class="row"><div id="after" style="height:100px;border:solid">Next row</div></div>
        </div>"#, SETUP);
    let pages = &doc.paged_layout.as_deref().unwrap().pages;
    assert_eq!(pages.len(), 2);
    assert_eq!(top_of(&doc, "monolithic"), 100.0);
    assert_eq!(top_of(&doc, "after"), pages[1].flow_top + 100.0);
}

#[test]
fn repeated_footers_stay_inside_monolithic_spill_pages() {
    let (mut renderer, mut doc) = paged_with(r#"<style>
        @page { size: 384px 192px; margin: 0 }
        body { margin: 0 }
        .table { display: table; width: 100%; line-height: 20px }
        .footer { display: table-footer-group; break-inside: avoid; background: red }
        .spill { contain: size; height: calc(300vh - 25px); background: black }
        </style><div class="table"><div class="footer">footer</div><div class="spill"></div>Next</div>"#, SETUP);
    let pages = renderer.render_pages(&mut doc, 1.0);
    assert_eq!(pages.len(), 4);
    for (index, page) in pages[..3].iter().enumerate() {
        let pixel = page.pixel(300, 182).unwrap();
        assert_eq!((pixel.red(), pixel.green(), pixel.blue()), (255, 0, 0), "sheet {}", index + 1);
    }
    let pixel = pages[3].pixel(300, 5).unwrap();
    assert_eq!((pixel.red(), pixel.green(), pixel.blue()), (255, 255, 255));
    let pixel = pages[3].pixel(300, 25).unwrap();
    assert_eq!((pixel.red(), pixel.green(), pixel.blue()), (255, 0, 0));
}

#[test]
fn paged_repeated_sections_paint_over_continuous_table_spill() {
    let (mut renderer, mut doc) = paged_with(r#"<!doctype html><style>
        @page { size: 384px 192px; margin: 0 }
        body { margin: 0; line-height: 20px }
        .table { display: table; width: 80%; padding-bottom: 5px; background: hotpink }
        #header { display: table-header-group; break-inside: avoid; background: red }
        #footer { display: table-footer-group; break-inside: avoid; background: green }
        .spill { contain: size; height: 320vh; padding: 3px; background: cyan }
        </style><div class="table"><div id="header">header</div><div id="footer">footer</div>
        <div class="spill"></div>Next</div>"#, SETUP);
    let pages = renderer.render_pages(&mut doc, 1.0);
    assert_eq!(pages.len(), 4);
    let repeats = |id| {
        let section = doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap();
        section.layout.box_fragments.iter().skip(1).map(|rect| rect.y).collect::<Vec<_>>()
    };
    assert_eq!(repeats("header"), [192.0, 384.0, 576.0]);
    assert_eq!(repeats("footer"), [172.0, 364.0, 556.0]);
    let footer = doc.get_node(doc.get_element_by_id("footer").unwrap()).unwrap();
    assert!((footer.layout.border_rect.y - 660.4).abs() < 0.01,
        "the original footer follows the resumed line at y640.4: {:?}", footer.layout.border_rect);
    let rgb = |y| {
        let p = pages[1].pixel(300, y).unwrap();
        (p.red(), p.green(), p.blue())
    };
    assert_eq!((rgb(10), rgb(182)), ((255, 0, 0), (0, 128, 0)));
}

#[test]
fn repeated_table_sections_reserve_only_inside_spacing_at_page_seams() {
    for (decoration, height, head, foot) in [("slice", 192, 2, 170), ("clone", 72, 38, 134)] {
        let html = format!(r#"<!doctype html><style>
            @page {{ size: 384px 192px; margin: 0 }}
            body {{ margin: 0 }}
            table {{ width: 288px; border-spacing: 12px; border: 24px solid; padding: 12px;
                box-decoration-break: {decoration} }}
            td {{ padding: 0; vertical-align: top }}
            thead td {{ height: 24px; background: blue }}
            tbody td {{ border-block: 24px solid orange }}
            tbody div {{ height: {height}px; background: gold }}
            tfoot td {{ height: 24px; background: purple }}
            </style><table>
            <thead><tr><td></td></tr></thead>
            <tbody><tr><td><div></div></td></tr></tbody>
            <tfoot><tr><td></td></tr></tfoot>
            </table>"#);
        let (mut renderer, mut doc) = paged_with(&html, SETUP);
        let pages = renderer.render_pages(&mut doc, 1.0);
        assert_eq!(pages.len(), 3, "{decoration}");
        let color = |y| {
            let pixel = pages[1].pixel(80, y).unwrap();
            (pixel.red(), pixel.green(), pixel.blue())
        };
        assert_eq!(color(head), (0, 0, 255), "{decoration} repeated header");
        assert_eq!(color(foot), (128, 0, 128), "{decoration} repeated footer");
        if decoration == "clone" {
            let sized = format!("{html}<style>table {{ height: 288px }}</style>");
            let (mut renderer, mut doc) = paged_with(&sized, SETUP);
            let sized_pages = renderer.render_pages(&mut doc, 1.0);
            assert_eq!(sized_pages.len(), pages.len());
            for (index, (sized, natural)) in sized_pages.iter().zip(pages.iter()).enumerate() {
                assert!(sized.data() == natural.data(), "explicit table height changed sheet {}", index + 1);
            }
        }
    }
}

/// Lays `html` out paged under `setup`, the viewport being its first page
/// area (as a print host does).
fn paged_with(html: &str, setup: PageSetup) -> (Renderer, Document) {
    let mut probe = Renderer::new();
    probe.layout_engine().paged = Some(setup);
    let area = probe.load_html_vp(html, 100.0, 100.0).first_page_area(setup);
    let mut renderer = Renderer::new();
    renderer.layout_engine().paged = Some(setup);
    let doc = renderer.load_html_vp(html, area.0, area.1);
    (renderer, doc)
}

#[test]
fn paged_flex_row_places_delayed_heads_in_their_own_pages() {
    let setup = PageSetup { size: (480.0, 288.0), margin: [48.0; 4], inset: [0.0; 4] };
    for wrap in [false, true] {
        let flow = if wrap { "wrap" } else { "nowrap" };
        let following_row = if wrap { "<div id=following>5</div>" } else { "" };
        let html = format!(r#"
            <!doctype html><style>
              body {{ margin: 0 }}
              main {{ display: flex; flex-wrap: {flow}; border: 24px solid }}
              main > div {{ width: 25%; height: 48px; font-size: 24px; contain: size }}
              #fit, #move {{ margin-top: 96px }}
              #move {{ height: 96px }}
              #aligned {{ align-self: flex-end }}
            </style>
            <div style="height:24px"></div>
            <main id=container><div id=fit>1</div><div id=lead>2</div><div id=move>3</div>
            <div id=aligned>4</div>{following_row}</main>
            <div id=after style="height:24px"></div>"#);
        let (_renderer, doc) = paged_with(&html, setup);
        assert_eq!(doc.paged_layout.as_deref().unwrap().pages.len(), 2, "{flow}");
        for (id, y) in [("fit", 144.0), ("lead", 48.0), ("move", 192.0), ("aligned", 192.0)] {
            assert_eq!(top_of(&doc, id), y, "{id} in {flow}");
        }
        if wrap {
            assert_eq!(top_of(&doc, "following"), 288.0);
        }
        let container = doc.get_element_by_id("container").unwrap();
        let fragments = doc.get_client_rects(container);
        assert_eq!(fragments.len(), 2, "{flow}");
        assert_eq!(fragments[1].bottom(), if wrap { 360.0 } else { 312.0 }, "{flow}");
    }
}

#[test]
fn overflowing_relative_child_does_not_delay_the_following_paged_block() {
    let setup = PageSetup { size: (480.0, 288.0), margin: [48.0; 4], inset: [0.0; 4] };
    let html = r#"<!doctype html><style>
        body { margin: 0 }
        section { height: 240px; border: 24px solid }
        section > div { height: 48px; contain: size }
        #tall { height: 96px }
        #relative { position: relative; top: -96px }
        </style><div style="height:24px"></div>
        <section><div>A</div><div></div><div>B</div>
        <div id="tall">C</div><div id="relative">D</div></section>
        <div id="following" style="height:24px"></div>"#;
    let (_renderer, doc) = paged_with(html, setup);
    assert_eq!(doc.paged_layout.as_deref().unwrap().pages.len(), 2);
    assert_eq!(top_of(&doc, "tall"), 192.0);
    assert_eq!(top_of(&doc, "relative"), 192.0);
    assert_eq!(top_of(&doc, "following"), 312.0);
}

#[test]
fn named_break_inside_positioned_flow_stays_independent() {
    for (insets, expected_pages) in [("", 2), ("top:0;left:0", 1)] {
        let (_renderer, doc) = paged(&format!(r#"
            <!doctype html><style>body {{ margin: 0 }}</style>
            <div style="position:absolute;{insets}">
              <div id="first" style="page:a">First</div>
              <div id="second" style="page:b">Second</div>
            </div>
            <div id="inflow">Main flow</div>"#));
        let pages = &doc.paged_layout.as_deref().unwrap().pages;
        assert_eq!(pages.len(), expected_pages, "{insets}");
        assert_eq!(top_of(&doc, "first"), 0.0, "{insets}");
        assert_eq!(top_of(&doc, "inflow"), 0.0, "{insets}");
        let second_top = top_of(&doc, "second");
        if expected_pages == 2 {
            assert_eq!(second_top, pages[1].flow_top);
        } else {
            assert!(second_top > 0.0 && second_top < 80.0);
        }
    }
}

#[test]
fn preferred_paper_size_drives_print_media_queries() {
    let html = r#"<!doctype html>
        <style>
            @page { size: 320px 240px; margin: 30px }
            #target { width: 50vw; height: 10px; color: red; background: red }
            @media (width: 200px) and (height: 100px) {
                #target { color: green }
            }
        </style>
        <style media="(width: 200px)">
            #target { background: blue }
        </style>
        <div id=target></div>"#;
    let (mut renderer, mut doc) = paged_with(html, SETUP);
    let target = doc.get_element_by_id("target").unwrap();
    assert!(doc.match_media("(width: 200px) and (height: 100px)").matches);
    assert!(!doc.match_media("(width: 260px)").matches);
    assert_eq!(doc.computed_style_property(target, "color"), "rgb(0, 128, 0)");
    assert_eq!(doc.computed_style_property(target, "background-color"), "rgb(0, 0, 255)");
    assert_eq!(doc.get_bounding_client_rect(target).unwrap().w, 130.0);

    renderer.layout_engine().paged = Some(PageSetup { size: (210.0, 100.0), ..SETUP });
    renderer.layout_engine().layout(&mut doc, 260.0);
    assert!(doc.match_media("(width: 210px)").matches);
    assert_eq!(doc.computed_style_property(target, "color"), "rgb(255, 0, 0)");
    assert_eq!(doc.computed_style_property(target, "background-color"), "rgb(255, 0, 0)");
    assert_eq!(doc.get_bounding_client_rect(target).unwrap().w, 130.0);

    let mut screen = Renderer::new();
    let mut doc = screen.load_html_vp(html, 260.0, 180.0);
    let target = doc.get_element_by_id("target").unwrap();
    assert!(doc.match_media("(width: 260px)").matches);
    assert_eq!(doc.computed_style_property(target, "color"), "rgb(255, 0, 0)");
}

#[test]
fn root_start_margin_can_fill_only_the_first_print_page() {
    for (margin, page_count, top) in [(20, 1, 20.0), (250, 2, 192.0), (960, 2, 192.0)] {
        let html = format!(r#"<!doctype html><style>
            @page {{ size: 480px 288px; margin: 48px }}
            html {{ margin-top: {margin}px }}
            body {{ margin: 0 }}
            div {{ height: 40px }}
            </style><div id=box></div>"#);
        let (_, doc) = paged_with(&html, SETUP);
        assert_eq!(doc.paged_layout.as_deref().unwrap().pages.len(), page_count, "{margin}");
        let box_id = doc.get_element_by_id("box").unwrap();
        assert_eq!(doc.get_bounding_client_rect(box_id), Some(Rect::new(0.0, top, 384.0, 40.0)), "{margin}");
    }
}

#[test]
fn vertical_page_truncates_the_long_margin_between_blocks() {
    for writing_mode in ["vertical-rl", "vertical-lr"] {
        let rectangles = |declaration| {
            let html = format!(r#"<!doctype html><style>
                @page {{ size: 480px 288px; margin: 48px }}
                html {{ writing-mode: {writing_mode} }}
                #first {{ {declaration} }}
                </style><div id=first>a</div><div id=second>b</div>"#);
            let (_, doc) = paged_with(&html, SETUP);
            let pages = doc.paged_layout.as_deref().unwrap().pages.len();
            let first = doc.get_element_by_id("first").unwrap();
            let second = doc.get_element_by_id("second").unwrap();
            (pages, doc.get_bounding_client_rect(first).unwrap(),
                doc.get_bounding_client_rect(second).unwrap())
        };
        let forced = rectangles("break-after: page");
        assert_eq!(forced.0, 2, "{writing_mode}");
        assert_eq!(rectangles("margin-block-end: 999in"), forced, "{writing_mode}");
        let short = rectangles("margin-block-end: 3in");
        assert_eq!(short.0, 1, "{writing_mode}");
        assert_eq!(short.1, forced.1, "{writing_mode}");
        assert_eq!(short.2.y, short.1.y, "{writing_mode}");
    }
}

#[test]
fn print_preserves_frameset_viewports() {
    let (_, doc) = paged_with(
        "<!doctype html><frameset cols='*,40' rows='*,30' frameborder='0'>\
         <frame id=a><frame id=b><frame id=c><frame id=d></frameset>",
        SETUP,
    );
    assert_eq!(doc.paged_layout.as_deref().unwrap().pages.len(), 1);
    for (id, expected) in [
        ("a", Rect::new(0.0, 0.0, 140.0, 50.0)),
        ("b", Rect::new(140.0, 0.0, 40.0, 50.0)),
        ("c", Rect::new(0.0, 50.0, 140.0, 30.0)),
        ("d", Rect::new(140.0, 50.0, 40.0, 30.0)),
    ] {
        let id = doc.get_element_by_id(id).unwrap();
        assert_eq!(doc.get_node(id).unwrap().layout.content_rect, expected);
    }
}

#[test]
fn vertical_print_keeps_explicit_absolute_insets_on_the_first_page() {
    for (flow, inset, x) in [("vertical-lr", "right", 730.0), ("vertical-rl", "left", 20.0)] {
        let html = format!(r#"<!doctype html><style>
            @page {{ size: 800px 600px; margin: 0 }}
            html {{ writing-mode: {flow} }}
            body {{ margin: 0 }}
            #marker {{ position:absolute; {inset}:20px; top:0; width:50px; height:50px }}
            .block {{ height:100px; break-inside:avoid }}
            </style><div id=marker></div><div class=block style='width:600px'></div>
            <div class=block style='width:800px'></div>"#);
        let (_, doc) = paged_with(&html, SETUP);
        assert_eq!(doc.paged_layout.as_deref().unwrap().pages.len(), 2, "{flow}");
        let marker = doc.get_element_by_id("marker").unwrap();
        assert_eq!(doc.get_bounding_client_rect(marker), Some(Rect::new(x, 0.0, 50.0, 50.0)), "{flow}");
    }
}

#[test]
fn trailing_body_margin_does_not_open_a_page_after_padding() {
    // A forced break preserves the next box's start margin. The padding
    // then reaches the second sheet's edge, which truncates the body margin.
    for (padding, page_count) in [(70, 2), (75, 3)] {
        let html = format!(r#"<!doctype html><style>
            @page {{ size: 200px 100px; margin: 0 }}
            body {{ margin:10px; padding-bottom:{padding}px }}
            div {{ height:20px }}
            #last {{ break-before:page; width:200px; margin:10px 0 0 -10px }}
            </style><div></div><div id=last></div>"#);
        let (_, doc) = paged_with(&html, SETUP);
        assert_eq!(doc.paged_layout.as_deref().unwrap().pages.len(), page_count, "{padding}");
        let last = doc.get_element_by_id("last").unwrap();
        assert_eq!(doc.get_client_rects(last), vec![Rect::new(0.0, 110.0, 200.0, 20.0)], "{padding}");
        if page_count == 3 {
            // Padding itself continues onto sheet three.
            let body = doc.query_selector("body").unwrap();
            assert_eq!(doc.get_client_rects(body).last(), Some(&Rect::new(10.0, 200.0, 180.0, 5.0)));
        }
    }
}

#[test]
fn each_page_flows_its_own_page_area_height() {
    // css-break-3 §4, css-page-3 §3.4: the first page's taller top margin
    // leaves a 50px area, later pages 80px; page 2 starts where page 1's
    // area ends.
    let (_renderer, doc) = paged_with(r#"<style>@page{margin:10px} @page :first{margin-top:40px}
        body{margin:0} div{height:50px;contain:size}</style>
        <div id=a></div><div id=b></div><div id=c></div>"#, SETUP);
    let pages = doc.paged_layout.as_deref().unwrap();
    assert_eq!(top_of(&doc, "a"), 0.0);
    assert_eq!(top_of(&doc, "b"), 50.0);
    assert_eq!(top_of(&doc, "c"), 130.0);
    let tops: Vec<f32> = pages.pages.iter().map(|page| page.flow_top).collect();
    assert_eq!(tops, vec![0.0, 50.0, 130.0]);
}

#[test]
fn a_box_starting_on_a_wider_page_lays_out_at_its_width() {
    let (_renderer, doc) = paged_with(r#"<style>@page{margin:10px} @page wide{size:300px 100px}
        body{margin:0}</style><div id=a style="height:20px"></div>
        <div id=w style="page:wide"><div id=x style="width:50%;height:10px"></div></div>"#, SETUP);
    let width = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap().w;
    assert_eq!(top_of(&doc, "w"), 80.0);
    assert_eq!((width("a"), width("w"), width("x")), (180.0, 280.0, 140.0));
    assert_eq!(doc.paged_layout.as_deref().unwrap().pages[1].size, (300.0, 100.0));
}

#[test]
fn relative_insets_use_the_width_of_each_page_fragment() {
    let (_renderer, doc) = paged_with(r#"<style>
        @page { size: 480px 288px; margin: 48px; }
        @page narrow { size: 336px 288px; }
        body { margin: 0; }
        main { position: relative; left: 25%; width: 160px; }
        div { height: 192px; }
        div + div { page: narrow; height: 80px; }
        </style><main><div id=first></div><div id=second></div></main>"#,
        crate::layout::paged::PageSetup::WPT_PRINT);
    let x = |id| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap().x;
    assert_eq!((x("first"), x("second")), (96.0, 60.0));
}

#[test]
fn nested_relative_insets_follow_their_containing_block_across_page_widths() {
    for (direction, containing_block, (first, second)) in [
        ("ltr", "padding: 0 8px 0 12px", (103.0, 67.0)),
        ("ltr", "width: 192px; padding: 0 8px 0 12px", (60.0, 60.0)),
        ("ltr", "max-width: 300px; padding: 0 8px 0 12px", (87.0, 67.0)),
        ("ltr", "padding-inline: 10%", (115.2, 72.0)),
        ("rtl", "padding-inline: 10%", (108.8, 8.0)),
    ] {
        let inset = if direction == "rtl" { "right" } else { "left" };
        let html = format!(r#"<style>
            @page {{ size: 480px 288px; margin: 48px; }}
            @page narrow {{ size: 336px 288px; }}
            body {{ margin: 0; direction: {direction}; }}
            article {{ {containing_block}; }}
            main {{ position: relative; {inset}: 25%; width: 160px; }}
            div {{ height: 192px; }}
            div + div {{ page: narrow; height: 80px; }}
            </style><section><article><main><div id=first></div><div id=second></div></main></article></section>"#);
        let (_renderer, doc) = paged_with(&html, crate::layout::paged::PageSetup::WPT_PRINT);
        let x = |id| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap().x;
        let actual = (x("first"), x("second"));
        assert!((actual.0 - first).abs() < 0.01 && (actual.1 - second).abs() < 0.01,
            "{direction} {containing_block}: expected ({first}, {second}), got {actual:?}");
    }
}

#[test]
fn ordinary_block_fragments_resolve_border_width_on_each_page() {
    for (first, second, decoration) in [
        (120, 200, "slice"), (200, 120, "slice"), (120, 200, "clone"), (200, 120, "clone"),
    ] {
        let html = format!(r#"<style>
            @page {{ size: {second}px 100px; margin: 0; }}
            @page :first {{ size: {first}px 100px; }}
            :root {{ print-color-adjust: exact; }}
            body {{ margin: 0; }}
            article {{ margin: 0 15px 0 10px; background: green; }}
            section {{ width: 50%; padding-inline: 4px; background: lime; }}
            article, section {{ box-decoration-break: {decoration}; }}
            div {{ height: 100px; }}
            </style><article id=outer><section id=inner><div></div><div></div></section></article>"#);
        let (mut renderer, mut doc) = paged_with(&html, crate::layout::paged::PageSetup::WPT_PRINT);
        let widths = |id| doc.get_client_rects(doc.get_element_by_id(id).unwrap())
            .iter().map(|rect| rect.w).collect::<Vec<_>>();
        let outer = [(first - 25) as f32, (second - 25) as f32];
        let inner = outer.map(|width| width * 0.5 + 8.0);
        assert_eq!(widths("outer"), outer);
        assert_eq!(widths("inner"), inner);

        let pages = renderer.render_pages(&mut doc, 1.0);
        assert_eq!(pages.len(), 2);
        for (index, page) in pages.iter().enumerate() {
            let pixel = |x| {
                let pixel = page.pixel(x, 50).unwrap();
                (pixel.red(), pixel.green(), pixel.blue())
            };
            assert_eq!(pixel(11), (0, 255, 0), "{decoration} page {index}, inner background");
            let between = (10.0 + (outer[index] + inner[index]) / 2.0) as u32;
            assert_eq!(pixel(between), (0, 128, 0), "{decoration} page {index}, outer background");
            assert_eq!(pixel(11 + outer[index] as u32), (255, 255, 255), "{decoration} page {index}, outer margin");
        }
    }
}

#[test]
fn plain_wrappers_use_each_pages_inline_width() {
    for (first, second) in [(100, 200), (200, 100)] {
        let html = format!(r#"<style>
            @page {{ size: {second}px 100px; margin: 0; }}
            @page :first {{ size: {first}px 100px; }}
            body {{ margin: 0; }}
            article {{ background: green; }}
            article > div {{ height: 100px; }}
            </style><article id=wrapper><div></div><div></div></article>"#);
        let (_renderer, doc) = paged_with(&html, crate::layout::paged::PageSetup::WPT_PRINT);
        let wrapper = doc.get_element_by_id("wrapper").unwrap();
        let widths = doc.get_client_rects(wrapper).iter().map(|rect| rect.w).collect::<Vec<_>>();
        assert_eq!(widths, [first as f32, second as f32]);
    }
}

#[test]
fn paragraph_lines_resume_at_each_pages_inline_width() {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf")).expect("WPT Ahem");
    let mut renderer = Renderer::from_font_system(fonts);
    renderer.layout_engine().paged = Some(PageSetup::WPT_PRINT);

    for (first, second, direction, words, first_line_width, second_line_width, second_lines, after) in [
        (200, 100, "ltr", 30, 160.0, 100.0, 6, ""),
        (100, 200, "rtl", 27, 100.0, 160.0, 5, "<aside id=marker></aside>"),
    ] {
        let text = vec!["AA"; words].join(" ");
        let html = format!(r#"<!doctype html><style>
            @page {{ size: {second}px 120px; margin: 0; }}
            @page :first {{ size: {first}px 120px; }}
            body {{ margin: 0; direction: {direction}; font: 20px/20px Ahem; }}
            aside {{ width: 30px; height: 20px; margin-right: auto; }}
            </style><article id=paragraph>{text}</article>{after}"#);
        let doc = renderer.load_html_vp(&html, first as f32, 120.0);
        let id = doc.get_element_by_id("paragraph").unwrap();
        let lines = &doc.get_node(id).unwrap().layout.line_cache;
        assert_eq!(doc.paged_layout.as_deref().unwrap().pages.len(), 2, "{direction}");
        assert_eq!(lines.len(), 6 + second_lines, "{direction}");
        for (index, line) in lines.iter().enumerate() {
            let expected = if index < 6 { first_line_width } else { second_line_width };
            assert!((line.width - expected).abs() < 0.01, "{direction} line {index}: {line:?}");
            assert_eq!(line.y, index as f32 * 20.0, "{direction} line {index}");
        }
        if !after.is_empty() {
            assert_eq!(top_of(&doc, "marker"), 220.0);
        }
    }
}

#[test]
fn rtl_blocks_starting_on_later_pages_align_at_that_pages_width() {
    for (first, second, direction, x) in [
        (100, 200, "rtl", 170.0), (200, 100, "rtl", 70.0),
        (100, 200, "ltr", 0.0), (200, 100, "ltr", 0.0),
    ] {
        let html = format!(r#"<!doctype html><style>
            @page {{ size: {second}px 120px; margin: 0; }}
            @page :first {{ size: {first}px 120px; }}
            html {{ direction: {direction}; }}
            body {{ margin: 0; }}
            main {{ height: 120px; }}
            aside {{ width: 30px; height: 20px; }}
            </style><main></main><aside id=marker></aside>"#);
        let (_, doc) = paged_with(&html, PageSetup::WPT_PRINT);
        let marker = doc.get_element_by_id("marker").unwrap();
        assert_eq!(doc.get_bounding_client_rect(marker), Some(Rect::new(x, 120.0, 30.0, 20.0)),
            "{first}px to {second}px in {direction}");
    }
}

#[test]
fn authored_page_breaks_inside_columns_advance_to_the_next_sheet() {
    for (before, after) in [("page", "auto"), ("auto", "page")] {
        let html = format!(r#"<style>
            @page {{ size: 480px 288px; margin: 48px; }}
            body {{ margin: 0; }}
            section {{ columns: 2; column-gap: 0; column-fill: auto; }}
            div {{ width: 40px; height: 40px; }}
            #a {{ break-after: {after}; }}
            #b {{ break-before: {before}; }}
            </style><section><div id=a></div><div id=b></div></section>"#);
        let (_renderer, doc) = paged_with(&html, crate::layout::paged::PageSetup::WPT_PRINT);
        assert_eq!(doc.paged_layout.as_deref().unwrap().pages.len(), 2, "{before}, {after}");
        assert_eq!((top_of(&doc, "a"), top_of(&doc, "b")), (0.0, 192.0), "{before}, {after}");
    }
}

#[test]
fn named_pages_of_other_heights_paginate_without_trailing_pages() {
    // WPT css-page `page-box-004-print-ref`, scaled: boxes exactly as tall
    // as their pages, whose last child's bottom margin truncates there.
    let html = |name: &str, h: u32| format!(r#"<div style="display:flow-root;page:{name};height:{h}px">
        <div style="margin:5px 5px 15px;height:{}px;border:2px solid"></div></div>"#, h - 24);
    let body = [("n", 200), ("n", 200), ("l", 300), ("l", 300), ("s", 100), ("s", 100)]
        .map(|(name, h)| html(name, h)).concat();
    let (_renderer, doc) = paged_with(&format!(r#"<style>@page{{size:200px;margin:0}}
        @page l{{size:200px 300px}} @page s{{size:150px 100px}} body{{margin:0}}</style>{body}"#), SETUP);
    let pages = doc.paged_layout.as_deref().unwrap();
    let summary: Vec<(Option<String>, f32, (f32, f32))> = pages.pages.iter()
        .map(|page| (page.name.clone(), page.flow_top, page.size)).collect();
    let mut far = Vec::new();
    let mut stack = vec![&doc.root];
    while let Some(node) = stack.pop() {
        let bottom = node.layout.border_rect.bottom();
        let fragments: Vec<_> = node.layout.box_fragments.iter().map(|rect| (rect.y, rect.h)).collect();
        if bottom > 1201.0 || fragments.iter().any(|(y, h)| y + h > 1201.0) {
            far.push((node.tag.clone(), node.layout.border_rect, fragments,
                node.layout.multicol.as_ref().map(|geometry| geometry.rows.len())));
        }
        stack.extend(node.children.iter());
    }
    assert_eq!(pages.pages.len(), 6, "{summary:?} {far:?}");
    assert_eq!(pages.pages[5].flow_top, 1100.0, "{summary:?}");
}
