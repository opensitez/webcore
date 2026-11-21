//! CSS 2.1 §9.2.1.1 block-in-inline in vertical writing modes: a block
//! inside an inline box of a vertical flow takes its place between the lines
//! along the block axis (physical x) and spans the flow's inline size.
//! Expected values follow Chrome 157 (`aa<br><i>bb<div>ccc</div>dd</i>` in a
//! 200px-tall vertical-rl box: four 20px columns, the block third, 20x200).

fn frame(body: &str) -> crate::frame::EngineFrame {
    let doc = crate::parse_html(&format!(
        "<!doctype html><html><body style='margin:0'><style>\
         .c{{height:200px;font-size:20px;line-height:0;float:left}}\
         span{{display:inline-block;width:1em;height:1em}}</style>{body}</body></html>"));
    let mut frame = crate::frame::EngineFrame::new(doc, 800.0, 600.0);
    frame.update_frame();
    frame
}

fn rect(frame: &crate::frame::EngineFrame, id: &str) -> crate::types::Rect {
    frame.doc.find_webcore(frame.doc.get_element_by_id(id).unwrap()).unwrap().layout.border_rect
}

const FLOW: &str = "<span id=a></span><br><i><span id=b></span><div id=d><span></span></div><span id=e></span></i>";

#[test]
fn a_block_inside_an_inline_box_stacks_between_vertical_lines() {
    let frame = frame(&format!(r#"
<div class=c id=rl style="writing-mode:vertical-rl">{FLOW}</div>
<div class=c id=lr style="writing-mode:vertical-lr">{}</div>
"#, FLOW.replace("id=", "id=l")));
    let rl = rect(&frame, "rl");
    assert_eq!((rl.w, rl.h), (80.0, 200.0), "four 20px columns");
    let column = |id: &str| { let r = rect(&frame, id); (r.x - rl.x, r.w) };
    assert_eq!(column("a"), (60.0, 20.0), "first line at the right");
    assert_eq!(column("b"), (40.0, 20.0), "the inline's first fragment");
    let d = rect(&frame, "d");
    assert_eq!((d.x - rl.x, d.y - rl.y, d.w, d.h), (20.0, 0.0, 20.0, 200.0), "the block spans the inline size");
    assert_eq!(column("e"), (0.0, 20.0), "the continuation after the block");
    let lr = rect(&frame, "lr");
    assert_eq!((lr.w, lr.h), (80.0, 200.0));
    let column = |id: &str| rect(&frame, id).x - lr.x;
    assert_eq!([column("la"), column("lb"), column("ld"), column("le")], [0.0, 20.0, 40.0, 60.0]);
}

/// Block-axis margins of the block take space along the flow (Chrome 157:
/// `margin: 7px 3px 11px 13px` on the block in vertical-rl puts it 3px
/// left of the second column and the continuation 13px further, the box
/// 96px wide; its top margin moves it down 7px and it is 182px tall).
#[test]
fn a_split_blocks_margins_rotate_with_the_flow() {
    let frame = frame(&format!(r#"<div class=c id=rl style="writing-mode:vertical-rl">{}</div>"#,
        FLOW.replace("id=d", "id=d style='margin:7px 3px 11px 13px'")));
    let rl = rect(&frame, "rl");
    let d = rect(&frame, "d");
    assert_eq!(rl.w, 96.0);
    assert_eq!((d.x - rl.x, d.y - rl.y, d.w, d.h), (33.0, 7.0, 20.0, 182.0));
    assert_eq!(rect(&frame, "e").x - rl.x, 0.0);
}

/// Debug dump (ignored): the paint commands of WPT
/// `central-baseline-alignment-002` (upright Ahem at 60/120/30px).
#[test]
#[ignore]
fn dump_central_baseline_alignment_002() {
    use crate::renderer::display_list::PaintCmd;
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    let _ = fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf"));
    let mut renderer = crate::Renderer::from_font_system(fonts);
    // `WC_DUMP_HTML` names another page to dump.
    let html = std::env::var("WC_DUMP_HTML").ok().and_then(|path| std::fs::read_to_string(path).ok())
        .unwrap_or_else(|| "<!doctype html><style>body{margin:0}div{color:orange;font:60px/1.5 Ahem;\
        height:4em;text-orientation:upright;writing-mode:vertical-rl}#b{color:blue;font-size:2em}#o{font-size:.5em}</style>\
        <div>A<span id=b>B</span><span id=o>O</span></div>".to_string());
    let doc = renderer.load_html_vp(&html, 400.0, 300.0);
    let list = crate::renderer::display_list_builder::build_display_list_full_with_font_system(&doc.root, 400.0, 300.0,
        0.0, 0.0, 0, 0, &Default::default(), "", Some(&mut renderer.font_system as *mut _));
    for command in &list.commands {
        match command {
            PaintCmd::Text { x, y, text, font_size, line_height, decoration, .. } =>
                eprintln!("TEXT {text:?} x={x} y={y} size={font_size} lh={line_height} underline={}",
                    decoration.underline),
            PaintCmd::PushTransform { transform, .. } => eprintln!("PUSH {transform:?}"),
            PaintCmd::PopTransform => eprintln!("POP"),
            _ => {}
        }
    }
}

#[test]
fn a_vertical_decorating_boxs_lines_reach_the_text_around_its_block_children() {
    // css-text-decor-3 §2.1: an underlined vertical inline-block propagates
    // its underline to its anonymous blocks' text, before and after a block
    // child, parallel or orthogonal (Chrome 157 underlines all three pieces
    // of each box; WPT css-text-decor `text-decoration-inset-orthogonal-block-001`).
    // The vertical pass lays those blocks out again after the first pass, so
    // it propagates again; warm relayouts must not stack the lines twice.
    use crate::renderer::display_list::PaintCmd;
    let mut frame = crate::frame::EngineFrame::new(crate::parse_html("<!doctype html><style>body{font-size:40px}</style>\
        <u id=a style='display:inline-block;writing-mode:vertical-rl'>vert<div>same</div>text</u>\
        <u style='display:inline-block;writing-mode:sideways-lr'>side<div>same</div>text</u>\
        <u style='display:inline-block;writing-mode:vertical-rl'>orth<div style='writing-mode:horizontal-tb'>horiz</div>tail</u>\
        <div id=d style='writing-mode:vertical-rl;text-decoration:underline;display:inline-block'>aa<div>bb</div>cc</div>"),
        800.0, 600.0);
    frame.update_frame();
    // (text, underlined, number of decorating layers) of every painted run.
    let runs = |frame: &crate::frame::EngineFrame| {
        let list = crate::renderer::display_list_builder::build_display_list(&frame.doc.root, 800.0, 600.0);
        list.commands.iter().filter_map(|command| match command {
            PaintCmd::Text { text, decoration, .. } if !text.trim().is_empty() =>
                Some((text.clone(), decoration.underline, decoration.layers.as_ref().map_or(1, |layers| layers.len().max(1)))),
            _ => None,
        }).collect::<Vec<_>>()
    };
    let cold = runs(&frame);
    for word in ["vert", "same", "text", "side", "orth", "horiz", "tail", "aa", "bb", "cc"] {
        assert!(cold.iter().any(|(text, underline, layers)| text == word && *underline && *layers == 1),
            "{word} is underlined once: {cold:?}");
    }
    // Warm relayouts of the decorating boxes (their inline size round trip,
    // a viewport resize) keep exactly one underline per run.
    for id in ["a", "d"] {
        let node = frame.doc.get_element_by_id(id).unwrap();
        let style = frame.doc.get_attribute(node, "style").unwrap_or_default();
        frame.doc.set_attribute(node, "style", &format!("{style};height:300px"));
        frame.update_frame();
        frame.doc.set_attribute(node, "style", &style);
        frame.update_frame();
    }
    frame.resize(700.0, 500.0);
    frame.update_frame();
    frame.resize(800.0, 600.0);
    frame.update_frame();
    assert_eq!(runs(&frame), cold, "after warm relayouts");
}
