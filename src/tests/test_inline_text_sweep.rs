//! css-text line-breaking and spacing sweep: fallback breaking in
//! complex-context scripts, `line-break: auto` non-starters, the segment
//! break transformation's punctuation rule, block-container tab stops and
//! `text-align: match-parent` on the root.

use crate::Renderer;

fn load(html: &str, width: f32) -> crate::types::Document {
    Renderer::new().load_html(html, width)
}

fn node<'a>(doc: &'a crate::types::Document, selector: &str) -> &'a crate::types::WebCore {
    doc.get_node(doc.query_selector(selector).unwrap()).unwrap()
}

fn node_rect(doc: &crate::types::Document, selector: &str) -> crate::types::Rect {
    node(doc, selector).layout.content_rect
}

fn line_count(doc: &crate::types::Document, selector: &str) -> usize {
    node(doc, selector).layout.line_cache.len()
}

/// css-text-3 §5.1: Thai, Lao, Khmer, Burmese and Javanese text wraps
/// between its grapheme clusters without a dictionary instead of
/// overflowing (WPT `line-breaking-023`..`-027`); `keep-all` keeps each
/// dictionary word whole.
#[test]
fn complex_context_scripts_get_fallback_breaks() {
    let doc = load("<!doctype html><meta charset=utf-8><style>body{margin:0}div{font:20px sans-serif;width:6em}</style>\
        <div id=th>มนุษย์ทั้งปวงเกิดมามีอิสระและเสมอภาคกันในศักดิ์ศรีและสิทธิ</div>\
        <div id=km>ការទទួលស្គាល់សេចក្ដីថ្លៃថ្នូរជាប់ពីកំណើត</div>\
        <div id=jv lang=jv-Java>꧋ꦱꦧꦼꦤ꧀ꦲꦸꦩꦠ꧀ꦩꦤꦸꦁꦱꦭꦲꦶꦂꦏꦤ꧀ꦛꦶꦲꦏ꧀ꦲꦏ꧀ꦏꦁꦥꦺꦴꦝꦺꦴꦭꦤ꧀</div>\
        <div id=keep style='word-break:keep-all'>มนุษย์ทั้งปวงเกิดมามีอิสระและเสมอภาคกันในศักดิ์ศรีและสิทธิ</div>", 400.0);
    for id in ["th", "km", "jv"] {
        assert!(line_count(&doc, &format!("#{id}")) > 1, "#{id} wraps");
        let rect = node_rect(&doc, &format!("#{id}"));
        assert!(rect.w <= 120.5, "#{id} stays in its box: {}", rect.w);
    }
    // `keep-all` forbids breaks inside words only (css-text-3 §5.2); Thai
    // words come from the dictionary segmenter, so it wraps at the same
    // word boundaries as `normal` (Chrome 157: both 140px tall, 120px wide).
    assert!(line_count(&doc, "#keep") > 1, "keep-all still breaks between dictionary words");
    assert_eq!(line_count(&doc, "#keep"), line_count(&doc, "#th"), "keep-all adds no Thai break inside a word");
}

/// UAX #14 NS under `line-break: auto`: no break before `〜` or `゠` (WPT
/// i18n `css3-text-line-break-opclns-207/214`); `normal` allows one
/// (css-text-3 §5.3).
#[test]
fn auto_line_break_keeps_the_wave_dash_off_a_line_start() {
    let doc = load("<!doctype html><meta charset=utf-8><style>body{margin:0}div{font:30px sans-serif;width:95px}</style>\
        <div id=auto>中中中〜文</div><div id=normal style='line-break:normal'>中中中〜文</div>\
        <div id=hyphen>中中中゠文</div>", 400.0);
    let first = |id: &str| node(&doc, &format!("#{id}")).layout.line_cache[0].text_length;
    assert_eq!(first("auto"), 6, "two ideographs, then `中〜文`");
    assert_eq!(first("hyphen"), 6);
    assert_eq!(first("normal"), 9, "`normal` breaks before the wave dash");
}

/// css-text-4 §4.3.3 rule 3: a segment break beside CJK punctuation, a
/// symbol or the ideographic space is removed, as between two ideographs;
/// one beside Hangul or Latin letters becomes a space (WPT
/// `segment-break-transformation-punctuation-001`..`-003`, `-ignorable-1`).
#[test]
fn segment_breaks_beside_cjk_punctuation_are_removed() {
    let widths = |pairs: &[(&str, &str)]| {
        let html = format!("<!doctype html><meta charset=utf-8><style>body{{margin:0}}div{{font:20px sans-serif;width:max-content}}</style>{}",
            pairs.iter().enumerate().map(|(i, (a, b))| format!("<div id=t{i}>{a}\n{b}</div><div id=r{i}>{a}{b}</div>")).collect::<String>());
        let doc = load(&html, 800.0);
        (0..pairs.len()).map(|i| (node_rect(&doc, &format!("#t{i}")).w, node_rect(&doc, &format!("#r{i}")).w)).collect::<Vec<_>>()
    };
    let removed = widths(&[("場合、", "Edge"), ("Edge", "・Chrome"), ("ﾏｽ｡", "y/N"), ("テキスト！　", "English"),
        ("FF5E", "～FF5F"), ("社︀", "福︀"), ("葛&shy;", "葛"), ("葛", "&#x200E;葛")]);
    for (i, (test, reference)) in removed.iter().enumerate() {
        assert!((test - reference).abs() < 0.01, "pair {i} loses its segment break: {test} vs {reference}");
    }
    let spaced = widths(&[("한국어。", "한국"), ("abc", "def")]);
    for (i, (test, reference)) in spaced.iter().enumerate() {
        assert!(*test > *reference + 2.0, "pair {i} keeps a space: {test} vs {reference}");
    }
}

/// css-text-3 §4.2: tab stops come from the block container's space width
/// (its font, letter- and word-spacing) and `tab-size`, whatever the inline
/// around the tab sets (WPT `tab-size-block-ancestor`, `tab-size-integer-004`,
/// `tab-size-spacing-001`).
#[test]
fn tab_stops_are_measured_in_the_block_containers_space() {
    let doc = load("<!doctype html><meta charset=utf-8><style>body{margin:0}div{font:16px monospace;white-space:pre;tab-size:10}\
        b{font:bold 16px monospace}</style>\
        <div>&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;<b id=a>A</b></div>\
        <div><span style='font-size:1px'>&#9;<b id=b>A</b></span></div>\
        <div><span style='tab-size:5'>&#9;&#9;<b id=c>A</b></span></div>\
        <div><span style='font-size:10px;tab-size:2.5'>&#9;&#9;&#9;&#9;<b id=d>A</b></span></div>\
        <div style='letter-spacing:2px;word-spacing:10px;tab-size:8'>&#9;<b id=e>A</b></div>", 400.0);
    let x = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap().x;
    let reference = x("a");
    for id in ["b", "c", "d"] {
        assert!((x(id) - reference).abs() < 0.5, "#{id}: {} vs {reference}", x(id));
    }
    let space = reference / 10.0;
    let expected = 8.0 * (space + 2.0 + 10.0);
    assert!((x("e") - expected).abs() < 0.5, "#e: {} vs {expected}", x("e"));
}

/// css-text-3 §7.1: `text-align: match-parent` on the root computes to
/// `start`, so a `dir=rtl` root aligns right (WPT `text-align-match-parent-root-rtl`).
#[test]
fn match_parent_on_the_root_is_start() {
    let doc = load("<!doctype html><html dir=rtl style='text-align:match-parent'><meta charset=utf-8>\
        <style>body{margin:0}</style><p id=p>right</p></html>", 400.0);
    let runs = &node(&doc, "#p").layout.line_cache;
    assert_eq!(runs.len(), 1);
    assert!(runs[0].x + runs[0].width > 399.0, "the line ends at the right edge: x={} w={}", runs[0].x, runs[0].width);
}

/// The paint commands' texts after a script-free load, in order.
fn painted_texts(html: &str) -> Vec<String> {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(html, 400.0);
    let mut pm = tiny_skia::Pixmap::new(400, 100).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    renderer.dynamic_bitmap_commands_for_test().commands.iter().filter_map(|command| match command {
        crate::renderer::display_list::PaintCmd::Text { text, .. } => Some(text.clone()),
        _ => None,
    }).collect()
}

/// css-text-3 §4.1: a control character in generated content is a visible
/// glyph (WPT `white-space/control-chars-001`). U+0001 also brackets the
/// `counter()` markers in content strings, which a literal one must not
/// open or close.
#[test]
fn a_literal_u0001_in_generated_content_is_text() {
    let style = "<!doctype html><style>body{margin:0}div{font:20px sans-serif;counter-reset:x 7}</style>";
    assert_eq!(painted_texts(&format!("{style}<style>div::after{{content:\"\\0001\"}}</style><div></div>")).concat(), "\u{1}");
    assert_eq!(painted_texts(&format!("{style}<style>div::after{{content:\"\\0001\" counter(x) \"\\0001\"}}</style><div></div>")).concat(),
        "\u{1}7\u{1}");
    assert_eq!(painted_texts(&format!("{style}<style>div::after{{content:\"a\\0001 b\" counter(x)}}</style><div></div>")).concat(),
        "a\u{1}b7");
    // The glyph takes room on the line.
    let doc = load(&format!("{style}<style>div::after{{content:\"\\0001\"}}</style><div></div>"), 400.0);
    assert!(line_count(&doc, "div") == 1 && node(&doc, "div").layout.line_cache[0].width > 4.0);
}

/// U+FFFC OBJECT REPLACEMENT CHARACTER is not deleted: it takes the room
/// of a visible glyph (WPT `white-space/object-replacement-1`/`-2`).
#[test]
fn the_object_replacement_character_takes_room() {
    let doc = load("<!doctype html><style>body{margin:0}div{font:40px sans-serif}</style>\
        <div><span id=a>\u{fffc}</span><span id=b>e</span></div>", 400.0);
    let (a, b) = (node_rect(&doc, "#a"), node_rect(&doc, "#b"));
    assert!(a.w > 8.0 && b.x >= a.x + a.w - 0.5, "{a:?} {b:?}");
}

/// CSS 2.1 §8.3: an inline box's negative margin pulls its content back,
/// at the line start too, and a negative end margin pulls what follows
/// over its end (Chrome 156; the WPT css-text `text-indent-tab-positions-001`
/// reference relies on `margin-left: -3ch`).
#[test]
fn negative_inline_margins_move_the_content() {
    let doc = load("<!doctype html><style>body{margin:0}p{font:20px monospace;margin:0 60px;width:300px}</style>\
        <p>x<span id=a style='margin-left:-36px'>a</span><span id=b>b</span></p>\
        <p><span id=c style='margin-left:-20px'>a</span><span id=d>b</span></p>\
        <p>x<span id=e style='margin-right:-10px'>a</span><span id=f>b</span></p>", 400.0);
    let x = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap().x;
    let ch = x("b") - x("a");
    assert!(ch > 8.0 && ch < 16.0, "one monospace advance: {ch}");
    assert!((x("a") - (60.0 + ch - 36.0)).abs() < 0.5, "pulled back over `x`: {}", x("a"));
    assert!((x("c") - 40.0).abs() < 0.5 && (x("d") - (40.0 + ch)).abs() < 0.5, "before the line start: {} {}", x("c"), x("d"));
    assert!((x("f") - (60.0 + 2.0 * ch - 10.0)).abs() < 0.5, "a negative end margin: {}", x("f"));
}

/// css-text-3 §5.2: `word-break: keep-all` forbids the breaks between CJK
/// letters, not the ones punctuation makes: `字字、字字` in a 4em box breaks
/// after the ideographic comma, in one text node and across an element
/// boundary alike (WPT `word-break-keep-all-006`).
#[test]
fn keep_all_still_breaks_after_cjk_closing_punctuation() {
    let doc = load("<!doctype html><meta charset=utf-8><style>body{margin:0}div{font:20px sans-serif;width:4em;word-break:keep-all}</style>\
        <div id=a>字字<span>、</span>字字</div><div id=b>字字、字字</div><div id=c>字字字字字</div>\
        <div id=d>字字<span>。</span>字字</div>", 400.0);
    for id in ["a", "b", "d"] {
        let lines = &node(&doc, &format!("#{id}")).layout.line_cache;
        assert_eq!(lines.len(), 2, "#{id} breaks after the comma");
        assert_eq!(lines[0].text_length, 9, "#{id}: the first line keeps the comma (three UTF-8 ideographs)");
    }
    assert_eq!(line_count(&doc, "#c"), 1, "no break between the letters");
}

/// css-text-3 §7.3: `text-justify: inter-character` spreads a line between
/// its characters only; nothing follows the last one, so `XX` ends at the
/// line's end edge (WPT `text-justify-distribute-001`, `-inter-character-001`).
#[test]
fn inter_character_justification_ends_at_the_last_character() {
    let doc = load("<!doctype html><style>body{margin:0}div{font:20px monospace;width:200px;text-align:justify;text-align-last:justify}</style>\
        <div id=a style='text-justify:inter-character'>XX</div>\
        <div id=b style='text-justify:distribute'>XX</div>\
        <div id=c style='text-justify:inter-character'>XX </div>", 400.0);
    for id in ["a", "b", "c"] {
        let line = &node(&doc, &format!("#{id}")).layout.line_cache[0];
        assert!((line.x + line.width - 200.0).abs() < 0.5, "#{id} reaches the end edge: x={} w={}", line.x, line.width);
    }
}

/// css-text-3 §5 leaves undefined whose `word-break`/`overflow-wrap` rules
/// an element boundary; a `break-all` or `anywhere` run breaks after its
/// last letter as before its first (Chrome 156 breaks after it; WPT
/// `word-break-break-all-inline-009`, `overflow-wrap-anywhere-inline-002`,
/// `-004`, `word-break-break-all-inline-010`).
#[test]
fn break_all_and_anywhere_runs_break_at_both_their_boundaries() {
    let doc = load("<!doctype html><style>body{margin:0}div{font:20px monospace;width:5ch}</style>\
        <div id=a>XXXXXXXXXX<span style='word-break:break-all'>XXXXXXXXX</span>XXX</div>\
        <div id=b>XXXXXXXXXX<span style='overflow-wrap:anywhere'>XXXXXXXXX</span>XXX</div>\
        <div id=c style='width:2ch'>X<span style='overflow-wrap:anywhere'>XX</span>XX</div>\
        <div id=d style='width:2ch'>XX<span style='word-break:break-all'>XX</span></div>", 400.0);
    let lines = |id: &str| node(&doc, &format!("#{id}")).layout.line_cache.iter().map(|line| line.text_length).collect::<Vec<_>>();
    assert_eq!(lines("a"), [10, 5, 4, 3], "break-all: after the span's last letter");
    assert_eq!(lines("b"), [10, 5, 4, 3], "anywhere: after the span's last letter");
    assert_eq!(lines("c"), [2, 1, 2]);
    assert_eq!(lines("d"), [2, 2], "before the span's first letter");
}
