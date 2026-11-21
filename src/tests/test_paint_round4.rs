//! Paint round 4: specified radial-gradient preludes and computed
//! `clip-path` values through the CSSOM.

use crate::html::parse_html;

#[test]
fn inline_radial_gradient_preludes_keep_chromes_shortest_form() {
    let mut doc = parse_html(r#"<div id=a style="background-image: radial-gradient(ellipse farthest-corner at center, red, blue)"></div>
"#);
    let a = doc.get_element_by_id("a").unwrap();
    assert_eq!(doc.get_style_property(a, "background-image").as_deref(), Some("radial-gradient(red, blue)"));
    doc.set_style_property(a, "background-image", "radial-gradient(at bottom left, red, blue)");
    assert_eq!(doc.get_style_property(a, "background-image").as_deref(), Some("radial-gradient(at left bottom, red, blue)"));
}

#[test]
fn computed_clip_path_serializes_canonically() {
    let mut doc = parse_html(r#"<style>#a { clip-path: circle(1em at left top) } #b { clip-path: path('M0,0 l10 0 v10z') margin-box }
        #c { clip-path: margin-box polygon(evenodd, 0 0, 1em 0, 0 1em) }</style>
        <div id=a style="font-size:10px"></div><div id=b></div><div id=c style="font-size:10px"></div><div id=d></div>"#);
    for (id, expected) in [
        ("a", "circle(10px at 0% 0%)"),
        ("b", "path(\"M 0 0 L 10 0 V 10 Z\") margin-box"),
        ("c", "polygon(evenodd, 0px 0px, 10px 0px, 0px 10px) margin-box"),
        ("d", "none"),
    ] {
        let node = doc.get_element_by_id(id).unwrap();
        assert_eq!(doc.computed_style_property(node, "clip-path"), expected, "#{id}");
    }
}

fn dot_rows(lengths: &[u32]) -> Vec<String> {
    use crate::renderer::Renderer;
    let mut html = String::from("<style>body{margin:0;background:#fff}div{position:absolute;left:0;height:6px}</style>");
    for (index, length) in lengths.iter().enumerate() {
        html.push_str(&format!("<div style=\"top:{}px;width:{length}px;border-top:3px dotted #000\"></div>", index * 10 + 2));
    }
    let height = lengths.len() as f32 * 10.0 + 10.0;
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(&html, 120.0, height);
    let mut pixels = tiny_skia::Pixmap::new(120, height as u32).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    lengths.iter().enumerate().map(|(index, length)| (0..*length).map(|x| {
        let p = pixels.pixel(x, (index * 10 + 3) as u32).unwrap().demultiply();
        if p.red() < 128 { '#' } else { '.' }
    }).collect()).collect()
}

#[test]
fn tied_three_pixel_dots_widen_the_end_dots_like_chrome() {
    // Chrome 154 at 1x (`$S/paint4/dots3.html`): lengths 6k tie between two
    // dot counts; Chrome keeps the smaller one with 4px end dots and a 4px
    // last gap. A 7px side closes into a solid line. Neighbors are unchanged.
    let rows = dot_rows(&[7, 8, 12, 13, 18, 24, 25]);
    assert_eq!(rows, [
        "#######",
        "###..###",
        "####....####",
        "###..###..###",
        "####...###....####",
        "####...###...###....####",
        "###..###...###...###..###",
    ]);
}

#[test]
fn animated_line_widths_snap_like_computed_values() {
    // Chrome 154 (`$S/paint4/bw.html`): halfway samples 3.5px, 2.5px and 0.3px
    // read back as 3px, 2px and 1px.
    let mut doc = parse_html("<style>@keyframes k{from{border-top-width:1px;outline-width:1px;border-left-width:0.2px}\
        to{border-top-width:6px;outline-width:4px;border-left-width:0.4px}}\
        #b{border:solid;outline:solid;animation:k 1s linear -.5s paused}</style><div id=b></div>");
    crate::layout::LayoutEngine::new().layout(&mut doc, 800.0);
    let id = doc.get_element_by_id("b").unwrap();
    doc.tick_animations(std::time::Instant::now());
    let restore = crate::css::apply_animation_overrides_scoped(&mut doc.root, &doc.animation_overrides);
    crate::layout::LayoutEngine::new().layout(&mut doc, 800.0);
    let values = ["border-top-width", "outline-width", "border-left-width"]
        .map(|property| doc.computed_style_property(id, property));
    crate::css::restore_animation_overrides(&mut doc.root, restore);
    assert_eq!(values, ["3px", "2px", "1px"]);
}

#[test]
fn viewport_relative_line_widths_snap_and_follow_resizes() {
    // css-values-4 §5.1.1: 1.5vw at a 500px viewport is 7.5px → 7px; after a
    // resize to 610px it is 9.15px → 9px. 0.1vw (0.5px) rounds up to 1px.
    let mut doc = parse_html("<style>#a{border:solid;border-top-width:1.5vw;outline:solid .1vw}</style><div id=a></div>");
    let id = doc.get_element_by_id("a").unwrap();
    crate::layout::LayoutEngine::new().layout(&mut doc, 500.0);
    assert_eq!(doc.computed_style_property(id, "border-top-width"), "7px");
    assert_eq!(doc.computed_style_property(id, "outline-width"), "1px");
    assert!(crate::css::cascade_incremental::mark_viewport_style_subjects(&mut doc.root,
        (500.0, doc.viewport_h), (610.0, doc.viewport_h)));
    crate::layout::LayoutEngine::new().layout(&mut doc, 610.0);
    assert_eq!(doc.computed_style_property(id, "border-top-width"), "9px");
}
