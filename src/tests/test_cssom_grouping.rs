//! CSSOM grouping rules (cssom-1 §6.4.7 `CSSGroupingRule`): `@media`,
//! `@supports`, `@layer`, `@container`, `@scope` and `@starting-style`
//! blocks are entries of `cssRules` with their own `cssRules`,
//! `insertRule`/`deleteRule` and `parentRule` (`Stylesheet::cssom_children`,
//! `insert_rule_in`, `delete_rule_in`; `Document::sheet_insert_rule_in`).
//! Expected strings are Chrome 155's (`agent-tools/cssom5/grp.html`). Also
//! the cascade order of a script-inserted `<style>` (tree order, cssom-1 §6.2).

use crate::css::cssom_rules::{CssomEntry, GroupingKind};
use crate::css::Stylesheet;
use crate::types::Document;

fn sheet(css: &str) -> Stylesheet {
    let mut sheet = Stylesheet::default();
    sheet.parse_and_add_author(css);
    assert!(sheet.cssom_groups_well_formed());
    sheet
}

fn top(sheet: &Stylesheet) -> Vec<String> {
    sheet.grouped_css_rules(&[]).unwrap()
}

#[test]
fn grouping_rules_are_single_entries_with_chrome_css_text() {
    let sheet = sheet("@media (min-width: 1px) { p { color: red } @supports (display: grid) { b { color: blue } } }
        @media screen{} @layer { a { color: red } } @layer x.y { i { color: red } }
        @container foo (width > 1px) { q { color: red } } @scope (.a) to (.b) { u { color: red } }
        @starting-style { s { opacity: 0 } } @media print { @page { margin: 1px } @keyframes k { to { opacity: 1 } } }
        z { color: red }");
    assert_eq!(top(&sheet), [
        "@media (min-width: 1px) {\n  p { color: red; }\n  @supports (display: grid) {\n  b { color: blue; }\n}\n}",
        "@media screen {\n}",
        "@layer {\n  a { color: red; }\n}",
        "@layer x.y {\n  i { color: red; }\n}",
        "@container foo (width > 1px) {\n  q { color: red; }\n}",
        "@scope (.a) to (.b) {\n  u { color: red; }\n}",
        "@starting-style {\n  s { opacity: 0; }\n}",
        "@media print {\n  @page { margin: 1px; }\n  @keyframes k { \n  100% { opacity: 1; }\n}\n}",
        "z { color: red; }",
    ]);
    // The flat list the cascade and the legacy API use is unchanged.
    assert_eq!(sheet.css_rules().len(), 10);
    let kinds: Vec<_> = (0..8).map(|index| sheet.cssom_group_at(&[index]).unwrap().kind).collect();
    assert_eq!(kinds, [GroupingKind::Media, GroupingKind::Media, GroupingKind::Layer, GroupingKind::Layer,
        GroupingKind::Container, GroupingKind::Scope, GroupingKind::StartingStyle, GroupingKind::Media]);
    assert_eq!(sheet.cssom_group_at(&[0]).unwrap().condition_text(), Some("(min-width: 1px)"));
    assert_eq!(sheet.cssom_group_at(&[0, 1]).unwrap().condition_text(), Some("(display: grid)"));
    assert_eq!(sheet.cssom_group_at(&[4]).unwrap().condition_text(), Some("foo (width > 1px)"));
    assert_eq!(sheet.cssom_group_at(&[3]).unwrap().prelude, "x.y");
    assert_eq!(sheet.cssom_group_at(&[2]).unwrap().prelude, "");
    assert_eq!(sheet.cssom_group_at(&[3]).unwrap().condition_text(), None);
    assert_eq!(GroupingKind::Media.rule_type(), 4);
    assert_eq!(GroupingKind::Supports.rule_type(), 12);
    assert_eq!(GroupingKind::Layer.rule_type(), 0);
    // `parentRule`: the nested `@supports` sits in the first `@media`.
    let outer = match sheet.cssom_entry_at(&[0]).unwrap() { CssomEntry::Group(group) => group, _ => panic!() };
    let inner = sheet.cssom_group_at(&[0, 1]).unwrap();
    assert_eq!(inner.parent, Some(outer));
    assert_eq!(sheet.cssom_group_at(&[0]).unwrap().parent, None);
    assert_eq!(sheet.grouped_css_rules(&[0, 1]).unwrap(), ["b { color: blue; }"]);
    assert_eq!(sheet.cssom_text_at(&[0, 1, 0]).unwrap(), "b { color: blue; }");
    assert_eq!(sheet.grouped_css_rules(&[8]), None, "a style rule has no cssRules here");
    assert!(sheet.cssom_flat_index_at(&[0, 1, 0]).is_some());
}

/// Chrome 155's `insertRule`/`deleteRule` sequence on a `CSSMediaRule`
/// (WPT `cssom/CSSGroupingRule-insertRule` covers the same errors).
#[test]
fn group_insert_and_delete_rule_follow_chrome() {
    let mut sheet = sheet("@media (min-width: 1px) { p { color: red } @supports (display: grid) { b { color: blue } } }
        @media screen{} z { color: red }");
    assert_eq!(sheet.insert_rule_in(&[0], "h1 { color: green }", 1, true), Ok(1));
    assert_eq!(sheet.insert_rule_in(&[0], "@media print { x { color: red } }", 0, true), Ok(0));
    assert!(sheet.cssom_groups_well_formed());
    assert_eq!(sheet.insert_rule_in(&[0], "@import url(a.css);", 0, true), Err("HierarchyRequestError".to_string()));
    assert_eq!(sheet.insert_rule_in(&[0], "h2 {}", 9, true), Err("IndexSizeError".to_string()));
    assert_eq!(sheet.insert_rule_in(&[0], "h2 {} h3 {}", 0, true), Err("SyntaxError".to_string()));
    assert_eq!(sheet.insert_rule_in(&[0], "@namespace x url(x);", 0, true), Err("HierarchyRequestError".to_string()));
    // css-nesting-1 §3: a style rule's `cssRules` take nested rules.
    assert_eq!(sheet.insert_rule_in(&[0, 2], "h2 {}", 0, true), Ok(0));
    assert_eq!(sheet.grouped_css_rules(&[0, 2]).unwrap(), ["& h2 { }"]);
    assert_eq!(sheet.grouped_css_rules(&[0]).unwrap().len(), 4);
    // The inserted rules take the groups' conditions.
    let rule = |selector: &str| sheet.rules.iter().find(|rule| rule.original_selector == selector).unwrap().clone();
    assert!(format!("{:?}", rule("h1").media_condition).contains("min-width"));
    let x = format!("{:?}", rule("x").media_condition);
    assert!(x.contains("min-width") && x.contains("print"), "{x}");
    assert_eq!(sheet.delete_rule_in(&[0], 2), Ok(()));
    assert_eq!(sheet.delete_rule_in(&[0], 9), Err("IndexSizeError".to_string()));
    assert_eq!(sheet.cssom_text_at(&[0]).unwrap(),
        "@media (min-width: 1px) {\n  @media print {\n  x { color: red; }\n}\n  p { color: red; }\n  @supports (display: grid) {\n  b { color: blue; }\n}\n}");
    assert!(sheet.cssom_groups_well_formed());
    // Deleting a top-level group removes its rules.
    assert_eq!(sheet.delete_rule_in(&[], 1), Ok(()));
    assert_eq!(top(&sheet).len(), 2);
    assert_eq!(sheet.delete_rule_in(&[], 0), Ok(()));
    assert_eq!(top(&sheet), ["z { color: red; }"]);
    assert!(sheet.cssom_groups.is_empty());
    assert_eq!(sheet.rules.iter().filter(|rule| !rule.original_selector.is_empty()).count(), 1);
    assert!(sheet.cssom_groups_well_formed());
}

/// A rule inserted into a group is parsed in the group's resolved context:
/// an anonymous layer's generated name, `@starting-style`, `@scope`,
/// `@container`; a false `@supports` keeps it, inert.
#[test]
fn inserted_rules_take_the_group_context() {
    let mut sheet = sheet("@layer { a { color: red } } @starting-style { s { opacity: 0 } }
        @scope (.a) { u { color: red } } @container foo (width > 1px) { q { color: red } }
        @supports (bogus: 1) { z { color: red } }");
    assert_eq!(sheet.insert_rule_in(&[0], "b { color: blue }", 1, true), Ok(1));
    assert_eq!(sheet.insert_rule_in(&[1], "t { color: red }", 1, true), Ok(1));
    assert_eq!(sheet.insert_rule_in(&[2], "v { color: red }", 0, true), Ok(0));
    assert_eq!(sheet.insert_rule_in(&[3], "w { color: red }", 0, true), Ok(0));
    assert_eq!(top(&sheet)[4], "@supports (bogus: 1) {\n  z { color: red; }\n}", "a false @supports's rules are listed");
    assert!(sheet.rules.iter().all(|rule| rule.original_selector != "z"), "but never reach the cascade");
    assert_eq!(sheet.insert_rule_in(&[4], "y { color: red }", 0, true), Ok(0));
    assert_eq!(top(&sheet)[4], "@supports (bogus: 1) {\n  y { color: red; }\n  z { color: red; }\n}");
    assert_eq!(top(&sheet)[1], "@starting-style {\n  s { opacity: 0; }\n  t { color: red; }\n}");
    let rule = |selector: &str| sheet.rules.iter().find(|rule| rule.original_selector == selector).unwrap().clone();
    assert!(!rule("a").layer.is_empty());
    assert_eq!(rule("b").layer, rule("a").layer, "the anonymous layer keeps its name");
    assert!(rule("t").starting_style);
    assert!(rule("v").scope_selector.is_some());
    assert_eq!(rule("w").container_condition, rule("q").container_condition);
    assert!(!rule("y").media_condition.matches(800.0, 600.0), "inert in a false @supports");
    assert!(rule("b").specificity >= crate::css::AUTHOR_ORIGIN_BOOST);
    assert!(sheet.cssom_groups_well_formed());
}

/// Empty groups and boundaries: an insertion between two empty groups lands
/// between them, and flat edits keep the ranges in step.
#[test]
fn group_ranges_follow_flat_edits_and_fragments() {
    let mut sheet = sheet("@media screen {} @media print {}");
    assert_eq!(sheet.insert_rule_in(&[], "q { color: red }", 1, true), Ok(1));
    assert_eq!(top(&sheet), ["@media screen {\n}", "q { color: red; }", "@media print {\n}"]);
    assert_eq!(sheet.insert_rule_in(&[0], "r { color: red }", 0, true), Ok(0));
    assert_eq!(sheet.insert_rule_in(&[2], "s { color: red }", 0, true), Ok(0));
    assert_eq!(top(&sheet), ["@media screen {\n  r { color: red; }\n}", "q { color: red; }",
        "@media print {\n  s { color: red; }\n}"]);
    // Flat API: a rule before everything moves every group.
    assert_eq!(sheet.insert_rule("a { color: red }", 0), Ok(0));
    assert_eq!(top(&sheet)[0], "a { color: red; }");
    assert_eq!(top(&sheet)[1], "@media screen {\n  r { color: red; }\n}");
    assert_eq!(sheet.delete_rule(0), Ok(()));
    assert_eq!(top(&sheet).len(), 3);
    assert!(sheet.cssom_groups_well_formed());
    // A grouping rule inserted at the top level, with other kinds inside.
    assert_eq!(sheet.insert_rule_in(&[], "@media (min-width: 1px) { @page { margin: 1px } t { color: red } }", 3, true), Ok(3));
    assert_eq!(top(&sheet)[3], "@media (min-width: 1px) {\n  @page { margin: 1px; }\n  t { color: red; }\n}");
    // Appending another parsed sheet keeps both sheets' groups.
    let mut fragment = Stylesheet::default();
    fragment.parse_and_add_author("@supports (display: grid) { g { color: red } }");
    sheet.append_fragment(fragment);
    assert_eq!(top(&sheet).last().unwrap(), "@supports (display: grid) {\n  g { color: red; }\n}");
    assert!(sheet.cssom_groups_well_formed());
    // A layer statement inside a group is listed there.
    let nested = self::sheet("@media screen { @layer a, b; }");
    assert_eq!(top(&nested), ["@media screen {\n  @layer a, b;\n}"]);
    // A sheet without groups allocates none.
    assert_eq!(self::sheet("a { color: red }").cssom_groups.capacity(), 0);
}

#[test]
fn document_group_insert_rule_restyles_and_survives_a_rebuild() {
    let mut doc = crate::html::parse_html("<style>@media all { #t { color: red } } p { margin: 0 }</style><p id=t>x</p>");
    let t = doc.get_element_by_id("t").unwrap();
    assert_eq!(doc.sheet_css_rules(0).unwrap().len(), 2);
    assert_eq!(doc.sheet_grouping_rule(0, &[0]).unwrap().condition_text(), Some("all"));
    assert_eq!(doc.computed_style_property(t, "color"), "rgb(255, 0, 0)");
    assert_eq!(doc.sheet_insert_rule_in(0, &[0], "#t { color: rgb(0, 128, 0) }", 1), Ok(1));
    assert_eq!(doc.computed_style_property(t, "color"), "rgb(0, 128, 0)");
    assert_eq!(doc.sheet_group_css_rules(0, &[0]).unwrap().len(), 2);
    assert_eq!(doc.sheet_rule_property_at(0, &[0, 1], "color"), Some(("rgb(0, 128, 0)".to_string(), false)));
    let live = doc.style_sheet_css_rules(0).unwrap();
    let mut oracle = doc.clone();
    oracle.rebuild_author_aggregate_from_sources();
    assert_eq!(live, oracle.style_sheet_css_rules(0).unwrap(), "the aggregate equals a rebuild from the sources");
    // A plain top-level insertion and deleting the whole group.
    assert_eq!(doc.sheet_insert_rule(0, "#t { padding: 1px }", 2), Ok(2));
    assert_eq!(doc.sheet_delete_rule(0, 0), Ok(()));
    assert_eq!(doc.computed_style_property(t, "color"), "rgb(0, 0, 0)");
    assert_eq!(doc.computed_style_property(t, "padding-left"), "1px");
    assert_eq!(doc.sheet_css_rules(0).unwrap(), ["p { margin: 0; }", "#t { padding: 1px; }"]);
}

/// cssom-1 §6.2: author sheets cascade in tree order of their owners. A
/// script-inserted `<style>` placed before a parser `<style>` was appended
/// to the slot list and so cascaded last.
#[test]
fn a_script_style_inserted_before_cascades_in_tree_order() {
    let mut doc = crate::html::parse_html("<style id=a>#t { color: rgb(0, 128, 0) }</style><p id=t>x</p>");
    assert!(!doc.style_slots_out_of_order, "parser-ordered slots keep slot order");
    let t = doc.get_element_by_id("t").unwrap();
    let a = doc.get_element_by_id("a").unwrap();
    let parent = doc.parent_node(a);
    let style = doc.create_element("style");
    doc.set_text_content(style, "#t { color: red }");
    doc.insert_before(parent, style, a);
    doc.sync_dynamic_style_sheets();
    assert!(doc.style_slots_out_of_order);
    assert_eq!(doc.style_sheet_owner_node(0), Some(style));
    assert_eq!(doc.computed_style_property(t, "color"), "rgb(0, 128, 0)", "the later sheet in tree order wins");
    // Per-sheet edits on both sheets still mirror onto the aggregate.
    assert_eq!(doc.sheet_insert_rule(0, "#t { padding: 2px }", 1), Ok(1));
    assert_eq!(doc.sheet_insert_rule(1, "#t { margin: 3px }", 1), Ok(1));
    let live = doc.style_sheet_css_rules(0).unwrap();
    let mut oracle = doc.clone();
    oracle.rebuild_author_aggregate_from_sources();
    assert_eq!(live, oracle.style_sheet_css_rules(0).unwrap());
    let red = live.iter().position(|rule| rule.contains("red")).unwrap();
    let green = live.iter().position(|rule| rule.contains("rgb(0, 128, 0)")).unwrap();
    assert!(red < green, "{live:?}");
    assert_eq!(doc.computed_style_property(t, "padding-left"), "2px");
    assert_eq!(doc.computed_style_property(t, "margin-left"), "3px");
    assert_eq!(doc.computed_style_property(t, "color"), "rgb(0, 128, 0)");
}

/// cssom-1 §6.4.7: a false `@supports` still lists its rules (Chrome 155
/// does too). They are kept as text, so the cascade and the index flags
/// never see them; editing the group splices them in, inert.
#[test]
fn false_supports_rules_are_listed_without_reaching_the_cascade() {
    let mut sheet = sheet("@supports (bogus: 1) { a + b { color: red } @media print { i { color: red } } }
        @supports not (display: grid) { } p { color: green }");
    assert_eq!(top(&sheet), [
        "@supports (bogus: 1) {\n  a + b { color: red; }\n  @media print {\n  i { color: red; }\n}\n}",
        "@supports not (display: grid) {\n}",
        "p { color: green; }",
    ]);
    assert_eq!(sheet.grouped_css_rules(&[0]).unwrap(),
        ["a + b { color: red; }", "@media print {\n  i { color: red; }\n}"]);
    assert_eq!(sheet.rules.len(), 1, "only `p` is a cascade rule");
    sheet.rebuild_index();
    assert!(!sheet.has_sibling_sensitive_rules, "an inert `a + b` does not turn style sharing off");
    assert_eq!(sheet.delete_rule_in(&[0], 1), Ok(()));
    assert_eq!(top(&sheet)[0], "@supports (bogus: 1) {\n  a + b { color: red; }\n}");
    let rule = sheet.rules.iter().find(|rule| rule.original_selector != "p").unwrap();
    assert!(!rule.media_condition.matches(800.0, 600.0), "materialized rules stay inert");
    assert!(sheet.cssom_groups_well_formed());
}

/// Moving an existing `<style>` (no text or media change) re-sorts the
/// author sheets into the owners' new tree order (cssom-1 §6.2).
#[test]
fn moving_a_style_element_resorts_the_cascade() {
    let mut doc = crate::html::parse_html("<style id=a>#t { color: rgb(255, 0, 0) }</style>\
        <style id=b>#t { color: rgb(0, 128, 0) }</style><p id=t>x</p>");
    let t = doc.get_element_by_id("t").unwrap();
    let (a, b) = (doc.get_element_by_id("a").unwrap(), doc.get_element_by_id("b").unwrap());
    assert_eq!(doc.computed_style_property(t, "color"), "rgb(0, 128, 0)");
    let parent = doc.parent_node(b);
    doc.insert_before(parent, b, a);
    assert!(doc.style_slots_out_of_order);
    assert_eq!(doc.style_sheet_owner_node(0), Some(b));
    assert_eq!(doc.computed_style_property(t, "color"), "rgb(255, 0, 0)", "#a is now last in tree order");
    // Moving it back restores slot order.
    doc.append_child(parent, b);
    assert!(!doc.style_slots_out_of_order);
    assert_eq!(doc.computed_style_property(t, "color"), "rgb(0, 128, 0)");
}

/// An `@font-face` in a feature-free `@media` that never matches stays a
/// rule of that group (cssom-1 §6.4.7; Chrome lists it) without becoming a
/// loadable face (css-conditional-3 §3). The split is decided at parse
/// time: the engine has no print/paged media (row 19541), so `print` never
/// turns on; this pins that behaviour.
#[test]
fn font_face_in_non_matching_media_is_listed_but_never_loaded() {
    let face = "@font-face { font-family: P; src: url(p.woff2) }";
    let mut sheet = sheet(&format!("@media print {{ {face} }} @media screen {{ {face} }} @media not all {{ {face} }} a {{ color: red }}"));
    assert_eq!(sheet.font_faces.len(), 1, "only the screen face loads");
    assert_eq!(sheet.inert_font_faces.len(), 2);
    let active = sheet.grouped_css_rules(&[1]).unwrap();
    assert_eq!(active.len(), 1);
    assert_eq!(sheet.grouped_css_rules(&[0]).unwrap(), active, "listed like an active face");
    assert_eq!(sheet.grouped_css_rules(&[2]).unwrap(), active);
    assert_eq!(top(&sheet).len(), 4);
    // Edits inside the group keep the face inert and the indices aligned.
    assert_eq!(sheet.insert_rule_in(&[0], "@font-face { font-family: Q; src: url(q.woff2) }", 0, true), Ok(0));
    assert_eq!(sheet.inert_font_faces.len(), 3);
    assert_eq!(sheet.font_faces.len(), 1);
    assert_eq!(sheet.grouped_css_rules(&[0]).unwrap().len(), 2);
    assert_eq!(sheet.delete_rule_in(&[0], 1), Ok(()));
    assert_eq!(sheet.grouped_css_rules(&[0]).unwrap().len(), 1);
    assert!(sheet.grouped_css_rules(&[0]).unwrap()[0].contains("Q"));
    assert!(sheet.cssom_groups_well_formed());
    // A face inserted at the top level is active.
    assert_eq!(sheet.insert_rule("@font-face { font-family: R; src: url(r.woff2) }", 0), Ok(0));
    assert_eq!(sheet.font_faces.len(), 2);
}

/// css-nesting-1 §2 / cssom-1 §6.4.3: a style rule with nested rules is one
/// `CSSStyleRule` whose `cssRules` are its nested rules, relative selectors
/// with `&`, trailing declarations as `CSSNestedDeclarations`. Expected
/// strings are Chrome 155's (`agent-tools/cv4/chrome/nest.html`). The flat
/// list the cascade reads keeps the expanded rules.
#[test]
fn nested_style_rules_list_their_css_rules_as_chrome_does() {
    let sheet = sheet("p { color: red; & span { color: blue; } .x { color: green } }
        q { & b { color: red } color: blue; }
        r { @media screen { color: red; } }
        s { a, b { color: red } }
        t { color: red }
        @media screen { u { color: red; & i { color: blue } } }");
    assert_eq!(top(&sheet), [
        "p {\n  color: red;\n  & span { color: blue; }\n  & .x { color: green; }\n}",
        "q {\n  & b { color: red; }\n  color: blue;\n}",
        "r {\n  @media screen {\n  color: red;\n}\n}",
        "s {\n  & a, & b { color: red; }\n}",
        "t { color: red; }",
        "@media screen {\n  u {\n  color: red;\n  & i { color: blue; }\n}\n}",
    ]);
    assert_eq!(sheet.grouped_css_rules(&[0]).unwrap(), ["& span { color: blue; }", "& .x { color: green; }"]);
    assert_eq!(sheet.grouped_css_rules(&[1]).unwrap(), ["& b { color: red; }", "color: blue;"]);
    assert_eq!(sheet.grouped_css_rules(&[5, 0]).unwrap(), ["& i { color: blue; }"]);
    let p = sheet.cssom_group_at(&[0]).unwrap();
    assert_eq!((p.kind, p.kind.rule_type(), p.prelude.as_str()), (GroupingKind::Style, 1, "p"));
    assert_eq!(sheet.cssom_group_at(&[5, 0]).unwrap().parent, Some(4), "u's parent is the @media");
    // The outer rule's own flat rule answers style edits at its path.
    let flat = sheet.cssom_flat_index_at(&[0]).unwrap();
    assert_eq!(sheet.css_rules()[flat], "p { color: red; }");
    assert!(sheet.css_rules().len() > 6, "the cascade's flat list stays expanded");
    let mut edited = sheet.clone();
    // css-nesting-1 §3: `CSSStyleRule.insertRule`/`deleteRule` edit its own `cssRules`.
    assert_eq!(edited.insert_rule_in(&[0], "& b { color: red }", 0, true), Ok(0));
    assert_eq!(edited.grouped_css_rules(&[0]).unwrap(),
        ["& b { color: red; }", "& span { color: blue; }", "& .x { color: green; }"]);
    assert_eq!(edited.delete_rule_in(&[0], 1), Ok(()));
    assert_eq!(edited.cssom_text_at(&[0]).unwrap(),
        "p {\n  color: red;\n  & b { color: red; }\n  & .x { color: green; }\n}");
    assert_eq!(edited.insert_rule_in(&[0], "color: blue", 2, true), Ok(2), "declarations insert a CSSNestedDeclarations");
    assert_eq!(edited.grouped_css_rules(&[0]).unwrap(), ["& b { color: red; }", "& .x { color: green; }", "color: blue;"]);
    assert_eq!(edited.insert_rule_in(&[0], "b {} c {}", 0, true), Err("SyntaxError".to_string()));
    assert_eq!(edited.insert_rule_in(&[0], "@font-face { font-family: x }", 0, true), Err("SyntaxError".to_string()));
    assert_eq!(edited.insert_rule_in(&[0], "b {}", 9, true), Err("IndexSizeError".to_string()));
    assert_eq!(edited.delete_rule_in(&[0], 9), Err("IndexSizeError".to_string()));
    assert_eq!(edited.grouped_css_rules(&[0]).unwrap().len(), 3, "failed edits leave the rule as it was");
    // A plain style rule gains nested rules, and loses them again.
    assert_eq!(edited.insert_rule_in(&[4], "& i { color: blue }", 0, true), Ok(0));
    assert_eq!(edited.grouped_css_rules(&[4]).unwrap(), ["& i { color: blue; }"]);
    assert_eq!(edited.delete_rule_in(&[4], 0), Ok(()));
    assert_eq!(top(&edited)[4], "t { color: red; }");
    // Below a nested rule the tree lists flat rules, not source children.
    assert_eq!(edited.insert_rule_in(&[5, 0, 0], "& b {}", 0, true), Err("NotSupportedError".to_string()));
    // The sheet takes a whole nested rule as one CSSStyleRule.
    assert_eq!(edited.insert_rule_in(&[], "v { color: red; & w { color: blue } }", 0, true), Ok(0));
    assert_eq!(top(&edited)[0], "v {\n  color: red;\n  & w { color: blue; }\n}");
    assert_eq!(edited.delete_rule_in(&[], 0), Ok(()));
    assert_eq!(edited.delete_rule_in(&[], 0), Ok(()), "deleting the whole rule from the sheet works");
    assert_eq!(top(&edited).len(), 5);
    assert!(edited.cssom_groups_well_formed());
}

/// css-nesting-1 §3 through the document: a nested rule inserted into or
/// deleted from a `CSSStyleRule` restyles.
#[test]
fn document_style_rule_insert_rule_restyles() {
    let mut doc = crate::html::parse_html("<style>p { margin: 0; & b { color: red } }</style><p><b id=t>x</b><i id=u>y</i></p>");
    let (t, u) = (doc.get_element_by_id("t").unwrap(), doc.get_element_by_id("u").unwrap());
    assert_eq!(doc.computed_style_property(t, "color"), "rgb(255, 0, 0)");
    assert_eq!(doc.sheet_insert_rule_in(0, &[0], "& i { color: rgb(0, 128, 0) }", 1), Ok(1));
    assert_eq!(doc.computed_style_property(u, "color"), "rgb(0, 128, 0)");
    assert_eq!(doc.sheet_delete_rule_in(0, &[0], 0), Ok(()));
    assert_eq!(doc.computed_style_property(t, "color"), "rgb(0, 0, 0)");
    assert_eq!(doc.computed_style_property(u, "color"), "rgb(0, 128, 0)");
    assert_eq!(doc.sheet_css_rules(0).unwrap().len(), 1, "still one CSSStyleRule");
}
