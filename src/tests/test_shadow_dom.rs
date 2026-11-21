use crate::css::apply_cascade_vp;
use crate::layout::LayoutEngine;
use crate::types::*;
use crate::{Document, parse_html};

fn layout_html(html: &str, width: f32) -> Document {
    let mut doc = parse_html(html);
    apply_cascade_vp(
        &mut doc.root,
        &doc.stylesheet,
        None,
        16.0,
        width,
        900.0,
        0,
        false,
    );
    let mut eng = LayoutEngine::new();
    eng.viewport_h = 900.0;
    eng.layout(&mut doc, width);
    doc
}

fn find_by_tag<'a>(node: &'a WebCore, tag: &str) -> Option<&'a WebCore> {
    if node.tag == tag {
        return Some(node);
    }
    for child in &node.children {
        if let Some(n) = find_by_tag(child, tag) {
            return Some(n);
        }
    }
    // Also search shadow tree
    if let Some(ref sr) = node.shadow_root {
        for child in &sr.children {
            if let Some(n) = find_by_tag(child, tag) {
                return Some(n);
            }
        }
    }
    None
}

fn find_by_id<'a>(node: &'a WebCore, id: &str) -> Option<&'a WebCore> {
    if node.attributes.get("id").map(|s| s.as_str()) == Some(id) {
        return Some(node);
    }
    for child in &node.children {
        if let Some(n) = find_by_id(child, id) {
            return Some(n);
        }
    }
    if let Some(ref sr) = node.shadow_root {
        for child in &sr.children {
            if let Some(n) = find_by_id(child, id) {
                return Some(n);
            }
        }
    }
    None
}

fn find_composed_by_id<'a>(node: &'a WebCore, id: &str) -> Option<&'a WebCore> {
    if node.attributes.get("id").map(|s| s.as_str()) == Some(id) {
        return Some(node);
    }
    if let Some(ref sr) = node.shadow_root {
        for child in &sr.children {
            if let Some(n) = find_composed_by_id(child, id) {
                return Some(n);
            }
        }
    }
    for child in &node.children {
        if let Some(n) = find_composed_by_id(child, id) {
            return Some(n);
        }
    }
    None
}

// ── Phase 1: Shadow root structure ──────────────────────────────────────────

#[test]
fn declarative_shadow_dom_creates_shadow_root() {
    let doc = layout_html(
        r#"
        <div id="host">
            <template shadowrootmode="open">
                <p>Shadow content</p>
            </template>
            <span>Light content</span>
        </div>
    "#,
        400.0,
    );
    let host = find_by_id(&doc.root, "host").unwrap();
    assert!(host.shadow_root.is_some(), "host should have a shadow root");
    let sr = host.shadow_root.as_ref().unwrap();
    assert_eq!(sr.mode, ShadowMode::Open);
    // Shadow tree should contain the <p>
    assert!(
        sr.children.iter().any(|c| c.tag == "p"),
        "shadow tree should have <p>"
    );
    // Light DOM children should still be in node.children
    assert!(
        host.children.iter().any(|c| c.tag == "span"),
        "light DOM span should remain"
    );
}

#[test]
fn closed_shadow_mode() {
    let doc = layout_html(
        r#"
        <div id="host">
            <template shadowrootmode="closed">
                <p>Hidden</p>
            </template>
        </div>
    "#,
        400.0,
    );
    let host = find_by_id(&doc.root, "host").unwrap();
    let sr = host.shadow_root.as_ref().unwrap();
    assert_eq!(sr.mode, ShadowMode::Closed);
}

// ── Phase 2: Style scoping ──────────────────────────────────────────────────

#[test]
fn document_styles_do_not_leak_into_shadow() {
    let doc = layout_html(
        r#"
        <style>.test { color: green; }</style>
        <div id="host">
            <template shadowrootmode="open">
                <div class="test" id="shadow-div">Text</div>
            </template>
        </div>
    "#,
        400.0,
    );
    let shadow_div = find_by_id(&doc.root, "shadow-div").unwrap();
    // The document rule .test { color: green } should NOT apply inside shadow
    assert_ne!(
        shadow_div.style.text.color,
        Color::rgb(0, 128, 0),
        "document styles should not leak into shadow tree"
    );
}

#[test]
fn shadow_styles_do_not_leak_out() {
    let doc = layout_html(
        r#"
        <div id="host">
            <template shadowrootmode="open">
                <style>.external { color: red; }</style>
                <p>Shadow</p>
            </template>
        </div>
        <div class="external" id="outside">Outside</div>
    "#,
        400.0,
    );
    let outside = find_by_id(&doc.root, "outside").unwrap();
    // Shadow rule .external { color: red } should NOT apply outside
    assert_ne!(
        outside.style.text.color,
        Color::rgb(255, 0, 0),
        "shadow styles should not leak outside"
    );
}

#[test]
fn shadow_scoped_styles_apply_inside() {
    let doc = layout_html(
        r#"
        <div id="host">
            <template shadowrootmode="open">
                <style>p { font-size: 24px; }</style>
                <p id="shadow-p">Big text</p>
            </template>
        </div>
    "#,
        400.0,
    );
    let p = find_by_id(&doc.root, "shadow-p").unwrap();
    let fs = p.style.font_size_px(16.0, 16.0);
    assert!(
        (fs - 24.0).abs() < 0.1,
        "shadow scoped style should apply: expected 24px, got {}",
        fs
    );
}

#[test]
fn inherited_properties_cross_shadow_boundary() {
    let doc = layout_html(
        r#"
        <div id="host" style="font-size: 20px;">
            <template shadowrootmode="open">
                <span id="shadow-span">Text</span>
            </template>
        </div>
    "#,
        400.0,
    );
    let span = find_by_id(&doc.root, "shadow-span").unwrap();
    let fs = span.style.font_size_px(16.0, 16.0);
    assert!(
        (fs - 20.0).abs() < 0.1,
        "font-size should inherit across shadow boundary: expected 20px, got {}",
        fs
    );
}

// ── Phase 3: Layout with shadow DOM ─────────────────────────────────────────

#[test]
fn shadow_content_is_laid_out() {
    let doc = layout_html(
        r#"
        <div id="host" style="width: 200px;">
            <template shadowrootmode="open">
                <p id="shadow-p">Shadow paragraph</p>
            </template>
            <span>Not visible (no slot)</span>
        </div>
    "#,
        400.0,
    );
    let host = find_by_id(&doc.root, "host").unwrap();
    // Host should have height from shadow content (at least one line of text)
    assert!(
        host.layout.content_rect.h > 10.0,
        "host height should include shadow content: got {}",
        host.layout.content_rect.h
    );
}

#[test]
fn inline_shadow_host_lays_out_its_inline_children() {
    let doc = layout_html(
        r#"
        <p id="before">Description</p>
        <x-controls id="host"><template shadowrootmode="open">
            <button id="first">First</button><button id="second">Second</button>
        </template></x-controls>
        <p id="after">After</p>
        "#,
        400.0,
    );
    let before = find_by_id(&doc.root, "before").unwrap();
    let host = find_by_id(&doc.root, "host").unwrap();
    let first = find_by_id(&doc.root, "first").unwrap();
    let second = find_by_id(&doc.root, "second").unwrap();
    let after = find_by_id(&doc.root, "after").unwrap();
    assert!(
        first.layout.border_rect.w > 0.0,
        "first shadow button has no box: host={:?} display={:?}, first={:?} display={:?}",
        host.layout.border_rect,
        host.style.box_.display,
        first.layout.border_rect,
        first.style.box_.display
    );
    assert!(
        second.layout.border_rect.w > 0.0,
        "second shadow button has no box"
    );
    assert!(
        first.layout.border_rect.y >= before.layout.border_rect.bottom(),
        "shadow controls overlap preceding paragraph"
    );
    assert!(
        after.layout.border_rect.y >= first.layout.border_rect.bottom(),
        "following paragraph overlaps shadow controls"
    );
}

#[test]
fn light_dom_hidden_without_slot() {
    let doc = layout_html(
        r#"
        <div id="host">
            <template shadowrootmode="open">
                <p>Only shadow</p>
            </template>
            <span id="light">Should not appear</span>
        </div>
    "#,
        400.0,
    );
    let host = find_by_id(&doc.root, "host").unwrap();
    // The light span should not contribute to host height
    // Only the shadow <p> should be visible
    // The shadow <p> content is rendered via the host's layout (which swaps
    // shadow children into node.children during layout). We verify by checking
    // that the host itself has height (from shadow content).
    assert!(
        host.layout.content_rect.h > 10.0,
        "host should have height from shadow content: got {}",
        host.layout.content_rect.h
    );
}

// ── Phase 4: Slot projection ────────────────────────────────────────────────

#[test]
fn default_slot_projects_light_dom() {
    let doc = layout_html(
        r#"
        <div id="host">
            <template shadowrootmode="open">
                <slot></slot>
            </template>
            <p>Projected content</p>
        </div>
    "#,
        400.0,
    );
    let host = find_by_id(&doc.root, "host").unwrap();
    // Host should have height from projected content (light DOM <p> via slot)
    assert!(
        host.layout.content_rect.h > 10.0,
        "host should have height from slotted content: got {}",
        host.layout.content_rect.h
    );
}

#[test]
fn named_slot_projects_matching_content() {
    let doc = layout_html(
        r#"
        <div id="host">
            <template shadowrootmode="open">
                <slot name="title"></slot>
                <slot></slot>
            </template>
            <h2 slot="title">Title</h2>
            <p>Body content</p>
        </div>
    "#,
        400.0,
    );
    let host = find_by_id(&doc.root, "host").unwrap();
    // Host should have height from both named and default slots
    assert!(
        host.layout.content_rect.h > 20.0,
        "host should have height from slotted content: got {}",
        host.layout.content_rect.h
    );
}

#[test]
fn slotted_light_dom_keeps_document_styles_in_composed_layout() {
    let html = r#"
        <style>
            #host { display: block; position: relative; width: 360px; }
            .panel { display: grid; grid-template-columns: repeat(3, 1fr); padding: 16px; gap: 12px; }
            .item { height: 20px; }
        </style>
        <div id="host">
            <template shadowrootmode="open">
                <slot name="dropdown"></slot>
            </template>
            <div id="panel" slot="dropdown" class="panel">
                <div class="item"></div><div class="item"></div><div class="item"></div>
            </div>
        </div>
    "#;
    let doc = layout_html(html, 400.0);
    let panel = find_composed_by_id(&doc.root, "panel").unwrap();
    assert_eq!(panel.style.box_.display, Display::Grid);
    assert_eq!(panel.style.spacing.padding_top.resolve(16.0, 400.0, 16.0), 16.0);
    assert!(
        panel.layout.border_rect.w > 0.0 && panel.layout.border_rect.h > 0.0,
        "projected slotted panel should keep its styled composed layout, got {:?}",
        panel.layout.border_rect
    );

    let mut doc = doc;
    apply_cascade_vp(
        &mut doc.root,
        &doc.stylesheet,
        None,
        16.0,
        400.0,
        900.0,
        0,
        false,
    );
    let mut eng = LayoutEngine::new();
    eng.viewport_h = 900.0;
    eng.layout(&mut doc, 400.0);
    let panel = find_composed_by_id(&doc.root, "panel").unwrap();
    assert_eq!(
        panel.style.spacing.padding_top.resolve(16.0, 400.0, 16.0),
        16.0,
        "projected light DOM must not be recascaded with the shadow stylesheet"
    );
    assert!(panel.layout.border_rect.w > 0.0 && panel.layout.border_rect.h > 0.0);
}

#[test]
fn large_stylesheet_recascade_preserves_projected_document_styles() {
    let mut css = String::from(
        r#"
            #host { display: block; position: relative; width: 360px; }
            .panel { display: grid; grid-template-columns: repeat(3, 1fr); padding: 16px; gap: 12px; }
            .item { height: 20px; }
        "#,
    );
    for i in 0..1100 {
        css.push_str(&format!(".dummy-{i} {{ color: rgb(1, 2, 3); }}\n"));
    }

    let html = format!(
        r#"
        <style>{css}</style>
        <div id="host">
            <template shadowrootmode="open">
                <slot name="dropdown"></slot>
            </template>
            <div id="panel" slot="dropdown" class="panel">
                <div class="item"></div><div class="item"></div><div class="item"></div>
            </div>
        </div>
    "#
    );
    let mut doc = layout_html(&html, 400.0);

    apply_cascade_vp(
        &mut doc.root,
        &doc.stylesheet,
        None,
        16.0,
        400.0,
        900.0,
        0,
        false,
    );
    let mut eng = LayoutEngine::new();
    eng.viewport_h = 900.0;
    eng.layout(&mut doc, 400.0);

    let panel = find_composed_by_id(&doc.root, "panel").unwrap();
    assert_eq!(panel.style.box_.display, Display::Grid);
    assert_eq!(
        panel.style.spacing.padding_top.resolve(16.0, 400.0, 16.0),
        16.0,
        "large-sheet recascade must not feed projected light DOM stale match sets by node id"
    );
    assert!(panel.layout.border_rect.w > 0.0 && panel.layout.border_rect.h > 0.0);
}

#[test]
fn slotted_selector_styles_projected_light_dom() {
    let doc = layout_html(
        r#"
        <div id="host">
            <template shadowrootmode="open">
                <style>
                    slot::slotted(.panel) {
                        display: none;
                        color: rgb(7, 8, 9);
                    }
                </style>
                <slot></slot>
            </template>
            <div id="panel" class="panel">Panel</div>
        </div>
    "#,
        400.0,
    );
    let panel = find_composed_by_id(&doc.root, "panel").unwrap();
    assert_eq!(panel.style.box_.display, Display::None);
    assert_eq!(
        panel.style.text.color,
        Color {
            r: 7,
            g: 8,
            b: 9,
            a: 255,
        }
    );
}

#[test]
fn slotted_rules_do_not_style_ordinary_document_svg_or_shift_column_navigation() {
    for filler_count in [0, 300] {
        let filler = (0..filler_count)
            .map(|i| format!(".unused-{i} {{ color:blue }}"))
            .collect::<String>();
        let source = format!(r#"<style>{filler}
            body {{margin:0}}
            #rail {{position:fixed;left:0;top:0;bottom:0;width:92px;padding:20px 0;display:flex;flex-direction:column;align-items:flex-start}}
            #nav {{width:92px;height:300px}}
            #bottom {{height:40px;width:92px;margin-top:auto}}
            :is(.swiper-button-prev,.swiper-button-next) ::slotted(svg) {{width:100%;height:100%;color:red}}
            </style><div id="rail"><svg id="logo" width="92" height="96" viewBox="0 0 92 96"></svg>
            <nav id="nav">Navigation</nav><div id="bottom">All links</div></div>"#);
        let mut doc = parse_html(&source);
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 820.0;
        let logo = doc.get_element_by_id("logo").unwrap();
        let nav = doc.get_element_by_id("nav").unwrap();
        let bottom = doc.get_element_by_id("bottom").unwrap();
        for width in [1280.0, 900.0, 1280.0] {
            engine.layout(&mut doc, width);
            let svg = doc.get_node(logo).unwrap();
            assert_eq!(svg.style.box_.height, CssLength::Px(96.0));
            assert_eq!(svg.layout.border_rect.h, 96.0);
            assert_eq!(doc.get_node(nav).unwrap().layout.border_rect.y, 116.0);
            assert_eq!(doc.get_node(bottom).unwrap().layout.border_rect.y, 760.0);
        }
    }
}

#[test]
fn slotted_media_rules_use_layout_viewport_and_update_after_resize() {
    let html = r#"
        <div id="host">
            <template shadowrootmode="open">
                <style>
                    @media (max-width: 599px) {
                        slot::slotted(.panel) { color: rgb(7, 8, 9); }
                    }
                    @media (min-width: 600px) {
                        slot::slotted(.panel) { color: rgb(11, 12, 13); }
                    }
                </style>
                <slot></slot>
            </template>
            <div id="panel" class="panel">Panel</div>
        </div>
    "#;
    let mut doc = layout_html(html, 400.0);
    let panel = find_composed_by_id(&doc.root, "panel").unwrap();
    assert_eq!(
        panel.style.text.color,
        Color {
            r: 7,
            g: 8,
            b: 9,
            a: 255
        }
    );

    let mut eng = LayoutEngine::new();
    eng.viewport_h = 900.0;
    eng.layout(&mut doc, 800.0);
    let panel = find_composed_by_id(&doc.root, "panel").unwrap();
    assert_eq!(
        panel.style.text.color,
        Color {
            r: 11,
            g: 12,
            b: 13,
            a: 255
        }
    );
}

#[test]
fn host_projected_media_rules_use_layout_viewport() {
    let html = r#"
        <x-menu id="host">
            <template shadowrootmode="open">
                <style>
                    @media (max-width: 599px) {
                        x-menu [slot=dropdown] { display: none; }
                    }
                    @media (min-width: 600px) {
                        x-menu [slot=dropdown] { color: rgb(11, 12, 13); }
                    }
                </style>
                <slot name="dropdown"></slot>
            </template>
            <div id="panel" slot="dropdown">Panel</div>
        </x-menu>
    "#;
    let mut doc = layout_html(html, 400.0);
    let panel = find_composed_by_id(&doc.root, "panel").unwrap();
    assert_eq!(panel.style.box_.display, Display::None);

    let mut eng = LayoutEngine::new();
    eng.viewport_h = 900.0;
    eng.layout(&mut doc, 800.0);
    let panel = find_composed_by_id(&doc.root, "panel").unwrap();
    assert_ne!(panel.style.box_.display, Display::None);
    assert_eq!(
        panel.style.text.color,
        Color {
            r: 11,
            g: 12,
            b: 13,
            a: 255
        }
    );
}

#[test]
fn host_context_slot_rules_style_projected_light_dom() {
    {
        use crate::css::{AncestorInfo, MatchContext, parse_selector};
        use std::collections::HashSet;
        let mut node = WebCore::new("div");
        node.attributes
            .insert("slot".to_string(), "dropdown".to_string());
        let host = AncestorInfo { shadow_host: false, focus_host: false,
            tag: "x-menu".to_string(),
            namespaces: WebCore::new("x-menu").namespaces,
            attributes: Default::default(),
            auto_direction: None,
            child_index: 0,
            sibling_count: 1,
            type_child_index: 0,
            type_sibling_count: 1,
            node_id: 77,
            siblings: Default::default(),
            prev_siblings: Vec::new().into(),
        };
        let empty = HashSet::new();
        let ctx = MatchContext {
            focused_box: 0,
            keyboard_focus: false,
            type_child_index: 0,
            type_sibling_count: 1,
            html_box: Some(&node),
            namespaces: Some(&node.namespaces),
            ancestor_nodes: &[],
            hover_chain: &empty,
            focus_within_chain: &empty,
            active_chain: &empty,
            element_id: node.node_id,
            scope_root_id: 0,
            anonymous_scope_anchor: None,
            target_id: 0,
            document_url: "",
            prev_siblings: &[],
            siblings: &[],
            next_siblings: &[],
            next_sibling_nodes: &[],
        };
        let selector = parse_selector("x-menu:not([loaded], :focus-within) [slot=dropdown]");
        assert!(
            selector.matches_with_ancestors_ctx(&node, 0, 1, &[host], &ctx),
            "host-context assigned-node selector should match a slotted node"
        );
    }

    let doc = layout_html(
        r#"
        <x-menu id="host">
            <template shadowrootmode="open">
                <style>
                    x-menu:not([loaded], :focus-within) [slot=dropdown] {
                        display: none;
                    }
                </style>
                <slot name="dropdown"></slot>
            </template>
            <div id="panel" slot="dropdown">Panel</div>
        </x-menu>
    "#,
        400.0,
    );
    let panel = find_composed_by_id(&doc.root, "panel").unwrap();
    assert_eq!(panel.style.box_.display, Display::None);
}

#[test]
fn host_context_slot_rules_respect_host_state() {
    let doc = layout_html(
        r#"
        <x-menu id="host" loaded>
            <template shadowrootmode="open">
                <style>
                    x-menu:not([loaded], :focus-within) [slot=dropdown] {
                        display: none;
                    }
                </style>
                <slot name="dropdown"></slot>
            </template>
            <div id="panel" slot="dropdown">Panel</div>
        </x-menu>
    "#,
        400.0,
    );
    let panel = find_composed_by_id(&doc.root, "panel").unwrap();
    assert_ne!(panel.style.box_.display, Display::None);
}

#[test]
fn shadow_host_flex_item_uses_shadow_tree_for_auto_intrinsic_width() {
    let doc = layout_html(
        r#"
        <style>
          #bar { display:flex; width:300px; gap:10px; }
          x-tool { display:block; }
          #next { width:40px; height:20px; }
        </style>
        <div id="bar">
          <x-tool id="host">
            <template shadowrootmode="open">
              <div id="inner" style="width:120px;height:20px"></div>
            </template>
          </x-tool>
          <div id="next"></div>
        </div>
        "#,
        400.0,
    );
    let host = find_by_id(&doc.root, "host").unwrap();
    let next = find_by_id(&doc.root, "next").unwrap();

    assert!(
        host.layout.border_rect.w >= 119.0,
        "flex item host should size from rendered shadow content, got {:?}",
        host.layout.border_rect
    );
    assert!(
        next.layout.border_rect.x >= host.layout.border_rect.x + 129.0,
        "next flex item should be placed after host width plus gap: host {:?}, next {:?}",
        host.layout.border_rect,
        next.layout.border_rect
    );
}

#[test]
fn nested_shadow_host_resolves_slots_from_its_own_light_children() {
    let doc = layout_html(
        r#"
        <x-theme id="outer">
          <template shadowrootmode="open">
            <x-menu id="inner">
              <button slot="button">Theme</button>
              <div id="panel" slot="dropdown">Panel</div>
              <template shadowrootmode="open">
                <style>
                  x-menu:not([loaded], :focus-within) [slot=dropdown] {
                    display: none;
                  }
                </style>
                <slot name="button"></slot>
                <slot name="dropdown"></slot>
              </template>
            </x-menu>
          </template>
        </x-theme>
        "#,
        400.0,
    );
    let panel = find_composed_by_id(&doc.root, "panel").unwrap();
    assert_eq!(
        panel.style.box_.display,
        Display::None,
        "nested shadow host must project and style its own light child, not the outer host's"
    );
}

#[test]
fn nested_projected_slot_content_matches_host_context_rules() {
    let doc = layout_html(
        r#"
        <x-theme id="outer">
          <template shadowrootmode="open">
            <x-menu id="inner">
              <button slot="button">Theme</button>
              <div id="panel" slot="dropdown">Panel</div>
              <template shadowrootmode="open">
                <style>
                  :host(:not([loaded], :focus-within)) [slot=dropdown] {
                    display: none;
                  }
                </style>
                <slot name="button"></slot>
                <slot name="dropdown"></slot>
              </template>
            </x-menu>
          </template>
        </x-theme>
        "#,
        400.0,
    );
    let panel = find_composed_by_id(&doc.root, "panel").unwrap();
    assert_eq!(
        panel.style.box_.display,
        Display::None,
        ":host(...) rules in a nested shadow tree must style assigned slot content"
    );
}

#[test]
fn shadow_children_see_host_in_ancestor_chain_for_host_selectors() {
    let doc = layout_html(
        r#"
        <x-menu id="menu">
          <template shadowrootmode="open">
            <style>
              :host(:not([loaded], :focus-within)) slot[name=dropdown] {
                display: none;
              }
            </style>
            <slot name="dropdown"></slot>
          </template>
          <div id="panel" slot="dropdown">Panel</div>
        </x-menu>
        "#,
        400.0,
    );
    let slot = find_by_tag(&doc.root, "slot").unwrap();
    assert_eq!(
        slot.style.box_.display,
        Display::None,
        "shadow-root children must match :host(...) descendant selectors against their host"
    );
}

#[test]
fn host_not_selector_matches_shadow_slot_descendant() {
    use crate::css::{AncestorInfo, MatchContext, parse_selector};
    use std::collections::HashSet;

    let selector = parse_selector(":host(:not([loaded], :focus-within)) slot[name=dropdown]");
    assert!(
        selector.valid,
        ":host(...) must be a valid stylesheet selector"
    );
    let mut sheet = crate::css::ua_stylesheet();
    let before = sheet.rules.len();
    sheet.parse_and_add_author(
        ":host(:not([loaded], :focus-within)) slot[name=dropdown] { display: none; }",
    );
    assert!(
        sheet.rules.len() > before,
        "stylesheet parser must keep :host(:not(..., ...)) rules"
    );
    let mut slot = WebCore::new("slot");
    slot.attributes
        .insert("name".to_string(), "dropdown".to_string());
    let host = WebCore::new("x-menu");
    let ancestors = vec![
        AncestorInfo { shadow_host: false, focus_host: false,
            tag: "x-theme".to_string(),
            namespaces: WebCore::new("x-theme").namespaces,
            attributes: Default::default(),
            auto_direction: None,
            child_index: 0,
            sibling_count: 1,
            type_child_index: 0,
            type_sibling_count: 1,
            node_id: 1,
            siblings: Default::default(),
            prev_siblings: Vec::new().into(),
        },
        AncestorInfo { shadow_host: false, focus_host: false,
            tag: host.tag.clone(),
            namespaces: host.namespaces.clone(),
            attributes: host.attributes.clone().into(),
            auto_direction: None,
            child_index: 0,
            sibling_count: 1,
            type_child_index: 0,
            type_sibling_count: 1,
            node_id: host.node_id,
            siblings: Default::default(),
            prev_siblings: Vec::new().into(),
        },
    ];
    let empty = HashSet::new();
    let ctx = MatchContext {
        focused_box: 0,
        keyboard_focus: false,
        type_child_index: 0,
        type_sibling_count: 1,
        html_box: Some(&slot),
        namespaces: Some(&slot.namespaces),
        ancestor_nodes: &[],
        hover_chain: &empty,
        focus_within_chain: &empty,
        active_chain: &empty,
        element_id: slot.node_id,
        scope_root_id: 0,
        anonymous_scope_anchor: None,
        target_id: 0,
        document_url: "",
        prev_siblings: &[],
        siblings: &[],
        next_siblings: &[],
        next_sibling_nodes: &[],
    };

    assert!(
        selector.matches_with_ancestors_ctx(&slot, 0, 1, &ancestors, &ctx),
        ":host(:not(...)) descendant selectors must match shadow children against their host"
    );
}

#[test]
fn slot_fallback_when_no_matching_content() {
    let doc = layout_html(
        r#"
        <div id="host">
            <template shadowrootmode="open">
                <slot name="missing">
                    <p id="fallback">Fallback content</p>
                </slot>
            </template>
        </div>
    "#,
        400.0,
    );
    // No light DOM children with slot="missing", so fallback should show
    let fallback = find_by_id(&doc.root, "fallback").unwrap();
    assert!(
        fallback.layout.content_rect.h > 0.0,
        "slot fallback should be laid out when no matching content"
    );
}

// ── Phase 3: attach_shadow API ──────────────────────────────────────────────

#[test]
fn attach_shadow_programmatic() {
    let mut doc = layout_html(r#"<div id="host"></div>"#, 400.0);
    let host = find_by_id(&doc.root, "host").unwrap();
    assert!(host.shadow_root.is_none(), "no shadow root initially");
    // Now attach one
    fn find_mut<'a>(n: &'a mut WebCore, id: &str) -> Option<&'a mut WebCore> {
        if n.attributes.get("id").map(|s| s.as_str()) == Some(id) {
            return Some(n);
        }
        for c in &mut n.children {
            if let Some(r) = find_mut(c, id) {
                return Some(r);
            }
        }
        None
    }
    let host = find_mut(&mut doc.root, "host").unwrap();
    host.attach_shadow(
        ShadowMode::Open,
        r#"
        <style>p { color: blue; }</style>
        <p>Programmatic shadow</p>
    "#,
    );
    assert!(host.shadow_root.is_some(), "shadow root should be attached");
    let sr = host.shadow_root.as_ref().unwrap();
    assert!(
        sr.children.iter().any(|c| c.tag == "p"),
        "shadow tree should have <p>"
    );
}

#[test]
fn mutable_document_walk_preserves_shadow_before_light_preorder() {
    let mut doc = layout_html(
        r#"<div id="host"><template shadowrootmode="open"><section id="shadow"><span id="nested"></span></section></template><p id="light"></p></div>"#,
        400.0,
    );
    let mut expected = Vec::new();
    Document::walk_all(&doc.root, &mut |node| {
        expected.push(node.attributes.get("id").cloned().unwrap_or_default());
    });
    let mut visited = Vec::new();
    Document::walk_all_mut(&mut doc.root, &mut |node| {
        visited.push(node.attributes.get("id").cloned().unwrap_or_default());
        node.attributes.insert("data-visited", "yes");
    });
    assert_eq!(visited, expected);
    let named: Vec<_> = visited.iter().filter(|id| !id.is_empty()).map(String::as_str).collect();
    assert_eq!(named, ["host", "shadow", "nested", "light"]);
    Document::walk_all(&doc.root, &mut |node| {
        assert_eq!(node.attributes.get("data-visited").map(String::as_str), Some("yes"));
    });
}

#[test]
fn shadow_stylesheet_refresh_walks_deep_light_dom_without_recursive_frames() {
    let depth = 1000;
    let mut html = "<div>".repeat(depth);
    html.push_str("<template shadowrootmode=open><style>p{color:red}</style><p>shadow</p></template>");
    html.push_str(&"</div>".repeat(depth));
    let mut doc = parse_html(&html);
    doc.refresh_shadow_linked_stylesheets();
    let mut shadow_roots = 0;
    Document::walk_all_mut(&mut doc.root, &mut |node| {
        if let Some(shadow) = node.shadow_root.as_ref() {
            shadow_roots += 1;
            assert!(shadow.stylesheet.rules.iter().any(|rule| {
                rule.declarations.get("color").map(String::as_str) == Some("red")
            }));
        }
    });
    assert_eq!(shadow_roots, 1);
}

// ── The path a real page takes ──────────────────────────────────────────────

/// Shadow styles have to work through `Renderer::load_html`, which is what an
/// actual page load runs — the helpers above call the cascade directly and so
/// cannot see a break in that path.
#[test]
fn shadow_styles_apply_through_the_renderer() {
    let mut r = crate::Renderer::new();
    let d = r.load_html(
        "<style>body{margin:0}</style>\
         <div id=host><template shadowrootmode=open>\
         <style>p{color:rgb(0,128,0);height:40px}</style>\
         <p id=inner>shadowed</p></template></div>",
        800.0,
    );
    // `getElementById` deliberately does NOT pierce the boundary, so the node
    // is reached through the render tree instead.
    fn find<'a>(n: &'a crate::WebCore, id: &str) -> Option<&'a crate::WebCore> {
        if n.attributes.get("id").map(|v| v == id).unwrap_or(false) {
            return Some(n);
        }
        if let Some(sr) = &n.shadow_root {
            for c in &sr.children {
                if let Some(f) = find(c, id) {
                    return Some(f);
                }
            }
        }
        for c in &n.children {
            if let Some(f) = find(c, id) {
                return Some(f);
            }
        }
        None
    }
    let p = find(&d.root, "inner").expect("shadow <p> in the render tree");
    assert_eq!(
        p.style.text.color,
        crate::types::Color::rgb(0, 128, 0),
        "the shadow <style> must colour its own tree"
    );
    assert!(
        (p.layout.border_rect.h - 40.0).abs() < 0.5,
        "…and size it, got {}",
        p.layout.border_rect.h
    );
}

#[test]
fn slotted_custom_element_with_declarative_shadow_does_not_invent_loaded_state() {
    let mut r = crate::Renderer::new();
    let d = r.load_html(
        r#"
        <style>
          x-menu:not([loaded], :focus-within) [slot=dropdown] { display: none; }
          .panel { display: block; height: 32px; }
        </style>
        <x-menu id="menu">
          <template shadowrootmode="open">
            <slot name="button"></slot>
            <slot name="dropdown"></slot>
          </template>
          <button slot="button">Open</button>
          <div id="panel" class="panel" slot="dropdown">Panel</div>
        </x-menu>
        "#,
        800.0,
    );
    let host = find_by_id(&d.root, "menu").expect("custom shadow host");
    assert!(
        !host.attributes.contains_key("loaded"),
        "declarative shadow DOM must not invent author-observable custom state"
    );
    let projected = find_composed_by_id(&d.root, "panel").expect("projected panel");
    assert!(
        matches!(projected.style.box_.display, crate::types::Display::None),
        "author CSS that gates on [loaded] must see the real attribute state"
    );
}

#[test]
fn projected_button_keeps_document_class_styles_after_shadow_slotting() {
    let mut doc = parse_html(
        r#"
        <style>
          .toolbar { display: flex; }
          .action-button {
            display: flex;
            width: 80px;
            padding: 0 8px;
            border-left-width: 0;
            background: transparent;
          }
          .action-button::before {
            content: "";
            display: block;
            width: 20px;
            height: 20px;
            background: currentColor;
          }
        </style>
        <x-toolbar id="toolbar" class="toolbar">
          <template shadowrootmode="open">
            <slot name="button"></slot>
          </template>
          <button id="action" class="action-button" slot="button">Search</button>
        </x-toolbar>
        "#,
    );
    doc.stylesheet.inspect_mode = true;
    apply_cascade_vp(
        &mut doc.root,
        &doc.stylesheet,
        None,
        16.0,
        900.0,
        700.0,
        0,
        false,
    );
    let mut eng = LayoutEngine::new();
    eng.viewport_h = 700.0;
    eng.layout(&mut doc, 900.0);

    let projected = find_composed_by_id(&doc.root, "action").expect("projected action button");
    assert_eq!(
        projected.style.box_.display,
        crate::types::Display::Flex,
        "projected slotted buttons must receive document class rules, not UA button defaults"
    );
    assert_eq!(projected.style.box_.width, crate::types::CssLength::Px(80.0));
    assert_eq!(
        projected.style.spacing.padding_left,
        crate::types::CssLength::Px(8.0)
    );
    assert!(matches!(
        projected.style.border.border_left_width,
        crate::types::CssLength::Zero | crate::types::CssLength::Px(0.0)
    ));
    assert!(
        projected
            .matched_rules
            .iter()
            .any(|rule| rule.selector == ".action-button"),
        "inspector matched-rule capture should reflect the document class rule on projected nodes"
    );
    assert!(
        projected.style.before_style.is_some(),
        "document pseudo-element rules should also cascade onto projected controls"
    );
}

#[test]
fn nested_shadow_slot_uses_containing_tree_stylesheet_for_projected_light_dom() {
    let mut doc = parse_html(
        r#"
        <outer-widget id="outer">
          <template shadowrootmode="open">
            <style>
              .action-button {
                display: flex;
                width: 80px;
                padding: 0 8px;
                border-left-width: 0;
                background: transparent;
              }
              .action-button::before {
                content: "";
                display: block;
                width: 20px;
                height: 20px;
                background: currentColor;
              }
            </style>
            <inner-dropdown>
              <template shadowrootmode="open">
                <slot name="button"></slot>
              </template>
              <button id="action" class="action-button" slot="button">Search</button>
            </inner-dropdown>
          </template>
        </outer-widget>
        "#,
    );
    doc.stylesheet.inspect_mode = true;
    apply_cascade_vp(
        &mut doc.root,
        &doc.stylesheet,
        None,
        16.0,
        900.0,
        700.0,
        0,
        false,
    );
    let mut eng = LayoutEngine::new();
    eng.viewport_h = 700.0;
    eng.layout(&mut doc, 900.0);

    let projected = find_composed_by_id(&doc.root, "action").expect("nested projected button");
    assert_eq!(
        projected.style.box_.display,
        crate::types::Display::Flex,
        "an inner shadow slot must cascade projected light DOM with the containing shadow tree stylesheet"
    );
    assert_eq!(projected.style.box_.width, crate::types::CssLength::Px(80.0));
    assert_eq!(
        projected.style.spacing.padding_left,
        crate::types::CssLength::Px(8.0)
    );
    assert!(
        projected
            .matched_rules
            .iter()
            .any(|rule| rule.selector == ".action-button"),
        "inspector matched rules should use the containing tree stylesheet for nested projected nodes"
    );
    assert!(
        projected.style.before_style.is_some(),
        "pseudo-element rules from the containing tree should cascade onto nested projected controls"
    );
}

#[test]
fn declarative_shadow_link_stylesheet_styles_shadow_tree_only() {
    let mut doc = parse_html(
        r#"
        <style>.shadow-button { width: 11px; background: red; }</style>
        <x-widget>
          <template shadowrootmode="open">
            <link rel="stylesheet" href="shadow.css">
            <button id="inside" class="shadow-button">Inside</button>
          </template>
          <button id="outside" class="shadow-button">Outside</button>
        </x-widget>
        "#,
    );
    let mut linked = crate::css::Stylesheet::default();
    linked.parse_and_add_with_base_media(
        ".shadow-button { display: flex; width: 90px; padding-left: 12px; background: transparent; }",
        "shadow.css",
        "",
    );
    doc.loaded_linked_stylesheets
        .insert("shadow.css".to_string(), linked);
    assert!(
        doc.refresh_shadow_linked_stylesheets(),
        "shadow linked stylesheet should update the shadow CSSOM"
    );

    apply_cascade_vp(
        &mut doc.root,
        &doc.stylesheet,
        None,
        16.0,
        400.0,
        900.0,
        0,
        false,
    );

    let inside = find_composed_by_id(&doc.root, "inside").unwrap();
    assert_eq!(inside.style.box_.display, Display::Flex);
    assert_eq!(inside.style.box_.width, CssLength::Px(90.0));
    assert_eq!(inside.style.spacing.padding_left, CssLength::Px(12.0));

    let outside = find_by_id(&doc.root, "outside").unwrap();
    assert_eq!(outside.style.box_.width, CssLength::Px(11.0));
    assert_ne!(
        outside.style.box_.display,
        Display::Flex,
        "shadow linked stylesheets must not leak back to light DOM"
    );
}

#[test]
fn declarative_shadow_style_with_legacy_shadowroot_attr_styles_component() {
    let doc = layout_html(
        r#"
        <mdn-search-button>
          <template shadowroot="open" shadowrootmode="open">
            <style>
              .mdn-search-button {
                display: flex;
                width: 80px;
                padding-left: 12px;
                background: transparent;
              }
            </style>
            <button id="search" class="mdn-search-button">Search</button>
          </template>
        </mdn-search-button>
        "#,
        400.0,
    );

    let host = find_by_tag(&doc.root, "mdn-search-button").unwrap();
    let shadow = host.shadow_root.as_ref().expect("shadow root");
    assert_eq!(
        shadow.document_stylesheets.len(),
        1,
        "inline shadow <style> must stay owned by the shadow root"
    );
    assert!(
        shadow.stylesheet.rules.len() > crate::css::ua_stylesheet().rules.len(),
        "shadow root stylesheet should include the inline component rules"
    );

    let search = find_composed_by_id(&doc.root, "search").unwrap();
    assert_eq!(search.style.box_.display, Display::Flex);
    assert_eq!(search.style.box_.width, CssLength::Px(80.0));
    assert_eq!(search.style.spacing.padding_left, CssLength::Px(12.0));
}

#[test]
fn slotted_rules_match_through_re_projected_nested_slots() {
    // Chrome 155: an element re-projected through an outer slot into a
    // nested host's slot takes both trees' `::slotted()` rules; the outer
    // tree, earlier in tree order, wins a conflict; the outer slot itself is
    // not slotted into the inner slot (`::slotted(slot)` matches nothing);
    // and the slot qualifier is the inner slot.
    let doc = layout_html(
        r#"
        <div id="outer">
          <template shadowrootmode="open">
            <style>
              ::slotted(span) { color: rgb(0, 0, 255); }
            </style>
            <inner-host id="ih">
              <template shadowrootmode="open">
                <style>
                  ::slotted(span) { color: rgb(255, 0, 0); font-weight: 700; }
                  ::slotted(slot) { letter-spacing: 5px; }
                  slot[name=y]::slotted(em) { font-style: italic; }
                  ::slotted(em) { color: rgb(0, 128, 0); }
                </style>
                <slot></slot><slot name="y"></slot>
              </template>
              <slot id="os"></slot><slot name="x" slot="y"></slot>
            </inner-host>
          </template>
          <span id="s">light</span><em id="e" slot="x">named</em>
        </div>
        "#,
        400.0,
    );
    let span = find_composed_by_id(&doc.root, "s").unwrap();
    assert_eq!(span.style.text.color, Color { r: 0, g: 0, b: 255, a: 255 });
    assert!(matches!(span.style.font.font_weight, FontWeight::Bold | FontWeight::Value(700)),
        "{:?}", span.style.font.font_weight);
    assert_ne!(span.style.font.letter_spacing, CssLength::Px(5.0));
    let em = find_composed_by_id(&doc.root, "e").unwrap();
    assert_eq!(em.style.text.color, Color { r: 0, g: 128, b: 0, a: 255 });
    assert_eq!(em.style.font.font_style, FontStyle::Italic);
}

/// css-cascade-5 §6.1 context order across re-projection levels: normal
/// declarations of the outer tree beat the inner tree's, important ones
/// reverse it (the inner tree's important beats the outer's important,
/// which beats any normal one). A `::slotted()::before` rule of the inner
/// level keeps applying (the important re-application skips it).
#[test]
fn important_slotted_declarations_reverse_the_context_order_across_levels() {
    let doc = layout_html(
        r#"
        <div id="outer">
          <template shadowrootmode="open">
            <style>
              ::slotted(span) { color: rgb(255, 0, 0) !important; background-color: rgb(0, 128, 0) !important;
                font-weight: 700; letter-spacing: 3px; }
            </style>
            <inner-host>
              <template shadowrootmode="open">
                <style>
                  ::slotted(span) { color: rgb(0, 128, 0) !important; background-color: rgb(255, 0, 0);
                    font-weight: 300; letter-spacing: 7px !important; }
                  ::slotted(span)::before { content: "x"; color: rgb(1, 2, 3) !important; }
                </style>
                <slot></slot>
              </template>
              <slot></slot>
            </inner-host>
          </template>
          <span id="s">light</span>
        </div>
        "#,
        400.0,
    );
    let span = find_composed_by_id(&doc.root, "s").unwrap();
    assert_eq!(span.style.text.color, Color::rgb(0, 128, 0), "inner important beats outer important");
    assert_eq!(span.style.background.background_color, Color::rgb(0, 128, 0), "outer important beats inner normal");
    assert!(matches!(span.style.font.font_weight, FontWeight::Bold | FontWeight::Value(700)),
        "outer normal beats inner normal: {:?}", span.style.font.font_weight);
    assert_eq!(span.style.font.letter_spacing, CssLength::Px(7.0), "inner important beats outer normal");
    let before = span.style.before_style.as_ref().expect("::slotted(span)::before generates");
    assert_eq!(before.text.color, Color::rgb(1, 2, 3));
}

/// css-shadow-parts-1: `:host::part(x)` in a host's own shadow stylesheet
/// styles that tree's parts, also parts forwarded into it by `exportparts`,
/// in the shadow tree's context: the enclosing tree's normal declarations
/// beat an inner tree's (WPT css-shadow `part/exportparts-layered`: green and
/// 2rem; Chrome 155 paints red there, through the inner `:host::part(base)`).
#[test]
fn host_part_rules_of_the_hosts_own_sheet_style_its_parts() {
    let doc = layout_html(
        r#"<style>
        my-parent::part(base) { font-size: 1px !important; }
        my-child::part(base) { font-size: 1px !important; }
        my-parent::part(child-base) { font-size: 2rem; }
        </style>
        <my-parent><template shadowrootmode="open"><style>
          :host::part(base) { background: red !important; }
          my-child::part(child-base) { background: red !important; }
          :host::part(child-base) { background: green; }
        </style><my-child exportparts="base:child-base"><template shadowrootmode="open"><style>
          :host::part(base) { background: red; color: rgb(0, 0, 255); }
          :host::part(child-base) { background: red !important; }
        </style><span id="p" part="base">x</span></template></my-child></template></my-parent>
        <my-host><template shadowrootmode="open"><style>
          :host::part(label) { color: rgb(0, 128, 0); }
          span { color: red; }
        </style><span id="own" part="label">y</span></template></my-host>"#,
        400.0,
    );
    let part = find_composed_by_id(&doc.root, "p").unwrap();
    assert_eq!(part.style.background.background_color, Color::rgb(0, 128, 0));
    assert_eq!(part.style.text.color, Color::rgb(0, 0, 255), "the inner :host::part() applies where nothing outer competes");
    assert!(matches!(part.style.font.font_size, CssLength::Px(32.0) | CssLength::Rem(2.0)),
        "the document's my-parent::part(child-base) font-size: {:?}", part.style.font.font_size);
    let own = find_composed_by_id(&doc.root, "own").unwrap();
    assert_eq!(own.style.text.color, Color::rgb(0, 128, 0));
    let host = find_by_tag(&doc.root, "my-parent").unwrap();
    assert_eq!(host.style.background.background_color.a, 0, "a part rule never styles the host");
}

/// Selectors-4 §3.6.1: inside its shadow tree the host is featureless. Only
/// `:host`, `:host()` and `:host-context()` (alone or through `:is()`,
/// `:not()` and `:where()`) match it, a feature selector anywhere in the
/// compound fails even under `:not()`, `:has()` needs a host-capable
/// neighbour, and the host's light-tree ancestors are out of reach (WPT
/// selectors `featureless-001`–`005`).
#[test]
fn shadow_host_is_featureless_for_its_shadow_tree_selectors() {
    let matched = ["a", "b", "c", "d", "f", "s"];
    let unmatched = ["g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r"];
    let paragraphs: String = matched.iter().chain(&unmatched)
        .map(|id| format!("<p id=fl-{id} class={id}>{id}</p>")).collect();
    let doc = layout_html(&format!(r#"
        <section class=outer><div class="host x" id=host><template shadowrootmode=open><style>
            p {{ font-size: 20px }}
            :host .a, :host:host .b, :is(:host, aside) .c, :not(:not(:host)) .d,
            :host > .f, :host-context(section.outer) .s {{ font-size: 30px }}
            div > .g, section .h, div:host .i, .x:host .j, *:host .k, :not(aside) .l,
            :not(.x:host) .m, :not(:host > .y) .n, :is(:not(body) > :host) .o,
            :is(:host:not(body)) .p, :has(.q) .q, :host:has(#none) .r {{ font-size: 10px }}
        </style>{paragraphs}</template></div></section>
    "#), 400.0);
    for (ids, want) in [(&matched[..], 30.0), (&unmatched[..], 20.0)] {
        for id in ids {
            let p = find_composed_by_id(&doc.root, &format!("fl-{id}")).unwrap();
            assert_eq!(p.style.font_size_px(16.0, 16.0), want, ".{id}");
        }
    }
}

/// WPT selectors `featureless-005`, css-scoping-1 §3.2.1: `:host:has(x)` in a
/// shadow stylesheet searches the shadow tree, not the host's light
/// children, and the host has no siblings there.
#[test]
fn host_has_searches_the_shadow_tree() {
    let doc = layout_html(r#"
        <div id=host><template shadowrootmode=open><style>
            p { font-size: 20px }
            :host:has(.t1) .t1, :host:has(> .t3) .t3, :host:has(p .deep) .t4 { font-size: 30px }
            :host:has(.light) .t2, :host:has(+ aside) .t5, :has(.t6) .t6 { font-size: 10px }
        </style><p id=t1 class=t1>a</p><p id=t2 class=t2>b</p><p id=t3 class=t3>c</p>
        <p id=t4 class=t4><span class=deep>d</span></p><p id=t5 class=t5>e</p><p id=t6 class=t6>f</p><slot></slot></template>
        <span class=light>light</span></div><aside>next</aside>
    "#, 400.0);
    for (id, want) in [("t1", 30.0), ("t2", 20.0), ("t3", 30.0), ("t4", 30.0), ("t5", 20.0), ("t6", 20.0)] {
        let p = find_composed_by_id(&doc.root, id).unwrap();
        assert_eq!(p.style.font_size_px(16.0, 16.0), want, "{id}");
    }
}

/// WPT css-shadow/slotted-with-pseudo-element: `::slotted(x)::before` /
/// `::after` rules generate and style the slotted element's own
/// pseudo-elements (css-scoping-1 §3.2.2). A `content` the light tree set
/// itself is kept, as the outer tree wins normal declarations.
#[test]
fn slotted_rules_style_the_slotted_elements_before_and_after() {
    let doc = layout_html(
        r#"<style>#host3 > span::before { content: "PASS" }</style>
        <div id="host1"><template shadowrootmode="open"><style>::slotted(span)::before { content: 'PASS'; color: green }</style><slot></slot></template><span id="s1"></span></div>
        <div id="host2"><template shadowrootmode="open"><style>::slotted(span)::after { content: 'PASS' }</style><slot></slot></template><span id="s2"></span></div>
        <div id="host3"><template shadowrootmode="open"><style>::slotted(span)::before { content: 'FAIL'; color: green }</style><slot></slot></template><span id="s3"></span></div>
        <div id="host4"><template shadowrootmode="open"><style>::slotted(span)::before { content: 'PASS'; color: red } ::slotted(.foo)::before { color: green }</style><slot></slot></template><span id="s4" class="foo"></span></div>
        <div id="host5"><template shadowrootmode="open"><style>::slotted(span)::before { color: green }</style><slot></slot></template><span id="s5"></span></div>"#,
        400.0,
    );
    let green = Color::rgb(0, 128, 0);
    let s1 = find_composed_by_id(&doc.root, "s1").unwrap();
    assert_eq!(s1.style.before_content, "PASS");
    assert_eq!(s1.style.before_style.as_ref().unwrap().text.color, green);
    let s2 = find_composed_by_id(&doc.root, "s2").unwrap();
    assert_eq!(s2.style.after_content, "PASS");
    assert!(s2.style.before_style.is_none());
    let s3 = find_composed_by_id(&doc.root, "s3").unwrap();
    assert_eq!(s3.style.before_content, "PASS", "the light tree's content wins");
    assert_eq!(s3.style.before_style.as_ref().unwrap().text.color, green);
    let s4 = find_composed_by_id(&doc.root, "s4").unwrap();
    assert_eq!(s4.style.before_content, "PASS");
    assert_eq!(s4.style.before_style.as_ref().unwrap().text.color, green, "later slotted rule wins");
    let s5 = find_composed_by_id(&doc.root, "s5").unwrap();
    assert!(s5.style.before_style.is_none(), "no content, no pseudo-element");
    assert!(s5.style.before_content.is_empty());
}

/// WPT css-shadow/host-not-001, host-is-002, host-multiple-003,
/// host-descendant-001, host-slotted-001, slotted-specificity-002: the host is
/// featureless for its shadow tree's selectors (`div:host`, `:host:not(div)`,
/// `:host:not(:hover)` never match; `:is(div, :host)` does), and a slot
/// selector with a combinator before `::slotted()` climbs the slot's shadow
/// ancestors up to the host.
#[test]
fn host_rules_match_the_featureless_host_and_slot_selectors_climb_to_it() {
    let doc = layout_html(
        r#"<div id="host"><template shadowrootmode="open"><style>
            :host { width: 100px; height: 100px; background-color: green; }
            div:host { background-color: red; }
            :not(div):host { background-color: red; }
            :host:not(div) { background-color: red; }
            :host:is(div) { background-color: red; }
            :is(div):host { background-color: red; }
            :host:not(:hover) { background-color: red; }
            :host:not(:defined) { background-color: red; }
            :is(div, :host) { color: rgb(1, 2, 3); }
            * :host ::slotted(div) { background: red; }
            ::slotted(div) { width: 100px; height: 100px; background: red; }
            :host ::slotted(div) { background: green; }
            .wrap > ::slotted(em) { color: green; }
            </style><slot></slot><div class="wrap"><slot name="w"></slot></div></template>
            <div id="kid"></div><em id="w" slot="w">w</em></div>"#,
        400.0,
    );
    let green = Color::rgb(0, 128, 0);
    let host = find_composed_by_id(&doc.root, "host").unwrap();
    assert_eq!(host.style.background.background_color, green);
    assert_eq!(host.style.text.color, Color::rgb(1, 2, 3), ":is(div, :host) matches the host");
    assert_eq!(host.layout.border_rect.w, 100.0);
    let kid = find_composed_by_id(&doc.root, "kid").unwrap();
    assert_eq!(kid.style.background.background_color, green, ":host ::slotted(div) wins");
    let w = find_composed_by_id(&doc.root, "w").unwrap();
    assert_eq!(w.style.text.color, green, ".wrap > ::slotted(em) matches through the slot's parent");
}

/// WPT css-shadow/shadow-host-with-before-after, host-is-005: `:host::before`
/// and `:is(:host)::before` generate the host's own pseudo-element.
#[test]
fn host_pseudo_element_rules_style_the_hosts_own_pseudo_elements() {
    let doc = layout_html(
        r#"<style>#host { width: 100px; height: 25px; background: red; color: red }</style>
        <div id="host"><template shadowrootmode="open"><style>
            :host::before, :is(:host)::after { width: 50%; height: 100%; background: green;
                display: inline-block; content: "test" }
            </style></template></div>"#,
        400.0,
    );
    let green = Color::rgb(0, 128, 0);
    let host = find_composed_by_id(&doc.root, "host").unwrap();
    let before = host.style.before_style.as_ref().expect(":host::before is generated");
    assert_eq!(before.background.background_color, green);
    let after = host.style.after_style.as_ref().expect(":is(:host)::after is generated");
    assert_eq!(after.background.background_color, green);
    let boxes: Vec<_> = host.children.iter().filter(|c| c.tag == "::before" || c.tag == "::after").collect();
    assert_eq!(boxes.len(), 2, "both pseudo-elements get inline-block boxes");
    // The flat tree holds them around the shadow root's contents
    // (`resolve_slots_in` copies them to the shadow children's ends).
    let flat = &host.shadow_root.as_ref().unwrap().children;
    assert_eq!(flat.first().map(|c| c.tag.as_str()), Some("::before"));
    assert_eq!(flat.last().map(|c| c.tag.as_str()), Some("::after"));
    assert_eq!(flat[0].layout.border_rect.w, 50.0);
    assert_eq!(flat.last().unwrap().layout.border_rect.w, 50.0);
}

/// WPT css-shadow `shadow-host-with-before-after`: block `::before`/`::after`
/// of a host lay out before and after its shadow tree, once each, also when
/// a default slot projects the light children (pseudo boxes are not
/// slottables) and after a relayout.
#[test]
fn host_before_and_after_boxes_frame_the_shadow_tree() {
    let mut doc = layout_html(
        r#"<style>#host { display: block; width: 100px }
        #host::before, #host::after { display: block; content: ""; height: 25px; background: green }</style>
        <div id="host"><template shadowrootmode="open"><div id="inner" style="height: 50px"></div><slot></slot>
        </template><div id="light" style="height: 10px"></div></div>"#,
        400.0,
    );
    for pass in 0..2 {
        let host = find_composed_by_id(&doc.root, "host").unwrap();
        let flat = &host.shadow_root.as_ref().unwrap().children;
        let tags: Vec<&str> = flat.iter().filter(|c| c.is_element() || c.tag.starts_with("::"))
            .map(|c| c.tag.as_str()).collect();
        assert_eq!(tags, ["::before", "div", "slot", "::after"], "pass {pass}");
        let host_y = host.layout.border_rect.y;
        assert_eq!(flat[0].layout.border_rect.y - host_y, 0.0, "pass {pass}");
        assert_eq!(flat.last().unwrap().layout.border_rect.y - host_y, 85.0, "pass {pass}");
        assert_eq!(host.layout.border_rect.h, 110.0, "pass {pass}");
        // A full recascade and relayout keeps one copy of each.
        apply_cascade_vp(&mut doc.root, &doc.stylesheet, None, 16.0, 400.0, 900.0, 0, false);
        let mut eng = LayoutEngine::new();
        eng.viewport_h = 900.0;
        eng.layout(&mut doc, 400.0);
    }
}

/// WPT css-shadow/has-slotted-001..003, has-slotted-flattened-001..004,
/// has-slotted-functional-001/006: `:has-slotted` matches a slot with
/// flattened slotted nodes (a slotted outer slot stands for its own assigned
/// nodes or fallback; a slot showing its own fallback does not match), and
/// `:has-slotted(<selector-list>)` wants one of them to match.
#[test]
fn has_slotted_matches_slots_with_flattened_slotted_nodes() {
    let doc = layout_html(
        r#"<style>div, span { width: 10px; height: 10px }</style>
        <span id="a"><template shadowrootmode="open"><style>
            slot { display: block; background-color: red }
            :has-slotted { background-color: green }
            slot[name=f]:has-slotted { background-color: red }
            slot[name=f] { background-color: green }
            slot[name=x]:has-slotted(div) + slot[name=y]:has-slotted(.q) { color: green }
            </style><slot id="s1"></slot><slot id="f" name="f"><div>fallback</div></slot>
            <slot id="sx" name="x"></slot><slot id="sy" name="y"></slot></template>
            <div></div><div slot="x"></div><div slot="y" class="q"></div></span>
        <span id="b"><template shadowrootmode="open"><style>
            slot { display: block; background-color: red }
            :has-slotted { background-color: green }
            </style><slot id="s2"></slot></template></span>
        <span id="ancestor"><template shadowrootmode="open">
            <span id="host"><template shadowrootmode="open"><style>
                slot { display: block; background-color: red }
                :has-slotted { background-color: green }
                </style><slot id="s3"></slot></template><slot><div></div></slot></span>
            <span id="host2"><template shadowrootmode="open"><style>
                slot { display: block; background-color: green }
                :has-slotted { background-color: red }
                </style><slot id="s4"></slot></template><slot name="none"></slot></span>
            </template></span>"#,
        400.0,
    );
    let green = Color::rgb(0, 128, 0);
    let bg = |id: &str| find_composed_by_id(&doc.root, id).unwrap().style.background.background_color;
    assert_eq!(bg("s1"), green, "a slot with assigned nodes matches");
    assert_eq!(bg("f"), green, "a slot showing its own fallback does not match");
    assert_eq!(bg("s2"), Color::rgb(255, 0, 0), "a slot with nothing assigned does not match");
    assert_eq!(bg("s3"), green, "an outer slot's fallback counts as flattened slotted nodes");
    assert_eq!(bg("s4"), green, "an outer slot with neither assigned nodes nor fallback does not");
    assert_eq!(find_composed_by_id(&doc.root, "sy").unwrap().style.text.color, green,
        ":has-slotted(selector) matches an assigned element");
}

/// WPT css-shadow/slotted-details-content: `::slotted(*)::details-content`
/// is a valid selector that styles the slotted details' content box.
#[test]
fn slotted_details_content_rule_styles_the_slotted_details() {
    let doc = layout_html(
        r#"<div id="host"><template shadowrootmode="open"><style>
            ::slotted(*)::details-content { color: green }
            </style><slot></slot></template><details id="d" open>Text</details></div>"#,
        400.0,
    );
    let d = find_composed_by_id(&doc.root, "d").unwrap();
    let content = d.style.details_content_style.as_ref().expect("::details-content style");
    assert_eq!(content.text.color, Color::rgb(0, 128, 0));
}

/// WPT css-shadow/css-scoping-shadow-host-rule: the document's rules for the
/// host beat the shadow sheet's normal `:host` declarations (css-cascade-5
/// §6.1 context: the outer tree is earlier), `:host !important` beats them,
/// and `.container :host` never matches.
#[test]
fn host_rules_follow_cascade_context_order_against_the_document() {
    let doc = layout_html(
        r#"<style>
            my-host, my-host2, my-host3, my-host4 { display: block; width: 100px; height: 25px; }
            my-host2 { background: green; }
            my-host3 { background: red; color: green; }
            my-host4 { background: green; color: green; }
        </style>
        <my-host id="h1"><template shadowrootmode="open"><style>:host { color: green; background: green; }</style><div>x</div></template><div>x</div></my-host>
        <my-host2 id="h2"><template shadowrootmode="open"><style>:host { color: red; background: red; } div { color: green }</style><div>x</div></template><div>x</div></my-host2>
        <my-host3 id="h3"><template shadowrootmode="open"><style>:host { background: green !important; color: green !important; }</style><div>x</div></template><div>x</div></my-host3>
        <div class="container"><my-host4 id="h4"><template shadowrootmode="open"><style>.container :host { background: red !important; }</style><div>x</div></template><div>x</div></my-host4></div>"#,
        400.0,
    );
    let green = Color::rgb(0, 128, 0);
    for id in ["h1", "h2", "h3", "h4"] {
        let host = find_composed_by_id(&doc.root, id).unwrap();
        assert_eq!(host.style.background.background_color, green, "#{id} background");
    }
    for id in ["h1", "h3", "h4"] {
        assert_eq!(find_composed_by_id(&doc.root, id).unwrap().style.text.color, green, "#{id} color");
    }
    // Nothing outside declares `color` for my-host2: its `:host` value holds.
    assert_eq!(find_composed_by_id(&doc.root, "h2").unwrap().style.text.color, Color::rgb(255, 0, 0));
}

/// WPT css-shadow/slotted-placeholder: white-space text nodes are slottables
/// too (DOM §4.2.2.3), so the space between two slotted inline boxes keeps
/// them apart as it does in the light tree.
#[test]
fn white_space_between_slotted_inline_boxes_is_projected() {
    let doc = layout_html(
        r#"<div id="host"><template shadowrootmode="open"><slot></slot></template><span id="a">a</span> <span id="b">b</span></div>
        <div id="plain"><span id="c">a</span> <span id="d">b</span></div>"#,
        400.0,
    );
    let x = |id: &str| find_composed_by_id(&doc.root, id).unwrap().layout.border_rect.x;
    let a = find_composed_by_id(&doc.root, "a").unwrap();
    let gap = x("b") - (a.layout.border_rect.x + a.layout.border_rect.w);
    assert!(gap > 2.0, "a space separates the slotted spans (gap {gap})");
    assert!((gap - (x("d") - (x("c") + a.layout.border_rect.w))).abs() < 0.5, "as in the light tree");
}

/// WPT css-shadow/host-has-001..003: `:host(:has(...))` matches the host as
/// an ordinary element, its `:has()` searching the host's light children.
#[test]
fn host_argument_with_has_searches_the_light_tree() {
    let doc = layout_html(
        r#"<div id="a"><template shadowrootmode="open"><style>
            div, p, b { background-color: red }
            :host(:has(section)) div { background-color: green }
            :host(:has(section h1)) p { background-color: green }
            :host(:has(span)) b { background-color: green }
            </style><div id="d"></div><p id="p"></p><b id="b"></b><slot></slot></template>
            <section><h1>x</h1></section></div>"#,
        400.0,
    );
    let green = Color::rgb(0, 128, 0);
    let bg = |id: &str| find_composed_by_id(&doc.root, id).unwrap().style.background.background_color;
    assert_eq!(bg("d"), green, ":host(:has(section)) matches a light child");
    assert_eq!(bg("p"), green, ":host(:has(section h1)) matches a light descendant chain");
    assert_eq!(bg("b"), Color::rgb(255, 0, 0), "no light span");
}

/// WPT css-shadow/has-slotted-functional-007: sibling combinators in a
/// `:has-slotted()` argument read the slottable's siblings in its own tree
/// (the host's light children), not the slot's.
#[test]
fn has_slotted_arguments_see_the_slottables_light_tree_siblings() {
    let doc = layout_html(
        r##"<div id="host"><template shadowrootmode="open"><style>
            slot { display: block; width: 10px; height: 10px; background-color: red }
            :has-slotted(p + div) { background-color: green }
            slot[name=first]:has-slotted(div + div) { background-color: red }
            slot[name=first]:has-slotted(div:first-child) { color: green }
            slot[name=after]:has-slotted(div ~ div) { outline-color: green }
            </style><slot id="f" name="first"></slot><slot id="s" name="after"></slot></template>
            <div slot="first"></div><p></p><div slot="after"></div></div>"##,
        400.0,
    );
    let green = Color::rgb(0, 128, 0);
    let slot = |id: &str| find_composed_by_id(&doc.root, id).unwrap().style.clone();
    let after = slot("s");
    assert_eq!(after.background.background_color, green, "p + div: the light-tree previous sibling");
    assert_eq!(after.border.outline_color, green, "div ~ div across the light tree");
    let first = slot("f");
    assert_eq!(first.background.background_color, Color::rgb(255, 0, 0), "the first div has no previous div");
    assert_eq!(first.text.color, green, ":first-child counts the light tree");
}

/// The scripted form of WPT css-shadow `css-scoping-shadow-host-with-before-after`
/// and `host-is-005`: after `attachShadow` + `innerHTML`, the host's
/// `::before`/`::after` (document rules, or the shadow sheet's
/// `:is(:host)::before`) frame the shadow tree.
#[test]
fn scripted_shadow_hosts_lay_out_their_before_and_after_boxes() {
    use crate::tests::script_replay::replay_scripts;
    let red = |pixmap: &tiny_skia::Pixmap| pixmap.pixels().iter()
        .filter(|p| { let c = p.demultiply(); c.red() > 200 && c.green() < 60 }).count();
    let green = |pixmap: &tiny_skia::Pixmap| pixmap.pixels().iter()
        .filter(|p| { let c = p.demultiply(); c.green() > 100 && c.red() < 60 && c.blue() < 60 }).count();
    let flat = |doc: &Document| {
        let host = find_by_tag(&doc.root, "my-host").unwrap();
        host.shadow_root.as_ref().map(|shadow| shadow.children.iter().map(|c| c.tag.clone()).collect::<Vec<_>>())
    };
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(r#"<style>body { margin: 0 }
        my-host { display: block; width: 100px; height: 100px; background: red; }
        my-host::before, my-host::after { display: block; content: ""; width: 100px; height: 25px; background: green; }
        </style><my-host><div>FAIL</div></my-host>"#, 200.0);
    replay_scripts(&mut doc, &mut renderer, &[r#"var host = document.querySelector('my-host');
        var root = host.attachShadow({mode: 'open'});
        root.innerHTML = '<div style="width: 100px; height: 50px; background: green"></div>';"#.to_string()], false)
        .unwrap();
    let mut pixmap = tiny_skia::Pixmap::new(200, 150).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    eprintln!("flat {:?}", flat(&doc));
    assert_eq!(red(&pixmap), 0, "flat {:?}", flat(&doc));
    assert!(green(&pixmap) >= 9_500);

    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(r#"<style>body { margin: 0 }</style><my-host></my-host>"#, 200.0);
    replay_scripts(&mut doc, &mut renderer, &[r#"document.querySelector('my-host').attachShadow({mode: 'open'}).innerHTML =
        '<style>:is(:host)::before { display: block; content: ""; width: 100px; height: 100px; background-color: green; }</style>';"#
        .to_string()], false).unwrap();
    let mut pixmap = tiny_skia::Pixmap::new(200, 150).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    eprintln!("flat {:?}", flat(&doc));
    assert!(green(&pixmap) >= 9_500, "flat {:?}", flat(&doc));
}

/// WPT css-shadow `shadow-host-with-before-after` (host3): the host's
/// children inherit from it after its `:host` rules. A `!important` `:host`
/// colour beats the document's own and reaches both the slotted light child
/// and the shadow tree (css-scoping-1 §3.1, css-cascade-5 §6.1 context).
#[test]
fn host_children_inherit_the_style_after_host_rules() {
    let doc = layout_html(
        r#"<style>#host { color: rgb(255, 0, 0) }</style>
        <div id="host"><template shadowrootmode="open"><style>:host { color: rgb(0, 128, 0) !important }</style>
        <span id="inner">s</span><slot></slot></template><span id="light">l</span></div>"#,
        400.0,
    );
    let green = Color::rgb(0, 128, 0);
    let host = find_composed_by_id(&doc.root, "host").unwrap();
    assert_eq!(host.style.text.color, green);
    let inner = find_composed_by_id(&doc.root, "inner").unwrap();
    assert_eq!(inner.style.text.color, green, "shadow child");
    let light = host.children.iter().find(|c| c.attributes.get("id").map(String::as_str) == Some("light")).unwrap();
    assert_eq!(light.style.text.color, green, "light child");
    let slot = find_by_tag(&doc.root, "slot").unwrap();
    let projected = slot.children.iter().find(|c| c.is_element()).unwrap();
    assert_eq!(projected.style.text.color, green, "projected child");
}

/// WPT css-shadow `shadow-at-import`: an `@import` at the start of a
/// shadow tree's `<style>` set through `shadowRoot.innerHTML` loads in place
/// (local `file:` documents; see `shadow_inline_sheet_with_imports`).
#[test]
fn shadow_style_imports_load_from_a_file_document() {
    let dir = std::env::temp_dir().join(format!("wc_shadow_import_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("host.css"), ":host { background: rgb(0, 128, 0); width: 100px; height: 100px }").unwrap();
    let mut doc = parse_html(r#"<div id="host"><template shadowrootmode="open"><span>x</span></template>FAIL</div>"#);
    doc.base_url = format!("file://{}/page.html", dir.display());
    let host = doc.get_element_by_id("host").unwrap();
    let resolved = crate::html::resolve_url("host.css", &doc.base_url);
    assert!(std::fs::read_to_string(resolved.trim_start_matches("file://")).is_ok(), "resolved {resolved}");
    let direct = crate::shadow_inline_sheet_with_imports(r#"@import url("host.css");"#, &doc.base_url)
        .expect("an @import prefix in a file: document");
    assert!(direct.rules.iter().any(|rule| rule.declarations.keys().any(|prop| prop.contains("background"))),
        "imported rules: {} from {resolved}", direct.rules.len());
    assert!(doc.set_shadow_inner_html(host, r#"<style>@import url("host.css");</style>"#));
    let node = find_composed_by_id(&doc.root, "host").unwrap();
    let sr = node.shadow_root.as_ref().unwrap();
    assert_eq!(sr.document_stylesheets.len(), 1, "the markup's style is recorded");
    let author = sr.stylesheet.rules.iter().filter(|rule| rule.declarations.keys()
        .any(|prop| prop.contains("background"))).count();
    assert!(author > 0, "the shadow sheet holds the imported :host rule ({} rules)", sr.stylesheet.rules.len());
    apply_cascade_vp(&mut doc.root, &doc.stylesheet, None, 16.0, 400.0, 900.0, 0, false);
    let node = find_composed_by_id(&doc.root, "host").unwrap();
    assert_eq!(node.style.background.background_color, Color::rgb(0, 128, 0));
    let _ = std::fs::remove_dir_all(&dir);
}

/// WPT css-anchor-position `pseudo-element-with-slotted-anchor`: every
/// declaration of a `::slotted()` rule reaches the projected element. A
/// logical size (`inline-size: fit-content`) is mapped, and an inherited
/// value (`color`) reaches the element's own text.
#[test]
fn slotted_rules_map_logical_sizes_and_reach_the_slotted_text() {
    let doc = layout_html(
        r#"<my-anchor><template shadowrootmode="open"><style>:host { display: block }
        ::slotted(*) { display: block; color: rgb(255, 255, 255); inline-size: fit-content; padding: 10px }
        </style><slot></slot></template><span>anchor</span></my-anchor>"#,
        400.0,
    );
    let slot = find_by_tag(&doc.root, "slot").unwrap();
    let span = slot.children.iter().find(|c| c.is_element()).unwrap();
    assert_eq!(span.style.text.color, Color::rgb(255, 255, 255));
    let text = span.children.iter().find(|c| c.is_text_node()).unwrap();
    assert_eq!(text.style.text.color, Color::rgb(255, 255, 255), "the slotted text inherits");
    assert!(span.layout.border_rect.w < 200.0, "fit-content width: {:?}", span.layout.border_rect);
}

/// css-scoping-1 §3.1: a slotted text node's parent in the flat tree is its
/// slot, so it inherits the slot's values, not the host's (WPT css-shadow
/// `reslot-text-inheritance`). Text in an unstyled slot keeps the host's.
#[test]
fn slotted_text_inherits_from_its_slot() {
    let doc = layout_html(
        r#"<p id=host style="color: rgb(255, 0, 0)"><template shadowrootmode="open">
        <slot style="color: rgb(0, 128, 0)"></slot></template>green</p>
        <p id=plain style="color: rgb(0, 0, 255)"><template shadowrootmode="open"><slot></slot></template>blue</p>"#,
        400.0,
    );
    let host = find_composed_by_id(&doc.root, "host").unwrap();
    let slot = host.shadow_root.as_ref().unwrap().children.iter().find(|c| c.tag == "slot").unwrap();
    let text = slot.children.iter().find(|c| c.is_text_node() && c.text.contains("green")).unwrap();
    assert_eq!(text.style.text.color, Color::rgb(0, 128, 0), "the text inherits from its slot");
    let plain = find_composed_by_id(&doc.root, "plain").unwrap();
    let slot = plain.shadow_root.as_ref().unwrap().children.iter().find(|c| c.tag == "slot").unwrap();
    let text = slot.children.iter().find(|c| c.is_text_node() && c.text.contains("blue")).unwrap();
    assert_eq!(text.style.text.color, Color::rgb(0, 0, 255));
}

/// DOM §4.2.2.3 "find a slot": a slottable goes to the FIRST slot in tree
/// order with its name; a later slot of the same name shows its fallback
/// (WPT css-shadow `shadow-reassign-dynamic-004`).
#[test]
fn only_the_first_slot_of_a_name_gets_the_slottables() {
    let doc = layout_html(
        r#"<div id=host><template shadowrootmode="open"><slot id=a></slot>
        <div><slot id=b><i>fallback</i></slot></div></template><b>light</b></div>"#,
        400.0,
    );
    let host = find_composed_by_id(&doc.root, "host").unwrap();
    let a = find_composed_by_id(host, "a").unwrap();
    let b = find_composed_by_id(host, "b").unwrap();
    assert!(a.children.iter().any(|c| c.tag == "b"), "the first default slot takes the light child");
    assert!(!b.children.iter().any(|c| c.tag == "b"), "the second does not");
    assert!(b.children.iter().any(|c| c.tag == "i"), "it keeps its fallback");
}

/// A `::slotted(x)::after` rule keeps the slotted element's generated box:
/// the restyle that re-inherits the element's text children leaves its
/// `::after` child's pseudo style alone (WPT css-anchor-position
/// `position-try-tree-scoped-pseudo`).
#[test]
fn slotted_pseudo_element_rules_keep_the_generated_box() {
    let doc = layout_html(
        r#"<style>.foo { width: 100px; height: 100px }
        .foo::after { display: block; width: 100px; height: 100px; content: ""; background: rgb(0, 128, 0) }</style>
        <div id="host" style="position: relative"><template shadowrootmode="open">
        <style>::slotted(.foo)::after { position: absolute; left: 0px }</style><slot></slot></template>
        <div class="foo"></div></div>"#,
        400.0,
    );
    let slot = find_by_tag(&doc.root, "slot").unwrap();
    let foo = slot.children.iter().find(|c| c.is_element()).unwrap();
    let after = foo.children.iter().find(|c| c.tag == "::after").expect("the generated box");
    assert_eq!(after.style.background.background_color, Color::rgb(0, 128, 0));
    assert_eq!(after.layout.border_rect.w, 100.0);
}

/// OG-shadow incremental `:host:has()`: css-scoping-1 §3.2.1 / selectors-4
/// §4.5. An attribute change on one shadow element (an incremental restyle
/// of that element, not of its host) and a class change that flips the
/// `:has()` answer must both leave `:host:has()` rules answered against
/// the shadow tree.
#[test]
fn host_has_answers_survive_incremental_shadow_restyles() {
    let mut doc = parse_html(r#"<div id=host><template shadowrootmode=open><style>
        p { font-size: 20px } :host:has(.q) #t { font-size: 30px } :host:has(.on) #u { font-size: 10px }
        </style><p id=t>a</p><p id=s class=q>b</p><p id=u>c</p></template></div>"#);
    let mut eng = LayoutEngine::new();
    eng.viewport_h = 900.0;
    eng.layout(&mut doc, 400.0);
    let size = |doc: &Document, id: &str| find_composed_by_id(&doc.root, id).unwrap().style.font_size_px(16.0, 16.0);
    assert_eq!(size(&doc, "t"), 30.0, "initial");
    let t = find_composed_by_id(&doc.root, "t").unwrap().node_id;
    doc.set_attribute(t, "title", "x");
    eng.layout(&mut doc, 400.0);
    assert_eq!(size(&doc, "t"), 30.0, "after an attribute change on #t");
    let s = find_composed_by_id(&doc.root, "s").unwrap().node_id;
    doc.class_list_add(s, "on");
    eng.layout(&mut doc, 400.0);
    assert_eq!((size(&doc, "t"), size(&doc, "u")), (30.0, 10.0), "after a class on #s");
}
