//! text r3 (2026-11-19): atomic inlines and floats take the single
//! intrinsic items path (`inline_items_content_sizes_uncached`) with their
//! own min-/max-content contributions (`intrinsic_inline_contribution`).

use crate::Renderer;

fn widths(css: &str, sizing: &str, bodies: &[&str]) -> Vec<f32> {
    let mut renderer = Renderer::new();
    let html = format!("<!doctype html><meta charset=utf-8><style>body{{margin:0}}\
        div.t{{font:20px monospace;width:{sizing}}}\
        .ib{{display:inline-block}}{css}</style>{}",
        bodies.iter().enumerate().map(|(i, body)| format!("<div class=t id=d{i}>{body}</div>")).collect::<String>());
    let doc = renderer.load_html(&html, 800.0);
    (0..bodies.len()).map(|i| doc.query_selector(&format!("#d{i}"))
        .and_then(|id| doc.get_node(id)).unwrap().layout.content_rect.w).collect()
}

fn close(a: f32, b: f32) -> bool { (a - b).abs() < 0.01 }

/// css-sizing-3 §5.1: max-content is the line with no soft wrap taken, the
/// atomic inline's outer max-content width included.
#[test]
fn an_atomic_inline_adds_its_outer_max_content_width_to_the_line() {
    let w = widths("", "max-content", &["X", "X <span class=ib>XX</span> X",
        "X<span class=ib style=\"margin:0 5px;padding:0 3px;border:2px solid\">XX</span>",
        "XX<br><span class=ib>X X X</span>"]);
    assert!(close(w[1], 6.0 * w[0]), "{} vs {}", w[1], 6.0 * w[0]);
    assert!(close(w[2], 3.0 * w[0] + 20.0), "{} vs {}", w[2], 3.0 * w[0] + 20.0);
    assert!(close(w[3], 5.0 * w[0]), "{} vs {}", w[3], 5.0 * w[0]);
}

/// css-text-3 §5.1: no soft wrap opportunity sits between an atomic inline
/// and a word joiner, so min-content keeps them together; the atomic adds
/// its min-content contribution, not its max-content one.
#[test]
fn min_content_keeps_glued_text_with_an_atomic_inline() {
    let w = widths("", "min-content", &["X", "XX&#x2060;<span class=ib>XXX</span>",
        "XX <span class=ib>XXX XXXX</span>", "X<span class=ib style=width:100px></span>"]);
    assert!(close(w[1], 5.0 * w[0]), "glued: {} vs {}", w[1], 5.0 * w[0]);
    assert!(close(w[2], 4.0 * w[0]), "atomic min-content: {} vs {}", w[2], 4.0 * w[0]);
    assert!(close(w[3], 100.0), "a break follows X: {}", w[3]);
}

/// Floats inside an inline formatting context: their max-content
/// contributions sit beside the lines (and persist across forced breaks),
/// their min-content contributions stand alone.
#[test]
fn floats_in_inline_content_contribute_beside_the_lines() {
    let max = widths("", "max-content", &["X", "XX <span style=float:left>XXX</span>X",
        "XX<br><span style=float:left>XXX</span>X<br>XXXX"]);
    assert!(close(max[1], 7.0 * max[0]), "beside: {} vs {}", max[1], 7.0 * max[0]);
    assert!(close(max[2], 7.0 * max[0]), "persist: {} vs {}", max[2], 7.0 * max[0]);
    let min = widths("", "min-content", &["X", "X <span style=float:left>XXXX</span> XX",
        "XX<span style=float:left>X</span>X"]);
    assert!(close(min[1], 4.0 * min[0]), "{} vs {}", min[1], 4.0 * min[0]);
    assert!(close(min[2], 3.0 * min[0]), "the float does not split the word: {} vs {}", min[2], 3.0 * min[0]);
}

/// A floated shrink-to-fit box measures its own inline content through the
/// items path, atomics included.
#[test]
fn a_float_root_measures_its_inline_content() {
    let mut renderer = Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>body{margin:0}\
        #f{float:left;font:20px monospace}</style><div id=f>X <span style=display:inline-block>XX</span> X</div>\
        <div id=x style=\"float:left;font:20px monospace\">X</div>", 800.0);
    let get = |id: &str| doc.get_node(doc.query_selector(id).unwrap()).unwrap().layout.content_rect.w;
    assert!(close(get("#f"), 6.0 * get("#x")), "{} vs {}", get("#f"), 6.0 * get("#x"));
}

/// Nested inline-blocks are measured once per level: uncached intrinsic
/// computations and box layouts grow linearly with depth.
#[test]
fn nested_inline_blocks_measure_linearly() {
    let page = |depth: usize| {
        let mut html = String::from("<!doctype html><style>body{margin:0;font-size:4px}\
            .ib{display:inline-block}</style><div style=float:left>");
        for _ in 0..depth { html.push_str("a <span class=ib>b "); }
        html.push('c');
        for _ in 0..depth { html.push_str(" d</span>"); }
        html.push_str("</div>");
        html
    };
    let five = super::test_deep_layout_perf::work_for(&page(5));
    eprintln!("nested inline-blocks: executes at depth 5/10/20 below");
    let ten = super::test_deep_layout_perf::work_for(&page(10));
    let twenty = super::test_deep_layout_perf::work_for(&page(20));
    let (a, b) = (ten.intrinsic.saturating_sub(five.intrinsic), twenty.intrinsic.saturating_sub(ten.intrinsic));
    assert!(b as f32 <= 2.5 * a.max(1) as f32 + 10.0,
        "intrinsic computations per level: 5→10 {a}, 10→20 {b}");
    eprintln!("executes {} / {} / {}", five.executes, ten.executes, twenty.executes);
    let (a, b) = (ten.executes.saturating_sub(five.executes), twenty.executes.saturating_sub(ten.executes));
    assert!(b as f32 <= 2.5 * a.max(1) as f32 + 10.0, "layouts per level: 5→10 {a}, 10→20 {b}");
    assert!(twenty.max_executes_per_box <= ten.max_executes_per_box.max(4),
        "per-box layouts grow with depth: {} at 10, {} at 20", ten.max_executes_per_box, twenty.max_executes_per_box);
}

/// Layout executions of nested inline-block variants per depth:
/// `--ignored --exact --nocapture tests::test_text_r3::probe_nested_inline_block_layouts`.
#[test]
#[ignore]
fn probe_nested_inline_block_layouts() {
    let page = |root: &str, before: &str, after: &str, depth: usize| {
        let mut html = format!("<!doctype html><style>body{{margin:0;font-size:4px}}\
            .ib{{display:inline-block}}</style><div style={root}>");
        for _ in 0..depth { html.push_str(before); html.push_str("<span class=ib>"); }
        html.push('c');
        for _ in 0..depth { html.push_str("</span>"); html.push_str(after); }
        html.push_str("</div>");
        html
    };
    for (name, root, before, after) in [("float+text", "float:left", "a ", " d"), ("block+text", "display:block", "a ", " d"),
        ("float+bare", "float:left", "", ""), ("float+before", "float:left", "a ", ""), ("float+after", "float:left", "", " d"),
        ("float+nospace", "float:left", "a", "d")] {
        let counts: Vec<String> = [4, 6, 8, 10].iter().map(|&depth| {
            let work = super::test_deep_layout_perf::work_for(&page(root, before, after, depth));
            format!("{depth}:{}/{}/{}", work.executes, work.max_executes_per_box, work.intrinsic)
        }).collect();
        println!("NESTED {name:<14} {}", counts.join("  "));
    }
}

/// The width memo of step-0 atomics (`TwoPassMemo::recall_width`,
/// `TwoPassKind::AtomicInline`) only stands in for the two passes while the
/// remembered shrink width is below the line: an inline-block first met on a
/// wide line (an auto table's max-content pass) and then on a line narrower
/// than its max-content shrinks to that line, exactly as without the memo.
#[test]
fn an_atomic_remembered_on_a_wide_line_still_fits_a_narrower_one() {
    let html = "<!doctype html><style>body{margin:0;font:20px monospace}.ib{display:inline-block}</style>\
        <table style=width:120px;border-spacing:0><tr><td style=padding:0>a <span class=ib id=b>XXXX XXXX\
        <span class=ib id=c>YY YY</span></span> z</td></tr></table>\
        <div style=float:left>a <span class=ib id=d>b <span class=ib id=e>XXX XXX</span> d</span> z</div>";
    let measure = |disabled: bool| {
        let _memo = crate::layout::two_pass_memo::DisableTwoPassMemo::new(disabled);
        let mut renderer = Renderer::new();
        let doc = renderer.load_html(html, 800.0);
        ["#b", "#c", "#d", "#e"].map(|id| doc.get_node(doc.query_selector(id).unwrap()).unwrap().layout.border_rect)
    };
    let (with_memo, reference) = (measure(false), measure(true));
    for (index, (a, b)) in with_memo.iter().zip(&reference).enumerate() {
        assert!((a.w - b.w).abs() < 0.01 && (a.h - b.h).abs() < 0.01 && (a.x - b.x).abs() < 0.01,
            "box {index}: {a:?} with the memo, {b:?} without");
    }
    // The cell's line (120px) is narrower than #b's max-content (15ch,
    // 180px): #b takes the line's width, not its remembered one.
    assert!(with_memo[0].w <= 120.01, "#b shrinks to the cell: {:?}", with_memo[0]);
}

/// A registered component is a replaced element (`layout_box`), so a
/// `display:inline` one is an atomic inline on its line: it takes its
/// measured width there, paints at that slot, and the caret steps over it
/// (`inline_layout::is_atomic_inline`, shared by step-0 prelayout, both
/// item collectors and the layout-side flat text).
#[test]
fn an_inline_registered_component_takes_its_measured_width_on_the_line() {
    use std::sync::{Arc, Mutex};
    let mut renderer = Renderer::new();
    let painted = Arc::new(Mutex::new(Vec::new()));
    let record = painted.clone();
    renderer.register_component("widget", Arc::new(|_, _| (30.0, 20.0)),
        Arc::new(move |_, _, x, y, w, h, _| record.lock().unwrap().push((x, w, y, h))));
    let mut doc = renderer.load_html("<!doctype html><style>body{margin:0}\
        div{font:20px monospace;line-height:40px}</style>\
        <div id=c style=width:max-content>X</div><div id=d>ab<widget id=w></widget>cd</div>\
        <div id=m style=width:max-content>ab<widget></widget>cd</div>", 800.0);
    let get = |doc: &crate::Document, id: &str| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().layout.clone();
    let ch = get(&doc, "c").content_rect.w;
    let d = get(&doc, "d").content_rect;
    let w = get(&doc, "w");
    assert!(close(w.content_rect.w, 30.0), "measured width {:?}", w.border_rect);
    assert!(close(w.content_rect.x - d.x, 2.0 * ch), "after 'ab': {} vs {}", w.content_rect.x - d.x, 2.0 * ch);
    assert!(close(get(&doc, "m").content_rect.w, 4.0 * ch + 30.0), "max-content agrees with the line");
    let id = doc.get_element_by_id("d").unwrap();
    assert_eq!(crate::layout::inline_layout::collect_flat_text(doc.get_node(id).unwrap()), "abcd");
    for (offset, x) in [(1, ch), (3, 3.0 * ch + 30.0), (4, 4.0 * ch + 30.0)] {
        let point = crate::layout::hit_test::offset_to_point(&doc.root, id, offset, 0.0, 0.0).unwrap();
        assert!(close(point.0 - d.x, x), "caret {offset}: {} vs {x}", point.0 - d.x);
    }
    let mut pixmap = tiny_skia::Pixmap::new(400, 200).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    let painted = painted.lock().unwrap().clone();
    assert!(painted.iter().any(|&(x, pw, _, _)| close(x, w.content_rect.x) && close(pw, 30.0)),
        "paint slot {painted:?} vs x {}", w.content_rect.x);
}

fn widget_renderer() -> Renderer {
    let mut renderer = Renderer::new();
    renderer.register_component("widget", std::sync::Arc::new(|_, _| (30.0, 20.0)),
        std::sync::Arc::new(|_, _, _, _, _, _, _| {}));
    renderer
}

fn rect_of(doc: &crate::Document, id: &str) -> crate::types::Rect {
    doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().layout.content_rect
}

/// The engine-free flat text and caret read the layout-entry walk's
/// `replaced_component`, so an inline component's own text children stay
/// out of its line's text, as they stay out of its items.
#[test]
fn an_inline_component_keeps_its_text_children_out_of_flat_text_and_caret() {
    let mut renderer = widget_renderer();
    let doc = renderer.load_html("<!doctype html><style>body{margin:0}\
        div{font:20px monospace;line-height:40px;width:max-content}</style>\
        <div id=c>X</div><div id=d>ab<widget id=w>zz</widget>cd</div>", 800.0);
    let ch = rect_of(&doc, "c").w;
    let d = rect_of(&doc, "d");
    assert!(close(rect_of(&doc, "w").w, 30.0));
    assert!(close(d.w, 4.0 * ch + 30.0), "line width {} vs {}", d.w, 4.0 * ch + 30.0);
    let id = doc.get_element_by_id("d").unwrap();
    assert_eq!(crate::layout::inline_layout::collect_flat_text(doc.get_node(id).unwrap()), "abcd");
    for (offset, x) in [(2, 2.0 * ch), (3, 3.0 * ch + 30.0), (4, 4.0 * ch + 30.0)] {
        let point = crate::layout::hit_test::offset_to_point(&doc.root, id, offset, 0.0, 0.0).unwrap();
        assert!(close(point.0 - d.x, x) || (offset == 2 && close(point.0 - d.x, 2.0 * ch + 30.0)),
            "caret {offset}: {} vs {x}", point.0 - d.x);
    }
}

/// A vertical flow places an inline component as one opaque slot
/// (`vertical::is_opaque_atomic`), at its measured size.
#[test]
fn an_inline_component_takes_its_slot_in_a_vertical_line() {
    let mut renderer = widget_renderer();
    let doc = renderer.load_html("<!doctype html><style>body{margin:0}\
        div{font:20px monospace;line-height:40px;writing-mode:vertical-rl;height:max-content}</style>\
        <div id=c>X</div><div id=d>ab<widget id=w></widget>cd</div>", 800.0);
    let ch = rect_of(&doc, "c").h;
    let (d, w) = (rect_of(&doc, "d"), rect_of(&doc, "w"));
    assert!(close(w.w, 30.0) && close(w.h, 20.0), "measured box {w:?}");
    assert!(close(w.y - d.y, 2.0 * ch), "after 'ab': {} vs {}", w.y - d.y, 2.0 * ch);
    assert!(close(d.h, 4.0 * ch + 20.0), "line extent {} vs {}", d.h, 4.0 * ch + 20.0);
}

/// Registering a component after the first layout: the next layout's walk
/// records it, and the element already in the tree becomes atomic.
#[test]
fn a_component_registered_after_layout_becomes_atomic_on_the_next_layout() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html("<!doctype html><style>body{margin:0}\
        div{font:20px monospace;width:max-content}</style><div id=c>X</div><div id=d>ab<widget id=w></widget>cd</div>", 800.0);
    let ch = rect_of(&doc, "c").w;
    assert!(close(rect_of(&doc, "d").w, 4.0 * ch), "no component yet");
    renderer.register_component("widget", std::sync::Arc::new(|_, _| (30.0, 20.0)),
        std::sync::Arc::new(|_, _, _, _, _, _, _| {}));
    renderer.layout_engine().layout(&mut doc, 800.0);
    assert!(close(rect_of(&doc, "w").w, 30.0), "{:?}", rect_of(&doc, "w"));
    assert!(close(rect_of(&doc, "d").w, 4.0 * ch + 30.0), "{} vs {}", rect_of(&doc, "d").w, 4.0 * ch + 30.0);
    // An emptied registry clears the walk's flag again.
    renderer.component_registry = Default::default();
    renderer.layout_engine().layout(&mut doc, 800.0);
    let w = doc.get_element_by_id("w").unwrap();
    assert!(!doc.get_node(w).unwrap().layout.replaced_component());
    assert!(close(rect_of(&doc, "d").w, 4.0 * ch), "unregistered: {}", rect_of(&doc, "d").w);
}

/// css-text-3 §7.1 / CSS 2.1 §9.5: floats are not part of lines, so a first
/// line whose indent and content do not fit beside a float moves below it,
/// keeping its indent (WPT css-text `text-indent/below-float*`).
#[test]
fn an_indented_first_line_that_does_not_fit_beside_a_float_moves_below_it() {
    let mut renderer = Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>body{margin:0}\
        #c,#d{width:100px;height:100px;font:50px/50px monospace;text-indent:50px}\
        .f{float:left;width:100px;height:50px}</style>\
        <div id=c><div class=f></div><span id=x>x</span></div>        <div id=d style='position:relative'><div style='position:absolute;top:50px;width:50px;height:50px'></div>        <div class=f></div><span id=y>x</span></div>", 800.0);
    // The span's content area starts above its 50px line (half-leading).
    for id in ["x", "y"] {
        let at = doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().layout.content_rect;
        let top = doc.get_node(doc.get_element_by_id(if id == "x" { "c" } else { "d" }).unwrap()).unwrap().layout.content_rect.y;
        assert!(at.y - top > 25.0 && close(at.x, 50.0), "{id} at {at:?} (container top {top})");
    }
}

/// css-text-3 §7.1 `text-indent: <length> && hanging? && each-line?`: one
/// grammar for the cascade, `@supports` and serialization.
#[test]
fn text_indent_keywords_parse_on_component_values() {
    use crate::css::property_defs::{parse_text_indent, canonical_text_indent, TEXT_INDENT_HANGING, TEXT_INDENT_EACH_LINE};
    assert_eq!(parse_text_indent("calc(1em + 10px) hanging").map(|v| v.1), Some(TEXT_INDENT_HANGING));
    assert_eq!(parse_text_indent("each-line hanging 5%").map(|v| v.1), Some(TEXT_INDENT_HANGING | TEXT_INDENT_EACH_LINE));
    assert_eq!(parse_text_indent("min(10px, 1em) each-line").map(|v| v.1), Some(TEXT_INDENT_EACH_LINE));
    for invalid in ["hanging", "1em hanging hanging", "1em foo", "10px hanging 20px", "each-line", "10", "auto"] {
        assert!(parse_text_indent(invalid).is_none(), "{invalid}");
    }
    assert_eq!(canonical_text_indent("each-line hanging calc(2em + 3ex)").as_deref(), Some("calc(2em + 3ex) hanging each-line"));
    assert_eq!(canonical_text_indent("10px"), None);
}

/// `hanging` indents every line but the first; `each-line` also indents
/// the lines after a forced break, not those after a soft wrap.
#[test]
fn hanging_and_each_line_choose_the_indented_lines() {
    let mut renderer = Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>body{margin:0}        div{width:60px;font:10px/10px monospace;text-indent:20px}span{display:inline-block;width:10px;height:10px}</style>        <div style='text-indent:20px hanging'><span id=h1></span> <span></span> <span></span> <span></span> <span id=h2></span></div>        <div style='text-indent:20px each-line'><span id=e1></span><br><span id=e2></span> <span></span> <span id=e3></span></div>", 800.0);
    let x = |id: &str| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().layout.border_rect.x;
    assert!(close(x("h1"), 0.0), "hanging first line: {}", x("h1"));
    assert!(close(x("h2"), 20.0), "hanging second line: {}", x("h2"));
    assert!(close(x("e1"), 20.0) && close(x("e2"), 20.0), "each-line: {} {}", x("e1"), x("e2"));
    assert!(close(x("e3"), 0.0), "after a soft wrap: {}", x("e3"));
}

/// css-text-3 §7.1: the first line's indent applies to the static position
/// of an inline-level out-of-flow box that starts it (WPT css-text
/// `text-indent/text-indent-with-absolute-pos-child`).
#[test]
fn an_out_of_flow_inline_at_line_start_takes_the_first_line_indent() {
    let mut renderer = Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>body{margin:0}\
        .c{width:100px;height:20px;font:10px monospace;text-indent:20px}\
        .a{display:inline;position:absolute;width:20px;height:20px}</style>\
        <div class=c><div class=a id=a1></div></div>\
        <div class=c><div class=a id=a2></div>foobar</div>\
        <div class=c><div class=a id=a3 style=display:block></div></div>        <div dir=rtl style=width:100px><div class=c><div class=a id=r1></div></div>        <div class=c><div class=a id=r2></div>foobar</div></div>", 800.0);
    let x = |id: &str| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().layout.border_rect.x;
    assert!(close(x("a1"), 20.0), "alone: {}", x("a1"));
    assert!(close(x("a2"), 20.0), "before text: {}", x("a2"));
    assert!(close(x("a3"), 0.0), "block-level: {}", x("a3"));
    // In rtl the indent is at the right: the box ends 20px left of it, also
    // before left-to-right text (a neutral at the run start, UAX #9 N2).
    assert!(close(x("r1"), 60.0), "rtl alone: {}", x("r1"));
    assert!(close(x("r2"), 60.0), "rtl before ltr text: {}", x("r2"));
}

/// css-text-3 §7.1: an anonymous block after an in-flow block holds no first
/// formatted line, so its first line takes no inherited `text-indent` (WPT
/// css-text `text-indent/text-indent-length-002`).
#[test]
fn an_anonymous_block_after_a_block_takes_no_first_line_indent() {
    let mut renderer = Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>body{margin:0}\
        article{font:10px/10px monospace;text-indent:10px}span{display:inline-block;width:10px;height:10px}</style>\
        <article><span id=a></span><div><span id=b></span></div><span id=c></span></article>", 800.0);
    let x = |id: &str| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().layout.border_rect.x;
    assert!(close(x("a"), 10.0) && close(x("b"), 10.0), "first line and block: {} {}", x("a"), x("b"));
    assert!(close(x("c"), 0.0), "anonymous block after the block: {}", x("c"));
}

/// css-box-4 §3.1/§4.1: an inline box's percentage margins and padding refer
/// to its containing block's inline size (WPT css-text
/// `text-indent/text-indent-percentage-001`); they contribute nothing to the
/// container's max-content width (css-sizing-3 §5.2.1).
#[test]
fn inline_box_percentage_edges_resolve_against_the_containing_block() {
    let mut renderer = Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>body{margin:0}\
        div{width:200px;font:10px/10px monospace}i{display:inline-block;width:10px;height:10px}</style>\
        <div><span style='margin-left:50%'><i id=m></i></span></div>\
        <div><span style='padding-left:25%'><i id=p></i></span></div>\
        <div style='width:max-content'><span style='margin-left:50%'><i id=f></i></span></div>", 800.0);
    let rect = |id: &str| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().layout.border_rect;
    assert!(close(rect("m").x, 100.0), "margin: {}", rect("m").x);
    assert!(close(rect("p").x, 50.0), "padding: {}", rect("p").x);
    let shrink = doc.get_node(doc.get_element_by_id("f").unwrap()).unwrap();
    assert!(rect("f").x < 10.0, "shrink-to-fit container lays out at its max-content width: {:?}", shrink.layout.border_rect);
}

/// An inline-block inside a percentage-margin inline opens its own basis
/// (its own content width) and restores the outer one: the inline after it
/// still resolves against the outer container.
#[test]
fn a_nested_inline_block_does_not_leak_its_percentage_basis() {
    let mut renderer = Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>body{margin:0}\
        div{width:400px;font:10px/10px monospace}i{display:inline-block;width:10px;height:10px}</style>\
        <div><span style='margin-left:25%'><b style='display:inline-block;width:100px'>\
        <span style='margin-left:50%'><i id=inner></i></span></b></span><span style='margin-left:25%'><i id=after></i></span></div>", 800.0);
    let x = |id: &str| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().layout.border_rect.x;
    assert!(close(x("inner"), 150.0), "inner: 100 + 50% of 100 = {}", x("inner"));
    assert!(close(x("after"), 300.0), "after: 100 + 100 + 25% of 400 = {}", x("after"));
}

/// The same inline formatting context laid out at two widths: percentage
/// edges follow the width (no retained layout from the first width).
#[test]
fn inline_box_percentage_edges_follow_a_resize() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html("<!doctype html><style>body{margin:0}\
        div{font:10px/10px monospace}i{display:inline-block;width:10px;height:10px}</style>\
        <div><span style='margin-left:50%;padding-top:10%'><i id=m></i></span></div>", 400.0);
    let x = |doc: &crate::Document| doc.get_node(doc.get_element_by_id("m").unwrap()).unwrap().layout.border_rect.x;
    assert!(close(x(&doc), 200.0), "at 400: {}", x(&doc));
    renderer.layout_engine().layout(&mut doc, 600.0);
    assert!(close(x(&doc), 300.0), "at 600: {}", x(&doc));
    renderer.layout_engine().layout(&mut doc, 400.0);
    assert!(close(x(&doc), 200.0), "back at 400: {}", x(&doc));
}

/// css-text-3 §4.1.3: a collapsible space before an out-of-flow placeholder
/// ending an rtl line is removed in the visual (bidi) placement too, so the
/// line's boxes stay where they are without the placeholder (WPT
/// css-anchor-position `anchor-position-005`).
#[test]
fn an_rtl_trailing_space_before_an_abspos_takes_no_width() {
    let mut renderer = Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>body{margin:0}\
        .c{width:200px;font:16px/16px serif}i{display:inline-block;width:100px;height:10px}</style>\
        <div dir=rtl class=c><i id=a></i><i></i> <div style=position:absolute></div></div>\
        <div dir=rtl class=c><i id=b></i><i></i> </div>", 800.0);
    let x = |id: &str| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().layout.border_rect.x;
    assert!(close(x("a"), x("b")), "with abspos {} vs without {}", x("a"), x("b"));
}

/// CSS 2.1 §10.8.1: an atomic inline with `vertical-align: text-bottom`
/// (`text-top`) has its bottom (top) margin edge on the parent's content
/// area edge, from the parent's font metrics (a text span's content rect).
#[test]
fn atomic_text_bottom_and_text_top_align_with_the_parents_content_area() {
    let mut renderer = Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>body{margin:0}\
        div{font:20px/40px serif}i{display:inline-block;width:10px;height:10px}</style>\
        <div><span id=t>x</span><i id=b style=vertical-align:text-bottom></i><i id=a style=vertical-align:text-top></i></div>", 800.0);
    let node = |id: &str| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap();
    let text = node("t").layout.content_rect;
    let (b, a) = (node("b").layout.margin_rect, node("a").layout.margin_rect);
    assert!((b.y + b.h - (text.y + text.h)).abs() < 0.5, "text-bottom {b:?} vs content area {text:?}");
    assert!((a.y - text.y).abs() < 0.5, "text-top {a:?} vs content area {text:?}");
}
