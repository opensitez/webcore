//! Container-query re-cascade fixed point (css-conditional-5 §6, css-contain-3
//! §4): inherited-style interaction, size-query → style-query chains across
//! passes, mutation in both directions, and termination of a scrollbar cycle.

use crate::types::{Color, Document};

fn layout(html: &str) -> (Document, crate::layout::LayoutEngine) {
    let mut doc = crate::html::parse_html(html);
    let mut engine = crate::layout::LayoutEngine::new();
    engine.layout(&mut doc, 800.0);
    (doc, engine)
}

fn node<'a>(doc: &'a Document, id: &str) -> &'a crate::types::WebCore {
    doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap()
}

const INHERITED: &str = r#"<style>body{margin:0}
  .outer{container-type:inline-size;width:250px}
  .mid{color:blue;font-size:10px}
  @container (min-width:200px){ .mid{color:red;font-size:30px} }
  #deep{width:2em;height:1px}
</style><div id=outer class=outer><div id=mid class=mid><span id=leaf>x</span><div id=deep></div></div></div>"#;

#[test]
fn container_rule_inherited_values_reach_unmatched_descendants_and_restore() {
    let (mut doc, mut engine) = layout(INHERITED);
    for (width, color, font_px, deep_w) in
        [("250px", Color::rgb(255, 0, 0), 30.0, 60.0), ("100px", Color::rgb(0, 0, 255), 10.0, 20.0),
         ("250px", Color::rgb(255, 0, 0), 30.0, 60.0)]
    {
        let outer = doc.get_element_by_id("outer").unwrap();
        doc.set_style_property(outer, "width", width);
        engine.layout(&mut doc, 800.0);
        let leaf = node(&doc, "leaf");
        assert_eq!(leaf.style.text.color, color, "{width}: unmatched text inherits the query colour");
        assert_eq!(leaf.style.font_size_px(16.0, 16.0), font_px, "{width}: inherited font size");
        let deep = node(&doc, "deep");
        assert!((deep.layout.border_rect.w - deep_w).abs() < 0.5,
            "{width}: em width follows the inherited query font size, got {}", deep.layout.border_rect.w);
    }
}

const CHAIN: &str = r#"<style>body{margin:0}
  .outer{container-type:inline-size;width:400px}
  .mid{container-type:inline-size;width:100px}
  .inner{--theme:light}
  .leaf{color:red}
  @container (min-width:300px){ .mid{width:250px} }
  @container (min-width:200px){ .inner{--theme:dark} }
  @container style(--theme: dark){ .leaf{color:green} }
</style><div id=outer class=outer><div id=mid class=mid><div id=inner class=inner>
  <div id=leaf class=leaf>x</div></div></div></div>"#;

#[test]
fn size_query_resizes_a_container_whose_custom_property_feeds_a_style_query() {
    // Pass 1 widens .mid; pass 2 sees it and sets --theme; the style query
    // on the leaf (whose nearest style container is .inner) then matches.
    let (mut doc, mut engine) = layout(CHAIN);
    assert!((node(&doc, "mid").layout.border_rect.w - 250.0).abs() < 0.5);
    assert_eq!(node(&doc, "leaf").style.text.color, Color::rgb(0, 128, 0));
    let outer = doc.get_element_by_id("outer").unwrap();
    doc.set_style_property(outer, "width", "200px");
    engine.layout(&mut doc, 800.0);
    assert!((node(&doc, "mid").layout.border_rect.w - 100.0).abs() < 0.5);
    assert_eq!(node(&doc, "leaf").style.text.color, Color::rgb(255, 0, 0),
        "the chain unwinds: --theme returns to light");
    doc.set_style_property(outer, "width", "400px");
    engine.layout(&mut doc, 800.0);
    assert_eq!(node(&doc, "leaf").style.text.color, Color::rgb(0, 128, 0), "and settles again");
}

const CYCLE: &str = r#"<style>body{margin:0}
  .scroller{overflow-y:auto;height:100px;width:216px}
  .c{container-type:inline-size}
  .tall{height:20px}
  @container (min-width:210px){ .tall{height:500px} }
</style><div class=scroller id=s><div class=c id=c><div class=tall id=t></div></div></div>"#;

#[test]
fn scrollbar_feedback_cycle_terminates_deterministically() {
    // A matching query makes the content overflow; the scrollbar narrows the
    // container below the query, which unmatches it, which removes the
    // scrollbar. The bounded loop must stop, and laying out again must not
    // flip the result.
    // Precondition: the fixture really is a cycle in this engine. Overflowing
    // content reserves a scrollbar gutter that narrows the container below
    // the query; short content leaves it above.
    for (height, matches) in [("500px", false), ("20px", true)] {
        let fixed = CYCLE.replace("@container (min-width:210px){ .tall{height:500px} }", "")
            .replace(".tall{height:20px}", &format!(".tall{{height:{height}}}"));
        let (doc, _) = layout(&fixed);
        let width = node(&doc, "c").layout.border_rect.w;
        assert_eq!(width >= 210.0, matches, "{height}: container width {width}");
    }
    let (mut doc, mut engine) = layout(CYCLE);
    let first = (node(&doc, "t").layout.border_rect.h, node(&doc, "c").layout.border_rect.w);
    let scroller = doc.get_element_by_id("s").unwrap();
    for color in ["black", "navy", "black"] {
        // A paint-only restyle reruns the cascade and settlement.
        doc.set_style_property(scroller, "color", color);
        engine.layout(&mut doc, 800.0);
        let again = (node(&doc, "t").layout.border_rect.h, node(&doc, "c").layout.border_rect.w);
        assert_eq!(again, first, "relayout of an unchanged document is stable");
    }
    assert!([20.0, 500.0].contains(&first.0), "the target holds one of the two rule results: {first:?}");
}
