//! Flex layout in vertical writing modes: main/cross axes, alignment and
//! wrapping follow the container's logical axes. Expected offsets are
//! Chrome 154's, relative to the container's border box.

use crate::{Document, WebCore};

fn node<'a>(doc: &'a Document, id: &str) -> &'a WebCore {
    crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap()
}

/// Each item's (x, y, w, h) relative to the 200x150 flex container.
fn items(container_style: &str, item_styles: &[&str]) -> Vec<(f32, f32, f32, f32)> {
    let children: String = item_styles.iter().enumerate()
        .map(|(index, style)| format!("<div id=i{index} class=i style=\"{style}\"></div>"))
        .collect();
    let doc = super::harness::parse_and_layout(&format!(r#"<!doctype html><style>
        body{{margin:0}}#c{{display:flex;width:200px;height:150px}}
        .i{{width:30px;height:20px}}
        </style><div id=c style="{container_style}">{children}</div>"#), 1280.0);
    let origin = node(&doc, "c").layout.border_rect;
    (0..item_styles.len()).map(|index| {
        let rect = node(&doc, &format!("i{index}")).layout.border_rect;
        (rect.x - origin.x, rect.y - origin.y, rect.w, rect.h)
    }).collect()
}

fn assert_items(container: &str, item_styles: &[&str], expected: &[(f32, f32, f32, f32)]) {
    let actual = items(container, item_styles);
    for (index, (a, e)) in actual.iter().zip(expected).enumerate() {
        assert!((a.0 - e.0).abs() < 0.5 && (a.1 - e.1).abs() < 0.5
            && (a.2 - e.2).abs() < 0.5 && (a.3 - e.3).abs() < 0.5,
            "{container}: item {index} at {a:?}, expected {e:?}");
    }
}

#[test]
fn vertical_flex_row_runs_down_the_inline_axis_from_block_start() {
    let two = ["", ""];
    assert_items("writing-mode:vertical-rl", &two, &[(170.0, 0.0, 30.0, 20.0), (170.0, 20.0, 30.0, 20.0)]);
    assert_items("writing-mode:vertical-rl;direction:rtl", &two,
        &[(170.0, 130.0, 30.0, 20.0), (170.0, 110.0, 30.0, 20.0)]);
    assert_items("writing-mode:sideways-lr", &two, &[(0.0, 130.0, 30.0, 20.0), (0.0, 110.0, 30.0, 20.0)]);
    assert_items("writing-mode:vertical-rl;flex-direction:row-reverse;align-items:start", &two,
        &[(170.0, 130.0, 30.0, 20.0), (170.0, 110.0, 30.0, 20.0)]);
}

#[test]
fn vertical_flex_alignment_uses_logical_start_and_end() {
    let two = ["", ""];
    assert_items("writing-mode:vertical-rl;justify-content:flex-end;align-items:flex-end", &two,
        &[(0.0, 110.0, 30.0, 20.0), (0.0, 130.0, 30.0, 20.0)]);
    assert_items("writing-mode:vertical-lr;justify-content:center;align-items:center", &two,
        &[(85.0, 55.0, 30.0, 20.0), (85.0, 75.0, 30.0, 20.0)]);
    // Stretch fills the cross (physical x) axis.
    assert_items("writing-mode:vertical-rl", &["width:auto", ""],
        &[(0.0, 0.0, 200.0, 20.0), (170.0, 20.0, 30.0, 20.0)]);
}

#[test]
fn vertical_flex_column_and_wrapped_lines_advance_along_the_block_axis() {
    let two = ["", ""];
    assert_items("writing-mode:vertical-rl;flex-direction:column", &two,
        &[(170.0, 0.0, 30.0, 20.0), (140.0, 0.0, 30.0, 20.0)]);
    assert_items("writing-mode:vertical-rl;flex-wrap:wrap;height:30px", &two,
        &[(170.0, 0.0, 30.0, 20.0), (70.0, 0.0, 30.0, 20.0)]);
}

#[test]
fn vertical_flex_column_measures_stretched_text_at_its_inline_size() {
    let mut fonts = webcanvas::fonts::new_font_system();
    let ahem = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt/fonts/Ahem.ttf");
    fonts.db_mut().load_font_file(ahem).expect("WPT Ahem");
    let mut renderer = crate::Renderer::from_font_system(fonts);

    for (writing_mode, expected_x) in [("vertical-rl", 0.0), ("vertical-lr", 64.0)] {
        let html = format!(r#"<!doctype html><style>
            body {{ margin: 0 }}
            #host {{ display: flex; width: 96px; height: 96px }}
            #column {{
                display: flex; writing-mode: {writing_mode}; flex: 1 1 0;
                min-width: 0; flex-direction: column; justify-content: flex-end;
                white-space: pre-wrap; font: 16px/1 Ahem;
            }}
            </style><div id="host"><div id="column"><div id="text">x xxxxxxxxx</div></div></div>"#);
        let doc = renderer.load_html_vp(&html, 512.0, 448.0);
        let rect = node(&doc, "text").layout.border_rect;
        assert_eq!((rect.x, rect.y, rect.w, rect.h), (expected_x, 0.0, 32.0, 96.0), "{writing_mode}");
    }
}

/// Each text item's (x, y, w, h) in a 200x300 flex container; items hold
/// "ab" at the given font sizes with `line-height: 1`.
fn text_items(container_style: &str, item_styles: &[&str]) -> Vec<(f32, f32, f32, f32)> {
    let children: String = item_styles.iter().enumerate()
        .map(|(index, style)| format!("<div id=i{index} style=\"{style}\">ab</div>"))
        .collect();
    let doc = super::harness::parse_and_layout(&format!(r#"<!doctype html><style>
        body{{margin:0}}#c{{display:flex;width:200px;height:300px;font-family:monospace;line-height:1}}
        </style><div id=c style="{container_style}">{children}</div>"#), 1280.0);
    let origin = node(&doc, "c").layout.border_rect;
    (0..item_styles.len()).map(|index| {
        let rect = node(&doc, &format!("i{index}")).layout.border_rect;
        (rect.x - origin.x, rect.y - origin.y, rect.w, rect.h)
    }).collect()
}

#[test]
fn vertical_flex_baselines_are_central_in_vertical_typographic_mode() {
    // Chrome: the 20px, 40px and padded 10px items share the x=180 centre.
    let sizes = ["font-size:20px", "font-size:40px", "font-size:10px;padding-right:15px"];
    let actual = text_items("writing-mode:vertical-rl;align-items:baseline", &sizes);
    let centres = [actual[0].0 + 10.0, actual[1].0 + 20.0, actual[2].0 + 5.0];
    for (index, centre) in centres.iter().enumerate() {
        assert!((centre - 180.0).abs() < 0.5, "vertical-rl item {index}: {actual:?}");
    }
    let actual = text_items("writing-mode:vertical-lr;align-items:baseline", &sizes[..2]);
    assert!((actual[0].0 - 10.0).abs() < 0.5 && actual[1].0.abs() < 0.5, "vertical-lr: {actual:?}");
    // `last baseline` packs the group at the cross end (Chrome: x=10 and 0).
    let actual = text_items("writing-mode:vertical-rl;align-items:last baseline", &sizes[..2]);
    assert!((actual[0].0 - 10.0).abs() < 0.5 && actual[1].0.abs() < 0.5, "last baseline: {actual:?}");
}

#[test]
fn vertical_flex_sideways_baselines_are_alphabetic() {
    // Sideways text aligns its alphabetic baselines, which sit off-centre
    // towards the left (Chrome: the 20px item at x=163..183 beside the 40px
    // item at 160..200).
    let actual = text_items("writing-mode:sideways-rl;align-items:baseline", &["font-size:20px", "font-size:40px"]);
    assert!((actual[1].0 - 160.0).abs() < 0.5, "{actual:?}");
    let right = actual[0].0 + actual[0].2;
    assert!(right > 178.0 && right < 188.0, "{actual:?}");
}

#[test]
fn vertical_flex_synthesizes_central_baselines_for_orthogonal_items() {
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>
        body{margin:0}.c{display:flex;width:200px;height:300px;font-family:monospace;line-height:1;align-items:baseline}
        </style><div id=r class=c style="writing-mode:vertical-rl"><div id=t style="font-size:20px">ab</div>
        <div id=h style="writing-mode:horizontal-tb;width:50px;height:30px">x</div>
        <div id=e style="width:50px;height:30px"></div></div>
        <div id=col class=c style="writing-mode:vertical-rl;flex-direction:column">
        <div id=a style="font-size:20px;margin-top:4px">ab</div><div id=b style="font-size:40px">ab</div></div>"#, 1280.0);
    let rect = |id: &str| node(&doc, id).layout.border_rect;
    let centre_x = |id: &str| rect(id).x + rect(id).w / 2.0;
    // Chrome: the text item spans x=165..185; both 50px items 150..200.
    assert!((centre_x("t") - centre_x("h")).abs() < 0.5, "{:?} {:?}", rect("t"), rect("h"));
    assert!((centre_x("e") - centre_x("h")).abs() < 0.5, "{:?} {:?}", rect("e"), rect("h"));
    assert!((rect("h").x - node(&doc, "r").layout.border_rect.x - 150.0).abs() < 0.5, "{:?}", rect("h"));
    // Column: border boxes share their centre; the margin does not count.
    let centre_y = |id: &str| rect(id).y + rect(id).h / 2.0;
    assert!((centre_y("a") - centre_y("b")).abs() < 0.5, "{:?} {:?}", rect("a"), rect("b"));
    assert!((rect("b").y - node(&doc, "col").layout.border_rect.y).abs() < 0.5, "{:?}", rect("b"));
}

/// css-writing-modes-4 §7.3, css-flexbox-1 §9.2: a vertical flex
/// container's width is its block size, so an auto width is its content's:
/// a vertical column (main axis along x) sums its items and the main gap,
/// a vertical row (cross axis along x) takes its widest item. Both filled
/// the available width or used the horizontal rule (WPT css-flexbox
/// `gap-005-lr/rl`, `css-flexbox-row`).
#[test]
fn vertical_flex_containers_take_their_auto_width_from_content() {
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>
        body{margin:0}.i{width:18px;height:10px}.j{width:30px;height:20px}</style>
        <div style="writing-mode:vertical-lr"><section id=col style="display:inline-flex;flex-direction:column;gap:20px">
          <div class=i></div><div class=i></div><div class=i></div></section></div>
        <div id=row style="display:flex;writing-mode:vertical-rl;height:90px"><div class=j></div><div class=j style="width:40px"></div></div>
        <section id=hcol style="display:inline-flex;writing-mode:vertical-lr;flex-direction:column;column-gap:7px;row-gap:5px">
          <div class=i></div><div class=i></div></section>
        <div style="writing-mode:vertical-rl"><div id=inner style="display:flex;flex-direction:column;gap:4px"><div class=i></div><div class=i></div></div></div>"#, 800.0);
    let width = |id: &str| node(&doc, id).layout.border_rect.w;
    assert!((width("col") - 94.0).abs() < 0.5, "vertical column in a vertical parent: {}", width("col"));
    assert!((width("row") - 40.0).abs() < 0.5, "vertical row in a horizontal parent: {}", width("row"));
    assert!((width("hcol") - 41.0).abs() < 0.5, "vertical column sums with row-gap: {}", width("hcol"));
    assert!((width("inner") - 40.0).abs() < 0.5, "block-level vertical column: {}", width("inner"));
}

/// css-align-3 §9.1: an item without a baseline in a vertical row
/// synthesizes the container's dominant baseline: central under `mixed`,
/// alphabetic (the line-under edge, the left one in vertical-rl/-lr) under
/// sideways text (WPT css-flexbox `baseline-synthesis-002`, `-vert-lr-line-under`).
#[test]
fn vertical_flex_items_synthesize_the_dominant_baseline() {
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>
        body{margin:0}.c{display:flex;writing-mode:vertical-lr;align-items:baseline}
        </style>
        <div class=c style="text-orientation:sideways"><div id=a style="width:100px;height:50px"></div><div id=b style="width:50px;height:50px"></div></div>
        <div class=c><div id=c style="width:100px;height:50px"></div><div id=d style="width:50px;height:50px"></div></div>"#, 800.0);
    let x = |id: &str| node(&doc, id).layout.border_rect.x;
    // Line-under (left) edges align.
    assert!((x("a") - x("b")).abs() < 0.5, "sideways: {} vs {}", x("a"), x("b"));
    // Centres align: the 50px item sits 25px in.
    assert!((x("d") - x("c") - 25.0).abs() < 0.5, "mixed: {} vs {}", x("c"), x("d"));
}

/// css-align-3 §9.3: an rtl vertical column's cross-start edge is the
/// bottom, but its baseline-sharing group falls back to `self-start`, the
/// horizontal items' block-start (top). Chrome 154 aligns the alphabetic
/// baselines of horizontal items with the synthesized central baselines of
/// vertical ones at the top, and `last baseline` packs them at the bottom.
/// These items used to be left unaligned at the bottom.
#[test]
fn rtl_vertical_column_baselines_align_from_the_top() {
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>
        body{margin:0}.c{display:flex;width:200px;height:300px;font-family:monospace;line-height:1;
        align-items:baseline;writing-mode:vertical-rl;direction:rtl;flex-direction:column}
        </style><div id=c class=c><div id=a style="writing-mode:horizontal-tb;font-size:20px;margin-top:4px">ab</div>
        <div id=b style="writing-mode:horizontal-tb;font-size:40px">ab</div><div id=v style="font-size:20px">ab</div>
        <div id=e style="width:30px;height:30px"></div></div>
        <div id=c2 class=c style="align-items:last baseline"><div id=a2 style="writing-mode:horizontal-tb;font-size:20px">ab</div>
        <div id=b2 style="writing-mode:horizontal-tb;font-size:40px">ab</div></div>"#, 1280.0);
    let rect = |id: &str| node(&doc, id).layout.border_rect;
    let top = |id: &str, c: &str| rect(id).y - rect(c).y;
    // Chrome: b at 0, a at 17 (its 20px ascent), e and v centred on b's
    // baseline at 34.
    assert!(top("b", "c").abs() < 0.5, "{:?}", rect("b"));
    let ascent = top("a", "c");
    assert!(ascent > 10.0 && ascent < 20.0, "{:?}", rect("a"));
    let baseline = 2.0 * ascent;
    assert!((top("e", "c") + 15.0 - baseline).abs() < 1.0, "e {:?} baseline {baseline}", rect("e"));
    assert!((top("v", "c") + rect("v").h / 2.0 - baseline).abs() < 1.0, "v {:?} baseline {baseline}", rect("v"));
    // `last baseline`: b2 flush with the bottom (260), a2 one ascent below.
    assert!((top("b2", "c2") + rect("b2").h - 300.0).abs() < 0.5, "{:?}", rect("b2"));
    assert!((top("a2", "c2") - top("b2", "c2") - ascent).abs() < 1.0, "{:?} {:?}", rect("a2"), rect("b2"));
}

/// Upright Latin items in a vertical flex row stack their graphemes in
/// ascent+descent cells and align their central baselines (Chrome 154:
/// 20px, 40px and padded 10px monospace items share the x=180 centre, the
/// first two 48px and 92px tall). Uses the renderer's font system, as the
/// upright tests in `test_vertical_upright.rs` do.
#[test]
fn vertical_flex_upright_latin_items_align_central_baselines() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(r#"<!doctype html><style>
        body{margin:0}#c{display:flex;width:200px;height:300px;font-family:monospace;line-height:1;
        writing-mode:vertical-rl;text-orientation:upright;align-items:baseline}</style>
        <div id=c><div id=a style="font-size:20px">ab</div><div id=b style="font-size:40px">ab</div>
        <div id=d style="font-size:10px;padding-right:15px">ab</div></div>"#, 800.0);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    let (a, b, d) = (rect("a"), rect("b"), rect("d"));
    for (name, centre) in [("a", a.x + 10.0), ("b", b.x + 20.0), ("d", d.x + 5.0)] {
        assert!((centre - 180.0).abs() < 0.5, "upright item {name}: {a:?} {b:?} {d:?}");
    }
    assert!((a.h - 48.0).abs() < 1.0 && (b.h - 92.0).abs() < 1.0, "{a:?} {b:?}");
    assert!((b.y - a.h).abs() < 0.5, "items run down the main axis: {a:?} {b:?}");
}

/// A stretched vertical item with a preferred aspect ratio transfers its
/// definite inline size (the row's height) into its width, so the row's
/// shrink-to-fit width counts it (WPT css-flexbox
/// `aspect-ratio-intrinsic-size-009`; Chrome 156: the inline-flex row is
/// 100px wide for both a horizontal and a `vertical-rl` item).
#[test]
fn a_stretched_vertical_item_transfers_its_inline_size_through_its_aspect_ratio() {
    for mode in ["horizontal-tb", "vertical-rl", "vertical-lr"] {
        let doc = super::harness::parse_and_layout(&format!(r#"<!doctype html><style>body{{margin:0}}</style>
            <div id=c style="display:inline-flex;height:100px"><div id=i style="padding:3px;border:7px solid green;
            margin:10px;aspect-ratio:1/1;writing-mode:{mode}"></div></div>"#), 1280.0);
        let container = node(&doc, "c").layout.border_rect;
        assert!((container.w - 100.0).abs() < 0.5 && (container.h - 100.0).abs() < 0.5,
            "{mode}: container is {}x{}, expected 100x100", container.w, container.h);
    }
}

fn border(doc: &Document, id: &str) -> (f32, f32, f32, f32) {
    let r = node(doc, id).layout.border_rect;
    (r.x, r.y, r.w, r.h)
}

fn assert_rect(doc: &Document, id: &str, expected: (f32, f32, f32, f32)) {
    let a = border(doc, id);
    assert!((a.0 - expected.0).abs() < 0.5 && (a.1 - expected.1).abs() < 0.5
        && (a.2 - expected.2).abs() < 0.5 && (a.3 - expected.3).abs() < 0.5,
        "#{id} at {a:?}, expected {expected:?}");
}

/// css-writing-modes-4 §7.3, css-flexbox-1 §9.2: a vertical container's
/// auto width is its block size and comes from its lines' cross sizes, so
/// an item's `padding-right: 10%` (of the container's 100px inline size)
/// widens the container instead of squeezing the item (WPT css-flexbox
/// `percentage-padding-003`; Chrome 157: the item 110 wide, the container
/// 115 with its own 5% padding, both starting at -15 in the 100px
/// vertical-rl block).
#[test]
fn a_vertical_flex_containers_auto_width_grows_with_its_items_percentage_padding() {
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>body{margin:0}</style>
        <div id=w style="writing-mode:vertical-rl;width:100px"><div id=f style="display:flex;padding-right:5%">
        <div id=h style="writing-mode:horizontal-tb;padding-right:10%"><div id=g style="width:100px;height:100px"></div>
        </div></div></div>"#, 1280.0);
    assert_rect(&doc, "w", (0.0, 0.0, 100.0, 100.0));
    assert_rect(&doc, "f", (-15.0, 0.0, 115.0, 100.0));
    assert_rect(&doc, "h", (-15.0, 0.0, 110.0, 100.0));
    assert_rect(&doc, "g", (-15.0, 0.0, 100.0, 100.0));
}

/// css-sizing-3 §5.2.1, WPT css-flexbox `percentage-padding-004`: in a
/// vertical-rl block, a column-wrap vertical container's auto height is
/// stretch-fit to the block's inline size once that is known, and the
/// item's `padding-right: 10%` resolves against it from the base size on,
/// so the container is as wide as the padded item. The base size used to
/// count the padding against the physical width, which happened to match
/// (Chrome 157: 115px wide).
#[test]
fn a_vertical_column_wrap_containers_items_resolve_percentage_padding_against_its_height() {
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>body{margin:0}</style>
        <div id=w style="writing-mode:vertical-rl;width:100px"><div id=f style="display:flex;flex-flow:column wrap;padding-right:5%">
        <div id=h style="writing-mode:horizontal-tb;padding-right:10%"><div id=g style="width:100px;height:100px"></div>
        </div></div></div>"#, 1280.0);
    assert_rect(&doc, "w", (0.0, 0.0, 100.0, 100.0));
    assert_rect(&doc, "f", (-15.0, 0.0, 115.0, 100.0));
    assert_rect(&doc, "h", (-15.0, 0.0, 110.0, 100.0));
    assert_rect(&doc, "g", (-15.0, 0.0, 100.0, 100.0));
}

/// css-writing-modes-4 §7.3.1: a vertical container's auto height is its
/// inline size, fit-content against the available inline space (the ICB
/// height, or the parent's definite height), and the inline-axis gap
/// percentage resolves against it while the block-axis one is `normal`
/// (WPT css-flexbox `flexbox-column-row-gap-004`; Chrome 157: two 50px
/// items with `column-gap: 10%` in a vertical-lr row wrap make a 100x100
/// container of two lines, and a 100x80 one in an 80px-tall parent).
#[test]
fn a_vertical_flex_containers_auto_height_is_fit_content_and_sizes_its_inline_gap() {
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>body{margin:0}
        .c{display:flex;writing-mode:vertical-lr;flex-flow:row wrap;column-gap:10%;row-gap:20%;align-content:start}
        .i{width:48px;height:48px;border:1px solid;flex:none}</style>
        <div id=f class=c><div id=a class=i></div><div id=b class=i></div></div>
        <div style="height:80px"><div id=g class=c><div id=c class=i></div><div id=d class=i></div></div></div>"#, 1280.0);
    assert_rect(&doc, "f", (0.0, 0.0, 100.0, 100.0));
    assert_rect(&doc, "a", (0.0, 0.0, 50.0, 50.0));
    assert_rect(&doc, "b", (50.0, 0.0, 50.0, 50.0));
    assert_rect(&doc, "g", (0.0, 100.0, 100.0, 80.0));
    assert_rect(&doc, "c", (0.0, 100.0, 50.0, 50.0));
    assert_rect(&doc, "d", (50.0, 100.0, 50.0, 50.0));
}

/// css-align-3 §9.1 in a sideways-rl row: `last baseline` items align their
/// last (leftmost) lines and pack against the cross-end (left) edge, first
/// baseline items against the cross-start (right) edge; `wrap-reverse`
/// swaps the two edges (WPT css-flexbox `flexbox-align-self-baseline-horiz-
/// 008`; Chrome 157 with 20px lines: 90/3/3/90, reversed 3/70/70/3).
#[test]
fn sideways_rl_rows_align_last_baselines_at_the_cross_end_edge() {
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>body{margin:0}
        .c{display:flex;writing-mode:sideways-rl;width:120px;font:14px/20px sans-serif}
        .off{margin-right:10px;margin-left:3px}</style>
        <div id=f class=c><div id=a style="align-self:baseline">one</div><div id=b style="align-self:last baseline">one</div>
        <div id=c class=off style="align-self:last baseline">two<br>lines</div><div id=d class=off style="align-self:baseline">off</div></div>
        <div id=g class=c style="flex-flow:row wrap-reverse"><div id=a2 style="align-self:baseline">one</div>
        <div id=b2 style="align-self:last baseline">one</div>
        <div id=c2 class=off style="align-self:last baseline">two<br>lines</div><div id=d2 class=off style="align-self:baseline">off</div></div>"#, 1280.0);
    for (id, x, w) in [("a", 90.0, 20.0), ("b", 3.0, 20.0), ("c", 3.0, 40.0), ("d", 90.0, 20.0),
        ("a2", 3.0, 20.0), ("b2", 70.0, 20.0), ("c2", 70.0, 40.0), ("d2", 3.0, 20.0)] {
        let r = border(&doc, id);
        assert!((r.0 - x).abs() < 0.5 && (r.2 - w).abs() < 0.5, "#{id} at x {} w {}, expected x {x} w {w}", r.0, r.2);
    }
}

/// css-flexbox-1 §9.2 step 3: an orthogonal (vertical-rl) item of a row
/// with a definite height measures its flex base size, its block size,
/// with its lines wrapped at the height it will be laid out in (WPT
/// css-grid-lanes `row-explicit-placement-008` through its flex reference;
/// Chrome 157: "This is some text" at 16px monospace in 90px wraps to two
/// lines, so the item is 36px wide, not the 18px of one unwrapped line).
#[test]
fn an_orthogonal_row_item_measures_its_base_size_at_the_rows_definite_height() {
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>body{margin:0}
        .flex{display:flex;gap:20px;width:max-content;height:100px;font:16px/18px monospace}
        .v{writing-mode:vertical-rl;margin-top:10px}</style>
        <div id=f class=flex><div id=a class=v>This is some text</div>
        <div id=b class=v style="margin-right:10px">This is some text</div>
        <div id=c style="width:max-content">This is some text</div></div>"#, 800.0);
    assert_rect(&doc, "a", (0.0, 10.0, 36.0, 90.0));
    assert_rect(&doc, "b", (56.0, 10.0, 36.0, 90.0));
    let c = border(&doc, "c");
    assert!((c.0 - 122.0).abs() < 0.5 && (c.3 - 100.0).abs() < 0.5, "#c at {c:?}");
    let f = border(&doc, "f");
    assert!((f.2 - (122.0 + c.2)).abs() < 0.5, "#f is {f:?}, #c {c:?}");
}

/// `last baseline` in a vertical-rl column (cross axis y): horizontal items
/// align their last lines measured from their bottom margin edges, and the
/// group packs at the cross end; a parallel vertical item synthesizes a
/// central baseline (css-align-3 §9.1; Chrome 154, WPT css-flexbox
/// `flex-align-baseline-006`: offsets 20, 0, 55).
#[test]
fn vertical_column_last_baseline_items_align_their_last_lines() {
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>
        body{margin:0}
        #t{display:flex;flex-direction:column;height:100px;align-items:last baseline;width:200px;
           border:solid 3px;line-height:0;writing-mode:vertical-rl}
        span{display:inline-block;width:1em;height:1em}
        #t>div{flex:none}
        #a{margin-bottom:20px;padding-bottom:20px;font-size:20px;writing-mode:horizontal-tb}
        #b{font-size:30px;writing-mode:horizontal-tb}
        #c{font-size:10px}
        </style><div id=t><div id=a><span></span><br><span></span></div>
        <div id=b><span></span><br><span></span></div><div id=c><span></span><br><span></span></div></div>"#, 800.0);
    let top = node(&doc, "t").layout.padding_rect.y;
    let offsets: Vec<f32> = ["a", "b", "c"].iter().map(|id| node(&doc, id).layout.border_rect.y - top).collect();
    assert_eq!(offsets, vec![20.0, 0.0, 55.0]);
}

/// A vertical grid nested in a vertical flex line supplies its exported
/// baseline-sharing group's baseline, not its first item's line (css-grid-2
/// §10.10; Chrome 154, WPT css-flexbox `flex-align-baseline-grid-002`: the
/// sibling sits at 90 and, for `last baseline`, 33).
#[test]
fn vertical_flex_lines_read_a_nested_grids_baseline_group() {
    for (align, expected) in [("first baseline", 90.0), ("last baseline", 33.0)] {
        let doc = super::harness::parse_and_layout(&format!(r#"<!doctype html><style>
            body{{margin:0}}
            #t{{display:flex;line-height:0;font-size:20px;inline-size:300px;padding:10px;border:solid 3px;
               writing-mode:vertical-rl;align-items:{align}}}
            .inner{{display:grid;gap:10px;grid-template:50px 50px / 50px 50px 50px;border:solid 5px;padding:10px;
               align-items:last baseline}}
            .inner>div:first-child,.inner>div:last-child{{align-self:start}}
            span{{display:inline-block;width:1em;height:1em}}
            </style><div id=t><div id=s><span></span></div><div class=inner>
            <div style="font-size:20px"><span></span></div><div style="font-size:10px"><span></span></div>
            <div style="font-size:30px"><span></span></div><div style="font-size:15px"><span></span></div>
            <div style="font-size:35px"><span></span></div><div style="font-size:25px"><span></span></div>
            </div></div>"#), 800.0);
        let left = node(&doc, "t").layout.padding_rect.x;
        // check-layout compares rounded offsets; Chrome lays out in 1/64px.
        let offset = node(&doc, "s").layout.border_rect.x - left;
        assert!((offset - expected).abs() <= 0.5, "{align}: {offset}");
    }
}
