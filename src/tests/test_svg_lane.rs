//! SVG lane (cssgaps row "SVG text, filter graph and projected-node
//! cascade"): inline `<svg>` root overflow (css-overflow-3) and
//! `text-shadow` on SVG text (css-text-decor-3 §4).

use crate::renderer::Renderer;
use tiny_skia::Pixmap;

fn render_html(html: &str, w: u32, h: u32) -> Pixmap {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(html, w as f32);
    let mut pixmap = Pixmap::new(w, h).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    pixmap
}

fn rgb(pm: &Pixmap, x: u32, y: u32) -> (u8, u8, u8, u8) {
    let c = pm.pixel(x, y).unwrap().demultiply();
    (c.red(), c.green(), c.blue(), c.alpha())
}

fn is_green(pm: &Pixmap, x: u32, y: u32) -> bool {
    let (r, g, b, a) = rgb(pm, x, y);
    a > 200 && g > 100 && r < 40 && b < 40
}

const RECT: &str = r#"<rect width="150" height="150" fill="green"></rect>"#;

#[test]
fn svg_multiline_text_preserves_leading_spaces_by_run() {
    let mut renderer = Renderer::new();
    let doc = renderer.load_html_vp(r#"<!doctype html><svg id="root" width="200" height="150">
        <text id="preserved" x="12" y="16" style="white-space:pre">H
    H</text>
        <text id="collapsed" x="12" y="56" style="white-space:pre-line">H
    H</text>
        <text id="mixed" x="12" y="96" style="white-space:pre-line">H
 <tspan style="white-space:pre">  </tspan>H</text>
    </svg>"#, 200.0, 150.0);
    let root = doc.find_webcore(doc.get_element_by_id("root").unwrap()).unwrap();
    let text_lines = &root.svg_document.as_deref().unwrap().text_lines;
    for (id, second) in [("preserved", "    H"), ("collapsed", "H"), ("mixed", "  H")] {
        let owner = doc.get_element_by_id(id).unwrap();
        let lines = &text_lines[&owner].lines;
        assert_eq!(lines.len(), 2, "{id}");
        let text = |line: &crate::svg::tree::SvgTextLine| {
            line.segments.iter().map(|(_, text)| text.as_str()).collect::<String>()
        };
        assert_eq!(text(&lines[0]), "H", "{id}");
        assert_eq!(text(&lines[1]), second, "{id}");
    }
}

/// WPT css-overflow `overflow-clip-x-visible-y-svg`: the visible axis
/// paints the rect past the 100px viewport, the clipped axis does not.
#[test]
fn inline_svg_visible_axis_paints_past_its_viewport() {
    let pm = render_html(&format!(r#"<style>body{{margin:0}} svg{{display:block;width:100px;height:100px;overflow-x:clip;overflow-y:visible}}</style><svg>{RECT}</svg>"#), 200, 200);
    assert!(is_green(&pm, 50, 50));
    assert!(is_green(&pm, 50, 140), "visible y overflow paints");
    assert!(!is_green(&pm, 120, 50), "clipped x overflow does not");
    let pm = render_html(&format!(r#"<style>body{{margin:0}} svg{{display:block;width:100px;height:100px;overflow-y:clip;overflow-x:visible}}</style><svg>{RECT}</svg>"#), 200, 200);
    assert!(is_green(&pm, 140, 50));
    assert!(!is_green(&pm, 50, 120));
}

/// WPT css-overflow `overflow-clip-margin-svg`: the UA `overflow: hidden`
/// clips at the clip edge moved out by `overflow-clip-margin`.
#[test]
fn inline_svg_overflow_clip_margin_moves_the_clip_edge() {
    let pm = render_html(&format!(r#"<style>body{{margin:0}} svg{{display:block;width:100px;height:100px;overflow-clip-margin:10px}}</style><svg>{RECT}</svg>"#), 200, 200);
    assert!(is_green(&pm, 105, 105));
    assert!(!is_green(&pm, 115, 50));
    assert!(!is_green(&pm, 50, 115));
}

/// Without author overflow the raster stays the content box (the UA's
/// `overflow: hidden; overflow-clip-margin: content-box`), and `auto`
/// or `scroll` clip the same way without making a scroll container.
#[test]
fn inline_svg_hidden_auto_scroll_clip_at_the_content_box() {
    for overflow in ["", "overflow:auto;", "overflow:scroll;"] {
        let html = format!(r#"<style>body{{margin:0}} svg{{display:block;width:100px;height:100px;padding:20px;{overflow}}}</style><svg>{RECT}</svg>"#);
        let pm = render_html(&html, 300, 300);
        assert!(is_green(&pm, 70, 70), "{overflow}");
        assert!(!is_green(&pm, 130, 70), "{overflow}: clipped at the content box");
        let mut renderer = Renderer::new();
        let doc = renderer.load_html(&html, 300.0);
        let id = doc.query_selector_all("svg")[0];
        let svg = doc.find_webcore(id).unwrap();
        assert_eq!(svg.used_overflow(), (crate::types::Overflow::Clip, crate::types::Overflow::Clip), "{overflow}");
    }
}

/// WPT css-overflow `rounded-overflow-clip-visible`: with one axis visible
/// the border radius does not round the clip.
#[test]
fn inline_svg_mixed_overflow_clip_is_not_rounded() {
    let pm = render_html(r#"<style>body{margin:0} svg{display:block;width:100px;height:50px;overflow:clip visible;border-radius:25px} rect{width:200px;height:100px;fill:green}</style><svg><rect/></svg>"#, 200, 200);
    assert!(is_green(&pm, 1, 1), "corner not rounded");
    assert!(is_green(&pm, 50, 90), "visible y overflow paints");
    assert!(!is_green(&pm, 150, 20));
}

/// WPT css-text-decor `text-shadow/svg-fill-none`: SVG text casts the
/// shadow of its painted glyphs, here a stroked outline with no fill.
#[test]
fn svg_text_casts_its_text_shadow() {
    let html = |shadow: &str| format!(r#"<style>body{{margin:0}} svg{{display:block;font:bold 64px sans-serif;{shadow}}}</style><svg width="300" height="120"><text x="10" y="60" fill="none" stroke="black" stroke-width="4">Hello</text></svg>"#);
    let red = |pm: &Pixmap| (0..120).flat_map(|y| (0..300).map(move |x| (x, y)))
        .filter(|&(x, y)| { let (r, g, b, a) = rgb(pm, x, y); a > 128 && r > 180 && g < 80 && b < 80 }).count();
    assert_eq!(red(&render_html(&html(""), 300, 120)), 0);
    let shadowed = render_html(&html("text-shadow:red 12px 30px"), 300, 120);
    assert!(red(&shadowed) > 100, "the shadow paints");
    // Below the glyphs (y > 60 + descent) only the shadow reaches.
    assert!((80..120).any(|y| (0..300).any(|x| { let (r, _, _, a) = rgb(&shadowed, x, y); a > 128 && r > 180 })));
}

/// Item (c): `lighting-color` reaches `feDiffuseLighting` pixels from the
/// document cascade (a page rule, then a CSSOM write, the path a running
/// transition's sample takes), not only from the SVG's own attributes.
#[test]
fn lighting_color_reaches_diffuse_lighting_from_the_document_cascade() {
    let html = "<!doctype html><style>body{margin:0} #l{lighting-color:rgb(255,0,0)}</style>\
        <svg width='20' height='20'><filter id='f' filterUnits='userSpaceOnUse' x='0' y='0' width='20' height='20' color-interpolation-filters='sRGB'>\
        <feDiffuseLighting id='l' surfaceScale='0' diffuseConstant='1'><feDistantLight azimuth='0' elevation='90'/></feDiffuseLighting>\
        </filter><rect width='20' height='20' filter='url(#f)'/></svg>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 100.0, 100.0);
    let mut pixels = Pixmap::new(100, 100).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    let (r, g, b, _) = rgb(&pixels, 10, 10);
    assert!(r > 240 && g < 20 && b < 20, "page rule: {:?}", (r, g, b));
    let id = doc.get_element_by_id("l").unwrap();
    doc.set_style_property(id, "lighting-color", "rgb(0, 0, 255)");
    renderer.layout_engine().layout(&mut doc, 100.0);
    let mut pixels = Pixmap::new(100, 100).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    let (r, g, b, _) = rgb(&pixels, 10, 10);
    assert!(b > 240 && r < 20 && g < 20, "CSSOM write: {:?}", (r, g, b));
}

/// Item (a), SVG 2 §11.8.2: a chunk is one bidi paragraph across its
/// `<tspan>`s. Logical `a ב | ג b` (the first two in a red tspan) shows
/// as `a ג ב b`, so black ink (ג) lies between the two red glyphs (WPT
/// `svg/text/reftests/tspan-opacity-mixed-direction`).
#[test]
fn svg_text_reorders_a_right_to_left_run_across_tspans() {
    let pm = render_html("<style>body{margin:0}</style><svg width='300' height='100'>\
        <text x='10' y='70' font-size='50'><tspan fill='red'>a&#x5d1;</tspan>&#x5d2;b</text></svg>", 300, 100);
    let column = |x: u32, red: bool| (0..100).any(|y| {
        let (r, g, b, a) = rgb(&pm, x, y);
        a > 200 && if red { r > 200 && g < 60 && b < 60 } else { r < 60 && g < 60 && b < 60 }
    });
    let reds: Vec<u32> = (0..300).filter(|&x| column(x, true)).collect();
    let blacks: Vec<u32> = (0..300).filter(|&x| column(x, false)).collect();
    assert!(!reds.is_empty() && !blacks.is_empty());
    let (first_red, last_red) = (reds[0], *reds.last().unwrap());
    assert!(blacks.iter().any(|&x| x > first_red + 2 && x + 2 < last_red),
        "ג paints between a and ב: red {first_red}..{last_red}, black {:?}", (blacks[0], blacks.last()));
}

/// Item (e), css-pseudo-4 §3: a selection covering an inline SVG `<text>`
/// paints it with `::selection`'s `fill`, keeping its own stroke (WPT
/// css-pseudo `svg-text-selection-fill-only`).
#[test]
fn selected_svg_text_paints_with_its_selection_fill() {
    let html = "<style>body{margin:0} text{fill:rgb(255,0,0);font:bold 40px sans-serif}\
        ::selection{background-color:transparent;fill:rgb(0,255,0)}</style>\
        <div id=d><svg width='200' height='60'><text x='5' y='45'>Hello</text></svg></div><p id=p>x</p>";
    let count = |pm: &Pixmap, want: (bool, bool)| (0..60).flat_map(|y| (0..200).map(move |x| (x, y)))
        .filter(|&(x, y)| { let (r, g, _, a) = rgb(pm, x, y); a > 200 && (r > 200) == want.0 && (g > 200) == want.1 && (r > 200 || g > 200) }).count();
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(html, 200.0);
    let mut pm = Pixmap::new(200, 60).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    assert!(count(&pm, (true, false)) > 50 && count(&pm, (false, true)) == 0, "unselected text is red");
    let div = doc.get_element_by_id("d").unwrap();
    let range = doc.create_range();
    doc.range_select_node_contents(range, div);
    doc.selection_add_range(range);
    let mut pm = Pixmap::new(200, 60).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    assert!(count(&pm, (false, true)) > 50, "selected text takes the selection fill");
    assert_eq!(count(&pm, (true, false)), 0);
    // A caret placed elsewhere (a click) leaves the script range stale: the
    // text is no longer painted as selected.
    let p = doc.get_element_by_id("p").unwrap();
    doc.editor.set_caret_from_hit(p, 0, false);
    let mut pm = Pixmap::new(200, 60).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    assert!(count(&pm, (true, false)) > 50 && count(&pm, (false, true)) == 0, "deselected text is red again");
}

/// Ink columns of `pm` (alpha > 200) whose colour matches `red`.
fn ink_columns(pm: &Pixmap, red: bool) -> Vec<u32> {
    (0..pm.width()).filter(|&x| (0..pm.height()).any(|y| {
        let (r, g, b, a) = rgb(pm, x, y);
        a > 200 && if red { r > 200 && g < 60 && b < 60 } else { r < 60 && g < 60 && b < 60 }
    })).collect()
}

/// SVG 2 §11.10.1: projected SVG text honours `text-anchor` (the shared
/// cascade's `text-align` used to replace it with `start`).
#[test]
fn projected_svg_text_honours_text_anchor() {
    let pm = render_html("<style>body{margin:0}</style><svg width='300' height='80'>\
        <text x='150' y='60' font-size='40' text-anchor='end'>ab</text></svg>", 300, 80);
    let ink = ink_columns(&pm, false);
    assert!(!ink.is_empty() && *ink.last().unwrap() <= 152 && ink[0] < 140, "ends at x=150: {:?}", (ink.first(), ink.last()));
}

/// SVG 2 §11.10.1 with a right-to-left base: `direction="rtl"` on a `<g>`
/// reaches the text (presentation hint), and `start` is the right edge;
/// across `<tspan>`s the runs go right to left (WPT
/// `text-bidi-controls-anchors-2`).
#[test]
fn rtl_svg_text_anchors_start_at_the_right_edge() {
    let pm = render_html("<style>body{margin:0}</style><svg width='300' height='80'><g direction='rtl'>\
        <text x='150' y='60' font-size='40'>&#x202b;ab&#x202c; <tspan fill='red'>cd</tspan></text></g></svg>", 300, 80);
    let (black, red) = (ink_columns(&pm, false), ink_columns(&pm, true));
    assert!(!black.is_empty() && !red.is_empty());
    assert!(*black.last().unwrap() <= 152, "start anchors the right edge: {:?}", black.last());
    // RTL paragraph: the embedded "ab" comes first, so it is on the right.
    assert!(*red.last().unwrap() < black[0], "red cd {red:?} left of ab {black:?}");
}

/// UAX #9 overrides inside a left-to-right chunk span `<tspan>`s: RLO
/// before "ab" and the red "c" displays "c b a", red first.
#[test]
fn svg_text_override_spans_tspans() {
    let pm = render_html("<style>body{margin:0}</style><svg width='300' height='80'>\
        <text x='10' y='60' font-size='40'>&#x202e;ab<tspan fill='red'>c</tspan></text></svg>", 300, 80);
    let (black, red) = (ink_columns(&pm, false), ink_columns(&pm, true));
    assert!(!black.is_empty() && !red.is_empty());
    assert!(*red.last().unwrap() < black[0] + 2, "c {red:?} paints left of b a {black:?}");
}

/// Item (e), css-pseudo-4 §3: a range covering part of a `<text>` paints
/// only the covered characters with the `::selection` fill; the rest keeps
/// the text's own.
#[test]
fn partially_selected_svg_text_recolours_only_the_covered_characters() {
    let html = "<style>body{margin:0} text{fill:rgb(255,0,0);font:bold 40px sans-serif}\
        ::selection{background-color:transparent;fill:rgb(0,255,0)}</style>\
        <svg width='300' height='60'><text id=t x='5' y='45'>HHHHHH</text></svg>";
    let columns = |pm: &Pixmap, want: (bool, bool)| -> Vec<u32> { (0..300).filter(|&x| (0..60).any(|y| {
        let (r, g, _, a) = rgb(pm, x, y); a > 200 && (r > 200) == want.0 && (g > 200) == want.1 })).collect() };
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(html, 300.0);
    let text = doc.get_element_by_id("t").unwrap();
    let data = doc.first_child(text).unwrap();
    let range = doc.create_range();
    doc.range_set_start(range, data, 0);
    doc.range_set_end(range, data, 3);
    doc.selection_add_range(range);
    let mut pm = Pixmap::new(300, 60).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let (red, green) = (columns(&pm, (true, false)), columns(&pm, (false, true)));
    assert!(!red.is_empty() && !green.is_empty(), "both paints present: red {red:?} green {green:?}");
    assert!(*green.last().unwrap() <= red[0] + 1, "the first three H are green, the rest red: {green:?} {red:?}");
}

/// SVG 2 §6.6 lists `direction` and `unicode-bidi` as presentation
/// attributes (WPT svg/styling/presentation-attributes.js): they set the
/// projected element's computed style.
#[test]
fn svg_direction_and_unicode_bidi_attributes_are_presentation_hints() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html("<svg width='100' height='40'><text id=t x='5' y='30' \
        direction='rtl' unicode-bidi='bidi-override'>ab</text></svg>", 100.0);
    let mut pm = Pixmap::new(100, 40).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let t = doc.get_element_by_id("t").unwrap();
    assert_eq!(doc.computed_style_property(t, "direction"), "rtl");
    // computed_style_property does not serialize `unicode-bidi`; read the style.
    assert_eq!(doc.get_computed_style(t).map(|style| style.box_.unicode_bidi),
        Some(crate::types::UnicodeBidi::Override));
}

/// css-writing-modes-4 §2.4.2: `unicode-bidi: bidi-override` on a
/// `<tspan>` with `direction="rtl"` reverses its characters, across its own
/// child `<tspan>` too: "a" then red "b" displays red "b" first.
#[test]
fn svg_tspan_bidi_override_reverses_its_content() {
    let pm = render_html("<style>body{margin:0}</style><svg width='300' height='80'><text x='10' y='60' font-size='40'>\
        <tspan unicode-bidi='bidi-override' direction='rtl'>a<tspan fill='red'>b</tspan></tspan></text></svg>", 300, 80);
    let (black, red) = (ink_columns(&pm, false), ink_columns(&pm, true));
    assert!(!black.is_empty() && !red.is_empty());
    assert!(*red.last().unwrap() < black[0] + 2, "b {red:?} paints left of a {black:?}");
}

/// Rows and columns holding dark ink (`ink_columns` with rows too).
fn ink_box(pm: &Pixmap) -> Option<(u32, u32, u32, u32)> {
    let mut found: Option<(u32, u32, u32, u32)> = None;
    for y in 0..pm.height() {
        for x in 0..pm.width() {
            let (r, g, b, a) = rgb(pm, x, y);
            if a > 200 && r < 60 && g < 60 && b < 60 {
                found = Some(match found {
                    None => (x, y, x, y),
                    Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x), y1.max(y)),
                });
            }
        }
    }
    found
}

fn text_path_ink(text_path: &str) -> Option<(u32, u32, u32, u32)> {
    let pm = render_html(&format!("<style>body{{margin:0}}</style><svg width='300' height='200'>\
        <defs><path id='low' d='M 10 170 L 290 170'/><path id='high' d='M 10 60 L 290 60'/></defs>\
        <text font-size='20'>{text_path}HHHH</textPath></text></svg>"), 300, 200);
    ink_box(&pm)
}

/// SVG 2 §11.8.3: the `path` attribute of `<textPath>` takes precedence
/// over `href` (WPT `textpath-path-attr-precedence-over-href`).
#[test]
fn text_path_path_attribute_overrides_href() {
    let (_, y0, _, y1) = text_path_ink("<textPath href='#low' path='M 10 60 L 290 60'>").expect("ink");
    assert!(y1 <= 62 && y0 >= 40, "text sits on the path attribute's line at y=60: {y0}..{y1}");
}

/// An empty or wholly invalid `path` falls back to `href`; invalid data
/// after valid segments keeps those segments (WPT
/// `textpath-path-attr-invalid-path-fallback`, `-empty-fallback`,
/// `-use-up-to-first-error`).
#[test]
fn text_path_invalid_path_attribute_falls_back_to_href() {
    for tp in ["<textPath href='#high' path='Invalid path'>", "<textPath href='#high' path=''>",
        "<textPath path='M 10 60 L 290 60 INVALID'>"] {
        let (_, y0, _, y1) = text_path_ink(tp).unwrap_or_else(|| panic!("no ink for {tp}"));
        assert!(y1 <= 62 && y0 >= 40, "{tp}: text on the y=60 line: {y0}..{y1}");
    }
}

/// SVG 2 §11.8.4: `side="right"` lays the text on the reversed path:
/// it starts at the path's end (x=290) and its glyphs turn round, so they
/// hang below the line (WPT `textpath-side-001`/`003`/`005`).
#[test]
fn text_path_side_right_reverses_the_path() {
    let (lx0, ly0, _, ly1) = text_path_ink("<textPath href='#high'>").expect("left ink");
    assert!(ly1 <= 62 && lx0 < 20, "default side: above y=60 from x=10: {lx0} {ly0}..{ly1}");
    let (rx0, ry0, rx1, ry1) = text_path_ink("<textPath href='#high' side='right'>").expect("right ink");
    assert!(ry0 >= 58 && ry1 > 70, "side=right: rotated glyphs hang below y=60: {ry0}..{ry1}");
    assert!(rx1 <= 292 && rx0 > 150, "side=right: starts at the end x=290 and runs left: {rx0}..{rx1}");
}

/// css-inline-3 §4.1 baselines from the font's metrics (WPT
/// `dominant-baseline-text-before-edge`, `-text-after-edge`,
/// `-hanging-small-font-size`): an Ahem "X" placed by its ascent edge,
/// descent edge, or hanging baseline (80% of the ascent) covers the
/// 100×100 red square.
#[test]
fn svg_dominant_baseline_uses_font_ascent_and_descent() {
    let cases = [
        "<text dominant-baseline='text-before-edge' y='0' fill='lime' font-size='100' font-family='Ahem'>X</text>",
        "<text dominant-baseline='text-after-edge' y='100' fill='lime' font-size='100' font-family='Ahem'>X</text>",
        "<svg viewBox='0 0 0.4 0.4' width='100' height='100'><text dominant-baseline='hanging' fill='lime' \
            font-size='0.5' font-family='Ahem'>X</text></svg>",
    ];
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    for case in cases {
        let mut fonts = webcanvas::fonts::new_font_system();
        let _ = fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf"));
        let mut renderer = Renderer::from_font_system(fonts);
        let mut doc = renderer.load_html(&format!("<style>body{{margin:0}}</style><svg width='100' height='100'>\
            <rect width='100' height='100' fill='red'/>{case}</svg>"), 300.0);
        let mut pm = Pixmap::new(300, 150).unwrap();
        renderer.render(&mut doc, &mut pm, 1.0);
        for (x, y) in [(1, 1), (98, 1), (1, 98), (98, 98), (50, 50)] {
            let (r, g, _, _) = rgb(&pm, x, y);
            assert!(g > 200 && r < 60, "{case}: ({x},{y}) is {:?}", rgb(&pm, x, y));
        }
    }
}

#[test]
fn svg_thin_stroked_square_glyph_keeps_all_mitre_corners() {
    let mut fonts = webcanvas::fonts::new_font_system();
    let ahem = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt/fonts/Ahem.ttf");
    fonts.db_mut().load_font_file(ahem).expect("WPT Ahem");
    let mut renderer = Renderer::from_font_system(fonts);
    let mut paint = |markup| {
        let html = format!("<!doctype html><style>body{{margin:0}}</style><svg width='100' height='60'>{markup}</svg>");
        let mut doc = renderer.load_html_vp(&html, 100.0, 60.0);
        let mut pixmap = Pixmap::new(100, 60).unwrap();
        renderer.render(&mut doc, &mut pixmap, 1.0);
        pixmap
    };
    let text = paint("<text x='21' y='19' font-family='Ahem' font-size='15' fill='none' stroke='darkgreen'>A</text>");
    let rect = paint("<rect x='21' y='7' width='15' height='15' fill='none' stroke='darkgreen'/>");
    for (x, y) in [(20, 6), (36, 6), (20, 22), (36, 22)] {
        let expected = rect.pixel(x, y).unwrap();
        assert_ne!(expected.demultiply().red(), 255, "reference corner at ({x}, {y})");
        assert_eq!(text.pixel(x, y), Some(expected), "glyph corner at ({x}, {y})");
    }
}

/// css-text-3 §2.1 on SVG text (WPT svg/text/reftests `text-transform-001`,
/// `-002`): `text-transform` from the cascade changes the painted glyphs;
/// a `text-transform` attribute is not a presentation attribute.
#[test]
fn svg_text_honours_text_transform() {
    let paint = |text: &str| render_html(&format!("<style>body{{margin:0}}</style><svg width='300' height='60'>{text}</svg>"),
        300, 60).data().to_vec();
    assert!(paint("<text y='40' font-size='30' style='text-transform:uppercase'>Hello, w!</text>")
        == paint("<text y='40' font-size='30'>HELLO, W!</text>"), "uppercase");
    assert!(paint("<text y='40' font-size='30' style='text-transform:capitalize'>hello, <tspan>world</tspan>!</text>")
        == paint("<text y='40' font-size='30'>Hello, <tspan>World</tspan>!</text>"), "capitalize across a tspan");
    assert!(paint("<text y='40' font-size='30' style='text-transform:uppercase'>stra&#xdf;e</text>")
        == paint("<text y='40' font-size='30'>STRASSE</text>"), "one-to-many: \u{df} uppercases to SS");
    assert!(paint("<text y='40' font-size='30' style='text-transform:lowercase'>&#x39f;&#x394;&#x3a5;&#x3a3;</text>")
        == paint("<text y='40' font-size='30'>&#x3bf;&#x3b4;&#x3c5;&#x3c2;</text>"), "contextual: word-final sigma");
    assert!(paint("<text y='40' font-size='30' text-transform='uppercase'>hello</text>")
        == paint("<text y='40' font-size='30'>hello</text>"), "the attribute is not a presentation hint");
}

/// SVG 2 §11.8.2: `<textPath>` may reference a basic shape; a circle's
/// equivalent path starts at (cx + r, cy) and runs clockwise (down first),
/// so the first glyphs sit right of and below the centre (WPT
/// `textpath-shape-001`).
#[test]
fn text_path_follows_a_referenced_circle() {
    let pm = render_html("<style>body{margin:0}</style><svg width='300' height='200'>\
        <defs><circle id='c' cx='150' cy='100' r='60'/></defs>\
        <text font-size='20'><textPath href='#c'>HH</textPath></text></svg>", 300, 200);
    let (x0, y0, x1, y1) = ink_box(&pm).expect("text on the circle");
    assert!(x0 >= 180 && y0 >= 95 && x1 <= 240 && y1 <= 160, "first glyphs at the 3 o'clock start, going down: {x0},{y0}..{x1},{y1}");
}

/// SVG 2 §11.8.3 places typographic characters on the path: a combining
/// mark stays on its base, so "e" + U+0301 spans what precomposed "é"
/// spans (WPT `textpath-combining-marks`).
#[test]
fn text_path_keeps_combining_marks_on_their_base() {
    let ink = |word: &str| ink_box(&render_html(&format!("<style>body{{margin:0}}</style><svg width='300' height='100'>\
        <defs><path id='h' d='M 10 60 L 290 60'/></defs>\
        <text font-size='40'><textPath href='#h'>{word}</textPath></text></svg>"), 300, 100)).expect("ink");
    let (decomposed, precomposed) = (ink("cafe&#x301;x"), ink("caf&#xe9;x"));
    assert!(decomposed.2.abs_diff(precomposed.2) <= 2, "same right edge: {decomposed:?} vs {precomposed:?}");
}

/// css-writing-modes-4 §2.4.2: `isolate-override` also reverses a
/// right-to-left `<tspan>`'s content, as an isolate (FSI-free RLI + RLO).
#[test]
fn svg_tspan_isolate_override_reverses_its_content() {
    let pm = render_html("<style>body{margin:0}</style><svg width='300' height='80'><text x='10' y='60' font-size='40'>\
        <tspan unicode-bidi='isolate-override' direction='rtl'>a<tspan fill='red'>b</tspan></tspan></text></svg>", 300, 80);
    let (black, red) = (ink_columns(&pm, false), ink_columns(&pm, true));
    assert!(!black.is_empty() && !red.is_empty());
    assert!(*red.last().unwrap() < black[0] + 2, "b {red:?} paints left of a {black:?}");
}

/// One-to-many case mapping inside an `x`-list positioned run: "ß" maps
/// to "SS" yet stays one addressable character (SVG 2 §11.5.1), so the
/// run paints without panicking and every glyph lands in order.
#[test]
fn uppercase_sharp_s_in_a_positioned_run_keeps_its_addressable_slot() {
    let pm = render_html("<style>body{margin:0}</style><svg width='300' height='60'>\
        <text x='10 40 70 100 130 160' y='40' font-size='20' style='text-transform:uppercase'>stra&#xdf;e</text></svg>", 300, 60);
    let ink = ink_columns(&pm, false);
    assert!(!ink.is_empty() && ink[0] >= 9 && ink[0] < 20, "starts at x=10: {:?}", ink.first());
    assert!(*ink.last().unwrap() >= 160, "the final E is placed at x=160: {:?}", ink.last());
}

/// A pseudo-element rule in an SVG sheet styles the pseudo-element, not
/// its originating `<text>` (WPT svg/text `first-letter` painted every X):
/// only the first letter is lime, and `::selection` paints nothing unselected.
#[test]
fn svg_sheet_pseudo_element_rules_do_not_style_the_element() {
    let pm = render_html("<style>body{margin:0}</style><svg width='200' height='60'>\
        <style>text::first-letter{fill:lime} text::selection{fill:lime}</style>\
        <text x='10' y='40' font-size='30'>HHH</text></svg>", 200, 60);
    let lime: Vec<u32> = (0..200).filter(|&x| (0..60).any(|y| {
        let (r, g, b, a) = rgb(&pm, x, y); a > 200 && g > 200 && r < 60 && b < 60 })).collect();
    let black = ink_columns(&pm, false);
    assert!(!lime.is_empty() && !black.is_empty(), "a lime first letter and black text: {lime:?} {black:?}");
    assert!(lime.last() < black.first(), "only the first letter is lime: {lime:?} {black:?}");
}

/// HTML §4.2.6 / SVG 2 §6.3: a `<style>` in inline `<svg>` is a document
/// style sheet, so its font rules reach projected SVG text through the
/// shared cascade (WPT svg/text `opacity`, `lengthAdjust-*`).
#[test]
fn svg_style_element_rules_reach_svg_text_font_size() {
    let paint = |body: &str| render_html(&format!("<style>body{{margin:0}}</style>{body}"), 300, 80).data().to_vec();
    assert!(paint("<svg width='300' height='80'><style>text { font-size: 50px; }</style><text x='10' y='60'>tspan</text></svg>")
        == paint("<svg width='300' height='80'><text x='10' y='60' font-size='50'>tspan</text></svg>"));
}

/// An SVG `<style>` styles HTML elements too, cascades in tree order
/// between the HTML `<style>`s around it, is listed in
/// `document.styleSheets` with its `ownerNode`, and removing it drops its
/// rules.
#[test]
fn svg_style_element_is_a_document_style_sheet_in_tree_order() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html("<style id=a>#p { color: rgb(255, 0, 0); } #q { color: rgb(255, 0, 0); }</style>\
        <svg width='10' height='10'><style id=s>#p { color: rgb(0, 128, 0); } #q { color: rgb(0, 128, 0); }</style></svg>\
        <style id=c>#q { color: rgb(0, 0, 255); }</style><p id=p>p</p><p id=q>q</p>", 200.0);
    let mut pm = Pixmap::new(200, 100).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let [a, s, c, p, q] = ["a", "s", "c", "p", "q"].map(|id| doc.get_element_by_id(id).unwrap());
    let owners: Vec<Option<u32>> = doc.style_sheet_list().iter().map(|entry| entry.owner).collect();
    assert_eq!(owners, vec![Some(a), Some(s), Some(c)], "three sheets in tree order");
    assert_eq!(doc.style_sheet_owner_node(1), Some(s));
    assert_eq!(doc.computed_style_property(p, "color"), "rgb(0, 128, 0)", "the svg sheet styles HTML after #a");
    assert_eq!(doc.computed_style_property(q, "color"), "rgb(0, 0, 255)", "and cascades before #c");
    doc.remove(s);
    renderer.render(&mut doc, &mut pm, 1.0);
    assert_eq!(doc.style_sheet_list().len(), 2);
    assert_eq!(doc.computed_style_property(p, "color"), "rgb(255, 0, 0)", "removing it drops its rules");
}

/// `elementFromPoint` and the SVG bounding box reach a shape nested 100
/// `<g>`s deep: no silent depth cut-off (the walks are iterative).
#[test]
fn svg_hit_test_and_bbox_reach_deeply_nested_shapes() {
    let depth = 100;
    let html = format!("<!doctype html><style>body{{margin:0}}svg{{display:block}}</style><svg width='100' height='100'><g id=outer>{}<rect id=r x='10' y='10' width='20' height='20' fill='green'/>{}</g></svg>",
        "<g>".repeat(depth), "</g>".repeat(depth));
    let mut renderer = Renderer::new();
    let doc = renderer.load_html_vp(&html, 800.0, 600.0);
    let (outer, rect) = (doc.get_element_by_id("outer").unwrap(), doc.get_element_by_id("r").unwrap());
    assert_eq!(doc.element_from_point(20.0, 20.0), Some(rect));
    let bounds = doc.get_bounding_client_rect(outer).expect("outer bbox");
    assert!((bounds.x - 10.0).abs() < 0.5 && (bounds.w - 20.0).abs() < 0.5, "{bounds:?}");
}

/// SVG 2 §5.6.2: a `<use>` that references its own ancestor (directly or
/// through another `<use>`) is a circular reference: no hit through it, no
/// hang, and a finite bounding box.
#[test]
fn svg_use_cycles_take_no_hits_and_keep_finite_bounds() {
    let mut renderer = Renderer::new();
    let doc = renderer.load_html_vp("<!doctype html><style>body{margin:0}svg{display:block}</style><svg width='100' height='100'>\
        <g id=a><use id=ua href='#b' x='5'/></g><g id=b><use id=ub href='#a' y='5'/></g>\
        <g id=c><use id=uc href='#c' x='1'/></g></svg>", 800.0, 600.0);
    let hit = doc.element_from_point(50.0, 50.0);
    let cyclic = ["a", "b", "c", "ua", "ub", "uc"].map(|id| doc.get_element_by_id(id));
    assert!(hit.is_some() && !cyclic.contains(&hit), "no element of the cycle is hit: {hit:?}");
    for id in ["a", "b", "c"] {
        if let Some(bounds) = doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()) {
            assert!(bounds.w.is_finite() && bounds.w < 1000.0 && bounds.h < 1000.0, "{id}: {bounds:?}");
        }
    }
}

/// css-color-4 `opacity` from a style declaration on a projected `<tspan>`
/// applies once (WPT svg/text `opacity`): it used to be applied from the
/// native declaration and again from the computed style (0.25, not 0.5).
#[test]
fn svg_tspan_style_opacity_applies_once() {
    let paint = |text: &str| render_html(&format!("<style>body{{margin:0}}</style><svg width='300' height='80'>{text}</svg>"),
        300, 80).data().to_vec();
    assert!(paint("<text x='10' y='60' font-size='50'><tspan style='opacity: 0.5'>tspan</tspan></text>")
        == paint("<text x='10' y='60' font-size='50' opacity='0.5'><tspan>tspan</tspan></text>"));
}

fn svg_page(body: &str) -> Pixmap {
    render_html(&format!("<style>body{{margin:0}} svg{{display:block}}</style><svg width='200' height='200'>{body}</svg>"),
        200, 200)
}

/// css-masking-1 §5.1: a `<clipPath>`'s own `clip-path` intersects its
/// content (WPT css-masking `clip-path-svg-content/clip-path-clip`), and a
/// clipPath child's `clip-path` clips that child (`clip-path-content-clip-001`).
#[test]
fn clip_path_on_a_clip_path_and_on_its_children_intersects() {
    let square = "<clipPath id='sq'><rect x='50' y='50' width='100' height='100'/></clipPath>";
    let target = "<rect width='200' height='200' fill='green' clip-path='url(#c)'/>";
    for clip in ["<clipPath id='c' clip-path='url(#sq)'><circle cx='100' cy='100' r='100'/></clipPath>",
        "<clipPath id='c'><circle cx='100' cy='100' r='100' clip-path='url(#sq)'/></clipPath>"]
    {
        let pm = svg_page(&format!("{square}{clip}{target}"));
        assert!(is_green(&pm, 60, 60) && is_green(&pm, 140, 140), "{clip}");
        assert!(!is_green(&pm, 20, 100) && !is_green(&pm, 100, 180), "{clip}: outside the square");
    }
}

/// A `<use>` inside `<clipPath>` that references a shape adds the shape at
/// the use's transform and offset (WPT `clip-path-content-use-004`).
#[test]
fn clip_path_use_child_contributes_its_referenced_shape() {
    let pm = svg_page("<defs><rect id='r' width='100' height='100'/></defs>\
        <clipPath id='c'><use href='#r' transform='translate(50, 50)'/></clipPath>\
        <rect width='200' height='200' fill='green' clip-path='url(#c)'/>");
    assert!(is_green(&pm, 60, 60) && is_green(&pm, 140, 140));
    assert!(!is_green(&pm, 20, 20) && !is_green(&pm, 170, 170));
}

/// `<text>` in a `<clipPath>` clips by its raw glyph geometry, whatever its
/// `fill` and `stroke` (WPT `clip-path-text-001..004`).
#[test]
fn clip_path_text_child_clips_by_its_glyphs() {
    let green = |pm: &Pixmap| (0..200).flat_map(|y| (0..200).map(move |x| (x, y)))
        .filter(|&(x, y)| is_green(pm, x, y)).collect::<Vec<_>>();
    for text in ["<text x='10' y='150' font-size='60'>HH</text>",
        "<text x='10' y='150' font-size='60'><tspan fill='none' stroke='red'>HH</tspan></text>"]
    {
        let pm = svg_page(&format!("<clipPath id='c'>{text}</clipPath>\
            <rect width='200' height='200' fill='green' clip-path='url(#c)'/>"));
        let painted = green(&pm);
        assert!(painted.len() > 200, "{text}: the glyphs paint");
        assert!(painted.iter().all(|&(_, y)| y > 80 && y < 160), "{text}: only the glyphs paint");
    }
}

/// A `clip-path` that closes a reference cycle is ignored, so the rest of
/// the clipPath still clips (WPT `clip-path-recursion-002`, with Chrome).
#[test]
fn clip_path_cycle_reference_is_ignored() {
    let pm = svg_page("<clipPath id='c'><rect x='50' width='50' height='50' clip-path='url(#c)'/></clipPath>\
        <rect x='50' width='100' height='100' fill='green' clip-path='url(#c)'/>");
    assert!(is_green(&pm, 70, 20));
    assert!(!is_green(&pm, 120, 20) && !is_green(&pm, 70, 70));
}

/// An object-bounding-box clip circle of radius 0.25 on a 200px box is
/// the same circle as a 50px one: ovals are flattened finely enough for
/// the scale they are drawn at (WPT `clip-path-shape-circle-001`).
#[test]
fn small_unit_circle_scaled_up_matches_a_large_circle() {
    let scaled = svg_page("<clipPath id='c' clipPathUnits='objectBoundingBox'><circle cx='0.25' cy='0.25' r='0.25'/></clipPath>\
        <rect width='200' height='200' fill='green' clip-path='url(#c)'/>");
    let direct = svg_page("<circle cx='50' cy='50' r='50' fill='green'/>");
    let differing = scaled.pixels().iter().zip(direct.pixels())
        .filter(|(a, b)| a.alpha().abs_diff(b.alpha()) > 24).count();
    assert_eq!(differing, 0);
}

/// SVG 2 §11.6.2: `refX`/`refY` are in the marker's content coordinates
/// (after its viewBox), and the content is clipped to the marker viewport
/// (WPT css-masking `clip-path-on-marker-*`, svg `painting/marker-*`).
#[test]
fn marker_reference_point_follows_the_view_box_and_content_is_clipped() {
    let pm = svg_page("<marker id='m' viewBox='0 0 10 10' refX='5' refY='5' markerWidth='100' markerHeight='100'>\
        <rect width='10' height='10' fill='green'/></marker>\
        <marker id='o' markerWidth='20' markerHeight='20' markerUnits='userSpaceOnUse'>\
        <rect width='60' height='60' fill='green'/></marker>\
        <path d='M50,50 L50,51' marker-start='url(#m)' fill='none'/>\
        <path d='M150,150 L150,151' marker-start='url(#o)' fill='none'/>");
    assert!(is_green(&pm, 5, 5) && is_green(&pm, 95, 95), "the 10-unit viewBox spans 0..100 around (50, 50)");
    assert!(!is_green(&pm, 105, 105) && !is_green(&pm, 105, 50));
    assert!(is_green(&pm, 165, 165), "inside the 20px viewport");
    assert!(!is_green(&pm, 175, 155) && !is_green(&pm, 155, 175), "clipped at the marker viewport");
}

/// Item (c): stroke geometry from the document cascade. The SVG 2 §6.6
/// presentation attribute is an author-level hint of specificity 0, so a
/// page rule that matches the element beats it, while an inherited page
/// rule loses to it.
#[test]
fn page_stroke_linejoin_ranks_against_the_presentation_attribute() {
    let page = |rule: &str, attr: &str| render_html(&format!("<style>body{{margin:0}} svg{{display:block}} {rule}</style>\
        <svg width='200' height='120'><path d='M20,100 L100,20 L180,100' fill='none' stroke='black' stroke-width='30' {attr}/></svg>"),
        200, 120);
    let ink = |pm: &Pixmap, y: u32| rgb(pm, 100, y).0 < 128;
    // The 90° corner's outer edge: miter reaches y≈-1, round y=5, bevel y≈9.4.
    let direct = page("path{stroke-linejoin:round}", "stroke-linejoin='bevel'");
    assert!(ink(&direct, 7) && !ink(&direct, 2), "the matching page rule wins: round");
    let inherited = page("svg{stroke-linejoin:round}", "stroke-linejoin='bevel'");
    assert!(!ink(&inherited, 7) && ink(&inherited, 12), "the element's attribute beats inheritance: bevel");
    let only_inherited = page("svg{stroke-linejoin:round}", "");
    assert!(ink(&only_inherited, 7) && !ink(&only_inherited, 2), "inherited round");
    let attribute = page("", "stroke-linejoin='bevel'");
    assert!(!ink(&attribute, 7) && ink(&attribute, 12), "attribute alone: bevel");
}

/// `opacity` on projected SVG content has one source, the computed value:
/// a matching page rule beats the presentation attribute instead of
/// multiplying with it, and the outermost `<svg>` is faded once.
#[test]
fn svg_opacity_comes_from_the_computed_value_once() {
    let alpha = |rule: &str, svg_attr: &str, rect_attr: &str| {
        let pm = render_html(&format!("<style>body{{margin:0}} svg{{display:block}} {rule}</style>\
            <svg width='100' height='100' {svg_attr}><rect width='100' height='100' fill='black' {rect_attr}/></svg>"),
            100, 100);
        rgb(&pm, 50, 50).0
    };
    // Black at 50% over white is about 128.
    let half = |value: u8| (118..=138).contains(&value);
    assert!(half(alpha("rect{opacity:.5}", "", "opacity='0.5'")), "the page rule wins, not 0.25");
    assert!(half(alpha("rect{opacity:.5}", "", "")), "page rule alone");
    assert!(half(alpha("", "", "opacity='0.5'")), "attribute alone");
    assert!(half(alpha("rect{opacity:.5}", "", "opacity='0.2'")), "page rule over a different attribute");
    assert!(half(alpha("", "opacity='0.5'", "")), "outer svg attribute applies once");
    assert!(half(alpha("svg{opacity:.5}", "", "")), "outer svg page rule applies once");
}


/// A `<use>` instance inherits stroke geometry from the `<use>` (and its
/// ancestors), not from the referenced element's `<defs>` parent.
#[test]
fn use_instance_inherits_stroke_linejoin_from_the_use() {
    let page = |use_attrs: &str| render_html(&format!("<style>body{{margin:0}} svg{{display:block}}</style>\
        <svg width='200' height='120'><defs><path id='p' d='M20,100 L100,20 L180,100' fill='none' stroke='black' stroke-width='30'/></defs>\
        <use href='#p' {use_attrs}/></svg>"), 200, 120);
    let ink = |pm: &Pixmap, y: u32| rgb(pm, 100, y).0 < 128;
    let round = page("stroke-linejoin='round'");
    assert!(ink(&round, 7) && !ink(&round, 2), "round from the use");
    let miter = page("");
    assert!(ink(&miter, 2), "miter by default");
}

/// A chain of 500 distinct clipPaths, each clipped by the next, paints at
/// the default stack and applies to its end, as Chrome 155 does (a 100px
/// clip 400 deep still clips).
#[test]
fn long_clip_path_chain_paints_on_the_default_stack() {
    let mut defs = String::new();
    for index in 0..500 {
        defs.push_str(&format!("<clipPath id='c{index}' clip-path='url(#c{})'><rect width='{}' height='200'/></clipPath>",
            index + 1, if index == 400 { 100 } else { 200 }));
    }
    let pm = svg_page(&format!("{defs}<rect width='200' height='200' fill='green' clip-path='url(#c0)'/>"));
    assert!(is_green(&pm, 50, 50), "inside every clip");
    assert!(!is_green(&pm, 150, 50), "the 400th clipPath of the chain still clips");
}

/// The same depth through clipPath *children* (each clipPath's rect is
/// clipped by the next clipPath) paints on the default stack too.
#[test]
fn deep_clip_path_child_references_paint_on_the_default_stack() {
    let mut defs = String::new();
    for index in 0..100 {
        defs.push_str(&format!("<clipPath id='c{index}'><rect width='{}' height='200' clip-path='url(#c{})'/></clipPath>",
            if index == 80 { 100 } else { 200 }, index + 1));
    }
    let pm = svg_page(&format!("{defs}<rect width='200' height='200' fill='green' clip-path='url(#c0)'/>"));
    assert!(is_green(&pm, 50, 50));
    assert!(!is_green(&pm, 150, 50), "the 80th clipPath still clips");
}

fn is_blue(pm: &Pixmap, x: u32, y: u32) -> bool {
    let (r, g, b, a) = rgb(pm, x, y);
    a > 200 && b > 200 && r < 40 && g < 40
}

/// SVG 2 §13.4: `fill: context-fill` computes to itself (it does not
/// inherit the parent's colour) and serializes as the keyword; outside a
/// `<use>` or marker there is no context element, so it paints `none`.
#[test]
fn context_fill_computes_to_itself_and_is_none_without_a_context_element() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html("<style>body{margin:0} svg{display:block}</style>\
        <svg width='200' height='200' fill='red'><rect id=r width='100' height='100' fill='context-fill'/>\
        <rect id=s x='100' width='100' height='100' style='fill:CONTEXT-STROKE'/></svg>", 200.0);
    let mut pm = Pixmap::new(200, 200).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let r = doc.get_element_by_id("r").unwrap();
    let s = doc.get_element_by_id("s").unwrap();
    assert_eq!(doc.computed_style_property(r, "fill"), "context-fill");
    assert_eq!(doc.computed_style_property(s, "fill"), "context-stroke");
    // `CSS.supports` uses the same grammar as the cascade.
    for (property, value, valid) in [("fill", "context-fill", true), ("stroke", "context-stroke", true),
        ("fill", "context-fill red", false), ("marker-start", "url(#m)", true), ("marker", "none", true),
        ("marker-end", "auto", false), ("text-anchor", "middle", true), ("dominant-baseline", "central", true),
        ("clip-rule", "evenodd", true), ("clip-rule", "even", false)] {
        assert_eq!(crate::css::parser::supports_declaration_matches(property, value), valid, "{property}: {value}");
    }
    assert_eq!(rgb(&pm, 50, 50), (255, 255, 255, 255), "no context element: none (the page background shows)");
    assert_eq!(rgb(&pm, 150, 50), (255, 255, 255, 255));
}

/// WPT svg `painting/reftests/paint-context-002`/`-003`: inside a `<use>`
/// instance, `context-fill`/`context-stroke` are the `<use>`'s fill and
/// stroke.
#[test]
fn context_paint_in_a_use_instance_takes_the_use_paint() {
    let pm = svg_page("<defs><rect id='r' width='80' height='80' style='fill:context-stroke;stroke:context-fill;stroke-width:10'/></defs>\
        <use href='#r' x='10' y='10' fill='blue' stroke='green'/>\
        <g color='green'><use href='#r' x='110' y='110' fill='none' stroke='currentcolor'/></g>");
    assert!(is_green(&pm, 50, 50), "fill: context-stroke");
    assert!(is_blue(&pm, 10, 50), "stroke: context-fill");
    assert!(is_green(&pm, 150, 150), "context-stroke = the use's currentcolor stroke");
    assert_eq!(rgb(&pm, 107, 150), (255, 255, 255, 255), "stroke: context-fill = none");
}

/// WPT svg `painting/reftests/paint-context-004`/`-007`: a context paint
/// server resolves against the context element's bounding box and user
/// space, so two children share one gradient.
#[test]
fn context_paint_server_uses_the_context_element_box() {
    let pm = svg_page("<defs><linearGradient id='lg'><stop offset='0' stop-color='blue'/><stop offset='0.5' stop-color='blue'/>\
        <stop offset='0.5' stop-color='lime'/><stop offset='1' stop-color='lime'/></linearGradient>\
        <g id='g'><rect width='100' height='50' fill='context-fill'/><rect x='100' width='100' height='50' fill='context-fill'/></g></defs>\
        <use href='#g' fill='url(#lg)'/>");
    assert!(is_blue(&pm, 80, 25), "left of the shared gradient's midpoint");
    let (r, g, b, _) = rgb(&pm, 120, 25);
    assert!(g > 200 && r < 40 && b < 40, "right of it: {:?}", (r, g, b));
}

/// SVG 2 §13.4 for markers: the marked shape is the context element
/// (WPT svg `text/reftests/text-context-fill`, `painting/reftests/paint-context-006`).
#[test]
fn marker_context_stroke_is_the_marked_shape_stroke() {
    let pm = svg_page("<defs><marker id='m' markerWidth='40' markerHeight='40' markerUnits='userSpaceOnUse' refX='20' refY='20'>\
        <rect width='40' height='40' fill='context-stroke'/></marker></defs>\
        <line x1='50' y1='100' x2='150' y2='100' stroke='blue' marker-end='url(#m)'/>");
    assert!(is_blue(&pm, 160, 90));
}

/// SVG 2 §11.6.3: markers from class rules and the `marker` shorthand in
/// `style`, one per vertex; the `marker` attribute is not a presentation
/// attribute (Chrome 155 ignores it).
#[test]
fn marker_properties_come_from_rules_and_the_shorthand_not_the_marker_attribute() {
    let marker = "<marker id='m' markerWidth='10' markerHeight='10' markerUnits='userSpaceOnUse' refX='5' refY='5'>\
        <rect width='10' height='10' fill='green'/></marker>";
    let pm = svg_page(&format!("<style>.s {{ marker-start: url(#m) }}</style><defs>{marker}</defs>\
        <path class='s' d='M20 20 L100 20' stroke='black'/>\
        <path d='M20 60 L60 60 L100 60' stroke='black' style='marker:url(#m)'/>\
        <path d='M20 100 L100 100' stroke='black' marker='url(#m)'/>"));
    assert!(is_green(&pm, 20, 16), "marker-start from a class rule");
    assert!(!is_green(&pm, 100, 16));
    for x in [20, 60, 100] { assert!(is_green(&pm, x, 56), "shorthand marker at x={x}"); }
    assert!(!is_green(&pm, 20, 96), "no marker attribute");
}

/// SVG 2 §13.5.1 `paint-order: markers` paints the markers first, under
/// the stroke.
#[test]
fn paint_order_places_markers_among_fill_and_stroke() {
    let marker = "<marker id='m' markerWidth='20' markerHeight='20' markerUnits='userSpaceOnUse' refX='10' refY='10'>\
        <rect width='20' height='20' fill='blue'/></marker>";
    let pm = svg_page(&format!("<defs>{marker}</defs>\
        <path d='M20 50 L100 50' stroke='lime' stroke-width='30' marker-start='url(#m)' style='paint-order:markers'/>\
        <path d='M20 150 L100 150' stroke='lime' stroke-width='30' marker-start='url(#m)'/>"));
    let (r, g, b, _) = rgb(&pm, 25, 50);
    assert!(g > 200 && r < 40 && b < 40, "stroke over the marker: {:?}", (r, g, b));
    assert!(is_blue(&pm, 25, 150), "markers last by default");
}

/// WPT svg `painting/reftests/marker-units-strokewidth-non-scaling-stroke`:
/// with a non-scaling stroke, `markerUnits="strokeWidth"` scales by the
/// screen-space stroke width.
#[test]
fn stroke_width_marker_units_follow_a_non_scaling_stroke() {
    let pm = svg_page("<marker id='m' orient='0' refY='5' markerUnits='strokeWidth' markerWidth='10' markerHeight='10'>\
        <rect width='10' height='10' fill='green'/></marker>\
        <line x2='10' y1='5' y2='5' vector-effect='non-scaling-stroke' stroke='red' stroke-width='10' \
        marker-start='url(#m)' transform='scale(10)'/>");
    assert!(is_green(&pm, 50, 50) && is_green(&pm, 95, 95));
    assert!(!is_green(&pm, 105, 50), "the marker is 100px, not 1000px");
}

/// `clip-rule`, `paint-order`, `text-anchor`, `dominant-baseline` and
/// `marker-*` are computed by the shared cascade from their presentation
/// attributes and serialize as Chrome 155 does; `marker` is a shorthand
/// property, and its attribute is ignored.
#[test]
fn svg_presentation_properties_compute_and_serialize() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html("<svg width='10' height='10'>\
        <g id=g clip-rule='evenodd' paint-order='stroke' text-anchor='middle' dominant-baseline='central' \
        marker-start='url(#a)' marker-mid=\"url('#b')\" marker-end='none'><path id=p d='M0 0'/></g>\
        <path id=q style='marker:url(#m)'/><path id=r marker='url(#m)'/></svg>", 10.0);
    let g = doc.get_element_by_id("g").unwrap();
    let p = doc.get_element_by_id("p").unwrap();
    let q = doc.get_element_by_id("q").unwrap();
    let r = doc.get_element_by_id("r").unwrap();
    for (id, name, value) in [(g, "clip-rule", "evenodd"), (g, "paint-order", "stroke"), (g, "text-anchor", "middle"),
        (g, "dominant-baseline", "central"), (g, "marker-start", "url(\"#a\")"), (g, "marker-mid", "url(\"#b\")"),
        (g, "marker-end", "none"), (g, "marker", ""),
        // Inherited.
        (p, "clip-rule", "evenodd"), (p, "text-anchor", "middle"), (p, "marker-start", "url(\"#a\")"),
        (q, "marker-start", "url(\"#m\")"), (q, "marker-end", "url(\"#m\")"), (q, "marker", "url(\"#m\")"),
        (r, "marker-start", "none"), (r, "clip-rule", "nonzero"), (r, "text-anchor", "start"),
        (r, "dominant-baseline", "auto")] {
        assert_eq!(doc.computed_style_property(id, name), value, "{name}");
    }
}

/// A page rule matching the element beats its presentation attribute; the
/// attribute beats an inherited page rule (as for `stroke-linejoin`).
#[test]
fn page_marker_and_paint_order_rules_rank_against_presentation_attributes() {
    let marker = |id: &str, color: &str| format!("<marker id='{id}' markerWidth='20' markerHeight='20' \
        markerUnits='userSpaceOnUse' refX='10' refY='10'><rect width='20' height='20' fill='{color}'/></marker>");
    let pm = render_html(&format!("<style>body{{margin:0}} svg{{display:block}} #own {{ marker-start: url(#blue) }} \
        #parent {{ marker-start: url(#blue) }}</style><svg width='200' height='200'><defs>{}{}</defs>\
        <path id=own d='M20 20 L100 20' stroke='black' marker-start='url(#green)'/>\
        <g id=parent><path d='M20 100 L100 100' stroke='black' marker-start='url(#green)'/></g></svg>",
        marker("green", "green"), marker("blue", "blue")), 200, 200);
    assert!(is_blue(&pm, 20, 20), "the page rule on the element wins");
    assert!(is_green(&pm, 20, 100), "the attribute beats an inherited page rule");
}

/// SVG 2 §9.3.1: the CSS `d` property (here in `style`) gives the path its
/// data, markers included (WPT svg `path/property/marker-path`).
#[test]
fn css_d_property_draws_the_path_and_its_markers() {
    let pm = svg_page("<defs><marker id='m' markerWidth='20' markerHeight='20' markerUnits='userSpaceOnUse' refX='10' refY='10'>\
        <rect width='20' height='20' fill='blue'/></marker></defs>\
        <path d='M0 0' style='d: path(\"M 20 100 L 100 100 L 180 100\"); stroke: green; stroke-width: 10; marker-mid: url(#m)'/>");
    assert!(is_green(&pm, 50, 100));
    assert!(is_blue(&pm, 100, 95));
}

/// WPT svg `painting/reftests/paint-context-003`: a context element whose
/// fill or stroke is `currentcolor` passes on the keyword (its computed
/// value, css-color-4), so the painted element resolves it with its own
/// `color`, not the `<use>`'s.
#[test]
fn context_paint_of_a_currentcolor_use_takes_the_painted_element_color() {
    let pm = svg_page("<defs><g id='g' color='green'><rect width='60' height='60' fill='context-fill' stroke='context-stroke'/></g></defs>\
        <g color='red' style='stroke-width:16px'>\
        <use x='20' y='20' href='#g' stroke='none' fill='currentcolor'/>\
        <use x='120' y='20' href='#g' stroke='currentcolor' fill='none'/></g>");
    assert!(is_green(&pm, 50, 50), "context-fill = the use's currentcolor in the rect's color: {:?}", rgb(&pm, 50, 50));
    assert!(is_green(&pm, 120, 50), "context-stroke likewise: {:?}", rgb(&pm, 120, 50));
    assert_eq!(rgb(&pm, 150, 50), (255, 255, 255, 255), "fill none");
}

/// SVG 2 §14.3.3 `patternContentUnits="objectBoundingBox"`: the content is
/// in fractions of the bounding box (WPT svg `paint-context-004`, where the
/// box is the `<use>`'s, the context element).
#[test]
fn object_bounding_box_pattern_content_scales_with_the_box() {
    let pm = svg_page("<defs><pattern id='p' width='0.5' height='0.5' patternContentUnits='objectBoundingBox'>\
        <rect width='0.25' height='0.5' fill='blue'/></pattern>\
        <g id='g'><rect width='160' height='160' fill='context-fill'/></g></defs>\
        <use href='#g' x='20' y='20' fill='url(#p)'/>");
    assert!(is_blue(&pm, 30, 30), "a tile's left quarter of the box: {:?}", rgb(&pm, 30, 30));
    assert!(is_blue(&pm, 30, 150), "the next tile down: {:?}", rgb(&pm, 30, 150));
    assert_eq!(rgb(&pm, 80, 30), (255, 255, 255, 255), "the tile's right half is empty");
    assert!(is_blue(&pm, 110, 30), "the next tile across");
}

/// SVG 2 §11.6.2: `orient` takes any `<angle>` (WPT svg `paint-context-006`:
/// `orient="0.25turn"`).
#[test]
fn marker_orient_accepts_angle_units() {
    for orient in ["90", "90deg", "0.25turn", "100grad"] {
        let pm = svg_page(&format!("<defs><marker id='m' markerUnits='userSpaceOnUse' markerWidth='80' markerHeight='20' orient='{orient}'>\
            <rect width='80' height='20' fill='blue'/></marker></defs>\
            <path d='M 100 40 h 1' marker-start='url(#m)'/>"));
        assert!(is_blue(&pm, 90, 100), "{orient}: the marker turned down");
        assert_eq!(rgb(&pm, 150, 50), (255, 255, 255, 255), "{orient}: not along x");
    }
}

/// SVG 2 §5.6.2: a `<use>`'s `width`/`height` replace those of the `<svg>`
/// it references (WPT svg `painting/reftests/paint-order-002`); the
/// override reaches that `<svg>` only, not one nested in it.
#[test]
fn use_width_and_height_size_the_referenced_svg() {
    let pm = svg_page("<defs><svg id='s' viewBox='0 0 10 10'><rect width='10' height='10' fill='blue'/>\
        <svg x='0' y='0' width='5' height='5' viewBox='0 0 10 10'><rect width='10' height='10' fill='green'/></svg></svg></defs>\
        <use href='#s' width='100' height='100'/>");
    assert!(is_green(&pm, 20, 20), "the inner svg keeps its own 5-unit size: {:?}", rgb(&pm, 20, 20));
    assert!(is_blue(&pm, 80, 80), "the outer svg is 100 wide: {:?}", rgb(&pm, 80, 80));
    assert_eq!(rgb(&pm, 150, 150), (255, 255, 255, 255), "not the 200px viewport");
}

/// SVG 2 §11.6.2: a `marker-*` `url()` into another SVG document loads with
/// the document's external `<use>` resources and paints with that
/// document's ids and style sheet (WPT svg `marker-external-reference`).
#[test]
fn external_marker_reference_paints_after_its_document_loads() {
    use crate::svg::{parse_svg_document, rasterize_svg_document_to_rgba};
    let mut doc = parse_svg_document("<svg width='40' height='40'>\
        <path d='M 20 20 h 1' marker-start='url(res.svg#m)'/></svg>").unwrap();
    assert_eq!(doc.pending_external_resources("https://example.test/"), vec!["https://example.test/res.svg".to_string()]);
    let render = |doc: &crate::svg::SvgDocument| rasterize_svg_document_to_rgba(
        doc, 40, 40, (40.0, 40.0), crate::types::Color::BLACK, Some(crate::types::Color::BLACK), None).unwrap();
    assert!(render(&doc).chunks_exact(4).all(|pixel| pixel[3] == 0));
    let resources = std::sync::Arc::new(parse_svg_document("<svg><style>.c{fill:blue}</style>\
        <marker id='m' markerUnits='userSpaceOnUse' markerWidth='10' markerHeight='10' refX='5' refY='5'>\
        <rect class='c' width='10' height='10'/></marker></svg>").unwrap());
    assert!(doc.attach_external_use("https://example.test/res.svg", "https://example.test/", resources));
    let pixels = render(&doc);
    assert_eq!(&pixels[(20 * 40 + 20) * 4..][..4], &[0, 0, 255, 255]);
}

#[test]
fn cross_origin_svg_paint_requires_an_independent_attachment() {
    use crate::svg::{parse_svg_document, rasterize_svg_document_to_rgba};
    let base = "http://web-platform.test:8990/owner.svg";
    let remote = "http://www.web-platform.test:8990/resources.svg?pipe=header(Access-Control-Allow-Origin,*)";
    let mut owner = parse_svg_document(&format!(r#"<svg width="40" height="20">
        <rect width="20" height="20" fill="url('{remote}#color') red"/>
        <use href="{remote}#shape" x="20"/>
    </svg>"#)).unwrap();
    assert!(owner.pending_external_resources(base).is_empty());
    let render = |owner: &crate::svg::SvgDocument| {
        let pixels = rasterize_svg_document_to_rgba(owner, 40, 20, (40.0, 20.0),
            crate::types::Color::BLACK, Some(crate::types::Color::BLACK), None).unwrap();
        let center = |x: usize| <[u8; 4]>::try_from(&pixels[(10 * 40 + x) * 4..][..4]).unwrap();
        (center(10), center(30))
    };
    let red = [255, 0, 0, 255];
    let green = [0, 255, 0, 255];
    let transparent = [0, 0, 0, 0];
    assert_eq!(render(&owner), (red, transparent));

    let origin = crate::loading::http_origin(base).unwrap();
    let other = crate::loading::http_origin(remote).unwrap();
    let sprite = r#"<svg>
        <style>.light { stop-color: lime; }</style>
        <linearGradient id="color"><stop offset="0" class="light"/>
          <stop offset="1" class="light"/></linearGradient>
        <rect id="shape" width="20" height="20" fill="yellow"/>
        <pattern id="tile" patternUnits="userSpaceOnUse" width="20" height="20">
          <rect width="20" height="20" fill="yellow"/>
        </pattern>
    </svg>"#;
    let ok = reqwest::StatusCode::OK;
    let header = "access-control-allow-origin";
    let mut headers = reqwest::header::HeaderMap::new();
    assert!(!owner.attach_cors_gradient_response(remote, base, &origin, ok, &headers, sprite));
    headers.insert(header, other.parse().unwrap());
    assert!(!owner.attach_cors_gradient_response(remote, base, &origin, ok, &headers, sprite));
    headers.append(header, "*".parse().unwrap());
    assert!(!owner.attach_cors_gradient_response(remote, base, &origin, ok, &headers, sprite));
    assert_eq!(render(&owner), (red, transparent));

    headers.insert(header, origin.parse().unwrap());
    let mut exact = owner.clone();
    assert!(exact.attach_cors_gradient_response(remote, remote, &origin, ok, &headers, sprite));
    assert_eq!(render(&exact), (green, transparent));

    headers.insert(header, "*".parse().unwrap());
    assert!(!owner.attach_cors_gradient_response(remote, base, &origin,
        reqwest::StatusCode::FORBIDDEN, &headers, sprite));
    assert!(owner.attach_cors_gradient_response(remote, base, &origin, ok, &headers, sprite));
    assert!(owner.external_documents.is_empty());
    assert_eq!(render(&owner), (green, transparent));

    let mut pattern = parse_svg_document(&format!(r#"<svg width="40" height="20">
        <rect width="20" height="20" fill="url('{remote}#tile') red"/>
        <use href="{remote}#shape" x="20"/>
    </svg>"#)).unwrap();
    assert!(pattern.attach_cors_gradient_response(remote, base, &origin, ok, &headers, sprite));
    assert_eq!(render(&pattern), (red, transparent));

    let mut use_only = parse_svg_document(&format!(r#"<svg width="40" height="20">
        <use href="{remote}#shape" x="20"/>
    </svg>"#)).unwrap();
    assert!(!use_only.attach_cors_gradient_response(remote, base, &origin, ok, &headers, sprite));
    assert_eq!(render(&use_only), (transparent, transparent));

    owner.image_document = true;
    assert!(!owner.attach_cors_gradient_response(remote, base, &origin, ok, &headers, sprite));
    assert_eq!(render(&owner), (red, transparent));
}

#[test]
fn quoted_svg_paint_url_keeps_its_query_fragment_and_fallback() {
    use crate::svg::{parse_svg_document, rasterize_svg_document_to_rgba};
    let mut doc = parse_svg_document(r##"<svg width="30" height="10">
        <style>.css-paint { fill: url('paint.svg?pipe=header(name,value)#g') red }</style>
        <rect width="10" height="10" fill="url('paint.svg?pipe=header(name,value)#g') red"/>
        <rect x="10" width="10" height="10" style="fill:url('paint.svg?pipe=header(name,value)#g') red"/>
        <rect x="20" width="10" height="10" class="css-paint"/>
    </svg>"##).unwrap();
    let base = "https://example.test/root.svg";
    let url = "https://example.test/paint.svg?pipe=header(name,value)";
    assert_eq!(doc.pending_external_resources(base), [url]);
    let render = |doc: &crate::svg::SvgDocument| rasterize_svg_document_to_rgba(
        doc, 30, 10, (30.0, 10.0), crate::types::Color::BLACK, Some(crate::types::Color::BLACK), None).unwrap();
    assert!(render(&doc).chunks_exact(4).all(|pixel| pixel == [255, 0, 0, 255]));
    let resource = std::sync::Arc::new(parse_svg_document(r#"<svg>
        <linearGradient id="g"><stop offset="0" stop-color="blue"/><stop offset="1" stop-color="blue"/></linearGradient>
    </svg>"#).unwrap());
    assert!(doc.attach_external_use(url, base, resource));
    assert!(render(&doc).chunks_exact(4).all(|pixel| pixel == [0, 0, 255, 255]));
}

#[test]
fn pending_same_origin_svg_clip_has_empty_paint_and_hit_coverage() {
    use crate::svg::parse_svg_document;
    use std::time::Duration;

    let base = "https://example.test/css/clip-host.html";
    let url = "https://example.test/css/pending-clip-scheduler.svg?pipe=trickle(d10)";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_with_base(r#"<!doctype html><style>
        body { margin: 0 }
        div { width: 20px; height: 20px }
        #under { background: lime }
        #clip { background: red }
    </style><div id=under><div id=clip></div></div>"#, base, 40.0, 40.0);
    let target = doc.get_element_by_id("clip").unwrap();
    let under = doc.get_element_by_id("under").unwrap();

    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let clip_style = |fragment| format!("clip-path: url('pending-clip-scheduler.svg?pipe=trickle(d10)#{fragment}')");
    doc.set_attribute(target, "style", &clip_style("left"));
    renderer.layout_engine().layout(&mut doc, 40.0);
    let release_rx = std::sync::Mutex::new(release_rx);
    crate::restart_async_image_fetches_with_loader(&mut doc, std::sync::Arc::new(move |source| {
        entered_tx.send(source.to_owned()).ok()?;
        if source != url { return None; }
        release_rx.lock().unwrap().recv_timeout(Duration::from_secs(10)).ok()?;
        let clip = parse_svg_document(r#"<svg><clipPath id="left"><rect width="10" height="20"/></clipPath></svg>"#).ok()?;
        Some(crate::html::DecodedImage::SvgDocument(std::sync::Arc::new(clip), 20.0, 20.0))
    }));
    assert_eq!(entered_rx.recv_timeout(Duration::from_secs(3)).unwrap(), url);
    let frame = |renderer: &mut Renderer, doc: &mut crate::types::Document| {
        renderer.layout_engine().layout(doc, 40.0);
        let mut pixmap = Pixmap::new(40, 40).unwrap();
        renderer.render(doc, &mut pixmap, 1.0);
        (rgb(&pixmap, 5, 5), rgb(&pixmap, 15, 5),
            doc.element_from_point(5.0, 5.0), doc.element_from_point(15.0, 5.0))
    };
    let green = (0, 255, 0, 255);
    let red = (255, 0, 0, 255);
    assert_eq!(frame(&mut renderer, &mut doc), (green, green, Some(under), Some(under)));
    assert!(!crate::renderer::display_list_builder::external_clip_path_is_loading(
        &format!("{url}#left"), "https://example.test:444/css/clip-host.html"));

    release_tx.send(()).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    let publication = loop {
        let poll = doc.poll_pending_images_detailed();
        if poll.loaded_any { break poll; }
        assert!(std::time::Instant::now() < deadline, "clip load was not published");
        std::thread::sleep(Duration::from_millis(1));
    };
    assert_eq!(publication.paint_rects, [doc.get_node(target).unwrap().layout.border_rect]);
    renderer.invalidate_display_list();
    assert_eq!(frame(&mut renderer, &mut doc), (red, green, Some(target), Some(under)));

    doc.set_attribute(target, "style", &clip_style("missing"));
    assert_eq!(frame(&mut renderer, &mut doc), (red, red, Some(target), Some(target)));
}

/// An inline `<svg>` is replaced content: the box walk does not descend
/// into it (`PaintChildren::of`), and `<foreignObject>` HTML still paints,
/// through the SVG raster's own document (`svg::paint::paint_foreign_object`).
#[test]
fn inline_svg_foreign_object_html_paints_without_the_box_walk() {
    let pm = svg_page("<foreignObject x='20' y='20' width='100' height='60'>\
        <div xmlns='http://www.w3.org/1999/xhtml' style='background:lime;width:100px;height:60px'></div></foreignObject>\
        <g><rect x='20' y='120' width='60' height='40' fill='blue'/></g>");
    let (r, g, b, _) = rgb(&pm, 60, 50);
    assert!(g > 200 && r < 40 && b < 40, "the foreignObject's lime div: {:?}", (r, g, b));
    assert!(is_blue(&pm, 50, 140), "SVG content beside it");
    assert_eq!(rgb(&pm, 150, 50), (255, 255, 255, 255));
}

/// A QName bound to XHTML inside `foreignObject` projects to the HTML local
/// tag, so HTML UA rules (including `div { display:block }`) apply.
#[test]
fn inline_svg_foreign_object_xhtml_prefixed_div_paints() {
    let pm = svg_page("<foreignObject x='20' y='20' width='100' height='60'>\
        <html:div xmlns:html='http://www.w3.org/1999/xhtml' style='background:lime;width:100px;height:60px'></html:div></foreignObject>");
    let (r, g, b, _) = rgb(&pm, 60, 50);
    assert!(g > 200 && r < 40 && b < 40, "the prefixed XHTML div paints lime: {:?}", (r, g, b));
    assert_eq!(rgb(&pm, 150, 50), (255, 255, 255, 255));
}

/// An Ahem `<text>` in a 300×200 inline svg (the font loaded from the WPT
/// checkout).
fn ahem_svg_page(body: &str) -> Pixmap {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    let _ = fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf"));
    let mut renderer = Renderer::from_font_system(fonts);
    let mut doc = renderer.load_html(&format!("<style>body{{margin:0}} svg{{display:block}}</style>\
        <svg width='300' height='200'>{body}</svg>"), 300.0);
    let mut pm = Pixmap::new(300, 200).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    pm
}

/// SVG 2 §11.5.3 `rotate`: each character turns about its own origin, and
/// a single value (or the last of a list) applies to every remaining
/// character (WPT svg `painting/reftests/paint-context-006`, whose marker
/// text has `rotate="-45"`).
#[test]
fn svg_text_rotate_turns_each_glyph_about_its_origin() {
    let lime = |pm: &Pixmap, x, y| { let (r, g, b, _) = rgb(pm, x, y); g > 200 && r < 60 && b < 60 };
    let plain = ahem_svg_page("<text x='100' y='100' font-size='80' font-family='Ahem' fill='lime'>XX</text>");
    assert!(lime(&plain, 175, 40) && !lime(&plain, 160, 140), "unrotated square 100..180 × 36..116");
    let turned = ahem_svg_page("<text x='100' y='100' font-size='80' font-family='Ahem' fill='lime' rotate='45'>XX</text>");
    assert!(!lime(&turned, 175, 40), "the first glyph's corner turned away: {:?}", rgb(&turned, 175, 40));
    assert!(lime(&turned, 160, 140), "the first glyph turned below its baseline: {:?}", rgb(&turned, 160, 140));
    assert!(lime(&turned, 240, 140), "the last value turns the second glyph too: {:?}", rgb(&turned, 240, 140));
}

/// SVG 2 §13.7 `paint-order` on text: `stroke` paints the stroke first and
/// the fill over it (WPT svg `painting/reftests/paint-order-003`).
#[test]
fn svg_text_paints_in_paint_order() {
    let page = |order: &str| ahem_svg_page(&format!("<text x='40' y='100' font-size='80' font-family='Ahem' fill='blue' \
        stroke='lime' stroke-width='20' style='paint-order:{order}'>X</text>"));
    let inner_edge = (43, 80);
    let normal = page("normal");
    let (r, g, b, _) = rgb(&normal, inner_edge.0, inner_edge.1);
    assert!(g > 200 && r < 60 && b < 60, "normal: the stroke covers the fill's edge: {:?}", (r, g, b));
    assert!(is_blue(&page("stroke"), inner_edge.0, inner_edge.1), "stroke first: the fill covers it");
    assert!(is_blue(&page("stroke"), 80, 80), "the fill's middle");
}

/// SVG 2 §5.6.2: a `<use>` instance inherits from the `<use>`, not from the
/// referenced element's own ancestors; only what is declared on (or matches)
/// an instance element replaces that. Here the `<defs>` group says red and
/// 10px, the `<use>` blue and 60px.
#[test]
fn use_instance_inherits_fill_and_font_size_from_the_use() {
    let pm = ahem_svg_page("<defs><g fill='red' font-size='10' color='red'><symbol id='s'>\
        <rect width='40' height='40'/><text x='50' y='150' font-family='Ahem'>X</text>\
        <rect x='200' width='40' height='40' fill='currentcolor'/></symbol></g></defs>\
        <use href='#s' fill='blue' font-size='60' color='blue' width='300' height='200'/>");
    assert!(is_blue(&pm, 20, 20), "fill from the use: {:?}", rgb(&pm, 20, 20));
    assert!(is_blue(&pm, 100, 140), "a 60px glyph (10px would end at x=60): {:?}", rgb(&pm, 100, 140));
    assert!(is_blue(&pm, 220, 20), "currentcolor from the use's color: {:?}", rgb(&pm, 220, 20));
    // A `fill-color` longhand declared on the instance element is its own.
    let pm = ahem_svg_page("<defs><g fill='red'><symbol id='s'><rect width='40' height='40' style='fill-color:blue'/>\
        </symbol></g></defs><use href='#s' fill='red' width='300' height='200'/>");
    assert!(is_blue(&pm, 20, 20), "fill-color on the instance element: {:?}", rgb(&pm, 20, 20));
}

/// SVG 2 §5.6.2 with web-animations-1: an animation sample on an instance
/// element counts as that element's own value for the animated property only
/// (its own sample, `Document::use_instance_samples`); once the animation ends the
/// sample is gone and the instance inherits from the `<use>` again.
#[test]
fn use_instance_follows_an_animated_property_until_the_animation_ends() {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let renderer_with_ahem = || {
        let mut fonts = webcanvas::fonts::new_font_system();
        let _ = fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf"));
        Renderer::from_font_system(fonts)
    };
    let mut renderer = renderer_with_ahem();
    let mut doc = renderer.load_html("<style>body{margin:0} svg{display:block} use{font-size:40px} g{font-size:120px}\
        @keyframes grow{to{font-size:200px}} text{animation:grow 1s steps(2,start)}</style>\
        <svg width='400' height='200'><use href='#t'/><g transform='translate(200,0)'>\
        <text id='t' x='10' y='150' font-family='Ahem'>X</text></g></svg>", 400.0);
    // The instance's ink width (dark pixels, x < 200) just above the baseline.
    let instance_width = |renderer: &mut Renderer, doc: &mut crate::Document| {
        let mut pm = Pixmap::new(400, 200).unwrap();
        renderer.render(doc, &mut pm, 1.0);
        (0..200).filter(|&x| { let (r, _, _, a) = rgb(&pm, x, 145); a > 128 && r < 128 }).count()
    };
    let start = doc.active_animations.first().map(|animation| animation.start_time).expect("the animation runs");
    doc.tick_animations(start + std::time::Duration::from_millis(100));
    let animated = instance_width(&mut renderer, &mut doc);
    assert!(animated > 60, "mid-animation the instance follows the animated font-size: {animated}px");
    doc.tick_animations(start + std::time::Duration::from_millis(1500));
    assert!(doc.use_instance_samples.is_empty(), "the ended animation's instance samples are gone");
    // A fresh renderer: `Renderer` keeps its display list across frames (the
    // browser view invalidates it when an animation ends).
    let ended = instance_width(&mut renderer_with_ahem(), &mut doc);
    assert!((38..=42).contains(&ended), "after the end the instance inherits the use's 40px again: {ended}px");
}

/// compositing-1 §5 `mix-blend-mode` on SVG elements (WPT css-images
/// `cross-fade-natural-size` reference): a `screen` rect blends with what is
/// below it; inside an `isolation: isolate` group it blends only with the
/// group's own (empty) backdrop, so it composites as `normal`.
#[test]
fn svg_mix_blend_mode_blends_within_its_isolated_group() {
    let paint = |body: &str| render_html(&format!("<style>body{{margin:0}} svg{{display:block}}</style>\
        <svg width='100' height='50'><rect width='100' height='50' fill='rgb(255,0,0)'/>{body}</svg>"), 100, 50);
    let blended = paint("<rect width='100' height='50' fill='blue' style='mix-blend-mode:screen'/>");
    let (r, g, b, _) = rgb(&blended, 50, 25);
    assert!(r > 245 && g < 10 && b > 245, "screen(red, blue) is magenta: {:?}", (r, g, b));
    let isolated = paint("<g style='isolation:isolate'><rect width='100' height='50' fill='blue' \
        style='mix-blend-mode:screen'/></g>");
    let (r, g, b, _) = rgb(&isolated, 50, 25);
    assert!(r < 10 && g < 10 && b > 245, "isolated: plain blue over the red: {:?}", (r, g, b));
    let presentation = paint("<rect width='100' height='50' fill='blue' mix-blend-mode='screen'/>");
    let (r, _, b, _) = rgb(&presentation, 50, 25);
    assert!(r < 10 && b > 245, "not a presentation attribute: {:?}", (r, b));
}

/// Frame cost of an animated symbol under 200 `<use>` instances (tick +
/// render, per frame). `--ignored --nocapture`; prints, asserts nothing.
#[test]
#[ignore]
fn probe_use_instance_animation_frame_cost() {
    for keyframes in ["font-size:16px; fill:red", "fill:red"] { use_instance_frame_cost(keyframes); }
    // The same 200 texts as plain elements (no `<use>`): the repaint itself.
    let mut texts = String::new();
    for index in 0..200 { texts.push_str(&format!("<text x='{}' y='{}'>X</text>", (index % 20) * 20, (index / 20) * 20 + 12)); }
    frame_cost("plain texts, fill:red", &format!("<style>body{{margin:0}} svg{{display:block}} text{{font-size:10px}} \
        @keyframes pulse{{to{{fill:red}}}} text{{animation:pulse 10s linear infinite}}</style>\
        <svg width='400' height='200'>{texts}</svg>"));
    use_instance_transition_frame_cost();
}

/// 200 `<use>` instances of one text whose `fill` transitions (10s linear):
/// per-instance endpoints, sampled per frame.
fn use_instance_transition_frame_cost() {
    let mut uses = String::new();
    for index in 0..200 { uses.push_str(&format!("<use href='#s' x='{}' y='{}'/>", (index % 20) * 20, (index / 20) * 20)); }
    let html = format!("<style>body{{margin:0}} svg{{display:block}} use{{font-size:10px}} \
        text{{transition:fill 10s linear}}</style>\
        <svg width='400' height='200'><defs><g id='s'><text id='t' y='12'>X</text></g></defs>{uses}</svg>");
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(&html, 400.0);
    let mut pm = Pixmap::new(400, 200).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let start = std::time::Instant::now();
    doc.sync_transitions(start);
    let id = doc.get_element_by_id("t").unwrap();
    doc.set_attribute(id, "style", "fill:red");
    doc.update_computed_style(renderer.layout_engine());
    doc.sync_transitions(start);
    assert!(doc.transition_states.contains_key(&id), "the transition runs");
    for frame in 0..5u64 { doc.tick_animations(start + std::time::Duration::from_millis(frame * 16)); renderer.render(&mut doc, &mut pm, 1.0); }
    let begin = std::time::Instant::now();
    let mut ticking = std::time::Duration::ZERO;
    const FRAMES: u64 = 30;
    for frame in 0..FRAMES {
        let tick = std::time::Instant::now();
        doc.tick_animations(start + std::time::Duration::from_millis(100 + frame * 16));
        ticking += tick.elapsed();
        renderer.render(&mut doc, &mut pm, 1.0);
    }
    eprintln!("USEFRAME [transition fill, {} instance groups] {:.2} ms/frame over {FRAMES} frames (tick {:.2} ms)",
        doc.use_instance_samples.len(),
        begin.elapsed().as_secs_f64() * 1000.0 / FRAMES as f64, ticking.as_secs_f64() * 1000.0 / FRAMES as f64);
}

fn frame_cost(label: &str, html: &str) {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(html, 400.0);
    let start = doc.active_animations.first().map(|animation| animation.start_time).expect("the animation runs");
    let mut pm = Pixmap::new(400, 200).unwrap();
    for frame in 0..5u64 { doc.tick_animations(start + std::time::Duration::from_millis(frame * 16)); renderer.render(&mut doc, &mut pm, 1.0); }
    let begin = std::time::Instant::now();
    const FRAMES: u64 = 30;
    for frame in 0..FRAMES {
        doc.tick_animations(start + std::time::Duration::from_millis(100 + frame * 16));
        renderer.render(&mut doc, &mut pm, 1.0);
    }
    eprintln!("USEFRAME [{label}] {:.2} ms/frame", begin.elapsed().as_secs_f64() * 1000.0 / FRAMES as f64);
}

fn use_instance_frame_cost(keyframes: &str) {
    let mut uses = String::new();
    for index in 0..200 { uses.push_str(&format!("<use href='#s' x='{}' y='{}'/>", (index % 20) * 20, (index / 20) * 20)); }
    let html = format!("<style>body{{margin:0}} svg{{display:block}} use{{font-size:10px}} \
        @keyframes pulse{{to{{{keyframes}}}}} text{{animation:pulse 10s linear infinite}}</style>\
        <svg width='400' height='200'><defs><g id='s'><text y='12'>X</text></g></defs>{uses}</svg>");
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(&html, 400.0);
    let start = doc.active_animations.first().map(|animation| animation.start_time).expect("the animation runs");
    let mut pm = Pixmap::new(400, 200).unwrap();
    for frame in 0..5u64 { doc.tick_animations(start + std::time::Duration::from_millis(frame * 16)); renderer.render(&mut doc, &mut pm, 1.0); }
    let begin = std::time::Instant::now();
    let mut ticking = std::time::Duration::ZERO;
    const FRAMES: u64 = 30;
    for frame in 0..FRAMES {
        let tick = std::time::Instant::now();
        doc.tick_animations(start + std::time::Duration::from_millis(100 + frame * 16));
        ticking += tick.elapsed();
        renderer.render(&mut doc, &mut pm, 1.0);
    }
    eprintln!("USEFRAME [{keyframes}] {:.2} ms/frame over {FRAMES} frames (tick {:.2} ms)",
        begin.elapsed().as_secs_f64() * 1000.0 / FRAMES as f64, ticking.as_secs_f64() * 1000.0 / FRAMES as f64);
}

/// SVG 2 §5.6.2 with css-animations-1: an instance runs its corresponding
/// element's animations against its own underlying style (WPT svg
/// `use-element-animations`). Neutral and relative keyframes and additive
/// composition all resolve against the instance's values: the `<use>` has
/// 40px, the referenced `<g>` 120px. Returns the instance's and the
/// element's Ahem ink widths at the first sample of `steps(2, start)`.
fn instance_and_element_font_px(keyframes: &str, extra: &str) -> (usize, usize) {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    let _ = fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf"));
    let mut renderer = Renderer::from_font_system(fonts);
    let mut doc = renderer.load_html(&format!("<style>body{{margin:0}} svg{{display:block}} use{{font-size:40px}} \
        g{{font-size:120px}} @keyframes k{{{keyframes}}} text{{animation:k 100s steps(2,start);{extra}}}</style>\
        <svg width='400' height='300'><use href='#t' y='-100'/><g transform='translate(200,0)'>\
        <text id='t' x='0' y='250' font-family='Ahem'>X</text></g></svg>"), 400.0);
    let start = doc.active_animations.first().map(|animation| animation.start_time).expect("the animation runs");
    doc.tick_animations(start + std::time::Duration::from_millis(10));
    let mut pm = Pixmap::new(400, 300).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let ink = |range: std::ops::Range<u32>, y: u32| range.filter(|&x| { let (r, _, _, a) = rgb(&pm, x, y); a > 128 && r < 128 }).count();
    (ink(0..200, 145), ink(200..400, 245))
}

#[test]
fn use_instance_samples_neutral_keyframes_against_its_own_font_size() {
    // 40 → 80 at half: 60; the element: 120 → 80 at half: 100.
    let (instance, element) = instance_and_element_font_px("0%{} 100%{font-size:80px}", "");
    assert!((58..=62).contains(&instance), "instance 60px: {instance}");
    assert!((98..=102).contains(&element), "element 100px: {element}");
}

#[test]
fn use_instance_samples_relative_keyframes_against_its_own_font_size() {
    // `1.5em` of the instance's parent (the `<use>`, 40px) is 60: 40 → 60
    // at half is 50; the element's parent is 120px: 120 → 180, 150.
    let (instance, element) = instance_and_element_font_px("to{font-size:1.5em}", "");
    assert!((48..=52).contains(&instance), "instance 50px: {instance}");
    assert!((148..=152).contains(&element), "element 150px: {element}");
}

#[test]
fn use_instance_samples_add_composition_onto_its_own_font_size() {
    // `add`: 40 → 40 + 20 at half is 50; the element 120 → 140, 130.
    let (instance, element) = instance_and_element_font_px("to{font-size:20px}", "animation-composition:add");
    assert!((48..=52).contains(&instance), "instance 50px: {instance}");
    assert!((128..=132).contains(&element), "element 130px: {element}");
}

/// Frame cost of 200 animated HTML elements and no `<use>` (tick + render),
/// and what the `<use>` index costs there: one walk per layout generation.
/// `--ignored --nocapture`; prints, asserts nothing.
#[test]
#[ignore]
fn probe_animation_frame_cost_without_use() {
    let mut divs = String::new();
    for index in 0..200 { divs.push_str(&format!("<div class=d>{index}</div>")); }
    let html = format!("<style>body{{margin:0}} .d{{display:inline-block;width:18px;height:18px}} \
        @keyframes pulse{{to{{opacity:.2; background-color:red}}}} .d{{animation:pulse 10s linear infinite}}</style>{divs}");
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(&html, 400.0);
    let start = doc.active_animations.first().map(|animation| animation.start_time).expect("the animation runs");
    let mut pm = Pixmap::new(400, 200).unwrap();
    for frame in 0..5u64 { doc.tick_animations(start + std::time::Duration::from_millis(frame * 16)); renderer.render(&mut doc, &mut pm, 1.0); }
    let begin = std::time::Instant::now();
    let mut ticking = std::time::Duration::ZERO;
    const FRAMES: u64 = 30;
    for frame in 0..FRAMES {
        let tick = std::time::Instant::now();
        doc.tick_animations(start + std::time::Duration::from_millis(100 + frame * 16));
        ticking += tick.elapsed();
        renderer.render(&mut doc, &mut pm, 1.0);
    }
    let index = std::time::Instant::now();
    for generation in 0..FRAMES { doc.use_instance_cache.refresh(&doc.root, u64::MAX - generation); }
    eprintln!("NOUSEFRAME {:.3} ms/frame (tick {:.3} ms); use index walk {:.3} ms per layout generation",
        begin.elapsed().as_secs_f64() * 1000.0 / FRAMES as f64, ticking.as_secs_f64() * 1000.0 / FRAMES as f64,
        index.elapsed().as_secs_f64() * 1000.0 / FRAMES as f64);
}

/// `<use>` elements that share a computed style share an instance only for
/// the same referenced element: two `<use>`s of the same class, one of the
/// outer `<g>` (instance parent chain outer → inner → text) and one of the
/// inner `<g>` directly, sample the text against different chains.
#[test]
fn use_instances_share_samples_only_along_the_same_instance_chain() {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    let _ = fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf"));
    let mut renderer = Renderer::from_font_system(fonts);
    // Outer use: the inner `<g>` declares 20px, so the text animates 20 → 80
    // (half: 50). Inner use: the inner `<g>` still declares 20px: same.
    // A third, of the text itself: 40 → 80 (half: 60).
    let mut doc = renderer.load_html("<style>body{margin:0} svg{display:block} .u{font-size:40px} \
        #inner{font-size:20px} @keyframes k{0%{} 100%{font-size:80px}} text{animation:k 100s steps(2,start)}</style>\
        <svg width='400' height='300'><defs><g id='outer'><g id='inner'><text id='t' y='60' font-family='Ahem'>X</text>\
        </g></g></defs><use class='u' href='#outer'/><use class='u' href='#inner' x='100'/><use class='u' href='#t' x='200'/></svg>", 400.0);
    let start = doc.active_animations.first().map(|animation| animation.start_time).expect("the animation runs");
    doc.tick_animations(start + std::time::Duration::from_millis(10));
    let mut pm = Pixmap::new(400, 300).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let ink = |range: std::ops::Range<u32>| range.filter(|&x| { let (r, _, _, a) = rgb(&pm, x, 55); a > 128 && r < 128 }).count();
    let (outer, inner, text) = (ink(0..100), ink(100..200), ink(200..300));
    assert!((48..=52).contains(&outer), "outer chain 50px: {outer}");
    assert!((48..=52).contains(&inner), "inner chain 50px: {inner}");
    assert!((58..=62).contains(&text), "the text's own instance 60px: {text}");
}

/// The first animation sample runs inside layout, before the node index
/// exists: the load frame already paints the instance's own sample (WPT svg
/// `use-element-animations` is captured on that frame).
#[test]
fn use_instance_samples_reach_the_load_frame() {
    let html = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("data/wpt/wpt/svg/styling/use-element-animations.html")).unwrap();
    let mut renderer = Renderer::new();
    let doc = renderer.load_html(&html, 800.0);
    let samples: Vec<_> = doc.use_instance_samples.values().flat_map(|samples| samples.iter().cloned()).collect();
    assert_eq!(samples.len(), 1, "one instance sample: {samples:?}");
    assert_eq!(samples[0].1, vec![("font-size".to_string(), "60px".to_string())]);
}

/// SVG 2 §5.10.1 object bounding boxes (`getBBox()`) in the element's own
/// user space, from the same state chain paint descends.
#[test]
fn element_object_bbox_is_fill_geometry_in_own_user_space() {
    let mut renderer = Renderer::new();
    let doc = renderer.load_html("<style>body{margin:0}</style><svg width=400 height=200>\
        <rect id=r x=10 y=20 width=30 height=40 stroke=black stroke-width=10/>\
        <g id=g transform='translate(100,0)'><rect x=10 y=10 width=20 height=30 transform='scale(2)'/>\
        <circle cx=100 cy=100 r=5/></g>\
        <text id=t x=10 y=150 font-size=20>Hello</text></svg>", 800.0);
    let bbox = |name: &str| {
        let id = doc.get_element_by_id(name).unwrap();
        crate::svg::paint::element_object_bbox(&doc, id).map(|rect| (rect.x(), rect.y(), rect.width(), rect.height()))
    };
    assert_eq!(bbox("r"), Some((10.0, 20.0, 30.0, 40.0)), "a rect: fill box, stroke left out");
    assert_eq!(bbox("g"), Some((20.0, 20.0, 85.0, 85.0)),
        "a group: its children in its user space (their transforms, not its own)");
    let (x, y, w, h) = bbox("t").expect("text bbox");
    assert!((x - 10.0).abs() < 0.5 && w > 20.0 && y < 150.0 && y + h > 150.0 && h > 15.0 && h < 30.0,
        "text: glyph cells around the baseline at x=10: {:?}", (x, y, w, h));
}

#[test]
fn svg_image_auto_bbox_uses_current_natural_size_in_a_zero_height_viewport() {
    use crate::html::DecodedImage;
    use std::sync::Arc;

    let mut renderer = Renderer::new();
    let base = "file:///svg-image-bbox.html";
    let mut doc = renderer.load_html_with_base(concat!(
        "<!doctype html><svg height='0'>",
        "<image id='intrinsic' x='7' y='9' width='128' height='128' style='width:auto;height:auto' ",
        "href='first.png'/><image id='explicit' width='20' height='30' href='first.png'/>",
        "<image id='one-auto' width='128' height='20' style='width:auto' href='first.png'/>",
        "</svg>"
    ), base, 100.0, 100.0);
    let intrinsic = doc.get_element_by_id("intrinsic").unwrap();
    let explicit = doc.get_element_by_id("explicit").unwrap();
    let one_auto = doc.get_element_by_id("one-auto").unwrap();
    let bbox = |doc: &crate::Document, id| {
        let bounds = crate::svg::paint::element_object_bbox(doc, id).expect("SVG image bbox");
        (bounds.x(), bounds.y(), bounds.width(), bounds.height())
    };
    let first = crate::images::resolve_url("first.png", base);
    doc.attach_svg_available_raster(intrinsic, &first,
        DecodedImage::Raster(Arc::new(vec![255; 64 * 32 * 4]), 64, 32), true);
    assert_eq!(bbox(&doc, intrinsic), (7.0, 9.0, 64.0, 32.0));
    assert_eq!(bbox(&doc, explicit), (0.0, 0.0, 20.0, 30.0));
    assert_eq!(bbox(&doc, one_auto), (0.0, 0.0, 40.0, 20.0));

    doc.set_attribute(intrinsic, "href", "second.svg");
    let replacement = crate::svg::parse_svg_document("<svg width='36' height='18'/>").unwrap();
    let second = crate::images::resolve_url("second.svg", base);
    doc.attach_svg_available_raster(intrinsic, &second,
        DecodedImage::SvgDocument(Arc::new(replacement), 36.0, 18.0), true);
    assert_eq!(bbox(&doc, intrinsic), (7.0, 9.0, 36.0, 18.0));
    assert_eq!(bbox(&doc, explicit), (0.0, 0.0, 20.0, 30.0));
}

/// The SVG painter reads DOM styles through `zoom::rezoomed(style, 1.0)`:
/// an unzoomed style (almost every page) comes back as the same `Arc`, no
/// allocation.
#[test]
fn unzoomed_style_reads_share_the_arc() {
    let style = std::sync::Arc::new(crate::types::ComputedStyle::default());
    assert!(std::sync::Arc::ptr_eq(&style, &crate::css::zoom::rezoomed(style.clone(), 1.0)));
}

/// svgwg #1002 (WPT svg `use-element-transitions.tentative`): a `<use>`
/// instance transitions between its own instance styles with the
/// element's timing: 40 → 80 at the half step is 60 while the element's
/// own 120 → 80 is 100.
#[test]
fn use_instances_transition_between_their_own_instance_styles() {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    let _ = fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf"));
    let mut renderer = Renderer::from_font_system(fonts);
    let mut doc = renderer.load_html("<style>body{margin:0} svg{display:block} use{font-size:40px} \
        g{font-size:120px} text{transition:font-size 100s steps(2,start)}</style>\
        <svg width='400' height='300'><use href='#t' y='-100'/><g transform='translate(200,0)'>\
        <text id='t' x='0' y='250' font-family='Ahem'>X</text></g></svg>", 400.0);
    let mut pm = Pixmap::new(400, 300).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let start = std::time::Instant::now();
    doc.sync_transitions(start);
    let id = doc.get_element_by_id("t").unwrap();
    doc.set_attribute(id, "style", "font-size:80px");
    doc.update_computed_style(renderer.layout_engine());
    doc.sync_transitions(start);
    assert!(doc.transition_states.contains_key(&id), "the element transitions");
    doc.tick_animations(start + std::time::Duration::from_millis(10));
    renderer.render(&mut doc, &mut pm, 1.0);
    let ink = |range: std::ops::Range<u32>, y: u32| range.filter(|&x| { let (r, _, _, a) = rgb(&pm, x, y); a > 128 && r < 128 }).count();
    let (instance, element) = (ink(0..200, 145), ink(200..400, 245));
    assert!((58..=62).contains(&instance), "instance 60px: {instance}");
    assert!((98..=102).contains(&element), "element 100px: {element}");
}

/// css-transitions-1 §3: a transition that replaces a running one starts from
/// its current value; a `<use>` instance does the same with its own current
/// sample, not its before-change instance value (svgwg #1002).
#[test]
fn retargeted_use_instance_transition_starts_from_its_current_sample() {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    let _ = fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf"));
    let mut renderer = Renderer::from_font_system(fonts);
    let mut doc = renderer.load_html("<style>body{margin:0} svg{display:block} use{font-size:40px} \
        g{font-size:120px} text{transition:font-size 100s linear}</style>\
        <svg width='400' height='300'><use href='#t' y='-100'/><g transform='translate(200,0)'>\
        <text id='t' x='0' y='250' font-family='Ahem'>X</text></g></svg>", 400.0);
    // Layout syncs transitions at the frame clock; pin it to the test's.
    let start = std::time::Instant::now();
    let clock = crate::frame::inset_animation_work_tests::Clock::at(start);
    let mut pm = Pixmap::new(400, 300).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    doc.sync_transitions(start);
    let id = doc.get_element_by_id("t").unwrap();
    // Instance 40 → 80, element 120 → 80.
    doc.set_attribute(id, "style", "font-size:80px");
    doc.update_computed_style(renderer.layout_engine());
    doc.sync_transitions(start);
    // Halfway: instance 60, element 100. Retarget both to 40.
    let half = start + std::time::Duration::from_secs(50);
    clock.set(half);
    doc.tick_animations(half);
    renderer.render(&mut doc, &mut pm, 1.0);
    let ink = |pm: &Pixmap, range: std::ops::Range<u32>, y: u32| range.filter(|&x| { let (r, _, _, a) = rgb(pm, x, y); a > 128 && r < 128 }).count();
    let (instance, element) = (ink(&pm, 0..200, 145), ink(&pm, 200..400, 245));
    assert!((98..=102).contains(&element) && (58..=62).contains(&instance), "halfway: {element} {instance}");
    doc.set_attribute(id, "style", "font-size:40px");
    doc.update_computed_style(renderer.layout_engine());
    doc.sync_transitions(half);
    let later = half + std::time::Duration::from_millis(1);
    clock.set(later);
    doc.tick_animations(later);
    renderer.render(&mut doc, &mut pm, 1.0);
    let (instance, element) = (ink(&pm, 0..200, 145), ink(&pm, 200..400, 245));
    assert!((98..=102).contains(&element), "element starts from its current 100px: {element}");
    assert!((58..=62).contains(&instance), "instance starts from its current 60px, not 80px: {instance}");
}

/// HTML §3.2.6.2: `:lang()` reads `xml:lang` in the XML namespace before
/// `lang` (WPT svg `xml-lang-attribute-dynamic`, set with `setAttributeNS`).
#[test]
fn lang_pseudo_class_matches_a_namespaced_xml_lang_set_by_script() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html("<style>body{margin:0} svg{display:block} rect:lang(ja){fill:lime}</style>\
        <svg width='100' height='100'><rect id='r' width='100' height='100'/></svg>", 100.0);
    let mut pm = Pixmap::new(100, 100).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    assert_eq!(rgb(&pm, 50, 50), (0, 0, 0, 255), "black before");
    let id = doc.get_element_by_id("r").unwrap();
    doc.set_attribute_ns(id, "http://www.w3.org/XML/1998/namespace", "xml:lang", "ja");
    assert!(doc.matches(id, ":lang(ja)"), "xml:lang in the XML namespace declares the language");
    doc.update_computed_style(renderer.layout_engine());
    renderer.render(&mut doc, &mut pm, 1.0);
    assert_eq!(rgb(&pm, 50, 50), (0, 255, 0, 255), "lime after");
    // An ancestor's namespaced xml:lang reaches a descendant's `:lang()`, and
    // a null-namespace `xml:lang` declares nothing (HTML §3.2.6.2).
    let mut doc = renderer.load_html("<style>body{margin:0} svg{display:block} rect:lang(ja){fill:lime}</style>\
        <svg width='100' height='100'><g id='g'><rect width='100' height='100'/></g></svg>\
        <p id='p' xml:lang='ja'>x</p>", 100.0);
    let p = doc.get_element_by_id("p").unwrap();
    assert!(!doc.matches(p, ":lang(ja)"), "a null-namespace xml:lang has no effect");
    let g = doc.get_element_by_id("g").unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    assert_eq!(rgb(&pm, 50, 50), (0, 0, 0, 255), "black before");
    doc.set_attribute_ns(g, "http://www.w3.org/XML/1998/namespace", "xml:lang", "ja");
    doc.update_computed_style(renderer.layout_engine());
    renderer.render(&mut doc, &mut pm, 1.0);
    assert_eq!(rgb(&pm, 50, 50), (0, 255, 0, 255), "descendant lime after");
}

/// SVG 2 §11.8.3: a `<textPath>` follows its referenced path through that
/// path's `transform` (WPT svg `text-path-transformed`).
#[test]
fn text_path_follows_the_referenced_path_transform() {
    let pm = render_html("<style>body{margin:0}</style><svg width='200' height='200'>\
        <defs><path id='p' d='M 0 50 H 200' transform='scale(2)'/></defs>\
        <text font-size='40'><textPath href='#p'>HHHH</textPath></text></svg>", 200, 200);
    let (_, y0, _, y1) = ink_box(&pm).expect("text on the path");
    // The baseline is the transformed y = 100, not y = 50.
    assert!(y0 > 62 && (95..=101).contains(&y1), "glyphs stand on y = 100: {y0}..{y1}");
}

/// css-ui-4 §3: `outline` on SVG graphics elements rings the object bounding
/// box in user space, with `outline-offset` (WPT svg `painting/svg-with-outline`).
#[test]
fn outline_rings_an_svg_shape_bounding_box() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html("<style>body{margin:0} svg{display:block}\
        .a{outline:2px solid blue} .b{outline:1px solid blue; outline-offset:2px}</style>\
        <svg width='100' height='100'><rect class='a' x='10' y='10' width='20' height='20' fill='lime'/>\
        <rect class='b' x='10' y='50' width='20' height='20' fill='lime' transform='translate(40,0)'/></svg>", 100.0);
    let mut pm = Pixmap::new(100, 100).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let blue = |x: u32, y: u32| rgb(&pm, x, y) == (0, 0, 255, 255);
    // 2px ring outside the box: x 8..10 and 30..32.
    assert!(blue(8, 20) && blue(9, 20) && blue(31, 20) && blue(20, 8), "ring around the first rect");
    assert!(!blue(7, 20) && !blue(10, 20), "only 2px wide");
    // 1px ring 2px out, through the element's transform: x 47..48, 72..73.
    assert!(blue(47, 60) && blue(72, 60) && blue(60, 47) && blue(60, 72), "offset ring follows the transform");
    assert!(!blue(48, 60) && !blue(49, 60), "the offset gap stays clear");
}

/// A `<g>`/`<a>` outline rings its children's union box; `outline: auto`
/// (a focused link's ring) takes the same painter.
#[test]
fn outline_rings_an_svg_container_union_including_auto() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html("<style>body{margin:0} svg{display:block}\
        g{outline:2px solid blue} a{outline:auto; outline-color:blue}</style>\
        <svg width='200' height='100'><g><rect x='10' y='10' width='20' height='20' fill='lime'/>\
        <rect x='50' y='40' width='20' height='20' fill='lime'/></g>\
        <a href='#x'><rect x='110' y='10' width='40' height='40' fill='lime'/></a></svg>", 200.0);
    let mut pm = Pixmap::new(200, 100).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let blue = |x: u32, y: u32| { let (r, g, b, a) = rgb(&pm, x, y); a > 128 && b > 128 && r < 100 && g < 100 };
    // The union is 10..70 × 10..60: the ring spans it, across the gap.
    assert!(blue(40, 8) && blue(71, 30) && blue(40, 61) && blue(8, 50), "ring around the group's union");
    assert!(!blue(40, 30), "nothing inside");
    // The auto ring hugs the link's box.
    assert!((106..110).any(|x| blue(x, 30)), "auto ring on the left of the link");
    assert!((150..154).any(|x| blue(x, 30)), "auto ring on the right of the link");
}

/// A 1px stroke on a `<rect>` keeps solid mitred corners, as Skia's
/// `drawRect` frame does (tiny-skia's hairline left them at 75% coverage).
#[test]
fn thin_rect_stroke_has_solid_corners() {
    let pm = render_html("<style>body{margin:0} svg{display:block}</style><svg width='40' height='40'>\
        <rect x='7.5' y='7.5' width='25' height='25' fill='none' stroke='blue'/></svg>", 60, 60);
    for (x, y) in [(7, 7), (32, 7), (7, 32), (32, 32), (20, 7), (7, 20)] {
        assert_eq!(rgb(&pm, x, y), (0, 0, 255, 255), "solid stroke at {x},{y}");
    }
    assert_eq!(rgb(&pm, 8, 8), (255, 255, 255, 255), "inside the frame stays clear");
    // A stroke wider than the rect covers its middle, as the stroker does;
    // a non-scaling stroke keeps its screen width under a scale.
    let pm = render_html("<style>body{margin:0} svg{display:block}</style><svg width='40' height='40'>\
        <rect x='15' y='15' width='10' height='10' fill='none' stroke='blue' stroke-width='20'/></svg>", 60, 60);
    for (x, y) in [(5, 5), (20, 20), (34, 34)] { assert_eq!(rgb(&pm, x, y), (0, 0, 255, 255), "covered at {x},{y}"); }
    assert_eq!(rgb(&pm, 36, 20), (255, 255, 255, 255), "nothing past the outer edge");
    let pm = render_html("<style>body{margin:0} svg{display:block}</style><svg width='40' height='40'><g transform='scale(4)'>\
        <rect x='2.125' y='2.125' width='5' height='5' fill='none' stroke='blue' stroke-width='1' \
        vector-effect='non-scaling-stroke'/></g></svg>", 60, 60);
    assert_eq!(rgb(&pm, 8, 15), (0, 0, 255, 255), "the 1px screen stroke on x = 8");
    assert_eq!(rgb(&pm, 6, 15), (255, 255, 255, 255), "not 4px wide");
    assert_eq!(rgb(&pm, 10, 15), (255, 255, 255, 255), "not 4px wide inside");
}

/// The referenced path's CSS `transform` (with its `transform-origin`)
/// counts as its `transform` attribute does (WPT `text-path-transformed-002`).
#[test]
fn text_path_follows_the_referenced_path_css_transform() {
    let pm = render_html("<style>body{margin:0} #p{transform:scale(2); transform-origin:0 0}</style>\
        <svg width='200' height='200'><defs><path id='p' d='M 0 50 H 200'/></defs>\
        <text font-size='40'><textPath href='#p'>HHHH</textPath></text></svg>", 200, 200);
    let (_, y0, _, y1) = ink_box(&pm).expect("text on the path");
    assert!(y0 > 62 && (95..=101).contains(&y1), "glyphs stand on y = 100: {y0}..{y1}");
}

/// css-pseudo-4 §3.2: `text::first-letter` paints the first letter of SVG
/// text, here inside a `<tspan>` after white space (WPT svg
/// `text/reftests/first-letter`).
#[test]
fn svg_text_first_letter_takes_its_pseudo_fill() {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    let _ = fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf"));
    let mut renderer = Renderer::from_font_system(fonts);
    let mut doc = renderer.load_html("<style>body{margin:0} svg{display:block}\
        text{font-family:Ahem; font-size:50px} text::first-letter{fill:lime}</style>\
        <svg width='300' height='100'><text x='0' y='60'>\n  <tspan>XXXX</tspan></text></svg>", 300.0);
    let mut pm = Pixmap::new(300, 100).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    assert_eq!(rgb(&pm, 25, 40), (0, 255, 0, 255), "the first X is lime");
    assert_eq!(rgb(&pm, 75, 40), (0, 0, 0, 255), "the second X keeps the text fill");
    assert_eq!(rgb(&pm, 175, 40), (0, 0, 0, 255), "the last X keeps the text fill");
}

#[test]
fn svg_first_letter_font_size_shapes_its_glyph_and_advances_the_suffix() {
    use crate::types::Rect;

    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf")).unwrap();
    let mut renderer = Renderer::from_font_system(fonts);
    let mut doc = renderer.load_html(r#"<style>
        body { margin: 0 } svg { display: block }
        text { font: 10px Ahem }
        text::first-letter { fill: lime; font-size: 200% }
        </style><svg width="160" height="90">
        <text id="flow" x="20" y="32">AB</text>
        <text id="positioned" x="20 55" y="65">AB</text>
        </svg>"#, 160.0);
    let mut pm = Pixmap::new(160, 90).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let id = |name| doc.get_element_by_id(name).unwrap();
    assert_eq!(doc.svg_get_bbox(id("flow")), Rect::new(20.0, 16.0, 30.0, 20.0));
    assert_eq!(doc.svg_get_bbox(id("positioned")), Rect::new(20.0, 49.0, 45.0, 20.0));
    assert_eq!(rgb(&pm, 34, 20), (0, 255, 0, 255), "20px first-letter ink");
    assert_eq!(rgb(&pm, 45, 27), (0, 0, 0, 255), "10px suffix follows the enlarged glyph");
    assert_eq!(rgb(&pm, 45, 57), (255, 255, 255, 255), "positioned suffix keeps x=55");
    assert_eq!(rgb(&pm, 60, 60), (0, 0, 0, 255), "positioned suffix keeps its own size");
}

#[test]
fn wrapped_svg_first_letter_keeps_its_inline_layout_run() {
    let ahem = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt/fonts/Ahem.ttf");
    let mut fonts = webcanvas::fonts::new_font_system();
    fonts.db_mut().load_font_file(ahem).unwrap();
    let mut renderer = Renderer::from_font_system(fonts);
    let fixture = |letter_rule, text| format!(r#"<style>
        body {{ margin: 0 }} svg {{ display: block }}
        text {{ font: 10px/1 Ahem; inline-size: 39px }}
        {letter_rule}
        </style><svg id="root" width="160" height="90">
        <text id="text" x="20" y="32">{text}</text>
        </svg>"#);
    let mut doc = renderer.load_html(&fixture("text::first-letter { fill:lime; font-size: 200% }", "A B C"), 160.0);
    let mut reference = renderer.load_html(&fixture("tspan { fill:lime; font-size:20px }", "<tspan>A</tspan> B C"), 160.0);
    let mut actual = Pixmap::new(160, 90).unwrap();
    let mut expected = Pixmap::new(160, 90).unwrap();
    renderer.render(&mut doc, &mut actual, 1.0);
    renderer.render(&mut reference, &mut expected, 1.0);
    let root = doc.find_webcore(doc.get_element_by_id("root").unwrap()).unwrap();
    let owner = doc.get_element_by_id("text").unwrap();
    let lines = &root.svg_document.as_deref().unwrap().text_lines[&owner].lines;
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].first_letter_segment, Some(0));
    assert_eq!(lines[0].segments, [(owner, String::from("A"))]);
    assert_eq!(lines[1].first_letter_segment, None);
    assert_eq!(lines[1].segments, [(owner, String::from("B C"))]);
    let reference_text = reference.get_element_by_id("text").unwrap();
    assert_eq!(doc.svg_get_bbox(owner), reference.svg_get_bbox(reference_text));
    assert_eq!(rgb(&actual, 34, 20), (0, 255, 0, 255));
    assert!(actual.data() == expected.data(), "wrapped first letter and suffix match explicit tspan paint");
}

#[test]
fn svg_nested_anchor_uses_the_sized_first_letter_advance() {
    use crate::types::Rect;

    let ahem = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt/fonts/Ahem.ttf");
    let mut fonts = webcanvas::fonts::new_font_system();
    fonts.db_mut().load_font_file(ahem).unwrap();
    let mut renderer = Renderer::from_font_system(fonts);
    let mut doc = renderer.load_html(r#"<style>
        body { margin: 0 } svg { display: block }
        text { font: 10px Ahem } text::first-letter { fill: lime; font-size:20px }
        </style><svg width="160" height="90">
        <text id="center" x="65" y="32" text-anchor="middle"><tspan>AB</tspan></text>
        <text id="end" x="65" y="65" text-anchor="end"><tspan>AB</tspan></text>
        </svg>"#, 160.0);
    let mut pixmap = Pixmap::new(160, 90).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    let bbox = |id| doc.svg_get_bbox(doc.get_element_by_id(id).unwrap());
    assert_eq!(bbox("center"), Rect::new(50.0, 16.0, 30.0, 20.0));
    assert_eq!(bbox("end"), Rect::new(35.0, 49.0, 30.0, 20.0));
    assert_eq!(rgb(&pixmap, 51, 20), (0, 255, 0, 255));
    assert_eq!(rgb(&pixmap, 72, 27), (0, 0, 0, 255));
    assert_eq!(rgb(&pixmap, 36, 53), (0, 255, 0, 255));
    assert_eq!(rgb(&pixmap, 58, 60), (0, 0, 0, 255));
    assert_eq!(rgb(&pixmap, 65, 60), (255, 255, 255, 255));
}

#[test]
fn svg_text_path_applies_first_letter_size_to_glyphs_and_advance() {
    let ahem = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt/fonts/Ahem.ttf");
    let mut fonts = webcanvas::fonts::new_font_system();
    fonts.db_mut().load_font_file(ahem).unwrap();
    let mut renderer = Renderer::from_font_system(fonts);
    let fixture = |letter_rule, content| format!(r##"<style>
        body {{ margin: 0 }} svg {{ display: block }}
        text {{ font: 10px Ahem }} {letter_rule}
        </style><svg width="160" height="100"><defs>
        <path id="flat" d="M20 32H140"/><path id="curved" d="M20 74Q80 58 140 76"/>
        </defs><text id="straight"><textPath href="#flat">{content}</textPath></text>
        <text id="ending" text-anchor="end"><textPath href="#curved" startOffset="50%">{content}</textPath></text>
        </svg>"##);
    let mut doc = renderer.load_html(&fixture("text::first-letter { fill:lime; font-size:200% }", "AB"), 160.0);
    let mut reference = renderer.load_html(&fixture("tspan { fill:lime; font-size:20px }", "<tspan>A</tspan>B"), 160.0);
    let mut actual = Pixmap::new(160, 100).unwrap();
    let mut expected = Pixmap::new(160, 100).unwrap();
    renderer.render(&mut doc, &mut actual, 1.0);
    renderer.render(&mut reference, &mut expected, 1.0);
    for name in ["straight", "ending"] {
        let owner = doc.get_element_by_id(name).unwrap();
        let reference_owner = reference.get_element_by_id(name).unwrap();
        assert_eq!(doc.svg_get_bbox(owner), reference.svg_get_bbox(reference_owner), "{name}");
    }
    assert_eq!(rgb(&actual, 34, 20), (0, 255, 0, 255), "first glyph has a 20px cell");
    assert_eq!(rgb(&actual, 45, 27), (0, 0, 0, 255), "ordinary suffix follows the first glyph");
    assert!(actual.data() == expected.data(), "first-letter metrics match explicit span on both paths");
}

#[test]
fn svg_bidi_first_letter_sizes_the_logical_glyph_before_anchoring() {
    let ahem = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt/fonts/Ahem.ttf");
    let mut fonts = webcanvas::fonts::new_font_system();
    fonts.db_mut().load_font_file(ahem).unwrap();
    let mut renderer = Renderer::from_font_system(fonts);
    let fixture = |letter_rules, start, middle| format!(r#"<style>
        body {{ margin: 0 }} svg {{ display: block }}
        text {{ font: 10px Ahem; direction: rtl; unicode-bidi: bidi-override }}
        {letter_rules}
        </style><svg width="160" height="90">
        <text id="start" x="110" y="32">{start}</text>
        <text id="middle" x="110" y="65" text-anchor="middle">{middle}</text>
        </svg>"#);
    let mut doc = renderer.load_html(&fixture("text::first-letter { fill: lime; font-size: 20px }",
        "AB<tspan>CD</tspan>", "<tspan>AB</tspan>CD"), 160.0);
    let mut reference = renderer.load_html(&fixture(
        "text { pointer-events: bounding-box } .letter { fill: lime; font-size: 20px }",
        "<tspan class='letter'>A</tspan>B<tspan>CD</tspan>",
        "<tspan><tspan class='letter'>A</tspan>B</tspan>CD"), 160.0);
    let mut pixmap = Pixmap::new(160, 90).unwrap();
    let mut expected = Pixmap::new(160, 90).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    renderer.render(&mut reference, &mut expected, 1.0);
    for (name, x) in [("start", 60.0), ("middle", 85.0)] {
        let bbox = doc.svg_get_bbox(doc.get_element_by_id(name).unwrap());
        let expected_bbox = reference.svg_get_bbox(reference.get_element_by_id(name).unwrap());
        assert_eq!(bbox, expected_bbox, "{name}");
        assert_eq!((bbox.x, bbox.w, bbox.h), (x, 50.0, 20.0), "{name}");
    }
    assert_eq!(rgb(&pixmap, 100, 20), (0, 255, 0, 255), "logical A is the rightmost glyph");
    assert_eq!(rgb(&pixmap, 84, 27), (0, 0, 0, 255), "logical B retains the ordinary font");
    assert_eq!(rgb(&pixmap, 121, 54), (0, 255, 0, 255), "middle anchoring counts A's enlarged advance");
    assert_eq!(rgb(&pixmap, 112, 60), (0, 0, 0, 255), "visual neighbor is before A");
    assert!(pixmap.data() == expected.data(), "RTL first-letter paint matches the explicit span");
}

#[test]
fn svg_single_bidi_run_keeps_first_letter_logical_in_both_directions() {
    let ahem = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt/fonts/Ahem.ttf");
    let mut fonts = webcanvas::fonts::new_font_system();
    fonts.db_mut().load_font_file(ahem).unwrap();
    let mut renderer = Renderer::from_font_system(fonts);
    let fixture = |letter_rules, content| format!(r#"<style>
        body {{ margin: 0 }} svg {{ display: block }}
        text {{ font: 10px Ahem; direction: rtl }} .override {{ unicode-bidi: bidi-override }}
        {letter_rules} </style><svg width="160" height="90">
        <text id="rtl" class="override" x="110" y="32">{content}</text>
        <text id="ltr" x="110" y="65">{content}</text>
        </svg>"#);
    let mut doc = renderer.load_html(&fixture("text::first-letter { fill: lime; font-size: 20px }", "AB"), 160.0);
    let mut reference = renderer.load_html(&fixture(
        "text { pointer-events: bounding-box } .letter { fill: lime; font-size: 20px }",
        "<tspan class='letter'>A</tspan>B"), 160.0);
    let mut pixmap = Pixmap::new(160, 90).unwrap();
    let mut expected = Pixmap::new(160, 90).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    renderer.render(&mut reference, &mut expected, 1.0);
    for name in ["rtl", "ltr"] {
        let bbox = doc.svg_get_bbox(doc.get_element_by_id(name).unwrap());
        let expected_bbox = reference.svg_get_bbox(reference.get_element_by_id(name).unwrap());
        assert_eq!(bbox, expected_bbox, "{name}");
        assert_eq!((bbox.x, bbox.w, bbox.h), (80.0, 30.0, 20.0), "{name}");
    }
    assert_eq!(rgb(&pixmap, 100, 20), (0, 255, 0, 255), "RTL override places A on the right");
    assert_eq!(rgb(&pixmap, 84, 27), (0, 0, 0, 255), "B keeps its ordinary font and moves left");
    assert_eq!(rgb(&pixmap, 84, 54), (0, 255, 0, 255), "strong LTR places A on the left");
    assert_eq!(rgb(&pixmap, 105, 60), (0, 0, 0, 255), "B follows A on the right");
    assert!(pixmap.data() == expected.data(), "single directional text matches the explicit span");
}

#[test]
fn svg_first_letter_font_family_matches_an_explicit_span() {
    let ahem = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt/fonts/Ahem.ttf");
    let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
    fonts.db_mut().load_font_file(ahem).unwrap();
    let mut renderer = Renderer::from_font_system(fonts);
    let fixture = |letter_rules, content| format!(r#"<style>
        body {{ margin: 0 }} svg {{ display: block }} text {{ font: 20px 'Rune Cache Fixture' }}
        {letter_rules} </style><svg width="160" height="90">
        <text id="start" x="20" y="32">{content}</text>
        <text id="middle" x="80" y="65" text-anchor="middle">{content}</text>
        </svg>"#);
    let mut doc = renderer.load_html(&fixture("text::first-letter { fill: lime; font-family: Ahem }", "AB"), 160.0);
    let mut reference = renderer.load_html(&fixture(
        "text { pointer-events: bounding-box } tspan { fill: lime; font-family: Ahem }", "<tspan>A</tspan>B"), 160.0);
    let mut actual = Pixmap::new(160, 90).unwrap();
    let mut expected = Pixmap::new(160, 90).unwrap();
    renderer.render(&mut doc, &mut actual, 1.0);
    renderer.render(&mut reference, &mut expected, 1.0);
    for name in ["start", "middle"] {
        let bbox = doc.svg_get_bbox(doc.get_element_by_id(name).unwrap());
        let reference_bbox = reference.svg_get_bbox(reference.get_element_by_id(name).unwrap());
        assert_eq!(bbox, reference_bbox, "{name}");
    }
    assert_eq!(rgb(&actual, 38, 20), (0, 255, 0, 255), "the first glyph uses the square Ahem face");
    assert!(actual.data() == expected.data(), "the first font and ordinary suffix match an explicit span");
}

#[test]
fn wrapped_svg_first_letter_font_family_matches_its_layout_run() {
    let ahem = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt/fonts/Ahem.ttf");
    let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
    fonts.db_mut().load_font_file(ahem).unwrap();
    let mut renderer = Renderer::from_font_system(fonts);
    let fixture = |letter_rules, content| format!(r#"<style>
        body {{ margin: 0 }} svg {{ display: block }}
        text {{ font: 20px/1 'Rune Cache Fixture'; inline-size: 35px }}
        {letter_rules} </style><svg id="root" width="160" height="110">
        <text id="text" x="20" y="36">{content}</text>
        </svg>"#);
    let mut doc = renderer.load_html(&fixture("text::first-letter { font-family: Ahem; fill: lime }", "A B C"), 160.0);
    let mut reference = renderer.load_html(&fixture("tspan { font-family: Ahem; fill: lime }", "<tspan>A</tspan> B C"), 160.0);
    let mut actual = Pixmap::new(160, 110).unwrap();
    let mut expected = Pixmap::new(160, 110).unwrap();
    renderer.render(&mut doc, &mut actual, 1.0);
    renderer.render(&mut reference, &mut expected, 1.0);
    let lines = |doc: &crate::Document| {
        let root = doc.find_webcore(doc.get_element_by_id("root").unwrap()).unwrap();
        let owner = doc.get_element_by_id("text").unwrap();
        root.svg_document.as_deref().unwrap().text_lines[&owner].lines.clone()
    };
    let actual_lines = lines(&doc);
    let expected_lines = lines(&reference);
    let line_text = |line: &crate::svg::tree::SvgTextLine| {
        line.segments.iter().map(|(_, text)| text.as_str()).collect::<String>()
    };
    assert_eq!(actual_lines.len(), 2);
    assert_eq!(actual_lines[0].first_letter_segment, Some(0));
    assert_eq!(actual_lines.iter().map(line_text).collect::<Vec<_>>(), ["A", "B C"]);
    assert_eq!(actual_lines.iter().map(line_text).collect::<Vec<_>>(),
        expected_lines.iter().map(line_text).collect::<Vec<_>>());
    let bbox = |doc: &crate::Document| doc.svg_get_bbox(doc.get_element_by_id("text").unwrap());
    assert_eq!(bbox(&doc), bbox(&reference));
    assert!(actual.data() == expected.data(), "wrapped letter keeps its measured font face");
}

#[test]
fn svg_text_path_first_letter_family_matches_an_explicit_span() {
    let ahem = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt/fonts/Ahem.ttf");
    let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
    fonts.db_mut().load_font_file(ahem).unwrap();
    let mut renderer = Renderer::from_font_system(fonts);
    let fixture = |letter_rules, content| format!(r##"<style>
        body {{ margin: 0 }} svg {{ display: block }} text {{ font: 20px 'Rune Cache Fixture' }}
        {letter_rules} </style><svg width="160" height="110"><defs>
        <path id="flat" d="M20 33H145"/><path id="curved" d="M20 78Q80 62 145 81"/>
        </defs><text id="flat-text"><textPath href="#flat">{content}</textPath></text>
        <text id="curved-text" text-anchor="end"><textPath href="#curved" startOffset="65%">{content}</textPath></text>
        </svg>"##);
    let mut doc = renderer.load_html(&fixture("text::first-letter { font-family: Ahem; fill: lime }", "AB"), 160.0);
    let mut reference = renderer.load_html(&fixture("tspan { font-family: Ahem; fill: lime }", "<tspan>A</tspan>B"), 160.0);
    let mut actual = Pixmap::new(160, 110).unwrap();
    let mut expected = Pixmap::new(160, 110).unwrap();
    renderer.render(&mut doc, &mut actual, 1.0);
    renderer.render(&mut reference, &mut expected, 1.0);
    for id in ["flat-text", "curved-text"] {
        assert_eq!(doc.svg_get_bbox(doc.get_element_by_id(id).unwrap()),
            reference.svg_get_bbox(reference.get_element_by_id(id).unwrap()), "{id}");
    }
    assert_eq!(rgb(&actual, 38, 20), (0, 255, 0, 255));
    assert!(actual.data() == expected.data(), "both paths use the same face, advances and anchors as spans");
}

/// css-pseudo-4 §3.2 on runs painted a character at a time or as bidi
/// pieces: an `x` list, a `textPath` and a right-to-left override chunk
/// across a `<tspan>` all paint their logical first letter with the
/// `::first-letter` fill (the override puts it at the right end).
#[test]
fn svg_first_letter_reaches_positioned_text_path_and_bidi_runs() {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    let _ = fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf"));
    let mut renderer = Renderer::from_font_system(fonts);
    let mut doc = renderer.load_html("<style>body{margin:0} svg{display:block}\
        text{font-family:Ahem; font-size:50px} text::first-letter{fill:lime}</style>\
        <svg width='300' height='300'><path id='p' d='M0,160 H300' fill='none'/>\
        <text x='0 50 100 150' y='60'>XXXX</text>\
        <text><textPath href='#p'>XXXX</textPath></text>\
        <text x='200' y='260' direction='rtl' unicode-bidi='bidi-override'>XX<tspan>XX</tspan></text></svg>", 300.0);
    let mut pm = Pixmap::new(300, 300).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    assert_eq!(rgb(&pm, 25, 40), (0, 255, 0, 255), "the x list's first X is lime");
    assert_eq!(rgb(&pm, 75, 40), (0, 0, 0, 255), "the x list's second X keeps the text fill");
    assert_eq!(rgb(&pm, 25, 140), (0, 255, 0, 255), "the textPath's first X is lime");
    assert_eq!(rgb(&pm, 75, 140), (0, 0, 0, 255), "the textPath's second X keeps the text fill");
    assert_eq!(rgb(&pm, 175, 240), (0, 255, 0, 255), "the override's logical first X is at the right end");
    assert_eq!(rgb(&pm, 25, 240), (0, 0, 0, 255), "the override's last X keeps the text fill");
    assert_eq!(rgb(&pm, 125, 240), (0, 0, 0, 255), "the override's second X keeps the text fill");
}

/// SVG 2 §11.7.2: vertical `<text>` runs down the page from (x, y), centred
/// on x, and `textLength` stretches it along y (WPT `lengthAdjust-vertical`).
#[test]
fn vertical_svg_text_runs_down_from_its_start_centred_on_x() {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    let _ = fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf"));
    let mut renderer = Renderer::from_font_system(fonts);
    let mut doc = renderer.load_html("<style>body{margin:0} svg{display:block} text{font:25px/1 Ahem}</style>\
        <svg width='100' height='100'><text x='50' y='10' textLength='80' \
        lengthAdjust='spacingAndGlyphs' style='writing-mode:vertical-lr'>XX</text></svg>", 100.0);
    let mut pm = Pixmap::new(100, 100).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let (x0, y0, x1, y1) = ink_box(&pm).expect("vertical text");
    assert!((37..=38).contains(&x0) && (61..=62).contains(&x1), "25px wide around x = 50: {x0}..{x1}");
    assert!((10..=11).contains(&y0) && (88..=89).contains(&y1), "80px down from y = 10: {y0}..{y1}");
}

/// SVG 2 §11.7.2: a vertical `<text>`'s object bounding box (`getBBox()`)
/// and client rect are turned with its line: 2 Ahem cells of 25px run
/// down from (50, 10), 25px wide around x = 50.
#[test]
fn vertical_svg_text_bbox_turns_with_its_line() {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    let _ = fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf"));
    let mut renderer = Renderer::from_font_system(fonts);
    let doc = renderer.load_html("<style>body{margin:0} svg{display:block} text{font:25px/1 Ahem}</style>\
        <svg width='100' height='100'><text id='t' x='50' y='10' writing-mode='tb'>XX</text></svg>", 100.0);
    let id = doc.get_element_by_id("t").unwrap();
    let bbox = crate::svg::paint::element_object_bbox(&doc, id).expect("text bbox");
    let near = |a: f32, b: f32| (a - b).abs() < 0.6;
    assert!(near(bbox.x(), 37.5) && near(bbox.y(), 10.0) && near(bbox.width(), 25.0) && near(bbox.height(), 50.0),
        "turned glyph cells: {bbox:?}");
    let client = doc.get_bounding_client_rect(id).expect("client rect");
    assert!(near(client.x, 37.5) && near(client.y, 10.0) && near(client.w, 25.0) && near(client.h, 50.0),
        "client rect: {client:?}");
}

/// css-writing-modes-4 §5.1 in vertical SVG text: with `text-orientation:
/// mixed` an East Asian character stands upright (U+4E00's one stroke stays
/// horizontal); `sideways` sets it turned with the line (the stroke runs
/// down the page).
#[test]
fn vertical_svg_text_stands_east_asian_characters_upright() {
    let mut renderer = Renderer::new();
    let ink = |renderer: &mut Renderer, orientation: &str| {
        let mut doc = renderer.load_html(&format!("<style>body{{margin:0}} svg{{display:block}}</style>\
            <svg width='100' height='100'><text x='50' y='20' font-size='40' writing-mode='tb' \
            style='text-orientation:{orientation}'>一</text></svg>"), 100.0);
        let mut pm = Pixmap::new(100, 100).unwrap();
        renderer.render(&mut doc, &mut pm, 1.0);
        ink_box(&pm)
    };
    let Some((x0, y0, x1, y1)) = ink(&mut renderer, "mixed") else { return }; // no CJK font
    assert!(x1 - x0 > 2 * (y1 - y0), "upright: a wide horizontal stroke: {:?}", (x0, y0, x1, y1));
    let (x0, y0, x1, y1) = ink(&mut renderer, "sideways").expect("sideways glyph");
    assert!(y1 - y0 > 2 * (x1 - x0), "sideways: the stroke runs down: {:?}", (x0, y0, x1, y1));
}

/// compositing-1 §3.2 with css-masking-1: a group with only a `clip-path`
/// (or only a `mask`) is an isolated group, so a `multiply` child blends
/// with the group's own transparent backdrop, not the red rect behind it.
#[test]
fn svg_group_with_clip_path_or_mask_isolates_its_blended_child() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html("<style>body{margin:0} svg{display:block}</style>\
        <svg width='200' height='100'><defs><clipPath id='c'><rect width='200' height='100'/></clipPath>\
        <mask id='m'><rect width='200' height='100' fill='white'/></mask></defs>\
        <rect width='200' height='100' fill='red'/>\
        <g clip-path='url(#c)'><rect width='100' height='100' fill='lime' style='mix-blend-mode:multiply'/></g>\
        <g mask='url(#m)'><rect x='100' width='100' height='100' fill='lime' style='mix-blend-mode:multiply'/></g>\
        </svg>", 200.0);
    let mut pm = Pixmap::new(200, 100).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    assert_eq!(rgb(&pm, 50, 50), (0, 255, 0, 255), "clip-path group: lime, not lime × red");
    assert_eq!(rgb(&pm, 150, 50), (0, 255, 0, 255), "mask group: lime, not lime × red");
}

/// SVG 2 §8.10: an `overflow: visible` inline svg's raster grows to its
/// stroke bounding box, which holds the miter joins: the 20px stroke's
/// `stroke-miterlimit: 1000` mitre at (-20,-20) reaches (-30,-58), so user
/// (-24,-38), past half the width, paints (WPT css-borders
/// `border-shape-polygon-miter-limit-ref`).
#[test]
fn overflowing_svg_raster_holds_the_stroke_miter_joins() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html("<style>body{margin:0}</style>\
        <svg width='66' height='150' viewBox='0 0 66 150' style='display:block; margin:80px; overflow:visible'>\
        <polygon points='-20,-20 86,170 86,-20 -20,170' fill='none' stroke='lime' stroke-width='20' \
        stroke-miterlimit='1000'/></svg>", 300.0);
    let mut pm = Pixmap::new(300, 320).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    assert_eq!(rgb(&pm, 80 - 24, 80 - 38), (0, 255, 0, 255), "the mitre past half the stroke width paints");
}

/// SVG text edges (`dominant-baseline: text-after-edge`) read the face's
/// descent as a depth below the baseline even when the font stores its
/// descender positive (`fonts::em_line_metrics`; Ahem patched to hhea
/// descender +200, as fonts r7's fixture).
#[test]
fn svg_text_after_edge_reads_a_positive_descender_as_a_depth() {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let Ok(mut font) = std::fs::read(wpt.join("fonts/Ahem.ttf")) else { return };
    let be16 = |data: &[u8], at: usize| u16::from_be_bytes([data[at], data[at + 1]]) as usize;
    let be32 = |data: &[u8], at: usize| u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]) as usize;
    for table in 0..be16(&font, 4) {
        let record = 12 + 16 * table;
        let offset = be32(&font, record + 8);
        if &font[record..record + 4] == b"hhea" {
            font[offset + 6..offset + 8].copy_from_slice(&200i16.to_be_bytes());
        }
    }
    let mut fonts = webcanvas::fonts::new_font_system();
    fonts.db_mut().load_font_data(font);
    let mut renderer = Renderer::from_font_system(fonts);
    let mut doc = renderer.load_html("<style>body{margin:0} svg{display:block}</style>\
        <svg width='200' height='200'><text x='10' y='150' font-family='Ahem' font-size='100' \
        dominant-baseline='text-after-edge'>X</text></svg>", 200.0);
    let mut pm = Pixmap::new(200, 200).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let (_, y0, _, y1) = ink_box(&pm).expect("glyph");
    assert!((49..=51).contains(&y0) && (148..=150).contains(&y1), "the descent edge on y = 150: {y0}..{y1}");
}

/// `writing-mode` turns SVG text whether it is inherited from the HTML
/// around the `<svg>` or given as the `<text>`'s presentation attribute
/// (SVG 1.1 `tb`); Chrome 157 turns both (`agent-tools/svgr4/chrome/vin.html`).
#[test]
fn vertical_svg_text_from_an_html_ancestor_or_the_attribute() {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    let _ = fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf"));
    let mut renderer = Renderer::from_font_system(fonts);
    for html in ["<div style='writing-mode:vertical-rl;width:200px;height:200px'><svg width='200' height='200'>\
            <text x='50' y='20' font-family='Ahem' font-size='20'>ABC</text></svg></div>",
        "<svg width='200' height='200'><text x='50' y='20' font-family='Ahem' font-size='20' writing-mode='tb'>ABC</text></svg>"]
    {
        let mut doc = renderer.load_html(&format!("<style>body{{margin:0}} svg{{display:block}}</style>{html}"), 200.0);
        let mut pm = Pixmap::new(200, 200).unwrap();
        renderer.render(&mut doc, &mut pm, 1.0);
        let (x0, y0, x1, y1) = ink_box(&pm).expect("text");
        assert!((39..=41).contains(&x0) && (58..=60).contains(&x1) && (19..=21).contains(&y0) && (78..=80).contains(&y1),
            "down from (50, 20): {x0},{y0}..{x1},{y1} in {html}");
    }
}

/// In an XML tree (the probe's XHTML mode) `xml:lang` is in the XML
/// namespace, so it declares the language (Namespaces in XML §3;
/// CSS2 `text-transform-bicameral-005`).
#[test]
fn xml_tree_binds_the_xml_prefix_for_lang() {
    let _xml = crate::html::XmlTreeScope::enter();
    let doc = crate::parse_html("<html><body><p id='p' xml:lang='tr'>x</p></body></html>");
    let p = doc.get_element_by_id("p").unwrap();
    assert!(doc.matches(p, ":lang(tr)"), "xml:lang declares the language in XML");
    assert_eq!(doc.get_attribute(p, "xml:lang").as_deref(), Some("tr"), "getAttribute by qualified name");
}

/// An SVG element's `mask` layers with `mask-composite` and `mask-mode`
/// unset (stored as "") composite with their initial values, `add` and
/// `match-source`, under the same reader rule as HTML (css-masking-1 §7.4):
/// two half masks union to cover both halves.
#[test]
fn svg_mask_layers_with_unset_composite_add_up() {
    let pm = render_html("<style>body{margin:0} svg{display:block}</style>\
        <svg width='40' height='20'><defs>\
        <mask id='l'><rect width='20' height='20' fill='white'/></mask>\
        <mask id='r'><rect x='20' width='20' height='20' fill='white'/></mask></defs>\
        <rect width='40' height='20' fill='rgb(0,128,0)' style='mask:url(#l), url(#r)'/></svg>", 60, 40);
    assert!(is_green(&pm, 5, 10), "left layer {:?}", rgb(&pm, 5, 10));
    assert!(is_green(&pm, 35, 10), "right layer adds to the left {:?} {:?}", rgb(&pm, 35, 10), rgb(&pm, 25, 10));
}
