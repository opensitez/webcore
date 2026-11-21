//! Floats in a column flow (CSS 2 §9.5.1, §9.5.2; css-break-3 §4): float
//! order and clearance across columns, and floats nested in a split block.
//! Expectations follow the WPT css-break `float-*`,
//! `float-in-self-collapsing-block-*` and
//! `tall-float-pushed-to-next-fragmentainer-*` references.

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

/// A float pushed to the next column while the flow stays: a later float
/// may not start above it (rule 5), so it follows it in that column rather
/// than taking the room left in the first one (WPT `float-000`).
#[test]
fn later_float_follows_a_float_pushed_to_the_next_column() {
    let html = "<div style='columns:2;column-fill:auto;gap:0;width:100px;height:150px'>\
        <div style='height:100px'></div>\
        <div style='float:left;break-inside:avoid;width:100%;height:100px'></div>\
        <div id=f style='float:left;width:100%;height:0'><div id=c style='height:40px;margin-top:-40px'></div></div>\
        </div>";
    let got = rects(html, &["c"]);
    assert_eq!(got[0], [(50.0, 60.0, 50.0, 40.0)]);
}

/// A float that clears a float split over two columns starts below its
/// last fragment, in the second column (WPT `float-001`).
#[test]
fn clearing_float_starts_below_the_last_fragment_of_a_split_float() {
    let html = "<div style='columns:2;column-fill:auto;gap:0;width:100px;height:100px'>\
        <div style='float:left;width:100%;height:200px'></div>\
        <div style='float:left;clear:left;width:100%;height:0'><div id=c style='height:40px;margin-top:-40px'></div></div>\
        </div>";
    assert_eq!(rects(html, &["c"])[0], [(50.0, 60.0, 50.0, 40.0)]);
}

/// A block that clears a float pushed to the next column clears it there;
/// with no block size it sits at that column's end (WPT `float-003`).
#[test]
fn clearing_block_clears_a_float_pushed_to_the_next_column() {
    let html = "<div style='columns:2;column-fill:auto;gap:0;width:100px;height:150px'>\
        <div style='height:100px'></div>\
        <div style='float:left;break-inside:avoid;width:100%;height:100px'></div>\
        <div style='clear:both;display:flow-root;height:0'><div id=c style='height:40px;margin-top:-40px'></div></div>\
        </div>";
    assert_eq!(rects(html, &["c"])[0], [(50.0, 60.0, 50.0, 40.0)]);
}

/// A float inside a block fragments too: one in a self-collapsing block
/// continues in the next column (WPT `float-in-self-collapsing-block-000`).
#[test]
fn float_in_a_self_collapsing_block_fragments() {
    let html = "<div style='columns:2;column-fill:auto;gap:0;width:100px;height:100px'>\
        <div style='height:50px'></div>\
        <div><div id=f style='float:left;width:100%;height:100px'></div></div>\
        <div id=c style='clear:both;height:50px'></div></div>";
    let got = rects(html, &["f", "c"]);
    assert_eq!(got[0], [(0.0, 50.0, 50.0, 50.0), (50.0, 0.0, 50.0, 50.0)]);
    // A later sibling clears the float's last fragment, in its column.
    assert_eq!(got[1], [(50.0, 50.0, 50.0, 50.0)]);
}

/// A `break-inside: avoid` float inside a block that holds only that float
/// moves to the next column; the block's empty space breaks at the column
/// end (WPT `tall-float-pushed-to-next-fragmentainer-003`).
#[test]
fn unbreakable_nested_float_moves_to_the_next_column() {
    let html = "<div style='columns:2;column-fill:auto;gap:0;width:100px;height:100px'>\
        <div style='height:50px'></div>\
        <div id=b style='height:100px'><div id=f style='float:left;break-inside:avoid;width:100%;height:100px'></div></div>\
        </div>";
    let got = rects(html, &["f", "b"]);
    assert_eq!(got[0], [(50.0, 0.0, 50.0, 100.0)]);
    assert_eq!(got[1], [(0.0, 50.0, 50.0, 50.0), (50.0, 0.0, 50.0, 50.0)]);
}

/// A flow root that continues into a column holding a float pushed there
/// avoids it: that fragment starts below the float (WPT `float-006`).
#[test]
fn flow_root_continues_below_a_float_pushed_to_a_later_column() {
    let html = "<div style='columns:4;column-gap:0;column-fill:auto;width:100px;height:100px'>\
        <div style='height:70px'></div>\
        <div style='float:left;break-inside:avoid;width:100%;height:50px'></div>\
        <div id=r style='display:flow-root;width:100%;height:280px'></div></div>";
    assert_eq!(rects(html, &["r"])[0], [(0.0, 70.0, 25.0, 30.0), (25.0, 50.0, 25.0, 50.0),
        (50.0, 0.0, 25.0, 100.0), (75.0, 0.0, 25.0, 100.0)]);
    // A float filling a column: the flow root skips it (WPT `float-005`).
    let full = html.replace("height:50px'></div>", "height:100px'></div>").replace("280px", "230px");
    assert_eq!(rects(&full, &["r"])[0], [(0.0, 70.0, 25.0, 30.0), (50.0, 0.0, 25.0, 100.0),
        (75.0, 0.0, 25.0, 100.0)]);
}

/// A float right after its flow root's cloned top border starts that
/// column's content: it stays there, overflowing, rather than leaving the
/// column empty (WPT `box-decoration-break-clone-013`).
#[test]
fn float_after_a_cloned_border_stays_in_its_column() {
    let html = "<div style='overflow:clip;columns:1;column-fill:auto;gap:0;width:100px;height:100px'>\
        <div style='display:flow-root;box-decoration-break:clone;border:20px solid green'>\
        <div id=f style='contain:size;float:left;width:100%;height:100px'></div></div></div>";
    assert_eq!(rects(html, &["f"])[0], [(20.0, 20.0, 60.0, 100.0)]);
}
