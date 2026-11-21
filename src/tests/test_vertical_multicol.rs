//! Multi-column layout in vertical writing modes (css-multicol-1 §2 with
//! css-writing-modes-4 §7): columns progress along the inline axis (down in
//! vertical-rl/-lr ltr), each as tall as the column width and as wide as the
//! block size. Lines are 20px, so every line is a 20px column of text.

use crate::{Document, WebCore};

fn node<'a>(doc: &'a Document, id: &str) -> &'a WebCore {
    crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap()
}

fn layout(multicol: &str, content: &str) -> Document {
    super::harness::parse_and_layout(&format!(r#"<!doctype html><style>
        body{{margin:0}}p{{margin:0}}
        #m{{writing-mode:vertical-rl;height:200px;columns:2;column-gap:0;font:16px/20px monospace;{multicol}}}
        </style><div id=m>{content}</div>"#), 800.0)
}

/// Physical rectangles of a vertical flow's lines.
fn lines(box_: &WebCore) -> Vec<(f32, f32, f32, f32)> {
    let mapping = box_.layout.inline_flow_geometry().expect("a vertical inline flow");
    let content = box_.layout.content_rect;
    box_.layout.line_cache.iter().map(|line| {
        let rect = mapping.physical_rect(content, crate::types::Rect::new(line.x, line.y, line.width, line.height));
        (rect.x, rect.y, rect.right(), rect.bottom())
    }).collect()
}

fn near(a: f32, b: f32) -> bool { (a - b).abs() < 0.5 }

#[test]
fn a_vertical_paragraph_breaks_between_its_lines_into_the_next_column() {
    // Three 20px lines fill a 60px column from the right; the last two
    // continue in the second column, 100px down (css-break-3 §4).
    let doc = layout("width:60px;column-fill:auto", "<p id=p>a<br>b<br>c<br>d<br>e</p>");
    let p = node(&doc, "p");
    let lines = lines(p);
    assert_eq!(lines.len(), 5);
    let expected = [(40.0, 0.0), (20.0, 0.0), (0.0, 0.0), (40.0, 100.0), (20.0, 100.0)];
    for (index, (line, (x, y))) in lines.iter().zip(expected).enumerate() {
        assert!(near(line.0, x) && near(line.1, y), "line {index} at {line:?}, expected x {x} y {y}");
    }
    let fragments = &p.layout.box_fragments;
    assert_eq!(fragments.len(), 2, "{fragments:?}");
    assert!(near(fragments[0].x, 0.0) && near(fragments[0].w, 60.0) && near(fragments[0].y, 0.0));
    assert!(near(fragments[1].x, 20.0) && near(fragments[1].w, 40.0) && near(fragments[1].y, 100.0));
}

#[test]
fn a_balanced_vertical_multicol_sizes_its_block_size_to_the_balanced_columns() {
    // column-fill: balance with an auto block size: five lines in two
    // columns need three lines (60px) per column, four need two (40px).
    for (content, width) in [("a<br>b<br>c<br>d<br>e", 60.0), ("a<br>b<br>c<br>d", 40.0)] {
        let doc = layout("", &format!("<p id=p>{content}</p>"));
        let m = node(&doc, "m");
        assert!(near(m.layout.content_rect.w, width), "{content}: block size {}", m.layout.content_rect.w);
        let last = *lines(node(&doc, "p")).last().unwrap();
        assert!(near(last.1, 100.0), "{content}: last line in the second column, at {last:?}");
    }
}

#[test]
fn a_forced_column_break_starts_the_next_vertical_column() {
    let doc = layout("width:100px;column-fill:auto",
        "<div id=a style='width:20px'></div><div id=b style='width:20px;break-before:column'></div>");
    let (a, b) = (node(&doc, "a").layout.border_rect, node(&doc, "b").layout.border_rect);
    assert!(near(a.x, 80.0) && near(a.y, 0.0), "a at {a:?}");
    assert!(near(b.x, 80.0) && near(b.y, 100.0), "b at {b:?}");
}

#[test]
fn a_block_longer_than_its_column_is_sliced_into_one_fragment_per_column() {
    // WPT css-position `multicol/static-position/vrl-in-multicol-ref`: an
    // empty 300px block in 100px columns of 100px fills three of them, the
    // third an overflow column below the box.
    let doc = layout("width:100px;column-fill:auto", "<div id=t style='width:300px;background:green'></div>");
    let t = node(&doc, "t");
    let fragments = &t.layout.box_fragments;
    assert_eq!(fragments.len(), 3, "{fragments:?}");
    for (index, fragment) in fragments.iter().enumerate() {
        assert!(near(fragment.x, 0.0) && near(fragment.w, 100.0) && near(fragment.y, 100.0 * index as f32)
            && near(fragment.h, 100.0), "fragment {index}: {fragment:?}");
    }
}

#[test]
fn horizontal_multicol_is_unchanged_by_the_vertical_column_pass() {
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>body{margin:0}p{margin:0}
        #m{width:200px;height:60px;columns:2;column-gap:0;column-fill:auto;font:16px/20px monospace}</style>
        <div id=m><p id=p>a<br>b<br>c<br>d<br>e</p></div>"#, 800.0);
    let lines = &node(&doc, "p").layout.line_cache;
    assert_eq!(lines.len(), 5);
    assert!(near(lines[3].x, 100.0) && near(lines[3].y, 0.0), "{:?}", (lines[3].x, lines[3].y));
}

#[test]
fn overflowing_vertical_child_fragments_past_a_short_unfragmented_wrapper() {
    use crate::types::Rect;
    for mode in ["vertical-rl", "vertical-lr", "sideways-rl", "sideways-lr"] {
        for direction in ["ltr", "rtl"] {
            for nested in [false, true] {
                let fill = "<div id=fill style='block-size:200px;background:green'></div>";
                let content = if nested { format!("<div id=inner style='block-size:30px'>{fill}</div>") }
                    else { fill.to_owned() };
                let doc = layout(&format!("writing-mode:{mode};direction:{direction};height:100px"),
                    &format!("<div id=short style='block-size:20px'>{content}</div>"));
                let owner = node(&doc, "m").layout.content_rect;
                let wrapper = node(&doc, "short");
                assert_eq!((owner.w, owner.h), (100.0, 100.0), "{mode}/{direction}/{nested}");
                assert_eq!(wrapper.layout.border_rect.w, 20.0, "{mode}/{direction}/{nested}");
                assert!(wrapper.layout.box_fragments.is_empty(), "{mode}/{direction}/{nested}");
                let child = node(&doc, "fill");
                let mut fragments = child.layout.box_fragments.to_vec();
                fragments.sort_by(|a, b| a.y.total_cmp(&b.y));
                assert_eq!(fragments, [Rect::new(owner.x, owner.y, 100.0, 50.0),
                    Rect::new(owner.x, owner.y + 50.0, 100.0, 50.0)], "{mode}/{direction}/{nested}");
            }
        }
    }
}

#[test]
fn vertical_spanner_rows_balance_to_equal_shares_through_a_sized_wrapper_tail() {
    for mode in ["vertical-rl", "vertical-lr"] {
        for direction in ["ltr", "rtl"] {
            for tail in ["", "<div style='block-size:40px'></div>"] {
                let css = format!("writing-mode:{mode};direction:{direction};height:100px;columns:5");
                let doc = layout(&css, &format!(
                    "<div style='block-size:70px'><div style='block-size:30px'></div>{tail}</div>
                     <div style='block-size:30px'></div><div id=span style='column-span:all;block-size:20px'></div>
                     <div style='block-size:60px'></div><div style='block-size:180px'></div>
                     <div style='block-size:60px'></div>"));
                let owner = node(&doc, "m");
                let geometry = owner.layout.multicol.as_ref().unwrap();
                let bounds = owner.layout.content_rect;
                let span = node(&doc, "span").layout.border_rect;
                assert_eq!((bounds.w, bounds.h), (100.0, 100.0), "{mode}/{direction}/{tail}");
                assert_eq!((span.w, span.h), (20.0, 100.0), "{mode}/{direction}/{tail}");
                assert_eq!(geometry.rows.len(), 2, "{mode}/{direction}/{tail}");
                assert_eq!((geometry.rows[0].first_column.w, geometry.rows[1].first_column.w), (20.0, 60.0),
                    "{mode}/{direction}/{tail}");
            }
        }
    }
}

#[test]
fn ordinary_vertical_rows_split_spanners_owned_by_a_relative_wrapper() {
    for mode in ["vertical-rl", "vertical-lr"] {
        for direction in ["ltr", "rtl"] {
            for prefix in [false, true] {
                let css = format!("writing-mode:{mode};direction:{direction};width:100px;height:100px;columns:5");
                let span = "<div id=span style='column-span:all;block-size:10px'></div>";
                let short = "<div style='block-size:50px'></div>";
                let content = if prefix { format!(
                    "<div style='block-size:90px'></div><div id=wrapper style='position:relative'>
                     <div style='block-size:90px'></div><div style='block-size:90px'></div>
                     <div style='block-size:130px'></div>{span}{short}</div>")
                } else { format!(
                    "<div id=wrapper style='position:relative'>{short}{span}
                     <div style='block-size:180px'></div><div style='block-size:90px'></div>
                     <div style='block-size:130px'></div></div>")
                };
                let doc = layout(&css, &content);
                let owner = node(&doc, "m");
                let bounds = owner.layout.content_rect;
                let rows = &owner.layout.multicol.as_ref().unwrap().rows;
                let label = format!("{mode}/{direction}/{prefix}");
                assert_eq!((bounds.w, bounds.h), (100.0, 100.0), "{label}");
                assert_eq!(rows.len(), 2, "{label}");
                let (before, after) = if prefix { (80.0, 10.0) } else { (10.0, 80.0) };
                assert_eq!((rows[0].first_column.w, rows[1].first_column.w), (before, after), "{label}");
                let span = node(&doc, "span");
                let expected_x = bounds.x + if mode == "vertical-rl" { after } else { before };
                assert_eq!(span.layout.border_rect, crate::types::Rect::new(expected_x, bounds.y, 10.0, 100.0), "{label}");
                let wrapper = node(&doc, "wrapper");
                assert_eq!(doc.parent_node(span.node_id), wrapper.node_id, "{label}");
                let pieces = &wrapper.layout.box_fragments;
                assert_eq!(pieces.len(), if prefix { 9 } else { 10 }, "{label}");
                assert_eq!(pieces.iter().map(|piece| piece.w).sum::<f32>(),
                    if prefix { 360.0 } else { 450.0 }, "{label}");
                let fixed_containing = content.replace("position:relative", "position:relative;will-change:transform");
                let held = layout(&css, &fixed_containing);
                assert_eq!(node(&held, "span").layout.border_rect.h, 20.0, "{label}");
            }
        }
    }
}

#[test]
fn positioned_follower_occupies_its_anchors_row_in_a_vertical_spanner_wrapper() {
    const ANCHOR: &str = "<div id=anchor style='anchor-name:--a;inline-size:10px;block-size:90px'></div>";
    const FOLLOWER: &str = "<div id=follower style='position:absolute;position-anchor:--a;
        position-area:inline-end center;inline-size:10px;block-size:100%'></div>";
    const SPAN: &str = "<div id=span style='column-span:all;block-size:10px'></div>";
    const SHORT: &str = "<div style='block-size:50px'></div>";
    const PART: &str = "<div style='block-size:90px'></div>";
    const TAIL: &str = "<div style='block-size:130px'></div>";

    for mode in ["vertical-rl", "vertical-lr"] {
        for direction in ["ltr", "rtl"] {
            for order in [
                format!("{PART}<div id=wrapper style='position:relative'>
                    {PART}{ANCHOR}{TAIL}{FOLLOWER}{SPAN}{SHORT}</div>"),
                format!("{PART}<div id=wrapper style='position:relative'>
                    {PART}{ANCHOR}{TAIL}{SPAN}{SHORT}{FOLLOWER}</div>"),
                format!("<div id=wrapper style='position:relative'>{SHORT}{SPAN}{PART}{PART}
                    {ANCHOR}{TAIL}{FOLLOWER}</div>"),
            ] {
                let css = format!("writing-mode:{mode};direction:{direction};width:100px;height:100px;columns:5");
                let doc = layout(&css, &order);
                let label = format!("{mode}/{direction}/{order}");
                let anchor = node(&doc, "anchor").layout.box_fragments.as_slice();
                let follower = node(&doc, "follower");
                let fragments = follower.layout.box_fragments.as_slice();
                assert_eq!(anchor.len(), 2, "{label}");
                assert_eq!(fragments.len(), 2, "{label}");
                assert_eq!((anchor[0].w, anchor[1].w), (60.0, 30.0), "{label}");
                let inline_advance = if direction == "rtl" { -10.0 } else { 10.0 };
                for (source, target) in anchor.iter().zip(fragments) {
                    assert_eq!((source.x, source.w, source.h), (target.x, target.w, 10.0), "{label}");
                    assert_eq!(target.y, source.y + inline_advance, "{label}");
                }
                let span = node(&doc, "span");
                assert_eq!((span.layout.border_rect.w, span.layout.border_rect.h), (10.0, 100.0), "{label}");
                assert_eq!(doc.parent_node(follower.node_id), node(&doc, "wrapper").node_id, "{label}");
            }
        }
    }
}

#[test]
fn contained_absolute_boxes_fragment_in_ordinary_vertical_columns() {
    use crate::types::Rect;
    for mode in ["vertical-rl", "vertical-lr"] {
        for direction in ["ltr", "rtl"] {
            for positioning in [
                "position-anchor:--a;position-area:inline-end center;block-size:100%",
                "inset-block-start:110px;inset-inline-start:10px;block-size:110px",
            ] {
                let css = format!("writing-mode:{mode};direction:{direction};width:100px;height:100px;columns:5");
                let doc = layout(&css, &format!(
                    "<div style='block-size:110px'></div><div style='position:relative'>
                    <div style='block-size:110px'></div>
                    <div style='anchor-name:--a;inline-size:10px;block-size:110px'></div>
                    <div style='block-size:170px'></div>
                    <div id=follower style='position:absolute;inline-size:10px;{positioning}'></div></div>"));
                let bounds = node(&doc, "m").layout.content_rect;
                let follower = node(&doc, "follower");
                let rl = mode == "vertical-rl";
                let rtl = direction == "rtl";
                let first_x = bounds.x + if rl { 0.0 } else { 20.0 };
                let next_x = bounds.x + if rl { 70.0 } else { 0.0 };
                let first_y = bounds.y + if rtl { 40.0 } else { 50.0 };
                let next_y = bounds.y + if rtl { 20.0 } else { 70.0 };
                assert_eq!(follower.layout.box_fragments, [
                    Rect::new(first_x, first_y, 80.0, 10.0),
                    Rect::new(next_x, next_y, 30.0, 10.0),
                ], "{mode}/{direction}/{positioning}");
                assert_eq!((bounds.w, bounds.h), (100.0, 100.0), "{mode}/{direction}/{positioning}");
            }
        }
    }
}

#[test]
fn plain_vertical_columns_split_a_textless_positioned_inline_and_its_absolute_child() {
    use crate::types::Rect;
    for mode in ["vertical-rl", "vertical-lr"] {
        for direction in ["ltr", "rtl"] {
            let css = format!("writing-mode:{mode};direction:{direction};width:100px;height:100px;column-fill:auto");
            let doc = layout(&css, "<div id=outer><span id=cb style='position:relative'>
                <div id=normal style='block-size:200px;inline-size:50px'></div>
                <div id=abs style='position:absolute;inset-block-start:0;inset-inline-start:0;
                    inline-size:50px;block-size:200px'></div></span></div>");
            let bounds = node(&doc, "m").layout.content_rect;
            let inline = node(&doc, "cb");
            let (start, advance) = if direction == "rtl" { (50.0, -50.0) } else { (0.0, 50.0) };
            let fragments = [
                Rect::new(bounds.x, bounds.y + start, 100.0, 50.0),
                Rect::new(bounds.x, bounds.y + start + advance, 100.0, 50.0),
            ];
            for id in ["normal", "abs"] {
                let child = node(&doc, id);
                assert_eq!(child.layout.box_fragments, fragments, "{mode}/{direction}/{id}");
                assert_eq!(doc.parent_node(child.node_id), inline.node_id, "{mode}/{direction}/{id}");
            }
        }
    }
}

#[test]
fn vertical_columns_translate_fragments_for_a_relative_inline_after_splitting() {
    use crate::types::Rect;
    for mode in ["vertical-rl", "vertical-lr", "sideways-rl", "sideways-lr"] {
        for direction in ["ltr", "rtl"] {
            let css = format!("writing-mode:{mode};direction:{direction};width:100px;height:100px;column-fill:auto");
            let input = |offset| format!("<div id=outer><span id=cb style='position:relative;{offset}'>
                <div id=normal style='block-size:200px;inline-size:50px'></div>
                <div id=abs style='position:absolute;inset-block-start:0;inset-inline-start:0;
                    inline-size:50px;block-size:200px'></div></span></div>");
            let neutral = layout(&css, &input(""));
            let shifted = layout(&css, &input("inset-block-start:50px;inset-inline-start:50px"));
            let x = if mode.ends_with("-rl") { -50.0 } else { 50.0 };
            let starts_bottom = (mode == "sideways-lr") != (direction == "rtl");
            let y = if starts_bottom { -50.0 } else { 50.0 };
            let owner = node(&shifted, "cb");
            assert_eq!(node(&neutral, "m").layout.content_rect, node(&shifted, "m").layout.content_rect,
                "{mode}/{direction}: stable column flow");
            for id in ["cb", "normal", "abs"] {
                let before = &node(&neutral, id).layout.box_fragments;
                let after = &node(&shifted, id).layout.box_fragments;
                assert_eq!(before.len(), 2, "{mode}/{direction}/{id}: neutral {before:?}");
                let expected: Vec<_> = before.iter().map(|rect| Rect::new(
                    rect.x + x, rect.y + y, rect.w, rect.h)).collect();
                assert_eq!(after, &expected, "{mode}/{direction}/{id}");
                if id != "cb" {
                    assert_eq!(shifted.parent_node(node(&shifted, id).node_id), owner.node_id,
                        "{mode}/{direction}/{id}: preserve source parent");
                }
            }
        }
    }
}

#[test]
fn relative_vertical_blocks_move_each_fragment_after_breaking_under_a_transform() {
    use crate::types::Rect;

    for mode in ["vertical-lr", "vertical-rl", "sideways-lr", "sideways-rl"] {
        for direction in ["ltr", "rtl"] {
            let css = format!(
                "writing-mode:{mode};direction:{direction};width:100px;height:100px;columns:4;column-fill:auto"
            );
            let input = |offset| format!("<div id=lead style='block-size:50px'></div>
                <div id=wrapper style='transform:translate(60px,50px)'>
                    <div id=a style='position:relative;block-size:100px;inline-size:25px;{offset}'></div>
                    <div id=b style='position:relative;block-size:100px;inline-size:25px;{offset}'></div>
                    <div id=c style='position:relative;block-size:150px;inline-size:25px;{offset}'></div>
                </div>");
            let neutral = layout(&css, &input(""));
            let offsets = "inset-block-start:-60px;inset-inline-start:-50px";
            let moved = layout(&css, &input(offsets));
            let x = if mode.ends_with("-rl") { 60.0 } else { -60.0 };
            let bottom_start = (mode == "sideways-lr") != (direction == "rtl");
            let y = if bottom_start { 50.0 } else { -50.0 };
            let case = format!("{mode}/{direction}");
            for id in ["lead", "wrapper"] {
                let before = &node(&neutral, id).layout;
                let after = &node(&moved, id).layout;
                assert_eq!(before.border_rect, after.border_rect, "{case}/{id}");
                assert_eq!(before.box_fragments, after.box_fragments, "{case}/{id}");
            }
            assert_eq!(node(&moved, "wrapper").layout.box_fragments.len(), 4, "{case}");
            for id in ["a", "b", "c"] {
                let before = &node(&neutral, id).layout.box_fragments;
                let child = node(&moved, id);
                assert_eq!(before.len(), 2, "{case}/{id}: {before:?}");
                let expected: Vec<_> = before.iter()
                    .map(|r| Rect::new(r.x + x, r.y + y, r.w, r.h)).collect();
                assert_eq!(child.layout.box_fragments, expected, "{case}/{id}");
                assert_eq!(moved.parent_element(child.node_id), Some(node(&moved, "wrapper").node_id));
            }
        }
    }
}

#[test]
fn horizontal_table_column_strips_use_the_same_cuts_as_the_grid() {
    use crate::types::Rect;

    for direction in ["ltr", "rtl"] {
        for (before, after, cuts) in [
            ("<caption style='height:50px'></caption>",
                "<caption style='caption-side:bottom;height:75px'></caption>",
                &[(60.0, 40.0), (0.0, 100.0), (0.0, 100.0), (0.0, 15.0)][..]),
            ("", "", &[(10.0, 90.0), (0.0, 100.0), (0.0, 65.0)][..]),
        ] {
            let doc = layout(
                &format!("writing-mode:horizontal-tb;direction:{direction};width:400px;height:100px;columns:4;column-fill:auto"),
                &format!("<table id=table style='width:100%;border-spacing:10px'>
                    {before}
                    <colgroup id=group style='background:teal'><col id=first style='background:green'><col></colgroup>
                    <tbody><tr style='height:110px'><td></td><td></td></tr>
                        <tr style='height:135px'><td></td><td></td></tr></tbody>
                    {after}
                    </table>"),
            );
            let multicol = node(&doc, "m").layout.content_rect;
            let start = if direction == "rtl" { multicol.x + 300.0 } else { multicol.x };
            let advance = if direction == "rtl" { -100.0 } else { 100.0 };
            let want = |inset, width| cuts.iter().enumerate().map(|(column, &(offset, height))|
                Rect::new(start + column as f32 * advance + inset, multicol.y + offset, width, height))
                .collect::<Vec<_>>();
            let col = node(&doc, "first");
            let group = node(&doc, "group");
            let inset = if direction == "rtl" { 55.0 } else { 10.0 };
            assert_eq!(col.layout.box_fragments, want(inset, 35.0), "{direction} {before}");
            assert_eq!(group.layout.box_fragments, want(10.0, 80.0), "{direction} {before}");
            assert_eq!(doc.parent_element(col.node_id), Some(group.node_id));
            assert_eq!(doc.parent_element(group.node_id), Some(node(&doc, "table").node_id));
        }
    }
}

#[test]
fn oversized_empty_vertical_table_rows_share_column_fragments_with_their_tracks() {
    use crate::types::Rect;

    for mode in ["vertical-lr", "vertical-rl", "sideways-lr", "sideways-rl"] {
        for direction in ["ltr", "rtl"] {
            let css = format!(
                "writing-mode:{mode};direction:{direction};block-size:100px;inline-size:400px;columns:4;column-fill:auto"
            );
            let table = |first, second, leading, trailing| format!("<table id=table style='border-spacing:10px;inline-size:100%'>
                <caption id=before style='block-size:{leading}px'></caption>
                <colgroup><col id=col1><col id=col2></colgroup>
                <tbody id=section><tr id=row1 style='block-size:{first}px'><td id=cell1></td><td></td></tr>
                    <tr id=row2 style='block-size:{second}px'><td></td><td></td></tr></tbody>
                <caption id=after style='caption-side:bottom;block-size:{trailing}px'></caption>
                </table>");
            let doc = layout(&css, &table(110, 135, 50, 75));
            let m = node(&doc, "m").layout.content_rect;
            let bottom_start = (mode == "sideways-lr") != (direction == "rtl");
            let y = if bottom_start { m.y + 300.0 } else { m.y };
            let advance = if bottom_start { -100.0 } else { 100.0 };
            let case = format!("{mode}/{direction}");
            let rect = |column: usize, offset: f32, width: f32, inline: f32, height: f32| {
                let x = if mode.ends_with("-rl") { m.right() - offset - width } else { m.x + offset };
                Rect::new(x, y + column as f32 * advance + inline, width, height)
            };
            let check = |id, want: &[Rect]| {
                assert_eq!(node(&doc, id).layout.box_fragments, want, "{case}/{id}");
            };
            assert_eq!(node(&doc, "before").layout.border_rect, rect(0, 0.0, 50.0, 0.0, 100.0), "{case}");
            assert_eq!(node(&doc, "after").layout.border_rect, rect(3, 25.0, 75.0, 0.0, 100.0), "{case}");
            check("table", &[rect(0, 50.0, 50.0, 0.0, 100.0), rect(1, 0.0, 100.0, 0.0, 100.0),
                rect(2, 0.0, 100.0, 0.0, 100.0), rect(3, 0.0, 25.0, 0.0, 100.0)]);
            check("row1", &[rect(0, 60.0, 40.0, 10.0, 80.0), rect(1, 0.0, 70.0, 10.0, 80.0)]);
            check("row2", &[rect(1, 80.0, 20.0, 10.0, 80.0), rect(2, 0.0, 100.0, 10.0, 80.0),
                rect(3, 0.0, 15.0, 10.0, 80.0)]);
            let inline = if bottom_start { 55.0 } else { 10.0 };
            check("col1", &[rect(0, 60.0, 40.0, inline, 35.0), rect(1, 0.0, 100.0, inline, 35.0),
                rect(2, 0.0, 100.0, inline, 35.0), rect(3, 0.0, 15.0, inline, 35.0)]);
            check("cell1", &[rect(0, 60.0, 40.0, inline, 35.0), rect(1, 0.0, 70.0, inline, 35.0)]);
            let short = layout(&css, &table(15, 25, 10, 10));
            assert!(node(&short, "row1").layout.box_fragments.is_empty(), "{case}");
            assert!(node(&short, "row2").layout.box_fragments.is_empty(), "{case}");
        }
    }
}

#[test]
fn nested_multicol_anchor_uses_its_own_containing_scope() {
    use crate::types::Rect;

    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>
        .cb { position: relative; }
        body > * .cb { border: solid transparent; border-width: 3px 2px 4px 1px; padding: 3px 2px 4px 1px; }
        .columns { columns: 4; column-fill: auto; column-gap: 10px; width: 630px; height: 100px; }
        .columns .columns { columns: 2; width: 130px; height: 200px; }
        #anchor { anchor-name: --a; margin-left: 10px; width: 20px; height: 150px; }
        .target { position: absolute; left: anchor(--a left); top: anchor(--a top);
                  width: anchor-size(--a width); height: anchor-size(--a height); }
        .corner { position: absolute; width: 10px; height: 10px; }
        </style><p>Nested column anchor test.</p>
        <div class="cb"><div style="height:10px"></div>
          <div id="columns" class="columns"><div class="cb"><div style="height:110px"></div>
            <div class="columns"><div class="cb">
              <div style="height:60px"></div><div id="anchor"></div><div style="height:80px"></div>
              <div id="inner" class="target"></div>
            </div></div>
            <div id="middle" class="target">
              <div id="tl" class="corner" style="top:0;left:0"></div>
              <div id="tr" class="corner" style="top:0;right:0"></div>
              <div id="bl" class="corner" style="bottom:0;left:0"></div>
              <div id="br" class="corner" style="bottom:0;right:0"></div>
            </div>
          </div></div>
          <div id="outer" class="target"></div>
        </div>"#, 800.0);
    let origin = node(&doc, "columns").layout.content_rect;
    let at = |x, y, w, h| Rect::new(origin.x + x, origin.y + y, w, h);
    let middle = node(&doc, "middle");
    assert_eq!(middle.layout.box_fragments, [
        at(174.0, 16.0, 90.0, 84.0), at(334.0, 0.0, 90.0, 48.0),
    ]);
    for (id, x, y) in [("tl", 174.0, 16.0), ("tr", 254.0, 16.0),
        ("bl", 334.0, 38.0), ("br", 414.0, 38.0)]
    {
        let corner = node(&doc, id);
        assert_eq!(corner.layout.border_rect, at(x, y, 10.0, 10.0), "{id}");
        assert_eq!(doc.parent_element(corner.node_id), Some(middle.node_id), "{id}");
    }
    assert_eq!(node(&doc, "outer").layout.border_rect, at(174.0, 0.0, 180.0, 100.0));
    assert_eq!(node(&doc, "inner").layout.box_fragments, node(&doc, "anchor").layout.box_fragments);
}

#[test]
fn each_transformed_column_fragment_paints_only_its_own_decoration() {
    for direction in ["ltr", "rtl"] {
        for decoration in ["slice", "clone"] {
            let source = format!(r#"<!doctype html><style>
                body {{ margin: 0; background: white; padding: 50px 60px; }}
                #columns {{ width: 100px; height: 40px; columns: 5; column-fill: auto;
                    column-gap: 20px; direction: {direction}; }}
                #target {{ height: 20px; transform: scale(2); background: lime;
                    box-shadow: 2px 0 red; box-decoration-break: {decoration}; }}
                </style><div id=columns><div style="height:70px"></div><div id=target></div></div>"#);
            let mut renderer = crate::Renderer::new();
            let mut doc = renderer.load_html_vp(&source, 240.0, 200.0);
            let fragments = &node(&doc, "target").layout.box_fragments;
            assert_eq!(fragments.len(), 2);
            let center = |rect: crate::types::Rect| (rect.x + rect.w * 0.5, rect.y + rect.h * 0.5);
            let a = center(fragments[0]);
            let b = center(fragments[1]);
            let mut pixels = tiny_skia::Pixmap::new(240, 200).unwrap();
            renderer.render(&mut doc, &mut pixels, 1.0);
            let pixel = |(x, y): (f32, f32)| pixels.pixel(x as u32, y as u32).unwrap().demultiply();
            let green = tiny_skia::ColorU8::from_rgba(0, 255, 0, 255);
            let white = tiny_skia::ColorU8::from_rgba(255, 255, 255, 255);
            assert_eq!(pixel(a), green, "{direction}/{decoration} first fragment");
            assert_eq!(pixel(b), green, "{direction}/{decoration} second fragment");
            assert_eq!(pixel((2.0 * a.0 - b.0, 2.0 * a.1 - b.1)), white, "{direction}/{decoration} first copy");
            assert_eq!(pixel((2.0 * b.0 - a.0, 2.0 * b.1 - a.1)), white, "{direction}/{decoration} second copy");
        }
    }
}

#[test]
fn vertical_rotated_absolute_overflow_retains_its_own_column_reference_rects() {
    use crate::renderer::fragment_transform;
    use crate::types::Rect;

    for mode in ["vertical-lr", "vertical-rl", "sideways-lr", "sideways-rl"] {
        for direction in ["ltr", "rtl"] {
            let css = format!(
                "writing-mode:{mode};direction:{direction};block-size:100px;inline-size:150px;columns:3;column-fill:auto"
            );
            let doc = layout(&css, "<div id=owner style='transform:rotate(180deg);block-size:77px'>
                <div id=leaf style='position:absolute;inset-block-start:100px;inset-inline-start:0;
                    inline-size:100%;block-size:200px'></div></div>");
            let container = node(&doc, "m").layout.content_rect;
            let owner = node(&doc, "owner");
            let leaf = node(&doc, "leaf");
            let case = format!("{mode}/{direction}");
            let bottom_start = (mode == "sideways-lr") != (direction == "rtl");
            let y = if bottom_start { container.y + 100.0 } else { container.y };
            let advance = if bottom_start { -50.0 } else { 50.0 };
            let block_start = if mode.ends_with("-rl") { container.right() } else { container.x };
            let columns = [
                Rect::new(container.x, y + advance, 100.0, 50.0),
                Rect::new(container.x, y + 2.0 * advance, 100.0, 50.0),
            ];
            assert!(owner.layout.box_fragments.is_empty(), "{case}");
            assert_eq!(doc.get_client_rects(owner.node_id).len(), 1, "{case}");
            assert_eq!(doc.parent_element(leaf.node_id), Some(owner.node_id));
            assert_eq!(leaf.layout.box_fragments, columns, "{case}");
            assert!(fragment_transform::applies(owner), "{case}");
            assert_eq!(&fragment_transform::fragments(owner)[1..], &columns, "{case}");
            for (index, column) in columns.iter().enumerate() {
                assert_eq!(fragment_transform::reference_rect(owner, index + 1),
                    Rect::new(block_start, column.y, 0.0, 50.0), "{case}");
                let region = fragment_transform::region(owner, index + 1);
                assert!(region.contains(column.x + 50.0, column.y + 25.0), "{case}");
                assert!(!region.contains(container.x + 50.0, y + 25.0), "{case}");
            }
        }
    }
}

#[test]
fn a_transformed_vertical_column_box_fragments_only_the_fixed_leaves_it_owns() {
    use crate::types::Rect;
    for mode in ["vertical-rl", "vertical-lr"] {
        for direction in ["ltr", "rtl"] {
            for (outer, inner, fragments_here) in [
                ("transform:translateX(0)", "", true),
                ("font-size:200%;transform:translateX(1em) translateX(-32px)", "", true),
                ("transform:none", "", false),
                ("transform:translateX(0)", "transform:translateX(0);inset-block-start:10px", false),
            ] {
                let css = format!("writing-mode:{mode};direction:{direction};width:100px;height:100px;column-fill:auto");
                let doc = layout(&css, &format!("<div id=cb style='{outer}'>FAIL
                    <div id=inner style='position:relative;{inner}'><div style='position:absolute'>
                    <div id=fixed style='position:fixed;inset-block-start:0;inset-inline-start:0;
                        block-size:200px;inline-size:50px'></div></div></div></div>"));
                let fixed = node(&doc, "fixed");
                let bounds = node(&doc, "m").layout.content_rect;
                let label = (mode, direction, outer, inner);
                assert!(node(&doc, "cb").layout.box_fragments.is_empty(), "{label:?}");
                if fragments_here {
                    let (start, advance) = if direction == "rtl" { (50.0, -50.0) } else { (0.0, 50.0) };
                    assert_eq!(fixed.layout.box_fragments, [
                        Rect::new(bounds.x, bounds.y + start, 100.0, 50.0),
                        Rect::new(bounds.x, bounds.y + start + advance, 100.0, 50.0),
                    ], "{label:?}");
                } else {
                    assert!(fixed.layout.box_fragments.is_empty(), "{label:?}");
                    let expected_edge = if inner.is_empty() {
                        if mode == "vertical-rl" { 800.0 } else { 0.0 }
                    } else {
                        let padding = node(&doc, "inner").layout.padding_rect;
                        if mode == "vertical-rl" { padding.right() } else { padding.x }
                    };
                    let fixed_box = fixed.layout.border_rect;
                    let actual_edge = if mode == "vertical-rl" { fixed_box.right() } else { fixed_box.x };
                    assert_eq!(actual_edge, expected_edge, "{label:?}");
                }
            }
        }
    }
}

#[test]
fn a_vertical_column_fragments_absolute_overflow_without_splitting_its_containing_block() {
    use crate::types::Rect;
    for mode in ["vertical-rl", "vertical-lr"] {
        for direction in ["ltr", "rtl"] {
            for overflow in ["visible", "clip"] {
                let css = format!("writing-mode:{mode};direction:{direction};width:100px;height:100px;column-fill:auto");
                let doc = layout(&css, &format!("<div id=cb style='position:relative;overflow:{overflow}'>
                    FAIL<div id=abs style='position:absolute;inset-block-start:0;inset-inline-start:0;
                        inline-size:50px;block-size:200px'></div></div>"));
                let bounds = node(&doc, "m").layout.content_rect;
                let cb = node(&doc, "cb");
                let child = node(&doc, "abs");
                let case = (mode, direction, overflow);
                assert!(cb.layout.box_fragments.is_empty(), "{case:?}");
                assert_eq!(cb.layout.line_cache.len(), 1, "{case:?}");
                if overflow == "visible" {
                    let (start, advance) = if direction == "rtl" { (50.0, -50.0) } else { (0.0, 50.0) };
                    assert_eq!(child.layout.box_fragments, [
                        Rect::new(bounds.x, bounds.y + start, 100.0, 50.0),
                        Rect::new(bounds.x, bounds.y + start + advance, 100.0, 50.0),
                    ], "{case:?}");
                } else {
                    assert!(child.layout.box_fragments.is_empty(), "{case:?}");
                }
            }
        }
    }
}

#[test]
fn an_empty_vertical_column_flex_container_fragments_its_absolute_child() {
    for mode in ["vertical-rl", "vertical-lr"] {
        for direction in ["ltr", "rtl"] {
            let css = format!("writing-mode:{mode};direction:{direction};width:100px;height:100px;column-fill:auto");
            let doc = layout(&css, "<div id=cb style='position:relative;display:flex;block-size:160px;
                border-block:20px solid green'><div id=abs style='position:absolute;inline-size:100%;
                block-size:160px'></div></div>");
            let bounds = node(&doc, "m").layout.content_rect;
            let cb = &node(&doc, "cb").layout.box_fragments;
            let abs = &node(&doc, "abs").layout.box_fragments;
            assert_eq!(cb.len(), 2, "{mode}/{direction}");
            assert_eq!(abs.len(), 2, "{mode}/{direction}");
            let from_right = mode == "vertical-rl";
            for (index, (parent, child)) in cb.iter().zip(abs).enumerate() {
                assert_eq!((parent.w, parent.h, child.w, child.h), (100.0, 50.0, 80.0, 50.0),
                    "{mode}/{direction}/{index}");
                assert_eq!((parent.x, parent.y), (bounds.x, child.y), "{mode}/{direction}/{index}");
                let y = bounds.y + if (direction == "rtl") == (index == 0) { 50.0 } else { 0.0 };
                let x = bounds.x + if from_right == (index == 0) { 0.0 } else { 20.0 };
                assert_eq!((child.x, child.y), (x, y), "{mode}/{direction}/{index}");
            }
        }
    }
}

#[test]
fn absolute_anchor_in_an_empty_vertical_column_wrapper_gets_two_fragments() {
    for mode in ["vertical-rl", "vertical-lr"] {
        for direction in ["ltr", "rtl"] {
            let css = format!("writing-mode:{mode};direction:{direction};width:100px;height:100px;columns:5");
            let doc = layout(&css, "<div style='block-size:110px'></div><div style='position:relative'>
                <div style='block-size:110px'></div>
                <div id=wrapper style='position:relative;block-size:110px'>
                    <div id=anchor style='anchor-name:--a;position:absolute;inline-size:10px;block-size:110px'></div>
                </div>
                <div style='block-size:170px'></div>
                <div id=follower style='position:absolute;position-anchor:--a;position-area:inline-end center;
                    inline-size:10px;block-size:100%'></div></div>");
            let wrapper = node(&doc, "wrapper").layout.box_fragments.as_slice();
            let anchor = node(&doc, "anchor").layout.box_fragments.as_slice();
            let follower = node(&doc, "follower").layout.box_fragments.as_slice();
            assert_eq!(wrapper.len(), 2, "{mode}/{direction}");
            assert_eq!(anchor.len(), 2, "{mode}/{direction}");
            assert_eq!(follower.len(), 2, "{mode}/{direction}");
            let inline_advance = if direction == "rtl" { -10.0 } else { 10.0 };
            for ((parent, source), target) in wrapper.iter().zip(anchor).zip(follower) {
                assert_eq!((parent.x, parent.w, parent.h), (source.x, source.w, 20.0), "{mode}/{direction}");
                assert_eq!((source.x, source.w, source.h), (target.x, target.w, 10.0), "{mode}/{direction}");
                assert_eq!(target.y, source.y + inline_advance, "{mode}/{direction}");
            }
        }
    }
}

#[test]
fn positioned_anchor_fragments_follow_their_vertical_spanner_row() {
    use crate::types::Rect;
    for mode in ["vertical-rl", "vertical-lr"] {
        for direction in ["ltr", "rtl"] {
            let doc = super::harness::parse_and_layout(&format!(r#"
                <!doctype html><style>body{{margin:0}}
                #outer{{writing-mode:{mode};direction:{direction};position:relative}}
                #m{{columns:5;gap:0;inline-size:100px}}
                #wrapper{{position:relative;block-size:70px}}
                #anchor{{anchor-name:--a;position:absolute;inline-size:100%;block-size:40px}}
                #span{{column-span:all;block-size:20px}}
                #follower{{position:absolute;position-anchor:--a;position-area:block-end center;
                    inline-size:100%;block-size:80px}}
                </style><div id=outer><div id=m>
                <div id=wrapper><div style='block-size:30px'></div><div id=anchor></div></div>
                <div style='block-size:30px'></div><div id=span></div>
                <div style='block-size:60px'></div><div style='block-size:180px'></div>
                <div style='block-size:60px'></div></div><div id=follower></div></div>
            "#), 800.0);
            let label = format!("{mode}/{direction}");
            let owner = node(&doc, "m");
            let bounds = owner.layout.content_rect;
            let rows = &owner.layout.multicol.as_ref().unwrap().rows;
            assert_eq!((bounds.w, bounds.h), (100.0, 100.0), "{label}");
            assert_eq!(rows.len(), 2, "{label}");
            assert_eq!((rows[0].first_column.w, rows[1].first_column.w), (20.0, 60.0), "{label}");
            let rl = mode == "vertical-rl";
            let x = bounds.x + if rl { 80.0 } else { 0.0 };
            let y = bounds.y + if direction == "rtl" { 60.0 } else { 20.0 };
            let dy = if direction == "rtl" { -20.0 } else { 20.0 };
            let anchor = node(&doc, "anchor");
            assert_eq!(anchor.layout.box_fragments, [
                Rect::new(x + if rl { 0.0 } else { 10.0 }, y, 10.0, 20.0),
                Rect::new(x, y + dy, 20.0, 20.0),
                Rect::new(x + if rl { 10.0 } else { 0.0 }, y + 2.0 * dy, 10.0, 20.0),
            ], "{label}");
            let follower = node(&doc, "follower").layout.border_rect;
            assert_eq!(follower, Rect::new(bounds.x + if rl { 0.0 } else { 20.0 },
                bounds.y + 20.0, 80.0, 60.0), "{label}");
        }
    }
}

#[test]
fn direct_vertical_spanners_split_mixed_and_consecutive_column_rows() {
    let mixed = "<div id=a style='column-span:all;block-size:20px'></div>\
        <div id=b style='block-size:10px'></div>\
        <div id=c style='block-size:30px;break-before:column'></div>\
        <div id=d style='column-span:all;block-size:40px'></div>\
        <div id=e style='block-size:15px'></div>\
        <div id=f style='block-size:25px;break-before:column'></div>\
        <div id=g style='column-span:all;block-size:50px'></div>";
    let consecutive = "<div id=a style='column-span:all;block-size:20px'></div>\
        <div id=b style='column-span:all;block-size:30px'></div>\
        <div id=c style='block-size:10px'></div>";
    let mixed_boxes = [
        ("a", 145.0, 0.0, 20.0, 120.0), ("b", 135.0, 0.0, 10.0, 60.0),
        ("c", 115.0, 60.0, 30.0, 60.0), ("d", 75.0, 0.0, 40.0, 120.0),
        ("e", 60.0, 0.0, 15.0, 60.0), ("f", 50.0, 60.0, 25.0, 60.0),
        ("g", 0.0, 0.0, 50.0, 120.0),
    ];
    let consecutive_boxes = [
        ("a", 40.0, 0.0, 20.0, 120.0), ("b", 10.0, 0.0, 30.0, 120.0),
        ("c", 0.0, 0.0, 10.0, 60.0),
    ];
    for mode in ["vertical-rl", "vertical-lr"] {
        let css = format!("height:120px;writing-mode:{mode};column-fill:auto");
        for (content, width, affected, boxes, expected_rows) in [
            (mixed, 165.0, 4, mixed_boxes.as_slice(), &[(115.0, 30.0, 2), (50.0, 25.0, 2)][..]),
            (consecutive, 60.0, 3, consecutive_boxes.as_slice(), &[(0.0, 10.0, 1)][..]),
        ] {
            let doc = layout(&css, &format!(
                "<style>#m > div{{break-inside:avoid}}</style>{content}"
            ));
            let multicol = &node(&doc, "m").layout;
            let content = multicol.content_rect;
            assert_eq!((content.w, content.h), (width, 120.0), "{mode}");
            let physical_x = |x, w| if mode == "vertical-rl" { x } else { width - x - w };
            for &(id, x, y, w, h) in boxes {
                let child = &node(&doc, id).layout;
                let rect = child.border_rect;
                assert_eq!(
                    (rect.x - content.x, rect.y - content.y, rect.w, rect.h),
                    (physical_x(x, w), y, w, h),
                    "{mode} #{id}",
                );
                assert!(child.box_fragments.is_empty(), "{mode} #{id}");
            }
            let rows = &multicol.multicol.as_ref().unwrap().rows;
            assert_eq!(rows.len(), affected, "{mode}");
            let occupied: Vec<_> = rows.iter().filter(|row| !row.occupied_columns.is_empty()).collect();
            assert_eq!(occupied.len(), expected_rows.len(), "{mode}");
            for (row, &(x, w, count)) in occupied.into_iter().zip(expected_rows) {
                let first = row.first_column;
                assert_eq!((first.x, first.y, first.w, first.h), (physical_x(x, w), 0.0, w, 60.0));
                assert_eq!(row.column_axis, 1);
                assert_eq!(row.column_advance, [0.0, 60.0]);
                assert_eq!(row.occupied_columns.as_ref(), &[0..count]);
            }
        }
    }
}

#[test]
fn direct_vertical_spanner_resolves_percentage_edges_against_the_full_span() {
    for mode in ["vertical-rl", "vertical-lr", "sideways-rl", "sideways-lr"] {
        let css = format!("height:120px;writing-mode:{mode};column-fill:auto");
        let doc = layout(&css,
            "<div id=span style='column-span:all;block-size:20px;padding-top:10%;padding-bottom:5%;\
                border-top:3px solid;border-bottom:2px solid'>\
                <div id=content style='height:100%;block-size:10px'></div></div>");
        let span = &node(&doc, "span").layout;
        assert_eq!((span.border_rect.h, span.content_rect.h), (120.0, 97.0), "{mode}");
        assert_eq!(node(&doc, "content").layout.border_rect.h, 97.0, "{mode}");
    }
}

#[test]
fn definite_vertical_spanners_split_retained_rules_under_both_inline_directions() {
    use crate::renderer::display_list::PaintCmd;
    use crate::types::{Color, Rect};

    for mode in ["vertical-rl", "vertical-lr", "sideways-rl", "sideways-lr"] {
        for direction in ["ltr", "rtl"] {
            let css = format!("width:100px;height:400px;writing-mode:{mode};direction:{direction};\
                column-gap:10px;column-rule:10px solid orange");
            for (children, rule_sections) in [
                ("<div style='block-size:80px'></div>\
                    <div id=span style='column-span:all;block-size:20px'></div>\
                    <div style='block-size:80px'></div>", &[(0.0, 40.0), (60.0, 40.0)][..]),
                ("<div style='block-size:20px'></div>\
                    <div style='block-size:20px;break-before:column'></div>", &[(0.0, 100.0)][..]),
            ] {
                let doc = layout(&css, children);
                let owner = node(&doc, "m").layout.content_rect;
                assert_eq!((owner.w, owner.h), (100.0, 400.0), "{mode}/{direction}");
                if let Some(span) = crate::dom::query_selector(&doc.root, "#span") {
                    assert_eq!(span.layout.border_rect, Rect::new(owner.x + 40.0, owner.y, 20.0, 400.0));
                }
                let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 800.0, 600.0);
                let mut rules: Vec<_> = list.commands.iter().filter_map(|command| match command {
                    PaintCmd::Border { rect, widths, colors, .. }
                        if widths[0] == 10.0 && colors[0] == Color::rgb(255, 165, 0) => Some(*rect),
                    _ => None,
                }).collect();
                rules.sort_by(|a, b| a.x.total_cmp(&b.x));
                let expected: Vec<_> = rule_sections.iter().map(|&(x, width)|
                    Rect::new(owner.x + x, owner.y + 195.0, width, 10.0)).collect();
                assert_eq!(rules, expected, "{mode}/{direction}");
            }
        }
    }
}

#[test]
fn vertical_multicol_fragment_decoration_clips_snap_to_the_fill_plane() {
    for mode in ["vertical-rl", "vertical-lr", "sideways-rl", "sideways-lr"] {
        for offset in [25.375, 25.625] {
            let html = format!(r#"<!doctype html><style>
                body{{margin:0;background:white}}
                #owner{{margin-left:{offset}px;writing-mode:{mode};width:100px;height:400px;
                    columns:2;column-gap:10px}}
                #fill{{block-size:80px;background:lightgreen}}
                #span{{column-span:all;block-size:20px}}
                #after{{block-size:80px}}
                </style><div id=owner><div id=fill></div><div id=span></div><div id=after></div></div>"#);
            let mut renderer = crate::Renderer::new();
            let mut doc = renderer.load_html_vp(&html, 180.0, 420.0);
            let mut pixels = tiny_skia::Pixmap::new(180, 420).unwrap();
            renderer.render(&mut doc, &mut pixels, 1.0);
            let fragments = &node(&doc, "fill").layout.box_fragments;
            assert_eq!(fragments.len(), 2, "{mode}/{offset}");
            for fragment in fragments {
                assert_ne!(fragment.x.fract(), 0.0, "{mode}/{offset}");
                let left = (fragment.x + 0.5).floor() as u32;
                let right = (fragment.right() + 0.5).floor() as u32;
                let y = (fragment.y + fragment.h / 2.0) as u32;
                for (x, expected) in [(left - 1, (255, 255, 255)), (left, (144, 238, 144)),
                    (right - 1, (144, 238, 144)), (right, (255, 255, 255))] {
                    let pixel = pixels.pixel(x, y).unwrap();
                    assert_eq!((pixel.red(), pixel.green(), pixel.blue()), expected,
                        "{mode}/{offset} at ({x}, {y})");
                }
            }
        }
    }
}

#[test]
fn definite_vertical_spanner_preserves_trailing_overflow_columns() {
    use crate::types::Rect;

    for mode in ["vertical-rl", "vertical-lr", "sideways-rl", "sideways-lr"] {
        let right_to_left = mode.ends_with("-rl");
        for direction in ["ltr", "rtl"] {
            let css = format!("width:50px;height:100px;writing-mode:{mode};direction:{direction};column-fill:auto");
            let doc = layout(&css, "<div id=span style='column-span:all;block-size:50px'></div>\
                <div id=filler style='width:10px;height:10px'></div>");
            let owner = node(&doc, "m").layout.content_rect;
            assert_eq!((owner.w, owner.h), (50.0, 100.0), "{mode}/{direction}");
            assert_eq!(node(&doc, "span").layout.border_rect, owner);
            let filler = &node(&doc, "filler").layout.box_fragments;
            assert_eq!(filler.len(), 10, "{mode}/{direction}: {filler:?}");
            let x = if right_to_left { owner.x - 1.0 } else { owner.right() };
            let inline_from_bottom = (mode == "sideways-lr") != (direction == "rtl");
            let (y, step) = if inline_from_bottom { (owner.bottom() - 10.0, -50.0) }
                else { (owner.y, 50.0) };
            for (index, rect) in filler.iter().enumerate() {
                assert_eq!(*rect, Rect::new(x, y + index as f32 * step, 1.0, 10.0), "{mode}/{direction}");
            }
        }
    }
}

#[test]
fn wrapped_definite_vertical_spanners_keep_their_dom_and_column_fragments() {
    use crate::types::Rect;

    for mode in ["vertical-rl", "vertical-lr", "sideways-rl", "sideways-lr"] {
        let right_to_left = mode.ends_with("-rl");
        for direction in ["ltr", "rtl"] {
            let css = format!("width:50px;height:100px;writing-mode:{mode};direction:{direction};column-fill:auto");
            let doc = layout(&css, "<div id=wrapper>\
                <div id=span style='column-span:all;block-size:50px'></div>\
                <div id=filler style='width:10px;height:10px'></div></div>");
            let owner = node(&doc, "m").layout.content_rect;
            let wrapper = node(&doc, "wrapper");
            let span = node(&doc, "span");
            assert_eq!(doc.parent_element(span.node_id), Some(wrapper.node_id), "{mode}/{direction}");
            assert_eq!((owner.w, owner.h), (50.0, 100.0), "{mode}/{direction}");
            assert_eq!(span.layout.border_rect, owner, "{mode}/{direction}");
            let fragments = &wrapper.layout.box_fragments;
            assert_eq!(fragments.len(), 10, "{mode}/{direction}: {fragments:?}");
            assert_eq!(wrapper.layout.border_rect, fragments[0], "{mode}/{direction}");
            let x = if right_to_left { owner.x - 1.0 } else { owner.right() };
            let inline_from_bottom = (mode == "sideways-lr") != (direction == "rtl");
            let (y, step) = if inline_from_bottom { (owner.y + 50.0, -50.0) } else { (owner.y, 50.0) };
            for (index, rect) in fragments.iter().enumerate() {
                assert_eq!(*rect, Rect::new(x, y + index as f32 * step, 1.0, 50.0), "{mode}/{direction}");
            }
            assert_eq!(node(&doc, "filler").layout.box_fragments.len(), 10, "{mode}/{direction}");
        }
    }
}

#[test]
fn a_nested_vertical_multicol_flex_item_continues_its_trailing_span_in_the_next_column() {
    use crate::types::Rect;

    for mode in ["vertical-lr", "vertical-rl", "sideways-lr", "sideways-rl"] {
        for direction in ["ltr", "rtl"] {
            for (capacity, leading) in [(100.5, 0.0), (100.5, 10.25), (200.5, 0.0)] {
                let lead = if leading == 0.0 { "" } else {
                    "<div style='inline-size:50.25px;block-size:10.25px'></div>"
                };
                let doc = layout(
                    &format!("writing-mode:{mode};direction:{direction};block-size:{capacity}px;inline-size:100.5px;column-fill:auto"),
                    &format!("{lead}<div id=flex style='display:flex;flex-direction:column'>
                        <div id=nested style='inline-size:50.25px;columns:2;column-gap:0;column-fill:auto'>
                            <div id=run style='inline-size:50.25px;block-size:160.5px'></div>
                            <div id=span style='column-span:all;block-size:30.25px;break-inside:avoid'></div>
                        </div>
                        <div id=middle style='block-size:50.25px'></div>
                        <div id=last style='block-size:20px'></div>
                    </div>"),
                );
                let m = node(&doc, "m").layout.content_rect;
                let flex = node(&doc, "flex");
                let nested = node(&doc, "nested");
                let span = node(&doc, "span");
                assert_eq!(doc.parent_element(nested.node_id), Some(flex.node_id));
                assert_eq!(doc.parent_element(span.node_id), Some(nested.node_id));
                let bottom_start = (mode == "sideways-lr") != (direction == "rtl");
                let first_y = if bottom_start { m.y + 50.25 } else { m.y };
                let advance = if bottom_start { -50.25 } else { 50.25 };
                let rect_at = |offset: f32, y, width| {
                    let x = if mode.ends_with("-rl") { m.right() - offset - width } else { m.x + offset };
                    Rect::new(x, y, width, 50.25)
                };
                assert_eq!(node(&doc, "run").layout.box_fragments,
                    [rect_at(leading, first_y, 80.25), rect_at(leading, first_y + advance * 0.5, 80.25)]);
                let (next_y, next_offset) = if capacity < 180.75 {
                    assert_eq!(nested.layout.box_fragments,
                        [rect_at(leading, first_y, capacity - leading), rect_at(0.0, first_y + advance, 30.25)]);
                    assert_eq!(flex.layout.box_fragments,
                        [rect_at(leading, first_y, capacity - leading), rect_at(0.0, first_y + advance, 100.5)]);
                    (first_y + advance, 0.0)
                } else {
                    assert!(nested.layout.box_fragments.is_empty());
                    assert!(flex.layout.box_fragments.is_empty());
                    (first_y, leading + 80.25)
                };
                assert_eq!(span.layout.border_rect, rect_at(next_offset, next_y, 30.25));
                assert_eq!(node(&doc, "middle").layout.border_rect, rect_at(next_offset + 30.25, next_y, 50.25));
                assert_eq!(node(&doc, "last").layout.border_rect, rect_at(next_offset + 80.5, next_y, 20.0));
            }
        }
    }
}

/// Debug dump (ignored): every box's border rect, fragments and physical
/// lines for the page named by `WC_DUMP_HTML`, with Ahem loaded.
#[test]
#[ignore]
fn dump_vertical_multicol_layout() {
    let Ok(path) = std::env::var("WC_DUMP_HTML") else { return };
    let html = std::fs::read_to_string(path).unwrap();
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    let _ = fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf"));
    let mut renderer = crate::Renderer::from_font_system(fonts);
    let doc = renderer.load_html_vp(&html, 800.0, 600.0);
    fn walk(node: &WebCore, depth: usize) {
        if node.is_text_node() { return; }
        let r = node.layout.border_rect;
        eprintln!("{}{} {:?} border=({},{},{},{}) fragments={:?}", "  ".repeat(depth), node.tag,
            node.attributes.get("class"), r.x, r.y, r.w, r.h, node.layout.box_fragments);
        if node.layout.inline_flow_geometry().is_some() && !node.layout.line_cache.is_empty() {
            for line in lines(node) { eprintln!("{}  line {:?}", "  ".repeat(depth), line); }
        }
        for child in node.effective_children() { walk(child, depth + 1); }
    }
    walk(&doc.root, 0);
}

/// A grid whose item is a vertical multicol container: the item's block
/// size (its physical width) sizes the grid's row track.
fn grid_chain(levels: usize) -> String {
    let mut html = String::from("<p>a</p><p>b</p><p>c</p>");
    for _ in 0..levels {
        html = format!("<div class=g><div class=m>{html}</div></div>");
    }
    format!(r#"<!doctype html><style>
        body{{margin:0}}p{{margin:0;break-before:column}}
        .g{{display:grid;writing-mode:vertical-rl;height:400px}}
        .m{{columns:3;column-fill:auto;column-gap:0;font:16px/20px monospace}}
        </style><div id=root>{html}</div>"#)
}

#[test]
fn a_vertical_multicol_grid_item_contributes_its_column_extent_not_its_children_sum() {
    // Three paragraphs forced into three columns: the multicol is one 20px
    // line wide, not 60px (css-multicol-1 §3.4), and so is the grid's row.
    let doc = super::harness::parse_and_layout(&grid_chain(1), 800.0);
    let grid = crate::dom::query_selector(&doc.root, ".g").unwrap();
    let multicol = crate::dom::query_selector(&doc.root, ".m").unwrap();
    assert!(near(multicol.layout.border_rect.w, 20.0), "multicol {:?}", multicol.layout.border_rect);
    assert!(near(grid.layout.border_rect.w, 20.0), "grid {:?}", grid.layout.border_rect);
}

#[test]
fn nested_vertical_multicol_grid_items_measure_each_container_a_bounded_number_of_times() {
    // Each measuring layout is memoized per (node, inline size) for the
    // document pass, and clones keep node ids, so an inner container
    // measured inside an outer one's measuring layout is not measured again:
    // the count grows with the depth, not exponentially.
    let count = |levels| {
        crate::layout::MULTICOL_EXTENT_LAYOUTS.with(|count| count.set(0));
        let _doc = super::harness::parse_and_layout(&grid_chain(levels), 800.0);
        crate::layout::MULTICOL_EXTENT_LAYOUTS.with(|count| count.get())
    };
    let (two, four) = (count(2), count(4));
    assert!(four <= 4 * 4, "4 levels took {four} measuring layouts (2 levels: {two})");
    assert!(four <= two * 3, "4 levels took {four} measuring layouts, 2 levels {two}");
}
