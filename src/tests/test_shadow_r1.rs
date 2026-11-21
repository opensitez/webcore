//! Shadow-DOM semantics (shadow r1): `:focus-within` across shadow
//! boundaries and slot assignment, and focus on an element that a pending
//! style change made rendered.
//!
//! Each test takes the script path: lay out, attach and fill the shadow
//! root, lay out, `focus()`, lay out again, then read the styles. Presetting
//! the focus before the first cascade would hide invalidation bugs.

use crate::layout::LayoutEngine;
use crate::types::*;
use crate::{Document, parse_html};

fn layout(doc: &mut Document) {
    let mut engine = LayoutEngine::new();
    engine.viewport_w = 800.0;
    engine.viewport_h = 600.0;
    engine.layout(doc, 800.0);
}

fn parse_and_layout(html: &str) -> Document {
    let mut doc = parse_html(html);
    layout(&mut doc);
    doc
}

/// Attach an open shadow root to `#host_id` and set its markup, as
/// `attachShadow` + `shadowRoot.innerHTML` do.
fn attach(doc: &mut Document, host_id: &str, markup: &str) -> u32 {
    let host = doc.get_element_by_id(host_id).expect("host");
    assert!(doc.attach_shadow(host, ShadowMode::Open).is_some());
    assert!(doc.set_shadow_inner_html(host, markup));
    host
}

fn find_composed<'a>(node: &'a WebCore, id: &str) -> Option<&'a WebCore> {
    if node.attributes.get("id").is_some_and(|value| value == id) {
        return Some(node);
    }
    if let Some(shadow) = node.shadow_root.as_deref()
        && let Some(found) = shadow.children.iter().find_map(|child| find_composed(child, id))
    {
        return Some(found);
    }
    node.children.iter().find_map(|child| find_composed(child, id))
}

fn border_top(doc: &Document, id: &str) -> f32 {
    let node = find_composed(&doc.root, id).unwrap_or_else(|| panic!("#{id}"));
    node.style.border.border_top_width.resolve(16.0, 0.0, 16.0)
}

const GREEN: &str = "border: solid 15px green";

/// WPT selectors `focus-within-shadow-002`..`-004`: the host and its light
/// ancestors match `:focus-within` when an element of its shadow tree has
/// the focus; an unrelated sibling does not.
#[test]
fn focus_within_matches_the_host_and_its_ancestors_of_a_focused_shadow_element() {
    let mut doc = parse_and_layout(&format!(
        "<style>div:focus-within {{ {GREEN} }}</style>\
         <div id=outer><div id=host></div></div><div id=sibling></div>"));
    attach(&mut doc, "host", "<div id=focusme tabindex=1></div>");
    layout(&mut doc);
    let host = doc.get_element_by_id("host").unwrap();
    let focusme = doc.shadow_query_selector(host, "#focusme").expect("shadow element");
    doc.focus(focusme);
    assert_eq!(doc.focused_box, focusme);
    layout(&mut doc);
    assert_eq!(border_top(&doc, "host"), 15.0, "the host");
    assert_eq!(border_top(&doc, "outer"), 15.0, "the host's ancestor");
    assert_ne!(border_top(&doc, "sibling"), 15.0, "an unrelated sibling");
}

/// WPT `focus-within-shadow-005`: the chain crosses two shadow boundaries.
#[test]
fn focus_within_crosses_nested_shadow_trees() {
    let mut doc = parse_and_layout(&format!(
        "<style>#target:focus-within {{ {GREEN} }}</style>\
         <div id=target><div><div id=host></div></div></div>"));
    let host = attach(&mut doc, "host", "<div id=nested></div>");
    layout(&mut doc);
    let nested = doc.shadow_query_selector(host, "#nested").expect("nested host");
    assert!(doc.attach_shadow(nested, ShadowMode::Open).is_some());
    assert!(doc.set_shadow_inner_html(nested, "<div id=focusme tabindex=1></div>"));
    layout(&mut doc);
    let focusme = doc.shadow_query_selector(nested, "#focusme").expect("inner shadow element");
    doc.focus(focusme);
    assert_eq!(doc.focused_box, focusme);
    layout(&mut doc);
    assert_eq!(border_top(&doc, "target"), 15.0);
}

/// WPT `focus-within-shadow-006`: a focused slotted light element makes its
/// slot's shadow ancestors match the shadow sheet's `:focus-within` (flat
/// tree), while an unslotted light child does not reach another slot's
/// ancestors.
#[test]
fn focus_within_follows_slot_assignment_in_the_flat_tree() {
    let mut doc = parse_and_layout(
        "<div id=host><div id=focusme tabindex=1 slot=a></div><div id=other tabindex=2></div></div>");
    attach(&mut doc, "host", &format!(
        "<style>div:focus-within {{ {GREEN} }}</style>\
         <div id=wrap-a><slot name=a></slot></div><div id=wrap-b><slot name=b></slot></div>"));
    let focusme = doc.get_element_by_id("focusme").unwrap();
    doc.focus(focusme);
    layout(&mut doc);
    assert_eq!(doc.focused_box, focusme);
    assert_eq!(border_top(&doc, "wrap-a"), 15.0, "the assigned slot's shadow ancestor");
    assert_ne!(border_top(&doc, "wrap-b"), 15.0, "another slot's ancestor");
}

/// The flat-tree chain uses the slot projection's own rule: the first slot
/// in tree order with the slottable's name, and a slot's own fallback
/// children are not searched.
#[test]
fn assigned_slot_is_the_first_slot_with_the_name() {
    let doc = parse_html(
        "<div id=host><template shadowrootmode=open>\
         <div id=first><slot name=x id=s1><slot name=y id=fallback></slot></slot></div>\
         <slot name=x id=s2></slot><slot name=y id=s3></slot><slot id=default></slot>\
         </template><span slot=x id=a></span><span slot=y id=b></span><span id=c></span>\
         <span slot='' id=d></span></div>");
    let host = find_composed(&doc.root, "host").unwrap();
    let shadow = host.shadow_root.as_deref().unwrap();
    let slot_of = |id: &str| {
        let light = host.children.iter().find(|child| child.attributes.get("id").is_some_and(|v| v == id)).unwrap();
        crate::types::slots::assigned_slot(shadow, light)
            .and_then(|slot| slot.attributes.get("id").cloned())
    };
    assert_eq!(slot_of("a").as_deref(), Some("s1"));
    // DOM §4.2.2.3 takes every slot of the tree in tree order, one in another
    // slot's fallback too; Chrome 155 answers `#fallback` (shadow r2 probe).
    assert_eq!(slot_of("b").as_deref(), Some("fallback"), "a slot's fallback slot is searched");
    assert_eq!(slot_of("c").as_deref(), Some("default"));
    // DOM §4.2.2.3: an empty `slot` attribute names the default slot.
    assert_eq!(slot_of("d").as_deref(), Some("default"));
}

/// WPT `focus-within-010`: focus moves from an element to a descendant that
/// only the first element's `:focus-within` renders. `focus()` sees the
/// current style, so the descendant takes the focus.
#[test]
fn focus_sees_a_descendant_that_focus_within_just_rendered() {
    let mut doc = parse_and_layout(
        "<style>#target { display: none } #wrapper:focus-within > #target { display: block }\
         #target:focus { border: solid 15px green }</style>\
         <div id=wrapper tabindex=1><div id=target tabindex=2></div></div>");
    let wrapper = doc.get_element_by_id("wrapper").unwrap();
    let target = doc.get_element_by_id("target").unwrap();
    doc.focus(wrapper);
    assert_eq!(doc.focused_box, wrapper);
    doc.focus(target);
    assert_eq!(doc.focused_box, target, "the shown descendant takes the focus");
    layout(&mut doc);
    assert_eq!(border_top(&doc, "target"), 15.0);
}

/// A `display: none` element whose style is current still refuses the focus,
/// and a refused `focus()` on a clean document does not lay it out again.
#[test]
fn focus_still_refuses_an_element_that_is_not_rendered() {
    let mut doc = parse_and_layout(
        "<style>#hidden { display: none }</style><div id=hidden tabindex=1></div><div id=plain></div>");
    let hidden = doc.get_element_by_id("hidden").unwrap();
    let plain = doc.get_element_by_id("plain").unwrap();
    let generation = doc.layout_generation;
    doc.focus(hidden);
    doc.focus(plain);
    assert_eq!(doc.focused_box, 0);
    assert_eq!(doc.layout_generation, generation, "no flush on a clean document");
}

fn color(doc: &Document, id: &str) -> Color {
    find_composed(&doc.root, id).unwrap_or_else(|| panic!("#{id}")).style.text.color
}

/// css-cascade-6 §2.5: a scoped selector without `:scope` is implicitly
/// `:where(:scope) <selector>`, so the scoping root is not its subject (WPT
/// css-cascade `scope-evaluation` "Scope can not match its own root without
/// :scope"); `:scope` and a top-level `&` name that root.
#[test]
fn scoped_selectors_match_the_root_only_through_scope() {
    let doc = parse_and_layout(
        "<style>\
         @scope (.a) { div { color: rgb(0, 128, 0) } .a { color: rgb(0, 0, 255) } }\
         @scope (.b) { :scope { color: rgb(0, 128, 0) } }\
         @scope (.c) { & { color: rgb(0, 128, 0) } }\
         </style>\
         <div class=a id=a><div id=inner></div></div>\
         <div class=b id=b><span id=b-child></span></div>\
         <div class=c id=c></div>");
    let green = Color::rgb(0, 128, 0);
    assert_ne!(color(&doc, "a"), green, "`div` does not match the root");
    assert_ne!(color(&doc, "a"), Color::rgb(0, 0, 255), "`.a` does not match its own root");
    assert_eq!(color(&doc, "inner"), green, "a descendant matches");
    assert_eq!(color(&doc, "b"), green, "`:scope` is the root");
    assert_eq!(color(&doc, "b-child"), green, "the child inherits from the root");
    assert_eq!(color(&doc, "c"), green, "`&` is the root");
}

/// `attachShadow()`'s returned root stays reachable for a closed root, while
/// `element.shadowRoot` hides it.
#[test]
fn a_closed_root_is_reachable_through_its_attached_root() {
    let mut doc = parse_and_layout("<div id=host></div>");
    let host = doc.get_element_by_id("host").unwrap();
    assert!(doc.attach_shadow(host, ShadowMode::Closed).is_some());
    assert_eq!(doc.shadow_root_of(host), None, "element.shadowRoot");
    let root = doc.attached_shadow_root(host).expect("the attached root");
    assert_ne!(root, 0);
}

const SCOPED_GREEN: &str = "@scope { div { color: rgb(0, 128, 0) } }";

/// css-cascade-6 §2.2.1: a prelude-less `@scope` in a `<style>` scopes to
/// the style's parent element; elements outside it, and the parent itself
/// (the root is not a subject without `:scope`), are not styled.
#[test]
fn implicit_scope_roots_at_the_owner_styles_parent() {
    let doc = parse_and_layout(&format!(
        "<div id=owner><style>{SCOPED_GREEN}</style><div id=inside></div></div><div id=outside></div>"));
    let green = Color::rgb(0, 128, 0);
    assert_eq!(color(&doc, "inside"), green);
    assert_ne!(color(&doc, "outside"), green, "outside the owner's parent");
    assert_ne!(color(&doc, "owner"), green, "the scoping root itself");
}

/// Two `<style>` elements with the same text (one shared parse) under
/// different parents each scope to their own parent.
#[test]
fn identical_implicit_scope_sheets_keep_their_own_roots() {
    let doc = parse_and_layout(&format!(
        "<section><div id=a><style>{SCOPED_GREEN}</style><div id=a-in></div></div>\
         <div id=b><style>{SCOPED_GREEN}</style><div id=b-in></div></div></section><div id=out></div>"));
    let green = Color::rgb(0, 128, 0);
    assert_eq!(color(&doc, "a-in"), green);
    assert_eq!(color(&doc, "b-in"), green);
    assert_ne!(color(&doc, "out"), green);
    assert_ne!(color(&doc, "a"), green, "neither root is a subject");
    assert_ne!(color(&doc, "b"), green);
}

/// A `<style>` inserted by script scopes to the parent it is inserted into.
#[test]
fn a_dynamically_inserted_implicit_scope_style_scopes_to_its_parent() {
    let mut doc = parse_and_layout("<div id=owner><div id=inside></div></div><div id=outside></div>");
    let owner = doc.get_element_by_id("owner").unwrap();
    let style = doc.create_element("style");
    let text = doc.create_text_node(SCOPED_GREEN);
    doc.append_child(style, text);
    doc.append_child(owner, style);
    layout(&mut doc);
    let green = Color::rgb(0, 128, 0);
    assert_eq!(color(&doc, "inside"), green);
    assert_ne!(color(&doc, "outside"), green);
}

/// WPT css-cascade `scope-shadow-sharing`: in a shadow tree, a `<style>`
/// directly in the root scopes to the host's tree, a nested one to its own
/// parent; two roots built from one template keep their own roots.
#[test]
fn implicit_scopes_in_shadow_trees_follow_their_owners() {
    let mut doc = parse_and_layout("<div id=host1></div><div id=host2></div>");
    let markup = "<style>div { color: rgb(255, 255, 255) } @scope { div { color: rgb(255, 0, 0) } }\
        @scope (.explicit) { div { color: rgb(0, 128, 0) } }</style>\
        <div id=X><style>@scope { div { color: rgb(0, 0, 255) } }</style><div id=X-in></div></div>\
        <div class=explicit id=E><div id=E-in></div></div>";
    for host in ["host1", "host2"] {
        attach(&mut doc, host, markup);
    }
    layout(&mut doc);
    for host in ["host1", "host2"] {
        let host_node = find_composed(&doc.root, host).unwrap();
        let shadow_color = |_: &Document, name: &str| find_composed(host_node, name).expect(name).style.text.color;
        assert_eq!(shadow_color(&doc, "X"), Color::rgb(255, 0, 0), "{host}: the host-scoped rule");
        assert_eq!(shadow_color(&doc, "X-in"), Color::rgb(0, 0, 255), "{host}: the nested style's root");
        assert_eq!(shadow_color(&doc, "E"), Color::rgb(255, 0, 0), "{host}: explicit root not a subject");
        assert_eq!(shadow_color(&doc, "E-in"), Color::rgb(0, 128, 0), "{host}");
    }
}

/// A declarative shadow root's `<style>` scopes a prelude-less `@scope` to
/// the host.
#[test]
fn declarative_shadow_implicit_scope_scopes_to_the_host() {
    let doc = parse_and_layout(&format!(
        "<div id=host><template shadowrootmode=open><style>{SCOPED_GREEN}</style><div id=in></div>\
         </template></div><div id=out></div>"));
    let green = Color::rgb(0, 128, 0);
    assert_eq!(color(&doc, "in"), green);
    assert_ne!(color(&doc, "out"), green);
}

/// WPT css-shadow `css-scoping-shadow-host-namespace`: a default `@namespace`
/// applies inside `:host()`/`:host-context()`. A shadow host is an HTML
/// element, so the HTML namespace matches it and any other does not.
#[test]
fn host_arguments_honor_the_default_namespace() {
    let host = |rule: &str| format!(
        "<div class=h><template shadowrootmode=open><style>{rule}</style></template></div>");
    let doc = parse_and_layout(&format!("{}{}{}{}{}",
        host("@namespace url(http://www.w3.org/1999/xhtml); :host(div) { color: rgb(0, 128, 0) }"),
        host("@namespace url(http://www.w3.org/1999/xhtml); :host-context(*) { color: rgb(0, 128, 0) }"),
        host("@namespace url(http://dummy); :host(*) { color: rgb(0, 128, 0) }"),
        host("@namespace url(http://dummy); :host-context(html) { color: rgb(0, 128, 0) }"),
        host("@namespace url(http://dummy); :host(*|*) { color: rgb(0, 128, 0) }")));
    let hosts: Vec<Color> = doc.root.children.iter().flat_map(|child| collect_hosts(child)).collect();
    let green = Color::rgb(0, 128, 0);
    assert_eq!(hosts.len(), 5);
    assert_eq!(hosts[0], green, ":host(div) in the HTML namespace");
    assert_eq!(hosts[1], green, ":host-context(*) in the HTML namespace");
    assert_ne!(hosts[2], green, ":host(*) in another namespace");
    assert_ne!(hosts[3], green, ":host-context(html) in another namespace");
    assert_eq!(hosts[4], green, ":host(*|*)");
}

fn collect_hosts(node: &WebCore) -> Vec<Color> {
    let mut out = Vec::new();
    if node.shadow_root.is_some() {
        out.push(node.style.text.color);
    }
    for child in &node.children {
        out.extend(collect_hosts(child));
    }
    out
}

/// WPT shadow-dom `focus-pseudo-on-shadow-host-1/2`: `:focus` matches a
/// host whose (closed) shadow tree holds the focused element, but not the
/// host of a slotted focused element.
#[test]
fn focus_matches_the_host_of_a_focused_shadow_element() {
    let css = "<style>div:focus { border-top: 15px solid }</style>";
    let mut doc = parse_and_layout(&format!("{css}<div id=host></div><div id=host2><span id=light tabindex=0>x</span></div>"));
    let host = doc.get_element_by_id("host").unwrap();
    assert!(doc.attach_shadow(host, ShadowMode::Closed).is_some());
    assert!(doc.set_shadow_inner_html(host, "<span id=inner tabindex=0>x</span>"));
    attach(&mut doc, "host2", "<slot></slot>");
    layout(&mut doc);
    let inner = find_composed(&doc.root, "inner").unwrap().node_id;
    doc.focus(inner);
    layout(&mut doc);
    assert_eq!(border_top(&doc, "host"), 15.0);
    let light = doc.get_element_by_id("light").unwrap();
    doc.focus(light);
    layout(&mut doc);
    assert_ne!(border_top(&doc, "host"), 15.0, "focus left the shadow tree");
    assert_ne!(border_top(&doc, "host2"), 15.0, "a slotted focused node does not focus the host");
}

