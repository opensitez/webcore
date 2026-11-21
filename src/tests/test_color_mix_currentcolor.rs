//! css-color-5 §2: `currentcolor` inside `color-mix()` (and other colour
//! functions) stays symbolic in the computed value, so the mix follows the
//! element's `color`: on first paint, after a script changes it on the
//! element or an ancestor (WPT css-backgrounds
//! `color-mix-currentcolor-{background,border,outline}-repaint{,-parent}`),
//! and through `inherit` (css-color `color-mix-currentcolor-001`).

const MIX: &str = "color-mix(in hsl, transparent 0%, currentColor 100%)";

fn rgb(pm: &tiny_skia::Pixmap, x: u32, y: u32) -> (u8, u8, u8) {
    let p = pm.pixel(x, y).unwrap();
    (p.red(), p.green(), p.blue())
}

#[test]
fn color_mix_with_currentcolor_follows_the_elements_color_and_repaints() {
    let mut r = crate::Renderer::new();
    let html = format!("<style>body{{margin:0}}#c{{color:red}}#c.g{{color:green}}\
        div div{{width:100px;height:100px;box-sizing:border-box}}\
        #bg{{background-color:{MIX}}}#b{{border:50px solid {MIX}}}\
        #o{{outline:50px solid {MIX};outline-offset:-50px;margin:0}}</style>\
        <div id=c><div id=bg></div><div id=b></div><div id=o></div></div>");
    let mut d = r.load_html(&html, 300.0);
    let mut pm = tiny_skia::Pixmap::new(300, 300).unwrap();
    r.render(&mut d, &mut pm, 1.0);
    for y in [50, 150, 250] { assert_eq!(rgb(&pm, 50, y), (255, 0, 0), "red at y={y}"); }
    let c = d.get_element_by_id("c").unwrap();
    d.set_attribute(c, "class", "g");
    r.layout_engine().layout(&mut d, 300.0);
    r.render(&mut d, &mut pm, 1.0);
    for y in [50, 150, 250] { assert_eq!(rgb(&pm, 50, y), (0, 128, 0), "green at y={y}"); }
}

#[test]
fn inherited_color_mix_resolves_against_the_childs_color() {
    let mut r = crate::Renderer::new();
    let mut d = r.load_html("<style>body{margin:0}div{width:100px;height:100px;color:red;\
        background-color:color-mix(in srgb, currentColor 50%, green)}\
        div div{color:green;background-color:inherit}</style><div><div></div></div>", 200.0);
    let mut pm = tiny_skia::Pixmap::new(200, 200).unwrap();
    r.render(&mut d, &mut pm, 1.0);
    assert_eq!(rgb(&pm, 50, 50), (0, 128, 0), "the inner mix is green with green");
}

#[test]
fn currentcolor_functions_are_dropped_by_a_later_plain_colour() {
    use crate::types::*;
    let mut style = ComputedStyle::default();
    style.text.color = Color::rgb(0, 0, 255);
    crate::css::apply_property(&mut style, "background-color", MIX);
    crate::css::apply_property(&mut style, "border-color", &format!("red {MIX}"));
    crate::css::finalize_current_color(&mut style);
    assert_eq!(style.background.background_color, Color::rgb(0, 0, 255));
    assert_eq!(style.border.border_top_color, Color::rgb(255, 0, 0));
    assert_eq!(style.border.border_right_color, Color::rgb(0, 0, 255));
    crate::css::apply_property(&mut style, "background-color", "rgb(1, 2, 3)");
    crate::css::finalize_current_color(&mut style);
    assert_eq!(style.background.background_color, Color::rgb(1, 2, 3));
    assert!(style.rare().current_color_functions.iter().all(|(bit, _)| *bit != CURRENT_COLOR_BACKGROUND));
    // `color` itself mixes with the inherited colour.
    crate::css::apply_property(&mut style, "color", "color-mix(in srgb, currentColor 50%, white)");
    assert_eq!(style.text.color, Color::rgb(128, 128, 255));
}
