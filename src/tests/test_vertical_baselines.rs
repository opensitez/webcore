//! Baselines and per-inline orientation in vertical inline flows
//! (css-writing-modes-4 §4.2, §5.1; css-inline-3 §4), and directional
//! overrides at paint.

fn rect(doc: &crate::types::Document, id: &str) -> crate::types::Rect {
    doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap()
}

#[test]
fn central_baseline_centres_text_of_different_sizes_in_vertical_lines() {
    // In vertical-rl under `mixed` the dominant baseline is central: a 20px
    // run after a 40px one centres on the same line (Chrome 155: both
    // spans' content areas share their horizontal centre). Sideways text
    // keeps the alphabetic baseline, so its centres differ.
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}
        div{position:absolute;top:0;writing-mode:vertical-rl;font:20px/40px sans-serif;height:300px}</style>
        <div style='left:0'><span id=a style='font-size:40px'>ab</span><span id=b>cd</span></div>
        <div style='left:100px;text-orientation:sideways'><span id=c style='font-size:40px'>ab</span><span id=d>cd</span></div>",
        400.0);
    let centre = |r: crate::types::Rect| r.x + r.w / 2.0;
    let (a, b) = (rect(&doc, "a"), rect(&doc, "b"));
    assert!((centre(a) - centre(b)).abs() <= 1.0, "central: {a:?} {b:?}");
    let (c, d) = (rect(&doc, "c"), rect(&doc, "d"));
    assert!((centre(c) - centre(d)).abs() > 2.0, "alphabetic: {c:?} {d:?}");
}

#[test]
fn upright_inline_stands_its_graphemes_inside_a_mixed_flow() {
    // css-writing-modes-4 §5.1: `text-orientation` applies to each inline
    // (WPT `wm-propagation-body-054`): an `upright` span in a `mixed`
    // vertical flow stacks its graphemes in 23px cells (20px sans-serif
    // ascent + descent), while the sideways text around it keeps its
    // horizontal advances.
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}
        div{position:absolute;top:0;left:0;writing-mode:vertical-rl;font:20px sans-serif;height:400px}</style>
        <div><span id=s>abc</span><span id=u style='text-orientation:upright'>abc</span></div>
        <div style='left:100px;text-orientation:upright'><span id=w>abc</span></div>", 400.0);
    let (sideways, upright, whole) = (rect(&doc, "s"), rect(&doc, "u"), rect(&doc, "w"));
    assert!((upright.h - whole.h).abs() < 0.5 && (upright.h - 69.0).abs() < 0.5, "{upright:?} vs {whole:?}");
    assert!(sideways.h < 50.0 && (upright.y - sideways.bottom()).abs() < 0.5, "{sideways:?} {upright:?}");
}

#[test]
fn overridden_runs_are_drawn_in_their_override_direction() {
    // WPT `bidi-override-003`: the shaper resolves bidi again. LRM sets
    // the LTR paragraph base, and LRO…PDF keeps the authored run order.
    use crate::renderer::display_list::PaintCmd;
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><div dir=rtl>&gt; <span style='direction:ltr;unicode-bidi:bidi-override'>\u{5d0}\u{5d1} &gt; ab</span> &gt;</div>", 400.0);
    let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 400.0, 200.0);
    let texts: Vec<String> = list.commands.iter().filter_map(|command| match command {
        PaintCmd::Text { text, .. } => Some(text.clone()), _ => None }).collect();
    assert!(texts.iter().any(|text| text == "\u{200E}\u{202D}\u{5d0}\u{5d1} > ab\u{202C}"), "{texts:?}");
}

#[test]
fn parallel_inline_blocks_and_tables_align_their_own_central_baseline() {
    // css-inline-3 §4.1 / CSS 2.1 §10.8.1 (WPT `inline-block-alignment-002`,
    // `inline-table-alignment-002`): in a vertical-rl line an inline-block
    // in the same writing mode aligns the central baseline of its last line
    // box, an inline-table that of its first row, with the line's, rather
    // than centring its whole margin box on it.
    // `upright` keeps the central baseline (`inline-*-alignment-004/005`).
    for orientation in ["mixed", "upright"] {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(&format!("<!doctype html><style>*{{margin:0}}
        div.v{{position:absolute;top:0;writing-mode:vertical-rl;text-orientation:{orientation};font:20px/1 sans-serif;height:300px}}
        .b{{display:inline-block;padding-left:20px;font-size:40px}}
        .t{{display:inline-table;padding-left:20px;font-size:40px}}
        .row{{display:table-row}}.blk{{display:block}}</style>
        <div class=v style='left:0'><span id=a>A</span><span class=b><span class=blk id=bf>F</span><span class=blk id=bl>L</span></span></div>
        <div class=v style='left:200px'><span id=c>A</span><span class=t><span class=row id=tf>F</span><span class=row id=tl>L</span></span></div>"),
        400.0);
    let centre = |r: crate::types::Rect| r.x + r.w / 2.0;
    let (a, first, last) = (rect(&doc, "a"), rect(&doc, "bf"), rect(&doc, "bl"));
    assert!(last.x < first.x, "vertical-rl stacks the block children right to left: {first:?} {last:?}");
    assert!((centre(a) - centre(last)).abs() <= 1.0, "{orientation} inline-block: last line {last:?} vs text {a:?}");
    let (c, first, last) = (rect(&doc, "c"), rect(&doc, "tf"), rect(&doc, "tl"));
    assert!(last.x < first.x, "rows right to left: {first:?} {last:?}");
    assert!((centre(c) - centre(first)).abs() <= 1.0, "{orientation} inline-table: first row {first:?} vs text {c:?}");
    }
}

#[test]
fn edge_aligned_atomics_give_vertical_floats_the_natural_line_width() {
    // CSS 2.1 §10.8.1 sizes a top- or bottom-aligned atomic by its outer
    // extent without combining its baseline metrics with the line's strut.
    let mut renderer = crate::Renderer::new();
    for alignment in ["top", "bottom", "baseline"] {
        let atomics = format!("<span class=edge style='vertical-align:{alignment}'>A</span><span class=parallel>B</span>");
        let doc = renderer.load_html(&format!(r#"<!doctype html><style>
            .sample {{display:flow-root;writing-mode:vertical-rl;text-orientation:sideways;height:180px;font:20px/1 sans-serif}}
            #floating {{float:left}}
            .sample span {{display:inline-block}}
            .edge {{writing-mode:horizontal-tb;width:70px;height:20px}}
            .parallel {{width:30px;height:30px}}
            </style><div id=floating class=sample>{atomics}</div><div id=regular class=sample>{atomics}</div>"#), 400.0);
        let natural = rect(&doc, "regular").w;
        if alignment == "baseline" {
            assert!(natural >= 70.0, "baseline line width: {natural}");
        } else {
            assert_eq!(natural, 70.0, "{alignment} line width");
        }
        assert_eq!(rect(&doc, "floating").w, natural, "{alignment} float width");
    }
}

#[test]
fn vertical_upright_cell_in_a_horizontal_table_is_as_wide_as_its_line() {
    // WPT `ch-units-vrl-001`: a vertical-rl upright cell holding `&nbsp;`
    // with `line-height: 5ch` is one 5ch-wide column (ch is the vertical
    // advance of `0`, ascent + descent).
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}
        table{font-size:20px;border-collapse:collapse;border:none}
        td{padding:0;height:5ch}
        tr{writing-mode:vertical-rl;text-orientation:upright;line-height:5ch}
        div{font-size:20px;writing-mode:vertical-rl;text-orientation:upright;width:5ch}</style>
        <table><tbody><tr><td id=td>&nbsp;</td></tr></tbody></table><div id=d>0</div>", 400.0);
    let (cell, div) = (rect(&doc, "td"), rect(&doc, "d"));
    assert!(div.w > 60.0, "{div:?}");
    assert!((cell.w - div.w).abs() <= 1.0, "cell {cell:?} vs 5ch {div:?}");
}
