//! Break-induced growth of flex items, grid rows and table cells
//! (css-break-3 §4.4; css-grid-1 §12; css-flexbox-1 §12; css-tables-3
//! fragmentation). A break that pushes content down grows a box whose
//! size comes from its content, and the row it is in; a box whose size is
//! definite consumes the space each fragment covers and does not grow
//! (`layout::block` `Growth`, `place_row_lanes`). Numbers from Chrome 157
//! (`data/wcdoc/agent-tools/mcr7/c/grows2.html`) and the WPT css-break
//! `grid/`, `flexbox/` and `table/` references.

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

/// Two 50px columns, 100px tall.
const MULTICOL: &str = "width:100px;height:100px;columns:2;column-gap:0;column-fill:auto";

/// An item of `item_style` in a container of `container_style` holding
/// lines of 50, 100 and 100px: the second line does not fit below the
/// first and moves to the next column, pushing the content by 50px.
fn pushed(container_style: &str, item_style: &str) -> Vec<(f32, f32, f32, f32)> {
    let html = format!("<div style='{MULTICOL}'><div style='{container_style}'>\
        <div id=it style='line-height:0;{item_style}'>\
        <div style='display:inline-block;width:50px;height:50px'></div>\
        <div style='display:inline-block;width:50px;height:100px'></div>\
        <div style='display:inline-block;width:50px;height:100px'></div></div></div></div>");
    rects(&html, &["it"]).remove(0)
}

/// Total block size over the fragments.
fn total(fragments: &[(f32, f32, f32, f32)]) -> f32 {
    fragments.iter().map(|f| f.3).sum()
}

/// An auto row of an auto-height grid grows with the push: 300px.
#[test]
fn auto_grid_row_item_grows_with_pushed_content() {
    let got = pushed("display:grid", "");
    assert_eq!(total(&got), 300.0, "{got:?}");
    assert_eq!(got[0], (0.0, 0.0, 50.0, 100.0));
}

/// A definite `height` does not grow: 100 + 100, the last line overflows.
#[test]
fn item_with_definite_height_does_not_grow() {
    let got = pushed("display:grid", "height:200px");
    assert_eq!(total(&got), 200.0, "{got:?}");
    assert_eq!(&got[..2], &[(0.0, 0.0, 50.0, 100.0), (50.0, 0.0, 50.0, 100.0)]);
}

/// A fixed track does not grow (css-grid-1 §12; WPT
/// `grid-item-fragmentation-017`).
#[test]
fn item_in_a_fixed_track_does_not_grow() {
    let got = pushed("display:grid;grid-template-rows:200px", "");
    assert_eq!(total(&got), 200.0, "{got:?}");
    assert_eq!(&got[..2], &[(0.0, 0.0, 50.0, 100.0), (50.0, 0.0, 50.0, 100.0)]);
}

/// `minmax(0, 1fr)` in a definite-height grid does not grow (WPT
/// `grid-item-fragmentation-016`).
#[test]
fn item_in_a_minmax_zero_track_of_a_definite_grid_does_not_grow() {
    let got = pushed("display:grid;height:200px;grid-template-rows:minmax(0,1fr)", "");
    assert_eq!(total(&got), 200.0, "{got:?}");
}

/// An item stretched by a definite row flexbox does not grow.
#[test]
fn item_stretched_by_a_definite_row_flexbox_does_not_grow() {
    let got = pushed("display:flex;height:200px", "");
    assert_eq!(total(&got), 200.0, "{got:?}");
}

/// A flex item of definite height ends where its height is used up, and
/// the next item follows that end, not its pushed content (WPT
/// `flexbox/single-line-column-flex-fragmentation-011`).
#[test]
fn next_item_follows_a_definite_item_not_its_pushed_content() {
    let html = format!("<div style='{MULTICOL}'><div style='display:flex;flex-direction:column'>\
        <div id=a style='line-height:0;height:110px'>\
        <div style='display:inline-block;width:50px;height:80px'></div>\
        <div style='display:inline-block;width:50px;height:30px'></div></div>\
        <div id=b style='height:90px'></div></div></div>");
    let got = rects(&html, &["a", "b"]);
    assert_eq!(got[0], [(0.0, 0.0, 50.0, 100.0), (50.0, 0.0, 50.0, 10.0)]);
    assert_eq!(got[1], [(50.0, 10.0, 50.0, 90.0)]);
}

/// A row grows with the content a break pushes in one of its items, and
/// its stretched neighbour grows with it (WPT `grid-item-fragmentation-021`).
#[test]
fn stretched_neighbour_follows_the_grown_row() {
    let html = format!("<div style='{MULTICOL}'><div style='display:grid;grid-template-columns:25px 25px'>\
        <div id=a></div><div id=b style='line-height:0'>\
        <div style='display:inline-block;width:25px;height:80px'></div>\
        <div style='display:inline-block;width:25px;height:100px'></div></div></div></div>");
    let got = rects(&html, &["a", "b"]);
    assert_eq!(got[0], [(0.0, 0.0, 25.0, 100.0), (50.0, 0.0, 25.0, 100.0)]);
    assert_eq!(got[1], [(25.0, 0.0, 25.0, 100.0), (75.0, 0.0, 25.0, 100.0)]);
}

/// The next row starts after the tallest lane of the grown row (WPT
/// `grid-item-fragmentation-023`).
#[test]
fn next_row_follows_the_tallest_lane() {
    let html = format!("<div style='{MULTICOL}'><div style='display:grid;grid-template-columns:25px 25px;\
        grid-template-rows:auto 40px'>\
        <div id=a style='line-height:0'><div style='display:inline-block;width:25px;height:80px'></div>\
        <div style='display:inline-block;width:25px;height:50px'></div></div>\
        <div id=b style='line-height:0'><div style='display:inline-block;width:25px;height:60px'></div>\
        <div style='display:inline-block;width:25px;height:60px'></div></div>\
        <div id=c style='grid-column:1/span 2'></div></div></div>");
    let got = rects(&html, &["a", "b", "c"]);
    assert_eq!(got[0], [(0.0, 0.0, 25.0, 100.0), (50.0, 0.0, 25.0, 60.0)]);
    assert_eq!(got[1], [(25.0, 0.0, 25.0, 100.0), (75.0, 0.0, 25.0, 60.0)]);
    assert_eq!(got[2], [(50.0, 60.0, 50.0, 40.0)]);
}

/// A table cell stretched past its one line breaks with its row (WPT
/// `table/break-inside-cell-000`).
#[test]
fn short_cell_breaks_with_its_row() {
    let lines = "<br>".repeat(8);
    let html = format!("<div style='{MULTICOL};line-height:20px'><div style='height:40px'></div>\
        <div style='display:table;width:100%'>\
        <div id=a style='display:table-cell;vertical-align:top'><br></div>\
        <div id=b style='display:table-cell;vertical-align:top'>{lines}</div></div></div>");
    let got = rects(&html, &["a", "b"]);
    assert_eq!(got[0].len(), 2, "{got:?}");
    assert_eq!((got[0][0].1, got[0][0].3, got[0][1].1, got[0][1].3), (40.0, 60.0, 0.0, 100.0));
    assert_eq!((got[1][0].3, got[1][1].3), (60.0, 100.0));
}

/// Nothing grows when no break pushes content: lanes of empty items split
/// at the column end and the next row follows the row's first-layout end.
#[test]
fn rows_without_pushed_content_keep_their_placement() {
    let html = format!("<div style='{MULTICOL}'><div style='display:grid;grid-template-columns:25px 25px'>\
        <div id=a style='height:150px'></div><div id=b></div>\
        <div id=c style='grid-column:1/span 2;height:20px'></div></div></div>");
    let got = rects(&html, &["a", "b", "c"]);
    assert_eq!(got[0], [(0.0, 0.0, 25.0, 100.0), (50.0, 0.0, 25.0, 50.0)]);
    assert_eq!(got[1], [(25.0, 0.0, 25.0, 100.0), (75.0, 0.0, 25.0, 50.0)]);
    assert_eq!(got[2], [(50.0, 50.0, 50.0, 20.0)]);
}

/// An item whose content overflows its `max-height` in a multicol of auto
/// height (one unbounded column) keeps its box, and the page gains no
/// scrollable overflow from it (WPT css-break `grid/grid-item-overflow-001`).
#[test]
fn overflowing_item_in_an_unbounded_column_adds_no_overflow() {
    let html = "<div style='columns:2;column-fill:auto;width:200px'><div style='display:grid'>\
        <div id=it style='width:100px;max-height:50px'><div style='height:50px'></div>\
        <div id=red style='height:50px'></div></div></div>\
        <div id=after style='position:relative;width:100px;height:50px'></div></div>";
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base(&format!("<!doctype html><body style=margin:0>{html}"), "", 800.0, 600.0);
    let rect = |id: &str| doc.get_client_rects(doc.get_element_by_id(id).unwrap()).iter()
        .map(|b| (b.x, b.y, b.w, b.h)).collect::<Vec<_>>();
    assert_eq!((rect("it"), rect("red"), rect("after")),
        (vec![(0.0, 0.0, 100.0, 50.0)], vec![(0.0, 50.0, 100.0, 50.0)], vec![(0.0, 50.0, 100.0, 50.0)]));
    fn dump(node: &crate::types::WebCore, depth: usize, out: &mut String) {
        if !node.is_text_node() {
            let l = &node.layout;
            out.push_str(&format!("{}{} {:?} sh={} sw={} frags={:?}\n", " ".repeat(depth), node.tag, l.border_rect,
                l.scroll_height, l.scroll_width, l.box_fragments));
        }
        for child in node.effective_children() { dump(child, depth + 1, out); }
    }
    let mut tree = String::new();
    dump(&doc.root, 0, &mut tree);
    assert!(doc.cached_scroll_height() <= 600.0, "scroll height {}\n{tree}", doc.cached_scroll_height());
}

/// The lines of a multi-line column flexbox are independent sequences: an
/// item grown in one line does not push the other line's items (WPT
/// css-break `flexbox/multi-line-column-flex-fragmentation-015`).
#[test]
fn column_flex_lines_grow_independently() {
    let html = format!("<div style='{MULTICOL}'><div style='display:flex;flex-direction:column;flex-wrap:wrap;height:200px'>\
        <div id=a style='width:25px'><div style='contain:size;height:80px'></div><div style='contain:size;height:30px'></div></div>\
        <div id=b style='width:25px;height:20px'></div>\
        <div id=c style='width:25px'><div style='contain:size;height:50px'></div><div style='contain:size;height:60px'></div></div>\
        <div id=d style='width:25px;height:20px'></div></div></div>");
    let got = rects(&html, &["a", "b", "c", "d"]);
    // `a` (line 1, 110px) and `c` are too tall for one line with `b`:
    // lines are a, b | c, d.
    assert_eq!(got[1], [(50.0, 30.0, 25.0, 20.0)], "{got:?}");
    assert_eq!(got[3], [(75.0, 60.0, 25.0, 20.0)], "{got:?}");
}

/// An item of definite height whose own box ends before a break is not
/// broken: only its overflowing content runs on, in empty fragments of the
/// item (WPT css-break `flexbox/multi-line-row-flex-fragmentation-093`).
#[test]
fn definite_item_ending_before_the_break_keeps_its_size_in_one_column() {
    let html = format!("<div style='{MULTICOL}'><div style='display:flex'>\
        <div id=a style='width:25px;height:50px'><div style='height:150px'></div></div></div></div>");
    let got = rects(&html, &["a"]).remove(0);
    assert_eq!(got[0], (0.0, 0.0, 25.0, 50.0));
    assert!(got[1..].iter().all(|f| f.3 == 0.0), "{got:?}");
}

/// An item whose margin fills the rest of the column starts in the next
/// one, its margin truncated; space from alignment would stay (WPT
/// css-break `flexbox/multi-line-row-flex-fragmentation-043`,
/// `grid/grid-item-fragmentation-024`).
#[test]
fn margin_led_item_moves_to_the_next_column() {
    let html = format!("<div style='{MULTICOL}'><div style='display:flex;align-items:start'>\
        <div id=a style='width:25px;margin-top:100px;height:50px'></div>\
        <div style='width:25px;height:150px'></div></div></div>");
    let got = rects(&html, &["a"]).remove(0);
    assert_eq!((got.last().copied(), total(&got)), (Some((50.0, 0.0, 25.0, 50.0)), 50.0), "{got:?}");
}

/// A line of a column flexbox whose items all keep their definite size
/// and overflow it runs each item's content in a lane of its own, so the
/// line itself holds no box; its content is still laid out and fragmented
/// (WPT css-break `flexbox/multi-line-column-flex-fragmentation-002`).
#[test]
fn line_of_only_overflowing_items_keeps_its_content() {
    let html = format!("<div style='{MULTICOL}'><div style='display:flex;flex-direction:column;flex-wrap:wrap;\
        height:200px;width:50px'>\
        <div style='height:100px;width:25px'><div style='height:100px'></div><div id=a style='height:50px'></div></div>\
        <div style='height:100px;width:25px'><div id=b style='height:50px'></div></div>\
        <div style='height:100px;width:25px'><div style='height:100px'></div><div id=c style='height:50px'></div></div>\
        <div style='height:100px;width:25px'><div id=d style='height:50px'></div></div></div></div>");
    let got = rects(&html, &["a", "b", "c", "d"]);
    assert_eq!(got, [vec![(50.0, 0.0, 25.0, 50.0)], vec![(50.0, 0.0, 25.0, 50.0)],
        vec![(75.0, 0.0, 25.0, 50.0)], vec![(75.0, 0.0, 25.0, 50.0)]]);
}

