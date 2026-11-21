//! The WHATWG DOM, as this browser implements it.
//!
//! Method names and shapes are the IDL's — `createElement`, `getElementById`,
//! `cloneNode` — not a spelling of our own. That is the whole point: the same
//! surface is implemented by `vybe_widgets`, and later by a binding to a real
//! browser, so which engine is compiled in is a build-time choice and nothing
//! above this layer knows the difference.
//!
//! Node handles are `u64` here and `u32` in the arena. The public surface takes
//! the wider type because that is what the DOM interface uses everywhere;
//! narrowing happens at the boundary, so the arena is untouched.
//!
//! Every mutation goes through these methods, which update both the arena and the
//! WebCore tree (bridge period), and set dirty flags for incremental re-style/layout.

use crate::css::apply_property;
use crate::dom::arena::NodeId;
use crate::dom::top_layer::PointerHit;
use crate::svg::instance::{InstanceTree, SvgUseHit, SvgUseStep};
use crate::types::{
    Document, Overflow, Position, Rect, ScrollSnapContext, TransformCtx, WebCore, snapped_scroll_x,
    snapped_scroll_y, snapped_viewport_scroll_x, snapped_viewport_scroll_y,
};

#[cfg(test)]
#[test]
fn adopt_light_element_retires_source_ids_and_moves_authored_children() {
    let mut source = crate::parse_html(r#"
        <section id="moved" style="filter: url(sprite.svg#tone)">Intro<span id="label">Text</span></section>
        <div id="retained">source remains usable</div>
        <div id="unsupported"><template><span>template content</span></template></div>
        "#);
    let mut destination = crate::parse_html("<main id=target></main>");
    let from = source.get_element_by_id("moved").unwrap();
    let label = source.get_element_by_id("label").unwrap();
    let old_children = source.child_nodes(from);
    let old_text = source.child_nodes(label)[0];
    assert_eq!(old_children.len(), 2);
    assert_eq!(old_children[1], label);
    // Give the source a known render-only wrapper and generated sibling.
    // The arena still contains just the authored children.
    let render = source.find_webcore_mut(from).unwrap();
    let mut wrapper = WebCore::new("#anonymous");
    wrapper.children = std::mem::take(&mut render.children);
    wrapper.children.insert(0, WebCore::new("::before"));
    render.children.push(wrapper);
    assert_eq!(source.child_nodes(from), old_children);

    let unsupported = source.get_element_by_id("unsupported").unwrap();
    assert!(destination.adopt_element_from(&mut source, unsupported).is_none());
    assert!(source.is_connected(unsupported));
    let moved = destination.adopt_element_from(&mut source, from).unwrap();
    assert_eq!(moved.iter().map(|pair| pair.0).collect::<Vec<_>>(), [from, old_children[0], label, old_text]);
    assert!(moved.iter().all(|(old, _)| !source.arena.is_alive(NodeId(*old))));
    assert!(source.get_element_by_id("moved").is_none());
    assert!(source.get_element_by_id("retained").is_some());
    let new_root = moved[0].1;
    assert!(!destination.is_connected(new_root));
    assert_eq!(destination.child_nodes(new_root), [moved[1].1, moved[2].1]);
    let render = destination.find_webcore(new_root).unwrap();
    assert_eq!(render.children.iter().map(|node| node.node_id).collect::<Vec<_>>(),
        [moved[1].1, moved[2].1]);
    assert_eq!(destination.child_nodes(moved[2].1), [moved[3].1]);
    assert_eq!(destination.text_data(moved[3].1), "Text");
    assert_eq!(destination.get_attribute(new_root, "style").as_deref(), Some("filter: url(sprite.svg#tone)"));
    let target = destination.get_element_by_id("target").unwrap();
    destination.append_child(target, new_root);
    assert_eq!(destination.parent_node(new_root), target);
    assert_eq!(destination.query_selector("#moved > #label"), Some(moved[2].1));
}

#[cfg(test)]
#[test]
fn adopting_a_frame_owner_clears_rendered_origin_proof() {
    use std::sync::Arc;

    let mut source = crate::parse_html("<section id='moved'><iframe id='frame'></iframe></section>");
    let mut destination = crate::parse_html("<main></main>");
    let root = source.get_element_by_id("moved").unwrap();
    let frame = source.get_element_by_id("frame").unwrap();
    let pixels = Arc::new(vec![0, 128, 0, 255]);
    let source_box = source.find_webcore_mut(frame).unwrap();
    source_box.publish_embedded_bitmap(pixels.clone(), 1, 1, true);
    assert!(source_box.embedded_svg_reference_filter_allowed());

    let ids = destination.adopt_element_from(&mut source, root).unwrap();
    let (_, new_frame) = ids.into_iter().find(|(old, _)| *old == frame).unwrap();
    let destination_box = destination.find_webcore(new_frame).unwrap();
    assert!(!destination_box.embedded_svg_reference_filter_allowed());
    assert!(Arc::ptr_eq(destination_box.image_data.as_ref().unwrap(), &pixels));
}

#[cfg(test)]
mod split_client_rect_source_tests {
    use super::*;
    use crate::types::{ClientRectSource, Display};

    fn fixture(body: &str, extra: &str) -> Document {
        let mut renderer = crate::Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false));
        let mut doc = crate::parse_html(&format!("<style>body{{margin:0;font:16px/20px 'Rune Cache Fixture'}}#host{{width:300px}}#block{{height:30px}}{extra}</style><div id=host><span id=owner>Before{body}After</span></div>"));
        let engine = renderer.layout_engine();
        engine.viewport_h = 600.0;
        engine.layout(&mut doc, 640.0);
        doc.rebuild_node_index();
        doc
    }

    #[test]
    fn split_client_rect_source_child_transform_and_relative_position_apply_once() {
        let doc = fixture("<div id=block></div>",
            "#host{transform:translate(11px,13px)}#block{position:relative;left:7px;top:5px;transform:translate(17px,19px)}");
        let owner = doc.get_element_by_id("owner").unwrap();
        let block = doc.get_element_by_id("block").unwrap();
        let raw = doc.get_node(block).unwrap().layout.border_rect;
        let expected = Rect::new(raw.x + 28.0, raw.y + 32.0, raw.w, raw.h);
        assert_eq!(doc.get_client_rects(block), vec![expected]);
        // Chrome: the owner reports the block's anonymous block box, under
        // the host's transform only, at the block's unshifted static position.
        let rects = doc.get_client_rects(owner);
        let anonymous = Rect::new(raw.x - 7.0 + 11.0, raw.y - 5.0 + 13.0, 300.0, raw.h);
        assert!(rects.contains(&anonymous), "anonymous block box: {rects:?}");
        assert!(!rects.contains(&expected), "the block's own transform stays its own: {rects:?}");
    }

    #[test]
    fn split_client_rect_source_multiple_fragments_transform_before_union() {
        let mut doc = fixture("<div id=block></div>",
            "#host{transform:translate(11px,13px)}#block{transform:rotate(30deg);transform-origin:0 0}");
        let owner = doc.get_element_by_id("owner").unwrap();
        let block = doc.get_element_by_id("block").unwrap();
        let raw = doc.get_node(block).unwrap().layout.border_rect;
        let fragments = vec![Rect::new(raw.x, raw.y, 30.0, 10.0),
            Rect::new(raw.x + 80.0, raw.y + 40.0, 20.0, 15.0)];
        doc.find_webcore_mut(block).unwrap().layout.box_fragments = fragments.clone();
        let transform = doc.client_rect_transform(block).unwrap();
        let expected: Vec<_> = fragments.into_iter().map(|rect|
            crate::types::transformed_rect(rect, transform)).collect();
        let _ = expected;
        // The owner reports one anonymous block box, not the rotated block.
        let actual = doc.get_client_rects(owner);
        assert!(actual.contains(&Rect::new(raw.x + 11.0, raw.y + 13.0, 300.0, raw.h)), "{actual:?}");
    }

    #[test]
    fn split_client_rect_source_table_wrapper_ignores_the_caption_transform() {
        let doc = fixture("<table id=table><caption id=caption>Caption</caption><tr><td>Cell</td></tr></table>",
            "#host{transform:translate(11px,13px)}table{transform:translate(17px,19px)}caption{transform:translate(5px,7px)}");
        let owner = doc.get_element_by_id("owner").unwrap();
        let table = doc.get_element_by_id("table").unwrap();
        let caption = doc.get_element_by_id("caption").unwrap();
        // Chrome: the table is one wrapper rect under the table's transform;
        // the caption's own transform moves only the caption.
        let expected = doc.get_client_rects(table);
        assert_eq!(expected.len(), 1, "one wrapper box: {expected:?}");
        let caption_rect = doc.get_client_rects(caption)[0];
        assert_eq!((caption_rect.x - expected[0].x, caption_rect.y - expected[0].y), (5.0, 7.0));
        // Chrome: the owner reports the anonymous block box around the whole
        // table wrapper (caption included), without the table's transform.
        let actual = doc.get_client_rects(owner);
        let anonymous = Rect::new(expected[0].x - 17.0, expected[0].y - 19.0, 300.0, expected[0].h);
        assert!(actual.contains(&anonymous), "owner keeps the anonymous wrapper box: {actual:?}");
    }

    #[test]
    fn split_client_rect_source_anonymous_inline_expansion_preserves_border_edges() {
        let mut doc = fixture("<div id=block></div>", "#host{transform:translate(11px,13px)}");
        let owner = doc.get_element_by_id("owner").unwrap();
        let mut inline = WebCore::new("span");
        inline.node_id = u32::MAX;
        std::sync::Arc::make_mut(&mut inline.style).box_.display = Display::Inline;
        inline.layout.box_fragments = vec![Rect::new(20.0, 30.0, 40.0, 10.0),
            Rect::new(20.0, 50.0, 30.0, 10.0)];
        inline.layout.resolved_pad_left = 3.0;
        inline.layout.resolved_pad_right = 5.0;
        inline.layout.resolved_border_top = 2.0;
        let expected = vec![Rect::new(28.0, 41.0, 43.0, 12.0),
            Rect::new(31.0, 61.0, 35.0, 12.0)];
        let mut anonymous = WebCore::new("anonymous-block");
        anonymous.node_id = 0;
        anonymous.children.push(inline);
        let node = doc.find_webcore_mut(owner).unwrap();
        node.children = vec![anonymous];
        node.layout.client_rect_publication = Some(Box::new(crate::types::InlineClientRectPublication { sources: Some(vec![ClientRectSource::DescendantBox {
            path: vec![0].into_boxed_slice(), expected_node_id: 0,
        }].into_boxed_slice()), ..Default::default() }));
        doc.rebuild_node_index();
        assert_eq!(doc.get_client_rects(owner), expected);
    }

    #[test]
    fn split_client_rect_source_transform_uses_physical_path_for_duplicate_ids() {
        let mut doc = fixture("<div id=block></div>", "#host{transform:translate(11px,13px)}");
        let owner = doc.get_element_by_id("owner").unwrap();
        let block = doc.get_element_by_id("block").unwrap();
        let mut first = doc.get_node(block).unwrap().clone();
        let mut second = first.clone();
        first.layout.border_rect = Rect::new(20.0, 30.0, 40.0, 10.0);
        second.layout.border_rect = Rect::new(80.0, 90.0, 50.0, 15.0);
        crate::css::apply_property(std::sync::Arc::make_mut(&mut first.style), "transform", "translate(3px,5px)");
        crate::css::apply_property(std::sync::Arc::make_mut(&mut second.style), "transform", "translate(7px,9px)");
        // Atomic inline sources keep their own transforms (block-level ones
        // report their anonymous block box instead).
        for source in [&mut first, &mut second] {
            std::sync::Arc::make_mut(&mut source.style).box_.display = Display::InlineBlock;
        }
        let node = doc.find_webcore_mut(owner).unwrap();
        node.children = vec![first, second];
        node.layout.client_rect_publication = Some(Box::new(crate::types::InlineClientRectPublication { sources: Some((0..2).map(|index| ClientRectSource::DescendantBox {
            path: vec![index].into_boxed_slice(), expected_node_id: block,
        }).collect::<Vec<_>>().into_boxed_slice()), ..Default::default() }));
        doc.rebuild_node_index();
        assert_eq!(doc.get_client_rects(owner), vec![Rect::new(34.0, 48.0, 40.0, 10.0),
            Rect::new(98.0, 112.0, 50.0, 15.0)]);
    }

    #[test]
    fn split_client_rect_source_anonymous_expansion_uses_nested_split_provenance() {
        let mut doc = fixture("<div id=block></div>", "#host{transform:translate(11px,13px)}");
        let owner = doc.get_element_by_id("owner").unwrap();
        let expected = doc.get_client_rects(owner);
        assert!(expected.len() >= 3);
        let mut nested = doc.get_node(owner).unwrap().clone();
        nested.node_id = u32::MAX;
        let mut anonymous = WebCore::new("anonymous-block");
        anonymous.node_id = 0;
        anonymous.children.push(nested);
        let node = doc.find_webcore_mut(owner).unwrap();
        node.children = vec![anonymous];
        node.layout.client_rect_publication = Some(Box::new(crate::types::InlineClientRectPublication { sources: Some(vec![ClientRectSource::DescendantBox {
            path: vec![0].into_boxed_slice(), expected_node_id: 0,
        }].into_boxed_slice()), ..Default::default() }));
        doc.rebuild_node_index();
        assert_eq!(doc.get_client_rects(owner), expected);
    }

    #[test]
    fn split_client_rect_source_scroll_offsets_are_not_applied_twice() {
        let mut doc = fixture("<div id=block></div>",
            "#host{height:40px;overflow:auto;transform:translate(11px,13px)}#block{transform:translate(17px,19px)}");
        let owner = doc.get_element_by_id("owner").unwrap();
        let host = doc.get_element_by_id("host").unwrap();
        let block = doc.get_element_by_id("block").unwrap();
        doc.find_webcore_mut(host).unwrap().layout.scroll_top = 9.0;
        doc.scroll_y = 7.0;
        let raw = doc.get_node(block).unwrap().layout.border_rect;
        let expected = Rect::new(raw.x + 28.0, raw.y + 16.0, raw.w, raw.h);
        assert_eq!(doc.get_client_rects(block), vec![expected]);
        // The owner's anonymous block box takes the scroll offsets once and
        // not the block's own translation.
        let anonymous = Rect::new(raw.x + 11.0, raw.y - 3.0, 300.0, raw.h);
        assert!(doc.get_client_rects(owner).contains(&anonymous), "{:?}", doc.get_client_rects(owner));
    }
}

#[cfg(test)]
thread_local! {
    static INSERTION_RANGE_SIBLING_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod insertion_range_work_tests {
    use super::*;

    #[test]
    fn streamed_insertions_skip_unused_range_sibling_work() {
        let mut doc = crate::parse_html("<div id=host></div>");
        let host = doc.get_element_by_id("host").unwrap();
        INSERTION_RANGE_SIBLING_VISITS.with(|visits| visits.set(0));
        for _ in 0..64 {
            let child = doc.create_element("span");
            doc.append_child(host, child);
        }
        let first = doc.first_child(host).unwrap();
        for _ in 0..16 {
            let child = doc.create_element("b");
            doc.insert_before(host, child, first);
        }
        assert_eq!(doc.child_nodes(host).len(), 80);
        INSERTION_RANGE_SIBLING_VISITS.with(|visits| assert_eq!(visits.get(), 0));
    }

    #[test]
    fn range_offsets_still_update_and_suppression_skips_sibling_work() {
        let mut doc = crate::parse_html("<div id=host><i></i><b></b><span></span></div>");
        let host = doc.get_element_by_id("host").unwrap();
        let first = doc.first_child(host).unwrap();
        let range = doc.create_range();
        assert!(doc.range_set_start(range, host, 1));
        assert!(doc.range_set_end(range, host, 2));
        INSERTION_RANGE_SIBLING_VISITS.with(|visits| visits.set(0));
        let child = doc.create_element("em");
        doc.insert_before(host, child, first);
        assert_eq!(doc.range_start_offset(range), Some(2));
        assert_eq!(doc.range_end_offset(range), Some(3));
        INSERTION_RANGE_SIBLING_VISITS.with(|visits| assert_eq!(visits.get(), 3));
        doc.suppress_range_updates = true;
        let child = doc.create_element("strong");
        doc.insert_before(host, child, first);
        assert_eq!(doc.range_start_offset(range), Some(2));
        assert_eq!(doc.range_end_offset(range), Some(3));
        INSERTION_RANGE_SIBLING_VISITS.with(|visits| assert_eq!(visits.get(), 3));
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaQueryList {
    pub media: String,
    pub matches: bool,
    /// The list's EventTarget id for `change` listeners; 0 for a snapshot
    /// from [`Document::match_media`] that never reports changes.
    pub target: u32,
}

/// A live `MediaQueryList`: its query and the `matches` last reported.
#[derive(Clone, Debug)]
pub(crate) struct MediaQueryListState {
    pub(crate) target: u32,
    pub(crate) media: String,
    pub(crate) matches: bool,
}

/// CSSOM View request behavior; `instant` is not a CSS property value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScrollBehavior {
    #[default]
    Auto,
    Instant,
    Smooth,
}

impl ScrollBehavior {
    fn is_smooth(self, computed: crate::types::ScrollBehavior) -> bool {
        self == Self::Smooth
            || (self == Self::Auto && computed == crate::types::ScrollBehavior::Smooth)
    }
}

/// CSSOM View `ScrollToOptions`, shared by scrollTo and scrollBy.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScrollToOptions {
    pub left: Option<f32>,
    pub top: Option<f32>,
    pub behavior: ScrollBehavior,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SmoothScrollUpdate {
    pub viewport_changed: bool,
    pub element_changed: bool,
}

fn horizontal_input_cssom_range(node: &WebCore) -> (f32, f32) {
    // The editor pans inside the content box. The CSSOM getter adds the
    // reachable span to the outer padding box, independently of the origin.
    let span = (node.layout.scroll_width - node.layout.content_rect.w).max(0.0);
    if crate::renderer::is_horizontal_rtl_text_input(node) { (-span, 0.0) } else { (0.0, span) }
}

#[cfg(test)]
mod indexed_mutation_tests {
    #[test]
    fn details_open_attribute_incremental_matches_full_cascade() {
        let html = "<style>section:has(details[open]){color:red}details:open + aside{background:blue}details:closed > summary{color:green}details::before{content:attr(open)}aside:nth-child(2 of :is(details[open],aside)){padding-left:9px}</style><section id=ancestor><details id=d><summary id=s>Title</summary><p id=body>Body</p></details><aside id=sibling>Sibling</aside></section><div id=unrelated><p>Untouched</p></div>";
        let mut doc = crate::parse_html(html);
        let mut oracle = crate::parse_html(html);
        let mut engine = crate::layout::LayoutEngine::new();
        let mut full = crate::layout::LayoutEngine::new();
        engine.layout(&mut doc, 400.0);
        full.layout(&mut oracle, 400.0);
        let d = doc.get_element_by_id("d").unwrap();
        let od = oracle.get_element_by_id("d").unwrap();
        let unrelated = doc.get_element_by_id("unrelated").unwrap();
        let unchanged = doc.get_node(unrelated).unwrap().style.clone();
        for open in [true, false, true] {
            if open {
                doc.set_attribute(d, "open", "expanded");
                oracle.set_attribute(od, "open", "expanded");
            } else {
                doc.remove_attribute(d, "open");
                oracle.remove_attribute(od, "open");
            }
            assert!(!doc.style_dirty, "open={open}: attribute mutation must stay incremental");
            assert!(doc.native_state_dirty);
            assert!(!doc.get_node(unrelated).unwrap().cascade_dirty);
            oracle.style_dirty = true;
            engine.layout(&mut doc, 400.0);
            full.layout(&mut oracle, 400.0);
            for name in ["ancestor", "d", "s", "body", "sibling", "unrelated"] {
                let actual = doc.get_node(doc.get_element_by_id(name).unwrap()).unwrap();
                let expected = oracle.get_node(oracle.get_element_by_id(name).unwrap()).unwrap();
                assert_eq!(actual.style.as_ref(), expected.style.as_ref(), "{name} open={open}");
                assert_eq!(actual.layout.border_rect, expected.layout.border_rect, "{name} open={open}");
            }
            assert!(std::sync::Arc::ptr_eq(&unchanged, &doc.get_node(unrelated).unwrap().style));
        }
    }

    #[test]
    fn details_open_attribute_preserves_pending_global_and_scoped_work() {
        for css in ["", "@scope (section){details[open]{color:red}}",
            "@container (width > 1px){details[open]{color:red}}"] {
            let mut doc = crate::parse_html(&format!("<style>{css}</style><section><details id=d><summary>Title</summary></details></section>"));
            crate::layout::LayoutEngine::new().layout(&mut doc, 400.0);
            let d = doc.get_element_by_id("d").unwrap();
            if css.is_empty() { doc.style_dirty = true; }
            doc.set_attribute(d, "open", "");
            assert!(doc.style_dirty, "{css}: preserve full invalidation");
            doc.remove_attribute(d, "open");
            assert!(doc.style_dirty);
        }
    }

    #[test]
    fn appended_node_index_falls_back_after_sibling_insert() {
        let mut doc = crate::html::parse_html(
            "<html><body><main id='parent'><p id='first'></p></main></body></html>",
        );
        doc.rebuild_node_index();
        let parent = doc.query_selector("#parent").unwrap();
        let first = doc.query_selector("#first").unwrap();
        let appended = doc.create_element("span");
        doc.append_child(parent, appended);
        assert!(doc.node_index.contains_key(&appended));
        assert_eq!(doc.find_webcore_mut(appended).unwrap().tag, "span");

        let inserted = doc.create_element("div");
        doc.insert_before(parent, inserted, first);
        doc.find_webcore_mut(appended).unwrap().text = "tracked".to_string();
        assert_eq!(doc.get_box_by_id(appended).unwrap().text, "tracked");
        assert_ne!(doc.get_box_by_id(inserted).unwrap().text, "tracked");
    }
}

// ─── Read ───────────────────────────────────────────────────────────────────

impl Document {
    /// `element.tagName`.
    pub fn tag_name(&self, id: u32) -> Option<&str> {
        if id == 0 {
            return None;
        }
        if let Some(node) = self.arena.try_get(NodeId(id)) {
            if !node.tag.is_empty() {
                return Some(node.tag.as_str());
            }
        }
        // Shadow nodes have no arena entry — the render tree answers for them.
        self.find_webcore(id).map(|n| n.tag.as_str())
    }

    /// HTML §4.2.5.3 pragma directives processed when a `<meta>` is inserted:
    /// the content-language state sets the pragma-set default language.
    pub(crate) fn process_meta_pragma(&mut self, id: u32) {
        if let (Some(name), Some(content)) = (self.get_attribute(id, "name"), self.get_attribute(id, "content"))
            && name.trim().eq_ignore_ascii_case("color-scheme")
            && self.root.namespaces.page_color_scheme().is_none()
            && let Some(scheme) = crate::html::head::parse_meta_color_scheme(&content)
        {
            self.set_document_element_metadata(|metadata| crate::types::NamespaceMetadata::with_page_color_scheme(metadata, &scheme));
        }
        let (Some(equiv), Some(content)) = (self.get_attribute(id, "http-equiv"), self.get_attribute(id, "content"))
        else { return; };
        if !equiv.eq_ignore_ascii_case("content-language") { return; }
        if let Some(language) = crate::html::content_language_pragma(&content) {
            self.set_pragma_default_language(&language);
        }
    }

    /// HTML §4.2.5.3: pragmas run "when a meta element is inserted into the
    /// document", including script insertions and `<meta>` descendants of an
    /// inserted subtree, in tree order. Insertion into a detached tree does
    /// nothing. Chrome also re-runs a connected `<meta>`'s pragma when its
    /// `http-equiv`/`content` change; the spec names only insertion.
    fn process_inserted_meta_pragmas(&mut self, root: u32) {
        if !self.is_connected(root) { return; }
        let mut metas = Vec::new();
        let mut stack = vec![NodeId(root)];
        while let Some(id) = stack.pop() {
            let Some(node) = self.arena.try_get(id) else { continue };
            if node.tag == "meta" { metas.push(id.0); }
            // Push children in reverse so the stack pops them in tree order.
            let mut child = node.last_child;
            while child.is_some() {
                stack.push(child);
                child = self.arena.try_get(child).map_or(NodeId::NONE, |child| child.prev_sibling);
            }
        }
        for id in metas { self.process_meta_pragma(id); }
    }

    /// Record the pragma-set default language on the document element, where
    /// `:lang()` and content-language quote selection read it.
    pub(crate) fn set_pragma_default_language(&mut self, language: &str) {
        if self.root.namespaces.document_language() == Some(language) { return; }
        self.set_document_element_metadata(|metadata| crate::types::NamespaceMetadata::with_document_language(metadata, language));
    }

    /// HTML §3.2.6.2: language information from a higher-level protocol
    /// (the HTTP `Content-Language` header) is the final fallback when no
    /// pragma-set default language exists; a later pragma still replaces
    /// it. A header naming several languages leaves the language unknown,
    /// so only a single tag applies (its first token, as the pragma).
    pub fn set_protocol_default_language(&mut self, header: &str) {
        if self.root.namespaces.document_language().is_some() { return; }
        let Some(language) = crate::html::content_language_pragma(header) else { return };
        self.set_document_element_metadata(|metadata| crate::types::NamespaceMetadata::with_document_language(metadata, &language));
    }

    /// Replace the document element's metadata in the arena and render tree
    /// and restyle: document-level state it carries feeds the cascade.
    fn set_document_element_metadata(&mut self,
        update: impl FnOnce(&std::sync::Arc<crate::types::NamespaceMetadata>) -> std::sync::Arc<crate::types::NamespaceMetadata>)
    {
        let id = self.root.node_id;
        let namespaces = update(&self.root.namespaces);
        if self.arena.is_alive(NodeId(id)) {
            self.arena.get_mut(NodeId(id)).namespaces = namespaces.clone();
            self.arena.mark_dirty(NodeId(id), crate::dom::arena::DirtyFlags::STYLE);
        }
        self.root.namespaces = namespaces;
        self.style_dirty = true;
        self.root.layout.layout_dirty = true;
    }

    /// Get an attribute value.
    pub fn get_attribute(&self, id: u32, key: &str) -> Option<String> {
        if id == 0 {
            return None;
        }
        let id = match self.svg_use_event_handle(id) {
            Some(instance) => instance.corresponding?,
            None => id,
        };
        let folded = self.fold_attribute_name(id, key);
        if let Some(v) = self
            .arena
            .try_get(NodeId(id))
            .and_then(|n| n.attributes.get(&folded))
        {
            return Some(v.clone());
        }
        // Shadow-tree nodes are not mirrored into the arena, so the arena has
        // nothing for them and every attribute read came back empty — a
        // `<slot name=title>` reported no name at all. The render tree is the
        // authority for those, and `find_webcore` reaches them.
        self.find_webcore(id)
            .and_then(|n| n.attributes.authored_attribute(&folded).cloned())
    }

    /// Get the text content of a node and all its descendants.
    pub fn text_content(&self, id: u32) -> String {
        if id == 0 {
            return String::new();
        }
        let mut out = String::new();
        // ⛔ A shadow node is not in the arena — its id comes from a separate
        // descending space — so `collect_text`'s `arena.get` PANICKED on
        // `shadowRoot.querySelector("p").textContent`, an ordinary call with
        // no workaround. The render tree is where a shadow tree lives, and it
        // answers the same question.
        if !self.arena.is_alive(NodeId(id)) {
            if let Some(node) = self.find_webcore(id) {
                Self::collect_text_render(node, &mut out);
            } else if let Some(root) = self.shadow_root_by_id(id) {
                for child in &root.children {
                    Self::collect_text_render(child, &mut out);
                }
            }
            return out;
        }
        self.collect_text(NodeId(id), &mut out);
        out
    }

    /// `textContent` over the RENDER tree, for the nodes the arena has never
    /// held. Same exclusion as [`Self::collect_text`] — comments carry data
    /// and are not content.
    ///
    /// ⛔ That version also excludes processing instructions and this does not,
    /// which is the same rule over a narrower input rather than a looser one:
    /// the only nodes reaching here are shadow trees, built by the HTML parser,
    /// which folds `<?…?>` into a comment (HTML §13.2.5.42). A PI's render box
    /// carries its TARGET as its tag, so a tag-based test could not express the
    /// exclusion anyway. Pinned by
    /// `a_processing_instruction_in_shadow_markup_is_a_comment`.
    fn collect_text_render(node: &WebCore, out: &mut String) {
        if node.tag != "#comment" && !node.text.is_empty() {
            out.push_str(&node.text);
        }
        for child in &node.children {
            Self::collect_text_render(child, out);
        }
    }

    fn collect_text(&self, id: NodeId, out: &mut String) {
        let node = self.arena.get(id);
        // DOM §4.4: `textContent` concatenates the data of every descendant
        // EXCEPT comments and processing instructions. Those carry data too,
        // and including them would leak markup that is not content.
        //
        // Stated as an EXCLUSION rather than "text nodes only" on purpose:
        // `set_text_content` stores the string on the ELEMENT node instead of
        // building a child text node, so an allow-list of `NodeType::Text`
        // silently made `textContent` empty after every such write. Reading the
        // parser alone does not reveal that — it only ever puts text on
        // `#text` nodes.
        let is_markup_only = matches!(
            node.node_type,
            crate::dom::arena::NodeType::Comment
                | crate::dom::arena::NodeType::ProcessingInstruction
        );
        if !is_markup_only && !node.text.is_empty() {
            out.push_str(&node.text);
        }
        let mut child = node.first_child;
        while child.is_some() {
            self.collect_text(child, out);
            child = self.arena.get(child).next_sibling;
        }
    }

    /// `node.parentNode` — 0 when there is none.
    pub fn parent_node(&self, id: u32) -> u32 {
        if id == 0 || crate::dom::events::is_document_target(id) {
            return 0;
        }
        if let Some(instance) = self.svg_use_event_handle(id) {
            return instance.parent.unwrap_or(0);
        }
        // `<html>`'s parent is the DOCUMENT, not nothing. It read as an orphan,
        // which is why `getRootNode()` stopped at the document element.
        if id == self.root.node_id {
            return crate::dom::events::DOCUMENT_TARGET;
        }
        // The doctype hangs off the document, not off any element.
        if id != 0 && id == self.doctype {
            return crate::dom::events::DOCUMENT_TARGET;
        }
        let p = self.arena.try_get(NodeId(id)).map_or(0, |n| n.parent.0);
        if p == 0 && self.find_webcore(id).is_some() && id != self.root.node_id {
            // A shadow-tree node has no arena parent; its parent is its host.
            if let Some(h) = self.shadow_host_of_child(id) {
                return h;
            }
        }
        p
    }

    /// The node that directly contains `id` in the render tree.
    ///
    /// ⛔ For a TOP-LEVEL shadow child the answer is the shadow ROOT, not the
    /// host. Chrome: `p.parentNode === root` is true and `p.parentElement` is
    /// **null**, because a `ShadowRoot` is a `DocumentFragment` and not an
    /// element. Answering the host here flattened the shadow boundary — the
    /// one boundary the whole feature exists to draw.
    fn shadow_host_of_child(&self, id: u32) -> Option<u32> {
        fn walk(n: &WebCore, id: u32) -> Option<u32> {
            if let Some(sr) = &n.shadow_root {
                if sr.children.iter().any(|c| c.node_id == id) {
                    return Some(sr.node_id);
                }
                for c in &sr.children {
                    if let Some(f) = walk(c, id) {
                        return Some(f);
                    }
                }
            }
            if n.children.iter().any(|c| c.node_id == id) {
                return Some(n.node_id);
            }
            n.children.iter().find_map(|c| walk(c, id))
        }
        walk(&self.root, id)
    }

    /// The HOST element whose shadow tree contains `id`, at any depth.
    ///
    /// `shadow_host_of_child` answers the PARENT, which for a shadow tree's top
    /// level is the shadow root — a different question. Connectedness needs the
    /// host, because that is the node that is or is not in the document.
    ///
    /// ⛔ Walks the whole render tree, and `is_connected` recurses through it
    /// once per nesting level. Fine for the one-or-two shadow roots a page
    /// has; worth knowing before putting `is_connected` in a loop.
    fn shadow_host_of(&self, id: u32) -> Option<u32> {
        fn contains(n: &WebCore, id: u32) -> bool {
            n.node_id == id || n.children.iter().any(|c| contains(c, id))
        }
        fn walk(n: &WebCore, id: u32) -> Option<u32> {
            if let Some(sr) = &n.shadow_root {
                if sr.node_id == id || sr.children.iter().any(|c| contains(c, id)) {
                    return Some(n.node_id);
                }
                for c in &sr.children {
                    if let Some(h) = walk(c, id) {
                        return Some(h);
                    }
                }
            }
            n.children.iter().find_map(|c| walk(c, id))
        }
        walk(&self.root, id)
    }

    /// `document` — the id of the document node itself.
    pub fn document_node(&self) -> u32 {
        crate::dom::events::DOCUMENT_TARGET
    }

    /// `node.childNodes` — every child, of every kind, in tree order.
    pub fn child_nodes(&self, id: u32) -> Vec<u32> {
        if id == 0 {
            return Vec::new();
        }
        // A shadow root's children are its tree's top level; a node INSIDE a
        // shadow tree has children of its own that the arena never saw. Both
        // are answered from the render tree, which is where a shadow tree
        // lives.
        if crate::dom::arena::is_shadow_node_id(id) {
            if let Some(root) = self.shadow_root_by_id(id) {
                return root.children.iter().map(|c| c.node_id).collect();
            }
            return self
                .find_webcore(id)
                .map(|n| n.children.iter().map(|c| c.node_id).collect())
                .unwrap_or_default();
        }
        // ⛔ The DOCUMENT is not an arena node — `arena.children` asserts on
        // its id and PANICKED here, the same unguarded-`get` shape as the
        // shadow ids. Its children are the doctype and the document element,
        // in that order (measured: `document.firstChild === document.doctype`).
        if crate::dom::events::is_document_target(id) {
            let mut kids = Vec::new();
            if self.doctype != 0 {
                kids.push(self.doctype);
            }
            if self.root.node_id != 0 {
                kids.push(self.root.node_id);
            }
            return kids;
        }
        if !self.arena.is_alive(NodeId(id)) {
            return Vec::new();
        }
        self.arena.children(NodeId(id)).map(|c| c.0).collect()
    }

    /// Get the next sibling node_id (0 if none).
    pub fn next_sibling(&self, id: u32) -> u32 {
        if id == 0 {
            return 0;
        }
        self.arena
            .try_get(NodeId(id))
            .map_or(0, |n| n.next_sibling.0)
    }

    /// `node.previousSibling` — 0 when there is none.
    pub fn previous_sibling(&self, id: u32) -> u32 {
        if id == 0 {
            return 0;
        }
        self.arena
            .try_get(NodeId(id))
            .map_or(0, |n| n.prev_sibling.0)
    }
}

// ─── WHATWG tree operations ─────────────────────────────────────────────────

impl Document {
    /// `element.innerHTML` (getter) — the serialization of a node's CHILDREN,
    /// not of the node itself. `serialize_box` already knew how to write a
    /// subtree; the only thing missing was the DOM spelling in front of it.
    pub fn inner_html(&self, id: u32) -> String {
        if id == 0 {
            return String::new();
        }
        if let Some(root) = self.shadow_root_by_id(id) {
            let mut out = String::new();
            for child in &root.children {
                crate::html::serializer::serialize_node(self, child, &mut out);
            }
            return out;
        }
        // A template serializes its CONTENT (HTML §13.3 "serializing HTML
        // fragments" step 2): its element children are always empty.
        let node = match self.template_content_box(id).or_else(|| self.find_webcore(id)) {
            Some(n) => n,
            // A node created but never inserted still has an `innerHTML`.
            None => match self.pending_nodes.get(&id) {
                Some(n) => n,
                None => return String::new(),
            },
        };
        let mut out = String::new();
        let verbatim = crate::html::serializer::text_serializes_verbatim(&node.tag);
        for child in &node.children {
            if verbatim && child.tag == "#text" {
                out.push_str(&child.text);
            } else {
                crate::html::serializer::serialize_node(self, child, &mut out);
            }
        }
        out
    }

    /// `node.cloneNode(deep)`. The clone is DETACHED — WHATWG gives it no
    /// parent — so it lands in `pending_nodes` exactly like a freshly created
    /// node, and the same `dom_append_child` attaches it.
    pub fn clone_node(&mut self, id: u32, deep: bool) -> u32 {
        if id == 0 {
            return 0;
        }
        // Cloned out of the tree FIRST so the recursion below owns its source.
        // `clone_subtree` needs `&mut self` for the arena, which it could not
        // have while still borrowing a box out of `self.root`.
        let src = match self.find_webcore(id).cloned() {
            Some(b) => b,
            None => match self.pending_nodes.get(&id).cloned() {
                Some(b) => b,
                None => return 0,
            },
        };
        let clone = self.clone_subtree(&src, deep);
        let new_id = clone.node_id;
        self.pending_nodes.insert(new_id, clone);
        new_id
    }

    /// DOM §4.5 "clone a node" into this document from `other` (`importNode`,
    /// and the copy behind adopting a node of another document's arena):
    /// detached like `clone_node`'s result. 0 when `other` has no node `id`.
    /// A `<template>`'s contents are not carried (they live in `other`'s
    /// template map); callers refuse those.
    pub fn import_node_from(&mut self, other: &Document, id: u32, deep: bool) -> u32 {
        if id == 0 {
            return 0;
        }
        let Some(src) = other.find_webcore(id).cloned().or_else(|| other.pending_nodes.get(&id).cloned()) else {
            return 0;
        };
        let clone = self.clone_subtree(&src, deep);
        let new_id = clone.node_id;
        self.pending_nodes.insert(new_id, clone);
        new_id
    }

    /// Recursively rebuild `src` with fresh identities in BOTH stores.
    ///
    /// `src` must be owned by the caller, not borrowed out of `self` — the
    /// arena writes here need `&mut self`.
    fn clone_subtree(&mut self, src: &WebCore, deep: bool) -> WebCore {
        let new_id = match src.tag.as_str() {
            "#text" => self.arena.create_text(&src.text),
            "#comment" => self.arena.create_comment(&src.text),
            // A fragment clones as a fragment (DOM §4.4 "clone a node"), so
            // `appendChild(template.content.cloneNode(true))` inserts its
            // children rather than a `#document-fragment` element.
            "#document-fragment" => self.arena.create_document_fragment(),
            _ => {
                let a = self.arena.create_element(&src.tag);
                for (k, v) in &src.attributes {
                    self.arena
                        .get_mut(a)
                        .attributes
                        .insert(k.clone(), v.clone());
                }
                a
            }
        };

        self.arena.get_mut(new_id).namespaces = src.namespaces.clone();
        self.arena.get_mut(new_id).namespace = src.namespaces.namespace_uri().map(str::to_owned);
        self.arena.get_mut(new_id).attribute_ns = src.namespaces.attribute_namespaces()
            .map(|(name, uri)| (name.to_owned(), uri.to_owned())).collect();
        if src.tag == "link" && src.namespaces.namespace() == &crate::types::Namespace::Html {
            self.dynamic_style_slots.insert(new_id.0, None);
        }
        let mut b = src.clone();
        b.node_id = new_id.0;
        b.children.clear();

        // A shallow clone copies the node and no descendants — DOM §4.4.
        if deep {
            for child in &src.children {
                let child_box = self.clone_subtree(child, true);
                self.arena.append_child(new_id, NodeId(child_box.node_id));
                b.children.push(child_box);
            }
            // HTML §4.12.3 cloning steps: the template's content is copied.
            if crate::dom::template::is_html_template(src) {
                self.next_node_id = self.next_node_id.max(new_id.0 + 1);
                self.clone_template_content(src.node_id, new_id.0);
            }
        }

        self.next_node_id = self.next_node_id.max(new_id.0 + 1);
        b
    }

    /// `parent.replaceChild(new, old)`.
    ///
    /// Composed from the two operations that already dual-write correctly
    /// rather than open-coded: insert the replacement ahead of the outgoing
    /// node, then remove it. A hand-rolled version would be a third place that
    /// has to remember the arena, the render tree AND the dirty flags.
    pub fn replace_child(&mut self, parent: u32, new_child: u32, old_child: u32) -> bool {
        if parent == 0 || new_child == 0 || old_child == 0 {
            return false;
        }
        if !self.arena.is_alive(NodeId(old_child)) {
            return false;
        }
        // WHATWG throws NotFoundError when `old` is not a child of `parent`.
        if self.arena.get(NodeId(old_child)).parent.0 != parent {
            return false;
        }
        self.insert_before(parent, new_child, old_child);
        self.remove_child(old_child);
        true
    }
}

// ─── Node kind predicates, character data, and the rest of the IDL ──────────

impl Document {
    /// `document.body`.
    pub fn body(&self) -> Option<u32> {
        self.query_selector("body")
    }

    /// The container frame's `[marginwidth, marginheight]` this child
    /// document's body takes as its last margin hint (HTML §15.3.3).
    pub(crate) fn container_frame_margins(&self) -> Option<[Option<u32>; 2]> {
        self.root.namespaces.container_frame_margins()
    }

    /// Sets [`Self::container_frame_margins`] on the document element and
    /// restyles the body; returns whether the margins changed.
    pub(crate) fn set_container_frame_margins(&mut self, margins: Option<[Option<u32>; 2]>) -> bool {
        let Some(html) = self.document_element() else { return false };
        if self.container_frame_margins() == margins { return false; }
        let namespaces = crate::types::NamespaceMetadata::with_container_frame_margins(&self.root.namespaces, margins);
        if self.arena.is_alive(NodeId(html)) { self.arena.get_mut(NodeId(html)).namespaces = namespaces.clone(); }
        self.root.namespaces = namespaces;
        if let Some(body) = self.body() {
            self.arena.mark_dirty(NodeId(body), crate::dom::arena::DirtyFlags::STYLE);
            if let Some(node) = self.find_webcore_for_layout_mut(body) {
                node.layout.layout_dirty = true;
                node.layout.intrinsic_dirty = true;
            }
        }
        self.style_dirty = true;
        true
    }

    /// Which grammar this document was built from.
    pub fn kind(&self) -> crate::types::DocumentKind {
        self.kind
    }

    /// `node.nodeType === Node.ELEMENT_NODE`.
    pub fn is_element(&self, id: u32) -> bool {
        self.node_type(id) == 1
    }

    pub fn is_text_node(&self, id: u32) -> bool {
        self.node_type(id) == 3
    }

    pub fn is_comment_node(&self, id: u32) -> bool {
        self.node_type(id) == 8
    }

    /// DOM §4.10 `CharacterData` — text, CDATA, comment and processing
    /// instruction. The nodes that HAVE `data`, which is exactly the set whose
    /// `nodeValue` is non-null.
    pub fn is_character_data(&self, id: u32) -> bool {
        matches!(self.node_type(id), 3 | 4 | 7 | 8)
    }

    /// `CharacterData.data` — this node's OWN text, not its descendants'.
    ///
    /// Different question from `text_content`, which concatenates a subtree.
    /// On an element this is empty, because an element has no data of its own.
    pub fn text_data(&self, id: u32) -> String {
        if id == 0 || !self.arena.is_alive(NodeId(id)) {
            return String::new();
        }
        self.arena.get(NodeId(id)).text.clone()
    }

    /// `CharacterData.data = …`.
    pub fn set_text_data(&mut self, id: u32, data: &str) {
        if id == 0 || !self.arena.is_alive(NodeId(id)) {
            return;
        }
        // The `data` SETTER is `replaceData(0, length, data)` (DOM §4.10), and
        // that is exactly how a live range sees it — which is why assigning a
        // whole new string drove a `(1, 4)` range to `(0, 0)` in Chrome rather
        // than leaving the offsets alone.
        let old_len = self.character_data_length(id);
        self.ranges_after_replace_data(id, 0, old_len, data.encode_utf16().count());
        self.set_text_data_raw(id, data);
    }

    /// The write with no range bookkeeping — for callers that have already
    /// done it with better information than "the whole string changed".
    fn set_text_data_raw(&mut self, id: u32, data: &str) {
        if id == 0 || !self.arena.is_alive(NodeId(id)) {
            return;
        }
        if self.arena.get(NodeId(id)).text == data {
            return;
        }
        self.arena.get_mut(NodeId(id)).text = data.to_string();
        if let Some(node) = self.find_webcore_for_layout_mut(id) {
            node.text = data.to_string();
            node.layout.layout_dirty = true;
            node.layout.intrinsic_dirty = true;
        }
        self.style_dirty = true;
        // A shadow tree's `<style>` text is its tree's sheet, which
        // `sync_dynamic_style_sheets` (document sheets only) never reads.
        let parent = self.arena.get(NodeId(id)).parent;
        if let Some(host) = self.shadow_style_text_owner(parent.0) {
            self.resync_shadow_style_sources(host);
        }
        // Text inside inline SVG (a `<text>` in a `<clipPath>`) lives in the
        // root's native tree too, which the painter walks (WPT css-masking
        // `clip-path-descendant-text-mutated-001`).
        // Only a parent in the SVG namespace pays the tree lookup.
        if parent.0 != 0 && self.arena.try_get(parent)
            .is_some_and(|entry| *entry.namespaces.namespace() == crate::types::Namespace::Svg)
        {
            self.note_svg_structure_change(parent.0);
        }
        self.sync_dynamic_style_sheets();
    }

    /// The host whose shadow tree holds `parent` when `parent` is a `<style>`
    /// there: a change to its text children changes that tree's sheet
    /// (HTML "update a style block"; css-scoping-1 §3), so the caller rebuilds
    /// it with `resync_shadow_style_sources`. One branch on pages without
    /// shadow roots.
    fn shadow_style_text_owner(&self, parent: u32) -> Option<u32> {
        if parent == 0 || !self.arena.has_shadow_roots() { return None; }
        let entry = self.arena.try_get(NodeId(parent))?;
        if !entry.tag.eq_ignore_ascii_case("style") { return None; }
        self.arena.shadow_host_of(NodeId(parent)).map(|host| host.0)
    }

    /// `CharacterData.length` — in UTF-16 code units, which is what every
    /// offset in this interface is counted in.
    ///
    /// Not `str::len` and not `chars().count()`: DOM offsets are UTF-16, so an
    /// emoji is TWO and `é` is one. A Rust byte offset would disagree with a
    /// script on any non-ASCII text.
    pub fn character_data_length(&self, id: u32) -> usize {
        self.text_data(id).encode_utf16().count()
    }

    /// `CharacterData.substringData(offset, count)`.
    ///
    /// `None` when `offset` is past the end — the spec throws `IndexSizeError`
    /// there, and this is the shape a caller can turn into one. A `count` that
    /// runs past the end is clamped, exactly as the spec says.
    pub fn substring_data(&self, id: u32, offset: usize, count: usize) -> Option<String> {
        let units: Vec<u16> = self.text_data(id).encode_utf16().collect();
        if offset > units.len() {
            return None;
        }
        let end = offset.saturating_add(count).min(units.len());
        Some(String::from_utf16_lossy(&units[offset..end]))
    }

    /// `CharacterData.replaceData(offset, count, data)` — the primitive the
    /// other four mutators are defined in terms of (DOM §4.10).
    pub fn replace_data(&mut self, id: u32, offset: usize, count: usize, data: &str) -> bool {
        let units: Vec<u16> = self.text_data(id).encode_utf16().collect();
        if offset > units.len() {
            return false;
        }
        let end = offset.saturating_add(count).min(units.len());
        let mut out: Vec<u16> = units[..offset].to_vec();
        out.extend(data.encode_utf16());
        out.extend_from_slice(&units[end..]);
        // The PRECISE hook: a boundary past the replaced run slides by the
        // size change and one inside it collapses onto the run's start.
        // Routing through `set_text_data` would report "the whole string
        // changed" and drive every boundary to 0.
        self.ranges_after_replace_data(id, offset, end - offset, data.encode_utf16().count());
        self.set_text_data_raw(id, &String::from_utf16_lossy(&out));
        true
    }

    /// `CharacterData.appendData(data)`.
    pub fn append_data(&mut self, id: u32, data: &str) -> bool {
        let len = self.character_data_length(id);
        self.replace_data(id, len, 0, data)
    }

    /// `CharacterData.insertData(offset, data)`.
    pub fn insert_data(&mut self, id: u32, offset: usize, data: &str) -> bool {
        self.replace_data(id, offset, 0, data)
    }

    /// `CharacterData.deleteData(offset, count)`.
    pub fn delete_data(&mut self, id: u32, offset: usize, count: usize) -> bool {
        self.replace_data(id, offset, count, "")
    }

    /// `Text.splitText(offset)` — cut this node in two and return the NEW node,
    /// which holds everything from `offset` on and becomes the next sibling.
    ///
    /// Returns `None` for a bad offset or a non-text node; the spec throws
    /// `IndexSizeError` for the former.
    pub fn split_text(&mut self, id: u32, offset: usize) -> Option<u32> {
        if self.node_type(id) != 3 {
            return None;
        }
        let tail = self.substring_data(id, offset, usize::MAX)?;
        let new_id = self.create_text_node(&tail);
        // ⛔ A split is not a delete plus an insert as far as a live range is
        // concerned: it has its OWN rule (a boundary past the cut moves to the
        // NEW node), and letting the two internal edits fire their generic
        // hooks would apply a second, wrong adjustment on top of it.
        let was = std::mem::replace(&mut self.suppress_range_updates, true);
        self.delete_data(id, offset, usize::MAX);
        let parent = self.parent_node(id);
        if parent != 0 {
            // Insert directly after this node. A detached text node has no
            // parent and the new node simply stays detached, per the spec.
            let next = self.next_sibling(id);
            if next != 0 {
                self.insert_before(parent, new_id, next);
            } else {
                self.append_child(parent, new_id);
            }
        }
        self.suppress_range_updates = was;
        self.ranges_after_split_text(id, offset, new_id);
        Some(new_id)
    }

    /// `Text.wholeText` — the concatenated data of this node and the run of
    /// text-node siblings it sits in, with no element between them.
    pub fn whole_text(&self, id: u32) -> String {
        if self.node_type(id) != 3 {
            return String::new();
        }
        let parent = self.parent_node(id);
        if parent == 0 {
            return self.text_data(id);
        }
        let sibs = self.child_nodes(parent);
        let Some(at) = sibs.iter().position(|n| *n == id) else {
            return self.text_data(id);
        };
        let mut start = at;
        while start > 0 && self.node_type(sibs[start - 1]) == 3 {
            start -= 1;
        }
        let mut end = at + 1;
        while end < sibs.len() && self.node_type(sibs[end]) == 3 {
            end += 1;
        }
        sibs[start..end]
            .iter()
            .map(|n| self.text_data(*n))
            .collect()
    }

    /// `node.getRootNode()` — the topmost ancestor.
    ///
    /// ⚠ DEVIATION: the spec's answer for a connected node is the DOCUMENT, and
    /// this returns the document ELEMENT (`<html>`), because webcore's tree has
    /// no document node — the only `NodeType::Document` in the arena is the
    /// dead sentinel in slot 0. Everything else about this is spec-correct;
    /// the missing node is tracked as its own item, and it is the same gap that
    /// keeps `ownerDocument` from ever answering null.
    ///
    /// `composed` follows a shadow root out to its host; without it the walk
    /// stops at the shadow boundary, which is the point of a shadow root.
    pub fn get_root_node(&self, id: u32, composed: bool) -> u32 {
        if crate::dom::events::is_document_target(id) {
            return id;
        }
        if id == 0 {
            return 0;
        }
        if let Some(instance) = self.svg_use_event_handle(id) {
            return if composed { self.get_root_node(instance.outer_host, true) } else { instance.root };
        }
        let mut cur = id;
        loop {
            // A shadow root is the root of its tree unless `composed` asks to
            // cross the boundary — that is the whole point of the option.
            if !composed {
                if let Some(host) = self.shadow_host(cur) {
                    // DOM §4.4: the root of a node in a shadow tree is its
                    // ShadowRoot; a render-only tree without one (a unit-test
                    // tree) names its host instead.
                    return self.find_webcore(host).and_then(|node| node.shadow_root.as_ref())
                        .map_or(host, |sr| sr.node_id);
                }
            }
            let parent = self.parent_node(cur);
            if parent == 0 {
                // `composed` crosses from a shadow root to its host.
                if composed && let Some(host) = self.host_of_shadow_root(cur) {
                    cur = host;
                    continue;
                }
                return cur;
            }
            cur = parent;
        }
    }

    /// `node.ownerDocument` — null for the document itself (DOM §4.4), which
    /// is why this is an `Option` rather than the document's own id.
    ///
    /// ⚠ DEVIATION, same cause as `get_root_node`: with no document node in the
    /// tree this hands back the document ELEMENT, and the `None` arm is
    /// unreachable — `node_type` never answers 9 for a live node. Chrome
    /// answers `null` for `document.ownerDocument`; we answer the `<html>`
    /// element for it.
    pub fn owner_document(&self, id: u32) -> Option<u32> {
        if id == 0 {
            return None;
        }
        // Null for the document itself (DOM §4.4) — now reachable, because
        // there is a document node to be.
        if crate::dom::events::is_document_target(id) {
            return None;
        }
        Some(crate::dom::events::DOCUMENT_TARGET)
    }

    /// `node.isSameNode(other)` — identity, not equality.
    pub fn is_same_node(&self, id: u32, other: u32) -> bool {
        id != 0 && id == other
    }

    /// `node.baseURI` — the document base URL.
    pub fn base_uri(&self, _id: u32) -> String {
        self.base_url.clone()
    }

    /// `element.hasAttribute(name)`.
    ///
    /// Not `getAttribute(..).is_some()` at the call site: an attribute present
    /// with an empty value is PRESENT, and `checked=""` is exactly that case.
    pub fn has_attribute(&self, id: u32, name: &str) -> bool {
        if id == 0 || !self.arena.is_alive(NodeId(id)) {
            return false;
        }
        self.arena
            .get(NodeId(id))
            .attributes
            .contains_key(&self.fold_attribute_name(id, name))
    }

    /// `input.checked` — a BOOLEAN ATTRIBUTE: present is true, absent is false.
    /// Its value is irrelevant, which is why this asks `has_attribute`.
    /// `input.checked` — CHECKEDNESS, the live state (HTML §4.10.5.3).
    ///
    /// Not `hasAttribute("checked")`: that is `defaultChecked`, the value a
    /// form reset restores to. They start equal and part company the moment
    /// anything ticks the box.
    pub fn checked(&self, id: u32) -> bool {
        self.find_webcore(id)
            .map(|n| n.checkedness)
            .unwrap_or(false)
    }

    /// `input.checked = b` — the IDL setter.
    ///
    /// Sets checkedness and raises the dirty checkedness flag, which is what
    /// stops a later `setAttribute("checked", …)` moving the box back. It does
    /// NOT touch the attribute: script ticking a box no more rewrites the
    /// document than a user clicking one does.
    ///
    /// This used to add and remove the `checked` ATTRIBUTE, which made the
    /// markup and the state one store — so `getAttribute("checked")` reported
    /// clicks, and the reset algorithm had nothing left to restore to.
    pub fn set_checked(&mut self, id: u32, checked: bool) {
        if let Some(node) = self.find_webcore_for_layout_mut(id) {
            node.checkedness = checked;
            node.dirty_checked = true;
            // **Invalidate what this changed.** The old body wrote the
            // attribute through `set_attribute`, which marked the node dirty as
            // a side effect; writing the state field directly loses that, and a
            // cached cascade then keeps answering `:checked` from before the
            // change.
            node.layout.layout_dirty = true;
            node.layout.intrinsic_dirty = true;
        }
        // `:checked` is a SELECTOR, so checkedness is an input to the cascade,
        // not just to the painter — and the cascade is cached per element.
        self.style_dirty = true;
    }

    /// `input.indeterminate` (HTML §4.10.5.4): a flag with no content
    /// attribute, read by `:indeterminate` (`css/matching.rs`) from the
    /// element's state; style re-matches.
    pub fn set_indeterminate(&mut self, id: u32, indeterminate: bool) {
        if let Some(node) = self.find_webcore_for_layout_mut(id) {
            node.data.insert("indeterminate".into(), indeterminate.to_string());
            node.layout.layout_dirty = true;
        }
        self.style_dirty = true;
    }

    /// `input.indeterminate`.
    pub fn indeterminate(&self, id: u32) -> bool {
        self.find_webcore(id).is_some_and(|node| node.data.get("indeterminate").is_some_and(|v| v == "true"))
    }

    /// Host/browser autofill state for `:autofill`.
    ///
    /// Autofill is not a content attribute, so this updates element state only
    /// and dirties style for selector re-matching.
    pub fn set_autofilled(&mut self, id: u32, autofilled: bool) {
        if let Some(node) = self.find_webcore_for_layout_mut(id) {
            if node.autofilled == autofilled {
                return;
            }
            node.autofilled = autofilled;
            node.layout.layout_dirty = true;
            node.layout.intrinsic_dirty = true;
        }
        self.style_dirty = true;
    }

    /// `element.focus()`.
    ///
    /// Focus is a field on the document here — `process_key_event` reads
    /// `focused_box` to decide which control receives typing, so setting it IS
    /// focusing.
    pub fn focus(&mut self, id: u32) {
        let mut ancestor = self.scroll_into_view_parent(id);
        while ancestor != 0 && !crate::dom::events::is_document_target(ancestor) {
            if self.find_webcore(ancestor).is_some_and(WebCore::has_css_replacement_image) {
                return;
            }
            ancestor = self.scroll_into_view_parent(ancestor);
        }
        // ⛔ The first refusal in this crate. An inert subtree cannot take
        // focus, and Chrome's answer when it refuses is that `activeElement`
        // stays exactly where it was — focus does NOT fall back to the nearest
        // focusable ancestor (measured: it remained on the body).
        let focusable = |doc: &Self| !doc.is_inert(id)
            && !doc.is_actually_disabled(id)
            && (doc.find_webcore(id).is_some_and(crate::types::is_focusable_node)
                || doc.is_focusable_scroll_region(id));
        // "Being rendered" is a fact about current style (HTML focusing
        // steps; Chrome updates style inside `focus()`): an element that
        // style changes since the last cascade made rendered, such as one
        // shown by its parent's `:focus-within`, takes the focus (WPT
        // selectors `focus-within-010`). Flushed only when the stale
        // answer refuses, in a document already laid out.
        if !focusable(self) {
            if self.layout_generation == 0
                || !(self.native_state_dirty || self.needs_computed_style_update())
            {
                return;
            }
            self.flush_standalone_computed_style();
            if !focusable(self) {
                return;
            }
        }
        if self.set_focus_target(id, self.keyboard_focus) && self.focused_box == id {
            // HTML focusing steps: the focused element is scrolled into view
            // "if needed", through `overflow: hidden` scrollers too (WPT
            // css-contain `contain-body-overflow-002`). Inside skipped
            // `content-visibility: auto` contents the scroll waits for the
            // layout that focus makes them relevant for.
            if self.defer_scroll_into_skipped_contents(id) {
                self.content_visibility_forced_nearest = true;
            } else {
                self.scroll_into_view_inner_aligned(id, true);
            }
        }
    }

    /// `getComputedStyle(element)` — the resolved property set after the
    /// cascade.
    ///
    /// Each engine answers with ITS OWN computed-style type (`ComputedStyle`
    /// here, `css::CssProperties` in the other), because the resolved form is
    /// an internal representation and no two engines share one. What crosses
    /// the seam is the string-keyed `computed_style_property` below, which both
    /// answer identically — the same split a browser draws between its internal
    /// style struct and the `CSSStyleDeclaration` it hands to script.
    pub fn get_computed_style(&self, id: u32) -> Option<&crate::types::ComputedStyle> {
        self.find_webcore(id).map(|node| node.style.as_ref())
    }

    /// `font-size` on the root element — what `rem` resolves against.
    pub(crate) fn root_font_px(&self) -> f32 {
        let initial = crate::types::ComputedStyle::INITIAL_FONT_SIZE_PX;
        self.root.style.font.font_size.resolve_vp(
            initial,
            initial,
            initial,
            self.viewport_w,
            self.viewport_h,
        )
    }

    /// The origin a POSITIONED box's insets are measured from: the nearest
    /// positioned ancestor, or the initial containing block at the page origin.
    ///
    /// CSS 2.1 §10.1. Two boxes with the same `top: 10px` sit at different page
    /// coordinates when their containing blocks differ, and `getComputedStyle`
    /// has to answer `10px` for both.
    pub(crate) fn containing_origin(&self, id: u32) -> (f32, f32) {
        let mut current = self.parent_node(id);
        while current != 0 {
            let positioned = self
                .get_computed_style(current)
                .map(|s| !matches!(s.box_.position, crate::types::Position::Static))
                .unwrap_or(false);
            if positioned {
                if let Some(rect) = self.get_bounding_client_rect(current) {
                    return (rect.x, rect.y);
                }
            }
            current = self.parent_node(current);
        }
        (0.0, 0.0)
    }
}

// ─── Node and Element traversal ─────────────────────────────────────────────
//
// All derived from `child_nodes` / `parent_node` / `node_type`, which is the
// point: the DOM offers the same tree through several vocabularies, and a
// browser is expected to answer every one of them. `childNodes` counts text
// and comments; `children` counts only elements — a page that walks the wrong
// one silently sees whitespace as a node.

impl Document {
    /// `node.parentElement` — the parent, but only if it IS an element.
    /// `None` at the document, whose parent is not an element.
    pub fn parent_element(&self, id: u32) -> Option<u32> {
        let parent = self.parent_node(id);
        (parent != 0 && self.is_element(parent)).then_some(parent)
    }

    /// `node.firstChild` / `lastChild` — of ANY kind.
    pub fn first_child(&self, id: u32) -> Option<u32> {
        self.child_nodes(id).first().copied()
    }

    pub fn last_child(&self, id: u32) -> Option<u32> {
        self.child_nodes(id).last().copied()
    }

    pub fn has_child_nodes(&self, id: u32) -> bool {
        !self.child_nodes(id).is_empty()
    }

    /// `node.contains(other)` — DOM §4.4. A node CONTAINS ITSELF, which is the
    /// part that surprises: `a.contains(a)` is true.
    pub fn contains(&self, id: u32, other: u32) -> bool {
        if id == 0 || other == 0 {
            return false;
        }
        let mut current = other;
        loop {
            if current == id {
                return true;
            }
            let parent = self.parent_node(current);
            if parent == 0 {
                return false;
            }
            current = parent;
        }
    }

    /// `element.children` — ELEMENT children only, unlike `childNodes`.
    pub fn children(&self, id: u32) -> Vec<u32> {
        self.child_nodes(id)
            .into_iter()
            .filter(|c| self.is_element(*c))
            .collect()
    }

    pub fn first_element_child(&self, id: u32) -> Option<u32> {
        self.children(id).first().copied()
    }

    pub fn last_element_child(&self, id: u32) -> Option<u32> {
        self.children(id).last().copied()
    }

    pub fn child_element_count(&self, id: u32) -> usize {
        self.children(id).len()
    }

    /// `element.nextElementSibling` — skips text and comments, which is the
    /// difference from `nextSibling` and the reason both exist.
    pub fn next_element_sibling(&self, id: u32) -> Option<u32> {
        let parent = self.parent_node(id);
        let siblings = self.children(parent);
        let at = siblings.iter().position(|n| *n == id)?;
        siblings.get(at + 1).copied()
    }

    pub fn previous_element_sibling(&self, id: u32) -> Option<u32> {
        let parent = self.parent_node(id);
        let siblings = self.children(parent);
        let at = siblings.iter().position(|n| *n == id)?;
        if at == 0 {
            None
        } else {
            siblings.get(at - 1).copied()
        }
    }

    // ─── EventTarget / event handler IDL (DOM §2.7, HTML §8.1.7.2) ──────────

    /// `target.addEventListener(type, callback, options)`.
    pub fn add_event_listener(
        &mut self,
        id: u32,
        event_type: &str,
        handler: crate::dom::events::EventHandler,
        options: crate::dom::events::ListenerOptions,
    ) -> u32 {
        self.event_targets
            .add_event_listener_with(id, event_type, handler, options)
    }

    /// `target.removeEventListener(...)`, by the id `add_event_listener` gave.
    pub fn remove_event_listener(&mut self, listener_id: u32) {
        self.event_targets.remove_event_listener(listener_id);
    }

    /// `target.dispatchEvent(event)` — returns false if a handler cancelled it,
    /// which is what the IDL says the boolean means. The event is NOT trusted:
    /// only the user agent creates trusted events (DOM §2.2).
    pub fn dispatch_event(&mut self, event: &mut crate::dom::events::DomEvent) -> bool {
        event.is_trusted = false;
        if !self.svg_trigger_event(event.target, event.event_type.as_str()) {
            self.svg_trigger_event_from_dom_id(event.target, event.event_type.as_str());
        }
        // `dispatch_on_tree` only READS the tree, but `event_targets` is a
        // field of the same struct — so the path is collected first and the
        // dispatch runs against it, keeping the borrows apart.
        // Routed through `dispatch_dom_event` so this path and the engine's own
        // get the SAME algorithm — shadow-aware propagation, retargeting, the
        // dispatch flag and the `once` sweep. A second path walker here is how
        // shadow dispatch came to work in one of them and not the other.
        self.dispatch_dom_event(event);
        !event.default_prevented()
    }

    /// `el.onclick = handler` and friends. `None` if `handler_name` is not an
    /// event handler attribute a browser has.
    pub fn set_event_handler(
        &mut self,
        id: u32,
        handler_name: &str,
        handler: crate::dom::events::EventHandler,
    ) -> Option<u32> {
        self.event_targets
            .set_event_handler(id, handler_name, handler)
    }

    /// `el.onclick = null`.
    pub fn remove_event_handler(&mut self, id: u32, handler_name: &str) -> bool {
        self.event_targets.remove_event_handler(id, handler_name)
    }

    /// `el.onclick !== null`.
    pub fn has_event_handler(&self, id: u32, handler_name: &str) -> bool {
        self.event_targets.has_event_handler(id, handler_name)
    }

    /// The handler attributes currently set on an element.
    pub fn event_handler_names(&self, id: u32) -> Vec<String> {
        self.event_targets.event_handler_names(id)
    }

    // ─── Shadow DOM (DOM §4.8, HTML §4.13) ──────────────────────────────────

    /// `element.attachShadow({ mode })` — attach a shadow root and return the
    /// HOST's id.
    ///
    /// A `ShadowRoot` is a node in the spec, and this tree has no node for it
    /// (the same shape as the missing Document node), so the host is what comes
    /// back and the shadow tree is reached through `shadow_children`. Returns
    /// `None` if the element already has one — `attachShadow` throws
    /// `NotSupportedError` there rather than replacing it.
    pub fn attach_shadow(&mut self, id: u32, mode: crate::types::ShadowMode) -> Option<u32> {
        if id == 0 {
            return None;
        }
        if self.has_shadow_root(id) {
            return None;
        }
        let node = self.find_webcore_for_layout_mut(id)?;
        node.attach_shadow(mode, "");
        self.wire_shadow_tree(id);
        // Returns the SHADOW ROOT, as the IDL says — not the host.
        self.find_webcore(id)?.shadow_root.as_ref().map(|sr| sr.node_id)
    }

    /// Give `host`'s shadow root and tree arena nodes
    /// (`arena_wiring::wire_shadow_root`), after `attachShadow` or
    /// `shadowRoot.innerHTML` built them as render boxes.
    fn wire_shadow_tree(&mut self, host: u32) {
        let Some(mut sr) = self.find_webcore_mut(host).and_then(|node| node.shadow_root.take()) else { return };
        crate::html::arena_wiring::wire_shadow_root_of(&mut self.arena, host, &mut sr);
        if let Some(node) = self.find_webcore_mut(host) {
            node.shadow_root = Some(sr);
        }
    }

    /// Resolve a shadow root id to the element that hosts it.
    fn host_of_shadow_root(&self, shadow_id: u32) -> Option<u32> {
        if let Some(host) = self.arena.host_of_shadow_root(NodeId(shadow_id)) {
            return Some(host.0);
        }
        if !crate::dom::arena::is_shadow_node_id(shadow_id) {
            return None;
        }
        fn walk(n: &WebCore, sid: u32) -> Option<u32> {
            if let Some(sr) = &n.shadow_root {
                if sr.node_id == sid {
                    return Some(n.node_id);
                }
                for c in &sr.children {
                    if let Some(f) = walk(c, sid) {
                        return Some(f);
                    }
                }
            }
            n.children.iter().find_map(|c| walk(c, sid))
        }
        walk(&self.root, shadow_id)
    }

    /// Borrow a shadow root by its own id.
    fn shadow_root_by_id(&self, shadow_id: u32) -> Option<&crate::types::ShadowRoot> {
        let host = self.host_of_shadow_root(shadow_id)?;
        self.find_webcore(host)?.shadow_root.as_deref()
    }

    fn shadow_root_by_id_mut(&mut self, shadow_id: u32) -> Option<&mut crate::types::ShadowRoot> {
        let host = self.host_of_shadow_root(shadow_id)?;
        self.find_webcore_mut(host)?.shadow_root.as_deref_mut()
    }

    /// `shadowRoot.host`.
    pub fn shadow_root_host(&self, shadow_id: u32) -> Option<u32> {
        if let Some(instance) = self.svg_use_event_handle(shadow_id) {
            return instance.corresponding.is_none().then_some(instance.scope_host);
        }
        self.host_of_shadow_root(shadow_id)
    }

    /// `shadowRoot.mode`.
    pub fn shadow_root_mode(&self, shadow_id: u32) -> Option<crate::types::ShadowMode> {
        if let Some(instance) = self.svg_use_event_handle(shadow_id) {
            return instance.corresponding.is_none().then_some(crate::types::ShadowMode::Closed);
        }
        self.shadow_root_by_id(shadow_id).map(|sr| sr.mode)
    }

    /// `shadowRoot.delegatesFocus`.
    pub fn shadow_delegates_focus(&self, shadow_id: u32) -> bool {
        self.shadow_root_by_id(shadow_id)
            .map(|sr| sr.delegates_focus)
            .unwrap_or(false)
    }
    pub fn set_shadow_delegates_focus(&mut self, shadow_id: u32, v: bool) {
        if let Some(sr) = self.shadow_root_by_id_mut(shadow_id) {
            sr.delegates_focus = v;
        }
    }

    /// `shadowRoot.slotAssignment`.
    pub fn shadow_slot_assignment(&self, shadow_id: u32) -> crate::types::SlotAssignment {
        self.shadow_root_by_id(shadow_id)
            .map(|sr| sr.slot_assignment)
            .unwrap_or_default()
    }
    pub fn set_shadow_slot_assignment(&mut self, shadow_id: u32, v: crate::types::SlotAssignment) {
        if let Some(sr) = self.shadow_root_by_id_mut(shadow_id) {
            sr.slot_assignment = v;
        }
    }

    /// `shadowRoot.clonable`.
    pub fn shadow_clonable(&self, shadow_id: u32) -> bool {
        self.shadow_root_by_id(shadow_id)
            .map(|sr| sr.clonable)
            .unwrap_or(false)
    }
    pub fn set_shadow_clonable(&mut self, shadow_id: u32, v: bool) {
        if let Some(sr) = self.shadow_root_by_id_mut(shadow_id) {
            sr.clonable = v;
        }
    }

    /// `shadowRoot.serializable`.
    pub fn shadow_serializable(&self, shadow_id: u32) -> bool {
        self.shadow_root_by_id(shadow_id)
            .map(|sr| sr.serializable)
            .unwrap_or(false)
    }
    pub fn set_shadow_serializable(&mut self, shadow_id: u32, v: bool) {
        if let Some(sr) = self.shadow_root_by_id_mut(shadow_id) {
            sr.serializable = v;
        }
    }

    /// `shadowRoot.adoptedStyleSheets` — the constructed sheets (ids from
    /// `create_constructed_sheet`) applied to the tree.
    pub fn shadow_adopted_stylesheets(&self, shadow_id: u32) -> Vec<u32> {
        self.shadow_root_by_id(shadow_id)
            .map(|sr| sr.adopted_stylesheets.clone())
            .unwrap_or_default()
    }

    /// Replace `adoptedStyleSheets` (CSSOM §6.1: the setter replaces the
    /// whole list). The root's scoped sheet is rebuilt from its own sheets
    /// plus the new list, so sheets no longer adopted stop applying (it
    /// used to append the new text to the old scoped sheet, keeping both).
    pub fn set_shadow_adopted_stylesheets(&mut self, shadow_id: u32, sheets: Vec<u32>) {
        let Some(host) = self.host_of_shadow_root(shadow_id) else { return };
        let Some(sr) = self.find_webcore_mut(host).and_then(|node| node.shadow_root.as_deref_mut()) else { return };
        sr.adopted_stylesheets = sheets;
        sr.stylesheet = crate::css::ua_stylesheet();
        sr.stylesheet.tree_scope = host;
        self.refresh_shadow_linked_stylesheets();
        self.style_dirty = true;
    }

    /// `shadowRoot.activeElement`, retargeted through any inner shadow roots.
    pub fn shadow_active_element(&self, shadow_id: u32) -> Option<u32> {
        self.active_element_in_tree(shadow_id)
    }

    pub(crate) fn active_element_in_tree(&self, scope: u32) -> Option<u32> {
        let mut target = self.active_element()?;
        if !self.is_connected(target) {
            return None;
        }
        loop {
            let mut root = target;
            loop {
                let parent = self.parent_node(root);
                if parent == 0 {
                    break;
                }
                root = parent;
            }
            if root == scope {
                return Some(target);
            }
            target = self.shadow_root_host(root)?;
        }
    }

    /// The shadow root attached to `host`, OPEN OR CLOSED: what the
    /// `ShadowRoot` returned by `attachShadow()` refers to. Script that kept
    /// that object reaches a closed root through it (`root.appendChild`,
    /// `root.querySelector`); only `element.shadowRoot` hides a closed one
    /// (`shadow_root_of`).
    pub fn attached_shadow_root(&self, host: u32) -> Option<u32> {
        self.find_webcore(host)?.shadow_root.as_ref().map(|sr| sr.node_id)
    }

    /// `element.shadowRoot` — present only for an OPEN root. A closed root is
    /// invisible from outside, which is the whole point of closed mode.
    pub fn shadow_root_of(&self, id: u32) -> Option<u32> {
        let node = self.find_webcore(id)?;
        let sr = node.shadow_root.as_ref()?;
        match sr.mode {
            crate::types::ShadowMode::Open => Some(sr.node_id),
            crate::types::ShadowMode::Closed => None,
        }
    }

    /// Does this element have a shadow root, open or closed?
    pub fn has_shadow_root(&self, id: u32) -> bool {
        self.find_webcore(id)
            .map(|n| n.shadow_root.is_some())
            .unwrap_or(false)
    }

    /// `shadowRoot.host` — the element a shadow tree is attached to.
    pub fn shadow_host(&self, node_id: u32) -> Option<u32> {
        fn walk(n: &WebCore, target: u32) -> Option<u32> {
            if let Some(sr) = &n.shadow_root {
                for c in &sr.children {
                    if contains(c, target) {
                        return Some(n.node_id);
                    }
                }
            }
            for c in &n.children {
                if let Some(h) = walk(c, target) {
                    return Some(h);
                }
            }
            if let Some(sr) = &n.shadow_root {
                for c in &sr.children {
                    if let Some(h) = walk(c, target) {
                        return Some(h);
                    }
                }
            }
            None
        }
        fn contains(n: &WebCore, target: u32) -> bool {
            if n.node_id == target {
                return true;
            }
            if let Some(sr) = &n.shadow_root {
                if sr.children.iter().any(|c| contains(c, target)) {
                    return true;
                }
            }
            n.children.iter().any(|c| contains(c, target))
        }
        walk(&self.root, node_id)
    }

    /// `shadowRoot.children` — the top-level nodes of an element's shadow tree.
    pub fn shadow_children(&self, id: u32) -> Vec<u32> {
        self.find_webcore(id)
            .and_then(|n| n.shadow_root.as_ref())
            .map(|sr| {
                sr.children
                    .iter()
                    .filter(|c| c.is_element())
                    .map(|c| c.node_id)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// `shadowRoot.querySelector(sel)` — scoped to the shadow tree.
    ///
    /// `document.querySelector` deliberately does NOT reach in here; this is
    /// the way in, and without it a shadow tree was unreachable through any
    /// API at all.
    pub fn shadow_query_selector(&self, host: u32, selector: &str) -> Option<u32> {
        self.shadow_query_selector_all(host, selector)
            .first()
            .copied()
    }

    /// `shadowRoot.querySelectorAll(sel)`.
    pub fn shadow_query_selector_all(&self, host: u32, selector: &str) -> Vec<u32> {
        let Some(node) = self.find_webcore(host) else {
            return Vec::new();
        };
        let Some(sr) = node.shadow_root.as_ref() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for child in &sr.children {
            out.extend(crate::dom::query::matching_ids_from(child, selector, false));
        }
        out
    }

    /// `shadowRoot.innerHTML = html` — replace a shadow tree's contents.
    pub fn set_shadow_inner_html(&mut self, host: u32, html: &str) -> bool {
        if let Some(old_root) = self.attached_shadow_root(host) {
            self.capture_target_disconnected(old_root);
        }
        let template_contents = match self.find_webcore_for_layout_mut(host) {
            Some(node) => node.set_shadow_content(html),
            None => None,
        };
        let replaced = template_contents.is_some();
        // The new tree needs the document cascade (`::part()` rules,
        // inheritance from the host), as `innerHTML` does.
        if let Some(template_contents) = template_contents {
            self.wire_shadow_tree(host);
            if !template_contents.is_empty() {
                let templates = self.find_webcore(host)
                    .and_then(|node| node.shadow_root.as_deref())
                    .map(|sr| crate::dom::template::templates_in_tree_order(&sr.children))
                    .unwrap_or_default();
                self.import_template_contents(templates, template_contents);
            }
            self.style_dirty = true;
            self.load_shadow_style_imports(host, html);
            // Reattach the adopted sheets after the parsed fragment's own
            // sheets. Rebuild implicit scopes with each style's actual owner.
            if self.find_webcore(host).and_then(|node| node.shadow_root.as_deref())
                .is_some_and(|sr| !sr.adopted_stylesheets.is_empty() || sr.stylesheet.has_implicit_scopes())
            {
                self.resync_shadow_style_sources(host);
            }
        }
        replaced
    }

    /// A shadow tree's top-level `<style>` sheets that open with `@import`
    /// (WPT css-shadow `shadow-at-import`): record every `<style>` as an
    /// inline source of the shadow root, so the shadow-sheet rebuild
    /// (`refresh_shadow_linked_stylesheets`) loads the imports in place. The
    /// rebuild reads only local (`file:`) imports, which
    /// `shadow_inline_sheet_with_imports` documents. Without an `@import`,
    /// nothing changes.
    fn load_shadow_style_imports(&mut self, host: u32, html: &str) {
        if !self.base_url.starts_with("file:") { return; }
        // The `<style>` texts of the markup, in order: the fragment parser
        // moves their rules into the shadow sheet, so the elements it leaves
        // in the tree do not carry them.
        let lower = html.to_ascii_lowercase();
        let mut sources = Vec::new();
        let mut from = 0;
        while let Some(open) = lower[from..].find("<style").map(|at| from + at) {
            let Some(body) = lower[open..].find('>').map(|at| open + at + 1) else { break };
            let Some(close) = lower[body..].find("</style").map(|at| body + at) else { break };
            let tag = &html[open..body];
            let media = tag.split_once("media=").map(|(_, rest)| {
                let rest = rest.trim_start();
                match rest.chars().next() {
                    Some(quote @ ('"' | '\'')) => rest[1..].split(quote).next().unwrap_or("").to_string(),
                    _ => rest.split(|ch: char| ch.is_whitespace() || ch == '>').next().unwrap_or("").to_string(),
                }
            }).unwrap_or_default();
            sources.push(crate::types::DocumentStylesheet::Inline { css: html[body..close].into(), media });
            from = close;
        }
        if !lower.contains("@import") || sources.is_empty() { return; }
        let Some(node) = self.find_webcore_for_layout_mut(host) else { return; };
        let Some(sr) = node.shadow_root.as_mut() else { return; };
        if !sr.document_stylesheets.is_empty() { return; }
        sr.document_stylesheets = sources;
        self.refresh_shadow_linked_stylesheets();
    }

    // ─── HTMLSlotElement (HTML §4.13.4) ─────────────────────────────────────

    /// `slot.assignedNodes()` — the light-DOM nodes projected into this slot.
    ///
    /// Empty when nothing matches, which is when the slot's own children render
    /// as FALLBACK instead. `flatten` is not modelled separately: nested slots
    /// are projected during `resolve_slots`, so the answer is already flat.
    pub fn assigned_nodes(&self, slot_id: u32) -> Vec<u32> {
        let Some(host) = self.shadow_host(slot_id) else {
            return Vec::new();
        };
        let Some(slot) = self.find_webcore(slot_id) else {
            return Vec::new();
        };
        if slot.tag != "slot" {
            return Vec::new();
        }
        let name = slot.attributes.get("name").cloned().unwrap_or_default();
        let Some(host_node) = self.find_webcore(host) else {
            return Vec::new();
        };
        // Manual assignment (DOM §4.2.2.4 "find slottables"): the slot's
        // `assign()` list, in that order, keeping the host's children.
        if let Some(manual) = host_node.shadow_root.as_deref().and_then(|sr| sr.manual_assignments()) {
            let list = manual.iter().find(|(id, _)| *id == slot_id).map(|(_, nodes)| nodes.as_slice()).unwrap_or(&[]);
            return list
                .iter()
                .copied()
                .filter(|id| host_node.children.iter().any(|c| c.node_id == *id && crate::types::slots::slottable_name(c).is_some()))
                .collect();
        }
        host_node
            .children
            .iter()
            .filter(|c| {
                let assigned = c.attributes.get("slot").cloned().unwrap_or_default();
                if name.is_empty() {
                    assigned.is_empty()
                        && (c.is_element() || (c.is_text_node() && !c.text.trim().is_empty()))
                } else {
                    assigned == name
                }
            })
            .map(|c| c.node_id)
            .collect()
    }

    /// `slot.assignedElements()` — `assignedNodes` without the text nodes.
    pub fn assigned_elements(&self, slot_id: u32) -> Vec<u32> {
        self.assigned_nodes(slot_id)
            .into_iter()
            .filter(|id| {
                self.find_webcore(*id)
                    .map(|n| n.is_element())
                    .unwrap_or(false)
            })
            .collect()
    }

    /// `element.assignedSlot` — the slot a light-DOM child is projected into,
    /// or `None` when it is not slotted.
    pub fn assigned_slot(&self, id: u32) -> Option<u32> {
        let parent = self.parent_node(id);
        if parent == 0 || !self.has_shadow_root(parent) {
            return None;
        }
        let want = self
            .find_webcore(id)?
            .attributes
            .get("slot")
            .cloned()
            .unwrap_or_default();
        fn find_slot(nodes: &[WebCore], want: &str) -> Option<u32> {
            for n in nodes {
                if n.tag == "slot" {
                    let name = n.attributes.get("name").map(|s| s.as_str()).unwrap_or("");
                    if name == want {
                        return Some(n.node_id);
                    }
                }
                if let Some(f) = find_slot(&n.children, want) {
                    return Some(f);
                }
            }
            None
        }
        let host = self.find_webcore(parent)?;
        let shadow = host.shadow_root.as_deref()?;
        if shadow.manual_assignments().is_some() {
            let child = host.children.iter().find(|c| c.node_id == id)?;
            return crate::types::slots::assigned_slot(shadow, child).map(|slot| slot.node_id);
        }
        find_slot(&shadow.children, &want)
    }

    /// `slot.assign(...nodes)` (HTML §4.12.4): the slot's manually assigned
    /// nodes become `nodes` (duplicates dropped, first kept), each removed
    /// from any other slot's list in the same tree first. Only a slot in a
    /// shadow tree takes them; what is projected is filtered at slot
    /// assignment, so a node that is not (or no longer) a child of the host
    /// stays listed but unslotted, and a later move under the host slots it.
    pub fn slot_assign(&mut self, slot_id: u32, nodes: &[u32]) {
        let Some(host) = self.shadow_host(slot_id) else { return };
        if !self.find_webcore(slot_id).is_some_and(|slot| slot.tag == "slot") {
            return;
        }
        let mut list: Vec<u32> = Vec::new();
        for &node in nodes {
            if !list.contains(&node) {
                list.push(node);
            }
        }
        let Some(sr) = self.find_webcore_mut(host).and_then(|node| node.shadow_root.as_deref_mut()) else { return };
        for (_, assigned) in sr.manual_slots.iter_mut() {
            assigned.retain(|node| !list.contains(node));
        }
        sr.manual_slots.retain(|(slot, assigned)| *slot != slot_id && !assigned.is_empty());
        if !list.is_empty() {
            sr.manual_slots.push((slot_id, list));
        }
        self.arena.note_slot_assignment_change(crate::dom::arena::NodeId(host));
        self.flush_slot_assignments();
        self.style_dirty = true;
        if let Some(node) = self.find_webcore_mut(host) {
            node.has_dirty_descendant = true;
            node.has_dirty_layout_descendant = true;
            node.layout.layout_dirty = true;
            node.layout.intrinsic_dirty = true;
        }
    }

    /// Every `<slot>` in an element's shadow tree, in tree order.
    pub fn shadow_slots(&self, host: u32) -> Vec<u32> {
        let Some(node) = self.find_webcore(host) else {
            return Vec::new();
        };
        let Some(sr) = node.shadow_root.as_ref() else {
            return Vec::new();
        };
        fn collect(nodes: &[WebCore], out: &mut Vec<u32>) {
            for n in nodes {
                if n.tag == "slot" {
                    out.push(n.node_id);
                }
                collect(&n.children, out);
            }
        }
        let mut out = Vec::new();
        collect(&sr.children, &mut out);
        out
    }

    /// Fire `slotchange` on every slot of a host whose assignment changed.
    ///
    /// The event does not bubble past the shadow root in the spec's sense, but
    /// it IS a real event a component listens for to react to its light DOM
    /// changing — and nothing fired it before.
    pub fn fire_slot_change(&mut self, host: u32) {
        for slot in self.shadow_slots(host) {
            let mut e = crate::dom::events::DomEvent::new("slotchange", slot);
            self.dispatch_dom_event(&mut e);
        }
    }

    /// `element.matches(selectors)`.
    ///
    /// Answered against the whole document, because a selector can name
    /// ancestors and siblings: `matches("div p")` is a question about where the
    /// element SITS, not about the element alone. It used to run the
    /// simple-selector matcher, which returned false for any selector with a
    /// combinator — and `closest()`, which is built on this, inherited that.
    pub fn matches(&self, id: u32, selectors: &str) -> bool {
        if id == 0 {
            return false;
        }
        // `:dir()` is DOM state: a `dir=auto` slot's assigned nodes count
        // now, not at the next style flush.
        let _slots = selectors.to_ascii_lowercase().contains(":dir(").then(|| self.current_slot_directions());
        if self.query_selector_all(selectors).contains(&id) {
            return true;
        }
        if let Some(matched) = self.matches_in_shadow_tree(id, selectors) {
            return matched;
        }
        self.find_webcore(id).is_some()
            && crate::dom::query::matching_ids_from_with_view_transition(
                &self.root, selectors, &self.active_view_transition_selector_state()).contains(&id)
    }

    /// `element.closest(selectors)` — the nearest ancestor-or-self that
    /// matches. Starts at the element ITSELF, per DOM §4.9.
    pub fn closest(&self, id: u32, selectors: &str) -> Option<u32> {
        // The match set is resolved ONCE and then walked up, rather than
        // re-querying the document at every ancestor — `matches` is a whole-tree
        // query now, so the naive loop was O(depth × tree).
        let hits: std::collections::HashSet<u32> =
            self.query_selector_all(selectors).into_iter().collect();
        let mut current = id;
        while current != 0 {
            if hits.contains(&current) {
                return Some(current);
            }
            current = self.parent_node(current);
        }
        if self.find_webcore(id).is_some() {
            let hits: std::collections::HashSet<u32> =
                crate::dom::query::matching_ids_from_with_view_transition(
                    &self.root, selectors, &self.active_view_transition_selector_state())
                    .into_iter()
                    .collect();
            let mut path = Vec::new();
            fn collect_path(
                node: &crate::types::WebCore,
                target: u32,
                path: &mut Vec<u32>,
            ) -> bool {
                path.push(node.node_id);
                if node.node_id == target {
                    return true;
                }
                for child in &node.children {
                    if collect_path(child, target, path) {
                        return true;
                    }
                }
                path.pop();
                false
            }
            if collect_path(&self.root, id, &mut path) {
                return path
                    .into_iter()
                    .rev()
                    .find(|node_id| hits.contains(node_id));
            }
        }
        None
    }

    /// `getElementsByClassName(names)` — every element carrying ALL the named
    /// classes, in tree order. Space-separated, and an empty list matches
    /// nothing.
    pub fn get_elements_by_class_name(&self, names: &str) -> Vec<u32> {
        self.get_elements_by_class_name_in(self.document_node(), names, false, self.cssom_quirks_mode())
    }

    pub(crate) fn get_elements_by_class_name_in(&self, root: u32, names: &str,
        include_root: bool, quirks: bool) -> Vec<u32> {
        let wanted: Vec<&str> = names.split_ascii_whitespace().collect();
        if wanted.is_empty() {
            return Vec::new();
        }
        self.get_elements_by_tag_name_in(root, "*", include_root, false).into_iter()
            .filter(|&id| self.get_attribute(id, "class").is_some_and(|classes| {
                wanted.iter().all(|wanted| classes.split_ascii_whitespace().any(|class| {
                    if quirks { wanted.eq_ignore_ascii_case(class) } else { *wanted == class }
                }))
            }))
            .collect()
    }

    /// `element.hasAttributes()`.
    pub fn has_attributes(&self, id: u32) -> bool {
        !self.get_attribute_names(id).is_empty()
    }

    /// `element.toggleAttribute(name)` — adds when absent, removes when
    /// present, and answers whether it is present afterwards.
    pub fn toggle_attribute(&mut self, id: u32, name: &str) -> bool {
        if self.has_attribute(id, name) {
            self.remove_attribute(id, name);
            false
        } else {
            self.set_attribute(id, name, "");
            true
        }
    }

    /// `element.className` — the `class` attribute as written.
    pub fn class_name(&self, id: u32) -> String {
        self.get_attribute(id, "class").unwrap_or_default()
    }

    pub fn set_class_name(&mut self, id: u32, value: &str) {
        self.set_attribute(id, "class", value);
    }

    /// `element.id`.
    pub fn id(&self, id: u32) -> String {
        self.get_attribute(id, "id").unwrap_or_default()
    }

    pub fn set_id(&mut self, id: u32, value: &str) {
        self.set_attribute(id, "id", value);
    }

    /// `element.remove()` — ChildNode §4.2.9. Detaches the node from wherever
    /// it is, without the caller naming the parent.
    pub fn remove(&mut self, id: u32) {
        self.remove_child(id);
    }

    /// `document.documentElement` — the root element, `<html>`.
    pub fn document_element(&self) -> Option<u32> {
        Some(self.root.node_id).filter(|id| *id != 0)
    }

    /// `document.head`.
    pub fn head(&self) -> Option<u32> {
        self.query_selector("head")
    }

    /// `document.activeElement` — what has focus.
    pub fn active_element(&self) -> Option<u32> {
        (self.focused_box != 0).then_some(self.focused_box)
    }

    pub fn design_mode(&self) -> &'static str {
        if self.editor.design_mode { "on" } else { "off" }
    }

    /// HTML designMode enables document editing and resets its active range.
    pub fn set_design_mode(&mut self, value: &str) {
        if value.eq_ignore_ascii_case("off") {
            self.editor.design_mode = false;
        } else if !self.editor.design_mode && value.eq_ignore_ascii_case("on") {
            self.editor.design_mode = true;
            self.selection_collapse(self.document_node(), 0);
            if let Some(root) = self.document_element() {
                self.set_focus_target(root, self.keyboard_focus);
            }
        }
    }

    /// HTML editability follows DOM parents and stops at a shadow root.
    pub(crate) fn is_content_editable(&self, id: u32) -> bool {
        self.editing_host(id).is_some()
    }

    /// The effective editing host and whether its commands take only text.
    fn editing_host(&self, mut id: u32) -> Option<(u32, bool)> {
        while id != 0 {
            if id == self.document_node() {
                return self.document_element().filter(|_| self.editor.design_mode).map(|root| (root, false));
            }
            if let Some(node) = self.find_webcore(id)
                && node.namespaces.namespace() == &crate::types::Namespace::Html
                && let Some(editable) = crate::html::forms::content_editable_override(&node.attributes)
            {
                let plain = !self.editor.design_mode && node.attributes.get("contenteditable")
                    .is_some_and(|value| value.eq_ignore_ascii_case("plaintext-only"));
                return editable.then_some((id, plain));
            }
            id = self.parent_node(id);
        }
        None
    }

    /// Execute an HTML editing command against the document's active range.
    /// The inserted roots are returned for the caller's resource loading path.
    pub(crate) fn execute_editing_command(
        &mut self, command: &str, markup: &str,
    ) -> Result<Option<Vec<u32>>, &'static str> {
        if self.kind != crate::types::DocumentKind::Html {
            return Err("InvalidStateError");
        }
        if command.eq_ignore_ascii_case("selectAll") {
            if let Some(focused) = self.active_element().filter(|&id| self.selection_start(id).is_some()) {
                self.select(focused);
            } else {
                let host = self.active_element().and_then(|id| self.editing_host(id))
                    .or_else(|| self.selection_focus().and_then(|(id, _)| self.editing_host(id)));
                if let Some(target) = host.map(|(id, _)| id).or_else(|| self.body()).or_else(|| self.document_element()) {
                    self.selection_select_all_children(target);
                } else {
                    self.selection_remove_all_ranges();
                }
            }
            return Ok(Some(Vec::new()));
        }
        if command.eq_ignore_ascii_case("indent") {
            return Ok(self.indent_editing_blocks().then(Vec::new));
        }
        if command.eq_ignore_ascii_case("bold") {
            return Ok(self.toggle_editing_bold().then(Vec::new));
        }
        if !command.eq_ignore_ascii_case("insertHTML") {
            return Ok(None);
        }
        let Some(mut range) = self.selection_get_range_at(0) else { return Ok(None) };
        let Some(mut start) = self.range_start_container(range) else { return Ok(None) };
        let Some(mut end) = self.range_end_container(range) else { return Ok(None) };
        if start == self.document_node() && start == end && self.range_collapsed(range)
            && self.editor.design_mode
        {
            let Some(body) = self.body() else { return Ok(None) };
            self.selection_collapse(body, 0);
            let Some(body_range) = self.selection_get_range_at(0) else { return Ok(None) };
            range = body_range;
            start = body;
            end = body;
        }
        let Some((host, plain)) = self.editing_host(start) else { return Ok(None) };
        if start != end && self.editing_host(end).map(|(id, _)| id) != Some(host) {
            return Ok(None);
        }

        self.selection_delete_from_document();
        let Some(container) = self.range_start_container(range) else { return Ok(Some(Vec::new())) };
        if self.editing_host(container).map(|(id, _)| id) != Some(host) {
            return Ok(Some(Vec::new()));
        }
        let context = if self.node_type(container) == 1 { container } else { self.parent_node(container) };
        let fragment = self.contextual_html_fragment(context, markup);
        if plain {
            let mut text = String::new();
            let mut block_break = false;
            if let Some(fragment) = self.find_webcore(fragment) {
                for child in &fragment.children {
                    inner_text_into(child, &mut text, &mut block_break);
                }
            }
            self.set_inner_text(fragment, &text);
        }
        let inserted = self.child_nodes(fragment);
        if inserted.is_empty() {
            self.release_inserted_html_fragment(fragment);
            return Ok(Some(inserted));
        }
        if !self.insert_node(range, fragment) || !self.child_nodes(fragment).is_empty() {
            return Ok(None);
        }
        self.release_inserted_html_fragment(fragment);
        if let Some(&last) = inserted.last() {
            let parent = self.parent_node(last);
            if let Some(index) = self.child_nodes(parent).iter().position(|&child| child == last) {
                self.selection_collapse(parent, index + 1);
            }
        }
        Ok(Some(inserted))
    }

    /// Toggle bold on the text in an active rich editing selection.
    fn toggle_editing_bold(&mut self) -> bool {
        let Some(range) = self.pulled_selection_range() else { return false };
        let Some((host, false)) = self.editing_host(range.start_container) else { return false };
        if self.editing_host(range.end_container) != Some((host, false)) {
            return false;
        }
        let is_bold = |document: &Self, element| document.get_computed_style(element)
            .is_some_and(|style| style.font.font_weight.is_bold());
        let parts: Vec<_> = self.range_text_parts(&range).into_iter()
            .filter(|(node, _)| self.editing_host(*node) == Some((host, false)))
            .map(|(node, offsets)| (node, offsets, is_bold(self, self.parent_node(node))))
            .collect();
        if parts.is_empty() {
            return false;
        }
        let make_bold = parts.iter().any(|(_, _, bold)| !bold);
        let backward = self.selection_anchor() == Some((range.end_container, range.end_offset));
        let mut first = None;
        let mut last = None;
        for (node, offsets, was_bold) in parts {
            let (selected, start, end) = if was_bold == make_bold {
                (node, offsets.start, offsets.end)
            } else {
                if offsets.end < self.character_data_length(node) {
                    self.split_text(node, offsets.end);
                }
                let selected = if offsets.start == 0 { node }
                    else if let Some(tail) = self.split_text(node, offsets.start) { tail }
                    else { return false };
                let parent = self.parent_node(selected);
                let grandparent = self.parent_node(parent);
                let unwrap = !make_bold && parent != host && grandparent != 0
                    && matches!(self.tag_name(parent), Some("b" | "strong"))
                    && self.get_attribute_names(parent).is_empty()
                    && self.child_nodes(parent).as_slice() == [selected]
                    && !is_bold(self, grandparent);
                if unwrap {
                    self.insert_before(grandparent, selected, parent);
                    self.remove_child(parent);
                } else {
                    let wrapper = self.create_element(if make_bold { "b" } else { "span" });
                    if !make_bold {
                        self.set_attribute(wrapper, "style", "font-weight: normal");
                    }
                    self.insert_before(parent, wrapper, selected);
                    self.append_child(wrapper, selected);
                }
                (selected, 0, offsets.end - offsets.start)
            };
            first.get_or_insert((selected, start));
            last = Some((selected, end));
        }

        let (Some(start), Some(end)) = (first, last) else { return false };
        let (anchor, focus) = if backward { (end, start) } else { (start, end) };
        self.selection_set_base_and_extent(anchor.0, anchor.1, focus.0, focus.1)
    }

    /// Find the block beside an editing boundary, or containing its text.
    fn editing_block_at_boundary(
        &self, host: u32, container: u32, offset: usize, preceding: bool,
    ) -> Option<u32> {
        let children = self.child_nodes(container);
        let previous = offset.checked_sub(1).and_then(|index| children.get(index));
        let following = children.get(offset);
        let neighbor = if preceding { previous.or(following) } else { following.or(previous) };
        let mut node = neighbor.copied().unwrap_or(container);
        while node != host && node != 0 {
            let parent = self.parent_node(node);
            if parent == host || self.find_webcore(node).is_some_and(|node| node.style.is_block_level()) {
                return Some(node);
            }
            node = parent;
        }
        None
    }

    /// Indent adjacent editable blocks with normal DOM moves and keep their
    /// node identities. Non-editable boundaries and list-specific structure
    /// need a different operation.
    fn indent_editing_blocks(&mut self) -> bool {
        let Some(range) = self.pulled_selection_range() else { return false };
        let Some((host, false)) = self.editing_host(range.start_container) else { return false };
        if self.editing_host(range.end_container) != Some((host, false)) {
            return false;
        }
        let collapsed = range.start_container == range.end_container
            && range.start_offset == range.end_offset;
        let Some(first) = self.editing_block_at_boundary(
            host, range.start_container, range.start_offset, collapsed,
        ) else { return false };
        let last = if collapsed { first } else {
            let Some(last) = self.editing_block_at_boundary(
                host, range.end_container, range.end_offset, true,
            ) else { return false };
            last
        };
        let parent = self.parent_node(first);
        if parent == 0 || self.parent_node(last) != parent
            || !self.tag_name(parent).is_some_and(|tag| !matches!(tag,
                "ol" | "ul" | "menu" | "select" | "optgroup" | "option"
                | "table" | "thead" | "tbody" | "tfoot" | "tr" | "colgroup"))
        {
            return false;
        }
        let children = self.child_nodes(parent);
        let Some(start) = children.iter().position(|&child| child == first) else { return false };
        let Some(end) = children.iter().position(|&child| child == last) else { return false };
        let Some(blocks) = children.get(start..=end) else { return false };
        if blocks.is_empty() || blocks.iter().any(|&block| self.editing_host(block) != Some((host, false))) {
            return false;
        }

        let anchor = self.selection_anchor();
        let focus = self.selection_focus();
        let quote = self.create_element("blockquote");
        self.insert_before(parent, quote, first);
        for &block in blocks {
            self.append_child(quote, block);
        }
        if let (Some((anchor, start)), Some((focus, end))) = (anchor, focus)
            && self.contains(quote, anchor) && self.contains(quote, focus)
        {
            self.selection_set_base_and_extent(anchor, start, focus, end);
        } else if collapsed {
            self.selection_collapse(quote, blocks.len());
        } else {
            self.selection_select_all_children(quote);
        }
        true
    }

    /// `element.blur()`.
    pub fn blur(&mut self, id: u32) {
        if self.focused_box == id {
            self.set_focus_target(0, self.keyboard_focus);
        }
    }
}

// ─── Viewport ───────────────────────────────────────────────────────────────

impl Document {
    /// The viewport this document is laid out against, as `(width, height)`.
    ///
    /// `window.innerWidth` / `window.innerHeight` read THIS — a window's size
    /// and its document's viewport are one measurement, not two.
    pub fn viewport(&self) -> (f32, f32) {
        (self.viewport_w, self.viewport_h)
    }

    /// `window.resizeTo`, or a real window resize.
    ///
    /// Relayouts immediately: every percentage length, every `vw`/`vh` and the
    /// whole flow depend on this width, so a viewport change that has not been
    /// laid out is a document that disagrees with itself.
    pub fn set_viewport(&mut self, width: f32, height: f32) {
        if (width - self.viewport_w).abs() > 0.5 || (height - self.viewport_h).abs() > 0.5 {
            crate::css::cascade::mark_layout_subtree_dirty(&mut self.root);
        }
        let mut engine = crate::layout::LayoutEngine::new();
        engine.viewport_h = height;
        engine.layout(self, width);
    }
}

// ─── Name folding ───────────────────────────────────────────────────────────

impl Document {
    fn fold_attribute_name(&self, id: u32, name: &str) -> String {
        let namespaces = self.arena.try_get(NodeId(id)).map(|node| &node.namespaces)
            .or_else(|| self.find_webcore(id).map(|node| &node.namespaces));
        if namespaces.is_some_and(|metadata| metadata.namespace() != &crate::types::Namespace::Html) {
            name.to_owned()
        } else { self.fold_name(name) }
    }

    /// Fold a tag or attribute name the way THIS document does.
    ///
    /// One function, so the places that take a name — creating an element,
    /// writing an attribute, reading one back, looking up by tag — cannot
    /// disagree about whether this document folds.
    ///
    /// HTML is ASCII-case-insensitive for these names, so `createElement("DIV")`
    /// makes a `div` and `getAttribute("HREF")` finds `href`. XML is
    /// case-sensitive: `<Rect>` and `<rect>` are two different elements, and
    /// folding one into the other would silently merge them.
    pub(crate) fn fold_name(&self, name: &str) -> String {
        match self.kind {
            crate::types::DocumentKind::Html => name.to_ascii_lowercase(),
            crate::types::DocumentKind::Xml => name.to_string(),
        }
    }
}

// ─── WHATWG Node accessors ──────────────────────────────────────────────────
//
// The arena has carried the model for all of these from the start —
// `NodeType`, the attribute map, the parent chain. What it lacked was the IDL
// spelling on top. These are that spelling, and nothing more: no new state, no
// second store to keep in sync.
//
// The numbering is DOM §4.4 `nodeType`, which is also what `vybe_widgets`
// answers — the two engines are only interchangeable if they agree digit for
// digit, so these constants are copied from the spec table rather than
// re-derived.

impl Document {
    /// `node.nodeType` — DOM §4.4. `0` for a node that does not exist, which
    /// is not a spec value: the spec has no way to ask about a missing node.
    pub fn node_type(&self, id: u32) -> u16 {
        // DOCUMENT_NODE. The document is not in the arena — it is a reserved
        // id — so this answers before the liveness check, which would reject it.
        if crate::dom::events::is_document_target(id) {
            return 9;
        }
        // A `ShadowRoot` IS a `DocumentFragment` (DOM §4.8) — but only the
        // ROOT. Every node INSIDE a shadow tree is numbered from the same
        // descending id space, so "is a shadow id" would call a shadow `<p>` a
        // fragment; the question is whether this id names a shadow root.
        if crate::dom::arena::is_shadow_node_id(id) {
            if let Some(instance) = self.svg_use_event_handle(id) {
                return instance.corresponding.map_or(11, |source| self.node_type(source));
            }
            if self.shadow_root_by_id(id).is_some() {
                return 11;
            }
            return match self.find_webcore(id) {
                Some(n) if n.tag == "#text" => 3,
                Some(n) if n.tag == "#comment" => 8,
                Some(_) => 1,
                None => 0,
            };
        }
        if id == 0 || !self.arena.is_alive(NodeId(id)) {
            return 0;
        }
        match self.arena.get(NodeId(id)).node_type {
            crate::dom::arena::NodeType::Element => 1,
            crate::dom::arena::NodeType::Text => 3,
            crate::dom::arena::NodeType::CData => 4,
            crate::dom::arena::NodeType::ProcessingInstruction => 7,
            crate::dom::arena::NodeType::Comment => 8,
            crate::dom::arena::NodeType::Document => 9,
            crate::dom::arena::NodeType::DocumentType => 10,
            crate::dom::arena::NodeType::DocumentFragment => 11,
        }
    }

    /// `node.nodeName` (DOM §4.4). HTML elements in HTML documents use the
    /// ASCII-uppercased qualified name. Other nodes use their stored name.
    pub fn node_name(&self, id: u32) -> String {
        if id == 0 {
            return String::new();
        }
        if let Some(instance) = self.svg_use_event_handle(id) {
            return instance.corresponding.map_or_else(|| "#document-fragment".into(), |source| self.node_name(source));
        }
        let name = |tag: &str, namespaces: &crate::types::NamespaceMetadata, element: bool| {
            if !element {
                return tag.to_owned();
            }
            if self.kind == crate::types::DocumentKind::Html
                && namespaces.namespace() == &crate::types::Namespace::Html
            {
                return tag.to_ascii_uppercase();
            }
            let local = namespaces.local_name(tag);
            if local != tag && let Some((prefix, _)) = tag.split_once(':') {
                format!("{prefix}:{local}")
            } else {
                local.to_owned()
            }
        };
        // A `ShadowRoot` IS a `DocumentFragment` (DOM §4.8), and every node
        // answers a `nodeName` — a fragment's is `#document-fragment`. Shadow
        // nodes are not arena nodes, so the arena guard below answered `""`
        // for the whole shadow tree.
        if !self.arena.is_alive(NodeId(id)) {
            if self.shadow_root_by_id(id).is_some() {
                return "#document-fragment".to_string();
            }
            if let Some(node) = self.find_webcore(id) {
                return name(&node.tag, &node.namespaces, node.is_element());
            }
            return String::new();
        }
        let node = self.arena.get(NodeId(id));
        // **An element's `nodeName` is its HTML-UPPERCASED qualified name**
        // (DOM §4.9): "Let qualifiedName be this's qualified name. If this is
        // in the HTML namespace and its node document is an HTML document,
        // then return qualifiedName in ASCII uppercase. Return qualifiedName."
        //
        // This answered the STORED tag, which HTML folds to lowercase on the
        // way in, so `el.nodeName == "DIV"` — the check a page actually writes
        // — was false for every element. `local_name` is the lowercase half.
        //
        // ⛔ BOTH conditions, not just the document. An `<svg:rect>` inside an
        // HTML page is in the SVG namespace and keeps its case; uppercasing on
        // the document kind alone renamed it to `SVG:RECT`, which the
        // namespace test here caught.
        name(&node.tag, &node.namespaces, matches!(node.node_type, crate::dom::arena::NodeType::Element))
    }

    /// `node.nodeValue` — the data of a text or comment node. `None` for an
    /// element and for the document, per DOM §4.4.
    pub fn node_value(&self, id: u32) -> Option<String> {
        if id == 0 || !self.arena.is_alive(NodeId(id)) {
            return None;
        }
        let node = self.arena.get(NodeId(id));
        // DOM §4.4: `nodeValue` is non-null for text, CDATA, comment and
        // processing-instruction nodes — everything that carries DATA. It is
        // null for an element and for the document.
        match node.node_type {
            crate::dom::arena::NodeType::Text
            | crate::dom::arena::NodeType::CData
            | crate::dom::arena::NodeType::Comment
            | crate::dom::arena::NodeType::ProcessingInstruction => Some(node.text.clone()),
            _ => None,
        }
    }

    /// `node.isConnected` — whether the node's root is the document.
    ///
    /// Walks to the root rather than asking "does it have a parent": a child
    /// of a DETACHED subtree has a parent and is still not connected. A node
    /// sitting in `pending_nodes` was created but never inserted, so it is
    /// disconnected by construction.
    pub fn is_connected(&self, id: u32) -> bool {
        if id == 0 {
            return false;
        }
        if self.svg_use_event_handle(id).is_some() {
            return true;
        }
        // DOM §4.4: connected means the SHADOW-INCLUDING root is the document.
        // A node in a shadow tree is connected exactly when its host is, and
        // it is not an arena node — so the guard below called every one of
        // them detached.
        if !self.arena.is_alive(NodeId(id)) {
            if let Some(host) = self.shadow_host_of(id) {
                return self.is_connected(host);
            }
            return false;
        }
        if self.pending_nodes.contains_key(&id) {
            return false;
        }
        let root = self.root.node_id;
        if id == root {
            return true;
        }
        let mut cur = NodeId(id);
        let mut top = cur;
        while cur.is_some() {
            let parent = self.arena.get(cur).parent;
            if parent.0 == root {
                return true;
            }
            top = cur;
            cur = parent;
        }
        // An arena node moved into a shadow tree (`TreeSlot::Shadow`) has no
        // arena parent there: it is connected when the tree's host is.
        // A detached subtree's root waits in `pending_nodes`; only another
        // parentless top can sit in a shadow tree.
        if let Some(host) = self.arena.host_of_shadow_root(top) {
            return self.is_connected(host.0);
        }
        if !self.pending_nodes.contains_key(&top.0) {
            if let Some(host) = self.shadow_host_of(top.0) {
                return self.is_connected(host);
            }
        }
        false
    }

    /// `element.getAttributeNames()` — in insertion order is NOT guaranteed
    /// here: the arena stores attributes in a `HashMap`, so the order is
    /// arbitrary. WHATWG specifies document order; callers that care must
    /// sort. Named here rather than silently differing.
    pub fn get_attribute_names(&self, id: u32) -> Vec<String> {
        if id == 0 {
            return Vec::new();
        }
        // DOM §4.9: "the qualified names of the attributes in this element's
        // attribute list, in order" — the list order, not a hash order.
        //
        // Through `attribute_entries`, so a SHADOW element answers too: it has
        // no arena entry, and reading the arena directly returned an empty
        // list for every node in a shadow tree.
        self.attribute_entries(id)
            .into_iter()
            .map(|(k, _)| k)
            .collect()
    }

    /// Current `document.getElementsByTagName()` matches in tree order.
    pub fn get_elements_by_tag_name(&self, tag: &str) -> Vec<u32> {
        self.get_elements_by_tag_name_in(self.document_node(), tag, false,
            self.kind == crate::types::DocumentKind::Html)
    }

    /// A detached document is represented by its document element in Replay,
    /// so that element is included when its document is the lookup root.
    pub(crate) fn get_elements_by_tag_name_in(&self, root: u32, tag: &str,
        include_root: bool, html_names: bool) -> Vec<u32> {
        let lower = html_names.then(|| tag.to_ascii_lowercase());
        let matches_name = |stored: &str, ns: &crate::types::NamespaceMetadata| {
            let want = if ns.namespace() == &crate::types::Namespace::Html {
                lower.as_deref().unwrap_or(tag)
            } else {
                tag
            };
            let local = ns.local_name(stored);
            if local != stored && let Some((prefix, _)) = stored.split_once(':') {
                want.split_once(':') == Some((prefix, local))
            } else {
                want == local
            }
        };
        let mut out = Vec::new();
        let mut pending = vec![root];
        while let Some(id) = pending.pop() {
            if (id != root || include_root) && self.is_element(id) {
                let matches = tag == "*" || self.arena.try_get(NodeId(id))
                    .map(|node| matches_name(&node.tag, &node.namespaces))
                    .or_else(|| self.find_webcore(id)
                        .map(|node| matches_name(&node.tag, &node.namespaces)))
                    .unwrap_or(false);
                if matches { out.push(id); }
            }
            pending.extend(self.child_nodes(id).into_iter().rev());
        }
        out
    }

    /// `document.title`.
    ///
    /// Read from the document's own field, NOT by finding a `<title>` element:
    /// the parser lifts the title out of `<head>` as it goes and head content
    /// is not kept as a render box, so looking for the element answered `""`
    /// for every parsed document.
    pub fn title(&self) -> String {
        self.title.clone()
    }

    /// `document.title = …`.
    ///
    /// Writes the field, AND the `<title>` element when the document has one —
    /// a tree built through `createElement` keeps its element, and the two must
    /// not disagree about what the title is.
    pub fn set_title(&mut self, title: &str) {
        self.title = title.to_string();
        if let Some(node) = self.query_selector("title") {
            self.set_text_content(node, title);
        }
    }
}

// ─── Mutate ─────────────────────────────────────────────────────────────────

impl Document {
    /// Create a new element node. Returns its stable node_id.
    /// The node is detached — use `dom_append_child` or `dom_insert_before` to attach it.
    pub fn create_element(&mut self, tag: &str) -> u32 {
        // `createElement("DIV")` makes a `div` in an HTML document — the name
        // is folded here so every later lookup by tag agrees with it.
        // `createElementNS` deliberately does NOT fold; see it below.
        let tag = &self.fold_name(tag);
        let arena_id = self.arena.create_element(tag);
        let mut b = WebCore::new(tag);
        b.node_id = arena_id.0;
        if matches!(self.kind, crate::types::DocumentKind::Xml) {
            b.namespaces = crate::types::NamespaceMetadata::shared(crate::types::Namespace::None);
            self.arena.get_mut(arena_id).namespaces = b.namespaces.clone();
        }
        apply_property(
            std::sync::Arc::make_mut(&mut b.style),
            "display",
            crate::html::default_display(tag),
        );
        self.pending_nodes.insert(arena_id.0, b);
        if matches!(tag.as_str(), "style" | "link") {
            self.dynamic_style_slots.insert(arena_id.0, None);
        }
        self.next_node_id = self.next_node_id.max(arena_id.0 + 1);
        self.upgrade_custom_element(arena_id.0);
        arena_id.0
    }

    /// `document.createTextNode(data)`.
    pub fn create_text_node(&mut self, text: &str) -> u32 {
        let arena_id = self.arena.create_text(text);
        let mut b = WebCore::new("#text");
        b.node_id = arena_id.0;
        b.text = text.to_string();
        self.pending_nodes.insert(arena_id.0, b);
        self.next_node_id = self.next_node_id.max(arena_id.0 + 1);
        arena_id.0
    }

    /// Adopt a Text node from an independent document arena. Detach it using
    /// the source document's DOM hooks, then move its render box to a new
    /// node ID in the destination arena. The source ID is never reused.
    pub(crate) fn adopt_text_node_from(&mut self, source: &mut Document, id: u32) -> Option<u32> {
        let old_id = NodeId(id);
        if !source.arena.is_alive(old_id) || source.node_type(id) != 3 { return None; }
        if !source.pending_nodes.contains_key(&id) {
            source.remove_child(id);
        }
        let mut text = source.pending_nodes.remove(&id)?;
        source.arena.free(old_id);
        let new_id = self.arena.create_text(&text.text).0;
        text.node_id = new_id;
        self.pending_nodes.insert(new_id, text);
        self.next_node_id = self.next_node_id.max(new_id + 1);
        Some(new_id)
    }

    /// Adopt an ordinary light-DOM element from an independent document.
    /// Returns the source and destination arena IDs in subtree order. The
    /// caller can register held wrappers before inserting the detached root.
    pub(crate) fn adopt_element_from(&mut self, source: &mut Document, id: u32) -> Option<Vec<(u32, u32)>> {
        use crate::dom::arena::NodeType;

        let root_id = NodeId(id);
        if source.arena.try_get(root_id)?.node_type != NodeType::Element
            || id == source.root.node_id || source.tree_slot(id) != TreeSlot::Arena
            || source.template_content_root(id).is_some()
            || source.find_webcore(id).is_none()
        {
            return None;
        }
        let mut preorder = Vec::new();
        let mut next = vec![root_id];
        while let Some(old) = next.pop() {
            // These nodes have state in other document-owned trees and
            // registries. A light-tree transfer must leave them intact.
            if source.arena.template_content_of(old).is_some()
                || source.arena.shadow_root_of(old).is_some()
                || source.custom_elements.is_upgraded(old.0)
            {
                return None;
            }
            preorder.push(old);
            let start = next.len();
            next.extend(source.arena.children(old));
            next[start..].reverse();
        }

        if !source.pending_nodes.contains_key(&id) {
            source.remove_child(id);
        }
        let detached = source.pending_nodes.remove(&id)?;

        let mut ids = std::collections::HashMap::with_capacity(preorder.len());
        let mut pairs = Vec::with_capacity(preorder.len());
        for old in preorder.iter().copied() {
            let node = source.arena.get(old);
            let new = self.arena.copy_detached_node(node);
            if let Some(&parent) = ids.get(&node.parent) {
                self.arena.append_child(parent, new);
            }
            ids.insert(old, new);
            pairs.push((old.0, new.0));
        }

        // Layout can create pseudo or anonymous boxes and reparent their
        // light descendants. Reassemble the moved boxes in actual DOM order
        // and let the destination rebuild its derived layout boxes.
        let mut boxes = std::collections::HashMap::with_capacity(pairs.len());
        let mut next = vec![detached];
        while let Some(mut node) = next.pop() {
            next.append(&mut node.children);
            let old = NodeId(node.node_id);
            if ids.contains_key(&old) {
                boxes.insert(old, node);
            }
        }
        for old in preorder.iter().rev().copied() {
            let mut node = boxes.remove(&old).unwrap_or_else(|| {
                let original = source.arena.get(old);
                let mut node = WebCore::new(&original.tag);
                node.attributes = original.attributes.clone();
                node.namespaces = original.namespaces.clone();
                node.text = original.text.clone();
                node
            });
            node.node_id = ids[&old].0;
            node.clear_embedded_svg_reference_filter_proof();
            node.layout = Default::default();
            node.layout.layout_dirty = true;
            node.layout.intrinsic_dirty = true;
            node.children.extend(source.arena.children(old).map(|child| {
                boxes.remove(&child).expect("transferred children rebuilt before parent")
            }));
            node.has_dirty_layout_descendant = !node.children.is_empty();
            boxes.insert(old, node);
            source.node_index.remove(&old.0);
            // Descendants are retired before their parent, keeping this
            // call's recursive arena cleanup one level deep.
            source.arena.free(old);
        }
        let moved = boxes.remove(&root_id).expect("transferred root rebuilt");
        self.next_node_id = self.next_node_id.max(pairs.last().expect("transferred root recorded").1 + 1);
        self.pending_nodes.insert(moved.node_id, moved);
        Some(pairs)
    }

    /// Create a new comment node — `document.createComment()`. Detached, like
    /// its element and text siblings above.
    ///
    /// The render box is `display:none`: a comment is in the tree and in
    /// `childNodes`, and it draws nothing. Without that it would inherit the
    /// default display for an unknown tag and paint its own text onto the page.
    pub fn create_comment(&mut self, text: &str) -> u32 {
        let arena_id = self.arena.create_comment(text);
        let mut b = WebCore::new("#comment");
        b.node_id = arena_id.0;
        b.text = text.to_string();
        apply_property(std::sync::Arc::make_mut(&mut b.style), "display", "none");
        self.pending_nodes.insert(arena_id.0, b);
        self.next_node_id = self.next_node_id.max(arena_id.0 + 1);
        arena_id.0
    }

    /// Append a child node to a parent.
    /// If child is in pending_nodes (just created), it's moved into the tree.
    /// If child is already in the tree, it's detached from its current parent first.
    pub fn append_child(&mut self, parent_id: u32, child_id: u32) {
        if parent_id == 0 || child_id == 0 {
            return;
        }

        // **A fragment inserts its CHILDREN and not itself** (DOM §4.2.1).
        // Appending the fragment node would put a `#document-fragment` box in
        // the tree — something no selector matches and no layout knows — and
        // leave the caller's nodes one level deeper than they asked for.
        if self.is_document_fragment(child_id) {
            for node in self.child_nodes(child_id) {
                self.append_child(parent_id, node);
            }
            return;
        }

        self.unproject_parked_slot(parent_id);
        let custom_nodes = self.custom_subtree_ids(child_id);
        if !custom_nodes.is_empty() && self.is_connected(child_id) {
            self.custom_disconnected(&custom_nodes);
        }

        // Where the node is about to land, for the live-range hook below.
        let insert_index = self.insertion_range_index(parent_id, None);

        // Update arena (`tree_slot`: a shadow tree has only render links)
        let parent_slot = self.tree_slot(parent_id);
        let child_slot = self.tree_slot(child_id);
        self.tree_unlink_arena(child_id, child_slot);
        self.tree_link_arena(parent_id, parent_slot, child_id, None);

        // Update WebCore tree
        let child_box = if let Some(b) = self.pending_nodes.remove(&child_id) {
            b
        } else {
            self.detach_webcore(child_id)
                .unwrap_or_else(|| WebCore::new("#error"))
        };
        if let TreeSlot::Shadow { host, .. } = child_slot {
            self.mark_shadow_host_changed(host);
        }
        if let TreeSlot::Shadow { .. } = parent_slot {
            if let Err(child_box) = self.insert_into_shadow_tree(parent_id, child_box, None) {
                self.pending_nodes.insert(child_id, child_box);
            } else {
                if let Some(index) = insert_index {
                    self.ranges_after_insert(parent_id, index);
                }
                self.sync_dynamic_style_sheets();
                if !custom_nodes.is_empty() && self.is_connected(child_id) {
                    self.custom_connected(&custom_nodes);
                }
            }
            return;
        }

        let indexed_parent_path = self.node_index.get(&parent_id).and_then(|path| {
            let mut node = &self.root;
            for step in path {
                node = node.children.get(*step as usize)?;
            }
            (node.node_id == parent_id).then(|| path.clone())
        });
        let mut appended_index = None;
        if let Some(parent) = self.find_webcore_for_layout_mut(parent_id) {
            // Generated content is not a DOM child. A streamed append belongs
            // before the existing ::after box, including clearfixs.
            let index = parent
                .children
                .iter()
                .position(|node| node.tag == "::after")
                .unwrap_or(parent.children.len());
            appended_index = Some(index);
            parent.children.insert(index, child_box);
            parent.layout.layout_dirty = true;
            parent.layout.intrinsic_dirty = true;
            parent.has_dirty_layout_descendant = true;
        }
        if let (Some(mut path), Some(index)) = (indexed_parent_path, appended_index) {
            path.push(index as u32);
            self.node_index.insert(child_id, path);
        }
        if appended_index.is_some() {
            self.style_dirty = true;
            self.note_svg_structure_change(parent_id);
        }
        if let Some(index) = insert_index {
            self.ranges_after_insert(parent_id, index);
        }
        self.sync_dynamic_style_sheets();
        self.resort_moved_style_owners(child_id);
        self.process_inserted_meta_pragmas(child_id);
        if !custom_nodes.is_empty() && self.is_connected(child_id) {
            self.custom_connected(&custom_nodes);
        }
    }

    /// Append a streamed raw-text element's source (a `<script>`'s, HTML
    /// §13.2.6.4.4) as its Text child. The element never renders, so the
    /// child is linked into the DOM and the box tree without the style and
    /// layout invalidation an ordinary append carries.
    pub(crate) fn append_raw_text_child(&mut self, parent_id: u32, text: &str) {
        let indexed_parent_path = self.node_index.get(&parent_id).cloned();
        let rendered = self.find_webcore(parent_id).is_some_and(|parent| parent.tag == "script");
        if !rendered || !self.arena.is_alive(crate::dom::arena::NodeId(parent_id)) {
            let child = self.create_text_node(text);
            self.append_child(parent_id, child);
            return;
        }
        let child_id = self.create_text_node(text);
        let parent_slot = self.tree_slot(parent_id);
        let child_slot = self.tree_slot(child_id);
        self.tree_unlink_arena(child_id, child_slot);
        self.tree_link_arena(parent_id, parent_slot, child_id, None);
        let Some(mut child_box) = self.pending_nodes.remove(&child_id) else { return };
        let mut index = None;
        if let Some(parent) = self.find_webcore_mut(parent_id) {
            child_box.style = parent.style.clone();
            index = Some(parent.children.len());
            parent.children.push(child_box);
        }
        if let (Some(mut path), Some(index)) = (indexed_parent_path, index) {
            path.push(index as u32);
            self.node_index.insert(child_id, path);
        }
    }

    /// Insert a child before a reference node.
    pub fn insert_before(&mut self, parent_id: u32, child_id: u32, reference_id: u32) {
        if parent_id == 0 || child_id == 0 || reference_id == 0 {
            return;
        }

        // A fragment splices its children in — see `append_child`. Each goes
        // before the SAME reference, which is what keeps them in order.
        if self.is_document_fragment(child_id) {
            for node in self.child_nodes(child_id) {
                self.insert_before(parent_id, node, reference_id);
            }
            return;
        }
        self.unproject_parked_slot(parent_id);

        let custom_nodes = self.custom_subtree_ids(child_id);
        if !custom_nodes.is_empty() && self.is_connected(child_id) {
            self.custom_disconnected(&custom_nodes);
        }

        let insert_index = self.insertion_range_index(parent_id, Some(reference_id));

        // Update arena (`tree_slot`: a shadow tree has only render links)
        let parent_slot = self.tree_slot(parent_id);
        let child_slot = self.tree_slot(child_id);
        self.tree_unlink_arena(child_id, child_slot);
        self.tree_link_arena(parent_id, parent_slot, child_id, Some(reference_id));

        // Update WebCore tree
        let child_box = if let Some(b) = self.pending_nodes.remove(&child_id) {
            b
        } else {
            self.detach_webcore(child_id)
                .unwrap_or_else(|| WebCore::new("#error"))
        };
        if let TreeSlot::Shadow { host, .. } = child_slot {
            self.mark_shadow_host_changed(host);
        }
        if let TreeSlot::Shadow { .. } = parent_slot {
            if let Err(child_box) = self.insert_into_shadow_tree(parent_id, child_box, Some(reference_id)) {
                self.pending_nodes.insert(child_id, child_box);
            } else {
                if let Some(index) = insert_index {
                    self.ranges_after_insert(parent_id, index);
                }
                self.sync_dynamic_style_sheets();
                if !custom_nodes.is_empty() && self.is_connected(child_id) {
                    self.custom_connected(&custom_nodes);
                }
            }
            return;
        }

        if let Some(parent) = self.find_webcore_for_layout_mut(parent_id) {
            // Block layout wraps runs of inline children in anonymous
            // blocks (CSS 2.1 §9.2.1.1), so the reference may sit one level
            // down; unwrap them (layout re-wraps) rather than append at the
            // end (WPT CSS2 `box-display/insert-inline-in-blocks-n-inlines-*`).
            if !parent.children.iter().any(|c| c.node_id == reference_id) {
                crate::layout::block::unwrap_anonymous_children(parent);
            }
            let idx = parent
                .children
                .iter()
                .position(|c| c.node_id == reference_id)
                .unwrap_or(parent.children.len());
            parent.children.insert(idx, child_box);
            parent.layout.layout_dirty = true;
            parent.layout.intrinsic_dirty = true;
            parent.has_dirty_layout_descendant = true;
            self.style_dirty = true;
            self.note_svg_structure_change(parent_id);
        }
        if let Some(index) = insert_index {
            self.ranges_after_insert(parent_id, index);
        }
        self.sync_dynamic_style_sheets();
        self.resort_moved_style_owners(child_id);
        self.process_inserted_meta_pragmas(child_id);
        if !custom_nodes.is_empty() && self.is_connected(child_id) {
            self.custom_connected(&custom_nodes);
        }
    }

    fn insertion_range_index(&self, parent: u32, before: Option<u32>) -> Option<usize> {
        if self.ranges.is_empty() || self.suppress_range_updates {
            return None;
        }
        let children = self.child_nodes(parent);
        #[cfg(test)]
        INSERTION_RANGE_SIBLING_VISITS.with(|visits| visits.set(visits.get() + children.len()));
        Some(before.map_or(children.len(), |id|
            children.iter().position(|child| *child == id).unwrap_or(0)))
    }

    /// Remove a child from its parent. The node is dropped from the WebCore tree
    /// and freed in the arena.
    pub fn remove_child(&mut self, child_id: u32) {
        if child_id == 0 {
            return;
        }
        let custom_nodes = self.custom_subtree_ids(child_id);
        let was_connected = !custom_nodes.is_empty() && self.is_connected(child_id);
        // Where the node's links live: the arena, or only the render tree
        // for a shadow tree (`TreeSlot`). Get parent before removing.
        let slot = self.tree_slot(child_id);
        let parent_id = self.tree_parent(child_id, slot);
        if parent_id != 0 {
            self.unproject_parked_slot(parent_id);
        }
        // DOM §6.1: every live `NodeIterator` is told BEFORE the node leaves,
        // because the rule needs the tree it is about to lose — the reference
        // moves to what precedes or follows the removed subtree, and neither
        // is reachable once the links are cut.
        self.run_pre_removing_steps(child_id);
        // Live ranges too, and for the same reason: a range whose container is
        // inside the doomed subtree moves to `(parent, index)`, and neither is
        // reachable once the links are cut.
        if parent_id != 0 {
            let index = self
                .child_nodes(parent_id)
                .iter()
                .position(|c| *c == child_id)
                .unwrap_or(0);
            self.ranges_before_remove(child_id, parent_id, index);
        }
        self.tree_unlink_arena(child_id, slot);
        let mut removed_style_from = None;
        // **A removed node is DETACHED, not destroyed** (DOM §4.2.3):
        // `removeChild` hands the node back and the caller may insert it
        // somewhere else, which is how every "move this node" is written.
        // Freeing the arena slot here made that idiom read a dead node —
        // `remove` then `appendChild` elsewhere lost the subtree silently, and
        // `replaceWith` left the replaced node unusable.
        //
        // It goes where a freshly CREATED node goes, because it is now in the
        // same state: detached, with an id, waiting to be attached. That is
        // the map `append_child` and `insert_before` already look in.
        if let Some(detached) = self.detach_webcore(child_id) {
            if let TreeSlot::Shadow { host, .. } = slot && has_style_source(&detached) {
                removed_style_from = Some(host);
            } else if let Some(host) = self.shadow_style_text_owner(parent_id) {
                removed_style_from = Some(host);
            }
            crate::css::scroll_state::forget_nodes(self, &detached);
            self.pending_nodes.insert(child_id, detached);
            self.style_dirty = true;
        }
        // Mark parent dirty for layout
        if parent_id != 0 {
            if let Some(parent) = self.find_webcore_for_layout_mut(parent_id) {
                parent.layout.layout_dirty = true;
                parent.layout.intrinsic_dirty = true;
                parent.has_dirty_layout_descendant = true;
            }
            self.note_svg_structure_change(parent_id);
        }
        if let TreeSlot::Shadow { host, .. } = slot {
            self.mark_shadow_host_changed(host);
        }
        if let Some(host) = removed_style_from {
            self.resync_shadow_style_sources(host);
        }
        self.sync_dynamic_style_sheets();
        if was_connected {
            self.custom_disconnected(&custom_nodes);
        }
    }

    /// Where `id`'s tree links are kept: the one question `append_child`,
    /// `insert_before`, `remove_child` and `detach_webcore` ask before they
    /// touch the arena.
    ///
    /// Interim for the `::slotted()` row's item (C): a shadow tree lives only
    /// in the render tree, under its host's `ShadowRoot`
    /// (`Document::set_shadow_inner_html`), and its nodes carry ids from
    /// `next_shadow_node_id` with no arena record. Handing such an id to the
    /// arena aborted WPT shadow-dom `slot-fallback-content-003` (appending to
    /// a shadow `<slot>`) and `-005` (`remove()` on one).
    ///
    /// Only a node without an arena parent can be in a shadow tree, so a
    /// light-tree node answers from its arena parent and never walks.
    pub(crate) fn tree_slot(&self, id: u32) -> TreeSlot {
        let in_arena = !crate::dom::arena::is_shadow_node_id(id);
        if in_arena {
            let attached = self.arena.try_get(NodeId(id)).is_some_and(|n| n.parent.is_some());
            if attached {
                // A shadow tree with arena nodes: its top is a registered
                // shadow root (`DomArena::shadow_host_of`).
                if let Some(host) = self.arena.shadow_host_of(NodeId(id)) {
                    return TreeSlot::Shadow { host: host.0, in_arena };
                }
                return TreeSlot::Arena;
            }
            if id == self.root.node_id || self.pending_nodes.contains_key(&id)
                || self.template_contents.contains_key(&id)
            {
                return TreeSlot::Arena;
            }
            if let Some(host) = self.arena.host_of_shadow_root(NodeId(id)) {
                return TreeSlot::Shadow { host: host.0, in_arena };
            }
        }
        match self.shadow_host_of(id) {
            Some(host) => TreeSlot::Shadow { host, in_arena },
            None if in_arena => TreeSlot::Arena,
            None => TreeSlot::Detached,
        }
    }

    /// `id`'s parent node: the arena's, or the render tree's inside a shadow
    /// tree (a shadow root for its top level, as `shadow_host_of_child`).
    fn tree_parent(&self, id: u32, slot: TreeSlot) -> u32 {
        match slot {
            TreeSlot::Arena => self.arena.try_get(NodeId(id)).map_or(0, |n| n.parent.0),
            TreeSlot::Shadow { .. } | TreeSlot::Detached => self.shadow_host_of_child(id).unwrap_or(0),
        }
    }

    /// Cut `id`'s arena link, if it has one. The render-tree box moves
    /// separately (`detach_webcore`).
    fn tree_unlink_arena(&mut self, id: u32, slot: TreeSlot) {
        self.capture_target_disconnected(id);
        if matches!(slot, TreeSlot::Arena | TreeSlot::Shadow { in_arena: true, .. }) {
            self.arena.remove_child(NodeId(id));
        }
    }

    /// Link `child` under `parent` in the arena (before `reference`, or last)
    /// when both have arena records. A child entering a render-only shadow
    /// node, or a shadow-id node entering the light tree, has no arena link to
    /// make: the render tree holds it, and `parent_node` answers from there.
    fn tree_link_arena(&mut self, parent: u32, parent_slot: TreeSlot, child: u32, reference: Option<u32>) {
        let parent_in_arena = matches!(parent_slot, TreeSlot::Arena | TreeSlot::Shadow { in_arena: true, .. });
        if !parent_in_arena || crate::dom::arena::is_shadow_node_id(child) {
            return;
        }
        match reference {
            Some(reference) if !crate::dom::arena::is_shadow_node_id(reference) =>
                self.arena.insert_before(NodeId(parent), NodeId(child), NodeId(reference)),
            _ => self.arena.append_child(NodeId(parent), NodeId(child)),
        }
    }

    /// A node entered or left `host`'s shadow tree: the host lays out again
    /// and the shadow tree is cascaded again (its slots may now show their
    /// fallback or project different nodes).
    fn mark_shadow_host_changed(&mut self, host: u32) {
        if let Some(node) = self.find_webcore_for_layout_mut(host) {
            node.layout.layout_dirty = true;
            node.layout.intrinsic_dirty = true;
            node.layout.line_cache.clear();
            node.has_dirty_layout_descendant = true;
        }
        self.style_dirty = true;
    }

    /// Insert `child_box` into the render-tree children of `parent`, a shadow
    /// ROOT id or a node inside a shadow tree, before `reference` (or at the
    /// end). Shadow trees have no arena record (see `tree_slot`), so
    /// `append_child`/`insert_before` reach them here instead of through the
    /// arena. Returns the box back when `parent` names no shadow node.
    fn insert_into_shadow_tree(&mut self, parent: u32, child_box: WebCore, reference: Option<u32>)
        -> Result<(), WebCore>
    {
        let host = self.arena.host_of_shadow_root(NodeId(parent))
            .or_else(|| self.arena.shadow_host_of(NodeId(parent))).map(|host| host.0)
            .or_else(|| self.shadow_host_of(parent));
        let Some(host) = host else { return Err(child_box) };
        let parent_is_style = self.shadow_style_text_owner(parent).is_some();
        let children = if self.host_of_shadow_root(parent).is_some() {
            self.shadow_root_by_id_mut(parent).map(|sr| &mut sr.children)
        } else {
            self.find_webcore_for_layout_mut(parent).map(|node| &mut node.children)
        };
        let Some(children) = children else { return Err(child_box) };
        // A `<style>`'s new text child is new sheet text, as an inserted
        // `<style>` is a new sheet (`shadow_style_text_owner`).
        let style_source = has_style_source(&child_box) || parent_is_style;
        let index = reference
            .and_then(|r| children.iter().position(|c| c.node_id == r))
            .unwrap_or_else(|| children.iter().position(|c| c.tag == "::after").unwrap_or(children.len()));
        children.insert(index, child_box);
        if let Some(node) = self.find_webcore_for_layout_mut(parent) {
            node.layout.layout_dirty = true;
            node.layout.intrinsic_dirty = true;
        }
        self.mark_shadow_host_changed(host);
        if style_source {
            self.resync_shadow_style_sources(host);
        }
        Ok(())
    }

    /// Rebuild `host`'s shadow stylesheet from the `<style>` and
    /// `<link rel=stylesheet>` elements its shadow tree holds now, in tree
    /// order (css-scoping-1 §3: a shadow root's sheets are its own style
    /// elements). Called when the DOM inserts or removes one, so a
    /// script-appended `<style>` styles the tree the way one in the
    /// `innerHTML` markup does.
    pub(crate) fn resync_shadow_style_sources(&mut self, host: u32) {
        // `parent` is the scoping root a prelude-less `@scope` in a sheet
        // found here gets (css-cascade-6 §2.2.1): the parent element, or the
        // host for a `<style>` directly in the root. A sheet whose CSSOM
        // disabled flag is set (`disabled_shadow_style_owners`) applies
        // nowhere (`Document::sheet_applies`; media is checked at rebuild);
        // `kept` collects the owners whose flag still holds.
        struct Disabled<'a> { owners: &'a std::collections::HashMap<u32, (u32, std::sync::Arc<str>)>, kept: Vec<u32> }
        impl Disabled<'_> {
            fn holds(&mut self, node: &WebCore) -> bool {
                if self.owners.is_empty() { return false; }
                let Some((_, text)) = self.owners.get(&node.node_id) else { return false };
                let held = node.tag != "style" || **text == *node.text_content();
                if held { self.kept.push(node.node_id); }
                held
            }
        }
        fn collect(nodes: &[WebCore], parent: u32, out: &mut Vec<crate::types::DocumentStylesheet>,
            roots: &mut Vec<u32>, disabled: &mut Disabled)
        {
            for node in nodes {
                // (A `<template>`'s sheets are in its inert content, not its children.)
                if crate::types::is_projected_slot_subtree(node) {
                    continue;
                }
                let attr = |name: &str| node.attributes.get(name).cloned().unwrap_or_default();
                match node.tag.as_str() {
                    "style" => {
                        if crate::types::Document::sheet_applies(disabled.holds(node), || true) {
                            out.push(crate::types::DocumentStylesheet::Inline {
                                css: node.text_content().into(), media: attr("media") });
                            roots.push(parent);
                        }
                    }
                    "link" if attr("rel").split_ascii_whitespace().any(|rel| rel.eq_ignore_ascii_case("stylesheet"))
                        && !node.attributes.contains_key("disabled") && !attr("href").is_empty() => {
                        if crate::types::Document::sheet_applies(disabled.holds(node), || true) {
                            out.push(crate::types::DocumentStylesheet::Linked { href: attr("href"), media: attr("media") });
                            roots.push(parent);
                        }
                    }
                    _ => collect(&node.children, node.node_id, out, roots, disabled),
                }
            }
        }
        let owners = std::mem::take(&mut self.disabled_shadow_style_owners);
        let mut disabled = Disabled { owners: &owners, kept: Vec::new() };
        let Some(sr) = self.find_webcore_mut(host).and_then(|node| node.shadow_root.as_deref_mut()) else {
            self.disabled_shadow_style_owners = owners;
            return;
        };
        let mut sources = Vec::new();
        let mut roots = Vec::new();
        collect(&sr.children, host, &mut sources, &mut roots, &mut disabled);
        let kept = disabled.kept;
        let mut owners = owners;
        if !owners.is_empty() {
            // This host's entries whose owner left the tree or got new text
            // are gone (a reused node id starts enabled).
            owners.retain(|owner, (owner_host, _)| *owner_host != host || kept.contains(owner));
        }
        self.disabled_shadow_style_owners = owners;
        let Some(sr) = self.find_webcore_mut(host).and_then(|node| node.shadow_root.as_deref_mut()) else { return };
        if sources.is_empty() && sr.adopted_stylesheets.is_empty() {
            sr.stylesheet = crate::css::ua_stylesheet();
            sr.stylesheet.tree_scope = host;
        }
        sr.document_stylesheets = sources;
        sr.style_scope_roots = roots;
        self.refresh_shadow_linked_stylesheets();
        self.style_dirty = true;
    }

    /// Set an attribute on an element. Sets STYLE dirty flag + layout dirty.
    pub fn set_attribute(&mut self, id: u32, key: &str, value: &str) {
        self.set_attribute_value(id, key, value, None);
    }

    pub(crate) fn set_attribute_value(&mut self, id: u32, key: &str, value: &str, namespace: Option<&str>) {
        if id == 0 {
            return;
        }
        let key = &if namespace.is_some() { key.to_owned() } else { self.fold_attribute_name(id, key) };
        // DOM §4.9 "set an attribute value": an existing attribute with this
        // namespace and local name keeps its qualified name, so the change
        // (and the SVG tree's copy, `sync_svg_attribute`) goes to that name
        // (`setAttributeNS(xlink, 'href')` updates `xlink:href`).
        let key = &match namespace.filter(|uri| !uri.is_empty()) {
            Some(uri) => {
                let local = key.split_once(':').map_or(key.as_str(), |(_, local)| local);
                self.arena.try_get(NodeId(id))
                    .and_then(|node| node.namespaces.qualified_attribute(&node.attributes, Some(uri), local)
                        .map(str::to_owned))
                    .unwrap_or_else(|| key.clone())
            }
            None => key.clone(),
        };
        let old_value = if let Some(uri) = namespace {
            let local = if uri.is_empty() { key.as_str() } else { key.split_once(':').map_or(key.as_str(), |(_, local)| local) };
            self.get_attribute_ns(id, uri, local)
        } else { self.get_attribute(id, key) };
        let details_change = (key == "open" && self.tag_name(id) == Some("details"))
            .then(|| crate::css::capture_details_open_change(self));
        if self.arena.is_alive(NodeId(id)) {
            if let Some(namespace) = namespace {
                let node = self.arena.get_mut(NodeId(id));
                if !namespace.is_empty() || node.namespaces.has_namespaced_attributes() {
                    std::sync::Arc::make_mut(&mut node.namespaces).set_attribute(
                        &mut node.attributes, crate::types::Namespace::from_uri(namespace), key, value);
                    node.attribute_ns = node.namespaces.attribute_namespaces()
                        .map(|(name, uri)| (name.to_owned(), uri.to_owned())).collect();
                } else { node.attributes.insert(key, value); }
                self.arena.mark_dirty(NodeId(id), crate::dom::arena::DirtyFlags::STYLE);
                self.arena.note_attribute_change(NodeId(id), key);
            } else { self.arena.set_attribute(NodeId(id), key, value); }
        }
        let metadata = self.arena.try_get(NodeId(id)).map(|node| (node.namespaces.clone(),
            (namespace.is_some() || node.namespaces.has_namespaced_attributes()).then(|| node.attributes.clone())));
        let mut canvas_resized = None;
        if let Some(node) = self.find_webcore_for_layout_mut(id) {
            if let Some((namespaces, attributes)) = metadata {
                node.namespaces = namespaces;
                if let Some(attributes) = attributes { node.attributes = attributes; }
                else { node.attributes.insert(key, value); }
            } else if let Some(namespace) = namespace {
                if !namespace.is_empty() || node.namespaces.has_namespaced_attributes() {
                    std::sync::Arc::make_mut(&mut node.namespaces).set_attribute(
                        &mut node.attributes, crate::types::Namespace::from_uri(namespace), key, value);
                } else { node.attributes.insert(key, value); }
            } else {
                if node.namespaces.has_namespaced_attributes() {
                    std::sync::Arc::make_mut(&mut node.namespaces).set_qualified_attribute(key, value);
                }
                node.attributes.insert(key, value);
            }
            node.layout.layout_dirty = true;
            node.layout.intrinsic_dirty = true;
            // "When the `checked` content attribute is added, if the control
            // does not have dirty checkedness, the user agent must set the
            // checkedness of the element to true" (HTML §4.10.5.3). The
            // attribute is `defaultChecked`, so it only reaches the live state
            // while nothing has claimed that state yet.
            if key == "checked" && !node.dirty_checked {
                node.checkedness = true;
            }
            // The same rule for the other two states the markup seeds. A
            // content attribute reaches the live state only while nothing has
            // claimed that state — which is what makes it the DEFAULT.
            if key == "value" && !node.dirty_value {
                node.value_state = None;
                crate::html::forms::seed_input_value(node);
            }
            if key == "type" && node.tag == "input" {
                let value = crate::types::input_value(node);
                if let Some(sanitized) = crate::html::forms::sanitize_input_value(node, &value) {
                    node.value_state = Some(sanitized);
                }
            }
            if key == "selected" && node.tag == "option" && !node.dirty_selectedness {
                node.selectedness = true;
            }
            // §4.12.5: `<canvas>`'s `width`/`height` IDL attributes REFLECT
            // these content attributes, and setting either one reinitialises
            // the bitmap and the drawing state. Reached this way — rather than
            // only through `set_canvas_size` — because `setAttribute` is a
            // route a page has to the same value, and two ways to set one
            // thing must not differ in what they do.
            if node.tag == "canvas" && (key == "width" || key == "height") {
                if let Ok(n) = value.trim().parse::<u32>() {
                    canvas_resized = Some(if key == "width" {
                        (n, node.image_height)
                    } else {
                        (node.image_width, n)
                    });
                }
            }
        }
        if let Some((w, h)) = canvas_resized {
            self.set_canvas_size(id, w, h);
        }
        self.sync_svg_attribute(id, key, Some(value));
        // "If an option element in the list of options asks for a reset, then
        // run that select element's selectedness setting algorithm" — the
        // second half of the `selected` rule above, which only the PARENT can
        // do: it is what enforces one-selection-at-a-time and what refreshes
        // the label a closed drop-down shows.
        if key == "selected" {
            if let Some(select) = self.parent_select_of(id) {
                self.notify_select_changed(select);
            }
        }
        if let Some(change) = details_change {
            crate::css::finish_details_open_change(self, id, change);
            if old_value.is_none() && namespace.is_none_or(str::is_empty) {
                self.queue_details_toggle(id, true);
            }
        } else {
            self.style_dirty = true;
        }
        if matches!(key.as_str(), "media" | "rel" | "href" | "disabled") && self.dynamic_style_slots.contains_key(&id) {
            self.sync_dynamic_style_sheets();
        }
        self.custom_attribute_changed(id, key, old_value.as_deref(), Some(value));
    }

    /// The `<select>` an option belongs to, if any.
    pub(crate) fn parent_select_of(&self, option: u32) -> Option<u32> {
        fn walk(node: &WebCore, target: u32) -> Option<u32> {
            if node.tag == "select" && crate::html::forms::option_ids(node).contains(&target) {
                return Some(node.node_id);
            }
            node.children.iter().find_map(|c| walk(c, target))
        }
        walk(&self.root, option)
    }

    /// Re-settle a `<select>` after its options changed.
    ///
    /// ⛔ Needed on every route that adds or removes an option, not just the
    /// parser's. A drop-down built through the DOM had no selection at all,
    /// because only the parse path ever ran the algorithm — so a `ComboBox`
    /// filled by `AddItem` came up blank where the same markup came up on its
    /// first option.
    pub(crate) fn notify_select_changed(&mut self, select: u32) {
        if let Some(sel) = self.find_webcore_for_layout_mut(select) {
            crate::html::forms::run_selectedness_setting_algorithm(sel);
            sel.layout.layout_dirty = true;
        }
        self.style_dirty = true;
    }

    /// Remove an attribute from an element. Sets STYLE dirty flag.
    pub fn remove_attribute(&mut self, id: u32, key: &str) {
        self.remove_attribute_value(id, key, None);
    }

    pub(crate) fn remove_attribute_value(&mut self, id: u32, key: &str, namespace: Option<(&str, &str)>) {
        if id == 0 {
            return;
        }
        let key = &if namespace.is_some() { key.to_owned() } else { self.fold_attribute_name(id, key) };
        let old_value = if let Some((uri, local)) = namespace {
            self.get_attribute_ns(id, uri, local)
        } else { self.get_attribute(id, key) };
        let details_change = (key == "open" && self.tag_name(id) == Some("details"))
            .then(|| crate::css::capture_details_open_change(self));
        if self.arena.is_alive(NodeId(id)) {
            if let Some((uri, local)) = namespace {
                let node = self.arena.get_mut(NodeId(id));
                if node.namespaces.has_namespaced_attributes() {
                    std::sync::Arc::make_mut(&mut node.namespaces).remove_attribute(
                        &mut node.attributes, (!uri.is_empty()).then_some(uri), local);
                    node.attribute_ns = node.namespaces.attribute_namespaces()
                        .map(|(name, uri)| (name.to_owned(), uri.to_owned())).collect();
                } else { node.attributes.remove(key); }
                self.arena.mark_dirty(NodeId(id), crate::dom::arena::DirtyFlags::STYLE);
                self.arena.note_attribute_change(NodeId(id), key);
            } else { self.arena.remove_attribute(NodeId(id), key); }
        }
        let metadata = self.arena.try_get(NodeId(id)).map(|node| (node.namespaces.clone(),
            (namespace.is_some() || node.namespaces.has_namespaced_attributes()).then(|| node.attributes.clone())));
        if let Some(node) = self.find_webcore_for_layout_mut(id) {
            if let Some((namespaces, attributes)) = metadata {
                node.namespaces = namespaces;
                if let Some(attributes) = attributes { node.attributes = attributes; }
                else { node.attributes.remove(key); }
            } else if node.namespaces.has_namespaced_attributes() {
                let metadata = std::sync::Arc::make_mut(&mut node.namespaces);
                if let Some((uri, local)) = namespace {
                    metadata.remove_attribute(&mut node.attributes, (!uri.is_empty()).then_some(uri), local);
                } else { metadata.remove_qualified_attribute(&mut node.attributes, key); }
            } else { node.attributes.remove(key); }
            node.layout.layout_dirty = true;
            node.layout.intrinsic_dirty = true;
            // The other half of the same sentence: "when the `checked` content
            // attribute is removed, if the control does not have dirty
            // checkedness, the user agent must set the checkedness of the
            // element to false."
            if key == "checked" && !node.dirty_checked {
                node.checkedness = false;
            }
            if key == "value" && !node.dirty_value {
                node.value_state = None;
                if node.tag == "input" {
                    crate::html::forms::seed_input_value(node);
                }
            }
        }
        self.sync_svg_attribute(id, key, None);
        if let Some(change) = details_change {
            crate::css::finish_details_open_change(self, id, change);
            if old_value.is_some() && namespace.is_none_or(|(uri, _)| uri.is_empty()) {
                self.queue_details_toggle(id, false);
            }
        } else {
            self.style_dirty = true;
        }
        if matches!(key.as_str(), "media" | "rel" | "href" | "disabled") && self.dynamic_style_slots.contains_key(&id) {
            self.sync_dynamic_style_sheets();
        }
        if old_value.is_some() {
            self.custom_attribute_changed(id, key, old_value.as_deref(), None);
        }
    }

    /// A node was inserted under or removed from `parent_id`: when that is
    /// inline SVG content, its root's native tree is stale (the painter walks
    /// it, so a moved, added or removed element would keep its old shape).
    fn note_svg_structure_change(&mut self, parent_id: u32) {
        self.prune_svg_use_event_handles();
        let in_svg = self.find_webcore(parent_id)
            .is_some_and(|node| node.svg_document.is_some() || node.svg_tree_path.is_some());
        if !in_svg { return; }
        if let Some(owner) = find_svg_owner_for_node(&self.root, parent_id).map(|owner| owner.node_id)
            && owner != 0 && !self.svg_structure_dirty.contains(&owner)
        {
            self.svg_structure_dirty.push(owner);
        }
    }

    /// Rebuild the native tree of every inline `<svg>` whose DOM subtree
    /// changed shape, rebinding each element's tree path (as the streaming
    /// parser does when it materializes an inline SVG). Attribute writes in
    /// between went to the DOM, which the rebuild serializes.
    pub(crate) fn flush_svg_structure(&mut self) {
        if self.svg_structure_dirty.is_empty() { return; }
        for owner in std::mem::take(&mut self.svg_structure_dirty) {
            let Some(node) = self.find_webcore_mut(owner) else { continue; };
            if node.svg_document.is_none() { continue; }
            crate::svg::source::rebuild_inline_svg_document(node);
            node.layout.layout_dirty = true;
            node.has_dirty_layout_descendant = true;
        }
        self.style_dirty = true;
    }

    /// Before a cascade: every host whose slot assignment a DOM mutation may
    /// have changed (`DomArena::take_slot_assignment_changes`, recorded by
    /// the arena's insert/remove/attribute primitives that every mutation
    /// path reaches) gets its slots' own children back from
    /// `ShadowRoot::slot_own_children`, marked for the cascade. The cascade
    /// then restyles them with current values, and layout projects again
    /// (`types/slots.rs`), so fallback content never returns with a style
    /// computed before it was hidden.
    pub(crate) fn flush_slot_assignments(&mut self) {
        for host in self.arena.take_slot_assignment_changes() {
            self.unproject_host(host.0);
            self.restyle_slottables(host.0);
            self.update_slot_auto_directions(host.0);
        }
    }

    /// HTML "auto directionality" (§3.2.6.4): a `dir=auto` slot in a shadow
    /// tree that has assigned nodes takes its direction from those nodes,
    /// not from its fallback children (WPT html `dir-shadow-06`/`-36`/`-38`/
    /// `-39`). The cascade sees the slot with its own children, so the
    /// answer is kept on the slot (`layout::text::SLOT_AUTO_DIRECTION_KEY`,
    /// read by `html_auto_direction`) and a changed slot restyles. Text
    /// edited deeper inside a slotted element is not a recorded assignment
    /// change and keeps the previous answer until the next one.
    fn update_slot_auto_directions(&mut self, host: u32) {
        use crate::layout::text::SLOT_AUTO_DIRECTION_KEY;
        let Some(node) = self.find_webcore_mut(host) else { return };
        let directions = slot_auto_directions_of(node);
        let Some(sr) = node.shadow_root.as_deref_mut() else { return };
        // Returns whether a slot below changed, so its ancestors are marked.
        fn visit(nodes: &mut [WebCore], directions: &[(u32, Option<crate::types::Direction>)]) -> bool {
            let mut changed = false;
            for node in nodes {
                let mut own = false;
                if let Some((_, direction)) = directions.iter().find(|(slot, _)| *slot == node.node_id) {
                    let value = direction.map(|direction|
                        if direction == crate::types::Direction::RTL { "rtl" } else { "ltr" });
                    if node.data.get(SLOT_AUTO_DIRECTION_KEY).map(String::as_str) != value {
                        match value {
                            Some(value) => { node.data.insert(SLOT_AUTO_DIRECTION_KEY.to_string(), value.to_string()); }
                            None => { node.data.remove(SLOT_AUTO_DIRECTION_KEY); }
                        }
                        node.cascade_dirty = true;
                        own = true;
                    }
                }
                if visit(&mut node.children, directions) || own {
                    node.has_dirty_descendant = true;
                    changed = true;
                }
            }
            changed
        }
        if visit(&mut sr.children, &directions) {
            node.has_dirty_descendant = true;
            self.style_dirty = true;
        }
    }

    /// The current slot directions of every shadow tree, for a `:dir()`
    /// query between style flushes (`matches`): the slots' stored answers
    /// are refreshed only at the next `flush_slot_assignments`.
    fn current_slot_directions(&self) -> crate::layout::text::SlotDirectionScope {
        fn collect(node: &WebCore, out: &mut Vec<(u32, Option<crate::types::Direction>)>) {
            if let Some(shadow) = node.shadow_root.as_deref() {
                out.extend(slot_auto_directions_of(node));
                for child in &shadow.children { collect(child, out); }
            }
            for child in &node.children { collect(child, out); }
        }
        let mut entries = Vec::new();
        collect(&self.root, &mut entries);
        crate::layout::text::SlotDirectionScope::enter(entries)
    }

    /// A host whose slot assignment may have changed: its light children
    /// inherit from the slot they are assigned to (css-scoping-1 §3.1,
    /// `css/details_slot.rs` `FlatTreeParents`), so each restyles under its
    /// slot now, also when nothing was parked (a `slot`/`name` change or
    /// `assign()` between two slots).
    fn restyle_slottables(&mut self, host: u32) {
        let Some(node) = self.find_webcore_mut(host) else { return };
        if node.shadow_root.is_none() || node.children.is_empty() { return; }
        for child in &mut node.children {
            child.cascade_dirty = true;
        }
        node.has_dirty_descendant = true;
        self.style_dirty = true;
    }

    /// Put `host`'s parked slot children back (`flush_slot_assignments`).
    fn unproject_host(&mut self, host: u32) {
        let Some(node) = self.find_webcore_mut(host) else { return };
        let Some(sr) = node.shadow_root.as_deref_mut() else { return };
        if crate::types::slots::unproject_shadow_root(sr) {
            node.has_dirty_descendant = true;
            node.has_dirty_layout_descendant = true;
            node.layout.layout_dirty = true;
            node.layout.intrinsic_dirty = true;
            self.style_dirty = true;
        }
    }

    /// Before a child of `parent` is inserted or removed: when `parent` is a
    /// slot whose own children are parked while it shows assigned nodes
    /// (`ShadowRoot::slot_own_children`), its box holds projected copies, so
    /// the mutation would land on them and the restore would undo it
    /// (`slot.textContent = …` on a slot showing assigned nodes, WPT
    /// shadow-dom `slot-fallback-content-006`). Restore them first; the
    /// next layout projects again.
    fn unproject_parked_slot(&mut self, parent: u32) {
        let TreeSlot::Shadow { host, .. } = self.tree_slot(parent) else { return };
        let parked = self.find_webcore(host)
            .and_then(|node| node.shadow_root.as_deref())
            .is_some_and(|sr| sr.slot_own_children.iter().any(|(slot, _)| *slot == parent));
        if parked {
            self.unproject_host(host);
        }
    }

    /// Keep scalar attributes in the native SVG tree aligned with its DOM projection.
    /// SVG 2 §5.13 `SVGSVGElement.currentTranslate`: pans a standalone SVG
    /// document's root `<svg>` (the document element). False, doing nothing,
    /// for any other element (an inline `<svg>` in HTML has no current view).
    pub fn set_svg_current_translate(&mut self, id: u32, x: f32, y: f32) -> bool {
        if self.document_element() != Some(id) || !x.is_finite() || !y.is_finite() { return false; }
        let Some(node) = self.find_webcore_mut(id) else { return false; };
        if node.tag != "svg" { return false; }
        let Some(document) = node.svg_document.as_deref_mut() else { return false; };
        let scale = document.current_view.map_or(1.0, |(_, _, scale)| scale);
        document.current_view = (x != 0.0 || y != 0.0 || scale != 1.0).then_some((x, y, scale));
        node.layout.paint_dirty = true;
        true
    }

    /// SVG 2 §5.13 `SVGSVGElement.currentScale`: zooms a standalone SVG
    /// document's root `<svg>` (applied before `currentTranslate`). False,
    /// doing nothing, for any other element or a non-finite or zero scale.
    pub fn set_svg_current_scale(&mut self, id: u32, scale: f32) -> bool {
        if self.document_element() != Some(id) || !scale.is_finite() || scale == 0.0 { return false; }
        let Some(node) = self.find_webcore_mut(id) else { return false; };
        if node.tag != "svg" { return false; }
        let Some(document) = node.svg_document.as_deref_mut() else { return false; };
        let (x, y) = document.current_view.map_or((0.0, 0.0), |(x, y, _)| (x, y));
        document.current_view = (x != 0.0 || y != 0.0 || scale != 1.0).then_some((x, y, scale));
        node.layout.paint_dirty = true;
        true
    }

    /// SVG 2 §5.13 `currentScale`: the standalone SVG document's current
    /// scale for its root `<svg>`, 1 for any other `<svg>`.
    pub fn svg_current_scale(&self, id: u32) -> f32 {
        if self.document_element() != Some(id) { return 1.0; }
        self.find_webcore(id).and_then(|node| node.svg_document.as_deref())
            .and_then(|document| document.current_view).map_or(1.0, |(_, _, scale)| scale)
    }

    fn sync_svg_attribute(&mut self, id: u32, key: &str, value: Option<&str>) {
        let Some(path) = self.find_webcore(id).and_then(|node| node.svg_tree_path.clone()) else { return; };
        let Some(owner) = find_svg_owner_for_node_mut(&mut self.root, id) else { return; };
        let Some(document) = owner.svg_document.as_deref_mut() else { return; };
        if let Some(node) = document.root.at_path_mut(&path) {
            node.set_attribute(crate::svg::source::html_svg_attribute_name(key), value);
        }
        crate::svg::source::rederive_cached_svg_state(owner);
        if matches!(key, "href" | "xlink:href" | "id") {
            self.prune_svg_use_event_handles();
        }
    }

    /// Set the text content of a node, replacing all children.
    pub fn set_text_content(&mut self, id: u32, text: &str) {
        if id == 0 {
            return;
        }

        // Replacing children changes selectors such as :empty even when the
        // replacement is empty and no new text node is appended.
        self.style_dirty = true;

        // **A replaced child is DETACHED, not destroyed** — the rule
        // `remove_child` already states for DOM §4.2.3, and this is the same
        // removal. Freeing the slot here did more than lose a node a script
        // might re-insert: it RECYCLED the id, and everything keyed by node id
        // is then aliased. The listener map is: the next element created took a
        // dead node's id and inherited its handlers, so a control that cleared
        // and rebuilt itself ended up with two listeners on one button, one of
        // them belonging to an element that no longer existed.
        // A slot showing assigned nodes holds copies of them: remove its own
        // children instead (`unproject_parked_slot`).
        self.unproject_parked_slot(id);
        for child in self.child_nodes(id) {
            self.remove_child(child);
        }
        if let Some(node) = self.find_webcore_mut(id) {
            node.text.clear();
        }

        // **The replacement is a TEXT NODE, not a string on the element**
        // (DOM §4.4: "string replace all"). An element's own `text` field is
        // read by layout for a text node and for a pseudo-element and nowhere
        // else — `has_direct_text` in `layout/mod.rs` — so writing it here put
        // the words in the DOM, in `textContent` and in `outerHTML` while
        // laying out and painting NOTHING.
        //
        // That is what emptied the .NET forms: a label's caption, a button's
        // face and a form's title all arrive as `textContent`, so every control
        // rendered as a bare rectangle. Markup that came through the parser was
        // unaffected — it builds real `#text` boxes — which is exactly why a
        // page written in HTML showed its words and a page built through the
        // DOM did not.
        //
        // Empty text is the spec's null case: children are removed and NO node
        // is inserted, which is also what keeps `<p></p>` from gaining a child
        // the markup never had.
        if !text.is_empty() {
            let node = self.create_text_node(text);
            self.append_child(id, node);
            // A node that has just JOINED the tree has no computed style —
            // `append_child` marks layout dirty but nothing re-runs the
            // cascade, and a text run with no inherited font measures to
            // nothing. `:empty` also stops matching the parent, which is a
            // second reason this is a style change and not only a layout one.
        }
    }

    /// Parse HTML and replace the children of the given node.
    pub fn set_inner_html(&mut self, id: u32, html: &str) {
        if id == 0 {
            return;
        }
        if let Some(host) = self.shadow_root_host(id) {
            self.set_shadow_inner_html(host, html);
            return;
        }
        // On a template the markup replaces its CONTENT (HTML §13.4 "inner
        // HTML" setter step 2), which holds what the parser would have put
        // between its tags.
        let content = self.arena.try_get(NodeId(id)).is_some_and(|node| {
            node.tag == "template" && node.namespaces.namespace() == &crate::types::Namespace::Html
        });
        let id = if content { self.template_content(id) } else { id };
        // A slot's own children, not its projected copies (`set_text_content`).
        self.unproject_parked_slot(id);

        // HTML §13.4: the fragment parsing algorithm with this element as the
        // context (its content model picks the tokenizer state).
        let context = self.arena.try_get(NodeId(id))
            .filter(|node| node.namespaces.namespace() == &crate::types::Namespace::Html)
            .map(|node| node.tag.to_string())
            .unwrap_or_default();
        self.set_fragment_inner_html(id, &context, html);
    }

    fn set_fragment_inner_html(&mut self, id: u32, context: &str, html: &str) {
        let mut fragment = crate::html::parse_html_fragment(html, context);
        let parsed_children = std::mem::take(&mut fragment.root.children);
        // The fragment comes back as `<html><head>…</head><body>…`
        // (`parse_html_fragment`): the head holds the leading `<meta>`,
        // `<style>`, `<title>`… run (in source order) and any later
        // `<title>`, which come first; then the body's children.
        let mut new_children: Vec<WebCore> = Vec::new();
        let mut body_children: Vec<WebCore> = Vec::new();
        for child in parsed_children {
            match child.tag.as_str() {
                "head" => new_children.extend(child.children),
                "body" => body_children = child.children,
                _ => {}
            }
        }
        // A raw-text element's source is its text child in the DOM (the
        // parser's own rule; a no-op when it already has one).
        for element in &mut new_children {
            crate::html::tokenizer::raw_text_into_child(element, || WebCore::new("#text"));
        }
        new_children.append(&mut body_children);
        // The parsed templates' contents live in the scratch document; they
        // move over with the templates (`dom::template`).
        let template_contents = fragment.export_template_contents(&new_children);

        // Detached, not destroyed — see `set_text_content`, which this is the
        // markup-shaped twin of. A freed id gets RECYCLED, and every map keyed
        // by node id then aliases a dead node onto a live one.
        for child in self.child_nodes(id) {
            self.remove_child(child);
        }

        // Set new children on WebCore
        if let Some(node) = self.find_webcore_for_layout_mut(id) {
            node.children = new_children;
            node.text.clear();
            node.layout.layout_dirty = true;
            node.layout.intrinsic_dirty = true;
            node.has_dirty_layout_descendant = true;
        }

        // Rebuild arena for new children — split borrow: &mut self.arena + &mut self.root
        if let Some(node) = crate::dom::find_box_mut(&mut self.root, id) {
            for child in &mut node.children {
                crate::html::rebuild_arena_recursive_pub(&mut self.arena, child, NodeId(id));
            }
        } else {
            // A detached element (`createElement` + `innerHTML`, appended
            // later) lives in `pending_nodes`. Its new children must reach
            // the arena too, or `childNodes` and `Range` offsets see none
            // of them after the append (css-highlight-api
            // `custom-highlight-painting-text-decoration-001`). The box is
            // found through `self`, so its children are taken out, wired,
            // and put back.
            let mut children = self.find_webcore_mut(id)
                .map(|node| std::mem::take(&mut node.children)).unwrap_or_default();
            for child in &mut children {
                crate::html::rebuild_arena_recursive_pub(&mut self.arena, child, NodeId(id));
            }
            if let Some(node) = self.find_webcore_mut(id) {
                node.children = children;
            }
        }
        if !template_contents.is_empty() {
            let templates = self.find_webcore(id)
                .map(|node| crate::dom::template::templates_in_tree_order(&node.children))
                .unwrap_or_default();
            self.import_template_contents(templates, template_contents);
        }
        // Inserted `<style>` elements create their sheets, as for
        // `appendChild`; `<meta>` pragmas run in tree order (HTML §4.2.5.3).
        let mut stack: Vec<NodeId> = self.child_nodes(id).into_iter().map(NodeId).collect();
        while let Some(node) = stack.pop() {
            let Some(entry) = self.arena.try_get(node) else { continue };
            if entry.tag == "style"
                || entry.tag == "link" && entry.namespaces.namespace() == &crate::types::Namespace::Html
            {
                self.dynamic_style_slots.entry(node.0).or_insert(None);
            }
            let mut child = entry.first_child;
            while child.is_some() {
                stack.push(child);
                child = self.arena.try_get(child).map_or(NodeId::NONE, |child| child.next_sibling);
            }
        }
        self.sync_dynamic_style_sheets();
        for child in self.child_nodes(id) {
            self.process_inserted_meta_pragmas(child);
        }
        self.style_dirty = true;
    }

    // ── classList ──

    /// Add a class to the element's class list.
    pub fn class_list_add(&mut self, id: u32, class: &str) {
        if id == 0 || class.is_empty() {
            return;
        }
        let current = self.get_attribute(id, "class").unwrap_or_default();
        if current.split_ascii_whitespace().any(|c| c == class) {
            return;
        }
        let new_val = if current.is_empty() {
            class.to_string()
        } else {
            format!("{} {}", current, class)
        };
        self.set_attribute(id, "class", &new_val);
    }

    /// Remove a class from the element's class list.
    pub fn class_list_remove(&mut self, id: u32, class: &str) {
        if id == 0 || class.is_empty() {
            return;
        }
        let current = self.get_attribute(id, "class").unwrap_or_default();
        let new_val: Vec<&str> = current.split_ascii_whitespace().filter(|&c| c != class).collect();
        let joined = new_val.join(" ");
        if joined.is_empty() {
            self.remove_attribute(id, "class");
        } else {
            self.set_attribute(id, "class", &joined);
        }
    }

    /// Toggle a class. Returns true if the class is now present.
    pub fn class_list_toggle(&mut self, id: u32, class: &str) -> bool {
        if self.class_list_contains(id, class) {
            self.class_list_remove(id, class);
            false
        } else {
            self.class_list_add(id, class);
            true
        }
    }

    /// Check if an element has a class.
    pub fn class_list_contains(&self, id: u32, class: &str) -> bool {
        if id == 0 {
            return false;
        }
        self.get_attribute(id, "class")
            .as_deref()
            .map(|c| c.split_ascii_whitespace().any(|cl| cl == class))
            .unwrap_or(false)
    }

    // ── Inline style ──

    /// Set a single CSS property in the element's inline style.
    pub fn set_style_property(&mut self, id: u32, prop: &str, value: &str) {
        if id == 0 {
            return;
        }
        let prop_lower = prop.to_ascii_lowercase();
        if !prop_lower.starts_with("--")
            && crate::css::properties::resolve(&prop_lower)
                == crate::css::properties::PropertyId::Unknown
        {
            return;
        }
        // Check the declaration before replacing its previous inline value.
        // Empty assignments remove it; custom properties retain arbitrary tokens.
        if !prop_lower.starts_with("--") && !value.trim().is_empty() {
            let (value, _) = split_important_suffix(value);
            if !crate::css::parser::declaration_is_valid(&prop_lower, &value) {
                return;
            }
        }
        let changes_background = matches!(prop_lower.as_str(), "background" | "background-image");
        let previous_background_image =
            changes_background.then(|| self.get_style_property(id, "background-image"));
        let current = self.get_attribute(id, "style").unwrap_or_default();
        let mut block = self.inline_declaration_block(id, &current);
        let (value, important) = split_important_suffix(value);
        // CSSOM §6.7.2: `setProperty(prop, "")` REMOVES the declaration. It
        // used to store the empty string, which serialized as a malformed
        // `position: ` — a declaration the parser then dropped, so the property
        // looked removed while `style` carried a syntax error that any
        // round-trip through `cssText` would preserve.
        if value.is_empty() {
            block.remove(&prop_lower);
        } else if let Some(longhand) = crate::css::break_property_longhand(&prop_lower) {
            // Legacy `page-break-*` values are stored under their modern
            // longhand; pending or unmappable sources keep the legacy name.
            match crate::css::break_cssom_value(&prop_lower, &value, false) {
                Some(normalized) => block.set(longhand, &normalized, important),
                None => block.set(&prop_lower, &value, important),
            }
        } else {
            block.set(&prop_lower, &value, important);
        }
        self.store_inline_declaration_block(id, block);
        if previous_background_image
            .is_some_and(|before| before != self.get_style_property(id, "background-image"))
        {
            let background = self.get_style_property(id, "background-image").unwrap_or_else(|| "none".into());
            if let Some(node) = self.find_webcore_mut(id) {
                node.bg_image_data = None;
                let mut next = (*node.style).clone();
                crate::css::apply_property(&mut next, "background-image", &background);
                node.svg_background_sources.retain(|source| source.matches_source(&next));
            }
        }
    }

    /// Get a single CSS property from the element's inline style.
    pub fn get_style_property(&self, id: u32, prop: &str) -> Option<String> {
        let style_attr = self.get_attribute(id, "style")?;
        let prop_lower = prop.to_ascii_lowercase();
        if is_definition_property(&prop_lower) {
            return definition_inline_value(&parse_inline_style(&style_attr), &prop_lower).map(|(value, _)| value);
        }
        if let Some(longhand) = crate::css::break_property_longhand(&prop_lower) {
            let decl = parse_inline_style(&style_attr).into_iter().find(|decl|
                crate::css::break_property_longhand(&decl.name) == Some(longhand))?;
            if decl.name == prop_lower { return Some(decl.value); }
            return Some(crate::css::break_cssom_value(&decl.name, &decl.value,
                prop_lower.starts_with("page-break-")).unwrap_or_default());
        }
        self.inline_declaration_block(id, &style_attr).get(&prop_lower)
    }

    /// Get a single CSS property's priority from the element's inline style.
    pub fn get_style_property_priority(&self, id: u32, prop: &str) -> Option<String> {
        let style_attr = self.get_attribute(id, "style")?;
        let prop_lower = prop.to_ascii_lowercase();
        if is_definition_property(&prop_lower) {
            return definition_inline_value(&parse_inline_style(&style_attr), &prop_lower)
                .map(|(_, important)| if important { "important".into() } else { String::new() });
        }
        self.inline_declaration_block(id, &style_attr).priority(&prop_lower)
            .map(|important| if important { "important".to_string() } else { String::new() })
    }

    /// Count declarations in the element's inline style.
    pub fn style_property_len(&self, id: u32) -> usize {
        self.get_attribute(id, "style")
            .map(|style| self.inline_declaration_block(id, &style).len())
            .unwrap_or(0)
    }

    /// Return the declaration name at `index` in the element's inline style.
    pub fn style_property_item(&self, id: u32, index: usize) -> Option<String> {
        self.get_attribute(id, "style")
            .and_then(|style| self.inline_declaration_block(id, &style).item(index))
    }

    /// `element.style.cssText`: CSSOM "serialize a CSS declaration block".
    pub fn style_css_text(&self, id: u32) -> String {
        self.get_attribute(id, "style")
            .map(|style| self.inline_declaration_block(id, &style).css_text())
            .unwrap_or_default()
    }

    /// Set `element.style.cssText`: parse the text as a declaration block and
    /// store its serialization in the `style` attribute.
    pub fn set_style_css_text(&mut self, id: u32, css_text: &str) {
        if id == 0 {
            return;
        }
        self.store_inline_declaration_block(id, super::style_declaration::Block::parse(css_text));
    }

    /// The element's CSSOM declaration block: the one last stored while the
    /// `style` attribute still holds exactly the text it produced, otherwise a
    /// fresh parse of the attribute.
    fn inline_declaration_block(&self, id: u32, style: &str) -> super::style_declaration::Block {
        match self.inline_declaration_blocks.get(&id) {
            Some((text, block)) if text == style => block.clone(),
            _ => super::style_declaration::Block::parse(style),
        }
    }

    fn store_inline_declaration_block(&mut self, id: u32, block: super::style_declaration::Block) {
        let text = block.storage_text();
        self.set_attribute(id, "style", &text);
        match self.get_attribute(id, "style") {
            Some(stored) if stored == text => { self.inline_declaration_blocks.insert(id, (text, block)); }
            _ => { self.inline_declaration_blocks.remove(&id); }
        }
    }

    /// Remove a CSS property from the element's inline style.
    pub fn remove_style_property(&mut self, id: u32, prop: &str) -> Option<String> {
        if id == 0 {
            return None;
        }
        let current = self.get_attribute(id, "style").unwrap_or_default();
        let prop_lower = prop.to_ascii_lowercase();
        let removed = self.get_style_property(id, &prop_lower);
        let mut block = self.inline_declaration_block(id, &current);
        if !block.remove(&prop_lower) {
            return removed;
        }
        if block.decls.is_empty() {
            self.remove_attribute(id, "style");
            self.inline_declaration_blocks.remove(&id);
        } else {
            self.store_inline_declaration_block(id, block);
        }
        removed
    }

    // ── Stylesheet CSSOM ──

    /// Legacy aggregate view: sheet 0 is every rule the cascade sees (UA
    /// first). Edits through it are written into the sheet that owns the
    /// rule (`dom/cssom_sheets.rs`); `style_sheet_list` and the `sheet_*`
    /// functions are the per-sheet `document.styleSheets`.
    ///
    /// Number of document stylesheets exposed through the current aggregate sheet.
    pub fn style_sheet_len(&self) -> usize {
        1
    }

    /// Serialized `cssRules` for the aggregate document stylesheet.
    pub fn style_sheet_css_rules(&self, sheet_index: usize) -> Option<Vec<String>> {
        if sheet_index == 0 {
            Some(self.stylesheet.css_rules())
        } else {
            None
        }
    }

    /// Insert one CSS rule into the aggregate document stylesheet.
    pub fn insert_style_sheet_rule(
        &mut self,
        sheet_index: usize,
        css_text: &str,
        rule_index: usize,
    ) -> Result<usize, String> {
        if sheet_index != 0 {
            return Err("IndexSizeError".to_string());
        }
        // The edit is written into the owning sheet's source too
        // (`dom/cssom_sheets.rs`), so an aggregate rebuild keeps it.
        if let Some((slot, local)) = self.aggregate_rule_owner(rule_index, true) {
            return self.edit_style_sheet_slot(slot, |sheet, offsets| sheet.insert_author_rule(css_text, local + offsets.cssom),
                Result::is_ok).unwrap_or_else(|| Err("IndexSizeError".to_string())).map(|_| rule_index);
        }
        let inserted = self.stylesheet.insert_author_rule(css_text, rule_index)?;
        self.style_dirty = true;
        Ok(inserted)
    }

    /// `CSSStyleRule.selectorText` setter on a rule of the aggregate document
    /// stylesheet; `false` when nothing changed (invalid list, not a style rule).
    pub fn set_style_sheet_rule_selector_text(&mut self, sheet_index: usize, rule_index: usize, text: &str) -> bool {
        if sheet_index != 0 {
            return false;
        }
        if let Some((slot, local)) = self.aggregate_rule_owner(rule_index, false) {
            return self.edit_style_sheet_slot(slot, |sheet, offsets| sheet.set_style_rule_selector_text(local + offsets.cssom, text),
                |changed| *changed).unwrap_or(false);
        }
        let changed = self.stylesheet.set_style_rule_selector_text(rule_index, text);
        if changed {
            self.style_dirty = true;
        }
        changed
    }

    /// `CSSStyleRule.style.getPropertyValue()`/`getPropertyPriority()` on a
    /// rule of the aggregate document stylesheet.
    pub fn style_sheet_rule_property(&self, sheet_index: usize, rule_index: usize, name: &str) -> Option<(String, bool)> {
        if sheet_index != 0 {
            return None;
        }
        self.stylesheet.style_rule_property(rule_index, name)
    }

    /// `CSSStyleRule.style.setProperty()` on a rule of the aggregate document
    /// stylesheet; `false` when nothing changed (invalid value or priority,
    /// not a style rule).
    pub fn set_style_sheet_rule_property(&mut self, sheet_index: usize, rule_index: usize, name: &str, value: &str,
        priority: &str) -> bool {
        if sheet_index != 0 {
            return false;
        }
        if let Some((slot, local)) = self.aggregate_rule_owner(rule_index, false) {
            return self.edit_style_sheet_slot(slot, |sheet, offsets|
                sheet.set_style_rule_property(local + offsets.cssom, name, value, priority), |changed| *changed).unwrap_or(false);
        }
        let changed = self.stylesheet.set_style_rule_property(rule_index, name, value, priority);
        if changed {
            self.style_dirty = true;
        }
        changed
    }

    /// `CSSStyleRule.style.removeProperty()` on a rule of the aggregate
    /// document stylesheet: the removed value, or `None`.
    pub fn remove_style_sheet_rule_property(&mut self, sheet_index: usize, rule_index: usize, name: &str) -> Option<String> {
        if sheet_index != 0 {
            return None;
        }
        if let Some((slot, local)) = self.aggregate_rule_owner(rule_index, false) {
            return self.edit_style_sheet_slot(slot, |sheet, offsets| sheet.remove_style_rule_property(local + offsets.cssom, name),
                Option::is_some).flatten();
        }
        let removed = self.stylesheet.remove_style_rule_property(rule_index, name)?;
        self.style_dirty = true;
        Some(removed)
    }

    /// Delete one CSS rule from the aggregate document stylesheet.
    pub fn delete_style_sheet_rule(
        &mut self,
        sheet_index: usize,
        rule_index: usize,
    ) -> Result<(), String> {
        if sheet_index != 0 {
            return Err("IndexSizeError".to_string());
        }
        if let Some((slot, local)) = self.aggregate_rule_owner(rule_index, false) {
            return self.edit_style_sheet_slot(slot, |sheet, offsets| sheet.delete_rule(local + offsets.cssom), Result::is_ok)
                .unwrap_or_else(|| Err("IndexSizeError".to_string()));
        }
        self.stylesheet.delete_rule(rule_index)?;
        self.style_dirty = true;
        Ok(())
    }

    // ── Layout queries ──

    /// The box carrying `id`'s layout geometry: a slotted node's projected
    /// copy, else the node itself (light or shadow tree).
    pub(crate) fn layout_box_node(&self, id: u32) -> Option<&WebCore> {
        let node = self.get_node(id).or_else(|| self.find_webcore(id))?;
        Some(self.projected_render_copy(id).unwrap_or(node))
    }

    fn raw_border_rect_document(&self, id: u32) -> Option<Rect> {
        Some(self.layout_box_node(id)?.layout.border_rect)
    }

    fn raw_padding_rect_document(&self, id: u32) -> Option<Rect> {
        Some(self.layout_box_node(id)?.layout.padding_rect)
    }

    fn bounding_border_rect_document(&self, id: u32) -> Option<Rect> {
        // `get_node` walks the LIGHT tree only. A shadow node is a real box
        // with a real rect — it is just not reachable from `root.children` —
        // so the shadow-aware lookup is the fallback rather than a second
        // answer for the same node.
        let node = self.layout_box_node(id)?;
        let rect = node.layout.border_rect;
        // CSSOM View §scroll-an-element-into-view: the element's bounding
        // border box is what `getBoundingClientRect()` returns, so every
        // transform on the chain counts (ancestors', the individual
        // `translate`/`rotate`/`scale` properties, running transform
        // animations and css-transforms-2 3D projection), not only the
        // element's own `transform`. The scroll loop below works in
        // unscrolled layout coordinates, so the client bounds are shifted
        // by how far scrolling alone moves the layout box.
        let mut current = id;
        let mut transformed = false;
        let mut sticky = false;
        while current != 0 && !crate::dom::events::is_document_target(current) {
            let Some(chain_node) = self.get_node(current).or_else(|| self.find_webcore(current)) else { break; };
            transformed |= (chain_node.transform_applies()
                    && (chain_node.style.has_transform() || chain_node.style.has_offset_path()))
                || crate::renderer::transform_3d::style_may_render_3d(&chain_node.style)
                || self.animation_overrides.get(&chain_node.node_id).is_some_and(|samples| samples.iter()
                    .any(|(property, _)| crate::types::animation_runtime::animation_property_is_transform(property)));
            sticky |= chain_node.style.box_.position == Position::Sticky;
            current = self.scroll_into_view_parent(current);
        }
        if !transformed {
            return Some(rect);
        }
        let bounds = self.get_bounding_client_rect(id)?;
        let sticky_offsets = if sticky { self.client_rect_sticky_offsets(id) } else { Vec::new() };
        let mut sticky_offsets = sticky_offsets.iter().rev().peekable();
        let mut current = id;
        let nodes = std::iter::from_fn(|| {
            if current == 0 || crate::dom::events::is_document_target(current) { return None; }
            let node = self.get_node(current).or_else(|| self.find_webcore(current))?;
            current = self.scroll_into_view_parent(current);
            Some(node)
        });
        let (flat, _) = self.client_rect_homography_nodes(nodes, |node| {
            if sticky_offsets.peek().is_some_and(|(id, _)| *id == node.node_id) {
                sticky_offsets.next().map(|(_, offset)| *offset)
            } else { None }
        }, |_| Some(crate::renderer::transform_3d::HOMOGRAPHY_IDENTITY), None);
        let Some(flat) = flat else { return Some(rect); };
        let dx = rect.x - (flat[0] * rect.x + flat[1] * rect.y + flat[2]);
        let dy = rect.y - (flat[3] * rect.x + flat[4] * rect.y + flat[5]);
        Some(Rect::new(bounds.x + dx, bounds.y + dy, bounds.w, bounds.h))
    }

    fn svg_client_box_suppressed(&self, id: u32) -> bool {
        const NEVER_RENDERED: &[&str] = &["defs", "symbol", "clipPath", "mask", "marker", "pattern",
            "linearGradient", "radialGradient", "filter", "metadata", "title", "desc"];
        self.get_node(id).or_else(|| self.find_webcore(id))
            .is_some_and(|node| node.used_display() == crate::types::Display::None)
            || self.tag_name(id).is_some_and(|tag|
                NEVER_RENDERED.iter().any(|name| tag.eq_ignore_ascii_case(name)))
    }

    /// Get the bounding rect of a node (border box in viewport coordinates).
    /// The client rectangle of an element inside an `<svg>`: its stroke-less
    /// object bounding box (as Chrome reports it), mapped through the
    /// transforms and nested viewBoxes up to the nearest laid-out `<svg>`,
    /// that root's viewBox, and the root box's own client transform.
    /// `Some(None)` means an SVG element with no client boxes. `None` leaves
    /// the ordinary CSS layout path responsible for the rectangle.
    fn svg_element_client_rect(&self, id: u32) -> Option<Option<Rect>> {
        let namespace = self.arena.try_get(NodeId(id)).map(|node| node.namespaces.namespace())
            .or_else(|| self.find_webcore(id).map(|node| node.namespaces.namespace()))?;
        if *namespace != crate::types::Namespace::Svg { return None; }
        if self.svg_client_box_suppressed(id) { return Some(None); }
        if self.tag_name(id).is_some_and(|tag| tag.eq_ignore_ascii_case("svg")) && self.get_node(id)
            .is_some_and(|node| node.layout.border_rect.w > 0.0 || node.layout.border_rect.h > 0.0) { return None; }
        let mut chain = vec![id];
        let mut current = id;
        let root = loop {
            let parent = self.parent_element(current)?;
            // HTML inside <foreignObject> is laid out normally.
            if self.tag_name(parent).is_some_and(|tag| tag.eq_ignore_ascii_case("foreignObject")) { return None; }
            if self.svg_client_box_suppressed(parent) { return Some(None); }
            if self.tag_name(parent).is_some_and(|tag| tag.eq_ignore_ascii_case("svg"))
                && self.get_node(parent).is_some_and(|node| node.layout.border_rect.w > 0.0 || node.layout.border_rect.h > 0.0)
            {
                break parent;
            }
            chain.push(parent);
            current = parent;
        };
        let svg = self.get_node(root)?;
        let geometry = svg.svg_document.as_deref().and_then(|svg| svg.projected_text_geometry.as_deref());
        let local = self.svg_local_bounds(id, geometry)?;
        let mut user = tiny_skia::Transform::identity();
        // Ancestors only, outermost first: the element's own transform is in `local`.
        for &node in chain[1..].iter().rev() {
            user = user.pre_concat(self.svg_own_transform(node));
            if self.tag_name(node).is_some_and(|tag| tag.eq_ignore_ascii_case("svg"))
                && let Some(view_box) = self.svg_nested_view_box_transform(node)
            {
                user = user.pre_concat(view_box);
            }
        }
        let content = svg.layout.content_rect;
        let view_box = crate::svg::geometry::parse_view_box(self.get_attribute(root, "viewBox").as_deref())
            .map_or(tiny_skia::Transform::identity(), |view_box| crate::svg::paint::view_box_transform(view_box,
                content.w, content.h, crate::svg::geometry::parse_preserve_aspect_ratio(
                    self.get_attribute(root, "preserveAspectRatio").as_deref())));
        let full = tiny_skia::Transform::from_translate(content.x, content.y).pre_concat(view_box).pre_concat(user);
        let rect = svg_map_bounds(local, full);
        Some(Some(crate::types::transformed_rect(rect, self.client_rect_transform(root)?)))
    }

    /// An SVG element's own local transform, as painting applies it: its
    /// CSS `transform`/`translate`/`rotate`/`scale` about `transform-origin`
    /// in its `transform-box`, else its `transform` attribute (a nested
    /// `<svg>` keeps its attribute and x/y offset). Viewport units resolve
    /// against the page viewport.
    fn svg_own_transform(&self, id: u32) -> tiny_skia::Transform {
        self.svg_own_transform_with_bounds(id, None)
    }

    /// [`Self::svg_own_transform`] given the element's already computed
    /// untransformed bounds, so a `fill-box` subtree is not walked twice per
    /// level.
    fn svg_own_transform_with_bounds(&self, id: u32, known: Option<Rect>) -> tiny_skia::Transform {
        self.svg_own_transform_styled(id, known, None)
    }

    /// [`Self::svg_own_transform_with_bounds`] with the CSS transform taken
    /// from `style` when given (a `<use>` instance element's style, which
    /// the painter transforms it by), else from the element's own.
    fn svg_own_transform_styled(&self, id: u32, known: Option<Rect>, style: Option<&crate::types::ComputedStyle>)
        -> tiny_skia::Transform {
        let attribute = self.get_attribute(id, "transform")
            .and_then(|value| crate::svg::path::parse_transform_list(&value));
        if self.tag_name(id).is_some_and(|tag| tag.eq_ignore_ascii_case("svg")) {
            let (x, y) = (self.svg_length(id, "x"), self.svg_length(id, "y"));
            // The element's transform surrounds its viewport placement.
            return attribute.unwrap_or_default().pre_translate(x, y);
        }
        let Some(node) = self.get_node(id) else { return attribute.unwrap_or_default() };
        let style = style.unwrap_or(node.style.as_ref());
        let effects = &style.effects;
        let declared = !effects.css_transform.ops.is_empty() || effects.transform_none;
        let origin_attribute = self.get_attribute(id, "transform-origin")
            .and_then(|value| crate::svg::paint::svg_transform_origin_attribute(&value));
        let css = declared || !effects.css_translate.ops.is_empty() || !effects.css_rotate.ops.is_empty()
            || !effects.css_scale.ops.is_empty() || style.rare().transform_origin.is_some()
            || effects.transform_box != "view-box";
        if !css && (attribute.is_none() || origin_attribute.is_none()) { return attribute.unwrap_or_default(); }
        let reference = match effects.transform_box.as_str() {
            keyword @ ("fill-box" | "content-box" | "stroke-box" | "border-box") => {
                let fill = known.or_else(|| self.svg_untransformed_bounds(id, None, false)).unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0));
                // A stroked shape's stroke box adds half its stroke width; a
                // non-scaling stroke has none (css-transforms-1, csswg#9640).
                let half = if matches!(keyword, "stroke-box" | "border-box") && !style.rare().svg_non_scaling_stroke
                    && (style.svg_stroke.is_some() || style.rare().svg_stroke_paint.is_some()) {
                    style.rare().svg_stroke_width.as_ref().map_or(1.0, |width|
                        width.resolve_vp(style.font_size_px(16.0, self.root_font_px()), 0.0, self.root_font_px(),
                            self.viewport_w, self.viewport_h)).max(0.0) / 2.0
                } else { 0.0 };
                Rect::new(fill.x - half, fill.y - half, fill.w + 2.0 * half, fill.h + 2.0 * half)
            }
            _ => {
                let (w, h) = self.svg_nearest_viewport_size(id);
                Rect::new(0.0, 0.0, w, h)
            }
        };
        let root_font_px = self.root_font_px();
        let ctx = crate::types::TransformCtx {
            font_px: style.font_size_px(root_font_px, root_font_px),
            root_font_px,
            viewport_w: self.viewport_w,
            viewport_h: self.viewport_h,
        };
        crate::svg::paint::svg_css_local_matrix(style, (!declared).then_some(attribute).flatten(),
            origin_attribute.as_ref(), reference, &ctx)
    }

    /// SVG 2 §8.1 hit testing: the topmost shape (or `<text>` box) of a
    /// laid-out inline `<svg>` under the client point, through the same
    /// transforms `getBoundingClientRect` uses (viewBox, CSS or attribute
    /// transforms, the root box's own client transform). `pointer-events`
    /// `visiblePainted` (initial) hits a painted fill or stroke, the
    /// `fill`/`stroke`/`painted`/`visible*` values their geometry, `all`
    /// both, `none` nothing; a `<use>` reports itself; a `clip-path: url()`
    /// cuts the region. Markers take no hits, as in Chrome 155.
    pub(crate) fn svg_descendant_at(&self, svg: u32, client: (f32, f32), retain_instance: bool)
        -> Option<PointerHit> {
        if !self.tag_name(svg).is_some_and(|tag| tag.eq_ignore_ascii_case("svg")) { return None; }
        let node = self.get_node(svg)?;
        if node.layout.border_rect.w <= 0.0 && node.layout.border_rect.h <= 0.0 { return None; }
        let base = self.svg_root_user_space(svg)?;
        let mut hit = None;
        self.svg_hit_walk(svg, base, client, &mut |target| hit = Some(target),
            &mut Vec::new(), None, retain_instance, None);
        hit
    }

    fn ordered_svg_descendants_at<'a>(&'a self, svg: u32, client: (f32, f32),
        context: &crate::layout::hit_test::HitTestContext<'a>) -> Vec<u32> {
        let Some(base) = self.svg_root_user_space(svg) else { return Vec::new() };
        let mut ids = Vec::new();
        self.svg_hit_walk(svg, base, client, &mut |target| ids.push(target.target),
            &mut Vec::new(), None, false, Some(context));
        ids.reverse();
        ids
    }

    /// The matrix from a laid-out inline `<svg>` root's user space to client
    /// coordinates: the root box's client transform, its content origin and
    /// its viewBox.
    fn svg_root_user_space(&self, svg: u32) -> Option<tiny_skia::Transform> {
        let node = self.get_node(svg)?;
        let content = node.layout.content_rect;
        let view_box = crate::svg::geometry::parse_view_box(self.get_attribute(svg, "viewBox").as_deref())
            .map_or(tiny_skia::Transform::identity(), |view_box| crate::svg::paint::view_box_transform(view_box,
                content.w, content.h, crate::svg::geometry::parse_preserve_aspect_ratio(
                    self.get_attribute(svg, "preserveAspectRatio").as_deref())));
        Some(self.client_rect_transform(svg)?
            .pre_concat(tiny_skia::Transform::from_translate(content.x, content.y)).pre_concat(view_box))
    }

    /// Maps a nested SVG's viewBox user space into its viewport at (0, 0).
    /// The caller has already applied the element's transform and viewport
    /// origin in its parent's user space (SVG 2 §8.2).
    fn svg_nested_view_box_transform(&self, id: u32) -> Option<tiny_skia::Transform> {
        let view_box = crate::svg::geometry::parse_view_box(self.get_attribute(id, "viewBox").as_deref())?;
        let (w, h) = self.svg_nested_viewport_extent(id, self.svg_nearest_viewport_size(id));
        let aspect = crate::svg::geometry::parse_preserve_aspect_ratio(
            self.get_attribute(id, "preserveAspectRatio").as_deref());
        Some(crate::svg::paint::view_box_transform(view_box, w, h, aspect))
    }

    /// SVG 2 §12.4: the matrix from a laid-out foreignObject's subtree
    /// (document space, its border box at the svg's content origin:
    /// `layout::foreign_object`) to client coordinates, given the matrix
    /// `user` from its parent's user space to client coordinates: its own
    /// transform, its `x`/`y`, and the subtree's origin.
    fn foreign_object_subtree_matrix(&self, fo: u32, user: tiny_skia::Transform) -> Option<tiny_skia::Transform> {
        let node = self.get_node(fo)?;
        Some(user.pre_concat(self.svg_own_transform_styled(fo, None, None))
            .pre_concat(tiny_skia::Transform::from_translate(self.svg_length(fo, "x"), self.svg_length(fo, "y")))
            .pre_concat(tiny_skia::Transform::from_translate(-node.layout.border_rect.x, -node.layout.border_rect.y)))
    }

    /// [`Self::foreign_object_subtree_matrix`] from the element alone: the
    /// user space of its parent, walked down from the nearest inline `<svg>`
    /// root through every SVG ancestor's transform and nested viewBox, as
    /// `svg_hit_walk` maps it. Shared by `getBoundingClientRect` and hit
    /// testing so the two cannot drift.
    pub(crate) fn foreign_object_client_matrix(&self, fo: u32) -> Option<tiny_skia::Transform> {
        let mut chain = Vec::new();
        let mut current = self.parent_element(fo)?;
        // The nearest `<svg>` laid out as a box: a document root, or one
        // nested in a foreignObject's content (an HTML parent, or the
        // foreignObject itself).
        let root = loop {
            let node = self.get_node(current)?;
            if node.tag == "svg" && (node.svg_document.is_some() || self.parent_element(current)
                .and_then(|parent| self.get_node(parent))
                .is_some_and(|parent| *parent.namespaces.namespace() == crate::types::Namespace::Html
                    || crate::layout::foreign_object::is_foreign_object(parent)))
            {
                break current;
            }
            chain.push(current);
            current = self.parent_element(current)?;
        };
        let mut user = self.svg_root_user_space(root)?;
        for id in chain.into_iter().rev() {
            user = user.pre_concat(self.svg_own_transform_styled(id, None, None));
            if self.tag_name(id).is_some_and(|tag| tag.eq_ignore_ascii_case("svg"))
                && let Some(view_box) = self.svg_nested_view_box_transform(id)
            {
                user = user.pre_concat(view_box);
            }
        }
        self.foreign_object_subtree_matrix(fo, user)
    }

    /// The element under `client` inside a laid-out foreignObject whose
    /// subtree maps to client coordinates through `matrix`: the point is
    /// mapped back and hit-tested in the subtree, clipped to the
    /// foreignObject's box unless it overflows visibly.
    fn foreign_object_hit(&self, fo: u32, matrix: tiny_skia::Transform, client: (f32, f32),
        retain_instance: bool) -> Option<PointerHit> {
        let node = self.get_node(fo)?;
        let point = Self::foreign_object_hit_point(node, matrix, client)?;
        let target = {
            let _scope = crate::layout::foreign_object::ForeignObjectScope::enter();
            crate::layout::hit_test::pointer_target_scrolled_with_context(node, point, (0.0, 0.0), 0, None)?
        };
        // An `<svg>` nested in the content uses its own CTM.
        Some(self.svg_descendant_at(target, client, retain_instance)
            .unwrap_or_else(|| PointerHit::element(target)))
    }

    fn foreign_object_hit_point(node: &WebCore, matrix: tiny_skia::Transform, client: (f32, f32))
        -> Option<(f32, f32)> {
        use crate::renderer::raster_guard::CheckedInvert;
        let inverse = matrix.checked_invert()?;
        let mut point = tiny_skia::Point::from_xy(client.0, client.1);
        inverse.map_points(std::slice::from_mut(&mut point));
        if !point.x.is_finite() || !point.y.is_finite() { return None; }
        let border = node.layout.border_rect;
        let (overflow_x, overflow_y) = node.used_overflow();
        let inside_x = point.x >= border.x && point.x < border.right();
        let inside_y = point.y >= border.y && point.y < border.bottom();
        if (overflow_x != crate::types::Overflow::Visible && !inside_x)
            || (overflow_y != crate::types::Overflow::Visible && !inside_y)
        {
            return None;
        }
        Some((point.x, point.y))
    }

    fn ordered_foreign_object_hits<'a>(&'a self, node: &'a WebCore, matrix: tiny_skia::Transform, client: (f32, f32),
        context: &crate::layout::hit_test::HitTestContext<'a>, active_uses: &mut Vec<SvgUseStep>,
        visit: &mut impl FnMut(PointerHit)) {
        let Some(point) = Self::foreign_object_hit_point(node, matrix, client) else { return };
        let _scope = crate::layout::foreign_object::ForeignObjectScope::enter();
        let hits = crate::layout::hit_test::ordered_boxes_at(node, point, point, context);
        for hit in hits.into_iter().rev() {
            if hit.emit_owner {
                visit(svg_pointer_hit(hit.owner, active_uses, false));
            }
            if hit.svg_container && let Some(base) = self.svg_root_user_space(hit.owner)
            {
                self.svg_hit_walk(hit.owner, base, client, visit, active_uses, None, false, Some(context));
            }
        }
    }

    /// Visits eligible SVG content under `parent` in paint order. The walk
    /// is iterative, so nesting depth
    /// costs heap, not stack. Recursion happens only through `<use>`, and
    /// `active_uses` holds the crossed `<use>` instances: a target already
    /// being walked, or one that contains its `<use>`, is a circular
    /// reference (SVG 2 §5.6.2) and takes no hits. Inside a `<use>`,
    /// `instance` is its styled shadow tree (`svg::instance`, from the last
    /// paint): instance elements hit with their instance styles, the ones
    /// the painter painted.
    fn svg_hit_walk<'a>(&'a self, parent: u32, matrix: tiny_skia::Transform, client: (f32, f32),
        visit: &mut impl FnMut(PointerHit), active_uses: &mut Vec<SvgUseStep>, instance: Option<&InstanceTree>,
        retain_instance: bool, ordered: Option<&crate::layout::hit_test::HitTestContext<'a>>) {
        const SKIPPED: &[&str] = &["defs", "symbol", "clippath", "mask", "marker", "pattern", "lineargradient",
            "radialgradient", "filter", "metadata", "title", "desc", "style", "script"];
        let mut pending: Vec<(u32, tiny_skia::Transform)> =
            self.children(parent).into_iter().rev().map(|child| (child, matrix)).collect();
        while let Some((child, matrix)) = pending.pop() {
            let Some(tag) = self.tag_name(child).map(str::to_ascii_lowercase) else { continue };
            if SKIPPED.contains(&tag.as_str()) { continue; }
            let Some(node) = self.get_node(child) else { continue };
            let style = instance.and_then(|tree| tree.style_of(child)).unwrap_or(node.style.as_ref());
            if matches!(style.box_.display, crate::types::Display::None) { continue; }
            let mut local = matrix.pre_concat(self.svg_own_transform_styled(child, None,
                instance.and_then(|tree| tree.style_of(child))));
            if tag == "svg" {
                // Check the nested viewport before viewBox scales its user space.
                let (width, height) = self.svg_nested_viewport_extent(child, self.svg_nearest_viewport_size(child));
                if width <= 0.0 || height <= 0.0 { continue; }
                if (style.box_.overflow_x != crate::types::Overflow::Visible
                    || style.box_.overflow_y != crate::types::Overflow::Visible)
                    && !tiny_skia::Rect::from_xywh(0.0, 0.0, width, height)
                        .is_some_and(|bounds| svg_box_covers(bounds, local, client))
                {
                    continue;
                }
                if let Some(view_box) = self.svg_nested_view_box_transform(child) {
                    local = local.pre_concat(view_box);
                }
            }
            // Clipped-away regions take no hits (css-masking-1 §5.1).
            if !self.svg_clip_admits(child, style, local, client) { continue; }
            if matches!(tag.as_str(), "g" | "a" | "svg" | "switch") {
                // Container hit areas sit behind their painted descendants.
                if style.text.pointer_events == crate::types::PointerEvents::BoundingBox
                    && crate::svg::paint::element_object_bbox(self, child)
                        .is_some_and(|bounds| svg_box_covers(bounds, local, client))
                {
                    visit(svg_pointer_hit(child, active_uses, retain_instance));
                }
                pending.extend(self.children(child).into_iter().rev().map(|grandchild| (grandchild, local)));
                continue;
            }
            // A foreignObject's laid-out content (SVG 2 §12.4), through the
            // same mapping as its client rects.
            if tag == "foreignobject" {
                let Some(subtree) = self.foreign_object_subtree_matrix(child, matrix) else { continue };
                if let Some(context) = ordered {
                    self.ordered_foreign_object_hits(node, subtree, client, context, active_uses, visit);
                } else if let Some(mut target) = self.foreign_object_hit(child, subtree, client, retain_instance) {
                    if let Some(first) = active_uses.first() {
                        if let Some(inner) = &mut target.svg_use {
                            inner.steps.splice(..0, active_uses.iter().copied());
                            target.target = first.host;
                        } else {
                            target = svg_pointer_hit(target.target, active_uses, retain_instance);
                        }
                    }
                    visit(target);
                }
                continue;
            }
            if tag == "use" {
                self.svg_hit_use(child, local, client, visit, active_uses, instance, retain_instance, ordered);
                continue;
            }
            if self.svg_hit_shape(child, &tag, local, client, Some(style)) {
                visit(svg_pointer_hit(child, active_uses, retain_instance));
            }
            if tag == "text" && active_uses.is_empty()
                && style.text.pointer_events == crate::types::PointerEvents::BoundingBox
            {
                self.svg_hit_positioned_spans(child, local, client, visit);
            }
        }
    }

    /// Resolve the same-document reference used by SVG input hit testing.
    pub(crate) fn svg_hit_use_target(&self, host: u32) -> Option<u32> {
        let href = self.get_attribute(host, "href").or_else(|| self.get_attribute(host, "xlink:href"))?;
        let fragment = href.trim().strip_prefix('#')?;
        let target = self.get_element_by_id(fragment)
            .or_else(|| self.get_element_by_id(&crate::svg::paint::decode_fragment(fragment)))?;
        (!self.svg_is_inclusive_ancestor(target, host)).then_some(target)
    }

    fn svg_hit_use<'a>(&'a self, host: u32, matrix: tiny_skia::Transform, client: (f32, f32),
        visit: &mut impl FnMut(PointerHit), active_uses: &mut Vec<SvgUseStep>, instance: Option<&InstanceTree>,
        retain_instance: bool, ordered: Option<&crate::layout::hit_test::HitTestContext<'a>>) {
        let Some(target) = self.svg_hit_use_target(host) else { return; };
        if active_uses.iter().any(|step| step.root == target) { return; }
        let Some(tag) = self.tag_name(target).map(str::to_ascii_lowercase) else { return; };
        let host_style = instance.and_then(|tree| tree.style_of(host));
        let pointer = host_style.or_else(|| self.get_node(host).map(|node| node.style.as_ref()))
            .map(|style| style.text.pointer_events);
        if pointer == Some(crate::types::PointerEvents::BoundingBox)
            && crate::svg::paint::element_object_bbox(self, host)
                .is_some_and(|bounds| svg_box_covers(bounds, matrix, client))
        {
            visit(svg_pointer_hit(host, active_uses, retain_instance));
        }
        let mut placed = matrix.pre_concat(tiny_skia::Transform::from_translate(
            self.svg_length_styled(host, "x", host_style), self.svg_length_styled(host, "y", host_style)));
        let tree = if instance.is_some() {
            host_style.and_then(|style| style.rare().use_instance.as_ref())
                .and_then(|paint| paint.tree.as_deref())
        } else {
            self.use_instance_cache.trees.tree_for(host).map(AsRef::as_ref)
        };
        let target_style = tree.and_then(|tree| tree.style_of(target));
        // The viewport placement of symbol and svg instance roots is handled
        // separately from an ordinary referenced element's own transform.
        if !matches!(tag.as_str(), "symbol" | "svg") {
            placed = placed.pre_concat(self.svg_own_transform_styled(target, None, target_style));
        }
        active_uses.push(SvgUseStep { host, root: target });
        match tag.as_str() {
            "g" | "symbol" | "svg" | "a" =>
                self.svg_hit_walk(target, placed, client, visit, active_uses, tree, retain_instance, ordered),
            "use" => self.svg_hit_use(target, placed, client, visit, active_uses, tree, retain_instance, ordered),
            _ if self.svg_hit_shape(target, &tag, placed, client, target_style) =>
                visit(svg_pointer_hit(target, active_uses, retain_instance)),
            _ => {}
        }
        active_uses.pop();
    }

    /// Projected span boxes use the enclosing text's user coordinates.
    fn svg_hit_positioned_spans(&self, text: u32, local: tiny_skia::Transform, client: (f32, f32),
        visit: &mut impl FnMut(PointerHit)) {
        let mut root = text;
        let geometry = loop {
            let Some(parent) = self.parent_element(root) else { return; };
            root = parent;
            if let Some(geometry) = self.get_node(root).and_then(|node| node.svg_document.as_deref())
                .and_then(|document| document.projected_text_geometry.as_deref())
            {
                break geometry;
            }
        };
        let mut pending: Vec<u32> = self.children(text).into_iter().rev().collect();
        while let Some(id) = pending.pop() {
            let Some(node) = self.get_node(id) else { continue; };
            if node.style.box_.display == crate::types::Display::None { continue; }
            if node.style.text.pointer_events == crate::types::PointerEvents::BoundingBox
                && geometry.get(&id).and_then(|bounds| bounds.cells.flatten())
                    .is_some_and(|bounds| svg_box_covers(bounds, local, client))
            {
                visit(PointerHit::element(id));
            }
            pending.extend(self.children(id).into_iter().rev());
        }
    }

    /// Whether the client point hits shape `id` (a basic shape, `<path>` or
    /// `<text>` box) drawn through `local`, per its `pointer-events`.
    fn svg_hit_shape(&self, child: u32, tag: &str, local: tiny_skia::Transform, client: (f32, f32),
        style: Option<&crate::types::ComputedStyle>) -> bool {
        use crate::types::PointerEvents as P;
        let Some(node) = self.get_node(child) else { return false };
        let style = style.unwrap_or(node.style.as_ref());
            let pointer = style.text.pointer_events;
            let visible = style.text.visibility;
            let (fill_geometry, stroke_geometry) = match pointer {
                P::None => return false,
                P::BoundingBox => {
                    let bounds = if matches!(tag, "text" | "image") {
                        crate::svg::paint::element_object_bbox(self, child)
                    } else {
                        self.svg_shape_path_styled(child, tag, Some(style)).and_then(|path| path.compute_tight_bounds())
                    };
                    return bounds.is_some_and(|bounds| svg_box_covers(bounds, local, client));
                }
                P::Auto | P::VisiblePainted | P::VisibleFill | P::VisibleStroke | P::Visible if !visible => return false,
                P::Auto | P::VisiblePainted | P::Painted => (style.svg_fill.is_some() || style.rare().svg_fill_paint.is_some(),
                    style.svg_stroke.is_some() || style.rare().svg_stroke_paint.is_some()),
                P::VisibleFill | P::Fill => (true, false),
                P::VisibleStroke | P::Stroke => (false, true),
                P::Visible | P::All => (true, true),
            };
            let path = if tag == "text" {
                node.layout.svg_text_box().and_then(|text| tiny_skia::Rect::from_xywh(text.x, text.y, text.w, text.h))
                    .map(tiny_skia::PathBuilder::from_rect)
            } else { self.svg_shape_path_styled(child, tag, Some(style)) };
            let Some(path) = path else { return false };
            let even_odd = self.get_attribute(child, "fill-rule").is_some_and(|rule| rule.trim() == "evenodd");
            let covers = |path: &tiny_skia::Path, rule: tiny_skia::FillRule| svg_path_covers(path, rule, local, client);
            let fill_rule = if even_odd { tiny_skia::FillRule::EvenOdd } else { tiny_skia::FillRule::Winding };
            let mut inside = fill_geometry && covers(&path, fill_rule);
            if !inside && stroke_geometry && tag != "text" {
                let root_font_px = self.root_font_px();
                let width = style.rare().svg_stroke_width.as_ref().map_or(1.0, |width| width.resolve_vp(
                    style.font_size_px(root_font_px, root_font_px), 0.0, root_font_px, self.viewport_w, self.viewport_h));
                if width > 0.0 && let Some(stroked) = path.stroke(&tiny_skia::Stroke { width, ..Default::default() }, 1.0) {
                    inside = covers(&stroked, tiny_skia::FillRule::Winding);
                }
            }
            inside
    }

    /// Whether an SVG element's `clip-path: url(#clip)` keeps the client
    /// point: the union of the `<clipPath>`'s shapes, in user space or
    /// `objectBoundingBox` units, through the clipPath's and the shapes'
    /// transforms. Other clip-path values admit every point.
    fn svg_clip_admits(&self, id: u32, style: &crate::types::ComputedStyle, local: tiny_skia::Transform,
        client: (f32, f32)) -> bool {
        let source = style.effects.clip_path.source.as_deref().map(str::to_string)
            .or_else(|| self.get_attribute(id, "clip-path"));
        let Some(clip) = source.as_deref().map(str::trim)
            .and_then(|value| value.strip_prefix("url(")).and_then(|value| value.strip_suffix(')'))
            .map(|value| value.trim().trim_matches(|c| c == '"' || c == '\''))
            .and_then(|value| value.strip_prefix('#')).and_then(|clip| self.get_element_by_id(clip))
            .filter(|clip| self.tag_name(*clip).is_some_and(|tag| tag.eq_ignore_ascii_case("clipPath")))
        else { return true };
        let mut matrix = local;
        if self.get_attribute(clip, "clipPathUnits").is_some_and(|units| units.trim() == "objectBoundingBox") {
            let Some(bounds) = self.svg_untransformed_bounds(id, None, false) else { return false };
            matrix = matrix.pre_translate(bounds.x, bounds.y).pre_scale(bounds.w, bounds.h);
        }
        matrix = matrix.pre_concat(self.svg_own_transform(clip));
        self.children(clip).into_iter().any(|shape| {
            let Some(tag) = self.tag_name(shape).map(str::to_ascii_lowercase) else { return false };
            let rule = if self.get_attribute(shape, "clip-rule").is_some_and(|rule| rule.trim() == "evenodd") {
                tiny_skia::FillRule::EvenOdd } else { tiny_skia::FillRule::Winding };
            self.svg_shape_path(shape, &tag).is_some_and(|path|
                svg_path_covers(&path, rule, matrix.pre_concat(self.svg_own_transform(shape)), client))
        })
    }

    /// A basic shape's or `<path>`'s geometry in its user space.
    fn svg_shape_path(&self, id: u32, tag: &str) -> Option<tiny_skia::Path> {
        self.svg_shape_path_styled(id, tag, None)
    }

    /// [`Self::svg_shape_path`] with `em` lengths from `style` when given.
    fn svg_shape_path_styled(&self, id: u32, tag: &str, style: Option<&crate::types::ComputedStyle>)
        -> Option<tiny_skia::Path> {
        let length = |name: &str| self.svg_length_styled(id, name, style);
        match tag {
            "rect" => {
                let (width, height) = self.svg_rect_hit_dimensions(id, style);
                if width <= 0.0 || height <= 0.0 { return None; }
                tiny_skia::Rect::from_xywh(length("x"), length("y"), width, height)
                    .map(tiny_skia::PathBuilder::from_rect)
            }
            "image" => tiny_skia::Rect::from_xywh(length("x"), length("y"), length("width"), length("height"))
                .map(tiny_skia::PathBuilder::from_rect),
            "circle" => tiny_skia::PathBuilder::from_circle(length("cx"), length("cy"), length("r")),
            "ellipse" => tiny_skia::Rect::from_xywh(length("cx") - length("rx"), length("cy") - length("ry"),
                2.0 * length("rx"), 2.0 * length("ry")).and_then(tiny_skia::PathBuilder::from_oval),
            "line" | "polyline" | "polygon" => {
                let points: Vec<f32> = if tag == "line" { vec![length("x1"), length("y1"), length("x2"), length("y2")] }
                    else { crate::svg::path::number_list(&self.get_attribute(id, "points").unwrap_or_default()) };
                let mut builder = tiny_skia::PathBuilder::new();
                for (index, pair) in points.chunks_exact(2).enumerate() {
                    if index == 0 { builder.move_to(pair[0], pair[1]); } else { builder.line_to(pair[0], pair[1]); }
                }
                if tag == "polygon" { builder.close(); }
                builder.finish()
            }
            "path" => crate::svg::path::parse_path_data(&self.get_attribute(id, "d")?),
            _ => None,
        }
    }

    /// A rectangle's SVG 2 sizing uses the cascaded width and height.
    /// Read the instance style supplied by the hit walk when one was painted.
    fn svg_rect_hit_dimensions(&self, id: u32, style: Option<&crate::types::ComputedStyle>) -> (f32, f32) {
        let style = style.or_else(|| self.get_node(id).map(|node| node.style.as_ref()));
        let xml = |name| self.svg_length_styled(id, name, style);
        let Some(style) = style.filter(|style| !style.box_.width.is_auto() || !style.box_.height.is_auto())
            else { return (xml("width"), xml("height")); };
        let (width, height) = self.svg_nearest_viewport_size(id);
        let zoom = crate::css::zoom::effective(style).max(f32::MIN_POSITIVE);
        let root_font = self.root_font_px();
        let font = style.font_size_px(root_font, root_font) / zoom;
        let resolve = |name, length: &crate::types::CssLength, basis| {
            if length.is_auto() { return xml(name); }
            let value = if zoom == 1.0 {
                length.resolve_vp(font, basis, root_font, width, height)
            } else {
                let mut length = length.clone();
                crate::css::zoom::scale_length(&mut length, zoom.recip(), zoom.recip());
                length.resolve_vp(font, basis, root_font, width, height)
            };
            if value.is_finite() { value } else { xml(name) }
        };
        (resolve("width", &style.box_.width, width), resolve("height", &style.box_.height, height))
    }

    /// The size of the nearest ancestral SVG viewport in user units.
    /// Find a viewBox or laid-out root, then resolve intervening nested
    /// viewport sizes from the outside in (SVG 2 §§8.8–8.9).
    fn svg_nearest_viewport_size(&self, id: u32) -> (f32, f32) {
        let mut pending = Vec::new();
        let mut current = id;
        let viewport = loop {
            let Some(parent) = self.parent_element(current) else { break (0.0, 0.0) };
            current = parent;
            if !self.tag_name(parent).is_some_and(|tag| tag.eq_ignore_ascii_case("svg")) { continue; }
            if let Some(view_box) = crate::svg::geometry::parse_view_box(self.get_attribute(parent, "viewBox").as_deref()) {
                break (view_box.width, view_box.height);
            }
            if let Some(node) = self.get_node(parent).filter(|node| node.layout.border_rect.w > 0.0 || node.layout.border_rect.h > 0.0) {
                break (node.layout.content_rect.w, node.layout.content_rect.h);
            }
            pending.push(parent);
        };
        pending.into_iter().rev().fold(viewport, |outer, id| self.svg_nested_viewport_extent(id, outer))
    }

    /// The nested viewport's XML dimensions in its parent's user units
    /// (SVG 2 §7.8). An absent or invalid dimension uses the parent axis.
    fn svg_nested_viewport_extent(&self, id: u32, outer: (f32, f32)) -> (f32, f32) {
        let Some(node) = self.get_node(id) else { return outer };
        let style = &node.style;
        let root_font = self.root_font_px();
        let root_zoom = crate::css::zoom::effective(&self.root.style).max(f32::MIN_POSITIVE);
        let zoom = crate::css::zoom::effective(style).max(f32::MIN_POSITIVE);
        let font = style.font_size_px(root_font, root_font) / zoom;
        let resolve = |name: &str, basis: f32| {
            self.get_attribute(id, name)
                .filter(|value| !crate::svg::geometry::unitless_svg_var_coordinate(
                    value, &style.custom_props, self.cssom_quirks_mode()))
                .and_then(|value| crate::svg::geometry::resolve_svg_user_length(
                    &value, &style.custom_props, font, root_font / root_zoom, basis.max(1.0),
                    (self.viewport_w, self.viewport_h), Default::default))
                .unwrap_or(basis)
                .max(0.0)
        };
        (resolve("width", outer.0), resolve("height", outer.1))
    }

    fn svg_length(&self, id: u32, name: &str) -> f32 {
        self.svg_length_styled(id, name, None)
    }

    /// [`Self::svg_length`] with `em` from `style` when given (a `<use>`
    /// instance element's style, whose font size may differ from the
    /// original's).
    fn svg_length_styled(&self, id: u32, name: &str, style: Option<&crate::types::ComputedStyle>) -> f32 {
        use crate::svg::geometry::SvgLength;
        match self.get_attribute(id, name).and_then(|value| crate::svg::geometry::parse_svg_length(value.trim())) {
            Some(SvgLength::Number(value) | SvgLength::Px(value)) => value,
            // SVG 2 §8.9: percentages of the nearest viewport's width, height
            // or normalized diagonal, by the attribute's axis.
            Some(SvgLength::Percent(value)) => {
                let (w, h) = self.svg_nearest_viewport_size(id);
                let basis = match name {
                    "x" | "width" | "cx" | "rx" | "x1" | "x2" | "dx" => w,
                    "y" | "height" | "cy" | "ry" | "y1" | "y2" | "dy" => h,
                    _ => ((w * w + h * h) / 2.0).sqrt(),
                };
                value / 100.0 * basis
            }
            Some(SvgLength::Em(value)) => style.or_else(|| self.get_node(id).map(|node| node.style.as_ref()))
                .map_or(0.0, |style| {
                    let root = self.root_font_px();
                    value * style.font_size_px(root, root)
                }),
            Some(SvgLength::Rem(value)) => value * self.root_font_px(),
            _ => 0.0,
        }
    }

    /// Stroke-less bounds of an SVG element in its own user space (its own
    /// `transform` included); groups union their children.
    fn svg_local_bounds(&self, id: u32,
        geometry: Option<&crate::svg::tree::ProjectedTextGeometry>) -> Option<Rect> {
        let bounds = self.svg_untransformed_bounds(id, geometry, true)?;
        let transform = self.svg_own_transform_with_bounds(id, geometry.is_none().then_some(bounds));
        Some(svg_map_bounds(bounds, transform))
    }

    /// Whether `ancestor` is `node` or one of its ancestors.
    fn svg_is_inclusive_ancestor(&self, ancestor: u32, node: u32) -> bool {
        let mut current = Some(node);
        while let Some(id) = current {
            if id == ancestor { return true; }
            current = self.parent_element(id);
        }
        false
    }

    /// The object bounding box of an SVG element before its own transform.
    /// Groups union their children's transformed boxes in a post-order walk
    /// on the heap, so nesting depth costs no stack.
    fn svg_untransformed_bounds(&self, id: u32,
        geometry: Option<&crate::svg::tree::ProjectedTextGeometry>, client_only: bool) -> Option<Rect> {
        let leaf = |id| {
            if let Some(cells) = geometry.and_then(|geometry| geometry.get(&id)).and_then(|bounds| bounds.cells) {
                return cells.map(|cells| Rect::new(cells.x(), cells.y(), cells.width(), cells.height()));
            }
            self.svg_leaf_bounds(id)
        };
        let is_group = |id: u32| self.tag_name(id)
            .is_some_and(|tag| matches!(tag.to_ascii_lowercase().as_str(), "g" | "svg" | "a" | "switch"));
        if !is_group(id) { return leaf(id); }
        let mut bounds: std::collections::HashMap<u32, Option<Rect>> = std::collections::HashMap::new();
        let mut pending = vec![(id, false)];
        while let Some((node, children_done)) = pending.pop() {
            if !children_done && client_only && self.svg_client_box_suppressed(node) { continue; }
            if !is_group(node) {
                bounds.insert(node, leaf(node));
                continue;
            }
            let children = self.children(node);
            if !children_done {
                pending.push((node, true));
                pending.extend(children.into_iter().map(|child| (child, false)));
                continue;
            }
            let mut union: Option<Rect> = None;
            for child in children {
                let Some(rect) = bounds.remove(&child).flatten() else { continue; };
                let transform = self.svg_own_transform_with_bounds(child, geometry.is_none().then_some(rect));
                let rect = svg_map_bounds(rect, transform);
                union = Some(match union {
                    None => rect,
                    Some(previous) => {
                        let (x, y) = (previous.x.min(rect.x), previous.y.min(rect.y));
                        Rect::new(x, y, previous.right().max(rect.right()) - x, previous.bottom().max(rect.bottom()) - y)
                    }
                });
            }
            bounds.insert(node, union);
        }
        bounds.remove(&id).flatten()
    }

    /// The bounding box of a non-group SVG element before its own transform.
    fn svg_leaf_bounds(&self, id: u32) -> Option<Rect> {
        let tag = self.tag_name(id)?.to_ascii_lowercase();
        let length = |name: &str| self.svg_length(id, name);
        let bounds = match tag.as_str() {
            "rect" | "image" | "foreignobject" => Rect::new(length("x"), length("y"), length("width"), length("height")),
            "use" => {
                // SVG 2 §5.5.2: dimensions on a use element size a
                // referenced viewport. Its client box uses the instance's
                // painted geometry, like getBBox(), including use x/y.
                let instance = crate::svg::paint::element_object_bbox(self, id)?;
                Rect::new(instance.x(), instance.y(), instance.width(), instance.height())
            }
            "circle" => { let r = length("r"); Rect::new(length("cx") - r, length("cy") - r, 2.0 * r, 2.0 * r) }
            "ellipse" => { let (rx, ry) = (length("rx"), length("ry")); Rect::new(length("cx") - rx, length("cy") - ry, 2.0 * rx, 2.0 * ry) }
            "line" => {
                let (x1, y1, x2, y2) = (length("x1"), length("y1"), length("x2"), length("y2"));
                Rect::new(x1.min(x2), y1.min(y2), (x2 - x1).abs(), (y2 - y1).abs())
            }
            "polyline" | "polygon" => {
                let points = crate::svg::path::number_list(&self.get_attribute(id, "points").unwrap_or_default());
                let pairs: Vec<(f32, f32)> = points.chunks_exact(2).map(|pair| (pair[0], pair[1])).collect();
                let (x0, x1) = pairs.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), p| (lo.min(p.0), hi.max(p.0)));
                let (y0, y1) = pairs.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), p| (lo.min(p.1), hi.max(p.1)));
                if pairs.is_empty() { return None; }
                Rect::new(x0, y0, x1 - x0, y1 - y0)
            }
            "path" => {
                let path = crate::svg::path::parse_path_data(&self.get_attribute(id, "d")?)?;
                // The geometry's own extent, not its control points (Chrome:
                // `M20 120Q120 -80 220 120` is 100 tall, not 200).
                let b = path.compute_tight_bounds().unwrap_or(path.bounds());
                Rect::new(b.left(), b.top(), b.width(), b.height())
            }
            "text" => self.get_node(id)?.layout.svg_text_box()?,
            _ => return None,
        };
        Some(bounds)
    }

    pub fn get_bounding_client_rect(&self, id: u32) -> Option<Rect> {
        let mut first = None;
        let mut bounds: Option<Rect> = None;
        let valid = self.for_each_client_rect(id, |rect| {
            first.get_or_insert(rect);
            if rect.w > 0.0 && rect.h > 0.0 {
                bounds = Some(match bounds {
                    None => rect,
                    Some(previous) => {
                        let x = previous.x.min(rect.x);
                        let y = previous.y.min(rect.y);
                        Rect::new(
                            x,
                            y,
                            previous.right().max(rect.right()) - x,
                            previous.bottom().max(rect.bottom()) - y,
                        )
                    }
                });
            }
        });
        valid.then(|| bounds.or(first).unwrap_or_default())
    }

    pub(crate) fn client_rect_transform(&self, id: u32) -> Option<tiny_skia::Transform> {
        self.client_rect_projection_2d(id, None)
            .map(|h| tiny_skia::Transform::from_row(h[0], h[3], h[1], h[4], h[2], h[5]))
    }

    /// Map laid-out document coordinates into the element transition's
    /// snapshot containing block. Stop before the owner's own transform.
    pub(crate) fn scoped_view_transition_projection(&self, id: u32, owner: u32) -> Option<[f32; 9]> {
        let scope = self.layout_box_node(owner)?;
        self.client_rect_projection_from(id, Some(scope))
            .or_else(|| self.client_rect_projection_2d(id, Some(scope)))
            .or_else(|| {
                // SVG foreignObject jumps to a viewport-space CTM. Move
                // that plane back to the scope if it has an inverse.
                use crate::renderer::transform_3d::multiply_3x3;
                let client = self.client_rect_projection(id)
                    .or_else(|| self.client_rect_projection_2d(id, None))?;
                Some(multiply_3x3(&self.viewport_to_view_transition_scope(owner)?, &client))
            })
    }

    pub(crate) fn viewport_to_view_transition_scope(&self, owner: u32) -> Option<[f32; 9]> {
        use crate::renderer::transform_3d::{affine_homography, invert_3x3, multiply_3x3};
        let scope = self.layout_box_node(owner)?;
        let scope_to_client = self.client_rect_projection(owner)
            .or_else(|| self.client_rect_projection_2d(owner, None))?;
        let client_to_scope = invert_3x3(&scope_to_client)?;
        let (x, y) = Self::view_transition_scope_origin(scope);
        let to_inner = affine_homography([1.0, 0.0, 0.0, 1.0, -x, -y]);
        Some(multiply_3x3(&to_inner, &client_to_scope))
    }

    pub(crate) fn view_transition_scope_origin(scope: &WebCore) -> (f32, f32) {
        let (left, _) = scope.scrollbar_gutter_widths();
        let (top, _) = scope.vertical_mode_inline_gutters_with(scope.horizontal_scrollbar_height() > 0.0);
        (scope.layout.padding_rect.x + left, scope.layout.padding_rect.y + top)
    }

    fn client_rect_projection_2d(&self, id: u32, scope: Option<&WebCore>) -> Option<[f32; 9]> {
        let (transform, has_sticky) = self.client_rect_transform_pass(id, &[], scope);
        if has_sticky {
            self.client_rect_transform_pass(id, &self.client_rect_sticky_offsets(id), scope).0
        } else {
            transform
        }
    }

    fn client_rect_transform_pass(
        &self,
        id: u32,
        sticky_offsets: &[(u32, (f32, f32))],
        scope: Option<&WebCore>,
    ) -> (Option<[f32; 9]>, bool) {
        let mut sticky_offsets = sticky_offsets.iter().rev().peekable();
        let mut current = id;
        // A foreignObject ends the walk: its matrix holds every ancestor
        // (`client_rect_homography_nodes`).
        let mut reached_foreign_object = false;
        let nodes = std::iter::from_fn(|| {
            if reached_foreign_object || current == 0 || crate::dom::events::is_document_target(current)
                || scope.is_some_and(|scope| scope.node_id == current) { return None; }
            let node = if scope.is_some() { self.layout_box_node(current) }
                else { self.get_node(current).or_else(|| self.find_webcore(current)) }?;
            current = self.scroll_into_view_parent(current);
            reached_foreign_object = crate::layout::foreign_object::is_foreign_object(node);
            Some(node)
        });
        let result = self.client_rect_homography_nodes(nodes, |node| {
            if sticky_offsets.peek().is_some_and(|(id, _)| *id == node.node_id) {
                sticky_offsets.next().map(|(_, offset)| *offset)
            } else { None }
        }, |_| None, scope);
        if let Some(scope) = scope {
            if reached_foreign_object || current != scope.node_id { return (None, false); }
        } else if !reached_foreign_object && !crate::dom::events::is_document_target(current) {
            return (None, false);
        }
        result
    }

    /// css-transforms-2 §6: the client-rect mapping as a homography when a
    /// box on the chain is drawn from a projected 3D plane (perspective, an
    /// out-of-plane transform, `preserve-3d`), so geometry follows the
    /// projected quad instead of the flattened matrix. `None` otherwise.
    pub(crate) fn client_rect_projection(&self, id: u32) -> Option<[f32; 9]> {
        self.client_rect_projection_from(id, None)
    }

    fn client_rect_projection_from(&self, id: u32, scope: Option<&WebCore>) -> Option<[f32; 9]> {
        use crate::renderer::transform_3d as t3d;
        let mut chain = Vec::new();
        let mut current = id;
        while current != 0 && !crate::dom::events::is_document_target(current)
            && scope.is_none_or(|scope| scope.node_id != current)
        {
            let node = if scope.is_some() { self.layout_box_node(current) }
                else { self.get_node(current).or_else(|| self.find_webcore(current)) }?;
            chain.push(node);
            current = self.scroll_into_view_parent(current);
        }
        if scope.is_some_and(|scope| scope.node_id != current) { return None; }
        // A running transform animation moves the plane too.
        let styles: Vec<std::borrow::Cow<'_, crate::types::ComputedStyle>> = chain.iter().enumerate().map(|(index, node)| {
            let affects = crate::types::animation_runtime::animation_property_is_transform;
            match self.animation_overrides.get(&node.node_id)
                .filter(|samples| samples.iter().any(|(property, _)| affects(property)))
                .filter(|samples| crate::types::animation_runtime::transform_samples_may_render_3d(
                    node, chain.get(index + 1).copied().or(scope), samples))
            {
                Some(samples) => {
                    let mut style = node.style.as_ref().clone();
                    for (property, value) in samples {
                        if affects(property) || property == "font-size" {
                            crate::css::apply_property(&mut style, property, value);
                        }
                    }
                    std::borrow::Cow::Owned(style)
                }
                None => std::borrow::Cow::Borrowed(node.style.as_ref()),
            }
        }).collect();
        if !scope.is_some_and(|scope| t3d::style_may_render_3d(&scope.style))
            && !chain.iter().zip(&styles).any(|(node, style)|
                t3d::style_may_render_3d(&node.style) || t3d::style_may_render_3d(style))
        {
            return None;
        }
        let root_font_px = self.root_font_px();
        // Top-down: each box's accumulated matrix and its plane in its
        // parent's (scrolled content) coordinates.
        let mut planes: Vec<(usize, [f32; 9])> = Vec::new();
        let mut accs: Vec<Option<crate::types::Matrix4>> = vec![None; chain.len()];
        for index in (0..chain.len()).rev() {
            let node = chain[index];
            let style = styles[index].as_ref();
            let parent = chain.get(index + 1).copied().or(scope);
            let ctx = TransformCtx {
                font_px: style.font_size_px(root_font_px, root_font_px),
                root_font_px,
                viewport_w: self.viewport_w,
                viewport_h: self.viewport_h,
            };
            let context = parent.filter(|parent| t3d::used_preserve_3d(parent))
                .and_then(|_| accs.get(index + 1).copied().flatten());
            let transformed = node.transform_applies() && style.has_transform();
            let preserve = t3d::used_preserve_3d(node);
            if !transformed && !preserve && context.is_none() {
                continue;
            }
            let perspective = parent.and_then(|parent| t3d::perspective_matrix4(parent,
                (parent.layout.scroll_left, parent.layout.scroll_top), &ctx));
            if context.is_none() && !preserve && perspective.is_none() && !t3d::has_depth_ops(style) {
                continue;
            }
            let m = t3d::plane_matrix4(node, style,
                &crate::types::transform_reference_rect_for_style(node, style), &ctx,
                perspective.as_ref(), context.as_ref());
            if preserve {
                accs[index] = Some(m);
            }
            let h = t3d::plane_homography(&m);
            let local = match context {
                Some(acc) => t3d::multiply_3x3(&t3d::invert_3x3(&t3d::plane_homography(&acc))?, &h),
                None => h,
            };
            planes.push((node as *const WebCore as usize, local));
        }
        // Even an affine plane (depth under perspective) differs from the
        // flattened matrix.
        if planes.is_empty() {
            return None;
        }
        let sticky = if chain.iter().any(|node| node.style.box_.position == Position::Sticky) {
            self.client_rect_sticky_offsets(id)
        } else {
            Vec::new()
        };
        let mut sticky = sticky.iter().rev().peekable();
        let (h, _) = self.client_rect_homography_nodes(chain.iter().copied(), |node| {
            if sticky.peek().is_some_and(|(id, _)| *id == node.node_id) {
                sticky.next().map(|(_, offset)| *offset)
            } else { None }
        }, |node| planes.iter().find(|(key, _)| *key == node as *const WebCore as usize).map(|(_, h)| *h), scope);
        h
    }

    fn client_rect_transform_nodes<'a>(
        &self, nodes: impl Iterator<Item = &'a WebCore>,
        sticky_offset: impl FnMut(&WebCore) -> Option<(f32, f32)>,
    ) -> (Option<tiny_skia::Transform>, bool) {
        let (h, has_sticky) = self.client_rect_homography_nodes(nodes, sticky_offset, |_| None, None);
        (h.map(|h| tiny_skia::Transform::from_row(h[0], h[3], h[1], h[4], h[2], h[5])), has_sticky)
    }

    /// `client_rect_transform_nodes` as a homography; `plane` overrides a
    /// box's own matrix (css-transforms-2 §6 3D planes, see
    /// `client_rect_projection`).
    fn client_rect_homography_nodes<'a>(
        &self, nodes: impl Iterator<Item = &'a WebCore>,
        mut sticky_offset: impl FnMut(&WebCore) -> Option<(f32, f32)>,
        mut plane: impl FnMut(&WebCore) -> Option<[f32; 9]>,
        scope: Option<&WebCore>,
    ) -> (Option<[f32; 9]>, bool) {
        use crate::renderer::transform_3d::{multiply_3x3, HOMOGRAPHY_IDENTITY};
        let translate = |x: f32, y: f32| [1.0, 0.0, x, 0.0, 1.0, y, 0.0, 0.0, 1.0];
        let mut has_sticky = false;
        let mut transform = HOMOGRAPHY_IDENTITY;
        let mut first = true;
        let mut out_of_flow = None;
        let root_font_px = self.root_font_px();
        for node in nodes {
            if node.used_display() == crate::types::Display::None
                || (first && node.used_display() == crate::types::Display::Contents)
                || (!first && node.has_css_replacement_image())
            {
                return (None, false);
            }
            if node.used_display() == crate::types::Display::Contents {
                first = false;
                continue;
            }
            // SVG 2 §12.4: a foreignObject's subtree maps to client space
            // through the svg CTM (`foreign_object_client_matrix`), which
            // already holds every ancestor box and the document scroll.
            if crate::layout::foreign_object::is_foreign_object(node) {
                if scope.is_some() { return (None, false); }
                if !first {
                    transform = multiply_3x3(&translate(-node.layout.scroll_left, -node.layout.scroll_top), &transform);
                }
                let Some(m) = self.foreign_object_client_matrix(node.node_id) else { return (None, false) };
                let m = crate::renderer::transform_3d::affine_homography(
                    [m.sx, m.ky, m.kx, m.sy, m.tx, m.ty]);
                return (Some(multiply_3x3(&m, &transform)), has_sticky);
            }
            has_sticky |= node.style.box_.position == Position::Sticky;
            let captured = match out_of_flow {
                Some(Position::Fixed) => {
                    crate::layout::establishes_fixed_positioned_containing_block(node)
                }
                Some(Position::Absolute) => {
                    crate::layout::establishes_positioned_containing_block(node)
                }
                _ => false,
            };
            if captured {
                out_of_flow = None;
            }
            // Scroll offsets affect descendants, not the scrolling box itself.
            // Out-of-flow descendants skip intervening non-containing scrollers.
            if !first && out_of_flow.is_none() {
                transform = multiply_3x3(&translate(-node.layout.scroll_left, -node.layout.scroll_top),
                    &transform);
            }
            let transform_context = TransformCtx {
                font_px: node.style.font_size_px(root_font_px, root_font_px),
                root_font_px,
                viewport_w: self.viewport_w,
                viewport_h: self.viewport_h,
            };
            if let Some(h) = plane(node) {
                transform = multiply_3x3(&h, &transform);
            } else if let Some(m) = self.animation_overrides.get(&node.node_id)
                .and_then(|samples| crate::renderer::animation_transform_matrix(node, samples, &transform_context))
                .or_else(|| {
                (node.transform_applies() && node.style.has_transform()).then(||
                    crate::renderer::display_list_builder::node_transform_matrix(
                        node,
                        &node.style,
                        &crate::types::transform_reference_rect(node),
                        &transform_context,
                    ))
            }) {
                transform = multiply_3x3(&crate::renderer::transform_3d::affine_homography(m), &transform);
            }
            if let Some((x, y)) = sticky_offset(node) {
                if out_of_flow.is_none() {
                    transform = multiply_3x3(&translate(x, y), &transform);
                }
            }
            if out_of_flow.is_none()
                && matches!(node.style.box_.position, Position::Fixed | Position::Absolute)
            {
                out_of_flow = Some(node.style.box_.position);
            }
            first = false;
        }
        if let Some(scope) = scope {
            let scrolls_with_scope = match out_of_flow {
                Some(Position::Fixed) => crate::layout::establishes_fixed_positioned_containing_block(scope),
                Some(Position::Absolute) => crate::layout::establishes_positioned_containing_block(scope),
                _ => true,
            };
            let (scroll_x, scroll_y) = if !first && scrolls_with_scope {
                (scope.layout.scroll_left, scope.layout.scroll_top)
            } else {
                (0.0, 0.0)
            };
            let (origin_x, origin_y) = Self::view_transition_scope_origin(scope);
            transform = multiply_3x3(&translate(-origin_x - scroll_x, -origin_y - scroll_y), &transform);
        } else if out_of_flow != Some(Position::Fixed) {
            transform = multiply_3x3(&translate(-self.scroll_x, -self.scroll_y), &transform);
        }
        (Some(transform), has_sticky)
    }

    pub(crate) fn client_rect_sticky_offsets(&self, id: u32) -> Vec<(u32, (f32, f32))> {
        let mut current = id;
        let mut ancestors = Vec::new();
        while current != 0 && !crate::dom::events::is_document_target(current) {
            let Some(node) = self
                .get_node(current)
                .or_else(|| self.find_webcore(current))
            else {
                break;
            };
            ancestors.push(node);
            current = self.scroll_into_view_parent(current);
        }
        let mut context = crate::renderer::display_list_builder::StickyGeometryContext::new(self);
        let mut offsets = Vec::new();
        for node in ancestors.into_iter().rev() {
            let offset = context.enter(node);
            if node.style.box_.position == Position::Sticky {
                offsets.push((node.node_id, offset));
            }
        }
        offsets
    }

    /// The current request of a projected SVG image element.
    pub(crate) fn svg_canvas_image_source(&self, id: u32)
        -> Option<(&crate::svg::SvgDocument, &str, bool)>
    {
        let element = self.find_webcore(id)?;
        let path = element.svg_tree_path.as_deref()?;
        let owner = find_svg_owner_for_node(&self.root, id)?;
        let document = owner.svg_document.as_deref()?;
        let image = path.iter().try_fold(&document.root, |node, &index| node.children.get(index))?;
        if !matches!(image.kind, crate::svg::tree::SvgElementKind::Image) { return None; }
        Some((document, image.reference_href()?, element.style.rare().image_orientation_none))
    }

    /// HTML §4.8.4.4 `HTMLImageElement.naturalWidth`/`naturalHeight`: the
    /// density-corrected natural size of an `<img>`'s available image, in CSS
    /// pixels (a `srcset` candidate's density divides its bitmap size, as in
    /// layout), or 0 for an axis it lacks, a broken or pending image and any
    /// other element. A sizeless SVG reports 0 (spec; Chrome reports the
    /// 300×150 default object size). The IDL attributes are `unsigned long`.
    pub fn image_natural_size(&self, id: u32) -> (u32, u32) {
        // A detached `<img>` (`new Image()`) has a natural size too.
        let Some(node) = self.get_box_by_id(id).or_else(|| self.find_webcore(id)) else { return (0, 0) };
        if node.tag != "img" || node.image_load_failed { return (0, 0); }
        let density = if node.image_is_fallback { 1.0 } else { node.image_source_density.max(f32::MIN_POSITIVE) };
        let to_idl = |value: f32| {
            let value = value / density;
            if value.is_finite() && value > 0.0 { value.min(u32::MAX as f32) as u32 } else { 0 }
        };
        if let Some(svg) = &node.svg_document {
            let (w, h) = match crate::svg::geometry::natural_dimensions(svg) {
                (Some(w), Some(h), _) => (w, h),
                (Some(w), None, Some(r)) if r > 0.0 => (w, w / r),
                (None, Some(h), Some(r)) => (h * r, h),
                (w, h, _) => (w.unwrap_or(0.0), h.unwrap_or(0.0)),
            };
            return (to_idl(w), to_idl(h));
        }
        if node.image_width == 0 || node.image_height == 0 { return (0, 0); }
        (to_idl(node.image_width as f32), to_idl(node.image_height as f32))
    }

    pub(crate) fn attach_svg_available_raster(&mut self, id: u32, request: &str,
        raster: crate::html::DecodedImage, origin_clean: bool,
    ) {
        let base = self.base_url.clone();
        let Some(owner) = find_svg_owner_for_node_mut(&mut self.root, id) else { return; };
        let Some(svg) = owner.svg_document.as_deref_mut() else { return; };
        if svg.attach_external_resource_with_origin(request, &base, raster, Some(origin_clean)) {
            owner.layout.paint_dirty = true;
        }
    }

    /// css-viewport-1 §5: offset*, client* and scroll* report the element's
    /// unzoomed CSS pixels (WPT `cssom-view/client-props-zoom`,
    /// `offsetTop-offsetLeft-with-zoom`; Chrome 155), so they divide layout
    /// lengths by its effective zoom; getBoundingClientRect does not.
    fn cssom_zoom(&self, id: u32) -> f32 {
        self.find_webcore(id).map_or(1.0, |node| crate::css::zoom::effective(&node.style))
    }

    /// `element.currentCSSZoom` (CSSOM View §6, css-viewport-1 §5): the
    /// element's effective zoom, or 1 when it is not being rendered
    /// (disconnected, `display: contents`, which has no box, or it or an
    /// ancestor is `display: none`; Chrome 155 agrees). Callers flush style
    /// first.
    pub fn current_css_zoom(&self, id: u32) -> f32 {
        if !self.is_connected(id) { return 1.0; }
        let Some(node) = self.find_webcore(id) else { return 1.0 };
        if node.used_display() == crate::types::Display::Contents { return 1.0; }
        let mut ancestor = Some(id);
        while let Some(current) = ancestor {
            if self.find_webcore(current).is_some_and(|node| node.used_display() == crate::types::Display::None) {
                return 1.0;
            }
            ancestor = self.parent_element(current);
        }
        crate::css::zoom::effective(&node.style)
    }

    /// Get the offset width (border box width).
    pub fn offset_width(&self, id: u32) -> f32 {
        self.fragmented_border_rect_document(id)
            .map(|r| r.w)
            .unwrap_or(0.0) / self.cssom_zoom(id)
    }

    /// Get the offset height (border box height).
    pub fn offset_height(&self, id: u32) -> f32 {
        self.fragmented_border_rect_document(id)
            .map(|r| r.h)
            .unwrap_or(0.0) / self.cssom_zoom(id)
    }

    /// CSSOM View §7: `offsetWidth`/`offsetHeight` measure the bounding box
    /// of the border boxes of all the box's fragments; a box split across
    /// columns keeps its first fragment as `border_rect` and lists every
    /// fragment in `box_fragments` (Chrome 154 agrees).
    fn fragmented_border_rect_document(&self, id: u32) -> Option<Rect> {
        let layout = &self.layout_box_node(id)?.layout;
        Some(layout.box_fragments.iter().fold(layout.border_rect, |union, fragment| {
            let (x, y) = (union.x.min(fragment.x), union.y.min(fragment.y));
            Rect::new(x, y, union.right().max(fragment.right()) - x, union.bottom().max(fragment.bottom()) - y)
        }))
    }

    /// `element.clientTop` — top border width.
    pub fn client_top(&self, id: u32) -> f32 {
        self.layout_box_node(id)
            .map(|node| node.layout.resolved_border_top)
            .unwrap_or(0.0) / self.cssom_zoom(id)
    }

    /// `element.clientLeft` — left border width.
    pub fn client_left(&self, id: u32) -> f32 {
        self.layout_box_node(id)
            .map(|node| node.layout.resolved_border_left)
            .unwrap_or(0.0) / self.cssom_zoom(id)
    }

    /// `element.clientWidth` — padding box width, excluding borders.
    pub fn client_width(&self, id: u32) -> f32 {
        if self.cssom_viewport_client_owner(id) {
            return self.viewport_w;
        }
        self.layout_box_node(id)
            .map(|node| {
                let (left, right) = node.scrollbar_gutter_widths();
                (node.layout.padding_rect.w - left - right).max(0.0)
            })
            .unwrap_or(0.0) / self.cssom_zoom(id)
    }

    /// `element.clientHeight` — padding box height, excluding borders.
    pub fn client_height(&self, id: u32) -> f32 {
        if self.cssom_viewport_client_owner(id) {
            return self.viewport_h;
        }
        // A box split across columns keeps its first fragment as its rects;
        // the client height is the unfragmented box's (Chrome 154), whose
        // border-box height is the fragments' heights summed.
        self.layout_box_node(id)
            .map(|node| {
                let layout = &node.layout;
                let split: f32 = layout.box_fragments.iter().map(|fragment| fragment.h).sum();
                let grow = if layout.box_fragments.len() > 1 { (split - layout.border_rect.h).max(0.0) } else { 0.0 };
                // A horizontal scrollbar is not part of the client area, nor
                // is a vertical box's stable top gutter.
                (layout.padding_rect.h + grow - node.horizontal_scrollbar_height()
                    - node.vertical_mode_inline_gutters().0).max(0.0)
            })
            .unwrap_or(0.0) / self.cssom_zoom(id)
    }

    /// `element.scrollTop`.
    pub fn element_scroll_top(&self, id: u32) -> f32 {
        if id == self.root.node_id && self.cssom_quirks_mode() {
            return 0.0;
        }
        if self.cssom_viewport_scroll_owner(id) {
            return self.scroll_y;
        }
        self.find_webcore(id)
            .map(|node| node.layout.scroll_top)
            .unwrap_or(0.0) / self.cssom_zoom(id)
    }

    /// `element.scrollLeft`.
    pub fn element_scroll_left(&self, id: u32) -> f32 {
        if id == self.root.node_id && self.cssom_quirks_mode() {
            return 0.0;
        }
        if self.cssom_viewport_scroll_owner(id) {
            return self.scroll_x;
        }
        self.find_webcore(id)
            .map(|node| node.layout.scroll_left)
            .unwrap_or(0.0) / self.cssom_zoom(id)
    }

    /// `element.scrollWidth`.
    pub fn element_scroll_width(&self, id: u32) -> f32 {
        if (id == self.root.node_id && !self.cssom_quirks_mode())
            || self.cssom_quirks_body_axes(id).is_some_and(|axes| !axes.0)
        {
            return self.cached_scroll_width().max(self.viewport_w);
        }
        let Some(node) = self.find_webcore(id) else { return 0.0; };
        if crate::renderer::is_horizontal_text_input(node) {
            if matches!(node.used_display(), crate::types::Display::None | crate::types::Display::Contents) { return 0.0; }
            let (min_x, max_x) = horizontal_input_cssom_range(node);
            return self.client_width(id) + (max_x - min_x) / self.cssom_zoom(id);
        }
        if node.tag == "textarea" && node.style.text.writing_mode == crate::types::WritingMode::HorizontalTB {
            if matches!(node.used_display(), crate::types::Display::None | crate::types::Display::Contents) { return 0.0; }
            // Editing measures overflow from the content box. CSSOM measures
            // the padding box and adds the reachable displacement.
            let (min_x, max_x) = node.scroll_range_x(node.scrollport_content_width());
            return self.client_width(id) + (max_x - min_x) / self.cssom_zoom(id);
        }
        node.layout.scroll_width / self.cssom_zoom(id)
    }

    /// `element.scrollHeight`.
    pub fn element_scroll_height(&self, id: u32) -> f32 {
        if (id == self.root.node_id && !self.cssom_quirks_mode())
            || self.cssom_quirks_body_axes(id).is_some_and(|axes| !axes.1)
        {
            return self.cached_scroll_height().max(self.viewport_h);
        }
        let Some(node) = self.find_webcore(id) else { return 0.0; };
        if node.tag == "textarea" && node.style.text.writing_mode == crate::types::WritingMode::HorizontalTB {
            if matches!(node.used_display(), crate::types::Display::None | crate::types::Display::Contents) { return 0.0; }
            let (min_y, max_y) = node.scroll_range_y(node.scrollport_content_height());
            return self.client_height(id) + (max_y - min_y) / self.cssom_zoom(id);
        }
        node.layout.scroll_height / self.cssom_zoom(id)
    }

    fn cssom_quirks_mode(&self) -> bool {
        self.quirks == crate::html::doctype::QuirksMode::Quirks
    }

    /// Potentially scrollable body axes, as defined by CSSOM View section 2.
    fn cssom_quirks_body_axes(&self, id: u32) -> Option<(bool, bool)> {
        if !self.cssom_quirks_mode() {
            return None;
        }
        let body = self.root.effective_children().iter().find(|node| node.tag == "body")?;
        if body.node_id != id {
            return None;
        }
        let has_box = !matches!(body.used_display(), crate::types::Display::None | crate::types::Display::Contents)
            && self.root.used_display() != crate::types::Display::None;
        let scrollable = |value| !matches!(value, Overflow::Visible | Overflow::Clip);
        Some((
            has_box && scrollable(self.root.style.box_.overflow_x) && scrollable(body.style.box_.overflow_x),
            has_box && scrollable(self.root.style.box_.overflow_y) && scrollable(body.style.box_.overflow_y),
        ))
    }

    pub(crate) fn cssom_viewport_scroll_owner(&self, id: u32) -> bool {
        (id == self.root.node_id && !self.cssom_quirks_mode())
            || self.cssom_quirks_body_axes(id).is_some_and(|axes| !axes.0 || !axes.1)
    }

    fn cssom_viewport_client_owner(&self, id: u32) -> bool {
        if !((id == self.root.node_id && !self.cssom_quirks_mode())
            || self.cssom_quirks_body_axes(id).is_some())
        {
            return false;
        }
        self.find_webcore(id).is_some_and(|node| {
            !matches!(node.used_display(), crate::types::Display::None | crate::types::Display::Contents)
                && self.root.used_display() != crate::types::Display::None
        })
    }

    /// `element.scrollTo(x, y)`.
    pub fn element_scroll_to(&mut self, id: u32, x: f32, y: f32) {
        self.element_scroll_to_with_options(id, ScrollToOptions {
            left: Some(x), top: Some(y), behavior: ScrollBehavior::Auto,
        });
    }

    /// `element.scrollTo(options)`; omitted axes retain their current offsets.
    pub fn element_scroll_to_with_options(&mut self, id: u32, options: ScrollToOptions) {
        self.element_scroll_to_impl(id, options, false);
    }

    fn element_scroll_to_impl(&mut self, id: u32, options: ScrollToOptions, relative: bool) {
        let horizontal_input = self.find_webcore(id).is_some_and(crate::renderer::is_horizontal_text_input);
        if horizontal_input && options.left.is_none() {
            // The replaced input has only an inner horizontal scroll axis.
            return;
        }
        let x = options.left.unwrap_or_else(|| self.element_scroll_left(id));
        let y = options.top.unwrap_or_else(|| self.element_scroll_top(id));
        let behavior = options.behavior;
        if id == self.root.node_id && self.cssom_quirks_mode() {
            return;
        }
        if self.cssom_viewport_scroll_owner(id) {
            self.viewport_scroll_to_impl(ScrollToOptions {
                left: Some(x), top: Some(y), behavior,
            }, self.viewport_w, self.viewport_h, relative);
            return;
        }
        if Self::viewport_overflow_body(&self.root) == Some(id) {
            return;
        }
        // The script's offsets are unzoomed CSS pixels (css::zoom).
        let zoom = self.cssom_zoom(id);
        self.scroll_box_to(id, x * zoom, y * zoom, relative, behavior, horizontal_input);
    }

    pub(crate) fn scroll_box_to_impl(&mut self, id: u32, x: f32, y: f32, relative: bool, behavior: ScrollBehavior) {
        self.scroll_box_to(id, x, y, relative, behavior, false);
    }

    #[allow(clippy::too_many_arguments)]
    fn scroll_box_to(&mut self, id: u32, x: f32, y: f32, relative: bool, behavior: ScrollBehavior,
        horizontal_input: bool,
    ) {
        let Some(node) = self.find_webcore(id) else { return; };
        if matches!(node.used_display(), crate::types::Display::None | crate::types::Display::Contents) {
            return;
        }
        let overflow = node.used_overflow();
        let scrollable = Overflow::allows_programmatic_scroll;
        if !horizontal_input && !scrollable(overflow.0) && !scrollable(overflow.1) {
            return;
        }
        let (min_x, max_x) = if horizontal_input {
            horizontal_input_cssom_range(node)
        } else if scrollable(overflow.0) {
            node.scroll_range_x(node.scrollport_content_width())
        } else { (0.0, 0.0) };
        let (min_y, max_y) = if scrollable(overflow.1) {
            node.scroll_range_y(node.scrollport_content_height())
        } else { (0.0, 0.0) };
        let old_x = node.layout.scroll_left;
        let old_y = node.layout.scroll_top;
        let target_x = if x.is_finite() {
            x.clamp(min_x, max_x)
        } else {
            0.0
        };
        let target_y = if horizontal_input {
            old_y
        } else if y.is_finite() {
            y.clamp(min_y, max_y)
        } else {
            0.0
        };
        let context = ScrollSnapContext {
            viewport_w: self.viewport_w,
            viewport_h: self.viewport_h,
            root_font_px: self.root_font_px(),
        };
        let (target_x, target_y) = if horizontal_input {
            (target_x, target_y)
        } else {
            let before_x = if relative { old_x } else { target_x };
            let before_y = if relative { old_y } else { target_y };
            (
                snapped_scroll_x(node, before_x, target_x, context).clamp(min_x, max_x),
                snapped_scroll_y(node, before_y, target_y, context).clamp(min_y, max_y),
            )
        };
        let smooth = behavior.is_smooth(node.style.scroll_behavior);
        // CSSOM View aborts the previous scroll before testing the new target.
        // Otherwise an instant or same-position request can later jump back.
        crate::types::abort_smooth_scroll_for(&mut self.smooth_scrolls, id);
        // css-conditional-5 `scrolled` follows relative scrolls only.
        if relative {
            crate::css::scroll_state::note_relative_scroll(self, id, target_x - old_x, target_y - old_y);
        }
        if smooth {
            if target_x == old_x && target_y == old_y {
                return;
            }
            self.smooth_scrolls.push(crate::types::SmoothScrollState {
                element_id: id,
                start_x: old_x,
                start_y: old_y,
                target_x,
                target_y,
                start_time: std::time::Instant::now(),
                duration: std::time::Duration::from_millis(250),
                phase: crate::types::ScrollMotionPhase::Animation,
            });
            self.note_scroll_action(id);
            self.needs_animation_frame = true;
            return;
        }
        if let Some(node) = self.find_webcore_mut(id) {
            node.layout.scroll_left = target_x;
            node.layout.scroll_top = target_y;
        }
        if self.find_webcore(id).is_some_and(|node|
            node.layout.scroll_left != old_x || node.layout.scroll_top != old_y)
        {
            self.note_scroll_action(id);
            self.queue_completed_scroll(id);
        }
    }

    /// `element.scrollBy(dx, dy)`.
    pub fn element_scroll_by(&mut self, id: u32, dx: f32, dy: f32) {
        self.element_scroll_by_with_options(
            id,
            ScrollToOptions {
                left: Some(dx),
                top: Some(dy),
                behavior: ScrollBehavior::Auto,
            },
        );
    }

    /// `element.scrollBy(options)`; omitted axes contribute zero displacement.
    pub fn element_scroll_by_with_options(&mut self, id: u32, options: ScrollToOptions) {
        let absolute = |current, delta: f32| current + if delta.is_finite() { delta } else { 0.0 };
        self.element_scroll_to_impl(id, ScrollToOptions {
            left: options.left.map(|delta| absolute(self.element_scroll_left(id), delta)),
            top: options.top.map(|delta| absolute(self.element_scroll_top(id), delta)),
            behavior: options.behavior,
        }, true);
    }

    /// Programmatic viewport scroll. Honors root `scroll-behavior:smooth`.
    pub fn viewport_scroll_to(&mut self, x: f32, y: f32, viewport_w: f32, viewport_h: f32) -> bool {
        self.viewport_scroll_to_with_options(
            ScrollToOptions {
                left: Some(x),
                top: Some(y),
                behavior: ScrollBehavior::Auto,
            },
            viewport_w,
            viewport_h,
        )
    }

    /// `window.scrollTo(options)`, using the same frame-ticked scroll scheduler.
    pub fn viewport_scroll_to_with_options(
        &mut self,
        options: ScrollToOptions,
        viewport_w: f32,
        viewport_h: f32,
    ) -> bool {
        self.viewport_scroll_to_impl(options, viewport_w, viewport_h, false)
    }

    /// css-scroll-snap-1 §6.2 re-snapping: after layout, a viewport with
    /// mandatory snapping rests on a snap position (Chrome snaps a document
    /// whose only target lies past the scroll range to its maximum offset).
    pub(crate) fn resnap_viewport_after_layout(&mut self, viewport_w: f32, viewport_h: f32) {
        if !self.root.style.scroll_snap_type.mandatory || viewport_w <= 0.0 || viewport_h <= 0.0 { return; }
        // A running smooth scroll or wheel gesture, or a thumb drag, settles itself.
        if self.smooth_scrolls.iter().any(|scroll| scroll.element_id == 0)
            || self.scrollbar_drag.as_ref().is_some_and(|drag|
                matches!(drag.kind, crate::types::ScrollbarDragKind::Viewport
                    | crate::types::ScrollbarDragKind::ViewportHorizontal)) { return; }
        let snap_type = self.root.style.scroll_snap_type;
        let writing_mode = self.root.style.text.writing_mode;
        let context = ScrollSnapContext { viewport_w, viewport_h, root_font_px: self.root_font_px() };
        let (x, y) = (self.scroll_x, self.scroll_y);
        // Measure only the snapping axes' extents (each costs a document walk).
        let snapped_x = if snap_type.snaps_x(writing_mode) {
            let range = self.viewport_scroll_x_range(viewport_w);
            snapped_viewport_scroll_x(&self.root, x, x, range, y, context).clamp(range.0, range.1)
        } else { x };
        let snapped_y = if snap_type.snaps_y(writing_mode) {
            let doc_h = self.cached_scroll_height();
            snapped_viewport_scroll_y(&self.root, y, y, doc_h, snapped_x, context).clamp(0.0, (doc_h - viewport_h).max(0.0))
        } else { y };
        if snapped_x != x || snapped_y != y {
            self.scroll_x = snapped_x;
            self.scroll_y = snapped_y;
        }
    }

    /// css-scroll-snap-1 §6.2 for element scroll containers with mandatory
    /// snapping: after layout each rests on its nearest snap position, unless
    /// a smooth scroll is moving it.
    pub(crate) fn resnap_elements_after_layout(&mut self, containers: &[u32]) {
        if containers.is_empty() { return; }
        let context = ScrollSnapContext {
            viewport_w: self.viewport_w,
            viewport_h: self.viewport_h,
            root_font_px: self.root_font_px(),
        };
        for &id in containers {
            if self.smooth_scrolls.iter().any(|scroll| scroll.element_id == id) { continue; }
            if self.scrollbar_drag.as_ref().is_some_and(|drag| matches!(drag.kind,
                crate::types::ScrollbarDragKind::ElementVertical(drag_id)
                | crate::types::ScrollbarDragKind::ElementHorizontal(drag_id) if drag_id == id)) { continue; }
            let Some(node) = self.find_webcore_mut(id) else { continue };
            // Proximity scrollers are collected only at their initial
            // (origin) offset: the initial scroll position snaps when a
            // snap position is in range (WPT `scroll-snap-initial-layout-000`).
            if !node.style.scroll_snap_type.mandatory
                && (node.layout.scroll_left != 0.0 || node.layout.scroll_top != 0.0) { continue; }
            (node.layout.scroll_left, node.layout.scroll_top) =
                crate::types::wheel_scroll::resnapped_scroll_position(node, context);
        }
    }

    fn viewport_scroll_to_impl(
        &mut self,
        options: ScrollToOptions,
        viewport_w: f32,
        viewport_h: f32,
        relative: bool,
    ) -> bool {
        let doc_h = self.cached_scroll_height();
        let range_x = self.viewport_scroll_x_range(viewport_w);
        let old_x = self.scroll_x;
        let old_y = self.scroll_y;
        let x = options.left.unwrap_or(old_x);
        let y = options.top.unwrap_or(old_y);
        let x = if x.is_finite() { x } else { 0.0 };
        let y = if y.is_finite() { y } else { 0.0 };
        let target_x = x.clamp(range_x.0, range_x.1);
        // Hidden viewport overflow suppresses user scrolling, not CSSOM scrolling.
        // Viewport-propagated clip is interpreted as hidden (Overflow 3 section 3.3).
        let target_y = y.max(0.0).min((doc_h - viewport_h).max(0.0));
        let context = ScrollSnapContext {
            viewport_w,
            viewport_h,
            root_font_px: self.root_font_px(),
        };
        let before_x = if relative { old_x } else { target_x };
        let before_y = if relative { old_y } else { target_y };
        let target_x =
            snapped_viewport_scroll_x(&self.root, before_x, target_x, range_x, target_y, context);
        let target_y = snapped_viewport_scroll_y(&self.root, before_y, target_y, doc_h, target_x, context);
        crate::types::abort_smooth_scroll_for(&mut self.smooth_scrolls, 0);
        if target_x == old_x && target_y == old_y {
            return false;
        }
        if relative && let Some(html) = crate::css::scroll_state::viewport_container(self) {
            crate::css::scroll_state::note_relative_scroll(self, html, target_x - old_x, target_y - old_y);
        }
        if options.behavior.is_smooth(self.root.style.scroll_behavior) {
            self.smooth_scrolls.push(crate::types::SmoothScrollState {
                element_id: 0,
                start_x: old_x,
                start_y: old_y,
                target_x,
                target_y,
                start_time: std::time::Instant::now(),
                duration: std::time::Duration::from_millis(250),
                phase: crate::types::ScrollMotionPhase::Animation,
            });
            self.note_scroll_action(0);
            self.needs_animation_frame = true;
            return true;
        }
        self.scroll_x = target_x;
        self.scroll_y = target_y;
        self.note_scroll_action(0);
        self.queue_completed_scroll(0);
        true
    }

    /// `window.scrollBy(options)`; nonfinite displacements normalize to zero.
    pub fn viewport_scroll_by_with_options(
        &mut self,
        options: ScrollToOptions,
        viewport_w: f32,
        viewport_h: f32,
    ) -> bool {
        self.viewport_scroll_to_impl(
            ScrollToOptions {
                left: Some(self.scroll_x + options.left.filter(|v| v.is_finite()).unwrap_or(0.0)),
                top: Some(self.scroll_y + options.top.filter(|v| v.is_finite()).unwrap_or(0.0)),
                behavior: options.behavior,
            },
            viewport_w,
            viewport_h,
            true,
        )
    }

    pub fn tick_smooth_scrolls(&mut self, now: std::time::Instant) -> SmoothScrollUpdate {
        if self.smooth_scrolls.is_empty() {
            self.settle_user_scroll_ends(now);
            return SmoothScrollUpdate::default();
        }
        let mut states = std::mem::take(&mut self.smooth_scrolls);
        let mut update = SmoothScrollUpdate::default();
        let mut completed = Vec::new();
        states.retain_mut(|state| {
            if let crate::types::ScrollMotionPhase::WheelGesture { origin_x, origin_y } = state.phase {
                if now < state.start_time { return true; }
                let context = ScrollSnapContext { viewport_w: self.viewport_w,
                    viewport_h: self.viewport_h, root_font_px: self.root_font_px() };
                let before = (origin_x, origin_y);
                let current = (state.start_x, state.start_y);
                let target = if state.element_id == 0 {
                    crate::types::user_scroll_snap_position(&self.root, before, current,
                        Rect::new(0.0, 0.0, self.viewport_w, self.viewport_h),
                        self.viewport_scroll_x_range(self.viewport_w),
                        (0.0, (self.cached_scroll_height() - self.viewport_h).max(0.0)), context, true)
                } else if let Some(node) = self.find_webcore(state.element_id) {
                    crate::types::user_scroll_snap_position(node, before, current, node.scrollport_rect(),
                        node.scroll_range_x(node.scrollport_content_width()),
                        node.scroll_range_y(node.scrollport_content_height()), context, true)
                } else { return false; };
                if target == current { return false; }
                const SNAP_SETTLE_DURATION: std::time::Duration = std::time::Duration::from_millis(180);
                state.target_x = target.0;
                state.target_y = target.1;
                state.start_time = now;
                state.duration = SNAP_SETTLE_DURATION;
                state.phase = crate::types::ScrollMotionPhase::Animation;
            }
            let denom = state.duration.as_secs_f32().max(0.001);
            let t = (now
                .saturating_duration_since(state.start_time)
                .as_secs_f32()
                / denom)
                .clamp(0.0, 1.0);
            let eased = t * t * (3.0 - 2.0 * t);
            // Avoid cancellation rounding at completion: CSSOM requires the
            // completed position to be the requested target, not its estimate.
            let (x, y) = if t == 1.0 {
                (state.target_x, state.target_y)
            } else {
                (
                    state.start_x + (state.target_x - state.start_x) * eased,
                    state.start_y + (state.target_y - state.start_y) * eased,
                )
            };
            if state.element_id == 0 {
                let old_x = self.scroll_x;
                let old_y = self.scroll_y;
                self.scroll_x = x;
                self.scroll_y = y;
                if self.scroll_x != old_x || self.scroll_y != old_y {
                    update.viewport_changed = true;
                    self.note_scroll_action(0);
                    self.queue_scroll_event(0);
                }
            } else if let Some(node) = self.find_webcore_mut(state.element_id) {
                let overflow = node.used_overflow();
                let horizontal_input = crate::renderer::is_horizontal_text_input(node);
                if !horizontal_input && node.tag == "input"
                    && !Overflow::allows_programmatic_scroll(overflow.0)
                    && !Overflow::allows_programmatic_scroll(overflow.1)
                {
                    return false;
                }
                let old_x = node.layout.scroll_left;
                let old_y = node.layout.scroll_top;
                let (x, y) = if horizontal_input {
                    let (min_x, max_x) = horizontal_input_cssom_range(node);
                    (x.clamp(min_x, max_x), old_y)
                } else {
                    (if overflow.0 == Overflow::Clip { 0.0 } else { x },
                        if overflow.1 == Overflow::Clip { 0.0 } else { y })
                };
                node.layout.scroll_left = x;
                node.layout.scroll_top = y;
                if node.layout.scroll_left != old_x || node.layout.scroll_top != old_y {
                    update.element_changed = true;
                    self.note_scroll_action(state.element_id);
                    self.queue_scroll_event(state.element_id);
                }
                if !horizontal_input && overflow == (Overflow::Clip, Overflow::Clip) {
                    return false;
                }
            } else {
                return false;
            }
            if t == 1.0 {
                // The motion reached its target: that scroll is complete.
                completed.push(state.element_id);
            }
            t < 1.0
        });
        self.smooth_scrolls = states;
        for id in completed {
            self.queue_scrollend_event(id);
        }
        self.settle_user_scroll_ends(now);
        if !self.smooth_scrolls.is_empty() {
            self.needs_animation_frame = true;
        }
        update
    }

    /// `document.elementFromPoint(x, y)` — viewport coordinates to topmost element.
    pub fn element_from_point(&self, x: f32, y: f32) -> Option<u32> {
        if !self.viewport_contains_element_query(x, y) {
            return None;
        }
        self.pointer_hit((x + self.scroll_x, y + self.scroll_y), 0)
    }

    /// Return eligible target elements in topmost-first paint order.
    pub fn elements_from_point(&self, x: f32, y: f32) -> Vec<u32> {
        self.elements_from_point_in_scope(x, y, self.document_node())
    }

    pub(crate) fn elements_from_point_in_scope(&self, x: f32, y: f32, scope: u32) -> Vec<u32> {
        if !self.viewport_contains_element_query(x, y) {
            return Vec::new();
        }
        if let Some(root) = self.render_suppressed_pointer_target() {
            return self.retarget_hit_to_scope(root, scope).into_iter().collect();
        }

        let client = (x, y);
        let point = (x + self.scroll_x, y + self.scroll_y);
        let layout = crate::layout::hit_test::HitTestContext::for_document(self);
        let mut hit_nodes = Vec::new();
        let mut seen_boxes = std::collections::HashSet::new();
        let mut push = |source: Option<u32>, owner| {
            if source.is_some_and(|source| !seen_boxes.insert(source)) || self.is_inert(owner) {
                return;
            }
            let Some(owner) = self.retarget_hit_to_scope(owner, scope) else { return };
            if hit_nodes.last() != Some(&owner) {
                hit_nodes.push(owner);
            }
        };
        if let Some(owner) = self.view_transition_hit(point, 0) {
            // The transition layer is a separate paint source from the root box.
            push(None, owner);
        }
        let normal = self.active_modal_dialog().is_none().then_some(&self.root);
        let roots = self.top_layer_nodes().iter().rev().filter_map(|&id| self.find_webcore(id))
            .filter(|node| node.rendered_in_top_layer()).chain(normal);
        for root in roots {
            for hit in crate::layout::hit_test::ordered_boxes_at(root, point, client, &layout) {
                if hit.svg_container {
                    for target in self.ordered_svg_descendants_at(hit.owner, client, &layout) {
                        push(Some(target), target);
                    }
                }
                if hit.emit_owner {
                    push(hit.source, hit.owner);
                }
            }
        }
        if scope == self.document_node()
            && let Some(root) = self.root_element_id()
            && hit_nodes.last() != Some(&root)
        {
            hit_nodes.push(root);
        }
        hit_nodes
    }

    fn retarget_hit_to_scope(&self, mut owner: u32, scope: u32) -> Option<u32> {
        loop {
            if self.node_type(owner) != 1 {
                return None;
            }
            if let Some(mut node) = self.arena.try_get(NodeId(owner)) {
                let mut root = NodeId(owner);
                while let Some(parent) = self.arena.try_get(node.parent) {
                    root = node.parent;
                    node = parent;
                }
                let query_root = if root.0 == self.root.node_id { self.document_node() } else { root.0 };
                if query_root == scope {
                    return Some(owner);
                }
                owner = self.arena.host_of_shadow_root(root)?.0;
                continue;
            }
            let mut root = owner;
            while self.host_of_shadow_root(root).is_none() {
                let parent = self.parent_node(root);
                if parent == 0 || parent == root { break; }
                root = parent;
            }
            if root == scope {
                return Some(owner);
            }
            owner = self.host_of_shadow_root(root)?;
        }
    }

    fn viewport_contains_element_query(&self, x: f32, y: f32) -> bool {
        if self.viewport_w <= 0.0 || self.viewport_h <= 0.0
            || !(0.0..=self.viewport_w).contains(&x)
            || !(0.0..=self.viewport_h).contains(&y)
        {
            return false;
        }
        let scrollbar = self.root.style.scrollbar_width_px();
        if scrollbar <= 0.0 { return true; }

        // The viewport painter draws a track only when the axis overflows
        // and permits scrolling. Avoid consulting extents for interior hits.
        if x > self.viewport_w - scrollbar
            && !self.viewport_y_scroll_locked()
            && self.cached_scroll_height() > self.viewport_h
        {
            return false;
        }
        if y > self.viewport_h - scrollbar
            && !self.viewport_x_scroll_locked()
            && self.cached_scroll_width() > self.viewport_w
        {
            return false;
        }
        true
    }

    pub(crate) fn viewport_pointer_hit(&self, x: f32, y: f32) -> Option<u32> {
        if !x.is_finite() || !y.is_finite() || x < 0.0 || y < 0.0 {
            return None;
        }
        self.pointer_hit((x + self.scroll_x, y + self.scroll_y), 0)
    }

    /// `MediaQueryList.matches` for `query` now, without a live list.
    pub fn match_media(&self, query: &str) -> MediaQueryList {
        MediaQueryList {
            media: query.to_string(),
            matches: self.evaluate_media_query(query),
            target: 0,
        }
    }

    fn evaluate_media_query(&self, query: &str) -> bool {
        self.stylesheet_media_matches(query)
    }

    /// `window.matchMedia(query)`: a live `MediaQueryList`. Add `change`
    /// listeners on its `target`; [`Self::report_media_query_changes`] fires them.
    pub fn match_media_list(&mut self, query: &str) -> MediaQueryList {
        let target = crate::dom::events::MEDIA_QUERY_LIST_TARGET_FIRST
            - self.media_query_lists.len() as u32;
        let matches = self.evaluate_media_query(query);
        if crate::dom::events::is_media_query_list_target(target) {
            self.media_query_lists.push(MediaQueryListState { target, media: query.to_string(), matches });
        }
        MediaQueryList { media: query.to_string(), matches, target }
    }

    /// The current `matches` of a live list.
    pub fn media_query_list_matches(&self, target: u32) -> Option<bool> {
        self.media_query_lists.iter().find(|list| list.target == target).map(|list| list.matches)
    }

    /// cssom-view-1 §4.2 "evaluate media queries and report changes": every
    /// live list whose `matches` changed fires `change` (a
    /// `MediaQueryListEvent` carrying `media` and `matches`), in creation order.
    pub fn report_media_query_changes(&mut self) {
        let mut changed = Vec::new();
        for index in 0..self.media_query_lists.len() {
            let matches = self.evaluate_media_query(&self.media_query_lists[index].media);
            let list = &mut self.media_query_lists[index];
            if list.matches != matches {
                list.matches = matches;
                changed.push((list.target, list.media.clone(), matches));
            }
        }
        for (target, media, matches) in changed {
            let mut event = crate::dom::events::DomEvent::new("change", target);
            event.bubbles = false;
            event.cancelable = false;
            event.media = media;
            event.matches = matches;
            self.dispatch_dom_event(&mut event);
        }
    }

    /// SVGAnimationElement.beginElement().
    pub fn svg_begin_element(&mut self, id: u32) -> bool {
        self.svg_begin_element_at(id, 0.0)
    }

    /// SVGAnimationElement.beginElementAt(offset).
    pub fn svg_begin_element_at(&mut self, id: u32, offset_s: f32) -> bool {
        self.push_svg_animation_control(id, "begin", offset_s)
    }

    /// SVGAnimationElement.endElement().
    pub fn svg_end_element(&mut self, id: u32) -> bool {
        self.svg_end_element_at(id, 0.0)
    }

    /// SVGAnimationElement.endElementAt(offset).
    pub fn svg_end_element_at(&mut self, id: u32, offset_s: f32) -> bool {
        self.push_svg_animation_control(id, "end", offset_s)
    }

    /// SVGAnimationElement.targetElement.
    pub fn svg_animation_target_element(&self, id: u32) -> Option<u32> {
        let animation_path = self
            .find_webcore(id)
            .filter(|node| is_svg_animation_dom_tag(&node.tag))
            .and_then(|node| node.svg_tree_path.clone())?;
        let svg_root = find_svg_owner_for_node(&self.root, id)?;
        let doc = svg_root.svg_document.as_deref()?;
        let target_path =
            crate::svg::animation::animation_target_path_for_path(doc, &animation_path)?;
        find_projected_svg_node_id_for_path(svg_root, &target_path)
    }

    /// SVGAnimationElement.getStartTime().
    pub fn svg_animation_start_time(&self, id: u32) -> Option<f32> {
        let animation_path = self
            .find_webcore(id)
            .filter(|node| is_svg_animation_dom_tag(&node.tag))
            .and_then(|node| node.svg_tree_path.clone())?;
        let svg_root = find_svg_owner_for_node(&self.root, id)?;
        let doc = svg_root.svg_document.as_deref()?;
        let elapsed = svg_animation_elapsed_seconds(svg_root);
        crate::svg::animation::animation_start_seconds_for_path(
            doc,
            &animation_path,
            elapsed,
            &svg_root.svg_animation_controls,
        )
    }

    /// SVGAnimationElement.getCurrentTime().
    pub fn svg_animation_current_time(&self, id: u32) -> Option<f32> {
        let svg_root = find_svg_owner_for_node(&self.root, id)?;
        Some(svg_animation_elapsed_seconds(svg_root))
    }

    /// Whether this SVG fragment's animation clock is held (SVG 1.1 §5.11.2).
    pub fn svg_animations_paused(&self, id: u32) -> bool {
        find_svg_owner_for_node(&self.root, id)
            .and_then(|root| root.svg_document.as_deref())
            .is_some_and(|doc| doc.timing_sample.paused_elapsed().is_some())
    }

    /// Hold or resume the SVG fragment's current animation time.
    pub fn svg_set_animations_paused(&mut self, id: u32, paused: bool) -> bool {
        let now = svg_animation_clock();
        let Some(root) = find_svg_owner_for_node_mut(&mut self.root, id) else { return false };
        let elapsed = crate::svg::animation::svg_animation_elapsed_at(root, now);
        let Some(doc) = root.svg_document.as_deref_mut() else { return false };
        if paused == doc.timing_sample.paused_elapsed().is_some() { return true; }
        if paused {
            doc.timing_sample.pause(elapsed);
        } else {
            let Some(start) = now.checked_sub(std::time::Duration::from_secs_f32(elapsed)) else { return false };
            root.svg_animation_start_time = Some(start);
            doc.timing_sample.clear_pause();
        }
        self.needs_animation_frame = true;
        true
    }

    /// `SVGSVGElement.setCurrentTime(seconds)` (SVG 1.1 §5.11.2): seeks the
    /// document time container of the `<svg>` that owns `id` to `seconds`
    /// (negative values clamp to 0), so the next sample is taken there.
    pub fn svg_set_current_time(&mut self, id: u32, seconds: f32) -> bool {
        let now = svg_animation_clock();
        let Some(svg_root) = find_svg_owner_for_node_mut(&mut self.root, id) else {
            return false;
        };
        let Some(start) = now.checked_sub(std::time::Duration::from_secs_f32(seconds.max(0.0))) else {
            return false;
        };
        svg_root.svg_animation_start_time = Some(start);
        if let Some(doc) = svg_root.svg_document.as_deref_mut() {
            doc.timing_sample.seek(seconds.max(0.0));
        }
        self.style_dirty |= crate::svg::animation::svg_class_changes_at(svg_root, seconds.max(0.0));
        self.needs_animation_frame = true;
        true
    }

    /// SVGAnimationElement.getSimpleDuration().
    pub fn svg_animation_simple_duration(&self, id: u32) -> Option<f32> {
        let animation_path = self
            .find_webcore(id)
            .filter(|node| is_svg_animation_dom_tag(&node.tag))
            .and_then(|node| node.svg_tree_path.clone())?;
        let svg_root = find_svg_owner_for_node(&self.root, id)?;
        let doc = svg_root.svg_document.as_deref()?;
        crate::svg::animation::animation_simple_duration_seconds_for_path(doc, &animation_path)
    }

    fn push_svg_animation_control(&mut self, id: u32, kind: &str, offset_s: f32) -> bool {
        let Some(animation_path) = self
            .find_webcore(id)
            .filter(|node| is_svg_animation_dom_tag(&node.tag))
            .and_then(|node| node.svg_tree_path.clone())
        else {
            return false;
        };
        let now = svg_animation_clock();
        let Some(svg_root) = find_svg_owner_for_node_mut(&mut self.root, id) else {
            return false;
        };
        svg_root.svg_animation_start_time.get_or_insert(now);
        let elapsed = crate::svg::animation::svg_animation_elapsed_at(svg_root, now);
        let (ended, began) = if let Some(doc) = svg_root.svg_document.as_deref() {
            crate::svg::animation::push_svg_animation_control(doc, &mut svg_root.svg_animation_controls,
                animation_path, kind, elapsed, offset_s)
        } else {
            svg_root.svg_animation_controls.push((animation_path, kind.to_string(), elapsed + offset_s));
            (false, false)
        };
        if let Some(doc) = svg_root.svg_document.as_deref_mut() {
            doc.timing_sample.record_control(elapsed, id, ended, began);
        }
        self.style_dirty |= crate::svg::animation::svg_class_changes_at(svg_root, elapsed);
        self.needs_animation_frame = true;
        if ended {
            self.queue_element_task(crate::types::task_queue::TaskSource::DomManipulation, id, "endEvent");
        }
        if began {
            self.queue_element_task(crate::types::task_queue::TaskSource::DomManipulation, id, "beginEvent");
        }
        true
    }

    /// Queue SVG eventbase instance times for animations targeting this node.
    pub(crate) fn svg_trigger_event(&mut self, target_id: u32, event_name: &str) -> bool {
        let Some(event_target_path) = self
            .find_webcore(target_id)
            .and_then(|node| node.svg_tree_path.clone())
        else {
            return false;
        };

        let now = svg_animation_clock();
        let Some(svg_root) = find_svg_owner_for_node_mut(&mut self.root, target_id) else {
            return false;
        };
        let Some(doc) = svg_root.svg_document.clone() else {
            return false;
        };
        svg_root.svg_animation_start_time.get_or_insert(now);
        let elapsed = crate::svg::animation::svg_animation_elapsed_at(svg_root, now);
        let controls = crate::svg::animation::animation_controls_for_event(
            &doc,
            &event_target_path,
            event_name,
            elapsed,
        );
        if controls.is_empty() {
            return false;
        }
        svg_root.svg_animation_controls.extend(controls);
        true
    }

    /// Queue SVG eventbase instance times for DOM events fired by non-SVG nodes.
    pub(crate) fn svg_trigger_event_from_dom_id(
        &mut self,
        target_id: u32,
        event_name: &str,
    ) -> bool {
        let Some(event_target_id) = self.get_attribute(target_id, "id") else {
            return false;
        };
        if event_target_id.is_empty() {
            return false;
        }

        fn collect_svg_roots(node: &WebCore, out: &mut Vec<u32>) {
            if node.svg_document.is_some() {
                out.push(node.node_id);
            }
            for child in &node.children {
                collect_svg_roots(child, out);
            }
        }

        let mut svg_root_ids = Vec::new();
        collect_svg_roots(&self.root, &mut svg_root_ids);
        let now = svg_animation_clock();
        let mut changed = false;
        for svg_root_id in svg_root_ids {
            let Some(svg_root) = self.find_webcore_mut(svg_root_id) else {
                continue;
            };
            let Some(doc) = svg_root.svg_document.clone() else {
                continue;
            };
            svg_root.svg_animation_start_time.get_or_insert(now);
            let elapsed = crate::svg::animation::svg_animation_elapsed_at(svg_root, now);
            let controls = crate::svg::animation::animation_controls_for_external_event_id(
                &doc,
                &event_target_id,
                event_name,
                elapsed,
            );
            if controls.is_empty() {
                continue;
            }
            svg_root.svg_animation_controls.extend(controls);
            changed = true;
        }
        changed
    }

    /// Queue SVG eventbase instance times for every projected SVG node.
    pub(crate) fn svg_trigger_projected_tree_event(&mut self, event_name: &str) -> bool {
        fn collect_projected_svg_node_ids(node: &WebCore, out: &mut Vec<u32>) {
            if node.node_id != 0 && node.svg_tree_path.is_some() {
                out.push(node.node_id);
            }
            for child in &node.children {
                collect_projected_svg_node_ids(child, out);
            }
        }

        let mut ids = Vec::new();
        collect_projected_svg_node_ids(&self.root, &mut ids);
        ids.into_iter()
            .any(|id| self.svg_trigger_event(id, event_name))
    }

    /// Queue document-level SVG `accessKey(...)` SMIL instance times.
    pub(crate) fn svg_trigger_access_key(&mut self, key: &str) -> bool {
        if key.is_empty() {
            return false;
        }
        let now = svg_animation_clock();
        let mut queued = false;

        fn walk(node: &mut crate::types::WebCore, key: &str, now: std::time::Instant) -> bool {
            let mut queued = false;
            if let Some(doc) = node.svg_document.clone() {
                node.svg_animation_start_time.get_or_insert(now);
                let elapsed = crate::svg::animation::svg_animation_elapsed_at(node, now);
                let controls =
                    crate::svg::animation::animation_controls_for_access_key(&doc, key, elapsed);
                if !controls.is_empty() {
                    node.svg_animation_controls.extend(controls);
                    queued = true;
                }
            }
            for child in &mut node.children {
                queued |= walk(child, key, now);
            }
            if let Some(shadow) = &mut node.shadow_root {
                for child in &mut shadow.children {
                    queued |= walk(child, key, now);
                }
            }
            queued
        }

        queued |= walk(&mut self.root, key, now);
        queued
    }

    // ── Internal helpers ──

    /// Find a shared reference to an WebCore by node_id.
    ///
    /// Uses validated index paths for attached nodes, while detached subtrees
    /// remain searchable before they are inserted into the document.
    /// The top of `id`'s arena parent chain (0 for a node not in the arena).
    pub(crate) fn arena_root_of(&self, id: u32) -> u32 {
        let mut cur = NodeId(id);
        while let Some(node) = self.arena.try_get(cur) {
            if node.parent.is_none() {
                return cur.0;
            }
            cur = node.parent;
        }
        0
    }

    pub(crate) fn find_webcore(&self, id: u32) -> Option<&WebCore> {
        // `pending_nodes` FIRST. A node created but not yet inserted is not in
        // the tree, and the ordinary DOM idiom writes to it before it ever is:
        //
        //     el = createElement(); el.setAttribute(..); parent.appendChild(el)
        //
        // Searching only `root` made every such write vanish from the render
        // box while still reaching the arena — so `getAttribute` (arena) agreed
        // and `getElementById` (render tree) did not.
        if self.pending_nodes.contains_key(&id) {
            return self.pending_nodes.get(&id);
        }
        let top = if self.pending_nodes.is_empty() && self.template_contents.is_empty() {
            0
        } else {
            self.arena_root_of(id)
        };
        // A template's content is not in the document nor among its live
        // detached roots (`dom::template`).
        if self.template_contents.contains_key(&top) {
            return self.find_in_template_content(id);
        }
        // **A DETACHED SUBTREE IS STILL A TREE.**
        //
        // `pending_nodes` holds detached ROOTS. The moment a node is appended
        // into one it stops being a root and lives in that box's `children`,
        // so a map lookup no longer finds it — and neither does a walk from
        // `root`, because none of it is in the document yet.
        //
        // That is the ordinary idiom one level deeper, and it is what
        // `innerHTML` on a detached element does for every tag after the
        // first: build the subtree, then insert it. Without this the parser
        // could attach a control's direct children and nothing below them —
        // a `<table>` kept its `<thead>` nowhere, and a `<button>`'s own TEXT
        // was dropped, so composed chrome came out as empty boxes.
        fn find_pending<'a>(nodes: &'a [WebCore], id: u32) -> Option<&'a WebCore> {
            for node in nodes {
                if node.node_id == id {
                    return Some(node);
                }
                if let Some(found) = find_pending(&node.children, id) {
                    return Some(found);
                }
            }
            None
        }
        // A node whose arena parent chain ends at the document element is in
        // the document, not in a detached subtree: skip the walk, which would
        // otherwise visit every parked subtree (template contents among them)
        // on each lookup.
        if !self.pending_nodes.is_empty() && top != self.root.node_id {
            for pending in self.pending_nodes.values() {
                if let Some(found) = find_pending(std::slice::from_ref(pending), id) {
                    return Some(found);
                }
            }
        }
        self.get_box_by_id(id).or_else(|| {
            // A slot's own children parked while it shows assigned nodes
            // (`ShadowRoot::slot_own_children`) are still DOM nodes: script
            // may write to them, and the box must carry the write back.
            if !self.arena.has_shadow_roots() { return None; }
            fn within(node: &WebCore, id: u32) -> Option<&WebCore> {
                if node.node_id == id { return Some(node); }
                node.children.iter().find_map(|c| within(c, id))
            }
            fn parked(node: &WebCore, id: u32) -> Option<&WebCore> {
                if let Some(sr) = node.shadow_root.as_deref() {
                    for (_, boxes) in &sr.slot_own_children {
                        if let Some(found) = boxes.iter().find_map(|b| within(b, id)) { return Some(found); }
                    }
                    if let Some(found) = sr.children.iter().find_map(|c| parked(c, id)) { return Some(found); }
                }
                node.children.iter().find_map(|c| parked(c, id))
            }
            parked(&self.root, id)
        })
    }

    /// Find a mutable reference to an WebCore by node_id.
    ///
    /// Checks `pending_nodes` first, for the reason spelled out on
    /// `find_webcore` — a detached node is still a legal target for
    /// `setAttribute`, `setTextContent` and a style write.
    /// `find_webcore_mut` for a caller about to set the node's `layout_dirty`:
    /// its ancestors are marked first so `has_dirty_layout` stays O(1).
    pub(crate) fn find_webcore_for_layout_mut(&mut self, id: u32) -> Option<&mut WebCore> {
        // Detached and template-content nodes have no layout ancestors.
        if !self.pending_nodes.contains_key(&id) && self.template_content_root(id).is_none() {
            self.propagate_dirty_layout(id);
        }
        self.find_webcore_mut(id)
    }

    pub(crate) fn find_webcore_mut(&mut self, id: u32) -> Option<&mut WebCore> {
        if self.pending_nodes.contains_key(&id) {
            return self.pending_nodes.get_mut(&id);
        }
        if self.template_content_root(id).is_some() {
            return self.find_in_template_content_mut(id);
        }
        if let Some(path) = self.node_index.get(&id) {
            let mut node = &self.root;
            let mut valid = true;
            for step in path {
                if let Some(child) = node.children.get(*step as usize) {
                    node = child;
                } else {
                    valid = false;
                    break;
                }
            }
            if valid && node.node_id == id {
                let mut node = &mut self.root;
                for step in path {
                    node = &mut node.children[*step as usize];
                }
                return Some(node);
            }
        }
        // Shadow trees too — see the note in `find_webcore`.
        fn walk(node: &mut WebCore, id: u32) -> Option<&mut WebCore> {
            if node.node_id == id {
                return Some(node);
            }
            if let Some(sr) = node.shadow_root.as_mut() {
                for child in &mut sr.children {
                    if let Some(found) = walk(child, id) {
                        return Some(found);
                    }
                }
            }
            for child in &mut node.children {
                if let Some(found) = walk(child, id) {
                    return Some(found);
                }
            }
            None
        }
        // The same detached-subtree search `find_webcore` explains, and the
        // half that actually loses nodes: `append_child` takes the child OUT of
        // `pending_nodes` before asking for its parent, so a parent this cannot
        // find means the child is already gone and is dropped in silence.
        //
        // Found in two passes because the owning root has to be identified
        // before the map can be borrowed mutably to walk into it.
        fn contains(node: &WebCore, id: u32) -> bool {
            node.node_id == id
                || node
                    .shadow_root
                    .as_ref()
                    .map(|sr| sr.children.iter().any(|c| contains(c, id)))
                    .unwrap_or(false)
                || node.children.iter().any(|child| contains(child, id))
        }
        let owner = self
            .pending_nodes
            .iter()
            .find(|(_, pending)| contains(pending, id))
            .map(|(key, _)| *key);
        if let Some(owner) = owner {
            return self
                .pending_nodes
                .get_mut(&owner)
                .and_then(|pending| walk(pending, id));
        }
        // Parked slot children too (see `find_webcore`).
        fn parked(node: &mut WebCore, id: u32) -> Option<&mut WebCore> {
            if let Some(sr) = node.shadow_root.as_deref_mut() {
                let crate::types::ShadowRoot { children, slot_own_children, .. } = sr;
                for (_, boxes) in slot_own_children.iter_mut() {
                    for b in boxes.iter_mut() {
                        if let Some(found) = walk(b, id) { return Some(found); }
                    }
                }
                for child in children.iter_mut() {
                    if let Some(found) = parked(child, id) { return Some(found); }
                }
            }
            node.children.iter_mut().find_map(|c| parked(c, id))
        }
        let has_shadow = self.arena.has_shadow_roots();
        if has_shadow && !contains(&self.root, id) {
            return parked(&mut self.root, id);
        }
        walk(&mut self.root, id)
    }

    /// Detach an WebCore from its parent in the tree, returning the detached box.
    fn detach_webcore(&mut self, id: u32) -> Option<WebCore> {
        if self.template_content_root(id).is_some() {
            return self.detach_from_template_content(id);
        }
        // Shadow trees too (`TreeSlot::Shadow`): their nodes are children of
        // a `ShadowRoot` or of a shadow element, never of the light tree.
        fn walk(node: &mut WebCore, id: u32) -> Option<WebCore> {
            if let Some(idx) = node.children.iter().position(|c| c.node_id == id) {
                return Some(node.children.remove(idx));
            }
            if let Some(sr) = node.shadow_root.as_mut() {
                if let Some(idx) = sr.children.iter().position(|c| c.node_id == id) {
                    return Some(sr.children.remove(idx));
                }
                for child in &mut sr.children {
                    if let Some(found) = walk(child, id) {
                        return Some(found);
                    }
                }
            }
            for child in &mut node.children {
                if let Some(found) = walk(child, id) {
                    return Some(found);
                }
            }
            None
        }
        for pending in self.pending_nodes.values_mut() {
            if let Some(found) = walk(pending, id) {
                return Some(found);
            }
        }
        walk(&mut self.root, id)
    }
}

// ─── Helpers ────────────────────────────────────────────────────────────────

/// Whether `node`'s subtree holds a `<style>` or `<link>`, which feed a
/// shadow tree's stylesheet (`Document::resync_shadow_style_sources`).
fn has_style_source(node: &WebCore) -> bool {
    matches!(node.tag.as_str(), "style" | "link") || node.children.iter().any(has_style_source)
}

/// Where a node's tree links live (`Document::tree_slot`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TreeSlot {
    /// The light tree, or detached: the arena holds the links.
    Arena,
    /// Inside `host`'s shadow tree, or its shadow root: the render tree holds
    /// the links. `in_arena` is true for an arena node moved into the tree,
    /// whose arena record keeps its own subtree's links.
    Shadow { host: u32, in_arena: bool },
    /// A shadow-id node outside every shadow tree: removed (in
    /// `pending_nodes`), or moved into the light tree, where only the render
    /// tree holds it (the arena has no record to link).
    Detached,
}

fn is_svg_animation_dom_tag(tag: &str) -> bool {
    matches!(
        tag,
        "animate"
            | "animatecolor"
            | "animateColor"
            | "animatetransform"
            | "animateTransform"
            | "animatemotion"
            | "animateMotion"
            | "set"
    )
}

fn find_svg_owner_for_node(node: &WebCore, id: u32) -> Option<&WebCore> {
    if node.svg_document.is_some() && webcore_contains_node_id(node, id) {
        return Some(node);
    }
    for child in &node.children {
        if let Some(found) = find_svg_owner_for_node(child, id) {
            return Some(found);
        }
    }
    None
}

fn find_svg_owner_for_node_mut(node: &mut WebCore, id: u32) -> Option<&mut WebCore> {
    if node.svg_document.is_some() && webcore_contains_node_id(node, id) {
        return Some(node);
    }
    for child in &mut node.children {
        if let Some(found) = find_svg_owner_for_node_mut(child, id) {
            return Some(found);
        }
    }
    None
}

fn webcore_contains_node_id(node: &WebCore, id: u32) -> bool {
    if node.node_id == id {
        return true;
    }
    if node
        .shadow_root
        .as_ref()
        .map(|shadow| {
            shadow
                .children
                .iter()
                .any(|child| webcore_contains_node_id(child, id))
        })
        .unwrap_or(false)
    {
        return true;
    }
    node.children
        .iter()
        .any(|child| webcore_contains_node_id(child, id))
}

fn find_projected_svg_node_id_for_path(node: &WebCore, path: &[usize]) -> Option<u32> {
    if node
        .svg_tree_path
        .as_deref()
        .is_some_and(|found| found == path)
    {
        return Some(node.node_id);
    }
    if let Some(shadow) = &node.shadow_root {
        for child in &shadow.children {
            if let Some(found) = find_projected_svg_node_id_for_path(child, path) {
                return Some(found);
            }
        }
    }
    for child in &node.children {
        if let Some(found) = find_projected_svg_node_id_for_path(child, path) {
            return Some(found);
        }
    }
    None
}

fn svg_animation_elapsed_seconds(svg_root: &WebCore) -> f32 {
    crate::svg::animation::svg_animation_elapsed_at(svg_root, svg_animation_clock())
}

/// The instant SVG animations sample at: the wall clock, or under test the
/// frame clock layout ticks them with (`inset_animation_work_tests::now`).
fn svg_animation_clock() -> std::time::Instant {
    let now = std::time::Instant::now();
    #[cfg(any(test, feature = "replay"))]
    let now = crate::frame::inset_animation_work_tests::now().unwrap_or(now);
    now
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct InlineStyleDecl {
    pub(super) name: String,
    pub(super) value: String,
    pub(super) important: bool,
}

/// The stored (folded) declarations of an inline `style` attribute; see
/// `style_declaration::Block` for the CSSOM model built on them.
fn parse_inline_style(style: &str) -> Vec<InlineStyleDecl> {
    super::style_declaration::Block::parse(style).decls
}

/// Authored declarations in source order, before shorthand expansion.
pub(super) fn raw_inline_declarations(style: &str) -> Vec<InlineStyleDecl> {
    crate::css::parser::split_declarations(style)
        .into_iter()
        .filter_map(|decl| {
            let decl = decl.trim();
            if decl.is_empty() {
                return None;
            }
            let colon = decl.find(':')?;
            let name = decl[..colon].trim().to_ascii_lowercase();
            let (value, important) = split_important_suffix(decl[colon + 1..].trim());
            let mut declaration = InlineStyleDecl {
                name,
                value,
                important,
            };
            if let Some(longhand) = crate::css::break_property_longhand(&declaration.name) {
                if let Some(value) = crate::css::break_cssom_value(&declaration.name, &declaration.value, false) {
                    declaration.name = longhand.into();
                    declaration.value = value;
                } else if !crate::css::parser::declaration_is_valid(&declaration.name, &declaration.value) {
                    return None;
                }
            }
            Some(declaration)
        })
        .collect()
}

/// One authored declaration as the longhands (or pending shorthand) it sets.
pub(super) fn expand_inline_declaration(declaration: InlineStyleDecl) -> Vec<InlineStyleDecl> {
    if crate::css::grid_parse::placement_indices(crate::css::properties::resolve(&declaration.name)).is_some() {
        if let Some(expanded) = crate::css::grid_parse::placement_inline_expansion(&declaration.name, &declaration.value) {
            return expanded.into_iter().map(|(name, value)| InlineStyleDecl {
                name: name.into(), value, important: declaration.important,
            }).collect::<Vec<_>>();
        }
        return if crate::css::parser::declaration_is_valid(&declaration.name, &declaration.value) {
            vec![declaration]
        } else { Vec::new() };
    }
    if declaration.name == "text-decoration" {
        if let Some(expanded) = crate::css::value_parse::decoration_inline_expansion(&declaration.value) {
            return expanded.into_iter().map(|(name, value)| InlineStyleDecl {
                name: name.into(), value, important: declaration.important,
            }).collect::<Vec<_>>();
        }
        return if crate::css::parser::declaration_is_valid(&declaration.name, &declaration.value) {
            vec![declaration]
        } else { Vec::new() };
    }
    if is_scroll_spacing_pair_property(&declaration.name) {
        if let Some(expanded) = expand_scroll_spacing_pair(&declaration.name, &declaration.value) {
            return expanded.into_iter().map(|(name, value)| InlineStyleDecl {
                name: name.into(), value, important: declaration.important,
            }).collect::<Vec<_>>();
        }
        return if crate::css::parser::declaration_is_valid(&declaration.name, &declaration.value) {
            vec![declaration]
        } else { Vec::new() };
    }
    if let Some(expanded) = crate::dom::computed_style::expand_grid_shorthand(
        &declaration.name, &declaration.value)
    {
        expanded.into_iter().map(|(name, value)| InlineStyleDecl {
            name: name.into(), value, important: declaration.important,
        }).collect::<Vec<_>>()
    } else {
        let id = crate::css::properties::resolve(&declaration.name);
        if let Some(expanded) = crate::css::box_alignment::inline_expansion(id, &declaration.value) {
            expanded.into_iter().map(|(name, value)| InlineStyleDecl {
                name: name.into(), value, important: declaration.important,
            }).collect()
        } else if crate::css::box_alignment::is_property(id) {
            if let Some(parsed) = crate::css::box_alignment::parse(id, &declaration.value) {
                vec![InlineStyleDecl { value: parsed.value.serialize(), ..declaration }]
            } else if crate::css::parser::declaration_is_valid(&declaration.name, &declaration.value) {
                vec![declaration]
            } else { Vec::new() }
        } else { super::style_declaration::expand_authored(declaration) }
    }
}

#[cfg(test)]
mod grid_cssom_integration_tests {
    #[test]
    fn grid_cssom_six_longhands_priority_removal_and_atomic_invalid_set() {
        let mut doc = crate::parse_html("<div id=g style='gap:9px'></div>");
        let id = doc.get_element_by_id("g").unwrap();
        doc.set_style_property(id, "grid", "auto-flow dense 12px 24px / 80px 1fr !important");
        for (name, value) in [("grid-template-rows", "none"), ("grid-template-columns", "80px 1fr"),
            ("grid-template-areas", "none"), ("grid-auto-rows", "12px 24px"),
            ("grid-auto-columns", "auto"), ("grid-auto-flow", "dense")]
        {
            assert_eq!(doc.get_style_property(id, name).as_deref(), Some(value), "{name}");
            assert_eq!(doc.get_style_property_priority(id, name).as_deref(), Some("important"));
        }
        assert_eq!(doc.get_style_property_priority(id, "grid").as_deref(), Some("important"));
        assert_eq!(doc.get_style_property(id, "grid").as_deref(), Some("auto-flow dense 12px 24px / 80px 1fr"));
        let before = doc.get_attribute(id, "style");
        doc.set_style_property(id, "grid", "auto-flow auto-flow / 30px");
        assert_eq!(doc.get_attribute(id, "style"), before);
        doc.set_style_property(id, "grid-template", "20px / 40px");
        assert_eq!(doc.get_style_property(id, "grid-auto-rows").as_deref(), Some("12px 24px"));
        assert_eq!(doc.get_style_property(id, "grid").as_deref(), Some(""));
        assert_eq!(doc.remove_style_property(id, "grid-template").as_deref(), Some("20px / 40px"));
        assert!(doc.get_style_property(id, "grid-template-rows").is_none());
        doc.remove_style_property(id, "grid");
        assert!(doc.get_style_property(id, "grid-auto-rows").is_none());
        assert_eq!(doc.get_style_property(id, "gap").as_deref(), Some("9px"));
    }

    #[test]
    fn grid_cssom_authored_order_wide_keywords_and_pending_shorthand() {
        let mut doc = crate::parse_html("<div id=g style='grid-auto-rows:99px;grid:20px / 40px;grid-auto-rows:7px'></div>");
        let id = doc.get_element_by_id("g").unwrap();
        assert_eq!(doc.get_style_property(id, "grid-auto-rows").as_deref(), Some("7px"));
        doc.set_style_property(id, "grid", "inherit");
        for name in crate::dom::computed_style::GRID_LONGHANDS {
            assert_eq!(doc.get_style_property(id, name).as_deref(), Some("inherit"));
        }
        assert_eq!(doc.get_style_property(id, "grid").as_deref(), Some("inherit"));
        doc.set_style_property(id, "grid", "var(--tracks) !important");
        assert_eq!(doc.get_style_property(id, "grid").as_deref(), Some("var(--tracks)"));
        assert_eq!(doc.get_style_property(id, "grid-auto-rows").as_deref(), Some(""));
        assert_eq!(doc.get_style_property_priority(id, "grid-auto-rows").as_deref(), Some("important"));
    }
}

#[cfg(test)]
mod scroll_spacing_cssom_tests {
    use crate::types::{ComputedStyle, CssLength};

    #[test]
    fn scroll_spacing_cssom_pairs_expand_reconstruct_remove_and_reject_atomically() {
        for property in ["scroll-padding-block", "scroll-padding-inline", "scroll-margin-block", "scroll-margin-inline"] {
            let mut doc = crate::parse_html("<div id=s></div>");
            let id = doc.get_element_by_id("s").unwrap();
            let names = super::scroll_spacing_pair_longhands(property).unwrap();
            doc.set_style_property(id, property, "1px 2px");
            assert_eq!(doc.get_style_property(id, names[0]).as_deref(), Some("1px"));
            assert_eq!(doc.get_style_property(id, names[1]).as_deref(), Some("2px"));
            doc.set_style_property(id, names[0], "3px");
            assert_eq!(doc.get_style_property(id, property).as_deref(), Some("3px 2px"));
            let before = doc.get_attribute(id, "style").unwrap().to_owned();
            doc.set_style_property(id, property, "4px invalid");
            assert_eq!(doc.get_attribute(id, "style").unwrap(), before);
            assert_eq!(doc.remove_style_property(id, property).as_deref(), Some("3px 2px"));
            assert!(doc.get_style_property(id, names[0]).is_none());
            assert!(doc.get_style_property(id, names[1]).is_none());
            doc.set_style_property(id, property, "5px");
            assert_eq!(doc.get_style_property(id, property).as_deref(), Some("5px"));
            doc.set_style_property(id, property, "");
            assert!(doc.get_style_property(id, names[0]).is_none());
            assert!(doc.get_style_property(id, names[1]).is_none());
        }
    }

    #[test]
    fn scroll_spacing_cssom_authored_pairs_priority_and_wide_keywords() {
        let mut doc = crate::parse_html("<div id=s style='scroll-margin-inline:1px 2px!important;scroll-margin-inline-start:9px'></div>");
        let id = doc.get_element_by_id("s").unwrap();
        assert_eq!(doc.get_style_property(id, "scroll-margin-inline").as_deref(), Some("1px 2px"));
        assert_eq!(doc.get_style_property_priority(id, "scroll-margin-inline").as_deref(), Some("important"));
        doc.set_style_property(id, "scroll-margin-inline-start", "3px");
        assert_eq!(doc.get_style_property(id, "scroll-margin-inline").as_deref(), Some(""));
        assert_eq!(doc.get_style_property_priority(id, "scroll-margin-inline").as_deref(), Some(""));
        doc.set_style_property(id, "scroll-margin-inline", "inherit !important");
        assert_eq!(doc.get_style_property(id, "scroll-margin-inline").as_deref(), Some("inherit"));
        assert_eq!(doc.get_style_property(id, "scroll-margin-inline-end").as_deref(), Some("inherit"));
        doc.set_style_property(id, "scroll-margin-inline-start", "initial !important");
        assert_eq!(doc.get_style_property(id, "scroll-margin-inline").as_deref(), Some(""));
        doc.set_style_property(id, "scroll-margin-inline", "unset");
        assert_eq!(doc.get_style_property(id, "scroll-margin-inline").as_deref(), Some("unset"));
    }

    #[test]
    fn scroll_spacing_cssom_pending_pairs_comments_and_longhand_override() {
        let mut doc = crate::parse_html("<div id=s style='scroll-padding-block:var(--spacing)!important'></div>");
        let id = doc.get_element_by_id("s").unwrap();
        assert_eq!(doc.get_style_property(id, "scroll-padding-block").as_deref(), Some("var(--spacing)"));
        assert_eq!(doc.get_style_property(id, "scroll-padding-block-start").as_deref(), Some(""));
        assert_eq!(doc.get_style_property_priority(id, "scroll-padding-block-start").as_deref(), Some("important"));
        doc.set_style_property(id, "scroll-padding-block-end", "3px !important");
        assert_eq!(doc.get_style_property(id, "scroll-padding-block").as_deref(), Some(""));
        assert_eq!(doc.get_style_property(id, "scroll-padding-block-end").as_deref(), Some("3px"));
        doc.set_style_property(id, "scroll-padding-block", r"/*leading*/\61 uto/**/calc(2em + 10%)");
        assert_eq!(doc.get_style_property(id, "scroll-padding-block-start").as_deref(), Some(r"\61 uto"));
        assert_eq!(doc.get_style_property(id, "scroll-padding-block-end").as_deref(), Some("calc(2em + 10%)"));
        doc.set_style_property(id, "scroll-padding-block", "var(--other)");
        assert_eq!(doc.get_style_property(id, "scroll-padding-block").as_deref(), Some("var(--other)"));
        assert_eq!(doc.remove_style_property(id, "scroll-padding-block").as_deref(), Some("var(--other)"));
        assert!(doc.get_style_property(id, "scroll-padding-block-start").is_none());
    }

    #[test]
    fn scroll_spacing_initial_auto_computed_reset_and_anchor_matches_zero() {
        let defaults = ComputedStyle::default();
        for value in [&defaults.scroll_padding_top, &defaults.scroll_padding_right,
            &defaults.scroll_padding_bottom, &defaults.scroll_padding_left] {
            assert_eq!(value, &CssLength::Auto);
            assert_eq!(value.resolve_vp(16.0, 200.0, 16.0, 800.0, 200.0), 0.0);
        }
        let mut offsets = Vec::new();
        for rule in ["", "scroll-padding:0", "scroll-padding:17px;scroll-padding:initial",
            "scroll-padding-block:17px;scroll-padding-block:unset"] {
            let html = format!("<style>html{{{rule}}}body{{margin:0}}#scroller{{height:80px;width:150px;overflow:auto;{rule}}}</style>\
                <div style='height:300px'></div><div id=scroller><div style='height:160px'></div>\
                <div id=target style='height:20px'></div><div style='height:200px'></div></div>\
                <div style='height:500px'></div>");
            let mut renderer = crate::Renderer::new();
            let mut doc = renderer.load_html_vp(&html, 800.0, 200.0);
            let target = doc.get_element_by_id("target").unwrap();
            let scroller = doc.get_element_by_id("scroller").unwrap();
            let expected = if rule == "scroll-padding:0" { "0px" } else { "auto" };
            assert_eq!(doc.computed_style_property_current(scroller, "scroll-padding-top"), expected);
            assert_eq!(doc.computed_style_property_current(scroller, "scroll-padding-block-start"), expected);
            doc.scroll_into_view(target);
            let actual = (doc.element_scroll_top(scroller), doc.scroll_y);
            assert!((actual.0 - 160.0).abs() < 0.5, "{rule}: {actual:?}");
            assert!((actual.1 - 300.0).abs() < 0.5, "{rule}: {actual:?}");
            offsets.push(actual);
        }
        assert!(offsets.windows(2).all(|pair| pair[0] == pair[1]));
    }

    #[test]
    fn scroll_spacing_cssom_adjacent_math_and_comments_keep_component_boundaries() {
        for property in ["scroll-padding-block", "scroll-padding-inline", "scroll-margin-block", "scroll-margin-inline"] {
            let mut doc = crate::parse_html("<div id=s></div>");
            let id = doc.get_element_by_id("s").unwrap();
            let names = super::scroll_spacing_pair_longhands(property).unwrap();
            for value in ["calc(1px)calc(2px)", "calc(1px)/**/calc(2px)",
                "/*leading*/calc(1px) /*between*/ calc(2px)/*trailing*/"] {
                doc.set_style_property(id, property, value);
                assert_eq!(doc.get_style_property(id, names[0]).as_deref(), Some("calc(1px)"), "{property}: {value}");
                assert_eq!(doc.get_style_property(id, names[1]).as_deref(), Some("calc(2px)"), "{property}: {value}");
                assert_eq!(doc.get_style_property(id, property).as_deref(), Some("calc(1px) calc(2px)"));
            }
            for value in ["calc(1px)calc(2px)calc(3px)", "calc(1px)/**/garbage",
                "calc(1px)/**/calc(2)"] {
                let before = doc.get_attribute(id, "style").unwrap().to_owned();
                doc.set_style_property(id, property, value);
                assert_eq!(doc.get_attribute(id, "style").unwrap(), before, "{property}: {value}");
            }
        }
    }
}

fn scroll_spacing_pair_longhands(property: &str) -> Option<&'static [&'static str]> {
    Some(match property {
        "scroll-padding-block" => &["scroll-padding-block-start", "scroll-padding-block-end"],
        "scroll-padding-inline" => &["scroll-padding-inline-start", "scroll-padding-inline-end"],
        "scroll-margin-block" => &["scroll-margin-block-start", "scroll-margin-block-end"],
        "scroll-margin-inline" => &["scroll-margin-inline-start", "scroll-margin-inline-end"],
        _ => return None,
    })
}

fn is_scroll_spacing_pair_property(property: &str) -> bool {
    use crate::css::properties::PropertyId::*;
    matches!(crate::css::properties::resolve(property),
        ScrollPaddingBlock | ScrollPaddingInline | ScrollMarginBlock | ScrollMarginInline
        | ScrollPaddingBlockStart | ScrollPaddingBlockEnd | ScrollPaddingInlineStart | ScrollPaddingInlineEnd
        | ScrollMarginBlockStart | ScrollMarginBlockEnd | ScrollMarginInlineStart | ScrollMarginInlineEnd)
}

fn expand_scroll_spacing_pair(property: &str, value: &str) -> Option<Vec<(&'static str, String)>> {
    let names = scroll_spacing_pair_longhands(property)?;
    if crate::css::apply::value_needs_substitution(value)
        || !crate::css::parser::declaration_is_valid(property, value) { return None; }
    if let Some(keyword) = crate::css::css_wide_keyword(value) {
        return Some(names.iter().map(|name| (*name, keyword.to_owned())).collect());
    }
    let tokens = crate::css::syntax::split_component_tokens(value);
    if !(1..=2).contains(&tokens.len()) { return None; }
    Some(vec![(names[0], tokens[0].to_owned()),
        (names[1], tokens.get(1).copied().unwrap_or(tokens[0]).to_owned())])
}

fn scroll_spacing_pair_css(values: &[String]) -> String {
    let [start, end] = values else { return String::new(); };
    if start.is_empty() || end.is_empty() { return String::new(); }
    if start == end { return start.clone(); }
    if values.iter().any(|value| crate::css::css_wide_keyword(value).is_some()) { return String::new(); }
    format!("{start} {end}")
}

fn definition_shorthand_longhands(property: &str) -> Option<&'static [&'static str]> {
    if property == "text-decoration" { return Some(crate::css::value_parse::TEXT_DECORATION_LONGHANDS); }
    crate::dom::computed_style::grid_shorthand_longhands(property)
        .or_else(|| scroll_spacing_pair_longhands(property))
        .or_else(|| crate::css::box_alignment::shorthand_longhands(crate::css::properties::resolve(property)))
}

fn is_definition_property(property: &str) -> bool {
    property == "text-decoration"
        || crate::css::value_parse::TEXT_DECORATION_LONGHANDS.contains(&property)
        || is_scroll_spacing_pair_property(property)
        || crate::dom::computed_style::GRID_LONGHANDS.contains(&property)
        || crate::css::grid_parse::GRID_PLACEMENT_LONGHANDS.contains(&property)
        || crate::dom::computed_style::grid_shorthand_longhands(property).is_some()
        || crate::css::box_alignment::is_property(crate::css::properties::resolve(property))
}

fn definition_inline_value(declarations: &[InlineStyleDecl], property: &str) -> Option<(String, bool)> {
    let component = |name: &str| {
        let mut winning: Option<(usize, String, bool)> = None;
        for (index, declaration) in declarations.iter().enumerate() {
            let direct = declaration.name == name;
            let pending = definition_shorthand_longhands(&declaration.name)
                .is_some_and(|names| names.contains(&name));
            if (direct || pending) && winning.as_ref().is_none_or(|(_, _, important)|
                declaration.important || !*important)
            {
                winning = Some((index, if direct { declaration.value.clone() } else { String::new() },
                    declaration.important));
            }
        }
        winning
    };
    if let Some(names) = definition_shorthand_longhands(property) {
        let components = names.iter().map(|name| component(name)).collect::<Option<Vec<_>>>()?;
        let (index, _, important) = &components[0];
        let declaration = &declarations[*index];
        if declaration.name == property && components.iter().all(|(owner, _, _)| owner == index) {
            return Some((declaration.value.clone(), *important));
        }
        if components.iter().any(|(_, _, priority)| priority != important) { return Some((String::new(), false)); }
        let values = components.into_iter().map(|(_, value, _)| value).collect::<Vec<_>>();
        let value = if crate::dom::computed_style::grid_shorthand_longhands(property).is_some() {
            crate::dom::computed_style::grid_shorthand_css(property, &values)
        } else if scroll_spacing_pair_longhands(property).is_some() {
            scroll_spacing_pair_css(&values)
        } else if property == "text-decoration" {
            crate::css::value_parse::decoration_shorthand_css(&values)
        } else { crate::css::box_alignment::shorthand_css(crate::css::properties::resolve(property), &values) };
        let priority = !value.is_empty() && declaration.important;
        Some((value, priority))
    } else { component(property).map(|(_, value, important)| (value, important)) }
}

pub(crate) fn split_important_suffix(value: &str) -> (String, bool) {
    let value = value.trim();
    let suffix = "!important";
    if value.len() >= suffix.len()
        && value[value.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
    {
        (
            value[..value.len() - suffix.len()].trim_end().to_string(),
            true,
        )
    } else {
        (value.to_string(), false)
    }
}

/// Canonical serializers owned by the definition-backed shorthand families.
pub(super) fn definition_shorthand_css(property: &str, values: &[String]) -> Option<String> {
    if scroll_spacing_pair_longhands(property).is_some() { return Some(scroll_spacing_pair_css(values)); }
    if property == "text-decoration" { return Some(crate::css::value_parse::decoration_shorthand_css(values)); }
    let id = crate::css::properties::resolve(property);
    crate::css::box_alignment::shorthand_longhands(id).map(|_| crate::css::box_alignment::shorthand_css(id, values))
}

pub(super) fn inline_shorthand_longhands(prop: &str) -> Option<&'static [&'static str]> {
    if let Some(names) = crate::css::grid_parse::placement_shorthand_longhands(prop) { return Some(names); }
    if prop == "text-decoration" { return Some(crate::css::value_parse::TEXT_DECORATION_LONGHANDS); }
    if prop == "caret" { return Some(crate::css::caret::LONGHANDS); }
    if prop == "text-box" { return Some(crate::css::text_box::LONGHANDS); }
    if prop == "block-step" { return Some(crate::css::rhythm::LONGHANDS); }
    if let Some(names) = scroll_spacing_pair_longhands(prop) { return Some(names); }
    const BORDER_LONGHANDS: &[&str] = &[
        "border-top-width",
        "border-right-width",
        "border-bottom-width",
        "border-left-width",
        "border-top-style",
        "border-right-style",
        "border-bottom-style",
        "border-left-style",
        "border-top-color",
        "border-right-color",
        "border-bottom-color",
        "border-left-color",
        // css-backgrounds-3 §border: the shorthand also resets `border-image`.
        "border-image-source",
        "border-image-slice",
        "border-image-width",
        "border-image-outset",
        "border-image-repeat",
    ];
    const FONT_LONGHANDS: &[&str] = &[
        "font-family",
        "font-size",
        "font-weight",
        "font-style",
        "font-stretch",
        "line-height",
        "font-variant",
        "font-variant-alternates",
        "font-variant-caps",
        "font-variant-east-asian",
        "font-variant-emoji",
        "font-variant-ligatures",
        "font-kerning",
        "font-variant-numeric",
        "font-variant-position",
        "font-feature-settings",
        "font-variation-settings",
        "font-size-adjust",
        "font-optical-sizing",
        "font-language-override",
    ];
    const BACKGROUND_LONGHANDS: &[&str] = &[
        "background-color",
        "background-image",
        "background-position",
        "background-size",
        "background-repeat",
        "background-attachment",
        "background-origin",
        "background-clip",
        "background-blend-mode",
    ];
    const LIST_STYLE_LONGHANDS: &[&str] =
        &["list-style-type", "list-style-position", "list-style-image"];
    const TRANSITION_LONGHANDS: &[&str] = &[
        "transition-property",
        "transition-duration",
        "transition-timing-function",
        "transition-delay",
        "transition-behavior",
    ];
    const ANIMATION_LONGHANDS: &[&str] = &[
        "animation-name",
        "animation-duration",
        "animation-timing-function",
        "animation-delay",
        "animation-iteration-count",
        "animation-direction",
        "animation-fill-mode",
        "animation-play-state",
        "animation-composition",
    ];
    const MASK_LONGHANDS: &[&str] = &[
        "mask-image",
        "mask-mode",
        "mask-repeat",
        "mask-position",
        "mask-size",
        "mask-clip",
        "mask-origin",
        "mask-composite",
    ];
    const BORDER_IMAGE_LONGHANDS: &[&str] = &[
        "border-image-source",
        "border-image-slice",
        "border-image-width",
        "border-image-outset",
        "border-image-repeat",
    ];
    const OUTLINE_LONGHANDS: &[&str] = &["outline-width", "outline-style", "outline-color"];
    const COLUMNS_LONGHANDS: &[&str] = &["column-width", "column-count", "column-height", "column-wrap"];
    const COLUMN_RULE_LONGHANDS: &[&str] = &[
        "column-rule-width",
        "column-rule-style",
        "column-rule-color",
    ];
    Some(match prop {
        "text-decoration" => crate::css::value_parse::TEXT_DECORATION_LONGHANDS,
        "place-content" => &["align-content", "justify-content"],
        "place-items" => &["align-items", "justify-items"],
        "place-self" => &["align-self", "justify-self"],
        "grid" => crate::dom::computed_style::GRID_LONGHANDS,
        "grid-template" => &crate::dom::computed_style::GRID_LONGHANDS[..3],
        "margin" => &["margin-top", "margin-right", "margin-bottom", "margin-left"],
        "padding" => &[
            "padding-top",
            "padding-right",
            "padding-bottom",
            "padding-left",
        ],
        "inset" => &["top", "right", "bottom", "left"],
        "gap" => &["row-gap", "column-gap"],
        "-webkit-text-stroke" => &["-webkit-text-stroke-width", "-webkit-text-stroke-color"],
        "fill" => &["fill-color", "fill-image", "fill-origin", "fill-position", "fill-size", "fill-repeat"],
        "stroke" => &["stroke-color", "stroke-image", "stroke-origin", "stroke-position", "stroke-size", "stroke-repeat"],
        "border" => BORDER_LONGHANDS,
        "font" => FONT_LONGHANDS,
        "font-variant" => &["font-variant-ligatures", "font-variant-caps",
            "font-variant-alternates", "font-variant-numeric", "font-variant-east-asian",
            "font-variant-position", "font-variant-emoji"],
        "background" => BACKGROUND_LONGHANDS,
        "list-style" => LIST_STYLE_LONGHANDS,
        "transition" => TRANSITION_LONGHANDS,
        "animation" => ANIMATION_LONGHANDS,
        "mask" => MASK_LONGHANDS,
        "border-image" => BORDER_IMAGE_LONGHANDS,
        "outline" => OUTLINE_LONGHANDS,
        "columns" => COLUMNS_LONGHANDS,
        "column-rule" => COLUMN_RULE_LONGHANDS,
        "row-rule" => &["row-rule-width", "row-rule-style", "row-rule-color"],
        "rule-color" => &["column-rule-color", "row-rule-color"],
        "border-top" => &["border-top-width", "border-top-style", "border-top-color"],
        "border-right" => &[
            "border-right-width",
            "border-right-style",
            "border-right-color",
        ],
        "border-bottom" => &[
            "border-bottom-width",
            "border-bottom-style",
            "border-bottom-color",
        ],
        "border-left" => &[
            "border-left-width",
            "border-left-style",
            "border-left-color",
        ],
        _ => return None,
    })
}

pub(super) fn expand_inline_shorthand(prop: &str, value: &str) -> Option<Vec<InlineStyleDecl>> {
    let (value, important) = split_important_suffix(value);
    let toks = crate::css::split_shorthand_values(&value);
    if toks.is_empty() {
        return None;
    }
    let make = |name: &str, value: &str| InlineStyleDecl {
        name: name.to_string(),
        value: value.to_string(),
        important,
    };
    Some(match prop {
        "text-decoration" => crate::css::value_parse::decoration_inline_expansion(&value)?
            .into_iter().map(|(name, value)| make(name, &value)).collect(),
        "text-box" => crate::css::text_box::inline_expansion(&value)?
            .into_iter().map(|(name, value)| make(name, &value)).collect(),
        "block-step" => crate::css::rhythm::inline_expansion(&value)?
            .into_iter().map(|(name, value)| make(name, &value)).collect(),
        "caret" => crate::css::caret::inline_expansion(&value)?
            .into_iter().map(|(name, value)| make(name, &value)).collect(),
        "scroll-padding-block" | "scroll-padding-inline" | "scroll-margin-block" | "scroll-margin-inline" =>
            expand_scroll_spacing_pair(prop, &value)?.into_iter().map(|(name, value)| make(name, &value)).collect(),
        "place-content" | "place-items" | "place-self" => crate::css::box_alignment::inline_expansion(
            crate::css::properties::resolve(prop), &value)?
            .into_iter().map(|(name, value)| make(name, &value)).collect(),
        "grid" | "grid-template" | "grid-row" | "grid-column" | "grid-area" => crate::dom::computed_style::expand_grid_shorthand(prop, &value)?
            .into_iter().map(|(name, value)| make(name, &value)).collect(),
        "margin" | "padding" | "inset" => {
            if toks.len() > 4 {
                return None;
            }
            let top = toks[0];
            let right = toks.get(1).copied().unwrap_or(top);
            let bottom = toks.get(2).copied().unwrap_or(top);
            let left = toks.get(3).copied().unwrap_or(right);
            let names = inline_shorthand_longhands(prop)?;
            vec![
                make(names[0], top),
                make(names[1], right),
                make(names[2], bottom),
                make(names[3], left),
            ]
        }
        "gap" => {
            if toks.len() > 2 {
                return None;
            }
            vec![
                make("row-gap", toks[0]),
                make("column-gap", toks.get(1).copied().unwrap_or(toks[0])),
            ]
        }
        "-webkit-text-stroke" => {
            let names = inline_shorthand_longhands(prop)?;
            if let Some(keyword) = crate::css::css_wide_keyword(&value) {
                names.iter().map(|name| make(name, keyword)).collect()
            } else {
                let (width, color) = crate::css::text_stroke::stroke_components(&value)?;
                vec![make(names[0], width.unwrap_or("0px")),
                    make(names[1], color.unwrap_or("currentcolor"))]
            }
        }
        "font" => expand_inline_font_shorthand(&value, important)?,
        "fill" | "stroke" => {
            let id = crate::css::properties::resolve(prop);
            let expanded = crate::css::fill_stroke::inline_expansion(id, &value)?;
            // Preserve the legacy SVG declaration while its native paint bridge
            // still consumes that payload, independently of typed text paint.
            let mut result = vec![make(prop, &value)];
            result.extend(expanded.iter().map(|(name, value)| make(name, value)));
            result
        }
        "font-variant" => {
            let parsed = crate::css::font::parse_font_variant_shorthand(&value)?;
            vec![make("font-variant-ligatures", &parsed.ligatures),
                make("font-variant-caps", &parsed.caps),
                make("font-variant-alternates", &parsed.alternates),
                make("font-variant-numeric", &parsed.numeric),
                make("font-variant-east-asian", &parsed.east_asian),
                make("font-variant-position", &parsed.position),
                make("font-variant-emoji", &parsed.emoji)]
        },
        "background" => expand_inline_background_shorthand(&value, important)?,
        "list-style" => expand_inline_list_style_shorthand(&value, important),
        "transition" => expand_inline_transition_shorthand(&value, important),
        "animation" => expand_inline_animation_shorthand(&value, important)?,
        "mask" => expand_inline_mask_shorthand(&value, important),
        "border-image" => expand_inline_border_image_shorthand(&value, important),
        "outline" => expand_inline_outline_shorthand(&value, important),
        "columns" => expand_inline_columns_shorthand(&value, important),
        "column-rule" => expand_inline_column_rule_shorthand(&value, important),
        "rule-color" => vec![make("column-rule-color", &value), make("row-rule-color", &value)],
        "row-rule" => {
            let mut style = crate::types::ComputedStyle::default();
            crate::css::apply_property(&mut style, "row-rule", &value);
            let color = style.layout.row_rule_color_function.as_deref().map(str::to_owned)
                .or_else(|| style.layout.row_rule_color.map(serialize_inline_color))
                .unwrap_or_else(|| "currentcolor".into());
            vec![make("row-rule-width", &crate::html::serializer::serialize_length(&style.layout.row_rule_width)),
                make("row-rule-style", serialize_inline_border_style(style.layout.row_rule_style)),
                make("row-rule-color", &color)]
        },
        "border" => {
            let toks = crate::css::syntax::split_component_tokens(&value);
            let (width, style, color) = parse_inline_border_components(&toks);
            let sides = ["top", "right", "bottom", "left"];
            let mut decls = Vec::with_capacity(17);
            for part in ["width", "style", "color"] {
                let value = match part {
                    "width" => width,
                    "style" => style,
                    _ => color,
                };
                for side in sides {
                    decls.push(make(&format!("border-{side}-{part}"), value));
                }
            }
            decls.extend(expand_inline_border_image_shorthand("none", important));
            decls
        }
        "border-top" | "border-right" | "border-bottom" | "border-left" => {
            let toks = crate::css::syntax::split_component_tokens(&value);
            let (width, style, color) = parse_inline_border_components(&toks);
            let side = prop.trim_start_matches("border-");
            vec![
                make(&format!("border-{side}-width"), width),
                make(&format!("border-{side}-style"), style),
                make(&format!("border-{side}-color"), color),
            ]
        }
        _ => return None,
    })
}

fn expand_inline_background_shorthand(
    value: &str,
    important: bool,
) -> Option<Vec<InlineStyleDecl>> {
    use crate::types::ComputedStyle;
    if let Some(keyword) = ["inherit", "initial", "unset", "revert", "revert-layer"]
        .into_iter()
        .find(|keyword| value.trim().eq_ignore_ascii_case(keyword))
    {
        return Some(
            inline_shorthand_longhands("background")?
                .iter()
                .map(|name| InlineStyleDecl {
                    name: (*name).to_owned(),
                    value: keyword.to_owned(),
                    important,
                })
                .collect(),
        );
    }
    if !crate::css::supports_condition_matches(&format!("(background: {value})")) {
        return None;
    }
    let mut result: Vec<InlineStyleDecl> = Vec::new();
    for layer in crate::css::value_parse::split_top_level_commas(value) {
        let mut style = ComputedStyle::default();
        crate::css::apply_property(&mut style, "background", layer.trim());
        let make = |name: &str, value: String| InlineStyleDecl {
            name: name.to_string(),
            value,
            important,
        };
        let declarations = vec![
            make(
                "background-color",
                serialize_inline_color(style.background.background_color),
            ),
            make(
                "background-image",
                authored_background_gradient(layer)
                    .unwrap_or_else(|| super::computed_style::serialize_specified_background_image(&style)),
            ),
            make(
                "background-position",
                format!(
                    "{} {}",
                    crate::html::serializer::serialize_length(&style.background.background_position_x),
                    crate::html::serializer::serialize_length(&style.background.background_position_y)
                ),
            ),
            make("background-size", serialize_inline_background_size(&style)),
            make(
                "background-repeat",
                serialize_inline_background_repeat(style.background.background_repeat),
            ),
            make(
                "background-attachment",
                serialize_inline_background_attachment(style.background.background_attachment),
            ),
            make(
                "background-origin",
                serialize_inline_background_clip(style.background.background_origin),
            ),
            make(
                "background-clip",
                serialize_inline_background_clip(style.background.background_clip),
            ),
            make("background-blend-mode", "normal".to_owned()),
        ];
        if result.is_empty() {
            result = declarations;
        } else {
            for (previous, next) in result.iter_mut().zip(declarations) {
                if matches!(
                    previous.name.as_str(),
                    "background-color" | "background-blend-mode"
                ) {
                    previous.value = next.value;
                } else {
                    previous.value.push_str(", ");
                    previous.value.push_str(&next.value);
                }
            }
        }
    }
    Some(result)
}

fn expand_inline_list_style_shorthand(value: &str, important: bool) -> Vec<InlineStyleDecl> {
    let mut style = crate::types::ComputedStyle::default();
    crate::css::apply_property(&mut style, "list-style", value);

    let make = |name: &str, value: String| InlineStyleDecl {
        name: name.to_string(),
        value,
        important,
    };
    vec![
        make(
            "list-style-type",
            super::computed_style::serialize_list_style_type(&style),
        ),
        make(
            "list-style-position",
            serialize_inline_list_style_position(style.text.list_style_position),
        ),
        make(
            "list-style-image",
            serialize_inline_list_style_image(&style.text.list_style_image),
        ),
    ]
}

fn expand_inline_transition_shorthand(value: &str, important: bool) -> Vec<InlineStyleDecl> {
    let transitions = crate::css::animation::parse_transition_computed_lists(value);
    let make = |name: &str, value: String| InlineStyleDecl {
        name: name.to_string(),
        value,
        important,
    };
    if transitions.is_empty() {
        return vec![
            make("transition-property", "all".to_string()),
            make("transition-duration", "0s".to_string()),
            make("transition-timing-function", "ease".to_string()),
            make("transition-delay", "0s".to_string()),
            make("transition-behavior", "normal".to_string()),
        ];
    }
    let join = |values: Vec<String>| values.join(", ");
    vec![
        make(
            "transition-property",
            join(transitions.iter().map(|tr| tr.property.clone()).collect()),
        ),
        make(
            "transition-duration",
            join(
                transitions
                    .iter()
                    .map(|tr| serialize_inline_time_ms(tr.duration_ms))
                    .collect(),
            ),
        ),
        make(
            "transition-timing-function",
            join(
                transitions
                    .iter()
                    .map(|tr| serialize_inline_easing(&tr.timing_fn))
                    .collect(),
            ),
        ),
        make(
            "transition-delay",
            join(
                transitions
                    .iter()
                    .map(|tr| serialize_inline_time_ms(tr.delay_ms))
                    .collect(),
            ),
        ),
        make(
            "transition-behavior",
            join(
                transitions
                    .iter()
                    .map(|tr| {
                        if tr.allow_discrete {
                            "allow-discrete".to_string()
                        } else {
                            "normal".to_string()
                        }
                    })
                    .collect(),
            ),
        ),
    ]
}

fn expand_inline_animation_shorthand(value: &str, important: bool) -> Option<Vec<InlineStyleDecl>> {
    let animations = crate::css::animation::parse_animation_checked(value)?;
    let make = |name: &str, value: String| InlineStyleDecl {
        name: name.to_string(),
        value,
        important,
    };
    if animations.is_empty() {
        return Some(vec![
            make("animation-name", "none".to_string()),
            make("animation-duration", "0s".to_string()),
            make("animation-timing-function", "ease".to_string()),
            make("animation-delay", "0s".to_string()),
            make("animation-iteration-count", "1".to_string()),
            make("animation-direction", "normal".to_string()),
            make("animation-fill-mode", "none".to_string()),
            make("animation-play-state", "running".to_string()),
            make("animation-composition", "replace".to_string()),
        ]);
    }

    let join = |values: Vec<String>| values.join(", ");
    Some(vec![
        make(
            "animation-name",
            join(
                animations
                    .iter()
                    .map(|anim| super::computed_style::serialize_animation_identifier(&anim.name))
                    .collect(),
            ),
        ),
        make(
            "animation-duration",
            join(
                animations
                    .iter()
                    .map(|anim| serialize_inline_time_ms(anim.duration_ms))
                    .collect(),
            ),
        ),
        make(
            "animation-timing-function",
            join(
                animations
                    .iter()
                    .map(|anim| serialize_inline_easing(&anim.timing_fn))
                    .collect(),
            ),
        ),
        make(
            "animation-delay",
            join(
                animations
                    .iter()
                    .map(|anim| serialize_inline_time_ms(anim.delay_ms))
                    .collect(),
            ),
        ),
        make(
            "animation-iteration-count",
            join(
                animations
                    .iter()
                    .map(|anim| serialize_inline_iteration_count(anim.iteration_count))
                    .collect(),
            ),
        ),
        make(
            "animation-direction",
            join(
                animations
                    .iter()
                    .map(|anim| serialize_inline_animation_direction(&anim.direction).to_string())
                    .collect(),
            ),
        ),
        make(
            "animation-fill-mode",
            join(
                animations
                    .iter()
                    .map(|anim| serialize_inline_animation_fill_mode(&anim.fill_mode).to_string())
                    .collect(),
            ),
        ),
        make(
            "animation-play-state",
            join(
                animations
                    .iter()
                    .map(|anim| {
                        if anim.play_state_paused {
                            "paused".to_string()
                        } else {
                            "running".to_string()
                        }
                    })
                    .collect(),
            ),
        ),
        make(
            "animation-composition",
            "replace".to_string(),
        ),
    ])
}

fn expand_inline_mask_shorthand(value: &str, important: bool) -> Vec<InlineStyleDecl> {
    let mut style = crate::types::ComputedStyle::default();
    crate::css::apply_property(&mut style, "mask", value);
    let rare = style.rare();
    let make = |name: &str, value: String| InlineStyleDecl {
        name: name.to_string(),
        value,
        important,
    };
    vec![
        make(
            "mask-image",
            super::computed_style::serialize_mask_images(&style),
        ),
        make("mask-mode", inline_rare_or(&rare.mask_mode, "match-source")),
        make("mask-repeat", inline_rare_or(&rare.mask_repeat, "repeat")),
        make(
            "mask-position",
            inline_rare_or(&rare.mask_position, "0% 0%"),
        ),
        make("mask-size", inline_rare_or(&rare.mask_size, "auto")),
        make("mask-clip", inline_rare_or(&rare.mask_clip, "border-box")),
        make(
            "mask-origin",
            inline_rare_or(&rare.mask_origin, "border-box"),
        ),
        make(
            "mask-composite",
            inline_rare_or(&rare.mask_composite, "add"),
        ),
    ]
}

fn inline_rare_or(value: &str, initial: &str) -> String {
    if value.is_empty() {
        initial.to_string()
    } else {
        value.to_string()
    }
}

fn expand_inline_border_image_shorthand(value: &str, important: bool) -> Vec<InlineStyleDecl> {
    let mut style = crate::types::ComputedStyle::default();
    crate::css::apply_property(&mut style, "border-image", value);
    let make = |name: &str, value: String| InlineStyleDecl {
        name: name.to_string(),
        value,
        important,
    };
    vec![
        make("border-image-source", style.border.border_image_source.clone()),
        make("border-image-slice", style.border.border_image_slice.clone()),
        make("border-image-width", style.border.border_image_width.clone()),
        make("border-image-outset", style.border.border_image_outset.clone()),
        make("border-image-repeat", style.border.border_image_repeat.clone()),
    ]
}

fn expand_inline_outline_shorthand(value: &str, important: bool) -> Vec<InlineStyleDecl> {
    let mut style = crate::types::ComputedStyle::default();
    crate::css::apply_property(&mut style, "outline", value);
    vec![
        InlineStyleDecl {
            name: "outline-width".to_string(),
            value: crate::html::serializer::serialize_length(&style.border.outline_width),
            important,
        },
        InlineStyleDecl {
            name: "outline-style".to_string(),
            value: if style.border.outline_auto { "auto".to_string() }
                else { serialize_inline_border_style(style.border.outline_style).to_string() },
            important,
        },
        InlineStyleDecl {
            name: "outline-color".to_string(),
            // Named colors keep their keyword (`blue`, not `rgb()`), like the
            // border shorthands; hex and functions serialize as `rgb()`.
            value: if style.border.box_current_color_props & crate::types::CURRENT_COLOR_OUTLINE != 0 {
                "currentcolor".into()
            } else {
                crate::css::syntax::split_component_tokens(value).into_iter()
                    .find(|token| token.bytes().all(|byte| byte.is_ascii_alphabetic())
                        && !is_inline_border_style(token) && crate::css::parse_color(token).is_some())
                    .map_or_else(|| serialize_inline_color(style.border.outline_color), str::to_ascii_lowercase)
            },
            important,
        },
    ]
}

fn expand_inline_columns_shorthand(value: &str, important: bool) -> Vec<InlineStyleDecl> {
    let mut style = crate::types::ComputedStyle::default();
    crate::css::apply_property(&mut style, "columns", value);
    // `serialize_length` leaves the initial `auto` and a zero empty.
    let length = |length: &crate::types::CssLength| match length {
        crate::types::CssLength::Auto => "auto".to_string(),
        crate::types::CssLength::Zero => "0px".to_string(),
        other => crate::html::serializer::serialize_length(other),
    };
    vec![
        InlineStyleDecl {
            name: "column-width".to_string(),
            value: length(&style.layout.column_width),
            important,
        },
        InlineStyleDecl {
            name: "column-count".to_string(),
            value: style
                .layout.column_count
                .map(|count| count.to_string())
                .unwrap_or_else(|| "auto".to_string()),
            important,
        },
        InlineStyleDecl {
            name: "column-height".to_string(),
            value: length(&style.layout.column_height),
            important,
        },
        // css-multicol-2 §4.3: the shorthand resets `column-wrap`.
        InlineStyleDecl { name: "column-wrap".to_string(), value: "auto".to_string(), important },
    ]
}

fn expand_inline_column_rule_shorthand(value: &str, important: bool) -> Vec<InlineStyleDecl> {
    let mut style = crate::types::ComputedStyle::default();
    crate::css::apply_property(&mut style, "column-rule", value);
    vec![
        InlineStyleDecl {
            name: "column-rule-width".to_string(),
            value: crate::html::serializer::serialize_length(&style.layout.column_rule_width),
            important,
        },
        InlineStyleDecl {
            name: "column-rule-style".to_string(),
            value: serialize_inline_border_style(style.layout.column_rule_style).to_string(),
            important,
        },
        InlineStyleDecl {
            name: "column-rule-color".to_string(),
            value: if style.border.box_current_color_props & crate::types::CURRENT_COLOR_COLUMN_RULE != 0 {
                "currentcolor".into()
            } else { serialize_inline_color(style.layout.column_rule_color) },
            important,
        },
    ]
}

fn expand_inline_font_shorthand(value: &str, important: bool) -> Option<Vec<InlineStyleDecl>> {
    use crate::types::{ComputedStyle, FontStyle};
    if let Some(keyword) = crate::css::font::font_keyword(value).filter(|keyword|
        matches!(keyword.as_str(), "inherit" | "initial" | "unset" | "revert" | "revert-layer"))
    {
        return Some(inline_shorthand_longhands("font")?.iter().map(|name| InlineStyleDecl {
            name: (*name).to_owned(), value: keyword.clone(), important,
        }).collect());
    }
    let crate::css::font::ParsedFontShorthand::Explicit(parsed) =
        crate::css::font::parse_font_shorthand(value)? else { return None; };
    // Relative weights are authored values; computing them against a temporary
    // default style would lose the eventual parent's weight.
    let weight = match &parsed.weight {
        crate::css::font::ShorthandWeight::Absolute(weight) => weight.value().to_string(),
        crate::css::font::ShorthandWeight::Bolder => String::from("bolder"),
        crate::css::font::ShorthandWeight::Lighter => String::from("lighter"),
    };
    let line_height = parsed.line_height_number.map(|number|
        crate::css::calc::serialize_math_literal(number, ""))
        .unwrap_or_else(|| match &parsed.line_height {
            // The one-term calc form is how an `em` line-height is stored.
            crate::types::CssLength::Calc(terms) if terms.iter().enumerate().all(|(slot, term)| slot == 2 || *term == 0.0) =>
                crate::css::calc::serialize_math_literal(terms[2], "em"),
            other => crate::html::serializer::serialize_length(other),
        });

    let mut style = ComputedStyle::default();
    crate::css::apply_parsed_font_shorthand(&mut style, parsed);

    let make = |name: &str, value: String| InlineStyleDecl {
        name: name.to_string(),
        value,
        important,
    };
    Some(vec![
        make(
            "font-family",
            super::computed_style::serialize_font_family_list(&style.font.font_family),
        ),
        make(
            "font-size",
            crate::html::serializer::serialize_length(&style.font.font_size),
        ),
        make("font-weight", weight),
        make(
            "font-style",
            match style.font.font_style {
                FontStyle::Normal => "normal",
                FontStyle::Italic => "italic",
                FontStyle::Oblique => "oblique",
            }
            .to_string(),
        ),
        make(
            "font-stretch",
            serialize_inline_font_stretch(style.font.font_stretch),
        ),
        make("line-height", line_height),
        make(
            "font-variant",
            super::computed_style::serialize_font_variant(&style),
        ),
        make(
            "font-variant-alternates",
            style.font.font_variant_alternates.clone(),
        ),
        make("font-variant-caps", style.font.font_variant_caps.clone()),
        make(
            "font-variant-east-asian",
            style.font.font_variant_east_asian.clone(),
        ),
        make("font-variant-emoji", style.font.font_variant_emoji.clone()),
        make("font-palette", style.font.font_palette.clone()),
        make(
            "font-variant-ligatures",
            style.font.font_variant_ligatures.clone(),
        ),
        make("font-variant-numeric", style.font.font_variant_numeric.clone()),
        make("font-kerning", style.font.font_kerning.as_str().to_owned()),
        make("font-variant-position", style.font.font_variant_position.clone()),
        make(
            "font-feature-settings",
            super::computed_style::serialize_font_feature_settings(&style.rare().font_feature_settings),
        ),
        make(
            "font-variation-settings",
            super::computed_style::serialize_font_variation_settings(&style.rare().font_variation_settings),
        ),
    ].into_iter().chain(["font-size-adjust", "font-optical-sizing", "font-language-override"].map(|name|
        make(name, crate::css::font_adjust::computed_css(&style, name).unwrap_or_default()))).collect())
}

fn serialize_inline_font_stretch(stretch: f32) -> String {
    match stretch {
        n if (n - 50.0).abs() < f32::EPSILON => "ultra-condensed".to_string(),
        n if (n - 62.5).abs() < f32::EPSILON => "extra-condensed".to_string(),
        n if (n - 75.0).abs() < f32::EPSILON => "condensed".to_string(),
        n if (n - 87.5).abs() < f32::EPSILON => "semi-condensed".to_string(),
        n if (n - 100.0).abs() < f32::EPSILON => "normal".to_string(),
        n if (n - 112.5).abs() < f32::EPSILON => "semi-expanded".to_string(),
        n if (n - 125.0).abs() < f32::EPSILON => "expanded".to_string(),
        n if (n - 150.0).abs() < f32::EPSILON => "extra-expanded".to_string(),
        n if (n - 200.0).abs() < f32::EPSILON => "ultra-expanded".to_string(),
        n => format!("{n}%"),
    }
}

fn trim_inline_float(value: f32) -> String {
    let mut out = value.to_string();
    if out.contains('.') {
        while out.ends_with('0') {
            out.pop();
        }
        if out.ends_with('.') {
            out.pop();
        }
    }
    out
}

/// A `background` layer's gradient as authored, in its specified form (as
/// Chrome keeps it: `at top` → `at center top`, named colours unchanged).
fn authored_background_gradient(layer: &str) -> Option<String> {
    let image = crate::css::property_defs::split_top_level_whitespace(layer.trim()).into_iter()
        .find(|token| {
            let lower = token.to_ascii_lowercase();
            lower.contains("gradient(") && lower.starts_with(|c: char| c.is_ascii_alphabetic() || c == '-')
        })?;
    Some(crate::css::gradient_specified::specified_image_value(image).unwrap_or_else(|| image.to_owned()))
}

fn serialize_inline_color(color: crate::types::Color) -> String {
    if color.a == 255 {
        format!("rgb({}, {}, {})", color.r, color.g, color.b)
    } else {
        let alpha = (color.a as f32 / 255.0 * 100.0).round() / 100.0;
        format!("rgba({}, {}, {}, {})", color.r, color.g, color.b, alpha)
    }
}

fn serialize_inline_border_style(style: crate::types::BorderStyle) -> &'static str {
    match style {
        crate::types::BorderStyle::None => "none",
        crate::types::BorderStyle::Hidden => "hidden",
        crate::types::BorderStyle::Solid => "solid",
        crate::types::BorderStyle::Dashed => "dashed",
        crate::types::BorderStyle::Dotted => "dotted",
        crate::types::BorderStyle::Double => "double",
        crate::types::BorderStyle::Inset => "inset",
        crate::types::BorderStyle::Outset => "outset",
        crate::types::BorderStyle::Groove => "groove",
        crate::types::BorderStyle::Ridge => "ridge",
    }
}

fn serialize_inline_background_size(style: &crate::types::ComputedStyle) -> String {
    use crate::types::BackgroundSize;

    match style.background.background_size {
        BackgroundSize::Auto => "auto".to_string(),
        BackgroundSize::Cover => "cover".to_string(),
        BackgroundSize::Contain => "contain".to_string(),
        BackgroundSize::Explicit => {
            let width = crate::html::serializer::serialize_length(&style.background.background_size_w);
            let height = crate::html::serializer::serialize_length(&style.background.background_size_h);
            if height == "auto" {
                width
            } else {
                format!("{width} {height}")
            }
        }
    }
}

fn serialize_inline_background_repeat(repeat: crate::types::BackgroundRepeat) -> String {
    use crate::types::{BackgroundRepeat, BackgroundRepeatAxis};

    fn axis(axis: BackgroundRepeatAxis) -> &'static str {
        match axis {
            BackgroundRepeatAxis::Repeat => "repeat",
            BackgroundRepeatAxis::NoRepeat => "no-repeat",
            BackgroundRepeatAxis::Space => "space",
            BackgroundRepeatAxis::Round => "round",
        }
    }

    match repeat {
        BackgroundRepeat::Repeat => "repeat".to_string(),
        BackgroundRepeat::RepeatX => "repeat-x".to_string(),
        BackgroundRepeat::RepeatY => "repeat-y".to_string(),
        BackgroundRepeat::NoRepeat => "no-repeat".to_string(),
        BackgroundRepeat::Space => "space".to_string(),
        BackgroundRepeat::Round => "round".to_string(),
        BackgroundRepeat::TwoValue(x, y) => format!("{} {}", axis(x), axis(y)),
    }
}

fn serialize_inline_background_clip(clip: crate::types::BackgroundClip) -> String {
    use crate::types::BackgroundClip;

    match clip {
        BackgroundClip::BorderBox => "border-box",
        BackgroundClip::PaddingBox => "padding-box",
        BackgroundClip::ContentBox => "content-box",
        BackgroundClip::Text => "text",
        BackgroundClip::BorderArea => "border-area",
        BackgroundClip::BorderAreaText => "border-area text",
    }
    .to_string()
}

fn serialize_inline_background_attachment(
    attachment: crate::types::BackgroundAttachment,
) -> String {
    use crate::types::BackgroundAttachment;

    match attachment {
        BackgroundAttachment::Scroll => "scroll",
        BackgroundAttachment::Fixed => "fixed",
        BackgroundAttachment::Local => "local",
    }
    .to_string()
}

fn serialize_inline_list_style_position(value: crate::types::ListStylePosition) -> String {
    match value {
        crate::types::ListStylePosition::Outside => "outside",
        crate::types::ListStylePosition::Inside => "inside",
    }
    .to_string()
}

fn serialize_inline_list_style_image(url: &str) -> String {
    if crate::css::value_parse::is_gradient_image_source(url)
        || crate::css::value_parse::is_image_set_source(url) {
        url.to_string()
    } else if url.is_empty() {
        "none".to_string()
    } else {
        format!(
            "url(\"{}\")",
            url.replace('\\', "\\\\").replace('"', "\\\"")
        )
    }
}

fn serialize_inline_time_ms(ms: f32) -> String {
    if (ms / 1000.0).fract().abs() < f32::EPSILON {
        format!("{}s", trim_inline_float(ms / 1000.0))
    } else {
        format!("{}ms", trim_inline_float(ms))
    }
}

fn serialize_inline_iteration_count(count: f32) -> String {
    if count.is_infinite() {
        "infinite".to_string()
    } else {
        trim_inline_float(count)
    }
}

fn serialize_inline_animation_direction(direction: &crate::types::AnimDirection) -> &'static str {
    match direction {
        crate::types::AnimDirection::Normal => "normal",
        crate::types::AnimDirection::Reverse => "reverse",
        crate::types::AnimDirection::Alternate => "alternate",
        crate::types::AnimDirection::AlternateReverse => "alternate-reverse",
    }
}

fn serialize_inline_animation_fill_mode(fill_mode: &crate::types::FillMode) -> &'static str {
    match fill_mode {
        crate::types::FillMode::None => "none",
        crate::types::FillMode::Forwards => "forwards",
        crate::types::FillMode::Backwards => "backwards",
        crate::types::FillMode::Both => "both",
    }
}

fn serialize_inline_easing(easing: &crate::types::EasingFn) -> String {
    super::computed_style::serialize_easing(easing)
}

pub(super) fn parse_inline_border_components<'a>(tokens: &[&'a str]) -> (&'a str, &'a str, &'a str) {
    let mut width = None;
    let mut style = None;
    let mut color = None;
    for token in tokens {
        if width.is_none() && is_inline_border_width(token) {
            width = Some(*token);
        } else if style.is_none() && is_inline_border_style(token) {
            style = Some(*token);
        } else if color.is_none() && crate::css::parse_color(token).is_some() {
            color = Some(*token);
        }
    }
    (
        width.unwrap_or("medium"),
        style.unwrap_or("none"),
        color.unwrap_or("currentcolor"),
    )
}

fn is_inline_border_width(token: &str) -> bool {
    matches!(token, "thin" | "medium" | "thick")
        || token == "0"
        || token.ends_with("px")
        || token.ends_with("em")
        || token.ends_with("rem")
        || token.ends_with("pt")
        || token.ends_with("pc")
        || token.ends_with("cm")
        || token.ends_with("mm")
        || token.ends_with("in")
}

fn is_inline_border_style(token: &str) -> bool {
    matches!(
        token,
        "none"
            | "hidden"
            | "dotted"
            | "dashed"
            | "solid"
            | "double"
            | "groove"
            | "ridge"
            | "inset"
            | "outset"
    )
}

// ─────────────────────────────────────────────────────────────────────────────
// The DOM methods that had no home yet.
//
// Everything here is also on `vybe_widgets::dom::Document` with the same name
// and the same shape, because the two are meant to be interchangeable: see
// `_both_browsers_are_whatwg` in `platforms/web`, which calls every one of them
// through the `Browser` alias and so fails to compile the moment they drift.
// ─────────────────────────────────────────────────────────────────────────────

/// `dataset.fooBar` → `data-foo-bar` (HTML §3.2.6.6).
fn dataset_attribute(key: &str) -> String {
    let mut name = String::from("data-");
    for ch in key.chars() {
        if ch.is_ascii_uppercase() {
            name.push('-');
            name.push(ch.to_ascii_lowercase());
        } else {
            name.push(ch);
        }
    }
    name
}

/// `data-foo-bar` → `fooBar`, or `None` for an attribute that is not `data-*`.
fn dataset_key(attribute: &str) -> Option<String> {
    let rest = attribute.strip_prefix("data-")?;
    let mut key = String::new();
    let mut upper = false;
    for ch in rest.chars() {
        if ch == '-' {
            upper = true;
            continue;
        }
        if upper {
            key.extend(ch.to_uppercase());
            upper = false;
        } else {
            key.push(ch);
        }
    }
    Some(key)
}

/// Walk a rendered subtree, gathering what a reader would actually see.
fn inner_text_into(node: &WebCore, out: &mut String, block_break: &mut bool) {
    use crate::types::Display;
    if node.used_display() == Display::None {
        return;
    }
    if node.tag == "#text" || node.tag == "br" {
        let text = if node.tag == "br" { "\n" } else { &node.text };
        if !text.is_empty() {
            if *block_break && !out.is_empty() {
                out.push('\n');
            }
            *block_break = false;
            out.push_str(text);
        }
        return;
    }
    if node.tag == "#comment" {
        return;
    }
    let block = node.used_display() != Display::Inline;
    *block_break |= block;
    for child in &node.children {
        inner_text_into(child, out, block_break);
    }
    *block_break |= block;
}

impl Document {
    // ─── DocumentFragment (DOM §4.2.1, §4.5) ───────────────────────────────

    pub(crate) fn fragment_element_by_id(&self, fragment: u32, id: &str) -> Option<u32> {
        if id.is_empty() {
            return None;
        }
        if let Some(shadow) = self.shadow_root_by_id(fragment) {
            fn find(nodes: &[WebCore], shadow: &crate::types::ShadowRoot, id: &str) -> Option<u32> {
                for node in nodes {
                    if node.attributes.get("id").is_some_and(|name| name == id) {
                        return Some(node.node_id);
                    }
                    let children = if node.tag == "slot" {
                        // While assigned nodes paint in this slot, its actual
                        // DOM children are parked on the shadow root.
                        shadow.slot_own_children.iter().find(|(slot, _)| *slot == node.node_id)
                            .map_or(node.children.as_slice(), |(_, children)| children.as_slice())
                    } else {
                        node.children.as_slice()
                    };
                    if let Some(found) = find(children, shadow, id) {
                        return Some(found);
                    }
                }
                None
            }
            return find(&shadow.children, shadow, id);
        }
        let root = NodeId(fragment);
        self.arena.try_get(root)
            .filter(|node| node.node_type == crate::dom::arena::NodeType::DocumentFragment)?;
        self.arena.get_element_by_id(root, id).map(|node| node.0)
    }

    /// `document.createDocumentFragment()` — a detached parent to build in.
    ///
    /// Detached like every other `create*`, so it lands in `pending_nodes` and
    /// the ordinary `append_child` attaches what goes into it.
    pub fn create_document_fragment(&mut self) -> u32 {
        let arena_id = self.arena.create_document_fragment();
        let mut b = WebCore::new("#document-fragment");
        b.node_id = arena_id.0;
        // It never renders: it exists to be emptied into something that does,
        // and if one is ever left in a tree it must not draw.
        apply_property(std::sync::Arc::make_mut(&mut b.style), "display", "none");
        self.pending_nodes.insert(arena_id.0, b);
        self.next_node_id = self.next_node_id.max(arena_id.0 + 1);
        arena_id.0
    }

    /// Whether this node is a `DocumentFragment` — the question `append_child`
    /// and `insert_before` ask before deciding what inserting it means.
    pub fn is_document_fragment(&self, id: u32) -> bool {
        id != 0
            && self.arena.is_alive(NodeId(id))
            && self.arena.get(NodeId(id)).node_type == crate::dom::arena::NodeType::DocumentFragment
    }

    // ─── Node comparison and normalisation (DOM §4.4, §4.5) ─────────────────

    /// `node.normalize()` — drop empty text nodes and merge adjacent ones.
    pub fn normalize(&mut self, id: u32) {
        if id == 0 {
            return;
        }
        let children = self.child_nodes(id);
        for &child in &children {
            self.normalize(child);
        }
        // The run being merged INTO. Reset by any non-text child, because two
        // text nodes with an element between them are not adjacent.
        let mut run: u32 = 0;
        for child in children {
            if !self.is_text_node(child) {
                run = 0;
                continue;
            }
            let data = self.text_data(child);
            if data.is_empty() {
                // Removed outright, and does NOT break the run — so `a`, ``,
                // `b` merges to `ab`.
                self.remove_child(child);
                continue;
            }
            if run == 0 {
                run = child;
                continue;
            }
            let merged = format!("{}{}", self.text_data(run), data);
            self.set_text_data(run, &merged);
            self.remove_child(child);
        }
    }

    /// `node.isEqualNode(other)` — structural equality, not identity.
    ///
    /// Attributes live in a map, so they compare as the SET the spec says they
    /// are, with no order to get wrong.
    pub fn is_equal_node(&self, a: u32, b: u32) -> bool {
        if a == b {
            // Identity settles it — for a NODE. Here 0 is the null id and a
            // freed id names nothing, and nothing is not equal to itself.
            return a != 0 && self.arena.is_alive(NodeId(a));
        }
        if a == 0 || b == 0 {
            return false;
        }
        if !self.arena.is_alive(NodeId(a)) || !self.arena.is_alive(NodeId(b)) {
            return false;
        }
        if self.node_type(a) != self.node_type(b) {
            return false;
        }
        let (Some(x), Some(y)) = (self.arena.try_get(NodeId(a)), self.arena.try_get(NodeId(b)))
        else {
            return false;
        };
        if x.tag != y.tag || x.namespaces.namespace() != y.namespaces.namespace()
            || x.namespaces.local_name(&x.tag) != y.namespaces.local_name(&y.tag) {
            return false;
        }
        if self.is_element(a) {
            // DOM §4.5 compares attributes as a SET — "each attribute in A
            // has an attribute in B with the same namespace, local name and
            // value". `AttrMap` is an ordered list and its `==` is
            // order-sensitive, which is right for the list and wrong here, so
            // the set comparison is spelled out rather than borrowed.
            let same_attrs = x.namespaces.attributes_expanded(&x.attributes).count()
                == y.namespaces.attributes_expanded(&y.attributes).count()
                && x.namespaces.attributes_expanded(&x.attributes)
                    .all(|(ns, local, value)| y.namespaces.attribute_value(&y.attributes, ns, local) == Some(value));
            if !same_attrs {
                return false;
            }
        } else if x.text != y.text {
            return false;
        }
        let ca = self.child_nodes(a);
        let cb = self.child_nodes(b);
        ca.len() == cb.len()
            && ca
                .iter()
                .zip(cb.iter())
                .all(|(&p, &q)| self.is_equal_node(p, q))
    }

    /// The root-to-node path, used to put two nodes in tree order.
    fn ancestor_path(&self, id: u32) -> Vec<u32> {
        let mut path = vec![id];
        let mut current = id;
        loop {
            let parent = self.parent_node(current);
            if parent == 0 {
                break;
            }
            path.push(parent);
            current = parent;
        }
        path.reverse();
        path
    }

    /// `node.compareDocumentPosition(other)` — DOM §4.4's bitmask.
    ///
    /// `DISCONNECTED 0x01`, `PRECEDING 0x02`, `FOLLOWING 0x04`,
    /// `CONTAINS 0x08`, `CONTAINED_BY 0x10`, `IMPLEMENTATION_SPECIFIC 0x20`.
    /// Containment always arrives paired with a direction, which is why the
    /// answers below are two bits and not one.
    pub fn compare_document_position(&self, a: u32, b: u32) -> u16 {
        const DISCONNECTED: u16 = 0x01;
        const PRECEDING: u16 = 0x02;
        const FOLLOWING: u16 = 0x04;
        const CONTAINS: u16 = 0x08;
        const CONTAINED_BY: u16 = 0x10;
        const IMPLEMENTATION_SPECIFIC: u16 = 0x20;

        if a == b {
            return 0;
        }
        let pa = self.ancestor_path(a);
        let pb = self.ancestor_path(b);
        if pa.first() != pb.first() {
            // The spec lets an implementation pick the direction for two
            // detached trees, but requires it to be CONSISTENT. Ordering by
            // the node handle is the cheapest thing that is.
            let direction = if a < b { FOLLOWING } else { PRECEDING };
            return DISCONNECTED | IMPLEMENTATION_SPECIFIC | direction;
        }
        let split = pa
            .iter()
            .zip(pb.iter())
            .position(|(x, y)| x != y)
            .unwrap_or_else(|| pa.len().min(pb.len()));
        if split == pa.len() {
            return CONTAINED_BY | FOLLOWING;
        }
        if split == pb.len() {
            return CONTAINS | PRECEDING;
        }
        let siblings = self.child_nodes(pa[split - 1]);
        let ia = siblings.iter().position(|n| *n == pa[split]);
        let ib = siblings.iter().position(|n| *n == pb[split]);
        match (ia, ib) {
            (Some(ia), Some(ib)) if ia < ib => FOLLOWING,
            (Some(_), Some(_)) => PRECEDING,
            _ => DISCONNECTED | IMPLEMENTATION_SPECIFIC | FOLLOWING,
        }
    }

    // ─── The rest of ParentNode / ChildNode (DOM §4.2.6) ────────────────────

    /// Insert before `reference`, or append when there is no reference.
    ///
    /// `insert_before` rejects a reference of 0 rather than treating it as
    /// "at the end", so every caller below has to say which it means.
    fn insert_or_append(&mut self, parent: u32, child: u32, reference: u32) {
        if reference == 0 {
            self.append_child(parent, child);
        } else {
            self.insert_before(parent, child, reference);
        }
    }

    /// `parent.append(...nodes)`.
    pub fn append(&mut self, parent: u32, nodes: &[u32]) {
        for &node in nodes {
            self.append_child(parent, node);
        }
    }

    /// `parent.prepend(...nodes)`.
    ///
    /// Every node goes before the ORIGINAL first child, not before whatever is
    /// first at the time — inserting each before the running first child would
    /// hand the caller its nodes back reversed.
    pub fn prepend(&mut self, parent: u32, nodes: &[u32]) {
        let reference = self.first_child(parent).unwrap_or(0);
        for &node in nodes {
            self.insert_or_append(parent, node, reference);
        }
    }

    /// `node.before(...nodes)`.
    pub fn before(&mut self, id: u32, nodes: &[u32]) {
        let parent = self.parent_node(id);
        if parent == 0 {
            return;
        }
        for &new in nodes {
            self.insert_before(parent, new, id);
        }
    }

    /// `node.after(...nodes)`.
    pub fn after(&mut self, id: u32, nodes: &[u32]) {
        let parent = self.parent_node(id);
        if parent == 0 {
            return;
        }
        let reference = self.next_sibling(id);
        for &new in nodes {
            self.insert_or_append(parent, new, reference);
        }
    }

    /// `node.replaceWith(...nodes)`.
    pub fn replace_with(&mut self, id: u32, nodes: &[u32]) {
        let parent = self.parent_node(id);
        if parent == 0 {
            return;
        }
        for &new in nodes {
            self.insert_before(parent, new, id);
        }
        self.remove_child(id);
    }

    // ─── Serialisation and adjacent insertion (DOM Parsing §3) ─────────────

    /// `element.outerHTML` (getter) — the serialization of the node ITSELF,
    /// where [`inner_html`](Self::inner_html) writes only its children.
    pub fn outer_html(&self, id: u32) -> String {
        if id == 0 {
            return String::new();
        }
        let node = match self
            .find_webcore(id)
            .or_else(|| self.pending_nodes.get(&id))
        {
            Some(n) => n,
            None => return String::new(),
        };
        let mut out = String::new();
        crate::html::serializer::serialize_node(self, node, &mut out);
        out
    }

    /// `element.insertAdjacentElement(position, element)`.
    ///
    /// Returns the inserted element, or `None` for an unknown position or a
    /// placement with no parent to hold it — the IDL's `null`.
    pub fn insert_adjacent_element(&mut self, id: u32, position: &str, other: u32) -> Option<u32> {
        match position.to_ascii_lowercase().as_str() {
            "beforebegin" => {
                let parent = self.parent_node(id);
                if parent == 0 {
                    return None;
                }
                self.insert_before(parent, other, id);
            }
            "afterbegin" => {
                let reference = self.first_child(id).unwrap_or(0);
                self.insert_or_append(id, other, reference);
            }
            "beforeend" => self.append_child(id, other),
            "afterend" => {
                let parent = self.parent_node(id);
                if parent == 0 {
                    return None;
                }
                let reference = self.next_sibling(id);
                self.insert_or_append(parent, other, reference);
            }
            _ => return None,
        }
        Some(other)
    }

    /// Parse and splice an HTML fragment at a relative element position.
    pub(crate) fn insert_adjacent_html(
        &mut self, id: u32, position: &str, html: &str,
    ) -> Result<Vec<u32>, &'static str> {
        let outside_parent = || {
            let parent = self.parent_node(id);
            if parent == 0 || parent == self.document_node() {
                return Err("NoModificationAllowedError");
            }
            Ok(parent)
        };
        let (parent, reference) = match position.to_ascii_lowercase().as_str() {
            "beforebegin" => (outside_parent()?, id),
            "afterbegin" => (id, self.first_child(id).unwrap_or(0)),
            "beforeend" => (id, 0),
            "afterend" => (outside_parent()?, self.next_sibling(id)),
            _ => return Err("SyntaxError"),
        };
        if self.kind != crate::types::DocumentKind::Html {
            return Err("NotSupportedError");
        }
        let fragment = self.contextual_html_fragment(parent, html);
        let inserted = self.child_nodes(fragment);
        self.insert_or_append(parent, fragment, reference);
        self.release_inserted_html_fragment(fragment);
        Ok(inserted)
    }

    fn contextual_html_fragment(&mut self, parent: u32, html: &str) -> u32 {
        let context = self.arena.try_get(NodeId(parent))
            .filter(|node| node.node_type == crate::dom::arena::NodeType::Element &&
                node.namespaces.namespace() == &crate::types::Namespace::Html && node.tag != "html")
            .map_or_else(|| "body".to_owned(), |node| node.tag.to_string());
        // Use a private fragment so ordinary insertion fixes the arena,
        // render tree, live ranges and stylesheet owners in one path.
        let fragment = self.create_document_fragment();
        self.set_fragment_inner_html(fragment, &context, html);
        fragment
    }

    fn release_inserted_html_fragment(&mut self, fragment: u32) {
        debug_assert!(self.child_nodes(fragment).is_empty());
        self.pending_nodes.remove(&fragment);
        self.arena.free(NodeId(fragment));
    }

    /// `element.insertAdjacentText(position, data)`.
    pub fn insert_adjacent_text(&mut self, id: u32, position: &str, data: &str) {
        let text = self.create_text_node(data);
        self.insert_adjacent_element(id, position, text);
    }

    // ─── HTMLElement: dataset, innerText, tabIndex, click (HTML §3.2.6) ─────

    /// `element.dataset` — every `data-*` attribute, keyed the way the IDL
    /// names it rather than the way it is spelled in the markup.
    ///
    /// A snapshot, not the live `DOMStringMap`: Rust has nowhere to put an
    /// object whose property writes reach back into the element, so the pair
    /// [`set_dataset`](Self::set_dataset) / [`remove_dataset`](Self::remove_dataset)
    /// carries the write side.
    pub fn dataset(&self, id: u32) -> Vec<(String, String)> {
        if id == 0 || !self.arena.is_alive(NodeId(id)) {
            return Vec::new();
        }
        let mut out: Vec<(String, String)> = self
            .arena
            .get(NodeId(id))
            .attributes
            .iter()
            .filter_map(|(name, value)| dataset_key(name).map(|k| (k, value.clone())))
            .collect();
        // The attributes live in a map, which has no order of its own. Sorting
        // means two reads of one element answer in the same order.
        out.sort();
        out
    }

    /// `element.dataset[key]`.
    pub fn dataset_get(&self, id: u32, key: &str) -> Option<String> {
        self.get_attribute(id, &dataset_attribute(key))
    }

    /// `element.dataset[key] = value`.
    pub fn set_dataset(&mut self, id: u32, key: &str, value: &str) {
        let name = dataset_attribute(key);
        self.set_attribute(id, &name, value);
    }

    /// `delete element.dataset[key]`.
    pub fn remove_dataset(&mut self, id: u32, key: &str) {
        let name = dataset_attribute(key);
        self.remove_attribute(id, &name);
    }

    /// `element.innerText` — the RENDERED text.
    ///
    /// The difference from `textContent` is the cascade: a subtree the styles
    /// hid contributes nothing, and a block boundary becomes a line break.
    /// Reading `textContent` where a page asked for `innerText` is how hidden
    /// markup leaks into a string a user is shown.
    pub fn inner_text(&self, id: u32) -> String {
        let Some(node) = self.layout_box_node(id) else { return self.text_content(id) };
        if !self.is_connected(id) {
            return self.text_content(id);
        }
        let mut current = Some(id);
        while let Some(element) = current {
            if self.layout_box_node(element).is_some_and(|child| child.used_display() == crate::types::Display::None) {
                return self.text_content(id);
            }
            current = self.parent_element(element);
        }
        let mut out = String::new();
        let mut block_break = false;
        inner_text_into(node, &mut out, &mut block_break);
        out
    }

    /// Replaces the element's children with text and line break elements.
    pub fn set_inner_text(&mut self, id: u32, text: &str) {
        if !text.contains(['\r', '\n']) {
            self.set_text_content(id, text);
            return;
        }
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        let mut lines = normalized.split('\n');
        self.set_text_content(id, lines.next().unwrap_or_default());
        for line in lines {
            let br = self.create_element("br");
            self.append_child(id, br);
            if !line.is_empty() {
                let text = self.create_text_node(line);
                self.append_child(id, text);
            }
        }
    }

    /// `element.tabIndex`.
    ///
    /// The default is not zero for everything: HTML §6.6.3 gives 0 to what is
    /// focusable without the attribute and −1 to the rest, so a `<div>` and a
    /// `<button>` answer differently with no `tabindex` on either.
    pub fn tab_index(&self, id: u32) -> i32 {
        if let Some(value) = self.get_attribute(id, "tabindex") {
            if let Ok(parsed) = value.trim().parse::<i32>() {
                return parsed;
            }
        }
        if id == 0 || !self.arena.is_alive(NodeId(id)) {
            return -1;
        }
        match self.arena.get(NodeId(id)).tag.as_str() {
            // A link is only in the sequence once it has somewhere to go.
            "a" | "area" => {
                if self.get_attribute(id, "href").is_some() {
                    0
                } else {
                    -1
                }
            }
            "button" | "input" | "select" | "textarea" | "iframe" => 0,
            _ => -1,
        }
    }

    /// `element.tabIndex = index`.
    pub fn set_tab_index(&mut self, id: u32, index: i32) {
        self.set_attribute(id, "tabindex", &index.to_string());
    }

    /// `element.click()` — a synthetic click, dispatched like a real one.
    ///
    /// Both registries are notified, exactly as a real click does it: the
    /// `HtmlEvent` listeners bound to boxes, and the NodeId-keyed
    /// `EventTargetMap` that carries capture and bubbling. Notifying only one
    /// would make a synthetic click reach a different set of handlers from a
    /// user's, which is the one thing `click()` must not do.
    pub fn click(&mut self, id: u32) {
        if id == 0 {
            return;
        }
        // HTML §6.4.4 `click()`: a disabled form control does nothing.
        if self.is_actually_disabled(id) {
            return;
        }
        let mut dom_event = crate::dom::events::DomEvent::new("click", id);
        self.dispatch_dom_event(&mut dom_event);
        // Then the element's activation behavior, through the same path a
        // user's click takes (checkbox and radio toggles, labels, dialog
        // commands, `popovertarget`), unless a listener canceled it.
        if !dom_event.default_prevented() && self.get_node(id).is_some() {
            self.activate_control_click(id);
        }
    }

    // ─── CSSOM-View (§5) ───────────────────────────────────────────────────

    /// `element.getClientRects()`.
    ///
    /// One border rect per generated box fragment, including zero-area boxes.
    pub fn get_client_rects(&self, id: u32) -> Vec<Rect> {
        let mut rects = Vec::new();
        self.for_each_client_rect(id, |rect| rects.push(rect));
        rects
    }

    fn client_rect_source_transform(&self, ancestors: &[&WebCore]) -> Option<tiny_skia::Transform> {
        if !ancestors.iter().any(|node| node.style.box_.position == Position::Sticky) {
            return self.client_rect_transform_nodes(ancestors.iter().rev().copied(), |_| None).0;
        }
        let mut context = crate::renderer::display_list_builder::StickyGeometryContext::new(self);
        let offsets: Vec<_> = ancestors.iter().filter_map(|&node| {
            let offset = context.enter(node);
            (node.style.box_.position == Position::Sticky).then_some((node, offset))
        }).collect();
        let mut offsets = offsets.iter().rev().peekable();
        self.client_rect_transform_nodes(ancestors.iter().rev().copied(), |node| {
            if offsets.peek().is_some_and(|(source, _)| std::ptr::eq(*source, node)) {
                offsets.next().map(|(_, offset)| *offset)
            } else { None }
        }).0
    }

    pub(super) fn inline_client_fragment_border_rect(node: &WebCore, fragment: Rect, index: usize,
        published_edges: Option<(bool, bool)>) -> Rect {
        let (left, right) = if node.style.rare().box_decoration_break == crate::types::BoxDecorationBreak::Clone {
            (true, true)
        } else {
            published_edges.unwrap_or_else(|| node.layout.inline_fragment_edges(index,
                node.style.text.direction == crate::types::Direction::RTL))
        };
        node.layout.inline_fragment_border_rect_with_edges(fragment, left, right)
    }

    /// Chrome reports an unfragmented table as one wrapper box under the
    /// table's transform: the grid box with every caption's margin box (a
    /// caption's own transform does not move it).
    fn table_wrapper_rect(node: &WebCore, transform: tiny_skia::Transform) -> Option<Rect> {
        if node.layout.box_fragments.len() > 1 { return None; }
        let mut wrapper = node.layout.box_fragments.first().copied().unwrap_or(node.layout.border_rect);
        for caption in node.effective_children() {
            if caption.used_display() != crate::types::Display::TableCaption { continue; }
            let rect = Self::caption_wrapper_margin_box(caption);
            let (right, bottom) = (wrapper.right().max(rect.right()), wrapper.bottom().max(rect.bottom()));
            wrapper.x = wrapper.x.min(rect.x);
            wrapper.y = wrapper.y.min(rect.y);
            wrapper.w = right - wrapper.x;
            wrapper.h = bottom - wrapper.y;
        }
        Some(crate::types::transformed_rect(wrapper, transform))
    }

    /// A caption's margin box (negative margins shrink it) before its
    /// relative offset, which the wrapper does not include.
    fn caption_wrapper_margin_box(caption: &WebCore) -> Rect {
        let (dx, dy) = caption.layout.caption_relative_offset();
        let (border, layout) = (caption.layout.border_rect, &caption.layout);
        Rect::new(border.x - layout.resolved_margin_left - dx, border.y - layout.resolved_margin_top - dy,
            (border.w + layout.resolved_margin_left + layout.resolved_margin_right).max(0.0),
            (border.h + layout.resolved_margin_top + layout.resolved_margin_bottom).max(0.0))
    }

    fn visit_client_rect_source_boxes<'a>(
        &'a self, node: &'a WebCore, ancestors: &mut Vec<&'a WebCore>, visit: &mut dyn FnMut(Rect),
    ) {
        use crate::types::{ClientRectSource, Display};
        if node.tag == "anonymous-block" || node.used_display() == Display::Contents {
            for child in node.effective_children() {
                if child.used_display() == Display::None || child.style.box_.float != crate::types::Float::None
                    || matches!(child.style.box_.position, Position::Absolute | Position::Fixed) { continue; }
                ancestors.push(child);
                self.visit_client_rect_source_boxes(child, ancestors, visit);
                ancestors.pop();
            }
            return;
        }
        let Some(transform) = self.client_rect_source_transform(ancestors) else { return; };
        if node.used_display() == Display::Inline
            && let Some(publication) = node.layout.client_rect_publication.as_deref()
            && let Some(sources) = publication.sources.as_deref()
        {
            let descendant = |path: &[usize], expected: u32| {
                let mut child = node;
                for &step in path { child = child.effective_children().get(step)?; }
                (child.node_id == expected).then_some(child)
            };
            let current = sources.iter().all(|source| match source {
                ClientRectSource::InlineFragment { index, .. } => node.layout.box_fragments.get(*index).is_some(),
                ClientRectSource::DescendantBox { path, expected_node_id } =>
                    !path.is_empty() && descendant(path, *expected_node_id).is_some(),
            });
            if current {
                for source in sources {
                    match source {
                        ClientRectSource::InlineFragment { index, left_edge, right_edge } => {
                            let fragment = node.layout.box_fragments[*index];
                            let rect = Self::inline_client_fragment_border_rect(node, fragment, *index,
                                Some((*left_edge, *right_edge)));
                            visit(crate::types::transformed_rect(rect, transform));
                        }
                        ClientRectSource::DescendantBox { path, expected_node_id: _ } => {
                            let length = ancestors.len();
                            let mut child = node;
                            for &step in path {
                                child = &child.effective_children()[step];
                                ancestors.push(child);
                            }
                            // A block-level source is a block-in-inline piece,
                            // reported as its anonymous block box: the containing
                            // block's content width at the block's static vertical
                            // extent, under the owner's transforms but not the
                            // block's own transform or relative offset (Chrome:
                            // `<span>a<div style="width:100px;transform:…">` gives
                            // a full-width rect at the unshifted position).
                            let containing = (!child.style.is_inline_level()
                                && child.used_display() != Display::Contents)
                                .then(|| ancestors[..length].iter().rev().find(|ancestor|
                                    !ancestor.style.is_inline_level() && ancestor.used_display() != Display::Contents))
                                .flatten().map(|ancestor| ancestor.layout.content_rect);
                            if let Some(block) = containing
                                && let Some(owner_transform) = self.client_rect_source_transform(&ancestors[..length])
                            {
                                let style = &child.style;
                                let relative_dy = if style.box_.position != Position::Relative { 0.0 }
                                    else if !style.box_.top.is_auto() { self.resolve_scroll_length(&style.box_.top, style, block.h) }
                                    else if !style.box_.bottom.is_auto() { -self.resolve_scroll_length(&style.box_.bottom, style, block.h) }
                                    else { 0.0 };
                                let border = child.layout.border_rect;
                                visit(crate::types::transformed_rect(
                                    Rect::new(block.x, border.y - relative_dy, block.w, border.h), owner_transform));
                            } else {
                                // Recompute from this physical source through its
                                // ancestors. Never compose the owner's matrix twice.
                                self.visit_client_rect_source_boxes(child, ancestors, visit);
                            }
                            ancestors.truncate(length);
                        }
                    }
                }
                return;
            }
        }
        if matches!(node.used_display(), Display::Table | Display::InlineTable) && let Some(wrapper) = Self::table_wrapper_rect(node, transform) {
            visit(wrapper);
        } else if matches!(node.used_display(), Display::Table | Display::InlineTable) {
            if node.layout.box_fragments.is_empty() {
                visit(crate::types::transformed_rect(node.layout.border_rect, transform));
            } else {
                for &fragment in &node.layout.box_fragments {
                    visit(crate::types::transformed_rect(fragment, transform));
                }
            }
            for caption in node.effective_children().iter().filter(|child| child.used_display() == Display::TableCaption) {
                ancestors.push(caption);
                self.visit_client_rect_source_boxes(caption, ancestors, visit);
                ancestors.pop();
            }
        } else if !node.layout.box_fragments.is_empty() {
            let inline = matches!(node.used_display(), Display::Inline | Display::Ruby | Display::RubyText);
            for (index, &fragment) in node.layout.box_fragments.iter().enumerate() {
                let rect = if inline {
                    Self::inline_client_fragment_border_rect(node, fragment, index, None)
                } else { fragment };
                visit(crate::types::transformed_rect(rect, transform));
            }
        } else {
            visit(crate::types::transformed_rect(node.layout.border_rect, transform));
        }
    }

    /// The laid-out copy of a light-DOM node assigned to a slot. Slot
    /// assignment clones slottables into their `<slot>` (`types::slots`), and
    /// the copy keeps the original id, so a host's light children carry no
    /// geometry of their own (Chrome reports the slotted box).
    pub(crate) fn projected_render_copy(&self, id: u32) -> Option<&WebCore> {
        fn find(nodes: &[WebCore], id: u32) -> Option<&WebCore> {
            nodes.iter().find_map(|node| {
                if node.node_id == id && crate::types::is_projected_slot_subtree(node) {
                    return Some(node);
                }
                // A host renders its shadow tree, not its light children,
                // which hold only the intermediate copies of nested slots.
                find(node.effective_children(), id)
            })
        }
        let mut current = self.parent_node(id);
        while current != 0 && !crate::dom::events::is_document_target(current) {
            if let Some(shadow) = self.get_node(current).or_else(|| self.find_webcore(current))
                .and_then(|host| host.shadow_root.as_ref())
                && let Some(found) = find(&shadow.children, id)
            {
                return Some(found);
            }
            current = self.parent_node(current);
        }
        None
    }

    fn for_each_client_rect(&self, id: u32, mut visit: impl FnMut(Rect)) -> bool {
        // SVG content is not laid out as CSS boxes: report its geometry.
        if let Some(rect) = self.svg_element_client_rect(id) {
            if let Some(rect) = rect { visit(rect); }
            return true;
        }
        let Some(node) = self.layout_box_node(id) else {
            return self.node_type(id) == 1;
        };
        // cssom-view-1 §6.1: an element with no associated box has no client
        // rects. `display: contents` generates none; its children's boxes
        // belong to the children (Chrome 156 agrees: an empty list and a
        // zero bounding rect). Anonymous wrappers still expand below.
        if node.used_display() == crate::types::Display::Contents {
            return true;
        }
        let Some(transform) = self.client_rect_transform(id) else {
            return true;
        };
        // css-transforms-2 §6: a projected 3D plane maps its quad, not the
        // flattened matrix.
        let projection = self.client_rect_projection(id);
        let map = |rect: Rect| match &projection {
            Some(h) => crate::renderer::transform_3d::map_rect_bounds(h, rect)
                .unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0)),
            None => crate::types::transformed_rect(rect, transform),
        };
        if node.used_display() == crate::types::Display::Inline
            && node.layout.client_rect_publication.as_deref().is_some_and(|publication| publication.sources.is_some())
        {
            let mut ancestors = vec![node];
            let mut parent = self.scroll_into_view_parent(id);
            while parent != 0 && !crate::dom::events::is_document_target(parent) {
                let Some(ancestor) = self.get_node(parent).or_else(|| self.find_webcore(parent)) else { break; };
                ancestors.push(ancestor);
                parent = self.scroll_into_view_parent(parent);
            }
            ancestors.reverse();
            self.visit_client_rect_source_boxes(node, &mut ancestors, &mut visit);
            return true;
        }
        if matches!(node.used_display(), crate::types::Display::Table | crate::types::Display::InlineTable)
            && !node.layout.box_fragments.is_empty()
        {
            if let Some(wrapper) = Self::table_wrapper_rect(node, transform) {
                visit(wrapper);
            } else {
                for fragment in &node.layout.box_fragments {
                    visit(map(*fragment));
                }
                for caption in node.effective_children() {
                    if caption.used_display() == crate::types::Display::TableCaption
                        && let Some(caption_transform) = self.client_rect_transform(caption.node_id)
                    {
                        visit(crate::types::transformed_rect(Self::caption_wrapper_margin_box(caption), caption_transform));
                    }
                }
            }
        } else if crate::layout::block::fragmentable_display(node)
            && node.layout.box_fragments.len() > 1
        {
            // A block split between columns: one border box per fragment
            // (css-break-3 §5.4 slice; layout publishes them in flow order).
            // A 2D transform applies to each fragment around its own origin
            // (css-break-3 §5, `renderer::fragment_transform`): fragment k's
            // matrix is the first's moved by the difference of their
            // translations, carried through the ancestors' matrices.
            let per_fragment = (projection.is_none() && crate::renderer::fragment_transform::applies(node))
                .then(|| {
                    let ctx = crate::types::TransformCtx { font_px: node.style.font_size_px(16.0, self.root_font_px()),
                        root_font_px: self.root_font_px(), viewport_w: 0.0, viewport_h: 0.0 };
                    let own = |k: usize| crate::renderer::display_list_builder::node_transform_matrix(node,
                        &node.style, &crate::renderer::fragment_transform::reference_rect(node, k), &ctx);
                    let first = own(0);
                    let det = first[0] * first[3] - first[1] * first[2];
                    (det.is_finite() && det.abs() > 1e-6).then(|| (0..node.layout.box_fragments.len()).map(|k| {
                        let m = own(k);
                        let (dx, dy) = (m[4] - first[4], m[5] - first[5]);
                        let (ux, uy) = ((first[3] * dx - first[2] * dy) / det, (first[0] * dy - first[1] * dx) / det);
                        transform.post_translate(transform.sx * ux + transform.kx * uy,
                            transform.ky * ux + transform.sy * uy)
                    }).collect::<Vec<_>>())
                }).flatten();
            for (k, fragment) in node.layout.box_fragments.iter().enumerate() {
                match per_fragment.as_ref() {
                    Some(transforms) => visit(crate::types::transformed_rect(*fragment, transforms[k])),
                    None => visit(map(*fragment)),
                }
            }
        } else if matches!(
            node.used_display(),
            crate::types::Display::Inline
                | crate::types::Display::Ruby
                | crate::types::Display::RubyText
        ) && !node.layout.box_fragments.is_empty()
        {
            for (index, fragment) in node.layout.box_fragments.iter().enumerate() {
                let rect = Self::inline_client_fragment_border_rect(node, *fragment, index, None);
                visit(map(rect));
            }
        } else {
            visit(map(node.layout.border_rect));
        }
        true
    }

    /// `element.scrollIntoView()` with block:start and inline:nearest,
    /// from the innermost scrolling box through the viewport.
    pub fn scroll_into_view(&mut self, id: u32) {
        if self.node_type(id) != 1 || !self.is_connected(id) {
            return;
        }
        if self.defer_scroll_into_skipped_contents(id) {
            self.content_visibility_forced_nearest = false;
            return;
        }
        self.scroll_into_view_inner(id);
    }

    pub(crate) fn scroll_into_view_parent_id(&self, id: u32) -> u32 {
        self.scroll_into_view_parent(id)
    }

    pub(crate) fn scroll_into_view_inner(&mut self, id: u32) {
        self.scroll_into_view_inner_aligned(id, false);
    }

    /// `nearest` aligns both axes to the nearest edge ("if needed", as the
    /// HTML focusing steps scroll); otherwise the block axis aligns to the
    /// start, as `scrollIntoView()` does.
    pub(crate) fn scroll_into_view_inner_aligned(&mut self, id: u32, nearest: bool) {
        let mut current = id;
        while current != 0 {
            if self.find_webcore(current).is_some_and(|node| {
                node.used_display() == crate::types::Display::None
                    || (current == id && node.used_display() == crate::types::Display::Contents)
                    || (current != id && (node.skips_contents() || node.has_css_replacement_image()))
            }) {
                return;
            }
            current = self.scroll_into_view_parent(current);
        }
        let Some(mut target) = self.bounding_border_rect_document(id) else {
            return;
        };
        let target_style = self.get_computed_style(id).cloned();
        let margin_top = target_style
            .as_ref()
            .map(|style| {
                self.resolve_scroll_length(&style.scroll_margin_top, style, self.viewport_h)
            })
            .unwrap_or(0.0);
        let margin_bottom = target_style
            .as_ref()
            .map(|style| {
                self.resolve_scroll_length(&style.scroll_margin_bottom, style, self.viewport_h)
            })
            .unwrap_or(0.0);
        let margin_left = target_style
            .as_ref()
            .map(|style| {
                self.resolve_scroll_length(&style.scroll_margin_left, style, self.viewport_w)
            })
            .unwrap_or(0.0);
        let margin_right = target_style
            .as_ref()
            .map(|style| {
                self.resolve_scroll_length(&style.scroll_margin_right, style, self.viewport_w)
            })
            .unwrap_or(0.0);
        let viewport_body = Self::viewport_overflow_body(&self.root);
        let mut current = self.scroll_into_view_parent(id);
        while current != 0 {
            let current_style = self.get_computed_style(current).cloned();
            let scrollable_y = current_style
                .as_ref()
                .map(|style| {
                    matches!(
                        style.box_.overflow_y,
                        Overflow::Scroll | Overflow::Auto | Overflow::Hidden
                    )
                })
                .unwrap_or(false)
                && self.find_webcore(current).is_some_and(|node|
                    !matches!(node.used_display(), crate::types::Display::None | crate::types::Display::Contents)
                        && node.layout.scroll_height > node.layout.padding_rect.h);
            let scrollable_x = current_style
                .as_ref()
                .map(|style| {
                    matches!(
                        style.box_.overflow_x,
                        Overflow::Scroll | Overflow::Auto | Overflow::Hidden
                    )
                })
                .unwrap_or(false)
                && self.find_webcore(current).is_some_and(|node| {
                    let (left, right) = node.scrollbar_gutter_widths();
                    !matches!(node.used_display(), crate::types::Display::None | crate::types::Display::Contents)
                        && node.layout.scroll_width > node.layout.padding_rect.w - left - right
                });
            if current != self.root.node_id
                && Some(current) != viewport_body
                && (scrollable_x || scrollable_y)
            {
                if let Some(mut view) = self.raw_padding_rect_document(current) {
                    // Scrollbars consume the scrollport, not its padding-box layout.
                    if let Some(node) = self.find_webcore(current) {
                        let (left, right) = node.scrollbar_gutter_widths();
                        view.x += left;
                        view.w = (view.w - left - right).max(0.0);
                        view.h = (view.h - node.horizontal_scrollbar_height()).max(0.0);
                    }
                    let (current_scroll_x, current_scroll_y) = self.find_webcore(current)
                        .map_or((0.0, 0.0), |node| (node.layout.scroll_left, node.layout.scroll_top));
                    // A new alignment supersedes an ongoing smooth scroll,
                    // even when the requested position is the current one.
                    self.smooth_scrolls
                        .retain(|scroll| scroll.element_id != current);
                    let (padding_top, padding_right, padding_left, padding_bottom) = current_style
                        .as_ref()
                        .map(|style| {
                            (
                                self.resolve_scroll_length(
                                    &style.scroll_padding_top,
                                    style,
                                    view.h,
                                ),
                                self.resolve_scroll_length(
                                    &style.scroll_padding_right,
                                    style,
                                    view.w,
                                ),
                                self.resolve_scroll_length(
                                    &style.scroll_padding_left,
                                    style,
                                    view.w,
                                ),
                                self.resolve_scroll_length(
                                    &style.scroll_padding_bottom,
                                    style,
                                    view.h,
                                ),
                            )
                        })
                        .unwrap_or((0.0, 0.0, 0.0, 0.0));
                    let target_top = target.y - margin_top;
                    let mut next_scroll_y = current_scroll_y;
                    if scrollable_y {
                        next_scroll_y = if nearest {
                            current_scroll_y + Self::scroll_into_view_nearest_delta(
                                target_top,
                                target.y + target.h + margin_bottom,
                                view.y + current_scroll_y + padding_top,
                                view.y + current_scroll_y + view.h - padding_bottom,
                            )
                        } else {
                            target_top - view.y - padding_top
                        };
                    }

                    let visible_left = view.x + current_scroll_x + padding_left;
                    let visible_right = view.x + current_scroll_x + view.w - padding_right;
                    let target_left = target.x - margin_left;
                    let target_right = target.x + target.w + margin_right;
                    let mut next_scroll_x = current_scroll_x;
                    if scrollable_x {
                        next_scroll_x += Self::scroll_into_view_nearest_delta(
                            target_left,
                            target_right,
                            visible_left,
                            visible_right,
                        );
                    }

                    if (next_scroll_x - current_scroll_x).abs() > f32::EPSILON
                        || (next_scroll_y - current_scroll_y).abs() > f32::EPSILON
                    {
                        self.scroll_box_to_impl(current, next_scroll_x, next_scroll_y, false, ScrollBehavior::Auto);
                    }
                }
            }
            // Layout coordinates are unscrolled. Outer boxes must see where
            // the inner scrolling box actually places the target.
            target.x -= self.scroll_into_view_offset(current, true);
            target.y -= self.scroll_into_view_offset(current, false);
            current = self.scroll_into_view_parent(current);
        }
        let style = self.root.style.clone();
        let padding_top =
            self.resolve_scroll_length(&style.scroll_padding_top, &style, self.viewport_h);
        let padding_left =
            self.resolve_scroll_length(&style.scroll_padding_left, &style, self.viewport_w);
        let padding_right =
            self.resolve_scroll_length(&style.scroll_padding_right, &style, self.viewport_w);
        let padding_bottom =
            self.resolve_scroll_length(&style.scroll_padding_bottom, &style, self.viewport_h);
        // A target inside a box fixed to the viewport moves with the
        // viewport's scroll only in the axes where that box follows an
        // anchor in the document (css-anchor-position-1 §2.5): only those
        // scroll (WPT `scroll-to-anchored-fixed-000…006`).
        let (follow_x, follow_y) = self.viewport_scroll_moves_target(id);
        let left = target.x - margin_left;
        let right = target.x + target.w + margin_right;
        let visible_left = self.scroll_x + padding_left;
        let visible_right = self.scroll_x + self.viewport_w - padding_right;
        let x = self.scroll_x
            + Self::scroll_into_view_nearest_delta(left, right, visible_left, visible_right);
        let y = if nearest {
            self.scroll_y + Self::scroll_into_view_nearest_delta(
                target.y - margin_top,
                target.y + target.h + margin_bottom,
                self.scroll_y + padding_top,
                self.scroll_y + self.viewport_h - padding_bottom,
            )
        } else {
            target.y - margin_top - padding_top
        };
        let x = if follow_x { x } else { self.scroll_x };
        let y = if follow_y { y } else { self.scroll_y };
        self.smooth_scrolls.retain(|scroll| scroll.element_id != 0);
        self.viewport_scroll_to(
            x,
            y,
            self.viewport_w,
            self.viewport_h,
        );
    }

    /// The axes in which scrolling the viewport moves `id`: both, unless it
    /// is inside a fixed box, which moves only where it follows an anchor's
    /// viewport scroll (`anchor_position::compensated_axes`).
    fn viewport_scroll_moves_target(&self, id: u32) -> (bool, bool) {
        let mut current = id;
        while current != 0 && !crate::dom::events::is_document_target(current) {
            let Some(node) = self.find_webcore(current) else { break };
            if node.style.box_.position == Position::Fixed {
                // Fixed to a transformed (or contained) ancestor, not the
                // viewport: it scrolls with the document.
                let mut above = self.parent_node(current);
                while above != 0 && !crate::dom::events::is_document_target(above) {
                    if self.find_webcore(above).is_some_and(crate::layout::establishes_fixed_positioned_containing_block) {
                        return (true, true);
                    }
                    above = self.parent_node(above);
                }
                let follows = self.anchor_scroll_deps.iter().any(|(query, dep)|
                    *query == current && dep.scroller == crate::layout::anchor_position::VIEWPORT);
                return if follows { crate::layout::anchor_position::compensated_axes(&node.style) } else { (false, false) };
            }
            current = self.parent_node(current);
        }
        (true, true)
    }

    fn scroll_into_view_parent(&self, id: u32) -> u32 {
        // The flat tree (CSSOM View §5 "scroll an element into view" walks
        // the box's containing scrolling boxes): a slotted element's box
        // sits in its slot, which may be a scroll container (WPT
        // cssom-view `scrollIntoView-should-treat-slot-as-scroll-container`).
        if let Some(slot) = self.assigned_slot(id) {
            return slot;
        }
        let parent = self.parent_node(id);
        if parent == 0 {
            self.shadow_root_host(id).unwrap_or(0)
        } else {
            // A ShadowRoot has no CSS box. Composed geometry continues at
            // its host, while the DOM parent remains the fragment itself.
            if crate::dom::arena::is_shadow_node_id(parent)
                || self.arena.host_of_shadow_root(NodeId(parent)).is_some() {
                self.shadow_root_host(parent).unwrap_or(parent)
            } else {
                parent
            }
        }
    }

    fn scroll_into_view_nearest_delta(start: f32, end: f32, view_start: f32, view_end: f32) -> f32 {
        let smaller = end - start <= view_end - view_start;
        if start < view_start && end > view_end {
            0.0
        } else if (start < view_start && smaller) || (end > view_end && !smaller) {
            start - view_start
        } else if end > view_end || start < view_start {
            end - view_end
        } else {
            0.0
        }
    }

    fn scroll_into_view_offset(&self, id: u32, horizontal: bool) -> f32 {
        // Smooth scrolling has not updated layout yet; align outer boxes to
        // the scheduled final position, including clamping and scroll snapping.
        if let Some(scroll) = self
            .smooth_scrolls
            .iter()
            .find(|scroll| scroll.element_id == id)
        {
            if horizontal {
                scroll.target_x
            } else {
                scroll.target_y
            }
        } else {
            self.find_webcore(id).map_or(0.0, |node| {
                if horizontal { node.layout.scroll_left } else { node.layout.scroll_top }
            })
        }
    }

    fn resolve_scroll_length(
        &self,
        length: &crate::types::CssLength,
        style: &crate::types::ComputedStyle,
        percent_basis: f32,
    ) -> f32 {
        let font_px = style.font.font_size.resolve(16.0, 16.0, self.root_font_px());
        length.resolve_vp(
            font_px,
            percent_basis,
            self.root_font_px(),
            self.viewport_w,
            self.viewport_h,
        )
    }

    /// `element.offsetParent` — the nearest POSITIONED ancestor, else the body.
    pub fn offset_parent(&mut self, id: u32) -> Option<u32> {
        // CSSOM View §offsetParent: a statically positioned element also
        // stops at a `td`, `th` or `table` ancestor (WPT css-tables/tentative
        // `table-height-redistribution` measures a `<tbody>` from its table).
        let own_static = self.computed_style_property(id, "position") == "static";
        let mut current = self.parent_node(id);
        while current != 0 {
            let tag = self.tag_name(current).unwrap_or("").to_string();
            if tag == "body" || tag == "html" {
                return self.body();
            }
            if self.computed_style_property(current, "position") != "static"
                || (own_static && matches!(tag.as_str(), "td" | "th" | "table"))
            {
                return Some(current);
            }
            current = self.parent_node(current);
        }
        None
    }

    /// The origin `offsetLeft` / `offsetTop` measure from.
    ///
    /// ⛔ A statically-positioned `body` is NOT subtracted. Every engine
    /// returns the document-relative offset when the offset parent is the body
    /// — a `<div>` at the top of a default page reports `offsetTop` 8, its
    /// distance from the page, not 0, its distance from the body's padding
    /// edge. Subtracting the body put every such element 8px off, which is
    /// most elements on most pages.
    fn offset_origin(&mut self, id: u32) -> (f32, f32) {
        let Some(parent) = self.offset_parent(id) else {
            return (0.0, 0.0);
        };
        if Some(parent) == self.body()
            && self.computed_style_property(parent, "position") == "static"
        {
            return (0.0, 0.0);
        }
        let shift = self.sticky_layout_shift(parent);
        self.raw_padding_rect_document(parent)
            .map(|r| (r.x + shift.0, r.y + shift.1))
            .unwrap_or((0.0, 0.0))
    }

    /// How far the sticky offsets of `id` and its ancestors move its box.
    /// A sticky offset is part of the box's position (css-position-3 §3.4),
    /// so `offsetTop`/`offsetLeft` include it as Chrome 154 and Firefox do
    /// (WPT `position-sticky-left`; `ref-rectangle.js` places its indicator
    /// at the sticky box's `offsetTop`).
    fn sticky_layout_shift(&self, id: u32) -> (f32, f32) {
        let mut current = id;
        let mut sticky = false;
        while current != 0 && !crate::dom::events::is_document_target(current) {
            let Some(node) = self.get_node(current).or_else(|| self.find_webcore(current)) else { break };
            sticky |= node.style.box_.position == Position::Sticky;
            current = self.scroll_into_view_parent(current);
        }
        if !sticky {
            return (0.0, 0.0);
        }
        self.client_rect_sticky_offsets(id).iter()
            .fold((0.0, 0.0), |(x, y), (_, (dx, dy))| (x + dx, y + dy))
    }

    /// `element.offsetTop` — the border box's top edge, relative to
    /// [`offset_parent`](Self::offset_parent) rather than to the viewport.
    pub fn offset_top(&mut self, id: u32) -> f32 {
        let own = self
            .raw_border_rect_document(id)
            .map(|r| r.y + self.sticky_layout_shift(id).1)
            .unwrap_or(0.0);
        (own - self.offset_origin(id).1) / self.cssom_zoom(id)
    }

    /// `element.offsetLeft` — see [`offset_top`](Self::offset_top).
    pub fn offset_left(&mut self, id: u32) -> f32 {
        let own = self
            .raw_border_rect_document(id)
            .map(|r| r.x + self.sticky_layout_shift(id).0)
            .unwrap_or(0.0);
        (own - self.offset_origin(id).0) / self.cssom_zoom(id)
    }

    // ─── The namespaced accessors that were missing their pair ─────────────

    /// `element.hasAttributeNS(namespace, localName)`.
    pub fn has_attribute_ns(&self, id: u32, namespace: &str, local_name: &str) -> bool {
        self.get_attribute_ns(id, namespace, local_name).is_some()
    }

    /// `element.removeAttributeNS(namespace, localName)`.
    ///
    /// Matched the same way `getAttributeNS` matches — by namespace and LOCAL
    /// name — so `xlink:href` goes and `href` stays.
    pub fn remove_attribute_ns(&mut self, id: u32, namespace: &str, local_name: &str) {
        let want = (!namespace.is_empty()).then_some(namespace);
        let qualified = if let Some(node) = self.arena.try_get(NodeId(id)) {
            node.namespaces.qualified_attribute(&node.attributes, want, local_name).map(str::to_owned)
        } else {
            self.find_webcore(id).and_then(|node|
                node.namespaces.qualified_attribute(&node.attributes, want, local_name).map(str::to_owned))
        };
        if let Some(name) = qualified {
            self.remove_attribute_value(id, &name, Some((namespace, local_name)));
        }
    }
}

fn svg_pointer_hit(leaf: u32, steps: &[SvgUseStep], retain_instance: bool) -> PointerHit {
    let Some(first) = steps.first() else { return PointerHit::element(leaf); };
    PointerHit {
        target: first.host,
        svg_use: retain_instance.then(|| SvgUseHit { steps: steps.to_vec(), leaf }),
    }
}

/// Object box coverage in the shape's coordinate system.
fn svg_box_covers(bounds: tiny_skia::Rect, local: tiny_skia::Transform, client: (f32, f32)) -> bool {
    let Some(inverse) = local.invert() else { return false; };
    let mut point = tiny_skia::Point::from_xy(client.0, client.1);
    inverse.map_point(&mut point);
    bounds.width() > 0.0 && bounds.height() > 0.0
        && point.x >= bounds.left() && point.x <= bounds.right()
        && point.y >= bounds.top() && point.y <= bounds.bottom()
}

/// Whether `path`, drawn through `local` into client space, covers the
/// client point (sampled at a one-pixel mask's centre).
fn svg_path_covers(path: &tiny_skia::Path, rule: tiny_skia::FillRule, local: tiny_skia::Transform, client: (f32, f32)) -> bool {
    let Some(mut mask) = tiny_skia::Mask::new(1, 1) else { return false };
    let to_pixel = tiny_skia::Transform::from_translate(0.5 - client.0, 0.5 - client.1).pre_concat(local);
    mask.fill_path(path, rule, false, to_pixel);
    mask.data()[0] > 0
}

/// The axis-aligned bounds of `rect` mapped through `transform`.
fn svg_map_bounds(rect: Rect, transform: tiny_skia::Transform) -> Rect {
    let mut corners = [
        tiny_skia::Point::from_xy(rect.x, rect.y), tiny_skia::Point::from_xy(rect.right(), rect.y),
        tiny_skia::Point::from_xy(rect.x, rect.bottom()), tiny_skia::Point::from_xy(rect.right(), rect.bottom()),
    ];
    transform.map_points(&mut corners);
    let (x0, x1) = corners.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), p| (lo.min(p.x), hi.max(p.x)));
    let (y0, y1) = corners.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), p| (lo.min(p.y), hi.max(p.y)));
    Rect::new(x0, y0, x1 - x0, y1 - y0)
}

/// Per `dir=auto` slot of `host`'s shadow tree (hidden fallbacks included),
/// its direction from its assigned nodes, `None` while it has none (HTML
/// §3.2.6.4 "auto directionality" of a slot; `update_slot_auto_directions`).
fn slot_auto_directions_of(host: &WebCore) -> Vec<(u32, Option<crate::types::Direction>)> {
    use crate::layout::text::{auto_direction_skips, first_strong_direction, first_strong_direction_in_subtree};
    let Some(sr) = host.shadow_root.as_deref() else { return Vec::new() };
    let light = &host.children;
    let assigned = crate::types::slots::slot_assignment(sr, light);
    let mut out = Vec::new();
    fn slots<'a>(nodes: &'a [WebCore], parked: &'a [(u32, Vec<WebCore>)], out: &mut Vec<u32>) {
        for node in nodes {
            if node.tag == "slot" && node.attributes.get("dir").is_some_and(|dir| dir.eq_ignore_ascii_case("auto")) {
                out.push(node.node_id);
            }
            slots(&node.children, parked, out);
            if let Some((_, own)) = parked.iter().find(|(slot, _)| *slot == node.node_id) {
                slots(own, parked, out);
            }
        }
    }
    let mut ids = Vec::new();
    slots(&sr.children, &sr.slot_own_children, &mut ids);
    for id in ids {
        let direction = assigned.iter().find(|(slot, _)| *slot == id).map(|(_, indices)| {
            indices.iter().find_map(|&index| {
                let child = &light[index];
                if child.is_text_node() { first_strong_direction(&child.text) }
                else if auto_direction_skips(child, false) { None }
                else { first_strong_direction_in_subtree(child) }
            }).unwrap_or(crate::types::Direction::LTR)
        });
        out.push((id, direction));
    }
    out
}
