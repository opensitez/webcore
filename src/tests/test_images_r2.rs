//! Images r2 (2026-11-19): css-images gradient leftovers (corner angles,
//! exact color stops in polar spaces, degenerate repeating gradients).

fn render(body_css: &str, html: &str, w: u32, h: u32) -> tiny_skia::Pixmap {
    let mut renderer = crate::Renderer::new();
    let source = format!("<style>html,body{{margin:0;background:white}}{body_css}</style>{html}");
    let mut doc = renderer.load_html_vp(&source, w as f32, h as f32);
    let mut pixmap = tiny_skia::Pixmap::new(w, h).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    pixmap
}

fn rgb(pixmap: &tiny_skia::Pixmap, x: u32, y: u32) -> [u8; 3] {
    let p = pixmap.pixel(x, y).unwrap().demultiply();
    [p.red(), p.green(), p.blue()]
}

/// css-images-3 §3.1.1: `to right bottom` is perpendicular to the line
/// through the top-right and bottom-left corners, so in a 2:1 box the 50%
/// line *is* that diagonal (WPT `linear-gradient-non-square`). A square box
/// keeps its 45° angle.
#[test]
fn corner_gradients_are_perpendicular_to_the_neighbouring_corner_diagonal() {
    let css = "div{width:200px;height:100px;background:linear-gradient(to right bottom,black 50%,lightgray 50%)}";
    let pixmap = render(css, "<div></div>", 200, 100);
    // The top-right → bottom-left diagonal crosses y=20 at x=160.
    for (x, y, dark) in [(150, 20, true), (170, 20, false), (50, 70, true), (70, 70, false)] {
        assert_eq!(rgb(&pixmap, x, y)[0] < 100, dark, "2:1 box at ({x},{y}): {:?}", rgb(&pixmap, x, y));
    }
    // An explicit angle equal to the corner's one paints the same.
    let explicit = render("div{width:200px;height:100px;background:linear-gradient(153.43494882deg,black 50%,lightgray 50%)}",
        "<div></div>", 200, 100);
    let differing = (0..100).flat_map(|y| (0..200).map(move |x| (x, y)))
        .filter(|&(x, y)| rgb(&pixmap, x, y).iter().zip(rgb(&explicit, x, y)).any(|(a, b)| a.abs_diff(b) > 48))
        .count();
    assert_eq!(differing, 0);
    let css = "div{width:100px;height:100px;background:linear-gradient(to right bottom,black 50%,lightgray 50%)}";
    let square = render(css, "<div></div>", 100, 100);
    for (x, y, dark) in [(40, 40, true), (60, 60, false), (90, 5, true), (5, 90, true), (5, 97, false)] {
        assert_eq!(rgb(&square, x, y)[0] < 100, dark, "square at ({x},{y})");
    }
}

fn max_channel_difference(a: &tiny_skia::Pixmap, b: &tiny_skia::Pixmap) -> u8 {
    (0..a.height()).flat_map(|y| (0..a.width()).map(move |x| (x, y)))
        .map(|(x, y)| rgb(a, x, y).iter().zip(rgb(b, x, y)).map(|(p, q)| p.abs_diff(q)).max().unwrap())
        .max().unwrap()
}

/// css-color-4 §12 / css-color-5 §3: stops in the interpolation space keep
/// their exact, unclipped values, and a `color-mix()` stop computes to its
/// own mixed color in that space, so splitting a gradient at its mixed
/// midpoint paints the same gradient (WPT `gradient-longer-hue-lch-*`,
/// `gradient-{in,de}creasing-hue-lch`).
#[test]
fn polar_gradients_interpolate_exact_stops_and_mixed_midpoints() {
    let page = |image: &str| render(&format!("div{{width:200px;height:20px;background:{image}}}"), "<div></div>", 200, 20);
    for (whole, split) in [
        ("linear-gradient(to right in lch longer hue,red,blue)",
         "linear-gradient(to right in lch,red,color-mix(in lch longer hue,red,blue),blue)"),
        ("linear-gradient(to right in lch increasing hue,lch(50% 100% 0deg),lch(50% 100% 80deg))",
         "linear-gradient(to right in lch increasing hue,lch(50% 100% 0deg),lch(50% 100% 40deg),lch(50% 100% 80deg))"),
        ("linear-gradient(to right in oklch,oklch(0.2 0.1 90),oklch(0.8 0.4 180))",
         "linear-gradient(to right in oklch,oklch(0.2 0.1 90),color-mix(in oklch,oklch(0.2 0.1 90),oklch(0.8 0.4 180)),oklch(0.8 0.4 180))"),
    ] {
        let difference = max_channel_difference(&page(whole), &page(split));
        assert!(difference <= 2, "{whole} vs {split}: max channel difference {difference}");
    }
}

/// `color-mix()` keeps its result in the interpolation space: the mixed
/// lch() of red and blue (longer hue) is far outside sRGB, so its authored
/// form must not be the clipped bytes.
#[test]
fn color_mix_authored_value_is_the_unclipped_mix_in_its_space() {
    use crate::css::color_interpolation::ColorInterpolationSpace;
    let mixed = crate::css::value_parse::authored_color("color-mix(in lch longer hue, red, blue)").unwrap();
    assert_eq!(mixed.space, ColorInterpolationSpace::Lch);
    let red = crate::css::value_parse::authored_color("lch(54.29 106.84 40.85)").unwrap();
    let blue = crate::css::value_parse::authored_color("lch(29.57 131.2 301.36)").unwrap();
    assert!((mixed.slots[0] - (red.slots[0] + blue.slots[0]) / 2.0).abs() < 0.5, "{mixed:?}");
    assert!((mixed.slots[1] - (red.slots[1] + blue.slots[1]) / 2.0).abs() < 0.5, "{mixed:?}");
    // Longer hue from 40.85° to 301.36° goes up through 171°.
    assert!((mixed.slots[2] - 171.1).abs() < 1.0, "{mixed:?}");
    assert_eq!(mixed.missing, [false; 4]);
    let both_none = crate::css::value_parse::authored_color("color-mix(in lch, lch(50 none 10), lch(60 none 20))").unwrap();
    assert_eq!(both_none.missing, [false, true, false, false]);
}

/// A conic gradient shows one turn: stops outside [0, 1] turn are cut at the
/// turn's ends rather than stretching the stops (WPT
/// `out-of-range-color-stop-conic`), and infinite calc() positions clamp to
/// the largest value instead of dropping the declaration (css-values-4
/// §10.12, WPT `conic-gradient-001`).
#[test]
fn conic_stops_outside_one_turn_are_cut_and_infinite_positions_clamp() {
    let css = "div{width:200px;height:200px;background-image:conic-gradient(orange -50% -25%,black -25% 25%,\
        red 25% 50%,green 50% 75%,blue 75% 125%,purple 125% 150%)}";
    let pixmap = render(css, "<div></div>", 200, 200);
    for (x, y, expected) in [(150, 50, [0, 0, 0]), (150, 150, [255, 0, 0]), (50, 150, [0, 128, 0]), (50, 50, [0, 0, 255])] {
        let actual = rgb(&pixmap, x, y);
        assert!(actual.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 2), "({x},{y}): {actual:?}");
    }
    for image in ["conic-gradient(lime 0 calc(Infinity * 1%))", "conic-gradient(in lch, lime 0 calc(Infinity * 1%))",
        "conic-gradient(in srgb, lime calc(Infinity * 1%) 100%)", "conic-gradient(in srgb, lime calc(Infinity * -1%) 100%)",
        "conic-gradient(lime 0 calc(Infinity * 1deg))"] {
        let pixmap = render(&format!("div{{width:100px;height:100px;background:red;background:{image}}}"), "<div></div>", 100, 100);
        for (x, y) in [(10, 10), (90, 10), (50, 50), (10, 90), (90, 90)] {
            assert_eq!(rgb(&pixmap, x, y), [0, 255, 0], "{image} at ({x},{y})");
        }
    }
}

/// css-color-4 §6.4 / css-color-5: a gradient stop naming `currentcolor`,
/// bare or inside a color function, follows the element's `color` after it
/// changes (WPT css-images `color-stop-*-currentcolor-invalidation`,
/// `linear-gradient-relative-currentcolor-stop`); a plain stop is untouched.
#[test]
fn currentcolor_stops_inside_color_functions_follow_color_changes() {
    let stops = ["currentcolor", "color-mix(currentColor, pink 0%)", "color-mix(in srgb, currentcolor, currentcolor)",
        "rgb(from currentcolor r g b)", "blue"];
    let mut html = String::from("<style>html,body{margin:0;background:white}div{width:20px;height:20px;color:red}</style>");
    for (i, stop) in stops.iter().enumerate() {
        html += &format!("<div id=d{i} style='background-image:linear-gradient({stop} 0 0)'></div>");
    }
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_vp(&html, 100.0, 100.0);
    let paint = |renderer: &mut crate::Renderer, doc: &mut crate::Document| {
        let mut pixmap = tiny_skia::Pixmap::new(100, 100).unwrap();
        renderer.render(doc, &mut pixmap, 1.0);
        (0..stops.len()).map(|i| rgb(&pixmap, 10, 10 + 20 * i as u32)).collect::<Vec<_>>()
    };
    let before = paint(&mut renderer, &mut doc);
    assert_eq!(before, vec![[255, 0, 0], [255, 0, 0], [255, 0, 0], [255, 0, 0], [0, 0, 255]]);
    for i in 0..stops.len() {
        let id = doc.get_element_by_id(&format!("d{i}")).unwrap();
        doc.set_style_property(id, "color", "lime");
    }
    doc.update_computed_style(renderer.layout_engine());
    let after = paint(&mut renderer, &mut doc);
    assert_eq!(after, vec![[0, 255, 0], [0, 255, 0], [0, 255, 0], [0, 255, 0], [0, 0, 255]]);
}

/// css-color-5 §6: `contrast-color()` is white or black, whichever contrasts
/// more (WPT `color-stop-contrast-color-currentcolor-invalidation`).
#[test]
fn contrast_color_picks_the_higher_contrast_of_white_and_black() {
    use crate::css::value_parse::parse_color;
    use crate::types::Color;
    assert_eq!(parse_color("contrast-color(white)"), Some(Color::BLACK));
    assert_eq!(parse_color("contrast-color(black)"), Some(Color::WHITE));
    assert_eq!(parse_color("contrast-color(yellow)"), Some(Color::BLACK));
    assert_eq!(parse_color("contrast-color(navy)"), Some(Color::WHITE));
    assert_eq!(parse_color("contrast-color(red, blue)"), None);
    assert_eq!(parse_color("color-mix(red, blue 0%)"), Some(Color::rgb(255, 0, 0)));
}

/// css-color-5 §7: `light-dark(<image>, <image>)` picks by the element's
/// used color scheme (WPT css-images `image-light-dark`).
#[test]
fn light_dark_images_follow_the_used_color_scheme() {
    let svg = |fill: &str| format!("url(\"data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'><rect width='10' height='10' fill='{fill}'/></svg>\")");
    let css = format!("div{{width:20px;height:20px;background-image:light-dark({}, {})}} #c{{background-image:{}}}",
        svg("lime"), svg("blue"), svg("lime"));
    let pixmap = render(&css, "<div id=c></div><div style='color-scheme:light'></div><div style='color-scheme:dark'></div>\
        <div style='color-scheme:dark'><div></div></div>", 40, 100);
    assert_eq!(rgb(&pixmap, 5, 5), [0, 255, 0], "plain url() control");
    assert_eq!(rgb(&pixmap, 5, 25), [0, 255, 0], "light");
    assert_eq!(rgb(&pixmap, 5, 45), [0, 0, 255], "dark");
    assert_eq!(rgb(&pixmap, 5, 65), [0, 0, 255], "inherited dark scheme");
}

/// An SVG background raster at a half-pixel position lands on the pixel grid
/// rounding half up, like a replaced SVG's `object-position` (WPT
/// css-images `object-position-svg-001i`: 75% of 10px).
#[test]
fn svg_background_rasters_snap_half_pixel_origins_like_object_position() {
    let svg = "url(\"data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' preserveAspectRatio='none' width='16' height='8' viewBox='0 0 16 8'>\
        <rect width='16' height='4' fill='blue'/><rect y='4' width='16' height='4' fill='lime'/></svg>\")";
    let css = format!("div{{width:20px;height:20px;background:white {svg} no-repeat 50% 75%/contain}}");
    let pixmap = render(&css, "<div></div>", 20, 20);
    // The 20×10 image spans y 7.5..17.5, placed at 8: blue rows 8..12, lime 13..17.
    assert_eq!(rgb(&pixmap, 10, 7), [255, 255, 255]);
    assert_eq!(rgb(&pixmap, 10, 8), [0, 0, 255]);
    assert_eq!(rgb(&pixmap, 10, 12), [0, 0, 255]);
    assert_eq!(rgb(&pixmap, 10, 13), [0, 255, 0]);
    assert_eq!(rgb(&pixmap, 10, 17), [0, 255, 0]);
}
