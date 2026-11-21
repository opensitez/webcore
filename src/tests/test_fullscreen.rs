//! Fullscreen API on the top layer (WHATWG Fullscreen §4, §5).
use crate::layout::LayoutEngine;
use crate::renderer::display_list::PaintCmd;
use crate::renderer::display_list_builder::build_display_list_full;
use crate::types::*;

#[test]
fn request_fullscreen_lays_the_element_over_the_viewport_with_a_black_backdrop() {
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html("<style>body{margin:8px}#f{width:50px;height:30px;margin:10px}\
        #f:fullscreen{color:rgb(255,0,0)}</style><div id=f>x</div>", 800.0);
    let f = doc.get_element_by_id("f").unwrap();
    assert_eq!(doc.fullscreen_element(), None);
    assert!(!doc.exit_fullscreen(), "nothing to exit");
    assert!(doc.request_fullscreen(f));
    assert_eq!(doc.fullscreen_element(), Some(f));
    doc.recascade();
    let node = doc.find_webcore(f).unwrap();
    assert_eq!(node.style.text.color, Color { r: 255, g: 0, b: 0, a: 255 }, ":fullscreen matches");
    assert_eq!(node.style.box_.position, Position::Fixed);
    let backdrop = node.style.backdrop_style.clone().unwrap();
    assert_eq!((backdrop.background.background_color.r, backdrop.background.background_color.a), (0, 255));
    let mut engine = LayoutEngine::new();
    engine.viewport_h = 600.0;
    engine.layout(&mut doc, 800.0);
    assert_eq!(doc.get_node(f).unwrap().layout.border_rect, Rect::new(0.0, 0.0, 800.0, 600.0),
        "the UA's !important box beats the author's width, height and margin");
    let list = build_display_list_full(&doc.root, 800.0, 600.0, 0.0, 0.0, 0, 0,
        &std::collections::HashSet::new(), "");
    assert!(list.commands.iter().chain(list.fixed_commands.iter()).any(|cmd| matches!(cmd,
        PaintCmd::FillRect { rect, color, .. } if *rect == Rect::new(0.0, 0.0, 800.0, 600.0)
            && (color.r, color.g, color.b, color.a) == (0, 0, 0, 255))), "black backdrop");

    assert!(doc.exit_fullscreen());
    assert_eq!(doc.fullscreen_element(), None);
    doc.recascade();
    engine.layout(&mut doc, 800.0);
    let rect = doc.get_node(f).unwrap().layout.border_rect;
    assert_eq!((rect.w, rect.h), (50.0, 30.0));
}

#[test]
fn a_dialog_or_detached_element_cannot_go_fullscreen() {
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html("<dialog id=d>x</dialog>", 400.0);
    let d = doc.get_element_by_id("d").unwrap();
    assert!(!doc.request_fullscreen(d));
    let detached = doc.create_element("div");
    assert!(!doc.request_fullscreen(detached));
    assert_eq!(doc.fullscreen_element(), None);
}
