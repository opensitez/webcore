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
use crate::types::{
    Document, Overflow, Position, Rect, ScrollSnapContext, TransformCtx, WebCore, snapped_scroll_x,
    snapped_scroll_y, snapped_viewport_scroll_x, snapped_viewport_scroll_y,
};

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
        let rects = doc.get_client_rects(owner);
        assert!(rects.contains(&expected), "child and ancestor translations: {rects:?}");
        assert!(!rects.contains(&Rect::new(raw.x + 11.0, raw.y + 13.0, raw.w, raw.h)));
        assert!(!rects.contains(&Rect::new(expected.x + 7.0, expected.y + 5.0, raw.w, raw.h)),
            "relative offsets are already resolved into the raw rectangle");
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
        let actual = doc.get_client_rects(owner);
        assert!(actual.windows(expected.len()).any(|window| window == expected.as_slice()),
            "every full-box fragment must retain its own transformed bounds: {actual:?}");
    }

    #[test]
    fn split_client_rect_source_table_grid_and_caption_have_independent_transforms() {
        let doc = fixture("<table id=table><caption id=caption>Caption</caption><tr><td>Cell</td></tr></table>",
            "#host{transform:translate(11px,13px)}table{transform:translate(17px,19px)}caption{transform:translate(5px,7px)}");
        let owner = doc.get_element_by_id("owner").unwrap();
        let table = doc.get_element_by_id("table").unwrap();
        let caption = doc.get_element_by_id("caption").unwrap();
        let expected = doc.get_client_rects(table);
        assert!(expected.len() >= 2, "grid and caption are separate boxes");
        assert!(expected.contains(&doc.get_client_rects(caption)[0]));
        let actual = doc.get_client_rects(owner);
        assert!(actual.windows(expected.len()).any(|window| window == expected.as_slice()),
            "table wrapper must not replace its grid/caption boxes: {actual:?}");
    }

    #[test]
    fn split_client_rect_source_anonymous_inline_expansion_preserves_border_edges() {
        let mut doc = fixture("<div id=block></div>", "#host{transform:translate(11px,13px)}");
        let owner = doc.get_element_by_id("owner").unwrap();
        let mut inline = WebCore::new("span");
        inline.node_id = u32::MAX;
        std::sync::Arc::make_mut(&mut inline.style).display = Display::Inline;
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
        assert!(doc.get_client_rects(owner).contains(&expected));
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

    /// Get an attribute value.
    pub fn get_attribute(&self, id: u32, key: &str) -> Option<String> {
        if id == 0 {
            return None;
        }
        let folded = self.fold_name(key);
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
            .and_then(|n| n.attributes.get(&folded).cloned())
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
        let node = match self.find_webcore(id) {
            Some(n) => n,
            // A node created but never inserted still has an `innerHTML`.
            None => match self.pending_nodes.get(&id) {
                Some(n) => n,
                None => return String::new(),
            },
        };
        let mut out = String::new();
        for child in &node.children {
            crate::html::serializer::serialize_box(child, &mut out);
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

    /// Recursively rebuild `src` with fresh identities in BOTH stores.
    ///
    /// `src` must be owned by the caller, not borrowed out of `self` — the
    /// arena writes here need `&mut self`.
    fn clone_subtree(&mut self, src: &WebCore, deep: bool) -> WebCore {
        let new_id = match src.tag.as_str() {
            "#text" => self.arena.create_text(&src.text),
            "#comment" => self.arena.create_comment(&src.text),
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
        if let Some(node) = self.find_webcore_mut(id) {
            node.text = data.to_string();
            node.layout.layout_dirty = true;
            node.layout.intrinsic_dirty = true;
        }
        self.style_dirty = true;
        self.sync_dynamic_style_sheets();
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
        let mut cur = id;
        loop {
            // A shadow root is the root of its tree unless `composed` asks to
            // cross the boundary — that is the whole point of the option.
            if !composed {
                if let Some(host) = self.shadow_host(cur) {
                    let _ = host;
                    // The shadow tree's root is its topmost node; without a
                    // ShadowRoot node to name, the host stands in for it.
                    if let Some(h) = self.shadow_host(cur) {
                        return h;
                    }
                }
            }
            let parent = self.parent_node(cur);
            if parent == 0 {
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
            .contains_key(&self.fold_name(name))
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
        if let Some(node) = self.find_webcore_mut(id) {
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

    /// Host/browser autofill state for `:autofill`.
    ///
    /// Autofill is not a content attribute, so this updates element state only
    /// and dirties style for selector re-matching.
    pub fn set_autofilled(&mut self, id: u32, autofilled: bool) {
        if let Some(node) = self.find_webcore_mut(id) {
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
        if self.is_inert(id)
            || self.is_actually_disabled(id)
            || !self
                .find_webcore(id)
                .is_some_and(crate::types::is_focusable_node)
        {
            return;
        }
        self.set_focus_target(id, self.keyboard_focus);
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
        self.root.style.font_size.resolve_vp(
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
                .map(|s| !matches!(s.position, crate::types::Position::Static))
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
        let node = self.find_webcore_mut(id)?;
        node.attach_shadow(mode, "");
        // Returns the SHADOW ROOT, as the IDL says — not the host.
        node.shadow_root.as_ref().map(|sr| sr.node_id)
    }

    /// Resolve a shadow root id to the element that hosts it.
    fn host_of_shadow_root(&self, shadow_id: u32) -> Option<u32> {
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
        self.host_of_shadow_root(shadow_id)
    }

    /// `shadowRoot.mode`.
    pub fn shadow_root_mode(&self, shadow_id: u32) -> Option<crate::types::ShadowMode> {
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

    /// `shadowRoot.adoptedStyleSheets` — constructed sheets applied to the
    /// tree, held as their source text.
    pub fn shadow_adopted_stylesheets(&self, shadow_id: u32) -> Vec<String> {
        self.shadow_root_by_id(shadow_id)
            .map(|sr| sr.adopted_stylesheets.clone())
            .unwrap_or_default()
    }

    /// Replace `adoptedStyleSheets` and fold the rules into the scoped sheet,
    /// so adopting one actually STYLES the tree rather than only recording it.
    pub fn set_shadow_adopted_stylesheets(&mut self, shadow_id: u32, sheets: Vec<String>) {
        let Some(sr) = self.shadow_root_by_id_mut(shadow_id) else {
            return;
        };
        sr.adopted_stylesheets = sheets.clone();
        for css in &sheets {
            sr.stylesheet.parse_and_add_author(css);
        }
        sr.stylesheet.rebuild_index();
    }

    /// `shadowRoot.activeElement` — the focused node, when it is inside THIS
    /// shadow tree. Focus outside it is not this root's business.
    pub fn shadow_active_element(&self, shadow_id: u32) -> Option<u32> {
        let focused = self.focused_box;
        if focused == 0 {
            return None;
        }
        let host = self.host_of_shadow_root(shadow_id)?;
        let sr = self.find_webcore(host)?.shadow_root.as_ref()?;
        fn contains(nodes: &[WebCore], id: u32) -> bool {
            nodes
                .iter()
                .any(|n| n.node_id == id || contains(&n.children, id))
        }
        if contains(&sr.children, focused) {
            Some(focused)
        } else {
            None
        }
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
        match self.find_webcore_mut(host) {
            Some(node) => node.set_shadow_content(html),
            None => false,
        }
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
        find_slot(&host.shadow_root.as_ref()?.children, &want)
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
        if self.query_selector_all(selectors).contains(&id) {
            return true;
        }
        self.find_webcore(id).is_some()
            && crate::dom::query_selector_all_ids(&self.root, selectors).contains(&id)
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
                crate::dom::query_selector_all_ids(&self.root, selectors)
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
        let wanted: Vec<&str> = names.split_ascii_whitespace().collect();
        if wanted.is_empty() {
            return Vec::new();
        }
        self.get_elements_by_tag_name("*")
            .into_iter()
            .filter(|id| wanted.iter().all(|c| self.class_list_contains(*id, c)))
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
        self.viewport_w = width;
        self.viewport_h = height;
        let mut engine = crate::layout::LayoutEngine::new();
        engine.viewport_h = height;
        engine.layout(self, width);
    }
}

// ─── Name folding ───────────────────────────────────────────────────────────

impl Document {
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

    /// `node.nodeName` — the tag for an element, `#text` / `#comment` /
    /// `#document` for the rest. The arena already stores exactly those
    /// strings in `tag`, so this is a read, not a mapping.
    ///
    /// NOT upper-cased. WHATWG upper-cases only for HTML elements in an HTML
    /// document, and `vybe_widgets::node_name` returns the tag verbatim; an
    /// engine that upper-cased here would answer differently from the engine
    /// it is meant to replace.
    pub fn node_name(&self, id: u32) -> String {
        if id == 0 {
            return String::new();
        }
        // A `ShadowRoot` IS a `DocumentFragment` (DOM §4.8), and every node
        // answers a `nodeName` — a fragment's is `#document-fragment`. Shadow
        // nodes are not arena nodes, so the arena guard below answered `""`
        // for the whole shadow tree.
        if !self.arena.is_alive(NodeId(id)) {
            if self.shadow_root_by_id(id).is_some() {
                return "#document-fragment".to_string();
            }
            if let Some(node) = self.find_webcore(id) {
                return match node.tag.as_str() {
                    "#text" | "#comment" => node.tag.clone(),
                    tag => tag.to_ascii_uppercase(),
                };
            }
            return String::new();
        }
        let node = self.arena.get(NodeId(id));
        let name = node.tag.clone();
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
        let html_namespace = match node.namespace.as_deref() {
            None => true,
            Some(ns) => ns == crate::dom::HTML_NAMESPACE,
        };
        if matches!(self.kind, crate::types::DocumentKind::Html)
            && matches!(node.node_type, crate::dom::arena::NodeType::Element)
            && html_namespace
        {
            return name.to_ascii_uppercase();
        }
        name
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
        while cur.is_some() {
            let parent = self.arena.get(cur).parent;
            if parent.0 == root {
                return true;
            }
            cur = parent;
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

    /// `document.getElementsByTagName()` — tree order, ASCII case-insensitive
    /// as HTML requires (`<DIV>` and `<div>` are the same tag). Returns a
    /// SNAPSHOT, not a live `HTMLCollection`; liveness cannot survive a
    /// `Vec<u32>` return and is lost at this boundary either way.
    pub fn get_elements_by_tag_name(&self, tag: &str) -> Vec<u32> {
        // Folded, not blanket-lowercased: an HTML document matches
        // case-insensitively because BOTH sides fold, while an XML document
        // must distinguish `<Rect>` from `<rect>`. Hardcoding
        // `eq_ignore_ascii_case` here would have made XML lookups match the
        // wrong elements.
        let want = self.fold_name(tag);
        let all = want == "*";
        let mut out = Vec::new();
        fn walk(doc: &Document, node: &WebCore, want: &str, all: bool, out: &mut Vec<u32>) {
            if all || doc.fold_name(&node.tag) == want {
                // Text and comment boxes carry `#text` / `#comment` as their
                // tag and are not elements, so `*` must not collect them.
                if doc.node_type(node.node_id) == 1 {
                    out.push(node.node_id);
                }
            }
            for child in &node.children {
                walk(doc, child, want, all, out);
            }
        }
        walk(self, &self.root, &want, all, &mut out);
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
        apply_property(
            std::sync::Arc::make_mut(&mut b.style),
            "display",
            crate::html::default_display(tag),
        );
        self.pending_nodes.insert(arena_id.0, b);
        if tag == "style" {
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

        let custom_nodes = self.custom_subtree_ids(child_id);
        if !custom_nodes.is_empty() && self.is_connected(child_id) {
            self.custom_disconnected(&custom_nodes);
        }

        // Where the node is about to land, for the live-range hook below.
        let insert_index = self.insertion_range_index(parent_id, None);

        // Update arena
        let arena_parent = self
            .arena
            .try_get(NodeId(child_id))
            .map_or(crate::dom::arena::NodeId::NONE, |n| n.parent);
        if arena_parent.is_some() {
            self.arena.remove_child(NodeId(child_id));
        }
        self.arena.append_child(NodeId(parent_id), NodeId(child_id));

        // Update WebCore tree
        let child_box = if let Some(b) = self.pending_nodes.remove(&child_id) {
            b
        } else {
            self.detach_webcore(child_id)
                .unwrap_or_else(|| WebCore::new("#error"))
        };

        let indexed_parent_path = self.node_index.get(&parent_id).and_then(|path| {
            let mut node = &self.root;
            for step in path {
                node = node.children.get(*step as usize)?;
            }
            (node.node_id == parent_id).then(|| path.clone())
        });
        let mut appended_index = None;
        if let Some(parent) = self.find_webcore_mut(parent_id) {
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
        }
        if let Some(index) = insert_index {
            self.ranges_after_insert(parent_id, index);
        }
        self.sync_dynamic_style_sheets();
        if !custom_nodes.is_empty() && self.is_connected(child_id) {
            self.custom_connected(&custom_nodes);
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

        let custom_nodes = self.custom_subtree_ids(child_id);
        if !custom_nodes.is_empty() && self.is_connected(child_id) {
            self.custom_disconnected(&custom_nodes);
        }

        let insert_index = self.insertion_range_index(parent_id, Some(reference_id));

        // Update arena
        let arena_parent = self
            .arena
            .try_get(NodeId(child_id))
            .map_or(crate::dom::arena::NodeId::NONE, |n| n.parent);
        if arena_parent.is_some() {
            self.arena.remove_child(NodeId(child_id));
        }
        self.arena
            .insert_before(NodeId(parent_id), NodeId(child_id), NodeId(reference_id));

        // Update WebCore tree
        let child_box = if let Some(b) = self.pending_nodes.remove(&child_id) {
            b
        } else {
            self.detach_webcore(child_id)
                .unwrap_or_else(|| WebCore::new("#error"))
        };

        if let Some(parent) = self.find_webcore_mut(parent_id) {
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
        }
        if let Some(index) = insert_index {
            self.ranges_after_insert(parent_id, index);
        }
        self.sync_dynamic_style_sheets();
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
        // Get parent before removing
        let parent_id = self
            .arena
            .try_get(NodeId(child_id))
            .map_or(0, |n| n.parent.0);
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
        self.arena.remove_child(NodeId(child_id));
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
            self.pending_nodes.insert(child_id, detached);
            self.style_dirty = true;
        }
        // Mark parent dirty for layout
        if parent_id != 0 {
            if let Some(parent) = self.find_webcore_mut(parent_id) {
                parent.layout.layout_dirty = true;
                parent.layout.intrinsic_dirty = true;
                parent.has_dirty_layout_descendant = true;
            }
        }
        self.sync_dynamic_style_sheets();
        if was_connected {
            self.custom_disconnected(&custom_nodes);
        }
    }

    /// Set an attribute on an element. Sets STYLE dirty flag + layout dirty.
    pub fn set_attribute(&mut self, id: u32, key: &str, value: &str) {
        if id == 0 {
            return;
        }
        let key = &self.fold_name(key);
        let old_value = self.get_attribute(id, key);
        let details_change = (key == "open" && self.tag_name(id) == Some("details"))
            .then(|| crate::css::capture_details_open_change(self));
        self.arena.set_attribute(NodeId(id), key, value);
        let mut canvas_resized = None;
        if let Some(node) = self.find_webcore_mut(id) {
            node.attributes.insert(key, value);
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
        } else {
            self.style_dirty = true;
        }
        if key == "media" && self.dynamic_style_slots.contains_key(&id) {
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
        if let Some(sel) = self.find_webcore_mut(select) {
            crate::html::forms::run_selectedness_setting_algorithm(sel);
            sel.layout.layout_dirty = true;
        }
        self.style_dirty = true;
    }

    /// Remove an attribute from an element. Sets STYLE dirty flag.
    pub fn remove_attribute(&mut self, id: u32, key: &str) {
        if id == 0 {
            return;
        }
        let key = &self.fold_name(key);
        let old_value = self.get_attribute(id, key);
        let details_change = (key == "open" && self.tag_name(id) == Some("details"))
            .then(|| crate::css::capture_details_open_change(self));
        self.arena.remove_attribute(NodeId(id), key);
        if let Some(node) = self.find_webcore_mut(id) {
            node.attributes.remove(key);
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
        } else {
            self.style_dirty = true;
        }
        if key == "media" && self.dynamic_style_slots.contains_key(&id) {
            self.sync_dynamic_style_sheets();
        }
        if old_value.is_some() {
            self.custom_attribute_changed(id, key, old_value.as_deref(), None);
        }
    }

    /// Keep scalar attributes in the native SVG tree aligned with its DOM projection.
    fn sync_svg_attribute(&mut self, id: u32, key: &str, value: Option<&str>) {
        let Some(path) = self.find_webcore(id).and_then(|node| node.svg_tree_path.clone()) else { return; };
        let Some(owner) = find_svg_owner_for_node_mut(&mut self.root, id) else { return; };
        let Some(document) = owner.svg_document.as_mut() else { return; };
        if let Some(node) = document.root.at_path_mut(&path) {
            node.set_attribute(crate::svg::source::html_svg_attribute_name(key), value);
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

        // Parse HTML fragment
        let fragment = crate::html::parse_html(html);
        // The fragment comes back wrapped in `<html><head></head><body>…`, and
        // `innerHTML` means the CONTENT. Take the body's children by finding
        // body, not by indexing: this used to check `children[0]`, which the
        // synthesised `<head>` displaced.
        let new_children: Vec<WebCore> =
            match fragment.root.children.iter().position(|c| c.tag == "body") {
                Some(at) => {
                    let mut children = fragment.root.children;
                    std::mem::take(&mut children[at].children)
                }
                None => fragment.root.children,
            };

        // Detached, not destroyed — see `set_text_content`, which this is the
        // markup-shaped twin of. A freed id gets RECYCLED, and every map keyed
        // by node id then aliases a dead node onto a live one.
        for child in self.child_nodes(id) {
            self.remove_child(child);
        }

        // Set new children on WebCore
        if let Some(node) = self.find_webcore_mut(id) {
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
        if let Some(longhand) = crate::css::break_property_longhand(&prop_lower) {
            let (value, important) = split_important_suffix(value);
            let mut props = parse_inline_style(&current);
            let existing = props.iter().position(|decl|
                crate::css::break_property_longhand(&decl.name) == Some(longhand));
            if value.is_empty() {
                props.retain(|decl| crate::css::break_property_longhand(&decl.name) != Some(longhand));
            } else {
                let normalized = crate::css::break_cssom_value(&prop_lower, &value, false);
                let decl = InlineStyleDecl {
                    name: if normalized.is_some() { longhand.into() } else { prop_lower },
                    value: normalized.unwrap_or(value),
                    important,
                };
                if let Some(index) = existing {
                    if props[index + 1..].iter().any(|decl| decl.name == "all") {
                        props.remove(index);
                        props.push(decl);
                    } else {
                        props[index] = decl;
                    }
                } else { props.push(decl); }
            }
            self.set_attribute(id, "style", &serialize_inline_style(&props));
            return;
        }
        let mut props = parse_inline_style(&current);
        // CSSOM §6.7.2: `setProperty(prop, "")` REMOVES the declaration. It
        // used to store the empty string, which serialized as a malformed
        // `position: ` — a declaration the parser then dropped, so the property
        // looked removed while `style` carried a syntax error that any
        // round-trip through `cssText` would preserve.
        if value.trim().is_empty() {
            props.retain(|decl| decl.name != prop_lower);
            if let Some(longhands) = inline_shorthand_longhands(&prop_lower) {
                props.retain(|decl| !longhands.contains(&decl.name.as_str()));
            }
        } else if let Some(names) = definition_shorthand_longhands(&prop_lower)
            && crate::css::apply::value_needs_substitution(value)
        {
            props.retain(|decl| decl.name != prop_lower && !names.contains(&decl.name.as_str()));
            let (value, important) = split_important_suffix(value);
            props.push(InlineStyleDecl { name: prop_lower, value, important });
        } else if let Some(expanded) = expand_inline_shorthand(&prop_lower, value) {
            props.retain(|decl| {
                decl.name != prop_lower
                    && inline_shorthand_longhands(&prop_lower)
                        .map(|longhands| !longhands.contains(&decl.name.as_str()))
                        .unwrap_or(true)
            });
            props.extend(expanded);
        } else if let Some(entry) = props.iter_mut().find(|decl| decl.name == prop_lower) {
            let (new_value, important) = split_important_suffix(value);
            entry.value = new_value;
            entry.important = important;
        } else {
            let (new_value, important) = split_important_suffix(value);
            props.push(InlineStyleDecl {
                name: prop_lower,
                value: new_value,
                important,
            });
        }
        let new_style = serialize_inline_style(&props);
        self.set_attribute(id, "style", &new_style);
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
        parse_inline_style(&style_attr)
            .into_iter()
            .find(|decl| decl.name == prop_lower)
            .map(|decl| decl.value)
    }

    /// Get a single CSS property's priority from the element's inline style.
    pub fn get_style_property_priority(&self, id: u32, prop: &str) -> Option<String> {
        let style_attr = self.get_attribute(id, "style")?;
        let prop_lower = prop.to_ascii_lowercase();
        if is_definition_property(&prop_lower) {
            return definition_inline_value(&parse_inline_style(&style_attr), &prop_lower)
                .map(|(_, important)| if important { "important".into() } else { String::new() });
        }
        parse_inline_style(&style_attr)
            .into_iter()
            .find(|decl| decl.name == prop_lower
                || crate::css::break_property_longhand(&prop_lower).is_some_and(|longhand|
                    crate::css::break_property_longhand(&decl.name) == Some(longhand)))
            .map(|decl| {
                if decl.important {
                    "important".to_string()
                } else {
                    String::new()
                }
            })
    }

    /// Count declarations in the element's inline style.
    pub fn style_property_len(&self, id: u32) -> usize {
        self.get_attribute(id, "style")
            .map(|style| parse_inline_style(&style).len())
            .unwrap_or(0)
    }

    /// Return the declaration name at `index` in the element's inline style.
    pub fn style_property_item(&self, id: u32, index: usize) -> Option<String> {
        self.get_attribute(id, "style")
            .and_then(|style| parse_inline_style(&style).into_iter().nth(index))
            .map(|decl| crate::css::break_property_longhand(&decl.name)
                .map(str::to_owned).unwrap_or(decl.name))
    }

    /// Remove a CSS property from the element's inline style.
    pub fn remove_style_property(&mut self, id: u32, prop: &str) -> Option<String> {
        if id == 0 {
            return None;
        }
        let current = self.get_attribute(id, "style").unwrap_or_default();
        let prop_lower = prop.to_ascii_lowercase();
        let break_longhand = crate::css::break_property_longhand(&prop_lower);
        let grid_longhands = definition_shorthand_longhands(&prop_lower);
        let mut removed = is_definition_property(&prop_lower)
            .then(|| self.get_style_property(id, &prop_lower)).flatten();
        let props: Vec<InlineStyleDecl> = parse_inline_style(&current)
            .into_iter()
            .filter(|decl| {
                if decl.name == prop_lower || grid_longhands.is_some_and(|names| names.contains(&decl.name.as_str()))
                    || break_longhand.is_some_and(|longhand|
                    crate::css::break_property_longhand(&decl.name) == Some(longhand)) {
                    if removed.is_none() {
                        removed = Some(if break_longhand.is_some() {
                            if decl.name == prop_lower { decl.value.clone() }
                            else {
                                crate::css::break_cssom_value(&decl.name, &decl.value,
                                    prop_lower.starts_with("page-break-")).unwrap_or_default()
                            }
                        } else { decl.value.clone() });
                    }
                    false
                } else {
                    true
                }
            })
            .collect();
        if props.is_empty() {
            self.remove_attribute(id, "style");
        } else {
            let new_style = serialize_inline_style(&props);
            self.set_attribute(id, "style", &new_style);
        }
        removed
    }

    // ── Stylesheet CSSOM ──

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
        let inserted = self.stylesheet.insert_author_rule(css_text, rule_index)?;
        self.style_dirty = true;
        Ok(inserted)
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
        self.stylesheet.delete_rule(rule_index)?;
        self.style_dirty = true;
        Ok(())
    }

    // ── Layout queries ──

    fn raw_border_rect_document(&self, id: u32) -> Option<Rect> {
        let node = self.get_node(id).or_else(|| self.find_webcore(id))?;
        Some(node.layout.border_rect)
    }

    fn raw_padding_rect_document(&self, id: u32) -> Option<Rect> {
        let node = self.get_node(id).or_else(|| self.find_webcore(id))?;
        Some(node.layout.padding_rect)
    }

    fn bounding_border_rect_document(&self, id: u32) -> Option<Rect> {
        // `get_node` walks the LIGHT tree only. A shadow node is a real box
        // with a real rect — it is just not reachable from `root.children` —
        // so the shadow-aware lookup is the fallback rather than a second
        // answer for the same node.
        let node = self.get_node(id).or_else(|| self.find_webcore(id))?;
        let rect = node.layout.border_rect;
        // ⛔ The TRANSFORMED border box — CSSOM View §4 says this returns the
        // bounding rectangle of the element's transformed border boxes, and
        // this answered the untransformed one, so a page could not find out
        // where a transformed element actually is.
        //
        // Costs nothing on the overwhelmingly common path: no transform, no
        // work. Only the element's OWN transform is composed — an ancestor's
        // is not, which is a further step.
        if !node.transform_applies()
            || node.style.transform.is_empty()
            || node.style.transform == "none"
        {
            return Some(rect);
        }
        let m = crate::renderer::display_list_builder::compute_transform_matrix(
            &node.style,
            &rect,
            &crate::types::TransformCtx {
                font_px: node.style.font_size_px(16.0, 16.0),
                root_font_px: 16.0,
                viewport_w: self.viewport_w,
                viewport_h: self.viewport_h,
            },
        );
        let pt = |x: f32, y: f32| (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]);
        let corners = [
            pt(rect.x, rect.y),
            pt(rect.x + rect.w, rect.y),
            pt(rect.x, rect.y + rect.h),
            pt(rect.x + rect.w, rect.y + rect.h),
        ];
        let (mut x0, mut y0) = (f32::INFINITY, f32::INFINITY);
        let (mut x1, mut y1) = (f32::NEG_INFINITY, f32::NEG_INFINITY);
        for (x, y) in corners {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
        Some(Rect::new(x0, y0, x1 - x0, y1 - y0))
    }

    /// Get the bounding rect of a node (border box in viewport coordinates).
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
        let (transform, has_sticky) = self.client_rect_transform_pass(id, &[]);
        if !has_sticky {
            return transform;
        }
        self.client_rect_transform_pass(id, &self.client_rect_sticky_offsets(id))
            .0
    }

    fn client_rect_transform_pass(
        &self,
        id: u32,
        sticky_offsets: &[(u32, (f32, f32))],
    ) -> (Option<tiny_skia::Transform>, bool) {
        let mut sticky_offsets = sticky_offsets.iter().rev().peekable();
        let mut current = id;
        let nodes = std::iter::from_fn(|| {
            if current == 0 || crate::dom::events::is_document_target(current) { return None; }
            let node = self.get_node(current).or_else(|| self.find_webcore(current))?;
            current = self.scroll_into_view_parent(current);
            Some(node)
        });
        let result = self.client_rect_transform_nodes(nodes, |node| {
            if sticky_offsets.peek().is_some_and(|(id, _)| *id == node.node_id) {
                sticky_offsets.next().map(|(_, offset)| *offset)
            } else { None }
        });
        if !crate::dom::events::is_document_target(current) { return (None, false); }
        result
    }

    fn client_rect_transform_nodes<'a>(
        &self, nodes: impl Iterator<Item = &'a WebCore>,
        mut sticky_offset: impl FnMut(&WebCore) -> Option<(f32, f32)>,
    ) -> (Option<tiny_skia::Transform>, bool) {
        let mut has_sticky = false;
        let mut transform = tiny_skia::Transform::identity();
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
            has_sticky |= node.style.position == Position::Sticky;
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
                transform = tiny_skia::Transform::from_translate(
                    -node.layout.scroll_left,
                    -node.layout.scroll_top,
                )
                .pre_concat(transform);
            }
            let transform_context = TransformCtx {
                font_px: node.style.font_size_px(root_font_px, root_font_px),
                root_font_px,
                viewport_w: self.viewport_w,
                viewport_h: self.viewport_h,
            };
            let sampled_matrix = self.animation_overrides.get(&node.node_id)
                .and_then(|samples| crate::renderer::animation_transform_matrix(node, samples, &transform_context));
            if let Some([a, b, c, d, e, f]) = sampled_matrix.or_else(|| {
                (node.transform_applies() && node.style.has_transform()).then(||
                    crate::renderer::display_list_builder::compute_transform_matrix(
                        &node.style,
                        &crate::types::transform_reference_rect(node),
                        &transform_context,
                    ))
            }) {
                transform = tiny_skia::Transform::from_row(a, b, c, d, e, f).pre_concat(transform);
            }
            if let Some((x, y)) = sticky_offset(node) {
                if out_of_flow.is_none() {
                    transform = tiny_skia::Transform::from_translate(x, y).pre_concat(transform);
                }
            }
            if out_of_flow.is_none()
                && matches!(node.style.position, Position::Fixed | Position::Absolute)
            {
                out_of_flow = Some(node.style.position);
            }
            first = false;
        }
        if out_of_flow != Some(Position::Fixed) {
            transform = tiny_skia::Transform::from_translate(-self.scroll_x, -self.scroll_y)
                .pre_concat(transform);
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
            if node.style.position == Position::Sticky {
                offsets.push((node.node_id, offset));
            }
        }
        offsets
    }

    /// Get the offset width (border box width).
    pub fn offset_width(&self, id: u32) -> f32 {
        self.raw_border_rect_document(id)
            .map(|r| r.w)
            .unwrap_or(0.0)
    }

    /// Get the offset height (border box height).
    pub fn offset_height(&self, id: u32) -> f32 {
        self.raw_border_rect_document(id)
            .map(|r| r.h)
            .unwrap_or(0.0)
    }

    /// `element.clientTop` — top border width.
    pub fn client_top(&self, id: u32) -> f32 {
        self.find_webcore(id)
            .map(|node| node.layout.resolved_border_top)
            .unwrap_or(0.0)
    }

    /// `element.clientLeft` — left border width.
    pub fn client_left(&self, id: u32) -> f32 {
        self.find_webcore(id)
            .map(|node| node.layout.resolved_border_left)
            .unwrap_or(0.0)
    }

    /// `element.clientWidth` — padding box width, excluding borders.
    pub fn client_width(&self, id: u32) -> f32 {
        if self.cssom_viewport_client_owner(id) {
            return self.viewport_w;
        }
        self.find_webcore(id)
            .map(|node| {
                let (left, right) = node.scrollbar_gutter_widths();
                (node.layout.padding_rect.w - left - right).max(0.0)
            })
            .unwrap_or(0.0)
    }

    /// `element.clientHeight` — padding box height, excluding borders.
    pub fn client_height(&self, id: u32) -> f32 {
        if self.cssom_viewport_client_owner(id) {
            return self.viewport_h;
        }
        self.raw_padding_rect_document(id)
            .map(|r| r.h)
            .unwrap_or(0.0)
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
            .unwrap_or(0.0)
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
            .unwrap_or(0.0)
    }

    /// `element.scrollWidth`.
    pub fn element_scroll_width(&self, id: u32) -> f32 {
        if (id == self.root.node_id && !self.cssom_quirks_mode())
            || self.cssom_quirks_body_axes(id).is_some_and(|axes| !axes.0)
        {
            return self.cached_scroll_width().max(self.viewport_w);
        }
        self.find_webcore(id)
            .map(|node| node.layout.scroll_width)
            .unwrap_or(0.0)
    }

    /// `element.scrollHeight`.
    pub fn element_scroll_height(&self, id: u32) -> f32 {
        if (id == self.root.node_id && !self.cssom_quirks_mode())
            || self.cssom_quirks_body_axes(id).is_some_and(|axes| !axes.1)
        {
            return self.cached_scroll_height().max(self.viewport_h);
        }
        self.find_webcore(id)
            .map(|node| node.layout.scroll_height)
            .unwrap_or(0.0)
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
            has_box && scrollable(self.root.style.overflow_x) && scrollable(body.style.overflow_x),
            has_box && scrollable(self.root.style.overflow_y) && scrollable(body.style.overflow_y),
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
        self.element_scroll_to_impl(id, x, y, false, ScrollBehavior::Auto);
    }

    /// `element.scrollTo(options)`; omitted axes retain their current offsets.
    pub fn element_scroll_to_with_options(&mut self, id: u32, options: ScrollToOptions) {
        self.element_scroll_to_impl(
            id,
            options.left.unwrap_or_else(|| self.element_scroll_left(id)),
            options.top.unwrap_or_else(|| self.element_scroll_top(id)),
            false,
            options.behavior,
        );
    }

    fn element_scroll_to_impl(
        &mut self,
        id: u32,
        x: f32,
        y: f32,
        relative: bool,
        behavior: ScrollBehavior,
    ) {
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
        self.scroll_box_to_impl(id, x, y, relative, behavior);
    }

    fn scroll_box_to_impl(&mut self, id: u32, x: f32, y: f32, relative: bool, behavior: ScrollBehavior) {
        let Some(node) = self.find_webcore(id) else { return; };
        if matches!(node.used_display(), crate::types::Display::None | crate::types::Display::Contents) {
            return;
        }
        let overflow = node.used_overflow();
        let scrollable = Overflow::allows_programmatic_scroll;
        if !scrollable(overflow.0) && !scrollable(overflow.1) {
            return;
        }
        let max_x = if scrollable(overflow.0) {
            (node.layout.scroll_width - node.scrollport_content_width()).max(0.0)
        } else { 0.0 };
        let max_y = if scrollable(overflow.1) {
            (node.layout.scroll_height - node.layout.content_rect.h).max(0.0)
        } else { 0.0 };
        let old_x = node.layout.scroll_left;
        let old_y = node.layout.scroll_top;
        let target_x = if x.is_finite() {
            x.clamp(0.0, max_x)
        } else {
            0.0
        };
        let target_y = if y.is_finite() {
            y.clamp(0.0, max_y)
        } else {
            0.0
        };
        let context = ScrollSnapContext {
            viewport_w: self.viewport_w,
            viewport_h: self.viewport_h,
            root_font_px: self.root_font_px(),
        };
        let (target_x, target_y) = self.find_webcore(id).map_or((target_x, target_y), |node| {
            let before_x = if relative { old_x } else { target_x };
            let before_y = if relative { old_y } else { target_y };
            (
                snapped_scroll_x(node, before_x, target_x, context).clamp(0.0, max_x),
                snapped_scroll_y(node, before_y, target_y, context).clamp(0.0, max_y),
            )
        });
        // CSSOM View aborts the previous scroll before testing the new target.
        // Otherwise an instant or same-position request can later jump back.
        crate::types::abort_smooth_scroll_for(&mut self.smooth_scrolls, id);
        let smooth = self
            .find_webcore(id)
            .is_some_and(|node| behavior.is_smooth(node.style.scroll_behavior));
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
            self.queue_scroll_event(id);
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
        let x =
            self.element_scroll_left(id) + options.left.filter(|v| v.is_finite()).unwrap_or(0.0);
        let y = self.element_scroll_top(id) + options.top.filter(|v| v.is_finite()).unwrap_or(0.0);
        self.element_scroll_to_impl(id, x, y, true, options.behavior);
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

    fn viewport_scroll_to_impl(
        &mut self,
        options: ScrollToOptions,
        viewport_w: f32,
        viewport_h: f32,
        relative: bool,
    ) -> bool {
        let doc_h = self.cached_scroll_height();
        let doc_w = self.cached_scroll_width();
        let old_x = self.scroll_x;
        let old_y = self.scroll_y;
        let x = options.left.unwrap_or(old_x);
        let y = options.top.unwrap_or(old_y);
        let x = if x.is_finite() { x } else { 0.0 };
        let y = if y.is_finite() { y } else { 0.0 };
        let target_x = x.max(0.0).min((doc_w - viewport_w).max(0.0));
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
            snapped_viewport_scroll_x(&self.root, before_x, target_x, doc_w, target_y, context);
        let target_y = snapped_viewport_scroll_y(&self.root, before_y, target_y, doc_h, target_x, context);
        crate::types::abort_smooth_scroll_for(&mut self.smooth_scrolls, 0);
        if target_x == old_x && target_y == old_y {
            return false;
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
        self.queue_scroll_event(0);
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
            return SmoothScrollUpdate::default();
        }
        let mut states = std::mem::take(&mut self.smooth_scrolls);
        let mut update = SmoothScrollUpdate::default();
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
                        (self.cached_scroll_width() - self.viewport_w).max(0.0),
                        (self.cached_scroll_height() - self.viewport_h).max(0.0), context, true)
                } else if let Some(node) = self.find_webcore(state.element_id) {
                    crate::types::user_scroll_snap_position(node, before, current, node.layout.padding_rect,
                        (node.layout.scroll_width - node.scrollport_content_width()).max(0.0),
                        (node.layout.scroll_height - node.layout.content_rect.h).max(0.0), context, true)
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
                let x = if overflow.0 == Overflow::Clip { 0.0 } else { x };
                let y = if overflow.1 == Overflow::Clip { 0.0 } else { y };
                let old_x = node.layout.scroll_left;
                let old_y = node.layout.scroll_top;
                node.layout.scroll_left = x;
                node.layout.scroll_top = y;
                if node.layout.scroll_left != old_x || node.layout.scroll_top != old_y {
                    update.element_changed = true;
                    self.note_scroll_action(state.element_id);
                    self.queue_scroll_event(state.element_id);
                }
                if overflow == (Overflow::Clip, Overflow::Clip) {
                    return false;
                }
            } else {
                return false;
            }
            t < 1.0
        });
        self.smooth_scrolls = states;
        if !self.smooth_scrolls.is_empty() {
            self.needs_animation_frame = true;
        }
        update
    }

    /// `document.elementFromPoint(x, y)` — viewport coordinates to topmost element.
    pub fn element_from_point(&self, x: f32, y: f32) -> Option<u32> {
        if !x.is_finite() || !y.is_finite() || x < 0.0 || y < 0.0 {
            return None;
        }
        self.pointer_hit((x + self.scroll_x, y + self.scroll_y), 0)
    }

    /// `window.matchMedia(query)`/`MediaQueryList.matches`.
    pub fn match_media(&self, query: &str) -> MediaQueryList {
        MediaQueryList {
            media: query.to_string(),
            matches: crate::css::media_query::evaluate_media_for_device_pixel_ratio(
                query,
                self.viewport_w,
                self.viewport_h,
                self.device_pixel_ratio,
            ),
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
        let doc = svg_root.svg_document.as_ref()?;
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
        let doc = svg_root.svg_document.as_ref()?;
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

    /// SVGAnimationElement.getSimpleDuration().
    pub fn svg_animation_simple_duration(&self, id: u32) -> Option<f32> {
        let animation_path = self
            .find_webcore(id)
            .filter(|node| is_svg_animation_dom_tag(&node.tag))
            .and_then(|node| node.svg_tree_path.clone())?;
        let svg_root = find_svg_owner_for_node(&self.root, id)?;
        let doc = svg_root.svg_document.as_ref()?;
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
        let now = std::time::Instant::now();
        let Some(svg_root) = find_svg_owner_for_node_mut(&mut self.root, id) else {
            return false;
        };
        let start = *svg_root.svg_animation_start_time.get_or_insert(now);
        let elapsed = now.duration_since(start).as_secs_f32();
        svg_root.svg_animation_controls.push((
            animation_path,
            kind.to_string(),
            elapsed + offset_s,
        ));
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

        let now = std::time::Instant::now();
        let Some(svg_root) = find_svg_owner_for_node_mut(&mut self.root, target_id) else {
            return false;
        };
        let Some(doc) = svg_root.svg_document.clone() else {
            return false;
        };
        let start = *svg_root.svg_animation_start_time.get_or_insert(now);
        let elapsed = now.duration_since(start).as_secs_f32();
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
        let now = std::time::Instant::now();
        let mut changed = false;
        for svg_root_id in svg_root_ids {
            let Some(svg_root) = self.find_webcore_mut(svg_root_id) else {
                continue;
            };
            let Some(doc) = svg_root.svg_document.clone() else {
                continue;
            };
            let start = *svg_root.svg_animation_start_time.get_or_insert(now);
            let elapsed = now.duration_since(start).as_secs_f32();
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
        let now = std::time::Instant::now();
        let mut queued = false;

        fn walk(node: &mut crate::types::WebCore, key: &str, now: std::time::Instant) -> bool {
            let mut queued = false;
            if let Some(doc) = node.svg_document.clone() {
                let start = *node.svg_animation_start_time.get_or_insert(now);
                let elapsed = now.duration_since(start).as_secs_f32();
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
        for pending in self.pending_nodes.values() {
            if let Some(found) = find_pending(std::slice::from_ref(pending), id) {
                return Some(found);
            }
        }
        self.get_box_by_id(id)
    }

    /// Find a mutable reference to an WebCore by node_id.
    ///
    /// Checks `pending_nodes` first, for the reason spelled out on
    /// `find_webcore` — a detached node is still a legal target for
    /// `setAttribute`, `setTextContent` and a style write.
    pub(crate) fn find_webcore_mut(&mut self, id: u32) -> Option<&mut WebCore> {
        if self.pending_nodes.contains_key(&id) {
            return self.pending_nodes.get_mut(&id);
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
        walk(&mut self.root, id)
    }

    /// Detach an WebCore from its parent in the tree, returning the detached box.
    fn detach_webcore(&mut self, id: u32) -> Option<WebCore> {
        fn walk(node: &mut WebCore, id: u32) -> Option<WebCore> {
            if let Some(idx) = node.children.iter().position(|c| c.node_id == id) {
                return Some(node.children.remove(idx));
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
    svg_root
        .svg_animation_start_time
        .map(|start| start.elapsed().as_secs_f32())
        .unwrap_or(0.0)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct InlineStyleDecl {
    name: String,
    value: String,
    important: bool,
}

fn parse_inline_style(style: &str) -> Vec<InlineStyleDecl> {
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
        .flat_map(|declaration| {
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
                } else { vec![declaration] }
            }
        })
        .fold(Vec::<InlineStyleDecl>::new(), |mut declarations, declaration| {
            if is_definition_property(&declaration.name)
                && definition_shorthand_longhands(&declaration.name).is_none() {
                if let Some(index) = declarations.iter().position(|existing| existing.name == declaration.name) {
                    if declaration.important || !declarations[index].important {
                        declarations.remove(index);
                        declarations.push(declaration);
                    }
                } else { declarations.push(declaration); }
            } else if let Some(longhand) = crate::css::break_property_longhand(&declaration.name)
                && let Some(index) = declarations.iter().position(|existing|
                    crate::css::break_property_longhand(&existing.name) == Some(longhand))
            {
                if declaration.important || !declarations[index].important {
                    // `all` is retained as a shorthand in the authored source;
                    // a later winning longhand must stay after that reset.
                    if declarations[index + 1..].iter().any(|decl| decl.name == "all") {
                        declarations.remove(index);
                        declarations.push(declaration);
                    } else {
                        declarations[index] = declaration;
                    }
                }
            } else {
                declarations.push(declaration);
            }
            declarations
        })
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

fn split_important_suffix(value: &str) -> (String, bool) {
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

fn serialize_inline_style(props: &[InlineStyleDecl]) -> String {
    props
        .iter()
        .map(|decl| {
            if decl.important {
                format!("{}: {} !important;", decl.name, decl.value)
            } else {
                format!("{}: {};", decl.name, decl.value)
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn inline_shorthand_longhands(prop: &str) -> Option<&'static [&'static str]> {
    if prop == "text-decoration" { return Some(crate::css::value_parse::TEXT_DECORATION_LONGHANDS); }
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
    const COLUMNS_LONGHANDS: &[&str] = &["column-width", "column-count"];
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

fn expand_inline_shorthand(prop: &str, value: &str) -> Option<Vec<InlineStyleDecl>> {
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
        "scroll-padding-block" | "scroll-padding-inline" | "scroll-margin-block" | "scroll-margin-inline" =>
            expand_scroll_spacing_pair(prop, &value)?.into_iter().map(|(name, value)| make(name, &value)).collect(),
        "place-content" | "place-items" | "place-self" => crate::css::box_alignment::inline_expansion(
            crate::css::properties::resolve(prop), &value)?
            .into_iter().map(|(name, value)| make(name, &value)).collect(),
        "grid" | "grid-template" => crate::dom::computed_style::expand_grid_shorthand(prop, &value)?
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
        "border" => {
            let toks = crate::css::syntax::split_component_tokens(&value);
            let (width, style, color) = parse_inline_border_components(&toks);
            let sides = ["top", "right", "bottom", "left"];
            let mut decls = Vec::with_capacity(12);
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
                serialize_inline_color(style.background_color),
            ),
            make(
                "background-image",
                super::computed_style::serialize_specified_background_image(&style),
            ),
            make(
                "background-position",
                format!(
                    "{} {}",
                    crate::html::serializer::serialize_length(&style.background_position_x),
                    crate::html::serializer::serialize_length(&style.background_position_y)
                ),
            ),
            make("background-size", serialize_inline_background_size(&style)),
            make(
                "background-repeat",
                serialize_inline_background_repeat(style.background_repeat),
            ),
            make(
                "background-attachment",
                serialize_inline_background_attachment(style.background_attachment),
            ),
            make(
                "background-origin",
                serialize_inline_background_clip(style.background_origin),
            ),
            make(
                "background-clip",
                serialize_inline_background_clip(style.background_clip),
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
            serialize_inline_list_style_position(style.list_style_position),
        ),
        make(
            "list-style-image",
            serialize_inline_list_style_image(&style.list_style_image),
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
        make("border-image-source", style.border_image_source.clone()),
        make("border-image-slice", style.border_image_slice.clone()),
        make("border-image-width", style.border_image_width.clone()),
        make("border-image-outset", style.border_image_outset.clone()),
        make("border-image-repeat", style.border_image_repeat.clone()),
    ]
}

fn expand_inline_outline_shorthand(value: &str, important: bool) -> Vec<InlineStyleDecl> {
    let mut style = crate::types::ComputedStyle::default();
    crate::css::apply_property(&mut style, "outline", value);
    vec![
        InlineStyleDecl {
            name: "outline-width".to_string(),
            value: crate::html::serializer::serialize_length(&style.outline_width),
            important,
        },
        InlineStyleDecl {
            name: "outline-style".to_string(),
            value: serialize_inline_border_style(style.outline_style).to_string(),
            important,
        },
        InlineStyleDecl {
            name: "outline-color".to_string(),
            value: if style.rare().current_color_props & crate::types::CURRENT_COLOR_OUTLINE != 0 {
                "currentcolor".into()
            } else { serialize_inline_color(style.outline_color) },
            important,
        },
    ]
}

fn expand_inline_columns_shorthand(value: &str, important: bool) -> Vec<InlineStyleDecl> {
    let mut style = crate::types::ComputedStyle::default();
    crate::css::apply_property(&mut style, "columns", value);
    vec![
        InlineStyleDecl {
            name: "column-width".to_string(),
            value: crate::html::serializer::serialize_length(&style.column_width),
            important,
        },
        InlineStyleDecl {
            name: "column-count".to_string(),
            value: style
                .column_count
                .map(|count| count.to_string())
                .unwrap_or_else(|| "auto".to_string()),
            important,
        },
    ]
}

fn expand_inline_column_rule_shorthand(value: &str, important: bool) -> Vec<InlineStyleDecl> {
    let mut style = crate::types::ComputedStyle::default();
    crate::css::apply_property(&mut style, "column-rule", value);
    vec![
        InlineStyleDecl {
            name: "column-rule-width".to_string(),
            value: crate::html::serializer::serialize_length(&style.column_rule_width),
            important,
        },
        InlineStyleDecl {
            name: "column-rule-style".to_string(),
            value: serialize_inline_border_style(style.column_rule_style).to_string(),
            important,
        },
        InlineStyleDecl {
            name: "column-rule-color".to_string(),
            value: serialize_inline_color(style.column_rule_color),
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
        .unwrap_or_else(|| crate::html::serializer::serialize_length(&parsed.line_height));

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
            super::computed_style::serialize_font_family_list(&style.font_family),
        ),
        make(
            "font-size",
            crate::html::serializer::serialize_length(&style.font_size),
        ),
        make("font-weight", weight),
        make(
            "font-style",
            match style.font_style {
                FontStyle::Normal => "normal",
                FontStyle::Italic => "italic",
                FontStyle::Oblique => "oblique",
            }
            .to_string(),
        ),
        make(
            "font-stretch",
            serialize_inline_font_stretch(style.font_stretch),
        ),
        make("line-height", line_height),
        make(
            "font-variant",
            super::computed_style::serialize_font_variant(&style),
        ),
        make(
            "font-variant-alternates",
            style.font_variant_alternates.clone(),
        ),
        make("font-variant-caps", style.font_variant_caps.clone()),
        make(
            "font-variant-east-asian",
            style.font_variant_east_asian.clone(),
        ),
        make("font-variant-emoji", style.font_variant_emoji.clone()),
        make(
            "font-variant-ligatures",
            style.font_variant_ligatures.clone(),
        ),
        make("font-variant-numeric", style.font_variant_numeric.clone()),
        make("font-kerning", style.font_kerning.as_str().to_owned()),
        make("font-variant-position", style.font_variant_position.clone()),
        make(
            "font-feature-settings",
            super::computed_style::serialize_font_feature_settings(&style.rare().font_feature_settings),
        ),
        make(
            "font-variation-settings",
            super::computed_style::serialize_font_variation_settings(&style.rare().font_variation_settings),
        ),
    ])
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

    match style.background_size {
        BackgroundSize::Auto => "auto".to_string(),
        BackgroundSize::Cover => "cover".to_string(),
        BackgroundSize::Contain => "contain".to_string(),
        BackgroundSize::Explicit => {
            let width = crate::html::serializer::serialize_length(&style.background_size_w);
            let height = crate::html::serializer::serialize_length(&style.background_size_h);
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
    if url.is_empty() {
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

fn parse_inline_border_components<'a>(tokens: &[&'a str]) -> (&'a str, &'a str, &'a str) {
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
fn inner_text_into(node: &WebCore, out: &mut String) {
    use crate::types::Display;
    if node.used_display() == Display::None {
        return;
    }
    if node.tag == "#text" {
        out.push_str(&node.text);
        return;
    }
    if node.tag == "#comment" {
        return;
    }
    // The whole difference from `textContent`: what the cascade hid is not
    // text the user can read, so it contributes nothing.
    let block = node.used_display() != Display::Inline;
    if block && !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    for child in &node.children {
        inner_text_into(child, out);
    }
    if block && !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
}

impl Document {
    // ─── DocumentFragment (DOM §4.2.1, §4.5) ───────────────────────────────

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
        if x.tag != y.tag || x.namespace != y.namespace {
            return false;
        }
        if self.is_element(a) {
            // DOM §4.5 compares attributes as a SET — "each attribute in A
            // has an attribute in B with the same namespace, local name and
            // value". `AttrMap` is an ordered list and its `==` is
            // order-sensitive, which is right for the list and wrong here, so
            // the set comparison is spelled out rather than borrowed.
            let same_attrs = x.attributes.len() == y.attributes.len()
                && x.attributes
                    .iter()
                    .all(|(k, v)| y.attributes.get(k) == Some(v));
            if !same_attrs || x.attribute_ns != y.attribute_ns {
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
        crate::html::serializer::serialize_box(node, &mut out);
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
        let mut out = String::new();
        if let Some(node) = self
            .find_webcore(id)
            .or_else(|| self.pending_nodes.get(&id))
        {
            inner_text_into(node, &mut out);
        }
        out.trim_matches('\n').to_string()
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
        let mut dom_event = crate::dom::events::DomEvent::new("click", id);
        self.dispatch_dom_event(&mut dom_event);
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
        if !ancestors.iter().any(|node| node.style.position == Position::Sticky) {
            return self.client_rect_transform_nodes(ancestors.iter().rev().copied(), |_| None).0;
        }
        let mut context = crate::renderer::display_list_builder::StickyGeometryContext::new(self);
        let offsets: Vec<_> = ancestors.iter().filter_map(|&node| {
            let offset = context.enter(node);
            (node.style.position == Position::Sticky).then_some((node, offset))
        }).collect();
        let mut offsets = offsets.iter().rev().peekable();
        self.client_rect_transform_nodes(ancestors.iter().rev().copied(), |node| {
            if offsets.peek().is_some_and(|(source, _)| std::ptr::eq(*source, node)) {
                offsets.next().map(|(_, offset)| *offset)
            } else { None }
        }).0
    }

    fn inline_client_fragment_border_rect(node: &WebCore, fragment: Rect, index: usize,
        published_edges: Option<(bool, bool)>) -> Rect {
        let (left, right) = if node.style.rare().box_decoration_break == crate::types::BoxDecorationBreak::Clone {
            (true, true)
        } else {
            published_edges.unwrap_or_else(|| node.layout.inline_fragment_edges(index,
                node.style.direction == crate::types::Direction::RTL))
        };
        node.layout.inline_fragment_border_rect_with_edges(fragment, left, right)
    }

    fn visit_client_rect_source_boxes<'a>(
        &'a self, node: &'a WebCore, ancestors: &mut Vec<&'a WebCore>, visit: &mut dyn FnMut(Rect),
    ) {
        use crate::types::{ClientRectSource, Display};
        if node.tag == "anonymous-block" || node.used_display() == Display::Contents {
            for child in node.effective_children() {
                if child.used_display() == Display::None || child.style.float != crate::types::Float::None
                    || matches!(child.style.position, Position::Absolute | Position::Fixed) { continue; }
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
                            // Recompute from this physical source through its
                            // ancestors. Never compose the owner's matrix twice.
                            self.visit_client_rect_source_boxes(child, ancestors, visit);
                            ancestors.truncate(length);
                        }
                    }
                }
                return;
            }
        }
        if node.used_display() == Display::Table {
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

    fn for_each_client_rect(&self, id: u32, mut visit: impl FnMut(Rect)) -> bool {
        let Some(node) = self.get_node(id).or_else(|| self.find_webcore(id)) else {
            return self.node_type(id) == 1;
        };
        let Some(transform) = self.client_rect_transform(id) else {
            return true;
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
        if node.used_display() == crate::types::Display::Table
            && !node.layout.box_fragments.is_empty()
        {
            for fragment in &node.layout.box_fragments {
                visit(crate::types::transformed_rect(*fragment, transform));
            }
            for caption in node.effective_children() {
                if caption.used_display() == crate::types::Display::TableCaption
                    && let Some(caption_transform) = self.client_rect_transform(caption.node_id)
                {
                    visit(crate::types::transformed_rect(caption.layout.border_rect, caption_transform));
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
                visit(crate::types::transformed_rect(rect, transform));
            }
        } else {
            visit(crate::types::transformed_rect(
                node.layout.border_rect,
                transform,
            ));
        }
        true
    }

    /// `element.scrollIntoView()` with block:start and inline:nearest,
    /// from the innermost scrolling box through the viewport.
    pub fn scroll_into_view(&mut self, id: u32) {
        if self.node_type(id) != 1 || !self.is_connected(id) {
            return;
        }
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
                        style.overflow_y,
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
                        style.overflow_x,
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
                    }
                    let (current_scroll_x, current_scroll_y) = self.find_webcore(current)
                        .map_or((0.0, 0.0), |node| (node.layout.scroll_left, node.layout.scroll_top));
                    // A new alignment supersedes an ongoing smooth scroll,
                    // even when the requested position is the current one.
                    self.smooth_scrolls
                        .retain(|scroll| scroll.element_id != current);
                    let (padding_top, padding_right, padding_left) = current_style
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
                            )
                        })
                        .unwrap_or((0.0, 0.0, 0.0));
                    let target_top = target.y - margin_top;
                    let mut next_scroll_y = current_scroll_y;
                    if scrollable_y {
                        next_scroll_y = target_top - view.y - padding_top;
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
        let left = target.x - margin_left;
        let right = target.x + target.w + margin_right;
        let visible_left = self.scroll_x + padding_left;
        let visible_right = self.scroll_x + self.viewport_w - padding_right;
        let x = self.scroll_x
            + Self::scroll_into_view_nearest_delta(left, right, visible_left, visible_right);
        self.smooth_scrolls.retain(|scroll| scroll.element_id != 0);
        self.viewport_scroll_to(
            x,
            target.y - margin_top - padding_top,
            self.viewport_w,
            self.viewport_h,
        );
    }

    fn scroll_into_view_parent(&self, id: u32) -> u32 {
        let parent = self.parent_node(id);
        if parent == 0 {
            self.shadow_root_host(id).unwrap_or(0)
        } else {
            // A ShadowRoot has no CSS box. Composed geometry continues at
            // its host, while the DOM parent remains the fragment itself.
            if crate::dom::arena::is_shadow_node_id(parent) {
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
        let font_px = style.font_size.resolve(16.0, 16.0, self.root_font_px());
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
        let mut current = self.parent_node(id);
        while current != 0 {
            let tag = self.tag_name(current).unwrap_or("").to_string();
            if tag == "body" || tag == "html" {
                return self.body();
            }
            if self.computed_style_property(current, "position") != "static" {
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
        self.raw_padding_rect_document(parent)
            .map(|r| (r.x, r.y))
            .unwrap_or((0.0, 0.0))
    }

    /// `element.offsetTop` — the border box's top edge, relative to
    /// [`offset_parent`](Self::offset_parent) rather than to the viewport.
    pub fn offset_top(&mut self, id: u32) -> f32 {
        let own = self
            .raw_border_rect_document(id)
            .map(|r| r.y)
            .unwrap_or(0.0);
        own - self.offset_origin(id).1
    }

    /// `element.offsetLeft` — see [`offset_top`](Self::offset_top).
    pub fn offset_left(&mut self, id: u32) -> f32 {
        let own = self
            .raw_border_rect_document(id)
            .map(|r| r.x)
            .unwrap_or(0.0);
        own - self.offset_origin(id).0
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
        if id == 0 || !self.arena.is_alive(NodeId(id)) {
            return;
        }
        let want = (!namespace.is_empty()).then_some(namespace);
        let doomed: Vec<String> = self
            .arena
            .get(NodeId(id))
            .attributes
            .keys()
            .filter(|name| {
                let local = match name.split_once(':') {
                    Some((_, local)) => local,
                    None => name.as_str(),
                };
                if local != local_name {
                    return false;
                }
                let have = self
                    .arena
                    .try_get(NodeId(id))
                    .and_then(|n| n.attribute_ns.get(*name));
                have.map(String::as_str) == want
            })
            .cloned()
            .collect();
        for name in doomed {
            self.remove_attribute(id, &name);
        }
    }
}
