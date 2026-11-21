//! `querySelector` / `querySelectorAll` and the selector-matching walk.
//!
//! The free helpers below the `impl` are this module's own — they were the
//! first of several such groups to accumulate in `api.rs`.

use crate::types::Document;
use crate::types::WebCore;

// ─── Query ──────────────────────────────────────────────────────────────────

impl Document {
    /// Find element by its HTML `id` attribute. Returns stable node_id.
    pub fn get_element_by_id(&self, id: &str) -> Option<u32> {
        fn walk(node: &WebCore, id: &str) -> Option<u32> {
            if node.attributes.get("id").map(|s| s.as_str()) == Some(id) {
                return Some(node.node_id);
            }
            for child in &node.children {
                if let Some(found) = walk(child, id) {
                    return Some(found);
                }
            }
            None
        }
        walk(&self.root, id)
    }

    /// Query for the first element matching a CSS selector.
    pub fn query_selector(&self, selector: &str) -> Option<u32> {
        self.run_query(&parse_comma_selectors(selector), true).first().copied()
    }

    /// Query for all elements matching a CSS selector.
    pub fn query_selector_all(&self, selector: &str) -> Vec<u32> {
        self.run_query(&parse_comma_selectors(selector), false)
    }

    /// A script query distinguishes a failed parse from an empty match list.
    pub(crate) fn query_selector_checked(
        &self,
        root: Option<u32>,
        selector: &str,
        first_only: bool,
    ) -> Option<Vec<u32>> {
        let selectors = parse_comma_selectors(selector);
        if selectors.is_empty() {
            return None;
        }
        Some(match root {
            Some(root) => self.query_selector_all_within_parsed(root, selector, &selectors),
            None => self.run_query(&selectors, first_only),
        })
    }

    /// Element-scoped query. Attached elements retain document-level selector
    /// matching (including ancestors outside the element); detached subtrees
    /// and `:scope` match with the element as their selector root.
    pub fn query_selector_all_within(&self, root: u32, selector: &str) -> Vec<u32> {
        self.query_selector_all_within_parsed(root, selector, &parse_comma_selectors(selector))
    }

    fn query_selector_all_within_parsed(
        &self,
        root: u32,
        selector: &str,
        selectors: &[crate::css::CssSelector],
    ) -> Vec<u32> {
        let Some(node) = self.find_webcore(root) else {
            return self.shadow_root_host(root)
                .map_or_else(Vec::new, |host| self.shadow_query_selector_all(host, selector));
        };
        if self.contains(self.root.node_id, root) && !selector.contains(":scope") {
            return self
                .run_query(selectors, false)
                .into_iter()
                .filter(|candidate| *candidate != root && self.contains(root, *candidate))
                .collect();
        }
        matching_ids_from_with_interaction(
            node,
            selectors,
            false,
            self.fragment_target_id(),
            &self.base_url,
            self.focused_box,
            self.keyboard_focus,
            self.hovered_box,
            self.active_box,
            &self.active_view_transition_selector_state(),
        )
        .into_iter()
        .filter(|candidate| *candidate != root)
        .collect()
    }

    /// `element.matches(selectors)` for an element inside a shadow tree, or
    /// `None` when `id` is not in one. The document query never enters
    /// shadow trees, so such an element matched nothing (`:dir()` on a
    /// shadow paragraph answered neither ltr nor rtl, WPT html
    /// `dir-shadow-*`). The element's ancestors run up through its host,
    /// marked as the shadow host: combinators stop there and the host is
    /// featureless (css-scoping-1 §3.1, selectors-4 §3.6.1), while
    /// `:dir()` and `:host-context()` still see the shadow-including
    /// ancestors (HTML "directionality": a shadow root's child takes its
    /// host's).
    pub(crate) fn matches_in_shadow_tree(&self, id: u32, selector: &str) -> Option<bool> {
        // `path` holds the element's shadow-including ancestors (anonymous
        // boxes skipped); `rows[i]` is the logical row path[i] sits in.
        struct Found<'a> { path: Vec<&'a WebCore>, rows: Vec<Vec<&'a WebCore>>, host: Option<usize> }
        fn row_of<'a>(children: &'a [WebCore], out: &mut Vec<&'a WebCore>) {
            for child in children {
                if child.node_id == 0 { row_of(&child.children, out); }
                else if child.is_element() { out.push(child); }
            }
        }
        // `parked`: the tree's hidden slot fallbacks (`slot_own_children`),
        // still the slot's DOM children.
        fn search<'a>(children: &'a [WebCore], parked: &'a [(u32, Vec<WebCore>)], id: u32,
            found: &mut Found<'a>) -> bool
        {
            let mut row = Vec::new();
            row_of(children, &mut row);
            for child in row.iter().copied() {
                if crate::types::is_projected_slot_subtree(child) { continue; }
                found.path.push(child);
                found.rows.push(row.clone());
                if child.node_id == id { return true; }
                let own = (child.tag == "slot").then(|| parked.iter()
                    .find(|(slot, _)| *slot == child.node_id)).flatten();
                if search(own.map_or(&child.children[..], |(_, own)| &own[..]), parked, id, found) {
                    return true;
                }
                if let Some(shadow) = child.shadow_root.as_deref() {
                    let outer = found.host.replace(found.path.len() - 1);
                    if search(&shadow.children, &shadow.slot_own_children, id, found) { return true; }
                    found.host = outer;
                }
                found.path.pop();
                found.rows.pop();
            }
            false
        }
        let mut found = Found { path: Vec::new(), rows: Vec::new(), host: None };
        if !search(std::slice::from_ref(&self.root), &[], id, &mut found) { return None; }
        let host = found.host?;
        let target = *found.path.last()?;
        let ancestors_nodes = &found.path[..found.path.len() - 1];
        let mut ancestors = Vec::with_capacity(ancestors_nodes.len());
        for (i, node) in ancestors_nodes.iter().copied().enumerate() {
            let row = &found.rows[i];
            let pos = child_positions(row);
            let at = row.iter().position(|n| std::ptr::eq(*n, node)).unwrap_or(0);
            let mut entry = build_ancestor_entry(node, pos.elem_index[at], pos.elem_count,
                pos.type_index[at], pos.type_count[at]);
            entry.shadow_host = i == host;
            entry.siblings = std::sync::Arc::new(row.iter().copied()
                .map(crate::css::SiblingInfo::from_node).collect());
            ancestors.push(entry);
        }
        let row = found.rows.last()?;
        let pos = child_positions(row);
        let at = row.iter().position(|n| std::ptr::eq(*n, target)).unwrap_or(0);
        let siblings: Vec<crate::css::SiblingInfo> = row.iter().copied()
            .map(crate::css::SiblingInfo::from_node).collect();
        let selectors = parse_comma_selectors(selector);
        let chain = |wanted: bool, target: u32|
            crate::css::build_hover_chain(&self.root, if wanted { target } else { 0 });
        let hover_chain = chain(selectors.iter().any(|s| s.has_hover), self.hovered_box);
        let focus_chain = chain(selectors.iter()
            .any(|s| crate::css::selector_has_state(s, "focus-within")), self.focused_box);
        let active_chain = chain(selectors.iter().any(|s| s.has_active), self.active_box);
        let target_id = self.fragment_target_id();
        let ctx = crate::css::MatchContext {
            focused_box: self.focused_box,
            keyboard_focus: self.keyboard_focus,
            type_child_index: pos.type_index[at],
            type_sibling_count: pos.type_count[at],
            html_box: Some(target),
            namespaces: Some(&target.namespaces),
            ancestor_nodes: ancestors_nodes,
            hover_chain: &hover_chain,
            focus_within_chain: &focus_chain,
            active_chain: &active_chain,
            element_id: target.node_id,
            scope_root_id: target.node_id,
            anonymous_scope_anchor: None,
            target_id,
            document_url: &self.base_url,
            prev_siblings: &siblings[..pos.elem_index[at]],
            siblings: &siblings,
            next_siblings: &siblings[pos.elem_index[at].saturating_add(1)..],
            next_sibling_nodes: &row[at + 1..],
        };
        Some(selectors.iter().any(|sel| crate::css::matching::matches_selector_with_view_transition(
            &sel.parts, &target.tag, &target.attributes, pos.elem_index[at], pos.elem_count,
            &ancestors, &ctx, crate::css::matching::SelectorTreeView::Raw,
            &self.active_view_transition_selector_state())))
    }

    pub fn query_selector_within(&self, root: u32, selector: &str) -> Option<u32> {
        self.query_selector_all_within(root, selector)
            .into_iter()
            .next()
    }

    /// Shared body of `querySelector` / `querySelectorAll`.
    ///
    /// The document element is both a CANDIDATE and an ANCESTOR, and the walk
    /// used to treat it as neither — it started at the root's children with an
    /// empty ancestor chain, so `querySelector("html")` found nothing and
    /// `querySelector("html body")` had no `html` to match against.
    fn run_query(&self, selectors: &[crate::css::CssSelector], first_only: bool) -> Vec<u32> {
        matching_ids_from_with_interaction(
            &self.root,
            selectors,
            first_only,
            self.fragment_target_id(),
            &self.base_url,
            self.focused_box,
            self.keyboard_focus,
            self.hovered_box,
            self.active_box,
            &self.active_view_transition_selector_state(),
        )
    }
}

#[cfg(test)]
mod scoped_query_tests {
    #[test]
    fn active_view_transition_queries_follow_the_overlapping_document_lifecycle() {
        let markup = "<!doctype html><div id='subject'></div>";
        let mut document = crate::html::parse_html(markup);
        let other = crate::html::parse_html(markup);
        let root = document.document_element().unwrap();
        let child = document.get_element_by_id("subject").unwrap();
        assert!(document.matches(root, ":not(:active-view-transition)"));
        assert_eq!(document.query_selector(":active-view-transition"), None);

        let (id, _) = document.start_view_transition(Vec::new());
        assert_eq!(document.query_selector(":active-view-transition"), Some(root));
        assert!(document.matches(root, ":active-view-transition"));
        assert!(!document.matches(root, ":not(:active-view-transition)"));
        assert!(!document.matches(child, ":active-view-transition"));
        assert_eq!(document.closest(child, ":active-view-transition"), Some(root));
        assert_eq!(document.closest(root, "html:not(:active-view-transition)"), None);
        assert_eq!(document.query_selector("html:active-view-transition #subject"), Some(child));
        assert_eq!(other.query_selector(":active-view-transition"), None);

        let (successor, skipped) = document.start_view_transition(Vec::new());
        assert_eq!(skipped, Some(crate::dom::view_transition::VtEnd::Skipped(id, "AbortError")));
        assert_ne!(id, successor);
        assert!(document.matches(root, ":active-view-transition"));
        document.skip_view_transition("AbortError");
        assert!(document.matches(root, ":not(:active-view-transition)"));
        assert_eq!(document.closest(child, ":active-view-transition"), None);
    }

    #[test]
    fn active_view_transition_type_queries_follow_live_case_sensitive_set() {
        let mut doc = crate::html::parse_html("<!doctype html><main id=subject></main>");
        let root = doc.document_element().unwrap();
        let child = doc.get_element_by_id("subject").unwrap();
        doc.start_view_transition(vec!["Foo".into(), "comma,type".into(), "NoNe".into(), "-UA-test".into()]);
        assert_eq!(doc.closest(child, ":active-view-transition-type(foo, Foo)"), Some(root));
        assert!(doc.matches(root, r":active-view-transition-type(comma\,type)"));
        assert!(!doc.matches(root, ":active-view-transition-type(foo)"));
        assert!(!doc.matches(root, ":active-view-transition-type(NoNe, -UA-test)"));
        assert!(!doc.matches(root, ":not(:active-view-transition-type(NoNe))"));
        assert_eq!(doc.query_selector("html, :active-view-transition-type(-UA-test)"), None);
        assert!(doc.matches(root, ":is(:active-view-transition-type(-UA-test), html)"));
        assert!(!doc.matches(child, ":active-view-transition-type(Foo)"));
        doc.view_transition.as_mut().unwrap().types = vec!["bar".into()];
        assert!(!doc.matches(root, ":active-view-transition-type(Foo)"));
        assert!(doc.matches(root, ":active-view-transition-type(bar)"));
        doc.clear_view_transition();
        assert!(doc.query_selector(":active-view-transition-type(bar)").is_none());
    }

    #[test]
    fn sibling_type_positions_use_uri_and_local_name() {
        use crate::types::{Namespace, NamespaceMetadata, WebCore};
        let mut nodes: Vec<_> = ["Rect", "rect", "s:Rect", "other:Rect", "rect", "Rect"]
            .into_iter().map(WebCore::new).collect();
        for index in [2, 3, 4] {
            nodes[index].namespaces = NamespaceMetadata::for_qualified_name(Namespace::Svg, &nodes[index].tag);
        }
        nodes[5].namespaces = NamespaceMetadata::shared(Namespace::None);
        let refs: Vec<_> = nodes.iter().collect();
        let positions = super::child_positions(&refs);
        assert_eq!(positions.type_index, [0, 1, 0, 1, 0, 0]);
        assert_eq!(positions.type_count, [2, 2, 2, 2, 1, 1]);
        let ancestor = super::build_ancestor_entry(&nodes[2], 0, 1, 0, 1);
        assert!(std::sync::Arc::ptr_eq(&nodes[2].namespaces, &ancestor.namespaces));
    }

    #[test]
    fn detached_element_queries_only_its_descendants() {
        let mut doc =
            crate::html::parse_html("<html><body><span id='outside'></span></body></html>");
        let root = doc.create_element("section");
        let child = doc.create_element("span");
        doc.append_child(root, child);
        assert_eq!(
            doc.query_selector_within(root, ":scope > span"),
            Some(child)
        );
        assert_eq!(doc.query_selector_all_within(root, "span"), vec![child]);
        assert!(doc.query_selector_all_within(root, "section").is_empty());
    }
}

/// Ids of the elements in `root`'s tree (including `root`) that match
/// `selector`, in document order.
///
/// This is THE selector query for the DOM surface. `dom::query_selector` and
/// friends used to run a ten-line matcher that understood `#id`, `.class`,
/// `tag` and `*` and nothing else, silently answering "no match" for every
/// combinator, pseudo-class and attribute selector — so
/// `element.matches("div p")` was false on a `<p>` inside a `<div>`, and the
/// headless browser's `find` reported an empty result for `table tbody`.
/// One question, one answer.
pub fn matching_ids_from(root: &WebCore, selector: &str, first_only: bool) -> Vec<u32> {
    matching_ids_from_with_state(root, selector, first_only, 0, "")
}

pub fn matching_ids_from_with_state(
    root: &WebCore,
    selector: &str,
    first_only: bool,
    target_id: u32,
    document_url: &str,
) -> Vec<u32> {
    matching_ids_from_with_interaction(
        root,
        &parse_comma_selectors(selector),
        first_only,
        target_id,
        document_url,
        0,
        false,
        0,
        0,
        &crate::css::view_transition::INACTIVE_SELECTOR_STATE,
    )
}

/// The raw query path used after DOM-link traversal, with the document's
/// View Transition selector state.
pub(crate) fn matching_ids_from_with_view_transition(
    root: &WebCore,
    selector: &str,
    view_transition_state: &crate::css::view_transition::ViewTransitionSelectorState,
) -> Vec<u32> {
    matching_ids_from_with_interaction(root, &parse_comma_selectors(selector), false,
        0, "", 0, false, 0, 0, view_transition_state)
}

fn matching_ids_from_with_interaction(
    root: &WebCore,
    selectors: &[crate::css::CssSelector],
    first_only: bool,
    target_id: u32,
    document_url: &str,
    focused_box: u32,
    keyboard_focus: bool,
    hovered_box: u32,
    active_box: u32,
    view_transition_state: &crate::css::view_transition::ViewTransitionSelectorState,
) -> Vec<u32> {
    {
        let hover_chain = crate::css::build_hover_chain(
            root,
            if selectors.iter().any(|selector| selector.has_hover) {
                hovered_box
            } else {
                0
            },
        );
        let focus_chain = crate::css::build_hover_chain(
            root,
            if selectors
                .iter()
                .any(|selector| crate::css::selector_has_state(selector, "focus-within"))
            {
                focused_box
            } else {
                0
            },
        );
        let active_chain = crate::css::build_hover_chain(
            root,
            if selectors.iter().any(|selector| selector.has_active) {
                active_box
            } else {
                0
            },
        );
        let mut results = Vec::new();
        let ctx = crate::css::MatchContext {
            focused_box,
            keyboard_focus,
            type_child_index: 0,
            type_sibling_count: 1,
            html_box: Some(root),
            namespaces: Some(&root.namespaces),
            ancestor_nodes: &[],
            hover_chain: &hover_chain,
            focus_within_chain: &focus_chain,
            active_chain: &active_chain,
            element_id: root.node_id,
            scope_root_id: root.node_id,
            anonymous_scope_anchor: None,
            target_id,
            document_url,
            prev_siblings: &[],
            siblings: &[],
            next_siblings: &[],
            next_sibling_nodes: &[],
        };
        if root.is_element() && root.node_id != 0 {
            for sel in selectors {
                if crate::css::matching::matches_selector_with_view_transition(
                    &sel.parts,
                    &root.tag,
                    &root.attributes,
                    0,
                    1,
                    &[],
                    &ctx,
                    crate::css::matching::SelectorTreeView::Raw,
                    view_transition_state,
                ) {
                    results.push(root.node_id);
                    if first_only {
                        return results;
                    }
                    break;
                }
            }
        }
        let root_chain = [build_ancestor_entry(root, 0, 1, 0, 1)];
        query_walk(
            root,
            &root_chain,
            &[root],
            selectors,
            &ctx,
            root.node_id,
            target_id,
            document_url,
            view_transition_state,
            first_only,
            &mut results,
        );
        results
    }
}

/// Parse the complete selector list before a DOM scope match (DOM §1.3).
fn parse_comma_selectors(selector: &str) -> Vec<crate::css::CssSelector> {
    let selectors: Vec<_> = crate::css::value_parse::split_top_level_commas(selector)
        .into_iter()
        .map(|s| crate::css::parse_selector(s.trim()))
        .collect();
    if selectors.iter().any(|selector| !selector.valid) {
        return Vec::new();
    }
    selectors
}

/// Per-child positional facts a selector can ask about.
///
/// The cascade computes all four for every element it styles; the query walk
/// used to hardcode `type_child_index: 0, type_sibling_count: 1` and pass an
/// empty `prev_siblings`, which silently broke `:nth-of-type`, `:first-of-type`
/// and BOTH sibling combinators — `querySelectorAll("p + p")` answered 0 on a
/// document with two adjacent paragraphs.
struct ChildPositions {
    /// Index among ELEMENT siblings (what `:nth-child` counts).
    elem_index: Vec<usize>,
    elem_count: usize,
    type_index: Vec<usize>,
    type_count: Vec<usize>,
}

fn child_positions(children: &[&WebCore]) -> ChildPositions {
    let (type_index, type_count) = crate::css::matching::expanded_name_positions(
        children.iter().copied()).into_iter().unzip();
    let mut pos = 0usize;
    let elem_index: Vec<usize> = children
        .iter()
        .map(|c| {
            if c.is_element() {
                let p = pos;
                pos += 1;
                p
            } else {
                0
            }
        })
        .collect();
    ChildPositions {
        elem_index,
        elem_count: pos,
        type_index,
        type_count,
    }
}

pub(crate) fn logical_element_children<'a>(node: &'a WebCore, children: &mut Vec<&'a WebCore>) {
    let _ = visit_logical_element_children(node, &mut |child| {
        children.push(child);
        std::ops::ControlFlow::<()>::Continue(())
    });
}

/// Visit DOM children through anonymous formatting boxes without building a row.
pub(crate) fn visit_logical_element_children<'a, B>(
    node: &'a WebCore,
    visitor: &mut impl FnMut(&'a WebCore) -> std::ops::ControlFlow<B>,
) -> std::ops::ControlFlow<B> {
    for child in &node.children {
        if child.is_element() && child.node_id != 0 {
            visitor(child)?;
        } else if child.node_id == 0 {
            // Anonymous formatting boxes preserve their DOM parent's children.
            visit_logical_element_children(child, visitor)?;
        }
    }
    std::ops::ControlFlow::Continue(())
}

/// Build ancestor info for the current node.
fn build_ancestor_entry(
    node: &WebCore,
    child_index: usize,
    sibling_count: usize,
    type_child_index: usize,
    type_sibling_count: usize,
) -> crate::css::AncestorInfo {
    crate::css::AncestorInfo { shadow_host: false, focus_host: false,
        tag: node.tag.clone(),
        namespaces: node.namespaces.clone(),
        attributes: node.attributes.clone().into(),
        auto_direction: crate::css::matching::auto_direction(node),
        child_index,
        sibling_count,
        type_child_index,
        type_sibling_count,
        node_id: node.node_id,
        siblings: Default::default(),
        prev_siblings: Vec::new().into(),
    }
}

/// Walk `node`'s subtree testing every ELEMENT against `selectors`.
///
/// `parent_ancestors` must already contain `node` itself — `run_query` seeds it
/// with the document element so `html body` has an `html` to match against.
///
/// Document order, depth-first — `first_only` stops at the first hit, which is
/// what `querySelector` returns.
fn query_walk(
    node: &WebCore,
    parent_ancestors: &[crate::css::AncestorInfo],
    parent_nodes: &[&WebCore],
    selectors: &[crate::css::CssSelector],
    interaction: &crate::css::MatchContext<'_>,
    scope_root_id: u32,
    target_id: u32,
    document_url: &str,
    view_transition_state: &crate::css::view_transition::ViewTransitionSelectorState,
    first_only: bool,
    results: &mut Vec<u32>,
) -> bool {
    let mut child_refs = Vec::new();
    logical_element_children(node, &mut child_refs);
    let pos = child_positions(&child_refs);
    let sibling_records = std::sync::Arc::new(child_refs
        .iter().copied()
        .map(crate::css::SiblingInfo::from_node)
        .collect::<Vec<crate::css::SiblingInfo>>());

    for (i, child) in child_refs.iter().copied().enumerate() {

        let ctx = crate::css::MatchContext {
            focused_box: interaction.focused_box,
            keyboard_focus: interaction.keyboard_focus,
            type_child_index: pos.type_index[i],
            type_sibling_count: pos.type_count[i],
            html_box: Some(child),
            namespaces: Some(&child.namespaces),
            ancestor_nodes: parent_nodes,
            hover_chain: interaction.hover_chain,
            focus_within_chain: interaction.focus_within_chain,
            active_chain: interaction.active_chain,
            element_id: child.node_id,
            scope_root_id,
            anonymous_scope_anchor: interaction.anonymous_scope_anchor,
            target_id,
            document_url,
            prev_siblings: &sibling_records[..pos.elem_index[i]],
            siblings: &sibling_records,
            next_siblings: &sibling_records[pos.elem_index[i].saturating_add(1)..],
            next_sibling_nodes: &child_refs[i + 1..],
        };

        for sel in selectors {
            if crate::css::matching::matches_selector_with_view_transition(
                &sel.parts,
                &child.tag,
                &child.attributes,
                pos.elem_index[i],
                pos.elem_count,
                parent_ancestors,
                &ctx,
                crate::css::matching::SelectorTreeView::Raw,
                view_transition_state,
            ) {
                results.push(child.node_id);
                if first_only {
                    return true;
                }
                break; // one hit per element, however many alternatives matched
            }
        }

        let mut child_ancestors = parent_ancestors.to_vec();
        let mut child_nodes = parent_nodes.to_vec();
        child_nodes.push(child);
        child_ancestors.push(build_ancestor_entry(
            child,
            pos.elem_index[i],
            pos.elem_count,
            pos.type_index[i],
            pos.type_count[i],
        ));
        child_ancestors.last_mut().unwrap().siblings = sibling_records.clone();
        if query_walk(
            child,
            &child_ancestors,
            &child_nodes,
            selectors,
            interaction,
            scope_root_id,
            target_id,
            document_url,
            view_transition_state,
            first_only,
            results,
        ) {
            return true;
        }

    }
    false
}
