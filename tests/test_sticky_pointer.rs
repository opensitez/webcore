use std::sync::{Arc, Mutex};

use webcore::dom::HtmlEventType;
use webcore::{LayoutEngine, parse_html};

#[test]
fn scrolled_sticky_header_absolute_link_stays_hoverable_and_clickable() {
    let mut doc = parse_html(
        "<style>body{margin:0}header{position:sticky;top:0;height:48px;z-index:10}a{position:absolute;left:20px;top:8px;width:120px;height:24px;display:block}.space{height:1800px}</style><header><a id=link href='/sticky'>News</a></header><div class=space></div>",
    );
    let mut engine = LayoutEngine::new();
    engine.viewport_h = 200.0;
    engine.layout(&mut doc, 400.0);
    let link = doc.get_element_by_id("link").unwrap();
    let navigations = Arc::new(Mutex::new(Vec::new()));
    let recorded = navigations.clone();
    doc.on_navigate = Some(Box::new(move |url| {
        recorded.lock().unwrap().push(url.to_owned());
        true
    }));
    for (index, scroll) in [0.0, 200.0, 600.0, 0.0].into_iter().enumerate() {
        doc.scroll_y = scroll;
        assert_eq!(doc.element_from_point(50.0, 20.0), Some(link), "scroll={scroll}");
        let point = (50.0, 20.0 + scroll);
        doc.process_mouse_event(HtmlEventType::MouseMove, point, 0);
        assert_eq!(doc.query_selector_all("#link:hover"), vec![link]);
        doc.process_mouse_event(HtmlEventType::MouseDown, point, 0);
        doc.process_mouse_event(HtmlEventType::MouseUp, point, 0);
        assert_eq!(navigations.lock().unwrap().len(), index + 1, "scroll={scroll}");
    }
}

#[test]
fn fixed_link_stays_in_viewport_while_plain_absolute_link_scrolls() {
    let mut doc = parse_html(
        "<style>body{margin:0}a{display:block;width:100px;height:24px;z-index:10}#fixed{position:fixed;left:20px;top:8px}#absolute{position:absolute;left:140px;top:8px}.space{height:1800px}</style><a id=fixed href='/fixed'>Fixed</a><a id=absolute href='/absolute'>Absolute</a><div class=space></div>",
    );
    let mut engine = LayoutEngine::new();
    engine.viewport_h = 200.0;
    engine.layout(&mut doc, 400.0);
    let fixed = doc.get_element_by_id("fixed").unwrap();
    let absolute = doc.get_element_by_id("absolute").unwrap();
    assert_eq!(doc.element_from_point(170.0, 20.0), Some(absolute));
    for scroll in [0.0, 200.0, 600.0] {
        doc.scroll_y = scroll;
        assert_eq!(doc.element_from_point(50.0, 20.0), Some(fixed), "scroll={scroll}");
        if scroll != 0.0 {
            assert_ne!(doc.element_from_point(170.0, 20.0), Some(absolute));
        }
    }
}
