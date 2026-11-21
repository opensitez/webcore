//! Static positions of absolutely positioned flex children (css-flexbox-1
//! §4.1), from WPT `css-flexbox/abspos/flex-abspos-staticpos-*`.

fn offsets(html: &str, ids: &[&str]) -> Vec<(f32, f32)> {
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html_with_base(html, "", 1280.0, 733.0);
    ids.iter().map(|id| {
        let e = doc.get_element_by_id(id).unwrap();
        (doc.offset_left(e), doc.offset_top(e))
    }).collect()
}

/// `wrap-reverse` swaps cross-start and cross-end for `normal`, `stretch`,
/// `flex-start` and `flex-end`, but not for `start`/`end` or the baselines;
/// `last baseline` falls back to end. Distributed `justify-content` centres
/// the box as a sole item, overflowing when it is larger.
#[test]
fn flex_abspos_static_position_follows_wrap_reverse_and_sole_item_alignment() {
    let big = "width:16px;height:10px";
    let small = "width:4px;height:2px";
    let cases = [
        ("row wrap-reverse", big, "normal", "a", "normal", (2.0, 5.0)),
        ("row wrap-reverse", big, "normal", "b", "stretch", (2.0, 5.0)),
        ("row wrap-reverse", big, "normal", "c", "flex-end", (2.0, 1.0)),
        ("row wrap-reverse", big, "normal", "d", "start", (2.0, 1.0)),
        ("row wrap-reverse", big, "normal", "e", "baseline", (2.0, 1.0)),
        ("row", big, "normal", "f", "last baseline", (2.0, 5.0)),
        ("row", small, "normal", "g", "last baseline", (2.0, -3.0)),
        ("row", small, "space-around", "h", "auto", (0.0, 1.0)),
        ("row", small, "space-evenly", "i", "auto", (0.0, 1.0)),
        ("row", big, "space-around", "j", "auto", (6.0, 1.0)),
        ("column;direction:rtl", big, "normal", "k", "self-start;direction:ltr", (2.0, 1.0)),
        ("column;direction:rtl", big, "normal", "l", "self-end;direction:ltr", (10.0, 1.0)),
        ("column-reverse wrap", big, "left", "m", "auto", (2.0, 1.0)),
        ("column-reverse wrap", big, "right", "n", "auto", (2.0, 1.0)),
        ("row;writing-mode:vertical-rl", big, "right", "o", "auto", (10.0, 5.0)),
    ];
    let mut html = String::from("<!doctype html><body style=margin:0>");
    for (flow, size, justify, id, align, _) in cases {
        html += &format!("<div style='display:flex;position:relative;flex-flow:{flow};padding:1px 2px;\
            border:1px solid;float:left;{size};justify-content:{justify}'><div id={id} style='position:absolute;\
            width:8px;height:6px;align-self:{align}'></div></div>");
    }
    let ids: Vec<&str> = cases.iter().map(|c| c.3).collect();
    let got = offsets(&html, &ids);
    for (case, g) in cases.iter().zip(&got) {
        assert_eq!(*g, case.5, "#{} ({} {} align-self:{}): {g:?} vs WPT {:?}", case.3, case.0, case.2, case.4, case.5);
    }
}
