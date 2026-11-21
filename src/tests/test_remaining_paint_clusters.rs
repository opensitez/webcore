//! Paint fixes from the "Remaining paint clusters" tracker row
//! (data/wcdoc/cssgaps.md).

use crate::{Document, Renderer};
use tiny_skia::Pixmap;

fn render(html: &str, w: u32, h: u32) -> (Renderer, Document, Pixmap) {
    // Ahem from the WPT corpus, as `probe_wpt_reftests` loads it.
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    let _ = fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf"));
    let mut renderer = Renderer::from_font_system(fonts);
    let mut doc = renderer.load_html_vp(html, w as f32, h as f32);
    let mut pixels = Pixmap::new(w, h).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    (renderer, doc, pixels)
}

fn rgb(pixels: &Pixmap, x: u32, y: u32) -> [u8; 3] {
    let p = pixels.pixel(x, y).unwrap();
    [p.red(), p.green(), p.blue()]
}

fn near(actual: [u8; 3], expected: [u8; 3]) -> bool {
    actual.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 3)
}

/// WPT filter-effects `backdrop-filter-fixed-clip`: a backdrop-filter painted
/// after a fixed-position box (so in a later paint segment) still sees what
/// is beneath it, the fixed box included.
#[test]
fn backdrop_filter_after_a_fixed_box_samples_the_composited_backdrop() {
    let page = |overflow: &str, fixed: bool| format!("<!doctype html><style>body{{margin:0}}\
        div{{position:absolute;width:200px;height:200px}}#A{{overflow:{overflow};top:100px;left:0}}\
        #B{{background:green}}#F{{position:fixed;background:#f008;top:140px;left:40px}}\
        #T{{background:#fff8;top:90px;left:90px;backdrop-filter:invert(1)}}</style>\
        <div id=A><div id=B>{}<div id=T></div></div></div>", if fixed { "<div id=F></div>" } else { "" });
    // No fixed box: inverted green under the translucent white.
    let (_, _, plain) = render(&page("hidden", false), 400, 400);
    assert!(near(rgb(&plain, 140, 240), [255, 196, 255]), "{:?}", rgb(&plain, 140, 240));
    for overflow in ["hidden", "visible"] {
        let (_, _, pixels) = render(&page(overflow, true), 400, 400);
        // Backdrop: #f008 over green = #883c00; inverted #77c3ff; #fff8 over it.
        let expected = [0xbf, 0xe2, 0xff];
        assert!(near(rgb(&pixels, 140, 240), expected), "{overflow}: {:?}", rgb(&pixels, 140, 240));
    }
}

/// WPT filter-effects `svg-filter-primitive-units-user-space`: a CSS box's
/// `filter: url()` whose primitives use `userSpaceOnUse` resolves percentage
/// subregions against the box (Chrome 155), not the defining `<svg>`.
#[test]
fn user_space_primitive_percentages_resolve_against_the_filtered_box() {
    let (_, _, pixels) = render("<!doctype html><style>body{margin:0}</style>\
        <svg width='300' height='300' style='position:absolute;left:300px'><filter id='f' primitiveUnits='userSpaceOnUse'>\
        <feFlood flood-color='green' width='100%' height='100%'/></filter></svg>\
        <div style='width:100px;height:100px;background:red;transform:translate(10px,10px);filter:url(#f)'></div>", 400, 300);
    // The flood starts at the filter region's corner (-10%, -10%), 100x100.
    assert_eq!(rgb(&pixels, 50, 50), [0, 128, 0]);
    assert_eq!(rgb(&pixels, 98, 98), [0, 128, 0]);
    assert_eq!(rgb(&pixels, 105, 105), [255, 255, 255], "not 120% of the box");
}

/// WPT filter-effects `svg-external-filter-resource`: SVG content whose
/// `filter` names a `<filter>` in another document.
#[test]
fn inline_svg_content_uses_a_filter_from_an_external_document() {
    let dir = std::env::temp_dir().join(format!("wc-external-filter-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("hue.svg"), "<svg xmlns='http://www.w3.org/2000/svg' width='0' height='0'>\
        <filter id='MyFilter' color-interpolation-filters='sRGB'><feColorMatrix type='hueRotate' values='90'/></filter></svg>").unwrap();
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_with_base("<!doctype html><style>body{margin:0}</style><svg>\
        <rect width='100' height='100' fill='rgb(71.79%, 28.82%, 0%)' filter='url(hue.svg#MyFilter)'/></svg>",
        &format!("file://{}/", dir.display()), 200.0, 200.0);
    let mut pixels = Pixmap::new(200, 200).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    let _ = std::fs::remove_dir_all(&dir);
    let [r, g, b] = rgb(&pixels, 50, 50);
    assert!(r < 12 && (120..=136).contains(&g) && b < 12, "hue-rotated to green: {:?}", [r, g, b]);
}

/// css-masking-1: a mask changes what paints, not what is hit; a fully
/// transparent mask still leaves the box hit-testable, unlike `clip-path`.
#[test]
fn masks_never_affect_hit_testing() {
    let (_, doc, pixels) = render("<!doctype html><style>body{margin:0}div{position:absolute;top:0;width:100px;height:100px;background:red}</style>\
        <div id=masked style='left:0;mask-image:linear-gradient(transparent,transparent)'></div>\
        <div id=svgmasked style='left:120px;mask:url(#m)'></div>\
        <div id=clipped style='left:240px;clip-path:inset(0 50px 0 0)'></div>\
        <svg width=0 height=0><mask id=m><rect width='10' height='10' fill='white'/></mask></svg>", 400, 200);
    assert_eq!(rgb(&pixels, 50, 50), [255, 255, 255], "masked out");
    let masked = doc.get_element_by_id("masked").unwrap();
    let svg_masked = doc.get_element_by_id("svgmasked").unwrap();
    let clipped = doc.get_element_by_id("clipped").unwrap();
    assert_eq!(doc.element_from_point(50.0, 50.0), Some(masked));
    assert_eq!(doc.element_from_point(170.0, 50.0), Some(svg_masked));
    assert_eq!(doc.element_from_point(260.0, 50.0), Some(clipped));
    assert_ne!(doc.element_from_point(320.0, 50.0), Some(clipped), "clip-path does clip hit testing");
}

/// WPT css-backgrounds `linear-gradient-currentcolor-first-line`: an inline
/// box on the first line inherits `color` from `::first-line`, and its
/// background gradient's `currentcolor` follows.
#[test]
fn first_line_inline_gradient_currentcolor_takes_the_first_line_color() {
    let (_, _, pixels) = render("<!doctype html><style>body{margin:0}div{color:red;font:20px/1 monospace}\
        div::first-line{color:green}span{background-image:linear-gradient(currentcolor,currentcolor)}\
</style><div><span>Green</span></div>\
        <div style='width:5ch'>xxxxx <span id=second>Red</span></div>\
        <div><b style='color:blue'><span>Blue</span></b></div>", 300, 200);
    // The first line's span: green; a span on a later line keeps its own red.
    // (A gradient fill may round 128 to 127.)
    let [r, g, b] = rgb(&pixels, 3, 10);
    assert!(r < 4 && g.abs_diff(128) <= 2 && b < 4, "first-line span background is green: {:?}", [r, g, b]);
    assert_eq!(rgb(&pixels, 1, 50), [255, 0, 0], "a span on the second line keeps its colour");
    // A span inside an inline that sets `color` inherits that colour.
    let [r, g, b] = rgb(&pixels, 3, 70);
    assert!(r < 4 && g < 4 && b > 250, "nested span keeps its parent's colour: {:?}", [r, g, b]);
}

/// WPT css-writing-modes `table-cell-valign-001`..`004`: where two `inset`
/// sides of different shades meet, the corner pixel is covered by the
/// border, without a seam of the background underneath.
#[test]
fn inset_border_corners_hide_the_background() {
    for style in ["inset", "outset"] {
        let (_, _, pixels) = render(&format!("<!doctype html><style>body{{margin:0}}\
            div{{width:18px;height:18px;border:1px {style} rgb(128,128,128);background:red}}</style><div></div>"), 40, 40);
        for (x, y) in [(19, 0), (0, 19)] {
            let [r, g, b] = rgb(&pixels, x, y);
            assert!(r.abs_diff(g) <= 2 && g.abs_diff(b) <= 2,
                "{style} corner ({x},{y}) is grey, not mixed with the red background: {:?}", [r, g, b]);
        }
    }
}

/// WPT css-writing-modes `scrollbar-vertical-rl`: the default scrollbar
/// track is opaque, so the scroller's background does not show through.
#[test]
fn default_scrollbar_track_hides_the_scroller_background() {
    for mode in ["horizontal-tb", "vertical-rl"] {
        let (_, _, pixels) = render(&format!("<!doctype html><style>body{{margin:0}}\
            div{{width:100px;height:100px;overflow:scroll;background:red;writing-mode:{mode}}}</style><div></div>"), 200, 200);
        // Every pixel of the box is either its red background or grey bar,
        // never a mix of the two.
        let mut grey = 0;
        for y in 0..100 {
            for x in 0..100 {
                let [r, g, b] = rgb(&pixels, x, y);
                let is_grey = r.abs_diff(g) <= 2 && g.abs_diff(b) <= 2;
                assert!(is_grey || [r, g, b] == [255, 0, 0],
                    "{mode}: pixel ({x},{y}) mixes red into the scrollbar: {:?}", [r, g, b]);
                grey += is_grey as u32;
            }
        }
        assert!(grey >= 2 * 100 * 4, "{mode}: both scrollbars paint ({grey} grey pixels)");
    }
}

fn dark_pixels(pixels: &Pixmap, x0: u32, y0: u32, x1: u32, y1: u32) -> usize {
    (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y)))
        .filter(|&(x, y)| rgb(pixels, x, y).iter().all(|c| *c < 96)).count()
}

/// WPT css-contain `contain-layout-016` / `contain-paint-020`: a
/// `position: relative; z-index: -1` inline (a stacking context without
/// lines of its own) paints its text under the stacking context it sits in,
/// before that context's in-flow content. Its text used to vanish: the
/// inline painted before the block that holds its lines recorded them.
#[test]
fn negative_z_index_inline_paints_its_text_inside_a_stacking_context() {
    let page = |div: &str, inner: &str| format!("<!doctype html><style>body{{margin:0;font:40px/1 Ahem,monospace}}\
        div{{{div}}}span{{position:relative;z-index:-1}}</style><div>{inner}</div>");
    for div in ["contain:layout;background:white", "contain:paint;background:white", "opacity:.99;background:white",
        "contain:layout"] {
        let (_, _, pixels) = render(&page(div, "<span>PASS</span>"), 300, 100);
        assert!(dark_pixels(&pixels, 0, 0, 200, 40) > 200, "{div}: text missing");
        let (_, _, pixels) = render(&page(div, "<b><span>PASS</span></b>"), 300, 100);
        assert!(dark_pixels(&pixels, 0, 0, 200, 40) > 200, "{div}, nested inline: text missing");
        // The nested positive-z inline inside the negative-z one paints too.
        let (_, _, pixels) = render(&page(div, "<span>PA<i style='position:relative;z-index:1'>SS</i></span>"), 300, 100);
        assert!(dark_pixels(&pixels, 0, 0, 200, 40) > 200, "{div}, nested stacking context: text missing");
        // ... and not twice: a translucent run paints with a single coverage.
        let (_, _, pixels) = render(&page(div, "<span style='color:rgba(0,0,0,.5)'>PASS</span>"), 300, 100);
        assert!(dark_pixels(&pixels, 0, 0, 200, 40) == 0, "{div}: translucent text painted twice");
    }
    // No stacking context: the inline paints under the root's in-flow
    // block backgrounds (CSS 2.1 Appendix E), so the div's background hides it.
    let (_, _, pixels) = render(&page("background:white", "<span>PASS</span>"), 300, 100);
    assert_eq!(dark_pixels(&pixels, 0, 0, 200, 40), 0, "negative z-index inline must paint under the div background");
    let (_, _, pixels) = render(&page("margin:0", "<span>PASS</span>"), 300, 100);
    assert!(dark_pixels(&pixels, 0, 0, 200, 40) > 200, "no background: the text shows");
}

/// CSS 2.1 Appendix E §E.2 step 8: a `position: relative` inline with
/// `z-index: auto` paints as if it formed a stacking context: its background
/// first, then its text, after the line's other text (the reference of WPT
/// css-pseudo `highlight-painting-001`). Its background used to cover its
/// own glyphs, which stayed with the line.
#[test]
fn relative_inline_paints_its_text_over_its_own_background() {
    let page = |outer: &str| format!("<!doctype html><style>body{{margin:0;font:40px/1 Ahem,monospace}}\
        p{{margin:0;position:relative}}p>span{{{outer}}}p>span>span{{background:#c0c0c0;position:relative}}</style>\
        <p><span>q<span>uic</span>k</span></p>");
    for outer in ["position:absolute;top:0;left:0", "position:relative", "position:static"] {
        let (_, _, pixels) = render(&page(outer), 300, 100);
        for x in [60, 100, 140] {
            assert_eq!(rgb(&pixels, x, 20), [0, 0, 0], "{outer}: glyph at x={x} under its background");
        }
        assert_eq!(rgb(&pixels, 20, 20), [0, 0, 0], "{outer}: q");
        assert_eq!(rgb(&pixels, 180, 20), [0, 0, 0], "{outer}: k");
    }
    // The relative inline's background covers the earlier text it overlaps.
    let (_, _, pixels) = render("<!doctype html><style>body{margin:0;font:40px/1 Ahem,monospace}\
        span{background:#c0c0c0;position:relative;left:-20px;padding-left:20px}</style><div>q<span>uic</span>k</div>", 300, 100);
    assert_eq!(rgb(&pixels, 30, 20), [192, 192, 192], "padding over the earlier glyph");
    assert_eq!(rgb(&pixels, 60, 20), [0, 0, 0]);
}

/// WPT css-backgrounds `background-attachment-fixed-inline-002` /
/// `-local-inline-002`: a `vertical-align: top` (or `bottom`) inline box's
/// background covers its content area, not the whole line box. With the
/// strut's font and line height, that area sits a half-leading below the
/// line top, where its glyphs are.
#[test]
fn edge_aligned_inline_background_covers_its_content_area() {
    for align in ["top", "bottom", "baseline"] {
        let (_, _, pixels) = render(&format!("<!doctype html><style>body{{margin:0;color:transparent;\
            font:100px/2 Ahem,monospace}}span{{vertical-align:{align};background:lime}}</style>\
            <div>F</div><div><span>P</span></div>"), 300, 400);
        // Line 2 is y=200..400; the content area is 100px at y=250..350.
        assert_eq!(rgb(&pixels, 50, 225), [255, 255, 255], "{align}: half-leading above");
        assert_eq!(rgb(&pixels, 50, 260), [0, 255, 0], "{align}: content top");
        assert_eq!(rgb(&pixels, 50, 340), [0, 255, 0], "{align}: content bottom");
        assert_eq!(rgb(&pixels, 50, 375), [255, 255, 255], "{align}: half-leading below");
    }
}

/// WPT css-backgrounds `box-shadow-overlapping-001`: CSS 2.1 Appendix E
/// step 7.2.1 paints an inline box's background and shadow after the text
/// of the inline boxes before it on the line, so a span's `-3em` shadow
/// covers the earlier text, while later text still paints over a shadow
/// that reaches it.
#[test]
fn inline_box_shadow_paints_over_earlier_text_and_under_later_text() {
    let page = |shadow: &str| format!("<!doctype html><style>body{{margin:0;font:100px/1 Ahem,monospace;color:red}}\
        span{{color:green;box-shadow:{shadow}}}</style><div>PED<span>PNG</span>PED</div>");
    let (_, _, pixels) = render(&page("-3em 0 0 green"), 900, 100);
    for x in [50, 150, 250] {
        assert_eq!(rgb(&pixels, x, 50), [0, 128, 0], "shadow over the earlier text at x={x}");
    }
    assert_eq!(rgb(&pixels, 350, 50), [0, 128, 0], "the span's own text");
    assert_eq!(rgb(&pixels, 650, 50), [255, 0, 0], "later text");
    let (_, _, pixels) = render(&page("3em 0 0 green"), 900, 100);
    assert_eq!(rgb(&pixels, 50, 50), [255, 0, 0], "earlier text without a shadow over it");
    for x in [650, 750, 850] {
        assert_eq!(rgb(&pixels, x, 50), [255, 0, 0], "later text over the shadow at x={x}");
    }
    // Inside a relatively positioned inline the same order holds within
    // the positioned box's own paint.
    let (_, _, pixels) = render("<!doctype html><style>body{margin:0;font:100px/1 Ahem,monospace;color:red}\
        b{position:relative}span{color:green;box-shadow:-3em 0 0 green}</style><div><b>PED<span>PNG</span></b></div>", 900, 100);
    assert_eq!(rgb(&pixels, 150, 50), [0, 128, 0]);
    assert_eq!(rgb(&pixels, 350, 50), [0, 128, 0]);
}

/// WPT css-position `position-fixed-scroll-nested-fixed`: a fixed box inside
/// a fixed scroller (a stacking context) paints in that context's z-order
/// phase, but its containing block is the viewport, so the scroller's
/// overflow clip does not apply to it (CSS 2.1 §11.1.1) and it covers the
/// scroller's scrollbar.
#[test]
fn fixed_box_inside_a_scrolling_stacking_context_escapes_its_clip() {
    let (_, _, pixels) = render("<!doctype html><style>body{margin:0}</style>\
        <div style='position:fixed;width:100px;height:100px;overflow:scroll;background:red'>\
        <div style='position:fixed;width:200px;height:100px;background:green'></div>\
        <div style='height:500px'></div></div><div style='height:5000px'></div>", 400, 300);
    assert_eq!(rgb(&pixels, 50, 50), [0, 128, 0], "inside the scroller");
    assert_eq!(rgb(&pixels, 93, 50), [0, 128, 0], "over the scroller's scrollbar");
    assert_eq!(rgb(&pixels, 150, 50), [0, 128, 0], "outside the scroller's clip");
    assert_eq!(rgb(&pixels, 250, 50), [255, 255, 255]);
}

/// WPT css-position `position-absolute-under-non-containing-stacking-context`:
/// an absolutely positioned box paints inside the stacking context of a
/// non-positioned `opacity` ancestor, but that ancestor's `overflow: hidden`
/// (and zero height) does not clip it: its containing block is the scroller
/// above.
#[test]
fn absolute_box_escapes_the_overflow_clip_of_a_non_containing_stacking_context() {
    let (_, _, pixels) = render("<!doctype html><style>body{margin:0}</style>\
        <div style='width:200px;height:200px;overflow:auto;position:relative'>\
        <div style='height:0;overflow:hidden;opacity:0.5;margin:50px'>\
        <div style='width:100px;height:100px;position:absolute;background:green'></div></div></div>", 300, 300);
    assert!(near(rgb(&pixels, 100, 100), [128, 192, 128]), "half-transparent green through the opacity: {:?}", rgb(&pixels, 100, 100));
    assert_eq!(rgb(&pixels, 25, 25), [255, 255, 255]);
}

/// WPT CSS2 `inline-formatting-context-001`: a text run after an inline box
/// that starts with several collapsible white-space characters (a newline
/// and an indent) keeps its whole separator advance; the painter used to
/// read the separator's end from `char_x` at the collapsed text's offset.
#[test]
fn word_after_a_collapsed_indent_keeps_its_separator_advance() {
    for separator in ["  ", "\n  ", "\n\t", " \n", " "] {
        let (_, _, pixels) = render(&format!("<!doctype html><style>body{{margin:0;font:20px/1 Ahem,monospace}}\
            </style><div><span>Xest</span>{separator}words <span>if</span></div>"), 400, 40);
        assert_eq!(rgb(&pixels, 95, 10), [255, 255, 255], "{separator:?}: the separator");
        assert_eq!(rgb(&pixels, 105, 10), [0, 0, 0], "{separator:?}: the word starts at 100px");
        assert_eq!(rgb(&pixels, 245, 10), [0, 0, 0], "{separator:?}: the next inline box");
    }
}

/// WPT CSS2 `abspos-022`: a fixed box with `top: auto` after siblings whose
/// margins all collapse through the parent's top takes its static position
/// at the collapsed margin, not twice it.
#[test]
fn static_position_after_margins_collapsing_through_the_parent_top() {
    for (before, expected) in [
        ("<div style='margin:2px'><div style='margin:-4px 20px'><div style='margin:0 0 14px'></div></div></div>", 10),
        ("<div style='margin:0 0 14px'></div>", 14),
        ("<div style='margin:2px'><div style='margin:0 0 14px'></div></div>", 14),
        ("<div style='height:10px;margin-bottom:14px'></div>", 24),
        ("", 0),
    ] {
        let (_, _, pixels) = render(&format!("<!doctype html><style>html,body{{margin:0;padding:0}}</style>{before}\
            <div style='position:fixed;width:100px;height:50px;background:green'></div><div style='height:300px'></div>"),
            200, 200);
        let top = (0..200).find(|&y| rgb(&pixels, 50, y) == [0, 128, 0]);
        assert_eq!(top, Some(expected), "{before}");
    }
}

/// WPT CSS2 `absolute-non-replaced-width-027` / `-max-height-011`: a height
/// stretched between `top` and `bottom` is clamped by `max-height`, and the
/// auto margins then centre the box; `absolute-replaced-width-071`: a
/// replaced box with both insets in a right-to-left containing block keeps
/// `right` and ignores `left` (probe-only, see below).
#[test]
fn stretched_abspos_height_is_clamped_by_max_height() {
    let blue_box = |pixels: &Pixmap| {
        let pts: Vec<(u32, u32)> = (0..300).flat_map(|y| (0..300).map(move |x| (x, y)))
            .filter(|&(x, y)| rgb(pixels, x, y) == [0, 0, 255]).collect();
        let (xs, ys): (Vec<u32>, Vec<u32>) = pts.iter().copied().unzip();
        (*xs.iter().min().unwrap(), *xs.iter().max().unwrap(), *ys.iter().min().unwrap(), *ys.iter().max().unwrap())
    };
    let (_, _, pixels) = render("<!doctype html><style>body{margin:0}#c{position:relative;width:100px;height:100px}\
        #t{position:absolute;background:blue;top:0;bottom:0;left:0;right:0;width:auto;height:auto;margin:auto;\
        max-width:34px;max-height:34px}</style><div id=c><div id=t></div></div>", 300, 300);
    assert_eq!(blue_box(&pixels), (33, 66, 33, 66));
    let (_, _, pixels) = render("<!doctype html><style>body{margin:0}#c{position:relative;width:288px;height:288px}\
        #t{position:absolute;background:blue;top:96px;bottom:96px;height:auto;margin-top:auto;margin-bottom:auto;\
        max-height:48px;width:100%}</style><div id=c><div id=t></div></div>", 300, 300);
    assert_eq!(blue_box(&pixels), (0, 287, 120, 167));
    // The replaced case (`absolute-replaced-width-071`) needs a decoded
    // image's natural size; the WPT probe covers it.
}

/// WPT CSS2 `whitespace-present-1a/1b`: between two consecutive blocks a
/// split inline's middle fragment has no inline-axis edges under
/// `box-decoration-break: slice`, so that line is a phantom one
/// (css-inline-3 §2.1 after csswg-drafts#9344, superseding CSS 2.1
/// §9.4.2's any edge; Chrome 156: `border:3px` gives 20/0/120, with
/// `box-decoration-break: clone` too). Its first or last fragment keeps a
/// line only on the side that has an edge.
#[test]
fn split_inline_middle_fragment_between_blocks_is_phantom() {
    for (border, gap, first, total) in [
        ("border:3px solid blue", 0, 20, 120),
        ("border:3px solid blue;box-decoration-break:clone", 0, 20, 120), ("border-left:3px solid blue", 0, 20, 100),
        ("border-right:3px solid blue", 0, 0, 100), ("padding-left:3px", 0, 20, 100), ("", 0, 0, 80),
    ] {
        let (_, doc, _) = render(&format!("<!doctype html><style>body{{margin:0;font:16px/20px monospace}}</style>\
            <div id=host><span style='{border}'>\n<div id=a style='height:40px'></div>\n<div id=b style='height:40px'></div>\n</span></div>"),
            200, 300);
        let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
        assert_eq!(rect("a").y - rect("host").y, first as f32, "{border}");
        assert_eq!(rect("b").y - rect("a").bottom(), gap as f32, "{border}");
        assert_eq!(rect("host").h, total as f32, "{border}");
    }
}

/// WPT CSS2 `abspos-inline-007`, css-backgrounds `border-radius-012`:
/// collapsible spaces at a line end are removed even before an inline box's
/// closing edge (css-text-3 §4.1.3), so the closing border follows the
/// content; a space before further content on the line stays.
#[test]
fn trailing_collapsible_space_before_a_closing_inline_edge_is_removed() {
    let (_, doc, _) = render("<!doctype html><style>body{margin:0;font:20px/1 Ahem}</style>\
        <div><span id=s style='border-right:2px solid'>a <b>b</b> </span>\n</div>\
        <div><span id=t style='border-right:2px solid'>a <b>b</b> </span>c</div>\
        <div><span id=u style='padding:0 2px'>a <span style='display:inline-block;width:20px;height:5px'></span> </span></div>",
        300, 200);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    assert_eq!(rect("s").w, 62.0, "a, space, b, then the border");
    assert_eq!(rect("t").w, 82.0, "the space before `c` is kept");
    assert_eq!(rect("u").w, 64.0, "an atomic inline is content too");
}

/// WPT CSS2 `abspos/static-inside-inline-002`: a block-level absolutely
/// positioned box inside an inline whose preceding fragment is empty but
/// bordered (`border-left: 100px; margin-left: -100px`, so the edge has no
/// advance) has its static position below that line, which the bordered
/// fragment keeps from being a phantom one (CSS 2.1 §9.4.2, §10.6.4).
#[test]
fn static_position_of_a_block_after_an_edge_only_inline_fragment() {
    let (_, doc, _) = render("<!doctype html><style>body{margin:0}</style><div id=w style='width:100px;height:100px'>\
        <span style='line-height:100px;border-left:100px solid transparent;margin-left:-100px'>\n    \
        <div id=a style='position:absolute;width:10px;height:10px'></div>\n    X\n  </span></div>", 300, 300);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    assert_eq!(rect("a").y, rect("w").y + 100.0);
    // Only an inline-end edge: the opening fragment's line is empty, so the
    // hypothetical box is at the top (WPT CSS2 `static-inside-inline-003`).
    let (_, doc, _) = render("<!doctype html><style>body{margin:0}</style><div id=w style='width:100px;height:100px'>\
        <span style='line-height:100px;border-right:100px solid transparent'>\n    \
        <div id=a style='position:absolute;width:10px;height:10px'></div>\n    X\n  </span></div>", 300, 300);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    assert_eq!(rect("a").y, rect("w").y);
}

/// WPT CSS2 `max-height-080`: a relative offset in `ex` resolves with the
/// box's own font (Ahem's x-height is 0.8em), as its `max-height` does.
#[test]
fn relative_offsets_resolve_ex_with_the_boxs_font() {
    let (_, doc, _) = render("<!doctype html><style>body{margin:0}div{font:20px/1 Ahem}</style>\
        <div id=r style='position:relative;bottom:1ex;left:2ex;height:16px'></div>", 200, 100);
    let rect = doc.get_bounding_client_rect(doc.get_element_by_id("r").unwrap()).unwrap();
    assert_eq!((rect.x, rect.y), (32.0, -16.0));
}

/// WPT css-position `position-relative-table-*`: an inline-block holding
/// only a table (or a block with one) has no in-flow line box of its own
/// and sits with its bottom margin edge on the baseline, as one holding an
/// empty block does; Chrome 154 gives tables no last baseline to propagate.
#[test]
fn an_inline_block_holding_only_a_table_takes_its_bottom_edge_as_baseline() {
    let (_, doc, _) = render("<!doctype html><style>body{margin:0;font:16px/20px Ahem}table{border-collapse:collapse}td{padding:0}\
        .g{display:inline-block;width:100px;height:100px}</style>\
        <div id=l1>x<span class=g><div><table><tr><td>t</td></tr></table></div></span>x</div>\
        <div id=l2>x<span class=g><div><div style='height:30px'></div></div></span>x</div>\
        <div id=l3>x<span class=g><div>t</div></span>x</div>", 300, 400);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    assert!((rect("l1").h - rect("l2").h).abs() < 0.01, "{} vs {}", rect("l1").h, rect("l2").h);
    assert!(rect("l1").h > 104.0 && rect("l1").h < 106.0, "{}", rect("l1").h);
    assert!((rect("l3").h - 100.0).abs() < 0.01, "a text line gives the baseline: {}", rect("l3").h);
}

/// WPT CSS2 `min-height-percentage-003`: a percentage `min-height` on a
/// block holding inline content resolves against its containing block's
/// definite height, like one holding blocks.
#[test]
fn percentage_min_height_of_a_text_block_uses_the_containing_height() {
    let (_, doc, _) = render("<!doctype html><style>html,body{margin:0;height:100%}p{margin:0;min-height:100%}\
        div{margin:0;max-height:10%;overflow:hidden}</style><body><p id=p>t</p><div id=d>t<br>t<br>t<br>t</div></body>",
        200, 300);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    assert_eq!(rect("p").h, 300.0);
    assert_eq!(rect("d").h, 30.0);
}

/// WPT css-variables `vars-font-shorthand-001`, `vars-background-shorthand-001`:
/// an inline-block at a fractional x paints its colour from the pixel-snapped
/// box; its glyphs and a gradient layer start on that same pixel column
/// (glyph rasters take whole-pixel x positions, the positioning area moves
/// with the snap), so no blended column shows the colour beneath.
#[test]
fn glyph_and_gradient_in_an_inline_block_at_a_fractional_x_start_on_the_snapped_column() {
    let (_, _, pixels) = render("<!doctype html><style>body{margin:0}\
        .b{display:inline-block;width:50px;height:50px;background:red;color:green;font:50px/1 Ahem;vertical-align:top}\
        .g{background:linear-gradient(green,green) red;color:transparent}</style>\
        <div><span style='display:inline-block;width:4.4px;height:1px;vertical-align:top'></span><span class=b>X</span>\
        <span style='display:inline-block;width:3.1px;height:1px;vertical-align:top'></span><span class='b g'>X</span></div>",
        200, 60);
    // The first box is at 4.4 → [4, 54); the second at 54.4 + 3.1 = 57.5 → [58, 108).
    for (from, to) in [(4, 54), (58, 108)] {
        assert_eq!(rgb(&pixels, from - 1, 25), [255, 255, 255], "before {from}");
        assert_eq!(rgb(&pixels, to, 25), [255, 255, 255], "after {to}");
        for x in from..to {
            assert_eq!(rgb(&pixels, x, 25), [0, 128, 0], "column {x} of the box at {from}");
        }
    }
}

/// CSS 2.1 §9.4.1: a table cell establishes a block formatting context, so
/// its auto height includes the floats it contains (WPT CSS2
/// `floats-wrap-bfc-001-left-table`; Chrome 154 agrees).
#[test]
fn a_table_cells_auto_height_contains_its_floats() {
    let (_, doc, _) = render("<!doctype html><style>body{margin:0}td{padding:0}</style>\
        <table id=t style='border-spacing:0;width:200px'><tr><td id=c>\
        <div style='float:left;width:50px;height:100px'></div>\
        <div style='height:50px'></div></td></tr></table><div id=n style='height:10px'></div>", 300, 300);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    assert_eq!(rect("c").h, 100.0);
    assert_eq!(rect("t").h, 100.0);
    assert_eq!(rect("n").y, 100.0);
}

/// CSS 2.1 §8.3.1: clearance inhibits margin collapsing, `clear` alone does
/// not. With no float to clear, empty `clear: both` blocks collapse through
/// (WPT CSS2 floats-clear `margin-collapse-135`, `margin-collapse-clear-016`;
/// Chrome 154 agrees).
#[test]
fn clear_without_a_float_does_not_stop_margins_collapsing_through() {
    let (_, doc, _) = render("<!doctype html><style>body{margin:0}div{clear:both}.m{margin:16px 0}</style>\
        <div id=c style='border:16px solid lime'><div class=m><div class=m></div><div class=m></div></div>\
        <div class=m><div style='margin:16px 0 -16px'></div><div class=m></div></div></div>\
        <div id=p style='background:red'><div style='height:100px'></div><div style='clear:both;margin-top:100px'></div></div>\
        <div id=n style='height:10px'></div>", 400, 400);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    assert_eq!(rect("c").h, 32.0, "all margins collapse into one 16px/-16px group: 0");
    assert_eq!(rect("p").h, 100.0, "the last child's margin collapses with the parent's bottom margin");
    assert_eq!(rect("n").y, 32.0 + 100.0 + 100.0);
}

/// CSS 2.1 §8.3.1: a float sibling before a block's first in-flow child does
/// not separate their margins; the margin collapses through the parent's top
/// and the float moves with the parent (WPT CSS2 floats-clear
/// `clear-float-003`; Chrome 154). The float's record must follow the shifted
/// box too: a later sibling still runs beside it.
#[test]
fn a_float_before_the_first_in_flow_child_keeps_the_margins_adjoining() {
    let (_, doc, _) = render("<!doctype html><style>body{margin:0}</style>\
        <div id=p style='width:200px'><div id=f style='float:right;width:10px;height:10px'></div>\
        <div id=m style='margin-top:96px;height:5px'></div></div>\
        <div id=a style='height:20px;margin-bottom:30px'></div>\
        <div id=q style='width:200px;margin-top:50px'><div id=g style='float:left;width:50px;height:50px'></div>\
        <div style='height:5px'></div></div>\
        <div id=n style='height:5px;overflow:hidden'></div>", 400, 400);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    assert_eq!((rect("p").y, rect("p").h), (96.0, 5.0));
    assert_eq!((rect("f").y, rect("m").y), (96.0, 96.0));
    assert_eq!(rect("q").y, rect("a").y + 20.0 + 50.0, "30px and 50px margins collapse to 50px");
    assert_eq!(rect("g").y, rect("q").y);
    assert_eq!((rect("n").x, rect("n").y, rect("n").w), (50.0, rect("q").y + 5.0, 350.0),
        "the next BFC runs beside the float that escaped the shifted box");
}

/// CSS 2.1 §9.5: a block-level replaced element's border box does not overlap
/// a float's margin box (WPT CSS2 floats-clear `floats-039`; Chrome 154).
#[test]
fn a_block_level_replaced_box_sits_beside_a_float() {
    let (_, doc, _) = render("<!doctype html><style>body{margin:0}</style>\
        <div style='width:200px;height:200px'><div style='float:left;width:48px;height:48px'></div>\
        <img id=i style='display:block;width:48px;height:48px;border:10px solid white' src='x'></div>", 300, 300);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    assert_eq!((rect("i").x, rect("i").y, rect("i").w, rect("i").h), (48.0, 0.0, 68.0, 68.0));
}

/// CSS 2.1 §9.5.1 rules 3 and 7: a float is pushed down only by floats
/// beside it. A left float wider than its containing block, with the only
/// right float outside that block, stays on its line and overflows (WPT CSS2
/// `floats-rule3-outside-left-001`; Chrome 154).
#[test]
fn a_float_wider_than_its_containing_block_is_not_pushed_below_unrelated_floats() {
    let (_, doc, _) = render("<!doctype html><style>body{margin:0}</style>\
        <div style='float:left;width:500px;height:500px'>\
        <div style='float:right;width:50px;height:300px'></div>\
        <div style='margin-right:100px'><div id=f style='float:left;width:425px;height:10px'></div></div></div>", 600, 600);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    assert_eq!((rect("f").x, rect("f").y), (0.0, 0.0));
}

/// CSS 2.1 §9.5.2: clearance compares the hypothetical border-top edge with
/// the float bottom where the box ends up, not where its parent laid it out
/// before collapsing the margins above it (WPT CSS2 floats-clear
/// `no-clearance-due-to-large-margin`, `clear-on-parent-with-margins`,
/// `margin-collapse-125`; Chrome 154). `p` is laid out 10px too low before
/// its 10px margin collapses with the 20px above; `r`'s content top moves
/// down by the 150px that collapses through it, past the float.
#[test]
fn clearance_is_measured_where_the_parent_places_the_box() {
    let (_, doc, _) = render("<!doctype html><style>body{margin:0}</style>\
        <div style='float:left;width:100px;height:100px'></div>\
        <div style='margin-bottom:20px;height:10px'></div>\
        <div id=p style='margin-top:10px;border-top:1px solid'><div id=c style='clear:left;height:10px'></div></div>\
        <div id=q style='margin-top:10px'><div id=d style='clear:left;height:10px;margin-top:30px'></div></div>\
        <div style='clear:both'></div>\
        <div style='float:left;width:100px;height:100px'></div>\
        <div id=w style='padding-top:1px'><div id=r><div id=e style='clear:left;margin-top:150px;height:10px'></div></div></div>",
        400, 600);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    assert_eq!((rect("p").y, rect("p").h), (30.0, 80.0));
    assert_eq!(rect("c").y, 100.0, "the border edge lands on the float bottom");
    assert_eq!((rect("q").y, rect("d").y), (140.0, 140.0), "a 30px margin collapsing through needs 30px more clearance");
    let top = rect("w").y;
    assert_eq!((rect("r").y, rect("e").y), (top + 151.0, top + 151.0), "the hypothetical position is already past the float: no clearance");
    assert_eq!(rect("w").h, 161.0);
}

/// CSS 2.1 §8.3.1: a self-collapsing box with clearance still collapses its
/// margins with the following siblings', but that margin does not collapse
/// with the parent's bottom margin (WPT CSS2 floats-clear `margin-collapse-033`,
/// `margin-collapse-clear-012`; Chrome 154).
#[test]
fn a_cleared_self_collapsing_box_keeps_the_following_margins_inside_its_parent() {
    let (_, doc, _) = render("<!doctype html><style>body{margin:0}</style>\
        <div id=a style='width:100px'><div style='float:left;height:1px'></div><div style='clear:left'></div>\
        <div style='margin-top:99px'></div></div>\
        <div id=b style='border-top:1px solid;width:200px'><div style='float:left;width:100px;height:100px'></div>\
        <div id=c style='clear:left;margin-top:40px;margin-bottom:80px'></div><div style='margin-bottom:140px'></div></div>\
        <div id=n style='height:10px'></div>", 400, 600);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    assert_eq!(rect("a").h, 100.0, "1px of clearance, then the 99px margin stays inside");
    assert_eq!(rect("c").y, 201.0, "the border edge sits at the float bottom");
    assert_eq!(rect("b").h, 201.0, "border + 100px float + the 140px group less the 40px above the edge");
    assert_eq!(rect("n").y, 301.0);
}

/// CSS 2.1 §9.5: a float's margin box reaching below its block affects the
/// lines and floats of the next sibling where it really is, after the
/// siblings' margins collapse. The next block was laid out 30px lower (its own
/// margin on top of the previous one's) and moved up without seeing the float
/// (WPT css-ui `outline-028`; Chrome 154: the second float sits beside the
/// first and the text drops below both).
#[test]
fn a_float_reaching_into_the_next_sibling_is_met_after_the_margins_collapse() {
    let (_, doc, _) = render("<!doctype html><style>body{margin:0;font:10px/1 Ahem}.b{width:20px;margin:30px 0}.f{float:left}</style>\
        <div style='width:100px'>\
        <div class=b><div class=f style='margin:20px 0'>X</div><span>X</span></div>\
        <div class=b id=b><div class=f id=g style='margin:20px 0'>X</div><span id=t>X</span></div></div>\
        <div style='width:100px'>\
        <div class=b><div class=f style='margin:20px 0'>X</div><span>X</span></div>\
        <div class=b id=d><span id=v>X</span></div></div>", 300, 400);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    assert_eq!((rect("b").y, rect("b").h), (70.0, 60.0));
    assert_eq!((rect("g").x, rect("g").y), (10.0, 90.0), "the second float sits beside the first one's margin box");
    assert_eq!((rect("t").x, rect("t").y), (0.0, 120.0), "the text drops below both floats");
    assert_eq!((rect("v").x, rect("v").y), (10.0, rect("d").y), "a line beside the earlier sibling's float");
}

/// CSS 2.1 §9.5.2: a cleared box clears only the floats placed before it, not
/// a float inside itself laid out at its hypothetical position (WPT CSS2
/// floats-clear `second-float-inside-empty-cleared-block`, `-after-margin`;
/// Chrome 154). With a definite width the inline-end margin gives way beside
/// a float (§10.3.3), so it does not push a new formatting context below it
/// (`new-fc-beside-float-with-margin`).
#[test]
fn a_cleared_box_ignores_its_own_floats_and_a_fixed_bfc_ignores_its_end_margin() {
    let (_, doc, _) = render("<!doctype html><style>body{margin:0}</style>\
        <div style='float:left;width:100px;height:50px'></div><div style='height:1px'></div>\
        <div id=p style='margin-top:20px'><div id=c style='clear:left'><div id=f style='float:left;width:100px;height:50px'></div></div></div>\
        <div style='clear:both;width:100px'><div style='float:left;width:50px;height:100px'></div>\
        <div id=n style='overflow:hidden;margin-right:1px;width:50px;height:100px'></div></div>", 400, 400);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    assert_eq!((rect("p").y, rect("p").h), (21.0, 29.0));
    assert_eq!((rect("c").y, rect("f").y), (50.0, 50.0));
    assert_eq!((rect("n").x, rect("n").y), (50.0, 100.0));
}

/// CSS 2.1 §8.3.1: a self-collapsing first child's margins collapse through
/// its parent's top, so they are part of the parent's top margin and not of
/// its height, even when a bottom border keeps them from the parent's bottom
/// margin (Chrome 154; WPT CSS2 floats-clear `margin-collapse-157`).
#[test]
fn margins_collapsing_through_the_top_leave_a_bottom_bordered_parent_empty() {
    let (_, doc, _) = render("<!doctype html><style>body{margin:0}</style>\
        <div id=a style='border-bottom:1px solid'><div style='margin:16px'></div></div>\
        <div id=c style='border-bottom:1px solid;margin-top:20px'><div style='margin:16px'></div><div style='margin:30px 0'></div></div>",
        400, 400);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    assert_eq!((rect("a").y, rect("a").h), (16.0, 1.0));
    assert_eq!((rect("c").y, rect("c").h), (47.0, 1.0));
}

/// CSS 2.1 §9.5.2: a float placed by the same parent moves with the parent
/// in the hypothetical position (the cleared box's margin collapsing through
/// the parent's top), so the box needs clearance and the parent stays put
/// (WPT CSS2 floats-clear `margin-collapse-142`; Chrome 154).
#[test]
fn a_sibling_float_moves_with_the_parent_in_the_hypothetical_position() {
    let (_, doc, _) = render("<!doctype html><style>body{margin:0}</style>\
        <div style='overflow:hidden'><div id=p><div style='float:left;width:64px;height:64px'></div>\
        <div id=c style='clear:left;margin:64px 0;height:64px'></div></div></div>", 400, 400);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    assert_eq!((rect("p").y, rect("c").y), (0.0, 64.0));
}

/// CSS 2.1 §9.5.1 rule 5: a float's top is never above an earlier float's
/// top (WPT CSS2 floats `floats-placement-003`); §9.5.2: a cleared float
/// among inline content goes below the floats it clears
/// (`floats-placement-008`; Chrome 154 for both).
#[test]
fn floats_keep_rule_five_and_clear_among_inline_content() {
    let (_, doc, _) = render("<!doctype html><style>body{margin:0}</style>\
        <div style='width:100px;line-height:0'>\
        <div style='float:left;width:20px;height:20px'></div><div style='height:30px'></div>\
        <div style='float:right;width:40px;height:20px'></div>\
        <div id=r style='float:right;clear:right;width:50px;height:50px'></div>\
        <div id=l style='float:left;width:50px;height:50px'></div></div>\
        <div style='clear:both;width:100px;height:100px;position:relative'>\
        <span style='display:inline-block;width:50px;height:50px'></span><div style='float:right;width:50px;height:100px'></div>\
        <div id=c style='float:left;clear:both;width:30px;height:50px'></div></div>", 400, 400);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    assert_eq!(rect("r").y, 50.0);
    assert_eq!((rect("l").x, rect("l").y), (0.0, 50.0), "not above the earlier right float's top");
    assert_eq!(rect("c").y, 200.0, "below the right float that started on the inline-block's line");
}

/// CSS 2.1 §10.3.5: an empty auto-width float nested in an inline shrinks to
/// zero width, so it fits between two inline-blocks on one line (WPT CSS2
/// floats `block-in-inline-become-float`; Chrome 154).
#[test]
fn an_empty_float_nested_in_an_inline_shrinks_to_zero_width() {
    let (_, doc, _) = render("<!doctype html><style>body{margin:0}b{display:inline-block;vertical-align:top;width:50px;height:100px}</style>\
        <div style='width:100px;height:100px'><span><b></b><div id=f style='float:left'></div><b id=h></b></span></div>", 400, 400);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    assert_eq!(rect("f").w, 0.0);
    assert_eq!((rect("h").x, rect("h").y), (50.0, 0.0));
    // A nested float with content still shrinks to that content, and one
    // whose only child has a percentage width keeps the direct-child result.
    let (_, doc, _) = render("<!doctype html><style>body{margin:0}</style>        <div style='width:200px'><span><div id=g style='float:left'><i style='display:block;width:30px;height:5px'></i></div></span></div>        <div style='width:200px'><div id=d style='float:left'><i style='display:block;width:50%;height:5px'></i></div></div>        <div style='width:200px'><span><div id=n style='float:left'><i style='display:block;width:50%;height:5px'></i></div></span></div>", 400, 400);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    assert_eq!(rect("g").w, 30.0);
    assert_eq!(rect("n").w, rect("d").w, "nested and direct floats size alike");
}

/// CSS 2.1 §9.5: a line taller than its float band is fitted again in its own
/// height, so it avoids a rectangular float that starts below the line's top
/// (WPT CSS2 floats `floats-wrap-top-below-inline-001l`; Chrome 154).
#[test]
fn a_tall_line_avoids_a_float_starting_below_its_top() {
    let (_, doc, _) = render("<!doctype html><style>body{margin:0;width:400px}div{float:left;clear:left}\
        span{display:inline-block;vertical-align:top;width:200px;height:50px}</style>\
        <div style='width:50px;height:75px'></div><div style='width:100px;height:75px'></div><span id=a></span><span id=b></span>",
        600, 400);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    assert_eq!((rect("a").x, rect("a").y), (50.0, 0.0));
    assert_eq!((rect("b").x, rect("b").y), (100.0, 50.0));
}

/// css-ruby-1 §3.6 with CSS 2.1 §9.5: a ruby line's annotations sit outside
/// its line box, but the line and its annotations still keep clear of floats
/// over their whole extent, so a ruby beside a 20px float meets the cleared
/// float below it (WPT css-ruby `ruby-with-floats-002`/`-003`; Chrome 157
/// puts the base at x = 100).
#[test]
fn a_ruby_line_with_its_annotation_avoids_a_float_below_its_line_box() {
    for position in ["over", "under"] {
        let (_, doc, _) = render(&format!("<!doctype html><style>body{{margin:0}}</style>\
            <div style='float:left;width:50px;height:20px'></div>\
            <div style='float:left;clear:left;width:100px;height:50px'></div>\
            <ruby id=r style='ruby-position:{position}'>base<rt>annotation</rt></ruby>"), 400, 300);
        let rect = doc.get_bounding_client_rect(doc.get_element_by_id("r").unwrap()).unwrap();
        assert!(rect.x >= 100.0, "{position}: the ruby sits beside both floats, got x = {}", rect.x);
    }
}

/// CSS 2.1 §9.5.2: a cleared new formatting context decides its clearance
/// from its margin collapsing through the parent's top, where the parent's
/// own float moves too; with clearance it sits right below the float (WPT
/// CSS2 floats-clear `adjoining-float-new-fc`; Chrome 154).
#[test]
fn a_cleared_new_formatting_context_gets_clearance_past_its_parents_float() {
    let (_, doc, _) = render("<!doctype html><style>body{margin:0}</style>\
        <div id=o style='width:100px;overflow:hidden'><div><div style='float:left;width:100px;height:50px'></div>\
        <div id=n style='margin-top:300px;clear:left;overflow:hidden;width:100px;height:50px'></div></div></div>", 400, 600);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    assert_eq!((rect("n").y, rect("o").h), (50.0, 100.0));
}

/// CSS 2.1 §10.3.5/§10.3.6: `auto` margins of a float compute to 0, so a
/// floated box with `margin-left: auto` stays at the left content edge (WPT
/// CSS2 floats-clear `float-replaced-width-001`; Chrome 154).
#[test]
fn a_floats_auto_margins_are_zero() {
    let (_, doc, _) = render("<!doctype html><style>body{margin:0}</style>\
        <div style='width:200px'><div id=f style='float:left;margin-left:auto;width:50px;height:50px'></div>\
        <div id=g style='float:right;margin:0 auto;width:50px;height:50px'></div></div>", 400, 400);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    assert_eq!((rect("f").x, rect("g").x), (0.0, 150.0));
}

/// CSS 2.1 §9.5.2: a box with clearance is laid out with its border edge on
/// the floats' bottom, so the lines of a first child whose margin collapses
/// through its top start at the content edge, not beside the cleared float
/// (WPT css-text `hanging-punctuation-allow-end` reference).
#[test]
fn lines_inside_a_cleared_box_do_not_wrap_around_the_cleared_float() {
    let (_, doc, _) = render("<!doctype html><style>body{margin:0;font:20px/1 Ahem}.h{width:5em;margin:1em}</style>\
        <div class=h style='float:left'>12 34</div>\
        <div style='clear:both'><div class=h id=t><span id=s>12</span></div></div>", 400, 400);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    assert_eq!(rect("t").y, 60.0, "the float's margin box ends at 60px; the child's margin is above the edge");
    assert_eq!((rect("s").x, rect("s").y), (20.0, 60.0));
}

/// CSS 2.1 §9.5: a table's border box must not overlap floats; with
/// `width: auto` it shrinks toward its min-content width to fit beside them,
/// over its whole height, before it moves below them (WPT CSS2 floats-clear
/// `table-among-floats-001`, floats `floats-wrap-bfc-002-left-table`;
/// Chrome 157).
#[test]
fn an_auto_width_table_narrows_beside_floats_over_its_whole_height() {
    let (_, doc, _) = render("<!doctype html><style>body{margin:0}table{border-spacing:0}td{padding:0}\
        i{float:left;width:75px;height:100px}b{vertical-align:bottom}</style>\
        <div style='width:200px;overflow:hidden'>\
        <div style='width:75px;height:100px;float:left;clear:left'></div>\
        <div style='width:125px;height:100px;float:left;clear:left'></div>\
        <table id=t><td><i></i><i></i></td></table></div>\
        <div style='width:300px;overflow:hidden'><div style='float:left;width:100px;height:100px'></div>\
        <table id=u><td><b style='display:inline-block;width:150px;height:50px'></b>\
        <b style='display:inline-block;width:150px;height:50px'></b></td></table></div>\
        <div style='width:300px;overflow:hidden'><div style='float:left;width:250px;height:100px'></div>\
        <table id=v><td><b style='display:inline-block;width:100px;height:50px'></b></td></table></div>", 400, 800);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    let t = rect("t");
    assert_eq!((t.x, t.y, t.w, t.h), (125.0, 0.0, 75.0, 200.0), "75px wide beside both floats");
    let u = rect("u");
    assert_eq!((u.x, u.w), (100.0, 200.0), "shrinks to the 200px band");
    let v = rect("v");
    assert_eq!((v.x, v.y - u.y - 100.0, v.w), (0.0, 100.0, 100.0), "a 100px minimum moves below the 50px band");
}

/// CSS 2.1 §9.5.1 rule 2: a left float's outer left edge follows an earlier
/// left float's outer right edge even when that edge lies past the containing
/// block, so a float with a large negative margin lands at the overflowing
/// edge plus its margin (WPT CSS2 floats `negative-margin-float-positioning`;
/// Chrome 157).
#[test]
fn a_negative_margin_float_follows_an_overflowing_float_edge() {
    let (_, doc, _) = render("<!doctype html><style>body{margin:0}</style><div style='width:100px'>\
        <div id=a style='float:left;width:50px;height:100px;margin:0 50px'></div>\
        <div id=b style='float:left;width:50px;height:100px;margin-left:-150px'></div></div>", 400, 300);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    assert_eq!((rect("a").x, rect("b").x, rect("b").y), (50.0, 0.0, 0.0));
}

/// css-position-3 §3.4: a sticky inline whose line is scrolled out of view at
/// its layout position still paints where it sticks; the line holding its
/// text is not culled at that position (WPT css-position
/// `position-sticky-inline`, third scroller).
#[test]
fn a_sticky_inline_paints_when_its_line_is_scrolled_out_of_view() {
    let (mut renderer, mut doc, _) = render("<!doctype html><style>body{margin:0}\
        #s{width:100px;height:200px;overflow-x:hidden;overflow-y:auto;font:25px/1 Ahem}\
        #k{position:sticky;top:50px;color:green}</style>\
        <div id=s><div style='height:500px'><div style='height:100px'></div><div style='height:200px'>\
        <div style='height:50px'></div><span id=k>XXX</span></div></div></div>", 200, 300);
    let scroller = doc.get_element_by_id("s").unwrap();
    doc.element_scroll_to(scroller, 0.0, 250.0);
    let mut pixels = Pixmap::new(200, 300).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    // Clamped by its 300px-tall containing block: content y 275 - 250 = 25.
    assert_eq!(rgb(&pixels, 10, 35), [0, 128, 0]);
    assert_ne!(rgb(&pixels, 10, 80), [0, 128, 0]);
}

/// CSS 2.1 §9.5.1 with css-text-3 `nowrap`: a float with no break
/// opportunity after it shares its line with the content up to the next
/// opportunity; when that line overflows, the float goes below the whole
/// line instead of splitting it (WPT CSS2 floats `float-nowrap-2/7/8/9`;
/// Chrome 157, Firefox).
#[test]
fn a_float_inside_overflowing_nowrap_text_goes_below_the_line() {
    let (_, doc, _) = render("<!doctype html><style>body{margin:0;font:10px/1 Ahem}\
        div{width:100px;white-space:nowrap}i{float:right;width:50px;height:50px}</style>\
        <div id=a>AAAA <i id=f></i> AAAAAAAAAAAA <span id=t>A</span></div>\
        <div id=b style='white-space:normal;clear:both'>AAAA <i id=g></i> AAAA</div>", 400, 300);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    assert_eq!((rect("f").x, rect("f").y), (50.0, 10.0), "below the single overflowing line");
    assert_eq!(rect("t").y, 0.0, "the nowrap line is not split at the float");
    let b = rect("b").y;
    assert_eq!((rect("g").x, rect("g").y - b), (50.0, 0.0), "a break opportunity after the float keeps it on the line");
}

/// CSS 2.1 §9.5: a zero-width left float still stands at the content edge,
/// so a new formatting context with a negative `margin-left` beside it keeps
/// its border box off that edge (WPT CSS2 floats
/// `zero-width-floats-positioning.tentative`; Chrome 157).
#[test]
fn a_negative_margin_bfc_beside_a_zero_width_float_starts_at_the_content_edge() {
    let (_, doc, _) = render("<!doctype html><style>body{margin:0}</style><div style='width:125px'>\
        <div style='float:left;width:0;height:50px'></div>\
        <div style='float:right;clear:left;width:25px;height:50px'></div>\
        <div id=n style='overflow:hidden;margin-left:-50px;height:100px'></div></div>", 400, 300);
    let n = doc.get_bounding_client_rect(doc.get_element_by_id("n").unwrap()).unwrap();
    assert_eq!((n.x, n.y, n.w), (0.0, 0.0, 100.0));
}

/// CSS 2.1 §9.5.1: floats that lead a line, even separated by white space,
/// are all placed before the line looks for room, so the line goes below a
/// later float too (WPT CSS2 floats `floats-placement-004`); a zero-height
/// float narrows a line box that strictly contains its top
/// (`floats-zero-height-wrap-002`; Chrome 157 for both).
#[test]
fn leading_floats_and_zero_height_floats_shape_the_first_lines() {
    let (_, doc, _) = render("<!doctype html><style>body{margin:0}b{display:inline-block;vertical-align:bottom;height:20px;width:300px}</style>\
        <div style='width:100px;display:flow-root'>\
        <div style='width:100px;height:50px;float:left'></div>\
        <div style='width:100px;height:10px;float:right'></div>\
        <span id=a style='display:inline-block;width:100px;height:40px'></span></div>\
        <div style='width:500px;display:flow-root;font-size:12px'>\
        <div style='float:left;width:10px;height:30px'></div>\
        <div style='float:left;clear:left;width:100px;height:0'></div>\
        <b id=b1></b> <b id=b2></b> <b id=b3></b></div>", 600, 400);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    assert_eq!((rect("a").x, rect("a").y), (0.0, 60.0));
    let top = rect("b1").y;
    assert_eq!(rect("b1").x, 10.0);
    assert_eq!((rect("b2").x, rect("b2").y - top), (100.0, 20.0), "past the 0px float at y = 30");
    assert_eq!((rect("b3").x, rect("b3").y - top), (0.0, 40.0));
}

/// CSS 2.1 §9.7: `float` applies to the root element, which is then
/// shrink-to-fit wide and sits at its side of the initial containing block
/// (WPT CSS2 floats `float-root`; Chrome 157).
#[test]
fn a_floated_root_shrinks_to_fit_on_its_side() {
    let (_, doc, _) = render("<!doctype html><style>:root{float:right}body{margin:0}</style>\
        <div style='width:50px;height:10px'></div>", 400, 300);
    let root = &doc.root;
    let html = root.children.iter().find(|child| child.tag == "html").unwrap_or(root);
    assert_eq!((html.layout.border_rect.x, html.layout.border_rect.w), (350.0, 50.0));
}

/// CSS 2.1 §10.5: an inline replaced box's percentage height against an
/// auto-height containing block computes to `auto`, so a `display: inline`
/// iframe with `height="50%"` keeps its 150px default (WPT CSS2
/// `inline-replaced-height-007`; Chrome 157).
#[test]
fn an_inline_iframes_unresolvable_percentage_height_is_auto() {
    let (_, doc, _) = render("<!doctype html><style>body{margin:0}iframe{border:0}</style>\
        <div style='position:relative'><iframe id=f height='50%' style='display:inline'></iframe></div>\
        <div style='height:100px'><iframe id=g style='display:inline;height:50%'></iframe></div>", 400, 400);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    assert_eq!(rect("f").h, 150.0);
    assert_eq!(rect("g").h, 50.0);
}

/// CSS 2.1 §9.5.2: in the hypothetical position of a cleared box, the floats
/// of every ancestor whose top margin still collapses with the box's margins
/// move down with it, not only its parent's own floats, so the box gets
/// clearance past its grandparent's floats and the margins stay inside it
/// (WPT CSS2 floats-clear `adjoining-float-nested-forced-clearance-002`;
/// Chrome 154: the container stays at the top and the cleared box starts at
/// the left float's bottom).
#[test]
fn a_grandparents_floats_move_with_the_hypothetical_position_of_a_cleared_box() {
    let (_, doc, _) = render("<!doctype html><style>body{margin:0}</style>\
        <div id=container style='width:100px'>\
        <div style='float:left;width:25px;height:10px'></div>\
        <div style='float:right;width:25px;height:20px'></div>\
        <div><div id=c style='clear:left'><div>\
        <div style='margin-bottom:40px;margin-top:-20px'></div>\
        <div style='float:left;width:25px;height:20px'></div>\
        <div style='overflow:hidden;width:60px;height:80px;margin-top:-30px'></div>\
        </div></div></div></div>", 400, 400);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    assert_eq!((rect("container").y, rect("c").y), (0.0, 10.0));
}

/// CSS 2.1 §18.4: an inline broken over two lines whose fragments do not
/// meet gets one outline per fragment, not one around their union (WPT
/// css-writing-modes `outline-inline-vlr-006`/`-vrl-006` and the horizontal
/// equivalent; Chrome 157).
#[test]
fn a_split_inlines_disjoint_fragments_get_their_own_outlines() {
    let (_, _, pixels) = render("<!doctype html><style>body{margin:10px}\
        div{width:100px;font:20px/1 Ahem;color:transparent}\
        span{outline:2px solid rgb(0,0,255)}</style><div>AAA <span>B C</span></div>", 200, 100);
    let blue = [0, 0, 255];
    assert!(near(rgb(&pixels, 89, 20), blue), "first fragment's start edge");
    assert!(near(rgb(&pixels, 31, 40), blue), "second fragment's end edge");
    assert!(!near(rgb(&pixels, 50, 9), blue), "no outline across the union's top");
    assert!(!near(rgb(&pixels, 50, 51), blue), "no outline across the union's bottom");
}

/// Blink repaints a non-stacking scroller's scrollbars after its own
/// positioned descendants, but no later: a following positioned sibling still
/// covers them, and an ancestor's overflow clip still clips them (WPT
/// css-anchor-position `anchor-scroll-to-sticky-001`,
/// `position-visibility-anchors-visible-non-intervening-container`; Chrome 157).
#[test]
fn reordered_scrollbars_stay_under_later_positioned_siblings_and_ancestor_clips() {
    let (_, _, pixels) = render("<!doctype html><style>body{margin:0}</style>\
        <div style='width:100px;height:100px;overflow:scroll'>\
        <div style='position:relative;height:300px;background:rgb(255,165,0)'></div></div>\
        <div style='position:absolute;left:0;top:20px;width:100px;height:100px;background:rgb(0,128,0)'></div>\
        <div style='position:absolute;left:200px;top:0;width:50px;height:100px;overflow:hidden'>\
        <div style='width:100px;height:100px;overflow:scroll'>\
        <div style='position:relative;height:300px;background:rgb(255,165,0)'></div></div></div>", 300, 200);
    let green = [0, 128, 0];
    assert!(near(rgb(&pixels, 95, 60), green), "the later sibling covers the vertical bar");
    assert!(near(rgb(&pixels, 50, 95), green), "and the horizontal bar");
    assert!(!near(rgb(&pixels, 95, 10), [255, 165, 0]),
        "the bar still paints above the scroller's own positioned content");
    assert!(near(rgb(&pixels, 290, 50), [255, 255, 255]), "an ancestor's overflow clip hides the inner bar");
}

/// css-position-3 §3.4: a sticky inline nested in a sticky inline moves with
/// both offsets; its text, recorded by the block's line walk, is translated
/// from the scroll it was recorded at, not from the outer inline's shifted
/// context (WPT css-position `position-sticky-nested-inline`; Chrome 157).
#[test]
fn a_sticky_inline_nested_in_a_sticky_inline_moves_with_both() {
    let (mut renderer, mut doc, _) = render("<!doctype html><style>body{margin:0}\
        #s{width:100px;height:200px;overflow-x:hidden;overflow-y:auto;font:25px/1 Ahem}\
        #o{position:sticky;top:50px;color:rgb(0,128,0)}#i{position:sticky;top:60px;color:rgb(255,255,0)}</style>\
        <div id=s><div style='height:500px'><div style='height:100px'></div><div style='height:200px'>\
        <div style='height:50px'></div><span id=o>X<span id=i>XX</span></span></div></div></div>", 200, 300);
    let scroller = doc.get_element_by_id("s").unwrap();
    doc.element_scroll_to(scroller, 0.0, 125.0);
    let mut pixels = Pixmap::new(200, 300).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    // The outer sticks at 50; the inner at 60 (10px below the outer's line).
    assert_eq!(rgb(&pixels, 10, 60), [0, 128, 0]);
    assert_eq!(rgb(&pixels, 40, 80), [255, 255, 0]);
    assert_ne!(rgb(&pixels, 40, 40), [255, 255, 0], "not left at the outer's unshifted line");
}

/// Compositing-1 §3.2: a blended element blends with its stacking context
/// only. Here the `z-index` parent is that context; its content outside
/// the parent's own box has a transparent backdrop, so `difference` leaves
/// the aqua child as is instead of blending it with the white page (red).
/// WPT compositing `mix-blend-mode-blended-element-with-transparent-pixels`.
#[test]
fn a_blend_sees_only_its_stacking_context() {
    let page = |parent: &str| format!("<!doctype html><style>body{{margin:0;background:#fff}}\
        .p{{position:absolute;{parent}background:#00f;width:100px;height:100px;left:10px;top:10px}}\
        .b{{width:120px;height:120px;mix-blend-mode:difference;margin:-10px}}\
        .c{{width:120px;height:120px;background:#0ff}}</style>\
        <div class=p><div class=b><div class=c></div></div></div>");
    let (_, _, pixels) = render(&page("z-index:1;"), 200, 200);
    assert!(near(rgb(&pixels, 2, 2), [0, 255, 255]), "ring: {:?}", rgb(&pixels, 2, 2));
    assert!(near(rgb(&pixels, 60, 60), [0, 255, 0]), "inside: {:?}", rgb(&pixels, 60, 60));
    // Without a stacking context of its own the parent is part of the root
    // group, whose backdrop holds the canvas background (the body's white,
    // propagated): the ring blends with it.
    let (_, _, pixels) = render(&page(""), 200, 200);
    assert!(near(rgb(&pixels, 2, 2), [255, 0, 0]), "root group ring: {:?}", rgb(&pixels, 2, 2));
}

/// Compositing-1 §3.2: the root element group has a transparent backdrop.
/// With no canvas background, a blend at the root sees nothing behind it,
/// not the initial white (WPT `mix-blend-mode-root-element-group`).
#[test]
fn the_root_element_group_has_a_transparent_backdrop() {
    let (_, _, pixels) = render("<!doctype html><style>body{margin:0}\
        div{width:100px;height:100px;background:#0ff;mix-blend-mode:difference}</style><div></div>", 200, 200);
    assert!(near(rgb(&pixels, 50, 50), [0, 255, 255]), "{:?}", rgb(&pixels, 50, 50));
}

/// css-backgrounds-3 §2.11.1/§2.11.2: the canvas background's source paints
/// the whole canvas whatever its box size, so image discovery fetches its
/// images even for a zero-height root (an empty body; WPT compositing
/// `root-element-background-image-transparency-*`), and only for the
/// element paint uses: a body whose background does not propagate (the
/// root has one) paints nothing at zero size and is not fetched.
#[test]
fn canvas_background_images_are_fetched_whatever_the_root_size() {
    let fetched = |css: &str| {
        let mut doc = crate::html::parse_html_with_base(
            &format!("<!doctype html><style>body{{margin:0}}{css}</style><body></body>"), "https://example.test/page.html");
        crate::layout::LayoutEngine::new().layout(&mut doc, 800.0);
        let body = crate::dom::query_selector(&doc.root, "body").expect("body");
        assert_eq!(body.layout.border_rect.h, 0.0, "the body is empty, so the root has no height");
        let mut pending = Vec::new();
        crate::collect_remote_images(&doc.root, &doc.base_url.clone(), 800.0, 600.0, 1.0, &mut Vec::new(), &mut pending);
        pending.into_iter().filter(|(_, _, target, _)| *target == crate::types::PendingImageTarget::Background)
            .map(|(_, _, _, url)| url).collect::<Vec<_>>()
    };
    assert_eq!(fetched("html{background:url(a.png)}"), ["https://example.test/a.png"]);
    assert_eq!(fetched("body{background:url(b.png)}"), ["https://example.test/b.png"], "propagated body");
    assert!(fetched("html{background:white}body{background:url(b.png)}").is_empty(),
        "a body that does not propagate paints nothing at zero size");
}

/// HTML rendering §15.4.1 (Embedded content): an iframe `frameborder` that
/// parses to zero or an error zeroes the UA `2px inset` border widths; any
/// other integer leaves them; an author rule beats the hint (WPT
/// html/rendering `iframe-frameborder`, compositing `mix-blend-mode-iframe-*`).
#[test]
fn iframe_frameborder_zero_or_error_drops_the_ua_border() {
    let (_, doc, _) = render("<style>#author { border-width: 5px }</style>\
        <iframe id=zero frameborder=0></iframe><iframe id=no frameborder=no></iframe>\
        <iframe id=empty frameborder></iframe><iframe id=half frameborder=0.5></iframe>\
        <iframe id=one frameborder=1></iframe><iframe id=minus frameborder=-1></iframe>\
        <iframe id=none></iframe><iframe id=author frameborder=0></iframe>", 800, 300);
    for (id, expected) in [("zero", 0.0), ("no", 0.0), ("empty", 0.0), ("half", 0.0),
        ("one", 2.0), ("minus", 2.0), ("none", 2.0), ("author", 5.0)] {
        let node = doc.get_element_by_id(id).unwrap();
        let style = doc.get_computed_style(node).unwrap();
        for width in [&style.border.border_top_width, &style.border.border_right_width,
            &style.border.border_bottom_width, &style.border.border_left_width] {
            assert_eq!(width.resolve(16.0, 0.0, 16.0), expected, "{id}");
        }
        assert_eq!(style.border.border_top_style, crate::types::BorderStyle::Inset, "{id}");
    }
}

/// WPT filter-effects `filters-drop-shadow-003`: the shadow of a box
/// 1000px off-screen is moved onto the screen. The filter layer used to be
/// surface-sized, so the off-screen source was lost before filtering.
#[test]
fn a_drop_shadow_brings_an_off_screen_box_into_view() {
    let (_, _, pixels) = render("<style>body{margin:8px}div{width:300px;height:300px;top:-1000px;left:-1000px;\
        background:red;position:relative;filter:drop-shadow(1000px 1000px 0 green)}</style><div></div>", 400, 400);
    for (x, y) in [(10, 10), (150, 150), (305, 305)] {
        assert!(near(rgb(&pixels, x, y), [0, 128, 0]), "({x},{y}) {:?}", rgb(&pixels, x, y));
    }
    assert!(near(rgb(&pixels, 320, 320), [255, 255, 255]));
}

/// A blur whose box crosses the surface edge samples the box's off-surface
/// part (filter-effects-1 §5 filters the whole element image): 50px inside
/// a black box the 20px blur stays nearly black at the edge column, where a
/// surface-sized layer saw transparency past the edge (about half grey).
#[test]
fn a_blur_at_the_surface_edge_samples_the_off_surface_part() {
    let (_, _, pixels) = render("<style>body{margin:0}div{position:absolute;left:-50px;top:-200px;width:100px;\
        height:800px;background:black;filter:blur(20px)}</style><div></div>", 200, 400);
    let edge = rgb(&pixels, 0, 200);
    assert!(edge[0] < 24, "edge column {edge:?}");
    // The on-surface side keeps its ordinary falloff.
    assert!(rgb(&pixels, 50, 200)[0] > 100);
}

fn body_margins(doc: &Document) -> [f32; 4] {
    let style = doc.get_computed_style(doc.body().unwrap()).unwrap();
    [&style.spacing.margin_top, &style.spacing.margin_right, &style.spacing.margin_bottom, &style.spacing.margin_left]
        .map(|margin| margin.resolve(16.0, 0.0, 16.0))
}

/// HTML rendering §15.3.3 (The page): `marginheight`/`marginwidth` beat
/// `topmargin`/`bottommargin`/`leftmargin`/`rightmargin`; a present but
/// invalid attribute gives no hint (the UA 8px stands); author CSS beats them.
#[test]
fn body_margin_attributes_map_to_margins() {
    for (body, author, expected) in [
        ("marginwidth=30 leftmargin=5 rightmargin=6", "", [8.0, 30.0, 8.0, 30.0]),
        ("topmargin=12 bottommargin=3 leftmargin=4", "", [12.0, 8.0, 3.0, 4.0]),
        ("marginheight=20 topmargin=1", "", [20.0, 8.0, 20.0, 8.0]),
        ("marginheight=x topmargin=12 marginwidth=-3", "", [8.0, 8.0, 8.0, 8.0]),
        ("marginwidth=30", "body{margin-left:3px}", [8.0, 30.0, 8.0, 3.0]),
    ] {
        let (_, doc, _) = render(&format!("<!doctype html><style>{author}</style><body {body}>x</body>"), 200, 100);
        assert_eq!(body_margins(&doc), expected, "{body} / {author}");
    }
}

/// HTML §15.3.3: a child document's body takes its container frame's
/// `marginwidth`/`marginheight` last: its own attributes beat them, and a
/// change restyles the body.
#[test]
fn container_frame_margins_reach_the_child_body_last() {
    let (mut renderer, mut doc, _) = render("<!doctype html><body topmargin=2>x</body>", 200, 100);
    assert!(doc.set_container_frame_margins(Some([Some(40), Some(20)])));
    assert!(!doc.set_container_frame_margins(Some([Some(40), Some(20)])), "unchanged margins do nothing");
    renderer.layout_engine().layout(&mut doc, 200.0);
    assert_eq!(body_margins(&doc), [2.0, 40.0, 20.0, 40.0]);
    assert!(doc.set_container_frame_margins(Some([None, Some(5)])));
    renderer.layout_engine().layout(&mut doc, 200.0);
    assert_eq!(body_margins(&doc), [2.0, 8.0, 5.0, 8.0]);
    assert!(doc.set_container_frame_margins(None));
    renderer.layout_engine().layout(&mut doc, 200.0);
    assert_eq!(body_margins(&doc), [2.0, 8.0, 8.0, 8.0]);
}


/// Select `[start, end)` of the element `#t`'s flat text and repaint.
fn select_and_paint(renderer: &mut Renderer, doc: &mut Document, w: u32, h: u32, range: (usize, usize)) -> Pixmap {
    let id = doc.get_element_by_id("t").unwrap();
    doc.editor.set_caret_from_hit(id, range.0, false);
    doc.editor.set_caret_from_hit(id, range.1, true);
    doc.editor.caret_visible = false;
    let mut pixels = Pixmap::new(w, h).unwrap();
    renderer.render(doc, &mut pixels, 1.0);
    pixels
}

/// css-pseudo-4 §3.6 (WPT css-pseudo `highlight-painting-001`): the
/// selection's own text-shadow paints above the originating text, its
/// unselected glyphs and its underline included, and below the selected
/// glyphs.
#[test]
fn a_selection_shadow_paints_over_unselected_glyphs_and_the_underline() {
    let html = "<!doctype html><style>body{margin:0;background:white}\
        #t{font:40px/50px Ahem;color:black;text-decoration:underline red;text-decoration-skip-ink:none}\
        #t::selection{background:transparent;color:blue;text-shadow:40px 0 lime}</style>\
        <div id=t>X XX</div>";
    use crate::renderer::display_list_builder::SELECTION_LAYER_FALLBACKS;
    SELECTION_LAYER_FALLBACKS.with(|count| count.set(0));
    let (mut renderer, mut doc, plain) = render(html, 200, 60);
    // The underline's rows under the space (no glyph there). The selection
    // recolours the lines, so the underline paints from a lines-only copy
    // ahead of the text in the old order too: this part guards against a
    // regression, the glyph check below is the one the new order fixes.
    let underline: Vec<u32> = (0..60).filter(|&y| near(rgb(&plain, 60, y), [255, 0, 0])).collect();
    assert!(!underline.is_empty(), "the underline crosses the space");
    // Select the first X: its shadow covers the space and nothing else.
    let selected = select_and_paint(&mut renderer, &mut doc, 200, 60, (0, 1));
    assert!(near(rgb(&selected, 20, 20), [0, 0, 255]), "the selected glyph: {:?}", rgb(&selected, 20, 20));
    for &y in &underline {
        assert!(near(rgb(&selected, 60, y), [0, 255, 0]), "shadow over the underline at y={y}: {:?}",
            rgb(&selected, 60, y));
    }
    // Select the second X: its shadow covers the unselected third.
    let selected = select_and_paint(&mut renderer, &mut doc, 200, 60, (2, 3));
    assert!(near(rgb(&selected, 100, 20), [0, 0, 255]), "the selected glyph: {:?}", rgb(&selected, 100, 20));
    assert!(near(rgb(&selected, 140, 20), [0, 255, 0]), "shadow over the unselected glyph: {:?}",
        rgb(&selected, 140, 20));
    assert_eq!(SELECTION_LAYER_FALLBACKS.with(|count| count.get()), 0);
}

/// The two phases of a selected text command split each glyph by pixel
/// centre: a ligature cut by the selection paints once, so translucent text
/// is no darker than when one command paints both sides.
#[test]
fn a_selection_ending_inside_a_ligature_paints_each_pixel_once() {
    let mut fonts = cosmic_text::FontSystem::new();
    let mut ligating = |family: &str| {
        let mut buffer = cosmic_text::Buffer::new(&mut fonts, cosmic_text::Metrics::new(60.0, 80.0));
        buffer.set_text("fi", &cosmic_text::Attrs::new().family(cosmic_text::Family::Name(family)),
            cosmic_text::Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut fonts, false);
        buffer.layout_runs().map(|run| run.glyphs.len()).sum::<usize>() == 1
    };
    let Some(family) = ["Times", "Hoefler Text", "Baskerville", "Georgia", "Palatino"].into_iter().find(|f| ligating(f))
    else {
        eprintln!("skipped: no installed face forms an `fi` ligature");
        return;
    };
    let paint = |shadow: &str| {
        let html = format!("<!doctype html><style>body{{margin:0;background:white}}\
            #t{{font:60px/80px '{family}';color:rgba(0,0,0,0.5)}}\
            #t::selection{{background:transparent;color:rgba(0,0,160,0.5);text-shadow:{shadow}}}</style>\
            <div id=t>fi fi</div>");
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp(&html, 300.0, 200.0);
        // The selection ends inside the second `fi` ligature.
        let pixels = select_and_paint(&mut renderer, &mut doc, 300, 200, (0, 4));
        let phases: Vec<_> = renderer.retained_display_list().unwrap().commands.iter().filter_map(|command|
            match command {
                crate::renderer::display_list::PaintCmd::Text { selection: Some(selection), .. } => Some(selection.phase),
                _ => None,
            }).collect();
        (pixels, phases)
    };
    // A shadow far below the text splits the command in two phases; with
    // none, one command paints both sides.
    use crate::renderer::display_list::SelectionPhase;
    use crate::renderer::display_list_builder::SELECTION_LAYER_FALLBACKS;
    SELECTION_LAYER_FALLBACKS.with(|count| count.set(0));
    let ((phased, phases), (single, single_phases)) = (paint("0 110px lime"), paint("none"));
    assert_eq!(phases, [SelectionPhase::Unselected, SelectionPhase::Selected]);
    assert_eq!(single_phases, [SelectionPhase::Both]);
    assert_eq!(SELECTION_LAYER_FALLBACKS.with(|count| count.get()), 0);
    let mut differing = 0;
    let mut ink = 0;
    for y in 0..80 {
        for x in 0..300 {
            let (a, b) = (phased.pixel(x, y).unwrap(), single.pixel(x, y).unwrap());
            if b.red() < 250 { ink += 1; }
            if a.red().abs_diff(b.red()) > 2 || a.blue().abs_diff(b.blue()) > 2 { differing += 1; }
        }
    }
    assert!(ink > 50, "the text paints");
    assert_eq!(differing, 0, "phased paint matches the single command over the text");
    assert!((110..190).any(|y| (0..300).any(|x| near(rgb(&phased, x, y), [0, 255, 0]))), "the shadow paints");
}

/// Compositing-2 `plus-lighter`: the premultiplied source is added to the
/// premultiplied backdrop, clamped at 1 (Porter-Duff `plus`). Half-alpha blue
/// over half-alpha red in an isolated group gives premultiplied (.5, 0, .5, 1),
/// so (128, 0, 128) on white; `normal` would give (128, 64, 191). WPT
/// compositing `mix-blend-mode-plus-lighter`, `background-blend-mode-plus-lighter`.
#[test]
fn plus_lighter_adds_premultiplied_colors() {
    use crate::css::property_defs::parse_mix_blend_mode;
    use crate::types::MixBlendMode;
    assert_eq!(parse_mix_blend_mode("plus-lighter"), Some(MixBlendMode::PlusLighter));
    assert_eq!(parse_mix_blend_mode("PLUS-LIGHTER"), Some(MixBlendMode::PlusLighter));
    assert_eq!(parse_mix_blend_mode("plus-darker"), None);
    let mut style = crate::types::ComputedStyle::default();
    crate::css::apply_property(&mut style, "mix-blend-mode", "plus-lighter");
    assert_eq!(style.effects.mix_blend_mode, MixBlendMode::PlusLighter);

    let (_, _, pixels) = render("<!doctype html><style>body{margin:0;background:#fff}\
        .t{position:relative;isolation:isolate;width:100px;height:100px}\
        .l{position:absolute;inset:0;mix-blend-mode:plus-lighter}</style>\
        <div class=t><div class=l style='background:rgba(255,0,0,.5)'></div>\
        <div class=l style='background:rgba(0,0,255,.5)'></div></div>\
        <div class=t><div class=l style='background:#f00'></div><div class=l style='background:#00f'></div></div>", 200, 200);
    assert!(near(rgb(&pixels, 50, 50), [128, 0, 128]), "mix-blend-mode: {:?}", rgb(&pixels, 50, 50));
    assert!(near(rgb(&pixels, 50, 150), [255, 0, 255]), "opaque add: {:?}", rgb(&pixels, 50, 150));

    // `background-blend-mode` on gradient layers (backgrounds are top first).
    let (_, _, pixels) = render("<!doctype html><style>body{margin:0;background:#fff}\
        div{width:100px;height:100px;background-blend-mode:plus-lighter;\
        background-image:linear-gradient(rgba(0,0,255,.5),rgba(0,0,255,.5)),linear-gradient(rgba(255,0,0,.5),rgba(255,0,0,.5))}\
        </style><div></div>", 200, 200);
    assert!(near(rgb(&pixels, 50, 50), [128, 0, 128]), "background-blend-mode: {:?}", rgb(&pixels, 50, 50));
}

/// `@supports` reads the same keyword table as the parser: `plus-lighter` is
/// supported by both properties, `mix-blend-mode` takes one value only and
/// `background-blend-mode` a comma list (compositing-1 §10, compositing-2).
#[test]
fn blend_mode_supports_follows_the_parser() {
    let (_, _, pixels) = render("<!doctype html><style>body{margin:0}\
        div{width:10px;height:10px;background:#f00}\
        @supports (mix-blend-mode: plus-lighter) { #a{background:#0f0} }\
        @supports (background-blend-mode: plus-lighter, normal) { #b{background:#0f0} }\
        #c{background:#0f0} @supports (mix-blend-mode: multiply, screen) { #c{background:#f00} }\
        #d{background:#0f0} @supports (mix-blend-mode: plus-darker) { #d{background:#f00} }\
        </style><div id=a></div><div id=b></div><div id=c></div><div id=d></div>", 50, 50);
    for (name, y) in [("a", 5), ("b", 15), ("c", 25), ("d", 35)] {
        assert!(near(rgb(&pixels, 5, y), [0, 255, 0]), "{name}: {:?}", rgb(&pixels, 5, y));
    }
}

/// CSS 2.1 §9.2.1.1 and Appendix E: the line boxes between two blocks that
/// split an inline form an anonymous block box, painted in tree order, so a
/// split inline's later fragments paint after the block above them and
/// before the block below, exactly like separate sibling spans. Before, all
/// the lines below the first splitting block painted after every block, and
/// a fragment's bottom border covered the next block's glyphs (WPT CSS2
/// `block-in-inline-insert-001-ref` against `-001-nosplit-ref`).
#[test]
fn split_inline_fragments_paint_between_their_blocks() {
    let style = "<style>body{margin:8px} body > span{border:3px solid blue;padding:2px 0;background:yellow}\
        .notstart{border-left:none} .notend{border-right:none}</style>";
    let split = format!("<!doctype html>{style}<body><span><span>One</span><span>Two</span><span>Three</span>\
        <div>Four</div><div>Five</div><span>Six</span><div>Seven</div><div>Eight</div>\
        <span>Nine</span><span>Ten</span><span>Eleven</span></span></body>");
    let unsplit = format!("<!doctype html>{style}<body>\
        <span class=notend><span>One</span><span>Two</span><span>Three</span></span>\
        <div>Four</div><span class='notstart notend'></span><div>Five</div>\
        <span class='notstart notend'><span>Six</span></span><div>Seven</div>\
        <span class='notstart notend'></span><div>Eight</div>\
        <span class=notstart><span>Nine</span><span>Ten</span><span>Eleven</span></span></body>");
    let (_, _, a) = render(&split, 300, 200);
    let (_, _, b) = render(&unsplit, 300, 200);
    let mut differing = Vec::new();
    for y in 0..200 { for x in 0..300 {
        if rgb(&a, x, y) != rgb(&b, x, y) { differing.push((x, y)); }
    } }
    assert!(differing.is_empty(), "{} pixels differ, first {:?}", differing.len(), &differing[..differing.len().min(8)]);
    assert!((0..200).any(|y| (0..300).any(|x| rgb(&a, x, y) == [0, 0, 255])), "the borders paint");
    // The padding and border overflow the line box, so a fragment's
    // background and border reach into the next block's glyph rows; the
    // pixel equality above shows those glyphs stay on top.
    assert!((0..200).any(|y| (0..300).any(|x| rgb(&a, x, y) == [255, 255, 0])), "the backgrounds paint");
}

/// 100 levels of inlines each split by a block, laid out, painted and hit
/// tested on a default 2 MiB thread: the split-line placement runs in its
/// own `#[inline(never)]` frame, so the per-level paint frame stays lean.
/// (In a debug build the plain `inline` stack family itself overflows 2 MiB
/// between 150 and 200 levels; recorded on the deep-nesting row.)
#[test]
fn nested_split_inlines_paint_on_a_default_stack() {
    let depth = 100;
    let html = format!("<style>body{{margin:0;font-size:4px;line-height:4px}} span{{border-bottom:1px solid red}}</style>{}\
        <i id=leaf style=\"display:inline-block;width:20px;height:20px;background:rgb(0,0,255)\"></i>{}",
        "<span>a <div>b</div>".repeat(depth), "<div>c</div></span>".repeat(depth));
    let ink = std::thread::Builder::new().stack_size(2 * 1024 * 1024).spawn(move || {
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html(&html, 400.0);
        let rect = doc.get_node(doc.get_element_by_id("leaf").unwrap()).unwrap().layout.border_rect;
        let mut pixels = Pixmap::new(400, (rect.bottom() + 40.0).ceil() as u32).unwrap();
        renderer.render(&mut doc, &mut pixels, 1.0);
        let _ = doc.pointer_hit((rect.x + 5.0, rect.y + 5.0), 0);
        rgb(&pixels, (rect.x + rect.w / 2.0) as u32, (rect.y + rect.h / 2.0) as u32)
    }).unwrap().join().expect("overflowed the 2 MiB stack or panicked");
    assert_eq!(ink, [0, 0, 255]);
}

/// Probe (ignored): the display list of the split inline page, one line per
/// command, for reading the split-line placement.
#[test]
#[ignore]
fn probe_split_inline_display_list() {
    let html = "<!doctype html><style>body{margin:8px} body > span{border:3px solid blue;padding:2px 0;background:yellow}</style>\
        <body><span><span>One</span><div>Four</div><div>Five</div><span>Six</span><div>Seven</div><div>Eight</div>\
        <span>Nine</span></span></body>";
    // `WC_PROBE_HTML` names another page to dump; every `<iframe>` in it
    // then shows a 40px lime document.
    let page = std::env::var("WC_PROBE_HTML").ok().map(|path| std::fs::read_to_string(path).unwrap());
    let (mut renderer, mut doc, _) = render(page.as_deref().unwrap_or(html), 300, 200);
    if page.is_some() {
        for id in doc.get_elements_by_tag_name("iframe") {
            let node = doc.get_box_by_id_mut(id).unwrap();
            node.image_data = Some(std::sync::Arc::new([0u8, 255, 0, 255].repeat(40 * 40)));
            (node.image_data_width, node.image_data_height, node.image_width, node.image_height) = (40, 40, 40, 40);
        }
        renderer.invalidate_paint_only_display_list();
        let mut pixels = Pixmap::new(300, 200).unwrap();
        renderer.render(&mut doc, &mut pixels, 1.0);
    }
    for cmd in &renderer.retained_display_list().expect("display list").commands {
        let text = format!("{cmd:?}");
        println!("CMD {}", &text[..text.len().min(160)]);
    }
}

/// CSS 2.1 Appendix E (E.2 step 7): a block-level replaced element's content
/// paints in the in-flow foreground, above every in-flow block background,
/// while its own background stays in step 4. A later block pulled over an
/// `<iframe>` by a negative margin covers the frame's background, not its
/// document (WPT CSS2 `normal-flow/resizable-iframe-paint-order`).
#[test]
fn block_iframe_content_paints_above_a_later_block_background() {
    for resize in ["none", "both"] {
        let html = format!("<!doctype html><style>body{{margin:0}}\
            iframe{{display:block;background:red;width:100px;height:100px;padding:30px;border:none;\
            box-sizing:border-box;resize:{resize}}}\
            #n{{width:100px;height:100px;background:green;margin-top:-100px}}</style>\
            <iframe></iframe><div id=n></div>");
        let (mut renderer, mut doc, _) = render(&html, 200, 200);
        let id = doc.get_elements_by_tag_name("iframe")[0];
        let node = doc.get_box_by_id_mut(id).unwrap();
        let lime: Vec<u8> = [0u8, 255, 0, 255].repeat(40 * 40);
        node.image_data = Some(std::sync::Arc::new(lime));
        (node.image_data_width, node.image_data_height, node.image_width, node.image_height) = (40, 40, 40, 40);
        renderer.invalidate_paint_only_display_list();
        let mut pixels = Pixmap::new(200, 200).unwrap();
        renderer.render(&mut doc, &mut pixels, 1.0);
        assert_eq!(rgb(&pixels, 50, 50), [0, 255, 0], "resize: {resize}: the frame's document");
        assert_eq!(rgb(&pixels, 10, 10), [0, 128, 0], "resize: {resize}: the later block over the frame's background");
    }
}

/// A selection background snaps to physical pixels whichever path paints
/// it: a highlight layer (`paint_chunk_highlights`) or the text command's
/// own selection, which a case-mapped `ß` (one source character, two drawn)
/// takes. Its edge column was antialiased against the snapped span
/// background (WPT css-text `text-transform-upperlower-105`/`-106`).
#[test]
fn a_case_mapped_selection_has_snapped_edges() {
    let html = "<!doctype html><style>body{margin:8px;background:white}\
        #t{text-transform:uppercase;color:transparent;background:red}\
        #t::selection{background:#008000;color:transparent}</style>\
        <body><span id=t lang=de>\u{df}</span></body>";
    let (mut renderer, mut doc, _) = render(html, 100, 40);
    // The span's text sits in the body's line boxes, which own the
    // selection offsets (here the body's whole text, the `ß`).
    let body = crate::dom::query_selector(&doc.root, "body").expect("body").node_id;
    doc.editor.set_caret_from_hit(body, 0, false);
    doc.editor.set_caret_from_hit(body, "\u{df}".len(), true);
    doc.editor.caret_visible = false;
    let mut pixels = Pixmap::new(100, 40).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    let row: Vec<[u8; 3]> = (0..100).map(|x| rgb(&pixels, x, 16)).collect();
    assert!(row.iter().filter(|p| **p == [0, 128, 0]).count() > 10, "the selection paints: {row:?}");
    assert!(row.iter().all(|p| [[0, 128, 0], [255, 0, 0], [255, 255, 255]].contains(p)), "edge columns are whole: {row:?}");
}

/// The clip-path reference box of an inline split over several lines is its
/// first box fragment: a full-size `polygon()` keeps the first line and
/// clips the second away (WPT css-masking `clip-path-reference-box-004`,
/// `clip-path-inline-001..003`; Chrome 156 agrees).
#[test]
fn a_split_inlines_clip_path_reference_box_is_its_first_fragment() {
    let html = "<!doctype html><style>body{margin:0;background:white}\
        div{width:100px;height:100px;overflow:hidden;font:50px/50px Ahem}\
        span{background:green;color:green;clip-path:polygon(0% 0%,100% 0%,100% 100%,0% 100%)}</style>\
        <div><span>XX XX</span></div>";
    let (_, _, pixels) = render(html, 200, 200);
    assert_eq!(rgb(&pixels, 50, 25), [0, 128, 0], "the first line");
    assert_eq!(rgb(&pixels, 50, 75), [255, 255, 255], "the second line is outside the reference box");
}

/// css-masking-1 with `box-decoration-break: slice`: a split inline's mask
/// is laid out on the strip its fragments make end to end. Two 100px lines
/// make a 200px strip, so a gradient opaque over its left half shows the
/// whole first line and none of the second (WPT css-masking
/// `mask-image-inline-sliced-1`).
#[test]
fn a_split_inlines_mask_is_laid_out_on_the_sliced_strip() {
    let html = "<!doctype html><style>body{margin:0;background:white}div{width:100px}\
        span{font:100px/1 Ahem;color:green;mask-image:linear-gradient(to right,white 50%,transparent 50%)}</style>\
        <div><span>A A</span></div>";
    let (_, _, pixels) = render(html, 200, 250);
    assert_eq!(rgb(&pixels, 75, 50), [0, 128, 0], "the first line's right half");
    assert_eq!(rgb(&pixels, 25, 150), [255, 255, 255], "the second line's left half");
}

/// css-masking-1 §placement (WPT `clip-path-filter-order`, `mask` alike):
/// the filter applies first, then clip-path and mask, so a drop-shadow that
/// falls outside the clip-path or the mask is cut away, and the clipped edge
/// stays crisp.
#[test]
fn a_drop_shadow_is_clipped_by_the_clip_path_and_the_mask() {
    let html = "<style>body{margin:0}div{position:absolute;width:100px;height:100px;background:green;
        filter:drop-shadow(16px 16px 0 red)}</style>
        <div style='left:0;top:0;clip-path:inset(0 50px 50px 0)'></div>
        <div style='left:150px;top:0;mask-image:linear-gradient(black,black);
            mask-size:50px 50px;mask-repeat:no-repeat'></div>";
    let (_, _, pixels) = render(html, 300, 150);
    assert_eq!(rgb(&pixels, 25, 25), [0, 128, 0], "clipped content");
    assert_eq!(rgb(&pixels, 49, 49), [0, 128, 0], "the clip edge is crisp");
    for (x, y) in [(55, 30), (30, 55), (60, 60), (110, 110)] {
        assert_eq!(rgb(&pixels, x, y), [255, 255, 255], "no shadow outside the clip-path at ({x},{y})");
    }
    assert_eq!(rgb(&pixels, 175, 25), [0, 128, 0], "masked content");
    for (x, y) in [(205, 30), (180, 55), (210, 60), (260, 110)] {
        assert_eq!(rgb(&pixels, x, y), [255, 255, 255], "no shadow outside the mask at ({x},{y})");
    }
}

/// css-masking-1 §5.1: every `clip-path` but `none` makes a stacking
/// context, a `url()` reference included, so it paints above an earlier
/// absolutely positioned sibling (WPT `clip-path-reference-restore`). A
/// reference that resolves to nothing still makes one but clips nothing.
#[test]
fn a_url_clip_path_makes_a_stacking_context_and_a_missing_one_clips_nothing() {
    let html = "<style>body{margin:0}.error{position:absolute;width:100px;height:100px;background:red}
        .test{width:200px;height:50px;background:green;clip-path:url(#c)}
        .missing{width:100px;height:50px;background:green;clip-path:url(#nothing)}</style>
        <div class='error'></div><div class='test'></div><div class='test'></div>
        <div class='error' style='top:150px'></div><div style='height:50px'></div>
        <div class='missing'></div><div class='missing'></div>
        <svg width='0' height='0'><clipPath id='c' clipPathUnits='objectBoundingBox'>
        <rect width='0.5' height='1'/></clipPath></svg>";
    let (_, _, pixels) = render(html, 250, 260);
    for (x, y) in [(10, 10), (90, 40), (10, 60), (90, 90)] {
        assert_eq!(rgb(&pixels, x, y), [0, 128, 0], "clipped box over the abspos box at ({x},{y})");
    }
    assert_eq!(rgb(&pixels, 150, 25), [255, 255, 255], "the right half is clipped away");
    for (x, y) in [(10, 160), (90, 190), (10, 210), (90, 240)] {
        assert_eq!(rgb(&pixels, x, y), [0, 128, 0], "unresolved url() box, unclipped, on top at ({x},{y})");
    }
}

/// css-masking-1 §5: a `url()` clip-path clips hit testing to the same
/// region paint shows; an unresolved reference clips nothing. A mask makes a
/// stacking context for hit testing as for paint (one shared predicate,
/// `display_list_builder::creates_stacking_context`), so a masked in-flow box
/// after an absolutely positioned one is hit above it.
#[test]
fn url_clip_paths_clip_hit_testing_and_masks_stack_as_in_paint() {
    let (_, doc, pixels) = render("<!doctype html><style>body{margin:0}</style>\
        <div id=clipped style='position:absolute;left:0;top:0;width:100px;height:100px;background:green;clip-path:url(#c)'></div>\
        <div id=missing style='position:absolute;left:120px;top:0;width:100px;height:100px;background:green;clip-path:url(#nothing)'></div>\
        <div id=under style='position:absolute;left:0;top:120px;width:100px;height:100px;background:red'></div>\
        <div id=masked style='margin-top:120px;width:100px;height:100px;background:green;mask-image:linear-gradient(black,black)'></div>\
        <svg width=0 height=0><clipPath id=c clipPathUnits=objectBoundingBox><rect width='0.5' height='1'/></clipPath></svg>",
        300, 260);
    let clipped = doc.get_element_by_id("clipped").unwrap();
    let missing = doc.get_element_by_id("missing").unwrap();
    let masked = doc.get_element_by_id("masked").unwrap();
    assert_eq!(rgb(&pixels, 75, 50), [255, 255, 255], "paint clips the right half");
    assert_eq!(doc.element_from_point(25.0, 50.0), Some(clipped));
    assert_ne!(doc.element_from_point(75.0, 50.0), Some(clipped), "outside the clipPath does not hit");
    assert_eq!(doc.element_from_point(210.0, 90.0), Some(missing), "an unresolved url() clips nothing");
    assert_eq!(rgb(&pixels, 50, 170), [0, 128, 0], "the masked box paints over the abspos box");
    assert_eq!(doc.element_from_point(50.0, 170.0), Some(masked), "and is hit over it");
}

/// css-masking-1 §5: a `url()` clip-path clips the whole element, its
/// absolutely and fixed positioned descendants included (the clipped box is a
/// stacking context, so they paint inside its clip), and hit testing agrees.
#[test]
fn a_url_clip_path_clips_its_positioned_descendants() {
    let (_, doc, pixels) = render("<!doctype html><style>body{margin:0}</style>\
        <div style='margin:20px;width:100px;height:100px;clip-path:url(#c)'>\
          <div id=abs style='position:absolute;left:0;top:0;width:200px;height:200px;background:green'></div>\
          <div id=fixed style='position:fixed;left:0;top:150px;width:200px;height:50px;background:green'></div></div>\
        <svg width=0 height=0><clipPath id=c><rect x='0' y='0' width='160' height='170'/></clipPath></svg>",
        260, 260);
    let abs = doc.get_element_by_id("abs").unwrap();
    let fixed = doc.get_element_by_id("fixed").unwrap();
    // userSpaceOnUse: the clip is (20,20)-(180,190) in the page.
    assert_eq!(rgb(&pixels, 50, 50), [0, 128, 0]);
    assert_eq!(rgb(&pixels, 10, 10), [255, 255, 255], "abspos part above and left of the clip");
    assert_eq!(rgb(&pixels, 190, 100), [255, 255, 255], "abspos part right of the clip");
    assert_eq!(rgb(&pixels, 100, 160), [0, 128, 0], "fixed part inside the clip");
    assert_eq!(rgb(&pixels, 100, 195), [255, 255, 255], "fixed part below the clip");
    assert_eq!(doc.element_from_point(100.0, 100.0), Some(abs));
    assert_ne!(doc.element_from_point(190.0, 100.0), Some(abs));
    assert_eq!(doc.element_from_point(100.0, 160.0), Some(fixed));
    assert_ne!(doc.element_from_point(100.0, 195.0), Some(fixed));
}

/// css-viewport `zoom` scales `path()` and `shape()` clip geometry with the
/// box (WPT css-masking `clip-path-path-with-zoom`): at `zoom: 2` the
/// triangle `M0,0 L100,0 L0,100` covers (0,0)-(200,0)-(0,200).
#[test]
fn zoom_scales_path_and_shape_clip_paths() {
    let (_, _, pixels) = render("<!doctype html><style>body{margin:0}div{width:100px;height:100px;background:green;zoom:2}</style>\
        <div style=\"clip-path:path(nonzero, 'M0,0 L100,0 L0,100 Z')\"></div>\
        <div style='clip-path:shape(from 0px 0px, line to 100px 0px, line to 0px 100px, close)'></div>", 220, 420);
    for y in [0u32, 200] {
        assert_eq!(rgb(&pixels, 150, y + 20), [0, 128, 0], "inside the zoomed triangle at y {y}");
        assert_eq!(rgb(&pixels, 150, y + 120), [255, 255, 255], "outside it at y {y}");
    }
}

/// A pointer moving over a `url()`-clipped box samples cached clip tiles
/// (`layout::hit_test::url_clip_path_sample`): 1000 hits rasterize the
/// clipPath once per 256px tile, not once per hit, and stay correct.
#[test]
fn a_thousand_hits_over_a_url_clipped_box_reuse_the_clip_raster() {
    let (_, doc, _) = render("<!doctype html><style>body{margin:0}</style>\
        <div id=clipped style='width:200px;height:200px;background:green;clip-path:url(#c)'></div>\
        <svg width=0 height=0><clipPath id=c><circle cx='100' cy='100' r='100'/></clipPath></svg>", 300, 300);
    let clipped = doc.get_element_by_id("clipped").unwrap();
    let before = crate::layout::hit_test::URL_CLIP_RASTERS.with(|count| count.get());
    let start = std::time::Instant::now();
    let mut inside = 0;
    for index in 0..1000u32 {
        let (x, y) = ((index % 40) as f32 * 5.0 + 2.0, (index / 40) as f32 * 8.0 + 2.0);
        let hit = doc.element_from_point(x, y) == Some(clipped);
        let in_circle = (x - 100.0).hypot(y - 100.0) < 99.0;
        let outside_circle = (x - 100.0).hypot(y - 100.0) > 101.0;
        assert!(!(in_circle && !hit) && !(outside_circle && hit), "hit {hit} at ({x},{y})");
        inside += usize::from(hit);
    }
    let rasters = crate::layout::hit_test::URL_CLIP_RASTERS.with(|count| count.get()) - before;
    eprintln!("1000 url-clip hits: {:?}, {rasters} clip rasters, {inside} inside", start.elapsed());
    assert!(rasters <= 4, "the clip tile is cached across hits ({rasters} rasters)");
}

/// css-masking-1 §clip-property: `clip` clips the whole box, its scrollbars
/// included (WPT css-masking `clip/clip-rect-scroll`), before and after the
/// box is scrolled.
#[test]
fn legacy_clip_hides_the_scrollers_own_scrollbars() {
    let (mut renderer, mut doc, pixels) = render("<!doctype html><style>body{margin:0}</style>\
        <div id=s style='position:absolute;left:0;top:0;clip:rect(10px,100px,100px,10px);width:200px;height:200px;\
          overflow:scroll;background:red'><div style='position:relative;top:100px;width:100px;height:100px;background:green'></div>\
          <div style='height:1000px'></div></div>", 250, 250);
    for (x, y) in [(195u32, 50u32), (50, 195), (195, 195), (150, 50)] {
        assert_eq!(rgb(&pixels, x, y), [255, 255, 255], "outside the clip at ({x},{y})");
    }
    let scroller = doc.get_element_by_id("s").unwrap();
    doc.element_scroll_to(scroller, 0.0, 100.0);
    renderer.layout_engine().layout(&mut doc, 250.0);
    let mut scrolled = Pixmap::new(250, 250).unwrap();
    renderer.render(&mut doc, &mut scrolled, 1.0);
    assert_eq!(rgb(&scrolled, 50, 50), [0, 128, 0], "the scrolled content inside the clip");
    for (x, y) in [(195u32, 50u32), (50, 195), (195, 195), (150, 50)] {
        assert_eq!(rgb(&scrolled, x, y), [255, 255, 255], "outside the clip after scrolling at ({x},{y})");
    }
}

/// css-shapes-2 `shape()` clips with true curves, so it paints exactly as
/// the equivalent `path()` (WPT css-masking `clip-path-shape-004`: arcs).
#[test]
fn a_shape_clip_paints_like_the_equivalent_path() {
    let (_, _, pixels) = render("<!doctype html><style>body{margin:0}div{width:100px;height:100px;background:green}</style>\
        <div style='clip-path:shape(nonzero from 20px 20px, arc to 80px 20px of 25px 12px cw,\
          arc by -40px 50px of 33px cw large rotate 120deg, arc to 20% 20% of 20px 25px ccw)'></div>\
        <div style='clip-path:path(nonzero, \"M 20 20 A 25 12 0 0 1 80 20 a 33 33 120 1 1 -40 50 A 20 25 0 0 0 20 20\")'></div>",
        100, 200);
    let mut differing = 0;
    for y in 0..100 {
        for x in 0..100 {
            let (a, b) = (pixels.pixel(x, y).unwrap(), pixels.pixel(x, y + 100).unwrap());
            if a.green().abs_diff(b.green()) > 2 || a.red().abs_diff(b.red()) > 2 { differing += 1; }
        }
    }
    assert_eq!(differing, 0, "shape() and path() clips differ in {differing} pixels");
}

/// Hit testing a `shape()` clip uses the same curved path paint clips with
/// (`layout::hit_test::point_inside_path` on `shape_path`), not the
/// flattened outline: a point just inside the true arc but beyond the
/// outline's chord hits the box.
#[test]
fn a_shape_clip_hits_inside_the_true_arc_beyond_the_flattened_chord() {
    use crate::css::apply_property;
    let shape = "shape(from 0px 200px, arc to 200px 200px of 100px cw, close)";
    let (_, doc, _) = render(&format!("<!doctype html><style>body{{margin:0}}</style>\
        <div id=clipped style='width:200px;height:200px;background:green;clip-path:{shape}'></div>"), 220, 220);
    let clipped = doc.get_element_by_id("clipped").unwrap();
    // The outline paint used to clip with; find the chord whose midpoint is
    // nearest the top of the semicircle (centre (100, 200), radius 100).
    let mut style = crate::types::ComputedStyle::default();
    apply_property(&mut style, "clip-path", shape);
    let outline = style.effects.clip_path.polygon_outline(crate::types::Rect::new(0.0, 0.0, 200.0, 200.0), 16.0, 16.0);
    let (cx, cy, r) = (100.0f64, 200.0f64, 100.0f64);
    let chord = outline.windows(2)
        .map(|pair| ((f64::from(pair[0].0) + f64::from(pair[1].0)) / 2.0, (f64::from(pair[0].1) + f64::from(pair[1].1)) / 2.0))
        .filter(|(_, y)| *y < 150.0)
        .min_by(|a, b| (a.0 - 100.0).abs().total_cmp(&(b.0 - 100.0).abs()))
        .expect("a chord near the top");
    let distance = (chord.0 - cx).hypot(chord.1 - cy);
    let sagitta = r - distance;
    assert!(sagitta > 1.0 / 32.0, "the outline's chord sits {sagitta} px inside the arc");
    let scale = (distance + sagitta / 2.0) / distance;
    let (x, y) = (cx + (chord.0 - cx) * scale, cy + (chord.1 - cy) * scale);
    assert_eq!(doc.element_from_point(x as f32, y as f32), Some(clipped),
        "({x},{y}) is inside the arc, {} px beyond the chord", sagitta / 2.0);
    // Just outside the arc does not hit.
    let outside = (r + 0.25) / distance;
    let (ox, oy) = (cx + (chord.0 - cx) * outside, cy + (chord.1 - cy) * outside);
    assert_ne!(doc.element_from_point(ox as f32, oy as f32), Some(clipped));
}

/// WPT css-paint-api `registered-property-interpolation-002/004/005`: a
/// registered custom property's keyframes compute on the element first and
/// then interpolate by the syntax (css-properties-values-api-1 §2.5), so a
/// color, a `px`→`%` pair and a `px`→`em` pair sample half way instead of
/// flipping to the end value at 50%. A `<string>` and an unregistered
/// property stay discrete.
#[test]
fn registered_custom_property_keyframes_interpolate_by_syntax() {
    use crate::tests::harness::{find_box, parse_and_layout};
    use std::time::Duration;
    let html = r#"<style>
        @property --c { syntax: "<color> | none"; inherits: false; initial-value: none; }
        @property --lp { syntax: "<length-percentage> | none"; inherits: false; initial-value: none; }
        @property --l { syntax: "<length> | none"; inherits: false; initial-value: none; }
        @property --s { syntax: "<string>"; inherits: false; initial-value: "a"; }
        @keyframes k { from { --c: rgb(128, 100, 200); --lp: 10px; --l: 100px; --s: "a"; --x: 10px }
                       to { --c: red; --lp: 20%; --l: 20em; --s: "b"; --x: 20px } }
        #t { font-size: 10px; animation: k 10s linear }
    </style><div id=t></div>"#;
    let mut doc = parse_and_layout(html, 800.0);
    let start = doc.active_animations[0].start_time;
    doc.tick_animations(start + Duration::from_millis(5000));
    let node = find_box(&doc.root, &|b| b.attributes.get("id").is_some_and(|value| value == "t")).unwrap().node_id;
    let sample = |property: &str| doc.animation_overrides.get(&node)
        .and_then(|samples| samples.iter().find(|(name, _)| name == property)).map(|(_, value)| value.clone());
    assert_eq!(sample("--c").as_deref(), Some("rgba(192, 50, 100, 1)"));
    assert_eq!(sample("--lp").as_deref(), Some("calc(10% + 5px)"));
    assert_eq!(sample("--l").as_deref(), Some("150px"));
    assert_eq!(sample("--s").as_deref(), Some("\"b\""));
    assert_eq!(sample("--x").as_deref(), Some("20px"), "an unregistered custom property flips at 50%");
    doc.tick_animations(start + Duration::from_millis(4000));
    let sample = |property: &str| doc.animation_overrides.get(&node)
        .and_then(|samples| samples.iter().find(|(name, _)| name == property)).map(|(_, value)| value.clone());
    assert_eq!(sample("--x").as_deref(), Some("10px"), "and holds its first value before");
    assert_eq!(sample("--l").as_deref(), Some("140px"));
}

/// Paint-time I/O (row 98): an external `filter: url(doc.svg#id)` and
/// `clip-path: url(doc.svg#id)` are loaded by the resource scheduler at
/// style time; the display-list build only looks the documents up. Before
/// they land the references do not resolve (Filter Effects 1: the filter
/// list is ignored; css-masking-1: as if `none`), after they land they
/// apply, and neither build reads or decodes on the painting thread.
#[test]
fn external_filter_and_clip_documents_load_at_style_time_not_in_paint() {
    let decodes = || crate::images::THREAD_IMAGE_DECODES.with(|count| count.get());
    let dir = std::env::temp_dir().join(format!("wc_paintr5_ext_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("defs.svg");
    std::fs::write(&file, "<svg xmlns='http://www.w3.org/2000/svg'>\
        <filter id='f' x='0' y='0' width='1' height='1'><feFlood flood-color='lime'/></filter>\
        <clipPath id='c'><rect width='50' height='50'/></clipPath></svg>").unwrap();
    let local = file.to_string_lossy().to_string();
    let html = format!("<style>body{{margin:0;background:white}}div{{width:100px;height:100px}}\
        #a{{background:red;filter:url(\"{local}#f\")}}\
        #b{{background:green;clip-path:url(\"{local}#c\")}}</style><div id=a></div><div id=b></div>");
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_vp(&html, 400.0, 300.0);
    let mut pixmap = Pixmap::new(400, 300).unwrap();
    let start = decodes();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    assert_eq!(decodes(), start, "the build before the documents landed decoded on the painting thread");
    // `load_html_vp` may already have settled a local file through the
    // resource scheduler, so the first build's pixels depend on loader
    // timing; what it must not do is read the file itself.
    crate::tests::test_images_r4::settle(&mut renderer, &mut doc, 400.0);
    let start = decodes();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    assert_eq!(decodes(), start, "the build after the documents landed decoded on the painting thread");
    assert_eq!(rgb(&pixmap, 50, 50), [0, 255, 0], "the external filter applies");
    assert_eq!(rgb(&pixmap, 25, 125), [0, 128, 0], "inside the external clip");
    assert_eq!(rgb(&pixmap, 75, 175), [255, 255, 255], "outside the external clip");
    let _ = std::fs::remove_dir_all(&dir);
}

/// WPT css-position `position-sticky-fixed-ancestor`: a sticky box's
/// viewport-unit insets resolve against the viewport (css-values-4 §6.1.2),
/// not to 0. `bottom: 50vh` inside a fixed box keeps the box's bottom at the
/// viewport's middle; with `bottom: 0` it would rest at the viewport's end.
#[test]
fn sticky_viewport_unit_insets_resolve_against_the_viewport() {
    let (_, _, pixels) = render(r#"<!DOCTYPE html><style>html,body{margin:0;height:100%}
        #f{position:fixed;top:0;left:0;width:100px;height:100%}
        #s{position:sticky;bottom:50vh;height:20px;background:rgb(0,128,0)}</style>
        <div id=f><div style="height:280px"></div><div id=s></div></div>"#, 200, 200);
    // Natural place 280..300 (below the 200px viewport); bottom 50vh = 100px
    // moves it to 80..100.
    assert!(near(rgb(&pixels, 50, 90), [0, 128, 0]), "{:?}", rgb(&pixels, 50, 90));
    assert!(near(rgb(&pixels, 50, 150), [255, 255, 255]), "{:?}", rgb(&pixels, 50, 150));
}

