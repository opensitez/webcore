//! css-backgrounds-3 §3.4 `background-attachment: local` in scrollers whose
//! scroll origin is the right edge (cssom-view-1 §6, css-overflow-3 §2.2):
//! `rtl`, and a reversed flex direction (Chrome 154), where `scrollLeft`
//! runs over [-overflow, 0] and the overflow area grows to the left. WPT
//! css-backgrounds `local-attachment-{rtl,flex-row-reverse,rtl-and-flex-row-reverse}-scroll`.

fn rgb(pm: &tiny_skia::Pixmap, x: u32, y: u32) -> (u8, u8, u8) {
    let p = pm.pixel(x, y).unwrap();
    (p.red(), p.green(), p.blue())
}

fn scene(container: &str) -> String {
    format!("<style>body{{margin:0}}.c{{width:100px;height:100px;display:flex;overflow-x:auto;\
        scrollbar-width:none;{container};background:local linear-gradient(to right, rgb(255,255,0) 50%, \
        rgb(0,0,255) 50%) 0 0 / 100% 100% no-repeat}}.i{{width:100px;height:20px;flex-shrink:0}}</style>\
        <div class=c id=a><div class=i></div><div class=i></div></div>\
        <div class=c id=b><div class=i></div><div class=i></div></div>\
        <div class=c id=m><div class=i></div><div class=i></div></div>")
}

/// The three scrollers at their initial offset, half way and at the far end
/// show the local gradient's right end, its middle and its left end.
fn assert_scrolls(container: &str, sign: f32) {
    let mut r = crate::Renderer::new();
    let mut d = r.load_html(&scene(container), 200.0);
    let id = |d: &crate::Document, name| d.get_element_by_id(name).unwrap();
    let (b, m) = (id(&d, "b"), id(&d, "m"));
    d.element_scroll_to(b, 50.0 * sign, 0.0);
    d.element_scroll_to(m, 100.0 * sign, 0.0);
    let mut pm = tiny_skia::Pixmap::new(200, 300).unwrap();
    r.render(&mut d, &mut pm, 1.0);
    assert_eq!(d.element_scroll_left(m), 100.0 * sign, "{container}: the scroll range");
    let (yellow, blue) = ((255, 255, 0), (0, 0, 255));
    let (start, end) = if sign < 0.0 { (blue, yellow) } else { (yellow, blue) };
    assert_eq!((rgb(&pm, 20, 50), rgb(&pm, 80, 50)), (start, start), "{container}: initial");
    assert_eq!((rgb(&pm, 20, 150), rgb(&pm, 80, 150)), (yellow, blue), "{container}: half way");
    assert_eq!((rgb(&pm, 20, 250), rgb(&pm, 80, 250)), (end, end), "{container}: the far end");
}

#[test]
fn rtl_and_reversed_flex_scrollers_scroll_local_backgrounds_from_the_right() {
    assert_scrolls("direction:rtl", -1.0);
    assert_scrolls("flex-direction:row-reverse", -1.0);
    assert_scrolls("direction:rtl;flex-direction:row-reverse", 1.0);
}
