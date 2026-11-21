//! css-images-3 §3.2 radial gradients: computed-value serialization through
//! `getComputedStyle`, matching Chrome 154 (`$S/p3d/rg.html`).

use crate::html::parse_html;
use crate::layout::LayoutEngine;

#[test]
fn radial_gradients_serialize_computed_values_like_chrome() {
    let mut failures = Vec::new();
    for (value, expected) in [
        ("radial-gradient(red, blue)", "radial-gradient(rgb(255, 0, 0), rgb(0, 0, 255))"),
        ("radial-gradient(circle, red, blue)", "radial-gradient(circle, rgb(255, 0, 0), rgb(0, 0, 255))"),
        ("radial-gradient(ellipse farthest-corner at center, red, blue)", "radial-gradient(rgb(255, 0, 0), rgb(0, 0, 255))"),
        ("radial-gradient(circle at 10px 20%, red, blue)", "radial-gradient(circle at 10px 20%, rgb(255, 0, 0), rgb(0, 0, 255))"),
        ("radial-gradient(closest-side, red 10%, blue)", "radial-gradient(closest-side, rgb(255, 0, 0) 10%, rgb(0, 0, 255))"),
        ("radial-gradient(50px 30%, red, blue 2em)", "radial-gradient(50px 30%, rgb(255, 0, 0), rgb(0, 0, 255) 32px)"),
        ("radial-gradient(circle 40px at left top, red, blue)", "radial-gradient(40px at 0% 0%, rgb(255, 0, 0), rgb(0, 0, 255))"),
        ("radial-gradient(farthest-side circle at right 10px bottom 5px, red, 30%, blue)",
            "radial-gradient(circle farthest-side at calc(100% - 10px) calc(100% - 5px), rgb(255, 0, 0), 30%, rgb(0, 0, 255))"),
        ("repeating-radial-gradient(circle closest-corner, red 0 10px, blue 20px)",
            "repeating-radial-gradient(circle closest-corner, rgb(255, 0, 0) 0px, rgb(255, 0, 0) 10px, rgb(0, 0, 255) 20px)"),
        ("radial-gradient(in oklab, red, blue)", "radial-gradient(in oklab, rgb(255, 0, 0), rgb(0, 0, 255))"),
        ("radial-gradient(circle in hsl longer hue, red, blue)", "radial-gradient(circle in hsl longer hue, rgb(255, 0, 0), rgb(0, 0, 255))"),
        ("radial-gradient(ellipse at 50% 50%, red, blue)", "radial-gradient(rgb(255, 0, 0), rgb(0, 0, 255))"),
        ("radial-gradient(at top, red, blue)", "radial-gradient(at 50% 0%, rgb(255, 0, 0), rgb(0, 0, 255))"),
    ] {
        let mut doc = parse_html(&format!("<div id=b style='background-image:{value}'></div>"));
        LayoutEngine::new().layout(&mut doc, 800.0);
        let id = doc.get_element_by_id("b").unwrap();
        let actual = doc.computed_style_property(id, "background-image");
        if actual != expected { failures.push(format!("{value}\n   ours: {actual}\n chrome: {expected}")); }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

/// Specified values keep the authored colours and position keywords, whether
/// they came through `background` or `background-image`. Chrome 156
/// (`$S/to/rg.html`): `at top` specifies as `at center top`.
#[test]
fn radial_gradients_serialize_specified_values_through_the_background_shorthand() {
    let mut failures = Vec::new();
    for (property, value, expected) in [
        ("background", "radial-gradient(at top, red, blue)", "radial-gradient(at center top, red, blue)"),
        ("background-image", "radial-gradient(at top, red, blue)", "radial-gradient(at center top, red, blue)"),
        ("background", "radial-gradient(circle closest-side at 20px 30%, #f00 10%, transparent)",
            "radial-gradient(circle closest-side at 20px 30%, rgb(255, 0, 0) 10%, transparent)"),
        ("background-image", "linear-gradient(#0f08, #00f)", "linear-gradient(rgba(0, 255, 0, 0.533), rgb(0, 0, 255))"),
    ] {
        let doc = parse_html(&format!("<div id=b style='{property}:{value}'></div>"));
        let id = doc.get_element_by_id("b").unwrap();
        let actual = doc.get_style_property(id, "background-image").unwrap_or_default();
        if actual != expected { failures.push(format!("{property}: {value}\n   ours: {actual}\n chrome: {expected}")); }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}
