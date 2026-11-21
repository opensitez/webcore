//! Constructed `CSSStyleSheet`s and `adoptedStyleSheets` (CSSOM §6.1.2):
//! a constructed sheet is one engine object (`Document::constructed_sheets`)
//! that shadow roots adopt by id.

use crate::renderer::Renderer;
use crate::types::{Document, ShadowMode};

fn page(html: &str) -> (Renderer, Document) {
    let mut renderer = Renderer::new();
    let doc = renderer.load_html_vp(html, 300.0, 200.0);
    (renderer, doc)
}

fn shadow_span(doc: &mut Document, host_id: &str) -> (u32, u32) {
    let host = doc.get_element_by_id(host_id).unwrap();
    let root = doc.attach_shadow(host, ShadowMode::Open).unwrap();
    let span = doc.create_element("span");
    doc.append_child(root, span);
    let text = doc.create_text_node("x");
    doc.append_child(span, text);
    (root, span)
}

fn color(renderer: &mut Renderer, doc: &mut Document, id: u32) -> String {
    doc.update_computed_style(renderer.layout_engine());
    doc.computed_style_property_current(id, "color")
}

/// Assigning `adoptedStyleSheets` replaces the set: the sheet dropped from
/// the list stops applying (the old setter appended the new sheet's text
/// to the scoped sheet, so both kept applying).
#[test]
fn replacing_adopted_style_sheets_removes_the_old_rules() {
    let (mut renderer, mut doc) = page("<div id=h></div>");
    let (root, span) = shadow_span(&mut doc, "h");
    let red = doc.create_constructed_sheet(None);
    doc.replace_constructed_sheet(red, "span { color: rgb(255, 0, 0) }");
    let wide = doc.create_constructed_sheet(None);
    doc.replace_constructed_sheet(wide, "span { letter-spacing: 3px }");
    doc.set_shadow_adopted_stylesheets(root, vec![red]);
    assert_eq!(color(&mut renderer, &mut doc, span), "rgb(255, 0, 0)");
    doc.set_shadow_adopted_stylesheets(root, vec![wide]);
    assert_eq!(doc.shadow_adopted_stylesheets(root), vec![wide]);
    assert_ne!(color(&mut renderer, &mut doc, span), "rgb(255, 0, 0)", "the replaced sheet still applies");
    assert_eq!(doc.computed_style_property_current(span, "letter-spacing"), "3px");
    doc.set_shadow_adopted_stylesheets(root, Vec::new());
    doc.update_computed_style(renderer.layout_engine());
    assert_ne!(doc.computed_style_property_current(span, "letter-spacing"), "3px");
}

#[test]
fn replacing_shadow_markup_preserves_the_adopted_sheet_and_keeps_it_last() {
    let (mut renderer, mut doc) = page("<div id=h></div>");
    let (root, old_span) = shadow_span(&mut doc, "h");
    let host = doc.get_element_by_id("h").unwrap();
    let sheet = doc.create_constructed_sheet(None);
    doc.replace_constructed_sheet(sheet, "span { color: rgb(0, 128, 0) }");
    doc.set_shadow_adopted_stylesheets(root, vec![sheet]);
    assert_eq!(color(&mut renderer, &mut doc, old_span), "rgb(0, 128, 0)");

    assert!(doc.set_shadow_inner_html(host,
        "<style>span { color: red; letter-spacing: 2px }</style><span id=first>one</span>"));
    let first = doc.shadow_query_selector(host, "#first").unwrap();
    assert_eq!(doc.shadow_adopted_stylesheets(root), vec![sheet]);
    assert_eq!(color(&mut renderer, &mut doc, first), "rgb(0, 128, 0)");
    assert_eq!(doc.computed_style_property_current(first, "letter-spacing"), "2px");

    assert!(doc.set_shadow_inner_html(host, "<span id=second>two</span>"));
    let second = doc.shadow_query_selector(host, "#second").unwrap();
    assert_eq!(color(&mut renderer, &mut doc, second), "rgb(0, 128, 0)");
    assert_ne!(doc.computed_style_property_current(second, "letter-spacing"), "2px");
    doc.replace_constructed_sheet(sheet, "span { color: rgb(0, 0, 255) }");
    assert_eq!(color(&mut renderer, &mut doc, second), "rgb(0, 0, 255)");
}

/// A rule inserted into an adopted sheet restyles the tree, and so do
/// `replaceSync`, `deleteRule` and the disabled flag.
#[test]
fn editing_an_adopted_sheet_restyles_the_tree() {
    let (mut renderer, mut doc) = page("<div id=h></div>");
    let (root, span) = shadow_span(&mut doc, "h");
    let sheet = doc.create_constructed_sheet(None);
    doc.set_shadow_adopted_stylesheets(root, vec![sheet]);
    let before = color(&mut renderer, &mut doc, span);
    assert_eq!(doc.constructed_sheet_insert_rule(sheet, "span { color: rgb(0, 128, 0) }", 0), Ok(0));
    assert_ne!(before, "rgb(0, 128, 0)");
    assert_eq!(color(&mut renderer, &mut doc, span), "rgb(0, 128, 0)");
    assert_eq!(doc.constructed_sheet_rules(sheet).len(), 1);
    doc.set_constructed_sheet_disabled(sheet, true);
    assert_eq!(color(&mut renderer, &mut doc, span), before);
    doc.set_constructed_sheet_disabled(sheet, false);
    doc.replace_constructed_sheet(sheet, "span { color: rgb(0, 0, 255) }");
    assert_eq!(color(&mut renderer, &mut doc, span), "rgb(0, 0, 255)");
    doc.constructed_sheet_delete_rule(sheet, 0).unwrap();
    assert_eq!(color(&mut renderer, &mut doc, span), before);
}

/// One sheet adopted by two shadow roots: an edit reaches both.
#[test]
fn one_sheet_in_two_roots_updates_both() {
    let (mut renderer, mut doc) = page("<div id=a></div><div id=b></div>");
    let (root_a, span_a) = shadow_span(&mut doc, "a");
    let (root_b, span_b) = shadow_span(&mut doc, "b");
    let sheet = doc.create_constructed_sheet(None);
    doc.replace_constructed_sheet(sheet, "span { color: rgb(255, 0, 0) }");
    doc.set_shadow_adopted_stylesheets(root_a, vec![sheet]);
    doc.set_shadow_adopted_stylesheets(root_b, vec![sheet]);
    assert_eq!(color(&mut renderer, &mut doc, span_a), "rgb(255, 0, 0)");
    assert_eq!(doc.computed_style_property_current(span_b, "color"), "rgb(255, 0, 0)");
    doc.replace_constructed_sheet(sheet, "span { color: rgb(0, 128, 0) }");
    assert_eq!(color(&mut renderer, &mut doc, span_a), "rgb(0, 128, 0)");
    assert_eq!(doc.computed_style_property_current(span_b, "color"), "rgb(0, 128, 0)");
}

/// The aggregate's observable parts, without the hash-ordered maps.
fn aggregate_fingerprint(doc: &Document) -> String {
    let sheet = &doc.stylesheet;
    let mut keyframes: Vec<_> = sheet.keyframes.iter().map(|(name, stops)| format!("{name}{stops:?}")).collect();
    keyframes.sort();
    format!("{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{keyframes:?}", sheet.rules, sheet.font_faces, sheet.counter_styles,
        sheet.layer_order, sheet.statement_rules, sheet.cssom_groups)
}

const DOC_PAGE: &str = "<style>#t { color: rgb(255, 0, 0) } @keyframes k { to { opacity: 0 } }</style>\
    <style media='(min-width: 1px)'>@font-face { font-family: f; src: local(x) }</style><p id=t>x</p>";

/// A document with no adopted sheets builds the same aggregate as before
/// `document.adoptedStyleSheets` existed: constructing a sheet, or adopting
/// one and then emptying the list, leaves no trace in it.
#[test]
fn document_aggregate_without_adopted_sheets_is_unchanged() {
    let (_r1, mut plain) = page(DOC_PAGE);
    plain.rebuild_author_aggregate_from_sources();
    let expected = aggregate_fingerprint(&plain);
    let (_r2, mut doc) = page(DOC_PAGE);
    let sheet = doc.create_constructed_sheet(None);
    doc.replace_constructed_sheet(sheet, "#t { color: rgb(0, 128, 0) } p { margin: 3px }");
    doc.set_document_adopted_stylesheets(Vec::new());
    doc.rebuild_author_aggregate_from_sources();
    assert_eq!(aggregate_fingerprint(&doc), expected, "a constructed sheet that is not adopted");
    doc.set_document_adopted_stylesheets(vec![sheet]);
    assert_ne!(aggregate_fingerprint(&doc), expected);
    doc.set_document_adopted_stylesheets(Vec::new());
    assert_eq!(aggregate_fingerprint(&doc), expected, "adopted, then dropped");
}

/// `document.adoptedStyleSheets` cascade after the document's own sheets
/// (CSSOM §6.1), and an edit to an adopted sheet restyles the document.
#[test]
fn document_adopted_sheets_follow_author_sheets_and_restyle() {
    let (mut renderer, mut doc) = page(DOC_PAGE);
    let t = doc.get_element_by_id("t").unwrap();
    let sheet = doc.create_constructed_sheet(None);
    doc.replace_constructed_sheet(sheet, "#t { color: rgb(0, 128, 0) }");
    assert_eq!(color(&mut renderer, &mut doc, t), "rgb(255, 0, 0)", "not adopted yet");
    doc.set_document_adopted_stylesheets(vec![sheet]);
    assert_eq!(doc.document_adopted_stylesheets(), vec![sheet]);
    assert_eq!(color(&mut renderer, &mut doc, t), "rgb(0, 128, 0)", "adopted sheets come last");
    doc.replace_constructed_sheet(sheet, "#t { color: rgb(0, 0, 255) }");
    assert_eq!(color(&mut renderer, &mut doc, t), "rgb(0, 0, 255)");
    doc.set_constructed_sheet_disabled(sheet, true);
    assert_eq!(color(&mut renderer, &mut doc, t), "rgb(255, 0, 0)");
    doc.set_constructed_sheet_disabled(sheet, false);
    doc.constructed_sheet_insert_rule(sheet, "#t { letter-spacing: 2px }", 1).unwrap();
    assert_eq!(color(&mut renderer, &mut doc, t), "rgb(0, 0, 255)");
    assert_eq!(doc.computed_style_property_current(t, "letter-spacing"), "2px");
    // `document.styleSheets` lists only the document's own sheets.
    assert_eq!(doc.style_sheet_list().len(), 2);
    doc.set_document_adopted_stylesheets(Vec::new());
    assert_eq!(color(&mut renderer, &mut doc, t), "rgb(255, 0, 0)");
}

/// A CSSOM edit to a document sheet lands in that sheet, before the
/// adopted tail: the adopted rule still wins, and the new rule applies.
#[test]
fn document_sheet_edit_with_adopted_tail_keeps_order() {
    let (mut renderer, mut doc) = page(DOC_PAGE);
    let t = doc.get_element_by_id("t").unwrap();
    let sheet = doc.create_constructed_sheet(None);
    doc.replace_constructed_sheet(sheet, "#t { color: rgb(0, 128, 0) }");
    doc.set_document_adopted_stylesheets(vec![sheet]);
    assert!(doc.sheet_set_rule_property(0, 0, "color", "rgb(0, 0, 255)", ""));
    doc.sheet_insert_rule(0, "#t { word-spacing: 5px }", 0).unwrap();
    assert_eq!(color(&mut renderer, &mut doc, t), "rgb(0, 128, 0)", "the adopted rule must stay last");
    assert_eq!(doc.computed_style_property_current(t, "word-spacing"), "5px");
    assert_eq!(doc.sheet_css_rules(0).map(|rules| rules.len()), Some(3));
}
