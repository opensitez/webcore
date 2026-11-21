//! Size containment of shrink-to-fit boxes (css-contain-2 §3.2).

use crate::html::parse_html;
use crate::layout::LayoutEngine;
use crate::types::*;

fn laid_out(html: &str) -> Document {
    let mut doc = parse_html(html);
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 800.0);
    doc
}

fn border_rect(doc: &Document, id: &str) -> Rect {
    doc.get_box_by_id(doc.get_element_by_id(id).unwrap()).unwrap().layout.border_rect
}

/// A size-contained inline-block is sized as if empty: text, an image or a
/// wide block child add nothing, and `contain-intrinsic-size` stands in
/// (WPT `contain-size-021/-023`, Chrome 156).
#[test]
fn size_contained_inline_blocks_shrink_to_their_padding() {
    let doc = laid_out(r#"<style>.ib{display:inline-block;padding:50px;contain:size}</style>
        <div><div id=t class=ib style="font-size:100px">B</div></div>
        <div><div id=b class=ib><div style="width:300px;height:300px"></div></div></div>
        <div><div id=i class=ib style="contain-intrinsic-size:30px 40px">BBBBBBBB</div></div>
        <div><div id=f class=ib style="float:left">BBBBBBBB</div></div>"#);
    assert_eq!((border_rect(&doc, "t").w, border_rect(&doc, "t").h), (100.0, 100.0), "text");
    assert_eq!((border_rect(&doc, "b").w, border_rect(&doc, "b").h), (100.0, 100.0), "block child");
    assert_eq!((border_rect(&doc, "i").w, border_rect(&doc, "i").h), (130.0, 140.0), "intrinsic size");
    assert_eq!((border_rect(&doc, "f").w, border_rect(&doc, "f").h), (100.0, 100.0), "float");
}

/// A size-contained media element has no natural size, so `min-content`
/// sizing leaves its `min-width`/`min-height` in charge (CSS 2.1 §10.7;
/// WPT `contain-size-replaced-006`: 25x35 like its reference).
#[test]
fn size_contained_video_honours_its_minimum_sizes() {
    let doc = laid_out(r#"<style>video,canvas{contain:size;border:3px solid orange;min-width:25px;
        min-height:35px;width:min-content;height:min-content;float:left;clear:both}</style>
        <video id=v></video><video id=c controls></video><canvas id=k></canvas>"#);
    for id in ["v", "c", "k"] {
        let rect = border_rect(&doc, id);
        assert_eq!((rect.w, rect.h), (31.0, 41.0), "#{id}");
    }
}

/// css-contain-2 §3.3: a layout-contained inline-level box has no baseline,
/// so form controls synthesize one from their bottom margin edge like any
/// other contained atomic inline (WPT `contain-layout-baseline-005`).
#[test]
fn layout_contained_controls_align_on_their_bottom_edge() {
    let doc = laid_out(r#"<style>.w{height:110px;width:2000px;white-space:nowrap}
        .w>*{contain:layout;font-size:20px;vertical-align:baseline}
        canvas{width:100px;height:100px}</style>
        <div class=w><canvas id=c></canvas><input id=t value="foo" size="3"><input id=f type="file">
        <select id=s multiple style="height:40px"><option>foo</option></select>
        <select id=d><option>foo</option></select><textarea id=a style="height:40px"></textarea></div>"#);
    let bottom = |id: &str| border_rect(&doc, id).bottom();
    for id in ["t", "f", "s", "d", "a"] {
        assert_eq!(bottom(id), bottom("c"), "#{id} bottom edge");
    }
}

/// A size-contained `vertical-rl` inline-block holding text is sized as if
/// empty in both axes: `contain-intrinsic-inline-size` gives its inline
/// (vertical) size and its width, the block axis, is 0px (Chrome 155,
/// `cv/vt/v.html` v7 in the content-visibility row: 0px, not 29px).
#[test]
fn size_contained_vertical_inline_block_with_text_has_no_block_size() {
    let doc = laid_out(r#"<style>#v{display:inline-block;writing-mode:vertical-rl;contain:size;
        contain-intrinsic-inline-size:44px;border:1px solid}</style><div><div id=v>text</div></div>"#);
    let rect = border_rect(&doc, "v");
    assert_eq!((rect.w, rect.h), (2.0, 46.0));
}

/// An empty size-contained `overflow: scroll` box reserves both classic
/// scrollbars whether it is an inline-block, a flex item or a block (WPT
/// `contain-size-flexbox-002`: the flex and inline lines look the same).
#[test]
fn size_contained_scroll_boxes_reserve_both_bars_in_every_formatting_context() {
    let doc = laid_out(r#"<style>.s{vertical-align:top;display:inline-block;contain:size;overflow:scroll;
        border:1px solid}</style>
        <div style="display:flex;line-height:1"><div id=f class=s></div></div>
        <div style="line-height:1"><div id=i class=s></div></div>
        <div id=b class=s style="display:block;width:max-content"></div>"#);
    let f = border_rect(&doc, "f");
    let i = border_rect(&doc, "i");
    let b = border_rect(&doc, "b");
    assert_eq!((f.w, f.h), (12.0, 12.0), "flex item: 1px borders around two 10px bars");
    assert_eq!((b.w, b.h), (f.w, f.h), "block matches the flex item");
    // The shrink-to-fit inline-block reserves both bars too (WPT
    // `contain-size-inline-block-003`, `-scrollbars-002`).
    assert_eq!((i.w, i.h), (f.w, f.h), "inline-block matches the flex item");
}

#[test]
fn empty_uncontained_inline_block_scrollers_reserve_the_horizontal_bar() {
    // CSS 2.1 §11.1.1: an auto block size makes room for the horizontal bar
    // whether or not the scroller has content or containment; the reference of
    // WPT `contain-size-scrollbars-001` is this empty uncontained inline-block.
    let doc = laid_out(r#"<style>.s{vertical-align:top;display:inline-block;overflow:scroll;
        border:1px solid}</style>
        <div style="line-height:1"><div id=e class=s></div></div>
        <div style="line-height:1"><div id=c class=s style="contain:size">x</div></div>
        <div style="line-height:1"><div id=v class=s style="writing-mode:vertical-rl;overflow:hidden;overflow-x:scroll;width:100px"></div></div>"#);
    let e = border_rect(&doc, "e");
    assert_eq!((e.w, e.h), (12.0, 12.0), "1px borders around two 10px bars");
    let c = border_rect(&doc, "c");
    assert_eq!((c.w, c.h), (e.w, e.h), "matches the contained box");
    // In a vertical box the auto height is the inline size; the bar still
    // takes it (WPT `css-overflow/overflow-scroll-intrinsic-001`).
    let v = border_rect(&doc, "v");
    assert_eq!((v.w, v.h), (102.0, 12.0), "vertical-rl: the bar sits in the auto height");
}

#[test]
fn layout_containment_leaves_a_non_atomic_inline_alone() {
    // css-contain-2 §3.3: layout containment does not apply to non-atomic
    // inline boxes, so a `contain: layout` span wrapping a block is still
    // split around it and the block keeps its margins (WPT
    // `contain-layout-independent-formatting-context-003`).
    let html = |contain: &str| format!(r#"<style>body{{margin:0;font:16px/20px 'Rune Cache Fixture'}}
        .w{{border:4px solid}}</style>
        <div id=w class=w><span style="margin:16px 0;{contain}"><div id=d style="margin:16px 0">Text</div></span></div>"#);
    let plain = laid_out(&html(""));
    let contained = laid_out(&html("contain:layout"));
    assert_eq!(border_rect(&contained, "d"), border_rect(&plain, "d"), "the block keeps its place");
    assert_eq!(border_rect(&contained, "w"), border_rect(&plain, "w"), "the wrapper keeps its height");
    assert_eq!(border_rect(&contained, "d").y, 20.0, "the top margin sits inside the border");
}

#[test]
fn layout_contained_buttons_align_on_their_content_box_and_selects_on_their_margin_edge() {
    // css-contain-2 §3.3: a layout-contained control has no baseline from
    // its contents. A select and an inline-block synthesize one from their
    // bottom margin edge; a button keeps its content-box baseline (WPT
    // `contain-layout-button-001.tentative` assert, Chrome 156: the button's
    // content bottom and the select's margin bottom share the line's
    // baseline, so `contain-layout-select-001.tentative` fails in Chrome too).
    let doc = laid_out(r#"<style>body{margin:0;font:16px/20px 'Rune Cache Fixture'}
        .c{appearance:none;contain:layout;width:20px;height:20px;border:2px solid;margin:5px;padding:2px;
           display:inline-block;color:transparent}</style>
        <div>x<button id=b class=c>b</button><select id=s class=c></select><div id=i class=c></div>x</div>"#);
    let content_bottom = |id: &str| doc.get_box_by_id(doc.get_element_by_id(id).unwrap()).unwrap()
        .layout.content_rect.bottom();
    let b = content_bottom("b");
    let s = border_rect(&doc, "s");
    let i = border_rect(&doc, "i");
    assert_eq!(b, i.bottom() + 5.0, "button content bottom {b} vs inline-block margin bottom {i:?}");
    assert_eq!(s.bottom(), i.bottom(), "select {s:?} vs inline-block {i:?}");
}

/// A size-contained `overflow: auto` box is sized as if empty: its wide
/// content shows no `auto` bar that grows its auto height, in block or
/// inline formatting, while an always-present bar still takes its space
/// and an uncontained box grows by it (Chrome 156 with 10px classic bars:
/// 64x4, 64x14 and 64x34; WPT `contain-size-block-003`,
/// `contain-size-inline-block-003`).
#[test]
fn size_contained_auto_scrollers_do_not_grow_by_their_auto_bar() {
    let doc = laid_out(r#"<style>body{margin:0}.c{overflow:auto;border:2px solid;width:60px}
        .w{width:100px;height:20px}</style>
        <div class=c id=a><div class=w></div></div>
        <div class=c id=b style="contain:size"><div class=w></div></div>
        <div class=c id=d style="contain:size;display:inline-block"><div class=w></div></div>
        <div class=c id=t style="contain:size;display:inline-block">wide wide wide wide wide</div>
        <div class=c id=e style="contain:size;overflow:scroll"><div class=w></div></div>
        <div class=c id=f style="contain:size;overflow:scroll;display:inline-block"><div class=w></div></div>"#);
    assert_eq!(border_rect(&doc, "a").h, 34.0, "uncontained");
    assert_eq!(border_rect(&doc, "b").h, 4.0, "contained block");
    assert_eq!(border_rect(&doc, "d").h, 4.0, "contained inline-block");
    assert_eq!(border_rect(&doc, "t").h, 4.0, "contained inline-block with text");
    assert_eq!(border_rect(&doc, "e").h, 14.0, "contained scroll block");
    assert_eq!(border_rect(&doc, "f").h, 14.0, "contained scroll inline-block");
}

/// An empty button has no content baseline and sits with its content-box
/// bottom on the line's baseline, like a layout-contained one, whatever its
/// overflow (Chrome 156: a 30px button with 5px borders and 10px padding is
/// 15px below the baseline; WPT `contain-layout-button-002.tentative`).
#[test]
fn empty_and_layout_contained_buttons_align_their_content_box_bottom() {
    let doc = laid_out(r#"<style>body{margin:0;font:20px/40px 'Rune Cache Fixture'}
        button{border:5px solid green;padding:10px;margin-bottom:2px;width:20px;height:20px}
        span{display:inline-block;width:5px;height:0}</style>
        <div>x<span id=s></span><button id=a></button><button id=b style="contain:layout"></button><button
        id=c style="overflow:hidden"></button><button id=d style="width:60px;height:60px"></button></div>"#);
    let baseline = border_rect(&doc, "s").bottom();
    for id in ["a", "b", "c", "d"] {
        let content = doc.get_box_by_id(doc.get_element_by_id(id).unwrap()).unwrap().layout.content_rect;
        assert_eq!(content.bottom(), baseline, "{id}: content box {content:?}");
    }
}

/// A 0x0 inline-block holding a block still sits on its line between its
/// margins (WPT `contain-size-fieldset-001`: a size-contained inline-block
/// fieldset with a legend; the same box without containment, width and
/// height 0, Chrome 156).
#[test]
fn empty_inline_blocks_with_block_children_keep_their_place_on_the_line() {
    let doc = laid_out(r#"<style>body{margin:0;font:16px/20px 'Rune Cache Fixture'}
        .c{contain:size;display:inline-block;border:none;padding:0;margin:0 2px}</style>
        <div id=p1>before<fieldset id=a class=c><legend>legend</legend></fieldset>after</div>
        <div id=p2>before<span id=b style="display:inline-block;width:0;height:0;margin:0 2px"><div>x</div></span>after</div>
        <div id=p3>before<fieldset id=r class=c></fieldset>after</div>"#);
    let reference = border_rect(&doc, "r");
    assert!(reference.x > 10.0, "the empty fieldset follows the text: {reference:?}");
    for (id, p) in [("a", "p1"), ("b", "p2")] {
        let rect = border_rect(&doc, id);
        let line_top = border_rect(&doc, p).y;
        assert_eq!(rect.x, reference.x, "{id} {rect:?} vs {reference:?}");
        assert!(rect.y >= line_top, "{id} sits in its own line: {rect:?}");
    }
}
