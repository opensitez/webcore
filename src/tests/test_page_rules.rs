//! `@page` selector grammar and page-context cascade (css-page-3 §3, §5, §7).

use crate::css::page::{parse_page_selector_list, PageInfo, PageOrientation, DEFAULT_PAGE_SIZE};
use crate::css::Stylesheet;

#[test]
fn page_selector_grammar_follows_css_page_3() {
    for (prelude, expected) in [
        ("", Some("")),
        (":first", Some(":first")),
        (":FIRST", Some(":first")),
        ("foo", Some("foo")),
        ("\\66oo", Some("foo")),
        ("--x", Some("--x")),
        ("auto", Some("auto")),
        // The spec allows several pseudo-classes and selector lists; Chrome drops these.
        ("foo:first:left", Some("foo:first:left")),
        (":first, :left", Some(":first, :left")),
        ("Named:left:FIRST:blank:first,:right:blank", Some("Named:left:first:blank:first, :right:blank")),
        ("foo :first", None),
        (": first", None),
        (":bogus", None),
        ("foo,", None),
        ("a b", None),
        ("1a", None),
        (":first :left", None),
    ] {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add(&format!("@page {prelude} {{ margin: 1in }}"));
        assert_eq!(sheet.page_rules.first().map(|rule| rule.selector.as_str()), expected, "{prelude:?}");
    }
    assert_eq!(parse_page_selector_list("foo:first").unwrap()[0].specificity(), (1, 1, 0));
    assert_eq!(parse_page_selector_list(":left:first:blank").unwrap()[0].specificity(), (0, 2, 1));
}

#[test]
fn page_size_grammar_matches_chrome() {
    use crate::css::page::parse_page_size;
    let mm = 96.0 / 25.4;
    let a4 = (210.0 * mm, 297.0 * mm);
    for (value, expected) in [
        ("A4", Some(a4)),
        ("a4 landscape", Some((a4.1, a4.0))),
        ("landscape a4", Some((a4.1, a4.0))),
        ("portrait", Some(DEFAULT_PAGE_SIZE)),
        ("landscape", Some((DEFAULT_PAGE_SIZE.1, DEFAULT_PAGE_SIZE.0))),
        ("8.5in 11in", Some((816.0, 1056.0))),
        ("10cm", Some((10.0 * 10.0 * mm, 10.0 * 10.0 * mm))),
        ("1em 2em", Some((16.0, 32.0))),
        ("0px", Some((0.0, 0.0))),
        ("auto", Some(DEFAULT_PAGE_SIZE)),
        ("ledger", Some((1056.0, 1632.0))),
        ("-1px", None),
        ("A4 A4", None),
        ("landscape portrait", None),
        ("A4 auto", None),
        ("auto landscape", None),
        ("50%", None),
    ] {
        let size = parse_page_size(value);
        match (size, expected) {
            (Some(size), Some(expected)) => {
                assert!((size.0 - expected.0).abs() < 0.01 && (size.1 - expected.1).abs() < 0.01,
                    "{value}: {size:?} != {expected:?}");
            }
            (size, expected) => assert_eq!(size, expected, "{value}"),
        }
    }
}

#[test]
fn page_context_cascades_by_page_selector_specificity() {
    let mut sheet = Stylesheet::default();
    sheet.parse_and_add(
        "@page :first { margin-top: 3in }
         @page { size: A5; margin: 1in 2in; page-orientation: rotate-left }
         @page :left { margin-left: 10% }
         @page chapter { size: 400px 500px }
         @page :first { margin-right: 5px !important }
         @page { margin-right: 7px; size: bogus }",
    );
    let first = sheet.resolve_page(&PageInfo::nth(0, false));
    assert!(!PageInfo::nth(0, false).left, "an LTR document starts on a right page");
    // :first outranks the universal rule even though it comes first.
    assert_eq!(first.margin, [288.0, 5.0, 96.0, 192.0]);
    assert_eq!(first.orientation, PageOrientation::RotateLeft);
    let a5 = (148.0 * 96.0 / 25.4, 210.0 * 96.0 / 25.4);
    assert!((first.width - a5.0).abs() < 0.01 && (first.height - a5.1).abs() < 0.01,
        "an invalid later size does not override a valid one");
    let second = sheet.resolve_page(&PageInfo::nth(1, false));
    assert!((second.margin[3] - a5.0 * 0.1).abs() < 0.01, "horizontal percentages use the page width");
    assert_eq!(second.margin[1], 7.0);
    let chapter = sheet.resolve_page(&PageInfo { name: Some("chapter"), ..PageInfo::nth(2, false) });
    assert_eq!((chapter.width, chapter.height), (400.0, 500.0));
    assert!(PageInfo::nth(0, true).left, "an RTL document starts on a left page");
}

/// `size` and the `margin` shorthand take `<length>`s, so a math function with
/// inner spaces is one component value, not several words.
#[test]
fn page_size_and_margin_accept_math_functions() {
    use crate::css::page::parse_page_size;
    let size = parse_page_size("calc(8in + 0.5in) 11in").expect("calc() width");
    assert!((size.0 - 816.0).abs() < 0.01 && (size.1 - 1056.0).abs() < 0.01, "{size:?}");
    let size = parse_page_size("calc(1in + 1in)").expect("single calc()");
    assert!((size.0 - 192.0).abs() < 0.01 && (size.1 - 192.0).abs() < 0.01, "{size:?}");
    assert_eq!(parse_page_size("calc(1in + 1in) 2in 3in"), None);
    let mut sheet = Stylesheet::default();
    sheet.parse_and_add("@page { size: 400px 500px; margin: calc(1in - 0.5in) max(10px, 2px) }");
    let page = sheet.resolve_page(&PageInfo::nth(0, false));
    let want = [48.0, 10.0, 48.0, 10.0];
    assert!(page.margin.iter().zip(want).all(|(got, want)| (got - want).abs() < 0.01), "{:?}", page.margin);
}

/// css-page-3 §5.1 `page: auto | <custom-ident>` (accept/reject and case
/// match a Chrome 155 probe: `Foo` keeps its case, `none` is a name,
/// `default` and strings are invalid, and the property is not inherited).
#[test]
fn page_property_parses_computes_and_is_not_inherited() {
    use crate::css::page::parse_page_property;
    assert_eq!(parse_page_property("auto"), Some(None));
    assert_eq!(parse_page_property("AUTO"), Some(None));
    assert_eq!(parse_page_property("Foo"), Some(Some("Foo".into())));
    assert_eq!(parse_page_property("none"), Some(Some("none".into())));
    assert_eq!(parse_page_property("\\66 oo"), Some(Some("foo".into())));
    for invalid in ["default", "foo bar", "1x", "\"foo\"", ""] {
        assert_eq!(parse_page_property(invalid), None, "{invalid}");
    }
    let mut doc = crate::html::parse_html("<style>#p { page: Wide } #q { page: wide; page: default }</style>\
        <div id=p><span id=c></span></div><div id=q></div>");
    for (id, expected) in [("p", "Wide"), ("c", "auto"), ("q", "wide")] {
        let node = doc.get_element_by_id(id).unwrap();
        assert_eq!(doc.computed_style_property(node, "page"), expected, "{id}");
    }
    assert!(crate::css::supports_condition_matches("(page: foo)"));
    assert!(!crate::css::supports_condition_matches("(page: default)"));
}

/// css-page-3 §5.1.1: a box's start/end page values come from its first and
/// last in-flow block children, and differing values between siblings force
/// a break that starts a page of the later sibling's name. Named `@page`
/// rules then resolve that page's box.
#[test]
fn page_names_propagate_through_the_root_flow() {
    let doc = crate::html::parse_html("<style>@page wide { size: 800px 400px } .w { page: wide }\
        .n { page: narrow } .f { float: left; page: other }</style><body>\
        <div class=w><p id=a>a</p></div><div id=b class=w>b</div><div id=c>c</div>\
        <div id=n class=n><div class=f>x</div><p id=d>d</p></div><section id=e><p class=w>e</p></section></body>");
    let flow = doc.named_page_flow();
    assert_eq!(flow.first.as_deref(), Some("wide"), "the first box's start page value names the first page");
    let id = |name: &str| doc.get_element_by_id(name).unwrap();
    let names: Vec<(u32, Option<&str>)> = flow.breaks.iter().map(|(node, name)| (*node, name.as_deref())).collect();
    // `#b` continues the wide page, `#c` (auto, parent unnamed) starts an
    // unnamed one, the narrow box (the float does not count) starts narrow,
    // and `<section>` starts wide because its first child is wide.
    let narrow = id("n");
    assert_eq!(names, vec![(id("c"), None), (narrow, Some("narrow")), (id("e"), Some("wide"))]);
    let page = doc.resolve_named_page(0, flow.first.as_deref());
    assert_eq!((page.width, page.height), (800.0, 400.0));
    let unnamed = doc.resolve_named_page(1, None);
    assert_eq!((unnamed.width, unnamed.height), DEFAULT_PAGE_SIZE);
}

/// css-page-3 §5.1.1 with css-break-4 §3.1: flex items, grid items, table
/// row groups and rows sit at class A break points, so their `page` values
/// propagate like block-level siblings'; cells, columns and absolutely
/// positioned items do not.
#[test]
fn page_names_propagate_through_grid_and_table_items_not_flex_items() {
    let doc = crate::html::parse_html("<style>.w { page: wide } .n { page: narrow }\
        .f { display: flex } .g { display: grid } .a { position: absolute; page: never }</style><body>\
        <div class=f><p id=a class=w>a</p><p id=b>b</p><p class=a>x</p></div>\
        <div id=grid class=g><div id=c class=n>c</div><div id=d class=n>d</div></div>\
        <table id=table><colgroup class=w><col class=w></colgroup><tbody><tr id=r1><td class=w>1</td></tr>\
        <tr id=r2 class=w><td>2</td></tr></tbody><tfoot id=foot class=n><tr><td>3</td></tr></tfoot></table>\
        <div id=e>e</div></body>");
    let flow = doc.named_page_flow();
    let id = |name: &str| doc.get_element_by_id(name).unwrap();
    // Flex items' names neither propagate to the container nor break
    // between items (WPT `page-name-flex-001`..`004`, with Chrome).
    assert_eq!(flow.first.as_deref(), None, "a flex item does not name the first page");
    let names: Vec<(u32, Option<&str>)> = flow.breaks.iter().map(|(node, name)| (*node, name.as_deref())).collect();
    // The grid starts a narrow page with its first item (`#d` continues it);
    // the table starts an unnamed one with `#r1` (a cell's name is not a
    // break point; the column group is skipped), `#r2` a wide one, the
    // footer a narrow one and `#e` an unnamed one.
    assert_eq!(names, vec![(id("grid"), Some("narrow")), (id("table"), None),
        (id("r2"), Some("wide")), (id("foot"), Some("narrow")), (id("e"), None)]);
    let _ = (id("a"), id("b"));
}

/// css-display-3 §2.5: a `display: contents` element's children take its
/// place in the box tree, so they carry page names into the block flow.
#[test]
fn page_names_look_through_display_contents() {
    let doc = crate::html::parse_html("<style>.w { page: wide } .c { display: contents }</style><body>\
        <div class=c><div class=c><p id=a class=w>a</p></div><p id=b>b</p></div><div id=d class=c style='page: narrow'><p id=e>e</p></div></body>");
    let flow = doc.named_page_flow();
    let id = |name: &str| doc.get_element_by_id(name).unwrap();
    assert_eq!(flow.first.as_deref(), Some("wide"), "the first in-flow block through two contents wrappers");
    let names: Vec<(u32, Option<&str>)> = flow.breaks.iter().map(|(node, name)| (*node, name.as_deref())).collect();
    // `#b` starts an unnamed page. `page` applies to boxes, and a `display:
    // contents` element has none, so `#d`'s name is not a page of its own
    // and `#e` continues the unnamed page.
    assert_eq!(names, vec![(id("b"), None)]);
    let _ = id("d");
}
