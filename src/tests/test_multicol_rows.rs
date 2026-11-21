//! css-multicol-2 `column-height` and `column-wrap`: parsing, the extended
//! `columns` shorthand, CSSOM serialization and multi-row column layout.
//! Parsing cases copy WPT `css-multicol/parsing/columns-{valid,invalid}` and
//! `columns-shorthand-reset-wrap`; layout expectations are Chrome 154's
//! geometry for the WPT `column-height-*` and `column-wrap-*` reftests.

use crate::css::apply_property;
use crate::types::{ColumnWrap, CssLength};

fn element(style: &str) -> (crate::types::Document, u32) {
    let doc = crate::tests::harness::parse_and_layout(
        &format!("<div id=t style=\"{style}\"></div>"), 400.0);
    let id = doc.get_element_by_id("t").unwrap();
    (doc, id)
}

#[test]
fn column_height_and_wrap_longhands_parse_and_serialize() {
    let mut style = crate::ComputedStyle::default();
    assert_eq!(style.layout.column_height, CssLength::Auto);
    assert_eq!(style.layout.column_wrap, ColumnWrap::Auto);
    for (value, expected) in [("100px", CssLength::Px(100.0)), ("0", CssLength::Zero), ("auto", CssLength::Auto)] {
        assert!(crate::css::supports_condition_matches(&format!("(column-height:{value})")), "{value}");
        apply_property(&mut style, "column-height", value);
        assert_eq!(style.layout.column_height, expected, "{value}");
    }
    apply_property(&mut style, "column-height", "40px");
    for invalid in ["-1px", "10%", "none", "1px 2px", "wrap"] {
        assert!(!crate::css::supports_condition_matches(&format!("(column-height:{invalid})")), "{invalid}");
        apply_property(&mut style, "column-height", invalid);
        assert_eq!(style.layout.column_height, CssLength::Px(40.0), "{invalid}");
    }
    for (value, expected) in [("wrap", ColumnWrap::Wrap), ("NOWRAP", ColumnWrap::Nowrap), ("auto", ColumnWrap::Auto)] {
        assert!(crate::css::supports_condition_matches(&format!("(column-wrap:{value})")), "{value}");
        apply_property(&mut style, "column-wrap", value);
        assert_eq!(style.layout.column_wrap, expected, "{value}");
    }
    for invalid in ["wrap-reverse", "balance", "wrap nowrap", "10px"] {
        assert!(!crate::css::supports_condition_matches(&format!("(column-wrap:{invalid})")), "{invalid}");
    }
    let mut doc = crate::tests::harness::parse_and_layout(
        "<div id=a style='column-height:2em;font-size:10px;column-wrap:wrap'></div><div id=b></div>", 400.0);
    let (a, b) = (doc.get_element_by_id("a").unwrap(), doc.get_element_by_id("b").unwrap());
    assert_eq!(doc.computed_style_property(a, "column-height"), "20px");
    assert_eq!(doc.computed_style_property(a, "column-wrap"), "wrap");
    assert_eq!(doc.computed_style_property(b, "column-height"), "auto");
    assert_eq!(doc.computed_style_property(b, "column-wrap"), "auto");
}

/// WPT `parsing/columns-valid.html` and `columns-invalid.html`.
#[test]
fn columns_shorthand_accepts_slash_column_height() {
    for (value, expected) in [
        ("auto 3", "3"), ("auto 10em", "10em"), ("3 auto", "3"), ("10em auto", "10em"),
        ("2 10px", "10px 2"), ("10px 2", "10px 2"), ("auto", "auto"), ("auto auto", "auto"),
        ("7", "7"), ("7em", "7em"), ("0 1", "0px 1"), ("1 0", "0px 1"), ("0px 1", "0px 1"),
        ("10px 2 / 100px", "10px 2 / 100px"), ("2 10px / 100px", "10px 2 / 100px"),
        ("10px / 100px", "10px / 100px"), ("auto / 100px", "auto / 100px"),
        ("10px 2 / auto", "10px 2"), ("2 10px / auto", "10px 2"), ("10px / auto", "10px"),
        ("2 / auto", "2"), ("auto / auto", "auto"), ("2/0", "2 / 0px"),
        ("initial", "initial"), ("inherit", "inherit"),
    ] {
        assert!(crate::css::supports_condition_matches(&format!("(columns:{value})")), "{value}");
        let (doc, id) = element(&format!("columns:{value}"));
        assert_eq!(doc.get_style_property(id, "columns").as_deref(), Some(expected), "{value}");
    }
    for invalid in ["none", "10px 20px", "10 20", "0 0", "0 7px", "auto auto auto", "10em auto auto",
        "initial initial", "inherit inherit", "/ 100px", "/ auto", "/", "auto /", "100px /", "2 /",
        "2 100px /", "100px 2 /", "2 / 1px / 2px", "2 / 10%", "2 / -1px"]
    {
        assert!(!crate::css::supports_condition_matches(&format!("(columns:{invalid})")), "{invalid}");
    }
    let mut style = crate::ComputedStyle::default();
    apply_property(&mut style, "columns", "12em 3 / 14em");
    assert_eq!(style.layout.column_width, CssLength::Em(12.0));
    assert_eq!(style.layout.column_count, Some(3));
    assert_eq!(style.layout.column_height, CssLength::Em(14.0));
    apply_property(&mut style, "columns", "2");
    assert_eq!(style.layout.column_height, CssLength::Auto, "omitted column-height resets");
}

/// WPT `columns-shorthand-reset-wrap.html` and
/// `animation/column-wrap-reset-interpolation.html`: `columns` resets
/// `column-wrap` to `auto`, and a non-initial `column-wrap` keeps the
/// shorthand from serializing.
#[test]
fn columns_shorthand_resets_column_wrap() {
    let mut doc = crate::tests::harness::parse_and_layout("<style>\
        #m1 { columns: 100px / 100px; }\
        #m2 { column-wrap: nowrap; columns: 100px / 100px; }\
        #m3 { columns: 100px / 100px; column-wrap: nowrap; }\
        </style><div id=m1></div><div id=m2></div><div id=m3></div>", 400.0);
    for (id, wrap) in [("m1", "auto"), ("m2", "auto"), ("m3", "nowrap")] {
        let node = doc.get_element_by_id(id).unwrap();
        assert_eq!(doc.computed_style_property(node, "column-wrap"), wrap, "{id}");
        assert_eq!(doc.computed_style_property(node, "column-height"), "100px", "{id}");
    }
    let (doc, id) = element("column-wrap: nowrap; columns: 100px / 100px");
    assert_eq!(doc.get_style_property(id, "column-wrap").as_deref(), Some("auto"));
    assert_eq!(doc.get_style_property(id, "columns").as_deref(), Some("100px / 100px"));
    let (doc, id) = element("columns: 100px / 100px; column-wrap: nowrap");
    assert_eq!(doc.get_style_property(id, "column-wrap").as_deref(), Some("nowrap"));
    assert_eq!(doc.get_style_property(id, "columns").as_deref(), Some(""));
    assert_eq!(doc.get_style_property(id, "column-height").as_deref(), Some("100px"));
}

#[test]
fn column_height_alone_establishes_a_multicol_container() {
    let mut style = crate::ComputedStyle::default();
    assert!(!crate::layout::block::establishes_column_context(&style));
    apply_property(&mut style, "column-height", "40px");
    assert!(crate::layout::block::establishes_column_context(&style));
}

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

fn height(html: &str, id: &str) -> f32 {
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base(&format!("<!doctype html><body style=margin:0>{html}"), "", 800.0, 600.0);
    doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap().h
}

/// Rows of `column-height` on a fixed pitch; earlier rows fill and the last
/// is balanced, yet keeps the full row height (Chrome 154: 100px over two
/// 20px columns with a 10px row gap gives rows at 0, 30 and 60, and an 80px
/// container; `row-gap: normal` is 1em).
#[test]
fn column_wrap_rows_fill_then_balance_the_last_row() {
    let html = "<div id=m style='columns:2;column-height:20px;gap:10px 0;width:100px'>\
        <div id=a style='height:100px'></div></div>";
    assert_eq!(rects(html, &["a"])[0], [(0.0, 0.0, 50.0, 20.0), (50.0, 0.0, 50.0, 20.0),
        (0.0, 30.0, 50.0, 20.0), (50.0, 30.0, 50.0, 20.0), (0.0, 60.0, 50.0, 10.0), (50.0, 60.0, 50.0, 10.0)]);
    assert_eq!(height(html, "m"), 80.0);
    let normal = "<div id=m style='columns:2;column-height:20px;column-gap:0;width:100px;font-size:16px'>\
        <div style='height:100px'></div></div>";
    assert_eq!(height(normal, "m"), 92.0);
    // `column-wrap: nowrap` keeps the overflow columns on one row, at the
    // `column-height` (WPT column-height-005, -030).
    let nowrap = "<div id=m style='columns:2;column-height:100px;column-wrap:nowrap;gap:0;width:50px'>\
        <div id=a style='height:400px'></div></div>";
    assert_eq!(rects(nowrap, &["a"])[0], [(0.0, 0.0, 25.0, 100.0), (25.0, 0.0, 25.0, 100.0),
        (50.0, 0.0, 25.0, 100.0), (75.0, 0.0, 25.0, 100.0)]);
    assert_eq!(height(nowrap, "m"), 100.0);
    // `column-height` alone makes a one-column multicol container (WPT
    // column-height-012), and a definite height wraps with `wrap` (-003).
    let alone = "<div id=m style='column-height:40px;row-gap:20px;width:100px'><div id=a style='height:80px'></div></div>";
    assert_eq!(rects(alone, &["a"])[0], [(0.0, 0.0, 100.0, 40.0), (0.0, 60.0, 100.0, 40.0)]);
    let sized = "<div id=m style='columns:2;height:50px;gap:10px 0;column-wrap:wrap;width:100px'>\
        <div id=a style='height:180px'></div></div>";
    assert_eq!(rects(sized, &["a"])[0], [(0.0, 0.0, 50.0, 50.0), (50.0, 0.0, 50.0, 50.0),
        (0.0, 60.0, 50.0, 40.0), (50.0, 60.0, 50.0, 40.0)]);
}

/// Without a row height, rows wrap only at forced breaks and each is as
/// tall as its content (WPT column-wrap-no-constraints-002).
#[test]
fn column_wrap_without_row_height_wraps_at_forced_breaks() {
    let item = |id: &str, h: u32| format!("<div id={id} style='break-after:column;height:{h}px'></div>");
    let html = format!("<div id=m style='columns:2;gap:10px 0;column-wrap:wrap;width:100px'>{}{}{}{}{}{}</div>",
        item("a", 20), item("b", 20), item("c", 50), item("d", 50), item("e", 10), item("f", 10));
    let got = rects(&html, &["a", "b", "c", "d", "e", "f"]);
    let tops: Vec<(f32, f32)> = got.iter().map(|r| (r[0].0, r[0].1)).collect();
    assert_eq!(tops, [(0.0, 0.0), (50.0, 0.0), (0.0, 30.0), (50.0, 30.0), (0.0, 90.0), (50.0, 90.0)]);
    assert_eq!(height(&html, "m"), 100.0);
}

/// Spanners in wrapping rows (Chrome 154 geometry of WPT
/// column-height-018, -020 and -013): a spanner that does not fit in the
/// rest of the row starts the next row; content after a spanner resumes in
/// the row where it ends, or at the next row after a gap.
#[test]
fn column_wrap_spanners_follow_the_row_grid() {
    let html = "<div style='columns:2;column-height:20px;column-wrap:wrap;gap:10px 0;width:100px'>\
        <div id=a style='height:20px'></div><div id=s style='column-span:all;height:25px'></div>\
        <div id=b style='height:60px'></div></div>";
    let got = rects(html, &["a", "s", "b"]);
    assert_eq!(got[0], [(0.0, 0.0, 50.0, 10.0), (50.0, 0.0, 50.0, 10.0)]);
    assert_eq!(got[1], [(0.0, 30.0, 100.0, 25.0)]);
    assert_eq!(got[2], [(0.0, 60.0, 50.0, 20.0), (50.0, 60.0, 50.0, 20.0),
        (0.0, 90.0, 50.0, 10.0), (50.0, 90.0, 50.0, 10.0)]);
    let html = "<div style='columns:2;column-height:20px;column-wrap:wrap;gap:10px 0;width:100px'>\
        <div id=a style='height:50px'></div><div id=s style='column-span:all;height:10px'></div>\
        <div id=b style='height:70px'></div></div>";
    let got = rects(html, &["a", "s", "b"]);
    assert_eq!(got[0], [(0.0, 0.0, 50.0, 20.0), (50.0, 0.0, 50.0, 20.0), (0.0, 30.0, 50.0, 5.0), (50.0, 30.0, 50.0, 5.0)]);
    assert_eq!(got[1], [(0.0, 35.0, 100.0, 10.0)]);
    assert_eq!(got[2], [(0.0, 45.0, 50.0, 5.0), (50.0, 45.0, 50.0, 5.0), (0.0, 60.0, 50.0, 20.0),
        (50.0, 60.0, 50.0, 20.0), (0.0, 90.0, 50.0, 10.0), (50.0, 90.0, 50.0, 10.0)]);
    let html = "<div style='columns:2;column-height:20px;column-wrap:wrap;gap:10px 0;width:100px'>\
        <div style='height:10px'></div><div id=s1 style='column-span:all;height:5px'></div>\
        <div style='height:30px'></div><div id=s2 style='column-span:all;height:15px'></div>\
        <div id=s3 style='column-span:all;height:15px'></div><div id=b style='height:30px'></div></div>";
    let got = rects(html, &["s1", "s2", "s3", "b"]);
    assert_eq!([got[0][0].1, got[1][0].1, got[2][0].1], [5.0, 35.0, 60.0]);
    assert_eq!(got[3], [(0.0, 75.0, 50.0, 5.0), (50.0, 75.0, 50.0, 5.0), (0.0, 90.0, 50.0, 10.0), (50.0, 90.0, 50.0, 10.0)]);
}

/// A zero `column-height` still moves content along: each column takes at
/// least 1px, and the rows' pitch is the row gap (WPT column-height-021,
/// -023; Chrome 154 puts 20px monolithic boxes one per column, in rows 20px
/// apart, in a 20px container).
#[test]
fn column_wrap_zero_height_rows_progress() {
    let html = "<div id=m style='columns:2 / 0;width:100px;gap:20px 0;column-fill:auto'>\
        <div id=a style='contain:size;height:20px'></div><div id=b style='contain:size;height:20px'></div>\
        <div id=c style='contain:size;height:20px'></div></div>";
    let got = rects(html, &["a", "b", "c"]);
    assert_eq!([got[0][0], got[1][0], got[2][0]], [(0.0, 0.0, 50.0, 20.0), (50.0, 0.0, 50.0, 20.0), (0.0, 20.0, 50.0, 20.0)]);
    assert_eq!(height(html, "m"), 20.0);
    let html = "<div id=m style='columns:2 / 0;width:100px;gap:99px 0;column-fill:auto'><div id=a style='height:4px'></div></div>";
    assert_eq!(rects(html, &["a"])[0], [(0.0, 0.0, 50.0, 1.0), (50.0, 0.0, 50.0, 1.0),
        (0.0, 99.0, 50.0, 1.0), (50.0, 99.0, 50.0, 1.0)]);
    assert_eq!(height(html, "m"), 99.0);
}

#[test]
fn absolute_offset_can_reach_past_sixteen_overflow_columns() {
    for (direction, expected) in [("ltr", 420.0), ("rtl", -420.0)] {
        let html = format!(r#"<style>
            body {{ margin: 0; }}
            section {{ columns: 1; column-gap: 0; column-fill: auto; width: 20px; height: 10px;
                direction: {direction}; }}
            .containing {{ position: relative; height: 10px; }}
            #absolute {{ position: absolute; top: 210px; left: 0; width: 20px; height: 10px; }}
            </style><section><div class=containing><div id=absolute></div></div></section>"#);
        let doc = crate::tests::harness::parse_and_layout(&html, 800.0);
        let child = doc.get_element_by_id("absolute").unwrap();
        let rect = doc.get_bounding_client_rect(child).unwrap();
        assert_eq!((rect.x, rect.y, rect.w, rect.h), (expected, 0.0, 20.0, 10.0), "{direction}");
    }
}

#[test]
fn absolute_continuation_publishes_each_needed_overflow_column() {
    let doc = crate::tests::harness::parse_and_layout(r#"<style>
        body { margin: 0; }
        section { columns: 1; column-gap: 0; column-fill: auto; width: 20px; height: 10px; }
        .containing { position: relative; height: 10px; }
        #absolute { position: absolute; top: 0; left: 0; width: 20px; }
        #content { height: 240px; }
        </style><section><div class=containing><div id=absolute>
        <div id=content></div></div></div></section>"#, 800.0);
    for id in ["absolute", "content"] {
        let node = doc.get_element_by_id(id).unwrap();
        let rect = doc.get_bounding_client_rect(node).unwrap();
        assert_eq!((rect.x, rect.y, rect.w, rect.h), (0.0, 0.0, 480.0, 10.0), "{id}");
    }
}
