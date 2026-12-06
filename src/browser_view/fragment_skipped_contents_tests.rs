//! Fragment navigation into skipped `content-visibility: auto` contents
//! (css-contain-2 §4.1): the target's skipped ancestors become relevant,
//! lay out, and the document then scrolls to the target, as
//! `scrollIntoView()` does.

use super::*;

const BASE: &str = "https://fragment-skipped.test/";

#[test]
fn fragment_navigation_reaches_a_target_inside_skipped_auto_contents() {
    let mut view = BrowserView::new(320.0, 240.0, PageLoadOptions::default());
    view.renderer = Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false),
    );
    view.stream_frame = Some(EngineFrame::empty(320.0, 240.0));
    view.stream_frame.as_mut().unwrap().start_streaming(BASE);
    view.feed_streaming_chunk(BASE, "<!doctype html><style>body{margin:0}\
        .cv{content-visibility:auto;contain-intrinsic-size:auto 100px}</style>\
        <div style='height:2000px'></div>\
        <div class=cv id=box><div style='height:300px'></div><div id=t style='height:20px'></div></div>\
        <div style='height:2000px'></div>");
    view.stream_frame.as_mut().unwrap().finish_loading();
    view.url = BASE.to_string();
    assert!(view.update_streamed_frame_before_paint());
    let mut pixels = Pixmap::new(320, 240).unwrap();
    view.paint_into(&mut pixels, 0, 0, 1.0);
    {
        let doc = &view.stream_frame.as_ref().unwrap().doc;
        let boxed = doc.get_element_by_id("box").unwrap();
        assert!(doc.find_webcore(boxed).unwrap().skips_contents(), "the offscreen box starts skipped");
    }
    view.navigate(format!("{BASE}#t"));
    for _ in 0..4 {
        view.update_streamed_frame_before_paint();
        view.paint_into(&mut pixels, 0, 0, 1.0);
    }
    let doc = &view.stream_frame.as_ref().unwrap().doc;
    let t = doc.get_element_by_id("t").unwrap();
    let top = doc.find_webcore(t).unwrap().layout.border_rect.y;
    assert_eq!(top, 2300.0, "the target is laid out inside its now-relevant ancestor");
    assert_eq!(doc.scroll_y, 2300.0, "the document scrolled to the target");
}
