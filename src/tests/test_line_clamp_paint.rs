//! What a `line-clamp` container paints (css-overflow-4 §5, `continue:
//! collapse`): the block ellipsis follows the clamped line's content, and
//! content after the clamp point is not painted. Expectations follow WPT
//! `css-overflow/line-clamp/*`.

use crate::renderer::display_list::PaintCmd;
use crate::renderer::display_list_builder::build_display_list;

/// A frame laid out with real fonts: the font-less engine measures text and
/// `lh` by fallback ratios, which the room a clamped line makes for the
/// ellipsis and a height clamp's limit depend on.
struct FontFrame { frame: crate::frame::EngineFrame, _renderer: Box<crate::Renderer> }

impl std::ops::Deref for FontFrame {
    type Target = crate::frame::EngineFrame;
    fn deref(&self) -> &Self::Target { &self.frame }
}

impl std::ops::DerefMut for FontFrame {
    fn deref_mut(&mut self) -> &mut Self::Target { &mut self.frame }
}

impl FontFrame {
    /// The display list painted with the same fonts: paint measures the
    /// ellipsis and the clamped run against them.
    fn display_list(&self) -> crate::renderer::display_list::DisplayList {
        crate::renderer::display_list_builder::build_display_list_full_with_font_system(
            &self.frame.doc.root, 800.0, 600.0, 0.0, 0.0, 0, 0, &std::collections::HashSet::new(), "",
            self.frame.engine.font_system)
    }
}

fn font_frame(html: &str) -> FontFrame {
    // The system fonts, as the WPT probe and `Renderer::load_html` use:
    // the cache test font system has no monospace face, so `ch` widths and
    // the ellipsis's width come out of unrelated faces there.
    let mut renderer = Box::new(crate::Renderer::new());
    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(html), 800.0, 600.0);
    frame.engine.font_system = Some(&mut renderer.font_system as *mut _);
    frame.update_frame();
    FontFrame { frame, _renderer: renderer }
}

fn texts(body: &str) -> Vec<(String, f32, f32)> {
    let frame = font_frame(&format!(
        "<!doctype html><html><body style='margin:0'><style>.c{{line-clamp:2;font:16px/20px monospace;width:300px}}</style>{body}</body></html>"));
    frame.display_list().commands.iter().filter_map(|cmd| match cmd {
        PaintCmd::Text { text, x, y, .. } => Some((text.clone(), *x, *y)),
        _ => None,
    }).collect()
}

fn painted(texts: &[(String, f32, f32)]) -> String {
    texts.iter().map(|(text, ..)| text.as_str()).collect::<Vec<_>>().join("|")
}

/// WPT `line-clamp-001`: with `white-space: pre`, the clamped line ends in a
/// preserved segment break; the ellipsis follows `Line 2`, not a space.
#[test]
fn block_ellipsis_follows_content_before_a_preserved_segment_break() {
    let pre = texts("<div class=c style='white-space:pre'>Line 1\nLine 2\nLine 3</div>");
    let plain = texts("<div class=c>Line 1<br>Line 2<br>Line 3</div>");
    let ellipsis_x = |texts: &[(String, f32, f32)]| texts.iter().find_map(|(text, x, _)| (text == "…").then_some(*x));
    assert!(painted(&pre).contains("Line 2|…"), "{}", painted(&pre));
    assert!(!painted(&pre).contains("Line 3"), "{}", painted(&pre));
    let (a, b) = (ellipsis_x(&pre).unwrap(), ellipsis_x(&plain).unwrap());
    assert!((a - b).abs() < 0.5, "pre {a} vs br {b}");
}

/// WPT `line-clamp-017`, `line-clamp-with-abspos-004`, `-with-floats-003`:
/// lines and in-flow boxes after the clamp point in block descendants are
/// not painted; an absolutely positioned box whose containing block contains
/// the clamp point still is, and one inside a hidden box is not.
#[test]
fn content_after_a_descendant_clamp_point_is_not_painted() {
    let nested = texts("<div class=c><div>L1<br>L2<br>L3<br>L4</div><div>L5</div></div>");
    let nested_pre = texts("<div class=c><div style='white-space:pre'>L1\nL2\nL3\nL4</div><div>L5</div></div>");
    for texts in [&nested, &nested_pre] {
        let all = painted(texts);
        assert!(all.contains("L2|…"), "{all}");
        assert!(!all.contains("L3") && !all.contains("L4") && !all.contains("L5"), "{all}");
    }
    let abspos = texts("<div class=c><div>A</div><div>B</div><div style='position:absolute;top:100px'>Abs</div>\
        <div>C</div><div style='position:relative'>D<div style='position:absolute'>Inner</div></div>\
        <div style='float:left'>F</div></div>");
    let all = painted(&abspos);
    assert!(all.contains("Abs"), "{all}");
    assert!(!all.contains("C") && !all.contains("D") && !all.contains("Inner") && !all.contains('F'), "{all}");
}

/// Changing the clamp shows the content again (flags are cleared).
#[test]
fn removing_the_clamp_shows_content_after_the_old_clamp_point() {
    let doc = crate::parse_html("<!doctype html><html><body style='margin:0'>\
        <div id=c style='line-clamp:1;font:16px/20px monospace'><div>A</div><div>B</div></div></body></html>");
    let mut frame = crate::frame::EngineFrame::new(doc, 800.0, 600.0);
    frame.update_frame();
    let all = |frame: &crate::frame::EngineFrame| build_display_list(&frame.doc.root, 800.0, 600.0).commands.iter()
        .filter_map(|cmd| match cmd { PaintCmd::Text { text, .. } => Some(text.clone()), _ => None })
        .collect::<Vec<_>>().join("|");
    assert!(!all(&frame).contains('B'), "{}", all(&frame));
    let id = frame.doc.get_element_by_id("c").unwrap();
    frame.doc.set_style_property(id, "line-clamp", "none");
    frame.update_frame();
    assert!(all(&frame).contains('B'), "{}", all(&frame));
}

/// WPT `block-ellipsis-005`: the ellipsis takes the block container's style,
/// not that of the inline box it follows.
#[test]
fn block_ellipsis_takes_the_block_container_style() {
    let doc = crate::parse_html("<!doctype html><html><body style='margin:0'>\
        <div style='line-clamp:2;font:16px/30px monospace;color:rgb(0,128,128)'>A<br>\
        <span style='font-size:24px;font-weight:bold;color:rgb(128,0,128)'>B</span><br>C</div></body></html>");
    let mut frame = crate::frame::EngineFrame::new(doc, 800.0, 600.0);
    frame.update_frame();
    let list = build_display_list(&frame.doc.root, 800.0, 600.0);
    let (size, weight, color, x) = list.commands.iter().find_map(|cmd| match cmd {
        PaintCmd::Text { text, font_size, font_weight, color, x, .. } if text == "…" =>
            Some((*font_size, *font_weight, (color.r, color.g, color.b), *x)),
        _ => None,
    }).expect("ellipsis");
    assert_eq!((size, weight, color), (16.0, 400, (0, 128, 128)));
    // Right after the 24px `B`.
    assert!(x > 10.0 && x < 20.0, "{x}");
}

/// WPT `block-ellipsis-001`: the clamped line loses content back to the last
/// soft wrap opportunity where the ellipsis fits, not to a grapheme.
#[test]
fn block_ellipsis_truncates_at_a_soft_wrap_opportunity() {
    let all = painted(&texts("<div class=c style='width:97px'>aaaa bbbb ccc dddddd eeee</div>"));
    assert!(all.contains("ccc|…") && !all.contains('d'), "{all}");
    // Without a soft wrap opportunity the line's content is displaced (`-016`).
    let all = painted(&texts("<div class=c style='width:97px'>aaaa bbbb cccccccccccc eeee</div>"));
    assert!(!all.contains('c') && all.ends_with('…'), "{all}");
    // `nowrap` content does not offer its spaces (`-013`).
    let all = painted(&texts("<div class=c style='width:97px;white-space:pre'>aaaa\nccc dddddd eeee\nx</div>"));
    assert!(!all.contains('c') && all.ends_with('…'), "{all}");
}

/// WPT `line-clamp-036`: content without lines after the clamp point (an
/// empty block with a height, a `flow-root`) still makes the box clamp.
#[test]
fn lineless_content_after_the_last_line_still_clamps() {
    let doc = crate::parse_html("<!doctype html><html><body style='margin:0'>\
        <div id=c style='line-clamp:2;font:16px/20px monospace'><div>A<br>B</div>\
        <div style='height:20px;background:red'></div><div style='display:flow-root'>FAIL</div></div></body></html>");
    let mut frame = crate::frame::EngineFrame::new(doc, 800.0, 600.0);
    frame.update_frame();
    let c = frame.doc.find_webcore(frame.doc.get_element_by_id("c").unwrap()).unwrap();
    assert_eq!(c.layout.border_rect.h, 40.0);
    let list = build_display_list(&frame.doc.root, 800.0, 600.0);
    assert!(!list.commands.iter().any(|cmd| matches!(cmd,
        PaintCmd::Text { text, .. } if text.contains("FAIL"))));
    assert!(!list.commands.iter().any(|cmd| matches!(cmd,
        PaintCmd::FillRect { color, .. } if color.r == 255 && color.g == 0 && color.b == 0)));
}

/// WPT `line-clamp-032`, `line-clamp-with-floats-003`: atomic inlines and
/// floats after a box's own clamped lines are hidden; those on kept lines,
/// and absolutely positioned children, are not.
#[test]
fn atomic_inlines_and_floats_after_own_clamped_lines_are_hidden() {
    let all = painted(&texts("<div class=c>A<br><span style='display:inline-block'>KEEP</span><br>\
        <span style='display:inline-block'>GONE</span><div style='float:left'>FLOAT</div> C\
        <div style='position:absolute;top:200px'>ABS</div></div>"));
    assert!(all.contains("KEEP") && all.contains("ABS"), "{all}");
    assert!(!all.contains("GONE") && !all.contains("FLOAT"), "{all}");
    // The clamped line ends in an atomic inline: the ellipsis still follows it.
    assert!(all.contains('…'), "{all}");
}

/// The ellipsis follows a clamped line's content when no text run can take
/// it: a line of only an atomic inline, or a right-to-left last run.
#[test]
fn block_ellipsis_follows_atomic_and_right_to_left_line_ends() {
    let atomic = texts("<div class=c>A<br><span style='display:inline-block;width:50px;height:10px'></span><br>C</div>");
    let x = atomic.iter().find_map(|(text, x, _)| (text == "…").then_some(*x)).expect("ellipsis after the atom");
    assert!((x - 50.0).abs() < 1.0, "{x}");
    let rtl = painted(&texts("<div class=c>A<br>ab \u{5d0}\u{5d1}<br>C</div>"));
    assert!(rtl.ends_with('…') && !rtl.contains('C'), "{rtl}");
}


/// WPT `line-clamp-balance-003`: with a height-based clamp, balancing applies
/// to the lines that fit, not to all lines before clamping. Balanced over
/// three lines, the large `4` would start line 2 and push it past `3lh`;
/// balanced over the two lines that fit, both lines end by `8`.
#[test]
fn balance_happens_after_a_height_clamp() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>.clamp{line-clamp:auto;font-family:monospace;width:9.1ch;\
        line-height:1;max-height:3lh;text-wrap:balance}span{font-size:2em}</style>\
        <div class=clamp id=c>1 2 <span>3</span> <span>4</span> 5 6 7 8 <span>9</span></div>", 800.0);
    let node = crate::dom::query_selector(&doc.root, "#c").unwrap();
    let flat = crate::layout::inline_layout::collect_flat_text(node);
    let lines: Vec<_> = node.layout.line_cache.iter()
        .map(|line| flat[line.text_start..line.text_start + line.text_length].to_string()).collect();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[1].contains('8') && !lines[1].contains('9'), "{lines:?}");
}

fn clamp_frame(body: &str) -> FontFrame {
    font_frame(&format!("<!doctype html><html><body style='margin:0;font:16px/20px monospace'>{body}</body></html>"))
}

fn box_of<'a>(frame: &'a FontFrame, id: &str) -> &'a crate::types::WebCore {
    frame.doc.find_webcore(frame.doc.get_element_by_id(id).unwrap()).unwrap()
}

/// css-overflow-4 §5.4.1, WPT `line-clamp-bfc`, `line-clamp-with-floats-005`,
/// `-011`: a line-clamp container is an independent formatting context; its
/// floats neither extend its automatic height nor paint below its content
/// box, and they lose that clip when the clamp goes away.
#[test]
fn line_clamp_container_is_a_bfc_whose_floats_are_clipped() {
    let mut frame = clamp_frame("<div style='float:left;width:50px;height:50px'></div>\
        <div id=bfc style='line-clamp:1;width:200px'>A<br>B</div>\
        <div id=c style='line-clamp:4;width:200px'>L1<br>L2<div id=f style='float:left;width:10px;height:100px'></div></div>");
    let bfc = box_of(&frame, "bfc");
    assert_eq!(bfc.layout.border_rect.x, 50.0, "the container avoids the float");
    let c = box_of(&frame, "c");
    assert_eq!(c.layout.border_rect.h, 40.0, "the float does not extend the height");
    let f = box_of(&frame, "f");
    let clip = f.layout.clamp_float_clip().expect("float is clipped");
    assert!((f.layout.margin_rect.y + clip - (c.layout.content_rect.y + 40.0)).abs() < 0.01);
    let id = frame.doc.get_element_by_id("c").unwrap();
    frame.doc.set_attribute(id, "style", "width:200px");
    frame.update_frame();
    assert_eq!(box_of(&frame, "f").layout.clamp_float_clip(), None);
}

/// css-overflow-4 §5.4, WPT `line-clamp-with-floats-010`: hidden floats and
/// the clipped part of a kept float add no scrollable overflow.
#[test]
fn clamped_floats_add_no_scrollable_overflow() {
    let frame = clamp_frame("<div id=s style='overflow:hidden;height:80px'><div style='line-clamp:4;white-space:pre'>L1
L2
L3
L4<div style='float:left;width:50px;height:50px'></div>
L5
L6<div style='float:left;width:50px;height:50px'></div></div></div>");
    assert_eq!(box_of(&frame, "s").layout.scroll_height, 80.0);
}

/// css-overflow-4 §5.4.1 auto clamp point, WPT `line-clamp-auto-034`, `-036`,
/// `-040`, `-044`: a height clamp picks the last clamp point, between lines
/// or between sibling blocks, at which the container still fits; boxes with
/// a fixed height count whole, `max-height` boxes count capped, and the line
/// right before the point takes the ellipsis unless an independent formatting
/// context ends there.
#[test]
fn height_clamp_takes_the_last_fitting_clamp_point_between_blocks() {
    // Between two flow-roots: no ellipsis, the second is hidden.
    let frame = clamp_frame("<div id=c style='line-clamp:auto;max-height:100px'><div id=a>1<br>2</div>\
        <div id=r1 style='display:flow-root'>3<br>4</div><div id=r2 style='display:flow-root'>5<br>6</div>7</div>");
    let c = box_of(&frame, "c");
    assert_eq!(c.layout.border_rect.h, 80.0);
    assert!(!box_of(&frame, "r1").layout.clamp_hidden && box_of(&frame, "r2").layout.clamp_hidden);
    assert!(!box_of(&frame, "a").layout.line_cache.iter().any(|line| line.has_clamped_continuation));
    // A zero-height box holding lines: the point after it fits, so its last
    // line takes the ellipsis.
    let frame = clamp_frame("<div id=c style='line-clamp:auto;max-height:40px'><div>1<br>2</div>\
        <div id=z style='height:0'>3<br>4</div><div id=after>5</div></div>");
    assert_eq!(box_of(&frame, "c").layout.border_rect.h, 40.0);
    assert!(box_of(&frame, "z").layout.line_cache[1].has_clamped_continuation);
    assert!(box_of(&frame, "after").layout.clamp_hidden);
    // A max-height box caps what the lines inside it add.
    let frame = clamp_frame("<div id=c style='line-clamp:auto;max-height:80px'>\
        <div style='max-height:70px'><p style=margin:0>1</p><p style=margin:0>2</p>\
        <div style='min-height:60px'>3</div><p id=four style=margin:0>4</p></div><p id=five style=margin:0>5</p></div>");
    assert_eq!(box_of(&frame, "c").layout.border_rect.h, 70.0);
    assert!(box_of(&frame, "four").layout.line_cache[0].has_clamped_continuation);
    assert!(box_of(&frame, "five").layout.clamp_hidden);
    // A limit below the first line keeps nothing (WPT `line-clamp-auto-011`).
    let frame = clamp_frame("<div id=c style='line-clamp:auto;max-height:5px'><div id=a>1</div><div>2</div></div>");
    assert_eq!(box_of(&frame, "c").layout.border_rect.h, 0.0);
    assert!(box_of(&frame, "a").layout.clamp_hidden);
}

/// WPT `block-ellipsis-024`, `-037`, `-027`: an empty string displaces
/// nothing; `auto` fills the line-count slot of `line-clamp`; a run displaced
/// whole leaves no white space before the ellipsis.
#[test]
fn block_ellipsis_strings_and_auto_slots() {
    let all = painted(&texts("<div class=c style='width:80px;line-clamp:2 \"\"'>aa<br>bbbbbbbbbbbbbb<br>c</div>"));
    assert!(all.contains("bbbbbbbbbbbbbb") && !all.contains('c'), "{all}");
    let all = painted(&texts("<div class=c style='line-clamp:auto no-ellipsis;max-height:40px'>a<br>b<br>c</div>"));
    assert!(all.contains('b') && !all.contains('c') && !all.contains('…'), "{all}");
    let ellipsis_x = |texts: &[(String, f32, f32)]| texts.iter().find_map(|(text, x, _)| (text == "…").then_some(*x))
        .expect("ellipsis");
    let shown = texts("<div class=c style='width:13.5ch'>aa<br>bb <span style='white-space:nowrap'>cccccccccc</span><br>d</div>");
    let plain = texts("<div class=c style='width:13.5ch'>aa<br>bb<br>d</div>");
    assert!((ellipsis_x(&shown) - ellipsis_x(&plain)).abs() < 0.5, "{} {}", ellipsis_x(&shown), painted(&shown));
}

/// WPT `webkit-line-clamp-051`, `-052`: the line is aligned with its block
/// ellipsis in place, so a right-aligned ellipsis ends at the right edge.
#[test]
fn aligned_clamped_line_includes_the_ellipsis() {
    let x_of = |texts: &[(String, f32, f32)], what: &str| texts.iter().find(|(text, ..)| text.starts_with(what))
        .map(|(_, x, _)| *x).expect(what);
    // How far the clamped `bb` moves left of where the unclamped one sits.
    let shift = |align: &str| {
        let clamped = texts(&format!("<div class=c style='width:200px;text-align:{align}'>aa<br>bb<br>cc</div>"));
        let free = texts(&format!("<div class=c style='width:200px;text-align:{align};line-clamp:none'>aa<br>bb<br>cc</div>"));
        x_of(&free, "bb") - x_of(&clamped, "bb")
    };
    let (right, center) = (shift("right"), shift("center"));
    // The ellipsis width: all of it at the right, half of it centred.
    assert!(right > 3.0 && (2.0 * center - right).abs() < 1.0, "right {right} center {center}");
}

/// WPT `line-clamp-balance-002`, `-006`: a balanced block inside a line-clamp
/// container balances only the lines the container keeps.
#[test]
fn nested_balance_happens_after_the_ancestor_clamp() {
    for clamp in ["line-clamp:3", "line-clamp:auto;line-height:1;max-height:3lh"] {
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html(&format!("<!doctype html><style>.clamp{{{clamp};font-family:monospace;\
            width:8.1ch;line-height:1}}.b{{text-wrap:balance}}</style>\
            <div class=clamp>0<div class=b id=b>1 2 3 4 5 6 7 8 9</div>10</div>"), 800.0);
        let node = crate::dom::query_selector(&doc.root, "#b").unwrap();
        let flat = crate::layout::inline_layout::collect_flat_text(node);
        let lines: Vec<_> = node.layout.line_cache.iter()
            .map(|line| flat[line.text_start..line.text_start + line.text_length].to_string()).collect();
        assert!(lines.len() >= 2 && lines[1].contains('8') && !lines[1].contains('9'), "{clamp}: {lines:?}");
    }
}

/// WPT `line-clamp-041`, `-042`, `-011`: `line-clamp: 4 auto` clamps at the
/// height limit when that comes before the fourth line; a bare count does
/// not look at the height, and a larger height leaves the count in charge.
#[test]
fn count_with_auto_also_clamps_at_the_height_limit() {
    let all = painted(&texts("<div class=c style='line-clamp:4 auto;max-height:40px'>a<br>b<br>c<br>d<br>e</div>"));
    assert!(all.contains("b|…") && !all.contains('c'), "{all}");
    let all = painted(&texts("<div class=c style='line-clamp:4;max-height:40px'>a<br>b<br>c<br>d<br>e</div>"));
    assert!(all.contains("d|…") && !all.contains('e'), "{all}");
    let all = painted(&texts("<div class=c style='line-clamp:2 auto;max-height:200px'>a<br>b<br>c</div>"));
    assert!(all.contains("b|…") && !all.contains('c'), "{all}");
}

/// WPT `webkit-line-clamp-053`: a justified clamped line justifies with the
/// ellipsis in place, so the ellipsis ends at the right edge.
#[test]
fn justified_clamped_line_ends_with_the_ellipsis_at_the_edge() {
    let ellipsis_x = |align: &str| texts(&format!(
        "<div class=c style='width:8ch;text-align:{align}'>XXX XXX XX XX XXXXX</div>"))
        .iter().find_map(|(text, x, _)| (text == "…").then_some(*x)).expect("ellipsis");
    let (left, justified) = (ellipsis_x("left"), ellipsis_x("justify"));
    assert!(justified > left + 5.0, "left {left} justified {justified}");
}

/// HTML §15.3.13, WPT `webkit-line-clamp-027`: a fieldset is an independent
/// formatting context, so its lines do not count toward the clamp.
#[test]
fn fieldset_lines_do_not_count_toward_the_clamp() {
    let all = painted(&texts("<div class=c style='line-clamp:3'><div>L1<br>L2<fieldset>L3<br>L4</fieldset>L7<br>L8</div></div>"));
    assert!(all.contains("L7|…") && !all.contains("L8"), "{all}");
}

/// WPT `block-ellipsis-028`, `-030`: a cut at a soft hyphen shows the hyphen;
/// an ogham space before the cut is dropped like a space.
#[test]
fn block_ellipsis_cuts_at_soft_hyphens_and_ogham_spaces() {
    let all = painted(&texts("<div class=c style='width:10.5ch'>aa<br>bbbbb&shy;ccccc dd</div>"));
    assert!(all.contains("bbbbb") && all.contains('-') && all.contains('…') && !all.contains("ccccc"), "{all}");
    let all = painted(&texts("<div class=c style='line-clamp:1;width:5.5ch'>123\u{1680}5 789</div>"));
    assert!(all.contains("123|…") && !all.contains('5') && !all.contains('\u{1680}'), "{all}");
}

/// WPT `block-ellipsis-015`: a `nowrap` clamped line split by `<wbr>` has no
/// opportunity for the ellipsis, so all of its content is displaced.
#[test]
fn nowrap_clamped_line_is_displaced_across_runs() {
    let all = painted(&texts("<div class=c style='width:8ch;white-space:pre'>aa\nbbbb<wbr>bbbbbbbb\ncc</div>"));
    assert!(all.contains("aa") && all.contains('…') && !all.contains('b'), "{all}");
}

/// WPT `webkit-line-clamp-035`: under `-webkit-line-clamp`, a clamped run
/// without a soft wrap opportunity keeps the graphemes that fit.
#[test]
fn legacy_clamp_truncates_a_long_word_by_grapheme() {
    let all = painted(&texts("<div style='display:-webkit-box;-webkit-box-orient:vertical;-webkit-line-clamp:2;\
        width:4ch;font:16px/20px monospace'>A<br>CCCCCCCCC<br>D</div>"));
    assert!(all.contains("C|…") && !all.contains("CCCC") && !all.contains('D'), "{all}");
}

/// WPT `line-clamp-auto-032`: a self-collapsing box after the last kept
/// line shares its collapsed margin, so the clamp point follows it and the
/// line before it takes no ellipsis.
#[test]
fn self_collapsing_box_at_the_height_clamp_point() {
    let all = painted(&texts("<div class=c style='line-clamp:auto;max-height:50px'><div style='margin:5px'>a<br>b</div>\
        <div style='margin:5px'></div><div style='margin:5px'>c<br>d</div></div>"));
    assert!(all.contains('b') && !all.contains('c') && !all.contains('…'), "{all}");
}

/// WPT `line-clamp-auto-041`: content the ellipsis displaces leaves the
/// clamped line, so a tall run there no longer makes it tall, and the clamp
/// point stays after that line.
#[test]
fn displaced_content_leaves_the_clamped_line() {
    let frame = clamp_frame("<div id=c style='font:16px/1 monospace;line-clamp:auto;max-height:5lh;width:25.2ch'>\
        PASS PASS PASS PASS<br>PASS <span style='font-size:4em'>FAIL!</span><br>\
        FAIL FAIL FAIL FAIL FAIL FAIL FAIL FAIL FAIL FAIL FAIL FAIL FAIL FAIL FAIL FAIL</div>");
    let c = box_of(&frame, "c");
    let flat = crate::layout::inline_layout::collect_flat_text(c);
    let lines: Vec<_> = c.layout.line_cache.iter().map(|line| (line.y, line.height,
        flat[line.text_start..line.text_start + line.text_length].to_string())).collect();
    assert_eq!(c.layout.line_cache.len(), 2, "{lines:?} h={}", c.layout.content_rect.h);
    assert!(c.layout.line_cache[1].height < 20.0, "{:?}", c.layout.line_cache[1].height);
    assert!(c.layout.border_rect.h < 40.0, "{}", c.layout.border_rect.h);
}

/// css-overflow-4 §5.4.1: boxes after the clamp point are invisible, so hit
/// testing does not find them.
#[test]
fn boxes_after_the_clamp_point_are_not_hit() {
    let frame = clamp_frame("<div id=c style='line-clamp:1'><div id=a>a</div><div id=b>b</div></div>");
    let b = frame.doc.get_element_by_id("b").unwrap();
    assert!(box_of(&frame, "b").layout.clamp_hidden);
    assert_ne!(frame.doc.element_from_point(3.0, 30.0), Some(b));
    assert_eq!(frame.doc.element_from_point(3.0, 10.0), frame.doc.get_element_by_id("a"));
}

/// WPT `line-clamp-030`, `-031`: a count clamp counts the lines of blocks
/// inside an inline (CSS 2.1 §9.2.1.1 split inline flow) in flow order: the
/// container's own lines and the split blocks' lines. Content after the
/// point, a later split block included, is hidden and the box ends there.
#[test]
fn line_clamp_counts_lines_through_blocks_in_inlines() {
    let all = painted(&texts("<div class=c style='line-clamp:4'><span>Line 1<div>Line 2<br>Line 3</div>\
        <div>Line 4<br>Line 5</div>Line 6</span></div>"));
    assert!(all.contains("Line 4|…") && !all.contains("Line 5") && !all.contains("Line 6"), "{all}");
    let frame = clamp_frame("<div id=c style='line-clamp:4;font:16px/32px serif'><span>Line 1<br>Line 2<br>\
        Line 3<br>Line 4<br>Line 5<div id=r style='height:48px'></div></span></div>");
    assert!(box_of(&frame, "r").layout.clamp_hidden);
    assert_eq!(box_of(&frame, "c").layout.border_rect.h, 128.0);
    assert!(box_of(&frame, "c").layout.line_cache[3].has_clamped_continuation);
    // The point inside a split block: the container's later lines go.
    let frame = clamp_frame("<div id=c style='line-clamp:2'><span>Line 1<div id=b>Line 2<br>Line 3</div>Line 4</span></div>");
    assert!(box_of(&frame, "b").layout.line_cache[0].has_clamped_continuation);
    assert_eq!(box_of(&frame, "c").layout.line_cache.len(), 1);
    assert_eq!(box_of(&frame, "c").layout.border_rect.h, 40.0);
}

/// WPT `block-ellipsis-035`: under `hanging-punctuation: last`, a block
/// ellipsis that is a closing punctuation hangs past the line's end edge, so
/// the content before it keeps its place.
#[test]
fn hanging_block_ellipsis_needs_no_room() {
    let all = painted(&texts("<div class=c style='line-clamp:1 \")\";hanging-punctuation:last;width:5ch'>12345 FAIL</div>"));
    assert!(all.contains("12345|)"), "{all}");
    let all = painted(&texts("<div class=c style='line-clamp:1 \")\";width:5ch'>12345 FAIL</div>"));
    assert!(!all.contains("12345") && all.contains(')'), "{all}");
    // A line of two words is not broken again to make room either.
    let all = painted(&texts("<div class=c style='line-clamp:1 \")\";hanging-punctuation:last;width:11ch'>12345 67890 FAIL</div>"));
    assert!(all.contains("12345 67890|)"), "{all}");
}

/// WPT `block-ellipsis-007`, `-008`, `-019`, `-020`: the block ellipsis takes
/// the clamping block's own style; `::first-line` (the block's own or an
/// ancestor's) and `::first-letter` do not reach it.
#[test]
fn block_ellipsis_ignores_first_line_and_first_letter_styles() {
    let marker = |body: &str| {
        let frame = font_frame(&format!("<!doctype html><html><body style='margin:0'>{body}</body></html>"));
        frame.display_list().commands.iter().find_map(|cmd| match cmd {
            PaintCmd::Text { text, color, font_size, font_weight, .. } if text == "…" =>
                Some(((color.r, color.g, color.b), *font_size, *font_weight)),
            _ => None,
        }).expect("an ellipsis is painted")
    };
    let teal = (0, 128, 128);
    assert_eq!(marker("<style>.c::first-line{color:purple;font-weight:bold;font-size:1.5em}</style>\
        <div class=c style='line-clamp:1;color:teal;font:16px/20px monospace'>Line 1<br>Line 2</div>"), (teal, 16.0, 400));
    assert_eq!(marker("<style>.p::first-line{color:purple;font-weight:bold;font-size:1.5em}</style>\
        <div class=p><div class=c style='line-clamp:1;color:teal;font:16px/20px monospace'>Line 1<br>Line 2</div></div>"),
        (teal, 16.0, 400));
    assert_eq!(marker("<style>.c::first-letter{color:red}</style>\
        <div class=c style='line-clamp:1;color:teal;font:16px/20px monospace;width:4ch'><span style='color:red'>\
        0000000000<br>0000000000</span></div>").0, teal);
}

/// WPT `block-ellipsis-016`: `overflow-wrap: anywhere` offers no place for
/// the block ellipsis inside a word; a word that leaves it no room is
/// displaced whole rather than cut.
#[test]
fn block_ellipsis_does_not_cut_a_word_under_overflow_wrap_anywhere() {
    let all = painted(&texts("<div class=c style='line-clamp:3;width:20.1ch;overflow-wrap:anywhere'>\
        This time, Mark walked in uncharacteristically quietly.</div>"));
    assert!(all.contains("walked in") && all.ends_with('…') && !all.contains("uncharacteristicall"), "{all}");
}

/// Probe (ignored): the lines a height clamp keeps for a few style spellings
/// of the same box, for attributing a clamp-point difference between them.
#[test]
#[ignore]
fn probe_height_clamp_variants() {
    for css in ["font-family:monospace;line-height:1;max-height:80px", "font-family:monospace;font-size:16px;line-height:1;max-height:80px",
        "font:16px/1 monospace;max-height:5lh", "font:16px/1 monospace;max-height:80px"] {
        let frame = clamp_frame(&format!("<div id=c style='{css};line-clamp:auto;width:25.2ch'>PASS PASS PASS PASS<br>\
            PASS <span style='font-size:4em'>FAIL!</span><br>FAIL FAIL FAIL FAIL FAIL FAIL FAIL FAIL FAIL FAIL</div>"));
        let c = box_of(&frame, "c");
        let flat = crate::layout::inline_layout::collect_flat_text(c);
        let lines: Vec<_> = c.layout.line_cache.iter().map(|line| (line.y, line.height,
            flat[line.text_start..line.text_start + line.text_length].to_string())).collect();
        println!("{css}: font_size={:?} line_height={:?} max_height={:?} h={} lines={lines:?}",
            c.style.font.font_size, c.style.font.line_height, c.style.box_.max_height, c.layout.content_rect.h);
        // The renderer's own path, for comparison.
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html(&format!("<!doctype html><body style='margin:0;font:16px/20px monospace'>\
            <div id=c style='{css};line-clamp:auto;width:25.2ch'>PASS PASS PASS PASS<br>\
            PASS <span style='font-size:4em'>FAIL!</span><br>FAIL FAIL FAIL FAIL FAIL FAIL FAIL FAIL FAIL FAIL</div>"), 800.0);
        let c = doc.find_webcore(doc.get_element_by_id("c").unwrap()).unwrap();
        let lines: Vec<_> = c.layout.line_cache.iter().map(|line| (line.y, line.height)).collect();
        println!("  renderer: h={} lines={lines:?}", c.layout.content_rect.h);
    }
    let frame = clamp_frame("<div id=c style='line-clamp:3;width:4ch'><div style='float:left;width:3ch'>ABC ABC ABC</div>\
        1 2 <span>3</span> <span>4</span> 5</div>");
    let c = box_of(&frame, "c");
    let flat = crate::layout::inline_layout::collect_flat_text(c);
    let lines: Vec<_> = c.layout.line_cache.iter().map(|line| (line.x, line.y, line.height, line.has_clamped_continuation,
        flat[line.text_start..line.text_start + line.text_length].to_string())).collect();
    println!("float case: h={} lines={lines:?}", c.layout.content_rect.h);
}

/// WPT `block-ellipsis-040`: a clamped line beside a float that cannot make
/// room for the ellipsis stays where it is, its one word displaced, rather
/// than moving below the float to fit the ellipsis.
#[test]
fn clamped_line_beside_a_float_keeps_its_place() {
    let frame = clamp_frame("<div id=c style='line-clamp:3;width:4ch'><div style='float:left;width:3ch'>ABC ABC ABC</div>\
        1 2 <span>3</span> <span>4</span> 5</div>");
    let c = box_of(&frame, "c");
    assert_eq!(c.layout.line_cache.len(), 3);
    assert_eq!(c.layout.line_cache[2].y, 40.0);
    assert!(c.layout.line_cache[2].has_clamped_continuation);
    let all = painted(&texts("<div class=c style='line-clamp:3;width:4ch'><div style='float:left;width:3ch'>ABC ABC ABC</div>\
        1 2 <span>3</span> <span>4</span> 5</div>"));
    assert!(all.contains('1') && all.contains('2') && all.ends_with('…') && !all.contains('3') && !all.contains('4'), "{all}");
}

/// WPT `block-ellipsis-bidi-002`: under `unicode-bidi: plaintext` a `<br>`
/// starts a new paragraph, whose first strong character sets its direction;
/// the block ellipsis of a right-to-left clamped line sits at its left end.
#[test]
fn block_ellipsis_follows_the_direction_of_a_plaintext_paragraph_after_a_br() {
    let all = texts("<div class=c style='unicode-bidi:plaintext;width:14ch'>Story time:<br>\
        \"روزی روزگاری <span>بد بد بد بد بد بد</span></div>");
    let ellipsis_x = all.iter().find(|(text, ..)| text == "…").map(|(_, x, _)| *x).expect("ellipsis");
    let text_x = all.iter().filter(|(text, ..)| text.contains("روزی")).map(|(_, x, _)| *x).fold(f32::MAX, f32::min);
    assert!(ellipsis_x < text_x, "ellipsis at {ellipsis_x}, text from {text_x}: {all:?}");
}

/// WPT `line-clamp-with-abspos-017`: an absolutely positioned box whose
/// containing block is an inline box that the ellipsis displaced entirely to
/// a dropped line is hidden with it.
#[test]
fn abspos_in_an_inline_displaced_past_the_clamp_point_is_hidden() {
    let frame = clamp_frame("<div style='line-clamp:3'><div id=c style='width:13.1ch'>Line 1<br>Line 2<br>Line 3 \
        <span id=s style='position:relative'>hidden<br>fdgdgjldsfg<br><div id=a style='position:absolute;top:0;left:0;\
        width:20px;height:20px'></div></span></div></div>");
    let s = box_of(&frame, "s");
    assert!(s.layout.box_fragments.iter().all(|rect| rect.y >= 60.0 - 0.5), "{:?}", s.layout.box_fragments);
    assert!(box_of(&frame, "a").layout.clamp_hidden);
}

/// WPT `block-ellipsis-019`, `-021`: the soft wrap opportunity the ellipsis
/// fits at is found over the whole line, so a word whose `::first-letter`
/// run has no opportunity after it is displaced with its letter, and the
/// ellipsis starts the line.
#[test]
fn a_word_split_by_first_letter_is_displaced_whole() {
    let all = texts("<style>.l::first-letter{color:red}</style>\
        <div class='c l' style='line-clamp:1;width:4ch'>0000000000<br>0000000000</div>");
    let ellipsis_x = all.iter().find(|(text, ..)| text == "…").map(|(_, x, _)| *x).expect("ellipsis");
    assert!(all.iter().all(|(text, ..)| !text.contains('0')), "{}", painted(&all));
    assert!(ellipsis_x.abs() < 0.5, "ellipsis at {ellipsis_x}");
    // A word that fits beside the ellipsis keeps its letter.
    let all = texts("<style>.l::first-letter{color:red}</style>\
        <div class='c l' style='line-clamp:1;width:6ch'>0000 0000<br>0000</div>");
    assert!(painted(&all).contains('0') && painted(&all).ends_with('…'), "{}", painted(&all));
}

/// WPT `block-ellipsis-007`…`-009`: on a line whose strut `::first-line`
/// restyled, the ellipsis sits on the baseline by the block's own font and
/// `line-height`, where a run of the block's style would.
#[test]
fn block_ellipsis_after_a_first_line_sits_where_a_block_styled_run_would() {
    let marker = |body: &str| {
        let frame = font_frame(&format!("<!doctype html><html><body style='margin:0'>{body}</body></html>"));
        frame.display_list().commands.iter().find_map(|cmd| match cmd {
            PaintCmd::Text { text, y, line_height, font_size, .. } if text == "…" =>
                Some((*y, *line_height, *font_size)),
            _ => None,
        }).expect("an ellipsis is painted")
    };
    let clamped = marker("<style>.c::first-line{font-size:1.5em;font-weight:bold}</style>\
        <div class=c style='line-clamp:1'>Line 1<br>Line 2</div>");
    let reference = marker("<div><span style='font-size:1.5em;font-weight:bold'>Line 1</span>…</div>");
    assert!((clamped.0 - reference.0).abs() < 0.5 && (clamped.1 - reference.1).abs() < 0.5
        && clamped.2 == reference.2, "clamped {clamped:?} vs reference {reference:?}");
}

/// WPT `line-clamp-021`: lines of a block descendant after the clamp point,
/// and boxes after it, are invisible and add no scrollable overflow to a
/// scroll container around the clamp container.
#[test]
fn descendant_lines_after_the_clamp_point_add_no_scrollable_overflow() {
    let scroll_height = |clamp: &str| {
        let frame = clamp_frame(&format!("<div id=s style='overflow:scroll;height:60px'><div style='line-clamp:{clamp};padding:4px'>\
            <div style='white-space:pre'>L1\nL2\nL3\nL4\nL5\nL6</div><div>After</div>\
            <table><tr><td>A</td></tr><tr><td>B</td></tr></table></div></div>"));
        box_of(&frame, "s").layout.scroll_height
    };
    assert!(scroll_height("none") > 60.0, "{}", scroll_height("none"));
    // Two clamped lines plus the padding: nothing after the clamp point counts.
    assert!(scroll_height("2") <= 60.0, "{}", scroll_height("2"));
}

/// WPT `block-ellipsis-032`: `pre-wrap` white space hanging at the end of
/// the clamped line goes with the content after the clamp point: the
/// ellipsis follows the last content, and the hanging run paints no
/// fragment (its background) and takes no alignment room.
#[test]
fn hanging_white_space_at_the_clamped_line_end_is_dropped() {
    for align in ["left", "right"] {
        let frame = clamp_frame(&format!("<div id=c style='line-clamp:1;width:29ch;text-align:{align}'>\
            This text is <span id=g>{align}-aligned</span><span id=h style='white-space:pre-wrap;background:red'>        \
            </span>Clamped</div>"));
        let texts: Vec<(String, f32)> = frame.display_list().commands.iter().filter_map(|cmd| match cmd {
            PaintCmd::Text { text, x, .. } => Some((text.clone(), *x)),
            _ => None,
        }).collect();
        let all = texts.iter().map(|(text, _)| text.as_str()).collect::<Vec<_>>().join("|");
        assert!(all.ends_with("-aligned|…") && !all.contains("Clamped"), "{align}: {all}");
        let ellipsis_x = texts.iter().find(|(text, _)| text == "…").map(|(_, x)| *x).unwrap();
        let g = box_of(&frame, "g").layout.content_rect;
        assert!((ellipsis_x - g.right()).abs() < 0.5, "{align}: ellipsis at {ellipsis_x}, text ends {}", g.right());
        let c = box_of(&frame, "c").layout.content_rect;
        if align == "right" {
            let ch = g.w / "right-aligned".len() as f32;
            assert!((ellipsis_x + ch - c.right()).abs() < 1.0, "ellipsis ends at {}, box at {}", ellipsis_x + ch, c.right());
        }
        let h = box_of(&frame, "h").layout.box_fragments.clone();
        assert!(h.iter().all(|rect| rect.w < 0.5 || rect.y >= c.y + 20.0 - 0.5), "{align}: hanging fragments {h:?}");
    }
}

/// WPT `line-clamp-027`, `line-clamp-auto-with-ruby-003`, `-004`: a clamp
/// container is sized as if its hidden lines did not exist, so a hidden
/// line's under annotation adds nothing while the clamp line's own
/// annotation still reaches below it; a line whose under annotation
/// overflows the height limit does not fit, and the clamp point moves
/// before it (Chrome 155).
#[test]
fn ruby_annotations_of_hidden_lines_do_not_size_the_clamp_container() {
    let layout = |clamp: &str, body: &str| {
        let frame = font_frame(&format!("<!doctype html><html><body style='margin:0'><style>\
            .c{{{clamp};font:16px/32px sans-serif;white-space:pre;width:300px}}\
            ruby{{ruby-position:under}}rt{{font:32px/32px sans-serif}}</style>\
            <div class=c id=c>{body}</div></body></html>"));
        let c = box_of(&frame, "c");
        (c.layout.border_rect.h, c.layout.line_cache.len())
    };
    let plain = layout("line-clamp:none", "Line 1\nLine 2\nLine 3");
    assert_eq!(plain, (96.0, 3));
    // A hidden line's large annotation does not size the box.
    let hidden = layout("line-clamp:3", "Line 1\nLine 2\nLine 3\nLine 4\n<ruby>Line 5<rt style='font-size:48px'>X</rt></ruby>");
    assert_eq!(hidden, (96.0, 3), "{hidden:?}");
    // The clamp line's own annotation still extends the box.
    let annotated = layout("line-clamp:none", "Line 1\nLine 2\n<ruby>Line 3<rt>X</rt></ruby>");
    assert!(annotated.0 > 96.0 + 8.0 && annotated.1 == 3, "{annotated:?}");
    let clamped = layout("line-clamp:3", "Line 1\nLine 2\n<ruby>Line 3<rt>X</rt></ruby>\nLine 4\nLine 5");
    assert_eq!(clamped, annotated, "{clamped:?} vs {annotated:?}");
    // Under a height limit, a line whose annotation overflows it does not fit.
    let limited = layout("line-clamp:auto;max-height:96px", "Line 1\nLine 2\n<ruby>Line 3<rt>X</rt></ruby>\nLine 4");
    assert_eq!(limited, (64.0, 2), "{limited:?}");
    // The end padding holds the annotation, so the line fits (WPT `-005`).
    let padded = layout("line-clamp:auto;max-height:96px;padding-bottom:40px", "Line 1\nLine 2\n<ruby>Line 3<rt>X</rt></ruby>\nLine 4");
    assert_eq!(padded, (136.0, 3), "{padded:?}");
}

/// A frame laid out with Ahem, as the WPT probe does: every glyph is a
/// 1em square, so the room beside floats is exact.
fn ahem_frame(html: &str) -> FontFrame {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    let _ = fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf"));
    let mut renderer = Box::new(crate::Renderer::from_font_system(fonts));
    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(html), 800.0, 600.0);
    frame.engine.font_system = Some(&mut renderer.font_system as *mut _);
    frame.update_frame();
    FontFrame { frame, _renderer: renderer }
}

/// css-overflow-4 §5.3, WPT `line-clamp-with-floats-012`: the clamped line
/// re-breaks with the block ellipsis in place, so a word that cannot share
/// the line with it goes after the clamp point and the line holds the
/// ellipsis alone, at the first place from the line's start where the
/// ellipsis fits beside the floats. Here `OOO` fit only below the two 2ch
/// floats, and the ellipsis followed it there (the box grew to 140px);
/// Chrome 157 keeps the ellipsis in the 1ch gap beside the floats and the
/// box 100px tall, the floats clipped at its block end.
#[test]
fn a_word_displaced_whole_beside_floats_leaves_the_ellipsis_in_their_gap() {
    let frame = ahem_frame("<!doctype html><html><body style='margin:0'><div id=c style='font:20px/20px Ahem;\
        margin-left:20px;padding-top:20px;width:60px;line-clamp:4'>AAA \
        <aside style='float:left;width:40px;margin-left:-20px;margin-top:-40px'>BB CC DD</aside>X\
        <aside style='float:right;width:40px;margin-right:-20px;margin-top:-40px'>EE FF GG</aside> \
        <aside style='float:left;width:40px;margin-left:-20px'>HH II JJ</aside>K\
        <aside style='float:right;width:40px;margin-right:-20px'>LL MM NN</aside> OOO P</div></body></html>");
    let c = box_of(&frame, "c");
    assert_eq!(c.layout.border_rect.h, 100.0, "the box ends after the fourth line");
    let lines = &c.layout.line_cache;
    assert_eq!(lines.len(), 4, "{lines:?}");
    let last = lines.last().unwrap();
    assert!(last.has_clamped_continuation);
    assert_eq!((last.y, last.height, last.width), (80.0, 20.0, 0.0), "{last:?}");
    let texts: Vec<(String, f32, f32)> = frame.display_list().commands.iter().filter_map(|cmd| match cmd {
        PaintCmd::Text { text, x, y, .. } => Some((text.clone(), *x, *y)),
        _ => None,
    }).collect();
    assert!(!texts.iter().any(|(text, ..)| text.contains("OOO") || text.trim() == "P"), "{texts:?}");
    let ellipsis = texts.iter().find(|(text, ..)| text == "…").expect("ellipsis");
    assert_eq!(ellipsis.1, 40.0, "in the gap beside the left float: {texts:?}");
    assert!(ellipsis.2 >= 80.0 && ellipsis.2 < 100.0, "on the fourth line: {texts:?}");
}

/// css-overflow-4 §5.3, WPT `block-ellipsis-repaint-003`: an atomic inline
/// wider than the clamped line cannot make room for the ellipsis, so it is
/// displaced whole: the line holds the ellipsis alone at its start, and the
/// atomic is content after the clamp point. The ellipsis used to follow the
/// atomic 500px in, outside the 400px box.
#[test]
fn an_atomic_wider_than_the_clamped_line_is_displaced_whole() {
    let frame = clamp_frame("<div id=c style='line-clamp:2;width:400px'>Line 1<br>\
        <span id=a style='display:inline-block;width:500px'></span> Line 2</div>");
    let c = box_of(&frame, "c");
    assert_eq!(c.layout.border_rect.h, 40.0);
    assert_eq!(c.layout.line_cache.len(), 2, "{:?}", c.layout.line_cache);
    let last = &c.layout.line_cache[1];
    assert!(last.has_clamped_continuation && last.width == 0.0, "{last:?}");
    assert!(box_of(&frame, "a").layout.clamp_hidden, "the atomic is content after the clamp point");
    let texts: Vec<(String, f32, f32)> = frame.display_list().commands.iter().filter_map(|cmd| match cmd {
        PaintCmd::Text { text, x, y, .. } => Some((text.clone(), *x, *y)),
        _ => None,
    }).collect();
    assert_eq!(painted(&texts), "Line 1|…", "{texts:?}");
    let ellipsis = texts.iter().find(|(text, ..)| text == "…").unwrap();
    assert_eq!(ellipsis.1, 0.0, "at the line start: {texts:?}");
    assert!(ellipsis.2 >= 20.0 && ellipsis.2 < 40.0, "on the second line: {texts:?}");
}

/// css-overflow-4 §5.4, css-align-3 §9.1, WPT css-grid
/// `grid-align-baseline-line-clamp-001`: a line-clamp container's last
/// baseline is its clamped line's, wherever that line is: in a wrapping
/// block, in a block split out of an inline, or among its own lines when a
/// hidden block follows. It used to be the last hidden line's, or the
/// container's own earlier line when the clamp point lay in a descendant.
#[test]
fn a_clamp_containers_last_baseline_is_its_clamped_lines() {
    let lines = |count: usize| "<span></span><br>".repeat(count);
    let case = |content: String| {
        let frame = clamp_frame(&format!("<div id=t style='display:grid;grid-auto-flow:column;width:100px;\
            line-height:0;padding:10px;align-items:last baseline'><div id=i style='font-size:30px'><span></span></div>\
            <div class=c style='display:-webkit-box;-webkit-box-orient:vertical;-webkit-line-clamp:3;border:solid 10px;\
            font-size:40px;overflow:hidden'>{content}</div></div>\
            <style>span{{display:inline-block;width:1em;height:1em}}</style>"));
        box_of(&frame, "i").layout.border_rect.y - box_of(&frame, "t").layout.border_rect.y
    };
    // Five lines in a wrapping block: the third line's baseline is 10 + 10 + 120.
    assert_eq!(case(format!("<div>{}</div>", lines(5))), 110.0, "wrapping block");
    // The clamped line is the second line of a block split out of an inline.
    assert_eq!(case(format!("<span></span><br><i><span></span><div>{}</div></i>", lines(3))), 110.0, "block in inline");
    // Own lines, then a hidden block.
    assert_eq!(case(format!("{}<div>{}</div>", lines(4), lines(2))), 110.0, "block after the clamped line");
    assert_eq!(case(lines(5)), 110.0, "own lines");
}

/// WPT css-text `text-wrap-balance-line-clamp-002`, `-003`, `-004`, `-007`
/// (css-overflow-4 §5.3, css-text-4 §6.2): the clamp applies first, then
/// the kept lines are balanced with the block ellipsis's room on the last
/// one. A last kept line whose content cannot share it with the ellipsis
/// keeps only the ellipsis, and balancing still fills every kept line; with
/// no content after the clamp point there is no ellipsis to make room for.
#[test]
fn balanced_clamped_lines_make_room_for_the_ellipsis() {
    let lines_of = |html: &str| {
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html(&format!("<!doctype html><style>body{{margin:0}}\
            .t{{font-family:monospace;text-wrap-style:balance;line-clamp:2}}\
            .big{{font-size:64px;line-height:16px;width:calc(15.1ch / 4)}}.big span{{font-size:16px}}\
            </style>{html}"), 800.0);
        let node = crate::dom::query_selector(&doc.root, "#b").unwrap();
        let flat = crate::layout::inline_layout::collect_flat_text(node);
        node.layout.line_cache.iter()
            .map(|line| flat[line.text_start..line.text_start + line.text_length].trim().to_string())
            .collect::<Vec<_>>()
    };
    // `-002`: the ellipsis is four span characters wide.
    let lines = lines_of("<div class='t big' id=b><span>1 2 3 4 5 6 7 8 9 0 1 2 3456789012345678901234</span></div>");
    assert_eq!(&lines[..2], ["1 2 3 4 5 6 7", "8 9 0 1 2"], "{lines:?}");
    // Nothing after the clamp point: no ellipsis, plain balancing.
    let lines = lines_of("<div class='t big' id=b><span>1 2 3 4 5 6 7 8 9 0 1 2</span></div>");
    assert_eq!(lines, ["1 2 3 4 5 6", "7 8 9 0 1 2"], "{lines:?}");
    // `-007`: the clamp point ends the first paragraph, not the container.
    let lines = lines_of("<div class='t big'><p id=b style='margin:0'><span>1 2 3 4 5 6 7 8 9 0 1 2</span></p><p>Hidden</p></div>");
    assert_eq!(lines, ["1 2 3 4 5 6 7", "8 9 0 1 2"], "{lines:?}");
    // `-003`: `unbreakable` cannot share the third line with the ellipsis.
    let lines = lines_of("<div class=t id=b style='line-clamp:3;width:9.1ch'>1 2 3 4 5 6 7 8 9 unbreakable stuff</div>");
    assert_eq!(&lines[..3], ["1 2 3", "4 5 6", "7 8 9"], "{lines:?}");
    // `-004`: no three-line balancing exists, so the lines stay unbalanced.
    let lines = lines_of("<div class=t id=b style='line-clamp:3;width:9.1ch'>12345678 123456 123456789012 123</div>");
    assert_eq!(&lines[..2], ["12345678", "123456"], "{lines:?}");
}
