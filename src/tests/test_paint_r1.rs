//! Paint r1 (2026-11-19): synthesized slant of upright vertical glyphs,
//! and other leftovers of the paint, image-set and text-decoration rows.

fn ahem_renderer() -> crate::Renderer {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    let _ = fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf"));
    crate::Renderer::from_font_system(fonts)
}

/// The topmost and bottommost dark rows of column `x`.
fn ink_rows(pixmap: &tiny_skia::Pixmap, x: u32) -> Option<(u32, u32)> {
    let dark = |y: u32| pixmap.pixel(x, y).unwrap().demultiply().red() < 128;
    let rows: Vec<u32> = (0..pixmap.height()).filter(|&y| dark(y)).collect();
    Some((*rows.first()?, *rows.last()?))
}

/// csswg-drafts#2869 (WPT css-fonts `test-synthetic-italic-2/-3`): a
/// synthesized oblique of a glyph set upright in vertical text shears its
/// block axis, `skewY(angle)` about the glyph's centre, so its right edge
/// drops by `tan(angle)` times its width; the horizontal skew of sideways
/// text would keep the top edge level.
#[test]
fn synthetic_oblique_of_upright_vertical_glyphs_shears_the_block_axis() {
    for (angle, expected) in [(14.0_f32, 50.0 * 14.0_f32.to_radians().tan()), (-45.0, -50.0)] {
        let mut renderer = ahem_renderer();
        let mut doc = renderer.load_html_vp(&format!("<style>body{{margin:0;background:white}}\
            div{{position:absolute;left:50px;top:100px;font:50px/1 Ahem;writing-mode:vertical-rl;\
            text-orientation:upright;color:black;font-style:oblique {angle}deg}}</style><div>A</div>"), 200.0, 300.0);
        let mut pixmap = tiny_skia::Pixmap::new(200, 300).unwrap();
        renderer.render(&mut doc, &mut pixmap, 1.0);
        let columns: Vec<u32> = (0..200).filter(|&x| ink_rows(&pixmap, x).is_some()).collect();
        let (left, right) = (columns[0], *columns.last().unwrap());
        assert!((48..=52).contains(&(right - left + 1)), "{angle}deg: the cell keeps its width: {left}..{right}");
        let (top_left, bottom_left) = ink_rows(&pixmap, left + 2).unwrap();
        let (top_right, bottom_right) = ink_rows(&pixmap, right - 2).unwrap();
        let drop = top_right as f32 - top_left as f32;
        let span = (right - left - 4) as f32 / 50.0;
        assert!((drop - expected * span).abs() <= 2.0,
            "{angle}deg: the top edge drops {drop}px across the glyph, expected {}", expected * span);
        assert!(((bottom_right as f32 - bottom_left as f32) - drop).abs() <= 2.0, "{angle}deg: sheared, not rotated");
        // The shear pivots on the glyph's centre: its middle column is not moved.
        let (top_mid, _) = ink_rows(&pixmap, (left + right) / 2).unwrap();
        assert!((top_mid as f32 - 100.0).abs() <= 2.0, "{angle}deg: centre column top {top_mid}");
    }
}

fn png_url(width: u32, height: u32, rgba: [u8; 4]) -> String {
    use base64::Engine;
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(width, height, image::Rgba(rgba))
        .write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes.into_inner()))
}

fn render_with_images(html: &str, w: u32, h: u32) -> tiny_skia::Pixmap {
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

/// WPT css-backgrounds `subpixel-position-center.tentative` (Chrome 157
/// agrees): an image tile is placed from the exact positioning area and
/// snapped on its own. Both images are centred at (68.25, 70) although one
/// box starts at 43.75px and the other at 17.5px, so the green one covers
/// the red one: rows 70..=104, columns 68..=106. The box's own pixel snap
/// (17.5 → 18) used to move the green tile to row 71.
#[test]
fn image_tiles_are_snapped_from_the_exact_positioning_area() {
    let (red, green) = (png_url(10, 10, [255, 0, 0, 255]), png_url(10, 10, [0, 255, 0, 255]));
    let pm = render_with_images(&format!("<style>body{{margin:0;background:white}}\
        div{{position:absolute;background-repeat:no-repeat;background-position:center;background-size:38.5px 35px}}\
        #a{{background-image:url({red});width:87.5px;height:87.5px;left:43.75px;top:43.75px}}\
        #b{{background-image:url({green});width:140px;height:140px;left:17.5px;top:17.5px}}\
        </style><div id=a></div><div id=b></div>"), 200, 200);
    let px = |x: u32, y: u32| { let c = pm.pixel(x, y).unwrap().demultiply(); (c.red(), c.green(), c.blue()) };
    for (x, y) in [(80, 70), (80, 104), (68, 80), (106, 80)] {
        assert_eq!(px(x, y), (0, 255, 0), "green at ({x},{y})");
    }
    for (x, y) in [(80, 69), (80, 105), (67, 80), (107, 80)] {
        assert_eq!(px(x, y), (255, 255, 255), "no red fringe at ({x},{y})");
    }
}

/// css-images-4 §4.2 through the non-streaming document path
/// (`Renderer::load_html` + `Document::poll_pending_images`): changing the
/// document's `device_pixel_ratio` re-selects an `image-set()` background and
/// decodes the denser option on the next poll, with its resolution.
#[test]
fn non_streaming_documents_reselect_image_sets_after_a_dpr_change() {
    let (one, two) = (png_url(4, 4, [255, 0, 0, 255]), png_url(8, 8, [0, 255, 0, 255]));
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(&format!("<div id=t style='width:40px;height:40px;\
        background-image:image-set(url({one}) 1x, url({two}) 2x)'></div>"), 200.0);
    let settle = |doc: &mut crate::types::Document| for _ in 0..400 {
        let idle = doc.images_in_flight.load(std::sync::atomic::Ordering::Acquire) == 0;
        let changed = doc.poll_pending_images();
        if !changed && idle { break; }
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    settle(&mut doc);
    let decoded = |doc: &crate::types::Document| {
        let node = doc.find_webcore(doc.get_element_by_id("t").unwrap()).unwrap();
        (node.bg_image_width, node.bg_image_resolution)
    };
    assert_eq!(decoded(&doc), (4, 1.0), "the 1x option at DPR 1");
    assert!(crate::set_document_device_pixel_ratio(&mut doc, 2.0));
    settle(&mut doc);
    assert_eq!(decoded(&doc), (8, 2.0), "the 2x option after the DPR change");
    // At a 2x backing scale the 8px option tiles the 40px box as 4px CSS
    // tiles: 80 device pixels of green, as Chrome paints it with
    // `--force-device-scale-factor=2`.
    renderer.layout_engine().layout(&mut doc, 200.0);
    let mut pixmap = tiny_skia::Pixmap::new(400, 200).unwrap();
    renderer.render(&mut doc, &mut pixmap, 2.0);
    let px = |x: u32, y: u32| { let c = pixmap.pixel(x, y).unwrap().demultiply(); (c.red(), c.green(), c.blue()) };
    let origin = { let node = doc.find_webcore(doc.get_element_by_id("t").unwrap()).unwrap();
        (node.layout.border_rect.x * 2.0) as u32 };
    for (x, y) in [(origin + 1, 17), (origin + 78, 94)] {
        assert_eq!(px(x, y), (0, 255, 0), "device pixel ({x},{y})");
    }
}

/// `FontSynthesis::upright_oblique` makes the text command's fields 8 bytes
/// wider (192 -> 200), but the text variants are far from `PaintCmd`'s
/// widest, so the paint command keeps its size (576 bytes).
#[test]
fn upright_oblique_flag_does_not_grow_text_commands() {
    use crate::renderer::display_list::{NormalTextSelection, PaintCmd, TextDecoration};
    #[allow(dead_code)]
    struct Fields<S> {
        synthesis: S, features: Option<std::sync::Arc<cosmic_text::FontFeatures>>,
        selection: Option<NormalTextSelection>, x: f32, y: f32, text: String, family: String,
        size: f32, weight: u16, style: u8, stretch: f32, line_height: f32, color: crate::types::Color,
        decoration: TextDecoration, letter: f32, word: f32, small_caps: bool,
    }
    // 6 bytes since `FontSynthesis::size_adjust` (a one-byte
    // `Option<SizeAdjustMetric>`, text r2 2026-11-19).
    assert_eq!(std::mem::size_of::<webcanvas::fonts::FontSynthesis>(), 6);
    let (with_flag, without) = (std::mem::size_of::<Fields<webcanvas::fonts::FontSynthesis>>(),
        std::mem::size_of::<Fields<[u8; 4]>>());
    eprintln!("PaintCmd {} bytes; text fields {with_flag} (4-byte synthesis: {without})",
        std::mem::size_of::<PaintCmd>());
    assert!(with_flag <= without + 8);
    assert!(with_flag + 16 < std::mem::size_of::<PaintCmd>(), "the text variants are not the widest");
    // `NormalTextSelection::phase` (paint r4) fits in the text variant.
    assert_eq!(std::mem::size_of::<PaintCmd>(), 576);
}
