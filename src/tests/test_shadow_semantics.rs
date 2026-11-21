//! Shadow-DOM semantics, second round (shadow r2, 2026-11-20): `:focus` on
//! a shadow host matched as an ancestor, and the older open items of the
//! Shadow DOM semantics row.
//!
//! Each test takes the script path: lay out, attach and fill the shadow
//! root, lay out, `focus()`, lay out again, then read the styles.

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

fn attach(doc: &mut Document, host_id: &str, markup: &str) -> u32 {
    let host = doc.get_element_by_id(host_id).expect("host");
    assert!(doc.attach_shadow(host, ShadowMode::Open).is_some());
    assert!(doc.set_shadow_inner_html(host, markup));
    host
}

fn find_light<'a>(node: &'a WebCore, id: &str) -> Option<&'a WebCore> {
    if node.attributes.get("id").is_some_and(|value| value == id) {
        return Some(node);
    }
    node.children.iter().find_map(|child| find_light(child, id))
}

fn background(doc: &Document, id: &str) -> Color {
    find_light(&doc.root, id).unwrap_or_else(|| panic!("#{id}")).style.background.background_color
}

const GREEN: Color = Color { r: 0, g: 128, b: 0, a: 255 };

/// WPT shadow-dom `focus/focus-pseudo-on-shadow-host-2`: `#host:focus span`
/// styles a light child once the host's own shadow tree holds the focus
/// (HTML §4.16.3: the host is in the focused area's chain), and stops when
/// the focus moves to a light child of the host instead.
#[test]
fn focus_on_a_host_reaches_its_light_descendants() {
    let mut doc = parse_and_layout(
        "<style>#host span { background: red } #host:focus span { background: green }</style>\
         <div id=host><span id=light tabindex=0>x</span></div>");
    attach(&mut doc, "host", "<div id=inner tabindex=0><slot></slot></div>");
    layout(&mut doc);
    let host = doc.get_element_by_id("host").unwrap();
    let inner = doc.shadow_query_selector(host, "#inner").expect("shadow element");
    doc.focus(inner);
    assert_eq!(doc.focused_box, inner);
    layout(&mut doc);
    assert_eq!(background(&doc, "light"), GREEN, "the host matches :focus as an ancestor");

    // A focused slotted light child does not make its host :focus.
    let light = doc.get_element_by_id("light").unwrap();
    doc.focus(light);
    assert_eq!(doc.focused_box, light);
    layout(&mut doc);
    assert_ne!(background(&doc, "light"), GREEN, "focus in a light child is not the host's");

    // Back into the shadow tree, then blurred: the restyle after each
    // state change flips the light child both ways.
    doc.focus(inner);
    layout(&mut doc);
    assert_eq!(background(&doc, "light"), GREEN, "refocused shadow element");
    doc.blur(inner);
    assert_eq!(doc.focused_box, 0);
    layout(&mut doc);
    assert_ne!(background(&doc, "light"), GREEN, "blurred");
}

/// The bit is the same answer the host gets as the subject: `#host:focus`
/// and `#host:focus > span` agree in one pass.
#[test]
fn focus_host_bit_agrees_with_the_subject_answer() {
    let mut doc = parse_and_layout(
        "<style>#host:focus { background: green } #host:focus > span { background: green }</style>\
         <div id=host><span id=light>x</span></div>");
    attach(&mut doc, "host", "<div id=inner tabindex=0><slot></slot></div>");
    layout(&mut doc);
    let host = doc.get_element_by_id("host").unwrap();
    let inner = doc.shadow_query_selector(host, "#inner").expect("shadow element");
    doc.focus(inner);
    layout(&mut doc);
    assert_eq!(background(&doc, "host"), GREEN, "subject");
    assert_eq!(background(&doc, "light"), GREEN, "ancestor through `>`");
}

fn before_text(doc: &Document, id: &str) -> String {
    let node = find_light(&doc.root, id).unwrap_or_else(|| panic!("#{id}"));
    if !node.style.before_content.is_empty() {
        return node.style.before_content.clone();
    }
    node.children.iter().find(|child| child.tag == "::before").map(|before| {
        if before.text.is_empty() { before.children.iter().map(|c| c.text.as_str()).collect() }
        else { before.text.clone() }
    }).unwrap_or_default()
}

/// WPT css-lists `counter-slot-order`: counters follow the flat tree
/// (css-lists-3 §4.5), so slotted light children count in their slots'
/// order, not in light-tree order.
#[test]
fn counters_follow_slot_order() {
    let mut doc = parse_and_layout(
        "<style>.c { counter-increment: section } .c::before { content: \"C=\" counter(section) }</style>\
         <div id=host><div class=c id=three slot=s3>Three</div><div class=c id=two slot=s2>Two</div>\
         <div class=c id=one slot=s1>One</div><div class=c id=unassigned slot=none>X</div></div>");
    attach(&mut doc, "host",
        "<div><slot name=s1></slot><slot name=s2></slot><slot name=s3></slot></div>");
    layout(&mut doc);
    assert_eq!(before_text(&doc, "one"), "C=1");
    assert_eq!(before_text(&doc, "two"), "C=2");
    assert_eq!(before_text(&doc, "three"), "C=3");
    // Laid out again, the values stay (the projected copies are not counted).
    layout(&mut doc);
    assert_eq!(before_text(&doc, "three"), "C=3");
}

/// WPT `counter-slot-order-scoping`: shadow elements and slotted light
/// children interleave in one flat-tree counter scope, and a reset among
/// the shadow children applies to the slotted ones after it.
#[test]
fn counters_interleave_shadow_and_slotted_elements() {
    let mut doc = parse_and_layout(
        "<style>.c { counter-increment: section } .c::before { content: \"C=\" counter(section) }</style>\
         <div id=host><div class=c id=three slot=s3>3</div><div class=c id=one slot=s1>1</div>\
         <div class=c id=four slot=s4>4</div></div>");
    attach(&mut doc, "host",
        "<style>.c { counter-increment: section } .c::before { content: \"C=\" counter(section) }</style>\
         <div><slot name=s1></slot><div class=c>2</div><slot name=s3></slot>\
         <div style=\"counter-reset: section\">R</div><slot name=s4></slot></div>");
    layout(&mut doc);
    assert_eq!(before_text(&doc, "one"), "C=1");
    assert_eq!(before_text(&doc, "three"), "C=3");
    assert_eq!(before_text(&doc, "four"), "C=1", "after the shadow reset");
}

/// WPT `counter-list-item-slot-order`: slotted `<li>`s number in the
/// shadow `<ol>`s they are slotted into.
#[test]
fn list_items_number_in_the_list_they_are_slotted_into() {
    let mut doc = parse_and_layout(
        "<style>li::before { content: counters(list-item, '.') }</style>\
         <div id=host><li id=c slot=l3>c</li><li id=b slot=l2>b</li><li id=a slot=l1>a</li></div>");
    attach(&mut doc, "host",
        "<ol><slot name=l1></slot><slot name=l2></slot><ol><slot name=l3></slot></ol></ol>");
    layout(&mut doc);
    assert_eq!(before_text(&doc, "a"), "1");
    assert_eq!(before_text(&doc, "b"), "2");
    assert_eq!(before_text(&doc, "c"), "2.1");
}

fn find_composed<'a>(node: &'a WebCore, id: &str) -> Option<&'a WebCore> {
    if node.attributes.get("id").is_some_and(|value| value == id) {
        return Some(node);
    }
    node.shadow_root.as_deref().and_then(|shadow| shadow.children.iter().find_map(|c| find_composed(c, id)))
        .or_else(|| node.children.iter().find_map(|child| find_composed(child, id)))
}

fn composed_before_text(doc: &Document, id: &str) -> String {
    let node = find_composed(&doc.root, id).unwrap_or_else(|| panic!("#{id}"));
    if !node.style.before_content.is_empty() {
        return node.style.before_content.clone();
    }
    node.children.iter().find(|child| child.tag == "::before").map(|before| {
        if before.text.is_empty() { before.children.iter().map(|c| c.text.as_str()).collect() }
        else { before.text.clone() }
    }).unwrap_or_default()
}

const COUNTED: &str = "<style>.c { counter-increment: section } .c::before { content: \"C=\" counter(section) }</style>";

/// A slot with nothing assigned renders its own children, and they count
/// in its place; a slot with assigned nodes does not count its fallback.
#[test]
fn fallback_content_counts_when_nothing_is_assigned() {
    let mut doc = parse_and_layout(&format!(
        "{COUNTED}<div id=host><div class=c id=b slot=s2>b</div></div>"));
    attach(&mut doc, "host", &format!(
        "{COUNTED}<slot name=s1><div class=c id=fallback1>f</div></slot>\
         <slot name=s2><div class=c id=fallback2>g</div></slot><div class=c id=tail>t</div>"));
    layout(&mut doc);
    assert_eq!(composed_before_text(&doc, "fallback1"), "C=1", "rendered fallback");
    assert_eq!(before_text(&doc, "b"), "C=2", "assigned node in the second slot");
    assert_eq!(composed_before_text(&doc, "tail"), "C=3", "the hidden fallback is not counted");
}

/// Manual slot assignment (DOM §4.2.2.4): a slot's nodes count in its
/// `assign()` order, not light-tree order.
#[test]
fn manual_slots_count_in_assignment_order() {
    let mut doc = parse_html(&format!(
        "{COUNTED}<div id=host><div class=c id=x>x</div><div class=c id=y>y</div><div class=c id=z>z</div></div>"));
    layout(&mut doc);
    let host = doc.get_element_by_id("host").unwrap();
    let shadow = doc.attach_shadow(host, ShadowMode::Open).unwrap();
    doc.set_shadow_slot_assignment(shadow, SlotAssignment::Manual);
    assert!(doc.set_shadow_inner_html(host, "<slot id=first></slot><slot id=second></slot>"));
    layout(&mut doc);
    let first = doc.shadow_query_selector(host, "#first").unwrap();
    let second = doc.shadow_query_selector(host, "#second").unwrap();
    let (x, y, z) = (doc.get_element_by_id("x").unwrap(), doc.get_element_by_id("y").unwrap(),
        doc.get_element_by_id("z").unwrap());
    doc.slot_assign(first, &[z, x]);
    doc.slot_assign(second, &[y]);
    layout(&mut doc);
    assert_eq!(before_text(&doc, "z"), "C=1");
    assert_eq!(before_text(&doc, "x"), "C=2");
    assert_eq!(before_text(&doc, "y"), "C=3");
}

/// A page without shadow DOM counts in document order, as before.
#[test]
fn counters_without_shadow_dom_are_unchanged() {
    let doc = parse_and_layout(&format!(
        "{COUNTED}<div class=c id=p>p</div><div><div class=c id=q>q</div></div><div class=c id=r>r</div>"));
    assert_eq!(before_text(&doc, "p"), "C=1");
    assert_eq!(before_text(&doc, "q"), "C=2");
    assert_eq!(before_text(&doc, "r"), "C=3");
}

/// `slot_assignment` (one walk per host) agrees with `assigned_slot`, the
/// first slot of a name wins, and unassignable children are left out.
#[test]
fn slot_assignment_agrees_with_assigned_slot() {
    let mut doc = parse_and_layout(
        "<div id=host><i slot=a></i><b></b><u slot=a></u><s slot=nowhere></s></div>");
    attach(&mut doc, "host", "<p><slot name=a></slot></p><slot></slot><slot name=a></slot>");
    layout(&mut doc);
    let host = find_light(&doc.root, "host").unwrap();
    let shadow = host.shadow_root.as_deref().unwrap();
    let assignment = crate::types::slots::slot_assignment(shadow, &host.children);
    for (index, child) in host.children.iter().enumerate() {
        let by_walk = assignment.iter().find(|(_, nodes)| nodes.contains(&index)).map(|(slot, _)| *slot);
        let by_child = crate::types::slots::assigned_slot(shadow, child).map(|slot| slot.node_id);
        assert_eq!(by_walk, by_child, "child {index} <{}>", child.tag);
    }
    let named: Vec<_> = assignment.iter().filter(|(_, nodes)| nodes.len() == 2).collect();
    assert_eq!(named.len(), 1, "both slot=a children go to the first slot named a");
}

/// DOM §4.2.2.3 "find a slot" takes every slot of the shadow tree, also one
/// inside another slot's fallback (WPT shadow-dom `slot-fallback-content-008`):
/// a slottable named for it is projected there while the outer fallback shows.
#[test]
fn a_slot_inside_shown_fallback_takes_its_slottables() {
    let mut doc = parse_and_layout("<div id=host><span id=x slot=b>X</span></div>");
    attach(&mut doc, "host", "<slot name=a>A<slot id=inner name=b>B</slot></slot>");
    layout(&mut doc);
    let host = find_light(&doc.root, "host").unwrap();
    let shadow = host.shadow_root.as_deref().unwrap();
    let inner = find_composed(&doc.root, "inner").expect("inner slot");
    assert_eq!(crate::types::slots::assigned_slot(shadow, &host.children[0]).map(|slot| slot.node_id),
        Some(inner.node_id));
    let shown: Vec<_> = inner.children.iter().filter_map(|c| c.attributes.get("id").cloned()).collect();
    assert_eq!(shown, ["x"], "the inner slot renders its assigned node, not its fallback");
}

/// A slot inside a fallback that is hidden (its slot shows assigned nodes)
/// still takes its name's slottables, which then render nowhere: a later
/// slot of the same name stays empty (DOM §4.2.2.3; Chrome 155 answers
/// `assignedSlot` = the hidden fallback slot).
#[test]
fn a_hidden_fallback_slot_still_claims_its_name() {
    let mut doc = parse_and_layout("<div id=host><span id=a slot=x>A</span><span id=b slot=y>B</span></div>");
    attach(&mut doc, "host",
        "<slot id=s1 name=x><slot id=fb name=y></slot></slot><slot id=s3 name=y><i id=own>own</i></slot>");
    layout(&mut doc);
    let host = find_light(&doc.root, "host").unwrap();
    let shadow = host.shadow_root.as_deref().unwrap();
    let b = host.children.iter().find(|c| c.attributes.get("id").is_some_and(|v| v == "b")).unwrap();
    assert_eq!(crate::types::slots::assigned_slot(shadow, b).and_then(|slot| slot.attributes.get("id").cloned())
        .as_deref(), Some("fb"));
    let s3 = find_composed(&doc.root, "s3").expect("s3");
    let shown: Vec<_> = s3.children.iter().filter_map(|c| c.attributes.get("id").cloned()).collect();
    assert_eq!(shown, ["own"], "s3 keeps its own children");
}

fn composed_color(doc: &Document, id: &str) -> Color {
    find_composed(&doc.root, id).unwrap_or_else(|| panic!("#{id}")).style.text.color
}

/// WPT css-conditional `container-for-shadow-dom` "Match container in outer
/// tree": a shadow sheet's `@container` rule queries the host's light-tree
/// ancestors (css-conditional-5 §2.2, flat-tree ancestors), also through a
/// host with no light children.
#[test]
fn shadow_container_rules_query_outer_tree_containers() {
    let doc = parse_and_layout(
        "<div style='width: 400px; container-type: inline-size'><div><template shadowrootmode=open>\
         <style>@container (width = 400px) { #t1 { color: green } }</style><div id=t1>x</div>\
         </template></div></div>");
    assert_eq!(composed_color(&doc, "t1"), GREEN);
}

/// WPT `container-name-tree-scoped` (t3): container names are not
/// tree-scoped, so a `:host { container-name: foo }` host answers the
/// shadow sheet's `@container foo` query.
#[test]
fn host_container_name_answers_its_shadow_trees_query() {
    let doc = parse_and_layout(
        "<style>#h { container-type: inline-size }</style><div id=h><template shadowrootmode=open>\
         <style>:host { container-name: foo } #t3 { color: red } @container foo (width > 0px) { #t3 { color: green } }</style>\
         <div id=t3>x</div></template></div>");
    assert_eq!(composed_color(&doc, "t3"), GREEN);
}

/// Shadow content that the query does not select keeps its base style, and
/// a projected light copy is not restyled by the shadow sheet's rules.
#[test]
fn shadow_container_pass_leaves_projected_copies_to_their_tree() {
    let doc = parse_and_layout(
        "<div style='width: 400px; container-type: inline-size'><div id=host><template shadowrootmode=open>\
         <style>@container (width = 400px) { span { color: green } }</style><slot></slot><span id=own>s</span>\
         </template><span id=light>l</span></div></div>");
    assert_eq!(composed_color(&doc, "own"), GREEN);
    assert_ne!(find_light(&doc.root, "light").unwrap().style.text.color, GREEN, "light original");
}

/// The gate: a page without shadow roots answers from its sheet alone, and a
/// shadow page whose sheets have no `@container` rule needs no settlement.
#[test]
fn container_gate_reads_shadow_sheets_only_when_they_exist() {
    let plain = parse_and_layout("<div style='container-type: inline-size'><p>x</p></div>");
    assert!(!plain.arena.has_shadow_roots());
    assert!(!crate::css::doc_has_container_rules(&plain));
    let shadow_without = parse_and_layout(
        "<div><template shadowrootmode=open><style>p { color: red }</style><p>x</p></template></div>");
    assert!(shadow_without.arena.has_shadow_roots());
    assert!(!crate::css::doc_has_container_rules(&shadow_without));
    assert!(!crate::css::container_rules_can_match(&shadow_without));
    let shadow_with = parse_and_layout(
        "<div style='container-type: inline-size'><template shadowrootmode=open>\
         <style>@container (width > 0px) { p { color: green } }</style><p>x</p></template></div>");
    assert!(crate::css::doc_has_container_rules(&shadow_with));
    assert!(crate::css::container_rules_can_match(&shadow_with));
}

/// WPT `container-for-shadow-dom` "slot light tree child fallback": a slot's
/// fallback is queried against a size container inside the shadow tree. The
/// interleaved resolution leaves that tree unsettled, and the settlement
/// loop answers it at the laid-out size.
#[test]
fn slot_fallback_queries_shadow_tree_containers() {
    let doc = parse_and_layout(
        "<div style='width: 400px; container-type: inline-size'><div><template shadowrootmode=open>\
         <style>div { width: 200px; container-type: inline-size } @container (width = 200px) { #t10 { color: green } }</style>\
         <div><slot><span id=t10>x</span></slot></div></template></div></div>");
    assert_eq!(composed_color(&doc, "t10"), GREEN);
}

// ── D2: flat-tree inheritance from the slot (shadow r3, 2026-11-20) ──
// css-scoping-1 §3.1: a slotted light child's flat-tree parent is its slot,
// so it inherits from the slot, on every cascade path, as one style.

fn light_color(doc: &Document, id: &str) -> Color {
    find_light(&doc.root, id).unwrap_or_else(|| panic!("#{id}")).style.text.color
}

const BLUE: Color = Color { r: 0, g: 0, b: 255, a: 255 };
const RED: Color = Color { r: 255, g: 0, b: 0, a: 255 };

/// WPT css-shadow `css-scoping-shadow-slot-style`: `background: inherit` and
/// the text colour come from `<slot style="color: green; background: green">`,
/// not from the red host. The light node (what getComputedStyle reads) and
/// its projected copy (what layout and paint read) agree.
#[test]
fn slotted_children_inherit_from_their_slot() {
    let mut doc = parse_and_layout(
        "<style>#host { color: red; background: red }</style>\
         <div id=host><div id=a slot=green style='background: inherit'>x<span id=deep>y</span></div>\
         <div id=b>unassigned</div></div>");
    attach(&mut doc, "host", "<slot name=green style='color: green; background: green'></slot>");
    layout(&mut doc);
    assert_eq!(background(&doc, "a"), GREEN, "background: inherit reads the slot");
    assert_eq!(light_color(&doc, "a"), GREEN);
    assert_eq!(light_color(&doc, "deep"), GREEN, "descendants inherit through the slotted child");
    let text = &find_light(&doc.root, "a").unwrap().children[0];
    assert_eq!(text.style.text.color, GREEN, "slotted child's text");
    assert_eq!(light_color(&doc, "b"), RED, "an unassigned child keeps the host");
    let copy = find_composed(&doc.root, "a").unwrap();
    assert!(crate::types::is_projected_slot_subtree(copy), "the composed tree holds the copy");
    assert_eq!(copy.style.text.color, GREEN);
    assert_eq!(copy.style.background.background_color, GREEN);
}

/// The incremental path: a light child restyled alone (an attribute change)
/// still inherits from its slot, not from the host it is cascaded under.
#[test]
fn an_incremental_restyle_keeps_the_slot_as_parent() {
    let mut doc = parse_and_layout(
        "<style>#host { color: red } .big { font-style: italic }</style>\
         <div id=host><span id=l>x</span></div>");
    attach(&mut doc, "host", "<slot style='color: green'></slot>");
    layout(&mut doc);
    assert_eq!(light_color(&doc, "l"), GREEN);
    let l = doc.get_element_by_id("l").unwrap();
    doc.set_attribute(l, "class", "big");
    layout(&mut doc);
    assert_eq!(find_light(&doc.root, "l").unwrap().style.font.font_style, FontStyle::Italic);
    assert_eq!(light_color(&doc, "l"), GREEN, "restyled under the slot");
}

/// A `slot` attribute change moves the child to another slot; it then
/// inherits from that slot.
#[test]
fn a_slot_attribute_change_reinherits_from_the_new_slot() {
    let mut doc = parse_and_layout("<div id=host><span id=l slot=a>x</span></div>");
    attach(&mut doc, "host", "<slot name=a style='color: green'></slot><slot name=b style='color: blue'></slot>");
    layout(&mut doc);
    assert_eq!(light_color(&doc, "l"), GREEN);
    let l = doc.get_element_by_id("l").unwrap();
    doc.set_attribute(l, "slot", "b");
    layout(&mut doc);
    assert_eq!(light_color(&doc, "l"), BLUE);
}

/// Manual assignment (DOM §4.2.2.4): `assign()` between two slots changes
/// the parent, though no fallback was parked and no attribute changed.
#[test]
fn manual_assignment_changes_the_inherited_parent() {
    let mut doc = parse_html("<div id=host><span id=l>x</span></div>");
    layout(&mut doc);
    let host = doc.get_element_by_id("host").unwrap();
    let shadow = doc.attach_shadow(host, ShadowMode::Open).unwrap();
    doc.set_shadow_slot_assignment(shadow, SlotAssignment::Manual);
    assert!(doc.set_shadow_inner_html(host,
        "<slot id=first style='color: green'></slot><slot id=second style='color: blue'></slot>"));
    layout(&mut doc);
    let first = doc.shadow_query_selector(host, "#first").unwrap();
    let second = doc.shadow_query_selector(host, "#second").unwrap();
    let l = doc.get_element_by_id("l").unwrap();
    doc.slot_assign(first, &[l]);
    layout(&mut doc);
    assert_eq!(light_color(&doc, "l"), GREEN);
    doc.slot_assign(first, &[]);
    doc.slot_assign(second, &[l]);
    layout(&mut doc);
    assert_eq!(light_color(&doc, "l"), BLUE);
}

/// Re-projection: a light child assigned to a slot that is itself slotted
/// into a nested host inherits from its own slot, which inherits from the
/// nested host's slot.
#[test]
fn reprojected_children_inherit_through_each_slot() {
    let mut doc = parse_and_layout("<div id=host><span id=l style='background: inherit'>x</span></div>");
    attach(&mut doc, "host", "<div id=inner><slot id=outer style='background: blue'></slot></div>");
    layout(&mut doc);
    let host = doc.get_element_by_id("host").unwrap();
    let inner = doc.shadow_query_selector(host, "#inner").unwrap();
    assert!(doc.attach_shadow(inner, ShadowMode::Open).is_some());
    assert!(doc.set_shadow_inner_html(inner, "<slot style='color: green'></slot>"));
    layout(&mut doc);
    assert_eq!(background(&doc, "l"), BLUE, "its own slot");
    assert_eq!(light_color(&doc, "l"), GREEN, "through the nested host's slot");
}

/// A hover restyle of an ancestor never makes a slotted child inherit from
/// the host: the hover swap leaves a host to the cascade, which restyles
/// its shadow tree and then each light child under its slot.
#[test]
fn hovering_an_ancestor_keeps_the_slot_as_parent() {
    let mut doc = parse_and_layout(
        "<style>#outer:hover { color: red }</style>\
         <div id=outer><div id=host><span id=l>x</span><b id=u slot=none>u</b></div></div>");
    attach(&mut doc, "host", "<slot style='color: green'></slot>");
    layout(&mut doc);
    let outer = doc.get_element_by_id("outer").unwrap();
    let mut engine = LayoutEngine::new();
    engine.viewport_w = 800.0;
    engine.viewport_h = 600.0;
    for hovered in [outer, 0, outer] {
        doc.hovered_box = hovered;
        doc.hover_changed = true;
        engine.layout(&mut doc, 800.0);
        assert_eq!(light_color(&doc, "l"), GREEN, "hovered={hovered}");
        let expected = if hovered != 0 { RED } else { Color { r: 0, g: 0, b: 0, a: 255 } };
        assert_eq!(light_color(&doc, "u"), expected, "an unassigned child follows the host");
    }
    // The swap itself: a host is left cascade-dirty, its children untouched.
    let host = doc.get_element_by_id("host").unwrap();
    let node = doc.find_webcore_mut(host).unwrap();
    let before = node.children[0].style.clone();
    let style = (*node.style).clone();
    node.cascade_dirty = false;
    crate::css::inherit::sync_inherited_children_after_style_swap(node, &style, &ComputedStyle::default());
    assert!(node.cascade_dirty);
    assert!(std::sync::Arc::ptr_eq(&before, &node.children[0].style));
}

/// A page without shadow DOM is unchanged, and a `details` still passes its
/// `::details-content` style to its slotted children.
#[test]
fn details_content_inheritance_is_unchanged() {
    let doc = parse_and_layout(
        "<style>details::details-content { color: green } details { color: red }</style>\
         <details open id=d><summary id=s>s</summary><p id=p>p</p></details>");
    assert_eq!(light_color(&doc, "p"), GREEN);
    assert_eq!(light_color(&doc, "s"), RED);
}

/// replay r2's report: new text in a shadow tree's `<style>` (a text-child
/// change, not a `<style>` insert or removal) rebuilds that tree's sheet.
#[test]
fn shadow_style_text_changes_rebuild_the_tree_sheet() {
    let mut doc = parse_and_layout("<div id=host></div>");
    attach(&mut doc, "host", "<style id=st>p { color: red }</style><p id=p>x</p>");
    layout(&mut doc);
    assert_eq!(composed_color(&doc, "p"), RED);
    let host = doc.get_element_by_id("host").unwrap();
    let style = doc.shadow_query_selector(host, "#st").unwrap();
    doc.set_text_content(style, "p { color: green }");
    layout(&mut doc);
    assert_eq!(composed_color(&doc, "p"), GREEN, "textContent");
    let text = doc.child_nodes(style)[0];
    doc.set_text_data(text, "p { color: blue }");
    layout(&mut doc);
    assert_eq!(composed_color(&doc, "p"), BLUE, "the text node's data");
}

// ── B: `::slotted()` in the slotted element's own cascade ──

/// WPT css-shadow `css-scoping-shadow-slotted-rule`: `::slotted(myelem)`
/// colours the slotted element, so its element children inherit the colour,
/// and the light node (getComputedStyle) holds it as the copy does.
#[test]
fn slotted_rules_reach_the_slotted_elements_descendants() {
    let mut doc = parse_and_layout(
        "<style>#host { color: red }</style><div id=host><myelem id=m><span id=s>x</span></myelem></div>");
    attach(&mut doc, "host", "<slot></slot><style>::slotted(myelem) { color: green }</style>");
    layout(&mut doc);
    assert_eq!(light_color(&doc, "m"), GREEN, "the light node");
    assert_eq!(light_color(&doc, "s"), GREEN, "its element child inherits");
    let copy = find_composed(&doc.root, "s").unwrap();
    assert_eq!(copy.style.text.color, GREEN, "the projected copy agrees");
}

/// css-cascade-5 §6.1 context order: the slotted element's own tree is the
/// outer context, so its normal declarations beat normal `::slotted()`
/// ones, and an important `::slotted()` declaration beats them.
#[test]
fn slotted_rules_follow_context_order() {
    let mut doc = parse_and_layout(
        "<style>#a, #b { color: blue; background: blue }</style>\
         <div id=host><p id=a>a</p><p id=b class=imp>b</p><p id=c>c</p></div>");
    attach(&mut doc, "host",
        "<slot></slot><style>::slotted(p) { color: green; background: green } \
         ::slotted(.imp) { background: green !important }</style>");
    layout(&mut doc);
    assert_eq!(light_color(&doc, "a"), BLUE, "outer normal beats inner normal");
    assert_eq!(background(&doc, "a"), BLUE);
    assert_eq!(background(&doc, "b"), GREEN, "inner important beats outer normal");
    assert_eq!(light_color(&doc, "c"), GREEN, "undeclared outside: the ::slotted value");
    assert_eq!(find_composed(&doc.root, "a").unwrap().style.text.color, BLUE, "copy agrees");
}

/// The incremental path applies `::slotted()` too: a light child restyled
/// alone keeps (or gains) its slotted declarations.
#[test]
fn an_incremental_restyle_applies_slotted_rules() {
    let mut doc = parse_and_layout("<div id=host><p id=p>x</p></div>");
    attach(&mut doc, "host", "<slot></slot><style>::slotted(.on) { color: green }</style>");
    layout(&mut doc);
    assert_ne!(light_color(&doc, "p"), GREEN);
    let p = doc.get_element_by_id("p").unwrap();
    doc.set_attribute(p, "class", "on");
    layout(&mut doc);
    assert_eq!(light_color(&doc, "p"), GREEN);
}

// ── A3: a light child queried against shadow-tree containers ──

/// WPT `container-for-shadow-dom` t2 ("walking flat tree ancestors"): a
/// slotted light child's query container is the shadow-tree `div` around its
/// slot, a flat-tree ancestor (css-conditional-5 §2.2), not the 400px light
/// container above the host.
#[test]
fn slotted_children_query_shadow_tree_containers() {
    let doc = parse_and_layout(
        "<div style='width: 400px; container-type: inline-size'><div id=host>\
         <template shadowrootmode=open><style>div { width: 200px; container-type: inline-size }</style>\
         <div><slot></slot></div></template>\
         <style>@container (width = 200px) { #t2 { color: green } }</style><div id=t2>x</div></div></div>");
    assert_eq!(light_color(&doc, "t2"), GREEN);
}

/// An unassigned light child is not in the flat tree under any slot: it
/// keeps the host's containers (and the host as parent).
#[test]
fn unassigned_children_keep_the_hosts_containers() {
    let doc = parse_and_layout(
        "<div style='width: 400px; container-type: inline-size'><div id=host>\
         <template shadowrootmode=open><style>div { width: 200px; container-type: inline-size }</style>\
         <div><slot name=x></slot></div></template>\
         <style>@container (width = 400px) { #t { color: green } }</style><div id=t>x</div></div></div>");
    assert_eq!(light_color(&doc, "t"), GREEN);
}

/// WPT css-cascade `revert-layer-014`: an outer `revert-layer` rolls back
/// into the cascade that holds the `::slotted()` declarations, so it does
/// not count as an outer declaration that beats them; a UA declaration
/// never does (origin before context).
#[test]
fn outer_revert_layer_and_ua_declarations_leave_slotted_values() {
    let mut doc = parse_and_layout(
        "<style>#t { background-color: revert-layer }</style><div id=host><div id=t>x</div><div id=u>u</div></div>");
    attach(&mut doc, "host",
        "<style>@layer first { ::slotted(*) { background-color: green } } \
         @layer second { ::slotted(*) { background-color: revert-layer } } \
         ::slotted(#u) { display: none }</style><slot></slot>");
    layout(&mut doc);
    assert_eq!(background(&doc, "t"), GREEN);
    assert_eq!(find_light(&doc.root, "u").unwrap().style.box_.display, Display::None,
        "the UA `div {{ display: block }}` does not beat a ::slotted declaration");
}

/// WPT html `dir-shadow-13`..`-35`: `element.matches()` on a shadow-tree
/// element. The document query never enters shadow trees, so such an
/// element matched nothing and `:dir()` answered neither ltr nor rtl. A
/// shadow root's child takes its host's directionality (HTML "the
/// directionality"); combinators still stop at the featureless host.
#[test]
fn element_matches_answers_for_shadow_tree_elements() {
    let mut doc = parse_and_layout("<div id=outer><div id=host dir=rtl></div></div><p id=light>x</p>");
    let host = attach(&mut doc, "host", "<section><p>paragraph</p></section><slot></slot>");
    layout(&mut doc);
    let p = doc.shadow_query_selector(host, "p").expect("shadow p");
    assert!(doc.matches(p, ":dir(rtl)"));
    assert!(!doc.matches(p, ":dir(ltr)"));
    assert!(doc.matches(p, "section > p"));
    assert!(doc.matches(p, "p:first-child"));
    assert!(!doc.matches(p, "#outer p"), "a shadow tree's selectors stop at its host");
    assert!(!doc.matches(p, "div p"), "the host is featureless");
    let light = doc.get_element_by_id("light").unwrap();
    assert!(doc.matches(light, ":dir(ltr)"));
    assert!(!doc.matches(light, "div p"));
}

/// HTML "contained text auto directionality" skips a descendant slot of a
/// shadow tree: the light text assigned to it does not set the direction of
/// a `dir=auto` ancestor in the shadow tree (WPT html `dir-shadow-29`/`-30`).
#[test]
fn dir_auto_skips_text_assigned_to_a_descendant_slot() {
    let mut doc = parse_and_layout("<div id=host>\u{627}\u{62e}\u{62a}\u{628}\u{631}.</div>");
    let host = attach(&mut doc, "host", "<p dir=auto><slot></slot></p>");
    layout(&mut doc);
    layout(&mut doc);
    let p = doc.shadow_query_selector(host, "p").expect("shadow p");
    assert!(doc.matches(p, ":dir(ltr)"));
    assert_eq!(doc.find_webcore(p).unwrap().style.text.direction, Direction::LTR);
}

/// The `li` marker as paint sees it: the frame's samples applied over the
/// base styles, then the sampled markers republished (as the renderer does).
fn sampled_marker(doc: &mut Document) -> Option<String> {
    assert!(!doc.animation_overrides.is_empty(), "the animation is sampled");
    let overrides = doc.animation_overrides.clone();
    let restore = crate::css::apply_animation_overrides_scoped(&mut doc.root, &overrides);
    crate::css::inherit::republish_sampled_markers(&mut doc.root, &doc.stylesheet, &overrides);
    let marker = li_marker(&doc.root);
    crate::css::restore_animation_overrides(&mut doc.root, restore);
    marker
}

fn li_marker(node: &WebCore) -> Option<String> {
    if node.tag == "li" { return Some(node.style.marker_content.clone()); }
    node.children.iter().find_map(li_marker)
}

/// WPT css-shadow `scoped-reference-animation-001`: a keyframed
/// `list-style-type` formats the markers through the `@counter-style`
/// overriding the predefined name, as a cascaded value does.
#[test]
fn animated_list_style_type_uses_the_counter_styles_in_scope() {
    let mut doc = parse_and_layout(
        "<style>@counter-style lower-roman { system: cyclic; symbols: 'X' } \
         @keyframes k { from { list-style-type: lower-roman } to { list-style-type: decimal } } \
         ul { animation: k 2s -0.4s linear paused }</style><ul id=u><li>a</li></ul>");
    assert_eq!(sampled_marker(&mut doc).as_deref(), Some("X. "));
}

/// The same with `@container` rules on the page (layout's settlement
/// replays generated content itself; paint republishes the same way).
#[test]
fn animated_list_style_type_uses_the_counter_styles_in_scope_with_container_rules() {
    let mut doc = parse_and_layout(
        "<style>@counter-style lower-roman { system: cyclic; symbols: 'X' } \
         @keyframes k { from { list-style-type: lower-roman } to { list-style-type: decimal } } \
         #c { container-type: inline-size; width: 300px } @container (width > 100px) { li { color: green } } \
         ul { animation: k 2s -0.4s linear paused }</style><div id=c><ul id=u><li>a</li></ul></div>");
    assert_eq!(sampled_marker(&mut doc).as_deref(), Some("X. "));
}

/// WPT css-shadow `part/interaction-with-nested-pseudo-class`: a
/// pseudo-class after `::part()` may sit in `:is()`; it matches the focused
/// part element itself, as a bare `:focus` does.
#[test]
fn part_state_inside_is_matches_the_focused_part() {
    for rule in ["::part(test):is(:focus) { color: green }", "::part(test):focus { color: green }"] {
        let mut doc = parse_and_layout(&format!(
            "<style>:root {{ color: red }} {rule}</style><div id=host></div>"));
        let host = attach(&mut doc, "host", "<button part=test>b</button>");
        layout(&mut doc);
        let button = doc.shadow_query_selector(host, "button").unwrap();
        doc.focus(button);
        layout(&mut doc);
        assert_eq!(doc.find_webcore(button).unwrap().style.text.color, GREEN, "{rule}");
    }
}

/// WPT css-display `display-contents-shadow-dom-1` (hostI): shadow-tree
/// text before a `display: contents` slot keeps the host's color; only
/// the slotted `display: contents` element's text takes its own.
#[test]
fn shadow_text_before_a_contents_slot_keeps_the_hosts_color() {
    let mut doc = parse_and_layout("<div id=host><z slot=b style='display: contents; color: blue'>b</z></div>");
    let host = attach(&mut doc, "host", "A<slot name=b style='display: contents'></slot>");
    layout(&mut doc);
    let node = doc.find_webcore(host).unwrap();
    let text = &node.shadow_root.as_ref().unwrap().children[0];
    assert!(text.is_text_node(), "{}", text.tag);
    assert_eq!(text.style.text.color, Color { r: 0, g: 0, b: 0, a: 255 });
}

/// WPT cssom-view `scrollIntoView-should-treat-slot-as-scroll-container`:
/// a slotted element's scrolling boxes are its flat-tree ancestors, so an
/// `overflow: hidden` slot scrolls it into view.
#[test]
fn scroll_into_view_scrolls_the_assigned_slot() {
    let mut doc = parse_and_layout("<div id=host><div style='height: 200px'></div>\
        <div id=target style='height: 100px; width: 100px'></div></div>");
    let host = attach(&mut doc, "host",
        "<slot style='display: block; overflow: hidden; width: 100px; height: 100px'></slot>");
    layout(&mut doc);
    let target = doc.get_element_by_id("target").unwrap();
    doc.scroll_into_view(target);
    let slot = doc.shadow_query_selector(host, "slot").unwrap();
    assert_eq!(doc.element_scroll_top(slot), 200.0);
}

/// Selectors-4 §3.6.3: what follows a pseudo-element is one rule, also
/// inside `:is()`/`:where()`/`:not()`: a user-action pseudo-class is
/// allowed (bare or nested), a tree-structural one is not.
#[test]
fn pseudo_classes_after_pseudo_elements_follow_one_rule() {
    let valid = |source: &str| crate::css::parse_selector(source).valid;
    for source in ["::part(x):is(:hover)", "::part(x):where(:focus, :hover)", "::part(x):not(:focus)",
        "::part(x):hover", "::before:hover", "::before:is(:focus)"] {
        assert!(valid(source), "{source}");
    }
    for source in ["::part(x):is(:first-child)", "::part(x):not(:nth-child(2))", "::part(x):first-child",
        "::before:is(:first-child)", "::part(x):is(:hover, :root)", "::part(x):is(.a)"] {
        assert!(!valid(source), "{source}");
    }
}

fn find_flat<'a>(node: &'a WebCore, id: &str) -> Option<&'a WebCore> {
    if node.attributes.get("id").is_some_and(|value| value == id) { return Some(node); }
    node.shadow_root.as_deref().into_iter().flat_map(|shadow| shadow.children.iter())
        .chain(node.children.iter()).find_map(|child| find_flat(child, id))
}

/// css-cascade-5 §6.1: the shadow tree's own `!important` declaration beats
/// a normal outer `::part()` one; with neither important, the outer
/// `::part()` rule wins (vt r2; WPT css-view-transitions
/// `shadow-part-with-name-overridden-by-important`).
#[test]
fn inner_important_beats_an_outer_normal_part_rule() {
    let doc = parse_and_layout("<style>::part(p) { background-color: red; color: green }</style>\
        <x-host><template shadowrootmode=open><style>div { background-color: green !important; color: red }</style>\
        <div id=t part=p>x</div></template></x-host>");
    let target = find_flat(&doc.root, "t").expect("#t");
    assert_eq!(target.style.background.background_color, GREEN, "inner important wins");
    assert_eq!(target.style.text.color, GREEN, "outer normal beats inner normal");
}

/// The same holds for an important declaration in the part's own `style`
/// attribute.
#[test]
fn inline_important_beats_an_outer_normal_part_rule() {
    let doc = parse_and_layout("<style>::part(p) { background-color: red }</style>\
        <x-host><template shadowrootmode=open>\
        <div id=t part=p style='background-color: green !important'>x</div></template></x-host>");
    assert_eq!(find_flat(&doc.root, "t").expect("#t").style.background.background_color, GREEN);
}

/// css-scoping-1 §3.1: a slotted element inherits from its slot, so its
/// computed style is the flat-tree one: a paragraph slotted into a
/// `dir=rtl` slot computes `direction: rtl` (its projected copy's style),
/// although its light-tree parent is ltr (WPT html `dir-shadow-06` reads it
/// at script time; there the slot is `dir=auto`, see OG-shadow).
#[test]
fn slotted_element_computed_style_inherits_from_its_slot() {
    let mut doc = parse_and_layout("<!doctype html><div id=host><p id=p>x</p></div>");
    attach(&mut doc, "host", "<slot dir=rtl></slot>");
    let p = doc.get_element_by_id("p").unwrap();
    assert_eq!(doc.computed_style_property(p, "direction"), "rtl");
    let mut unslotted = parse_and_layout("<!doctype html><div><p id=p>x</p></div>");
    let p = unslotted.get_element_by_id("p").unwrap();
    assert_eq!(unslotted.computed_style_property(p, "direction"), "ltr");
}

/// HTML §3.2.6.4: a `dir=auto` slot with assigned nodes takes its direction
/// from them, not from its fallback; the fallback, outside the flat tree,
/// has no computed style (WPT html `dir-shadow-36`/`-38`/`-39`, Chrome 157).
#[test]
fn dir_auto_slot_uses_assigned_nodes_and_hidden_fallback_has_no_computed_style() {
    let mut doc = parse_and_layout("<!doctype html><div id=host>English.</div>");
    let host = attach(&mut doc, "host", "<slot dir=auto><div>\u{627}\u{62e}\u{62a}\u{628}\u{631}</div>.</slot>");
    let root = doc.attached_shadow_root(host).unwrap();
    let slot = doc.first_child(root).unwrap();
    let fallback = doc.first_child(slot).unwrap();
    // `:dir()` answers before any style flush (it is DOM state).
    assert!(doc.matches(slot, ":dir(ltr)"));
    assert_eq!(doc.computed_style_property(slot, "direction"), "ltr");
    assert!(doc.matches(slot, ":dir(ltr)"));
    assert_eq!(doc.computed_style_property(fallback, "direction"), "");
    // Showing its fallback, the slot's own text decides.
    let mut doc = parse_and_layout("<!doctype html><div id=host></div>");
    let host = attach(&mut doc, "host", "<slot dir=auto>\u{627}\u{62e}\u{62a}\u{628}\u{631}</slot>");
    let root = doc.attached_shadow_root(host).unwrap();
    let slot = doc.first_child(root).unwrap();
    assert_eq!(doc.computed_style_property(slot, "direction"), "rtl");
}

/// WPT css-display `display-contents-shadow-dom-1`: an inline run's path
/// indexes the flat tree, so shadow content before a slot paints with its
/// own colour. Paint walked the host's LIGHT children by that index, and
/// shadow child `i` took light child `i`'s colour (`a` blue, `b` green).
#[test]
fn shadow_text_before_a_slot_paints_with_its_own_colour() {
    let mut doc = parse_html("<!doctype html><div id=host><template shadowrootmode=open>\
        <b>a</b><i>b</i><slot></slot></template><span style='color:blue'>1</span><span style='color:green'>2</span></div>");
    layout(&mut doc);
    let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 800.0, 600.0);
    let texts: Vec<_> = list.commands.iter().filter_map(|cmd| match cmd {
        crate::renderer::display_list::PaintCmd::Text { text, color, .. } => Some((text.trim().to_string(), *color)),
        _ => None,
    }).collect();
    let color = |wanted: &str| texts.iter().find(|(text, _)| text == wanted).map(|(_, color)| *color);
    let black = Color::rgb(0, 0, 0);
    assert_eq!(color("a"), Some(black), "{texts:?}");
    assert_eq!(color("b"), Some(black), "{texts:?}");
    assert_eq!(color("1"), Some(Color::rgb(0, 0, 255)), "{texts:?}");
    assert_eq!(color("2"), Some(Color::rgb(0, 128, 0)), "{texts:?}");
}
