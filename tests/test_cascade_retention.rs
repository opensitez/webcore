use std::collections::HashSet;
use std::sync::Arc;
use webcore::types::{Display, WebCore};
use webcore::Document;

fn recascade(doc: &mut Document, precomputed: bool) {
    doc.stylesheet.rebuild_index();
    let empty = HashSet::new();
    if precomputed {
        webcore::css::apply_cascade_parallel_with_active(
            &mut doc.root, &doc.stylesheet, None, 16.0, 400.0, 600.0,
            0, false, &empty, &empty, &empty, 0, "",
        );
    } else {
        webcore::css::apply_cascade_vp_hover(
            &mut doc.root, &doc.stylesheet, None, 16.0, 400.0, 600.0,
            0, false, &empty,
        );
    }
}

fn clear_layout_flags(node: &mut WebCore) {
    node.layout.layout_dirty = false;
    node.layout.intrinsic_dirty = false;
    node.layout.paint_dirty = false;
    node.has_dirty_layout_descendant = false;
    for child in &mut node.children {
        clear_layout_flags(child);
    }
    if let Some(shadow) = &mut node.shadow_root {
        for child in &mut shadow.children {
            clear_layout_flags(child);
        }
    }
}

#[test]
fn streamed_grid_and_flex_styles_discard_previous_container_text_lines() {
    for display in ["grid", "flex"] {
        let mut doc = webcore::parse_html(
            "<div id=items><label>First<input></label><label>Second<input></label></div>",
        );
        let mut engine = webcore::layout::LayoutEngine::new();
        engine.viewport_h = 600.0;
        engine.layout(&mut doc, 400.0);
        let items = doc.get_element_by_id("items").unwrap();
        assert!(!doc.get_node(items).unwrap().layout.line_cache.is_empty());

        doc.set_attribute(items, "style", &format!(
            "display:{display};grid-template-columns:repeat(2,1fr)"
        ));
        engine.layout(&mut doc, 400.0);
        let node = doc.get_node(items).unwrap();
        assert!(node.layout.line_cache.is_empty(),
            "{display} must not paint old container lines alongside its independently laid out items");
        assert!(node.layout.inline_runs.is_empty());
        assert!(node.children.iter().filter(|child| child.tag == "label")
            .all(|child| !child.layout.line_cache.is_empty()),
            "item labels must retain their own text");
        let list = webcore::renderer::display_list_builder::build_display_list(
            &doc.root, 400.0, 600.0,
        );
        for label in ["First", "Second"] {
            let copies = list.commands.iter().filter_map(|cmd| match cmd {
                webcore::renderer::display_list::PaintCmd::Text { text, .. } => Some(text),
                _ => None,
            }).map(|text| text.matches(label).count()).sum::<usize>();
            assert_eq!(copies, 1, "{display} must paint {label} exactly once");
        }
    }
}

#[test]
fn grid_and_flex_keep_direct_text_items_after_formatting_context_change() {
    for display in ["grid", "flex"] {
        let mut doc = webcore::parse_html("<div id=items>Direct item<span>Element item</span></div>");
        let mut engine = webcore::layout::LayoutEngine::new();
        engine.viewport_h = 600.0;
        engine.layout(&mut doc, 400.0);
        let items = doc.get_element_by_id("items").unwrap();
        doc.set_attribute(items, "style", &format!("display:{display}"));
        engine.layout(&mut doc, 400.0);
        let list = webcore::renderer::display_list_builder::build_display_list(
            &doc.root, 400.0, 600.0,
        );
        for label in ["Direct item", "Element item"] {
            let copies = list.commands.iter().filter_map(|cmd| match cmd {
                webcore::renderer::display_list::PaintCmd::Text { text, .. } => Some(text),
                _ => None,
            }).map(|text| text.matches(label).count()).sum::<usize>();
            assert_eq!(copies, 1, "{display} must preserve real text items");
        }
    }
}

#[test]
fn geometry_only_request_retains_measured_anonymous_text_blocks() {
    let html = "<style>body{margin:0}#owner{width:60%}p{margin:0}</style><div id=owner><span>Measured inline text</span><p>Block sibling</p></div>";
    let mut doc = webcore::parse_html(html);
    doc.viewport_w = 400.0;
    doc.viewport_h = 600.0;
    let owner = doc.get_element_by_id("owner").unwrap();
    let mut engine = webcore::layout::LayoutEngine::new();
    engine.viewport_h = 600.0;
    engine.layout(&mut doc, 400.0);
    let fragment = doc.get_node(owner).unwrap().children.iter()
        .find(|node| node.tag == "anonymous-block").unwrap();
    let lines = fragment.layout.line_cache.as_ptr();
    let count = fragment.layout.line_cache.len();
    assert!(count > 0);
    assert!(!doc.style_dirty);
    engine.layout(&mut doc, 400.0);
    let fragment = doc.get_node(owner).unwrap().children.iter()
        .find(|node| node.tag == "anonymous-block").unwrap();
    assert_eq!(fragment.layout.line_cache.as_ptr(), lines);
    assert_eq!(fragment.layout.line_cache.len(), count);
    engine.layout(&mut doc, 200.0);
    let mut fresh = webcore::parse_html(html);
    fresh.viewport_w = 200.0;
    fresh.viewport_h = 600.0;
    let mut fresh_engine = webcore::layout::LayoutEngine::new();
    fresh_engine.viewport_h = 600.0;
    fresh_engine.layout(&mut fresh, 200.0);
    let actual = doc.get_node(owner).unwrap();
    let expected = fresh.get_node(fresh.get_element_by_id("owner").unwrap()).unwrap();
    assert!((actual.layout.content_rect.w - 120.0).abs() < 0.1);
    assert!((actual.layout.content_rect.h - expected.layout.content_rect.h).abs() < 0.1,
        "changed viewport must reflow retained fragments like fresh layout: actual={:?}, expected={:?}",
        actual.layout.content_rect, expected.layout.content_rect);
    doc.set_attribute(owner, "style", "width:80px");
    engine.layout(&mut doc, 400.0);
    assert!((doc.get_node(owner).unwrap().layout.content_rect.w - 80.0).abs() < 0.1,
        "retention must not suppress changed sizing");
}

#[test]
fn unchanged_selection_cascade_retains_style_and_measured_lines() {
    for precomputed in [false, true] {
        for pseudo in ["", "#stable::selection{color:white;background:navy;text-shadow:none}"] {
            let mut doc = webcore::load_html_vp(&format!(
                "<style>#stable{{width:200px;height:40px}}{pseudo}</style><div id=stable>Measured text</div>"
            ), 400.0, 600.0);
            let id = doc.get_element_by_id("stable").unwrap();
            let node = doc.get_node(id).unwrap();
            let previous = node.style.clone();
            let lines = node.layout.line_cache.as_ptr();
            let line_count = node.layout.line_cache.len();
            assert!(line_count > 0);
            clear_layout_flags(&mut doc.root);
            for _ in 0..3 {
                recascade(&mut doc, precomputed);
                let node = doc.get_node(id).unwrap();
                assert_eq!(node.style, previous);
                assert!(Arc::ptr_eq(&node.style, &previous), "unchanged final style must retain its Arc");
                assert!(!node.layout.layout_dirty && !node.layout.intrinsic_dirty
                    && !node.has_dirty_layout_descendant, "pseudo reconstruction must not invalidate geometry");
                assert_eq!(node.layout.line_cache.as_ptr(), lines);
                assert_eq!(node.layout.line_cache.len(), line_count);
            }
        }
    }
}

#[test]
fn unchanged_selection_cascade_preserves_append_dirtiness() {
    for precomputed in [false, true] {
        let mut doc = webcore::load_html_vp(
            "<style>#stable{width:200px}#stable::selection{color:white;background:navy}</style><div id=stable>Before</div>",
            400.0, 600.0,
        );
        let id = doc.get_element_by_id("stable").unwrap();
        let previous = doc.get_node(id).unwrap().style.clone();
        clear_layout_flags(&mut doc.root);
        let child = doc.create_element("p");
        doc.set_text_content(child, "Appended text");
        doc.append_child(id, child);
        recascade(&mut doc, precomputed);
        let node = doc.get_node(id).unwrap();
        assert!(Arc::ptr_eq(&node.style, &previous));
        assert!(node.layout.layout_dirty && node.layout.intrinsic_dirty
            && node.has_dirty_layout_descendant, "style reuse must not clear structural dirtiness");
        webcore::layout::LayoutEngine::new().layout(&mut doc, 400.0);
        assert!(doc.get_node(child).unwrap().layout.border_rect.h > 0.0);
    }
}

#[test]
fn final_style_comparison_observes_counter_and_deferred_after_changes() {
    for precomputed in [false, true] {
        let mut doc = webcore::load_html_vp(
            "<style>body{counter-reset:n}#early{counter-increment:n}#step{counter-increment:n 2}#host::after,#tail::before{content:counter(n)}</style><div id=early></div><div id=host><i id=step></i></div><div id=tail>Tail</div>",
            400.0, 600.0,
        );
        let host = doc.get_element_by_id("host").unwrap();
        let tail = doc.get_element_by_id("tail").unwrap();
        assert_eq!(doc.get_node(host).unwrap().style.after_content, "3");
        assert_eq!(doc.get_node(tail).unwrap().style.before_content, "3");
        let step = doc.get_element_by_id("step").unwrap();
        doc.set_attribute(step, "style", "counter-increment:n 4");
        clear_layout_flags(&mut doc.root);
        recascade(&mut doc, precomputed);
        assert_eq!(doc.get_node(host).unwrap().style.after_content, "5");
        assert_eq!(doc.get_node(tail).unwrap().style.before_content, "5");
        assert!(doc.get_node(host).unwrap().layout.layout_dirty);
        assert!(doc.get_node(tail).unwrap().layout.layout_dirty);
    }
}

#[test]
fn final_style_comparison_preserves_automatic_reversed_counter_replay() {
    for precomputed in [false, true] {
        let mut doc = webcore::load_html_vp(
            "<ol id=list reversed><li id=first>Three</li><li>Two</li><li>One</li></ol>",
            400.0, 600.0,
        );
        let list = doc.get_element_by_id("list").unwrap();
        let first = doc.get_element_by_id("first").unwrap();
        assert_eq!(doc.get_node(first).unwrap().style.list_index, 3);
        clear_layout_flags(&mut doc.root);
        let child = doc.create_element("li");
        doc.set_text_content(child, "Added");
        doc.append_child(list, child);
        recascade(&mut doc, precomputed);
        assert_eq!(doc.get_node(first).unwrap().style.list_index, 4);
        assert!(doc.get_node(first).unwrap().layout.layout_dirty);
    }
}

#[test]
fn final_style_comparison_keeps_display_subtree_invalidation() {
    for precomputed in [false, true] {
        let mut doc = webcore::load_html_vp(
            "<style>#stable::selection{color:white}</style><div id=stable><p id=child>Child</p></div>",
            400.0, 600.0,
        );
        let id = doc.get_element_by_id("stable").unwrap();
        let child = doc.get_element_by_id("child").unwrap();
        for display in ["none", "block"] {
            doc.set_attribute(id, "style", &format!("display:{display}"));
            clear_layout_flags(&mut doc.root);
            recascade(&mut doc, precomputed);
            assert_eq!(doc.get_node(id).unwrap().style.box_.display,
                if display == "none" { Display::None } else { Display::Block });
            assert!(doc.get_node(child).unwrap().layout.layout_dirty);
            assert!(doc.get_node(child).unwrap().layout.intrinsic_dirty);
        }
    }
}

#[test]
fn final_style_comparison_does_not_restore_removed_selection() {
    for precomputed in [false, true] {
        let mut doc = webcore::load_html_vp(
            "<style>#stable::selection{color:white}</style><div id=stable>Text</div>",
            400.0, 600.0,
        );
        let id = doc.get_element_by_id("stable").unwrap();
        let previous = doc.get_node(id).unwrap().style.clone();
        assert!(previous.selection_style.is_some());
        doc.stylesheet.rules.retain(|rule| rule.pseudo_element != webcore::css::PseudoElement::Selection);
        clear_layout_flags(&mut doc.root);
        recascade(&mut doc, precomputed);
        let node = doc.get_node(id).unwrap();
        assert!(node.style.selection_style.is_none());
        assert!(!Arc::ptr_eq(&node.style, &previous));
        assert!(node.layout.layout_dirty);
    }
}

#[test]
fn final_style_comparison_keeps_shadow_host_display_invalidation() {
    for precomputed in [false, true] {
        let mut doc = webcore::load_html_vp(
            "<style>#host::selection{color:white}</style><div id=host><template shadowrootmode=open><style>:host{display:block}:host(.hidden){display:none}</style><p>Shadow child</p></template></div>",
            400.0, 600.0,
        );
        let host = doc.get_element_by_id("host").unwrap();
        for class in ["hidden", ""] {
            doc.set_attribute(host, "class", class);
            clear_layout_flags(&mut doc.root);
            recascade(&mut doc, precomputed);
            let node = doc.get_node(host).unwrap();
            assert_eq!(node.style.box_.display,
                if class == "hidden" { Display::None } else { Display::Block });
            let shadow = node.shadow_root.as_ref().unwrap();
            assert!(!shadow.children.is_empty());
            assert!(shadow.children.iter().all(|child|
                child.layout.layout_dirty && child.layout.intrinsic_dirty));
        }
    }
}
