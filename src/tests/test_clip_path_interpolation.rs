//! css-shapes-1 §basic-shape-interpolation and css-masking-1 `clip-path`
//! animation: halfway samples of paused animations against Chrome 154
//! (`$S/p3d/cp.html`).

use crate::html::parse_html;
use crate::layout::LayoutEngine;
use std::time::Instant;

fn sampled(from: &str, to: &str) -> String {
    let mut doc = parse_html(&format!(
        "<style>@keyframes effect {{ from {{ clip-path: {from} }} to {{ clip-path: {to} }} }}
        #box {{ width: 100px; height: 100px; animation: effect 1s linear -.5s paused; }}</style><div id=box></div>"));
    LayoutEngine::new().layout(&mut doc, 800.0);
    let id = doc.get_element_by_id("box").unwrap();
    doc.tick_animations(Instant::now());
    let restore = crate::css::apply_animation_overrides_scoped(&mut doc.root, &doc.animation_overrides);
    LayoutEngine::new().layout(&mut doc, 800.0);
    let actual = doc.computed_style_property(id, "clip-path");
    crate::css::restore_animation_overrides(&mut doc.root, restore);
    actual
}

#[test]
fn clip_path_basic_shapes_and_paths_interpolate_like_chrome() {
    let mut failures = Vec::new();
    for (from, to, expected) in [
        ("circle(10px)", "circle(50px)", "circle(30px)"),
        ("circle(10% at 0 0)", "circle(30% at 100% 100%)", "circle(20% at 50% 50%)"),
        ("inset(10px)", "inset(20px round 10px)", "inset(15px round 5px)"),
        ("polygon(0 0, 100% 0, 0 100%)", "polygon(10px 10px, 50% 0, 0 50%)", "polygon(5px 5px, 75% 0px, 0px 75%)"),
        ("path(\"M0 0 L100 0 L0 100 Z\")", "path(\"M10 10 L50 0 L0 50 Z\")", "path(\"M 5 5 L 75 0 L 0 75 Z\")"),
        ("path(\"M0 0 L100 0\")", "path(\"M0 0 C10 10 20 20 30 30\")", "path(\"M 0 0 C 10 10 20 20 30 30\")"),
        ("ellipse(10px 20px)", "ellipse(30px 40px at 10px 10px)", "ellipse(20px 30px at calc(25% + 5px) calc(25% + 5px))"),
        ("circle(10px)", "ellipse(20px 30px)", "ellipse(20px 30px)"),
        ("inset(10px) border-box", "inset(30px) border-box", "inset(20px)"),
        ("circle(10px)", "none", "none"),
    ] {
        let actual = sampled(from, to);
        if actual != expected { failures.push(format!("{from} -> {to}\n   ours: {actual}\n chrome: {expected}")); }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}
