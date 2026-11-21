//! Selectors-4 `:nth-child()`/`:nth-last-child()` across shadow trees and
//! state changes: Rust ports of the WPT `css/selectors/invalidation`
//! reftests the probe's script replay cannot run (`nth-child-in-shadow-root`,
//! `nth-last-child-in-shadow-root`, `nth-child-of-pseudo-class`,
//! `nth-last-child-of-pseudo-class`).

use crate::types::{CustomElement, Document};

const GREEN: &str = "rgb(0, 128, 0)";
const RED: &str = "rgb(255, 0, 0)";

const SHADOW_STYLE: &str = "<style>:nth-child(odd){color:green} :nth-child(even){color:red}\
    :nth-last-child(odd of div){outline:1px solid} :nth-last-child(2){font-weight:700}</style>";

fn shadow_doc(content: &str) -> (Document, u32) {
    let doc = crate::html::parse_html(&format!(
        r#"<div id="host"><template shadowrootmode="open">{content}{SHADOW_STYLE}</template></div>"#));
    let host = doc.get_element_by_id("host").unwrap();
    (doc, host)
}

fn color(doc: &mut Document, id: u32) -> String {
    doc.computed_style_property(id, "color")
}

fn shadow_states(doc: &mut Document, host: u32) -> Vec<(String, bool)> {
    let divs: Vec<u32> = doc.shadow_children(host).into_iter()
        .filter(|&id| doc.tag_name(id) == Some("div")).collect();
    divs.into_iter().map(|id| (color(doc, id), doc.computed_style_property(id, "outline-style") == "solid"))
        .collect()
}

/// `nth-child-in-shadow-root`/`nth-last-child-in-shadow-root`: siblings are
/// counted inside the shadow tree (the `<style>` counts, the host's light
/// children do not), and rewriting the tree with a new first child recounts.
/// `Document::insert_before` cannot insert into a shadow root (shadow trees
/// live only in the render tree), so the WPT mutation is a content rewrite.
#[test]
fn nth_child_and_nth_last_child_count_shadow_tree_siblings() {
    let (mut doc, host) = shadow_doc("<div>Should be red</div>");
    let (g, r) = (GREEN.to_string(), RED.to_string());
    // Children: div, style. The div is child 1 and, of divs, last 1.
    assert_eq!(shadow_states(&mut doc, host), [(g.clone(), true)]);
    let div = doc.shadow_children(host)[0];
    assert_eq!(doc.computed_style_property(div, "font-weight"), "700", "the shadow <style> is its next sibling");
    doc.set_shadow_inner_html(host, &format!("<div>Should be green</div><div>Should be red</div>{SHADOW_STYLE}"));
    assert_eq!(shadow_states(&mut doc, host), [(g.clone(), false), (r.clone(), true)]);
    doc.set_shadow_inner_html(host, &format!("<div></div><div></div><div></div>{SHADOW_STYLE}"));
    assert_eq!(shadow_states(&mut doc, host), [(g.clone(), true), (r, false), (g, true)]);
}

struct MyElement;
impl CustomElement for MyElement {}

fn defined_doc(pseudo: &str) -> Document {
    crate::html::parse_html(&format!(r#"<style>p:{pseudo}(odd of :defined){{color:green}}</style><div>
        <not-defined>Ignored</not-defined><not-defined>Ignored</not-defined>
        <p id=p1>Not ignored</p><my-element>Selectively ignored</my-element>
        <p id=p2>Not ignored</p><p id=p3>Not ignored</p><p id=p4>Not ignored</p>
        <not-defined>Ignored</not-defined></div>"#))
}

fn greens(doc: &mut Document) -> Vec<bool> {
    ["p1", "p2", "p3", "p4"].iter().map(|name| {
        let id = doc.get_element_by_id(name).unwrap();
        color(doc, id) == GREEN
    }).collect()
}

#[test]
fn nth_child_of_defined_recounts_when_an_element_is_defined() {
    let mut doc = defined_doc("nth-child");
    // Defined: p1 p2 p3 p4 (the undefined custom elements are skipped).
    assert_eq!(greens(&mut doc), [true, false, true, false]);
    doc.define_custom_element("my-element", MyElement).unwrap();
    // Defined: p1 my-element p2 p3 p4.
    assert_eq!(greens(&mut doc), [true, true, false, true]);
}

#[test]
fn nth_last_child_of_defined_recounts_when_an_element_is_defined() {
    let mut doc = defined_doc("nth-last-child");
    // From the end: p4 p3 p2 p1.
    assert_eq!(greens(&mut doc), [false, true, false, true]);
    doc.define_custom_element("my-element", MyElement).unwrap();
    // From the end: p4 p3 p2 my-element p1.
    assert_eq!(greens(&mut doc), [true, true, false, true]);
}

/// Keeping a shadow root's `<style>` as a tree child must not leak it into
/// the document: a light-DOM span keeps the default colour after parsing,
/// a streamed load and a stylesheet rebuild, while the shadow span is red.
#[test]
fn shadow_style_children_stay_scoped_to_their_tree() {
    let html = r#"<span id=l>light</span><div id=host><template shadowrootmode=open>
        <style>span{color:rgb(255, 0, 0)}</style><span id=s>shadow</span></template></div>"#;
    let check = |doc: &mut Document, label: &str| {
        let light = doc.get_element_by_id("l").unwrap();
        assert_eq!(color(doc, light), "rgb(0, 0, 0)", "{label}: light span");
        let host = doc.get_element_by_id("host").unwrap();
        let shadow_span = doc.shadow_children(host).into_iter()
            .find(|&id| doc.tag_name(id) == Some("span")).unwrap();
        assert_eq!(color(doc, shadow_span), RED, "{label}: shadow span");
    };
    let mut parsed = crate::html::parse_html(html);
    check(&mut parsed, "parsed");
    let mut renderer = crate::Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false));
    let mut loaded = renderer.load_html(html, 400.0);
    check(&mut loaded, "loaded");
    let style = loaded.create_element("style");
    let text = loaded.create_text_node("div{margin:0}");
    loaded.append_child(style, text);
    let body = loaded.query_selector("body").unwrap();
    loaded.append_child(body, style);
    check(&mut loaded, "after a light <style> rebuild");
}

/// A shadow tree written through `innerHTML` keeps a leading `<style>` as
/// its first child too, so it counts as a sibling.
#[test]
fn shadow_inner_html_keeps_a_leading_style_as_a_child() {
    let (mut doc, host) = shadow_doc("<div></div>");
    doc.set_shadow_inner_html(host, &format!("{SHADOW_STYLE}<div></div>"));
    let tags: Vec<String> = doc.shadow_children(host).into_iter()
        .map(|id| doc.tag_name(id).unwrap_or_default().to_string()).collect();
    assert_eq!(tags, ["style", "div"]);
    let div = doc.shadow_children(host)[1];
    assert_eq!(color(&mut doc, div), RED, "child 2");
}
