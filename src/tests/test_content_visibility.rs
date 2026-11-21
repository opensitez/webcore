//! `content-visibility: auto` relevance (css-contain-2 §4.1).

use crate::html::parse_html;
use crate::layout::LayoutEngine;
use crate::types::Document;

fn layout_with(engine: &mut LayoutEngine, html: &str) -> Document {
    let mut doc = parse_html(html);
    engine.viewport_w = 400.0;
    engine.viewport_h = 300.0;
    engine.layout(&mut doc, 400.0);
    doc
}

fn id(doc: &Document, name: &str) -> u32 {
    doc.get_element_by_id(name).unwrap()
}

fn height(doc: &Document, name: &str) -> f32 {
    doc.get_box_by_id(id(doc, name)).unwrap().layout.border_rect.h
}

fn skipped(doc: &Document, name: &str) -> bool {
    doc.get_box_by_id(id(doc, name)).unwrap().skips_contents()
}

const LIST: &str = r#"<style>body { margin:0 }
    .item { content-visibility:auto; contain-intrinsic-size:auto 50px }
    .inner { height:200px }</style>
    <div id=a class=item><div id=a-inner class=inner></div></div>
    <div id=spacer style="height:1000px"></div>
    <div id=b class=item><div id=b-inner class=inner></div></div>
    <div id=c class=item><div id=c-inner class=inner></div></div>"#;

#[test]
fn onscreen_auto_box_is_laid_out_and_offscreen_box_uses_its_intrinsic_size() {
    let mut engine = LayoutEngine::new();
    let doc = layout_with(&mut engine, LIST);
    assert!(!skipped(&doc, "a"), "an on-screen box is relevant after one layout call");
    assert_eq!(height(&doc, "a"), 200.0);
    assert!(skipped(&doc, "b") && skipped(&doc, "c"));
    assert_eq!(height(&doc, "b"), 50.0, "skipped contents size from contain-intrinsic-size");
    // Skipped contents were never laid out.
    assert_eq!(height(&doc, "b-inner"), 0.0);
    assert_eq!(doc.get_box_by_id(id(&doc, "b")).unwrap().layout.border_rect.y, 1200.0);
}

#[test]
fn scrolling_near_an_auto_box_relays_out_only_toggled_boxes() {
    let mut engine = LayoutEngine::new();
    let mut doc = layout_with(&mut engine, LIST);
    // Within half a viewport (150px) of b's top at 1200px.
    doc.scroll_y = 800.0;
    assert!(doc.refresh_content_visibility_relevance());
    assert!(doc.has_dirty_layout(), "the toggled box waits for the next layout");
    assert!(!doc.refresh_content_visibility_relevance(), "unchanged inputs are not re-checked");
    engine.layout(&mut doc, 400.0);
    assert!(!skipped(&doc, "b"));
    assert_eq!(height(&doc, "b-inner"), 200.0);
    assert!(skipped(&doc, "c"), "c starts at 1400px, beyond the margin at scroll 800");
    // Scrolling away skips again; contain-intrinsic-size:auto keeps the size
    // laid out while visible, so the page does not jump.
    doc.scroll_y = 0.0;
    assert!(doc.refresh_content_visibility_relevance());
    engine.layout(&mut doc, 400.0);
    assert!(skipped(&doc, "b"));
    assert_eq!(height(&doc, "b"), 200.0, "remembered size replaces the 50px placeholder");
}

#[test]
fn focus_inside_an_offscreen_auto_box_makes_it_relevant() {
    let mut engine = LayoutEngine::new();
    let mut doc = layout_with(
        &mut engine,
        r#"<style>body { margin:0 }</style>
        <div style="height:2000px"></div>
        <div id=box style="content-visibility:auto"><button id=button>go</button></div>"#,
    );
    assert!(skipped(&doc, "box"));
    // Skipped auto contents stay focusable (unlike content-visibility:hidden).
    doc.focus(id(&doc, "button"));
    assert_eq!(doc.focused_box, id(&doc, "button"));
    // Focusing scrolls into view, so inside skipped contents it marks the
    // auto ancestors relevant at once and defers the scroll to the next
    // layout (`defer_scroll_into_skipped_contents`); a relevance refresh
    // then has nothing left to toggle.
    assert!(doc.get_box_by_id(id(&doc, "box")).unwrap().layout.content_visibility_relevant);
    assert!(!doc.refresh_content_visibility_relevance());
    engine.layout(&mut doc, 400.0);
    assert!(!skipped(&doc, "box"));
    assert!(height(&doc, "button") > 0.0);
}

#[test]
fn relevance_changes_fire_contentvisibilityautostatechange_after_layout() {
    let mut engine = LayoutEngine::new();
    let mut doc = parse_html(LIST);
    let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    for name in ["a", "b"] {
        let target = id(&doc, name);
        let seen = log.clone();
        doc.add_event_listener(
            target,
            "contentvisibilityautostatechange",
            Box::new(move |event, _| {
                seen.lock().unwrap().push((event.target, event.skipped));
            }),
            crate::dom::events::ListenerOptions::default(),
        );
    }
    engine.viewport_w = 400.0;
    engine.viewport_h = 300.0;
    engine.layout(&mut doc, 400.0);
    assert!(log.lock().unwrap().is_empty(), "layout queues the event");
    assert!(doc.has_pending_scroll_events(), "the queued event requests an update");
    doc.run_scroll_steps();
    let (a, b) = (id(&doc, "a"), id(&doc, "b"));
    // Chrome: every auto box is first observed skipped, then a turns relevant.
    assert_eq!(*log.lock().unwrap(), [(a, true), (b, true), (a, false)]);
    log.lock().unwrap().clear();
    doc.scroll_y = 900.0;
    doc.refresh_content_visibility_relevance();
    engine.layout(&mut doc, 400.0);
    doc.run_scroll_steps();
    // c toggled relevant and back within the update, so it reports nothing.
    assert_eq!(*log.lock().unwrap(), [(a, true), (b, false)]);
}

fn settle(frame: &mut crate::frame::EngineFrame) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    for _ in 0..200 {
        frame.update_frame();
        if !frame.needs_render() && !frame.doc.has_dirty_layout() { return; }
        assert!(std::time::Instant::now() < deadline, "frame did not settle");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

/// css-contain-2 §4.1: an element in the top layer, or containing one,
/// is relevant to the user. A modal dialog opened inside an offscreen auto
/// box lays out and paints centred in the viewport (WPT
/// `content-visibility-with-top-layer-004`).
#[test]
fn a_modal_dialog_inside_an_offscreen_auto_box_is_laid_out_and_painted() {
    let doc = parse_html(r#"<style>body{margin:0}
        .box{width:100px;height:100px;border:1px solid black}
        .auto{content-visibility:auto}
        .spacer{width:10px;height:3000px}</style>
        <div class=spacer></div>
        <div id=container class="box auto">content<dialog id=dialog>PASS<div id=inner></div></dialog></div>"#);
    let mut frame = crate::frame::EngineFrame::new(doc, 800.0, 600.0);
    settle(&mut frame);
    assert!(skipped(&frame.doc, "container"));
    let dialog = id(&frame.doc, "dialog");
    frame.doc.show_dialog(dialog, true);
    settle(&mut frame);
    assert!(!skipped(&frame.doc, "container"), "a top-layer descendant makes the box relevant");
    let rect = frame.doc.get_box_by_id(dialog).unwrap().layout.border_rect;
    assert!(rect.h > 0.0 && rect.y >= 0.0 && rect.y + rect.h <= 600.0,
        "the modal dialog is centred in the viewport: {rect:?}");
    let list = crate::renderer::display_list_builder::build_display_list(&frame.doc.root, 800.0, 600.0);
    let pass = list.commands.iter().find_map(|cmd| match cmd {
        crate::renderer::display_list::PaintCmd::Text { text, y, .. } if text.contains("PASS") => Some(*y),
        _ => None,
    });
    assert!(pass.is_some_and(|y| (0.0..600.0).contains(&y)), "the dialog's text paints in the viewport: {pass:?}");
}

#[test]
fn frame_updates_determine_relevance_on_load_and_after_scrolling() {
    let mut frame = crate::frame::EngineFrame::new(parse_html(LIST), 400.0, 300.0);
    let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let b = id(&frame.doc, "b");
    let seen = log.clone();
    frame.doc.add_event_listener(b, "contentvisibilityautostatechange", Box::new(move |event, _| {
        seen.lock().unwrap().push(event.skipped);
    }), crate::dom::events::ListenerOptions::default());
    settle(&mut frame);
    assert!(!skipped(&frame.doc, "a"), "on-screen content is laid out on load");
    assert_eq!(height(&frame.doc, "a-inner"), 200.0);
    assert!(skipped(&frame.doc, "b"));
    assert_eq!(*log.lock().unwrap(), [true]);
    frame.scroll(0.0, 800.0);
    settle(&mut frame);
    assert!(!skipped(&frame.doc, "b"), "scrolling near the box resumes its layout");
    assert_eq!(height(&frame.doc, "b-inner"), 200.0);
    assert_eq!(*log.lock().unwrap(), [true, false]);
}

/// css-contain-2 §4.1: `scrollIntoView()` on a target inside skipped
/// `content-visibility:auto` contents makes the box relevant, lays it out and
/// then scrolls to the target (Chrome lays out synchronously; this document
/// owns no fonts, so the scroll completes at the end of the next layout).
/// `content-visibility:hidden` contents stay unreachable.
#[test]
fn scroll_into_view_inside_skipped_auto_contents_lays_out_then_scrolls() {
    let mut engine = LayoutEngine::new();
    let mut doc = layout_with(&mut engine, r#"<style>body { margin:0 }</style>
        <div style="height:2000px"></div>
        <div id=box style="content-visibility:auto;contain-intrinsic-size:auto 50px">
          <div style="height:300px"></div><p id=target style="height:20px;margin:0">t</p></div>
        <div id=hidden style="content-visibility:hidden"><p id=unreachable>u</p></div>
        <div style="height:2000px"></div>"#);
    assert!(skipped(&doc, "box"));
    assert_eq!(height(&doc, "box"), 50.0);
    doc.scroll_into_view(id(&doc, "unreachable"));
    assert_eq!(doc.scroll_y, 0.0, "hidden contents are never forced relevant");
    doc.scroll_into_view(id(&doc, "target"));
    assert!(doc.has_dirty_layout());
    engine.layout(&mut doc, 400.0);
    assert!(!skipped(&doc, "box"));
    assert_eq!(height(&doc, "box"), 320.0);
    assert_eq!(height(&doc, "target"), 20.0);
    assert!((doc.scroll_y - 2300.0).abs() < 0.5, "scrolled to the target: {}", doc.scroll_y);
    // On screen now, so the box stays relevant without the override.
    doc.refresh_content_visibility_relevance();
    engine.layout(&mut doc, 400.0);
    assert!(!skipped(&doc, "box"));
}

/// css-contain-2 §3.3 / css-sizing-4 §5: a size-contained box sizes as if
/// empty from `contain-intrinsic-*`. Chrome 155 (`wm5/cv2.html`,
/// `wm5/cv3.html`): an intrinsic-keyword width of a skipped box is its
/// contain-intrinsic-width (70px for min/max/fit-content), and a vertical
/// box contained in its block axis is `contain-intrinsic-width` wide (25px,
/// 0px without it, 15px for `auto 15px` with no remembered size) whatever
/// its block children.
#[test]
fn contained_intrinsic_sizes_apply_to_keyword_widths_and_vertical_block_sizes() {
    let doc = crate::tests::harness::parse_and_layout(r#"<!doctype html><style>body{margin:0;font:16px/20px monospace}</style>
        <div id=g1 style="content-visibility:hidden;contain-intrinsic-inline-size:70px;width:max-content">gg</div>
        <div id=g3 style="content-visibility:hidden;contain-intrinsic-width:70px;width:min-content">gg</div>
        <div id=g4 style="content-visibility:hidden;contain-intrinsic-width:70px;width:fit-content">gg</div>
        <div style="writing-mode:vertical-rl;height:100px">
        <div id=v1 style="contain:size;contain-intrinsic-size:25px 35px"><div style="width:60px">a</div></div>
        <div id=v2 style="contain:size"><div style="width:60px">b</div></div>
        <div id=v3 style="contain:size;contain-intrinsic-size:auto 15px"><div style="width:60px">c</div></div>
        </div>"#, 1280.0);
    let rect = |name: &str| {
        let r = doc.get_box_by_id(id(&doc, name)).unwrap().layout.border_rect;
        [r.x, r.y, r.w, r.h]
    };
    for name in ["g1", "g3", "g4"] {
        assert_eq!(rect(name)[2], 70.0, "{name}");
    }
    assert_eq!(rect("v1"), [15.0, 0.0, 25.0, 100.0]);
    assert_eq!(rect("v2"), [15.0, 0.0, 0.0, 100.0]);
    assert_eq!(rect("v3"), [0.0, 0.0, 15.0, 100.0]);
}

/// css-contain-2 §4 with Chrome 155 (WPT `content-visibility-095`): a hidden
/// table does not skip its contents (size containment does not apply to it)
/// but gets the layout and paint containment that `hidden` implies, so it
/// is the containing block of its positioned descendants. A hidden row, an
/// internal table box, gets neither.
#[test]
fn hidden_table_keeps_contents_but_contains_layout_and_paint() {
    let doc = crate::tests::harness::parse_and_layout(r#"<!doctype html><style>
        body{margin:0} table{width:150px;height:150px;content-visibility:hidden}
        tr{content-visibility:hidden} #p{position:absolute}</style>
        <table id=t><tr id=r><td id=d><div id=p>Some positioned text here</div></td></tr></table>"#, 800.0);
    let node = |name: &str| doc.get_box_by_id(id(&doc, name)).unwrap();
    let table = node("t");
    assert!(!table.skips_contents());
    assert!(table.has_layout_containment() && table.has_paint_containment());
    assert!(!node("r").has_layout_containment() && !node("r").has_paint_containment());
    // The table, not the viewport, is the containing block: the text wraps
    // within its 150px width.
    let p = node("p").layout.border_rect;
    assert!(p.w <= 150.0, "{p:?}");
}

/// css-contain-2 §4.1: an auto box whose contents are part of the selection
/// is relevant to the user even when neither boundary point is inside it
/// (a range from the spacer before it to the box after it).
#[test]
fn a_selection_spanning_an_offscreen_auto_box_makes_it_relevant() {
    let mut engine = LayoutEngine::new();
    let mut doc = layout_with(&mut engine, LIST);
    assert!(skipped(&doc, "b"));
    let (spacer, c) = (id(&doc, "spacer"), id(&doc, "c"));
    assert!(doc.selection_set_base_and_extent(spacer, 0, c, 0));
    assert!(doc.refresh_content_visibility_relevance());
    engine.layout(&mut doc, 400.0);
    assert!(!skipped(&doc, "b"), "b lies inside the selection");
    doc.selection_remove_all_ranges();
    assert!(doc.refresh_content_visibility_relevance());
    engine.layout(&mut doc, 400.0);
    assert!(skipped(&doc, "b"));
}

/// The progressive `layout_above_fold`/`layout_remainder` passes settle
/// `content-visibility: auto` relevance like a full layout: the on-screen
/// box is laid out above the fold, and the offscreen ones stay skipped.
#[test]
fn above_fold_and_remainder_passes_settle_auto_relevance() {
    let mut engine = LayoutEngine::new();
    let mut doc = layout_with(&mut engine, LIST);
    // Present `a` skipped again, as a stale first pass would, and relay out
    // everything through the progressive entry points.
    let a = id(&doc, "a");
    doc.find_webcore_mut(a).unwrap().layout.content_visibility_relevant = false;
    crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
    engine.layout_above_fold(&mut doc, 400.0);
    assert!(!skipped(&doc, "a"), "the on-screen box is relevant above the fold");
    assert_eq!(height(&doc, "a"), 200.0);
    engine.layout_remainder(&mut doc, 400.0);
    assert!(!skipped(&doc, "a"));
    assert!(skipped(&doc, "b") && skipped(&doc, "c"));
    assert_eq!(height(&doc, "b"), 50.0);
}

/// A forced `scrollIntoView()` that runs as a smooth scroll keeps the
/// target's skipped `auto` ancestors relevant until the animation ends;
/// before, the first relevance check after layout skipped the box again
/// while the scroll was still on its way to it.
#[test]
fn smooth_scroll_into_skipped_auto_contents_keeps_the_box_relevant_while_animating() {
    let mut engine = LayoutEngine::new();
    let mut doc = layout_with(&mut engine, r#"<style>html { scroll-behavior:smooth } body { margin:0 }</style>
        <div style="height:2000px"></div>
        <div id=box style="content-visibility:auto;contain-intrinsic-size:auto 50px">
          <div style="height:300px"></div><p id=target style="height:20px;margin:0">t</p></div>
        <div style="height:2000px"></div>"#);
    assert!(skipped(&doc, "box"));
    doc.scroll_into_view(id(&doc, "target"));
    engine.layout(&mut doc, 400.0);
    assert!(!doc.smooth_scrolls.is_empty(), "fixture must scroll smoothly");
    assert!(doc.scroll_y < 1000.0, "the animation has not reached the box yet");
    doc.content_visibility_key = None;
    doc.refresh_content_visibility_relevance();
    engine.layout(&mut doc, 400.0);
    assert!(!skipped(&doc, "box"), "still relevant mid-animation");
    // An animation that ends away from the box no longer keeps it relevant.
    doc.smooth_scrolls.clear();
    doc.content_visibility_key = None;
    assert!(doc.refresh_content_visibility_relevance());
    engine.layout(&mut doc, 400.0);
    assert!(skipped(&doc, "box"));
}

/// css-contain-2 §4.1: a popover in the top layer is relevant to the user,
/// so a `content-visibility: auto` box holding it is laid out and painted
/// (WPT `content-visibility-with-popover-top-layer-005`), and a popover
/// shown while its box is `hidden` paints once the box is shown again
/// (`-003`).
#[test]
fn popovers_inside_auto_and_unhidden_boxes_are_painted() {
    let paints_pass = |frame: &crate::frame::EngineFrame| -> Result<(), String> {
        let list = crate::renderer::display_list_builder::build_display_list(&frame.doc.root, 800.0, 600.0);
        let texts: Vec<(f32, f32)> = list.commands.iter().filter_map(|cmd| match cmd {
            crate::renderer::display_list::PaintCmd::Text { text, x, y, .. } if text.contains("PASS") => Some((*x, *y)),
            _ => None,
        }).collect();
        if texts.iter().any(|&(_, y)| (0.0..600.0).contains(&y)) { return Ok(()); }
        let popover = frame.doc.get_box_by_id(id(&frame.doc, "popover")).unwrap();
        Err(format!("PASS texts {texts:?}; popover rect {:?} display {:?} top layer {:?}",
            popover.layout.border_rect, popover.used_display(), popover.top_layer_kind))
    };
    let doc = parse_html(r#"<style>body{margin:0}.box{width:100px;height:100px;border:1px solid black}
        .auto{content-visibility:auto}.spacer{width:10px;height:3000px}</style>
        <div class=spacer></div><div id=container class="box auto">text<div popover id=popover>PASS<div id=inner></div></div></div>"#);
    let mut frame = crate::frame::EngineFrame::new(doc, 800.0, 600.0);
    settle(&mut frame);
    assert!(skipped(&frame.doc, "container"));
    let popover = id(&frame.doc, "popover");
    assert!(frame.doc.show_popover(popover));
    settle(&mut frame);
    assert!(!skipped(&frame.doc, "container"), "a top-layer popover makes the auto box relevant");
    paints_pass(&frame).unwrap_or_else(|why| panic!("the popover's text paints in the viewport: {why}"));

    let doc = parse_html(r#"<style>body{margin:0}.box{width:100px;height:100px;border:1px solid black}
        .hidden{content-visibility:hidden}</style>
        <div id=container class=box>text<div popover id=popover>PASS<div id=inner></div></div></div>"#);
    let mut frame = crate::frame::EngineFrame::new(doc, 800.0, 600.0);
    settle(&mut frame);
    let container = id(&frame.doc, "container");
    let popover = id(&frame.doc, "popover");
    frame.doc.set_attribute(container, "class", "box hidden");
    settle(&mut frame);
    assert!(frame.doc.show_popover(popover));
    settle(&mut frame);
    frame.doc.set_attribute(container, "class", "box");
    settle(&mut frame);
    paints_pass(&frame).unwrap_or_else(|why| panic!("the popover shown while hidden paints once the box is shown: {why}"));

    // The WPT references call `showPopover()` from an inline script, before
    // the first layout.
    let mut doc = parse_html(r#"<style>body{margin:0}.box{width:100px;height:100px;border:1px solid black}
        .spacer{width:10px;height:3000px}</style>
        <div class=spacer></div><div id=container class=box>content<div popover id=popover>PASS<div id=inner></div></div></div>"#);
    let popover = doc.get_element_by_id("popover").unwrap();
    assert!(doc.show_popover(popover));
    let mut frame = crate::frame::EngineFrame::new(doc, 800.0, 600.0);
    settle(&mut frame);
    paints_pass(&frame).unwrap_or_else(|why| panic!("a popover shown before the first layout paints: {why}"));
}

/// The relevance check uses the box's ink overflow: `overflow-clip-margin`
/// widens the clip of a paint-contained `auto` box, so a box whose clip
/// margin reaches into the viewport margin is relevant although its border
/// box is far below it (WPT `overflow-clip-margin-007`/`-012`).
#[test]
fn a_clip_margin_reaching_the_viewport_margin_makes_an_auto_box_relevant() {
    let mut engine = LayoutEngine::new();
    let doc = layout_with(
        &mut engine,
        r#"<style>body { margin:0 }
        .item { content-visibility:auto; contain-intrinsic-size:auto 50px; width:100px }
        .inner { height:200px }</style>
        <div style="height:1000px"></div>
        <div id=m class=item style="overflow-clip-margin:600px"><div id=m-inner class=inner></div></div>
        <div id=n class=item><div id=n-inner class=inner></div></div>"#,
    );
    // The viewport is 300px tall with a 50% margin: 1000 - 600 = 400 <= 450.
    assert!(!skipped(&doc, "m"), "the clip margin reaches the viewport margin");
    assert_eq!(height(&doc, "m"), 200.0);
    assert!(skipped(&doc, "n"), "the plain box at 1200px stays skipped");
    assert_eq!(height(&doc, "n"), 50.0);
}

/// A page that shrinks under its scroll offset is presented scrolled back
/// into range, so an auto box on screen at the clamped offset is relevant
/// even while the stale offset still points past the end (WPT
/// `content-visibility-animation-and-scroll`; Chrome 156).
#[test]
fn auto_box_is_judged_at_the_scroll_offset_clamped_to_a_shrunken_page() {
    let mut engine = LayoutEngine::new();
    let mut doc = layout_with(&mut engine, r#"<style>body { margin:0 }</style>
        <div id=spacer style="height:1000px"></div>
        <div id=c style="content-visibility:auto; contain-intrinsic-size:100px 100px">
            <div id=t style="height:100px"></div></div>"#);
    doc.viewport_w = 400.0;
    doc.viewport_h = 300.0;
    doc.scroll_y = 1000.0;
    doc.refresh_content_visibility_relevance();
    engine.layout(&mut doc, 400.0);
    assert!(!skipped(&doc, "c"), "scrolled to the box");
    let spacer = id(&doc, "spacer");
    doc.set_attribute(spacer, "style", "height:0px");
    engine.layout(&mut doc, 400.0);
    assert!(!skipped(&doc, "c"), "the clamped offset 0 shows the box at the top");
    assert_eq!(height(&doc, "t"), 100.0);
}

/// Focus inside skipped `auto` contents scrolls, after the layout that makes
/// them relevant, to the nearest edge like any focus scroll; only
/// `scrollIntoView()` aligns to the block start (WPT
/// `content-visibility-064`: the focused box ends at the viewport's bottom).
#[test]
fn deferred_focus_scroll_aligns_to_the_nearest_edge() {
    let html = r#"<style>body { margin:0 }</style>
        <div style="height:2000px"></div>
        <div id=box style="content-visibility:auto; contain-intrinsic-size:50px 150px">
            <div style="height:300px"></div><button id=t style="display:block;height:50px">go</button></div>
        <div style="height:2000px"></div>"#;
    let mut engine = LayoutEngine::new();
    let mut doc = layout_with(&mut engine, html);
    doc.viewport_w = 400.0;
    doc.viewport_h = 300.0;
    doc.focus(id(&doc, "t"));
    engine.layout(&mut doc, 400.0);
    let target = doc.get_box_by_id(id(&doc, "t")).unwrap().layout.border_rect;
    assert_eq!(target.y, 2300.0);
    assert_eq!(doc.scroll_y, target.bottom() - 300.0, "focus: bottom edge on the viewport's bottom");
    let mut doc = layout_with(&mut engine, html);
    doc.viewport_w = 400.0;
    doc.viewport_h = 300.0;
    doc.scroll_into_view(id(&doc, "t"));
    engine.layout(&mut doc, 400.0);
    assert_eq!(doc.scroll_y, 2300.0, "scrollIntoView(): block start");
}

/// css-contain-2 §4.1: the relevance `scrollIntoView()` forces on skipped
/// `auto` ancestors ends with the scroll; relevance is determined again at
/// the new offset at once, not only when an embedder's event loop next
/// checks it. A target in the clipped overflow of an auto box scrolls to the
/// clamped page end, far below the box, so the box is skipped again and a
/// later change to its clipped child does not grow it (WPT
/// `content-visibility-vs-scrollIntoView-002`).
#[test]
fn forced_relevance_ends_with_the_deferred_scroll() {
    let mut engine = LayoutEngine::new();
    let mut doc = layout_with(&mut engine, r#"<style>body { margin:0 }
        .auto { content-visibility:auto; contain-intrinsic-size:auto 1px auto 1000px }
        .child { height:4000px; position:relative }</style>
        <div style="height:8000px"></div>
        <div id=e3 class=auto><div id=clip style="overflow:clip;height:2000px"><div class=child>
            <div id=target style="position:absolute;bottom:0;height:20px;width:20px"></div></div></div></div>
        <div id=e4 class=auto><div class=child></div></div>"#);
    doc.viewport_w = 400.0;
    doc.viewport_h = 300.0;
    assert!(skipped(&doc, "e3"));
    doc.scroll_into_view(id(&doc, "target"));
    engine.layout(&mut doc, 400.0);
    // e3 laid out 2000px tall, e4 still skipped at 1000px: the page ends at
    // 11000, so the scroll clamps to 10700 and e3 (8000..10000) is far above
    // the viewport's 150px proximity margin.
    assert_eq!(doc.scroll_y, 10700.0, "clamped to the page end");
    assert!(doc.has_dirty_layout(), "the toggles are laid out by the next layout");
    engine.layout(&mut doc, 400.0);
    assert!(skipped(&doc, "e3"), "far offscreen after the scroll");
    assert!(!skipped(&doc, "e4"), "on screen after the scroll");
    let before = height(&doc, "e3");
    assert!(before <= 2000.0, "skipped at its remembered or intrinsic size: {before}");
    let clip = id(&doc, "clip");
    doc.set_attribute(clip, "style", "overflow:clip");
    engine.layout(&mut doc, 400.0);
    assert!(skipped(&doc, "e3"), "a change inside skipped contents keeps the box skipped");
    assert_eq!(height(&doc, "e3"), before, "the clipped child's new height does not grow the box");
}
