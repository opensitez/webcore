//! Blink's HTML parser DOM depth cap (Chrome interop, beyond the HTML spec).
//!
//! Blink's `HTMLConstructionSite::AttachLater` does:
//!
//! ```text
//! // Add as a sibling of the parent if we have reached the maximum depth allowed.
//! if (open_elements_.StackDepth() > kMaximumHTMLParserDOMTreeDepth &&
//!     task.parent->parentNode())
//!   task.parent = task.parent->parentNode();
//! ```
//!
//! with `kMaximumHTMLParserDOMTreeDepth = 512`. So once 512 elements are open
//! (`<html>` is depth 1), every element or comment the parser inserts goes into
//! the current node's parent, which by then is always the depth-512 element:
//! `<div>` x 1000 gives 511 nested divs (under html, body) and then 489
//! SIBLINGS inside the 512th element, each still rendered. Text is not
//! reparented (it is not inserted through `AttachLater`), so it stays in the
//! element it was written in, and text on either side of a reparented child
//! becomes one text node. The stack of open elements is untouched, so end tags
//! close what they always closed. Script DOM APIs are not capped.
//!
//! Checked against Chrome: 700 nested `<div id=dN>tN … uN</div>` give
//! max depth 513, `d511`..`d700` children of `d510` in order, each holding the
//! single text `"tNuN"`, and a comment written inside `d700` lands in `d510`.
//!
//! The streaming parser applies the same rule as it inserts
//! (`StreamingParser::attach_index`). The whole-document parser builds the
//! tree first and calls [`cap_parser_tree_depth`] on it, which produces the
//! same tree for parser-built nesting: a node's parser parent is the node
//! that was current when it was inserted.

use crate::types::WebCore;

/// Blink's `kMaximumHTMLParserDOMTreeDepth`.
pub(crate) const MAX_PARSER_DOM_DEPTH: usize = 512;

/// Reparent everything the parser would have inserted deeper than
/// [`MAX_PARSER_DOM_DEPTH`] into the depth-512 element, in document order.
/// `root_depth` is the depth of `root` (1 for `<html>`). `freed` receives the
/// node id of each text node merged into the text before it.
///
/// Recurses only down to depth 512; below that it is iterative, so a parsed
/// tree of any depth is safe to cap (and, once capped, to drop).
pub(crate) fn cap_parser_tree_depth(root: &mut WebCore, root_depth: usize, freed: &mut dyn FnMut(u32)) {
    if root_depth >= MAX_PARSER_DOM_DEPTH {
        if root.children.iter().any(has_non_text_children) {
            let children = std::mem::take(&mut root.children);
            for child in children {
                hoist(child, &mut root.children, freed);
            }
        }
        return;
    }
    for child in &mut root.children {
        if !child.children.is_empty() {
            cap_parser_tree_depth(child, root_depth + 1, freed);
        }
    }
}

fn has_non_text_children(node: &WebCore) -> bool {
    node.children.iter().any(|child| !child.is_text_node())
}

/// Push `node` to `out`, then every non-text node below it in pre-order,
/// leaving each node only its text (adjacent text merged).
fn hoist(node: WebCore, out: &mut Vec<WebCore>, freed: &mut dyn FnMut(u32)) {
    let mut pending: Vec<std::vec::IntoIter<WebCore>> = Vec::new();
    let mut next = Some(node);
    loop {
        if let Some(mut node) = next.take() {
            let moved = keep_text(&mut node, freed);
            out.push(node);
            if !moved.is_empty() {
                pending.push(moved.into_iter());
            }
        }
        match pending.last_mut() {
            Some(rest) => match rest.next() {
                Some(child) => next = Some(child),
                None => { pending.pop(); }
            },
            None => return,
        }
    }
}

/// Take `node`'s non-text children out, merging the text left behind.
fn keep_text(node: &mut WebCore, freed: &mut dyn FnMut(u32)) -> Vec<WebCore> {
    if !has_non_text_children(node) {
        return Vec::new();
    }
    let mut moved = Vec::new();
    let mut kept: Vec<WebCore> = Vec::new();
    for child in std::mem::take(&mut node.children) {
        if !child.is_text_node() {
            moved.push(child);
        } else if let Some(last) = kept.last_mut() {
            last.text.push_str(&child.text);
            freed(child.node_id);
        } else {
            kept.push(child);
        }
    }
    node.children = kept;
    moved
}

#[cfg(test)]
mod tests {
    use super::*;

    fn depth_of_deepest(root: &WebCore) -> usize {
        let mut max = 0;
        let mut stack = vec![(root, 1usize)];
        while let Some((node, depth)) = stack.pop() {
            max = max.max(depth);
            stack.extend(node.children.iter().filter(|c| c.is_element()).map(|c| (c, depth + 1)));
        }
        max
    }

    /// The Chrome-observed shape (see the module docs), through both parsers.
    #[test]
    fn parser_caps_dom_depth_like_blink() {
        let n = 700;
        let mut html = String::from("<!doctype html><html><body>");
        for i in 1..=n { html.push_str(&format!("<div id=d{i}>t{i}")); }
        html.push_str("<!--c-->");
        for i in (1..=n).rev() { html.push_str(&format!("u{i}</div>")); }

        let doc = crate::html::parse_html(&html);
        assert_eq!(depth_of_deepest(&doc.root), 513);
        let d510 = doc.get_node(doc.get_element_by_id("d510").unwrap()).unwrap();
        let shape: Vec<String> = d510.children.iter()
            .map(|c| if c.is_text_node() { format!("{:?}", c.text) } else if c.tag == "#comment" { "#c".into() } else { c.attributes.get("id").cloned().unwrap_or_default() })
            .collect();
        assert_eq!(shape.len(), 1 + (n - 510) + 2, "{shape:?}");
        assert_eq!(shape[0], "\"t510\"");
        assert_eq!(shape[1], "d511");
        assert_eq!(shape[n - 510], format!("d{n}"));
        assert_eq!(shape[n - 510 + 1], "#c");
        assert_eq!(shape[n - 510 + 2], "\"u510\"");
        for i in 511..=n {
            let node = doc.get_node(doc.get_element_by_id(&format!("d{i}")).unwrap()).unwrap();
            assert_eq!(node.children.len(), 1, "d{i}");
            assert_eq!(node.children[0].text, format!("t{i}u{i}"));
        }
        let d509 = doc.get_node(doc.get_element_by_id("d509").unwrap()).unwrap();
        assert_eq!(d509.children.len(), 3);
    }

    /// The streaming parser inserts the same tree as it goes.
    #[test]
    fn streaming_parser_caps_dom_depth_like_blink() {
        use crate::html::streaming::{DomMutation, StreamingParser};
        let n = 600;
        let mut html = String::from("<!doctype html><html><body>");
        for i in 1..=n { html.push_str(&format!("<div id=d{i}>t{i}")); }
        for i in (1..=n).rev() { html.push_str(&format!("u{i}</div>")); }
        let mut parser = StreamingParser::new("");
        let mut mutations = parser.feed_str(&html);
        mutations.extend(parser.finish());
        let mut max = 0;
        let mut d510_path = None;
        for m in &mutations {
            if let DomMutation::InsertElement { path, attributes, .. } = m {
                max = max.max(path.len());
                if attributes.get("id").is_some_and(|id| id == "d510") { d510_path = Some(path.clone()); }
            }
        }
        let d510_path = d510_path.unwrap();
        // Paths are below <html> (path []): d510 is element depth 512.
        assert_eq!(d510_path.len(), 511);
        assert_eq!(max, 512);
        let parents: Vec<&Vec<usize>> = mutations.iter().filter_map(|m| match m {
            DomMutation::InsertElement { parent_path, attributes, .. }
                if attributes.get("id").is_some_and(|id| id.trim_start_matches('d').parse::<usize>().unwrap() > 510) => Some(parent_path),
            _ => None,
        }).collect();
        assert_eq!(parents.len(), n - 510);
        assert!(parents.iter().all(|p| **p == d510_path));
    }
}
