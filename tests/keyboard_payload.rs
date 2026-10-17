use std::sync::{Arc, Mutex};

use webcore::browser::BrowserDocument;
use webcore::dom::events::{DomEvent, ListenerOptions};
use webcore::{BrowserView, PageLoadOptions};

#[test]
fn complete_keyboard_payload_bubbles_once_and_edits_once() {
    let mut doc = webcore::parse_html("<body id='body'><input id='entry' value=''></body>");
    let entry = doc.get_element_by_id("entry").unwrap();
    let body = doc.get_element_by_id("body").unwrap();
    let observed = Arc::new(Mutex::new(Vec::new()));
    let bubbled = Arc::new(Mutex::new(0));
    for kind in ["keydown", "keypress", "keyup"] {
        let events = observed.clone();
        doc.add_event_listener(entry, kind, Box::new(move |event, _| {
            events.lock().unwrap().push((event.event_type.clone(), event.key.clone(),
                event.code().to_owned(), event.location(), event.repeat(),
                event.ctrl_key, event.shift_key));
        }), ListenerOptions::default());
        let calls = bubbled.clone();
        doc.add_event_listener(body, kind, Box::new(move |_, _| {
            *calls.lock().unwrap() += 1;
        }), ListenerOptions::default());
    }
    let handle = BrowserDocument::new(doc);
    let mut view = BrowserView::new(320.0, 200.0, PageLoadOptions::default());
    view.attach_document(handle.clone());
    handle.write().focus(entry);
    let expected = [
        ("keydown", "Control", "ControlLeft", 1, false, true, false),
        ("keyup", "Control", "ControlLeft", 1, false, false, false),
        ("keydown", "Shift", "ShiftRight", 2, false, false, true),
        ("keydown", "A", "KeyQ", 0, true, false, true),
        ("keypress", "A", "KeyQ", 0, true, false, true),
        ("keyup", "A", "KeyQ", 0, false, false, true),
        ("keyup", "Shift", "ShiftRight", 2, false, false, false),
    ];
    for (kind, key, code, location, repeat, ctrl, shift) in expected {
        let mut event = DomEvent::new(kind, 0);
        event.key = key.into();
        event.key_code = match key { "Control" => 17, "Shift" => 16, _ => 81 };
        event.char_code = (key == "A").then_some('A');
        event.set_code(code);
        event.set_location(location);
        event.set_repeat(repeat);
        event.ctrl_key = ctrl;
        event.shift_key = shift;
        view.handle_keyboard_event(event);
    }
    let expected: Vec<_> = expected.into_iter().map(|(kind, key, code, location, repeat, ctrl, shift)|
        (kind.to_owned(), key.to_owned(), code.to_owned(), location, repeat, ctrl, shift)).collect();
    assert_eq!(*observed.lock().unwrap(), expected);
    assert_eq!(*bubbled.lock().unwrap(), expected.len());
    assert_eq!(webcore::types::input_value(handle.read().get_node(entry).unwrap()), "A");
}

#[test]
fn canceled_keyboard_event_does_not_apply_tab_default() {
    let mut doc = webcore::parse_html("<body><input id='first'><input id='second'></body>");
    let first = doc.get_element_by_id("first").unwrap();
    let calls = Arc::new(Mutex::new(0));
    let observed = calls.clone();
    doc.add_event_listener(first, "keydown", Box::new(move |event, _| {
        *observed.lock().unwrap() += 1;
        event.prevent_default();
    }), ListenerOptions::default());
    let handle = BrowserDocument::new(doc);
    let mut view = BrowserView::new(320.0, 200.0, PageLoadOptions::default());
    view.attach_document(handle.clone());
    handle.write().focus(first);
    let mut event = DomEvent::new("keydown", 0);
    event.key = "Tab".into();
    event.key_code = 9;
    event.set_code("Tab");
    view.handle_keyboard_event(event);
    assert_eq!(*calls.lock().unwrap(), 1);
    assert_eq!(handle.read().focused_box, first);
}
