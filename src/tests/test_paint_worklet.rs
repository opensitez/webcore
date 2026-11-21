//! css-paint-api-1 through the renderer, with a native paint host (no
//! script): `paint()` backgrounds and border images, the two-phase paint
//! (build requests, host paints, the next build draws), and partial
//! rebuilds that must draw the same cached image as the full build.

use crate::dom::paint_worklet::{PaintCanvas, PaintHost, PaintWork};
use crate::frame::EngineFrame;

/// Fills the whole image with its first argument (or green), and reports
/// what it was asked for.
#[derive(Default)]
struct FillHost {
    calls: Vec<(String, f32, f32, f32)>,
}

impl PaintHost for FillHost {
    fn paint(&mut self, work: &PaintWork, canvas: &mut PaintCanvas) -> bool {
        self.calls.push((work.name.clone(), work.width, work.height, work.device_pixel_ratio));
        let color = work.arguments.first().map(|argument| argument[0].text.clone())
            .or_else(|| work.properties.first().and_then(|(_, values)| values.first()).map(|value| value.text.clone()))
            .unwrap_or_else(|| "rgb(0, 128, 0)".to_string());
        canvas.with_context(|ctx| {
            ctx.set_fill_style_css(&color);
            ctx.fill_rect(0.0, 0.0, work.width, work.height);
        });
        true
    }
}

fn fixture(html: &str, scale: f32) -> (EngineFrame, Box<crate::Renderer>, tiny_skia::Pixmap) {
    let mut renderer = Box::new(crate::Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false)));
    let mut frame = EngineFrame::new(crate::parse_html(html), 320.0, 120.0);
    frame.engine.font_system = Some(&mut renderer.font_system as *mut _);
    frame.set_device_pixel_ratio(scale);
    frame.update_frame();
    let pixels = tiny_skia::Pixmap::new((320.0 * scale) as u32, (120.0 * scale) as u32).unwrap();
    (frame, renderer, pixels)
}

/// Register `box` (one `<color>` argument) and `plain`, render, run the
/// host, render again: the frame now shows the painted images.
fn paint_and_render(frame: &mut EngineFrame, renderer: &mut crate::Renderer, pixels: &mut tiny_skia::Pixmap,
    scale: f32) -> FillHost {
    frame.doc.register_paint("box", &[], &["<color>".into()], true).unwrap();
    frame.doc.register_paint("plain", &[], &[], true).unwrap();
    renderer.invalidate_display_list();
    renderer.render_in_viewport(&mut frame.doc, pixels, scale, Some((320.0, 120.0)));
    let mut host = FillHost::default();
    assert!(frame.doc.run_paint_worklets(&mut host));
    renderer.invalidate_display_list();
    renderer.render_in_viewport(&mut frame.doc, pixels, scale, Some((320.0, 120.0)));
    host
}

fn pixel(pixels: &tiny_skia::Pixmap, x: u32, y: u32) -> [u8; 4] {
    let offset = (y * pixels.width() + x) as usize * 4;
    pixels.data()[offset..offset + 4].try_into().unwrap()
}

#[test]
fn paint_worklet_background_paints_at_the_concrete_object_size() {
    let html = "<style>body{margin:0;background:white}#a{width:100.5px;height:50.5px;background-image:paint(box, red)}\
        #b{width:40px;height:20px;background:paint(plain) no-repeat;background-size:20px 10px}</style>\
        <div id=a></div><div id=b></div>";
    let (mut frame, mut renderer, mut pixels) = fixture(html, 1.0);
    renderer.render_in_viewport(&mut frame.doc, &mut pixels, 1.0, Some((320.0, 120.0)));
    assert_eq!(pixel(&pixels, 10, 10), [255, 255, 255, 255], "no definition: an invalid image paints nothing");
    let host = paint_and_render(&mut frame, &mut renderer, &mut pixels, 1.0);
    let mut calls = host.calls.clone();
    calls.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(calls, [("box".to_string(), 101.0, 51.0, 1.0), ("plain".to_string(), 20.0, 10.0, 1.0)],
        "PaintSize is the concrete object size rounded to whole pixels");
    assert_eq!(pixel(&pixels, 10, 10), [255, 0, 0, 255]);
    let b = frame.doc.get_element_by_id("b").unwrap();
    let rect = frame.doc.get_node(b).unwrap().layout.border_rect;
    assert_eq!(pixel(&pixels, rect.x as u32 + 5, rect.y as u32 + 5), [0, 128, 0, 255]);
    assert_eq!(pixel(&pixels, rect.x as u32 + 30, rect.y as u32 + 5), [255, 255, 255, 255], "no-repeat");
    // Nothing changed: no callback runs again.
    let mut again = FillHost::default();
    assert!(!frame.doc.run_paint_worklets(&mut again));
    assert!(again.calls.is_empty());
}

#[test]
fn paint_worklet_border_image_paints_over_the_border_image_area() {
    let html = "<style>body{margin:0;background:white}#a{width:40px;height:40px;border:solid 0;border-width:10px;\
        border-image:paint(plain);border-image-slice:0 fill}</style><div id=a></div>";
    let (mut frame, mut renderer, mut pixels) = fixture(html, 1.0);
    let host = paint_and_render(&mut frame, &mut renderer, &mut pixels, 1.0);
    assert_eq!(host.calls, [("plain".to_string(), 60.0, 60.0, 1.0)]);
    assert_eq!(pixel(&pixels, 30, 30), [0, 128, 0, 255]);
}

#[test]
fn paint_worklet_images_are_rastered_at_the_device_pixel_ratio() {
    let html = "<style>body{margin:0}#a{width:30px;height:20px;background-image:paint(plain)}</style><div id=a></div>";
    let (mut frame, mut renderer, mut pixels) = fixture(html, 2.0);
    let host = paint_and_render(&mut frame, &mut renderer, &mut pixels, 2.0);
    assert_eq!(host.calls, [("plain".to_string(), 30.0, 20.0, 2.0)]);
    assert_eq!(pixel(&pixels, 59, 39), [0, 128, 0, 255]);
}

/// The hover range's rebuild diffs against the retained list: it must
/// draw the cached `paint()` image exactly as the full build did.
#[test]
fn paint_worklet_hover_range_rebuild_matches_the_full_build() {
    for scale in [1.0, 2.0] {
        let html = "<style>body{margin:0;background:white}#tile{isolation:isolate;width:140px;height:64px;\
            border:2px solid black;background-image:paint(plain)}#tile:hover{border-color:red}</style><div id=tile></div>";
        let (mut frame, mut renderer, mut pixels) = fixture(html, scale);
        paint_and_render(&mut frame, &mut renderer, &mut pixels, scale);
        let id = frame.doc.get_element_by_id("tile").unwrap();
        let rect = frame.doc.get_node(id).unwrap().layout.border_rect;
        for target in [id, 0] {
            if target != 0 { frame.mouse_move(rect.x + 1.0, rect.y + 1.0); } else { frame.mouse_move(-1.0, -1.0); }
            let update = frame.update_frame_detailed();
            let delta = update.ordinary_hover_paint_delta.expect("complete ordinary owner proof");
            assert!(renderer.invalidate_ordinary_hover_paint_delta(&frame.doc, &delta),
                "scale={scale} target={target}: the rebuild must match the retained commands");
            renderer.render_in_viewport(&mut frame.doc, &mut pixels, scale, Some((320.0, 120.0)));
            let inside = ((rect.x + 20.0) * scale) as u32;
            assert_eq!(pixel(&pixels, inside, inside), [0, 128, 0, 255], "scale={scale} target={target}");
            let border = (rect.x * scale) as u32;
            let expected = if target != 0 { [255, 0, 0, 255] } else { [0, 0, 0, 255] };
            assert_eq!(pixel(&pixels, border, inside), expected);
        }
    }
}

/// A hover that changes an input property of a `paint()` background: the
/// host step sees the new value and the next frame shows the new image.
#[test]
fn paint_worklet_repaints_when_a_hover_changes_an_input_property() {
    let html = "<style>body{margin:0;background:white}#tile{width:100px;height:50px;--c:red;\
        background-image:paint(prop)}#tile:hover{--c:blue}</style><div id=tile></div>";
    let (mut frame, mut renderer, mut pixels) = fixture(html, 1.0);
    frame.doc.register_paint("prop", &["--c".into()], &[], true).unwrap();
    renderer.invalidate_display_list();
    renderer.render_in_viewport(&mut frame.doc, &mut pixels, 1.0, Some((320.0, 120.0)));
    assert!(frame.doc.run_paint_worklets(&mut FillHost::default()));
    renderer.invalidate_display_list();
    renderer.render_in_viewport(&mut frame.doc, &mut pixels, 1.0, Some((320.0, 120.0)));
    assert_eq!(pixel(&pixels, 10, 10), [255, 0, 0, 255]);
    frame.mouse_move(5.0, 5.0);
    frame.update_frame();
    renderer.render_in_viewport(&mut frame.doc, &mut pixels, 1.0, Some((320.0, 120.0)));
    let mut host = FillHost::default();
    assert!(frame.doc.run_paint_worklets(&mut host), "the input property changed");
    assert_eq!(host.calls.len(), 1);
    renderer.invalidate_paint_only_display_list();
    renderer.render_in_viewport(&mut frame.doc, &mut pixels, 1.0, Some((320.0, 120.0)));
    assert_eq!(pixel(&pixels, 10, 10), [0, 0, 255, 255]);
}

/// The host step damages only the boxes whose images changed: a
/// paint-only frame then shows the new image (a decoded background image
/// takes the same path) while tiles away from it are kept.
#[test]
fn paint_worklet_damage_repaints_only_the_changed_boxes() {
    // Several 512px tiles, so tiles away from the image exist to keep.
    let html = "<style>body{margin:0;background:white}#a{width:40px;height:30px;background-image:paint(plain)}\
        #b{margin-top:2000px;height:10px;background:black}</style><div id=a></div><div id=b></div>";
    let mut renderer = Box::new(crate::Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false)));
    let mut frame = EngineFrame::new(crate::parse_html(html), 1200.0, 900.0);
    frame.engine.font_system = Some(&mut renderer.font_system as *mut _);
    frame.update_frame();
    let mut pixels = tiny_skia::Pixmap::new(1200, 900).unwrap();
    frame.doc.register_paint("plain", &[], &[], true).unwrap();
    renderer.invalidate_display_list();
    renderer.render_in_viewport(&mut frame.doc, &mut pixels, 1.0, Some((1200.0, 900.0)));
    assert_eq!(pixel(&pixels, 10, 10), [255, 255, 255, 255], "not painted yet");
    assert!(frame.doc.run_paint_worklets(&mut FillHost::default()));
    let damage = frame.doc.take_paint_damage();
    let a = frame.doc.get_element_by_id("a").unwrap();
    assert_eq!(damage, [frame.doc.get_node(a).unwrap().layout.border_rect]);
    assert!(frame.doc.take_paint_damage().is_empty(), "taken once");
    renderer.invalidate_resource_paint_rects(&damage);
    let (tiles, dirty) = (renderer.tile_manager.tile_count(), renderer.tile_manager.dirty_count());
    assert!(dirty < tiles, "undamaged tiles are reused: {dirty} of {tiles} dirty");
    renderer.invalidate_paint_only_display_list();
    renderer.render_in_viewport(&mut frame.doc, &mut pixels, 1.0, Some((1200.0, 900.0)));
    assert_eq!(pixel(&pixels, 10, 10), [0, 128, 0, 255], "the paint-only frame shows the image");
    assert_eq!(pixel(&pixels, 60, 10), [255, 255, 255, 255]);
}

/// css-paint-api-1 §5 `paint()` as a `mask-image` (css-masking-1 §6.1):
/// before a definition exists the layer cannot be displayed and masks as
/// transparent black; `registerPaint` damages the box, the next build asks
/// for the image at the layer's concrete object size, and a resize asks
/// again at the new size.
#[test]
fn paint_worklet_mask_image_reruns_on_register_paint_and_resize() {
    let html = "<style>body{margin:0;background:white}#a{width:50%;height:50px;background:red;\
        mask-image:paint(half);mask-repeat:no-repeat}</style><div id=a></div>";
    let (mut frame, mut renderer, mut pixels) = fixture(html, 1.0);
    renderer.render_in_viewport(&mut frame.doc, &mut pixels, 1.0, Some((320.0, 120.0)));
    assert_eq!(pixel(&pixels, 10, 10), [255, 255, 255, 255], "no definition: the mask is transparent black");
    assert_eq!(frame.doc.computed_style_property_current(frame.doc.get_element_by_id("a").unwrap(), "mask-image"),
        "paint(half)");
    frame.doc.register_paint("half", &[], &[], true).unwrap();
    let a = frame.doc.get_element_by_id("a").unwrap();
    assert_eq!(frame.doc.take_paint_damage(), [frame.doc.get_node(a).unwrap().layout.border_rect],
        "registerPaint damages the masked box");
    renderer.invalidate_display_list();
    renderer.render_in_viewport(&mut frame.doc, &mut pixels, 1.0, Some((320.0, 120.0)));
    let mut host = FillHost::default();
    assert!(frame.doc.run_paint_worklets(&mut host));
    assert_eq!(host.calls, [("half".to_string(), 160.0, 50.0, 1.0)], "the mask layer's concrete object size");
    renderer.invalidate_display_list();
    renderer.render_in_viewport(&mut frame.doc, &mut pixels, 1.0, Some((320.0, 120.0)));
    assert_eq!(pixel(&pixels, 10, 10), [255, 0, 0, 255], "an opaque paint() image shows the box");
    assert_eq!(pixel(&pixels, 200, 10), [255, 255, 255, 255]);
    // A resize changes the concrete object size: the callback runs again.
    frame.resize(200.0, 120.0);
    frame.update_frame();
    renderer.invalidate_display_list();
    renderer.render_in_viewport(&mut frame.doc, &mut pixels, 1.0, Some((200.0, 120.0)));
    let mut host = FillHost::default();
    assert!(frame.doc.run_paint_worklets(&mut host), "the new size needs a new image");
    assert_eq!(host.calls, [("half".to_string(), 100.0, 50.0, 1.0)]);
    renderer.invalidate_display_list();
    renderer.render_in_viewport(&mut frame.doc, &mut pixels, 1.0, Some((200.0, 120.0)));
    assert_eq!(pixel(&pixels, 90, 10), [255, 0, 0, 255]);
}

#[test]
fn generated_image_stays_small() {
    // GeneratedImage lives behind an `Arc` in RareStyle slots; the `Paint`
    // kind adds no size over the gradient layer it replaced.
    assert!(std::mem::size_of::<crate::types::GeneratedImage>()
        <= std::mem::size_of::<String>() + std::mem::size_of::<crate::types::BackgroundLayer>());
}

/// A `paint()` image on a generated box (`::before`) damages that box (or
/// its originating element), not the whole document.
#[test]
fn paint_worklet_generated_box_damage_stays_local() {
    let html = "<style>body{margin:0;background:white}#a{margin-top:40px}\
        #a::before{content:'';display:block;width:30px;height:20px;background-image:paint(plain)}</style><div id=a></div>";
    let (mut frame, mut renderer, mut pixels) = fixture(html, 1.0);
    let fallbacks = || crate::dom::paint_worklet::WHOLE_DOCUMENT_PAINT_DAMAGE.with(|count| count.get());
    let before = fallbacks();
    frame.doc.register_paint("plain", &[], &[], true).unwrap();
    frame.doc.take_paint_damage();
    renderer.invalidate_display_list();
    renderer.render_in_viewport(&mut frame.doc, &mut pixels, 1.0, Some((320.0, 120.0)));
    assert!(frame.doc.run_paint_worklets(&mut FillHost::default()));
    let damage = frame.doc.take_paint_damage();
    assert_eq!(damage.len(), 1);
    assert!(damage[0].w <= 320.0 && damage[0].h <= 40.0 && damage[0].y >= 39.0, "local damage: {damage:?}");
    assert_eq!(fallbacks(), before, "no whole-document fallback");
    renderer.invalidate_resource_paint_rects(&damage);
    renderer.render_in_viewport(&mut frame.doc, &mut pixels, 1.0, Some((320.0, 120.0)));
    assert_eq!(pixel(&pixels, 10, 50), [0, 128, 0, 255]);
}
