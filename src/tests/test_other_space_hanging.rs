//! css-text-3 §4.1.3 step 4: other space separators (`U+3000`, `U+2000`–
//! `U+200A`, `U+1680`, `U+205F`, `U+202F`) at a line end hang. Where white
//! space collapses they hang unconditionally and take no max-content width
//! (WPT `white-space/trailing-ideographic-space-*`,
//! `trailing-other-space-separators-*`); `break-spaces` wraps them like
//! spaces. Chrome 155 counts them in max-content (`ab&#x3000;` is as wide
//! as `ab` plus the space); this follows the spec and WPT.

use crate::Renderer;

fn load(body: &str) -> crate::types::Document {
    let mut renderer = Renderer::new();
    renderer.load_html(&format!("<!doctype html><meta charset=utf-8><style>body{{margin:0;font:20px sans-serif}}\
        .m{{width:max-content}}</style>{body}"), 800.0)
}

fn node<'a>(doc: &'a crate::types::Document, id: &str) -> &'a crate::types::WebCore {
    crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap()
}

#[test]
fn trailing_other_space_separators_hang_outside_max_content() {
    let doc = load("<div id=a class=m>国国</div><div id=b class=m>国国&#x3000;</div>\
        <div id=c class=m>国国&#x3000;&#x3000; &#x2003;<br>国</div>\
        <div id=d class=m>国国&#x2007;&#x202F;&#x1680;</div>\
        <div id=e class=m style='white-space:break-spaces'>国国&#x3000;</div>\
        <div id=f class=m>国国&#xA0;</div>");
    let width = |id: &str| node(&doc, id).layout.content_rect.w;
    for id in ["b", "c", "d"] {
        assert!((width(id) - width("a")).abs() < 0.05, "#{id}: {} vs {}", width(id), width("a"));
    }
    assert!(width("e") > width("a") + 5.0, "break-spaces keeps the space: {}", width("e"));
    assert!(width("f") > width("a") + 2.0, "a no-break space does not hang: {}", width("f"));
}

#[test]
fn a_trailing_ideographic_space_hangs_instead_of_wrapping() {
    let doc = load("<div id=a class=m>国&#x3000;国</div>");
    let fit = node(&doc, "a").layout.content_rect.w;
    let doc = load(&format!("<div id=b style='width:{}px'>国&#x3000;国&#x3000;</div>\
        <div id=c style='width:{}px'>国&#x3000;国&#x3000;国</div>\
        <div id=g style='width:30px'>国&#x202F;国国国</div>", fit + 1.0, fit + 1.0));
    let lines = |id: &str| node(&doc, id).layout.line_cache.iter().map(|line| line.text_length).collect::<Vec<_>>();
    assert_eq!(lines("b").len(), 1, "the last space hangs");
    // A break may follow an ideographic space, so the third 国 wraps.
    assert_eq!(lines("c"), vec!["国\u{3000}国\u{3000}".len(), "国".len()]);
    // No break follows the narrow no-break space.
    assert_eq!(node(&doc, "g").layout.line_cache[0].text_length, "国\u{202F}国".len());
}

#[test]
fn unbreakable_other_space_separators_stay_in_min_content() {
    let doc = load("<div id=a class=m>国</div>\
        <div id=g style='width:min-content'>国&#x202F;国</div>\
        <div id=n style='width:min-content;white-space:nowrap'>国&#x3000;国</div>\
        <div id=b style='width:min-content'>国&#x3000;国</div>");
    let width = |id: &str| node(&doc, id).layout.content_rect.w;
    let one = width("a");
    assert!(width("g") > 2.0 * one, "no break at U+202F: {}", width("g"));
    assert!(width("n") > 2.0 * one, "nowrap: {}", width("n"));
    // A breakable U+3000 hangs, so min-content is one ideograph.
    assert!((width("b") - one).abs() < 0.05, "{} vs {one}", width("b"));
}

/// css-text-3 §4.1.2 phase II step 3: where spaces collapse, a line's
/// trailing U+1680 OGHAM SPACE MARK is removed, so its visible glyph is not
/// drawn (WPT `trailing-ogham-001`); under `white-space: pre` it stays, and
/// one followed by other (hanging) space separators is not trailing.
#[test]
fn a_trailing_ogham_space_mark_is_not_painted_where_spaces_collapse() {
    let painted = |body: &str| {
        use crate::renderer::display_list::PaintCmd;
        let mut renderer = Renderer::new();
        let doc = renderer.load_html(&format!("<!doctype html><meta charset=utf-8><style>body{{margin:0;font:20px sans-serif}}\
            div{{width:min-content}}</style>{body}"), 800.0);
        let list = crate::renderer::display_list_builder::build_display_list_full_with_font_system(&doc.root,
            800.0, 600.0, 0.0, 0.0, doc.hovered_box, 0, &Default::default(), "",
            Some(&mut renderer.font_system as *mut _));
        list.commands.iter().filter_map(|command| match command {
            PaintCmd::Text { text, .. } => Some(text.clone()),
            _ => None,
        }).collect::<String>()
    };
    let wrapped = painted("<div>᚛ᚑᚌᚐᚋ᚜&#x1680;᚛ᚑᚌᚐᚋ᚜</div>");
    assert!(!wrapped.contains('\u{1680}') && wrapped.matches('᚛').count() == 2, "{wrapped:?}");
    let broken = painted("<div>᚛ᚑᚌᚐᚋ᚜&#x1680;<br>᚛ᚑᚌᚐᚋ᚜</div>");
    assert!(!broken.contains('\u{1680}'), "{broken:?}");
    let pre = painted("<div style='white-space:pre'>ab&#x1680;</div>");
    assert!(pre.contains('\u{1680}'), "{pre:?}");
    let leading = painted("<div style='width:auto'>&#x1680;ab &#x1680;&#x2003;</div>");
    assert_eq!(leading.matches('\u{1680}').count(), 2, "{leading:?}");
}
