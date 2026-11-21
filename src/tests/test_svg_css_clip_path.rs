//! css-masking-1 §5.1 basic-shape `clip-path` on SVG elements: the geometry
//! boxes resolve against the SVG object/stroke bounding boxes and viewport,
//! as in Chrome 154 (`$S/paint4/svgcp.html`).

use crate::svg::paint::rasterize_svg_to_rgba;

fn alpha(data: &[u8], width: usize, x: usize, y: usize) -> u8 { data[(y * width + x) * 4 + 3] }

fn render(body: &str) -> Vec<u8> {
    rasterize_svg_to_rgba(&format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">{body}</svg>"#), 100, 100)
        .expect("rasterized")
}

#[test]
fn svg_basic_shape_clip_defaults_to_stroke_box_and_fill_box_cuts_the_stroke() {
    // Rect 20..80 with a 20px stroke paints 10..90.
    let shape = r#"<rect x="20" y="20" width="60" height="60" fill="blue" stroke="green" stroke-width="20" "#;
    let stroke_box = render(&format!(r#"{shape}style="clip-path: inset(0)"/>"#));
    assert!(alpha(&stroke_box, 100, 12, 50) > 0, "border-box is the stroke box");
    let fill_box = render(&format!(r#"{shape}style="clip-path: inset(0) fill-box"/>"#));
    assert_eq!(alpha(&fill_box, 100, 12, 50), 0, "fill-box excludes the outer stroke");
    assert!(alpha(&fill_box, 100, 25, 50) > 0);
    let content_box = render(&format!(r#"{shape}style="clip-path: inset(0) content-box"/>"#));
    assert_eq!(alpha(&content_box, 100, 12, 50), 0, "content-box is used as fill-box");
}

#[test]
fn svg_basic_shapes_resolve_against_the_object_bounding_box() {
    let circle = render(r#"<rect x="20" y="20" width="60" height="60" fill="blue" clip-path="circle(30px at 50% 50%)"/>"#);
    assert!(alpha(&circle, 100, 50, 50) > 0);
    assert_eq!(alpha(&circle, 100, 22, 22), 0, "corner outside the circle");
    let path = render(r#"<rect x="20" y="20" width="60" height="60" fill="blue" style="clip-path: path('M0 0 L60 0 L0 60 Z')"/>"#);
    assert!(alpha(&path, 100, 25, 25) > 0);
    assert_eq!(alpha(&path, 100, 75, 75), 0, "path is placed at the box origin");
    let half = render(r#"<circle cx="50" cy="50" r="40" fill="blue" style="clip-path: inset(0 50% 0 0)"/>"#);
    assert!(alpha(&half, 100, 30, 50) > 0);
    assert_eq!(alpha(&half, 100, 70, 50), 0);
    let group = render(r#"<g style="clip-path: circle(50%)"><rect x="10" y="10" width="40" height="80" fill="red"/><rect x="50" y="10" width="40" height="80" fill="orange"/></g>"#);
    assert!(alpha(&group, 100, 50, 50) > 0);
    assert_eq!(alpha(&group, 100, 12, 12), 0, "group bbox circle");
    let none = render(r#"<rect x="20" y="20" width="60" height="60" fill="blue" style="clip-path: none"/>"#);
    assert!(alpha(&none, 100, 21, 21) > 0);
}
