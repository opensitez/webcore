//! css-anchor-position-1 §4: the anchor's rectangle in the containing block's
//! coordinate space (transforms below the containing block, fragments), and
//! §6 `position-visibility: anchors-valid` with the clipping of anchors in
//! out-of-flow boxes.

use crate::Renderer;
use crate::types::Rect;

fn load(html: &str) -> crate::Document {
    let mut renderer = Renderer::new();
    renderer.load_html(&format!("<!doctype html><style>body{{margin:0}}</style>{html}"), 400.0)
}

fn border_rect(doc: &crate::Document, id: &str) -> Rect {
    let node = doc.get_element_by_id(id).unwrap();
    doc.find_webcore(node).unwrap().layout.border_rect
}

fn assert_rect(actual: Rect, expected: (f32, f32, f32, f32), what: &str) {
    let close = |a: f32, b: f32| (a - b).abs() < 0.51;
    assert!(close(actual.x, expected.0) && close(actual.y, expected.1) && close(actual.w, expected.2)
        && close(actual.h, expected.3), "{what}: {actual:?}, expected {expected:?}");
}

/// WPT `css-anchor-position/transform-002`/`-009` (Chrome 156): `anchor()`
/// and `anchor-size()` read the anchor's border box after its transform.
#[test]
fn anchor_functions_read_the_transformed_anchor_box() {
    let doc = load("<div style='padding-left:200px;padding-top:100px'>\
        <div id=a style='width:50px;height:25px;transform:translate(-200px,-100px) scale(2);transform-origin:0 0;anchor-name:--a'></div>\
        <div id=t style='position:absolute;left:anchor(--a left);top:anchor(--a bottom);width:anchor-size(--a width);height:anchor-size(--a height)'></div>\
        <div id=p style='position:absolute;position-anchor:--a;position-area:block-end center;width:100%;height:50px'></div></div>");
    assert_rect(border_rect(&doc, "a"), (200.0, 100.0, 50.0, 25.0), "the anchor's own layout box");
    assert_rect(border_rect(&doc, "t"), (0.0, 50.0, 100.0, 50.0), "anchor() against the transformed box");
    assert_rect(border_rect(&doc, "p"), (0.0, 50.0, 100.0, 50.0), "position-area against the transformed box");
}

/// WPT `transform-003`: the transforms of the boxes between the anchor and
/// the containing block apply too, outermost last.
#[test]
fn ancestor_transforms_below_the_containing_block_map_the_anchor() {
    let doc = load("<div style='width:100px;height:40px;transform:scale(2);transform-origin:0 0'>\
        <div style='height:10px'></div>\
        <div id=a style='margin-left:10px;width:20px;height:10px;transform:translate(5px,0);transform-origin:0 0;anchor-name:--a'></div></div>\
        <div id=t style='position:absolute;left:anchor(--a left);top:anchor(--a top);width:anchor-size(--a width);height:anchor-size(--a height)'></div>");
    assert_rect(border_rect(&doc, "t"), (30.0, 20.0, 40.0, 20.0), "anchor through a scaled wrapper");
}

/// WPT `transform-004`: a perspective in the anchor's own transform list
/// projects its box (`perspective(10px) translateZ(-10px)` halves it).
#[test]
fn a_projected_anchor_box_is_its_flattened_bounds() {
    let doc = load("<div style='width:100px;height:100px'>\
        <div id=a style='width:200px;height:100px;transform-origin:0 0;transform:perspective(10px) translateZ(-10px);anchor-name:--a'></div></div>\
        <div id=t style='position:absolute;position-anchor:--a;position-area:block-end center;width:anchor-size(width);height:anchor-size(height)'></div>");
    assert_rect(border_rect(&doc, "t"), (0.0, 50.0, 100.0, 50.0), "block-end of the projected anchor");
}

/// WPT `anchor-position-multicol-*`: an anchor split between columns is, for
/// a containing block outside the multicol, the bounding box of its fragments.
#[test]
fn a_fragmented_anchor_is_the_bounding_box_of_its_fragments() {
    let doc = load("<div style='position:relative;width:300px;height:200px'>\
        <div style='columns:2;column-gap:10px;column-fill:auto;width:110px;height:40px'>\
        <div style='height:30px'></div><div id=a style='height:20px;anchor-name:--a'></div></div>\
        <div id=t style='position:absolute;left:anchor(--a left);top:anchor(--a top);width:anchor-size(--a width);height:anchor-size(--a height)'></div></div>");
    let anchor = doc.get_element_by_id("a").unwrap();
    let fragments = doc.find_webcore(anchor).unwrap().layout.box_fragments.clone();
    assert_eq!(fragments.len(), 2, "the anchor breaks between the columns: {fragments:?}");
    assert_rect(border_rect(&doc, "t"), (0.0, 0.0, 110.0, 40.0), "union of both fragments");
}

/// WPT `position-visibility-anchors-visible-clip`: an absolutely positioned
/// box is clipped only by the scroll containers from its containing block
/// up, so an anchor in it is not hidden by an `overflow: hidden` box it
/// escapes.
#[test]
fn an_anchor_in_an_out_of_flow_box_escapes_the_clips_below_its_containing_block() {
    let doc = load("<div style='overflow:hidden;height:0'><div style='position:absolute;top:50px;width:100px;height:100px'>\
        <div id=a style='anchor-name:--foo;height:20px'></div></div></div>\
        <div id=t style='position:absolute;left:anchor(left);top:anchor(bottom);position-anchor:--foo;width:10px;height:10px'></div>");
    let target = doc.get_element_by_id("t").unwrap();
    let style = &doc.find_webcore(target).unwrap().style;
    assert!(style.text.visibility && !style.rare().position_visibility_hidden, "the anchor is not clipped");
    assert_rect(border_rect(&doc, "t"), (0.0, 70.0, 10.0, 10.0), "placed below the anchor");
}

/// `position-visibility: anchors-valid` (WPT `position-visibility-anchor-valid.tentative`,
/// `-anchors-valid.tentative`): a box whose anchor function or default anchor
/// finds no acceptable anchor is hidden; one whose anchors resolve shows.
#[test]
fn anchors_valid_hides_a_box_whose_anchors_are_not_found() {
    let mut doc = load("<div style='position:relative;width:300px;height:300px'>\
        <div id=a style='anchor-name:--a1;width:100px;height:100px'></div>\
        <div id=ok style='position:absolute;position-visibility:anchors-valid;position-anchor:--a1;position-area:block-end;width:100px;height:100px'></div>\
        <div id=missing style='position:absolute;position-visibility:anchor-valid;position-area:block-end;inset:0;top:anchor(--does-not-exist bottom);width:100px;height:100px'></div>\
        <div id=fallback style='position:absolute;position-visibility:anchors-valid;top:anchor(--nope bottom, 10px);width:10px;height:10px'></div>\
        <div id=named style='position:absolute;position-visibility:anchors-valid;position-anchor:--nope;top:0;width:10px;height:10px'></div></div>");
    let hidden = |id: &str| {
        let node = doc.get_element_by_id(id).unwrap();
        doc.find_webcore(node).unwrap().style.rare().position_visibility_hidden
    };
    assert!(!hidden("ok"), "resolved anchors keep the box visible");
    assert!(hidden("missing"), "an anchor() naming no anchor hides the box");
    assert!(hidden("fallback"), "a fallback does not make the reference valid");
    assert!(hidden("named"), "a missing default anchor hides the box");
    drop(hidden);
    let node = doc.get_element_by_id("ok").unwrap();
    assert_eq!(doc.computed_style_property(node, "position-visibility"), "anchors-valid");
}

/// WPT `position-visibility-no-overflow-stacked-child`, `-nested`: a box
/// hidden by `position-visibility` is strongly hidden, so its positioned
/// descendants (stacking contexts included) paint nothing.
#[test]
fn positioned_descendants_of_a_hidden_box_paint_nothing() {
    let html = "<!doctype html><style>body{margin:0}</style><div style='position:relative;width:200px;height:100px'>\
        <div style='anchor-name:--a1;display:inline-block;width:100px;height:60px'></div>\
        <div style='position:absolute;position-visibility:no-overflow;position-anchor:--a1;position-area:block-end;width:100px;height:100px;top:0;left:0;background:red'>\
        <div style='position:absolute;z-index:1;top:-60px;left:100px;width:50px;height:50px;background:red'>\
        <div style='position:absolute;z-index:1;top:0;left:50px;width:20px;height:20px;background:red'></div></div>\
        <div style='position:absolute;position-visibility:no-overflow;width:20px;height:20px;background:red'></div></div></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(html, 300.0);
    let mut pixmap = tiny_skia::Pixmap::new(300, 200).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    let red = pixmap.pixels().iter().filter(|p| { let c = p.demultiply(); c.red() > 150 && c.green() < 100 }).count();
    assert_eq!(red, 0, "nothing under the hidden box paints");
}

/// WPT `position-try-order-include-base`: under a `position-try-order`
/// other than `normal` the base style is one of the ranked options, so a
/// fallback with the larger inset-modified containing block wins even when
/// the base fits (css-anchor-position-1 §5.2).
#[test]
fn position_try_order_ranks_the_base_style_with_the_fallbacks() {
    let doc = load("<style>@position-try --custom-bottom { top: anchor(bottom); bottom: unset; }</style>\
        <div style='position:absolute;top:100px;width:50px;height:50px;anchor-name:--my-anchor'></div>\
        <div id=t style='position:fixed;position-anchor:--my-anchor;position-try:most-height --custom-bottom;bottom:anchor(top);width:50px;height:50px'></div>");
    assert_rect(border_rect(&doc, "t"), (0.0, 150.0, 50.0, 50.0), "the taller option below the anchor");
}

/// WPT `position-anchor-match-parent-rendering`: `match-parent` takes the
/// parent's default anchor, through a chain of `match-parent` parents, and
/// none when the parent has none or is not absolutely positioned.
/// `position-anchor-normal-001`: `normal` is the implicit anchor, like `auto`,
/// and a unitless `0` fallback is a length.
#[test]
fn match_parent_and_normal_default_anchors() {
    let case = |id: &str, parent: &str| format!("<div style='position:relative;width:122px;height:102px'>\
        <div style='position:absolute;anchor-name:--a;left:20px;top:20px;width:50px;height:20px'></div>\
        <div style='{parent}'><div id={id} style='position:fixed;position-anchor:match-parent;left:anchor(right, 20px);top:anchor(bottom, 70px);width:20px;height:20px'></div></div></div>");
    let html = [
        case("a", "position:fixed;inset:0;position-anchor:--a"),
        case("b", "position:fixed;inset:0;position-anchor:none"),
        case("c", "position:static;position-anchor:--a"),
        case("d", "position:relative;position-anchor:--a"),
        format!("<div style='position:relative;width:122px;height:102px'>\
            <div style='position:absolute;anchor-name:--a;left:20px;top:20px;width:50px;height:20px'></div>\
            <div style='position:fixed;inset:0;position-anchor:--a'><div style='position:fixed;inset:0;position-anchor:match-parent'>\
            <div id=e style='position:fixed;position-anchor:match-parent;left:anchor(right, 20px);top:anchor(bottom, 70px);width:20px;height:20px'></div></div></div></div>"),
        "<div style='position:relative;width:100px;height:100px'><div style='width:20px;height:100px;margin-left:80px;anchor-name:--n' id=n></div></div>\
         <style>#n::before{content:'';position:absolute;position-anchor:normal;right:anchor(left, 20px);bottom:anchor(bottom, 0);width:80px;height:50px}</style>".to_owned(),
    ].join("");
    let doc = load(&html);
    // Each case sits at its own y offset; compare the probe's position inside its case.
    let case_rect = |id: &str| {
        let node = doc.get_element_by_id(id).unwrap();
        let rect = doc.find_webcore(node).unwrap().layout.border_rect;
        (rect.x, rect.y % 102.0)
    };
    assert_eq!(case_rect("a"), (70.0, 40.0), "the parent's default anchor");
    assert_eq!(case_rect("b"), (20.0, 70.0), "the parent has none: fallbacks");
    assert_eq!(case_rect("c"), (20.0, 70.0), "a static parent has no default anchor");
    assert_eq!(case_rect("d"), (20.0, 70.0), "a relative parent has no default anchor");
    assert_eq!(case_rect("e"), (70.0, 40.0), "a chain of match-parent parents");
    let n = doc.get_element_by_id("n").unwrap();
    let before = doc.find_webcore(n).unwrap().children.iter().find(|child| child.is_pseudo_element())
        .map(|child| child.layout.border_rect).expect("::before");
    // The last container starts at y = 5 × 102.
    assert_rect(before, (0.0, 560.0, 80.0, 50.0), "normal: the implicit anchor, and `0` as a fallback");
}

/// WPT `no-anchor-anchor-center`: `anchor-center` without a default anchor
/// (the named one is not acceptable) behaves as `center`.
#[test]
fn anchor_center_without_a_default_anchor_centers() {
    let doc = load("<div style='anchor-name:--d;width:100px'>anchor</div>\
        <div style='position:fixed;top:20px;left:50px;width:300px;height:200px'>\
        <div id=t style='position-anchor:--d;left:10px;right:10px;position:absolute;justify-self:anchor-center;width:80px;height:20px'></div></div>");
    assert_rect(border_rect(&doc, "t"), (160.0, 20.0, 80.0, 20.0), "centered between the insets");
}

/// WPT `under-invalidation`: the base placement overflows its inset-modified
/// containing block (150px of `min-height` in 90px), so the `@position-try`
/// fallback's `min-height` applies and stays applied.
#[test]
fn a_fallback_rules_sizes_stay_applied() {
    let doc = load("<style>@position-try --fallback { min-height: 90px; }</style>\
        <div style='position:relative;width:100px;height:100px'>\
        <div style='position:absolute;anchor-name:--a;width:100px;height:10px;top:90px'></div>\
        <div id=t style='position:absolute;width:100px;min-height:150px;bottom:anchor(--a top);position-try-fallbacks:--fallback'></div></div>");
    assert_rect(border_rect(&doc, "t"), (0.0, 0.0, 100.0, 90.0), "the fallback's min-height");
}

/// WPT `anchor-center-overflow-002`/`-003`: a box centered on its anchor
/// that overflows is shifted within the containing block, not only the
/// inset-modified one, and one too large for the block starts at its edge.
#[test]
fn anchor_center_overflow_shifts_within_the_containing_block() {
    let doc = load("<div style='position:relative;width:80px;height:80px'>\
        <div style='position:absolute;anchor-name:--tl;top:0;left:0;width:6px;height:6px;margin:16px'></div>\
        <div id=tl style='position:absolute;position-anchor:--tl;place-self:anchor-center;width:70px;height:70px;margin:2px;inset:6px'></div>\
        <div style='position:absolute;anchor-name:--br;bottom:0;right:0;width:6px;height:6px;margin:16px'></div>\
        <div id=br style='position:absolute;position-anchor:--br;place-self:anchor-center;width:70px;height:70px;margin:2px;inset:6px'></div>\
        <div id=big style='position:absolute;position-anchor:--br;place-self:anchor-center;width:86px;height:86px;margin:2px;inset:0'></div></div>");
    assert_rect(border_rect(&doc, "tl"), (2.0, 2.0, 70.0, 70.0), "shifted to the block's start");
    assert_rect(border_rect(&doc, "br"), (8.0, 8.0, 70.0, 70.0), "shifted to the block's end");
    assert_rect(border_rect(&doc, "big"), (2.0, 2.0, 86.0, 86.0), "too large: at the start edge");
    // WPT `anchor-center-overflow-001`/`-004`: a box that fits its
    // inset-modified containing block is shifted back inside that block.
    let doc = load("<div style='position:relative;width:80px;height:80px'>\
        <div style='position:absolute;anchor-name:--tl;top:0;left:0;width:6px;height:6px;margin:16px'></div>\
        <div id=fits style='position:absolute;position-anchor:--tl;place-self:anchor-center;width:46px;height:46px;margin:2px;inset:6px'></div>\
        <div style='position:absolute;anchor-name:--o;top:0;left:0;width:6px;height:6px;margin:10px'></div>\
        <div id=out style='position:absolute;position-anchor:--o;place-self:anchor-center;width:46px;height:46px;margin:2px;inset:-10px'></div></div>");
    assert_rect(border_rect(&doc, "fits"), (8.0, 8.0, 46.0, 46.0), "held by the inset-modified block");
    assert_rect(border_rect(&doc, "out"), (-8.0, -8.0, 46.0, 46.0), "held by the overflowing inset-modified block");
}

/// WPT `anchor-center-no-default`: `anchor-center` without a default anchor
/// leaves a statically positioned axis at its static position.
#[test]
fn anchor_center_without_an_anchor_keeps_the_static_position() {
    let doc = load("<div id=t style='position:absolute;align-self:anchor-center;justify-self:anchor-center;width:80px;height:20px'></div>");
    assert_rect(border_rect(&doc, "t"), (0.0, 0.0, 80.0, 20.0), "static position");
}

/// WPT `position-anchor-normal-pseudo-element-implicit-002`: `normal` reaches
/// the implicit anchor only through `position-area`; a bare `anchor()` is
/// invalid and the inset stays `auto`.
#[test]
fn position_anchor_normal_needs_a_position_area() {
    let doc = load("<style>.a { width: 100px; height: 100px; } \
        .a::after { content: ''; position: absolute; width: 100px; height: 50px; position-anchor: normal; top: anchor(bottom); } \
        .b::after { position-area: block-end; }</style>\
        <div id=a class=a></div><div id=b class='a b'></div>");
    let after = |id: &str| {
        let node = doc.get_element_by_id(id).unwrap();
        doc.find_webcore(node).unwrap().children.iter().find(|c| c.is_pseudo_element()).map(|c| c.layout.border_rect).unwrap()
    };
    assert_rect(after("a"), (0.0, 0.0, 100.0, 50.0), "static position: anchor() invalid without an anchor");
    assert_rect(after("b"), (0.0, 200.0, 100.0, 50.0), "block-end area below the originating element");
}

/// WPT `position-area-overflow-icb-001..004`: in the initial containing
/// block a box that overflows its area is shifted back only where scrolling
/// could not reach it. Downward and inline-end overflow of an absolutely
/// positioned box grows the scrollable area, so it stays; a fixed box is
/// held within the document's extent (here the 400x700 viewport).
#[test]
fn icb_overflow_shifts_only_toward_unreachable_sides() {
    let doc = load("<div style='position:absolute;anchor-name:--a;top:500px;left:100px;width:40px;height:40px'></div>\
        <div id=below style='position:absolute;position-anchor:--a;position-area:bottom;width:40px;height:300px'></div>\
        <div id=above style='position:absolute;position-anchor:--a;position-area:top;width:40px;height:600px'></div>\
        <div id=right style='position:absolute;position-anchor:--a;position-area:right;width:500px;height:40px'></div>\
        <div id=left style='position:absolute;position-anchor:--a;position-area:left;width:300px;height:40px'></div>\
        <div id=fixed style='position:fixed;position-anchor:--a;position-area:bottom;width:40px;height:300px'></div>");
    assert_rect(border_rect(&doc, "below"), (100.0, 540.0, 40.0, 300.0), "downward overflow is scrollable");
    assert_rect(border_rect(&doc, "above"), (100.0, 0.0, 40.0, 600.0), "upward overflow is unreachable");
    assert_rect(border_rect(&doc, "right"), (140.0, 500.0, 500.0, 40.0), "inline-end overflow is scrollable");
    assert_rect(border_rect(&doc, "left"), (0.0, 500.0, 300.0, 40.0), "inline-start overflow is unreachable");
    assert_rect(border_rect(&doc, "fixed"), (100.0, 400.0, 40.0, 300.0), "a fixed box stays within the document");
}


/// css-position-3 §4.4 (Chrome 156, probe `al.html`): with both insets on an
/// axis set, `start`/`end`/`center`/`left`/`self-end` place the box in its
/// inset-modified containing block and an auto size fits the content;
/// `normal`/`auto` keep the inset equation (stretch, or the start edge for a
/// definite size, the end edge under rtl), the parent's `*-items` do not
/// apply, and auto margins still take the free space.
#[test]
fn abspos_self_alignment_places_the_box_in_its_inset_modified_containing_block() {
    let cell = |inner: &str, style: &str| format!("<div style='position:relative;width:100px;height:100px;{style}'>{inner}</div>");
    let doc = load(&[
        cell("<div id=a style='position:absolute;inset:0;width:20px;height:20px'></div>", "justify-items:center;align-items:end"),
        cell("<div id=b style='position:absolute;inset:0;width:20px;height:20px;justify-self:center;align-self:end'></div>", ""),
        cell("<div id=c style='position:absolute;inset:0;justify-self:center;align-self:end'><div style='width:16px;height:18px'></div></div>", ""),
        cell("<div id=d style='position:absolute;inset:0 10px;width:20px;height:20px;justify-self:end;margin-left:auto'></div>", ""),
        cell("<div id=e style='position:absolute;inset:0;width:20px;height:20px;justify-self:normal'></div>", "direction:rtl"),
        cell("<div id=h style='position:absolute;inset:0;width:20px;height:20px;justify-self:left;align-self:self-end'></div>", ""),
        cell("<div id=i style='position:absolute;left:0;width:20px;height:20px;justify-self:end'></div>", ""),
        cell("<div id=j style='position:absolute;inset:0;width:20px;height:20px;justify-self:stretch;margin:5px'></div>", ""),
        cell("<div id=s style='position:absolute;inset:0'></div>", ""),
    ].concat());
    assert_rect(border_rect(&doc, "a"), (0.0, 0.0, 20.0, 20.0), "auto ignores the parent's *-items");
    assert_rect(border_rect(&doc, "b"), (40.0, 180.0, 20.0, 20.0), "center / end");
    assert_rect(border_rect(&doc, "c"), (42.0, 282.0, 16.0, 18.0), "an aligned auto size fits the content");
    assert_rect(border_rect(&doc, "d"), (70.0, 300.0, 20.0, 20.0), "auto margins win over justify-self");
    assert_rect(border_rect(&doc, "e"), (80.0, 400.0, 20.0, 20.0), "normal under rtl keeps the end edge");
    assert_rect(border_rect(&doc, "h"), (0.0, 580.0, 20.0, 20.0), "left / self-end");
    assert_rect(border_rect(&doc, "i"), (0.0, 600.0, 20.0, 20.0), "one auto inset: no alignment");
    assert_rect(border_rect(&doc, "j"), (5.0, 705.0, 20.0, 20.0), "stretch with a definite size starts");
    assert_rect(border_rect(&doc, "s"), (0.0, 800.0, 100.0, 100.0), "normal stretches an auto size");
}

/// css-position-3 §4.4 overflow (Chrome 156): a box larger than its
/// inset-modified containing block is held inside the containing block when
/// it fits there, else starts at the inset-modified block's start; `unsafe`
/// keeps the plain alignment and `safe` starts.
#[test]
fn abspos_self_alignment_overflow_defaults_to_the_containing_block() {
    let cell = |inner: &str| format!("<div style='position:relative;width:100px;height:100px'>{inner}</div>");
    let doc = load(&[
        cell("<div id=f style='position:absolute;inset:0;width:200px;height:20px;justify-self:center'></div>"),
        cell("<div id=g style='position:absolute;inset:0;width:200px;height:20px;justify-self:unsafe center'></div>"),
        cell("<div id=k style='position:absolute;inset:0 40px;width:60px;height:20px;justify-self:end'></div>"),
        cell("<div id=l style='position:absolute;inset:0 40px;width:60px;height:20px;justify-self:unsafe end'></div>"),
        cell("<div id=m style='position:absolute;inset:0 40px;width:60px;height:20px;justify-self:safe end'></div>"),
    ].concat());
    assert_rect(border_rect(&doc, "f"), (0.0, 0.0, 200.0, 20.0), "too wide for the containing block: start");
    assert_rect(border_rect(&doc, "g"), (-50.0, 100.0, 200.0, 20.0), "unsafe center overflows both sides");
    assert_rect(border_rect(&doc, "k"), (0.0, 200.0, 60.0, 20.0), "end overflows the start but stays in the containing block");
    assert_rect(border_rect(&doc, "l"), (0.0, 300.0, 60.0, 20.0), "unsafe end overflows the start");
    assert_rect(border_rect(&doc, "m"), (40.0, 400.0, 60.0, 20.0), "safe end starts");
}

/// css-anchor-position-1 §3.1.3 (WPT `position-area-alignment-inset-001`,
/// `position-visibility-anchors-valid`, `auto-margins-position-area`): in a
/// position area an auto inset is 0, `normal` aligns toward a lone non-auto
/// inset, with both insets set it is the area's default, and auto margins
/// are 0 on an aligned axis.
#[test]
fn position_area_aligns_within_its_insets() {
    let doc = load("<div style='position:relative;width:300px;height:300px'>\
        <div style='position:absolute;left:100px;top:100px;width:100px;height:100px;anchor-name:--a'></div>\
        <div id=tr style='position:absolute;position-anchor:--a;position-area:top left;top:0;right:0;border:5px solid'></div>\
        <div id=bl style='position:absolute;position-anchor:--a;position-area:top left;bottom:0;left:0;border:5px solid'></div>\
        <div id=sa style='position:absolute;position-anchor:--a;position-area:block-end;inset:0;width:20px;height:20px'></div>\
        <div id=am style='position:absolute;position-anchor:--a;position-area:span-all;inset:0;width:20px;height:20px;margin:auto 0 0 auto'></div>\
        </div>");
    assert_rect(border_rect(&doc, "tr"), (90.0, 0.0, 10.0, 10.0), "top/right set: toward the top right of the area");
    assert_rect(border_rect(&doc, "bl"), (0.0, 90.0, 10.0, 10.0), "bottom/left set: toward the bottom left");
    assert_rect(border_rect(&doc, "sa"), (140.0, 200.0, 20.0, 20.0), "inset:0 keeps the area's anchor-center");
    assert_rect(border_rect(&doc, "am"), (140.0, 140.0, 20.0, 20.0), "auto margins are 0 in an area");
}

/// WPT `anchor-position-inline-008` (Chrome 156: 0 24 220 67): a block
/// inside an inline anchor (block-in-inline) belongs to the anchor, whose
/// rectangle then spans the line width, not only the inline's line pieces.
#[test]
fn a_block_inside_an_inline_anchor_widens_it_to_the_line() {
    let doc = load("<div style='width:220px;font:20px/1 monospace'><div style='position:relative'>\
        <span style='display:inline-block;width:220px;height:20px'></span><span style='anchor-name:--a'>\
        <span style='display:inline-block;width:100px;height:20px'></span><div style='width:120px;height:20px'></div>\
        <span style='display:inline-block;width:80px;height:20px'></span></span>\
        <span id=t style='position:absolute;position-anchor:--a;left:anchor(left);top:anchor(top);width:anchor-size(width);height:anchor-size(height)'></span></div></div>");
    let rect = border_rect(&doc, "t");
    assert!((rect.x - 0.0).abs() < 0.51 && (rect.w - 220.0).abs() < 0.51, "the anchor spans the line: {rect:?}");
}

/// WPT `position-visibility-anchors-visible-chained-004`: a box anchored to
/// an anchor inside a chained, scroll-compensated box hides while the chain's
/// first anchor is scrolled out and shows again once it is scrolled back.
#[test]
fn a_chained_anchor_scrolled_away_and_back_shows_its_box_again() {
    let html = "<!doctype html><style>body{margin:0}\
        #sc{overflow:hidden scroll;scrollbar-width:none;width:300px;height:100px}\
        .anchored{position-visibility:anchors-visible;position-area:bottom center;width:100px;height:50px;position:absolute;inset:0}</style>\
        <div id=sc><div style='anchor-name:--a1;width:100px;height:100px'></div><div style='height:100px'></div>\
        <div id=chained class=anchored style='position-anchor:--a1'><div style='anchor-name:--a2;width:100px;height:50px'></div></div>\
        <div id=target class=anchored style='position-anchor:--a2'></div></div>";
    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(html), 800.0, 600.0);
    let visible = |frame: &crate::frame::EngineFrame, id: &str| {
        let node = frame.doc.get_element_by_id(id).unwrap();
        let layout = frame.doc.find_webcore(node).unwrap();
        (layout.style.text.visibility, layout.layout.border_rect.y)
    };
    frame.update_frame();
    assert_eq!(visible(&frame, "target"), (true, 150.0), "initially visible below the chained box");
    let scroller = frame.doc.get_element_by_id("sc").unwrap();
    frame.doc.element_scroll_to(scroller, 0.0, 100.0);
    frame.update_frame();
    assert!(!visible(&frame, "chained").0 && !visible(&frame, "target").0, "both hide with --a1 scrolled out");
    frame.doc.element_scroll_to(scroller, 0.0, 0.0);
    frame.update_frame();
    assert!(visible(&frame, "chained").0, "the chained box shows again");
    assert_eq!(visible(&frame, "target"), (true, 150.0), "and so does the target");
}

/// WPT `anchor-scroll-chained-001`: a box anchored to a scroll-compensated
/// box follows the same scroll once, not twice.
#[test]
fn a_box_anchored_to_a_compensated_box_compensates_once() {
    let html = "<!doctype html><style>body{margin:0}div{width:100px;height:100px}#sc{overflow:scroll}\
        #a1{position:absolute;position-anchor:--a1;left:anchor(left);top:anchor(bottom);anchor-name:--a2}\
        #a2{position:absolute;position-anchor:--a2;left:anchor(left);top:anchor(bottom)}</style>\
        <div id=sc><div style='height:230px'></div><div style='anchor-name:--a1;height:20px'></div><div style='height:230px'></div></div>\
        <div id=a1></div><div id=a2></div>";
    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(html), 800.0, 600.0);
    let y = |frame: &crate::frame::EngineFrame, id: &str| {
        let node = frame.doc.get_element_by_id(id).unwrap();
        frame.doc.find_webcore(node).unwrap().layout.border_rect.y
    };
    frame.update_frame();
    let scroller = frame.doc.get_element_by_id("sc").unwrap();
    frame.doc.element_scroll_to(scroller, 0.0, 200.0);
    frame.update_frame();
    assert_eq!((y(&frame, "a1"), y(&frame, "a2")), (50.0, 150.0));
}

/// css-anchor-position-1 §3.1 (WPT `position-area-anchor-outside`,
/// `position-area-alignment-inset-001`): two axis-less keywords are block
/// then inline, so `center span-all` is the center row across the inline
/// axis and `span-all center` the center column.
#[test]
fn two_axis_less_area_keywords_are_block_then_inline() {
    let doc = load("<div style='position:relative;width:300px;height:300px'>\
        <div style='position:absolute;left:100px;top:100px;width:100px;height:100px;anchor-name:--a'></div>\
        <div id=row style='position:absolute;position-anchor:--a;position-area:center span-all;place-self:start;width:20px;height:20px'></div>\
        <div id=col style='position:absolute;position-anchor:--a;position-area:span-all center;place-self:start;width:20px;height:20px'></div>\
        </div>");
    assert_rect(border_rect(&doc, "row"), (0.0, 100.0, 20.0, 20.0), "center span-all");
    assert_rect(border_rect(&doc, "col"), (100.0, 0.0, 20.0, 20.0), "span-all center");
}

/// Probe (ignored): loads each `:`-separated file in `WC_ANCHOR_DUMP` at
/// 800×600 with Ahem, replays its scripts like `probe_wpt_reftests` with
/// `WC_REFTEST_SCRIPT`, and prints every box's border rect, scroll offset and
/// visibility (`H` = hidden by `position-visibility`).
#[test]
#[ignore]
fn probe_anchor_dump() {
    use crate::types::WebCore;
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    for path in std::env::var("WC_ANCHOR_DUMP").unwrap_or_default().split(':').filter(|p| !p.is_empty()) {
        let path = std::path::PathBuf::from(path);
        let mut fonts = webcanvas::fonts::new_font_system();
        let _ = fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf"));
        let html = std::fs::read_to_string(&path).unwrap();
        let root = format!("file://{}/", wpt.display());
        let html = html.replace("href=\"/", &format!("href=\"{root}")).replace("src=\"/", &format!("src=\"{root}"));
        let html = super::script_replay::script_write_anchors(&html);
        let base = format!("file://{}/", path.parent().unwrap().display());
        let mut renderer = Renderer::from_font_system(fonts);
        let mut doc = renderer.load_html_with_base(&html, &base, 800.0, 600.0);
        for _ in 0..100 {
            let fonts = renderer.layout_engine().poll_pending_fonts_budgeted(64, std::time::Duration::from_millis(20));
            if fonts { crate::frame::mark_font_layout_dirty(&mut doc.root); renderer.layout_engine().layout(&mut doc, 800.0); }
            if !renderer.layout_engine().has_pending_fonts() { break; }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let mut frames = Vec::new();
        let replay = super::script_replay::replay_page(&html, &mut doc, &mut renderer, path.parent().unwrap(), &wpt, &mut frames);
        renderer.layout_engine().layout(&mut doc, 800.0);
        fn dump(node: &WebCore, depth: usize, out: &mut String) {
            let r = node.layout.border_rect;
            let id = node.attributes.get("id").map(|id| format!("#{id}")).unwrap_or_default();
            let class = node.attributes.get("class").map(|c| format!(".{c}")).unwrap_or_default();
            let scroll = if node.layout.scroll_left != 0.0 || node.layout.scroll_top != 0.0 {
                format!(" scroll=({},{})", node.layout.scroll_left, node.layout.scroll_top) } else { String::new() };
            let hidden = if node.style.rare().position_visibility_hidden { " H" } else if !node.style.text.visibility { " h" } else { "" };
            out.push_str(&format!("{:indent$}{}{id}{class} [{:.1},{:.1} {:.1}x{:.1}]{scroll}{hidden}\n", "", node.tag,
                r.x, r.y, r.w, r.h, indent = depth * 2));
            for child in &node.children { dump(child, depth + 1, out); }
        }
        let mut out = format!("== {} replay={:?} doc scroll=({},{})\n", path.display(), replay.as_ref().map(|r| r.is_some()),
            doc.scroll_x, doc.scroll_y);
        dump(&doc.root, 0, &mut out);
        eprintln!("{out}");
    }
}

/// css-anchor-position-1 §2.5: a scroll moves anchored boxes on the next
/// style/layout flush, not only in a painted frame. A script that scrolls and
/// then reads geometry sees the compensated box (WPT `anchor-scroll-001`,
/// `anchor-scroll-chained-002`, scrolled by a parser-time script), and a
/// second flush finds nothing stale.
#[test]
fn a_scroll_re_places_anchored_boxes_on_the_next_flush() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html("<!doctype html><style>body{margin:0}</style>\
        <div id=s style='overflow:scroll;width:100px;height:100px'><div style='height:150px'></div>\
        <div id=a style='height:20px;anchor-name:--a'></div><div style='height:300px'></div></div>\
        <div id=t style='position:absolute;position-anchor:--a;top:anchor(bottom);left:0;width:10px;height:10px'></div>", 400.0);
    let t = doc.get_element_by_id("t").unwrap();
    assert_rect(border_rect(&doc, "t"), (0.0, 170.0, 10.0, 10.0), "before the scroll");
    let s = doc.get_element_by_id("s").unwrap();
    doc.element_scroll_to(s, 0.0, 100.0);
    doc.update_computed_style(renderer.layout_engine());
    assert_rect(doc.get_bounding_client_rect(t).unwrap(), (0.0, 70.0, 10.0, 10.0), "after the scroll, no frame");
    assert!(!doc.find_webcore(t).unwrap().style.rare().position_visibility_hidden,
        "the anchor scrolled into view: the box shows");
    assert!(crate::layout::anchor_position::stale_scroll_queries(&doc, &doc.anchor_scroll_deps).is_empty(),
        "the flush recorded the new offsets");
    assert!(!doc.has_dirty_layout(), "nothing left to lay out");
}

/// A box whose base style overflows and that lands on a
/// `position-try-fallbacks` option reaches a stable layout: trying options
/// marks it for relayout while it is placed, but nothing stays dirty, so a
/// static page does not lay out again every frame, and a further layout
/// keeps the chosen option.
#[test]
fn a_box_placed_by_a_fallback_leaves_the_layout_clean() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html("<!doctype html><style>body{margin:0}\
        #t{position:absolute;position-anchor:--a;position-area:bottom;width:50px;height:60px;\
        position-try-fallbacks:flip-block}</style>\
        <div style='position:relative;width:300px;height:300px'><div style='height:230px'></div>\
        <div id=a style='width:50px;height:20px;anchor-name:--a'></div><div id=t></div></div>", 400.0);
    let placed = border_rect(&doc, "t");
    assert!((placed.y - 170.0).abs() < 0.51 && (placed.h - 60.0).abs() < 0.51, "flipped above the anchor: {placed:?}");
    // `has_dirty_layout` walks every box in test builds; the tried box's own
    // flag is checked too, since `attempt` marks it before each placement.
    let t = doc.find_webcore(doc.get_element_by_id("t").unwrap()).unwrap();
    assert!(!t.layout.layout_dirty, "the tried box is laid out clean");
    assert!(!doc.has_dirty_layout(), "no box stays dirty after a fallback placement");
    crate::dom::mark_layout_dirty(&mut doc.root);
    renderer.layout_engine().layout(&mut doc, 400.0);
    assert_rect(border_rect(&doc, "t"), (placed.x, placed.y, placed.w, placed.h), "a second layout keeps the option");
    assert!(!doc.has_dirty_layout(), "still clean");
}

/// css-anchor-position-1 §3.1.3 with css-position-3 §4.4: a `position-area`
/// box with both insets set aligns by the area's default alignment, whose
/// default overflow safety shifts a box overflowing the inset-modified area
/// back into the containing block (WPT `position-visibility-remove-no-overflow`:
/// 50px, as Chrome 156). In a scroll container the reachable overflow past its
/// end edges counts, so the box stays put
/// (`position-visibility-anchors-visible-with-position`).
#[test]
fn an_area_box_with_both_insets_shifts_back_into_its_containing_block() {
    let doc = load("<div style='position:relative;width:400px;height:150px'>\
        <div style='width:100px;height:100px;anchor-name:--a'></div>\
        <div id=t style='position:absolute;position-anchor:--a;position-area:block-end;inset:0;width:100px;height:100px'></div></div>\
        <div style='position:relative;overflow:hidden scroll;width:300px;height:100px'>\
        <div style='width:100px;height:100px;anchor-name:--b'></div><div style='height:100px'></div>\
        <div id=s style='position:absolute;position-anchor:--b;position-area:bottom right;inset:0;width:100px;height:100px'></div></div>");
    assert_eq!(border_rect(&doc, "t").y, 50.0, "held inside the 150px containing block");
    assert_rect(border_rect(&doc, "s"), (100.0, 250.0, 100.0, 100.0), "below the scrollport, reachable by scrolling");
}

/// css-anchor-position-1 §3.2/§4.1: anchor functions are valid only in an
/// absolutely positioned box; on a sticky or relative box they compute to
/// their fallback (WPT `sticky-anchor-position-invalid`; Chrome 156 reports
/// the fallback from `getComputedStyle`). A box that becomes absolutely
/// positioned on restyle resolves the function against its anchor again.
#[test]
fn anchor_functions_outside_absolute_positioning_use_their_fallbacks() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html("<!doctype html><style>body{margin:0}</style>\
        <div style='height:50px'></div><div style='width:10px;height:10px;anchor-name:--a'></div>\
        <div id=s style='position:sticky;top:anchor(--invalid top, 42px);height:10px'></div>\
        <div id=r style='position:relative;top:anchor(--a bottom, 7px);height:10px'></div><div style='height:2000px'></div>", 400.0);
    let s = doc.get_element_by_id("s").unwrap();
    let r = doc.get_element_by_id("r").unwrap();
    let top = &doc.find_webcore(s).unwrap().style.box_.top;
    assert!(!matches!(top, crate::types::CssLength::Anchor(_)), "sticky: computed to the fallback, {top:?}");
    let (w, h) = (doc.viewport_w, doc.viewport_h);
    doc.viewport_scroll_to(0.0, 100.0, w, h);
    assert_eq!(doc.get_bounding_client_rect(s).unwrap().y, 42.0, "sticky: sticks 42px down");
    doc.viewport_scroll_to(0.0, 0.0, w, h);
    assert_eq!(doc.computed_style_property_current(r, "top"), "7px", "relative: the fallback");
    assert_rect(border_rect(&doc, "r"), (0.0, 77.0, 400.0, 10.0), "relative offset by the fallback");
    doc.set_style_property(r, "position", "absolute");
    doc.update_computed_style(renderer.layout_engine());
    assert_eq!(border_rect(&doc, "r").y, 60.0, "absolutely positioned: the anchor's bottom");
    doc.set_style_property(r, "position", "relative");
    doc.update_computed_style(renderer.layout_engine());
    assert_eq!(border_rect(&doc, "r").y, 77.0, "relative again: the fallback");
}

/// Loads `html`, scrolls each `(id, top)` and flushes, as a parser-time
/// script does before the first frame.
fn load_scrolled(html: &str, scrolls: &[(&str, f32)]) -> crate::Document {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(&format!("<!doctype html><style>body{{margin:0}}</style>{html}"), 400.0);
    for (id, top) in scrolls {
        let node = doc.get_element_by_id(id).unwrap();
        doc.element_scroll_to(node, 0.0, *top);
    }
    doc.update_computed_style(renderer.layout_engine());
    doc
}

fn hidden(doc: &crate::Document, id: &str) -> bool {
    doc.find_webcore(doc.get_element_by_id(id).unwrap()).unwrap().style.rare().position_visibility_hidden
}

/// WPT `anchor-scroll-to-sticky-001…004`: a sticky anchor is where it is
/// stuck, so the anchored box follows it, and it is not scrolled out of view.
#[test]
fn a_sticky_anchor_is_found_where_it_sticks() {
    let doc = load_scrolled("<div id=sc style='overflow:scroll;width:100px;height:100px'><div style='height:50px'></div>\
        <div style='position:sticky;top:0;height:20px;anchor-name:--s'></div><div style='height:300px'></div></div>\
        <div id=t style='position:absolute;position-anchor:--s;top:anchor(bottom);left:0;width:10px;height:10px'></div>",
        &[("sc", 200.0)]);
    assert_rect(border_rect(&doc, "t"), (0.0, 20.0, 10.0, 10.0), "below the stuck anchor");
    assert!(!hidden(&doc, "t"), "the stuck anchor is visible");
}

/// WPT `anchor-scroll-chained-003`/`-004`: a box anchored to an anchored box
/// that follows it in tree order still inherits that box's scrollers, and an
/// anchor in a scroller inside the chained box is visible where it shows.
#[test]
fn chained_anchors_compensate_in_either_tree_order() {
    let scroller = "<div id=s1 style='position:relative;overflow:scroll;width:200px;height:200px'><div style='height:100px'></div>\
        <div id=s2 style='overflow:scroll;width:100px;height:100px'><div style='height:230px'></div>\
        <div style='height:20px;anchor-name:--a1'></div><div style='height:230px'></div></div><div style='height:100px'></div>\
        <div id=t1 style='position:absolute;position-anchor:--a1;left:anchor(left);top:anchor(bottom);width:100px;height:100px;anchor-name:--a2'></div></div>";
    let t2 = "<div id=t2 style='position:absolute;position-anchor:--a2;left:anchor(left);top:anchor(bottom);width:100px;height:100px'></div>";
    for html in [format!("{t2}{scroller}"), format!("{scroller}{t2}")] {
        let doc = load_scrolled(&html, &[("s1", 80.0), ("s2", 200.0)]);
        assert_rect(border_rect(&doc, "t2"), (0.0, 170.0, 100.0, 100.0), "below the chained box as it shows");
        assert!(!hidden(&doc, "t2"), "the chained box shows: {html}");
    }
    let doc = load_scrolled("<div id=s1 style='position:relative;overflow:scroll;width:200px;height:200px'><div style='height:100px'></div>\
        <div id=s2 style='overflow:scroll;width:100px;height:100px'><div style='height:230px'></div>\
        <div style='height:20px;anchor-name:--a1'></div><div style='height:230px'></div></div><div style='height:100px'></div>\
        <div id=t1 style='position:absolute;position-anchor:--a1;left:anchor(left);top:anchor(bottom);width:100px;height:100px'>\
        <div id=s3 style='overflow:scroll;width:100px;height:100px'><div style='height:230px'></div>\
        <div style='height:20px;anchor-name:--a2'></div><div style='height:230px'></div></div></div></div>\
        <div id=t2 style='position:absolute;position-anchor:--a2;left:anchor(left);top:anchor(bottom);width:100px;height:100px'></div>",
        &[("s1", 80.0), ("s2", 200.0), ("s3", 200.0)]);
    assert_rect(border_rect(&doc, "t2"), (0.0, 120.0, 100.0, 100.0), "anchor in a scroller inside the chained box");
    assert!(!hidden(&doc, "t2"), "that anchor shows through every scroller");
}

/// WPT `anchor-scroll-chained-fallback`: whether a box fits is judged where
/// it shows, after scroll compensation, so a scrolled anchor near the top
/// picks the fallback.
#[test]
fn fallbacks_are_chosen_against_the_scrolled_anchor() {
    let doc = load_scrolled("<style>@position-try --f{left:anchor(right);top:anchor(top);bottom:auto}</style>\
        <div id=sc style='overflow:scroll;width:300px;height:300px'><div style='width:100px;height:100px;margin:250px 0;anchor-name:--a'></div></div>\
        <div id=t style='position:absolute;position-anchor:--a;position-try-fallbacks:--f;left:anchor(left);bottom:anchor(top);width:100px;height:100px'></div>",
        &[("sc", 200.0)]);
    assert_rect(border_rect(&doc, "t"), (100.0, 50.0, 100.0, 100.0), "the fallback, beside the scrolled anchor");
}

/// WPT `transform-018`: scrolling a `scale(2)` scroller by 150px moves its
/// anchor 300px in the containing block.
#[test]
fn compensation_maps_the_scroll_through_the_scrollers_transform() {
    let doc = load_scrolled("<div style='width:100px;height:100px'>\
        <div id=sc style='overflow:hidden;width:250px;height:250px;transform-origin:top left;transform:scale(2)'>\
        <div style='height:150px'></div><div style='width:25px;height:50px;anchor-name:--a'></div><div style='height:1000px'></div></div>\
        <div id=t style='position:absolute;position-anchor:--a;position-area:right;width:50px;height:100px'></div></div>",
        &[("sc", 150.0)]);
    assert_rect(border_rect(&doc, "t"), (50.0, 0.0, 50.0, 100.0), "right of the scaled, scrolled anchor");
}

/// WPT `anchor-center-scroll-001`: an `anchor-center` axis follows the
/// anchor's scroller like an `anchor()` inset does.
#[test]
fn anchor_center_follows_the_anchors_scroll() {
    let doc = load_scrolled("<div id=sc style='overflow:auto;width:400px;height:400px'>\
        <div style='margin-top:100px;width:100px;height:100px;anchor-name:--a'></div>\
        <div id=t style='position:absolute;position-anchor:--a;align-self:anchor-center;width:50px;height:50px'></div>\
        <div style='height:1000px'></div></div>", &[("sc", 100.0)]);
    assert_eq!(border_rect(&doc, "t").y, 25.0, "centered on the scrolled anchor");
}

/// WPT `anchor-abspos-to-fixedpos-002`: an absolutely positioned box
/// anchored to a fixed box follows it as the document scrolls.
#[test]
fn an_absolute_box_follows_a_fixed_anchor_down_the_scrolled_document() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html("<!doctype html><style>body{margin:0;height:2000px}</style>\
        <div style='position:fixed;left:0;top:0;width:100px;height:100px;anchor-name:--a'></div>\
        <div id=t style='position:absolute;position-anchor:--a;position-area:bottom right;width:100px;height:100px'></div>", 400.0);
    let (w, h) = (doc.viewport_w, doc.viewport_h);
    doc.viewport_scroll_to(0.0, 200.0, w, h);
    doc.update_computed_style(renderer.layout_engine());
    assert_rect(border_rect(&doc, "t"), (100.0, 300.0, 100.0, 100.0), "100px below the fixed anchor, in the document");
}

/// WPT `scroll-to-anchored-fixed-000…006`: scrolling an element into view
/// does not scroll the viewport for a box fixed to it, except in the axes
/// where that box follows an anchor in the document.
#[test]
fn scrolling_into_a_fixed_box_scrolls_only_its_anchored_axes() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html("<!doctype html><style>body{margin:0;width:3000px;height:3000px}</style>\
        <div style='position:absolute;left:1500px;top:1500px;width:10px;height:10px;anchor-name:--a'></div>\
        <div style='position:fixed;left:1000px;top:1000px'><span id=plain>x</span></div>\
        <div style='position:fixed;position-anchor:--a;top:anchor(top);left:1000px'><span id=anchored>x</span></div>", 400.0);
    let plain = doc.get_element_by_id("plain").unwrap();
    doc.scroll_into_view(plain);
    assert_eq!((doc.scroll_x, doc.scroll_y), (0.0, 0.0), "a fixed box: no viewport scroll");
    let anchored = doc.get_element_by_id("anchored").unwrap();
    doc.scroll_into_view(anchored);
    assert_eq!(doc.scroll_x, 0.0, "the unanchored axis stays");
    assert!(doc.scroll_y > 0.0, "the anchored axis scrolls to the anchor");
}

/// WPT `anchor-scroll-position-try-012`, `position-visibility-no-overflow-scroll`:
/// in a scroll container the fit is judged against the scrollport at the
/// current scroll offset, and a scroll of it re-chooses the option.
#[test]
fn fallbacks_in_a_scroller_follow_its_scroll() {
    let html = "<style>@position-try --pf{top:auto;bottom:anchor(top)}</style>\
        <div id=sc style='position:relative;width:400px;height:400px;overflow-y:scroll'>\
        <div style='height:300px'></div><div style='height:100px;anchor-name:--a'></div><div style='height:400px'></div>\
        <div id=t style='position:absolute;position-anchor:--a;top:anchor(bottom);position-try-fallbacks:--pf;width:100px;height:100px'></div></div>";
    let doc = load_scrolled(html, &[]);
    assert_eq!(border_rect(&doc, "t").y, 200.0, "unscrolled, below the anchor overflows: above it");
    let doc = load_scrolled(html, &[("sc", 250.0)]);
    assert_eq!(border_rect(&doc, "t").y, 400.0, "scrolled, the base fits again");
}

/// WPT `anchor-position-top-layer-005/006`: the top layer follows the
/// document in tree order, in its own insertion order, so a box cannot
/// anchor to a top-layer element that comes after it; the fallbacks apply.
#[test]
fn a_later_top_layer_anchor_is_not_acceptable() {
    for (both, html) in [(false, "<dialog id=a style='margin:0;border:0;padding:0;inset:auto;position:absolute;top:300px;left:200px;width:100px;height:100px;anchor-name:--a'></dialog><div id=t></div>"),
        (true, "<dialog id=a style='margin:0;border:0;padding:0;inset:auto;position:absolute;top:300px;left:200px;width:100px;height:100px;anchor-name:--a'></dialog><dialog id=t></dialog>")] {
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html(&format!("<!doctype html><style>body{{margin:0}}\
            #t{{position:fixed;top:anchor(--a bottom, 200px);left:anchor(--a left, 300px);width:100px;height:100px;margin:0;border:0;padding:0}}</style>{html}"), 400.0);
        let (a, t) = (doc.get_element_by_id("a").unwrap(), doc.get_element_by_id("t").unwrap());
        if both { doc.show_dialog(t, true); }
        doc.show_dialog(a, true);
        doc.recascade();
        renderer.layout_engine().layout(&mut doc, 400.0);
        assert_rect(border_rect(&doc, "t"), (300.0, 200.0, 100.0, 100.0), "the fallbacks");
    }
}

/// WPT `position-try-switch-to-fixed-anchor`: the chosen fallback's default
/// anchor decides the scroll compensation; a fixed anchor is not moved by
/// the viewport's scroll.
#[test]
fn a_fallback_to_a_fixed_anchor_is_not_scroll_compensated() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html("<!doctype html><style>body{margin:0;width:3000px;height:3000px}\
        @position-try --fixed{position-area:top left;position-anchor:--b}</style>\
        <div style='position:absolute;left:350px;top:100px;width:50px;height:50px;anchor-name:--a'></div>\
        <div style='position:fixed;left:300px;top:300px;width:50px;height:50px;anchor-name:--b'></div>\
        <div id=t style='position:fixed;position-anchor:--a;position-area:top;position-try-fallbacks:--fixed;width:50px;height:50px'></div>", 400.0);
    let (w, h) = (doc.viewport_w, doc.viewport_h);
    doc.viewport_scroll_to(250.0, 100.0, w, h);
    doc.update_computed_style(renderer.layout_engine());
    assert_rect(border_rect(&doc, "t"), (250.0, 250.0, 50.0, 50.0), "above-left of the fixed anchor, in the viewport");
}
