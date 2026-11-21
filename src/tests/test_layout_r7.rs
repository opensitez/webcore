//! Positioning and normal-flow single failures (tracker row "Positioning and
//! normal-flow single failures", data/wcdoc/cssgaps.md), layout r7.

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

fn rect(doc: &Document, id: &str) -> crate::types::Rect {
    let node = doc.get_element_by_id(id).unwrap();
    doc.get_box_by_id(node).unwrap().layout.border_rect
}

/// CSS 2.1 §8.3.1 (WPT CSS2 `height-applies-to-010a`): a `height: 0` block
/// holding a line is in-flow content, so its auto-height parent does not
/// collapse its own top and bottom margins through, and the next sibling's
/// top margin starts after the parent's bottom margin.
#[test]
fn a_zero_height_child_with_a_line_keeps_its_parent_from_collapsing_through() {
    let page = "<!doctype html><style>body{margin:0;font:20px/20px Ahem}\
        .p{margin:30px 0 10px}.c{height:0}</style>\
        <div class=p id=a><div class=c>X</div></div><div class=p id=b><div class=c>X</div></div>";
    let (_, doc, _) = render(page, 200, 200);
    let a = rect(&doc, "a");
    let b = rect(&doc, "b");
    assert_eq!(a.h, 0.0);
    // a's top margin collapses with the body's (no border), so a sits at 0
    // in the flow under the viewport; b is a's bottom margin and its own top
    // margin (collapsed: 30) further down, not merged into a's.
    assert_eq!(b.y - a.y, 30.0, "a {a:?} b {b:?}");
    // Truly empty parents still collapse through: three margins become one.
    let page = "<!doctype html><style>body{margin:0}.p{margin:30px 0 10px}</style>\
        <div style=height:5px></div><div class=p id=a><div></div></div><div class=p id=b style=height:5px></div>";
    let (_, doc, _) = render(page, 200, 200);
    assert_eq!(rect(&doc, "b").y, 35.0);
}

/// HTML §6.12.2: `click()` on a `popovertarget` button runs its activation
/// behavior, toggling the popover; `popovertargetaction` restricts it.
#[test]
fn clicking_a_popovertarget_button_toggles_its_popover() {
    let page = "<!doctype html><div id=p popover>P</div><button id=b popovertarget=p>B</button>\
        <button id=s popovertarget=p popovertargetaction=show>S</button>\
        <form><button id=f popovertarget=p>F</button></form>";
    let (_, mut doc, _) = render(page, 200, 200);
    let p = doc.get_element_by_id("p").unwrap();
    let [b, s, f] = ["b", "s", "f"].map(|id| doc.get_element_by_id(id).unwrap());
    doc.click(b);
    assert!(doc.popover_open(p));
    assert_eq!(doc.showing_popover_invokers(), vec![(p, b)]);
    doc.click(s);
    assert!(doc.popover_open(p), "`show` keeps it open");
    doc.click(b);
    assert!(!doc.popover_open(p));
    assert!(doc.showing_popover_invokers().is_empty());
    // A submit button with a form owner submits instead.
    doc.click(f);
    assert!(!doc.popover_open(p));
    // `showPopover()` has no invoker.
    assert!(doc.show_popover(p));
    assert!(doc.showing_popover_invokers().is_empty());
}

/// css-anchor-position-1 §2.1 (WPT `anchor-scroll-implicit-001`): a popover
/// opened by its `popovertarget` button is anchored to it, so
/// `position-area` places it beside the button.
#[test]
fn a_popover_is_implicitly_anchored_to_its_invoker() {
    let page = "<!doctype html><style>body{margin:0}\
        #p{position:fixed;position-area:center bottom;width:100px;height:50px;margin:0;padding:0;border:none}\
        #b{display:block;margin:30px 0 0 40px;width:100px;height:50px;border:none;padding:0}</style>\
        <div id=p popover></div><button id=b popovertarget=p></button>";
    let (mut renderer, mut doc, mut pixels) = render(page, 400, 300);
    let p = doc.get_element_by_id("p").unwrap();
    let b = doc.get_element_by_id("b").unwrap();
    doc.click(b);
    assert!(doc.popover_open(p));
    doc.update_computed_style(renderer.layout_engine());
    renderer.render(&mut doc, &mut pixels, 1.0);
    let popover = doc.get_box_by_id(p).unwrap().layout.border_rect;
    assert_eq!((popover.x, popover.y, popover.w, popover.h), (40.0, 80.0, 100.0, 50.0));
}

/// WPT css-contain `contain-paint-008`: a relatively positioned inline
/// `::after` has a box of its own, but its text belongs to its parent's
/// lines and is painted once, by them.
#[test]
fn a_relatively_positioned_inline_pseudo_paints_its_text_once() {
    for page in ["<!doctype html><style>div::after{content:'PASS';position:relative;left:4ch}</style><div>x</div>",
        "<!doctype html><style>rt{display:ruby-text;font-family:monospace}\
            rt::after{content:'PASS';position:relative;left:4ch}</style><div><ruby><rt></rt></ruby></div>"] {
        let (_, doc, _) = render(page, 200, 100);
        let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 200.0, 100.0);
        let painted = list.commands.iter().filter(|command| matches!(command,
            crate::renderer::display_list::PaintCmd::Text { text, .. } if text.contains("PASS"))).count();
        assert_eq!(painted, 1, "{page}");
    }
}

/// Debug aid (ignored): prints the box tree with rectangles and line boxes
/// of the page in `WC_R7_DUMP` (a file path), at 800x600.
#[test]
#[ignore]
fn r7_dump_layout() {
    let Ok(path) = std::env::var("WC_R7_DUMP") else { return };
    let html = std::fs::read_to_string(path).unwrap();
    let (_, doc, _) = render(&html, 800, 600);
    fn walk(node: &crate::types::WebCore, depth: usize) {
        let r = node.layout.border_rect;
        let label = if node.is_text_node() { format!("#text {:?}", node.text.chars().take(12).collect::<String>()) }
            else { format!("<{}{}>", node.tag, node.attributes.get("id").map(|id| format!(" #{id}")).unwrap_or_default()) };
        println!("{}{} [{:.2},{:.2} {:.2}x{:.2}]", "  ".repeat(depth), label, r.x, r.y, r.w, r.h);
        for line in &node.layout.line_cache {
            println!("{}  line x={:.2} y={:.2} w={:.2} h={:.2} asc={:.2} text_x_off={:.2}", "  ".repeat(depth),
                line.x, line.y, line.width, line.height, line.ascent, line.text_x_offset);
        }
        for run in &node.layout.inline_runs {
            println!("{}  run off={} len={} path={:?} metrics={:?}", "  ".repeat(depth),
                run.text_offset, run.length, run.path, run.metrics.as_ref().map(|m| (m.font_size, m.ascent, m.line_height)));
        }
        for child in node.effective_children() { walk(child, depth + 1); }
    }
    walk(&doc.root, 0);
    let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 800.0, 600.0);
    for command in &list.commands {
        if let crate::renderer::display_list::PaintCmd::Text { x, y, text, font_size, .. } = command {
            println!("text {x:.2},{y:.2} size {font_size} {text:?}");
        }
    }
}
