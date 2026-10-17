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
        self.run_query(selector, true).first().copied()
    }

    /// Query for all elements matching a CSS selector.
    pub fn query_selector_all(&self, selector: &str) -> Vec<u32> {
        self.run_query(selector, false)
    }

    /// Element-scoped query. Attached elements retain document-level selector
    /// matching (including ancestors outside the element); detached subtrees
    /// and `:scope` match with the element as their selector root.
    pub fn query_selector_all_within(&self, root: u32, selector: &str) -> Vec<u32> {
        let Some(node) = self.find_webcore(root) else {
            return Vec::new();
        };
        if self.contains(self.root.node_id, root) && !selector.contains(":scope") {
            return self
                .query_selector_all(selector)
                .into_iter()
                .filter(|candidate| *candidate != root && self.contains(root, *candidate))
                .collect();
        }
        matching_ids_from_with_interaction(
            node,
            selector,
            false,
            self.fragment_target_id(),
            &self.base_url,
            self.focused_box,
            self.keyboard_focus,
            self.hovered_box,
            self.active_box,
        )
        .into_iter()
        .filter(|candidate| *candidate != root)
        .collect()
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
    fn run_query(&self, selector: &str, first_only: bool) -> Vec<u32> {
        matching_ids_from_with_interaction(
            &self.root,
            selector,
            first_only,
            self.fragment_target_id(),
            &self.base_url,
            self.focused_box,
            self.keyboard_focus,
            self.hovered_box,
            self.active_box,
        )
    }
}

#[cfg(test)]
mod scoped_query_tests {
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
        selector,
        first_only,
        target_id,
        document_url,
        0,
        false,
        0,
        0,
    )
}

fn matching_ids_from_with_interaction(
    root: &WebCore,
    selector: &str,
    first_only: bool,
    target_id: u32,
    document_url: &str,
    focused_box: u32,
    keyboard_focus: bool,
    hovered_box: u32,
    active_box: u32,
) -> Vec<u32> {
    {
        let selectors = parse_comma_selectors(selector);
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
            for sel in &selectors {
                if crate::css::matches_selector_with_ancestors(
                    &sel.parts,
                    &root.tag,
                    &root.attributes,
                    0,
                    1,
                    &[],
                    &ctx,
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
            &selectors,
            &ctx,
            root.node_id,
            target_id,
            document_url,
            first_only,
            &mut results,
        );
        results
    }
}

/// Split comma-separated selectors and parse each one.
fn parse_comma_selectors(selector: &str) -> Vec<crate::css::CssSelector> {
    crate::css::value_parse::split_top_level_commas(selector)
        .into_iter()
        .map(|s| crate::css::parse_selector(s.trim()))
        .collect()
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
    let mut running: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    let tags: Vec<&str> = children
        .iter()
        .map(|c| c.tag.as_str())
        .collect();
    let type_index: Vec<usize> = tags
        .iter()
        .map(|t| {
            let slot = running.entry(*t).or_insert(0);
            let i = *slot;
            *slot += 1;
            i
        })
        .collect();
    let type_count: Vec<usize> = tags.iter().map(|t| *running.get(t).unwrap_or(&0)).collect();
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
    crate::css::AncestorInfo {
        tag: node.tag.clone(),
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
            if crate::css::matches_selector_with_ancestors(
                &sel.parts,
                &child.tag,
                &child.attributes,
                pos.elem_index[i],
                pos.elem_count,
                parent_ancestors,
                &ctx,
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
            first_only,
            results,
        ) {
            return true;
        }

    }
    false
}
