//! css-conditional-5 scroll-state container queries, against Chrome 155
//! probes (`scroll2/p1.html`, `p2.html`, `p8.html`) and the local WPT copies
//! in `css/css-conditional/container-queries/scroll-state/`.

use crate::types::{Color, Document};

const FIXTURE: &str = r#"<style>body{margin:0}
.sc{overflow:auto;height:100px;width:100px;container-type:scroll-state}
.plain{container-type:scroll-state}
.big{height:300px;width:300px}
.t{color:red}
@container scroll-state(scrollable: bottom){ .t{color:green} }
@container scroll-state(scrollable: top){ .t{background-color:blue} }
@container scroll-state(scrollable){ .t{outline-color:lime} }
@container scroll-state(scrollable: x){ .t{border-left-color:lime} }
@container scroll-state(scrollable: none){ .t{column-rule-color:lime} }
</style>
<div class=sc id=a><div class=big><span class=t id=ta>x</span></div></div>
<div style="overflow:auto;height:100px;width:100px"><div class=plain><div class=big><span class=t id=tb>x</span></div></div></div>
<div class=sc id=c style="overflow:hidden"><div class=big><span class=t id=tc>x</span></div></div>
<div class=sc id=d><div style="height:10px"><span class=t id=td>x</span></div></div>"#;

const RED: Color = Color::rgb(255, 0, 0);
const GREEN: Color = Color::rgb(0, 128, 0);
const LIME: Color = Color::rgb(0, 255, 0);
const BLUE: Color = Color::rgb(0, 0, 255);

/// (bottom, top, any, x, none) query results for one target.
fn state(doc: &Document, id: &str) -> [bool; 5] {
    let s = &doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().style;
    [s.text.color == GREEN, s.background.background_color == BLUE, s.border.outline_color == LIME,
        s.border.border_left_color == LIME, s.layout.column_rule_color == LIME]
}

#[test]
fn scrollable_queries_follow_the_scroll_state_container() {
    let mut doc = crate::html::parse_html(FIXTURE);
    let mut engine = crate::layout::LayoutEngine::new();
    engine.layout(&mut doc, 800.0);
    assert_eq!(state(&doc, "ta"), [true, false, true, true, false], "unscrolled overflowing scroller");
    // Chrome: a non-scroller scroll-state container answers `none`, even
    // inside a scroller; it never reaches the outer scroller.
    assert_eq!(state(&doc, "tb"), [false, false, false, false, true], "non-scroller container");
    assert_eq!(state(&doc, "td"), [false, false, false, false, true], "no overflow");
    let target = doc.get_node(doc.get_element_by_id("ta").unwrap()).unwrap();
    assert_ne!(target.style.text.color, RED);

    let a = doc.get_element_by_id("a").unwrap();
    let c = doc.get_element_by_id("c").unwrap();
    doc.element_scroll_to(a, 0.0, 50.0);
    doc.element_scroll_to(c, 0.0, 200.0);
    engine.layout(&mut doc, 800.0);
    assert_eq!(state(&doc, "ta"), [true, true, true, true, false], "scrolled midway");
    // §7.4: `overflow: hidden` content is not reachable by user scrolling,
    // so it answers `none` (Chrome 155 matches `top` and `x`; the spec text
    // is followed).
    assert_eq!(state(&doc, "tc"), [false, false, false, false, true], "hidden scroller");
    doc.element_scroll_to(a, 0.0, 0.0);
    engine.layout(&mut doc, 800.0);
    assert_eq!(state(&doc, "ta"), [true, false, true, true, false], "back at the top");
}

/// The prepared snapshot map is thread-local and node ids are arena-local,
/// so a document cascaded after another one's settlement must install its
/// own snapshot first. Container-conditioned rules are applied only by the
/// settlement (which prepares its own document's snapshot), so this checks
/// the entry points that cascade outside it.
#[test]
fn a_cascade_outside_settlement_installs_its_own_documents_snapshot() {
    let mut unscrolled = crate::html::parse_html(FIXTURE);
    let mut scrolled = crate::html::parse_html(FIXTURE);
    let mut engine = crate::layout::LayoutEngine::new();
    engine.layout(&mut unscrolled, 800.0);
    let a = scrolled.get_element_by_id("a").unwrap();
    assert_eq!(a, unscrolled.get_element_by_id("a").unwrap(), "same node ids in both documents");
    engine.layout(&mut scrolled, 800.0);
    scrolled.element_scroll_to(a, 0.0, 50.0);
    engine.layout(&mut scrolled, 800.0);
    assert_eq!(state(&scrolled, "ta"), [true, true, true, true, false], "scrolled midway");
    assert!(crate::css::scroll_state::prepared_for(&scrolled));
    assert!(!crate::css::scroll_state::prepared_for(&unscrolled), "the thread holds the scrolled document's map");
    unscrolled.recascade();
    assert!(crate::css::scroll_state::prepared_for(&unscrolled), "`recascade` installs its own snapshot");
    engine.layout(&mut unscrolled, 800.0);
    assert_eq!(state(&unscrolled, "ta"), [true, false, true, true, false], "and keeps its own `scrollable: top` answer");
    scrolled.recascade();
    assert!(crate::css::scroll_state::prepared_for(&scrolled));
    engine.layout(&mut scrolled, 800.0);
    assert_eq!(state(&scrolled, "ta"), [true, true, true, true, false], "the scrolled one its own");
}

#[test]
fn scroll_state_container_type_parses_and_supports() {
    use crate::css::parser::declaration_is_valid as valid;
    for (value, expected) in [("scroll-state", true), ("size scroll-state", true), ("scroll-state inline-size", true),
        ("scroll-state scroll-state", false), ("normal scroll-state", false), ("bogus", false)] {
        assert_eq!(valid("container-type", value), expected, "{value}");
    }
    assert!(valid("container", "panel / scroll-state"));
}

fn frame(html: &str) -> crate::frame::EngineFrame {
    let mut frame = crate::frame::EngineFrame::new(crate::html::parse_html(html), 800.0, 600.0);
    frame.update_frame();
    frame
}

/// (color, background, outline, border-left, column-rule) query results.
fn hits(frame: &crate::frame::EngineFrame, id: &str) -> [bool; 5] {
    state(&frame.doc, id)
}

#[test]
fn stuck_queries_follow_sticky_offsets() {
    let mut frame = frame(r#"<style>body{margin:0}
.sc{overflow:auto;height:100px;width:100px}
.st{position:sticky;top:0;bottom:0;height:20px;container-type:scroll-state}
.t{color:red}
@container scroll-state(stuck: top){ .t{color:green} }
@container scroll-state(stuck: bottom){ .t{background-color:blue} }
@container scroll-state(stuck: block-start){ .t{outline-color:lime} }
@container scroll-state(stuck){ .t{border-left-color:lime} }
@container scroll-state(stuck: none){ .t{column-rule-color:lime} }
</style>
<div class=sc id=a><div style="height:30px"></div><div class=st><span class=t id=t1>x</span></div><div style="height:300px"></div></div>
<div class=sc id=b><div style="height:300px"></div><div class=st><span class=t id=t2>x</span></div><div style="height:30px"></div></div>
<div class=sc id=c><div style="height:30px"></div><div style="height:40px"><div class=st style="bottom:auto"><span class=t id=t3>x</span></div></div><div style="height:300px"></div></div>
<div class=st style="position:static"><span class=t id=t4>x</span></div>"#);
    // Chrome 155 (p1): the bottom-stuck box matches `bottom` and bare `stuck`.
    assert_eq!(hits(&frame, "t1"), [false, false, false, false, true], "natural position");
    assert_eq!(hits(&frame, "t2"), [false, true, false, true, false], "stuck to the bottom");
    assert_eq!(hits(&frame, "t4"), [false, false, false, false, true], "not sticky");
    let a = frame.doc.get_element_by_id("a").unwrap();
    let c = frame.doc.get_element_by_id("c").unwrap();
    frame.doc.element_scroll_to(a, 0.0, 50.0);
    // Chrome 155 (p2): still `top` while the containing block limits the shift.
    frame.doc.element_scroll_to(c, 0.0, 60.0);
    frame.update_frame();
    assert_eq!(hits(&frame, "t1"), [true, false, true, true, false], "stuck to the top");
    assert_eq!(hits(&frame, "t3"), [true, false, true, true, false], "clamped but shifted");
    frame.doc.element_scroll_to(a, 0.0, 0.0);
    frame.update_frame();
    assert_eq!(hits(&frame, "t1"), [false, false, false, false, true], "back in place");
    assert!(!frame.doc.style_dirty);
}

#[test]
fn snapped_queries_follow_the_current_snap_target() {
    let mut frame = frame(r#"<style>body{margin:0}
.snap{overflow:auto;height:100px;width:100px;scroll-snap-type:y mandatory}
.snap > div{height:100px;scroll-snap-align:start;container-type:scroll-state}
.u{color:red}
@container scroll-state(snapped: y){ .u{color:green} }
@container scroll-state(snapped: block){ .u{background-color:blue} }
@container scroll-state(snapped: x){ .u{outline-color:lime} }
@container scroll-state(snapped: both){ .u{border-left-color:lime} }
@container scroll-state(snapped: none){ .u{column-rule-color:lime} }
</style>
<div class=snap id=c><div><span class=u id=u1>x</span></div><div><span class=u id=u2>x</span></div><div><span class=u id=u3>x</span></div></div>
<div style="container-type:scroll-state"><span class=u id=u4>x</span></div>"#);
    // Chrome 155 (p1): the first area is the y/block target; the others are `none`.
    assert_eq!(hits(&frame, "u1"), [true, true, false, false, false]);
    assert_eq!(hits(&frame, "u2"), [false, false, false, false, true]);
    // WPT snapped-none: a container that is not a snap target.
    assert_eq!(hits(&frame, "u4"), [false, false, false, false, true]);
    let c = frame.doc.get_element_by_id("c").unwrap();
    frame.doc.element_scroll_to(c, 0.0, 130.0);
    frame.update_frame();
    assert_eq!(frame.doc.element_scroll_top(c), 100.0);
    assert_eq!(hits(&frame, "u1"), [false, false, false, false, true]);
    assert_eq!(hits(&frame, "u2"), [true, true, false, false, false]);
    assert!(!frame.doc.style_dirty);
}

#[test]
fn snapped_block_and_inline_use_the_targets_writing_mode() {
    // WPT scroll-state-snapped-wm and -both: the root snaps; the targets'
    // own writing modes map `block`/`inline`.
    let mut frame = frame(r#"<style>
:root{scroll-snap-type:both mandatory} body{margin:0}
#f{width:3000px;height:3000px}
#s{margin:200px 0 0 200px;width:100px;height:100px;container-type:scroll-state;scroll-snap-align:start;writing-mode:vertical-lr}
.u{color:red}
@container scroll-state(snapped: inline){ .u{color:green} }
@container scroll-state(snapped: block){ .u{background-color:blue} }
@container scroll-state(snapped: both){ .u{outline-color:lime} }
@container scroll-state(snapped: y){ .u{border-left-color:lime} }
</style><div id=s><span class=u id=u>x</span></div><div id=f></div>"#);
    frame.update_frame();
    assert_eq!((frame.doc.scroll_x, frame.doc.scroll_y), (200.0, 200.0));
    assert_eq!(hits(&frame, "u"), [true, true, true, true, false]);
    assert!(!frame.doc.style_dirty);
}

#[test]
fn scrolled_queries_follow_relative_scrolls_per_axis() {
    // WPT scroll-state-scrolled-programmatic-{absolute,relative}-scrolls and -hv.
    let mut frame = frame(r#"<style>body{margin:0}
#s{width:200px;height:200px;overflow:scroll;container-type:scroll-state}
#f{width:600px;height:600px}
.t{color:red}
@container scroll-state(scrolled: top){ .t{color:green} }
@container scroll-state(scrolled: bottom){ .t{background-color:blue} }
@container scroll-state(scrolled: left){ .t{outline-color:lime} }
@container scroll-state(scrolled: right){ .t{border-left-color:lime} }
@container scroll-state(scrolled: none){ .t{column-rule-color:lime} }
</style><div id=s><div id=f><span class=t id=t>x</span></div></div>"#);
    let s = frame.doc.get_element_by_id("s").unwrap();
    assert_eq!(hits(&frame, "t"), [false, false, false, false, true], "before scrolling");
    frame.doc.element_scroll_to(s, 300.0, 300.0);
    frame.update_frame();
    assert_eq!(hits(&frame, "t"), [false, false, false, false, true], "absolute scrolls do not count");
    frame.doc.element_scroll_to(s, 0.0, 0.0);
    frame.doc.element_scroll_by(s, 0.0, -100.0);
    frame.update_frame();
    assert_eq!(hits(&frame, "t"), [false, false, false, false, true], "a scroll that moves nothing");
    frame.doc.element_scroll_by(s, 0.0, 300.0);
    frame.update_frame();
    assert_eq!(hits(&frame, "t"), [false, true, false, false, false], "down");
    frame.doc.element_scroll_by(s, 300.0, 0.0);
    frame.update_frame();
    assert_eq!(hits(&frame, "t"), [false, true, false, true, false], "right keeps the vertical direction");
    frame.doc.element_scroll_by(s, 0.0, -100.0);
    frame.doc.element_scroll_to(s, 0.0, 0.0);
    frame.update_frame();
    assert_eq!(hits(&frame, "t"), [true, false, false, true, false], "up, then an absolute scroll");
    assert!(!frame.doc.style_dirty);
}

#[test]
fn the_root_element_is_the_viewports_scroll_state_container() {
    // WPT scroll-state-scrollable-root.
    let mut frame = frame(r#"<style>
:root{container-type:scroll-state} body{margin:0}
#t{height:5000px;color:red}
@container scroll-state(scrollable: top){ #t{color:green} }
@container scroll-state(scrollable: bottom){ #t{background-color:blue} }
@container scroll-state(scrolled: bottom){ #t{outline-color:lime} }
</style><div id=t>x</div>"#);
    let viewport = |frame: &crate::frame::EngineFrame| {
        let s = &frame.doc.get_node(frame.doc.get_element_by_id("t").unwrap()).unwrap().style;
        [s.text.color == GREEN, s.background.background_color == BLUE, s.border.outline_color == LIME]
    };
    assert_eq!(viewport(&frame), [false, true, false]);
    frame.doc.viewport_scroll_to(0.0, 100.0, 800.0, 600.0);
    frame.update_frame();
    assert_eq!(viewport(&frame), [true, true, false]);
    frame.doc.viewport_scroll_by_with_options(crate::dom::api::ScrollToOptions {
        left: None, top: Some(10000.0), behavior: crate::dom::api::ScrollBehavior::Instant }, 800.0, 600.0);
    frame.update_frame();
    assert_eq!(viewport(&frame), [true, false, true]);
    assert!(!frame.doc.style_dirty);
}

#[test]
fn a_body_whose_overflow_reaches_the_viewport_is_not_a_scroller() {
    // WPT scroll-state-scrollable-body-002.
    let frame = frame(r#"<style>
body{height:500px;overflow:scroll;container-type:scroll-state;margin:0}
#t{height:5000px}
.t{color:red}
@container scroll-state(scrollable: bottom){ .t{background-color:blue} }
@container scroll-state(scrollable: none){ .t{column-rule-color:lime} }
</style><div id=t><span class=t id=x>x</span></div>"#);
    assert_eq!(hits(&frame, "x"), [false, false, false, false, true]);
}

#[test]
fn container_type_reads_back_through_computed_style() {
    // Chrome 155 (p8).
    let mut doc = crate::html::parse_html(r#"<div id=a style="container: foo bar / size scroll-state"></div>
<div id=b style="container-type:scroll-state"></div><div id=c></div><div id=d style="container-name:x"></div>
<style>#e{container-type:size;container:foo} #f{container:size}</style><div id=e></div><div id=f></div>"#);
    let mut engine = crate::layout::LayoutEngine::new();
    engine.layout(&mut doc, 800.0);
    for (id, expected) in [
        ("a", ["foo bar / size scroll-state", "size scroll-state", "foo bar"]),
        ("b", ["none / scroll-state", "scroll-state", "none"]),
        ("c", ["none", "normal", "none"]),
        ("d", ["x", "normal", "x"]),
        // Chrome 155 (p9): the shorthand resets the type; a bare `size` is a name.
        ("e", ["foo", "normal", "foo"]),
        ("f", ["size", "normal", "size"]),
    ] {
        let node = doc.get_element_by_id(id).unwrap();
        let seen = ["container", "container-type", "container-name"]
            .map(|property| doc.computed_style_property(node, property));
        assert_eq!(seen, expected.map(String::from), "{id}");
    }
}

#[test]
fn snapped_styles_that_resize_their_target_settle_without_a_restyle_loop() {
    // The snapshot comes from the previous finished layout, so a query that
    // grows the snapped card (moving every snap position) converges instead
    // of flipping each frame between base and grown geometry.
    let mut frame = frame(r#"<style>body{margin:0}
#c{overflow-x:auto;overflow-y:hidden;width:200px;height:60px;scroll-snap-type:x mandatory;display:flex;scrollbar-width:none}
.card{flex:none;height:50px;scroll-snap-align:center;container-type:scroll-state}
.g{width:50px;height:10px}
@container scroll-state(snapped: x){ .g{width:150px} }
</style><div id=c><div class=card><div class=g id=g0></div></div><div class=card><div class=g id=g1></div></div>
<div class=card><div class=g id=g2></div></div><div class=card><div class=g id=g3></div></div><div class=card><div class=g id=g4></div></div></div>"#);
    let c = frame.doc.get_element_by_id("c").unwrap();
    let widths = |frame: &crate::frame::EngineFrame| ["g0", "g1", "g2", "g3", "g4"].map(|id|
        frame.doc.get_node(frame.doc.get_element_by_id(id).unwrap()).unwrap().layout.border_rect.w);
    let mut seen = Vec::new();
    for _ in 0..6 {
        frame.update_frame();
        seen.push((frame.doc.element_scroll_left(c), widths(&frame)));
    }
    assert!(!frame.doc.style_dirty, "{seen:?}");
    assert_eq!(seen[3], seen[5], "{seen:?}");
    assert_eq!(seen[4], seen[5], "{seen:?}");
    assert_eq!(seen[5].1.iter().filter(|&&w| w == 150.0).count(), 1, "{seen:?}");
    // A later scroll moves the snapped state to the new target.
    frame.doc.element_scroll_to(c, 175.0, 0.0);
    for _ in 0..4 { frame.update_frame(); }
    assert!(!frame.doc.style_dirty);
    let (left, grown) = (frame.doc.element_scroll_left(c), widths(&frame));
    assert_eq!(grown.iter().filter(|&&w| w == 150.0).count(), 1, "{left} {grown:?}");
    assert_ne!(grown, seen[5].1, "{left} {grown:?}");
}

/// css-anchor-position-2 anchored container queries: `anchored(fallback:
/// …)` answers with the `position-try-fallbacks` option the anchored
/// container is placed with, and follows a change of that choice (WPT
/// css-anchor-position `container-queries/anchored-fallback-color-change`).
/// Only `anchored` containers are selected.
#[test]
fn anchored_queries_follow_the_chosen_fallback() {
    let html = r#"<style>body{margin:0}
        #wrapper{position:relative;height:200px}
        #anchor{position:relative;anchor-name:--a;width:100px;height:100px}
        #anchored{position:absolute;position-anchor:--a;position-area:top;position-try-fallbacks:flip-block;
            width:100px;height:100px;container-type:anchored}
        #plain{position:absolute;position-anchor:--a;position-area:top;position-try-fallbacks:flip-block;
            width:100px;height:100px}
        .t{color:red}
        @container anchored(fallback: none){ .t{color:green} }
        @container anchored(fallback: flip-block){ .t{background-color:blue} }
        @container anchored(fallback){ .t{outline-color:lime} }
        @container not anchored(fallback: --other){ .t{border-left-color:lime} }
        </style><div id=wrapper><div id=anchor></div>
        <div id=anchored><div class=t id=t></div></div>
        <div id=plain><div class=t id=p></div></div></div>"#;
    let mut doc = crate::html::parse_html(html);
    let mut engine = crate::layout::LayoutEngine::new();
    engine.layout(&mut doc, 800.0);
    let style = |doc: &Document, id: &str| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().style.clone();
    // No room above the anchor at the top of the wrapper: flip-block is used.
    let s = style(&doc, "t");
    assert_eq!((s.text.color, s.background.background_color, s.border.outline_color, s.border.border_left_color),
        (RED, BLUE, LIME, LIME), "flip-block in use");
    let anchored = doc.get_node(doc.get_element_by_id("anchored").unwrap()).unwrap();
    assert_eq!(anchored.layout.border_rect.y, 100.0, "placed below the anchor");
    // Not an anchored container: no `anchored()` query selects it.
    let p = style(&doc, "p");
    assert_eq!((p.text.color, p.background.background_color), (RED, Color::TRANSPARENT));
    // Room above the anchor now: the base placement fits.
    let anchor = doc.get_element_by_id("anchor").unwrap();
    doc.set_attribute(anchor, "style", "top:100px");
    engine.layout(&mut doc, 800.0);
    engine.layout(&mut doc, 800.0);
    let s = style(&doc, "t");
    assert_eq!((s.text.color, s.background.background_color), (GREEN, Color::TRANSPARENT), "no fallback in use");
    assert_ne!(s.border.outline_color, LIME, "`fallback` alone is false without a fallback");
}
