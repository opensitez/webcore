//! Keyboard scrolling defaults (`types/keyboard_scroll.rs`) and their
//! css-conditional-5 `scrolled` bookkeeping, after the local WPT copies
//! `scroll-state-scrolled-{arrow-key,pu-pd,spacebar,home-end,keyboard-scroll-on-root,
//! scrollbar-track-clicks}.html`.

use crate::dom::HtmlEventType;
use crate::types::{Color, Document};

fn frame(html: &str) -> crate::frame::EngineFrame {
    let mut frame = crate::frame::EngineFrame::new(crate::html::parse_html(html), 800.0, 600.0);
    frame.update_frame();
    frame
}

fn press(doc: &mut Document, code: u32, shift: bool) -> bool {
    let ch = (code == 32).then_some(' ');
    doc.process_key_event(HtmlEventType::KeyDown, code, ch, false, shift, false, false)
}

/// Press a key and let its animated scroll finish.
fn key(doc: &mut Document, code: u32, shift: bool) -> bool {
    let changed = press(doc, code, shift);
    doc.tick_smooth_scrolls(std::time::Instant::now() + std::time::Duration::from_secs(1));
    changed
}

const SCROLLER: &str = r#"<style>body{margin:0}
#s{width:200px;height:200px;overflow-y:scroll;container-type:scroll-state}
#f{height:600px}
.t{color:red}
@container scroll-state(scrolled: none){ .t{color:green} }
@container scroll-state(scrolled: top){ .t{background-color:blue} }
@container scroll-state(scrolled: bottom){ .t{outline-color:lime} }
</style><div id=s tabindex=0><div id=f><span class=t id=t>x</span><input id=i></div></div>
<div style="height:2000px"></div>"#;

/// (none, top, bottom) `scrolled` answers.
fn scrolled(frame: &crate::frame::EngineFrame) -> [bool; 3] {
    let s = &frame.doc.get_node(frame.doc.get_element_by_id("t").unwrap()).unwrap().style;
    [s.text.color == Color::rgb(0, 128, 0), s.background.background_color == Color::rgb(0, 0, 255),
        s.border.outline_color == Color::rgb(0, 255, 0)]
}

#[test]
fn arrow_page_and_space_keys_scroll_the_focused_scroller_relatively() {
    let mut frame = frame(SCROLLER);
    let s = frame.doc.get_element_by_id("s").unwrap();
    frame.doc.focus(s);
    assert!(key(&mut frame.doc, 40, false));
    assert_eq!(frame.doc.element_scroll_top(s), 40.0, "ArrowDown is a 40px line");
    assert_eq!(frame.doc.scroll_y, 0.0, "the viewport stays put");
    frame.update_frame();
    assert_eq!(scrolled(&frame), [false, false, true]);
    assert!(key(&mut frame.doc, 38, false));
    frame.update_frame();
    assert_eq!(frame.doc.element_scroll_top(s), 0.0);
    assert_eq!(scrolled(&frame), [false, true, false], "ArrowUp scrolls up");
    let page = frame.doc.get_node(s).unwrap().layout.content_rect.h * 0.875;
    assert!(key(&mut frame.doc, 34, false));
    assert!((frame.doc.element_scroll_top(s) - page).abs() < 0.01, "PageDown pages 87.5%");
    assert!(key(&mut frame.doc, 32, true));
    assert_eq!(frame.doc.element_scroll_top(s), 0.0, "Shift+Space pages up");
    assert!(key(&mut frame.doc, 32, false));
    frame.update_frame();
    assert_eq!(scrolled(&frame), [false, false, true], "Space pages down");
}

#[test]
fn home_and_end_are_absolute_scrolls() {
    let mut frame = frame(SCROLLER);
    let s = frame.doc.get_element_by_id("s").unwrap();
    frame.doc.focus(s);
    assert!(key(&mut frame.doc, 35, false));
    let max = frame.doc.get_node(s).unwrap().layout.scroll_height
        - frame.doc.get_node(s).unwrap().layout.content_rect.h;
    assert!((frame.doc.element_scroll_top(s) - max).abs() < 0.5);
    frame.update_frame();
    assert_eq!(scrolled(&frame), [true, false, false], "End does not count as scrolled");
    assert!(key(&mut frame.doc, 36, false));
    frame.update_frame();
    assert_eq!(frame.doc.element_scroll_top(s), 0.0);
    assert_eq!(scrolled(&frame), [true, false, false]);
}

#[test]
fn keyboard_scrolls_chain_to_the_viewport_and_spare_text_fields() {
    let mut frame = frame(SCROLLER);
    let s = frame.doc.get_element_by_id("s").unwrap();
    // Nothing focused: the viewport scrolls.
    assert!(key(&mut frame.doc, 40, false));
    assert_eq!(frame.doc.scroll_y, 40.0);
    assert_eq!(frame.doc.element_scroll_top(s), 0.0);
    // A focused scroller at its end chains to the viewport.
    frame.doc.focus(s);
    frame.doc.scroll_y = 100.0;
    assert!(key(&mut frame.doc, 38, false));
    assert_eq!(frame.doc.element_scroll_top(s), 0.0);
    assert_eq!(frame.doc.scroll_y, 60.0);
    // A focused text field keeps its keys.
    let input = frame.doc.get_element_by_id("i").unwrap();
    frame.doc.focus(input);
    let (top, y) = (frame.doc.element_scroll_top(s), frame.doc.scroll_y);
    key(&mut frame.doc, 40, false);
    key(&mut frame.doc, 32, false);
    assert_eq!((frame.doc.element_scroll_top(s), frame.doc.scroll_y), (top, y));
}

#[test]
fn keyboard_scrolls_respect_hidden_overflow_and_overscroll_containment() {
    let mut frame = frame(r#"<style>body{margin:0}
#h{width:200px;height:200px;overflow:hidden}
#c{width:200px;height:200px;overflow:auto;overscroll-behavior:contain}
.f{height:600px}</style>
<div id=h tabindex=0><div class=f></div></div><div id=c tabindex=0><div class=f></div></div>
<div style="height:2000px"></div>"#);
    let h = frame.doc.get_element_by_id("h").unwrap();
    let c = frame.doc.get_element_by_id("c").unwrap();
    frame.doc.focus(h);
    assert!(key(&mut frame.doc, 40, false));
    assert_eq!(frame.doc.element_scroll_top(h), 0.0, "hidden overflow is not user-scrollable");
    assert_eq!(frame.doc.scroll_y, 40.0);
    frame.doc.focus(c);
    frame.doc.scroll_y = 40.0;
    let y = frame.doc.scroll_y;
    assert!(!key(&mut frame.doc, 38, false), "contained scroller at its start does not chain");
    assert_eq!(frame.doc.scroll_y, y);
}

#[test]
fn prevented_keydown_does_not_scroll() {
    let mut frame = frame(r#"<style>body{margin:0}</style><div style="height:3000px"></div>"#);
    let root = frame.doc.root.node_id;
    frame.doc.add_event_listener(root, "keydown",
        Box::new(|event, _| event.prevent_default()), Default::default());
    key(&mut frame.doc, 40, false);
    assert_eq!(frame.doc.scroll_y, 0.0);
}

#[test]
fn scrollbar_track_clicks_are_relative_scrolls() {
    let mut frame = frame(SCROLLER);
    let s = frame.doc.get_element_by_id("s").unwrap();
    let rect = frame.doc.get_node(s).unwrap().layout.border_rect;
    let sbw = frame.doc.get_node(s).unwrap().style.scrollbar_width_px();
    assert!(sbw > 0.0);
    let (x, y) = (rect.x + rect.w - sbw * 0.5, rect.y + 150.0);
    assert!(frame.doc.process_scrollbar_event(HtmlEventType::MouseDown, x, y, 800.0, 600.0));
    frame.doc.process_scrollbar_event(HtmlEventType::MouseUp, x, y, 800.0, 600.0);
    assert!(frame.doc.element_scroll_top(s) > 0.0);
    frame.update_frame();
    assert_eq!(scrolled(&frame), [false, false, true]);
}

#[test]
fn removed_scrollers_forget_their_scrolled_direction() {
    let mut frame = frame(SCROLLER);
    let s = frame.doc.get_element_by_id("s").unwrap();
    frame.doc.element_scroll_by(s, 0.0, 50.0);
    frame.update_frame();
    assert_eq!(scrolled(&frame), [false, false, true]);
    let parent = frame.doc.parent_node(s);
    frame.doc.remove_child(s);
    frame.update_frame();
    frame.doc.append_child(parent, s);
    frame.update_frame();
    assert_eq!(scrolled(&frame), [true, false, false], "a re-inserted scroller starts unscrolled");
}

/// css-scroll-snap-1 in reversed scroll origins. Matches Chrome 155
/// (`scroll2/rtlsnap.html`): rtl inline snapping, end alignment, and a
/// vertical-rl block axis, with directional relative scrolls.
#[test]
fn snapping_follows_rtl_and_vertical_rl_scroll_origins() {
    let mut frame = frame(r#"<style>body{margin:0}
.s{width:200px;height:100px;overflow:auto;scroll-snap-type:x mandatory;display:flex;scrollbar-width:none}
.c{flex:none;width:150px;height:80px;scroll-snap-align:start}
.vb{writing-mode:vertical-rl;width:200px;height:100px;overflow:auto;scroll-snap-type:x mandatory;scrollbar-width:none}
.vb div{block-size:150px;inline-size:80px;scroll-snap-align:start}</style>
<div class=s id=a dir=rtl><div class=c></div><div class=c></div><div class=c></div><div class=c></div></div>
<div class=s id=b dir=rtl style="scroll-snap-type:x proximity"><div class=c style="scroll-snap-align:end"></div><div class=c style="scroll-snap-align:end"></div><div class=c style="scroll-snap-align:end"></div><div class=c style="scroll-snap-align:end"></div></div>
<div class=vb id=c><div></div><div></div><div></div><div></div></div>"#);
    let doc = &mut frame.doc;
    let [a, b, c] = ["a", "b", "c"].map(|id| doc.get_element_by_id(id).unwrap());
    doc.element_scroll_by(a, -100.0, 0.0);
    assert_eq!(doc.element_scroll_left(a), -150.0, "directional relative scroll");
    doc.element_scroll_to(a, -260.0, 0.0);
    assert_eq!(doc.element_scroll_left(a), -300.0);
    doc.element_scroll_to(a, -10.0, 0.0);
    assert_eq!(doc.element_scroll_left(a), 0.0);
    doc.element_scroll_to(b, -140.0, 0.0);
    assert_eq!(doc.element_scroll_left(b), -100.0, "end alignment in rtl");
    doc.element_scroll_to(c, -100.0, 0.0);
    assert_eq!(doc.element_scroll_left(c), -150.0, "vertical-rl block axis");
    doc.element_scroll_by(c, -40.0, 0.0);
    assert_eq!(doc.element_scroll_left(c), -300.0);
}

/// Chrome animates key scrolls whatever `scroll-behavior` says, and a key
/// pressed during the motion steps from its target, so held keys accumulate.
#[test]
fn key_scrolls_animate_and_accumulate_from_the_running_target() {
    let mut frame = frame(SCROLLER);
    let s = frame.doc.get_element_by_id("s").unwrap();
    frame.doc.focus(s);
    assert!(press(&mut frame.doc, 40, false));
    assert_eq!(frame.doc.element_scroll_top(s), 0.0, "the step animates");
    let motion = frame.doc.smooth_scrolls.iter().find(|m| m.element_id == s).unwrap().clone();
    assert_eq!((motion.target_y, motion.duration.as_millis()), (40.0, 200));
    let mid = motion.start_time + motion.duration / 2;
    frame.doc.tick_smooth_scrolls(mid);
    let halfway = frame.doc.element_scroll_top(s);
    assert!(halfway > 0.0 && halfway < 40.0, "halfway: {halfway}");
    assert!(press(&mut frame.doc, 40, false));
    let motion = frame.doc.smooth_scrolls.iter().find(|m| m.element_id == s).unwrap().clone();
    assert_eq!(motion.target_y, 80.0, "the second step adds to the running target");
    assert_eq!(motion.start_y, halfway, "and starts where the box is");
    frame.doc.tick_smooth_scrolls(std::time::Instant::now() + std::time::Duration::from_secs(1));
    assert_eq!(frame.doc.element_scroll_top(s), 80.0);
    assert!(frame.doc.smooth_scrolls.is_empty());
    // The viewport animates too.
    frame.doc.blur(s);
    assert!(press(&mut frame.doc, 34, false));
    assert_eq!(frame.doc.scroll_y, 0.0);
    let page = frame.doc.smooth_scrolls.iter().find(|m| m.element_id == 0).unwrap().clone();
    assert!((page.target_y - 525.0).abs() < 0.01, "87.5% of 600px: {}", page.target_y);
    assert_eq!(page.duration.as_millis(), 100);
    frame.doc.tick_smooth_scrolls(std::time::Instant::now() + std::time::Duration::from_secs(1));
    assert!((frame.doc.scroll_y - 525.0).abs() < 0.01);
}

/// Chrome 130+ (KeyboardFocusableScrollers), matching the probe in
/// `scratchpad/scroll/kf.html`: `focus()` reaches any user-scrollable box
/// with overflow (a, b, f; not c without overflow, d hidden, e `scroll`
/// without overflow), and Tab stops on one without a keyboard-focusable
/// descendant (a, f) as if it had `tabindex=0`; `tabIndex` stays -1.
#[test]
fn scrollers_without_focusable_content_are_keyboard_focusable() {
    let mut frame = frame(r#"<style>body{margin:0} div.s{height:50px}</style>
<div class=s id=a style="overflow:auto"><div style="height:200px">a</div></div>
<div class=s id=b style="overflow:auto"><div style="height:200px"><button id=bb>x</button></div></div>
<div class=s id=c style="overflow:auto"><div style="height:20px">c</div></div>
<div class=s id=d style="overflow:hidden"><div style="height:200px">d</div></div>
<div class=s id=e style="overflow:scroll"><div style="height:20px">e</div></div>
<div class=s id=f style="overflow:auto"><div style="height:200px"><span tabindex=-1>f</span></div></div>
<div style="height:2000px"></div>"#);
    let doc = &mut frame.doc;
    let [a, b, bb, c, d, e, f] = ["a", "b", "bb", "c", "d", "e", "f"].map(|id| doc.get_element_by_id(id).unwrap());
    let mut order = Vec::new();
    for _ in 0..3 {
        assert!(doc.focus_next());
        order.push(doc.focused_box);
    }
    assert_eq!(order, [a, bb, f], "Tab order");
    assert!(doc.focus_next());
    assert_eq!(doc.focused_box, a, "wraps; the viewport's boxes are not stops");
    for (id, focusable) in [(a, true), (b, true), (c, false), (d, false), (e, false), (f, true)] {
        doc.blur(doc.focused_box);
        doc.focus(id);
        assert_eq!(doc.focused_box == id, focusable, "focus() on #{id}");
    }
    // A focused scroller takes the scrolling keys.
    doc.focus(a);
    assert!(key(doc, 40, false));
    assert_eq!(doc.element_scroll_top(a), 40.0);
    assert_eq!(doc.scroll_y, 0.0);
}

/// WPT `scroll-state-scrolled-scrollbar-button-clicks`: a press where a
/// classic down arrow button would be (the scroller's bottom-right). The
/// engine draws no arrow buttons (as Chrome on macOS), so it is a track
/// press below the thumb: a relative scroll that records `scrolled: bottom`.
#[test]
fn a_press_at_the_bottom_of_the_vertical_track_is_a_relative_scroll() {
    let mut frame = frame(SCROLLER);
    let s = frame.doc.get_element_by_id("s").unwrap();
    let rect = frame.doc.get_node(s).unwrap().layout.border_rect;
    let sbw = frame.doc.get_node(s).unwrap().style.scrollbar_width_px();
    let (x, y) = (rect.x + rect.w - sbw * 0.5, rect.y + rect.h - 8.0);
    assert!(frame.doc.process_scrollbar_event(HtmlEventType::MouseDown, x, y, 800.0, 600.0));
    frame.doc.process_scrollbar_event(HtmlEventType::MouseUp, x, y, 800.0, 600.0);
    assert!(frame.doc.element_scroll_top(s) > 0.0);
    frame.update_frame();
    assert_eq!(scrolled(&frame), [false, false, true]);
}
