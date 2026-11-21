//! Horizontal css-flexbox WPT leftovers (2026-11-05): tables, form controls
//! and ratio-only SVG roots as flex items, and flex container baselines.
//! Offsets are Chrome 154's.

fn load(html: &str) -> crate::types::Document {
    let mut r = crate::Renderer::new();
    r.load_html_with_base(html, "file:///", 800.0, 600.0)
}

/// Border box `(x, y, w, h)` of `#id`.
fn rect(doc: &crate::types::Document, id: &str) -> (f32, f32, f32, f32) {
    let b = doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    (b.x, b.y, b.w, b.h)
}

/// A table flex item is the table wrapper box: the flexed or stretched size
/// includes its captions, a column item's `min-height` is not part of its
/// base size, and a table never gets smaller than its content (WPT
/// `table-as-item-flex-cross-size`, `-stretch-cross-size`, `-min-height-1`,
/// `-min-content-height-2`, `-fixed-min-width-3`).
#[test]
fn table_flex_items_size_the_wrapper_box_and_never_shrink_below_content() {
    let doc = load("<style>body{margin:0}</style>\
        <div style='display:flex;flex-direction:column;width:100px;height:100px'>\
        <table id=t1 style='border-spacing:0;flex-grow:1'><caption style='height:10px'></caption>\
        <caption style='height:20px;caption-side:bottom'></caption><td id=c1></td></table></div>\
        <div style='display:flex;width:100px;height:100px'>\
        <table id=t2 style='border-spacing:0;flex-grow:1'><caption style='height:10px'></caption>\
        <caption style='height:20px;caption-side:bottom'></caption><td id=c2></td></table></div>\
        <div style='display:flex;flex-direction:column;height:200px'>\
        <div id=t3 style='display:table;min-height:80px;flex:1 0 auto;width:100px'>\
        <div style='display:table-cell'><div style='height:1px'></div></div></div>\
        <div id=s3 style='flex:1 0 1px'></div></div>\
        <div style='display:flex;flex-direction:column;height:0;width:100px'>\
        <div id=t4 style='display:table;height:0;width:100px'><div style='display:table-cell'>\
        <div style='height:50px'></div></div></div><div id=s4 style='flex:0 0 50px'></div></div>\
        <div style='display:flex;width:100px;margin-top:100px'>\
        <div id=t5 style='display:table;min-width:50px'><div style='display:table-cell'>\
        <div style='width:100px;height:10px'></div></div></div>\
        <div id=s5 style='height:10px;flex-basis:100px;min-width:0'></div></div>");
    assert_eq!(rect(&doc, "t1"), (0.0, 0.0, 100.0, 100.0));
    assert_eq!(rect(&doc, "c1"), (0.0, 10.0, 100.0, 70.0));
    assert_eq!(rect(&doc, "t2"), (0.0, 100.0, 100.0, 100.0));
    assert_eq!(rect(&doc, "c2"), (0.0, 110.0, 100.0, 70.0));
    assert_eq!(rect(&doc, "t3"), (0.0, 200.0, 100.0, 100.0));
    assert_eq!(rect(&doc, "s3").1, 300.0);
    assert_eq!(rect(&doc, "t4"), (0.0, 400.0, 100.0, 50.0));
    assert_eq!(rect(&doc, "s4").1, 450.0);
    assert_eq!(rect(&doc, "t5"), (0.0, 500.0, 100.0, 10.0));
    assert_eq!(rect(&doc, "s5"), (100.0, 500.0, 0.0, 10.0));
}

/// A checkbox or radio's 13px is a natural size, not a computed `height`,
/// so an `align-self: stretch` item stretches; a range's 129x16 likewise
/// (WPT `stretch-flex-item-checkbox-input`, `-radio-input`,
/// `flexitem-stretch-range`).
#[test]
fn checkbox_and_radio_items_stretch_in_the_cross_axis() {
    let doc = load("<style>body{margin:0}</style>\
        <div style='display:flex;width:50px;height:50px'><input id=k1 type=checkbox style='width:100%;margin:0'></div>\
        <div style='display:flex;flex-direction:column;width:50px;height:50px'>\
        <input id=k2 type=radio style='height:100%;margin:0'></div><input id=k3 type=checkbox>\
        <div style='display:flex;height:200px;width:300px'><input id=r type=range style='flex:1;margin:0'></div>\
        <div style='display:flex'><input id=k4 type=checkbox style='margin:0'><input id=r2 type=range style='margin:0'></div>");
    assert_eq!(rect(&doc, "k1"), (0.0, 0.0, 50.0, 50.0));
    assert_eq!(rect(&doc, "k2"), (0.0, 50.0, 50.0, 50.0));
    let k3 = rect(&doc, "k3");
    assert_eq!((k3.0, k3.2, k3.3), (4.0, 13.0, 13.0));
    let r = rect(&doc, "r");
    assert_eq!((r.2, r.3), (300.0, 200.0));
    // Unstretched widths come from the natural sizes.
    assert_eq!(rect(&doc, "k4").2, 13.0);
    assert_eq!(rect(&doc, "r2").2, 129.0);
}

/// An `<svg>` with only a viewBox has no natural width: in a row its base
/// size is the stretch-fit width with `max-height` transferred through the
/// ratio, and in a column its fit-content width leaves room for its margins
/// (WPT `flex-aspect-ratio-img-row-015`, `svg-root-as-flex-item-002/005`).
#[test]
fn ratio_only_svg_items_fill_the_available_width() {
    let doc = load("<style>body{margin:0}</style>\
        <div style='display:flex;align-items:flex-start;height:200px'>\
        <svg id=v1 viewBox='0 0 1 1' style='max-height:100px'></svg></div>\
        <div style='display:flex;width:100px'><svg id=v2 viewBox='0 0 200 200'></svg></div>\
        <div style='display:flex;flex-direction:column;width:150px;align-items:flex-start'>\
        <svg id=v3 viewBox='0 0 200 200' style='margin-right:50px;margin-bottom:70px'></svg></div>");
    assert_eq!(rect(&doc, "v1"), (0.0, 0.0, 100.0, 100.0));
    assert_eq!(rect(&doc, "v2"), (0.0, 200.0, 100.0, 100.0));
    assert_eq!(rect(&doc, "v3"), (0.0, 300.0, 100.0, 100.0));
}

/// Flex container baselines (css-flexbox-1 §8.5): a column exports its
/// first item's baseline; a `wrap-reverse` row without a baseline-sharing
/// group on its first line takes its last (top) line's first item; and a
/// baseline below the container's bottom edge is exported unclamped. Each
/// container's top is compared with an inline-block holding the same first
/// line of text, so the assertions do not depend on font metrics.
#[test]
fn flex_container_baselines_from_columns_wrap_reverse_and_overflow() {
    let doc = load("<style>body{margin:0;font:16px serif}.s{font-size:8px;line-height:8px}\
        .b{font-size:16px;line-height:16px}</style><div>x\
        <div id=col style='display:inline-flex;flex-direction:column'><div class=s>a</div><div class=b>b</div></div>\
        <div id=ref1 class=s style='display:inline-block'>a</div></div>\
        <div>x<div id=rev style='display:inline-flex;flex-wrap:wrap-reverse;width:40px;height:40px'>\
        <div class=s style='width:20px'>a</div><div class=s style='width:20px'>a</div>\
        <div class=b style='width:20px'>b</div><div class=s style='width:20px'>a</div></div>\
        <div id=ref2 class=b style='display:inline-block'>b</div></div>\
        <div>x<div id=over style='display:inline-flex;height:16px;padding:4px'>\
        <div style='font:26px serif'>a</div></div>\
        <div id=ref3 style='display:inline-block;height:16px;padding:4px'><div style='font:26px serif'>a</div></div></div>");
    assert_eq!(rect(&doc, "col").1, rect(&doc, "ref1").1);
    assert_eq!(rect(&doc, "rev").1, rect(&doc, "ref2").1);
    assert_eq!(rect(&doc, "over").1, rect(&doc, "ref3").1);
}

/// The quirks-mode body fills the viewport even when it holds only inline
/// content (quirks spec "The body element fills the html element quirk"),
/// as a flex body does (WPT `flexbox_quirks_body` and its reference).
#[test]
fn quirks_body_with_only_text_fills_the_viewport() {
    for display in ["block", "flex"] {
        let doc = load(&format!("<!doctype quirks><style>html{{margin:3px}}\
            body{{display:{display};margin:7px}}</style>text"));
        let body = doc.body().unwrap();
        let b = doc.get_bounding_client_rect(body).unwrap();
        assert_eq!((b.y, b.h), (10.0, 600.0 - 20.0), "{display}");
    }
}

/// A baseline below an item's bottom edge gives a negative distance to the
/// cross-end edge, so it does not grow the line (css-flexbox-1 §9.4 step 8;
/// WPT `baseline-outside-flex-item`).
#[test]
fn baseline_below_an_item_does_not_grow_the_line() {
    let doc = load("<style>body{margin:0}</style><div id=f style='display:flex;width:100px;align-items:baseline'>\
        <div id=i style='height:100px;min-width:100px'><div style='margin-top:200px'>baseline</div></div></div>");
    assert_eq!(rect(&doc, "f"), (0.0, 0.0, 100.0, 100.0));
    assert_eq!(rect(&doc, "i"), (0.0, 0.0, 100.0, 100.0));
}

/// A collapsed item's strut is its line's cross size with the item in it,
/// baseline alignment included, so the container is as tall as with the
/// item merely hidden (css-flexbox-1 §4.4; WPT
/// `flexbox-collapsed-item-baseline-001`).
#[test]
fn collapsed_baseline_item_keeps_its_lines_baseline_cross_size() {
    let flex = |id: &str, visibility: &str| format!("<div id={id} style='display:flex;width:50px;align-items:baseline'>\
        <div style='font-size:20px;line-height:20px;padding-top:5px'>a</div>\
        <div style='font-size:10px;line-height:10px;padding-bottom:20px;visibility:{visibility}'>b</div></div>");
    let doc = load(&format!("<style>body{{margin:0}}</style>{}{}", flex("hidden", "hidden"), flex("collapse", "collapse")));
    let (hidden, collapse) = (rect(&doc, "hidden"), rect(&doc, "collapse"));
    assert!(hidden.3 > 35.0, "{hidden:?}");
    assert_eq!(collapse.3, hidden.3);
}

/// `align-items: last baseline` in a row aligns the items' last baselines
/// and packs the group against the cross-end edge, which `wrap-reverse`
/// moves to the top (css-align-3 §9.1; Chrome 154: one- and two-line items
/// share their bottom edge, and a `margin-bottom:5px` item's margin box
/// ends on the container's bottom).
#[test]
fn last_baseline_rows_align_last_lines_at_the_cross_end() {
    let doc = load("<style>body{margin:0;font:10px/10px serif}</style>\
        <div style='display:flex;align-items:last baseline;height:100px'><div id=a>one</div>\
        <div id=b>two<br>lines</div><div id=d style='margin-bottom:5px'>x</div></div>\
        <div style='display:flex;flex-wrap:wrap-reverse;align-items:last baseline;height:100px'>\
        <div id=e>one</div><div id=f>two<br>lines</div></div>");
    let bottom = |id: &str| { let r = rect(&doc, id); r.1 + r.3 };
    assert_eq!(bottom("a"), bottom("b"));
    assert_eq!(bottom("d") + 5.0, 100.0);
    assert_eq!(bottom("d"), bottom("a"));
    assert_eq!(rect(&doc, "f").1, 100.0);
    assert_eq!(bottom("e"), bottom("f"));
}

/// A `table-layout: fixed` table with a percentage width has an infinite
/// max-content width (Chrome 154 and Gecko; a non-fixed one does not), so
/// shrink-to-fit ancestors fill the line and flex items holding one share
/// the row equally (WPT `fixed-table-layout-with-percentage-width-in-flex-item`).
#[test]
fn fixed_percentage_width_tables_have_infinite_max_content() {
    let doc = load("<style>body{margin:0}.t{display:table;width:100%;height:10px}</style>\
        <div id=a style='display:inline-block'><div class=t style='table-layout:fixed'></div></div><br>\
        <div style='display:flex;width:300px'><div id=d><div class=t style='table-layout:fixed'></div></div>\
        <div id=e><div class=t style='table-layout:fixed'></div></div></div>");
    assert_eq!(rect(&doc, "a").2, 800.0);
    // Chrome 154 also gives a non-fixed one 0px (an empty table's
    // max-content); webcore still fills the line there through the older
    // `has_percentage_width_table_child` shrink-to-fit bypass.
    assert_eq!(rect(&doc, "d").2, 150.0);
    assert_eq!(rect(&doc, "e"), (150.0, rect(&doc, "d").1, 150.0, 10.0));
}

/// A column flexed by an indefinite-height column is no percentage basis
/// for its `gap`, so `gap:1%` is zero and its 100px of items stay on one
/// line (css-flexbox-1 §9.8; WPT `gap-percentage-wrap`).
#[test]
fn indefinite_flexed_column_resolves_percentage_gaps_to_zero() {
    let doc = load("<style>body{margin:0}.i{display:flex;width:100px;height:50px}</style>\
        <div style='display:flex;flex-direction:column;align-items:flex-start'>\
        <div id=o style='display:flex;max-width:100px;flex-wrap:wrap;flex-direction:column;align-items:flex-start;gap:1%'>\
        <div class=i></div><div id=b class=i></div></div></div>");
    assert_eq!(rect(&doc, "o"), (0.0, 0.0, 100.0, 100.0));
    assert_eq!(rect(&doc, "b"), (0.0, 50.0, 100.0, 50.0));
}

/// A column item's flex base size is its content height before its own
/// `min-height` applies; the minimum only clamps the hypothetical size, so
/// the free space still grows both items equally (css-flexbox-1 §9.2 step
/// 3E; Chrome 154; WPT `flex-aspect-ratio-img-column-012`).
#[test]
fn column_flex_base_size_ignores_the_items_min_height() {
    let doc = load("<style>body{margin:0}</style>\
        <div style='display:flex;flex-direction:column;height:200px'>\
        <div id=a style='min-height:80px;flex:1 0 auto'><div style='height:1px'></div></div>\
        <div id=b style='flex:1 0 1px'></div></div>");
    assert_eq!(rect(&doc, "a").3, 100.0);
    assert_eq!(rect(&doc, "b"), (0.0, 100.0, 800.0, 100.0));
}

/// A column table item's captions sit outside the table box that
/// `flex-basis` sizes, a specified `height` is no extra minimum, and a
/// caption's floats count toward its height because captions establish a
/// block formatting context (CSS 2.1 §9.4.1; WPT
/// `table-as-item-inflexible-in-column-2`, `-specified-height`,
/// `-stretch-cross-size-5`).
#[test]
fn column_table_items_add_captions_outside_the_flexed_table_box() {
    let doc = load("<style>body{margin:0}.f{display:flex;flex-direction:column;width:100px}\
        .cap{display:table-caption}.fl{float:left;width:75px;height:10px}</style>\
        <div class=f><div id=a style='display:table;box-sizing:content-box;border:10px solid;width:80px;flex:0 0 50px'>\
        <div class=cap style='height:10px;border:10px solid'></div></div></div>\
        <div class=f><div id=b style='display:table;width:100px;height:500px;flex:0 0 100px'></div></div>\
        <div class=f><div id=c style='display:table;height:80px'><div id=cc class=cap><div class=fl></div><div class=fl></div></div>\
        <div style='display:table-cell'><div style='height:10px;width:10px'></div></div></div></div>");
    assert_eq!(rect(&doc, "a").3, 100.0);
    assert_eq!(rect(&doc, "b").3, 100.0);
    assert_eq!(rect(&doc, "cc").3, 20.0);
    assert_eq!(rect(&doc, "c").3, 100.0);
}

/// A relayout whose content width is unchanged still re-resolves percentage
/// padding against the new containing block (WPT `dynamic-isize-change-002`:
/// the item's content box stays 25px while its row grows from 50 to 100px;
/// likewise a fixed-width block whose `padding-left: 10%` follows its parent).
#[test]
fn unchanged_content_width_relayout_resolves_percentage_padding_again() {
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html_with_base("<style>body{margin:0}</style>\
        <div id=f style='display:flex;inline-size:50px;block-size:100px'>\
        <div id=i style='box-sizing:border-box;flex-basis:100%;padding-right:calc(100% - 25px)'></div></div>\
        <div id=p style='width:200px'><div id=q style='width:100px;height:10px;padding-left:10%'></div></div>",
        "file:///", 800.0, 600.0);
    assert_eq!(rect(&doc, "i"), (0.0, 0.0, 50.0, 100.0));
    assert_eq!(rect(&doc, "q").2, 120.0);
    let f = doc.get_element_by_id("f").unwrap();
    doc.set_style_property(f, "inline-size", "100px");
    let p = doc.get_element_by_id("p").unwrap();
    doc.set_style_property(p, "width", "400px");
    r.layout_engine().layout(&mut doc, 800.0);
    assert_eq!(rect(&doc, "i"), (0.0, 0.0, 100.0, 100.0));
    assert_eq!(rect(&doc, "q").2, 140.0);
}

/// Nested shrink-to-fit floats lay out once per level when their inputs
/// repeat: `flexbox-justify-content-vert-001-ref.xhtml` parsed as HTML nests
/// 30 floats through `<div/>`, and the natural-then-shrink passes made its
/// layout exponential in the depth (the plain css-flexbox probe hung).
#[test]
fn nested_shrink_to_fit_floats_lay_out_in_linear_time() {
    let mut html = String::from("<style>body{margin:0}.f{height:200px;float:left;margin-right:2px}\
        .a{width:20px;height:10px}</style>");
    for i in 0..40 { html.push_str(&format!("<div class=f id=f{i}><div class=a>")); }
    let start = std::time::Instant::now();
    let doc = load(&html);
    assert!(start.elapsed() < std::time::Duration::from_secs(60), "{:?}", start.elapsed());
    for i in [0, 1, 20, 39] {
        assert_eq!(rect(&doc, &format!("f{i}")), (0.0, 0.0, 20.0, 200.0), "f{i}");
    }
}

/// A multi-line column shrink-to-fits an `align-self: start` item into its
/// line's final cross size, here widened by a 200px sibling past the 100px
/// container, and the item keeps its flexed main size (WPT `align-self-016`,
/// csswg-drafts issue 11784).
#[test]
fn column_wrap_items_fit_content_into_the_final_line_cross_size() {
    let doc = load("<style>body{margin:0}.fl{float:left;width:100px;height:100px}</style>\
        <div style='display:flex;flex-flow:column wrap;width:100px'>\
        <div id=i style='align-self:start'><div class=fl></div><div class=fl id=b></div></div>\
        <div style='width:200px'></div></div>");
    assert_eq!(rect(&doc, "i"), (0.0, 0.0, 200.0, 200.0));
    assert_eq!(rect(&doc, "b"), (100.0, 0.0, 100.0, 100.0));
}

/// `getComputedStyle` answers a flex item's `auto` margins with the space
/// flex alignment gave them, in rows and columns (WPT `auto-margins-001`).
#[test]
fn computed_auto_margins_of_flex_items_are_their_used_sizes() {
    let doc = load("<style>body{margin:0}</style>\
        <div style='display:flex;width:64px;height:64px'><div id=r style='margin:auto;width:20px;height:10px'></div></div>\
        <div style='display:flex;flex-direction:column;width:64px;height:64px'>\
        <div id=c style='margin:0 auto auto;width:20px;height:10px'></div></div>\
        <div style='width:64px'><div id=b style='margin:0 auto;width:20px;height:10px'></div></div>");
    let m = |id: &str, side: &str| doc.computed_style_property_current(doc.get_element_by_id(id).unwrap(), side);
    assert_eq!([m("r", "margin-top"), m("r", "margin-right"), m("r", "margin-bottom"), m("r", "margin-left")],
        ["27px", "22px", "27px", "22px"]);
    assert_eq!([m("c", "margin-top"), m("c", "margin-right"), m("c", "margin-bottom"), m("c", "margin-left")],
        ["0px", "22px", "54px", "22px"]);
    assert_eq!(m("b", "margin-left"), "22px");
}

/// A flex item that is itself a row flex container contributes the row's
/// baseline-sharing group (its second item here), not its first child's
/// baseline (WPT `flexbox-baseline-multi-line-horiz-003/004` references;
/// offsets are Chrome 154's).
#[test]
fn nested_flex_rows_export_their_baseline_group_through_a_column() {
    let doc = load("<style>body{margin:0}.m{font-size:12px;line-height:12px;width:20px}\
        .b{font-size:16px;line-height:16px;width:20px}.s{font-size:8px;line-height:8px;width:20px;display:inline-block}</style>\
        <div>a<div id=o style='display:inline-flex;flex-direction:column;height:100px'>\
        <div style='display:flex;width:40px'><div class=m>b</div><div class=b style='align-self:baseline'>c</div></div></div>\
        <div id=x class=s>x</div></div>");
    let (o, x) = (rect(&doc, "o"), rect(&doc, "x"));
    assert_eq!(x.1 - o.1, 7.0, "{o:?} {x:?}");
}

/// A fieldset's baseline comes from its content, not its rendered legend
/// (WPT `fieldset-baseline-alignment`).
#[test]
fn fieldset_items_align_on_their_content_baseline() {
    let doc = load("<style>body{margin:0}</style><div style='display:flex;align-items:baseline'>\
        <div id=t>x</div><fieldset style='margin:0;padding:0;border:0'><legend>legend</legend>\
        <div id=c>content</div></fieldset></div>");
    assert_eq!(rect(&doc, "t").1, rect(&doc, "c").1);
    assert!(rect(&doc, "c").1 > 10.0);
}

/// Contiguous text runs, with boxless children and `<br>`s between them,
/// form one anonymous flex item (css-flexbox-1 §4; WPT
/// `anonymous-flex-item-002`, the `flexbox-align-self-baseline-horiz-006`
/// reference); an out-of-flow child still splits them.
#[test]
fn contiguous_text_runs_form_one_anonymous_flex_item() {
    let doc = load("<style>body{margin:0;line-height:20px}</style>\
        <div id=f style='display:inline-flex'>two <span style='display:none'></span>words</div><br>\
        <span id=r>two words</span><br>\
        <div id=g style='display:inline-flex'>two<br>lines</div><br>\
        <div id=c style='display:flex;flex-direction:column'>Two <span style='position:absolute'></span>lines</div>");
    assert_eq!(rect(&doc, "f").2, rect(&doc, "r").2);
    assert_eq!(rect(&doc, "f").3, 20.0, "both words share one line");
    assert_eq!(rect(&doc, "g").3, 40.0);
    assert_eq!(rect(&doc, "c").3, 40.0);
}

/// A collapsed item keeps the cross size of the line it was in while
/// visible, even when collapsing moves it to another line (WPT
/// `flexbox-collapsed-item-horiz-002`, third row).
#[test]
fn collapsed_item_strut_is_its_first_pass_line_cross_size() {
    let doc = load("<style>body{margin:0}.w{display:flex;flex-wrap:wrap;align-content:flex-start;\
        align-items:flex-start;width:30px}</style><div class=w>\
        <div id=a style='width:30px;height:20px'></div>\
        <div style='visibility:collapse;width:15px;height:25px'></div>\
        <div id=t style='width:15px;height:40px'></div></div>");
    assert_eq!(rect(&doc, "a"), (0.0, 0.0, 30.0, 20.0));
    assert_eq!(rect(&doc, "t"), (0.0, 40.0, 15.0, 40.0));
    // `flexbox-collapsed-item-horiz-003`: the first pass stretched the
    // collapsed item's line from 30 to 40px.
    let doc = load("<style>body{margin:0}</style><div style='display:flex;flex-wrap:wrap;width:25px;height:60px'>\
        <div style='width:25px;height:10px'></div><div style='visibility:collapse;width:10px'></div>\
        <div id=t style='width:10px;height:30px'></div></div>");
    assert_eq!(rect(&doc, "t"), (0.0, 40.0, 10.0, 30.0));
}

/// A percentage height inside an anonymous block or an inline box resolves
/// against the enclosing block's definite height in intrinsic sizing too
/// (CSS 2.1 §10.1; WPT `percentage-heights-022/023`).
#[test]
fn percentage_heights_inside_anonymous_and_inline_boxes_size_max_content() {
    let doc = load("<style>body{margin:0}.i{width:max-content;height:200px}canvas{height:100%}</style>\
        <div style='display:flex;flex-direction:column'><div id=a class=i><div></div>\
        <canvas width=400 height=400></canvas></div></div>\
        <div style='display:flex;flex-direction:column'><div id=b class=i><span>\
        <canvas width=400 height=400 style='display:block'></canvas></span></div></div>");
    assert_eq!(rect(&doc, "a").2, 200.0);
    assert_eq!(rect(&doc, "b").2, 200.0);
}

/// A ratio box with `auto` sizes transfers its `min-height` to a minimum
/// intrinsic width on its `box-sizing` box (css-sizing-4 §5.1; WPT
/// `flex-item-transferred-sizes-padding-border-sizing`, `-content-sizing`).
#[test]
fn ratio_items_transfer_min_height_into_intrinsic_width() {
    let doc = load("<style>body{margin:0}.f{display:flex;flex-direction:column;float:left}</style>\
        <div class=f><div id=a style='padding:0 25px;box-sizing:border-box;min-height:100px;aspect-ratio:1/1'></div></div>\
        <div class=f><div id=b style='padding:5px;min-height:90px;aspect-ratio:1/1'></div></div>");
    assert_eq!(rect(&doc, "a"), (0.0, 0.0, 100.0, 100.0));
    assert_eq!(rect(&doc, "b"), (100.0, 0.0, 100.0, 100.0));
}

/// A closed `<select>` is not a scroll container, so its automatic minimum
/// height in a zero-height column is its content (WPT
/// `select-element-zero-height-001/002`); a list box still scrolls.
#[test]
fn closed_select_keeps_its_content_height_in_a_zero_height_column() {
    let doc = load("<style>body{margin:0}select{margin:0}</style>\
        <div style='display:flex;flex-direction:column;height:0'><select id=s><option>Hi</option></select></div>\
        <select id=m multiple><option>Hi</option></select>");
    assert!(rect(&doc, "s").3 > 10.0, "{:?}", rect(&doc, "s"));
    let m = doc.get_element_by_id("m").unwrap();
    assert_eq!(doc.computed_style_property_current(m, "overflow-y"), "auto");
    let s = doc.get_element_by_id("s").unwrap();
    assert_eq!(doc.computed_style_property_current(s, "overflow-y"), "visible");
}

/// A stretched multi-line column item in a definite-height row breaks its
/// lines against the stretched height for its max-content width (Flexbox
/// §9.8 rule 1; WPT `intrinsic-size/col-wrap-009`, Chrome 154 100px), also
/// after the row's height changes.
#[test]
fn stretched_column_wrap_items_take_their_max_content_from_the_stretched_height() {
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html_with_base("<style>body{margin:0}span{width:50px;height:100px}</style>\
        <div id=row style='display:flex;height:200px'><div id=c style='display:flex;\
        flex-flow:column wrap;width:max-content'><span></span><span></span></div></div>\
        <div style='display:flex;height:100px'><div id=a style='display:flex;\
        flex-flow:column wrap'><span></span><span></span></div></div>", "file:///", 800.0, 600.0);
    assert_eq!(rect(&doc, "c"), (0.0, 0.0, 50.0, 200.0));
    assert_eq!(rect(&doc, "a"), (0.0, 200.0, 100.0, 100.0));
    let row = doc.get_element_by_id("row").unwrap();
    doc.set_style_property(row, "height", "100px");
    r.layout_engine().layout(&mut doc, 800.0);
    assert_eq!(rect(&doc, "c"), (0.0, 0.0, 100.0, 100.0));
}

/// A row item's percentage height against the row's definite height is a
/// definite basis for its content's percentage heights when measuring its
/// widths (WPT `percentage-heights-014`, Chrome 154: the `height:100%`
/// canvas is 100px wide, so the item's automatic minimum is 100px), also
/// after the row's height changes.
#[test]
fn percentage_height_items_measure_percentage_content_against_their_height() {
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html_with_base("<style>body{margin:0}</style>\
        <div id=row style='display:flex;width:100px;height:100px'>\
        <div id=i style='height:50%;flex:1'><canvas width=10 height=10 style='height:100%'></canvas></div>\
        <div style='flex:1'></div></div>", "file:///", 800.0, 600.0);
    assert_eq!(rect(&doc, "i"), (0.0, 0.0, 50.0, 50.0));
    let row = doc.get_element_by_id("row").unwrap();
    doc.set_style_property(row, "height", "200px");
    r.layout_engine().layout(&mut doc, 800.0);
    assert_eq!(rect(&doc, "i"), (0.0, 0.0, 100.0, 100.0));
}

/// A column-wrap container's percentage `max-height` breaks its lines for
/// its max-content width when the containing height is definite (WPT
/// `intrinsic-size/col-wrap-dynamic`, Chrome 154).
#[test]
fn column_wrap_percentage_max_height_breaks_max_content_lines() {
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html_with_base("<style>body{margin:0}#f>div{min-width:50px;min-height:100px}</style>\
        <div id=t style='width:max-content;height:200px'><div id=f style='display:flex;\
        flex-flow:column wrap;max-height:100%'><div></div><div></div></div></div>", "file:///", 800.0, 600.0);
    assert_eq!(rect(&doc, "t"), (0.0, 0.0, 50.0, 200.0));
    let t = doc.get_element_by_id("t").unwrap();
    doc.set_style_property(t, "height", "100px");
    r.layout_engine().layout(&mut doc, 800.0);
    assert_eq!(rect(&doc, "t"), (0.0, 0.0, 100.0, 100.0));
}

/// A `wrap-reverse` row whose lines both have baseline groups exports the
/// visually first (top, logically last) line's group (WPT
/// `flex-order-wrap-reverse-baseline`, Chrome 154: "Ref" sits on "B").
#[test]
fn wrap_reverse_rows_export_the_top_lines_baseline_group() {
    let doc = load("<style>body{margin:0;font:10px/1 monospace}.f>div{width:60px;align-self:baseline}</style>\
        <div style='display:flex;align-items:baseline;height:150px'>\
        <div class=f style='display:flex;flex-wrap:wrap-reverse;width:60px'>\
        <div style='order:1'>A</div><div id=b style='order:2;font-size:30px'>B</div></div>\
        <div id=r>Ref</div></div>");
    let (b, r) = (rect(&doc, "b"), rect(&doc, "r"));
    assert!(r.1 > b.1 + 5.0, "Ref {r:?} must align with B {b:?}, not with A below it");
    assert!((r.1 + 8.0 - (b.1 + 24.0)).abs() < 3.0, "baselines: Ref {r:?}, B {b:?}");
}

/// A `column-reverse` container exports its visually first (top, last)
/// item's baseline (Chrome 154: "Ref" at y=17 sits on the 30px "B"; the
/// `flexbox-baseline-multi-line-horiz-004` reference relies on it).
#[test]
fn column_reverse_exports_its_top_items_baseline() {
    let doc = load("<style>body{margin:0;font:10px/1 monospace}</style>\
        <div style='display:flex;align-items:baseline'><div style='display:flex;flex-direction:column-reverse'>\
        <div>A</div><div id=b style='font-size:30px'>B</div></div><div id=r>Ref</div></div>");
    let (b, r) = (rect(&doc, "b"), rect(&doc, "r"));
    assert_eq!(b.1, 0.0);
    assert!((r.1 - 17.0).abs() < 3.0, "Ref {r:?} aligns with B {b:?}");
}

/// The probe's XML tree (`crate::html::xml_tree`): an XML parser neither
/// foster-parents text out of a `<table>` nor drops a `<td>` outside one
/// (WPT `flexbox-table-fixup-001`, `flexbox-align-self-baseline-horiz-001-ref`).
/// The HTML parser still does both.
#[test]
fn xml_tree_keeps_table_text_and_stray_cells_in_place() {
    let html = "<!DOCTYPE html><style>body{margin:0;font:10px/1 monospace}</style>\
        <div id=d><table id=t cellspacing=0 cellpadding=0>abc<br/>de</table></div>\
        <div id=f style='display:flex'><td id=c1>x</td><td id=c2>y</td></div>";
    let html_doc = load(html);
    assert!(html_doc.get_element_by_id("c1").is_none(), "the HTML parser drops a stray td");
    assert_eq!(rect(&html_doc, "t").3, 0.0, "the HTML parser fosters the text out");
    let xml_doc = {
        let _xml = crate::html::XmlTreeScope::enter();
        load(html)
    };
    assert!(rect(&xml_doc, "t").3 >= 20.0, "two lines stay in the table: {:?}", rect(&xml_doc, "t"));
    let (c1, c2) = (rect(&xml_doc, "c1"), rect(&xml_doc, "c2"));
    assert!(c1.2 > 0.0 && c2.0 >= c1.0 + c1.2, "separate cells side by side: {c1:?} {c2:?}");
}

/// An abspos nested in a static child of an `overflow-y:auto` scroller takes
/// the scrollport (the padding box without the bar) as its containing block
/// once the bar appears, like a direct child (CSS 2.1 §11.1.1; WPT
/// css-flexbox `abspos/position-absolute-005`; Chrome 154: 390, not 400).
#[test]
fn nested_abspos_in_auto_scroller_excludes_the_scrollbar() {
    let doc = load("<!DOCTYPE html><style>body{margin:0}</style>\
        <div style='position:relative;overflow-y:auto;width:400px;height:100px'><div>\
        <div style='height:300px'></div><div id=z style='position:absolute;left:0;right:0;height:10px'></div></div></div>\
        <div style='display:flex'><div style='flex:1 1 auto;position:relative;overflow-y:auto;height:100px'><div>\
        <div style='height:300px'></div><div id=w style='position:absolute;left:0;right:0;height:10px'></div></div></div></div>\
        <div style='position:relative;overflow-y:auto;width:400px;height:100px'><div>\
        <div id=v style='position:absolute;left:0;right:0;height:10px'></div></div></div>");
    let bar = 800.0 - rect(&doc, "w").2;
    assert!(bar > 0.0, "the scroller shows a bar: {:?}", rect(&doc, "w"));
    assert_eq!(rect(&doc, "z").2, 400.0 - bar);
    // Without overflow there is no bar.
    assert_eq!(rect(&doc, "v").2, 400.0);
}

/// Quirks mode: the filled body subtracts its used top margin (enlarged by a
/// collapsing first child) and hands its filled height to percentage
/// heights it passes through (Chrome 154; WPT css-flexbox
/// `percentage-size-quirks-003`, `percentage-max-height-004`).
#[test]
fn quirks_body_fill_uses_collapsed_margins_and_feeds_percentages() {
    let doc = load("<body id=b><p style='margin:16px 0 0'>x</p></body>");
    let (_, y, _, h) = rect(&doc, "b");
    assert_eq!((y, h), (16.0, 576.0), "the body ends 8px above the viewport bottom");
    let doc = load("<div id=f style='display:flex;flex-direction:column;height:100%'>\
        <div id=c style='height:100%'></div></div>");
    assert_eq!(rect(&doc, "f").3, 584.0);
    assert_eq!(rect(&doc, "c").3, 584.0);
}

/// A `wrap-reverse` column's baseline comes from the first item of its last
/// line, the one at the cross start (Chrome 154; WPT
/// `flexbox-baseline-multi-line-vert-002`).
#[test]
fn column_wrap_reverse_baseline_is_the_cross_start_lines_first_item() {
    let doc = load("<!DOCTYPE html><style>body{margin:0;font:16px/20px monospace}\
        #f{display:inline-flex;flex-direction:column;flex-wrap:wrap-reverse;width:40px;height:40px}\
        #f>div{width:20px;height:20px}</style>\
        a<div id=f><div id=b style='font-size:8px;line-height:8px'>b</div><div>c</div>\
        <div id=d>d</div><div>e</div></div>");
    let node = |id: &str| doc.find_webcore(doc.get_element_by_id(id).unwrap()).unwrap();
    let left = rect(&doc, "f").0;
    assert_eq!(rect(&doc, "d").0, left, "the last line sits at the cross start");
    assert_eq!(rect(&doc, "b").0, left + 20.0);
    let ascent = node("f").layout.baseline - rect(&doc, "f").1;
    assert!(ascent > 10.0 && ascent < 16.0, "d's 16px baseline, not b's 8px one: {ascent}");
}

/// `self-start`/`self-end` follow the item's own direction on the cross
/// axis: in a horizontal-tb column an `rtl` item's self-start is its right
/// edge (css-align-3 §5.1; WPT `flexbox-align-self-vert-002`).
#[test]
fn column_items_self_start_and_self_end_use_their_own_direction() {
    let doc = load("<!DOCTYPE html><style>body{margin:0}#f{display:flex;flex-direction:column;width:200px}\
        #f>div{width:50px;height:10px;direction:rtl}</style>\
        <div id=f><div id=s style='align-self:self-start'></div><div id=e style='align-self:self-end'></div>\
        <div id=l style='align-self:self-start;direction:ltr'></div></div>\
        <div id=g style='display:flex;flex-direction:column;width:200px;align-items:self-end'>\
        <div id=h style='width:50px;height:10px;direction:rtl'></div></div>");
    assert_eq!(rect(&doc, "s").0, 150.0);
    assert_eq!(rect(&doc, "e").0, 0.0);
    assert_eq!(rect(&doc, "l").0, 0.0);
    assert_eq!(rect(&doc, "h").0, 0.0, "`align-items: self-end` on an rtl item");
}

/// A relatively positioned item shifted into the scroller's end padding
/// adds no scrollable overflow: the end padding extends the in-flow bounds
/// at their static positions, and the shifted box only has to fit the
/// padding box (css-overflow-3 §2.2 as Chrome 154 applies it; WPT
/// `overflow-area-003`).
#[test]
fn relative_items_shifted_into_the_padding_do_not_scroll() {
    let doc = load("<!DOCTYPE html><style>body{margin:0}\
        .t{display:flex;overflow:auto;padding:10px;width:60px;height:60px}\
        .t>div{position:relative;flex-shrink:0;width:60px;height:60px}</style>\
        <div id=a class=t><div style='bottom:-10px;right:-10px'></div></div>\
        <div id=b class=t style='flex-direction:row-reverse'><div style='left:-10px;top:-10px'></div></div>\
        <div id=c class=t style='flex-direction:column-reverse'><div style='left:-10px;top:-10px'></div></div>\
        <div id=d class=t><div style='bottom:-20px;right:-20px'></div></div>");
    let node = |id: &str| doc.find_webcore(doc.get_element_by_id(id).unwrap()).unwrap();
    for id in ["a", "b", "c"] {
        let n = node(id);
        assert_eq!((n.layout.scroll_width, n.layout.scroll_height), (60.0, 60.0), "#{id}");
    }
    let n = node("d");
    assert_eq!((n.layout.scroll_width, n.layout.scroll_height), (70.0, 70.0), "10px past the padding box");
}
