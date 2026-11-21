//! Lines beside floats in a column flow (css-break-3 §4; CSS 2.1 §9.5;
//! `layout::block` `flatten_float_lines`, `wrap_inline_float_run`,
//! `pushed_float_floors`). A paragraph whose inline formatting context
//! holds floats fragments with them: its lines are line pieces, the space
//! that floats push lines down by breaks anywhere, and each float
//! fragments beside the lines from where it starts. A float that a break
//! pushes to a later column has the lines and blocks beside its old place
//! laid out again without it. Numbers from Chrome 157
//! (`data/wcdoc/agent-tools/mcr8/c/shapes.html` and the WPT css-break
//! tests named per case).

/// Client rects (x, y, w, h) of each `#id`, rounded to 0.1px, in a page
/// with no body margin.
fn rects(html: &str, ids: &[&str]) -> Vec<Vec<(f32, f32, f32, f32)>> {
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base(&format!("<!doctype html><body style=margin:0>{html}"), "", 800.0, 600.0);
    let round = |v: f32| (v * 10.0).round() / 10.0;
    ids.iter().map(|id| {
        let node = doc.get_element_by_id(id).unwrap();
        doc.get_client_rects(node).iter().map(|b| (round(b.x), round(b.y), round(b.w), round(b.h))).collect()
    }).collect()
}

const IB: &str = "display:inline-block;vertical-align:top";

/// WPT `line-pushed-by-float-000`: an inline-block after a full-width float
/// lies below it, in the second column.
#[test]
fn line_after_full_width_float_follows_its_last_fragment() {
    let html = format!("<div style='columns:2;gap:0;column-fill:auto;width:100px;height:100px'>\
        <div id=f style='float:left;width:100%;height:150px'></div>\
        <div id=ib style='{IB};width:100%;height:50px'></div></div>");
    let got = rects(&html, &["f", "ib"]);
    assert_eq!(got[0], [(0.0, 0.0, 50.0, 100.0), (50.0, 0.0, 50.0, 50.0)]);
    assert_eq!(got[1], [(50.0, 50.0, 50.0, 50.0)]);
}

/// WPT `line-pushed-by-float-001`: the same across four columns.
#[test]
fn line_after_float_over_four_columns() {
    let html = format!("<div style='columns:4;gap:0;column-fill:auto;width:100px;height:100px'>\
        <div id=f style='float:left;width:100%;height:350px'></div>\
        <div id=ib style='{IB};width:100%;height:50px'></div></div>");
    let got = rects(&html, &["f", "ib"]);
    assert_eq!(got[0], [(0.0, 0.0, 25.0, 100.0), (25.0, 0.0, 25.0, 100.0), (50.0, 0.0, 25.0, 100.0),
        (75.0, 0.0, 25.0, 50.0)]);
    assert_eq!(got[1], [(75.0, 50.0, 25.0, 50.0)]);
}

/// WPT `inline-with-float-001`: a float inside an inline box after a block
/// fragments from the line it follows; the next line lies below its last
/// fragment.
#[test]
fn float_in_inline_box_fragments_between_lines() {
    let html = format!("<div style='columns:4;gap:0;column-fill:auto;width:100px;height:100px;orphans:1;widows:1'>\
        <div style='height:70px'></div><span>\
        <div id=a1 style='{IB};width:100%;height:30px'></div>\
        <div id=a2 style='{IB};width:100%;height:20px'></div>\
        <div id=af style='float:left;width:100%;height:200px'></div>\
        <div id=a3 style='{IB};width:100%;height:80px'></div></span></div>");
    let got = rects(&html, &["a1", "a2", "af", "a3"]);
    assert_eq!(got[0], [(0.0, 70.0, 25.0, 30.0)]);
    assert_eq!(got[1], [(25.0, 0.0, 25.0, 20.0)]);
    assert_eq!(got[2], [(25.0, 20.0, 25.0, 80.0), (50.0, 0.0, 25.0, 100.0), (75.0, 0.0, 25.0, 20.0)]);
    assert_eq!(got[3], [(75.0, 20.0, 25.0, 80.0)]);
}

/// WPT `text-indent-and-wide-float`: the first line, indented, does not fit
/// below the float in the first column and starts the second.
#[test]
fn indented_first_line_below_float_moves_to_next_column() {
    let html = format!("<div style='columns:2;gap:0;column-fill:auto;width:100px;height:110px;\
        text-indent:25px;font-size:0'><span>\
        <div id=cf style='float:left;width:100%;height:100px'></div>\
        <div id=c1 style='{IB};width:25px;height:25px'></div> <div id=c2 style='{IB};width:50px;height:25px'></div> \
        <div id=c3 style='{IB};width:50px;height:25px'></div> <div id=c4 style='{IB};width:50px;height:25px'></div>\
        </span></div>");
    let got = rects(&html, &["cf", "c1", "c2", "c3", "c4"]);
    assert_eq!(got[0], [(0.0, 0.0, 50.0, 100.0)]);
    assert_eq!(got[1], [(75.0, 0.0, 25.0, 25.0)]);
    assert_eq!(got[2], [(50.0, 25.0, 50.0, 25.0)]);
    assert_eq!(got[3], [(50.0, 50.0, 50.0, 25.0)]);
    assert_eq!(got[4], [(50.0, 75.0, 50.0, 25.0)]);
}

/// WPT `widows-orphans-022`: three widows move to the second column and the
/// float after them follows.
#[test]
fn float_after_widows_follows_them() {
    let html = "<div style='columns:2;gap:0;column-fill:auto;width:100px;height:100px;line-height:25px;\
        orphans:1;widows:3'><div id=w><div style='height:50px'></div><br><br><br><br>\
        <div id=wf style='float:left;width:100%;height:25px'></div></div></div>";
    let got = rects(html, &["w", "wf"]);
    assert_eq!(got, [vec![(0.0, 0.0, 50.0, 100.0), (50.0, 0.0, 50.0, 75.0)], vec![(50.0, 75.0, 50.0, 25.0)]]);
}

/// The floats of a paragraph are placed after its lines are laid out again
/// across the columns (`float_lane_in_lines`), and a block after the
/// paragraph clears their last fragment.
#[test]
fn float_in_split_lines_then_clearance() {
    let html = format!("<div style='columns:2;gap:0;column-fill:auto;width:100px;height:100px;font-size:0'>\
        <div><div id=e1 style='{IB};width:50px;height:50px'></div>\
        <div id=ef style='float:left;width:100%;height:120px'></div>\
        <div id=e2 style='{IB};width:50px;height:50px'></div></div>\
        <div id=ec style='clear:both;height:10px'></div></div>");
    let got = rects(&html, &["e1", "ef", "e2", "ec"]);
    assert_eq!(got[0], [(0.0, 0.0, 50.0, 50.0)]);
    assert_eq!(got[1], [(0.0, 50.0, 50.0, 50.0), (50.0, 0.0, 50.0, 70.0)]);
    assert_eq!(got[2], [(100.0, 0.0, 50.0, 50.0)]);
    assert_eq!(got[3], [(100.0, 50.0, 50.0, 10.0)]);
}

/// The anonymous block that holds a column flow's inline content and
/// floats (`wrap_inline_float_run`) is not observable: an inline box keeps
/// its line fragments, a child selector still matches, hit testing finds
/// the inline-block, and the offset parent is unchanged.
#[test]
fn inline_float_run_wrapper_is_not_observable() {
    let html = format!("<div id=m style='position:relative;columns:2;gap:0;column-fill:auto;width:100px;height:100px;\
        font-size:0'><span id=g1><div id=g0 style='{IB};width:20px;height:18px'></div>\
        <div id=gf style='float:left;width:100%;height:150px'></div>\
        <div id=g2 style='{IB};width:100%;height:50px'></div></span></div>");
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html_with_base(&format!("<!doctype html><body style=margin:0>{html}"), "", 800.0, 600.0);
    let span = doc.get_element_by_id("g1").unwrap();
    let g2 = doc.get_element_by_id("g2").unwrap();
    let m = doc.get_element_by_id("m").unwrap();
    let span_rects: Vec<(f32, f32)> = doc.get_client_rects(span).iter().filter(|b| b.w > 0.0)
        .map(|b| (b.x, b.y)).collect();
    // Chrome 157: the first line in the first column, the line after the
    // float (which ends 68px into the second) in the third.
    assert_eq!(span_rects.first(), Some(&(0.0, 0.0)), "{span_rects:?}");
    assert_eq!(span_rects.last(), Some(&(100.0, 0.0)), "{span_rects:?}");
    assert_eq!(doc.get_client_rects(g2).iter().map(|b| (b.x, b.y, b.w, b.h)).collect::<Vec<_>>(),
        [(100.0, 0.0, 50.0, 50.0)]);
    assert_eq!(doc.offset_parent(span), Some(m));
    assert_eq!(doc.element_from_point(125.0, 25.0), Some(g2));
    assert_eq!(doc.query_selector_all("#m > span"), [span]);
    assert_eq!(doc.parent_element(span), Some(m));
    assert_eq!(doc.child_element_count(m), 1);
}

/// WPT `tall-float-pushed-to-next-fragmentainer-004`: a float that avoids
/// breaks inside moves to the next column; the lines after it fill the
/// first column instead of leaving its old place empty.
#[test]
fn lines_fill_the_place_of_a_pushed_float() {
    let ib = |id: &str| format!("<div id='{id}' style='{IB};width:20px;height:20px'></div> ");
    let mut lines = String::new();
    for k in 2..=15 { lines.push_str(&ib(&format!("d{k}"))); }
    let html = format!("<div style='columns:5;gap:0;column-fill:auto;width:100px;height:100px;font-size:0'>\
        <div style='width:1px'>{}<div id=df style='float:left;width:25px;height:200px;break-inside:avoid'></div>\
        {lines}</div></div>", ib("d1"));
    let got = rects(&html, &["d1", "df", "d2", "d5", "d6", "d15"]);
    assert_eq!(got[0], [(0.0, 0.0, 20.0, 20.0)]);
    assert_eq!(got[1], [(20.0, 0.0, 25.0, 100.0), (40.0, 0.0, 25.0, 100.0)]);
    assert_eq!(got[2], [(0.0, 20.0, 20.0, 20.0)]);
    assert_eq!(got[3], [(0.0, 80.0, 20.0, 20.0)]);
    assert_eq!(got[4], [(60.0, 0.0, 20.0, 20.0)]);
    assert_eq!(got[5], [(80.0, 80.0, 20.0, 20.0)]);
}

/// WPT `inline-with-float-004`: the same for a float that leads its line.
#[test]
fn pushed_float_leading_its_line() {
    let ib = |id: &str| format!("<div id='{id}' style='{IB};width:100%;height:25px'></div><br>");
    let mut lines = String::new();
    for k in 1..=9 { lines.push_str(&ib(&format!("b{k}"))); }
    let html = format!("<div style='columns:5;gap:0;column-fill:auto;width:100px;height:100px;orphans:1;widows:1'>\
        <div style='height:150px'></div><span>\
        <div id=bf style='float:left;break-inside:avoid;width:100%;height:125px'></div>{lines}</span></div>");
    let got = rects(&html, &["bf", "b1", "b2", "b3", "b9"]);
    assert_eq!(got[0], [(40.0, 0.0, 20.0, 100.0), (60.0, 0.0, 20.0, 25.0)]);
    assert_eq!(got[1], [(20.0, 50.0, 20.0, 25.0)]);
    assert_eq!(got[2], [(20.0, 75.0, 20.0, 25.0)]);
    assert_eq!(got[3], [(60.0, 25.0, 20.0, 25.0)]);
    assert_eq!(got[4], [(80.0, 75.0, 20.0, 25.0)]);
}

/// WPT `tall-float-pushed-to-next-fragmentainer-000`: a monolithic float
/// that does not fit what is left of the column moves to the next one, and
/// the formatting-context root after it takes the column's full width.
#[test]
fn block_beside_pushed_float_takes_its_place() {
    let html = "<div style='columns:3;column-fill:auto;height:100px'><div style='width:100px'>\
        <div style='width:200px'><div style='width:100px;height:50px'></div>\
        <div id=tf style='float:left;width:50px;line-height:60px'><br></div>\
        <div id=tb style='clear:right;width:100px;height:50px;display:flow-root'></div></div></div></div>";
    let got = rects(html, &["tf", "tb"]);
    // Columns of (800 - 2 × 16) / 3 = 256px.
    assert_eq!(got[0], [(272.0, 0.0, 50.0, 60.0)]);
    assert_eq!(got[1], [(0.0, 50.0, 100.0, 50.0)]);
}

/// The float-floor re-layout runs once per affected column-flow child, and
/// floats it pushes again are few: over a long flow of paragraphs with
/// floats that avoid breaks, the counts stay bounded by the floats.
#[test]
fn float_floor_relayouts_are_bounded() {
    let mut body = String::new();
    for k in 0..30 {
        body.push_str(&format!("<p style='margin:0'>{}<span style='float:{};width:30px;height:{}px;\
            break-inside:avoid'></span>{}</p>", "word ".repeat(8 + k % 5), if k % 2 == 0 { "left" } else { "right" },
            40 + 13 * (k % 7), "more text ".repeat(10)));
    }
    let before = crate::layout::block::float_floor_stats_for_test();
    let html = format!("<div style='columns:3;column-fill:auto;height:120px;width:600px;font:10px/12px monospace'>\
        {body}</div>");
    let _ = rects(&html, &[]);
    let after = crate::layout::block::float_floor_stats_for_test();
    let (relayouts, again) = (after.0 - before.0, after.1 - before.1);
    assert!(relayouts <= 30 && again <= relayouts, "relayouts {relayouts}, pushed again {again}");
}

/// Timing: a long multicol article with floats lays out in bounded time
/// (the floor re-layout adds at most one layout per affected paragraph).
#[test]
fn long_multicol_article_with_floats_lays_out_quickly() {
    let mut body = String::new();
    for k in 0..400 {
        body.push_str(&format!("<p>{}<img style='float:{};width:40px;height:{}px'>{}</p>",
            "lorem ipsum dolor sit amet ".repeat(3 + k % 4), if k % 2 == 0 { "left" } else { "right" },
            30 + 11 * (k % 9), "consectetur adipiscing elit ".repeat(4)));
    }
    let start = std::time::Instant::now();
    let _ = rects(&format!("<div style='columns:3;column-fill:auto;height:400px;width:700px'>{body}</div>"), &[]);
    let elapsed = start.elapsed();
    // Debug build; generous bound against quadratic regressions.
    assert!(elapsed.as_secs_f32() < 60.0, "{elapsed:?}");
}

/// WPT css-multicol `multicol-fill-balance-036`: a monolithic float with
/// 40px margins after one line must fit a balanced column with its margin
/// box (Chrome 157: 100px), not balance as breakable flow (60px).
#[test]
fn monolithic_float_margin_box_bounds_balancing() {
    let html = "<div id=m style='width:100px;columns:2;line-height:20px;orphans:1;widows:1'>&nbsp;\
        <div id=f style='float:left;width:100%;contain:size;height:20px;margin:40px 0'></div></div>";
    let got = rects(html, &["m"]);
    assert_eq!(got[0], [(0.0, 0.0, 100.0, 100.0)]);
}

/// WPT css-break `float-017`: a full-height float in the second column
/// leaves the first column usable and the remaining lines skip its column.
#[test]
fn planned_lines_skip_a_column_filled_by_an_earlier_float() {
    use crate::renderer::display_list::PaintCmd;

    let positions = |prefix: &str, height: usize| {
        let html = format!("<!doctype html><body style=margin:0>
          <div style='width:320px;columns:4;gap:0;column-fill:auto;height:100px;line-height:20px;orphans:1;widows:1'>
          {prefix}<div style='float:right;contain:size;width:100%;height:{height}px'></div>
          <div style='display:flow-root;width:100%'>
          2<br>3<br><div style='float:right;break-inside:avoid;width:10px;height:200px'></div>
          4<br>5<br>6<br>7<br>8<br>9<br>10<br></div></div>");
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html_with_base(&html, "", 800.0, 600.0);
        let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 800.0, 600.0);
        let mut lines: Vec<_> = list.commands.iter().filter_map(|command| match command {
            PaintCmd::Text { text, x, y, .. } if text.parse::<u8>().is_ok() => Some((*x, *y)),
            _ => None,
        }).collect();
        let (x, y) = lines[0];
        for line in &mut lines {
            line.0 -= x;
            line.1 -= y;
        }
        lines
    };
    assert_eq!(positions("1<br>", 200), [
        (0.0, 0.0), (0.0, 20.0), (0.0, 40.0), (0.0, 60.0), (0.0, 80.0),
        (160.0, 0.0), (160.0, 20.0), (160.0, 40.0), (160.0, 60.0), (160.0, 80.0),
    ]);
    // A shorter deferred float leaves room for planned lines in its own
    // column. Those lines still use the existing float-aware reflow.
    assert_eq!(positions("1<br>X<br>Y<br>Z<br>", 60), [
        (0.0, 0.0), (80.0, 0.0), (80.0, 20.0), (80.0, 40.0), (80.0, 60.0),
        (80.0, 80.0), (80.0, 100.0), (80.0, 120.0), (80.0, 140.0), (80.0, 160.0),
    ]);
}
