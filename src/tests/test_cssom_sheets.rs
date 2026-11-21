//! Per-sheet CSSOM (`dom/cssom_sheets.rs`): `document.styleSheets` in tree
//! order with `ownerNode`, rule-list edits on one sheet, and edits that
//! survive an aggregate rebuild. Also the parser-inserted head `<style>`'s
//! text node and the modal `<dialog>` UA geometry (HTML §15.3.3).

use crate::types::Document;

fn rules(doc: &Document) -> Vec<String> {
    doc.style_sheet_css_rules(0).unwrap()
}

fn count(doc: &Document, needle: &str) -> usize {
    rules(doc).iter().filter(|rule| rule.contains(needle)).count()
}

/// The aggregate a full rebuild from the slot sources gives: a live
/// document must already equal it after any edit.
fn assert_matches_rebuild(doc: &Document) {
    let mut oracle = doc.clone();
    oracle.rebuild_author_aggregate_from_sources();
    assert_eq!(rules(doc), rules(&oracle), "the live aggregate equals a rebuild from the sources");
}

fn add_style(doc: &mut Document, css: &str) -> u32 {
    let style = doc.create_element("style");
    doc.set_text_content(style, css);
    let head = doc.head().unwrap();
    doc.append_child(head, style);
    doc.sync_dynamic_style_sheets();
    style
}

/// The legacy aggregate `insertRule` wrote only the aggregate, so adding a
/// second `<style>` (which rebuilds the aggregate) dropped the rule. It is
/// now written into the owning sheet too: one copy before and after.
#[test]
fn aggregate_insert_rule_survives_a_rebuild_exactly_once() {
    let mut doc = crate::html::parse_html("<style>p { color: red; }</style><p id=p>x</p>");
    let total = rules(&doc).len();
    assert_eq!(doc.insert_style_sheet_rule(0, "p { color: green; }", total), Ok(total));
    assert_eq!(count(&doc, "green"), 1);
    assert_matches_rebuild(&doc);
    add_style(&mut doc, "b { color: blue; }");
    assert_eq!(count(&doc, "green"), 1, "one copy after the rebuild: {:?}", rules(&doc));
    assert_eq!(count(&doc, "blue"), 1);
    let red = rules(&doc).iter().position(|rule| rule.contains("red")).unwrap();
    let green = rules(&doc).iter().position(|rule| rule.contains("green")).unwrap();
    let blue = rules(&doc).iter().position(|rule| rule.contains("blue")).unwrap();
    assert!(red < green && green < blue, "the inserted rule stays in the first sheet");
    // A doctype-style full rebuild again.
    doc.rebuild_author_aggregate_from_sources();
    assert_eq!(count(&doc, "green"), 1);
}

/// Delete, `selectorText` and `style.setProperty` edits made through the
/// aggregate view survive a media-flip rebuild.
#[test]
fn aggregate_edits_survive_a_media_flip_rebuild() {
    let mut doc = crate::html::parse_html("<style>p { color: red; } i { color: olive; }</style>\
        <style media='(min-width: 600px)'>s { color: navy; }</style><p>x</p>");
    let p = rules(&doc).iter().position(|rule| rule.starts_with("p {") && rule.contains("red")).unwrap();
    assert!(doc.set_style_sheet_rule_selector_text(0, p, "p, q"));
    assert!(doc.set_style_sheet_rule_property(0, p, "margin-top", "3px", ""));
    let olive = rules(&doc).iter().position(|rule| rule.contains("olive")).unwrap();
    assert_eq!(doc.delete_style_sheet_rule(0, olive), Ok(()));
    assert_matches_rebuild(&doc);
    doc.reevaluate_stylesheet_media(800.0, 600.0);
    doc.reevaluate_stylesheet_media(400.0, 600.0);
    let after = rules(&doc);
    assert!(after.iter().any(|rule| rule.starts_with("p, q {") && rule.contains("margin-top: 3px")), "{after:?}");
    assert_eq!(count(&doc, "olive"), 0);
}

/// `document.styleSheets` lists one sheet per owner in tree order (a
/// `<template>`'s `<style>` has none), `ownerNode` names the element, and
/// `insertRule` on the second sheet lands after the first sheet's rules in
/// the cascade and persists across a rebuild.
#[test]
fn style_sheets_are_per_owner_and_edits_persist() {
    let mut doc = crate::html::parse_html("<head><style id=a>p { color: red; }</style></head>\
        <body><template><style>x { color: black; }</style></template>\
        <style id=b media='print'>p { color: gray; }</style><style id=c>p { color: blue; }</style><p id=p>x</p></body>");
    let list = doc.style_sheet_list();
    let owners: Vec<u32> = list.iter().map(|entry| entry.owner.unwrap()).collect();
    let ids = ["a", "b", "c"].map(|name| doc.get_element_by_id(name).unwrap());
    assert_eq!(owners, ids, "tree order, media-inactive sheet included");
    assert_eq!(list[1].media, "print");
    assert_eq!(doc.style_sheet_index_for_owner(ids[2]), Some(2));
    assert_eq!(doc.style_sheet_owner_node(0), Some(ids[0]));
    assert_eq!(doc.sheet_css_rules(2).unwrap(), vec!["p { color: blue; }".to_string()]);

    assert_eq!(doc.sheet_insert_rule(2, "p { color: green; }", 1), Ok(1));
    assert_eq!(doc.sheet_css_rules(2).unwrap().len(), 2);
    let all = rules(&doc);
    let blue = all.iter().position(|rule| rule.contains("blue")).unwrap();
    assert_eq!(all[blue + 1], "p { color: green; }");
    assert_matches_rebuild(&doc);
    // The inactive sheet is edited without touching the aggregate.
    assert_eq!(doc.sheet_insert_rule(1, "q { color: gray; }", 0), Ok(0));
    assert_eq!(doc.sheet_css_rules(1).unwrap().len(), 2);
    assert_eq!(count(&doc, "gray"), 0);
    // A `<style>` appended to the head comes second in tree order, though
    // its slot (and its cascade position) is last.
    let purple = add_style(&mut doc, "b { color: purple; }");
    assert_eq!(doc.style_sheet_index_for_owner(purple), Some(1));
    assert_eq!(doc.style_sheet_list().len(), 4);
    assert_eq!(doc.sheet_css_rules(3).unwrap()[1], "p { color: green; }");
    assert_eq!(doc.sheet_css_rules(2).unwrap().len(), 2);
    assert_eq!(count(&doc, "green"), 1);

    assert!(doc.sheet_set_rule_selector_text(3, 1, "em"));
    assert!(doc.sheet_set_rule_property(3, 1, "color", "lime", "important"));
    assert_eq!(doc.sheet_rule_property(3, 1, "color"), Some(("lime".to_string(), true)));
    assert_eq!(doc.sheet_remove_rule_property(3, 1, "color").as_deref(), Some("lime"));
    assert_eq!(doc.sheet_delete_rule(3, 0), Ok(()));
    assert_eq!(doc.sheet_css_rules(3).unwrap(), vec!["em { }".to_string()]);
    assert_eq!(count(&doc, "blue"), 0);
    assert_matches_rebuild(&doc);
    assert_eq!(doc.sheet_delete_rule(3, 5), Err("IndexSizeError".to_string()));
}

/// A new `<style>` text is a new sheet: the old sheet's edits go with it.
#[test]
fn replacing_style_text_discards_the_old_sheets_edits() {
    let mut doc = crate::html::parse_html("<style id=s>p { color: red; }</style><p>x</p>");
    assert_eq!(doc.sheet_insert_rule(0, "p { color: green; }", 1), Ok(1));
    let style = doc.get_element_by_id("s").unwrap();
    doc.set_text_content(style, "p { color: blue; }");
    doc.sync_dynamic_style_sheets();
    assert_eq!(doc.sheet_css_rules(0).unwrap(), vec!["p { color: blue; }".to_string()]);
    assert_eq!(count(&doc, "green"), 0);
    // A removed `<style>`'s sheet leaves `document.styleSheets`.
    doc.remove_child(style);
    doc.sync_dynamic_style_sheets();
    assert!(doc.style_sheet_list().is_empty());
}

/// `CSSCounterStyleRule` setters through the document-wide helper and the
/// per-sheet one both persist across a rebuild.
#[test]
fn counter_style_edits_persist_across_a_rebuild() {
    let mut doc = crate::html::parse_html("<style>@counter-style a { system: cyclic; symbols: A; }</style>\
        <style>@counter-style b { system: cyclic; symbols: B; }</style><ol><li>x</li></ol>");
    assert_eq!(doc.with_counter_style_rule(1, |rule| rule.set_descriptor("symbols", "Z")), Some(true));
    assert_eq!(doc.with_sheet_counter_style_rule(0, 0, |rule| rule.set_counter_style_name("renamed")), Some(true));
    doc.rebuild_author_aggregate_from_sources();
    let names: Vec<String> = doc.counter_style_rules().iter().map(|rule| rule.counter_style_name()).collect();
    assert_eq!(names, ["renamed", "b"]);
    assert_eq!(doc.counter_style_rules()[1].descriptor("symbols"), "Z");
    assert_eq!(doc.sheet_counter_style_rule(1, 0).unwrap().descriptor("symbols"), "Z");
}

/// HTML §13.2.6.4.4: a head `<style>`'s CSS is its text child, so
/// `textContent` and `firstChild` see it and serialization writes it once;
/// a head `<title>` keeps its unstripped text, `document.title` the
/// stripped one.
#[test]
fn head_style_and_title_text_are_text_children() {
    let doc = crate::html::parse_html("<html><head><style id=s>p > b { color: red }</style>\
        <title id=t>  Hi  </title></head><body></body></html>");
    let style = doc.get_element_by_id("s").unwrap();
    assert_eq!(doc.text_content(style), "p > b { color: red }");
    assert!(doc.first_child(style).is_some());
    let title = doc.get_element_by_id("t").unwrap();
    assert_eq!(doc.text_content(title), "  Hi  ");
    assert_eq!(doc.title(), "Hi");
    let head = doc.outer_html(doc.head().unwrap());
    assert_eq!(head.matches("p > b { color: red }").count(), 1, "{head}");
    // The parser's sheet still applies and the owner is known.
    assert_eq!(doc.style_sheet_index_for_owner(style), Some(0));
}

/// HTML §15.3.3 `dialog:modal`: `inset-block: 0` with the auto margins
/// centres a modal in the viewport and `max-height: calc(100% - 6px - 2em)`
/// caps a tall one at the viewport (Chrome 155: a 56px modal at y 338.5 of
/// 733, a tall one 0..733).
#[test]
fn a_modal_dialog_is_centred_and_capped_by_the_viewport() {
    let doc = crate::html::parse_html("<style>body { margin: 0 }</style>\
        <dialog id=d>hi</dialog><dialog id=t><div style='height: 2000px'></div></dialog>");
    let mut frame = crate::frame::EngineFrame::new(doc, 800.0, 600.0);
    frame.update_frame();
    let short = frame.doc.get_element_by_id("d").unwrap();
    frame.doc.show_dialog(short, true);
    for _ in 0..3 { frame.update_frame(); }
    let rect = frame.doc.get_box_by_id(short).unwrap().layout.border_rect;
    assert!(rect.h > 0.0 && (rect.y - (600.0 - rect.h) / 2.0).abs() < 1.0, "centred: {rect:?}");
    assert_eq!(frame.doc.computed_style_property(short, "overflow-y"), "auto");
    frame.doc.close_dialog(short);
    let tall = frame.doc.get_element_by_id("t").unwrap();
    frame.doc.show_dialog(tall, true);
    for _ in 0..3 { frame.update_frame(); }
    let rect = frame.doc.get_box_by_id(tall).unwrap().layout.border_rect;
    assert!(rect.y.abs() < 0.5 && (rect.h - 600.0).abs() < 0.5, "capped at the viewport: {rect:?}");
}

/// `CSSKeyframesRule.cssText` and `cssRules` keep the keyframe blocks as
/// written: Chrome 155's exact strings for a key list, `from`/`TO`, a
/// dropped `!important` declaration, a quoted name and an empty rule.
#[test]
fn keyframes_css_text_matches_chrome() {
    let mut sheet = crate::css::Stylesheet::default();
    sheet.parse_and_add_author("@keyframes k { from { opacity: 0 } 50%, 75% { color: red; transform: translateX(10px) } \
        TO { opacity: 1 !important; top: 1px } } @keyframes \"q\" { 0% { margin: 1px 2px } } @keyframes e { }");
    assert_eq!(sheet.css_rules(), [
        "@keyframes k { \n  0% { opacity: 0; }\n  50%, 75% { color: red; transform: translateX(10px); }\n  100% { top: 1px; }\n}",
        "@keyframes q { \n  0% { margin: 1px 2px; }\n}",
        "@keyframes e { \n}",
    ]);
    assert_eq!(sheet.keyframe_rules[0].css_rules()[1], "50%, 75% { color: red; transform: translateX(10px); }");
}

/// A body `<style>` made visible (`style { display: block }`) renders its text:
/// the never-rendered style sharing of its text child does not apply.
#[test]
fn a_displayed_style_element_renders_its_text() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<html><head></head><body>\
        <style id=s>style { display: block; color: rgb(0, 128, 0) }</style></body></html>", 400.0);
    let style = doc.get_element_by_id("s").unwrap();
    let rect = doc.get_box_by_id(style).unwrap().layout.border_rect;
    assert!(rect.h > 0.0, "the displayed style element has a line: {rect:?}");
    let text = doc.get_box_by_id(style).unwrap().children.iter().find(|child| child.tag == "#text").unwrap();
    assert_eq!(text.style.box_.display, crate::types::Display::Inline);
    assert!(!std::sync::Arc::ptr_eq(&text.style, &doc.get_box_by_id(style).unwrap().style));
}

/// A hidden head `<style>`/`<title>` text child shares its element's
/// style: no ComputedStyle of its own (test_memory's demo record).
#[test]
fn hidden_raw_text_children_share_the_element_style() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<html><head><title id=t>T</title><style id=s>p { color: red }</style></head>\
        <body><p>x</p></body></html>", 400.0);
    for name in ["s", "t"] {
        let node = doc.get_box_by_id(doc.get_element_by_id(name).unwrap()).unwrap();
        assert!(std::sync::Arc::ptr_eq(&node.children[0].style, &node.style), "{name}");
    }
}

fn color(doc: &mut Document, id: &str) -> String {
    let node = doc.get_element_by_id(id).unwrap();
    doc.computed_style_property(node, "color")
}

/// cssom-1 §6.1 disabled flag: a disabled sheet stays in
/// `document.styleSheets` (and keeps its rules) but leaves the cascade;
/// enabling it again restores it. Setting the current value is a no-op
/// (no rebuild, nothing dirtied).
#[test]
fn a_disabled_sheet_leaves_the_cascade_and_comes_back() {
    let mut doc = crate::html::parse_html("<style>p { color: rgb(255, 0, 0); }</style>\
        <style>p { background-color: rgb(0, 0, 255); }</style><p id=p>x</p>");
    assert_eq!(color(&mut doc, "p"), "rgb(255, 0, 0)");
    assert!(!doc.style_sheet_disabled(0));
    doc.set_style_sheet_disabled(0, true);
    assert!(doc.style_sheet_disabled(0) && !doc.style_sheet_disabled(1));
    assert!(doc.style_dirty && doc.root.layout.layout_dirty, "a flip restyles and relayouts");
    assert_eq!(doc.style_sheet_list().len(), 2, "still listed");
    assert_eq!(doc.sheet_css_rules(0).unwrap().len(), 1, "its rules stay readable");
    assert_eq!(count(&doc, "255, 0, 0"), 0, "out of the aggregate: {:?}", rules(&doc));
    assert_eq!(count(&doc, "0, 0, 255"), 1);
    assert_eq!(color(&mut doc, "p"), "rgb(0, 0, 0)");
    assert_matches_rebuild(&doc);
    // A resize rebuild keeps it out.
    doc.reevaluate_stylesheet_media(900.0, 700.0);
    assert_eq!(count(&doc, "255, 0, 0"), 0);
    // Same value: nothing happens.
    doc.style_dirty = false;
    doc.set_style_sheet_disabled(0, true);
    assert!(!doc.style_dirty, "setting the current value is a no-op");
    doc.set_style_sheet_disabled(0, false);
    assert!(!doc.style_sheet_disabled(0));
    assert_eq!(color(&mut doc, "p"), "rgb(255, 0, 0)");
    assert_eq!(count(&doc, "255, 0, 0"), 1, "one copy back");
}

/// New `<style>` text is a new sheet (HTML "update a style block"), whose
/// disabled flag starts unset; a sheet that does not exist is a no-op.
#[test]
fn new_style_text_is_a_new_enabled_sheet() {
    let mut doc = crate::html::parse_html("<style id=s>p { color: rgb(255, 0, 0); }</style><p id=p>x</p>");
    doc.set_style_sheet_disabled(0, true);
    assert_eq!(color(&mut doc, "p"), "rgb(0, 0, 0)");
    let style = doc.get_element_by_id("s").unwrap();
    doc.set_text_content(style, "p { color: rgb(0, 128, 0); }");
    doc.sync_dynamic_style_sheets();
    assert!(!doc.style_sheet_disabled(0));
    assert_eq!(color(&mut doc, "p"), "rgb(0, 128, 0)");
    doc.set_style_sheet_disabled(7, true);
    assert!(!doc.style_sheet_disabled(7));
}

/// Removing an earlier sheet shifts `document.styleSheets` indexes but not
/// the slots, so the same sheet stays disabled and the other one applies.
#[test]
fn removing_an_earlier_sheet_keeps_the_right_sheet_disabled() {
    let mut doc = crate::html::parse_html("<style id=a>p { color: rgb(0, 128, 0); }</style>\
        <style id=b>p { background-color: rgb(255, 0, 0); }</style>\
        <style id=c>p { border-top: 3px solid rgb(0, 0, 255); }</style><p id=p>x</p>");
    let b = doc.get_element_by_id("b").unwrap();
    let c = doc.get_element_by_id("c").unwrap();
    doc.set_style_sheet_disabled(doc.style_sheet_index_for_owner(b).unwrap(), true);
    let a = doc.get_element_by_id("a").unwrap();
    doc.remove_child(a);
    doc.sync_dynamic_style_sheets();
    assert_eq!(doc.style_sheet_index_for_owner(b), Some(0));
    assert!(doc.style_sheet_disabled(0), "#b is still the disabled sheet");
    assert!(!doc.style_sheet_disabled(doc.style_sheet_index_for_owner(c).unwrap()));
    let p = doc.get_element_by_id("p").unwrap();
    assert_eq!(doc.computed_style_property(p, "background-color"), "rgba(0, 0, 0, 0)");
    assert_eq!(doc.computed_style_property(p, "border-top-color"), "rgb(0, 0, 255)");
    assert_eq!(doc.computed_style_property(p, "color"), "rgb(0, 0, 0)");
}

/// The flag and media combine: a non-matching sheet that is enabled stays
/// out until its media matches, and a disabled one stays out when it does.
#[test]
fn disabled_and_media_both_gate_a_sheet() {
    let mut doc = crate::html::parse_html("<style media='(min-width: 600px)'>p { color: rgb(255, 0, 0); }</style><p id=p>x</p>");
    doc.reevaluate_stylesheet_media(400.0, 600.0);
    assert_eq!(count(&doc, "255, 0, 0"), 0);
    doc.set_style_sheet_disabled(0, true);
    doc.reevaluate_stylesheet_media(800.0, 600.0);
    assert_eq!(count(&doc, "255, 0, 0"), 0, "disabled although the media matches");
    assert_eq!(color(&mut doc, "p"), "rgb(0, 0, 0)");
    doc.set_style_sheet_disabled(0, false);
    assert_eq!(count(&doc, "255, 0, 0"), 1);
    assert_eq!(color(&mut doc, "p"), "rgb(255, 0, 0)");
    doc.set_style_sheet_disabled(0, true);
    doc.reevaluate_stylesheet_media(400.0, 600.0);
    doc.set_style_sheet_disabled(0, false);
    assert_eq!(count(&doc, "255, 0, 0"), 0, "enabled but its media no longer matches");
}

fn shadow_host(doc: &mut Document, id: &str, markup: &str) -> u32 {
    let host = doc.get_element_by_id(id).unwrap();
    assert!(doc.attach_shadow(host, crate::types::ShadowMode::Open).is_some());
    assert!(doc.set_shadow_inner_html(host, markup));
    host
}

/// The shadow tree's applied sheet texts (`ShadowRoot::document_stylesheets`).
fn shadow_sources(doc: &Document, host: u32) -> Vec<String> {
    doc.find_webcore(host).and_then(|node| node.shadow_root.as_deref()).map_or_else(Vec::new, |sr|
        sr.document_stylesheets.iter().map(|sheet| match sheet {
            crate::types::DocumentStylesheet::Inline { css, .. } => css.trim().to_string(),
            crate::types::DocumentStylesheet::Linked { href, .. } => href.clone(),
        }).collect())
}

/// cssom-1 §6.1 in a shadow tree (`shadowRoot.styleSheets[i].disabled`,
/// css-shadow `shadow-disabled-sheet-001`): the sheet stays listed but
/// leaves the shadow cascade; enabling restores it; two shadow roots are
/// independent; a no-op for the current value.
#[test]
fn a_disabled_shadow_sheet_leaves_its_tree_only() {
    let mut doc = crate::html::parse_html("<div id=a></div><div id=b></div>");
    let a = shadow_host(&mut doc, "a", "<style>p{color:green}</style><style>p{color:red}</style><p>x</p>");
    let b = shadow_host(&mut doc, "b", "<style>p{color:red}</style><p>y</p>");
    let owners = doc.shadow_style_sheet_owners(a);
    assert_eq!(owners.len(), 2);
    let b_rules = |doc: &Document| doc.find_webcore(b).unwrap().shadow_root.as_ref().unwrap().stylesheet.rules.len();
    let b_before = b_rules(&doc);
    assert!(doc.disabled_shadow_style_owners.is_empty());
    doc.set_style_owner_sheet_disabled(owners[1], true);
    assert!(doc.style_owner_sheet_disabled(owners[1]) && !doc.style_owner_sheet_disabled(owners[0]));
    assert_eq!(doc.shadow_style_sheet_owners(a), owners, "still listed");
    assert_eq!(shadow_sources(&doc, a), vec!["p{color:green}".to_string()]);
    assert_eq!(b_rules(&doc), b_before, "the other root is untouched");
    doc.style_dirty = false;
    doc.set_style_owner_sheet_disabled(owners[1], true);
    assert!(!doc.style_dirty, "same value: no-op");
    doc.set_style_owner_sheet_disabled(owners[1], false);
    assert_eq!(shadow_sources(&doc, a).len(), 2);
    assert!(doc.disabled_shadow_style_owners.is_empty());
}

/// New text is a new sheet: the flag no longer holds, and the host's next
/// resync drops the entry. A removed owner's entry is dropped too, so a
/// reused node id starts enabled.
#[test]
fn shadow_sheet_flag_follows_its_sheet_not_its_id() {
    let mut doc = crate::html::parse_html("<div id=a></div>");
    let a = shadow_host(&mut doc, "a", "<style>p{color:red}</style><p>x</p>");
    let owner = doc.shadow_style_sheet_owners(a)[0];
    doc.set_style_owner_sheet_disabled(owner, true);
    doc.set_text_content(owner, "p{color:blue}");
    assert!(!doc.style_owner_sheet_disabled(owner), "new text, new sheet");
    // Removing the owner resyncs the host: its entry goes.
    doc.set_style_owner_sheet_disabled(owner, true);
    assert_eq!(doc.disabled_shadow_style_owners.len(), 1);
    doc.remove_child(owner);
    assert!(doc.disabled_shadow_style_owners.is_empty(), "no stale entry for a removed owner");
    // A new <style> (possibly reusing the id) applies.
    let style = doc.create_element("style");
    doc.set_text_content(style, "p{color:green}");
    let root = doc.attached_shadow_root(a).unwrap();
    doc.append_child(root, style);
    assert!(!doc.style_owner_sheet_disabled(style));
    assert_eq!(shadow_sources(&doc, a), vec!["p{color:green}".to_string()]);
}
