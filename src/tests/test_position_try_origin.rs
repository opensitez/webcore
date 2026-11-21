//! css-anchor-position-1 §5.1: the chosen `@position-try` option acts as a
//! cascade origin, so a descendant that `inherit`s one of its properties
//! sees the option's value (row "`@position-try` fallback styles as a
//! cascade origin"; WPT `inherit-height-from-fallback`). The cascade records
//! the inherited properties (`RareStyle::position_try_inherits`), layout
//! hands them the chosen option (`anchor_position::inherit_try_values`).
use crate::frame::EngineFrame;
use crate::types::{CssLength, WebCore};

const PAGE: &str = r#"<style>
    body { margin: 0 } #cb { position: relative; width: 400px; height: 300px }
    .a { position: absolute; top: 0; width: 10px; height: 20px; margin-left: 1px }
    #a { left: 1000px; position-try-fallbacks: --f1, --f2 }
    #b { left: 0; position-try-fallbacks: --f1 }
    #n { left: 1000px; position-try-fallbacks: --f1 }
    .c { height: inherit; margin-left: inherit }
    #over { height: inherit; height: 7px }
    @position-try --f1 { left: 500px; height: 50px; }
    @position-try --f2 { left: 0; height: 30px; margin-left: 3px }
</style><div id=cb>
    <div class=a id=a><div class=c id=ca><div class=c id=cc></div></div><div id=over></div></div>
    <div class=a id=b><div class=c id=cb2></div></div>
    <div class=a id=n><div class=c id=cn></div></div>
</div><p id=other>x</p>"#;

fn node<'a>(frame: &'a EngineFrame, id: &str) -> &'a WebCore {
    frame.doc.find_webcore(frame.doc.get_element_by_id(id).unwrap()).unwrap()
}

fn snapshot(frame: &EngineFrame) -> Vec<(String, CssLength, f32, f32)> {
    ["a", "ca", "cc", "over", "b", "cb2", "n", "cn"].iter().map(|id| {
        let node = node(frame, id);
        (id.to_string(), node.style.box_.height.clone(), node.layout.border_rect.h, node.layout.border_rect.x)
    }).collect()
}

#[test]
fn inheriting_descendants_take_the_chosen_option() {
    let mut frame = EngineFrame::new(crate::parse_html(PAGE), 400.0, 300.0);
    frame.update_frame();
    // --f1 is tried and rejected (left 500px overflows), --f2 is chosen.
    assert_eq!(node(&frame, "a").layout.border_rect.x, 3.0);
    assert_eq!(node(&frame, "ca").style.box_.height, CssLength::Px(30.0));
    assert_eq!(node(&frame, "ca").layout.border_rect.h, 30.0);
    assert_eq!(node(&frame, "ca").style.spacing.margin_left, CssLength::Px(3.0));
    assert_eq!(node(&frame, "cc").style.box_.height, CssLength::Px(30.0), "inherit chains through descendants");
    assert_eq!(node(&frame, "over").style.box_.height, CssLength::Px(7.0), "a later value replaces the inherit");
    // The base fits: no option applies.
    assert_eq!(node(&frame, "cb2").style.box_.height, CssLength::Px(20.0));
    // No option fits: the base placement and values stay.
    assert_eq!(node(&frame, "cn").style.box_.height, CssLength::Px(20.0));
    let child = frame.doc.get_element_by_id("ca").unwrap();
    assert_eq!(frame.doc.computed_style_property(child, "height"), "30px");
    assert_eq!(frame.doc.computed_style_property(child, "margin-left"), "3px");
    // getComputedStyle on the anchored box reports the chosen option too
    // (Chrome 155, data/wcdoc/agent-tools/cv3/chrome/pt.html: a=30px, 0px, 3px).
    let a = frame.doc.get_element_by_id("a").unwrap();
    let mut read = |p: &str| frame.doc.computed_style_property(a, p);
    assert_eq!((read("height"), read("left"), read("margin-left")),
        ("30px".to_string(), "0px".to_string(), "3px".to_string()));
}

#[test]
fn try_inheritance_settles_without_dirty_layout() {
    let mut frame = EngineFrame::new(crate::parse_html(PAGE), 400.0, 300.0);
    frame.update_frame();
    let first = snapshot(&frame);
    for id in ["a", "ca", "cc", "b", "cb2", "n", "cn"] {
        let node = node(&frame, id);
        assert!(!node.layout.layout_dirty && !node.has_dirty_layout_descendant, "#{id} left dirty");
    }
    frame.update_frame();
    assert_eq!(snapshot(&frame), first, "a second frame changes nothing");
    let other = frame.doc.get_element_by_id("other").unwrap();
    frame.doc.set_attribute(other, "class", "changed");
    frame.update_frame();
    assert_eq!(snapshot(&frame), first, "an unrelated relayout keeps the chosen values");
    frame.set_viewport(420.0, 300.0);
    frame.update_frame();
    assert_eq!(node(&frame, "ca").style.box_.height, CssLength::Px(30.0), "a restyle re-derives them");
}

// getComputedStyle on the anchored box itself reports the chosen option's
// values for properties without a used-value readback (§5.1; Chrome 155,
// data/wcdoc/agent-tools/cv4/chrome/pt2.html). Layout keeps the option in
// `RareStyle::position_try_chosen`; its base candidate stays the cascade's.
const OWN: &str = r#"<style>
    body { margin: 0 } .cb { position: relative; width: 400px; height: 300px }
    .a { position: absolute; width: 10px; height: 20px }
    #x { anchor-name: --x; position: absolute; left: 100px; top: 100px; width: 20px; height: 20px }
    #y { anchor-name: --y; position: absolute; left: 10px; top: 10px; width: 20px; height: 20px }
    #z { anchor-name: --z; position: absolute; left: 300px; top: 200px; width: 20px; height: 20px }
    #a { left: 1000px; top: 0; position-try-fallbacks: --f2; align-self: start; justify-self: start;
         min-width: 1px; max-height: 100px; position-anchor: --x }
    #b { position-anchor: --x; position-area: top; height: 150px; position-try-fallbacks: --g }
    #c { position-anchor: --z; top: anchor(bottom); height: 190px; align-self: end; margin-top: 1px;
         position-try-fallbacks: flip-block }
    .s { left: 300px; top: 0; align-self: start; position-try-fallbacks: --f3 }
    #small { width: 305px }
    .u { position: absolute; left: 300px; top: 0; white-space: nowrap; align-self: start;
         position-try-fallbacks: --f3 }
    .u i { display: inline-block; width: 200px }
    .p { position: relative; display: inline-block; height: 50px; vertical-align: top }
    @position-try --f2 { left: 0; align-self: center; justify-self: end; min-width: 5px; max-height: 50px;
         min-height: 2px; max-width: 300px; position-anchor: --y }
    @position-try --g { position-area: bottom }
    @position-try --f3 { left: 0; align-self: center }
</style><div class=cb><div id=x></div><div id=y></div><div id=z></div>
    <div class=a id=a></div><div class=a id=b></div><div class=a id=c></div></div>
<div class=cb id=small><div class="a s" id=s1></div></div><div class=cb><div class="a s" id=s2></div></div>
<div class=p><div style="width: 305px"></div><div class="a s" id=t1></div></div>
<div class=p><div style="width: 600px"></div><div class="a s" id=t2></div></div>
<div class=p><div style="width: 700px"></div><div class="a s" id=t3></div></div>
<div class=cb><div class=u id=u1>x</div><div class=u id=u2><i></i></div><div class=u id=u3>x</div></div>"#;

fn read(frame: &mut EngineFrame, id: &str, properties: &[&str]) -> Vec<String> {
    let element = frame.doc.get_element_by_id(id).unwrap();
    properties.iter().map(|property| frame.doc.computed_style_property(element, property)).collect()
}

#[test]
fn anchored_box_reads_back_the_chosen_option_self_alignment() {
    let mut frame = EngineFrame::new(crate::parse_html(OWN), 800.0, 700.0);
    frame.update_frame();
    assert_eq!(read(&mut frame, "a", &["align-self", "justify-self", "place-self"]), ["center", "end", "center end"]);
    // flip-block swaps the self-alignment and the block margins.
    assert_eq!(read(&mut frame, "c", &["align-self", "margin-top", "margin-bottom"]), ["start", "0px", "1px"]);
    // The layout keeps the cascade's style as its base candidate.
    assert_eq!(node(&frame, "a").style.layout.align_self, crate::types::AlignSelf::FlexStart);
}

#[test]
fn anchored_box_reads_back_the_chosen_option_sizes() {
    let mut frame = EngineFrame::new(crate::parse_html(OWN), 800.0, 700.0);
    frame.update_frame();
    assert_eq!(read(&mut frame, "a", &["min-width", "max-height", "min-height", "max-width"]),
        ["5px", "50px", "2px", "300px"]);
}

#[test]
fn anchored_box_reads_back_the_chosen_option_anchor_and_area() {
    let mut frame = EngineFrame::new(crate::parse_html(OWN), 800.0, 700.0);
    frame.update_frame();
    assert_eq!(read(&mut frame, "a", &["position-anchor", "position-area"]), ["--y", "none"]);
    assert_eq!(read(&mut frame, "b", &["position-anchor", "position-area"]), ["--x", "bottom"]);
}

#[test]
fn chosen_option_follows_restyles_and_is_dropped_when_the_base_wins() {
    let mut frame = EngineFrame::new(crate::parse_html(OWN), 800.0, 700.0);
    frame.update_frame();
    let a = frame.doc.get_element_by_id("a").unwrap();
    // A restyle of the box drops the field; the read flushes layout, which
    // places the box again before answering.
    frame.doc.set_attribute(a, "class", "a again");
    assert_eq!(read(&mut frame, "a", &["align-self", "min-width"]), ["center", "5px"]);
    // A frame after the read changes nothing and leaves nothing dirty.
    frame.update_frame();
    assert!(!node(&frame, "a").layout.layout_dirty && !frame.doc.style_dirty);
    assert_eq!(read(&mut frame, "a", &["align-self"]), ["center"]);
    // The base fits now: no option, base values, field cleared.
    frame.doc.set_attribute(a, "style", "left: 0");
    assert_eq!(read(&mut frame, "a", &["align-self", "justify-self", "min-width", "position-anchor"]),
        ["start", "start", "1px", "--x"]);
    assert!(node(&frame, "a").style.rare().position_try_chosen.is_none());
}

#[test]
fn boxes_sharing_a_style_keep_their_own_choice() {
    let mut frame = EngineFrame::new(crate::parse_html(OWN), 800.0, 700.0);
    frame.update_frame();
    // #s1 overflows its narrow containing block and takes --f3; #s2, with
    // the same cascaded style, fits with its base.
    assert_eq!(read(&mut frame, "s1", &["align-self"]), ["center"]);
    assert_eq!(read(&mut frame, "s2", &["align-self"]), ["start"]);
    assert!(node(&frame, "s2").style.rare().position_try_chosen.is_none());
    assert!(node(&frame, "s1").style.rare().position_try_chosen.is_some());
    assert_eq!(node(&frame, "s1").style.layout.align_self, crate::types::AlignSelf::FlexStart);
    // Cousins under parents with equal styles share one cascaded style;
    // the one that takes --f3 gets its own copy, the others keep sharing.
    assert_eq!(read(&mut frame, "t1", &["align-self", "left"]), ["center", "0px"]);
    assert_eq!(read(&mut frame, "t2", &["align-self", "left"]), ["start", "300px"]);
    assert_eq!(read(&mut frame, "t3", &["align-self"]), ["start"]);
    assert!(node(&frame, "t1").style.rare().position_try_chosen.is_some());
    assert!(node(&frame, "t2").style.rare().position_try_chosen.is_none());
    // Siblings with one shared cascaded style and different content: only
    // the wide #u2 overflows and takes --f3.
    let shared = |frame: &EngineFrame, a: &str, b: &str| std::sync::Arc::ptr_eq(&node(frame, a).style, &node(frame, b).style);
    let _ = shared(&frame, "u1", "u3");
    assert_eq!(read(&mut frame, "u2", &["align-self", "left"]), ["center", "0px"]);
    assert_eq!(read(&mut frame, "u1", &["align-self"]), ["start"]);
    assert_eq!(read(&mut frame, "u3", &["align-self"]), ["start"]);
    assert!(node(&frame, "u2").style.rare().position_try_chosen.is_some());
    assert!(node(&frame, "u1").style.rare().position_try_chosen.is_none());
    assert!(node(&frame, "u3").style.rare().position_try_chosen.is_none());
}

#[test]
fn paint_only_restyle_keeps_the_chosen_option() {
    let mut frame = EngineFrame::new(crate::parse_html(OWN), 800.0, 700.0);
    frame.update_frame();
    let a = frame.doc.get_element_by_id("a").unwrap();
    frame.doc.set_attribute(a, "style", "color: red");
    assert_eq!(read(&mut frame, "a", &["align-self", "min-width", "color"]), ["center", "5px", "rgb(255, 0, 0)"]);
    frame.update_frame();
    assert_eq!(read(&mut frame, "a", &["align-self", "min-width"]), ["center", "5px"]);
}

/// css-anchor-position-1 §5.1: author `!important` outranks the position-try
/// origin. The chosen option still sets what it declares that is not
/// important (row 19532; Chrome keeps `align-self: start !important`
/// against an option's `align-self: end`).
#[test]
fn author_important_beats_the_chosen_option() {
    let page = r#"<style>
        body { margin: 0 } #cb { position: relative; width: 400px; height: 300px }
        #a { position: absolute; top: 0; left: 1000px; width: 10px; height: 20px !important;
             margin-left: 1px; position-try-fallbacks: --f }
        @position-try --f { left: 0; height: 30px; margin-left: 3px }
    </style><div id=cb><div id=a></div></div>"#;
    let mut frame = EngineFrame::new(crate::parse_html(page), 400.0, 300.0);
    frame.update_frame();
    let a = node(&frame, "a");
    assert_eq!(a.layout.border_rect.x, 3.0, "the option's left and margin-left apply");
    assert_eq!(a.layout.border_rect.h, 20.0, "the important height outranks the option's");
    let id = frame.doc.get_element_by_id("a").unwrap();
    assert_eq!(frame.doc.computed_style_property(id, "height"), "20px");
    assert_eq!(frame.doc.computed_style_property(id, "margin-left"), "3px");
}
