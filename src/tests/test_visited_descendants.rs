//! Descendants of a visited link (selectors-4 §9.1; row "Two-cascade
//! `:visited` model"). The normal style, the one CSSOM and layout read,
//! sees every link unvisited, the link's ancestors-of-subject role included
//! (Chrome 156: `a:visited span { padding-left }` never applies and
//! `a:link b` always does). Paint alone uses the visited variants: the
//! link's own, and those `cascade.rs` builds for elements inside links
//! (`a:visited > .c`). Block boxes inside a visited link paint the visited
//! colours they inherit, `currentcolor` borders included, and so does a
//! positioned box painted from its stacking context.

const BASE: &str = "http://example.test/page.html";

fn pixel_count(pixmap: &tiny_skia::Pixmap, x0: u32, x1: u32, y0: u32, y1: u32, rgb: (u8, u8, u8)) -> usize {
    let mut n = 0;
    for y in y0..y1 { for x in x0..x1 {
        let p = pixmap.pixel(x, y).unwrap().demultiply();
        n += usize::from((p.red(), p.green(), p.blue()) == rgb);
    } }
    n
}

#[test]
fn visited_rules_through_a_combinator_never_reach_cssom_or_layout() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_with_base(r##"<!doctype html><style>
        body { margin: 0; font: 20px/20px sans-serif; }
        a { color: rgb(255, 0, 0); }
        a:visited { color: rgb(0, 128, 0); }
        a:visited span { color: rgb(0, 0, 255); padding-left: 50px; display: inline-block; }
        a:link b { color: rgb(1, 2, 3); }
        a:visited + p { color: rgb(4, 5, 6); margin-left: 30px; }
        a:visited > div > span { color: rgb(7, 8, 9); font-size: 40px; }
        </style><a id=l href=""><span id=s>x</span><div><span id=deep>y</span></div><b id=b>b</b></a><p id=p>p</p>"##,
        BASE, 400.0, 200.0);
    let mut pixmap = tiny_skia::Pixmap::new(400, 200).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    let id = |doc: &crate::types::Document, name: &str| doc.get_element_by_id(name).unwrap();
    let (s, deep, b, p, l) = (id(&doc, "s"), id(&doc, "deep"), id(&doc, "b"), id(&doc, "p"), id(&doc, "l"));
    assert_eq!(doc.computed_style_property(l, "color"), "rgb(255, 0, 0)");
    assert_eq!(doc.computed_style_property(s, "color"), "rgb(255, 0, 0)", "a:visited span is not in CSSOM");
    assert_eq!(doc.computed_style_property(s, "padding-left"), "0px", "a:visited span never lays out");
    assert_eq!(doc.computed_style_property(b, "color"), "rgb(1, 2, 3)", "a:link b matches the normal style");
    assert_eq!(doc.computed_style_property(p, "color"), "rgb(0, 0, 0)", "a:visited + p is not in CSSOM");
    assert_eq!(doc.computed_style_property(p, "margin-left"), "0px", "a:visited + p never lays out");
    assert_eq!(doc.computed_style_property(deep, "font-size"), "20px", "a:visited > div > span never lays out");
    assert_eq!(doc.computed_style_property(deep, "color"), "rgb(255, 0, 0)");
    // The DOM query sees the normal style too.
    assert!(doc.query_selector_all("a:visited span").is_empty());
}

#[test]
fn an_element_inside_a_link_gets_a_colour_variant_for_link_state_rules() {
    let doc = crate::tests::harness::parse_and_layout(r##"<style>
        a:link > .c { color: rgb(0, 0, 255); }
        a:visited > .c { color: rgb(135, 206, 235); padding-left: 40px; }
        </style><a href="unvisited"><span class=c id=c>c</span><span id=plain>p</span></a><span id=out>o</span>"##, 400.0);
    let by_id = |id: &str| crate::tests::harness::find_box(&doc.root,
        &|b| b.attributes.get("id").is_some_and(|value| value == id)).unwrap();
    let c = by_id("c");
    assert_eq!(c.style.text.color, crate::types::Color::rgb(0, 0, 255), "normal style: the link is unvisited");
    let variant = c.style.visited_style.as_deref().expect("a variant for `a:visited > .c`");
    assert_eq!(variant.text.color, crate::types::Color::rgb(135, 206, 235));
    assert_eq!(variant.spacing.padding_left, c.style.spacing.padding_left, "the variant changes colours only");
    assert!(by_id("plain").style.visited_style.is_none(), "no link-state rule, no variant");
    assert!(by_id("out").style.visited_style.is_none(), "outside a link, no variant");
}

#[test]
fn boxes_inside_a_visited_link_paint_its_visited_colours() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_with_base(r##"<!doctype html><style>
        body { margin: 0; background: white; }
        a { color: rgb(255, 0, 0); text-decoration: none; }
        a:visited { color: rgb(0, 128, 0); }
        div { border: 10px solid; width: 40px; height: 40px; margin: 0 0 10px; font: 40px/40px sans-serif; }
        a:link > .c { color: rgb(0, 0, 255); }
        a:visited > .c { color: rgb(255, 0, 255); }
        </style><a href=""><div>M</div><div style="position: absolute; left: 100px; top: 0">M</div>
        <div class=c>M</div></a>
        <a href="other.html"><div style="position: absolute; left: 200px; top: 0">M</div></a>"##,
        BASE, 400.0, 200.0);
    let mut pixmap = tiny_skia::Pixmap::new(400, 200).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    let green = (0, 128, 0);
    // The in-flow block: currentcolor border and text in the visited colour.
    assert!(pixel_count(&pixmap, 0, 60, 0, 60, green) > 1000, "block border paints visited green");
    assert_eq!(pixel_count(&pixmap, 0, 60, 0, 60, (255, 0, 0)), 0, "no unvisited red in the block");
    // The positioned block, painted from the root stacking context.
    assert!(pixel_count(&pixmap, 100, 160, 0, 60, green) > 1000, "positioned block paints visited green");
    assert_eq!(pixel_count(&pixmap, 100, 160, 0, 60, (255, 0, 0)), 0);
    // `a:visited > .c` paints at paint time while CSSOM reads `a:link > .c`.
    assert!(pixel_count(&pixmap, 0, 60, 60, 120, (255, 0, 255)) > 1000, "the descendant variant paints");
    assert_eq!(pixel_count(&pixmap, 0, 60, 60, 120, (0, 0, 255)), 0);
    let c = doc.query_selector_all(".c")[0];
    assert_eq!(doc.computed_style_property(c, "color"), "rgb(0, 0, 255)");
    // An unvisited link's block keeps its normal colours.
    assert!(pixel_count(&pixmap, 200, 260, 0, 60, (255, 0, 0)) > 1000, "unvisited link's block stays red");
    assert_eq!(pixel_count(&pixmap, 200, 260, 0, 60, green), 0);
}

/// selectors-4 §9.1: a link's visited variant changes the visited-safe
/// colours only. `a:visited { outline; padding-left; box-shadow }` paints
/// none of them (Chrome), while its colour still applies.
#[test]
fn a_visited_rule_changes_only_the_visited_safe_colours() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_with_base(r##"<!doctype html><style>
        body { margin: 0; background: white; font: 40px/50px sans-serif; }
        a { color: rgb(255, 0, 0); text-decoration: none; display: inline-block; margin: 20px; }
        a:visited { color: rgb(0, 128, 0); outline: 8px solid rgb(0, 0, 255); padding-left: 40px;
            box-shadow: 0 0 0 12px rgb(255, 0, 255); }
        </style><a id=l href="">MM</a>"##, BASE, 400.0, 200.0);
    let link = crate::tests::harness::find_box(&doc.root,
        &|b| b.attributes.get("id").is_some_and(|value| value == "l")).unwrap();
    let variant = link.style.visited_style.as_deref().expect("visited variant");
    assert_eq!(variant.text.color, crate::types::Color::rgb(0, 128, 0), "the colour applies");
    assert_eq!(variant.spacing.padding_left, link.style.spacing.padding_left, "no visited padding");
    assert_eq!(variant.effects.box_shadow.len(), link.style.effects.box_shadow.len(), "no visited box-shadow");
    let mut pixmap = tiny_skia::Pixmap::new(400, 200).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    assert!(pixel_count(&pixmap, 0, 400, 0, 200, (0, 128, 0)) > 50, "visited text paints green");
    assert_eq!(pixel_count(&pixmap, 0, 400, 0, 200, (0, 0, 255)), 0, "no visited outline");
    assert_eq!(pixel_count(&pixmap, 0, 400, 0, 200, (255, 0, 255)), 0, "no visited box-shadow");
}

/// selectors-4 §9.1 for highlights below a link: `a:link span::selection`
/// and an inherited `a:link::selection` are rolled back in the visited
/// variants of the link's descendants (WPT `selection-link-002` one level
/// down), while getComputedStyle keeps reading the unvisited values.
#[test]
fn link_selection_rules_roll_back_in_a_visited_links_descendants() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_with_base(r##"<!doctype html><style>
        a:link span::selection { color: rgb(0, 128, 0); background-color: rgb(0, 0, 255); }
        a:link::selection { background-color: rgb(255, 255, 0); }
        </style><a id=l href=""><span id=s>vv</span><b id=b>bb<i id=i>ii</i></b></a><span id=out>o</span>"##,
        BASE, 400.0, 200.0);
    let id = |doc: &crate::types::Document, name: &str| doc.get_element_by_id(name).unwrap();
    let (s, b, i) = (id(&doc, "s"), id(&doc, "b"), id(&doc, "i"));
    // Privacy: CSSOM reads the unvisited highlight, whatever the history.
    assert_eq!(doc.computed_style_pseudo_property(s, "::selection", "background-color"), "rgb(0, 0, 255)");
    assert_eq!(doc.computed_style_pseudo_property(s, "::selection", "color"), "rgb(0, 128, 0)");
    assert_eq!(doc.computed_style_pseudo_property(b, "::selection", "background-color"), "rgb(255, 255, 0)");
    assert_eq!(doc.computed_style_pseudo_property(i, "::selection", "background-color"), "rgb(255, 255, 0)");
    let selection_bg = |doc: &crate::types::Document, node: u32| {
        let node = doc.get_box_by_id(node).unwrap();
        let visited = node.style.visited_style.as_deref().expect("a visited variant");
        visited.selection_style.as_ref().map(|style| style.background.background_color)
    };
    for (name, node) in [("s", s), ("b", b), ("i", i)] {
        let bg = selection_bg(&doc, node).expect("a visited selection");
        assert_ne!(bg, crate::types::Color::rgb(0, 0, 255), "{name}: a:link span::selection rolled back");
        assert_ne!(bg, crate::types::Color::rgb(255, 255, 0), "{name}: a:link::selection not inherited");
    }
    assert!(doc.get_box_by_id(id(&doc, "out")).unwrap().style.visited_style.is_none(), "outside a link, no variant");
}

#[test]
fn a_visited_links_descendants_paint_the_visited_selection() {
    let page = |href: &str| format!(r##"<!doctype html><style>
        body {{ margin: 0; font: 40px/40px sans-serif; background: white; }}
        a {{ text-decoration: none; color: black; }}
        a:link span::selection {{ background-color: rgb(0, 0, 255); }}
        </style><a id=l href="{href}"><span>MMMM</span></a>"##);
    let blue = |href: &str| {
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html_with_base(&page(href), BASE, 400.0, 100.0);
        let link = doc.get_element_by_id("l").unwrap();
        let range = doc.create_range();
        assert!(doc.range_select_node_contents(range, link));
        doc.selection_add_range(range);
        let mut pixmap = tiny_skia::Pixmap::new(400, 100).unwrap();
        renderer.render(&mut doc, &mut pixmap, 1.0);
        pixel_count(&pixmap, 0, 400, 0, 40, (0, 0, 255))
    };
    assert!(blue("other.html") > 500, "an unvisited link's span selection is blue");
    assert_eq!(blue(""), 0, "a visited link's span selection drops a:link span::selection");
}
