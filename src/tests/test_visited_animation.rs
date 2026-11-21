//! A CSS animation reaches a visited link's variant below the variant's own
//! `!important` declarations (css-cascade-5 §6.1; WPT css-animations
//! `animation-important-002`), and the variant never leaks through
//! readback (selectors-4 §9.1). Row 19522.
use crate::tests::harness::{find_box, parse_and_layout};
use crate::types::{Color, Document, WebCore};
use std::time::Duration;

fn by_id<'a>(doc: &'a Document, id: &str) -> &'a WebCore {
    find_box(&doc.root, &|b| b.attributes.get("id").is_some_and(|value| value == id)).unwrap()
}

const PAGE: &str = r##"<style>
    @keyframes k { from { background-color: rgb(0, 100, 0); color: rgb(100, 0, 0); }
                   to { background-color: rgb(0, 200, 0); color: rgb(200, 0, 0); } }
    a { animation: k 1000s steps(2, end) -500s; }
    a:visited { color: white !important; }
</style><a id=u href="#unvisited">Unvisited</a> <a id=v href="">Visited</a>"##;

#[test]
fn animations_reach_the_visited_variant_below_its_important_declarations() {
    let mut doc = parse_and_layout(PAGE, 800.0);
    let start = doc.active_animations[0].start_time;
    doc.tick_animations(start + Duration::from_millis(1000));
    let restore = crate::css::apply_animation_overrides_scoped(&mut doc.root, &doc.animation_overrides.clone());
    let v = by_id(&doc, "v");
    let visited = v.style.visited_style.as_deref().expect("visited variant");
    assert_eq!(visited.background.background_color, Color::rgb(0, 150, 0), "the animation reaches the variant");
    assert_eq!(visited.text.color, Color::WHITE, "the variant's !important colour outranks the animation");
    assert_eq!(v.style.text.color, Color::rgb(150, 0, 0), "the link's own style animates");
    crate::css::restore_animation_overrides(&mut doc.root, restore);
    let visited = by_id(&doc, "v").style.visited_style.as_deref().unwrap();
    assert_eq!(visited.background.background_color, Color::TRANSPARENT, "restoring brings the variant back");
}

#[test]
fn computed_style_of_an_animated_visited_link_reads_the_unvisited_style() {
    let mut doc = parse_and_layout(PAGE, 800.0);
    let start = doc.active_animations[0].start_time;
    doc.tick_animations(start + Duration::from_millis(1000));
    let v = by_id(&doc, "v").node_id;
    assert_eq!(doc.computed_style_property_current(v, "color"), "rgb(150, 0, 0)", "never the visited white");
    assert_eq!(doc.computed_style_property_current(v, "background-color"), "rgb(0, 150, 0)");
}

/// HTML §15.3.4: `:link` #0000ee, `:visited` #551a8b.
#[test]
fn ua_link_colours_follow_html() {
    let doc = parse_and_layout(r##"<a id=u href="#x">u</a><a id=v href="">v</a><a id=n>n</a>"##, 800.0);
    assert_eq!(by_id(&doc, "u").style.text.color, Color::rgb(0, 0, 238));
    assert_eq!(by_id(&doc, "v").style.text.color, Color::rgb(0, 0, 238), "the normal style is unvisited");
    let visited = by_id(&doc, "v").style.visited_style.as_deref().expect("visited variant");
    assert_eq!(visited.text.color, Color::rgb(0x55, 0x1a, 0x8b));
    assert_eq!(by_id(&doc, "n").style.text.color, Color::BLACK, "no href: not a link");
}
