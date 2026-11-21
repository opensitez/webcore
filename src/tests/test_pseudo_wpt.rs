//! `::first-letter`, `::first-line` and quote regressions found with the WPT
//! reftest probe (`probe_wpt_reftests`) over css-pseudo and css-content.

use crate::layout::inline_layout::first_letter_end;
use crate::renderer::display_list::PaintCmd;
use crate::renderer::display_list_builder::build_display_list;

/// WPT `first-letter-trailing-punctuation`: any P* punctuation and white
/// space precede the letter; following punctuation except Ps and Pd is
/// taken, and only non-word-separator spaces bridge to it.
#[test]
fn first_letter_takes_punctuation_by_general_category() {
    fn letter(text: &str) -> &str { &text[..first_letter_end(text).unwrap()] }
    assert_eq!(letter("(T)est"), "(T)");
    assert_eq!(letter("\u{201C}T\u{201D}est"), "\u{201C}T\u{201D}");
    assert_eq!(letter("_T_est"), "_T_");
    assert_eq!(letter("\u{2013}Test"), "\u{2013}T");
    assert_eq!(letter("T(rail"), "T");
    assert_eq!(letter("T\u{2013}rail"), "T");
    assert_eq!(letter("\u{AB}\u{A0}T\u{A0}\u{BB}est"), "\u{AB}\u{A0}T");
    assert_eq!(letter("\u{10100}T\u{10100}est"), "\u{10100}T\u{10100}");
    assert_eq!(letter("T\u{2003}.est"), "T\u{2003}.");
    assert_eq!(letter("T.\u{2003}est"), "T.");
    assert_eq!(letter("T est"), "T");
    // A leading C0 control is the letter (WPT first-letter-c0.tentative).
    assert_eq!(letter("\u{B}Test"), "\u{B}");
    assert_eq!(letter("\u{19}Test"), "\u{19}");
    assert_eq!(letter(" \n Test"), " \n T");
    assert!(first_letter_end("(.)").is_none());
}

/// WPT `first-line-below-float`: a float before the text pushes the first
/// line below it; that line is still the first formatted line.
#[test]
fn first_line_below_a_float_takes_the_first_line_style() {
    let mut r = crate::Renderer::new();
    let d = r.load_html(r#"<style>body{margin:0}.c{width:100px;font:50px/50px monospace;color:rgb(255,0,0)}
        .c::first-line{color:rgb(0,128,0)}</style>
        <div class=c><div style="float:left;width:100px;height:50px"></div>
        xx
        </div>"#, 400.0);
    let list = build_display_list(&d.root, 400.0, 200.0);
    let runs: Vec<(String, f32, crate::types::Color)> = list.commands.iter().filter_map(|cmd| match cmd {
        PaintCmd::Text { text, y, color, .. } => Some((text.clone(), *y, *color)), _ => None,
    }).collect();
    let xx = runs.iter().find(|run| run.0.contains("xx")).unwrap_or_else(|| panic!("{runs:?}"));
    assert!(xx.1 >= 50.0, "below the float: {runs:?}");
    let mut lines = String::new();
    dump(&d.root, 0, &mut lines);
    assert_eq!(xx.2, crate::types::Color::rgb(0, 128, 0), "{runs:?}\n{lines}");
}

fn dump(node: &crate::types::WebCore, depth: usize, out: &mut String) {
    let l = &node.layout;
    out.push_str(&format!("{}{} {:?} x={} y={} w={} h={} lines={:?}\n", "  ".repeat(depth), node.tag,
        node.text.chars().take(12).collect::<String>(), l.content_rect.x, l.content_rect.y, l.content_rect.w,
        l.content_rect.h, l.line_cache.iter().map(|line| (line.text_start, line.text_length, line.y, line.width)).collect::<Vec<_>>()));
    for child in &node.children { dump(child, depth + 1, out); }
}

/// WPT `first-letter-001`: an absolutely positioned (shrink-to-fit) block
/// whose letter floats is as wide as the float plus the rest of its line;
/// the letter is not measured a second time as inline text.
#[test]
fn floated_first_letter_is_measured_once_for_shrink_to_fit() {
    let mut r = crate::Renderer::new();
    let d = r.load_html(r#"<style>body{margin:0}div{font:50px monospace;position:absolute;left:0;top:0}
        div::first-letter{color:rgb(0,128,0);background:rgb(0,128,0);float:left}</style>
        <div id=d>a<span>b</span></div>"#, 400.0);
    let div = d.get_element_by_id("d").unwrap();
    let mut out = String::new();
    dump(&d.root, 0, &mut out);
    let width = d.get_bounding_client_rect(div).map(|rect| rect.w).unwrap_or(0.0);
    // Two 50px monospace advances (0.6em each in most faces): letter + "b".
    fn find<'a>(node: &'a crate::types::WebCore, tag: &str) -> Option<&'a crate::types::WebCore> {
        if node.tag == tag { return Some(node); }
        node.children.iter().find_map(|child| find(child, tag))
    }
    let letter = find(&d.root, "::first-letter").map(|c| c.layout.content_rect.w).unwrap_or(0.0);
    assert!(letter > 0.0 && (width - 2.0 * letter).abs() < 1.5, "width {width} letter {letter}\n{out}");
}

/// WPT `first-letter-002`: a floated letter paints in its pseudo colour.
#[test]
fn floated_first_letter_paints_in_its_own_color() {
    let mut r = crate::Renderer::new();
    let d = r.load_html(r#"<style>body{margin:0}div{font:50px monospace;position:absolute;left:0;top:0}
        #d2::first-letter{color:rgb(0,128,0);background:rgb(0,0,255);float:left}</style>
        <div id=d2>a</div>"#, 400.0);
    let list = build_display_list(&d.root, 400.0, 200.0);
    let runs: Vec<(String, crate::types::Color)> = list.commands.iter().filter_map(|cmd| match cmd {
        PaintCmd::Text { text, color, .. } => Some((text.clone(), *color)), _ => None,
    }).collect();
    let mut out = String::new();
    dump(&d.root, 0, &mut out);
    for cmd in &list.commands {
        let text = format!("{cmd:?}");
        out.push_str(&text[..text.len().min(160)]);
        out.push('\n');
    }
    assert!(!runs.is_empty() && runs.iter().all(|run| run.1 == crate::types::Color::rgb(0, 128, 0)), "{runs:?}\n{out}");
}

/// WPT `first-letter-with-preceding-new-line`: under `white-space: pre` a
/// leading preserved newline ends the first formatted line before any
/// letter, so there is no first letter and the newline and spaces stay.
#[test]
fn a_preserved_newline_before_the_letter_means_no_first_letter() {
    let mut r = crate::Renderer::new();
    let d = r.load_html("<style>body{margin:0;font:20px/30px monospace}#s{white-space:pre}\
        #s::first-letter{color:rgb(0,128,0);border:1px solid blue}</style><div id=s>\n  The line.\n</div>", 400.0);
    let list = build_display_list(&d.root, 400.0, 200.0);
    let runs: Vec<(String, f32, f32, crate::types::Color)> = list.commands.iter().filter_map(|cmd| match cmd {
        PaintCmd::Text { text, x, y, color, .. } => Some((text.clone(), *x, *y, *color)), _ => None,
    }).collect();
    let mut out = String::new();
    dump(&d.root, 0, &mut out);
    assert!(runs.iter().all(|run| run.3 != crate::types::Color::rgb(0, 128, 0)), "{runs:?}\n{out}");
    let the = runs.iter().find(|run| run.0.contains("The")).unwrap_or_else(|| panic!("{runs:?}"));
    assert!(the.2 >= 29.0, "on the second line: {runs:?}\n{out}");
}

/// css-pseudo-4 §3.2 lets the UA take the letter from one element when
/// punctuation and letter are in different ones; WPT first-letter-with-span
/// and -with-quote (Chrome 156) style only the punctuation.
#[test]
fn punctuation_alone_in_its_own_element_is_the_whole_first_letter() {
    let mut r = crate::Renderer::new();
    let d = r.load_html(r#"<style>body{margin:0;font:20px monospace}p{margin:0}p::first-letter{color:rgb(255,0,0)}</style>
        <p id=a><span>"</span>abc"</p><p id=b><q>abc</q></p>"#, 400.0);
    let list = build_display_list(&d.root, 400.0, 200.0);
    let runs: Vec<(String, crate::types::Color)> = list.commands.iter().filter_map(|cmd| match cmd {
        PaintCmd::Text { text, color, .. } => Some((text.clone(), *color)), _ => None,
    }).collect();
    let red = crate::types::Color::rgb(255, 0, 0);
    for (text, color) in &runs {
        let punctuation_only = text.chars().all(|ch| !ch.is_alphanumeric());
        if text.starts_with('"') || text.starts_with('\u{201C}') {
            assert_eq!(*color, red, "{runs:?}");
        } else if !punctuation_only {
            assert_ne!(*color, red, "{text:?} {runs:?}");
        }
    }
    assert!(runs.iter().filter(|run| run.1 == red).count() == 2, "{runs:?}");
}

fn painted_texts(html: &str) -> Vec<(String, f32, crate::types::Color)> {
    let mut r = crate::Renderer::new();
    let d = r.load_html(html, 400.0);
    let list = build_display_list(&d.root, 400.0, 300.0);
    list.commands.iter().filter_map(|cmd| match cmd {
        PaintCmd::Text { text, x, color, .. } => Some((text.clone(), *x, *color)), _ => None,
    }).collect()
}

/// WPT `first-letter-capitalize-supplementary-char`: `capitalize` does not
/// restart a word at the run after a `::first-letter`, nor at a style
/// change mid-word (Chrome 156: `a<b>bc</b> d` reads "Abc D"), in paint.
#[test]
fn capitalize_continues_words_across_runs() {
    use crate::renderer::display_list_builder::capitalize_words_after;
    assert_eq!(capitalize_words_after("bc def", Some('\u{1D400}')), "bc Def");
    assert_eq!(capitalize_words_after("bc def", Some(' ')), "Bc Def");
    assert_eq!(capitalize_words_after("bc def", None), "Bc Def");
    let style = "<style>body{margin:0}div{font:20px monospace;text-transform:capitalize}</style>";
    let letter = painted_texts(&format!("{style}<style>div::first-letter{{color:rgb(0,128,0)}}</style><div>\u{1D400}bc def</div>"));
    let rest = letter.iter().find(|run| run.0.contains("ef")).unwrap_or_else(|| panic!("{letter:?}"));
    assert!(rest.0.starts_with("bc D") || rest.0 == "bc Def", "{letter:?}");
    let split = painted_texts(&format!("{style}<div>a<b>bc</b> d</div>"));
    assert!(split.iter().any(|run| run.0 == "bc"), "{split:?}");
    // Not yet checked: layout still measures the leading "a" of
    // `a<b>bc</b> d` lowercase (the run after it starts at the width of "a",
    // not "A"); see the ::first-line/::first-letter row in cssgaps.md.
}

/// WPT `first-letter-digraph`: under a Dutch content language (`nl`,
/// `nl-NL`, `nl-SR`) the `IJ`/`ij` digraph is the first letter; mixed case
/// and other languages take only the `I`.
#[test]
fn dutch_ij_digraph_is_one_first_letter() {
    use crate::layout::inline_layout::first_letter_end_in;
    fn letter(text: &str, dutch: bool) -> &str { &text[..first_letter_end_in(text, dutch).unwrap()] }
    assert_eq!(letter("IJsselmeer", true), "IJ");
    assert_eq!(letter("ijsselmeer", true), "ij");
    assert_eq!(letter("\u{201C}IJsselmeer\u{201D}", true), "\u{201C}IJ");
    assert_eq!(letter("Ijotalen", true), "I");
    assert_eq!(letter("IJsselmeer", false), "I");
    let green = crate::types::Color::rgb(0, 128, 0);
    let runs = painted_texts(r#"<style>p{margin:0;font:20px monospace} p::first-letter{color:rgb(0,128,0)}</style>
        <div lang="nl"><p>IJssel</p><p>ijssel</p><p>Ijotalen</p></div><div lang="en"><p lang="nl-SR">IJssel</p>
        <p>IJssel</p></div>"#);
    let letters: Vec<_> = runs.iter().filter(|run| run.2 == green).map(|run| run.0.as_str()).collect();
    assert_eq!(letters, ["IJ", "ij", "I", "IJ", "I"], "{runs:?}");
}

/// WPT `first-letter-and-whitespace`: a floated first letter takes no part
/// in white space collapsing, so the space after it collapses into the one
/// before it and the next text starts at the float's edge, as with a
/// floated span.
#[test]
fn spaces_around_a_floated_first_letter_collapse() {
    let style = "<style>body{margin:0;font:20px monospace}div::first-letter{float:left}</style>";
    let x_of_second_a = |html: &str| painted_texts(html).into_iter()
        .filter(|run| run.0.trim() == "A").map(|run| run.1).fold(f32::MIN, f32::max);
    let html = format!("{style}<div> <!---->A<!----> <!---->A</div>");
    let runs = painted_texts(&html);
    assert!(runs.iter().all(|run| !run.0.starts_with(' ')), "{runs:?}");
    let letter = x_of_second_a(&html);
    let span = x_of_second_a(r#"<style>body{margin:0;font:20px monospace}</style><div><span style="float:left">A</span>A</div>"#);
    assert!(span > 5.0 && (letter - span).abs() < 0.5, "{letter} {span}");
}

/// WPT `first-letter-and-whitespace` (`t5`/`t6` after the class change): an
/// inline letter whose leading white space sits in an earlier text node
/// (`<div>  <!---->AAB</div>`) is followed directly by the rest of its text,
/// as without the pseudo ("AAB", not "A AB"). A colour-only letter is a
/// styled run, not a box (`CssLength::Zero` margins were taken for set
/// ones); a letter with a background is a box placed after the leading
/// white space, which then collapses at the line start.
#[test]
fn an_inline_letter_after_a_white_space_text_node_is_not_followed_by_a_gap() {
    let mut failures = Vec::new();
    for (letter_rule, boxed) in [("color:rgb(0,128,0)", false), ("background:rgb(255,255,255)", true),
        ("opacity:.5", true)] {
        let style = format!("<style>body{{margin:0;font:20px monospace}}div::first-letter{{{letter_rule}}}</style>");
        for body in ["<div>  <!---->AAB<!----> <!---->B</div>", "<div> <!---->AAB B</div>",
            "<div>  <!---->AAB<!----> B</div>", "<div><span></span>  AAB B</div>"] {
            let html = format!("{style}{body}");
            let mut r = crate::Renderer::new();
            let d = r.load_html(&html, 400.0);
            let div = &d.root.children[1].children[0];
            let letter_style = div.style.first_letter_style.as_deref().expect("letter style");
            assert_eq!(crate::css::cascade::first_letter_needs_box(letter_style), boxed, "{letter_rule}");
            let runs = painted_texts(&html);
            let letter = runs.iter().find(|run| run.0.trim() == "A");
            let rest = runs.iter().find(|run| run.0.starts_with("AB"));
            let ok = letter.zip(rest).is_some_and(|(letter, rest)| letter.1.abs() < 0.5 && (rest.1 - 12.0).abs() < 0.5);
            if !ok { failures.push(format!("{letter_rule} {body}: {runs:?}")); }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// WPT `first-letter-opacity-float-001`: a block whose text is followed by
/// a block child still floats its first letter, in the anonymous block that
/// holds the first line, and the letter keeps its own box (opacity).
#[test]
fn a_floated_first_letter_works_before_block_children() {
    let runs = painted_texts(r#"<style>body{margin:0;font:20px monospace}
        #one::first-letter{float:left;color:rgb(0,128,0);opacity:.5}</style><div id=one>PASS<div>x</div></div>"#);
    let green = crate::types::Color::rgb(0, 128, 0);
    let letters: Vec<_> = runs.iter().filter(|run| run.2 == green).map(|run| run.0.as_str()).collect();
    assert_eq!(letters, ["P"], "{runs:?}");
    assert!(runs.iter().any(|run| run.0 == "ASS" && run.1 > 5.0), "{runs:?}");
    let mut r = crate::Renderer::new();
    let d = r.load_html(r#"<style>body{margin:0;font:20px monospace}
        #one::first-letter{float:left;opacity:.5}</style><div id=one>PASS<div>x</div></div>"#, 400.0);
    let list = build_display_list(&d.root, 400.0, 300.0);
    let opacity = list.commands.iter().position(|cmd| matches!(cmd, PaintCmd::PushOpacity { .. }));
    let letter = list.commands.iter().position(|cmd| matches!(cmd, PaintCmd::Text { text, .. } if text == "P"));
    assert!(opacity.is_some_and(|at| letter.is_some_and(|letter| at < letter)), "{:?}", list.commands);
}

/// WPT CSS2 `before-first-letter-selector-001`: a letter taken from
/// `::before` content inherits from the `::before`, so it keeps its colour.
#[test]
fn a_first_letter_in_before_content_inherits_from_the_before() {
    let runs = painted_texts(r#"<style>div::before{content:"Filler Text";color:rgb(0,128,0)}
        div::first-letter{font-size:40px}</style><div></div>"#);
    let letter = runs.iter().find(|run| run.0 == "F").unwrap_or_else(|| panic!("{runs:?}"));
    assert_eq!(letter.2, crate::types::Color::rgb(0, 128, 0), "{runs:?}");
}

/// WPT `first-letter-exclude-block-child-marker`: an inside `::marker`, of
/// the item or of its list-item child, is not the first letter.
#[test]
fn first_letter_skips_inside_markers() {
    let runs = painted_texts(r#"<style>li,span{list-style-position:inside} li::first-letter{color:rgb(0,128,0)}
        span{display:list-item;list-style-type:'marker '}</style><ol><li><span>item</span>after</li></ol>"#);
    let green: Vec<_> = runs.iter().filter(|run| run.2 == crate::types::Color::rgb(0, 128, 0)).collect();
    assert_eq!(green.iter().map(|run| run.0.as_str()).collect::<Vec<_>>(), ["i"], "{runs:?}");
}

/// WPT `first-line-opacity-001`: `opacity` applies to `::first-line`.
#[test]
fn first_line_opacity_fades_the_first_line() {
    let runs = painted_texts("<style>p::first-line{opacity:0}</style><p>First<br>Second</p>");
    let first = runs.iter().find(|run| run.0.contains("First")).unwrap_or_else(|| panic!("{runs:?}"));
    let second = runs.iter().find(|run| run.0.contains("Second")).unwrap_or_else(|| panic!("{runs:?}"));
    assert_eq!(first.2.a, 0, "{runs:?}");
    assert_eq!(second.2.a, 255, "{runs:?}");
}

/// css-pseudo-4 §2.4: a letter handed to the first block child paints in the
/// `::first-letter` colour, not only its size (WPT
/// `first-letter-exclude-block-child-marker`).
#[test]
fn a_propagated_first_letter_paints_in_its_colour() {
    let runs = painted_texts(r#"<style>section::first-letter{color:rgb(0,128,0)}</style>
        <section><div>item</div>after</section>"#);
    let green: Vec<_> = runs.iter().filter(|run| run.2 == crate::types::Color::rgb(0, 128, 0)).collect();
    assert_eq!(green.iter().map(|run| run.0.as_str()).collect::<Vec<_>>(), ["i"], "{runs:?}");
}

fn find_tag<'a>(node: &'a crate::types::WebCore, tag: &str) -> Option<&'a crate::types::WebCore> {
    if node.tag == tag { return Some(node); }
    node.children.iter().find_map(|child| find_tag(child, tag))
}

/// WPT `first-line-with-inline-block`: a collapsible space right after an
/// atomic inline is not collapsed with the space before it (css-text-3
/// §4.1.1: the atomic is not white space). The flat text has no byte for the
/// atomic, so caret positions and paint used to drop that space.
#[test]
fn a_space_after_an_atomic_inline_is_kept_in_carets_and_paint() {
    let html = r#"<style>body{margin:0}div{font:20px monospace}span{display:inline-block;width:30px;height:10px}</style>
        <div>xx <span></span> yy</div>"#;
    let mut r = crate::Renderer::new();
    let d = r.load_html(html, 400.0);
    let div = find_tag(&d.root, "div").expect("div");
    let flat = crate::layout::inline_layout::collect_flat_text(div);
    assert_eq!(flat, "xx  yy");
    let line = &div.layout.line_cache[0];
    let caret = |byte: usize| line.char_x[byte - line.text_start];
    // Monospace: a space is one character advance; the atomic sits between
    // bytes 2 and 3 (`caret(3)` is after it).
    let space = caret(1) - caret(0);
    assert!(space > 1.0, "{:?}", line.char_x);
    assert!((caret(3) - caret(2) - space - 30.0).abs() < 0.5, "{:?}", line.char_x);
    assert!((caret(4) - caret(3) - space).abs() < 0.5, "space after the atomic: {:?}", line.char_x);
    let list = build_display_list(&d.root, 400.0, 300.0);
    let yy = list.commands.iter().find_map(|cmd| match cmd {
        PaintCmd::Text { text, x, .. } if text.contains("yy") => Some((text.clone(), *x)), _ => None,
    }).expect("yy painted");
    let ink = yy.1 + if yy.0.starts_with(' ') { space } else { 0.0 };
    let xx = list.commands.iter().find_map(|cmd| match cmd {
        PaintCmd::Text { text, x, .. } if text.contains("xx") => Some(*x), _ => None,
    }).expect("xx painted");
    // "xx", a space, the 30px atomic, a space.
    let expected = xx + 3.0 * space + 30.0 + space;
    assert!((ink - expected).abs() < 1.0, "yy ink at {ink}, expected {expected}: {yy:?}");
}

/// css-text-3 §2.1: carets of a later run follow the transformed text, as
/// layout measured it and paint draws it (`a<b>bc</b> d` under `uppercase`
/// paints "BC" one "A" in, not one "a" in).
#[test]
fn text_transform_carets_follow_the_transformed_text_across_runs() {
    let style = "<style>body{margin:0}div{font:20px serif}</style>";
    let bc_x = |html: &str, needle: &str| painted_texts(&format!("{style}{html}")).iter()
        .find(|run| run.0.trim() == needle).map(|run| run.1).unwrap_or_else(|| panic!("{needle} in {html}"));
    for (transform, source, expected) in [
        ("uppercase", "a<b>bc</b> d", "A<b>BC</b> D"),
        ("capitalize", "ab<b>cd</b> d", "Ab<b>cd</b> D"),
        ("lowercase", "AB<b>CD</b> D", "ab<b>cd</b> d"),
    ] {
        let needle = if transform == "uppercase" { "BC" } else { "cd" };
        let actual = bc_x(&format!("<div style=text-transform:{transform}>{source}</div>"), needle);
        let reference = bc_x(&format!("<div>{expected}</div>"), needle);
        assert!((actual - reference).abs() < 0.5, "{transform}: {actual} vs {reference}");
    }
}

/// WPT `first-letter-c0.tentative`: a leading U+000B is the first letter
/// and keeps its visible width, as the same character in a span does.
#[test]
fn a_vertical_tab_first_letter_keeps_its_width() {
    let style = "<style>body{margin:0}div{font-size:36px}div.l::first-letter,span{color:green;background:yellow}</style>";
    let test_x = |html: &str| painted_texts(&format!("{style}{html}")).iter()
        .find(|run| run.0.contains("Test")).map(|run| run.1).unwrap_or_else(|| panic!("{html}"));
    let reference = test_x("<div><span>\u{b}</span>Test</div>");
    let actual = test_x("<div class=l>\u{b}Test</div>");
    let dump = |html: &str| {
        let mut r = crate::Renderer::new();
        let d = r.load_html(&format!("{style}{html}"), 400.0);
        let div = find_tag(&d.root, "div").expect("div");
        let line = &div.layout.line_cache[0];
        let list = build_display_list(&d.root, 400.0, 300.0);
        let texts: Vec<_> = list.commands.iter().filter_map(|cmd| match cmd {
            PaintCmd::Text { text, x, .. } => Some((text.clone(), *x)), _ => None }).collect();
        format!("flat={:?} line=({}, {}, w={}) char_x={:?} runs={:?} texts={texts:?}",
            crate::layout::inline_layout::collect_flat_text(div), line.text_start, line.text_length, line.width,
            line.char_x, div.layout.inline_runs.iter().map(|run| (run.text_offset, run.length)).collect::<Vec<_>>())
    };
    assert!(reference > 1.0, "{reference}");
    assert!((actual - reference).abs() < 0.5, "{actual} vs {reference}\nref {}\ntest {}",
        dump("<div><span>\u{b}</span>Test</div>"), dump("<div class=l>\u{b}Test</div>"));
}

/// WPT `first-line-font-relative-units-001`: an inline box that starts on the
/// first line inherits the `::first-line` font size, so its own `em` border
/// is 10px under a 10px first line in a 100px paragraph, in layout (the text
/// after it) and in the published edges paint reads. A box that sets its own
/// font size, and a box that starts on a later line, keep their own `em`.
#[test]
fn first_line_inline_boxes_resolve_em_edges_against_the_first_line_font() {
    let mut r = crate::Renderer::new();
    let d = r.load_html(r#"<style>body{margin:0}p{margin:0;font:100px/1 sans-serif;width:2000px}
        p::first-line{font-size:10px}span{border-left:solid 1em green;padding-left:.5em}</style>
        <p id=a><span id=first>ab<br>cd</span></p>
        <p id=b><span id=own style="font-size:20px">ab</span></p>
        <p id=c>ab<br><span id=late>cd</span></p>"#, 2100.0);
    let layout = |id: &str| &d.get_node(d.get_element_by_id(id).unwrap()).unwrap().layout;
    let first = layout("first");
    assert_eq!((first.resolved_border_left, first.resolved_pad_left), (10.0, 5.0));
    assert_eq!(first.box_fragments.first().map(|fragment| fragment.x), Some(15.0),
        "the first line's content follows the 10px border and 5px padding");
    let own = layout("own");
    assert_eq!((own.resolved_border_left, own.resolved_pad_left), (20.0, 10.0));
    let late = layout("late");
    assert_eq!((late.resolved_border_left, late.resolved_pad_left), (100.0, 50.0));
}

/// CSS2 `first-line-pseudo-012`: `vertical-align` applies to `::first-line`,
/// the box wrapping the first line's content, so that content rises over
/// the block's strut. Chrome 156 (and the test's reference): a 50px/1 line
/// raised by 0.8em is 90px tall with its text at the top; later lines keep
/// the baseline.
#[test]
fn first_line_vertical_align_raises_the_first_lines_content() {
    let lines = |rule: &str| {
        let html = format!("<style>body{{margin:0}}p{{margin:0;font:50px/1 monospace}}{rule}</style><p>X<br>Y<br>Z</p>");
        let mut r = crate::Renderer::new();
        let d = r.load_html(&html, 400.0);
        let p = &d.root.children[1].children[0];
        let lines: Vec<(f32, f32)> = p.layout.line_cache.iter().map(|line| (line.y, line.height)).collect();
        let list = build_display_list(&d.root, 400.0, 300.0);
        let text_y = |want: &str| list.commands.iter().find_map(|cmd| match cmd {
            PaintCmd::Text { text, y, .. } if text == want => Some(*y), _ => None }).unwrap_or(f32::NAN);
        (lines, text_y("X"), text_y("Y"))
    };
    let (plain, plain_x, plain_y) = lines("");
    assert!((plain[0].1 - 50.0).abs() < 0.5, "{plain:?}");
    let (raised, x, y) = lines("p::first-line{vertical-align:0.8em}");
    assert!((raised[0].1 - 90.0).abs() < 0.5 && (raised[1].0 - raised[0].0 - 90.0).abs() < 0.5, "{raised:?}");
    // The first line's text stays at its top; the second line moves down.
    assert!((x - plain_x).abs() < 0.5 && (y - plain_y - 40.0).abs() < 0.5, "{x} {plain_x} {y} {plain_y}");
    // A negative length lowers it: the line grows above the baseline instead.
    let (lowered, x, _) = lines("p::first-line{vertical-align:-10px}");
    assert!((lowered[0].1 - 60.0).abs() < 0.5 && (x - plain_x - 10.0).abs() < 0.5, "{lowered:?} {x} {plain_x}");
    // Later lines and a first line without the rule are untouched.
    assert!((raised[2].1 - 50.0).abs() < 0.5, "{raised:?}");
    // The first-line background stays behind the raised text: the text keeps
    // the line's baseline, so the box sits where it does without the raise.
    let background = |rule: &str| {
        let html = format!("<style>body{{margin:0}}p{{margin:0;font:50px/1 monospace}}{rule}</style><p>X<br>Y</p>");
        let mut r = crate::Renderer::new();
        let d = r.load_html(&html, 400.0);
        let list = build_display_list(&d.root, 400.0, 300.0);
        list.commands.iter().find_map(|cmd| match cmd {
            PaintCmd::FillRect { rect, color, .. } if *color == crate::types::Color::rgb(0, 0, 255) => Some(*rect),
            _ => None,
        }).unwrap_or_else(|| panic!("no first-line background for {rule}"))
    };
    let flat = background("p::first-line{background:rgb(0,0,255)}");
    let lifted = background("p::first-line{background:rgb(0,0,255);vertical-align:0.8em}");
    assert!((flat.y - lifted.y).abs() < 0.5 && (flat.h - lifted.h).abs() < 0.5, "{flat:?} {lifted:?}");
}
