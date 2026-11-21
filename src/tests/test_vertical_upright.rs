//! css-writing-modes-4 §5.1: East Asian text in a vertical flow stands upright.
//! Expected geometry and ink boxes are Chrome 154's on macOS for the same page.

const PAGE: &str = "<!doctype html><style>*{margin:0}body{background:white}
    div{position:absolute;top:10px;writing-mode:vertical-rl;font:20px sans-serif;height:100px}</style>
    <div id=v style='left:10px'>日本語のテキストです。</div>
    <p id=h style='position:absolute;top:150px;width:100px;font:20px sans-serif'>日本語のテキストです。</p>";

#[test]
fn upright_lines_keep_closing_punctuation_with_the_preceding_character() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(PAGE, 300.0);
    // Five 20px characters per 100px line; `。` may not start the third line
    // (kinsoku), so `す` moves down with it.
    for id in ["v", "h"] {
        let node = doc.get_box_by_id(doc.get_element_by_id(id).unwrap()).unwrap();
        let lines: Vec<_> = node.layout.line_cache.iter().map(|line| line.text_length).collect();
        assert_eq!(lines, [15, 12, 6], "{id}");
    }
    let rect = doc.get_bounding_client_rect(doc.get_element_by_id("v").unwrap()).unwrap();
    assert_eq!((rect.x, rect.y, rect.w, rect.h), (10.0, 10.0, 90.0, 100.0));
}

#[cfg(target_os = "macos")]
#[test]
fn upright_glyphs_stand_in_their_cells_with_vertical_punctuation_forms() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(PAGE, 300.0);
    let mut pm = tiny_skia::Pixmap::new(300, 140).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let ink = |x0: u32, x1: u32, y0: u32, y1: u32| {
        let mut bounds: Option<(u32, u32, u32, u32)> = None;
        for y in y0..y1 {
            for x in x0..x1 {
                let p = pm.pixel(x, y).unwrap();
                if (p.red() as u32 + p.green() as u32 + p.blue() as u32) / 3 < 160 {
                    let b = bounds.get_or_insert((x, y, x, y));
                    *b = (b.0.min(x), b.1.min(y), b.2.max(x), b.3.max(y));
                }
            }
        }
        bounds.expect("cell has ink")
    };
    let near = |actual: (u32, u32, u32, u32), expected: (u32, u32, u32, u32)| {
        let d = |a: u32, b: u32| (a as i32 - b as i32).abs();
        assert!(d(actual.0, expected.0) <= 3 && d(actual.1, expected.1) <= 3
            && d(actual.2, expected.2) <= 3 && d(actual.3, expected.3) <= 3,
            "{actual:?} vs Chrome {expected:?}");
    };
    // The first column's five 20px cells, rightmost line first.
    let chrome = [(80, 11, 92, 28), (77, 30, 94, 48), (77, 50, 94, 68), (79, 73, 94, 87), (79, 93, 94, 108)];
    for (row, expected) in chrome.into_iter().enumerate() {
        near(ink(70, 100, 10 + 20 * row as u32, 30 + 20 * row as u32), expected);
    }
    // `vert` puts the full stop in the top-right corner of its cell, not the
    // bottom-left where the horizontal form sits.
    let stop = ink(10, 40, 30, 50);
    near(stop, (30, 31, 35, 37));
    assert!(stop.0 > 25 && stop.3 < 40, "{stop:?}");
}

#[cfg(target_os = "macos")]
#[test]
fn latin_runs_stay_sideways_between_upright_glyphs() {
    // Chrome 154: `CSS` is one 41px sideways run in the first 181px line.
    // That is Chrome's initial `no-autospace`; under the spec's initial
    // `normal` both Chrome 155 and this engine space `のCSSで` to 186px.
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<!doctype html><style>*{margin:0}body{background:white}
        div{position:absolute;top:10px;writing-mode:vertical-rl;font:20px sans-serif;height:200px;text-autospace:no-autospace}</style>
        <div id=v style='left:10px'>日本語のCSSです。あいうえおかきくけ</div>", 300.0);
    let id = doc.get_element_by_id("v").unwrap();
    let rect = doc.get_bounding_client_rect(id).unwrap();
    assert_eq!((rect.w, rect.h), (60.0, 200.0));
    let lines: Vec<_> = doc.get_box_by_id(id).unwrap().layout.line_cache.iter()
        .map(|line| (line.width.round(), line.height)).collect();
    assert_eq!(lines, [(181.0, 30.0), (180.0, 30.0)]);
    let mut pm = tiny_skia::Pixmap::new(300, 240).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let (mut left, mut top, mut right, mut bottom) = (u32::MAX, u32::MAX, 0, 0);
    for y in 90..131 {
        for x in 40..70 {
            let p = pm.pixel(x, y).unwrap();
            if (p.red() as u32 + p.green() as u32 + p.blue() as u32) / 3 < 160 {
                (left, top, right, bottom) = (left.min(x), top.min(y), right.max(x), bottom.max(y));
            }
        }
    }
    // Sideways letters: a run taller than it is wide, where Chrome inks it.
    let d = |a: u32, b: u32| (a as i32 - b as i32).abs();
    assert!(d(left, 48) <= 3 && d(top, 91) <= 3 && d(right, 63) <= 3 && d(bottom, 129) <= 3,
        "{:?}", (left, top, right, bottom));
}

#[test]
fn plain_inline_elements_stay_in_the_vertical_flow() {
    // Chrome 154 rects; a <span>, <a> or <em> no longer drops the paragraph
    // back to horizontal layout.
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<!doctype html><style>*{margin:0}body{background:white}
        div{position:absolute;top:10px;writing-mode:vertical-rl;font:20px sans-serif;height:100px}</style>
        <div id=v style='left:10px'>日本<span id=s>語</span>のテ<a id=l href=#>キスト</a>です。</div>
        <div id=w style='left:110px'>abc <em id=e>def</em> ghi jkl</div>", 300.0);
    for (id, chrome) in [("v", (10.0, 10.0, 90.0, 100.0)), ("s", (74.0, 50.0, 23.0, 20.0)),
        ("l", (44.0, 10.0, 23.0, 60.0)), ("w", (110.0, 10.0, 46.0, 100.0)), ("e", (133.0, 48.0, 23.0, 28.0))]
    {
        let rect = doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
        let near = |a: f32, b: f32| (a - b).abs() <= 2.0;
        assert!(near(rect.x, chrome.0) && near(rect.y, chrome.1) && near(rect.w, chrome.2) && near(rect.h, chrome.3),
            "{id}: {rect:?} vs Chrome {chrome:?}");
    }
    // The link's underline is one line beside the column (its left in
    // vertical-rl), not a dash under each upright glyph.
    let mut pm = tiny_skia::Pixmap::new(300, 130).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let blue = |x: u32, y: u32| { let p = pm.pixel(x, y).unwrap(); p.blue() as i32 - p.red() as i32 > 60 };
    let column = (36..52).find(|&x| (12..68).filter(|&y| blue(x, y)).count() >= 50);
    assert!(column.is_some(), "no continuous underline left of the link");
}

#[test]
fn cjk_text_breaks_across_inline_element_boundaries() {
    // UAX #14 ID×ID holds across elements; kinsoku still applies there.
    // Chrome 154: `日本|語語` and `日|本。|語`. `space-all`: with a `halt`
    // fallback face, `text-spacing-trim: normal` would set the line-end `。`
    // half width so `日本。` fits (css-text-4 §8.1 allow-end); Chrome's
    // PingFang has no `halt`.
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}p{width:50px;font:20px sans-serif;text-spacing-trim:space-all}</style>
        <p id=p>日本<b id=b>語語</b></p><p id=q>日本<b id=c>。語</b></p>", 300.0);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    let (p, b, q) = (rect("p"), rect("b"), rect("q"));
    let line = p.h / 2.0;
    assert_eq!((b.x, b.y), (0.0, p.y + line + (b.y - p.y - line)), "{b:?}");
    assert!(b.y > p.y + line / 2.0 && b.x == 0.0 && b.w <= 41.0, "語語 starts the second line: {b:?}");
    assert!((q.h - 3.0 * line).abs() < 1.0, "日 / 本。 / 語: {q:?}");
}

#[test]
fn inline_edges_lie_along_the_vertical_inline_axis() {
    // Chrome 154: the span's top/bottom padding and border (its inline-start
    // and inline-end) push the following text down the column; its left/right
    // edges grow the box across the column without moving text.
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<!doctype html><style>*{margin:0}body{background:white;font:20px sans-serif}
        div{position:absolute;top:10px;writing-mode:vertical-rl;height:100px}</style>
        <div id=v style='left:10px'>日本<span id=s style='padding:4px 6px;border:2px solid blue;background:#fcc'>語の</span>テキストです。</div>
        <div id=w style='left:150px'>abc <em id=e style='margin:0 10px;padding-left:3px'>def</em> ghi</div>", 300.0);
    let mut pm = tiny_skia::Pixmap::new(300, 130).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    // Chrome: the background fills the padding box (x 68..102, y 52..99),
    // inside the 2px border, not past it along the column.
    let (mut top, mut bottom) = (u32::MAX, 0);
    for y in 0..130 {
        for x in 0..120 {
            let p = pm.pixel(x, y).unwrap();
            if p.red() > 240 && (180..235).contains(&p.green()) && (180..235).contains(&p.blue()) {
                (top, bottom) = (top.min(y), bottom.max(y));
            }
        }
    }
    assert!((51..=53).contains(&top) && (98..=100).contains(&bottom), "background rows {top}..{bottom}");
    for (id, chrome) in [("v", (10.0, 10.0, 90.0, 100.0)), ("s", (66.0, 50.0, 39.0, 52.0)),
        ("w", (150.0, 10.0, 23.0, 100.0)), ("e", (147.0, 47.8, 26.0, 27.8))]
    {
        let rect = doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
        let near = |a: f32, b: f32| (a - b).abs() <= 2.0;
        assert!(near(rect.x, chrome.0) && near(rect.y, chrome.1) && near(rect.w, chrome.2) && near(rect.h, chrome.3),
            "{id}: {rect:?} vs Chrome {chrome:?}");
    }
}



#[test]
fn generated_content_stays_in_the_vertical_flow() {
    // Chrome 154: `注日本「語` fills the first column and `の」テキスト`
    // the second, so the quote box spans both.
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}body{background:white;font:20px sans-serif}
        div{position:absolute;top:10px;writing-mode:vertical-rl;height:100px}
        q::before{content:'「'}q::after{content:'」'}#v::before{content:'注'}</style>
        <div id=v style='left:10px'>日本<q id=q>語の</q>テキスト</div>", 300.0);
    for (id, chrome) in [("v", (10.0, 10.0, 88.0, 100.0)), ("q", (44.0, 10.0, 52.0, 100.0))] {
        let rect = doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
        let near = |a: f32, b: f32| (a - b).abs() <= 3.0;
        assert!(near(rect.x, chrome.0) && near(rect.y, chrome.1) && near(rect.w, chrome.2) && near(rect.h, chrome.3),
            "{id}: {rect:?} vs Chrome {chrome:?}");
    }
    let v = doc.get_box_by_id(doc.get_element_by_id("v").unwrap()).unwrap();
    assert!(v.layout.inline_flow_geometry().is_some(), "laid out vertically");
}



#[test]
fn an_inline_box_broken_across_columns_slices_at_its_top_and_bottom() {
    // Chrome 154: the first column's piece keeps the inline-start (top) edge,
    // the second's the inline-end (bottom) edge; both keep left and right.
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<!doctype html><style>*{margin:0}body{background:white;font:20px sans-serif}
        div{position:absolute;top:10px;writing-mode:vertical-rl;height:100px}</style>
        <div id=v style='left:10px'>日本語<span id=s style='padding:4px 6px;border:2px solid blue;background:#fcc'>のテキスト</span>です。</div>", 300.0);
    let rects = doc.get_client_rects(doc.get_element_by_id("s").unwrap());
    let chrome = [(66.0, 70.0, 39.0, 26.0), (36.0, 10.0, 39.0, 86.0)];
    assert_eq!(rects.len(), 2, "{rects:?}");
    for (rect, chrome) in rects.iter().zip(chrome) {
        let near = |a: f32, b: f32| (a - b).abs() <= 2.0;
        assert!(near(rect.x, chrome.0) && near(rect.y, chrome.1) && near(rect.w, chrome.2) && near(rect.h, chrome.3),
            "{rect:?} vs Chrome {chrome:?}");
    }
    // No blue border across the slice: the first piece ends open at the
    // column bottom, the second starts open at the column top.
    let mut pm = tiny_skia::Pixmap::new(300, 130).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let blue_row = |y: u32, x0: u32, x1: u32| (x0..x1).filter(|&x| {
        let p = pm.pixel(x, y).unwrap();
        p.blue() > 200 && p.red() < 80
    }).count();
    assert!(blue_row(70, 66, 105) > 30, "top edge of the first piece");
    assert!(blue_row(95, 77, 101) == 0, "no bottom edge on the first piece");
    assert!(blue_row(11, 39, 71) == 0, "no top edge on the second piece");
    // The background stays on the pieces: none behind `日本語` above the first.
    let pink = |x: u32, y: u32| { let p = pm.pixel(x, y).unwrap(); p.red() > 240 && (180..235).contains(&p.green()) };
    assert!(!pink(100, 40) && pink(100, 80) && pink(40, 20), "background follows the column pieces");
    assert!(blue_row(95, 36, 75) > 30, "bottom edge of the second piece");
}


#[test]
fn emphasis_marks_centre_on_each_glyph_and_follow_the_vertical_side() {
    // Chrome 154: one mark per character, centred on it; in vertical-rl the
    // default `over right` puts marks right of the column, `left` on its left.
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<!doctype html><style>*{margin:0}body{background:white;font:20px sans-serif}
        div{position:absolute;text-emphasis:filled circle}</style>
        <div style='left:10px;top:20px'>日本語</div>
        <div style='left:100px;top:10px;writing-mode:vertical-rl;height:80px'>日本語</div>
        <div style='left:200px;top:10px;writing-mode:vertical-rl;height:80px;text-emphasis-position:over left'>日本語</div>", 300.0);
    let mut pm = tiny_skia::Pixmap::new(300, 100).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let dark = |x: u32, y: u32| { let p = pm.pixel(x, y).unwrap(); (p.red() as u32 + p.green() as u32 + p.blue() as u32) / 3 < 160 };
    let span = |xs: std::ops::Range<u32>, ys: std::ops::Range<u32>, by_x: bool| {
        let hits: Vec<u32> = xs.clone().flat_map(|x| ys.clone().map(move |y| (x, y)))
            .filter(|&(x, y)| dark(x, y)).map(|(x, y)| if by_x { x } else { y }).collect();
        (hits.iter().min().copied(), hits.iter().max().copied())
    };
    // Horizontal: marks in the band the line grows above its glyphs.
    let row = doc.get_bounding_client_rect(doc.query_selector("div").unwrap()).unwrap();
    let band = row.y as u32..row.y as u32 + 9;
    for cell in 0..3u32 {
        let (Some(left), Some(right)) = span(10 + 20 * cell..30 + 20 * cell, band.clone(), true) else {
            panic!("no mark over cell {cell}")
        };
        assert!(((left + right) as f32 / 2.0 - (20.0 + 20.0 * cell as f32)).abs() <= 1.5, "cell {cell}: {left}..{right}");
        // vertical-rl: marks right of the glyph column, centred on each cell.
        // The 10px mark cell lies beyond the 20px em box, centred on the line.
        let column = doc.get_bounding_client_rect(doc.query_selector("div:nth-of-type(2)").unwrap()).unwrap();
        let middle = (column.x + column.w / 2.0) as u32;
        let (Some(top), Some(bottom)) = span(middle + 11..middle + 21, 10 + 20 * cell..30 + 20 * cell, false) else {
            panic!("no mark beside vertical cell {cell}")
        };
        assert!(((top + bottom) as f32 / 2.0 - (20.0 + 20.0 * cell as f32)).abs() <= 1.5, "vertical cell {cell}: {top}..{bottom}");
    }
    // `over left`: the marks move to the column's left side.
    let column = doc.get_bounding_client_rect(doc.query_selector("div:nth-of-type(3)").unwrap()).unwrap();
    // The column grows on the marks' side and the glyphs keep their central
    // baseline (as with a ruby annotation), so the marks fill the column's
    // left 10px and nothing stands right of the glyphs' em boxes.
    let (left, right) = (column.x as u32, (column.x + column.w) as u32);
    assert!(span(left..left + 10, 10..70, false).0.is_some(), "marks left of the column {column:?}");
    assert!(span(right..right + 12, 10..70, false).0.is_none(), "no marks right of the column {column:?}");
}

#[test]
fn emphasis_marks_grow_the_line_on_their_side() {
    // Chrome 154 (20px): 28px lines become 35px with marks over, 34px under,
    // 32px at line-height:20px, and 35px-wide vertical-rl columns.
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}body{font:20px sans-serif}div{position:absolute;left:0}</style>
        <div id=a style='top:0'>日本語</div>
        <div id=b style='top:50px;text-emphasis:filled circle'>日本語</div>
        <div id=c style='top:100px;text-emphasis:filled circle;line-height:20px'>日本語</div>
        <div id=d style='top:150px;text-emphasis:filled circle;text-emphasis-position:under'>日本語</div>
        <div id=e style='top:200px;writing-mode:vertical-rl;text-emphasis:filled circle;height:80px'>日本語</div>
        <div id=f style='top:200px;left:100px;writing-mode:vertical-rl;height:80px'>日本語</div>", 300.0);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    let plain = rect("a").h;
    let near = |a: f32, b: f32| (a - b).abs() <= 2.0;
    assert!(near(rect("b").h - plain, 7.0), "over: {} vs {plain}", rect("b").h);
    assert!(near(rect("c").h, 32.0), "line-height 20px: {}", rect("c").h);
    // Under: the marks' box is the primary face's content height at half
    // size, hung below its descent, as a
    // `<rt>` of the mark would be (WPT `text-emphasis-style-002`); the line
    // grows 10px where Chrome's grows 6, the same gap as our ruby `under`
    // lines (cssgaps ruby row, item 1).
    assert!((6.0..=11.0).contains(&(rect("d").h - plain)), "under: {} vs {plain}", rect("d").h);
    assert!(near(rect("e").w - rect("f").w, 7.0), "vertical: {} vs {}", rect("e").w, rect("f").w);
    // The marks stay clear of the glyphs: ink, a blank row, then the glyphs.
    let b = rect("b");
    let mut doc = doc;
    let mut pm = tiny_skia::Pixmap::new(300, 300).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let inked = |y: u32| (0..60).any(|x| { let p = pm.pixel(x, y).unwrap(); (p.red() as u32 + p.green() as u32 + p.blue() as u32) / 3 < 160 });
    let rows: Vec<bool> = (b.y as u32..(b.y + b.h) as u32).map(inked).collect();
    let first = rows.iter().position(|&ink| ink).expect("ink in the line");
    let gap = rows[first..].iter().position(|&ink| !ink).map(|n| first + n);
    assert!(gap.is_some_and(|gap| rows[gap..].iter().any(|&ink| ink) && first < 8), "marks then glyphs: {rows:?}");
}


#[cfg(target_os = "macos")]
#[test]
fn vertical_decorations_follow_text_underline_position_sides() {
    // css-text-decor-4 §2.7. White text, red decorations; Chrome 154's red
    // columns for the same page. In vertical-rl and vertical-lr the underline
    // sits on the left (line-under) edge for `auto`/`left`/`under` and on the
    // right edge for `right`, which also moves an overline to the left.
    // `sideways-rl` and `text-orientation: sideways` are horizontal
    // typographic mode, so `right` keeps the baseline-relative underline there.
    let columns: [(u32, &str, &str, (u32, u32)); 13] = [
        (10, "text-decoration-line:underline", "Hxy", (9, 10)),
        (70, "text-decoration-line:underline;text-underline-position:left", "Hxy", (69, 70)),
        (130, "text-decoration-line:underline;text-underline-position:right", "Hxy", (153, 154)),
        (190, "text-decoration-line:underline;text-underline-position:under", "Hxy", (189, 190)),
        (250, "text-decoration-line:overline", "Hxy", (274, 275)),
        (310, "text-decoration-line:overline;text-underline-position:right", "Hxy", (309, 310)),
        (370, "writing-mode:vertical-lr;text-decoration-line:underline;text-underline-position:right", "Hxy", (393, 394)),
        (430, "text-decoration-line:underline;text-underline-position:right;text-underline-offset:5px", "Hxy", (458, 459)),
        (490, "text-decoration-line:line-through", "Hxy", (500, 501)),
        (550, "writing-mode:sideways-rl;text-decoration-line:underline;text-underline-position:right", "Hxy", (552, 553)),
        (610, "text-orientation:sideways;text-decoration-line:underline;text-underline-position:right", "Hxy", (612, 613)),
        (670, "text-decoration-line:underline;text-underline-position:right", "日本", (696, 697)),
        (730, "text-decoration-line:underline;line-height:40px;text-underline-position:right", "Hxy", (762, 763)),
    ];
    let mut html = String::from("<!doctype html><style>*{margin:0}body{background:white;font:20px sans-serif}
        div{position:absolute;top:10px;height:100px;color:white;text-decoration-color:red;writing-mode:vertical-rl}</style>");
    for (left, css, text, _) in columns {
        html += &format!("<div style='left:{left}px;{css}'>{text}</div>");
    }
    html += "<div style='left:10px;top:130px;writing-mode:horizontal-tb;text-decoration-line:underline;text-underline-position:right'>Hxy</div>";
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(&html, 800.0);
    let mut pm = tiny_skia::Pixmap::new(800, 180).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let red = |x: u32, y: u32| { let p = pm.pixel(x, y).unwrap(); p.red() > 200 && p.green() < 120 };
    let mut report = Vec::new();
    for (left, css, _, expected) in columns {
        let xs: Vec<u32> = (left.saturating_sub(15)..left + 45).filter(|&x| (5..115).any(|y| red(x, y))).collect();
        let actual = (xs.first().copied().unwrap_or(0), xs.last().copied().unwrap_or(0));
        if actual.0.abs_diff(expected.0) > 1 || actual.1.abs_diff(expected.1) > 1 {
            report.push(format!("{css}: {actual:?} vs Chrome {expected:?}"));
        }
    }
    // Horizontal `right` is a no-op: Chrome's underline rows are 149–150.
    let ys: Vec<u32> = (120..170).filter(|&y| (0..100).any(|x| red(x, y))).collect();
    if ys.first().is_none_or(|&y| y.abs_diff(149) > 1) || ys.last().is_none_or(|&y| y.abs_diff(150) > 1) {
        report.push(format!("horizontal right: {ys:?} vs Chrome 149..150"));
    }
    assert!(report.is_empty(), "{report:#?}");
}

#[test]
fn wpt_text_underline_position_vertical_overline_right_matches_underline() {
    // WPT css-text-decor/text-underline-position-vertical.html: with `right`
    // the underline takes the over side, so an overline moves to the left and
    // paints where the default underline does.
    let page = |first: &str, second: &str| format!("<!doctype html><style>body{{writing-mode:vertical-rl}}
        .underline{{text-decoration:underline}}.overline{{text-decoration:overline}}</style>
        <body lang=en><div {first}>サンプル</div><div {second}>サンプル</div>");
    let render = |html: String| {
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html(&html, 300.0);
        let mut pm = tiny_skia::Pixmap::new(300, 200).unwrap();
        renderer.render(&mut doc, &mut pm, 1.0);
        pm
    };
    let test = render(page("class=overline style='text-underline-position:right'",
        "class=underline style='text-underline-position:left'"));
    let reference = render(page("class=underline", "class=underline"));
    assert!(test.data() == reference.data(), "test and reference differ");
}

#[cfg(target_os = "macos")]
#[test]
fn vertical_underline_sides_follow_each_column_at_dpr_1_and_2() {
    // Two vertical-rl lines per box: each column carries its own underline.
    // Chrome 154 red device-pixel columns, DPR 1: `auto` 9–10 and 32–33,
    // `right` 133–134 and 156–157; DPR 2: 18–21, 64–67, 264–267, 310–313.
    let html = "<!doctype html><style>*{margin:0}body{background:white;font:20px sans-serif}
        div{position:absolute;top:10px;height:100px;color:white;text-decoration-color:red;writing-mode:vertical-rl}</style>
        <div style='left:10px;text-decoration-line:underline'>Hxy<br>Hxy</div>
        <div style='left:110px;text-decoration-line:underline;text-underline-position:right'>Hxy<br>Hxy</div>";
    for (scale, chrome) in [(1u32, [(9, 10), (32, 33), (133, 134), (156, 157)]),
        (2, [(18, 21), (64, 67), (264, 267), (310, 313)])]
    {
        let mut renderer = crate::Renderer::new();
        renderer.set_scale(scale as f32);
        let mut doc = renderer.load_html(html, 200.0);
        let mut pm = tiny_skia::Pixmap::new(200 * scale, 120 * scale).unwrap();
        renderer.render(&mut doc, &mut pm, scale as f32);
        let red: Vec<u32> = (0..pm.width()).filter(|&x| (0..pm.height()).any(|y| {
            let p = pm.pixel(x, y).unwrap();
            p.red() > 200 && p.green() < 120
        })).collect();
        // Group adjacent device columns into one line each.
        let mut lines: Vec<(u32, u32)> = Vec::new();
        for x in red {
            match lines.last_mut() {
                Some(line) if x == line.1 + 1 => line.1 = x,
                _ => lines.push((x, x)),
            }
        }
        assert_eq!(lines.len(), 4, "DPR {scale}: {lines:?}");
        for (actual, expected) in lines.iter().zip(chrome) {
            assert!(actual.0.abs_diff(expected.0) <= scale && actual.1.abs_diff(expected.1) <= scale,
                "DPR {scale}: {lines:?} vs Chrome {chrome:?}");
        }
    }
}

#[test]
fn upright_latin_stacks_graphemes_by_their_vertical_advance() {
    // Chrome 154: `text-orientation: upright` stands every 20px sans-serif
    // grapheme in a 23px (ascent + descent) cell, spaces included; trailing
    // spaces hang, so `abc def ghi` takes three 23px-wide columns.
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}body{background:white}
        div{position:absolute;top:10px;writing-mode:vertical-rl;text-orientation:upright;font:20px sans-serif;height:100px}</style>
        <div id=v style='left:10px'>abc def ghi</div><div id=s style='left:200px;letter-spacing:5px'><span id=t>ab</span></div>",
        300.0);
    let id = doc.get_element_by_id("v").unwrap();
    let lines: Vec<_> = doc.get_box_by_id(id).unwrap().layout.line_cache.iter()
        .map(|line| (line.text_length, line.width.round())).collect();
    assert_eq!(lines, [(3, 69.0), (3, 69.0), (3, 69.0)]);
    let rect = doc.get_bounding_client_rect(id).unwrap();
    assert_eq!((rect.x, rect.w, rect.h), (10.0, 69.0, 100.0));
    // Letter spacing follows each cell but the line's last: 2 × 23 + 5.
    // css-text-3 §8.2 applies no letter-spacing at the end of a line (the
    // documented deviation from Chrome 157, which keeps it and gives 56;
    // `EdgeTrim::Tracking`).
    let span = doc.get_bounding_client_rect(doc.get_element_by_id("t").unwrap()).unwrap();
    assert!((span.h - 51.0).abs() < 0.5, "{span:?}");
}

#[test]
fn standalone_ideographic_space_reaches_the_upright_painter() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(
        "<!doctype html><style>div{position:absolute;top:20px;width:20px;height:100px;white-space:pre;font:20px sans-serif}</style>\
         <div style='left:20px;writing-mode:vertical-rl'>&#x3000;</div>\
         <div style='left:50px;writing-mode:vertical-lr'>&#x3000;</div>\
         <div style='left:80px;writing-mode:vertical-lr;white-space:normal'> </div>",
        300.0,
    );
    let mut pixmap = tiny_skia::Pixmap::new(300, 140).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    let commands = renderer.dynamic_bitmap_commands_for_test();
    let parts: Vec<_> = commands.commands.iter().filter_map(|command| {
        let crate::renderer::display_list::PaintCmd::Text { text, font_synthesis, .. } = command else {
            return None;
        };
        Some((text.as_str(), font_synthesis.upright_oblique))
    }).collect();
    assert_eq!(parts, [("\u{3000}", true), ("\u{3000}", true)]);
}

#[cfg(target_os = "macos")]
#[test]
fn upright_latin_glyphs_centre_in_their_cells() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<!doctype html><style>*{margin:0}body{background:white}
        div{position:absolute;top:10px;writing-mode:vertical-rl;text-orientation:upright;font:20px sans-serif;height:100px}</style>
        <div id=v style='left:10px'>abc def ghi</div>", 300.0);
    let mut pm = tiny_skia::Pixmap::new(300, 140).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let ink = |x0: u32, x1: u32, y0: u32, y1: u32| {
        let mut bounds: Option<(u32, u32, u32, u32)> = None;
        for y in y0..y1 {
            for x in x0..x1 {
                let p = pm.pixel(x, y).unwrap();
                if (p.red() as u32 + p.green() as u32 + p.blue() as u32) / 3 < 160 {
                    let b = bounds.get_or_insert((x, y, x, y));
                    *b = (b.0.min(x), b.1.min(y), b.2.max(x), b.3.max(y));
                }
            }
        }
        bounds.expect("cell has ink")
    };
    // Chrome's ink for a, b, c (first column) and g, h, i (last column).
    let chrome = [((56, 79, 0), (63, 17, 72, 27)), ((56, 79, 1), (63, 36, 72, 50)), ((56, 79, 2), (63, 63, 71, 73)),
        ((10, 33, 0), (16, 17, 25, 31)), ((10, 33, 1), (17, 36, 25, 50)), ((10, 33, 2), (20, 59, 22, 73))];
    for ((x0, x1, row), expected) in chrome {
        let actual = ink(x0, x1, 10 + 23 * row, 33 + 23 * row);
        let d = |a: u32, b: u32| (a as i32 - b as i32).abs();
        assert!(d(actual.0, expected.0) <= 3 && d(actual.1, expected.1) <= 3
            && d(actual.2, expected.2) <= 3 && d(actual.3, expected.3) <= 3,
            "{actual:?} vs Chrome {expected:?}");
    }
}

#[test]
fn upright_text_uses_ltr_direction_and_strong_ltr_bidi() {
    // css-writing-modes-4 §5.1: `upright` makes the used direction ltr, so
    // rtl text starts at the top, and every character is strong LTR, so
    // Hebrew keeps its logical order down the column. Chrome 154 keeps rtl
    // here (its span sits at the bottom); this follows the spec.
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}
        div{position:absolute;top:0;writing-mode:vertical-rl;text-orientation:upright;font:20px sans-serif;height:200px}</style>
        <div id=r style='left:0;direction:rtl'><span id=s>abc</span></div>
        <div id=h style='left:100px'>אבג</div>", 300.0);
    let span = doc.get_bounding_client_rect(doc.get_element_by_id("s").unwrap()).unwrap();
    assert!(span.y.abs() < 0.5 && (span.h - 69.0).abs() < 0.5, "{span:?}");
    let hebrew = doc.get_box_by_id(doc.get_element_by_id("h").unwrap()).unwrap();
    assert!(hebrew.layout.line_cache.iter().all(|line| line.visual_segments.iter().all(|segment| segment.level % 2 == 0)),
        "{:?}", hebrew.layout.line_cache.first().map(|line| &line.visual_segments));
    // The computed direction is untouched.
    let r = doc.get_box_by_id(doc.get_element_by_id("r").unwrap()).unwrap();
    assert_eq!(r.style.text.direction, crate::types::Direction::RTL);
}

#[test]
fn upright_bidi_controls_keep_source_bytes_without_glyph_cells() {
    let render = |text: &str| {
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html(&format!("<!doctype html><style>*{{margin:0}}body{{background:white}}\
            div{{writing-mode:vertical-rl;text-orientation:upright;font:20px sans-serif;\
            letter-spacing:2px;height:150px}}</style><div id=v><span>{text}</span></div>"), 200.0);
        let mut pixels = tiny_skia::Pixmap::new(200, 160).unwrap();
        renderer.render(&mut doc, &mut pixels, 1.0);
        let node = doc.get_box_by_id(doc.get_element_by_id("v").unwrap()).unwrap();
        let line = &node.layout.line_cache[0];
        (line.text_length, line.width, line.char_x.clone(), pixels)
    };
    let control = render("ABC");
    let formatted = render("A\u{202D}B\u{202C}C");
    assert_eq!(formatted.0, 9, "the two UTF-8 controls retain their source bytes");
    assert_eq!(formatted.1, control.1);
    assert_eq!(formatted.2[1], formatted.2[4], "LRO takes no caret advance");
    assert_eq!(formatted.2[5], formatted.2[8], "PDF takes no caret advance");
    assert_eq!(formatted.3.data(), control.3.data());
}

/// CJK text in the generic `monospace` family falls back like any other
/// family. cosmic-text's monospace-only fallback chose macOS's LastResort and
/// measured each character as unbounded, one per line (Chrome 154: 20px
/// monospace "漢字" is one 28px line, "漢" 20.39px wide).
#[test]
fn monospace_cjk_text_uses_ordinary_fallback_and_stays_on_one_line() {
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>body{margin:0;font:20px monospace}</style>
        <div id=b>漢字漢字</div><span id=s style="display:inline-block">漢</span>
        <div id=v style="writing-mode:vertical-rl;height:300px"><span id=vs>漢</span>字</div>"#, 1280.0);
    let r = |id: &str| crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().layout.border_rect;
    assert!(r("b").h < 40.0, "one line: {:?}", r("b"));
    assert!(r("s").w > 10.0 && r("s").w < 30.0, "one 1em glyph: {:?}", r("s"));
    assert!(r("v").w < 40.0 && r("vs").h > 10.0 && r("vs").h < 30.0, "vertical: {:?} {:?}", r("v"), r("vs"));
}

#[test]
fn vertical_scripts_keep_their_intrinsic_orientation_under_upright() {
    // css-writing-modes-4 §5.1 (WPT `mongolian-orientation-001`): `upright`
    // stands horizontal-only scripts; Mongolian keeps its native vertical
    // orientation, so `upright` lays it out as `mixed` does:
    // one shaped sideways run, the space after a word included, not 23px
    // cells per grapheme. Latin after it still stands upright.
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}
        div{position:absolute;top:0;writing-mode:vertical-lr;font:20px sans-serif;height:500px}</style>
        <div style='left:0'><span id=m>ᠮᠣᠨᠭᠭᠣᠯ ᠬᠡᠯᠡ</span></div>
        <div style='left:100px;text-orientation:upright'><span id=u>ᠮᠣᠨᠭᠭᠣᠯ ᠬᠡᠯᠡ</span><span id=l>ab</span></div>", 300.0);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    let (mixed, upright) = (rect("m"), rect("u"));
    assert!((mixed.h - upright.h).abs() < 0.5, "mixed {mixed:?} vs upright {upright:?}");
    assert!((mixed.y - upright.y).abs() < 0.5, "mixed {mixed:?} vs upright {upright:?}");
    let latin = rect("l");
    assert!((latin.h - 46.0).abs() < 0.5 && (latin.y - upright.bottom()).abs() < 0.5, "{latin:?} after {upright:?}");
}

/// css-values-4 §6.1.1: in upright vertical text `ch` is the vertical advance
/// of `0`, so `5ch` matches five upright zeros; sideways text keeps the
/// horizontal advance (WPT css-writing-modes `ch-units-vrl-*`).
#[test]
fn ch_is_the_vertical_advance_of_zero_in_upright_text() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}
        .v{writing-mode:vertical-rl;font:20px sans-serif;height:300px}</style>
        <div class=v style='text-orientation:upright'><span id=zeros style='display:inline-block'>00000</span>
          <span id=ch style='display:inline-block;height:5ch'></span></div>
        <div class=v><span id=zeros2 style='display:inline-block'>00000</span>
          <span id=ch2 style='display:inline-block;height:5ch'></span></div>", 600.0);
    let height = |id: &str| doc.get_box_by_id(doc.get_element_by_id(id).unwrap()).unwrap().layout.border_rect.h;
    assert!((height("ch") - height("zeros")).abs() < 0.5, "upright: {} vs {}", height("ch"), height("zeros"));
    assert!((height("ch2") - height("zeros2")).abs() < 0.5, "sideways: {} vs {}", height("ch2"), height("zeros2"));
    assert!(height("ch") > height("ch2"), "the vertical advance exceeds the horizontal one");
}

/// css-writing-modes-4 §5.1: `text-orientation` applies to text, so text in
/// a `display: contents` element takes its `upright` even when no box of
/// the flow has it (WPT `text-orientation-021`: both boxes stack "AB" in
/// two upright cells). The contents child used to send the flow down the
/// physical (horizontal) path.
#[test]
fn display_contents_text_takes_its_own_upright_orientation() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}
        body>div{float:left;writing-mode:vertical-rl;font:20px sans-serif}</style>
        <div id=a style='text-orientation:upright'>AB</div>
        <div id=b><div style='display:contents;text-orientation:upright'>AB</div></div>", 800.0);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    let (a, b) = (rect("a"), rect("b"));
    assert!((a.w - b.w).abs() < 0.5 && (a.h - b.h).abs() < 0.5, "{a:?} {b:?}");
    assert!(b.h > b.w * 1.5, "AB stacks in a column: {b:?}");
}

/// `sideways-*` writing modes are horizontal typographic modes, where
/// `text-orientation` has no effect, so `upright` must not switch off
/// ideograph/Latin autospacing there (WPT `text-orientation-upright-srl-018`).
#[test]
fn sideways_modes_ignore_upright_for_autospacing() {
    use crate::types::{ComputedStyle, TextOrientation, WritingMode};
    let mut style = ComputedStyle::default();
    style.text.text_orientation = TextOrientation::Upright;
    style.text.writing_mode = WritingMode::SidewaysRL;
    assert!(!crate::css::text_spacing::Autospace::for_style(&style).upright);
    style.text.writing_mode = WritingMode::VerticalRL;
    assert!(crate::css::text_spacing::Autospace::for_style(&style).upright);
}

#[test]
fn middle_aligned_spans_stand_half_an_x_height_over_the_central_baseline() {
    // WPT css-writing-modes `vertical-alignment-vrl-022` (upright) and `-024`
    // (mixed): a `middle` span's midpoint is half the parent's x-height over
    // (right of, in vertical-rl) the central baseline, and its upright
    // glyphs are painted where its box is.
    for orientation in ["upright", "mixed"] {
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html(&format!("<!doctype html><style>*{{margin:0}}body{{background:white}}
            div{{position:absolute;left:10px;top:10px;writing-mode:vertical-rl;text-orientation:{orientation};
            font:100px/3 sans-serif;color:white}}
            span{{font-size:20px;vertical-align:middle;color:black}}</style>
            <div id=d>■<span id=s>■</span></div>"), 400.0);
        let d = doc.get_bounding_client_rect(doc.get_element_by_id("d").unwrap()).unwrap();
        let s = doc.get_bounding_client_rect(doc.get_element_by_id("s").unwrap()).unwrap();
        let central = d.x + d.w / 2.0;
        let raise = s.x + s.w / 2.0 - central;
        assert!(raise > 15.0 && raise < 40.0, "{orientation}: span centre {raise}px right of the central baseline: {s:?} in {d:?}");
        if orientation == "upright" {
            let mut pm = tiny_skia::Pixmap::new(400, 300).unwrap();
            renderer.render(&mut doc, &mut pm, 1.0);
            let ink: Vec<u32> = (0..400u32).filter(|&x| (0..300u32).any(|y| {
                let p = pm.pixel(x, y).unwrap().demultiply();
                p.red() < 100 && p.green() < 100 && p.blue() < 100
            })).collect();
            assert!(!ink.is_empty(), "no ink");
            let ink_centre = (ink[0] + ink[ink.len() - 1]) as f32 / 2.0;
            assert!((ink_centre - (s.x + s.w / 2.0)).abs() < 4.0, "ink centre {ink_centre} vs span box {s:?}");
        }
    }
}
