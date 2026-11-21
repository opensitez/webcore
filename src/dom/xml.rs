//! XML in an HTML document — namespaces, CDATA sections and processing
//! instructions.

use crate::css::apply_property;
use crate::dom::arena::NodeId;
use crate::types::Document;
use crate::types::WebCore;

// ─── XML: namespaces, CDATA, processing instructions ────────────────────────
//
// Expanded names live in the shared metadata, including parsed foreign content.

impl Document {
    /// `document.createElementNS(namespace, qualifiedName)`.
    pub fn create_element_ns(&mut self, namespace: &str, qualified_name: &str) -> u32 {
        let arena_id = self.arena.create_element_ns(namespace, qualified_name);
        let mut b = WebCore::new(qualified_name);
        b.node_id = arena_id.0;
        b.namespaces = self.arena.get(arena_id).namespaces.clone();
        apply_property(
            std::sync::Arc::make_mut(&mut b.style),
            "display",
            crate::html::default_display(qualified_name),
        );
        self.pending_nodes.insert(arena_id.0, b);
        // An HTML or SVG `<style>` made this way is a style sheet once
        // inserted, as with `createElement` (CSS2 `first-letter-dynamic-001`).
        if matches!((namespace, qualified_name),
            ("http://www.w3.org/1999/xhtml", "style" | "link") | ("http://www.w3.org/2000/svg", "style"))
        {
            self.dynamic_style_slots.insert(arena_id.0, None);
        }
        self.next_node_id = self.next_node_id.max(arena_id.0 + 1);
        arena_id.0
    }

    /// `document.createCDATASection(data)`.
    ///
    /// `display:none` for the same reason a comment gets it: CDATA is
    /// character data in the tree, and the render box must not paint it as if
    /// it were an element's own text.
    pub fn create_cdata_section(&mut self, data: &str) -> u32 {
        let arena_id = self.arena.create_cdata(data);
        let mut b = WebCore::new("#cdata-section");
        b.node_id = arena_id.0;
        b.text = data.to_string();
        apply_property(std::sync::Arc::make_mut(&mut b.style), "display", "none");
        self.pending_nodes.insert(arena_id.0, b);
        self.next_node_id = self.next_node_id.max(arena_id.0 + 1);
        arena_id.0
    }

    /// `document.createProcessingInstruction(target, data)`.
    pub fn create_processing_instruction(&mut self, target: &str, data: &str) -> u32 {
        let arena_id = self.arena.create_processing_instruction(target, data);
        let mut b = WebCore::new(target);
        b.node_id = arena_id.0;
        b.namespaces = self.arena.get(arena_id).namespaces.clone();
        b.text = data.to_string();
        apply_property(std::sync::Arc::make_mut(&mut b.style), "display", "none");
        self.pending_nodes.insert(arena_id.0, b);
        self.next_node_id = self.next_node_id.max(arena_id.0 + 1);
        arena_id.0
    }

    /// `node.namespaceURI`, with `None` reserved for the null namespace.
    pub fn namespace_uri(&self, id: u32) -> Option<String> {
        if id == 0 { return None; }
        let id = match self.svg_use_event_handle(id) {
            Some(instance) => instance.corresponding?,
            None => id,
        };
        if let Some(node) = self.arena.try_get(NodeId(id)) {
            return node.namespaces.namespace_uri().map(str::to_owned);
        }
        self.find_webcore(id).and_then(|node| node.namespaces.namespace_uri().map(str::to_owned))
    }

    /// `node.prefix` — the part of the qualified name before the colon.
    pub fn prefix(&self, id: u32) -> Option<String> {
        if self.namespace_uri(id).is_none() { return None; }
        if let Some(node) = self.arena.try_get(NodeId(id)) {
            return node.tag.split_once(':').map(|(prefix, _)| prefix.to_owned());
        }
        self.find_webcore(id).and_then(|node| node.tag.split_once(':').map(|(prefix, _)| prefix.to_owned()))
    }

    /// `node.localName` — the qualified name without its prefix.
    pub fn local_name(&self, id: u32) -> String {
        if id == 0 {
            return String::new();
        }
        let id = match self.svg_use_event_handle(id) {
            Some(instance) => match instance.corresponding {
                Some(source) => source,
                None => return String::new(),
            },
            None => id,
        };
        // ⛔ A shadow node is not an arena node, so the guard answered `""` for
        // every element in a shadow tree. The render tree holds the tag.
        if !self.arena.is_alive(NodeId(id)) {
            let Some(node) = self.find_webcore(id) else {
                return String::new();
            };
            return node.namespaces.local_name(&node.tag).to_owned();
        }
        let node = self.arena.get(NodeId(id));
        node.namespaces.local_name(&node.tag).to_owned()
    }

    /// `element.setAttributeNS(namespace, qualifiedName, value)`.
    ///
    /// The value goes in under the QUALIFIED name, so `getAttribute` and
    /// serialization keep working unchanged; the namespace is recorded beside
    /// it so `getAttributeNS` can tell `xlink:href` from `href`.
    pub fn set_attribute_ns(
        &mut self,
        id: u32,
        namespace: &str,
        qualified_name: &str,
        value: &str,
    ) {
        self.set_attribute_value(id, qualified_name, value, Some(namespace));
    }

    /// `element.getAttributeNS(namespace, localName)`.
    ///
    /// A different question from `getAttribute`, not a spelling of it: the
    /// match is on (namespace, localName), so an attribute with the right
    /// local name but the wrong namespace does NOT answer.
    pub fn get_attribute_ns(&self, id: u32, namespace: &str, local_name: &str) -> Option<String> {
        if id == 0 { return None; }
        let want = (!namespace.is_empty()).then_some(namespace);
        if let Some(node) = self.arena.try_get(NodeId(id)) {
            return node.namespaces.attribute_value(&node.attributes, want, local_name).map(str::to_owned);
        }
        self.find_webcore(id).and_then(|node|
            node.namespaces.attribute_value(&node.attributes, want, local_name).map(str::to_owned))
    }
}

#[cfg(test)]
mod namespace_dom_tests {
    use super::*;
    use crate::types::{Namespace, NamespaceMetadata};
    use std::sync::Arc;

    #[test]
    fn explicit_null_namespace_is_not_html_and_keeps_case() {
        let mut doc = crate::parse_html("<div></div>");
        let html = doc.create_element("DiV");
        let null = doc.create_element_ns("", "DiV");
        let svg = doc.create_element_ns("http://www.w3.org/2000/svg", "s:linearGradient");
        assert_eq!(doc.namespace_uri(html).as_deref(), Namespace::Html.uri());
        assert_eq!(doc.namespace_uri(null), None);
        assert_eq!(doc.node_name(html), "DIV");
        assert_eq!(doc.node_name(null), "DiV");
        assert_eq!(doc.local_name(svg), "linearGradient");
        assert_eq!(doc.prefix(svg).as_deref(), Some("s"));
        doc.set_attribute(null, "MixedCase", "kept");
        assert_eq!(doc.get_attribute_ns(null, "", "MixedCase").as_deref(), Some("kept"));
        assert_eq!(doc.get_attribute(null, "mixedcase"), None);
    }

    #[test]
    fn ordinary_html_attributes_keep_shared_metadata() {
        let mut doc = crate::parse_html("<div id='host'></div>");
        let id = doc.get_element_by_id("host").unwrap();
        let shared = NamespaceMetadata::shared(Namespace::Html);
        doc.set_attribute(id, "TITLE", "value");
        doc.set_attribute_ns(id, "", "data-test", "value");
        doc.remove_attribute(id, "title");
        doc.remove_attribute_ns(id, "", "data-test");
        assert!(Arc::ptr_eq(&shared, &doc.arena.get(NodeId(id)).namespaces));
        assert!(Arc::ptr_eq(&shared, &doc.find_webcore(id).unwrap().namespaces));
    }

    #[test]
    fn expanded_attribute_identity_survives_qualified_name_collisions() {
        let mut doc = crate::parse_html("");
        let id = doc.create_element_ns("urn:element", "e:item");
        doc.set_attribute(id, "p:href", "plain");
        doc.set_attribute_ns(id, "urn:a", "p:href", "a");
        doc.set_attribute_ns(id, "urn:b", "p:href", "b");
        assert_eq!(doc.get_attribute_ns(id, "", "href"), None);
        assert_eq!(doc.get_attribute_ns(id, "", "p:href").as_deref(), Some("plain"));
        assert_eq!(doc.get_attribute_ns(id, "urn:a", "href").as_deref(), Some("a"));
        assert_eq!(doc.get_attribute_ns(id, "urn:b", "href").as_deref(), Some("b"));
        doc.set_attribute(id, "p:href", "plain-updated");
        doc.remove_attribute_ns(id, "urn:a", "href");
        assert_eq!(doc.get_attribute_ns(id, "urn:b", "href").as_deref(), Some("b"));
        doc.remove_attribute_ns(id, "", "p:href");
        assert_eq!(doc.get_attribute(id, "p:href").as_deref(), Some("b"));
        doc.remove_attribute_ns(id, "urn:b", "href");
        assert_eq!(doc.get_attribute(id, "p:href"), None);
    }

    #[test]
    fn qualified_updates_and_prefix_changes_update_expanded_values() {
        let mut doc = crate::parse_html("");
        let id = doc.create_element_ns("urn:element", "item");
        doc.set_attribute_ns(id, "urn:attrs", "old:Name", "first");
        doc.set_attribute(id, "old:Name", "second");
        assert_eq!(doc.get_attribute_ns(id, "urn:attrs", "Name").as_deref(), Some("second"));
        // DOM §4.9 "set an attribute value": the existing attribute takes
        // the value and keeps its prefix (Chrome 158 agrees).
        doc.set_attribute_ns(id, "urn:attrs", "new:Name", "third");
        assert_eq!(doc.get_attribute(id, "old:Name").as_deref(), Some("third"));
        assert_eq!(doc.get_attribute(id, "new:Name"), None);
        assert_eq!(doc.get_attribute_ns(id, "urn:attrs", "Name").as_deref(), Some("third"));
        doc.remove_attribute(id, "old:Name");
        assert_eq!(doc.get_attribute_ns(id, "urn:attrs", "Name"), None);
        // An `<image>` with `href` and `xlink:href`: `setAttributeNS(xlink,
        // 'href')` changes `xlink:href`, and removing `href` leaves it
        // (WPT svg/embedded `image-modify-href-2`).
        let image = doc.create_element_ns("http://www.w3.org/2000/svg", "image");
        let xlink = "http://www.w3.org/1999/xlink";
        doc.set_attribute(image, "href", "red");
        doc.set_attribute_ns(image, xlink, "xlink:href", "orange");
        doc.set_attribute_ns(image, xlink, "href", "green");
        assert_eq!(doc.get_attribute(image, "href").as_deref(), Some("red"));
        assert_eq!(doc.get_attribute(image, "xlink:href").as_deref(), Some("green"));
        doc.remove_attribute(image, "href");
        assert_eq!(doc.get_attribute(image, "href"), None);
        assert_eq!(doc.get_attribute_ns(image, xlink, "href").as_deref(), Some("green"));
    }

    #[test]
    fn clones_share_metadata_until_namespace_mutation() {
        let mut doc = crate::parse_html("<div id='host'></div>");
        let host = doc.get_element_by_id("host").unwrap();
        let id = doc.create_element_ns("urn:element", "p:Item");
        doc.set_attribute_ns(id, "urn:attrs", "a:Value", "original");
        doc.append_child(host, id);
        let cloned = doc.clone_node(id, true);
        assert!(doc.is_equal_node(id, cloned));
        assert!(Arc::ptr_eq(&doc.arena.get(NodeId(id)).namespaces,
            &doc.arena.get(NodeId(cloned)).namespaces));
        doc.set_attribute(cloned, "a:Value", "changed");
        assert_eq!(doc.get_attribute_ns(id, "urn:attrs", "Value").as_deref(), Some("original"));
        assert_eq!(doc.get_attribute_ns(cloned, "urn:attrs", "Value").as_deref(), Some("changed"));
        assert!(Arc::ptr_eq(&doc.arena.get(NodeId(cloned)).namespaces,
            &doc.find_webcore(cloned).unwrap().namespaces));
        assert!(!doc.is_equal_node(id, cloned));
    }

    #[test]
    fn parsed_foreign_content_keeps_uri_local_name_and_attribute_identity() {
        let doc = crate::parse_html("<svg id='svg' xmlns:q='urn:attrs'><linearGradient id='gradient' q:href='custom' xlink:href='link'/><foreignObject id='foreign'><div id='html'></div></foreignObject></svg><math id='math'><mrow id='row'><mi id='mi'>x</mi></mrow></math>");
        for name in ["svg", "gradient", "foreign"] {
            let id = doc.get_element_by_id(name).unwrap();
            assert_eq!(doc.namespace_uri(id).as_deref(), Namespace::Svg.uri());
            assert!(Arc::ptr_eq(&doc.arena.get(NodeId(id)).namespaces,
                &doc.find_webcore(id).unwrap().namespaces));
        }
        let gradient = doc.get_element_by_id("gradient").unwrap();
        assert_eq!(doc.local_name(gradient), "linearGradient");
        assert_eq!(doc.local_name(doc.get_element_by_id("foreign").unwrap()), "foreignObject");
        assert_eq!(doc.namespace_uri(doc.get_element_by_id("html").unwrap()).as_deref(), Namespace::Html.uri());
        assert_eq!(doc.get_attribute_ns(gradient, "urn:attrs", "href").as_deref(), Some("custom"));
        assert_eq!(doc.get_attribute_ns(gradient, Namespace::XLink.uri().unwrap(), "href").as_deref(), Some("link"));
        assert_eq!(doc.get_attribute_ns(gradient, "", "href"), None);
        for name in ["math", "row", "mi"] {
            assert_eq!(doc.namespace_uri(doc.get_element_by_id(name).unwrap()).as_deref(), Namespace::MathMl.uri());
        }
    }

    #[test]
    fn rebuilding_arena_preserves_shared_namespace_metadata() {
        let mut doc = crate::parse_html("<svg><rect id='rect' xml:lang='fr'/></svg>");
        let before = doc.get_element_by_id("rect").unwrap();
        let metadata = doc.find_webcore(before).unwrap().namespaces.clone();
        crate::html::rebuild_arena_from_tree(&mut doc.arena, &mut doc.root);
        let after = doc.get_element_by_id("rect").unwrap();
        assert!(Arc::ptr_eq(&metadata, &doc.arena.get(NodeId(after)).namespaces));
        assert_eq!(doc.get_attribute_ns(after, Namespace::Xml.uri().unwrap(), "lang").as_deref(), Some("fr"));
    }

    #[test]
    fn render_only_nodes_use_the_same_namespace_mutation_paths() {
        let mut doc = crate::parse_html("");
        let mut node = WebCore::new("p:Rect");
        let id = node.node_id;
        node.namespaces = NamespaceMetadata::for_qualified_name(Namespace::Svg, &node.tag);
        doc.root.children.push(node);
        assert!(!doc.arena.is_alive(NodeId(id)));
        assert_eq!(doc.namespace_uri(id).as_deref(), Namespace::Svg.uri());
        assert_eq!(doc.local_name(id), "Rect");
        doc.set_attribute_ns(id, "urn:attrs", "a:Name", "first");
        doc.set_attribute(id, "a:Name", "second");
        assert_eq!(doc.get_attribute_ns(id, "urn:attrs", "Name").as_deref(), Some("second"));
        doc.remove_attribute_ns(id, "urn:attrs", "Name");
        assert_eq!(doc.get_attribute_ns(id, "urn:attrs", "Name"), None);
    }
}
