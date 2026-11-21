//! HTML §4.16.3 `:open` / `:closed`: only `details` and `dialog` have an open
//! state here. Chrome 155: `<div open>` does not match `:open`, and a shown
//! popover matches `:popover-open` but not `:open`.

#[test]
fn open_pseudo_class_matches_only_details_and_dialog() {
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html("<!doctype html><div id=d open>x</div><details id=o open></details>\
        <details id=c></details><dialog id=g open></dialog><dialog id=m></dialog><div id=p popover>p</div>", 400.0);
    let id = |doc: &crate::Document, name: &str| doc.get_element_by_id(name).unwrap();
    let (d, o, c, g, p) = (id(&doc, "d"), id(&doc, "o"), id(&doc, "c"), id(&doc, "g"), id(&doc, "p"));
    assert!(!doc.matches(d, ":open"), "an open attribute on a div");
    assert!(!doc.matches(d, ":closed"));
    assert!(doc.matches(o, ":open") && !doc.matches(o, ":closed"));
    assert!(doc.matches(c, ":closed") && !doc.matches(c, ":open"));
    assert!(doc.matches(g, ":open"));
    let m = id(&doc, "m");
    assert!(doc.matches(m, ":closed"));
    doc.show_dialog(m, true);
    assert!(doc.matches(m, ":open") && !doc.matches(m, ":closed"), "a modal dialog");
    doc.close_dialog(m);
    assert!(doc.matches(m, ":closed") && !doc.matches(m, ":open"));
    doc.show_popover(p);
    assert!(!doc.matches(p, ":open"), "popovers use :popover-open");
}
