//! `line-break` lays out (css-text-3 §5.3): `anywhere` breaks around every
//! typographic character unit, `strict` keeps small kana, `ー` and CJK
//! hyphens off line starts, `loose` lets iteration marks, centered
//! punctuation and postfixes start a line and prefixes end one. Expectations
//! follow WPT `css-text/line-break/line-break-{anywhere,strict,normal,loose}-*`.

use crate::Renderer;

/// The text of each line of `#x`.
fn lines(style: &str, body: &str) -> Vec<String> {
    let mut renderer = Renderer::new();
    let doc = renderer.load_html(&format!("<!doctype html><meta charset=utf-8><style>body{{margin:0;font:20px sans-serif}}\
        #x{{{style}}}</style><div id=x>{body}</div>"), 800.0);
    let node = crate::dom::query_selector(&doc.root, "#x").unwrap();
    let flat = crate::layout::inline_layout::collect_flat_text(node);
    node.layout.line_cache.iter().map(|line| flat[line.text_start..line.text_start + line.text_length].to_string()).collect()
}

#[test]
fn anywhere_breaks_inside_words_and_around_punctuation() {
    let narrow = lines("width:1ch;font-family:monospace;line-break:anywhere", "aa-a.a)a,a\u{a0}a<span>\u{a0}</span>a");
    assert!(narrow.iter().all(|line| line.chars().count() == 1), "{narrow:?}");
    let normal = lines("width:1ch;font-family:monospace", "aa-a.a)a,a\u{a0}a");
    assert!(normal.iter().any(|line| line.chars().count() > 1), "{normal:?}");
}

#[test]
fn strict_keeps_small_kana_and_prolonged_sound_marks_off_line_starts() {
    // Ten 20px kana fit; the eleventh starts the next line.
    let text = "サンプル文サンプル文\u{3041}サンプル文";
    assert!(lines("width:205px", text)[1].starts_with('\u{3041}'));
    let strict = lines("width:205px;line-break:strict", text);
    assert!(strict[1].starts_with("文\u{3041}"), "{strict:?}");
    let strict = lines("width:205px;line-break:strict", "サンプル文サンプル文<span>ー</span>サンプル文");
    assert!(strict[1].starts_with("文ー"), "{strict:?}");
}

#[test]
fn loose_allows_breaks_before_iteration_marks_and_after_prefixes() {
    let text = "サンプル文サンプル文々サンプル文";
    assert!(lines("width:205px", text)[1].starts_with("文々"));
    assert!(lines("width:205px;line-break:loose", text)[1].starts_with('々'));
    // A prefix stays with the following ideograph except under `loose`.
    let text = "サンプル文サンプル<span>€</span>サンプル文";
    assert!(lines("width:205px", text)[1].starts_with('€'));
    assert!(lines("width:205px;line-break:loose", text)[0].ends_with('€'));
}

/// WPT `line-break-normal-hyphens-001` and `-loose-hyphens-001`: only
/// `loose` breaks before `‐` U+2010 and `–` U+2013 after an ideograph.
#[test]
fn only_loose_breaks_before_hyphens_after_ideographs() {
    for hyphen in ['\u{2010}', '\u{2013}'] {
        let text = format!("文文{hyphen}文");
        for mode in ["normal", "strict"] {
            let broken = lines(&format!("width:0;line-break:{mode}"), &text);
            assert!(broken.iter().any(|line| line.ends_with(hyphen))
                && !broken.iter().any(|line| line.starts_with(hyphen)), "{mode}: {broken:?}");
        }
        let loose = lines("width:0;line-break:loose", &text);
        assert!(loose.iter().any(|line| line.starts_with(hyphen)), "loose: {loose:?}");
    }
}

/// WPT `line-break-loose-015`: `loose` breaks between two inseparable
/// characters (`‥‥`, `……`); other strictness levels keep them together.
#[test]
fn loose_breaks_between_inseparable_characters() {
    for pair in ["\u{2025}\u{2025}", "\u{2026}\u{2026}"] {
        let one = pair.chars().next().unwrap();
        let text = format!("サンプル。<span>{pair}</span>サンプル文");
        // At zero width every opportunity is taken.
        let loose = lines("width:0;line-break:loose", &text);
        assert!(loose.iter().any(|line| line.ends_with(&format!("。{one}")))
            && loose.iter().any(|line| line.starts_with(one)), "{loose:?}");
        let normal = lines("width:0", &text);
        assert!(!normal.iter().any(|line| line.starts_with(one)), "{normal:?}");
    }
}

/// WPT `line-break-anywhere-and-white-space-005`: a collapsible space that
/// starts the paragraph inside an inline box is removed, like one outside.
#[test]
fn a_leading_collapsible_space_inside_an_inline_box_is_removed() {
    let mut renderer = Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>body{margin:0;font:20px monospace}\
        div{width:4ch}</style><div id=a><span> </span>XXX</div><div id=b> XXX</div>\
        <div id=c style='line-break:anywhere'><span> </span>XXXXX</div>", 800.0);
    let line = |id: &str| {
        let node = crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap();
        let line = &node.layout.line_cache[0];
        (line.text_x_offset, line.width, node.layout.line_cache.len())
    };
    assert_eq!(line("a").0, line("b").0, "no leading advance before the text");
    assert_eq!(line("a").1, line("b").1);
    let (offset, _, count) = line("c");
    assert_eq!((offset, count), (line("b").0, 2), "XXXX then X");
}
