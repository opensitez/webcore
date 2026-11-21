//! Atomic inlines (inline-blocks, images, ruby annotations) inside vertical
//! inline flow. Expected geometry is Chrome 154's (probe `atom.html`,
//! `atom2.html`): the boxes advance along the inline axis, centre on the
//! central baseline in `vertical-*` modes, and sit on the alphabetic baseline
//! in sideways modes. Text advances differ slightly from Chrome's fonts, so
//! offsets along the inline axis are compared with a tolerance.

use crate::{Document, WebCore};
use crate::types::Rect;

fn node<'a>(doc: &'a Document, id: &str) -> &'a WebCore {
    crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap()
}

fn rect(doc: &Document, id: &str) -> Rect { node(doc, id).layout.border_rect }

fn layout(body: &str) -> Document {
    super::harness::parse_and_layout(&format!(r#"<!doctype html><style>
        body{{margin:0;font:20px sans-serif}}.v{{height:200px;margin:10px}}
        .ib{{display:inline-block;width:30px;height:15px;background:red}}
        img{{width:16px;height:12px}}
        </style>{body}"#), 1280.0)
}

fn near(actual: f32, expected: f32, tolerance: f32, what: &str) {
    assert!((actual - expected).abs() <= tolerance, "{what}: {actual}, expected {expected}");
}

#[test]
fn sideways_native_choice_controls_export_their_border_baseline() {
    for mode in ["horizontal-tb", "vertical-lr", "vertical-rl", "sideways-lr", "sideways-rl"] {
        for (tag, attrs, own_baseline) in [
            ("input", "type=checkbox", true),
            ("input", "type=checkbox style='appearance:none'", false),
            ("input", "type=checkbox style='contain:layout'", false),
            ("input", "type=radio", true),
            ("input", "type=radio style='appearance:none'", false),
            ("span", "", false),
        ] {
            let widget = if tag == "input" {
                format!("<input id=widget {attrs}>")
            } else {
                "<span id=widget></span>".into()
            };
            let doc = layout(&format!(r#"<style>
                #widget,#marker {{display:inline-block;box-sizing:border-box;border:0;padding:0}}
                #widget {{width:13px;height:13px;margin:3px 7px 3px 4px}}
                #marker {{width:1px;height:1px;margin:0}}
                </style><div class=v style="writing-mode:{mode};text-orientation:sideways;
                font:16px/18px sans-serif">{widget}<span id=marker></span>Baseline</div>"#));
            let under = |r: Rect| match mode {
                "horizontal-tb" => r.bottom(),
                "sideways-lr" => r.right(),
                _ => r.x,
            };
            let expected = if own_baseline { 0.0 } else { match mode {
                "horizontal-tb" => -3.0,
                "sideways-lr" => -7.0,
                _ => 4.0,
            }};
            near(under(rect(&doc, "widget")) - under(rect(&doc, "marker")), expected, 0.1,
                &format!("{mode} {tag} {attrs}"));
        }
    }
}

#[test]
fn vertical_ltr_bidi_override_keeps_carets_and_arabic_numbers_in_source_order() {
    let mut renderer = crate::Renderer::new();
    for mode in ["vertical-rl", "vertical-lr"] {
        let doc = renderer.load_html(&format!(r#"<!doctype html><style>
            .sample {{ writing-mode:{mode}; height:200px; font:20px/1 sans-serif }}
            </style><div class=sample id=c><bdo dir=ltr><span style="text-orientation:upright">ג ד</span><span> ב א</span><br>٢ ١</bdo></div>
            <div class=sample dir=rtl>٣ ٤</div>"#), 800.0);
        let owner = node(&doc, "c");
        let text = crate::layout::inline_layout::collect_flat_text(owner);
        for (index, sample) in ["ב א", "٢ ١"].into_iter().enumerate() {
            let line = &owner.layout.line_cache[index];
            let first = text.find(sample).unwrap() - line.text_start;
            let second = first + sample.find(' ').unwrap() + 1;
            assert!(line.char_x[first] < line.char_x[second], "{mode} {sample}: {:?}", line.char_x);
        }

        let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 800.0, 500.0);
        let texts: Vec<_> = list.commands.iter().filter_map(|command| match command {
            crate::renderer::display_list::PaintCmd::Text { text, .. } => Some(text.as_str()),
            _ => None,
        }).collect();
        assert!(texts.contains(&"\u{200e}\u{202d}٢ ١\u{202c}"), "{mode}: {texts:?}");
        assert!(texts.contains(&"٤") && texts.contains(&"٣"), "{mode}: {texts:?}");
    }
}

#[test]
fn vertical_atomics_advance_along_the_inline_axis_and_centre_on_the_line() {
    for mode in ["vertical-rl", "vertical-lr"] {
        let doc = layout(&format!(r#"<div class=v id=c style="writing-mode:{mode}">ab<span class=ib id=ib></span>cd<img id=img>e</div>"#));
        let (c, ib, img) = (rect(&doc, "c"), rect(&doc, "ib"), rect(&doc, "img"));
        // The 30px-wide inline-block sets the single line's extent.
        near(c.w, 30.0, 0.5, &format!("{mode} container width"));
        near(ib.x, c.x, 0.5, &format!("{mode} inline-block x"));
        near(ib.w, 30.0, 0.01, &format!("{mode} inline-block keeps its physical width"));
        near(ib.h, 15.0, 0.01, &format!("{mode} inline-block keeps its physical height"));
        // Chrome: "ab" advances 22.25px before the box.
        near(ib.y - c.y, 22.25, 1.5, &format!("{mode} inline-block y"));
        // The image is centred on the line (Chrome: x+7 in the 30px line).
        near(img.x - c.x, 7.0, 0.75, &format!("{mode} image x"));
        assert!(img.y > ib.bottom() + 10.0, "{mode}: image follows \"cd\": {img:?} after {ib:?}");
    }
}

#[test]
fn vertical_image_centres_on_the_central_baseline_of_a_text_line() {
    for mode in ["vertical-rl", "vertical-lr"] {
        let doc = layout(&format!(r#"<div class=v id=c style="writing-mode:{mode}">ab<img id=img>e</div>
            <div class=v id=r style="writing-mode:{mode}">abe</div>"#));
        let (c, img) = (rect(&doc, "c"), rect(&doc, "img"));
        // Chrome: the image leaves the 23px text line as it is, 3px from
        // the left edge (centred to within its 0.5px metric rounding).
        near(c.w, rect(&doc, "r").w, 0.01, &format!("{mode} line extent"));
        near(img.x - c.x, (c.w - img.w) / 2.0, 0.75, &format!("{mode} image x"));
        near(img.y - c.y, 22.25, 1.5, &format!("{mode} image y"));
    }
}

#[test]
fn vertical_inline_block_keeps_its_margins_padding_and_borders() {
    let doc = layout(r#"<div class=v id=c style="writing-mode:vertical-rl"><span id=t>ab</span><span class=ib id=ib style="margin:2px 4px 6px 8px;padding:1px;border:2px solid"></span></div>"#);
    let (c, ib) = (rect(&doc, "c"), rect(&doc, "ib"));
    // Chrome: border box 36x21 at (8, 24.25); the margin box fills the 48px line.
    near(c.w, 48.0, 0.5, "line extent");
    near(ib.w, 36.0, 0.01, "border-box width");
    near(ib.h, 21.0, 0.01, "border-box height");
    near(ib.x - c.x, 8.0, 0.5, "left margin");
    near(ib.y - c.y, 24.25, 1.5, "top margin after the text");
}

#[test]
fn vertical_inline_block_with_text_lays_out_its_own_vertical_line() {
    let doc = layout(r#"<div class=v id=c style="writing-mode:vertical-rl">ab<span id=ib style="display:inline-block">xy</span>cd</div>
        <div class=v id=r style="writing-mode:vertical-rl">abxycd</div>"#);
    let (c, ib) = (rect(&doc, "c"), rect(&doc, "ib"));
    // Chrome: 23x20, shrink-wrapped along its own inline axis, in a line as
    // wide as plain text.
    near(c.w, rect(&doc, "r").w, 0.01, "line extent");
    near(ib.w, c.w, 0.01, "inline-block width");
    // Chrome's "xy" advances 20px; the platform font's advance differs.
    near(ib.h, 20.0, 2.5, "inline-block height");
    near(ib.x, c.x, 0.5, "inline-block x");
    let lines = &node(&doc, "ib").layout.line_cache;
    assert_eq!(lines.len(), 1, "one vertical line inside the inline-block");
}

#[test]
fn vertical_atomic_on_a_wrapped_flow_keeps_its_line() {
    let doc = layout(r#"<div class=v id=c style="writing-mode:vertical-rl;width:100px">aaa bbb ccc ddd<span class=ib id=ib></span>eee fff ggg</div>"#);
    let (c, ib) = (rect(&doc, "c"), rect(&doc, "ib"));
    // Chrome: the box ends the first column, which it widens to 30px.
    near(ib.right(), c.right(), 0.5, "first column");
    assert!(ib.y - c.y > 120.0 && ib.bottom() <= c.bottom() + 0.5, "{ib:?} in {c:?}");
}

#[test]
fn sideways_lr_atomic_sits_on_the_alphabetic_baseline_from_the_bottom() {
    let doc = layout(r#"<div class=v id=c style="writing-mode:sideways-lr">ab<span class=ib id=ib></span>cd</div>"#);
    let (c, ib) = (rect(&doc, "c"), rect(&doc, "ib"));
    // Chrome: x=0 in a 35px line (the text's descent hangs to the right),
    // its bottom 22.25px above the container's.
    near(ib.x, c.x, 0.5, "over edge");
    near(c.w, 35.0, 1.5, "line extent");
    near(c.bottom() - ib.bottom(), 22.25, 1.5, "inline offset from the bottom");
}

#[test]
fn vertical_ruby_annotation_sits_on_the_right_of_its_base() {
    for mode in ["vertical-rl", "vertical-lr"] {
        let doc = layout(&format!(r#"<div class=v id=c style="writing-mode:{mode}"><ruby id=base>漢<rt id=rt>かん</rt></ruby>字</div>"#));
        let (c, base, rt) = (rect(&doc, "c"), rect(&doc, "base"), rect(&doc, "rt"));
        // Chrome: base 23x40 at x+3, annotation 12x40 at x+23.5.
        assert!(rt.x + rt.w / 2.0 > base.x + base.w, "{mode}: annotation {rt:?} right of base {base:?}");
        near(rt.y, base.y, 0.5, &format!("{mode} annotation y"));
        near(rt.w, 12.0, 1.0, &format!("{mode} annotation width"));
        // Chrome's line is 34.5px with 3px under the base; ours has no such
        // gap, so only the annotation's over-side placement is compared.
        assert!(c.w > 30.0 && c.w < 35.0, "{mode}: line extent {c:?}, base {base:?}, annotation {rt:?}");
        near(rt.right(), c.right(), 1.5, &format!("{mode} annotation at the over edge"));
        // The annotation's box overlaps the base's by the boxes' leading
        // around their em boxes (Chrome: 2.5px; the font's metrics differ).
        let overlap = base.right() - rt.x;
        assert!(overlap > 0.5 && overlap < 3.5, "{mode}: overlap {overlap}, base {base:?}, annotation {rt:?}");
    }
}

#[test]
fn vertical_atomics_size_a_shrink_to_fit_wrapper_on_a_cold_layout() {
    let doc = layout(r#"<div style="float:left" id=f><div style="writing-mode:vertical-rl;height:200px">ab<span class=ib></span>cd</div></div>"#);
    // Chrome: the float shrink-wraps to the 30px line.
    near(rect(&doc, "f").w, 30.0, 0.5, "float width");
}

#[test]
fn floats_in_vertical_inline_content_take_line_relative_sides_at_block_start() {
    for (mode, class, expected) in [
        ("vertical-rl", "l", (90.0, 0.0)),
        ("vertical-lr", "r", (0.0, 150.0)),
        // Line-left is the bottom edge in sideways-lr.
        ("sideways-lr", "l", (0.0, 150.0)),
    ] {
        let doc = super::harness::parse_and_layout(&format!(r#"<!doctype html><style>
            body{{margin:0;font:20px/20px monospace}}#c{{height:200px;width:120px;margin:10px}}
            .l{{float:left;width:30px;height:50px}}.r{{float:right;width:30px;height:50px}}
            </style><div id=c style="writing-mode:{mode}">aaaa<span class={class} id=f></span>bbbbbbbbbbbbbbbb</div>"#), 1280.0);
        let (c, f) = (rect(&doc, "c"), rect(&doc, "f"));
        // Chrome 154: the float keeps its physical 30x50 size.
        near(f.w, 30.0, 0.01, &format!("{mode} float width"));
        near(f.h, 50.0, 0.01, &format!("{mode} float height"));
        near(f.x - c.x, expected.0, 0.5, &format!("{mode} float x"));
        near(f.y - c.y, expected.1, 0.5, &format!("{mode} float y"));
    }
}

#[test]
fn vertical_lines_shorten_beside_an_inline_content_float() {
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>
        body{margin:0;font:20px/20px monospace}#c{height:200px;width:120px;writing-mode:vertical-rl}
        .l{float:left;width:30px;height:50px}</style>
        <div id=c><span class=l id=f></span>bbb bbb bbb bbb bbb</div>"#, 1280.0);
    // The first column runs beside the float, 150px long, so the 19
    // monospace glyphs need two columns.
    let lines = &node(&doc, "c").layout.line_cache;
    assert!(lines.len() >= 2, "{lines:?}");
    assert!(lines[0].width <= 150.0 + 0.5, "first line fits beside the float: {:?}", lines[0]);
    near(lines[0].y, lines[1].y - lines[0].height, 0.01, "the second column follows the first");
    assert!(lines[0].y < 1.0, "the first column is beside the float, not past it: {lines:?}");
}

#[test]
fn vertical_inline_content_gives_absolute_boxes_their_static_position() {
    for (mode, text, expected_x) in [
        ("vertical-rl", "aaaa", 90.0),
        ("vertical-lr", "aaaa", 0.0),
        // The third column, 40px from the block-start edge.
        ("vertical-rl", "aaaa<br>bbbb<br>aaaa", 50.0),
    ] {
        let doc = super::harness::parse_and_layout(&format!(r#"<!doctype html><style>
            body{{margin:0;font:20px/20px monospace}}#c{{height:200px;width:120px;margin:10px;position:relative}}
            .a{{position:absolute;width:30px;height:15px}}
            </style><div id=c style="writing-mode:{mode}">{text}<span class=a id=a></span>bbbb</div>"#), 1280.0);
        let (c, a) = (rect(&doc, "c"), rect(&doc, "a"));
        // Chrome 154: "aaaa" advances 48.17px of its 20px monospace; the
        // platform monospace here may advance 11px per glyph.
        near(a.x - c.x, expected_x, 0.5, &format!("{mode} {text}: x"));
        assert!((43.5..=48.5).contains(&(a.y - c.y)), "{mode} {text}: y {}", a.y - c.y);
        near(a.w, 30.0, 0.01, &format!("{mode}: width"));
    }
}

const WARM_SOURCE: &str = r#"<!doctype html><style>body{margin:0;font:20px sans-serif}
    .v{height:200px;margin:10px}.ib{display:inline-block;width:30px;height:15px;background:rgb(255,0,0)}
    img{width:16px;height:12px}</style>
    <div class=v id=c1 style="writing-mode:vertical-rl">ab<span class=ib id=ib1></span>cd<img id=img1>e</div>
    <div class=v id=c2 style="writing-mode:vertical-lr">ab<span class=ib id=ib2></span>cd<img id=img2>e</div>
    <div class=v id=c3 style="writing-mode:vertical-lr"><ruby id=base>漢<rt id=rt>かん</rt></ruby>字</div>
    <p id=other>other</p>"#;

const WARM_IDS: [&str; 7] = ["ib1", "img1", "ib2", "img2", "base", "rt", "c3"];

fn frame_rects(frame: &crate::frame::EngineFrame) -> Vec<Rect> {
    WARM_IDS.iter().map(|id| {
        let node = frame.doc.get_element_by_id(id).and_then(|node| frame.doc.get_node(node)).unwrap();
        node.layout.border_rect
    }).collect()
}

#[test]
fn vertical_atomics_keep_their_geometry_across_warm_relayouts() {
    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(WARM_SOURCE), 800.0, 900.0);
    frame.update_frame();
    let cold = frame_rects(&frame);
    // Unrelated paint and geometry changes, then a round trip of the flow's
    // own height, relayout the vertical flows from retained state.
    let other = frame.doc.get_element_by_id("other").unwrap();
    frame.doc.set_attribute(other, "style", "color:blue;height:40px");
    frame.update_frame();
    assert_eq!(frame_rects(&frame), cold, "after an unrelated change");
    for id in ["c1", "c2", "c3"] {
        let node = frame.doc.get_element_by_id(id).unwrap();
        frame.doc.set_attribute(node, "class", "");
        frame.update_frame();
        frame.doc.set_attribute(node, "class", "v");
        frame.update_frame();
    }
    assert_eq!(frame_rects(&frame), cold, "after the flows' own round trips");
}

#[test]
fn vertical_inline_block_paints_its_background_at_its_physical_rect() {
    let doc = layout(r#"<div class=v id=c style="writing-mode:vertical-rl">ab<span id=ib style="display:inline-block;width:30px;height:15px;background:rgb(1,2,3)"></span>cd</div>"#);
    let ib = rect(&doc, "ib");
    let list = crate::renderer::display_list_builder::build_display_list_full_with_font_system(
        &doc.root, 800.0, 600.0, 0.0, 0.0, 0, 0, &Default::default(), "", None);
    let mut depth = 0i32;
    let mut found = None;
    for command in &list.commands {
        match command {
            crate::renderer::display_list::PaintCmd::PushTransform { .. } => depth += 1,
            crate::renderer::display_list::PaintCmd::PopTransform => depth -= 1,
            crate::renderer::display_list::PaintCmd::FillRect { rect, color, .. }
                if (color.r, color.g, color.b) == (1, 2, 3) => found = Some((*rect, depth)),
            _ => {}
        }
    }
    let (painted, depth) = found.expect("the inline-block background paints");
    assert_eq!(depth, 0, "not inside a line's rotation");
    for (a, b) in [(painted.x, ib.x), (painted.y, ib.y), (painted.w, ib.w), (painted.h, ib.h)] {
        near(a, b, 0.01, &format!("painted {painted:?} vs border box {ib:?}"));
    }
}

/// Absolute boxes in flows whose inline-start is the bottom edge (probe
/// `vtab/abs2.html`, `abs3.html`): the static point is the box's line-left
/// edge for ltr, its line-right edge for rtl; line-left is the bottom edge in
/// sideways-lr and the top edge otherwise.
#[test]
fn vertical_static_positions_use_the_bottom_edge_when_inline_start_is_the_bottom() {
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>
        body{margin:0;font:20px/20px monospace}.v{height:200px;width:120px;margin:10px;position:relative}
        .a{position:absolute;width:30px;height:15px;margin:1px 2px 3px 4px}
        </style><div class=v id=c style="writing-mode:sideways-lr">aaaa<span class=a id=c1></span>bbbb</div>
        <div class=v id=r style="writing-mode:vertical-rl">aaaa<span class=a id=r1></span>bbbb</div>
        <div class=v id=e style="writing-mode:vertical-rl;direction:rtl">אאאא<span class=a id=e1></span>בבבב</div>"#, 1280.0);
    let (c, c1) = (rect(&doc, "c"), rect(&doc, "c1"));
    // Chrome: the margin box ends 48.17px ("aaaa") above the content bottom,
    // at the block-start (left) edge.
    near(c1.x - c.x, 4.0, 0.01, "sideways-lr x");
    // The same advance a top-start flow puts above its box.
    let advance = rect(&doc, "r1").y - 1.0 - rect(&doc, "r").y;
    near(c.bottom() - (c1.bottom() + 3.0), advance, 0.05, "sideways-lr static bottom edge");
    assert!(advance > 30.0, "\"aaaa\" advance {advance}");
    let (e, e1) = (rect(&doc, "e"), rect(&doc, "e1"));
    // Right-to-left text runs bottom-up: the box ends where "אאאא" ends.
    near(e.right() - e1.right(), 2.0, 0.01, "vertical-rl rtl x");
    let gap = e.bottom() - (e1.bottom() + 3.0);
    assert!(gap > 20.0 && gap < 100.0, "box sits above the first word: {e1:?} in {e:?}");
}

/// Inline-blocks whose writing mode differs from the vertical flow (probe
/// `vtab/orth.html`): they lay out in their own mode and stand in the line
/// as one slot; an orthogonal one's width sets the line's extent.
#[test]
fn orthogonal_and_parallel_inline_blocks_take_a_slot_in_vertical_lines() {
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>
        body{margin:0;font:20px/20px monospace}.v{height:200px;margin:10px}
        .h{display:inline-block;writing-mode:horizontal-tb}
        </style><div class=v id=a style="writing-mode:vertical-rl">ab<span class=h id=a1>xyz</span>cd</div>
        <div class=v id=b style="writing-mode:vertical-rl">ab<span class=h id=b1 style="width:50px;height:30px"></span>cd</div>
        <div class=v id=c style="writing-mode:vertical-lr">ab<span class=h id=c1>xy</span>cd</div>
        <div class=v id=e style="writing-mode:vertical-rl">ab<span class=h id=e1 style="writing-mode:vertical-lr">xyz</span>cd</div>"#, 1280.0);
    let (a, a1) = (rect(&doc, "a"), rect(&doc, "a1"));
    // Chrome: 36.13x20 at the line's left, after "ab" (24.09px).
    near(a1.h, 20.0, 0.01, "horizontal inline-block height");
    near(a.w, a1.w, 0.01, "the box sets the line's extent");
    near(a1.x, a.x, 0.01, "box spans the line");
    let after_ab = a1.y - a.y;
    assert!(after_ab > 18.0 && after_ab < 30.0, "after \"ab\": {a1:?}");
    assert!(a1.w > 30.0 && a1.w < 42.0, "one line of \"xyz\": {a1:?}");
    let (b, b1) = (rect(&doc, "b"), rect(&doc, "b1"));
    near(b1.w, 50.0, 0.01, "fixed width");
    near(b1.h, 30.0, 0.01, "fixed height");
    near(b.w, 50.0, 0.01, "line extent");
    let (c, c1) = (rect(&doc, "c"), rect(&doc, "c1"));
    near(c1.x, c.x, 0.01, "vertical-lr box spans the line");
    near(c.w, c1.w, 0.01, "vertical-lr line extent");
    // A vertical-lr inline-block in vertical-rl text is parallel: 20 wide,
    // "xyz" tall.
    let (e, e1) = (rect(&doc, "e"), rect(&doc, "e1"));
    near(e1.w, 20.0, 0.5, "parallel box width");
    assert!(e1.h > 30.0 && e1.h < 42.0, "parallel box height: {e1:?}");
    near(e1.y - e.y, after_ab, 0.05, "parallel box after \"ab\"");
}

/// CSS 2.1 §9.4.3: relative offsets are physical. A relatively positioned
/// atomic in a vertical line keeps the vertical flow (it made
/// the whole box fall back to horizontal layout) and moves by its physical
/// `left`/`top` (WPT css-writing-modes `box-offsets-rel-pos-*`).
#[test]
fn relative_boxes_in_vertical_lines_move_by_physical_offsets() {
    let doc = layout(r#"<div class=v style="writing-mode:vertical-rl">
        <span id=a class=ib></span><span id=b class=ib></span></div>
        <div class=v style="writing-mode:vertical-rl">
        <span id=c class=ib></span><span id=d class=ib style="position:relative;left:-30px;top:40px"></span></div>"#);
    let (b, d) = (rect(&doc, "b"), rect(&doc, "d"));
    let (a, c) = (rect(&doc, "a"), rect(&doc, "c"));
    near(c.x - a.x, 0.0, 0.5, "static sibling keeps its column");
    near(d.x - b.x, -30.0, 0.5, "left offset along x");
    near((d.y - c.y) - (b.y - a.y), 40.0, 0.5, "top offset along y");
}

/// A relatively positioned inline box keeps its container's vertical flow
/// (it made the box fall back to horizontal layout): its box and its
/// absolutely positioned descendants move by the physical offset, and paint
/// turns the offset into the line's logical axes (WPT css-position
/// `static-position/vrl-*`, `vlr-*`).
#[test]
fn relative_inline_boxes_keep_the_vertical_flow_and_move_by_physical_offsets() {
    use crate::renderer::display_list::PaintCmd;
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(r#"<!doctype html><style>body{margin:0;font:20px sans-serif}
        div{position:absolute;top:0;height:200px;writing-mode:vertical-rl}</style>
        <div style="left:100px">ab<span id=s>cdefg</span><span id=r style="position:relative;left:-6px;top:10px">cdefg<b id=abs style="position:absolute">e</b></span></div>"#, 400.0);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    let (s, r) = (rect("s"), rect("r"));
    assert!(r.h > r.w && s.h > s.w, "the spans stay in a vertical line: {s:?} {r:?}");
    near(r.x - s.x, -6.0, 0.5, "left offset along x");
    near(r.y - s.bottom(), 10.0, 0.5, "top offset along y");
    let abs = rect("abs");
    assert!(abs.y >= r.bottom() - 1.0 && (abs.x - r.x).abs() < 6.0, "static position follows the span: {abs:?} {r:?}");
    // Paint: in vertical-rl a line's logical x runs down and logical y left.
    let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 400.0, 300.0);
    let texts: Vec<(f32, f32)> = list.commands.iter().filter_map(|command| match command {
        PaintCmd::Text { text, x, y, .. } if text.contains("cdefg") => Some((*x, *y)), _ => None }).collect();
    assert_eq!(texts.len(), 2, "{texts:?}");
    near(texts[1].0 - texts[0].0, r.y - s.y, 0.5, "top:10px is logical +x");
    near(texts[1].1 - texts[0].1, 6.0, 0.5, "left:-6px is logical +y");
}

/// css-position-3 §3.4 and §4.1: translating an LTR relative inline inside
/// an RTL vertical line moves its in-flow and absolute descendants together.
#[test]
fn opposite_direction_relative_inline_text_paints_at_its_shifted_box() {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf")).expect("WPT Ahem");
    let mut renderer = crate::Renderer::from_font_system(fonts);
    let mut ink = |hidden: &str| {
        let html = format!(r#"<!doctype html><style>
            body {{ writing-mode:vertical-rl }}
            .sample {{ position:relative; direction:rtl; height:400px;
                border:3px solid; padding:2px; color:transparent; font:16px/1 Ahem }}
            .anchor {{ position:relative; direction:ltr; inset-inline-start:2px; inset-block-start:2px }}
            .abs {{ position:absolute; display:inline }}
            .abs, .flow {{ color:red }}
            {hidden} {{ visibility:hidden }}
            </style><div class=sample>XXX<span class=anchor>XX<div class=abs>XXXXX</div><span class=flow>XXXXX</span></span></div>"#);
        let mut doc = renderer.load_html_vp(&html, 200.0, 460.0);
        let mut pixels = tiny_skia::Pixmap::new(200, 460).unwrap();
        renderer.render(&mut doc, &mut pixels, 1.0);
        pixels.pixels().iter().enumerate().filter_map(|(index, pixel)| {
            (pixel.red() == 255 && pixel.green() == 0 && pixel.blue() == 0).then_some(index)
        }).collect::<Vec<_>>()
    };
    let abs = ink(".flow");
    let in_flow = ink(".abs");
    assert_eq!(abs.len(), 16 * 80, "absolute glyph extent");
    assert_eq!(in_flow.len(), abs.len(), "in-flow glyph extent");
    assert_eq!(in_flow.first(), abs.first(), "both paints start at their shifted rect");
    assert_eq!(in_flow.last(), abs.last(), "both paints end at their shifted rect");
}
