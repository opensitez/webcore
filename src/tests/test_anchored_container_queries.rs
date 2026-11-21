//! css-anchor-position-2 anchored container queries:
//! `@container anchored(fallback: …)` against the option the anchored
//! container is placed with. Each test mirrors a WPT testharness file in
//! `css/css-anchor-position/container-queries/`.

use crate::types::Document;

/// Lay `html` out in a frame, as a page load does.
fn load(html: &str) -> (Document, ()) {
    let mut frame = crate::frame::EngineFrame::new(crate::html::parse_html(html), 800.0, 600.0);
    frame.update_frame();
    frame.update_frame();
    (frame.doc, ())
}

fn prop(doc: &Document, id: &str, name: &str) -> String {
    doc.computed_style_property_current(doc.get_element_by_id(id).unwrap(), name).trim().to_string()
}

const ANCHORED: &str = "#anchor{anchor-name:--a;width:100px;height:100px}
    .anchored{position:absolute;position-anchor:--a;position-area:top;width:100px;height:100px;container-type:anchored}";

/// WPT `anchored-fallback-position-area`: a `<position-area>` query matches
/// the applied option by the physical area both cover. Logical keywords
/// resolve against the anchored box (`self-*`) and its containing block,
/// never the queried element (`vertical-lr` on the target changes nothing).
#[test]
fn position_area_queries_match_the_applied_area_physically() {
    let (doc, _) = load(&format!(r#"<style>{ANCHORED}
        #a{{position-try-fallbacks:bottom}}
        #t{{writing-mode:vertical-lr}}
        @container anchored(fallback: bottom) {{ #t {{ --bottom: yes }} }}
        @container anchored(fallback: span-all bottom) {{ #t {{ --span-all-bottom: yes }} }}
        @container anchored(fallback: block-end) {{ #t {{ --block-end: yes }} }}
        @container anchored(fallback: block-end span-all) {{ #t {{ --block-end-span-all: yes }} }}
        @container anchored(fallback: self-block-end) {{ #t {{ --self-block-end: yes }} }}
        @container anchored(fallback: span-all self-block-end) {{ #t {{ --span-all-self-block-end: yes }} }}
        @container anchored(fallback: self-y-end) {{ #t {{ --self-y-end: yes }} }}
        @container anchored(fallback: top) {{ #t {{ --top: yes }} }}
        @container anchored(fallback: bottom center) {{ #t {{ --bottom-center: yes }} }}
        </style><div id=anchor></div><div class=anchored id=a><div id=t></div></div>"#));
    for name in ["--bottom", "--span-all-bottom", "--block-end", "--block-end-span-all", "--self-block-end",
        "--span-all-self-block-end", "--self-y-end"] {
        assert_eq!(prop(&doc, "t", name), "yes", "{name}");
    }
    // A different row, and a narrower column than the applied `span-all`.
    assert_eq!(prop(&doc, "t", "--top"), "");
    assert_eq!(prop(&doc, "t", "--bottom-center"), "");
}

/// WPT `anchored-fallback-implicit-any` and `anchored-fallback-position-area-any`:
/// `any` matches every range of its axis, and a lone axis-specific keyword
/// leaves the other axis `any` (in `position-area` it would be `span-all`).
#[test]
fn any_and_single_keywords_leave_an_axis_unconstrained() {
    let (doc, _) = load(&format!(r#"<style>{ANCHORED}
        #a1{{position-try-fallbacks:right span-bottom}}
        #a2{{position-try-fallbacks:span-bottom}}
        @container anchored(fallback: span-bottom) {{ #t1 {{ --span-bottom: yes }} }}
        @container anchored(fallback: right) {{ #t1 {{ --right: yes }} }}
        @container anchored(fallback: left) {{ #t1 {{ --left: yes }} }}
        @container anchored(fallback: any) {{ #t2 {{ --any: yes }} }}
        @container anchored(fallback: any span-bottom) {{ #t2 {{ --any-span-bottom: yes }} }}
        @container anchored(fallback: span-end any) {{ #t2 {{ --span-end-any: yes }} }}
        @container anchored(fallback: any span-all) {{ #t2 {{ --any-span-all: yes }} }}
        @container anchored(fallback: any center) {{ #t2 {{ --any-center: yes }} }}
        </style><div id=anchor></div>
        <div class=anchored id=a1><div id=t1></div></div>
        <div class=anchored id=a2><div id=t2></div></div>"#));
    assert_eq!(prop(&doc, "t1", "--span-bottom"), "yes");
    assert_eq!(prop(&doc, "t1", "--right"), "yes");
    assert_eq!(prop(&doc, "t1", "--left"), "");
    for name in ["--any", "--any-span-bottom", "--span-end-any", "--any-span-all"] {
        assert_eq!(prop(&doc, "t2", name), "yes", "{name}");
    }
    assert_eq!(prop(&doc, "t2", "--any-center"), "");
}

/// WPT `anchored-fallback-position-area-wm`: `self-*` keywords resolve in
/// the anchored box's writing mode (`horizontal-tb rtl`), the others in its
/// containing block's (`vertical-lr`), for the applied option and the query.
#[test]
fn logical_query_keywords_resolve_in_the_anchored_and_containing_modes() {
    let (doc, _) = load(r#"<style>
        #cb{writing-mode:vertical-lr;position:absolute;width:400px;height:400px}
        #anchor{direction:rtl;anchor-name:--a;width:100px;height:100px}
        .anchored{container-type:anchored;position:absolute;writing-mode:horizontal-tb;direction:rtl;
            position-anchor:--a;position-area:left;width:100px;height:100px}
        #a1{position-try-fallbacks:self-block-end self-inline-start}
        #a2{position-try-fallbacks:block-end inline-end}
        @container anchored(fallback: bottom right) { #t1, #t2 { --physical: yes } }
        @container anchored(fallback: self-inline-start self-block-end) { #t1, #t2 { --anchor: yes } }
        @container anchored(fallback: inline-end block-end) { #t1, #t2 { --abs-container: yes } }
        @container anchored(fallback: bottom left) { #t1, #t2, #t3 { --wrong: yes } }
        @container anchored(fallback: bottom center) { #t3 { --center: yes } }
        </style><div id=cb><div id=anchor></div>
        <div id=a1 class=anchored><div id=t1></div></div>
        <div id=a2 class=anchored><div id=t2></div></div>
        <div id=a3 class=anchored style="position-try-fallbacks:self-block-end center"><div id=t3></div></div></div>"#);
    // `center` pairs with `self-block-end` in the box's own mode: the
    // middle column, not the containing block's inline (y) axis.
    assert_eq!(prop(&doc, "t3", "--wrong"), "");
    assert_eq!(prop(&doc, "t3", "--center"), "yes");
    let a3 = doc.get_node(doc.get_element_by_id("a3").unwrap()).unwrap().layout.border_rect;
    assert_eq!((a3.x, a3.y), (8.0, 108.0), "below the anchor, in its column (body margin 8)");
    for target in ["t1", "t2"] {
        for name in ["--physical", "--anchor", "--abs-container"] {
            assert_eq!(prop(&doc, target, name), "yes", "{target} {name}");
        }
        assert_eq!(prop(&doc, target, "--wrong"), "", "{target}");
    }
}

/// WPT `anchored-fallback-name` and `anchored-fallback-try-tactic`: a name
/// and/or tactics match only the same name and the same tactics in the same
/// order, and never a `<position-area>` option.
#[test]
fn names_and_tactics_match_exactly() {
    let (doc, _) = load(&format!(r#"<style>{ANCHORED}
        @position-try --foo {{ position-area: bottom }}
        @position-try --bar {{ position-area: top }}
        #a1{{position-try-fallbacks:--foo}}
        #a2{{position-try-fallbacks:--bar, --bar flip-block}}
        #a3{{position-try-fallbacks:flip-inline flip-block}}
        #a4{{position-try-fallbacks:flip-x flip-y}}
        @container anchored(fallback: --foo) {{ #t1 {{ --pass: yes }} }}
        @container anchored(fallback: bottom) {{ #t1 {{ --area: yes }} }}
        @container anchored(fallback: --bar flip-block) {{ #t2 {{ --pass: yes }} }}
        @container anchored(fallback: --bar) {{ #t2 {{ --name-only: yes }} }}
        @container anchored(fallback: flip-inline flip-block) {{ #t3 {{ --pass: yes }} }}
        @container anchored(fallback: flip-block flip-inline) {{ #t3 {{ --reversed: yes }} }}
        @container anchored(fallback: flip-block) {{ #t3 {{ --one: yes }} }}
        @container anchored(fallback: flip-x flip-y) {{ #t4 {{ --pass: yes }} }}
        @container anchored(fallback: flip-y flip-x) {{ #t4 {{ --reversed: yes }} }}
        </style><div id=anchor></div>
        <div class=anchored id=a1><div id=t1></div></div>
        <div class=anchored id=a2><div id=t2></div></div>
        <div class=anchored id=a3><div id=t3></div></div>
        <div class=anchored id=a4><div id=t4></div></div>"#));
    let rects: Vec<_> = ["a1", "a2", "a3", "a4"].iter().map(|id| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().layout.border_rect).collect();
    let passes: Vec<_> = ["t1", "t2", "t3", "t4"].iter().map(|id| prop(&doc, id, "--pass")).collect();
    assert_eq!(passes, ["yes"; 4], "{rects:?}");
    assert_eq!(prop(&doc, "t1", "--area"), "");
    assert_eq!(prop(&doc, "t2", "--name-only"), "");
    assert_eq!(prop(&doc, "t3", "--reversed"), "");
    assert_eq!(prop(&doc, "t3", "--one"), "");
    assert_eq!(prop(&doc, "t4", "--reversed"), "");
}

/// WPT `at-container-anchored-parsing` and `-parsing-any`, through
/// `cq-testcommon.js`'s check: `(c) or (not (c))` is true for a known
/// condition and unknown (the rule does not apply) otherwise.
#[test]
fn anchored_conditions_are_known_or_unknown_as_wpt_parses_them() {
    let known = ["anchored(fallback)", "anchored(fallback: none)", "(anchored(fallback: inline-start block-end))",
        "anchored(not ((fallback: --foo) or (fallback: --bar flip-inline)))",
        "anchored(fallback: flip-x flip-y flip-start flip-block flip-inline)",
        "anchored(fallback: any)", "anchored(fallback: any any)", "anchored(fallback: any top)",
        "anchored(fallback: center any)", "anchored(fallback: any self-start)", "anchored(fallback: inline-end any)"];
    let unknown = ["anchored(fallback < none)", "anchored((fallback = none))", "anchored(fallback: 0)",
        "anchored(fallback: 1)", "anchored(style(fallback: top left))", "anchored(fallback:)",
        "anchored(fallback: x-self-start)", "anchored(fallback: any none)"];
    for (condition, expected) in known.iter().map(|c| (c, "true")).chain(unknown.iter().map(|c| (c, ""))) {
        let (doc, _) = load(&format!(r#"<style>
            @container name ({condition}) or (not ({condition})) {{ main {{ --match: true }} }}
            </style><div style="container-name:name;container-type:anchored"><main id=m></main></div>"#));
        assert_eq!(prop(&doc, "m", "--match"), expected, "{condition}");
    }
}

/// WPT `at-container-anchored-serialization`: `conditionText` of `anchored()`.
#[test]
fn anchored_condition_text_serializes_like_chrome() {
    let mut sheet = crate::css::Stylesheet::default();
    sheet.parse_and_add_author("@container anchored(        fallback:--foo) { }
        @container ANChoreD(fallback:    ) { }
        @container anchoRed(fallback) { }
        @container  anchored(  ( fallback: flip-INLINE) OR ( FALLBACK : --bar  ) ) { }
        @container anchored (fallback: top right) { }");
    let texts: Vec<_> = (0..5).map(|index| sheet.cssom_group_at(&[index]).and_then(|group| group.condition_text())
        .map(str::to_string)).collect();
    assert_eq!(texts, ["anchored(fallback: --foo)", "ANChoreD(fallback:    )", "anchored(fallback)",
        "anchored((fallback: flip-inline) or (fallback: --bar))", "anchored (fallback: top right)"]
        .map(|text| Some(text.to_string())));
}

fn frame(html: &str) -> crate::frame::EngineFrame {
    let mut frame = crate::frame::EngineFrame::new(crate::html::parse_html(html), 800.0, 600.0);
    frame.update_frame();
    frame
}

fn frame_prop(frame: &mut crate::frame::EngineFrame, id: &str, name: &str) -> String {
    let node = frame.doc.get_element_by_id(id).unwrap();
    frame.doc.computed_style_property(node, name).trim().to_string()
}

/// WPT `anchored-fallback-basic` and `anchored-fallback-display-change`: the
/// query follows the placement, also when the anchor moves and the chosen
/// option's rule changes the queried element's `display`.
#[test]
fn queries_follow_a_fallback_chosen_after_the_anchor_moves() {
    let mut frame = frame(r#"<style>body{margin:0}
        #anchor{anchor-name:--a;margin-top:100px;width:100px;height:100px}
        .anchored{position:absolute;position-anchor:--a;position-area:top;position-try-fallbacks:flip-block;
            width:100px;height:100px;container-type:anchored}
        #tall{height:200px}
        #t1{height:100%}
        @container anchored(fallback: none) { #t1 { display: none } div { --fallback: no } }
        @container anchored(fallback: flip-block) { #t1 { display: block } div { --fallback: yes } }
        </style><div id=anchor></div>
        <div class=anchored id=a><span id=t1></span><div id=t2></div></div>
        <div class=anchored id=tall><div id=t3></div></div>"#);
    let a = frame.doc.get_element_by_id("a").unwrap();
    let tall = frame.doc.get_element_by_id("tall").unwrap();
    let t1 = frame.doc.get_element_by_id("t1").unwrap();
    assert_eq!(frame.doc.offset_top(a), 0.0);
    assert_eq!(frame.doc.offset_top(tall), 200.0);
    assert_eq!(frame_prop(&mut frame, "t2", "--fallback"), "no");
    assert_eq!(frame_prop(&mut frame, "t3", "--fallback"), "yes");
    assert_eq!(frame.doc.offset_height(t1), 0.0);
    let anchor = frame.doc.get_element_by_id("anchor").unwrap();
    frame.doc.set_attribute(anchor, "style", "margin-top:50px");
    frame.update_frame();
    assert_eq!(frame.doc.offset_top(a), 150.0, "placed below the anchor");
    assert_eq!(frame_prop(&mut frame, "t2", "--fallback"), "yes");
    assert_eq!(frame.doc.offset_height(t1), 100.0, "the fallback's rule shows the span as a block");
}

/// WPT `anchored-fallback-scroll`: a fixed anchored box flips when the
/// document scrolls its anchor towards the top, and the query follows.
#[test]
fn queries_follow_a_fallback_chosen_after_a_scroll() {
    let mut frame = frame(r#"<style>body{margin:0}
        #anchor{anchor-name:--a;margin-top:100px;width:100px;height:100px}
        #anchored{position:fixed;position-anchor:--a;position-area:top;position-try-fallbacks:flip-block;
            width:100px;height:100px;container-type:anchored}
        @container anchored(fallback: none) { #t1 { --fallback: no } }
        @container anchored(fallback: flip-block) { #t1 { --fallback: yes } }
        </style><div id=anchor></div><div id=anchored><div id=t1></div></div><div style="height:3000px">XXX</div>"#);
    assert_eq!(frame_prop(&mut frame, "t1", "--fallback"), "no");
    frame.scroll_to(0.0, 100.0);
    for _ in 0..2 { frame.update_frame(); }
    assert_eq!(frame_prop(&mut frame, "t1", "--fallback"), "yes");
}

/// Toggle `#child` to `scale: 2` in the same update as `change` on
/// `#container`, and read the scale.
fn transition_scale(rule: &str, container: &str, change: &str) -> String {
    let mut frame = frame(&format!(r#"<style>
        #anchor{{anchor-name:--a}}
        #container{{{container}}}
        #child{{scale:1}}
        #child.large{{scale:2}}
        {rule}
        </style><div id=anchor></div><div id=container><div id=child></div></div>"#));
    assert_eq!(frame_prop(&mut frame, "child", "scale"), "1");
    let node = frame.doc.get_element_by_id("container").unwrap();
    let child = frame.doc.get_element_by_id("child").unwrap();
    frame.doc.set_attribute(node, "style", change);
    frame.doc.set_attribute(child, "class", "large");
    frame.update_frame();
    // getComputedStyle flushes: an anchored or scroll-state restyle that the
    // frame's layout left pending (`scroll_state::refresh`) runs here, in the
    // same style change event.
    frame.doc.computed_style_property(child, "scale")
}

/// Control: a transition declared unconditionally starts (steps(2, start)
/// jumps to the midpoint at once).
#[test]
fn an_unconditional_transition_starts() {
    assert_eq!(transition_scale("#child { transition: scale 1000s steps(2, start) }", "", "height:200px"), "1.5");
}

/// css-transitions-1 §3: a transition declared together with the change
/// starts from the previous style change event's value (Chrome 156: 1.5,
/// `agent-tools/as1/chrome/tr.html`).
#[test]
fn a_transition_declared_with_the_change_starts() {
    let mut frame = frame(r#"<style>#child{scale:1} #child.large{scale:2;transition:scale 1000s steps(2, start)}</style>
        <div id=child></div>"#);
    let child = frame.doc.get_element_by_id("child").unwrap();
    frame.doc.set_attribute(child, "class", "large");
    frame.update_frame();
    assert_eq!(frame.doc.computed_style_property_current(child, "scale"), "1.5");
}

/// WPT `anchored-child-transition`: a `transition` that only the fallback's
/// query declares starts when the fallback and the change land together.
#[test]
fn a_transition_declared_under_the_fallback_query_starts() {
    assert_eq!(transition_scale("@container anchored(fallback: flip-block) { #child { transition: scale 1000s steps(2, start) } }",
        "container-type:anchored;position:absolute;position-anchor:--a;position-area:top;position-try-fallbacks:flip-block",
        "height:200px"), "1.5");
}

/// The same with a size query (css-conditional-5: container-dependent
/// styles belong to the same style change event).
#[test]
fn a_transition_declared_under_a_size_query_starts() {
    assert_eq!(transition_scale("@container (min-width: 400px) { #child { transition: scale 1000s steps(2, start) } }",
        "container-type:inline-size;width:100px", "width:400px"), "1.5");
}

/// The before-change styles kept for elements without a transition
/// (`transition_style_refs`) are the Arcs the elements hold once a style
/// change event ends, so they retain no old style tree: the cost is one map
/// entry per rendered element, and only on pages that declare a transition.
#[test]
fn before_change_styles_share_the_current_styles_after_an_event() {
    let items: String = (0..2000).map(|i| format!("<div class=i{}>x</div>", i % 7)).collect();
    let page = |declares: bool| format!(r#"<style>div{{color:red}} .on div{{color:blue}}
        {}</style><body>{items}</body>"#, if declares { ".never-matches{transition:color 1s}" } else { "" });
    for declares in [false, true] {
        let mut frame = frame(&page(declares));
        let body = frame.doc.get_elements_by_tag_name("body")[0];
        frame.doc.set_attribute(body, "class", "on");
        frame.update_frame();
        let refs = &frame.doc.transition_style_refs;
        if !declares {
            assert!(refs.is_empty(), "a page without transitions keeps nothing");
            continue;
        }
        assert!(refs.len() >= 2000, "{}", refs.len());
        let stale = refs.iter().filter(|(id, style)| frame.doc.find_webcore(**id)
            .is_some_and(|node| !std::sync::Arc::ptr_eq(&node.style, style))).count();
        assert_eq!(stale, 0, "every kept style is the element's current one");
        let bytes = refs.capacity() * (std::mem::size_of::<(u32, std::sync::Arc<crate::types::ComputedStyle>)>() + 1);
        eprintln!("before-change refs: {} entries, ~{bytes} bytes of map", refs.len());
    }
}
