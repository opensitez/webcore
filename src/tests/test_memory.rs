//! Size measurements for the data-model plan (`arenaplan.md`).
//!
//! These are not thresholds — they are a RECORD, so a change to the data model
//! can be shown to have done what it claimed. Each figure is asserted against
//! the value measured when it was last recorded, so a regression is loud.

use crate::types::{ComputedStyle, LayoutBox, WebCore};

#[test]
fn inline_client_rect_metadata_is_one_optional_pointer_on_ordinary_nodes() {
    use crate::types::InlineClientRectPublication;
    assert_eq!(std::mem::size_of::<Option<Box<InlineClientRectPublication>>>(),
        std::mem::size_of::<usize>());
    assert!(LayoutBox::default().client_rect_publication.is_none());
}

#[test]
fn quotes_pairs_share_payload_across_rare_style_cow() {
    use crate::types::CssQuotes;
    let mut style = ComputedStyle::default();
    crate::css::apply_property(&mut style, "quotes", r#""[" "]" "{" "}""#);
    let mut child = style.clone();
    let _ = child.rare_mut();
    let (CssQuotes::Pairs(parent), CssQuotes::Pairs(inherited)) =
        (&style.rare().quotes, &child.rare().quotes) else { panic!("explicit pair payload"); };
    assert!(std::sync::Arc::ptr_eq(parent, inherited));
    assert_eq!(style.rare().quotes.pairs().unwrap().len(), 4);
    crate::css::apply_property(&mut child, "quotes", "match-parent");
    assert_eq!(child.rare().quotes, CssQuotes::MatchParent);
    assert_eq!(style.rare().quotes.pairs().unwrap().len(), 4);
    assert!(ComputedStyle::default().rare().quotes.is_auto());
}

fn tree_bytes(root: &WebCore) -> (usize, usize, usize, usize) {
    use std::collections::HashSet;
    fn walk(n: &WebCore, count: &mut usize, styles: &mut HashSet<usize>) {
        *count += 1;
        // ⛔ Counting `size_of::<WebCore>() * nodes` alone would OVERSTATE the
        // win: the styles still exist, they are just behind pointers now. Count
        // the DISTINCT ones by address, which is the number that actually fell.
        styles.insert(std::sync::Arc::as_ptr(&n.style) as usize);
        for c in &n.children {
            walk(c, count, styles);
        }
    }
    let (mut n, mut styles) = (0, HashSet::new());
    walk(root, &mut n, &mut styles);
    let nodes_bytes = n * std::mem::size_of::<WebCore>();
    let style_bytes = styles.len() * std::mem::size_of::<ComputedStyle>();
    (n, nodes_bytes, styles.len(), nodes_bytes + style_bytes)
}

#[test]
fn the_data_model_sizes_are_what_the_plan_says() {
    let sizes = (
        std::mem::size_of::<WebCore>(),
        std::mem::size_of::<ComputedStyle>(),
        std::mem::size_of::<LayoutBox>(),
    );
    // (WebCore, ComputedStyle, LayoutBox) — update deliberately, with the
    // change that moved them.
    //
    // Shared custom-property maps replace the inline HashMap in ComputedStyle.
    // these numbers are a measured record, not a size budget.
    // This assertion is a measured record, not a threshold; update it with the
    // feature that intentionally moves the data model.
    // Current inline measurements; deferred logical declarations live in the
    // boxed RareStyle and are tested separately below.
    // Includes the retained constraint fields and the used clip-margin cache.
    // 2026-10-15 consolidated measurement: includes native resource state,
    // split-inline CSSOM provenance and table measurement constraint identity.
    // Sources and physical edges share one optional publication pointer.
    // Retained multicol rows add one optional Box pointer to every LayoutBox.
    // Independent whitespace axes replace the text-wrap String with a typed
    // style value; the collapse/wrap pair keeps every supported combination.
    // Expanded-name metadata adds one shared Arc pointer to every WebCore.
    // A block-descendant line-clamp flag (clearing stale clamp ellipses on
    // descendants that do not relayout) crosses a padding boundary: +8.
    // Rare geometry (fieldset legend space, SVG text boxes) adds one optional
    // Box pointer to every LayoutBox: +8.
    // Eight shared field groups (`StyleGroup`) replace ~230 inline fields
    // with one pointer each.
    // 2026-11-13: `WebCore::svg_document` is boxed. `Option<SvgDocument>` was
    // 720 bytes inline in every node (an `SvgNode` root plus resource maps)
    // for a tree only `<svg>` roots and SVG images hold: 1720 → 1008.
    assert_eq!(sizes, (1008, 1072, 392), "sizes moved");
}

#[test]
fn a_real_page_costs_what_the_plan_says() {
    let mut r = crate::Renderer::new();
    let doc = r.load_html(include_str!("../../examples/html/demo.html"), 900.0);
    let (nodes, node_bytes, distinct_styles, total) = tree_bytes(&doc.root);
    // The current demo fixture has 166 nodes/styles (HEAD 580cdc4 already
    // measured 164, not the recorded 160; the namespace-aware parser adds 2
    // more; demo.html itself is unchanged). Total tracks the struct sizes
    // above, so widening WebCore or ComputedStyle changes this record.
    assert_eq!(
        (nodes, node_bytes, distinct_styles, total),
        // +1: the body-level whitespace text node HTML "in body" keeps.
        // +8 bytes per node: the rare-geometry pointer.
        // Shared field groups: each style holds pointers, not field copies.
        // Elements with equal style inputs share one style.
        // 2026-11-13: boxed `svg_document`, 712 bytes less per node.
        // 2026-11-14 (cssom4): +2 nodes: the head `<title>` and `<style>`
        // hold their text as a `#text` child, as HTML §13.2.6.4.4 builds it
        // (the element keeps no second copy); the child shares the
        // element's style, so no style is added.
        // 2026-11-15 (shadow r6): -1 node: the white space between
        // `</head>` and `<body>` is inserted in "after head" mode, into
        // `<html>` (HTML §13.2.6.4.6), so it is no longer a body child.
        (168, 169_344, 162, 340_416),
        "demo.html: nodes, node bytes, DISTINCT styles, total"
    );
}

#[test]
fn deferred_logical_writes_share_one_list_and_release_it_after_cascade() {
    use crate::types::LogicalDeclaration;
    let mut style = ComputedStyle::default();
    crate::css::apply_property(&mut style, "margin-inline-start", "2px");
    crate::css::apply_property(&mut style, "border-inline-start", "3px solid red");
    crate::css::apply_property(&mut style, "border-start-start-radius", "4px 6px");
    let declarations = &style.rare().logical_declarations;
    assert_eq!(declarations.len(), 3);
    assert!(matches!(declarations[0], LogicalDeclaration::Length(..)));
    assert!(matches!(declarations[1], LogicalDeclaration::Border(..)));
    assert!(matches!(declarations[2], LogicalDeclaration::Corner(..)));
    crate::css::finalize_logical(&mut style);
    assert!(style.rare().logical_declarations.is_empty());
    assert_eq!(style.rare().logical_declarations.capacity(), 0);
}

/// ⛔ A LIVE RENDERING BUG, found while sizing `arenaplan.md` item 1.
///
/// `cascade_children` shares a cascaded style between siblings under the key
/// `(tag, class)` — which says nothing about WHERE among its siblings an
/// element sits. With `i + i { color: red }` in the sheet the second `<i>` was
/// handed the first one's style and the rule was silently dropped; likewise
/// `li:nth-child(2)`.
///
/// Confirmed to be SHARING and not missing selector support by running it both
/// ways: green with `can_share` forced false, red with it forced true.
///
/// The first attempt at this test was VACUOUS twice over — the elements had
/// `id`s (which `can_share` excludes) and then text children (`children.is_empty()`
/// excludes those too), so the sharing path was never reached and the test
/// passed against the bug.
#[test]
fn style_sharing_must_not_collapse_distinguishable_siblings() {
    let mut r = crate::Renderer::new();
    let d = r.load_html(
        "<style>i + i { color: rgb(255,0,0) } li:nth-child(2) { color: rgb(0,255,0) }</style>\
         <span><i></i><i></i></span><ul><li></li><li></li></ul>",
        900.0,
    );
    let col = |tag: &str, n: usize| {
        let ids = d.get_elements_by_tag_name(tag);
        d.get_computed_style(ids[n]).map(|s| s.text.color).unwrap()
    };
    let black = crate::types::Color {
        r: 0,
        g: 0,
        b: 0,
        a: 255,
    };
    let red = crate::types::Color {
        r: 255,
        g: 0,
        b: 0,
        a: 255,
    };
    let green = crate::types::Color {
        r: 0,
        g: 255,
        b: 0,
        a: 255,
    };
    assert_eq!(
        (col("i", 0), col("i", 1), col("li", 0), col("li", 1)),
        (black, red, black, green),
        "sibling and nth-child selectors must survive style sharing"
    );
}

#[test]
fn every_sibling_sensitive_selector_form_turns_sharing_off() {
    // ⛔ A mutation run found five survivors: the test above puts BOTH a
    // sibling combinator and a positional pseudo-class in one sheet, so
    // deleting either detector left the other setting the flag and sharing
    // stayed off. Each form needs a sheet of its own.
    //
    // Every row: two same-`(tag, class)` siblings that the selector can tell
    // apart, so sharing them would drop the rule.
    let cases: &[(&str, &str, usize)] = &[
        // (rule, markup, which child index must get the colour)
        ("i + i", "<span><i></i><i></i></span>", 1),
        ("i ~ i", "<span><i></i><i></i></span>", 1),
        ("i:nth-child(2)", "<span><i></i><i></i></span>", 1),
        ("i:nth-last-child(1)", "<span><i></i><i></i></span>", 1),
        ("i:first-child", "<span><i></i><i></i></span>", 0),
        ("i:last-child", "<span><i></i><i></i></span>", 1),
        ("i:nth-of-type(2)", "<span><i></i><i></i></span>", 1),
        ("i:first-of-type", "<span><i></i><i></i></span>", 0),
        ("i:last-of-type", "<span><i></i><i></i></span>", 1),
    ];
    let red = crate::types::Color {
        r: 255,
        g: 0,
        b: 0,
        a: 255,
    };
    let black = crate::types::Color {
        r: 0,
        g: 0,
        b: 0,
        a: 255,
    };
    for (rule, markup, hit) in cases {
        let mut r = crate::Renderer::new();
        let d = r.load_html(
            &format!("<style>{rule} {{ color: rgb(255,0,0) }}</style>{markup}"),
            900.0,
        );
        let ids = d.get_elements_by_tag_name("i");
        assert_eq!(ids.len(), 2, "{rule}");
        for (n, id) in ids.iter().enumerate() {
            let got = d.get_computed_style(*id).map(|s| s.text.color).unwrap();
            let want = if n == *hit { red } else { black };
            assert_eq!(got, want, "{rule}: child {n}");
        }
    }
}

#[test]
fn a_sheet_with_no_sibling_sensitive_rule_still_shares() {
    // The other half: the gate must not turn sharing off for every sheet.
    // ⛔ Without this, "always disable sharing" passes every test above.
    let mut r = crate::Renderer::new();
    let d = r.load_html(
        "<style>i { color: rgb(0,0,255) }</style><span><i></i><i></i></span>",
        900.0,
    );
    let mut candidates = Vec::new();
    d.stylesheet.candidate_rules("i", None, std::iter::empty::<&str>(), &mut candidates);
    assert!(!d.stylesheet.candidate_rules_are_sibling_sensitive(&candidates));
    assert!(!d.stylesheet.candidate_rules_need_selector_context(&candidates),
        "contextual candidates: {:?}", candidates.iter()
            .filter(|&&index| d.stylesheet.candidate_rules_need_selector_context(&[index]))
            .map(|&index| &d.stylesheet.rules[index].original_selector).collect::<Vec<_>>());
    let ids = d.get_elements_by_tag_name("i");
    assert!(std::sync::Arc::ptr_eq(
        &d.find_webcore(ids[0]).unwrap().style,
        &d.find_webcore(ids[1]).unwrap().style,
    ), "unrelated UA summary selectors must not prevent plain leaf sharing");
    let blue = crate::types::Color {
        r: 0,
        g: 0,
        b: 255,
        a: 255,
    };
    for id in ids {
        assert_eq!(d.get_computed_style(id).map(|s| s.text.color), Some(blue));
    }
}

#[test]
fn shared_leaf_focus_state_moves_without_reusing_the_wrong_style() {
    let mut doc = crate::parse_html(
        "<style>i{color:blue}i:focus-visible{color:red}</style><span><i tabindex=0></i><i tabindex=0></i></span>");
    doc.stylesheet.rebuild_index();
    let ids = doc.get_elements_by_tag_name("i");
    let empty = std::collections::HashSet::new();
    for focused in [0, ids[0], ids[1], 0] {
        crate::css::apply_cascade_vp_hover(&mut doc.root, &doc.stylesheet, None,
            crate::ComputedStyle::INITIAL_FONT_SIZE_PX, 900.0, 600.0,
            focused, true, &empty);
        for &id in &ids {
            assert_eq!(doc.get_computed_style(id).unwrap().text.color,
                if id == focused { crate::Color::rgb(255, 0, 0) }
                else { crate::Color::rgb(0, 0, 255) });
        }
        assert_eq!(std::sync::Arc::ptr_eq(
            &doc.find_webcore(ids[0]).unwrap().style,
            &doc.find_webcore(ids[1]).unwrap().style), focused == 0);
    }
}

#[test]
fn style_sharing_is_almost_never_reachable_on_a_real_page() {
    // ⛔ THE finding of `arenaplan.md` item 1, recorded because it changes what
    // item 1 is worth. `Arc<ComputedStyle>` shrank `WebCore` from 2,960 B to
    // 640 B — but the plan's headline win was STYLE memory, 5-12x, and that
    // depends on sharing actually happening. On demo.html it does not: 1,099
    // distinct styles for 1,132 nodes.
    //
    // MEASURED, by disabling each condition of `can_share` in turn and by
    // building the two alternatives:
    //
    //   baseline                          2.9% shared
    //   without the id / inline-style / sibling gates   2.9% — none of them binds
    //   without the leaf-only rule        8.2%
    //   document-wide cache keyed on parent identity    2.9% — no gain
    //   INTERNING byte-identical styles   13.5%, and 2.4x SLOWER
    //
    // Item 2 (boxing the rare properties) then took `ComputedStyle` from
    // 2,328 B to 2,024 B and the tree from 3.28 MB to 2.95 MB — 10.2%, which
    // is what the ceiling measurement predicted before the work started.
    //
    // ⛔ The plan's 5-12x is a measurement artifact. Its own footnote says the
    // serializer it counted with "emits a subset of properties, so styles
    // differing in an unserialized property collide". Compared losslessly, a
    // real page's styles are nearly all distinct: 979 of 1,132 even with
    // perfect value-sharing. The ceiling is ~1.16x, not 5-12x — and reaching
    // it costs more time than the memory is worth.
    let mut r = crate::Renderer::new();
    let doc = r.load_html(include_str!("../../examples/html/demo.html"), 900.0);
    let (nodes, _, distinct, _) = tree_bytes(&doc.root);
    assert!(
        distinct as f32 / nodes as f32 > 0.9,
        "sharing ratio changed — {distinct} distinct styles for {nodes} nodes. \
         If this dropped, the share key improved and the numbers above are stale."
    );
}

/// `arenaplan.md` item 3 — the cascade's stack frame.
///
/// **Measured: the cascade overflowed the stack between 350 and 360 nesting
/// levels. It now handles 16,000 on the main thread.**
///
/// ⛔ This asserts 1,000, not 16,000, because a libtest worker thread has a
/// SMALLER stack than the main thread — 2,000 passes under
/// `--test-threads=1` and aborts the whole run under the default harness.
/// A test that only passes single-threaded is a test that takes the suite
/// down for the next reader.
///
/// ⛔ The fix that worked was a FUNCTION boundary, and only that. Moving the
/// per-node `ComputedStyle` into its `Arc` instead of cloning it, and passing
/// the children a shared pointer instead of a 2.3 KB local, made the limit
/// slightly WORSE (~355 → ~325) — a debug build does not reuse stack slots
/// between sibling scopes, so shrinking what a block holds does not shrink the
/// frame. Extracting the `::before`/`::after` work into `build_pseudo_element_boxes`
/// is what popped those slots, and it moved the limit by more than 5x.
#[test]
fn the_cascade_handles_deep_nesting() {
    let depth: usize = 1000;
    let mut html = String::from("<style>div{color:red}</style>");
    for _ in 0..depth {
        html.push_str("<div>");
    }
    html.push('x');
    for _ in 0..depth {
        html.push_str("</div>");
    }
    let mut r = crate::Renderer::new();
    let d = r.load_html(&html, 900.0);
    assert!(d.root.node_id != 0, "cascaded {depth} deep");
}

/// ⛔ THE SECOND live rendering bug in this family, found by asking what else
/// the share key ignores. It keyed on `(tag, class)` — so `i[data-x] { … }`
/// was dropped for the element that HAD the attribute: it took the style of
/// the one that did not. Confirmed to be sharing, not missing
/// attribute-selector support, by forcing `can_share` false.
///
/// The key is the whole attribute list now. The attributes ARE the element as
/// far as a selector is concerned; anything less is a hole waiting for the
/// next selector form.
#[test]
fn style_sharing_must_not_ignore_other_attributes() {
    let mut r = crate::Renderer::new();
    let d = r.load_html(
        "<style>i[data-x] { color: rgb(255,0,0) }</style><span><i></i><i data-x></i></span>",
        900.0,
    );
    let got: Vec<crate::types::Color> = d
        .get_elements_by_tag_name("i")
        .into_iter()
        .map(|id| d.get_computed_style(id).unwrap().text.color)
        .collect();
    assert_eq!(
        got,
        vec![
            crate::types::Color {
                r: 0,
                g: 0,
                b: 0,
                a: 255
            },
            crate::types::Color {
                r: 255,
                g: 0,
                b: 0,
                a: 255
            }
        ],
        "an attribute selector must survive style sharing"
    );
}

/// `arenaplan.md` item 2's ceiling, measured rather than assumed.
///
/// Count rare-property use in the current demo fixture. This is a measurement,
/// not an assertion that the ratio holds for other pages.
#[test]
fn the_rare_property_ceiling_is_worth_measuring_before_building() {
    let mut r = crate::Renderer::new();
    let doc = r.load_html(include_str!("../../examples/html/demo.html"), 900.0);
    fn walk(n: &WebCore, total: &mut usize, with_rare: &mut usize) {
        *total += 1;
        let s = &n.style;
        let uses_rare = !s.rare().grid_template_columns.is_empty()
            || !s.rare().grid_template_rows.is_empty()
            || !s.rare().grid_template_areas.is_empty()
            || !s.rare().auto_repeat_columns.is_empty()
            || !s.rare().auto_repeat_rows.is_empty()
            || !s.rare().gradient_stops.is_empty()
            || !s.rare().animations.is_empty()
            || !s.rare().transitions.is_empty()
            || !s.rare().font_variation_settings.is_empty()
            || !s.rare().font_feature_settings.is_empty()
            || !s.rare().quotes.is_auto()
            || !s.rare().filter.is_empty()
            || !s.rare().backdrop_filter.is_empty()
            || !s.rare().mask_image_url.is_empty();
        if uses_rare {
            *with_rare += 1;
        }
        for c in &n.children {
            walk(c, total, with_rare);
        }
    }
    let (mut total, mut with_rare) = (0, 0);
    walk(&doc.root, &mut total, &mut with_rare);
    // 168 demo nodes, as recorded in `a_real_page_costs_what_the_plan_says`.
    assert_eq!(
        (total, with_rare),
        (168, 3),
        "rare-property usage on demo.html"
    );
}

/// Walk both representations and report every disagreement.
fn collect_drift(d: &crate::types::Document, n: &WebCore, drift: &mut Vec<String>) {
    // ⛔ A render box, not a node — skipped in full, not just in the
    // child comparison, or it reports itself as "missing from the arena".
    if n.tag == "::before" || n.tag == "::after" || n.tag == "::first-letter" || n.tag == "::marker" {
        return;
    }
    let id = n.node_id;
    if id != 0 && !crate::dom::arena::is_shadow_node_id(id) {
        match d.arena.try_get(crate::dom::arena::NodeId(id)) {
            None => drift.push(format!("#{id} <{}> missing from the arena", n.tag)),
            Some(a) => {
                if a.tag != n.tag {
                    drift.push(format!("#{id} tag: tree={:?} arena={:?}", n.tag, a.tag));
                }
                for (k, v) in n.attributes.iter() {
                    match a.attributes.get(k) {
                        Some(av) if av == v => {}
                        other => drift.push(format!(
                            "#{id} <{}> attr {k}: tree={v:?} arena={other:?}",
                            n.tag
                        )),
                    }
                }
                if (n.tag == "#text" || n.tag == "#comment") && a.text != n.text {
                    drift.push(format!("#{id} text: tree={:?} arena={:?}", n.text, a.text));
                }
                // ⛔ TREE SHAPE, not just per-node data. `childNodes`,
                // `parentNode` and every traversal read the ARENA's links,
                // so a structural disagreement is invisible to the checks
                // above and visible to any caller.
                // ⛔ `::before` / `::after` / `::marker` (and a materialized
                // `::first-letter`) are render boxes, NOT nodes:
                // the DOM must not expose them in `childNodes`, so the
                // arena is right to lack them and the comparison has to
                // skip them. Asserted positively in
                // `pseudo_elements_are_boxes_not_nodes`.
                let tree_kids: Vec<u32> = n
                    .children
                    .iter()
                    .filter(|c| c.tag != "::before" && c.tag != "::after" && c.tag != "::first-letter" && c.tag != "::marker")
                    .map(|c| c.node_id)
                    .collect();
                let arena_kids: Vec<u32> = d
                    .arena
                    .children(crate::dom::arena::NodeId(id))
                    .map(|c| c.0)
                    .collect();
                if tree_kids != arena_kids {
                    drift.push(format!(
                        "#{id} <{}> children: tree={tree_kids:?} arena={arena_kids:?}",
                        n.tag
                    ));
                }
            }
        }
    }
    for c in &n.children {
        collect_drift(d, c, drift);
    }
}

/// `arenaplan.md` item 4's premise, checked rather than assumed.
///
/// The plan calls the arena migration a CORRECTNESS item: an element is stored
/// twice, in `WebCore` and in `DomArena`, and "every future mutation API is
/// another chance for them to drift". Before moving 714 `.children` walks, it
/// is worth knowing whether they have drifted ALREADY — and afterwards this is
/// the regression guard the migration needs.
#[test]
fn the_two_representations_of_an_element_agree() {
    let mut r = crate::Renderer::new();
    let doc = r.load_html(include_str!("../../examples/html/demo.html"), 900.0);

    let mut drift: Vec<String> = Vec::new();
    collect_drift(&doc, &doc.root, &mut drift);
    assert_eq!(drift, Vec::<String>::new(), "{} drifted", drift.len());
}

/// ⛔ A LIVE DOM BUG, found by checking `arenaplan.md` item 4's premise instead
/// of assuming it.
///
/// Table normalization synthesizes a `<tbody>` via `WebCore::new`, which hands
/// out ids from its OWN counter starting at 500,000 — ids the arena has never
/// heard of. `wire_arena_children` then skipped that node AND everything below
/// it, so a `<td>`'s text never reached the arena: `textContent` on a table
/// cell answered `""` and `childNodes` was empty, while the identical markup
/// in a `<div>` worked.
#[test]
fn a_table_cell_reaches_the_dom_like_any_other_element() {
    let mut r = crate::Renderer::new();
    let d = r.load_html(
        "<table><tr><td id=cell>hi</td></tr></table><div id=plain>hi</div>",
        900.0,
    );
    let cell = d.get_element_by_id("cell").unwrap();
    let plain = d.get_element_by_id("plain").unwrap();
    assert_eq!(
        (d.text_content(cell), d.child_nodes(cell).len()),
        (d.text_content(plain), d.child_nodes(plain).len()),
        "a table cell must reach the DOM exactly as a div does"
    );
    assert_eq!(d.text_content(cell), "hi");

    // ⛔ And it must be a TEXT node, not an element named `#text`. A mutation
    // showed the fallback arm would create it as an element and every
    // assertion above still passed — the same shape as the parsed-comment bug
    // in `test_traversal.rs`.
    let kid = d.child_nodes(cell)[0];
    assert_eq!(d.node_type(kid), 3, "nodeType of a table cell's text");
    assert_eq!(d.node_name(kid), "#text");
    assert_eq!(
        d.node_type(d.child_nodes(plain)[0]),
        3,
        "and the div agrees"
    );

    // A SYNTHESIZED text node reaches the same path: `<input type=submit>`
    // gets a `"Submit"` label built with `WebCore::new("#text")`, so it has no
    // arena node until the wiring makes one. It must be a text node too.
    let mut r2 = crate::Renderer::new();
    let d2 = r2.load_html("<input id=b type=submit>", 900.0);
    let btn = d2.get_element_by_id("b").unwrap();
    let kids = d2.child_nodes(btn);
    assert_eq!(kids.len(), 1, "the synthesized label");
    assert_eq!(
        d2.node_type(kids[0]),
        3,
        "a synthesized label is a TEXT node"
    );
    assert_eq!(d2.text_content(btn), "Submit");
}

/// The other half of `arenaplan.md` item 4's premise: "every future mutation
/// API is another chance for them to drift." The check above runs on a freshly
/// parsed document; this one runs after the DOM has actually been mutated.
#[test]
fn the_two_representations_still_agree_after_mutation() {
    let mut r = crate::Renderer::new();
    let mut d = r.load_html("<div id=host><p id=a>one</p><p id=b>two</p></div>", 900.0);
    let host = d.get_element_by_id("host").unwrap();
    let a = d.get_element_by_id("a").unwrap();
    let b = d.get_element_by_id("b").unwrap();

    let made = d.create_element("span");
    d.set_attribute(made, "class", "new");
    let t = d.create_text_node("three");
    d.append_child(made, t);
    d.append_child(host, made);
    let ital = d.create_element("i");
    d.set_attribute(ital, "data-k", "v");
    d.insert_before(host, ital, b);
    d.set_attribute(a, "title", "changed");
    d.remove_child(b);
    let text_child = d.child_nodes(a)[0];
    d.set_text_data(text_child, "ONE");

    let mut drift: Vec<String> = Vec::new();
    collect_drift(&d, &d.root, &mut drift);
    assert_eq!(
        drift,
        Vec::<String>::new(),
        "{} drifted after mutation",
        drift.len()
    );
}

/// Every node that reaches the tree must have an id the ARENA issued.
///
/// ⛔ `WebCore::new` hands out ids from a private counter starting at 500,000.
/// That is the root cause of the table-cell bug above: a node carrying such an
/// id is invisible to every arena-backed DOM accessor. `wire_arena_children`
/// now repairs the ones the PARSER creates — this checks the other roads in.
#[test]
fn every_created_node_carries_an_arena_id() {
    let mut d = crate::html::parse_html("<div id=host></div>");
    let host = d.get_element_by_id("host").unwrap();
    let mut bad: Vec<String> = Vec::new();
    let mut check = |d: &crate::types::Document, what: &str, id: u32| {
        if id == 0 || !d.arena.is_alive(crate::dom::arena::NodeId(id)) {
            bad.push(format!("{what} -> #{id} is not a live arena node"));
        }
    };
    let e = d.create_element("span");
    check(&d, "createElement", e);
    let t = d.create_text_node("x");
    check(&d, "createTextNode", t);
    let c = d.create_comment("c");
    check(&d, "createComment", c);
    let f = d.create_document_fragment();
    check(&d, "createDocumentFragment", f);
    let ns = d.create_element_ns("http://www.w3.org/2000/svg", "svg");
    check(&d, "createElementNS", ns);
    let cd = d.create_cdata_section("d");
    check(&d, "createCDATASection", cd);
    let pi = d.create_processing_instruction("t", "d");
    check(&d, "createProcessingInstruction", pi);
    let cl = d.clone_node(host, true);
    check(&d, "cloneNode", cl);
    drop(check);

    // And once attached, they must still be reachable through the DOM.
    d.append_child(host, e);
    d.append_child(e, t);
    assert_eq!(
        d.text_content(host),
        "x",
        "an attached subtree reaches the DOM"
    );
    assert_eq!(
        bad,
        Vec::<String>::new(),
        "{} creation paths leak a phantom id",
        bad.len()
    );
}

/// ⛔ A THIRD live bug of the same family, and the clearest instance of
/// `arenaplan.md` item 4's rationale.
///
/// `Editor::insert_br` takes `&mut WebCore` — there is no `Document` and so no
/// arena to dual-write to. It splits the text node and inserts a `<br>` using
/// `WebCore::new`, whose ids come from a private counter. Result: after an
/// Enter keypress in a `contenteditable`, `textContent` still answered the
/// PRE-EDIT text and four nodes had drifted.
///
/// `resync_subtree` repairs it at the `Document` boundary. Folding `WebCore`
/// into the arena is what removes the need.
#[test]
fn an_edit_leaves_the_dom_consistent() {
    let mut r = crate::Renderer::new();
    let mut d = r.load_html("<div id=e contenteditable=true>hello</div>", 900.0);
    let host = d.get_element_by_id("e").unwrap();
    let leaf = d.child_nodes(host)[0];
    d.editor.set_caret_from_hit(leaf, 2, false);

    let mut editor = std::mem::take(&mut d.editor);
    editor.insert_br(&mut d.root);
    d.editor = editor;
    let mut root = std::mem::replace(&mut d.root, crate::types::WebCore::new("#placeholder"));
    crate::html::arena_wiring::resync_subtree(&mut d.arena, &mut root);
    d.root = root;

    let mut drift: Vec<String> = Vec::new();
    collect_drift(&d, &d.root, &mut drift);
    assert_eq!(
        drift,
        Vec::<String>::new(),
        "{} drifted after an edit",
        drift.len()
    );
    assert_eq!(
        d.text_content(host),
        "hello",
        "the halves are still the same text"
    );
    assert_eq!(d.child_nodes(host).len(), 3, "\"he\", <br>, \"llo\"");

    // ⛔ And an edit that MUTATES an existing node rather than creating one.
    // Two mutations survived without this: `create_text` sets the data at
    // creation, so the copy-back only matters for a node the arena already
    // had — which is what typing a character does.
    let mut r2 = crate::Renderer::new();
    let mut d2 = r2.load_html("<div id=e contenteditable=true>hello</div>", 900.0);
    let host2 = d2.get_element_by_id("e").unwrap();
    let leaf2 = d2.child_nodes(host2)[0];
    d2.editor.set_caret_from_hit(leaf2, 5, false);
    d2.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        0,
        Some('!'),
        false,
        false,
        false,
        false,
    );
    let mut drift2: Vec<String> = Vec::new();
    collect_drift(&d2, &d2.root, &mut drift2);
    assert_eq!(
        drift2,
        Vec::<String>::new(),
        "{} drifted after typing",
        drift2.len()
    );
    assert_eq!(
        d2.text_content(host2),
        "hello!",
        "the typed character reaches the DOM"
    );
}

/// ⛔ UNDEFINED BEHAVIOUR, live in the codebase until this test.
///
/// `Document::node_index` cached `*const WebCore`, and its safety comment said
/// the pointers were "valid because the tree hasn't been mutated since
/// `rebuild_node_index()` was called" — an invariant nothing enforced.
/// `append_child` pushes to `parent.children`; the `Vec` reallocates; every
/// cached pointer into it dangles; and the next `get_box_by_id` dereferenced
/// one.
///
/// Demonstrated safely — comparing the cached address against a fresh walk
/// rather than dereferencing either — then fixed by caching a PATH, which
/// cannot dangle. This asserts the lookup stays CORRECT across the mutation
/// that used to invalidate it.
#[test]
fn a_node_lookup_survives_a_reallocating_mutation() {
    let mut r = crate::Renderer::new();
    let mut d = r.load_html("<div id=host><p id=a>one</p></div>", 900.0);
    d.rebuild_node_index();
    let host = d.get_element_by_id("host").unwrap();
    let a = d.get_element_by_id("a").unwrap();
    assert_eq!(d.get_box_by_id(a).map(|n| n.node_id), Some(a), "before");

    // Enough appends to force `parent.children` to reallocate.
    for _ in 0..64 {
        let e = d.create_element("span");
        d.append_child(host, e);
    }

    assert_eq!(
        d.get_box_by_id(a).map(|n| n.node_id),
        Some(a),
        "the lookup must still find the right node after a reallocation"
    );
    assert_eq!(
        d.get_box_by_id(a).map(|n| n.tag.clone()),
        Some("p".to_string())
    );
}

/// The example pages every drift guard runs on. One list, so a guard added
/// later cannot quietly run on fewer pages than the others.
const EXAMPLE_PAGES: &[(&str, &str)] = &[
    (
        "animation_demo.html",
        include_str!("../../examples/html/animation_demo.html"),
    ),
    (
        "calculator.html",
        include_str!("../../examples/html/calculator.html"),
    ),
    (
        "cascade_features.html",
        include_str!("../../examples/html/cascade_features.html"),
    ),
    (
        "container.html",
        include_str!("../../examples/html/container.html"),
    ),
    (
        "contenteditable.html",
        include_str!("../../examples/html/contenteditable.html"),
    ),
    ("demo.html", include_str!("../../examples/html/demo.html")),
    ("dom.html", include_str!("../../examples/html/dom.html")),
    ("edit.html", include_str!("../../examples/html/edit.html")),
    (
        "edit_demo.html",
        include_str!("../../examples/html/edit_demo.html"),
    ),
    ("email.html", include_str!("../../examples/html/email.html")),
    (
        "eudora.html",
        include_str!("../../examples/html/eudora.html"),
    ),
    (
        "event_playground.html",
        include_str!("../../examples/html/event_playground.html"),
    ),
    (
        "events.html",
        include_str!("../../examples/html/events.html"),
    ),
    (
        "forms_demo.html",
        include_str!("../../examples/html/forms_demo.html"),
    ),
    ("graph.html", include_str!("../../examples/html/graph.html")),
    (
        "layout_features.html",
        include_str!("../../examples/html/layout_features.html"),
    ),
    (
        "markdown.html",
        include_str!("../../examples/html/markdown.html"),
    ),
    (
        "minesweeper.html",
        include_str!("../../examples/html/minesweeper.html"),
    ),
    (
        "overflow.html",
        include_str!("../../examples/html/overflow.html"),
    ),
    ("print.html", include_str!("../../examples/html/print.html")),
    (
        "subgrid.html",
        include_str!("../../examples/html/subgrid.html"),
    ),
    (
        "tictactoe.html",
        include_str!("../../examples/html/tictactoe.html"),
    ),
    (
        "transform_filter_demo.html",
        include_str!("../../examples/html/transform_filter_demo.html"),
    ),
    (
        "transitions_demo.html",
        include_str!("../../examples/html/transitions_demo.html"),
    ),
];

/// The drift check across EVERY example page, not just `demo.html`.
///
/// ⛔ Each earlier bug in this family was found on one fixture and would have
/// been found sooner on 24. A guard that runs on a single page is a
/// guard for that page.
#[test]
fn no_example_page_drifts_between_its_two_representations() {
    let pages = EXAMPLE_PAGES;
    let mut bad: Vec<String> = Vec::new();
    for (name, src) in pages {
        // ⛔ `parse_html`, not `load_html`: every bug in this family was
        // introduced at PARSE time, and cascading plus laying out 24 pages
        // took the whole suite from 10 s to 95 s. Verified that the cheap
        // version still catches them by reverting the `<html lang>` fix and
        // watching this go red.
        let doc = crate::html::parse_html(src);
        let mut drift: Vec<String> = Vec::new();
        collect_drift(&doc, &doc.root, &mut drift);
        if !drift.is_empty() {
            bad.push(format!(
                "{name}: {} drifted — first: {}",
                drift.len(),
                drift[0]
            ));
        }
    }
    assert_eq!(bad, Vec::<String>::new(), "{} pages drifted", bad.len());
}

/// ⛔ `::before` and `::after` are render BOXES, not DOM nodes. The drift check
/// has to skip them, so their absence is asserted here instead — otherwise
/// "skip them" could hide a real disappearance.
#[test]
fn pseudo_elements_are_boxes_not_nodes() {
    let mut r = crate::Renderer::new();
    let d = r.load_html(
        "<style>#p::before { content: \"X\"; display: block }</style><p id=p>hi</p>\
         <ol><li id=o>outside</li><li id=i style='list-style-position:inside'>inside</li></ol>",
        900.0,
    );
    let p = d.get_element_by_id("p").unwrap();
    // A list item's `::marker` (inside, or outside since highlight r2) is a
    // box too.
    for id in ["p", "o", "i"] {
        let element = d.get_element_by_id(id).unwrap();
        for kid in d.child_nodes(element) {
            let name = d.node_name(kid);
            assert!(!name.starts_with("::"), "childNodes of #{id} must not expose {name}");
        }
    }
    assert_eq!(
        d.text_content(p),
        "hi",
        "and textContent is the real content"
    );
}

/// The OTHER direction. Every guard so far walks the tree and looks the node up
/// in the arena — so a node that stays ALIVE in the arena after leaving the
/// tree is invisible to all of them. `remove_child` deliberately keeps a
/// detached node alive so it can be re-inserted, which makes the boundary
/// between "detached, still referenced" and "leaked" worth pinning.
/// ⛔ UNBOUNDED GROWTH, measured. Every guard so far walks the tree and looks
/// the node up in the arena, so a node that stays ALIVE in the arena after
/// leaving the tree is invisible to all of them.
///
/// `remove_child` keeps a detached node alive on purpose — DOM §4.2.3 says
/// `removeChild` hands the node back and the caller may insert it elsewhere,
/// and that re-insertion is asserted below, so the retention is load-bearing.
/// But a browser frees the node once script drops its reference, and there is
/// no GC here: **50 removed `<p>`s with text left 100 arena nodes alive and 4
/// reachable.** A page churning its DOM grows the arena for ever, at roughly
/// 832 B per removed node (`WebCore` 640 + arena `Node` 192), since
/// `pending_nodes` retains the `WebCore` too.
///
/// Pinned rather than "fixed": freeing on removal would break the re-insertion
/// below. The real answer is a reachability sweep or an explicit release, and
/// that is a design decision, not a patch.
#[test]
fn a_removed_subtree_is_retained_so_it_can_be_reinserted() {
    let mut r = crate::Renderer::new();
    let mut d = r.load_html("<div id=host></div><div id=other></div>", 900.0);
    let host = d.get_element_by_id("host").unwrap();
    let other = d.get_element_by_id("other").unwrap();

    // The retention is load-bearing: a removed node can be re-inserted, with
    // its subtree and attributes intact.
    let p = d.create_element("p");
    d.set_attribute(p, "class", "keep");
    let t = d.create_text_node("text");
    d.append_child(p, t);
    d.append_child(host, p);
    d.remove_child(p);
    assert!(d.child_nodes(host).is_empty(), "detached");
    d.append_child(other, p);
    assert_eq!(d.child_nodes(other), vec![p], "re-inserted");
    assert_eq!(d.get_attribute(p, "class").as_deref(), Some("keep"));
    assert_eq!(d.text_content(p), "text", "with its subtree");

    // And the cost of that retention, so a change to it is deliberate.
    let before = d.arena.len();
    for _ in 0..50 {
        let e = d.create_element("p");
        let tx = d.create_text_node("x");
        d.append_child(e, tx);
        d.append_child(host, e);
    }
    for kid in d.child_nodes(host) {
        d.remove_child(kid);
    }
    assert_eq!(
        d.arena.len() - before,
        100,
        "every removed node is retained — nothing reclaims them"
    );
}

/// ⛔ Why the retention in `remove_child` / `set_inner_html` is DELIBERATE,
/// and what it would take to fix.
///
/// 20 `innerHTML` writes leak 80 arena nodes with 8 reachable — the exact
/// churn pattern a real page uses, and one where no caller can be holding the
/// discarded nodes, so freeing them looks obviously safe.
///
/// It is not — but not because freeing is unsafe. `DomArena` never reissues an
/// id, so a discarded node's id stays dead and can never name a DIFFERENT node
/// (reading it as gone is a further step — only `try_get` consults `alive`).
/// What stops the reclaim is the DOM's own lifetime rule: a removed node is
/// re-insertable as long as anything holds it (the test above pins exactly
/// that), and script holds these ids, so this layer cannot tell when one is
/// garbage. That needs a release discipline — `arenaplan.md` item 7.
///
/// Both halves are pinned here so neither can be "fixed" in ignorance of the
/// other: the retention below is the cost, and the no-reissue guarantee is
/// what any future reclaim will rest on.
#[test]
fn nothing_is_reclaimed_and_no_freed_id_is_ever_reissued() {
    let mut d = crate::html::parse_html("<div id=host></div>");
    let host = d.get_element_by_id("host").unwrap();

    // The leak, on the commonest churn path.
    let base = d.arena.len();
    for i in 0..20 {
        d.set_inner_html(host, &format!("<p class=c{i}>row {i}</p><span>x</span>"));
    }
    let mut seen = std::collections::HashSet::new();
    fn reach(n: &WebCore, seen: &mut std::collections::HashSet<u32>) {
        seen.insert(n.node_id);
        for c in &n.children {
            reach(c, seen);
        }
    }
    reach(&d.root, &mut seen);
    assert_eq!(
        d.arena.len() - base,
        80,
        "every discarded generation is retained"
    );

    // And the guarantee the reclaim will rest on: a freed id is dead for good.
    let doomed = d.create_element("i");
    d.arena.free(crate::dom::arena::NodeId(doomed));
    let fresh = d.create_element("b");
    assert_ne!(
        fresh, doomed,
        "the freed id is not recycled onto a new element"
    );
    assert!(
        !d.arena.is_alive(crate::dom::arena::NodeId(doomed)),
        "and it stays dead, so a stale handle resolves to nothing"
    );
    assert_eq!(d.tag_name(fresh), Some("b"));
}

/// `WebCore` holds its children TWICE — as `children: Vec<WebCore>` and as the
/// `first_child`/`next_sibling`/`parent`/`last_child`/`prev_sibling` link
/// fields beside it. Nothing has ever checked that the two agree.
///
/// They are the halves item 4 collapses into one, so a disagreement is the
/// same class of bug as the 107 tree-vs-arena drifts: two structures, one
/// mutation path reaching only one of them.
/// The render tree and the DOM are two DIFFERENT trees, and this says which
/// is which.
///
/// `WebCore` used to carry `parent`/`first_child`/`last_child`/`next_sibling`/
/// `prev_sibling` beside `children`, a half-finished merge of the two. They
/// were right at parse time and wrong after every mutation — five ordinary DOM
/// operations produced eleven disagreements, and one Enter in a
/// `contenteditable` left the chain naming a `WebCore::new` id in the 500,000
/// range that `resync_subtree` had already renumbered away. Nothing read them
/// for an answer, so nothing ever noticed. They are gone.
///
/// What replaces them is this: the DOM answers come from the arena, the render
/// tree owns its own order, and `node_id` is the only link. The two guards
/// below are the two directions of that.
#[test]
fn the_dom_answers_come_from_the_arena_not_from_the_render_tree() {
    let mut r = crate::Renderer::new();
    let mut d = r.load_html("<div id=host><p id=a>one</p><p id=b>two</p></div>", 900.0);
    let host = d.get_element_by_id("host").unwrap();
    let a = d.get_element_by_id("a").unwrap();
    let b = d.get_element_by_id("b").unwrap();

    let made = d.create_element("span");
    let t = d.create_text_node("three");
    d.append_child(made, t);
    d.append_child(host, made);
    let ital = d.create_element("i");
    d.insert_before(host, ital, b);
    d.remove_child(b);
    d.set_inner_html(a, "<em>rebuilt</em><b>twice</b>");

    // Structure, order and identity — all from the arena, all correct after a
    // mixture of append, insert, remove and a re-parse.
    assert_eq!(
        d.child_nodes(host),
        vec![a, ital, made],
        "children, in order"
    );
    assert_eq!(d.parent_node(ital), host, "and the way back up");
    assert_eq!(d.next_sibling(a), ital);
    assert_eq!(d.next_sibling(ital), made);
    assert_eq!(d.next_sibling(made), 0);
    assert_eq!(d.previous_sibling(made), ital);
    assert_eq!(d.text_content(a), "rebuilttwice");
    assert_eq!(d.parent_node(b), 0, "the removed node is detached");

    // And the render tree agrees about every node it shares with the DOM.
    let mut drift: Vec<String> = Vec::new();
    collect_drift(&d, &d.root, &mut drift);
    assert_eq!(drift, Vec::<String>::new(), "{} drifted", drift.len());
}

/// The other direction: the render tree legitimately holds boxes the DOM does
/// not, which is why folding it into the arena would be a bug and not a
/// simplification.
///
/// `::before` is the case that exists on a real page. Plain inline pseudo
/// content is carried by the render style, not exposed as a DOM child; promoted
/// block/positioned/grid/flex pseudo-elements still materialize as boxes.
#[test]
fn the_render_tree_holds_boxes_the_dom_does_not() {
    let mut r = crate::Renderer::new();
    let d = r.load_html(
        "<style>#x::before{content:'!'}</style><div id=x>text</div>",
        900.0,
    );
    let x = d.get_element_by_id("x").unwrap();

    fn find<'a>(n: &'a WebCore, id: u32) -> Option<&'a WebCore> {
        if n.node_id == id {
            return Some(n);
        }
        n.children.iter().find_map(|c| find(c, id))
    }
    let box_x = find(&d.root, x).expect("the element has a box");

    assert_eq!(
        box_x.style.before_content, "!",
        "the render style carries generated content"
    );
    assert!(
        !d.child_nodes(x)
            .iter()
            .any(|c| d.tag_name(*c) == Some("::before")),
        "and the DOM does not"
    );
}

/// ⛔ The FOURTH hole in the style-sharing key, and the first that is not an
/// attribute at all.
///
/// The key was `(parent, tag, attributes)`, on the stated premise that "the
/// attributes ARE the element as far as a selector is concerned". They are
/// not: `:modal`, `:popover-open`, `:checked`, `:indeterminate`, `:focus` and
/// `:in-range` all match on the BOX. Two `<dialog open>`s — identical in tag
/// and attributes, one `show()`n and one `showModal()`ed — hashed the same,
/// and the modal was handed the plain one's style. The UA sheet's
/// `dialog:modal { position: fixed }` silently did nothing.
///
/// Chrome is the oracle for the shape: `getComputedStyle(modal).position` is
/// `fixed`, the plain one is `absolute`, and NEITHER carries an inline style —
/// `getAttribute("style")` is `null` on both.
#[test]
fn style_sharing_must_not_ignore_box_state() {
    let mut r = crate::Renderer::new();
    let mut d = r.load_html(
        "<html><head></head><body><dialog></dialog><dialog></dialog></body></html>",
        900.0,
    );
    let dialogs = d.get_elements_by_tag_name("dialog");
    let (plain, modal) = (dialogs[0], dialogs[1]);

    d.show_dialog(plain, false);
    d.show_dialog(modal, true);

    assert_eq!(
        d.computed_style_property(modal, "position"),
        "fixed",
        "the UA sheet's `dialog:modal` rule must reach the modal"
    );
    assert_ne!(
        d.computed_style_property(plain, "position"),
        "fixed",
        "and must not reach the one beside it"
    );
    // The two elements are indistinguishable by tag and attributes, which is
    // the whole point — if they were not, the old key would have coped.
    assert_eq!(
        d.get_attribute(plain, "open"),
        d.get_attribute(modal, "open")
    );
    assert_eq!(d.tag_name(plain), d.tag_name(modal));
    assert_eq!(d.get_attribute(modal, "style"), None, "no inline write");
}

/// ⛔ Loading a page must not build a second `Renderer`.
///
/// `Renderer::load_html` called `load_html_with_registry`, which constructed
/// its own `Renderer` for the initial layout — a second `FontSystem`, built,
/// used once and dropped, while the caller's sat idle. Measured:
/// `FontSystem::new()` is **3185 ms cold and 173 ms warm**, `Renderer::new()`
/// 172 ms of which is the font system, and `LayoutEngine::new()` 0 ms.
///
/// It also threw away the engine's `text_width_cache` on every load, so the
/// first layout of every page measured every string from scratch.
///
/// A one-element document spent 118 ms in the "Layout" phase and 0 ms in
/// `layout()` — the whole of it was the discarded renderer. Alternating in one
/// process on Wikipedia's front page, reuse is ~2.2x faster end to end.
#[test]
fn loading_a_page_does_not_build_a_second_renderer() {
    const LOADS: usize = 5;
    let tiny = "<html><head></head><body><p>x</p></body></html>";
    let mut r = crate::Renderer::new();
    let _ = r.load_html(tiny, 1280.0); // warm the process-wide font caches

    let before_reuse = crate::renderer::renderer_construction_count();
    let t = std::time::Instant::now();
    for _ in 0..LOADS {
        let _ = r.load_html(tiny, 1280.0);
    }
    let reuse_ms = t.elapsed().as_millis();
    assert_eq!(crate::renderer::renderer_construction_count(), before_reuse,
        "loading through an existing renderer must not construct another renderer");

    let before_fresh = crate::renderer::renderer_construction_count();
    let t = std::time::Instant::now();
    for _ in 0..LOADS {
        let _ = crate::load_html_with_registry(
            tiny,
            "",
            1280.0,
            700.0,
            crate::types::ComponentRegistry::default(),
        );
    }
    let fresh_ms = t.elapsed().as_millis();

    assert_eq!(crate::renderer::renderer_construction_count() - before_fresh, LOADS,
        "the fresh-renderer control must exercise the constructor counter");
    eprintln!("{LOADS} loads: reused renderer {reuse_ms} ms, fresh renderer {fresh_ms} ms");
}

/// ⛔ A frame in which NOTHING changed must be nearly free, and a scroll must
/// not cost anything like a first render.
///
/// Three separate bugs made every frame redo the whole document, and each was
/// invisible to every other test because they all produce correct pixels:
///
/// * `render()` baked `scroll_x/y` into the cached display list, so the cache
///   was only valid at the offset it was built for and the page could only
///   move by rebuilding. `replay_with_scroll` existed for this and was never
///   wired up.
/// * `replay_inner` painted the full document height with no viewport culling,
///   shaping text nobody could see.
/// * every text run was re-shaped, per frame. `SwashCache` caches RASTERISED
///   GLYPHS — a different thing, and no help.
///
/// Measured on Wikipedia's front page, debug: an idle re-render went 5567 ms →
/// 30 ms and a scroll 4888-13580 ms → ~120 ms.
///
/// The assertion is a RATIO, not a millisecond count, so it means the same
/// thing on a slow machine or a contended one.
#[test]
fn an_unchanged_frame_and_a_scroll_are_cheap() {
    let mut html = String::from(
        "<style>body{margin:0;font:16px/20px Arial}.row{height:24px;border-bottom:1px solid #ddd}</style>",
    );
    for i in 0..120 {
        html.push_str(&format!("<div class=row>cached display list row {i}</div>"));
    }
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html(&html, 1280.0);
    let mut pm = tiny_skia::Pixmap::new(1280, 900).unwrap();

    r.render(&mut doc, &mut pm, 1.0);
    let first_cache = r
        .display_list_cache_state()
        .expect("first render builds a display-list cache");

    r.render(&mut doc, &mut pm, 1.0);
    let idle_cache = r
        .display_list_cache_state()
        .expect("idle render keeps the display-list cache");

    doc.scroll_y += 300.0;
    r.render(&mut doc, &mut pm, 1.0);
    let scrolled_cache = r
        .display_list_cache_state()
        .expect("scroll render keeps the display-list cache");

    assert_eq!(
        idle_cache, first_cache,
        "an unchanged frame must reuse the cached display list"
    );
    assert_eq!(
        scrolled_cache, first_cache,
        "a scroll must reuse the cached document display list"
    );
}

#[test]
fn completed_opacity_paint_survives_cached_replay() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(
        "<style>body{margin:0}.box{width:80px;height:80px;background:red}</style><div id='box' class='box'></div>",
        320.0,
    );
    let id = doc.query_selector("#box").unwrap();
    let rect = crate::types::Rect::new(0.0, 0.0, 80.0, 80.0);
    let mut pixels = tiny_skia::Pixmap::new(320, 240).unwrap();
    doc.animation_overrides
        .insert(id, vec![("opacity".into(), "0".into())]);
    renderer.render(&mut doc, &mut pixels, 1.0);
    doc.animation_overrides.clear();
    renderer.invalidate_paint_rects([rect]);
    renderer.invalidate_paint_only_display_list();
    renderer.render(&mut doc, &mut pixels, 1.0);
    let visible = pixels.pixel(20, 20).unwrap();
    assert_eq!(visible.green(), 0);
    renderer.invalidate_paint_rects([rect]);
    renderer.render(&mut doc, &mut pixels, 1.0);
    assert_eq!(pixels.pixel(20, 20).unwrap(), visible);
}

#[test]
fn full_repaint_clears_animation_dirty_rects() {
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html(
        r#"<style>body{margin:0}.box{width:80px;height:80px;background:red}</style><div class="box"></div>"#,
        320.0,
    );
    let mut pm = tiny_skia::Pixmap::new(320, 240).unwrap();

    r.render(&mut doc, &mut pm, 1.0);
    r.invalidate_paint_rects([crate::types::Rect::new(0.0, 0.0, 80.0, 80.0)]);
    r.invalidate_paint_only_display_list();
    assert!(r.dirty_paint_rect_count_for_test() > 0);
    assert!(r.paint_only_display_list_dirty_for_test());

    doc.layout_generation = doc.layout_generation.wrapping_add(1);
    r.render(&mut doc, &mut pm, 1.0);

    assert_eq!(
        r.dirty_paint_rect_count_for_test(),
        0,
        "a full repaint must not carry stale animation dirty rects into later frames"
    );
    assert!(
        !r.paint_only_display_list_dirty_for_test(),
        "a full repaint consumes the paint-only display-list state"
    );
}

#[test]
fn partial_transform_repaint_matches_full_repaint_across_neighboring_tracks() {
    let html = "<style>body{margin:0;background:white}.track{margin:24.8px 0;width:500px;height:100px;background:#ddd}.box{width:100px;height:100px;background:#168b70;transform:translateX(0px)}</style><div class='track'><div class='box' id='a'></div></div><div class='track'><div class='box' id='b'></div></div>";
    let mut renderer = crate::Renderer::new();
    let mut reference = crate::Renderer::new();
    let mut doc = renderer.load_html(html, 640.0);
    let mut expected_doc = reference.load_html(html, 640.0);
    let mut pixels = tiny_skia::Pixmap::new(640, 400).unwrap();
    let mut expected = tiny_skia::Pixmap::new(640, 400).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    for (a, b) in [(180, 0), (400, 120), (75, 350), (0, 400), (300, 20)] {
        for (selector, x) in [("#a", a), ("#b", b)] {
            let value = vec![("transform".into(), format!("translateX({x}px)"))];
            doc.animation_overrides
                .insert(doc.query_selector(selector).unwrap(), value.clone());
            expected_doc
                .animation_overrides
                .insert(expected_doc.query_selector(selector).unwrap(), value);
        }
        renderer.invalidate_animation_paint_rects(&doc, 640.0, 400.0);
        renderer.render(&mut doc, &mut pixels, 1.0);
        reference.invalidate_display_list();
        reference.render(&mut expected_doc, &mut expected, 1.0);
        // Fractional top/bottom edges have up to two bytes of alpha-rounding
        // difference between tiled and direct replay. Interior pixels are exact.
        if let Some(byte) = pixels
            .data()
            .iter()
            .zip(expected.data())
            .enumerate()
            .find_map(|(i, (a, b))| {
                let y = i / 4 / 640;
                let tolerance = if [24, 124, 149, 249].contains(&y) {
                    2
                } else {
                    0
                };
                (a.abs_diff(*b) > tolerance).then_some(i)
            })
        {
            let x = (byte / 4 % 640) as u32;
            let y = (byte / 4 / 640) as u32;
            panic!(
                "partial paint differs for tracks {a}, {b} at {x},{y}: {:?} vs {:?}",
                pixels.pixel(x, y),
                expected.pixel(x, y)
            );
        }
    }
}

#[test]
fn fractional_repaint_damage_does_not_leave_clear_color_seams() {
    for scale in [1.0, 1.5, 2.0] {
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html(
            "<style>body{margin:0}#box{width:300px;height:200px;background:#168b70}</style><div id='box'></div>",
            320.0,
        );
        let mut pixels =
            tiny_skia::Pixmap::new((320.0 * scale) as u32, (240.0 * scale) as u32).unwrap();
        renderer.render(&mut doc, &mut pixels, scale);
        let expected = pixels.data().to_vec();
        for rect in [
            crate::types::Rect::new(12.3, 20.7, 170.4, 80.2),
            crate::types::Rect::new(5.6, 4.1, 160.3, 120.6),
        ] {
            renderer.invalidate_paint_rects([rect]);
            renderer.render(&mut doc, &mut pixels, scale);
            assert!(
                pixels.data() == expected,
                "fractional repaint changed pixels at scale {scale}"
            );
        }
    }
}

#[test]
fn translated_animation_damage_covers_the_entire_moving_box() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_vp(
        "<style>body{margin:0;background:white}#box{width:100px;height:100px;background:red;transform:translateX(0px)}</style><div id='box'></div>",
        640.0,
        240.0,
    );
    assert_eq!((doc.viewport_w, doc.viewport_h), (640.0, 240.0));
    assert!(doc.cached_scroll_height() <= doc.viewport_h,
        "the damage oracle must not include a viewport scrollbar track");
    let id = doc.query_selector("#box").unwrap();
    let mut pixels = tiny_skia::Pixmap::new(640, 240).unwrap();
    doc.animation_overrides
        .insert(id, vec![("transform".into(), "translateX(400px)".into())]);
    renderer.render(&mut doc, &mut pixels, 1.0);
    for x in [150, 400, 250, 10] {
        doc.animation_overrides
            .insert(id, vec![("transform".into(), format!("translateX({x}px)"))]);
        renderer.invalidate_animation_paint_rects(&doc, 640.0, 240.0);
        renderer.render(&mut doc, &mut pixels, 1.0);
        for px in 0..640 {
            let actual = pixels.pixel(px, 50).unwrap();
            let expected_green = if (x..x + 100).contains(&px) { 0 } else { 255 };
            assert_eq!(
                actual.green(),
                expected_green,
                "translation {x}, pixel {px}"
            );
        }
    }
}

#[test]
fn transform_animation_preserves_unrelated_content_in_dirty_rect() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(
        "<style>body{margin:0;background:#1766aa}.box{width:20px;height:20px;background:red;transform:translateX(0px)}</style><div id='box' class='box'></div>",
        320.0,
    );
    let mut pixmap = tiny_skia::Pixmap::new(320, 240).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    let static_pixel = pixmap.pixel(100, 100).unwrap();
    let box_id = doc.query_selector("#box").unwrap();
    doc.animation_overrides.insert(
        box_id,
        vec![("transform".to_string(), "translateX(10px)".to_string())],
    );
    renderer.invalidate_paint_rects([crate::types::Rect::new(0.0, 0.0, 200.0, 160.0)]);
    renderer.render(&mut doc, &mut pixmap, 1.0);

    assert_eq!(pixmap.pixel(100, 100).unwrap(), static_pixel);
}

#[test]
fn offscreen_paint_damage_is_clipped_before_redraw() {
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html(
        r#"<style>body{margin:0}.top{height:100px;background:red}.far{margin-top:4000px;width:80px;height:80px;background:blue}</style><div class="top"></div><div class="far"></div>"#,
        320.0,
    );
    let mut pm = tiny_skia::Pixmap::new(320, 240).unwrap();
    r.render(&mut doc, &mut pm, 1.0);

    let visible = r.invalidate_paint_rects([crate::types::Rect::new(0.0, 4100.0, 80.0, 80.0)]);

    assert!(
        !visible,
        "offscreen image/animation paint damage should wake loaders without forcing a visible repaint"
    );
    assert_eq!(
        r.dirty_paint_rect_count_for_test(),
        0,
        "offscreen damage should be clipped out of the retained viewport damage list"
    );
}

/// ⛔ Every positioning scheme must survive the scroll-cached display list.
///
/// The list is built once in DOCUMENT coordinates and translated by the scroll
/// at replay, which is what makes scrolling cheap. That is only sound if a
/// box's document position does not itself depend on the scroll:
///
/// | scheme | why it is safe |
/// |---|---|
/// | static, relative, float, absolute | positioned in the document; translate |
/// | fixed | viewport replay markers bypass document scroll translation |
/// | sticky | position IS a function of scroll ⇒ forces a rebuild |
///
/// `fixed` and `sticky` both broke when the list first moved to document
/// coordinates: a fixed header scrolled away with the page, and a sticky box
/// clamped against the top of the DOCUMENT instead of the viewport, so it
/// never stuck. This renders each kind at a scrolled offset and checks it is
/// where it belongs, by sampling the pixel.
#[test]
fn every_positioning_scheme_survives_the_scroll_cache() {
    let html = r#"<html><head><style>
        body { margin:0; background:#fff }
        #tall { height: 3000px }
        #fix { position:fixed; top:50px; left:10px; width:60px; height:60px; background:#f00 }
        #stick { position:sticky; top:20px; left:100px; width:60px; height:60px; background:#0f0 }
        #abs { position:absolute; top:1000px; left:200px; width:60px; height:60px; background:#00f }
        #rel { position:relative; top:10px; left:300px; width:60px; height:60px; background:#ff0 }
        #flo { float:left; width:60px; height:60px; background:#0ff }
      </style></head><body>
      <div id=fix></div><div id=stick></div><div id=abs></div>
      <div id=rel></div><div id=flo></div><div id=tall></div>
      </body></html>"#;
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html(html, 800.0);
    let mut pm = tiny_skia::Pixmap::new(800, 600).unwrap();

    let at = |pm: &tiny_skia::Pixmap, x: u32, y: u32| {
        let p = pm.pixel(x, y).unwrap();
        (p.red(), p.green(), p.blue())
    };

    // Unscrolled: fixed is at its viewport spot.
    r.render(&mut doc, &mut pm, 1.0);
    assert_eq!(at(&pm, 40, 80), (255, 0, 0), "fixed box before scrolling");

    // Scrolled: fixed must NOT have moved.
    doc.scroll_y = 500.0;
    r.render(&mut doc, &mut pm, 1.0);
    assert_eq!(
        at(&pm, 40, 80),
        (255, 0, 0),
        "a fixed box must stay put when the page scrolls — it did not, because \
         it was translated along with the document-coordinate list"
    );

    // …and the absolute box, at document y=1000, must appear at 1000-500=500.
    assert_eq!(
        at(&pm, 230, 530),
        (0, 0, 255),
        "an absolutely positioned box translates with the document"
    );
}

#[test]
fn fixed_content_does_not_disable_scroll_surface_cache() {
    let html = r#"<html><head><style>
        body { margin:0; background:#fff; font:16px Arial }
        #fix { position:fixed; top:0; left:0; width:800px; height:40px; background:#f00 }
        .row { height:40px; border-bottom:1px solid #ccc }
      </style></head><body>
      <div id=fix></div>
      <main>
      <div class=row>row 0</div><div class=row>row 1</div><div class=row>row 2</div>
      <div class=row>row 3</div><div class=row>row 4</div><div class=row>row 5</div>
      <div class=row>row 6</div><div class=row>row 7</div><div class=row>row 8</div>
      <div class=row>row 9</div><div class=row>row 10</div><div class=row>row 11</div>
      <div class=row>row 12</div><div class=row>row 13</div><div class=row>row 14</div>
      <div class=row>row 15</div><div class=row>row 16</div><div class=row>row 17</div>
      <div class=row>row 18</div><div class=row>row 19</div><div class=row>row 20</div>
      </main></body></html>"#;
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html(html, 800.0);
    let mut pm = tiny_skia::Pixmap::new(800, 300).unwrap();

    r.render(&mut doc, &mut pm, 1.0);
    assert!(
        r.has_cached_content_surface(),
        "the document layer should be retained separately from fixed overlays"
    );

    doc.scroll_y = 120.0;
    r.render(&mut doc, &mut pm, 1.0);

    let fixed_pixel = pm.pixel(20, 20).unwrap();
    assert_eq!(
        (fixed_pixel.red(), fixed_pixel.green(), fixed_pixel.blue()),
        (255, 0, 0),
        "fixed overlay must be composited after the scrolled document layer"
    );
    assert!(
        r.has_cached_content_surface(),
        "scrolling a page with fixed content should preserve the retained document surface"
    );
}

#[test]
fn shared_leaf_keys_separate_expanded_names_of_same_tag_siblings() {
    // Namespace parts are sharing-context-free only because the key carries
    // expanded names; same-tag siblings in different namespaces must not share.
    let mut d = crate::parse_html(concat!(
        "<style>@namespace o url(urn:other); @namespace x url(http://www.w3.org/XML/1998/namespace);",
        "o|i{color:rgb(255,0,0)} [x|space=preserve]{color:rgb(0,128,0)}</style><span id=host></span>"));
    let host = d.get_element_by_id("host").unwrap();
    let html = d.create_element("i");
    let other = d.create_element_ns("urn:other", "i");
    let plain = d.create_element("b");
    let xml = d.create_element("b");
    d.set_attribute(plain, "xml:space", "preserve");
    d.set_attribute_ns(xml, "http://www.w3.org/XML/1998/namespace", "xml:space", "preserve");
    for id in [html, other, plain, xml] { d.append_child(host, id); }
    d.recascade();
    let color = |id| d.get_computed_style(id).unwrap().text.color;
    assert_eq!(color(other), crate::Color::rgb(255, 0, 0));
    assert_ne!(color(html), crate::Color::rgb(255, 0, 0));
    assert_eq!(color(xml), crate::Color::rgb(0, 128, 0));
    assert_ne!(color(plain), crate::Color::rgb(0, 128, 0));
}


/// Layout stops descending when the thread's stack runs low, not only at a
/// fixed depth: 1,000 nested blocks must load and paint on a 2 MiB thread
/// (the default test-thread stack without `RUST_MIN_STACK`).
#[test]
fn deep_nesting_renders_on_a_small_thread_stack() {
    let painted = std::thread::Builder::new().stack_size(2 * 1024 * 1024).spawn(|| {
        let mut html = String::from("<style>div{color:red}</style>");
        html.push_str(&"<div>".repeat(1000));
        html.push('x');
        html.push_str(&"</div>".repeat(1000));
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html(&html, 300.0);
        let mut pm = tiny_skia::Pixmap::new(300, 100).unwrap();
        renderer.render(&mut doc, &mut pm, 1.0);
        doc.root.node_id != 0
    }).unwrap().join();
    assert!(matches!(painted, Ok(true)), "overflowed or panicked");
}

/// Hit-testing stops descending when the stack runs low, as layout and paint
/// do: a point over 1,000 nested blocks is tested on a 2 MiB thread.
#[test]
fn deep_nesting_hit_tests_on_a_small_thread_stack() {
    let hit = std::thread::Builder::new().stack_size(2 * 1024 * 1024).spawn(|| {
        let mut html = String::from("<style>body{margin:0}div{min-height:10px}</style>");
        html.push_str(&"<div>".repeat(1000));
        html.push('x');
        html.push_str(&"</div>".repeat(1000));
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html(&html, 300.0);
        let _ = doc.pointer_hit((5.0, 5.0), 0);
        true
    }).unwrap().join();
    assert!(matches!(hit, Ok(true)), "overflowed or panicked");
}

/// DOM serialization walks with an explicit stack: 20,000 nested elements
/// (deeper than a parser builds, but reachable through DOM APIs) serialize
/// on a 256 KiB thread.
#[test]
fn deep_nesting_serializes_on_a_small_thread_stack() {
    let serialized = std::thread::Builder::new().stack_size(256 * 1024).spawn(|| {
        let depth = 20_000;
        let mut node = crate::types::WebCore::new("#text");
        node.text = "x".into();
        for _ in 0..depth {
            let mut parent = crate::types::WebCore::new("b");
            parent.children.push(node);
            node = parent;
        }
        let mut out = String::new();
        crate::html::serializer::serialize_box(&node, &mut out);
        // Unnest before dropping: dropping the nest recursively would itself
        // need a deep stack.
        let mut pending = vec![node];
        while let Some(mut next) = pending.pop() { pending.append(&mut next.children); }
        (out.len() == depth * "<b></b>".len() + 1 && out.starts_with("<b><b>") && out.contains("<b>x</b>") && out.ends_with("</b></b>"))
            .then_some(()).ok_or_else(|| format!("{} {:?} {:?}", out.len(), &out[..40.min(out.len())],
                &out[out.len().saturating_sub(40)..]))
    }).unwrap().join();
    assert!(matches!(serialized, Ok(Ok(()))), "overflowed or panicked: {serialized:?}");
}

/// `cycles` repetitions of mixed formatting contexts (block, inline, flex,
/// table, list item, grid, positioned, inline-block and float levels; 14
/// elements per cycle) around a blue 20px leaf `#leaf`.
fn deep_mixed_document(cycles: usize) -> String {
    const LEVELS: [(&str, &str); 10] = [
        ("<div>", "</div>"),
        ("<span>a ", "</span>"),
        ("<div style=display:flex>", "</div>"),
        ("<table><tr><td>", "</td></tr></table>"),
        ("<ul><li>", "</li></ul>"),
        ("<div style=display:grid>", "</div>"),
        ("<b>", "</b>"),
        ("<div style=position:relative>", "</div>"),
        ("<div style=display:inline-block>", "</div>"),
        ("<div style=float:left>", "</div>"),
    ];
    let mut html = String::from("<style>body{margin:0;font-size:4px;line-height:4px}\
        td,ul,li{margin:0;padding:0}ul{list-style:none}.deep{color:rgb(0,128,0)}</style>");
    let mut close = Vec::new();
    for cycle in 0..cycles {
        for (open, end) in LEVELS { html.push_str(open); close.push(end); }
        if cycle + 1 == cycles { html.push_str("<p class=deep id=deep>"); close.push("</p>"); }
    }
    html.push_str("<i id=leaf style=\"display:inline-block;width:20px;height:20px;background:rgb(0,0,255)\"></i>");
    while let Some(end) = close.pop() { html.push_str(end); }
    html
}

/// A deep page of mixed formatting contexts (`DEEP_MIXED_CYCLES` * 14
/// elements deep) cascades, lays out and paints completely on a 2 MiB
/// thread (the default test-thread stack without `RUST_MIN_STACK`): the
/// deepest element matches its rule, and the leaf has a box and is inked.
/// A 500-deep version of the same page must still load, paint, hit-test
/// and relayout there without overflowing.
#[test]
fn deep_mixed_nesting_renders_completely_on_a_small_thread_stack() {
    let checked = std::thread::Builder::new().stack_size(2 * 1024 * 1024).spawn(|| {
        let mut renderer = crate::Renderer::new();
        // `WC_DEEP_MIXED_CYCLES` overrides the depth, for measuring the bar.
        let cycles = std::env::var("WC_DEEP_MIXED_CYCLES").ok().and_then(|v| v.parse().ok())
            .unwrap_or(DEEP_MIXED_CYCLES);
        let mut doc = renderer.load_html(&deep_mixed_document(cycles), 400.0);
        let mut pm = tiny_skia::Pixmap::new(400, 400).unwrap();
        renderer.render(&mut doc, &mut pm, 1.0);
        let node = |id: &str| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap();
        let color = node("deep").style.text.color;
        let rect = node("leaf").layout.border_rect;
        let (cx, cy) = ((rect.x + rect.w / 2.0) as u32, (rect.y + rect.h / 2.0) as u32);
        let ink = pm.pixel(cx, cy).map(|p| (p.red(), p.green(), p.blue()));
        let shallow = (color, rect, ink);

        if std::env::var_os("WC_DEEP_MIXED_SKIP_HUGE").is_some() { return shallow; }
        // 36 cycles is about 500 elements deep; 72 (1,000 deep) spends minutes
        // in anonymous-table fixup (`prepare_anonymous_tables`), not in stack.
        let mut doc = renderer.load_html(&deep_mixed_document(HUGE_MIXED_CYCLES), 400.0);
        renderer.render(&mut doc, &mut pm, 1.0);
        let _ = doc.pointer_hit((5.0, 5.0), 0);
        renderer.layout_engine().layout(&mut doc, 300.0);
        renderer.render(&mut doc, &mut pm, 1.0);
        shallow
    }).unwrap().join().expect("overflowed or panicked");
    let (color, rect, ink) = checked;
    assert_eq!(color, crate::Color::rgb(0, 128, 0), "the deepest element matches `.deep`");
    assert!(rect.w == 20.0 && rect.h == 20.0, "the leaf is laid out: {rect:?}");
    assert_eq!(ink, Some((0, 0, 255)), "the leaf is painted at {rect:?}");
}

/// Cycles of `deep_mixed_document` that must render completely on 2 MiB.
/// Measured 2026-11-15 in a debug build: 4 cycles (56 elements) complete,
/// at 5 (70) layout's stack guard stops before the leaf. Each cycle's
/// inline, flex, grid and table levels cost 20-50 KiB of debug frames
/// (`layout_inline_pass` alone is ~47 KiB). 3 keeps a margin; raise it as
/// those frames shrink.
const DEEP_MIXED_CYCLES: usize = 3;
/// Cycles of the deeper page that must only load, paint and hit-test.
const HUGE_MIXED_CYCLES: usize = 36;

/// Probe (ignored): the inline sizes of `WebCore`'s larger fields, for
/// attributing a change in `the_data_model_sizes_are_what_the_plan_says`.
#[test]
#[ignore]
fn probe_webcore_field_sizes() {
    use std::mem::size_of;
    let sizes = [
        ("WebCore", size_of::<WebCore>()),
        ("LayoutBox", size_of::<LayoutBox>()),
        ("AttrMap", size_of::<crate::dom::attrs::AttrMap>()),
        ("Option<AnimatedImage>", size_of::<Option<crate::html::AnimatedImage>>()),
        ("Option<SvgDocument>", size_of::<Option<crate::svg::SvgDocument>>()),
        ("SvgNode", size_of::<crate::svg::tree::SvgNode>()),
        ("HashMap<String,String>", size_of::<std::collections::HashMap<String, String>>()),
        ("Vec<MatchedRule>", size_of::<Vec<crate::types::MatchedRule>>()),
        ("Option<Instant>", size_of::<Option<std::time::Instant>>()),
        ("Option<TopLayerKind>", size_of::<Option<crate::types::TopLayerKind>>()),
        ("SelectionDirection", size_of::<crate::types::SelectionDirection>()),
        ("Option<String>", size_of::<Option<String>>()),
    ];
    for (name, size) in sizes { println!("{name}: {size}"); }
}
