//! css-overflow-4 §5.4 line clamping in vertical writing modes, and the
//! legacy `-webkit-box` laid out as a flexbox (Compat). Expected values come
//! from WPT css-grid `grid-align-baseline-line-clamp-002`/`-003` and compat
//! `webkit-box-item-shrink-001`/`-002` (Chrome 157 passes them).

fn frame(body: &str) -> crate::frame::EngineFrame {
    let doc = crate::parse_html(&format!(
        "<!doctype html><html><body style='margin:0'><style>\
         .c{{display:-webkit-box;-webkit-box-orient:vertical;-webkit-line-clamp:3;overflow:hidden;\
         border:solid 10px;font-size:40px;line-height:0}}\
         span{{display:inline-block;width:1em;height:1em}}</style>{body}</body></html>"));
    let mut frame = crate::frame::EngineFrame::new(doc, 800.0, 600.0);
    frame.update_frame();
    frame
}

fn rect(frame: &crate::frame::EngineFrame, id: &str) -> crate::types::Rect {
    frame.doc.find_webcore(frame.doc.get_element_by_id(id).unwrap()).unwrap().layout.border_rect
}

const FIVE: &str = "<span></span><br><span></span><br><span></span><br><span></span><br><span></span>";

/// A clamp over a block descendant in a vertical flow ends the box after the
/// third 40px line along its block axis (physical x): 120px of columns plus
/// the 10px borders, in both block flow directions. The wrapping block keeps
/// its block-start edge on the container's (the right edge in vertical-rl).
#[test]
fn vertical_clamp_over_a_wrapping_block_ends_after_its_third_line() {
    let frame = frame(&format!(r#"
<div class=c id=rl style="writing-mode:vertical-rl;height:100px"><div id=rl1>{FIVE}</div></div>
<div class=c id=lr style="writing-mode:vertical-lr;height:100px"><div>{FIVE}</div></div>
<div class=c id=nested style="writing-mode:vertical-rl;height:100px"><span></span><div>{FIVE}</div></div>
<div class=c id=three style="writing-mode:vertical-rl;height:100px"><div>{}</div></div>
"#, "<span></span><br><span></span><br><span></span>"));
    assert_eq!(["rl", "lr", "nested", "three"].map(|id| rect(&frame, id).w), [140.0; 4]);
    let (outer, inner) = (rect(&frame, "rl"), rect(&frame, "rl1"));
    assert_eq!(inner.right(), outer.right() - 10.0, "the wrapping block starts at the right content edge");
}

/// The intrinsic block size of a vertical clamp container counts only its
/// kept lines, its own or its descendants', so a grid row track sizes to
/// 120px of columns (WPT css-grid `grid-align-baseline-line-clamp-002`:
/// the clamp box sits at offset-x 10 in a 160px-wide grid, not 90).
#[test]
fn vertical_clamp_containers_size_grid_tracks_to_their_kept_lines() {
    let grid = "display:grid;grid-auto-flow:column;inline-size:100px;padding:10px;line-height:0;writing-mode:vertical-rl";
    let frame = frame(&format!(r#"
<div id=g1 style="{grid}"><div class=c id=own>{FIVE}</div></div>
<div id=g2 style="{grid}"><div class=c id=wrap><div>{FIVE}</div></div></div>
"#));
    for (grid, item) in [("g1", "own"), ("g2", "wrap")] {
        assert_eq!((rect(&frame, grid).w, rect(&frame, item).w), (160.0, 140.0), "{grid}");
        assert_eq!(rect(&frame, item).x - rect(&frame, grid).x, 10.0, "{grid}");
    }
}

/// Compat: a vertical `-webkit-box` without a `-webkit-legacy` clamp is a
/// column flexbox; with the clamp it stays a `flow-root` block container.
/// Items of either orientation have no automatic minimum size, so a
/// `-webkit-box-flex: 1` item shrinks to the 50px box (WPT compat
/// `webkit-box-item-shrink-001`/`-002`).
#[test]
fn legacy_webkit_box_is_a_flexbox_whose_items_shrink_below_their_content() {
    let frame = frame(r#"
<div id=col style="display:-webkit-box;-webkit-box-orient:vertical;width:50px;height:50px">
  <div id=col1 style="-webkit-box-flex:1;height:100px"><span style="width:10px;height:100px"></span></div></div>
<div id=row style="display:-webkit-box;width:50px;height:50px">
  <div id=row1 style="-webkit-box-flex:1"><span style="width:100px;height:10px"></span></div></div>
<div id=clamp style="display:-webkit-box;-webkit-box-orient:vertical;-webkit-line-clamp:1">a</div>
"#);
    let display = |id: &str| frame.doc.find_webcore(frame.doc.get_element_by_id(id).unwrap()).unwrap().used_display();
    assert_eq!(["col", "row", "clamp"].map(display),
        [crate::types::Display::Flex, crate::types::Display::Flex, crate::types::Display::FlowRoot]);
    let col = frame.doc.find_webcore(frame.doc.get_element_by_id("col").unwrap()).unwrap();
    assert_eq!(col.style.layout.flex_direction, crate::types::FlexDirection::Column);
    assert_eq!(rect(&frame, "col1").h, 50.0);
    assert_eq!(rect(&frame, "row1").w, 50.0);
    assert_eq!(frame.doc.computed_style_property_current(frame.doc.get_element_by_id("col").unwrap(), "display"),
        "-webkit-box");
}

/// A clamp container's last baseline in a vertical grid is its clamped
/// line's, not that of a hidden line past its block-end edge, which would
/// be clamped to its border box (WPT css-grid
/// `grid-align-baseline-line-clamp-002`/`-003`, last baseline: the 30px
/// item sits at offset-x 25 in vertical-rl and 105 in vertical-lr).
#[test]
fn vertical_clamp_containers_last_baseline_is_their_clamped_lines() {
    let grid = "display:grid;grid-auto-flow:column;inline-size:100px;padding:10px;line-height:0;align-items:last baseline";
    let frame = frame(&format!(r#"
<div id=rl style="{grid};writing-mode:vertical-rl"><div id=rl1 style="font-size:30px"><span></span></div><div class=c id=rl2><div>{FIVE}</div></div></div>
<div id=lr style="{grid};writing-mode:vertical-lr"><div id=lr1 style="font-size:30px"><span></span></div><div class=c id=lr2><div>{FIVE}</div></div></div>
"#));
    let offset = |grid: &str, item: &str| rect(&frame, item).x - rect(&frame, grid).x;
    assert_eq!([offset("rl", "rl1"), offset("rl", "rl2")], [25.0, 10.0]);
    assert_eq!([offset("lr", "lr1"), offset("lr", "lr2")], [105.0, 10.0]);
}

/// A `fieldset` in a legacy `-webkit-box` keeps its content-based minimum
/// (no engine compresses it; WPT compat `webkit-box-item-shrink-001`, the
/// 140px fieldset), while a `div` beside the same content shrinks.
#[test]
fn legacy_webkit_box_does_not_compress_a_fieldset() {
    let frame = frame(r#"
<div style="display:-webkit-box;width:50px;height:50px">
  <fieldset id=f style="-webkit-box-flex:1;padding:0;margin:0;border:0"><span style="width:100px;height:10px"></span></fieldset></div>
"#);
    assert_eq!(rect(&frame, "f").w, 100.0);
}

/// css-overflow-4 §5.3: a right-to-left clamped line is broken again with
/// room for the block ellipsis like a left-to-right one (`unicode-bidi:
/// plaintext` paragraphs too, covered by the WPT file). The content that no
/// longer fits beside it moves past the clamp point (WPT
/// `block-ellipsis-bidi-003`: the red words after the 12ch that fit beside
/// the 13ch string are displaced).
#[test]
fn right_to_left_clamped_lines_make_room_for_the_block_ellipsis() {
    let words = "<span id={p}1 style='width:25px;height:10px'></span> <span style='width:25px;height:10px'></span> \
        <span id={p}3 style='width:25px;height:10px'></span> <span style='width:25px;height:10px'></span>";
    let frame = frame(&format!(r#"
<div style="width:100px;line-clamp:1 'WWWWW';font:16px/20px monospace;direction:ltr">{}</div>
<div style="width:100px;line-clamp:1 'WWWWW';font:16px/20px monospace;direction:rtl">{}</div>
"#, words.replace("{p}", "l"), words.replace("{p}", "r")));
    for prefix in ["l", "r"] {
        let (first, third) = (rect(&frame, &format!("{prefix}1")), rect(&frame, &format!("{prefix}3")));
        assert!(third.y > first.y, "{prefix}: the third word is displaced past the clamp point");
    }
}

/// A clamp counting into a block inside an inline box (block-in-inline,
/// CSS 2.1 §9.2.1.1) of a vertical flow: the box ends after the third line,
/// the block's first, and its last baseline is that line's (WPT css-grid
/// `grid-align-baseline-line-clamp-002`/`-003`, "Block within inline": the
/// 30px item sits at offset-x 25 in vertical-rl, the clamp box at 10).
#[test]
fn vertical_clamp_counts_into_a_block_inside_an_inline_box() {
    let grid = "display:grid;grid-auto-flow:column;inline-size:100px;padding:10px;line-height:0";
    let flow = "<span></span><br><i><span></span><div id={}><span></span><br><span></span><br><span></span></div></i>";
    let frame = frame(&format!(r#"
<div id=g style="{grid};align-items:last baseline;writing-mode:vertical-rl"><div id=g1 style="font-size:30px"><span></span></div><div class=c id=g2>{}</div></div>
<div id=f style="{grid};align-items:first baseline;writing-mode:vertical-rl"><div id=f1 style="font-size:30px"><span></span></div><div class=c id=f2>{}</div></div>
"#, flow.replace("{}", "gd"), flow.replace("{}", "fd")));
    let offset = |grid: &str, item: &str| rect(&frame, item).x - rect(&frame, grid).x;
    assert_eq!(rect(&frame, "g2").w, 140.0, "three 40px lines and the 10px borders");
    assert_eq!([offset("g", "g1"), offset("g", "g2")], [25.0, 10.0]);
    assert_eq!([offset("f", "f1"), offset("f", "f2")], [105.0, 10.0]);
    // The block follows the two lines: its first line is the clamped third.
    assert_eq!(rect(&frame, "gd").right(), rect(&frame, "g2").right() - 10.0 - 80.0);
}
