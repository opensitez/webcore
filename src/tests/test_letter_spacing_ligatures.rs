//! css-text-3 §8.2: letter-spacing and inter-character justification turn
//! optional ligatures off. Chrome 155, 40px Hoefler Text: `office` is
//! 92.84px with its `ffi` ligature and 96.25px under
//! `font-variant-ligatures: none`; with `letter-spacing: 10px` it is
//! 156.25px either way (WPT `letter-spacing-ligatures-001`/`-002`).

use crate::Renderer;

#[test]
fn letter_spacing_disables_optional_ligatures() {
    let mut renderer = Renderer::new();
    let doc = renderer.load_html("<!doctype html><meta charset=utf-8><style>body{margin:0;font:40px 'Hoefler Text'}\
        div{width:max-content}</style><div id=l>office</div><div id=n style='font-variant-ligatures:none'>office</div>\
        <div id=s style='letter-spacing:10px'>office</div>\
        <div id=c style='letter-spacing:10px;font-variant-ligatures:common-ligatures'>office</div>", 800.0);
    let width = |id: &str| crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().layout.content_rect.w;
    if (width("n") - width("l")).abs() < 1.0 {
        eprintln!("no ffi ligature in this face; skipping");
        return;
    }
    // css-text-3 §8.2: no letter-spacing after a line's last character (Chrome 157 keeps it): five gaps.
    assert!((width("s") - (width("n") + 50.0)).abs() < 0.1, "letter-spaced: {} vs {}", width("s"), width("n"));
    // Chrome 155 turns them off under `common-ligatures` too.
    assert!((width("c") - width("s")).abs() < 0.1, "{} vs {}", width("c"), width("s"));
}
