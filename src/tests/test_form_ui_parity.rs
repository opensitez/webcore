//! Forms and UI paint parity checks against Chrome 155 headless screenshots.

use crate::renderer::Renderer;
use tiny_skia::Pixmap;

fn render(html: &str, w: u32, h: u32) -> Pixmap {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, w as f32, h as f32);
    let mut pixels = Pixmap::new(w, h).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    pixels
}

fn count(pixels: &Pixmap, wanted: impl Fn(u8, u8, u8) -> bool) -> usize {
    pixels.pixels().iter().filter(|p| { let c = p.demultiply(); wanted(c.red(), c.green(), c.blue()) }).count()
}

#[test]
fn translucent_placeholder_composites_glyph_and_shadow_as_one_group() {
    // Chrome 155: where the 50%-opacity blue glyph covers its red shadow the
    // pixel is (126, 126, 255): the glyph hides the shadow before the group
    // fades. Separate fading would leave purple (127, 63, 191) there.
    let pixels = render("<style>body{margin:0;background:white}input{margin:0;padding:0;border:0;width:300px;\
        height:60px;font:48px monospace;outline:none;background:white}input::placeholder{color:rgb(0,0,255);\
        opacity:.5;text-shadow:2px 0 0 rgb(255,0,0)}</style><input placeholder=IIII>", 320, 80);
    let faded_blue = count(&pixels, |r, g, b| (118..=136).contains(&r) && (118..=136).contains(&g) && b > 245);
    let purple = count(&pixels, |r, g, b| (115..=140).contains(&r) && (50..=76).contains(&g) && (180..=200).contains(&b));
    let faded_red = count(&pixels, |r, g, b| r > 245 && (118..=136).contains(&g) && (118..=136).contains(&b));
    assert!(faded_blue > 100, "50% glyph pixels: {faded_blue}");
    assert!(faded_red > 20, "uncovered shadow pixels fade too: {faded_red}");
    assert!(purple < 5, "glyph and shadow must not composite separately: {purple}");
}

/// Writes the accent-color fixtures to `$WEBCORE_DUMP_DIR` for comparison
/// with Chrome screenshots. Run explicitly with `--ignored`.
#[test]
#[ignore]
fn dump_accent_color_fixtures() {
    let Ok(dir) = std::env::var("WEBCORE_DUMP_DIR") else { return; };
    for (name, value) in [("red", "red"), ("transparent", "transparent"), ("half", "rgba(255,0,0,0.5)")] {
        let pixels = render(&format!("<style>body{{margin:0;background:white}}input{{margin:10px;width:40px;\
            height:40px;accent-color:{value}}}</style><input type=checkbox checked><input type=radio checked>\
            <input type=range style=\"width:120px;height:20px\">"), 320, 80);
        pixels.save_png(format!("{dir}/ours_acc_{name}.png")).unwrap();
    }
}

#[test]
fn checked_radio_with_a_light_or_transparent_accent_stays_visible() {
    // Chrome 155: `accent-color: transparent` paints a dark (59, 59, 59) ring
    // and dot; the radio does not disappear.
    for accent in ["transparent", "rgba(255,0,0,0.5)", "yellow"] {
        let pixels = render(&format!("<style>body{{margin:0;background:white}}input{{margin:10px;width:40px;\
            height:40px;accent-color:{accent}}}</style><input type=radio checked>"), 80, 80);
        let dark = count(&pixels, |r, g, b| r < 90 && g < 90 && b < 90);
        assert!(dark > 100, "{accent}: dark ring and dot pixels {dark}");
    }
    let pixels = render("<style>body{margin:0;background:white}input{margin:10px;width:40px;height:40px;\
        accent-color:red}</style><input type=radio checked>", 80, 80);
    assert!(count(&pixels, |r, g, b| r > 240 && g < 20 && b < 20) > 100, "a dark-enough accent keeps its colour");
}

#[test]
fn transparent_accent_radio_keeps_an_opaque_white_interior() {
    // Chrome 155 on a black page: the centre of a checked radio with a
    // transparent accent is (255, 255, 255) and the ring is (59, 59, 59). The
    // page does not show through the radio.
    let pixels = render("<style>body{margin:0;background:black}input{margin:10px;width:40px;height:40px;\
        accent-color:transparent}</style><input type=radio checked>", 80, 80);
    let white = count(&pixels, |r, g, b| r > 245 && g > 245 && b > 245);
    let ring = count(&pixels, |r, g, b| (40..=80).contains(&r) && (40..=80).contains(&g) && (40..=80).contains(&b));
    assert!(white > 100, "opaque white interior pixels: {white}");
    assert!(ring > 100, "dark ring and dot pixels: {ring}");
}

#[test]
fn light_accent_checkbox_check_is_dark_grey_and_the_box_opaque() {
    // Chrome 155 (40px checkboxes): a yellow, grey 150 (2.96:1 with white),
    // 50% red or transparent accent inks the check #3B3B3B; red and grey 140
    // (3.36:1, where black would contrast more) keep a white check. The
    // accent is composited over white, so a transparent accent gives a white
    // box and 50% red gives (255,127,127) even on a black page.
    let ink = |accent: &str, page: &str| {
        let pixels = render(&format!("<style>body{{margin:0;background:{page}}}input{{margin:0;width:40px;\
            height:40px;accent-color:{accent}}}</style><input type=checkbox checked>"), 40, 40);
        let dark = count(&pixels, |r, g, b| (50..=68).contains(&r) && (50..=68).contains(&g) && (50..=68).contains(&b));
        let white = count(&pixels, |r, g, b| r > 245 && g > 245 && b > 245);
        (dark, white, pixels)
    };
    for accent in ["yellow", "rgb(150,150,150)", "rgba(255,0,0,.5)", "transparent"] {
        let (dark, ..) = ink(accent, "white");
        assert!(dark > 30, "{accent}: #3B3B3B check pixels {dark}");
    }
    for accent in ["red", "rgb(140,140,140)"] {
        let (dark, white, _) = ink(accent, "white");
        assert!(dark < 5 && white > 30, "{accent}: white check ({white}), not dark ({dark})");
    }
    let (_, white, _) = ink("transparent", "black");
    assert!(white > 600, "a transparent accent paints a white box on black: {white}");
    let (_, _, pixels) = ink("rgba(255,0,0,.5)", "black");
    let pink = count(&pixels, |r, g, b| r > 245 && (118..=136).contains(&g) && (118..=136).contains(&b));
    assert!(pink > 600, "50% red composites over white, not the page: {pink}");
}

#[test]
fn light_accent_range_gets_a_dark_unfilled_track() {
    // Chrome 155: the unfilled track turns #3B3B3B when the accent has under
    // 3:1 contrast with the light #EFEFEF track (yellow, grey 140), not for
    // red (3.5:1) or grey 130 (3.3:1).
    let dark_track = |accent: &str| {
        let pixels = render(&format!("<style>body{{margin:0;background:white}}input{{margin:0;width:160px;\
            accent-color:{accent}}}</style><input type=range value=10>"), 200, 40);
        count(&pixels, |r, g, b| (50..=68).contains(&r) && (50..=68).contains(&g) && (50..=68).contains(&b))
    };
    for accent in ["yellow", "rgb(140,140,140)", "rgba(255,0,0,.5)"] {
        assert!(dark_track(accent) > 100, "{accent}: dark unfilled track");
    }
    for accent in ["red", "rgb(130,130,130)"] {
        assert!(dark_track(accent) < 10, "{accent}: light unfilled track");
    }
}

/// css-pseudo-4 §3.6 `::file-selector-button` is a real box. Chrome 155
/// computes the UA box as `padding: 1px 6px; border: 2px outset black;
/// margin-inline-end: 4px; background: rgb(239,239,239)` with a ButtonText
/// label whatever the input's colour, and a styled button grows the input:
/// `padding:10px 20px; border:3px solid red` makes a 13.33px input 41px tall.
#[test]
fn file_selector_button_is_a_styled_box() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp("<style>body{margin:0;background:white}input{display:block;margin:0;\
        font:13.333px sans-serif}#a{color:red}\
        #b::file-selector-button{padding:10px 20px;border:3px solid rgb(255,0,0);margin-right:30px;\
        background:rgb(255,255,0);color:rgb(0,0,255)}</style><input type=file id=a><input type=file id=b>", 300.0, 100.0);
    let a = doc.get_element_by_id("a").unwrap();
    let pseudo = |doc: &mut crate::types::Document, property: &str|
        doc.computed_style_pseudo_property(a, "::file-selector-button", property);
    assert_eq!(pseudo(&mut doc, "padding-left"), "6px");
    assert_eq!(pseudo(&mut doc, "padding-top"), "1px");
    assert_eq!(pseudo(&mut doc, "border-top-style"), "outset");
    assert_eq!(pseudo(&mut doc, "border-top-width"), "2px");
    assert_eq!(pseudo(&mut doc, "margin-right"), "4px");
    assert_eq!(pseudo(&mut doc, "color"), "rgb(0, 0, 0)", "ButtonText, not the input's red");
    let rect = |doc: &crate::types::Document, id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    let (ra, rb) = (rect(&doc, "a"), rect(&doc, "b"));
    assert!((ra.h - 21.0).abs() < 1.0, "UA button edges: {ra:?}");
    assert!((rb.h - (ra.h - 6.0 + 26.0)).abs() < 0.5, "authored padding and border grow the input: {rb:?}");

    let mut pixels = Pixmap::new(300, 100).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    let row = |y: f32, wanted: fn(u8, u8, u8) -> bool| (0..300u32).filter(|&x| {
        let c = pixels.pixel(x, y as u32).unwrap().demultiply();
        wanted(c.red(), c.green(), c.blue())
    }).collect::<Vec<_>>();
    let mid = rb.y + rb.h / 2.0;
    let yellow = row(mid, |r, g, b| r > 245 && g > 245 && b < 10);
    let red = row(rb.y + 1.0, |r, g, b| r > 245 && g < 10 && b < 10);
    assert!(yellow.len() > 60, "authored background fills the button: {}", yellow.len());
    let (left, right) = (*red.first().unwrap(), *red.last().unwrap());
    assert_eq!(left, 0, "border starts at the input's edge");
    // Border box = 3 + 20 + label + 20 + 3; the file name starts 30px after.
    assert!((100..=140).contains(&right), "button right edge {right}");
    let blue = (0..300u32).flat_map(|x| (rb.y as u32..(rb.y + rb.h) as u32).map(move |y| (x, y)))
        .filter(|&(x, y)| { let c = pixels.pixel(x, y).unwrap().demultiply(); c.blue() > 200 && c.red() < 60 && c.green() < 60 })
        .map(|(x, _)| x).collect::<Vec<_>>();
    assert!(!blue.is_empty() && *blue.iter().min().unwrap() >= 23, "label inside the 23px start edges");
    let name_ink = (right + 1..300).find(|&x| (rb.y as u32..(rb.y + rb.h) as u32).any(|y| {
        let c = pixels.pixel(x, y).unwrap().demultiply();
        c.red() < 80 && c.green() < 80 && c.blue() < 80
    })).expect("file name paints");
    assert!((right + 30..=right + 34).contains(&name_ink), "margin-inline-end before the name: {right} -> {name_ink}");
}

#[test]
fn file_selector_button_paints_border_styles_and_corner_radii() {
    // `::file-selector-button` borders paint like any CSS border (the
    // generic border painter): a dashed side alternates with the
    // background, and each corner takes its own radius.
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp("<style>body{margin:0;background:white}input{display:block;margin:0;\
        font:13.333px sans-serif}\
        #a::file-selector-button{padding:10px 20px;border:6px dashed rgb(255,0,0);background:rgb(255,255,255);color:white}\
        #b::file-selector-button{padding:10px 20px;border:6px solid rgb(255,0,0);border-radius:0 20px 0 0;\
        background:rgb(255,255,255);color:white}\
        </style><input type=file id=a><input type=file id=b>", 300.0, 160.0);
    let mut pixels = Pixmap::new(300, 160).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    let rect = |doc: &crate::types::Document, id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    let (ra, rb) = (rect(&doc, "a"), rect(&doc, "b"));
    let is_red = |x: u32, y: u32| { let c = pixels.pixel(x, y).unwrap().demultiply(); c.red() > 200 && c.green() < 80 && c.blue() < 80 };
    // Dashed: the top border row alternates red and background.
    let y = ra.y as u32 + 3;
    let reds: Vec<bool> = (6..90).map(|x| is_red(x, y)).collect();
    assert!(reds.iter().any(|red| *red) && reds.iter().any(|red| !*red), "dashed top edge alternates: {reds:?}");
    assert!(reds.windows(2).filter(|pair| pair[0] != pair[1]).count() >= 4, "several dashes: {reds:?}");
    // Per-corner radius: the square top-left corner is red, the rounded
    // top-right corner is not.
    let top = rb.y as u32 + 1;
    assert!(is_red(1, top), "square top-left corner");
    let mid = (rb.y + rb.h / 2.0) as u32;
    let right = (0..300u32).rev().find(|&x| is_red(x, mid)).expect("right border");
    assert!(right > 60, "button right edge {right}");
    assert!(!is_red(right, top) && !is_red(right - 2, top), "rounded top-right corner at {right}");
    assert!(is_red(right, (rb.y + rb.h) as u32 - 2), "square bottom-right corner");
}

#[test]
fn range_input_matches_chrome_track_and_thumb() {
    // Chrome 155, default 129×16 range at value 50: an 8px #EFEFEF track
    // (rows 4..11) with a #B2B2B2 border, the filled part #0075FF with a
    // (59,117,186) border, and a 16px #0075FF thumb centred near x=65.
    let pixels = render("<style>body{margin:0;background:white}input{margin:0}</style><input type=range>", 140, 20);
    let at = |x: u32, y: u32| { let c = pixels.pixel(x, y).unwrap().demultiply(); (c.red(), c.green(), c.blue()) };
    assert_eq!(at(100, 8), (239, 239, 239), "unfilled track");
    assert_eq!(at(100, 2), (255, 255, 255), "above the 8px track");
    assert_eq!(at(100, 4), (178, 178, 178), "track border");
    assert_eq!(at(30, 8), (0, 117, 255), "filled track takes the default accent");
    assert_eq!(at(30, 4), (59, 117, 186), "filled border mixes the accent with #767676");
    assert_eq!(at(65, 1), (0, 117, 255), "thumb is the accent, 16px tall");
}
