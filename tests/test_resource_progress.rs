use std::sync::mpsc;
use webcore::css::Stylesheet;
use webcore::frame::EngineFrame;
use webcore::types::{DocumentStylesheet, PendingStylesheetResult};

#[test]
fn ready_stylesheet_burst_yields_and_eventually_applies_the_tail() {
    let mut frame = EngineFrame::empty(320.0, 240.0);
    frame.load_html_with_base("<p id=ready>Ready</p>", "https://example.test/");
    frame.update_frame();
    let first_slot = frame.doc.document_stylesheets.len();
    let (tx, rx) = mpsc::channel();
    for index in 0..24 {
        let url = format!("https://example.test/ready-{index}.css");
        frame.doc.document_stylesheets.push(DocumentStylesheet::Linked {
            href: url.clone(), media: String::new(),
        });
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(&format!("#ready{{color:rgb({},34,51)}}", index * 8 + 1));
        tx.send(PendingStylesheetResult::fragment(first_slot + index, url, sheet, String::new())).unwrap();
    }
    frame.doc.pending_stylesheets = Some(rx);
    frame.update_frame();
    let installed = frame.doc.loaded_stylesheet_slots.len();
    assert!(installed > 0 && installed <= 8, "one frame must yield before draining the burst: {installed}");
    assert!(frame.doc.pending_stylesheets.is_some());
    drop(tx);
    for _ in 0..100 {
        frame.update_frame();
        if frame.doc.pending_stylesheets.is_none() { break; }
    }
    assert!(frame.doc.pending_stylesheets.is_none(), "queued tail must finish without new input");
    assert_eq!(frame.doc.loaded_stylesheet_slots.len(), 24);
    let ready = frame.doc.get_node(frame.doc.get_element_by_id("ready").unwrap()).unwrap();
    assert_eq!(ready.style.text.color, webcore::Color::rgb(185, 34, 51));
}
