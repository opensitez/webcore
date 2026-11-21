//! css-syntax-3 §4: only U+0009, U+000A, U+000C, U+000D and U+0020 are
//! whitespace. The per-property keyword splitters use the shared component
//! scanner, so a no-break space stays inside its identifier (and makes the
//! value invalid) instead of separating two keywords, and balanced functions
//! stay one component.

use crate::css::property_defs::{parse_background_clip_value, parse_ruby_position};

#[test]
fn keyword_splitters_treat_only_css_whitespace_as_separators() {
    assert_eq!(parse_ruby_position("over alternate").as_deref(), Some("alternate"));
    assert_eq!(parse_ruby_position("over\talternate").as_deref(), Some("alternate"));
    assert_eq!(parse_ruby_position("over\u{a0}alternate"), None, "U+00A0 is not CSS whitespace");
    assert_eq!(parse_ruby_position("over\u{3000}alternate"), None, "U+3000 is not CSS whitespace");
    assert!(parse_background_clip_value("border-area text").is_some());
    assert!(parse_background_clip_value("border-area\u{a0}text").is_none());

    let html = "<div id=a style='scroll-snap-type: y mandatory'>a</div>\
        <div id=b style='scroll-snap-type: y\u{a0}mandatory'>b</div>";
    let doc = crate::tests::harness::parse_and_layout(html, 800.0);
    let snap = |id: &str| crate::tests::harness::find_box(&doc.root,
        &|node| node.attributes.get("id").is_some_and(|value| value == id)).unwrap().style.scroll_snap_type;
    assert_eq!((snap("a").axis, snap("a").mandatory), (crate::types::ScrollSnapAxis::Y, true));
    assert_ne!(snap("b").axis, crate::types::ScrollSnapAxis::Y, "one identifier, not `y mandatory`");
}
