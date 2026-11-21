// Paint conformance checks against Chrome 154 probes: clip-path, borders,
// gradients, shadows and masks.

use crate::renderer::Renderer;
use tiny_skia::Pixmap;

fn render(html: &str, width: f32, height: f32, scale: f32) -> Pixmap {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, width, height);
    if scale != 1.0 {
        // The device pixel ratio is part of the computed style (border
        // widths snap to device pixels), as when a frame sets it.
        doc.device_pixel_ratio = scale;
        renderer.layout_engine().invalidate_cascade();
        renderer.layout_engine().layout(&mut doc, width);
    }
    let mut pixels = Pixmap::new((width * scale) as u32, (height * scale) as u32).unwrap();
    renderer.render(&mut doc, &mut pixels, scale);
    pixels
}

/// Developer aid: `PAINT3_HTML=file PAINT3_OUT=png [PAINT3_W/H/SCALE]` renders a
/// fixture for side-by-side comparison with a Chrome screenshot.
#[test]
fn paint3_dump_fixture() {
    let (Ok(path), Ok(out)) = (std::env::var("PAINT3_HTML"), std::env::var("PAINT3_OUT")) else {
        return;
    };
    let number = |name: &str, default: f32| {
        std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
    };
    let html = std::fs::read_to_string(path).unwrap();
    let scale = number("PAINT3_SCALE", 1.0);
    let pixels = render(&html, number("PAINT3_W", 400.0), number("PAINT3_H", 300.0), scale);
    pixels.save_png(out).unwrap();
}

#[test]
fn inline_clip_margin_shorthands_expand_into_their_longhands() {
    let mut doc = crate::html::parse_html("<div id=a></div>");
    let a = doc.get_element_by_id("a").unwrap();
    doc.set_style_property(a, "overflow-clip-margin", "content-box 4px");
    for side in ["top", "right", "bottom", "left"] {
        let name = format!("overflow-clip-margin-{side}");
        assert_eq!(doc.get_style_property(a, &name).as_deref(), Some("content-box 4px"), "{name}");
    }
    assert_eq!(doc.get_style_property(a, "overflow-clip-margin").as_deref(), Some("content-box 4px"));
    doc.set_style_property(a, "overflow-clip-margin-left", "0");
    assert_eq!(doc.get_style_property(a, "overflow-clip-margin-left").as_deref(), Some("0px"));
    // Sides that differ cannot be represented by the shorthand.
    assert_eq!(doc.get_style_property(a, "overflow-clip-margin").unwrap_or_default(), "");
    doc.set_style_property(a, "overflow-clip-margin-inline", "2px");
    assert_eq!(doc.get_style_property(a, "overflow-clip-margin-inline-start").as_deref(), Some("2px"));
    assert_eq!(doc.get_style_property(a, "overflow-clip-margin-inline-end").as_deref(), Some("2px"));
    assert_eq!(doc.get_style_property(a, "overflow-clip-margin-inline").as_deref(), Some("2px"));
    // The expanded declarations still drive the cascade.
    let mut doc = crate::html::parse_html("<div id=a style=\"overflow-clip-margin:6px\"></div>");
    let a = doc.get_element_by_id("a").unwrap();
    assert_eq!(doc.get_style_property(a, "overflow-clip-margin-bottom").as_deref(), Some("6px"));
    let mut engine = crate::layout::LayoutEngine::new();
    engine.layout(&mut doc, 600.0);
    assert_eq!(doc.computed_style_property_current(a, "overflow-clip-margin-top"), "6px");
}

/// Developer aid: `PAINT3_SUPPORTS=file PAINT3_OUT=txt` answers `prop: value`
/// lines like `CSS.supports(prop, value)`.
#[test]
fn paint3_supports_probe() {
    let (Ok(path), Ok(out)) = (std::env::var("PAINT3_SUPPORTS"), std::env::var("PAINT3_OUT")) else {
        return;
    };
    let mut result = String::new();
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let line = line.split(" => ").next().unwrap_or(line);
        let Some((property, value)) = line.split_once(": ") else { continue };
        let verdict = crate::css::parser::declaration_is_valid(property, value);
        result.push_str(&format!("{property}: {value} => {verdict}\n"));
    }
    std::fs::write(out, result).unwrap();
}

#[test]
fn mask_grammar_matches_chrome_feature_queries() {
    // Chrome 154 `CSS.supports` verdicts. Three-value positions follow
    // css-masking-1 `<position>` in the shorthand too, where Chrome accepts
    // them; `image()`/`paint()` sources are not implemented.
    let valid = [
        "mask: none",
        "mask: url(a.png)",
        "mask: linear-gradient(red,blue)",
        "mask: url(a.png) no-repeat",
        "mask: url(a.png) center / 10px 20px",
        "mask: url(a.png) 10px 10px / cover repeat-x border-box padding-box add luminance",
        "mask: url(a.png), none",
        "mask: none, linear-gradient(red,blue) round space alpha",
        "mask: url(a.png) border-box",
        "mask: url(a.png) fill-box view-box",
        "mask: url(a.png) no-clip",
        "mask: url(a.png) no-clip border-box",
        "mask: url(a.png) left 10px top 5px",
        "mask-image: none",
        "mask-image: none, none",
        "mask-image: url(a)",
        "mask-image: image-set(url(a) 1x)",
        "mask-image: linear-gradient(red)",
        "mask-size: auto",
        "mask-size: 10px",
        "mask-size: 10px auto",
        "mask-size: cover",
        "mask-size: contain",
        "mask-size: 10% 20%",
        "mask-size: 10px, cover",
        "mask-position: center",
        "mask-position: left 10px",
        "mask-position: left 10px top 5px",
        "mask-position: top left",
        "mask-position: 10px, 20px",
        "mask-repeat: repeat-x",
        "mask-repeat: round space",
        "mask-repeat: no-repeat, repeat",
        "mask-clip: border-box",
        "mask-clip: no-clip",
        "mask-clip: fill-box",
        "mask-clip: view-box",
        "mask-clip: stroke-box",
        "mask-clip: border-box, no-clip",
        "mask-origin: border-box",
        "mask-origin: fill-box",
        "mask-origin: view-box",
        "mask-origin: content-box, fill-box",
        "mask-composite: add",
        "mask-composite: subtract",
        "mask-composite: intersect",
        "mask-composite: exclude",
        "mask-composite: add, exclude",
        "mask-mode: alpha",
        "mask-mode: luminance",
        "mask-mode: match-source",
        "mask-mode: alpha, luminance",
        "mask-type: alpha",
        "mask-type: luminance",
    ];
    let invalid = [
        "mask: url(a.png) / 10px",
        "mask: url(a.png) center / ",
        "mask: url(a.png) intersect exclude",
        "mask: url(a.png) border-box content-box margin-box",
        "mask: url(a.png) alpha luminance",
        "mask: red",
        "mask: url(a.png),",
        "mask: 1px 2px 3px 4px 5px",
        "mask: url(a.png) center center center",
        "mask: url(a.png) repeat repeat repeat",
        "mask: auto",
        "mask: initial, none",
        "mask-image: url(a), ,url(b)",
        "mask-image: cross-fade(url(a), url(b))",
        "mask-image: element(#a)",
        "mask-image: red",
        "mask-image: linear-gradient()",
        "mask-size: cover contain",
        "mask-size: -1px",
        "mask-size: auto auto auto",
        "mask-size: cover 10px",
        "mask-position: center center center",
        "mask-position: 10px 20px 30px",
        "mask-position: right 10% bottom",
        "mask-position: left right",
        "mask-position: x-start",
        "mask-repeat: repeat-x repeat",
        "mask-repeat: repeat repeat repeat",
        "mask-repeat: space-x",
        "mask-clip: text",
        "mask-clip: margin-box",
        "mask-clip: padding-box padding-box",
        "mask-origin: no-clip",
        "mask-origin: margin-box",
        "mask-composite: xor",
        "mask-composite: add add",
        "mask-mode: auto",
        "mask-mode: alpha alpha",
        "mask-type: match-source",
        "mask-type: alpha, luminance",
        "mask: url(a.png) left 10px top",
        "mask-position: left 10px top",
        "mask-position: center top 5px",
    ];
    for declaration in valid {
        let (property, value) = declaration.split_once(": ").unwrap();
        assert!(crate::css::parser::declaration_is_valid(property, value), "{declaration}");
    }
    for declaration in invalid {
        let (property, value) = declaration.split_once(": ").unwrap();
        assert!(!crate::css::parser::declaration_is_valid(property, value), "{declaration}");
    }
}

fn rgb(pixels: &Pixmap, x: u32, y: u32) -> (u8, u8, u8) {
    let p = pixels.pixel(x, y).unwrap().demultiply();
    (p.red(), p.green(), p.blue())
}

fn near(actual: (u8, u8, u8), expected: (u8, u8, u8), tolerance: i32) -> bool {
    (actual.0 as i32 - expected.0 as i32).abs() <= tolerance
        && (actual.1 as i32 - expected.1 as i32).abs() <= tolerance
        && (actual.2 as i32 - expected.2 as i32).abs() <= tolerance
}

#[test]
fn first_box_shadow_paints_on_top() {
    // css-backgrounds-3 §6.1; Chrome 154 shows the translucent black ring
    // over the wider orange one: rgb(127,85,0), then plain orange.
    let html = "<style>body{margin:0;background:#fff}#s{position:absolute;left:30px;top:30px;\
        width:40px;height:40px;background:#fff;box-shadow:0 0 0 8px rgba(0,0,0,.5),\
        0 0 0 16px #fa0}</style><div id=s></div>";
    for scale in [1.0, 2.0] {
        let pixels = render(html, 120.0, 100.0, scale);
        let at = |x: f32, y: f32| rgb(&pixels, (x * scale) as u32, (y * scale) as u32);
        assert!(near(at(26.0, 50.0), (127, 85, 0), 3), "inner ring at {scale}: {:?}", at(26.0, 50.0));
        assert!(near(at(50.0, 26.0), (127, 85, 0), 3), "inner ring at {scale}");
        assert_eq!(at(18.0, 50.0), (255, 170, 0), "outer ring at {scale}");
    }
}

#[test]
fn ellipse_clip_resolves_each_radius_on_its_own_axis() {
    // `ellipse(closest-side farthest-side at 30% 40%)` on 80x60: rx 24, ry 36
    // around (24, 24). Chrome 154 probes inside/outside.
    let html = "<style>body{margin:0;background:#fff}#e{position:absolute;left:120px;top:10px;\
        width:80px;height:60px;background:#06c;\
        clip-path:ellipse(closest-side farthest-side at 30% 40%)}</style><div id=e></div>";
    for scale in [1.0, 2.0] {
        let pixels = render(html, 220.0, 90.0, scale);
        let at = |x: f32, y: f32| rgb(&pixels, (x * scale) as u32, (y * scale) as u32);
        for (x, y) in [(124.0, 20.0), (160.0, 40.0), (145.0, 12.0), (145.0, 68.0)] {
            assert_eq!(at(x, y), (0, 102, 204), "inside ({x},{y}) at {scale}");
        }
        for (x, y) in [(172.0, 40.0), (122.0, 12.0), (121.0, 60.0), (166.0, 15.0), (166.0, 60.0)] {
            assert_eq!(at(x, y), (255, 255, 255), "outside ({x},{y}) at {scale}");
        }
    }
    for value in ["ellipse(closest-side farthest-side)", "ellipse(10px farthest-side)",
        "ellipse(10px 20%)",
        // css-shapes-1 takes css-images' `<radial-size>`: corner keywords per
        // axis are valid (csswg#14010; WPT `ellipse-function-valid`).
        "ellipse(closest-corner closest-side)", "ellipse(farthest-corner farthest-corner)"] {
        assert!(crate::css::parser::declaration_is_valid("clip-path", value), "{value}");
    }
    for value in ["ellipse(closest-corner)", "ellipse(farthest-side)"] {
        assert!(!crate::css::parser::declaration_is_valid("clip-path", value), "{value}");
    }
}

#[test]
fn border_image_space_without_a_whole_tile_paints_nothing() {
    // The 120x80 gradient sliced at 10 and scaled by 1.5 gives 150px edge
    // tiles: no whole tile fits the 90px edge or the center, so Chrome 154
    // paints only the corners.
    let html = "<style>body{margin:0;background:#fff}#b{position:absolute;left:20px;top:10px;\
        width:90px;height:50px;border:15px solid #ccc;\
        border-image:radial-gradient(circle,#0a0,#00f) 10 fill space}</style><div id=b></div>";
    let pixels = render(html, 160.0, 100.0, 1.0);
    for (x, y) in [(65, 45), (25, 40), (65, 15), (65, 75), (130, 40)] {
        assert_eq!(rgb(&pixels, x, y), (255, 255, 255), "({x},{y})");
    }
    let corner = rgb(&pixels, 22, 12);
    assert!(corner.2 > 200 && corner.0 < 30, "corner {corner:?}");
}

#[test]
fn collapsed_border_junctions_join_like_chrome() {
    // Chrome 154 pixel map: the strongest edge at each grid-line junction
    // covers the joint (half the widest crossing edge past the line); every
    // other edge stops where the joint begins; an exact tie between two sides
    // of one cell goes to the horizontal edge; a lone 3px edge centred on a
    // half pixel covers whole pixels.
    let html = "<style>body{margin:0;background:#fff}table{border-collapse:collapse;position:absolute;\
        left:20px;top:120px}td{width:30px;height:20px;padding:0}</style><table><tr>\
        <td style=\"border-top:10px solid red;border-left:4px solid blue\"></td>\
        <td style=\"border-top:4px solid green;border-left:10px solid purple\"></td></tr><tr>\
        <td style=\"border-left:6px solid #fa0;border-top:6px solid #0aa\"></td>\
        <td style=\"border:3px solid #000\"></td></tr></table>";
    let pixels = render(html, 120.0, 200.0, 1.0);
    let (red, blue, green, purple) = ((255, 0, 0), (0, 0, 255), (0, 128, 0), (128, 0, 128));
    let (orange, cyan, black, white) = ((255, 170, 0), (0, 170, 170), (0, 0, 0), (255, 255, 255));
    for (x, y, expected) in [
        (21, 120, red), (21, 129, red), (21, 130, blue), (64, 120, red), (64, 129, red),
        (65, 125, green), (55, 130, purple), (64, 154, purple), (54, 152, cyan), (55, 152, purple),
        (65, 153, black), (20, 152, cyan), (21, 155, cyan), (21, 156, orange), (25, 175, orange),
        (59, 160, black), (61, 160, black), (58, 160, white), (62, 160, white), (60, 156, black),
        (60, 155, purple), (94, 155, black), (96, 160, black), (97, 160, white), (65, 152, black),
        (65, 151, white), (70, 177, black), (70, 178, white), (94, 126, green), (95, 126, white),
    ] {
        assert_eq!(rgb(&pixels, x, y), expected, "({x},{y})");
    }
}

fn pattern_rows(sides: &[(f32, f32, &str)], scale: f32) -> Vec<String> {
    let mut html = String::from("<style>body{margin:0;background:#fff}div{position:absolute;left:0;height:6px}</style>");
    for (index, (length, width, style)) in sides.iter().enumerate() {
        html.push_str(&format!("<div style=\"top:{}px;width:{length}px;border-top:{width}px {style} #000\"></div>",
            index * 10 + 2));
    }
    let pixels = render(&html, 200.0, sides.len() as f32 * 10.0 + 10.0, scale);
    sides.iter().enumerate().map(|(index, (length, _, _))| {
        let y = ((index * 10 + 2) as f32 * scale) as u32;
        (0..(length * scale) as u32).map(|x| {
            let p = pixels.pixel(x, y).unwrap().demultiply();
            if p.red() < 128 { '#' } else { '.' }
        }).collect()
    }).collect()
}

#[test]
fn thin_dots_and_dash_ratios_follow_device_pixels_like_chrome() {
    // Chrome 154 at 2x: a 1px dotted side has 2x2 device-pixel square dots in
    // whole pixels, 1.5px dotted 3px dots; a 1.5px dashed side already uses
    // the 2w/1w dash ratio of a 3-device-pixel border.
    let rows = pattern_rows(&[(20.0, 1.0, "dotted"), (21.0, 1.0, "dotted"), (30.0, 1.0, "dotted"),
        (41.0, 1.0, "dotted"), (31.0, 1.5, "dotted"), (30.0, 1.5, "dashed"), (40.0, 2.0, "dashed"),
        (21.0, 1.0, "dashed"), (23.0, 1.0, "dashed")], 2.0);
    let expected = [
        "##.##..##..##..##..##..##..##..##..##.##",
        "##..##..##..##..##..##..##..##..##..##..##",
        "##.##..##..##..##..##..##..##..##..##..##..##..##..##..##.##",
        "##..##..##..##..##..##..##..##..##..##..##..##..##..##..##..##..##..##..##..##..##",
        "###..###...###...###...###...###...###...###...###...###...###",
        "######...######...######...######...######...######...######",
        "########....########....########....########....########....########....########",
        "######...######...######...######...######",
        "######....######....######....######....######",
    ];
    for (row, expected) in rows.iter().zip(expected) {
        assert_eq!(row, expected);
    }
    // 1x, 2px and 3px dots: end dots plus interior dots one dot apart.
    let rows = pattern_rows(&[(20.0, 2.0, "dotted"), (19.0, 2.0, "dotted"), (17.0, 3.0, "dotted"),
        (19.0, 3.0, "dotted"), (41.0, 2.0, "dotted")], 1.0);
    let expected = ["##.##..##..##..##.##", "##...##..##..##..##", "###....###....###",
        "###..###...###..###", "##.##..##..##..##..##..##..##..##..##..##"];
    for (row, expected) in rows.iter().zip(expected) {
        assert_eq!(row, expected);
    }
}

#[test]
fn clip_path_round_radii_and_lone_moveto_paths_follow_chrome() {
    // Chrome 154 `CSS.supports('clip-path', …)`.
    for value in ["path(nonzero,\"M0 0\")", "path(\"M 3 4\")", "inset(1px round 0 2px)"] {
        assert!(crate::css::parser::declaration_is_valid("clip-path", value), "{value}");
    }
    for value in ["inset(1px round -2px)", "inset(1px round 2px / -1px)", "path(\"\")",
        "path(\"M 0 0 X\")"] {
        assert!(!crate::css::parser::declaration_is_valid("clip-path", value), "{value}");
    }
    // A lone moveto has no area: the element is clipped away entirely.
    let pixels = render("<style>body{margin:0;background:#fff}div{width:40px;height:40px;\
        background:#06c;clip-path:path('M10 10')}</style><div></div>", 60.0, 60.0, 1.0);
    assert_eq!(rgb(&pixels, 20, 20), (255, 255, 255));
}

#[test]
fn fractional_border_image_tiles_leave_no_seams() {
    // `border-width: 7.5px 10.3px` with `repeat` tiles: Chrome 154 shows pure
    // red-to-blue bands (green 0); antialiased abutting patch edges used to
    // blend the backdrop into light seams (green up to 48).
    let html = "<style>body{margin:0;background:#fff}#b{position:absolute;left:150px;top:110px;\
        width:90px;height:50px;border:solid #ccc;border-width:7.5px 10.3px;\
        border-image:linear-gradient(red,blue) 10 repeat}</style><div id=b></div>";
    for scale in [1.0, 2.0] {
        let pixels = render(html, 300.0, 200.0, scale);
        let mut worst = 0;
        for (x0, x1, y0, y1) in [(151.0, 259.0, 111.0, 116.0), (151.0, 159.0, 119.0, 157.0)] {
            let mut y = y0;
            while y < y1 {
                let mut x = x0;
                while x < x1 {
                    worst = worst.max(rgb(&pixels, (x * scale) as u32, (y * scale) as u32).1);
                    x += 0.5;
                }
                y += 0.5;
            }
        }
        assert!(worst < 8, "seam green {worst} at {scale}");
    }
}

#[test]
fn gradient_missing_components_and_color_spaces_match_chrome_samples() {
    // Chrome 154 pixels at x = 1, 25, 50, 75, 98 of 100px gradients: `none`
    // components take the other stop's value, legacy hsl/hwb/lch/color()
    // sources convert before interpolating, and xyz/srgb-linear agree.
    let gradients: [(&str, [(u8, u8, u8); 5]); 10] = [
        ("linear-gradient(to right in oklch,oklch(0.7 none 30),oklch(0.7 0.12 200))",
            [(223, 129, 110), (203, 146, 64), (155, 167, 73), (83, 181, 130), (0, 180, 184)]),
        ("linear-gradient(to right in oklch,oklch(0.7 0.12 none),oklch(0.6 0.1 250))",
            [(97, 163, 230), (93, 156, 219), (87, 147, 207), (84, 140, 197), (79, 132, 186)]),
        ("linear-gradient(to right in srgb,rgb(none 200 50),rgb(20 none 200))",
            [(20, 200, 53), (20, 200, 89), (20, 200, 125), (20, 200, 164), (20, 200, 197)]),
        ("linear-gradient(to right in hsl,hsl(none 80% 50%),hsl(120 none 50%))",
            [(26, 230, 26), (26, 230, 26), (25, 229, 25), (26, 230, 26), (25, 229, 25)]),
        ("linear-gradient(to right in lab,lab(60 none 20),lab(40 30 -40))",
            [(200, 123, 112), (181, 111, 125), (160, 98, 137), (140, 88, 150), (116, 77, 159)]),
        ("linear-gradient(to right,hsl(200 60% 40%),hwb(30 10% 20%))",
            [(44, 123, 162), (83, 121, 129), (123, 118, 93), (164, 117, 60), (201, 114, 27)]),
        ("linear-gradient(to right in oklab,color(srgb 0.2 0.5 0.8 / 0.5),lch(50 40 90))",
            [(154, 191, 227), (153, 175, 188), (147, 156, 145), (141, 138, 99), (134, 119, 50)]),
        ("linear-gradient(to right in xyz,#f80,#08f)",
            [(254, 136, 33), (224, 136, 139), (186, 136, 188), (136, 136, 226), (32, 136, 253)]),
        ("linear-gradient(to right in srgb-linear,#f80,#08f)",
            [(254, 136, 33), (224, 136, 139), (186, 136, 188), (136, 136, 226), (32, 136, 253)]),
        ("linear-gradient(to right in oklch shorter hue,oklch(0.6 0.1 350),oklch(0.6 0.1 10))",
            [(173, 103, 137), (175, 102, 131), (176, 101, 125), (178, 102, 120), (179, 101, 114)]),
    ];
    let mut html = String::from("<style>body{margin:0;background:#fff}div{position:absolute;\
        width:100px;height:20px;left:0}</style>");
    for (index, (gradient, _)) in gradients.iter().enumerate() {
        html.push_str(&format!("<div style=\"top:{}px;background:{gradient}\"></div>", index * 20));
    }
    let pixels = render(&html, 120.0, 210.0, 1.0);
    for (index, (gradient, expected)) in gradients.iter().enumerate() {
        for (x, expected) in [1, 25, 50, 75, 98].into_iter().zip(expected) {
            let actual = rgb(&pixels, x, index as u32 * 20 + 10);
            assert!(near(actual, *expected, 3), "{gradient} at {x}: {actual:?} vs {expected:?}");
        }
    }
}

#[test]
fn one_pixel_dashes_cover_fractional_pixels_exactly_like_chrome() {
    // Chrome 154 grey levels of `border-top: 1px dashed black` sides: 3px
    // dashes with stretched gaps at fractional positions, edge pixels shaded
    // by their exact coverage.
    let chrome: [(f32, &[u8]); 5] = [
        (20.0, &[0, 0, 0, 255, 255, 168, 0, 0, 88, 255, 255, 84, 0, 0, 172, 255, 255, 0, 0, 0]),
        (27.0, &[0, 0, 0, 255, 204, 0, 0, 52, 255, 152, 0, 0, 104, 255, 100, 0, 0, 156, 255, 48, 0, 0, 208, 255, 0, 0, 0]),
        (37.0, &[0, 0, 4, 255, 216, 0, 0, 40, 255, 180, 0, 0, 76, 255, 144, 0, 0, 112, 255, 108, 0, 0, 148, 255, 72, 0, 0, 184, 255, 36, 0, 0, 220, 255, 0, 0, 0]),
        (50.0, &[0, 0, 0, 255, 255, 56, 0, 0, 200, 255, 112, 0, 0, 144, 255, 168, 0, 0, 88, 255, 224, 0, 0, 32, 255, 255, 28, 0, 0, 228, 255, 84, 0, 0, 172, 255, 140, 0, 0, 116, 255, 196, 0, 0, 60, 255, 255, 0, 0, 0]),
        (101.0, &[0, 0, 0, 255, 228, 0, 0, 28, 255, 204, 0, 0, 52, 255, 176, 0, 0, 80, 255, 152, 0, 0, 104, 255, 128, 0, 0, 128, 255, 100, 0, 0, 156, 255, 76, 0, 0, 180, 255, 48, 0, 0, 208, 255, 24, 0, 0, 232, 255, 0, 0, 0, 255, 228, 0, 0, 28, 255, 204, 0, 0, 52, 255, 176, 0, 0, 80, 255, 152, 0, 0, 104, 255, 128, 0, 0, 128, 255, 100, 0, 0, 156, 255, 76, 0, 0, 180, 255, 48, 0, 0, 208, 255, 24, 0, 0, 232, 255, 0, 0, 0]),
    ];
    let mut html = String::from("<style>body{margin:0;background:#fff}div{position:absolute;left:0;height:4px}</style>");
    for (index, (length, _)) in chrome.iter().enumerate() {
        html.push_str(&format!("<div style=\"top:{}px;width:{length}px;border-top:1px dashed #000\"></div>",
            index * 6 + 2));
    }
    let pixels = render(&html, 220.0, 40.0, 1.0);
    for (index, (length, expected)) in chrome.iter().enumerate() {
        for (x, expected) in expected.iter().enumerate() {
            let actual = rgb(&pixels, x as u32, (index * 6 + 2) as u32).0;
            assert!((actual as i32 - *expected as i32).abs() <= 8,
                "{length}px side at x={x}: {actual} vs Chrome {expected}");
        }
    }
}

#[test]
fn per_layer_mask_origin_and_clip_lists_apply_to_their_layers() {
    // Comma lists in `mask-origin`/`-clip` (and `-mode`/`-composite`) used to
    // be rejected whole, so both layers fell back to border-box. Chrome 154:
    // the conic tiles start at the content box and may paint into the border,
    // the gradient layer stays inside the padding box.
    let html = "<style>body{margin:0;background:#fff}div{position:absolute;left:270px;top:10px;\
        width:100px;height:80px;background:#06c;padding:5px;border:5px solid #c30;\
        mask-image:conic-gradient(#000 25%,transparent 0),linear-gradient(red,transparent);\
        mask-position:0 0;mask-size:20px 20px,auto;mask-origin:content-box,border-box;\
        mask-clip:border-box, padding-box}</style><div></div>";
    let pixels = render(html, 400.0, 130.0, 1.0);
    for (x, y, expected) in [
        (305, 12, (255, 255, 255)), (272, 25, (204, 51, 0)), (275, 25, (0, 102, 204)),
        (285, 25, (40, 126, 212)), (305, 35, (65, 141, 217)), (320, 60, (129, 179, 230)),
        (385, 60, (255, 255, 255)), (388, 100, (255, 255, 255)), (275, 105, (204, 51, 0)),
        (305, 107, (255, 255, 255)),
    ] {
        let actual = rgb(&pixels, x, y);
        assert!(near(actual, expected, 4), "({x},{y}): {actual:?} vs Chrome {expected:?}");
    }
    let mut doc = crate::html::parse_html("<div id=a style=\"mask-image:none,none;\
        mask-mode:alpha, luminance;mask-composite:add, exclude;mask-origin:content-box, border-box;\
        mask-clip:no-clip, padding-box\"></div>");
    let mut engine = crate::layout::LayoutEngine::new();
    engine.layout(&mut doc, 400.0);
    let a = doc.get_element_by_id("a").unwrap();
    let read = |property: &str| doc.computed_style_property_current(a, property).replace(", ", ",");
    assert_eq!(read("mask-mode"), "alpha,luminance");
    assert_eq!(read("mask-composite"), "add,exclude");
    assert_eq!(read("mask-origin"), "content-box,border-box");
    assert_eq!(read("mask-clip"), "no-clip,padding-box");
}

#[test]
fn rounded_rings_and_groove_sides_snap_bands_like_chrome() {
    // Chrome 154 band runs across each side (outer edge first). Nonuniform
    // rounded double rings snap every side by its own width; groove/ridge
    // middles round in absolute pixels (square bottom/right and every rounded
    // side keep floor(D/2) outside).
    let rings = "<style>body{margin:0;background:#fff}div{position:absolute;width:80px;height:60px;\
        border-radius:20px;border-color:#000}</style>\
        <div style=\"left:10px;top:10px;border-style:double;border-width:6px 9px 12px 4px\"></div>\
        <div style=\"left:150px;top:10px;border-style:groove;border-width:6px 9px 12px 4px;border-color:#888\"></div>";
    for scale in [1.0f32, 2.0] {
        let pixels = render(rings, 300.0, 120.0, scale);
        let s = scale as u32;
        let run = |xs: std::ops::Range<u32>, y: u32, reverse: bool| {
            let mut values: Vec<u8> = xs.map(|x| rgb(&pixels, x, y).0).collect();
            if reverse { values.reverse(); }
            values
        };
        // Double left 4px: 1/2/1 at 1x, 3/2/3 device pixels at 2x.
        let left = run(10 * s..14 * s, 40 * s, false);
        let expected: Vec<u8> = if s == 1 { vec![0, 255, 255, 0] } else { vec![0, 0, 0, 255, 255, 0, 0, 0] };
        assert_eq!(left, expected, "double left at {scale}");
        // Double right 9px: 3/3/3 (6/6/6 at 2x), outer edge first.
        let right = run(94 * s..103 * s, 40 * s, true);
        let third = 3 * s as usize;
        assert!(right[..third].iter().all(|v| *v == 0) && right[third..2 * third].iter().all(|v| *v == 255)
            && right[2 * third..].iter().all(|v| *v == 0), "double right at {scale}: {right:?}");
        // Groove left 4px: 2 dark / 2 light; right 9px: 4 light outside, 5 dark inside.
        let groove_left = run(150 * s..154 * s, 40 * s, false);
        assert!(groove_left[..2 * s as usize].iter().all(|v| *v == 52)
            && groove_left[2 * s as usize..].iter().all(|v| *v == 221), "groove left at {scale}: {groove_left:?}");
        let groove_right = run(234 * s..243 * s, 40 * s, true);
        let light = if s == 1 { 4 } else { 9 };
        assert!(groove_right[..light].iter().all(|v| *v == 221)
            && groove_right[light..].iter().all(|v| *v == 52), "groove right at {scale}: {groove_right:?}");
    }
    let squares = "<style>body{margin:0;background:#fff}div{position:absolute;width:60px;height:40px;top:10px}\
        </style><div style=\"left:10px;border:5px ridge #0a0\"></div>\
        <div style=\"left:190px;border:5px ridge #0a0;border-radius:10px\"></div>";
    let pixels = render(squares, 300.0, 80.0, 1.0);
    let column = |x: u32, ys: std::ops::Range<u32>| ys.map(|y| rgb(&pixels, x, y).1).collect::<Vec<_>>();
    // Square: top 3 light / 2 dark, bottom (outer first) 2 dark / 3 light.
    assert_eq!(column(45, 10..15), vec![255, 255, 255, 86, 86]);
    assert_eq!(column(45, 55..60).into_iter().rev().collect::<Vec<_>>(), vec![86, 86, 255, 255, 255]);
    // Rounded: 2 outside on every side.
    assert_eq!(column(225, 10..15), vec![255, 255, 86, 86, 86]);
    assert_eq!(column(225, 55..60).into_iter().rev().collect::<Vec<_>>(), vec![86, 86, 255, 255, 255]);
}

#[test]
fn round_mask_gradients_render_at_the_rounded_tile_size() {
    // A 30px `round` tile over 100px becomes three 33.3px tiles, and the
    // repeating gradient is generated at that size, so its stripes keep
    // their 5px length and restart at each tile (Chrome 154 row; '+' marks
    // antialiased pixels). Chrome lands two tile edges a pixel later.
    let html = "<style>body{margin:0;background:#fff}div{position:absolute;left:140px;top:190px;\
        width:100px;height:80px;background:#06c;\
        mask-image:repeating-linear-gradient(90deg,#000 0 5px,transparent 5px 10px),\
        linear-gradient(#000,transparent);mask-composite:intersect;mask-size:30px 100%,auto;\
        mask-repeat:round,no-repeat}</style><div></div>";
    let chrome = "#####.....#####....+#####+....+#######.....#####.....######....+#######+....+####+....######.....###";
    let pixels = render(html, 260.0, 280.0, 1.0);
    let ours: String = (140..240).map(|x| match rgb(&pixels, x, 200).0 {
        red if red < 100 => '#',
        red if red > 200 => '.',
        _ => '+',
    }).collect();
    let solid_mismatches = ours.chars().zip(chrome.chars())
        .filter(|(a, b)| a != b && *a != '+' && *b != '+').count();
    assert!(solid_mismatches <= 2, "ours   {ours}\nchrome {chrome}");
}

#[test]
fn rounded_box_shadows_stay_under_the_boxs_antialiased_corners() {
    // Chrome 154 clears an outer shadow only where the box covers a pixel
    // completely, so the box's antialiased corner pixels blend with the
    // shadow, not with the page behind a half-cleared hole.
    let html = "<style>body{margin:0;background:#fff}div{position:absolute;width:80px;height:50px;\
        background:#ddd}</style>\
        <div style='left:20px;top:20px;box-shadow:5px 5px 0 10px #06c;border-radius:10px'></div>\
        <div style='left:150px;top:20px;box-shadow:0 0 4px 6px #06c;border-radius:10px'></div>";
    let pixels = render(html, 260.0, 100.0, 1.0);
    for (x, y, chrome) in [(27, 69, (87, 149, 211)), (92, 69, (88, 149, 211)), (23, 22, (87, 149, 211)),
        (95, 68, (22, 114, 205))] {
        // tiny-skia's quarter-step corner coverage runs up to ~55 levels
        // above Chrome's here; a half-cleared hole was 100+ (white bleed).
        let ours = rgb(&pixels, x, y);
        assert!(near(ours, chrome, 60), "({x},{y}) {ours:?}");
        // Pixels stay a blend of the box gray and the shadow blue.
        let green = 102.0 + ours.0 as f32 * 119.0 / 221.0;
        assert!((ours.1 as f32 - green).abs() <= 8.0, "({x},{y}) {ours:?}");
    }
    // The same corner with a blurred shadow takes the cached raster path.
    let blurred = rgb(&pixels, 157, 69);
    assert!(near(blurred, (87, 149, 211), 60), "blurred corner {blurred:?}");
}

#[test]
fn svg_border_image_light_dark_follows_the_embedder_color_scheme() {
    // WPT css-borders/border-image-color-scheme (css-color-adjust-1 §2.3):
    // the SVG image's preferred scheme is its embedding element's used
    // `color-scheme`, so `color-scheme: light dark` in the image picks the
    // light branch under a light embedder and the dark one under a dark one.
    // The second SVG declares `color-scheme` after a `fill` on the same
    // element; it still governs that fill.
    let svg = |body: &str| format!("url(\"data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' \
        viewBox='0 0 10 10' style='color-scheme: light dark'>{body}</svg>\")");
    let first = svg("<rect fill='light-dark(purple, blue)' width='10' height='10'/>");
    let second = svg("<rect style='fill: light-dark(purple, blue); color-scheme: dark' width='10' height='10'/>");
    let html = format!("<style>body{{margin:0}}div{{box-sizing:border-box;width:100px;height:100px;\
        border:10px solid red;border-image-source:{first};border-image-repeat:round;\
        border-image-slice:25% 25% fill}}#d{{border-image-source:{second}}}</style>\
        <div style='color-scheme: light'></div><div style='color-scheme: dark'></div>\
        <div id=d style='color-scheme: light'></div>");
    let pixels = render(&html, 100.0, 300.0, 1.0);
    for (x, y) in [(5, 5), (50, 50), (95, 50)] {
        assert_eq!(rgb(&pixels, x, y), (128, 0, 128), "light ({x},{y})");
        assert_eq!(rgb(&pixels, x, y + 100), (0, 0, 255), "dark ({x},{})", y + 100);
        // The rect's own `color-scheme: dark` wins over the light embedder.
        assert_eq!(rgb(&pixels, x, y + 200), (0, 0, 255), "own scheme ({x},{})", y + 200);
    }
}

#[test]
fn inline_svg_light_dark_follows_the_projected_color_scheme() {
    // An inline `<svg>` takes its used scheme from the shared cascade, and
    // `color-scheme` is not a presentation attribute: the `color-scheme`
    // attribute on the second rect leaves it light.
    let html = "<style>body{margin:0}#d{color-scheme:dark}</style>\
        <svg id=d width=20 height=20 style='display:block'><rect width=20 height=20 fill='light-dark(red, green)'/></svg>\
        <svg width=20 height=20 style='display:block'><rect color-scheme=dark width=20 height=20 \
        fill='light-dark(green, red)'/></svg>";
    let pixels = render(html, 40.0, 40.0, 1.0);
    assert_eq!(rgb(&pixels, 10, 10), (0, 128, 0));
    assert_eq!(rgb(&pixels, 10, 30), (0, 128, 0));
}

#[test]
fn overflow_clip_rects_snap_to_device_pixels_like_box_decorations() {
    // A clip box at x=10.5 snaps to 11..31 like a background there would,
    // so the clipped child has no antialiased edge column (Chrome 155;
    // WPT css-overflow `overflow-clip-transform-001`).
    let html = "<style>body{margin:0;background:#fff}.c{position:absolute;left:10.5px;top:0;\
        width:20px;height:20px}.k{width:40px;height:20px;margin-left:-10px;background:#00f}</style>\
        <div class=c style='overflow:clip'><div class=k></div></div>\
        <div class=c style='top:30px;overflow:hidden'><div class=k></div></div>\
        <div class=c style='top:60px;overflow-x:clip'><div class=k></div></div>";
    let pixels = render(html, 60.0, 90.0, 1.0);
    for y in [10, 40, 70] {
        assert_eq!(rgb(&pixels, 10, y), (255, 255, 255), "left of the clip, row {y}");
        assert_eq!(rgb(&pixels, 11, y), (0, 0, 255), "first clipped column, row {y}");
        assert_eq!(rgb(&pixels, 30, y), (0, 0, 255), "last clipped column, row {y}");
        assert_eq!(rgb(&pixels, 31, y), (255, 255, 255), "right of the clip, row {y}");
    }
}
