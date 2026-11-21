//! css-box-4 §3.3 `margin-trim` on block containers. Chrome 155 does not
//! implement the property, so the expectations are the WPT
//! `css/css-box/margin-trim` tests' (WebKit's implementation agrees).

use crate::types::{Document, Rect};

fn rect(doc: &Document, id: &str) -> Rect {
    doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap()
}

fn offset(doc: &Document, id: &str, container: &str) -> f32 {
    rect(doc, id).y - rect(doc, container).y
}

fn close(actual: f32, expected: f32, what: &str) {
    assert!((actual - expected).abs() < 0.51, "{what}: {actual} != {expected}");
}

fn style(doc: &mut Document, id: &str, property: &str) -> String {
    doc.computed_style_property(doc.get_element_by_id(id).unwrap(), property)
}

const COMPUTED_PAGE: &str = r#"<!doctype html><style>
container { display: block; inline-size: 200px; border: 1px solid blue; }
container.collapsing { border: none; }
item { display: block; block-size: 25px; background-color: green; }
wrapper { display: block; }
self-collapsing { display: block; block-size: 0px; margin-block: 14px; }
.vertical { writing-mode: vertical-lr; }
</style>
<container id=c1 style="margin-trim: block-start"><item id="trimmed-block-start" style="margin-block-start: 20px"></item><item></item></container>
<container id="trimmed-block-end-container" style="margin-trim: block-end"><item></item><item id="trimmed-block-end" style="margin-block-end: 20px"></item></container>
<container id=c3 style="margin-trim: block-start"><item id="trimmed-percentage-block-start" style="margin-block-start: 10%"></item><item></item></container>
<container id="collapsed-through-container" style="margin-trim: block-start"><wrapper><item id="trimmed-collapsed-through" style="margin-block-start: 20px"></item></wrapper><item></item></container>
<container id="self-collapsing-container" style="margin-trim: block-end; border: none; border-block-start: 1px solid blue"><item></item><self-collapsing id="trimmed-self-collapsing"></self-collapsing></container>
<container id=c6 class="vertical" style="margin-trim: block-start"><item id="trimmed-block-start-vertical" style="margin-block-start: 20px"></item><item></item></container>
<container class="collapsing" id="collapsing-container"><item id="collapsed-block-start" style="margin-block-start: 20px"></item><item></item></container>
<container id="self-collapsing-block-end-border-container" style="margin-trim: block-end"><item></item><self-collapsing id="trimmed-self-collapsing-block-end-border"></self-collapsing></container>
<container id="collapsed-through-block-end-container" style="margin-trim: block-end"><item></item><wrapper><item id="trimmed-collapsed-through-block-end" style="margin-block-end: 20px"></item></wrapper></container>
"#;

/// WPT `margin-trim-computed-value.html`: trimmed margins leave layout but
/// keep their resolved values.
#[test]
fn trimmed_block_margins_leave_layout_but_keep_resolved_values() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(COMPUTED_PAGE, 800.0);

    close(offset(&doc, "trimmed-block-start", "c1"), 1.0, "block-start");
    assert_eq!(style(&mut doc, "trimmed-block-start", "margin-top"), "20px");
    close(rect(&doc, "trimmed-block-end-container").h, 52.0, "block-end height");
    assert_eq!(style(&mut doc, "trimmed-block-end", "margin-bottom"), "20px");
    close(offset(&doc, "trimmed-percentage-block-start", "c3"), 1.0, "percentage");
    assert_eq!(style(&mut doc, "trimmed-percentage-block-start", "margin-top"), "20px");
    close(offset(&doc, "trimmed-collapsed-through", "collapsed-through-container"), 1.0, "collapsed through");
    close(offset(&doc, "trimmed-self-collapsing", "self-collapsing-container"), 26.0, "self-collapsing offset");
    close(rect(&doc, "self-collapsing-container").h, 26.0, "self-collapsing height");
    assert_eq!(style(&mut doc, "trimmed-self-collapsing", "margin-top"), "14px");
    let vertical = rect(&doc, "trimmed-block-start-vertical").x - rect(&doc, "c6").x;
    close(vertical, 1.0, "vertical-lr block-start");
    assert_eq!(style(&mut doc, "trimmed-block-start-vertical", "margin-left"), "20px");
    close(offset(&doc, "collapsed-block-start", "collapsing-container"), 0.0, "untrimmed collapse");
    close(offset(&doc, "trimmed-self-collapsing-block-end-border", "self-collapsing-block-end-border-container"),
        26.0, "self-collapsing beside border");
    close(rect(&doc, "self-collapsing-block-end-border-container").h, 27.0, "bordered height");
    close(offset(&doc, "trimmed-collapsed-through-block-end", "collapsed-through-block-end-container"),
        26.0, "collapsed-through block-end offset");
    close(rect(&doc, "collapsed-through-block-end-container").h, 52.0, "collapsed-through block-end height");
}

/// WPT `block-container-block-end-self-collapsing-children-*`: the
/// self-collapsing boxes after the last box with content, and those nested
/// at the end of that box, sit on the trimmed edge.
#[test]
fn trailing_self_collapsing_boxes_sit_on_the_trimmed_block_end_edge() {
    let head = "<!doctype html><style>body{margin:8px}container{display:block}\
        .trim{margin-trim:block}</style>";
    let cases: [(&str, &[(&str, f32)]); 4] = [
        // -offsets.html
        ("<style>container{margin-trim:block;margin-block-end:10px}item{display:block;margin-block-end:40px;\
          inline-size:50px;block-size:50px}.collapsed{margin-block-start:50px;block-size:0}</style>\
          <container><item id=a></item><item id=b class=collapsed></item><item id=c class=collapsed></item></container>",
         &[("a", 8.0), ("b", 58.0), ("c", 58.0)]),
        // -offsets-nested-once.html
        ("<style>item{display:block;margin-block-end:40px;inline-size:50px;block-size:50px}\
          .collapsed{margin-block-start:50px;block-size:0}</style><container class=trim><container>\
          <item id=a></item><item id=b class=collapsed></item><item id=c class=collapsed></item></container></container>",
         &[("a", 8.0), ("b", 58.0), ("c", 58.0)]),
        // -nested-at-bottom.html
        ("<style>item{display:block;inline-size:50px;block-size:50px}.collapsed{block-size:0}</style>\
          <container class=trim><container><item></item>\
          <item id=a class=collapsed style='margin-block:10px 20px'><item id=b class=collapsed style='margin-block:-40px 50px'></item>\
          <item id=c class=collapsed style='margin-block:35px 5px'><item id=d class=collapsed style='margin-block:300px 100px'></item></item></item>\
          </container><item id=e class=collapsed style='margin-block:40px 23px'></item>\
          <item id=f class=collapsed style='margin-block:100px 200px'><item id=g class=collapsed style='margin-block:-100px -200px'></item></item>\
          </container>",
         &[("a", 58.0), ("b", 58.0), ("c", 58.0), ("d", 58.0), ("e", 58.0), ("f", 58.0), ("g", 58.0)]),
        // -nested-margin-trim.html
        ("<style>item{display:block;inline-size:50px;block-size:10px}.collapsed{margin-block:50px 100px;block-size:0}</style>\
          <container class=trim><container><item id=a></item><container><item></item><container><item></item>\
          <container class=trim><item></item><container><item></item><item id=b class=collapsed></item></container>\
          </container></container></container></container></container>",
         &[("a", 8.0), ("b", 58.0)]),
    ];
    for (index, (body, expected)) in cases.iter().enumerate() {
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html(&format!("{head}{body}"), 800.0);
        for (id, y) in *expected {
            close(rect(&doc, id).y, *y, &format!("case {index} #{id}"));
        }
    }
}

/// WPT green-square tests: self-collapsing children at a trimmed edge, the
/// trimming box's own margins, and margins separated from the edge by padding.
#[test]
fn trimmed_edges_keep_the_containers_own_margins() {
    let mut renderer = crate::Renderer::new();
    // -block-end-self-collapsing-and-border.html
    let doc = renderer.load_html("<!doctype html><style>body{margin:0}</style><div style='width:100px;height:100px'>\
        <div id=t style='margin-trim:block-end;border:solid green'><div style='height:94px'></div>\
        <div style='margin-top:222px'></div><div style='margin-top:222px'></div></div></div>", 800.0);
    close(rect(&doc, "t").h, 100.0, "bordered self-collapsing");
    // -block-end-self-collapsing-block-start-margin.html and its nested form.
    for html in [
        "<div style='margin-top:70px;margin-trim:block-end'><div style='margin-top:222px'></div></div>",
        "<div style='margin-top:70px'><div style='margin-trim:block-end'><div style='margin-top:222px'></div></div>",
    ] {
        let doc = renderer.load_html(&format!("<!doctype html><style>body{{margin:0}}</style>\
            <div style='display:flow-root;width:100px'>{html}<div id=n style='height:30px'></div></div>"), 800.0);
        close(rect(&doc, "n").y, 70.0, html);
    }
    // -non-adjoining-item.html: padding does not stop the trim.
    let doc = renderer.load_html("<!doctype html><style>body{margin:0}</style>\
        <div id=c style='width:min-content;margin-bottom:100px;padding-bottom:50px;margin-trim:block'>\
        <div id=k style='margin-top:50px;margin-bottom:200px;width:100px;height:50px'></div></div><div id=n>x</div>", 800.0);
    close(rect(&doc, "k").y, 0.0, "padded child");
    close(rect(&doc, "c").h, 100.0, "padded container");
    close(rect(&doc, "n").y, 200.0, "following text");
    // -block-start-collapsed-margins.html: a leading self-collapsing child
    // carries the next child's margin to the edge; the container's own stays.
    let doc = renderer.load_html("<!doctype html><style>body{margin:0}item{display:block;margin-top:40px;\
        width:50px;height:50px}</style><item style='margin-top:0'></item><div id=c style='margin-trim:block;margin-top:10px'>\
        <item style='margin-top:0;height:0'></item><item id=i></item></div>", 800.0);
    close(rect(&doc, "i").y, 60.0, "leading self-collapsing");
}

#[test]
fn margin_trim_grammar_is_block_axis_only() {
    let mut renderer = crate::Renderer::new();
    for (value, computed) in [
        ("none", "none"), ("block", "block"), ("block-start", "block-start"),
        ("block-end", "block-end"), ("block-end block-start", "block"),
        ("BLOCK-START  block-end", "block"),
        ("inline", "none"), ("block inline", "none"), ("inline-start", "none"),
        ("block-start block-start", "none"), ("none block", "none"), ("block block-end", "none"),
    ] {
        let mut doc = renderer.load_html(&format!("<div id=d style='margin-trim:{value}'></div>"), 400.0);
        assert_eq!(style(&mut doc, "d", "margin-trim"), computed, "{value}");
        let supported = crate::css::supports_condition_matches(&format!("(margin-trim: {value})"));
        assert_eq!(supported, computed != "none" || value == "none", "@supports {value}");
    }
}

#[test]
fn changing_margin_trim_relayouts_the_container() {
    let mut frame = crate::frame::EngineFrame::empty(400.0, 400.0);
    frame.start_streaming("https://example.test/");
    frame.feed_html_chunk(b"<!doctype html><style>body{margin:0}</style><div id=c style='border:1px solid'>\
        <div id=a style='margin-top:20px;height:10px'></div><div id=b style='height:0;margin:30px 0'></div></div>");
    frame.update_frame();
    let check = |frame: &crate::frame::EngineFrame, a: f32, b: f32, h: f32| {
        close(rect(&frame.doc, "a").y, a, "first");
        close(rect(&frame.doc, "b").y, b, "trailing");
        close(rect(&frame.doc, "c").h, h, "container");
    };
    check(&frame, 21.0, 61.0, 62.0);
    let container = frame.doc.get_element_by_id("c").unwrap();
    frame.doc.set_attribute(container, "style", "border:1px solid;margin-trim:block");
    frame.update_frame();
    check(&frame, 1.0, 11.0, 12.0);
    frame.doc.set_attribute(container, "style", "border:1px solid");
    frame.update_frame();
    check(&frame, 21.0, 61.0, 62.0);
}

/// WPT `multicol-spanner-001`/`-003`: a multi-column container trims the
/// spanner margins adjoining its edges.
#[test]
fn multicol_containers_trim_spanner_margins_at_their_edges() {
    let mut renderer = crate::Renderer::new();
    for (trim, top, height) in [("block", 0.0, 100.0), ("block-end", 20.0, 100.0), ("none", 20.0, 140.0)] {
        let spanner_h = if trim == "block" { 100 } else { 80 };
        let doc = renderer.load_html(&format!("<!doctype html><style>body{{margin:0}}</style>\
            <div style='display:flow-root;width:100px'><div id=m style='columns:2;margin-trim:{trim}'>\
            <div id=s style='column-span:all;margin:20px 0;height:{spanner_h}px'></div></div></div>"), 800.0);
        let (m, s) = (rect(&doc, "m"), rect(&doc, "s"));
        close(s.y - m.y, top, &format!("{trim} spanner"));
        let expected = if trim == "none" { 20.0 + 80.0 + 20.0 } else { height };
        close(m.h, expected, &format!("{trim} container"));
    }
}

/// An absolutely positioned box after a trimmed trailing group takes its
/// static position on the trimmed edge.
#[test]
fn static_positions_after_a_trimmed_group_use_the_trimmed_edge() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>body{margin:0}</style>\
        <div id=c style='margin-trim:block-end;border:1px solid'><div style='height:10px;margin-bottom:30px'></div>\
        <div style='margin:20px 0'></div><div id=a style='position:absolute;width:5px;height:5px'></div></div>", 800.0);
    close(rect(&doc, "c").h, 12.0, "container");
    close(rect(&doc, "a").y, 11.0, "static position");
}

/// An absolutely positioned box after a trimmed trailing group takes its
/// static position on the trimmed edge: its hypothetical static box is a
/// self-collapsing box in that group, and those sit on the trimmed edge
/// (css-box-4 §3.3). Without trimming it sits below the 30px margin.
#[test]
fn abspos_static_position_after_a_trimmed_trailing_group_is_on_the_trimmed_edge() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(r#"<!doctype html><style>body{margin:0}
        .c{width:100px} .k{height:20px;margin-bottom:30px} .a{position:absolute;width:10px;height:10px}</style>
        <div id=t class=c style="margin-trim:block-end"><div class=k></div><div id=ta class=a></div></div>
        <div id=u class=c><div class=k></div><div id=ua class=a></div></div>"#, 400.0);
    close(offset(&doc, "ta", "t"), 20.0, "trimmed");
    close(offset(&doc, "ua", "u"), 50.0, "untrimmed");
}
