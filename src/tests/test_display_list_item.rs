//! `display` values whose `list-item` keyword or `ruby` inner type has no
//! `Display` variant of its own: `inline list-item`, `flow-root list-item`,
//! `inline flow-root list-item` and `block ruby` (css-display-3 §2.3, §2.7;
//! css-lists-3 §2, §3.5). Expectations from WPT `display-valid.html` and a
//! Chrome 155 probe.

use crate::html::parse_html;
use crate::layout::LayoutEngine;
use crate::types::*;

fn laid_out(html: &str) -> Document {
    let mut doc = parse_html(html);
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 600.0);
    doc
}

fn text_of(node: &WebCore) -> String {
    // A marker keeps its generated text on itself.
    node.text.clone() + &node.children.iter().map(text_of).collect::<String>()
}

fn marker(doc: &Document, id: &str) -> Option<WebCore> {
    let node = doc.find_webcore(doc.get_element_by_id(id).unwrap()).unwrap();
    node.children.iter().find(|child| child.tag == "::marker").cloned()
}

#[test]
fn list_item_keyword_combinations_compute_and_blockify_like_chrome() {
    let mut doc = parse_html(r#"<style>
        #a { display: list-item inline } #b { display: list-item flow-root } #c { display: inline flow-root list-item }
        #d { display: ruby block } .f { float: left }
        </style><div id=a></div><div id=b></div><div id=c></div><div id=d></div>
        <div id=fa class=f style="display: inline list-item"></div>
        <div id=fc class=f style="display: inline flow-root list-item"></div>
        <div id=fr class=f style="display: ruby"></div><div id=fb class=f style="display: block ruby"></div>"#);
    for (name, expected) in [("a", "inline list-item"), ("b", "flow-root list-item"),
        ("c", "inline flow-root list-item"), ("d", "block ruby"), ("fa", "list-item"),
        ("fc", "flow-root list-item"), ("fr", "block ruby"), ("fb", "block ruby")] {
        let id = doc.get_element_by_id(name).unwrap();
        assert_eq!(doc.computed_style_property(id, "display"), expected, "{name}");
    }
    let style = |doc: &Document, name: &str| doc.get_box_by_id(doc.get_element_by_id(name).unwrap()).unwrap().style.clone();
    assert!(style(&doc, "a").is_list_item());
    assert_eq!(style(&doc, "a").box_.display, Display::Inline);
    assert_eq!(style(&doc, "a").used_list_style_position(), ListStylePosition::Inside,
        "css-lists-3 §3.5: an inline list item's outside marker is inside");
    assert_eq!(style(&doc, "a").text.list_style_position, ListStylePosition::Outside,
        "the computed value keeps outside");
    assert_eq!(style(&doc, "b").box_.display, Display::FlowRoot);
    assert_eq!(style(&doc, "b").used_list_style_position(), ListStylePosition::Outside);
    assert_eq!(style(&doc, "c").box_.display, Display::InlineBlock);
    assert!(style(&doc, "d").is_block_ruby());
    // A later plain value drops the keyword.
    let id = doc.get_element_by_id("a").unwrap();
    doc.set_style_property(id, "display", "inline");
    assert_eq!(doc.computed_style_property(id, "display"), "inline");
    assert!(!style(&doc, "a").is_list_item());
    // `style()` and inheritance carry the keyword.
    doc.set_style_property(id, "display", "inline list-item");
    assert_eq!(doc.computed_style_property(id, "display"), "inline list-item");
    assert_eq!(doc.get_style_property(id, "display").as_deref(), Some("inline list-item"));
}

#[test]
fn inline_list_items_number_and_place_their_marker_inside() {
    let doc = laid_out(r#"<!doctype html><style>body{margin:0;font:16px/20px monospace}
        ol{margin:0;padding:0} li{display:inline list-item} .r{display:inline flow-root list-item}
        </style><ol><li id=a>A</li><li id=b>B</li><li id=c class=r>C</li></ol>"#);
    let a = marker(&doc, "a").expect("inline list item generates a marker");
    let b = marker(&doc, "b").expect("second inline list item generates a marker");
    assert_eq!(text_of(&a).trim(), "1.");
    assert_eq!(text_of(&b).trim(), "2.");
    // Inside: the marker is an in-flow inline box at the item's start.
    assert_eq!(a.style.box_.position, Position::Static);
    let li = doc.get_bounding_client_rect(doc.get_element_by_id("a").unwrap()).unwrap();
    assert!(a.layout.border_rect.x >= li.x - 0.5, "marker {:?} inside item {li:?}", a.layout.border_rect);
    // `inline flow-root list-item` keeps an outside marker: an out-of-flow
    // `::marker` box (since highlight r2) left of its border box.
    let c = marker(&doc, "c").expect("outside text markers are marker boxes");
    assert_eq!(c.style.box_.position, Position::Absolute);
    let item = doc.get_bounding_client_rect(doc.get_element_by_id("c").unwrap()).unwrap();
    let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 600.0, 200.0);
    let painted = crate::tests::test_marker_text::painted_marker_runs(&doc.root, &list).into_iter()
        .find_map(|(text, x)| (text.trim() == "3.").then_some(x))
        .expect("the third item paints its counter");
    // The outside marker's text lies before the item's start edge.
    assert!(painted <= item.x + 0.5 && c.layout.margin_rect.right() <= item.x + 0.5,
        "outside marker at {painted} ({:?}) vs item {item:?}", c.layout.margin_rect);
}

/// css-ruby-1 §2.1: `block ruby` (and a floated, so blockified, `ruby`) pairs
/// each annotation with its base, stacking it over the base (Chrome 155
/// screenshot of the same markup).
#[test]
fn block_ruby_pairs_annotations_with_their_bases() {
    let doc = laid_out(r#"<!doctype html><style>body{margin:0;font:20px/1.5 sans-serif} rt{font-size:10px}
        #b{display:block ruby;width:300px} #f{float:left}</style>
        <span id=s>漢字</span><div id=b>漢<rt id=k>kan</rt>字<rt>ji</rt></div>
        <ruby id=f>漢<rt>kan</rt>字<rt>ji</rt></ruby>"#);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    let bases = rect("s").w;
    // Known gap: shrink-to-fit sizing of a floated ruby still counts its
    // annotations as advance (60px here, Chrome 40px); only layout pairs them.
    assert!(rect("f").w >= bases - 1.0, "floated ruby {:?} vs bases {bases}", rect("f"));
    // The first annotation sits over the first base, above the line's text.
    let block = rect("b");
    let annotation = rect("k");
    assert!(annotation.x < block.x + bases / 2.0, "annotation {annotation:?} over the first base");
    assert!(annotation.y < block.y + 10.0, "annotation {annotation:?} stacked at the top of {block:?}");
}
