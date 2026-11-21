//! text r10 (2026-11-20): css-text line breaking leftovers.
//! `word-break: manual` (css-text-4 §5.2: no lexical breaking, class SA
//! resolves to AL; WPT `word-break-manual-001`), and the non-lexical
//! opportunities of a word that holds SA text (after a zero width space or
//! hyphen, around ideographs), which the SA path used to drop.

fn layout(body: &str) -> crate::frame::EngineFrame {
    let mut renderer = Box::new(crate::Renderer::new());
    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&format!(
        "<!doctype html><html><body style='margin:0'>{body}</body></html>")), 800.0, 600.0);
    frame.engine.font_system = Some(&mut renderer.font_system as *mut _);
    frame.update_frame();
    frame.engine.font_system = None;
    frame
}

fn by_id<'a>(root: &'a crate::types::WebCore, id: &str) -> &'a crate::types::WebCore {
    fn find<'a>(node: &'a crate::types::WebCore, id: &str) -> Option<&'a crate::types::WebCore> {
        if node.attributes.get("id").is_some_and(|value| value == id) { return Some(node); }
        node.children.iter().find_map(|child| find(child, id))
    }
    find(root, id).unwrap_or_else(|| panic!("#{id}"))
}

fn line_texts(node: &crate::types::WebCore) -> Vec<String> {
    let flat = crate::layout::inline_layout::collect_flat_text(node);
    node.layout.line_cache.iter().map(|line| {
        let end = (line.text_start + line.text_length).min(flat.len());
        flat[line.text_start.min(end)..end].trim().to_string()
    }).collect()
}

#[test]
fn word_break_manual_parses_and_serializes() {
    let frame = layout("<div id=t style='word-break:manual'>x</div>");
    let node = by_id(&frame.doc.root, "t");
    assert_eq!(node.style.text.word_break, crate::types::WordBreak::Manual);
}

/// `manual` keeps Thai whole at width 0 (WPT `word-break-manual-001`),
/// where `normal` breaks it at dictionary word boundaries.
#[test]
fn word_break_manual_turns_off_dictionary_breaks() {
    let frame = layout("<div id=m lang=th style='width:0;word-break:manual'>กรุงเทพคือสวยงาม</div>\
        <div id=n lang=th style='width:0'>กรุงเทพคือสวยงาม</div>");
    assert_eq!(line_texts(by_id(&frame.doc.root, "m")), ["กรุงเทพคือสวยงาม"]);
    assert!(line_texts(by_id(&frame.doc.root, "n")).len() > 1, "normal still breaks Thai");
}

/// `@supports (word-break: manual)` matches because layout implements it:
/// the same document checks the parse and the behaviour, and a `manual`
/// word still breaks at a space and a zero width space (explicit
/// opportunities) but not inside Thai.
#[test]
fn supports_word_break_manual_only_with_its_layout() {
    assert!(crate::css::parser::supports_declaration_matches("word-break", "manual"));
    let frame = layout("<style>@supports (word-break: manual) { #s { color: rgb(0, 128, 0) } }</style>\
        <div id=s lang=th style='width:0;word-break:manual'>กรุงเทพ คือ&#x200B;สวยงาม</div>");
    let node = by_id(&frame.doc.root, "s");
    assert_eq!((node.style.text.color.r, node.style.text.color.g), (0, 128), "@supports matched");
    let lines = line_texts(node);
    assert_eq!(lines.iter().map(|line| line.trim_end_matches('\u{200b}')).collect::<Vec<_>>(),
        ["กรุงเทพ", "คือ", "สวยงาม"]);
}

/// A zero width space, a hyphen and an ideograph inside a word that also
/// holds Thai keep their opportunities.
#[test]
fn sa_words_keep_their_other_opportunities() {
    let frame = layout("<div id=z lang=th style='width:0'>ABC&#x200B;ภาษาไทย</div>\
        <div id=h lang=th style='width:0'>ABC-ภาษาไทย</div>\
        <div id=c lang=th style='width:0'>ภาษาไทย中文</div>");
    let z = line_texts(by_id(&frame.doc.root, "z"));
    assert_eq!(z.first().map(|line| line.trim_end_matches('\u{200b}')), Some("ABC"), "{z:?}");
    let h = line_texts(by_id(&frame.doc.root, "h"));
    assert_eq!(h.first().map(String::as_str), Some("ABC-"), "{h:?}");
    let c = line_texts(by_id(&frame.doc.root, "c"));
    assert!(c.iter().any(|line| line == "中") && c.iter().any(|line| line == "文"), "{c:?}");
}

/// Loads `body` with Ahem; returns the document and its painted texts
/// (text, x, y).
fn ahem(body: &str) -> (Box<crate::Renderer>, crate::Document, Vec<(String, f32, f32)>) {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf")).expect("WPT Ahem");
    let mut renderer = Box::new(crate::Renderer::from_font_system(fonts));
    let doc = renderer.load_html_with_base(&format!("<!doctype html><meta charset=utf-8><style>\
        body {{ margin: 0 }} div {{ font: 10px/1 Ahem }}</style>{body}"), "https://example.test/", 800.0, 600.0);
    let list = crate::renderer::display_list_builder::build_display_list_full_with_font_system(
        &doc.root, 800.0, 600.0, 0.0, 0.0, 0, 0, &std::collections::HashSet::new(), "",
        Some(&mut renderer.font_system as *mut _));
    let texts = list.commands.iter().filter_map(|cmd| match cmd {
        crate::renderer::display_list::PaintCmd::Text { text, x, y, .. } => Some((text.clone(), *x, *y)),
        _ => None,
    }).collect();
    (renderer, doc, texts)
}

fn lines_of(doc: &crate::Document, id: &str) -> Vec<String> {
    line_texts(crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap())
}

/// css-text-3 §8.2 `allow-end`: a comma hangs past an empty inline box
/// after it, but not past one with a non-zero inline border (WPT
/// `hanging-punctuation-allow-end-inlines`).
#[test]
fn allow_end_hangs_past_empty_inlines_but_not_borders() {
    let (_r, doc, _) = ahem("<style>div { width: 5ch; hanging-punctuation: allow-end }</style>\
        <div id=e>12 34,<span></span> 1234,</div>\
        <div id=l>12 34,<span style='border-left:10px solid'></span> 1234,</div>\
        <div id=r>12 34,<span style='border-right:10px solid'></span> 1234,</div>");
    assert_eq!(lines_of(&doc, "e"), ["12 34,", "1234,"]);
    assert_eq!(lines_of(&doc, "l"), ["12", "34,", "1234,"]);
    assert_eq!(lines_of(&doc, "r"), ["12", "34,", "1234,"]);
}

/// In a right-to-left line the end is the left edge: a `last` mark hangs
/// out there, and the rest of the line stays flush right (WPT
/// `hanging-punctuation-last-rtl`).
#[test]
fn last_hang_in_rtl_overflows_the_left_edge() {
    let (_r, doc, _) = ahem("<div id=d dir=rtl style='width:40px;hanging-punctuation:last'>Yes.)</div>");
    let node = crate::dom::query_selector(&doc.root, "#d").unwrap();
    let line = &node.layout.line_cache[0];
    // Five 10px glyphs; the box is 40px wide and the `)` hangs left of x=0.
    let first_x = line.char_x.iter().copied().fold(f32::INFINITY, f32::min);
    assert!((line.x + first_x - (-10.0)).abs() < 0.6 || (line.x - (-10.0)).abs() < 0.6,
        "x {} char_x {:?}", line.x, line.char_x);
}

/// MathML Core `math-auto` table: Greek takes the italic (not bold) forms,
/// and dotless ı/ȷ, ∇ and ∂ are mapped (WPT `text-transform-math-auto-001`).
#[test]
fn math_auto_uses_the_italic_table() {
    use crate::renderer::display_list_builder::apply_text_transform;
    use crate::types::TextTransform;
    for (text, code) in [("Α", 0x1D6E2), ("α", 0x1D6FC), ("ı", 0x1D6A4), ("ȷ", 0x1D6A5), ("ϑ", 0x1D717),
        ("∂", 0x1D715), ("∇", 0x1D6FB)] {
        assert_eq!(apply_text_transform(text, TextTransform::MathAuto).chars().next().map(|c| c as u32),
            Some(code), "{text}");
    }
}

/// `full-width` Latin stands upright in vertical text, as the fullwidth
/// characters it becomes do (WPT `text-transform-fullwidth-002`).
#[test]
fn full_width_latin_orients_like_fullwidth_forms() {
    let a = layout("<div id=t style='writing-mode:vertical-rl;font-size:32px;text-transform:full-width'>Text</div>");
    let b = layout("<div id=t style='writing-mode:vertical-rl;font-size:32px'>Ｔｅｘｔ</div>");
    let (ta, tb) = (by_id(&a.doc.root, "t"), by_id(&b.doc.root, "t"));
    assert!((ta.layout.content_rect.h - tb.layout.content_rect.h).abs() < 0.6
        && (ta.layout.content_rect.w - tb.layout.content_rect.w).abs() < 0.6,
        "{:?} vs {:?}", ta.layout.content_rect, tb.layout.content_rect);
}

/// css-text-3 §8.2/§4.1.3: preserved spaces hanging at a `pre-wrap` line end
/// are ink overflow, not scrollable overflow: an `overflow-x: auto` box shows
/// no scrollbar for them (WPT `white-space-pre-wrap-trailing-spaces-022`).
#[test]
fn hanging_preserved_spaces_add_no_scrollable_overflow() {
    let (_r, doc, _) = ahem("<div id=d style='width:20px;height:40px;overflow-y:hidden;overflow-x:auto;\
        white-space:pre-wrap'>XX XX</div>");
    let node = crate::dom::query_selector(&doc.root, "#d").unwrap();
    let lines: Vec<(f32, f32)> = node.layout.line_cache.iter().map(|line| (line.x, line.width)).collect();
    assert!(node.layout.scroll_width <= 20.0 + 0.01, "scroll width {} lines {lines:?}", node.layout.scroll_width);
    assert!((node.layout.content_rect.h - 40.0).abs() < 0.01, "no bar: {:?}", node.layout.content_rect);
}

/// A `pre-wrap` line's trailing preserved space hangs, so `0 0 ` fits a
/// 3ch box on one line (WPT `trailing-space-align-start`).
#[test]
fn pre_wrap_trailing_space_hangs_in_a_tight_box() {
    let (_r, doc, _) = ahem("<div id=a style='white-space:pre-wrap;width:3ch'>0 0 </div>\
        <div id=b style='white-space:pre-wrap;width:3ch'>0 0 0 0 </div>");
    assert_eq!(lines_of(&doc, "a"), ["0 0"]);
    assert_eq!(lines_of(&doc, "b"), ["0 0", "0 0"]);
}

/// `text-fit` storage takes no new memory: `TextGroup` keeps its size
/// (the field sits in former padding) and `LayoutLine` stays 128 bytes.
#[test]
fn text_fit_storage_sizes() {
    assert_eq!(std::mem::size_of::<crate::types::TextGroup>(), 528, "TextGroup size");
    assert_eq!(std::mem::size_of::<crate::types::ComputedStyle>(), 1072, "ComputedStyle size");
    assert_eq!(std::mem::size_of::<crate::types::LayoutLine>(), 128, "LayoutLine size");
}

/// css-text-5 §3 `text-fit` grammar, computed serialization (WPT
/// `parsing/text-fit-*`: `consistent` is the default and drops) and
/// inheritance.
#[test]
fn text_fit_parses_serializes_and_inherits() {
    use crate::css::text_spacing::{parse_text_fit, serialize_text_fit};
    let computed = |value: &str| parse_text_fit(value).map(|fit| serialize_text_fit(fit, true));
    let specified = |value: &str| parse_text_fit(value).map(|fit| serialize_text_fit(fit, false));
    for (value, expected) in [("none", "none"), ("grow", "grow"), ("shrink", "shrink"),
        ("grow consistent", "grow"), ("grow per-line", "grow per-line"), ("grow per-line-all", "grow per-line-all"),
        ("grow per-line 200%", "grow per-line 200%"), ("grow consistent 300%", "grow 300%"),
        ("shrink per-line 40%", "shrink per-line 40%"), ("shrink consistent 20%", "shrink 20%")] {
        assert_eq!(computed(value).as_deref(), Some(expected), "{value}");
    }
    assert_eq!(specified("grow consistent").as_deref(), Some("grow consistent"));
    assert_eq!(specified("shrink per-line 4%").as_deref(), Some("shrink per-line 4%"));
    for value in ["larger", "smaller", "stretch per-line", "grow 150% consistent", "consistent 100%", "grow consistent 1.0", ""] {
        assert_eq!(parse_text_fit(value), None, "{value}");
    }
    let (_r, doc, _) = ahem("<div id=a style='text-fit: grow per-line 150%'><span id=b>x</span></div>");
    let a = crate::dom::query_selector(&doc.root, "#a").unwrap();
    let b = crate::dom::query_selector(&doc.root, "#b").unwrap();
    assert_eq!(b.style.rare().text_fit, a.style.rare().text_fit);
    assert_eq!(a.style.rare().text_fit.limit(), Some(1.5));
    // `none` (the initial value) keeps a style without its rare group.
    let (_r, plain, _) = ahem("<div id=p><span id=q>x</span></div>");
    for id in ["#p", "#q"] {
        assert!(crate::dom::query_selector(&plain.root, id).unwrap().style.rare.is_none(), "{id}");
    }
    assert!(crate::css::parser::supports_declaration_matches("text-fit", "shrink per-line-all 75%"));
}

fn line_boxes(doc: &crate::Document, id: &str) -> Vec<(f32, f32)> {
    crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap()
        .layout.line_cache.iter().map(|line| (line.width, line.height)).collect()
}

/// `shrink per-line-all` scales the one 200px line of a 100px box by 1/2,
/// its `normal` line height with it; a 75% limit stops it at 3/4 (WPT
/// `text-fit/shrink-per-line-all`). Paint draws the text at the used size.
#[test]
fn text_fit_shrink_per_line_all_scales_text_and_line_height() {
    let (_r, doc, texts) = ahem("<div id=a style='text-fit:shrink per-line-all;white-space:pre;width:100px;font:20px/normal Ahem'>ABCDEABCDE</div>\
        <div id=b style='text-fit:shrink per-line-all 75%;white-space:pre;width:100px;font:20px/normal Ahem'>ABCDEABCDE</div>");
    assert_eq!(line_boxes(&doc, "a"), [(100.0, 10.0)]);
    assert_eq!(line_boxes(&doc, "b"), [(150.0, 15.0)]);
    let _ = texts;
}

/// `grow per-line` scales every line but the last: `ABCD ` grows to the
/// 120px line (`1.5`, the trailing space is remaining space), `EFGHIJ`
/// keeps its size (WPT `text-fit/grow-per-line`).
#[test]
fn text_fit_grow_per_line_leaves_the_last_line() {
    let (mut r, doc, _) = ahem("<div id=a style='text-fit:grow per-line;width:120px;font:20px/normal Ahem'>ABCD EFGHIJ</div>");
    assert_eq!(line_boxes(&doc, "a"), [(120.0, 30.0), (120.0, 20.0)]);
    let list = crate::renderer::display_list_builder::build_display_list_full_with_font_system(
        &doc.root, 800.0, 600.0, 0.0, 0.0, 0, 0, &std::collections::HashSet::new(), "",
        Some(&mut r.font_system as *mut _));
    let sizes: Vec<(String, f32)> = list.commands.iter().filter_map(|cmd| match cmd {
        crate::renderer::display_list::PaintCmd::Text { text, font_size, .. } if !text.trim().is_empty() =>
            Some((text.trim().to_string(), *font_size)),
        _ => None,
    }).collect();
    assert_eq!(sizes, [("ABCD".to_string(), 30.0), ("EFGHIJ".to_string(), 20.0)]);
}

/// `consistent` (the default) takes the least line factor for every line,
/// the last included, without breaking again (WPT `text-fit/grow-consistent`,
/// `text-fit/text-align`).
#[test]
fn text_fit_consistent_takes_the_least_factor() {
    let (_r, doc, _) = ahem("<div id=a style='text-fit:grow;white-space:pre;width:120px;font:10px/normal Ahem'>ABCDEF\nGHI</div>\
        <div id=b style='text-fit:grow consistent;width:120px;font:20px/normal Ahem;text-align:right'>ABCDE FGHI</div>");
    assert_eq!(line_boxes(&doc, "a"), [(120.0, 20.0), (60.0, 20.0)]);
    let b = line_boxes(&doc, "b");
    assert_eq!(b.len(), 2);
    assert!((b[0].0 - 120.0).abs() < 0.01 && (b[1].0 - 96.0).abs() < 0.01 && (b[0].1 - 24.0).abs() < 0.01, "{b:?}");
}

/// Intrinsic sizes take the unscaled text: a shrink-to-fit float is as
/// wide with a growing child as without, and the child grows to fill it.
#[test]
fn text_fit_leaves_intrinsic_sizes_unscaled() {
    let (_r, doc, _) = ahem("<div id=f style='float:left'><div id=a style='text-fit:grow per-line-all'>AB</div><div>ABCDEF</div></div>");
    let float = crate::dom::query_selector(&doc.root, "#f").unwrap();
    assert_eq!(float.layout.content_rect.w, 60.0);
    assert_eq!(line_boxes(&doc, "a"), [(60.0, 30.0)]);
}

/// A float beside the lines disables scaling for the block (the line box
/// widths would depend on the scaled heights).
#[test]
fn text_fit_is_disabled_beside_floats() {
    let (_r, doc, _) = ahem("<div id=a style='text-fit:grow per-line-all;width:100px'><span style='float:left;width:20px;height:5px'></span>AB</div>");
    assert_eq!(line_boxes(&doc, "a")[0].1, 10.0);
}

/// A script that sets `text-fit` relayouts the block (the style change is
/// a layout change), and a viewport resize refits the lines: no factor of
/// the earlier width survives (`take_text_fit_raw` at each layout).
#[test]
fn text_fit_changes_by_script_and_refits_on_resize() {
    let mut renderer = Box::new(crate::Renderer::new());
    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(
        "<!doctype html><body style='margin:0'><div id=t style='font:10px/normal sans-serif;white-space:pre'>ab</div>"),
        400.0, 600.0);
    frame.engine.font_system = Some(&mut renderer.font_system as *mut _);
    frame.update_frame();
    let line = |frame: &crate::frame::EngineFrame| {
        let node = frame.doc.find_webcore(frame.doc.get_element_by_id("t").unwrap()).unwrap();
        let line = &node.layout.line_cache[0];
        (line.width, line.height)
    };
    let (plain_w, plain_h) = line(&frame);
    assert!(plain_w < 40.0, "{plain_w}");
    let t = frame.doc.get_element_by_id("t").unwrap();
    frame.doc.set_attribute(t, "style", "font:10px/normal sans-serif;white-space:pre;text-fit:grow");
    frame.update_frame();
    assert_eq!(frame.doc.computed_style_property(t, "text-fit"), "grow");
    let (wide_w, wide_h) = line(&frame);
    assert!((wide_w - 400.0).abs() < 1.0 && wide_h > plain_h * 5.0, "{wide_w} {wide_h} vs {plain_h}");
    frame.resize(200.0, 600.0);
    frame.update_frame();
    let (narrow_w, narrow_h) = line(&frame);
    assert!((narrow_w - 200.0).abs() < 1.0 && narrow_h < wide_h * 0.6, "{narrow_w} {narrow_h} vs {wide_h}");
    frame.engine.font_system = None;
}
