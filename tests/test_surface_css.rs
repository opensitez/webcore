use tiny_skia::Pixmap;
use webcore::Renderer;

#[test]
fn lab_feature_query_enables_translucent_variable_overlay() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp("<style>body{margin:0;background:white}.overlay{width:100px;height:100px;background-color:#000;--color-black:#000;--overlay-to:20%}@supports (color:color-mix(in lab,red,red)){.overlay{background-color:color-mix(in oklab,var(--color-black) var(--overlay-to),transparent)}}</style><div id=overlay class=overlay></div>", 100.0, 100.0);
    let id = doc.get_element_by_id("overlay").unwrap();
    assert_eq!(doc.get_node(id).unwrap().style.background.background_color.a, 51);
    let mut pixels = Pixmap::new(100, 100).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    let center = pixels.pixel(50, 50).unwrap();
    assert_eq!((center.red(), center.green(), center.blue()), (204, 204, 204));
}

#[test]
fn registered_gradient_positions_supply_stop_defaults() {
    for registered in [false, true] {
        let defaults = if registered {
            "@property --from-position{syntax:'<length-percentage>';inherits:false;initial-value:0%}@property --to-position{syntax:'<length-percentage>';inherits:false;initial-value:100%}"
        } else { "#overlay{--from-position:0%;--to-position:100%}" };
        let html = format!("<style>{defaults}#overlay{{width:100px;height:100px;--position:to top left;--from:rgba(0,0,0,.04);--to:rgba(0,0,0,.6);--stops:var(--via-stops,var(--position),var(--from) var(--from-position),var(--to) var(--to-position));background-image:linear-gradient(var(--stops))}}</style><div id=overlay></div>");
        let mut renderer = Renderer::new();
        let doc = renderer.load_html_vp(&html, 120.0, 120.0);
        let overlay = doc.get_node(doc.get_element_by_id("overlay").unwrap()).unwrap();
        assert_eq!(overlay.style.rare().gradient_stops.len(), 2, "registered={registered}");
    }
}

#[test]
fn registered_length_percentage_validates_initial_and_cascaded_values() {
    for initial in ["red", "auto", "2em", "calc(10% + 2rem)", "var(--missing)"] {
        let mut renderer = Renderer::new();
        let html = format!("<style>@property --position{{syntax:'<length-percentage>';inherits:false;initial-value:{initial}}}body{{margin:0}}#target{{width:var(--position,37px);height:10px}}</style><div id=target></div>");
        let doc = renderer.load_html_vp(&html, 100.0, 100.0);
        let target = doc.get_node(doc.get_element_by_id("target").unwrap()).unwrap();
        assert!((target.layout.content_rect.w - 37.0).abs() < 0.1, "initial={initial}: {:?}", target.layout.content_rect);
    }
    for (declaration, expected) in [
        // css-properties-values-api-1 §2.4/§2.5: no parse-time syntax check,
        // so the later `red` wins and is invalid at computed-value time → initial.
        ("--position:20%;--position:red", 5.0),
        ("--position:20%;--bad:red;--position:var(--bad)", 5.0),
        ("--position:30%;--position:initial", 5.0),
        ("--position:30%;--position:var(--position)", 5.0),
    ] {
        let html = format!("<style>@property --position{{syntax:'<length-percentage>';inherits:false;initial-value:5%}}body{{margin:0}}#target{{width:var(--position);height:10px;{declaration}}}</style><div id=target></div>");
        let mut renderer = Renderer::new();
        let doc = renderer.load_html_vp(&html, 100.0, 100.0);
        let target = doc.get_node(doc.get_element_by_id("target").unwrap()).unwrap();
        assert!((target.layout.content_rect.w - expected).abs() < 0.1,
            "{declaration}: {:?}", target.layout.content_rect);
    }
}

#[test]
fn lab_color_mix_uses_lab_coordinates_and_premultiplied_alpha() {
    use webcore::css::parse_color;
    use webcore::types::Color;
    assert_eq!(parse_color("color-mix(in lab, red, red)"), Some(Color::rgb(255, 0, 0)));
    assert_eq!(parse_color("color-mix(in lab, red 20%, transparent)"), Some(Color::rgba(255, 0, 0, 51)));
    let mixed = parse_color("color-mix(in lab, red, blue)").unwrap();
    assert_ne!(mixed, Color::rgb(128, 0, 128));
    assert!(parse_color("color-mix(in lab shorter hue, red, blue)").is_none());
}

#[test]
fn infinite_css_radius_keeps_pill_corners_and_clipping() {
    for scale in [1.0, 2.0] {
        for content in ["", "<div style='width:100%;height:100%;background:red'></div>"] {
            let mut renderer = Renderer::new();
            let html = format!("<style>body{{margin:0;background:white}}#pill{{width:200px;height:60px;background:red;border-radius:calc(infinity * 1px);overflow:hidden}}</style><div id=pill>{content}</div>");
            let mut doc = renderer.load_html_vp(&html, 220.0, 80.0);
            let mut pixels = Pixmap::new((220.0 * scale) as u32, (80.0 * scale) as u32).unwrap();
            renderer.render(&mut doc, &mut pixels, scale);
            let corner = pixels.pixel((2.0 * scale) as u32, (2.0 * scale) as u32).unwrap();
            let center = pixels.pixel((100.0 * scale) as u32, (30.0 * scale) as u32).unwrap();
            assert!(corner.green() > 240 && corner.blue() > 240, "pill corner must remain white at {scale}x: {corner:?}");
            let list = webcore::renderer::display_list_builder::build_display_list(&doc.root, 220.0, 80.0);
            assert!(center.red() > 240 && center.green() < 10, "pill interior must remain red at {scale}x, child={content}: {center:?}; commands={:?}", list.commands);
        }
    }
}

#[test]
fn huge_css_radius_renders_like_a_finite_pill() {
    let mut renderer = Renderer::new();
    let render = |renderer: &mut Renderer, radius| {
        let html = format!("<style>body{{margin:0;background:white}}div{{width:200px;height:60px;background:red;border-radius:{radius}}}</style><div></div>");
        let mut doc = renderer.load_html_vp(&html, 220.0, 80.0);
        let mut pixels = Pixmap::new(220, 80).unwrap();
        renderer.render(&mut doc, &mut pixels, 1.0);
        pixels
    };
    let finite = render(&mut renderer, "30px");
    let huge = render(&mut renderer, "calc(infinity * 1px)");
    assert!(finite.pixel(100, 30).unwrap().green() < 10);
    assert_eq!(finite.data(), huge.data());
}

#[test]
fn translated_huge_radius_replay_matches_finite_radius_at_retina_scale() {
    use webcore::renderer::display_list::{DisplayList, PaintCmd};
    use webcore::renderer::display_list_replay::replay;
    use webcore::types::{Color, Rect};
    for scale in [1.0, 2.0] {
        for clipped in [false, true] {
            let render = |radius| {
                let mut list = DisplayList::new();
                let rect = Rect::new(5.0, 7.0, 200.0, 60.0);
                if clipped {
                    list.push(PaintCmd::PushClip { rect, radius: [radius; 4], radius_y: [radius; 4] });
                }
                list.push(PaintCmd::FillRect { rect, color: Color::rgb(255, 0, 0), radius: [radius; 4], radius_y: [radius; 4] });
                if clipped { list.push(PaintCmd::PopClip); }
                let mut pixels = Pixmap::new((220.0 * scale) as u32, (80.0 * scale) as u32).unwrap();
                replay(&list, &mut pixels, scale);
                pixels
            };
            let expected = render(30.0);
            assert_eq!(expected.pixel((105.0 * scale) as u32, (37.0 * scale) as u32).unwrap().alpha(), 255);
            assert_eq!(render(f32::MAX).data(), expected.data(), "scale={scale} clipped={clipped}");
        }
    }
}

#[test]
fn nested_flex_column_respects_child_max_width_in_intrinsic_basis() {
    for (sizing, expected) in [("content-box", 458.0), ("border-box", 434.0)] {
        let mut renderer = Renderer::new();
        let html = format!("<style>body{{margin:0}}#row{{display:flex;width:986px;gap:40px}}#heading{{width:552px;min-width:0;font:48px Arial}}#column{{flex-shrink:0}}#battery{{width:100%;max-width:394px;margin-right:40px;box-sizing:{sizing};padding:10px;border:2px solid;font:18px monospace}}</style><div id=row><div id=heading>Forget the charger</div><div id=column><div id=battery>Long lasting battery delivers enough power for every day on the go</div></div></div>");
        let doc = renderer.load_html_vp(&html, 1100.0, 400.0);
        let column = doc.get_node(doc.get_element_by_id("column").unwrap()).unwrap();
        let heading = doc.get_node(doc.get_element_by_id("heading").unwrap()).unwrap();
        assert!((column.layout.content_rect.w - expected).abs() < 1.0,
            "{sizing} column must clamp its child's intrinsic contribution: {:?}", column.layout.content_rect);
        assert!(heading.layout.content_rect.w > 480.0,
            "heading must retain its available width: {:?}", heading.layout.content_rect);
    }
}
