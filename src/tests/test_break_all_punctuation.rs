//! css-text-3 §5.2: `word-break: break-all` breaks between letters but keeps
//! UAX #14's punctuation rules (WPT `word-break-break-all-016`–`027`).

use crate::Renderer;

#[test]
fn break_all_keeps_punctuation_and_no_break_space_rules() {
    let mut renderer = Renderer::new();
    let doc = renderer.load_html("<!doctype html><meta charset=utf-8><style>body{margin:0;font:20px monospace}\
        div{width:4ch;word-break:break-all}</style>\
        <div id=a>XXXX&nbsp;XXXX X X</div><div id=b>XXX\\X</div><div id=c>XXX/X</div><div id=c3 style='width:3ch'>XXX/X</div>\
        <div id=d>XXX.X</div><div id=e>XXXXXX</div>", 800.0);
    let first = |id: &str| crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap()
        .layout.line_cache[0].text_length;
    // No break around the no-break space, so `X` goes down with it.
    assert_eq!(first("a"), 3);
    // No break after the prefix `\` or before `/` (a break may follow it),
    // but one after `.`.
    assert_eq!(first("b"), 3);
    assert_eq!(first("c"), 4);
    assert_eq!(first("c3"), 2);
    assert_eq!(first("d"), 4);
    assert_eq!(first("e"), 4);
}

/// css-text-3 §5.2: under `word-break: break-all` letters may also be
/// separated across an element boundary; the boundary belongs to the
/// nearest common ancestor, so two `nowrap` spans in a `break-all`
/// paragraph still break between them (WPT css-ruby
/// `break-within-bases/basic`). The UAX #14 punctuation rules still hold.
#[test]
fn break_all_breaks_between_letters_across_an_element_boundary() {
    let mut renderer = Renderer::new();
    let doc = renderer.load_html("<!doctype html><meta charset=utf-8><style>body{margin:0;font:20px monospace}\
        div{width:5ch;word-break:break-all}span{white-space:nowrap}</style>\
        <div id=a>zzz<span>mmm</span><span>mm</span>zzz</div>\
        <div id=b>zzz<span>mmm</span><span>.mm</span>zzz</div>\
        <div id=c style='word-break:normal'>zzz<span>mmm</span><span>mm</span>zzz</div>", 800.0);
    let lines = |id: &str| crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap()
        .layout.line_cache.iter().map(|line| line.text_length).collect::<Vec<_>>();
    // `zzz` then `mmmmm`: the spans break apart from the text and each other.
    assert_eq!(lines("a"), vec![3, 5, 3]);
    // No break before `.`: `mmm.mm` stays whole and overflows.
    assert_eq!(lines("b"), vec![3, 6, 3]);
    // Without `break-all` the letters form one unbreakable word.
    assert_eq!(lines("c"), vec![11]);
}
