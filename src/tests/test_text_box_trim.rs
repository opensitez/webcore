//! css-inline-3 §4 `text-box-trim`, `text-box-edge` and `text-box`.
//!
//! Parsing and serialization cases are WPT
//! `css-inline/text-box-trim/parsing/*` (testharness tests the reftest probe
//! cannot run), copied as tables. Layout cases use Ahem (ascent 0.8em,
//! descent 0.2em) and BaselineDiagnosticAlphabeticZero (x-height 0.25em,
//! alphabetic baseline at the em-box bottom minus 0.2em).

use crate::renderer::Renderer;
use crate::types::{Document, Rect};

fn wpt() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt")
}

fn renderer() -> Renderer {
    let mut fonts = webcanvas::fonts::new_font_system();
    let _ = fonts.db_mut().load_font_file(wpt().join("fonts/Ahem.ttf"));
    let _ = fonts.db_mut().load_font_file(wpt().join("fonts/baseline-diagnostic/BaselineDiagnosticAlphabeticZero.ttf"));
    Renderer::from_font_system(fonts)
}

fn load(renderer: &mut Renderer, body: &str) -> Document {
    renderer.load_html(&format!("<!doctype html><style>body{{margin:0}}</style>{body}"), 800.0)
}

fn rect(doc: &Document, id: &str) -> Rect {
    doc.get_box_by_id(doc.get_element_by_id(id).unwrap()).unwrap().layout.border_rect
}

fn first_line(doc: &Document, id: &str) -> (f32, f32, f32) {
    let node = doc.get_box_by_id(doc.get_element_by_id(id).unwrap()).unwrap();
    let line = &node.layout.line_cache[0];
    (line.y, line.ascent, line.height)
}

fn computed(doc: &mut Document, id: &str, property: &str) -> String {
    doc.computed_style_property(doc.get_element_by_id(id).unwrap(), property)
}

const EDGE_VALUES: &[(&str, &str)] = &[
    ("auto", "auto"), ("text", "text"), ("ideographic", "ideographic"), ("ideographic-ink", "ideographic-ink"),
    ("cap", "cap"), ("ex", "ex"), ("alphabetic", "alphabetic"),
    ("text text", "text"), ("text ideographic", "text ideographic"), ("text ideographic-ink", "text ideographic-ink"),
    ("cap alphabetic", "cap alphabetic"), ("cap ideographic", "cap ideographic"),
    ("cap ideographic-ink", "cap ideographic-ink"), ("ex alphabetic", "ex alphabetic"),
    ("ex ideographic", "ex ideographic"), ("ex ideographic-ink", "ex ideographic-ink"),
    ("ideographic text", "ideographic text"), ("ideographic alphabetic", "ideographic alphabetic"),
    ("ideographic ideographic", "ideographic"), ("ideographic ideographic-ink", "ideographic ideographic-ink"),
    ("ideographic-ink text", "ideographic-ink text"), ("ideographic-ink alphabetic", "ideographic-ink alphabetic"),
    ("ideographic-ink ideographic", "ideographic-ink ideographic"),
    ("ideographic-ink ideographic-ink", "ideographic-ink"),
    ("cap text", "cap"), ("ex text", "ex"), ("text alphabetic", "alphabetic"),
];

const EDGE_INVALID: &[&str] = &["none", "normal", "leading", "auto leading", "leading auto", "normal text",
    "text none", "leading leading", "leading text", "leading cap", "leading ex", "leading ideographic",
    "leading ideographic-ink", "text leading", "cap leading", "ex leading", "ideographic leading",
    "ideographic-ink leading", "alphabetic text", "text cap", "text ex", "auto auto", "auto text", "text auto",
    "text text text"];

const BOX_VALUES: &[(&str, &str)] = &[
    ("normal", "normal"), ("none", "normal"), ("none auto", "normal"), ("auto none", "normal"),
    ("auto", "trim-both"), ("trim-start", "trim-start"), ("trim-end", "trim-end"), ("trim-both", "trim-both"),
    ("text", "text"), ("ideographic", "ideographic"), ("cap alphabetic", "cap alphabetic"),
    ("text alphabetic", "alphabetic"), ("trim-start auto", "trim-start"), ("trim-both auto", "trim-both"),
    ("auto trim-both", "trim-both"), ("none text", "none text"), ("text text none", "none text"),
    ("none cap text", "none cap"), ("cap alphabetic none", "none cap alphabetic"),
    ("ideographic none", "none ideographic"), ("trim-both text", "text"), ("trim-start text", "trim-start text"),
    ("text text trim-both", "text"), ("text text trim-end", "trim-end text"),
    ("cap alphabetic trim-start", "trim-start cap alphabetic"), ("trim-start cap alphabetic", "trim-start cap alphabetic"),
    ("trim-both cap alphabetic", "cap alphabetic"), ("trim-start ideographic ideographic", "trim-start ideographic"),
    ("trim-start ideographic-ink ideographic-ink", "trim-start ideographic-ink"),
    ("trim-end cap text", "trim-end cap"), ("trim-end ex text", "trim-end ex"),
    ("trim-end text alphabetic", "trim-end alphabetic"), ("cap text trim-end", "trim-end cap"),
    ("ex text trim-end", "trim-end ex"), ("text alphabetic trim-end", "trim-end alphabetic"),
    ("cap text trim-both", "cap"), ("ex text trim-both", "ex"), ("text alphabetic trim-both", "alphabetic"),
];

const BOX_INVALID: &[&str] = &["em", "leading", "trim-both leading", "normal normal", "normal none", "auto normal",
    "auto auto", "none none", "normal text", "text normal", "text cap", "text ex", "alphabetic text",
    "alphabetic cap", "cap none alphabetic", "cap trim-both alphabetic", "text none text", "text trim-both text"];

#[test]
fn text_box_properties_validate_like_wpt() {
    use crate::css::parser::declaration_is_valid as valid;
    for (value, _) in EDGE_VALUES { assert!(valid("text-box-edge", value), "text-box-edge: {value}"); }
    for value in EDGE_INVALID { assert!(!valid("text-box-edge", value), "text-box-edge: {value}"); }
    for (value, _) in BOX_VALUES { assert!(valid("text-box", value), "text-box: {value}"); }
    for value in BOX_INVALID { assert!(!valid("text-box", value), "text-box: {value}"); }
    for value in ["none", "trim-start", "trim-end", "trim-both"] { assert!(valid("text-box-trim", value), "{value}"); }
    for value in ["trim-start trim-end", "auto", "normal", "start", "end", "both"] {
        assert!(!valid("text-box-trim", value), "text-box-trim: {value}");
    }
}

#[test]
fn text_box_computed_values_serialize_like_wpt() {
    let mut r = renderer();
    let mut body = String::new();
    for (index, (value, _)) in EDGE_VALUES.iter().enumerate() {
        body.push_str(&format!("<div id=e{index} style='text-box-edge:{value}'></div>"));
    }
    for (index, (value, _)) in BOX_VALUES.iter().enumerate() {
        body.push_str(&format!("<div id=b{index} style='text-box:{value}'></div>"));
    }
    for value in ["none", "trim-start", "trim-end", "trim-both"] {
        body.push_str(&format!("<div id=t-{value} style='text-box-trim:{value}'></div>"));
    }
    let mut doc = load(&mut r, &body);
    for (index, (value, expected)) in EDGE_VALUES.iter().enumerate() {
        assert_eq!(computed(&mut doc, &format!("e{index}"), "text-box-edge"), *expected, "text-box-edge: {value}");
    }
    for (index, (value, expected)) in BOX_VALUES.iter().enumerate() {
        assert_eq!(computed(&mut doc, &format!("b{index}"), "text-box"), *expected, "text-box: {value}");
    }
    for value in ["none", "trim-start", "trim-end", "trim-both"] {
        assert_eq!(computed(&mut doc, &format!("t-{value}"), "text-box-trim"), value);
    }
}

#[test]
fn text_box_edge_inherits_and_text_box_trim_does_not() {
    let mut r = renderer();
    let mut doc = load(&mut r, "<div id=p style='text-box-trim:trim-start;text-box-edge:cap alphabetic'>\
        <div id=c></div></div><div id=s></div><style>@supports (text-box: trim-both ex) { #s { display: none } }</style>");
    assert_eq!(computed(&mut doc, "c", "text-box-edge"), "cap alphabetic");
    assert_eq!(computed(&mut doc, "c", "text-box-trim"), "none");
    assert_eq!(computed(&mut doc, "p", "text-box"), "trim-start cap alphabetic");
    assert_eq!(computed(&mut doc, "s", "display"), "none", "@supports knows the shorthand");
}

#[test]
fn text_box_shorthand_cssom_expands_to_its_longhands() {
    let mut doc = crate::parse_html("<div id=t style=\"text-box: ex text\"></div>");
    let id = doc.get_element_by_id("t").unwrap();
    assert_eq!(doc.get_style_property(id, "text-box-trim").unwrap_or_default(), "trim-both");
    assert_eq!(doc.get_style_property(id, "text-box-edge").unwrap_or_default(), "ex");
    assert_eq!(doc.get_style_property(id, "text-box").unwrap_or_default(), "ex");
    for (value, trim, edge) in [("normal", "none", "auto"), ("none", "none", "auto"), ("trim-start", "trim-start", "auto"),
        ("cap", "trim-both", "cap"), ("trim-end alphabetic", "trim-end", "alphabetic")] {
        doc.set_style_property(id, "text-box", value);
        assert_eq!(doc.get_style_property(id, "text-box-trim").unwrap_or_default(), trim, "{value}");
        assert_eq!(doc.get_style_property(id, "text-box-edge").unwrap_or_default(), edge, "{value}");
    }
}

/// `font: 20px/60px Ahem`: each line has 20px of half-leading on each side.
/// Trimming both ends of two lines leaves 120 - 40.
#[test]
fn trim_both_removes_the_first_and_last_half_leading() {
    let mut r = renderer();
    let doc = load(&mut r, "<div id=a style='font:20px/60px Ahem;text-box-trim:trim-both'>xxxx<br>xxxx</div>\
        <div id=b style='font:20px/60px Ahem'>xxxx<br>xxxx</div>");
    let (a, b) = (rect(&doc, "a"), rect(&doc, "b"));
    assert_eq!(b.h, 120.0);
    assert_eq!(a.h, 80.0);
    assert_eq!(rect(&doc, "b").y, a.bottom(), "the next block follows the trimmed height");
    let (y, ascent, height) = first_line(&doc, "a");
    assert_eq!((y, ascent, height), (a.y, 16.0, 40.0), "the first line's text starts at the box top");
    let node = doc.get_box_by_id(doc.get_element_by_id("a").unwrap()).unwrap();
    let last = &node.layout.line_cache[1];
    assert_eq!((last.y, last.height), (a.y + 40.0, 40.0));
}

#[test]
fn trim_start_and_trim_end_alone() {
    let mut r = renderer();
    let doc = load(&mut r, "<div id=s style='font:20px/60px Ahem;text-box-trim:trim-start'>x</div>\
        <div id=e style='font:20px/60px Ahem;text-box-trim:trim-end'>x</div>");
    assert_eq!(rect(&doc, "s").h, 40.0);
    assert_eq!(first_line(&doc, "s").1, 16.0);
    assert_eq!(rect(&doc, "e").h, 40.0);
    assert_eq!(first_line(&doc, "e").1, 36.0, "the baseline stays");
}

/// The first and last formatted lines are in descendants without
/// intervening border or padding; each box on the way shrinks.
#[test]
fn trim_reaches_lines_in_descendant_blocks() {
    let mut r = renderer();
    let doc = load(&mut r, "<div id=o style='font:20px/60px Ahem;text-box-trim:trim-both'>\
        <div id=i1>x</div><div id=i2 style='display:flow-root'>x</div></div>");
    assert_eq!(rect(&doc, "i1").h, 40.0);
    assert_eq!(rect(&doc, "i2").h, 40.0);
    assert_eq!(rect(&doc, "i2").y, rect(&doc, "i1").bottom(), "the later sibling moves up");
    assert_eq!(rect(&doc, "o").h, 80.0);
    let doc = load(&mut r, "<div id=o style='font:20px/60px Ahem;text-box-trim:trim-both'>\
        <div id=i style='border:10px solid'>x</div></div>");
    assert_eq!(rect(&doc, "i").h, 80.0, "a border stops the trim");
    assert_eq!(rect(&doc, "o").h, 80.0);
}

/// A definite height keeps its size; only the content moves (WPT
/// `text-box-trim-height-001`).
#[test]
fn trim_keeps_definite_and_clamped_heights() {
    let mut r = renderer();
    let doc = load(&mut r, "<div id=h style='font:20px/60px Ahem;text-box-trim:trim-both;height:50px'>x</div>\
        <div id=min style='font:20px/60px Ahem;text-box-trim:trim-both;min-height:30px'>x</div>\
        <div id=max style='font:20px/60px Ahem;text-box-trim:trim-both;max-height:10px'>x</div>");
    assert_eq!(rect(&doc, "h").h, 50.0);
    assert_eq!(first_line(&doc, "h").1, 16.0);
    assert_eq!(rect(&doc, "min").h, 30.0);
    assert_eq!(rect(&doc, "max").h, 10.0);
}

/// `text-box-edge: ex alphabetic` on BaselineDiagnosticAlphabeticZero
/// (x-height 0.25em): at 100px/2 the box is the x-height, 25px.
#[test]
fn trim_to_ex_and_alphabetic_edges() {
    let mut r = renderer();
    let doc = load(&mut r, "<div id=a style='font:100px/2 BaselineDiagnosticAlphabeticZero;\
        text-box:trim-both ex alphabetic'>x</div>");
    assert!((rect(&doc, "a").h - 25.0).abs() < 0.6, "{:?}", rect(&doc, "a"));
}

/// The nested holder's own `text-box-edge` names the edges (WPT
/// `text-box-trim-not-ignore-nested-text-box-edge`).
#[test]
fn the_line_holder_text_box_edge_wins() {
    let mut r = renderer();
    let doc = load(&mut r, "<div id=o style='font:20px/60px Ahem;text-box-trim:trim-both;text-box-edge:ex alphabetic'>\
        <div id=i style='text-box-edge:auto'>x</div></div>");
    assert_eq!(rect(&doc, "o").h, 20.0);
}

/// Layout again, including after the trim is removed, never trims twice
/// nor keeps a stale trim.
#[test]
fn relayout_is_idempotent_and_removing_the_trim_restores() {
    let mut r = renderer();
    let mut doc = load(&mut r, "<div id=o style='font:20px/60px Ahem;text-box-trim:trim-both'>\
        <div><div id=i>x</div></div></div><div id=after>y</div>");
    assert_eq!(rect(&doc, "o").h, 20.0);
    let after = doc.get_element_by_id("after").unwrap();
    doc.set_style_property(after, "color", "red");
    r.layout_engine().layout(&mut doc, 800.0);
    assert_eq!(rect(&doc, "o").h, 20.0);
    assert_eq!(first_line(&doc, "i").1, 16.0);
    doc.set_style_property(after, "width", "300px");
    doc.update_computed_style(r.layout_engine());
    assert_eq!(rect(&doc, "o").h, 20.0);
    let o = doc.get_element_by_id("o").unwrap();
    let flags = |doc: &Document| {
        let o = doc.get_box_by_id(doc.get_element_by_id("o").unwrap()).unwrap();
        let middle = o.children.iter().find(|c| c.tag == "div").unwrap();
        let i = doc.get_box_by_id(doc.get_element_by_id("i").unwrap()).unwrap();
        (o.layout.layout_dirty, o.style.rare().text_box_trim, middle.layout.laid_out_beside_floats,
            i.layout.laid_out_beside_floats, middle.layout.border_rect.h)
    };
    assert!(flags(&doc).2 && flags(&doc).3, "trimmed descendants are marked");
    doc.set_style_property(o, "text-box-trim", "none");
    doc.update_computed_style(r.layout_engine());
    let trim = computed(&mut doc, "o", "text-box-trim");
    assert_eq!(rect(&doc, "o").h, 60.0, "o is {trim}, i {:?} line {:?} flags {:?}", rect(&doc, "i"), first_line(&doc, "i"),
        flags(&doc));
    assert_eq!(first_line(&doc, "i").1, 36.0);
    assert!(!flags(&doc).2 && !flags(&doc).3, "untrimmed descendants return to the fast paths");
    doc.set_style_property(o, "text-box-trim", "trim-start");
    doc.update_computed_style(r.layout_engine());
    assert_eq!(rect(&doc, "o").h, 40.0);
}

/// A trimmed inline box paints a smaller content area but leaves line
/// layout alone (WPT `text-box-trim-inline-box-001`/`-003`).
#[test]
fn trimmed_inline_box_keeps_the_line_and_trims_its_fragments() {
    let mut r = renderer();
    let doc = load(&mut r, "<div id=d style='font:20px/60px Ahem;width:100px'>\
        <span id=s style='text-box:trim-both ex alphabetic'>xxx xxx</span></div>\
        <div id=p style='font:20px/60px Ahem;width:100px'><span>xxx xxx</span></div>");
    assert_eq!(rect(&doc, "d").h, rect(&doc, "p").h, "line heights unchanged");
    let span = doc.get_box_by_id(doc.get_element_by_id("s").unwrap()).unwrap();
    assert_eq!(span.layout.box_fragments.len(), 2);
    for fragment in &span.layout.box_fragments {
        // Ahem's x-height and baseline: 16px ascent, so the area is
        // baseline-ex .. baseline.
        assert!(fragment.h > 0.0 && fragment.h < 20.0, "{fragment:?}");
    }
    let d = doc.get_box_by_id(doc.get_element_by_id("d").unwrap()).unwrap();
    let line = &d.layout.line_cache[0];
    assert_eq!(span.layout.box_fragments[0].bottom(), line.y + line.ascent, "trimmed to the alphabetic baseline");
}

/// A start trim moves an absolutely positioned box placed at its static
/// position with the content, and leaves one with a `top` inset alone.
#[test]
fn trim_start_moves_abspos_static_positions() {
    let mut r = renderer();
    let doc = load(&mut r, "<div id=o style='position:relative;font:20px/60px Ahem;text-box-trim:trim-start'>x\
        <div id=s style='position:absolute;width:5px;height:5px'></div>\
        <div id=t style='position:absolute;top:7px;width:5px;height:5px'></div></div>");
    assert_eq!(rect(&doc, "o").h, 40.0);
    // Untrimmed, the static position is below the 60px line; trimmed, 20px higher.
    assert_eq!(rect(&doc, "s").y, 40.0, "{:?}", rect(&doc, "s"));
    assert_eq!(rect(&doc, "t").y, 7.0);
}

const DIAG: &str = "font:100px/2 BaselineDiagnosticAlphabeticZero";

/// In vertical-rl the block-start side is the line-over side; in
/// vertical-lr it is the line-under side, so `trim-start` there trims to
/// the under edge (WPT `text-box-trim-start-001` `vrl`/`vlr` variants).
/// A 200px line of the 100px font (ascent 80, descent 20) has 50px of
/// half-leading on each side.
#[test]
fn vertical_trim_start_uses_the_block_start_edge() {
    let mut r = renderer();
    for (mode, edge, width) in [("vertical-rl", "text", 150.0), ("vertical-lr", "text", 150.0),
        ("vertical-rl", "text alphabetic", 150.0), ("vertical-lr", "text alphabetic", 130.0)]
    {
        let doc = load(&mut r, &format!("<div style='writing-mode:{mode}'><div id=t style='{DIAG};\
            text-box-trim:trim-start;text-box-edge:{edge}'>x</div><div id=u style='{DIAG}'>x</div></div>"));
        let (t, u) = (rect(&doc, "t"), rect(&doc, "u"));
        assert!((t.w - width).abs() < 0.6, "{mode} {edge}: {t:?}");
        assert!((u.w - 200.0).abs() < 0.6, "{mode} {edge}: {u:?}");
        // The next block follows the trimmed one along the block axis.
        let gap = if mode == "vertical-rl" { t.x - u.right() } else { u.x - t.right() };
        assert!(gap.abs() < 0.6, "{mode} {edge}: {t:?} {u:?}");
    }
}

/// `trim-end` in vertical-lr trims the last line's over side (the right).
#[test]
fn vertical_lr_trim_end_uses_the_over_edge() {
    let mut r = renderer();
    let doc = load(&mut r, &format!("<div style='writing-mode:vertical-lr'><div id=t style='{DIAG};\
        text-box-trim:trim-end;text-box-edge:cap alphabetic'>x</div></div>"));
    // Over side: 50 half-leading + 80 ascent - 55 cap height = 75.
    assert!((rect(&doc, "t").w - 125.0).abs() < 0.6, "{:?}", rect(&doc, "t"));
}

/// `align-content: unsafe end` with a definite, min- or max-clamped height:
/// the trimmed content (the 80px over the alphabetic baseline) ends at the
/// content box's end, overflowing it when it is shorter (WPT
/// `text-box-trim-height-002`).
#[test]
fn trimmed_content_aligns_to_the_end_once() {
    let mut r = renderer();
    for (sizing, top) in [("height:120px", 40.0), ("min-height:120px", 40.0), ("max-height:10px", -70.0)] {
        let doc = load(&mut r, &format!("<div id=t style='{DIAG};text-box-trim:trim-both;\
            text-box-edge:text alphabetic;align-content:unsafe end;{sizing}'>x</div>"));
        let node = doc.get_box_by_id(doc.get_element_by_id("t").unwrap()).unwrap();
        let line = &node.layout.line_cache[0];
        let over = line.y + line.ascent - 80.0 - node.layout.content_rect.y;
        assert!((over - top).abs() < 0.6, "{sizing}: text over edge at {over}, line {line:?}");
    }
}

/// The ideographic edges come from the font's BASE table (`idtp` 0.75em
/// and `ideo` -0.05em; ink `icft` 0.65em and `icfb` 0.05em), not the em
/// box (WPT `text-box-trim-start-001-ideographic*`).
#[test]
fn ideographic_edges_come_from_the_base_table() {
    let mut r = renderer();
    for (edge, height) in [("ideographic", 80.0), ("ideographic-ink", 60.0)] {
        let doc = load(&mut r, &format!("<div id=t style='{DIAG};text-box:trim-both {edge}'>x</div>"));
        assert!((rect(&doc, "t").h - height).abs() < 0.6, "{edge}: {:?}", rect(&doc, "t"));
    }
}

/// An absolutely positioned `::before` keeps a vertical flow in logical
/// axes, and a positioned inline is the containing block of its
/// out-of-flow descendants there (WPT `text-box-trim-inline-box-001-ref`).
#[test]
fn vertical_flow_takes_abspos_generated_boxes_and_inline_containing_blocks() {
    let mut r = renderer();
    let doc = load(&mut r, "<style>#s::before{content:'';position:absolute;inset:0}</style>\
        <div id=d style='writing-mode:vertical-rl;font:20px/1 Ahem'>\
        <span id=s style='position:relative'>xx<b id=b style='position:absolute;inset:0'></b></span></div>");
    let d = doc.get_box_by_id(doc.get_element_by_id("d").unwrap()).unwrap();
    assert!(d.layout.inline_flow_geometry().is_some(), "laid out as a vertical flow");
    let s = doc.get_box_by_id(doc.get_element_by_id("s").unwrap()).unwrap();
    assert_eq!(rect(&doc, "b"), s.layout.padding_rect);
    assert!((rect(&doc, "b").h - 40.0).abs() < 0.6, "{:?}", rect(&doc, "b"));
}

/// An outside marker keeps its baseline on the trimmed first line's (WPT
/// `text-box-trim-list-001`): paint centres it in its own line height from
/// the line top, so it moves up by what the start trim took above the
/// baseline (the 25px half-leading of a 50px/2 Ahem line), also when the
/// line is in a nested list item; untrimmed items do not move.
#[test]
fn outside_markers_follow_the_trimmed_first_line() {
    let mut r = renderer();
    for (body, shift) in [
        ("<ul style='margin:0;padding:0;font:50px/2 Ahem;list-style-type:\"X\"'>\
            <li id=l style='text-box-trim:trim-both'><span>X</span></li></ul>", -25.0),
        ("<ul style='margin:0;padding:0;font:50px/2 Ahem;text-box-trim:trim-both'>\
            <li id=l style='text-box-trim:trim-both'><ul style='margin:0;padding:0;text-box-trim:trim-both'>\
            <li style='text-box-trim:trim-both'>X</li></ul></li></ul>", -25.0),
        ("<ul style='margin:0;padding:0;font:50px/2 Ahem'><li id=l><span style='font-size:80px'>X</span></li></ul>", 0.0),
    ] {
        let doc = load(&mut r, body);
        let li = doc.find_webcore(doc.get_element_by_id("l").unwrap()).unwrap();
        let got = crate::layout::text_box_trim::marker_baseline_shift(li);
        assert!((got - shift).abs() < 0.6, "{body}: {got}");
    }
}

/// The generated box adds no scrollable overflow past its placed box: the
/// root stays unscrollable (WPT `text-box-trim-inline-box-001-ref` `vrl`
/// variants showed a scrollbar).
#[test]
fn vertical_abspos_generated_box_adds_no_overflow() {
    let mut r = renderer();
    let doc = load(&mut r, "<style>html{writing-mode:vertical-rl}#s::before{content:'';position:absolute;inset:0}</style>\
        <div id=d style='font:20px/1 Ahem'><span id=s style='position:relative'>xx</span></div>");
    let extents = |node: &crate::types::WebCore| (node.tag.clone(), node.layout.scroll_width, node.layout.scroll_height,
        node.layout.border_rect);
    let mut seen = Vec::new();
    fn walk(node: &crate::types::WebCore, depth: usize, out: &mut Vec<String>,
        f: &dyn Fn(&crate::types::WebCore) -> (String, f32, f32, Rect)) {
        out.push(format!("{}{:?}", " ".repeat(depth), f(node)));
        for child in &node.children { walk(child, depth + 1, out, f); }
    }
    walk(&doc.root, 0, &mut seen, &extents);
    let html = doc.root.children.iter().find(|c| c.tag == "html").unwrap_or(&doc.root);
    assert!(html.layout.scroll_height <= 700.5 && html.layout.scroll_width <= 800.5, "{}", seen.join("\n"));
}

/// The room the line formatter keeps for ruby annotations past the root
/// inline box goes with the trimmed side (WPT `text-box-trim-ruby-end-001`;
/// Chrome 156: 40px for both boxes).
#[test]
fn trim_removes_ruby_annotation_room() {
    let mut r = renderer();
    let doc = load(&mut r, "<div id=e style='font:40px/1 Ahem;ruby-position:under;text-box-trim:trim-end;\
        text-box-edge:text'>A <ruby>BASE<rt>RUBY</rt></ruby> B</div>\
        <div id=s style='font:40px/1 Ahem;text-box-trim:trim-start;text-box-edge:text'>A <ruby>BASE<rt>RUBY</rt></ruby> B</div>");
    assert!((rect(&doc, "e").h - 40.0).abs() < 0.6, "{:?}", rect(&doc, "e"));
    assert!((rect(&doc, "s").h - 40.0).abs() < 0.6, "{:?}", rect(&doc, "s"));
    assert!((first_line(&doc, "s").0 - rect(&doc, "s").y).abs() < 0.6, "{:?}", first_line(&doc, "s"));
}

/// `line-clamp: auto` under a height limit keeps the lines that fit once
/// the last kept one is trimmed as the last formatted line, whether the
/// lines are the box's own or in blocks split out of inline boxes (WPT
/// `text-box-trim-line-clamp-auto-001`, `-block-in-inline-001`): three
/// 100px lines, the last trimmed by 25px, fit `max-height: 285px`.
#[test]
fn height_clamp_counts_the_trimmed_last_line() {
    let mut r = renderer();
    let style = "font:50px/2 Ahem;text-box-trim:trim-end;text-box-edge:text;line-clamp:auto;max-height:285px";
    for body in [format!("<div id=t style='{style}'>A<br>B<br>C<br>D</div>"),
        format!("<div id=t style='{style}'><span><div>A</div></span><span><div>B</div></span>\
            <span><div>C</div></span><span><div>D</div></span></div>")]
    {
        let doc = load(&mut r, &body);
        assert!((rect(&doc, "t").h - 275.0).abs() < 0.6, "{body}: {:?}", rect(&doc, "t"));
    }
}
