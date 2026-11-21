//! `<template>` contents (HTML §4.12.3).
//!
//! A template's children are not its children: the tree builders insert them
//! into the template's CONTENT, a `DocumentFragment` with no parent (parsing
//! §13.2.6.1, "appropriate place for inserting a node"). Nothing that walks
//! the document — selectors, the cascade, counters, `:has()`, `textContent`,
//! the accessibility tree — reaches it, because it is not in the tree.
//!
//! Storage: the arena maps template → fragment (`DomArena::template_contents`)
//! and the fragment's box lives in `Document::template_contents`, NOT in
//! `pending_nodes`: the content belongs to the template's inert contents
//! owner document, so its images never load and nothing that treats detached
//! nodes as live sees it. `find_webcore`/`find_webcore_mut` reach it by the
//! node's arena root, so every DOM API (`childNodes`, `appendChild`,
//! `querySelector`, `cloneNode`) works on content nodes unchanged.

use crate::dom::arena::{NodeId, NodeType};
use crate::types::{Document, Namespace, WebCore};

/// Whether `node` is an HTML `<template>` element (an SVG or MathML element
/// of that name is an ordinary element).
pub(crate) fn is_html_template(node: &WebCore) -> bool {
    node.tag == "template" && node.namespaces.namespace() == &Namespace::Html
}

/// A template's parsed content lifted out of one document so it can be
/// installed in another: the fragment's children, and the contents of the
/// templates among them in tree order. Fragment parsing (`innerHTML`,
/// `shadowRoot.innerHTML`) parses into a scratch document and moves the
/// result over; the contents must travel with the templates.
pub struct TemplateContent {
    children: Vec<WebCore>,
    nested: Vec<TemplateContent>,
}

/// The HTML template elements in `nodes`, in tree order (shadow trees
/// included, as `rebuild_arena_recursive` wires them). Iterative, so a deep
/// subtree costs no stack.
pub(crate) fn templates_in_tree_order(nodes: &[WebCore]) -> Vec<u32> {
    let mut out = Vec::new();
    let mut stack: Vec<&WebCore> = nodes.iter().rev().collect();
    while let Some(node) = stack.pop() {
        if is_html_template(node) {
            out.push(node.node_id);
        }
        if let Some(sr) = node.shadow_root.as_deref() {
            stack.extend(sr.children.iter().rev());
        }
        stack.extend(node.children.iter().rev());
    }
    out
}

impl Document {
    /// `template.content` — the template's content fragment, created empty
    /// on first use. 0 when `id` is not an HTML template element.
    pub fn template_content(&mut self, id: u32) -> u32 {
        let template = NodeId(id);
        if let Some(fragment) = self.arena.template_content_of(template) {
            return fragment.0;
        }
        let is_template = self.arena.try_get(template).is_some_and(|node| {
            node.node_type == NodeType::Element
                && node.tag == "template"
                && node.namespaces.namespace() == &Namespace::Html
        });
        if !is_template {
            return 0;
        }
        let fragment = self.create_document_fragment();
        if let Some(fragment_box) = self.pending_nodes.remove(&fragment) {
            self.template_contents.insert(fragment, fragment_box);
        }
        self.arena.set_template_content(template, NodeId(fragment));
        fragment
    }

    /// The template's content fragment box, if it has one.
    pub(crate) fn template_content_box(&self, id: u32) -> Option<&WebCore> {
        let fragment = self.arena.template_content_of(NodeId(id))?;
        self.template_contents.get(&fragment.0)
    }

    /// The template content fragment whose tree holds `id` (the fragment
    /// itself included): the top of `id`'s arena parent chain.
    pub(crate) fn template_content_root(&self, id: u32) -> Option<u32> {
        if self.template_contents.is_empty() {
            return None;
        }
        let top = self.arena_root_of(id);
        self.template_contents.contains_key(&top).then_some(top)
    }

    /// `id`'s box when it is in a template's content.
    pub(crate) fn find_in_template_content(&self, id: u32) -> Option<&WebCore> {
        fn find(node: &WebCore, id: u32) -> Option<&WebCore> {
            if node.node_id == id {
                return Some(node);
            }
            node.children.iter().find_map(|child| find(child, id))
        }
        let root = self.template_content_root(id)?;
        find(self.template_contents.get(&root)?, id)
    }

    /// [`Self::find_in_template_content`], mutably.
    pub(crate) fn find_in_template_content_mut(&mut self, id: u32) -> Option<&mut WebCore> {
        fn find(node: &mut WebCore, id: u32) -> Option<&mut WebCore> {
            if node.node_id == id {
                return Some(node);
            }
            node.children.iter_mut().find_map(|child| find(child, id))
        }
        let root = self.template_content_root(id)?;
        find(self.template_contents.get_mut(&root)?, id)
    }

    /// Take `id` out of the template content holding it, for a move.
    pub(crate) fn detach_from_template_content(&mut self, id: u32) -> Option<WebCore> {
        let parent = self.arena.try_get(NodeId(id))?.parent.0;
        let parent_box = self.find_in_template_content_mut(parent)?;
        let at = parent_box.children.iter().position(|child| child.node_id == id)?;
        Some(parent_box.children.remove(at))
    }

    /// Install `children` (boxes with no arena nodes in this document yet) as
    /// `template`'s content: give them arena nodes under the fragment, then
    /// the nested templates' own contents.
    fn install_template_content(&mut self, template: u32, content: TemplateContent) {
        let fragment = self.template_content(template);
        if fragment == 0 {
            return;
        }
        let TemplateContent { mut children, nested } = content;
        for child in &mut children {
            crate::html::rebuild_arena_recursive_pub(&mut self.arena, child, NodeId(fragment));
        }
        let templates = templates_in_tree_order(&children);
        self.import_template_contents(templates, nested);
        let next = children.iter().map(|c| c.node_id).max().unwrap_or(0);
        self.next_node_id = self.next_node_id.max(next + 1);
        if let Some(fragment_box) = self.template_contents.get_mut(&fragment) {
            fragment_box.children = children;
        }
    }

    /// Take the contents of the templates in `nodes` out of this (scratch)
    /// document, in tree order, for [`Self::import_template_contents`].
    pub(crate) fn export_template_contents(&mut self, nodes: &[WebCore]) -> Vec<TemplateContent> {
        templates_in_tree_order(nodes)
            .into_iter()
            .map(|template| {
                let children = self
                    .arena
                    .template_content_of(NodeId(template))
                    .and_then(|fragment| self.template_contents.remove(&fragment.0))
                    .map(|fragment| fragment.children)
                    .unwrap_or_default();
                let nested = self.export_template_contents(&children);
                TemplateContent { children, nested }
            })
            .collect()
    }

    /// Give `templates` — [`templates_in_tree_order`] of the exported
    /// subtree after it was wired into this document's arena — the exported
    /// contents.
    pub(crate) fn import_template_contents(&mut self, templates: Vec<u32>, contents: Vec<TemplateContent>) {
        if contents.is_empty() {
            return;
        }
        debug_assert_eq!(templates.len(), contents.len());
        for (template, content) in templates.into_iter().zip(contents) {
            self.install_template_content(template, content);
        }
    }

    /// Where a tree builder that inserts one node at a time (the streaming
    /// loader) puts `template`'s children, once the template is in `parent`
    /// with its attributes: its content fragment, or `None` when it is not an
    /// HTML template or is `parent`'s declarative shadow root, whose children
    /// stay on it until `finalize_streamed_tree` attaches the shadow root.
    pub(crate) fn parser_template_content(&mut self, parent: u32, template: u32) -> Option<u32> {
        let node = self.find_webcore(template)?;
        if !is_html_template(node) {
            return None;
        }
        let declarative = self.find_webcore(parent).is_some_and(|parent| {
            let before = parent.children.iter().position(|c| c.node_id == template)
                .unwrap_or(parent.children.len());
            crate::html::post_process::declarative_shadow_template(
                node, &parent.tag, parent.namespaces.namespace(), &parent.children[..before])
        });
        if declarative {
            return None;
        }
        Some(self.template_content(template))
    }

    /// HTML §4.12.3 "cloning steps": a deep clone of a template copies its
    /// content into the copy's content.
    pub(crate) fn clone_template_content(&mut self, source: u32, copy: u32) {
        let Some(content) = self.template_content_box(source).cloned() else {
            return;
        };
        let fragment = self.template_content(copy);
        if fragment == 0 {
            return;
        }
        for child in &content.children {
            let child_id = self.clone_node(child.node_id, true);
            self.append_child(fragment, child_id);
        }
    }
}
