use crate::tests::harness::{find_box, parse_and_layout};
use crate::types::*;

mod container_paint_convergence {
    use super::*;
    use crate::css::container::{AppliedContainerStyle, PreparedContainerCascade};
    use std::collections::{HashMap, HashSet};

    fn node_mut<'a>(node: &'a mut WebCore, id: &str) -> &'a mut WebCore {
        fn visit<'a>(node: &'a mut WebCore, id: &str) -> Option<&'a mut WebCore> {
            if node.attributes.get("id").is_some_and(|value| value == id) {
                return Some(node);
            }
            node.children.iter_mut().find_map(|child| visit(child, id))
        }
        visit(node, id).unwrap()
    }

    fn cascade(html: &str) -> Document {
        let mut doc = crate::html::parse_html(html);
        crate::css::apply_cascade_vp(
            &mut doc.root,
            &doc.stylesheet,
            None,
            16.0,
            320.0,
            200.0,
            0,
            false,
        );
        doc
    }

    fn apply(
        doc: &mut Document,
        prepared: &mut PreparedContainerCascade,
        applied: &mut HashMap<u32, AppliedContainerStyle>,
    ) -> (bool, bool) {
        let empty = HashSet::new();
        let style = prepared.apply_with_interaction(
            &mut doc.root,
            &doc.stylesheet,
            &[],
            &[],
            0,
            1,
            0,
            1,
            16.0,
            320.0,
            200.0,
            0,
            false,
            applied,
            &empty,
            &empty,
        );
        (style, prepared.geometry_changed())
    }

    #[test]
    fn paint_queries_add_no_geometry_and_match_authored_pixels() {
        let html = |rule: &str| {
            format!(
            "<style>body{{margin:0}}#panel{{width:200px;height:100px;container-type:inline-size;container-name:panel}}#target{{width:40px;height:20px;color:blue;border:2px solid red;background:transparent}}{rule}</style><div id=panel><div id=target></div></div>"
        )
        };
        let mut actual = crate::html::parse_html(&html(
            "@container panel (min-width:150px){#target{background-color:green;border-color:currentColor}}"));
        let mut expected = crate::html::parse_html(&html(
            "#target{background-color:green;border-color:currentColor}",
        ));
        let mut actual_engine = crate::layout::LayoutEngine::new();
        let mut expected_engine = crate::layout::LayoutEngine::new();
        actual_engine.viewport_h = 200.0;
        expected_engine.viewport_h = 200.0;
        actual_engine.layout(&mut actual, 320.0);
        expected_engine.layout(&mut expected, 320.0);
        assert_eq!(
            actual_engine.layout_call_count(),
            expected_engine.layout_call_count(),
            "paint-only queries must not add a geometry pass"
        );
        assert_eq!(
            actual.layout_generation, expected.layout_generation,
            "paint-only queries must not run an additional geometry generation"
        );
        assert!(!actual.has_dirty_layout());
        let a = find_by_id(&actual.root, "target").unwrap();
        let e = find_by_id(&expected.root, "target").unwrap();
        assert_eq!(a.layout.border_rect, e.layout.border_rect);
        assert_eq!(a.tag, "div");
        assert_eq!(e.tag, "div");
        assert!(a.style.href.is_empty() && e.style.href.is_empty());
        // UA visited previews retain the pre-query cascade, unlike an authored
        // normal rule. They cannot be selected without a href; compare every
        // resolved base-style field while retaining the pixel oracle below.
        let mut actual_resolved = (*a.style).clone();
        let mut expected_resolved = (*e.style).clone();
        actual_resolved.visited_style = None;
        expected_resolved.visited_style = None;
        assert_eq!(actual_resolved, expected_resolved);
        let actual_list =
            crate::renderer::display_list_builder::build_display_list(&actual.root, 320.0, 200.0);
        let expected_list =
            crate::renderer::display_list_builder::build_display_list(&expected.root, 320.0, 200.0);
        for scale in [1.0, 2.0] {
            let mut a =
                tiny_skia::Pixmap::new((320.0 * scale) as u32, (200.0 * scale) as u32).unwrap();
            let mut e = tiny_skia::Pixmap::new(a.width(), a.height()).unwrap();
            crate::renderer::display_list_replay::replay(&actual_list, &mut a, scale);
            crate::renderer::display_list_replay::replay(&expected_list, &mut e, scale);
            if let Some(index) = a.data().iter().zip(e.data()).position(|(a, e)| a != e) {
                let pixel = index / 4;
                panic!(
                    "scale={scale} first pixel ({},{}) channel={} actual={} expected={}",
                    pixel % a.width() as usize,
                    pixel / a.width() as usize,
                    index % 4,
                    a.data()[index],
                    e.data()[index]
                );
            }
        }
    }

    #[test]
    fn style_query_paint_chains_settle_and_remove_without_geometry() {
        let mut doc = cascade(
            "<style>#outer{container-type:inline-size;container-name:outer}#a,#b{background:transparent}@container outer (min-width:150px){#a{background-color:blue}}@container style(background-color:blue){#b{background-color:red}}</style><div id=outer><div id=a><div id=b></div></div></div>"
        );
        let mut prepared = PreparedContainerCascade::new(&doc.stylesheet);
        let mut applied = HashMap::new();
        for (width, a_color, b_color) in [
            (200.0, Color::rgb(0, 0, 255), Color::rgb(255, 0, 0)),
            (100.0, Color::TRANSPARENT, Color::TRANSPARENT),
            (200.0, Color::rgb(0, 0, 255), Color::rgb(255, 0, 0)),
        ] {
            node_mut(&mut doc.root, "outer").layout.content_rect.w = width;
            node_mut(&mut doc.root, "b").layout.paint_dirty = false;
            assert_eq!(apply(&mut doc, &mut prepared, &mut applied), (true, false));
            assert!(
                find_by_id(&doc.root, "b").unwrap().layout.paint_dirty,
                "leaf query paint must invalidate its paint cache at width={width}"
            );
            assert_eq!(
                find_by_id(&doc.root, "a").unwrap().style.background.background_color,
                a_color
            );
            assert_eq!(
                find_by_id(&doc.root, "b").unwrap().style.background.background_color,
                b_color
            );
            assert_eq!(apply(&mut doc, &mut prepared, &mut applied), (false, false));
        }
    }

    #[test]
    fn query_size_font_and_color_changes_remain_geometry_conservative() {
        for declaration in ["width:80px", "font-size:30px", "color:blue"] {
            let mut doc = cascade(&format!(
                "<style>#outer{{container-type:inline-size;container-name:outer}}#target{{width:20px;font-size:16px;color:red}}@container outer (min-width:150px){{#target{{{declaration}}}}}</style><div id=outer><div id=target>Text</div></div>"
            ));
            let mut prepared = PreparedContainerCascade::new(&doc.stylesheet);
            let mut applied = HashMap::new();
            for width in [200.0, 100.0, 200.0] {
                node_mut(&mut doc.root, "outer").layout.content_rect.w = width;
                assert_eq!(
                    apply(&mut doc, &mut prepared, &mut applied),
                    (true, true),
                    "{declaration} width={width}"
                );
                assert_eq!(apply(&mut doc, &mut prepared, &mut applied), (false, false));
            }
        }
        let mut doc = cascade(
            "<style>#outer{container-type:inline-size}#target{font-size:10cqi}#target::before{content:'Badge';display:block;font-size:5cqi}</style><div id=outer><div id=target>Text</div></div>"
        );
        node_mut(&mut doc.root, "outer").layout.content_rect.w = 200.0;
        let mut prepared = PreparedContainerCascade::new(&doc.stylesheet);
        assert_eq!(
            apply(&mut doc, &mut prepared, &mut HashMap::new()),
            (true, true)
        );
        let target = find_by_id(&doc.root, "target").unwrap();
        assert_eq!(target.style.font.font_size, CssLength::Px(20.0));
        assert_eq!(
            target.style.before_style.as_ref().unwrap().font.font_size,
            CssLength::Px(10.0)
        );
    }
}

mod paint_color_geometry_reuse {
    use super::*;

    #[test]
    fn color_comparison_is_opt_in_and_preserves_geometry_boundaries() {
        let mut old = ComputedStyle::default();
        old.text.color = Color::rgb(12, 34, 56);
        old.svg_fill = Some(old.text.color);
        old.svg_stroke = Some(old.text.color);
        old.box_.text_decoration_color = Some(old.text.color);
        old.rare_mut().current_color_props =
            CURRENT_COLOR_SVG_FILL | CURRENT_COLOR_SVG_STROKE | CURRENT_COLOR_TEXT_DECOR;
        old.rare_mut().accent_current_color = true;
        old.rare_mut().accent_color = Some(old.text.color);
        let mut pseudo = ComputedStyle::default();
        pseudo.text.color = old.text.color;
        old.before_style = Some(std::sync::Arc::new(pseudo));
        let mut new = old.clone();
        new.text.color = Color::rgb(80, 100, 120);
        new.svg_fill = Some(new.text.color);
        new.svg_stroke = Some(new.text.color);
        new.box_.text_decoration_color = Some(new.text.color);
        new.rare_mut().accent_color = Some(new.text.color);
        new.before_style.as_mut().map(std::sync::Arc::make_mut).unwrap().text.color = new.text.color;
        assert!(!new.reuses_geometry_from(&old));
        assert!(new.reuses_geometry_from_with_paint_color(&old));
        for change in 0..4 {
            let mut changed = new.clone();
            match change {
                0 => changed.font.font_size = CssLength::Px(30.0),
                1 => changed.box_.width = CssLength::Px(60.0),
                2 => changed.rare_mut().svg_stroke_width = Some(CssLength::Px(4.0)),
                _ => changed.before_style.as_mut().map(std::sync::Arc::make_mut).unwrap().font.font_size = CssLength::Px(30.0),
            }
            assert!(
                !changed.reuses_geometry_from_with_paint_color(&old),
                "change {change}"
            );
        }
    }

    #[test]
    fn dormant_decoration_color_reuses_geometry_without_masking_active_decorations() {
        let mut old = ComputedStyle::default();
        old.box_.text_decoration_color = Some(Color::rgb(12, 34, 56));
        let mut new = old.clone();
        new.box_.text_decoration_color = Some(Color::rgb(80, 100, 120));
        assert!(!new.reuses_geometry_from(&old), "conservative callers must opt in");
        assert!(new.reuses_geometry_from_with_paint_color(&old));
        assert!(old.reuses_geometry_from_with_paint_color(&new));
        for line in ["underline", "overline", "line-through"] {
            let mut decorated_old = old.clone();
            let mut decorated_new = new.clone();
            crate::css::apply_property(&mut decorated_old, "text-decoration-line", line);
            crate::css::apply_property(&mut decorated_new, "text-decoration-line", line);
            assert!(!decorated_new.reuses_geometry_from_with_paint_color(&decorated_old), "{line}");
        }
        new.before_style = Some(std::sync::Arc::new(new.clone()));
        assert!(!new.reuses_geometry_from_with_paint_color(&old), "generated content still differs");
    }

    #[test]
    fn plain_color_hover_reuses_geometry_and_invalidates_paint() {
        let mut doc = crate::html::parse_html(
            r#"<style>
            body{margin:0}#row{width:120px;height:40px;color:#123456}
            #row:hover{color:#b02040}
            </style><div id=row>Message</div><div id=following>Following</div>"#,
        );
        let mut engine = crate::layout::LayoutEngine::new();
        engine.viewport_h = 300.0;
        engine.layout(&mut doc, 400.0);
        let row = find_by_id(&doc.root, "row").unwrap();
        let rect = row.layout.border_rect;
        let line_count = row.layout.line_cache.len();
        let following = find_by_id(&doc.root, "following")
            .unwrap()
            .layout
            .border_rect;
        for (point, expected) in [
            ((10.0, 10.0), Color::rgb(176, 32, 64)),
            ((390.0, 290.0), Color::rgb(18, 52, 86)),
        ] {
            engine.reset_layout_call_count();
            doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
            engine.layout(&mut doc, 400.0);
            assert_eq!(engine.layout_call_count(), 0, "{point:?}");
            let row = find_by_id(&doc.root, "row").unwrap();
            assert_eq!(row.layout.border_rect, rect);
            assert_eq!(row.layout.line_cache.len(), line_count);
            assert_eq!(row.style.text.color, expected);
            assert_eq!(
                find_by_id(&doc.root, "following")
                    .unwrap()
                    .layout
                    .border_rect,
                following
            );
            assert!(!doc.has_dirty_layout());
            let list =
                crate::renderer::display_list_builder::build_display_list(&doc.root, 400.0, 300.0);
            assert!(list.commands.iter().any(|cmd| matches!(cmd,
                crate::renderer::display_list::PaintCmd::Text {text, color, ..}
                    if text.contains("Message") && *color == expected)));
        }
    }

    #[test]
    fn rounded_hover_reuses_geometry_and_restores_query_authored_corners() {
        for queried_radius in [false, true] {
            let query = if queried_radius {
                "@container (min-width:100px){#row{border-radius:12px}}"
            } else {
                "@container (min-width:100px){#carousel{--size:20px}}"
            };
            let mut doc = crate::html::parse_html(&format!(r#"<style>
                body{{margin:0}}#panel{{container-type:inline-size;width:200px}}
                #row{{width:120px;height:40px;overflow:hidden;background:red}}
                #row:hover{{border-radius:20px 10px / 15px 5px}}
                #carousel{{--size:10px}}
                {query}
                </style><div id=panel><div id=row>Message</div>
                <div id=carousel>Carousel</div></div>"#));
            let mut engine = crate::layout::LayoutEngine::new();
            engine.viewport_h = 300.0;
            engine.layout(&mut doc, 400.0);
            let rect = find_by_id(&doc.root, "row").unwrap().layout.border_rect;
            for hovered in [true, false, true] {
                engine.reset_layout_call_count();
                let point = if hovered { (30.0, 20.0) } else { (390.0, 290.0) };
                doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
                engine.layout(&mut doc, 400.0);
                assert_eq!(engine.layout_call_count(), 0, "hover={hovered} query={queried_radius}");
                let row = find_by_id(&doc.root, "row").unwrap();
                assert_eq!(row.layout.border_rect, rect);
                assert_eq!(row.style.border.border_radius, if hovered { CssLength::Px(20.0) }
                    else if queried_radius { CssLength::Px(12.0) } else { CssLength::Zero });
                assert!(!doc.has_dirty_layout());
                let list = crate::renderer::display_list_builder::build_display_list(
                    &doc.root, 400.0, 300.0);
                assert!(list.commands.iter().any(|cmd| matches!(cmd,
                    crate::renderer::display_list::PaintCmd::FillRect {radius, ..}
                    if radius[0] == if hovered { 20.0 } else if queried_radius { 12.0 } else { 0.0 })));
            }
        }
    }

    #[test]
    fn mixed_inline_hover_retains_fragments_and_refreshes_live_text_paint() {
        let html = r#"<style>body{margin:0}#row{width:250px;color:black}
            #row:hover{color:red;background:yellow}#local{color:blue}
            </style><div id=row><span id=title>Inherited headline</span>
            <span id=local>Local color</span><div id=footer>Block footer</div></div>"#;
        let mut doc = crate::parse_html(html);
        let mut reference = crate::parse_html(html);
        let mut engine = crate::layout::LayoutEngine::new();
        let mut full = crate::layout::LayoutEngine::new();
        engine.viewport_h = 300.0;
        full.viewport_h = 300.0;
        engine.layout(&mut doc, 400.0);
        full.layout(&mut reference, 400.0);
        let fragment = find_by_id(&doc.root, "row").unwrap().children.iter()
            .find(|node| node.tag == "anonymous-block").unwrap();
        let lines = fragment.layout.line_cache.as_ptr();
        let runs = fragment.layout.inline_runs.as_ptr();
        assert!(!fragment.layout.inline_runs.is_empty());
        for hovered in [true, false, true] {
            let point = if hovered { (10.0, 10.0) } else { (390.0, 290.0) };
            doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
            reference.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
            engine.reset_layout_call_count();
            engine.layout(&mut doc, 400.0);
            full.invalidate_cascade();
            full.layout(&mut reference, 400.0);
            assert_eq!(engine.layout_call_count(), 0, "hover={hovered}");
            let fragment = find_by_id(&doc.root, "row").unwrap().children.iter()
                .find(|node| node.tag == "anonymous-block").unwrap();
            assert_eq!(fragment.layout.line_cache.as_ptr(), lines);
            assert_eq!(fragment.layout.inline_runs.as_ptr(), runs);
            for name in ["row", "title", "local", "footer"] {
                let actual = find_by_id(&doc.root, name).unwrap();
                let expected = find_by_id(&reference.root, name).unwrap();
                assert_eq!(actual.style.as_ref(), expected.style.as_ref(), "{name}");
                assert_eq!(actual.layout.border_rect, expected.layout.border_rect, "{name}");
            }
            let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 400.0, 300.0);
            assert!(list.commands.iter().any(|cmd| matches!(cmd,
                crate::renderer::display_list::PaintCmd::Text {text, color, ..}
                    if text.contains("Inherited headline") && *color == if hovered {
                        Color::rgb(255, 0, 0)
                    } else { Color::rgb(0, 0, 0) })));
            assert!(list.commands.iter().any(|cmd| matches!(cmd,
                crate::renderer::display_list::PaintCmd::Text {text, color, ..}
                    if text.contains("Local color") && *color == Color::rgb(0, 0, 255))));
        }
    }

    #[test]
    fn mixed_inline_hover_custom_heading_retains_measured_fragments() {
        let html = r#"<style>body{margin:0}#row{width:250px;color:black}
            h3:hover{color:red}h3{margin:0}</style><div id=row>
            <bsp-headline><h3 id=title><a style='color:inherit;text-decoration:none'>Inherited headline</a></h3></bsp-headline>
            <div id=footer>Block footer</div><span id=tail>Untouched tail</span></div>"#;
        let mut doc = crate::parse_html(html);
        let mut reference = crate::parse_html(html);
        let mut engine = crate::layout::LayoutEngine::new();
        let mut full = crate::layout::LayoutEngine::new();
        engine.viewport_h = 300.0;
        full.viewport_h = 300.0;
        engine.layout(&mut doc, 400.0);
        full.layout(&mut reference, 400.0);
        let fragment = find_by_id(&doc.root, "row").unwrap().children.iter()
            .find(|node| node.tag == "anonymous-block").unwrap();
        let lines = fragment.layout.line_cache.as_ptr();
        let runs = fragment.layout.inline_runs.as_ptr();
        let clean = find_by_id(&doc.root, "row").unwrap().children.iter()
            .filter(|node| node.tag == "anonymous-block").last().unwrap();
        let clean_style = clean.style.clone();
        let clean_runs = clean.layout.inline_runs.as_ptr();
        for hovered in [true, false, true] {
            let point = if hovered { (10.0, 10.0) } else { (390.0, 290.0) };
            doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
            reference.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
            engine.reset_layout_call_count();
            engine.layout(&mut doc, 400.0);
            full.invalidate_cascade();
            full.layout(&mut reference, 400.0);
            assert_eq!(engine.layout_call_count(), 0, "hover={hovered}");
            let fragment = find_by_id(&doc.root, "row").unwrap().children.iter()
                .find(|node| node.tag == "anonymous-block").unwrap();
            assert_eq!(fragment.layout.line_cache.as_ptr(), lines);
            assert_eq!(fragment.layout.inline_runs.as_ptr(), runs);
            let clean = find_by_id(&doc.root, "row").unwrap().children.iter()
                .filter(|node| node.tag == "anonymous-block").last().unwrap();
            assert!(std::sync::Arc::ptr_eq(&clean.style, &clean_style));
            assert_eq!(clean.layout.inline_runs.as_ptr(), clean_runs);
            for name in ["row", "title", "footer", "tail"] {
                let actual = find_by_id(&doc.root, name).unwrap();
                let expected = find_by_id(&reference.root, name).unwrap();
                assert_eq!(actual.layout.border_rect, expected.layout.border_rect, "{name}");
                assert_eq!(actual.style.as_ref(), expected.style.as_ref(), "{name}");
            }
            let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 400.0, 300.0);
            assert!(list.commands.iter().any(|cmd| matches!(cmd,
                crate::renderer::display_list::PaintCmd::Text {text, color, ..}
                    if text.contains("Inherited headline") && *color == if hovered {
                        Color::rgb(255, 0, 0)
                    } else { Color::rgb(0, 0, 0) })));
        }
    }

    #[test]
    fn mixed_inline_hover_custom_heading_pixels_match_fresh_layout() {
        let html = r#"<style>body{margin:0;font:16px/24px 'Rune Cache Fixture'}
            #row{width:250px;color:black}h3:hover{color:red}h3{margin:0}</style>
            <div id=row><bsp-headline><h3 id=title>
            <a style='color:inherit;text-decoration:none'>Inherited headline</a>
            </h3></bsp-headline><div>Block footer</div><span>Untouched tail</span></div>"#;
        for scale in [1.0, 2.0] {
            for tiles in [false, true] {
                let make = || {
                    let mut renderer = crate::Renderer::from_font_system(
                        crate::layout::inline_layout::cache_test_font_system(false));
                    renderer.use_tiles = tiles;
                    renderer.set_scale(scale);
                    let mut doc = renderer.load_html_vp(html, 400.0, 300.0);
                    doc.device_pixel_ratio = scale;
                    renderer.layout_engine().layout(&mut doc, 400.0);
                    (renderer, doc)
                };
                let (mut renderer, mut doc) = make();
                let (mut canonical, mut reference) = make();
                let mut baseline = None;
                for active in [false, true, false, true] {
                    for current in [&mut doc, &mut reference] {
                        current.hovered_box = if active { current.get_element_by_id("title").unwrap() } else { 0 };
                        current.hover_changed = true;
                    }
                    renderer.layout_engine().reset_layout_call_count();
                    renderer.layout_engine().layout(&mut doc, 400.0);
                    assert_eq!(renderer.layout_engine().layout_call_count(), 0, "DPR={scale} tiles={tiles} hover={active}");
                    canonical.layout_engine().invalidate_cascade();
                    crate::css::cascade::mark_layout_subtree_dirty(&mut reference.root);
                    canonical.layout_engine().layout(&mut reference, 400.0);
                    let mut actual = tiny_skia::Pixmap::new((400.0 * scale) as u32, (300.0 * scale) as u32).unwrap();
                    let mut expected = actual.clone();
                    renderer.render(&mut doc, &mut actual, scale);
                    canonical.render(&mut reference, &mut expected, scale);
                    assert!(actual.data() == expected.data(), "DPR={scale} tiles={tiles} hover={active}");
                    if let Some(pixels) = &baseline {
                        assert_eq!(actual.data() == pixels, !active, "hover must change and restore glyph pixels");
                    } else {
                        baseline = Some(actual.data().to_vec());
                    }
                }
            }
        }
    }

    #[test]
    fn mixed_inline_hover_decorated_runs_keep_current_underline_color() {
        for footer in ["", "<div>Block footer</div>"] {
            for fixed_color in [false, true] {
                let decoration_color = if fixed_color { "text-decoration-color:blue" } else { "" };
                let html = format!(r#"<style>body{{margin:0}}#row{{width:250px;color:black}}
                    #row:hover{{color:red}}a{{color:inherit;text-decoration:underline;{decoration_color}}}
                    </style><div id=row><a><span>Decorated headline</span></a>{footer}</div>"#);
                let mut doc = crate::parse_html(&html);
                let mut reference = crate::parse_html(&html);
                let mut engine = crate::layout::LayoutEngine::new();
                let mut full = crate::layout::LayoutEngine::new();
                engine.viewport_h = 300.0;
                full.viewport_h = 300.0;
                engine.layout(&mut doc, 400.0);
                full.layout(&mut reference, 400.0);
                for hovered in [true, false] {
                    let point = if hovered { (10.0, 10.0) } else { (390.0, 290.0) };
                    doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
                    reference.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
                    engine.reset_layout_call_count();
                    engine.layout(&mut doc, 400.0);
                    full.invalidate_cascade();
                    full.layout(&mut reference, 400.0);
                    let paint = |root: &WebCore| {
                        crate::renderer::display_list_builder::build_display_list(root, 400.0, 300.0)
                            .commands.into_iter().filter_map(|cmd| match cmd {
                                crate::renderer::display_list::PaintCmd::Text {text, color, decoration, ..}
                                    if text.contains("Decorated headline") => Some((color, decoration.color)),
                                _ => None,
                            }).collect::<Vec<_>>()
                    };
                    let actual = paint(&doc.root);
                    assert!(!actual.is_empty());
                    assert_eq!(actual, paint(&reference.root), "hover={hovered}");
                    if footer.is_empty() && fixed_color {
                        assert_eq!(engine.layout_call_count(), 0, "unchanged underline color is paint-only");
                    }
                    if !fixed_color {
                        assert!(engine.layout_call_count() > 0, "cached underline color must refresh");
                    }
                }
            }
        }
    }

    #[test]
    fn mixed_inline_hover_layout_changes_keep_full_geometry_fallback() {
        for rule in ["font-size:24px", "width:100px", "display:flex", "line-height:2"] {
            let html = format!(r#"<style>body{{margin:0}}#row{{width:250px}}
                #row:hover{{{rule}}}</style><div id=row><span id=title>A wrapping headline with several words</span>
                <div id=footer>Block footer</div></div>"#);
            let mut doc = crate::parse_html(&html);
            let mut reference = crate::parse_html(&html);
            let mut engine = crate::layout::LayoutEngine::new();
            let mut full = crate::layout::LayoutEngine::new();
            engine.viewport_h = 300.0;
            full.viewport_h = 300.0;
            engine.layout(&mut doc, 400.0);
            full.layout(&mut reference, 400.0);
            for hovered in [true, false] {
                let point = if hovered { (10.0, 10.0) } else { (390.0, 290.0) };
                doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
                reference.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
                engine.reset_layout_call_count();
                engine.layout(&mut doc, 400.0);
                full.invalidate_cascade();
                full.layout(&mut reference, 400.0);
                assert!(engine.layout_call_count() > 0, "{rule}, hover={hovered}");
                for name in ["row", "title", "footer"] {
                    let actual = find_by_id(&doc.root, name).unwrap();
                    let expected = find_by_id(&reference.root, name).unwrap();
                    assert_eq!(actual.layout.border_rect, expected.layout.border_rect, "{rule}: {name}");
                    assert_eq!(actual.style.as_ref(), expected.style.as_ref(), "{rule}: {name}");
                }
            }
        }
    }

    #[test]
    fn rounded_shape_float_hover_still_reflows_adjacent_text() {
        let html = r#"<style>body{margin:0;width:200px}
            #shape{float:left;width:100px;height:100px;shape-outside:border-box}
            #shape:hover{border-radius:50px}#text{font:14px monospace;line-height:20px}
            </style><div id=shape></div><div id=text>One two three four five six seven
            eight nine ten eleven twelve thirteen fourteen fifteen sixteen.</div>"#;
        let mut doc = crate::parse_html(html);
        let mut engine = crate::layout::LayoutEngine::new();
        engine.viewport_h = 300.0;
        engine.layout(&mut doc, 400.0);
        engine.reset_layout_call_count();
        doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, (50.0, 50.0), 0);
        engine.layout(&mut doc, 400.0);
        assert!(engine.layout_call_count() > 0);
        let mut reference = crate::parse_html(html);
        let mut full = crate::layout::LayoutEngine::new();
        full.viewport_h = 300.0;
        full.layout(&mut reference, 400.0);
        reference.process_mouse_event(crate::dom::HtmlEventType::MouseMove, (50.0, 50.0), 0);
        full.invalidate_cascade();
        full.layout(&mut reference, 400.0);
        let actual = find_by_id(&doc.root, "text").unwrap();
        let expected = find_by_id(&reference.root, "text").unwrap();
        assert_eq!(actual.layout.border_rect, expected.layout.border_rect);
        assert_eq!(format!("{:?}", actual.layout.line_cache),
            format!("{:?}", expected.layout.line_cache));
    }

    #[test]
    fn inherited_current_color_hover_updates_background_border_and_pseudo_text() {
        let mut doc = crate::html::parse_html(
            r#"<style>
            body{margin:0}#row{width:120px;height:80px;color:#123456}
            #row:hover{color:#b02040}#row::before{content:"Generated";display:block}
            #row::after{content:"Trailing";display:block}
            #swatch{width:20px;height:20px;background:currentColor;border:2px solid currentColor}
            </style><div id=row><div id=swatch></div></div>"#,
        );
        let mut engine = crate::layout::LayoutEngine::new();
        engine.viewport_h = 300.0;
        engine.layout(&mut doc, 400.0);
        let rect = find_by_id(&doc.root, "swatch").unwrap().layout.border_rect;
        for (point, expected) in [
            ((10.0, 10.0), Color::rgb(176, 32, 64)),
            ((390.0, 290.0), Color::rgb(18, 52, 86)),
        ] {
            engine.reset_layout_call_count();
            doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
            engine.layout(&mut doc, 400.0);
            assert_eq!(engine.layout_call_count(), 0, "{point:?}");
            let swatch = find_by_id(&doc.root, "swatch").unwrap();
            assert_eq!(swatch.layout.border_rect, rect);
            assert_eq!(swatch.style.background.background_color, expected);
            assert_eq!(swatch.style.border.border_top_color, expected);
            let list =
                crate::renderer::display_list_builder::build_display_list(&doc.root, 400.0, 300.0);
            assert!(list.commands.iter().any(|cmd| matches!(cmd,
                crate::renderer::display_list::PaintCmd::FillRect {color, ..} if *color == expected)));
            assert!(list.commands.iter().any(|cmd| matches!(cmd,
                crate::renderer::display_list::PaintCmd::Border {colors, ..}
                    if colors.iter().all(|color| *color == expected))));
            assert!(list.commands.iter().any(|cmd| matches!(cmd,
                crate::renderer::display_list::PaintCmd::Text {text, color, ..}
                    if text.contains("Generated") && *color == expected)));
            assert!(list.commands.iter().any(|cmd| matches!(cmd,
                crate::renderer::display_list::PaintCmd::Text {text, color, ..}
                    if text.contains("Trailing") && *color == expected)));
        }
    }

    #[test]
    fn source_owned_generated_runs_refresh_paint_without_losing_metrics() {
        for pseudo in ["before", "after"] {
            let mut root = WebCore::new("div");
            let mut source = ComputedStyle::default();
            source.box_.display = Display::Block;
            source.text.color = Color::rgb(255, 0, 0);
            let root_style = std::sync::Arc::make_mut(&mut root.style);
            if pseudo == "before" {
                root_style.before_content = "Badge".into();
                root_style.before_style = Some(std::sync::Arc::new(source.clone()));
            } else {
                root_style.after_content = "Badge".into();
                root_style.after_style = Some(std::sync::Arc::new(source.clone()));
            }
            crate::css::cascade::build_pseudo_element_boxes(&mut root);
            for (offset, length, style) in [(0, 2, source.clone()), (2, 3, source.clone())] {
                root.children[0].layout.inline_runs.push(InlineRun {
                    text_offset: offset,
                    length,
                    style,
                    path: vec![0],
                    metrics: Some(InlineRunMetrics {
                        font_size: 16.0,
                        ascent: 12.0,
                        line_height: 20.0,
                        letter_spacing: 0.0, word_spacing: 0.0,
                    }),
                });
            }
            for color in [Color::rgb(0, 0, 255), Color::rgb(255, 0, 0)] {
                let root_style = std::sync::Arc::make_mut(&mut root.style);
                if pseudo == "before" {
                    root_style.before_content = "Badge".into();
                    root_style.before_style.as_mut().map(std::sync::Arc::make_mut).unwrap().text.color = color;
                } else {
                    root_style.after_content = "Badge".into();
                    root_style.after_style.as_mut().map(std::sync::Arc::make_mut).unwrap().text.color = color;
                }
                crate::css::cascade::build_pseudo_element_boxes(&mut root);
                let runs = &root.children[0].layout.inline_runs;
                assert_eq!(runs.len(), 2);
                assert_eq!(runs[0].style.text.color, color);
                assert_eq!(runs[1].style.text.color, color);
                for (index, run) in runs.iter().enumerate() {
                    assert_eq!(run.text_offset, if index == 0 { 0 } else { 2 });
                    assert_eq!(run.length, if index == 0 { 2 } else { 3 });
                    assert_eq!(run.path, vec![0]);
                    let metrics = run.metrics.unwrap();
                    assert_eq!(
                        (metrics.font_size, metrics.ascent, metrics.line_height),
                        (16.0, 12.0, 20.0)
                    );
                }
            }
        }
    }

    #[test]
    fn same_valued_local_generated_run_overrides_require_fresh_layout() {
        for pseudo in ["before", "after"] {
            for local_kind in 0..4 {
                let mut root = WebCore::new("div");
                let mut source = ComputedStyle::default();
                source.box_.display = Display::Block;
                source.text.color = Color::rgb(255, 0, 0);
                let mut local = ComputedStyle::default();
                crate::css::apply_property(&mut local, "color", "red");
                match local_kind {
                    1 => source.first_line_style = Some(std::sync::Arc::new(local.clone())),
                    2 => source.first_letter_style = Some(std::sync::Arc::new(local.clone())),
                    3 => crate::css::apply_property(&mut source, "color", "red"),
                    _ => {}
                }
                let root_style = std::sync::Arc::make_mut(&mut root.style);
                if pseudo == "before" {
                    root_style.before_content = "Badge".into();
                    root_style.before_style = Some(std::sync::Arc::new(source.clone()));
                } else {
                    root_style.after_content = "Badge".into();
                    root_style.after_style = Some(std::sync::Arc::new(source.clone()));
                }
                crate::css::cascade::build_pseudo_element_boxes(&mut root);
                let mut run_style = source.clone();
                if local_kind == 0 {
                    crate::css::apply_property(&mut run_style, "color", "red");
                }
                assert_eq!(run_style.text.color, source.text.color);
                root.children[0].layout.inline_runs.push(InlineRun {
                    text_offset: 0,
                    length: 5,
                    style: run_style,
                    path: vec![0],
                    metrics: Some(InlineRunMetrics {
                        font_size: 16.0,
                        ascent: 12.0,
                        line_height: 20.0,
                        letter_spacing: 0.0, word_spacing: 0.0,
                    }),
                });
                let root_style = std::sync::Arc::make_mut(&mut root.style);
                let source = if pseudo == "before" {
                    root_style.before_content = "Badge".into();
                    root_style.before_style.as_mut().map(std::sync::Arc::make_mut).unwrap()
                } else {
                    root_style.after_content = "Badge".into();
                    root_style.after_style.as_mut().map(std::sync::Arc::make_mut).unwrap()
                };
                source.text.color = Color::rgb(0, 0, 255);
                crate::css::cascade::build_pseudo_element_boxes(&mut root);
                let generated = &root.children[0];
                assert!(
                    generated.layout.inline_runs.is_empty(),
                    "::{pseudo} local_kind={local_kind} must rebuild ambiguous run styles"
                );
                assert!(generated.layout.layout_dirty);
                if local_kind == 1 {
                    assert_eq!(generated.style.first_line_style.as_deref(), Some(&local));
                } else if local_kind == 2 {
                    assert_eq!(generated.style.first_letter_style.as_deref(), Some(&local));
                }
            }
        }
    }

    #[test]
    fn generated_pseudo_content_and_font_hover_still_reflow() {
        for pseudo in ["before", "after"] {
            for change in ["content:\"Longer badge\"", "font-size:30px"] {
                let mut doc = crate::html::parse_html(&format!(
                    "<style>body{{margin:0}}#row{{width:200px;height:100px;color:red}}#row:hover{{color:blue}}#row::{pseudo}{{content:\"Badge\";display:block;font-size:16px}}#row:hover::{pseudo}{{{change}}}</style><div id=row></div>"
                ));
                let mut engine = crate::layout::LayoutEngine::new();
                engine.viewport_h = 300.0;
                engine.layout(&mut doc, 400.0);
                for (point, hovered) in [((10.0, 60.0), true), ((390.0, 290.0), false)] {
                    engine.reset_layout_call_count();
                    doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
                    engine.layout(&mut doc, 400.0);
                    assert!(
                        engine.layout_call_count() > 0,
                        "::{pseudo} {change} {point:?}"
                    );
                    let tag = format!("::{pseudo}");
                    let generated = find_box(&doc.root, &|node| node.tag == tag).unwrap();
                    let expected_text = if hovered && change.starts_with("content") {
                        "Longer badge"
                    } else {
                        "Badge"
                    };
                    assert_eq!(generated.text, expected_text);
                    let expected_font = if hovered && change.starts_with("font-size") {
                        30.0
                    } else {
                        16.0
                    };
                    assert_eq!(generated.style.font.font_size, CssLength::Px(expected_font));
                    assert!(!generated.layout.line_cache.is_empty());
                    let list = crate::renderer::display_list_builder::build_display_list(
                        &doc.root, 400.0, 300.0,
                    );
                    assert!(
                        list.commands.iter().any(|cmd| matches!(cmd,
                        crate::renderer::display_list::PaintCmd::Text {text, ..}
                            if text.contains(expected_text))),
                        "::{pseudo} {change}"
                    );
                }
            }
        }
    }

    #[test]
    fn container_style_query_classification_uses_function_tokens() {
        for (condition, expected) in [
            ("panel (min-width:150px)", false),
            ("style(color:blue)", true),
            ("panel (width > 150px) and STYLE(color:blue)", true),
            (r"not (st\79 le(color:blue))", true),
            (r"panel (width > 150px) or (\73 tyle(color:blue))", true),
            (r#"(unknown: "style(color:blue)")"#, false),
            ("(min-width:150px) /* style(color:blue) */", false),
        ] {
            for nested in [false, true] {
                let mut sheet = crate::css::Stylesheet::default();
                let mut rule = crate::css::CssRule::default();
                if nested {
                    rule.container_condition = "panel (min-width:150px)".into();
                    rule.nested_container_conditions.push(condition.into());
                } else {
                    rule.container_condition = condition.into();
                }
                sheet.rules.push(rule);
                assert_eq!(
                    crate::css::has_container_style_queries(&sheet),
                    expected,
                    "condition={condition:?} nested={nested}"
                );
            }
        }
    }

    #[test]
    fn size_only_container_queries_allow_color_hover_geometry_reuse() {
        let mut doc = crate::html::parse_html(
            r#"<style>
            body{margin:0}#row{width:120px;height:40px;color:red}#row:hover{color:blue}
            #outer{width:200px;height:100px;container-type:inline-size;container-name:panel}
            #target{width:20px;height:10px}
            @container panel (min-width:150px){#target{width:80px}}
            </style><div id=row>Message</div><div id=outer><div id=target></div></div>"#,
        );
        assert!(!crate::css::has_container_style_queries(&doc.stylesheet));
        let mut engine = crate::layout::LayoutEngine::new();
        engine.viewport_h = 300.0;
        engine.layout(&mut doc, 400.0);
        let rect = find_by_id(&doc.root, "target").unwrap().layout.border_rect;
        assert_eq!(
            find_by_id(&doc.root, "target")
                .unwrap()
                .layout
                .content_rect
                .w,
            80.0
        );
        for (point, expected) in [
            ((10.0, 30.0), Color::rgb(0, 0, 255)),
            ((390.0, 290.0), Color::rgb(255, 0, 0)),
        ] {
            engine.reset_layout_call_count();
            doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
            engine.layout(&mut doc, 400.0);
            assert_eq!(engine.layout_call_count(), 0, "{point:?}");
            let target = find_by_id(&doc.root, "target").unwrap();
            assert_eq!(target.layout.border_rect, rect);
            assert_eq!(find_by_id(&doc.root, "row").unwrap().style.text.color, expected);
            let list =
                crate::renderer::display_list_builder::build_display_list(&doc.root, 400.0, 300.0);
            assert!(list.commands.iter().any(|cmd| matches!(cmd,
                crate::renderer::display_list::PaintCmd::Text {text, color, ..}
                    if text.contains("Message") && *color == expected)));
        }
    }

    #[test]
    fn unrelated_container_paint_rules_do_not_veto_color_hover_reuse() {
        for rule in [
            "@container panel (min-width:150px){#target{background-color:green}}",
            "@container style(color:red){#unused{background-color:green}}",
        ] {
            let mut doc = crate::html::parse_html(&format!(
                "<style>body{{margin:0}}#row{{width:120px;height:40px;color:red}}#row:hover{{color:blue}}#outer{{width:200px;height:100px;container-type:inline-size;container-name:panel}}#target{{width:40px;height:20px}}{rule}</style><div id=row>Message</div><div id=outer><div id=target></div></div>"
            ));
            let mut engine = crate::layout::LayoutEngine::new();
            engine.viewport_h = 300.0;
            engine.layout(&mut doc, 400.0);
            let rect = find_by_id(&doc.root, "target").unwrap().layout.border_rect;
            let paint = find_by_id(&doc.root, "target")
                .unwrap()
                .style
                .background.background_color;
            for (point, expected) in [
                ((10.0, 30.0), Color::rgb(0, 0, 255)),
                ((390.0, 290.0), Color::rgb(255, 0, 0)),
            ] {
                engine.reset_layout_call_count();
                doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
                engine.layout(&mut doc, 400.0);
                assert_eq!(engine.layout_call_count(), 0, "{rule} {point:?}");
                assert!(!doc.has_dirty_layout());
                let target = find_by_id(&doc.root, "target").unwrap();
                assert_eq!(target.layout.border_rect, rect);
                assert_eq!(target.style.background.background_color, paint);
                let list = crate::renderer::display_list_builder::build_display_list(
                    &doc.root, 400.0, 300.0,
                );
                assert!(list.commands.iter().any(|cmd| matches!(cmd,
                    crate::renderer::display_list::PaintCmd::Text {text, color, ..}
                        if text.contains("Message") && *color == expected)));
            }
        }
    }

    #[test]
    fn retained_style_query_paint_chain_replays_on_hover_and_leave() {
        let mut doc = crate::html::parse_html(
            r#"<style>body{margin:0}
            #outer{width:200px;height:100px;color:red}#outer:hover{color:blue}
            #a,#b{width:40px;height:20px;background:transparent}
            @container style(color:blue){#a{background-color:blue}}
            @container style(background-color:blue){#b{background-color:red}}
            </style><div id=outer><div id=a><div id=b></div></div></div>"#,
        );
        let mut engine = crate::layout::LayoutEngine::new();
        engine.viewport_h = 300.0;
        engine.layout(&mut doc, 400.0);
        for (point, a_color, b_color) in [
            ((10.0, 60.0), Color::rgb(0, 0, 255), Color::rgb(255, 0, 0)),
            ((390.0, 290.0), Color::TRANSPARENT, Color::TRANSPARENT),
            ((10.0, 60.0), Color::rgb(0, 0, 255), Color::rgb(255, 0, 0)),
        ] {
            engine.reset_layout_call_count();
            doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
            engine.layout(&mut doc, 400.0);
            assert_eq!(engine.layout_call_count(), 0, "{point:?}");
            assert_eq!(
                find_by_id(&doc.root, "a").unwrap().style.background.background_color,
                a_color
            );
            assert_eq!(
                find_by_id(&doc.root, "b").unwrap().style.background.background_color,
                b_color
            );
            assert!(!doc.has_dirty_layout());
        }
    }

    #[test]
    fn retained_query_replay_restores_base_styles_before_geometry_fallback() {
        let mut doc = crate::html::parse_html(
            r#"<style>body{margin:0}
            #outer{width:200px;height:100px;color:red}#outer:hover{color:blue}
            #target{width:20px;height:30px;container-type:inline-size;container-name:inner}
            #leaf{width:40px;height:10px}
            @container style(color:blue){#target{width:80px}}
            @container inner (max-width:50px){#leaf{width:10px}}
            </style><div id=outer><div id=target><div id=leaf></div></div></div>"#,
        );
        let mut engine = crate::layout::LayoutEngine::new();
        engine.viewport_h = 300.0;
        engine.layout(&mut doc, 400.0);
        for (point, target_width, leaf_width) in [
            ((10.0, 60.0), 80.0, 40.0),
            ((390.0, 290.0), 20.0, 10.0),
            ((10.0, 60.0), 80.0, 40.0),
        ] {
            engine.reset_layout_call_count();
            doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
            engine.layout(&mut doc, 400.0);
            assert!(engine.layout_call_count() > 0, "{point:?}");
            assert_eq!(
                find_by_id(&doc.root, "target")
                    .unwrap()
                    .layout
                    .content_rect
                    .w,
                target_width
            );
            assert_eq!(
                find_by_id(&doc.root, "leaf").unwrap().layout.content_rect.w,
                leaf_width
            );
        }
    }

    #[test]
    fn size_only_query_hover_selectors_still_change_geometry() {
        let mut doc = crate::html::parse_html(
            r#"<style>body{margin:0}
            #outer{width:200px;height:100px;container-type:inline-size;color:red}
            #outer:hover{color:blue}#target{width:20px;height:10px}
            @container (min-width:150px){#outer:hover #target{width:80px}}
            </style><div id=outer><div id=target></div></div>"#,
        );
        assert!(!crate::css::has_container_style_queries(&doc.stylesheet));
        assert!(crate::css::container_rules_require_color_replay(
            &doc.stylesheet
        ));
        let mut engine = crate::layout::LayoutEngine::new();
        engine.viewport_h = 300.0;
        engine.layout(&mut doc, 400.0);
        for (point, expected) in [((10.0, 30.0), 80.0), ((390.0, 290.0), 20.0)] {
            engine.reset_layout_call_count();
            doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
            engine.layout(&mut doc, 400.0);
            assert!(engine.layout_call_count() > 0, "{point:?}");
            assert_eq!(
                find_by_id(&doc.root, "target")
                    .unwrap()
                    .layout
                    .content_rect
                    .w,
                expected,
                "{point:?}"
            );
        }
    }

    #[test]
    fn size_only_query_color_survives_inherited_hover_recascade() {
        for declaration in ["color:green", "color:green!important"] {
            let mut doc = crate::html::parse_html(&format!(
                "<style>body{{margin:0}}#outer{{width:200px;height:100px;container-type:inline-size;color:red}}#outer:hover{{color:blue}}@container (min-width:150px){{#target{{{declaration}}}}}</style><div id=outer><div id=target>Message</div></div>"
            ));
            assert!(crate::css::container_rules_require_color_replay(
                &doc.stylesheet
            ));
            let mut engine = crate::layout::LayoutEngine::new();
            engine.viewport_h = 300.0;
            engine.layout(&mut doc, 400.0);
            for point in [(10.0, 30.0), (390.0, 290.0)] {
                engine.reset_layout_call_count();
                doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
                engine.layout(&mut doc, 400.0);
                assert!(engine.layout_call_count() > 0, "{declaration} {point:?}");
                assert_eq!(
                    find_by_id(&doc.root, "target").unwrap().style.text.color,
                    Color::rgb(0, 128, 0),
                    "{declaration} {point:?}"
                );
            }
        }
    }

    #[test]
    fn container_paint_replay_guard_covers_shorthands_and_both_tiers() {
        for property in [
            "all",
            "color",
            "background",
            "background-color",
            "background-image",
            "background-size",
            "background-repeat",
            "background-position",
            "background-position-x",
            "background-position-y",
            "background-attachment",
            "background-origin",
            "background-clip",
            "background-blend-mode",
            "box-shadow",
            "z-index",
            "opacity",
            "cursor",
            "border",
            "border-color",
            "border-top",
            "border-right-color",
            "border-bottom-color",
            "border-left-color",
            "border-block",
            "border-inline",
            "border-block-color",
            "border-inline-color",
            "border-block-start-color",
            "border-inline-end-color",
            "outline",
            "outline-width",
            "outline-style",
            "outline-color",
            "outline-offset",
            "fill",
            "stroke",
            "text-decoration",
            "text-decoration-color",
            "accent-color",
        ] {
            for important in [false, true] {
                let mut sheet = crate::css::Stylesheet::default();
                let mut rule = crate::css::CssRule::default();
                rule.container_condition = "(min-width:150px)".into();
                let tier = if important {
                    &mut rule.important_declarations
                } else {
                    &mut rule.declarations
                };
                tier.insert(property.into(), "initial".into());
                sheet.rules.push(rule);
                assert!(
                    crate::css::container_rules_require_color_replay(&sheet),
                    "{property} important={important}"
                );
            }
        }
        for property in [
            "width",
            "height",
            "min-width",
            "max-height",
            "padding",
            "margin",
        ] {
            let mut sheet = crate::css::Stylesheet::default();
            let mut rule = crate::css::CssRule::default();
            rule.container_condition = "(min-width:150px)".into();
            rule.declarations.insert(property.into(), "20px".into());
            sheet.rules.push(rule);
            assert!(
                !crate::css::container_rules_require_color_replay(&sheet),
                "{property}"
            );
        }
    }

    #[test]
    fn inherited_color_hover_restores_container_background_and_border_paint() {
        for declaration in [
            "background-color:green",
            "background:green!important",
            "border-color:currentColor",
            "border:2px solid currentColor!important",
        ] {
            let border = declaration.starts_with("border");
            let mut doc = crate::html::parse_html(&format!(
                "<style>body{{margin:0}}#outer{{width:200px;height:100px;container-type:inline-size;color:red}}#outer:hover{{color:blue}}#target{{width:40px;height:20px;background:transparent;border:2px solid red}}@container (min-width:150px){{#target{{{declaration}}}}}</style><div id=outer><div id=target>Message</div></div>"
            ));
            assert!(crate::css::container_rules_require_color_replay(
                &doc.stylesheet
            ));
            let mut engine = crate::layout::LayoutEngine::new();
            engine.viewport_h = 300.0;
            engine.layout(&mut doc, 400.0);
            let rect = find_by_id(&doc.root, "target").unwrap().layout.border_rect;
            if border {
                let style = &find_by_id(&doc.root, "target").unwrap().style;
                assert_eq!(
                    style.border.border_top_color,
                    Color::rgb(255, 0, 0),
                    "initial {declaration}"
                );
                assert_eq!(
                    style.border.border_right_color,
                    Color::rgb(255, 0, 0),
                    "initial {declaration}"
                );
                assert_eq!(
                    style.border.border_bottom_color,
                    Color::rgb(255, 0, 0),
                    "initial {declaration}"
                );
                assert_eq!(
                    style.border.border_left_color,
                    Color::rgb(255, 0, 0),
                    "initial {declaration}"
                );
            } else {
                assert_eq!(
                    find_by_id(&doc.root, "target")
                        .unwrap()
                        .style
                        .background.background_color,
                    Color::rgb(0, 128, 0),
                    "initial {declaration}"
                );
            }
            for (point, expected_color) in [
                ((10.0, 40.0), Color::rgb(0, 0, 255)),
                ((390.0, 290.0), Color::rgb(255, 0, 0)),
            ] {
                engine.reset_layout_call_count();
                doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
                engine.layout(&mut doc, 400.0);
                if declaration == "background-color:green" {
                    assert_eq!(engine.layout_call_count(), 0, "{declaration} {point:?}");
                }
                let target = find_by_id(&doc.root, "target").unwrap();
                assert_eq!(target.layout.border_rect, rect, "{declaration}");
                assert_eq!(target.style.text.color, expected_color, "{declaration}");
                let list = crate::renderer::display_list_builder::build_display_list(
                    &doc.root, 400.0, 300.0,
                );
                if border {
                    assert_eq!(
                        target.style.border.border_top_color, expected_color,
                        "{declaration}"
                    );
                    assert_eq!(
                        target.style.border.border_right_color, expected_color,
                        "{declaration}"
                    );
                    assert_eq!(
                        target.style.border.border_bottom_color, expected_color,
                        "{declaration}"
                    );
                    assert_eq!(
                        target.style.border.border_left_color, expected_color,
                        "{declaration}"
                    );
                    assert!(
                        list.commands.iter().any(|cmd| matches!(cmd,
                        crate::renderer::display_list::PaintCmd::Border {colors, ..}
                            if colors.iter().all(|color| *color == expected_color))),
                        "{declaration}"
                    );
                } else {
                    assert_eq!(
                        target.style.background.background_color,
                        Color::rgb(0, 128, 0),
                        "{declaration}"
                    );
                    assert!(
                        list.commands.iter().any(|cmd| matches!(cmd,
                        crate::renderer::display_list::PaintCmd::FillRect {color, ..}
                            if *color == Color::rgb(0, 128, 0))),
                        "{declaration}"
                    );
                }
            }
        }
    }

    #[test]
    fn container_pseudo_paint_rules_keep_hover_replay_conservative() {
        let mut doc = crate::html::parse_html(
            r#"<style>body{margin:0}
            #outer{width:200px;height:100px;container-type:inline-size;color:red}
            #outer:hover{color:blue}#target{width:80px}
            #target::before{content:"Badge";display:block;width:40px;height:20px;background:green}
            @container (min-width:150px){#target::before{background-color:green}}
            </style><div id=outer><div id=target></div></div>"#,
        );
        assert!(crate::css::container_rules_require_color_replay(
            &doc.stylesheet
        ));
        // Query pseudo paint application is not implemented by the postpass;
        // this regression checks the conservative gate and authored paint.
        let mut engine = crate::layout::LayoutEngine::new();
        engine.viewport_h = 300.0;
        engine.layout(&mut doc, 400.0);
        let rect = find_by_id(&doc.root, "target").unwrap().layout.border_rect;
        for (point, expected_color) in [
            ((10.0, 40.0), Color::rgb(0, 0, 255)),
            ((390.0, 290.0), Color::rgb(255, 0, 0)),
        ] {
            engine.reset_layout_call_count();
            doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
            engine.layout(&mut doc, 400.0);
            assert!(engine.layout_call_count() > 0, "{point:?}");
            let target = find_by_id(&doc.root, "target").unwrap();
            assert_eq!(target.layout.border_rect, rect);
            let before = target.style.before_style.as_ref().unwrap();
            assert_eq!(before.background.background_color, Color::rgb(0, 128, 0));
            assert_eq!(before.text.color, expected_color);
            let pseudo = find_box(&doc.root, &|node| node.tag == "::before").unwrap();
            assert_eq!(pseudo.style.background.background_color, Color::rgb(0, 128, 0));
            let list =
                crate::renderer::display_list_builder::build_display_list(&doc.root, 400.0, 300.0);
            assert!(list.commands.iter().any(|cmd| matches!(cmd,
                crate::renderer::display_list::PaintCmd::FillRect {color, ..}
                    if *color == Color::rgb(0, 128, 0))));
        }
    }

    #[test]
    fn shadow_container_style_query_keeps_color_hover_conservative() {
        let mut doc = crate::html::parse_html(
            "<style>body{margin:0}#row{width:120px;height:40px;color:red}#row:hover{color:blue}</style><div id=row>Message</div><div id=host></div>",
        );
        let host = doc.get_element_by_id("host").unwrap();
        doc.attach_shadow(host, ShadowMode::Open);
        doc.set_shadow_inner_html(host,
            "<style>@container panel (min-width:1px){@container style(color:blue){.unused{width:80px}}}</style><span>Shadow</span>");
        let shadow = find_by_id(&doc.root, "host")
            .unwrap()
            .shadow_root
            .as_ref()
            .unwrap();
        assert!(crate::css::has_container_style_queries(&shadow.stylesheet));
        assert!(!crate::css::has_container_style_queries(&doc.stylesheet));
        let mut engine = crate::layout::LayoutEngine::new();
        engine.viewport_h = 300.0;
        engine.layout(&mut doc, 400.0);
        for (point, expected) in [
            ((10.0, 10.0), Color::rgb(0, 0, 255)),
            ((390.0, 290.0), Color::rgb(255, 0, 0)),
        ] {
            engine.reset_layout_call_count();
            doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
            engine.layout(&mut doc, 400.0);
            assert!(engine.layout_call_count() > 0, "{point:?}");
            assert_eq!(find_by_id(&doc.root, "row").unwrap().style.text.color, expected);
        }
    }

    #[test]
    fn color_dependent_container_style_queries_still_reflow() {
        for query in [
            "@container style(color:blue){#target{width:80px}}",
            "@container panel (min-width:150px) and style(color:blue){#target{width:80px}}",
            "@container panel (min-width:150px){@container style(color:blue){#target{width:80px}}}",
        ] {
            let mut doc = crate::html::parse_html(&format!(
                r#"<style>
                body{{margin:0}}#outer{{width:200px;height:100px;container-type:inline-size;container-name:panel;color:red}}
                #outer:hover{{color:blue}}#target{{width:20px;height:10px}}{query}
                </style><div id=outer><div id=target></div></div>"#
            ));
            let mut engine = crate::layout::LayoutEngine::new();
            engine.viewport_h = 300.0;
            engine.layout(&mut doc, 400.0);
            assert_eq!(
                find_by_id(&doc.root, "target")
                    .unwrap()
                    .layout
                    .content_rect
                    .w,
                20.0
            );
            for (point, expected) in [((10.0, 30.0), 80.0), ((390.0, 290.0), 20.0)] {
                engine.reset_layout_call_count();
                doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
                engine.layout(&mut doc, 400.0);
                assert!(engine.layout_call_count() > 0, "{query} at {point:?}");
                assert_eq!(
                    find_by_id(&doc.root, "target")
                        .unwrap()
                        .layout
                        .content_rect
                        .w,
                    expected,
                    "{query} at {point:?}"
                );
            }
        }
    }
}

fn find_by_id<'a>(node: &'a WebCore, id: &str) -> Option<&'a WebCore> {
    find_box(node, &|b| {
        b.attributes.get("id").map(|s| s == id).unwrap_or(false)
    })
}

// ── container-type / container-name parsing ───────────────────────────────────

#[test]
fn containment_formatting_context_keeps_descendant_margins_inside() {
    for containment in [
        "contain:layout",
        "contain:paint",
        "contain:content",
        "content-visibility:auto",
        "container-type:inline-size",
        "container-type:size",
    ] {
        let doc = parse_and_layout(
            &format!(
                "<style>body{{margin:0;padding:1px}}#box{{{containment};margin:10px 0}}#child{{height:20px;margin:40px 0 30px}}</style><div id=box><div id=child></div></div>"
            ),
            800.0,
        );
        let node = find_by_id(&doc.root, "box").unwrap();
        let child = find_by_id(&doc.root, "child").unwrap();
        assert_eq!(node.layout.collapsed_margin_top, 10.0, "{containment}");
        assert_eq!(node.layout.collapsed_margin_bottom, 10.0, "{containment}");
        assert!(
            (child.layout.border_rect.y - node.layout.content_rect.y - 40.0).abs() < 0.1,
            "{containment}"
        );
    }
}

#[test]
fn containment_formatting_context_encloses_floats_without_forcing_size_containment() {
    for containment in [
        "contain:layout",
        "contain:paint",
        "content-visibility:auto",
        "container-type:inline-size",
    ] {
        let doc = parse_and_layout(
            &format!(
                "<style>body{{margin:0}}#box{{{containment}}}#child{{float:left;width:50px;height:100px}}</style><div id=box><div id=child></div></div>"
            ),
            800.0,
        );
        let node = find_by_id(&doc.root, "box").unwrap();
        assert_eq!(node.layout.content_rect.h, 100.0, "{containment}");
        assert!(
            !node.style.box_.contain_size,
            "{containment} must not imply full size containment"
        );
    }
}

#[test]
fn containment_formatting_context_respects_box_eligibility() {
    for display in [
        Display::Inline,
        Display::RubyText,
        Display::TableRow,
        Display::TableRowGroup,
        Display::Contents,
        Display::None,
    ] {
        let mut style = ComputedStyle::default();
        style.box_.display = display;
        style.box_.contain_layout = true;
        assert!(
            !crate::layout::block::establishes_bfc(&style),
            "{display:?}"
        );
    }
    let mut style = ComputedStyle::default();
    style.box_.display = Display::TableCell;
    style.box_.contain_paint = true;
    assert!(crate::layout::block::establishes_bfc(&style));
}

#[test]
fn hiding_an_inline_box_does_not_split_its_anonymous_line() {
    let mut doc = crate::html::parse_html(
        "<style>body{margin:0;font:16px Arial}.box{display:inline-block;content-visibility:hidden;contain-intrinsic-size:80px 60px}#following{height:20px}</style><div id=first class=box></div><div id=middle class=box></div><div id=last class=box></div><div id=following></div>",
    );
    let mut engine = crate::layout::LayoutEngine::new();
    engine.layout(&mut doc, 800.0);
    let middle = doc.get_element_by_id("middle").unwrap();
    let expected_y = find_by_id(&doc.root, "following")
        .unwrap()
        .layout
        .border_rect
        .y;
    for _ in 0..3 {
        for display in ["none", "inline-block"] {
            doc.set_style_property(middle, "display", display);
            engine.layout(&mut doc, 800.0);
            let first = find_by_id(&doc.root, "first").unwrap();
            let last = find_by_id(&doc.root, "last").unwrap();
            assert_eq!(
                first.layout.border_rect.y, last.layout.border_rect.y,
                "{display}"
            );
            assert_eq!(
                find_by_id(&doc.root, "following")
                    .unwrap()
                    .layout
                    .border_rect
                    .y,
                expected_y,
                "{display}"
            );
            assert!(
                find_by_id(&doc.root, "middle").is_some(),
                "hidden DOM element must survive normalization"
            );
        }
    }
}

#[test]
fn contained_fixed_children_follow_atomic_inline_placement() {
    for containment in [
        "contain:layout",
        "contain:paint",
        "content-visibility:auto",
        "transform:translateX(0)",
    ] {
        let doc = parse_and_layout(
            &format!(
                "<style>body{{margin:24px}}.box{{display:inline-block;width:120px;height:80px;margin:10px;vertical-align:top;{containment}}}.wrapper{{position:relative}}.captured{{position:fixed;right:10px;bottom:15px;width:20px;height:20px}}#viewport{{position:fixed;left:5px;top:5px;width:10px;height:10px}}</style><div id=first class=box><div class=wrapper><div id=first-child class=captured></div></div></div><div id=second class=box><div class=wrapper><div id=second-child class=captured></div></div></div><div id=viewport></div>"
            ),
            800.0,
        );
        for (parent, child) in [("first", "first-child"), ("second", "second-child")] {
            let parent = find_by_id(&doc.root, parent).unwrap().layout.padding_rect;
            let child = find_by_id(&doc.root, child).unwrap().layout.border_rect;
            assert_eq!(child.x, parent.right() - 30.0, "{containment}");
            assert_eq!(child.y, parent.bottom() - 35.0, "{containment}");
        }
        let viewport = find_by_id(&doc.root, "viewport")
            .unwrap()
            .layout
            .border_rect;
        assert_eq!(
            (viewport.x, viewport.y),
            (5.0, 5.0),
            "viewport-fixed must not move"
        );
    }
}

#[test]
fn locally_contained_fixed_bottom_uses_final_padding_box() {
    for containment in ["contain:layout", "contain:paint", "content-visibility:auto"] {
        for wrapper in ["static", "relative"] {
            for height in ["height:80px", "height:auto"] {
                let doc = parse_and_layout(
                    &format!(
                        "<style>body{{margin:0}}#box{{{containment};margin:40px;width:120px;{height}}}#wrapper{{position:{wrapper}}}#child{{position:fixed;right:10px;bottom:15px;width:20px;height:20px}}</style><div id=box><div style='height:80px'></div><div id=wrapper><div id=child></div></div></div>"
                    ),
                    800.0,
                );
                let box_rect = find_by_id(&doc.root, "box").unwrap().layout.padding_rect;
                let child_rect = find_by_id(&doc.root, "child").unwrap().layout.border_rect;
                assert_eq!(
                    child_rect.x,
                    box_rect.right() - 30.0,
                    "{containment}/{wrapper}"
                );
                assert_eq!(
                    child_rect.y,
                    box_rect.bottom() - 35.0,
                    "{containment}/{wrapper}"
                );
            }
        }
    }
}

#[test]
fn content_visibility_auto_establishes_absolute_and_fixed_containing_blocks() {
    for position in ["absolute", "fixed"] {
        let doc = parse_and_layout(
            &format!(
                "<style>body{{margin:0}}#box{{content-visibility:auto;margin:40px;width:120px;height:80px}}#child{{position:{position};left:10px;top:15px;width:20px;height:20px}}</style><div id=box><div id=child></div></div>"
            ),
            800.0,
        );
        let box_rect = find_by_id(&doc.root, "box").unwrap().layout.padding_rect;
        let child_rect = find_by_id(&doc.root, "child").unwrap().layout.border_rect;
        assert_eq!(child_rect.x, box_rect.x + 10.0, "{position}");
        assert_eq!(child_rect.y, box_rect.y + 15.0, "{position}");
    }
}

#[test]
fn size_containment_ignored_boxes_keep_intrinsic_widths() {
    let engine = crate::layout::LayoutEngine::new();
    for tag in ["span", "table", "td"] {
        for containment in ["size", "inline-size"] {
            let markup = match tag {
                "span" => "<span id=box>UnbrokenContent</span>",
                "table" => "<table id=box><tr><td>UnbrokenContent</td></tr></table>",
                _ => "<table><tr><td id=box>UnbrokenContent</td></tr></table>",
            };
            let normal = parse_and_layout(markup, 800.0);
            let contained = parse_and_layout(
                &format!(
                    "<style>#box{{contain:{containment};contain-intrinsic-size:5px}}</style>{markup}"
                ),
                800.0,
            );
            let normal = find_by_id(&normal.root, "box").unwrap();
            let contained = find_by_id(&contained.root, "box").unwrap();
            assert_eq!(
                engine.min_content_width(contained, 16.0, 16.0),
                engine.min_content_width(normal, 16.0, 16.0),
                "{tag}/{containment} min-content"
            );
            assert_eq!(
                engine.max_content_width(contained, 16.0, 16.0),
                engine.max_content_width(normal, 16.0, 16.0),
                "{tag}/{containment} max-content"
            );
        }
    }
}

#[test]
fn content_visibility_ignored_boxes_keep_descendant_layout_and_paint() {
    for html in [
        "<span id=outer style='content-visibility:hidden'><a id=inner>Visible</a></span>",
        "<table id=outer style='content-visibility:hidden'><tr><td><a id=inner>Visible</a></td></tr></table>",
        "<table><tr id=outer style='content-visibility:hidden'><td><a id=inner>Visible</a></td></tr></table>",
        "<table><tr><td id=outer style='content-visibility:hidden'><a id=inner>Visible</a></td></tr></table>",
        "<div id=outer style='display:contents;content-visibility:hidden'><a id=inner>Visible</a></div>",
    ] {
        let doc = parse_and_layout(&format!("<style>body{{margin:0}}</style>{html}"), 800.0);
        let outer = find_by_id(&doc.root, "outer").unwrap();
        let inner = find_by_id(&doc.root, "inner").unwrap();
        assert!(!outer.skips_contents(), "{html}");
        assert_eq!(
            outer.style.box_.content_visibility,
            ContentVisibility::Hidden,
            "specified value stays intact"
        );
        assert!(
            inner.layout.border_rect.w > 0.0 && inner.layout.border_rect.h > 0.0,
            "{html}"
        );
        let pt = (
            inner.layout.border_rect.x + 1.0,
            inner.layout.border_rect.y + 1.0,
        );
        assert_eq!(
            crate::hit_test_box_at(&doc.root, pt, 0),
            inner.node_id,
            "{html}"
        );
        let list = crate::renderer::display_list_builder::build_display_list_full(
            &doc.root,
            800.0,
            600.0,
            0.0,
            0.0,
            0,
            0,
            &std::collections::HashSet::new(),
            "",
        );
        assert!(list.commands.iter().any(|cmd| matches!(cmd,
            crate::renderer::display_list::PaintCmd::Text { text, .. } if text.contains("Visible"))), "{html}");
    }
}

#[test]
fn ignored_content_visibility_does_not_block_scroll_into_view() {
    let doc = crate::html::parse_html(
        "<style>body{margin:0}</style><div style='height:500px'></div><span style='content-visibility:hidden'><a id=target>Visible target</a></span><div style='height:500px'></div>",
    );
    let mut frame = crate::frame::EngineFrame::new(doc, 800.0, 300.0);
    frame.update_frame();
    let target = frame.doc.get_element_by_id("target").unwrap();
    frame.doc.scroll_into_view(target);
    assert!(frame.doc.scroll_y > 0.0);
}

#[test]
fn content_visibility_applicability_distinguishes_atomic_and_blockified_inlines() {
    let mut node = WebCore::new("span");
    std::sync::Arc::make_mut(&mut node.style).box_.content_visibility = ContentVisibility::Hidden;
    assert!(!node.skips_contents());
    for tag in [
        "img", "input", "select", "textarea", "button", "progress", "meter", "svg", "video",
        "audio", "canvas", "iframe",
    ] {
        node.tag = tag.into();
        assert!(node.skips_contents(), "{tag}");
    }
    node.tag = "span".into();
    std::sync::Arc::make_mut(&mut node.style).box_.float = Float::Left;
    assert!(node.skips_contents());
    std::sync::Arc::make_mut(&mut node.style).box_.float = Float::None;
    std::sync::Arc::make_mut(&mut node.style).box_.position = Position::Absolute;
    assert!(node.skips_contents());
}

#[test]
fn layout_contained_inline_blocks_do_not_export_descendant_baselines() {
    for containment in [
        "contain:layout",
        "contain:content",
        "content-visibility:auto",
    ] {
        let doc = parse_and_layout(
            &format!(
                "<style>body{{margin:0;font:16px Arial}}.box{{display:inline-block;width:100px;height:80px;margin-bottom:7px}}#contained{{{containment}}}</style><div id=contained class=box><span>text</span></div><div id=empty class=box></div>"
            ),
            800.0,
        );
        let contained = find_by_id(&doc.root, "contained").unwrap();
        let empty = find_by_id(&doc.root, "empty").unwrap();
        assert_eq!(
            contained.layout.border_rect.y, empty.layout.border_rect.y,
            "{containment}"
        );
    }
}

#[test]
fn paint_and_size_containment_keep_inline_block_text_baselines() {
    for containment in ["paint", "size", "inline-size", "style"] {
        let doc = parse_and_layout(
            &format!(
                "<style>body{{margin:0;font:16px Arial}}.box{{display:inline-block;width:100px;height:80px;margin-bottom:7px}}#contained{{contain:{containment}}}</style><div id=contained class=box>text</div><div id=control class=box>text</div>"
            ),
            800.0,
        );
        assert_eq!(
            find_by_id(&doc.root, "contained")
                .unwrap()
                .layout
                .border_rect
                .y,
            find_by_id(&doc.root, "control")
                .unwrap()
                .layout
                .border_rect
                .y,
            "{containment}"
        );
    }
}

#[test]
fn skipped_inline_blocks_synthesize_baseline_at_bottom_margin_edge() {
    let doc = parse_and_layout(
        "<style>body{margin:0;font:16px Arial}.box{display:inline-block;content-visibility:hidden;margin:10px}#first{contain-intrinsic-size:100px 80px}#second{box-sizing:border-box;padding:10px;border:5px solid;contain-intrinsic-size:70px 50px}#following{height:20px}</style><div id=first class=box></div><div id=second class=box></div><div id=following></div>",
        800.0,
    );
    let first = find_by_id(&doc.root, "first").unwrap();
    let second = find_by_id(&doc.root, "second").unwrap();
    assert_eq!(first.layout.border_rect.h, second.layout.border_rect.h);
    assert_eq!(first.layout.border_rect.y, second.layout.border_rect.y);
    for node in [first, second] {
        assert_eq!(
            node.layout.baseline,
            node.layout.border_rect.bottom() + node.layout.resolved_margin_bottom
        );
    }
}

#[test]
fn hidden_content_sizes_honor_shared_min_max_constraints() {
    for (display, sizing, expected_w, expected_h) in [
        ("inline-block", "min-width:min-content", 80.0, 60.0),
        ("inline-block", "min-width:max-content", 80.0, 60.0),
        (
            "inline-block",
            "min-width:100px;min-height:80px",
            100.0,
            80.0,
        ),
        ("inline-block", "max-width:50px;max-height:40px", 50.0, 40.0),
        ("block", "max-width:50px;max-height:40px", 50.0, 40.0),
        (
            "inline-block",
            "min-width:100px;max-width:50px;min-height:80px;max-height:40px",
            100.0,
            80.0,
        ),
        (
            "inline-block",
            "box-sizing:border-box;padding:10px;border:5px solid;min-width:100px;max-width:50px;min-height:80px;max-height:40px",
            70.0,
            50.0,
        ),
        (
            "inline-block",
            "min-width:calc(50px + 60px);min-height:5em",
            110.0,
            80.0,
        ),
    ] {
        let doc = parse_and_layout(
            &format!(
                "<style>body{{margin:0;font-size:16px}}#box{{display:{display};content-visibility:hidden;contain-intrinsic-size:80px 60px;{sizing}}}</style><div id=box><div style='width:500px;height:500px'></div></div>"
            ),
            800.0,
        );
        let node = find_by_id(&doc.root, "box").unwrap();
        assert_eq!(
            node.layout.content_rect.w, expected_w,
            "{display}: {sizing}"
        );
        assert_eq!(
            node.layout.content_rect.h, expected_h,
            "{display}: {sizing}"
        );
    }
}

#[test]
fn hidden_content_percentage_limits_use_definite_containing_height() {
    for placement in [
        "display:inline-block",
        "display:inline-block;float:left",
        "display:block;float:right",
    ] {
        let doc = parse_and_layout(
            &format!(
                "<style>body{{margin:0}}#parent{{width:400px;height:200px}}#box{{{placement};content-visibility:hidden;contain-intrinsic-size:80px 60px;min-width:50%;min-height:50%}}</style><div id=parent><div id=box></div></div>"
            ),
            800.0,
        );
        let node = find_by_id(&doc.root, "box").unwrap();
        assert_eq!(node.layout.content_rect.w, 200.0, "{placement}");
        assert_eq!(node.layout.content_rect.h, 100.0, "{placement}");
    }
}

#[test]
fn width_minimum_wins_over_smaller_maximum_across_formatting_contexts() {
    for display in [
        "block",
        "inline-block",
        "flex",
        "inline-flex",
        "grid",
        "inline-grid",
    ] {
        let doc = parse_and_layout(
            &format!(
                "<style>body{{margin:0}}#box{{display:{display};width:200px;min-width:100px;max-width:50px}}</style><div id=box>Text</div>"
            ),
            800.0,
        );
        assert_eq!(
            find_by_id(&doc.root, "box").unwrap().layout.content_rect.w,
            100.0,
            "{display}"
        );
    }
}

#[test]
fn boxless_dom_children_preserve_a_single_text_row() {
    let doc = parse_and_layout(
        "<style>body{margin:0;font:16px Arial}#hidden{display:none}#following{height:20px}</style><span id=first>First</span><div id=hidden>Hidden block</div><span id=last>Last</span><div id=following>Next block</div>",
        800.0,
    );
    let first = find_by_id(&doc.root, "first").unwrap();
    let last = find_by_id(&doc.root, "last").unwrap();
    let following = find_by_id(&doc.root, "following").unwrap();
    assert!((first.layout.border_rect.y - last.layout.border_rect.y).abs() < 0.1);
    assert!(following.layout.border_rect.y < first.layout.border_rect.y + 30.0);
    assert_eq!(
        find_by_id(&doc.root, "hidden").unwrap().style.box_.display,
        Display::None
    );
}

#[test]
fn container_type_inline_size_parsed() {
    let doc = parse_and_layout(
        r#"<html><body>
          <div id="c" style="container-type: inline-size; width: 300px">hello</div>
        </body></html>"#,
        800.0,
    );
    let c = find_by_id(&doc.root, "c").expect("c");
    assert_eq!(c.style.container_type, ContainerType::InlineSize);
}

#[test]
fn container_type_size_parsed() {
    let doc = parse_and_layout(
        r#"<html><body>
          <div id="c" style="container-type: size; width: 300px; height: 200px">hello</div>
        </body></html>"#,
        800.0,
    );
    let c = find_by_id(&doc.root, "c").expect("c");
    assert_eq!(c.style.container_type, ContainerType::Size);
}

#[test]
fn container_name_parsed() {
    let doc = parse_and_layout(
        r#"<html><body>
          <div id="c" style="container-type: inline-size; container-name: sidebar; width: 200px">x</div>
        </body></html>"#,
        800.0,
    );
    let c = find_by_id(&doc.root, "c").expect("c");
    assert_eq!(c.style.container_name, "sidebar");
}

#[test]
fn container_shorthand_parsed() {
    let doc = parse_and_layout(
        r#"<html><body>
          <div id="c" style="container: mybox / inline-size; width: 200px">x</div>
        </body></html>"#,
        800.0,
    );
    let c = find_by_id(&doc.root, "c").expect("c");
    assert_eq!(c.style.container_name, "mybox");
    assert_eq!(c.style.container_type, ContainerType::InlineSize);
}

// ── @container rule parsing ───────────────────────────────────────────────────

#[test]
fn container_rule_parsed_in_stylesheet() {
    use crate::css::Stylesheet;
    let mut ss = Stylesheet::default();
    ss.parse_and_add(
        r#"
        .card { container-type: inline-size; }
        @container (min-width: 300px) {
            .inner { font-size: 20px; }
        }
    "#,
    );
    let has_container_rule = ss.rules.iter().any(|r| !r.container_condition.is_empty());
    assert!(
        has_container_rule,
        "stylesheet should have at least one @container rule"
    );
}

#[test]
fn named_container_rule_parsed() {
    use crate::css::Stylesheet;
    let mut ss = Stylesheet::default();
    ss.parse_and_add(
        r#"
        @container sidebar (min-width: 200px) {
            .item { color: red; }
        }
    "#,
    );
    let rule = ss
        .rules
        .iter()
        .find(|r| !r.container_condition.is_empty())
        .expect("rule");
    assert_eq!(rule.container_name, "sidebar");
    assert!(rule.container_condition.contains("min-width"));
}

// ── evaluate_container ────────────────────────────────────────────────────────

#[test]
fn evaluate_container_min_width() {
    use crate::css::evaluate_container;
    assert!(evaluate_container("(min-width: 300px)", 400.0, 200.0));
    assert!(!evaluate_container("(min-width: 300px)", 200.0, 200.0));
    assert!(evaluate_container("(min-width: 300px)", 300.0, 200.0)); // equal = true
}

#[test]
fn evaluate_container_max_width() {
    use crate::css::evaluate_container;
    assert!(evaluate_container("(max-width: 500px)", 400.0, 200.0));
    assert!(!evaluate_container("(max-width: 500px)", 600.0, 200.0));
}

#[test]
fn evaluate_container_range_syntax() {
    use crate::css::evaluate_container;
    assert!(evaluate_container("(width > 200px)", 300.0, 100.0));
    assert!(!evaluate_container("(width > 200px)", 100.0, 100.0));
    assert!(evaluate_container("(width >= 300px)", 300.0, 100.0));
    assert!(evaluate_container("(width < 400px)", 300.0, 100.0));
    assert!(!evaluate_container("(width < 400px)", 500.0, 100.0));
}

#[test]
fn evaluate_container_and_combinator() {
    use crate::css::evaluate_container;
    assert!(evaluate_container(
        "(min-width: 200px) and (max-width: 600px)",
        400.0,
        100.0
    ));
    assert!(!evaluate_container(
        "(min-width: 200px) and (max-width: 600px)",
        100.0,
        100.0
    ));
    assert!(!evaluate_container(
        "(min-width: 200px) and (max-width: 600px)",
        700.0,
        100.0
    ));
}

#[test]
fn container_orientation_and_aspect_ratio_require_matching_size() {
    use crate::css::evaluate_container;
    assert!(evaluate_container("(orientation: landscape)", 300.0, 200.0));
    assert!(!evaluate_container("(orientation: portrait)", 300.0, 200.0));
    assert!(evaluate_container("(orientation: portrait)", 200.0, 200.0));
    assert!(evaluate_container("(aspect-ratio: 3 / 2)", 300.0, 200.0));
    assert!(evaluate_container("(min-aspect-ratio: 4/3)", 300.0, 200.0));
    assert!(!evaluate_container("(max-aspect-ratio: 4/3)", 300.0, 200.0));
    assert!(evaluate_container("(1 < aspect-ratio < 2)", 300.0, 200.0));
    assert!(!evaluate_container("(aspect-ratio > 2)", 300.0, 200.0));
    assert!(!evaluate_container("(unknown-feature: yes)", 300.0, 200.0));
    assert!(!crate::css::evaluate_container_for_type(
        "(orientation: landscape)",
        300.0,
        200.0,
        crate::types::ContainerType::InlineSize,
    ));
}

#[test]
fn zero_height_container_aspect_ratio_uses_ratio_comparison() {
    use crate::css::evaluate_container;

    assert!(evaluate_container("(min-aspect-ratio: 2/1)", 100.0, 0.0));
    assert!(!evaluate_container("(max-aspect-ratio: 2/1)", 100.0, 0.0));
    assert!(evaluate_container("(aspect-ratio: 1/0)", 100.0, 0.0));
    assert!(evaluate_container("(aspect-ratio >= 1/0)", 100.0, 0.0));
    assert!(!evaluate_container("(aspect-ratio > 1/0)", 100.0, 0.0));

    assert!(!evaluate_container("(aspect-ratio: 1/1)", 0.0, 0.0));
    assert!(!evaluate_container("(aspect-ratio: 0/0)", 0.0, 0.0));
    assert!(!evaluate_container("(min-aspect-ratio: 0/0)", 100.0, 0.0));
}

#[test]
fn zero_height_size_container_applies_aspect_ratio_rule() {
    let doc = parse_and_layout(
        r#"<html><head><style>
          .outer { container-type: size; width: 100px; height: 0; }
          .target { color: red; }
          @container (min-aspect-ratio: 2/1) { .target { color: green; } }
        </style></head><body><div class="outer"><span id="target" class="target">x</span></div></body></html>"#,
        800.0,
    );
    assert_eq!(
        find_by_id(&doc.root, "target").unwrap().style.text.color,
        Color::rgb(0, 128, 0)
    );
}

#[test]
fn name_only_container_query_selects_named_ancestor() {
    let doc = parse_and_layout(
        r#"<html><head><style>
          .outer { container-name: card; }
          .target { color: red; }
          @container card { .target { color: green; } }
        </style></head><body><div class="outer"><div id="target" class="target">x</div></div></body></html>"#,
        800.0,
    );
    assert_eq!(
        find_by_id(&doc.root, "target").unwrap().style.text.color,
        Color::rgb(0, 128, 0)
    );
}

#[test]
fn orientation_query_skips_inline_size_container_but_style_query_uses_it() {
    let doc = parse_and_layout(
        r#"<html><head><style>
          .outer { container-type: size; width: 300px; height: 200px; }
          .inner { container-type: inline-size; width: 100px; --aspect-ratio: wide; }
          .target { color: red; background-color: white; }
          @container (orientation: portrait) { .target { color: blue; } }
          @container (orientation: landscape) { .target { color: green; } }
          @container style(--aspect-ratio: wide) {
            .target { background-color: blue; }
          }
        </style></head><body><div class="outer"><div class="inner"><div id="target" class="target">x</div></div></div></body></html>"#,
        800.0,
    );
    let target = find_by_id(&doc.root, "target").unwrap();
    assert_eq!(target.style.text.color, Color::rgb(0, 128, 0));
    assert_eq!(target.style.background.background_color, Color::rgb(0, 0, 255));
}

// ── Layout effect of @container rules ─────────────────────────────────────────

#[test]
fn container_query_candidates_keep_stylesheet_source_order() {
    let doc = parse_and_layout(
        r#"<html><head><style>
          .outer { container-type: inline-size; width: 400px; }
          @container (min-width: 300px) {
            .earlier { color: red; }
            .later { color: blue; }
          }
        </style></head><body>
          <div class="outer"><div id="target" class="later earlier">text</div></div>
        </body></html>"#,
        800.0,
    );
    let target = find_by_id(&doc.root, "target").expect("target");
    assert_eq!(
        (
            target.style.text.color.r,
            target.style.text.color.g,
            target.style.text.color.b
        ),
        (0, 0, 255)
    );
}

#[test]
fn container_query_preserves_nested_and_ancestor_type_positions() {
    let doc = parse_and_layout(
        r#"<html><head><style>
          .outer { container-type: inline-size; width: 400px; }
          @container (min-width: 300px) {
            .group:nth-of-type(2) span:is(:nth-of-type(2)) { color: red; }
          }
        </style></head><body><div class="outer">
          <div class="group"><span id="first-group">first</span></div>
          <div class="group">
            <span id="first-child">first</span>
            <em>other type</em>
            <span id="target">second</span>
          </div>
        </div></body></html>"#,
        800.0,
    );
    assert_eq!(
        find_by_id(&doc.root, "target").unwrap().style.text.color,
        Color::rgb(255, 0, 0)
    );
    assert_ne!(
        find_by_id(&doc.root, "first-child").unwrap().style.text.color,
        Color::rgb(255, 0, 0)
    );
    assert_ne!(
        find_by_id(&doc.root, "first-group").unwrap().style.text.color,
        Color::rgb(255, 0, 0)
    );
}

#[test]
fn container_query_applies_style_when_wide() {
    // Container is 400px wide; rule fires at min-width: 300px → font-size: 24px
    let doc = parse_and_layout(
        r#"<html><head><style>
          .outer { container-type: inline-size; width: 400px; }
          @container (min-width: 300px) {
            .inner { font-size: 24px; }
          }
        </style></head><body style="margin:0">
          <div class="outer">
            <div id="inner" class="inner">text</div>
          </div>
        </body></html>"#,
        800.0,
    );
    let inner = find_by_id(&doc.root, "inner").expect("inner");
    // font_size is stored as CssLength; we check font_size_px resolves to ~24px
    let font_px = inner.style.font.font_size.resolve(16.0, 0.0, 16.0);
    assert!(
        (font_px - 24.0).abs() < 1.0,
        "font-size should be 24px when container is wide, got {}",
        font_px
    );
}

#[test]
fn container_query_does_not_apply_when_narrow() {
    // Container is 200px wide; rule fires at min-width: 300px → should NOT apply
    let doc = parse_and_layout(
        r#"<html><head><style>
          .outer { container-type: inline-size; width: 200px; }
          @container (min-width: 300px) {
            .inner { font-size: 32px; }
          }
        </style></head><body style="margin:0">
          <div class="outer">
            <div id="inner" class="inner">text</div>
          </div>
        </body></html>"#,
        800.0,
    );
    let inner = find_by_id(&doc.root, "inner").expect("inner");
    let font_px = inner.style.font.font_size.resolve(16.0, 0.0, 16.0);
    // Default font-size is 16px; should NOT be 32px
    assert!(
        (font_px - 32.0).abs() > 1.0,
        "font-size should NOT be 32px when container is narrow, got {}",
        font_px
    );
}

#[test]
fn container_query_width_changes_box_size() {
    // Container is 500px; @container rule sets inner width: 200px when >= 400px.
    let doc = parse_and_layout(
        r#"<html><head><style>
          .outer { container-type: inline-size; width: 500px; }
          @container (min-width: 400px) {
            .inner { width: 200px; }
          }
        </style></head><body style="margin:0">
          <div class="outer">
            <div id="inner" class="inner">x</div>
          </div>
        </body></html>"#,
        800.0,
    );
    let inner = find_by_id(&doc.root, "inner").expect("inner");
    assert!(
        (inner.layout.border_rect.w - 200.0).abs() < 2.0,
        "inner width should be 200px, got {}",
        inner.layout.border_rect.w
    );
}

#[test]
fn container_queries_rerun_until_dependent_container_sizes_settle() {
    let doc = parse_and_layout(
        r#"<html><head><style>
          .outer { container-type: inline-size; width: 200px; }
          .middle { container-type: inline-size; width: 100px; }
          .target { width: 20px; }
          @container (min-width: 150px) {
            .middle { width: 300px; }
          }
          @container (min-width: 250px) {
            .target { width: 120px; }
          }
        </style></head><body style="margin:0">
          <div class="outer">
            <div class="middle">
              <div id="target" class="target">x</div>
            </div>
          </div>
        </body></html>"#,
        800.0,
    );
    let target = find_by_id(&doc.root, "target").expect("target");
    assert!(
        (target.layout.border_rect.w - 120.0).abs() < 1.0,
        "second-pass container query should see the resized middle container, got {}",
        target.layout.border_rect.w
    );
}

#[test]
fn unchanged_container_query_matches_do_not_request_another_layout() {
    let mut doc = parse_and_layout(
        r#"<html><head><style>
          .outer { container-type: inline-size; width: 200px; }
          @container (min-width: 150px) { .target { color: red; } }
        </style></head><body><div class="outer"><div class="target">x</div></div></body></html>"#,
        800.0,
    );
    let mut applied_rules = std::collections::HashMap::new();
    let apply = |doc: &mut crate::types::Document,
                 applied_rules: &mut std::collections::HashMap<
        u32,
        crate::css::container::AppliedContainerStyle,
    >| {
        crate::css::apply_container_cascade_tree_with_state(
            &mut doc.root,
            &doc.stylesheet,
            &[],
            &[],
            0,
            1,
            0,
            1,
            16.0,
            800.0,
            600.0,
            0,
            false,
            applied_rules,
        )
    };
    assert!(!apply(&mut doc, &mut applied_rules));
    assert!(!apply(&mut doc, &mut applied_rules));
}

#[test]
fn container_query_rule_removal_restores_the_pre_query_style() {
    let mut doc = parse_and_layout(
        r#"<html><head><style>
          .outer { container-type: inline-size; width: 250px; }
          .target { color: blue; }
          @container (min-width: 200px) { .target { color: red; } }
        </style></head><body><div id="outer" class="outer"><div id="target" class="target">x</div></div></body></html>"#,
        800.0,
    );
    let outer_id = find_by_id(&doc.root, "outer").unwrap().node_id;
    let target_id = find_by_id(&doc.root, "target").unwrap().node_id;
    let target = doc.get_box_by_id_mut(target_id).unwrap();
    crate::css::apply_property(std::sync::Arc::make_mut(&mut target.style), "color", "blue");
    let mut applied_rules = std::collections::HashMap::new();
    let mut apply = |doc: &mut crate::types::Document| {
        crate::css::apply_container_cascade_tree_with_state(
            &mut doc.root,
            &doc.stylesheet,
            &[],
            &[],
            0,
            1,
            0,
            1,
            16.0,
            800.0,
            600.0,
            0,
            false,
            &mut applied_rules,
        )
    };
    assert!(apply(&mut doc));
    assert_eq!(doc.get_node(target_id).unwrap().style.text.color.r, 255);
    doc.get_box_by_id_mut(outer_id)
        .unwrap()
        .layout
        .content_rect
        .w = 100.0;
    assert!(apply(&mut doc));
    assert_eq!(doc.get_node(target_id).unwrap().style.text.color.b, 255);
    assert!(!apply(&mut doc));
}

#[test]
fn changed_container_rule_set_with_same_style_is_a_no_op() {
    let mut doc = parse_and_layout(
        r#"<html><head><style>
          .outer { container-type: inline-size; width: 250px; }
          .target { color: blue; }
          @container (min-width: 150px) { .target { color: red; } }
          @container (min-width: 200px) { .target { color: red; } }
        </style></head><body><div id="outer" class="outer"><div id="target" class="target">x</div></div></body></html>"#,
        800.0,
    );
    let outer_id = find_by_id(&doc.root, "outer").unwrap().node_id;
    let target_id = find_by_id(&doc.root, "target").unwrap().node_id;
    let mut applied_rules = std::collections::HashMap::new();
    let mut apply = |doc: &mut crate::types::Document| {
        crate::css::apply_container_cascade_tree_with_state(
            &mut doc.root,
            &doc.stylesheet,
            &[],
            &[],
            0,
            1,
            0,
            1,
            16.0,
            800.0,
            600.0,
            0,
            false,
            &mut applied_rules,
        )
    };
    assert!(!apply(&mut doc));
    doc.get_box_by_id_mut(outer_id)
        .unwrap()
        .layout
        .content_rect
        .w = 175.0;
    assert!(!apply(&mut doc));
    assert_eq!(doc.get_node(target_id).unwrap().style.text.color.r, 255);
}

#[test]
fn inline_size_container_does_not_answer_height_queries() {
    let doc = parse_and_layout(
        r#"<html><head><style>
          .outer { container-type: inline-size; width: 300px; height: 400px; }
          @container (min-height: 300px) {
            .inner { background: red; }
          }
          @container (min-width: 200px) {
            .inner { color: blue; }
          }
        </style></head><body style="margin:0">
          <div class="outer">
            <div id="inner" class="inner">x</div>
          </div>
        </body></html>"#,
        800.0,
    );
    let inner = find_by_id(&doc.root, "inner").expect("inner");
    assert_eq!(
        inner.style.text.color.b, 255,
        "inline-size container should still answer inline/width queries"
    );
    assert_eq!(
        inner.style.background.background_color.a, 0,
        "inline-size container must not answer block/height queries"
    );
}

#[test]
fn unsupported_container_style_queries_fail_closed() {
    let html = r#"
        <style>
          .outer { container-type: size; width: 300px; height: 200px; }
          .target { color: red; }
          @container style(color: red) {
            .target { color: green; }
          }
        </style>
        <div class="outer"><div id="target" class="target">x</div></div>
    "#;
    let doc = parse_and_layout(html, 800.0);
    let target = find_by_id(&doc.root, "target").expect("target");

    assert_eq!(
        target.style.text.color,
        Color::rgb(255, 0, 0),
        "unsupported style queries must not fail open and apply inner rules"
    );
}

#[test]
fn container_style_query_matches_computed_container_style() {
    let html = r#"
        <style>
          .outer { container-type: size; width: 300px; height: 200px; display: block; }
          .target { color: red; }
          @container style(display: block) {
            .target { color: green; }
          }
        </style>
        <div class="outer"><div id="target" class="target">x</div></div>
    "#;
    let doc = parse_and_layout(html, 800.0);
    let target = find_by_id(&doc.root, "target").expect("target");

    assert_eq!(target.style.text.color, Color::rgb(0, 128, 0));
}

#[test]
fn container_style_query_can_be_combined_with_size_conditions() {
    let html = r#"
        <style>
          .outer {
            container-type: size;
            width: 300px;
            height: 200px;
            background-color: rgb(1, 2, 3);
          }
          .target { color: red; }
          @container (min-width: 250px) and style(background-color: rgb(1, 2, 3)) {
            .target { color: green; }
          }
        </style>
        <div class="outer"><div id="target" class="target">x</div></div>
    "#;
    let doc = parse_and_layout(html, 800.0);
    let target = find_by_id(&doc.root, "target").expect("target");

    assert_eq!(target.style.text.color, Color::rgb(0, 128, 0));
}

#[test]
fn container_style_query_matches_color_values() {
    let html = r#"
        <style>
          .outer { container-type: size; width: 300px; height: 200px; color: rgb(255, 0, 0); }
          .target { color: red; }
          @container style(color: rgb(255, 0, 0)) {
            .target { color: green; }
          }
        </style>
        <div class="outer"><div id="target" class="target">x</div></div>
    "#;
    let doc = parse_and_layout(html, 800.0);
    let target = find_by_id(&doc.root, "target").expect("target");

    assert_eq!(target.style.text.color, Color::rgb(0, 128, 0));
}

#[test]
fn column_fill_style_queries_distinguish_balance_all_from_auto_and_initial() {
    for actual in ["balance", "balance-all", "auto"] {
        for wanted in ["balance", "balance-all", "auto"] {
            let doc = parse_and_layout(&format!(r#"<style>
                #scope{{container-name:panel;column-fill:{actual}}}
                #equal,#boolean{{color:red}}
                @container panel style(column-fill:{wanted}){{#equal{{color:green}}}}
                @container panel style(column-fill){{#boolean{{color:green}}}}
                </style><div id=scope><span id=equal>x</span><span id=boolean>x</span></div>"#), 400.0);
            for (id, matches) in [("equal", actual == wanted), ("boolean", actual != "balance")] {
                let target = find_by_id(&doc.root, id).unwrap();
                assert_eq!(target.style.text.color, if matches { Color::rgb(0, 128, 0) } else { Color::rgb(255, 0, 0) },
                    "{id}: actual={actual}, wanted={wanted}");
            }
        }
    }
}

#[test]
fn style_query_uses_nearest_normal_container_and_preserves_custom_property_case() {
    let doc = parse_and_layout(
        r#"<html><head><style>
          .outer { --Theme: Warm; }
          .target { color: red; }
          @container style(--Theme: Warm) { .target { color: green; } }
          @container style(--Theme: warm) { .target { color: blue; } }
          @container style(--theme: Warm) { .target { color: blue; } }
        </style></head><body><div class="outer"><div id="target" class="target">x</div></div></body></html>"#,
        800.0,
    );
    assert_eq!(
        find_by_id(&doc.root, "target").unwrap().style.text.color,
        Color::rgb(0, 128, 0)
    );
}

#[test]
fn size_query_skips_normal_and_incompatible_inline_size_containers() {
    let doc = parse_and_layout(
        r#"<html><head><style>
          .outer { container-type: size; width: 300px; height: 300px; }
          .middle { container-type: inline-size; width: 100px; }
          .target { color: red; }
          @container (min-height: 250px) { .target { color: green; } }
        </style></head><body><div class="outer"><div class="middle"><div class="plain"><div id="target" class="target">x</div></div></div></div></body></html>"#,
        800.0,
    );
    assert_eq!(
        find_by_id(&doc.root, "target").unwrap().style.text.color,
        Color::rgb(0, 128, 0)
    );
}

#[test]
fn comma_container_alternative_retains_style_query_context() {
    let doc = parse_and_layout(
        r#"<html><head><style>
          .outer { --mode: live; }
          .target { color: red; }
          @container (min-width: 200px), style(--mode: live) {
            .target { color: green; }
          }
        </style></head><body><div class="outer"><div id="target" class="target">x</div></div></body></html>"#,
        800.0,
    );
    assert_eq!(
        find_by_id(&doc.root, "target").unwrap().style.text.color,
        Color::rgb(0, 128, 0)
    );
}

#[test]
fn comma_container_alternatives_select_their_own_named_ancestors() {
    let doc = parse_and_layout(
        r#"<html><head><style>
          .outer { container: card / size; width: 100px; height: 100px; }
          .inner { container-name: theme; --mode: dark; }
          .target { color: red; }
          @container card (min-width: 200px), theme style(--mode: dark) {
            .target { color: green; }
          }
        </style></head><body><div class="outer"><div class="inner"><div id="target" class="target">x</div></div></div></body></html>"#,
        800.0,
    );
    assert_eq!(
        find_by_id(&doc.root, "target").unwrap().style.text.color,
        Color::rgb(0, 128, 0)
    );
}

#[test]
fn nested_container_queries_keep_both_named_conditions() {
    for (mode, expected) in [
        ("dark", Color::rgb(0, 128, 0)),
        ("light", Color::rgb(255, 0, 0)),
    ] {
        let html = format!(
            r#"<html><head><style>
              .outer {{ container: card / size; width: 300px; height: 100px; }}
              .inner {{ container-name: theme; --mode: {mode}; }}
              .target {{ color: red; }}
              @container card (min-width: 200px) {{
                @container theme style(--mode: dark) {{
                  .target {{ color: green; }}
                }}
              }}
            </style></head><body><div class="outer"><div class="inner"><div id="target" class="target">x</div></div></div></body></html>"#
        );
        let doc = parse_and_layout(&html, 800.0);
        assert_eq!(
            find_by_id(&doc.root, "target").unwrap().style.text.color,
            expected,
            "mode={mode}"
        );
    }
}

#[test]
fn nested_container_queries_and_their_comma_alternatives() {
    let doc = parse_and_layout(
        r#"<html><head><style>
          .outer { container: card / size; width: 100px; height: 100px; }
          .inner { container-name: theme; --mode: dark; }
          .target { color: red; }
          @container card (min-width: 200px), theme style(--mode: dark) {
            @container card (min-height: 200px) { .target { color: green; } }
          }
        </style></head><body><div class="outer"><div class="inner"><div id="target" class="target">x</div></div></div></body></html>"#,
        800.0,
    );
    assert_eq!(
        find_by_id(&doc.root, "target").unwrap().style.text.color,
        Color::rgb(255, 0, 0)
    );
}

#[test]
fn boolean_custom_property_style_query_uses_computed_presence() {
    let doc = parse_and_layout(
        r#"<html><head><style>
          .outer { --enabled: yes; }
          .target { color: red; }
          @container style(--enabled) { .target { color: green; } }
        </style></head><body><div class="outer"><div id="target" class="target">x</div></div></body></html>"#,
        800.0,
    );
    assert_eq!(
        find_by_id(&doc.root, "target").unwrap().style.text.color,
        Color::rgb(0, 128, 0)
    );
}

#[test]
fn container_style_query_combines_parenthesized_features() {
    for (mode, enabled, expected) in [
        ("dark", "yes", Color::rgb(0, 128, 0)),
        ("light", "yes", Color::rgb(255, 0, 0)),
        ("dark", "no", Color::rgb(255, 0, 0)),
    ] {
        let html = format!(
            r#"<html><head><style>
              .outer {{ --mode: {mode}; --enabled: {enabled}; }}
              .target {{ color: red; }}
              @container style((--mode: dark) and (--enabled: yes)) {{
                .target {{ color: green; }}
              }}
            </style></head><body><div class="outer"><div id="target" class="target">x</div></div></body></html>"#
        );
        let doc = parse_and_layout(&html, 800.0);
        assert_eq!(
            find_by_id(&doc.root, "target").unwrap().style.text.color,
            expected,
            "mode={mode}, enabled={enabled}"
        );
    }
}

#[test]
fn container_style_query_supports_or_not_and_literal_and_values() {
    let doc = parse_and_layout(
        r#"<html><head><style>
          .outer { --mode: red and blue; --enabled: yes; }
          .target { color: red; }
          @container style((--mode: red and blue) or (--enabled: no)) {
            .target { color: green; }
          }
          @container style(not (--enabled: yes)) { .target { color: blue; } }
          @container style((--mode: absent) or (--enabled: yes)) {
            .target { font-weight: bold; }
          }
          @container style(not (--enabled: no)) {
            .target { background-color: blue; }
          }
        </style></head><body><div class="outer"><div id="target" class="target">x</div></div></body></html>"#,
        800.0,
    );
    assert_eq!(
        find_by_id(&doc.root, "target").unwrap().style.text.color,
        Color::rgb(0, 128, 0)
    );
    assert_eq!(
        find_by_id(&doc.root, "target")
            .unwrap()
            .style
            .font.font_weight
            .value(),
        700
    );
    assert_eq!(
        find_by_id(&doc.root, "target")
            .unwrap()
            .style
            .background.background_color,
        Color::rgb(0, 0, 255)
    );
}

#[test]
fn container_style_query_compares_computed_weight_and_resolved_color() {
    let doc = parse_and_layout(
        r#"<html><head><style>
          .outer { --ink: #008000; color: rgb(0, 128, 0); font-weight: bold; }
          .target { color: red; }
          @container style(color: var(--ink)) and style(font-weight: 700) {
            .target { color: green; }
          }
        </style></head><body><div class="outer"><div id="target" class="target">x</div></div></body></html>"#,
        800.0,
    );
    assert_eq!(
        find_by_id(&doc.root, "target").unwrap().style.text.color,
        Color::rgb(0, 128, 0)
    );
}

#[test]
fn invalid_container_size_thresholds_do_not_match_as_zero() {
    for condition in [
        "(min-width: nonsense)",
        "(max-width: nonsense)",
        "(min-height: auto)",
        "(max-height: 10%)",
        "(width > nonsense)",
        "(width < nonsense)",
        "(height <= auto)",
        "(width >= 5)",
        "(width >= -1px)",
    ] {
        assert!(
            !crate::css::evaluate_container(condition, 100.0, 100.0),
            "invalid query matched: {condition}"
        );
    }
    assert!(crate::css::evaluate_container("(width >= 0)", 100.0, 100.0));
    assert!(crate::css::evaluate_container(
        "(width >= 0.0)",
        100.0,
        100.0
    ));
    assert!(crate::css::evaluate_container(
        "(width >= 1rem)",
        100.0,
        100.0
    ));
}

#[test]
fn container_viewport_units_use_viewport_not_container_size() {
    use crate::css::evaluate_container_with_viewport;

    assert!(evaluate_container_with_viewport(
        "(min-width: 20vw) and (max-width: 30vw)",
        200.0,
        120.0,
        ContainerType::Size,
        None,
        800.0,
        600.0,
    ));
    assert!(!evaluate_container_with_viewport(
        "(min-width: 50vw)",
        200.0,
        120.0,
        ContainerType::Size,
        None,
        800.0,
        600.0,
    ));
    assert!(!evaluate_container_with_viewport(
        "(min-height: 50vh)",
        200.0,
        120.0,
        ContainerType::Size,
        None,
        800.0,
        600.0,
    ));

    let doc = parse_and_layout(
        r#"<style>
            .container { container-type: inline-size; width: 200px; }
            .target { color: red; }
            @container (min-width: 20vw) and (max-width: 30vw) {
                .target { color: green; }
            }
            @container (min-width: 50vw) { .target { color: blue; } }
        </style>
        <div class="container"><div id="target" class="target">x</div></div>"#,
        800.0,
    );
    assert_eq!(
        find_by_id(&doc.root, "target").unwrap().style.text.color,
        Color::rgb(0, 128, 0)
    );
}

#[test]
fn container_size_ranges_support_value_first_and_two_sided_syntax() {
    for condition in [
        "(100px < width)",
        "(100px<width)",
        "(100px < width <= 200px)",
        "(100px<width<=200px)",
        "(100px <width<= 200px)",
        "(100px < inline-size <= 200px)",
        "(100px<inline-size<=200px)",
        "(200px >= width > 100px)",
        "(200px>=width>100px)",
        "(height >= 120px)",
        "(100px <= block-size <= 120px)",
        "(100px<=block-size<=120px)",
        "(width = 200px)",
    ] {
        assert!(
            crate::css::evaluate_container(condition, 200.0, 120.0),
            "{condition}"
        );
    }
    for condition in [
        "(200px < width)",
        "(100px < width < 200px)",
        "(100px<width<200px)",
        "(100px < width > 300px)",
        "(100px<width>300px)",
        "(bogus < width < 300px)",
        "(100px<<width)",
        "(100px<width<=)",
        "(100px<width<300px<400px)",
        "(height = 120.25px)",
    ] {
        assert!(
            !crate::css::evaluate_container(condition, 200.0, 120.0),
            "{condition}"
        );
    }
    assert!(!crate::css::evaluate_container_for_type(
        "(100px < block-size)",
        200.0,
        120.0,
        ContainerType::InlineSize,
    ));

    let doc = parse_and_layout(
        r#"<style>
            .container { container-type: inline-size; width: 200px; }
            .target { color: red; }
            @container (100px<width<=200px) { .target { color: green; } }
        </style>
        <div class="container"><div id="range-target" class="target">x</div></div>"#,
        800.0,
    );
    assert_eq!(
        find_by_id(&doc.root, "range-target").unwrap().style.text.color,
        Color::rgb(0, 128, 0),
    );
}

#[test]
fn container_style_ranges_compare_values_and_reject_mixed_types() {
    let doc = parse_and_layout(
        r#"<html><head><style>
          .outer { --size: 12px; --ratio: 1.5; }
          .target { color: red; background-color: white; }
          @container style(10px < --size < 14px) {
            .target { color: green; }
          }
          @container style(--size > 14px) {
            .target { color: blue; }
          }
          @container style(--ratio >= 1) {
            .target { background-color: blue; }
          }
          @container style(--size > 10%) {
            .target { background-color: red; }
          }
        </style></head><body><div class="outer"><div id="target" class="target">x</div></div></body></html>"#,
        800.0,
    );
    let target = find_by_id(&doc.root, "target").unwrap();
    assert_eq!(target.style.text.color, Color::rgb(0, 128, 0));
    assert_eq!(target.style.background.background_color, Color::rgb(0, 0, 255));
}

#[test]
fn container_style_ranges_convert_compatible_units_and_unitless_zero() {
    let doc = parse_and_layout(
        r#"<html><head><style>
          .outer { --size: 12px; --angle: 0.5turn; --duration: 250ms; --label: "a < b"; }
          .target { color: red; background-color: white; }
          @container style(0 < --size) { .target { color: green; } }
          @container style(180deg = --angle) { .target { background-color: blue; } }
          @container style(--duration > 0.2s) { .target { font-weight: bold; } }
          @container style(--angle > 200ms) { .target { color: blue; } }
          @container style(--label: "a < b") { .target { font-style: italic; } }
        </style></head><body><div class="outer"><div id="target" class="target">x</div></div></body></html>"#,
        800.0,
    );
    let target = find_by_id(&doc.root, "target").unwrap();
    assert_eq!(target.style.text.color, Color::rgb(0, 128, 0));
    assert_eq!(target.style.background.background_color, Color::rgb(0, 0, 255));
    assert_eq!(target.style.font.font_weight.value(), 700);
    assert_eq!(target.style.font.font_style, crate::types::FontStyle::Italic);
}

#[test]
fn container_style_ranges_evaluate_typed_math_without_mixing_dimensions() {
    let mut style = crate::types::ComputedStyle::default();
    for (name, value) in [
        ("--size", "12px"),
        ("--share", "50%"),
        ("--angle", "180deg"),
        ("--time", "250ms"),
        ("--frequency", "2kHz"),
        ("--density", "2dppx"),
    ] {
        std::sync::Arc::make_mut(&mut style.custom_props).insert(name.into(), value.into());
    }
    let matches = |condition| {
        crate::css::evaluate_container_for_type_and_style(
            condition,
            0.0,
            0.0,
            crate::types::ContainerType::Normal,
            Some(&style),
        )
    };
    for condition in [
        "style(calc(6px + 6px) = --size)",
        "style(calc(25% * 2) = --share)",
        "style(calc(0.5turn) = --angle)",
        "style(calc(0.2s + 50ms) = --time)",
        "style(calc(1kHz * 2) = --frequency)",
        "style(calc(96dpi * 2) = --density)",
        "style(calc(3 * 4) > 10)",
    ] {
        assert!(matches(condition), "{condition}");
    }
    for condition in [
        "style(calc(1em + 2px) = --size)",
        "style(calc(50%) = --size)",
        "style(calc(1s) = --frequency)",
    ] {
        assert!(!matches(condition), "{condition}");
    }
}

#[test]
fn container_style_math_range_applies_in_document_cascade() {
    let doc = parse_and_layout(
        r#"<html><head><style>
          .outer { --size: calc(4px * 3); }
          .target { color: red; }
          @container style(calc(6px + 6px) = --size) {
            .target { color: green; }
          }
          @container style(calc(1s) = --size) {
            .target { color: blue; }
          }
        </style></head><body><div class="outer"><div id="target" class="target">x</div></div></body></html>"#,
        800.0,
    );
    assert_eq!(
        find_by_id(&doc.root, "target").unwrap().style.text.color,
        Color::rgb(0, 128, 0)
    );
}

#[test]
fn container_query_max_width_applies_when_narrow() {
    // Container is 150px; rule fires at max-width: 200px → color red
    let doc = parse_and_layout(
        r#"<html><head><style>
          .outer { container-type: inline-size; width: 150px; }
          @container (max-width: 200px) {
            .inner { background: red; }
          }
        </style></head><body style="margin:0">
          <div class="outer">
            <div id="inner" class="inner">x</div>
          </div>
        </body></html>"#,
        800.0,
    );
    let inner = find_by_id(&doc.root, "inner").expect("inner");
    // Red background = rgba(255,0,0,255)
    assert_eq!(
        inner.style.background.background_color.r, 255,
        "background should be red when container is narrow"
    );
}

#[test]
fn named_container_query_matches_correct_ancestor() {
    // Two containers: outer "sidebar" (100px) and inner "main" (400px).
    // Rule targets "main" container at min-width 300px → should apply to .target.
    let doc = parse_and_layout(
        r#"<html><head><style>
          .sidebar { container-type: inline-size; container-name: sidebar; width: 100px; }
          .main    { container-type: inline-size; container-name: main;    width: 400px; }
          @container main (min-width: 300px) {
            .target { background: blue; }
          }
        </style></head><body style="margin:0">
          <div class="sidebar">
            <div class="main">
              <div id="target" class="target">x</div>
            </div>
          </div>
        </body></html>"#,
        800.0,
    );
    let target = find_by_id(&doc.root, "target").expect("target");
    assert_eq!(
        target.style.background.background_color.b, 255,
        "background should be blue via named container 'main'"
    );
}

#[test]
fn named_container_query_does_not_match_wrong_name() {
    // Rule targets container named "sidebar" (100px) at min-width 300px → should NOT apply
    let doc = parse_and_layout(
        r#"<html><head><style>
          .sidebar { container-type: inline-size; container-name: sidebar; width: 100px; }
          @container sidebar (min-width: 300px) {
            .target { background: green; }
          }
        </style></head><body style="margin:0">
          <div class="sidebar">
            <div id="target" class="target">x</div>
          </div>
        </body></html>"#,
        800.0,
    );
    let target = find_by_id(&doc.root, "target").expect("target");
    // Green background = rgba(0,128,0,255)
    assert!(
        target.style.background.background_color.g < 200,
        "background should NOT be green: sidebar is only 100px, rule needs 300px"
    );
}

#[test]
fn container_length_units_use_nearest_eligible_axis() {
    let doc = parse_and_layout(
        r#"<html><body style="margin:0">
          <div style="container-type:size;width:400px;height:300px">
            <div id="outer-child" style="width:25cqw;height:10cqh"></div>
            <div style="container-type:inline-size;width:200px">
              <div id="inner-child" style="width:10cqw;height:10cqh"></div>
            </div>
          </div>
        </body></html>"#,
        800.0,
    );
    let outer_child = find_by_id(&doc.root, "outer-child").unwrap();
    let inner_child = find_by_id(&doc.root, "inner-child").unwrap();
    assert!((outer_child.layout.content_rect.w - 100.0).abs() < 0.01);
    assert!((outer_child.layout.content_rect.h - 30.0).abs() < 0.01);
    assert!((inner_child.layout.content_rect.w - 20.0).abs() < 0.01);
    assert!((inner_child.layout.content_rect.h - 30.0).abs() < 0.01);
}

#[test]
fn flex_and_grid_containers_resolve_descendant_query_units() {
    let doc = parse_and_layout(
        r#"<html><body style="margin:0">
          <div style="display:flex;container-type:size;width:400px;height:300px">
            <div id="flex-child" style="width:25cqw;height:10cqh"></div>
          </div>
          <div style="display:grid;container-type:size;width:400px;height:300px">
            <div id="grid-child" style="width:25cqw;height:10cqh"></div>
          </div>
        </body></html>"#,
        800.0,
    );
    for id in ["flex-child", "grid-child"] {
        let child = find_by_id(&doc.root, id).unwrap();
        assert!(
            (child.layout.content_rect.w - 100.0).abs() < 0.01,
            "{id} width: {}",
            child.layout.content_rect.w
        );
        assert!(
            (child.layout.content_rect.h - 30.0).abs() < 0.01,
            "{id} height: {}",
            child.layout.content_rect.h
        );
    }
}

#[test]
fn inline_and_table_containers_resolve_descendant_query_units() {
    let doc = parse_and_layout(
        r#"<html><body style="margin:0">
          <div style="display:inline-block;container-type:size;width:400px;height:300px">
            <div id="inline-child" style="width:25cqw;height:10cqh"></div>
          </div>
          <table style="container-type:size;width:400px;height:300px;border-spacing:0">
            <tr><td><div id="table-child" style="width:25cqw;height:10cqh"></div></td></tr>
          </table>
        </body></html>"#,
        800.0,
    );
    for id in ["inline-child", "table-child"] {
        let child = find_by_id(&doc.root, id).unwrap();
        assert!(
            (child.layout.content_rect.w - 100.0).abs() < 0.01,
            "{id} width"
        );
        assert!(
            (child.layout.content_rect.h - 30.0).abs() < 0.01,
            "{id} height"
        );
    }
}

#[test]
fn replaced_and_form_controls_resolve_container_lengths() {
    let doc = parse_and_layout(
        r#"<html><body style="margin:0">
          <div style="container-type:size;width:400px;height:300px">
            <img id="image" src="missing.png" style="width:25cqw;height:10cqh">
            <input id="control" style="width:25cqw;height:10cqh">
          </div>
        </body></html>"#,
        800.0,
    );
    let image = find_by_id(&doc.root, "image").unwrap();
    assert!((image.layout.content_rect.w - 100.0).abs() < 0.01);
    assert!((image.layout.content_rect.h - 30.0).abs() < 0.01);
    let control = find_by_id(&doc.root, "control").unwrap();
    assert!((control.layout.border_rect.w - 100.0).abs() < 0.01);
    assert!((control.layout.border_rect.h - 30.0).abs() < 0.01);
}

#[test]
fn subgrid_container_resolves_descendant_query_width() {
    let doc = parse_and_layout(
        r#"<html><body style="margin:0">
          <div style="display:grid;width:400px;grid-template-columns:200px 200px">
            <div style="display:grid;grid-column:1 / -1;grid-template-columns:subgrid;container-type:inline-size">
              <div id="subgrid-child" style="width:25cqw;height:10px"></div>
            </div>
          </div>
        </body></html>"#,
        800.0,
    );
    let child = find_by_id(&doc.root, "subgrid-child").unwrap();
    assert!(
        (child.layout.content_rect.w - 100.0).abs() < 0.01,
        "subgrid width: {}",
        child.layout.content_rect.w
    );
}

#[test]
fn grid_tracks_use_ancestor_container_query_width() {
    let doc = parse_and_layout(
        r#"<html><body style="margin:0">
          <div style="container-type:size;width:400px;height:300px">
            <div style="display:grid;width:300px;grid-template-columns:25cqw 1fr">
              <div id="track-child" style="height:10px"></div>
              <div style="height:10px"></div>
            </div>
          </div>
        </body></html>"#,
        800.0,
    );
    let child = find_by_id(&doc.root, "track-child").unwrap();
    assert!(
        (child.layout.border_rect.w - 100.0).abs() < 0.01,
        "track width: {}",
        child.layout.border_rect.w
    );
}

#[test]
fn grid_auto_repeat_counts_container_query_tracks() {
    let doc = parse_and_layout(
        r#"<html><body style="margin:0">
          <div style="container-type:size;width:400px;height:300px">
            <div style="display:grid;width:300px;grid-template-columns:repeat(auto-fill,25cqw)">
              <div style="height:10px"></div><div style="height:10px"></div>
              <div id="third" style="height:10px"></div>
              <div id="fourth" style="height:10px"></div>
            </div>
          </div>
        </body></html>"#,
        800.0,
    );
    let third = find_by_id(&doc.root, "third").unwrap();
    let fourth = find_by_id(&doc.root, "fourth").unwrap();
    assert!((third.layout.border_rect.w - 100.0).abs() < 0.01);
    assert!((third.layout.border_rect.x - 200.0).abs() < 0.01);
    assert!(fourth.layout.border_rect.y >= third.layout.border_rect.bottom());
    assert!((fourth.layout.border_rect.x - 0.0).abs() < 0.01);
}

#[test]
fn grid_rows_use_ancestor_container_query_height() {
    let doc = parse_and_layout(
        r#"<html><body style="margin:0">
          <div style="container-type:size;width:400px;height:300px">
            <div style="display:grid;container-type:size;width:200px;height:100px;grid-template-rows:10cqh 1fr">
              <div id="row-child"></div><div></div>
            </div>
          </div>
        </body></html>"#,
        800.0,
    );
    let child = find_by_id(&doc.root, "row-child").unwrap();
    assert!(
        (child.layout.border_rect.h - 30.0).abs() < 0.01,
        "row height: {}",
        child.layout.border_rect.h
    );
}

#[test]
fn vertical_writing_mode_uses_logical_viewport_fallback() {
    let doc = parse_and_layout(
        r#"<html><body style="margin:0"><div id="vertical" style="writing-mode:vertical-rl;width:10cqb;height:10cqi"></div></body></html>"#,
        800.0,
    );
    let box_node = find_by_id(&doc.root, "vertical").unwrap();
    assert!((box_node.layout.content_rect.w - 80.0).abs() < 0.01);
    assert!((box_node.layout.content_rect.h - 70.0).abs() < 0.01);
}

#[test]
fn size_containment_ignores_child_height_for_auto_size() {
    let doc = parse_and_layout(
        r#"<html><body style="margin:0">
          <div id="plain" style="width:100px"><div style="height:40px"></div></div>
          <div id="contained" style="contain:size;width:100px"><div style="height:40px"></div></div>
          <div id="query" style="container-type:size;width:100px"><div style="height:40px"></div></div>
          <div id="intrinsic" style="contain:size;contain-intrinsic-size:20px 25px;width:100px"><div style="height:40px"></div></div>
        </body></html>"#,
        800.0,
    );
    let height = |id| find_by_id(&doc.root, id).unwrap().layout.content_rect.h;
    assert!((height("plain") - 40.0).abs() < 0.01);
    assert!((height("contained") - 0.0).abs() < 0.01);
    assert!((height("query") - 0.0).abs() < 0.01);
    assert!((height("intrinsic") - 25.0).abs() < 0.01);
}

#[test]
fn inline_size_containment_ignores_child_intrinsic_width() {
    let doc = parse_and_layout(
        r#"<html><body style="margin:0">
          <div id="plain" style="display:inline-block"><div style="width:200px">wide</div></div>
          <div id="size" style="display:inline-block;contain:size"><div style="width:200px">wide</div></div>
          <div id="inline" style="display:inline-block;contain:inline-size;contain-intrinsic-size:40px 20px"><div style="width:200px">wide</div></div>
          <div id="query" style="display:inline-block;container-type:inline-size;contain-intrinsic-size:60px 20px"><div style="width:200px">wide</div></div>
          <div id="size-query" style="display:inline-block;container-type:size;contain-intrinsic-size:50px 20px"><div style="width:200px">wide</div></div>
          <div id="table" style="display:table;contain:size;contain-intrinsic-size:70px 20px"><div style="width:200px">wide</div></div>
          <div id="explicit" style="display:inline-block;contain:size;width:90px"><div style="width:200px">wide</div></div>
        </body></html>"#,
        800.0,
    );
    let width = |id| find_by_id(&doc.root, id).unwrap().layout.content_rect.w;
    assert!((width("plain") - 200.0).abs() < 0.01);
    assert!(
        (width("size") - 0.0).abs() < 0.01,
        "size: {}",
        width("size")
    );
    assert!(
        (width("inline") - 40.0).abs() < 0.01,
        "inline: {}",
        width("inline")
    );
    assert!(
        (width("query") - 60.0).abs() < 0.01,
        "query: {}",
        width("query")
    );
    assert!(
        (width("size-query") - 50.0).abs() < 0.01,
        "size-query: {}",
        width("size-query")
    );
    assert!(
        (width("table") - 200.0).abs() < 0.01,
        "size containment must not suppress table content: {}",
        width("table")
    );
    assert!(
        (width("explicit") - 90.0).abs() < 0.01,
        "explicit: {}",
        width("explicit")
    );
}

#[test]
fn hidden_content_visibility_skips_descendant_layout_but_keeps_own_size() {
    let doc = parse_and_layout(
        r#"<html><body style="margin:0">
          <div id="explicit" style="content-visibility:hidden;width:100px;height:40px;padding:5px;background:red">
            <div id="unlaid" style="height:300px"></div>
          </div>
          <div id="intrinsic" style="content-visibility:hidden;contain-intrinsic-size:70px 25px">
            <div id="also-unlaid" style="height:300px"></div>
          </div>
        </body></html>"#,
        800.0,
    );
    let explicit = find_by_id(&doc.root, "explicit").unwrap();
    let intrinsic = find_by_id(&doc.root, "intrinsic").unwrap();
    assert_eq!(explicit.layout.content_rect.h, 40.0);
    assert_eq!(explicit.layout.border_rect.h, 50.0);
    assert_eq!(intrinsic.layout.content_rect.h, 25.0);
    assert_eq!(
        find_by_id(&doc.root, "unlaid")
            .unwrap()
            .layout
            .border_rect
            .h,
        0.0
    );
    assert_eq!(
        find_by_id(&doc.root, "also-unlaid")
            .unwrap()
            .layout
            .border_rect
            .h,
        0.0
    );
}

#[test]
fn hidden_content_publishes_own_margins_for_sibling_collapse() {
    for (top, bottom, expected_gap) in [(12, 18, 18.0), (-8, 18, 10.0), (12, -5, 7.0)] {
        let doc = parse_and_layout(
            &format!(
                r#"<style>
        body {{margin:0;padding:1px}}
        .box {{content-visibility:hidden;contain-intrinsic-size:80px 60px;margin-top:{top}px;margin-bottom:{bottom}px}}
        </style><div id=first class=box><div style="margin:100px;height:500px"></div></div>
        <div id=second class=box></div>"#
            ),
            800.0,
        );
        let first = find_by_id(&doc.root, "first").unwrap();
        let second = find_by_id(&doc.root, "second").unwrap();
        assert_eq!(first.layout.collapsed_margin_top, top as f32);
        assert_eq!(first.layout.collapsed_margin_bottom, bottom as f32);
        assert_eq!(first.layout.border_rect.y, 1.0 + top as f32);
        assert_eq!(
            second.layout.border_rect.y - first.layout.border_rect.bottom(),
            expected_gap
        );
        assert_eq!(first.layout.content_rect.h, 60.0);
    }
}

#[test]
fn hiding_contents_replaces_old_descendant_margin_state() {
    let mut doc = crate::parse_html(
        r#"<style>
    body {margin:0;padding:1px}
    #box {margin:12px 0 18px;contain-intrinsic-size:80px 60px}
    #child {margin:100px 0 120px;height:40px}
    </style><div id=box><div id=child></div></div><div id=after style="height:10px"></div>"#,
    );
    let mut engine = crate::layout::LayoutEngine::new();
    engine.layout(&mut doc, 800.0);
    let id = doc.get_element_by_id("box").unwrap();
    assert_eq!(doc.get_node(id).unwrap().layout.collapsed_margin_top, 100.0);
    for _ in 0..2 {
        doc.set_style_property(id, "content-visibility", "hidden");
        engine.layout(&mut doc, 800.0);
        let node = doc.get_node(id).unwrap();
        assert_eq!(node.layout.collapsed_margin_top, 12.0);
        assert_eq!(node.layout.collapsed_margin_bottom, 18.0);
        assert_eq!(node.layout.content_rect.h, 60.0);
        doc.set_style_property(id, "content-visibility", "visible");
        engine.layout(&mut doc, 800.0);
        assert_eq!(doc.get_node(id).unwrap().layout.collapsed_margin_top, 100.0);
    }
}

#[test]
fn hidden_vertical_blocks_use_contained_block_width_without_overriding_explicit_sizes() {
    for mode in ["vertical-rl", "vertical-lr", "sideways-rl", "sideways-lr"] {
        let doc = parse_and_layout(
            &format!(
                r#"<style>
        .box {{display:block;content-visibility:hidden;writing-mode:{mode};contain-intrinsic-block-size:80px;contain-intrinsic-inline-size:auto 60px}}
        #explicit {{width:120px}}
        #border {{box-sizing:border-box;width:150px;padding:10px;border:5px solid}}
        </style><div id=automatic class=box><div style="width:1000px;height:1000px"></div></div>
        <div id=explicit class=box></div><div id=border class=box></div>"#
            ),
            800.0,
        );
        for (id, width) in [("automatic", 80.0), ("explicit", 120.0), ("border", 120.0)] {
            let node = find_by_id(&doc.root, id).unwrap();
            assert_eq!(node.layout.content_rect.w, width, "{mode}/{id}");
            assert_eq!(node.layout.content_rect.h, 60.0, "{mode}/{id}");
        }
    }
}

#[test]
fn contain_intrinsic_longhands_follow_final_axes_and_cascade_order() {
    for mode in [
        "horizontal-tb",
        "vertical-rl",
        "vertical-lr",
        "sideways-rl",
        "sideways-lr",
    ] {
        for direction in ["ltr", "rtl"] {
            let mut doc = parse_and_layout(
                &format!(
                    r#"<style>
            .box {{content-visibility:hidden;contain-intrinsic-size:10px 15px}}
            #physical-last {{contain-intrinsic-inline-size:auto 30px;contain-intrinsic-width:50px}}
            #logical-last {{contain-intrinsic-width:50px;contain-intrinsic-inline-size:auto 30px}}
            #invalid {{contain-intrinsic-inline-size:auto 30px;contain-intrinsic-width:-2em}}
            #shorthand-last {{contain-intrinsic-inline-size:auto 30px;contain-intrinsic-size:70px 90px}}
            #reset {{contain-intrinsic-inline-size:auto 30px;contain-intrinsic-inline-size:initial}}
            #physical-last,#logical-last,#invalid,#shorthand-last,#reset {{writing-mode:{mode};direction:{direction}}}
            </style><div id=physical-last class=box></div><div id=logical-last class=box></div>
            <div id=invalid class=box></div><div id=shorthand-last class=box></div><div id=reset class=box></div>"#
                ),
                800.0,
            );
            let horizontal = mode == "horizontal-tb";
            for (id, width, height) in [
                (
                    "physical-last",
                    "50px",
                    if horizontal { "15px" } else { "auto 30px" },
                ),
                (
                    "logical-last",
                    if horizontal { "auto 30px" } else { "50px" },
                    if horizontal { "15px" } else { "auto 30px" },
                ),
                (
                    "invalid",
                    if horizontal { "auto 30px" } else { "10px" },
                    if horizontal { "15px" } else { "auto 30px" },
                ),
                ("shorthand-last", "70px", "90px"),
                (
                    "reset",
                    if horizontal { "none" } else { "10px" },
                    if horizontal { "15px" } else { "none" },
                ),
            ] {
                let node = doc.get_element_by_id(id).unwrap();
                assert_eq!(
                    doc.computed_style_property(node, "contain-intrinsic-width"),
                    width,
                    "{mode}/{direction}/{id}"
                );
                assert_eq!(
                    doc.computed_style_property(node, "contain-intrinsic-height"),
                    height,
                    "{mode}/{direction}/{id}"
                );
                assert_eq!(
                    doc.computed_style_property(node, "contain-intrinsic-inline-size"),
                    if horizontal { width } else { height }
                );
                assert_eq!(
                    doc.computed_style_property(node, "contain-intrinsic-block-size"),
                    if horizontal { height } else { width }
                );
                assert!(doc
                    .get_node(node)
                    .unwrap()
                    .style
                    .rare()
                    .logical_declarations
                    .is_empty());
            }
        }
    }
}

#[test]
fn contain_intrinsic_longhands_share_grammar_resets_and_rollback() {
    use crate::css::supports_condition_matches;
    for prop in [
        "contain-intrinsic-width",
        "contain-intrinsic-height",
        "contain-intrinsic-inline-size",
        "contain-intrinsic-block-size",
    ] {
        for valid in [
            "none",
            "auto none",
            "auto 30px",
            "calc(20px + 10px)",
            r"\61 uto 30\70 x",
        ] {
            assert!(
                supports_condition_matches(&format!("({prop}:{valid})")),
                "{prop}:{valid}"
            );
        }
        for invalid in [
            "auto",
            "30px auto",
            "30px 30px",
            "auto 30px 40px",
            "-1em",
            "10",
            "10%",
        ] {
            assert!(
                !supports_condition_matches(&format!("({prop}:{invalid})")),
                "{prop}:{invalid}"
            );
        }
    }
    let mut doc = parse_and_layout(
        r#"<style>
    @layer base,override;
    @layer base {#rollback {contain-intrinsic-inline-size:auto 30px;contain-intrinsic-height:45px}}
    @layer override {#rollback {contain-intrinsic-width:100px;contain-intrinsic-inline-size:revert-layer}}
    #parent {contain-intrinsic-size:auto 23px auto 31px;writing-mode:vertical-rl}
    #child {writing-mode:horizontal-tb;contain-intrinsic-inline-size:inherit;contain-intrinsic-height:inherit}
    #unset {contain-intrinsic-size:auto 20px;contain-intrinsic-width:unset}
    #initial {contain-intrinsic-inline-size:auto 20px;contain-intrinsic-size:initial}
    #variable {--size:auto 33px;contain-intrinsic-width:var(--size);contain-intrinsic-height:22px}
    #important {contain-intrinsic-width:23px !important;contain-intrinsic-inline-size:44px}
    </style><div id=parent><div id=child></div></div><div id=rollback></div><div id=unset></div>
    <div id=initial></div><div id=variable></div><div id=important></div>"#,
        800.0,
    );
    for (id, expected) in [
        ("child", "auto 31px"),
        ("rollback", "auto 30px 45px"),
        ("unset", "none auto 20px"),
        ("initial", "none"),
        ("variable", "auto 33px 22px"),
        ("important", "23px none"),
    ] {
        let node = doc.get_element_by_id(id).unwrap();
        assert_eq!(
            doc.computed_style_property(node, "contain-intrinsic-size"),
            expected,
            "{id}"
        );
    }
}

#[test]
fn contain_intrinsic_size_grammar_is_atomic_and_shared_with_supports() {
    use crate::css::{apply_property, supports_condition_matches};
    for valid in [
        "none",
        "auto none",
        "30px",
        "auto 30px auto 45px",
        "NONE AUTO 2em",
        "calc(20px + 10px) 45px",
        "auto min(20px, 30px)",
        r"\61 uto 30\70 x \61 uto 45px",
        r"\6e one",
    ] {
        assert!(
            supports_condition_matches(&format!("(contain-intrinsic-size:{valid})")),
            "{valid}"
        );
        let mut style = ComputedStyle::default();
        apply_property(&mut style, "contain-intrinsic-size", valid);
        assert_ne!(style.box_.contain_intrinsic_width, CssLength::Auto, "{valid}");
    }
    for invalid in [
        "auto",
        "auto auto",
        "30px auto",
        "30px auto auto",
        "30px 40px 50px",
        "-2em",
        "-1rem",
        "-3vw",
        "-5px",
        "10",
        "10%",
        "calc(10% + 1px)",
        "thin",
        "min-content",
        "none bogus",
        "none none auto",
        "auto none auto",
    ] {
        assert!(
            !supports_condition_matches(&format!("(contain-intrinsic-size:{invalid})")),
            "{invalid}"
        );
        let mut style = ComputedStyle::default();
        apply_property(&mut style, "contain-intrinsic-size", "auto 30px auto 45px");
        apply_property(&mut style, "contain-intrinsic-size", invalid);
        assert_eq!(
            style.box_.contain_intrinsic_width,
            CssLength::Px(30.0),
            "{invalid}"
        );
        assert_eq!(
            style.box_.contain_intrinsic_height,
            CssLength::Px(45.0),
            "{invalid}"
        );
        assert!(style.rare().contain_intrinsic_width_auto, "{invalid}");
        assert!(style.rare().contain_intrinsic_height_auto, "{invalid}");
    }
    let doc = parse_and_layout(
        r#"<style>
        .box {display:inline-block;content-visibility:hidden;contain-intrinsic-size:30px 45px}
        #compiled {contain-intrinsic-size:-2em}
        #variable {--size: auto calc(20px + 10px) auto 45px;contain-intrinsic-size:var(--size)}
        @supports(contain-intrinsic-size:auto auto) {.box {contain-intrinsic-size:100px}}
        </style><div id=compiled class=box></div><div id=inline class=box style="contain-intrinsic-size:10"></div><div id=variable class=box></div>"#,
        800.0,
    );
    for id in ["compiled", "inline", "variable"] {
        let node = find_by_id(&doc.root, id).unwrap();
        assert_eq!(node.layout.content_rect.w, 30.0, "{id}");
        assert_eq!(node.layout.content_rect.h, 45.0, "{id}");
    }
}

#[test]
fn auto_contain_intrinsic_size_is_one_value_for_both_axes() {
    let mut doc = parse_and_layout(
        r#"<html><body style="margin:0"><div id="box" style="display:inline-block;content-visibility:hidden;contain-intrinsic-size:auto 40px"><div style="width:200px;height:200px"></div></div></body></html>"#,
        800.0,
    );
    let box_node = find_by_id(&doc.root, "box").unwrap();
    assert!(box_node.style.rare().contain_intrinsic_width_auto);
    assert!(box_node.style.rare().contain_intrinsic_height_auto);
    assert_eq!(box_node.layout.content_rect.w, 40.0);
    assert_eq!(box_node.layout.content_rect.h, 40.0);
    assert_eq!(
        doc.computed_style_property(box_node.node_id, "contain-intrinsic-size"),
        "auto 40px"
    );
}

#[test]
fn contain_intrinsic_size_two_auto_axis_values() {
    let mut doc = parse_and_layout(
        r#"<html><body style="margin:0"><div id="box" style="display:inline-block;content-visibility:hidden;contain-intrinsic-size:auto 30px auto 45px"></div></body></html>"#,
        800.0,
    );
    let node = find_by_id(&doc.root, "box").unwrap();
    assert_eq!(node.layout.content_rect.w, 30.0);
    assert_eq!(node.layout.content_rect.h, 45.0);
    assert_eq!(
        doc.computed_style_property(node.node_id, "contain-intrinsic-size"),
        "auto 30px auto 45px"
    );
}

#[test]
fn auto_contain_intrinsic_size_remembers_visible_content_size() {
    let mut doc = parse_and_layout(
        r#"<html><body style="margin:0"><div id="box" style="width:100px;contain-intrinsic-size:auto 25px"><div style="height:80px"></div></div></body></html>"#,
        800.0,
    );
    let id = find_by_id(&doc.root, "box").unwrap().node_id;
    let child_id = doc.find_webcore(id).unwrap().children[0].node_id;
    assert_eq!(doc.find_webcore(id).unwrap().layout.content_rect.h, 80.0);
    assert_eq!(crate::hit_test_box_at(&doc.root, (10.0, 10.0), 0), child_id);
    let node = doc.find_webcore_mut(id).unwrap();
    std::sync::Arc::make_mut(&mut node.style).box_.content_visibility = ContentVisibility::Hidden;
    node.layout.layout_dirty = true;

    let mut engine = crate::layout::LayoutEngine::new();
    engine.viewport_h = 600.0;
    engine.layout_no_cascade(&mut doc, 800.0);
    let node = doc.find_webcore(id).unwrap();
    assert_eq!(node.layout.content_rect.h, 80.0);
    assert_eq!(crate::hit_test_box_at(&doc.root, (10.0, 10.0), 0), id);
}

#[test]
fn auto_contain_intrinsic_size_survives_size_containment() {
    let mut doc = parse_and_layout(
        r#"<html><body style="margin:0"><div id="box" style="width:100px;contain-intrinsic-size:auto 25px"><div style="height:80px"></div></div></body></html>"#,
        800.0,
    );
    let id = find_by_id(&doc.root, "box").unwrap().node_id;
    let node = doc.find_webcore_mut(id).unwrap();
    std::sync::Arc::make_mut(&mut node.style).box_.contain_size = true;
    node.layout.layout_dirty = true;

    let mut engine = crate::layout::LayoutEngine::new();
    engine.viewport_h = 600.0;
    engine.layout_no_cascade(&mut doc, 800.0);
    assert_eq!(doc.find_webcore(id).unwrap().layout.content_rect.h, 80.0);
}

#[test]
fn remembered_contained_height_drives_container_query_units() {
    let mut doc = parse_and_layout(
        r#"<html><body style="margin:0"><div id="box" style="position:relative;container-type:normal;width:100px;contain-intrinsic-size:auto 25px"><div style="height:80px"></div><div id="query" style="position:absolute;height:10cqh;width:10px"></div></div></body></html>"#,
        800.0,
    );
    let id = find_by_id(&doc.root, "box").unwrap().node_id;
    assert_eq!(doc.find_webcore(id).unwrap().layout.content_rect.h, 80.0);
    let node = doc.find_webcore_mut(id).unwrap();
    std::sync::Arc::make_mut(&mut node.style).container_type = ContainerType::Size;
    crate::css::cascade::mark_layout_subtree_dirty(node);

    let mut engine = crate::layout::LayoutEngine::new();
    engine.viewport_h = 600.0;
    engine.layout_no_cascade(&mut doc, 800.0);
    assert_eq!(doc.find_webcore(id).unwrap().layout.content_rect.h, 80.0);
    assert_eq!(
        find_by_id(&doc.root, "query")
            .unwrap()
            .layout
            .content_rect
            .h,
        8.0
    );
}

#[test]
fn hidden_content_visibility_blocks_hits_on_previously_laid_out_children() {
    let mut doc = parse_and_layout(
        r#"<html><body style="margin:0"><div id="outer" style="width:100px;height:50px"><div id="inner" style="width:80px;height:40px"></div></div></body></html>"#,
        800.0,
    );
    let outer_id = find_by_id(&doc.root, "outer").unwrap().node_id;
    let inner_id = find_by_id(&doc.root, "inner").unwrap().node_id;
    assert_eq!(crate::hit_test_box_at(&doc.root, (10.0, 10.0), 0), inner_id);
    std::sync::Arc::make_mut(&mut doc.find_webcore_mut(outer_id).unwrap().style)
        .box_.content_visibility = ContentVisibility::Hidden;
    assert_eq!(crate::hit_test_box_at(&doc.root, (10.0, 10.0), 0), outer_id);
}

#[test]
fn contained_intrinsic_height_is_the_query_container_height() {
    let doc = parse_and_layout(
        r#"<html><body style="margin:0">
          <div style="container-type:size;contain-intrinsic-size:20px 25px;width:100px">
            <div id="query-child" style="height:10cqh"></div>
          </div>
        </body></html>"#,
        800.0,
    );
    let child = find_by_id(&doc.root, "query-child").unwrap();
    assert!(
        (child.layout.content_rect.h - 2.5).abs() < 0.01,
        "query height: {}",
        child.layout.content_rect.h
    );
}

#[test]
fn flex_and_grid_size_containment_ignore_child_height() {
    let doc = parse_and_layout(
        r#"<html><body style="margin:0">
          <div id="flex" style="display:flex;contain:size;width:100px"><div style="height:40px"></div></div>
          <div id="grid" style="display:grid;container-type:size;width:100px"><div style="height:40px"></div></div>
          <div id="intrinsic-grid" style="display:grid;container-type:size;contain-intrinsic-size:20px 25px;width:100px"><div style="height:40px"></div></div>
        </body></html>"#,
        800.0,
    );
    let height = |id| find_by_id(&doc.root, id).unwrap().layout.content_rect.h;
    assert!((height("flex") - 0.0).abs() < 0.01);
    assert!((height("grid") - 0.0).abs() < 0.01);
    assert!((height("intrinsic-grid") - 25.0).abs() < 0.01);
}

mod container_font_units {
    use super::*;
    use crate::css::container::{
        apply_container_cascade_tree_with_state, has_container_font_units, AppliedContainerStyle,
    };
    use std::collections::HashMap;

    fn find_mut<'a>(node: &'a mut WebCore, id: &str) -> &'a mut WebCore {
        fn visit<'a>(node: &'a mut WebCore, id: &str) -> Option<&'a mut WebCore> {
            if node.attributes.get("id").is_some_and(|value| value == id) {
                return Some(node);
            }
            node.children.iter_mut().find_map(|child| visit(child, id))
        }
        visit(node, id).unwrap()
    }

    fn cascade(html: &str) -> crate::types::Document {
        let mut doc = crate::html::parse_html(html);
        crate::css::apply_cascade_vp(
            &mut doc.root,
            &doc.stylesheet,
            None,
            16.0,
            1600.0,
            900.0,
            0,
            false,
        );
        doc
    }

    fn postpass(
        doc: &mut crate::types::Document,
        applied: &mut HashMap<u32, AppliedContainerStyle>,
    ) -> bool {
        apply_container_cascade_tree_with_state(
            &mut doc.root,
            &doc.stylesheet,
            &[],
            &[],
            0,
            1,
            0,
            1,
            16.0,
            1600.0,
            900.0,
            0,
            false,
            applied,
        )
    }

    fn font(doc: &crate::types::Document, id: &str) -> f32 {
        let value = &find_by_id(&doc.root, id).unwrap().style.font.font_size;
        let CssLength::Px(value) = value else {
            panic!("{id}: expected computed pixels, got {value:?}")
        };
        *value
    }

    #[test]
    fn relative_line_height_uses_corrected_font_without_rewriting_length() {
        let mut doc = cascade(
            r#"<style>
            #card{container-type:inline-size}.line{font-size:10cqi}
            #em{line-height:1.25em}#percent{line-height:125%}#number{line-height:1.25}
            </style><div id=card><span class=line id=em>Em</span>
            <span class=line id=percent>Percent</span><span class=line id=number>Number</span></div>"#,
        );
        let lengths: Vec<_> = ["em", "percent", "number"]
            .iter()
            .map(|id| {
                (
                    *id,
                    find_by_id(&doc.root, id).unwrap().style.font.line_height.clone(),
                )
            })
            .collect();
        find_mut(&mut doc.root, "card").layout.content_rect.w = 200.0;
        assert!(postpass(&mut doc, &mut HashMap::new()));
        for (id, length) in lengths {
            let style = &find_by_id(&doc.root, id).unwrap().style;
            assert_eq!(font(&doc, id), 20.0);
            assert_eq!(style.font.line_height, length, "{id}");
            assert_eq!(style.font.line_height.resolve(20.0, 20.0, 16.0), 25.0, "{id}");
        }
    }

    #[test]
    fn nearest_eligible_ancestor_per_axis() {
        let mut doc = cascade(
            r#"<style>
            #outer{container-type:size}#inner{container-type:inline-size}
            #inline{font-size:10cqi}#height{font-size:10cqh}
            </style><div id=outer><div id=inner>
            <span id=inline>Inline</span><span id=height>Height</span></div></div>"#,
        );
        find_mut(&mut doc.root, "outer").layout.content_rect.w = 500.0;
        find_mut(&mut doc.root, "outer").layout.content_rect.h = 400.0;
        find_mut(&mut doc.root, "inner").layout.content_rect.w = 200.0;
        find_mut(&mut doc.root, "inner").layout.content_rect.h = 150.0;
        assert!(postpass(&mut doc, &mut HashMap::new()));
        assert_eq!(font(&doc, "inline"), 20.0);
        assert_eq!(font(&doc, "height"), 40.0);
    }

    #[test]
    fn authored_variables_inline_important_and_fractional_font() {
        let mut doc = cascade(
            r#"<style>
            #card{container-type:inline-size;--heading:11.8cqi;--base:5cqi;--computed:calc(var(--base) + 2px)}
            #variable{font-size:var(--heading)}#important{font-size:90px}
            #nested{font-size:var(--missing,var(--computed))}
            #fractional{font-size:0.01cqi}#calc{font-size:calc(10cqi + 2px)}
            </style><div id=card><span id=variable>Variable</span>
            <span id=important style="font-size:5cqi !important">Important</span>
            <span id=fractional>Fractional</span><span id=calc>Calc</span><span id=nested>Nested</span></div>"#,
        );
        assert!(has_container_font_units(&doc.root, &doc.stylesheet));
        find_mut(&mut doc.root, "card").layout.content_rect.w = 200.0;
        assert!(postpass(&mut doc, &mut HashMap::new()));
        assert_eq!(font(&doc, "variable"), 11.8_f32 / 100.0 * 200.0);
        assert_eq!(font(&doc, "important"), 10.0);
        assert_eq!(font(&doc, "fractional"), 0.01_f32 / 100.0 * 200.0);
        assert_eq!(font(&doc, "calc"), 22.0);
        assert_eq!(font(&doc, "nested"), 12.0);
    }

    #[test]
    fn no_font_units_do_not_reapply_normal_font_cascade() {
        let mut doc = cascade(
            r#"<style>
            #card{container-type:inline-size;--font:18px}#heading{font-size:var(--font)}
            @container(min-width:100px){#heading{color:red}}
            </style><div id=card><span id=heading style="font-weight:700">Heading</span></div>"#,
        );
        assert!(!has_container_font_units(&doc.root, &doc.stylesheet));
        find_mut(&mut doc.root, "card").layout.content_rect.w = 200.0;
        let expected = find_by_id(&doc.root, "heading")
            .unwrap()
            .style
            .font.font_size
            .clone();
        let mut applied = HashMap::new();
        assert!(postpass(&mut doc, &mut applied));
        assert_eq!(
            find_by_id(&doc.root, "heading").unwrap().style.font.font_size,
            expected
        );
        assert!(!postpass(&mut doc, &mut applied));
    }

    #[test]
    fn vertical_query_axis_and_missing_axis_viewport_fallback() {
        let mut doc = cascade(
            r#"<style>
            #card{container-type:inline-size;writing-mode:vertical-rl}
            #inline{font-size:10cqi}#block{font-size:10cqb}#width{font-size:10cqw}
            #fallback{writing-mode:vertical-rl;font-size:10cqi}
            </style><div id=card><span id=inline>Inline</span><span id=block>Block</span>
            <span id=width>Width</span></div><span id=fallback>Fallback</span>"#,
        );
        find_mut(&mut doc.root, "card").layout.content_rect.w = 50.0;
        find_mut(&mut doc.root, "card").layout.content_rect.h = 120.0;
        assert!(postpass(&mut doc, &mut HashMap::new()));
        assert_eq!(font(&doc, "inline"), 12.0);
        assert_eq!(font(&doc, "block"), 160.0);
        assert_eq!(font(&doc, "width"), 160.0);
        assert_eq!(font(&doc, "fallback"), 90.0);
    }

    #[test]
    fn generated_pseudo_font_changes_preserve_content() {
        let mut doc = cascade(
            r#"<style>
            #card{container-type:inline-size}#heading{font-size:10cqi}
            #heading::before{content:"Before";display:block;font-size:1.5em}
            #heading::after{content:"After";display:block;font-size:inherit}
            </style><div id=card><div id=heading>Heading</div></div>"#,
        );
        let heading = find_by_id(&doc.root, "heading").unwrap();
        let before_content = heading
            .style
            .before_style
            .as_ref()
            .unwrap()
            .rare()
            .content
            .clone();
        let after_content = heading
            .style
            .after_style
            .as_ref()
            .unwrap()
            .rare()
            .content
            .clone();
        find_mut(&mut doc.root, "card").layout.content_rect.w = 200.0;
        assert!(postpass(&mut doc, &mut HashMap::new()));
        let heading = find_by_id(&doc.root, "heading").unwrap();
        for (tag, pseudo, expected, content) in [
            (
                "::before",
                heading.style.before_style.as_ref().unwrap(),
                30.0,
                before_content,
            ),
            (
                "::after",
                heading.style.after_style.as_ref().unwrap(),
                20.0,
                after_content,
            ),
        ] {
            assert_eq!(pseudo.font.font_size, CssLength::Px(expected), "{tag}");
            assert_eq!(pseudo.rare().content, content, "{tag}");
            let generated = heading
                .children
                .iter()
                .find(|child| child.tag == tag)
                .unwrap_or_else(|| panic!("missing generated {tag}"));
            assert_eq!(generated.style.font.font_size, CssLength::Px(expected), "{tag}");
        }
    }

    #[test]
    fn pseudo_origin_container_resize_invalidates_fonts_without_changing_element_font() {
        let mut doc = cascade(
            r#"<style>
            #outer{container-type:inline-size}#widget{container-type:inline-size;font-size:2cqi;--label:10cqi}
            #widget::before{content:"Label";display:block;font-size:var(--label)}
            #widget::after{content:"Footer";display:block;font-size:5cqi}
            #child{font-size:10cqi}
            </style><div id=outer><div id=widget><div id=child>Child</div></div></div>"#,
        );
        find_mut(&mut doc.root, "outer").layout.content_rect.w = 800.0;
        let mut applied = HashMap::new();
        for width in [200.0, 320.0, 200.0] {
            let widget = find_mut(&mut doc.root, "widget");
            widget.layout.content_rect.w = width;
            for child in &mut widget.children {
                if matches!(child.tag.as_str(), "::before" | "::after") {
                    child.layout.layout_dirty = false;
                }
            }
            assert!(postpass(&mut doc, &mut applied), "widget width {width}");
            assert_eq!(
                font(&doc, "widget"),
                16.0,
                "element excludes its own container"
            );
            assert_eq!(font(&doc, "child"), width * 0.1);
            let widget = find_by_id(&doc.root, "widget").unwrap();
            for (tag, pseudo, expected) in [
                (
                    "::before",
                    widget.style.before_style.as_ref().unwrap(),
                    width * 0.1,
                ),
                (
                    "::after",
                    widget.style.after_style.as_ref().unwrap(),
                    width * 0.05,
                ),
            ] {
                assert_eq!(
                    pseudo.font.font_size,
                    CssLength::Px(expected),
                    "{tag} at {width}"
                );
                let generated = widget
                    .children
                    .iter()
                    .find(|child| child.tag == tag)
                    .unwrap();
                assert_eq!(
                    generated.style.font.font_size,
                    CssLength::Px(expected),
                    "generated {tag}"
                );
                assert!(
                    generated.layout.layout_dirty,
                    "generated font must invalidate layout"
                );
            }
            assert!(!postpass(&mut doc, &mut applied), "warm pass at {width}");
        }
    }

    #[test]
    fn pseudo_origin_uses_vertical_inline_axis_and_outer_block_axis() {
        let mut doc = cascade(
            r#"<style>
            #outer{container-type:size}#widget{container-type:inline-size;writing-mode:vertical-rl;font-size:2cqi}
            #widget::before{content:"Inline";display:block;font-size:10cqi}
            #widget::after{content:"Block";display:block;font-size:10cqb}
            </style><div id=outer><div id=widget>Widget</div></div>"#,
        );
        find_mut(&mut doc.root, "outer").layout.content_rect.w = 800.0;
        find_mut(&mut doc.root, "outer").layout.content_rect.h = 600.0;
        find_mut(&mut doc.root, "widget").layout.content_rect.w = 200.0;
        find_mut(&mut doc.root, "widget").layout.content_rect.h = 120.0;
        assert!(postpass(&mut doc, &mut HashMap::new()));
        let widget = find_by_id(&doc.root, "widget").unwrap();
        // Container units follow the element's own axes (WPT
        // container-units-selection): the vertical widget's `2cqi` is 2% of
        // the outer size container's height, its `::after` `10cqb` 10% of the
        // outer width (the vertical inline-size widget accepts only height).
        assert_eq!(font(&doc, "widget"), 12.0);
        assert_eq!(
            widget.style.before_style.as_ref().unwrap().font.font_size,
            CssLength::Px(12.0)
        );
        assert_eq!(
            widget.style.after_style.as_ref().unwrap().font.font_size,
            CssLength::Px(80.0)
        );
    }

    #[test]
    fn pseudo_viewport_fallback_uses_pseudo_writing_mode() {
        let mut doc = cascade(
            r#"<style>
            #widget{font-size:10cqi;writing-mode:horizontal-tb}
            #widget::before{content:"Vertical";display:block;writing-mode:vertical-rl;font-size:10cqi}
            </style><div id=widget>Widget</div>"#,
        );
        assert!(postpass(&mut doc, &mut HashMap::new()));
        assert_eq!(font(&doc, "widget"), 160.0);
        assert_eq!(
            find_by_id(&doc.root, "widget")
                .unwrap()
                .style
                .before_style
                .as_ref()
                .unwrap()
                .font.font_size,
            CssLength::Px(90.0)
        );
    }

    fn compare_prepared_pass(
        prepared: &mut crate::css::container::PreparedContainerCascade,
        stylesheet: &crate::css::Stylesheet,
        reused: &mut WebCore,
        fresh: &mut WebCore,
        reused_applied: &mut HashMap<u32, AppliedContainerStyle>,
        fresh_applied: &mut HashMap<u32, AppliedContainerStyle>,
        focus: u32,
        hover: &std::collections::HashSet<u32>,
    ) -> bool {
        let active = std::collections::HashSet::new();
        let reused_changed = prepared.apply_with_interaction(
            reused,
            stylesheet,
            &[],
            &[],
            0,
            1,
            0,
            1,
            16.0,
            1600.0,
            900.0,
            focus,
            true,
            reused_applied,
            hover,
            &active,
        );
        let fresh_changed = crate::css::container::apply_container_cascade_tree_with_interaction(
            fresh,
            stylesheet,
            &[],
            &[],
            0,
            1,
            0,
            1,
            16.0,
            1600.0,
            900.0,
            focus,
            true,
            fresh_applied,
            hover,
            &active,
        );
        assert_eq!(reused_changed, fresh_changed);
        fn compare(a: &WebCore, b: &WebCore) {
            assert_eq!(a.node_id, b.node_id);
            assert!(
                a.style == b.style,
                "style differs on {} node {}",
                a.tag,
                a.node_id
            );
            assert_eq!(
                a.layout.layout_dirty, b.layout.layout_dirty,
                "node {}",
                a.node_id
            );
            assert_eq!(a.children.len(), b.children.len());
            for (a, b) in a.children.iter().zip(&b.children) {
                compare(a, b);
            }
        }
        compare(reused, fresh);
        reused_changed
    }

    #[test]
    fn prepared_container_passes_match_fresh_dimensions_and_pseudo_origin() {
        let doc = cascade(
            r#"<style>
            #outer{container-type:inline-size;container-name:outer}
            #widget{container-type:inline-size;font-size:2cqi}
            #widget::before{content:"Label";display:block;font-size:10cqi}
            @container outer (min-width:400px){#widget{color:red}}
            </style><div id=outer><div id=widget>Widget</div></div>"#,
        );
        let mut reused = doc.root.clone();
        let mut fresh = doc.root;
        let mut prepared = crate::css::container::PreparedContainerCascade::new(&doc.stylesheet);
        let (mut reused_applied, mut fresh_applied) = (HashMap::new(), HashMap::new());
        let hover = std::collections::HashSet::new();
        for (outer, widget) in [
            (800.0, 200.0),
            (800.0, 320.0),
            (300.0, 320.0),
            (800.0, 200.0),
        ] {
            for root in [&mut reused, &mut fresh] {
                find_mut(root, "outer").layout.content_rect.w = outer;
                find_mut(root, "widget").layout.content_rect.w = widget;
            }
            compare_prepared_pass(
                &mut prepared,
                &doc.stylesheet,
                &mut reused,
                &mut fresh,
                &mut reused_applied,
                &mut fresh_applied,
                0,
                &hover,
            );
            let node = find_by_id(&reused, "widget").unwrap();
            assert_eq!(node.style.font.font_size, CssLength::Px(2.0_f32 / 100.0 * outer));
            assert_eq!(
                node.style.before_style.as_ref().unwrap().font.font_size,
                CssLength::Px(10.0_f32 / 100.0 * widget)
            );
            assert!(!compare_prepared_pass(
                &mut prepared,
                &doc.stylesheet,
                &mut reused,
                &mut fresh,
                &mut reused_applied,
                &mut fresh_applied,
                0,
                &hover
            ));
        }
    }

    #[test]
    fn prepared_container_passes_match_fresh_changed_variable_scopes() {
        let doc = cascade(
            r#"<style>
            #outer{container-type:inline-size}#label{font-size:var(--size)}
            #label::before{content:"Label";display:block;font-size:var(--size)}
            </style><div id=outer style="--size:20px"><div id=label>Label</div></div>"#,
        );
        let mut reused = doc.root.clone();
        let mut fresh = doc.root;
        let mut prepared = crate::css::container::PreparedContainerCascade::new(&doc.stylesheet);
        let (mut reused_applied, mut fresh_applied) = (HashMap::new(), HashMap::new());
        let hover = std::collections::HashSet::new();
        for (value, expected) in [
            ("20px", 20.0),
            ("10cqi", 50.0),
            ("30px", 30.0),
            ("5cqi", 25.0),
        ] {
            for root in [&mut reused, &mut fresh] {
                find_mut(root, "outer")
                    .attributes
                    .insert("style", format!("--size:{value}"));
                crate::css::apply_cascade_vp(
                    root,
                    &doc.stylesheet,
                    None,
                    16.0,
                    1600.0,
                    900.0,
                    0,
                    false,
                );
                find_mut(root, "outer").layout.content_rect.w = 500.0;
            }
            compare_prepared_pass(
                &mut prepared,
                &doc.stylesheet,
                &mut reused,
                &mut fresh,
                &mut reused_applied,
                &mut fresh_applied,
                0,
                &hover,
            );
            assert_eq!(
                find_by_id(&reused, "label").unwrap().style.font.font_size,
                CssLength::Px(expected)
            );
        }
    }

    #[test]
    fn prepared_container_passes_match_fresh_focus_and_hover_changes() {
        let doc = cascade(
            r#"<style>
            #outer{container-type:inline-size}#control{font-size:16px}
            @container (min-width:300px){
              #control:hover{font-size:10cqi;color:red}
              #control:focus{font-size:5cqi;background:blue}
            }
            </style><div id=outer><button id=control>Control</button></div>"#,
        );
        let mut reused = doc.root.clone();
        let mut fresh = doc.root;
        let id = find_by_id(&reused, "control").unwrap().node_id;
        for root in [&mut reused, &mut fresh] {
            find_mut(root, "outer").layout.content_rect.w = 500.0;
        }
        let mut prepared = crate::css::container::PreparedContainerCascade::new(&doc.stylesheet);
        let (mut reused_applied, mut fresh_applied) = (HashMap::new(), HashMap::new());
        for (hovered, focused, expected) in [
            (false, false, 16.0),
            (true, false, 50.0),
            (true, true, 25.0),
            (false, true, 25.0),
            (false, false, 16.0),
        ] {
            let hover = if hovered {
                std::collections::HashSet::from([id])
            } else {
                std::collections::HashSet::new()
            };
            compare_prepared_pass(
                &mut prepared,
                &doc.stylesheet,
                &mut reused,
                &mut fresh,
                &mut reused_applied,
                &mut fresh_applied,
                if focused { id } else { 0 },
                &hover,
            );
            assert_eq!(
                find_by_id(&reused, "control").unwrap().style.font.font_size,
                CssLength::Px(expected)
            );
        }
    }
}

/// css-values-4 §6.1.1 `rlh` in `@container style()`: the query resolves it
/// against the root's computed line height (25px here).
#[test]
fn container_style_queries_resolve_rlh_against_the_root_line_height() {
    let doc = parse_and_layout(
        "<style>html{font-size:20px;line-height:25px}\
         #c{padding-left:50px}\
         #a,#b{color:red}\
         @container style(padding-left: 2rlh){#a{color:green}}\
         @container style(padding-left: 1rlh){#b{color:green}}</style>\
         <div id=c><span id=a>a</span><span id=b>b</span></div>",
        400.0,
    );
    let color = |id: &str| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().style.text.color;
    assert_eq!(color("a"), Color::rgb(0, 128, 0), "50px == 2rlh");
    assert_eq!(color("b"), Color::rgb(255, 0, 0), "50px != 1rlh");
}

/// WPT `pseudo-elements-002` (static part): `@container` rules for
/// `::before`/`::after`/`::marker` apply, and a pseudo-element queries its
/// originating element as a container (css-conditional-5 §2.2).
#[test]
fn container_rules_for_pseudo_elements_query_the_originating_element() {
    let doc = parse_and_layout(r#"<style>
        .c{container-type:inline-size}
        @container (max-width:100px){#c1::before{content:"PASS"} #c3::after{content:"PASS"}}
        @container (min-width:150px){#c1::before{content:"FAIL"} #c2::before{content:"WIDE"}}
        #outer{container-type:inline-size;width:300px}
        @container (min-width:250px){#inner::before{content:"OUTER"} li::marker{color:green}}
        </style>
        <div id=c1 class=c style="width:100px"></div><div id=c2 class=c style="width:200px"></div>
        <div id=c3 class=c style="width:100px"></div>
        <div id=outer><div id=inner></div><ol><li id=li>x</li></ol></div>"#, 800.0);
    let style = |id: &str| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().style.clone();
    assert_eq!(style("c1").before_content, "PASS");
    assert_eq!(style("c2").before_content, "WIDE");
    assert_eq!(style("c3").after_content, "PASS");
    assert_eq!(style("inner").before_content, "OUTER");
    let marker = style("li").marker_style.clone().expect("marker style");
    assert_eq!(marker.text.color, Color::rgb(0, 128, 0));
    let generated = find_box(&doc.root, &|node| node.tag == "::before"
        && node.style.before_content == "PASS");
    assert!(generated.is_some() || style("c1").before_style.is_some());
}

/// WPT `query-style-color` (first half): every element is a style
/// container, so `.x::before` in `@container style(--c: black)` reads the
/// originating element's `--c`; a registered `<color>` compares computed
/// values (`#000`, `rgb(0 0 0)`, `color(srgb 0 0 0)` all equal `black`).
#[test]
fn style_queries_compare_registered_custom_properties_by_computed_value() {
    let doc = parse_and_layout(r#"<style>
        @property --c { syntax: "<color>"; initial-value: transparent; inherits: true; }
        @property --n { syntax: "<length>"; initial-value: 0px; inherits: false; }
        .x::before{content:"";background:red}
        @container style(--c: black){ .x::before{background:green} }
        .y{color:red}
        @container style(--n: 1in){ .y{color:green} }
        .z{color:green}
        @container style(--n){ .z{color:red} }
        .w{color:red}
        @container style(--d: black){ .w{color:green} }
        </style>
        <div id=a class=x style="--c: black"></div>
        <div id=b class=x style="--c: #000"></div>
        <div id=c class=x style="--c: rgb(calc(5 - 5) 0 0)"></div>
        <div id=d class=x style="--c: color(srgb 0 0 0)"></div>
        <div id=e class=x style="--c: white"></div>
        <div style="--n: 96px"><div id=f class=y></div></div>
        <div style="--n: 0px"><div id=g class=z></div></div>
        <div style="--d: #000"><div id=h class=w></div></div>"#, 800.0);
    let style = |id: &str| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().style.clone();
    let green = Color::rgb(0, 128, 0);
    for id in ["a", "b", "c", "d"] {
        let before = style(id).before_style.clone().expect("before style");
        assert_eq!(before.background.background_color, green, "{id}");
    }
    let before = style("e").before_style.clone().unwrap();
    assert_eq!(before.background.background_color, Color::rgb(255, 0, 0));
    assert_eq!(style("f").text.color, green, "registered lengths compare computed px");
    assert_eq!(style("g").text.color, green, "a registered property at its initial value is false");
    // Unregistered properties keep token comparison: `#000` is not `black`.
    assert_eq!(style("h").text.color, Color::rgb(255, 0, 0));
}

/// css-contain-2 §3.2 (WPT `contain-size-replaced-001…006`): a
/// size-contained replaced element has natural size 0×0 and no natural
/// ratio; `contain-intrinsic-size` replaces the zero.
#[test]
fn size_contained_replaced_elements_have_zero_natural_size() {
    let doc = parse_and_layout(r#"<style>body{margin:0} *{contain:size} body,html{contain:none}
        .cis{contain-intrinsic-size:40px 20px}</style>
        <canvas id=canvas></canvas><iframe id=iframe style="border:0"></iframe><video id=video></video>
        <svg id=svg width=100 viewBox="0 0 50 50"></svg><canvas id=sized class=cis></canvas>
        <div style="container-type:size;display:inline-block"></div><canvas id=float style="float:left;width:min-content;height:min-content"></canvas>"#, 800.0);
    let size = |id: &str| {
        let rect = doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().layout.content_rect;
        (rect.w, rect.h)
    };
    assert_eq!(size("canvas"), (0.0, 0.0));
    assert_eq!(size("iframe"), (0.0, 0.0));
    assert_eq!(size("video"), (0.0, 0.0));
    assert_eq!(size("svg"), (100.0, 0.0), "the viewBox ratio no longer transfers the width");
    assert_eq!(size("sized"), (40.0, 20.0));
    assert_eq!(size("float"), (0.0, 0.0));
}

/// css-contain-2 §3.3 (WPT `contain-layout-ink-overflow-013…020`): the
/// contents of a layout-contained box are ink overflow, so they do not
/// extend an ancestor scroller's scrollable overflow; its own box does.
#[test]
fn layout_contained_contents_are_ink_overflow_for_ancestors() {
    for (contain, expect_wide) in [("layout", false), ("none", true)] {
        let doc = parse_and_layout(&format!(r#"<style>body{{margin:0}}
            #outer{{width:100px;height:100px;overflow:auto;font:20px/20px monospace}}
            #inner{{contain:{contain};width:50px;height:50px;white-space:nowrap}}
            #inner > div{{width:400px;height:300px}}</style>
            <div id=outer><div id=inner><div></div></div></div>"#), 800.0);
        let outer = doc.get_node(doc.get_element_by_id("outer").unwrap()).unwrap();
        assert_eq!(outer.layout.scroll_width > 200.0, expect_wide, "{contain}: {}", outer.layout.scroll_width);
        assert_eq!(outer.layout.scroll_height > 200.0, expect_wide, "{contain}: {}", outer.layout.scroll_height);
    }
}

/// A query-only pseudo-element paint survives hover replay and class
/// changes: the base is red and only the `@container` rule makes it green.
#[test]
fn container_pseudo_rules_survive_hover_and_class_restyles() {
    let mut doc = crate::html::parse_html(r#"<style>body{margin:0}
        #outer{width:200px;height:100px;container-type:inline-size;color:red}
        #outer:hover{color:blue}#target{width:80px}
        #target::before{content:"Badge";display:block;width:40px;height:20px;background:red}
        @container (min-width:150px){#target::before{background-color:green}}
        </style><div id=outer><div id=target></div></div>"#);
    let mut engine = crate::layout::LayoutEngine::new();
    engine.viewport_h = 300.0;
    engine.layout(&mut doc, 400.0);
    let green = Color::rgb(0, 128, 0);
    let before = |doc: &Document| {
        let id = doc.get_element_by_id("target").unwrap();
        doc.get_node(id).unwrap().style.before_style.as_ref().unwrap().background.background_color
    };
    assert_eq!(before(&doc), green);
    for point in [(10.0, 40.0), (390.0, 290.0)] {
        doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
        engine.layout(&mut doc, 400.0);
        assert_eq!(before(&doc), green, "{point:?}");
    }
    let target = doc.get_element_by_id("target").unwrap();
    doc.set_attribute(target, "class", "changed");
    engine.layout(&mut doc, 400.0);
    assert_eq!(before(&doc), green, "class change");
}

/// A size-contained shrink-to-fit scroller is as wide as an empty one: its
/// classic vertical scrollbar gutter (WPT `contain-size-inline-block-002`).
#[test]
fn size_contained_scroller_keeps_its_scrollbar_gutter() {
    let html = |contain: &str| format!(r#"<style>body{{margin:0}}
        #t{{display:inline-block;overflow:scroll;scrollbar-width:auto;{contain}}}</style>
        <div id=t>{}</div>"#, if contain.is_empty() { "" } else { "<div style='width:100px;height:100px'></div>" });
    let width = |html: String| {
        let doc = parse_and_layout(&html, 800.0);
        doc.get_node(doc.get_element_by_id("t").unwrap()).unwrap().layout.border_rect.w
    };
    assert_eq!(width(html("contain:size")), width(html("")));
}

/// WPT `font-relative-units`: `em`/`rem` (and other relative lengths) in a
/// size feature resolve against the query container's computed values, not
/// the media-query initial font size.
#[test]
fn size_query_font_units_use_the_container_font() {
    let doc = parse_and_layout(r#"<style>:root{font-size:10px}
        #c{container-type:inline-size;width:100px;font-size:100px}
        .t{color:red}
        @container (width: 1em){ #a{color:green} }
        @container (width: 10rem){ #b{color:green} }
        @container (width: 6.25em){ #x{color:green} }
        </style><div id=c><div id=a class=t></div><div id=b class=t></div><div id=x class=t></div></div>"#, 800.0);
    let color = |id: &str| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().style.text.color;
    assert_eq!(color("a"), Color::rgb(0, 128, 0));
    assert_eq!(color("b"), Color::rgb(0, 128, 0));
    assert_eq!(color("x"), Color::rgb(255, 0, 0), "6.25em is 625px here, not 100px");
}

/// css-cascade defaulting keywords as `style()` query values name the
/// container's parent's value (`unset` is `inherit` for custom properties and
/// inherited registrations, `initial` otherwise), and a registered value's
/// container units resolve against the container's own query containers
/// (WPT `custom-property-style-queries`: `inherit`, `unset`, `50cqi`).
#[test]
fn style_query_values_inherit_unset_and_container_units_use_the_containers_scope() {
    let doc = parse_and_layout(r#"<style>
        @property --len{syntax:"<length>";inherits:false;initial-value:10px}
        @property --inh{syntax:"<length>";inherits:true;initial-value:10px}
        .t{color:red}
        #g{--i:baz;--i-no:baz;--inh:30px}
        #p{--i-no:bar;--u-no:baz;--len:100px}
        #sz{container-type:inline-size;width:200px}
        @container style(--i: inherit){ #a{color:green} }
        @container not style(--i-no: inherit){ #b{color:green} }
        @container style(--u: unset){ #c{color:green} }
        @container not style(--u-no: unset){ #d{color:green} }
        @container style(--len: 50cqi){ #e{color:green} }
        @container style(--len: unset){ #f{color:green} }
        @container style(--inh: unset){ #h{color:green} }
        @container style(--inh: inherit){ #i{color:green} }
        </style><div id=sz><div id=g><div id=p><div id=a class=t></div><div id=b class=t></div>
        <div id=c class=t></div><div id=d class=t></div><div id=e class=t></div><div id=f class=t></div>
        <div id=h class=t></div><div id=i class=t></div></div></div></div>"#, 800.0);
    let color = |id: &str| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().style.text.color;
    for id in ["a", "b", "c", "d", "e", "h", "i"] { assert_eq!(color(id), Color::rgb(0, 128, 0), "{id}"); }
    // `--len` is not inherited: `unset` is its initial 10px, not the 100px set on the container.
    assert_eq!(color("f"), Color::rgb(255, 0, 0), "f");
}

/// A registered `<color>` declared as `light-dark()` computes with the
/// element's own `color-scheme`, so `style()` sees the dark colour under
/// `color-scheme: dark` (WPT `registered-color-style-queries`).
#[test]
fn registered_light_dark_values_follow_the_containers_color_scheme() {
    let doc = parse_and_layout(r#"<style>
        @property --reg-color{syntax:"<color>";inherits:false;initial-value:red}
        .t{color:red}
        #light{color-scheme:light} #dark{color-scheme:dark} #inherited{color-scheme:dark}
        .container{--reg-color:light-dark(white, black)}
        @container style(--reg-color: white){ #t1{color:green} }
        @container style(--reg-color: black){ #t2{color:green} #t3{color:green} }
        </style><div id=light class=container><div id=t1 class=t></div></div>
        <div id=dark class=container><div id=t2 class=t></div></div>
        <div id=inherited><div class=container><div id=t3 class=t></div></div></div>"#, 800.0);
    let color = |id: &str| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().style.text.color;
    for id in ["t1", "t2", "t3"] { assert_eq!(color(id), Color::rgb(0, 128, 0), "{id}"); }
    let dark = doc.get_node(doc.get_element_by_id("dark").unwrap()).unwrap();
    assert_eq!(dark.style.custom_props.get("--reg-color").map(|v| v.trim().to_string()),
        Some("rgba(0, 0, 0, 1)".into()));
}

/// WPT `custom-property-style-queries` (static part): `!important` is not
/// part of the queried value, and an unregistered property's initial value
/// is the guaranteed-invalid value, which `initial` and an unsubstitutable
/// `var()` name.
#[test]
fn style_queries_handle_important_initial_and_invalid_var() {
    let doc = parse_and_layout(r#"<style>
        .t{color:red}
        #p{--foo:bar;--explicit:initial}
        @container style(--foo: bar !important){ #a{color:green} }
        @container style(--missing: initial){ #b{color:green} }
        @container style(--explicit: initial){ #c{color:green} }
        @container style(--missing: var(--unknown)){ #d{color:green} }
        @container style(--foo: initial){ #e{color:green} }
        @container style(--foo: var(--unknown)){ #f{color:green} }
        </style><div id=p><div id=a class=t></div><div id=b class=t></div><div id=c class=t></div>
        <div id=d class=t></div><div id=e class=t></div><div id=f class=t></div></div>"#, 800.0);
    let color = |id: &str| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().style.text.color;
    for id in ["a", "b", "c", "d"] { assert_eq!(color(id), Color::rgb(0, 128, 0), "{id}"); }
    for id in ["e", "f"] { assert_eq!(color(id), Color::rgb(255, 0, 0), "{id}"); }
}

/// A size container's query size is its content box less the scrollbars it
/// always shows (`overflow: scroll`, `scrollbar-gutter: stable`); an `auto`
/// bar depends on the contents the query decides, so it does not shrink the
/// size (Chrome 156; WPT `scrollbar-container-units-block/-inline`).
#[test]
fn container_query_sizes_exclude_always_present_scrollbars() {
    let doc = parse_and_layout(r#"<style>
        .c{container-type:size;width:100px;height:100px;display:inline-block}
        .c>div{width:200px;height:200px}
        #a{overflow-x:scroll}#b{overflow-x:auto}#c{overflow-y:scroll}#d{overflow-y:auto}
        #e{overflow:auto;scrollbar-gutter:stable}
        #a>div{height:100cqh}#c>div{width:100cqw}
        .t{color:red}
        @container (height: 90px){ #a>div{color:green} }
        @container (height: 100px){ #b>div{color:green} }
        @container (width: 90px){ #c>div,#e>div{color:green} }
        @container (width: 100px){ #d>div{color:green} }
        </style><div id=a class=c><div class=t></div></div><div id=b class=c><div class=t></div></div>
        <div id=c class=c><div class=t></div></div><div id=d class=c><div class=t></div></div>
        <div id=e class=c><div class=t></div></div>"#, 800.0);
    for id in ["a", "b", "c", "d", "e"] {
        let container = doc.get_element_by_id(id).unwrap();
        let child = doc.get_node(container).unwrap().children.iter()
            .find(|child| child.is_element()).unwrap();
        assert_eq!(child.style.text.color, Color::rgb(0, 128, 0), "#{id}");
        let (w, h) = crate::css::container::query_content_size(doc.get_box_by_id(container).unwrap());
        let expected = match id { "a" => (100.0, 90.0), "c" | "e" => (90.0, 100.0), _ => (100.0, 100.0) };
        assert_eq!((w, h), expected, "#{id}");
        // Container units measure the same size (WPT `scrollbar-container-units-*`).
        let child = doc.get_box_by_id(container).unwrap().children.iter().find(|c| c.is_element()).unwrap();
        if id == "a" { assert_eq!(child.layout.border_rect.h, 90.0, "100cqh under overflow-x: scroll"); }
        if id == "c" { assert_eq!(child.layout.border_rect.w, 90.0, "100cqw under overflow-y: scroll"); }
    }
}

/// An `<svg>` root is a size container for its `<foreignObject>` contents,
/// and a size container INSIDE the foreignObject answers queries too: the
/// foreignObject is a layout root in the main tree (`layout::foreign_object`),
/// so its content has a laid-out size (WPT `svg-foreignobject-child-container`).
#[test]
fn svg_roots_are_size_containers_for_foreign_object_contents() {
    let doc = parse_and_layout(r#"<style>svg{display:block;width:200px;height:200px;container-type:size}
        #container{width:100px;height:100px;container-type:size}
        @container (width = 100px){ #inner{color:green} }
        @container (width = 200px){ #outer{color:green} }
        </style><svg><foreignObject><div id=container><div id=inner>Green</div></div>
        <div id=outer>Green</div></foreignObject></svg>"#, 800.0);
    let color = |id: &str| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().style.text.color;
    assert_eq!(color("outer"), Color::rgb(0, 128, 0), "the svg root is a 200px container");
    assert_eq!(color("inner"), Color::rgb(0, 128, 0), "#container inside the foreignObject is a 100px container");
}

/// css-contain-2 §1 / css-conditional-5: containment does not apply to SVG
/// internal elements, so a `<foreignObject>` with `container-type: size` is
/// selected as the query container but its size features are unknown (WPT
/// css-conditional `svg-foreignobject-no-size-container`, Chrome 158): neither
/// `(width = 100px)` nor its negation holds, and the outer svg's size does
/// not leak through.
#[test]
fn svg_foreign_objects_are_not_size_containers() {
    let doc = parse_and_layout(r#"<style>svg{display:block;width:200px;height:200px;container-type:size}
        foreignObject{display:block;width:100px;height:100px;container-type:size;container-name:fo}
        @container (width = 100px){ #a{color:red} }
        @container not (width = 100px){ #b{color:red} }
        @container (width = 200px){ #c{color:red} }
        @container fo style(--x: 1){ #d{color:green} }
        </style><svg><foreignObject style='--x: 1'><div id=a>A</div><div id=b>B</div><div id=c>C</div>
        <div id=d>D</div></foreignObject></svg>"#, 800.0);
    let node = |id: &str| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap();
    for id in ["a", "b", "c"] {
        assert_eq!(node(id).style.text.color, Color::rgb(0, 0, 0), "{id}: size features are unknown");
    }
    assert_eq!(node("d").style.text.color, Color::rgb(0, 128, 0), "still a named style container");
}

/// Container units at layout time skip a `<foreignObject>` with
/// `container-type: size` too: `10cqw` is 10% of the svg root's 200px
/// (Chrome 158: 20px).
#[test]
fn container_units_skip_svg_foreign_objects() {
    let doc = parse_and_layout(r#"<style>svg{display:block;width:200px;height:200px;container-type:size}
        foreignObject{display:block;width:100px;height:100px;container-type:size}
        #e{width:10cqw;height:10px}
        </style><svg><foreignObject><div id=e>E</div></foreignObject></svg>"#, 800.0);
    let rect = doc.get_node(doc.get_element_by_id("e").unwrap()).unwrap().layout.border_rect;
    assert!((rect.w - 20.0).abs() < 0.01, "{rect:?}");
}

#[test]
fn registered_colors_with_none_components_do_not_match_their_resolved_color() {
    // css-color-4 §4.4 / WPT css-conditional `query-style-color`: a `none`
    // component survives in the registered `<color>` computed value (Chrome
    // 156: `hwb(none 0% 100%)`, `color(srgb none 0 0)`), so the colour
    // renders black but is not equal to `black`.
    let doc = parse_and_layout(
        r#"<html><head><style>
          @property --c { syntax: "<color>"; initial-value: transparent; inherits: true; }
          div { border-left: 4px solid var(--c); }
          .t { color: red; }
          @container style(--c: black) { .t { color: green; } }
        </style></head><body>
          <div id="a" style="--c: hwb(none 0 100)"><span class="t">x</span></div>
          <div id="b" style="--c: hsl(none 0 0)"><span class="t">x</span></div>
          <div id="c" style="--c: color(srgb none 0 0)"><span class="t">x</span></div>
          <div id="d" style="--c: rgb(none 0 0)"><span class="t">x</span></div>
          <div id="e" style="--c: oklch(0 0 none)"><span class="t">x</span></div>
          <div id="f" style="--c: hwb(0 0 100)"><span class="t">x</span></div>
          <div id="g" style="--c: color(srgb-linear 0 0 0)"><span class="t">x</span></div>
        </body></html>"#,
        800.0,
    );
    let computed = |id: &str| find_by_id(&doc.root, id).unwrap().style.custom_props.get("--c")
        .map(|value| value.to_string()).unwrap_or_default();
    assert_eq!(computed("a"), "hwb(none 0% 100%)");
    assert_eq!(computed("b"), "hsl(none 0% 0%)");
    assert_eq!(computed("c"), "color(srgb none 0 0)");
    assert_eq!(computed("d"), "color(srgb none 0 0)");
    assert_eq!(computed("e"), "oklch(0 0 none)");
    assert_eq!(computed("f"), "rgba(0, 0, 0, 1)");
    for id in ["a", "b", "c", "d", "e", "f", "g"] {
        let div = find_by_id(&doc.root, id).unwrap();
        assert_eq!(div.style.border.border_left_color, Color::rgb(0, 0, 0), "{id} renders black");
        let text = div.children.iter().find(|child| child.tag == "span").unwrap();
        let expected = if matches!(id, "f" | "g") { Color::rgb(0, 128, 0) } else { Color::rgb(255, 0, 0) };
        assert_eq!(text.style.text.color, expected, "{id} query result");
    }
}

#[test]
fn a_later_legend_is_rendered_when_the_first_is_hidden_by_a_query() {
    // HTML §15.3.13: the rendered legend is the first legend child that is
    // not `display: none`; it shrinks to fit and sits in the border (WPT
    // css-conditional `fieldset-legend-change`). Both legends carry the same
    // text so their fit-content widths compare under a proportional font.
    let html = |width: u32| format!(r#"<html><head><style>
          body {{ margin: 0; font: 16px/20px 'Rune Cache Fixture'; }}
          fieldset {{ width: {width}px; container-type: inline-size; margin: 0; padding: 10px; border: 2px solid; }}
          @container (min-width: 300px) {{ #first {{ display: none; }} }}
        </style></head><body><fieldset id="f"><legend id="first">Legend</legend><legend id="second">Legend</legend></fieldset></body></html>"#);
    let wide = parse_and_layout(&html(400), 800.0);
    let narrow = parse_and_layout(&html(200), 800.0);
    let rect = |doc: &Document, id: &str| find_by_id(&doc.root, id).unwrap().layout.border_rect;
    let narrow_first = rect(&narrow, "first");
    let wide_second = rect(&wide, "second");
    assert!(narrow_first.w < 100.0, "the first legend shrinks to fit: {narrow_first:?}");
    assert_eq!(wide_second.y, narrow_first.y, "the promoted legend sits in the border");
    assert!((wide_second.w - narrow_first.w).abs() < 0.5, "the promoted legend shrinks to fit: {wide_second:?}");
    assert!(rect(&narrow, "second").w > 150.0, "an unrendered legend keeps the full width");
    assert_eq!(rect(&wide, "f").h, rect(&narrow, "f").h - rect(&narrow, "second").h,
        "the fieldset no longer holds a second block");
}

#[test]
fn registered_light_dark_colors_follow_the_element_color_scheme() {
    // css-color-5 §2: a registered `<color>` computes `light-dark()` with the
    // element's used color-scheme, set on the element itself or inherited
    // (WPT css-conditional `registered-color-style-queries`).
    let doc = parse_and_layout(
        r#"<html><head><style>
          @property --c { syntax: "<color>"; inherits: false; initial-value: red; }
          #light { color-scheme: light; }
          #dark, #outer { color-scheme: dark; }
          .c { --c: light-dark(white, black); }
          @container style(--c: white) { .t { color: green; } }
          @container style(--c: black) { .t { color: blue; } }
        </style></head><body>
          <div id="light" class="c"><span id="tl" class="t">x</span></div>
          <div id="dark" class="c"><span id="td" class="t">x</span></div>
          <div id="outer"><div id="inherited" class="c"><span id="ti" class="t">x</span></div></div>
          <div id="plain" class="c"><span id="tp" class="t">x</span></div>
        </body></html>"#,
        800.0,
    );
    let computed = |id: &str| find_by_id(&doc.root, id).unwrap().style.custom_props.get("--c")
        .map(|value| value.to_string()).unwrap_or_default();
    let color = |id: &str| find_by_id(&doc.root, id).unwrap().style.text.color;
    assert_eq!(computed("light"), "rgba(255, 255, 255, 1)");
    assert_eq!(computed("dark"), "rgba(0, 0, 0, 1)", "own color-scheme: dark");
    assert_eq!(computed("inherited"), "rgba(0, 0, 0, 1)", "inherited color-scheme: dark");
    assert_eq!(computed("plain"), "rgba(255, 255, 255, 1)", "normal scheme is light");
    assert_eq!(color("tl"), Color::rgb(0, 128, 0));
    assert_eq!(color("td"), Color::rgb(0, 0, 255));
    assert_eq!(color("ti"), Color::rgb(0, 0, 255));
    assert_eq!(color("tp"), Color::rgb(0, 128, 0));
    // The preliminary scheme is the one the element's own style uses.
    for id in ["light", "dark", "inherited"] {
        let style = &find_by_id(&doc.root, id).unwrap().style;
        let dark = style.text.color_scheme.contains("dark");
        assert_eq!(computed(id) == "rgba(0, 0, 0, 1)", dark, "{id}: scheme {:?}", style.text.color_scheme);
    }
}

#[test]
fn registered_light_dark_scope_cache_never_crosses_schemes() {
    // The variable-scope cache keys on the scheme a registered `light-dark()`
    // reads: siblings with the same declarations and inherited variables but
    // different parent schemes do not share a computed scope, in either
    // order, and an element's own `color-scheme` wins over its parent's.
    let computed = |doc: &crate::types::Document, id: &str| find_by_id(&doc.root, id).unwrap().style.custom_props
        .get("--c").map(|value| value.to_string()).unwrap_or_default();
    let head = r#"<html><head><style>
          @property --c { syntax: "<color>"; inherits: false; initial-value: red; }
          .dark { color-scheme: dark; } .c { --c: light-dark(white, black); }
        </style></head><body>"#;
    let (white, black) = ("rgba(255, 255, 255, 1)", "rgba(0, 0, 0, 1)");
    let dark_first = parse_and_layout(&format!("{head}<div class=dark><div id=d class=c></div></div>\
        <div><div id=n class=c></div></div>\
        <div class=dark><div id=own class=c style='color-scheme: light'></div></div></body></html>"), 800.0);
    assert_eq!(computed(&dark_first, "d"), black);
    assert_eq!(computed(&dark_first, "n"), white, "normal after dark");
    assert_eq!(computed(&dark_first, "own"), white, "own light wins over the dark parent");
    let normal_first = parse_and_layout(&format!("{head}<div><div id=n class=c></div></div>\
        <div class=dark><div id=d class=c></div></div></body></html>"), 800.0);
    assert_eq!(computed(&normal_first, "n"), white);
    assert_eq!(computed(&normal_first, "d"), black, "dark after normal");
}
