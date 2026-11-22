//! Test-only child of display_list_builder; parent coordinates registration.

use super::*;

/// Blink's bleed avoidance shrinks a rounded, opaque-bordered box's
/// background by one DEVICE pixel: 1 CSS px at 1x, 0.5 CSS px at 2x.
#[test]
fn background_shrinks_one_device_pixel_at_every_raster_scale() {
    let mut doc = crate::frame::EngineFrame::new(crate::html::parse_html(
        "<style>body{margin:0}div{width:80px;height:80px;border:10px solid black;\
         border-radius:25px;background:rgb(255,255,0)}</style><div></div>"), 300.0, 200.0);
    doc.update_frame();
    for (scale, inset) in [(1.0f32, 1.0f32), (2.0, 0.5)] {
        let list = build_display_list_full_at_scale(&doc.doc.root, (300.0, 200.0), (0.0, 0.0), 0, 0,
            &std::collections::HashSet::new(), "", None, scale, None);
        let fill = list.commands.iter().find_map(|command| match command {
            PaintCmd::FillRect { rect, color, .. } if color.r == 255 && color.g == 255 && color.b == 0 => Some(*rect),
            _ => None,
        }).expect("the yellow background");
        assert_eq!((fill.x, fill.y, fill.w, fill.h), (inset, inset, 100.0 - 2.0 * inset, 100.0 - 2.0 * inset),
            "scale {scale}");
    }
}
