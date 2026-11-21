//! Highlight pseudo styles must not nest their ancestors' highlight styles.
//!
//! A `::highlight()`/`::selection` style is built over a clone of its
//! element's style, which carries the parent's highlight list. Kept, each
//! level held the level above, and comparing two equal parents (the style
//! cache's `same_parent`) walked `names^depth` styles: css-tricks.com, with
//! about 40 universal `::highlight(name)` rules, froze the load for minutes.

use crate::types::{ComputedStyle, WebCore};

const NAMES: [&str; 8] = ["comment", "keyword", "string", "operator", "tag", "selector", "number", "type"];

/// The styles a derived `PartialEq` on `style` visits when no pointer is
/// shared, counted up to `cap`.
fn visited_styles(style: &ComputedStyle, cap: usize, seen: &mut usize) {
    *seen += 1;
    if *seen >= cap { return; }
    let nested = [&style.before_style, &style.after_style, &style.selection_style, &style.placeholder_style,
        &style.marker_style, &style.backdrop_style, &style.file_selector_button_style,
        &style.details_content_style, &style.spelling_error_style, &style.grammar_error_style,
        &style.first_line_style, &style.first_letter_style, &style.rare().position_try_chosen];
    for nested in nested.into_iter().flatten() { visited_styles(nested, cap, seen); }
    for (_, highlight) in style.rare().highlight_styles.iter().flat_map(|list| list.iter()) {
        visited_styles(highlight, cap, seen);
    }
    if let Some(visited) = &style.visited_style { visited_styles(visited, cap, seen); }
}

fn css() -> String {
    let mut css = String::from("::selection{background:yellow}::target-text{background:orange}\
        :root{--c:#123}::highlight(*){background-color:pink}");
    for name in NAMES { css.push_str(&format!("::highlight({name}){{color:var(--c)}}")); }
    css
}

fn body(depth: usize) -> String {
    // Two identical chains: the second's elements meet the first's parents,
    // equal by value and distinct by pointer at every level.
    let chain = |id: &str| {
        let mut html = String::new();
        for level in 0..depth { html.push_str(&format!("<div class=l{}>", level % 3)); }
        html.push_str(&format!("<span id={id}>text</span><a href=#x>link</a>"));
        for _ in 0..depth { html.push_str("</div>"); }
        html
    };
    format!("<body>{}{}</body>", chain("a"), chain("b"))
}

fn deepest<'a>(node: &'a WebCore, id: &str) -> Option<&'a WebCore> {
    if node.attributes.get("id").is_some_and(|value| value == id) { return Some(node); }
    node.children.iter().find_map(|child| deepest(child, id))
}

/// Each highlight style holds no highlight styles of its own, so what a style
/// comparison can visit stays a constant per element, whatever the depth.
#[test]
fn highlight_styles_do_not_nest_ancestor_highlights() {
    let doc = crate::parse_html(&body(40));
    let mut sheet = crate::css::Stylesheet::default();
    sheet.parse_and_add_author(&css());
    sheet.rebuild_index();
    let mut root = doc.root.clone();
    let hover = std::collections::HashSet::new();
    use crate::css::cascade::style_cache::counts;
    counts::take();
    counts::take_parent_checks();
    crate::css::apply_cascade_vp_hover_target_url_with_active(&mut root, &sheet, None,
        ComputedStyle::INITIAL_FONT_SIZE_PX, 800.0, 600.0, 0, false, &hover, 0, "", 0);
    let [_, _, equal, unequal] = counts::take_parent_checks();
    let looked = counts::take();
    let span = deepest(&root, "b").expect("deepest span");
    let highlights = span.style.rare().highlight_styles.clone().expect("the span has highlight styles");
    assert!(highlights.len() > NAMES.len(), "named and universal highlights: {}", highlights.len());
    fn check(node: &WebCore, elements: &mut usize) {
        if node.is_element() {
            *elements += 1;
            for (_, highlight) in node.style.rare().highlight_styles.iter().flat_map(|list| list.iter()) {
                assert!(!crate::css::cascade::highlight::holds_nested_highlights(highlight),
                    "<{}> highlight style nests highlight styles", node.tag);
            }
            if let Some(selection) = &node.style.selection_style {
                assert!(!crate::css::cascade::highlight::holds_nested_highlights(selection),
                    "<{}> ::selection nests highlight styles", node.tag);
            }
        }
        for child in node.children.iter() { check(child, elements); }
    }
    let mut elements = 0;
    check(&root, &mut elements);
    // Element, its highlights and ::selection, its visited variant's: bounded
    // by the number of names, not by the depth (before: names^depth).
    let bound = 4 * (NAMES.len() + 4);
    let mut seen = 0;
    visited_styles(&span.style, 1_000_000, &mut seen);
    assert!(seen <= bound, "a comparison of the deepest span visits {seen} styles (bound {bound})");
    // Full parent comparisons per element stay within one cache bucket.
    assert!(equal + unequal <= 8 * elements,
        "{equal} equal + {unequal} unequal full parent comparisons for {elements} elements ({looked:?})");
}

/// A deep page with many highlight rules settles: frame updates stop
/// reporting changes after a bounded number of passes.
#[test]
fn a_deep_highlight_page_settles_in_bounded_frame_updates() {
    let mut frame = crate::frame::EngineFrame::new(crate::html::parse_html(
        &format!("<!doctype html><style>{}</style>{}", css(), body(40))), 800.0, 600.0);
    let start = std::time::Instant::now();
    let mut passes = 0;
    while frame.update_frame() {
        passes += 1;
        assert!(passes <= 6, "the frame keeps changing after {passes} updates");
    }
    assert!(!frame.update_frame(), "a settled frame stays settled");
    // Generous for a debug build; before the fix this did not finish.
    assert!(start.elapsed().as_secs() < 60, "settling took {:?}", start.elapsed());
}
