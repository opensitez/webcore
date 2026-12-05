use webcore::frame::EngineFrame;
use webcore::types::Color;

fn row_fixture() -> (EngineFrame, u32, u32) {
    let mut frame = EngineFrame::empty(400.0, 240.0);
    frame.load_html("<style>tr:hover{background-color:#224466}span{display:inline-block;width:80px;height:30px}</style><table><tr><td><span id=a>First</span><span id=b>Second</span></td></tr></table>");
    assert!(frame.update_frame());
    let a = frame.doc.get_element_by_id("a").unwrap();
    let b = frame.doc.get_element_by_id("b").unwrap();
    frame.doc.hovered_box = a;
    frame.doc.hover_changed = true;
    assert!(frame.update_frame());
    (frame, a, b)
}

#[test]
fn nested_hit_target_change_without_style_delta_does_not_repaint() {
    let (mut frame, _, b) = row_fixture();
    let generation = frame.doc.layout_generation;
    frame.doc.hovered_box = b;
    frame.doc.hover_changed = true;
    assert!(!frame.update_frame());
    assert_eq!(frame.doc.layout_generation, generation);
    assert_eq!(frame.doc.prev_hovered_box, b);
    assert!(!frame.needs_render());
}

#[test]
fn unchanged_hover_never_suppresses_content_or_stylesheet_changes() {
    let (mut frame, _, b) = row_fixture();
    frame.doc.hovered_box = b;
    frame.doc.hover_changed = true;
    frame.doc.stylesheet.parse_and_add_author("#b:hover{color:blue}");
    frame.mark_style_dirty();
    let generation = frame.doc.layout_generation;
    assert!(frame.update_frame());
    assert!(frame.doc.layout_generation > generation);
    assert_eq!(frame.doc.get_node(b).unwrap().style.text.color, Color::rgb(0, 0, 255));
    frame.set_text_content(b, "Changed content");
    frame.doc.hover_changed = true;
    let generation = frame.doc.layout_generation;
    assert!(frame.update_frame());
    assert!(frame.doc.layout_generation > generation);
}

#[test]
fn hover_noop_preserves_independent_paint_damage() {
    let (mut frame, _, b) = row_fixture();
    frame.doc.hovered_box = b;
    frame.doc.hover_changed = true;
    frame.mark_paint_dirty();
    let generation = frame.doc.layout_generation;
    assert!(frame.update_frame());
    assert_eq!(frame.doc.layout_generation, generation);
}

#[test]
fn academy_relative_color_hover_tints_instead_of_blanking_card() {
    let mut renderer = webcore::Renderer::new();
    let mut doc = renderer.load_html(r##"<style>
        body{margin:0}
        .theme{--base:#0b0b0b;--hover:hsl(from var(--base) h s l / 7.5%)}
        #card{position:relative;width:128px;height:96px;background:#50a0dc}
        #overlay{position:absolute;inset:0;background:var(--hover);opacity:0;pointer-events:none}
        .group:hover #overlay{opacity:1}
        </style><div class=theme><div id=card class=group><span id=overlay></span></div></div>"##, 160.0);
    let overlay = doc.get_element_by_id("overlay").unwrap();
    let mut pixels = tiny_skia::Pixmap::new(160, 120).unwrap();
    for hovered in [false, true, false, true] {
        doc.process_mouse_event(webcore::dom::HtmlEventType::MouseMove,
            if hovered { (8.0, 8.0) } else { (150.0, 110.0) }, 0);
        renderer.layout_engine().layout(&mut doc, 160.0);
        assert_eq!(doc.get_node(overlay).unwrap().style.background.background_color,
            Color::rgba(11, 11, 11, 19));
        renderer.render(&mut doc, &mut pixels, 1.0);
        let pixel = pixels.pixel(8, 8).unwrap();
        assert!(pixel.red() > 60 && pixel.green() > 130 && pixel.blue() > 180,
            "the hover overlay must leave the card visible");
        assert_eq!(pixel.alpha(), 255);
    }
}
