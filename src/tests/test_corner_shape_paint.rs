//! css-borders-4 §3.9 corner shapes: the border ring, the backgrounds and a
//! replaced element's content clip are drawn from one contour.

use crate::renderer::display_list::PaintCmd;

fn build(html: &str) -> crate::renderer::display_list::DisplayList {
    let doc = crate::html::parse_html(html);
    let mut frame = crate::frame::EngineFrame::new(doc, 800.0, 600.0);
    frame.update_frame();
    crate::renderer::display_list_builder::build_display_list(&frame.doc.root, 800.0, 600.0)
}

fn points(path: &tiny_skia::Path) -> Vec<(i32, i32)> {
    path.points().iter().map(|p| ((p.x * 64.0).round() as i32, (p.y * 64.0).round() as i32)).collect()
}

fn dump(list: &crate::renderer::display_list::DisplayList) -> Vec<String> {
    list.commands.iter().map(|command| match command {
        PaintCmd::PushClipSvgPath { path, fill_rule, .. } =>
            format!("ClipPath {fill_rule:?} {:?} n={}", path.bounds(), path.points().len()),
        other => format!("{other:?}").chars().take(140).collect(),
    }).collect()
}

/// WPT `corner-shape-img-border`: an `<img>` and a `<div>` with the same
/// border and corner shapes paint the same border ring.
#[test]
fn replaced_and_block_boxes_paint_the_same_shaped_ring() {
    let style = "width:200px;height:200px;border-radius:50%;corner-shape:bevel scoop notch square;\
        box-sizing:border-box;border:20px solid blue;display:block";
    let image = "data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='200' height='200'>\
        <rect width='200' height='200' fill='green'/></svg>";
    let img = build(&format!("<style>body{{margin:0}}#t{{{style}}}</style><img id=t src=\"{image}\">"));
    let div = build(&format!("<style>body{{margin:0}}#t{{{style};background:green}}</style><div id=t></div>"));
    let ring = |list: &crate::renderer::display_list::DisplayList| list.commands.iter().find_map(|command| match command {
        PaintCmd::PushClipSvgPath { path, fill_rule: tiny_skia::FillRule::EvenOdd, .. } => Some(points(path)),
        _ => None,
    });
    assert_eq!(ring(&img), ring(&div), "img {:#?}\ndiv {:#?}", dump(&img), dump(&div));
    assert!(ring(&img).is_some(), "{:#?}", dump(&img));
}

/// css-backgrounds-3 §5.2 / css-ui-4 §3.4: a 120px outline on a 4x102 box
/// with `border-radius: 50%` has an exact 244x342 ellipse for its outer
/// edge (radii 122 and 171), as Chrome paints it. A stroked centre line
/// bulged up to 2px past it (WPT `border-shape-outline-with-border-ellipse`).
#[test]
fn wide_elliptical_outline_keeps_the_outer_ellipse() {
    let mut pixmap = tiny_skia::Pixmap::new(260, 360).unwrap();
    let rect = crate::types::Rect::new(8.0, 8.0, 244.0, 342.0);
    crate::renderer::display_list_replay::paint_outline(&mut pixmap, &rect, 120.0,
        crate::types::Color { r: 0, g: 128, b: 0, a: 255 }, 1, ([122.0; 4], [171.0; 4]),
        tiny_skia::Transform::identity(), None);
    let (cx, cy, rx, ry) = (130.0f32, 179.0f32, 122.0f32, 171.0f32);
    let mut outside_painted = Vec::new();
    for y in 0..360 {
        for x in 0..260 {
            let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            let f = (dx / rx).powi(2) + (dy / ry).powi(2);
            let gradient = 2.0 * ((dx / (rx * rx)).powi(2) + (dy / (ry * ry)).powi(2)).sqrt();
            let outside = (f - 1.0) / gradient.max(1e-6);
            let alpha = pixmap.pixel(x, y).unwrap().alpha();
            if outside > 0.75 && alpha > 0 {
                outside_painted.push((x, y, alpha));
            }
        }
    }
    assert!(outside_painted.is_empty(), "painted past the ellipse: {:?}", &outside_painted[..outside_painted.len().min(8)]);
    // The ring itself is painted: right on the outer edge's inside.
    assert_eq!(pixmap.pixel(130, 10).unwrap().alpha(), 255);
}
