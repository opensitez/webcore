//! Form-control content (value text, check marks) follows the element's full
//! transform. Before, `FormElement` replay mapped only an axis-aligned rect,
//! so a `rotate(90deg)` text field painted its value horizontally.

use crate::Renderer;
use tiny_skia::Pixmap;

fn render(html: &str) -> Pixmap {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(html, 300.0);
    let mut pixmap = Pixmap::new(300, 300).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    pixmap
}

/// Bounding box of near-black ink (the control's text; borders are grey/none).
fn ink_bounds(pm: &Pixmap) -> Option<(u32, u32, u32, u32)> {
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
    for y in 0..pm.height() {
        for x in 0..pm.width() {
            let c = pm.pixel(x, y).unwrap().demultiply();
            if c.alpha() > 128 && c.red() < 80 && c.green() < 80 && c.blue() < 80 {
                x0 = x0.min(x); y0 = y0.min(y); x1 = x1.max(x); y1 = y1.max(y);
            }
        }
    }
    (x0 <= x1).then_some((x0, y0, x1, y1))
}

#[test]
fn rotated_text_field_value_paints_along_the_rotated_axis() {
    let style = "body{margin:0;background:white}input{position:absolute;left:100px;top:100px;\
        width:120px;height:24px;border:0;padding:0;background:transparent;color:black;font:16px sans-serif}";
    let flat = render(&format!("<style>{style}</style><input value='WWWWWWWW'>"));
    let (fx0, fy0, fx1, fy1) = ink_bounds(&flat).expect("upright value ink");
    assert!(fx1 - fx0 > 2 * (fy1 - fy0), "upright text is wide: {:?}", (fx0, fy0, fx1, fy1));
    let rotated = render(&format!("<style>{style}input{{transform:rotate(90deg)}}</style><input value='WWWWWWWW'>"));
    let (rx0, ry0, rx1, ry1) = ink_bounds(&rotated).expect("rotated value ink");
    assert!(ry1 - ry0 > 2 * (rx1 - rx0), "rotated text is tall: {:?}", (rx0, ry0, rx1, ry1));
    // The run turns about the box centre (160, 112): it starts near the top.
    assert!(ry0 >= 40 && ry1 <= 180 && rx0 >= 140 && rx1 <= 180, "{:?}", (rx0, ry0, rx1, ry1));
}

#[test]
fn rotated_checkbox_mark_stays_inside_the_rotated_box() {
    let html = "<style>body{margin:0;background:white}input{position:absolute;left:100px;top:100px;\
        width:40px;height:40px;margin:0;transform:rotate(45deg);accent-color:black}</style><input type=checkbox checked>";
    let (x0, y0, x1, y1) = ink_bounds(&render(html)).expect("checked box ink");
    // A 40px box turned 45° spans about 56.6px around its centre (120, 120).
    assert!(x0 >= 90 && y0 >= 90 && x1 <= 150 && y1 <= 150, "{:?}", (x0, y0, x1, y1));
    assert!(x1 - x0 > 42, "the diagonal of the turned box is wider than its side: {:?}", (x0, x1));
}
