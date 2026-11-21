use crate::Renderer;
/// Tests for caret position accuracy using real cosmic_text glyph metrics.
///
/// Key invariants:
/// - char_x is populated when layout uses a font system (via Renderer::load_html)
/// - get_caret_x returns the exact glyph-boundary x, not an approximation
/// - get_offset_from_x correctly identifies character boundaries
/// - Thin characters like 'i', 'l', '1' are measured correctly (not approximated)
use crate::dom::HtmlEventType;
use crate::layout::hit_test::{get_caret_x, get_offset_from_x};
use crate::layout::inline_layout::collect_flat_text;
use crate::types::*;

fn load_with_fonts(html: &str) -> Document {
    let mut renderer = Renderer::new();
    renderer.load_html(html, 900.0)
}

#[test]
fn zero_font_size_cascade_inheritance_and_root_units() {
    let doc = load_with_fonts(
        "<style>html{font-size:0}#zero{font-size:0}#px{font-size:0px}#percent{font-size:0%}\
         #calc{font-size:calc(1px - 1px)}#em{font-size:2em}#rem{font-size:2rem}\
         #restored{font-size:16px}</style><div id=zero><span id=em>EM</span>\
         <span id=restored>Visible</span></div><p id=px>PX</p><p id=percent>Percent</p>\
         <p id=calc>Calc</p><p id=rem>REM</p>",
    );
    for id in ["zero", "px", "percent", "calc", "em", "rem"] {
        let node = doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap();
        assert_eq!(node.style.font_size_px(16.0, 16.0), 0.0, "{id}");
    }
    let restored = doc.get_node(doc.get_element_by_id("restored").unwrap()).unwrap();
    assert_eq!(restored.style.font_size_px(0.0, 0.0), 16.0);
    assert!(restored.layout.content_rect.w > 0.0);
}

#[test]
fn zero_font_size_preserves_line_height_spacing_and_carets() {
    for scale in [1.0, 2.0] {
        let mut renderer = Renderer::new();
        renderer.set_scale(scale);
        let doc = renderer.load_html(
            "<style>body{margin:0}#row{font-size:0;line-height:24px;letter-spacing:3px;word-spacing:5px}</style>\
             <div id=row>AB C</div>", 400.0,
        );
        let node = doc.get_node(doc.get_element_by_id("row").unwrap()).unwrap();
        let line = &node.layout.line_cache[0];
        assert_eq!(line.height, 24.0);
        // css-text-3 §8.2: no letter-spacing after a line's last character (Chrome 157 keeps it).
        assert!((line.width - 14.0).abs() < 0.01, "{}", line.width);
        assert!(!line.char_x.is_empty());
        for (offset, expected) in [(0, 0.0), (1, 3.0), (2, 6.0), (3, 14.0), (4, 14.0)] {
            assert!((line.char_x[offset] - expected).abs() < 0.01,
                "scale={scale} byte={offset}: {:?}", line.char_x);
        }
    }
}

#[test]
fn viewport_hidden_overflow_does_not_paint_a_scrollbar_track() {
    for scale in [1.0, 2.0] {
        for (overflow, visible) in [
            ("", true), ("html{overflow:auto}", true),
            ("html{overflow:hidden}", false), ("html{overflow:clip}", false),
            ("body{overflow:hidden}", false), ("body{overflow:clip}", false),
        ] {
            let mut renderer = Renderer::new();
            renderer.set_scale(scale);
            let html = format!("<style>body{{margin:0;background:white}}{overflow}</style><div style='height:300px'></div>");
            let mut doc = renderer.load_html(&html, 100.0);
            let mut pixels = tiny_skia::Pixmap::new((100.0 * scale) as u32,
                (100.0 * scale) as u32).unwrap();
            renderer.render(&mut doc, &mut pixels, scale);
            let x = (90.0 * scale) as usize;
            let pixel = pixels.pixels()[x];
            let white = (pixel.red(), pixel.green(), pixel.blue()) == (255, 255, 255);
            assert_eq!(white, !visible, "scale={scale}, overflow={overflow}");
        }
    }
}

#[test]
fn zero_font_size_paint_controls_and_nonzero_descendants_do_not_panic() {
    for scale in [1.0, 2.0] {
        let mut renderer = Renderer::new();
        renderer.set_scale(scale);
        // This assertion checks glyph ink, not the viewport scrollbar track.
        let mut doc = renderer.load_html(
            "<style>html{overflow:hidden}body{margin:0;background:white}#hidden{font-size:0;line-height:24px;letter-spacing:3px}\
             #host{font-size:0}#visible{font-size:16px}input,textarea{font-size:0;line-height:20px;letter-spacing:3px}\
             #pseudo::before{content:'generated';font-size:0}</style>\
             <div id=hidden>Zero glyphs</div><div id=host><span id=visible>Visible descendant</span></div>\
             <div id=pseudo></div><input value='AB C'><textarea>AB\nCD</textarea>", 400.0,
        );
        let mut pixels = tiny_skia::Pixmap::new((400.0 * scale) as u32, (200.0 * scale) as u32).unwrap();
        renderer.render(&mut doc, &mut pixels, scale);
        let visible = doc.get_node(doc.get_element_by_id("visible").unwrap()).unwrap();
        assert!(visible.layout.content_rect.w > 0.0);
        let hidden = doc.get_node(doc.get_element_by_id("hidden").unwrap()).unwrap();
        assert_eq!(hidden.style.font_size_px(16.0, 16.0), 0.0);
        let end_y = ((hidden.layout.content_rect.y + 20.0) * scale) as u32;
        for y in 0..end_y.min(pixels.height()) {
            for x in 0..pixels.width() {
                let pixel = pixels.pixels()[(y * pixels.width() + x) as usize];
                assert_eq!((pixel.red(), pixel.green(), pixel.blue()), (255, 255, 255),
                    "scale={scale}, pixel=({x},{y}), zero-font box={:?}",
                    hidden.layout.content_rect);
            }
        }
    }
}

#[test]
fn normal_myanmar_selection_cluster_extent_matches_every_shaped_glyph() {
    use cosmic_text::{Attrs, Buffer, Metrics, Shaping};
    use crate::layout::inline_layout::{css_font_spans, font_size_adjust_scale,
        resolve_css_family, stretch_from_percent, weight_from_style};

    let text = "မြန်မာဘာသာ";
    for scale in [1.0, 2.0] {
        let mut renderer = Renderer::new();
        renderer.set_scale(scale);
        let mut doc = renderer.load_html(&format!(
            "<style>body{{margin:0}}p{{font:20px/30px 'Noto Sans Myanmar',sans-serif;white-space:nowrap}}</style>\
             <p id=label><a href=myanmar>{text}</a></p>"
        ), 900.0);
        let id = doc.get_element_by_id("label").unwrap();
        let node = doc.get_node(id).unwrap();
        let flat = collect_flat_text(node);
        assert_eq!(flat, text);
        let line = node.layout.line_cache[0].clone();
        let style = &node.layout.inline_runs[0].style;
        let font_px = style.font_size_px(16.0, 16.0)
            * font_size_adjust_scale(&renderer.font_system, &style.font.font_family) * scale;
        let family = resolve_css_family(&renderer.font_system, &style.font.font_family);
        let attrs = Attrs::new().family(family.as_family())
            .weight(weight_from_style(style.font.font_weight, &style.rare().font_variation_settings))
            .stretch(stretch_from_percent(style.font.font_stretch));
        let spans = css_font_spans(&mut renderer.font_system, text, &style.font.font_family, &attrs);
        let mut buffer = Buffer::new(&mut renderer.font_system, Metrics::new(font_px, font_px * 1.2));
        buffer.set_rich_text(
            spans.iter().map(|(text, attrs)| (*text, attrs.as_attrs())), &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut renderer.font_system, false);
        let mut clusters = std::collections::BTreeMap::<(usize, usize), Vec<(f32, f32, u16)>>::new();
        for run in buffer.layout_runs() {
            for glyph in run.glyphs {
                clusters.entry((glyph.start, glyph.end)).or_default()
                    .push((glyph.x / scale, glyph.w / scale, glyph.glyph_id));
            }
        }
        let first = clusters.get(&(0, "မြ".len())).expect("initial Myanmar cluster");
        assert!(first.len() >= 2, "must exercise the shared-cluster glyph case: {clusters:?}");
        let first_right = first.iter().map(|(x, width, _)| x + width).fold(f32::NEG_INFINITY, f32::max);
        assert!(first_right > first[0].0 + first[0].1 + 0.05,
            "first-glyph-only caret mapping must understate this cluster: {first:?}");
        for (&(start, end), glyphs) in &clusters {
            let left = glyphs.iter().map(|(x, _, _)| *x).fold(f32::INFINITY, f32::min);
            let right = glyphs.iter().map(|(x, width, _)| x + width).fold(f32::NEG_INFINITY, f32::max);
            let cached_left = get_caret_x(&flat, &node.layout.inline_runs, &line, start) - line.x;
            let cached_right = get_caret_x(&flat, &node.layout.inline_runs, &line, end) - line.x;
            assert!((cached_left - left).abs() < 0.05 && (cached_right - right).abs() < 0.05,
                "scale={scale} cluster={} bytes={start}..{end} glyphs={glyphs:?}: cached={cached_left}..{cached_right}, full advance={left}..{right}",
                &text[start..end]);
        }
        let y = line.y + line.height / 2.0;
        let left_point = (line.x + 0.01, y);
        let right_point = (line.x + first_right - 0.01, y);
        assert!(doc.editor.handle_mouse_event(&doc.root, HtmlEventType::MouseDown, left_point, 0));
        assert!(doc.editor.handle_mouse_event(&doc.root, HtmlEventType::MouseMove, right_point, 0));
        assert_eq!(doc.editor.selection_segments(&doc.root), vec![(id, 0, "မြ".len())],
            "drag must select the whole initial Myanmar cluster at scale={scale}");
    }
}

#[test]
fn normal_myanmar_selection_preserves_painted_glyphs_in_styled_bidi_line() {
    use unicode_segmentation::UnicodeSegmentation;
    let labels = [
        ("English", false), ("Ænglisc", false), ("अंगिका", false), ("العربية", true),
        ("Basa Bali", false), ("беларуская (тарашкевіца)", false), ("български", false),
        ("Banjar", false), ("বাংলা", false), ("català", false), ("کوردی", true),
        ("Zazaki", false), ("Ελληνικά", false), ("Esperanto", false), ("español", false),
        ("euskara", false), ("فارسی", true), ("suomi", false), ("français", false),
        ("galego", false), ("ગુજરાતી", false), ("עברית", true), ("हिन्दी", false),
        ("հայերեն", false), ("Bahasa Indonesia", false), ("italiano", false),
        ("日本語", false), ("Jawa", false), ("ಕನ್ನಡ", false), ("한국어", false),
        ("lietuvių", false), ("македонски", false), ("मराठी", false),
        ("Bahasa Melayu", false), ("Mirandés", false), ("မြန်မာဘာသာ", false),
        ("مازِرونی", true), ("閩南語 / Bân-lâm-gí", false), ("नेपाली", false),
        ("नेपाल भाषा", false), ("occitan", false), ("ਪੰਜਾਬੀ", false), ("پښتو", true),
        ("português", false), ("română", false), ("سنڌي", true), ("Soomaaliga", false),
        ("தமிழ்", false), ("Türkçe", false), ("ئۇيغۇرچە / Uyghurche", true),
        ("اردو", true), ("vèneto", false), ("中文", false),
    ];
    let links = labels.iter().map(|(text, rtl)| format!(
        "<span lang=en><bdi dir={}><a>{text}</a></bdi></span>", if *rtl { "rtl" } else { "ltr" }
    )).collect::<Vec<_>>().join("&nbsp;<b>·</b> ");
    for (scale, alignment) in [(1.0, "left"), (2.0, "left"), (1.0, "center"), (2.0, "center")] {
        let mut renderer = Renderer::new();
        renderer.set_scale(scale);
        let mut doc = renderer.load_html(&format!(
            "<style>body{{margin:0;background:white}}#languages{{font:16px/26px sans-serif;color:#3366cc;width:565px;text-align:{alignment}}}\
             bdi{{white-space:nowrap}}a{{color:inherit;text-decoration:none}}::selection{{background:white;color:#3366cc}}</style>\
             <div id=languages>{links}</div>"),
            900.0,
        );
        let id = doc.get_element_by_id("languages").unwrap();
        let flat = collect_flat_text(doc.get_node(id).unwrap());
        let start = flat.find("မြန်မာဘာသာ").unwrap();
        let end = start + "မြန်မာဘာသာ".len();
        assert!(doc.get_node(id).unwrap().layout.line_cache.len() > 1);
        doc.editor.read_only = true;
        let mut before = tiny_skia::Pixmap::new((900.0 * scale) as u32, (300.0 * scale) as u32).unwrap();
        renderer.render(&mut doc, &mut before, scale);
        let node = doc.get_node(id).unwrap();
        let line = node.layout.line_cache.iter().find(|line| start >= line.text_start
            && end <= line.text_start + line.text_length).unwrap().clone();
        let runs = node.layout.inline_runs.clone();
        let mut ranges = vec![(start, end), (start, start + "မြ".len())];
        ranges.extend("မြန်မာဘာသာ".grapheme_indices(true)
            .map(|(offset, cluster)| (start + offset, start + offset + cluster.len())));
        for (start, end) in ranges {
            let y = line.y + line.height / 2.0;
            let left = get_caret_x(&flat, &runs, &line, start) + line.text_x_offset + 0.01;
            let right = get_caret_x(&flat, &runs, &line, end) + line.text_x_offset - 0.01;
            doc.editor.handle_mouse_event(&doc.root, HtmlEventType::MouseDown, (left, y), 0);
            doc.editor.handle_mouse_event(&doc.root, HtmlEventType::MouseMove, (right, y), 0);
            doc.editor.handle_mouse_event(&doc.root, HtmlEventType::MouseUp, (right, y), 0);
            assert_eq!(doc.editor.selection_segments(&doc.root), vec![(id, start, end)],
                "{alignment} scale={scale}");
            for _ in 0..2 {
                let mut selected = tiny_skia::Pixmap::new(before.width(), before.height()).unwrap();
                renderer.render(&mut doc, &mut selected, scale);
                let changed = before.pixels().iter().zip(selected.pixels())
                    .filter(|(a, b)| a != b).count();
                assert_eq!(changed, 0,
                    "selecting bytes {start}..{end} with unchanged colors must preserve original glyph placement: {alignment} scale={scale}");
            }
            assert_eq!(doc.get_node(id).unwrap().layout.line_cache.iter()
                .find(|cached| cached.text_start == line.text_start).unwrap().char_x, line.char_x);
        }
    }
}

#[test]
fn normal_mixed_script_links_hit_test_both_sides_of_rtl_segments() {
    let doc = load_with_fonts(
        "<style>body{margin:0}p{font:20px/30px sans-serif;white-space:nowrap}</style>\
         <p id=languages><a href=latin>Deutsch</a> <a href=arabic>العربية</a> \
         <a href=myanmar>မြန်မာဘာသာ</a> <a href=english>English</a></p>",
    );
    let node = doc.get_node(doc.get_element_by_id("languages").unwrap()).unwrap();
    let flat = collect_flat_text(node);
    let line = &node.layout.line_cache[0];
    assert!(!line.char_x.is_empty());
    let segment = line.visual_segments.iter().find(|segment| segment.level & 1 != 0)
        .expect("Arabic visual segment");
    assert!(segment.width > 1.0);
    let inset = 0.01;
    assert_eq!(get_offset_from_x(&flat, &node.layout.inline_runs, line,
        line.x + segment.x + inset), segment.logical_start + segment.length,
        "the left edge of an RTL link is its logical end");
    assert_eq!(get_offset_from_x(&flat, &node.layout.inline_runs, line,
        line.x + segment.x + segment.width - inset), segment.logical_start,
        "the right edge of an RTL link is its logical start");
}

#[test]
fn normal_mixed_script_drag_selection_keeps_graphemes_and_cached_geometry() {
    use unicode_segmentation::UnicodeSegmentation;
    for direction in ["ltr", "rtl"] {
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html(&format!(
            "<style>body{{margin:0}}p{{font:20px/30px sans-serif;white-space:nowrap}}</style>\
             <p id=languages dir={direction}><a href=latin>Deutsch</a> <a href=arabic>العربية</a> \
             <a href=myanmar>မြန်မာဘာသာ</a> <a href=english>English</a></p>"
        ), 900.0);
        let id = doc.get_element_by_id("languages").unwrap();
        let original = doc.get_node(id).unwrap().layout.line_cache[0].clone();
        assert!(!original.char_x.is_empty(), "layout must retain shaped caret geometry");
        for relayout in [false, true] {
            if relayout {
                crate::dom::propagate_dirty_to_root(&mut doc.root, id);
                renderer.layout_engine().layout_no_cascade(&mut doc, 900.0);
            }
            let node = doc.get_node(id).unwrap();
            let flat = collect_flat_text(node);
            let line = node.layout.line_cache[0].clone();
            assert_eq!(line.char_x, original.char_x, "{direction}");
            let boundaries: Vec<_> = flat.grapheme_indices(true).map(|(at, _)| at)
                .chain(std::iter::once(flat.len())).collect();
            for step in 0..240 {
                let x = line.x + line.width * step as f32 / 239.0;
                let offset = get_offset_from_x(&flat, &node.layout.inline_runs, &line, x);
                assert!(boundaries.contains(&offset), "{direction} {flat:?} x={x} offset={offset}");
            }
            let segment = line.visual_segments.iter().find(|segment| segment.level & 1 != 0).unwrap();
            let start = segment.logical_start;
            let end = start + segment.length;
            let y = line.y + line.height / 2.0;
            let right = (line.x + segment.x + segment.width - 0.01, y);
            let left = (line.x + segment.x + 0.01, y);
            assert!(doc.editor.handle_mouse_event(&doc.root, HtmlEventType::MouseDown, right, 0));
            assert_eq!(doc.editor.caret_box, Some(id));
            assert_eq!(doc.editor.caret_local, start, "{direction}");
            assert!(doc.editor.handle_mouse_event(&doc.root, HtmlEventType::MouseMove, left, 0));
            assert_eq!(doc.editor.selection_segments(&doc.root), vec![(id, start, end)], "{direction}");
            doc.editor.handle_mouse_event(&doc.root, HtmlEventType::MouseUp, left, 0);
            assert_eq!(doc.get_node(id).unwrap().layout.line_cache[0].char_x, line.char_x,
                "hit testing must not change shaped cache data");
        }
    }
}

#[test]
fn icann_related_block_flow_cached_and_forced_layouts_do_not_overlap() {
    let html = include_str!("../../examples/html/icann_related_block_flow.html");
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(html, 900.0);
    let geometry = |doc: &Document| {
        ["article", "related", "card"].map(|id| {
            doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().layout.border_rect
        })
    };
    let initial = geometry(&doc);
    assert!(initial[0].h > 300.0, "fixture must retain the long article");
    assert!(initial[1].y >= initial[0].bottom(), "related host overlaps article: {initial:?}");
    assert!(initial[2].y >= initial[0].bottom(), "related card overlaps article: {initial:?}");
    // No flex/grid exists in this fixture: compare ordinary cached layout
    // against a forced subtree layout without altering performance memo code.
    for force in [false, true, false, true] {
        if force {
            crate::frame::mark_font_layout_dirty(&mut doc.root);
        }
        renderer.layout_engine().layout_no_cascade(&mut doc, 900.0);
        let current = geometry(&doc);
        for (before, after) in initial.iter().zip(current.iter()) {
            assert!((before.x - after.x).abs() < 0.01, "{initial:?} vs {current:?}");
            assert!((before.y - after.y).abs() < 0.01, "{initial:?} vs {current:?}");
            assert!((before.w - after.w).abs() < 0.01, "{initial:?} vs {current:?}");
            assert!((before.h - after.h).abs() < 0.01, "{initial:?} vs {current:?}");
        }
        assert!(current[2].y >= current[0].bottom());
    }
}

#[test]
fn inline_content_auto_margin_centers_max_width_after_font_relayout() {
    for content in ["Text", "<span>Text</span>", "<iti-host><iti-label>Text</iti-label></iti-host>"] {
        let html = format!(
            "<style>body{{margin:0}}#case{{box-sizing:border-box;max-width:1200px;padding:0 15px;margin:0 auto}}</style><div id=case>{content}</div>"
        );
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html(&html, 1280.0);
        for (width, relayout) in [(1280.0, false), (1280.0, true), (1000.0, true), (1280.0, true)] {
            if relayout {
                crate::frame::mark_font_layout_dirty(&mut doc.root);
                renderer.layout_engine().layout_no_cascade(&mut doc, width);
            }
            let node = doc.get_node(doc.get_element_by_id("case").unwrap()).unwrap();
            assert!(!node.layout.line_cache.is_empty(), "must exercise inline-content layout");
            let border_width = width.min(1200.0);
            let margin = (width - border_width) / 2.0;
            assert!((node.layout.border_rect.w - border_width).abs() < 0.01);
            assert!((node.layout.border_rect.x - margin).abs() < 0.01);
            assert!((node.layout.resolved_margin_left - margin).abs() < 0.01);
            assert!((node.layout.resolved_margin_right - margin).abs() < 0.01);
            assert!((node.layout.content_rect.x - margin - 15.0).abs() < 0.01);
        }
    }
}

#[test]
fn inline_content_auto_margin_preserves_single_auto_and_explicit_width() {
    for (width, margins, left, right) in [
        ("auto", "0 20px 0 auto", 60.0, 20.0),
        ("auto", "0 auto 0 20px", 20.0, 60.0),
        ("1200px", "0 auto", 40.0, 40.0),
    ] {
        let html = format!(
            "<style>body{{margin:0}}#case{{width:{width};max-width:1200px;margin:{margins}}}</style><div id=case>Text</div>"
        );
        let mut renderer = Renderer::new();
        let doc = renderer.load_html(&html, 1280.0);
        let node = doc.get_node(doc.get_element_by_id("case").unwrap()).unwrap();
        assert!((node.layout.border_rect.w - 1200.0).abs() < 0.01);
        assert!((node.layout.border_rect.x - left).abs() < 0.01);
        assert!((node.layout.resolved_margin_left - left).abs() < 0.01);
        assert!((node.layout.resolved_margin_right - right).abs() < 0.01);
    }
}

#[test]
fn inline_content_auto_margin_excludes_inline_blocks_and_floats() {
    for mode in ["display:inline-block", "float:left", "float:right"] {
        let html = format!(
            "<style>body{{margin:0}}#case{{{mode};width:200px;max-width:1200px;margin:0 auto}}</style><div id=case>Text</div>"
        );
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html(&html, 1280.0);
        for relayout in [false, true] {
            if relayout {
                crate::frame::mark_font_layout_dirty(&mut doc.root);
                renderer.layout_engine().layout_no_cascade(&mut doc, 1280.0);
            }
            let node = doc.get_node(doc.get_element_by_id("case").unwrap()).unwrap();
            assert!((node.layout.border_rect.w - 200.0).abs() < 0.01);
            assert_eq!(node.layout.resolved_margin_left, 0.0);
            assert_eq!(node.layout.resolved_margin_right, 0.0);
        }
    }
}

#[test]
fn atomic_inline_block_child_keeps_unicode_line_offsets_on_font_relayout() {
    let fixture = include_str!("../../examples/html/icann_atomic_unicode_offsets.html");
    for inline_block in [false, true] {
        let html = if inline_block {
            format!("{fixture}<style>#atomic{{display:inline-block}}</style>")
        } else {
            fixture.to_owned()
        };
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html(&html, 900.0);
        for relayout in [false, true] {
            let context = format!("inline_block={inline_block}, font_relayout={relayout}");
            if relayout {
                crate::frame::mark_font_layout_dirty(&mut doc.root);
                renderer.layout_engine().layout_no_cascade(&mut doc, 900.0);
            }
            let id = doc.get_element_by_id("case").unwrap();
            let node = doc.get_node(id).unwrap();
            assert_eq!(collect_flat_text(node), " \u{2013}Z", "{context}");
            let atomic_id = doc.get_element_by_id("atomic").unwrap();
            let atomic = node.effective_children().iter()
                .find(|child| child.node_id == atomic_id).unwrap();
            assert_eq!(collect_flat_text(atomic), "AA", "{context}");
            assert_eq!(crate::layout::inline_layout::flat_text_child_range(node, atomic), Some((0, 0)), "{context}");
            let paragraph = if inline_block {
                assert_eq!(atomic.used_display(), Display::InlineBlock, "{context}");
                node
            } else {
                // CSS2 9.2.1.1 splits the ordinary inline anchor around its
                // block child. The following text owns an anonymous paragraph.
                assert_eq!(atomic.used_display(), Display::Inline, "{context}");
                assert!(node.layout.line_cache.is_empty(), "{context}");
                let mut paragraphs = node.effective_children().iter().filter(|child|
                    child.tag == "anonymous-block" && collect_flat_text(child) == " \u{2013}Z");
                let paragraph = paragraphs.next().unwrap_or_else(|| panic!("{context}: following Unicode paragraph"));
                assert!(paragraphs.next().is_none(), "{context}: one canonical Unicode paragraph");
                paragraph
            };
            let flat = collect_flat_text(paragraph);
            assert_eq!(flat, " \u{2013}Z", "{context}");
            assert!(!paragraph.layout.line_cache.is_empty(), "{context}");
            let mut unicode_lines = 0;
            for line in &paragraph.layout.line_cache {
                assert!(flat.is_char_boundary(line.text_start), "{context}: {line:?}");
                assert!(flat.is_char_boundary(line.text_start + line.text_length), "{context}: {line:?}");
                if line.text_length == 0 {
                    // Atomic-only lines have box geometry, not shaped text carets.
                    assert!(line.char_x.is_empty(), "{context}: {line:?}");
                } else {
                    // After an inline-block the separating space is inside the
                    // line; after the split block it is leading and collapses.
                    let expected = if inline_block { " \u{2013}Z" } else { "\u{2013}Z" };
                    assert_eq!(&flat[line.text_start..line.text_start + line.text_length], expected,
                        "{context}: {line:?}");
                    assert_eq!(line.char_x.len(), line.text_length + 1, "{context}: {line:?}");
                    assert!(line.char_x.iter().all(|x| x.is_finite()), "{context}: {line:?}");
                    assert!(line.char_x.last().unwrap() > line.char_x.first().unwrap(), "{context}: {line:?}");
                    let before_space = get_caret_x(&flat, &paragraph.layout.inline_runs, line, 0);
                    let visible_start = get_caret_x(&flat, &paragraph.layout.inline_runs, line, 1);
                    if inline_block {
                        assert!(visible_start > before_space, "{context}: visible separator must advance: {line:?}");
                        assert!((before_space + line.text_x_offset - atomic.layout.border_rect.right()).abs() < 0.01,
                            "{context}: text origin must follow atomic box: {line:?}");
                    } else {
                        assert_eq!(before_space, visible_start, "{context}: collapsed leading space must not advance: {line:?}");
                        // The excluded source boundary ties the visible start;
                        // hit testing canonically returns the retained boundary.
                        assert_eq!(get_offset_from_x(&flat, &paragraph.layout.inline_runs, line, before_space), 1,
                            "{context}: collapsed source boundary tie: {line:?}");
                    }
                    let mut previous_x = None;
                    for offset in flat.char_indices().map(|(offset, _)| offset)
                        .chain(std::iter::once(flat.len()))
                        .filter(|offset| *offset >= line.text_start
                            && *offset <= line.text_start + line.text_length)
                    {
                        let x = get_caret_x(&flat, &paragraph.layout.inline_runs, line, offset);
                        assert!(x.is_finite(), "{context}: offset={offset}, {line:?}");
                        if let Some(previous) = previous_x {
                            assert!(x > previous, "{context}: offset={offset}, {line:?}");
                        }
                        previous_x = Some(x);
                        assert_eq!(get_offset_from_x(&flat, &paragraph.layout.inline_runs, line, x), offset,
                            "{context}: offset={offset}, {line:?}");
                    }
                    unicode_lines += 1;
                }
            }
            assert_eq!(unicode_lines, 1, "{context}: Unicode text must remain shaped on one line");
        }
    }
}

#[test]
fn editable_shaped_hit_testing_never_splits_a_visible_grapheme() {
    use unicode_segmentation::UnicodeSegmentation;
    for text in ["ae\u{301}b", "a👩‍💻b", "a🇲🇦b", "مَرْحَبًا"] {
        let doc = load_with_fonts(&format!("<p id=p contenteditable=true>{text}</p>"));
        let id = doc.get_element_by_id("p").unwrap();
        let node = doc.get_node(id).unwrap();
        let flat = collect_flat_text(node);
        let boundaries: Vec<_> = flat
            .grapheme_indices(true)
            .map(|(at, _)| at)
            .chain(std::iter::once(flat.len()))
            .collect();
        for line in &node.layout.line_cache {
            assert!(!line.char_x.is_empty());
            for step in 0..200 {
                let x = line.x + step as f32 * line.width / 199.0;
                let offset = get_offset_from_x(&flat, &node.layout.inline_runs, line, x);
                assert!(boundaries.contains(&offset), "{text:?} at {x}: {offset}");
            }
        }
    }
}

#[test]
fn editable_state_inherits_and_respects_false_and_plaintext_hosts() {
    let doc = load_with_fonts(
        "<div contenteditable=true><span id=yes>yes</span><div contenteditable=false><span id=no>no</span><span id=again contenteditable=plaintext-only>again</span></div><span id=invalid contenteditable=invalid>inherits</span></div><div id=plain contenteditable=plaintext-only>plain</div><p id=ordinary>ordinary</p>",
    );
    for (name, expected) in [
        ("yes", true),
        ("no", false),
        ("again", true),
        ("invalid", true),
        ("plain", true),
        ("ordinary", false),
    ] {
        assert_eq!(
            crate::dom::is_in_contenteditable_by_id(
                &doc.root,
                doc.get_element_by_id(name).unwrap()
            ),
            expected,
            "{name}"
        );
    }
}

#[test]
fn document_editor_opt_in_allows_click_edit_without_editing_ordinary_pages() {
    for enabled in [false, true] {
        let mut doc = load_with_fonts("<p id=text>Editable demo</p>");
        doc.editor.read_only = !enabled;
        let id = doc.get_element_by_id("text").unwrap();
        let line = doc.get_node(id).unwrap().layout.line_cache[0].clone();
        assert!(doc.editor.handle_mouse_event(
            &doc.root,
            HtmlEventType::MouseDown,
            (line.x + 2.0, line.y + line.height / 2.0),
            0
        ));
        assert_eq!(
            doc.editor.handle_key_event(
                &mut doc.root,
                HtmlEventType::KeyDown,
                'x' as u32,
                Some('x'),
                false
            ),
            enabled
        );
        assert_eq!(collect_flat_text(&doc.root).contains('x'), enabled);
    }
}

#[test]
fn editing_table_content_invalidates_ancestor_geometry_and_expands_rows() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html("<div contenteditable=true><table style='width:200px'><tr><td id=cell>One</td><td>Two</td></tr></table></div>", 400.0);
    let id = doc.get_element_by_id("cell").unwrap();
    let node = doc.get_node(id).unwrap();
    let before = node.layout.border_rect.h;
    let line = node.layout.line_cache[0].clone();
    doc.editor.handle_mouse_event(
        &doc.root,
        HtmlEventType::MouseDown,
        (line.x + 2.0, line.y + line.height / 2.0),
        0,
    );
    for ch in " more words".repeat(20).chars() {
        assert!(doc.process_key_event(
            HtmlEventType::KeyDown,
            ch as u32,
            Some(ch),
            false,
            false,
            false,
            false
        ));
    }
    renderer.layout_engine().layout_no_cascade(&mut doc, 400.0);
    let cell = doc.get_node(id).unwrap();
    assert!(cell.layout.border_rect.h > before);
    for line in &cell.layout.line_cache {
        assert!(
            line.y + line.height <= cell.layout.padding_rect.bottom() + 1.0,
            "edited cell must grow around its lines"
        );
    }
}

#[test]
fn empty_contenteditable_caret_lines_use_computed_height_and_direction() {
    for direction in ["ltr", "rtl"] {
        for text in ["", "Hello<br>"] {
            let doc = load_with_fonts(&format!(
                "<div id=edit contenteditable=true style='width:200px;font:20px/40px sans-serif;direction:{direction}'>{text}</div>"
            ));
            let node = doc
                .get_node(doc.get_element_by_id("edit").unwrap())
                .unwrap();
            let line = node.layout.line_cache.last().expect("editing line");
            assert_eq!(line.text_length, 0);
            assert!(
                (line.height - 40.0).abs() < 0.1,
                "empty editing line must retain computed line-height"
            );
            let expected_x = if direction == "rtl" {
                node.layout.content_rect.right()
            } else {
                node.layout.content_rect.x
            };
            assert!(
                (line.x - expected_x).abs() < 0.1,
                "empty caret line must use the inline-start edge: direction={direction}, text={text:?}, x={}, expected={expected_x}",
                line.x
            );
        }
    }
}

fn find_editable_box(root: &WebCore) -> Option<&WebCore> {
    if root
        .attributes
        .get("contenteditable")
        .map(|v| v == "true")
        .unwrap_or(false)
    {
        return Some(root);
    }
    for child in &root.children {
        if let Some(b) = find_editable_box(child) {
            return Some(b);
        }
    }
    None
}

#[test]
fn user_select_none_blocks_mouse_selection() {
    let mut doc = load_with_fonts(
        r#"<style>
             body { margin: 0; font: 16px/20px sans-serif; }
             #no { user-select: none; }
           </style>
           <div id="no">not selectable</div>
           <div id="yes">selectable</div>"#,
    );

    let no = doc.get_element_by_id("no").unwrap();
    let yes = doc.get_element_by_id("yes").unwrap();
    let no_rect = doc.get_box_by_id(no).unwrap().layout.border_rect;
    let yes_rect = doc.get_box_by_id(yes).unwrap().layout.border_rect;

    let blocked = doc.editor.handle_mouse_event(
        &doc.root,
        HtmlEventType::MouseDown,
        (no_rect.x + 4.0, no_rect.y + no_rect.h * 0.5),
        0,
    );
    assert!(!blocked);
    assert_eq!(doc.editor.caret_box, None);

    let allowed = doc.editor.handle_mouse_event(
        &doc.root,
        HtmlEventType::MouseDown,
        (yes_rect.x + 4.0, yes_rect.y + yes_rect.h * 0.5),
        0,
    );
    assert!(allowed);
    assert!(doc.editor.caret_box.is_some());
}

#[test]
fn user_select_all_selects_the_whole_element() {
    let mut doc = load_with_fonts(
        r#"<style>
             body { margin: 0; font: 16px/20px sans-serif; }
             #all { user-select: all; }
           </style>
           <div id="all">select all text</div>"#,
    );

    let all = doc.get_element_by_id("all").unwrap();
    let rect = doc.get_box_by_id(all).unwrap().layout.border_rect;

    let selected = doc.editor.handle_mouse_event(
        &doc.root,
        HtmlEventType::MouseDown,
        (rect.x + 4.0, rect.y + rect.h * 0.5),
        0,
    );

    assert!(selected);
    assert_eq!(doc.editor.caret_box, Some(all));
    assert_eq!(
        doc.editor.sel_args(),
        (Some(0), Some("select all text".len()))
    );
}

/// css-ui-4 §5.1: a selection started inside a `user-select: contain`
/// element cannot be extended outside it. Chrome 155 does not implement
/// `contain`; this follows the spec.
#[test]
fn user_select_contain_bounds_a_drag_started_inside() {
    let mut doc = load_with_fonts(
        r#"<style>
             body { margin: 0; font: 16px/20px sans-serif; }
             #c { user-select: contain; }
           </style>
           <div id="p">before <span id="c">inside text</span> after</div>"#,
    );
    let p = doc.get_element_by_id("p").unwrap();
    let rect = doc.get_box_by_id(p).unwrap().layout.border_rect;
    let start = "before ".len();
    let end = start + "inside text".len();
    let x_at = |doc: &crate::Document, offset: usize| {
        let node = doc.get_box_by_id(p).unwrap();
        let line = &node.layout.line_cache[0];
        line.x + line.char_x[offset - line.text_start]
    };
    let y = rect.y + 10.0;
    let anchor = x_at(&doc, start + 3) + 1.0;
    for (to, expected) in [(rect.x + rect.w - 1.0, end), (rect.x + 1.0, start)] {
        assert!(doc.editor.handle_mouse_event(&doc.root, HtmlEventType::MouseDown, (anchor, y), 0));
        assert!(doc.editor.handle_mouse_event(&doc.root, HtmlEventType::MouseMove, (to, y), 0));
        doc.editor.handle_mouse_event(&doc.root, HtmlEventType::MouseUp, (to, y), 0);
        let (lo, hi) = ((start + 3).min(expected), (start + 3).max(expected));
        assert_eq!(doc.editor.sel_args(), (Some(lo), Some(hi)), "drag to {to}");
    }
    // A drag started outside the element is not bounded by it.
    let outside = x_at(&doc, 2) + 1.0;
    doc.editor.handle_mouse_event(&doc.root, HtmlEventType::MouseDown, (outside, y), 0);
    doc.editor.handle_mouse_event(&doc.root, HtmlEventType::MouseMove, (rect.x + rect.w - 1.0, y), 0);
    let (_, hi) = doc.editor.sel_args();
    assert!(hi.unwrap() > end, "{:?}", doc.editor.sel_args());
}

#[test]
fn anonymous_inline_selection_respects_restored_and_excluded_spans() {
  for block_label in [false, true] {
    for (parent, child, allowed) in [("text", "none", false), ("none", "text", true)] {
        let mut doc = load_with_fonts(&format!(
            "<label id=l style='user-select:{parent};display:{}'><span style='user-select:{child}'>inline text</span><input style='display:block'></label>",
            if block_label { "block" } else { "inline" },
        ));
        let id = doc.get_element_by_id("l").unwrap();
        let (owner_id, fragment) = split_label_selection_paragraph(&doc, id, block_label);
        let line = &fragment.layout.line_cache[0];
        let flat = collect_flat_text(fragment);
        assert_eq!(flat, "inline text");
        assert_eq!(line.text_x_offset, 0.0, "no atomic prefix in label paragraph: {line:?}");
        let point = (
            get_caret_x(&flat, &fragment.layout.inline_runs, line, 2) + line.text_x_offset,
            line.y + line.height / 2.0,
        );
        let hit = crate::layout::hit_test::point_to_hit(&doc.root, point, 0).unwrap();
        assert_eq!((hit.node_id, hit.local_offset), (owner_id, 2), "block_label={block_label}/{parent}/{child}");
        assert_eq!(
            doc.editor
                .handle_mouse_event(&doc.root, HtmlEventType::MouseDown, point, 0),
            allowed,
            "block_label={block_label}/{parent}/{child}"
        );
        if allowed {
            assert_eq!(doc.editor.caret_box, Some(owner_id));
        } else {
            assert_eq!(doc.editor.caret_box, None);
        }
    }
  }
}

fn split_label_selection_paragraph(doc: &Document, label_id: u32, block_label: bool) -> (u32, &WebCore) {
    let label = doc.get_node(label_id).unwrap();
    if block_label {
        let fragment = label.children.iter()
            .find(|node| node.node_id == 0 && !node.layout.line_cache.is_empty())
            .expect("block label retains its anonymous text paragraph");
        (label_id, fragment)
    } else {
        // CSS2 9.2.1.1 promotes the block inside the inline label to the
        // surrounding block flow. Text is owned by that containing paragraph.
        let body = crate::dom::query_selector(&doc.root, "body").unwrap();
        assert!(label.layout.line_cache.is_empty());
        assert!(!body.layout.line_cache.is_empty());
        assert_ne!(body.node_id, 0);
        assert_ne!(body.node_id, label_id);
        (body.node_id, body)
    }
}

#[test]
fn anonymous_inline_selection_highlight_excludes_none() {
  for block_label in [false, true] {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(&format!(
        "<style>body{{margin:0;background:white;color:black;font:16px/20px Arial}}\
         ::selection{{background:#00ff00;color:black}}</style>\
         <label id=l style='user-select:none;display:{}'><span style='user-select:text'>first</span><span style='user-select:none'>excluded</span><span style='user-select:text'>last</span><input style='display:block'></label>",
        if block_label { "block" } else { "inline" },
    ), 900.0);
    let id = doc.get_element_by_id("l").unwrap();
    let (owner_id, paragraph) = split_label_selection_paragraph(&doc, id, block_label);
    let flat = collect_flat_text(paragraph);
    assert_eq!(flat, "firstexcludedlast");
    let line = paragraph.layout.line_cache[0].clone();
    let xs = [0, 5, 13, 17].map(|offset|
        get_caret_x(&flat, &paragraph.layout.inline_runs, &line, offset) + line.text_x_offset);
    let mut before = tiny_skia::Pixmap::new(900, 120).unwrap();
    renderer.render(&mut doc, &mut before, 1.0);
    doc.editor.set_caret_from_hit(owner_id, 0, false);
    doc.editor.set_caret_from_hit(owner_id, 17, true);
    assert_eq!(
        doc.editor.selection_segments(&doc.root),
        vec![(owner_id, 0, 5), (owner_id, 13, 17)],
        "block_label={block_label}",
    );
    renderer.invalidate_display_list();
    let mut after = tiny_skia::Pixmap::new(900, 120).unwrap();
    renderer.render(&mut doc, &mut after, 1.0);
    let changes = |left: f32, right: f32| {
        let mut count = 0;
        for y in line.y.ceil().max(0.0) as u32..(line.y + line.height).floor().min(120.0) as u32 {
            for x in left.ceil().max(0.0) as u32..right.floor().min(900.0) as u32 {
                let index = (y * 900 + x) as usize;
                count += usize::from(before.pixels()[index] != after.pixels()[index]);
            }
        }
        count
    };
    assert_eq!(changes(xs[1], xs[2]), 0, "excluded text pixels: block_label={block_label}");
    assert!(changes(xs[0], xs[1]) > 0, "first selection must paint: block_label={block_label}");
    assert!(changes(xs[2], xs[3]) > 0, "last selection must paint: block_label={block_label}");
  }
}

#[test]
fn anonymous_inline_atomic_selection_keeps_real_owner_offsets() {
  for block_label in [false, true] {
    let mut doc = load_with_fonts(
        &format!("<label id=l style='display:{}'>prefix <span style='user-select:all'>atomic <b>text</b></span><input style='display:block'></label>",
            if block_label { "block" } else { "inline" }),
    );
    let id = doc.get_element_by_id("l").unwrap();
    let (owner_id, fragment) = split_label_selection_paragraph(&doc, id, block_label);
    let line = &fragment.layout.line_cache[0];
    let flat = collect_flat_text(fragment);
    assert_eq!(flat, "prefix atomic text");
    assert_eq!(line.text_x_offset, 0.0, "no atomic prefix in label paragraph: {line:?}");
    let start = flat.find("atomic").unwrap();
    assert_eq!(start, 7);
    let point = (
        get_caret_x(&flat, &fragment.layout.inline_runs, line, start + 2) + line.text_x_offset,
        line.y + line.height / 2.0,
    );
    let hit = crate::layout::hit_test::point_to_hit(&doc.root, point, 0).unwrap();
    assert_eq!((hit.node_id, hit.local_offset), (owner_id, start + 2), "block_label={block_label}");
    assert!(
        doc.editor
            .handle_mouse_event(&doc.root, HtmlEventType::MouseDown, point, 0)
    );
    assert_eq!(doc.editor.caret_box, Some(owner_id));
    assert_eq!(
        doc.editor.selection_segments(&doc.root),
        vec![(owner_id, start, start + "atomic text".len())],
        "block_label={block_label}",
    );
  }
}

#[test]
fn split_inline_text_hits_preserve_paragraph_links_and_native_controls() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(
        "<style>body{margin:0;font:16px/20px Arial}#host{width:320px}\
         #panel{height:32px}#control{display:block;width:300px;height:32px}</style>\
         <div id=host><a id=link href='/target'>prefix<div id=panel>block</div>suffix</a>\
         <label id=wrapper>label<input id=control value='editable'></label></div>",
        400.0,
    );
    let host_id = doc.get_element_by_id("host").unwrap();
    let host = doc.get_node(host_id).unwrap();
    let flat = collect_flat_text(host);
    assert!(flat.starts_with("prefixsuffix"));
    let line = host.layout.line_cache.iter().find(|line|
        line.text_start <= 2 && line.text_start + line.text_length > 2).unwrap();
    let point = (get_caret_x(&flat, &host.layout.inline_runs, line, 2) + line.text_x_offset,
        line.y + line.height / 2.0);
    let hit = crate::layout::hit_test::point_to_hit(&doc.root, point, 0).unwrap();
    assert_eq!((hit.node_id, hit.local_offset), (host_id, 2));
    assert_eq!(crate::layout::hit_test::hit_test_link(&doc.root, point, 0).as_deref(), Some("/target"));
    assert!(doc.editor.handle_mouse_event(&doc.root, HtmlEventType::MouseDown, point, 0));
    assert_eq!(doc.editor.caret_box, Some(host_id));
    let control_id = doc.get_element_by_id("control").unwrap();
    let control = doc.get_node(control_id).unwrap().layout.border_rect;
    let control_point = (control.right() - 4.0, control.y + control.h / 2.0);
    let wrapper = doc.get_node(doc.get_element_by_id("wrapper").unwrap()).unwrap();
    assert!(!wrapper.layout.box_fragments.iter().any(|fragment|
        control_point.0 >= fragment.x && control_point.0 < fragment.right()
            && control_point.1 >= fragment.y && control_point.1 < fragment.bottom()));
    assert_eq!(crate::layout::hit_test::point_to_hit(&doc.root, control_point, 0).unwrap().node_id,
        control_id, "native text hit must cross the split wrapper's fragment bounds");
    assert_eq!(crate::layout::hit_test::hit_test_box_at(&doc.root, control_point, 0), control_id,
        "native pointer targeting must remain unchanged");
}

#[test]
fn initial_inline_selection_respects_descendant_used_values() {
    for (parent, child, allowed) in [
        ("text", "none", false),
        ("none", "auto", false),
        ("none", "text", true),
        ("text", "text", true),
    ] {
        let mut doc = load_with_fonts(&format!(
            "<p id=p style='user-select:{parent}'>before <span style='user-select:{child}'>inside</span> after</p>"
        ));
        let id = doc.get_element_by_id("p").unwrap();
        let node = doc.get_node(id).unwrap();
        let flat = collect_flat_text(node);
        let offset = flat.find("inside").unwrap() + 2;
        let line = &node.layout.line_cache[0];
        let point = (
            get_caret_x(&flat, &node.layout.inline_runs, line, offset),
            line.y + line.height / 2.0,
        );
        assert_eq!(
            doc.editor
                .handle_mouse_event(&doc.root, HtmlEventType::MouseDown, point, 0),
            allowed,
            "{parent}/{child}"
        );
        if allowed {
            assert_eq!(doc.editor.caret_box, Some(id));
        }
    }
}

#[test]
fn inline_user_select_all_selects_rendered_range_in_line_owner() {
    let mut doc = load_with_fonts(
        "<p id=p>before <span style='user-select:all'>atomic <b>text</b></span> after</p>",
    );
    let id = doc.get_element_by_id("p").unwrap();
    let node = doc.get_node(id).unwrap();
    let flat = collect_flat_text(node);
    let start = flat.find("atomic").unwrap();
    let end = start + "atomic text".len();
    let line = &node.layout.line_cache[0];
    let point = (
        get_caret_x(&flat, &node.layout.inline_runs, line, start + 2),
        line.y + line.height / 2.0,
    );
    assert!(
        doc.editor
            .handle_mouse_event(&doc.root, HtmlEventType::MouseDown, point, 0)
    );
    assert_eq!(doc.editor.caret_box, Some(id));
    assert_eq!(
        doc.editor.selection_segments(&doc.root),
        vec![(id, start, end)]
    );
}

#[test]
fn inline_selection_paint_excludes_none_and_restores_text() {
    for parent in ["text", "none"] {
        let mut doc = load_with_fonts(&format!(
            "<p id=p style='user-select:{parent}'><span style='user-select:text'>first</span><span style='user-select:none'>excluded</span><span style='user-select:text'>last</span></p>"
        ));
        let id = doc.get_element_by_id("p").unwrap();
        doc.editor.set_caret_from_hit(id, 0, false);
        doc.editor
            .set_caret_from_hit(id, "firstexcludedlast".len(), true);
        assert_eq!(
            doc.editor.selection_segments(&doc.root),
            vec![(id, 0, 5), (id, 13, 17)],
            "{parent}"
        );
    }
}

#[test]
fn explicit_user_select_text_restores_selection_inside_none() {
    for (value, allowed) in [
        ("auto", false),
        ("none", false),
        ("text", true),
        ("all", true),
    ] {
        let mut doc = load_with_fonts(&format!(
            "<div style='user-select:none'><p id=p style='user-select:{value}'>selectable text</p></div>"
        ));
        let id = doc.get_element_by_id("p").unwrap();
        let line = doc.get_node(id).unwrap().layout.line_cache[0].clone();
        assert_eq!(
            doc.editor.handle_mouse_event(
                &doc.root,
                HtmlEventType::MouseDown,
                (line.x + 5.0, line.y + line.height / 2.0),
                0
            ),
            allowed,
            "{value}"
        );
    }
}

#[test]
fn user_select_all_propagates_atomically_but_text_descendant_is_independent() {
    for (value, outer_selected) in [("auto", true), ("all", true), ("text", false)] {
        let mut doc = load_with_fonts(&format!(
            "<div id=outer style='user-select:all'><p id=p style='user-select:{value}'>inner text</p><p>outer text</p></div>"
        ));
        let id = doc.get_element_by_id("p").unwrap();
        let outer = doc.get_element_by_id("outer").unwrap();
        let line = doc.get_node(id).unwrap().layout.line_cache[0].clone();
        assert!(doc.editor.handle_mouse_event(
            &doc.root,
            HtmlEventType::MouseDown,
            (line.x + 5.0, line.y + line.height / 2.0),
            0
        ));
        assert_eq!(
            doc.editor.caret_box,
            Some(if outer_selected { outer } else { id }),
            "{value}"
        );
        assert_eq!(doc.editor.has_selection(), outer_selected, "{value}");
    }
}

#[test]
fn cross_container_selection_excludes_none_but_includes_restored_descendant() {
    let mut doc = load_with_fonts(
        "<p id=a>first</p><div style='user-select:none'><p id=b>excluded</p><p id=c style='user-select:text'>included</p></div><p id=d>last</p>",
    );
    let ids = ["a", "b", "c", "d"].map(|s| doc.get_element_by_id(s).unwrap());
    let points = [ids[0], ids[3]].map(|id| {
        let line = &doc.get_node(id).unwrap().layout.line_cache[0];
        (line.x + 2.0, line.y + line.height / 2.0)
    });
    doc.process_mouse_event(HtmlEventType::MouseDown, points[0], 0);
    doc.process_mouse_event(HtmlEventType::MouseMove, points[1], 0);
    doc.process_mouse_event(HtmlEventType::MouseUp, points[1], 0);
    assert_eq!(
        doc.editor
            .selection_segments(&doc.root)
            .iter()
            .map(|s| s.0)
            .collect::<Vec<_>>(),
        [ids[0], ids[2], ids[3]]
    );
}

#[test]
fn selecting_plain_text_does_not_make_it_editable() {
    let mut doc = load_with_fonts(r#"<div id="plain">fixed text</div>"#);
    let plain = doc.get_element_by_id("plain").unwrap();
    let rect = doc.get_box_by_id(plain).unwrap().layout.border_rect;
    assert!(doc.editor.handle_mouse_event(
        &doc.root,
        HtmlEventType::MouseDown,
        (rect.x + 4.0, rect.y + rect.h * 0.5),
        0,
    ));
    assert!(doc.editor.caret_info().is_none());
    assert_eq!(doc.editor.caret_box, Some(plain));
    assert!(!doc.editor.handle_key_event(
        &mut doc.root,
        HtmlEventType::KeyPress,
        88,
        Some('X'),
        false,
    ));
    assert_eq!(
        crate::layout::inline_layout::collect_flat_text(doc.get_box_by_id(plain).unwrap()),
        "fixed text",
    );
}

#[test]
fn readonly_page_shift_click_extends_and_secondary_click_preserves_selection() {
    let mut doc = load_with_fonts("<p id=p>abcdefgh</p>");
    let id = doc.get_element_by_id("p").unwrap();
    let first = crate::layout::hit_test::offset_to_point(&doc.root, id, 1, 0.0, 0.0).unwrap();
    let last = crate::layout::hit_test::offset_to_point(&doc.root, id, 6, 0.0, 0.0).unwrap();
    let first = (first.0, first.1 + 5.0);
    let last = (last.0, last.1 + 5.0);
    doc.process_mouse_event(HtmlEventType::MouseDown, first, 0);
    doc.process_mouse_event(HtmlEventType::MouseUp, first, 0);
    let anchor = doc.editor.sel_anchor;
    doc.process_mouse_event_with_modifiers(
        HtmlEventType::MouseDown,
        last,
        0,
        false,
        true,
        false,
        false,
    );
    doc.process_mouse_event_with_modifiers(
        HtmlEventType::MouseUp,
        last,
        0,
        false,
        true,
        false,
        false,
    );
    assert_eq!(doc.editor.sel_anchor, anchor);
    assert!(doc.editor.has_selection());
    assert!(doc.editor.caret_info().is_none());
    let range = (doc.editor.sel_start, doc.editor.sel_end);
    doc.process_mouse_event(HtmlEventType::MouseDown, first, 2);
    doc.process_mouse_event(HtmlEventType::MouseUp, first, 2);
    assert_eq!((doc.editor.sel_start, doc.editor.sel_end), range);
}

#[test]
fn caret_extension_does_not_reuse_another_containers_anchor() {
    let mut editor = crate::dom::Editor::new();
    editor.set_caret_from_hit(1, 5, false);
    editor.set_caret_from_hit(2, 1, true);
    assert_eq!(
        (editor.sel_anchor, editor.sel_start, editor.sel_end),
        (1, 1, 1)
    );
}

#[test]
fn mixed_block_label_text_has_a_real_selection_owner() {
    let mut doc = load_with_fonts(
        "<style>label,input{display:block}</style><label id=l>UTF-16 length limit<input value=ab></label>",
    );
    let id = doc.get_element_by_id("l").unwrap();
    let fragment = doc
        .get_node(id)
        .unwrap()
        .children
        .iter()
        .find(|child| !child.layout.line_cache.is_empty())
        .unwrap();
    assert_eq!(fragment.node_id, 0);
    let line = fragment.layout.line_cache[0].clone();
    let first = (line.x + 1.0, line.y + line.height / 2.0);
    let last = (line.x + line.width - 1.0, first.1);
    assert_eq!(
        crate::layout::hit_test::point_to_hit(&doc.root, first, 0)
            .unwrap()
            .node_id,
        id
    );
    doc.process_mouse_event(HtmlEventType::MouseDown, first, 0);
    doc.process_mouse_event(HtmlEventType::MouseMove, last, 0);
    doc.process_mouse_event(HtmlEventType::MouseUp, last, 0);
    assert_eq!(doc.editor.caret_box, Some(id));
    assert!(doc.editor.has_selection());
    assert!(!doc.editor.selection_segments(&doc.root).is_empty());
}

#[test]
fn readonly_drag_selects_across_text_containers_in_both_directions() {
    let mut doc =
        load_with_fonts("<p id=a>first text</p><p id=b>middle text</p><p id=c>last text</p>");
    let ids = ["a", "b", "c"].map(|s| doc.get_element_by_id(s).unwrap());
    let points = ids.map(|id| {
        let line = &doc.get_node(id).unwrap().layout.line_cache[0];
        (line.x + 5.0, line.y + line.height / 2.0)
    });
    for (a, b) in [(0, 2), (2, 0)] {
        doc.process_mouse_event(HtmlEventType::MouseDown, points[a], 0);
        doc.process_mouse_event(HtmlEventType::MouseMove, points[b], 0);
        doc.process_mouse_event(HtmlEventType::MouseUp, points[b], 0);
        let segments = doc.editor.selection_segments(&doc.root);
        assert_eq!(segments.iter().map(|s| s.0).collect::<Vec<_>>(), ids);
        assert_eq!(segments[1], (ids[1], 0, "middle text".len()));
        assert!(doc.editor.caret_info().is_none());
    }
}

// ─── char_x population ───────────────────────────────────────────────────────

#[test]
fn char_x_populated_with_font_system() {
    let doc = load_with_fonts(r#"<p contenteditable="true">Hello</p>"#);
    let node = find_editable_box(&doc.root).expect("editable box");
    assert!(
        !node.layout.line_cache.is_empty(),
        "no lines in editable box"
    );
    let line = &node.layout.line_cache[0];
    assert!(
        !line.char_x.is_empty(),
        "char_x must be populated when layout uses a real font system"
    );
}

#[test]
fn char_x_length_matches_text_plus_one() {
    // char_x has one entry per byte boundary + 1 for end-of-line
    let doc = load_with_fonts(r#"<p contenteditable="true">abc</p>"#);
    let node = find_editable_box(&doc.root).expect("editable box");
    let line = &node.layout.line_cache[0];
    // "abc" is 3 ASCII bytes → char_x length = 3+1 = 4 (or up to text_length+1)
    assert!(
        line.char_x.len() >= 4,
        "char_x should have text_length+1 entries, got {}",
        line.char_x.len()
    );
}

#[test]
fn char_x_starts_at_zero() {
    let doc = load_with_fonts(r#"<p contenteditable="true">Hello world</p>"#);
    let node = find_editable_box(&doc.root).expect("editable box");
    let line = &node.layout.line_cache[0];
    assert!(!line.char_x.is_empty());
    assert_eq!(
        line.char_x[0], 0.0,
        "first char_x entry must be 0 (relative to line.x)"
    );
}

#[test]
fn char_x_monotonically_increasing_ltr() {
    let doc = load_with_fonts(r#"<p contenteditable="true">Hello world</p>"#);
    let node = find_editable_box(&doc.root).expect("editable box");
    let line = &node.layout.line_cache[0];
    for i in 1..line.char_x.len() {
        assert!(
            line.char_x[i] >= line.char_x[i - 1],
            "char_x[{}]={} < char_x[{}]={} — positions must be non-decreasing",
            i,
            line.char_x[i],
            i - 1,
            line.char_x[i - 1]
        );
    }
}

// ─── get_caret_x accuracy ────────────────────────────────────────────────────

#[test]
fn caret_at_start_is_line_x() {
    let doc = load_with_fonts(r#"<p contenteditable="true">Test</p>"#);
    let node = find_editable_box(&doc.root).expect("editable box");
    let flat = collect_flat_text(node);
    let line = &node.layout.line_cache[0];
    let x = get_caret_x(&flat, &node.layout.inline_runs, line, line.text_start);
    assert!(
        (x - line.x).abs() < 0.5,
        "caret at start of line should equal line.x, got x={} line.x={}",
        x,
        line.x
    );
}

#[test]
fn caret_at_end_matches_line_width() {
    let doc = load_with_fonts(r#"<p contenteditable="true">Test</p>"#);
    let node = find_editable_box(&doc.root).expect("editable box");
    let flat = collect_flat_text(node);
    let line = &node.layout.line_cache[0];
    let end_off = line.text_start + line.text_length;
    // Strip trailing newline if present
    let measure_end = if end_off > 0 && flat.as_bytes().get(end_off - 1) == Some(&b'\n') {
        end_off - 1
    } else {
        end_off
    };
    let x_end = get_caret_x(&flat, &node.layout.inline_runs, line, measure_end);
    // The caret at the end should be further right than at the start
    assert!(x_end > line.x, "caret at end should be past start of line");
}

#[test]
fn caret_positions_strictly_ordered_for_distinct_chars() {
    // With real shaping, each character boundary produces a distinct x
    let doc = load_with_fonts(r#"<p contenteditable="true">Hello</p>"#);
    let node = find_editable_box(&doc.root).expect("editable box");
    let flat = collect_flat_text(node);
    let line = &node.layout.line_cache[0];
    let mut prev_x = -1.0f32;
    for i in 0..="Hello".len() {
        let off = line.text_start + i;
        let x = get_caret_x(&flat, &node.layout.inline_runs, line, off);
        assert!(
            x >= prev_x,
            "caret x at offset {} ({}) must be >= previous x {}",
            i,
            x,
            prev_x
        );
        prev_x = x;
    }
}

// ─── Thin characters: 'i', 'l', '1' ─────────────────────────────────────────
// These are the letters that the old approx got most wrong.

#[test]
fn thin_char_l_has_nonzero_width() {
    let doc = load_with_fonts(r#"<p contenteditable="true">flex</p>"#);
    let node = find_editable_box(&doc.root).expect("editable box");
    let flat = collect_flat_text(node);
    let line = &node.layout.line_cache[0];
    // "flex": f=0, l=1, e=2, x=3
    let x_before_l = get_caret_x(&flat, &node.layout.inline_runs, line, line.text_start + 1);
    let x_after_l = get_caret_x(&flat, &node.layout.inline_runs, line, line.text_start + 2);
    assert!(
        x_after_l > x_before_l,
        "'l' must have positive width: before={} after={}",
        x_before_l,
        x_after_l
    );
}

#[test]
fn thin_char_l_is_narrower_than_m() {
    // In any proportional font 'l' < 'm'
    let doc_l = load_with_fonts(r#"<p contenteditable="true">al</p>"#);
    let doc_m = load_with_fonts(r#"<p contenteditable="true">am</p>"#);
    let width_of = |doc: &Document, idx: usize| {
        let node = find_editable_box(&doc.root).unwrap();
        let flat = collect_flat_text(node);
        let line = &node.layout.line_cache[0];
        let x0 = get_caret_x(&flat, &node.layout.inline_runs, line, line.text_start + idx);
        let x1 = get_caret_x(
            &flat,
            &node.layout.inline_runs,
            line,
            line.text_start + idx + 1,
        );
        x1 - x0
    };
    let w_l = width_of(&doc_l, 1);
    let w_m = width_of(&doc_m, 1);
    assert!(
        w_l < w_m,
        "width of 'l' ({}) should be less than width of 'm' ({}) in a proportional font",
        w_l,
        w_m
    );
}

// ─── get_offset_from_x ───────────────────────────────────────────────────────

#[test]
fn offset_from_x_at_line_start_returns_start() {
    let doc = load_with_fonts(r#"<p contenteditable="true">Hello</p>"#);
    let node = find_editable_box(&doc.root).expect("editable box");
    let flat = collect_flat_text(node);
    let line = &node.layout.line_cache[0];
    // Clicking before any text should return the start offset
    let off = get_offset_from_x(&flat, &node.layout.inline_runs, line, line.x - 5.0);
    assert_eq!(
        off, line.text_start,
        "click before line start should return text_start"
    );
}

#[test]
fn offset_from_x_midpoint_selects_correct_char() {
    // Clicking at the midpoint of a character should select that character's boundary.
    // This is the key invariant: clicking inside char i should return either i or i+1.
    let doc = load_with_fonts(r#"<p contenteditable="true">Hello world</p>"#);
    let node = find_editable_box(&doc.root).expect("editable box");
    let flat = collect_flat_text(node);
    let line = &node.layout.line_cache[0];
    if line.char_x.is_empty() {
        return;
    }

    let text_slice = &flat[line.text_start..line.text_start + line.text_length];
    let mut byte_off = line.text_start;
    for (_i, ch) in text_slice.char_indices() {
        let x0 = get_caret_x(&flat, &node.layout.inline_runs, line, byte_off);
        let next = byte_off + ch.len_utf8();
        let x1 = get_caret_x(&flat, &node.layout.inline_runs, line, next);
        if (x1 - x0).abs() < 0.01 {
            byte_off = next;
            continue; // zero-width char, skip
        }
        // Click at midpoint of this character
        let mid_x = (x0 + x1) / 2.0 + 0.1; // slightly past midpoint → should give next boundary
        let recovered = get_offset_from_x(&flat, &node.layout.inline_runs, line, mid_x);
        assert!(
            recovered == byte_off || recovered == next,
            "midpoint click in char at offset {} (width {:.1}): recovered={} expected {} or {}",
            byte_off,
            x1 - x0,
            recovered,
            byte_off,
            next
        );
        byte_off = next;
    }
}

// ─── Monospace font accuracy ──────────────────────────────────────────────────

#[test]
fn monospace_chars_equal_width() {
    // In monospace font, 'i' and 'm' should have the same width.
    // Use char_x directly (populated by fill_char_x_for_line) rather than
    // get_caret_x, which uses the width approximation (not font-exact).
    let doc = load_with_fonts(r#"<p contenteditable="true"><code>im</code></p>"#);
    let node = find_editable_box(&doc.root).expect("editable box");
    let line = &node.layout.line_cache[0];
    if line.char_x.len() < 3 {
        return;
    } // skip if no font system
    let w_i = line.char_x[1] - line.char_x[0];
    let w_m = line.char_x[2] - line.char_x[1];
    // In monospace, both chars should have the same advance (within 1px)
    assert!(
        (w_i - w_m).abs() < 1.5,
        "in monospace font 'i' width ({}) should ≈ 'm' width ({})",
        w_i,
        w_m
    );
}

// ─── Bold text is wider ───────────────────────────────────────────────────────

#[test]
fn bold_text_wider_than_normal() {
    let doc_n = load_with_fonts(r#"<p contenteditable="true">Hello</p>"#);
    let doc_b = load_with_fonts(r#"<p contenteditable="true"><strong>Hello</strong></p>"#);
    let line_width = |doc: &Document| {
        let node = find_editable_box(&doc.root).unwrap();
        let line = &node.layout.line_cache[0];
        *line.char_x.last().unwrap_or(&0.0)
    };
    let w_normal = line_width(&doc_n);
    let w_bold = line_width(&doc_b);
    assert!(
        w_bold > w_normal,
        "bold text width ({}) should exceed normal text width ({})",
        w_bold,
        w_normal
    );
}

// ─── Caret / click self-consistency ──────────────────────────────────────────
// get_caret_x and get_offset_from_x must agree: clicking at the x returned by
// get_caret_x for offset O must produce offset O (or the adjacent char boundary).

#[test]
fn caret_click_roundtrip_consistent() {
    let doc = load_with_fonts(r#"<p contenteditable="true">Hello world</p>"#);
    let node = find_editable_box(&doc.root).expect("editable box");
    let flat = collect_flat_text(node);
    let line = &node.layout.line_cache[0];

    let text_slice = &flat[line.text_start..line.text_start + line.text_length];
    let mut byte_off = line.text_start;
    for ch in text_slice.chars() {
        let caret_x = get_caret_x(&flat, &node.layout.inline_runs, line, byte_off);
        // Clicking at the caret x should return this offset or the adjacent one.
        let recovered = get_offset_from_x(&flat, &node.layout.inline_runs, line, caret_x);
        let next = byte_off + ch.len_utf8();
        assert!(
            recovered == byte_off || recovered == next,
            "roundtrip failed at offset {}: caret_x={:.1}, recovered={}",
            byte_off,
            caret_x,
            recovered
        );
        byte_off = next;
    }
}

#[test]
fn caret_click_roundtrip_flex_item() {
    // Flex items are shifted by shift_rects after layout; verify the caret
    // coordinates are consistent (click → offset → caret → same position).
    let doc = load_with_fonts(
        r#"
        <div style="display:flex">
          <div id="a">Left</div>
          <div id="b">Right side</div>
        </div>"#,
    );
    let find_by_id = |root: &WebCore, id: &str| -> Option<*const WebCore> {
        fn search(node: &WebCore, id: &str) -> Option<*const WebCore> {
            if node.attributes.get("id").map(|v| v == id).unwrap_or(false) {
                return Some(node as *const WebCore);
            }
            for child in &node.children {
                if let Some(r) = search(child, id) {
                    return Some(r);
                }
            }
            None
        }
        search(root, id)
    };

    // Verify both flex items have valid line_cache with correct line.x (absolute).
    for id in &["a", "b"] {
        let ptr = find_by_id(&doc.root, id).expect("flex item not found");
        let node = unsafe { &*ptr };
        assert!(
            !node.layout.line_cache.is_empty(),
            "flex item '{}' has no line_cache",
            id
        );
        let line = &node.layout.line_cache[0];
        // line.x must be non-negative (absolute document coordinate).
        assert!(
            line.x >= 0.0,
            "flex item '{}' line.x={} must be ≥ 0",
            id,
            line.x
        );
    }

    // For the second flex item: clicking at midline should give a valid offset.
    let ptr_b = find_by_id(&doc.root, "b").expect("flex item b");
    let node_b = unsafe { &*ptr_b };
    let flat = collect_flat_text(node_b);
    let line = &node_b.layout.line_cache[0];
    let mid_x = line.x + line.width / 2.0;
    let off = get_offset_from_x(&flat, &node_b.layout.inline_runs, line, mid_x);
    // Offset must be within the line's text range.
    assert!(
        off >= line.text_start && off <= line.text_start + line.text_length,
        "offset {} out of range [{}, {}] for mid-click in flex item b",
        off,
        line.text_start,
        line.text_start + line.text_length
    );
    // Caret x for this offset must be <= mid_x + one char width.
    let caret_x = get_caret_x(&flat, &node_b.layout.inline_runs, line, off);
    assert!(
        caret_x <= mid_x + 20.0,
        "caret_x={:.1} is far past mid_x={:.1}",
        caret_x,
        mid_x
    );
}

// ─── Empty block after Enter ──────────────────────────────────────────────────

#[test]
fn empty_paragraph_has_line_cache() {
    // An empty <p> (no children, no text) must get a placeholder line so the
    // caret can be positioned inside it (e.g. after pressing Enter).
    let doc = load_with_fonts(r#"<p contenteditable="true"></p>"#);
    let node = find_editable_box(&doc.root).expect("editable box");
    assert!(
        !node.layout.line_cache.is_empty(),
        "empty <p> must have a placeholder line for caret positioning"
    );
    let line = &node.layout.line_cache[0];
    assert!(
        line.height > 0.0,
        "placeholder line must have positive height"
    );
}

#[test]
fn empty_paragraph_has_nonzero_height() {
    let doc = load_with_fonts(r#"<p contenteditable="true"></p>"#);
    let node = find_editable_box(&doc.root).expect("editable box");
    assert!(
        node.layout.border_rect.h > 0.0,
        "empty <p> must have non-zero height so it's visible and clickable"
    );
}

#[test]
fn empty_editing_host_uses_line_height_without_expanding_plain_blocks() {
    let doc = load_with_fonts(
        r#"<style>#editor { line-height: 32px; }</style>
           <div id="editor" contenteditable="true"></div><div id="plain"></div>"#,
    );
    let editor = doc.get_element_by_id("editor").unwrap();
    let plain = doc.get_element_by_id("plain").unwrap();
    let editor = doc.get_box_by_id(editor).unwrap();
    let plain = doc.get_box_by_id(plain).unwrap();
    assert_eq!(editor.layout.line_cache.len(), 1);
    assert!((editor.layout.line_cache[0].height - 32.0).abs() <= 1.0);
    assert!(editor.layout.border_rect.h >= editor.layout.line_cache[0].height);
    assert!(plain.layout.line_cache.is_empty());
    assert_eq!(plain.layout.border_rect.h, 0.0);
}

#[test]
fn hr_unaffected_by_empty_block_fix() {
    // <hr> is a void element — the empty-block placeholder must NOT be added.
    let doc = load_with_fonts(r#"<div><hr/><p>text</p></div>"#);
    // Find the <hr> box — it must have an empty line_cache (no text placeholder).
    fn find_hr(node: &WebCore) -> Option<&WebCore> {
        if node.tag == "hr" {
            return Some(node);
        }
        for child in &node.children {
            if let Some(r) = find_hr(child) {
                return Some(r);
            }
        }
        None
    }
    let hr = find_hr(&doc.root).expect("<hr> not found");
    assert!(
        hr.layout.line_cache.is_empty(),
        "<hr> must NOT have a placeholder line_cache"
    );
}

// ─── Enter key: caret moves to new line ──────────────────────────────────────
//
// Scenario: text is present in an editable element; the user clicks in the
// middle, presses Enter, then types a character.  The character must appear on
// the second line (below the original text), not on the first.

/// Run the click→Enter→type scenario for the given HTML.
///
/// `find_edit_box` locates the editable box within the document.
/// Returns `(original_line_y, inserted_line_y)` (absolute document coords).
fn enter_creates_new_line_scenario(
    html: &str,
    find_edit_box: fn(&WebCore) -> Option<*const WebCore>,
) -> (f32, f32) {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(html, 900.0);

    // Locate the editable box and find the click point (center of line 0).
    let (click_x, click_y, orig_line_y) = {
        let node = unsafe { &*find_edit_box(&doc.root).expect("editable box not found") };
        assert!(
            !node.layout.line_cache.is_empty(),
            "editable box has no lines after layout"
        );
        let line = &node.layout.line_cache[0];
        // Click in the middle of the text horizontally, vertically centered on line.
        let cx = line.x + line.width / 2.0;
        let cy = line.y + line.height / 2.0;
        (cx, cy, line.y)
    };

    // Simulate mouse click to place the caret.
    doc.editor
        .handle_mouse_event(&doc.root, HtmlEventType::MouseDown, (click_x, click_y), 0);
    assert!(
        doc.editor.caret_box.is_some(),
        "click did not place a caret"
    );

    // Press Enter.
    doc.editor
        .handle_key_event(&mut doc.root, HtmlEventType::KeyDown, 13, None, false);

    // Re-cascade + layout so the new DOM structure gets styles and coordinates.
    doc.style_dirty = true;
    renderer.layout_engine().layout(&mut doc, 900.0);

    // The caret box must still be set and have lines.
    let caret_id = doc.editor.caret_box.expect("caret_box lost after Enter");
    let caret_node = doc
        .get_box_by_id(caret_id)
        .expect("caret box not found in tree");
    assert!(
        !caret_node.layout.line_cache.is_empty(),
        "caret box '{}' has no lines after Enter + relayout",
        caret_node.tag
    );

    // Type a character so we can see where it lands.
    doc.editor.insert_char(&mut doc.root, 'X');
    renderer.layout_engine().layout(&mut doc, 900.0);

    // Re-locate the caret box (pointer unchanged, layout has been refreshed).
    let caret_local = doc.editor.caret_local;
    let caret_id2 = doc.editor.caret_box.expect("caret_box lost after insert");
    let caret_node = doc
        .get_box_by_id(caret_id2)
        .expect("caret box not found in tree");
    assert!(
        !caret_node.layout.line_cache.is_empty(),
        "caret box has no lines after inserting 'X'"
    );

    // Find the line that contains the caret (last line whose text_start ≤ caret_local).
    // For <p>-split: caret is in the new paragraph at line_cache[0].
    // For <br> in <td>: caret is after the <br>, so on the second line.
    let inserted_line_y = caret_node
        .layout
        .line_cache
        .iter()
        .filter(|l| l.text_start <= caret_local)
        .last()
        .map(|l| l.y)
        .unwrap_or(caret_node.layout.line_cache[0].y);
    (orig_line_y, inserted_line_y)
}

#[test]
fn enter_at_midtext_moves_caret_to_new_line_in_root() {
    // <p> directly inside root → Enter splits into two <p> blocks.
    let html = r#"<p contenteditable="true">Hello world</p>"#;
    let (orig_y, new_y) = enter_creates_new_line_scenario(html, |root| {
        find_editable_box(root).map(|b| b as *const WebCore)
    });
    assert!(
        new_y > orig_y,
        "after Enter in root <p>: inserted text line y ({}) must be below original line y ({})",
        new_y,
        orig_y
    );
}

#[test]
fn enter_at_midtext_moves_caret_to_new_line_inside_div() {
    // <p> inside a <div> → same splitting behaviour.
    let html = r#"<div><p contenteditable="true">Hello world</p></div>"#;
    let (orig_y, new_y) = enter_creates_new_line_scenario(html, |root| {
        find_editable_box(root).map(|b| b as *const WebCore)
    });
    assert!(
        new_y > orig_y,
        "after Enter in <div><p>: inserted text line y ({}) must be below original line y ({})",
        new_y,
        orig_y
    );
}

#[test]
fn enter_at_midtext_moves_caret_to_new_line_in_table_cell() {
    // <td contenteditable> → Enter inserts <br> (non-prose tag), creating a second
    // line within the same cell.
    let html = r#"<table><tr><td contenteditable="true">Hello world</td></tr></table>"#;
    let (orig_y, new_y) = enter_creates_new_line_scenario(html, |root| {
        fn find_td(node: &WebCore) -> Option<*const WebCore> {
            if node.tag == "td" {
                return Some(node as *const WebCore);
            }
            for c in &node.children {
                if let Some(r) = find_td(c) {
                    return Some(r);
                }
            }
            None
        }
        find_td(root)
    });
    assert!(
        new_y > orig_y,
        "after Enter in <td>: inserted text line y ({}) must be below original line y ({})",
        new_y,
        orig_y
    );
}

// ─── insert_br caret placement (the bug that caused "same-line insertion") ────
//
// After pressing Enter inside a non-prose container (e.g. <div>, <td>), a <br>
// is inserted and the caret stays in the same box.  The caret must be at the
// START of the new visual line, NOT at the end of the previous one.
// Specifically:
//  (a) the typed character lands in the text node AFTER the <br>, not before;
//  (b) the renderer's line selection must pick the second line, not the first.

#[test]
fn enter_in_div_typed_char_goes_to_new_line() {
    // <div contenteditable> gets a <br> on Enter (not a new block).
    // After Enter at midpoint of "Hello world", typing 'X' must NOT produce
    // "HelloX world" on line 1; it must produce "X world" (or similar) on line 2.
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(r#"<div contenteditable="true">Hello world</div>"#, 900.0);

    // Locate the editable div and click in the middle of its text.
    let (click_x, click_y, _) = {
        let node = find_editable_box(&doc.root).expect("editable div");
        let line = &node.layout.line_cache[0];
        (
            line.x + line.width / 2.0,
            line.y + line.height / 2.0,
            line.y,
        )
    };

    // Click → Enter → relayout.
    doc.editor
        .handle_mouse_event(&doc.root, HtmlEventType::MouseDown, (click_x, click_y), 0);
    let split_offset = doc.editor.caret_local;
    doc.editor
        .handle_key_event(&mut doc.root, HtmlEventType::KeyDown, 13, None, false);
    renderer.layout_engine().layout(&mut doc, 900.0);

    // The flag must be set (caret is at the start of a new line after <br>).
    assert!(
        doc.editor.caret_at_line_start,
        "caret_at_line_start must be true after insert_br"
    );

    // Type 'X' — it must go into the segment AFTER the <br>.
    doc.editor.insert_char(&mut doc.root, 'X');

    // The flag is consumed by insert_char.
    assert!(
        !doc.editor.caret_at_line_start,
        "caret_at_line_start must be cleared after insert_char"
    );

    // Re-layout and inspect the flat text of the editable div.
    renderer.layout_engine().layout(&mut doc, 900.0);
    let node = find_editable_box(&doc.root).expect("editable div");
    let flat = collect_flat_text(node);

    // "Hello world" was split at split_offset.  'X' must appear AFTER the split
    // (i.e. in the second segment), not inside the first segment.
    let first_half = &flat[..split_offset];
    assert!(
        !first_half.contains('X'),
        "typed 'X' must NOT appear in the first segment (before the <br>), flat={:?}",
        flat
    );
    assert!(
        flat[split_offset..].contains('X'),
        "typed 'X' must appear in the second segment (after the <br>), flat={:?}",
        flat
    );
}

#[test]
fn enter_in_cell_caret_renders_on_new_line() {
    // After Enter in a <td>, the caret must visually appear on the second line.
    // We verify by checking that the line selected by the renderer for the caret
    // (the last line whose text_start <= caret_local, with line-start preference)
    // is the second line, not the first.
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(
        r#"<table><tr><td contenteditable="true">Hello world</td></tr></table>"#,
        900.0,
    );

    // Find the <td> and click in the middle.
    fn find_td(node: &WebCore) -> Option<*const WebCore> {
        if node.tag == "td" {
            return Some(node as *const WebCore);
        }
        for c in &node.children {
            if let Some(r) = find_td(c) {
                return Some(r);
            }
        }
        None
    }
    let td_ptr = find_td(&doc.root).expect("<td>");
    let (click_x, click_y, line0_y) = {
        let td = unsafe { &*td_ptr };
        let line = &td.layout.line_cache[0];
        (
            line.x + line.width / 2.0,
            line.y + line.height / 2.0,
            line.y,
        )
    };

    doc.editor
        .handle_mouse_event(&doc.root, HtmlEventType::MouseDown, (click_x, click_y), 0);
    doc.editor
        .handle_key_event(&mut doc.root, HtmlEventType::KeyDown, 13, None, false);
    doc.style_dirty = true;
    renderer.layout_engine().layout(&mut doc, 900.0);

    // After relayout the <td> must have two lines.
    // Re-find the td by walking the tree (old pointer may be invalidated).
    fn find_td2(node: &WebCore) -> Option<&WebCore> {
        if node.tag == "td" {
            return Some(node);
        }
        for c in &node.children {
            if let Some(r) = find_td2(c) {
                return Some(r);
            }
        }
        None
    }
    let td = find_td2(&doc.root).expect("<td> must still exist");
    assert!(
        td.layout.line_cache.len() >= 2,
        "<td> must have ≥ 2 lines after Enter (has {})",
        td.layout.line_cache.len()
    );

    let caret_local = doc.editor.caret_local;
    // The renderer prefers the line where caret_local == line.text_start.
    // That must be line 1 (the second line), not line 0.
    let preferred_line = td
        .layout
        .line_cache
        .iter()
        .filter(|l| l.text_start <= caret_local && caret_local <= l.text_start + l.text_length)
        .max_by_key(|l| {
            if l.text_start == caret_local {
                1usize
            } else {
                0
            }
        })
        .expect("no matching line for caret_local");

    assert!(
        preferred_line.y > line0_y,
        "caret must be rendered on a line below the original (line0_y={}, preferred.y={})",
        line0_y,
        preferred_line.y
    );
}

/// An empty list item with an outside marker keeps the marker's line box;
/// one without a marker stays empty. Heights are Chrome 155's.
#[test]
fn empty_list_items_keep_their_outside_marker_line() {
    let mut renderer = Renderer::new();
    let doc = renderer.load_html("<style>body{margin:0;font:16px/20px sans-serif}ol,ul,p{margin:0;padding-left:40px}</style>\
        <ol><li id=e1></li><li id=e2>x</li></ol><ul><li id=e3> </li></ul>\
        <ul style='list-style-position:inside'><li id=i1></li></ul>\
        <ul style='list-style-type:none'><li id=e4></li></ul>\
        <ul><li id=e6></li></ul><style>#e6::marker{content:none}</style><p id=after>a</p>", 1280.0);
    for (id, y, h) in [("e1", 0.0, 20.0), ("e2", 20.0, 20.0), ("e3", 40.0, 20.0), ("i1", 60.0, 20.0),
        ("e4", 80.0, 0.0), ("e6", 80.0, 0.0), ("after", 80.0, 20.0)] {
        let rect = doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().layout.border_rect;
        assert_eq!((rect.y, rect.h), (y, h), "{id}");
    }
}

/// UAX #9 L2: an odd-level run without RTL characters is painted reversed,
/// with brackets mirrored (L4), because the shaper would lay it out LTR.
/// Chrome 155 draws `<bdo dir=rtl>` Latin text and an RTL inside marker
/// (".1") this way.
#[test]
fn odd_level_runs_without_rtl_characters_paint_in_visual_order() {
    let mut renderer = Renderer::new();
    let doc = renderer.load_html("<p>ab <bdo dir=rtl>c(d</bdo> e</p>\
        <ol dir=rtl style='list-style-position:inside'><li>\u{5d0}\u{5d1}</li></ol>", 600.0);
    let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 600.0, 400.0);
    let texts: Vec<&str> = list.commands.iter().filter_map(|command| match command {
        crate::renderer::display_list::PaintCmd::Text { text, .. } => Some(text.as_str()),
        _ => None,
    }).collect();
    assert!(texts.contains(&"d)c"), "{texts:?}");
    assert!(texts.iter().any(|text| text.trim_start() == ".1" || *text == " ."), "{texts:?}");
}


/// Platform multi-click convention (not CSS): a second press at the same
/// point selects a word, a third its paragraph; a drag after a double click
/// grows by words. Chrome agrees; `user-select: contain` bounds the unit.
#[test]
fn double_and_triple_click_select_a_word_and_a_paragraph() {
    let mut doc = load_with_fonts(
        r#"<style>body { margin: 0; font: 16px/20px sans-serif; }
             #c { user-select: contain; }</style>
           <div id="p">alpha beta gamma<br>second line</div>
           <div>outside <span id="c">inner text</span> after</div>"#,
    );
    let p = doc.get_element_by_id("p").unwrap();
    let flat = collect_flat_text(doc.get_node(p).unwrap());
    let node = doc.get_node(p).unwrap();
    let line = node.layout.line_cache[0].clone();
    let runs = node.layout.inline_runs.clone();
    let beta = flat.find("beta").unwrap();
    let x_of = |offset: usize| get_caret_x(&flat, &runs, &line, offset) + line.text_x_offset;
    let y = line.y + line.height / 2.0;
    let point = (x_of(beta + 1) + 0.5, y);
    let press = |doc: &mut Document, point: (f32, f32)| {
        doc.editor.handle_mouse_event(&doc.root, HtmlEventType::MouseDown, point, 0);
        doc.editor.handle_mouse_event(&doc.root, HtmlEventType::MouseUp, point, 0);
    };
    press(&mut doc, point);
    assert_eq!(doc.editor.sel_args(), (None, None), "a single click places a caret");
    press(&mut doc, point);
    assert_eq!(doc.editor.sel_args(), (Some(beta), Some(beta + 4)), "double click selects the word");
    press(&mut doc, point);
    assert_eq!(doc.editor.sel_args(), (Some(0), Some("alpha beta gamma".len())),
        "triple click selects the paragraph up to the line break");

    // The paragraph after the `<br>`.
    let node = doc.get_node(p).unwrap();
    let second = node.layout.line_cache[1].clone();
    let second_x = get_caret_x(&flat, &runs, &second, second.text_start + 2) + second.text_x_offset;
    let second_point = (second_x, second.y + second.height / 2.0);
    doc.editor.click_streak_reset();
    for _ in 0..3 {
        press(&mut doc, second_point);
    }
    assert_eq!(doc.editor.sel_args(), (Some("alpha beta gamma".len()), Some(flat.len())));

    // Double click then drag right grows by whole words.
    doc.editor.click_streak_reset();
    press(&mut doc, point);
    doc.editor.handle_mouse_event(&doc.root, HtmlEventType::MouseDown, point, 0);
    let gamma = flat.find("gamma").unwrap();
    doc.editor.handle_mouse_event(&doc.root, HtmlEventType::MouseMove, (x_of(gamma + 2), y), 0);
    assert_eq!(doc.editor.sel_args(), (Some(beta), Some(gamma + 5)));
    doc.editor.handle_mouse_event(&doc.root, HtmlEventType::MouseMove, (x_of(1), y), 0);
    assert_eq!(doc.editor.sel_args(), (Some(0), Some(beta + 4)), "leftward keeps the first word");
    doc.editor.handle_mouse_event(&doc.root, HtmlEventType::MouseUp, (x_of(1), y), 0);

    // A press that became a drag does not count towards a double click.
    doc.editor.click_streak_reset();
    doc.editor.handle_mouse_event(&doc.root, HtmlEventType::MouseDown, point, 0);
    doc.editor.handle_mouse_event(&doc.root, HtmlEventType::MouseMove, (x_of(gamma + 2), y), 0);
    doc.editor.handle_mouse_event(&doc.root, HtmlEventType::MouseUp, (x_of(gamma + 2), y), 0);
    press(&mut doc, point);
    assert_eq!(doc.editor.sel_args(), (None, None));

    // Triple click inside `contain` stays inside it.
    let c = doc.get_element_by_id("c").unwrap();
    let rect = doc.get_box_by_id(c).unwrap().layout.border_rect;
    let inner = (rect.x + 3.0, rect.y + rect.h * 0.5);
    doc.editor.click_streak_reset();
    for _ in 0..3 {
        press(&mut doc, inner);
    }
    let owner = doc.editor.caret_box.unwrap();
    let text = collect_flat_text(doc.get_node(owner).unwrap());
    let (start, end) = doc.editor.sel_args();
    assert_eq!(&text[start.unwrap()..end.unwrap()], "inner text");
}
