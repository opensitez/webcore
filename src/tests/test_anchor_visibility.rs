//! css-anchor-position-1 §6 `position-visibility` hides boxes at used time.

/// A descendant restyled while its box is hidden inherits the box's cascaded
/// `visibility`, so it shows again with the box.
#[test]
fn descendants_restyled_while_hidden_keep_the_cascaded_visibility() {
    let html = r#"<!doctype html><style>body{margin:0} .cb{position:relative;width:400px;height:300px}
.sc{overflow:auto;width:200px;height:100px}
.t{position:absolute;width:20px;height:20px;position-anchor:--s;position-area:bottom right}</style>
<div class=cb><div class=sc id=sc><div style="height:60px"></div>
<div style="anchor-name:--s;width:50px;height:20px"></div><div style="height:400px"></div></div>
<div class=t id=t><div id=c style="width:5px;height:5px"></div></div></div>"#;
    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(html), 800.0, 600.0);
    frame.update_frame();
    let id = |frame: &crate::frame::EngineFrame, name: &str| frame.doc.get_element_by_id(name).unwrap();
    let visible = |frame: &crate::frame::EngineFrame, name: &str| {
        frame.doc.find_webcore(id(frame, name)).unwrap().style.text.visibility
    };
    assert!(visible(&frame, "t") && visible(&frame, "c"));
    let scroller = id(&frame, "sc");
    frame.doc.element_scroll_to(scroller, 0.0, 200.0);
    frame.update_frame();
    assert!(!visible(&frame, "t"), "the anchor is scrolled away");
    let child = id(&frame, "c");
    frame.doc.set_attribute(child, "style", "width:6px;height:6px");
    frame.update_frame();
    assert!(visible(&frame, "c"), "restyled child inherits the cascaded visibility");
    let c = id(&frame, "c");
    assert_eq!(frame.doc.computed_style_property(c, "visibility"), "visible");
    frame.doc.element_scroll_to(scroller, 0.0, 0.0);
    frame.update_frame();
    assert!(visible(&frame, "t") && visible(&frame, "c"));
}
