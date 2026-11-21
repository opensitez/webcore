//! text r2 (2026-11-19): css-text-4 §8 `text-spacing-trim` over WPT's Noto
//! CJK `halt` subset, loaded as a data: URL so the result does not depend
//! on installed fonts (skipped when the WPT checkout is missing).

use crate::Renderer;

fn wpt_font(file: &str) -> Option<String> {
    use base64::Engine;
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt/fonts").join(file);
    let Ok(font) = std::fs::read(&path) else {
        eprintln!("{} is missing; skipping", path.display());
        return None;
    };
    Some(format!("data:font/otf;base64,{}", base64::engine::general_purpose::STANDARD.encode(&font)))
}

fn halt_widths(bodies: &[&str]) -> Option<Vec<f32>> {
    let url = wpt_font("noto/cjk/NotoSansCJKjp-Regular-subset-halt.otf")?;
    let html = format!("<!doctype html><meta charset=utf-8><style>body{{margin:0}}\
        @font-face {{ font-family: halt-font; src: url({url}); }}\
        div{{font:20px halt-font;width:max-content;white-space:nowrap}}</style><body lang=ja>{}",
        bodies.iter().enumerate().map(|(i, body)| format!("<div id=d{i}>{body}</div>")).collect::<String>());
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(&html, 800.0);
    super::harness::finish_pending_document_fonts(&mut renderer, &mut doc, 800.0);
    Some((0..bodies.len()).map(|i| doc.query_selector(&format!("#d{i}"))
        .and_then(|id| doc.get_node(id)).unwrap().layout.content_rect.w).collect())
}

/// Chrome 157 with the subset: every fullwidth bracket pair of WPT
/// css-ruby `ruby-overhang-spaces-text-spacing-trim-002` trims beside
/// U+3000, `あX　あ　Yあ` = 120px (7 × 20 − 2 × 10).
#[test]
fn every_fullwidth_bracket_trims_beside_an_ideographic_space() {
    let pairs = ["）（", "」「", "』『", "】【", "〗〖", "〕〔", "〉〈", "》《", "〙〘", "〛〚", "〞〝", "〟〝",
        "］［", "｝｛", "｠｟"];
    let bodies: Vec<String> = pairs.iter().map(|pair| {
        let mut chars = pair.chars();
        let (close, open) = (chars.next().unwrap(), chars.next().unwrap());
        format!("あ{close}\u{3000}あ\u{3000}{open}あ")
    }).collect();
    let refs: Vec<&str> = bodies.iter().map(String::as_str).collect();
    let Some(widths) = halt_widths(&refs) else { return };
    for (pair, width) in pairs.iter().zip(&widths) {
        assert!((width - 120.0).abs() < 0.5, "{pair}: {width}");
    }
}

fn widths(css: &str, bodies: &[&str]) -> Vec<f32> {
    let mut renderer = Renderer::new();
    let html = format!("<!doctype html><meta charset=utf-8><style>body{{margin:0}}\
        div{{font:20px monospace;width:max-content}}{css}</style>{}",
        bodies.iter().enumerate().map(|(i, body)| format!("<div id=d{i}>{body}</div>")).collect::<String>());
    let doc = renderer.load_html(&html, 800.0);
    (0..bodies.len()).map(|i| doc.query_selector(&format!("#d{i}"))
        .and_then(|id| doc.get_node(id)).unwrap().layout.content_rect.w).collect()
}

/// css-text-3 §4.1.3: a collapsible space before a forced break is removed,
/// also when the break is a `pre-line` newline or a generated `\A` inside an
/// inline box that opens after the space, so it adds no max-content width
/// (WPT `white-space-intrinsic-size-024`/`-025`).
#[test]
fn a_space_before_a_forced_break_in_a_following_inline_takes_no_max_content_width() {
    let w = widths("span.p{white-space:pre-line}span.g::before{content:'\\A';white-space:pre-line}",
        &["X", "X <span class=p>\nX</span>", "X <span class=g>X</span>",
            "<span style=white-space:pre>X </span><span class=p>\nX</span>",
            "<span style=white-space:pre-wrap>X </span><span class=p>\nX</span>",
            "<span style=white-space:break-spaces>X </span><span class=p>\nX</span>"]);
    assert!((w[1] - w[0]).abs() < 0.01, "pre-line newline: {} vs {}", w[1], w[0]);
    assert!((w[2] - w[0]).abs() < 0.01, "generated \\A: {} vs {}", w[2], w[0]);
    // Preserved spaces are not collapsible: they keep their advance before
    // the break (`pre-wrap`'s hangs only conditionally, so it counts too).
    for (i, mode) in [(3, "pre"), (4, "pre-wrap"), (5, "break-spaces")] {
        assert!((w[i] - 2.0 * w[0]).abs() < 0.01, "{mode} space kept: {} vs {}", w[i], 2.0 * w[0]);
    }
}

/// WPT `white-space-intrinsic-size-024`/`-025` lead with an empty `<img>`:
/// the atomic inline is an item of the same intrinsic collection as the
/// text (text r3 retired the child-sum fallback), so the forced break in the
/// following inline ends the line as it does without the `<img>`.
#[test]
fn a_space_before_a_forced_break_after_an_atomic_inline_takes_no_max_content_width() {
    let w = widths("span.p{white-space:pre-line}span.g::before{content:'\\A';white-space:pre-line}",
        &["X", "<img>X <span class=p>\nX</span>", "<img>X <span class=g>X</span>",
            "<img><span style=white-space:pre>X </span><span class=p>\nX</span>", "<img>X <span>X</span>"]);
    for i in [1, 2] {
        assert!((w[i] - w[0]).abs() < 0.01, "after an <img>, case {i}: {} vs {}", w[i], w[0]);
    }
    assert!((w[3] - 2.0 * w[0]).abs() < 0.01, "a preserved space stays: {} vs {}", w[3], 2.0 * w[0]);
    assert!((w[4] - 3.0 * w[0]).abs() < 0.01, "no break, one line: {} vs {}", w[4], 3.0 * w[0]);
}

/// The same brackets with the face loaded from a file URL, as WPT pages
/// load it: the page is laid out with fallback faces first and again when
/// the face arrives (WPT css-ruby `ruby-overhang-spaces-text-spacing-trim-002`
/// renders its reference's `〛`/`〚` row untrimmed).
#[test]
fn brackets_trim_after_a_file_url_face_arrives() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt/fonts/noto/cjk");
    if !dir.join("NotoSansCJKjp-Regular-subset-halt.otf").exists() {
        eprintln!("WPT fonts missing; skipping");
        return;
    }
    let dir = dir.canonicalize().unwrap();
    let html = "<!doctype html><meta charset=utf-8><style>body{margin:0}\
        @font-face { font-family: halt-font; src: url(NotoSansCJKjp-Regular-subset-halt.otf); }\
        div{font:20px halt-font;width:max-content;white-space:nowrap}</style><body lang=ja>\
        <div id=a>あ〛\u{3000}あ\u{3000}〚あ</div><div id=b>あ）\u{3000}あ\u{3000}（あ</div>";
    for incremental in [false, true] {
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_with_base(html, &format!("file://{}/", dir.display()), 800.0, 600.0);
        if incremental {
            // As the WPT probe and the browser settle: poll, mark the tree
            // font-dirty and lay out with the cascade, until fonts are done.
            for _ in 0..400 {
                let fonts = renderer.layout_engine().poll_pending_fonts_budgeted(64, std::time::Duration::from_millis(20));
                if fonts { crate::frame::mark_font_layout_dirty(&mut doc.root); }
                if fonts { renderer.layout_engine().layout(&mut doc, 800.0); }
                if !fonts && !renderer.layout_engine().has_pending_fonts() { break; }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        } else {
            super::harness::finish_pending_document_fonts(&mut renderer, &mut doc, 800.0);
        }
        let width = |id: &str| doc.query_selector(id).and_then(|id| doc.get_node(id)).unwrap().layout.content_rect.w;
        eprintln!("file-url widths (incremental {incremental}): 〛 {} ） {}", width("#a"), width("#b"));
        assert!((width("#b") - 120.0).abs() < 0.5, "）: {}", width("#b"));
        assert!((width("#a") - 120.0).abs() < 0.5, "〛: {}", width("#a"));
    }
}

/// The same pairs inside a ruby base (the reference of WPT css-ruby
/// `ruby-overhang-spaces-text-spacing-trim-002`): the base trims like
/// plain text, so every row has the same width.
#[test]
fn every_fullwidth_bracket_trims_inside_a_ruby_base() {
    let pairs = ["）（", "〙〘", "〛〚", "〗〖"];
    let bodies: Vec<String> = pairs.iter().map(|pair| {
        let mut chars = pair.chars();
        let (close, open) = (chars.next().unwrap(), chars.next().unwrap());
        format!("あ<ruby>{close}\u{3000}あ\u{3000}{open}<rt>ああああああ</ruby>あ")
    }).collect();
    let refs: Vec<&str> = bodies.iter().map(String::as_str).collect();
    let Some(widths) = halt_widths(&refs) else { return };
    eprintln!("ruby-base widths {:?}", pairs.iter().zip(&widths).collect::<Vec<_>>());
    for (pair, width) in pairs.iter().zip(&widths) {
        assert!((width - widths[0]).abs() < 0.5, "{pair}: {width} vs {}", widths[0]);
    }
}

/// css-fonts-5 §3.3: `font-size-adjust` applies to each used font. With
/// WPT's AhemEx faces (aspect 0.5 and 0.25; the 0.5 face has no `A`), the
/// `A` that falls back to the 0.25 face is drawn at twice the size under
/// `font-size-adjust: 0.5`, while the first face's `x` keeps its size
/// (WPT `font-size-adjust-012`). The metric reaches shaping as a typed
/// `FontSynthesis::size_adjust`, not a feature tag.
#[test]
fn font_size_adjust_sizes_each_fallback_face_to_its_own_metric() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt/css/css-fonts/resources");
    let read = |file: &str| std::fs::read(dir.join(file)).ok();
    let (Some(a500), Some(a250)) = (read("ahem-ex-500.otf"), read("ahem-ex-250.otf")) else {
        eprintln!("WPT css-fonts resources missing; skipping");
        return;
    };
    use base64::Engine;
    let url = |bytes: &[u8]| format!("data:font/otf;base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes));
    let html = format!("<!doctype html><style>body{{margin:0}}\
        @font-face {{ font-family: ex500; src: url({}); }} @font-face {{ font-family: ex250; src: url({}); }}\
        div{{font:50px/1 ex500, ex250;width:max-content;white-space:nowrap}}.adj{{font-size-adjust:0.5}}</style>\
        <div id=x>x</div><div id=a>A</div><div id=p>xA</div><div id=j class=adj>xA</div><div id=jx class=adj>x</div>",
        url(&a500), url(&a250));
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(&html, 800.0);
    super::harness::finish_pending_document_fonts(&mut renderer, &mut doc, 800.0);
    let width = |id: &str| doc.query_selector(id).and_then(|id| doc.get_node(id)).unwrap().layout.content_rect.w;
    let (x, a, plain, adjusted, adjusted_x) = (width("#x"), width("#a"), width("#p"), width("#j"), width("#jx"));
    assert!(x > 0.0 && a > 0.0, "faces loaded: {x} {a}");
    assert!((plain - (x + a)).abs() < 0.5, "unadjusted: {plain} vs {}", x + a);
    assert!((adjusted_x - x).abs() < 0.5, "the first face keeps its size: {adjusted_x} vs {x}");
    assert!((adjusted - (x + 2.0 * a)).abs() < 0.5, "the fallback A doubles: {adjusted} vs {}", x + 2.0 * a);
}

/// css-position-3 §2.1 / WPT `position-absolute-in-inline-004`: an
/// out-of-flow placeholder after a collapsible space inside an inline box
/// keeps that box's first (empty) fragment on the line before the break, so
/// the abspos containing block starts there. Chrome 157 matches: an empty
/// client rect at the line end with only a background, none when the box
/// has an inline-start border or padding (its edge goes to the next line)
/// or when the placeholder directly follows the opening tag.
#[test]
fn abspos_after_a_space_keeps_its_inline_box_on_the_earlier_line() {
    let Some(ahem) = wpt_font("Ahem.ttf") else { return };
    let html = format!("<!doctype html><style>@font-face{{font-family:Ahem;src:url({ahem})}}body{{margin:0}}\
        div.c{{width:100px;font:20px/1 Ahem;height:100px}}.abs{{position:absolute;width:5px;height:5px}}</style>\
        <div class=c id=a>BBBB\n  <span id=sa style='position:relative'>\n    <div class=abs id=a1 style='left:-30px;top:-50px'></div>\n    AA A AA AAAA\n  </span></div>\
        <div class=c id=b>BBBB <span id=sb style='background:lime'> <span class=abs></span>AA A AA AAAA</span></div>\
        <div class=c id=c>BBBB <span id=sc style='border:2px solid;padding-left:5px'> <span class=abs></span>AA A AA AAAA</span></div>\
        <div class=c id=d>BBBB <span id=sd><span class=abs></span> AA A AA AAAA</span></div>");
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(&html, 800.0);
    super::harness::finish_pending_document_fonts(&mut renderer, &mut doc, 800.0);
    let rects = |span: &str, host: &str| {
        let origin = doc.get_bounding_client_rect(doc.query_selector(host).unwrap()).unwrap();
        doc.get_client_rects(doc.query_selector(span).unwrap()).iter()
            .map(|r| ((r.x - origin.x).round(), (r.y - origin.y).round(), r.w.round())).collect::<Vec<_>>()
    };
    let (a, b, c, d) = (rects("#sa", "#a"), rects("#sb", "#b"), rects("#sc", "#c"), rects("#sd", "#d"));
    assert_eq!(a.first(), Some(&(80.0, 0.0, 0.0)), "WPT 004: empty first box at the end of line 1: {a:?}");
    assert_eq!(b.first(), Some(&(80.0, 0.0, 0.0)), "background only: {b:?}");
    assert_eq!(b.len(), 4, "{b:?}");
    // Chrome: `0,18,87` (line 2, less the 2px top border).
    assert_eq!(c.first().copied(), Some((0.0, 18.0, 87.0)), "a start edge moves the box to line 2: {c:?}");
    assert_eq!(c.len(), 3, "no edge stub on line 1: {c:?}");
    assert_eq!(d.first().map(|r| r.1), Some(20.0), "no space before the placeholder: {d:?}");
    // The containing block starts at the empty box: `left:-30px; top:-50px`.
    let host = doc.get_bounding_client_rect(doc.query_selector("#a").unwrap()).unwrap();
    let abs = doc.get_bounding_client_rect(doc.query_selector("#a1").unwrap()).unwrap();
    assert_eq!(((abs.x - host.x).round(), (abs.y - host.y).round()), (50.0, -50.0));
    // Chrome hit-tests the empty box's spot as the block.
    let hit = doc.element_from_point(host.x + 82.0, host.y + 10.0);
    assert_eq!(hit, doc.query_selector("#a"));
}
