//! css-ui-4 §6.1 `interactivity`. Expectations are Chrome 155's for the same
//! page: `[inert]` computes to `inert`, the value inherits, and a descendant's
//! `interactivity: auto` does not escape an inert ancestor.

const PAGE: &str = r#"<!doctype html><style>body{margin:0}</style>
<div id=a inert><span id=b>x</span></div>
<div id=c style="interactivity:INERT"><button id=btn>b</button><span id=e style="interactivity:auto">y</span></div>
<input id=i style="interactivity:inert"><button id=ok>ok</button>"#;

#[test]
fn interactivity_inert_makes_subtrees_inert() {
    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(PAGE), 800.0, 600.0);
    frame.update_frame();
    let id = |frame: &crate::frame::EngineFrame, name: &str| frame.doc.get_element_by_id(name).unwrap();
    for (name, value) in [("a", "inert"), ("b", "inert"), ("c", "inert"), ("e", "auto"), ("ok", "auto")] {
        let node = id(&frame, name);
        assert_eq!(frame.doc.computed_style_property(node, "interactivity"), value, "#{name}");
    }
    for name in ["btn", "i"] {
        let node = id(&frame, name);
        frame.doc.focus(node);
        assert_ne!(frame.doc.active_element(), Some(node), "#{name} must not take focus");
        assert!(frame.doc.is_inert(node));
    }
    let ok = id(&frame, "ok");
    frame.doc.focus(ok);
    assert_eq!(frame.doc.active_element(), Some(ok));
    for name in ["e", "btn", "b"] {
        let rect = frame.doc.get_bounding_client_rect(id(&frame, name)).unwrap();
        let hit = frame.doc.element_from_point(rect.x + 2.0, rect.y + 2.0);
        assert_ne!(hit, Some(id(&frame, name)), "#{name} is not hit");
    }
    let rect = frame.doc.get_bounding_client_rect(ok).unwrap();
    assert_eq!(frame.doc.element_from_point(rect.x + 2.0, rect.y + 2.0), Some(ok));
}

#[test]
fn interactivity_grammar() {
    for (value, valid) in [("auto", true), ("inert", true), ("Inert", true), ("none", false), ("inert auto", false)] {
        assert_eq!(crate::css::supports_condition_matches(&format!("(interactivity: {value})")), valid, "{value}");
    }
}
