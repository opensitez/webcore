use crate::layout::LayoutEngine;
use crate::layout::hit_test::hit_test_box_at;
use crate::types::*;
use crate::{Document, parse_html};

#[test]
fn text_align_last_inherits_and_controls_short_and_forced_lines() {
    for direction in ["rtl", "ltr"] {
        for alignment in ["auto", "start", "end", "left", "right", "center", "justify"] {
            assert!(crate::css::supports_condition_matches(&format!("(text-align-last:{alignment})")));
            let mut renderer = crate::Renderer::new();
            let doc = renderer.load_html(&format!(
                "<style>body{{margin:0}}#host{{direction:{direction};text-align:justify;text-align-last:{alignment}}}#line{{width:240px;font:20px/30px sans-serif}}</style><div id=host><div id=line>مرحبا بالعالم<br>نهاية قصيرة</div></div>"
            ), 600.0);
            let node = doc.get_node(doc.get_element_by_id("line").unwrap()).unwrap();
            assert_eq!(doc.computed_style_property_current(node.node_id, "text-align-last"), alignment);
            assert_eq!(node.layout.line_cache.len(), 2);
            for line in &node.layout.line_cache {
                if alignment == "justify" {
                    assert!(line.extra_space_per_word > 0.0);
                    assert!((line.width - 240.0).abs() < 0.5);
                } else {
                    assert_eq!(line.extra_space_per_word, 0.0);
                    let right = match alignment {
                        "auto" | "start" => direction == "rtl",
                        "end" => direction == "ltr",
                        "right" => true,
                        _ => false,
                    };
                    let offset = if alignment == "center" { (240.0 - line.width) / 2.0 }
                        else if right { 240.0 - line.width } else { 0.0 };
                    assert!((line.x - node.layout.content_rect.x - offset).abs() < 0.5,
                        "{direction}/{alignment}: {:?}", line);
                }
            }
        }
    }
    assert!(!crate::css::supports_condition_matches("(text-align-last:garbage)"));
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<style>#host{direction:rtl;text-align-last:start}#child{direction:ltr;text-align-last:match-parent}</style><div id=host><div id=child>ABC</div></div>", 600.0);
    let child = doc.get_element_by_id("child").unwrap();
    assert_eq!(doc.computed_style_property_current(child, "text-align-last"), "right");
    let host = doc.get_element_by_id("host").unwrap();
    doc.set_attribute(host, "style", "direction:ltr");
    renderer.layout_engine().layout(&mut doc, 600.0);
    assert_eq!(doc.computed_style_property_current(child, "text-align-last"), "left");
    doc.set_attribute(child, "style", "--alignment:CENTER;text-align-last:var(--alignment)");
    renderer.layout_engine().layout(&mut doc, 600.0);
    assert_eq!(doc.computed_style_property_current(child, "text-align-last"), "center");
}

#[test]
fn justified_bidi_text_paints_expanded_gaps_and_aligns_the_final_line() {
    use crate::renderer::display_list::PaintCmd;
    use crate::renderer::display_list_builder::build_display_list_full_with_font_system;
    for direction in ["rtl", "ltr"] {
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html(&format!(
            "<style>body{{margin:0}}#line{{direction:{direction};text-align:justify;width:220px;font:20px/30px sans-serif;word-spacing:3px}}</style><p id=line>مرحبا بالعالم <a>روسيا الموحدة</a> يحصد أغلب المقاعد ABC 2026 نهاية قصيرة</p>"
        ), 600.0);
        let node = doc.get_node(doc.get_element_by_id("line").unwrap()).unwrap();
        let lines = &node.layout.line_cache;
        assert!(lines.len() > 1);
        let first = &lines[0];
        assert!(first.extra_space_per_word > 0.0);
        let width: f32 = first.visual_segments.iter().map(|segment| segment.width).sum();
        assert!((width - 220.0).abs() < 1.0, "{direction}: {width}");
        let last = lines.last().unwrap();
        assert_eq!(last.extra_space_per_word, 0.0);
        let expected_x = node.layout.content_rect.x + if direction == "rtl" { 220.0 - last.width } else { 0.0 };
        assert!((last.x - expected_x).abs() < 0.5, "{direction}: final-line start");
        let list = build_display_list_full_with_font_system(&doc.root, 600.0, 400.0,
            0.0, 0.0, 0, 0, &Default::default(), "", Some(&mut renderer.font_system as *mut _));
        assert!(list.commands.iter().any(|command| matches!(command,
            PaintCmd::Text { y, word_spacing, .. } if (*y - first.y).abs() < 1.0
                && (*word_spacing - (3.0 + first.extra_space_per_word)).abs() < 0.01)));
    }
}

#[test]
fn bidi_styled_run_spacing_matches_the_line_advance() {
    for direction in ["rtl", "ltr"] {
        for content in [
            "<a>روسيا الموحدة</a> يحصد أغلب المقاعد",
            "مرحبا <a>العالم </a><b> الآن</b>",
            "<a>مرحبا</a><span> </span><b>العالم</b>",
            "<a>مرحبا</a> ABC 2026 <b>العالم</b> 12.5% نهاية",
            "<a>روسيا الموحدة</a>&nbsp;يحصد أغلب المقاعد",
            "<a>مرحبا</a>&#x2003;<b>العالم</b>",
            "<a>مرحبا</a> (ABC 2026) <b>العالم</b>، 12.5% نهاية!",
        ] {
            let mut renderer = crate::Renderer::new();
            let doc = renderer.load_html(&format!(
                "<style>body{{margin:0}}#line{{direction:{direction};width:800px;font:20px/30px sans-serif}}</style><p id=line>{content}</p>"
            ), 900.0);
            let node = doc.get_node(doc.get_element_by_id("line").unwrap()).unwrap();
            let line = &node.layout.line_cache[0];
            assert!(!line.visual_segments.is_empty());
            let visual_width: f32 = line.visual_segments.iter().map(|segment| segment.width).sum();
            assert!((visual_width - line.width).abs() < 1.0,
                "{direction}/{content}: shaped {visual_width}, layout {}, segments {:?}", line.width, line.visual_segments);
        }
    }
}

#[test]
fn unlinked_line_space_does_not_snap_to_the_nearest_anchor() {
    for direction in ["ltr", "rtl"] {
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html(&format!(
            "<style>body{{margin:0}}p{{width:400px;direction:{direction};font:20px/30px sans-serif;margin:0}}</style><p id=line><a id=link href='/next'>Link</a></p>"
        ), 600.0);
        let anchor = doc.get_node(doc.get_element_by_id("link").unwrap()).unwrap();
        let point = (if direction == "ltr" { 300.0 } else { 100.0 }, anchor.layout.border_rect.y + anchor.layout.border_rect.h / 2.0);
        assert_eq!(doc.pointer_hit(point, 0), doc.get_element_by_id("line"));
        assert_eq!(doc.pointer_link(point, 0), None, "{direction}: blank line space");
    }
}

#[test]
fn bidi_link_hover_and_activation_follow_painted_runs() {
    use crate::renderer::display_list::PaintCmd;
    use crate::renderer::display_list_builder::build_display_list_full_with_font_system;
    for direction in ["rtl", "ltr"] {
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html(&format!(r"<style>
            body{{margin:0}}#line{{width:300px;direction:{direction};font:20px/30px sans-serif;margin:80px 0 0}}
            a{{text-decoration:none}}a:hover{{text-decoration:underline}}
            </style><p id=line><a id=first href='/first'>مرحبا</a> وسط <a id=second href='/second'>العالم</a></p><div style='height:1000px'></div>"), 600.0);
        let list = build_display_list_full_with_font_system(&doc.root, 600.0, 400.0,
            0.0, 0.0, 0, 0, &Default::default(), "", Some(&mut renderer.font_system as *mut _));
        for (text, id, other, href) in [("مرحبا", "first", "second", "/first"), ("العالم", "second", "first", "/second")] {
            let point = list.commands.iter().find_map(|command| match command {
                PaintCmd::Text {text: painted, x, y, line_height, ..} if painted.trim() == text => Some((*x + 5.0, *y + *line_height * 0.5)),
                _ => None,
            }).expect("painted link text");
            let target = doc.get_element_by_id(id).unwrap();
            assert_eq!(doc.pointer_hit(point, 0), Some(target), "{direction}/{id}: {point:?}");
            assert_eq!(doc.pointer_link(point, 0).as_deref(), Some(href));
            doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
            renderer.layout_engine().layout(&mut doc, 600.0);
            assert!(doc.get_node(target).unwrap().style.box_.text_decoration.underline);
            assert!(!doc.get_node(doc.get_element_by_id(other).unwrap()).unwrap().style.box_.text_decoration.underline);
            doc.scroll_y = 40.0;
            assert_eq!(doc.element_from_point(point.0, point.1 - 40.0), Some(target));
            doc.scroll_y = 0.0;
        }
    }
}

#[test]
fn wrapped_mixed_direction_links_keep_only_the_painted_link_hovered() {
    use crate::renderer::display_list::PaintCmd;
    use crate::renderer::display_list_builder::build_display_list_full_with_font_system;
    for direction in ["rtl", "ltr"] {
        for width in [140, 320] {
            let mut renderer = crate::Renderer::new();
            let mut doc = renderer.load_html(&format!(r"<style>
                body{{margin:0}}#line{{width:{width}px;direction:{direction};font:20px/30px sans-serif;margin-top:80px}}
                a{{text-decoration:none}}a:hover{{text-decoration:underline}}#first{{color:red}}#second{{color:green}}
                </style><p id=line><a id=first href='/first'>مرحبا <b>ABC 2026</b> هنا</a> middle وسط <a id=second href='/second'>العالم <span>XYZ 12</span> الآن</a></p><div style='height:1000px'></div>"), 600.0);
            let list = build_display_list_full_with_font_system(&doc.root, 600.0, 400.0,
                0.0, 0.0, 0, 0, &Default::default(), "", Some(&mut renderer.font_system as *mut _));
            let mut checked = 0;
            for command in &list.commands {
                let PaintCmd::Text {text, x, y, line_height, color, ..} = command else {continue};
                if text.trim().is_empty() {continue;}
                let (id, other, href) = if *color == Color::rgb(255, 0, 0) {
                    ("first", "second", "/first")
                } else if *color == Color::rgb(0, 128, 0) {
                    ("second", "first", "/second")
                } else {
                    let point = (*x + 5.0, *y + *line_height * 0.5);
                    assert_eq!(doc.pointer_link(point, 0), None,
                        "unlinked {direction}/{width}: {text:?} at {point:?}");
                    doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
                    renderer.layout_engine().layout(&mut doc, 600.0);
                    for id in ["first", "second"] {
                        assert!(!doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().style.box_.text_decoration.underline);
                    }
                    continue;
                };
                let point = (*x + 5.0, *y + *line_height * 0.5);
                let anchor = doc.get_element_by_id(id).unwrap();
                let target = doc.pointer_hit(point, 0).expect("painted text hit");
                assert!(crate::css::build_hover_chain(&doc.root, target).contains(&anchor),
                    "{direction}/{width}/{id}: {text:?} at {point:?}, target {target}");
                assert_eq!(doc.pointer_link(point, 0).as_deref(), Some(href));
                doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
                renderer.layout_engine().layout(&mut doc, 600.0);
                assert!(doc.get_node(anchor).unwrap().style.box_.text_decoration.underline);
                assert!(!doc.get_node(doc.get_element_by_id(other).unwrap()).unwrap().style.box_.text_decoration.underline);
                doc.scroll_y = 40.0;
                assert_eq!(doc.element_from_point(point.0, point.1 - 40.0), Some(target));
                doc.scroll_y = 0.0;
                checked += 1;
            }
            assert!(checked >= 4, "expected separate painted linked runs");
            doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, (0.0, 0.0), 0);
            renderer.layout_engine().layout(&mut doc, 600.0);
            for id in ["first", "second"] {
                assert!(!doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().style.box_.text_decoration.underline);
            }
        }
    }
}

#[test]
fn legacy_clip_bounds_pointer_text_and_link_hits_including_deferred_children() {
    for position in ["absolute", "fixed"] {
        for (clip, inside_overlay) in [("rect(1px,1px,1px,1px)", false), ("rect(20px,80px,80px,20px)", true), ("auto", true)] {
            let mut doc = parse_html(&format!("<style>body{{margin:0}}#under{{display:block;width:150px;height:150px}}#overlay{{position:{position};left:10px;top:10px;width:100px;height:100px;z-index:20;clip:{clip}}}#over{{position:relative;z-index:99;display:block;width:100px;height:100px}}</style><a id=under href='/under'>Under</a><div id=overlay><a id=over href='/over'>Over</a></div>"));
            LayoutEngine::new().layout(&mut doc, 400.0);
            for (point, over) in [((15.0,15.0), clip == "auto"), ((45.0,45.0), inside_overlay)] {
                let expected = doc.get_element_by_id(if over { "over" } else { "under" }).unwrap();
                assert_eq!(doc.element_from_point(point.0, point.1), Some(expected), "{position} {clip} {point:?}");
                assert_eq!(hit_test_box_at(&doc.root, point, 0), expected, "box hit {position} {clip}");
                assert_eq!(crate::layout::hit_test::point_to_hit(&doc.root, point, 0).unwrap().node_id, expected, "text hit {position} {clip}");
                assert_eq!(crate::layout::hit_test::hit_test_link(&doc.root, point, 0).as_deref(), Some(if over { "/over" } else { "/under" }), "link hit {position} {clip}");
            }
        }
    }
}

#[test]
fn anonymous_inline_pointer_target_respects_pointer_events_and_inert() {
    for (attributes, inner_style, expected_id) in [
        ("", "", "inner"),
        ("", "pointer-events:none", "outer"),
        ("inert", "", "host"),
    ] {
        let html = format!("<div id=host>Prefix <span id=outer {attributes}>Before <span id=inner style='{inner_style}'>Target</span></span><div>Block</div></div>");
        let mut doc = parse_html(&html);
        LayoutEngine::new().layout(&mut doc, 400.0);
        let inner = doc.get_element_by_id("inner").unwrap();
        let rect = doc.get_node(inner).unwrap().layout.border_rect;
        let point = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
        assert_eq!(doc.element_from_point(point.0, point.1), doc.get_element_by_id(expected_id));
    }
}

#[test]
fn wrapped_inline_pointer_hits_use_each_fragment_not_the_union_box() {
    for direction in ["ltr", "rtl"] {
        let html = format!("<style>body{{margin:0}}#host{{width:120px;font:16px Arial;direction:{direction}}}</style><div id=host><span id=inline>One two three four five six seven eight</span></div>");
        let mut doc = parse_html(&html);
        LayoutEngine::new().layout(&mut doc, 400.0);
        let id = doc.get_element_by_id("inline").unwrap();
        let inline = doc.get_node(id).unwrap();
        assert!(inline.layout.box_fragments.len() > 1);
        for rect in &inline.layout.box_fragments {
            assert_eq!(doc.element_from_point(rect.x + rect.w / 2.0, rect.y + rect.h / 2.0), Some(id), "{direction} fragment={rect:?}");
        }
        let last = inline.layout.box_fragments.last().unwrap();
        let host = doc.get_node(doc.get_element_by_id("host").unwrap()).unwrap();
        let blank_x = if direction == "rtl" {
            (host.layout.content_rect.x + last.x) / 2.0
        } else {
            (last.x + last.w + host.layout.content_rect.x + host.layout.content_rect.w) / 2.0
        };
        assert_ne!(doc.element_from_point(blank_x, last.y + last.h / 2.0), Some(id), "unpainted last-line gap must not hit the inline union");
    }
}

#[test]
fn anonymous_inline_pointer_targets_survive_geometry_changes_without_changing_text_hits() {
    let mut doc = parse_html(include_str!("../../examples/html/hover_fragment_cache.html"));
    let mut engine = LayoutEngine::new();
    engine.viewport_h = 420.0;
    engine.layout(&mut doc, 600.0);
    let inline = doc.get_element_by_id("inline").unwrap();
    let sibling = doc.get_element_by_id("sibling").unwrap();
    let size = doc.get_element_by_id("size").unwrap();
    for _ in 0..3 {
        let rect = doc.get_node(inline).unwrap().layout.border_rect;
        let point = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
        let text_hit = crate::layout::hit_test::point_to_hit(&doc.root, point, 0).unwrap();
        assert_ne!(text_hit.node_id, inline, "selection retains its anonymous text owner");
        for fraction in [0.01, 0.5, 0.99] {
            assert_eq!(doc.element_from_point(rect.x + rect.w * fraction, point.1), Some(inline), "inline hit fraction={fraction}");
        }
        doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
        engine.layout(&mut doc, 600.0);
        assert_eq!(doc.hovered_box, inline);
        assert_eq!(doc.get_node(inline).unwrap().style.background.background_color, Color::rgb(255, 238, 136));
        assert_eq!(doc.get_node(sibling).unwrap().style.background.background_color, Color::rgb(170, 204, 255));
        let rect = doc.get_node(size).unwrap().layout.border_rect;
        doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, (rect.x + 5.0, rect.y + 5.0), 0);
        engine.layout(&mut doc, 600.0);
        assert_eq!(doc.get_node(size).unwrap().layout.border_rect.w, 320.0);
        doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, (550.0, 350.0), 0);
        engine.layout(&mut doc, 600.0);
        assert_eq!(doc.get_node(size).unwrap().layout.border_rect.w, 240.0);
    }
}

fn layout_html(html: &str, width: f32) -> Document {
    let mut doc = parse_html(html);
    let mut eng = LayoutEngine::new();
    eng.viewport_h = 900.0;
    eng.layout(&mut doc, width);
    doc
}

fn find_by_id<'a>(node: &'a WebCore, id: &str) -> Option<&'a WebCore> {
    if node.attributes.get("id").map(|s| s.as_str()) == Some(id) {
        return Some(node);
    }
    for child in &node.children {
        if let Some(n) = find_by_id(child, id) {
            return Some(n);
        }
    }
    None
}

/// Simulate hovering over element with given id: set hovered_box, mark changed, re-layout.
fn find_by_class<'a>(node: &'a WebCore, class: &str) -> Option<&'a WebCore> {
    if node
        .attributes
        .get("class")
        .map_or(false, |c| c.split_whitespace().any(|w| w == class))
    {
        return Some(node);
    }
    for ch in &node.children {
        if let Some(f) = find_by_class(ch, class) {
            return Some(f);
        }
    }
    None
}

fn find_descendant_tag<'a>(node: &'a WebCore, tag: &str) -> Option<&'a WebCore> {
    for child in &node.children {
        if child.tag == tag {
            return Some(child);
        }
        if let Some(found) = find_descendant_tag(child, tag) {
            return Some(found);
        }
    }
    None
}

fn find_text_descendant(node: &WebCore) -> Option<&WebCore> {
    for child in &node.children {
        if child.is_text_node() {
            return Some(child);
        }
        if let Some(found) = find_text_descendant(child) {
            return Some(found);
        }
    }
    None
}

fn recascade_with_hover(doc: &mut Document, hovered_id: &str) {
    let hovered_id_val = find_by_id(&doc.root, hovered_id)
        .map(|n| n.node_id)
        .unwrap_or(0);
    doc.hovered_box = hovered_id_val;
    doc.hover_changed = true;
    let mut eng = LayoutEngine::new();
    eng.viewport_h = 900.0;
    // Force cascade by setting last_cascade_vw to NaN (new engine)
    eng.layout(doc, 800.0);
}

#[test]
fn unrelated_hover_rules_do_not_invalidate_pointer_targets() {
    let doc = layout_html(
        "<style>.menu:hover .panel { display:block }.button:is(:hover, :focus) { color:red }</style><div id='plain'>Plain</div><div class='menu' id='menu'><div class='panel'>Panel</div></div><button class='button' id='button'>Button</button>",
        800.0,
    );
    let plain = doc.get_element_by_id("plain").unwrap();
    let menu = doc.get_element_by_id("menu").unwrap();
    let button = doc.get_element_by_id("button").unwrap();
    // Test the selector fallback, not the cached sensitivity hint.
    let empty = Default::default();
    assert!(!crate::css::hover_change_requires_style(&doc.root, &doc.stylesheet, 0, plain, &empty));
    assert!(crate::css::hover_change_requires_style(&doc.root, &doc.stylesheet, plain, menu, &empty));
    assert!(crate::css::hover_change_requires_style(&doc.root, &doc.stylesheet, plain, button, &empty));
    assert!(crate::css::hover_change_requires_style(&doc.root, &doc.stylesheet, button, plain, &empty));
}

#[test]
fn relational_hover_rules_keep_conservative_invalidation() {
    for selector in [".menu:has(:hover)", ".menu:hover + .panel", ".menu:not(:hover) ~ .panel", ":is(.menu:hover .panel)"] {
        let doc = layout_html(&format!("<style>{selector} {{ color:red }}</style><div id='plain'>Plain</div>"), 800.0);
        assert!(crate::css::hover_change_requires_style(&doc.root, &doc.stylesheet, 0,
            doc.get_element_by_id("plain").unwrap(), &Default::default()));
    }
}

#[test]
fn hover_dirty_walk_keeps_type_index_after_skipping_siblings() {
    let mut doc = layout_html(
        r#"
        <style>li:nth-of-type(3):hover .panel { display: block; }</style>
        <ul>
          <li id="first"><span class="panel">one</span></li>
          <li id="second"><span class="panel">two</span></li>
          <li id="third"><span class="panel">three</span></li>
          <li id="fourth"><span class="panel">four</span></li>
        </ul>
        "#,
        800.0,
    );
    let hovered = find_by_id(&doc.root, "third").unwrap().node_id;
    let new_chain = crate::css::build_hover_chain(&doc.root, hovered);
    crate::css::mark_hover_dirty(
        &mut doc.root,
        &doc.stylesheet,
        &Default::default(),
        &new_chain,
        doc.stylesheet.has_hover_descendant_rules,
        &doc.hover_sensitive_nodes,
    );
    assert!(find_by_id(&doc.root, "third").unwrap().cascade_dirty);
    assert!(
        find_descendant_tag(find_by_id(&doc.root, "third").unwrap(), "span")
            .unwrap()
            .cascade_dirty
    );
    assert!(!find_by_id(&doc.root, "first").unwrap().cascade_dirty);
    assert!(!find_by_id(&doc.root, "fourth").unwrap().cascade_dirty);
}

#[test]
fn directory_links_keep_lines_after_hover_recascade() {
    let mut html = String::from("<h1>Directory</h1><ul>");
    for i in 0..172 {
        html.push_str(&format!(
            "<li id='item{i}'><a href='file{i}.html'>File {i}</a></li>\n"
        ));
    }
    html.push_str("</ul>");
    let mut doc = layout_html(&html, 1280.0);
    let mut engine = LayoutEngine::new();
    engine.viewport_h = 820.0;
    for hovered in [3, 15, 20, 3] {
        let r = find_by_id(&doc.root, &format!("item{hovered}"))
            .unwrap()
            .layout
            .border_rect;
        doc.process_mouse_event(
            crate::dom::HtmlEventType::MouseMove,
            (r.x + 10.0, r.y + 5.0),
            0,
        );
        engine.layout(&mut doc, 1280.0);
        for i in 0..172 {
            let item = find_by_id(&doc.root, &format!("item{i}")).unwrap();
            assert!(
                !item.layout.line_cache.is_empty(),
                "item {i} lost its lines after hovering {hovered}"
            );
        }
    }
}

#[test]
fn coalesced_pointer_moves_clear_the_last_painted_hover() {
    let mut doc = layout_html(
        r#"<style>
        body { margin: 0 }
        .row { width: 120px; height: 40px; background: white }
        .row:hover { background: red }
        </style><div id="a" class="row"></div><div id="b" class="row"></div>
        <div id="c" class="row"></div>"#,
        800.0,
    );
    let mut engine = LayoutEngine::new();
    engine.viewport_h = 900.0;
    let point = |doc: &Document, id: &str| {
        let r = find_by_id(&doc.root, id).unwrap().layout.border_rect;
        (r.x + 10.0, r.y + 10.0)
    };
    let a = point(&doc, "a");
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, a, 0);
    engine.layout(&mut doc, 800.0);
    let applied = doc.hovered_box;
    for id in ["b", "c"] {
        let p = point(&doc, id);
        doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, p, 0);
    }
    assert_eq!(doc.prev_hovered_box, applied);
    engine.layout(&mut doc, 800.0);
    for id in ["a", "b"] {
        assert_eq!(
            find_by_id(&doc.root, id).unwrap().style.background.background_color,
            Color::rgb(255, 255, 255),
            "{id} retained an obsolete hover"
        );
    }
    assert_eq!(
        find_by_id(&doc.root, "c").unwrap().style.background.background_color,
        Color::rgb(255, 0, 0)
    );
}

#[test]
fn mouse_leave_preserves_previous_hover_for_recascade() {
    let mut doc = layout_html(
        r##"
        <style>
            body { margin: 0; }
            #link { display: block; width: 120px; height: 40px; color: black; }
            #link:hover { color: red; background: #eee; }
        </style>
        <a id="link" href="#">Deutsch</a>
        <p id="outside">Outside</p>
    "##,
        800.0,
    );

    let link = find_by_id(&doc.root, "link").unwrap();
    let link_id = link.node_id;
    let r = link.layout.border_rect;
    assert!(doc.process_mouse_event(
        crate::dom::HtmlEventType::MouseMove,
        (r.x + r.w / 2.0, r.y + r.h / 2.0),
        0,
    ));
    let mut eng = LayoutEngine::new();
    eng.viewport_h = 900.0;
    eng.layout(&mut doc, 800.0);
    assert_eq!(
        find_by_id(&doc.root, "link").unwrap().style.text.color,
        Color::rgb(255, 0, 0)
    );

    assert!(doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, (400.0, 400.0), 0));
    assert_eq!(
        doc.prev_hovered_box, link_id,
        "the old hovered element must stay available for the leave recascade"
    );
    eng.layout(&mut doc, 800.0);
    assert_eq!(
        find_by_id(&doc.root, "link").unwrap().style.text.color,
        Color::rgb(0, 0, 0)
    );
}

#[test]
fn mouse_leave_after_incremental_hover_relayout_clears_hover() {
    let mut doc = parse_html(
        r##"
        <style>
            body { margin: 0; }
            #link { display: block; width: 120px; height: 40px; font-size: 16px; color: black; }
            #link:hover { font-size: 24px; color: red; background: #eee; }
            #outside { margin-top: 100px; }
        </style>
        <a id="link" href="#">Deutsch</a>
        <p id="outside">Outside</p>
    "##,
    );
    let mut eng = LayoutEngine::new();
    eng.viewport_h = 900.0;
    eng.layout(&mut doc, 800.0);

    let link = find_by_id(&doc.root, "link").unwrap();
    let normal_font = link.style.font_size_px(16.0, 16.0);
    let r = link.layout.border_rect;
    assert!(doc.process_mouse_event(
        crate::dom::HtmlEventType::MouseMove,
        (r.x + r.w / 2.0, r.y + r.h / 2.0),
        0,
    ));
    eng.layout(&mut doc, 800.0);
    let hovered = find_by_id(&doc.root, "link").unwrap();
    assert!(
        hovered.style.font_size_px(16.0, 16.0) > normal_font,
        "hover should enlarge the link for the regression setup"
    );
    assert_eq!(hovered.style.text.color, Color::rgb(255, 0, 0));

    assert!(
        doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, (400.0, 400.0), 0),
        "leaving immediately after an incremental hover relayout must not be suppressed"
    );
    eng.layout(&mut doc, 800.0);
    let cleared = find_by_id(&doc.root, "link").unwrap();
    assert_eq!(cleared.style.text.color, Color::rgb(0, 0, 0));
    assert_eq!(cleared.style.font_size_px(16.0, 16.0), normal_font);
}

#[test]
fn incremental_hover_keeps_rem_font_sizes_on_computed_root() {
    let mut doc = parse_html(
        r##"
        <style>
            html { font-size: 62.5%; }
            body { margin: 0; }
            .central-featured-lang { position: absolute; width: 15.6rem; }
            .central-featured-lang .link-box {
                display: block;
                color: #36c;
                text-align: center;
                text-decoration: none;
            }
            .central-featured-lang strong {
                display: block;
                font-size: 1.6rem;
            }
            .central-featured-lang .link-box:hover strong {
                text-decoration: underline;
            }
            .central-featured-lang :hover {
                background-color: #f8f9fa;
            }
        </style>
        <div class="central-featured-lang">
            <a id="fr" class="link-box" href="#"><strong>Français</strong></a>
        </div>
    "##,
    );
    let mut eng = LayoutEngine::new();
    eng.viewport_h = 900.0;
    eng.layout(&mut doc, 800.0);

    let link = find_by_id(&doc.root, "fr").unwrap();
    let strong = find_descendant_tag(link, "strong").unwrap();
    let before_font = strong.style.font_size_px(16.0, 10.0);
    assert_eq!(
        before_font, 16.0,
        "1.6rem should resolve against the computed 10px root"
    );

    let r = link.layout.border_rect;
    assert!(doc.process_mouse_event(
        crate::dom::HtmlEventType::MouseMove,
        (r.x + r.w / 2.0, r.y + r.h / 2.0),
        0,
    ));
    eng.layout(&mut doc, 800.0);

    let link = find_by_id(&doc.root, "fr").unwrap();
    let strong = find_descendant_tag(link, "strong").unwrap();
    assert_eq!(
        strong.style.font_size_px(16.0, 10.0),
        before_font,
        "incremental hover recascade must keep rem units on the computed root font"
    );
    assert!(
        strong.style.box_.text_decoration.underline,
        "the hover descendant rule should still apply"
    );
}

// ── Basic self-hover ──────────────────────────────────────────────────────

#[test]
fn hover_self_changes_color() {
    let mut doc = layout_html(
        r#"
        <style>
            #btn { color: black; }
            #btn:hover { color: red; }
        </style>
        <div id="btn">Click me</div>
    "#,
        800.0,
    );

    // Before hover: color should be black
    let btn = find_by_id(&doc.root, "btn").unwrap();
    assert_eq!(btn.style.text.color, Color::rgb(0, 0, 0), "before hover: black");

    // After hovering #btn
    recascade_with_hover(&mut doc, "btn");
    let btn = find_by_id(&doc.root, "btn").unwrap();
    assert_eq!(btn.style.text.color, Color::rgb(255, 0, 0), "after hover: red");
}

#[test]
fn hover_color_updates_inherited_text_descendant_style() {
    let mut doc = layout_html(
        r#"
        <style>
            #btn {
                color: #7c6af7;
                background: transparent;
            }
            #btn:hover {
                color: #fff;
                background: #7c6af7;
            }
        </style>
        <div id="btn"><span>Outline</span></div>
    "#,
        800.0,
    );

    recascade_with_hover(&mut doc, "btn");

    let btn = find_by_id(&doc.root, "btn").unwrap();
    assert_eq!(btn.style.text.color, Color::rgb(255, 255, 255));
    let text = find_text_descendant(btn).unwrap();
    assert_eq!(
        text.style.text.color,
        Color::rgb(255, 255, 255),
        "hover-swapped inherited color must reach cached text-node styles"
    );
}

// ── Parent:hover child — the CSS dropdown pattern ────────────────────────

#[test]
fn parent_hover_reveals_child_display_block() {
    let mut doc = layout_html(
        r#"
        <style>
            .dropdown { display: none; }
            .menu:hover .dropdown { display: block; }
        </style>
        <div class="menu" id="menu">
            <span>Menu Label</span>
            <div class="dropdown" id="dropdown">
                <p>Item 1</p>
                <p>Item 2</p>
            </div>
        </div>
    "#,
        800.0,
    );

    // Before hover: dropdown should be display:none (no height)
    let dropdown = find_by_id(&doc.root, "dropdown").unwrap();
    assert_eq!(
        dropdown.style.box_.display,
        Display::None,
        "before hover: dropdown should be display:none"
    );

    // Hover on menu (parent) — dropdown should become display:block
    recascade_with_hover(&mut doc, "menu");
    let dropdown = find_by_id(&doc.root, "dropdown").unwrap();
    assert_ne!(
        dropdown.style.box_.display,
        Display::None,
        "after hovering parent: dropdown should be display:block"
    );
}

#[test]
fn parent_hover_child_max_height() {
    let mut doc = layout_html(
        r#"
        <style>
            .sub { max-height: 0; overflow: hidden; }
            .nav:hover > .sub { max-height: 500px; }
        </style>
        <div class="nav" id="nav">
            <span>Nav Item</span>
            <ul class="sub" id="sub">
                <li>Sub 1</li>
                <li>Sub 2</li>
            </ul>
        </div>
    "#,
        800.0,
    );

    // Before hover: sub should be constrained to 0 height
    let sub = find_by_id(&doc.root, "sub").unwrap();
    assert!(
        sub.layout.content_rect.h < 1.0,
        "before hover: sub should have ~0 height, got {}",
        sub.layout.content_rect.h
    );

    // Hover on nav (parent) — sub should expand
    recascade_with_hover(&mut doc, "nav");
    let sub = find_by_id(&doc.root, "sub").unwrap();
    assert!(
        sub.layout.content_rect.h > 10.0,
        "after hovering parent: sub should have visible height, got {}",
        sub.layout.content_rect.h
    );
}

// ── Hover on sibling content within parent ──────────────────────────────

#[test]
fn hover_on_sibling_within_parent_activates_child() {
    let mut doc = layout_html(
        r#"
        <style>
            .dropdown { display: none; }
            .menu:hover .dropdown { display: block; }
        </style>
        <div class="menu" id="menu">
            <span id="label">Menu Label</span>
            <div class="dropdown" id="dropdown">Content</div>
        </div>
    "#,
        800.0,
    );

    // Hover on the label (child of .menu, sibling of .dropdown)
    // .menu:hover should match because .menu contains the hovered label
    recascade_with_hover(&mut doc, "label");
    let dropdown = find_by_id(&doc.root, "dropdown").unwrap();
    assert_ne!(
        dropdown.style.box_.display,
        Display::None,
        "hovering sibling label should activate parent:hover child rule"
    );
}

// ── Hover outside parent does NOT activate child ────────────────────────

#[test]
fn hover_outside_parent_does_not_activate_child() {
    let mut doc = layout_html(
        r#"
        <style>
            .dropdown { display: none; }
            .menu:hover .dropdown { display: block; }
        </style>
        <div class="menu" id="menu">
            <span>Menu Label</span>
            <div class="dropdown" id="dropdown">Content</div>
        </div>
        <div id="outside">Other content</div>
    "#,
        800.0,
    );

    // Hover on element outside .menu
    recascade_with_hover(&mut doc, "outside");
    let dropdown = find_by_id(&doc.root, "dropdown").unwrap();
    assert_eq!(
        dropdown.style.box_.display,
        Display::None,
        "hovering outside parent should NOT activate dropdown"
    );
}

// ── Multiple dropdown menus — only hovered one opens ────────────────────

#[test]
fn only_hovered_menu_opens() {
    let mut doc = layout_html(
        r#"
        <style>
            .sub { display: none; }
            .item:hover > .sub { display: block; }
        </style>
        <nav>
            <div class="item" id="item1">
                <span>File</span>
                <div class="sub" id="sub1">New, Open, Save</div>
            </div>
            <div class="item" id="item2">
                <span>Edit</span>
                <div class="sub" id="sub2">Cut, Copy, Paste</div>
            </div>
        </nav>
    "#,
        800.0,
    );

    // Hover on item1
    recascade_with_hover(&mut doc, "item1");
    let sub1 = find_by_id(&doc.root, "sub1").unwrap();
    let sub2 = find_by_id(&doc.root, "sub2").unwrap();
    assert_ne!(
        sub1.style.box_.display,
        Display::None,
        "hovered menu should open"
    );
    assert_eq!(
        sub2.style.box_.display,
        Display::None,
        "other menu should stay closed"
    );
}

// ── Nested hover (grandparent:hover grandchild) ────────────────────────

#[test]
fn grandparent_hover_affects_grandchild() {
    let mut doc = layout_html(
        r#"
        <style>
            .tooltip { visibility: hidden; }
            .container:hover .tooltip { visibility: visible; }
        </style>
        <div class="container" id="container">
            <div class="wrapper">
                <span class="tooltip" id="tip">Tooltip text</span>
            </div>
        </div>
    "#,
        800.0,
    );

    recascade_with_hover(&mut doc, "container");
    let tip = find_by_id(&doc.root, "tip").unwrap();
    assert!(
        tip.style.text.visibility,
        "grandparent hover should make grandchild visible"
    );
}

#[test]
fn hover_swap_preserves_non_hover_pseudo_styles() {
    let mut doc = layout_html(
        r#"
        <style>
            #item:hover { color: rgb(1, 2, 3); }
            #item::selection { color: rgb(10, 20, 30); }
            #item::marker { color: rgb(40, 50, 60); }
            input::placeholder { color: rgb(70, 80, 90); }
        </style>
        <ul><li id="item">one</li></ul>
        <input id="input" placeholder="hint">
    "#,
        800.0,
    );

    recascade_with_hover(&mut doc, "item");

    let item = find_by_id(&doc.root, "item").unwrap();
    assert_eq!(
        item.style.selection_style.as_ref().map(|style| style.text.color),
        Some(Color::rgb(10, 20, 30))
    );
    assert_eq!(
        item.style.marker_style.as_ref().map(|style| style.text.color),
        Some(Color::rgb(40, 50, 60))
    );

    let input = find_by_id(&doc.root, "input").unwrap();
    assert_eq!(
        input
            .style
            .placeholder_style
            .as_ref()
            .map(|style| style.text.color),
        Some(Color::rgb(70, 80, 90))
    );
}

// ── USPS-style nav dropdown: inline-block li with absolute div ──────────

#[test]
fn usps_nav_dropdown_max_height_on_hover() {
    let mut doc = layout_html(
        r#"
        <style>
            nav ul li { display: inline-block; position: relative; }
            nav ul li a { display: block; padding: 14px 11px; position: relative; }
            nav ul li div { max-height: 0; overflow: hidden; position: absolute; }
            nav ul li:hover div { max-height: 1800px; }
        </style>
        <nav><ul>
            <li id="item">
                <a id="link">Send</a>
                <div id="dropdown"><p>Dropdown content</p></div>
            </li>
        </ul></nav>
    "#,
        800.0,
    );

    // Before hover: dropdown should have 0 height
    let dd = find_by_id(&doc.root, "dropdown").unwrap();
    assert!(
        dd.layout.content_rect.h < 1.0,
        "before hover: dropdown h={}",
        dd.layout.content_rect.h
    );

    // Hover on the <a> link — li:hover should match because li contains the hovered <a>
    recascade_with_hover(&mut doc, "link");
    let dd = find_by_id(&doc.root, "dropdown").unwrap();
    eprintln!(
        "after hover link: dropdown max_height={:?} h={}",
        dd.style.box_.max_height, dd.layout.content_rect.h
    );
    assert!(
        dd.layout.content_rect.h > 5.0,
        "after hover: dropdown should expand, h={}",
        dd.layout.content_rect.h
    );
}

// ── USPS-style: positioned ::before on hover + dropdown + hover-out ──────

#[test]
fn usps_hover_before_and_dropdown_on_link_hover() {
    // Reproduces the real USPS nav: a:hover::before shows gray bg,
    // li:hover div opens the dropdown.
    let mut doc = layout_html(
        r#"
        <style>
            nav ul li { display: inline-block; position: relative; }
            nav ul li a { display: block; padding: 14px 11px; position: relative; color: #333; }
            nav ul li a:hover:before {
                content: "";
                display: block;
                position: absolute;
                top: 0; left: 0;
                width: 100%; height: 100%;
                background: #ededed;
                z-index: -1;
            }
            nav ul li div { max-height: 0; overflow: hidden; position: absolute; background: #ededed; }
            nav ul li:hover div { max-height: 1800px; opacity: 1; }
        </style>
        <nav><ul>
            <li id="item1">
                <a id="link1">Send</a>
                <div id="dd1"><p>Send dropdown</p></div>
            </li>
            <li id="item2">
                <a id="link2">Receive</a>
                <div id="dd2"><p>Receive dropdown</p></div>
            </li>
        </ul></nav>
    "#,
        800.0,
    );

    // Before hover: both dropdowns collapsed
    let dd1 = find_by_id(&doc.root, "dd1").unwrap();
    let dd2 = find_by_id(&doc.root, "dd2").unwrap();
    assert!(
        dd1.layout.content_rect.h < 1.0,
        "dd1 should be collapsed before hover"
    );
    assert!(
        dd2.layout.content_rect.h < 1.0,
        "dd2 should be collapsed before hover"
    );

    // Hover on "Send" link — should open dd1 via li:hover div
    recascade_with_hover(&mut doc, "link1");
    let dd1 = find_by_id(&doc.root, "dd1").unwrap();
    let dd2 = find_by_id(&doc.root, "dd2").unwrap();
    eprintln!(
        "[test] after hover link1: dd1 max_height={:?} h={}, dd2 h={}",
        dd1.style.box_.max_height, dd1.layout.content_rect.h, dd2.layout.content_rect.h
    );
    assert!(
        dd1.layout.content_rect.h > 5.0,
        "dd1 should expand when hovering link inside li, h={}",
        dd1.layout.content_rect.h
    );
    assert!(dd2.layout.content_rect.h < 1.0, "dd2 should stay collapsed");

    // Check that a::before is active (the link should have before_style)
    let link1 = find_by_id(&doc.root, "link1").unwrap();
    assert!(
        link1.style.before_style.is_some(),
        "link1 should have ::before style on hover"
    );

    // Now hover "Receive" link — dd1 should close, dd2 should open
    recascade_with_hover(&mut doc, "link2");
    let dd1 = find_by_id(&doc.root, "dd1").unwrap();
    let dd2 = find_by_id(&doc.root, "dd2").unwrap();
    assert!(
        dd1.layout.content_rect.h < 1.0,
        "dd1 should collapse after hover-out, h={}",
        dd1.layout.content_rect.h
    );
    assert!(
        dd2.layout.content_rect.h > 5.0,
        "dd2 should expand when hovering link2, h={}",
        dd2.layout.content_rect.h
    );

    // Check that link1's ::before is gone (hover-out cleanup)
    let link1 = find_by_id(&doc.root, "link1").unwrap();
    let has_before_child = link1.children.iter().any(|c| c.tag == "::before");
    let has_before_style = link1.style.before_style.is_some();
    eprintln!(
        "[test] after hover-out link1: before_child={}, before_style={}",
        has_before_child, has_before_style
    );
    // The ::before should be removed or have no content when not hovered
    if has_before_child {
        let before = link1.children.iter().find(|c| c.tag == "::before").unwrap();
        assert!(
            before.text.is_empty() && before.layout.border_rect.h < 1.0,
            "stale ::before should not render after hover-out, text='{}' h={}",
            before.text,
            before.layout.border_rect.h
        );
    }
}

#[test]
fn hover_reverts_on_hover_out() {
    let mut doc = layout_html(
        r#"
        <style>
            #btn { color: black; background: white; }
            #btn:hover { color: red; background: gray; }
        </style>
        <div id="btn">Click me</div>
        <div id="other">Other</div>
    "#,
        800.0,
    );

    // Hover on btn
    recascade_with_hover(&mut doc, "btn");
    let btn = find_by_id(&doc.root, "btn").unwrap();
    assert_eq!(btn.style.text.color, Color::rgb(255, 0, 0), "hovered: red");

    // Hover on a different element (simulates hover-out of btn)
    recascade_with_hover(&mut doc, "other");
    let btn = find_by_id(&doc.root, "btn").unwrap();
    assert_eq!(
        btn.style.text.color,
        Color::rgb(0, 0, 0),
        "after hover-out: should revert to black"
    );
}

// ── A pseudo-element exists only when `content` says so ──────────────────────

/// **`content` decides whether a pseudo-element exists** (css-pseudo-4 §2.1):
/// with no `content` declaration it computes to `none` and nothing is generated.
/// The re-cascade that a hover triggers used to generate a `::before` box for
/// every flex or grid element that merely had a `::before` RULE, so moving the
/// pointer anywhere on a page filled its headers with empty flex items and
/// pushed everything below them down.
#[test]
fn hover_recascade_does_not_invent_pseudo_elements() {
    let mut doc = layout_html(
        r#"
        <style>
            * { margin: 0; padding: 0 }
            .bar { display: flex }
            /* Styling only — no `content`, so no pseudo-element. */
            .bar::before { color: red; width: 40px }
            .bar::after  { color: blue; width: 40px }
            #btn:hover { color: green }
        </style>
        <div class="bar"><span id="btn">Menu</span><span>Other</span></div>
    "#,
        800.0,
    );

    let bar_h = find_by_class(&doc.root, "bar")
        .unwrap()
        .layout
        .margin_rect
        .h;
    let pseudo_count = |d: &Document| {
        let bar = find_by_class(&d.root, "bar").unwrap();
        bar.children
            .iter()
            .filter(|c| c.tag == "::before" || c.tag == "::after")
            .count()
    };
    assert_eq!(pseudo_count(&doc), 0, "no pseudo-element before hover");

    recascade_with_hover(&mut doc, "btn");
    assert_eq!(
        pseudo_count(&doc),
        0,
        "a hover must not generate one either"
    );
    assert_eq!(
        find_by_class(&doc.root, "bar")
            .unwrap()
            .layout
            .margin_rect
            .h,
        bar_h,
        "the flex row must not grow on hover"
    );
}

/// `content: ""` is a real, empty pseudo-element — the icon idiom — and both
/// passes must keep it.
#[test]
fn hover_recascade_keeps_an_empty_content_pseudo_element() {
    let mut doc = layout_html(
        r#"
        <style>
            * { margin: 0; padding: 0 }
            .bar { display: flex }
            .bar::before { content: ""; width: 40px; height: 10px }
            #btn:hover { color: green }
        </style>
        <div class="bar"><span id="btn">Menu</span></div>
    "#,
        800.0,
    );
    let count = |d: &Document| {
        find_by_class(&d.root, "bar")
            .unwrap()
            .children
            .iter()
            .filter(|c| c.tag == "::before")
            .count()
    };
    assert_eq!(count(&doc), 1, "content:\"\" generates a ::before box");
    recascade_with_hover(&mut doc, "btn");
    assert_eq!(count(&doc), 1, "and the hover re-cascade keeps exactly one");
}

/// **Blockification is a computed-value transform, not a side effect of the
/// `float` declaration** (CSS Display 3 §2.7). Applying it inside `float`'s
/// own applier made it depend on declaration order, so a later `display`
/// undid it — and the two cascade implementations, which order rules
/// differently, disagreed about the same element.
#[test]
fn float_blockifies_whatever_the_declaration_order() {
    let doc = layout_html(
        r#"
        <style>
            #a { float: left; display: inline }
            #b { display: inline; float: left }
        </style>
        <span id="a">A</span><span id="b">B</span>
    "#,
        800.0,
    );
    assert_eq!(
        find_by_id(&doc.root, "a").unwrap().style.box_.display,
        Display::Block
    );
    assert_eq!(
        find_by_id(&doc.root, "b").unwrap().style.box_.display,
        Display::Block
    );
}

/// An absolutely positioned box is blockified the same way.
#[test]
fn absolute_position_blockifies_display() {
    let doc = layout_html(
        r#"
        <style>
            #a { position: absolute; display: inline }
            #b { position: fixed; display: inline-block }
            #c { position: absolute; display: inline-flex }
            #d { position: static; display: inline }
        </style>
        <span id="a">A</span><span id="b">B</span><span id="c">C</span><span id="d">D</span>
    "#,
        800.0,
    );
    assert_eq!(
        find_by_id(&doc.root, "a").unwrap().style.box_.display,
        Display::Block
    );
    assert_eq!(
        find_by_id(&doc.root, "b").unwrap().style.box_.display,
        Display::Block
    );
    assert_eq!(
        find_by_id(&doc.root, "c").unwrap().style.box_.display,
        Display::Flex
    );
    assert_eq!(
        find_by_id(&doc.root, "d").unwrap().style.box_.display,
        Display::Inline,
        "an in-flow box keeps its inline display"
    );
}

/// The whole point: the hover re-cascade must agree with the first pass.
#[test]
fn hover_recascade_agrees_about_blockified_display() {
    let mut doc = layout_html(
        r#"
        <style>
            .logo { float: left; max-width: 120px }
            .clip { position: absolute; width: 1px; height: 1px }
            #btn:hover { color: green }
        </style>
        <div><span class="logo">L</span><span class="clip">C</span><span id="btn">B</span></div>
    "#,
        800.0,
    );
    let read = |d: &Document| {
        (
            find_by_class(&d.root, "logo").unwrap().style.box_.display,
            find_by_class(&d.root, "clip").unwrap().style.box_.display,
        )
    };
    let first = read(&doc);
    assert_eq!(first, (Display::Block, Display::Block));
    recascade_with_hover(&mut doc, "btn");
    assert_eq!(
        read(&doc),
        first,
        "the hover pass disagreed with the first pass"
    );
}

/// **A hover anywhere must not collapse an unrelated heading.** On
/// fr.wikipedia, hovering the article text left `#firstHeading` one pixel tall
/// — its text vanished — and a later full relayout restored it, so the fault is
/// in the layout the hover pass produces, not in the styles it computes.
#[test]
fn hover_does_not_collapse_a_flow_root_flex_item() {
    let mut doc = layout_html(
        r#"
        <style>
            * { margin: 0; padding: 0 }
            #content { display: grid }
            .titlebar { display: flex }
            .titlebar::after { content: ""; height: 1px; width: 1px }
            h1 { display: flow-root; font-size: 28.8px }
            #btn:hover { color: green }
            /* A descendant hover rule: this is what sets
               `has_hover_descendant_rules`, and it changes which nodes the
               hover invalidation marks. */
            .menu:hover .panel { display: block }
            .panel { display: none }
        </style>
        <main id="content">
          <header class="titlebar">
            <h1 id="h">Bienvenue sur Wikipédia</h1>
            <div id="lang">Langues</div>
          </header>
          <div class="menu">m<div class="panel">p</div></div>
          <p id="btn">body text</p>
        </main>
    "#,
        1280.0,
    );

    let before = find_by_id(&doc.root, "h").unwrap().layout.margin_rect;
    assert!(
        before.h > 20.0,
        "the heading starts with a real height: {}",
        before.h
    );

    recascade_with_hover(&mut doc, "btn");
    let after = find_by_id(&doc.root, "h").unwrap().layout.margin_rect;
    assert_eq!(
        after.h, before.h,
        "hovering elsewhere collapsed the heading: {}x{} -> {}x{}",
        before.w, before.h, after.w, after.h
    );
}

#[test]
fn hover_relayout_preserves_flex_item_percent_input_width() {
    let mut doc = parse_html(
        r#"
        <style>
            * { box-sizing: border-box; }
            body { margin: 0; }
            #header { display: flex; width: 1278px; }
            #start { flex: 0 0 auto; width: 171px; }
            #end { display: flex; flex: 1 1 auto; }
            #p-search { flex: 1 1 auto; }
            #container { width: 500px; margin-right: 12px; }
            #typeahead { margin-left: 26px; }
            form { display: flex; height: 34px; border: 1px solid black; }
            #wrap { flex: 1 1 auto; margin: -1px; position: relative; }
            #inner { position: relative; overflow: hidden; }
            #search {
                display: block;
                width: 100%;
                height: 32px;
                padding: 4px 8px 4px 34px;
                border: 1px solid black;
            }
            button { display: flex; flex: 0 0 auto; width: 74.6px; margin: -1px -1px -1px 0; padding: 1px 11px; border: 1px solid black; }
            #hover { margin-top: 40px; }
            #hover:hover { color: green; }
        </style>
        <div id="header">
            <div id="start"></div>
            <div id="end">
                <div id="p-search">
                    <div id="container">
                        <div id="typeahead">
                            <form id="searchform">
                                <div id="wrap">
                                    <div id="inner">
                                        <input id="search">
                                        <span id="icon"></span>
                                    </div>
                                    <input type="hidden">
                                </div>
                                <button>Search</button>
                            </form>
                        </div>
                    </div>
                </div>
            </div>
        </div>
        <p id="hover">hover me</p>
    "#,
    );
    let mut eng = LayoutEngine::new();
    eng.viewport_h = 900.0;
    eng.layout(&mut doc, 800.0);

    let before = find_by_id(&doc.root, "search").unwrap().layout.border_rect;
    let hover_id = find_by_id(&doc.root, "hover").unwrap().node_id;
    doc.hovered_box = hover_id;
    doc.hover_changed = true;
    eng.layout(&mut doc, 800.0);

    let after = find_by_id(&doc.root, "search").unwrap().layout.border_rect;
    assert!(
        (after.w - before.w).abs() < 0.5,
        "hover relayout changed search input width: before={} after={}",
        before.w,
        after.w
    );
}

#[test]
fn hover_relayout_rebuilds_later_inline_lines_with_dirty_descendant() {
    let mut doc = parse_html(
        r#"
        <style>
            p { width: 170px; margin: 0; font: 16px sans-serif; line-height: 20px; }
            a { color: blue; text-decoration: none; }
            a:hover { font-size: 32px; line-height: 40px; text-decoration: underline; }
        </style>
        <p id="para">This first line stays stable before <a id="target">hovered link</a> after text.</p>
    "#,
    );
    let mut eng = LayoutEngine::new();
    eng.viewport_h = 900.0;
    eng.layout(&mut doc, 800.0);

    let before = find_by_id(&doc.root, "target").unwrap().layout.border_rect;
    let target_id = find_by_id(&doc.root, "target").unwrap().node_id;
    doc.hovered_box = target_id;
    doc.hover_changed = true;
    eng.layout(&mut doc, 800.0);

    let after = find_by_id(&doc.root, "target").unwrap().layout.border_rect;
    assert!(
        after.h > before.h + 8.0,
        "hovered inline on later line kept stale geometry: before={:?} after={:?}",
        before,
        after
    );
}

#[test]
fn hover_hit_testing_ignores_wrapped_inline_union_gaps() {
    let doc = layout_html(
        r#"
        <style>
            p { width: 145px; margin: 0; font: 16px sans-serif; line-height: 20px; }
            a { color: blue; }
            a:hover { text-decoration: underline; }
        </style>
        <p id="para"><a id="target">alpha beta gamma delta epsilon</a></p>
    "#,
        800.0,
    );
    let para = find_by_id(&doc.root, "para").unwrap();
    let target = find_by_id(&doc.root, "target").unwrap();
    let target_id = target.node_id;
    let right_gap_x = target.layout.border_rect.x + target.layout.border_rect.w - 1.0;
    let gap_line = para
        .layout
        .line_cache
        .iter()
        .find(|line| right_gap_x > line.x + line.width + 1.0)
        .expect("wrapped inline should leave a horizontal gap inside its union rect");
    let gap_hit = hit_test_box_at(
        &doc.root,
        (right_gap_x, gap_line.y + gap_line.height * 0.5),
        0,
    );
    assert_ne!(
        gap_hit, target_id,
        "empty area inside a wrapped inline union rect must not hover the link"
    );

    let text_line = para.layout.line_cache.first().unwrap();
    let text_hit = hit_test_box_at(
        &doc.root,
        (text_line.x + 2.0, text_line.y + text_line.height * 0.5),
        0,
    );
    assert_eq!(
        text_hit, target_id,
        "actual link text should still hover the link"
    );
}

/// absent from hit testing entirely at the place it is drawn.
#[test]
fn hit_testing_maps_the_point_through_the_transform() {
    let doc = layout_html(
        r#"<style>*{margin:0;padding:0}</style>
        <div id="t" style="position:absolute;left:0;top:0;width:100px;height:100px;
                           background:red;transform:translate(200px, 0)"></div>"#,
        800.0,
    );
    let want = find_by_id(&doc.root, "t").expect("#t must exist").node_id;

    // Positive: the point the box is PAINTED at hits it.
    let hit = crate::layout::hit_test::point_to_hit(&doc.root, (250.0, 50.0), 0)
        .expect("a point inside the transformed box must hit something");
    assert_eq!(
        hit.node_id, want,
        "a box translated 200px right must be hit at x=250, where it is painted"
    );

    // Negative: the box's UN-transformed position is no longer part of it.
    let miss = crate::layout::hit_test::point_to_hit(&doc.root, (50.0, 50.0), 0);
    assert!(
        miss.map_or(true, |h| h.node_id != want),
        "the box's pre-transform position must no longer hit it"
    );
}

#[test]
fn fixed_hero_form_hits_above_earlier_absolute_background() {
    let doc = layout_html(
        r#"<style>*{margin:0;padding:0}</style>
        <section style="position:relative;width:800px;height:600px">
          <div id="background" style="position:absolute;inset:0;background:blue"></div>
          <div style="position:fixed;z-index:0;left:100px;top:100px;width:300px;height:100px">
            <input id="email" style="width:200px;height:40px">
          </div>
        </section>"#,
        800.0,
    );
    let input = find_by_id(&doc.root, "email").unwrap();
    let box_ = input.layout.border_rect;
    let pt = (box_.x + box_.w * 0.5, box_.y + box_.h * 0.5);
    let hit = crate::layout::hit_test::point_to_hit(&doc.root, pt, 0).unwrap();
    assert_eq!(hit.node_id, input.node_id);
    assert_eq!(hit_test_box_at(&doc.root, pt, 0), input.node_id);
}

#[test]
fn fixed_hero_form_remains_hit_testable_after_document_scroll() {
    let mut doc = layout_html(
        r#"<style>*{margin:0;padding:0}</style>
        <div style="height:2000px">
          <div id="background" style="position:absolute;inset:0;background:blue"></div>
          <div style="position:fixed;z-index:0;left:100px;top:100px;width:300px;height:100px">
            <input id="email" style="width:200px;height:40px">
          </div>
        </div>"#,
        800.0,
    );
    doc.scroll_y = 300.0;
    let input = find_by_id(&doc.root, "email").unwrap();
    let rect = input.layout.border_rect;
    let doc_pt = (rect.x + rect.w * 0.5, rect.y + rect.h * 0.5 + doc.scroll_y);
    assert_eq!(
        crate::layout::hit_test::point_to_hit_scrolled(
            &doc.root,
            doc_pt,
            (doc.scroll_x, doc.scroll_y),
            0,
        )
        .unwrap()
        .node_id,
        input.node_id
    );
}

#[test]
fn mozilla_shaped_hover_dropdown_hits_and_activates_panel_link() {
    let mut doc = layout_html(
        r##"
        <style>
          * { box-sizing: border-box; }
          body { margin: 0; font: 16px Arial, sans-serif; }
          nav { position: relative; height: 72px; background: white; z-index: 10; }
          .m24-c-menu-category-list { list-style: none; margin: 0; padding: 16px 80px; display: flex; gap: 28px; }
          .m24-c-menu-category { position: relative; }
          .m24-c-menu-title { display: block; width: 120px; height: 40px; padding: 10px 12px; }
          .m24-c-menu-panel {
            display: none;
            position: absolute;
            left: 50%;
            top: 48px;
            width: 420px;
            padding: 18px;
            background: white;
            transform: translateX(-50%);
            z-index: 1000;
          }
          .m24-c-menu-category:hover .m24-c-menu-panel { display: block; }
          .m24-c-menu-panel ul { list-style: none; margin: 0; padding: 0; }
          .m24-c-menu-panel li { border-bottom: 1px solid #ddd; }
          .m24-c-menu-item-link { display: block; min-height: 54px; padding: 14px 16px; }
          .m24-c-flag { min-height: 360px; padding: 96px 80px; background: #111; color: white; }
        </style>
        <nav>
          <ul class="m24-c-menu-category-list">
            <li id="products" class="m24-c-menu-category mzp-has-drop-down">
              <a id="products-title" class="m24-c-menu-title" href="#products">Products</a>
              <div id="products-panel" class="m24-c-menu-panel">
                <ul>
                  <li><a id="first-product" class="m24-c-menu-item-link" href="https://example.test/firefox">Firefox browsers</a></li>
                  <li><a class="m24-c-menu-item-link" href="#vpn">Mozilla VPN</a></li>
                </ul>
              </div>
            </li>
            <li id="about" class="m24-c-menu-category mzp-has-drop-down">
              <a id="about-title" class="m24-c-menu-title" href="#about">About us</a>
              <div id="about-panel" class="m24-c-menu-panel">
                <ul><li><a class="m24-c-menu-item-link" href="#about-mozilla">About Mozilla</a></li></ul>
              </div>
            </li>
          </ul>
        </nav>
        <section class="m24-c-flag"><h1>Welcome to Mozilla</h1></section>
        "##,
        800.0,
    );

    assert!(
        find_by_id(&doc.root, "about-title").is_some(),
        "About us exists"
    );
    assert!(matches!(
        find_by_id(&doc.root, "products-panel")
            .unwrap()
            .style
            .box_.display,
        Display::None
    ));

    let title_rect = find_by_id(&doc.root, "products-title")
        .unwrap()
        .layout
        .border_rect;
    assert!(doc.process_mouse_event(
        crate::dom::HtmlEventType::MouseMove,
        (
            title_rect.x + title_rect.w / 2.0,
            title_rect.y + title_rect.h / 2.0
        ),
        0,
    ));
    let mut eng = LayoutEngine::new();
    eng.viewport_h = 900.0;
    eng.layout(&mut doc, 800.0);

    let panel = find_by_id(&doc.root, "products-panel").unwrap();
    assert!(matches!(panel.style.box_.display, Display::Block));

    let first_product = find_by_id(&doc.root, "first-product").unwrap();
    let target_id = first_product.node_id;
    let panel_rect = panel.layout.border_rect;
    let hit_pt = (
        panel_rect.x - panel_rect.w / 2.0 + 32.0,
        panel_rect.y + 32.0,
    );
    let hit = crate::layout::hit_test::point_to_hit(&doc.root, hit_pt, 0)
        .expect("painted dropdown coordinate should hit the panel link");
    assert_eq!(
        hit.node_id, target_id,
        "hit testing should return the dropdown link, not the hero underneath"
    );
    assert_eq!(
        crate::layout::hit_test::hit_test_link(&doc.root, hit_pt, 0).as_deref(),
        Some("https://example.test/firefox")
    );

    let navigated = std::sync::Arc::new(std::sync::Mutex::new(None::<String>));
    let captured = navigated.clone();
    doc.on_navigate = Some(Box::new(move |href| {
        *captured.lock().unwrap() = Some(href.to_string());
        true
    }));
    assert!(doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, hit_pt, 0));
    assert_eq!(
        crate::layout::hit_test::hit_test_link(&doc.root, hit_pt, 0).as_deref(),
        Some("https://example.test/firefox")
    );
    assert!(doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, hit_pt, 0));
    assert_eq!(
        navigated.lock().unwrap().as_deref(),
        Some("https://example.test/firefox")
    );
}
