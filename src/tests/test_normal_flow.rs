//! CSS 2.1 normal flow: block-in-inline splitting (§9.2.1.1), margin
//! collapsing (§8.3.1), negative margins and clearance (§9.5.2).

use crate::renderer::Renderer;
use crate::types::WebCore;

/// Probe (ignored): lays out the HTML file named by `WC_FLOW_DUMP` at 800px
/// with Ahem loaded, like `probe_wpt_reftests`, and prints every box's
/// border rect and line count.
#[test]
#[ignore]
fn probe_dump_flow_layout() {
    let path = std::path::PathBuf::from(std::env::var("WC_FLOW_DUMP").expect("set WC_FLOW_DUMP"));
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    let _ = fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf"));
    let mut html = std::fs::read_to_string(&path).unwrap().replace("<![CDATA[", "").replace("]]>", "");
    let root = format!("file://{}/", wpt.display());
    for (from, to) in [("href=\"/", "href=\""), ("src=\"/", "src=\"")] {
        html = html.replace(from, &format!("{to}{root}"));
    }
    let base = format!("file://{}/", path.parent().unwrap().display());
    let mut renderer = Renderer::from_font_system(fonts);
    let mut doc = renderer.load_html_with_base(&html, &base, 800.0, 600.0);
    for _ in 0..200 {
        let fonts = renderer.layout_engine().poll_pending_fonts_budgeted(64, std::time::Duration::from_millis(20));
        if fonts { crate::frame::mark_font_layout_dirty(&mut doc.root); }
        let changed = doc.poll_pending_images() | fonts;
        if changed { renderer.layout_engine().layout(&mut doc, 800.0); }
        if !changed && !renderer.layout_engine().has_pending_fonts() { break; }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    fn dump(node: &WebCore, depth: usize, out: &mut String) {
        let r = node.layout.border_rect;
        let label = match (node.attributes.get("id"), node.attributes.get("class")) {
            (Some(id), _) => format!("#{id}"),
            (None, Some(class)) => format!(".{class}"),
            _ => String::new(),
        };
        let text: String = node.text.trim().chars().take(24).collect();
        out.push_str(&format!("{:indent$}{}{} {:?} [{:.1},{:.1} {:.1}x{:.1}] lines={} {:?}\n", "",
            node.tag, label, node.used_display(), r.x, r.y, r.w, r.h, node.layout.line_cache.len(), text,
            indent = depth * 2));
        for f in &node.layout.box_fragments {
            out.push_str(&format!("{:indent$}  frag [{:.1},{:.1} {:.1}x{:.1}]\n", "", f.x, f.y, f.w, f.h, indent = depth * 2));
        }
        for child in &node.children { dump(child, depth + 1, out); }
    }
    let mut out = String::new();
    dump(&doc.root, 0, &mut out);
    eprintln!("{out}");
}

fn rect(doc: &crate::types::Document, id: &str) -> crate::types::Rect {
    crate::tests::test_grid::find_by_id(&doc.root, id).unwrap_or_else(|| panic!("#{id}")).layout.border_rect
}

fn near(a: f32, b: f32) -> bool { (a - b).abs() < 0.5 }

/// Chrome 154; WPT CSS2 `min-height-separates-margin`, `margin-collapse-037`
/// and `-038`: the last child's block-end margin leaves the auto height as if
/// it collapsed through; it collapses unless `min-height` raises the height
/// or a `max-height` lowers it (CSS 2.1 §10.7; Chrome 157; WPT CSS2
/// `max-height-separates-margin`). `margin-collapse-038`, which keeps the
/// collapse under a clamping `max-height`, is the known exception.
#[test]
fn min_max_height_decide_whether_the_last_childs_margin_collapses() {
    let doc = crate::tests::harness::parse_and_layout("<style>body{margin:0}</style>
        <div id=a style='min-height:50px'><div style='height:49px;margin-bottom:10px'></div></div><div id=a2></div>
        <div id=b style='min-height:50px'><div style='height:60px;margin-bottom:10px'></div></div><div id=b2></div>
        <div id=c style='min-height:50px'><div style='height:45px;margin-bottom:10px'></div></div><div id=c2></div>
        <div id=d style='max-height:50px'><div style='height:30px;margin-bottom:10px'></div></div><div id=d2></div>
        <div id=e style='max-height:50px'><div style='height:51px;margin-bottom:10px'></div></div><div id=e2></div>", 400.0);
    for (id, h, next) in [("a", 50.0, 50.0), ("b", 60.0, 70.0), ("c", 50.0, 50.0), ("d", 30.0, 40.0), ("e", 50.0, 50.0)] {
        let (r, n) = (rect(&doc, id), rect(&doc, &format!("{id}2")));
        assert!(near(r.h, h) && near(n.y - r.y, next), "#{id}: {r:?}, next at {}", n.y - r.y);
    }
}

/// WPT CSS2 `margin-collapse-through-percentage-height-block`: a percentage
/// height against an auto-height containing block is `auto`, so the empty
/// box collapses through and the 100px margins on each side collapse.
#[test]
fn percentage_height_box_with_no_height_collapses_through() {
    // Standards mode: quirks mode looks through auto-height ancestors.
    let doc = crate::tests::harness::parse_and_layout("<!DOCTYPE html><style>body{margin:0}</style>
        <div style='height:200px'><div id=o style='overflow:hidden;width:100px'>
        <div style='margin-bottom:100px'></div><div style='height:30%'></div><div style='margin-top:100px'></div>
        </div></div>", 400.0);
    assert!(near(rect(&doc, "o").h, 100.0), "{:?}", rect(&doc, "o"));
}

/// CSS 2.1 §9.5.2 (WPT CSS2 `margin-collapse-clear-002`,
/// `clear-clearance-calculation-001`): a cleared block whose hypothetical
/// position is already below the float gets no clearance, and its margin
/// collapses with the previous sibling's.
#[test]
fn clearance_only_when_the_hypothetical_position_is_above_the_float() {
    let doc = crate::tests::harness::parse_and_layout("<style>body{margin:0}div{width:150px}</style>
        <div id=c><div id=b1 style='height:50px'></div><div style='float:left;width:20px;height:20px'></div>
        <div id=b3 style='clear:left;margin-top:50px;height:50px'></div></div>
        <div id=d><div style='height:20px;margin-bottom:20px'></div><div id=df style='float:left;width:20px;height:100px'></div>
        <div id=d3 style='clear:left;margin-top:40px;height:10px'></div></div>", 400.0);
    assert!(near(rect(&doc, "b3").y, 100.0), "no clearance: {:?}", rect(&doc, "b3"));
    // The hypothetical position is above the float's bottom: the border
    // edge goes to the float's bottom.
    let float = rect(&doc, "df");
    assert!(near(rect(&doc, "d3").y, float.bottom()), "clearance: {:?} below {float:?}", rect(&doc, "d3"));
}

/// CSS 2.1 §8.3.1 in a split inline (WPT CSS2 `block-in-inline-margins-003`):
/// blocks that collapse through at the top give their margins to the
/// container; the following line starts at the content edge.
#[test]
fn split_inline_line_after_collapsed_through_blocks_starts_at_content_edge() {
    let doc = crate::tests::harness::parse_and_layout("<style>body{margin:0}</style>
        <div id=c><span id=s><div style='margin-top:20px'></div><div id=e style='margin-top:100px'></div>text</span></div>",
        400.0);
    let (c, e, s) = (rect(&doc, "c"), rect(&doc, "e"), crate::tests::test_grid::find_by_id(&doc.root, "s").unwrap());
    assert!(near(c.y, 100.0) && near(e.y, 100.0), "container {c:?}, empty block {e:?}");
    let line = s.layout.box_fragments.last().copied().unwrap_or(s.layout.border_rect);
    assert!(line.y < 110.0, "text line follows the empty block: {line:?}");
}

/// CSS 2.1 §10.3.3 (WPT CSS2 `margin-right-019`): in a right-to-left
/// container a negative margin wider than the box still places its border
/// box by the unclamped margin-box width.
#[test]
fn rtl_overconstrained_block_with_large_negative_margin() {
    let doc = crate::tests::harness::parse_and_layout("<style>body{margin:0}div{direction:rtl;height:10px;width:0}</style>
        <div id=w style='margin-left:100px'><div id=a style='margin-right:96px'>
        <div id=b style='border-right:8px solid;margin-right:-104px'></div></div></div>", 400.0);
    assert!(near(rect(&doc, "a").x, 4.0), "{:?}", rect(&doc, "a"));
    assert!(near(rect(&doc, "b").x, 100.0), "{:?}", rect(&doc, "b"));
}

/// WPT CSS2 `block-in-inline-vertical-margins-on-span-ignored`: an inline
/// wrapping blocks keeps its margins on its (empty) line fragments. Chrome
/// 154 does not indent the block by inline-axis margins either; those make
/// the fragments' lines non-empty instead (`split_owner_has_inline_edges`).
#[test]
fn inline_wrapper_margins_do_not_offset_its_blocks() {
    let doc = crate::tests::harness::parse_and_layout("<style>body{margin:0}</style>
        <div><span style='margin:50px 0'><div id=a style='height:20px'></div></span><div id=b style='height:20px'></div></div>",
        400.0);
    assert!(near(rect(&doc, "a").y, 0.0) && near(rect(&doc, "a").x, 0.0), "{:?}", rect(&doc, "a"));
    assert!(near(rect(&doc, "b").y, 20.0), "{:?}", rect(&doc, "b"));
}

/// WPT CSS2 `block-in-inline-margins-004`: an inline holding a float and a
/// block splits around the block instead of becoming one atomic box.
#[test]
fn inline_with_float_and_block_splits() {
    let doc = crate::tests::harness::parse_and_layout("<style>body{margin:0}</style>
        <div id=c style='width:100px;border:solid'><span><div id=f style='float:left;width:10px;height:10px'></div>
        <div id=b style='height:100px'></div></span></div>", 400.0);
    let (c, b, f) = (rect(&doc, "c"), rect(&doc, "b"), rect(&doc, "f"));
    assert!(near(b.y, c.y + 3.0) && near(b.w, 100.0), "block {b:?} in {c:?}");
    assert!(near(f.y, c.y + 3.0), "float {f:?}");
    assert!(near(c.h, 106.0), "{c:?}");
}

/// WPT CSS2 `block-in-inline-empty-001`: an inline split by a block has a
/// fragment on the line holding only its padding edge.
#[test]
fn split_inline_with_only_an_edge_on_a_line_has_a_fragment() {
    let doc = crate::tests::harness::parse_and_layout("<style>body{margin:0}</style>
        <div><span id=s style='border:5px solid;border-left:none;border-right:none;padding-right:10px'>
        <span id=b style='display:block'>x</span></span></div>", 400.0);
    let s = crate::tests::test_grid::find_by_id(&doc.root, "s").unwrap();
    let b = rect(&doc, "b");
    assert_eq!(s.layout.box_fragments.len(), 1, "{:?}", s.layout.box_fragments);
    let fragment = s.layout.box_fragments[0];
    assert!(fragment.y >= b.bottom() - 0.5 && near(fragment.x, 0.0) && near(fragment.w, 0.0), "{fragment:?} after {b:?}");
}

/// WPT CSS2 `stack-floats-001`: a block inside an inline paints its
/// background in the block-background phase, under a float that overlaps
/// it (CSS 2.1 Appendix E).
#[test]
fn block_in_inline_background_paints_under_floats() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp("<style>body{margin:0}
        .c{width:100px;height:100px}
        .f{float:left;width:100px;height:60px;margin:0 0 -100px;padding:20px 0;background:red}
        .f .b{height:60px;background:lime}.i .b{height:60px;background:red}</style>
        <div class=c><div class=f><div class=b></div></div><span class=i>X<div class=b></div>X</span></div>",
        200.0, 200.0);
    let mut pixels = tiny_skia::Pixmap::new(200, 200).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    let at = |x: u32, y: u32| { let p = pixels.pixel(x, y).unwrap(); (p.red(), p.green(), p.blue()) };
    assert_eq!(at(80, 50), (0, 255, 0), "the float's lime block covers the inline's red block");
}

/// WPT CSS2 `box-display/block-in-inline-003`: an inline holding only a
/// block paints no background around that block.
#[test]
fn block_wrapper_inline_paints_no_box_around_its_block() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp("<style>body{margin:0}</style>
        <div><span style='background:red'><div style='height:20px'></div></span></div>", 100.0, 50.0);
    let mut pixels = tiny_skia::Pixmap::new(100, 50).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    let p = pixels.pixel(50, 10).unwrap();
    assert!(p.red() < 128 || p.green() > 128, "no red around the block: {p:?}");
}

/// WPT CSS2 `block-in-inline-margins-001b/002b`: an over-constrained block
/// inside an inline ignores the margin chosen by its containing block's
/// direction, the block container's, not the inline's (CSS 2.1 §10.3.3).
#[test]
fn block_in_inline_overconstrained_margin_follows_block_container_direction() {
    for (outer, inner, x) in [("ltr", "rtl", 10.0), ("rtl", "ltr", 0.0)] {
        let doc = crate::tests::harness::parse_and_layout(&format!("<style>body{{margin:0}}</style>
            <div style='direction:{outer};width:100px'><span style='direction:{inner}'>
            <span id=b style='display:block;height:20px;width:80px;margin:10px;border:5px solid'></span></span></div>"),
            400.0);
        let b = rect(&doc, "b");
        assert!(near(b.x, x) && near(b.w, 90.0), "{outer}/{inner}: {b:?}");
    }
}

/// WPT CSS2 `block-in-inline-margins-004`: a float and a later block inside
/// the same inline overlap like siblings, so the block's background paints
/// under the float (CSS 2.1 Appendix E steps 4 and 5).
#[test]
fn float_in_inline_paints_over_a_later_block_in_the_same_inline() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp("<style>body{margin:0}</style>
        <div style='width:100px'><span><div style='float:left;width:10px;height:10px;background:blue'></div>
        <div style='height:100px;background:orange'></div></span></div>", 200.0, 200.0);
    let mut pixels = tiny_skia::Pixmap::new(200, 200).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    let p = pixels.pixel(5, 5).unwrap();
    assert_eq!((p.red(), p.green(), p.blue()), (0, 0, 255), "the float paints over the block");
}

/// WPT CSS2 `block-in-inline-float-between-001`: a relatively positioned
/// inline with no line fragment (it holds only blocks and a float) still
/// offsets them (CSS 2.1 §9.4.3), and relayout does not repeat the offset.
#[test]
fn relative_inline_without_fragments_offsets_its_blocks_and_floats() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp("<style>body{margin:0}</style>
        <div><span style='position:relative;left:100px'><span id=a style='display:block'>aaa</span>
        <span id=f style='float:left'>bbb</span><span id=b style='display:block'>aaa</span></span></div>",
        800.0, 600.0);
    for pass in 0..2 {
        let (a, f, b) = (rect(&doc, "a"), rect(&doc, "f"), rect(&doc, "b"));
        assert!(near(a.x, 100.0) && near(f.x, 100.0) && near(b.x, 100.0), "pass {pass}: {a:?} {f:?} {b:?}");
        crate::frame::mark_font_layout_dirty(&mut doc.root);
        renderer.layout_engine().layout(&mut doc, 800.0);
    }
}

/// WPT CSS2 `box-display/block-in-inline-relpos-002`: a relatively
/// positioned float in an inline formatting context keeps its own offset
/// after line layout places it, beside text and inside a split inline, and
/// relayout does not repeat it (CSS 2.1 §9.4.3).
#[test]
fn relative_float_in_inline_formatting_context_keeps_its_offset() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp("<!DOCTYPE html><style>body{margin:0}
        .f{float:right;width:20px;height:10px;position:relative;right:80px}</style>
        <div style='width:200px'>text <div id=f class=f></div> more</div>
        <div style='width:200px'><span>x<div style='height:5px'></div><div id=g class=f></div></span></div>",
        800.0, 600.0);
    for pass in 0..2 {
        let (f, g) = (rect(&doc, "f"), rect(&doc, "g"));
        assert!(near(f.x, 100.0) && near(g.x, 100.0), "pass {pass}: {f:?} {g:?}");
        crate::frame::mark_font_layout_dirty(&mut doc.root);
        renderer.layout_engine().layout(&mut doc, 800.0);
    }
}

/// CSS 2.1 §10.6.7 and §17.5.4; WPT CSS2 `margin-collapse-116`: a table
/// cell is a block formatting context root, so its content height (which
/// `vertical-align: middle | bottom` centres or bottom-aligns) ends at its
/// last in-flow child's collapsed bottom margin, including a grandchild's
/// margin that collapses through that child's bottom (Chrome 154: 0 px
/// offset when both cells' content heights are 250 px).
#[test]
fn a_cells_middle_alignment_counts_a_bottom_margin_collapsing_through_its_last_child() {
    let doc = crate::tests::harness::parse_and_layout("<style>body{margin:0}table{border-spacing:0}
        td{padding:0}div{width:50px}</style><table><tr>
        <td><div id=nested><div style='height:50px;margin-bottom:200px'></div></div></td>
        <td><div id=direct style='height:50px;margin-bottom:100px'></div></td>
        <td style='vertical-align:bottom'><div id=bottom><div style='height:50px;margin-bottom:200px'></div></div></td>
        <td><div style='height:250px'></div></td></tr></table>", 800.0);
    // 50 + 200 = 250 fills the row: no middle/bottom offset.
    assert!(near(rect(&doc, "nested").y, 0.0), "nested {:?}", rect(&doc, "nested"));
    assert!(near(rect(&doc, "bottom").y, 0.0), "bottom {:?}", rect(&doc, "bottom"));
    // 50 + 100 = 150 in a 250px row: centred 50px down.
    assert!(near(rect(&doc, "direct").y, 50.0), "direct {:?}", rect(&doc, "direct"));
}
