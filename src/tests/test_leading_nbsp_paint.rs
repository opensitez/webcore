//! A leading no-break space is not collapsible white space (CSS Text 3 §4),
//! so text paint keeps its advance. Text paint trimmed every
//! `char::is_whitespace` before the first glyph and lost it, so a vertical
//! column `&nbsp;&nbsp;&nbsp;X` painted X in the first cell (WPT
//! `block-flow-direction-slr-*`, `-vlr-*`).

use crate::renderer::Renderer;
use tiny_skia::Pixmap;

fn ink(html: &str) -> Option<(u32, u32, u32, u32)> {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(html, 300.0);
    let mut pm = Pixmap::new(300, 300).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
    for y in 0..300 {
        for x in 0..300 {
            let c = pm.pixel(x, y).unwrap().demultiply();
            if c.alpha() > 128 && c.red() < 100 && c.green() < 100 && c.blue() < 100 {
                x0 = x0.min(x); y0 = y0.min(y); x1 = x1.max(x); y1 = y1.max(y);
            }
        }
    }
    (x0 <= x1).then_some((x0, y0, x1, y1))
}

#[test]
fn leading_no_break_spaces_keep_their_advance_in_paint() {
    let style = "<style>body{margin:0;background:white}div{font:20px/1 monospace;color:black}</style>";
    // Baseline: the same advance made of a visible prefix that is then hidden.
    let plain = ink(&format!("{style}<div>X</div>")).expect("ink");
    let spaced = ink(&format!("{style}<div>&nbsp;&nbsp;&nbsp;X</div>")).expect("ink");
    assert!(spaced.0 >= plain.0 + 20, "horizontal: {plain:?} vs {spaced:?}");
    for mode in ["vertical-lr", "sideways-lr"] {
        let html = |text: &str| format!("{style}<div style='writing-mode:{mode};height:200px'>{text}</div>");
        let plain = ink(&html("X")).expect("ink");
        let spaced = ink(&html("&nbsp;&nbsp;&nbsp;X")).expect("ink");
        if mode == "vertical-lr" {
            assert!(spaced.1 >= plain.1 + 20, "{mode}: {plain:?} vs {spaced:?}");
        } else {
            assert!(spaced.3 + 20 <= plain.3, "{mode}: {plain:?} vs {spaced:?}");
        }
    }
}
