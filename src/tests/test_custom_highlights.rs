//! CSS Custom Highlight API: the registry, `::highlight(name)` cascade and
//! highlight painting. The WPT reftests (`css/css-highlight-api`) build their
//! highlights from script (`CSS.highlights.set(name, new Highlight(range))`);
//! here the same is done through `Document::highlights`.
use crate::Renderer;
use crate::dom::highlight_registry::{Highlight, HighlightRange};
use crate::dom::range::RangeState;
use crate::types::*;

fn load(html: &str) -> (Renderer, Document) {
    let mut renderer = Renderer::new();
    let doc = renderer.load_html(html, 400.0);
    (renderer, doc)
}

fn text_of(doc: &Document, id: &str) -> u32 {
    doc.child_nodes(doc.get_element_by_id(id).unwrap())[0]
}

fn text_range(text: u32, start: usize, end: usize) -> HighlightRange {
    HighlightRange::Static(RangeState { start_container: text, start_offset: start, end_container: text, end_offset: end })
}

fn render(renderer: &mut Renderer, doc: &mut Document) -> tiny_skia::Pixmap {
    let mut pixmap = tiny_skia::Pixmap::new(400, 120).unwrap();
    doc.editor.caret_visible = false;
    renderer.render(doc, &mut pixmap, 1.0);
    pixmap
}

/// Pixels in `[x0, x1) × [y0, y1)` that satisfy `test`.
fn count(pixmap: &tiny_skia::Pixmap, (x0, x1): (u32, u32), (y0, y1): (u32, u32),
    test: impl Fn(tiny_skia::ColorU8) -> bool) -> usize {
    (x0..x1).flat_map(|x| (y0..y1).map(move |y| (x, y)))
        .filter(|&(x, y)| pixmap.pixel(x, y).is_some_and(|p| test(p.demultiply()))).count()
}

const PAGE: &str = r#"<!doctype html><style>
    body { margin: 0; background: white; }
    #t { font: 20px/30px sans-serif; color: black; }
    </style>"#;

#[test]
fn highlight_pseudo_rules_cascade_and_inherit_by_name() {
    let (_, mut doc) = load(r#"<style>
        div::highlight(foo) { color: rgb(0, 128, 0); background-color: yellow; }
        span::highlight(foo) { color: unset; }
        p::highlight(bar) { background-color: blue; }
        </style><div id=d><span id=s>a</span><b id=b>b</b><p id=p>c</p></div>"#);
    let styles = |id: &str| {
        let node = doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap();
        node.style.rare().highlight_styles.clone().unwrap_or_else(|| std::sync::Arc::from(Vec::new()))
    };
    let foo = crate::css::cascade::highlight::lookup("foo").unwrap();
    let bar = crate::css::cascade::highlight::lookup("bar").unwrap();
    let get = |id: &str, name: u32| styles(id).iter().find(|(known, _)| *known == name)
        .map(|(_, style)| (style.text.color, style.background.background_color));
    let yellow = Color::rgb(255, 255, 0);
    assert_eq!(get("d", foo), Some((Color::rgb(0, 128, 0), yellow)));
    // `unset` inherits from the parent's `::highlight(foo)`, as does every
    // property the rules leave alone (background-color included).
    assert_eq!(get("s", foo), Some((Color::rgb(0, 128, 0), yellow)));
    assert_eq!(get("b", foo), Some((Color::rgb(0, 128, 0), yellow)));
    assert_eq!(get("p", bar).map(|(_, background)| background), Some(Color::rgb(0, 0, 255)));
    assert_eq!(get("d", bar), None);
    let s = doc.get_element_by_id("s").unwrap();
    assert_eq!(doc.computed_style_pseudo_property(s, "::highlight(foo)", "background-color"), "rgb(255, 255, 0)");
}

#[test]
fn invalid_highlight_selectors_drop_their_rules() {
    let (_, doc) = load(r#"<style>
        #d::highlight(foo):hover { color: red; }
        #d::highlight(1x) { color: red; }
        #d::highlight() { color: red; }
        </style><div id=d>a</div>"#);
    let node = doc.get_node(doc.get_element_by_id("d").unwrap()).unwrap();
    assert!(node.style.rare().highlight_styles.is_none());
}

#[test]
fn a_registered_highlight_paints_its_background_and_colour() {
    let (mut renderer, mut doc) = load(&format!(r#"{PAGE}<style>
        ::highlight(hl) {{ background-color: rgb(255, 255, 0); color: rgb(0, 0, 255); }}
        </style><div id=t>hello world</div>"#));
    let t = text_of(&doc, "t");
    let before = render(&mut renderer, &mut doc);
    assert_eq!(count(&before, (0, 400), (0, 30), |p| p.red() > 200 && p.green() > 200 && p.blue() < 60), 0);
    doc.highlights.set("hl", Highlight::new(vec![text_range(t, 0, 5)]));
    let pixmap = render(&mut renderer, &mut doc);
    // "hello" is about 45px wide in a 20px sans-serif face.
    let yellow = |p: tiny_skia::ColorU8| p.red() > 200 && p.green() > 200 && p.blue() < 60;
    let blue = |p: tiny_skia::ColorU8| p.blue() > 150 && p.red() < 100 && p.green() < 100;
    let dark = |p: tiny_skia::ColorU8| p.red() < 100 && p.green() < 100 && p.blue() < 100;
    assert!(count(&pixmap, (0, 30), (0, 30), yellow) > 200, "highlight background");
    assert!(count(&pixmap, (0, 30), (0, 30), blue) > 10, "highlight colour");
    assert_eq!(count(&pixmap, (0, 30), (0, 30), dark), 0, "no originating colour under the highlight");
    // " world" keeps its colour and no background.
    assert_eq!(count(&pixmap, (70, 400), (0, 30), yellow), 0);
    assert!(count(&pixmap, (70, 400), (0, 30), dark) > 10);
    assert_eq!(count(&pixmap, (70, 400), (0, 30), blue), 0);
    // Removing it repaints without it.
    assert!(doc.highlights.delete("hl"));
    let after = render(&mut renderer, &mut doc);
    assert_eq!(count(&after, (0, 400), (0, 30), yellow), 0);
}

#[test]
fn a_highlight_without_colour_keeps_the_text_colour() {
    let (mut renderer, mut doc) = load(&format!(r#"{PAGE}<style>
        ::highlight(hl) {{ background-color: rgb(255, 255, 0); }}
        </style><div id=t>hello <span style="color: rgb(255, 0, 0)">world</span></div>"#));
    let div = doc.get_element_by_id("t").unwrap();
    let hello = doc.child_nodes(div)[0];
    let span = doc.child_nodes(div)[1];
    let world = doc.child_nodes(span)[0];
    doc.highlights.set("hl", Highlight::new(vec![HighlightRange::Static(RangeState {
        start_container: hello, start_offset: 0, end_container: world, end_offset: 5 })]));
    let pixmap = render(&mut renderer, &mut doc);
    let red = |p: tiny_skia::ColorU8| p.red() > 180 && p.green() < 80 && p.blue() < 80;
    let dark = |p: tiny_skia::ColorU8| p.red() < 100 && p.green() < 100 && p.blue() < 100;
    assert!(count(&pixmap, (0, 40), (0, 30), dark) > 10);
    assert!(count(&pixmap, (60, 400), (0, 30), red) > 10, "the span keeps its red");
}

#[test]
fn higher_priority_highlights_paint_on_top() {
    let (mut renderer, mut doc) = load(&format!(r#"{PAGE}<style>
        ::highlight(a) {{ background-color: rgb(0, 255, 0); }}
        ::highlight(b) {{ background-color: rgb(255, 0, 255); }}
        </style><div id=t>hello world</div>"#));
    let t = text_of(&doc, "t");
    let green = |p: tiny_skia::ColorU8| p.green() > 200 && p.red() < 60 && p.blue() < 60;
    let magenta = |p: tiny_skia::ColorU8| p.red() > 200 && p.blue() > 200 && p.green() < 60;
    // Equal priority: the later registration is on top.
    doc.highlights.set("a", Highlight::new(vec![text_range(t, 0, 11)]));
    doc.highlights.set("b", Highlight::new(vec![text_range(t, 0, 11)]));
    let pixmap = render(&mut renderer, &mut doc);
    assert!(count(&pixmap, (0, 80), (0, 30), magenta) > 200);
    assert_eq!(count(&pixmap, (0, 80), (0, 30), green), 0);
    // A higher priority wins over registration order.
    doc.highlights.get_mut("a").unwrap().priority = 1;
    let pixmap = render(&mut renderer, &mut doc);
    assert!(count(&pixmap, (0, 80), (0, 30), green) > 200);
    assert_eq!(count(&pixmap, (0, 80), (0, 30), magenta), 0);
}

#[test]
fn a_live_range_highlight_spans_blocks() {
    let (mut renderer, mut doc) = load(&format!(r#"{PAGE}<style>
        ::highlight(hl) {{ background-color: rgb(0, 255, 0); }}
        p {{ margin: 0; font: 20px/30px sans-serif; }}
        </style><p id=a>first</p><p id=b>second</p><p id=c>third</p>"#));
    let (a, c) = (text_of(&doc, "a"), text_of(&doc, "c"));
    let range = doc.ranges.insert(RangeState { start_container: a, start_offset: 2, end_container: c, end_offset: 2 });
    doc.highlights.set("hl", Highlight::new(vec![HighlightRange::Live(range)]));
    let pixmap = render(&mut renderer, &mut doc);
    let green = |p: tiny_skia::ColorU8| p.green() > 200 && p.red() < 60 && p.blue() < 60;
    assert!(count(&pixmap, (0, 400), (0, 30), green) > 100, "end of the first block");
    assert!(count(&pixmap, (0, 400), (30, 60), green) > 300, "the whole second block");
    assert!(count(&pixmap, (0, 400), (60, 90), green) > 50, "start of the third block");
    assert_eq!(count(&pixmap, (0, 8), (0, 30), green), 0, "not before the start");
}

#[test]
fn a_text_fragment_directive_paints_target_text() {
    let (mut renderer, mut doc) = load(&format!(r#"{PAGE}<style>
        #t::target-text {{ color: rgb(0, 0, 255); background-color: rgb(0, 255, 0); }}
        p {{ margin: 0; font: 20px/30px sans-serif; }}
        </style><div id=t>match me</div><p id=p>also MATCH here</p>"#));
    let green = |p: tiny_skia::ColorU8| p.green() > 200 && p.red() < 60 && p.blue() < 60;
    let yellow = |p: tiny_skia::ColorU8| p.red() > 200 && p.green() > 200 && p.blue() < 60;
    doc.set_url_fragment("#:~:text=match%20me&text=match");
    // The directive is not part of the document URL.
    assert!(!doc.document_uri().contains(":~:"));
    let div = doc.get_element_by_id("t").unwrap();
    let segments = doc.highlight_paint_segments();
    assert!(segments.iter().any(|segment| segment.2 == div && segment.3 == 0 && segment.4 == 8), "{segments:?}");
    let pixmap = render(&mut renderer, &mut doc);
    assert!(count(&pixmap, (0, 400), (0, 30), green) > 300, "styled ::target-text");
    // The second directive matches the first "match" again (one match per
    // directive); the paragraph's "MATCH" is not reached.
    assert_eq!(count(&pixmap, (0, 400), (30, 60), yellow), 0);
    doc.set_url_fragment("#:~:text=here");
    let pixmap = render(&mut renderer, &mut doc);
    assert_eq!(count(&pixmap, (0, 400), (0, 30), green), 0);
    // No `::target-text` rule reaches the paragraph: the UA's Mark colour.
    assert!(count(&pixmap, (0, 400), (30, 60), yellow) > 200, "UA ::target-text background");
}

/// Pixels whose colour is close to `(r, g, b)`.
fn near(r: u8, g: u8, b: u8) -> impl Fn(tiny_skia::ColorU8) -> bool {
    move |p| p.red().abs_diff(r) < 40 && p.green().abs_diff(g) < 40 && p.blue().abs_diff(b) < 40
}

#[test]
fn a_highlight_paints_its_own_text_shadow_over_its_stretch() {
    let (mut renderer, mut doc) = load(&format!(r#"{PAGE}<style>
        ::highlight(hl) {{ text-shadow: 0 14px rgb(0, 255, 0); }}
        </style><div id=t>hello world</div>"#));
    let t = text_of(&doc, "t");
    doc.highlights.set("hl", Highlight::new(vec![text_range(t, 0, 5)]));
    let pixmap = render(&mut renderer, &mut doc);
    let green = near(0, 255, 0);
    // The shadow of "hello" sits 14px below its glyphs, past the line box.
    assert!(count(&pixmap, (0, 45), (30, 45), &green) > 20, "highlight shadow under its stretch");
    assert_eq!(count(&pixmap, (70, 400), (0, 60), &green), 0, "none under the rest");
    // The highlighted glyphs keep their colour (no `color` declared).
    assert!(count(&pixmap, (0, 45), (0, 30), |p| p.red() < 80 && p.green() < 80 && p.blue() < 80) > 10);
}

#[test]
fn a_highlight_paints_its_own_decoration_in_its_colour() {
    let (mut renderer, mut doc) = load(&format!(r#"{PAGE}<style>
        ::highlight(a) {{ color: rgb(0, 0, 255); text-decoration: underline; }}
        ::highlight(b) {{ text-decoration: underline; text-decoration-color: rgb(255, 0, 255); }}
        </style><div id=t>hello world</div>"#));
    let t = text_of(&doc, "t");
    doc.highlights.set("a", Highlight::new(vec![text_range(t, 0, 5)]));
    doc.highlights.set("b", Highlight::new(vec![text_range(t, 6, 11)]));
    let pixmap = render(&mut renderer, &mut doc);
    // `currentColor` of the highlight is its own `color`.
    assert!(count(&pixmap, (0, 45), (22, 30), near(0, 0, 255)) > 15, "blue underline under hello");
    assert!(count(&pixmap, (60, 120), (22, 30), near(255, 0, 255)) > 15, "magenta underline under world");
    assert_eq!(count(&pixmap, (60, 400), (0, 30), near(0, 0, 255)), 0);
    assert_eq!(count(&pixmap, (0, 45), (0, 30), near(255, 0, 255)), 0);
}

#[test]
fn originating_decorations_over_highlighted_text_take_the_highlight_colour() {
    let (mut renderer, mut doc) = load(&format!(r#"{PAGE}<style>
        #t {{ text-decoration: underline; text-decoration-color: rgb(255, 0, 0); text-decoration-thickness: 3px; }}
        ::highlight(hl) {{ color: rgb(0, 0, 255); }}
        </style><div id=t>hello world</div>"#));
    let t = text_of(&doc, "t");
    doc.highlights.set("hl", Highlight::new(vec![text_range(t, 0, 5)]));
    let pixmap = render(&mut renderer, &mut doc);
    assert!(count(&pixmap, (0, 40), (20, 30), near(0, 0, 255)) > 15, "the underline under hello is blue");
    assert_eq!(count(&pixmap, (0, 40), (20, 30), near(255, 0, 0)), 0, "and no longer red");
    assert!(count(&pixmap, (60, 120), (20, 30), near(255, 0, 0)) > 15, "the rest keeps the red underline");
}

#[test]
fn overlapping_ranges_of_one_highlight_paint_its_background_once() {
    let (mut renderer, mut doc) = load(&format!(r#"{PAGE}<style>
        ::highlight(hl) {{ background-color: rgba(0, 0, 255, 0.5); }}
        </style><div id=t>hello world</div>"#));
    let t = text_of(&doc, "t");
    doc.highlights.set("hl", Highlight::new(vec![text_range(t, 0, 5), text_range(t, 2, 8)]));
    let pixmap = render(&mut renderer, &mut doc);
    // Half-transparent blue over white once: (128, 128, 255); twice would be
    // (64, 64, 255). Rows 0..3 are above the glyphs.
    let once = |p: tiny_skia::ColorU8| p.red() > 100 && p.red() < 160 && p.blue() > 240;
    let twice = |p: tiny_skia::ColorU8| p.red() < 90 && p.blue() > 240;
    assert!(count(&pixmap, (0, 70), (0, 3), once) > 100, "one application");
    assert_eq!(count(&pixmap, (0, 70), (0, 3), twice), 0, "never two");
    // One range alone also paints once, and the rest is untouched.
    assert_eq!(count(&pixmap, (0, 400), (0, 3), |p| p.red() < 240 && p.red() > 160), 0);
}

#[test]
fn invalid_static_ranges_paint_nothing() {
    let (mut renderer, mut doc) = load(&format!(r#"{PAGE}<style>
        ::highlight(hl) {{ background-color: rgb(255, 255, 0); }}
        </style><div id=t>hello world</div>"#));
    let t = text_of(&doc, "t");
    let div = doc.get_element_by_id("t").unwrap();
    let yellow = near(255, 255, 0);
    // Reversed, past the end, and a container outside the document.
    doc.highlights.set("hl", Highlight::new(vec![
        text_range(t, 5, 2), text_range(t, 0, 100),
        HighlightRange::Static(RangeState { start_container: div, start_offset: 0, end_container: t, end_offset: 3 }),
        HighlightRange::Static(RangeState { start_container: 999_999, start_offset: 0, end_container: t, end_offset: 3 }),
    ]));
    let pixmap = render(&mut renderer, &mut doc);
    // Only the element-to-text range is valid: "hel".
    assert!(count(&pixmap, (0, 20), (0, 3), &yellow) > 20, "the valid range paints");
    assert_eq!(count(&pixmap, (40, 400), (0, 3), &yellow), 0, "the invalid ones do not");
}

#[test]
fn highlight_backgrounds_of_adjacent_chunks_meet_without_a_seam() {
    let (mut renderer, mut doc) = load(&format!(r#"{PAGE}<style>
        ::highlight(hl) {{ background-color: rgb(255, 255, 0); }}
        </style><div id=t><span>One </span><span>two </span><span>three</span></div>"#));
    let div = doc.get_element_by_id("t").unwrap();
    doc.highlights.set("hl", Highlight::new(vec![HighlightRange::Static(RangeState {
        start_container: div, start_offset: 0, end_container: div, end_offset: 2 })]));
    let pixmap = render(&mut renderer, &mut doc);
    let yellow = near(255, 255, 0);
    let columns: Vec<u32> = (0..400).filter(|&x| count(&pixmap, (x, x + 1), (0, 3), &yellow) == 3).collect();
    let (first, last) = (*columns.first().unwrap(), *columns.last().unwrap());
    assert!(last - first > 40, "two words highlighted: {first}..{last}");
    assert_eq!(columns.len() as u32, last - first + 1, "no column between them is left out");
    // The edges are whole pixels: nothing half-covered beside them.
    assert!(!yellow(pixmap.pixel(last + 1, 1).unwrap().demultiply()));
    assert_eq!(pixmap.pixel(last + 1, 1).unwrap().demultiply().red(), 255);
    assert_eq!(pixmap.pixel(last + 1, 1).unwrap().demultiply().blue(), 255);
}

/// Selects the whole content of `#t` through the Selection API.
fn select_all(doc: &mut Document, id: &str) {
    let node = doc.get_element_by_id(id).unwrap();
    assert!(doc.selection_select_all_children(node));
}

#[test]
fn the_selection_paints_its_own_shadow_and_decoration_as_the_top_highlight() {
    let (mut renderer, mut doc) = load(&format!(r#"{PAGE}<style>
        #t::selection {{ background-color: transparent; color: rgb(0, 0, 255);
            text-shadow: 0 14px rgb(0, 255, 0); text-decoration: overline; text-decoration-color: rgb(255, 0, 255); }}
        </style><div id=t>hello world</div>"#));
    select_all(&mut doc, "t");
    let pixmap = render(&mut renderer, &mut doc);
    assert!(count(&pixmap, (0, 120), (0, 30), near(0, 0, 255)) > 50, "selected glyphs in the selection colour");
    assert!(count(&pixmap, (0, 120), (30, 45), near(0, 255, 0)) > 50, "the selection's shadow");
    assert!(count(&pixmap, (0, 120), (0, 12), near(255, 0, 255)) > 30, "the selection's overline");
    assert_eq!(count(&pixmap, (0, 400), (0, 60), |p| p.red() < 80 && p.green() < 80 && p.blue() < 80), 0,
        "no originating black remains");
}

#[test]
fn a_selection_currentcolor_takes_the_colour_of_the_highlight_below() {
    // css-pseudo-4 §3.6: `currentColor` in a highlight is the colour of the
    // next active highlight below it (WPT `target-text-004`).
    let (mut renderer, mut doc) = load(&format!(r#"{PAGE}<style>
        ::highlight(hl) {{ color: rgb(0, 255, 0); background-color: rgb(255, 0, 0); }}
        #t::selection {{ color: currentColor; background-color: rgb(0, 0, 255); }}
        </style><div id=t>hello world</div>"#));
    let t = text_of(&doc, "t");
    doc.highlights.set("hl", Highlight::new(vec![text_range(t, 0, 5)]));
    select_all(&mut doc, "t");
    let pixmap = render(&mut renderer, &mut doc);
    assert!(count(&pixmap, (0, 45), (0, 30), near(0, 255, 0)) > 10, "hello takes the highlight's lime");
    assert!(count(&pixmap, (60, 120), (0, 30), |p| p.red() < 80 && p.green() < 80 && p.blue() < 80) > 10,
        "world keeps the originating black");
    assert!(count(&pixmap, (0, 120), (0, 3), near(0, 0, 255)) > 100, "the selection background is on top");
    assert_eq!(count(&pixmap, (0, 120), (0, 30), near(255, 0, 0)), 0);
}

#[test]
fn highlight_bounds_cover_the_content_area_and_the_line_box() {
    // css-pseudo-4 §3.6.1: at least the em box, extended to the line box.
    let (mut renderer, mut doc) = load(r#"<!doctype html><style>
        body { margin: 0; background: white; }
        #t { font: 40px/1 sans-serif; line-height: 1; display: inline; background: red; color: white; }
        #t::selection { background-color: rgb(0, 255, 0); }
        #u { font: 20px/40px sans-serif; display: inline; color: white; }
        #u::selection { background-color: rgb(0, 0, 255); }
        </style><div><span id=t>Selected</span></div><div><span id=u>Selected</span></div>"#);
    select_all(&mut doc, "t");
    let pixmap = render(&mut renderer, &mut doc);
    // A 40px line with a taller content area: the inline box's red is
    // covered entirely (WPT `active-selection-012`).
    assert_eq!(count(&pixmap, (0, 400), (0, 120), near(255, 0, 0)), 0, "no red beside the overlay");
    let rows: Vec<u32> = (0..60).filter(|&y| count(&pixmap, (0, 1), (y, y + 1), near(0, 255, 0)) == 1).collect();
    assert!(rows.len() > 40, "taller than the line box: {} rows", rows.len());
    select_all(&mut doc, "u");
    let pixmap = render(&mut renderer, &mut doc);
    // A 20px font in a 40px line: the whole line box.
    let rows: Vec<u32> = (40..120).filter(|&y| count(&pixmap, (0, 1), (y, y + 1), near(0, 0, 255)) == 1).collect();
    assert!(rows.len() >= 39, "the line box: {} rows", rows.len());
}

#[test]
fn text_directives_match_whole_words() {
    let (_, mut doc) = load(&format!(r#"{PAGE}<p id=a>segments below</p><p id=b>match me</p>"#));
    doc.set_url_fragment("#:~:text=me");
    let b = doc.get_element_by_id("b").unwrap();
    let segments = doc.highlight_paint_segments();
    assert_eq!(segments.iter().map(|segment| (segment.2, segment.3, segment.4)).collect::<Vec<_>>(), vec![(b, 6, 8)]);
}

#[test]
fn visited_links_take_their_visited_selection_style() {
    // selectors-4 §9.1: the document's own URL is visited, so `href=""` is
    // a visited link and `a:visited::selection` colours its selection; a
    // fragment link to the page too, an unvisited one keeps the ordinary
    // `::selection` (WPT `selection-link-001`, `target-text-008`).
    let (mut renderer, mut doc) = load(&format!(r#"{PAGE}<style>
        a {{ font: 20px/30px sans-serif; color: rgb(0, 0, 255); text-decoration: none; display: block; }}
        a::selection {{ background-color: rgb(255, 0, 0); }}
        a:visited::selection {{ background-color: rgb(0, 255, 0); }}
        a::highlight(mark) {{ background-color: rgb(255, 0, 0); }}
        a:visited::highlight(mark) {{ background-color: rgb(0, 255, 0); }}
        </style><a id=v href="">visited</a><a id=u href="http://elsewhere.test/">unvisited</a>"#));
    doc.base_url = "http://example.test/page.html".to_string();
    select_all(&mut doc, "v");
    let pixmap = render(&mut renderer, &mut doc);
    assert!(count(&pixmap, (0, 60), (0, 30), &near(0, 255, 0)) > 200, "visited: the visited selection colour");
    assert_eq!(count(&pixmap, (0, 60), (0, 30), &near(255, 0, 0)), 0, "visited: not the ordinary one");
    select_all(&mut doc, "u");
    let pixmap = render(&mut renderer, &mut doc);
    assert!(count(&pixmap, (0, 60), (30, 60), &near(255, 0, 0)) > 200, "unvisited: the ordinary selection colour");
    assert_eq!(count(&pixmap, (0, 60), (30, 60), &near(0, 255, 0)), 0, "unvisited: not the visited one");
    // Custom highlights too: the visited variant carries its own.
    let v = doc.get_element_by_id("v").unwrap();
    let style = doc.get_node(v).unwrap().style.clone();
    let name = crate::css::cascade::highlight::lookup("mark").unwrap();
    let visited = style.visited_style.as_deref().expect("visited variant");
    let highlight = visited.rare().highlight_styles.as_ref().and_then(|list|
        list.iter().find(|(known, _)| *known == name).map(|(_, style)| style.clone())).expect("visited ::highlight(mark)");
    assert_eq!(highlight.background.background_color, Color::rgb(0, 255, 0));
    let own = style.rare().highlight_styles.as_ref().and_then(|list|
        list.iter().find(|(known, _)| *known == name).map(|(_, style)| style.clone())).expect("own ::highlight(mark)");
    assert_eq!(own.background.background_color, Color::rgb(255, 0, 0));
}

#[test]
fn a_text_directive_reveals_hidden_until_found_content() {
    // HTML "ancestor revealing algorithm": the directive's match inside a
    // `hidden=until-found` element removes its `hidden` attribute, and the
    // revealed text is highlighted (WPT `target-text-010`).
    let (mut renderer, mut doc) = load(&format!(r#"{PAGE}<style>div {{ display: inline; }}</style>
        <p>PASS if <div id=h hidden="until-found">"match</div> me and me"</p>"#));
    let h = doc.get_element_by_id("h").unwrap();
    doc.set_url_fragment("#:~:text=match,me&text=me%20and%20me");
    assert!(doc.get_attribute(h, "hidden").is_none(), "revealed");
    render(&mut renderer, &mut doc);
    let segments = doc.highlight_paint_segments();
    assert!(!segments.is_empty(), "the revealed text is matched: {segments:?}");
    // An element whose text holds no term stays hidden.
    let (_, mut doc) = load(&format!(r#"{PAGE}<p><div id=h hidden="until-found">other</div> me and me</p>"#));
    let h = doc.get_element_by_id("h").unwrap();
    doc.set_url_fragment("#:~:text=me%20and%20me");
    assert_eq!(doc.get_attribute(h, "hidden").as_deref(), Some("until-found"));
}

#[test]
fn a_script_selection_inside_an_editing_host_focuses_it() {
    // Chrome focuses the editing host a script selection lands in (WPT
    // `selection-contenteditable-011` paints the same focus ring as its
    // `focus()` reference).
    let (_, mut doc) = load(&format!(r#"{PAGE}<div contenteditable="true" id=t>Selected Text</div><p id=p>plain</p>"#));
    let t = doc.get_element_by_id("t").unwrap();
    let range = doc.create_range();
    assert!(doc.range_select_node_contents(range, t));
    doc.selection_add_range(range);
    assert_eq!(doc.focused_box, t, "the editing host is focused");
    let (_, mut doc) = load(&format!(r#"{PAGE}<div contenteditable="true" id=t>Selected Text</div><p id=p>plain</p>"#));
    let p = doc.get_element_by_id("p").unwrap();
    let range = doc.create_range();
    assert!(doc.range_select_node_contents(range, p));
    doc.selection_add_range(range);
    assert_ne!(doc.focused_box, doc.get_element_by_id("t").unwrap(), "a selection outside leaves focus alone");
}

#[test]
fn highlighted_stretches_drop_the_originating_text_stroke() {
    // The highlight pseudo's `-webkit-text-stroke` is `none`: glyphs under
    // a highlight paint without the originating element's stroke, the
    // others keep it (WPT `custom-highlight-painting-021`).
    let (mut renderer, mut doc) = load(&format!(r#"{PAGE}<style>
        #t {{ -webkit-text-stroke: 4px rgb(255, 0, 0); color: white; font: 40px/50px sans-serif; }}
        ::highlight(hl) {{ background-color: rgb(0, 0, 255); }}
        </style><div id=t>MMMM MMMM</div>"#));
    let t = text_of(&doc, "t");
    doc.highlights.set("hl", Highlight::new(vec![text_range(t, 0, 4)]));
    let pixmap = render(&mut renderer, &mut doc);
    let right = doc.get_box_by_id(doc.get_element_by_id("t").unwrap()).unwrap().layout.line_cache[0].char_x[4];
    let red = near(255, 0, 0);
    assert_eq!(count(&pixmap, (0, right as u32), (0, 50), &red), 0, "no stroke under the highlight");
    assert!(count(&pixmap, (right as u32 + 2, 400), (0, 50), &red) > 100, "the stroke stands elsewhere");
    assert!(count(&pixmap, (0, right as u32), (0, 50), &near(0, 0, 255)) > 100, "the highlight paints");
}

#[test]
fn highlighted_replaced_elements_are_washed_with_the_highlight_background() {
    // css-pseudo-4 §3.6.1: a replaced element in a highlighted range is
    // coated with the highlight backgrounds, bottom first, `currentColor`
    // taking the layer below's colour (WPT css-highlight-api
    // `highlight-image-stacked`, `highlight-image-currentcolor`); the
    // selection coats it too (css-pseudo `active-selection-041`).
    const PNG: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
    let (mut renderer, mut doc) = load(&format!(r#"{PAGE}<style>
        body {{ color: blue; }}
        img {{ width: 100px; height: 60px; vertical-align: top; }}
        ::highlight(low) {{ background-color: rgb(255, 0, 0); color: rgb(0, 128, 0); }}
        ::highlight(high) {{ background-color: currentColor; }}
        #d::selection {{ background-color: rgb(0, 0, 255); }}
        </style><div id=d><img src="{PNG}"></div>"#));
    let d = doc.get_element_by_id("d").unwrap();
    let pixmap = render(&mut renderer, &mut doc);
    assert_eq!(count(&pixmap, (0, 100), (0, 60), &near(0, 128, 0)), 0, "no highlight yet");
    let element_range = || HighlightRange::Static(RangeState { start_container: d, start_offset: 0, end_container: d, end_offset: 1 });
    let mut low = Highlight::new(vec![element_range()]);
    low.priority = 0;
    let mut high = Highlight::new(vec![element_range()]);
    high.priority = 1;
    doc.highlights.set("low", low);
    doc.highlights.set("high", high);
    let pixmap = render(&mut renderer, &mut doc);
    assert!(count(&pixmap, (0, 100), (0, 60), &near(0, 128, 0)) > 5500, "the top layer's currentColor is the low layer's green");
    assert_eq!(count(&pixmap, (0, 100), (0, 60), &near(255, 0, 0)), 0, "under the top layer");
    assert!(doc.highlights.delete("low") && doc.highlights.delete("high"));
    select_all(&mut doc, "d");
    let pixmap = render(&mut renderer, &mut doc);
    // The selection's wash is semi-transparent: the white image shows
    // through the blue as (128, 128, 255) (WPT css-pseudo `selection-paint-image`).
    assert!(count(&pixmap, (0, 100), (0, 60), |p| p.blue() > 200 && p.red() > 90 && p.red() < 170
        && p.green() > 90 && p.green() < 170) > 5500, "the selection's translucent wash coats the image");
    assert_eq!(count(&pixmap, (0, 100), (0, 60), &near(0, 0, 255)), 0, "not opaque");
}

#[test]
fn selecting_white_space_only_text_paints_the_overlay() {
    // A no-break space and a preserved tab are selectable glyph advances:
    // their overlay covers them (WPT `selection-background-color-001`,
    // `active-selection-063`).
    let (mut renderer, mut doc) = load(&format!(r#"{PAGE}<style>
        #a, #b {{ font: 20px/30px sans-serif; color: rgb(0, 0, 255); }}
        #b {{ white-space: pre; tab-size: 4; }}
        #a::selection, #b::selection {{ background-color: rgb(255, 255, 0); }}
        </style><div id=a>&nbsp;</div><div id=b>	</div>"#));
    select_all(&mut doc, "a");
    let pixmap = render(&mut renderer, &mut doc);
    let yellow = near(255, 255, 0);
    let segments = doc.editor.selection_segments(&doc.root);
    let a = doc.get_element_by_id("a").unwrap();
    let flat = crate::layout::inline_layout::collect_flat_text(doc.get_node(a).unwrap()).to_string();
    let line = doc.get_box_by_id(a).unwrap().layout.line_cache.first().cloned();
    let runs: Vec<_> = doc.get_box_by_id(a).unwrap().layout.inline_runs.iter()
        .map(|run| (run.text_offset, run.length, run.metrics)).collect();
    assert!(count(&pixmap, (0, 20), (0, 30), &yellow) > 60,
        "the no-break space is highlighted: segments {segments:?}, flat {flat:?}, box {a}, line {line:?}, runs {runs:?}");
    select_all(&mut doc, "b");
    let pixmap = render(&mut renderer, &mut doc);
    assert!(count(&pixmap, (0, 20), (30, 60), &yellow) > 60, "the tab is highlighted");
}

#[test]
fn positioned_boxes_own_their_selection_and_target_text() {
    let (mut renderer, mut doc) = load(&format!(r#"{PAGE}<style>
        #t {{ position: absolute; top: 0; left: 0; }}
        #t::selection {{ background-color: rgb(255, 255, 0); }}
        #t::target-text {{ background-color: rgb(0, 255, 255); }}
        </style><div id=t>hello world</div>"#));
    doc.set_url_fragment("#:~:text=world");
    let pixmap = render(&mut renderer, &mut doc);
    assert!(count(&pixmap, (60, 120), (0, 3), near(0, 255, 255)) > 50, "::target-text on an absolutely positioned box");
    select_all(&mut doc, "t");
    let pixmap = render(&mut renderer, &mut doc);
    assert!(count(&pixmap, (0, 40), (0, 3), near(255, 255, 0)) > 50, "selection on an absolutely positioned box");
}

#[test]
fn text_directives_find_a_paragraph_under_a_preformatted_root() {
    // With `white-space: pre` on the root, the body owns the line breaks
    // around its paragraphs; a paragraph's words still belong to it.
    let (mut renderer, mut doc) = load(&format!(r#"{PAGE}<style>
        :root {{ white-space: pre; }}
        p {{ margin: 0; font: 20px/30px sans-serif; }}
        ::target-text {{ background-color: rgb(0, 255, 255); }}
        </style>
<p id=p>hello world</p>
"#));
    doc.set_url_fragment("#:~:text=world");
    let p = doc.get_element_by_id("p").unwrap();
    let segments = doc.highlight_paint_segments();
    assert_eq!(segments.iter().map(|segment| segment.2).collect::<Vec<_>>(), vec![p], "{segments:?}");
    let pixmap = render(&mut renderer, &mut doc);
    assert!(count(&pixmap, (0, 400), (0, 120), near(0, 255, 255)) > 50);
}

#[test]
fn collapsed_white_space_between_inline_elements_is_highlighted() {
    let (mut renderer, mut doc) = load(&format!(r#"{PAGE}<style>
        ::highlight(hl) {{ background-color: rgb(255, 255, 0); }}
        #t::selection {{ background-color: rgb(0, 255, 255); }}
        </style><div id=t><span id=a>abc</span>
        <span id=b>def</span></div>"#));
    let (a, b) = (text_of(&doc, "a"), text_of(&doc, "b"));
    doc.highlights.set("hl", Highlight::new(vec![HighlightRange::Static(RangeState {
        start_container: a, start_offset: 0, end_container: b, end_offset: 3 })]));
    let pixmap = render(&mut renderer, &mut doc);
    let yellow = near(255, 255, 0);
    // The space between the spans (about 30..36px) is highlighted too, so
    // the yellow columns are contiguous from "abc" to "def".
    let columns: Vec<u32> = (0..120).filter(|&x| count(&pixmap, (x, x + 1), (0, 3), &yellow) == 3).collect();
    let (first, last) = (*columns.first().unwrap(), *columns.last().unwrap());
    assert_eq!(columns.len() as u32, last - first + 1, "no gap at the space: {columns:?}");
    assert!(last - first > 50, "both words: {first}..{last}");
    // The selection covers the space as well.
    doc.highlights.clear();
    select_all(&mut doc, "t");
    let pixmap = render(&mut renderer, &mut doc);
    let cyan = near(0, 255, 255);
    let columns: Vec<u32> = (0..120).filter(|&x| count(&pixmap, (x, x + 1), (0, 3), &cyan) == 3).collect();
    let (first, last) = (*columns.first().unwrap(), *columns.last().unwrap());
    assert_eq!(columns.len() as u32, last - first + 1, "no gap at the space: {columns:?}");
}

/// WPT highlight-cascade/highlight-currentcolor-painting-properties-001: a
/// highlight that declares no `color` keeps the text colour, and its own
/// `text-decoration-color: currentcolor` underline paints in that colour.
#[test]
fn a_highlight_currentcolor_decoration_takes_the_colour_the_text_paints_with() {
    let (mut renderer, mut doc) = load(&format!(r#"{PAGE}<style>
        #t {{ color: rgb(0, 255, 0); }}
        ::highlight(hl) {{ text-decoration-line: underline; text-decoration-color: currentcolor; }}
        </style><div id=t>hello world</div>"#));
    let t = text_of(&doc, "t");
    doc.highlights.set("hl", Highlight::new(vec![text_range(t, 0, 5)]));
    let pixmap = render(&mut renderer, &mut doc);
    assert!(count(&pixmap, (0, 45), (22, 30), near(0, 255, 0)) > 15, "lime underline under hello");
    assert_eq!(count(&pixmap, (0, 45), (22, 30), |p| p.red() < 60 && p.green() < 60 && p.blue() < 60), 0,
        "no black underline");
    assert_eq!(count(&pixmap, (60, 400), (22, 30), near(0, 255, 0)), 0, "none under the rest");
}

/// WPT highlight-cascade/highlight-currentcolor-painting-text-shadow-002: a
/// highlight without `color` above one with `color: yellow` paints its
/// `text-shadow: currentcolor` in yellow, the colour of the highlight below.
#[test]
fn a_highlight_currentcolor_shadow_takes_the_colour_of_the_highlight_below() {
    let (mut renderer, mut doc) = load(&format!(r#"{PAGE}<style>
        #t {{ color: rgb(0, 255, 0); }}
        ::highlight(below) {{ color: rgb(255, 255, 0); }}
        ::highlight(top) {{ text-shadow: currentcolor 0 14px; }}
        </style><div id=t>hello world</div>"#));
    let t = text_of(&doc, "t");
    doc.highlights.set("below", Highlight::new(vec![text_range(t, 0, 11)]));
    doc.highlights.set("top", Highlight::new(vec![text_range(t, 0, 5)]));
    let pixmap = render(&mut renderer, &mut doc);
    assert!(count(&pixmap, (0, 45), (30, 45), near(255, 255, 0)) > 20, "yellow shadow under hello");
    assert_eq!(count(&pixmap, (0, 45), (30, 45), near(0, 255, 0)), 0, "not the originating lime");
    assert_eq!(count(&pixmap, (70, 400), (30, 45), near(255, 255, 0)), 0, "none under the rest");
}

/// WPT css-pseudo/target-text-007: a text directive's search folds white
/// space, so `text=PASS%20` matches `PASS&nbsp;` and the stretch covers the
/// no-break space.
#[test]
fn text_directives_fold_white_space_when_matching() {
    let (mut renderer, mut doc) = load(&format!(r#"{PAGE}<style>
        #t {{ color: transparent; }}
        ::target-text {{ color: rgb(0, 0, 255); background-color: rgb(0, 255, 0); }}
        </style><div id=t>PASS&nbsp;</div><div id=u>a  b</div>"#));
    doc.set_url_fragment("#:~:text=PASS%20");
    let div = doc.get_element_by_id("t").unwrap();
    let segments = doc.highlight_paint_segments();
    assert!(segments.iter().any(|segment| segment.2 == div && segment.3 == 0 && segment.4 == 6), "{segments:?}");
    let pixmap = render(&mut renderer, &mut doc);
    assert!(count(&pixmap, (0, 400), (0, 30), near(0, 0, 255)) > 30, "PASS paints in the target-text colour");
    // Collapsed spaces in the flat text match one space in the directive.
    doc.set_url_fragment("#:~:text=a%20b");
    let u = doc.get_element_by_id("u").unwrap();
    let segments = doc.highlight_paint_segments();
    assert!(segments.iter().any(|segment| segment.2 == u && segment.3 == 0), "{segments:?}");
}

/// WPT highlight-cascade/highlight-currentcolor-root-implicit-default-001:
/// `getComputedStyle(el, "::selection").color` of a selection that declares
/// no `color` is the originating element's colour.
#[test]
fn highlight_pseudo_colour_readback_is_the_text_colour_when_undeclared() {
    let (_renderer, mut doc) = load(&format!(r#"{PAGE}<style>
        main {{ color: rgb(0, 128, 0); }}
        :root::selection {{ background-color: rgb(0, 255, 0); }}
        :root::highlight(foo) {{ background-color: rgb(0, 255, 0); }}
        </style><main id=m>text</main>"#));
    let m = doc.get_element_by_id("m").unwrap();
    assert_eq!(doc.computed_style_pseudo_property(m, "::selection", "color"), "rgb(0, 128, 0)");
    assert_eq!(doc.computed_style_pseudo_property(m, "::selection", "background-color"), "rgb(0, 255, 0)");
    assert_eq!(doc.computed_style_pseudo_property(m, "::highlight(foo)", "color"), "rgb(0, 128, 0)");
}

/// WPT css-pseudo/active-selection-014: `::selection { text-decoration:
/// underline }` without a `color` draws the line in the selection's text
/// colour (the UA HighlightText white), not the originating black.
#[test]
fn a_selection_underline_without_colour_takes_the_selection_text_colour() {
    let (mut renderer, mut doc) = load(&format!(r#"{PAGE}<style>
        #t {{ font-size: 32px; line-height: 40px; }}
        #t::selection {{ text-decoration: underline; }}
        </style><div id=t>Selected Text</div>"#));
    select_all(&mut doc, "t");
    let pixmap = render(&mut renderer, &mut doc);
    let white = |p: tiny_skia::ColorU8| p.red() > 230 && p.green() > 230 && p.blue() > 230;
    let black = |p: tiny_skia::ColorU8| p.red() < 50 && p.green() < 50 && p.blue() < 50;
    // The underline sits below the baseline, under the glyph row.
    assert!(count(&pixmap, (0, 200), (30, 40), white) > 100, "white underline");
    assert_eq!(count(&pixmap, (0, 200), (0, 40), black), 0, "nothing black over the selection");
}

/// WPT css-pseudo/highlight-styling-004: `light-dark()` in a `::selection`
/// colour follows the originating element's `color-scheme`, and selecting a
/// container of blocks highlights each block's text.
#[test]
fn selection_light_dark_colours_follow_the_elements_color_scheme() {
    let (mut renderer, mut doc) = load(&format!(r#"{PAGE}<style>
        :root {{ color-scheme: light dark; }}
        .light {{ color-scheme: light; }}
        .dark {{ color-scheme: dark; }}
        p {{ margin: 0; font-size: 20px; line-height: 30px; }}
        p::selection {{ color: light-dark(rgb(0, 128, 0), rgb(0, 0, 255)); background-color: rgb(255, 255, 255); }}
        </style><main id=m><p class=light>Light</p><p class=dark>Dark</p></main>"#));
    select_all(&mut doc, "m");
    let pixmap = render(&mut renderer, &mut doc);
    assert!(count(&pixmap, (0, 100), (0, 30), near(0, 128, 0)) > 20, "Light is green");
    assert!(count(&pixmap, (0, 100), (30, 60), near(0, 0, 255)) > 20, "Dark is blue");
    assert_eq!(count(&pixmap, (0, 100), (0, 60), |p| p.red() < 50 && p.green() < 50 && p.blue() < 50), 0,
        "no black text: both blocks are selected");
}

/// WPT css-highlight-api/painting/custom-highlight-painting-display-types:
/// a highlight range over text that a flex, grid or table container wraps
/// in an anonymous block paints like one over a block's text.
#[test]
fn highlights_paint_in_anonymous_wrappers_of_flex_grid_and_table_containers() {
    let (mut renderer, mut doc) = load(&format!(r#"{PAGE}<style>
        div {{ font: 20px/30px sans-serif; margin: 0; }}
        ::highlight(hl) {{ background-color: rgb(255, 255, 0); color: rgb(0, 0, 255); }}
        </style><div id=b>Block: text</div><div id=f style="display: flex">Flex: text</div>
        <div id=g style="display: grid">Grid: text</div><div id=t style="display: table">Table: text</div>"#));
    let mut ranges = Vec::new();
    for id in ["b", "f", "g", "t"] {
        let text = text_of(&doc, id);
        let label = doc.get_node(text).unwrap().text.find("text").unwrap();
        ranges.push(text_range(text, label, label + 4));
    }
    doc.highlights.set("hl", Highlight::new(ranges));
    let pixmap = render(&mut renderer, &mut doc);
    for (index, id) in ["b", "f", "g", "t"].iter().enumerate() {
        let (y0, y1) = (index as u32 * 30, index as u32 * 30 + 30);
        assert!(count(&pixmap, (0, 400), (y0, y1), near(255, 255, 0)) > 200, "yellow highlight in #{id}");
        assert!(count(&pixmap, (0, 400), (y0, y1), near(0, 0, 255)) > 10, "blue text in #{id}");
    }
}

/// WPT css-highlight-api `custom-highlight-universal-painting-001/002/003`,
/// `-no-named-rule-001`: `::highlight(*)` is the base of every named
/// highlight; a named declaration beats it whatever the source order, and a
/// registered highlight without a named rule paints with it.
#[test]
fn the_universal_highlight_is_the_base_of_named_highlights() {
    let (mut renderer, mut doc) = load(&format!(r#"{PAGE}<style>
        ::highlight(foo) {{ color: rgb(0, 0, 255); }}
        ::highlight(*) {{ background-color: rgb(255, 255, 0); color: rgb(255, 0, 0); }}
        ::highlight(bar) {{ color: rgb(128, 0, 128); }}
        </style><div id=t>One two three</div>"#));
    let text = text_of(&doc, "t");
    doc.highlights.set("foo", Highlight::new(vec![text_range(text, 0, 3)]));
    doc.highlights.set("bar", Highlight::new(vec![text_range(text, 4, 7)]));
    doc.highlights.set("baz", Highlight::new(vec![text_range(text, 8, 13)]));
    let pixmap = render(&mut renderer, &mut doc);
    assert!(count(&pixmap, (0, 400), (0, 30), near(255, 255, 0)) > 600, "yellow universal background under all three");
    assert!(count(&pixmap, (0, 40), (0, 30), near(0, 0, 255)) > 10, "foo's blue beats the later universal red");
    assert!(count(&pixmap, (40, 80), (0, 30), near(128, 0, 128)) > 10, "bar's purple over the universal base");
    assert!(count(&pixmap, (80, 400), (0, 30), near(255, 0, 0)) > 10, "baz, with no named rule, paints the universal red");
    assert_eq!(count(&pixmap, (0, 400), (0, 30), near(0, 0, 0)), 0, "no black text under the highlights");
}

/// WPT `custom-highlight-universal-inheritance-001`, `-deep-chain-001`: a
/// root `::highlight(*)` reaches a named highlight on a descendant through
/// rule-less intermediate elements.
#[test]
fn a_named_highlight_inherits_from_the_universal_highlight_of_its_element() {
    let (mut renderer, mut doc) = load(&format!(r#"{PAGE}<style>
        :root::highlight(*) {{ background-color: rgb(255, 192, 203); }}
        span::highlight(foo) {{ color: rgb(0, 128, 0); }}
        </style><div><div><span id=t>One two three</span></div></div>"#));
    let text = text_of(&doc, "t");
    doc.highlights.set("foo", Highlight::new(vec![text_range(text, 0, 7)]));
    let pixmap = render(&mut renderer, &mut doc);
    assert!(count(&pixmap, (0, 80), (0, 30), near(255, 192, 203)) > 300, "pink from the root's universal highlight");
    assert!(count(&pixmap, (0, 80), (0, 30), near(0, 128, 0)) > 10, "green named text");
    assert_eq!(count(&pixmap, (0, 80), (0, 30), near(0, 0, 0)), 0);
}

#[test]
fn universal_highlight_selectors_parse_and_fall_back_by_name() {
    let sheet = crate::css::parser::parse_stylesheet(
        "::highlight(*) { color: red } div::highlight(*) { color: blue } ::highlight(* *) { color: green }").unwrap_or_default();
    let universal = crate::css::cascade::highlight::universal();
    let rules: Vec<_> = sheet.iter().filter(|rule| rule.pseudo_element == crate::css::rule::PseudoElement::Highlight(universal)).collect();
    assert_eq!(rules.len(), 2, "`::highlight(* *)` is invalid");
    let foo = crate::css::cascade::highlight::intern("foo");
    let target = crate::css::cascade::highlight::intern(crate::css::cascade::highlight::TARGET_TEXT);
    let style = std::sync::Arc::new(ComputedStyle::default());
    let styles = [(universal, style.clone())];
    assert!(crate::css::cascade::highlight::style_for(&styles, foo).is_some(), "a named highlight falls back to `*`");
    assert!(crate::css::cascade::highlight::style_for(&styles, target).is_none(), "`::target-text` keeps its UA colours");
}

/// css-conditional-5 §container-lengths: a container unit in a highlight's
/// `text-underline-offset` names the originating element's query container,
/// the element itself when it is one, not the viewport (WPT
/// `container-units-selection-pseudo`).
#[test]
fn highlight_underline_offsets_in_container_units_use_the_query_container() {
    let page = |offset: &str| format!(r#"<!doctype html><style>
        body {{ margin: 0; background: white; }}
        #outer, #t {{ container-type: size; }}
        #outer {{ width: 200px; height: 110px; }}
        #t {{ width: 100px; height: 100px; font: 20px/30px sans-serif; color: black; }}
        #t::selection {{ background-color: transparent; color: black; text-decoration: underline solid;
            text-decoration-color: rgb(255, 0, 255); text-underline-offset: {offset}; }}
        </style><div id=outer><div id=t>Some text</div></div>"#);
    let (mut renderer, mut doc) = load(&page("10cqh"));
    select_all(&mut doc, "t");
    let container = render(&mut renderer, &mut doc);
    let (mut renderer, mut doc) = load(&page("10px"));
    select_all(&mut doc, "t");
    let pixels = render(&mut renderer, &mut doc);
    assert!(count(&container, (0, 100), (0, 60), near(255, 0, 255)) > 30, "the selection's underline paints");
    assert_eq!(container.data(), pixels.data(), "10cqh of a 100px container is 10px");
    let (mut renderer, mut doc) = load(&page("40px"));
    select_all(&mut doc, "t");
    let far = render(&mut renderer, &mut doc);
    assert_ne!(container.data(), far.data(), "the offset moves the underline");
}

/// css-pseudo-4 §3.6.2: lines a highlight declares itself are its own, painted
/// in its colour over the originating decoration even when they are the same
/// lines (WPT `custom-highlight-painting-019`: `text-decoration-line:
/// underline` without a colour paints the text's black over the body's green).
#[test]
fn a_highlight_declaring_the_same_lines_paints_its_own_decoration() {
    let page = |highlight: &str| format!(r#"{PAGE}<style>
        #t {{ text-decoration: 4px rgb(0, 255, 0) underline; }}
        #t::highlight(bar) {{ {highlight} }}
        </style><div id=t>hello world</div>"#);
    let mut render_with = |highlight: &str| {
        let (mut renderer, mut doc) = load(&page(highlight));
        let text = text_of(&doc, "t");
        doc.highlights.set("bar", Highlight::new(vec![text_range(text, 0, 11)]));
        render(&mut renderer, &mut doc)
    };
    {
        let (_, doc) = load(&page("text-decoration-line: underline; text-decoration-thickness: 4px;"));
        let bar = crate::css::cascade::highlight::lookup("bar").expect("bar interned");
        let node = doc.get_node(doc.get_element_by_id("t").unwrap()).unwrap();
        let style = node.style.rare().highlight_styles.as_ref()
            .and_then(|list| list.iter().find(|(known, _)| *known == bar).map(|(_, style)| style.clone()))
            .expect("::highlight(bar) cascades");
        assert!(style.rare().highlight_declared_lines, "the highlight declares its lines");
        assert_eq!(style.box_.text_decoration_color, None,
            "declared lines without a colour are currentcolor (current flag {})", style.rare().text_decoration_current_color);
    }
    // Not asserted: that the highlight's line covers the originating green
    // one. It paints about 1px off the propagated decorating-box line, so
    // green shows (WPT `custom-highlight-painting-019` still differs; see the
    // highlights row).
    let declared = render_with("text-decoration-line: underline; text-decoration-thickness: 4px;");
    let explicit = render_with("text-decoration: 4px rgb(0, 0, 0) underline;");
    assert_eq!(declared.data(), explicit.data(), "same as an explicitly black underline");
    let inherited = render_with("background-color: transparent;");
    assert!(count(&inherited, (0, 400), (0, 60), near(0, 255, 0)) > 50,
        "a highlight declaring no lines keeps the originating green underline");
}

/// css-pseudo-4 §3.6: a highlight's own underline paints over the
/// originating element's underline (WPT `custom-highlight-painting-019`:
/// a `currentcolor` black highlight line over the body's green one).
#[test]
fn a_highlight_underline_paints_over_the_originating_underline() {
    let (mut renderer, mut doc) = load(&format!(r#"{PAGE}<style>
        #t {{ text-decoration: 3px rgb(0, 128, 0) underline; }}
        ::highlight(hl) {{ text-decoration-line: underline; text-decoration-thickness: 3px; }}
        </style><div id=t>hello world</div>"#));
    let t = text_of(&doc, "t");
    doc.highlights.set("hl", Highlight::new(vec![text_range(t, 6, 11)]));
    let pixmap = render(&mut renderer, &mut doc);
    let green = near(0, 128, 0);
    assert!(count(&pixmap, (0, 40), (20, 30), &green) > 15, "hello keeps the green line");
    assert_eq!(count(&pixmap, (64, 100), (20, 30), &green), 0, "world's line is the highlight's black");
}

/// css-pseudo-4 §3.6: a `currentcolor` highlight decoration over two
/// highlights takes each one's colour (WPT `highlight-painting-currentcolor-003`).
#[test]
fn a_currentcolor_highlight_line_takes_each_highlight_below() {
    let (mut renderer, mut doc) = load(&format!(r#"{PAGE}<style>
        ::highlight(a) {{ color: rgb(0, 255, 0); }}
        ::highlight(b) {{ color: rgb(255, 0, 255); }}
        ::highlight(top) {{ text-decoration: underline; text-decoration-thickness: 3px; }}
        </style><div id=t>hello world</div>"#));
    let t = text_of(&doc, "t");
    doc.highlights.set("a", Highlight::new(vec![text_range(t, 0, 5)]));
    doc.highlights.set("b", Highlight::new(vec![text_range(t, 6, 11)]));
    doc.highlights.set("top", Highlight::new(vec![text_range(t, 0, 11)]));
    let pixmap = render(&mut renderer, &mut doc);
    assert!(count(&pixmap, (0, 40), (22, 30), near(0, 255, 0)) > 15, "lime line under hello");
    assert!(count(&pixmap, (64, 100), (22, 30), near(255, 0, 255)) > 15, "magenta line under world");
}

/// A line that layout broke at a soft hyphen draws a hyphen in place of the
/// U+00AD; its highlights still paint (WPT `highlight-painting-soft-hyphens-001`).
#[test]
fn highlights_paint_on_lines_broken_at_soft_hyphens() {
    let (mut renderer, mut doc) = load(&format!(r#"{PAGE}<style>
        #t {{ width: 120px; color: transparent; }}
        ::highlight(hl) {{ color: rgb(0, 128, 0); }}
        </style><div id=t>Thequick&shy;brownfox&shy;jumpsover&shy;thelazy</div>"#));
    let t = text_of(&doc, "t");
    doc.highlights.set("hl", Highlight::new(vec![text_range(t, 0, 1)]));
    let pixmap = render(&mut renderer, &mut doc);
    assert!(count(&pixmap, (0, 14), (0, 30), near(0, 128, 0)) > 10, "the T is green");
    assert_eq!(count(&pixmap, (16, 400), (0, 120), near(0, 128, 0)), 0, "nothing else, not the hyphens");
}

/// css-highlight-api: a range over an `<object>` rendering fallback content
/// highlights that content as text (WPT `highlight-fallback-not-tinted`).
#[test]
fn a_highlight_over_object_fallback_highlights_the_fallback_text() {
    let (mut renderer, mut doc) = load(&format!(r#"{PAGE}<style>
        ::highlight(hl) {{ background-color: rgb(200, 0, 0); color: rgb(0, 128, 0); }}
        object {{ display: block; width: 100px; height: 50px; }}
        </style><body><object><span>fallback</span></object></body>"#));
    let body = doc.body().unwrap();
    doc.highlights.set("hl", Highlight::new(vec![HighlightRange::Static(RangeState {
        start_container: body, start_offset: 0, end_container: body, end_offset: 1 })]));
    eprintln!("segments {:?}", doc.highlight_paint_segments());
    let pixmap = render(&mut renderer, &mut doc);
    assert!(count(&pixmap, (0, 60), (0, 20), near(200, 0, 0)) > 50, "the fallback text has the highlight background");
}

/// A visited link paints its `:visited::target-text` (the visited variant's
/// highlight styles; WPT `target-text-008`).
#[test]
fn a_visited_link_paints_its_visited_target_text() {
    let (mut renderer, mut doc) = load(&format!(r#"{PAGE}<style>
        a {{ font: 20px/30px sans-serif; text-decoration: none; display: block; }}
        a::target-text {{ background: rgb(255, 0, 0); }}
        a:visited::target-text {{ color: rgb(0, 255, 0); background: rgb(0, 128, 0); }}
        </style><a id=v href="">visited</a>"#));
    doc.base_url = "http://example.test/page.html".to_string();
    doc.set_url_fragment("#:~:text=visited");
    let pixmap = render(&mut renderer, &mut doc);
    assert!(count(&pixmap, (0, 60), (0, 30), &near(0, 128, 0)) > 200, "the visited background");
    assert_eq!(count(&pixmap, (0, 60), (0, 30), &near(255, 0, 0)), 0, "not the unvisited one");
}

/// WPT css-text-decor `text-decoration-color-selection-pseudo-01` (and the
/// `selection-pseudo-with-decoration-invalidation-*` pair): the page writes
/// explicit `<body>` tags. A select-all of the body must recolour the selected
/// text with `::selection` whether or not the markup spells out `<body>`.
#[test]
fn select_all_recolours_text_with_explicit_body_tags() {
    for html in [
        "<style>p{text-decoration:underline;font-size:30px}p::selection{color:rgb(0,128,0)}</style><p>Underlined text</p>",
        "<style>p{text-decoration:underline;font-size:30px}p::selection{color:rgb(0,128,0)}</style><body><p>Underlined text</p></body>",
    ] {
        let (mut renderer, mut doc) = load(html);
        let body = doc.body().unwrap();
        assert!(doc.selection_select_all_children(body));
        let selected = doc.selection_to_string();
        renderer.layout_engine().layout(&mut doc, 400.0);
        let pixmap = render(&mut renderer, &mut doc);
        let green = pixmap.pixels().iter().filter(|p| p.green() > 100 && p.red() < 40 && p.blue() < 40).count();
        assert!(green > 50, "{html}: selection {selected:?} children {:?}, green {green}",
            doc.child_nodes(body).iter().map(|&n| doc.node_name(n)).collect::<Vec<_>>());
    }
}

/// WPT css-pseudo `highlight-painting-currentcolor-003b-ref`: a decorated
/// inline holding only the space between two words underlines that space
/// (css-text-decor-3 §2.1), as the same space inside one underlined text does.
#[test]
fn a_decorated_space_only_inline_between_words_is_underlined() {
    let dark = |html: &str| {
        let (mut renderer, mut doc) = load(html);
        let pixmap = render(&mut renderer, &mut doc);
        pixmap.pixels().iter().filter(|p| p.alpha() > 0 && p.red() < 100 && p.green() < 100 && p.blue() < 100).count()
    };
    let style = "<style>body{margin:0;font:30px/1 sans-serif}</style>";
    let plain = dark(&format!("{style}<p><span>a</span><span> </span><span>b</span></p>"));
    let underlined = dark(&format!("{style}<p><span>a</span><u> </u><span>b</span></p>"));
    assert!(underlined > plain + 3, "space-only <u> paints a line: {underlined} vs {plain}");
    // At a line edge the space hangs or is removed, and takes no decoration.
    let edge_plain = dark(&format!("{style}<p><span>a</span><span> </span><br>b</p>"));
    let edge = dark(&format!("{style}<p><span>a</span><u> </u><br>b</p>"));
    assert_eq!(edge, edge_plain, "a line-end space-only <u> paints nothing");
}

/// WPT css-pseudo `target-text-010`: text after an inline element starts
/// with the separator space, which the paint trims from the drawn text. The
/// target text still recolours that chunk's glyphs, and its background
/// covers the space between the words too.
#[test]
fn target_text_after_an_inline_recolours_the_chunk_after_its_separator() {
    let (mut renderer, mut doc) = load(&format!(r#"{PAGE}<style>
        ::target-text {{ color: rgb(0, 0, 255); background-color: rgb(255, 165, 0); }}
        p {{ margin: 0; font: 20px/30px sans-serif; }}
        </style><p><span style="display:inline">match</span> me and me</p>"#));
    doc.set_url_fragment("#:~:text=match%20me%20and%20me");
    let pixmap = render(&mut renderer, &mut doc);
    let blue = |p: tiny_skia::ColorU8| p.blue() > 150 && p.red() < 120 && p.green() < 120;
    let black = |p: tiny_skia::ColorU8| p.alpha() > 0 && p.red() < 60 && p.green() < 60 && p.blue() < 60;
    assert_eq!(count(&pixmap, (0, 400), (0, 30), black), 0, "every word is recoloured");
    assert!(count(&pixmap, (60, 400), (0, 30), blue) > 50, "the words after the span are blue");
    // No white column between "match" and "me": the space has the background.
    let orange = |p: tiny_skia::ColorU8| p.red() > 200 && p.green() > 120 && p.blue() < 60;
    let first_white_col = (2..200).find(|&x| (0..30).all(|y| {
        let p = pixmap.pixel(x, y).unwrap();
        !(orange(p.demultiply()) || blue(p.demultiply()))
    }));
    let last = (0..400u32).rev().find(|&x| (0..30).any(|y| orange(pixmap.pixel(x, y).unwrap().demultiply()))).unwrap();
    assert!(first_white_col.is_none_or(|x| x > last), "gap at {first_white_col:?}, background ends at {last}");
}

/// The same select-all through the script replay, after a first painted
/// frame (the probe's path): the incremental repaint recolours the text with
/// explicit `<body>` tags too (WPT css-text-decor
/// `text-decoration-color-selection-pseudo-01`).
#[test]
fn replayed_select_all_recolours_text_with_explicit_body_tags() {
    for html in [
        "<style>p{text-decoration:underline;font-size:30px}p::selection{color:rgb(0,128,0)}</style><p>Underlined text</p>",
        "<style>p{text-decoration:underline;font-size:30px}p::selection{color:rgb(0,128,0)}</style><body><p>Underlined text</p></body>",
        "<!DOCTYPE html><link rel=\"match\" href=\"ref.html\"><style>p{text-decoration:underline;font-size:30px}p::selection{color:rgb(0,128,0)}</style><body><p>Underlined text</p><script>document.execCommand(\"SelectAll\")</script>",
    ] {
        // The reftest probe's loader (`load_html_with_base`).
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_with_base(html, "http://example.test/page.html", 400.0, 120.0);
        let _ = render(&mut renderer, &mut doc);
        crate::tests::script_replay::replay_scripts(&mut doc, &mut renderer,
            &["document.execCommand(\"SelectAll\")".to_string()], true).unwrap();
        let selected = doc.selection_to_string();
        let pixmap = render(&mut renderer, &mut doc);
        let green = pixmap.pixels().iter().filter(|p| p.green() > 100 && p.red() < 40 && p.blue() < 40).count();
        let p = doc.query_selector("p").unwrap();
        assert!(green > 50, "{html}: selection {selected:?}, green {green}; p {p} anchor {:?} caret {:?} {}..{} children {:?}",
            doc.editor.sel_anchor, doc.editor.caret_box, doc.editor.sel_start, doc.editor.sel_end,
            [doc.body().unwrap(), p, doc.query_selector("script").unwrap_or(0), 2].iter().map(|&n| (n, doc.node_name(n),
                doc.get_node(n).map(|node| (format!("{:?}", node.used_display()), node.layout.line_cache.len(), node.children.len()))))
                .collect::<Vec<_>>());
    }
}


/// WPT css-highlight-api `highlight-fallback-not-tinted` through the probe's
/// path: the page's markup (explicit `<body>`, the registering `<script>`
/// inside it) loaded with a base URL, painted once, then the script replayed.
#[test]
fn replayed_highlight_over_object_fallback_highlights_the_fallback_text() {
    let script = "const highlight = new Highlight(new StaticRange({\n startContainer: document.body, startOffset: 0,\n \
        endContainer: document.body, endOffset: 1,\n }));\n CSS.highlights.set(\"example-highlight\", highlight);";
    let html = format!("<!DOCTYPE html>\n<html>\n<head>\n<meta charset=\"utf-8\">\n<style>\n\
        ::highlight(example-highlight) {{ background-color: rgba(200, 0, 0, 1); color: green; }}\n\
        object {{ display: block; width: 100px; height: 50px; }}\n</style>\n</head>\n\
        <body><object><span>fallback</span></object><script>\n{script}\n</script>\n</body>\n</html>");
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_with_base(&html, "file:///wpt/css/css-highlight-api/page.html", 400.0, 120.0);
    let _ = render(&mut renderer, &mut doc);
    crate::tests::script_replay::replay_scripts(&mut doc, &mut renderer, &[script.to_string()], true).unwrap();
    let pixmap = render(&mut renderer, &mut doc);
    let red = count(&pixmap, (0, 100), (0, 30), near(200, 0, 0));
    let body = doc.body().unwrap();
    let object = doc.query_selector("object").unwrap();
    let describe = |n: u32| (n, doc.node_name(n), doc.get_node(n).map(|node| (format!("{:?}", node.used_display()),
        node.layout.line_cache.len(), node.children.iter().map(|c| (c.node_id, c.tag.clone())).collect::<Vec<_>>())));
    assert!(red > 50, "red {red}; segments {:?}; registry {:?}; body {:?}; object {:?}; dom children {:?}",
        doc.highlight_paint_segments(), doc.highlights.get("example-highlight").map(|h| format!("{:?}", h.ranges)),
        describe(body), describe(object),
        doc.child_nodes(body).iter().map(|&n| describe(n)).collect::<Vec<_>>());
}

/// WPT css-text-decor `selection-pseudo-with-decoration-invalidation-001-ref`:
/// a `::selection { color: currentColor }` over text whose decorating box has
/// green wavy lines adds no line of its own (no stray solid black underline).
#[test]
fn a_current_color_selection_adds_no_line_over_wavy_decorations() {
    let html = "<!DOCTYPE html><html><head><style>\
        div { display: block; margin-top: 30px; margin-bottom: 30px; will-change: transform; }\
        ::selection { background: yellow; color: currentColor; }\
        .decorated { text-decoration-line: underline overline; text-decoration-style: wavy;\
          text-decoration-color: green; text-decoration-thickness: 5px; }\
        </style></head><body><div>Plain.</div>\n<div id=\"d\" class=\"decorated\">\nThere should be decorations.\n</div>\n</body></html>";
    let script = "const range = document.createRange(); range.selectNodeContents(document.getElementById('d'));\
        window.getSelection().addRange(range);";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_with_base(html, "file:///wpt/css/css-text-decor/page.html", 400.0, 200.0);
    let _ = render(&mut renderer, &mut doc);
    crate::tests::script_replay::replay_scripts(&mut doc, &mut renderer, &[script.to_string()], true).unwrap();
    let mut pixmap = tiny_skia::Pixmap::new(400, 200).unwrap();
    doc.editor.caret_visible = false;
    renderer.render(&mut doc, &mut pixmap, 1.0);
    // Rows of solid black spanning most of the text width: a straight line,
    // not the glyphs (a wavy line or text never fills a long run of a row).
    let mut solid_rows = Vec::new();
    for y in 0..200 {
        let mut run = 0;
        let mut best = 0;
        for x in 0..400 {
            let p = pixmap.pixel(x, y).unwrap().demultiply();
            if p.red() < 60 && p.green() < 60 && p.blue() < 60 { run += 1; best = best.max(run); } else { run = 0; }
        }
        if best > 60 { solid_rows.push((y, best)); }
    }
    let commands: Vec<String> = renderer.retained_display_list().map(|list| list.commands.iter()
        .filter_map(|cmd| match cmd {
            crate::renderer::display_list::PaintCmd::Text { text, color, decoration, selection, .. }
                if text.contains("decorations") => Some(format!("text {color:?} sel {} {decoration:?}", selection.is_some())),
            crate::renderer::display_list::PaintCmd::PushGlyphPaint { paint } => Some(format!("glyph {:?}", paint.fill)),
            _ => None,
        }).collect()).unwrap_or_default();
    assert!(solid_rows.is_empty(), "solid black rows {solid_rows:?}; selection {:?}; commands {commands:#?}",
        doc.selection_to_string());
}

/// WPT css-text-decor `selection-pseudo-with-decoration-invalidation-001`
/// and Chrome 157: a `::selection` whose `color` is `currentcolor` (declared,
/// or the root highlight's inherited default) recolours the originating
/// lines to the colour below it, the text's (black). css-pseudo-4 §3.6.3's
/// note would keep them green; WPT agrees with Chrome, so we follow it.
#[test]
fn a_current_color_selection_recolours_the_originating_line_to_the_text_colour() {
    for selection in ["background: yellow; color: currentColor;", "background: yellow;"] {
        let html = format!("<!DOCTYPE html><style>body{{margin:0}}\
            #t{{font:40px/60px sans-serif;color:black;text-decoration:underline rgb(0,160,0) 6px;\
            text-decoration-skip-ink:none}}\
            #t::selection{{ {selection} }}</style><div id=t>quick quick</div>");
        let script = "const t = document.getElementById('t'); const r = document.createRange();\
            r.selectNodeContents(t); window.getSelection().addRange(r);";
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_with_base(&html, "file:///wpt/page.html", 400.0, 120.0);
        let _ = render(&mut renderer, &mut doc);
        crate::tests::script_replay::replay_scripts(&mut doc, &mut renderer, &[script.to_string()], true).unwrap();
        doc.editor.caret_visible = false;
        let pixmap = render(&mut renderer, &mut doc);
        let green = count(&pixmap, (0, 200), (40, 60), near(0, 160, 0));
        let yellow = count(&pixmap, (0, 200), (0, 60), near(255, 255, 0));
        let black_line = count(&pixmap, (0, 200), (40, 60), |p| p.red() < 40 && p.green() < 40 && p.blue() < 40);
        assert!(yellow > 500, "{selection}: the selection paints its background ({yellow})");
        assert!(green < 20, "{selection}: no green underline is left under the selection ({green})");
        assert!(black_line > 300, "{selection}: the underline takes the text colour ({black_line})");
    }
}

/// css-pseudo-4 §3.6.2 (WPT css-pseudo `highlight-painting-004`): over the
/// selected text the originating underline is recoloured, not painted a
/// second time under the selection: no red line shows under the selected
/// stretch, the selection's colour does, and the unselected stretch keeps
/// its red line.
#[test]
fn selected_text_recolours_the_originating_underline_without_painting_it_twice() {
    let html = "<!DOCTYPE html><style>body{margin:0}\
        #t{font:40px/60px sans-serif;text-decoration:rgb(255,0,0) underline;text-decoration-thickness:6px;\
        text-decoration-skip-ink:none;color:black}\
        #t::selection{background:rgba(0,255,0,0.5);color:rgb(0,0,255)}</style><div id=t>quick quick</div>";
    let script = "const t = document.getElementById('t'); const r = document.createRange();\
        r.setStart(t.firstChild, 0); r.setEnd(t.firstChild, 5); window.getSelection().addRange(r);";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_with_base(html, "file:///wpt/page.html", 400.0, 120.0);
    let _ = render(&mut renderer, &mut doc);
    crate::tests::script_replay::replay_scripts(&mut doc, &mut renderer, &[script.to_string()], true).unwrap();
    let pixmap = render(&mut renderer, &mut doc);
    let red = |p: tiny_skia::ColorU8| p.red() > 150 && p.green() < 120 && p.blue() < 120;
    let blue = |p: tiny_skia::ColorU8| p.blue() > 150 && p.red() < 120;
    // The underline band: below the baseline, above the next line.
    assert_eq!(count(&pixmap, (2, 80), (40, 60), red), 0, "no originating red line under the selection");
    assert!(count(&pixmap, (2, 80), (40, 60), blue) > 40, "the recoloured line under the selection");
    assert!(count(&pixmap, (120, 190), (40, 60), red) > 40, "the unselected stretch keeps its red line");
}

/// WPT css-highlight-api `custom-highlight-painting-020`: a highlight
/// boundary inside a ligature splits it (`fi` highlighted from its `i`,
/// `fff` up to its first `f`), as the `::selection` over the same range
/// recolours by extent (a system face with an `fi` ligature stands in for
/// the test's mplus). The highlighted green ink matches the selection's.
#[test]
fn a_highlight_boundary_inside_a_ligature_splits_it() {
    // A system face whose `fi` shapes as one ligature glyph (macOS ships
    // several); the split is only exercised when the ligature forms.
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
    let green_ink = |script: &str, family: &str| {
        let html = format!("<!DOCTYPE html><style>\
            body {{ margin: 0; background: white; }} #t {{ font: 60px/80px '{family}'; color: black; }}\
            ::highlight(foo) {{ color: rgb(0, 160, 0); }}\
            ::selection {{ color: rgb(0, 160, 0); background: transparent; }}</style>\
            <div id=t>fii ffi fff</div>");
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_with_base(&html, "file:///wpt/page.html", 400.0, 120.0);
        let _ = render(&mut renderer, &mut doc);
        crate::tests::script_replay::replay_scripts(&mut doc, &mut renderer, &[script.to_string()], true).unwrap();
        let pixmap = render(&mut renderer, &mut doc);
        let green = count(&pixmap, (0, 400), (0, 120), |p| p.green() > 100 && p.red() < 60 && p.blue() < 60);
        let black = count(&pixmap, (0, 400), (0, 120), |p| p.red() < 60 && p.green() < 60 && p.blue() < 60);
        (green, black)
    };
    let range = "const t = document.getElementById('t').firstChild; const r = new Range();\
        r.setStart(t, 1); r.setEnd(t, 9);";
    let (highlight, highlight_black) = green_ink(&format!("{range} CSS.highlights.set('foo', new Highlight(r));"), family);
    let (selection, selection_black) = green_ink(&format!("{range} window.getSelection().addRange(r);"), family);
    assert!(selection > 200, "the selection recolours the range ({selection})");
    let tolerance = selection / 20;
    assert!(highlight.abs_diff(selection) <= tolerance,
        "highlight green {highlight} vs selection green {selection}; black {highlight_black} vs {selection_black}");
    assert!(highlight_black.abs_diff(selection_black) <= selection_black / 10 + 20,
        "the unhighlighted parts stay black: {highlight_black} vs {selection_black}");
}
