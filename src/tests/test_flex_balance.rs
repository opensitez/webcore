//! css-flexbox-2 `flex-wrap: balance` and `flex-line-count` (§5.2, §6.1,
//! §9.7).

fn rect(doc: &crate::types::Document, id: &str) -> crate::types::Rect {
    doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap()
}

fn load(html: &str) -> crate::types::Document {
    let mut r = crate::Renderer::new();
    r.load_html_with_base(html, "", 800.0, 600.0)
}

fn ys(doc: &crate::types::Document, ids: &[&str]) -> Vec<f32> {
    ids.iter().map(|id| rect(doc, id).y).collect()
}

#[test]
fn balance_parses_with_wrap_keywords_and_line_count_is_a_positive_integer() {
    use crate::types::FlexWrap;
    assert_eq!(FlexWrap::parse("balance"), Some(FlexWrap::Balance));
    assert_eq!(FlexWrap::parse("balance wrap"), Some(FlexWrap::Balance));
    assert_eq!(FlexWrap::parse("WRAP-REVERSE balance"), Some(FlexWrap::BalanceReverse));
    assert_eq!(FlexWrap::parse("nowrap balance"), None);
    assert_eq!(FlexWrap::parse("wrap wrap-reverse"), None);
    let mut doc = load("<!doctype html><div id=a style='flex-wrap:wrap;flex-wrap:balance;flex-line-count:3'></div>\
        <div id=b style='flex-wrap:balance;flex-wrap:wrap nowrap;flex-line-count:3;flex-line-count:0'></div>\
        <div id=c style='flex-flow:balance column wrap-reverse'></div>");
    let a = doc.get_element_by_id("a").unwrap();
    let b = doc.get_element_by_id("b").unwrap();
    let c = doc.get_element_by_id("c").unwrap();
    assert_eq!(doc.computed_style_property(a, "flex-wrap"), "balance");
    assert_eq!(doc.computed_style_property(a, "flex-line-count"), "3");
    assert_eq!(doc.computed_style_property(b, "flex-wrap"), "balance");
    assert_eq!(doc.computed_style_property(b, "flex-line-count"), "3");
    assert_eq!(doc.computed_style_property(c, "flex-wrap"), "wrap-reverse balance");
}

/// WPT `balance-001`: four 25px items that wrap 3+1 balance as 2+2.
#[test]
fn balance_evens_out_the_lines() {
    let doc = load("<!doctype html><style>body{margin:0;width:120px}\
        #f{display:flex;flex-wrap:balance;padding:10px;gap:10px}#f>div{width:25px;height:25px}</style>\
        <div id=f><div id=a></div><div id=b></div><div id=c></div><div id=d></div></div>");
    assert_eq!(ys(&doc, &["a", "b", "c", "d"]), vec![10.0, 10.0, 45.0, 45.0]);
}

/// WPT `balance-complex` / `balance-start-bias-*`: least squared error,
/// ties broken by the most items on the earliest lines; a zero-size item
/// never shares an overflowing item's line (`balance-zero-size`).
#[test]
fn balance_minimises_squared_error_and_biases_ties_to_the_start() {
    let counts = crate::layout::flex::balance_flex_lines(&[25.0; 4], &[], 10.0, 100.0, 2).unwrap();
    assert_eq!(counts, vec![2, 2]);
    let counts = crate::layout::flex::balance_flex_lines(&[25.0; 5], &[], 10.0, 100.0, 2).unwrap();
    assert_eq!(counts, vec![3, 2]);
    let counts = crate::layout::flex::balance_flex_lines(&[150.0, 0.0], &[], 0.0, 100.0, 2).unwrap();
    assert_eq!(counts, vec![1, 1]);
    // Greedy collection needs five lines for these (WPT `balance-005`).
    let counts = crate::layout::flex::balance_flex_lines(&[20.0, 20.0, 20.0, 20.0, 100.0, 20.0, 20.0, 20.0, 10.0, 70.0],
        &[], 10.0, 100.0, 5).unwrap();
    assert_eq!(counts.iter().sum::<usize>(), 10);
    assert_eq!(counts.len(), 5);
    // Fewer lines than greedy collection needs cannot fit.
    assert!(crate::layout::flex::balance_flex_lines(&[20.0, 20.0, 20.0, 20.0, 100.0, 20.0, 20.0, 20.0, 10.0, 70.0],
        &[], 10.0, 100.0, 4).is_none());
}

/// WPT `balance-min-line-count-001/002` and `balance-line-count-intrinsic-*`:
/// `flex-line-count` sets a minimum line count, and with an indefinite main
/// size (an inline-flex row's max-content width, an auto-height column) the
/// lines are as long as the shortest possible longest line.
#[test]
fn flex_line_count_sets_the_minimum_line_count_and_intrinsic_size() {
    let doc = load("<!doctype html><style>body{margin:0}i{display:block;width:50px;height:50px}\
        b{display:block;width:40px;height:40px}</style>\
        <div id=f style='display:flex;width:200px;flex-wrap:balance;flex-line-count:2'><i id=a></i><i></i><i id=c></i><i></i></div>\
        <div id=g style='display:inline-flex;gap:20px;flex-wrap:balance;flex-line-count:2;height:100px'>\
        <b style='width:100px'></b><b style='width:30px'></b><b style='width:30px'></b></div><br>\
        <div id=h style='display:inline-flex;gap:20px;flex-direction:column;flex-wrap:balance;flex-line-count:2'>\
        <b></b><b></b><b></b></div>");
    assert_eq!(rect(&doc, "c").y - rect(&doc, "a").y, 50.0);
    assert_eq!(rect(&doc, "f").h, 100.0);
    assert_eq!(rect(&doc, "g").w, 100.0);
    let h = rect(&doc, "h");
    assert_eq!((h.w, h.h), (100.0, 100.0));
}
