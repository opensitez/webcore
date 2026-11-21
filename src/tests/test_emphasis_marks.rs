//! css-text-decor-4 §3: emphasis marks. The WPT `text-emphasis-*` reftests
//! compare marks with one-glyph ruby annotations (`<rt>&#x25CF;</rt>`), so
//! these tests paint both and compare where the mark's ink lands.

use crate::Renderer;
use tiny_skia::Pixmap;

fn render(html: &str) -> Pixmap {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(html, 300.0);
    let mut pixmap = Pixmap::new(300, 300).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    pixmap
}

/// Bounding box of the red ink (the marks or annotations; the base is black).
fn red_bounds(pm: &Pixmap) -> Option<(u32, u32, u32, u32)> {
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
    for y in 0..pm.height() {
        for x in 0..pm.width() {
            let c = pm.pixel(x, y).unwrap().demultiply();
            if c.alpha() > 100 && c.red() > 150 && c.green() < 110 && c.blue() < 110 {
                x0 = x0.min(x); y0 = y0.min(y); x1 = x1.max(x); y1 = y1.max(y);
            }
        }
    }
    (x0 <= x1).then_some((x0, y0, x1, y1))
}

/// `(emphasis page, ruby page)` for one character with marks on `position`
/// and the annotation on `ruby_position`.
fn pages(flow: &str, line_height: &str, position: &str, ruby_position: &str) -> (String, String) {
    let style = format!("<style>body{{margin:0;background:white}}div{{position:absolute;left:40px;top:40px;\
        font:40px/{line_height} sans-serif;writing-mode:{flow};border:1px solid black}}rt{{color:red}}</style>");
    (format!("{style}<div lang=ja style='text-emphasis:circle red;text-emphasis-position:{position}'>試験</div>"),
     format!("{style}<div lang=ja style='ruby-position:{ruby_position}'><ruby>試<rt>&#x25CF;</rt>験<rt>&#x25CF;</rt></ruby></div>"))
}

fn assert_marks_match_annotations(flow: &str, line_height: &str, position: &str, ruby_position: &str) {
    let (marks, ruby) = pages(flow, line_height, position, ruby_position);
    let (marks, ruby) = (red_bounds(&render(&marks)), red_bounds(&render(&ruby)));
    eprintln!("{flow} {line_height} {position}: marks {marks:?} annotations {ruby:?}");
    let (Some(m), Some(r)) = (marks, ruby) else { panic!("no ink: {marks:?} {ruby:?}") };
    assert!(m == r, "{flow} line-height {line_height} `{position}`: marks {m:?}, annotations {r:?}");
}

/// WPT `text-emphasis-line-height-001*`/`-002*`: in a tight horizontal line
/// a mark over or under its base lands where a `●` annotation would, its
/// fallback face's half-leading rising out of its box as an annotation's does.
#[test]
fn horizontal_marks_land_where_annotations_do() {
    assert_marks_match_annotations("horizontal-tb", "1", "over right", "over");
    assert_marks_match_annotations("horizontal-tb", "1", "under right", "under");
    assert_marks_match_annotations("horizontal-tb", "5", "over right", "over");
}

/// WPT `text-emphasis-line-height-003*`/`-004*`: in a tight vertical-rl
/// line the marks stand beside the glyphs, not beside the grown line's middle.
#[test]
fn vertical_marks_land_where_annotations_do() {
    assert_marks_match_annotations("vertical-rl", "1", "over right", "over");
    assert_marks_match_annotations("vertical-rl", "1", "over left", "under");
    assert_marks_match_annotations("vertical-rl", "5", "over right", "over");
}

/// css-text-decor-4 §3.4: `auto | [ over | under ] && [ right | left ]?`,
/// initial `auto`, serialized without the default `right` (WPT
/// `parsing/text-emphasis-position-*`, `inheritance`).
#[test]
fn text_emphasis_position_parses_the_level_4_grammar() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html("<div id=i></div><div id=a style='text-emphasis-position:over right'></div>\
        <div id=b style='text-emphasis-position:right under'></div><div id=c style='text-emphasis-position:left over'></div>\
        <div id=d style='text-emphasis-position:under left'></div><div id=e style='text-emphasis-position:auto'></div>\
        <div id=f style='text-emphasis-position:under left;text-emphasis-position:left'></div>\
        <div id=g style='text-emphasis-position:under left;text-emphasis-position:auto left'></div>", 300.0);
    let mut value = |id: &str| {
        let node = doc.get_element_by_id(id).unwrap();
        doc.computed_style_property(node, "text-emphasis-position")
    };
    assert_eq!(value("i"), "auto");
    assert_eq!(value("a"), "over");
    assert_eq!(value("b"), "under");
    assert_eq!(value("c"), "over left");
    assert_eq!(value("d"), "under left");
    assert_eq!(value("e"), "auto");
    assert_eq!(value("f"), "under left", "`left` alone is invalid");
    assert_eq!(value("g"), "under left", "`auto left` is invalid");
}

/// css-text-decor-4 §3.4 `auto`: marks go under horizontal Chinese text and
/// over any other, and to the right in vertical text (WPT
/// `text-emphasis-position-auto-001/002`, whose `Zh` tag is not lowercase).
#[test]
fn auto_emphasis_position_follows_the_content_language() {
    let page = |lang: &str, flow: &str, position: &str| format!("<style>body{{margin:0;background:white}}\
        div{{position:absolute;left:40px;top:40px;font:40px/1 sans-serif;writing-mode:{flow}}}</style>\
        <div lang={lang} style='text-emphasis:circle red;text-emphasis-position:{position}'>你好</div>");
    for (lang, flow, expected) in [("Zh", "horizontal-tb", "under right"), ("ja", "horizontal-tb", "over right"),
        ("ko", "horizontal-tb", "over right"), ("zh", "vertical-rl", "over right")] {
        let auto = red_bounds(&render(&page(lang, flow, "auto")));
        let explicit = red_bounds(&render(&page(lang, flow, expected)));
        assert!(auto.is_some() && auto == explicit, "{lang} {flow}: auto {auto:?}, {expected} {explicit:?}");
    }
}

/// css-text-decor-4 §3.1: `filled` or `open` alone takes `circle` in
/// horizontal text and `sesame` in vertical text (WPT
/// `text-emphasis-property-003a`, `text-emphasis-style-property-003`), and
/// `double-circle` is ◉ filled, ◎ open (`text-emphasis-style-008`).
#[test]
fn a_bare_fill_takes_circle_horizontally_and_sesame_vertically() {
    use crate::renderer::display_list::PaintCmd;
    let mut renderer = Renderer::new();
    let doc = renderer.load_html("<style>div{position:absolute;font:20px sans-serif}</style>\
        <div style='text-emphasis:filled'>試</div><div style='top:50px;text-emphasis:open'>試</div>\
        <div style='left:100px;writing-mode:vertical-rl;text-emphasis-style:filled'>試</div>\
        <div style='left:200px;writing-mode:vertical-rl;text-emphasis-style:open'>試</div>\
        <div style='top:100px;text-emphasis-style:dot'>試</div>\
        <div style='top:150px;text-emphasis-style:double-circle'>試</div>\
        <div style='top:200px;text-emphasis-style:open double-circle'>試</div>", 300.0);
    let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 300.0, 300.0);
    let marks: Vec<String> = list.commands.iter().filter_map(|command| match command {
        PaintCmd::Text { text, .. } if text != "試" => Some(text.clone()),
        _ => None,
    }).collect();
    for mark in ["\u{25CF}", "\u{25CB}", "\u{FE45}", "\u{FE46}", "\u{2022}", "\u{25C9}", "\u{25CE}"] {
        assert!(marks.iter().any(|text| text == mark), "{mark:?} in {marks:?}");
    }
}

/// WPT `parsing/text-emphasis-style-computed` and `text-emphasis-computed`
/// (Chrome 156 agrees): `filled` is dropped before a shape, a bare fill
/// takes `circle` horizontally and `sesame` vertically, and a string is
/// re-quoted with double quotes like every other string value.
#[test]
fn text_emphasis_style_computes_like_chrome() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html("<div id=a style='text-emphasis-style:filled circle'></div>\
        <div id=b style='text-emphasis-style:filled'></div><div id=c style='text-emphasis-style:open'></div>\
        <div id=d style='text-emphasis-style:dot filled'></div><div id=e style='text-emphasis-style:sesame open'></div>\
        <div id=f style=\"text-emphasis-style:'*'\"></div><div id=g style='text-emphasis-style:\"a\\\"b\"'></div>\
        <div id=h style='writing-mode:vertical-rl;text-emphasis-style:open'></div>\
        <div id=i style='text-emphasis-style:dot;text-emphasis-style:open open'></div>\
        <div id=j style=\"text-emphasis:'x' red\"></div>", 300.0);
    let mut computed = |id: &str, property: &str| {
        let node = doc.get_element_by_id(id).unwrap();
        doc.computed_style_property(node, property)
    };
    for (id, expected) in [("a", "circle"), ("b", "circle"), ("c", "open circle"), ("d", "dot"),
        ("e", "open sesame"), ("f", "\"*\""), ("g", "\"a\\\"b\""), ("h", "open sesame"), ("i", "dot")] {
        assert_eq!(computed(id, "text-emphasis-style"), expected, "#{id}");
    }
    assert_eq!(computed("j", "text-emphasis"), "\"x\" rgb(255, 0, 0)");
}

/// Red ink of a page, pixel by pixel (alpha-weighted red coverage).
fn red_ink(pm: &Pixmap) -> Vec<(u32, u32, u8)> {
    let mut ink = Vec::new();
    for y in 0..pm.height() {
        for x in 0..pm.width() {
            let c = pm.pixel(x, y).unwrap().demultiply();
            if c.alpha() > 20 && c.red() > c.green().saturating_add(40) { ink.push((x, y, c.green() / 32)); }
        }
    }
    ink
}

/// WPT `text-emphasis-position-property-003`/`-005` (vertical, `lang=ja`,
/// `line-height: 5`): sideways round marks must land on the same pixels as
/// the reference's `<rt>&#x25CF;</rt>`, not merely within a pixel (the
/// probe's fonts have ascent + descent above the em, so stacking content
/// areas instead of em boxes moved the marks a fraction of a pixel).
#[test]
fn vertical_marks_cover_the_annotation_pixels() {
    for (position, ruby_position) in [("right over", "over"), ("left over", "under")] {
        let marks = format!("<div lang=ja style='line-height:5;text-emphasis:circle red;writing-mode:vertical-rl;\
            text-orientation:mixed;text-emphasis-position:{position}'>試験テスト</div>");
        let ruby = format!("<style>rt{{color:red}}</style><div lang=ja style='line-height:5;writing-mode:vertical-rl;\
            ruby-position:{ruby_position}'><ruby>試<rt>&#x25CF;</rt>験<rt>&#x25CF;</rt>テ<rt>&#x25CF;</rt>\
            ス<rt>&#x25CF;</rt>ト<rt>&#x25CF;</rt></ruby></div>");
        let (m, r) = (red_ink(&render(&marks)), red_ink(&render(&ruby)));
        assert!(!m.is_empty(), "{position}: no marks");
        let differing = m.iter().filter(|p| !r.contains(p)).count() + r.iter().filter(|p| !m.contains(p)).count();
        assert!(differing <= 2, "{position}: {differing} pixels differ; marks {:?}.. annotations {:?}..",
            &m[..m.len().min(6)], &r[..r.len().min(6)]);
    }
}

/// Debug probe: `WC_MARK_FILES=a.html:b.html` dumps each page's text paint
/// commands other than its base text.
#[test]
#[ignore]
fn probe_mark_commands() {
    use crate::renderer::display_list::PaintCmd;
    for path in std::env::var("WC_MARK_FILES").unwrap_or_default().split(':').filter(|p| !p.is_empty()) {
        let html = std::fs::read_to_string(path).unwrap();
        let mut renderer = Renderer::new();
        let doc = renderer.load_html(&html, 800.0);
        let fonts = renderer.layout_engine().font_system;
        let list = crate::renderer::display_list_builder::build_display_list_full_with_font_system(&doc.root,
            800.0, 600.0, 0.0, 0.0, 0, 0, &Default::default(), "", fonts);
        eprintln!("FILE {path}");
        for command in &list.commands {
            match command {
                PaintCmd::Text { text, .. } if text.chars().all(|c| !c.is_alphanumeric()) =>
                    eprintln!("  {command:?}"),
                PaintCmd::PushTransform { transform, .. } => eprintln!("  push {transform:?}"),
                PaintCmd::PopTransform => eprintln!("  pop"),
                _ => {}
            }
        }
    }
}

/// css-text-decor-4 §3.1.1: punctuation takes no emphasis mark, except the
/// listed signs (`# % & @ § ¶ ‰ ‱ …`) and their small and fullwidth forms
/// (WPT `text-emphasis-punctuation-3`).
#[test]
fn listed_punctuation_keeps_its_emphasis_marks() {
    let marks = |text: &str| {
        let pm = render(&format!("<!doctype html><style>body{{margin:0;font:20px sans-serif;line-height:3}}\
            p{{text-emphasis:filled dot red}}</style><p>{text}</p>"));
        // Columns of red ink, grouped into marks.
        let mut columns: Vec<u32> = red_ink(&pm).into_iter().map(|(x, _, _)| x).collect();
        columns.sort_unstable();
        columns.dedup();
        columns.windows(2).filter(|w| w[1] > w[0] + 1).count() + usize::from(!columns.is_empty())
    };
    assert_eq!(marks("abc"), 3);
    assert_eq!(marks("[.,;]"), 0, "sentence punctuation and brackets take no mark");
    assert_eq!(marks("# % & @ \u{A7} \u{B6}"), 6, "the listed signs do");
    assert_eq!(marks("\u{2030} \u{2031} \u{204A} \u{204B} \u{2053} \u{303D}"), 6);
    assert_eq!(marks("\u{FE5F} \u{FF03} \u{FF05} \u{FF06} \u{FF20}"), 5, "their small and fullwidth forms too");
}

/// css-text-decor-3 §3.3.1: format characters (Cf) and unassigned code
/// points take no mark either (WPT `text-emphasis-style-property-010Cf`,
/// `-010Cn`); the mark is drawn where the character is, so a zero-width
/// format character between letters still takes none.
#[test]
fn format_characters_and_noncharacters_take_no_emphasis_marks() {
    let marks = |text: &str| {
        let pm = render(&format!("<!doctype html><style>body{{margin:0;font:20px sans-serif;line-height:3}}\
            p{{text-emphasis:filled dot red;white-space:pre-wrap}}</style><p>{text}</p>"));
        let mut columns: Vec<u32> = red_ink(&pm).into_iter().map(|(x, _, _)| x).collect();
        columns.sort_unstable();
        columns.dedup();
        columns.windows(2).filter(|w| w[1] > w[0] + 1).count() + usize::from(!columns.is_empty())
    };
    assert_eq!(marks("a\u{AD} \u{600} \u{200B} \u{2060} \u{FEFF} \u{E0041} \u{1D173}"), 1,
        "soft hyphen, Arabic number sign, ZWSP, WJ, BOM, a tag and a musical control take no mark");
    assert_eq!(marks("\u{FDD0} \u{FDEF} \u{FFFE} \u{FFFF} \u{1FFFE} \u{10FFFF} b"), 1, "noncharacters take none");
    assert_eq!(marks("a\u{200B}b"), 2, "the letters around a format character keep theirs");
}
