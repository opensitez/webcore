//! Selection and highlight overlays in vertical writing modes (css-pseudo-4
//! §3, CSS Custom Highlight API): the overlays follow the turned line.
use crate::Renderer;
use crate::dom::highlight_registry::{Highlight, HighlightRange};
use crate::dom::range::RangeState;
use crate::types::{Color, Document, Rect};

fn border_rect(document: &Document, id: &str) -> Rect {
    document.get_node(document.get_element_by_id(id).unwrap()).unwrap().layout.border_rect
}

fn render(renderer: &mut Renderer, doc: &mut Document, width: u32, height: u32) -> tiny_skia::Pixmap {
    let mut pixmap = tiny_skia::Pixmap::new(width, height).unwrap();
    doc.editor.caret_visible = false;
    renderer.render(doc, &mut pixmap, 1.0);
    pixmap
}

fn pixel(pixmap: &tiny_skia::Pixmap, x: f32, y: f32) -> Option<tiny_skia::ColorU8> {
    pixmap.pixel(x as u32, y as u32).map(|p| p.demultiply())
}

fn is_yellow(p: tiny_skia::ColorU8) -> bool { p.red() > 200 && p.green() > 200 && p.blue() < 80 }
fn is_red(p: tiny_skia::ColorU8) -> bool { p.red() > 200 && p.green() < 80 && p.blue() < 80 }

/// WPT css-pseudo `active-selection-031`: `selectNodeContents` of a block
/// holding only floats (and the white space between them) selects every
/// float's text, and the selection paints in each vertical writing mode
/// and text orientation.
#[test]
fn selecting_the_contents_of_a_block_of_vertical_floats_paints_every_float() {
    let html = "<!doctype html><style>body{margin:8px;background:white}\
        #test{overflow:hidden;width:300px;height:325px}\
        div>div{color:red;float:left;font:25px/1 monospace;margin-left:16px}\
        .vrl{writing-mode:vertical-rl}.vlr{writing-mode:vertical-lr}\
        .mixed{text-orientation:mixed}.sideways{text-orientation:sideways}.upright{text-orientation:upright}\
        div::selection{background-color:yellow;color:green}</style>\
        <p>Lead</p>\
        <div id=test>\n\n  <div id=a class='vrl mixed'>Selected Text</div>\n\n\
        <div id=b class='vrl sideways'>Selected Text</div>\n\n\
        <div id=c class='vrl upright'>Selected Text</div>\n\n\
        <div id=d class='vlr mixed'>Selected Text</div>\n\n\
        <div id=e class='vlr sideways'>Selected Text</div>\n\n\
        <div id=f class='vlr upright'>Selected Text</div>\n\n</div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 800.0, 600.0);
    let test = doc.get_element_by_id("test").unwrap();
    assert!(doc.selection_select_all_children(test));
    let segments = doc.editor.selection_segments(&doc.root);
    let ids: Vec<u32> = ["a", "b", "c", "d", "e", "f"].iter().map(|id| doc.get_element_by_id(id).unwrap()).collect();
    for id in &ids {
        assert!(segments.iter().any(|&(owner, start, end)| owner == *id && start == 0 && end == 13),
            "float {id} is selected whole: {segments:?}");
    }
    let pixmap = render(&mut renderer, &mut doc, 800, 600);
    for id in ["a", "b", "c", "d", "e", "f"] {
        let r = border_rect(&doc, id);
        assert!(r.w >= 25.0 && r.h >= 100.0, "#{id} is a vertical float: {r:?}");
        let mut yellow = 0;
        let mut red = 0;
        for y in (r.y as u32 + 1)..(r.bottom() as u32 - 1) {
            for x in (r.x as u32)..(r.right() as u32) {
                let Some(p) = pixel(&pixmap, x as f32, y as f32) else { continue };
                if is_yellow(p) { yellow += 1; }
                if is_red(p) { red += 1; }
            }
        }
        assert!(yellow > 100 && red == 0, "#{id} {r:?}: {yellow} yellow pixels, {red} red");
    }
}

/// WPT css-highlight-api `custom-highlight-painting-vertical-writing-mode-001`:
/// the stretches of one highlight over adjacent chunks of a vertical-lr line
/// at a fractional physical offset meet without a seam, because each
/// stretch snaps to physical pixels through the line's paint transform.
#[test]
fn vertical_highlight_stretches_meet_without_seams() {
    for mode in ["vertical-lr", "vertical-rl", "sideways-lr", "sideways-rl"] {
        let html = format!("<!doctype html><style>body{{margin:0;background:white}}#pad{{height:10.5px}}\
            #v{{writing-mode:{mode};font:20px/1 monospace;color:black}}\
            ::highlight(h){{background-color:yellow}}</style>\
            <div id=pad></div><div id=v><span id=a>One </span><span id=b>two </span><span>three</span></div>");
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp(&html, 400.0, 300.0);
        let (a, b) = (doc.child_nodes(doc.get_element_by_id("a").unwrap())[0],
            doc.child_nodes(doc.get_element_by_id("b").unwrap())[0]);
        doc.highlights.set("h", Highlight::new(vec![HighlightRange::Static(RangeState {
            start_container: a, start_offset: 0, end_container: b, end_offset: 4 })]));
        let pixmap = render(&mut renderer, &mut doc, 400, 300);
        let r = border_rect(&doc, "v");
        // Rows of the line's column holding yellow, from the first to the last.
        let rows: Vec<bool> = (r.y as u32..r.bottom().ceil() as u32).map(|y| (r.x as u32..r.right().ceil() as u32)
            .any(|x| pixel(&pixmap, x as f32, y as f32).is_some_and(is_yellow))).collect();
        let first = rows.iter().position(|&yellow| yellow).expect("a highlighted stretch");
        let last = rows.iter().rposition(|&yellow| yellow).unwrap();
        assert!(last - first > 60, "{mode}: the highlight spans two chunks: rows {first}..={last}");
        let gaps: Vec<usize> = (first..=last).filter(|&row| !rows[row]).collect();
        assert!(gaps.is_empty(), "{mode}: rows without highlight between the stretches: {gaps:?}");
    }
}

/// WPT css-highlight-api `custom-highlight-logical-metrics-002`: a
/// `::highlight()` style's logical viewport units follow the originating
/// element's writing mode (`1svi` of a vertical-lr element is 1% of the
/// viewport height), as the other pseudo styles' do.
#[test]
fn custom_highlight_logical_viewport_units_follow_the_elements_writing_mode() {
    let html = "<!doctype html><style>body{margin:0}#v{writing-mode:vertical-lr;font:20px/3 monospace;width:100px;height:200px}\
        ::highlight(h){text-decoration-line:underline;text-decoration-color:green;text-decoration-thickness:1svi}</style>\
        <div id=v>With viewport size</div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 800.0, 600.0);
    let text = doc.child_nodes(doc.get_element_by_id("v").unwrap())[0];
    doc.highlights.set("h", Highlight::new(vec![HighlightRange::Static(RangeState {
        start_container: text, start_offset: 0, end_container: text, end_offset: 18 })]));
    let _ = render(&mut renderer, &mut doc, 800, 600);
    let thicknesses: Vec<f32> = renderer.dynamic_bitmap_commands_for_test().commands.iter().filter_map(|command| match command {
        crate::renderer::display_list::PaintCmd::Text { decoration, .. }
            if decoration.underline && decoration.color == Color::rgb(0, 128, 0) => Some(decoration.thickness),
        _ => None,
    }).collect();
    assert!(!thicknesses.is_empty() && thicknesses.iter().all(|t| (t - 6.0).abs() < 0.01),
        "1svi of a vertical-lr element is 6px in an 800x600 viewport: {thicknesses:?}");
}

/// WPT css-pseudo `active-selection-057`: selecting a `white-space: pre`
/// block holding only preserved line breaks paints no `::selection`
/// background, since a line break has no advance to coat; the same
/// selection over text does paint (the mapping that puts the block's text
/// into the selection is the one `active-selection-031` relies on).
#[test]
fn a_selection_over_preserved_line_breaks_alone_paints_nothing() {
    for (text, expect_red) in [("&#10;&#10;", false), ("ab&#10;", true)] {
        let html = format!("<!doctype html><style>body{{margin:0;background:white}}\
            #t{{font:100px/1 monospace;white-space:pre;height:300px}}#t::selection{{background-color:red}}</style>\
            <div id=test><div id=t>{text}</div></div>");
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp(&html, 400.0, 400.0);
        let test = doc.get_element_by_id("test").unwrap();
        assert!(doc.selection_select_all_children(test));
        let pixmap = render(&mut renderer, &mut doc, 400, 400);
        let red = (0..400u32).flat_map(|y| (0..400u32).map(move |x| (x, y)))
            .filter(|&(x, y)| pixel(&pixmap, x as f32, y as f32).is_some_and(is_red)).count();
        assert_eq!(red > 100, expect_red, "{text:?}: {red} red pixels");
    }
}
