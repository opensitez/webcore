//! Flex intrinsic main sizes with definite flex bases (css-flexbox-1
//! §9.9.1), shrink-to-fit floors at min-content (CSS 2.1 §10.3.5/§10.3.9),
//! and fixed-but-indefinite column item heights (css-flexbox-1 §9.8).

fn rect(doc: &crate::types::Document, id: &str) -> crate::types::Rect {
    doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap()
}

fn load(html: &str) -> crate::types::Document {
    let mut r = crate::Renderer::new();
    r.load_html_with_base(html, "", 800.0, 600.0)
}

fn width(html: &str) -> f32 {
    rect(&load(html), "t").w
}

/// Chrome 154: a float or inline-block narrower than its min-content is
/// widened to it, not squeezed to the available width.
#[test]
fn shrink_to_fit_never_goes_below_min_content() {
    let block = "<div style='width:100px;height:5px'></div>";
    assert_eq!(width(&format!("<!doctype html><div style='width:0'><div id=t style='float:left'>{block}</div></div>")), 100.0);
    assert_eq!(width(&format!("<!doctype html><div style='width:10px'><div id=t style='float:left;padding:0 5px'>{block}</div></div>")), 110.0);
    assert_eq!(width(&format!("<!doctype html><div style='width:0'><div id=t style='display:inline-block'>{block}</div></div>")), 100.0);
    // Text wraps down to its longest word but no narrower.
    let doc = load("<!doctype html><div style='width:0'><div id=t style='float:left'>hello world</div><span id=w>world</span></div>");
    let word = rect(&doc, "w").w;
    assert!(word > 10.0 && (rect(&doc, "t").w - word).abs() < 1.0, "{} vs {word}", rect(&doc, "t").w);
    // Room for the max-content size still shrinks to it.
    assert_eq!(width(&format!("<!doctype html><div style='width:300px'><div id=t style='float:left'>{block}</div></div>")), 100.0);
}

/// WPT `intrinsic-size/row-001/003/004/007` and `row-wrap-002`.
#[test]
fn definite_flex_basis_bounds_row_intrinsic_contributions() {
    let min = |item: &str| width(&format!("<!doctype html><div style='width:0'>\
        <div id=t style='display:flex;float:left;height:10px'>{item}</div></div>"));
    let max = |item: &str| width(&format!("<!doctype html>\
        <div id=t style='display:inline-flex;height:10px'>{item}</div>"));
    // row-001: two 100px floats in an inflexible auto-basis item.
    assert_eq!(min("<div style='flex:0 0 auto'><div style='float:left;width:100px'></div>\
        <div style='float:left;width:100px'></div></div>"), 100.0);
    // row-003: an item that cannot shrink contributes its basis.
    assert_eq!(min("<div style='flex:1 0 100px'></div>"), 100.0);
    // row-004: an item that cannot grow contributes at most its basis.
    assert_eq!(min("<div style='flex:0 1 100px;min-width:0'><div style='width:200px'></div></div>"), 100.0);
    // ... unless its automatic minimum is larger (Chrome 154: 200).
    assert_eq!(min("<div style='flex:0 1 100px'><div style='width:200px'></div></div>"), 200.0);
    // A percentage basis is indefinite: the content counts (Chrome: 50).
    assert_eq!(min("<div style='flex:0 0 50%'><div style='width:50px'></div></div>"), 50.0);
    // Max-content: Chrome 154 gives 50, 50, 100 and 100.
    assert_eq!(max("<div style='flex:0 1 100px'><div style='width:50px'></div></div>"), 50.0);
    assert_eq!(max("<div style='flex:1 1 100px'><div style='width:50px'></div></div>"), 50.0);
    assert_eq!(max("<div style='flex:0 0 100px;min-width:0'><div style='width:200px'></div></div>"), 100.0);
    assert_eq!(max("<div style='flex:0 0 100px;box-sizing:border-box;padding:0 10px'>\
        <div style='width:50px'></div></div>"), 100.0);
    // row-007: max-width (border-box) wins over an inflexible basis.
    assert_eq!(width("<!doctype html><div id=t style='display:flex;width:max-content;height:10px'>\
        <div style='flex:0 0 200px;border:10px solid;box-sizing:border-box;max-width:100px'></div></div>"), 100.0);
    // A multi-line row does not bound min-content contributions by the basis
    // (Chrome 154: 0), but does bound max-content ones, then raises the sum
    // to the min-content size (Chrome 154: 200).
    assert_eq!(width("<!doctype html><div style='width:0'><div id=t style='display:flex;flex-wrap:wrap;\
        float:left;height:10px'><div style='flex:1 0 100px'></div><div style='flex:1 0 70px'></div></div></div>"), 0.0);
    assert_eq!(width("<!doctype html><div id=t style='display:inline-flex;flex-wrap:wrap;height:10px'>\
        <div style='flex:0 0 100px;min-width:0'><div style='width:200px'></div></div>\
        <div style='width:30px;margin-left:-50px'></div></div>"), 200.0);
    // row-wrap-002: max-content is raised to the min-content size.
    assert_eq!(width("<!doctype html><div id=t style='display:flex;flex-wrap:wrap;width:max-content;height:10px'>\
        <div style='width:100px'></div><div style='width:0;margin-left:-10px'></div></div>"), 100.0);
}

/// WPT `percentage-heights-008/016`: a column item's flexed height is not
/// definite when its column's height and its own flex basis are not, so a
/// percentage height inside it behaves as `auto`.
#[test]
fn indefinite_column_item_heights_are_no_percentage_basis() {
    let doc = load("<!doctype html><div style='display:flex;flex-direction:column'>\
        <div style='display:flex;flex-direction:column'><div style='height:100px'></div>\
        <div id=p style='height:50%'></div></div></div>\
        <div style='display:flex;flex-direction:column'>\
        <div style='flex:1 1 content;height:100px;min-height:0'><div style='height:100px'></div>\
        <div id=q style='height:100%'></div></div></div>");
    assert_eq!(rect(&doc, "p").h, 0.0);
    assert_eq!(rect(&doc, "q").h, 0.0);
    // A length basis keeps the item definite (Blink `IsItemMainSizeDefinite`).
    let doc = load("<!doctype html><div style='display:flex;flex-direction:column'>\
        <div style='height:80px'><div id=r style='height:50%'></div></div>\
        <div style='flex:0 0 60px'><div id=s style='height:50%'></div></div></div>\
        <div style='display:flex;flex-direction:column;height:200px'>\
        <div style='flex:1'><div id=u style='height:50%'></div></div></div>");
    assert_eq!(rect(&doc, "r").h, 40.0);
    assert_eq!(rect(&doc, "s").h, 30.0);
    // A definite column keeps its flexed items definite.
    assert_eq!(rect(&doc, "u").h, 100.0);
    // Chrome 154: `flex:1` (a 0% basis) in a `min-height` column stays
    // indefinite, so the percentage child is empty.
    let doc = load("<!doctype html><div style='display:flex;flex-direction:column;min-height:300px'>\
        <div style='flex:1'><div id=v style='height:50%'></div></div></div>");
    assert_eq!(rect(&doc, "v").h, 0.0);
}

/// Compat: a horizontal `-webkit-box` is a single-line row flexbox driven by
/// `-webkit-box-*` (WPT `webkit-box-no-balance`,
/// `flexbox-safe-overflow-position-006`).
#[test]
fn horizontal_webkit_box_lays_out_as_a_legacy_flex_row() {
    let doc = load("<!doctype html><style>body{margin:0}</style>\
        <div id=box style='display:-webkit-box;flex-wrap:balance;width:90px'>\
        <div id=a style='width:50px;height:10px;-webkit-box-flex:1;flex-grow:0'></div>\
        <div id=b style='width:50px;height:10px;-webkit-box-flex:1'></div>\
        <div id=c style='width:50px;height:10px;-webkit-box-flex:1'></div></div>\
        <div id=end style='display:-webkit-box;-webkit-box-align:end;-webkit-box-pack:center;width:200px;height:90px'>\
        <div id=d style='min-width:100px;min-height:100px;align-self:safe center'></div></div>\
        <div id=clamp style='display:-webkit-box;-webkit-box-orient:vertical;-webkit-line-clamp:2'>a</div>");
    for id in ["a", "b", "c"] {
        assert_eq!(rect(&doc, id).w, 30.0, "{id}");
        assert_eq!(rect(&doc, id).y, 0.0, "{id}");
    }
    assert_eq!(rect(&doc, "b").x, 30.0);
    // `align-self` is ignored; `-webkit-box-align:end` overflows upwards.
    let end = rect(&doc, "end");
    assert_eq!(rect(&doc, "d").y, end.y - 10.0);
    assert_eq!(rect(&doc, "d").x, 50.0);
    let mut doc = doc;
    let node = doc.get_element_by_id("box").unwrap();
    assert_eq!(doc.computed_style_property(node, "display"), "-webkit-box");
    assert_eq!(doc.computed_style_property(node, "-webkit-box-align"), "stretch");
    let node = doc.get_element_by_id("end").unwrap();
    assert_eq!(doc.computed_style_property(node, "-webkit-box-pack"), "center");
    // The vertical legacy line-clamp box stays a block container.
    let node = doc.get_element_by_id("clamp").unwrap();
    assert_eq!(doc.computed_style_property(node, "display"), "flow-root");
}

/// WPT `balance-available-size-002`: in a balanced row with
/// `flex-line-count: 2`, vertical items wrap their inline content against
/// half the cross space.
#[test]
fn row_line_count_gives_vertical_items_a_share_of_the_height() {
    let doc = load("<!doctype html><style>body{margin:0}#f{display:flex;flex-wrap:balance;flex-line-count:2;\
        gap:20px;height:220px}#f>div{writing-mode:vertical-rl;line-height:0}\
        span{display:inline-block;width:50px;height:100px}</style>\
        <div id=f><div id=a><span></span><span></span></div><div id=b><span></span><span></span></div>\
        <div id=c><span></span><span></span></div></div>");
    for id in ["a", "b", "c"] {
        assert_eq!((rect(&doc, id).w, rect(&doc, id).h), (100.0, 100.0), "{id}");
    }
    assert_eq!((rect(&doc, "b").x, rect(&doc, "b").y), (120.0, 0.0));
    assert_eq!((rect(&doc, "c").x, rect(&doc, "c").y), (0.0, 120.0));
}

/// WPT `relayout-intrinsic-block-size`: a stretched canvas in a definite
/// single-line row takes its width from the row height through its ratio;
/// WPT `align-self-015`: a column item with `margin: 0 auto` shrinks to
/// fit and centres in its line.
#[test]
fn stretched_canvas_and_auto_margin_column_items() {
    let doc = load("<!doctype html><style>body{margin:0}</style>\
        <div style='display:flex;flex-direction:column'><div style='display:flex;height:100px'>\
        <canvas id=c width=200 height=200></canvas></div><div></div></div>\
        <div style='display:flex;flex-flow:column wrap;width:400px;height:60px'>\
        <div id=m style='margin:0 auto'><span style='display:inline-block;width:100px;height:10px'></span></div>\
        <div style='width:100px;height:30px'></div><div style='width:100px;height:30px'></div></div>");
    assert_eq!((rect(&doc, "c").w, rect(&doc, "c").h), (100.0, 100.0));
    let m = rect(&doc, "m");
    assert_eq!(m.w, 100.0);
    assert_eq!(m.x, 50.0, "centred in the first 200px line");
}

/// Chrome 154: `flex-basis: content` sends a stretched canvas's height
/// through its ratio as well, ignoring the canvas's own `width` (WPT
/// `flexbox-flex-basis-content-001a`: 10x50, as with `flex-basis: auto`).
#[test]
fn content_basis_canvas_transfers_its_stretched_height() {
    let doc = load("<!doctype html><style>body{margin:0}div{display:flex;height:50px;width:200px}\
        canvas{flex:0 0 content;min-width:0}</style>\
        <div><canvas id=a width=20></canvas></div><div><canvas id=b width=20 style='width:8px'></canvas></div>");
    for id in ["a", "b"] {
        let r = rect(&doc, id);
        assert!((r.w - 50.0 * 20.0 / 150.0).abs() < 0.1 && r.h == 50.0, "{id}: {r:?}");
    }
}

/// css-flexbox-1 §9.9.3: a row item's main-size contribution is the larger
/// of its min/max-content size and a length `width`, capped by the flex base
/// size when it cannot grow (WPT `flex-container-min-content-001` and
/// `max-content-001`, row cases 2, 5, 11, 15, 17, 20 and 23). Chrome 154
/// contributes the `width` alone; case 15 (the automatic minimum is the
/// content size, not the width) matches Chrome too.
#[test]
fn row_item_contributions_take_the_larger_of_content_and_width() {
    let min = |item: &str| width(&format!("<!doctype html><div style='width:0'>\
        <div id=t style='display:flex;float:left;height:10px'>{item}</div></div>"));
    let max = |item: &str| width(&format!("<!doctype html>\
        <div id=t style='display:inline-flex;height:10px'>{item}</div>"));
    let block = |w: u32| format!("<div style='width:{w}px;height:1px'></div>");
    let item = |style: &str, w: u32| format!("<div style='{style}'>{}</div>", block(w));
    // Growable items contribute their content past a smaller width.
    assert_eq!(min(&item("flex:auto;width:4px", 10)), 10.0);
    assert_eq!(min(&item("flex:1 1 20px;width:4px", 10)), 10.0);
    assert_eq!(min(&item("flex:1 0 auto;width:4px", 10)), 10.0);
    assert_eq!(max(&item("flex:auto;width:4px", 30)), 30.0);
    // An inflexible basis caps it: a length width for `auto`, else the basis.
    assert_eq!(min(&item("flex:0 1 auto;width:4px", 10)), 4.0);
    assert_eq!(max(&item("flex:0 1 auto;width:4px", 30)), 4.0);
    assert_eq!(min(&item("flex:0 1 20px;width:4px", 10)), 10.0);
    // The automatic minimum is the content size capped by the width.
    assert_eq!(min(&item("flex:0 1 2px;width:15px", 10)), 10.0);
    assert_eq!(max(&item("flex:0 1 2px;width:40px", 10)), 10.0);
    // max-width still clamps the content; scroll containers keep the width.
    assert_eq!(max(&item("flex:auto;width:4px;max-width:6px", 30)), 6.0);
    assert_eq!(max(&item("flex:auto;width:4px;overflow:hidden", 30)), 4.0);
    // A width at least the content size is the contribution, as before.
    assert_eq!(min(&item("flex:auto;width:15px", 10)), 15.0);
    assert_eq!(max(&item("flex:auto;width:40px", 30)), 40.0);
}
