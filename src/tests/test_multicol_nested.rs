//! Nested multicol fragmentation (css-multicol-1 §8; css-break-3 §4) and
//! the column height left after a spanner (css-multicol-1 §7.1). Layout
//! expectations follow the WPT css-multicol `multicol-breaking-*`,
//! `spanner-fragmentation-*` and `multicol-span-all-children-height-*`
//! references.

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

/// An inner multicol taller than the outer column is cut into rows at the
/// outer column ends: full rows fill, the last one is balanced (WPT
/// `multicol-breaking-002`, block content).
#[test]
fn nested_multicol_rows_follow_the_outer_columns() {
    let html = "<div style='columns:2;column-fill:auto;height:100px;width:200px;gap:0'>\
        <div id=inner style='columns:2;gap:0'><div id=a style='height:300px'></div></div></div>";
    let got = rects(html, &["a", "inner"]);
    assert_eq!(got[0], [(0.0, 0.0, 50.0, 100.0), (50.0, 0.0, 50.0, 100.0),
        (100.0, 0.0, 50.0, 50.0), (150.0, 0.0, 50.0, 50.0)]);
    assert_eq!(got[1], [(0.0, 0.0, 100.0, 100.0), (100.0, 0.0, 100.0, 50.0)]);
    // With `column-fill: auto` inside, the last row fills too.
    let auto = html.replace("columns:2;gap:0'>", "columns:2;gap:0;column-fill:auto'>");
    assert_eq!(rects(&auto, &["a"])[0], [(0.0, 0.0, 50.0, 100.0), (50.0, 0.0, 50.0, 100.0),
        (100.0, 0.0, 50.0, 100.0)]);
}

/// A nested multicol that starts lower in the outer column gets a shorter
/// first row (what is left of that column).
#[test]
fn nested_multicol_first_row_is_what_is_left_of_the_outer_column() {
    let html = "<div style='columns:2;column-fill:auto;height:100px;width:200px;gap:0'>\
        <div style='height:40px'></div>\
        <div style='columns:2;gap:0;column-fill:auto'><div id=a style='height:200px'></div></div></div>";
    assert_eq!(rects(html, &["a"])[0], [(0.0, 40.0, 50.0, 60.0), (50.0, 40.0, 50.0, 60.0),
        (100.0, 0.0, 50.0, 80.0)]);
}

/// Inline-only content of a nested multicol takes the same rows: lines fill
/// the first row's columns and continue in the next outer column (WPT
/// `multicol-breaking-001`).
#[test]
fn nested_inline_multicol_lines_continue_in_the_next_outer_column() {
    let lines: String = (0..9).map(|i| format!("<span id=l{i}>x</span><br>")).collect();
    let html = format!("<div style='columns:2;column-fill:auto;height:60px;width:200px;gap:0'>\
        <div style='columns:2;gap:0;column-fill:auto;font:20px/20px monospace'>{lines}</div></div>");
    let got = rects(&html, &["l0", "l3", "l6"]);
    let at = |rect: &Vec<(f32, f32, f32, f32)>| (rect[0].0, rect[0].1);
    let (x, y) = at(&got[0]);
    // Three lines per 60px column: line 3 heads the second inner column,
    // line 6 the first inner column of the second outer column.
    assert_eq!(at(&got[1]), (x + 50.0, y));
    assert_eq!(at(&got[2]), (x + 100.0, y));
}

/// Column boxes after a spanner get only what is left of the container's
/// height; the rest of the flow makes overflow columns of that height (WPT
/// `multicol-span-all-children-height-002`).
#[test]
fn columns_after_a_spanner_get_the_remaining_height() {
    let html = "<div style='columns:2;width:400px;height:200px;gap:0'>\
        <div style='height:100%'></div><div style='column-span:all;height:25%'></div>\
        <div id=b style='height:100%'></div></div>";
    assert_eq!(rects(html, &["b"])[0], [(0.0, 150.0, 200.0, 50.0), (200.0, 150.0, 200.0, 50.0),
        (400.0, 150.0, 200.0, 50.0), (600.0, 150.0, 200.0, 50.0)]);
}

/// A spanner inside edge-free block wrappers still spans: the wrappers are
/// split around it (css-multicol-1 §6.1; WPT
/// `spanner-in-child-after-parallel-flow-*`, `multicol-span-all-007`).
#[test]
fn spanner_inside_a_wrapper_splits_the_column_flow() {
    let html = "<div style='columns:2;width:100px;gap:0'><div id=a style='height:180px'></div>\
        <div id=w><div><div id=s style='column-span:all;height:10px'></div></div></div>\
        <div id=b style='height:40px'></div></div>";
    let got = rects(html, &["a", "s", "b"]);
    assert_eq!(got[0], [(0.0, 0.0, 50.0, 90.0), (50.0, 0.0, 50.0, 90.0)]);
    assert_eq!(got[1], [(0.0, 90.0, 100.0, 10.0)]);
    assert_eq!(got[2], [(0.0, 100.0, 50.0, 20.0), (50.0, 100.0, 50.0, 20.0)]);
    // A transformed wrapper makes a containing block: no spanner there.
    let transformed = html.replace("<div id=w>", "<div id=w style='transform:scale(1)'>");
    assert_eq!(rects(&transformed, &["s"])[0][0].2, 50.0);
}

/// css-multicol-1 §6 with css-sizing-3: a spanner spans every column, so a
/// `min-content`/`max-content` multicol container is as wide as the larger
/// of its columns (measured without the spanner) and the spanner (WPT
/// `multicol-width-004`; Chrome 155 for max-content).
#[test]
fn multicol_intrinsic_width_takes_spanners_whole() {
    let case = |id: usize, sizing: &str, columns: &str, spanner: &str| format!("<article id=a{id} style='width:{sizing};\
        column-gap:10px;{columns}'><div style='width:100px'>x</div><div style='column-span:all;{spanner}'>s</div>\
        <div style='width:100px'>y</div></article>");
    for sizing in ["min-content", "max-content"] {
        let html = [case(0, sizing, "column-width:80px", "width:50px"),
            case(1, sizing, "column-width:80px", "width:150px"),
            case(2, sizing, "column-count:2", ""), case(3, sizing, "column-count:2", "width:250px")].join("");
        let widths: Vec<f32> = rects(&html, &["a0", "a1", "a2", "a3"]).iter().map(|r| r[0].2).collect();
        // Chrome 155. Max-content keeps the wider content column (100px over
        // `column-width: 80px`); WPT `multicol-width-005` expects 80px there.
        // css-multicol-1 §3.4 leaves the intrinsic size undefined and the
        // current css-sizing-3 draft has no text; the withdrawn 2016 WD text
        // gives 80px here (see the tracker's multicol row). Chrome is kept.
        let expected = if sizing == "min-content" { [80.0, 150.0, 210.0, 250.0] } else { [100.0, 150.0, 210.0, 250.0] };
        assert_eq!(widths, expected, "{sizing}");
    }
}

/// A zero column width counts as 1px (Chrome; WPT
/// `zero-column-width-layout`): a 50px container holds fifty 1px columns, so
/// 5000px of content at a 100px column height ends inside it.
#[test]
fn zero_column_width_makes_one_pixel_columns() {
    for columns in ["column-width:0", "columns:0"] {
        let html = format!("<div style='width:50px;height:100px;{columns};column-gap:0'>\
            <div id=c style='height:5000px'></div></div>");
        let got = &rects(&html, &["c"])[0];
        assert_eq!(got.len(), 50, "{columns}: {got:?}");
        assert_eq!((got[0].2, got[49].0), (1.0, 49.0), "{columns}");
    }
}

/// A `content-visibility: hidden` box is monolithic (css-contain-2 §4.1):
/// in a zero-height multicol it stays whole in the first column, 100px
/// tall from its borders, instead of being clamped to the column height
/// (WPT css-contain `content-visibility-003`). `contain: strict` alike.
#[test]
fn hidden_content_visibility_box_stays_whole_in_a_zero_height_multicol() {
    for hide in ["content-visibility:hidden", "contain:strict"] {
        let html = format!("<div style='columns:2;height:0;width:200px;column-gap:0'>\
            <div id=c style='border-top:50px solid green;border-bottom:50px solid green;{hide}'>Text</div></div>");
        assert_eq!(rects(&html, &["c"])[0], vec![(0.0, 0.0, 100.0, 100.0)], "{hide}");
    }
}

/// Spanners below see-through wrappers leave the column content and add
/// their own width whole (WPT `intrinsic-size-003`): a fit-content
/// three-column box whose only content is a 100px spanner two wrappers down
/// is 100px wide, not three 100px columns.
#[test]
fn multicol_intrinsic_width_takes_nested_spanners_whole() {
    for sizing in ["fit-content", "max-content", "min-content"] {
        let html = format!("<div style='width:300px'><div id=m style='width:{sizing};columns:3'><div><div>\
            <div style='column-span:all'><div style='width:100px;height:10px'></div></div></div></div></div></div>");
        assert_eq!(rects(&html, &["m"])[0][0].2, 100.0, "{sizing}");
    }
}

/// `column-span: all` below a formatting-context root does not span, and the
/// box is ordinary column content that fragments (WPT `intrinsic-size-004`):
/// 400px of it balances into four 100px columns.
#[test]
fn non_spanning_column_span_box_fragments_like_column_content() {
    let html = "<div style='width:100px;columns:4;column-gap:0'><div style='display:flow-root'>\
        <div id=s style='column-span:all'><div style='width:25px;height:400px'></div></div></div></div>";
    let got = &rects(html, &["s"])[0];
    assert_eq!(got.len(), 4, "{got:?}");
    assert_eq!((got[3].0, got[3].3), (75.0, 100.0), "{got:?}");
}

/// A zero-height fragmentainer still takes 1px of content (css-break-3 §4.4
/// progress; WPT `multicol-zero-height-001`): a 10px block or float in a
/// zero-height ten-column container is ten 1px slices.
#[test]
fn zero_height_columns_take_one_pixel_slices() {
    for float in ["", "float:left;width:100%"] {
        let html = format!("<div style='height:0;width:200px;column-count:10;column-gap:0;orphans:1;widows:1'>\
            <div id=c style='height:10px;{float}'></div></div>");
        let got = &rects(&html, &["c"])[0];
        assert_eq!(got.len(), 10, "{float}: {got:?}");
        assert_eq!(got[9], (180.0, 0.0, 20.0, 1.0), "{float}");
    }
}

/// A `width: fit-content` box whose `height: 100%` is definite hands that
/// height to its children while they are measured: a `height: 100%` child
/// with `aspect-ratio: 1` contributes its transferred width (WPT
/// `intrinsic-size-005`; the same holds for a plain block).
#[test]
fn fit_content_box_resolves_percentage_heights_of_measured_children() {
    let multicol = "<div style='width:100px;height:100px'>\
        <div id=m style='width:fit-content;columns:4;column-gap:0;height:100%'>\
        <div style='column-span:all;height:100%;aspect-ratio:1/1'></div></div></div>";
    assert_eq!(rects(multicol, &["m"])[0], [(0.0, 0.0, 100.0, 100.0)]);
    let plain = "<div style='width:300px;height:80px'>\
        <div id=b style='width:fit-content;height:100%'>\
        <div style='height:50%;aspect-ratio:2/1'></div></div></div>";
    assert_eq!(rects(plain, &["b"])[0], [(0.0, 0.0, 80.0, 80.0)]);
}

/// Balancing honours `break-after`/`break-before: avoid` when a taller
/// column can keep the siblings together (css-break-3 §4.4; WPT
/// `balance-break-avoidance-001`).
#[test]
fn balancing_keeps_siblings_together_across_avoided_breaks() {
    let html = "<div id=m style='columns:4;width:100px'>\
        <div style='break-inside:avoid;break-after:avoid;height:50px'></div>\
        <div style='break-inside:avoid;height:50px'></div></div>";
    assert_eq!(rects(html, &["m"])[0], [(0.0, 0.0, 100.0, 100.0)]);
    // Without the avoid, the two take a column each.
    let free = html.replace("break-after:avoid;", "");
    assert_eq!(rects(&free, &["m"])[0], [(0.0, 0.0, 100.0, 50.0)]);
}

/// Rows of a nested multicol that the outer columns cut end with the
/// container's content box in their fragment: a 250px container cut into
/// 100px rows has a 50px last row, and its rules stop there (WPT
/// `broken-column-rule-1`).
#[test]
fn nested_multicol_last_row_ends_with_the_container_fragment() {
    let doc = super::harness::parse_and_layout("<!doctype html><body style=margin:0>\
        <div style='height:100px;column-fill:auto;width:550px;columns:4;column-gap:50px'>\
        <div id=inner style='columns:2;column-rule:2px solid blue;height:250px'>\
        <div style='height:500px'></div></div></div>", 800.0);
    let inner = super::test_grid::find_by_id(&doc.root, "inner").unwrap();
    let rows = &inner.layout.multicol.as_deref().unwrap().rows;
    let heights: Vec<f32> = rows.iter().map(|row| row.first_column.h).collect();
    assert_eq!(heights, [100.0, 100.0, 50.0]);
}

/// An unsplittable box too tall for the short first row of a nested
/// multicol skips that row's remaining columns and starts the next row, in
/// the next outer column (Chrome 154; WPT `multicol-nested-013`).
#[test]
fn nested_monolithic_box_skips_the_short_first_row() {
    let html = "<div style='columns:2;column-fill:auto;column-gap:0;width:100px;height:100px'>\
        <div style='height:50px'></div>\
        <div style='columns:2;column-fill:auto;column-gap:0'>\
        <div id=a style='width:200%;height:50px'></div>\
        <div id=b style='width:200%;height:100px;break-inside:avoid'></div></div></div>";
    let got = rects(html, &["a", "b"]);
    assert_eq!(got[0], [(0.0, 50.0, 50.0, 50.0)]);
    assert_eq!(got[1], [(50.0, 0.0, 50.0, 100.0)]);
}

/// A box that its one unbreakable line fills keeps its whole border box
/// in a zero-height column instead of being cut to the column (WPT
/// `multicol-zero-height-002`).
#[test]
fn box_filled_by_an_unbreakable_line_overflows_a_zero_height_column() {
    let html = "<div style='column-width:100px;width:300px;height:0'>\
        <div id=c style='font:100px/1 monospace;width:100px;height:100px'>X</div></div>";
    assert_eq!(rects(html, &["c"])[0], [(0.0, 0.0, 100.0, 100.0)]);
}

/// Sibling spanners' margins collapse, but not across the boundary of a
/// wrapper holding one of them (Chrome 154: tops 30, 60, 110, 160; WPT
/// `multicol-span-all-margin-nested-001`).
#[test]
fn spanner_margins_collapse_only_between_siblings() {
    let html = "<div style='columns:2;width:200px'><div style='height:20px'></div>\
        <div id=a style='column-span:all;margin:20px 0;height:10px'></div>\
        <div id=b style='column-span:all;margin:20px 0;height:10px'></div>\
        <div><div id=c style='column-span:all;margin:20px 0;height:10px'></div></div>\
        <div id=d style='column-span:all;margin:20px 0;height:10px'></div>\
        <div style='height:20px'></div></div>";
    let tops: Vec<f32> = rects(html, &["a", "b", "c", "d"]).iter().map(|r| r[0].1).collect();
    assert_eq!(tops, [30.0, 60.0, 110.0, 160.0]);
}

/// A spanner wrapper with a fixed height is seen through like an auto one.
/// Its fragments before each spanner take their content's extent (at most
/// what is left of the height), and the rest follows its last spanner as
/// empty space that breaks anywhere (Chrome 154 geometry; WPT
/// `non-adjacent-spanners-000`, `multicol-span-all-018`).
#[test]
fn sized_spanner_wrapper_hands_its_height_out_across_spanners() {
    // Only a spanner inside: the 80px follow it in two 40px columns.
    let html = "<div id=m style='columns:2;column-fill:auto;column-gap:0;width:100px'>\
        <div id=w style='height:80px'><div id=s1 style='column-span:all;height:10px;margin-bottom:20px'></div></div>\
        <div id=s2 style='column-span:all;height:10px;margin-top:20px'></div></div>";
    let got = rects(html, &["m", "w", "s1", "s2"]);
    assert_eq!(got[0], [(0.0, 0.0, 100.0, 100.0)]);
    assert_eq!(got[1], [(0.0, 30.0, 50.0, 40.0), (50.0, 30.0, 50.0, 40.0)]);
    assert_eq!(got[3], [(0.0, 90.0, 100.0, 10.0)]);
    // 20px before the spanner, 180px left after it around a 20px block.
    let html = "<div id=m style='columns:2;gap:0;width:100px'><div id=w style='height:200px'>\
        <div id=a style='height:20px'></div><div id=s style='column-span:all;height:10px'></div>\
        <div id=b style='height:20px'></div></div><div id=c style='height:20px'></div></div>";
    let got = rects(html, &["m", "w", "s", "b", "c"]);
    assert_eq!(got[0], [(0.0, 0.0, 100.0, 120.0)]);
    assert_eq!(got[1], [(0.0, 0.0, 50.0, 10.0), (50.0, 0.0, 50.0, 10.0),
        (0.0, 20.0, 50.0, 100.0), (50.0, 20.0, 50.0, 80.0)]);
    assert_eq!(got[2], [(0.0, 10.0, 100.0, 10.0)]);
    assert_eq!(got[3], [(0.0, 20.0, 50.0, 20.0)]);
    assert_eq!(got[4], [(50.0, 100.0, 50.0, 20.0)]);
    // Content taller than the wrapper overflows its fragments.
    let html = "<div id=m style='columns:2;gap:0;width:100px'><div id=w style='height:10px'>\
        <div style='break-inside:avoid;height:60px'></div><div style='break-inside:avoid;height:20px'></div>\
        <div style='break-inside:avoid;height:60px'></div>\
        <div id=s style='column-span:all;height:10px'></div></div>\
        <div id=e style='height:20px'></div></div>";
    let got = rects(html, &["m", "w", "s", "e"]);
    assert_eq!(got[0], [(0.0, 0.0, 100.0, 100.0)]);
    assert_eq!(got[1][0], (0.0, 0.0, 50.0, 10.0));
    assert_eq!(got[2], [(0.0, 80.0, 100.0, 10.0)]);
    assert_eq!(got[3], [(0.0, 90.0, 50.0, 10.0), (50.0, 90.0, 50.0, 10.0)]);
}

/// An empty spanner of a nested multicol whose rows the outer columns cut
/// breaks at the outer column end and continues in the next one (WPT
/// `spanner-fragmentation-000`).
#[test]
fn nested_empty_spanner_breaks_at_the_outer_column_end() {
    let html = "<div style='columns:2;width:100px;height:100px;column-fill:auto;column-gap:0'>\
        <div style='columns:2;column-gap:0'><div id=a style='height:40px'></div>\
        <div id=s1 style='column-span:all;height:60px'></div>\
        <div id=s2 style='column-span:all;height:60px'></div>\
        <div id=s3 style='column-span:all;height:60px'></div></div></div>";
    let got = rects(html, &["s1", "s2", "s3"]);
    assert_eq!(got[0], [(0.0, 20.0, 50.0, 60.0)]);
    assert_eq!(got[1], [(0.0, 80.0, 50.0, 20.0), (50.0, 0.0, 50.0, 40.0)]);
    assert_eq!(got[2], [(50.0, 40.0, 50.0, 60.0)]);
}

/// A scroll container is monolithic: it keeps its whole height in one
/// column and overflows it (WPT `overflow-unsplittable-001`…`-003`).
#[test]
fn scroll_container_overflows_its_column_whole() {
    for overflow in ["auto", "hidden"] {
        let html = format!("<div style='columns:2;column-gap:0;width:200px;height:50px'>\
            <div id=s style='overflow:{overflow};width:100px'><div style='height:100px'></div></div></div>");
        assert_eq!(rects(&html, &["s"])[0], [(0.0, 0.0, 100.0, 100.0)], "{overflow}");
    }
}

/// A spanner wrapper's block-axis padding is empty space in the column
/// flow before and after its children (WPT `multicol-span-all-013`: the
/// padding fills the second column above the spanner).
#[test]
fn spanner_wrapper_padding_takes_column_flow_space() {
    let html = "<div id=m style='columns:2;column-gap:0;width:100px'>\
        <div id=a style='height:40px'></div>\
        <div id=w style='padding-top:20px'><div id=s style='column-span:all;height:70px'></div></div></div>";
    let got = rects(html, &["m", "a", "w", "s"]);
    assert_eq!(got[0], [(0.0, 0.0, 100.0, 100.0)]);
    assert_eq!(got[1], [(0.0, 0.0, 50.0, 30.0), (50.0, 0.0, 50.0, 10.0)]);
    assert_eq!(got[2], [(50.0, 10.0, 50.0, 20.0)]);
    assert_eq!(got[3], [(0.0, 30.0, 100.0, 70.0)]);
}

/// `continue: discard` on a multicol container discards its overflow
/// columns (css-overflow-4 §5.4.1): the lines past `column-count` columns
/// are dropped, a `max-lines` count does not reach into the column boxes,
/// and the last kept line takes the block ellipsis (WPT
/// `discard-multicol-001`, `-002`, `-004`).
#[test]
fn continue_discard_drops_the_overflow_columns_of_an_inline_multicol() {
    let lines: String = (0..7).map(|i| format!("<span id=l{i}>x</span><br>")).collect();
    for extra in ["", "max-lines:5;", "block-ellipsis:auto;"] {
        let html = format!("<div id=m style='columns:3;column-gap:0;width:300px;height:40px;\
            font:20px/20px monospace;continue:discard;{extra}'>{lines}</div><div id=after></div>");
        let got = rects(&html, &["m", "l0", "l2", "l5", "l6", "after"]);
        assert_eq!(got[0], [(0.0, 0.0, 300.0, 40.0)], "{extra}");
        // The spans' rects follow the font's ascent and descent; compare
        // their positions to the first one's.
        let (x0, y0) = (got[1][0].0, got[1][0].1);
        assert_eq!((x0, got[1][0].2), (0.0, 12.0), "{extra}");
        assert_eq!((got[2][0].0, got[2][0].1), (x0 + 100.0, y0), "{extra}");
        assert_eq!((got[3][0].0, got[3][0].1), (x0 + 200.0, y0 + 20.0), "{extra}");
        // Line 7 would start an overflow column: no fragment, nothing painted.
        assert!(got[4].is_empty() || got[4][0].3 == 0.0, "{extra}: {:?}", got[4]);
        assert_eq!(got[5][0].1, 40.0, "{extra}");
        let mut r = crate::Renderer::new();
        let doc = r.load_html_with_base(&format!("<!doctype html><body style=margin:0>{html}"), "", 800.0, 600.0);
        let m = doc.get_element_by_id("m").unwrap();
        let node = doc.get_node(m).unwrap();
        assert_eq!(node.layout.line_cache.len(), 6, "{extra}");
        assert!(node.layout.line_cache.last().unwrap().has_clamped_continuation, "{extra}");
    }
}

/// With block children, the box that would start an overflow column and
/// everything after it, spanners included, is discarded, and the container
/// ends with its last column (WPT `discard-multicol-003`).
#[test]
fn continue_discard_hides_the_boxes_after_the_last_column() {
    let html = "<div id=m style='columns:3;column-gap:0;width:300px;continue:discard'>\
        <p id=a style='margin:0;break-after:column;height:20px'></p>\
        <p id=b style='margin:0;break-after:column;height:20px'></p>\
        <p id=c style='margin:0;break-after:column;height:20px'></p>\
        <p id=d style='margin:0;break-after:column;height:20px'></p>\
        <div id=s style='column-span:all;height:30px'></div>\
        <p id=e style='margin:0;height:20px'></p></div><div id=after></div>";
    let got = rects(html, &["m", "a", "b", "c", "after"]);
    assert_eq!(got[0], [(0.0, 0.0, 300.0, 20.0)]);
    assert_eq!(got[1], [(0.0, 0.0, 100.0, 20.0)]);
    assert_eq!(got[2], [(100.0, 0.0, 100.0, 20.0)]);
    assert_eq!(got[3], [(200.0, 0.0, 100.0, 20.0)]);
    assert_eq!(got[4][0].1, 20.0);
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base(&format!("<!doctype html><body style=margin:0>{html}"), "", 800.0, 600.0);
    for id in ["d", "s", "e"] {
        let node = doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap();
        assert!(node.layout.clamp_hidden, "{id} is discarded");
    }
    for id in ["a", "b", "c"] {
        let node = doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap();
        assert!(!node.layout.clamp_hidden, "{id} stays");
    }
}

/// Descendants overflowing a split child's sized box continue past it in
/// later columns as a parallel flow: the child gets zero-height fragments
/// there, the next sibling follows the child's own end, and balancing
/// gives the overflow its columns (Chrome 154; WPT
/// `multicol-span-all-children-height-013`).
#[test]
fn overflowing_split_child_flows_in_parallel_with_its_next_sibling() {
    let html = "<div id=m style='columns:4;column-gap:0;width:100px'>\
        <div id=a style='height:20px'><div id=a1 style='height:40px'></div>\
        <div id=a2 style='height:160px'></div></div>\
        <div id=b style='height:20px'></div>\
        <div id=s style='column-span:all;height:50px'></div></div>";
    let got = rects(html, &["m", "a", "a1", "a2", "b", "s"]);
    assert_eq!(got[0], [(0.0, 0.0, 100.0, 100.0)]);
    assert_eq!(got[1], [(0.0, 0.0, 25.0, 20.0), (25.0, 0.0, 25.0, 0.0), (50.0, 0.0, 25.0, 0.0),
        (75.0, 0.0, 25.0, 0.0)]);
    assert_eq!(got[2], [(0.0, 0.0, 25.0, 40.0)]);
    assert_eq!(got[3], [(0.0, 40.0, 25.0, 10.0), (25.0, 0.0, 25.0, 50.0), (50.0, 0.0, 25.0, 50.0),
        (75.0, 0.0, 25.0, 50.0)]);
    assert_eq!(got[4], [(0.0, 20.0, 25.0, 20.0)]);
    assert_eq!(got[5], [(0.0, 50.0, 100.0, 50.0)]);
}

/// A zero-height wrapper's overflowing children fill the columns before a
/// spanner that follows the wrapper (WPT
/// `spanner-in-child-after-parallel-flow-004`).
#[test]
fn spanner_after_a_parallel_flow_follows_all_its_columns() {
    let html = "<div id=m style='columns:2;column-gap:0;width:100px;orphans:1;widows:1'>\
        <div id=w style='height:0'><div id=a style='height:90px'></div>\
        <div id=b style='break-before:column;height:90px'></div></div>\
        <span><div id=s style='column-span:all;height:10px'></div></span></div>";
    let got = rects(html, &["m", "a", "b", "s"]);
    assert_eq!(got[0], [(0.0, 0.0, 100.0, 100.0)]);
    assert_eq!(got[1], [(0.0, 0.0, 50.0, 90.0)]);
    assert_eq!(got[2], [(50.0, 0.0, 50.0, 90.0)]);
    assert_eq!(got[3], [(0.0, 90.0, 100.0, 10.0)]);
}

/// A float taller than the balanced column splits across the columns and
/// its height, not the flow's, bounds the balancing: a 180px float before
/// a spanner in a wrapper balances two columns to 90px (WPT
/// `spanner-in-child-after-parallel-flow-001`).
#[test]
fn split_float_bounds_the_balanced_column_height() {
    let html = "<div id=m style='columns:2;column-gap:0;width:100px;orphans:1;widows:1'>\
        <div id=f style='float:left;width:50px;height:180px'></div>\
        <div><div id=s style='column-span:all;height:10px'></div></div></div>";
    let got = rects(html, &["m", "f", "s"]);
    assert_eq!(got[0], [(0.0, 0.0, 100.0, 100.0)]);
    assert_eq!(got[1], [(0.0, 0.0, 50.0, 90.0), (50.0, 0.0, 50.0, 90.0)]);
    assert_eq!(got[2], [(0.0, 90.0, 100.0, 10.0)]);
}

/// An inline box holding only a spanner is seen through like a block
/// wrapper: the spanner spans after the split float's columns (WPT
/// `spanner-in-child-after-parallel-flow-003`).
#[test]
fn spanner_inside_an_inline_box_spans() {
    let html = "<div id=m style='columns:2;column-gap:0;width:100px;orphans:1;widows:1'>\
        <div id=f style='float:left;width:50px;height:180px'></div>\
        <span> <div id=s style='column-span:all;height:10px'></div> </span></div>";
    let got = rects(html, &["m", "f", "s"]);
    assert_eq!(got[0], [(0.0, 0.0, 100.0, 100.0)]);
    assert_eq!(got[1], [(0.0, 0.0, 50.0, 90.0), (50.0, 0.0, 50.0, 90.0)]);
    assert_eq!(got[2], [(0.0, 90.0, 100.0, 10.0)]);
}

/// A sized wrapper's children after its last spanner that overflow what is
/// left of its height run on in parallel: the wrapper's own space follows
/// the spanner and its sibling follows that space (Chrome 154; WPT
/// `parallel-flow-after-spanner-002`).
#[test]
fn overflow_after_a_wrappers_last_spanner_flows_in_parallel() {
    let html = "<div id=m style='columns:2;column-fill:auto;column-gap:0;width:100px;height:100px'>\
        <div id=w style='height:10px'><div id=s style='column-span:all;height:50px'></div>\
        <div id=e1 style='height:50px'></div><div id=g style='height:50px'></div>\
        <div id=e2 style='height:200px'></div></div>\
        <div id=b style='margin-top:-10px;height:50px'></div></div>";
    let got = rects(html, &["m", "s", "e1", "g", "e2", "b"]);
    assert_eq!(got[0], [(0.0, 0.0, 100.0, 100.0)]);
    assert_eq!(got[1], [(0.0, 0.0, 100.0, 50.0)]);
    assert_eq!(got[2], [(0.0, 50.0, 50.0, 50.0)]);
    assert_eq!(got[3], [(50.0, 50.0, 50.0, 50.0)]);
    assert_eq!(got[4], [(100.0, 50.0, 50.0, 50.0), (150.0, 50.0, 50.0, 50.0), (200.0, 50.0, 50.0, 50.0),
        (250.0, 50.0, 50.0, 50.0)]);
    assert_eq!(got[5], [(0.0, 50.0, 50.0, 50.0)]);
}

/// A spanner's negative top margin pulls it over the row before it, and the
/// flow resumes at its margin-box end (Chrome 154; WPT
/// `multicol-span-all-children-height-009`).
#[test]
fn spanner_negative_margin_pulls_the_following_row_up() {
    let html = "<div id=m style='columns:2;column-gap:0;width:100px'>\
        <div id=a style='height:200px'></div>\
        <div id=s style='column-span:all;margin-top:-100px;height:50px'></div>\
        <div id=b style='height:100px'></div></div>";
    let got = rects(html, &["m", "a", "s", "b"]);
    assert_eq!(got[1], [(0.0, 0.0, 50.0, 100.0), (50.0, 0.0, 50.0, 100.0)]);
    assert_eq!(got[2], [(0.0, 0.0, 100.0, 50.0)]);
    assert_eq!(got[3], [(0.0, 50.0, 50.0, 50.0), (50.0, 50.0, 50.0, 50.0)]);
    assert_eq!(got[0], [(0.0, 0.0, 100.0, 100.0)]);
}

/// A `break-before: avoid` that a column end would violate moves the break
/// before the column's last allowed point instead, in balancing and in the
/// placement (css-break-3 §4.4; Chrome 154; WPT `multicol-span-all-018`:
/// 60 | 20+40+20 over 80px columns).
#[test]
fn avoided_break_falls_before_the_last_allowed_point() {
    let html = "<div id=m style='columns:2;column-gap:0;width:100px'>\
        <div id=w style='height:10px'>\
        <div id=a style='break-inside:avoid;height:60px'></div>\
        <div id=b style='break-inside:avoid;height:20px'></div>\
        <div id=c style='break-before:avoid;break-inside:avoid;height:40px'></div>\
        <div id=d style='break-inside:avoid;width:200%;margin-left:-100%;height:20px'></div>\
        <div id=s style='column-span:all;height:10px'></div></div>\
        <div id=e style='height:20px'></div></div>";
    let got = rects(html, &["m", "a", "b", "c", "d", "s", "e"]);
    assert_eq!(got[1], [(0.0, 0.0, 50.0, 60.0)]);
    assert_eq!(got[2], [(50.0, 0.0, 50.0, 20.0)]);
    assert_eq!(got[3], [(50.0, 20.0, 50.0, 40.0)]);
    assert_eq!(got[4], [(0.0, 60.0, 100.0, 20.0)]);
    assert_eq!(got[5], [(0.0, 80.0, 100.0, 10.0)]);
    assert_eq!(got[6], [(0.0, 90.0, 50.0, 10.0), (50.0, 90.0, 50.0, 10.0)]);
    assert_eq!(got[0], [(0.0, 0.0, 100.0, 100.0)]);
}

/// Balancing honours `break-before: avoid` on an empty sized block that
/// would start the next column exactly at the column end: the column grows
/// to hold it (WPT `balance-break-avoidance-002`: 25+50+25 | 50, 100px, not
/// 25+50 | 25+50).
#[test]
fn balancing_keeps_an_avoided_break_before_an_empty_sized_block() {
    let html = "<div id=m style='columns:2;column-gap:0;width:100px'>\
        <div id=a style='height:25px'></div><div id=b style='height:50px'></div>\
        <div id=c style='height:25px;break-before:avoid'></div><div id=d style='height:50px'></div></div>";
    let got = rects(html, &["m", "c", "d"]);
    assert_eq!(got[0], [(0.0, 0.0, 100.0, 100.0)]);
    assert_eq!(got[1], [(0.0, 75.0, 50.0, 25.0)]);
    assert_eq!(got[2], [(50.0, 0.0, 50.0, 50.0)]);
}

/// Floats inside an inline box around a spanner stay in the column flow:
/// the spanner follows the floats before it, and the floats after it start
/// a new row (Chrome 154; WPT `multicol-span-float-003`).
#[test]
fn floats_in_an_inline_spanner_wrapper_keep_their_rows() {
    let html = "<div id=m style='columns:1;width:300px;font:20px/1 monospace'><span>\
        <div id=f1 style='float:left;width:60px;height:20px'></div>\
        <div id=f2 style='float:right;width:60px;height:20px'></div>\
        <div id=s style='column-span:all;height:20px'></div>\
        <div id=f3 style='float:left;width:60px;height:20px'></div>\
        <div id=f4 style='float:right;width:60px;height:20px'></div></span></div>";
    let got = rects(html, &["m", "f1", "f2", "s", "f3", "f4"]);
    assert_eq!(got[1], [(0.0, 0.0, 60.0, 20.0)]);
    assert_eq!(got[2], [(240.0, 0.0, 60.0, 20.0)]);
    assert_eq!(got[3], [(0.0, 20.0, 300.0, 20.0)]);
    assert_eq!(got[4], [(0.0, 40.0, 60.0, 20.0)]);
    assert_eq!(got[5], [(240.0, 40.0, 60.0, 20.0)]);
    assert_eq!(got[0], [(0.0, 0.0, 300.0, 60.0)]);
}

/// A nested container inside a single definite-height column is cut at
/// that column's end like one in a filled column; its own definite height
/// bounds its last row, whose overflow goes to overflow columns of that
/// row (WPT `multicol-rule-nested-balancing-004`; Chrome 157).
#[test]
fn definite_height_nested_container_last_row_takes_what_is_left() {
    let html = "<div id=o style='columns:1;column-gap:0;width:200px;height:300px'>\
        <div id=i style='columns:1;column-gap:0;height:500px'>\
        <div id=b style='height:600px'></div></div></div>";
    let got = rects(html, &["o", "i", "b"]);
    assert_eq!(got[0], [(0.0, 0.0, 200.0, 300.0)]);
    assert_eq!(got[1], [(0.0, 0.0, 200.0, 300.0), (200.0, 0.0, 200.0, 200.0)]);
    assert_eq!(got[2], [(0.0, 0.0, 200.0, 300.0), (200.0, 0.0, 200.0, 200.0), (400.0, 0.0, 200.0, 100.0)]);
}

/// Text beside a spanner in a wrapper block lies in anonymous blocks that
/// fill the columns, and the spanner spans (CSS 2.1 §9.2.1.1; WPT
/// `multicol-span-all-block-sibling-003`).
#[test]
fn text_beside_a_wrapped_spanner_fills_the_columns() {
    let html = "<div id=m style='columns:2;column-gap:0;width:100px;font:10px/10px monospace;orphans:1;widows:1'>\
        <div id=w><div id=s style='column-span:all;height:20px'></div>a<br>b<br>c<br>d<br></div></div>";
    let got = rects(html, &["m", "s", "w"]);
    assert_eq!(got[1], [(0.0, 0.0, 100.0, 20.0)]);
    assert_eq!(got[0], [(0.0, 0.0, 100.0, 40.0)]);
    assert_eq!(got[2].len(), 2, "{:?}", got[2]);
}

/// The inline fragments of a paragraph whose lines a multicol ancestor
/// plans across its columns move with the lines, with or without `<br>`
/// (WPT `multicol-span-all-003`: stacked text fragments scrolled the page).
#[test]
fn planned_lines_move_their_inline_fragments_into_the_columns() {
    let html = "<div id=m style='columns:2;column-gap:0;width:100px;font:10px/10px monospace;orphans:1;widows:1'>\
        <div id=w><span id=t>aaaa aaaa aaaa aaaa</span></div></div>";
    let got = rects(html, &["m", "w", "t"]);
    assert_eq!(got[0], [(0.0, 0.0, 100.0, 20.0)]);
    assert_eq!(got[1], [(0.0, 0.0, 50.0, 20.0), (50.0, 0.0, 50.0, 20.0)]);
    assert_eq!(got[2].len(), 4, "{:?}", got[2]);
    assert_eq!((got[2][2].0, got[2][2].1), (50.0, got[2][0].1), "{:?}", got[2]);
}

/// A spanner establishes an independent formatting context: its children's
/// margins stay inside it (css-multicol-1 §6.1; Chrome 154; WPT
/// `multicol-span-all-margin-nested-firstchild-001`).
#[test]
fn spanner_keeps_its_childrens_margins_inside() {
    let html = "<div id=m style='columns:2;column-gap:0;width:100px;line-height:20px'>\
        <div id=s style='column-span:all'><div id=c style='margin:40px 0;height:20px'></div></div>\
        <div id=after style='height:20px'></div></div>";
    let got = rects(html, &["m", "s", "c", "after"]);
    assert_eq!(got[1], [(0.0, 0.0, 100.0, 100.0)]);
    assert_eq!(got[2], [(0.0, 40.0, 100.0, 20.0)]);
    assert_eq!(got[3][0].1, 100.0);
    // The empty 20px sibling balances over the two columns after the spanner.
    assert_eq!(got[0], [(0.0, 0.0, 100.0, 110.0)]);
}

/// A wrapper's block-axis margins are column-flow space before and after
/// its children; one adjoining a spanner that is its first (last) child
/// collapses with the spanner's margin (CSS 2.1 §8.3.1; WPT
/// `multicol-span-all-margin-nested-002`, where Chrome 154 keeps both).
#[test]
fn wrapper_margins_are_column_flow_space_and_collapse_with_their_spanner() {
    let html = "<div id=m style='columns:2;column-gap:0;width:100px;font:10px/10px monospace;orphans:1;widows:1'>\
        a<br>b<br><div id=w style='margin:3em 0'>\
        <div id=s style='column-span:all;height:20px;margin:10px 0'></div></div></div>";
    let got = rects(html, &["m", "s", "w"]);
    assert_eq!(got[1], [(0.0, 30.0, 100.0, 20.0)]);
    // 20px of lines and 20px of head space balance to 20px rows before the
    // spanner; its 10px margin and the 20px of filler space balance to 10px after.
    assert_eq!(got[0], [(0.0, 0.0, 100.0, 70.0)]);
    // The wrapper's fragments exclude its margins.
    assert!(got[2].iter().all(|r| r.3 == 0.0), "{:?}", got[2]);
}

/// A sized wrapper whose inline box holds lines and a spanner: the lines
/// (anonymous block) overflow the wrapper in parallel and set the row, the
/// spanner follows them, and the next sibling follows the spanner (Chrome
/// 154; WPT `multicol-span-all-019`).
#[test]
fn inline_box_with_lines_and_a_spanner_inside_a_sized_wrapper() {
    let html = "<div id=m style='columns:2;column-gap:0;width:100px;line-height:20px;orphans:1;widows:2'>\
        <div id=w style='height:15px'><span>\
        <div style='display:inline-block;width:100%;height:30px;vertical-align:top'></div>\
        <div style='display:inline-block;width:100%;height:30px;vertical-align:top'></div>\
        <div style='display:inline-block;width:100%;height:30px;vertical-align:top'></div>\
        <div style='display:inline-block;width:100%;height:30px;vertical-align:top'></div>\
        <div id=s style='column-span:all;height:20px'></div></span></div>\
        <div id=b style='height:40px'></div></div>";
    let got = rects(html, &["m", "s", "b"]);
    assert_eq!(got[1], [(0.0, 60.0, 100.0, 20.0)]);
    assert_eq!(got[2], [(0.0, 80.0, 50.0, 20.0), (50.0, 80.0, 50.0, 20.0)]);
    assert_eq!(got[0], [(0.0, 0.0, 100.0, 100.0)]);
}

/// A nested container that fits one row of the outer column keeps that
/// row's height for its columns (WPT `multicol-nested-026` family: a 150px
/// block in a 2-column nested container splits 100 | 50 in a 100px outer
/// column, not 150 in one column).
#[test]
fn nested_container_fitting_one_outer_row_keeps_the_row_height() {
    let html = "<div id=m style='columns:2;gap:0;column-fill:auto;width:100px;height:100px'>\
        <div id=n style='columns:2;gap:0;column-fill:auto'><div id=w style='height:150px'></div></div>\
        <div id=after style='height:50px'></div></div>";
    let got = rects(html, &["n", "w", "after"]);
    assert_eq!(got[0], [(0.0, 0.0, 50.0, 100.0)]);
    assert_eq!(got[1], [(0.0, 0.0, 25.0, 100.0), (25.0, 0.0, 25.0, 50.0)]);
    assert_eq!(got[2], [(50.0, 0.0, 50.0, 50.0)]);
}

/// The parallel flow of a sized block's overflow reaches a second row of a
/// nested container (WPT `multicol-nested-026`).
#[test]
fn parallel_overflow_gives_a_nested_container_a_second_row() {
    let html = "<div id=m style='columns:2;gap:0;column-fill:auto;width:100px;height:100px'>\
        <div id=n style='columns:2;gap:0;column-fill:auto'><div id=w style='height:150px'>\
        <div id=g1 style='height:150px'></div><div id=g2 style='width:200%;height:100px'></div></div></div>\
        <div id=after style='height:50px'></div></div>";
    let got = rects(html, &["n", "g2", "after"]);
    assert_eq!(got[0], [(0.0, 0.0, 50.0, 100.0), (50.0, 0.0, 50.0, 50.0)]);
    assert_eq!(got[1], [(25.0, 50.0, 50.0, 50.0), (50.0, 0.0, 50.0, 50.0)]);
    assert_eq!(got[2], [(50.0, 50.0, 50.0, 50.0)]);
}

/// A negative margin shortens a split block's flow, not the balanced
/// height: 130px pulled up 70px over two columns balance to 30px (WPT
/// `multicol-span-all-015`).
#[test]
fn negative_margin_does_not_raise_the_balanced_height() {
    let html = "<div id=m style='columns:2;column-gap:0;width:100px'>\
        <div style='height:30px'></div><div style='height:30px'></div>\
        <div style='column-span:all;height:40px'></div>\
        <div id=c style='margin-top:-70px;height:130px'></div></div>";
    let got = rects(html, &["m", "c"]);
    assert_eq!(got[0], [(0.0, 0.0, 100.0, 100.0)]);
    assert_eq!(got[1], [(0.0, 0.0, 50.0, 100.0), (50.0, 70.0, 50.0, 30.0)]);
}

/// A fieldset's rendered legend sits in its block-start border, outside
/// the column flow, and the columns start below it (HTML §15.3.13; WPT
/// `multicol-span-all-fieldset-001`).
#[test]
fn fieldset_legend_stays_out_of_the_columns() {
    let html = "<fieldset id=f style='columns:2;column-gap:0;width:100px;padding:0;border:2px solid;margin:0'>\
        <legend id=l style='margin:0;padding:0;height:20px'></legend>\
        <div id=a style='height:40px'></div><div id=b style='height:40px'></div></fieldset>";
    let got = rects(html, &["f", "l", "a", "b"]);
    assert_eq!((got[1][0].1, got[1][0].3), (0.0, 20.0), "{:?}", got[1]);
    assert_eq!(got[2], [(2.0, 20.0, 50.0, 40.0)]);
    assert_eq!(got[3], [(52.0, 20.0, 50.0, 40.0)]);
    assert_eq!(got[0], [(0.0, 0.0, 104.0, 62.0)]);
}

/// A relatively positioned column-flow box is offset once, after the flow
/// placed it; a split one fragments and every fragment moves (css-position-3
/// §3.1, css-break-3 §5).
#[test]
fn relative_offset_applies_to_column_boxes_and_their_fragments() {
    let html = "<div style='columns:2;gap:0;width:200px;column-fill:auto;height:100px'>\
        <div id=a style='position:relative;top:10px;left:10px;height:40px'></div>\
        <div id=b style='position:relative;top:10px;left:10px;height:100px'></div></div>";
    let got = rects(html, &["a", "b"]);
    assert_eq!(got[0], [(10.0, 10.0, 100.0, 40.0)]);
    assert_eq!(got[1], [(10.0, 50.0, 100.0, 60.0), (110.0, 10.0, 100.0, 40.0)]);
}

/// An absolutely positioned box whose containing block is split over the
/// columns sits in that block's stitched coordinates and fragments at the
/// column end (WPT css-multicol `multicol-contained-absolute`).
#[test]
fn abspos_in_a_split_containing_block_fragments_over_the_columns() {
    let html = "<div style='columns:2;gap:0;width:200px'>\
        <div style='position:relative;height:200px'><div style='overflow:hidden'>\
        <div id=a style='position:absolute;width:100%;height:200px'></div></div></div></div>";
    assert_eq!(rects(html, &["a"])[0], [(0.0, 0.0, 100.0, 100.0), (100.0, 0.0, 100.0, 100.0)]);
}

/// An absolutely positioned box running past its column end continues at
/// the top of the next column, even when its containing block fits one.
#[test]
fn abspos_past_the_column_end_continues_in_the_next_column() {
    let html = "<div style='columns:3;gap:0;width:300px;column-fill:auto;height:100px'>\
        <div style='position:relative;height:50px'>\
        <div id=a style='position:absolute;top:20px;width:50px;height:150px'></div></div></div>";
    assert_eq!(rects(html, &["a"])[0], [(0.0, 20.0, 50.0, 80.0), (100.0, 0.0, 50.0, 70.0)]);
}

/// Balancing makes room for out-of-flow boxes that run past the column
/// flow (Chrome 154; WPT css-multicol `column-balancing-with-span-and-oof-001`,
/// `-002`).
#[test]
fn balancing_makes_room_for_abspos_past_the_flow() {
    let html = "<div style='columns:2;column-fill:auto;gap:0;width:100px'>\
        <div style='position:relative'><div style='height:100px'></div>\
        <div id=a style='position:absolute;width:50px;height:100px'></div></div>\
        <div style='column-span:all'></div><div style='height:100px'></div></div>";
    assert_eq!(rects(html, &["a"])[0], [(50.0, 0.0, 50.0, 100.0)]);
    let html = "<div style='columns:2;column-fill:auto;gap:0;width:100px'>\
        <div style='position:relative'><div style='height:100px'></div>\
        <div id=a style='position:absolute;top:0;width:50px;height:200px'></div></div>\
        <div style='column-span:all'></div><div style='height:100px'></div></div>";
    assert_eq!(rects(html, &["a"])[0], [(0.0, 0.0, 50.0, 100.0), (50.0, 0.0, 50.0, 100.0)]);
}

/// Probe (ignored): prints the layout of every `[id]` element of the HTML
/// file `WC_MC_HTML` (border box, fragments, static position).
#[test]
#[ignore]
fn probe_multicol_layout() {
    let html = std::fs::read_to_string(std::env::var("WC_MC_HTML").expect("set WC_MC_HTML")).unwrap();
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base(&html, "", 800.0, 600.0);
    for id in ["a", "b", "c", "d", "e", "f"] {
        let Some(node) = doc.get_element_by_id(id) else { continue };
        let layout = &doc.get_node(node).unwrap().layout;
        eprintln!("{id}: border {:?} fragments {:?} static {:?},{:?} rects {:?}", layout.border_rect,
            layout.box_fragments, layout.abs_static_x, layout.abs_static_y, doc.get_client_rects(node));
    }
}

/// A lone positioned wrapper, or one holding an out-of-flow child, is not
/// seen through: its block pass lays the out-of-flow child out, which then
/// follows the wrapper's fragments (WPT css-multicol
/// `abspos-autopos-contained-by-viewport-001`).
#[test]
fn abspos_in_a_lone_wrapper_is_laid_out_and_follows_its_fragments() {
    let html = "<div style='columns:2;gap:0;width:100px;column-fill:auto;height:100px'>\
        <div style='position:relative'><div style='height:50px'></div>\
        <div id=a style='position:absolute;width:20px;height:30px'></div></div></div>";
    assert_eq!(rects(html, &["a"])[0], [(0.0, 50.0, 20.0, 30.0)]);
    let html = "<div style='columns:2;gap:0;width:100px;column-fill:auto;height:100px'>\
        <div><div style='height:120px'></div>\
        <div id=a style='position:absolute;width:50px;height:80px'></div></div></div>";
    assert_eq!(rects(html, &["a"])[0], [(50.0, 20.0, 50.0, 80.0)]);
}

/// The enclosing column owner uses the source positions for a paragraph that
/// follows its line plan. Direct inline multicol content still owns its boxes.
#[test]
fn positioned_inline_boxes_fragment_in_one_column_flow() {
    use crate::types::Rect;
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf")).unwrap();
    let mut renderer = crate::Renderer::from_font_system(fonts);
    let text = r#"<span style="position:relative">
      <div id=first style="position:absolute;width:25px;height:300px"></div>
      AA AA AA AA A
      AA AA A AA A
      AA A AA AA A
      AA A AA AA A
      <div id=inset style="position:absolute;right:20px;width:25px;height:100px"></div>
    </span>"#;
    for (open, close) in [("", ""), ("<div id=flow style='width:25px'>", "</div>")] {
        let html = format!("<!doctype html><body style=margin:0>\
            <div style='columns:4;column-fill:auto;gap:0;width:100px;height:100px;font:20px/1 Ahem'>\
            {open}{text}{close}</div>");
        let doc = renderer.load_html_vp(&html, 800.0, 600.0);
        let layout = |id| &doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().layout;
        assert_eq!(layout("first").box_fragments, [Rect::new(0.0, 0.0, 25.0, 100.0),
            Rect::new(25.0, 0.0, 25.0, 100.0), Rect::new(50.0, 0.0, 25.0, 100.0)],
            "wrapper {open:?}");
        assert_eq!(layout("inset").border_rect, Rect::new(75.0, 0.0, 25.0, 100.0), "wrapper {open:?}");
    }
}

/// An absolute flow carries its own lines into later columns. Its nested
/// absolute and viewport-fixed boxes retain their own containing blocks.
#[test]
fn absolute_inline_flow_fragments_its_lines_over_columns() {
    let lines = "A<br>A<br>A<br>A<br>A<br>A<br>A<br>A<br>A<br>A";
    let scene = |clip, positioned| format!("<div style='columns:2;column-fill:auto;gap:0;width:100px;height:100px'>\
        <div style='height:200px;width:50px;font:10px/20px serif'><span style='position:relative'>\
        <span id=a style='position:absolute;width:50px;{clip}'>\
        <div id=b style='{positioned}'></div>{lines}</span></span></div></div>");
    let fragments = [(0.0, 0.0, 50.0, 100.0), (50.0, 0.0, 50.0, 100.0)];
    let absolute = "position:absolute;top:0;bottom:0;width:50px";
    let fixed = "position:fixed;top:0;left:0;width:100px;height:100px";
    for height in ["", "min-height:200px"] {
        assert_eq!(rects(&scene(height, absolute), &["a", "b"]), [fragments.to_vec(), fragments.to_vec()],
            "outer height {height:?}");
    }
    assert_eq!(rects(&scene("", fixed), &["a", "b"]), [fragments.to_vec(), vec![(0.0, 0.0, 100.0, 100.0)]]);
    assert_eq!(rects(&scene("overflow:hidden", fixed), &["a"])[0], [(0.0, 0.0, 50.0, 200.0)]);
}

/// A relative wrapper still supplies its unsliced height to direct absolute
/// descendants when a spanning child interrupts its columns.
#[test]
fn definite_relative_wrapper_keeps_spanner_and_absolute_column_placement() {
    let nested = |outer_width, inner_width, offset, absolute| format!(
        "<div style='columns:2;column-fill:auto;gap:0;height:100px;width:{outer_width}px'>\
         <div style='columns:2;column-fill:auto;gap:0;width:{inner_width}px;{offset}'>\
         <div style='position:relative;height:360px'><div style='height:180px'></div>\
         <div id=a style='column-span:all;height:20px'></div>\
         <div id=b style='position:absolute;{absolute}'></div></div></div></div>");
    assert_eq!(rects(&nested(300, 100, "position:relative;left:-150px", "width:50px;height:180px"), &["a", "b"]),
        [vec![(-150.0, 90.0, 100.0, 10.0), (0.0, 0.0, 100.0, 10.0)],
         vec![(0.0, 10.0, 50.0, 90.0), (50.0, 10.0, 50.0, 90.0)]]);
    assert_eq!(rects(&nested(100, 50, "", "width:25px;top:0;bottom:0"), &["a", "b"]),
        [vec![(0.0, 90.0, 50.0, 10.0), (50.0, 0.0, 50.0, 10.0)],
         vec![(0.0, 0.0, 25.0, 90.0), (25.0, 0.0, 25.0, 90.0),
              (50.0, 10.0, 25.0, 90.0), (75.0, 10.0, 25.0, 90.0)]]);
}

/// A definite relative wrapper, like a static wrapper, keeps the full-width
/// spanner. A fixed-position containing block only gets an ordinary column box.
#[test]
fn definite_relative_wrapper_supports_spanners_without_a_fixed_containing_block() {
    for (position, expected) in [("", (0.0, 40.0, 80.0, 20.0)),
        ("position:relative", (0.0, 40.0, 80.0, 20.0)),
        ("position:relative;transform:translateX(0)", (0.0, 80.0, 40.0, 20.0))]
    {
        let html = format!("<div style='columns:2;column-fill:auto;gap:0;width:80px;height:100px'>\
            <div style='height:140px;{position}'><div style='height:80px'></div>\
            <div id=a style='column-span:all;height:20px'></div><div style='height:40px'></div></div></div>");
        assert_eq!(rects(&html, &["a"])[0], [expected], "wrapper {position:?}");
    }
}

/// Blocks below relative, block-only inlines continue across columns while
/// their enclosing positioned inlines retain their original sizing basis.
#[test]
fn block_inside_relative_block_only_inlines_fragments_in_columns() {
    let scene = |margin, outer, inner, span, last| format!(
        "<div style='columns:2;column-fill:auto;gap:0;width:100px;height:100px;margin-top:{margin}px;margin-left:{margin}px'>\
         <div style='position:relative;{outer}'><div style='position:relative;{inner}'>\
         <span style='position:relative;{span}'><span style='position:relative;{last}'>\
         <div id=red style='height:200px;width:50px'></div>\
         <div id=first style='position:absolute;top:0;height:50px;width:50px'></div>\
         <div id=second style='position:absolute;top:50px;height:150px;width:50px'></div>\
         </span></span></div></div></div>");
    for html in [scene(0, "", "", "", ""), scene(-400, "top:200px;left:200px", "top:50px;left:50px",
        "top:50px;left:100px", "top:100px;left:50px")]
    {
        assert_eq!(rects(&html, &["red", "first", "second"]),
            [vec![(0.0, 0.0, 50.0, 100.0), (50.0, 0.0, 50.0, 100.0)],
             vec![(0.0, 0.0, 50.0, 50.0)],
             vec![(0.0, 50.0, 50.0, 50.0), (50.0, 0.0, 50.0, 100.0)]]);
    }
}

/// A spanner below a positioned inline balances the leading row, while the
/// absolute leaf keeps the inline as its containing block across both rows.
#[test]
fn relative_inline_spanner_preserves_containing_block_in_columns() {
    use crate::types::Rect;

    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut fonts = webcanvas::fonts::new_font_system();
    fonts.db_mut().load_font_file(root.join("data/wpt/wpt/fonts/Ahem.ttf")).unwrap();
    let mut renderer = crate::Renderer::from_font_system(fonts);
    for containment in ["", "contain:layout", "overflow:hidden", "transform:translateX(1px)"] {
        let html = format!("<!doctype html><body style='margin:0'>
            <div style='columns:2;column-fill:auto;gap:0;width:100px;height:100px;font:20px/1 Ahem'>
            <div style='height:200px;width:50px;{containment}'><span id=inline style='position:relative'>
            AA AA AA AA<div id=spanner style='column-span:all'></div>A AA AA A AA A
            <div id=abs style='position:absolute;top:0;width:50px;height:200px'></div>
            </span></div></div>");
        let doc = renderer.load_html_vp(&html, 800.0, 600.0);
        let layout = |id| &doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().layout;
        if containment.is_empty() {
            assert_eq!(layout("spanner").border_rect, Rect::new(0.0, 40.0, 100.0, 0.0));
            let inline = &layout("inline").box_fragments;
            assert_eq!(inline.len(), 10);
            assert_eq!((inline[0].x, inline[2].x, inline[4].x, inline[7].x), (0.0, 50.0, 0.0, 50.0));
            assert_eq!(layout("abs").box_fragments, [
                Rect::new(0.0, 0.0, 50.0, 40.0), Rect::new(50.0, 0.0, 50.0, 40.0),
                Rect::new(0.0, 40.0, 50.0, 60.0), Rect::new(50.0, 40.0, 50.0, 60.0),
            ]);
        } else {
            assert_eq!(layout("spanner").border_rect, Rect::new(0.0, 80.0, 50.0, 0.0));
        }
    }
}

/// Unfragmented backing geometry supplies the percentage containing block.
/// The document extent follows the column fragments and reachable overflow.
#[test]
fn block_only_inline_column_fragments_preserve_scroll_height_and_percentage_position() {
    let block = "<div style='width:50px;height:800px'></div>";
    let positioned = "<div id=child style='position:absolute;top:50%;width:20px;height:25px'></div>";
    let spill = "<div id=spill style='position:absolute;top:50px;width:20px;height:250px;overflow:hidden'></div>";
    let cases = [
        (block.to_owned(), 100.0),
        (format!("<span>{block}</span>"), 100.0),
        (format!("<span style='position:relative'>{block}{positioned}</span>"), 100.0),
        (format!("<span style='position:relative'>{block}{spill}</span>"), 300.0),
    ];
    for (content, height) in cases {
        let markup = format!("<!doctype html><style>html{{overflow:auto}}body{{margin:0}}</style>
            <div style='columns:2;column-fill:auto;gap:0;width:100px;height:100px'>
            <div style='height:100px'></div>{content}</div>");
        let doc = super::harness::parse_and_layout(&markup, 800.0);
        assert_eq!(doc.cached_scroll_height(), height, "{content}");
        if content.contains(positioned) {
            assert_eq!(rects(&markup, &["child"])[0], [(250.0, 0.0, 20.0, 25.0)]);
        }
    }
}

#[test]
fn fragmented_inline_wrapper_direction_states_keep_the_same_storage() {
    use crate::types::{LayoutBox, RareGeometry};
    use std::mem::{align_of, size_of};

    assert_eq!((size_of::<Option<bool>>(), align_of::<Option<bool>>()), (1, 1));
    assert_eq!((size_of::<u8>(), align_of::<u8>()), (1, 1));
    assert_eq!(size_of::<RareGeometry>(), 392);
    let mut wrapper = LayoutBox::default();
    for direction in [Some(false), Some(true), None] {
        assert!(wrapper.set_wrapper_cb_rtl(direction));
        wrapper.publish_inline_wrapper_column_height(100.0);
        assert_eq!(wrapper.wrapper_cb_rtl(), direction);
        assert!(wrapper.inline_wrapper_has_column_fragments());
        assert!(!wrapper.set_wrapper_cb_rtl(direction));
        wrapper.clear_inline_wrapper_column_fragments();
        assert_eq!(wrapper.wrapper_cb_rtl(), direction);
        assert!(!wrapper.inline_wrapper_has_column_fragments());
    }
}

#[test]
fn block_only_inline_column_overflow_refreshes_when_columns_change() {
    use crate::frame::EngineFrame;
    let markup = "<!doctype html><style>html{overflow:auto}body{margin:0}</style>
        <div id=multi style='columns:1;column-fill:auto;gap:0;width:50px;height:100px'>
        <span><div style='width:50px;height:800px'></div></span></div>";
    let mut frame = EngineFrame::new(crate::parse_html(markup), 800.0, 600.0);
    frame.update_frame();
    let id = frame.doc.get_element_by_id("multi").unwrap();
    for (css, height) in [
        ("columns:1;column-fill:auto;gap:0;width:50px;height:100px", 100.0),
        ("columns:auto;width:50px;height:100px", 800.0),
        ("columns:1;column-fill:auto;gap:0;width:50px;height:100px", 100.0),
    ] {
        frame.doc.set_attribute(id, "style", css);
        frame.mark_layout_dirty();
        frame.update_frame();
        assert_eq!(frame.doc.cached_scroll_height(), height, "{css}");
    }
}

#[test]
fn block_only_inline_column_fixed_descendant_preserves_published_height() {
    for (insets, fixed) in [("top:0;left:0", "<div id=fixed></div>"),
        ("", "<div id=fixed></div>"), ("", "")]
    {
        let html = format!("<!doctype html><style>html{{overflow:auto}}body{{margin:0}}
            .multi{{columns:2;column-fill:auto;gap:0;height:100px;width:100px;margin-left:-100px}}
            #fixed{{position:fixed;width:50px;height:200px;{insets}}}</style>
            <div class=multi><div style='height:200px'></div><span id=wrapper style='will-change:filter'>
            <div style='height:200px'></div><div style='position:relative'><div style='height:800px'></div>
            <div style='position:absolute'><div style='height:400px'></div>{fixed}</div></div></span></div>");
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html_vp(&html, 800.0, 600.0);
        let wrapper_id = doc.get_element_by_id("wrapper").unwrap();
        let wrapper = doc.get_box_by_id(wrapper_id).unwrap();
        assert!(wrapper.layout.inline_wrapper_has_column_fragments(), "{insets} {fixed}");
        assert_eq!(wrapper.layout.content_rect.h, 1000.0, "{insets} {fixed}");
        assert_eq!(doc.root.layout.scroll_height, 100.0, "{insets} {fixed}");
        assert_eq!(wrapper.layout.scroll_height, 100.0, "{insets} {fixed}");
        if !insets.is_empty() {
            let fixed_id = doc.get_element_by_id("fixed").unwrap();
            let pieces = doc.get_client_rects(fixed_id);
            assert_eq!(pieces.as_slice(), &[crate::types::Rect::new(0.0, 0.0, 50.0, 100.0),
                crate::types::Rect::new(50.0, 0.0, 50.0, 100.0)]);
        }
    }
}

/// A CSS blur keeps its fixed containing block while the block-only inline
/// and the relative descendant send their physical boxes through columns.
#[test]
fn blurred_block_only_inline_keeps_its_fixed_descendant_in_columns() {
    use crate::types::Rect;
    for effect in ["filter:blur(0px)", "filter:blur(2px)", "will-change:filter"] {
        let markup = format!("<!doctype html><style>
            html{{overflow:auto}}body{{margin:0}}
            #multi{{columns:2;column-fill:auto;gap:0;width:100px;height:100px;margin-left:-700px}}
            #fixed{{position:fixed;width:50px;height:200px}}
            </style><div id=multi><div style='height:200px'></div><span style='{effect}'>
            <div style='height:200px'></div><div style='position:relative'>
            <div style='height:800px'></div><div id=abs style='position:absolute'>
            <div style='height:200px;width:50px'></div><div id=fixed></div></div></div></span></div>");
        let doc = super::harness::parse_and_layout(&markup, 800.0);
        let layout = |id| &doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().layout;
        assert_eq!(layout("abs").box_fragments, [
            Rect::new(-100.0, 0.0, 50.0, 100.0), Rect::new(-50.0, 0.0, 50.0, 100.0),
        ], "{effect}");
        assert_eq!(layout("fixed").box_fragments, [
            Rect::new(0.0, 0.0, 50.0, 100.0), Rect::new(50.0, 0.0, 50.0, 100.0),
        ], "{effect}");
        assert_eq!(doc.cached_scroll_height(), 100.0, "{effect}");
    }
}

#[test]
fn an_auto_relative_spanner_wrapper_uses_its_stitched_height_for_bottom_insets() {
    let expected = [(0.0, 105.0, 25.0, 100.0), (25.0, 105.0, 25.0, 100.0),
        (50.0, 105.0, 25.0, 100.0), (75.0, 105.0, 25.0, 100.0)];
    for (height, sibling) in [("", ""), ("height:800px", ""), ("", "<div style='height:0'></div>")] {
        let html = format!("<div style='columns:4;gap:0;width:100px'>{sibling}
            <div style='position:relative;{height}'><div style='height:400px'></div>
            <div id=abs style='position:absolute;bottom:0;width:25px;height:400px'></div>
            <div id=span style='column-span:all;height:5px'></div>
            <div id=backing style='width:25px;height:400px'></div></div></div>");
        let pieces = rects(&html, &["abs", "span", "backing"]);
        assert_eq!(pieces[0], expected, "{height} {sibling}");
        assert_eq!(pieces[1], [(0.0, 100.0, 100.0, 5.0)], "{height} {sibling}");
        assert_eq!(pieces[2], expected, "{height} {sibling}");
    }
}

#[test]
fn fixed_inline_cb_outside_inner_columns_uses_outer_fragments() {
    use crate::types::Rect;

    let expected_outer = [Rect::new(0.0, 0.0, 50.0, 100.0), Rect::new(50.0, 0.0, 50.0, 100.0)];
    let expected_local = [Rect::new(300.0, 0.0, 50.0, 100.0), Rect::new(325.0, 0.0, 50.0, 100.0)];
    let expected_inner = [Rect::new(100.0, 0.0, 50.0, 200.0)];
    let expected_viewport = [Rect::new(0.0, 0.0, 50.0, 200.0)];
    let effect = "filter:blur(0px)";
    let cases: [(&str, &str, &str, &str, &[Rect]); 7] = [
        ("top:0;left:0", effect, "", "", &expected_outer),
        ("", effect, "margin-left:-425px", "", &expected_outer),
        ("top:0;left:0", effect, "", effect, &expected_local),
        ("top:0;left:0", effect, effect, "", &expected_inner),
        ("top:0;left:0", effect, "transform:translate(0px)", "", &expected_inner),
        ("top:0;left:0", "will-change:filter", "", "", &expected_outer),
        ("top:0;left:0", "", "", "", &expected_viewport),
    ];
    for (insets, inline, inner, absolute, expected) in cases {
        let html = format!("<!doctype html><style>html{{overflow:auto}}body{{margin:0}}
            .columns{{columns:2;column-fill:auto;gap:0}}
            #outer{{width:100px;height:100px;margin-left:-100px}}
            #inner{{width:50px;height:700px;{inner}}}
            #absolute{{position:absolute;{absolute}}}
            #fixed{{position:fixed;width:50px;height:200px;{insets}}}</style>
            <div class=columns id=outer><div style='height:200px'></div><span style='{inline}'>
            <div style='height:200px'></div><div class=columns id=inner><div style='position:relative'>
            <div style='height:800px'></div><div id=absolute><div style='height:400px'></div>
            <div id=fixed></div></div></div></div></span></div>");
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html_vp(&html, 800.0, 600.0);
        let fixed = doc.get_element_by_id("fixed").unwrap();
        assert_eq!(doc.get_client_rects(fixed).as_slice(), expected,
            "insets={insets} inline={inline} inner={inner} absolute={absolute}");
    }
}

#[test]
fn trailing_static_position_after_spanners_uses_the_last_rows_capacity() {
    // The 140px containing block loses two 5px spanners and a row of two
    // 30px columns before the absolute leaf starts. 100px remain per column.
    let html = "<div style='columns:2;column-fill:auto;gap:0;width:100px;height:140px'>
        <div style='position:relative'><div id=a style='column-span:all;height:5px'></div>
        <div style='height:60px'></div><div id=b style='column-span:all;height:5px'></div>
        <div id=c style='position:absolute;width:50px;height:200px'></div></div></div>";
    assert_eq!(rects(html, &["a", "b", "c"]), [
        vec![(0.0, 0.0, 100.0, 5.0)], vec![(0.0, 35.0, 100.0, 5.0)],
        vec![(0.0, 40.0, 50.0, 100.0), (50.0, 40.0, 50.0, 100.0)],
    ]);
}

#[test]
fn absolute_offset_past_an_empty_owners_row_continues_inline_before_empty_spanners() {
    let scene = |host: &str, inside: &str, spanners: &str| format!("<div style='columns:2;column-fill:auto;gap:0;
        width:100px;height:100px;margin-left:-100px;{host}'>{inside}{spanners}</div>");
    let abs = "<div id=a style='position:absolute;top:200px;width:50px;height:200px'></div>";
    let wrapper = |size, content| format!("<div style='position:relative;{size}'>{content}{abs}</div>");
    let empty_spanner = "<div style='column-span:all'></div>";
    let expected = [(0.0, 0.0, 50.0, 100.0), (50.0, 0.0, 50.0, 100.0)];
    let auto = wrapper("", "");
    for count in 0..=3 {
        assert_eq!(rects(&scene("", &auto, &empty_spanner.repeat(count)), &["a"])[0], expected,
            "{count} empty spanners");
    }
    let spanners = empty_spanner.repeat(3);
    let definite = wrapper("height:40px", "");
    assert_eq!(rects(&scene("", &definite, &spanners), &["a"])[0], [(-100.0, 40.0, 50.0, 200.0)]);
    let fragmented = wrapper("", "<div style='height:240px'></div>");
    assert_eq!(rects(&scene("", &fragmented, &spanners), &["a"])[0],
        [(0.0, 0.0, 50.0, 100.0), (-100.0, 100.0, 50.0, 100.0)]);
    assert_eq!(rects(&scene("position:relative", abs, &spanners), &["a"])[0],
        [(-100.0, 200.0, 50.0, 200.0)]);
    let real_spanner = "<div style='column-span:all;height:10px'></div>";
    assert_eq!(rects(&scene("", &auto, real_spanner), &["a"])[0],
        [(-100.0, 10.0, 50.0, 100.0), (-50.0, 10.0, 50.0, 100.0)]);
}

#[test]
fn separate_positioned_leaves_publish_shared_continuation_column_rules() {
    let doc = super::harness::parse_and_layout("<div id=multi style='columns:2;column-fill:auto;gap:0;
        width:100px;height:100px;column-rule:2px solid blue'><div style='position:relative'>
        <div id=a style='position:absolute;top:200px;width:50px;height:100px'></div>
        <div id=b style='position:absolute;top:300px;width:50px;height:100px'></div></div>
        <div style='column-span:all'></div><div style='column-span:all'></div></div>", 800.0);
    let multi = doc.get_element_by_id("multi").unwrap();
    let owner = doc.get_node(multi).unwrap();
    let row = &owner.layout.multicol.as_ref().unwrap().rows[0];
    assert_eq!(row.column_count, 4);
    assert!(row.occupied_columns.contains(&(2..4)));
    assert_eq!(row.rule_rects(2.0).collect::<Vec<_>>(), [crate::types::Rect::new(149.0, 0.0, 2.0, 100.0)]);
    for (id, x) in [("a", 100.0), ("b", 150.0)] {
        let node = doc.get_element_by_id(id).unwrap();
        let rects = doc.get_client_rects(node);
        assert_eq!(rects, [crate::types::Rect::new(owner.layout.content_rect.x + x,
            owner.layout.content_rect.y, 50.0, 100.0)], "{id}");
    }
}

#[test]
fn a_nested_multicol_reuses_the_fragmentainer_height_of_its_absolute_parent() {
    let scene = |direction: &str, owner: &str, nested: &str, sibling: &str| format!(
        "<div style='columns:2;column-fill:auto;direction:{direction};gap:0;width:100px;height:100px'>
        <div style='position:relative'><div style='{owner}'>
        {sibling}<div style='width:50px;{nested}'><div style='position:relative;height:400px'>
        <div id=a style='position:absolute;width:25px;height:400px'></div></div></div></div></div></div>");
    let absolute = "position:absolute";
    let columns = "columns:2;column-fill:auto;gap:0";
    let finite = format!("{columns};height:100px");
    let ltr = [(0.0, 0.0, 25.0, 100.0), (25.0, 0.0, 25.0, 100.0),
        (50.0, 0.0, 25.0, 100.0), (75.0, 0.0, 25.0, 100.0)];
    let mut rtl = ltr;
    rtl.reverse();
    for (direction, expected) in [("ltr", ltr), ("rtl", rtl)] {
        assert_eq!(rects(&scene(direction, absolute, columns, ""), &["a"])[0], expected, "{direction}");
        assert_eq!(rects(&scene(direction, absolute, &finite, ""), &["a"])[0], expected, "{direction} finite");
    }
    assert_eq!(rects(&scene("ltr", "position:relative", columns, ""), &["a"])[0], [(0.0, 0.0, 25.0, 400.0)]);
    assert_eq!(rects(&scene("ltr", absolute, "", ""), &["a"])[0], [
        (0.0, 0.0, 25.0, 100.0), (50.0, 0.0, 25.0, 100.0),
        (100.0, 0.0, 25.0, 100.0), (150.0, 0.0, 25.0, 100.0),
    ]);
    let sibling = "<div style='width:50px;height:10px'></div>";
    assert_eq!(rects(&scene("ltr", absolute, columns, sibling), &["a"])[0], [(50.0, 0.0, 25.0, 400.0)]);
}

/// The absolute wrapper's inner multicol follows the committed slots of
/// an intermediate multicol whose rows already map into the outer columns.
#[test]
fn a_nested_positioned_multicol_follows_committed_column_groups() {
    let scene = |middle: &str, inner: &str| format!(
        "<div style='columns:2;column-fill:auto;gap:0;width:100px;height:100px'>
        <div style='columns:2;column-fill:auto;gap:0;width:50px;{middle}'>
        <div style='position:relative'><div style='position:absolute'>
        <div style='columns:2;column-fill:auto;gap:0;width:25px;{inner}'>
        <div style='position:relative;height:800px'>
        <div id=a style='position:absolute;width:12.5px;height:800px'></div></div>
        </div></div></div></div></div>");
    let ltr = [0.0, 12.5, 25.0, 37.5, 50.0, 62.5, 75.0, 87.5];
    let gap = [0.0, 12.5, 27.0, 39.5, 50.0, 62.5, 77.0, 89.5];
    let rtl = [37.5, 25.0, 12.5, 0.0, 87.5, 75.0, 62.5, 50.0];
    for (middle, inner, origins) in [("", "", ltr), ("column-gap:4px", "", gap),
        ("direction:rtl", "", rtl), ("", "height:100px", ltr)]
    {
        let expected = origins.map(|x| (x, 0.0, 12.5, 100.0));
        assert_eq!(rects(&scene(middle, inner), &["a"])[0], expected, "{middle} / {inner}");
    }
}

/// Positioned content fills the last nested column row's rules without
/// increasing its 50px in-flow box or introducing a row gap (WPT
/// css-multicol `multicol-nested-column-rule-002`).
#[test]
fn nested_column_rules_reach_the_positioned_content_in_the_final_row() {
    let layout = |leaf: &str| {
        let html = format!("<!doctype html><body style=margin:0>
          <div style='columns:2;column-fill:auto;column-gap:4px;width:100px;height:100px'>
          <div id=inner style='columns:4;column-fill:auto;column-gap:4px;column-rule:4px solid green'>
          <div style='position:relative;height:450px'>{leaf}</div></div></div>");
        super::harness::parse_and_layout(&html, 800.0)
    };
    let doc = layout("<div style='position:absolute;width:9px;height:800px'></div>");
    let inner = doc.get_node(doc.get_element_by_id("inner").unwrap()).unwrap();
    let rows = &inner.layout.multicol.as_ref().unwrap().rows;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].first_column.h, 50.0);
    assert!(!rows[1].row_gap_before);
    assert_eq!(rows[1].positioned_rule_height, 100.0);
    assert_eq!(rows[1].rule_rects(4.0).collect::<Vec<_>>(), [
        crate::types::Rect::new(61.0, 0.0, 4.0, 100.0),
        crate::types::Rect::new(74.0, 0.0, 4.0, 100.0),
        crate::types::Rect::new(87.0, 0.0, 4.0, 100.0),
    ]);
    let partial = "<div style='position:absolute;top:410px;left:0;width:9px;height:60px'></div>
        <div style='position:absolute;top:410px;left:13px;width:9px;height:60px'></div>";
    let doc = layout(partial);
    let inner = doc.get_node(doc.get_element_by_id("inner").unwrap()).unwrap();
    let rows = &inner.layout.multicol.as_ref().unwrap().rows;
    assert_eq!(rows[1].first_column.h, 50.0);
    assert_eq!(rows[1].positioned_rule_height, 70.0);
    assert_eq!(rows[1].rule_rects(4.0).collect::<Vec<_>>(),
        [crate::types::Rect::new(61.0, 0.0, 4.0, 70.0)]);
    let doc = layout("");
    let inner = doc.get_node(doc.get_element_by_id("inner").unwrap()).unwrap();
    let rows = &inner.layout.multicol.as_ref().unwrap().rows;
    assert_eq!(rows[1].first_column.h, 50.0);
    assert_eq!(rows[1].positioned_rule_height, 0.0);
    assert_eq!(rows[1].rule_rects(4.0).count(), 0);
}

/// A float shares the inner space of cloned fragments and can overflow the
/// wrapper's regular end border (WPT css-break box-decoration-break-clone-006).
#[test]
fn float_lanes_reserve_only_the_wrappers_cloned_edges() {
    let scene = |direction: &str, decoration: &str, border: usize| format!(
        "<div style='columns:4;column-fill:auto;gap:0;width:100px;height:100px;direction:{direction}'>
        <div id=wrapper style='box-decoration-break:{decoration};border:solid;border-width:{border}px 0;height:40px'>
        <div id=f style='float:left;width:100%;height:280px'></div></div></div>");
    let ltr = [(0.0, 40.0, 25.0, 20.0), (25.0, 40.0, 25.0, 60.0),
        (50.0, 0.0, 25.0, 100.0), (75.0, 0.0, 25.0, 100.0)];
    let rtl = ltr.map(|(x, y, w, h)| (75.0 - x, y, w, h));
    for (direction, expected) in [("ltr", ltr), ("rtl", rtl)] {
        let boxes = rects(&scene(direction, "clone", 40), &["wrapper", "f"]);
        assert_eq!(boxes[0].len(), 2);
        assert!(boxes[0].iter().all(|rect| rect.3 == 100.0));
        assert_eq!(boxes[1], expected, "{direction}");
    }
    assert_eq!(rects(&scene("ltr", "slice", 40), &["f"])[0], [
        (0.0, 40.0, 25.0, 60.0), (25.0, 0.0, 25.0, 100.0),
        (50.0, 0.0, 25.0, 100.0), (75.0, 0.0, 25.0, 20.0),
    ]);
    assert_eq!(rects(&scene("ltr", "clone", 30), &["f"])[0], [
        (0.0, 30.0, 25.0, 70.0), (25.0, 0.0, 25.0, 100.0),
        (50.0, 0.0, 25.0, 100.0), (75.0, 0.0, 25.0, 10.0),
    ]);
}

/// An empty border-box consumes its cloned edges as part of its stated
/// block size, while content-box sizing keeps the same content length.
#[test]
fn a_fixed_border_box_consumes_its_cloned_column_edges() {
    let scene = |sizing: &str, decoration: &str, height: usize, lead: &str| format!(
        "<div style='columns:2;column-fill:auto;gap:0;width:100px;height:100px'>
        {lead}<div id=box style='box-sizing:{sizing};box-decoration-break:{decoration};
        border:10px solid;height:{height}px'></div><div id=tail style='height:10px'></div></div>");
    let original = rects(&scene("border-box", "clone", 200, ""), &["box", "tail"]);
    assert_eq!(original, [
        vec![(0.0, 0.0, 50.0, 100.0), (50.0, 0.0, 50.0, 100.0)],
        vec![(100.0, 0.0, 50.0, 10.0)],
    ]);
    let partial = rects(&scene("border-box", "clone", 230, ""), &["box", "tail"]);
    assert_eq!(partial, [
        vec![(0.0, 0.0, 50.0, 100.0), (50.0, 0.0, 50.0, 100.0), (100.0, 0.0, 50.0, 30.0)],
        vec![(100.0, 30.0, 50.0, 10.0)],
    ]);
    let short_first = "<div style='height:20px'></div>";
    assert_eq!(rects(&scene("border-box", "clone", 200, short_first), &["box"])[0], [
        (0.0, 20.0, 50.0, 80.0), (50.0, 0.0, 50.0, 100.0), (100.0, 0.0, 50.0, 20.0),
    ]);
    let forced = scene("border-box", "clone", 200, short_first)
        .replace("height:200px", "height:200px;break-before:column");
    assert_eq!(rects(&forced, &["box", "tail"]), [
        vec![(50.0, 0.0, 50.0, 100.0), (100.0, 0.0, 50.0, 100.0)],
        vec![(150.0, 0.0, 50.0, 10.0)],
    ]);
    assert_eq!(rects(&scene("content-box", "clone", 200, ""), &["box"])[0], [
        (0.0, 0.0, 50.0, 100.0), (50.0, 0.0, 50.0, 100.0), (100.0, 0.0, 50.0, 60.0),
    ]);
    assert_eq!(rects(&scene("border-box", "slice", 200, ""), &["box"])[0], original[0]);
}

/// WPT css-break `float-inside-small-block`: later backgrounds must
/// stay behind a nested float's continuation in the next column.
#[test]
fn a_nested_float_paints_above_a_later_column_block_background() {
    let paint = |wrapper_style: &str| {
        let html = format!("<!doctype html><body style=margin:0>
          <div style='columns:2;column-fill:auto;gap:0;width:180px;height:100px;background:red'>
          <div style='height:30px;background:green'></div>
          <div id=wrapper style='{wrapper_style}'>
          <div id=floater style='float:left;width:10px;height:170px;background:green'></div>
          <div style='height:30px;background:green'></div></div>
          <div style='height:40px;background:green'></div>
          <div style='height:100px;background:white'></div></div>");
        let doc = super::harness::parse_and_layout(&html, 800.0);
        if wrapper_style.is_empty() {
            let wrapper = doc.get_node(doc.get_element_by_id("wrapper").unwrap()).unwrap();
            assert!(wrapper.layout.escaping_float_count > 0);
            let floater = doc.get_node(doc.get_element_by_id("floater").unwrap()).unwrap();
            assert_eq!(floater.layout.box_fragments.len(), 2);
        }
        let mut pixmap = tiny_skia::Pixmap::new(200, 120).unwrap();
        pixmap.fill(tiny_skia::Color::WHITE);
        crate::renderer::display_list_replay::replay(
            &crate::renderer::display_list_builder::build_display_list(&doc.root, 800.0, 600.0),
            &mut pixmap, 1.0);
        pixmap
    };
    let green = tiny_skia::ColorU8::from_rgba(0, 128, 0, 255).premultiply();
    let white = tiny_skia::ColorU8::from_rgba(255, 255, 255, 255).premultiply();
    let authored = paint("");
    assert_eq!(authored.pixel(95, 0), Some(green));
    assert_eq!(authored.pixel(95, 99), Some(green));
    assert_eq!(authored.pixel(105, 50), Some(white));
    assert_eq!(paint("overflow:clip").pixel(95, 50), Some(white));
    assert_eq!(paint("position:relative;z-index:-1").pixel(95, 50), Some(white));
    assert_eq!(paint("position:relative;z-index:1").pixel(95, 50), Some(green));
}

/// A sibling that clears a nested float needs room after that float in the
/// balanced row, including normal content past a zero-height clear box.
#[test]
fn a_balanced_row_reserves_room_for_an_escaping_float_clear() {
    let scene = |lead: Option<usize>, right: &str, clear: &str, border_child: bool| {
        let (step, height) = lead.map_or_else(|| (String::new(), 250), |height| {
            (format!("<div style='height:{height}px'></div>"), 250 - height)
        });
        let tail = if border_child {
            format!("<div style='clear:{clear};height:0'><div id=bar style='border-bottom:5px solid orange'></div></div>")
        } else {
            format!("<div id=bar style='clear:{clear};border-bottom:5px solid orange'></div>")
        };
        format!("<div style='columns:3;gap:0;width:300px;height:100px'>
            {step}<div><div id=float style='float:left;width:15px;height:{height}px'></div>{right}</div>
            {tail}</div>")
    };
    let right = "<div style='float:right;width:15px;height:210px'></div>";
    let whole = rects(&scene(None, right, "left", false), &["float", "bar"]);
    assert_eq!(whole, [
        vec![(0.0, 0.0, 15.0, 85.0), (100.0, 0.0, 15.0, 85.0), (200.0, 0.0, 15.0, 80.0)],
        vec![(200.0, 80.0, 100.0, 5.0)],
    ]);
    let overflowing = rects(&scene(Some(10), right, "left", true), &["float", "bar"]);
    assert_eq!(overflowing, [
        vec![(0.0, 10.0, 15.0, 75.0), (100.0, 0.0, 15.0, 85.0), (200.0, 0.0, 15.0, 80.0)],
        vec![(200.0, 80.0, 100.0, 5.0)],
    ]);
    let earlier = rects(&scene(None, right, "right", false), &["float", "bar"]);
    assert!((earlier[0][0].3 - 250.0 / 3.0).abs() < 0.01);
    let bar = earlier[1][0];
    assert_eq!(bar.0, 200.0);
    assert!((bar.1 - (210.0 - 500.0 / 3.0)).abs() < 0.01);
    assert_eq!(rects(&scene(None, "", "right", false), &["bar"])[0], [(0.0, 0.0, 100.0, 5.0)]);
    assert_eq!(rects(&scene(None, right, "none", false), &["bar"])[0], [(0.0, 0.0, 100.0, 5.0)]);
}

/// An empty box made tall by its padding overflows its column whole, like
/// a size-contained one (Chrome 154; WPT css-contain `contain-size-breaks-001`).
#[test]
fn padding_only_box_overflows_its_column_whole() {
    let html = "<div style='columns:3;gap:0;width:120px;height:100px;column-fill:auto'>\
        <div id=a style='padding-top:200px'></div></div>";
    assert_eq!(rects(html, &["a"])[0], [(0.0, 0.0, 40.0, 200.0)]);
}

/// Class C line breaks also split a fixed-height ordinary block that is
/// exactly filled by its lines. Space lost at a break consumes its height.
#[test]
fn definite_multicol_block_with_exactly_fitting_lines_fragments() {
    let ten_lines = "A<br>A<br>A<br>A<br>A<br>A<br>A<br>A<br>A<br>A";
    let columns = |column_count, available, child_style, lines| format!(
        "<div style='columns:{column_count};gap:0;width:{}px;height:{available}px;column-fill:auto'>\
         <div id=a style='width:50px;font:10px/20px serif;{child_style}'>{lines}</div></div>",
        50 * column_count,
    );
    let measure = |count, available, style, lines| rects(&columns(count, available, style, lines), &["a"]);
    let two_columns = [(0.0, 0.0, 50.0, 100.0), (50.0, 0.0, 50.0, 100.0)];
    for (style, lines) in [("height:200px", ten_lines), ("", ten_lines), ("height:200px", "A<br>A")] {
        assert_eq!(measure(2, 100, style, lines)[0], two_columns, "{style} {lines}");
    }
    assert_eq!(measure(2, 100, "height:200px;overflow:hidden", ten_lines)[0], [(0.0, 0.0, 50.0, 200.0)]);
    assert_eq!(measure(3, 95, "height:200px", ten_lines)[0],
        [(0.0, 0.0, 50.0, 95.0), (50.0, 0.0, 50.0, 95.0), (100.0, 0.0, 50.0, 10.0)]);
}

/// An `overflow: clip` box is not a scroll container, so it fragments over
/// the columns (css-break-3 §4.1), and each fragment clips its part of the
/// contents to its own clip edge: the box's edge where it has one, the
/// fragment edge where it breaks (WPT css-overflow
/// `overflow-clip-margin-mul-column-border-box`).
#[test]
fn overflow_clip_box_fragments_and_clips_each_fragment() {
    use crate::renderer::display_list::PaintCmd;
    let html = "<div style='width:200px;height:50px;column-count:2;column-gap:16px;column-fill:auto'>\
        <div id=clip style='height:50px;border:5px solid grey;padding:5px;overflow:clip;overflow-clip-margin:border-box'>\
        <div style='position:relative;top:-20px;left:-20px;width:100px;height:50px;background:blue'></div>\
        <div style='position:relative;top:-20px;left:-20px;width:100px;height:50px;background:lime'></div>\
        </div></div>";
    assert_eq!(rects(html, &["clip"])[0], [(0.0, 0.0, 92.0, 50.0), (108.0, 0.0, 92.0, 20.0)]);
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base(&format!("<!doctype html><body style=margin:0>{html}"), "", 800.0, 600.0);
    let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 800.0, 600.0);
    assert!(list.commands.iter().any(|cmd| matches!(cmd, PaintCmd::PushClipPath { .. })));
    let mut pixmap = tiny_skia::Pixmap::new(220, 80).unwrap();
    pixmap.fill(tiny_skia::Color::WHITE);
    crate::renderer::display_list_replay::replay(&list, &mut pixmap, 1.0);
    let px = |x: u32, y: u32| { let p = pixmap.pixel(x, y).unwrap(); (p.red(), p.green(), p.blue()) };
    // Column 1: the blue box, moved up, is cut at the box's top edge.
    assert_eq!(px(50, 20), (0, 0, 255));
    // Column 2: the second fragment (20px) shows the lime box and clips it
    // at its own bottom edge, not at the unfragmented box's.
    assert_eq!(px(150, 10), (0, 255, 0));
    assert_eq!(px(150, 30), (255, 255, 255));
    // An unfragmented clip box keeps its single rectangle clip.
    let single = html.replace("height:50px;column-count:2;column-gap:16px;column-fill:auto", "height:200px");
    let doc = r.load_html_with_base(&format!("<!doctype html><body style=margin:0>{single}"), "", 800.0, 600.0);
    let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 800.0, 600.0);
    assert!(!list.commands.iter().any(|cmd| matches!(cmd, PaintCmd::PushClipPath { .. })));
}

/// A positioned inline split over two columns is the containing block of
/// its abspos child as one rectangle in the stitched flow: from its first
/// fragment's start to its last fragment's end, top of the first line to
/// bottom of the last; the box then fragments over the columns (WPT
/// css-position `position-absolute-in-inline-007a`).
#[test]
fn abspos_in_an_inline_split_over_columns_uses_the_stitched_rectangle() {
    let ib = |w: u32| format!("<span style='display:inline-block;width:{w}px;height:20px;vertical-align:top'></span>");
    let html = format!("<div style='width:320px;height:60px;columns:2;column-fill:auto;gap:0;font:20px/20px serif'>\
        {}<span style='position:relative'>{}<br>{}<br>{}<br>{}<br>{}<br>{}\
        <div id=a style='position:absolute;inset:0'></div></span></div>",
        ib(40), ib(80), ib(160), ib(100), ib(160), ib(100), ib(100));
    // Chrome 157: (40, -2, 60, 62) and (200, 0, 60, 60), then 1px in a third
    // column: the inline's padding box is its font's content area, which
    // reaches past the 20px lines. Only the inline-axis edges are font-free.
    let got = &rects(&html, &["a"])[0];
    assert!(got.len() >= 2, "{got:?}");
    assert_eq!((got[0].0, got[0].2, got[1].0, got[1].2), (40.0, 60.0, 200.0, 60.0), "{got:?}");
    assert!(got[0].1 <= 0.0 && got[1].1 == 0.0 && got[1].3 >= 55.0, "{got:?}");
}

/// A fixed box with auto insets under a transformed containing block sits
/// at its static position, which is absolute, not relative to that block
/// (WPT css-multicol `fixed-in-multicol-with-transform-container`: Chrome
/// 157 puts the box at the end of its abspos parent's last fragment).
#[test]
fn fixed_static_position_under_a_transformed_block_is_absolute() {
    let html = "<div style='height:30px'></div><div style='transform:translateX(0);margin-left:20px'>\
        <div style='height:10px'></div><div id=a style='position:fixed;width:10px;height:10px'></div></div>";
    assert_eq!(rects(html, &["a"])[0], [(20.0, 40.0, 10.0, 10.0)]);
    let html = "<div style='transform:translateX(0)'><div style='height:100px'></div>\
        <div style='columns:2;column-fill:auto;gap:0;height:100px;width:100px;margin-left:-350px;margin-top:-200px'>\
        <div style='position:relative'><div style='height:400px'></div><div style='position:absolute'>\
        <div style='height:400px'></div><div id=a style='position:fixed;width:100px;height:100px'></div>\
        </div></div></div></div>";
    assert_eq!(rects(html, &["a"])[0], [(0.0, 0.0, 100.0, 100.0)]);
}

/// In a balanced inline-only multicol the fragmentainers are as tall as
/// the balanced columns (two 20px lines), not the container's 60px content
/// box, so an abspos filling a split inline's rectangle is cut there
/// (WPT css-position `position-absolute-in-inline-011`).
#[test]
fn abspos_in_a_split_inline_breaks_at_the_balanced_column_height() {
    let ib = |w: u32| format!("<span style='display:inline-block;width:{w}px;height:20px;vertical-align:top'></span>");
    let html = format!("<div style='width:480px;height:60px;columns:3;gap:0;font:20px/20px serif'>\
        {}<span style='position:relative'>{}<br>{}<br>{}<br>{}<br>{}<br>{}\
        <div id=a style='position:absolute;inset:0'></div></span></div>",
        ib(40), ib(80), ib(160), ib(100), ib(160), ib(100), ib(100));
    let got = &rects(&html, &["a"])[0];
    assert!(got.len() >= 3, "{got:?}");
    // Chrome 157: (200, 0, 60, 41); its balanced columns also hold the 1px
    // the last line's content area reaches below its line box.
    assert_eq!((got[1].0, got[1].1, got[1].2), (200.0, 0.0, 60.0), "{got:?}");
    assert!((40.0..=41.0).contains(&got[1].3), "{got:?}");
}

/// `overflow-y: clip` beside a visible x stays monolithic: what overflows
/// its end must not move into the next column, where one clip region could
/// not hide it while the first column's wide content shows over that column
/// (WPT css-break `overflow-clip-004`).
#[test]
fn overflow_y_clip_with_visible_x_keeps_its_overflow_in_its_column() {
    let html = "<div style='columns:2;width:100px;column-fill:auto;height:100px;gap:0'>\
        <div style='overflow-y:clip;height:100px'><div style='width:100px;height:100px'></div>\
        <div id=a style='width:100px;height:100px'></div></div></div>";
    assert_eq!(rects(html, &["a"])[0], [(0.0, 100.0, 100.0, 100.0)]);
}

/// An edge-free `overflow: clip` wrapper is not seen through: it fragments
/// as a column item, so it has fragments to clip by (WPT css-overflow
/// `overflow-clip-margin-mul-column-border-box` reference).
#[test]
fn edge_free_clip_wrapper_fragments_as_a_column_item() {
    let html = "<div style='width:200px;height:50px;column-count:2;column-gap:16px;column-fill:auto'>\
        <div id=a style='overflow:clip'><div style='height:50px;border:5px solid grey;padding:5px'></div></div></div>";
    assert_eq!(rects(html, &["a"])[0], [(0.0, 0.0, 92.0, 50.0), (108.0, 0.0, 92.0, 20.0)]);
}

/// `margin-trim: block` on a balanced multicol drops the first box's
/// block-start and the last box's block-end margin from balancing as well as
/// from placement (css-box-4 §3.3): the columns balance like the reference
/// with those margins zeroed: 195px of flow balances to 97.5px columns with
/// two boxes each, as in Chrome 157 for the reference.
#[test]
fn margin_trim_block_balances_without_the_trimmed_margins() {
    let style = "<style>.mc{columns:2;column-gap:10px;width:210px}.mc div{height:30px;margin:25px 0}</style>";
    let trimmed = format!("{style}<div id=mc class=mc style='margin-trim:block'>\
        <div id=a></div><div id=b></div><div id=c></div><div id=d></div></div>");
    let reference = format!("{style}<div id=mc class=mc><div id=a style=margin-top:0></div>\
        <div id=b></div><div id=c></div><div id=d style=margin-bottom:0></div></div>");
    let ids = ["mc", "a", "b", "c", "d"];
    let got = rects(&trimmed, &ids);
    assert_eq!(got, rects(&reference, &ids));
    assert_eq!(got[0], [(0.0, 0.0, 210.0, 97.5)]);
    assert_eq!(got[3], [(110.0, 0.0, 100.0, 30.0)]);
    // Three boxes (empty sized blocks break anywhere): 70px columns, the
    // middle box split and the last at 40px in column 2, as Chrome 157 lays
    // out the reference.
    let three = trimmed.replace("<div id=d></div>", "");
    let three_ref = reference.replace("<div id=c></div><div id=d style=margin-bottom:0></div>",
        "<div id=c style=margin-bottom:0></div>");
    let ids = ["mc", "b", "c"];
    let got = rects(&three, &ids);
    assert_eq!(got, rects(&three_ref, &ids));
    assert_eq!(got[0], [(0.0, 0.0, 210.0, 70.0)]);
    assert_eq!(got[2], [(110.0, 40.0, 100.0, 30.0)]);
}

/// A sized wrapper split by two spanners: its last segment has 50px of
/// height left under 200px of content. The overflowing content still
/// balances to 100/100 (the leftover runs in parallel with it, not after
/// it), and each wrapper fragment spans its column box, so its background
/// paints across the column (WPT `multicol-span-all-children-height-004a`,
/// which Chrome 157 matches).
#[test]
fn sized_wrapper_leftover_runs_in_parallel_and_fragments_span_the_column() {
    let html = "<div id=mc style='columns:2;gap:0;width:400px'><div id=w style='height:450px'>\
        <div style='width:100px;height:200px'></div><div style='column-span:all;height:50px'></div>\
        <div style='width:100px;height:200px'></div><div style='column-span:all;height:50px'></div>\
        <div id=b style='width:100px;height:200px'></div></div></div>";
    let got = rects(html, &["mc", "b", "w"]);
    assert_eq!(got[0], [(0.0, 0.0, 400.0, 400.0)]);
    assert_eq!(got[1], [(0.0, 300.0, 100.0, 100.0), (200.0, 300.0, 100.0, 100.0)]);
    assert_eq!(&got[2][..4], [(0.0, 0.0, 200.0, 100.0), (200.0, 0.0, 200.0, 100.0),
        (0.0, 150.0, 200.0, 100.0), (200.0, 150.0, 200.0, 100.0)]);
    assert_eq!(got[2][4], (0.0, 300.0, 200.0, 50.0));
}

/// A box that clears a float split over two columns starts in the column
/// after the float's last fragment (CSS 2 §9.5.2): it clears each column's
/// float fragment that reaches the column end (WPT css-multicol
/// `nested-after-float-clearance`). Without the clearance it sat beside the
/// float with no width left.
#[test]
fn cleared_box_starts_below_a_float_split_over_columns() {
    let html = "<div style='columns:4;column-gap:0;column-fill:auto;width:100px;height:100px'>\
        <div style='float:left;width:100%;height:200px'></div>\
        <div id=c style='clear:left;columns:2;column-fill:auto;height:200px'></div></div>";
    assert_eq!(rects(html, &["c"])[0], [(50.0, 0.0, 25.0, 100.0), (75.0, 0.0, 25.0, 100.0)]);
    // A plain cleared block below a short float stays in its column.
    let short = "<div style='columns:2;column-gap:0;column-fill:auto;width:200px;height:100px'>\
        <div style='float:left;width:50px;height:30px'></div>\
        <div id=c style='clear:left;height:20px'></div></div>";
    assert_eq!(rects(short, &["c"])[0], [(0.0, 30.0, 100.0, 20.0)]);
}

/// Zero-height columns still progress through a `box-decoration-break:
/// clone` box whose repeated borders alone overfill them: each column takes
/// 1px of its content (css-break-3 §4.4; WPT `multicol-zero-height-003`,
/// Chrome 157 draws two fragments of 1px content).
#[test]
fn cloned_box_in_zero_height_columns_progresses_one_pixel_per_column() {
    let html = "<div style='column-width:100px;width:300px;height:0;column-gap:16px'>\
        <div id=b style='width:100px;height:2px;border:5px solid;box-decoration-break:clone'></div></div>";
    assert_eq!(rects(html, &["b"])[0], [(0.0, 0.0, 110.0, 11.0), (158.0, 0.0, 110.0, 11.0)]);
}

/// Balancing grows the columns until a box's first unbreakable piece fits
/// with the margin before it: there is no break between a box's start and
/// its first child (css-break-3 §4.1; WPT `multicol-fill-balance-009`).
#[test]
fn balancing_fits_the_first_monolithic_piece_after_its_margin() {
    let html = "<div id=m style='columns:4;width:100px;column-gap:0'><div style='margin-top:50px'>\
        <div id=a style='contain:size;height:50px'></div><div id=b style='contain:size;height:25px'></div>\
        </div></div>";
    let got = rects(html, &["m", "a", "b"]);
    assert_eq!(got[0], [(0.0, 0.0, 100.0, 100.0)]);
    assert_eq!(got[1], [(0.0, 50.0, 25.0, 50.0)]);
    assert_eq!(got[2], [(25.0, 0.0, 25.0, 25.0)]);
    // A lone wrapper keeps its top margin at the start of the columns
    // (Chrome 157 puts it at 50px); seeing through it dropped the margin.
    let lone = "<div style='columns:4;width:100px;column-gap:0;column-fill:auto;height:200px'>\
        <div id=w style='margin-top:50px'><div style='height:50px'></div></div></div>";
    assert_eq!(rects(lone, &["w"])[0], [(0.0, 50.0, 25.0, 50.0)]);
}

/// A spanner with content in a nested multicol whose rows the outer flow
/// cuts fragments over those rows like any block: content overflowing its
/// sized box runs on in the next outer column, beside what follows the
/// spanner's own box, which also cuts the rows when the container itself
/// fits (css-break-3 §4.1; WPT css-multicol `spanner-fragmentation-004`).
#[test]
fn nested_spanner_overflow_continues_in_the_next_outer_column() {
    let html = "<div style='columns:2;column-fill:auto;column-gap:0;width:100px;height:100px'>\
        <div style='columns:2;column-gap:0'>\
        <div style='column-span:all;height:50px'><div id=a style='height:50px'></div>\
        <div style='height:50px'></div><div id=c style='height:100px'></div></div>\
        <div id=s2 style='column-span:all;height:10px'></div>\
        <div id=d style='height:80px'></div></div></div>";
    let got = rects(html, &["a", "c", "s2", "d"]);
    assert_eq!(got[0], [(0.0, 0.0, 50.0, 50.0)]);
    assert_eq!(got[1], [(50.0, 0.0, 50.0, 100.0)]);
    assert_eq!(got[2], [(0.0, 50.0, 50.0, 10.0)]);
    assert_eq!(got[3], [(0.0, 60.0, 25.0, 40.0), (25.0, 60.0, 25.0, 40.0)]);
}

/// A spanner with content that does not fit in what is left of the outer
/// column breaks at its end instead of moving whole (WPT
/// `spanner-fragmentation-005`, `-006`).
#[test]
fn nested_spanner_with_content_breaks_at_the_outer_column_end() {
    let html = "<div style='columns:2;column-fill:auto;column-gap:0;width:100px;height:100px'>\
        <div style='columns:2;column-gap:0'><div style='height:40px'></div>\
        <div id=s style='column-span:all;height:100px'><div id=x style='height:100px'></div></div>\
        </div></div>";
    let got = rects(html, &["s", "x"]);
    assert_eq!(got[0], [(0.0, 20.0, 50.0, 80.0), (50.0, 0.0, 50.0, 20.0)]);
    assert_eq!(got[1], [(0.0, 20.0, 50.0, 80.0), (50.0, 0.0, 50.0, 20.0)]);
}

/// A paragraph inside a nested spanner keeps its lines whole and continues
/// them in the next outer column.
#[test]
fn nested_spanner_lines_continue_in_the_next_outer_column() {
    let lines: String = (0..5).map(|i| format!("<span id=l{i}>x</span><br>")).collect();
    let html = format!("<div style='columns:2;column-fill:auto;column-gap:0;width:100px;height:60px'>\
        <div style='columns:2;column-gap:0'>\
        <div style='column-span:all;font:20px/20px monospace'>{lines}</div></div></div>");
    let got = rects(&html, &["l0", "l2", "l3", "l4"]);
    let at = |rect: &Vec<(f32, f32, f32, f32)>| (rect[0].0, rect[0].1);
    let (x, y) = at(&got[0]);
    assert_eq!(at(&got[1]), (x, y + 40.0));
    assert_eq!(at(&got[2]), (x + 50.0, y));
    assert_eq!(at(&got[3]), (x + 50.0, y + 20.0));
}

/// Forced breaks before and after a spanner inside a nested multicol break
/// the outer flow (css-break-3 §3; WPT `spanner-fragmentation-010`, `-012`).
#[test]
fn forced_breaks_at_a_nested_spanner_move_to_the_next_outer_column() {
    let outer = |inner: &str| format!("<div style='width:100px;height:100px'>\
        <div style='columns:2;column-fill:auto;column-gap:0;height:300px'>\
        <div style='height:50px'></div><div style='columns:2;column-gap:0'>{inner}</div></div></div>");
    let before = outer("<div id=a style='height:100px'></div>\
        <div id=s style='column-span:all;break-before:column;height:100px'></div>");
    let got = rects(&before, &["a", "s"]);
    assert_eq!(got[0], [(0.0, 50.0, 25.0, 50.0), (25.0, 50.0, 25.0, 50.0)]);
    assert_eq!(got[1], [(50.0, 0.0, 50.0, 100.0)]);
    let after = outer("<div id=s style='column-span:all;break-after:column;height:50px'></div>\
        <div id=b style='height:200px'></div>");
    let got = rects(&after, &["s", "b"]);
    assert_eq!(got[0], [(0.0, 50.0, 50.0, 50.0)]);
    assert_eq!(got[1], [(50.0, 0.0, 25.0, 100.0), (75.0, 0.0, 25.0, 100.0)]);
}

/// A forced break before a nested multicol's first spanner, or after its
/// last, propagates to the container (css-break-3 §3.1; WPT
/// `spanner-fragmentation-009`, `-011`).
#[test]
fn forced_break_at_a_nested_edge_spanner_propagates_to_the_container() {
    let outer = |inner: &str| format!("<div style='width:100px;height:100px'>\
        <div style='columns:2;column-fill:auto;column-gap:0;height:300px'>{inner}</div></div>");
    let first = outer("<div style='height:100px'></div><div id=m style='columns:2;border:20px solid'>\
        <div style='column-span:all;break-before:column;height:60px'></div></div>");
    assert_eq!(rects(&first, &["m"])[0], [(50.0, 0.0, 50.0, 100.0)]);
    let last = outer("<div style='columns:2;border:20px solid'>\
        <div style='column-span:all;break-after:column;height:60px'></div></div>\
        <div id=b style='height:100px'></div>");
    assert_eq!(rects(&last, &["b"])[0], [(50.0, 0.0, 50.0, 100.0)]);
}

/// A nested container with rows of its own (`column-wrap`, css-multicol-2
/// §4.2) no taller than the outer column keeps each row in one outer
/// column: a row that does not fit in what is left of it starts the next
/// one, and a row gap at an outer break is truncated. Numbers from Chrome
/// 157 (WPT css-multicol `column-height-007`, `-028`).
#[test]
fn nested_own_rows_move_whole_to_the_next_outer_column() {
    let html = "<div style='width:100px'><div style='columns:2;column-fill:auto;height:150px;gap:0'>\
        <div id=m style='columns:2;column-fill:auto;column-height:100px;column-wrap:wrap;gap:10px 0'>\
        <div id=a style='height:360px'></div></div></div></div>";
    let got = rects(html, &["a", "m"]);
    assert_eq!(got[0], [(0.0, 0.0, 25.0, 100.0), (25.0, 0.0, 25.0, 100.0), (50.0, 0.0, 25.0, 100.0),
        (75.0, 0.0, 25.0, 60.0)]);
    assert_eq!(got[1], [(0.0, 0.0, 50.0, 150.0), (50.0, 0.0, 50.0, 100.0)]);
    let html = "<div style='width:100px'><div style='columns:2;column-fill:auto;height:100px;gap:0'>\
        <div style='columns:2;column-fill:auto;column-height:20px;column-wrap:wrap;gap:10px 0'>\
        <div id=a style='height:240px'></div></div></div></div>";
    let tops: Vec<(f32, f32)> = rects(html, &["a"])[0].iter().map(|r| (r.0, r.1)).collect();
    assert_eq!(tops, [(0.0, 0.0), (25.0, 0.0), (0.0, 30.0), (25.0, 30.0), (0.0, 60.0), (25.0, 60.0),
        (50.0, 0.0), (75.0, 0.0), (50.0, 30.0), (75.0, 30.0), (50.0, 60.0), (75.0, 60.0)]);
}

/// A spanner that starts the next row of such a container starts the next
/// outer column with it, and the flow after it takes what is left of that
/// row (Chrome 157; WPT `column-height-029`).
#[test]
fn nested_own_rows_spanner_starts_the_next_outer_column() {
    let html = "<div style='width:100px'><div style='columns:2;column-fill:auto;height:100px;gap:0'>\
        <div style='columns:2;column-fill:auto;column-height:60px;column-wrap:wrap;gap:13px 0'>\
        <div id=a style='height:100px'></div><div id=s style='column-span:all;height:20px'></div>\
        <div id=b style='height:80px'></div></div></div></div>";
    let got = rects(html, &["a", "s", "b"]);
    assert_eq!(got[0], [(0.0, 0.0, 25.0, 50.0), (25.0, 0.0, 25.0, 50.0)]);
    assert_eq!(got[1], [(50.0, 0.0, 50.0, 20.0)]);
    assert_eq!(got[2], [(50.0, 20.0, 25.0, 40.0), (75.0, 20.0, 25.0, 40.0)]);
}

/// A `break-inside: avoid` box is not monolithic: it moves to the next
/// column when it does not fit what is left, and breaks inside only when
/// it does not fit a whole column either (css-break-3 §4.4; Chrome 157:
/// a 150px avoid box after 30px starts column 2 and runs 100 + 50; a
/// balanced one stays whole).
#[test]
fn avoid_box_taller_than_a_column_breaks_inside_after_moving() {
    let fixed = "<div style='columns:2;gap:0;width:100px;height:100px;column-fill:auto'>\
        <div style='height:30px'></div><div id=c style='break-inside:avoid;height:150px'></div></div>";
    assert_eq!(rects(fixed, &["c"])[0], [(50.0, 0.0, 50.0, 100.0), (100.0, 0.0, 50.0, 50.0)]);
    // At the column top a 60px avoid box in 30px columns splits 30/30.
    let top = "<div style='columns:2;gap:0;width:200px;height:30px;column-fill:auto'>\
        <div id=a style='break-inside:avoid-column;height:60px'></div></div>";
    assert_eq!(rects(top, &["a"])[0], [(0.0, 0.0, 100.0, 30.0), (100.0, 0.0, 100.0, 30.0)]);
    let fits = "<div style='columns:2;gap:0;width:100px;height:100px;column-fill:auto'>\
        <div style='height:30px'></div><div id=e style='break-inside:avoid;height:80px'></div></div>";
    assert_eq!(rects(fits, &["e"])[0], [(50.0, 0.0, 50.0, 80.0)]);
    let balanced = "<div style='columns:2;gap:0;width:100px'>\
        <div style='height:30px'></div><div id=g style='break-inside:avoid;height:150px'></div></div>";
    assert_eq!(rects(balanced, &["g"])[0], [(50.0, 0.0, 50.0, 150.0)]);
    // Inside a nested multicol cut into outer rows (WPT `multicol-nested-031`).
    let nested = "<div style='columns:2;column-gap:0;column-fill:auto;width:100px;height:100px'>\
        <div style='columns:2;column-gap:0'><div id=a style='height:400px;break-inside:avoid'></div></div></div>";
    assert_eq!(rects(nested, &["a"])[0], [(0.0, 0.0, 25.0, 100.0), (25.0, 0.0, 25.0, 100.0),
        (50.0, 0.0, 25.0, 100.0), (75.0, 0.0, 25.0, 100.0)]);
}

/// A nested multicol after an avoided break stays in what is left of the
/// outer column, its first row violating the inner `orphans` (or a
/// `break-inside: avoid`) rather than the `break-before: avoid`
/// (css-break-3 §4.4; Chrome 157 numbers, WPT `multicol-nested-019`,
/// `-015`).
#[test]
fn nested_multicol_after_an_avoided_break_relaxes_its_first_row() {
    let html = "<div style='columns:2;column-gap:0;column-fill:auto;width:100px;height:100px;\
        line-height:25px;orphans:3;widows:3'><div style='height:75px'></div>\
        <div id=m style='columns:2;column-gap:0;column-fill:auto;break-before:avoid'>\
        <span id=l1 style='display:inline-block;width:100%;height:25px;vertical-align:top'></span><br>\
        <span id=l2 style='display:inline-block;width:100%;height:25px;vertical-align:top'></span><br>\
        </div><div id=t style='height:100px'></div></div>";
    let got = rects(html, &["l1", "l2", "t"]);
    assert_eq!(got[0], [(0.0, 75.0, 25.0, 25.0)]);
    assert_eq!(got[1], [(25.0, 75.0, 25.0, 25.0)]);
    assert_eq!(got[2], [(50.0, 0.0, 50.0, 100.0)]);
    let html = "<div style='columns:2;column-fill:auto;column-gap:0;width:100px;height:100px;orphans:2;widows:2'>\
        <div style='contain:size;height:70px'></div>\
        <div id=m style='break-before:avoid;columns:5;column-fill:auto;column-gap:0'>\
        <div id=a style='break-inside:avoid;height:60px'></div>\
        <span id=l1 style='display:inline-block;width:100%;height:30px;vertical-align:top'></span><br>\
        <span id=l2 style='display:inline-block;width:100%;height:30px;vertical-align:top'></span><br>\
        <span id=l3 style='display:inline-block;width:100%;height:30px;vertical-align:top'></span><br>\
        </div><div id=t style='height:100px'></div></div>";
    let got = rects(html, &["a", "l1", "l2", "l3", "t"]);
    assert_eq!(got[0], [(0.0, 70.0, 10.0, 30.0), (10.0, 70.0, 10.0, 30.0)]);
    assert_eq!(got[1], [(20.0, 70.0, 10.0, 30.0)]);
    assert_eq!(got[2], [(30.0, 70.0, 10.0, 30.0)]);
    assert_eq!(got[3], [(40.0, 70.0, 10.0, 30.0)]);
    assert_eq!(got[4], [(50.0, 0.0, 50.0, 100.0)]);
}

/// A `break-inside: avoid` box too tall for the short first row of a
/// nested multicol waits for the next outer column's taller row rather
/// than breaking inside; the box it is in keeps empty fragments in the
/// skipped columns (css-break-3 §4.4; Chrome 157 numbers). The lines
/// variant is `nested_lines_after_the_first_block_skip_a_short_row`.
#[test]
fn nested_avoid_box_skips_a_short_row_rather_than_break_inside() {
    let html = "<div style='columns:2;column-fill:auto;column-gap:0;width:100px;height:100px'>\
        <div style='contain:size;height:70px'></div>\
        <div style='break-before:avoid;columns:5;column-fill:auto;column-gap:0'><div id=w>\
        <div style='height:60px'></div><div id=x style='break-inside:avoid;height:90px'></div>\
        <div id=t style='height:10px'></div></div></div></div>";
    let got = rects(html, &["w", "x", "t"]);
    assert_eq!(got[0], [(0.0, 70.0, 10.0, 30.0), (10.0, 70.0, 10.0, 30.0), (20.0, 70.0, 10.0, 30.0),
        (30.0, 70.0, 10.0, 30.0), (40.0, 70.0, 10.0, 30.0), (50.0, 0.0, 10.0, 100.0)]);
    assert_eq!(got[1], [(50.0, 0.0, 10.0, 90.0)]);
    assert_eq!(got[2], [(50.0, 90.0, 10.0, 10.0)]);
}

/// An absolutely positioned box inside a nested multicol whose rows an
/// outer flow cuts fragments over the inner columns of every row, each row
/// in its outer column (css-break-3 §4.1; Chrome 157; WPT
/// `multicol-nested-032`).
#[test]
fn abspos_in_nested_rows_fragments_over_the_outer_columns() {
    let html = "<div style='columns:2;column-fill:auto;column-gap:0;width:100px;height:100px'>\
        <div style='columns:2;column-fill:auto;column-gap:0;height:200px'>\
        <div style='position:relative;height:50px'>\
        <div id=a style='position:absolute;top:0;left:0;width:100%;height:400px'></div></div></div></div>";
    assert_eq!(rects(html, &["a"])[0], [(0.0, 0.0, 25.0, 100.0), (25.0, 0.0, 25.0, 100.0),
        (50.0, 0.0, 25.0, 100.0), (75.0, 0.0, 25.0, 100.0)]);
}

/// The lines of a filled (`column-fill: auto`) nested multicol that take
/// more than one column of the short first row make that row as tall as
/// what is left of the outer column, as block content does (Chrome 157
/// numbers; WPT `multicol-nested-020`).
#[test]
fn nested_filled_lines_over_several_columns_take_the_whole_row() {
    let ib = "<span style='display:inline-block;vertical-align:top;width:100%;height:50px'></span><br>";
    let html = format!("<div style='width:100px;height:100px'><div style='columns:2;column-gap:0;\
        column-fill:auto;height:140px;line-height:50px;orphans:2;widows:2'><div style='height:50px'></div>\
        <div id=m style='columns:2;column-gap:0;column-fill:auto;break-before:avoid'>{ib}{ib}</div>\
        <div id=t style='height:100px'></div></div></div>");
    let got = rects(&html, &["m", "t"]);
    assert_eq!(got[0], [(0.0, 50.0, 50.0, 90.0)]);
    assert_eq!(got[1], [(50.0, 0.0, 50.0, 100.0)]);
}

/// A `break-inside: avoid` box whose only earlier break is the one that
/// already starts its column breaks inside instead of falling back to that
/// break forever (it looped, growing without bound, on WPT css-break
/// `class-c-breakpoint-after-float-003`). All of its 100px are laid out.
/// Since the class C break after the 5px float is modelled
/// (`float_before_a_pushed_down_child_leaves_a_class_c_break`), the box
/// moves whole to (50,0) as in Chrome 157.
#[test]
fn avoid_box_fallback_to_the_column_start_makes_progress() {
    let html = "<div style='columns:2;gap:0;column-fill:auto;width:100px;height:100px'>\
        <div style='width:200%'><div style='width:50%;height:50px'></div>\
        <div style='float:left;width:50%;height:40px'></div>\
        <div style='clear:both;width:50%'><div style='float:left;width:100%;height:5px'></div>\
        <div id=a style='display:flow-root;break-inside:avoid;width:50px;height:100px'></div>\
        </div></div></div>";
    let got = &rects(html, &["a"])[0];
    assert_eq!(got.iter().map(|r| r.3).sum::<f32>(), 100.0);
    assert_eq!((got[0].0, got[0].1), (50.0, 0.0));
}

/// Lines after a block in a wrapper that the nested multicol sees through
/// lie in an anonymous block (CSS 2.1 §9.2.1.1), so `orphans`/`widows`
/// keep them together and they wait for the next outer column's taller row
/// (css-break-3 §4.4; Chrome 157 numbers; WPT css-multicol
/// `multicol-nested-016`). Without the anonymous block each inline child
/// was a column item of its own and each `<br>` a line of its own.
#[test]
fn nested_lines_after_the_first_block_skip_a_short_row() {
    let ib = "display:inline-block;width:500%;height:30px;vertical-align:top";
    let html = format!("<div style='columns:2;column-fill:auto;column-gap:0;width:100px;height:100px;\
        orphans:2;widows:2'><div style='contain:size;height:70px'></div>\
        <div style='break-before:avoid;columns:5;column-fill:auto;column-gap:0'><div id=a>\
        <div style='height:60px'></div><span id=c style='{ib}'></span><br>\
        <span style='{ib}'></span><br><span id=e style='{ib}'></span><br>\
        <div id=b style='height:10px'></div></div></div></div>");
    let got = rects(&html, &["a", "c", "e", "b"]);
    assert_eq!(got[0], [(0.0, 70.0, 10.0, 30.0), (10.0, 70.0, 10.0, 30.0), (20.0, 70.0, 10.0, 30.0),
        (30.0, 70.0, 10.0, 30.0), (40.0, 70.0, 10.0, 30.0), (50.0, 0.0, 10.0, 100.0)]);
    assert_eq!(got[1], [(50.0, 0.0, 50.0, 30.0)]);
    assert_eq!(got[2], [(50.0, 60.0, 50.0, 30.0)]);
    assert_eq!(got[3], [(50.0, 90.0, 10.0, 10.0)]);
}

/// A float that pushes the first in-flow child of its parent down leaves a
/// gap between the parent's content edge and that child: a class C break
/// (css-break-3 §4.1). A `break-inside: avoid` child that does not fit
/// moves to the next column through it, and the float stays (Chrome 157
/// numbers; WPT css-break `class-c-breakpoint-after-float-003`).
#[test]
fn float_before_a_pushed_down_child_leaves_a_class_c_break() {
    let html = "<div style='columns:2;gap:0;column-fill:auto;width:100px;height:100px'>\
        <div style='width:200%'><div style='width:50%;height:50px'></div>\
        <div style='float:left;width:50%;height:40px'></div>\
        <div id=d style='clear:both;width:50%'><div id=e style='float:left;width:100%;height:5px'></div>\
        <div id=f style='display:flow-root;break-inside:avoid;width:50px;height:100px'></div></div></div></div>";
    let got = rects(html, &["d", "e", "f"]);
    assert_eq!(got[0], [(0.0, 90.0, 50.0, 10.0), (50.0, 0.0, 50.0, 100.0)]);
    assert_eq!(got[1], [(0.0, 90.0, 50.0, 5.0)]);
    assert_eq!(got[2], [(50.0, 0.0, 50.0, 100.0)]);
}

/// A multicol table cell (in an anonymous table) taller than what is left
/// of the outer column has its rows cut there like a nested multicol
/// block, and the cell fragments with them; content after the table
/// follows its last fragment (css-multicol-1 §8; Chrome 157 numbers; WPT
/// css-multicol `table/table-cell-multicol-nested-001`, `-003`).
#[test]
fn nested_multicol_table_cell_is_cut_into_rows() {
    let html = "<div style='columns:2;gap:0;column-fill:auto;width:100px;height:100px'>\
        <div style='height:50px'></div><div id=b style='display:table-cell;columns:2;gap:0;width:50px'>\
        <div id=c style='height:200px'></div></div><div id=d style='height:50px'></div></div>";
    let got = rects(html, &["b", "c", "d"]);
    assert_eq!(got[0], [(0.0, 50.0, 50.0, 50.0), (50.0, 0.0, 50.0, 50.0)]);
    assert_eq!(got[1], [(0.0, 50.0, 25.0, 50.0), (25.0, 50.0, 25.0, 50.0), (50.0, 0.0, 25.0, 50.0),
        (75.0, 0.0, 25.0, 50.0)]);
    assert_eq!(got[2], [(50.0, 50.0, 50.0, 50.0)]);
    // A specified height taller than the content stretches the cell; the
    // last row stays balanced.
    let html = "<div style='columns:2;gap:0;column-fill:auto;width:100px;height:100px'>\
        <div style='height:50px'></div><div id=b style='display:table-cell;columns:2;gap:0;height:100px;\
        width:50px'><div id=c style='height:150px'></div></div>\
        <div id=d style='margin-top:-25px;height:75px'></div></div>";
    let got = rects(html, &["b", "c", "d"]);
    assert_eq!(got[0], [(0.0, 50.0, 50.0, 50.0), (50.0, 0.0, 50.0, 50.0)]);
    assert_eq!(got[1], [(0.0, 50.0, 25.0, 50.0), (25.0, 50.0, 25.0, 50.0), (50.0, 0.0, 25.0, 25.0),
        (75.0, 0.0, 25.0, 25.0)]);
    assert_eq!(got[2], [(50.0, 25.0, 50.0, 75.0)]);
}

/// An outer container with `column-wrap` rows of a definite `column-height`
/// cuts a nested multicol at its fragmentainer ends: rows one pitch (row
/// height plus `row-gap`) apart, the balanced last row shorter (css-multicol-2
/// §4.2; Chrome 157 numbers; WPT css-multicol `column-height-008`).
#[test]
fn nested_multicol_follows_the_outer_wrapped_rows() {
    let html = "<div style='width:100px;height:100px'><div style='columns:2;height:100px;gap:10px 0;\
        column-height:60px;column-wrap:wrap'><div id=b style='columns:2;gap:0'>\
        <div id=c style='height:360px'></div></div></div></div>";
    let got = rects(html, &["b", "c"]);
    assert_eq!(got[0], [(0.0, 0.0, 50.0, 60.0), (50.0, 0.0, 50.0, 60.0), (0.0, 70.0, 50.0, 30.0),
        (50.0, 70.0, 50.0, 30.0)]);
    assert_eq!(got[1], [(0.0, 0.0, 25.0, 60.0), (25.0, 0.0, 25.0, 60.0), (50.0, 0.0, 25.0, 60.0),
        (75.0, 0.0, 25.0, 60.0), (0.0, 70.0, 25.0, 30.0), (25.0, 70.0, 25.0, 30.0), (50.0, 70.0, 25.0, 30.0),
        (75.0, 70.0, 25.0, 30.0)]);
}

/// A nested container's own `column-height` rows taller than the outer
/// column are cut at the outer column ends, each part holding all the row's
/// columns; the next row starts in the outer column after the one where a
/// row ends (css-multicol-2 §4.2; Chrome 157 numbers; WPT css-multicol
/// `column-height-025`).
#[test]
fn nested_own_rows_taller_than_the_outer_column_are_cut() {
    let html = "<div style='width:100px;height:100px'><div style='columns:5;column-fill:auto;height:100px;\
        gap:13px 0'><div style='columns:2;column-fill:auto;column-height:350px;column-wrap:wrap;gap:13px 0'>\
        <div id=c style='height:900px'></div></div></div></div>";
    let got = rects(html, &["c"]);
    assert_eq!(got[0], [(0.0, 0.0, 10.0, 100.0), (10.0, 0.0, 10.0, 100.0), (20.0, 0.0, 10.0, 100.0),
        (30.0, 0.0, 10.0, 100.0), (40.0, 0.0, 10.0, 100.0), (50.0, 0.0, 10.0, 100.0), (60.0, 0.0, 10.0, 50.0),
        (70.0, 0.0, 10.0, 50.0), (80.0, 0.0, 10.0, 100.0), (90.0, 0.0, 10.0, 100.0)]);
}

/// A floated multicol that starts the column flow and does not fit below its
/// margin has its rows cut at the column end: its fragment ends there while
/// its monolithic child overflows (css-multicol-1 §8; Chrome 157 numbers;
/// WPT css-multicol `nested-floated-multicol-with-monolithic-child`).
#[test]
fn floated_nested_multicol_ends_at_the_column_end() {
    let html = "<div style='columns:1;column-fill:auto;width:100px;height:100px'>\
        <div id=a style='margin-top:10px;float:right;columns:1;column-fill:auto;width:100%'>\
        <div id=b style='height:100px;contain:size'><div style='height:90px'></div></div></div></div>";
    let got = rects(html, &["a", "b"]);
    assert_eq!(got[0], [(0.0, 10.0, 100.0, 90.0)]);
    assert_eq!(got[1], [(0.0, 10.0, 100.0, 100.0)]);
}

/// Out-of-flow fragments are content of the columns they lie in, so rules
/// separate those columns as well (css-multicol-1 §4). In a nested
/// container whose second row holds in-flow content only in its first
/// column, the abspos fragments in the other three still get rules between
/// them (WPT css-multicol `multicol-nested-column-rule-002`; headless
/// Chrome 157 draws no rule beside an abspos-only column).
#[test]
fn abspos_fragments_count_as_column_content_for_rules() {
    let html = "<!doctype html><body style=margin:0>\
        <div style='columns:2;column-gap:4px;column-fill:auto;width:100px;height:100px'>\
        <div id=inner style='columns:4;column-gap:4px;column-fill:auto'>\
        <div style='position:relative;height:450px'>\
        <div style='position:absolute;width:9px;height:800px'></div></div></div></div>";
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base(html, "", 800.0, 600.0);
    let inner = doc.get_element_by_id("inner").unwrap();
    let geometry = doc.get_node(inner).unwrap().layout.multicol.as_deref().unwrap().clone();
    assert_eq!(geometry.rows.len(), 2, "{:?}", geometry.rows);
    assert_eq!(&*geometry.rows[0].occupied_columns, &[0..4]);
    assert_eq!(&*geometry.rows[1].occupied_columns, &[0..4]);
    assert_eq!(geometry.rows[1].rule_rects(4.0).count(), 3);
}

/// A single column with no height limit never breaks, so it holds the
/// overflow of its boxes' in-flow descendants, but not relative offsets
/// (Chrome 157: 100, 100, 50 and 100; WPT css-multicol
/// `multicol-span-all-children-height-005`, whose reference is such a
/// column).
#[test]
fn single_unbounded_column_holds_in_flow_overflow() {
    let html = "<div id=a style='columns:1;width:200px'><div style='height:50px'><div style='height:100px'></div></div></div>\
        <div id=b style='columns:1;column-fill:auto;width:200px'><div style='height:50px'><div style='height:100px'></div></div></div>\
        <div id=c style='columns:1;width:200px'><div style='height:50px'><div style='position:relative;top:80px;height:10px'></div></div></div>\
        <div id=d style='columns:1;width:200px'><div style='height:50px;margin-bottom:30px'><div style='height:100px'></div></div></div>";
    let got = rects(html, &["a", "b", "c", "d"]);
    assert_eq!(got[0], [(0.0, 0.0, 200.0, 100.0)]);
    assert_eq!(got[1], [(0.0, 100.0, 200.0, 100.0)]);
    assert_eq!(got[2], [(0.0, 200.0, 200.0, 50.0)]);
    assert_eq!(got[3], [(0.0, 250.0, 200.0, 100.0)]);
}

/// A float adds nothing to the column flow, so balancing makes room for a
/// monolithic one that runs past it (Chrome 157: a 100px float margin box
/// inside an otherwise empty inline makes the container 100px tall; WPT
/// css-multicol `multicol-fill-balance-035`).
#[test]
fn balancing_makes_room_for_a_float_past_the_flow() {
    let html = "<div style='width:100px;height:100px'>\
        <div id=m style='columns:2;line-height:20px;orphans:1;widows:1'><span>\
        <div id=f style='float:left;width:100%;contain:size;height:20px;margin:40px 0'></div>\
        </span></div></div>";
    let got = rects(html, &["m", "f"]);
    assert_eq!(got[0], [(0.0, 0.0, 100.0, 100.0)]);
    assert_eq!(got[1], [(0.0, 40.0, 42.0, 20.0)]);
}

/// A nested multicol that balancing kept whole is still cut when it does
/// not fit what is left of a balanced column: its first row fills that
/// column and the rest continues in the next (Chrome 157; WPT css-multicol
/// `multicol-nested-margin-004`, `-005`, with eight 20px lines per inner
/// container).
#[test]
fn whole_nested_multicol_is_cut_at_a_balanced_column_end() {
    let item = "<div style='height:20px;contain:size'></div>".repeat(8);
    let inner = |id: &str, margin: &str| format!("<div id={id} style='columns:3;column-gap:20px;margin:{margin}'>{item}</div>");
    let html = format!("<div id=a style='columns:3;column-gap:20px;width:820px'>{}{}{}</div>",
        inner("b", "20px 20px 0"), inner("c", "0 20px"), inner("d", "0 20px"));
    let got = rects(&html, &["a", "b", "c", "d"]);
    assert_eq!(got[0], [(0.0, 0.0, 820.0, 80.0)]);
    assert_eq!(got[1], [(20.0, 20.0, 220.0, 60.0)]);
    assert_eq!(got[2], [(300.0, 0.0, 220.0, 60.0)]);
    assert_eq!(got[3], [(300.0, 60.0, 220.0, 20.0), (580.0, 0.0, 220.0, 40.0)]);
}

/// A spanner wrapper with borders is seen through like a padded one: its
/// inline edges inset its children in every column, its block-axis edges
/// are flow space before and after them, and its fragments slice them
/// (Chrome 157; WPT css-multicol `multicol-span-all-children-height-006`,
/// `-008`).
#[test]
fn bordered_spanner_wrapper_is_seen_through_and_insets_its_children() {
    let block = |id: &str, h: u32| format!("<div id={id} style='width:100px;height:{h}px'></div>");
    let span = "<div style='column-span:all;height:50px'></div>";
    let html = format!("<div id=a style='column-count:1;column-fill:auto;width:200px'>\
        <div id=b style='border:20px solid'>{}{span}{}{span}{}</div></div>",
        block("c", 100), block("d", 100), block("e", 100));
    let got = rects(&html, &["a", "b", "c", "d", "e"]);
    assert_eq!(got[0], [(0.0, 0.0, 200.0, 440.0)]);
    assert_eq!(got[1], [(0.0, 0.0, 200.0, 120.0), (0.0, 170.0, 200.0, 100.0), (0.0, 320.0, 200.0, 120.0)]);
    assert_eq!(got[2], [(20.0, 20.0, 100.0, 100.0)]);
    assert_eq!(got[3], [(20.0, 170.0, 100.0, 100.0)]);
    assert_eq!(got[4], [(20.0, 320.0, 100.0, 100.0)]);
    let html = format!("<div id=a style='column-count:2;width:400px'>\
        <div id=b style='height:250px;border:20px solid;margin:16px 0'>{}{span}{}</div></div>",
        block("c", 200), block("d", 200));
    let got = rects(&html, &["a", "b", "c", "d"]);
    assert_eq!(got[0], [(0.0, 0.0, 400.0, 268.0)]);
    assert_eq!(got[1], [(0.0, 16.0, 192.0, 102.0), (208.0, 0.0, 192.0, 118.0), (0.0, 168.0, 192.0, 70.0),
        (208.0, 168.0, 192.0, 0.0)]);
    assert_eq!(got[2], [(20.0, 36.0, 100.0, 82.0), (228.0, 0.0, 100.0, 118.0)]);
    assert_eq!(got[3], [(20.0, 168.0, 100.0, 100.0), (228.0, 168.0, 100.0, 100.0)]);
}

/// A forced break in a nested auto-height multicol that has used its last
/// column goes to the next outer column, not to an overflow column beside
/// it (css-multicol-1 §8.1; Chrome 157; WPT css-multicol
/// `resize-in-strict-containment-nested`).
#[test]
fn nested_forced_break_past_the_last_column_takes_the_next_outer_column() {
    let html = "<div style='columns:2;column-gap:0;column-fill:auto;width:200px;height:100px'>\
        <div id=b style='columns:1'><div style='height:1px;break-after:column'></div>\
        <div id=a style='width:100px;height:100px;contain:strict'></div></div></div>";
    let got = rects(html, &["a", "b"]);
    assert_eq!(got[0], [(100.0, 0.0, 100.0, 100.0)]);
    assert_eq!(got[1], [(0.0, 0.0, 100.0, 100.0), (100.0, 0.0, 100.0, 100.0)]);
}

/// The outside marker of a list item split over two columns sits beside its
/// first line box, in the column holding that line (css-lists-3 §3.1;
/// Chrome 157; WPT css-multicol `multicol-list-item-008`).
#[test]
fn split_list_item_marker_follows_its_first_line_into_the_next_column() {
    use crate::renderer::display_list::PaintCmd;
    let html = "<!doctype html><body style=margin:0>\
        <div style='font-size:20px;line-height:50px;columns:2;column-gap:20px;column-fill:auto;width:200px;height:100px'>\
        <div style='height:80px'></div><div id=li style='display:list-item'>\
        <div style='height:10px'></div><div>List item</div></div></div>";
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base(html, "", 800.0, 600.0);
    let li = doc.find_webcore(doc.get_element_by_id("li").unwrap()).unwrap();
    assert_eq!(li.layout.box_fragments.len(), 2, "{:?}", li.layout.box_fragments);
    let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 800.0, 600.0);
    let markers: Vec<(f32, f32)> = list.commands.iter().filter_map(|cmd| match cmd {
        PaintCmd::ListMarker { x, y, .. } => Some((*x, *y)),
        _ => None,
    }).collect();
    assert_eq!(markers.len(), 1, "{markers:?}");
    // It ends at the second fragment's border edge (x 110; the command's x
    // is its text start, one marker width before), on the first line at the
    // top of the second column; in the first column it would start below 0.
    assert!(markers[0].0 > 80.0 && markers[0].0 < 110.0, "{markers:?}");
    assert!(markers[0].1 < 50.0, "{markers:?}");
}

/// An abspos box in a nested multicol whose in-flow content fits the outer
/// column still fragments: its inner columns are as tall as the outer
/// fragmentainer and continue in the next outer column (css-break-3 §2,
/// css-multicol-1 §8.1). Numbers from Chrome 157 `getClientRects`; WPT
/// css-break `out-of-flow-in-multicolumn-021`, css-multicol
/// `fixed-in-nested-multicol-with-viewport-container`.
#[test]
fn abspos_in_a_nested_multicol_that_fits_fragments_over_outer_columns() {
    let m = "column-count:2;column-fill:auto;column-gap:0";
    let html = format!("<div style='{m};height:100px;width:100px'><div style='{m};width:50px'>\
        <div style='position:relative'><div id=a style='position:absolute;height:400px;width:25px'></div>\
        </div></div></div>");
    assert_eq!(rects(&html, &["a"])[0], [(0.0, 0.0, 25.0, 100.0), (25.0, 0.0, 25.0, 100.0),
        (50.0, 0.0, 25.0, 100.0), (75.0, 0.0, 25.0, 100.0)]);
    // Starting far past the flow: it lands in the fifth outer column's
    // inner columns, shifted back by its left offset.
    let far = html.replace("height:400px;width:25px", "height:400px;width:25px;top:800px;left:-200px");
    assert_eq!(rects(&far, &["a"])[0], [(0.0, 0.0, 25.0, 100.0), (25.0, 0.0, 25.0, 100.0),
        (50.0, 0.0, 25.0, 100.0), (75.0, 0.0, 25.0, 100.0)]);
    // An abspos inside an abspos follows its own containing block.
    let nested = html.replace("<div id=a style='position:absolute;height:400px;width:25px'></div>",
        "<div style='position:absolute;width:25px'><div id=a style='position:absolute;height:400px;width:25px'></div></div>");
    assert_eq!(rects(&nested, &["a"])[0], [(0.0, 0.0, 25.0, 100.0), (25.0, 0.0, 25.0, 100.0),
        (50.0, 0.0, 25.0, 100.0), (75.0, 0.0, 25.0, 100.0)]);
}

/// Relative offsets of boxes inside a split column item apply after
/// fragmentation, to every fragment (css-break-3 §5, css-position-3 §3.1).
/// Numbers from Chrome 157 `getClientRects`; WPT css-break
/// `out-of-flow-in-multicolumn-042` (nested relpos with an abspos), `-058`.
#[test]
fn relative_offsets_inside_a_split_item_move_each_fragment() {
    let m = "column-count:2;column-fill:auto;column-gap:0;height:100px";
    let nested = format!("<div style='{m};width:100px'><div style='position:relative;top:50px;left:50px;height:200px'>\
        <div id=r style='position:relative;top:100px;left:100px;height:200px'>\
        <div id=a style='position:absolute;width:100%;height:200px'></div></div></div></div>");
    let got = rects(&nested, &["r", "a"]);
    assert_eq!(got[0], [(150.0, 150.0, 50.0, 100.0), (200.0, 150.0, 50.0, 100.0)]);
    assert_eq!(got[1], [(150.0, 150.0, 50.0, 100.0), (200.0, 150.0, 50.0, 100.0)]);
    // Lines: split 70/60 where the unshifted flow breaks, then moved 10px.
    let lines = format!("<div style='{m};width:200px'><div><div style='height:30px'></div>\
        <div id=p style='position:relative;top:10px;font:20px/20px monospace'>a<br>b<br>c<br>d<br>e<br>f</div>\
        </div></div>");
    assert_eq!(rects(&lines, &["p"])[0], [(0.0, 40.0, 100.0, 70.0), (100.0, 10.0, 100.0, 60.0)]);
    // A block inside a relatively positioned wrapper.
    let block = format!("<div style='{m};width:200px'><div><div style='height:30px'></div>\
        <div style='position:relative;top:15px'><div id=q style='height:120px'></div></div></div></div>");
    assert_eq!(rects(&block, &["q"])[0], [(0.0, 45.0, 100.0, 70.0), (100.0, 15.0, 100.0, 50.0)]);
}

/// A relatively positioned nested multicol is cut into rows like a static
/// one, its offset moving every row (WPT css-break
/// `out-of-flow-in-multicolumn-016`; Chrome 157).
#[test]
fn relatively_positioned_nested_multicol_is_cut_into_rows() {
    let m = "column-count:2;column-fill:auto;column-gap:0";
    let html = format!("<div style='{m};height:100px;width:300px'>\
        <div style='{m};width:100px;position:relative;left:-150px'><div style='height:200px'></div>\
        <div style='position:relative;height:200px'><div id=a style='position:absolute;height:200px;width:50px;top:0'>\
        </div></div></div></div>");
    assert_eq!(rects(&html, &["a"])[0], [(0.0, 0.0, 50.0, 100.0), (50.0, 0.0, 50.0, 100.0)]);
}

/// A balanced multicol made taller for an abspos box past its flow is as
/// tall as its columns (css-multicol-1 §7). Numbers from Chrome 157; WPT
/// css-break `out-of-flow-in-multicolumn-069`.
#[test]
fn balanced_container_is_as_tall_as_columns_raised_for_an_abspos() {
    let html = "<div id=m style='column-count:4;column-gap:0;width:100px'><div style='position:relative'>\
        <div id=a style='position:absolute;height:400px;width:25px'></div></div></div>";
    let got = rects(html, &["m", "a"]);
    assert_eq!(got[0], [(0.0, 0.0, 100.0, 100.0)]);
    assert_eq!(got[1], [(0.0, 0.0, 25.0, 100.0), (25.0, 0.0, 25.0, 100.0), (50.0, 0.0, 25.0, 100.0),
        (75.0, 0.0, 25.0, 100.0)]);
    let after_flow = "<div id=m style='column-count:2;column-gap:0;width:100px'><div style='height:40px'></div>\
        <div style='position:relative'><div id=b style='position:absolute;height:100px;width:25px'></div></div></div>";
    let got = rects(after_flow, &["m", "b"]);
    assert_eq!(got[0], [(0.0, 0.0, 100.0, 70.0)]);
    assert_eq!(got[1], [(0.0, 40.0, 25.0, 30.0), (50.0, 0.0, 25.0, 70.0)]);
    // No out-of-flow box: a flow that negative margins end above its start
    // raises nothing. The float's margin box ends 100px down (-30 + 40 +
    // 20 + 70), and so does the container (WPT css-multicol
    // `multicol-fill-balance-038`).
    let negative = "<div id=m style='columns:2;width:50px;line-height:20px'><div style='margin-bottom:-30px'></div>\
        <div style='float:left;width:1px;contain:size;height:20px;margin-top:40px;margin-bottom:70px'></div></div>";
    assert_eq!(rects(negative, &["m"])[0], [(0.0, 0.0, 50.0, 100.0)]);
}

/// An abspos box above its containing block's first fragment runs back
/// through the earlier columns of the flow. Numbers from Chrome 157; WPT
/// css-break `out-of-flow-in-multicolumn-024`.
#[test]
fn abspos_above_its_containing_block_runs_back_through_earlier_columns() {
    let html = "<div style='column-count:2;column-fill:auto;column-gap:0;height:100px;width:200px'>\
        <div style='height:150px'></div><div style='position:relative;height:50px'>\
        <div id=b style='position:absolute;top:-80px;height:60px;width:30px'></div></div></div>";
    assert_eq!(rects(html, &["b"])[0], [(0.0, 70.0, 30.0, 30.0), (100.0, 0.0, 30.0, 30.0)]);
    let m = "column-count:2;column-fill:auto;column-gap:0";
    let nested = format!("<div style='{m};height:100px;width:100px'><div style='{m};width:50px'>\
        <div style='position:relative'><div style='position:absolute;width:25px;top:400px'>\
        <div id=a style='position:absolute;width:25px;top:-400px;height:400px'></div></div></div></div></div>");
    assert_eq!(rects(&nested, &["a"])[0], [(0.0, 0.0, 25.0, 100.0), (25.0, 0.0, 25.0, 100.0),
        (50.0, 0.0, 25.0, 100.0), (75.0, 0.0, 25.0, 100.0)]);
}

/// A block-level replaced element is monolithic (css-break-3 §4.1): taller
/// than its column, it overflows whole (Chrome 157: a 120px block canvas in
/// 40px columns keeps its 120px box).
#[test]
fn block_replaced_element_overflows_its_column_whole() {
    let html = "<div style='columns:2;gap:0;width:100px;height:40px;column-fill:auto'>\
        <canvas id=a width=60 height=120 style='display:block;width:60px;height:120px'></canvas>\
        <svg id=b style='display:block;width:60px;height:120px'></svg></div>";
    let got = rects(html, &["a", "b"]);
    assert_eq!(got[0], [(0.0, 0.0, 60.0, 120.0)]);
    assert_eq!(got[1], [(50.0, 0.0, 60.0, 120.0)]);
}

/// A float of the column flow that splits into, or is pushed to, a column
/// of a later row (`column-wrap: wrap`, css-multicol-2 §4.2; the page flow)
/// takes that row's top, not the first row's.
#[test]
fn column_float_fragments_take_their_rows_top_in_wrapped_columns() {
    let wrap = "columns:1;gap:0;row-gap:0;width:180px;column-fill:auto;column-height:80px;column-wrap:wrap";
    let html = format!("<div style='{wrap}'><div id=a style='float:left;width:20px'>\
        <div style='height:100px'></div><div id=e style='height:10px'></div></div>\
        <div id=c style='clear:left;height:10px'></div></div>");
    let r = rects(&html, &["a", "e", "c"]);
    assert_eq!(r[0], [(0.0, 0.0, 20.0, 80.0), (0.0, 80.0, 20.0, 30.0)]);
    assert_eq!(r[1], [(0.0, 100.0, 20.0, 10.0)]);
    assert_eq!(r[2], [(0.0, 110.0, 180.0, 10.0)]);
    // Pushed whole: its margin box does not fit below the first block.
    let html = format!("<div style='{wrap}'><div style='height:70px'></div>\
        <div id=a style='float:left;width:20px;height:30px;contain:size'></div></div>");
    assert_eq!(rects(&html, &["a"])[0], [(0.0, 80.0, 20.0, 30.0)]);
}

/// A multicol inside a split item that does not fit what is left of the
/// outer column where it starts has its rows cut there, not moved whole
/// (css-multicol-1 §8; Chrome 157 gives the 288px multicol 40px rows at the
/// end of the second column and 104px rows in the third; WPT css-multicol
/// `multicol-height-002-print`). A first multicol that fits stays whole.
#[test]
fn multicol_inside_a_split_wrapper_is_cut_where_it_starts() {
    let html = "<div style='columns:3;gap:0;width:1152px;column-fill:auto;height:192px'>\
        <div style='margin-top:8px'><div style='height:336px'></div>\
        <div id=b style='columns:2;gap:0'><div id=c style='height:288px'></div></div></div></div>";
    let r = rects(html, &["b", "c"]);
    assert_eq!(r[0], [(384.0, 152.0, 384.0, 40.0), (768.0, 0.0, 384.0, 104.0)]);
    assert_eq!(r[1], [(384.0, 152.0, 192.0, 40.0), (576.0, 152.0, 192.0, 40.0),
        (768.0, 0.0, 192.0, 104.0), (960.0, 0.0, 192.0, 104.0)]);
    let html = "<div style='columns:3;gap:0;width:1152px;column-fill:auto;height:192px'>\
        <div style='margin-top:8px'><div id=a style='columns:2;gap:0'><div style='height:100px'></div></div>\
        <div style='height:236px'></div>\
        <div id=b style='columns:2;gap:0'><div style='height:288px'></div></div></div></div>";
    let r = rects(html, &["a", "b"]);
    assert_eq!(r[0], [(0.0, 8.0, 384.0, 50.0)]);
    // It starts 8 + 50 + 236 - 192 = 102 into the second column.
    assert_eq!(r[1], [(384.0, 102.0, 384.0, 90.0), (768.0, 0.0, 384.0, 54.0)]);
}

/// The same in wrapped rows (`column-wrap`, the page flow's shape): the
/// rows after the first lie in the next row.
#[test]
fn multicol_inside_a_split_wrapper_is_cut_in_wrapped_rows() {
    let html = "<div style='columns:1;gap:0;row-gap:0;width:384px;column-fill:auto;column-height:192px;\
        column-wrap:wrap'><div style='margin-top:8px'><div style='height:336px'></div>\
        <div id=b style='columns:2;gap:0'><div style='height:288px'></div></div></div></div>";
    assert_eq!(rects(html, &["b"])[0], [(0.0, 344.0, 384.0, 40.0), (0.0, 384.0, 384.0, 104.0)]);
}

/// A `text-box-trim` box split between columns is trimmed once: its lines
/// laid out again under the column plan keep where the trimmed first layout
/// put them, so the first line of the next column starts at the column top
/// (css-inline-3 §4 with css-break-3 §5.4 `slice`; WPT css-inline
/// `text-box-trim-multicol-002`).
#[test]
fn trimmed_box_split_between_columns_is_trimmed_once() {
    let html = "<div id=m style='columns:2;gap:0;width:200px;column-fill:auto;height:100px;\
        font:20px/40px monospace;orphans:1;widows:1'><div style='text-box-trim:trim-both;text-box-edge:text'>\
        <span>a</span><br><span>b</span><br><span id=c>c</span><br><span>d</span></div></div>";
    let r = rects(html, &["m", "c"]);
    let (multicol, c) = (r[0][0], r[1][0]);
    assert_eq!(c.0, 100.0, "{c:?}");
    // Line 3 starts column 2 at its top; its text sits within that line.
    assert!(c.1 >= multicol.1 - 0.5 && c.1 < multicol.1 + 20.0, "{c:?} {multicol:?}");
}

/// css-inline-3 §4 at column boundaries (Chrome 157; WPT css-inline
/// `text-box-trim-multicol-001/004/012`): a multicol container's
/// `text-box-trim` trims the line that starts each column, also when it is
/// the lone inline-only child's or a whole item moves there (orphans); an
/// inner `slice` box that sets `trim-start` itself trims only its own first
/// line.
#[test]
fn multicol_text_box_trim_applies_at_each_column_start() {
    let y = |outer: &str, inner: &str, head: &str, tail: &str| {
        let html = format!("<div style='columns:2;gap:0;width:200px;column-fill:auto;height:100px;\
            font:20px/40px monospace;widows:1;{outer}'>{head}<div style='{inner}'>\
            <span>a</span><br><span>b</span><br><span id=c>c</span><br><span>d</span></div>{tail}</div>");
        let r = rects(&html, &["c"]);
        r[0][0]
    };
    let trim = "text-box-trim:trim-start;text-box-edge:text";
    let spacer = "<div style='height:10px'></div>";
    for tail in [spacer, ""] {
        let plain = y("orphans:1", "", "", tail);
        let trimmed = y(&format!("orphans:1;{trim}"), "", "", tail);
        assert_eq!((plain.0, trimmed.0), (100.0, 100.0), "{tail:?}");
        assert!(trimmed.1 < plain.1 - 1.0, "{tail:?}: {trimmed:?} {plain:?}");
        assert_eq!(y(&format!("orphans:1;{trim}"), trim, "", tail).1, plain.1, "{tail:?}");
    }
    // A 70px block leaves room for one line; orphans:2 moves the whole
    // anonymous box to column 2, whose first line (a) is trimmed there.
    let head = "<div style='height:70px'></div>";
    let pushed = |outer: &str| {
        let html = format!("<div style='columns:2;gap:0;width:200px;column-fill:auto;height:100px;\
            font:20px/40px monospace;orphans:2;widows:1;{outer}'>{head}<span id=a>a</span><br>b<br></div>");
        rects(&html, &["a"])[0][0]
    };
    let (plain, trimmed) = (pushed(""), pushed(trim));
    assert_eq!((plain.0, trimmed.0), (100.0, 100.0));
    assert!(trimmed.1 < plain.1 - 1.0, "{trimmed:?} {plain:?}");
}

/// css-break-3 §5.2 (Chrome 157; the reference geometry of WPT css-break
/// `flexbox/single-line-row-flex-fragmentation-040`): a last child's bottom
/// margin held inside a flow root or a flex container is truncated by the
/// column break inside it, so the container ends at the next column's top
/// and its next sibling starts there. A container with no such margin keeps
/// its end where its content ends.
#[test]
fn last_childs_margin_is_truncated_at_a_column_break() {
    for display in ["flow-root", "flex"] {
        let html = format!("<div style='columns:2;gap:0;width:100px;height:100px;column-fill:auto'>\
            <div style='display:{display}'><div style='margin-bottom:150px'><div style='height:50px'></div></div></div>\
            <div id=d style='height:100px'></div></div>");
        let r = rects(&html, &["d"]);
        assert_eq!((r[0][0].0, r[0][0].1), (50.0, 0.0), "{display}: {:?}", r[0]);
    }
    let r = rects("<div style='columns:2;gap:0;width:100px;height:100px;column-fill:auto'>\
        <div style='display:flow-root'><div style='height:150px'></div></div><div id=d style='height:20px'></div></div>",
        &["d"]);
    assert_eq!((r[0][0].0, r[0][0].1), (50.0, 50.0), "{:?}", r[0]);
}

/// css-break-3 §4.4 in `column-fill: auto` columns (Chrome 157; WPT css-break
/// `break-between-avoid-000`): three 50px blocks fit a 160px column, but
/// `break-before: avoid` on the fourth moves the break before the third.
#[test]
fn avoid_before_moves_the_break_earlier_in_auto_filled_columns() {
    let r = rects("<div style='columns:2;column-fill:auto;gap:0;width:100px;height:160px'>\
        <div style='height:50px'></div><div style='height:50px'></div><div id=c style='height:50px'></div>\
        <div id=d style='height:50px;break-before:avoid'></div></div>", &["c", "d"]);
    assert_eq!((r[0][0].0, r[0][0].1, r[1][0].0, r[1][0].1), (50.0, 0.0, 50.0, 50.0), "{r:?}");
}
