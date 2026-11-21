// Pixel-level render tests for blend modes, gradients, and layout.
#[test]
fn page_load_timings_are_opt_in() {
    const CHILD_MODE: &str = "WEBCORE_TEST_PAGE_LOAD_TIMING_MODE";
    if let Ok(mode) = std::env::var(CHILD_MODE) {
        if mode == "profile" {
            crate::profile::enable();
        }
        let document = crate::load_html("<p id=sample>A page to lay out</p>", 320.0);
        assert!(document.get_element_by_id("sample").is_some());
        return;
    }

    let executable = std::env::current_exe().unwrap();
    for (mode, expected) in [("default", false), ("profile", true)] {
        let output = std::process::Command::new(&executable)
            .args(["--exact", "--nocapture", "tests::test_render::page_load_timings_are_opt_in"])
            .env(CHILD_MODE, mode)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{mode}: {stderr}");
        for prefix in ["Parse:", "CSS wait:", "  Cascade start", "  Cascade:", "  Layout:"] {
            assert_eq!(stderr.lines().any(|line| line.starts_with(prefix)), expected,
                "{mode}: {prefix}\n{stderr}");
        }
    }
}

#[test]
fn all_unset_overlay_does_not_cover_decoded_video_pixels() {
    for scale in [1.0, 2.0] {
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp(r#"<style>
            body{margin:0}button{all:unset;cursor:pointer}
            #host{position:relative;width:100px;height:60px}
            video{position:absolute;inset:0;width:100%;height:100%;z-index:2}
            button{position:absolute;inset:0;z-index:99}
            </style><div id=host><button aria-label=Play></button><video id=movie></video></div>"#,
            140.0,100.0);
        let id = doc.get_element_by_id("movie").unwrap();
        let video = doc.find_webcore_mut(id).unwrap();
        video.image_data = Some(std::sync::Arc::new(vec![0,128,64,255].repeat(4)));
        video.image_width = 2;
        video.image_height = 2;
        video.image_data_width = 2;
        video.image_data_height = 2;
        video.media_paused = false;
        let mut pixels = Pixmap::new((140.0*scale) as u32,(100.0*scale) as u32).unwrap();
        renderer.render(&mut doc, &mut pixels, scale);
        assert_eq!(pixel(&pixels,(50.0*scale) as u32,(30.0*scale) as u32), (0,128,64,255));
    }
}

#[test]
fn captioned_table_decorations_use_grid_boxes_not_the_wrapper() {
    use crate::renderer::display_list::PaintCmd;
    use crate::renderer::display_list_builder::build_display_list_full;
    for side in ["top", "bottom"] {
        for collapse in ["separate", "collapse"] {
            let html = format!(r#"<style>
                body{{margin:0;background:white}}
                table{{width:100px;border-spacing:0;border:4px solid black;padding:3px;
                    border-collapse:{collapse};background:rgb(0,96,128);border-radius:10%}}
                caption{{caption-side:{side};height:20px;margin:6px 0 10px;background:yellow}}
                td{{height:40px;padding:0}}
                </style><table id=t><caption>Caption</caption><tr><td>Grid</td></tr></table>"#);
            let mut renderer = Renderer::new();
            let mut doc = renderer.load_html_vp(&html, 220.0, 180.0);
            let mut pixels = Pixmap::new(220, 180).unwrap();
            renderer.render(&mut doc, &mut pixels, 1.0);
            let table = crate::dom::query_selector(&doc.root, "#t").unwrap();
            let grid = table.layout.box_fragments[0];
            assert_eq!(grid.w, 100.0, "resolved border-box width: {side}/{collapse}");
            let wrapper = table.layout.border_rect;
            assert_ne!(grid, wrapper);
            let list = build_display_list_full(&doc.root, 220.0, 180.0, 0.0, 0.0,
                0, 0, &std::collections::HashSet::new(), "");
            let backgrounds: Vec<_> = list.commands.iter().filter_map(|cmd| match cmd {
                PaintCmd::FillRect {rect, color, ..} if color.r == 0 && color.g == 96 && color.b == 128 => Some(*rect),
                _ => None,
            }).collect();
            // A rounded box whose solid opaque border hides the background
            // edge paints its background one device pixel smaller (Blink's
            // bleed avoidance, `shrink_background_for_bleed`).
            let painted = if collapse == "separate" {
                let mut inset = grid;
                inset.x += 1.0; inset.y += 1.0; inset.w -= 2.0; inset.h -= 2.0;
                inset
            } else { grid };
            assert_eq!(backgrounds, [painted], "{side}/{collapse}");
            if collapse == "separate" {
                assert!(list.commands.iter().any(|cmd| matches!(cmd,
                    PaintCmd::Border {rect, radii, radii_y, ..} if *rect == grid
                        && (radii[0] - grid.w * 0.1).abs() < 0.01
                        && (radii_y[0] - grid.h * 0.1).abs() < 0.01)));
            }
            let x = (grid.x + grid.w / 2.0) as u32;
            let caption = crate::dom::query_selector(&doc.root, "caption").unwrap();
            let margin_y = if side == "top" {
                (caption.layout.border_rect.bottom() + grid.y) / 2.0
            } else {
                (grid.bottom() + caption.layout.border_rect.y) / 2.0
            };
            assert_eq!(pixel(&pixels, x, margin_y as u32), (255,255,255,255));
            renderer.render(&mut doc, &mut pixels, 1.0);
            assert_eq!(crate::dom::query_selector(&doc.root, "#t").unwrap().layout.border_rect, wrapper);
        }
    }
}

#[test]
fn captioned_table_background_origins_and_shadows_share_grid_geometry() {
    use crate::renderer::display_list::PaintCmd;
    use crate::renderer::display_list_builder::build_display_list_full;
    let mut renderer = Renderer::new();
    let doc = renderer.load_html_vp(r#"<style>body{margin:0}
        table{width:100px;border:4px solid black;padding:3px;border-spacing:0;
            background:linear-gradient(red,blue);background-origin:content-box;background-clip:padding-box;
            box-shadow:2px 3px 1px green,inset 1px 1px 1px red}
        caption{height:20px;margin-bottom:10px}td{height:40px;padding:0}</style>
        <table id=t><caption>Caption</caption><tr><td>Grid</td></tr></table>"#, 220.0, 180.0);
    let table = crate::dom::query_selector(&doc.root, "#t").unwrap();
    let (content, padding, border) = table.layout.principal_box_rects(table.used_display());
    assert_eq!(border, table.layout.box_fragments[0]);
    assert_eq!(padding.y, border.y + 4.0);
    assert_eq!(content.y, padding.y + 3.0);
    let list = build_display_list_full(&doc.root, 220.0, 180.0, 0.0, 0.0,
        0, 0, &std::collections::HashSet::new(), "");
    assert!(list.commands.iter().any(|cmd| matches!(cmd, PaintCmd::Gradient {rect, ..} if *rect == content)));
    assert!(list.commands.iter().any(|cmd| matches!(cmd, PaintCmd::BoxShadow {rect, inset:false, ..} if *rect == border)));
    assert!(list.commands.iter().any(|cmd| matches!(cmd, PaintCmd::BoxShadow {rect, inset:true, ..} if *rect == padding)));
}

#[test]
fn mixed_direction_styled_separators_keep_their_paint_advance() {
    use crate::renderer::display_list_builder::build_display_list_full_with_font_system;
    use crate::renderer::display_list::PaintCmd;
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(
        "<style>body{margin:0;font:16px Arial}p{margin:0}</style><p><b>English</b>&nbsp;<b>·</b> <a>Ænglisc</a>&nbsp;<b>·</b> <bdi dir=rtl>العربية</bdi></p>",
        700.0, 100.0,
    );
    let mut pixels = Pixmap::new(700, 100).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    let list = build_display_list_full_with_font_system(
        &doc.root, 700.0, 100.0, 0.0, 0.0, 0, 0,
        &std::collections::HashSet::new(), "", Some(&mut renderer.font_system),
    );
    let english = list.commands.iter().find_map(|cmd| match cmd {
        PaintCmd::Text { text, x, font_size, font_weight, font_style, font_family, .. } if text == "English" => {
            Some((*x, *font_size, *font_weight, *font_style, font_family.clone()))
        }
        _ => None,
    }).unwrap();
    let dot = list.commands.iter().find_map(|cmd| match cmd {
        PaintCmd::Text { text, x, .. } if text == "·" => Some(*x),
        _ => None,
    }).unwrap();
    let next_link = list.commands.iter().find_map(|cmd| match cmd {
        PaintCmd::Text { text, x, .. } if text == "Ænglisc" => Some(*x),
        _ => None,
    }).unwrap();
    let width = crate::layout::inline_layout::measure_text_width_weighted(
        "English", english.1, Some(&mut renderer.font_system),
        crate::types::FontWeight::Value(english.2 as u16),
        crate::types::FontStyle::Normal, 1.0, &english.4, 100.0,
    );
    assert!(dot - english.0 - width > 2.0, "NBSP before styled separator disappeared: {dot} - {} - {width}", english.0);
    assert!(next_link - dot > 7.0, "space after styled separator disappeared: {next_link} - {dot}");
}

#[test]
fn negative_outline_offsets_keep_each_axis_renderable() {
    use crate::types::CssLength;
    let mut style = crate::types::ComputedStyle::default();
    style.border.outline_width = CssLength::Px(6.0);
    style.border.outline_offset = CssLength::Px(-30.0);
    let border = crate::types::Rect::new(40.0, 40.0, 80.0, 40.0);
    let initial = crate::types::ComputedStyle::INITIAL_FONT_SIZE_PX;
    let context = crate::types::TransformCtx { font_px: initial, root_font_px: initial, viewport_w: 400.0, viewport_h: 300.0 };
    assert_eq!(style.outline_geometry(border, context).rect, crate::types::Rect::new(64.0, 54.0, 32.0, 12.0));
    style.border.outline_offset = CssLength::Px(-100.0);
    assert_eq!(style.outline_geometry(border, context).rect, crate::types::Rect::new(74.0, 54.0, 12.0, 12.0));
}

#[test]
fn outline_geometry_resolves_viewport_lengths_once_in_paint_context() {
    let mut style = crate::types::ComputedStyle::default();
    crate::css::apply_property(&mut style, "outline", "calc(1vw + 1px) solid red");
    crate::css::apply_property(&mut style, "outline-offset", "1vh");
    let initial = crate::types::ComputedStyle::INITIAL_FONT_SIZE_PX;
    let border = crate::types::Rect::new(40.0,40.0,80.0,40.0);
    let outline = style.outline_geometry(border, crate::types::TransformCtx {
        font_px: initial, root_font_px: initial, viewport_w: 400.0, viewport_h: 300.0,
    });
    assert_eq!(outline.width, 5.0);
    assert_eq!(outline.offset, 3.0);
    assert_eq!(outline.rect, crate::types::Rect::new(32.0,32.0,96.0,56.0));
}

#[test]
fn rounded_outline_relief_styles_keep_their_light_and_dark_bands() {
    for style in ["groove", "ridge", "inset", "outset"] {
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp(&format!("<style>body{{margin:0;background:white}}div{{position:absolute;left:40px;top:40px;width:80px;height:40px;border-radius:12px;outline:6px {style} rgb(180,100,50);outline-offset:4px}}</style><div></div>"), 160.0, 120.0);
        let mut pixels = Pixmap::new(160, 120).unwrap();
        renderer.render(&mut doc, &mut pixels, 1.0);
        let outer_top = pixels.pixel(80, 31).unwrap().red();
        let inner_top = pixels.pixel(80, 34).unwrap().red();
        let bottom = pixels.pixel(80, 88).unwrap().red();
        match style {
            "groove" => assert!(outer_top < inner_top),
            "ridge" => assert!(outer_top > inner_top),
            "inset" => {
                assert!(outer_top < bottom);
                assert!(pixels.pixel(115, 35).unwrap().red() < pixels.pixel(125, 45).unwrap().red());
            }
            "outset" => {
                assert!(outer_top > bottom);
                assert!(pixels.pixel(115, 35).unwrap().red() > pixels.pixel(125, 45).unwrap().red());
            }
            _ => unreachable!(),
        }
    }
}

#[test]
fn outline_patterns_stay_inside_outer_bounds_at_each_dpr() {
    for scale in [1.0, 2.0] {
        for style in ["solid", "dashed", "dotted", "double"] {
            let mut renderer = Renderer::new();
            let mut doc = renderer.load_html_vp(&format!("<style>body{{margin:0;background:white}}div{{position:absolute;left:40px;top:40px;width:80px;height:40px;border-radius:0;outline:6px {style} red;outline-offset:4px}}</style><div></div>"), 160.0, 120.0);
            let mut pixels = Pixmap::new((160.0 * scale) as u32, (120.0 * scale) as u32).unwrap();
            renderer.render(&mut doc, &mut pixels, scale);
            let red = |x: f32, y: f32| {
                let pixel = pixels.pixel(((x + 0.5) * scale) as u32, ((y + 0.5) * scale) as u32).unwrap();
                pixel.red() > 200 && pixel.green() < 50 && pixel.blue() < 50
            };
            assert!(!red(80.0, 29.0), "{style} outline escapes its outer edge at {scale}x");
            assert!(!red(80.0, 37.0), "{style} outline fills its offset gap at {scale}x");
            match style {
                "solid" => {
                    assert!((48..112).all(|x| red(x as f32, 33.0)));
                    assert!(red(31.0, 31.0), "zero border radius must retain square outline corners");
                }
                "dashed" | "dotted" => {
                    let ink = (48..112).filter(|&x| red(x as f32, 33.0)).count();
                    assert!(ink > 0 && ink < 64, "{style} must contain ink and gaps, ink={ink} DPR={scale}");
                }
                "double" => {
                    assert!(red(80.0, 30.0) && red(80.0, 35.0));
                    assert!(!red(80.0, 32.0), "double outline must leave its middle stripe empty");
                }
                _ => unreachable!(),
            }
        }
    }
}

#[test]
fn text_beside_top_aligned_atomic_boxes_keeps_its_own_line_height() {
    for display in ["inline-block", "inline-flex", "inline-grid"] {
        for scale in [1.0, 2.0] {
            let mut renderer = Renderer::new();
            let mut render = |inner: &str| {
                let mut doc = renderer.load_html_vp(&format!("<style>body{{margin:0;background:white;font:16px Arial}}.row{{line-height:20px}}.box{{display:{display};vertical-align:top;width:40px;height:80px;background:blue}}</style><div class=row>{inner}</div>"), 200.0, 100.0);
                let mut pixels =
                    Pixmap::new((200.0 * scale) as u32, (100.0 * scale) as u32).unwrap();
                renderer.render(&mut doc, &mut pixels, scale);
                pixels
            };
            let normal = render("text");
            let tall = render("text <span class=box></span>");
            assert!(
                (0..(20.0 * scale) as u32).any(|y| (0..(20.0 * scale) as u32).any(|x| {
                    let pixel = normal.pixel(x, y).unwrap();
                    pixel.red() < 128
                        && pixel.green() < 128
                        && pixel.blue() < 128
                        && pixel.alpha() > 0
                })),
                "control must actually paint text: {display}/{scale}"
            );
            for y in 0..(20.0 * scale) as u32 {
                for x in 0..(20.0 * scale) as u32 {
                    assert_eq!(
                        normal.pixel(x, y),
                        tall.pixel(x, y),
                        "{display}/{scale} at {x},{y}"
                    );
                }
            }
        }
    }
}

#[test]
fn accent_color_reaches_native_control_pixels_and_respects_appearance_none() {
    for markup in [
        r#"<input type="checkbox" checked>"#,
        r#"<input type="radio" checked>"#,
        r#"<input type="range" value="50">"#,
        r#"<progress value=".5" max="1"></progress>"#,
    ] {
        for scale in [1.0, 2.0] {
            for none in [false, true] {
                let mut renderer = Renderer::new();
                let appearance = if none { "appearance:none;" } else { "" };
                // An author `border` on a progress bar would devolve it to
                // primitive appearance (css-ui-4 §7.2); checkboxes, radios and
                // sliders keep native appearance with one.
                let mut doc = renderer.load_html_vp(&format!("<style>body{{margin:0;background:white}}input,progress{{position:absolute;left:10px;top:10px;width:80px;height:30px;padding:0;accent-color:red;{appearance}}}input{{border:0}}</style>{markup}"), 110.0, 60.0);
                let mut pixels =
                    Pixmap::new((110.0 * scale) as u32, (60.0 * scale) as u32).unwrap();
                renderer.render(&mut doc, &mut pixels, scale);
                let red = pixels
                    .pixels()
                    .iter()
                    .filter(|p| p.red() > 200 && p.green() < 30 && p.blue() < 30)
                    .count();
                assert_eq!(
                    red > 10,
                    !none,
                    "{markup} appearance:none={none} {scale}x red pixels={red}"
                );
            }
        }
    }
    assert_eq!(
        crate::widgets::accent_contrast(crate::types::Color::BLACK),
        (255, 255, 255, 255)
    );
    assert_eq!(
        crate::widgets::accent_contrast(crate::types::Color::WHITE),
        (59, 59, 59, 255)
    );
}

#[test]
fn generated_gradient_masks_share_alpha_luminance_and_repeating_paint() {
    let red = (255, 0, 0, 255);
    let white = (255, 255, 255, 255);
    for (image, mode, points) in [
        (
            "linear-gradient(to right, transparent 50%, black 50%)",
            "alpha",
            vec![(20, 30, white), (80, 30, red)],
        ),
        (
            "linear-gradient(to right, black 50%, white 50%)",
            "luminance",
            vec![(20, 30, white), (80, 30, red)],
        ),
        (
            "linear-gradient(black, white)",
            "alpha",
            vec![(20, 30, red), (80, 30, red)],
        ),
        (
            "repeating-linear-gradient(to right, black 0px, black 10px, transparent 10px, transparent 20px)",
            "alpha",
            vec![(5, 30, red), (15, 30, white), (25, 30, red)],
        ),
        (
            "radial-gradient(circle at center, black 20px, transparent 20px)",
            "alpha",
            vec![(50, 30, red), (5, 5, white)],
        ),
        (
            "linear-gradient(black, black), linear-gradient(black, black)",
            "alpha",
            vec![(20, 30, red)],
        ),
    ] {
        for scale in [1.0, 2.0] {
            let mut renderer = Renderer::new();
            let mut doc = renderer.load_html_vp(&format!("<style>body{{margin:0;background:white}}#target{{width:100px;height:60px;background:red;mask-image:{image};mask-mode:{mode}}}</style><div id=target></div>"), 120.0, 80.0);
            let mut pixels = Pixmap::new((120.0 * scale) as u32, (80.0 * scale) as u32).unwrap();
            renderer.render(&mut doc, &mut pixels, scale);
            for &(x, y, expected) in &points {
                assert_eq!(
                    pixel(
                        &pixels,
                        (x as f32 * scale) as u32,
                        (y as f32 * scale) as u32
                    ),
                    expected,
                    "{image}, {mode} at {scale}x ({x},{y})"
                );
            }
        }
    }
}

#[test]
fn gradient_mask_current_color_remains_live_and_none_clears_it() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp("<style>body{margin:0;background:white}#target{width:100px;height:60px;background:red;color:white;mask-image:linear-gradient(currentColor, currentColor);mask-mode:luminance}</style><div id=target></div>", 120.0, 80.0);
    let id = doc.get_element_by_id("target").unwrap();
    let mut pixels = Pixmap::new(120, 80).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    assert_eq!(pixel(&pixels, 20, 30), (255, 0, 0, 255));
    doc.set_style_property(id, "color", "black");
    renderer.invalidate_display_list();
    renderer.layout_engine().layout(&mut doc, 120.0);
    renderer.render(&mut doc, &mut pixels, 1.0);
    assert_eq!(pixel(&pixels, 20, 30), (255, 255, 255, 255));
    doc.set_style_property(id, "mask-image", "none");
    renderer.invalidate_display_list();
    renderer.layout_engine().layout(&mut doc, 120.0);
    renderer.render(&mut doc, &mut pixels, 1.0);
    assert_eq!(pixel(&pixels, 20, 30), (255, 0, 0, 255));
    assert!(
        doc.get_node(id)
            .unwrap()
            .style
            .rare()
            .mask_gradient
            .is_none()
    );
}

#[test]
fn image_set_zero_resolution_does_not_paint_retained_background_pixels() {
    for scale in [1.0, 2.0] {
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp("<style>body{margin:0;background:white}#target{width:80px;height:40px;background-image:url(previous.png);background-image:image-set(url(zero.png) 0x)}</style><div id=target></div>", 100.0, 60.0);
        let node = crate::dom::query_selector_mut(&mut doc.root, "#target").unwrap();
        node.bg_image_data = Some(std::sync::Arc::new(vec![255, 0, 0, 255]));
        node.bg_image_width = 1;
        node.bg_image_height = 1;
        let mut pixels = Pixmap::new((100.0 * scale) as u32, (60.0 * scale) as u32).unwrap();
        renderer.render(&mut doc, &mut pixels, scale);
        assert_eq!(
            pixel(&pixels, (20.0 * scale) as u32, (20.0 * scale) as u32),
            (255, 255, 255, 255)
        );
    }
}

#[test]
fn image_set_invalid_mask_is_transparent_rather_than_no_mask() {
    for source in [
        "image-set(url(zero.png) 0x)",
        "image-set(url(negative.png) calc(-1dppx))",
        "image-set(url(unsupported.png) type('application/unknown'))",
        "none, image-set(url(zero.png) 0x)",
    ] {
        for scale in [1.0, 2.0] {
            let mut renderer = Renderer::new();
            let mut doc = renderer.load_html_vp(&format!("<style>body{{margin:0;background:white}}#target{{width:80px;height:40px;background:red;mask-image:{source}}}#child{{width:40px;height:40px;background:blue}}</style><div id=target><div id=child></div></div>"), 100.0, 60.0);
            let mut pixels = Pixmap::new((100.0 * scale) as u32, (60.0 * scale) as u32).unwrap();
            renderer.render(&mut doc, &mut pixels, scale);
            assert_eq!(
                pixel(&pixels, (20.0 * scale) as u32, (20.0 * scale) as u32),
                (255, 255, 255, 255),
                "{source} at {scale}x"
            );
        }
    }
}

#[test]
fn native_control_scrollbars_paint_only_when_content_overflows() {
    for scale in [1.0, 2.0] {
        for overflow in ["auto", "hidden"] {
            for control in [
                "<select id=control size=2 multiple><option>A</option><option>B</option><option>C</option><option>D</option><option>E</option><option>F</option></select>",
                "<textarea id=control rows=2>A\nB\nC\nD\nE\nF</textarea>",
            ] {
                let mut renderer = Renderer::new();
                let mut doc = renderer.load_html_vp(&format!(
                    "<style>body{{margin:0;background:white}}#control{{display:block;width:150px;height:40px;padding:0;border:0;background:white;overflow:{overflow};scrollbar-color:red lime}}</style>{control}"
                ), 200.0, 80.0);
                let id = doc.get_element_by_id("control").unwrap();
                let node = doc.get_node(id).unwrap();
                assert!(node.layout.scroll_height > node.layout.content_rect.h);
                let rect = node.layout.padding_rect;
                let width = node.style.scrollbar_width_px();
                let mut pixels =
                    Pixmap::new((200.0 * scale) as u32, (80.0 * scale) as u32).unwrap();
                renderer.render(&mut doc, &mut pixels, scale);
                let sample = |y| {
                    pixel(
                        &pixels,
                        ((rect.x + rect.w - width / 2.0) * scale) as u32,
                        ((rect.y + y) * scale) as u32,
                    )
                };
                assert_eq!(
                    sample(30.0),
                    if overflow == "auto" {
                        (0, 255, 0, 255)
                    } else {
                        (255, 255, 255, 255)
                    },
                    "{control}: scrollbar track at {scale}x, overflow:{overflow}"
                );
                if overflow == "auto" {
                    assert_eq!(sample(5.0), (255, 0, 0, 255), "native scrollbar thumb");
                }
            }
        }
    }
}

#[test]
fn listbox_native_content_preserves_css_background() {
    for scale in [1.0, 2.0] {
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp(
            "<style>body{margin:0;background:white}select{width:150px;height:100px;padding:0;border:0;background:rgb(20,60,80);color:white}</style><select size=4 multiple><option>A</option></select>",
            200.0, 120.0);
        let mut pixels = Pixmap::new((200.0 * scale) as u32, (120.0 * scale) as u32).unwrap();
        renderer.render(&mut doc, &mut pixels, scale);
        assert_eq!(
            pixel(&pixels, (100.0 * scale) as u32, (70.0 * scale) as u32),
            (20, 60, 80, 255),
            "native listbox content must not repaint an author background white"
        );
    }
}

#[test]
fn temporal_label_font_does_not_change_with_control_width() {
    for scale in [1.0, 2.0] {
        let mut widths = Vec::new();
        for width in [180, 300] {
            let mut renderer = Renderer::new();
            let mut doc = renderer.load_html_vp(&format!(
                "<style>body{{margin:0;background:white}}input{{display:block;width:{width}px;\
                 height:40px;padding:0;border:0;font:20px sans-serif;color:red;background:white}}</style>\
                 <input type='datetime-local' value='2026-10-05T12:30'>"
            ), 360.0, 80.0);
            let mut pixels = Pixmap::new((360.0 * scale) as u32, (80.0 * scale) as u32).unwrap();
            renderer.render(&mut doc, &mut pixels, scale);
            // Compare only the date prefix, away from the trailing picker clipping.
            let signature: Vec<_> = (0..(100.0 * scale) as u32)
                .flat_map(|x| {
                    let pixels = &pixels;
                    (0..pixels.height()).map(move |y| {
                        let (r, g, b, a) = pixel(pixels, x, y);
                        r > 100 && g < 100 && b < 100 && a > 100
                    })
                })
                .collect();
            assert!(
                signature.iter().any(|&ink| ink),
                "temporal field must paint its value"
            );
            widths.push(signature);
        }
        assert_eq!(
            widths[0], widths[1],
            "control width is not a font stretch percentage"
        );
    }
}

#[test]
fn progress_native_fill_obeys_rtl_clipping_and_appearance() {
    for scale in [1.0, 2.0] {
        for direction in ["ltr", "rtl"] {
            let mut renderer = Renderer::new();
            let mut doc = renderer.load_html_vp(&format!(
                "<style>body{{margin:0;background:white}}progress{{display:block;width:100px;\
                 height:20px;direction:{direction}}}</style><progress value='0.25' max='0' min='100'></progress>"
            ), 160.0, 60.0);
            let mut pixels = Pixmap::new((160.0 * scale) as u32, (60.0 * scale) as u32).unwrap();
            renderer.render(&mut doc, &mut pixels, scale);
            let left = pixel(&pixels, (12.0 * scale) as u32, (10.0 * scale) as u32);
            let right = pixel(&pixels, (88.0 * scale) as u32, (10.0 * scale) as u32);
            let (filled, empty) = if direction == "rtl" {
                (right, left)
            } else {
                (left, right)
            };
            assert!(
                u16::from(filled.2) > u16::from(filled.0) + 100,
                "native fraction starts at the directional edge: {filled:?}"
            );
            assert!(
                empty.0 > 200 && empty.1 > 200,
                "invalid max uses 1, ignoring min"
            );
        }
        for contents in [
            "<progress style='appearance:none' value='0.5'></progress>",
            "<div style='width:40px;height:20px;overflow:hidden'><progress value='1'></progress></div>",
        ] {
            let mut renderer = Renderer::new();
            let mut doc = renderer.load_html_vp(&format!(
                "<style>body{{margin:0;background:white}}progress{{display:block;width:100px;height:20px}}</style>{contents}"
            ),160.0,60.0);
            let mut pixels = Pixmap::new((160.0 * scale) as u32, (60.0 * scale) as u32).unwrap();
            renderer.render(&mut doc, &mut pixels, scale);
            assert_eq!(
                pixel(&pixels, (80.0 * scale) as u32, (10.0 * scale) as u32),
                (255, 255, 255, 255),
                "native gauge must not paint through clipping or appearance:none"
            );
        }
    }
}

#[test]
fn native_caret_follows_multiline_and_rtl_shaped_glyphs() {
    for scale in [1.0, 2.0] {
        for (tag, direction, value, cursor, second_line) in [
            ("textarea", "ltr", "abc\ndef", 4, true),
            ("input", "rtl", "مرحبا", 0, false),
            ("input", "rtl", "مرحبا", 5, false),
        ] {
            let mut renderer = Renderer::new();
            let markup = if tag == "textarea" {
                format!("<textarea id='control'>{value}</textarea>")
            } else {
                format!("<input id='control' value='{value}'>")
            };
            let mut doc = renderer.load_html_vp(&format!(
                "<style>body{{margin:0;background:white}}input,textarea{{display:block;\
                 width:200px;height:90px;padding:0;border:0;font:20px sans-serif;\
                 line-height:30px;direction:{direction};background:white;color:black;caret-color:cyan}}</style>{markup}"
            ), 240.0, 120.0);
            let id = doc.get_element_by_id("control").unwrap();
            doc.focused_box = id;
            assert!(doc.set_selection_range(id, cursor as u32, cursor as u32, None));
            let mut pixels = Pixmap::new((240.0 * scale) as u32, (120.0 * scale) as u32).unwrap();
            renderer.render(&mut doc, &mut pixels, scale);
            let caret = (0..pixels.height())
                .find_map(|y| {
                    (0..pixels.width())
                        .find(|&x| {
                            let (r, g, b, a) = pixel(&pixels, x, y);
                            a > 200 && r < 30 && g > 200 && b > 200
                        })
                        .map(|x| (x as f32 / scale, y as f32 / scale))
                })
                .expect("native control must paint its caret");
            if second_line {
                let first_ink_y = (0..pixels.height())
                    .find(|&y| {
                        (0..pixels.width()).any(|x| {
                            let (r, g, b, a) = pixel(&pixels, x, y);
                            a > 200 && r < 40 && g < 40 && b < 40
                        })
                    })
                    .expect("textarea must paint its first line");
                assert!(
                    first_ink_y as f32 / scale < 30.0,
                    "textarea text starts on the first line, not centered below its caret"
                );
                // The bar spans the font's content area, half-leading below
                // the second line's top (Chrome 155), not the 30px line box.
                assert!(
                    (30.0..=36.0).contains(&caret.1),
                    "textarea caret follows its second line: {caret:?}"
                );
                assert!(caret.0 < 2.0, "second line begins at its own origin");
            } else if cursor == 0 {
                assert!(
                    caret.0 > 190.0,
                    "RTL logical start is the right edge: {caret:?}"
                );
            } else {
                assert!(
                    caret.0 < 190.0,
                    "RTL logical end follows the shaped left edge: {caret:?}"
                );
            }
        }
    }
}

#[test]
fn input_caret_tracks_masked_value_alignment_and_indent_at_device_scale() {
    for scale in [1.0, 2.0] {
        let mut positions = Vec::new();
        for (value, align, indent) in [
            ("WWWW", "left", 0),
            ("iiii", "left", 0),
            ("iiii", "left", 30),
            ("iiii", "center", 0),
        ] {
            let mut renderer = Renderer::new();
            let mut doc = renderer.load_html_vp(&format!(
                "<style>body{{margin:0;background:white}}input{{display:block;width:180px;height:40px;\
                 padding:0;border:0;color:black;background:white;font:20px sans-serif;caret-color:cyan;\
                 text-align:{align};text-indent:{indent}px}}</style><input id='i' type='password' value='{value}'>"
            ), 240.0, 100.0);
            let id = doc.get_element_by_id("i").unwrap();
            doc.focused_box = id;
            assert!(doc.set_selection_range(id, 4, 4, None));
            let mut pixels = Pixmap::new((240.0 * scale) as u32, (100.0 * scale) as u32).unwrap();
            renderer.render(&mut doc, &mut pixels, scale);
            let x = (0..pixels.width())
                .find(|&x| {
                    (0..pixels.height()).any(|y| {
                        let (r, g, b, a) = pixel(&pixels, x, y);
                        a > 200 && r < 30 && g > 200 && b > 200
                    })
                })
                .expect("focused input must paint its author-colored caret");
            positions.push(x as f32 / scale);
        }
        assert!(
            (positions[0] - positions[1]).abs() <= 1.0,
            "password caret must measure masked glyphs, not raw characters"
        );
        assert!(
            (positions[2] - positions[1] - 30.0).abs() <= 1.0,
            "caret indent must remain in CSS pixels"
        );
        assert!(
            positions[3] > positions[1] + 40.0,
            "caret must follow centered value text"
        );
    }
}

#[test]
fn input_caret_auto_does_not_override_author_text_color() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp("<style>body{margin:0;background:white}input{width:100px;height:40px;padding:0;border:0;background:black;color:black}</style><input id='i'>", 200.0, 100.0);
    doc.focused_box = doc.get_element_by_id("i").unwrap();
    let mut pixels = Pixmap::new(200, 100).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    for y in 10..30 {
        for x in 0..4 {
            assert_eq!(
                pixel(&pixels, x, y),
                (0, 0, 0, 255),
                "caret-color:auto uses currentColor even when it matches the background"
            );
        }
    }
}

#[test]
fn closed_select_reserves_indicator_space_for_ltr_rtl_and_appearance_none() {
    for scale in [1.0, 2.0] {
        for (direction, appearance) in [("ltr", "auto"), ("rtl", "auto"), ("ltr", "none")] {
            let mut renderer = Renderer::new();
            let mut doc = renderer.load_html_vp(&format!(
                "<style>body{{margin:0;background:white}}select{{display:block;width:100px;height:40px;padding:0;border:0;\
                 color:red;font-size:20px;direction:{direction};appearance:{appearance}}}</style>\
                 <select id='s'><option>MMMMMMMMMMMM</option></select>"),200.0,100.0);
            let mut pixels =
                tiny_skia::Pixmap::new((200.0 * scale) as u32, (100.0 * scale) as u32).unwrap();
            renderer.render(&mut doc, &mut pixels, scale);
            let has_text = (0..pixels.height()).any(|y| {
                (0..pixels.width()).any(|x| {
                    let (r, g, b, _) = pixel(&pixels, x, y);
                    r > 150 && g < 100 && b < 100
                })
            });
            assert!(
                has_text,
                "select must paint its text: direction={direction}, appearance={appearance}, scale={scale}"
            );
            let rect = doc
                .get_node(doc.get_element_by_id("s").unwrap())
                .unwrap()
                .layout
                .content_rect;
            if appearance == "auto" {
                let left = if direction == "rtl" {
                    rect.x
                } else {
                    rect.right() - 30.0
                };
                for y in 0..(12.0 * scale) as u32 {
                    for x in (left * scale) as u32..((left + 30.0) * scale) as u32 {
                        let (r, g, b, _) = pixel(&pixels, x, y);
                        assert!(
                            !(r > 150 && g < 100 && b < 100),
                            "label entered indicator region: direction={direction} scale={scale}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn select_popup_clips_scrolled_rows_without_painting_outside_its_bounds() {
    for scale in [1.0, 2.0] {
        let mut renderer = Renderer::new();
        let options: String = (0..30)
            .map(|i| format!("<option>Option {i}</option>"))
            .collect();
        let mut doc = renderer.load_html_vp(&format!(
            "<style>body{{margin:0;background:#f03040}}select{{position:absolute;left:180px;top:160px;width:80px;height:25px;background:white}}</style>\
             <select id='s'>{options}</select>"), 320.0, 200.0);
        doc.viewport_w = 320.0;
        doc.viewport_h = 200.0;
        doc.open_select = doc.get_element_by_id("s").unwrap();
        let mut pixels =
            tiny_skia::Pixmap::new((320.0 * scale) as u32, (200.0 * scale) as u32).unwrap();
        for scroll in [0.0, 100.0, 10000.0] {
            doc.dropdown_scroll = scroll;
            renderer.render(&mut doc, &mut pixels, scale);
            for (x, y) in [(150.0, 80.0), (175.0, 190.0), (319.0, 190.0)] {
                assert_eq!(
                    pixel(&pixels, (x * scale) as u32, (y * scale) as u32),
                    (240, 48, 64, 255),
                    "popup must not spill at scale={scale}, scroll={scroll}, ({x},{y})"
                );
            }
        }
        doc.open_select = 0;
        renderer.render(&mut doc, &mut pixels, scale);
        assert_eq!(
            pixel(&pixels, (200.0 * scale) as u32, (80.0 * scale) as u32),
            (240, 48, 64, 255),
            "closing popup must restore retained page pixels at scale {scale}"
        );
    }
}

#[test]
fn control_text_indent_is_in_css_pixels_at_device_scale() {
    for placeholder in [false, true] {
        for scale in [1.0, 2.0] {
            let mut renderer = Renderer::new();
            let attr = if placeholder {
                "placeholder='MMMM'"
            } else {
                "value='MMMM'"
            };
            let mut doc = renderer.load_html_vp(&format!(
                "<style>body{{margin:0;background:white}}input{{display:block;width:180px;height:40px;\
                 padding:0;border:0;background:white;color:red;font-size:20px;text-indent:30px}}\
                 input::placeholder{{color:red;opacity:1}}</style><input {attr}>"), 240.0, 100.0);
            let mut pixels =
                tiny_skia::Pixmap::new((240.0 * scale) as u32, (100.0 * scale) as u32).unwrap();
            renderer.render(&mut doc, &mut pixels, scale);
            let first_red = (0..pixels.width())
                .find(|&x| {
                    (0..pixels.height()).any(|y| {
                        let (r, g, b, _) = pixel(&pixels, x, y);
                        r > 150 && g < 100 && b < 100
                    })
                })
                .expect("control text must paint");
            let css_x = first_red as f32 / scale;
            assert!(
                (30.0..40.0).contains(&css_x),
                "placeholder={placeholder} scale={scale}: x={css_x}"
            );
        }
    }
}

#[test]
fn gradient_hints_reach_linear_radial_and_repeating_pixels() {
    for scale in [1.0, 2.0] {
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp(
            "<style>body{margin:0;background:white}div{width:100px;height:20px}\
             #linear{background:linear-gradient(to right,red,20%,blue)}\
             #radial{height:100px;background:radial-gradient(circle 50px at center,red,20%,blue)}\
             #repeat{background:repeating-linear-gradient(to right,red 0px,4px,blue 20px)}</style>\
             <div id=linear></div><div id=radial></div><div id=repeat></div>",
            200.0,
            200.0,
        );
        let mut pixels = Pixmap::new((200.0 * scale) as u32, (200.0 * scale) as u32).unwrap();
        renderer.render(&mut doc, &mut pixels, scale);
        for (id, x, y) in [
            ("linear", 20.0, 10.0),
            ("radial", 60.0, 70.0),
            ("repeat", 4.0, 130.0),
        ] {
            let px = (x * scale) as u32;
            let py = (y * scale) as u32;
            let cx = (px as f32 + 0.5) / scale;
            let cy = (py as f32 + 0.5) / scale;
            let position = match id {
                "linear" => cx / 100.0,
                "radial" => ((cx - 50.0).powi(2) + (cy - 70.0).powi(2)).sqrt() / 50.0,
                _ => cx / 20.0,
            };
            let weight = position.powf(0.5_f32.ln() / 0.2_f32.ln());
            let (r, g, b, _) = pixel(&pixels, px, py);
            assert!(
                (b as f32 - weight * 255.0).abs() <= 3.0,
                "{id}, scale={scale}: blue={b}"
            );
            assert!(
                (r as f32 - (1.0 - weight) * 255.0).abs() <= 3.0,
                "{id}, scale={scale}: red={r}"
            );
            assert_eq!(g, 0);
        }
    }
}

/// css-conditional-5 container lengths in a gradient name the query
/// container, not the viewport (WPT css-images
/// `radial-gradient-container-relative-units-001…004`).
#[test]
fn radial_gradient_container_units_resolve_against_the_query_container() {
    let render = |gradient: &str, extra: &str| {
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp(&format!(
            "<style>body{{margin:0;background:white}}\
             #c{{container-type:size;width:100px;height:100px{extra}}}\
             #i{{width:100%;height:100%;background-image:{gradient}}}</style>\
             <div id=c><div id=i></div></div>"), 400.0, 300.0);
        let mut pixels = Pixmap::new(400, 300).unwrap();
        renderer.render(&mut doc, &mut pixels, 1.0);
        pixels
    };
    let reference = render("radial-gradient(50px circle at 50px, green, blue)", "");
    for gradient in [
        "radial-gradient(50px 50px ellipse at 50cqw 50px, green, blue)",
        "radial-gradient(50cqi 50px ellipse at 50px 50px, green, blue)",
        "radial-gradient(50px 50px ellipse at 50px 50cqh, green, blue)",
        "radial-gradient(50px 50cqb ellipse at 50px 50px, green, blue)",
        "radial-gradient(50px 50px ellipse at calc(25cqmin + 25cqmax) 50px, green, blue)",
    ] {
        let actual = render(gradient, "");
        for (x, y) in [(10, 10), (50, 50), (90, 30), (30, 90), (75, 75)] {
            let (a, b) = (pixel(&actual, x, y), pixel(&reference, x, y));
            assert!((a.1 as i32 - b.1 as i32).abs() <= 2 && (a.2 as i32 - b.2 as i32).abs() <= 2,
                "{gradient} at {x},{y}: {a:?} vs {b:?}");
        }
    }
    // The container's own gradient resolves against its ancestors (here none:
    // the viewport), not itself; a nested inline-size container wins for `cqw`.
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(
        "<style>body{margin:0;background:white}\
         #c{container-type:size;width:100px;height:100px;padding-top:20px;\
            background-image:radial-gradient(4px circle at 5cqw 5px,green 50%,white 51%)}\
         #n{container-type:inline-size;width:40px;height:40px}\
         #i{width:40px;height:40px;background-image:radial-gradient(4px circle at 50cqw 5px,blue 50%,white 51%)}</style>\
         <div id=c><div id=n><div id=i></div></div></div>", 400.0, 300.0);
    let mut pixels = Pixmap::new(400, 300).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    let green = pixel(&pixels, 20, 5);
    assert!(green.1 > 100 && green.0 < 50, "container gradient uses the viewport: {green:?}");
    assert!(pixel(&pixels, 5, 5).0 > 200, "container gradient must not use itself");
    let blue = pixel(&pixels, 20, 25);
    assert!(blue.2 > 200 && blue.0 < 50, "nested container's cqw: {blue:?}");
    // An inline box painted by its line, and a positioned box painted by the
    // root stacking context (a container is not one), still see the container.
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(
        "<style>body{margin:0;background:white;font:20px/20px sans-serif}\
         #c{container-type:inline-size;width:100px;height:100px}\
         span{display:inline-block;width:100px;height:20px;\
            background-image:radial-gradient(4px circle at 20cqw 10px,blue 50%,white 51%)}\
         #a{position:absolute;z-index:1;left:0;top:50px;width:100px;height:20px;\
            background-image:radial-gradient(4px circle at 30cqw 10px,green 50%,white 51%)}\
         #s{background-image:radial-gradient(16px circle at 40cqw 50%,red 50%,white 51%)}\
         </style><div id=c><span></span><b id=s>&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;</b><div id=a></div></div>",
        400.0, 300.0);
    let mut pixels = Pixmap::new(400, 300).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    let inline_block = pixel(&pixels, 20, 10);
    assert!(inline_block.2 > 200 && inline_block.0 < 50, "inline-block cqw: {inline_block:?}");
    let positioned = pixel(&pixels, 30, 60);
    assert!(positioned.1 > 100 && positioned.0 < 50, "positioned cqw: {positioned:?}");
    let inline = pixel(&pixels, 40, 30);
    assert!(inline.0 > 200 && inline.1 < 50, "inline box cqw: {inline:?}");
}

/// Radial gradients under a transform, over a second layer, as a repeating
/// pattern and clipped to text keep their geometry.
#[test]
fn radial_gradients_keep_geometry_when_transformed_layered_repeating_and_text_clipped() {
    let render = |html: &str| {
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp(html, 300.0, 300.0);
        let mut pixels = Pixmap::new(300, 300).unwrap();
        renderer.render(&mut doc, &mut pixels, 1.0);
        pixels
    };
    let scaled = render("<style>body{margin:0;background:white}div{width:50px;height:50px;\
        transform:scale(2);transform-origin:0 0;background:radial-gradient(circle 20px at 25px 25px,red,blue)}</style><div></div>");
    let plain = render("<style>body{margin:0;background:white}div{width:100px;height:100px;\
        background:radial-gradient(circle 40px at 50px 50px,red,blue)}</style><div></div>");
    for (x, y) in [(50, 50), (60, 70), (20, 30), (85, 50), (5, 95)] {
        let (a, b) = (pixel(&scaled, x, y), pixel(&plain, x, y));
        assert!((a.0 as i32 - b.0 as i32).abs() <= 4 && (a.2 as i32 - b.2 as i32).abs() <= 4,
            "scaled vs plain at {x},{y}: {a:?} vs {b:?}");
    }
    let layered = render("<style>body{margin:0;background:white}div{width:100px;height:100px;\
        background:radial-gradient(circle 10px at 50px 50px,lime 50%,transparent 51%),\
        repeating-radial-gradient(circle at 50px 50px,red 0 10px,blue 10px 20px)}</style><div></div>");
    // Top layer inside 5px; then 10px bands of red and blue repeating.
    for (x, y, expected) in [(50, 50, (0, 255, 0)), (57, 50, (255, 0, 0)), (65, 50, (0, 0, 255)),
        (50, 25, (255, 0, 0)), (50, 85, (0, 0, 255)), (50, 4, (255, 0, 0))] {
        let p = pixel(&layered, x, y);
        assert!((p.0 as i32 - expected.0).abs() <= 3 && (p.1 as i32 - expected.1).abs() <= 3
            && (p.2 as i32 - expected.2).abs() <= 3, "layered at {x},{y}: {p:?}");
    }
    // Clipped to text: glyph pixels take the gradient, the rest stays white.
    let text = render("<style>body{margin:0;background:white}div{font:80px/100px sans-serif;width:200px;\
        background:radial-gradient(circle 300px at 0 0,red,red 30%,blue 30%);\
        -webkit-background-clip:text;background-clip:text;color:transparent}</style><div>MW</div>");
    let (mut red, mut blue, mut other) = (0, 0, 0);
    for y in 0..100 {
        for x in 0..200 {
            let p = pixel(&text, x, y);
            if p == (255, 255, 255, 255) { continue; }
            if p.0 > 200 && p.2 < 60 { red += 1; } else if p.2 > 200 && p.0 < 60 { blue += 1; } else { other += 1; }
        }
    }
    assert!(red > 100 && blue > 100, "text clip: red={red} blue={blue} other={other}");
    assert!(other < (red + blue) / 2, "text clip edges only: red={red} blue={blue} other={other}");
}

#[test]
fn single_stop_gradients_paint_solid_color_for_all_gradient_kinds() {
    for scale in [1.0, 2.0] {
        let mut renderer = Renderer::new();
        for source in [
            "linear-gradient(rgba(128,0,255,0.5) 37%)",
            "radial-gradient(rgba(128,0,255,0.5) 200%)",
            "conic-gradient(rgba(128,0,255,0.5) -90deg)",
            "repeating-linear-gradient(rgba(128,0,255,0.5) 12px)",
            "repeating-radial-gradient(rgba(128,0,255,0.5) 12px)",
            "repeating-conic-gradient(rgba(128,0,255,0.5) 270deg)",
        ] {
            let html = format!("<style>body{{margin:0;background:white}}div{{width:24px;height:24px;background-image:{source}}}</style><div></div>");
            let mut doc = renderer.load_html_vp(&html, 32.0, 32.0);
            let mut pixmap = Pixmap::new((32.0 * scale) as u32, (32.0 * scale) as u32).unwrap();
            renderer.render(&mut doc, &mut pixmap, scale);
            for (x, y) in [(2, 2), (12, 12), (22, 22)] {
                let color = pixmap.pixel((x as f32 * scale) as u32, (y as f32 * scale) as u32).unwrap();
                assert!((i16::from(color.red()) - 191).abs() <= 1, "{source}, scale={scale}");
                assert!((i16::from(color.green()) - 127).abs() <= 1, "{source}, scale={scale}");
                assert_eq!((color.blue(), color.alpha()), (255, 255), "{source}, scale={scale}");
            }
        }
    }
}

#[test]
fn partial_alpha_background_gradients_use_premultiplied_interpolation() {
    for scale in [1.0, 2.0] {
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp(
            "<style>body{margin:0;background:white}div{width:100px;height:20px}\
             #linear{background:linear-gradient(to right,rgba(255,0,0,.25),rgba(0,0,255,.75))}\
             #radial{height:100px;background:radial-gradient(circle 50px at center,rgba(255,0,0,.25),rgba(0,0,255,.75))}\
             #repeat{background:repeating-linear-gradient(to right,rgba(255,0,0,.25),rgba(0,0,255,.75) 20px)}</style>\
             <div id=linear></div><div id=radial></div><div id=repeat></div>", 200.0, 200.0);
        let mut pixels = Pixmap::new((200.0 * scale) as u32, (200.0 * scale) as u32).unwrap();
        renderer.render(&mut doc, &mut pixels, scale);
        for (id, x, y) in [
            ("linear", 50.0, 10.0),
            ("radial", 75.0, 70.0),
            ("repeat", 10.0, 130.0),
        ] {
            let px = (x * scale) as u32;
            let py = (y * scale) as u32;
            let cx = (px as f32 + 0.5) / scale;
            let cy = (py as f32 + 0.5) / scale;
            let t = match id {
                "linear" => cx / 100.0,
                "radial" => ((cx - 50.0).powi(2) + (cy - 70.0).powi(2)).sqrt() / 50.0,
                _ => cx / 20.0,
            };
            let alpha = 64.0 * (1.0 - t) + 191.0 * t;
            let white = 255.0 - alpha;
            let expected = [64.0 * (1.0 - t) + white, white, 191.0 * t + white];
            let (r, g, b, _) = pixel(&pixels, px, py);
            for (actual, expected) in [r, g, b].into_iter().zip(expected) {
                assert!(
                    (actual as f32 - expected).abs() <= 3.0,
                    "{id}, scale={scale}: actual={actual}, expected={expected}"
                );
            }
        }
    }
}

#[test]
fn single_line_control_text_survives_padding_larger_than_content_height() {
    for placeholder in [false, true] {
        for scale in [1.0, 2.0] {
            let mut renderer = Renderer::new();
            let attr = if placeholder {
                "placeholder='Search'"
            } else {
                "value='Search'"
            };
            let mut doc = renderer.load_html_vp(&format!(
                "<style>body{{margin:0;background:white}}input{{display:block;box-sizing:border-box;\
                 width:180px;height:34px;padding:12px;border:0;background:white;color:red;\
                 font:14px/24.5px sans-serif}}input::placeholder{{color:red;opacity:1}}</style>\
                 <input {attr}>"), 240.0, 100.0);
            let mut pixels = Pixmap::new((240.0 * scale) as u32, (100.0 * scale) as u32).unwrap();
            renderer.render(&mut doc, &mut pixels, scale);
            let ink_rows: Vec<_> = (0..pixels.height())
                .filter(|&y| {
                    (0..pixels.width()).any(|x| {
                        let (r, g, b, _) = pixel(&pixels, x, y);
                        r > 150 && g < 100 && b < 100
                    })
                })
                .collect();
            let first = *ink_rows.first().expect("input text must be visible") as f32 / scale;
            let last = *ink_rows.last().unwrap() as f32 / scale;
            assert!(
                last - first >= 8.0,
                "text was vertically clipped: {first}..{last}"
            );
            assert!(
                (10.0..24.0).contains(&((first + last) / 2.0)),
                "text must remain centered: placeholder={placeholder}, scale={scale}, {first}..{last}"
            );
        }
    }
}

#[test]
fn select_popup_paints_live_hover_and_inherited_text_color_at_device_scale() {
    for scale in [1.0, 2.0] {
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp(
            "<style>body{margin:0;background:white}select{width:180px;color:red;font-size:20px}</style>\
             <select id='select'><option selected>First</option><option>MMMM</option><option>Third</option></select>",
            300.0, 240.0,
        );
        let id = doc.get_element_by_id("select").unwrap();
        let rect = doc.get_node(id).unwrap().layout.border_rect;
        doc.open_select = id;
        let mut pixels =
            tiny_skia::Pixmap::new((300.0 * scale) as u32, (240.0 * scale) as u32).unwrap();
        renderer.render(&mut doc, &mut pixels, scale);
        let second_y = rect.bottom() + 4.0 + 36.0;
        let mut red_pixels = 0;
        for y in (second_y * scale) as u32..((second_y + 36.0) * scale) as u32 {
            for x in 8 * scale as u32..120 * scale as u32 {
                let (r, g, b, _) = pixel(&pixels, x, y);
                if r > 150 && g < 100 && b < 100 {
                    red_pixels += 1;
                }
            }
        }
        assert!(
            red_pixels > 10,
            "option must retain red computed color at scale {scale}"
        );
        doc.dropdown_hover_idx = 1;
        renderer.render(&mut doc, &mut pixels, scale);
        assert_eq!(
            pixel(
                &pixels,
                (150.0 * scale) as u32,
                ((second_y + 18.0) * scale) as u32
            ),
            (229, 239, 255, 255),
            "live hover at scale {scale}"
        );
        doc.dropdown_hover_idx = -1;
        renderer.render(&mut doc, &mut pixels, scale);
        assert_ne!(
            pixel(
                &pixels,
                (150.0 * scale) as u32,
                ((second_y + 18.0) * scale) as u32
            ),
            (229, 239, 255, 255),
            "hover must clear at scale {scale}"
        );
    }
}

#[test]
fn retained_animated_gradient_respects_rounded_overflow_during_damage_replay() {
    for scale in [1.0, 2.0] {
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp(
            "<style>body{margin:0;background:white}.box{position:relative;overflow:hidden;\
             border-radius:16px;width:200px;height:80px;margin:40px;background:#e9eaf2}\
             .shine{position:absolute;inset:0;transform:translateX(-40px)}\
             .shine::before{content:'';display:block;width:40px;height:100%;\
             background:linear-gradient(to right,transparent,red)}</style>\
             <main><section><div class='box'><div id='shine' class='shine'></div></div></section></main>", 320.0, 160.0,
        );
        let id = doc.get_element_by_id("shine").unwrap();
        let mut pixels =
            tiny_skia::Pixmap::new((320.0 * scale) as u32, (160.0 * scale) as u32).unwrap();
        renderer.render(&mut doc, &mut pixels, scale);
        for translation in [-20.0, 80.0, 190.0, 200.0, -40.0, 0.0] {
            doc.animation_overrides.insert(
                id,
                vec![("transform".into(), format!("translateX({translation}px)"))],
            );
            renderer.invalidate_paint_rects([crate::types::Rect::new(0.0, 30.0, 300.0, 100.0)]);
            renderer.render(&mut doc, &mut pixels, scale);
            for (x, y) in [(30.0, 70.0), (250.0, 70.0), (41.0, 41.0)] {
                assert_eq!(
                    pixel(&pixels, (x * scale) as u32, (y * scale) as u32),
                    (255, 255, 255, 255),
                    "scale={scale}, translation={translation}, at ({x}, {y})"
                );
            }
        }
    }
}

#[test]
fn individual_transform_samples_reach_cold_and_retained_paint() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(
        "<style>body{margin:0;background:white}.box{position:absolute;width:40px;height:20px;background:green;transform-origin:0 0;will-change:transform;animation-duration:1s;animation-delay:-.5s;animation-play-state:paused}@keyframes move{from,to{translate:40px 0}}@keyframes grow{from,to{scale:1.5}}@keyframes turn{from,to{rotate:90deg}}#move{left:20px;top:20px;animation-name:move}#grow{left:20px;top:80px;animation-name:grow}#turn{left:80px;top:140px;animation-name:turn}</style><div id=move class=box></div><div id=grow class=box></div><div id=turn class=box></div>",
        200.0, 200.0,
    );
    let mut pixels = tiny_skia::Pixmap::new(200, 200).unwrap();
    for _ in 0..2 {
        renderer.render(&mut doc, &mut pixels, 1.0);
        for (x, y) in [(80, 30), (70, 100), (70, 170)] {
            assert_eq!(pixel(&pixels, x, y), (0, 128, 0, 255), "{x},{y}");
        }
        for (x, y) in [(30, 30), (90, 170)] {
            assert_eq!(pixel(&pixels, x, y), (255, 255, 255, 255), "{x},{y}");
        }
    }
}

#[test]
fn stacked_animation_samples_reach_retained_transform_and_opacity_paint() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(
        r#"<html><head><style>
        body { margin:0; background:white; }
        @keyframes move-x { from { transform:translateX(0px); } to { transform:translateX(80px); } }
        @keyframes move-y { from { transform:translateY(0px); } to { transform:translateY(20px); } }
        @keyframes fade-a { from { opacity:0; } to { opacity:.4; } }
        @keyframes fade-b { from { opacity:0; } to { opacity:.2; } }
        .box { position:absolute; left:20px; width:40px; height:20px; transform-origin:0 0; }
        #added, #replaced { transform:translateX(10px); animation:move-x 1s linear -.5s paused,
            move-y 1s linear -.5s paused; }
        #added { top:20px; background:green; animation-composition:add; }
        #replaced { top:80px; background:red; animation-composition:add, replace; }
        #alpha { top:140px; background:blue; opacity:.25; animation:fade-a 1s linear -.5s paused,
            fade-b 1s linear -.5s paused; animation-composition:add; }
        #reference { top:140px; left:80px; background:blue; opacity:.55; }
        </style></head><body><div id='added' class='box'></div><div id='replaced' class='box'></div>
        <div id='alpha' class='box'></div><div id='reference' class='box'></div></body></html>"#,
        200.0,
        180.0,
    );
    let mut pixels = tiny_skia::Pixmap::new(200, 180).unwrap();
    for _ in 0..2 {
        renderer.render(&mut doc, &mut pixels, 1.0);
        assert_eq!(pixel(&pixels, 90, 40), (0, 128, 0, 255));
        assert_eq!(pixel(&pixels, 30, 40), (255, 255, 255, 255));
        assert_eq!(pixel(&pixels, 40, 100), (255, 0, 0, 255));
        assert_eq!(pixel(&pixels, 90, 90), (255, 255, 255, 255));
        assert_eq!(pixel(&pixels, 40, 150), pixel(&pixels, 100, 150));
    }
}

#[test]
fn inline_link_becoming_flex_item_discards_old_border_fragments() {
    use crate::renderer::display_list::PaintCmd;
    use crate::renderer::display_list_builder::build_display_list_full;
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(
        r#"<div id="row">Prefix <a id="button" style="border:2px solid black;padding:8px">Join us</a></div>"#,
        500.0,
    );
    let mut pixels = tiny_skia::Pixmap::new(500, 200).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    let row = doc.get_element_by_id("row").unwrap();
    doc.set_attribute(
        row,
        "style",
        "display:flex;justify-content:center;padding:30px",
    );
    renderer.layout_engine().layout(&mut doc, 500.0);
    renderer.render(&mut doc, &mut pixels, 1.0);
    let button = crate::dom::query_selector(&doc.root, "#button").unwrap();
    assert!(button.layout.box_fragments.is_empty());
    // Borders paint on the pixel-snapped border box.
    let expected = crate::renderer::display_list_builder::pixel_snapped_decoration_rect(button.layout.border_rect);
    let list = build_display_list_full(
        &doc.root,
        500.0,
        200.0,
        0.0,
        0.0,
        0,
        0,
        &std::collections::HashSet::new(),
        "",
    );
    assert!(
        list.commands
            .iter()
            .any(|cmd| matches!(cmd, PaintCmd::Border {rect, ..} if *rect == expected))
    );
}

#[test]
fn flow_root_block_border_avoids_active_right_float() {
    use super::harness::{find_box, parse_and_layout};

    let doc = parse_and_layout(
        r#"
        <style>
        * { margin: 0; padding: 0; }
        aside { float: right; width: 120px; height: 180px; }
        h2 { display: flow-root; border-bottom: 1px solid #aaa; font: 24px serif; }
        </style>
        <aside id="float"></aside>
        <h2 id="heading">Early life</h2>
    "#,
        500.0,
    );

    let float = find_box(&doc.root, &|n| {
        n.attributes
            .get("id")
            .map(|id| id == "float")
            .unwrap_or(false)
    })
    .expect("float not found");
    let heading = find_box(&doc.root, &|n| {
        n.attributes
            .get("id")
            .map(|id| id == "heading")
            .unwrap_or(false)
    })
    .expect("heading not found");

    assert!(
        heading.layout.border_rect.right() <= float.layout.margin_rect.x + 0.5,
        "flow-root heading border must stop before the active right float; heading={:?} float={:?}",
        heading.layout.border_rect,
        float.layout.margin_rect
    );
}

#[test]
fn auto_table_percentage_header_keeps_min_content_width() {
    use super::harness::{find_box, parse_and_layout};

    let doc = parse_and_layout(
        r#"
        <style>
        * { margin: 0; padding: 0; }
        table { border-collapse: collapse; width: 500px; font: 14px sans-serif; }
        th { width: 1%; white-space: nowrap; padding: 4px 12px; }
        td { padding: 4px 12px; }
        </style>
        <table>
          <tr>
            <th id="group">Active</th>
            <td id="list">35 Player · 43 Player · 44 Player</td>
          </tr>
        </table>
    "#,
        600.0,
    );

    let group = find_box(&doc.root, &|n| {
        n.attributes
            .get("id")
            .map(|id| id == "group")
            .unwrap_or(false)
    })
    .expect("group cell not found");
    let list = find_box(&doc.root, &|n| {
        n.attributes
            .get("id")
            .map(|id| id == "list")
            .unwrap_or(false)
    })
    .expect("list cell not found");

    assert!(
        group.layout.border_rect.w > 50.0,
        "percentage table header must keep enough width for nowrap min-content; group={:?}",
        group.layout.border_rect
    );
    assert!(
        group.layout.border_rect.right() <= list.layout.border_rect.x + 0.5,
        "table cells must not overlap; group={:?} list={:?}",
        group.layout.border_rect,
        list.layout.border_rect
    );
}

#[test]
fn whitespace_only_text_nodes_do_not_generate_flex_items_or_stale_boxes() {
    use super::harness::{find_box, parse_and_layout};

    let doc = parse_and_layout(
        r#"
        <style>
        * { margin: 0; padding: 0; }
        .row { display: flex; gap: 20px; width: 300px; font: 16px sans-serif; }
        .item { width: 50px; height: 10px; }
        </style>
        <div class="row" id="row">
          <span class="item" id="a"></span>
          <span class="item" id="b"></span>
        </div>
    "#,
        500.0,
    );

    let row = find_box(&doc.root, &|n| {
        n.attributes.get("id").is_some_and(|id| id == "row")
    })
    .expect("row");
    let a = find_box(&doc.root, &|n| {
        n.attributes.get("id").is_some_and(|id| id == "a")
    })
    .expect("a");
    let b = find_box(&doc.root, &|n| {
        n.attributes.get("id").is_some_and(|id| id == "b")
    })
    .expect("b");

    assert!(
        (b.layout.margin_rect.x - a.layout.margin_rect.right() - 20.0).abs() < 0.5,
        "only the authored flex gap should separate real items; a={:?} b={:?}",
        a.layout.margin_rect,
        b.layout.margin_rect
    );

    for child in &row.children {
        if child.is_text_node() {
            assert_eq!(
                child.layout.margin_rect,
                crate::types::Rect::default(),
                "whitespace text nodes must not retain independent layout geometry"
            );
        }
    }
}

// ── Button background covers right padding ───────────────────────────────────
// Pixel test: the background color must appear in the right-padding zone.
#[test]
fn render_button_bg_covers_right_padding() {
    // Button with red background, 20px left/right padding.
    // After layout, the right 20px zone should be red.
    let pm = render_html(
        r#"
        <style>
        * { margin: 0; padding: 0; }
        body { background: white; }
        .row { display: flex; }
        .btn { padding: 0 20px; background: red; font-size: 10pt; }
        </style>
        <div class="row">
          <div class="btn">Hi</div>
        </div>
    "#,
        200,
        40,
    );
    // The button starts at x=0. Find a non-white pixel to locate button right edge.
    // Scan row y=5 for the last red pixel.
    let y = 5u32;
    let mut last_red = None;
    for x in 0..200 {
        let (r, g, b, _a) = pixel(&pm, x, y);
        if r > 200 && g < 50 && b < 50 {
            last_red = Some(x);
        }
    }
    let last_red = last_red.expect("No red pixel found — button background not rendered");
    // Inside the right padding, a pixel 5 from the last_red edge should also be red
    // i.e., the rightmost-20px zone is all red. Test that at least 15 consecutive red
    // pixels exist before last_red.
    let mut run = 0u32;
    for x in (0..=last_red).rev() {
        let (r, g, b, _a) = pixel(&pm, x, y);
        if r > 200 && g < 50 && b < 50 {
            run += 1;
        } else {
            break;
        }
    }
    assert!(
        run >= 15,
        "Right padding area should be at least 15px red; got {} red pixels ending at x={}",
        run,
        last_red
    );
}

// ── Float:right text renders at correct position ─────────────────────────────
// Pixel test: text in a float:right span must appear on the right half.
#[test]
fn render_float_right_text_visible() {
    // White background, float:right span colored red.
    let pm = render_html(
        r#"
        <style>
        * { margin: 0; padding: 0; }
        body { background: white; }
        .item { width: 200px; background: #eee; font-size: 10pt; }
        .stat { float: right; color: red; }
        </style>
        <div class="item">Left <span class="stat">Rt</span></div>
    "#,
        300,
        40,
    );
    // Expect some colored pixels on the right half (x > 100) of the div
    let mut found_right = false;
    for x in 100..200 {
        for y in 0..30u32 {
            let (r, _g, _b, a) = pixel(&pm, x, y);
            // Red text should have r component significantly higher
            if a > 10 && r > 150 {
                found_right = true;
                break;
            }
        }
        if found_right {
            break;
        }
    }
    assert!(
        found_right,
        "float:right text (red) should appear in right half of container"
    );
}

// ── Button background in graph_demo exact setup ──────────────────────────────
// Pixel test: button background (with border-radius) covers right padding
// in a border-box sidebar+content layout exactly matching graph_demo CSS.
#[test]
fn render_graph_demo_button_bg_right_padding() {
    // Matches graph_demo: * { box-sizing: border-box }, sidebar 170px,
    // content flex:1, button padding 5px 12px, border-radius 6px.
    let pm = render_html(
        r#"
        <style>
        * { margin: 0; padding: 0; box-sizing: border-box; }
        body { background: #0d1117; }
        .main { display: flex; }
        .sidebar { width: 170px; min-width: 170px; background: #161b22;
                   border-right: 1px solid #30363d; padding: 14px; }
        .content { flex: 1; }
        .btn-row { display: flex; gap: 8px; padding: 0 16px 12px 16px; }
        .btn { padding: 5px 12px; border-radius: 6px; font-size: 8pt;
               font-weight: 600; border: none; background: #1f6feb; color: #fff; }
        </style>
        <div class="main">
          <div class="sidebar">S</div>
          <div class="content">
            <div class="btn-row">
              <div class="btn" id="b1">All Bar</div>
              <div class="btn" id="b2">All Line</div>
            </div>
          </div>
        </div>
    "#,
        800,
        60,
    );
    // The first button starts at x = 170 (sidebar) + 16 (btn-row pad-left) = 186.
    // It should be blue (#1f6feb → r=31 g=111 b=235) across its full width.
    // Scan y=15 (inside the button, away from top/bottom padding) for blue pixels.
    let y = 15u32;
    let mut first_blue = None;
    let mut last_blue = None;
    for x in 186..600 {
        let (r, _g, b, _a) = pixel(&pm, x, y);
        // button blue: high blue, low red
        if b > 150 && r < 100 {
            if first_blue.is_none() {
                first_blue = Some(x);
            }
            last_blue = Some(x);
        } else if last_blue.is_some() {
            break; // past the first button
        }
    }
    let first = first_blue.expect("No blue pixel found — button background not rendered");
    let last = last_blue.unwrap();
    let btn_w = (last - first + 1) as f32;
    // Button should be at least content(~35px) + 12 + 12 = ~59px wide
    assert!(
        btn_w >= 40.0,
        "Button blue area should be >= 40px wide (includes both paddings), got {btn_w}px [{first}..{last}]"
    );
    // The rightmost blue pixel should be at least 10px past the text start
    // (i.e., right padding is present). Text starts ~12px from first blue.
    assert!(
        (last - first) >= 30,
        "Button should span at least 30px of blue (text + both paddings), got {} [{first}..{last}]",
        last - first
    );
}

// ── Bold text background covers right padding (border-radius demo) ────────────
// Regression: measure_text_width_weighted underestimated bold text width when
// no font system was present, making content_w too small → right padding gap.
// Fix: apply 1.15x multiplier for bold/semi-bold in the approximation path.
#[test]
fn render_bold_text_bg_covers_right_padding() {
    // Mirror the "Border Radius" section from demo.html:
    // flex row of bold-text divs with blue bg + 20px padding + border-radius.
    let pm = render_html(
        r#"
        <style>
        * { margin: 0; padding: 0; box-sizing: border-box; }
        body { background: white; }
        .row { display: flex; gap: 16px; padding: 10px; }
        .card { background-color: #3498db; color: white;
                padding: 20px; border-radius: 8px; font-weight: bold; font-size: 10pt; }
        </style>
        <div class="row">
          <div class="card">8px radius</div>
        </div>
    "#,
        300,
        80,
    );
    // Scan row y=30 (inside the card, away from top/bottom padding rounding).
    // Find the first and last blue pixels — blue: high B, low R.
    let y = 30u32;
    let mut first_blue: Option<u32> = None;
    let mut last_blue: Option<u32> = None;
    for x in 0..300 {
        let (r, _g, b, _a) = pixel(&pm, x, y);
        if b > 150 && r < 100 {
            if first_blue.is_none() {
                first_blue = Some(x);
            }
            last_blue = Some(x);
        }
    }
    let first = first_blue.expect("No blue pixel found — bold card background not rendered");
    let last = last_blue.unwrap();
    let span = last - first + 1;
    // Card has 20px left + text ("8px radius" ~9 chars * ~7px ≈ 63px) + 20px right.
    // Total ≥ 100px. Require ≥ 80px to have headroom for font approximation variance
    // but still catch the bug (pre-fix the background was ~63px with no right padding).
    assert!(
        span >= 80,
        "Bold card background should span ≥ 80px (text + both 20px paddings), got {span}px [{first}..{last}]"
    );
    // The right padding must be present: at least 10px of blue after the text.
    // We don't know the exact text width, but the blue run must extend well past
    // what the text alone would cover (without right-pad the span would be ~63px).
    assert!(
        span >= 90,
        "Bold card background right padding appears missing: span={span}px, expected ≥ 90px [{first}..{last}]"
    );
}

// Pixel-level render tests for blend modes and gradients.

use super::harness::parse_and_layout;
use crate::renderer::Renderer;
use tiny_skia::Pixmap;

fn render_html(html: &str, w: u32, h: u32) -> Pixmap {
    let mut renderer = Renderer::new();
    // Use renderer.load_html so layout and rendering share the same font system,
    // ensuring background rects are sized to actual glyph widths (not approximations).
    let mut doc = renderer.load_html(html, w as f32);
    let mut pixmap = Pixmap::new(w, h).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    pixmap
}

fn pixel(pm: &Pixmap, x: u32, y: u32) -> (u8, u8, u8, u8) {
    let idx = (y * pm.width() + x) as usize * 4;
    let d = pm.data();
    // tiny-skia stores premultiplied RGBA
    let a = d[idx + 3];
    if a == 0 {
        return (0, 0, 0, 0);
    }
    // un-premultiply
    let r = ((d[idx] as u32 * 255) / a as u32) as u8;
    let g = ((d[idx + 1] as u32 * 255) / a as u32) as u8;
    let b = ((d[idx + 2] as u32 * 255) / a as u32) as u8;
    (r, g, b, a)
}

#[test]
fn explicit_gradient_interpolation_reaches_raster_pixels() {
    use crate::types::{Color, ComputedStyle};
    for name in ["srgb", "srgb-linear", "xyz", "xyz-d50", "xyz-d65", "display-p3", "display-p3-linear", "a98-rgb", "prophoto-rgb", "rec2020", "lab", "oklab", "hsl longer hue", "hwb", "lch increasing hue", "oklch decreasing hue"] {
        let mut style = ComputedStyle::default();
        crate::css::apply_property(&mut style,"background-image", &format!("linear-gradient(in {name},red,blue)"));
        let method = style.rare().gradient_interpolation.unwrap();
        let prepared = method.prepare(Color::rgb(255,0,0), Color::rgb(0,0,255));
        let pm = render_html(&format!("<style>html,body{{margin:0}}div{{width:160px;height:100px;
            background-image:linear-gradient(to right in {name},red,blue)}}</style><div></div>"),160,100);
        for x in [20,40,80,120,140] {
            let expected = prepared.sample((x as f64+0.5)/160.0,1.0);
            let actual = pixel(&pm,x,50);
            for (a,b) in [actual.0,actual.1,actual.2,actual.3].into_iter().zip([expected.r,expected.g,expected.b,expected.a]) {
                assert!(a.abs_diff(b) <= 3, "{name} x={x}: {actual:?} != {expected:?}");
            }
        }
    }
}

#[test]
fn single_stop_gradients_do_not_invent_a_longer_hue_segment() {
    for kind in ["linear", "radial", "conic", "repeating-linear", "repeating-radial", "repeating-conic"] {
        for stop in ["red", "red 20%"] {
            let image = format!("{kind}-gradient(in hsl longer hue,{stop})");
            let pm = render_html(&format!("<style>html,body{{margin:0}}div{{width:160px;height:100px;background-image:{image}}}</style><div></div>"),160,100);
            for (x,y) in [(4,4),(40,25),(80,50),(140,80)] {
                assert_eq!(pixel(&pm,x,y),(255,0,0,255),"{image} at ({x},{y})");
            }
        }
    }
    let pm = render_html("<style>html,body{margin:0}div{width:160px;height:100px;background-image:linear-gradient(to right in hsl longer hue,red 0% 100%)}</style><div></div>",160,100);
    for (x,expected) in [(40,(123,255,0,255)),(80,(0,250,255,255)),(120,(132,0,255,255))] {
        let actual = pixel(&pm,x,50);
        for (a,b) in [actual.0,actual.1,actual.2,actual.3].into_iter().zip([expected.0,expected.1,expected.2,expected.3]) {
            assert!(a.abs_diff(b) <= 3,"two-position stop at {x}: {actual:?}");
        }
    }
}

#[test]
fn radial_ellipse_pixels_follow_both_authored_radii_at_device_scale() {
    for (rx, ry) in [(40.0_f32, 10.0_f32), (10.0, 40.0)] {
        for scale in [1.0_f32, 2.0] {
            let mut renderer = Renderer::new();
            let mut doc = renderer.load_html(
                &format!(
                    "<style>html,body{{margin:0}}div{{width:120px;height:100px;\
                     background:radial-gradient(ellipse {rx}px {ry}px at 60px 50px,red,blue)}}\
                     </style><div></div>"
                ),
                120.0,
            );
            let mut pixmap = Pixmap::new((120.0 * scale) as u32, (100.0 * scale) as u32).unwrap();
            renderer.render(&mut doc, &mut pixmap, scale);
            for (x, y) in [(60.0, 50.0), (65.0, 55.0), (80.0, 50.0), (60.0, 70.0)] {
                let px = (x * scale) as u32;
                let py = (y * scale) as u32;
                let dx = (px as f32 + 0.5) / scale - 60.0;
                let dy = (py as f32 + 0.5) / scale - 50.0;
                let position = ((dx / rx).powi(2) + (dy / ry).powi(2)).sqrt().min(1.0);
                let (red, green, blue, alpha) = pixel(&pixmap, px, py);
                assert!(
                    (red as f32 - 255.0 * (1.0 - position)).abs() <= 4.0
                        && green == 0
                        && (blue as f32 - 255.0 * position).abs() <= 4.0
                        && alpha == 255,
                    "radii=({rx},{ry}) scale={scale} point=({x},{y}): \
                     rgba=({red},{green},{blue},{alpha}), expected fraction={position}"
                );
            }
        }
    }
}

#[test]
fn gradient_pixels_preserve_stops_outside_the_nominal_line() {
    for (image, x, y, expected) in [
        (
            "linear-gradient(to right,red -100%,blue 100%)",
            0,
            50,
            (127, 0, 128),
        ),
        (
            "linear-gradient(to right,red,blue 200%)",
            119,
            50,
            (128, 0, 127),
        ),
        (
            "linear-gradient(to right,red -100%,blue 200%)",
            59,
            50,
            (128, 0, 127),
        ),
        (
            "linear-gradient(to right,red -100%,blue -50%)",
            60,
            50,
            (0, 0, 255),
        ),
        (
            "linear-gradient(to right,red 150%,blue 200%)",
            60,
            50,
            (255, 0, 0),
        ),
        (
            "linear-gradient(to right,red -100%,red 50%,blue 50%,blue 200%)",
            59,
            50,
            (255, 0, 0),
        ),
        (
            "linear-gradient(to right,red -100%,red 50%,blue 50%,blue 200%)",
            60,
            50,
            (0, 0, 255),
        ),
        (
            "linear-gradient(to right,red -100%,transparent)",
            0,
            50,
            (255, 128, 128),
        ),
        (
            "radial-gradient(circle 20px at 50px 50px,red,blue 200%)",
            79,
            50,
            (67, 0, 188),
        ),
        (
            "radial-gradient(circle 20px at 50px 50px,red -100%,blue)",
            50,
            50,
            (123, 0, 132),
        ),
    ] {
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp(
            &format!(
                "<style>html,body{{margin:0;background:white}}div{{width:120px;height:100px;background:{image}}}</style><div></div>"
            ),
            120.0,
            100.0,
        );
        assert_eq!(doc.cached_scroll_height(), 100.0);
        let mut pixmap = Pixmap::new(120, 100).unwrap();
        renderer.render(&mut doc, &mut pixmap, 1.0);
        let (red, green, blue, alpha) = pixel(&pixmap, x, y);
        assert!(
            red.abs_diff(expected.0) <= 4
                && green.abs_diff(expected.1) <= 4
                && blue.abs_diff(expected.2) <= 4
                && alpha == 255,
            "{image} at ({x},{y}): rgba=({red},{green},{blue},{alpha}), expected={expected:?}"
        );
    }
}

#[test]
fn repeating_gradients_preserve_period_and_phase() {
    for radial in [false, true] {
        for origin in [-10, 0, 10] {
            let image = if radial {
                format!(
                    "repeating-radial-gradient(circle 20px at left center,red {origin}px,blue {}px)",
                    origin + 20
                )
            } else {
                format!(
                    "repeating-linear-gradient(to right,red {origin}px,blue {}px)",
                    origin + 20
                )
            };
            for scale in [1.0_f32, 2.0] {
                let mut renderer = Renderer::new();
                let mut doc = renderer.load_html(&format!("<style>html,body{{margin:0}}div{{width:100px;height:61px;background:{image}}}</style><div></div>"), 100.0);
                let mut pixmap =
                    Pixmap::new((100.0 * scale) as u32, (61.0 * scale) as u32).unwrap();
                renderer.render(&mut doc, &mut pixmap, scale);
                for x in [3, 13, 23, 43, 63, 83] {
                    let px = x * scale as u32;
                    let py = 30 * scale as u32;
                    let distance = if radial {
                        ((px as f32 + 0.5) / scale).hypot((py as f32 + 0.5) / scale - 30.5)
                    } else {
                        (px as f32 + 0.5) / scale
                    };
                    let fraction = (distance - origin as f32).rem_euclid(20.0) / 20.0;
                    let (r, g, b, a) = pixel(&pixmap, px, py);
                    assert!(
                        (r as f32 - 255.0 * (1.0 - fraction)).abs() < 6.0
                            && g == 0
                            && (b as f32 - 255.0 * fraction).abs() < 6.0
                            && a == 255,
                        "{image}, scale={scale}, x={x}, rgba={r},{g},{b},{a}, fraction={fraction}"
                    );
                }
            }
        }
    }
}

#[test]
fn repeating_gradient_unrenderable_periods_use_premultiplied_average() {
    for (image, expected) in [
        // A zero period paints its last stop (WPT normalization-*-degenerate).
        (
            "repeating-linear-gradient(to right,red 10px,blue 10px)",
            (0, 0, 255),
        ),
        (
            "repeating-linear-gradient(to right,red 0px,blue .01px)",
            (128, 0, 128),
        ),
        (
            "repeating-linear-gradient(to right,red 0px,white 0px,blue 0px)",
            (0, 0, 255),
        ),
        (
            "repeating-linear-gradient(to right,transparent 10px,red 10px)",
            (255, 0, 0),
        ),
        (
            "repeating-conic-gradient(orange 50%,blue 50%)",
            (0, 0, 255),
        ),
        (
            "repeating-radial-gradient(50px,red 1000%,blue 1000%)",
            (0, 0, 255),
        ),
        (
            "repeating-radial-gradient(ellipse 20px 0px,red 0px,blue 20px)",
            (128, 0, 128),
        ),
    ] {
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp(&format!("<style>html,body{{margin:0;background:white}}div{{width:100px;height:61px;background:{image}}}</style><div></div>"), 100.0, 61.0);
        assert_eq!(doc.cached_scroll_height(), 61.0,
            "gradient samples require matching layout and paint viewports");
        let mut pixmap = Pixmap::new(100, 61).unwrap();
        renderer.render(&mut doc, &mut pixmap, 1.0);
        for (x, y) in [(1, 1), (50, 30), (99, 60)] {
            let (r, g, b, a) = pixel(&pixmap, x, y);
            assert!(
                r.abs_diff(expected.0) <= 2
                    && g.abs_diff(expected.1) <= 2
                    && b.abs_diff(expected.2) <= 2
                    && a == 255,
                "{image} at ({x},{y}): {r},{g},{b},{a}"
            );
        }
    }
}

#[test]
fn degenerate_radial_gradients_follow_shape_specific_limits() {
    for (descriptor, stops, mirrored) in [
        ("circle 0px", "red,blue", false),
        ("circle closest-side at left center", "red,blue", false),
        ("ellipse 0px 20px", "red,blue", false),
        ("ellipse 20px 0px", "red,blue", false),
        ("ellipse 0px 0px", "red,blue", false),
        ("ellipse 0px 20px", "red 0px,blue 20px", true),
        ("ellipse 0px 0px", "red 0px,blue 20px", true),
    ] {
        for scale in [1.0_f32, 2.0] {
            let mut renderer = Renderer::new();
            let mut doc = renderer.load_html(
                &format!("<style>html,body{{margin:0}}div{{width:100px;height:61px;background:radial-gradient({descriptor},{stops})}}</style><div></div>"), 100.0,
            );
            let mut pixmap = Pixmap::new((100.0 * scale) as u32, (61.0 * scale) as u32).unwrap();
            renderer.render(&mut doc, &mut pixmap, scale);
            for (x, y) in [(49, 0), (49, 30), (49, 60), (39, 0), (60, 60), (1, 30)] {
                let px = x * scale as u32;
                let py = y * scale as u32;
                let fraction = if mirrored {
                    (((px as f32 + 0.5) / scale - 50.0).abs() / 20.0).min(1.0)
                } else {
                    1.0
                };
                let (red, green, blue, alpha) = pixel(&pixmap, px, py);
                assert!(
                    (red as f32 - 255.0 * (1.0 - fraction)).abs() <= 5.0
                        && green == 0
                        && (blue as f32 - 255.0 * fraction).abs() <= 5.0
                        && alpha == 255,
                    "{descriptor}, {stops}, scale={scale}, ({px},{py}): rgba=({red},{green},{blue},{alpha}), fraction={fraction}"
                );
            }
        }
    }
}

#[test]
fn radial_gradient_preserves_positive_subpixel_radii() {
    for (descriptor, rx, ry) in [
        ("circle .000001px", 0.000001_f32, 0.000001_f32),
        ("circle .25px", 0.25_f32, 0.25_f32),
        ("ellipse .25px .75px", 0.25, 0.75),
        ("ellipse .75px .25px", 0.75, 0.25),
        ("circle closest-side", 0.25, 0.25),
        ("ellipse closest-side", 0.25, 0.75),
    ] {
        for scale in [1.0_f32, 2.0, 4.0] {
            let mut renderer = Renderer::new();
            let mut doc = renderer.load_html_vp(
                &format!("<style>html,body{{margin:0}}div{{width:10px;height:10px;background:radial-gradient({descriptor} at .25px .75px,red,blue 400%)}}</style><div></div>"),
                10.0, 10.0,
            );
            assert_eq!(doc.cached_scroll_height(), 10.0);
            let mut pixmap = Pixmap::new((10.0 * scale) as u32, (10.0 * scale) as u32).unwrap();
            renderer.render(&mut doc, &mut pixmap, scale);
            for (x, y) in [(0, 0), (1, 1), (0, 2)] {
                let dx = (x as f32 + 0.5) / scale - 0.25;
                let dy = (y as f32 + 0.5) / scale - 0.75;
                let fraction = (((dx / rx).powi(2) + (dy / ry).powi(2)).sqrt() / 4.0).min(1.0);
                let (red, green, blue, alpha) = pixel(&pixmap, x, y);
                assert!(
                    (red as f32 - 255.0 * (1.0 - fraction)).abs() <= 4.0
                        && green == 0
                        && (blue as f32 - 255.0 * fraction).abs() <= 4.0
                        && alpha == 255,
                    "{descriptor} scale={scale} sample=({x},{y}): rgba=({red},{green},{blue},{alpha}), expected fraction={fraction}"
                );
            }
        }
    }
}

#[test]
fn radial_gradient_outside_center_paints_closest_corner_ellipse() {
    let rx = 20.0 * std::f32::consts::SQRT_2;
    let ry = 50.0 * std::f32::consts::SQRT_2;
    for (cx, sample_x) in [(-20.0_f32, 0_u32), (140.0, 119)] {
        for scale in [1.0_f32, 2.0] {
            let mut renderer = Renderer::new();
            let mut doc = renderer.load_html_vp(
                &format!(
                    "<style>html,body{{margin:0}}div{{width:120px;height:100px;\
                     background:radial-gradient(ellipse closest-corner at {cx}px 50px,red,blue)}}\
                     </style><div></div>"
                ),
                120.0, 100.0,
            );
            assert_eq!(doc.cached_scroll_height(), 100.0);
            let mut pixmap = Pixmap::new((120.0 * scale) as u32, (100.0 * scale) as u32).unwrap();
            renderer.render(&mut doc, &mut pixmap, scale);
            let x = (sample_x as f32 * scale) as u32;
            let y = (50.0 * scale) as u32;
            let dx = (x as f32 + 0.5) / scale - cx;
            let dy = (y as f32 + 0.5) / scale - 50.0;
            let position = ((dx / rx).powi(2) + (dy / ry).powi(2)).sqrt();
            let (red, green, blue, alpha) = pixel(&pixmap, x, y);
            assert!(
                (red as f32 - 255.0 * (1.0 - position)).abs() <= 4.0
                    && green == 0
                    && (blue as f32 - 255.0 * position).abs() <= 4.0
                    && alpha == 255,
                "center={cx} scale={scale}: rgba=({red},{green},{blue},{alpha}), expected fraction={position}"
            );
        }
    }
}

#[test]
fn gradient_reference_samples_distinguish_scrollbar_track_from_interpolation() {
    for overflow in [false, true] {
        let mut renderer = Renderer::new();
        let height = if overflow { 700 } else { 10 };
        let mut doc = renderer.load_html_vp(&format!(
            "<style>html,body{{margin:0}}body{{height:{height}px;background:blue}}</style>"),
            10.0, 10.0);
        assert_eq!(doc.cached_scroll_height(), height as f32);
        let mut pixels = Pixmap::new(10, 10).unwrap();
        renderer.render(&mut doc, &mut pixels, 1.0);
        let expected = if overflow { (241, 241, 241, 255) } else { (0, 0, 255, 255) };
        assert_eq!(pixel(&pixels, 0, 0), expected,
            "solid blue, no gradient: overflow={overflow}");
    }
}

#[test]
fn captured_fixed_children_scroll_with_their_painted_and_hit_containing_block() {
    for capture in ["filter:blur(0)", "backdrop-filter:blur(0)",
        "will-change:filter", "will-change:backdrop-filter",
        "transform:translate(0)", "contain:paint"] {
        for scale in [1.0, 2.0] {
            let mut renderer = Renderer::new();
            let mut doc = renderer.load_html_vp(&format!("<!doctype html><style>body{{margin:0}}#host{{margin:60px 0 0 40px;width:80px;height:80px;{capture}}}#child{{position:fixed;left:10px;top:10px;width:20px;height:20px;background:#00ff00}}#viewport{{position:fixed;left:160px;top:0;width:10px;height:10px;background:blue}}</style><div id=host><div id=child></div></div><div id=viewport></div><div style='height:600px'></div>"), 200.0, 200.0);
            let child = doc.get_element_by_id("child").unwrap();
            let rect = doc.get_node(child).unwrap().layout.border_rect;
            assert!(doc.get_node(child).unwrap().layout.fixed_captured, "{capture}");
            let mut pixels = Pixmap::new((200.0 * scale) as u32, (200.0 * scale) as u32).unwrap();
            renderer.render(&mut doc, &mut pixels, scale);
            doc.scroll_y = 20.0;
            renderer.render(&mut doc, &mut pixels, scale);
            let x = rect.x + 5.0;
            let y = rect.y - 20.0 + 5.0;
            assert_eq!(pixel(&pixels, (x * scale) as u32, (y * scale) as u32),
                (0, 255, 0, 255), "{capture}/{scale}");
            assert_eq!(pixel(&pixels, (165.0 * scale) as u32, (5.0 * scale) as u32),
                (0, 0, 255, 255), "viewport control {capture}/{scale}");
            assert_eq!(doc.element_from_point(x, y), Some(child), "hit {capture}/{scale}");
        }
    }
}

#[test]
fn fixed_segment_layer_preserves_stacking_while_document_scrolls() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(
        "<style>html,body{margin:0}body{height:600px;background:#f00}header{position:fixed;z-index:1;top:0;left:0;width:100px;height:20px;background:#00f}main{margin-top:40px;height:400px;background:#0f0}</style><header></header><main></main>",
        100.0,
    );
    let mut pixmap = Pixmap::new(100, 100).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    assert!(renderer.memory_stats().cached_surface_bytes > 0);
    assert_eq!(pixel(&pixmap, 10, 10), (0, 0, 255, 255));
    assert_eq!(pixel(&pixmap, 10, 50), (0, 255, 0, 255));

    let fixed_bytes = renderer.memory_stats().cached_surface_bytes;
    renderer.invalidate_display_list();
    assert_eq!(renderer.memory_stats().cached_surface_bytes, fixed_bytes);
    renderer.render(&mut doc, &mut pixmap, 1.0);
    assert_eq!(pixel(&pixmap, 10, 10), (0, 0, 255, 255));

    doc.scroll_y = 100.0;
    renderer.render(&mut doc, &mut pixmap, 1.0);
    assert!(renderer.memory_stats().cached_surface_bytes > 0);
    assert_eq!(pixel(&pixmap, 10, 10), (0, 0, 255, 255));
    assert_eq!(pixel(&pixmap, 10, 50), (0, 255, 0, 255));
}

#[test]
fn positioned_auto_ancestor_does_not_trap_high_z_descendant() {
    let pixmap = render_html(
        "<style>body{margin:0}header{position:relative;height:40px}nav{position:relative}#menu{position:absolute;top:40px;left:0;width:100px;height:80px;background:#0f0;z-index:100}main{position:relative;height:100px;background:#f00}</style><header><nav><div id=menu></div></nav></header><main></main>",
        100,
        140,
    );
    assert_eq!(pixel(&pixmap, 10, 50), (0, 255, 0, 255));
}

#[test]
fn auto_z_fixed_and_relative_siblings_paint_in_document_order() {
    let css = "<style>body{margin:0}.fixed{position:fixed;top:0;left:0;width:60px;height:60px;background:#00f}.relative{position:relative;width:60px;height:60px;background:#0f0}</style>";
    let relative_last = render_html(
        &format!("{css}<div class=fixed></div><div class=relative></div>"),
        80,
        80,
    );
    assert_eq!(pixel(&relative_last, 10, 10), (0, 255, 0, 255));

    let fixed_last = render_html(
        &format!("{css}<div class=relative></div><div class=fixed></div>"),
        80,
        80,
    );
    assert_eq!(pixel(&fixed_last, 10, 10), (0, 0, 255, 255));
}

#[test]
fn gradient_background_clip_text_paints_glyphs_not_the_box() {
    let html = r#"
        <style>
          html, body { margin: 0; background: white; min-height: 70px; }
          #label {
            display: inline-flex;
            padding: 8px 16px;
            font: bold 36px sans-serif;
            color: transparent;
            background-color: black;
            background-image: linear-gradient(to right, red, blue);
            background-clip: text;
          }
        </style>
        <span id="label">GRADIENT</span>
        "#;
    let doc = parse_and_layout(html, 340.0);
    let label = super::harness::find_box(&doc.root, &|node| {
        node.attributes.get("id").is_some_and(|id| id == "label")
    })
    .unwrap();
    assert_eq!(
        label.style.background.background_clip,
        crate::types::BackgroundClip::Text
    );
    assert_eq!(label.style.text.color.a, 0);
    let pm = render_html(html, 340, 70);

    let mut red = 0;
    let mut blue = 0;
    let mut background = 0;
    for y in 0..65 {
        for x in 0..330 {
            let (r, g, b, a) = pixel(&pm, x, y);
            if r as u16 > b as u16 + 50 && r as u16 > g as u16 + 50 {
                red += 1;
            }
            if b as u16 > r as u16 + 50 && b as u16 > g as u16 + 50 {
                blue += 1;
            }
            if a > 0 && r < 80 && g < 80 && b < 80 {
                background += 1;
            }
        }
    }
    assert!(
        red > 20 && blue > 20,
        "gradient should color the text, red={red} blue={blue}"
    );
    assert!(
        background < 20,
        "background-clip:text must not paint the box, dark={background}"
    );
    let (r, g, b, _) = pixel(&pm, 5, 5);
    assert!(
        r > 240 && g > 240 && b > 240,
        "outside glyphs should remain white"
    );
}

#[test]
fn solid_background_clip_text_keeps_box_transparent() {
    let pm = render_html(
        r#"
        <style>
          html, body { margin: 0; background: white; min-height: 70px; }
          span { display: inline-flex; padding: 8px 16px; font: bold 36px sans-serif;
                 color: transparent; background: rgb(0, 150, 0); background-clip: text; }
        </style>
        <span>SOLID</span>
        "#,
        260,
        70,
    );
    let mut green = 0;
    for y in 0..65 {
        for x in 0..250 {
            let (r, g, b, _) = pixel(&pm, x, y);
            if g as u16 > r as u16 + 40 && g as u16 > b as u16 + 40 {
                green += 1;
            }
        }
    }
    assert!(green > 20, "solid background should paint text glyphs");
    let (r, g, b, _) = pixel(&pm, 5, 5);
    assert!(
        r > 240 && g > 240 && b > 240,
        "box outside glyphs should stay white"
    );
}

#[test]
fn inline_icon_text_uses_document_root_rem_size() {
    use crate::renderer::display_list::PaintCmd;

    let mut renderer = Renderer::new();
    let doc = renderer.load_html(
        r#"
        <style>
          html { font-size: 62.5%; }
          a { display: block; position: relative; font-size: 20px; }
          .icon { font-size: .8rem; }
        </style>
        <a class="sub-pin" href="/"><span class="icon">a</span>Story</a>
        "#,
        300.0,
    );
    let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 300.0, 80.0);
    let icon_sizes = list
        .commands
        .iter()
        .filter_map(|command| match command {
            PaintCmd::Text {
                text, font_size, ..
            } if text == "a" => Some(*font_size),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(icon_sizes, vec![8.0], "rem must use the root's 10px size");
}

#[test]
fn painted_rem_radius_uses_document_root_font_size() {
    use crate::renderer::display_list::PaintCmd;

    let mut renderer = Renderer::new();
    let doc = renderer.load_html(
        r#"
        <style>
          html { font-size: 62.5%; }
          body { margin: 0; }
          .box { width: 40px; height: 40px; background: red; border-radius: 1rem; }
        </style>
        <div class="box"></div>
        "#,
        100.0,
    );
    let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 100.0, 100.0);
    let radius = list.commands.iter().find_map(|command| match command {
        PaintCmd::FillRect { color, radius, .. }
            if color.r == 255 && color.g == 0 && color.b == 0 =>
        {
            Some(radius[0])
        }
        _ => None,
    });
    assert_eq!(radius, Some(10.0));
}

#[test]
fn flex_pseudo_text_is_centered_as_an_anonymous_flex_item() {
    use crate::renderer::display_list::PaintCmd;

    let mut renderer = Renderer::new();
    let doc = renderer.load_html(
        r#"
        <style>
          html { font-size: 62.5%; }
          body { margin: 0; }
          span { display: block; position: relative; height: 30px; }
          span::before { content: "a"; display: inline-flex; position: absolute;
            left: 0; top: 0; width: 2rem; height: 2rem; align-items: center;
            justify-content: center; font-size: .8rem; line-height: 2rem;
            background: rgb(253, 222, 160); }
        </style>
        <span></span>
        "#,
        100.0,
    );
    let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 100.0, 50.0);
    let text_x = list.commands.iter().find_map(|command| match command {
        PaintCmd::Text {
            text, x, font_size, ..
        } if text == "a" && *font_size == 8.0 => Some(*x),
        _ => None,
    });
    assert!(
        matches!(text_x, Some(x) if x > 5.0 && x < 12.0),
        "pseudo glyph must be centered in its 20px flex box: {text_x:?}"
    );
}

#[test]
fn svg_stroke_current_color_does_not_get_filled() {
    let pm = render_html(
        r#"
        <style>
          body { margin: 0; background: white; }
          svg { color: rgb(0, 128, 0); }
        </style>
        <svg width="80" height="40" viewBox="0 0 80 40">
          <path d="M5 5 L75 5 L75 35 Z" fill="none" stroke="currentColor" stroke-width="4"/>
        </svg>
        "#,
        90,
        50,
    );

    let (sr, sg, sb, _) = pixel(&pm, 40, 5);
    assert!(
        sg > sr && sg > sb,
        "stroke should resolve currentColor through SVG rasterization; got rgb({sr}, {sg}, {sb})"
    );

    let (ir, ig, ib, _) = pixel(&pm, 60, 20);
    assert!(
        ir > 240 && ig > 240 && ib > 240,
        "stroke-only SVG path must not receive an injected fill; got rgb({ir}, {ig}, {ib})"
    );
}

#[test]
fn box_shadow_blur_softens_outside_the_shadow_rect() {
    let pm = render_html(
        r#"
        <style>
          body { margin: 0; background: white; }
          #box { margin: 40px; width: 40px; height: 40px; background: white; box-shadow: 0 0 12px black; }
        </style>
        <div id="box"></div>
        "#,
        140,
        140,
    );
    let (r, g, b, _a) = pixel(&pm, 35, 60);

    assert!(
        r < 250 && g < 250 && b < 250,
        "blurred box-shadow should paint soft pixels outside the box edge; got rgb({r}, {g}, {b})"
    );
}

#[test]
fn inset_box_shadow_blur_softens_toward_the_center() {
    let pm = render_html(
        r#"<style>body{margin:0;background:white}#box{margin:20px;width:100px;height:100px;background:white;box-shadow:inset 0 0 12px black}</style><div id="box"></div>"#,
        140,
        140,
    );
    let edge = pixel(&pm, 24, 70).0;
    let transition = pixel(&pm, 32, 70).0;
    let center = pixel(&pm, 70, 70).0;
    let outside = pixel(&pm, 16, 70).0;
    assert!(
        edge < transition && transition < center,
        "inset blur should fade inward: {edge}, {transition}, {center}"
    );
    assert!(
        outside > 245,
        "inset shadow must not paint outside the box: {outside}"
    );
}

#[test]
fn zero_blur_box_shadow_paints_only_visible_shadow_difference() {
    let pm = render_html(
        r#"
        <style>
          body { margin: 0; background: white; }
          #box { margin: 40px; width: 100px; height: 32px; box-shadow: 0 1px 0 rgb(200, 204, 209); }
        </style>
        <div id="box"></div>
        "#,
        180,
        100,
    );

    let (ir, ig, ib, _) = pixel(&pm, 50, 50);
    assert!(
        ir > 245 && ig > 245 && ib > 245,
        "zero-blur outer shadow must not fill the element interior; got rgb({ir}, {ig}, {ib})"
    );

    let (lr, lg, lb, _) = pixel(&pm, 50, 72);
    assert!(
        (lr as i16 - 200).abs() <= 8
            && (lg as i16 - 204).abs() <= 8
            && (lb as i16 - 209).abs() <= 8,
        "zero-blur offset shadow should still paint the exposed bottom line; got rgb({lr}, {lg}, {lb})"
    );
}

#[test]
fn zero_blur_rounded_shadow_does_not_paint_square_corners() {
    let pm = render_html(
        r#"<style>body{margin:0;background:white}#avatar{margin:40px;width:60px;height:60px;border-radius:50%;box-shadow:0 0 0 2px black}</style><div id="avatar"></div>"#,
        140,
        140,
    );
    let (cr, cg, cb, _) = pixel(&pm, 40, 40);
    assert!(
        cr > 245 && cg > 245 && cb > 245,
        "rounded shadow painted a square corner"
    );
    let (tr, tg, tb, _) = pixel(&pm, 70, 39);
    assert!(
        tr < 100 && tg < 100 && tb < 100,
        "rounded shadow is missing at the top edge"
    );
}

#[test]
fn leading_space_in_split_text_run_renders_like_unsplit_text() {
    let html = |body: &str| {
        format!(
            r#"
        <style>
          body {{ margin: 0; background: white; color: black; font: 32px/40px Menlo; }}
          span {{ color: black; }}
        </style>
        <div>{body}</div>
        "#
        )
    };
    let joined = render_html(&html("<span>A</span>B"), 140, 50);
    let split = render_html(&html("<span>A</span> B"), 140, 50);

    fn max_blank_gap_between_glyphs(pm: &Pixmap) -> u32 {
        let mut first_ink = None;
        let mut last_ink = None;
        let mut ink_columns = Vec::new();
        for x in 0..pm.width() {
            let mut has_ink = false;
            for y in 0..pm.height() {
                let (r, g, b, _) = pixel(pm, x, y);
                if r < 120 && g < 120 && b < 120 {
                    has_ink = true;
                    break;
                }
            }
            if has_ink {
                first_ink.get_or_insert(x);
                last_ink = Some(x);
            }
            ink_columns.push(has_ink);
        }
        let (Some(first), Some(last)) = (first_ink, last_ink) else {
            return 0;
        };
        let mut best = 0;
        let mut run = 0;
        for x in first..=last {
            if ink_columns[x as usize] {
                best = best.max(run);
                run = 0;
            } else {
                run += 1;
            }
        }
        best.max(run)
    }

    let joined_gap = max_blank_gap_between_glyphs(&joined);
    let split_gap = max_blank_gap_between_glyphs(&split);
    assert!(
        split_gap > joined_gap + 6,
        "split text with a leading-space run should render an actual word gap; joined gap {joined_gap}, split gap {split_gap}"
    );
}

#[test]
fn text_shadow_blur_softens_outside_the_glyphs() {
    let pm = render_html(
        r#"
        <style>
          body { margin: 0; background: white; }
          #text { margin-left: 24px; margin-top: 16px; color: transparent; text-shadow: 0 0 8px black; font: 48px/56px sans-serif; }
        </style>
        <div id="text">MM</div>
        "#,
        180,
        100,
    );

    let mut found_soft_shadow = false;
    for x in 12..22 {
        for y in 25..70 {
            let (r, g, b, _a) = pixel(&pm, x, y);
            if r < 250 && g < 250 && b < 250 {
                found_soft_shadow = true;
                break;
            }
        }
        if found_soft_shadow {
            break;
        }
    }

    assert!(
        found_soft_shadow,
        "blurred text-shadow should paint soft pixels outside the glyph origin"
    );
}

#[test]
fn normal_selection_preserves_mixed_script_glyph_pixels_and_cache() {
    for scale in [1.0, 2.0] {
        let mut renderer = Renderer::new();
        renderer.set_scale(scale);
        let mut doc = renderer.load_html(
            "<style>body{margin:0;background:white}\
             #text{font:20px/30px sans-serif;color:rgb(51,102,204)}\
             #text a{color:inherit}\
             #text::selection{background:transparent;color:rgb(51,102,204)}</style>\
             <p id=text><b>English</b> · <bdi>العربية</bdi> · \
             <a href=my>မြန်မာဘာသာ</a> · <i>français</i></p>",
            700.0,
        );
        let id = doc.get_element_by_id("text").unwrap();
        let flat = crate::layout::inline_layout::collect_flat_text(doc.get_node(id).unwrap());
        let start = flat.find("မြန်မာဘာသာ").unwrap();
        let link = doc.get_node(doc.query_selector("#text a").unwrap()).unwrap();
        assert_eq!(link.style.text.color,
            doc.get_node(id).unwrap().style.selection_style.as_ref().unwrap().text.color,
            "the unchanged-foreground comparison requires matching used colors");
        doc.editor.caret_visible = false;
        let mut before = Pixmap::new((700.0 * scale) as u32, (100.0 * scale) as u32).unwrap();
        renderer.render(&mut doc, &mut before, scale);
        let font_signature = webcanvas::fonts::font_resource_signature(&renderer.font_system);
        let layout_generation = doc.layout_generation;
        let geometry = |doc: &crate::Document| {
            doc.get_node(id).unwrap().layout.line_cache.iter().map(|line| (
                line.text_start, line.text_length, line.x, line.y, line.width, line.height,
                line.char_x_key, line.char_x.clone(),
            )).collect::<Vec<_>>()
        };
        let original_geometry = geometry(&doc);
        doc.editor.set_caret_from_hit(id, start, false);
        doc.editor.set_caret_from_hit(id, start + "မြ".len(), true);
        doc.editor.caret_visible = false;
        let mut selected = before.clone();
        for _ in 0..2 {
            renderer.render(&mut doc, &mut selected, scale);
            assert!(font_signature == webcanvas::fonts::font_resource_signature(&renderer.font_system),
                "selection comparison requires the same font resources");
            assert_eq!(doc.layout_generation, layout_generation);
            assert_eq!(geometry(&doc), original_geometry);
            let first_difference = before.pixels().iter().zip(selected.pixels()).enumerate()
                .find(|(_, (a, b))| a != b)
                .map(|(index, (a, b))| (index as u32 % before.width(), index as u32 / before.width(), a, b));
            assert!(before.data() == selected.data(),
                "selecting an unchanged foreground must not reshape, shift or double-blend glyphs at scale={scale}: first={first_difference:?}");
        }
        doc.editor.sel_start = doc.editor.sel_end;
        renderer.render(&mut doc, &mut selected, scale);
        assert!(font_signature == webcanvas::fonts::font_resource_signature(&renderer.font_system));
        assert_eq!(doc.layout_generation, layout_generation);
        assert_eq!(geometry(&doc), original_geometry);
        assert!(before.data() == selected.data(), "clearing selection must restore the original pixels at scale={scale}");
    }
}

#[test]
fn normal_selection_recolors_original_glyph_coverage_once() {
    for scale in [1.0, 2.0] {
        let mut renderer = Renderer::new();
        renderer.set_scale(scale);
        let mut doc = renderer.load_html(
            "<style>body{margin:0;background:white}#text{font:20px/30px sans-serif;color:black}\
             #text a{color:inherit;text-decoration:none}\
             #text::selection{background:transparent;color:red}</style>\
             <p id=text><b>English</b> · <bdi>العربية</bdi> · <a href=my>မြန်မာဘာသာ</a> · <i>français</i></p>",
            700.0,
        );
        let id = doc.get_element_by_id("text").unwrap();
        let node = doc.get_node(id).unwrap();
        let flat = crate::layout::inline_layout::collect_flat_text(node);
        let start = flat.find("မြန်မာဘာသာ").unwrap();
        let end = start + "မြ".len();
        let line = &node.layout.line_cache[0];
        let left = (crate::layout::hit_test::get_caret_x(&flat, &node.layout.inline_runs, line, start)
            + line.text_x_offset) * scale;
        let right = (crate::layout::hit_test::get_caret_x(&flat, &node.layout.inline_runs, line, end)
            + line.text_x_offset) * scale;
        let top = line.y * scale;
        let bottom = (line.y + line.height) * scale;
        doc.editor.caret_visible = false;
        let mut before = Pixmap::new((700.0 * scale) as u32, (100.0 * scale) as u32).unwrap();
        renderer.render(&mut doc, &mut before, scale);
        doc.editor.set_caret_from_hit(id, start, false);
        doc.editor.set_caret_from_hit(id, end, true);
        doc.editor.caret_visible = false;
        let mut selected = before.clone();
        let mut recolored = 0;
        for _ in 0..2 {
            renderer.render(&mut doc, &mut selected, scale);
            for (index, (original, painted)) in before.pixels().iter().zip(selected.pixels()).enumerate() {
                let x = (index as u32 % before.width()) as f32 + 0.5;
                let y = (index as u32 / before.width()) as f32 + 0.5;
                if x >= left && x < right && y >= top && y < bottom {
                    assert_eq!((painted.red(), painted.green(), painted.blue(), painted.alpha()),
                        (255, original.green(), original.blue(), original.alpha()),
                        "recolor must retain the original coverage at ({x},{y}) scale={scale}");
                    recolored += usize::from(original != painted);
                } else {
                    assert_eq!(original, painted, "selection must not alter neighboring glyphs at scale={scale}");
                }
            }
        }
        assert!(recolored > 0);
    }
}

#[test]
fn render_contenteditable_selection_uses_selection_background() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(
        r#"<style>
           body { margin: 0; background: white; }
           #ed { font: 20px/24px sans-serif; color: black; }
           #ed::selection { background-color: rgb(255, 0, 0); color: white; }
           </style>
           <div id="ed" contenteditable>hello world</div>"#,
        240.0,
    );
    let ed = doc.get_element_by_id("ed").unwrap();
    doc.editor.caret_box = Some(ed);
    doc.editor.caret_local = 5;
    doc.editor.sel_start = 0;
    doc.editor.sel_end = 5;
    doc.editor.caret_visible = false;

    let line = doc
        .get_box_by_id(ed)
        .unwrap()
        .layout
        .line_cache
        .first()
        .cloned()
        .expect("contenteditable text should have a line");
    let x = (line.x + line.char_x.get(2).copied().unwrap_or(20.0)).round() as u32;
    let y = (line.y + line.height / 2.0).round() as u32;

    let mut pixmap = Pixmap::new(240, 80).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    let (r, g, b, a) = pixel(&pixmap, x, y);

    assert!(
        a > 0 && r > 200 && g < 80 && b < 80,
        "::selection background should paint red at ({x},{y}), got rgba({r},{g},{b},{a})"
    );
}

#[test]
fn render_plain_text_selection_uses_selection_background() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(
        r#"<style>
           body { margin: 0; background: white; }
           #text { font: 20px/24px sans-serif; color: black; }
           #text::selection { background-color: rgb(255, 0, 0); color: white; }
           </style>
           <div id="text">hello world</div>"#,
        240.0,
    );
    let text = doc.get_element_by_id("text").unwrap();
    doc.editor.caret_box = Some(text);
    doc.editor.sel_start = 0;
    doc.editor.sel_end = 5;
    doc.editor.caret_visible = false;

    let line = doc
        .get_box_by_id(text)
        .unwrap()
        .layout
        .line_cache
        .first()
        .unwrap();
    let x = (line.x + line.char_x.get(2).copied().unwrap_or(20.0)).round() as u32;
    let y = (line.y + line.height / 2.0).round() as u32;
    let mut pixmap = Pixmap::new(240, 80).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    let (r, g, b, a) = pixel(&pixmap, x, y);
    assert!(a > 0 && r > 200 && g < 80 && b < 80);
}

#[test]
fn render_contenteditable_selection_uses_selection_foreground() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(
        r#"<style>
           body { margin: 0; background: white; }
           #ed { font: 48px/56px sans-serif; color: black; }
           #ed::selection { background-color: black; color: rgb(0, 255, 0); }
           </style>
           <div id="ed" contenteditable>MMMM</div>"#,
        240.0,
    );
    let ed = doc.get_element_by_id("ed").unwrap();
    doc.editor.caret_box = Some(ed);
    doc.editor.caret_local = 4;
    doc.editor.sel_start = 0;
    doc.editor.sel_end = 4;
    doc.editor.caret_visible = false;

    let mut pixmap = Pixmap::new(240, 90).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);

    let mut green_pixels = 0usize;
    for y in 0..70 {
        for x in 0..180 {
            let (r, g, b, a) = pixel(&pixmap, x, y);
            if a > 0 && g > 160 && r < 80 && b < 80 {
                green_pixels += 1;
            }
        }
    }

    assert!(
        green_pixels > 20,
        "::selection foreground should repaint selected text green; found {green_pixels} green pixels"
    );
}

#[test]
fn element_scrollbar_color_paints_track_and_thumb() {
    let pm = render_html(
        r#"
        <style>
        * { margin: 0; padding: 0; }
        #scroller {
            width: 40px;
            height: 40px;
            overflow-y: scroll;
            scrollbar-color: rgb(255, 0, 0) rgb(0, 255, 0);
            background: white;
        }
        #content { height: 120px; }
        </style>
        <div id="scroller"><div id="content"></div></div>
    "#,
        80,
        80,
    );

    let (tr, tg, tb, _) = pixel(&pm, 35, 30);
    assert!(
        tg > 180 && tr < 80 && tb < 80,
        "scrollbar track should use scrollbar-color track, got rgba({tr},{tg},{tb},_)"
    );

    let (r, g, b, _) = pixel(&pm, 35, 5);
    assert!(
        r > 180 && g < 80 && b < 80,
        "scrollbar thumb should use scrollbar-color thumb, got rgba({r},{g},{b},_)"
    );
}

#[test]
fn horizontal_element_scrollbar_color_paints_track_and_thumb() {
    let pm = render_html(
        r#"
        <style>
        * { margin: 0; padding: 0; }
        #scroller {
            width: 40px;
            height: 40px;
            overflow-x: scroll;
            overflow-y: hidden;
            white-space: nowrap;
            scrollbar-color: rgb(255, 0, 0) rgb(0, 255, 0);
            background: white;
        }
        #content { display: inline-block; width: 120px; height: 20px; }
        </style>
        <div id="scroller"><div id="content"></div></div>
    "#,
        80,
        80,
    );

    let (tr, tg, tb, _) = pixel(&pm, 30, 35);
    assert!(
        tg > 180 && tr < 80 && tb < 80,
        "horizontal scrollbar track should use scrollbar-color track, got rgba({tr},{tg},{tb},_)"
    );

    let (r, g, b, _) = pixel(&pm, 5, 35);
    assert!(
        r > 180 && g < 80 && b < 80,
        "horizontal scrollbar thumb should use scrollbar-color thumb, got rgba({r},{g},{b},_)"
    );
}

#[test]
fn two_axis_element_scrollbars_leave_a_separate_corner() {
    use crate::renderer::display_list::PaintCmd;
    use crate::renderer::display_list_builder::build_display_list;
    use crate::types::Color;
    let doc = parse_and_layout(
        r#"<style>
            * { margin: 0; padding: 0; }
            #box { width: 40px; height: 40px; overflow: scroll;
                   scrollbar-color: red rgb(0, 255, 0); }
            #inner { width: 120px; height: 120px; }
           </style><div id="box"><div id="inner"></div></div>"#,
        80.0,
    );
    let list = build_display_list(&doc.root, 80.0, 80.0);
    let tracks: Vec<_> = list
        .commands
        .iter()
        .filter_map(|command| {
            if let PaintCmd::FillRect { rect, color, .. } = command {
                (*color == Color::rgb(0, 255, 0)).then_some(*rect)
            } else {
                None
            }
        })
        .collect();
    assert!(
        tracks
            .iter()
            .any(|rect| rect.x == 30.0 && rect.y == 0.0 && rect.w == 10.0 && rect.h == 30.0),
        "vertical track: {tracks:?}"
    );
    assert!(
        tracks
            .iter()
            .any(|rect| rect.x == 0.0 && rect.y == 30.0 && rect.w == 30.0 && rect.h == 10.0),
        "horizontal track: {tracks:?}"
    );
    assert!(
        tracks
            .iter()
            .any(|rect| rect.x == 30.0 && rect.y == 30.0 && rect.w == 10.0 && rect.h == 10.0),
        "corner: {tracks:?}"
    );
}

#[test]
fn stable_vertical_gutters_bound_the_horizontal_scrollbar() {
    use crate::renderer::display_list::PaintCmd;
    use crate::renderer::display_list_builder::build_display_list;
    use crate::types::Color;

    for (gutter, expected_x, expected_width) in
        [("stable", 0.0, 30.0), ("stable both-edges", 10.0, 20.0)]
    {
        let doc = parse_and_layout(
            &format!(
                "<style>* {{ margin:0; padding:0 }} #box {{ width:40px; height:40px; overflow-x:scroll; overflow-y:hidden; scrollbar-gutter:{gutter}; scrollbar-color:red rgb(0,255,0) }}</style><div id=box></div>"
            ),
            80.0,
        );
        let list = build_display_list(&doc.root, 80.0, 80.0);
        let tracks: Vec<_> = list
            .commands
            .iter()
            .filter_map(|command| match command {
                PaintCmd::FillRect { rect, color, .. } if *color == Color::rgb(0, 255, 0) => {
                    Some(*rect)
                }
                _ => None,
            })
            .collect();
        assert_eq!(tracks.len(), 1, "{gutter}: {tracks:?}");
        assert_eq!(tracks[0].x, expected_x, "{gutter}");
        assert_eq!(tracks[0].y, 30.0, "{gutter}");
        assert_eq!(tracks[0].w, expected_width, "{gutter}");
        assert_eq!(tracks[0].h, 10.0, "{gutter}");
    }
}

#[test]
fn stable_gutter_auto_overflow_paints_horizontal_scrollbar() {
    use crate::renderer::display_list::PaintCmd;
    use crate::renderer::display_list_builder::build_display_list;
    use crate::types::Color;

    let doc = parse_and_layout(
        "<style>*{margin:0;padding:0} #box{width:100px;height:40px;overflow-x:auto;overflow-y:hidden;scrollbar-gutter:stable both-edges;scrollbar-color:red rgb(0,255,0)} #child{width:90px;height:10px}</style><div id=box><div id=child></div></div>",
        800.0,
    );
    let list = build_display_list(&doc.root, 800.0, 80.0);
    assert!(list.commands.iter().any(|command| matches!(
        command,
        PaintCmd::FillRect { rect, color, .. }
            if *color == Color::rgb(0, 255, 0)
                && rect.x == 10.0
                && rect.y == 30.0
                && rect.w == 80.0
                && rect.h == 10.0
    )));
}

#[test]
fn overflow_scroll_paints_both_tracks_without_content_overflow() {
    use crate::renderer::display_list::PaintCmd;
    use crate::renderer::display_list_builder::build_display_list;
    use crate::types::Color;

    for (overflow, expected_tracks) in [("scroll", 3), ("auto", 0)] {
        let doc = parse_and_layout(
            &format!(
                "<style>* {{ margin:0; padding:0 }} #box {{ width:40px; height:40px; overflow:{overflow}; scrollbar-color:red rgb(0,255,0) }}</style><div id=box></div>"
            ),
            80.0,
        );
        let list = build_display_list(&doc.root, 80.0, 80.0);
        let tracks: Vec<_> = list
            .commands
            .iter()
            .filter_map(|command| match command {
                PaintCmd::FillRect { rect, color, .. } if *color == Color::rgb(0, 255, 0) => {
                    Some(*rect)
                }
                _ => None,
            })
            .collect();
        assert_eq!(tracks.len(), expected_tracks, "{overflow}: {tracks:?}");
        if overflow == "scroll" {
            assert!(
                tracks
                    .iter()
                    .any(|r| r.x == 30.0 && r.y == 0.0 && r.h == 30.0)
            );
            assert!(
                tracks
                    .iter()
                    .any(|r| r.x == 0.0 && r.y == 30.0 && r.w == 30.0)
            );
            assert!(
                tracks
                    .iter()
                    .any(|r| r.x == 30.0 && r.y == 30.0 && r.w == 10.0 && r.h == 10.0)
            );
        }
    }
}

#[test]
fn padded_scrollbar_tracks_reach_the_padding_box_corner() {
    use crate::renderer::display_list::PaintCmd;
    use crate::renderer::display_list_builder::build_display_list;
    use crate::types::Color;

    let doc = parse_and_layout(
        r#"<style>
            * { margin: 0; box-sizing: content-box; }
            #box { width: 40px; height: 40px; padding: 10px; overflow: scroll;
                   scrollbar-color: red rgb(0, 255, 0); }
            #inner { width: 120px; height: 120px; }
           </style><div id="box"><div id="inner"></div></div>"#,
        100.0,
    );
    let list = build_display_list(&doc.root, 100.0, 100.0);
    let tracks: Vec<_> = list
        .commands
        .iter()
        .filter_map(|command| {
            if let PaintCmd::FillRect { rect, color, .. } = command {
                (*color == Color::rgb(0, 255, 0)).then_some(*rect)
            } else {
                None
            }
        })
        .collect();
    assert!(
        tracks
            .iter()
            .any(|r| r.x == 50.0 && r.y == 0.0 && r.w == 10.0 && r.h == 50.0),
        "vertical track: {tracks:?}"
    );
    assert!(
        tracks
            .iter()
            .any(|r| r.x == 0.0 && r.y == 50.0 && r.w == 50.0 && r.h == 10.0),
        "horizontal track: {tracks:?}"
    );
    assert!(
        tracks
            .iter()
            .any(|r| r.x == 50.0 && r.y == 50.0 && r.w == 10.0 && r.h == 10.0),
        "corner: {tracks:?}"
    );

    let box_node = crate::dom::query_selector(&doc.root, "#box").unwrap();
    let content = box_node.layout.content_rect;
    let padding = box_node.layout.padding_rect;
    let expected_thumb_h = (50.0 * padding.h
        / (box_node.layout.scroll_height + padding.h - content.h))
        .max(20.0)
        .min(50.0);
    let track_w = padding.w - box_node.style.scrollbar_width_px();
    let scrollport_w = box_node.scrollport_content_width();
    let expected_thumb_w = (track_w * track_w
        / (box_node.layout.scroll_width.max(scrollport_w) + track_w - scrollport_w))
        .max(20.0)
        .min(track_w);
    let thumbs: Vec<_> = list
        .commands
        .iter()
        .filter_map(|command| {
            if let PaintCmd::FillRect { rect, color, .. } = command {
                (*color == Color::rgb(255, 0, 0)).then_some(*rect)
            } else {
                None
            }
        })
        .collect();
    assert!(
        thumbs
            .iter()
            .any(|r| r.x == 51.0 && (r.h - (expected_thumb_h - 2.0)).abs() < 0.01),
        "vertical thumb: {thumbs:?}"
    );
    assert!(
        thumbs
            .iter()
            .any(|r| r.y == 51.0 && (r.w - (expected_thumb_w - 2.0)).abs() < 0.01),
        "horizontal thumb: {thumbs:?}"
    );
}

// ── Flex nav: li items inside a flex ul must not overlap ──────────────────────

#[test]
fn layout_flex_nav_li_items_no_overlap() {
    // A flex <ul> with <li> items: each li must start after the previous one ends.
    // Historically, compute_intrinsic_width treated list-item children as block children
    // (taking max width), which caused the outer flex to assign too-small a width to the
    // ul, which then squished all li items to near-zero causing visual overlap.
    
    let doc = parse_and_layout(
        r#"
        <style>
        * { margin: 0; padding: 0; box-sizing: border-box; }
        .nav { display: flex; width: 600px; }
        .links { display: flex; gap: 20px; list-style: none; }
        </style>
        <nav class="nav">
          <ul class="links">
            <li>World</li>
            <li>Politics</li>
            <li>Science</li>
          </ul>
        </nav>
    "#,
        600.0,
    );

    // Collect li border_rect x positions
    let mut li_boxes: Vec<f32> = Vec::new();
    fn collect_li(node: &crate::types::WebCore, out: &mut Vec<f32>) {
        if node.tag == "li" {
            out.push(node.layout.border_rect.x);
        }
        for ch in &node.children {
            collect_li(ch, out);
        }
    }
    collect_li(&doc.root, &mut li_boxes);

    assert_eq!(
        li_boxes.len(),
        3,
        "expected 3 li boxes, got {}",
        li_boxes.len()
    );
    // Each li must start strictly after the previous one (no overlap)
    assert!(
        li_boxes[1] > li_boxes[0] + 5.0,
        "Politics li should start after World li; World.x={} Politics.x={}",
        li_boxes[0],
        li_boxes[1]
    );
    assert!(
        li_boxes[2] > li_boxes[1] + 5.0,
        "Science li should start after Politics li; Politics.x={} Science.x={}",
        li_boxes[1],
        li_boxes[2]
    );
}

// ── Absolute positioned child height from inset: 0 ───────────────────────────

#[test]
fn layout_abs_inset_zero_fills_parent_height() {
    // position:absolute; inset:0 must give the child the same height as the parent.
    use super::harness::find_box;
    let doc = parse_and_layout(
        r#"
        <style>
        * { margin: 0; padding: 0; box-sizing: border-box; }
        .parent { width: 200px; height: 100px; position: relative; }
        .child  { position: absolute; inset: 0; }
        </style>
        <div class="parent"><div class="child"></div></div>
    "#,
        200.0,
    );
    let child = find_box(&doc.root, &|b| {
        b.attributes
            .get("class")
            .map(|c| c == "child")
            .unwrap_or(false)
    })
    .expect("child not found");
    assert!(
        (child.layout.border_rect.w - 200.0).abs() < 1.0,
        "inset:0 child width should be 200, got {}",
        child.layout.border_rect.w
    );
    assert!(
        (child.layout.border_rect.h - 100.0).abs() < 1.0,
        "inset:0 child height should be 100, got {}",
        child.layout.border_rect.h
    );
}

// ── Blend mode: solid colors ──────────────────────────────────────────────────

#[test]
fn render_blend_multiply_solid_colors() {
    // Red stage (255,0,0) + blue overlay (inset:0) with multiply → near-black
    let pm = render_html(
        r#"
        <style>
        * { margin: 0; padding: 0; box-sizing: border-box; }
        .stage { width: 100px; height: 100px; background: #ff0000; position: relative; }
        .overlay { position: absolute; inset: 0; background: #0000ff; mix-blend-mode: multiply; }
        </style>
        <div class="stage"><div class="overlay"></div></div>
    "#,
        100,
        100,
    );
    let (r, g, b, _) = pixel(&pm, 50, 50);
    // multiply(red, blue) = (255*0/255, 0*0/255, 0*255/255) = (0,0,0) → black
    assert!(
        r < 20,
        "multiply red*blue should give near-black red channel, got {r}"
    );
    assert!(
        b < 20,
        "multiply red*blue should give near-black blue channel, got {b}"
    );    assert!(g < 20, "multiply red*blue should give a near-black green channel, got {g}");
}

#[test]
fn render_blend_screen_solid_colors() {
    // Red stage (255,0,0) + blue overlay (inset:0) with screen → bright magenta
    let pm = render_html(
        r#"
        <style>
        * { margin: 0; padding: 0; box-sizing: border-box; }
        .stage { width: 100px; height: 100px; background: #ff0000; position: relative; }
        .overlay { position: absolute; inset: 0; background: #0000ff; mix-blend-mode: screen; }
        </style>
        <div class="stage"><div class="overlay"></div></div>
    "#,
        100,
        100,
    );
    let (r, g, b, _) = pixel(&pm, 50, 50);
    // screen(red, blue) = 1-(1-1)*(1-0)=1 for R; 1-(1-0)*(1-1)=1 for B → magenta (255,0,255)
    assert!(
        r > 200,
        "screen red*blue should give bright red channel, got {r}"
    );
    assert!(
        b > 200,
        "screen red*blue should give bright blue channel, got {b}"
    );    assert!(g < 20, "screen red*blue (magenta) should leave green near zero, got {g}");
}

#[test]
fn render_blend_normal_vs_multiply_differ() {
    // Verify that multiply and normal produce different pixels
    let normal_pm = render_html(
        r#"
        <style>
        * { margin: 0; padding: 0; box-sizing: border-box; }
        .stage { width: 100px; height: 100px; background: #ff6600; position: relative; }
        .overlay { position: absolute; inset: 0; background: #0066ff; mix-blend-mode: normal; }
        </style>
        <div class="stage"><div class="overlay"></div></div>
    "#,
        100,
        100,
    );
    let multiply_pm = render_html(
        r#"
        <style>
        * { margin: 0; padding: 0; box-sizing: border-box; }
        .stage { width: 100px; height: 100px; background: #ff6600; position: relative; }
        .overlay { position: absolute; inset: 0; background: #0066ff; mix-blend-mode: multiply; }
        </style>
        <div class="stage"><div class="overlay"></div></div>
    "#,
        100,
        100,
    );
    let (nr, ng, nb, _) = pixel(&normal_pm, 50, 50);
    let (mr, mg, mb, _) = pixel(&multiply_pm, 50, 50);
    // normal shows the blue overlay; multiply: orange*blue = much darker
    assert_ne!(
        (nr, nb),
        (mr, mb),
        "normal and multiply should produce different pixels; normal=({nr},{ng},{nb}) multiply=({mr},{mg},{mb})"
    );
    let normal_luma = nr as u32 + ng as u32 + nb as u32;
    let multiply_luma = mr as u32 + mg as u32 + mb as u32;
    assert!(
        multiply_luma < normal_luma,
        "multiply should be darker than normal; normal_luma={normal_luma} multiply_luma={multiply_luma}"
    );
}

#[test]
fn background_blend_mode_multiplies_gradient_over_background_color() {
    let normal_pm = render_html(
        r#"
        <style>
        * { margin: 0; padding: 0; box-sizing: border-box; }
        .box {
            width: 80px;
            height: 80px;
            background-color: #ff0000;
            background-image: linear-gradient(#0000ff, #0000ff);
            background-blend-mode: normal;
        }
        </style>
        <div class="box"></div>
    "#,
        100,
        100,
    );
    let multiply_pm = render_html(
        r#"
        <style>
        * { margin: 0; padding: 0; box-sizing: border-box; }
        .box {
            width: 80px;
            height: 80px;
            background-color: #ff0000;
            background-image: linear-gradient(#0000ff, #0000ff);
            background-blend-mode: multiply;
        }
        </style>
        <div class="box"></div>
    "#,
        100,
        100,
    );

    let (nr, ng, nb, _) = pixel(&normal_pm, 40, 40);
    let (mr, mg, mb, _) = pixel(&multiply_pm, 40, 40);
    assert!(
        nb > 200 && nr < 40 && ng < 40,
        "normal background blend should paint the blue gradient, got ({nr},{ng},{nb})"
    );
    assert!(
        mr < 40 && mg < 40 && mb < 40,
        "multiply should blend the blue gradient with the red background to black, got ({mr},{mg},{mb})"
    );
}

#[test]
fn background_blend_stack_is_isolated_from_the_page_backdrop() {
    for (background, image, mode, expected) in [
        (
            "transparent",
            "linear-gradient(blue,blue)",
            "multiply",
            (0, 0, 255),
        ),
        (
            "transparent",
            "linear-gradient(rgb(0 0 255 / .5),rgb(0 0 255 / .5))",
            "multiply",
            (127, 0, 128),
        ),
        (
            "rgb(0 255 0 / .5)",
            "linear-gradient(rgb(0 0 255 / .5),rgb(0 0 255 / .5))",
            "multiply",
            (63, 64, 64),
        ),
        (
            "transparent",
            "linear-gradient(blue,blue)",
            "hue",
            (0, 0, 255),
        ),
    ] {
        let html = format!(
            r#"<style>
            body {{ margin:0; background:red; }}
            #box {{ width:60px; height:60px; background-color:{background};
                background-image:{image}; background-blend-mode:{mode}; }}
            </style><div id='box'></div>"#
        );
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp(&html, 100.0, 100.0);
        let mut pixels = tiny_skia::Pixmap::new(100, 100).unwrap();
        for _ in 0..2 {
            renderer.render(&mut doc, &mut pixels, 1.0);
            let actual = pixel(&pixels, 30, 30);
            for (actual, expected) in [
                (actual.0, expected.0),
                (actual.1, expected.1),
                (actual.2, expected.2),
            ] {
                assert!(
                    (i32::from(actual) - expected).abs() <= 2,
                    "{background}, {mode}: {actual} vs {expected}"
                );
            }
            assert_eq!(actual.3, 255);
            assert_eq!(pixel(&pixels, 90, 90), (255, 0, 0, 255));
        }
    }
}

#[test]
fn background_blend_isolation_includes_images_but_not_borders_or_descendants() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(
        r#"<style>body{margin:0;background:red}
            #box{width:60px;height:60px;border:5px solid lime;
                background-image:url('test.png');background-blend-mode:multiply}
            #child{width:20px;height:20px;background:yellow}
            </style><div id='box'><div id='child'></div></div>"#,
        100.0,
        100.0,
    );
    let id = doc.get_element_by_id("box").unwrap();
    let node = doc.get_box_by_id_mut(id).unwrap();
    node.bg_image_data = Some(std::sync::Arc::new(vec![0, 0, 255, 255]));
    node.bg_image_width = 1;
    node.bg_image_height = 1;
    let mut pixels = tiny_skia::Pixmap::new(100, 100).unwrap();
    for _ in 0..2 {
        renderer.render(&mut doc, &mut pixels, 1.0);
        assert_eq!(pixel(&pixels, 2, 30), (0, 255, 0, 255));
        assert_eq!(pixel(&pixels, 10, 10), (255, 255, 0, 255));
        assert_eq!(pixel(&pixels, 40, 40), (0, 0, 255, 255));
    }
}

#[test]
fn text_underline_offset_zero_negative_and_percentage_paint_at_each_dpr() {
    let first_red_row = |offset: &str, position: &str, scale: f32| {
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp(&format!(r#"
            <style>body{{margin:0;background:white}}p{{margin:0;font-size:40px;line-height:60px;
            color:black;text-decoration:underline red solid 2px;text-decoration-skip-ink:none;
            text-underline-position:{position};text-underline-offset:{offset}}}</style><p>offset</p>
        "#), 200.0, 100.0);
        let mut pixels = Pixmap::new((200.0 * scale) as u32, (100.0 * scale) as u32).unwrap();
        renderer.render(&mut doc, &mut pixels, scale);
        (0..pixels.height()).find(|&y| (0..pixels.width()).any(|x| {
            let (r, g, b, a) = pixel(&pixels, x, y);
            r > 200 && g < 80 && b < 80 && a > 200
        })).expect("underline pixels") as f32
    };
    for scale in [1.0, 2.0] {
        let baseline = first_red_row("0", "auto", scale);
        assert!((first_red_row("-4px", "auto", scale) - baseline + 4.0 * scale).abs() <= 1.0);
        assert!((first_red_row("20%", "auto", scale) - baseline - 8.0 * scale).abs() <= 1.0);
        assert!(first_red_row("auto", "auto", scale) > baseline);
        // A font-defined zero position must not gain the UA automatic offset.
        assert_eq!(first_red_row("auto", "from-font", scale), first_red_row("0", "from-font", scale));
        assert!((first_red_row("4px", "from-font", scale)
            - first_red_row("0", "from-font", scale) - 4.0 * scale).abs() <= 1.0);
    }
}

#[test]
fn text_decoration_skip_ink_auto_leaves_descender_gap() {
    let auto_pm = render_html(
        r#"
        <style>
        * { margin: 0; padding: 0; }
        body { background: white; }
        p {
            color: transparent; /* underlines paint below the glyphs */
            font-size: 40px;
            line-height: 1;
            text-decoration: underline;
            text-decoration-color: red;
            text-decoration-thickness: 4px;
            text-decoration-skip-ink: auto;
        }
        </style>
        <p>ag</p>
    "#,
        120,
        70,
    );
    let none_pm = render_html(
        r#"
        <style>
        * { margin: 0; padding: 0; }
        body { background: white; }
        p {
            color: transparent; /* underlines paint below the glyphs */
            font-size: 40px;
            line-height: 1;
            text-decoration: underline;
            text-decoration-color: red;
            text-decoration-thickness: 4px;
            text-decoration-skip-ink: none;
        }
        </style>
        <p>ag</p>
    "#,
        120,
        70,
    );

    let red_pixels = |pm: &Pixmap| {
        let mut count = 0usize;
        for y in 30..60 {
            for x in 35..80 {
                let (r, g, b, _) = pixel(pm, x, y);
                if r > 200 && g < 80 && b < 80 {
                    count += 1;
                }
            }
        }
        count
    };
    let auto_red = red_pixels(&auto_pm);
    let none_red = red_pixels(&none_pm);
    assert!(
        none_red > auto_red + 20,
        "skip-ink:none should paint more continuous underline pixels under descenders; auto={auto_red}, none={none_red}"
    );
}

/// css-text-decor-3 §2.1 (WPT `text-decoration-decorating-box-001`): a line
/// from a decorating box outside a baseline shift stays on that box's
/// baseline and does not skip the shifted glyphs it crosses, so a shifted
/// `x` takes the same underline as an unshifted one.
#[test]
fn a_shifted_childs_ancestor_underline_does_not_skip_its_glyphs() {
    let html = |shift: &str| format!("<style>*{{margin:0}}body{{background:white;font:40px/60px sans-serif}}\
        u{{text-decoration-color:red;text-decoration-thickness:4px}}</style>\
        <div><u><span style='vertical-align:{shift};color:transparent'>xxx</span></u></div>");
    let red = |pm: &Pixmap| (0..60).flat_map(|y| (0..120).map(move |x| (x, y)))
        .filter(|&(x, y)| { let (r, g, b, _) = pixel(pm, x, y); r > 200 && g < 80 && b < 80 }).count();
    let (shifted, plain) = (render_html(&html("-12px"), 120, 60), render_html(&html("baseline"), 120, 60));
    let (shifted, plain) = (red(&shifted), red(&plain));
    assert!(plain > 100 && shifted + 8 >= plain, "shifted={shifted} plain={plain}");
}

#[test]
fn blend_mode_composites_into_enclosing_filter_layer() {
    let pm = render_html(
        r#"
        <style>
        * { margin: 0; padding: 0; box-sizing: border-box; }
        body { background: #ff0000; }
        .group { width: 80px; height: 80px; background: #00ff00; filter: brightness(1); position: relative; }
        .blend { position: absolute; inset: 0; background: #0000ff; mix-blend-mode: multiply; }
        </style>
        <div class="group"><div class="blend"></div></div>
    "#,
        100,
        100,
    );
    let (r, g, b, _) = pixel(&pm, 40, 40);
    assert!(
        r < 30 && g < 30 && b < 30,
        "blue multiply should blend inside the green filtered group, got ({r},{g},{b})"
    );
}

#[test]
fn same_element_filter_runs_before_mix_blend_mode() {
    let pm = render_html(
        r#"
        <style>
        * { margin: 0; padding: 0; box-sizing: border-box; }
        body { background: #ff0000; }
        .box { width: 80px; height: 80px; background: #0000ff; filter: grayscale(1); mix-blend-mode: screen; }
        </style>
        <div class="box"></div>
    "#,
        100,
        100,
    );
    let (r, g, b, _) = pixel(&pm, 40, 40);
    assert!(
        r > 220 && (5..=60).contains(&g) && (5..=60).contains(&b),
        "filter should grayscale blue to its low luminance before screen blending with red, got ({r},{g},{b})"
    );
}

// ── Blend mode: with radial gradient ─────────────────────────────────────────

#[test]
fn render_blend_multiply_gradient_overlay() {
    // Linear base + radial warm overlay (inset:0) with multiply → center darker than normal
    let normal_pm = render_html(
        r#"
        <style>
        * { margin: 0; padding: 0; box-sizing: border-box; }
        .stage { width: 200px; height: 100px; background: linear-gradient(90deg, #1d4ed8, #be185d);
                 position: relative; }
        .overlay { position: absolute; inset: 0;
                   background: radial-gradient(circle at 50% 50%, #fbbf24 0%, #f97316 60%, transparent 100%);
                   mix-blend-mode: normal; }
        </style>
        <div class="stage"><div class="overlay"></div></div>
    "#,
        200,
        100,
    );
    let multiply_pm = render_html(
        r#"
        <style>
        * { margin: 0; padding: 0; box-sizing: border-box; }
        .stage { width: 200px; height: 100px; background: linear-gradient(90deg, #1d4ed8, #be185d);
                 position: relative; }
        .overlay { position: absolute; inset: 0;
                   background: radial-gradient(circle at 50% 50%, #fbbf24 0%, #f97316 60%, transparent 100%);
                   mix-blend-mode: multiply; }
        </style>
        <div class="stage"><div class="overlay"></div></div>
    "#,
        200,
        100,
    );
    let (nr, ng, nb, _) = pixel(&normal_pm, 100, 50);
    let (mr, mg, mb, _) = pixel(&multiply_pm, 100, 50);
    assert!(
        mr != nr || mg != ng || mb != nb,
        "multiply and normal should differ at center; normal=({nr},{ng},{nb}) multiply=({mr},{mg},{mb})"
    );
    let normal_luma = nr as u32 + ng as u32 + nb as u32;
    let multiply_luma = mr as u32 + mg as u32 + mb as u32;
    assert!(
        multiply_luma < normal_luma,
        "multiply should produce darker result than normal; normal_luma={normal_luma} multiply_luma={multiply_luma}"
    );
}

// ── Sticky positioning inside a scrollable div ────────────────────────────────

#[test]
fn layout_sticky_inside_scrollable_div() {
    use super::harness::find_box;
    // A sticky header inside a fixed-height overflow:scroll container.
    // The sticky element should NOT move past clip.y (the top of the div in screen space).
    // Previously the threshold was 0 (top of screen) instead of clip.y, so sticky never
    // kicked in for elements inside a div.
    //
    // We verify layout: the sticky-header exists and has a valid position inside the container.
    let doc = super::harness::parse_and_layout(
        r#"
        <style>
        * { margin: 0; padding: 0; box-sizing: border-box; }
        .container { height: 200px; overflow-y: scroll; position: relative; width: 300px; }
        .sticky-hdr { position: sticky; top: 0; height: 30px; background: red; }
        .content    { height: 600px; }
        </style>
        <div class="container">
          <div class="sticky-hdr">Header</div>
          <div class="content"></div>
        </div>
    "#,
        300.0,
    );
    let hdr = find_box(&doc.root, &|b| {
        b.attributes
            .get("class")
            .map(|c| c == "sticky-hdr")
            .unwrap_or(false)
    })
    .expect("sticky-hdr not found");
    let container = find_box(&doc.root, &|b| {
        b.attributes
            .get("class")
            .map(|c| c == "container")
            .unwrap_or(false)
    })
    .expect("container not found");
    // Header must be inside the container vertically
    assert!(
        hdr.layout.border_rect.y >= container.layout.border_rect.y,
        "sticky-hdr should be at or below container top; hdr.y={} container.y={}",
        hdr.layout.border_rect.y,
        container.layout.border_rect.y
    );
    assert!(
        (hdr.layout.border_rect.h - 30.0).abs() < 1.0,
        "sticky-hdr height should be 30, got {}",
        hdr.layout.border_rect.h
    );
}

#[test]
fn contained_sticky_sidebar_paints_when_other_positioned_boxes_are_deferred() {
    use crate::renderer::display_list::PaintCmd;
    use crate::renderer::display_list_builder::build_display_list_full_with_font_system;

    for containment in ["paint", "layout", "strict"] {
        for scale in [1.0, 2.0] {
            let mut renderer = Renderer::new();
            let html = format!("<style>body{{margin:0;background:white}}#column{{contain:{containment};width:180px;height:900px;padding-top:60px}}#sidebar{{position:sticky;top:10px;height:100px;overflow:auto;background:lime}}p{{margin:0;height:40px}}#other{{position:relative;z-index:1}}</style><div id=column><nav id=sidebar><p>Contents</p><p>Description</p><p>Configuration</p><p>Amenities</p></nav></div><div id=other>Other</div>");
            let mut doc = renderer.load_html_vp(&html, 300.0, 240.0);
            let sidebar = doc.get_element_by_id("sidebar").unwrap();
            assert_eq!(doc.computed_style_property(sidebar, "position"), "sticky");
            let mut pixels = Pixmap::new((300.0 * scale) as u32, (240.0 * scale) as u32).unwrap();
            for scroll in [0.0, 200.0, 0.0] {
                doc.scroll_y = scroll;
                renderer.render(&mut doc, &mut pixels, scale);
                let list = build_display_list_full_with_font_system(
                    &doc.root, 300.0, 240.0, 0.0, scroll, 0, 0,
                    &std::collections::HashSet::new(), "", Some(&mut renderer.font_system),
                );
                for label in ["Contents", "Description"] {
                    assert!(list.commands.iter().any(|cmd| matches!(cmd,
                        PaintCmd::Text { text, .. } if text == label)),
                        "{containment}, scale={scale}, scroll={scroll}: missing {label}");
                }
                let y = if scroll == 0.0 { 65.0 } else { 15.0 };
                let color = pixels.pixel((150.0 * scale) as u32, (y * scale) as u32).unwrap();
                assert_eq!((color.red(), color.green(), color.blue()), (0, 255, 0),
                    "{containment}, scale={scale}, scroll={scroll}: sidebar not painted");
            }
        }
    }
}

#[test]
fn transformed_sticky_boxes_paint_around_their_stuck_origin() {
    for scale in [1.0, 2.0] {
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp("<style>body{margin:0;background:white}#wrapper{height:400px}#sticky{position:sticky;top:10px;width:80px;height:30px;transform:rotate(180deg);background:blue}#child{height:20px;background:lime}</style><div id=wrapper><div style='height:100px'></div><div id=sticky><div id=child></div></div></div><div style='height:500px'></div>", 200.0, 100.0);
        let mut pixels = Pixmap::new((200.0 * scale) as u32, (100.0 * scale) as u32).unwrap();
        renderer.render(&mut doc, &mut pixels, scale);
        let generation = doc.layout_generation;
        for scroll in [150.0, 200.0, 150.0] {
            doc.scroll_y = scroll;
            renderer.render(&mut doc, &mut pixels, scale);
            for (y, expected) in [
                (15.0, (0, 0, 255)),
                (25.0, (0, 255, 0)),
                (45.0, (255, 255, 255)),
            ] {
                let color = pixels
                    .pixel((40.0 * scale) as u32, (y * scale) as u32)
                    .unwrap();
                assert_eq!(
                    (color.red(), color.green(), color.blue()),
                    expected,
                    "scale={scale}, scroll={scroll}, y={y}"
                );
            }
            assert_eq!(doc.layout_generation, generation);
        }
    }
}

#[test]
fn sticky_header_and_inline_button_paint_after_scrolling_past_their_flow_positions() {
    use crate::renderer::display_list::PaintCmd;
    use crate::renderer::display_list_builder::build_display_list_viewport;

    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(
        r#"<style>
            * { margin: 0; padding: 0; }
            .spacer { height: 100px; }
            header { position: sticky; top: 0; display: inline-flex; width: 200px;
                     height: 40px; background: #ffffff; }
            button { position: sticky; top: 0; display: inline-flex; width: 40px;
                     height: 40px; background: #020203; }
            .content { height: 600px; }
        </style>
        <div class="spacer"></div><header>Logo</header><button>Menu</button>
        <div class="content"></div>"#,
        300.0,
    );
    let mut pm = tiny_skia::Pixmap::new(300, 100).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let list = build_display_list_viewport(
        &doc.root,
        300.0,
        100.0,
        0.0,
        250.0,
        250.0,
        350.0,
        0,
        0,
        &std::collections::HashSet::new(),
        "",
    );
    let fills: Vec<_> = list
        .commands
        .iter()
        .enumerate()
        .filter_map(|(index, cmd)| match cmd {
            PaintCmd::FillRect { rect, color, .. } => Some((list.document_rect(index, *rect), color)),
            _ => None,
        })
        .collect();
    let fill_summary: Vec<_> = fills
        .iter()
        .map(|(rect, color)| (rect.x, rect.y, rect.w, rect.h, color.r, color.g, color.b))
        .collect();
    assert!(
        fills.iter().any(|(rect, color)| rect.y + rect.h > 250.0
            && rect.y < 350.0
            && color.r == 255
            && color.g == 255
            && color.b == 255),
        "sticky header background must be painted in the scrolled viewport: {fill_summary:?}"
    );
    assert!(
        fills.iter().any(|(rect, color)| rect.y + rect.h > 250.0
            && rect.y < 350.0
            && color.r == 2
            && color.g == 2
            && color.b == 3),
        "sticky inline button must be painted in the scrolled viewport: {fill_summary:?}"
    );
}

// ── inline-block in flex: background must cover padding ──────────────────────

#[test]
fn layout_inline_block_in_flex_padding_covered() {
    use super::harness::find_box;
    // An inline-block button with horizontal padding inside a flex row nested in a two-column
    // layout (sidebar + content), mirroring graph.html structure.
    // border_rect.w must equal content_rect.w + left_padding + right_padding (24px total).
    // Bug: background (border_rect) was smaller than content+padding, clipping right padding,
    // caused by the outer flex over-shrinking the content column.
    let doc = super::harness::parse_and_layout(
        r#"
        <style>
        * { margin: 0; padding: 0; box-sizing: border-box; }
        .main    { display: flex; }
        .sidebar { width: 170px; min-width: 170px; }
        .content { flex: 1; min-width: 0; }
        .btn-row { display: flex; flex-wrap: wrap; gap: 8px; }
        .btn     { display: inline-block; padding: 5px 12px; background: blue; }
        </style>
        <div class="main">
          <div class="sidebar">Sidebar</div>
          <div class="content">
            <div class="btn-row">
              <span class="btn">All Bar</span>
              <span class="btn">All Line</span>
            </div>
          </div>
        </div>
    "#,
        800.0,
    );
    let btn = find_box(&doc.root, &|b| {
        b.attributes
            .get("class")
            .map(|c| c == "btn")
            .unwrap_or(false)
    })
    .expect("btn not found");
    let pad_total = 12.0 + 12.0; // padding-left + padding-right
    let expected_border_w = btn.layout.content_rect.w + pad_total;
    assert!(
        (btn.layout.border_rect.w - expected_border_w).abs() < 1.5,
        "btn border_rect.w should be content_rect.w + 24 = {expected_border_w}, got {}; \
         content_rect.w={}",
        btn.layout.border_rect.w,
        btn.layout.content_rect.w
    );
    // content must be non-trivial (text was measured)
    assert!(
        btn.layout.content_rect.w > 5.0,
        "btn content_rect.w should be > 5 (text width), got {}",
        btn.layout.content_rect.w
    );
    // sidebar must keep its min-width (not be over-shrunk by flex)
    let sidebar = find_box(&doc.root, &|b| {
        b.attributes
            .get("class")
            .map(|c| c == "sidebar")
            .unwrap_or(false)
    })
    .expect("sidebar not found");
    assert!(
        sidebar.layout.border_rect.w >= 169.0,
        "sidebar must not shrink below min-width 170; got {}",
        sidebar.layout.border_rect.w
    );
}

// ── float:right inside a block renders to the right ──────────────────────────

#[test]
fn layout_float_right_appears_on_right() {
    use super::harness::find_box;
    // A float:right element inside a fixed-width block should be positioned
    // at the right edge of the parent's content area.
    // Bug: float:right elements inside sb-item were not visible at all.
    let doc = super::harness::parse_and_layout(
        r#"
        <style>
        * { margin: 0; padding: 0; box-sizing: border-box; }
        .item  { width: 170px; padding: 5px 8px; }
        .stat  { float: right; }
        </style>
        <div class="item">/home <span class="stat">4,231</span></div>
    "#,
        200.0,
    );
    let stat = find_box(&doc.root, &|b| {
        b.attributes
            .get("class")
            .map(|c| c == "stat")
            .unwrap_or(false)
    })
    .expect("stat not found");
    let item = find_box(&doc.root, &|b| {
        b.attributes
            .get("class")
            .map(|c| c == "item")
            .unwrap_or(false)
    })
    .expect("item not found");
    // The float must be to the right of the midpoint of the content area
    let content_mid = item.layout.content_rect.x + item.layout.content_rect.w / 2.0;
    assert!(
        stat.layout.border_rect.x > content_mid,
        "float:right stat should be in right half; stat.x={} content_mid={} item.content={:?}",
        stat.layout.border_rect.x,
        content_mid,
        item.layout.content_rect
    );
    // Float right edge should be near the content right edge
    let stat_right = stat.layout.border_rect.x + stat.layout.border_rect.w;
    let content_right = item.layout.content_rect.x + item.layout.content_rect.w;
    assert!(
        (stat_right - content_right).abs() < 2.0,
        "float:right right edge should align with content right; stat_right={stat_right} content_right={content_right}"
    );
}

#[test]
fn debug_graph_sidebar_and_button() {
    use super::harness::{find_all_boxes, find_box, parse_and_layout};
    let doc = parse_and_layout(
        r#"
        <style>
        * { margin: 0; padding: 0; box-sizing: border-box; font-size: 10pt; }
        body { background: #0d1117; }
        .main { display: flex; }
        .sidebar { background: #161b22; border-right: 1px solid #30363d;
                   padding: 14px; width: 170px; min-width: 170px; }
        .sidebar h3 { font-size: 9pt; margin: 0 0 8px 0; }
        .sb-item { padding: 5px 8px; margin-bottom: 2px; border-radius: 6px; font-size: 8pt; }
        .sb-item .sstat { float: right; }
        .content { flex: 1; min-width: 0; }
        .btn-row { display: flex; gap: 8px; padding: 0 16px 12px 16px; flex-wrap: wrap; }
        .btn { padding: 5px 12px; border-radius: 6px; font-size: 8pt;
               font-weight: 600; display: inline-block; background: blue; }
        </style>
        <div class="main">
          <div class="sidebar">
            <h3>Pages</h3>
            <div class="sb-item" id="sb-home">/home <span class="sstat">4,231</span></div>
            <div class="sb-item" id="sb-products">/products <span class="sstat">2,847</span></div>
          </div>
          <div class="content">
            <div class="btn-row">
              <span class="btn" id="btn-bar">All Bar</span>
              <span class="btn" id="btn-line">All Line</span>
            </div>
          </div>
        </div>
    "#,
        1024.0,
    );

    // Check sidebar width
    let sidebar = find_box(&doc.root, &|b| {
        b.attributes
            .get("class")
            .map(|c| c == "sidebar")
            .unwrap_or(false)
    })
    .unwrap();
    eprintln!("sidebar border_rect={:?}", sidebar.layout.border_rect);

    // Check sstat float positions
    let sstats = find_all_boxes(&doc.root, &|b| {
        b.attributes
            .get("class")
            .map(|c| c == "sstat")
            .unwrap_or(false)
    });
    for s in &sstats {
        eprintln!(
            "sstat border_rect={:?} margin_rect={:?}",
            s.layout.border_rect, s.layout.margin_rect
        );
    }

    // Check buttons
    let btns = find_all_boxes(
        &doc.root,
        &|b| matches!(b.attributes.get("class"), Some(c) if c.contains("btn")),
    );
    for b in &btns {
        eprintln!(
            "btn '{}' border_rect={:?} content_rect={:?}",
            b.attributes.get("id").unwrap_or(&String::new()),
            b.layout.border_rect,
            b.layout.content_rect
        );
    }
}

// ── Gradient opacity is applied ───────────────────────────────────────────────

/// Regression: draw_gradient ignored node.style.opacity, so `opacity` animation
/// had no visual effect on elements with gradient backgrounds (fade animation bug).
#[test]
fn render_gradient_opacity_applied() {
    // A solid-red gradient at opacity:0.5 over white body.
    // The center pixel should appear as a half-alpha blend (~pink), not full red.
    let pm = render_html(
        r#"
        <style>
        * { margin: 0; padding: 0; box-sizing: border-box; }
        body { background: white; }
        .box { width: 100px; height: 100px;
               background: linear-gradient(red, red);
               opacity: 0.5; }
        </style>
        <div class="box"></div>
    "#,
        150,
        120,
    );
    let (r, g, b, _) = pixel(&pm, 50, 50);
    // red at 50% opacity over white → composited ~(255, 127, 127)
    assert!(
        r > 200,
        "red channel should be high (blend of red+white), got {r}"
    );
    assert!(
        g > 80,
        "green channel should be elevated by white blend (opacity=0.5), got {g}"
    );
    assert!(
        b > 80,
        "blue channel should be elevated by white blend (opacity=0.5), got {b}"
    );
}

#[test]
fn render_opacity_composites_descendants_as_one_group() {
    let pm = render_html(
        r#"
        <style>
        * { margin: 0; padding: 0; box-sizing: border-box; }
        body { background: white; }
        .group { position: relative; width: 100px; height: 100px; opacity: 0.5; }
        .a, .b { position: absolute; top: 0; width: 70px; height: 100px; }
        .a { left: 0; background: red; }
        .b { left: 30px; background: blue; }
        </style>
        <div class="group"><div class="a"></div><div class="b"></div></div>
    "#,
        120,
        120,
    );

    let (_, overlap_g, overlap_b, _) = pixel(&pm, 50, 50);
    assert!(
        overlap_g > 105 && overlap_b > 220,
        "opacity must composite the children as one group over white, got g={overlap_g} b={overlap_b}"
    );
}

#[test]
fn nested_opacity_groups_composite_once_per_element() {
    let html = r#"<style>*{margin:0;padding:0}body{background:white}
           .outer{position:relative;opacity:.5;width:40px;height:40px}
           .inner{opacity:.5;background:red;width:40px;height:40px}
           </style><div class="outer"><div class="inner"></div></div>"#;
    let mut tiled_renderer = Renderer::new();
    let mut tiled_doc = tiled_renderer.load_html(html, 50.0);
    let mut pm = Pixmap::new(50, 50).unwrap();
    tiled_renderer.render(&mut tiled_doc, &mut pm, 1.0);
    let mut direct_renderer = Renderer::new();
    direct_renderer.use_tiles = false;
    let mut direct_doc = direct_renderer.load_html(html, 50.0);
    let mut direct = Pixmap::new(50, 50).unwrap();
    direct_renderer.render(&mut direct_doc, &mut direct, 1.0);
    for (path, image) in [("tiled", &pm), ("direct", &direct)] {
        let (r, g, b, _) = pixel(image, 20, 20);
        assert!(
            r > 245 && (175..=205).contains(&g) && (175..=205).contains(&b),
            "{path} nested 50% groups should paint red at 25% over white, got {r},{g},{b}"
        );
    }
}

// ── Absolute all-auto insets inside flex container: positioned inside container ──

/// Regression: position:absolute children with all insets auto inside a flex container
/// were placed at document origin (0,0) instead of following the static position.
/// After the fix they should stay inside their containing flex box.
#[test]
fn layout_abs_all_auto_in_flex_inside_container() {
    use super::harness::find_box;
    let doc = super::harness::parse_and_layout(
        r#"
        <style>
        * { margin: 0; padding: 0; box-sizing: border-box; }
        body { padding-top: 80px; }
        .wrap { position: relative; display: flex;
                align-items: center; justify-content: center;
                width: 100px; height: 100px; }
        .ring { position: absolute; width: 60px; height: 60px; }
        </style>
        <div class="wrap"><div class="ring"></div></div>
    "#,
        300.0,
    );
    let wrap = find_box(&doc.root, &|b| {
        b.attributes
            .get("class")
            .map(|c| c == "wrap")
            .unwrap_or(false)
    })
    .expect("wrap not found");
    let ring = find_box(&doc.root, &|b| {
        b.attributes
            .get("class")
            .map(|c| c == "ring")
            .unwrap_or(false)
    })
    .expect("ring not found");
    // ring must be inside wrap (not at document origin ~0,0)
    assert!(
        ring.layout.border_rect.y >= wrap.layout.border_rect.y - 1.0,
        "ring y ({}) should be >= wrap y ({}) — ring should not be at document origin",
        ring.layout.border_rect.y,
        wrap.layout.border_rect.y
    );
    assert!(
        ring.layout.border_rect.x >= wrap.layout.border_rect.x - 1.0,
        "ring x ({}) should be >= wrap x ({})",
        ring.layout.border_rect.x,
        wrap.layout.border_rect.x
    );
}

/// Absolute child with all-auto insets inside a centered flex container should
/// be centered (follow the static position from justify-content/align-items).
#[test]
fn layout_abs_all_auto_in_flex_centered() {
    use super::harness::find_box;
    let doc = super::harness::parse_and_layout(
        r#"
        <style>
        * { margin: 0; padding: 0; box-sizing: border-box; }
        .wrap { position: relative; display: flex;
                align-items: center; justify-content: center;
                width: 200px; height: 200px; }
        .child { position: absolute; width: 40px; height: 40px; }
        </style>
        <div class="wrap"><div class="child"></div></div>
    "#,
        300.0,
    );
    let child = find_box(&doc.root, &|b| {
        b.attributes
            .get("class")
            .map(|c| c == "child")
            .unwrap_or(false)
    })
    .expect("child not found");
    // Container 200x200 at origin, child 40x40 → centered at (80, 80)
    assert!(
        (child.layout.border_rect.x - 80.0).abs() < 2.0,
        "abs child x should be ~80 (centered), got {}",
        child.layout.border_rect.x
    );
    assert!(
        (child.layout.border_rect.y - 80.0).abs() < 2.0,
        "abs child y should be ~80 (centered), got {}",
        child.layout.border_rect.y
    );
}

#[test]
fn absolute_static_position_uses_inline_flow_x_when_horizontal_insets_auto() {
    use super::harness::find_box;

    let doc = parse_and_layout(
        r#"
        <style>
        * { margin: 0; padding: 0; box-sizing: border-box; }
        body { font: 16px/20px monospace; }
        .wrap { position: relative; width: 300px; height: 80px; }
        .abs { position: absolute; width: 20px; height: 20px; }
        </style>
        <div class="wrap"><span id="lead">abcd</span><span class="abs"></span></div>
    "#,
        320.0,
    );
    let lead = find_box(&doc.root, &|b| {
        b.attributes.get("id").is_some_and(|id| id == "lead")
    })
    .expect("lead not found");
    let abs = find_box(&doc.root, &|b| {
        b.attributes
            .get("class")
            .is_some_and(|class| class == "abs")
    })
    .expect("abs not found");

    let expected_x = lead.layout.margin_rect.x + lead.layout.margin_rect.w;
    assert!(
        (abs.layout.border_rect.x - expected_x).abs() < 2.0,
        "absolute all-auto x should follow its inline static position: got {}, expected {}",
        abs.layout.border_rect.x,
        expected_x
    );
}

#[test]
fn absolute_all_auto_fallback_uses_rtl_containing_block_end() {
    use super::harness::find_box;

    let doc = parse_and_layout(
        r#"
        <style>
        * { margin: 0; padding: 0; box-sizing: border-box; }
        .wrap { position: relative; direction: rtl; width: 240px; height: 120px; }
        .abs { position: absolute; bottom: 0; width: 48px; height: 48px; }
        </style>
        <div class="wrap"><div class="abs"></div></div>
    "#,
        320.0,
    );
    let abs = find_box(&doc.root, &|b| {
        b.attributes
            .get("class")
            .is_some_and(|class| class == "abs")
    })
    .expect("abs not found");

    assert!(
        (abs.layout.border_rect.x - 192.0).abs() < 1.0,
        "absolute all-auto fallback in RTL should use the containing block end, got {}",
        abs.layout.border_rect.x
    );
}

#[test]
fn absolute_over_constrained_horizontal_insets_follow_direction() {
    use super::harness::find_box;

    let doc = parse_and_layout(
        r#"
        <style>
        * { margin: 0; padding: 0; box-sizing: border-box; }
        .wrap { position: relative; width: 200px; height: 60px; }
        .box { position: absolute; left: 20px; right: 30px; width: 40px; height: 20px; }
        #rtl { direction: rtl; }
        </style>
        <div id="ltr" class="wrap"><div id="a" class="box"></div></div>
        <div id="rtl" class="wrap"><div id="b" class="box"></div></div>
    "#,
        260.0,
    );
    let a = find_box(&doc.root, &|b| {
        b.attributes.get("id").is_some_and(|id| id == "a")
    })
    .expect("ltr abs not found");
    let b = find_box(&doc.root, &|b| {
        b.attributes.get("id").is_some_and(|id| id == "b")
    })
    .expect("rtl abs not found");

    assert!(
        (a.layout.border_rect.x - 20.0).abs() < 1.0,
        "LTR over-constrained abs should honor left, got {}",
        a.layout.border_rect.x
    );
    assert!(
        (b.layout.border_rect.x - 130.0).abs() < 1.0,
        "RTL over-constrained abs should honor right, got {}",
        b.layout.border_rect.x
    );
}

// ── Border-radius per-side arc: top-only border on a circle ──────────────────

/// Regression: spinner (.spinner { border-radius:50%; border-top:3px solid purple; })
/// rendered a visible border only in the screen-space top half (via clip mask),
/// not as a proper arc path. After the fix, arc paths are used so rotation works.
/// This test verifies the arc shape: border pixels should appear at the TOP of
/// the circle and NOT at the BOTTOM center.
#[test]
fn render_border_radius_top_only_renders_top_arc() {
    let pm = render_html(
        r#"
        <style>
        * { margin: 0; padding: 0; box-sizing: border-box; }
        body { background: #000; }
        .spinner {
          width: 80px; height: 80px; border-radius: 50%;
          border-top:    4px solid #fff;
          border-right:  4px solid transparent;
          border-bottom: 4px solid transparent;
          border-left:   4px solid transparent;
        }
        </style>
        <div class="spinner"></div>
    "#,
        200,
        200,
    );

    // Top center of the spinner (x=40, y≈2) should have a white arc pixel
    let top_has_border = (2u32..10).any(|y| {
        let (r, g, b, a) = pixel(&pm, 40, y);
        a > 30 && r > 100 && g > 100 && b > 100
    });
    assert!(
        top_has_border,
        "top center of spinner should have a white border arc pixel"
    );
    let upper_left_arc = (10u32..20).any(|y| {
        let (r, g, b, a) = pixel(&pm, 14, y);
        a > 30 && r > 100 && g > 100 && b > 100
    });
    let upper_right_arc = (10u32..20).any(|y| {
        let (r, g, b, a) = pixel(&pm, 66, y);
        a > 30 && r > 100 && g > 100 && b > 100
    });
    assert!(
        upper_left_arc && upper_right_arc,
        "spinner border-top should paint a circular arc, not just a straight top line"
    );

    // Bottom center (x=40, y≈76) should have NO border (transparent → black background)
    let bottom_has_border = (70u32..80).any(|y| {
        let (r, g, b, a) = pixel(&pm, 40, y);
        a > 30 && r > 100 && g > 100 && b > 100
    });
    assert!(
        !bottom_has_border,
        "bottom center of spinner should be black (no border-bottom), but found border pixels"
    );
}

#[test]
fn render_border_opacity_applies_to_rounded_rings() {
    let pm = render_html(
        r#"
        <style>
        * { margin: 0; padding: 0; box-sizing: border-box; }
        body { background: #000; }
        .ring {
          width: 48px; height: 48px; border-radius: 50%;
          border: 4px solid rgb(0, 255, 0);
          opacity: 0.25;
        }
        </style>
        <div class="ring"></div>
    "#,
        80,
        80,
    );

    let (_r, g, _b, _a) = pixel(&pm, 24, 2);
    assert!(
        (30..=120).contains(&g),
        "rounded border should include element opacity; got green={g}"
    );
}

// ── CSS scale() transform applies to text (heartbeat fix) ────────────────────

/// Regression: CSS `transform: scale()` was applied to backgrounds/borders but
/// NOT to text content — draw_inline_content bypassed elem_ts entirely.
/// After the fix, text is rendered to a temp pixmap and composited with the
/// CSS transform, so a scale(2) element has text that spans twice as many pixels.
#[test]
fn render_css_scale_transform_affects_text() {
    // Red text "I" at scale(1) — measure its pixel width.
    let pm_normal = render_html(
        r#"
        <style>
        * { margin: 0; padding: 0; }
        body { background: white; }
        .t { font-size: 20px; color: red; display: inline-block; }
        </style>
        <div class="t">I</div>
    "#,
        200,
        60,
    );

    // Same text at scale(2) — should span approximately twice as many red pixels.
    let pm_scaled = render_html(
        r#"
        <style>
        * { margin: 0; padding: 0; }
        body { background: white; }
        .t { font-size: 20px; color: red; display: inline-block;
             transform: scale(2); transform-origin: 0 0; }
        </style>
        <div class="t">I</div>
    "#,
        200,
        60,
    );

    // Count non-white pixels in top row band (y=5..30) for both renders.
    fn count_red_pixels(pm: &tiny_skia::Pixmap, y_range: std::ops::Range<u32>) -> u32 {
        let mut n = 0u32;
        for y in y_range {
            for x in 0..pm.width() {
                let (r, g, b, a) = {
                    let idx = (y * pm.width() + x) as usize * 4;
                    let d = pm.data();
                    let a = d[idx + 3];
                    if a == 0 {
                        (0u8, 0u8, 0u8, 0u8)
                    } else {
                        let r = ((d[idx] as u32 * 255) / a as u32) as u8;
                        let g = ((d[idx + 1] as u32 * 255) / a as u32) as u8;
                        let b = ((d[idx + 2] as u32 * 255) / a as u32) as u8;
                        (r, g, b, a)
                    }
                };
                if a > 10 && r > 150 && g < 100 && b < 100 {
                    n += 1;
                }
            }
        }
        n
    }

    let normal_red = count_red_pixels(&pm_normal, 5..30);
    let scaled_red = count_red_pixels(&pm_scaled, 5..55);

    assert!(
        normal_red > 0,
        "baseline render should have some red text pixels"
    );
    assert!(
        scaled_red > normal_red,
        "scale(2) text should cover more pixels than scale(1); normal={normal_red} scaled={scaled_red}"
    );
}

#[test]
fn individual_math_transforms_paint_without_transform_property() {
    let pm = render_html(
        r#"<style>
        * { margin:0; padding:0; }
        body { background:white; }
        div { width:40px; height:20px; background:red; transform-origin:0 0;
              translate:calc(50% + 10px) 20px; scale:sqrt(4) calc(50%);
              rotate:calc(.25turn - 90deg); }
        </style><div></div>"#,
        160,
        80,
    );
    assert_eq!(pixel(&pm, 35, 25), (255, 0, 0, 255));
    assert_eq!(pixel(&pm, 105, 25), (255, 0, 0, 255));
    assert_eq!(pixel(&pm, 10, 5), (255, 255, 255, 255));
    assert_eq!(pixel(&pm, 35, 35), (255, 255, 255, 255));
}

#[test]
fn uniformly_scaled_text_rasterizes_at_device_font_size() {
    let scaled = render_html(
        r#"<style>
        * { margin:0; padding:0; }
        body { background:white; }
        div { position:absolute; left:0; top:0; font:20px/24px sans-serif;
              color:black; transform-origin:0 0; transform:scale(2); }
        </style><div>Scale</div>"#,
        240,
        100,
    );
    let native = render_html(
        r#"<style>
        * { margin:0; padding:0; }
        body { background:white; }
        div { position:absolute; left:0; top:0; font:40px/48px sans-serif; color:black; }
        </style><div>Scale</div>"#,
        240,
        100,
    );
    // Whole-pixel font metrics do not scale linearly (20px/24px puts the
    // baseline at 18, ×2 = 36; 40px/48px at 38), so compare the glyph ink
    // itself: the same raster, just offset, when glyphs are drawn at 40px.
    let ink = |pixmap: &tiny_skia::Pixmap| {
        // Text columns only: the transformed box's overflow may add a scrollbar.
        let rows: Vec<Vec<u8>> = (0..pixmap.height()).map(|y| (0..200)
            .map(|x| pixmap.pixel(x, y).unwrap().red()).collect()).collect();
        let first = rows.iter().position(|row| row.iter().any(|&red| red < 250)).unwrap();
        let last = rows.iter().rposition(|row| row.iter().any(|&red| red < 250)).unwrap();
        rows[first..=last].to_vec()
    };
    assert_eq!(ink(&scaled), ink(&native), "scale(2) must rasterize glyphs at 40px, not stretch 20px pixels");
}

#[test]
fn debug_sidebar_box_sizing() {
    use super::harness::{find_box, parse_and_layout};
    use crate::types::BoxSizing;
    let doc = parse_and_layout(
        r#"
        <style>
        * { box-sizing: border-box; }
        .sidebar { padding: 14px; width: 170px; border-right: 1px solid red; }
        </style>
        <div style="display:flex;">
          <div class="sidebar">Sidebar</div>
          <div>Content</div>
        </div>
    "#,
        800.0,
    );
    let sidebar = find_box(&doc.root, &|b| {
        b.attributes
            .get("class")
            .map(|c| c == "sidebar")
            .unwrap_or(false)
    })
    .unwrap();
    eprintln!(
        "sidebar box_sizing={:?} border_rect.w={} content_rect.w={}",
        sidebar.style.box_.box_sizing, sidebar.layout.border_rect.w, sidebar.layout.content_rect.w
    );
    assert!(
        matches!(sidebar.style.box_.box_sizing, BoxSizing::BorderBox),
        "sidebar should have box-sizing:border-box from * rule"
    );
    assert!(
        (sidebar.layout.border_rect.w - 170.0).abs() < 1.0,
        "sidebar border_rect.w should be 170 (border-box), got {}",
        sidebar.layout.border_rect.w
    );
}

/// Flex-column with align-items:center must shrink auto-width children to their
/// intrinsic width. If the h2 fills the full container it will be left-aligned;
/// if it shrinks to text width it will be centered (non-zero cross_pos offset).
#[test]
fn layout_flex_column_center_shrinks_child_to_intrinsic_width() {
    use super::harness::{find_box, parse_and_layout};
    // 400px-wide column, centered. The h2 text "Hi" is much narrower than 400px.
    let doc = parse_and_layout(
        r#"
        <style>
        * { margin: 0; padding: 0; }
        .col { display: flex; flex-direction: column; align-items: center; width: 400px; }
        h2 { font-size: 16px; }
        </style>
        <div class="col"><h2>Hi</h2></div>
    "#,
        800.0,
    );
    let col = find_box(&doc.root, &|b| {
        b.attributes
            .get("class")
            .map(|c| c == "col")
            .unwrap_or(false)
    })
    .unwrap();
    let h2 = find_box(col, &|b| b.tag == "h2").unwrap();
    // With centering, h2 must be narrower than the 400px container and have
    // a non-zero left offset (margin_rect.x > col.layout.content_rect.x).
    assert!(
        h2.layout.margin_rect.w < 380.0,
        "h2 should shrink to text width, not fill 400px; got w={}",
        h2.layout.margin_rect.w
    );
    assert!(
        h2.layout.margin_rect.x > col.layout.content_rect.x + 1.0,
        "h2 should be shifted right (centered); x={} col.layout.content_rect.x={}",
        h2.layout.margin_rect.x,
        col.layout.content_rect.x
    );
}

// ── linear-gradient geometry (css-images-3 §3.4.1) ───────────────────────────

/// **The gradient line runs corner to corner, through the centre of the box.**
/// Its length is `|W·sin A| + |H·cos A|` and its midpoint is the box centre, so
/// a hard 50% stop paints as the line through the centre perpendicular to the
/// gradient direction. For `45deg` — up and to the right — that boundary has
/// slope +1 in screen coordinates, with the first colour below-left of it.
#[test]
fn render_linear_gradient_45deg_line_crosses_the_centre() {
    let pm = render_html(
        r#"
        <style>* { margin:0; padding:0 }
        body { background: white }
        .bar { width: 200px; height: 40px;
               background: linear-gradient(45deg, #ff0000 0%, #ff0000 50%,
                                                  #0000ff 50%, #0000ff 100%); }
        </style><div class="bar"></div>
    "#,
        200,
        40,
    );
    let is_red = |x, y| {
        let (r, g, b, _) = pixel(&pm, x, y);
        r > 200 && g < 60 && b < 60
    };
    let is_blue = |x, y| {
        let (r, g, b, _) = pixel(&pm, x, y);
        b > 200 && r < 60 && g < 60
    };
    // Centre (100, 20); boundary points (75,-5)…(135,55). Sampled well clear of it.
    assert!(is_red(75, 10), "(75,10) is below-left of the boundary");
    assert!(is_blue(115, 10), "(115,10) is above-right of the boundary");
    assert!(is_red(105, 30), "(105,30) is below-left of the boundary");
    assert!(is_blue(135, 30), "(135,30) is above-right of the boundary");
}

/// The same box at 135deg — down and to the right — mirrors it.
#[test]
fn render_linear_gradient_135deg_line_crosses_the_centre() {
    let pm = render_html(
        r#"
        <style>* { margin:0; padding:0 }
        body { background: white }
        .bar { width: 200px; height: 40px;
               background: linear-gradient(135deg, #ff0000 0%, #ff0000 50%,
                                                   #0000ff 50%, #0000ff 100%); }
        </style><div class="bar"></div>
    "#,
        200,
        40,
    );
    let is_red = |x, y| {
        let (r, g, b, _) = pixel(&pm, x, y);
        r > 200 && g < 60 && b < 60
    };
    let is_blue = |x, y| {
        let (r, g, b, _) = pixel(&pm, x, y);
        b > 200 && r < 60 && g < 60
    };
    assert!(is_red(75, 30), "(75,30) is above-left of the boundary");
    assert!(is_blue(115, 30), "(115,30) is below-right of the boundary");
    assert!(is_red(105, 10), "(105,10) is above-left of the boundary");
    assert!(is_blue(135, 10), "(135,10) is below-right of the boundary");
}

#[test]
fn render_linear_gradient_corner_keyword_uses_box_aspect_ratio() {
    let pm = render_html(
        r#"
        <style>* { margin:0; padding:0 }
        body { background: white }
        .bar { width: 200px; height: 40px;
               background: linear-gradient(to top right, #ff0000 0%, #ff0000 50%,
                                                          #0000ff 50%, #0000ff 100%); }
        </style><div class="bar"></div>
    "#,
        200,
        40,
    );
    let is_red = |x, y| {
        let (r, g, b, _) = pixel(&pm, x, y);
        r > 200 && g < 60 && b < 60
    };
    let is_blue = |x, y| {
        let (r, g, b, _) = pixel(&pm, x, y);
        b > 200 && r < 60 && g < 60
    };
    assert!(
        is_red(90, 30),
        "wide-box corner gradient keeps lower-left red"
    );
    assert!(
        is_blue(110, 10),
        "wide-box corner gradient keeps upper-right blue"
    );
}

/// Axis-aligned gradients, which already worked, must keep working.
#[test]
fn render_linear_gradient_axis_aligned_still_spans_the_box() {
    let pm = render_html(
        r#"
        <style>* { margin:0; padding:0 }
        body { background: white }
        .bar { width: 200px; height: 40px;
               background: linear-gradient(90deg, #ff0000 0%, #ff0000 50%,
                                                  #0000ff 50%, #0000ff 100%); }
        </style><div class="bar"></div>
    "#,
        200,
        40,
    );
    let (r, _, b, _) = pixel(&pm, 20, 20);
    assert!(r > 200 && b < 60, "left half is the first colour");
    let (r2, _, b2, _) = pixel(&pm, 180, 20);
    assert!(b2 > 200 && r2 < 60, "right half is the last colour");
}

/// **With no direction the gradient goes to the bottom and keeps every stop.**
/// The first component was read as a direction unconditionally, so
/// `linear-gradient(red, blue)` lost `red` and painted a flat blue.
#[test]
fn render_linear_gradient_without_a_direction_keeps_the_first_stop() {
    let pm = render_html(
        r#"
        <style>* { margin:0; padding:0 }
        body { background: white }
        .bar { width: 200px; height: 40px; background: linear-gradient(#ff0000, #0000ff); }
        </style><div class="bar"></div>
    "#,
        200,
        40,
    );
    let (r, _, b, _) = pixel(&pm, 100, 2);
    assert!(r > 180 && b < 80, "top is red, got #{r:02x}..{b:02x}");
    let (r2, _, b2, _) = pixel(&pm, 100, 37);
    assert!(
        b2 > 180 && r2 < 80,
        "bottom is blue, got #{r2:02x}..{b2:02x}"
    );
}

/// A stop written as `rgb(…)` carries commas of its own; splitting the stop list
/// on every comma tore it into fragments that parsed as nothing.
#[test]
fn render_linear_gradient_accepts_functional_colour_stops() {
    let pm = render_html(
        r#"
        <style>* { margin:0; padding:0 }
        body { background: white }
        .bar { width: 200px; height: 40px;
               background: linear-gradient(90deg, rgb(255, 0, 0) 0%, rgb(255, 0, 0) 50%,
                                                  rgb(0, 0, 255) 50%, rgb(0, 0, 255) 100%); }
        </style><div class="bar"></div>
    "#,
        200,
        40,
    );
    let (r, _, b, _) = pixel(&pm, 20, 20);
    assert!(r > 200 && b < 60, "left half is red");
    let (r2, _, b2, _) = pixel(&pm, 180, 20);
    assert!(b2 > 200 && r2 < 60, "right half is blue");
}

// ── Intrinsic text width must agree with line breaking ───────────────────────

/// **A box sized to its own max-content must not wrap.** The two measurements
/// have to be the same number: `max_content_width` measures the text, and the
/// line breaker then decides where it fits. On fr.wikipedia the header links
/// came out ~8px narrower than the line they had to hold, so every one of them
/// broke onto a second line and pushed the page down.
#[test]
fn a_flex_item_sized_to_max_content_does_not_wrap_its_text() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(
        r#"
        <style>* { margin: 0; padding: 0 }
        .row { display: flex; width: 600px }
        #b { white-space: nowrap }
        </style>
        <div class="row"><div id="a">Faire un don</div></div>
        <div class="row"><div id="b">Faire un don</div></div>
    "#,
        800.0,
    );
    let mut pm = tiny_skia::Pixmap::new(800, 200).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let find = |id: &str| {
        fn walk<'a>(n: &'a crate::types::WebCore, id: &str) -> Option<&'a crate::types::WebCore> {
            if n.attributes.get("id").map(String::as_str) == Some(id) {
                return Some(n);
            }
            for c in &n.children {
                if let Some(f) = walk(c, id) {
                    return Some(f);
                }
            }
            None
        }
        walk(&doc.root, id).unwrap().layout.margin_rect
    };
    let (a, b) = (find("a"), find("b"));
    assert_eq!(
        a.h, b.h,
        "the auto-width item wrapped: {}x{} vs nowrap {}x{}",
        a.w, a.h, b.w, b.h
    );
    assert!(
        (a.w - b.w).abs() < 0.5,
        "max-content width {} != single-line width {}",
        a.w,
        b.w
    );
}

/// **Collapsible white space at the end of a block generates no line box.**
/// CSS Text 3 §4.1.3 removes a collapsible space that ends a line, and CSS 2.1
/// §9.4.2 treats a line box holding nothing else as not existing. The markup
/// `<li><a>…</a>\n</li>` is everywhere — fr.wikipedia's header links are
/// exactly that — and the stray newline gave every one of them a second, empty
/// line, doubling its height and pushing the page down.
#[test]
fn trailing_collapsible_whitespace_adds_no_line_box() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(
        "<style>* { margin: 0; padding: 0 } ul { list-style: none }</style>\
         <ul><li id=\"li_ws\"><a><span>Faire un don</span></a>\n</li>\
             <li id=\"li_no\"><a><span>Faire un don</span></a></li></ul>\
         <div id=\"div_ws\"><a><span>Faire un don</span></a>\n</div>\
         <div id=\"div_no\"><a><span>Faire un don</span></a></div>",
        800.0,
    );
    let mut pm = tiny_skia::Pixmap::new(800, 300).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    fn walk<'a>(n: &'a crate::types::WebCore, id: &str) -> Option<&'a crate::types::WebCore> {
        if n.attributes.get("id").map(String::as_str) == Some(id) {
            return Some(n);
        }
        for c in &n.children {
            if let Some(f) = walk(c, id) {
                return Some(f);
            }
        }
        None
    }
    let h = |id: &str| walk(&doc.root, id).unwrap().layout.margin_rect.h;
    assert_eq!(
        h("li_ws"),
        h("li_no"),
        "the newline gave the list item a second line: {} vs {}",
        h("li_ws"),
        h("li_no")
    );
    assert_eq!(
        h("div_ws"),
        h("div_no"),
        "the newline gave the block a second line: {} vs {}",
        h("div_ws"),
        h("div_no")
    );
}

/// **A border with no style occupies no space** (CSS Backgrounds §4.3: a
/// `border-style: none` border has a used width of 0). `border-width` computes
/// to `medium` — 3px — by default, and the inline-box decoration read that
/// width without consulting the style, so every nested inline box added 3px to
/// its first line and 3px to its last. fr.wikipedia's header links
/// ("Faire un don", "Créer un compte") were pushed past their own flex base
/// and broke onto a second line.
#[test]
fn a_nested_inline_box_adds_no_phantom_border_to_its_line() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(
        "<style>* { margin: 0; padding: 0 } \
         .list { display: flex; list-style: none; font-size: 14px; font-family: sans-serif } \
         .list li { display: list-item }</style>\
         <ul class=\"list\">\
           <li id=\"nested\"><a><span>Faire un don</span></a></li>\
           <li id=\"bare\">Faire un don</li>\
         </ul>",
        1280.0,
    );
    let mut pm = tiny_skia::Pixmap::new(1280, 200).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    fn walk<'a>(n: &'a crate::types::WebCore, id: &str) -> Option<&'a crate::types::WebCore> {
        if n.attributes.get("id").map(String::as_str) == Some(id) {
            return Some(n);
        }
        for c in &n.children {
            if let Some(f) = walk(c, id) {
                return Some(f);
            }
        }
        None
    }
    let line_w = |id: &str| {
        walk(&doc.root, id)
            .unwrap()
            .layout
            .line_cache
            .iter()
            .map(|l| l.width)
            .fold(0.0f32, f32::max)
    };
    let boxes = |id: &str| walk(&doc.root, id).unwrap().layout.line_cache.len();
    let (nested, bare) = (
        walk(&doc.root, "nested").unwrap(),
        walk(&doc.root, "bare").unwrap(),
    );

    assert_eq!(boxes("bare"), 1, "the bare text fits on one line");
    assert_eq!(
        boxes("nested"),
        1,
        "wrapping the same text in <a><span> broke it onto {} lines (widths {:?}, box {})",
        boxes("nested"),
        nested
            .layout
            .line_cache
            .iter()
            .map(|l| l.width)
            .collect::<Vec<_>>(),
        nested.layout.content_rect.w
    );
    assert!(
        (line_w("nested") - line_w("bare")).abs() < 0.5,
        "the nested line is {} wide, the bare one {}",
        line_w("nested"),
        line_w("bare")
    );
    assert!(
        (nested.layout.margin_rect.w - bare.layout.margin_rect.w).abs() < 0.5,
        "flex bases differ: nested {} vs bare {}",
        nested.layout.margin_rect.w,
        bare.layout.margin_rect.w
    );
}

/// **Measuring a string whole must agree with measuring its words and the
/// spaces between them.** The line breaker sums per-word advances plus a
/// measured `" "`, while `max_content_width` shapes the collapsed string in one
/// call. When the two disagree, a box built from one is the wrong size for the
/// line built by the other.
#[test]
fn whole_string_and_word_by_word_measurement_agree() {
    let mut renderer = Renderer::new();
    let _doc = renderer.load_html("<div>x</div>", 800.0);
    let engine = renderer.layout_engine();
    let w = |t: &str| {
        engine.measure_text_cached(
            t,
            14.0,
            crate::types::FontWeight::Normal,
            crate::types::FontStyle::Normal,
            "sans-serif",
        )
    };
    let space = w(" ");
    let parts = w("Faire") + space + w("un") + space + w("don");
    let whole = w("Faire un don");
    assert!(space > 0.5, "a space has a width: {space}");
    assert!(
        (parts - whole).abs() < 0.5,
        "word-by-word {parts} != whole-string {whole} (space={space}, \
         Faire={}, un={}, don={})",
        w("Faire"),
        w("un"),
        w("don")
    );
}

#[test]
fn padded_story_title_wraps_before_reserved_right_controls() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(
        r#"
        <style>
        * { margin: 0; padding: 0; box-sizing: border-box; }
        body { width: 1200px; }
        h2 {
          width: 978px;
          font: bold 16px/24px arial, serif;
          padding: 4px 155px 4px 10px;
        }
        .story-title { position: relative; left: 15px; }
        </style>
        <h2 id="story">
          <span class="story-title">Anthropic Commits to Independent AI Evaluators, Wants Slower Development. Nvidia's CEO Wants It 'As Fast as You Can'</span>
        </h2>
    "#,
        1200.0,
    );
    let mut pm = tiny_skia::Pixmap::new(1200, 120).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    fn find<'a>(node: &'a crate::types::WebCore, id: &str) -> Option<&'a crate::types::WebCore> {
        if node.attributes.get("id").map(String::as_str) == Some(id) {
            return Some(node);
        }
        node.children.iter().find_map(|child| find(child, id))
    }
    let story = find(&doc.root, "story").expect("story h2");
    assert!(
        story.layout.line_cache.len() >= 2,
        "reserved controls should force at least two title lines, got {:?}",
        story.layout.line_cache
    );
    let first = &story.layout.line_cache[0];
    assert!(
        first.width <= story.layout.content_rect.w + 0.5,
        "first line width {} must fit content width {}",
        first.width,
        story.layout.content_rect.w
    );
    let flat_text = crate::layout::inline_layout::collect_flat_text(story);
    let first_text = flat_text
        .get(first.text_start..first.text_start + first.text_length)
        .unwrap_or("");
    assert!(
        !first_text.contains("As Fast as"),
        "first line wrapped too late into reserved controls: {first_text:?}"
    );
}

#[test]
fn inline_run_boundaries_preserve_collapsed_spaces() {
    use crate::renderer::display_list::PaintCmd;
    use crate::renderer::display_list_builder::build_display_list_full_with_font_system;

    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(
        r##"
        <style>
        * { margin: 0; padding: 0; }
        body { font: 16px/24px Arial, sans-serif; }
        p { width: 800px; }
        </style>
        <p id="story">Nvidia argued <em>against</em> slowing development. Musk <a href="#">posted</a> on X and published a <a href="#">37-page training manual</a> "for deployment."</p>
    "##,
        900.0,
    );
    let mut pm = tiny_skia::Pixmap::new(900, 120).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let list = build_display_list_full_with_font_system(
        &doc.root,
        900.0,
        120.0,
        0.0,
        0.0,
        0,
        0,
        &std::collections::HashSet::new(),
        "",
        Some(&mut renderer.font_system),
    );
    let painted = list
        .commands
        .iter()
        .filter_map(|cmd| match cmd {
            PaintCmd::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("");

    for (left, right) in [
        ("against", "slowing"),
        ("posted", "on X"),
        ("37-page training manual", "\"for"),
    ] {
        let measure =
            |text: &str, size, weight, style, family: &str, fonts: &mut cosmic_text::FontSystem| {
                crate::layout::inline_layout::measure_text_width_weighted(
                    text,
                    size,
                    Some(fonts),
                    crate::types::FontWeight::Value(weight),
                    match style {
                        1 => crate::types::FontStyle::Italic,
                        2 => crate::types::FontStyle::Oblique,
                        _ => crate::types::FontStyle::Normal,
                    },
                    1.0,
                    family,
                    100.0,
                )
            };
        let mut left_edge = None;
        let mut right_edge = None;
        for command in &list.commands {
            if let PaintCmd::Text {
                x,
                text,
                font_size,
                font_weight,
                font_style,
                font_family,
                ..
            } = command
            {
                if text.trim_end().ends_with(left) {
                    left_edge = Some(
                        *x + measure(
                            text.trim_end(),
                            *font_size,
                            *font_weight,
                            *font_style,
                            font_family,
                            &mut renderer.font_system,
                        ),
                    );
                }
                if let Some(index) = text.find(right) {
                    right_edge = Some(
                        *x + measure(
                            &text[..index],
                            *font_size,
                            *font_weight,
                            *font_style,
                            font_family,
                            &mut renderer.font_system,
                        ),
                    );
                }
            }
        }
        assert!(
            right_edge.unwrap() > left_edge.unwrap(),
            "missing visible gap between {left:?} and {right:?}: {painted:?}"
        );
    }

    let mut against = None;
    let mut slowing = None;
    for cmd in &list.commands {
        if let PaintCmd::Text {
            x,
            text,
            font_size,
            font_weight,
            font_style,
            font_family,
            ..
        } = cmd
        {
            if text == "against" {
                against = Some((
                    *x,
                    text.clone(),
                    *font_size,
                    *font_weight,
                    *font_style,
                    font_family.clone(),
                ));
            } else if let Some(idx) = text.find("slowing") {
                slowing = Some((
                    *x,
                    text[..idx].to_string(),
                    *font_size,
                    *font_weight,
                    *font_style,
                    font_family.clone(),
                ));
            }
        }
    }
    let (against_x, against_text, against_size, against_weight, against_style, against_family) =
        against.expect("against command");
    let (slowing_x, slowing_prefix, slowing_size, slowing_weight, slowing_style, slowing_family) =
        slowing.expect("slowing command");
    let weight = crate::types::FontWeight::Value(against_weight as u16);
    let style = match against_style {
        1 => crate::types::FontStyle::Italic,
        2 => crate::types::FontStyle::Oblique,
        _ => crate::types::FontStyle::Normal,
    };
    let against_w = crate::layout::inline_layout::measure_text_width_weighted(
        &against_text,
        against_size,
        Some(&mut renderer.font_system),
        weight,
        style,
        1.0,
        &against_family,
        100.0,
    );
    let slowing_prefix_weight = crate::types::FontWeight::Value(slowing_weight as u16);
    let slowing_prefix_style = match slowing_style {
        1 => crate::types::FontStyle::Italic,
        2 => crate::types::FontStyle::Oblique,
        _ => crate::types::FontStyle::Normal,
    };
    let slowing_visible_x = slowing_x
        + crate::layout::inline_layout::measure_text_width_weighted(
            &slowing_prefix,
            slowing_size,
            Some(&mut renderer.font_system),
            slowing_prefix_weight,
            slowing_prefix_style,
            1.0,
            &slowing_family,
            100.0,
        );
    assert!(
        slowing_visible_x > against_x + against_w + 2.0,
        "space after inline em did not advance geometry: against right={} slowing_x={} text={painted:?}",
        against_x + against_w,
        slowing_visible_x
    );
}

#[test]
fn indented_inline_links_paint_at_collapsed_layout_positions() {
    use crate::renderer::display_list::PaintCmd;
    use crate::renderer::display_list_builder::build_display_list_full;

    let mut renderer = Renderer::new();
    let doc = renderer.load_html(
        r#"<style>* { margin: 0; padding: 0; } #row { width: 296px; font: 14px Arial; }</style>
        <div id="row"><a><svg width="16" height="16" viewBox="0 0 16 16"><circle cx="8" cy="8" r="6"/></svg>
          <span>6</span>
          followers
        </a> · <a><span>3</span> following</a></div>"#,
        500.0,
    );
    let list = build_display_list_full(
        &doc.root,
        500.0,
        120.0,
        0.0,
        0.0,
        0,
        0,
        &std::collections::HashSet::new(),
        "",
    );
    let parts = list
        .commands
        .iter()
        .filter_map(|cmd| match cmd {
            PaintCmd::Text { x, text, .. }
                if ["6", "followers", "·", "3", "following"]
                    .iter()
                    .any(|part| text.trim() == *part) =>
            {
                Some((text.trim().to_owned(), *x))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    let positions = ["6", "followers", "·", "3", "following"]
        .map(|part| parts.iter().find(|(text, _)| text == part).unwrap().1);
    assert!(
        positions.windows(2).all(|pair| pair[0] < pair[1]),
        "{positions:?}"
    );
    assert!(positions[4] - positions[0] < 140.0, "{positions:?}");
}

#[test]
fn inline_child_boundary_preserves_following_text_space() {
    use crate::renderer::display_list::PaintCmd;
    use crate::renderer::display_list_builder::build_display_list_full;

    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(
        r##"
        <style>
        * { margin: 0; padding: 0; }
        body { font: 13px/20px Arial, sans-serif; }
        .byline { width: 700px; white-space: nowrap; }
        </style>
        <p class="byline">Posted by Editor <time>on Wednesday September 16, 2026 @01:34PM</time>
             from the <span>rise-of-the-machines</span> dept.</p>
    "##,
        900.0,
    );
    let mut pm = tiny_skia::Pixmap::new(900, 80).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let list = build_display_list_full(
        &doc.root,
        900.0,
        80.0,
        0.0,
        0.0,
        0,
        0,
        &std::collections::HashSet::new(),
        "",
    );

    let mut time = None;
    let mut from = None;
    for cmd in &list.commands {
        if let PaintCmd::Text {
            x,
            text,
            font_size,
            font_weight,
            font_style,
            font_family,
            ..
        } = cmd
        {
            if text.contains("@01:34PM") {
                time = Some((
                    *x,
                    text.clone(),
                    *font_size,
                    *font_weight,
                    *font_style,
                    font_family.clone(),
                ));
            } else if text.contains("from the") {
                from = Some((*x, text.clone()));
            }
        }
    }

    let (time_x, time_text, time_size, time_weight, time_style, time_family) =
        time.expect("time text command");
    let (from_x, from_text) = from.expect("from-the text command");
    let time_weight = crate::types::FontWeight::Value(time_weight as u16);
    let time_style = match time_style {
        1 => crate::types::FontStyle::Italic,
        2 => crate::types::FontStyle::Oblique,
        _ => crate::types::FontStyle::Normal,
    };
    let time_w = crate::layout::inline_layout::measure_text_width_weighted(
        &time_text,
        time_size,
        None,
        time_weight,
        time_style,
        1.0,
        &time_family,
        100.0,
    );

    assert!(
        from_x > time_x + time_w + 2.0,
        "space after inline child did not advance geometry: time right={} from_x={} from={from_text:?}",
        time_x + time_w,
        from_x
    );
}

#[test]
fn mixed_direction_subject_continuation_does_not_overlap_arabic() {
    use crate::renderer::display_list::PaintCmd;
    use crate::renderer::display_list_builder::build_display_list_full;

    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(
        r#"<div style="font:14px Arial; white-space:nowrap">Journees du Patrimoine 2026 / أيام تراث الدار البيضاء 2026 – Confirmation de presence</div>"#,
        1200.0,
    );
    let mut pixmap = tiny_skia::Pixmap::new(1200, 100).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    let list = build_display_list_full(
        &doc.root,
        1200.0,
        100.0,
        0.0,
        0.0,
        0,
        0,
        &std::collections::HashSet::new(),
        "",
    );
    let mut arabic_x = None;
    let mut continuation_x = None;
    for command in &list.commands {
        if let PaintCmd::Text { x, text, .. } = command {
            if text.contains("أيام") {
                arabic_x = Some(*x);
            }
            if text.contains("Confirmation") {
                continuation_x = Some(*x);
            }
        }
    }
    let arabic_x = arabic_x.expect("Arabic subject segment");
    let continuation_x = continuation_x.expect("French continuation");
    assert!(
        continuation_x > arabic_x + 50.0,
        "continuation overlaps Arabic: Arabic={arabic_x}, continuation={continuation_x}"
    );
}

#[test]
fn inline_child_first_word_after_space_can_wrap_ltr_and_rtl() {
    use crate::renderer::display_list::PaintCmd;
    use crate::renderer::display_list_builder::build_display_list_full;

    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(
        r##"
        <style>
        * { margin: 0; padding: 0; }
        body { font: 16px/26px Arial, sans-serif; }
        .news { width: 390px; }
        .rtl { width: 210px; direction: rtl; unicode-bidi: isolate; }
        </style>
        <p class="news">At <a>the Primetime Emmy Awards</a>, <i>Widow's Bay</i> wins <a>Outstanding Drama Series</a>.</p>
        <p class="rtl">فاز <a>النص العربي الطويل جدا</a> اليوم</p>
    "##,
        500.0,
    );
    let mut pixmap = tiny_skia::Pixmap::new(500, 180).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    let list = build_display_list_full(
        &doc.root,
        500.0,
        180.0,
        0.0,
        0.0,
        0,
        0,
        &std::collections::HashSet::new(),
        "",
    );

    let mut wins = None;
    let mut drama = None;
    let mut arabic_lead = None;
    let mut arabic_link = None;
    for command in &list.commands {
        if let PaintCmd::Text { x, y, text, .. } = command {
            if text.contains("wins") {
                wins = Some((*x, *y));
            } else if text.contains("Outstanding Drama Series") {
                drama = Some((*x, *y));
            } else if text.contains("فاز") {
                arabic_lead = Some((*x, *y));
            } else if text.contains("النص العربي الطويل جدا") {
                arabic_link = Some((*x, *y));
            }
        }
    }

    let (wins_x, wins_y) = wins.expect("LTR text before long link");
    let (drama_x, drama_y) = drama.expect("LTR long link");
    assert!(
        drama_y > wins_y + 10.0 || drama_x > wins_x + 30.0,
        "long LTR link after a space must wrap or advance after preceding text: wins=({wins_x},{wins_y}) drama=({drama_x},{drama_y})"
    );

    let (arabic_lead_x, arabic_lead_y) = arabic_lead.expect("RTL text before long link");
    let (arabic_link_x, arabic_link_y) = arabic_link.expect("RTL long link");
    assert!(
        (arabic_link_y - arabic_lead_y).abs() > 10.0
            || (arabic_link_x - arabic_lead_x).abs() > 20.0,
        "long RTL link after a space must not collapse onto preceding text: lead=({arabic_lead_x},{arabic_lead_y}) link=({arabic_link_x},{arabic_link_y})"
    );
}

#[test]
fn rtl_inline_style_runs_keep_visual_order_and_colors() {
    use crate::renderer::display_list::PaintCmd;
    use crate::renderer::display_list_builder::build_display_list_full_with_font_system;
    use crate::types::Color;

    let mut renderer = Renderer::new();
    let doc = renderer.load_html(
        r#"<style>body{margin:0}p{direction:rtl;width:480px;font:16px Arial}span{color:red}a{color:blue}b{color:green}</style><p><span>فاز</span> <a>النص العربي</a> <b>اليوم</b></p>"#,
        500.0,
    );
    let list = build_display_list_full_with_font_system(
        &doc.root,
        500.0,
        100.0,
        0.0,
        0.0,
        0,
        0,
        &Default::default(),
        "",
        Some(&mut renderer.font_system),
    );
    let run = |word: &str| {
        list.commands
            .iter()
            .find_map(|command| match command {
                PaintCmd::Text {
                    x, y, text, color, ..
                } if text.contains(word) => Some((*x, *y, *color)),
                _ => None,
            })
            .expect("styled RTL run must be painted")
    };
    let first = run("فاز");
    let middle = run("النص العربي");
    let last = run("اليوم");
    assert!(last.0 < middle.0 && middle.0 < first.0);
    assert_eq!(first.1, middle.1);
    assert_eq!(middle.1, last.1);
    assert_eq!(first.2, Color::rgb(255, 0, 0));
    assert_eq!(middle.2, Color::rgb(0, 0, 255));
    assert_eq!(last.2, Color::rgb(0, 128, 0));
}

#[test]
fn punctuation_after_inline_link_does_not_get_word_gap() {
    use crate::renderer::display_list::PaintCmd;
    use crate::renderer::display_list_builder::build_display_list_full;

    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(
        r#"
        <style>
        * { margin: 0; padding: 0; }
        body { font: 16px/26px Arial, sans-serif; }
        p { width: 500px; }
        </style>
        <p><a>Arequipa</a>, Peru and <a>plants</a>. Done</p>
    "#,
        600.0,
    );
    let mut pixmap = tiny_skia::Pixmap::new(600, 80).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    let list = build_display_list_full(
        &doc.root,
        600.0,
        80.0,
        0.0,
        0.0,
        0,
        0,
        &std::collections::HashSet::new(),
        "",
    );

    let mut arequipa = None;
    let mut comma = None;
    let mut plants = None;
    let mut period = None;
    for command in &list.commands {
        if let PaintCmd::Text {
            x,
            y,
            text,
            font_size,
            font_weight,
            font_style,
            font_family,
            ..
        } = command
        {
            let entry = (
                *x,
                *y,
                *font_size,
                *font_weight,
                *font_style,
                font_family.clone(),
            );
            if text == "Arequipa" {
                arequipa = Some(entry);
            } else if text.starts_with(',') {
                comma = Some(entry);
            } else if text == "plants" {
                plants = Some(entry);
            } else if text.starts_with('.') {
                period = Some(entry);
            }
        }
    }

    let right_edge = |entry: (f32, f32, f32, u16, u8, String), text: &str| {
        let style = match entry.4 {
            1 => crate::types::FontStyle::Italic,
            2 => crate::types::FontStyle::Oblique,
            _ => crate::types::FontStyle::Normal,
        };
        entry.0
            + crate::layout::inline_layout::measure_text_width_weighted(
                text,
                entry.2,
                None,
                crate::types::FontWeight::Value(entry.3 as u16),
                style,
                1.0,
                &entry.5,
                100.0,
            )
    };

    let arequipa = arequipa.expect("Arequipa command");
    let comma = comma.expect("comma command");
    let plants = plants.expect("plants command");
    let period = period.expect("period command");
    let comma_gap = comma.0 - right_edge(arequipa, "Arequipa");
    let period_gap = period.0 - right_edge(plants, "plants");
    assert!(
        comma_gap < 3.0,
        "comma after inline link got a word-sized gap: {comma_gap}"
    );
    assert!(
        period_gap < 3.0,
        "period after inline link got a word-sized gap: {period_gap}"
    );
}

#[test]
fn punctuation_after_italic_inline_does_not_get_word_gap() {
    use crate::renderer::display_list::PaintCmd;
    use crate::renderer::display_list_builder::build_display_list_full_with_font_system;

    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(
        r#"
        <style>
        * { margin: 0; padding: 0; }
        body { font: 16px/26px Arial, sans-serif; }
        </style>
        <p>The <b><a>tilcayo</a></b> <i>(pictured)</i>, a new species.</p>
    "#,
        600.0,
    );
    let mut pixmap = tiny_skia::Pixmap::new(600, 80).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    let font_system = Some(&mut renderer.font_system as *mut _);
    let list = build_display_list_full_with_font_system(
        &doc.root,
        600.0,
        80.0,
        0.0,
        0.0,
        0,
        0,
        &std::collections::HashSet::new(),
        "",
        font_system,
    );

    let mut tilcayo = None;
    let mut pictured = None;
    let mut comma = None;
    for command in &list.commands {
        if let PaintCmd::Text {
            x,
            text,
            font_size,
            font_weight,
            font_style,
            font_family,
            ..
        } = command
        {
            if text == "tilcayo" {
                tilcayo = Some((
                    *x,
                    text.clone(),
                    *font_size,
                    *font_weight,
                    *font_style,
                    font_family.clone(),
                ));
            } else if text == "(pictured)" {
                pictured = Some((
                    *x,
                    text.clone(),
                    *font_size,
                    *font_weight,
                    *font_style,
                    font_family.clone(),
                ));
            } else if text.starts_with(',') {
                comma = Some((*x, text.clone()));
            }
        }
    }

    let (tilcayo_x, tilcayo_text, tilcayo_size, tilcayo_weight, tilcayo_style, tilcayo_family) =
        tilcayo.expect("tilcayo command");
    let (
        pictured_x,
        pictured_text,
        pictured_size,
        pictured_weight,
        pictured_style,
        pictured_family,
    ) = pictured.expect("pictured command");
    let (comma_x, comma_text) = comma.expect("comma command");
    let tilcayo_style = match tilcayo_style {
        1 => crate::types::FontStyle::Italic,
        2 => crate::types::FontStyle::Oblique,
        _ => crate::types::FontStyle::Normal,
    };
    let pictured_style = match pictured_style {
        1 => crate::types::FontStyle::Italic,
        2 => crate::types::FontStyle::Oblique,
        _ => crate::types::FontStyle::Normal,
    };
    let tilcayo_right = tilcayo_x
        + crate::layout::inline_layout::measure_text_width_weighted(
            &tilcayo_text,
            tilcayo_size,
            Some(&mut renderer.font_system),
            crate::types::FontWeight::Value(tilcayo_weight as u16),
            tilcayo_style,
            1.0,
            &tilcayo_family,
            100.0,
        );
    let space_width = crate::layout::inline_layout::measure_text_width_weighted(
        " ",
        tilcayo_size,
        Some(&mut renderer.font_system),
        crate::types::FontWeight::Value(tilcayo_weight as u16),
        tilcayo_style,
        1.0,
        &tilcayo_family,
        100.0,
    );
    let pictured_right = pictured_x
        + crate::layout::inline_layout::measure_text_width_weighted(
            &pictured_text,
            pictured_size,
            Some(&mut renderer.font_system),
            crate::types::FontWeight::Value(pictured_weight as u16),
            pictured_style,
            1.0,
            &pictured_family,
            100.0,
        );
    let before_pictured_gap = pictured_x - tilcayo_right;
    assert!(
        before_pictured_gap > space_width * 0.35,
        "space between bold inline link and italic text collapsed/overlapped: gap={before_pictured_gap}, space={space_width}"
    );
    let gap = comma_x - pictured_right;
    assert!(
        gap < 3.0,
        "comma after italic inline got a word-sized gap: {gap}, comma={comma_text:?}"
    );
}

#[test]
fn separator_after_leading_atomic_inline_keeps_its_paint_advance() {
    use crate::renderer::display_list::PaintCmd;
    use crate::renderer::display_list_builder::build_display_list_full_with_font_system;

    let mut renderer = Renderer::new();
    let doc = renderer.load_html("<style>body{margin:0}p{margin:0;font:40px/50px sans-serif}span{display:inline-block;width:100px;height:50px}</style><p id=line><span></span> rest</p>", 400.0);
    let node = crate::dom::query_selector(&doc.root, "#line").unwrap();
    let line = &node.layout.line_cache[0];
    let expected = line.x + line.text_x_offset + line.char_x[1];
    assert!(expected > 100.0);
    let list = build_display_list_full_with_font_system(
        &doc.root, 400.0, 100.0, 0.0, 0.0, 0, 0,
        &std::collections::HashSet::new(), "", Some(&mut renderer.font_system),
    );
    let actual = list.commands.iter().find_map(|command| match command {
        PaintCmd::Text { x, text, .. } if text == "rest" => Some(*x),
        _ => None,
    }).unwrap();
    assert!((actual - expected).abs() < 0.01, "{actual} != {expected}");
}

#[test]
fn newline_after_inline_link_collapses_to_visible_space() {
    use crate::renderer::display_list::PaintCmd;
    use crate::renderer::display_list_builder::build_display_list_full_with_font_system;

    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(
        r#"
        <style>
        * { margin: 0; padding: 0; }
        body { font: 16px/26px Arial, sans-serif; }
        </style>
        <p><b><a>Misti</a></b>
is a volcano in the southern Peruvian <a>Andes</a>, rising above <a>Arequipa</a>, Peru.</p>
    "#,
        700.0,
    );
    let mut pixmap = tiny_skia::Pixmap::new(700, 90).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    let list = build_display_list_full_with_font_system(
        &doc.root,
        700.0,
        90.0,
        0.0,
        0.0,
        0,
        0,
        &std::collections::HashSet::new(),
        "",
        Some(&mut renderer.font_system),
    );

    let mut misti = None;
    let mut volcano = None;
    for command in &list.commands {
        if let PaintCmd::Text {
            x,
            text,
            font_size,
            font_weight,
            font_style,
            font_family,
            ..
        } = command
        {
            if text == "Misti" {
                misti = Some((
                    *x,
                    text.clone(),
                    *font_size,
                    *font_weight,
                    *font_style,
                    font_family.clone(),
                ));
            } else if text.starts_with("is a volcano") || text.starts_with(" is a volcano") {
                volcano = Some((*x, text.clone()));
            }
        }
    }

    let (misti_x, misti_text, misti_size, misti_weight, misti_style, misti_family) =
        misti.expect("Misti command");
    let (volcano_x, volcano_text) = volcano.expect("volcano command");
    let style = match misti_style {
        1 => crate::types::FontStyle::Italic,
        2 => crate::types::FontStyle::Oblique,
        _ => crate::types::FontStyle::Normal,
    };
    let misti_right = misti_x
        + crate::layout::inline_layout::measure_text_width_weighted(
            &misti_text,
            misti_size,
            Some(&mut renderer.font_system),
            crate::types::FontWeight::Value(misti_weight as u16),
            style,
            1.0,
            &misti_family,
            100.0,
        );
    assert!(
        !volcano_text.starts_with(char::is_whitespace) && volcano_x > misti_right,
        "collapsed newline after inline link did not leave a visible word gap: right={misti_right} next_x={volcano_x} next={volcano_text:?}"
    );
}

#[test]
fn flex_text_boundary_discards_collapsed_space_before_icon() {
    use super::harness::find_box;

    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(
        r#"
        <style>
        * { margin: 0; padding: 0; box-sizing: border-box; }
        h2 { display: flex; align-items: center; font: 700 18px/23px Arial, sans-serif; }
        .icon { display: inline-flex; width: 18px; height: 18px; }
        </style>
        <h2 id="title">Top Stories  <span style="display:none"></span><span style="position:absolute"></span><span id="icon" class="icon"></span></h2>
    "#,
        400.0,
    );
    let mut pm = tiny_skia::Pixmap::new(400, 80).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let text_w = renderer.layout_engine().measure_text_cached(
        "Top Stories",
        18.0,
        crate::types::FontWeight::Value(700),
        crate::types::FontStyle::Normal,
        "Arial, sans-serif",
    );
    let title = find_box(&doc.root, &|n| {
        n.attributes.get("id").map(String::as_str) == Some("title")
    })
    .expect("#title");
    let icon = find_box(&doc.root, &|n| {
        n.attributes.get("id").map(String::as_str) == Some("icon")
    })
    .expect("#icon");
    assert!(
        (icon.layout.content_rect.x - title.layout.content_rect.x - text_w).abs() < 1.0,
        "anonymous flex text gained boundary space: title_x={} text_w={} icon_x={}",
        title.layout.content_rect.x,
        text_w,
        icon.layout.content_rect.x
    );
}

/// **The measuring and painting font resolvers must agree on family names.**
/// Both paths must select the same installed face for platform font keywords.
#[test]
fn the_two_font_resolvers_agree_on_generic_families() {
    use cosmic_text::Family;
    let same = |a: &Family, b: &Family| format!("{a:?}") == format!("{b:?}");
    let renderer = Renderer::new();
    let fs = &renderer.font_system;
    for stack in [
        "system-ui",
        "sans-serif",
        "serif",
        "monospace",
        "cursive",
        "fantasy",
        "system-ui, sans-serif",
        "-apple-system, sans-serif",
        r"s\65 rif, sans-serif",
        "SeRiF, sans-serif",
    ] {
        let resolved = crate::layout::inline_layout::resolve_css_family(fs, stack);
        let measured = resolved.as_family();
        crate::layout::inline_layout::with_first_css_family(fs, stack, |painted| {
            assert!(same(&painted, &measured),
                "{stack:?}: painting picks {painted:?}, measuring picks {measured:?}");
        });
    }
}

#[test]
fn paint_family_classification_uses_decoded_css_tokens() {
    use cosmic_text::Family;
    let fonts = cosmic_text::FontSystem::new_with_locale_and_db("en-US".into(), fontdb::Database::new());
    for (raw, expected) in [
        (r#""A\2c B", serif"#, "A,B"),
        (r"A\,B, serif", "A,B"),
        (r#"/* leading */ "serif", sans-serif"#, "serif"),
        (r#""A\"B", serif"#, "A\"B"),
    ] {
        crate::layout::inline_layout::with_first_css_family(&fonts, raw, |family| {
            assert_eq!(family, Family::Name(expected), "{raw}");
        });
    }
    crate::layout::inline_layout::with_first_css_family(&fonts, r"/* leading */ S\65 RIF", |family| {
        assert_eq!(family, Family::Serif);
    });
}

#[test]
fn missing_named_font_uses_available_serif_fallback() {
    let renderer = Renderer::new();
    let fs = &renderer.font_system;
    let resolved =
        crate::layout::inline_layout::resolve_css_family(fs, "missing-page-headline-font, serif");
    assert!(matches!(
        resolved,
        crate::layout::inline_layout::ResolvedFamily::Generic("serif")
    ));
    let id = fs.db().query(&fontdb::Query {
        families: &[cosmic_text::Family::Serif],
        weight: fontdb::Weight(600),
        stretch: fontdb::Stretch::Normal,
        style: fontdb::Style::Normal,
    });
    let selected = id.and_then(|id| fs.db().face(id));
    assert!(
        selected.is_some(),
        "no available serif face; configured serif is {:?}",
        fs.db().family_name(&cosmic_text::Family::Serif)
    );
}

#[cfg(target_os = "macos")]
#[test]
fn css_font_stack_falls_through_missing_arabic_glyphs() {
    use cosmic_text::{Attrs, Buffer, Family, Metrics, Shaping, Weight};
    let mut renderer = Renderer::new();
    let fs = &mut renderer.font_system;
    let stack = "Unavailable-Webfont, Helvetica Neue, Helvetica, Arial, sans-serif";
    let text = "Latin \u{064a}\u{062a}\u{0635}\u{062f}\u{0631} \u{0627}\u{0644}\u{0622}\u{0646}";
    let attrs = Attrs::new()
        .family(Family::Name("Helvetica Neue"))
        .weight(Weight(300));
    let spans = crate::layout::inline_layout::css_font_spans(fs, text, stack, &attrs);
    assert!(
        spans
            .iter()
            .any(|(s, a)| s.contains("Latin")
                && a.as_attrs().family == Family::Name("Helvetica Neue"))
    );
    assert!(
        spans
            .iter()
            .any(|(s, a)| s.contains('\u{064a}') && a.as_attrs().family == Family::Name("Arial"))
    );
    let mut buffer = Buffer::new(fs, Metrics::new(26.0, 39.0));
    buffer.set_rich_text(
        spans.iter().map(|(s, a)| (*s, a.as_attrs())),
        &attrs,
        Shaping::Advanced,
        None,
    );
    buffer.shape_until_scroll(fs, false);
    let mut arabic_glyphs = 0;
    for glyph in buffer.layout_runs().flat_map(|r| r.glyphs.iter()) {
        if text[glyph.start..glyph.end]
            .chars()
            .any(|c| ('\u{0600}'..='\u{06ff}').contains(&c))
        {
            arabic_glyphs += 1;
            let face = fs.db().face(glyph.font_id).unwrap();
            assert!(
                face.families.iter().any(|(name, _)| name == "Arial"),
                "unexpected Arabic fallback: {:?}",
                face.families
            );
        }
    }
    assert!(arabic_glyphs > 0, "Arabic fallback oracle must shape Arabic glyphs");
}

// ── word-spacing and letter-spacing are MEASURED, not just painted ───────────
//
// css-text-3 §8.1 (word-spacing) and §8.2 (letter-spacing): the extra spacing
// is part of the text's advance width. Layout sums the inline items to get a
// shrink-to-fit width and to choose wrap points, so spacing that is missing
// from the item advances sizes the box for narrower text than gets painted —
// which clips the last character inside `overflow: hidden`.

#[test]
fn word_spacing_widens_the_shrink_to_fit_box() {
    use super::harness::find_box;
    let doc = parse_and_layout(
        r#"
        <style>
        * { margin: 0; padding: 0; }
        span { display: inline-block; font-size: 16px; }
        .ws { word-spacing: 10px; }
        </style>
        <div><span id="plain">a b c</span><span id="ws" class="ws">a b c</span></div>
    "#,
        800.0,
    );
    let w = |id: &str| {
        find_box(&doc.root, &|n| {
            n.attributes.get("id").map(|c| c == id).unwrap_or(false)
        })
        .unwrap_or_else(|| panic!("#{id} not found"))
        .layout
        .content_rect
        .w
    };
    let (plain, ws) = (w("plain"), w("ws"));
    // Two word separators in "a b c" → exactly two extra 10px gaps.
    assert!(
        (ws - plain - 20.0).abs() < 0.5,
        "word-spacing:10px over two separators must widen the box by 20px; \
         plain={plain} word-spaced={ws}"
    );
}

#[test]
fn letter_spacing_widens_the_shrink_to_fit_box() {
    use super::harness::find_box;
    let doc = parse_and_layout(
        r#"
        <style>
        * { margin: 0; padding: 0; }
        span { display: inline-block; font-size: 16px; }
        .ls { letter-spacing: 4px; }
        </style>
        <div><span id="plain">abcde</span><span id="ls" class="ls">abcde</span></div>
    "#,
        800.0,
    );
    let w = |id: &str| {
        find_box(&doc.root, &|n| {
            n.attributes.get("id").map(|c| c == id).unwrap_or(false)
        })
        .unwrap_or_else(|| panic!("#{id} not found"))
        .layout
        .content_rect
        .w
    };
    let (plain, ls) = (w("plain"), w("ls"));
    // Tracking follows each of the five letters but the last, which ends
    // the line (css-text-3 §8.2; Chrome 157 keeps it, +20px).
    assert!(
        (ls - plain - 16.0).abs() < 0.5,
        "letter-spacing:4px over five letters must widen the box by 16px; \
         plain={plain} tracked={ls}"
    );
}

#[test]
fn letter_spacing_moves_the_wrap_point() {
    use super::harness::find_box;
    // Same text, same box width: without tracking both words share one line,
    // with tracking the second no longer fits. A spacing that never reached
    // the item advances could not change the break.
    let html = |ls: &str| {
        format!(
            r#"
        <style>
        * {{ margin: 0; padding: 0; }}
        .b {{ width: 120px; font-size: 16px; letter-spacing: {ls}; }}
        </style>
        <div class="b">aaaaa bbbbb</div>
    "#
        )
    };
    let lines = |src: &str| {
        let doc = parse_and_layout(src, 400.0);
        find_box(&doc.root, &|n| {
            n.attributes.get("class").map(|c| c == "b").unwrap_or(false)
        })
        .expect(".b not found")
        .layout
        .line_cache
        .len()
    };
    let tight = lines(&html("0"));
    let tracked = lines(&html("6px"));
    assert_eq!(
        tight, 1,
        "without tracking the two words fit on one line, got {tight}"
    );
    assert_eq!(
        tracked, 2,
        "letter-spacing:6px over 11 characters adds 66px and must force a second line, got {tracked}"
    );
}

#[test]
fn letter_spacing_reaches_painted_glyph_positions() {
    fn red_text_bounds(pm: &tiny_skia::Pixmap) -> Option<(u32, u32)> {
        let mut first = None;
        let mut last = None;
        for y in 0..80u32 {
            for x in 0..240u32 {
                let (r, g, b, a) = pixel(pm, x, y);
                if a > 10 && r > 130 && g < 90 && b < 90 {
                    first.get_or_insert(x);
                    last = Some(x);
                }
            }
        }
        first.zip(last)
    }

    let html = |spacing: &str| {
        format!(
            r#"
        <style>
        * {{ margin: 0; padding: 0; }}
        body {{ background: white; }}
        div {{ width: 220px; font-size: 32px; color: red; letter-spacing: {spacing}; }}
        </style>
        <div>abcd</div>
    "#
        )
    };

    let plain = render_html(&html("0"), 240, 80);
    let spaced = render_html(&html("16px"), 240, 80);
    let (plain_first, plain_last) = red_text_bounds(&plain).expect("plain text painted");
    let (spaced_first, spaced_last) = red_text_bounds(&spaced).expect("spaced text painted");
    let plain_width = plain_last.saturating_sub(plain_first);
    let spaced_width = spaced_last.saturating_sub(spaced_first);

    assert!(
        spaced_width > plain_width + 28,
        "letter-spacing should widen the painted glyph bounds; plain={plain_width} spaced={spaced_width}"
    );
    assert!(
        spaced_width < plain_width + 55,
        "letter-spacing must not be applied twice while painting; plain={plain_width} spaced={spaced_width}"
    );
}

#[test]
fn word_spacing_reaches_painted_word_positions() {
    fn red_text_bounds(pm: &tiny_skia::Pixmap) -> Option<(u32, u32)> {
        let mut first = None;
        let mut last = None;
        for y in 0..80u32 {
            for x in 0..260u32 {
                let (r, g, b, a) = pixel(pm, x, y);
                if a > 10 && r > 130 && g < 90 && b < 90 {
                    first.get_or_insert(x);
                    last = Some(x);
                }
            }
        }
        first.zip(last)
    }

    let html = |spacing: &str| {
        format!(
            r#"
        <style>
        * {{ margin: 0; padding: 0; }}
        body {{ background: white; }}
        div {{ width: 240px; font-size: 32px; color: red; word-spacing: {spacing}; }}
        </style>
        <div>a b c</div>
    "#
        )
    };

    let plain = render_html(&html("0"), 260, 80);
    let spaced = render_html(&html("24px"), 260, 80);
    let (plain_first, plain_last) = red_text_bounds(&plain).expect("plain text painted");
    let (spaced_first, spaced_last) = red_text_bounds(&spaced).expect("spaced text painted");
    let plain_width = plain_last.saturating_sub(plain_first);
    let spaced_width = spaced_last.saturating_sub(spaced_first);

    assert!(
        spaced_width > plain_width + 18,
        "word-spacing should widen the painted word bounds; plain={plain_width} spaced={spaced_width}"
    );
}

#[test]
fn flex_container_direct_text_child_paints() {
    let pm = render_html(
        r#"
        <style>
        * { margin: 0; padding: 0; }
        body { background: white; }
        h2 { display: flex; align-items: center; height: 46px; font-size: 18px; color: rgb(35,42,49); }
        </style>
        <h2>Top Stories</h2>
    "#,
        180,
        80,
    );

    let mut dark_pixels = 0usize;
    for y in 0..70u32 {
        for x in 0..170u32 {
            let (r, g, b, a) = pixel(&pm, x, y);
            if a > 0 && r < 90 && g < 100 && b < 110 {
                dark_pixels += 1;
            }
        }
    }

    assert!(
        dark_pixels > 20,
        "direct text child of a flex container should paint; dark pixels={dark_pixels}"
    );
}

#[test]
fn inline_svg_xml_space_ua_rule_reaches_projected_text_and_author_normal_wins() {
    let page = |attrs: &str| render_html(&format!(
        "<body style='margin:0;background:white'><svg {attrs} width='400' height='40' font-family='monospace' font-size='16'><text x='0' y='30' fill='black'>A    B</text></svg></body>"), 400, 40);
    let right = |p: &Pixmap| p.pixels().iter().enumerate()
        .filter(|(_, c)| c.alpha() != 0 && c.red() < 128 && c.green() < 128)
        .map(|(i, _)| i as u32 % 400).max();
    let normal = page("");
    let preserved = page("xml:space='preserve'");
    let overridden = page("xml:space='preserve' style='white-space:normal'");
    assert!(right(&preserved) > right(&normal));
    assert_eq!(right(&overridden), right(&normal));
}

/// css-text-decor-4 `text-decoration-skip-ink: auto` follows glyph ink, not a
/// list of Latin letters: Cyrillic, Greek and Myanmar descenders that cross
/// the underline interrupt it, and text without descenders keeps it whole.
#[test]
fn text_decoration_skip_ink_follows_glyph_ink_in_any_script() {
    let underline = |text: &str, skip: &str| {
        let pm = render_html(&format!(r#"<style>* {{ margin: 0; padding: 0; }} body {{ background: white; }}
            p {{ color: black; font: 40px/1 Arial, "Noto Sans Myanmar", sans-serif; text-decoration: underline red 4px;
                text-decoration-skip-ink: {skip}; }}</style><p>{text}</p>"#), 160, 90);
        let mut count = 0usize;
        for y in 25..90 {
            for x in 0..160 {
                let (r, g, b, _) = pixel(&pm, x, y);
                if r > 200 && g < 80 && b < 80 { count += 1; }
            }
        }
        count
    };
    for text in ["\u{0430}\u{0440}", "\u{03b1}\u{03c1}", "\u{1019}\u{103c}"] {
        let (auto, none) = (underline(text, "auto"), underline(text, "none"));
        assert!(none > 0 && auto + 8 < none, "{text}: auto {auto} must skip ink vs none {none}");
    }
    assert_eq!(underline("abc", "auto"), underline("abc", "none"), "no descenders, no gaps");
}

/// Outside `disc` markers use Blink's symbol geometry: a side of
/// ((A·2/3) + 1) / 2 from the font's whole-pixel ascent, 7px plus one side
/// from the principal box, mirrored for RTL. Measured in Chrome with Arial:
/// 16px → side 5 at x 104; 64px → side 19 at x 75 (content starts at 120).
#[test]
fn outside_disc_markers_scale_and_keep_their_gap_like_chrome() {
    for (font_px, chrome_left, side) in [(16, 104, 5), (64, 75, 19)] {
        for rtl in [false, true] {
            let pm = render_html(&format!(r#"<style>* {{ margin: 0; padding: 0; }} body {{ background: white; }}
                ul {{ padding-{}: 120px; font: {font_px}px/{}px Arial, sans-serif; list-style: disc; }}
                li {{ color: white; }} li::marker {{ color: black; }}</style><ul dir={}><li>x</li></ul>"#,
                if rtl { "right" } else { "left" }, font_px * 2, if rtl { "rtl" } else { "ltr" }), 400, 140);
            let ink: Vec<u32> = (0..140).flat_map(|y| (0..400).map(move |x| (x, y)))
                .filter(|&(x, y)| pixel(&pm, x, y).0 < 128).map(|(x, _)| x).collect();
            let (left, right) = (*ink.iter().min().unwrap() as i32, *ink.iter().max().unwrap() as i32);
            let expected_left = if rtl { 400 - (chrome_left + side) } else { chrome_left };
            assert!((left - expected_left).abs() <= 1 && (right - left + 1 - side).abs() <= 1,
                "{font_px}px rtl={rtl}: ink {left}..{right}, Chrome {expected_left} side {side}");
        }
    }
}

/// css-text-decor-4 §2.6: `text-decoration-skip-ink: auto` crosses East
/// Asian wide glyphs (WPT `text-decoration-skip-ink-005` notref); `all`
/// skips them too. Chrome 155: an underline clashing with 中文 / かな / 한글
/// stays whole under `auto` and breaks under `all`; Latin descenders in the
/// same run still break it under `auto`.
#[test]
fn skip_ink_auto_crosses_east_asian_glyphs_and_all_skips_them() {
    let underline = |text: &str, skip: &str| {
        let pm = render_html(&format!(r#"<style>* {{ margin: 0; padding: 0; }} body {{ background: white; }}
            p {{ color: rgb(0,0,255); font: 50px/1.2 sans-serif; text-decoration: underline red 3px;
                text-underline-offset: -3px; text-decoration-skip-ink: {skip}; }}</style><p>{text}</p>"#), 400, 90);
        let mut count = 0usize;
        for y in 0..90 {
            for x in 0..400 {
                let (r, g, b, _) = pixel(&pm, x, y);
                if r > 200 && g < 80 && b < 80 { count += 1; }
            }
        }
        count
    };
    for text in ["\u{4e2d}\u{6587}", "\u{304b}\u{306a}", "\u{d55c}\u{ae00}"] {
        let (auto, all, none) = (underline(text, "auto"), underline(text, "all"), underline(text, "none"));
        assert!(none > 0 && auto == none, "{text}: auto {auto} must not skip (none {none})");
        assert!(all + 8 < none, "{text}: all {all} must skip ink (none {none})");
    }
    let (auto, none) = (underline("\u{4e2d}gy", "auto"), underline("\u{4e2d}gy", "none"));
    assert!(auto + 8 < none, "Latin descenders next to CJK still skip: auto {auto} none {none}");
}

/// css-text-decor-4 §2.6: ink skipping applies to overlines as well as
/// underlines (Chrome 155 breaks an overline around stacked accents), but
/// not to line-throughs.
#[test]
fn skip_ink_interrupts_overlines_over_tall_accents() {
    let count = |line: &str, skip: &str| {
        let pm = render_html(&format!(r#"<style>* {{ margin: 0; padding: 0; }} body {{ background: white; }}
            p {{ color: black; font: 60px/100px Arial, sans-serif; padding-top: 20px;
                text-decoration: {line} red 6px; text-decoration-skip-ink: {skip}; }}</style>
            <p>a&#x30b;&#x30b;&#x30b; a&#x30b;&#x30b;&#x30b;</p>"#), 300, 140);
        let mut count = 0usize;
        for y in 0..140 {
            for x in 0..300 {
                let (r, g, b, _) = pixel(&pm, x, y);
                if r > 200 && g < 80 && b < 80 { count += 1; }
            }
        }
        count
    };
    let (auto, none) = (count("overline", "auto"), count("overline", "none"));
    assert!(none > 0 && auto + 8 < none, "overline: auto {auto} must skip ink vs none {none}");
    assert_eq!(count("line-through", "auto"), count("line-through", "none"), "line-through never skips");
}

/// Probe (ignored): renders the HTML file named by `WC_RENDER_PROBE` at
/// `WC_RENDER_SIZE` (`WxH`, default 800x600) and writes `WC_RENDER_OUT` (PNG).
#[test]
#[ignore]
fn probe_render_html_file() {
    let html = std::fs::read_to_string(std::env::var("WC_RENDER_PROBE").expect("set WC_RENDER_PROBE")).unwrap();
    let size = std::env::var("WC_RENDER_SIZE").unwrap_or_else(|_| "800x600".into());
    let (w, h) = size.split_once('x').map(|(w, h)| (w.parse().unwrap(), h.parse().unwrap())).unwrap();
    render_html(&html, w, h).save_png(std::env::var("WC_RENDER_OUT").expect("set WC_RENDER_OUT")).unwrap();
}

// The probe's markup rewriting, rendering and comparison live in
// `crate::replay_runner`, shared with the `replay` example binary.
use crate::replay_runner::{inline_linked_stylesheets, localize_urls, reftest_result_line, strip_iframe_fallback};

/// Linked sheets become inline ones with absolute URLs; a nested `@import`
/// chain is expanded, and an `@import` with a condition is kept.
#[test]
fn probe_inlines_linked_stylesheets_with_absolute_urls() {
    let dir = std::env::temp_dir().join(format!("wc-inline-sheets-{}", std::process::id()));
    let support = dir.join("support");
    std::fs::create_dir_all(&support).unwrap();
    std::fs::write(support.join("outer.css"), "@import \"inner.css\";\n@import url(cond.css) screen;\n@font-face { src: url(/fonts/Ahem.ttf); } .a { background: url(\"img.png\") }").unwrap();
    std::fs::write(support.join("inner.css"), ".b { background: url('../up.png') }").unwrap();
    let html = format!("<link rel=\"stylesheet\" type=\"text/css\" href=\"support/outer.css\" media=\"all\"><link rel=\"match\" href=\"x-ref.html\">\
        <link rel='stylesheet' href='file://{}/support/inner.css'><link rel=stylesheet href=\"http://example.com/a.css\">", dir.display());
    let out = inline_linked_stylesheets(&html, &dir, "file:///corpus/");
    let support_url = format!("file://{}/support/", dir.display());
    assert_eq!(out, format!("<style media=\"all\">.b {{ background: url('{support_url}../up.png') }}\n@import url({support_url}cond.css) screen;\n\
        @font-face {{ src: url(file:///corpus/fonts/Ahem.ttf); }} .a {{ background: url(\"{support_url}img.png\") }}</style><link rel=\"match\" href=\"x-ref.html\">\
        <style>.b {{ background: url('{support_url}../up.png') }}</style><link rel=stylesheet href=\"http://example.com/a.css\">"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn probe_localizes_poster_and_object_data_urls() {
    let html = "<video poster=\"/images/green.png\"></video><object data='/x.svg'></object>\
        <svg><image xlink:href=\"/i.png\"/></svg><div style=\"background:url(/b.png)\"></div>".to_string();
    let out = localize_urls(html, "file:///wpt/");
    assert!(out.contains("poster=\"file:///wpt/images/green.png\""), "{out}");
    assert!(out.contains("data='file:///wpt/x.svg'"), "{out}");
    assert!(out.contains("xlink:href=\"file:///wpt/i.png\""), "{out}");
    assert!(out.contains("url(file:///wpt/b.png)"), "{out}");
    let set = localize_urls("<img srcset=\"/a.png 1x, /b.png 2x,c.png 3x\">".to_string(), "file:///wpt/");
    assert!(set.contains("srcset=\"file:///wpt/a.png 1x, file:///wpt/b.png 2x,c.png 3x\""), "{set}");
}

/// The probe drops an `<iframe>`'s fallback markup; a `>` inside a quoted
/// attribute does not end the tag. An `<object>` keeps its fallback: the
/// engine renders it only when the object shows no document (HTML §4.8.7).
#[test]
fn probe_strips_iframe_fallback_only() {
    assert_eq!(strip_iframe_fallback(r#"<iframe src="a.html">needs frames</iframe><p>x</p>"#), r#"<iframe src="a.html"></iframe><p>x</p>"#);
    let srcdoc = r#"<iframe id="f" srcdoc="<style>b{color:red}</style><span id='s'>abc</span>"></iframe><p>y</p>"#;
    assert_eq!(strip_iframe_fallback(srcdoc), srcdoc);
    let object = r#"<object data="b.html" type="text/html">fallback</object>"#;
    assert_eq!(strip_iframe_fallback(object), object);
}

/// Probe (ignored): a minimal WPT reftest runner. `WC_REFTESTS` names a file
/// listing test paths; each test and its `rel=match`/`rel=mismatch`
/// references render at 800×600 with Ahem loaded from the WPT corpus, and
/// the result line reports how many pixels differ. Failing pairs are written
/// to `WC_REFTEST_OUT` when set.
#[test]
#[ignore]
fn probe_wpt_reftests() {
    probe_wpt_reftests_impl();
}

#[test]
fn probe_scores_a_match_with_an_unsupported_side_as_hollow() {
    let log = crate::replay_runner::UnsupportedLog::default();
    log.note(&|_: &str| {}, "/wpt/t.html", "regular expression");
    let seen = log.seen();
    assert_eq!(seen, vec!["/wpt/t.html regular expression".to_string()]);
    let hollow = reftest_result_line(true, "/wpt/t.html", true, "t-ref.html", 0, &seen);
    assert!(hollow.starts_with("HOLLOW /wpt/t.html == t-ref.html diff=0"), "{hollow}");
    assert!(!hollow.starts_with("PASS"));
    assert!(reftest_result_line(true, "/wpt/t.html", true, "t-ref.html", 0, &[]).starts_with("PASS "));
    assert!(reftest_result_line(false, "/wpt/t.html", false, "t-ref.html", 3, &seen).starts_with("FAIL "));
    log.clear();
    assert!(log.seen().is_empty());
}

fn probe_wpt_reftests_impl() {
    let list_path = std::env::var("WC_REFTESTS").expect("set WC_REFTESTS");
    let list = std::fs::read_to_string(&list_path).unwrap();
    // A hand-off list (`ProbeWatchdog`) is this run's own temp file.
    if ProbeWatchdog::handoffs() > 0 { let _ = std::fs::remove_file(&list_path); }
    let out_dir = std::env::var("WC_REFTEST_OUT").ok();
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    // With `WC_REFTEST_SCRIPT` set, page scripts run through the
    // interpreter in `script_replay` (DOM edits, style writes, scrolling,
    // animation frames, `reftest-wait`), each mutation going through the
    // incremental relayout path. A page it cannot replay logs
    // `SCRIPT-UNSUPPORTED <path> <reason>` and renders as without the mode.
    let runner = crate::replay_runner::Runner::new(crate::replay_runner::RunnerConfig::from_probe_env(&wpt), Box::new(probe_log));
    let mut report = String::new();
    let lines: Vec<&str> = list.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
    let watchdog = ProbeWatchdog::spawn(&lines);
    for (index, &line) in lines.iter().enumerate() {
        // A page that panics (a rasterizer `unwrap`, a layout assert) is
        // its own verdict, `PANIC <file>`; the files after it still run.
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let file = runner.run_file(line, &mut report, &mut || watchdog.start(index));
            let Some(dir) = &out_dir else { return };
            let stem = std::path::Path::new(line).file_stem().unwrap_or_default().to_string_lossy().to_string();
            if let Some((oracle, incremental)) = &file.incr_pixmaps {
                let _ = oracle.save_png(format!("{dir}/{stem}.fresh.png"));
                let _ = incremental.save_png(format!("{dir}/{stem}.incr.png"));
            }
            if let Some((test, reference)) = &file.failure {
                let _ = test.save_png(format!("{dir}/{stem}.test.png"));
                let _ = reference.save_png(format!("{dir}/{stem}.ref.png"));
            }
        }));
        if outcome.is_err() {
            probe_log(&format!("PANIC {line}\n"));
            report += &format!("PANIC {line}\n");
        }
    }
    watchdog.finish();
    panic!("PROBE\n{report}");
}

/// A probe log line, written straight to the process's stderr: libtest's
/// capture holds `eprint!` output until the test ends, so a probe that was
/// killed (a page that never finished) used to leave no verdicts at all.
fn probe_log(text: &str) {
    use std::io::Write;
    let mut err = std::io::stderr().lock();
    let _ = err.write_all(text.as_bytes());
    let _ = err.flush();
}

/// The files after `index`, as a new `WC_REFTESTS` list.
fn probe_remaining_list(lines: &[&str], index: usize) -> String {
    lines.iter().skip(index + 1).map(|line| format!("{line}\n")).collect()
}

/// Per-file watchdog for the probe: a file that runs longer than
/// `WC_REFTEST_TIMEOUT_SECS` (default 180) is logged `TIMEOUT <file>`, and
/// the probe goes on with the files after it in a fresh process (the stuck
/// page cannot be stopped inside this one), whose verdicts land in the same
/// log; this process then exits with that one's status.
struct ProbeWatchdog {
    state: std::sync::Arc<std::sync::Mutex<(Option<usize>, std::time::Instant)>>,
}

impl ProbeWatchdog {
    fn limit() -> std::time::Duration {
        let secs = std::env::var("WC_REFTEST_TIMEOUT_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(180);
        std::time::Duration::from_secs(secs)
    }

    /// Whether a file started at `started` is over `limit` at `now`.
    fn expired(started: std::time::Instant, now: std::time::Instant, limit: std::time::Duration) -> bool {
        now.saturating_duration_since(started) > limit
    }

    fn spawn(lines: &[&str]) -> Self {
        let state = std::sync::Arc::new(std::sync::Mutex::new((None::<usize>, std::time::Instant::now())));
        let watched = state.clone();
        let lines: Vec<String> = lines.iter().map(|line| line.to_string()).collect();
        let limit = Self::limit();
        std::thread::spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let (current, started) = *watched.lock().unwrap();
            let Some(index) = current else { continue };
            if index == usize::MAX { return; }
            if !Self::expired(started, std::time::Instant::now(), limit) { continue; }
            let at = crate::script_replay::replay_position::current();
            probe_log(&crate::replay_runner::timeout_line_at(&lines[index], limit.as_secs(), at.as_ref()));
            let rest = probe_remaining_list(&lines.iter().map(String::as_str).collect::<Vec<_>>(), index);
            if rest.is_empty() { std::process::exit(101); }
            let handoffs = Self::handoffs() + 1;
            if handoffs > Self::MAX_HANDOFFS {
                probe_log(&format!("TIMEOUT-LIMIT {} hand-offs; {} files not run\n", Self::MAX_HANDOFFS, rest.lines().count()));
                std::process::exit(101);
            }
            let list = std::env::temp_dir().join(format!("wc-reftests-rest-{}-{handoffs}.list", std::process::id()));
            if std::fs::write(&list, rest).is_err() { std::process::exit(101); }
            // Replace this process (the stuck page's thread dies with it);
            // stderr stays the same descriptor, and the exit status is the
            // new image's. The list starts after the file that timed out,
            // so a file is never retried.
            use std::os::unix::process::CommandExt;
            let Ok(exe) = std::env::current_exe() else { std::process::exit(101) };
            let err = std::process::Command::new(exe).args(std::env::args_os().skip(1))
                .env("WC_REFTESTS", &list).env("WC_REFTEST_HANDOFFS", handoffs.to_string()).exec();
            probe_log(&format!("TIMEOUT-EXEC failed: {err}\n"));
            std::process::exit(101);
        });
        Self { state }
    }

    /// Re-execs after timeouts before the probe gives up.
    const MAX_HANDOFFS: u32 = 20;

    fn handoffs() -> u32 {
        std::env::var("WC_REFTEST_HANDOFFS").ok().and_then(|s| s.parse().ok()).unwrap_or(0)
    }

    fn start(&self, index: usize) {
        *self.state.lock().unwrap() = (Some(index), std::time::Instant::now());
    }

    fn finish(&self) {
        self.state.lock().unwrap().0 = Some(usize::MAX);
    }
}

#[test]
fn probe_watchdog_times_out_a_file_and_hands_on_the_rest() {
    let t0 = std::time::Instant::now();
    let limit = std::time::Duration::from_secs(180);
    assert!(!ProbeWatchdog::expired(t0, t0 + std::time::Duration::from_secs(179), limit));
    assert!(ProbeWatchdog::expired(t0, t0 + std::time::Duration::from_secs(181), limit));
    let lines = ["/a.html", "/hang.html", "/c.html", "/d.html"];
    assert_eq!(probe_remaining_list(&lines, 1), "/c.html\n/d.html\n");
    assert_eq!(probe_remaining_list(&lines, 3), "");
}

/// WPT css-text `ellisize-rtl-text-crash`: a 32768em glyph overflowed the
/// rasterizer's mask arithmetic. Huge glyphs are skipped, not rasterized;
/// ordinary text beside them still paints.
#[test]
fn huge_glyphs_render_without_rasterizing_a_giant_mask() {
    use crate::renderer::display_list_replay::{glyph_rasterizable, MAX_GLYPH_RASTER_PX};
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(r#"<style>body{margin:0}
        .c{text-overflow:ellipsis;overflow:hidden;direction:rtl}.h{font-size:32768em}
        #small{position:absolute;left:0;top:0;font:40px/40px sans-serif;color:#000}</style>
        <div class=c><abbr class=h>x AxBxC </abbr>C</div><div id=small>H</div>"#, 200.0, 100.0);
    let mut pixels = Pixmap::new(200, 100).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    let inked = (0..40).flat_map(|y| (0..40).map(move |x| (x, y)))
        .any(|(x, y)| { let (r, _, _, a) = pixel(&pixels, x, y); a > 0 && r < 128 });
    assert!(inked, "the small glyph still paints");
    let mut key = cosmic_text::CacheKey::new(cosmic_text::fontdb::ID::dummy(), 1, 16.0, (0.0, 0.0),
        cosmic_text::fontdb::Weight::NORMAL, cosmic_text::CacheKeyFlags::empty()).0;
    assert!(glyph_rasterizable(key));
    key.font_size_bits = (32768.0f32 * 16.0).to_bits();
    assert!(!glyph_rasterizable(key));
    key.font_size_bits = MAX_GLYPH_RASTER_PX.to_bits();
    assert!(glyph_rasterizable(key));
}

/// WPT css-ui `outline-with-001-crash`: a 1e17px outline reached tiny-skia's
/// scan converter, which panics on enormous coordinates. The band is clipped
/// to the surface first; the box itself still paints.
#[test]
fn enormous_outline_renders_without_panicking() {
    for scale in [1.0, 2.0] {
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp(r#"<style>body{margin:0}</style>
            <div style="outline: solid black 100000000000000000px;"></div>
            <div style="position:absolute;left:150px;top:50px;width:20px;height:20px;background:rgb(0,128,0)"></div>"#,
            200.0, 100.0);
        let mut pixels = Pixmap::new((200.0 * scale) as u32, (100.0 * scale) as u32).unwrap();
        renderer.render(&mut doc, &mut pixels, scale);
        assert_eq!(pixel(&pixels, (160.0 * scale) as u32, (60.0 * scale) as u32), (0, 128, 0, 255));
    }
}

/// WPT css-position `position-absolute-large-negative-inset`: text at
/// `left:-99999999999px` overflowed cosmic-text's subpixel binning
/// (`glyph_cache.rs`, `i32::MIN - 1`). Such glyphs are skipped; the rest of
/// the page paints.
#[test]
fn text_at_an_enormous_negative_inset_renders_without_panicking() {
    use crate::renderer::display_list_replay::glyph_position_in_range;
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(r#"<style>html{will-change:transform}body{margin:0}
        span{position:absolute;left:-99999999999px}div{background:rgb(0,128,0);width:50px;height:50px}</style>
        <div></div><span>negative inset text</span>"#, 200.0, 100.0);
    let mut pixels = Pixmap::new(200, 100).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    assert_eq!(pixel(&pixels, 25, 25), (0, 128, 0, 255));
    let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
    let mut buffer = cosmic_text::Buffer::new(&mut fonts, cosmic_text::Metrics::new(16.0, 20.0));
    let mut borrowed = buffer.borrow_with(&mut fonts);
    borrowed.set_text("x", &cosmic_text::Attrs::new(), cosmic_text::Shaping::Advanced, None);
    borrowed.shape_until_scroll(false);
    let run = borrowed.layout_runs().next().unwrap();
    let glyph = &run.glyphs[0];
    assert!(glyph_position_in_range(glyph, (10.0, 20.0)));
    assert!(!glyph_position_in_range(glyph, (-99999999999.0, 20.0)));
    assert!(!glyph_position_in_range(glyph, (f32::NAN, 20.0)));
}

/// WPT `container-units-gradient`: container units in color-stop positions
/// resolve against the box's query container, not the viewport fallback.
#[test]
fn gradient_stop_container_units_use_the_query_container() {
    let pm = render_html(r#"<style>body{margin:0}
        .c{container-type:size;width:400px;height:300px}
        .b{width:100px;height:100px}</style>
        <div class=c><div class=b style="background:linear-gradient(green 5cqw, blue 10cqh)"></div></div>"#,
        800, 600);
    // 5cqw = 20px and 10cqh = 30px; the 800x600 viewport would give 40px/60px.
    assert_eq!(pixel(&pm, 50, 10), (0, 128, 0, 255));
    assert_eq!(pixel(&pm, 50, 35), (0, 0, 255, 255));
}
