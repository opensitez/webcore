//! Tree-scoped names and references (css-scoping-1 §3.5, shadow r4):
//! `anchor-name`, `position-anchor`, `anchor()` and `@position-try` names
//! resolve in the referencing declaration's tree first, then outward through
//! the shadow-including ancestors' trees (`css::tree_scope`).

use crate::layout::LayoutEngine;
use crate::types::*;
use crate::{Document, parse_html};

fn layout(doc: &mut Document) {
    let mut engine = LayoutEngine::new();
    engine.viewport_w = 800.0;
    engine.viewport_h = 600.0;
    engine.layout(doc, 800.0);
}

fn attach(doc: &mut Document, host_id: &str, markup: &str) {
    let host = doc.get_element_by_id(host_id).expect("host");
    assert!(doc.attach_shadow(host, ShadowMode::Open).is_some());
    assert!(doc.set_shadow_inner_html(host, markup));
}

/// Build `html`, attach each `(host id, shadow markup)`, and lay out.
fn build(html: &str, shadows: &[(&str, &str)]) -> Document {
    let mut doc = parse_html(html);
    layout(&mut doc);
    for (host, markup) in shadows { attach(&mut doc, host, markup); }
    layout(&mut doc);
    layout(&mut doc);
    doc
}

/// The laid-out box with `id`: shadow trees (and the projected copies in
/// their slots) first, then the light tree.
fn find<'a>(node: &'a WebCore, id: &str) -> Option<&'a WebCore> {
    if node.attributes.get("id").is_some_and(|value| value == id) {
        return Some(node);
    }
    node.shadow_root.as_deref().and_then(|shadow| shadow.children.iter().find_map(|c| find(c, id)))
        .or_else(|| node.children.iter().find_map(|child| find(child, id)))
}

fn origin(doc: &Document, id: &str) -> (f32, f32) {
    let rect = find(&doc.root, id).unwrap_or_else(|| panic!("#{id}")).layout.border_rect;
    (rect.x, rect.y)
}

/// WPT css-anchor-position `position-anchor-002`: each host's `:host`
/// anchor name and its `::slotted()` `position-anchor` are in that host's
/// shadow tree, so each slotted target anchors to its own host, not to the
/// last `--a` in tree order. The document's `@position-try` rule still
/// applies to them (its `position-try-fallbacks` is the document's).
#[test]
fn slotted_position_anchor_finds_its_own_hosts_anchor() {
    let doc = build("<style>body { margin: 0 }\
        .anchor { width: 100px; height: 100px }\
        .target { position: fixed; position-try-fallbacks: --pf; left: 999999px; width: 10px; height: 10px }\
        @position-try --pf { top: anchor(bottom, 0px); left: anchor(left, 0px) }\
        #fake { anchor-name: --a } #anchor1 { margin-left: 100px } #anchor2 { margin-left: 300px; margin-top: 100px }</style>\
        <div id=fake></div>\
        <div id=anchor1 class=anchor><div id=target1 class=target></div></div>\
        <div id=anchor2 class=anchor><div id=target2 class=target></div></div>",
        &[("anchor1", SLOTTING), ("anchor2", SLOTTING)]);
    assert_eq!(origin(&doc, "target1"), (100.0, 100.0), "target1 anchors to anchor1");
    assert_eq!(origin(&doc, "target2"), (300.0, 300.0), "target2 anchors to anchor2");
}

const SLOTTING: &str = "<style>:host { anchor-name: --a } ::slotted(.target) { position-anchor: --a }</style><slot></slot>";

/// WPT `anchor-name-shadow-lower-tree`: a document reference cannot see an
/// anchor name declared inside a shadow tree; the fallback applies.
#[test]
fn a_document_reference_does_not_see_a_shadow_trees_anchor() {
    let doc = build("<style>body { margin: 0 }\
        #anchored { position: absolute; left: anchor(--lower end, 37px); top: 0; width: 5px; height: 5px }</style>\
        <div id=host></div><div id=anchored></div>",
        &[("host", "<style>#inner { anchor-name: --lower; margin-left: 200px; width: 100px; height: 50px }</style><div id=inner></div>")]);
    assert_eq!(origin(&doc, "anchored").0, 37.0);
}

/// WPT `anchor-name-shadow-higher-tree`: a shadow tree's reference sees the
/// document's anchor names.
#[test]
fn a_shadow_reference_sees_the_documents_anchor() {
    let doc = build("<style>body { margin: 0 }\
        #host { anchor-name: --higher; width: 200px; height: 100px; margin-left: 50px }</style>\
        <div id=host></div>",
        &[("host", "<style>#anchored { position: absolute; left: anchor(--higher right, 37px); top: 0; width: 5px; height: 5px }</style>\
            <div id=anchored></div>")]);
    assert_eq!(origin(&doc, "anchored").0, 250.0);
}

/// css-scoping-1 §3.5 "the reference's tree first": a `::slotted()` rule's
/// `anchor()` takes the shadow tree's `--a` even though a document `--a`
/// follows it in the flat tree; the same reference from the document's own
/// style sees only the document's (Chrome 155 agrees: 100 and 300,
/// agent-tools/shadowr4/c/order2.html).
#[test]
fn the_references_own_tree_wins_over_a_later_outer_anchor() {
    let shadow = "<style>#inner { anchor-name: --a; margin-left: 100px; width: 10px; height: 10px }\
        ::slotted(#t) { position: absolute; left: anchor(--a left); top: 50px; width: 5px; height: 5px }</style>\
        <div id=inner></div><slot></slot>";
    let doc = build("<style>body { margin: 0 } #host { position: relative; display: block }\
        #doc { anchor-name: --a; margin-left: 300px; width: 10px; height: 10px }</style>\
        <div id=host><div id=doc></div><div id=t></div></div>", &[("host", shadow)]);
    assert_eq!(origin(&doc, "t").0, 100.0, "the slotted reference anchors in the shadow tree");

    let doc = build("<style>body { margin: 0 } #host { position: relative; display: block }\
        #doc { anchor-name: --a; margin-left: 300px; width: 10px; height: 10px }\
        #t { position: absolute; left: anchor(--a left); top: 50px; width: 5px; height: 5px }</style>\
        <div id=host><div id=doc></div><div id=t></div></div>",
        &[("host", "<style>#inner { anchor-name: --a; margin-left: 100px; width: 10px; height: 10px }</style>\
            <div id=inner></div><slot></slot>")]);
    assert_eq!(origin(&doc, "t").0, 300.0, "the document reference skips the shadow tree's anchor");
}

/// WPT `anchor-name-cross-shadow`: an `anchor-name` set through `::part()`
/// is the document's (it anchors a document reference), and one set by
/// `:host` is the shadow tree's (it anchors the tree's own reference).
#[test]
fn part_and_host_anchor_names_take_their_rules_tree() {
    let doc = build("<style>body { margin: 0 } .cb { position: absolute; top: 0; left: 0 }\
        #host1::part(anchor) { anchor-name: --a1; margin-left: 15px; width: 5px; height: 5px }\
        #target1 { position: absolute; left: anchor(--a1 left); width: 5px; height: 5px }</style>\
        <div class=cb><div id=host1></div><div id=target1></div></div>\
        <div class=cb><div id=host2></div></div>",
        &[("host1", "<div part=anchor></div>"),
          ("host2", "<style>:host { anchor-name: --a2; margin-left: 15px; display: block; width: 5px; height: 5px }\
            #target2 { position: absolute; left: anchor(--a2 left); width: 5px; height: 5px }</style><div id=target2></div>")]);
    assert_eq!(origin(&doc, "target1").0, 15.0, "::part() anchor name is the document's");
    assert_eq!(origin(&doc, "target2").0, 15.0, ":host anchor name is the shadow tree's");
}

/// `@position-try` names are tree-scoped (css-anchor-position-1 §5.1): a
/// shadow tree's `position-try-fallbacks` takes that tree's rule over the
/// document's rule of the same name, and a document reference the
/// document's (r3's single list resolved both to the document's).
#[test]
fn position_try_names_resolve_in_the_declaring_tree() {
    let doc = build("<style>body { margin: 0 }\
        @position-try --f { left: 200px; top: 0 }\
        #light { position: absolute; left: 999999px; top: 0; width: 5px; height: 5px; position-try-fallbacks: --f }</style>\
        <div id=host></div><div id=light></div>",
        &[("host", "<style>@position-try --f { left: 100px; top: 0 }\
            #shadowed { position: absolute; left: 999999px; top: 0; width: 5px; height: 5px; position-try-fallbacks: --f }</style>\
            <div id=shadowed></div>")]);
    assert_eq!(origin(&doc, "shadowed").0, 100.0, "the shadow tree's own @position-try");
    assert_eq!(origin(&doc, "light").0, 200.0, "the document's @position-try");
}

/// A value that `inherit` (or a `revert-layer` falling back to it) copies
/// from a document-tree parent keeps the document's scope rather than
/// taking the applying shadow sheet's (css-scoping-1 §3.5): the shadow
/// child's inherited `--a` anchors a document reference, as the host's does.
#[test]
fn inherited_and_reverted_names_keep_the_declaring_tree() {
    for rule in ["#c { anchor-name: inherit }",
        "@layer a, b; @layer a { #c { anchor-name: inherit } } @layer b { #c { anchor-name: revert-layer } }"] {
        let shadow = format!("<style>{rule} #c {{ margin-left: 50px; width: 10px; height: 10px }}</style><div id=c></div>");
        let doc = build("<style>body { margin: 0 } .cb { position: relative }\
            #host { anchor-name: --a; display: block }\
            #t { position: absolute; left: anchor(--a left); top: 50px; width: 5px; height: 5px }</style>\
            <div class=cb><div id=host></div><div id=t></div></div>", &[("host", &shadow)]);
        let c = find(&doc.root, "c").expect("#c");
        assert_eq!(c.style.anchor_name, "--a", "{rule}");
        assert_eq!(crate::css::tree_scope::of(&c.style, crate::css::tree_scope::ANCHOR_NAME), 0, "{rule}");
        assert_eq!(origin(&doc, "t").0, 50.0, "{rule}: the last document-scoped --a is the shadow child");
    }
}

/// Pages without shadow roots never stamp a scope: anchor names leave the
/// rare block unallocated.
#[test]
fn documents_without_shadow_roots_stamp_nothing() {
    let mut doc = parse_html("<style>#a { anchor-name: --a }</style><div id=a></div>");
    layout(&mut doc);
    let a = find(&doc.root, "a").expect("#a");
    assert_eq!(a.style.anchor_name, "--a");
    assert!(a.style.rare.is_none(), "no rare block for a document anchor name");
}

/// The lookup table: a nested shadow root's parent is the enclosing shadow
/// root, and resolution walks outward to the document.
#[test]
fn tree_scopes_resolve_outward() {
    let mut doc = parse_html("<div id=outer></div>");
    layout(&mut doc);
    attach(&mut doc, "outer", "<style>@position-try --o { top: 0 }</style><div id=inner></div>");
    let outer = doc.get_element_by_id("outer").unwrap();
    let inner = doc.shadow_query_selector(outer, "#inner").expect("inner host");
    assert!(doc.attach_shadow(inner, ShadowMode::Open).is_some());
    assert!(doc.set_shadow_inner_html(inner, "<style>@position-try --i { top: 0 }</style><p></p>"));
    layout(&mut doc);
    let scopes = crate::css::tree_scope::TreeScopes::build(&doc.root, vec!["doc".to_owned()], &mut |sheet|
        sheet.position_try.iter().map(|rule| rule.name.clone()).collect::<Vec<_>>());
    assert_eq!(scopes.parent(inner), Some(outer));
    assert_eq!(scopes.parent(outer), Some(0));
    assert_eq!(scopes.parent(0), None);
    let named = |from: u32, name: &str| scopes.resolve(from, |names| names.iter().any(|n| n == name).then_some(())).map(|(scope, _)| scope);
    assert_eq!(named(inner, "--i"), Some(inner));
    assert_eq!(named(inner, "--o"), Some(outer));
    assert_eq!(named(inner, "doc"), Some(0));
    assert_eq!(named(outer, "--i"), None, "an outer tree never sees an inner tree's name");
}

/// A shadow tree built from markup (`attachShadow()` + `innerHTML`) keeps
/// its `@position-try` rules: the parsed sheet's merge (`html/public_api.rs`)
/// used to drop them, so its `position-try-fallbacks` named nothing.
#[test]
fn markup_built_shadow_sheets_keep_their_position_try_rules() {
    let mut doc = parse_html("<div id=host></div>");
    layout(&mut doc);
    attach(&mut doc, "host", "<style>@position-try --o { top: 0 } p { color: red }</style><p></p>");
    let host = doc.get_element_by_id("host").unwrap();
    let names = |doc: &Document| doc.find_webcore(host).unwrap().shadow_root.as_ref().unwrap()
        .stylesheet.position_try.iter().map(|rule| rule.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&doc), ["--o"]);
    layout(&mut doc);
    assert_eq!(names(&doc), ["--o"]);
    assert_eq!(doc.find_webcore(host).unwrap().shadow_root.as_ref().unwrap().stylesheet.tree_scope, host);
}

/// The same merge kept `@font-palette-values` and `@font-feature-values`
/// out of markup-built shadow trees (`Stylesheet::absorb_parsed_author`).
#[test]
fn markup_built_shadow_sheets_keep_their_font_at_rules() {
    let mut doc = parse_html("<div id=host></div>");
    layout(&mut doc);
    attach(&mut doc, "host", "<style>@font-palette-values --p { font-family: X; base-palette: 1 }\
        @font-feature-values X { @styleset { fancy: 1 } } p { color: red }</style><p></p>");
    let host = doc.get_element_by_id("host").unwrap();
    let sheet = &doc.find_webcore(host).unwrap().shadow_root.as_ref().unwrap().stylesheet;
    assert_eq!(sheet.font_palette_values.len(), 1, "@font-palette-values");
    assert_eq!(sheet.font_feature_values.len(), 1, "@font-feature-values");
}

/// The opacity an animation sampled on element `id` (`animation_overrides`).
fn sampled_opacity(doc: &Document, id: u32) -> Option<f32> {
    doc.animation_overrides.get(&id)?.iter().find(|(name, _)| name == "opacity")?.1.trim().parse().ok()
}

/// css-scoping-1 §3.5 for `@keyframes` (WPT css-animations
/// `animation-name-in-nested-shadow`, `-in-shadow-part-inner-match`): the
/// document and a shadow root both define `k`; a document element and a
/// host's slotted light child (both styled by the document) take the
/// document's frames, the shadow tree's element its own. A shadow tree
/// without its own `k` resolves outward to the document's.
#[test]
fn same_named_keyframes_resolve_in_each_elements_tree() {
    for (own_frames, inner_expected) in [("@keyframes k { from, to { opacity: 0.75 } }", 0.75), ("", 0.25)] {
        let mut doc = parse_html(&format!("<style>@keyframes k {{ from, to {{ opacity: 0.25 }} }}\
            #light, #slotted {{ animation: k 1s both }}</style>\
            <div id=light></div>\
            <div id=host><template shadowrootmode=open><style>{own_frames} #inner {{ animation: k 1s both }}</style>\
            <div id=inner></div><slot></slot></template><p id=slotted></p></div>"));
        layout(&mut doc);
        let now = std::time::Instant::now();
        doc.sync_animations(now);
        doc.tick_animations(now + std::time::Duration::from_millis(100));
        let host = doc.get_element_by_id("host").unwrap();
        let inner = doc.shadow_query_selector(host, "#inner").expect("#inner");
        let light = doc.get_element_by_id("light").unwrap();
        let slotted = doc.get_element_by_id("slotted").unwrap();
        assert_eq!(sampled_opacity(&doc, light), Some(0.25), "{own_frames:?}: document element");
        assert_eq!(sampled_opacity(&doc, slotted), Some(0.25), "{own_frames:?}: slotted light child");
        assert_eq!(sampled_opacity(&doc, inner), Some(inner_expected), "{own_frames:?}: shadow element");
    }
}

/// A running shadow-tree animation keeps its own tree's frames when the
/// document gains a same-named `@keyframes`, and falls back outward to the
/// document's once its own tree's rule goes (css-scoping-1 §3.5: the name
/// resolves from the referencing tree outward at each sample).
#[test]
fn running_shadow_animation_follows_its_trees_keyframes() {
    let mut doc = parse_html("<div id=host><template shadowrootmode=open>\
        <style>@keyframes k { from, to { opacity: 0.75 } } #inner { animation: k 10s both }</style>\
        <div id=inner></div></template></div>");
    layout(&mut doc);
    let host = doc.get_element_by_id("host").unwrap();
    let inner = doc.shadow_query_selector(host, "#inner").expect("#inner");
    let now = std::time::Instant::now();
    doc.sync_animations(now);
    doc.tick_animations(now + std::time::Duration::from_millis(100));
    assert_eq!(sampled_opacity(&doc, inner), Some(0.75));
    doc.stylesheet.parse_and_add("@keyframes k { from, to { opacity: 0.25 } }");
    doc.sync_animations(now + std::time::Duration::from_millis(150));
    doc.tick_animations(now + std::time::Duration::from_millis(200));
    assert_eq!(sampled_opacity(&doc, inner), Some(0.75), "an outer same-named rule does not win");
    doc.find_webcore_mut(host).unwrap().shadow_root.as_mut().unwrap().stylesheet.keyframes.remove("k");
    doc.sync_animations(now + std::time::Duration::from_millis(250));
    doc.tick_animations(now + std::time::Duration::from_millis(300));
    assert_eq!(sampled_opacity(&doc, inner), Some(0.25), "without its own rule it resolves to the document's");
    assert_eq!(doc.active_animations.len(), 1, "the same animation kept running");
}

/// A running animation whose name keeps its text but changes tree switches
/// frames and keeps running: a `::slotted()` rule now declaring `k` for a
/// light child resolves it in the shadow tree (css-scoping-1 §3.5).
#[test]
fn running_animation_switches_frames_when_its_name_changes_tree() {
    let mut doc = parse_html("<style>@keyframes k { from, to { opacity: 0.25 } } #c { animation: k 10s both }</style>\
        <div id=host><template shadowrootmode=open><style>@keyframes k { from, to { opacity: 0.75 } }</style>\
        <slot></slot></template><p id=c></p></div>");
    layout(&mut doc);
    let c = doc.get_element_by_id("c").unwrap();
    let now = std::time::Instant::now();
    doc.sync_animations(now);
    doc.tick_animations(now + std::time::Duration::from_millis(100));
    assert_eq!(sampled_opacity(&doc, c), Some(0.25));
    let start = doc.active_animations[0].start_time;
    let host = doc.get_element_by_id("host").unwrap();
    let shadow = &mut doc.find_webcore_mut(host).unwrap().shadow_root.as_mut().unwrap().stylesheet;
    // `!important`: a shadow tree's important declaration beats the
    // document's normal one (css-cascade-5 §6.1 context).
    shadow.parse_and_add("::slotted(#c) { animation-name: k !important }");
    shadow.tree_scope = host;
    doc.recascade();
    layout(&mut doc);
    assert_eq!(crate::css::tree_scope::of(&doc.find_webcore(c).unwrap().style, crate::css::tree_scope::ANIMATION_NAME), host);
    doc.sync_animations(now + std::time::Duration::from_millis(150));
    doc.tick_animations(now + std::time::Duration::from_millis(200));
    assert_eq!(sampled_opacity(&doc, c), Some(0.75), "the shadow tree's k");
    assert_eq!(doc.active_animations.len(), 1, "the same animation kept running");
    assert_eq!(doc.active_animations[0].start_time, start);
}

/// The computed `color` of the laid-out box with `id`.
fn color_of(doc: &Document, id: &str) -> Color {
    find(&doc.root, id).unwrap_or_else(|| panic!("#{id}")).style.text.color
}

const GREEN: Color = Color { r: 0, g: 128, b: 0, a: 255 };

/// css-conditional-5 §2.2 for rules of another tree (WPT
/// `container-for-shadow-dom` `#t3`/`#t4`): a `::slotted()` rule's query
/// containers are the slotted element's flat-tree ancestors (its slot), and
/// a `:host` rule's the host's own ancestors. Both rules sat in `@container`
/// and were dropped (or applied unconditionally).
#[test]
fn slotted_and_host_rules_in_container_queries() {
    let doc = build("<style>body { margin: 0 } .c { width: 400px; container-type: inline-size }</style>\
        <div class=c><div id=h3><div id=t3></div></div></div>\
        <div class=c><div id=t4></div></div>\
        <div style='width: 300px; container-type: inline-size'><div id=t4b></div></div>",
        &[("h3", "<style>slot { display: block; width: 200px; container-type: inline-size }\
            @container (width = 200px) { ::slotted(#t3) { color: green } }\
            @container (width = 400px) { ::slotted(#t3) { background-color: red } }</style><slot></slot>"),
          ("t4", "<style>@container (width = 400px) { :host(#t4) { color: green } }</style>"),
          ("t4b", "<style>@container (width = 400px) { :host { color: red } }</style>")]);
    // The completed candidates leave no unrecorded dirty bit (the
    // summary's tree walk panics on a mismatch).
    let _ = doc.has_dirty_layout();
    assert_eq!(color_of(&doc, "t3"), GREEN, "::slotted() queries its slot");
    let t3 = find(&doc.root, "t3").unwrap();
    assert_ne!(t3.style.background.background_color, Color { r: 255, g: 0, b: 0, a: 255 }, "the slot is the nearest container");
    assert_eq!(color_of(&doc, "t4"), GREEN, ":host queries the host's container");
    assert_ne!(color_of(&doc, "t4b"), Color { r: 255, g: 0, b: 0, a: 255 }, "a false :host query applies nothing");
}

/// A slotted element restyled by a document `@container` rule keeps its
/// `::slotted()` declarations: the container pass recomputed it from its own
/// tree's rules alone (`container.rs` `finish_candidate`). The light element
/// is read (computed style); its projected copy in the slot is refreshed
/// only by the next slot resolution.
#[test]
fn container_restyled_slotted_element_keeps_slotted_rules() {
    let doc = build("<style>body { margin: 0 } .c { width: 400px; container-type: inline-size }\
        @container (width = 400px) { #t { outline-color: blue } }</style>\
        <div class=c><div id=h><div id=t></div></div></div>",
        &[("h", "<style>::slotted(#t) { color: green }</style><slot></slot>")]);
    fn light<'a>(node: &'a WebCore, id: &str) -> Option<&'a WebCore> {
        if node.attributes.get("id").is_some_and(|value| value == id) { return Some(node); }
        node.children.iter().find_map(|child| light(child, id))
    }
    let _ = doc.has_dirty_layout();
    let t = light(&doc.root, "t").unwrap();
    assert_eq!(t.style.border.outline_color, Color { r: 0, g: 0, b: 255, a: 255 }, "the document's @container rule");
    assert_eq!(t.style.text.color, GREEN, "the slot's ::slotted() rule");
}

const SHADOW_CONTAINER: &str = "<style>div { width: 200px; container-type: inline-size }</style>";

/// css-conditional-5 §2.2 for `::part()` rules (shadow r5; WPT
/// `container-for-shadow-dom` t5, t8, t9, t11, t12): a `::part()` rule in
/// `@container` queries the part element's flat-tree ancestors, the
/// shadow tree's own containers included. The base cascade dropped these
/// rules and the container pass never evaluated them; the shadow pass ran
/// only for shadow sheets with `@container` rules of their own.
#[test]
fn part_rules_in_container_queries() {
    let html = format!("<style>body {{ margin: 0 }} .c {{ width: 400px; container-type: inline-size }}\
        @container (width = 200px) {{ #h5::part(part) {{ color: green }}\
            #h8::part(part)::before {{ content: 'X'; color: green }}\
            #h9::part(inner-part) {{ color: green }}\
            #h11::part(part) {{ color: green }} }}\
        @container (width = 400px) {{ #h5::part(part) {{ background-color: red }} }}</style>\
        <div class=c><div id=h5><template shadowrootmode=open>{SHADOW_CONTAINER}<div><span id=t5 part=part></span></div></template></div></div>\
        <div class=c><div id=h8><template shadowrootmode=open>{SHADOW_CONTAINER}<div><span id=t8 part=part></span></div></template></div></div>\
        <div class=c><div id=h9><template shadowrootmode=open>{SHADOW_CONTAINER}<div exportparts=inner-part>\
            <template shadowrootmode=open>{SHADOW_CONTAINER}<div><span id=t9 part=inner-part></span></div></template></div></template></div></div>\
        <div class=c><div id=h11><template shadowrootmode=open><style>div {{ width: 200px; container-type: inline-size }} #t11 {{ color: red }}</style>\
            <div><span id=t11 part=part></span></div></template></div></div>\
        <div class=c><div id=h12><template shadowrootmode=open><style>div {{ width: 200px; container-type: inline-size }}\
            @container (width = 200px) {{ :host::part(part) {{ color: green }} }}</style><div><span id=t12 part=part></span></div></template></div></div>");
    let doc = build(&html, &[]);
    let _ = doc.has_dirty_layout();
    assert_eq!(color_of(&doc, "t5"), GREEN, "t5: the shadow tree's container");
    let t5 = find(&doc.root, "t5").unwrap();
    assert_ne!(t5.style.background.background_color, Color { r: 255, g: 0, b: 0, a: 255 }, "t5: the nearest container");
    let t8 = find(&doc.root, "t8").unwrap();
    assert_eq!(t8.style.before_style.as_ref().map(|before| before.text.color), Some(GREEN), "t8: ::part()::before");
    assert_eq!(color_of(&doc, "t9"), GREEN, "t9: forwarded through exportparts");
    assert_eq!(color_of(&doc, "t11"), GREEN, "t11: the outer part rule beats the inner rule");
    assert_eq!(color_of(&doc, "t12"), GREEN, "t12: :host::part() of the host's own sheet");
}

/// A part element restyled by its own tree's `@container` rule keeps the
/// host tree's `::part()` declarations (`container.rs` `finish_candidate`
/// recomputed it from the shadow sheet alone).
#[test]
fn container_restyled_part_element_keeps_part_rules() {
    let doc = build("<style>body { margin: 0 } #h::part(p) { color: green }</style><div id=h>\
        <template shadowrootmode=open><style>div { width: 200px; container-type: inline-size }\
        @container (width = 200px) { #t { outline-color: blue } } #t { color: red }</style>\
        <div><span id=t part=p></span></div></template></div>", &[]);
    let _ = doc.has_dirty_layout();
    let t = find(&doc.root, "t").unwrap();
    assert_eq!(t.style.border.outline_color, Color { r: 0, g: 0, b: 255, a: 255 }, "the shadow tree's @container rule");
    assert_eq!(t.style.text.color, GREEN, "the host tree's ::part() rule");
}

/// A `::part()::before` rule's tree-scoped values take its sheet's tree
/// (css-scoping-1 §3.5): from a shadow tree's sheet, the pseudo's
/// `anchor()` finds that tree's `--a`, not a later document `--a`.
#[test]
fn part_pseudo_element_rules_take_their_sheets_tree() {
    let doc = build("<style>body { margin: 0 } #doc { anchor-name: --a; margin-left: 300px; width: 10px; height: 10px }</style>\
        <div id=outer><template shadowrootmode=open><style>#anc { anchor-name: --a; margin-left: 100px; width: 10px; height: 10px }\
        #inner::part(p)::before { content: ''; position: absolute; left: anchor(--a left); top: 50px; width: 5px; height: 5px }</style>\
        <div id=anc></div><div id=inner><template shadowrootmode=open><span part=p></span></template></div></template></div>\
        <div id=doc></div>", &[]);
    let inner = find(&doc.root, "inner").unwrap();
    let span = inner.shadow_root.as_ref().unwrap().children.iter().find(|child| child.tag == "span").expect("part");
    let before = span.style.before_style.as_ref().expect("::before style");
    assert_eq!(crate::css::tree_scope::of(before, crate::css::tree_scope::ANCHOR_NAME), 0);
    let CssLength::Anchor(anchor) = &before.box_.left else { panic!("left: {:?}", before.box_.left) };
    assert_eq!(crate::css::tree_scope::decode(anchor.raw_scope()), find(&doc.root, "outer").unwrap().node_id,
        "the outer shadow tree's scope");
    fn pseudo(node: &WebCore) -> Option<&WebCore> {
        if node.tag == "::before" { return Some(node); }
        node.shadow_root.as_deref().and_then(|shadow| shadow.children.iter().find_map(pseudo))
            .or_else(|| node.children.iter().find_map(pseudo))
    }
    assert_eq!(pseudo(&doc.root).expect("::before box").layout.border_rect.x, 100.0);
}

/// `@position-try` rules and popover invokers belong to the engine that
/// laid the document out (`LayoutEngine::anchor_inputs`), not to a
/// thread-local the last layout on the thread replaced: an anchored
/// relayout of document A after document B's layout (an iframe laid out
/// inside A's layout) still uses A's.
#[test]
fn anchor_inputs_stay_with_their_documents_engine() {
    use crate::types::Rect;
    let page = |left: u32| format!("<style>body {{ margin: 0 }} #cb {{ position: relative; width: 400px; height: 100px }}\
        @position-try --f {{ left: {left}px; top: 0 }}\
        #t {{ position: absolute; left: 999999px; top: 0; width: 5px; height: 5px; position-try-fallbacks: --f }}\
        #p {{ position: fixed; position-area: center bottom; width: 100px; height: 50px; margin: 0; padding: 0; border: none }}\
        #b {{ display: block; margin: 30px 0 0 40px; width: 100px; height: 50px; border: none; padding: 0 }}</style>\
        <div id=cb><div id=t></div></div><div id=p popover></div><button id=b popovertarget=p></button>");
    let new_engine = || { let mut engine = LayoutEngine::new(); engine.viewport_w = 800.0; engine.viewport_h = 600.0; engine };
    let mut a = parse_html(&page(100));
    let mut engine_a = new_engine();
    engine_a.layout(&mut a, 800.0);
    let (p, b) = (a.get_element_by_id("p").unwrap(), a.get_element_by_id("b").unwrap());
    a.click(b);
    assert!(a.popover_open(p));
    engine_a.layout(&mut a, 800.0);
    let popover = |doc: &Document| { let rect = doc.get_box_by_id(p).unwrap().layout.border_rect; (rect.x, rect.y) };
    let t_x = |doc: &Document| find(&doc.root, "t").unwrap().layout.border_rect.x - find(&doc.root, "cb").unwrap().layout.border_rect.x;
    // Below its invoker (`position-area: center bottom`), past the 100px #cb.
    assert_eq!(popover(&a), (40.0, 180.0));
    assert_eq!(t_x(&a), 100.0);
    let mut other = parse_html(&page(200));
    new_engine().layout(&mut other, 800.0);
    // A's own anchored placement after B's layout.
    crate::layout::anchor_position::place_anchored(&engine_a, &mut a.root, Rect::new(0.0, 0.0, 800.0, 600.0),
        true, true, 16.0, 16.0, Some((0.0, 0.0)));
    let cb = a.get_element_by_id("cb").unwrap();
    let cb = a.get_box_by_id_mut(cb).unwrap();
    let containing = cb.layout.border_rect;
    crate::layout::anchor_position::place_anchored(&engine_a, cb, containing, true, false, 16.0, 16.0, None);
    assert_eq!(popover(&a), (40.0, 180.0), "A's popover keeps its invoker");
    assert_eq!(t_x(&a), 100.0, "A's @position-try rule");
}

/// The light-tree box with `id` (not its projected copy).
fn light<'a>(node: &'a WebCore, id: &str) -> Option<&'a WebCore> {
    if node.attributes.get("id").is_some_and(|value| value == id) { return Some(node); }
    node.children.iter().find_map(|child| light(child, id))
}

/// Every box with `id`: the light one and its projected copies.
fn all<'a>(node: &'a WebCore, id: &str, out: &mut Vec<&'a WebCore>) {
    if node.attributes.get("id").is_some_and(|value| value == id) { out.push(node); }
    if let Some(shadow) = node.shadow_root.as_deref() { for child in &shadow.children { all(child, id, out); } }
    for child in &node.children { all(child, id, out); }
}

/// WPT `container-name-tree-scoped` t2: container names are not tree-scoped
/// (css-conditional-5 §2.2), so a `container-name` a `::slotted()` rule sets
/// on a slotted size container answers the document's named query from
/// that container's light child, in the light tree and its projected copy.
#[test]
fn slotted_container_name_answers_an_outer_named_query() {
    let doc = build("<style>body { margin: 0 } #h > div { container-type: inline-size } #t2 { color: red }\
        @container foo (width > 0px) { #t2 { color: green } }</style>\
        <div id=h><template shadowrootmode=open><style>::slotted(div) { container-name: foo }</style><slot></slot></template>\
        <div id=c><div id=t2></div></div></div>", &[]);
    assert_eq!(light(&doc.root, "c").unwrap().style.container_name, "foo");
    let mut boxes = Vec::new();
    all(&doc.root, "t2", &mut boxes);
    for t2 in boxes {
        assert_eq!(t2.style.text.color, GREEN, "t2 (projected: {})", crate::types::slots::is_projected_slot_subtree(t2));
    }
}

/// A slotted size container re-resolved by layout at its size (its own
/// pseudo-element rules, WPT `pseudo-elements-002`) keeps its `::slotted()`
/// declarations, and its slot's `@container` `::slotted()::before` rule
/// queries it (WPT `container-for-shadow-dom` t6).
#[test]
fn deferred_slotted_size_container_keeps_slotted_rules() {
    let doc = build("<style>body { margin: 0 } #t6 { width: 400px; container-type: inline-size }\
        @container (width = 400px) { #t6::after { content: 'Y' } }</style>\
        <div id=h><template shadowrootmode=open><style>slot { display: block; width: 200px; container-type: inline-size }\
        ::slotted(#t6) { color: green }\
        @container (width = 400px) { ::slotted(#t6)::before { content: 'X'; color: green } }</style><slot></slot></template>\
        <div id=t6></div></div>", &[]);
    let _ = doc.has_dirty_layout();
    let mut boxes = Vec::new();
    all(&doc.root, "t6", &mut boxes);
    assert!(!boxes.is_empty());
    for t6 in boxes {
        let projected = crate::types::slots::is_projected_slot_subtree(t6);
        assert_eq!(t6.style.text.color, GREEN, "::slotted(#t6) (projected: {projected})");
        assert_eq!(t6.style.before_style.as_ref().map(|before| before.text.color), Some(GREEN),
            "::slotted(#t6)::before (projected: {projected})");
        assert!(t6.style.after_style.is_some(), "#t6::after (projected: {projected})");
    }
}

/// WPT `container-name-tree-scoped` t1: a shadow host that is a size
/// container answers the document's query from its slotted light child (the
/// host is a flat-tree ancestor of the slot, css-conditional-5 §2.2), here
/// with the name set by the shadow tree's `:host` rule, and unnamed.
#[test]
fn host_container_answers_its_slotted_childs_query() {
    for (host_rule, query) in [(":host { container-name: foo }", "foo (width > 0px)"), ("", "(width > 0px)")] {
        let html = format!("<!doctype html><div id=h><template shadowrootmode=open><style>{host_rule}</style>\
            <slot></slot></template><div id=t1></div></div>\
            <style>#h {{ container-type: inline-size }} #t1 {{ color: red }} @container {query} {{ #t1 {{ color: green }} }}</style>");
        let mut renderer = crate::renderer::Renderer::new();
        let mut doc = renderer.load_html_with_base(&html, "file:///", 800.0, 600.0);
        renderer.layout_engine().layout(&mut doc, 800.0);
        doc.update_computed_style(renderer.layout_engine());
        let t1 = doc.get_element_by_id("t1").unwrap();
        let mut boxes = Vec::new();
        all(&doc.root, "t1", &mut boxes);
        let colors: Vec<_> = boxes.iter().map(|node| (crate::types::slots::is_projected_slot_subtree(node), node.style.text.color)).collect();
        let host = light(&doc.root, "h").unwrap();
        assert_eq!(doc.computed_style_property_current(t1, "color"), "rgb(0, 128, 0)",
            "{query}: boxes {colors:?}, host {:?} {:?} {:?}", host.style.container_type, host.style.container_name, host.layout.content_rect);
        for (projected, color) in colors { assert_eq!(color, GREEN, "{query}: projected {projected}"); }
    }
}

/// [`host_container_answers_its_slotted_childs_query`] in the replay's
/// flow (WPT `container-name-tree-scoped` t1/t4). Fresh loads, extra layouts
/// and the flushing read are green; after a restyle (a class on the root, as
/// the testharness runner adds `reftest-wait`) layout's interleaved
/// resolution of the host container restyles its LIGHT child, and the host
/// now projects its slots again (`InterleavedContainerResolution::resolve`)
/// so the copy that renders and `getComputedStyle` reads is green too
/// (OG-shadow "copy refresh after a container restyle", fixed shadow r7).
#[test]
fn host_container_slotted_query_variants() {
    let mut report = Vec::new();
    for (label, wrap) in [("plain", false), ("nested", true)] {
        let host = "<div id=h><template shadowrootmode=open><slot></slot></template><div id=t1></div></div>";
        let body = if wrap { format!("<div id=w>{host}</div>") } else { host.to_string() };
        let html = format!("<!doctype html>{body}<style>#h {{ container-type: inline-size }} #t1 {{ color: red }} \
            @container (width > 0px) {{ #t1 {{ color: green }} }}</style>");
        let mut renderer = crate::renderer::Renderer::new();
        let mut doc = renderer.load_html_with_base(&html, "file:///", 800.0, 600.0);
        let t1 = doc.get_element_by_id("t1").unwrap();
        for step in 0..3 {
            renderer.layout_engine().layout(&mut doc, 800.0);
            doc.update_computed_style(renderer.layout_engine());
            let mut boxes = Vec::new();
            all(&doc.root, "t1", &mut boxes);
            let colors: Vec<_> = boxes.iter().map(|node| (crate::types::slots::is_projected_slot_subtree(node), node.style.text.color.g)).collect();
            report.push(format!("{label} layout{step}: current={} boxes={colors:?}", doc.computed_style_property_current(t1, "color")));
        }
        report.push(format!("{label} flushed: {}", doc.computed_style_property(t1, "color")));
        // The replay runner's testharness flow: a class on the root (an
        // incremental restyle), then layout and a computed-style update.
        let root = doc.document_element().unwrap();
        doc.class_list_add(root, "reftest-wait");
        for step in 0..2 {
            renderer.layout_engine().layout(&mut doc, 800.0);
            doc.update_computed_style(renderer.layout_engine());
            let mut boxes = Vec::new();
            all(&doc.root, "t1", &mut boxes);
            let colors: Vec<_> = boxes.iter().map(|node| (crate::types::slots::is_projected_slot_subtree(node), node.style.text.color.g)).collect();
            report.push(format!("{label} after root class {step}: current={} boxes={colors:?}", doc.computed_style_property_current(t1, "color")));
        }
    }
    let text = report.join("\n");
    assert!(!text.contains("255, 0, 0"), "{text}");
}

/// css-values-5 §9 (WPT css-values `calc-sibling-function-in-shadow-dom`):
/// `sibling-index()`/`sibling-count()` in a `::slotted()` rule count the
/// slotted element's own DOM siblings. They resolved to 0 when the
/// document's sheet had no tree-counting function of its own.
#[test]
fn tree_counting_in_slotted_rules_counts_the_light_siblings() {
    let doc = build("<div id=host><div></div><div></div><div slot=unknown></div><div id=target></div><div></div>\
        <template shadowrootmode=open><style>slot::slotted(*) { z-index: sibling-index(); order: sibling-count() }</style>\
        <section><div></div><slot></slot></section></template></div>", &[]);
    let target = light(&doc.root, "target").unwrap();
    assert_eq!(target.style.box_.z_index, 4, "sibling-index()");
    assert_eq!(target.style.layout.order, 5, "sibling-count()");
}

/// css-values-5 §9 at re-projection: the inner tree's `::slotted()` level
/// reaches `#x` through the outer tree's slot (it is applied at projection,
/// `types/slots.rs` `style_flattened_slottable`), and still counts `#x`'s own
/// light siblings (2nd of 2), not 0.
#[test]
fn tree_counting_in_reprojected_slotted_rules_counts_the_light_siblings() {
    let doc = build("<div id=outer><span></span><span id=x></span>\
        <template shadowrootmode=open><div id=inner><slot></slot>\
        <template shadowrootmode=open><style>::slotted(*) { z-index: sibling-index(); order: sibling-count() }</style>\
        <slot></slot></template></div></template></div>", &[]);
    let mut boxes = Vec::new();
    all(&doc.root, "x", &mut boxes);
    let deepest = boxes.iter().filter(|node| crate::types::slots::is_projected_slot_subtree(node))
        .map(|node| (node.style.box_.z_index, node.style.layout.order)).collect::<Vec<_>>();
    assert!(deepest.contains(&(2, 2)), "projected copies (z-index, order): {deepest:?}");
}

/// [`slotted_container_name_answers_an_outer_named_query`] through the
/// renderer's own engine, as `getComputedStyle()` reads it (the WPT static
/// assert probe's flow: one engine, load, layout, computed-style update).
#[test]
fn slotted_container_name_answers_an_outer_named_query_in_computed_style() {
    let html = "<!doctype html><div id=h><template shadowrootmode=open><style>::slotted(div) { container-name: foo }</style>\
        <slot></slot></template><div><div id=t2></div></div></div>\
        <style>#h > div { container-type: inline-size } #t2 { color: red } @container foo (width > 0px) { #t2 { color: green } }</style>";
    let mut renderer = crate::renderer::Renderer::new();
    let mut doc = renderer.load_html_with_base(html, "file:///", 800.0, 600.0);
    renderer.layout_engine().layout(&mut doc, 800.0);
    doc.update_computed_style(renderer.layout_engine());
    let t2 = doc.get_element_by_id("t2").unwrap();
    let mut boxes = Vec::new();
    all(&doc.root, "t2", &mut boxes);
    let colors: Vec<_> = boxes.iter().map(|node| (crate::types::slots::is_projected_slot_subtree(node), node.style.text.color)).collect();
    assert_eq!(doc.computed_style_property_current(t2, "color"), "rgb(0, 128, 0)", "boxes: {colors:?}");
}

/// WPT css-cascade `scope-part`: in a prelude-less `@scope` whose `<style>`
/// is a host's child, `:scope::part(x)` matches that host (css-cascade-6
/// §2.5), so the host's parts take the rule; a nested host's own `@scope`
/// styles its own parts. The `::part()` host side was matched without a
/// scoping root, so `:scope` never matched.
#[test]
fn scoped_part_rules_match_their_implicit_scoping_root() {
    const PARTS: &str = "<template shadowrootmode=open><div part=a></div><div part=b></div></template>";
    let style = |color: &str| format!("<style>@scope {{ :scope::part(a), :scope::part(b) {{ background-color: {color} }} }}</style>");
    let doc = build(&format!("<div id=h1>{PARTS}{}</div>\
        <div id=h2>{PARTS}{}<div id=h3>{PARTS}{}</div></div>", style("blue"), style("red"), style("blue")), &[]);
    let parts = |id: &str| find(&doc.root, id).unwrap().shadow_root.as_ref().unwrap().children.iter()
        .filter(|child| child.attributes.contains_key("part")).map(|part| part.style.background.background_color).collect::<Vec<_>>();
    let (blue, red) = (Color { r: 0, g: 0, b: 255, a: 255 }, Color { r: 255, g: 0, b: 0, a: 255 });
    assert_eq!(parts("h1"), [blue, blue], "the host's own scoped rule");
    assert_eq!(parts("h2"), [red, red], "the outer host's scoped rule");
    assert_eq!(parts("h3"), [blue, blue], "the nested host's own scoped rule, not its ancestor's");
}

/// WPT css-cascade `scope-part` (last case): a `<style>` below the top of a
/// declarative shadow tree (here a nested host's light child) is one of the
/// tree's sheets, and its prelude-less `@scope` scopes to its parent
/// (css-cascade-6 §2.2.1). Only top-level `<style>`s were collected.
#[test]
fn nested_declarative_shadow_style_scopes_to_its_parent() {
    let doc = build("<div id=outer><template shadowrootmode=open>\
        <p id=inner><template shadowrootmode=open><i></i></template>\
        <style>@scope { :scope { background-color: rgb(255, 0, 0) } }</style></p>\
        <p id=other></p></template></div>", &[]);
    let shadow = find(&doc.root, "outer").unwrap().shadow_root.as_ref().unwrap();
    let color = |id: &str| shadow.children.iter().find(|c| c.attributes.get("id").map(String::as_str) == Some(id))
        .unwrap().style.background.background_color;
    assert_eq!(color("inner"), Color { r: 255, g: 0, b: 0, a: 255 }, "the style's parent is its scoping root");
    assert_eq!(color("other"), Color { r: 0, g: 0, b: 0, a: 0 }, "not the host or the tree");
}

/// WPT css-animations `keyframes-tree-scoped-property-with-var` (shadow r6):
/// a `position-try-fallbacks` name sampled from a shadow tree's keyframes
/// resolves in that tree, so the shadow `@position-try --f` applies, not
/// the document's rule of the same name.
#[test]
fn keyframe_sampled_names_resolve_in_the_keyframes_tree() {
    let doc = build("<style>body { margin: 0 }\
        @position-try --f { left: 200px; top: 0 }</style><div id=host></div>",
        &[("host", "<style>@position-try --f { left: 100px; top: 0 }\
            @keyframes k { from { position-try-fallbacks: var(--none, --f) } }\
            #shadowed { position: absolute; left: 999999px; top: 0; width: 5px; height: 5px;\
              animation: k 1000s step-end }</style><div id=shadowed></div>")]);
    assert_eq!(origin(&doc, "shadowed").0, 100.0, "the shadow tree's own @position-try");
}

/// WPT `container-for-shadow-dom` `#pseudo-1`/`#pseudo-2` (css-pseudo-4 §2,
/// css-conditional-5 §2.2): getComputedStyle of a `::before` with no
/// `content` (no box) still reads its rules, `@container` ones included,
/// with the originating element as the first container candidate and then
/// its flat-tree ancestors (here a shadow-tree container around the slot).
#[test]
fn content_less_before_reads_its_container_rules_in_computed_style() {
    let html = "<!doctype html><div><template shadowrootmode=open><style>.container { width: 400px; container-type: inline-size }</style>\
        <div class=container><slot></slot></div></template>\
        <style>@container (width = 200px) { #p1::before { color: green } } @container (width = 400px) { #p2::before { color: green } }\
        #p1 { container-type: inline-size; width: 200px } #p3::before { color: green } #p4 { color: blue }</style>\
        <div id=p1></div><div id=p2></div><div id=p3></div><div id=p4></div></div>";
    let mut renderer = crate::renderer::Renderer::new();
    let mut doc = renderer.load_html_with_base(html, "file:///", 800.0, 600.0);
    renderer.layout_engine().layout(&mut doc, 800.0);
    doc.update_computed_style(renderer.layout_engine());
    let read = |doc: &crate::Document, id: &str| doc.computed_style_pseudo_property_current(
        doc.get_element_by_id(id).unwrap(), "::before", "color");
    assert_eq!(read(&doc, "p1"), "rgb(0, 128, 0)", "originating element first");
    assert_eq!(read(&doc, "p2"), "rgb(0, 128, 0)", "flat-tree ancestors");
    assert_eq!(read(&doc, "p3"), "rgb(0, 128, 0)", "plain rule");
    assert_eq!(read(&doc, "p4"), "rgb(0, 0, 255)", "no rule: inherits");
    assert_eq!(doc.computed_style_pseudo_property_current(doc.get_element_by_id("p3").unwrap(), "::before", "content"), "none");
}
