//! `text-underline-position: under` in horizontal text (css-text-decor-4
//! §2.7). Blink places it at the em box's bottom: the primary font's OS/2
//! typo descent normalised against typo ascent + descent, floored, plus one
//! pixel. Expected offsets (underline top minus baseline) are Chrome 154's at
//! 12/16/20/32/48px.

use tiny_skia::Pixmap;

fn first_row(pixels: &Pixmap, wanted: impl Fn(u8, u8, u8) -> bool) -> Option<u32> {
    (0..pixels.height()).find(|&y| (0..pixels.width()).any(|x| {
        let p = pixels.pixel(x, y).unwrap().demultiply();
        p.alpha() > 200 && wanted(p.red(), p.green(), p.blue())
    }))
}

/// Underline top minus the alphabetic baseline, in device pixels.
fn under_offset(family: &str, size: u32, extra: &str, scale: f32) -> i32 {
    let mut renderer = crate::renderer::Renderer::new();
    let mut doc = renderer.load_html_vp(&format!(r#"<style>body{{margin:0;background:white}}
        p{{margin:0;font:{size}px/{line}px {family};color:white;
        text-decoration:underline red solid 1px;text-decoration-skip-ink:none;
        text-underline-position:under;{extra}}}
        i{{display:inline-block;width:4px;height:1px;background:blue}}</style>
        <p>Hxg<i></i></p>"#, line = size * 2), 300.0, 120.0);
    let mut pixels = Pixmap::new((300.0 * scale) as u32, (120.0 * scale) as u32).unwrap();
    renderer.render(&mut doc, &mut pixels, scale);
    // The marker's bottom edge sits on the baseline.
    let marker = first_row(&pixels, |r, g, b| b > 200 && r < 80 && g < 80).expect("marker");
    let baseline = marker as f32 + scale;
    let under = first_row(&pixels, |r, g, b| r > 200 && g < 80 && b < 80).expect("underline");
    (under as f32 - baseline).round() as i32
}

#[test]
fn under_underline_sits_below_the_em_box_from_font_metrics() {
    for (family, chrome) in [
        ("Arial", [3, 4, 5, 8, 11]),
        ("Georgia", [3, 4, 5, 8, 11]),
        ("Times", [4, 5, 6, 9, 13]),
        ("Helvetica", [3, 3, 4, 6, 9]),
        ("Menlo", [3, 4, 5, 8, 12]),
    ] {
        for (size, expected) in [12, 16, 20, 32, 48].into_iter().zip(chrome) {
            assert_eq!(under_offset(family, size, "", 1.0), expected, "{family} {size}px");
        }
    }
}

#[test]
fn under_underline_adds_offset_but_not_the_auto_gap() {
    // `text-underline-offset` adds to the em-box position; `auto` adds nothing.
    assert_eq!(under_offset("Arial", 20, "text-underline-offset:auto", 1.0), 5);
    assert_eq!(under_offset("Arial", 20, "text-underline-offset:3px", 1.0), 8);
    // Chrome 154 at DPR 2 (`--force-device-scale-factor=2`): the floor and
    // the one-pixel gap are in device pixels, floor(40 * 431/1922) + 1.
    assert_eq!(under_offset("Arial", 20, "", 2.0), 9);
    assert_eq!(under_offset("Arial", 20, "text-underline-offset:3px", 2.0), 15);
    assert_eq!(under_offset("Arial", 13, "", 1.0), 3);
    assert_eq!(under_offset("Arial", 13, "", 2.0), 6);
    assert_eq!(under_offset("Times", 20, "", 2.0), 11);
}

/// css-text-decor-4 §2.6 `text-decoration-skip-spaces: start end` (the
/// initial value): preserved spaces and other spacers at a line's start and
/// end take no underline (WPT `text-decoration-skip-spaces-001`..`-004`).
#[test]
fn underlines_skip_spacers_at_line_edges() {
    let red_span = |html: &str| {
        let mut renderer = crate::renderer::Renderer::new();
        let mut doc = renderer.load_html_vp(&format!("<style>body{{margin:0;background:white}}\
            div{{font:20px/40px monospace;color:white;text-decoration:underline red;text-decoration-skip-ink:none}}\
            </style>{html}"), 400.0, 100.0);
        let mut pixels = Pixmap::new(400, 100).unwrap();
        renderer.render(&mut doc, &mut pixels, 1.0);
        let xs: Vec<u32> = (0..400).filter(|&x| (0..100).any(|y| {
            let p = pixels.pixel(x, y).unwrap().demultiply();
            p.alpha() > 200 && p.red() > 200 && p.green() < 80
        })).collect();
        (*xs.first().expect("underline"), *xs.last().unwrap())
    };
    let plain = red_span("<div>ABCDEF</div>");
    for white_space in ["pre", "pre-wrap", "break-spaces"] {
        let spaced = red_span(&format!("<div style='white-space:{white_space}'>    ABCDEF    </div>"));
        let width = plain.1 - plain.0;
        assert!((spaced.1 - spaced.0).abs_diff(width) <= 1 && spaced.0 > plain.0 + 30,
            "{white_space}: underline {spaced:?}, unspaced {plain:?}");
    }
    let spacers = red_span("<div>&#x2003;&#x3000;&nbsp;ABCDEF&nbsp;&#x2003;</div>");
    assert!((spacers.1 - spacers.0).abs_diff(plain.1 - plain.0) <= 1, "spacers: {spacers:?}, unspaced {plain:?}");
}

/// css-color-4 §4.4: a `currentcolor` text shadow computes to the keyword
/// and inherits as such, so an inheriting element shadows in its own color
/// (WPT css-text-decor `text-shadow/currentcolor`).
#[test]
fn inherited_currentcolor_text_shadow_takes_the_inheriting_color() {
    use crate::renderer::display_list::PaintCmd;
    let mut renderer = crate::renderer::Renderer::new();
    let doc = renderer.load_html("<style>body{color:red;text-shadow:0 0 2px currentcolor}\
        p{text-shadow:inherit;color:rgb(0,128,0)}</style><p>shadow</p>", 300.0);
    let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 300.0, 300.0);
    let colors: Vec<_> = list.commands.iter().filter_map(|command| match command {
        PaintCmd::TextShadow { color, .. } => Some(*color), _ => None }).collect();
    assert!(!colors.is_empty() && colors.iter().all(|c| (c.r, c.g, c.b) == (0, 128, 0)), "{colors:?}");
}

/// css-text-decor-3 §4: a sharp text shadow shadows the underline too (WPT
/// `text-shadow/standards-decor-noblur`).
#[test]
fn sharp_text_shadows_shadow_the_underline() {
    let mut renderer = crate::renderer::Renderer::new();
    let mut doc = renderer.load_html_vp("<style>body{margin:0;background:white}\
        div{font:20px/40px monospace;color:white;text-decoration:underline white;text-decoration-skip-ink:none;\
        text-shadow:rgb(255,0,0) 0 6px}</style><div>ABCDEF</div>", 300.0, 100.0);
    let mut pixels = Pixmap::new(300, 100).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    // The white underline hides nothing; a red line row 6px below it shows.
    let red_rows: Vec<u32> = (0..100).filter(|&y| (0..300).filter(|&x| {
        let p = pixels.pixel(x, y).unwrap().demultiply();
        p.red() > 200 && p.green() < 80
    }).count() > 60).collect();
    assert!(!red_rows.is_empty(), "no shadowed underline");
}

#[test]
fn sharp_text_shadows_shadow_the_sideways_underline() {
    // CSS Text Decoration 3 §4 casts a shadow from the underline as well as the text.
    let mut renderer = crate::renderer::Renderer::new();
    for mode in ["sideways-lr", "sideways-rl"] {
        let mut render = |decoration| {
            let html = format!(r#"<!doctype html><style>body{{margin:0;background:white}}
                div{{position:absolute;inset:8px auto auto 80px;writing-mode:{mode};font:20px/1 monospace;
                color:white;text-shadow:8px 4px red;text-decoration-skip-ink:none;text-underline-offset:12px;
                text-decoration:{decoration}}}</style><div>AB CDEF</div>"#);
            let mut doc = renderer.load_html_vp(&html, 200.0, 140.0);
            let mut pixels = Pixmap::new(200, 140).unwrap();
            renderer.render(&mut doc, &mut pixels, 1.0);
            pixels
        };
        let glyphs = render("none");
        let underlined = render("underline 3px white");
        let red = |pixel: &tiny_skia::PremultipliedColorU8| {
            let color = pixel.demultiply();
            color.red() > 200 && color.green() < 80 && color.blue() < 80
        };
        let new_shadow = underlined.pixels().iter().zip(glyphs.pixels())
            .filter(|(after, before)| red(after) && !red(before)).count();
        assert!(new_shadow > 60, "{mode} underline shadow adds {new_shadow} pixels");
    }
}

/// Columns of red ink in a 400×200 render at scale 1.
fn red_columns(html: &str) -> Vec<u32> {
    let mut renderer = crate::renderer::Renderer::new();
    let mut doc = renderer.load_html_vp(&format!("<style>body{{margin:0;background:white}}</style>{html}"), 400.0, 200.0);
    let mut pixels = Pixmap::new(400, 200).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    (0..400).filter(|&x| (0..200).any(|y| {
        let p = pixels.pixel(x, y).unwrap().demultiply();
        p.alpha() > 200 && p.red() > 200 && p.green() < 80 && p.blue() < 80
    })).collect()
}

/// css-text-decor-4 §2.7: in a vertical typographic mode `text-underline-
/// offset` pushes the underline away from the text on its under side (the
/// left for `vertical-lr`), even beyond the run's own box (WPT
/// `text-underline-offset-vertical-001`: 5em).
#[test]
fn a_vertical_underline_offset_reaches_beyond_the_run() {
    let span = |offset: &str| red_columns(&format!("<div style='font:20px/1 monospace'>left<span id=s style='writing-mode:vertical-lr;\
        margin-left:100px;color:white;text-decoration:underline red;text-decoration-skip-ink:none;{offset}'>XXXXX</span></div>"));
    let plain = span("");
    let (first, last) = (*plain.first().expect("underline"), *plain.last().unwrap());
    assert!(last - first <= 2 && first > 140 && first < 150, "the underline stands left of the span: {plain:?}");
    let pushed = span("text-underline-offset:100px");
    let (pushed_first, pushed_last) = (*pushed.first().expect("pushed underline"), *pushed.last().unwrap());
    assert!(pushed_last - pushed_first <= 2 && (first - pushed_first).abs_diff(100) <= 1,
        "pushed 100px further left: {pushed:?} from {plain:?}");
}

/// css-text-decor-4 §2.3: `text-underline-position: auto` in vertical
/// Japanese text puts the underline on the right (over) side, as Chrome
/// 156 and Firefox do (WPT `text-underline-position-vertical-ja`); other
/// languages keep the left.
#[test]
fn auto_vertical_underlines_follow_the_content_language() {
    let columns = |lang: &str| {
        let mut renderer = crate::renderer::Renderer::new();
        let mut doc = renderer.load_html_vp(&format!("<style>body{{margin:0;background:white}}</style>\
            <div lang={lang} style='writing-mode:vertical-rl;font:20px/1 sans-serif;color:white;height:150px;margin-left:100px;\
            text-decoration:underline red;text-decoration-skip-ink:none'>国国国</div>"), 400.0, 200.0);
        let mut pixels = Pixmap::new(400, 200).unwrap();
        renderer.render(&mut doc, &mut pixels, 1.0);
        let xs: Vec<u32> = (0..400).filter(|&x| (0..200).any(|y| {
            let p = pixels.pixel(x, y).unwrap().demultiply();
            p.alpha() > 200 && p.red() > 200 && p.green() < 80 && p.blue() < 80
        })).collect();
        (*xs.first().expect("underline"), *xs.last().unwrap())
    };
    let english = columns("en");
    let japanese = columns("ja");
    let chinese = columns("zh");
    let korean = columns("ko");
    assert!(english.0 < 100 && english == chinese, "left of the 100..120 column: en {english:?} zh {chinese:?}");
    assert!(japanese.0 >= 118, "right of it for Japanese: {japanese:?}");
    // WPT `text-underline-position-auto-001`: Korean on the right too.
    assert!(korean.0 >= 118, "right of it for Korean: {korean:?}");
}

/// Probe (ignored): `WC_SHAPE_PROBE=<text>` prints cosmic-text's layout runs
/// for the text at 32px serif: each run's `line_w` and its glyphs' byte
/// ranges, x and advance, to see what a decoration's extent covers.
#[test]
#[ignore]
fn probe_shaped_run_extents() {
    let Ok(text) = std::env::var("WC_SHAPE_PROBE") else { return };
    let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
    let metrics = cosmic_text::Metrics::new(32.0, 40.0);
    let mut buffer = cosmic_text::Buffer::new(&mut fonts, metrics);
    let attrs = cosmic_text::Attrs::new().family(cosmic_text::Family::Serif);
    buffer.set_size(None, None);
    buffer.set_wrap(cosmic_text::Wrap::None);
    buffer.set_text(&text, &attrs, cosmic_text::Shaping::Advanced, None);
    buffer.shape_until_scroll(&mut fonts, false);
    for run in buffer.layout_runs() {
        println!("run line_w={} rtl={} line_i={}", run.line_w, run.rtl, run.line_i);
        for glyph in run.glyphs {
            println!("  {}..{} x={:.1} w={:.1} {:?}", glyph.start, glyph.end, glyph.x, glyph.w, &text[glyph.start..glyph.end]);
        }
    }
}

/// css-text-decor-3 §2.1: an underline spans the decorated box's white
/// space too. A right-to-left run that starts (logically) with a space has
/// that space at its right end, and the underline reaches it as it does
/// for left-to-right text (WPT `text-decoration-inset-011`, whose reference
/// underlines ` خَلقَ … إِذ ` after an undecorated `صِف`).
#[test]
fn an_rtl_run_keeps_its_leading_space_underlined() {
    let columns = |dir: &str, text: &str| red_columns(&format!("<div dir={dir} style='font:20px/1 monospace;width:300px'>\
        XX<u style='color:white;text-decoration-color:red;text-decoration-skip-ink:none'>{text}</u>XX</div>"));
    let ltr = columns("ltr", " abc");
    let rtl = columns("rtl", " \u{5d0}\u{5d1}\u{5d2}");
    let bare = columns("rtl", "\u{5d0}\u{5d1}\u{5d2}");
    let span = |columns: &[u32]| columns.last().zip(columns.first()).map_or(0, |(last, first)| last - first + 1);
    // Four monospace cells (the space included), about 48px.
    assert!(span(&ltr) >= 44, "ltr underline {ltr:?}");
    // The space (a 12px cell) adds to the bare letters' underline, unbroken.
    assert!(span(&rtl) >= span(&bare) + 10 && rtl.windows(2).all(|pair| pair[1] == pair[0] + 1),
        "rtl underline {rtl:?} vs bare {bare:?}");
}
