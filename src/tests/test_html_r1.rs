//! HTML compliance lane r1: parser line feeds, embedded content sizing,
//! media element tasks.

fn element_text(html: &str, id: &str) -> String {
    let doc = crate::html::parse_html(html);
    let node = doc.get_element_by_id(id).expect("element");
    doc.text_content(node)
}

/// HTML §13.2.6.4.7: the buffered parser ignores the line feed right after a
/// `pre`, `listing` or `textarea` start tag; a CR LF or lone CR is that LF
/// once preprocessed (§13.2.3.5).
#[test]
fn buffered_parser_drops_crlf_after_pre_listing_and_textarea() {
    for tag in ["pre", "listing", "textarea"] {
        for newline in ["\n", "\r\n", "\r"] {
            assert_eq!(element_text(&format!("<{tag} id=t>{newline}ab</{tag}>"), "t"), "ab", "{tag} {newline:?}");
        }
        assert_eq!(element_text(&format!("<{tag} id=t>\n\nab</{tag}>"), "t"), "\nab", "{tag}");
    }
}

fn border_size(doc: &crate::types::Document, id: &str) -> (f32, f32) {
    let node = doc.get_node(doc.get_element_by_id(id).expect(id)).expect(id);
    (node.layout.border_rect.w, node.layout.border_rect.h)
}

/// HTML §15.4.1: `embed` is a replaced element; with nothing loaded it has
/// no natural size, so its `width`/`height` attributes (presentational
/// hints, §15.4.3) size it, else the CSS 2 §10.3.2/§10.6.2 300x150. Chrome
/// 157 agrees (200x100, 300x150, 120x60 for a type-only embed).
#[test]
fn empty_embed_is_a_replaced_box_sized_by_its_attributes() {
    let doc = crate::tests::harness::parse_and_layout("<body style='margin:0'>\
        <embed id=sized src='missing.swf' width=200 height=100>\
        <embed id=plain src='missing.swf'>\
        <embed id=typed type='application/x-foo' width=120 height=60>\
        <embed id=wide src='missing.swf' style='width:600px'>\
        <iframe id=frame style='border:0'></iframe>", 1000.0);
    assert_eq!(border_size(&doc, "sized"), (200.0, 100.0));
    assert_eq!(border_size(&doc, "plain"), (300.0, 150.0));
    assert_eq!(border_size(&doc, "typed"), (120.0, 60.0));
    // No natural ratio: a given width leaves the default height.
    assert_eq!(border_size(&doc, "wide"), (600.0, 150.0));
    assert_eq!(border_size(&doc, "frame"), (300.0, 150.0), "iframe unchanged");
    let embed = doc.get_node(doc.get_element_by_id("sized").unwrap()).unwrap();
    assert_eq!(embed.style.box_.width, crate::types::CssLength::Px(200.0), "the hint is the computed width");
}

/// HTML §4.8.6: an embed with neither `src` nor `type` represents nothing:
/// no box and no paint, whatever its size properties (WPT
/// `embed-represent-nothing-01`; Chrome 157: 0x0).
#[test]
fn embed_without_src_or_type_paints_no_box() {
    let mut renderer = crate::renderer::Renderer::new();
    let mut doc = renderer.load_html("<body style='margin:0;background:white'>\
        <embed id=e width=100 height=100 style='background:red;width:100px;height:100px'>", 300.0);
    let mut pixmap = tiny_skia::Pixmap::new(300, 300).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    let red = (0..300).flat_map(|y| (0..300).map(move |x| (x, y)))
        .filter(|&(x, y)| { let p = pixmap.pixel(x, y).unwrap().demultiply(); p.red() > 200 && p.green() < 60 })
        .count();
    assert_eq!(red, 0, "no red box");
    assert_eq!(border_size(&doc, "e").0, 0.0);
}

/// HTML §4.8.7/§15.4.1: an `<object>` whose data does not load shows its
/// fallback as an ordinary element (Chrome 157 agrees after the load fails).
/// The width/height hints are still its computed size. Chrome differs for
/// an object with no data at all and no children (a 300x150 replaced box);
/// the spec makes that fallback too, so it is an empty inline here.
#[test]
fn object_without_a_loaded_resource_shows_its_fallback() {
    let doc = crate::tests::harness::parse_and_layout("<body style='margin:0'>\
        <object id=failed data='missing.swf' width=200 height=100><span id=fb>fallback</span></object>\
        <object id=empty width=200 height=100></object>", 1000.0);
    let object = doc.get_node(doc.get_element_by_id("failed").unwrap()).unwrap();
    assert!(!object.is_atomic_inline_replaced());
    assert_eq!(object.style.box_.width, crate::types::CssLength::Px(200.0));
    assert!(border_size(&doc, "fb").0 > 0.0, "fallback content is laid out");
    assert_eq!(border_size(&doc, "empty").0, 0.0);
}

fn record_events(doc: &mut crate::types::Document, id: u32, events: &[&str]) -> std::sync::Arc<std::sync::Mutex<Vec<String>>> {
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    for event_type in events {
        let seen = seen.clone();
        doc.add_event_listener(id, event_type, Box::new(move |event, _: &mut crate::Document| {
            seen.lock().unwrap().push(event.event_type.clone());
        }), Default::default());
    }
    seen
}

/// HTML §4.8.11: autoplay's events are queued media element tasks, so a
/// listener a script adds after `<video autoplay>` is parsed still gets
/// `play` and `playing`, on the event loop's next turn.
#[test]
fn autoplay_events_reach_listeners_added_after_parse() {
    let mut doc = crate::html::parse_html("<video id=v autoplay muted src='test:synthetic'></video>");
    let video = doc.get_element_by_id("v").unwrap();
    assert_eq!(doc.media_paused(video), Some(false), "playback state changes at once");
    let seen = record_events(&mut doc, video, &["loadstart", "play", "playing"]);
    assert!(seen.lock().unwrap().is_empty(), "nothing dispatched during parse");
    assert!(doc.has_pending_tasks());
    doc.run_queued_tasks();
    assert_eq!(*seen.lock().unwrap(), ["loadstart", "play", "playing"]);
    assert!(!doc.has_pending_tasks());
}

/// One FIFO for the media element task source: a synchronous `pause()`
/// after the queued autoplay keeps play before pause, and a frame update
/// (the event loop turn) runs the tasks.
#[test]
fn media_tasks_keep_their_order_and_run_on_the_next_frame() {
    let doc = crate::html::parse_html("<video id=v autoplay muted src='test:synthetic'></video>");
    let mut frame = crate::frame::EngineFrame::new(doc, 320.0, 240.0);
    let video = frame.doc.get_element_by_id("v").unwrap();
    let seen = record_events(&mut frame.doc, video, &["play", "pause"]);
    frame.doc.media_pause(video);
    assert!(seen.lock().unwrap().is_empty());
    frame.update_frame();
    assert_eq!(*seen.lock().unwrap(), ["play", "pause"]);
}

/// HTML §4.8.7/§4.8.6: an `<object data>` or `<embed src>` naming an HTML
/// document shows it in a content navigable: a replaced box, 300x150 by
/// default, fallback children not rendered. Until the load resolves the
/// object is that box; only a failed load (`resource_load_failed`) brings
/// the fallback back. Images and unknown types are not documents.
#[test]
fn object_and_embed_naming_html_get_a_nested_document_box() {
    let doc = crate::tests::harness::parse_and_layout("<body style='margin:0'>\
        <object id=o data='page.html'><span id=fb>fallback</span></object>\
        <object id=typed data='page' type='text/html' width=120 height=60></object>\
        <embed id=e src='data:text/html,<p>x</p>'>\
        <object id=img data='a.png'></object><object id=swf data='a.swf'></object>", 1000.0);
    let node = |id: &str| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap();
    assert!(node("o").shows_nested_document() && node("o").suppresses_rendered_children());
    assert_eq!(border_size(&doc, "o"), (300.0, 150.0));
    assert_eq!(border_size(&doc, "typed"), (120.0, 60.0));
    assert!(node("e").shows_nested_document());
    assert_eq!(border_size(&doc, "e"), (300.0, 150.0));
    assert!(node("img").nested_document_source().is_none() && node("swf").nested_document_source().is_none());
}

/// HTML §13.2.3.5: the buffered parser turns CR LF and lone CR into LF, in
/// text and attribute values.
#[test]
fn buffered_parser_normalizes_newlines() {
    let doc = crate::html::parse_html("<div id=t title='a\r\nb'>x\r\ny\rz</div>");
    let id = doc.get_element_by_id("t").unwrap();
    assert_eq!(doc.text_content(id), "x\ny\nz");
    assert_eq!(doc.get_attribute(id, "title").as_deref(), Some("a\nb"));
}

/// HTML §13.2.6.4.7 content models in the buffered parser: RAWTEXT for
/// `xmp`/`iframe`/`noembed`/`noframes`, RCDATA (references decoded) for
/// `textarea`/`title`, PLAINTEXT to the end of the input.
#[test]
fn buffered_parser_content_models() {
    for tag in ["xmp", "iframe", "noembed", "noframes"] {
        let doc = crate::html::parse_html(&format!("<body><{tag} id=t><b>x</b>&amp;</{tag}><i id=after>a</i>"));
        let id = doc.get_element_by_id("t").unwrap();
        assert_eq!(doc.text_content(id), "<b>x</b>&amp;", "{tag}");
        assert!(doc.query_selector("b").is_none(), "{tag}: no markup inside");
        assert!(doc.get_element_by_id("after").is_some(), "{tag}: parsing resumes");
    }
    let doc = crate::html::parse_html("<textarea id=t><b>x</b> &amp; y</textarea><title>A &amp; B</title>");
    assert_eq!(doc.text_content(doc.get_element_by_id("t").unwrap()), "<b>x</b> & y");
    assert_eq!(doc.title(), "A & B");
    let doc = crate::html::parse_html("<body><plaintext id=p><b>x</plaintext>&amp;");
    assert_eq!(doc.text_content(doc.get_element_by_id("p").unwrap()), "<b>x</plaintext>&amp;");
    assert!(doc.query_selector("b").is_none());
}

/// HTML §4.8.5: an iframe's content (RAWTEXT) never renders.
#[test]
fn iframe_content_is_not_rendered() {
    let doc = crate::tests::harness::parse_and_layout("<body style='margin:0'><iframe id=f>fallback text</iframe>", 800.0);
    let frame = doc.get_node(doc.get_element_by_id("f").unwrap()).unwrap();
    assert!(frame.rendered_children().is_empty());
}
