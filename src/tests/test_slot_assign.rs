//! Manual slot assignment: `attachShadow({slotAssignment: "manual"})` and
//! `slot.assign(...nodes)` (HTML §4.12.4, DOM §4.2.2.3-4).

use crate::layout::LayoutEngine;
use crate::types::*;
use crate::{Document, parse_html};

fn layout(doc: &mut Document) {
    let mut engine = LayoutEngine::new();
    engine.viewport_w = 800.0;
    engine.viewport_h = 600.0;
    engine.layout(doc, 800.0);
}

/// `#host` with a shadow root in `mode` holding `markup`, laid out once.
fn host_with(light: &str, markup: &str, manual: bool) -> (Document, u32) {
    let mut doc = parse_html(&format!("<div id=host>{light}</div>"));
    layout(&mut doc);
    let host = doc.get_element_by_id("host").unwrap();
    let sr = doc.attach_shadow(host, ShadowMode::Open).unwrap();
    if manual {
        doc.set_shadow_slot_assignment(sr, SlotAssignment::Manual);
    }
    assert!(doc.set_shadow_inner_html(host, markup));
    layout(&mut doc);
    (doc, host)
}

fn id(doc: &Document, name: &str) -> u32 {
    if let Some(found) = doc.get_element_by_id(name) {
        return found;
    }
    fn walk(node: &WebCore, name: &str) -> Option<u32> {
        if node.attributes.get("id").is_some_and(|v| v == name) {
            return Some(node.node_id);
        }
        node.shadow_root.as_deref().and_then(|sr| sr.children.iter().find_map(|c| walk(c, name)))
            .or_else(|| node.children.iter().find_map(|c| walk(c, name)))
    }
    walk(&doc.root, name).unwrap_or_else(|| panic!("#{name}"))
}

/// The ids of the boxes a slot renders (its projected nodes, else its own
/// fallback children), after layout.
fn rendered(doc: &Document, slot: &str) -> Vec<String> {
    fn walk<'a>(node: &'a WebCore, name: &str) -> Option<&'a WebCore> {
        if node.tag == "slot" && node.attributes.get("id").is_some_and(|v| v == name) {
            return Some(node);
        }
        node.shadow_root.as_deref().and_then(|sr| sr.children.iter().find_map(|c| walk(c, name)))
            .or_else(|| node.children.iter().find_map(|c| walk(c, name)))
    }
    let slot = walk(&doc.root, slot).unwrap_or_else(|| panic!("slot #{slot}"));
    slot.children.iter().filter(|c| c.is_element())
        .map(|c| c.attributes.get("id").cloned().unwrap_or_default()).collect()
}

fn ids(doc: &Document, nodes: Vec<u32>) -> Vec<String> {
    nodes.into_iter().map(|n| doc.get_attribute(n, "id").unwrap_or_default()).collect()
}

#[test]
fn assigned_nodes_follow_assign_order() {
    let (mut doc, _) = host_with("<p id=a>A</p><p id=b>B</p>",
        "<slot id=s1><i id=fallback>F</i></slot>", true);
    assert_eq!(rendered(&doc, "s1"), ["fallback"], "manual mode slots nothing by itself");
    let (s1, a, b) = (id(&doc, "s1"), id(&doc, "a"), id(&doc, "b"));
    doc.slot_assign(s1, &[b, a, b]);
    assert_eq!(ids(&doc, doc.assigned_nodes(s1)), ["b", "a"]);
    assert_eq!(doc.assigned_slot(a), Some(s1));
    layout(&mut doc);
    assert_eq!(rendered(&doc, "s1"), ["b", "a"], "projected in assign() order, fallback hidden");
}

#[test]
fn reassigning_moves_a_node_between_slots() {
    let (mut doc, _) = host_with("<p id=a>A</p><p id=b>B</p>",
        "<slot id=s1></slot><slot id=s2></slot>", true);
    let (s1, s2, a, b) = (id(&doc, "s1"), id(&doc, "s2"), id(&doc, "a"), id(&doc, "b"));
    doc.slot_assign(s1, &[a, b]);
    layout(&mut doc);
    doc.slot_assign(s2, &[a]);
    layout(&mut doc);
    assert_eq!(ids(&doc, doc.assigned_nodes(s1)), ["b"]);
    assert_eq!(ids(&doc, doc.assigned_nodes(s2)), ["a"]);
    assert_eq!(rendered(&doc, "s1"), ["b"]);
    assert_eq!(rendered(&doc, "s2"), ["a"]);
    // `assign()` with no nodes empties the slot; its fallback returns.
    doc.slot_assign(s1, &[]);
    layout(&mut doc);
    assert!(doc.assigned_nodes(s1).is_empty());
    assert!(rendered(&doc, "s1").is_empty());
}

#[test]
fn a_node_that_is_not_a_host_child_is_not_slotted() {
    let (mut doc, host) = host_with("<p id=a>A</p>",
        "<slot id=s1><i id=fallback>F</i></slot>", true);
    let elsewhere = doc.create_element("p");
    doc.set_attribute(elsewhere, "id", "c");
    let body = doc.body().unwrap();
    doc.append_child(body, elsewhere);
    let s1 = id(&doc, "s1");
    doc.slot_assign(s1, &[elsewhere]);
    layout(&mut doc);
    assert!(doc.assigned_nodes(s1).is_empty());
    assert_eq!(rendered(&doc, "s1"), ["fallback"]);
    // Moved under the host later, it is slotted by the list it kept.
    doc.append_child(host, elsewhere);
    layout(&mut doc);
    assert_eq!(ids(&doc, doc.assigned_nodes(s1)), ["c"]);
    assert_eq!(rendered(&doc, "s1"), ["c"]);
}

#[test]
fn named_mode_ignores_assign() {
    let (mut doc, _) = host_with("<p id=a slot=x>A</p><p id=b>B</p>",
        "<slot id=sx name=x></slot><slot id=sd></slot>", false);
    let (sx, sd, a) = (id(&doc, "sx"), id(&doc, "sd"), id(&doc, "a"));
    doc.slot_assign(sd, &[a]);
    layout(&mut doc);
    assert_eq!(ids(&doc, doc.assigned_nodes(sx)), ["a"]);
    assert_eq!(ids(&doc, doc.assigned_nodes(sd)), ["b"]);
    assert_eq!(rendered(&doc, "sx"), ["a"]);
    assert_eq!(rendered(&doc, "sd"), ["b"]);
}

/// The flat-tree chain (`:focus-within`) goes through the slot a node was
/// manually assigned to, not the one its `slot` attribute names.
#[test]
fn focus_within_goes_through_the_manually_assigned_slot() {
    let (mut doc, _) = host_with("<div id=focusme tabindex=1 slot=b></div>",
        "<style>div:focus-within { border: solid 15px green }</style>\
         <div id=wrap-a><slot id=sa></slot></div><div id=wrap-b><slot id=sb name=b></slot></div>", true);
    let (sa, focusme) = (id(&doc, "sa"), id(&doc, "focusme"));
    doc.slot_assign(sa, &[focusme]);
    layout(&mut doc);
    doc.focus(focusme);
    layout(&mut doc);
    let border = |name: &str| {
        fn walk<'a>(node: &'a WebCore, name: &str) -> Option<&'a WebCore> {
            if node.attributes.get("id").is_some_and(|v| v == name) { return Some(node); }
            node.shadow_root.as_deref().and_then(|sr| sr.children.iter().find_map(|c| walk(c, name)))
                .or_else(|| node.children.iter().find_map(|c| walk(c, name)))
        }
        walk(&doc.root, name).unwrap().style.border.border_top_width.resolve(16.0, 0.0, 16.0)
    };
    assert_eq!(border("wrap-a"), 15.0, "the manually assigned slot's ancestor");
    assert_ne!(border("wrap-b"), 15.0, "the slot the name would pick");
}

/// A slot showing assigned nodes holds copies of them: replacing its own
/// children (`textContent`, `innerHTML`, `appendChild`) changes the fallback
/// it shows once they leave, and never the slotted light nodes (WPT
/// shadow-dom `slot-fallback-content-006`).
#[test]
fn replacing_a_projecting_slots_children_changes_its_fallback() {
    for manual in [true, false] {
        let light = if manual { "<p id=a>A</p>" } else { "<p id=a slot=s>A</p>" };
        let (mut doc, host) = host_with(light, "<slot id=s1 name=s><i id=old>FAIL</i></slot>", manual);
        let (s1, a) = (id(&doc, "s1"), id(&doc, "a"));
        if manual {
            doc.slot_assign(s1, &[a]);
        }
        layout(&mut doc);
        assert_eq!(rendered(&doc, "s1"), ["a"], "manual={manual}");
        doc.set_inner_html(s1, "<b id=new>SLOT</b>");
        layout(&mut doc);
        assert_eq!(rendered(&doc, "s1"), ["a"], "manual={manual}: still projecting");
        assert_eq!(doc.parent_node(a), host, "manual={manual}: the light node stays put");
        doc.remove_child(a);
        layout(&mut doc);
        assert_eq!(rendered(&doc, "s1"), ["new"], "manual={manual}: the new fallback");
    }
}
