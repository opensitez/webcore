use webcore::svg::rasterize_svg_to_rgba;

fn pixel(data: &[u8], width: usize, x: usize, y: usize) -> [u8; 4] {
    let offset = (y * width + x) * 4;
    data[offset..offset + 4].try_into().unwrap()
}

#[test]
fn class_styled_gradient_fills_sap_like_open_polyline() {
    let data = rasterize_svg_to_rgba(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 32">
            <defs>
                <style>.logo-background { fill:url(#blue); fill-rule:evenodd }</style>
                <linearGradient id="blue" x1="0" y1="0" x2="0" y2="32" gradientUnits="userSpaceOnUse">
                    <stop offset="0" stop-color="#00b8f1"/>
                    <stop offset="1" stop-color="#1e5fbb"/>
                </linearGradient>
            </defs>
            <polyline class="logo-background" points="2,30 32,30 62,2 2,2"/>
        </svg>"##,
        64,
        32,
    ).unwrap();
    let top = pixel(&data, 64, 8, 6);
    let bottom = pixel(&data, 64, 8, 26);
    assert!(top[3] > 240 && bottom[3] > 240,
        "polyline interior must be filled: top={top:?}, bottom={bottom:?}");
    assert!(top[2] > 180 && bottom[2] > 150 && top[1] > bottom[1] + 30,
        "class-styled gradient must vary vertically: top={top:?}, bottom={bottom:?}");
    assert_eq!(pixel(&data, 64, 60, 28)[3], 0,
        "the logo's sloping boundary must leave the exterior transparent");
}

#[test]
fn polyline_stroke_does_not_close_its_final_edge() {
    let data = rasterize_svg_to_rgba(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32">
            <polyline points="4,4 28,4 28,28" fill="none" stroke="red" stroke-width="2"/>
        </svg>"#,
        32,
        32,
    ).unwrap();
    for (x, y) in [(16, 4), (28, 16)] {
        let actual = pixel(&data, 32, x, y);
        assert!(actual[0] > 240 && actual[3] > 240,
            "authored stroke segment must paint at {x},{y}: {actual:?}");
    }
    assert_eq!(pixel(&data, 32, 16, 16)[3], 0,
        "no stroke may join the last point back to the first");
}
