//! Horizontal `rtl` scroll origins (cssom-view-1 §6, css-overflow-3 §2.2).
//! A `direction: rtl` scroller's origin is its inline-start (right) edge, so
//! it overflows to the left and `scrollLeft` runs over [-overflow, 0].
//! Expected values are Chrome 154's (probe `rtl1.html`).

use crate::{Document, WebCore};

fn node<'a>(doc: &'a Document, id: &str) -> &'a WebCore {
    crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap()
}

/// scrollWidth, the child's x offset from the scroller's border box, and
/// `scrollLeft` after setting -100, 100 and -10000, scrollTo(-50) and
/// scrollBy(-20).
fn probe(container_style: &str, inner: &str) -> (f32, f32, [f32; 5]) {
    let mut doc = super::harness::parse_and_layout(&format!(r#"<!doctype html><style>
        body{{margin:0}}#c{{width:200px;height:100px;overflow:auto;scrollbar-width:none}}
        </style><div id=c style="{container_style}">{inner}</div>"#), 1280.0);
    let id = doc.get_element_by_id("c").unwrap();
    let offset = node(&doc, "a").layout.border_rect.x - node(&doc, "c").layout.border_rect.x;
    let width = doc.element_scroll_width(id);
    assert_eq!(doc.element_scroll_left(id), 0.0, "the initial position shows the inline start");
    let mut seen = [0.0; 5];
    for (slot, set) in [-100.0, 100.0, -10000.0].into_iter().enumerate() {
        doc.element_scroll_to(id, set, 0.0);
        seen[slot] = doc.element_scroll_left(id);
    }
    doc.element_scroll_to(id, -50.0, 0.0);
    seen[3] = doc.element_scroll_left(id);
    doc.element_scroll_by(id, -20.0, 0.0);
    seen[4] = doc.element_scroll_left(id);
    (width, offset, seen)
}

const WIDE: &str = "<div id=a style='width:500px;height:50px'></div>";

#[test]
fn rtl_scrollers_overflow_left_with_negative_scroll_left() {
    let chrome = [-100.0, 0.0, -300.0, -50.0, -70.0];
    assert_eq!(probe("direction:rtl", WIDE), (500.0, -300.0, chrome));
    // The `dir` attribute maps to `direction`.
    let mut doc = super::harness::parse_and_layout(&format!(r#"<!doctype html><style>
        body{{margin:0}}#c{{width:200px;height:100px;overflow:auto;scrollbar-width:none}}
        </style><div id=c dir=rtl>{WIDE}</div>"#), 1280.0);
    let id = doc.get_element_by_id("c").unwrap();
    doc.element_scroll_to(id, -1000.0, 0.0);
    assert_eq!(doc.element_scroll_left(id), -300.0);
    // A flex container lays its rigid item out from the right as well.
    assert_eq!(probe("direction:rtl;display:flex",
        "<div id=a style='flex:none;width:500px;height:50px'></div>"), (500.0, -300.0, chrome));
    // An ltr scroller keeps [0, overflow].
    assert_eq!(probe("", WIDE), (500.0, 0.0, [0.0, 100.0, 0.0, 0.0, 0.0]));
}

#[test]
fn rtl_scroller_overflow_ignores_content_past_the_right_edge() {
    // Chrome: a box at left:-400 widens the range to [-400, 0]; one at
    // left:400 lies beyond the origin and is unreachable, so scrollWidth is 600.
    let (width, offset, seen) = probe("direction:rtl;position:relative",
        "<div id=a style='position:absolute;left:-400px;width:10px;height:10px'></div>\
         <div style='position:absolute;left:400px;width:10px;height:10px'></div>");
    assert_eq!((width, offset), (600.0, -400.0));
    assert_eq!(seen, [-100.0, 0.0, -400.0, -50.0, -70.0]);
}

#[test]
fn rtl_overflow_reaches_the_scroller_through_visible_rtl_descendants() {
    // The visible wrapper's own extent also runs leftward, so its child's
    // overflow still reaches the scroller.
    let (width, offset, seen) = probe("direction:rtl", &format!("<div>{WIDE}</div>"));
    assert_eq!((width, offset), (500.0, -300.0));
    assert_eq!(seen[2], -300.0);
}

#[test]
fn rtl_nowrap_text_overflows_left() {
    // Chrome: 56 "a"s of the default font overflow a 200px rtl scroller
    // leftward (its line box ends on the right).
    let (width, offset, seen) = probe("direction:rtl",
        "<span id=a style='white-space:nowrap'>aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa</span>");
    assert!(width > 200.0, "{width}");
    assert!((offset - (200.0 - width)).abs() < 1.0, "{offset} {width}");
    assert!((seen[2] - (200.0 - width)).abs() < 1.0, "{seen:?}");
    assert_eq!(seen[1], 0.0);
}

#[test]
fn rtl_wheel_scrolls_into_the_negative_range() {
    let mut doc = super::harness::parse_and_layout(&format!(r#"<!doctype html><style>
        body{{margin:0}}#c{{width:200px;height:100px;overflow:auto;scrollbar-width:none;direction:rtl}}
        </style><div id=c>{WIDE}</div>"#), 1280.0);
    let id = doc.get_element_by_id("c").unwrap();
    // Scrolling toward the right edge is a no-op at the origin.
    doc.process_wheel_event_xy((100.0, 30.0), -80.0, 0.0);
    assert_eq!(doc.element_scroll_left(id), 0.0);
    doc.process_wheel_event_xy((100.0, 30.0), 80.0, 0.0);
    assert_eq!(doc.element_scroll_left(id), -80.0);
    doc.process_wheel_event_xy((100.0, 30.0), 1000.0, 0.0);
    assert_eq!(doc.element_scroll_left(id), -300.0);
}

#[test]
fn rtl_document_ignores_overflow_on_the_unreachable_right_side() {
    let doc = super::harness::parse_and_layout(r#"<!doctype html><html dir=rtl><style>
        body{margin:0}</style><div style="position:absolute;left:0;width:2000px;height:10px"></div></html>"#, 800.0);
    assert_eq!(doc.viewport_scroll_x_range(800.0), (0.0, 0.0));
    assert_eq!(doc.cached_scroll_width(), 800.0);
}

#[test]
fn rtl_viewport_counts_leftward_overflow_through_a_zero_height_body() {
    for (spacer, positioned_height, width) in [("", 10, 2000.0),
        ("<div style='height:1px'></div>", 10, 2000.0), ("", 0, 800.0)]
    {
        let html = format!("<!doctype html><html dir=rtl><style>html{{overflow:auto;scrollbar-width:none}} body{{margin:0}}</style>
            {spacer}<div style='position:absolute;right:0;width:2000px;height:{positioned_height}px'></div></html>");
        let doc = super::harness::parse_and_layout(&html, 800.0);
        assert_eq!(doc.cached_scroll_width(), width, "{spacer} {positioned_height}");
        assert_eq!(doc.viewport_scroll_x_range(800.0), (800.0 - width, 0.0), "{spacer} {positioned_height}");
    }
}

#[test]
fn rtl_scroll_timelines_progress_from_the_scroll_origin() {
    // scroll-animations-1 §2.1; Blink's ScrollTimeline uses the offset's
    // magnitude, so progress grows as `scrollLeft` goes from 0 to -max.
    let html = r#"<!doctype html><style>
body{margin:0} .s{overflow-x:auto;overflow-y:hidden;height:100px;width:200px;direction:rtl}
.c{width:600px;height:50px}
@keyframes h{from{height:0px}to{height:40px}}
.t{animation:h linear both;animation-timeline:scroll(x);width:7px}
</style><div class=s id=s><div class=c><div class=t id=t></div></div></div>"#;
    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(html), 800.0, 600.0);
    frame.update_frame();
    let s = frame.doc.get_element_by_id("s").unwrap();
    let t = frame.doc.get_element_by_id("t").unwrap();
    for (left, height) in [(0.0, 0.0), (-100.0, 10.0), (-200.0, 20.0), (-400.0, 40.0)] {
        frame.doc.element_scroll_to(s, left, 0.0);
        frame.update_frame();
        assert_eq!(frame.doc.element_scroll_left(s), left);
        let h = frame.doc.find_webcore(t).unwrap().layout.border_rect.h;
        assert!((h - height).abs() < 0.05, "scrollLeft {left}: {h}");
    }
}

#[test]
fn rtl_padded_scroller_reaches_its_leftmost_child() {
    // Chrome: 200px content box with 10px padding, child at border x=-290,
    // scrollLeft clamps at -300.
    let (_, offset, seen) = probe("direction:rtl;padding:10px", WIDE);
    assert_eq!(offset, -290.0);
    assert_eq!(seen, [-100.0, 0.0, -300.0, -50.0, -70.0]);
}

#[test]
fn rtl_leftward_overflow_adds_no_phantom_rightward_overflow() {
    // Chrome 154: an rtl block's leftward overflow is unreachable from an
    // ltr scroller or an ltr viewport, so their scrollWidths stay 300/800.
    // (Under `<html dir=rtl>` Chrome's viewport is reversed and reports 2000;
    // ours keeps the left origin, see the cssgaps scroll-origin row.)
    for html in ["", " dir=rtl"] {
        let doc = super::harness::parse_and_layout(&format!(r#"<!doctype html><html{html}><style>
            body{{margin:0}}</style><div dir=rtl style="width:800px"><div style="width:2000px;height:10px"></div></div>
            <div id=c style="width:300px;height:50px;overflow:auto;direction:ltr"><div dir=rtl style="width:300px">
            <div style="width:900px;height:10px"></div></div></div></html>"#), 800.0);
        if html.is_empty() { assert_eq!(doc.cached_scroll_width(), 800.0); }
        let id = doc.get_element_by_id("c").unwrap();
        assert_eq!(doc.element_scroll_width(id), 300.0, "{html}");
    }
}

#[test]
fn rtl_snap_and_scroll_into_view_use_the_negative_range() {
    // Chrome 154 (probe `rtl5.html`): three 200px start-aligned snap items;
    // scrollLeft -150 and -260 both rest on -200. scrollIntoView (inline
    // nearest) of a 50px item just left of the origin scrolls to -50.
    let mut doc = super::harness::parse_and_layout(r#"<!doctype html><style>body{margin:0}
        .s{width:200px;height:50px;overflow:auto;display:flex;scrollbar-width:none;direction:rtl}
        .s>div{flex:none;height:10px}#s>div{width:200px;scroll-snap-align:start}</style>
        <div id=s class=s style="scroll-snap-type:x mandatory"><div></div><div></div><div></div></div>
        <div id=v class=s><div style="width:200px"></div><div id=t style="width:50px"></div>
        <div style="width:300px"></div></div>"#, 800.0);
    let s = doc.get_element_by_id("s").unwrap();
    for set in [-150.0, -260.0] {
        doc.element_scroll_to(s, set, 0.0);
        assert_eq!(doc.element_scroll_left(s), -200.0, "{set}");
    }
    let (v, t) = (doc.get_element_by_id("v").unwrap(), doc.get_element_by_id("t").unwrap());
    doc.scroll_into_view(t);
    assert_eq!(doc.element_scroll_left(v), -50.0);
}

#[test]
fn rtl_textarea_scroll_origin_follows_its_inline_start() {
    let mut doc = super::harness::parse_and_layout(r#"<!doctype html><style>body{margin:0}</style>
        <textarea id=a dir=rtl style="width:100px;height:40px;white-space:pre;overflow:auto">
aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa</textarea>
        <input id=single dir=rtl style="width:20px" value="">"#, 800.0);
    let a = doc.get_element_by_id("a").unwrap();
    assert!(doc.find_webcore(a).unwrap().scroll_origin_reversed().0);
    doc.element_scroll_to(a, -30.0, 0.0);
    assert_eq!(doc.element_scroll_left(a), -30.0);
    doc.element_scroll_to(a, 30.0, 0.0);
    assert_eq!(doc.element_scroll_left(a), 0.0);

    let single = doc.get_element_by_id("single").unwrap();
    assert!(!doc.find_webcore(single).unwrap().scroll_origin_reversed().0);
    doc.element_scroll_to(single, -30.0, 0.0);
    assert_eq!(doc.element_scroll_left(single), 0.0);
}

#[test]
fn rtl_snap_start_aligns_the_right_edges() {
    // Chrome 154 (`snap2.html`): four 120px start-aligned items in a 200px
    // rtl scroller; `start` is the inline-start (right) edge, so -130 → -120,
    // -50 → 0 and -230 → -240 (left-edge alignment would give -160/-40/-280).
    let mut doc = super::harness::parse_and_layout(r#"<!doctype html><style>body{margin:0}
        #s{width:200px;height:50px;overflow:auto;display:flex;scrollbar-width:none;direction:rtl;
        scroll-snap-type:x mandatory}#s>div{flex:none;width:120px;height:10px;scroll-snap-align:start}</style>
        <div id=s><div></div><div></div><div></div><div></div></div>"#, 800.0);
    let s = doc.get_element_by_id("s").unwrap();
    for (set, chrome) in [(-130.0, -120.0), (-50.0, 0.0), (-230.0, -240.0)] {
        doc.element_scroll_to(s, set, 0.0);
        assert_eq!(doc.element_scroll_left(s), chrome, "{set}");
    }
}

/// scroll-animations-1 §3: a `view()` timeline on a reversed axis mirrors
/// the subject, so `cover` 0% is where the subject's start (right) edge
/// meets the port's end (left) edge. Expected values follow the spec and
/// WPT `block-view-timeline-current-time-vertical-rl.tentative.html`
/// (0% at scrollLeft -600, 50% at -800, 100% at -1000). Chrome 155 starts
/// the rtl/vertical-rl range one subject size late (probe `scroll2/p5.html`).
#[test]
fn view_timelines_on_reversed_axes_progress_from_the_scroll_origin() {
    let html = r#"<!doctype html><style>
body{margin:0}
@keyframes h{from{height:0px}to{height:400px}}
#v{writing-mode:vertical-rl;overflow-x:scroll;height:200px;width:200px;scrollbar-width:none}
#v .sp{width:800px} #v .t{width:200px;height:100px;animation:h linear both;animation-timeline:view(block)}
#r{direction:rtl;overflow-x:auto;overflow-y:hidden;width:100px;height:450px;display:flex;scrollbar-width:none}
#r>div{flex:none;width:50px;height:20px;align-self:flex-start}
#r .t{animation:h linear both;animation-timeline:view(x)}
</style>
<div id=v><div class=sp></div><div class=t id=vt></div><div class=sp></div></div>
<div id=r><div></div><div></div><div></div><div class=t id=rt></div><div></div><div></div><div></div><div></div></div>"#;
    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(html), 800.0, 600.0);
    frame.update_frame();
    let mut check = |scroller: &str, subject: &str, cases: &[(f32, f32)]| {
        let s = frame.doc.get_element_by_id(scroller).unwrap();
        let t = frame.doc.get_element_by_id(subject).unwrap();
        for &(left, height) in cases {
            frame.doc.element_scroll_to(s, left, 0.0);
            frame.update_frame();
            assert_eq!(frame.doc.element_scroll_left(s), left, "{scroller}");
            let node = frame.doc.find_webcore(t).unwrap();
            let h = node.layout.border_rect.h;
            assert!((h - height).abs() < 0.2, "{scroller} scrollLeft {left}: {h}, want {height}");
        }
    };
    check("v", "vt", &[(0.0, 0.0), (-600.0, 0.0), (-700.0, 100.0), (-800.0, 200.0), (-1000.0, 400.0), (-1600.0, 400.0)]);
    // The subject spans [-100, -50] of the rtl port: cover is offsets -50 to -200.
    check("r", "rt", &[(0.0, 0.0), (-50.0, 0.0), (-100.0, 133.3), (-150.0, 266.7), (-200.0, 400.0), (-300.0, 400.0)]);
}
