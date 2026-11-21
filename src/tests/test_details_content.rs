//! `::details-content` slot box (css-pseudo-4 §6, HTML §15.3.8).
//!
//! Expected numbers are Chrome 155 on the same markup (body margin 0,
//! `summary{display:block;height:20px}`, 20px content lines).
use crate::layout::LayoutEngine;
use crate::types::*;
use crate::{Document, parse_html};

const STYLE: &str = "<style>body{margin:0;font:16px/20px sans-serif}\
    summary{display:block;height:20px}p{margin:0;height:20px}\
    .box::details-content{border:2px solid red;padding:5px}\
    .none::details-content{display:none}</style>";

fn laid_out(body: &str) -> (Document, LayoutEngine) {
    let mut doc = parse_html(&format!("{STYLE}{body}"));
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 800.0);
    (doc, engine)
}

fn rect(doc: &Document, id: &str) -> Rect {
    doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().layout.border_rect
}

#[test]
fn closed_details_keeps_the_slot_box_border_and_padding() {
    // Chrome: 34px tall (20px summary + 2×2 border + 2×5 padding); the
    // content is skipped by the slot's `content-visibility: hidden`.
    let (doc, _) = laid_out("<details id=d class=box><summary>S</summary><p id=p>content</p></details>");
    assert_eq!(rect(&doc, "d").h, 34.0);
    let p = doc.get_node(doc.get_element_by_id("p").unwrap()).unwrap();
    assert_eq!(p.used_display(), Display::None);
}

#[test]
fn open_details_lays_content_inside_the_slot_box() {
    // Chrome: 54px tall, the paragraph at (7, 27).
    let (doc, _) = laid_out("<details id=d class=box open><summary>S</summary><p id=p>content</p></details>");
    assert_eq!(rect(&doc, "d").h, 54.0);
    let p = rect(&doc, "p");
    assert_eq!((p.x, p.y, p.h), (7.0, 27.0, 20.0));
    assert_eq!(p.w, 800.0 - 14.0);
}

#[test]
fn display_none_slot_hides_open_content() {
    let (doc, _) = laid_out("<details id=d class=none open><summary>S</summary><p id=p>content</p></details>");
    assert_eq!(rect(&doc, "d").h, 20.0);
    let p = doc.get_node(doc.get_element_by_id("p").unwrap()).unwrap();
    assert_eq!(p.used_display(), Display::None);
}

#[test]
fn slot_box_follows_open_toggles_and_dom_mutation() {
    let (mut doc, mut engine) = laid_out("<details id=d class=box><summary>S</summary><p id=p>content</p></details>");
    let details = doc.get_element_by_id("d").unwrap();
    doc.set_attribute(details, "open", "");
    engine.layout(&mut doc, 800.0);
    assert_eq!(rect(&doc, "d").h, 54.0);
    assert_eq!((rect(&doc, "p").x, rect(&doc, "p").y), (7.0, 27.0));

    // An appended child lands inside the box, after the paragraph.
    let q = doc.create_element("p");
    doc.set_attribute(q, "id", "q");
    doc.append_child(details, q);
    engine.layout(&mut doc, 800.0);
    assert_eq!(rect(&doc, "d").h, 74.0);
    assert_eq!((rect(&doc, "q").x, rect(&doc, "q").y), (7.0, 47.0));
    // The DOM is unchanged by the box: the paragraph's parent is the details.
    let p = doc.get_element_by_id("p").unwrap();
    assert_eq!(doc.parent_node(p), details);
    assert_eq!(doc.query_selector_all("details > p").len(), 2);

    doc.remove_attribute(details, "open");
    engine.layout(&mut doc, 800.0);
    assert_eq!(rect(&doc, "d").h, 34.0);
}

#[test]
fn a_hit_in_the_slot_padding_targets_the_details() {
    // Chrome: `elementFromPoint(3, 23)` → the details.
    let (doc, _) = laid_out("<details id=d class=box open><summary>S</summary><p id=p>content</p></details>");
    let details = doc.get_element_by_id("d").unwrap();
    assert_eq!(doc.element_from_point(3.0, 23.0), Some(details));
    assert_eq!(doc.element_from_point(20.0, 30.0), doc.get_element_by_id("p"));
}

#[test]
fn flex_details_makes_the_slot_one_flex_item() {
    // Chrome: in `details{display:flex}` the summary and the slot box are the
    // two flex items, so the content starts after the summary plus 3px.
    let (doc, _) = laid_out("<style>#d{display:flex}#d::details-content{padding:3px}</style>\
        <details id=d open><summary id=s>S</summary><div id=a>x</div><div id=b>y</div></details>");
    let summary = rect(&doc, "s");
    let a = rect(&doc, "a");
    let b = rect(&doc, "b");
    assert_eq!(a.x, summary.x + summary.w + 3.0);
    assert_eq!(b.x, a.x, "both divs stack in the one slot box");
    assert_eq!(b.y, a.y + a.h);
}

#[test]
fn details_without_a_slot_rule_still_has_the_ua_box() {
    // The UA sheet's `details::details-content { display: block }` gives
    // every details the slot box (HTML §15.3.8); a block details lays out
    // exactly as without it.
    let (doc, _) = laid_out("<details id=d open><summary>S</summary><p id=p>content</p></details>");
    let d = doc.get_node(doc.get_element_by_id("d").unwrap()).unwrap();
    assert_eq!(d.children.iter().filter(|child| child.layout.details_content_box).count(), 1);
    assert_eq!((rect(&doc, "p").x, rect(&doc, "p").y), (0.0, 20.0));
}

#[test]
fn cssom_reads_the_ua_slot_display_and_closed_content_visibility() {
    // Chrome 155: `block`, and `hidden` while closed, `visible` when open.
    let (mut doc, _) = laid_out("<details id=a><summary>S</summary>x</details>\
        <details id=b open><summary>S</summary>x</details>");
    let (a, b) = (doc.get_element_by_id("a").unwrap(), doc.get_element_by_id("b").unwrap());
    assert_eq!(doc.computed_style_pseudo_property(a, "::details-content", "display"), "block");
    assert_eq!(doc.computed_style_pseudo_property(a, "::details-content", "content-visibility"), "hidden");
    assert_eq!(doc.computed_style_pseudo_property(b, "::details-content", "content-visibility"), "visible");
}

// ── details r1 (2026-11-19): UA rules, own pseudos, nested pseudos, and
// inheritance through the content slot (HTML §15.3.8, css-pseudo-4 §11).

fn node<'a>(doc: &'a Document, id: &str) -> &'a WebCore {
    doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap()
}

#[test]
fn ua_summary_and_slot_rules_match_html() {
    // Chrome 155: `list-item 0`, `inside`, and the slot reads block /
    // hidden (closed) / visible (open) without author rules.
    let (mut doc, _) = laid_out("<details id=a><summary id=s>S</summary>x</details>\
        <details id=b open><summary>S</summary>x</details>");
    let s = doc.get_element_by_id("s").unwrap();
    assert_eq!(doc.computed_style_property(s, "counter-increment"), "list-item 0");
    assert_eq!(doc.computed_style_property(s, "list-style-position"), "inside");
    let (a, b) = (doc.get_element_by_id("a").unwrap(), doc.get_element_by_id("b").unwrap());
    assert_eq!(doc.computed_style_pseudo_property(b, "::details-content", "display"), "block");
    assert_eq!(doc.computed_style_pseudo_property(a, "::details-content", "content-visibility"), "hidden");
    assert_eq!(doc.computed_style_pseudo_property(b, "::details-content", "content-visibility"), "visible");
}

#[test]
fn author_content_visibility_visible_shows_a_closed_details() {
    // WPT details-pseudo-elements-002: the author rule beats the UA's.
    let (doc, _) = laid_out("<style>#d::details-content{content-visibility:visible}</style>\
        <details id=d><summary>S</summary><p id=p>content</p></details>");
    assert_eq!(rect(&doc, "d").h, 40.0);
    assert_eq!(rect(&doc, "p").y, 20.0);
}

#[test]
fn closed_details_keeps_its_own_before_and_after() {
    // WPT details-before / details-after: the details' own pseudo boxes are
    // outside both slots, so a closed details still shows them.
    let (doc, _) = laid_out("<style>#d::before{content:'B';display:block;height:10px}\
        #d::after{content:'A';display:block;height:10px}</style>\
        <details id=d><summary>S</summary><p>hidden</p></details>");
    assert_eq!(rect(&doc, "d").h, 40.0);
    let d = node(&doc, "d");
    assert_eq!(d.children.first().map(|c| c.tag.as_str()), Some("::before"));
    assert_eq!(d.children.last().map(|c| c.tag.as_str()), Some("::after"));
    assert!(d.children.iter().all(|c| !c.layout.details_content_box || !c.children.iter().any(|g| g.tag.starts_with("::"))));
}

#[test]
fn inline_details_lays_its_content_out_as_one_block() {
    // WPT details-summary-display-inline-002: the slot is `display: block`,
    // so the content of an inline details starts on its own line.
    let (doc, _) = laid_out("<div style='width:400px'>X <details id=d open style='display:inline'>\
        <summary style='display:inline'>S</summary><span id=t>content</span></details></div>");
    // Chrome 155: the span at (0, 21), on the line after `X S`; the slot box
    // starts at y 20 (the span's own offset in the line depends on the font).
    let t = rect(&doc, "t");
    assert_eq!(t.x, 0.0);
    assert!((20.0..23.0).contains(&t.y), "{}", t.y);
    let slot = node(&doc, "d").children.iter().find(|c| c.layout.details_content_box).unwrap();
    assert_eq!(slot.layout.border_rect.y, 20.0);
}

#[test]
fn details_content_pseudo_parsing_follows_css_pseudo_4() {
    use crate::css::parser::supports_condition_matches as supports;
    for ok in ["selector(::details-content)", "selector(::details-content::before)",
        "selector(::details-content::first-line)", "selector(::details-content:hover)",
        "selector(input::details-content::before)"] {
        assert!(supports(ok), "{ok}");
    }
    for bad in ["selector(::details-content:nth-of-type(slot))", "selector(::details-content::part(a))",
        "selector(::details-content::before::after)"] {
        assert!(!supports(bad), "{bad}");
    }
}

#[test]
fn details_content_before_and_after_read_the_details_attributes() {
    // WPT details-content-pseudo-attr: `attr()` reads the details.
    let (doc, _) = laid_out("<style>::details-content::before{content:attr(data-b)}\
        ::details-content::after{content:attr(data-a);color:green}\
        ::details-content::first-letter{font-size:2em}</style>\
        <details id=d open data-b='[b]' data-a='[a]'>text</details>");
    let slot = node(&doc, "d").style.details_content_style.clone().unwrap();
    assert_eq!(slot.before_content, "[b]");
    assert_eq!(slot.after_content, "[a]");
    assert!(slot.first_letter_style.is_some());
    assert!(slot.first_line_style.is_none());
    // The slot box carries them, so layout generates them.
    let d = node(&doc, "d");
    let slot_box = d.children.iter().find(|c| c.layout.details_content_box).unwrap();
    assert_eq!(slot_box.style.before_content, "[b]");
}

#[test]
fn slotted_content_inherits_from_details_content() {
    // Chrome 155: `color` on `::details-content` reaches the content, not the
    // summary (WPT css-shadow slotted-details-content).
    let (doc, _) = laid_out("<style>#d{color:blue}#d::details-content{color:green}</style>\
        <details id=d open><summary id=s>S</summary><p id=p>content</p></details>");
    let green = node(&doc, "d").style.details_content_style.as_ref().unwrap().text.color;
    assert_eq!(node(&doc, "p").style.text.color, green);
    assert_eq!(node(&doc, "s").style.text.color, node(&doc, "d").style.text.color);
    assert_ne!(node(&doc, "s").style.text.color, green);
}

#[test]
fn slot_inheritance_after_restyle_matches_a_fresh_cascade() {
    // Every cascade walk (full, incremental, container) must agree: change
    // the details' inherited `color` and which `::details-content` rule
    // matches, toggle `open`, and compare with a fresh document.
    const SHEET: &str = "<style>.g::details-content{color:green;font-size:30px}\
        #d{color:blue}</style>";
    let (mut doc, mut engine) = laid_out(&format!("{SHEET}<details id=d open><summary id=s>S</summary>\
        <p id=p>content <b id=b>bold</b></p></details>"));
    let details = doc.get_element_by_id("d").unwrap();
    doc.set_attribute(details, "class", "g");
    engine.layout(&mut doc, 800.0);
    doc.set_style_property(details, "color", "red");
    engine.layout(&mut doc, 800.0);
    doc.remove_attribute(details, "open");
    engine.layout(&mut doc, 800.0);
    doc.set_attribute(details, "open", "");
    engine.layout(&mut doc, 800.0);
    let (fresh, _) = laid_out(&format!("{SHEET}<details id=d open class=g style='color:red'>\
        <summary id=s>S</summary><p id=p>content <b id=b>bold</b></p></details>"));
    for id in ["s", "p", "b"] {
        let (a, b) = (&node(&doc, id).style, &node(&fresh, id).style);
        assert_eq!(a.text.color, b.text.color, "{id} color");
        assert_eq!(a.font.font_size, b.font.font_size, "{id} font-size");
    }
    assert_eq!(rect(&doc, "p"), rect(&fresh, "p"));
    assert_ne!(node(&fresh, "p").style.text.color, node(&fresh, "s").style.text.color);
}

#[test]
fn first_letter_inherits_from_first_line() {
    // css-pseudo-4 §3.1.1: the letter sits in the first line; its own
    // declarations still win over what it inherits from `::first-line`.
    let (doc, _) = laid_out("<style>#a::first-line{font-weight:bold;color:red}\
        #a::first-letter{font-size:2em;color:green}</style><div id=a>The text</div>");
    let style = &node(&doc, "a").style;
    let (line, letter) = (style.first_line_style.as_ref().unwrap(), style.first_letter_style.as_ref().unwrap());
    assert_eq!(letter.font.font_weight, line.font.font_weight);
    assert_ne!(letter.font.font_weight, style.font.font_weight);
    assert_ne!(letter.text.color, line.text.color, "first-letter's own colour wins");
}

#[test]
fn details_content_first_letter_inherits_from_its_first_line() {
    // WPT details-pseudo-elements-005.
    let (doc, _) = laid_out("<style>::details-content::first-line{font-weight:bold}\
        ::details-content::first-letter{font-size:2em}</style><details id=d open>text</details>");
    let slot = node(&doc, "d").style.details_content_style.clone().unwrap();
    let (line, letter) = (slot.first_line_style.as_ref().unwrap(), slot.first_letter_style.as_ref().unwrap());
    assert_eq!(letter.font.font_weight, line.font.font_weight);
    assert_ne!(letter.font.font_weight, slot.font.font_weight);
}

#[test]
fn slotted_details_content_colours_the_projected_text() {
    // WPT css-shadow slotted-details-content: `::slotted(*)::details-content`
    // reaches the details' text through the slot style.
    let mut doc = parse_html("<div id=host><details open>green text</details></div>");
    let host = doc.get_element_by_id("host").unwrap();
    doc.attach_shadow(host, ShadowMode::Open);
    doc.set_shadow_inner_html(host, "<style>::slotted(*)::details-content{color:rgb(0,128,0)}</style><slot id=s></slot>");
    LayoutEngine::new().layout(&mut doc, 800.0);
    fn text_color(node: &WebCore) -> Option<Color> {
        if node.is_text_node() && node.text.contains("green") { return Some(node.style.text.color); }
        node.children.iter().find_map(text_color)
    }
    let slot = doc.shadow_query_selector(host, "#s").unwrap();
    assert_eq!(text_color(doc.find_webcore(slot).unwrap()), Some(Color::rgb(0, 128, 0)));
}


/// WPT `details-summary-display-inline-002`, first container (Chrome 155 with
/// Ahem: the slot at (8, 48) 110 wide, its `XX XXXX` on two lines). A
/// relayout's block-in-inline item collection used to clear the slot box's
/// lines like an anonymous paragraph's, so the reused slot painted its text
/// as one overflowing line.
#[test]
fn inline_details_slot_keeps_its_lines_through_a_relayout() {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    let _ = fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf"));
    let mut renderer = crate::Renderer::from_font_system(fonts);
    let doc = renderer.load_html_vp("<!DOCTYPE html><style>:root{font:20px/1 Ahem}body{margin:0}\
        .c{border:3px solid gray;margin:5px;width:max-content;max-width:5.5em}summary{list-style-type:none}</style>\
        <div class=c id=c1>X <details id=d1 style=\"display:inline\" open><summary style=\"display:inline\">XX XX XX</summary>\n\
        XX XXXX\n</details></div>", 800.0, 600.0);
    assert_eq!(rect(&doc, "c1"), Rect::new(5.0, 5.0, 116.0, 86.0));
    let slot = node(&doc, "d1").children.iter().find(|c| c.layout.details_content_box).unwrap();
    assert_eq!(slot.layout.border_rect, Rect::new(8.0, 48.0, 110.0, 40.0));
    assert_eq!(slot.layout.line_cache.len(), 2);
}
