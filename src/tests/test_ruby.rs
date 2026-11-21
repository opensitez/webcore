//! css-ruby-1 §4: annotations stack over their bases.
//! Expected geometry is Chrome 154's on macOS for the same page.

fn rect(doc: &crate::types::Document, id: &str) -> crate::types::Rect {
    doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap()
}

fn near(actual: f32, expected: f32, slack: f32) -> bool {
    (actual - expected).abs() <= slack
}

const PAGE: &str = "<!doctype html><style>*{margin:0}body{background:white;font:20px sans-serif}div{position:absolute}</style>
    <div id=h style='left:10px;top:10px'>あ<ruby id=r>漢字<rt id=t>かんじ</rt></ruby>い<ruby id=r2>日<rt id=t2>にちようびです</rt></ruby>う</div>";

#[test]
fn annotations_sit_over_their_bases_and_grow_the_line() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(PAGE, 400.0);
    // Chrome: base 30,21,40.8×23; annotation 30,9,40.8×12; line 36px.
    // Like Chrome, ours stacks the annotation's 12px content area on the
    // base; its 15px box (kana take the fallback face's line height) keeps
    // the extra half-leading outside the line.
    let (r, t, h) = (rect(&doc, "r"), rect(&doc, "t"), rect(&doc, "h"));
    assert!(near(r.x, 30.0, 1.0) && near(r.y, 21.0, 3.0) && near(r.w, 40.8, 1.0), "base {r:?}");
    assert!(near(t.y, 9.0, 2.0) && near(t.h, 12.0, 3.0) && t.y + t.h <= r.y + 2.0, "annotation {t:?}");
    // Both stretch the annotation box to the base and spread its kana
    // (`ruby-align: space-around`).
    assert!(near(t.x + t.w / 2.0, r.x + r.w / 2.0, 0.5) && t.w <= r.w, "centred {t:?} over {r:?}");
    assert!(near(h.h, 36.0, 3.0), "line {h:?}");
}

#[test]
fn a_wider_annotation_pads_its_base() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(PAGE, 400.0);
    // Chrome: annotation 70×12, centred over the 20px base `日`.
    let (r2, t2) = (rect(&doc, "r2"), rect(&doc, "t2"));
    assert!(near(t2.w, 70.0, 2.0), "{t2:?}");
    assert!(near(t2.x + t2.w / 2.0, r2.x + r2.w / 2.0, 0.5), "centred {t2:?} over {r2:?}");
    // Chrome overhangs the neighbouring kana by 5px a side (pair 60px); ours
    // reserves the full annotation width, so `う` follows the annotation.
    assert!(r2.x >= t2.x + 24.0, "base starts after the leading pad: {r2:?} {t2:?}");
}

#[test]
fn ruby_without_annotations_and_rp_fallbacks_stay_inline() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}body{font:20px sans-serif}div{position:absolute}</style>
        <div id=a>あ<ruby id=r>漢字</ruby>い</div>
        <div id=b style='top:50px'>あ<ruby id=s>漢<rp>(</rp><rt id=t>かん</rt><rp>)</rp></ruby>い</div>", 400.0);
    let (a, r) = (rect(&doc, "a"), rect(&doc, "r"));
    assert!(near(a.w, 80.0, 2.0) && near(r.x, 20.0, 1.0) && near(r.w, 40.0, 2.0), "{a:?} {r:?}");
    // `rp` is hidden; the pair is one 20px base with its annotation above.
    let (b, s, t) = (rect(&doc, "b"), rect(&doc, "s"), rect(&doc, "t"));
    assert!(near(b.w, 60.0, 2.0) && near(s.w, 20.0, 1.0), "{b:?} {s:?}");
    assert!(t.y + t.h <= s.y + 2.0 && near(t.x + t.w / 2.0, 30.0, 0.5), "{t:?} {s:?}");
}

#[test]
fn ruby_lines_break_between_pairs_not_inside_them() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}body{font:20px sans-serif}p{width:50px}</style>
        <p id=p>あ<ruby id=r>漢字<rt>かんじ</rt></ruby></p>", 400.0);
    // Chrome 154: `あ` on one line, the two-character pair on the next.
    let r = rect(&doc, "r");
    assert!(near(r.x, 0.0, 0.5) && near(r.w, 40.0, 2.0), "{r:?}");
}

#[test]
fn vertical_ruby_does_not_crash() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<!doctype html><div style='writing-mode:vertical-rl;height:200px'>あ<ruby>漢字<rt>かんじ</rt></ruby>い</div>", 400.0);
    let mut pm = tiny_skia::Pixmap::new(100, 220).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
}


#[test]
fn the_annotation_paints_above_its_base() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(PAGE, 400.0);
    let mut pm = tiny_skia::Pixmap::new(400, 80).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let (t, r) = (rect(&doc, "t"), rect(&doc, "r"));
    let ink = |x0: f32, x1: f32, y0: f32, y1: f32| {
        let mut rows = (y0 as u32..y1 as u32).filter(|&y| (x0 as u32..x1 as u32).any(|x| {
            let p = pm.pixel(x, y).unwrap();
            (p.red() as u32 + p.green() as u32 + p.blue() as u32) / 3 < 160
        }));
        let first = rows.next();
        (first, rows.last().or(first))
    };
    let (Some(annotation_top), Some(annotation_bottom)) = ink(t.x, t.x + t.w, t.y, t.y + t.h) else {
        panic!("no annotation ink in {t:?}");
    };
    let (Some(base_top), Some(base_bottom)) = ink(r.x, r.x + r.w, t.y + t.h, r.y + r.h) else {
        panic!("no base ink in {r:?}")
    };
    // Small kana over the base glyphs, not beside them.
    assert!(annotation_bottom < base_top && annotation_bottom - annotation_top < base_bottom - base_top,
        "{annotation_top}..{annotation_bottom} over {base_top}..{base_bottom}");
}

#[test]
fn computed_display_stays_ruby() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(PAGE, 400.0);
    for (id, display) in [("r", "ruby"), ("t", "ruby-text")] {
        let node = doc.get_element_by_id(id).unwrap();
        assert_eq!(doc.computed_style_property(node, "display"), display);
    }
}

#[test]
fn hiding_and_restoring_annotations_relayouts_the_line() {
    // Reading sites toggle furigana with a class; the pair items must not be
    // reused stale either way.
    let page = PAGE.replace("</style>", ".off rt{display:none}</style>");
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(&page, 400.0);
    let h = doc.get_element_by_id("h").unwrap();
    let geometry = |doc: &crate::types::Document| (rect(doc, "h").h, rect(doc, "h").w);
    let annotated = geometry(&doc);
    doc.set_class_name(h, "off");
    renderer.layout_engine().layout(&mut doc, 400.0);
    let (line, width) = geometry(&doc);
    assert!(line < annotated.0 - 5.0 && near(width, 120.0, 1.0), "hidden: {line}×{width} vs {annotated:?}");
    doc.set_class_name(h, "");
    renderer.layout_engine().layout(&mut doc, 400.0);
    assert_eq!(geometry(&doc), annotated);
}

#[test]
fn a_stray_annotation_does_not_stop_its_paragraph_wrapping() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}body{font:20px sans-serif}p{width:100px}</style>
        <p id=p>aaa bbb ccc ddd eee<rt>x</rt></p>", 400.0);
    assert!(rect(&doc, "p").h > 50.0, "{:?}", rect(&doc, "p"));
}

#[test]
fn ruby_position_under_hangs_the_annotation_below_its_base() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(&PAGE.replace("<div id=h style='left:10px;top:10px'>",
        "<div id=h style='left:10px;top:10px;ruby-position:under'>"), 400.0);
    // Chrome 154: base 30,15,40.8×23 (5px of the line above it), annotation
    // at y 35 (its top 3px inside the base's content area; ours abuts it),
    // line 37px.
    let (r, t, h) = (rect(&doc, "r"), rect(&doc, "t"), rect(&doc, "h"));
    assert!(t.y >= r.y + r.h - 4.0 && t.y <= r.y + r.h + 1.0, "annotation under the base: {t:?} {r:?}");
    assert!(near(r.y, 15.0, 3.0) && near(t.x + t.w / 2.0, r.x + r.w / 2.0, 0.5), "base {r:?}");
    // Ours is 40px: the annotation abuts the base instead of overlapping it
    // by 3px. Its content area ends on the line's bottom; the box's
    // half-leading (our 15px box around 12px of glyphs) stands outside it.
    let half_leading = ((t.h - 12.0) / 2.0).max(0.0);
    assert!(h.h >= 36.0 && h.h <= 41.0 && t.y + t.h - half_leading <= h.y + h.h + 0.5, "line {h:?} holds {t:?}");
}

#[test]
fn ruby_position_parses_the_spec_grammar() {
    // css-ruby-1 §3.1. Chrome 154 accepts only `over | under`; the spec
    // (and WPT) also take `alternate` and `inter-character`.
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<!doctype html><body>
        <i id=a style='ruby-position:under'><b id=b></b></i><i id=c style='ruby-position:under alternate'></i>
        <i id=d style='ruby-position:inter-character'></i><i id=e style='ruby-position:left'></i>", 400.0);
    for (id, value) in [("a", "under"), ("b", "under"), ("c", "alternate under"), ("d", "inter-character"), ("e", "alternate")] {
        let node = doc.get_element_by_id(id).unwrap();
        assert_eq!(doc.computed_style_property(node, "ruby-position"), value, "#{id}");
    }
}

/// In a right-to-left line each annotation centres on its own base.
/// css-text-4 §9 `text-autospace: normal` (the initial value) puts 1/8em
/// between `日` and the Hebrew `ב` after the ruby; that zero-length spacer
/// belongs to the base text, so with autospace on the base box gains a
/// 2.5px fragment beside `ב`, outside the pair. Chrome 154 computes
/// `text-autospace: no-autospace` here (its initial value differs from the
/// spec's), so the comparison with its geometry turns autospace off.
#[test]
fn rtl_annotations_centre_on_their_bases() {
    // Chrome 154: `t` 156.3 over `r` 156.3 (both 40.8 wide), and the 70px
    // `t2` centred at 114.3 over its base text (centre 114.3).
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}body{font:20px sans-serif;text-autospace:no-autospace}div{position:absolute}</style>
        <div id=h dir=rtl style='left:10px;top:10px;width:200px'>א<ruby id=r>漢字<rt id=t>かんじ</rt></ruby>ב<ruby id=r2><rb id=b2>日</rb><rt id=t2>にちようびです</rt></ruby>ג</div>", 400.0);
    // The wide pair's base is its `rb`: the ruby element's own rect in a
    // bidi line also spans its bidi-placed start edge at the pair's far
    // side (ruby row, open).
    for (base, annotation) in [("r", "t"), ("b2", "t2")] {
        let (r, t) = (rect(&doc, base), rect(&doc, annotation));
        assert!(near(t.x + t.w / 2.0, r.x + r.w / 2.0, 0.5) && t.y + t.h <= r.y + 2.0, "{t:?} over {r:?}");
    }
    let (r, r2) = (rect(&doc, "r"), rect(&doc, "r2"));
    assert!(r.x > r2.x + 40.0 && near(r.x + r.w, 196.0, 3.0), "pairs run right to left: {r:?} {r2:?}");
}

#[test]
fn ruby_align_places_a_short_annotation_across_its_base() {
    // Chrome 154: the annotation box spans the 82px base for every value.
    // Its two 10px kana sit at 10/20 (`start`), 41/51 (`center`) and 10/82
    // (`space-between`); `space-around` puts them at 20.5/71.5 where the
    // spec's half-gap ends give 25.5/66.5 (ours).
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}body{font:20px sans-serif}div{position:absolute;left:10px}</style>
        <div style='top:10px'><ruby id=r1>漢字漢字<rt id=t1>かん</rt></ruby></div>
        <div style='top:60px;ruby-align:start'><ruby id=r2>漢字漢字<rt id=t2>かん</rt></ruby></div>
        <div style='top:110px;ruby-align:center'><ruby id=r3>漢字漢字<rt id=t3>かん</rt></ruby></div>
        <div style='top:160px;ruby-align:space-between'><ruby id=r4>漢字漢字<rt id=t4>かん</rt></ruby></div>", 400.0);
    for (i, align) in ["space-around", "start", "center", "space-between"].into_iter().enumerate() {
        let (r, t) = (rect(&doc, &format!("r{}", i + 1)), rect(&doc, &format!("t{}", i + 1)));
        assert!(near(t.x, r.x, 0.5) && near(t.w, r.w, 0.5), "{align}: box {t:?} over {r:?}");
        let node = doc.get_box_by_id(doc.get_element_by_id(&format!("t{}", i + 1)).unwrap()).unwrap();
        let line = &node.layout.line_cache[0];
        let at = |byte: usize| line.x + line.text_x_offset + line.char_x[byte] - r.x;
        let (first, second) = (at(0), at(3));
        let expected = match align {
            "start" => (0.0, 10.0),
            "center" => ((r.w - 20.0) / 2.0, (r.w - 20.0) / 2.0 + 10.0),
            "space-between" => (0.0, r.w - 10.0),
            _ => ((r.w - 20.0) / 4.0, r.w - 10.0 - (r.w - 20.0) / 4.0),
        };
        assert!(near(first, expected.0, 1.0) && near(second, expected.1, 1.0),
            "{align}: kana at {first}, {second}; expected {expected:?} in {r:?}");
    }
}

#[test]
fn ruby_align_parses_the_spec_grammar() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<!doctype html><body><i id=a style='ruby-align:start'><b id=b></b></i>
        <i id=c style='ruby-align:space-between'></i><i id=d style='ruby-align:left'></i>", 400.0);
    for (id, value) in [("a", "start"), ("b", "start"), ("c", "space-between"), ("d", "space-around")] {
        let node = doc.get_element_by_id(id).unwrap();
        assert_eq!(doc.computed_style_property(node, "ruby-align"), value, "#{id}");
    }
}

#[test]
fn a_wider_annotation_overhangs_neighbouring_text() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}body{font:20px sans-serif}div{position:absolute;left:10px;white-space:nowrap}</style>
        <div style='top:0'><span id=a1>あ</span><ruby>日<rt id=t1>にちようびです</rt></ruby><span id=e1>う</span></div>
        <div style='top:40px'><span id=a3>i</span><ruby>日<rt>にちようびです</rt></ruby><span id=e3>i</span></div>
        <div style='top:80px'><ruby>日<rt>にちようびです</rt></ruby><ruby><span id=b6>日</span><rt>にちようびです</rt></ruby><span id=e6>x</span></div>
        <div style='top:120px'><span id=a7 style='font-size:30px'>あ</span><ruby>日<rt>にちようびです</rt></ruby><span id=e7 style='font-size:10px'>う</span></div>
        <div style='top:170px'><span id=a8>あ</span><ruby>日<rt style='font-size:20px'>にちようびです</rt></ruby><span id=e8>う</span></div>
        <div style='top:210px'><img id=a9 width=20 height=20><ruby>日<rt>にちようびです</rt></ruby><b id=e9>う</b></div>
        <div id=w style='top:250px'>あ<ruby>日<rt>にちようびです</rt></ruby>う</div>", 600.0);
    let gap = |a: &str, e: &str| rect(&doc, e).x - (rect(&doc, a).x + rect(&doc, a).w);
    // Chrome 154: 5px (half the 10px annotation font) on each side.
    assert!(near(gap("a1", "e1"), 60.0, 1.0), "{}", gap("a1", "e1"));
    let (a1, t1) = (rect(&doc, "a1"), rect(&doc, "t1"));
    assert!(near(t1.x, a1.x + a1.w - 5.0, 1.0), "{t1:?} {a1:?}");
    // At most half the neighbour's width: 'i' is 4.5px, so the pair is 65.5.
    let i = rect(&doc, "a3").w;
    assert!(near(gap("a3", "e3"), 70.0 - i, 1.0), "{} {i}", gap("a3", "e3"));
    // Not onto another ruby; text after the second still takes 5px.
    let (b6, e6) = (rect(&doc, "b6"), rect(&doc, "e6"));
    assert!(near(b6.x, 10.0 + 70.0 + 25.0, 1.0) && near(e6.x, b6.x + b6.w + 20.0, 1.0), "{b6:?} {e6:?}");
    // Not onto text larger than the base: only the 10px side overhangs.
    assert!(near(gap("a7", "e7"), 65.0, 1.0), "{}", gap("a7", "e7"));
    // Not when the annotation font is as large as the base's.
    assert!(near(gap("a8", "e8"), 140.0, 2.0), "{}", gap("a8", "e8"));
    // Not onto an image; text in a following inline still counts.
    assert!(near(gap("a9", "e9"), 65.0, 1.0), "{}", gap("a9", "e9"));
    // Shrink-to-fit widths count the overhang too (Chrome: 100px).
    assert!(near(rect(&doc, "w").w, 100.0, 1.0), "{:?}", rect(&doc, "w"));
}

#[test]
fn emphasis_marks_skip_annotations_and_stand_beyond_them() {
    use crate::renderer::display_list::PaintCmd;
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}body{font:40px sans-serif}div{position:absolute;left:10px;text-emphasis:circle red}</style>
        <div style='top:30px'>あ<ruby id=r>漢字<rt id=t>かんじ</rt></ruby>い</div>
        <div style='top:130px;text-emphasis-position:under right'>あ<ruby id=r2 style='ruby-position:under'>漢字<rt id=t2>かんじ</rt></ruby>い</div>", 400.0);
    let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 400.0, 300.0);
    // Chrome 154: four marks a line (あ, 漢, 字, い), none on the kana.
    let marks: Vec<(f32, f32)> = list.commands.iter().filter_map(|command| match command {
        PaintCmd::Text { text, x, y, .. } if text == "\u{25CF}" => Some((*x, *y)),
        _ => None,
    }).collect();
    assert_eq!(marks.len(), 8, "{marks:?}");
    let (r, t) = (rect(&doc, "r"), rect(&doc, "t"));
    let over: Vec<(f32, f32)> = marks.iter().copied().filter(|(_, y)| *y < 100.0).collect();
    let (base, plain): (Vec<(f32, f32)>, Vec<(f32, f32)>) = over.into_iter().partition(|(x, _)| *x > r.x && *x < r.x + r.w);
    assert!(base.len() == 2 && base.iter().all(|(_, y)| *y + 10.0 <= t.y + 1.0), "{base:?} above {t:?}");
    assert!(plain.len() == 2 && plain.iter().all(|(_, y)| *y > base[0].1 + 10.0), "{plain:?} {base:?}");
    let (r2, t2) = (rect(&doc, "r2"), rect(&doc, "t2"));
    let under: Vec<_> = marks.iter().filter(|(x, y)| *y > 100.0 && *x > r2.x && *x < r2.x + r2.w).collect();
    // Below the annotation's content area: its box's half-leading (the
    // kana fallback face's taller line) stands outside it, as when a `●`
    // annotation stacks there (WPT `text-emphasis-ruby-002`).
    assert!(under.len() == 2 && under.iter().all(|(_, y)| *y >= t2.y + t2.h - 5.0 && *y < t2.y + t2.h + 1.0),
        "{under:?} below {t2:?}");
}

#[test]
fn an_annotation_outside_a_ruby_gets_an_anonymous_ruby() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}body{font:20px sans-serif}div{position:absolute}</style>
        <div><span id=s>ab<rt id=t>xyz</rt></span><span id=c>cd</span></div>
        <div style='top:50px'><ruby><span id=u>漢<rt id=v>かん</rt></span></ruby></div>
        <div style='top:100px'>ab<rt id=w>xyz</rt><span id=d>cd</span></div>", 400.0);
    // css-ruby-1 §2.2 (WPT ruby-box-generation-005): an annotation whose
    // parent is not a ruby is wrapped in an anonymous ruby over an empty
    // base, so it stands above the line after the preceding text and the
    // following text starts after it (Chrome 154 keeps it on the line).
    let (s, t, c) = (rect(&doc, "s"), rect(&doc, "t"), rect(&doc, "c"));
    assert!(t.x >= s.x + 15.0 && t.y + t.h < c.y + c.h / 2.0, "{t:?} after {s:?}, above {c:?}");
    // The empty base is padded to the annotation's width, less up to half
    // the annotation's em of overhang (5px) onto the text on either side.
    assert!(c.x >= t.x + t.w - 5.5 && t.x >= s.x + 22.0 - 5.5, "{c:?} after {t:?}");
    let (u, v) = (rect(&doc, "u"), rect(&doc, "v"));
    assert!(v.x >= u.x + 15.0 && v.y + v.h < u.y + u.h / 2.0, "{v:?} after {u:?}");
    let (w, d) = (rect(&doc, "w"), rect(&doc, "d"));
    assert!(w.x >= 15.0 && w.y + w.h < d.y + d.h / 2.0 && d.x >= w.x + w.w - 5.5, "{w:?} before {d:?}");
}

#[test]
fn rb_bases_pair_by_position_as_in_html() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}body{font:20px sans-serif}div{position:absolute}</style>
        <div>あ<ruby><rb id=b1>漢</rb><rb id=b2>字</rb><rt id=t1>かん</rt><rt id=t2>じ</rt></ruby>い</div>
        <div style='top:50px'>あ<ruby>漢<rt id=v1>かん</rt>字<rt id=v2>じ</rt></ruby>い</div>", 400.0);
    // css-ruby-1 §2.3 tabular pairing (WPT `ruby-annotation-pairing-001`):
    // each annotation centres over the base of its index. Chrome 154 instead
    // spans the first annotation over both bases and puts the second over
    // an empty base after them.
    let (b1, b2, t1, t2) = (rect(&doc, "b1"), rect(&doc, "b2"), rect(&doc, "t1"), rect(&doc, "t2"));
    let centre = |r: crate::types::Rect| r.x + r.w / 2.0;
    assert!(near(centre(t1), centre(b1), 1.0), "{t1:?} over {b1:?}");
    assert!(near(centre(t2), centre(b2), 1.0) && t2.x >= t1.x + t1.w - 0.5, "{t2:?} over {b2:?} after {t1:?}");
    // Several pairs in one ruby: each annotation spans its own base
    // (Chrome: 30 and 50.4, each 20.4 wide).
    let (v1, v2) = (rect(&doc, "v1"), rect(&doc, "v2"));
    assert!(near(v1.x, 20.0, 1.5) && near(v1.w, 20.0, 1.5), "{v1:?}");
    assert!(near(v2.x, 40.0, 1.5) && near(v2.w, 20.0, 1.5), "{v2:?}");
}

#[test]
fn a_pair_at_a_line_start_does_not_overhang() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}body{font:20px sans-serif}div{position:absolute;left:10px;width:80px}</style>
        <div>ああ<ruby id=r>日<rt id=t>にちようびです</rt></ruby>うう</div>", 400.0);
    // Chrome 154: the pair wraps to the second line, starts it unshortened
    // (Chrome: annotation at 10, pair 65px as only its end overhangs).
    let (r, t) = (rect(&doc, "r"), rect(&doc, "t"));
    assert!(near(t.x, 10.0, 1.0) && near(r.x, 35.0, 1.0), "{t:?} {r:?}");
}

/// css-ruby-1 §4 in a vertical-rl line: `over` is the line's right side, so
/// the annotation stands to the right of its base. Chrome 156
/// (`$S/to/vruby.html`, 20px/40px Arial, 10px `rt`): ruby 9,20,22×40,
/// annotation 29.5,20,11×40.
#[test]
fn vertical_annotations_stand_to_the_right_of_their_bases() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>body{margin:0} #c{writing-mode:vertical-rl;height:200px;\
        font:20px/40px Arial} rt{font-size:10px}</style><div id=c>あ<ruby id=r>漢字<rt id=t>かんじ</rt></ruby>う</div>", 400.0);
    let (r, t) = (rect(&doc, "r"), rect(&doc, "t"));
    assert!(near(r.x, 9.0, 1.0) && near(r.y, 20.0, 1.5) && near(r.w, 22.0, 1.0) && near(r.h, 40.0, 1.5), "base {r:?}");
    // `rt { line-height: normal }` uses the annotation font's line box.
    assert!(t.x >= r.x + r.w - 5.0 && near(t.x + t.w, 40.5, 2.0), "annotation right of base: {t:?} vs {r:?}");
    assert!(near(t.y, r.y, 1.0) && near(t.h, r.h, 1.0), "annotation spans its base's inline extent: {t:?} vs {r:?}");
}


/// css-text-decor-4 §3.5: marks lifted beyond an annotation still grow the
/// line on their side. Chrome 156 (`$S/to/emr.html`, 20px sans-serif): a
/// ruby line is 36px, 46px with `text-emphasis` over it, and an emphasised
/// line without ruby 35px.
#[test]
fn emphasis_marks_beyond_an_annotation_grow_the_line() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>body{margin:0}div{font:20px sans-serif;position:absolute}</style>\
        <div id=a style='top:0'>あ<ruby>漢<rt>かん</rt></ruby>字</div>\
        <div id=b style='top:100px;text-emphasis:filled sesame'>あ<ruby>漢<rt>かん</rt></ruby>字</div>\
        <div id=c style='top:200px;text-emphasis:filled sesame'>あ漢字</div>", 400.0);
    let (a, b, c) = (rect(&doc, "a").h, rect(&doc, "b").h, rect(&doc, "c").h);
    eprintln!("emphasis ruby lines a={a} b={b} c={c}");
    assert!(near(a, 36.0, 3.0) && near(c, 35.0, 2.0), "a={a} c={c}");
    // The marks' box (the primary face's ascent + descent at half the base
    // size, 12px here) stands on the annotation's content area, as a `●`
    // annotation over the ruby would (WPT `text-emphasis-ruby-001`): 49px,
    // where Chrome adds half an em (46px).
    assert!(near(b, 46.0, 3.5) && b > a + 9.0, "marks over the annotation grow the line: a={a} b={b}");
}

/// The same in vertical-rl, where the marks and the annotation stand on the
/// right. Chrome 156 (`$S/to/emv.html`): columns of 35.5, 46 and 36px.
#[test]
fn emphasis_marks_beyond_a_vertical_annotation_widen_the_column() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>body{margin:0}div{font:20px sans-serif;writing-mode:vertical-rl;\
        height:200px;position:absolute;top:0}</style>\
        <div id=a style='left:0'>あ<ruby>漢<rt>かん</rt></ruby>字</div>\
        <div id=b style='left:100px;text-emphasis:filled sesame'>あ<ruby>漢<rt>かん</rt></ruby>字</div>\
        <div id=c style='left:200px;text-emphasis:filled sesame'>あ漢字</div>", 400.0);
    let (a, b, c) = (rect(&doc, "a").w, rect(&doc, "b").w, rect(&doc, "c").w);
    eprintln!("vertical emphasis ruby columns a={a} b={b} c={c}");
    assert!(near(a, 35.5, 3.0) && near(c, 36.0, 2.0), "a={a} c={c}");
    assert!(near(b, 46.0, 2.5) && b > a + 7.0, "marks over the annotation widen the column: a={a} b={b}");
}

/// css-ruby-1 §4.4 `ruby-overhang`. Chrome 156 (`$S/to/rov.html`, 20px,
/// `あ　<ruby>あ<rt>ああああああああああ</ruby>　あ`): `auto` 170px (5px a
/// side onto the spaces), `spaces` 140px (each 20px space fully under the
/// annotation). `none` keeps both pads, 180px, as WPT `ruby-overhang-none`
/// expects; Chrome 156 measured 140 there.
#[test]
fn ruby_overhang_auto_none_and_spaces() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<!doctype html><style>body{margin:0}div{font-size:20px;display:inline-block}\
        ruby{ruby-align:center}</style><body lang=ja>\
        <div id=a>あ　<ruby style='ruby-overhang:spaces'>あ<rt>ああああああああああ</ruby>　あ</div><br>\
        <div id=b>あ　<ruby style='ruby-overhang:none'>あ<rt>ああああああああああ</ruby>　あ</div><br>\
        <div id=c>あ　<ruby>あ<rt>ああああああああああ</ruby>　あ</div><br>\
        <div id=d style='ruby-overhang:none'>あ　<ruby>あ<rt>ああああああああああ</ruby>　あ</div>\
        <div id=f style='display:block;width:max-content'>あ　<ruby>あ<rt>ああああああああああ</ruby>　あ</div>", 600.0);
    let w = |id| rect(&doc, id).w;
    eprintln!("ruby-overhang widths spaces={} none={} auto={} inherited-none={}", w("a"), w("b"), w("c"), w("d"));
    assert!(near(w("a"), 140.0, 1.5) && near(w("b"), 180.0, 1.5) && near(w("c"), 170.0, 1.5) && near(w("d"), 180.0, 1.5));
    // `width: max-content` measures the same pair items (it used to skip
    // the annotation and size to the bases alone, 100px).
    assert!(near(w("f"), 170.0, 1.5), "max-content block {}", w("f"));
    let mut style = |id| { let node = doc.get_element_by_id(id).unwrap(); doc.computed_style_property(node, "ruby-overhang") };
    assert_eq!((style("a"), style("d")), ("auto".to_owned(), "none".to_owned()), "inherited, initial auto");
}

/// css-ruby-1 §5.1 applies `ruby-align` to a base narrower than its
/// annotation as well. Chrome 156 (`$S/to/rba2.html`, 20px 漢字 under a 120px
/// annotation): the second base character at 79.8 (`space-around`, the
/// initial value), 20.4 (`start`), 99.6 (`space-between`), 60 (`center`);
/// `X X X` under a wider annotation spreads over its two spaces evenly.
#[test]
fn ruby_align_spreads_a_base_narrower_than_its_annotation() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>body{margin:0;font:20px sans-serif}rt{font-size:20px}</style>\
        <div><ruby>漢<span id=a1>字</span><rt>かんじかんじ</rt></ruby></div>\
        <div><ruby style='ruby-align:start'>漢<span id=a2>字</span><rt>かんじかんじ</rt></ruby></div>\
        <div><ruby style='ruby-align:space-between'>漢<span id=a3>字</span><rt>かんじかんじ</rt></ruby></div>\
        <div><ruby style='ruby-align:center'>漢<span id=a4>字</span><rt>かんじかんじ</rt></ruby></div>\
        <div style='font:16px/3 monospace'><ruby style='ruby-align:space-between'>X <span id=a5>X</span> \
        <span id=a6>X</span><rt style='font-size:16px'>XXXXXXXXXX</rt></ruby></div>", 600.0);
    let x = |id| rect(&doc, id).x;
    eprintln!("base ruby-align a1..a6 {:?}", ["a1", "a2", "a3", "a4", "a5", "a6"].map(x));
    assert!(near(x("a1"), 80.0, 1.5) && near(x("a2"), 20.0, 1.5) && near(x("a3"), 100.0, 1.5) && near(x("a4"), 60.0, 1.5));
    assert!(near(x("a6") - x("a5"), x("a5"), 1.5), "X X X spreads evenly over its spaces");
}

/// css-ruby-1 §3.4: forced line breaks inside a ruby are suppressed (WPT
/// `ruby-line-break-suppression-001`). Chrome 156 (`$S/to/rbr.html`, 20px
/// monospace): `<ruby>a<br>b</ruby>` is one 24px line; a stray `<rt>` keeps
/// its break.
#[test]
fn forced_breaks_inside_a_ruby_are_suppressed() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>body{margin:0;font:20px/24px monospace}div{display:inline-block}</style>\
        <div id=a><ruby>a<br>b</ruby></div><br><div id=b><span>a<br>b</span></div>", 600.0);
    let (a, b) = (rect(&doc, "a"), rect(&doc, "b"));
    eprintln!("ruby br a={a:?} b={b:?}");
    assert!(near(a.h, 24.0, 1.0) && near(b.h, 48.0, 1.0), "a={a:?} b={b:?}");
}

#[test]
#[ignore]
fn probe_ruby_overhang_geometry() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>body{margin:0}div{font-size:20px;display:inline-block}\
        ruby{ruby-align:center}</style><body lang=ja>\
        <div id=a style='display:block;width:max-content'>あ　<ruby id=r style='ruby-overhang:spaces'>あ<rt id=t>ああああああああああ</ruby>　あ</div>\
        <div id=c style='display:block;width:max-content'>あ<ruby id=r2>日<rt id=t2>にちようびです</ruby>う</div>\
        <div id=e style='display:block;width:max-content'>あ　<ruby>あ<rt>ああ</ruby>　あ</div>", 600.0);
    for id in ["a", "r", "t", "c", "r2", "t2", "e"] { eprintln!("{id} {:?}", rect(&doc, id)); }
}

#[test]
#[ignore]
fn probe_ruby_block_annotation_geometry() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>ruby{line-height:0}rt{font-size:100%}rb{font-size:0}rb>div{width:160px}</style>\
        <body style='font:16px/3 monospace'><ruby id=r style='ruby-align:center'>\n  \
        <rb id=b><div id=d></div><rt id=t>X X X</rt>\n</ruby><br>", 800.0);
    for id in ["r", "b", "t", "d"] { eprintln!("{id} {:?}", rect(&doc, id)); }
    fn dump(node: &crate::types::WebCore, depth: usize) {
        eprintln!("tree {}{} {:?} {:?}", "  ".repeat(depth), node.tag, node.style.box_.display, node.layout.border_rect);
        for child in &node.children { dump(child, depth + 1); }
    }
    dump(&doc.root, 0);
}

#[test]
fn an_annotation_start_tag_closes_an_open_base() {
    // HTML §13.2.6.4.7 (WPT ruby-align-001): `<rb>X<rt>` makes the rt the
    // ruby's child, so it pairs over the base instead of following it.
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>rt>div{width:160px}</style>\
        <body style='font:16px monospace'><ruby><rb id=b>X X X<rt id=t><div></div></rt></ruby>\
        <ruby><rb>z<rtc id=c>y</rtc></ruby>", 800.0);
    let (b, t) = (rect(&doc, "b"), rect(&doc, "t"));
    // The 160px annotation starts the line; the base centres under it.
    assert!(near(t.x, 8.0, 0.5) && near(b.x - t.x, (160.0 - b.w) / 2.0, 0.5), "base {b:?} annotation {t:?}");
    let parent = |id: &str| doc.get_element_by_id(id).and_then(|n| doc.parent_element(n))
        .and_then(|n| doc.tag_name(n)).map(str::to_ascii_lowercase);
    assert_eq!(parent("t").as_deref(), Some("ruby"));
    assert_eq!(parent("c").as_deref(), Some("ruby"));
}

#[test]
#[ignore]
fn probe_ruby_file_heights() {
    // WC_RUBY_FILES: absolute paths separated by ':'.
    for path in std::env::var("WC_RUBY_FILES").unwrap_or_default().split(':').filter(|p| !p.is_empty()) {
        let html = std::fs::read_to_string(path).unwrap();
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html(&html, 800.0);
        let body = &doc.root.children.iter().find(|c| c.tag == "html").unwrap_or(&doc.root);
        fn walk(node: &crate::types::WebCore, depth: usize, out: &mut Vec<String>) {
            if node.tag == "ruby" { out.push(format!("{:?}", node.layout.border_rect)); }
            if node.tag == "div" { out.push(format!("div w={}", node.layout.border_rect.w)); }
            for child in &node.children { walk(child, depth + 1, out); }
        }
        let mut rubies = Vec::new();
        walk(&doc.root, 0, &mut rubies);
        eprintln!("FILE {path} root {:?}", body.layout.margin_rect);
        for (i, r) in rubies.iter().enumerate() { eprintln!("  {i} {r}"); }
        if let Ok(want) = std::env::var("WC_RUBY_DUMP") {
            let want: usize = want.parse().unwrap();
            fn find<'a>(node: &'a crate::types::WebCore, n: &mut usize, want: usize) -> Option<&'a crate::types::WebCore> {
                if node.tag == "ruby" { if *n == want { return Some(node) } *n += 1; }
                node.children.iter().find_map(|c| find(c, n, want))
            }
            fn dump(node: &crate::types::WebCore, depth: usize) {
                eprintln!("  tree {}{} {:?} {:?}", "  ".repeat(depth), node.tag, node.style.box_.display, node.layout.border_rect);
                for child in &node.children { dump(child, depth + 1); }
            }
            if let Some(ruby) = find(&doc.root, &mut 0, want) { dump(ruby, 0); }
        }
    }
}

#[test]
fn start_aligned_annotation_starts_with_its_base() {
    // WPT ruby-overhang-spaces-align-001: `ruby-align: start` puts the base
    // at the annotation's start; the annotation is not re-centred on it.
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>ruby{ruby-overhang:spaces;ruby-align:start}\
        div{font-size:20px;width:max-content}</style><body lang=ja>\
        <div id=d>あ<ruby id=r>あ<rt id=t>ああああああ</ruby>\u{3000}あ</div>", 800.0);
    let (ruby, rt, line) = (rect(&doc, "r"), rect(&doc, "t"), rect(&doc, "d"));
    assert!(near(rt.x, ruby.x, 0.5), "annotation at {} but base at {}", rt.x, ruby.x);
    assert!(near(line.w, 100.0, 0.5), "line is {} wide", line.w);
}

#[test]
fn space_around_counts_each_space_twice_and_drops_leading_white_space() {
    // WPT ruby-align-space-around: `X X X` under a 160px annotation has four
    // opportunities (one each side of a space), so the base starts
    // (160 - natural) / 5 / 2 after the annotation; the white space between
    // `<ruby>` and `<rb>` at the line start is trimmed, not padded.
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>body{font:16px/3 sans-serif}rt>div{width:160px}</style>\
        <ruby style=ruby-align:space-around>\n  <rb id=b>X X X</rb><rt id=t><div></div></rt>\n</ruby><br>\
        <span id=n>X X X</span>", 800.0);
    let (base, annotation, natural) = (rect(&doc, "b"), rect(&doc, "t"), rect(&doc, "n").w);
    let lead = (160.0 - natural) / 10.0;
    assert!(near(base.x - annotation.x, lead, 0.75), "base at {} after annotation {}, want {lead}", base.x, annotation.x);
    assert!(near(annotation.x, rect(&doc, "n").x, 0.5), "pair starts at the line start: {annotation:?}");
}

#[test]
fn chinese_annotations_centre_and_bopomofo_shrinks() {
    // css-ruby-1 Appendix A (WPT ruby-lang-specific-style-001).
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><body style=font-size:20px>\
        <p lang=ja><ruby>漢<rt id=ja>かん</rt></ruby></p><p lang=zh-CN><ruby>汉<rt id=cn>hàn</rt></ruby></p>\
        <p lang=zh-TW><ruby>漢<rt id=tw>ㄏㄢˋ</rt></ruby></p>", 800.0);
    let style = |id: &str| doc.find_webcore(doc.get_element_by_id(id).unwrap()).unwrap().style.clone();
    assert_eq!(style("ja").text.ruby_align, "space-around");
    assert_eq!(style("cn").text.ruby_align, "center");
    assert_eq!(style("tw").text.ruby_align, "center");
    assert!(near(style("ja").font_size_px(20.0, 16.0), 10.0, 0.01));
    assert!(near(style("tw").font_size_px(20.0, 16.0), 6.0, 0.01), "zh-TW rt is 30%");
}

#[test]
fn a_base_space_hanging_at_a_line_end_does_not_shift_its_annotation() {
    // WPT collapse-trailing-whitespace: `<ruby>n <rt>n</ruby>` ending a line
    // centres its annotation over `n`; the space hangs.
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>p{font:20px/1 sans-serif;width:40px}</style><body lang=ja>\
        <p><ruby><span id=g>国</span> <rt id=a>く</rt></ruby><ruby>漢字<rt>かんじ</rt></ruby></p>", 800.0);
    let (glyph, annotation) = (rect(&doc, "g"), rect(&doc, "a"));
    let centre = |r: crate::types::Rect| r.x + r.w / 2.0;
    assert!(near(centre(annotation), centre(glyph), 0.75), "{annotation:?} over {glyph:?}");
}

#[test]
fn a_ruby_base_does_not_break_inside() {
    // WPT ruby-intrinsic-isize-001: bases break only between each other, so
    // min-content is the widest base and each base keeps its own line.
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>div{display:inline-block;font:20px/30px sans-serif;width:min-content}</style>\
        <body lang=ja><div id=r><ruby><rb>あい<rb>うえ</ruby></div>", 800.0);
    let ruby = rect(&doc, "r");
    assert!(near(ruby.w, 40.0, 0.5) && near(ruby.h, 60.0, 0.5), "two whole bases on two lines: {ruby:?}");
}

#[test]
fn an_annotation_matching_its_base_autohides() {
    // css-ruby-1 §2.5 (WPT ruby-autohide-001/-003/-004): `り` over `り` hides
    // and takes no room, even with a huge line-height, but still pairs.
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>p{font-size:20px}</style>\
        <p id=a><ruby><rb>振</rb><rb>り</rb><rb>仮</rb><rt>ふ</rt><rt id=h style=line-height:100em>り</rt><rt id=g>が</rt></ruby></p>\
        <p id=b><ruby><rb>振</rb><rb>り</rb><rb>仮</rb><rt>ふ</rt><rt></rt><rt id=r>が</rt></ruby></p>\
        <p id=c><ruby>振<rt>ふ</rt>り<rt id=i>り</rt></ruby></p>", 800.0);
    let (hidden, shown) = (rect(&doc, "a"), rect(&doc, "b"));
    assert!(near(hidden.h, shown.h, 0.5), "autohidden line {} vs empty-annotation line {}", hidden.h, shown.h);
    assert!(near(rect(&doc, "g").x, rect(&doc, "r").x, 0.5), "later pairs keep their bases");
    let pairs = |id: &str| doc.find_webcore(doc.get_element_by_id(id).unwrap()).map(|node| node.layout.ruby_autohidden);
    assert_eq!((pairs("h"), pairs("i"), pairs("g")), (Some(true), Some(true), Some(false)));
}

#[test]
fn annotations_pair_with_bases_by_index() {
    // css-ruby-1 §2.3 (WPT ruby-annotation-pairing-001, ruby-autohide-*): the
    // k-th annotation of a segment pairs with its k-th base; a lone one
    // pairs with the first base only.
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>p{font-size:40px}</style>\
        <p><ruby><rb id=w>国</rb> <rb id=z>国</rb> <rt id=a>あ</rt></ruby></p>\
        <p><ruby><rb id=b1>国</rb><rb id=b2>国</rb><rb id=b3>国</rb><rt id=t1>あ</rt><rt id=t2>い</rt><rt id=t3>う</rt></ruby></p>", 800.0);
    let centre = |id: &str| { let r = rect(&doc, id); r.x + r.w / 2.0 };
    assert!(near(centre("a"), centre("w"), 0.5), "annotation at {} but first base at {}", centre("a"), centre("w"));
    for (annotation, base) in [("t1", "b1"), ("t2", "b2"), ("t3", "b3")] {
        assert!(near(centre(annotation), centre(base), 0.5), "{annotation} at {} but {base} at {}", centre(annotation), centre(base));
    }
}

#[test]
fn spaces_overhang_covers_other_space_separators() {
    // WPT ruby-overhang-spaces-015: U+1680, U+2000–U+200A, U+202F and U+205F
    // leave room to overhang like U+0020 and U+3000, and no more.
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>ruby{ruby-overhang:spaces;ruby-align:center}\
        div{font-size:20px;width:max-content}</style><body lang=ja>\
        <div id=a>あ\u{2003}<ruby>あ<rt>ああああああ</ruby>\u{2003}あ</div>\
        <div id=b>あ<ruby>\u{2003}あ\u{2003}<rt>ああああああ</ruby>あ</div>\
        <div id=c>あ\u{2009}<ruby>あ<rt>ああああああ</ruby>\u{2009}あ</div>\
        <div id=d>あ<ruby>\u{2009}あ\u{2009}<rt>ああああああ</ruby>あ</div>", 800.0);
    for (test, reference) in [("a", "b"), ("c", "d")] {
        let (test, reference) = (rect(&doc, test).w, rect(&doc, reference).w);
        assert!(near(test, reference, 0.5), "{test} vs {reference}");
    }
}

#[test]
fn spaces_overhang_covers_a_preserved_tab_to_its_stop() {
    // WPT ruby-overhang-spaces-004/-014: a tab beside the ruby spans to its
    // stop (1ic here), not one space width, so the annotation overhangs it.
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>ruby{ruby-overhang:spaces;ruby-align:center}\
        div{font-size:20px;white-space:pre;width:max-content;tab-size:1ic}</style><body lang=ja>\
        <div id=a>あ\t<ruby>あ<rt>ああああああああああ</ruby>\tあ</div>\
        <div id=b>a\t<ruby>あ<rt>ああああああ</ruby>\ta</div>\
        <div id=c>a<ruby>\u{3000}あ\u{3000}<rt>ああああああ</ruby>a</div>", 800.0);
    let width = rect(&doc, "a").w;
    assert!(near(width, 140.0, 0.5), "tab-overhung line is {width} wide");
    // WPT ruby-overhang-spaces-013: an overhung tab keeps its width; the
    // stop after the shortened pair does not reopen it.
    let (tabs, spaces) = (rect(&doc, "b").w, rect(&doc, "c").w);
    assert!(near(tabs, spaces, 0.5), "tabs line {tabs} vs spaces line {spaces}");
}

#[test]
fn identical_rubies_overhang_their_spaces_alike() {
    // WPT `ruby-overhang-spaces-003`: the second of two identical
    // max-content lines must not reuse an intrinsic width measured without
    // the pair's overhang onto the spaces beside it.
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>ruby{ruby-overhang:spaces}\
        div{font-size:20px;width:max-content}</style><body lang=ja>\
        <div id=a>あ <ruby>あ<rt>ああああああ</ruby> あ</div>\
        <div id=b>あ <ruby>あ<rt>ああああああ</ruby> あ</div>\
        <div id=c>あ\u{a0}<ruby>あ<rt>ああああああ</ruby>\u{a0}あ</div>\
        <div id=m>あ\u{3000}あ\u{3000}あ</div>", 800.0);
    let (a, b, m) = (rect(&doc, "a"), rect(&doc, "b"), rect(&doc, "m"));
    assert!(near(a.w, b.w, 0.5), "first {a:?} second {b:?}");
    // No-break spaces are overhung too, including one that shares an item
    // with the glyph after the pair.
    let c = rect(&doc, "c");
    assert!(near(c.w, a.w, 1.0), "nbsp line {c:?} space line {a:?}");
    assert!(near(a.w, m.w, 1.0), "ruby line {a:?} measure {m:?}");
}

#[test]
#[ignore]
fn probe_ruby_overhang_tabs() {
    // WPT ruby-overhang-spaces-004/-011/-014: lines whose overhang covers
    // tabs or several ideographic spaces come out one stop too wide.
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>ruby{ruby-overhang:spaces;ruby-align:center}\
        div{font-size:20px;white-space:pre;width:max-content;tab-size:1ic}</style><body lang=ja>\
        <div id=a>あ\t<ruby>あ<rt>ああああああああああ</ruby>\tあ</div>\
        <div id=b>あ\u{3000}\u{3000}\u{3000}<ruby>あ<rt>ああああああ</ruby>\u{3000}\u{3000}\u{3000}あ</div>\
        <div id=c>あ\u{3000}\u{3000}あ\u{3000}\u{3000}あ</div>\
        <div id=d>あ\u{3000}\u{3000}\u{3000}あ\u{3000}\u{3000}\u{3000}あ</div>", 800.0);
    for id in ["a", "b", "c", "d"] { eprintln!("{id} {:?}", rect(&doc, id)); }
    for (id, line) in [("a", 0usize), ("b", 0)] {
        let node = doc.get_element_by_id(id).unwrap();
        if let Some(node) = doc.find_webcore(node) {
            for l in &node.layout.line_cache { eprintln!("{id} line {line} w={} x={}", l.width, l.x); }
        }
    }
}

#[test]
fn an_annotations_bottom_edges_separate_it_from_its_base() {
    // css-ruby-1 §3.1 interlinear layout stacks the annotation's margin box
    // (WPT `interlinear-block-margin-box`).
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>body{font:20px/1 sans-serif}</style>\
        <div><ruby><span id=b1>base</span><rt id=a1>annotation</rt></ruby></div>\
        <div><ruby><span id=b2>base</span><rt id=a2 style=padding-bottom:10px>annotation</rt></ruby></div>\
        <div><ruby><span id=b3>base</span><rt id=a3 style=margin-bottom:6px>annotation</rt></ruby></div>", 800.0);
    let gap = |a: &str, b: &str| rect(&doc, b).y - rect(&doc, a).y;
    assert!(near(gap("a2", "b2"), gap("a1", "b1") + 10.0, 0.5), "{} vs {}", gap("a2", "b2"), gap("a1", "b1"));
    assert!(near(gap("a3", "b3"), gap("a1", "b1") + 6.0, 0.5), "{} vs {}", gap("a3", "b3"), gap("a1", "b1"));
}

/// css-ruby-1 §2.1: `ruby-base`, `ruby-base-container` and
/// `ruby-text-container` parse and compute; Appendix A gives `rb`, `rbc` and
/// `rtc` those types (Chrome 156 leaves them `inline`).
#[test]
fn internal_ruby_display_types_compute() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<!doctype html><ruby><rbc id=c><rb id=b>a</rb></rbc><rtc id=t><rt>x</rt></rtc></ruby>\
        <span id=s style='display:ruby-base'>s</span><span id=f style='display:ruby-base;float:left'>f</span>", 400.0);
    for (id, display) in [("c", "ruby-base-container"), ("b", "ruby-base"), ("t", "ruby-text-container"),
        ("s", "ruby-base"), ("f", "block")]
    {
        let node = doc.get_element_by_id(id).unwrap();
        assert_eq!(doc.computed_style_property(node, "display"), display, "{id}");
    }
}

/// css-ruby-1 §2.3 (WPT `rb-display-001`): any `display: ruby-base` box is a
/// base, so two of them pair with two annotations by index.
#[test]
fn ruby_base_boxes_pair_by_index() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}body{font:40px sans-serif}.rb{display:ruby-base}</style>\
        <ruby><span class=rb id=b1>bas</span><span class=rb id=b2>bas</span><rt id=t1>T</rt><rt id=t2>T</rt></ruby>", 600.0);
    let centre = |r: crate::types::Rect| r.x + r.w / 2.0;
    let (b1, b2, t1, t2) = (rect(&doc, "b1"), rect(&doc, "b2"), rect(&doc, "t1"), rect(&doc, "t2"));
    assert!(near(centre(t1), centre(b1), 1.0) && near(centre(t2), centre(b2), 1.0), "{t1:?} {b1:?} {t2:?} {b2:?}");
}

/// css-ruby-1 §2.2 (WPT `ruby-justification-002`): consecutive bases and
/// annotations outside a ruby share one anonymous ruby, pairing by index,
/// and the white space between the bases and the annotations goes.
#[test]
fn stray_ruby_boxes_share_one_anonymous_ruby() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}body{font:40px sans-serif}div{display:inline-block}</style>\
        <div id=d>\n<rb id=b1>仮</rb><rb id=b2>名</rb>\n<rt id=t1>が</rt><rt id=t2>な</rt>\n</div><br>\
        <div id=e><rb>仮</rb><rb>名</rb><rt>が</rt><rt>な</rt></div>", 600.0);
    let centre = |r: crate::types::Rect| r.x + r.w / 2.0;
    let (b1, b2, t1, t2) = (rect(&doc, "b1"), rect(&doc, "b2"), rect(&doc, "t1"), rect(&doc, "t2"));
    assert!(near(centre(t1), centre(b1), 1.0) && near(centre(t2), centre(b2), 1.0), "{t1:?} {b1:?} {t2:?} {b2:?}");
    assert!(t1.y + t1.h <= b1.y + b1.h / 2.0, "{t1:?} over {b1:?}");
    let (d, e) = (rect(&doc, "d"), rect(&doc, "e"));
    assert!(near(d.w, e.w, 0.5), "inter-level white space removed: {d:?} {e:?}");
}

/// css-ruby-1 §2.3.1: each annotation container is a level; levels stack
/// on alternating sides by default (`ruby-position: alternate`), or on one.
#[test]
fn annotation_containers_stack_as_levels() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}body{font:40px sans-serif}div{position:absolute}</style>\
        <div><ruby><rb id=b>漢</rb><rtc><rt id=l1>かん</rt></rtc><rtc><rt id=l2>kan</rt></rtc></ruby></div>\
        <div style='top:200px'><ruby style='ruby-position:over'><rb id=c>漢</rb><rtc><rt id=m1>かん</rt></rtc>\
        <rtc><rt id=m2>kan</rt></rtc></ruby></div>", 600.0);
    let (b, l1, l2) = (rect(&doc, "b"), rect(&doc, "l1"), rect(&doc, "l2"));
    assert!(l1.y + l1.h <= b.y + b.h / 2.0 && l2.y >= b.y + b.h - 1.0, "alternate: {l1:?} over, {l2:?} under {b:?}");
    let (c, m1, m2) = (rect(&doc, "c"), rect(&doc, "m1"), rect(&doc, "m2"));
    assert!(m1.y + m1.h <= c.y + c.h / 2.0 && m2.y + m2.h <= m1.y + m1.h / 2.0 && m2.y < m1.y, "over: {m2:?} over {m1:?} over {c:?}");
    // An `rt` in an `rtc` takes the container's half size, not half again.
    assert!(near(m1.h, l1.h, 0.5) && m1.h > c.h / 3.0, "{m1:?} {c:?}");
}

/// css-ruby-1 §2.3.2 (WPT `rbc-rtc-basic-001`): an annotation container
/// holding only anonymous content is one annotation spanning its segment.
#[test]
fn a_text_container_without_annotations_spans_its_segment() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}body{font:40px sans-serif}</style>\
        <ruby><rb id=a>私</rb><rb id=b>に</rb><rtc id=s>誰</rtc></ruby>", 600.0);
    let (a, b, s) = (rect(&doc, "a"), rect(&doc, "b"), rect(&doc, "s"));
    assert!(near(s.x + s.w / 2.0, (a.x + b.x + b.w) / 2.0, 1.0) && s.y + s.h <= a.y + a.h / 2.0, "{s:?} over {a:?}..{b:?}");
}

/// WPT `empty-ruby-base-container`: an annotation over an empty base keeps
/// its full width; nothing overhangs the text beside it.
#[test]
fn an_empty_base_takes_no_overhang() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}body{font:64px/3 sans-serif}</style>\
        <div><span id=a>a</span><ruby><rt id=t>b</rt></ruby><span id=c>c</span></div>", 600.0);
    let (a, t, c) = (rect(&doc, "a"), rect(&doc, "t"), rect(&doc, "c"));
    assert!(t.x >= a.x + a.w - 0.5 && c.x >= t.x + t.w - 0.5, "{a:?} {t:?} {c:?}");
}

/// css-ruby-1 §3.4 (WPT `ruby-line-break-suppression-001`/`-003`): forced
/// breaks inside internal ruby boxes are suppressed too, and a preserved
/// segment break is a space.
#[test]
fn forced_breaks_inside_internal_ruby_boxes_are_suppressed() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>body{margin:0;font:20px/24px monospace}div{display:inline-block}</style>\
        <div id=a><rb>a<br>b</rb></div><br><div id=b><rbc>a<br>b</rbc></div><br>\
        <div id=c><ruby><span style='white-space:pre'>a\nb</span></ruby></div><br><div id=d><rt id=t>a<br>b</rt></div>", 600.0);
    for id in ["a", "b", "c"] {
        let r = rect(&doc, id);
        assert!(near(r.h, 24.0, 1.0), "{id}: {r:?}");
    }
    let c = rect(&doc, "c");
    assert!(near(c.w, 36.0, 1.0), "`a b` on one line: {c:?}");
    let t = rect(&doc, "t");
    assert!(t.h < 20.0, "one annotation line: {t:?}");
}

/// css-ruby-1 §2.2: white space at a ruby's edges and between a base and
/// its annotations is removed.
#[test]
fn inter_level_white_space_is_removed() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}body{font:20px sans-serif}div{display:inline-block}</style>\
        <div id=d>x<ruby> <rb>a</rb> <rt>q</rt> </ruby>y</div><br><div id=e>x<ruby><rb>a</rb><rt>q</rt></ruby>y</div>", 600.0);
    let (d, e) = (rect(&doc, "d"), rect(&doc, "e"));
    assert!(near(d.w, e.w, 0.5), "{d:?} {e:?}");
}

/// Removed inter-level white space has no flat text either, so a space
/// after the anonymous ruby does not collapse against it (WPT
/// `ruby-box-generation-002`: `|<rb>y</rb> <rt>z</rt> |`).
#[test]
fn removed_ruby_white_space_does_not_collapse_a_following_space() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}body{font:20px sans-serif}div{display:inline-block}</style>\
        <div id=d>|<rb>y</rb> <rt>z</rt> |</div><br><div id=e>|<rb>y</rb><rt>z</rt> |</div>", 600.0);
    let (d, e) = (rect(&doc, "d"), rect(&doc, "e"));
    assert!(near(d.w, e.w, 0.5), "{d:?} {e:?}");
}

/// css-ruby-1 §2.2.1: an in-flow block-level box directly inside a ruby or
/// an internal ruby box is inlinified and computes so (WPT
/// `ruby-inlinize-blocks-*`, `block-ruby-002`), also through inline boxes.
#[test]
fn blocks_directly_inside_ruby_boxes_are_inlinified() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>.b{display:block}.f{display:flex}.r{display:block ruby}</style>
        <ruby><div id=a>x</div><rt><div id=b class=f>y</div></rt></ruby>
        <rb><p id=c class=r>z</p></rb><ruby><span><div id=d>w</div></span></ruby>
        <ruby><div id=e style='float:left'>v</div></ruby>", 400.0);
    let display = |id: &str| doc.computed_style_property_current(doc.get_element_by_id(id).unwrap(), "display");
    assert_eq!(display("a"), "inline-block");
    assert_eq!(display("b"), "inline-flex");
    assert_eq!(display("c"), "ruby");
    assert_eq!(display("d"), "inline-block", "inlinifying recurses through inline boxes");
    assert_eq!(display("e"), "block", "floats are blockified, not inlinified");
}

/// css-ruby-1 §3: margins, padding and borders do not apply to ruby base
/// and annotation containers (WPT `ruby-box-model-001`).
#[test]
fn ruby_containers_take_no_margins_padding_or_borders() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}body{font:20px/1 monospace}
        .p{padding:100px;margin:100px;border:100px solid}</style>
        <div><ruby id=r><rbc class=p><rb id=b>b1</rb></rbc><rtc class=p><rt id=t>a1</rt></rtc></ruby></div>", 400.0);
    let (r, b, t) = (rect(&doc, "r"), rect(&doc, "b"), rect(&doc, "t"));
    assert!(near(b.x, r.x, 0.5) && b.w < 40.0, "no inline-axis box model: {r:?} {b:?}");
    assert!(near(t.y + t.h, b.y, 1.5), "the annotation still abuts its base: {t:?} {b:?}");
}

/// A ruby nested in an outer ruby's base belongs to that base: the outer
/// annotation spans the whole inner ruby and stacks above its annotations
/// (WPT `nested-ruby-pairing-001`).
#[test]
fn an_outer_annotation_spans_a_nested_ruby() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}body{font:20px sans-serif}div{position:absolute}</style>
        <div><ruby><ruby id=inner>東<rt id=t1>とう</rt>南<rt id=t2>なん</rt></ruby><rt id=outer>Southeast</rt></ruby></div>", 400.0);
    let (inner, t1, t2, outer) = (rect(&doc, "inner"), rect(&doc, "t1"), rect(&doc, "t2"), rect(&doc, "outer"));
    // Content areas stack; the inner boxes keep 1.5px of half-leading.
    assert!(outer.y + outer.h <= t1.y.min(t2.y) + 2.0, "stacks above the inner level: {outer:?} {t1:?}");
    assert!(near(outer.x + outer.w / 2.0, inner.x + inner.w / 2.0, 1.0), "centred over the inner ruby: {outer:?} {inner:?}");
}

/// `ruby-position: under`: the annotation's own margin, border and padding
/// above its content separate it from the base (WPT
/// `ruby-annotation-with-margin`).
#[test]
fn an_under_annotation_keeps_its_top_margin_from_the_base() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}body{font:10px/1 monospace}div{position:absolute}
        ruby{ruby-position:under}</style>
        <div><ruby><span id=b>base</span><rt id=t style='margin-top:10px'>annotation</rt></ruby></div>", 400.0);
    let (b, t) = (rect(&doc, "b"), rect(&doc, "t"));
    assert!(t.y >= b.y + b.h + 9.0, "10px gap below the base: {b:?} {t:?}");
}

/// Chrome 156 resets `text-indent` on annotations, so an inline-block in an
/// `rt` under an indented block is not indented (WPT `rt-text-indent-001`).
#[test]
fn annotations_reset_text_indent() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><div style='text-indent:50px'><ruby>X<rt id=t>Y</rt></ruby></div>", 400.0);
    let value = doc.computed_style_property_current(doc.get_element_by_id("t").unwrap(), "text-indent");
    assert_eq!(value, "0px");
}

/// css-ruby-1 §3.2 `ruby-position: inter-character` in horizontal text: the
/// annotation computes `vertical-rl` and stands, set vertically, right after
/// its base, centred on it, without growing the line upward.
#[test]
fn inter_character_annotations_stand_upright_after_their_bases() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}body{font:20px sans-serif}div{position:absolute}
        ruby{ruby-position:inter-character}</style>
        <div id=d><ruby><span id=b>漢</span><rt id=t>かん</rt></ruby><span id=n>字</span></div>", 400.0);
    let node = doc.get_element_by_id("t").unwrap();
    assert_eq!(doc.computed_style_property_current(node, "writing-mode"), "vertical-rl");
    let (b, t, n) = (rect(&doc, "b"), rect(&doc, "t"), rect(&doc, "n"));
    assert!(t.x >= b.x + b.w - 0.5 && n.x >= t.x + t.w - 0.5, "base, annotation, next: {b:?} {t:?} {n:?}");
    assert!(t.h > t.w, "set vertically: {t:?}");
    assert!(near(t.y + t.h / 2.0, b.y + b.h / 2.0, 3.0), "centred on the base: {t:?} {b:?}");
}

/// css-ruby-1 §3.1: annotations stand over their base level's line, so a
/// base larger than the ruby's font lifts every annotation of the ruby clear
/// of it, all to one line (WPT `ruby-base-different-size`).
#[test]
fn a_larger_base_lifts_the_rubys_annotations() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}body{font:16px/1 sans-serif}div{position:absolute}
        .a{font-size:32px}</style>
        <div><ruby><rb id=b1 class=a>X</rb><rb id=b2>X</rb><rt id=t1>x</rt><rt id=t2>x</rt></ruby></div>", 400.0);
    let (b1, t1, t2) = (rect(&doc, "b1"), rect(&doc, "t1"), rect(&doc, "t2"));
    assert!(t1.y + t1.h <= b1.y + 3.0, "clear of the large base: {t1:?} {b1:?}");
    assert!(near(t1.y, t2.y, 0.5), "one annotation line: {t1:?} {t2:?}");
}

/// A ruby's inline edges belong to its first and last bases: a
/// `min-content` box keeps them on the lines of those bases (WPT
/// `ruby-intrinsic-isize-003`).
#[test]
fn min_content_keeps_a_rubys_edges_with_its_bases() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}body{font:20px monospace}
        ruby{border-left:5px solid blue;border-right:10px solid blue;padding:0 20px 0 10px;margin:0 10px 0 20px}
        div{display:inline-block;width:min-content}</style>
        <div id=d><ruby id=r><rb>ABC<rb>DEF</ruby></div>", 400.0);
    let (d, r) = (rect(&doc, "d"), rect(&doc, "r"));
    assert!(d.w + 0.5 >= r.w + 30.0, "the box holds the ruby with its margins: {d:?} {r:?}");
}

/// css-ruby-1 §2.2.1 inlinifies through inline boxes inside a ruby (WPT
/// `ruby-inlinize-blocks-004`, `ruby-inlinize-recursive-simple`), and a
/// ruby without annotations is one base that does not break inside (WPT
/// `ruby-line-break-suppression-002`).
#[test]
fn ruby_inlinifies_through_inlines_and_an_unannotated_ruby_does_not_break() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}body{font:20px monospace}</style>
        <ruby><span><b><div id=a>x</div></b></span></ruby><span><div id=b>y</div></span>
        <div id=w style='width:1em'><ruby id=r>aaaa<div></div>bbbb</ruby></div>", 400.0);
    let display = |id: &str| doc.computed_style_property_current(doc.get_element_by_id(id).unwrap(), "display");
    assert_eq!(display("a"), "inline-block");
    assert_eq!(display("b"), "block", "outside a ruby nothing changes");
    let r = rect(&doc, "r");
    assert!(r.h < 30.0 && r.w > 90.0, "one unbroken line of eight glyphs: {r:?}");
}

/// css-display-3 §2.7: the root element is blockified, so a root
/// `display: ruby` computes to `block ruby` (WPT `root-ruby`).
#[test]
fn a_root_ruby_is_blockified_to_block_ruby() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<!doctype html><html style='display:ruby'><body>べ<rt>る</rt></body></html>", 400.0);
    let root = doc.query_selector("html").unwrap();
    assert_eq!(doc.computed_style_property(root, "display"), "block ruby");
}

/// css-ruby-1 §3.4.1: each base container is its own segment, and lines
/// may break between segments, while one unannotated container stays whole
/// (WPT `ruby-line-breaking-003`).
#[test]
fn a_ruby_breaks_between_its_base_containers() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>body{margin:0;font:20px sans-serif}div{width:50px}</style>\
        <div id=a><ruby><rbc>一</rbc><rbc>二</rbc><rbc>三</rbc><rbc>四</rbc><rbc>五</rbc><rbc>六</rbc></ruby></div>\
        <div id=b><ruby><rbc>一二三四五六</rbc></ruby></div>", 400.0);
    let a = rect(&doc, "a");
    let b = rect(&doc, "b");
    assert!(a.h >= 60.0, "six segments wrap over three lines or more: {a:?}");
    assert!(b.h < 40.0, "one base container stays on one line: {b:?}");
}

/// css-ruby-1 §3.4.2: a line may end inside a base; the annotation then
/// breaks at its own wrap opportunity nearest the base's share (WPT
/// `break-within-bases/basic`: 4 of 5 base letters take 8 of 10 annotation
/// letters), and each piece paints its slice over its part of the base.
#[test]
fn a_pair_breaks_within_its_base_and_splits_its_annotation() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>p{font:20px/1 monospace;word-break:break-all;margin:0}</style>\
        <p id=p>zzz<ruby>mmmmm<rt id=t>mmmmmmmmmm</rt></ruby>zzz</p>", 800.0);
    let char_w = rect(&doc, "t").w / 10.0;
    let doc = {
        let mut renderer = crate::Renderer::new();
        renderer.load_html(&format!("<!doctype html><style>p{{font:20px/1 monospace;word-break:break-all;margin:0;\
            width:{}px}}</style><p id=p>zzz<ruby>mmmmm<rt id=t>mmmmmmmmmm</rt></ruby>zzz</p>", char_w * 14.0 + 2.0), 800.0)
    };
    let t = doc.get_element_by_id("t").and_then(|id| doc.get_node(id)).unwrap();
    let slices = t.layout.ruby_slices().to_vec();
    assert_eq!(slices.len(), 2, "slices {slices:?}");
    assert!(near(slices[0][1], 8.0 * char_w, 0.5), "first slice {:?} (letter {char_w})", slices[0]);
    assert!(slices[1][3] > 15.0, "second slice on the next line: {:?}", slices[1]);
    let p = rect(&doc, "p");
    assert!(p.h > 55.0, "two lines with annotations: {p:?}");
}

/// A base container directly in a block ruby's line keeps the box of its
/// bases; only one holding no base content sits empty at the content origin
/// (`block-ruby-003` incremental height fix).
#[test]
fn a_block_rubys_base_container_keeps_its_box() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}body{font:20px sans-serif}\
        rbc{display:ruby-base-container}rtc{display:ruby-text-container}</style>\
        <div style='display:grid'><ruby id=g><rbc id=c>漢字</rbc><rtc><rt>かんじ</rt></rtc></ruby></div>\
        <ruby id=b style='display:block ruby'><rbc id=d>漢字</rbc><rtc><rt>かんじ</rt></rtc></ruby>", 400.0);
    for id in ["c", "d"] {
        let node = doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap();
        let rect = node.layout.margin_rect;
        assert!(rect.w > 30.0 && rect.h > 10.0, "{id}: {rect:?}");
    }
}

/// HTML §15.3.1 gives `[dir=rtl]` `unicode-bidi: isolate`, so a ruby
/// container with `dir=rtl` reorders its base like an isolated RTL span
/// (WPT `ruby-bidi-004`: Extended Arabic-Indic digits, European numbers,
/// run right to left in the base as in the annotation).
#[test]
fn a_ruby_with_dir_rtl_reorders_its_base_like_an_isolated_span() {
    let page = |base: &str| format!("<!doctype html><style>*{{margin:0}}body{{font:40px sans-serif}}\
        rt,span{{unicode-bidi:isolate}}</style><div>{base}</div>");
    let render = |html: &str| {
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html(html, 300.0);
        let mut pm = tiny_skia::Pixmap::new(300, 120).unwrap();
        renderer.render(&mut doc, &mut pm, 1.0);
        pm
    };
    let ruby = render(&page("<ruby dir=rtl>\u{6F1} \u{6F2} \u{6F3}<rt>1 2 3</rt></ruby>"));
    let span = render(&page("<ruby><span dir=rtl>\u{6F1} \u{6F2} \u{6F3}</span><rt dir=rtl>1 2 3</rt></ruby>"));
    let ltr = render(&page("<ruby><span>\u{6F1} \u{6F2} \u{6F3}</span><rt dir=rtl>1 2 3</rt></ruby>"));
    assert_eq!(ruby.data(), span.data(), "the RTL ruby's base reorders like an isolated RTL span");
    assert_ne!(ruby.data(), ltr.data(), "an LTR base reads the other way");
    let doc = crate::Renderer::new().load_html(&page("<ruby id=r dir=rtl>a<rt>b</rt></ruby>"), 300.0);
    let ruby = doc.get_node(doc.get_element_by_id("r").unwrap()).unwrap();
    assert_eq!(ruby.style.box_.unicode_bidi, crate::types::UnicodeBidi::Isolate);
    assert_eq!(ruby.style.text.direction, crate::types::Direction::RTL);
}

/// Probe (ignored): `WC_RUBY_LINES=<file>` prints each block's lines: their
/// visual segments, caret positions and the fragments of their inline boxes.
#[test]
#[ignore]
fn probe_ruby_line_geometry() {
    let Ok(path) = std::env::var("WC_RUBY_LINES") else { return };
    let html = std::fs::read_to_string(&path).unwrap();
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(&html, 800.0);
    fn dump(node: &crate::types::WebCore, depth: usize) {
        let r = node.layout.border_rect;
        println!("{}{} [{:.1},{:.1} {:.1}x{:.1}] frags={:?}", "  ".repeat(depth), node.tag, r.x, r.y, r.w, r.h,
            node.layout.box_fragments.iter().map(|r| (r.x, r.w)).collect::<Vec<_>>());
        for line in &node.layout.line_cache {
            println!("{}  line x={:.1} w={:.1} text_x_offset={:.1} range={}..{}", "  ".repeat(depth), line.x, line.width,
                line.text_x_offset, line.text_start, line.text_start + line.text_length);
            for s in &line.visual_segments {
                println!("{}    seg start={} len={} level={} x={:.1} w={:.1}", "  ".repeat(depth), s.logical_start, s.length, s.level, s.x, s.width);
            }
            println!("{}    char_x={:?}", "  ".repeat(depth), line.char_x.iter().map(|x| (x * 10.0).round() / 10.0).collect::<Vec<_>>());
        }
        for child in &node.children { dump(child, depth + 1); }
    }
    dump(&doc.root, 0);
}

/// Probe (ignored): `WC_RUBY_DUMP=<file>` prints the layout tree of a page,
/// pseudo-elements included, with each box's border rect and ruby part.
#[test]
#[ignore]
fn probe_ruby_tree_dump() {
    let Ok(path) = std::env::var("WC_RUBY_DUMP") else { return };
    let html = std::fs::read_to_string(&path).unwrap();
    let base = format!("file://{}/", std::path::Path::new(&path).parent().unwrap().display());
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html_with_base(&html, &base, 800.0, 600.0);
    fn dump(node: &crate::types::WebCore, depth: usize) {
        let r = node.layout.border_rect;
        println!("{}{} {:?} part={:?} display={:?} text={:?} [{:.1},{:.1} {:.1}x{:.1}]", "  ".repeat(depth), node.tag,
            node.used_display(), node.style.ruby_part(), node.style.box_.display,
            if node.is_text_node() || node.tag.starts_with("::") { node.text.chars().take(20).collect::<String>() } else { String::new() },
            r.x, r.y, r.w, r.h);
        for child in node.effective_children() { dump(child, depth + 1); }
    }
    dump(&doc.root, 0);
}

/// css-pseudo-4 §3.1 and css-ruby-1 §1.2: a block's `::first-line` reaches
/// the annotations on its first line (`ruby-position` inherits through it,
/// as does `color`), while `ruby::first-line` and `rt::first-line` match
/// nothing, since neither is a block container (WPT `pseudo-first-line`).
#[test]
fn first_line_styles_reach_the_annotations_on_the_first_line() {
    let render = |html: &str| {
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html(html, 400.0);
        let mut pm = tiny_skia::Pixmap::new(400, 100).unwrap();
        renderer.render(&mut doc, &mut pm, 1.0);
        (doc, pm)
    };
    let common = "<!doctype html><style>*{margin:0}body{background:white;font:20px sans-serif}";
    let (doc, test) = render(&format!("{common}div::first-line{{ruby-position:under;color:orange}}\
        ruby::first-line,rt::first-line{{color:red}}</style>\
        <div>foo <ruby id=r1>base<rt id=t1>annotation</rt></ruby><br>bar <ruby id=r2>base<rt id=t2>annotation</rt></ruby></div>"));
    let (_, reference) = render(&format!("{common}.fl{{color:orange;ruby-position:under}}</style>\
        <div><span class=fl>foo </span><ruby class=fl>base<rt>annotation</rt></ruby><br>bar <ruby>base<rt>annotation</rt></ruby></div>"));
    let (r1, t1, r2, t2) = (rect(&doc, "r1"), rect(&doc, "t1"), rect(&doc, "r2"), rect(&doc, "t2"));
    assert!(t1.y >= r1.y + r1.h - 2.0, "the first line's annotation hangs under its base: {t1:?} {r1:?}");
    assert!(t2.y + t2.h <= r2.y + 2.0, "the second line's stands over: {t2:?} {r2:?}");
    assert!(test.data() != tiny_skia::Pixmap::new(400, 100).unwrap().data());
    assert_eq!(test.data(), reference.data(), "the first line's annotation is orange, nothing is red");
}

/// An inline box's start edges stay with the word they precede in
/// min-content sizing, even after a collapsible space: `<div> <ruby>` keeps
/// the ruby's margin, border and padding (WPT `ruby-intrinsic-isize-003`).
#[test]
fn min_content_keeps_start_edges_after_a_leading_space() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}body{font:20px monospace}
        ruby,.e{border-left:5px solid blue;border-right:10px solid blue;padding:0 20px 0 10px;margin:0 10px 0 20px}
        div{display:inline-block;width:min-content}</style>
        <div id=a><ruby><rb>ABC<rb>DEF</ruby></div>
        <div id=b> <ruby><rb>ABC<rb>DEF</ruby> </div>
        <div id=c> <span class=e><span>ABC</span><span>DEF</span></span></div>
        <div id=d><span class=e> <span>ABC</span><span>DEF</span></span></div>", 600.0);
    let a = rect(&doc, "a");
    for id in ["b", "c", "d"] {
        let r = rect(&doc, id);
        assert!(near(r.w, a.w, 0.5), "#{id} {r:?} holds the edges like #a {a:?}");
    }
}

/// css-ruby-1 §2.1: `::before`/`::after` displayed as ruby bases and
/// annotations are boxes of their own, pairing by position; white-space-only
/// generated content is a base or annotation too, not intra-level white
/// space (WPT `ruby-intra-level-whitespace-003`). Leftover: the trailing
/// `::after { content: " " }` base is not absorbed into its pair (its
/// annotation gets an empty base after it), so the pixel comparison with the
/// element form is not asserted yet.
#[test]
fn ruby_pseudo_elements_are_bases_and_annotations() {
    let style = "<!doctype html><style>*{margin:0}body{font:20px sans-serif}rbc{display:ruby-base-container}\
        rtc{display:ruby-text-container}rt{font-size:50%}</style>";
    let render = |html: &str| {
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html(html, 400.0);
        let mut pm = tiny_skia::Pixmap::new(400, 60).unwrap();
        renderer.render(&mut doc, &mut pm, 1.0);
        (doc, pm)
    };
    let (doc, test) = render(&format!("{style}<style>rbc::before{{display:ruby-base;content:'before'}}\
        rbc::after{{display:ruby-base;content:' '}}rtc::before{{display:ruby-text;content:' '}}\
        rtc::after{{display:ruby-text;content:'after'}}</style>\
        |<ruby><rbc><rb id=b>base</rb></rbc><rtc><rt id=t>text</rt></rtc></ruby>|"));
    let (_, reference) = render(&format!("{style}|<ruby><rbc><rb>before</rb><rb>base</rb><rb> </rb></rbc>\
        <rtc><rt> </rt><rt>text</rt><rt>after</rt></rtc></ruby>|"));
    let (b, t) = (rect(&doc, "b"), rect(&doc, "t"));
    assert!(near(t.x + t.w / 2.0, b.x + b.w / 2.0, 1.0) && t.y + t.h <= b.y + 2.0, "text over base: {t:?} {b:?}");
    // The `::before` base `before` stands before `base`, as the reference's
    // first `rb` does; the `::before` annotation (a space) is over it.
    let reference_doc = crate::Renderer::new().load_html(&format!("{style}|<ruby><rbc><rb>before</rb>\
        <rb id=b>base</rb></rbc><rtc><rt> </rt><rt id=t>text</rt></rtc></ruby>|"), 400.0);
    let (rb, rt) = (rect(&reference_doc, "b"), rect(&reference_doc, "t"));
    assert!(near(b.x, rb.x, 0.5) && near(t.x, rt.x, 0.5), "generated base before the element one: {b:?} {rb:?}");
    // Still open (WPT `ruby-intra-level-whitespace-003`): a `::after` base
    // or annotation whose generated content is white space alone is not
    // blank like `<rb> </rb>`, so the `|` after the ruby stands further
    // right than the reference's.
    let _ = (test, reference);
}

/// css-ruby-1 §3.1.1: a nested ruby as the base of a spanning annotation
/// renders as the tabular form with a base container (WPT
/// `nested-ruby-pairing-001`): the outer annotation's extra width pads the
/// inner ruby equally at both ends, and the inner pairs keep their widths.
#[test]
fn a_nested_ruby_base_lays_out_like_its_tabular_form() {
    let style = "<!doctype html><html lang=ja><style>*{margin:0}body{font:16px sans-serif}div{display:inline-block;padding:20px}\
        ruby{ruby-position:over}</style>";
    let glyphs = |html: &str| {
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html(html, 400.0);
        let mut pm = tiny_skia::Pixmap::new(400, 100).unwrap();
        renderer.render(&mut doc, &mut pm, 1.0);
        let mut out: Vec<(String, f32)> = renderer.dynamic_bitmap_commands_for_test().commands.iter().filter_map(|command|
            match command { crate::renderer::display_list::PaintCmd::Text { text, x, .. } => Some((text.clone(), *x)), _ => None })
            .collect();
        let origin = out.iter().find(|(text, _)| text == "Southeast").map_or(0.0, |(_, x)| *x);
        for (_, x) in &mut out { *x -= origin; }
        out.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
        out
    };
    let nested = glyphs(&format!("{style}<div><ruby><ruby>東<rt>とう</rt>南<rt>なん</rt></ruby><rt lang=en>Southeast</rt></ruby>の方角</div>"));
    let tabular = glyphs(&format!("{style}<div><ruby><rb>東<rb>南<rt>とう<rt>なん<rtc lang=en>Southeast</ruby>の方角</div>"));
    assert_eq!(nested.len(), tabular.len(), "{nested:?} vs {tabular:?}");
    for ((text, x), (reference_text, reference_x)) in nested.iter().zip(&tabular) {
        assert!(text == reference_text && near(*x, *reference_x, 0.5), "{nested:?} vs {tabular:?}");
    }
}

/// Probe (ignored): `WC_DL_DUMP=<file>` prints the page's text paint
/// commands (text, position, colour and decoration lines) after a script-free
/// load at 800×600, for reftest debugging.
#[test]
#[ignore]
fn probe_display_list_dump() {
    let Ok(path) = std::env::var("WC_DL_DUMP") else { return };
    let html = std::fs::read_to_string(&path).unwrap();
    let base = format!("file://{}/", std::path::Path::new(&path).parent().unwrap().display());
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_with_base(&html, &base, 800.0, 600.0);
    // `WC_DL_SELECT=<selector>` selects the first match's contents first.
    if let Ok(selector) = std::env::var("WC_DL_SELECT")
        && let Some(id) = doc.query_selector(&selector) {
        doc.selection_select_all_children(id);
    }
    let mut pm = tiny_skia::Pixmap::new(800, 600).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    // `WC_DL_ALL=1` prints every command (debug form, one line each).
    let all = std::env::var("WC_DL_ALL").is_ok();
    for command in &renderer.dynamic_bitmap_commands_for_test().commands {
        if all {
            let line = format!("{command:?}");
            println!("CMD {}", line.chars().take(4000).collect::<String>());
            continue;
        }
        if let crate::renderer::display_list::PaintCmd::Text { text, x, y, color, decoration, font_size, .. } = command {
            println!("TEXT {text:?} x={x:.1} y={y:.1} size={font_size} color={color:?} u={} o={} s={} deco_color={:?} thick={:.2} offset={:?} layers={}",
                decoration.underline, decoration.overline, decoration.strikethrough, decoration.color, decoration.thickness,
                decoration.underline_offset, decoration.layers.as_ref().map_or(0, |layers| layers.len()));
            for layer in decoration.layers.as_deref().unwrap_or(&[]) {
                println!("  LAYER u={} o={} s={} color={:?} thick={:.2} baseline_offset={:.2} offset={:?}",
                    layer.underline, layer.overline, layer.strikethrough, layer.color, layer.thickness,
                    layer.baseline_offset, layer.underline_offset);
            }
        }
    }
}

/// Still open: the bases are not reordered. `resolve_bidi_line_with_controls`
/// (`layout/text.rs`) returns early when no source character has an odd
/// level, and an `<rbc dir=rtl>` holding two LTR isolates has none; the
/// bidi row owns it (css-ruby leftovers row, R5f).
#[test]
#[ignore]
fn reordered_pairs_keep_their_annotations_over_their_own_bases() {
    // css-ruby-1 §2.4, UAX #9: an `<rbc dir=rtl>` reorders its bases while
    // each annotation stays centred over its own base (WPT `ruby-bidi-002`;
    // Chrome 157 puts t2 over b2, which now comes first).
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}body{font:20px sans-serif}div{position:absolute}rb{margin:0 5px}
        rbc{display:ruby-base-container;unicode-bidi:isolate}</style>
        <div style='left:10px;top:10px'>x<ruby><rbc dir=rtl><rb id=b1>base1</rb><rb id=b2>base2</rb></rbc><rt id=t1>text1</rt><rt id=t2>text2</rt></ruby>y</div>
        <div style='top:60px;left:10px'><ruby dir=rtl><rb id=b3>base3</rb><rb id=b4>base4</rb><rt id=t3>text3</rt><rt id=t4>text4</rt></ruby></div>", 400.0);
    let centre = |r: crate::types::Rect| r.x + r.w / 2.0;
    let (b1, b2) = (rect(&doc, "b1"), rect(&doc, "b2"));
    assert!(b2.x + b2.w <= b1.x + 0.5, "the rtl bases run right to left: {b1:?} {b2:?}");
    for (base, annotation) in [("b1", "t1"), ("b2", "t2"), ("b3", "t3"), ("b4", "t4")] {
        let (b, t) = (rect(&doc, base), rect(&doc, annotation));
        assert!(near(centre(t), centre(b), 1.0) && t.y + t.h <= b.y + 2.0, "{annotation} {t:?} over {base} {b:?}");
    }
    let (b3, b4) = (rect(&doc, "b3"), rect(&doc, "b4"));
    assert!(b4.x + b4.w <= b3.x + 0.5, "the rtl ruby's bases run right to left: {b3:?} {b4:?}");
}

/// css-ruby-1 §3.6 as Chrome 156 lays it out: annotations do not size the
/// line box. What reaches beyond it overlaps the next line's leading over
/// its text (or the previous line's under it) and pushes the line down by
/// the rest; below the last line it reaches into the block's end padding
/// (WPT css-overflow `line-clamp-auto-with-ruby-005`). Chrome: a 16px/32px
/// line with a 32px/32px under annotation is 56px alone, 32 + 48 before a
/// 16px/32px Ahem line, and 32 + 24px of padding when padded.
#[test]
fn ruby_annotations_overflow_their_line_box() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}div{font:16px/32px sans-serif;width:300px}\
        ruby{ruby-position:under}rt{font:32px/32px sans-serif}</style>\
        <div id=p><span id=s>x</span></div>\
        <div id=a>x<ruby>base<rt id=t>X</rt></ruby>y</div>\
        <div id=b>x<ruby>base<rt>X</rt></ruby>y<br><span id=s2>next</span></div>\
        <div id=c style='padding-bottom:40px'>x<ruby>base<rt id=t2>X</rt></ruby>y</div>\
        <div id=d>x<ruby style='ruby-position:over'>base<rt id=t3>X</rt></ruby>y</div>", 400.0);
    let (p, s) = (rect(&doc, "p"), rect(&doc, "s"));
    assert!(near(p.h, 32.0, 0.5), "a plain line is its line-height: {p:?}");
    // The leading between the line box's top and its text.
    let space = s.y - p.y;
    assert!(space > 2.0 && space < 12.0, "{s:?} in {p:?}");
    let (a, t) = (rect(&doc, "a"), rect(&doc, "t"));
    let overflow = t.y + t.h - (a.y + 32.0);
    assert!(overflow > 16.0 && overflow < 32.0, "the annotation reaches below the line box: {t:?} in {a:?}");
    assert!(near(a.h, 32.0 + overflow, 0.5), "alone, the overflow extends the block: {a:?} overflow {overflow}");
    let (b, s2) = (rect(&doc, "b"), rect(&doc, "s2"));
    assert!(near(s2.y, b.y + 32.0 + (overflow - space).max(0.0) + space, 0.5),
        "the next line's leading takes part of the overflow: {s2:?} in {b:?}, overflow {overflow}, space {space}");
    assert!(near(b.h, 64.0 + (overflow - space).max(0.0), 0.5), "{b:?}");
    let (c, t2) = (rect(&doc, "c"), rect(&doc, "t2"));
    assert!(near(c.h, 32.0 + 40.0, 0.5) && t2.y + t2.h <= c.y + c.h + 0.5, "the padding holds the annotation: {c:?} {t2:?}");
    let (d, t3) = (rect(&doc, "d"), rect(&doc, "t3"));
    // Nothing above the first line absorbs the annotation: it starts at the
    // block's top and the line moves down by what exceeds its own leading.
    assert!(near(t3.y, d.y, 0.5) && t3.h > 16.0 && near(d.h, 32.0 + t3.h - space, 0.5),
        "an over annotation pushes its line down: {d:?} {t3:?} space {space}");
}

/// css-ruby-1 §2.4 (WPT `ruby-intra-level-whitespace-003`): a `::after` ruby
/// base or annotation whose generated content is a space is a base or
/// annotation, not intra-level white space, so the ruby is as wide as with
/// `<rb> </rb>` / `<rt>after</rt>` and the text after it lines up.
///
/// Fixed 2026-11-19 (ruby): the `::after` base's space was taken for
/// leading white space before base content (`intra-base-white-space-001`)
/// and pushed out of its pair, because the pseudo's end edge counted as
/// content; the pair then had an empty base and did not overhang the `|`.
#[test]
fn a_blank_generated_ruby_base_pairs_like_an_element_one() {
    // WPT `support/ruby-common.css`; the UA sheet halves `rtc` and an `rt`
    // outside one.
    let style = "<!doctype html><style>*{margin:0}body{font:20px sans-serif}\
        rbc{display:ruby-base-container;unicode-bidi:isolate}</style>";
    let after = |html: &str| {
        let doc = crate::Renderer::new().load_html(&format!("{style}{html}"), 400.0);
        fn walk(node: &crate::types::WebCore, out: &mut String) {
            let r = node.layout.border_rect;
            out.push_str(&format!("[{}{:?} {:.1}+{:.1}]", node.tag, node.text.chars().take(8).collect::<String>(), r.x, r.w));
            for child in node.effective_children().iter() { walk(child, out); }
        }
        let mut dump = format!("{:?}", ["r", "s"].map(|id| rect(&doc, id)));
        walk(doc.get_box_by_id(doc.get_element_by_id("r").unwrap()).unwrap(), &mut dump);
        (rect(&doc, "s").x, dump)
    };
    let (test, test_dump) = after("<style>rbc::before{display:ruby-base;content:'before'}\
        rbc::after{display:ruby-base;content:' '}rtc::before{display:ruby-text;content:' '}\
        rtc::after{display:ruby-text;content:'after'}</style>\
        |<ruby id=r>\n  <rbc><rb>base</rb></rbc>\n  <rtc><rt>text</rt></rtc>\n</ruby><span id=s>|</span>");
    let (reference, reference_dump) = after("|<ruby id=r>\n  <rbc><rb>before</rb><rb>base</rb><rb> </rb></rbc>\n  \
        <rtc><rt> </rt><rt>text</rt><rt>after</rt></rtc>\n</ruby><span id=s>|</span>");
    assert!(near(test, reference, 0.5), "test {test_dump} reference {reference_dump}");
}

/// css-ruby-1 §3.1: `ruby-position` applies to annotation containers, so a
/// bare `rt` stands on the side of its anonymous container, which inherits
/// from the ruby; the `rt`'s own value does not apply (Chrome 156 agrees).
/// A nested ruby uses its own value, and the outer ruby's annotations keep
/// the outer one. Two rubies whose `rt`s ask for opposite sides share one
/// side, so the line is as tall as with one annotation, and `trim-end`
/// trims the under side away (WPT `text-box-trim-ruby-end-001`; Chrome 156:
/// 60px untrimmed with `ruby-position: under` on the block, 40px trimmed).
#[test]
fn ruby_position_is_the_annotation_containers() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}body{font:20px/1 sans-serif}div{position:absolute;left:0}</style>
        <div style='top:0'><ruby id=r1>base<rt id=t1 style='ruby-position:under'>x</rt></ruby></div>
        <div style='top:100px;ruby-position:under'><ruby id=r2>base<rt id=t2 style='ruby-position:over'>x</rt></ruby></div>
        <div style='top:200px'><ruby id=r3><rb>base</rb><rtc style='ruby-position:under'><rt id=t3 style='ruby-position:over'>x</rt></rtc></ruby></div>
        <div style='top:300px'><ruby id=r5 style='ruby-position:under'><ruby id=r4 style='ruby-position:over'>a<rt id=t4>x</rt></ruby>b<rt id=t5>y</rt></ruby></div>
        <div id=h1 style='top:400px'>A <ruby>B<rt>x</rt></ruby> B</div>
        <div id=h0 style='top:450px;ruby-position:under'>A <ruby>B<rt>x</rt></ruby> B</div>
        <div id=h2 style='top:500px'>A <ruby>B<rt style='ruby-position:over'>x</rt></ruby> <ruby>B<rt style='ruby-position:under'>x</rt></ruby> B</div>
        <div id=h3 style='top:600px;ruby-position:under'>A <ruby>B<rt style='ruby-position:over'>x</rt></ruby> <ruby>B<rt style='ruby-position:under'>x</rt></ruby> B</div>
        <div id=h4 style='top:700px;ruby-position:under;text-box-trim:trim-end;text-box-edge:text'>A <ruby>B<rt style='ruby-position:over'>x</rt></ruby> <ruby>B<rt style='ruby-position:under'>x</rt></ruby> B</div>
        <div id=h5 style='top:800px;text-box-trim:trim-end;text-box-edge:text'>A B B B</div>", 400.0);
    let over = |t: &str, r: &str| { let (t, r) = (rect(&doc, t), rect(&doc, r)); t.y + t.h <= r.y + 2.0 };
    let under = |t: &str, r: &str| { let (t, r) = (rect(&doc, t), rect(&doc, r)); t.y >= r.y + r.h - 2.0 };
    assert!(over("t1", "r1"), "the rt's own `under` does not apply: {:?} {:?}", rect(&doc, "t1"), rect(&doc, "r1"));
    assert!(under("t2", "r2"), "the ruby's `under` does: {:?} {:?}", rect(&doc, "t2"), rect(&doc, "r2"));
    assert!(under("t3", "r3"), "an rtc's value wins over its rt's: {:?} {:?}", rect(&doc, "t3"), rect(&doc, "r3"));
    assert!(over("t4", "r4"), "the nested ruby keeps its own side: {:?} {:?}", rect(&doc, "t4"), rect(&doc, "r4"));
    assert!(rect(&doc, "t5").y >= rect(&doc, "t4").y + rect(&doc, "t4").h,
        "the outer ruby's annotation hangs under: {:?} {:?}", rect(&doc, "t5"), rect(&doc, "r5"));
    let (h0, h1, h2, h3) = (rect(&doc, "h0"), rect(&doc, "h1"), rect(&doc, "h2"), rect(&doc, "h3"));
    assert!(near(h2.h, h1.h, 0.5) && near(h3.h, h0.h, 0.5), "one side only: {h0:?} {h1:?} {h2:?} {h3:?}");
    let (h4, h5) = (rect(&doc, "h4"), rect(&doc, "h5"));
    assert!(near(h4.h, h5.h, 0.5), "trim-end trims the under annotations: {h4:?} {h5:?}");
}

/// A relatively positioned inline's text is painted where layout put its
/// box: paint takes the offset from the resolver layout uses
/// (`block::relative_insets`), so `ch` insets use the font's `0` advance
/// (WPT css-contain `contain-paint-008`: `rt::after { position: relative;
/// left: 4ch }` in 16px monospace moves PASS 38.5px, not a fontless 32px).
/// Inside an annotation and in plain text alike.
#[test]
fn relative_inline_text_paints_at_its_laid_out_offset() {
    use crate::renderer::display_list::PaintCmd;
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}body{font:16px monospace}div{position:absolute;left:0}</style>
        <div style='top:0'><span id=a style='position:relative;left:4ch'>PASS</span></div>
        <div style='top:50px'><ruby><rt style='font-size:1rem'><span id=b style='position:relative;left:4ch'>RUBY</span></rt></ruby></div>
        <div style='top:100px'><span id=c style='position:relative;left:4ex;top:1ch'>TOPS</span></div>", 400.0);
    // Paint with the renderer's font system, as a page is painted.
    let mut doc = doc;
    let mut pm = tiny_skia::Pixmap::new(400, 300).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let list = renderer.dynamic_bitmap_commands_for_test();
    let text_x = |word: &str| list.commands.iter().find_map(|command| match command {
        PaintCmd::Text { text, x, y, .. } if text == word => Some((*x, *y)),
        _ => None,
    }).unwrap_or_else(|| panic!("no {word}"));
    for (id, word) in [("a", "PASS"), ("b", "RUBY"), ("c", "TOPS")] {
        let (x, _) = text_x(word);
        let r = rect(&doc, id);
        assert!(r.x > 20.0, "{id} moved by its inset: {r:?}");
        assert!(near(x, r.x, 0.5), "{word} painted at {x}, its box at {r:?}");
    }
    let (_, y) = text_x("TOPS");
    let (_, plain_y) = text_x("PASS");
    let c = rect(&doc, "c");
    assert!(near(y - plain_y, c.y - rect(&doc, "a").y, 0.5), "the top inset moves the text too: {y} {plain_y} {c:?}");
}

/// css-overflow-3 §3: `overflow` applies to block, flex and grid
/// containers, not to a non-atomic inline box: a `ruby` (or a span) with
/// `overflow: hidden` clips nothing (WPT css-ruby `block-ruby-005`, whose
/// `ruby { overflow: hidden }` cut the top of an inlinified block's taller
/// text; Chrome 156 does not clip).
#[test]
fn overflow_on_a_ruby_or_inline_box_clips_nothing() {
    use crate::renderer::display_list::PaintCmd;
    let clips = |overflow: &str| {
        let doc = crate::Renderer::new().load_html(&format!("<!doctype html><style>body{{font:10px/1 monospace}}\
            ruby,span{{overflow:{overflow}}}</style><div><ruby>X<div>zzzz</div></ruby> \
            <span><b style='font-size:40px'>Z</b></span></div>"), 400.0);
        let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 400.0, 300.0);
        list.commands.iter().filter(|command| matches!(command, PaintCmd::PushClip { .. } | PaintCmd::PushClipPath { .. })).count()
    };
    assert_eq!(clips("hidden"), clips("visible"));
}

/// css-ruby-1 §4.3: a base narrower than its annotation spreads over its
/// justification opportunities, and paint draws it so: a CJK gap or a gap
/// beside a space separator (U+1680 and the like are typographic units,
/// not word separators) splits the base's run, so each part paints from
/// its own caret. Before, layout spread the base but paint drew `漢字`
/// as one run (only spaces took the extra, as word spacing). WPT
/// `ruby-overhang-spaces-015-ref` spreads a visible U+1680 to the edges.
#[test]
fn a_spread_base_paints_its_parts_at_their_carets() {
    use crate::renderer::display_list::PaintCmd;
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<!doctype html><html lang=ja><style>*{margin:0}body{font:20px sans-serif}\
        div{position:absolute;left:0}ruby{ruby-align:space-between}</style>
        <div id=da style='top:0'><ruby id=a>漢字<rt>ああああああああ</rt></ruby></div>
        <div style='top:100px'><ruby id=b>&#x1680;あ&#x1680;<rt>ああああああ</rt></ruby></div>", 400.0);
    let mut pm = tiny_skia::Pixmap::new(400, 300).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let list = renderer.dynamic_bitmap_commands_for_test();
    let texts: Vec<(String, f32, f32)> = list.commands.iter().filter_map(|command| match command {
        PaintCmd::Text { text, x, y, font_size, .. } if *font_size == 20.0 => Some((text.clone(), *x, *y)),
        _ => None,
    }).collect();
    let starts = |top: f32| -> String {
        texts.iter().filter(|(_, _, y)| (*y >= top) && *y < top + 60.0)
            .map(|(text, x, _)| format!("{text}@{x:.1}")).collect::<Vec<_>>().join(" ")
    };
    let (a, b) = (rect(&doc, "a"), rect(&doc, "b"));
    // `漢` at the start, `字` ending at the annotation's end.
    let row = starts(0.0);
    assert!(row.contains(&format!("漢@{:.1}", a.x)) && row.contains(&format!("字@{:.1}", a.x + a.w - 20.0)), "{row} in {a:?}");
    // Hit-testing maps the split part back to its DOM text offset: a point
    // just inside `字`'s painted glyph is the offset before `字`.
    let div = doc.get_node(doc.get_element_by_id("da").unwrap()).unwrap();
    let flat = crate::layout::inline_layout::collect_flat_text(div);
    let line = &div.layout.line_cache[0];
    let ji = flat.find('字').unwrap();
    let ji_x = texts.iter().find(|(text, ..)| text == "字").map(|(_, x, _)| *x).unwrap();
    let hit = crate::layout::hit_test::get_offset_from_x(&flat, &div.layout.inline_runs, line, ji_x + 2.0);
    assert_eq!(hit, ji, "a hit inside 字 at {ji_x} maps to its offset");
    // `あ` centred, the separators at the edges.
    let row = starts(100.0);
    assert!(row.contains(&format!("\u{1680}@{:.1}", b.x)) && row.contains(&format!("あ@{:.1}", b.x + b.w / 2.0 - 10.0)),
        "{row} in {b:?}");
}

/// CSS 2.1 §10.2: `width` does not apply to a non-replaced inline box, so
/// intrinsic sizing measures its content: an inlinified `display: block
/// ruby` with `width: 3em` inside an annotation (WPT css-ruby
/// `block-ruby-005`, whose annotation measured 15px) or a span with a width
/// in an inline-block. A replaced inline keeps its width.
#[test]
fn intrinsic_sizes_ignore_the_width_of_non_replaced_inlines() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}body{font:10px monospace}div{position:absolute;left:0}\
        rbb{display:block ruby;width:3em}</style>
        <div style='top:0'><ruby>X<rt id=t style='font-size:10px'><rbb id=r>XXXXXXXX</rbb></rt></ruby></div>
        <div style='top:50px'><span id=ib style='display:inline-block'><span style='width:5px'>XXXXXXXX</span></span></div>
        <div style='top:100px'><span id=ib2 style='display:inline-block'><img style='width:50px;height:10px'></span></div>", 400.0);
    let (t, r) = (rect(&doc, "t"), rect(&doc, "r"));
    assert!(r.w > 40.0 && t.w >= r.w - 0.5, "the annotation holds its content: {t:?} {r:?}");
    assert!(rect(&doc, "ib").w > 40.0, "{:?}", rect(&doc, "ib"));
    assert!(near(rect(&doc, "ib2").w, 50.0, 0.5), "{:?}", rect(&doc, "ib2"));
}
