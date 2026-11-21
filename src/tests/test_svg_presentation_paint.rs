use crate::{Renderer, types::{Color, SPECIFIED_SVG_FILL, SPECIFIED_SVG_STROKE}};
use tiny_skia::Pixmap;

fn pixel(pixels: &Pixmap, x: u32, y: u32) -> [u8; 4] {
    let color = pixels.pixel(x, y).unwrap();
    [color.red(), color.green(), color.blue(), color.alpha()]
}

#[test]
fn svg_presentation_paint_none_beats_inheritance_but_not_authored_css() {
    for (attribute, css, expected) in [
        ("none", "", [255, 255, 255, 255]),
        ("var(--paint)", "svg{--paint:none}", [255, 255, 255, 255]),
        ("none", "#empty{fill:rgb(10,120,30)}", [10, 120, 30, 255]),
        ("none", "@layer theme{#empty{fill:rgb(10,120,30)}}", [10, 120, 30, 255]),
        ("inherit", "", [68, 71, 70, 255]),
    ] {
        let source = format!("<!doctype html><style>body{{margin:0;background:white}}svg{{fill:rgb(68,71,70)}}{css}</style>\
            <svg width=24 height=24 viewBox='0 0 24 24'>\
            <path d='M2 2h6v6H2z'/><path id=empty d='M0 0h24v24H0z' fill='{attribute}'/></svg>");
        for scale in [1.0, 2.0] {
            let mut renderer = Renderer::new();
            let mut document = renderer.load_html_vp(&source, 40.0, 40.0);
            let id = document.get_element_by_id("empty").unwrap();
            if attribute != "inherit" {
                assert_ne!(document.get_node(id).unwrap().style.rare().specified_svg_paint_props & SPECIFIED_SVG_FILL, 0);
            }
            let mut pixels = Pixmap::new((40.0 * scale) as u32, (40.0 * scale) as u32).unwrap();
            renderer.render(&mut document, &mut pixels, scale);
            assert_eq!(pixel(&pixels, (16.0 * scale) as u32, (16.0 * scale) as u32), expected,
                "fill={attribute}, CSS={css}, DPR={scale}");
            if expected == [255; 4] {
                assert_eq!(pixel(&pixels, (4.0 * scale) as u32, (4.0 * scale) as u32), [68, 71, 70, 255]);
            }
        }
    }
}

#[test]
fn svg_presentation_paint_attribute_updates_repaint_retained_svg() {
    let source = "<!doctype html><style>body{margin:0;background:white}svg{fill:rgb(68,71,70)}.override{fill:rgb(10,120,30)}</style>\
        <svg width=24 height=24><path id=paint d='M0 0h24v24H0z' fill=none/></svg>";
    let mut renderer = Renderer::new();
    let mut document = renderer.load_html_vp(source, 40.0, 40.0);
    let id = document.get_element_by_id("paint").unwrap();
    let mut pixels = Pixmap::new(40, 40).unwrap();
    for (attribute, value, expected) in [
        ("fill", "none", [255; 4]),
        ("fill", "rgb(200,30,40)", [200, 30, 40, 255]),
        ("class", "override", [10, 120, 30, 255]),
        ("fill", "none", [10, 120, 30, 255]),
        ("class", "", [255; 4]),
    ] {
        document.set_attribute(id, attribute, value);
        renderer.layout_engine().layout(&mut document, 40.0);
        renderer.render(&mut document, &mut pixels, 1.0);
        assert_eq!(pixel(&pixels, 16, 16), expected, "{attribute}={value}");
    }
}

#[test]
fn svg_presentation_paint_stroke_none_and_foreign_html_keep_their_own_scope() {
    let source = "<!doctype html><style>body{margin:0;background:white}svg{fill:none;stroke:red;stroke-width:4px}</style>\
        <svg width=40 height=40><rect id=empty x=4 y=4 width=24 height=24 stroke=none/>\
        <foreignObject x=0 y=0 width=1 height=1><div id=html fill=blue stroke=blue></div></foreignObject></svg>";
    let mut renderer = Renderer::new();
    let mut document = renderer.load_html_vp(source, 40.0, 40.0);
    let empty = document.get_node(document.get_element_by_id("empty").unwrap()).unwrap();
    assert!(empty.style.svg_stroke.is_none());
    assert_ne!(empty.style.rare().specified_svg_paint_props & SPECIFIED_SVG_STROKE, 0);
    let html = document.get_node(document.get_element_by_id("html").unwrap()).unwrap();
    assert_eq!(html.style.rare().specified_svg_paint_props & (SPECIFIED_SVG_FILL | SPECIFIED_SVG_STROKE), 0);
    assert_ne!(html.style.svg_fill, Some(Color::rgb(0, 0, 255)));
    let mut pixels = Pixmap::new(40, 40).unwrap();
    renderer.render(&mut document, &mut pixels, 1.0);
    assert_eq!(pixel(&pixels, 4, 12), [255; 4], "local stroke=none must suppress inherited stroke paint");
}

#[test]
fn svg_presentation_paint_opacity_attributes_apply_to_computed_paint() {
    for (svg, css) in [
        ("<rect x=8 y=8 width=24 height=24 fill=none stroke=currentColor stroke-width=8 stroke-opacity=0.25 />", ""),
        ("<rect x=8 y=8 width=24 height=24 fill=none stroke=black stroke-width=8 class=faint />", ".faint{stroke-opacity:.25}"),
        ("<g stroke-opacity=0.25><rect x=8 y=8 width=24 height=24 fill=none stroke=black stroke-width=8 /></g>", ""),
        ("<g stroke=black><rect x=8 y=8 width=24 height=24 fill=none stroke-width=8 stroke-opacity=0.25 /></g>", ""),
        ("<rect x=4 y=4 width=32 height=32 fill=black fill-opacity=0.25 />", ""),
    ] {
        let source = format!("<!doctype html><style>body{{margin:0;background:white;color:black}}{css}</style>\
            <svg width=40 height=40>{svg}</svg>");
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp(&source, 40.0, 40.0);
        let mut pixels = Pixmap::new(40, 40).unwrap();
        renderer.render(&mut document, &mut pixels, 1.0);
        let [r, g, b, a] = pixel(&pixels, 8, 20);
        assert!([r, g, b].iter().all(|channel| channel.abs_diff(191) <= 1) && a == 255,
            "{svg} {css}: a quarter-opaque black paint over white, got {:?}", [r, g, b, a]);
    }
}
