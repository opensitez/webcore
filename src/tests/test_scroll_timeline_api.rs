//! scroll-animations-1 §2.2 `ScrollTimeline` and §3.3 `ViewTimeline` host
//! objects (`types/animation_timeline.rs`), after the local WPT
//! `scroll-animations/view-timelines/block-view-timeline-current-time.tentative.html`
//! and `scroll-timelines/current-time-*`.

use super::harness::parse_and_layout;
use crate::types::{ScrollTimeline, TimelineAxis, ViewTimeline};

const VIEW: &str = "<style>#container{border:10px solid lightgray;overflow-y:scroll;height:200px;width:200px}\
    .spacer{height:800px}#target{height:200px;width:100px}</style>\
    <div id=container><div class=spacer></div><div id=target></div><div class=spacer></div></div>";

#[test]
fn view_timeline_current_time_and_offsets_follow_the_cover_range() {
    let mut doc = parse_and_layout(VIEW, 800.0);
    let container = doc.get_element_by_id("container").unwrap();
    let target = doc.get_element_by_id("target").unwrap();
    let timeline = ViewTimeline::new(target);
    assert_eq!(timeline.source(&doc), Some(container));
    // A scroller without overflow is still the source of an inactive timeline.
    let mut short = parse_and_layout("<div id=s style='overflow:auto;height:200px'><div id=t>x</div></div>", 800.0);
    let (s, t) = (short.get_element_by_id("s").unwrap(), short.get_element_by_id("t").unwrap());
    assert_eq!(ViewTimeline::new(t).source(&short), Some(s));
    assert_eq!(ViewTimeline::new(t).current_time(&short), None);
    short.scroll_y = 0.0;
    let (start, end) = timeline.offsets(&doc).unwrap();
    assert!((start - 600.0).abs() < 0.01 && (end - 1000.0).abs() < 0.01, "{start} {end}");
    for (top, percent) in [(0.0, -150.0), (600.0, 0.0), (800.0, 50.0), (1000.0, 100.0), (1600.0, 250.0)] {
        doc.element_scroll_to(container, 0.0, top);
        let time = timeline.current_time(&doc).unwrap();
        assert!((time - percent).abs() < 0.01, "scrollTop {top}: {time}%");
    }
}

#[test]
fn scroll_timeline_current_time_is_the_scroll_progress_or_null() {
    let mut doc = parse_and_layout("<style>body{margin:0}#s{overflow:auto;width:200px;height:200px}\
        #c{height:1000px;width:600px}#n{width:50px;height:50px}</style>\
        <div id=s><div id=c></div></div><div id=n></div><div style='height:3000px'></div>", 800.0);
    let s = doc.get_element_by_id("s").unwrap();
    let n = doc.get_element_by_id("n").unwrap();
    doc.element_scroll_to(s, 100.0, 400.0);
    let block = ScrollTimeline { source: Some(s), axis: TimelineAxis::Block };
    let inline = ScrollTimeline { source: Some(s), axis: TimelineAxis::Inline };
    let block_time = block.current_time(&doc).unwrap();
    let inline_time = inline.current_time(&doc).unwrap();
    let node = doc.get_node(s).unwrap();
    let max_y = node.layout.scroll_height - node.layout.padding_rect.h;
    let max_x = node.layout.scroll_width - node.layout.padding_rect.w;
    assert!((block_time - 400.0 / max_y * 100.0).abs() < 0.01, "{block_time}");
    assert!((inline_time - 100.0 / max_x * 100.0).abs() < 0.01, "{inline_time}");
    assert_eq!(ScrollTimeline { source: None, axis: TimelineAxis::Block }.current_time(&doc), None,
        "a null source is inactive");
    assert_eq!(ScrollTimeline { source: Some(n), axis: TimelineAxis::Block }.current_time(&doc), None,
        "a box that is not a scroll container is inactive");
    // The default source is the document's scrolling element (the viewport).
    let root = ScrollTimeline::new(&doc);
    assert_eq!(root.current_time(&doc), Some(0.0));
    doc.scroll_y = 100.0;
    assert!(root.current_time(&doc).unwrap() > 0.0);
}

#[test]
fn viewport_timelines_use_the_signed_horizontal_scroll_range() {
    for (style, edge, sign, logical_axis) in [
        ("", "left", 1.0, TimelineAxis::Inline),
        ("direction:rtl", "right", -1.0, TimelineAxis::Inline),
        ("writing-mode:vertical-rl", "right", -1.0, TimelineAxis::Block),
    ] {
        let html = format!("<!doctype html><html style='{style}'><style>
            html{{overflow-x:auto;overflow-y:hidden;scrollbar-width:none}} body{{margin:0}}
            #strip{{position:relative;width:1000px;height:150px}}
            #target{{position:absolute;top:0;{edge}:400px;width:100px;height:50px}}
            </style><div id=strip><div id=target></div></div></html>");
        let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&html), 200.0, 200.0);
        frame.update_frame();
        let owner = frame.doc.root.node_id;
        let subject = frame.doc.get_element_by_id("target").unwrap();
        let expected_range = if sign < 0.0 { (-800.0, 0.0) } else { (0.0, 800.0) };
        assert_eq!(frame.doc.viewport_scroll_x_range(200.0), expected_range, "{style}");
        for axis in [TimelineAxis::X, logical_axis] {
            let scroll = ScrollTimeline { source: Some(owner), axis };
            let view = ViewTimeline { subject, axis, inset: [None, None] };
            assert_eq!(view.source(&frame.doc), Some(owner), "{style} {axis:?}");
            assert_eq!(view.offsets(&frame.doc), Some((200.0, 500.0)), "{style} {axis:?}");
            for distance in [0.0, 200.0, 350.0, 500.0, 800.0] {
                frame.scroll_to(sign * distance, 0.0);
                assert_eq!(frame.doc.scroll_x, sign * distance, "{style} {axis:?}");
                let scroll_time = scroll.current_time(&frame.doc).unwrap();
                let view_time = view.current_time(&frame.doc).unwrap();
                assert!((scroll_time - distance / 8.0).abs() < 0.01,
                    "{style} {axis:?} {distance}: scroll percentage {scroll_time}");
                assert!((view_time - (distance - 200.0) / 3.0).abs() < 0.01,
                    "{style} {axis:?} {distance}: view percentage {view_time}");
            }
        }
    }
}
