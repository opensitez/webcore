//! css-backgrounds-3 painting fixes found by the local WPT css-backgrounds
//! reftests: background painting areas, borders and box shadows.

use crate::renderer::Renderer;
use tiny_skia::Pixmap;

fn render(html: &str, w: u32, h: u32) -> Pixmap {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(html, w as f32);
    // Images (data URLs included) decode off-thread; wait as the WPT probe does.
    for _ in 0..400 {
        let idle = doc.images_in_flight.load(std::sync::atomic::Ordering::Acquire) == 0;
        let changed = doc.poll_pending_images();
        if changed { renderer.layout_engine().layout(&mut doc, w as f32); }
        if !changed && idle { break; }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let mut pixmap = Pixmap::new(w, h).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    pixmap
}

fn rgb(pm: &Pixmap, x: u32, y: u32) -> (u8, u8, u8) {
    let c = pm.pixel(x, y).unwrap();
    (c.red(), c.green(), c.blue())
}

/// css-backgrounds-3 §5.2 (WPT `background-clip-content-box-with-border-radius-003`):
/// the content-edge radius is the outer radius minus border and padding, and
/// is not reduced to fit the content box. A 200px top-left radius on a
/// 50px border leaves a 150px curve centred at (200, 200), which reaches past
/// the 100px content box; reducing it to 100px painted the box's top row and
/// left column black.
#[test]
fn background_clip_inner_radii_are_not_reduced_to_fit_their_box() {
    for clip in ["content-box", "padding-box"] {
        let padding = if clip == "content-box" { "padding:25px;border:25px solid transparent" }
            else { "border:50px solid transparent" };
        let pm = render(&format!("<style>body{{margin:0;background:white}}\
            #t{{width:100px;height:100px;{padding};border-top-left-radius:100%;\
            background:black;background-clip:{clip}}}</style><div id=t></div>"), 220, 220);
        assert_eq!(rgb(&pm, 140, 52), (255, 255, 255), "{clip}: outside the unreduced curve");
        assert_eq!(rgb(&pm, 60, 140), (255, 255, 255), "{clip}: outside the unreduced curve");
        assert_eq!(rgb(&pm, 148, 148), (0, 0, 0), "{clip}: inside the curve");
        assert_eq!(rgb(&pm, 149, 149), (0, 0, 0), "{clip}: square far corner");
        assert_eq!(rgb(&pm, 30, 30), (255, 255, 255), "{clip}: the border area stays unpainted");
    }
}

/// css-backgrounds-3 §3.10 (WPT `background-color-clip`): the color uses the
/// clip of the bottom *used* layer. Two `none` images make two layers, so the
/// third `background-clip` value is unused and the color stops at the
/// content box.
#[test]
fn background_color_uses_the_clip_of_the_bottom_used_layer() {
    let pm = render("<style>body{margin:0;background:white}\
        #t{width:120px;height:100px;background-color:green;\
        background-clip:border-box,content-box,border-box;background-image:none,none;\
        border:10px solid transparent}</style><div id=t></div>", 160, 140);
    assert_eq!(rgb(&pm, 5, 5), (255, 255, 255), "the border area is not painted");
    assert_eq!(rgb(&pm, 60, 60), (0, 128, 0));
}

/// css-backgrounds-3 §4 (WPT `border-image-021`, `border-image-width-005`):
/// a border image paints even when every border width is zero; its explicit
/// `border-image-width` and the `fill` center still cover the box.
#[test]
fn border_image_paints_without_border_widths() {
    let pm = render("<style>body{margin:0;background:white}\
        #t{width:100px;height:100px;background:red;\
        border-image:linear-gradient(green,green) 1 fill / 10px}</style><div id=t></div>", 140, 140);
    for (x, y) in [(2, 2), (50, 50), (97, 5), (5, 97)] {
        assert_eq!(rgb(&pm, x, y), (0, 128, 0), "({x}, {y})");
    }
}

/// css-backgrounds-3 §6.1.1 (WPT `box-shadow-radius-001`): an inset shadow's
/// hole takes the spread-adjusted radii with the spread negated. Under a
/// negative spread a square corner stays square; subtracting the spread
/// rounded every corner, so shadow showed in the hole's far corners.
#[test]
fn inset_shadow_hole_keeps_square_corners_under_negative_spread() {
    let pm = render("<style>body{margin:0;background:white}\
        #t{width:60px;height:60px;border-top-left-radius:10px;\
        box-shadow:20px 20px 0 -10px inset red}</style><div id=t></div>", 100, 100);
    assert_eq!(rgb(&pm, 59, 59), (255, 255, 255), "the hole reaches the square corner");
    assert_eq!(rgb(&pm, 59, 12), (255, 255, 255));
    assert_eq!(rgb(&pm, 30, 5), (255, 0, 0), "the shadow band");
    // The hole's top-left radius is 10 + 10 = 20 around (30, 30).
    assert_eq!(rgb(&pm, 13, 13), (255, 0, 0), "outside the hole's rounded corner");
    assert_eq!(rgb(&pm, 25, 25), (255, 255, 255), "inside the hole's rounded corner");
}

/// SVG 2 §8.6 (WPT `background-size/vector/zero-height-ratio-*`): a zero
/// viewBox height disables rendering, so the background image is empty.
#[test]
fn svg_background_with_a_zero_viewbox_size_paints_nothing() {
    let page = |view_box: &str| render(&format!("<style>body{{margin:0;background:white}}\
        #t{{width:60px;height:60px;background:no-repeat url(\"data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' \
        width='8px' viewBox='{view_box}' preserveAspectRatio='none'><rect width='8' height='8' fill='lime'/></svg>\")}}\
        </style><div id=t></div>"), 80, 80);
    // Control: the same image with a non-empty viewBox loads and paints.
    assert_eq!(rgb(&page("0 0 8 8"), 4, 4), (0, 255, 0), "the control image paints");
    let pm = page("0 0 8 0");
    for (x, y) in [(0, 0), (4, 0), (4, 4), (4, 30)] {
        assert_eq!(rgb(&pm, x, y), (255, 255, 255), "({x}, {y})");
    }
}

/// css-color-4 §currentcolor (WPT `box-shadow-currentcolor`): an inherited
/// `currentcolor` shadow resolves against the inheriting element's color,
/// not the parent's.
#[test]
fn inherited_currentcolor_box_shadow_uses_the_childs_color() {
    let pm = render("<style>body{margin:0;background:white}\
        div{color:transparent;box-shadow:10px 10px currentcolor}\
        p{margin:0;width:40px;height:40px;color:rgb(0,200,0);box-shadow:inherit}</style>\
        <div style='width:80px;padding:0'><p></p></div>", 120, 120);
    assert_eq!(rgb(&pm, 45, 45), (0, 200, 0), "the child's shadow takes its own color");
}

/// css-backgrounds-3 §4.3 (WPT `clip-border-area-missing-border`): a
/// `hidden` border side has a computed width of zero, like `none`, so the
/// padding box reaches that edge.
#[test]
fn hidden_border_side_has_zero_width() {
    let pm = render("<style>body{margin:0;background:white}\
        #t{width:100px;height:40px;border:20px solid blue;border-right-style:hidden;\
        background:green;background-clip:padding-box}#n{width:10px;height:10px;background:red;display:inline-block}</style>\
        <div id=t></div>", 200, 100);
    assert_eq!(rgb(&pm, 10, 30), (0, 0, 255), "left border");
    assert_eq!(rgb(&pm, 115, 30), (0, 128, 0), "padding box");
    assert_eq!(rgb(&pm, 125, 30), (255, 255, 255), "no right border width");
}

/// css-backgrounds-3 §2.11.2 for SVG images (WPT `background-image-007`):
/// a background SVG is an image document, so its root element's background
/// paints the image canvas, here the whole 60px positioning area.
#[test]
fn background_svg_root_background_paints_the_image_canvas() {
    let pm = render("<style>body{margin:0;background:white}\
        #t{width:60px;height:60px;background-color:red;background-image:url(\"data:image/svg+xml,\
        <svg xmlns='http://www.w3.org/2000/svg' style='background: rgb(0,128,0)'></svg>\")}\
        </style><div id=t></div>", 80, 80);
    for (x, y) in [(1, 1), (30, 30), (58, 58)] {
        assert_eq!(rgb(&pm, x, y), (0, 128, 0), "({x}, {y})");
    }
}

/// Background positions and sizes in `ch` use the element's measured font,
/// as `width` does (WPT css-text `white-space/pre-wrap-013`:
/// `0.5ch 0/2ch 2ch` in Ahem). They used to take the fontless 0.5em `ch`.
#[test]
fn background_ch_lengths_use_the_measured_font_like_width() {
    let pm = render("<style>body{margin:0;background:white;font:100px monospace}\
        div{height:10px}\
        #a{width:8ch;background:linear-gradient(green,green) 1ch 0/2ch 100% no-repeat}\
        </style><div id=a></div><div></div><div style='display:flex'><div style='width:1ch'></div><div style='width:2ch;background:blue'></div></div>", 1000, 40);
    let span = |y: u32, color: (u8, u8, u8)| {
        let xs: Vec<u32> = (0..1000).filter(|&x| rgb(&pm, x, y) == color).collect();
        (xs.first().copied(), xs.last().copied())
    };
    let green = span(5, (0, 128, 0));
    let blue = span(25, (0, 0, 255));
    assert!(blue.0.is_some_and(|x| x > 50), "1ch of a 100px monospace font is over 50px: {blue:?}");
    // A fractional `ch` antialiases the gradient's edge pixels.
    let near = |a: Option<u32>, b: Option<u32>| a.zip(b).is_some_and(|(a, b)| a.abs_diff(b) <= 1);
    assert!(near(green.0, blue.0) && near(green.1, blue.1),
        "the 1ch 0/2ch background matches a 2ch box after a 1ch box: {green:?} vs {blue:?}");
}

/// css-backgrounds-3 §5.2 (WPT `background-clip-content-box-with-border-radius-002`):
/// a uniform solid ring whose inner radii overflow the padding box keeps the
/// unreduced inner curve. A 100% corner on a 100px box with 25px borders has
/// a 75px inner curve centred at (100, 100); the stroked centreline was
/// clamped to its 75px box, so the ring's inner edge bulged inwards and left
/// a white crescent between it and the content-clipped background.
#[test]
fn rounded_ring_inner_curve_is_not_reduced_to_fit_the_padding_box() {
    let pm = render("<style>body{margin:0;background:white}</style>\
        <div style='width:50px;height:50px;border:25px solid black;border-radius:100% 0 0 0;\
        background-color:black;background-clip:content-box'></div>", 120, 120);
    for y in 0..100u32 {
        for x in 0..100u32 {
            let d = ((100.0 - x as f32 - 0.5).powi(2) + (100.0 - y as f32 - 0.5).powi(2)).sqrt();
            if d < 98.5 {
                // The two antialiased edges meeting at the 75px curve leave
                // at most a quarter of white there; the old crescent was white.
                assert!(rgb(&pm, x, y).0 < 80, "({x}, {y}) at distance {d} lies inside the ring or content: {:?}",
                    rgb(&pm, x, y));
            }
        }
    }
}

/// css-overflow-3 §2 (WPT `inset-box-shadow-scroll`): a scroll container's
/// scrollbars sit between its padding box and its border, so an inset
/// shadow is cast inside the padding box less the scrollbar. It used to run
/// on under the vertical scrollbar.
#[test]
fn inset_box_shadow_stops_at_the_scrollbar() {
    let pm = render("<style>body{margin:0;background:white}\
        #t{width:200px;height:100px;overflow-y:scroll;overflow-x:hidden;background:white;\
        box-shadow:inset 0 10px rgb(0,128,0)}\
        #t div{height:300px}</style><div id=t><div></div></div>", 260, 140);
    let green = |x: u32| rgb(&pm, x, 5) == (0, 128, 0);
    let bar_start = (0..240u32).find(|&x| !green(x)).expect("the shadow ends");
    assert!(bar_start < 200, "a vertical scrollbar takes width from the 200px padding box: {bar_start}");
    assert!((bar_start..200).all(|x| !green(x)), "no shadow under the scrollbar from x={bar_start}");
}

/// css-break-3 §5.4 `slice` (WPT `box-shadow/slice-inline-fragmentation-001`):
/// each line fragment of a broken inline box shows its slice of the
/// unbroken strip's shadow, so a shadow offset down appears under every
/// line, and only the last fragment's shadow runs past its right edge. The
/// shadow used to be cast from the union of the fragments, whose own box
/// hid it everywhere but under the last line.
#[test]
fn inline_box_shadow_is_sliced_per_line_fragment() {
    let pm = render("<style>body{margin:0;background:white}</style>\
        <div style='font:16px/40px sans-serif;width:300px'><span style='background:rgb(0,255,255);\
        color:transparent;box-shadow:5px 5px rgb(0,0,0)'>xxxx<br>xxxx<br>xxxx</span></div>", 320, 140);
    let cyan: Vec<u32> = (0..140).filter(|&y| rgb(&pm, 10, y) == (0, 255, 255)).collect();
    let runs: Vec<(u32, u32)> = cyan.iter().fold(Vec::new(), |mut runs: Vec<(u32, u32)>, &y| {
        match runs.last_mut() { Some(run) if run.1 + 1 == y => run.1 = y, _ => runs.push((y, y)) }
        runs
    });
    assert_eq!(runs.len(), 3, "three line fragments: {runs:?}");
    for (index, &(_, bottom)) in runs.iter().enumerate() {
        assert_eq!(rgb(&pm, 10, bottom + 3), (0, 0, 0), "shadow under fragment {index}");
    }
    // Only the last fragment's shadow passes its right edge.
    let right_edge = |top: u32| (0..320u32).rev().find(|&x| rgb(&pm, x, top + 2) == (0, 255, 255)).unwrap();
    let (first, last) = (runs[0], runs[2]);
    assert_ne!(rgb(&pm, right_edge(first.0) + 3, first.0 + 8), (0, 0, 0), "no shadow past the first fragment's end");
    assert_eq!(rgb(&pm, right_edge(last.0) + 3, last.0 + 8), (0, 0, 0), "the strip's end casts its shadow");
}

/// css-backgrounds-4 `background-clip: text` (WPT
/// `background-clip/clip-text-text-decorations`): text decorations are part
/// of the text the background is clipped to, so a transparent-coloured
/// underline shows the background. Only glyph coverage took the fill.
#[test]
fn clip_text_background_fills_text_decorations() {
    let pm = render("<style>body{margin:0;background:white}\
        div{font:40px/80px sans-serif;color:transparent;background-color:rgb(0,128,0);background-clip:text;\
        text-decoration:underline;text-decoration-thickness:8px;width:max-content}</style><div>AVAV</div>", 300, 100);
    let green = |x: u32, y: u32| rgb(&pm, x, y) == (0, 128, 0);
    let glyph_columns: Vec<u32> = (0..300).filter(|&x| (0..100).any(|y| green(x, y))).collect();
    let (left, right) = (*glyph_columns.first().expect("the text is filled"), *glyph_columns.last().unwrap());
    let longest_run = |y: u32| (left..=right).fold((0u32, 0u32), |(best, run), x|
        if green(x, y) { (best.max(run + 1), run + 1) } else { (best, 0) }).0;
    let widest = (0..100).map(longest_run).max().unwrap();
    assert!(widest as f32 >= 0.9 * (right - left) as f32,
        "an underline row spans the text: {widest}px of {}px", right - left);
}

/// Colours of the pixels in a rendering, counted.
fn colour_counts(pm: &Pixmap) -> std::collections::HashMap<(u8, u8, u8), usize> {
    let mut counts = std::collections::HashMap::new();
    for y in 0..pm.height() { for x in 0..pm.width() { *counts.entry(rgb(pm, x, y)).or_insert(0) += 1; } }
    counts
}

/// css-backgrounds-4 `background-clip: text` with `background-blend-mode`
/// (WPT `clip-text-blend-mode`): the layers blend with each other inside
/// the glyphs. Red differenced with yellow over red is lime; neither layer
/// shows on its own and nothing paints outside the text.
#[test]
fn clip_text_layers_blend_with_each_other_inside_the_glyphs() {
    let pm = render("<style>body{margin:0;background:white}\
        div{font:80px/100px sans-serif;color:transparent;width:max-content;\
        background-image:linear-gradient(#f00,#f00),linear-gradient(#ff0,#ff0);background-color:red;\
        background-blend-mode:difference,normal;background-clip:text}</style><div>XH</div>", 260, 100);
    let counts = colour_counts(&pm);
    assert!(counts.get(&(0, 255, 0)).copied().unwrap_or(0) > 200, "lime glyphs: {counts:?}");
    for unblended in [(255, 0, 0), (255, 255, 0)] {
        assert!(counts.get(&unblended).copied().unwrap_or(0) < 10, "{unblended:?} shows: {counts:?}");
    }
    assert_eq!(rgb(&pm, 170, 50), (255, 255, 255), "nothing paints outside the text");
}

/// WPT `background-clip-text-and-blend-mode` `.middle-background`: a
/// text-clipped top layer blends with a border-box color under it. The box
/// shows cyan; the glyphs show lime differenced with cyan, which is blue.
#[test]
fn clip_text_top_layer_blends_with_border_box_layers() {
    let pm = render("<style>body{margin:0;background:white}\
        div{font:80px/100px sans-serif;color:transparent;width:200px;\
        background-image:linear-gradient(lime,lime),linear-gradient(transparent,transparent);\
        background-clip:text,border-box;background-color:cyan;background-blend-mode:difference,normal}</style>\
        <div>XH</div>", 300, 100);
    let counts = colour_counts(&pm);
    assert!(counts.get(&(0, 0, 255)).copied().unwrap_or(0) > 200, "blue glyphs: {counts:?}");
    assert!(counts.get(&(0, 255, 0)).copied().unwrap_or(0) < 10, "the lime layer is clipped to the text: {counts:?}");
    assert_eq!(rgb(&pm, 198, 2), (0, 255, 255), "the color fills the border box");
    assert_eq!(rgb(&pm, 240, 50), (255, 255, 255));
}

/// css-backgrounds-4 `background-clip: text` with an image layer (WPT
/// `clip-text-multiline-background-image`): the image fills the glyphs
/// only, not the box.
#[test]
fn clip_text_image_layer_fills_only_the_glyphs() {
    let pm = render("<style>body{margin:0;background:white}\
        div{font:80px/100px sans-serif;color:transparent;width:200px;background-clip:text;\
        background-image:url(\"data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'>\
        <rect width='10' height='10' fill='rgb(0,128,0)'/></svg>\")}</style><div>XH</div>", 300, 100);
    let counts = colour_counts(&pm);
    let green = counts.get(&(0, 128, 0)).copied().unwrap_or(0);
    assert!(green > 200, "green glyphs: {counts:?}");
    assert!(green < 200 * 100 / 2, "the image is clipped to the text: {green}px green");
    assert_eq!(rgb(&pm, 198, 2), (255, 255, 255));
}

/// The coverage bitmap of a decoration line under `background-clip: text`
/// spans only the line's part inside the target surface: an underline
/// about 10⁶px long still paints (and allocates a surface-sized bitmap).
#[test]
fn clip_text_decoration_coverage_is_bounded_by_the_surface() {
    let pm = render("<style>body{margin:0;background:white}\
        div{font:40px/80px sans-serif;color:transparent;background-color:rgb(0,128,0);background-clip:text;\
        text-decoration:underline;text-decoration-thickness:8px;word-spacing:1000000px;white-space:nowrap}</style>\
        <div>A B</div>", 300, 100);
    let row = (0..100).find(|&y| (100..250).all(|x| rgb(&pm, x, y) == (0, 128, 0)));
    assert!(row.is_some(), "the underline crosses the surface");
}

/// css-text-decor-4 §3.3: `currentcolor` in the `text-emphasis` shorthand is
/// the color, so the marks still apply (WPT css-backgrounds
/// `clip-text-text-emphasis-ref`: `filled dot currentColor`).
#[test]
fn text_emphasis_shorthand_accepts_currentcolor() {
    let mut style = crate::types::ComputedStyle::default();
    crate::css::apply_property(&mut style, "text-emphasis", "filled dot currentColor");
    // Computed form drops the default `filled` (shortest serialization; WPT
    // css-text-decor `parsing/text-emphasis-style-computed`: `filled circle`
    // computes to `circle`; Chrome 157 gives `dot` here).
    assert_eq!(style.text.text_emphasis_style, "dot");
    assert_eq!(style.text.text_emphasis_color, None);
    crate::css::apply_property(&mut style, "text-emphasis-color", "red");
    crate::css::apply_property(&mut style, "text-emphasis-color", "currentcolor");
    assert_eq!(style.text.text_emphasis_color, None);
}

/// css-backgrounds-4 `background-clip: border-area text` (WPT
/// `clip-border-area-text`): the union of the border area and the text.
#[test]
fn clip_border_area_text_paints_the_ring_and_the_glyphs() {
    let mut style = crate::types::ComputedStyle::default();
    crate::css::apply_property(&mut style, "background-clip", "text border-area");
    assert_eq!(style.background.background_clip, crate::types::BackgroundClip::BorderAreaText);
    let pm = render("<style>body{margin:0;background:white}\
        div{width:200px;height:100px;box-sizing:border-box;border:20px solid transparent;\
        font:bold 50px/60px sans-serif;color:transparent;background-clip:border-area text;\
        background-image:linear-gradient(blue,blue)}</style><div>HH</div>", 220, 120);
    assert_eq!(rgb(&pm, 5, 50), (0, 0, 255), "the border area is painted");
    assert_eq!(rgb(&pm, 190, 90), (0, 0, 255));
    assert_eq!(rgb(&pm, 150, 75), (255, 255, 255), "the padding box outside the text is not");
    let blue_inside = (20..180).flat_map(|x| (20..80).map(move |y| (x, y)))
        .filter(|&(x, y)| rgb(&pm, x, y) == (0, 0, 255)).count();
    assert!(blue_inside > 300, "the glyphs are painted: {blue_inside}px");
}

/// css-backgrounds-4 `border-area` on an inline broken across lines (WPT
/// `clip-border-area-box-decoration-break`): each fragment clips to its own
/// border area, and `slice` leaves no border at the break.
#[test]
fn clip_border_area_follows_inline_fragments() {
    let pm = render("<style>body{margin:0;background:white}div{width:60px;font:20px/40px monospace}\
        span{border:10px solid transparent;background:rgb(0,128,0);background-clip:border-area;color:transparent}</style>\
        <div><span>aaa bbb</span></div>", 120, 100);
    assert_eq!(rgb(&pm, 3, 20), (0, 128, 0), "the first fragment's start border");
    assert_eq!(rgb(&pm, 3, 60), (255, 255, 255), "no start border after a sliced break");
}
