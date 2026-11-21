//! `<foreignObject>` in the main document tree (SVG 2 §12.4): the projected
//! foreignObject is a layout root whose subtree paints through its own
//! display list under the svg CTM, hit-tests and reports client rects
//! through the same CTM ("Remaining paint clusters" row, data/wcdoc/cssgaps.md).

use crate::{Document, Renderer};
use tiny_skia::Pixmap;

fn render(html: &str, w: u32, h: u32) -> (Renderer, Document, Pixmap) {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, w as f32, h as f32);
    let mut pixels = Pixmap::new(w, h).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    (renderer, doc, pixels)
}

fn rerender(renderer: &mut Renderer, doc: &mut Document, w: u32, h: u32) -> Pixmap {
    renderer.layout_engine().layout(doc, w as f32);
    let mut pixels = Pixmap::new(w, h).unwrap();
    renderer.render(doc, &mut pixels, 1.0);
    pixels
}

fn rgb(pixels: &Pixmap, x: u32, y: u32) -> [u8; 3] {
    let p = pixels.pixel(x, y).unwrap();
    [p.red(), p.green(), p.blue()]
}

const GREEN: [u8; 3] = [0, 128, 0];
const WHITE: [u8; 3] = [255, 255, 255];

fn rect(doc: &Document, id: &str) -> crate::types::Rect {
    doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap()
}

fn close(a: f32, b: f32) -> bool { (a - b).abs() < 0.6 }

/// The content lays out in the foreignObject's viewport, is styled by the
/// document's rules (WPT css-masking `mask-clip-5` relied on that) and
/// paints at its `x`/`y`; its client rect is in page space.
#[test]
fn foreign_object_content_lays_out_paints_and_reports_client_rects() {
    let (_, doc, pixels) = render("<!doctype html><style>body{margin:0}.c{background:green;height:50%}</style>\
        <svg width=200 height=200><foreignObject x=50 y=20 width=100 height=100>\
        <div id=d class=c></div></foreignObject></svg>", 300, 300);
    assert_eq!(rgb(&pixels, 60, 30), GREEN);
    assert_eq!(rgb(&pixels, 148, 68), GREEN);
    assert_eq!(rgb(&pixels, 60, 75), WHITE, "the div is 50% of the 100px viewport");
    assert_eq!(rgb(&pixels, 45, 30), WHITE);
    let r = rect(&doc, "d");
    assert!(close(r.x, 50.0) && close(r.y, 20.0) && close(r.w, 100.0) && close(r.h, 50.0), "{r:?}");
}

/// The viewBox scales the content; the list replays at the CTM, not a
/// re-layout at device size.
#[test]
fn foreign_object_content_scales_with_the_view_box() {
    let (_, doc, pixels) = render("<!doctype html><style>body{margin:0}</style>\
        <svg width=200 height=200 viewBox='0 0 100 100'><foreignObject x=10 y=10 width=50 height=50>\
        <div id=d style='width:50px;height:50px;background:green'></div></foreignObject></svg>", 300, 300);
    assert_eq!(rgb(&pixels, 22, 22), GREEN);
    assert_eq!(rgb(&pixels, 118, 118), GREEN);
    assert_eq!(rgb(&pixels, 125, 125), WHITE);
    let r = rect(&doc, "d");
    assert!(close(r.x, 20.0) && close(r.y, 20.0) && close(r.w, 100.0) && close(r.h, 100.0), "{r:?}");
}

/// Overflow clips to the viewport by default (UA `overflow: hidden`), not
/// with `overflow: visible` (WPT `mask-clip-6`).
#[test]
fn foreign_object_clips_its_content_unless_overflow_is_visible() {
    let page = |overflow: &str| format!("<!doctype html><style>body{{margin:0}}</style>\
        <svg width=200 height=200><foreignObject x=20 y=20 width=50 height=50 style='overflow:{overflow}'>\
        <div style='width:120px;height:120px;background:green'></div></foreignObject></svg>");
    let (_, _, clipped) = render(&page("hidden"), 300, 300);
    assert_eq!(rgb(&clipped, 60, 60), GREEN);
    assert_eq!(rgb(&clipped, 100, 100), WHITE);
    let (_, _, visible) = render(&page("visible"), 300, 300);
    assert_eq!(rgb(&visible, 100, 100), GREEN);
}

/// Hit testing maps the point through the svg CTM: a link in a rotated
/// foreignObject is hit where it is painted, and its client rect is the
/// rotated box's bounds.
#[test]
fn links_in_a_transformed_foreign_object_are_hit_where_they_paint() {
    let (_, doc, pixels) = render("<!doctype html><style>body{margin:0}</style>\
        <svg width=300 height=300><foreignObject x=0 y=0 width=100 height=40 transform='translate(150 50) rotate(90)'>\
        <a id=l href='#target'><div id=d style='width:100px;height:40px;background:green'></div></a>\
        </foreignObject></svg>", 300, 300);
    // Rotated 90° about the origin, then moved: x 110..150, y 50..150.
    assert_eq!(rgb(&pixels, 130, 100), GREEN);
    assert_eq!(rgb(&pixels, 60, 20), WHITE);
    let d = doc.get_element_by_id("d").unwrap();
    assert_eq!(doc.element_from_point(130.0, 100.0), Some(d));
    assert_ne!(doc.element_from_point(60.0, 20.0), Some(d), "the unrotated position takes no hit");
    assert_eq!(doc.pointer_link((130.0, 100.0), 0).as_deref(), Some("#target"));
    let r = rect(&doc, "d");
    assert!(close(r.x, 110.0) && close(r.y, 50.0) && close(r.w, 40.0) && close(r.h, 100.0), "{r:?}");
}

/// SVG 2 §12.4: the foreignObject is the containing block of a fixed box
/// inside it, which stays inside it.
#[test]
fn fixed_box_inside_a_foreign_object_stays_inside_it() {
    let (_, doc, pixels) = render("<!doctype html><style>body{margin:0}</style><div style='height:30px'></div>\
        <svg width=200 height=200 style='display:block'><foreignObject x=50 y=50 width=100 height=100>\
        <div style='height:10px'></div><div id=f style='position:fixed;top:5px;left:5px;width:20px;height:20px;background:green'></div>\
        </foreignObject></svg>", 300, 300);
    let r = rect(&doc, "f");
    assert!(close(r.x, 55.0) && close(r.y, 85.0) && close(r.w, 20.0) && close(r.h, 20.0), "{r:?}");
    assert_eq!(rgb(&pixels, 64, 94), GREEN);
    assert_eq!(rgb(&pixels, 10, 10), WHITE);
}

/// A foreignObject in a `<symbol>` used twice paints in both instances
/// (the instance clones have no layout: each replays the original's list).
#[test]
fn foreign_object_in_a_symbol_paints_in_every_use_instance() {
    let (_, _, pixels) = render("<!doctype html><style>body{margin:0}</style>\
        <svg width=300 height=100><defs><symbol id=s><foreignObject width=40 height=40>\
        <div style='width:40px;height:40px;background:green'></div></foreignObject></symbol></defs>\
        <use href='#s' x=10 y=10 /><use href='#s' x=150 y=30 /></svg>", 300, 100);
    assert_eq!(rgb(&pixels, 30, 30), GREEN);
    assert_eq!(rgb(&pixels, 170, 50), GREEN);
    assert_eq!(rgb(&pixels, 100, 50), WHITE);
}

/// A CSS background on an inline SVG stays behind its replaced content.
#[test]
fn inline_svg_background_paints_behind_instanced_foreign_object() {
    let html = r##"<!doctype html>
        <style>
            svg { width:100px; height:100px; background-color:red }
            #square { width:100px; height:100px; background-color:green }
        </style>
        <svg viewBox="0 0 100 100">
            <symbol id="ref">
                <foreignObject width="100" height="100">
                    <div id="square"></div>
                </foreignObject>
            </symbol>
            <use href="#ref" />
        </svg>"##;
    let (_, _, pixels) = render(html, 200, 200);
    assert_eq!(rgb(&pixels, 50, 50), GREEN);
}

/// A `:hover` colour change inside the foreignObject repaints it (the
/// list and the svg raster are keyed by the subtree's digest).
#[test]
fn hover_inside_a_foreign_object_repaints_it() {
    let (mut renderer, mut doc, pixels) = render("<!doctype html><style>body{margin:0}\
        #t{width:100px;height:100px;background:red}#t:hover{background:green}</style>\
        <svg width=200 height=200><foreignObject x=50 y=50 width=100 height=100><div id=t></div></foreignObject></svg>",
        300, 300);
    assert_eq!(rgb(&pixels, 100, 100), [255, 0, 0]);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, (100.0, 100.0), 0);
    let pixels = rerender(&mut renderer, &mut doc, 300, 300);
    assert_eq!(rgb(&pixels, 100, 100), GREEN);
}

/// An image inside the foreignObject that arrives after the first paint
/// appears.
#[test]
fn late_image_inside_a_foreign_object_appears() {
    let png = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAQAAAAECAIAAAAmkwkpAAAAD0lEQVR4nGNgaGBAIOI4ANA0CAF5jtVRAAAAAElFTkSuQmCC";
    let (mut renderer, mut doc, _) = render(&format!("<!doctype html><style>body{{margin:0}}img{{display:block}}</style>\
        <svg width=200 height=200><foreignObject x=20 y=20 width=100 height=100>\
        <img src='{png}' width=80 height=80></foreignObject></svg>"), 300, 300);
    for _ in 0..400 {
        let idle = doc.images_in_flight.load(std::sync::atomic::Ordering::Acquire) == 0;
        let changed = doc.poll_pending_images();
        if changed { renderer.layout_engine().layout(&mut doc, 300.0); }
        if !changed && idle { break; }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let pixels = rerender(&mut renderer, &mut doc, 300, 300);
    assert_eq!(rgb(&pixels, 60, 60), GREEN);
}

/// Nested foreignObject → svg → foreignObject is bounded: deep nesting
/// lays out and paints on the default test stack without overflow.
#[test]
fn deeply_nested_foreign_objects_are_bounded() {
    let mut html = String::from("<!doctype html><style>body{margin:0}</style>");
    for _ in 0..40 { html.push_str("<svg width=100 height=100><foreignObject width=100 height=100><div>"); }
    html.push_str("x");
    for _ in 0..40 { html.push_str("</div></foreignObject></svg>"); }
    let (_, doc, _) = render(&html, 200, 200);
    assert!(doc.element_from_point(10.0, 10.0).is_some());
}

/// Pages without a foreignObject never enter the path, and their display
/// lists equal the ones recorded with the path switched off.
#[test]
fn pages_without_a_foreign_object_are_unchanged() {
    use crate::layout::foreign_object::{DISABLED, GATE_PASSES};
    use crate::renderer::display_list_builder::build_display_list_full_with_font_system;
    let pages = [
        "<!doctype html><svg width=100 height=100><rect width=50 height=50 fill=green /><text y=80>svg</text></svg><p>text</p>",
        "<!doctype html><svg width=100 height=100 viewBox='0 0 10 10'><g transform='rotate(5)'><circle r=4 /></g></svg>\
         <div style='position:fixed;top:0'>fixed</div>",
    ];
    for page in pages {
        let list = |disabled: bool| {
            DISABLED.with(|flag| flag.set(disabled));
            GATE_PASSES.with(|passes| passes.set(0));
            crate::renderer::foreign_object_lists::WORK.with(|work| work.set((0, 0)));
            let mut renderer = Renderer::new();
            let doc = renderer.load_html_vp(page, 300.0, 200.0);
            let list = build_display_list_full_with_font_system(&doc.root, 300.0, 200.0,
                0.0, 0.0, 0, 0, &Default::default(), "", Some(&mut renderer.font_system as *mut _));
            DISABLED.with(|flag| flag.set(false));
            (format!("{:?}", list.commands), GATE_PASSES.with(|passes| passes.get()),
                crate::renderer::foreign_object_lists::WORK.with(|work| work.get()))
        };
        let (enabled, passes, work) = list(false);
        let (disabled, _, _) = list(true);
        assert_eq!(passes, 0);
        assert_eq!(work, (0, 0));
        assert_eq!(enabled, disabled);
    }
}

/// compositing-1 §3.2: the foreignObject is an isolated group, so a blend
/// mode inside it does not blend with the SVG content below (WPT svg
/// `foreignObject/isolation-with-html`).
#[test]
fn foreign_object_is_an_isolated_group() {
    let (_, _, pixels) = render("<!doctype html><style>body{margin:0}</style>\
        <svg width=200 height=200><rect width=200 height=200 fill=yellow />\
        <foreignObject width=200 height=200><div style='width:200px;height:200px;background:lime;mix-blend-mode:difference'></div>\
        </foreignObject></svg>", 200, 200);
    assert_eq!(rgb(&pixels, 100, 100), [0, 255, 0]);
}

#[test]
fn inline_svg_foreign_object_blends_with_the_page_backdrop() {
    let (_, _, pixels) = render(r#"<!doctype html><style>body{margin:0;background:lime}</style>
        <svg width=100 height=100><foreignObject width=100 height=100 style='mix-blend-mode:multiply'>
            <div style='height:100px;background:red'></div>
        </foreignObject></svg>"#, 100, 100);
    assert_eq!(rgb(&pixels, 50, 50), [0, 0, 0]);
}

#[test]
fn inline_svg_blend_runs_keep_native_svg_paint_order() {
    let (_, _, pixels) = render(r#"<!doctype html><style>body{margin:0;background:lime}</style>
        <svg width=100 height=100><rect width=40 height=100 fill=white />
            <foreignObject width=100 height=100 style='mix-blend-mode:multiply'>
                <div style='height:100px;background:red'></div>
            </foreignObject>
            <rect x=80 width=20 height=100 fill=blue />
        </svg>"#, 120, 120);
    assert_eq!(rgb(&pixels, 20, 50), [255, 0, 0]);
    assert_eq!(rgb(&pixels, 60, 50), [0, 0, 0]);
    assert_eq!(rgb(&pixels, 90, 50), [0, 0, 255]);
}

#[test]
fn inline_svg_blend_in_an_isolated_group_stays_native() {
    let (_, _, pixels) = render(r#"<!doctype html><style>body{margin:0;background:lime}</style>
        <svg width=100 height=100><g style='isolation:isolate'>
            <foreignObject width=100 height=100 style='mix-blend-mode:multiply'>
                <div style='height:100px;background:red'></div>
            </foreignObject>
        </g></svg>"#, 100, 100);
    assert_eq!(rgb(&pixels, 50, 50), [255, 0, 0]);
}

/// The foreignObject's own opacity and CSS transform apply once, in user
/// space, not again inside its recorded list.
#[test]
fn foreign_object_effects_apply_once() {
    let (_, _, pixels) = render("<!doctype html><style>body{margin:0}</style>\
        <svg width=200 height=100><foreignObject width=50 height=50 style='opacity:0.5;transform:translate(20px,0)'>\
        <div style='width:50px;height:50px;background:black'></div></foreignObject></svg>", 200, 100);
    let [r, _, _] = rgb(&pixels, 25, 10);
    assert!((120..=135).contains(&r), "opacity applied once: {r}");
    assert_eq!(rgb(&pixels, 75, 10), WHITE, "the transform applies once");
    assert_eq!(rgb(&pixels, 15, 10), WHITE);
}

/// An `<svg>` in a foreignObject's content is a replaced box painting its
/// subtree of the native tree; a foreignObject inside it is a layout root
/// again (bounded nesting), hit-tested and measured through both CTMs.
#[test]
fn svg_nested_in_a_foreign_object_paints_and_nests_foreign_objects() {
    let (_, doc, pixels) = render("<!doctype html><style>body{margin:0}svg{display:block}</style>\
        <svg width=200 height=200><foreignObject x=10 y=10 width=150 height=150>\
        <svg width=100 height=100><rect width=10 height=10 fill=green />\
        <foreignObject x=20 y=20 width=30 height=30><a href='#n'><div id=inner style='width:30px;height:30px;background:green'></div></a></foreignObject>\
        </svg></foreignObject></svg>", 200, 200);
    assert_eq!(rgb(&pixels, 15, 15), GREEN, "the nested svg's rect");
    assert_eq!(rgb(&pixels, 45, 45), GREEN, "the inner foreignObject's div");
    assert_eq!(rgb(&pixels, 65, 65), WHITE);
    let inner = doc.get_element_by_id("inner").unwrap();
    assert_eq!(doc.element_from_point(45.0, 45.0), Some(inner));
    assert_eq!(doc.pointer_link((45.0, 45.0), 0).as_deref(), Some("#n"));
    let r = rect(&doc, "inner");
    assert!(close(r.x, 30.0) && close(r.y, 30.0) && close(r.w, 30.0) && close(r.h, 30.0), "{r:?}");
}

/// Text that is a direct child of the foreignObject lays out and paints,
/// next to an absolutely positioned `<svg>` moved out of view (WPT
/// svg/extensibility/foreignObject `position-svg-root-in-foreign-object`).
#[test]
fn text_directly_in_a_foreign_object_paints_beside_a_positioned_svg() {
    for sibling in ["", "<svg style='position:absolute;left:-1000px;width:100px;height:100px;background:red'></svg>"] {
        let (_, _, pixels) = render(&format!("<!doctype html><style>body{{margin:0;font:20px/1 Ahem;color:green}}svg{{display:block}}</style>\
            <svg width=200 height=100><foreignObject width=200 height=100>XX{sibling}</foreignObject></svg>"), 200, 100);
        // Font-independent: the glyphs leave ink in the first line box only.
        let ink = |x0: u32, y0: u32, x1: u32, y1: u32| (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y)))
            .filter(|&(x, y)| rgb(&pixels, x, y) != WHITE).count();
        assert!(ink(0, 0, 100, 20) > 20, "sibling {sibling:?}: the text paints");
        assert_eq!(ink(0, 30, 200, 100), 0, "nothing below the line (no red svg)");
    }
}

/// HTML §13.2.6.5: `<html>`/`<body>` start tags in a foreignObject (an
/// HTML integration point) create no elements, so no UA body margin (WPT
/// `foreign-object-with-position-under-clip-path`).
#[test]
fn html_and_body_tags_in_a_foreign_object_create_no_elements() {
    let (_, doc, pixels) = render("<!doctype html><style>body{margin:0}svg{display:block}</style>\
        <svg width=200 height=100><foreignObject width=100 height=100><html xmlns='http://www.w3.org/1999/xhtml'><body>\
        <div id=d style='background:green;height:50px'></div></body></html></foreignObject></svg>", 200, 100);
    assert_eq!(rgb(&pixels, 1, 1), GREEN);
    let d = doc.get_element_by_id("d").unwrap();
    let parent = doc.parent_element(d).unwrap();
    assert!(doc.tag_name(parent).is_some_and(|tag| tag.eq_ignore_ascii_case("foreignObject")));
}

/// SVG 2 §6.6: `text-overflow` is a presentation attribute; on a
/// foreignObject (UA `overflow: hidden`) it ellipsizes the overflowing line
/// as the CSS property does.
#[test]
fn text_overflow_presentation_attribute_on_a_foreign_object() {
    let page = |attr: &str, css: &str| render(&format!("<!doctype html><style>body{{margin:0}}svg{{display:block}}\
        foreignObject{{font:20px/1.2 monospace;{css}}}</style><svg width=300 height=30>\
        <foreignObject width=100 height=24 {attr}>overflowingwordoverflowingword</foreignObject></svg>"), 300, 30).2;
    let by_attribute = page("text-overflow=ellipsis", "");
    let by_property = page("", "text-overflow:ellipsis");
    let clipped = page("", "");
    assert!(by_attribute.data() == by_property.data(), "the attribute maps to the property");
    assert!(by_property.data() != clipped.data(), "the ellipsis shows");
}

/// A materialized inline `::before` box (here by `unicode-bidi: isolate`)
/// paints its background once, exactly as the owner-text `::before` run
/// does: a semi-transparent background is not doubled.
#[test]
fn materialized_inline_before_paints_its_background_once() {
    let page = |extra: &str| {
        let (_, _, pixels) = render(&format!("<!doctype html><style>body{{margin:0;font:20px/1 monospace}}\
            #d::before{{content:'XXXX';color:transparent;background:rgba(0,0,255,0.5);{extra}}}</style>\
            <div id=d></div>"), 200, 40);
        rgb(&pixels, 4, 10)
    };
    let plain = page("");
    let boxed = page("unicode-bidi:isolate");
    assert!((120..=135).contains(&plain[0]) && plain[2] == 255, "single paint: {plain:?}");
    assert_eq!(boxed, plain, "the materialized box paints the same, once");
}

/// A `::first-letter` with any non-`none` background-image layer (a
/// `url()`, a gradient or a `paint()` image) is materialized as a box of its
/// own, which paints that layer (css-backgrounds-3 §3.3; css-paint-api-1 §5).
#[test]
fn first_letter_with_any_background_image_layer_gets_a_box() {
    const GREEN_PNG: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGNgaGAAAAEEAIFw9selAAAAAElFTkSuQmCC";
    for image in [format!("url({GREEN_PNG})"), "linear-gradient(green, green)".to_string(), "paint(g)".to_string(),
        format!("none, linear-gradient(green, green)")]
    {
        let (_, doc, pixels) = render(&format!("<!doctype html><style>body{{margin:0;font:40px/1 monospace}}\
            #d::first-letter{{color:transparent;background-image:{image}}}</style><div id=d>XXX</div>"), 200, 60);
        let div = doc.get_box_by_id(doc.get_element_by_id("d").unwrap()).unwrap();
        assert!(div.children.iter().any(|child| child.tag == "::first-letter"), "{image}: the letter has a box");
        if image.contains("gradient") {
            assert_eq!(rgb(&pixels, 5, 20), GREEN, "{image}: the layer paints under the letter");
        }
    }
}
