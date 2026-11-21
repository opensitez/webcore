use crate::{Document, frame::EngineFrame};

const EMBEDDED_DOCUMENT: &str = "<!doctype html><html><head></head><body>\
    <main id=main><div id=columns><section id=left><div id=embed>\
    <html><head><style>#after{color:red}</style></head><body>\
    <video id=clip></video></body></html></div><article id=after>After</article>\
    </section><aside id=right>Right</aside></div><section id=below>Below</section>\
    </main><footer id=footer>Footer</footer></body></html>";

fn verify(doc: &Document) {
    for selector in ["body > #main", "#main > #columns", "#columns > #left",
        "#left > #embed", "#embed > #clip", "#left > #after",
        "#columns > #right", "#main > #below", "body > #footer"] {
        assert_eq!(doc.query_selector_all(selector).len(), 1, "{selector}");
    }
    assert_eq!(doc.query_selector_all("html").len(), 1);
    assert_eq!(doc.query_selector_all("head").len(), 1);
    assert_eq!(doc.query_selector_all("body").len(), 1);
}

#[test]
fn document_end_tags_inside_embed_keep_static_ancestor_ownership() {
    verify(&crate::parse_html(EMBEDDED_DOCUMENT));
}

#[test]
fn document_end_tags_inside_embed_keep_streamed_ancestor_ownership_at_every_split() {
    for split in 0..=EMBEDDED_DOCUMENT.len() {
        let mut frame = EngineFrame::empty(320.0, 200.0);
        frame.start_streaming("https://document-end.test/");
        frame.feed_html_chunk(&EMBEDDED_DOCUMENT.as_bytes()[..split]);
        frame.feed_html_chunk(&EMBEDDED_DOCUMENT.as_bytes()[split..]);
        frame.finish_loading();
        verify(&frame.doc);
    }
}

#[test]
fn document_end_tags_do_not_pop_unclosed_body_descendants() {
    let html = "<!doctype html><body><main id=main><div id=open>\
        </body></html><p id=after>After</p></div><aside id=right>Right</aside></main>";
    let static_doc = crate::parse_html(html);
    let mut frame = EngineFrame::empty(320.0, 200.0);
    frame.start_streaming("https://document-end.test/");
    for chunk in html.as_bytes().chunks(7) { frame.feed_html_chunk(chunk); }
    frame.finish_loading();
    for doc in [&static_doc, &frame.doc] {
        assert_eq!(doc.query_selector_all("#main > #open > #after").len(), 1);
        assert_eq!(doc.query_selector_all("#main > #right").len(), 1);
    }
}
