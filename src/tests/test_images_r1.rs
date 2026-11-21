//! Images r1 (2026-11-19): the synthesized-slant cache bug found by paint r1
//! and the css-images clusters no other row owned.

fn ahem_renderer() -> crate::Renderer {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    let _ = fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf"));
    crate::Renderer::from_font_system(fonts)
}

/// How far (in px) the top edge of the single 50px Ahem glyph drops from its
/// left to its right side, scaled to the full 50px cell.
fn slant_drop(pixmap: &tiny_skia::Pixmap) -> f32 {
    let dark = |x: u32, y: u32| pixmap.pixel(x, y).unwrap().demultiply().red() < 128;
    let top = |x: u32| (0..pixmap.height()).find(|&y| dark(x, y));
    let columns: Vec<u32> = (0..pixmap.width()).filter(|&x| top(x).is_some()).collect();
    let (left, right) = (columns[0] + 2, columns[columns.len() - 1] - 2);
    (top(right).unwrap() as f32 - top(left).unwrap() as f32) * 50.0 / (right - left) as f32
}

fn slanted_glyph(angle: f32) -> String {
    format!("<style>body{{margin:0;background:white}}\
        div{{position:absolute;left:50px;top:100px;font:50px/1 Ahem;writing-mode:vertical-rl;\
        text-orientation:upright;color:black;font-style:oblique {angle}deg}}</style><div id=t>A</div>")
}

fn expected_drop(angle: f32) -> f32 { 50.0 * angle.to_radians().tan() }

/// css-fonts-4 §2.4: a renderer reused for a second document that differs
/// only in the oblique angle paints the second document at its own angle
/// (paint r1 found it painted at the first one).
#[test]
fn a_reused_renderer_paints_each_documents_oblique_angle() {
    let mut renderer = ahem_renderer();
    for angle in [14.0_f32, -45.0, 14.0, 30.0] {
        let mut doc = renderer.load_html_vp(&slanted_glyph(angle), 200.0, 300.0);
        let mut pixmap = tiny_skia::Pixmap::new(200, 300).unwrap();
        renderer.render(&mut doc, &mut pixmap, 1.0);
        let drop = slant_drop(&pixmap);
        assert!((drop - expected_drop(angle)).abs() <= 3.0,
            "oblique {angle}deg: drop {drop}, expected {}", expected_drop(angle));
    }
}

/// A dynamic `font-style` angle change on one document repaints the glyph at
/// the new angle.
#[test]
fn a_dynamic_oblique_angle_change_repaints_the_new_angle() {
    let mut renderer = ahem_renderer();
    let mut doc = renderer.load_html_vp(&slanted_glyph(14.0), 200.0, 300.0);
    let target = doc.get_element_by_id("t").unwrap();
    for angle in [14.0_f32, -45.0, 30.0] {
        doc.set_attribute(target, "style", &format!("font-style:oblique {angle}deg"));
        renderer.layout_engine().layout(&mut doc, 200.0);
        let mut pixmap = tiny_skia::Pixmap::new(200, 300).unwrap();
        renderer.render(&mut doc, &mut pixmap, 1.0);
        let drop = slant_drop(&pixmap);
        assert!((drop - expected_drop(angle)).abs() <= 3.0,
            "oblique {angle}deg after a style change: drop {drop}, expected {}", expected_drop(angle));
    }
}

/// The same for horizontal text, where the synthesized oblique shears the
/// inline axis: the glyph's top edge moves right by tan(angle) per pixel.
#[test]
fn a_reused_renderer_paints_each_documents_horizontal_oblique_angle() {
    let mut renderer = ahem_renderer();
    for angle in [14.0_f32, -30.0, 14.0] {
        let mut doc = renderer.load_html_vp(&format!("<style>body{{margin:0;background:white}}\
            div{{position:absolute;left:50px;top:100px;font:50px/1 Ahem;color:black;\
            font-style:oblique {angle}deg}}</style><div>A</div>"), 200.0, 300.0);
        let mut pixmap = tiny_skia::Pixmap::new(200, 300).unwrap();
        renderer.render(&mut doc, &mut pixmap, 1.0);
        let dark = |x: u32, y: u32| pixmap.pixel(x, y).unwrap().demultiply().red() < 128;
        let rows: Vec<u32> = (0..300).filter(|&y| (0..200).any(|x| dark(x, y))).collect();
        let left = |y: u32| (0..200).find(|&x| dark(x, y)).unwrap() as f32;
        let (top, bottom) = (rows[0] + 2, rows[rows.len() - 1] - 2);
        let shift = (left(top) - left(bottom)) * 50.0 / (bottom - top) as f32;
        assert!((shift - expected_drop(angle)).abs() <= 3.0,
            "oblique {angle}deg: shift {shift}, expected {}", expected_drop(angle));
    }
}

fn render_settled(html: &str, w: u32, h: u32) -> tiny_skia::Pixmap {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(html, w as f32);
    for _ in 0..400 {
        let idle = doc.images_in_flight.load(std::sync::atomic::Ordering::Acquire) == 0;
        let changed = doc.poll_pending_images();
        if changed { renderer.layout_engine().layout(&mut doc, w as f32); }
        if !changed && idle { break; }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let mut pixmap = tiny_skia::Pixmap::new(w, h).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    pixmap
}

fn rgb(pixmap: &tiny_skia::Pixmap, x: u32, y: u32) -> (u8, u8, u8) {
    let c = pixmap.pixel(x, y).unwrap().demultiply();
    (c.red(), c.green(), c.blue())
}

/// A blue-over-lime 2:1 SVG; `size` adds its width/height attributes.
fn two_to_one_svg(size: bool) -> String {
    let dims = if size { " width='16' height='8'" } else { "" };
    format!("data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' preserveAspectRatio='none'{dims} \
        viewBox='0 0 16 8'><rect width='16' height='4' fill='blue'/><rect y='4' width='16' height='4' fill='lime'/></svg>")
        .replace('#', "%23")
}

/// css-images-3 §5.5 (WPT css-images `object-fit-none-svg-003i`): an SVG
/// with a `viewBox` but no width or height has a natural ratio and no natural
/// size, so `object-fit: none` sizes it with the default sizing algorithm: a
/// contain fit of the content box (48×24 in a 48×32 box, centred), not its
/// 16×8 `viewBox`.
#[test]
fn object_fit_none_of_a_ratio_only_svg_is_a_contain_fit_of_the_box() {
    for fit in ["none", "scale-down", "contain"] {
        let pm = render_settled(&format!("<style>body{{margin:0;background:white}}\
            img{{display:block;width:48px;height:32px;object-fit:{fit}}}</style><img src=\"{}\">",
            two_to_one_svg(false)), 100, 100);
        assert_eq!(rgb(&pm, 24, 3), (255, 255, 255), "{fit}: the letterbox above");
        assert_eq!(rgb(&pm, 2, 6), (0, 0, 255), "{fit}: blue from the left edge");
        assert_eq!(rgb(&pm, 45, 25), (0, 255, 0), "{fit}: lime to the right edge");
        assert_eq!(rgb(&pm, 24, 29), (255, 255, 255), "{fit}: the letterbox below");
    }
    // With a natural size, `none` keeps it: 16×8 in the middle of the box.
    let pm = render_settled(&format!("<style>body{{margin:0;background:white}}\
        img{{display:block;width:48px;height:32px;object-fit:none}}</style><img src=\"{}\">",
        two_to_one_svg(true)), 100, 100);
    assert_eq!(rgb(&pm, 24, 13), (0, 0, 255));
    assert_eq!(rgb(&pm, 24, 18), (0, 255, 0));
    assert_eq!(rgb(&pm, 10, 13), (255, 255, 255));
}

/// css-images-3 §5.5 / HTML §4.8.9.1 (WPT css-images `object-fit-*-svg-*p`):
/// an SVG `<video poster>` is fitted with `object-fit` like an `<img>`; it
/// used to stretch over the whole content box.
#[test]
fn an_svg_video_poster_follows_object_fit() {
    let pm = render_settled(&format!("<style>body{{margin:0;background:white}}\
        video{{display:block;width:48px;height:32px;object-fit:contain;object-position:top}}</style>\
        <video poster=\"{}\"></video>", two_to_one_svg(true)), 100, 100);
    assert_eq!(rgb(&pm, 24, 2), (0, 0, 255), "blue at the top");
    assert_eq!(rgb(&pm, 24, 20), (0, 255, 0), "lime down to row 24");
    assert_eq!(rgb(&pm, 24, 28), (255, 255, 255), "below the 48×24 poster");
}

/// The root cause of the slant bug is general: a reused renderer told
/// documents apart only by `layout_generation`, which two documents of the
/// same shape share, so the second replayed the first one's display list.
#[test]
fn a_reused_renderer_repaints_a_same_shaped_second_document() {
    let mut renderer = crate::Renderer::new();
    for color in ["red", "lime", "blue"] {
        let mut doc = renderer.load_html_vp(&format!("<style>body{{margin:0;background:white}}\
            div{{width:20px;height:20px;background:{color}}}</style><div></div>"), 100.0, 100.0);
        let mut pixmap = tiny_skia::Pixmap::new(100, 100).unwrap();
        renderer.render(&mut doc, &mut pixmap, 1.0);
        let expected = match color { "red" => (255, 0, 0), "lime" => (0, 255, 0), _ => (0, 0, 255) };
        assert_eq!(rgb(&pixmap, 10, 10), expected, "{color}");
    }
}

/// The document check costs a steady page nothing: re-rendering an unchanged
/// document records no new display list, and a clone is another document.
#[test]
fn an_unchanged_document_keeps_its_cached_display_list() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_vp("<style>body{margin:0}div{width:20px;height:20px;background:lime}</style>\
        <div></div>", 100.0, 100.0);
    let mut pixmap = tiny_skia::Pixmap::new(100, 100).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    let records = renderer.animation_command_work_for_test()[1];
    for _ in 0..3 {
        renderer.render(&mut doc, &mut pixmap, 1.0);
    }
    assert_eq!(renderer.animation_command_work_for_test()[1], records, "no re-recording for the same document");
    assert_eq!(rgb(&pixmap, 10, 10), (0, 255, 0));
    let mut clone = doc.clone();
    assert_ne!(clone.document_serial, doc.document_serial);
    renderer.render(&mut clone, &mut pixmap, 1.0);
    assert_eq!(renderer.animation_command_work_for_test()[1], records + 1, "a clone is recorded afresh");
}

fn png_url(width: u32, height: u32, top: [u8; 4], bottom: [u8; 4]) -> String {
    use base64::Engine;
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_fn(width, height, |_, y| image::Rgba(if y < height / 2 { top } else { bottom }))
        .write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes.into_inner()))
}

/// css-images-5 `object-view-box`: initial `none`, `<basic-shape-rect>`
/// values kept as specified, invalid values dropped, and a CSSOM write of
/// `none` reads back `none`.
#[test]
fn object_view_box_computed_values_round_trip() {
    let mut doc = crate::parse_html("<style>#i{object-view-box:inset(10px 20%)}\
        #r{object-view-box:rect(50% 100% 100% 50%)} #x{object-view-box:xywh(25px 50px 25px 50px)}\
        #bad{object-view-box:inset(10px);object-view-box:circle(5px)} #inh{object-view-box:inherit}</style>\
        <div id=p style='object-view-box:inset(1px)'><div id=inh></div></div><img id=n><img id=i><img id=r><img id=x><img id=bad>");
    for (id, expected) in [("n", "none"), ("i", "inset(10px 20%)"), ("r", "rect(50% 100% 100% 50%)"),
        ("x", "xywh(25px 50px 25px 50px)"), ("bad", "inset(10px)"), ("inh", "inset(1px)")] {
        let node = doc.get_element_by_id(id).unwrap();
        assert_eq!(doc.computed_style_property(node, "object-view-box"), expected, "{id}");
    }
    assert!(crate::css::supports_condition_matches("(object-view-box: xywh(0 0 10px 10px))"));
    assert!(!crate::css::supports_condition_matches("(object-view-box: circle(5px))"));
    assert!(!crate::css::supports_condition_matches("(object-view-box: xywh(0 0 -10px 10px))"));
    let node = doc.get_element_by_id("i").unwrap();
    doc.set_style_property(node, "object-view-box", "none");
    assert_eq!(doc.computed_style_property(node, "object-view-box"), "none");
    let view_box = crate::css::property_defs::parse_object_view_box("rect(auto 50px 75% auto)").unwrap().unwrap();
    assert_eq!(view_box.rect(100.0, 80.0, 16.0, 16.0), Some((0.0, 0.0, 50.0, 60.0)));
    let empty = crate::css::property_defs::parse_object_view_box("inset(50px 0 50px 0)").unwrap().unwrap();
    assert_eq!(empty.rect(100.0, 100.0, 16.0, 16.0), None, "an empty view box is ignored");
}

/// css-images-5: the view box is the element's natural size (a 40×40 image
/// under `inset(20px 0 0 0)` lays out 40×20) and what `object-fit` fits; the
/// image is drawn around it at that scale, clipped to the content box.
#[test]
fn object_view_box_sets_the_natural_size_and_the_fitted_region() {
    let image = png_url(40, 40, [0, 0, 255, 255], [0, 255, 0, 255]);
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(&format!("<style>body{{margin:0;background:white}}\
        img{{display:block;object-view-box:inset(20px 0 0 0)}} #f{{width:80px;height:40px}}</style>\
        <img id=a src=\"{image}\"><img id=f src=\"{image}\">"), 200.0);
    for _ in 0..400 {
        let idle = doc.images_in_flight.load(std::sync::atomic::Ordering::Acquire) == 0;
        let changed = doc.poll_pending_images();
        if changed { renderer.layout_engine().layout(&mut doc, 200.0); }
        if !changed && idle { break; }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let rect = |doc: &crate::types::Document, id: &str| doc.find_webcore(doc.get_element_by_id(id).unwrap()).unwrap().layout.border_rect;
    let a = rect(&doc, "a");
    assert_eq!((a.w, a.h), (40.0, 20.0), "the view box is the natural size");
    let mut pm = tiny_skia::Pixmap::new(200, 100).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    // #a: only the lime lower half shows; #f (80×40, fill) scales it 2×.
    assert_eq!(rgb(&pm, 20, 2), (0, 255, 0));
    assert_eq!(rgb(&pm, 20, 18), (0, 255, 0));
    assert_eq!(rgb(&pm, 70, 22), (0, 255, 0), "#f top row is lime: the blue half is outside the view box");
    assert_eq!(rgb(&pm, 70, 58), (0, 255, 0));
    assert_eq!(rgb(&pm, 70, 62), (255, 255, 255), "nothing below #f");
}

/// css-images-4 §2.1/§2.6: `image(<color>)` paints a solid colour with no
/// natural size (so `background-size`/`-repeat` tile it like a gradient), and
/// a `cross-fade()` of colours paints their premultiplied weighted sum.
#[test]
fn image_color_and_colour_cross_fades_paint_solid_colours() {
    let pm = render_settled("<style>body{margin:0;background:white}div{width:40px;height:20px}\
        #a{background-image:image(rgb(0 128 0))}\
        #b{background-image:image(lime);background-size:10px 10px;background-repeat:no-repeat}\
        #c{background-image:image(lime), image(red)}\
        #d{background-image:cross-fade(50% #f00, #00f)}\
        #e{background-image:cross-fade(25% #00f, 25% #00f)}\
        #f{background-image:cross-fade(image(lime), lime)}\
        #g{background-image:image(\"bogus.png\", lime)}</style>\
        <div id=a></div><div id=b></div><div id=c></div><div id=d></div><div id=e></div><div id=f></div><div id=g></div>", 100, 160);
    assert_eq!(rgb(&pm, 20, 10), (0, 128, 0), "image(<color>)");
    assert_eq!(rgb(&pm, 5, 25), (0, 255, 0), "sized like a gradient");
    assert_eq!(rgb(&pm, 15, 25), (255, 255, 255), "not repeated");
    assert_eq!(rgb(&pm, 20, 50), (0, 255, 0), "the top layer covers");
    let (r, g, b) = rgb(&pm, 20, 70);
    assert!((r as i32 - 128).abs() <= 1 && g == 0 && (b as i32 - 128).abs() <= 1, "half red, half blue: {r} {g} {b}");
    let (r, g, b) = rgb(&pm, 20, 90);
    assert!((r as i32 - 128).abs() <= 1 && (g as i32 - 128).abs() <= 1 && b == 255, "50% blue over white: {r} {g} {b}");
    assert_eq!(rgb(&pm, 20, 110), (0, 255, 0), "image(<color>) inside cross-fade()");
    // css-images-5 §2.1 (images r3): the fallback colour paints while the
    // image is invalid, which a missing file is.
    assert_eq!(rgb(&pm, 20, 130), (0, 255, 0), "image(<src>, <color>) paints its fallback colour");
}

/// css-color-4 §6.4 (WPT css-images `color-stop-currentcolor`): an inherited
/// gradient keeps `currentcolor` stops as the keyword, so the child paints
/// them in its own `color`.
#[test]
fn inherited_gradients_resolve_currentcolor_stops_in_the_child() {
    let pm = render_settled("<style>body{margin:0;background:white}\
        #p{color:red;background:linear-gradient(currentcolor, currentcolor);width:40px;height:40px}\
        #c{color:lime;background:inherit;width:20px;height:20px}</style><div id=p><div id=c></div></div>", 100, 100);
    assert_eq!(rgb(&pm, 30, 30), (255, 0, 0), "the parent's own colour");
    assert_eq!(rgb(&pm, 10, 10), (0, 255, 0), "the child's colour");
}

/// The `background` shorthand takes `image()` and `cross-fade()` layers
/// (WPT css-images `image-color-basic`: `background: image(transparent) green`).
#[test]
fn the_background_shorthand_takes_image_and_cross_fade_layers() {
    let pm = render_settled("<style>body{margin:0;background:white}div{width:40px;height:20px}\
        #a{background:image(transparent) lime}#b{background:red;background:cross-fade(image(lime), lime) no-repeat}</style>\
        <div id=a></div><div id=b></div>", 100, 100);
    assert_eq!(rgb(&pm, 20, 10), (0, 255, 0));
    assert_eq!(rgb(&pm, 20, 30), (0, 255, 0));
}

/// WPT css-images `object-position-svg-001`: an SVG raster offset by a
/// fraction of a pixel (13% of 10px of free space) lands on the pixel grid,
/// rounding half up, like the background tile of the reference.
#[test]
fn a_fractionally_positioned_svg_image_lands_on_the_pixel_grid() {
    let pm = render_settled(&format!("<style>body{{margin:0;background:white}}\
        img{{display:block;width:20px;height:20px;object-fit:contain;object-position:50% 13%}}</style>\
        <img src=\"{}\">", two_to_one_svg(true)), 100, 100);
    assert_eq!(rgb(&pm, 10, 0), (255, 255, 255));
    assert_eq!(rgb(&pm, 10, 1), (0, 0, 255), "starts on row 1 (1.3 rounds to 1)");
    assert_eq!(rgb(&pm, 10, 10), (0, 255, 0));
    assert_eq!(rgb(&pm, 10, 11), (255, 255, 255));
}

/// css-values-4 `<position>` in `circle()`/`ellipse()` takes one, two or four
/// values, never the legacy three-value form; css-shapes-2 arc flags appear
/// at most once (WPT css-shapes `shape-outside-invalid-position`,
/// `shape-outside-shape-invalid`).
#[test]
fn basic_shape_positions_and_arc_flags_are_strict() {
    let valid = crate::css::shape::valid_basic_shape;
    for value in ["circle(at center left 1px)", "circle(at right 3% center)", "circle(at left 4px top)",
        "ellipse(at right top 5px)", "ellipse(at bottom right 8%)", "ellipse(at bottom 6% center)",
        "shape(from 20px 40px, arc by 20px 20px of 10% 20% small large)",
        "shape(from 20px 40px, arc by 20px 20px of 10% 20% cw ccw)",
        "shape(from 20px 40px, arc by 20px 20px of 10% rotate 10deg rotate 20deg)"] {
        assert!(!valid(value), "{value}");
    }
    for value in ["circle(at center)", "circle(at 10px)", "circle(at left top)", "circle(at top left)",
        "circle(at 10% 20px)", "circle(at left 10px top 20%)", "ellipse(at bottom 5px right 3%)",
        "circle(at center bottom)", "circle(5px)",
        "shape(from 20px 40px, arc by 20px 20px of 10% 20% large cw rotate 10deg)"] {
        assert!(valid(value), "{value}");
    }
}

/// css-images-4 §2.1/§2.6: `image(<color>)` and a colour `cross-fade()` read
/// back in their own form with colours computed (WPT css-images
/// `parsing/image-function-computed`, `cross-fade-computed-value`); the
/// two-stop gradient they paint as never reaches the CSSOM. Shorthand,
/// multi-layer and inherited values keep the form; a later gradient does not.
#[test]
fn image_color_and_cross_fade_read_back_in_their_own_form() {
    let mut doc = crate::parse_html("<style>div{color:red}\
        #a{background-image:image(red)} #b{background-image:image(rgba(0, 128, 255, 0.5))}\
        #c{background-image:image(transparent)} #d{background-image:image(currentcolor)}\
        #e{background-image:image(rgba(0, 0, 255, 0.5)), linear-gradient(red, blue)}\
        #f{background-image:cross-fade(50% red, 50% green)} #g{background-image:cross-fade(image(green), red)}\
        #h{background:image(lime) no-repeat} #i{background-image:linear-gradient(red, red)}</style>\
        <div id=a><div id=inh style='color:lime;background-image:inherit'></div></div>\
        <div id=b></div><div id=c></div><div id=d></div><div id=e></div><div id=f></div>\
        <div id=g></div><div id=h></div><div id=i></div><div id=s style='background-image:image(red)'></div>");
    for (id, expected) in [
        ("a", "image(rgb(255, 0, 0))"),
        ("b", "image(rgba(0, 128, 255, 0.5))"),
        ("c", "image(rgba(0, 0, 0, 0))"),
        ("d", "image(rgb(255, 0, 0))"),
        ("inh", "image(rgb(255, 0, 0))"),
        ("e", "image(rgba(0, 0, 255, 0.5)), linear-gradient(rgb(255, 0, 0), rgb(0, 0, 255))"),
        ("f", "cross-fade(rgb(255, 0, 0) 50%, rgb(0, 128, 0) 50%)"),
        ("g", "cross-fade(image(rgb(0, 128, 0)), rgb(255, 0, 0))"),
        ("h", "image(rgb(0, 255, 0))"),
        ("i", "linear-gradient(rgb(255, 0, 0), rgb(255, 0, 0))"),
        ("s", "image(rgb(255, 0, 0))"),
    ] {
        let node = doc.get_element_by_id(id).unwrap();
        assert_eq!(doc.computed_style_property(node, "background-image"), expected, "{id}");
    }
    let node = doc.get_element_by_id("s").unwrap();
    assert!(doc.style_css_text(node).contains("background-image: image("), "{}", doc.style_css_text(node));
    assert!(!doc.style_css_text(node).contains("gradient"), "{}", doc.style_css_text(node));
    doc.set_style_property(node, "background-image", "linear-gradient(blue, blue)");
    assert_eq!(doc.computed_style_property(node, "background-image"),
        "linear-gradient(rgb(0, 0, 255), rgb(0, 0, 255))", "a later gradient drops the image() form");
}
