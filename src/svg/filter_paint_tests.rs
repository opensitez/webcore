//! Filter Effects 1 regressions through the SVG rasterizer: lighting,
//! turbulence, CSS filter functions on SVG elements, hidden and empty
//! filtered elements, container regions, `feImage` element references,
//! per-axis blur and bounding-box offsets.

use super::paint::rasterize_svg_to_rgba;

fn rgba(data: &[u8], width: usize, x: usize, y: usize) -> (u8, u8, u8, u8) {
    let i = (y * width + x) * 4;
    (data[i], data[i + 1], data[i + 2], data[i + 3])
}

fn render(svg: &str) -> Vec<u8> {
    rasterize_svg_to_rgba(svg, 40, 40).expect("rasterizes")
}

fn near(actual: (u8, u8, u8, u8), expected: (u8, u8, u8, u8)) -> bool {
    let close = |a: u8, b: u8| (a as i32 - b as i32).abs() <= 3;
    close(actual.0, expected.0) && close(actual.1, expected.1) && close(actual.2, expected.2)
        && close(actual.3, expected.3)
}

#[test]
fn svg_filter_diffuse_lighting_overhead_light_is_the_lighting_color() {
    let data = render(r##"<svg width="40" height="40">
        <filter id="f" color-interpolation-filters="sRGB" filterUnits="userSpaceOnUse" x="0" y="0" width="40" height="40">
          <feFlood/>
          <feDiffuseLighting lighting-color="rgb(0%, 100%, 50%)"><feDistantLight elevation="90"/></feDiffuseLighting>
        </filter>
        <rect width="40" height="40" fill="red" filter="url(#f)"/></svg>"##);
    assert!(near(rgba(&data, 40, 20, 20), (0, 255, 128, 255)), "{:?}", rgba(&data, 40, 20, 20));
}

#[test]
fn svg_filter_lighting_without_a_light_source_is_transparent() {
    let data = render(r##"<svg width="40" height="40">
        <filter id="f" x="0" y="0" width="1" height="1"><feSpecularLighting lighting-color="blue"/></filter>
        <rect width="40" height="40" fill="red" filter="url(#f)"/></svg>"##);
    assert_eq!(rgba(&data, 40, 20, 20).3, 0);
}

#[test]
fn svg_filter_currentcolor_lighting_taints_a_displacement_map() {
    // A tainted map is not used: the input passes through unchanged.
    let data = render(r##"<svg width="40" height="40">
        <filter id="f" color-interpolation-filters="sRGB" filterUnits="userSpaceOnUse" x="0" y="0" width="40" height="40">
          <feFlood/>
          <feDiffuseLighting lighting-color="currentcolor" style="color: rgb(0%, 100%, 50%)"><feDistantLight elevation="90"/></feDiffuseLighting>
          <feDisplacementMap in="SourceGraphic" xChannelSelector="G" yChannelSelector="B" scale="40"/>
        </filter>
        <rect width="20" height="40" fill="lime"/>
        <rect x="20" width="20" height="40" fill="blue" filter="url(#f)"/></svg>"##);
    assert!(near(rgba(&data, 40, 30, 20), (0, 0, 255, 255)), "{:?}", rgba(&data, 40, 30, 20));
}

#[test]
fn svg_filter_turbulence_paints_noise_and_rejects_negative_frequencies() {
    let noise = render(r##"<svg width="40" height="40">
        <filter id="f" x="0" y="0" width="1" height="1"><feTurbulence baseFrequency="0.1" numOctaves="2"/></filter>
        <rect width="40" height="40" fill="red" filter="url(#f)"/></svg>"##);
    let colours: std::collections::HashSet<_> = (0..40).map(|x| rgba(&noise, 40, x, 20)).collect();
    assert!(colours.len() > 4);
    assert!(colours.iter().all(|c| !(c.0 == 255 && c.1 == 0 && c.2 == 0)));
    // A negative frequency falls back to 0: zero noise, so turbulence is
    // transparent and fractal noise is 50% grey at 50% alpha.
    let invalid = render(r##"<svg width="40" height="40">
        <filter id="f" x="0" y="0" width="1" height="1"><feTurbulence baseFrequency="-1 1"/></filter>
        <rect width="40" height="40" fill="red" filter="url(#f)"/></svg>"##);
    assert_eq!(rgba(&invalid, 40, 20, 20).3, 0);
    let fractal = render(r##"<svg width="40" height="40">
        <filter id="f" x="0" y="0" width="1" height="1" color-interpolation-filters="sRGB"><feTurbulence type="fractalNoise" baseFrequency="1 -1"/></filter>
        <rect width="40" height="40" fill="red" filter="url(#f)"/></svg>"##);
    let px = rgba(&fractal, 40, 20, 20);
    assert!((px.3 as i32 - 128).abs() <= 1 && (px.0 as i32 - 64).abs() <= 2, "{px:?}");
}

#[test]
fn svg_filter_functions_apply_to_svg_elements_in_order() {
    let data = render(r##"<svg width="40" height="40">
        <rect width="20" height="40" fill="green" filter="drop-shadow(20px 0 green)"/></svg>"##);
    assert!(near(rgba(&data, 40, 30, 20), (0, 128, 0, 255)), "{:?}", rgba(&data, 40, 30, 20));
    let inverted = render(r##"<svg width="40" height="40">
        <rect width="40" height="40" fill="black" filter="invert(1) opacity(0.5)"/></svg>"##);
    let px = rgba(&inverted, 40, 20, 20);
    // Premultiplied white at half alpha.
    assert!((px.0 as i32 - px.3 as i32).abs() <= 2 && (px.3 as i32 - 128).abs() <= 2, "{px:?}");
    // A `url()` naming no filter drops the whole chain.
    let missing = render(r##"<svg width="40" height="40">
        <rect width="40" height="40" fill="black" filter="url(#none) invert(1)"/></svg>"##);
    assert!(near(rgba(&missing, 40, 20, 20), (0, 0, 0, 255)));
}

#[test]
fn svg_filter_runs_on_hidden_elements_but_not_empty_shapes() {
    let hidden = render(r##"<svg width="40" height="40">
        <filter id="f" x="0" y="0" width="1" height="1"><feFlood flood-color="green"/></filter>
        <rect width="40" height="40" fill="red" visibility="hidden" filter="url(#f)"/></svg>"##);
    assert!(near(rgba(&hidden, 40, 20, 20), (0, 128, 0, 255)));
    let empty = render(r##"<svg width="40" height="40">
        <filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="40" height="40"><feFlood flood-color="red"/></filter>
        <rect width="0" height="0" filter="url(#f)"/><path d="" filter="url(#f)"/><circle r="0" filter="url(#f)"/></svg>"##);
    assert_eq!(rgba(&empty, 40, 20, 20).3, 0);
}

#[test]
fn svg_filter_on_a_group_uses_the_union_of_its_children_as_bounding_box() {
    let data = render(r##"<svg width="40" height="40">
        <filter id="f" x="0" y="0" width="1" height="1"><feFlood flood-color="green"/></filter>
        <g filter="url(#f)"><rect x="10" y="10" width="10" height="10"/><rect x="25" y="25" width="5" height="5"/></g></svg>"##);
    assert!(near(rgba(&data, 40, 22, 22), (0, 128, 0, 255)));
    assert_eq!(rgba(&data, 40, 5, 5).3, 0);
    assert_eq!(rgba(&data, 40, 35, 35).3, 0);
}

#[test]
fn svg_feimage_renders_a_referenced_element() {
    let data = render(r##"<svg width="40" height="40">
        <defs><g id="img"><mask/><rect width="40" height="40" fill="green"/></g>
        <filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="40" height="40"><feImage href="#img"/></filter></defs>
        <rect width="40" height="40" fill="red" filter="url(#f)"/></svg>"##);
    assert!(near(rgba(&data, 40, 20, 20), (0, 128, 0, 255)), "{:?}", rgba(&data, 40, 20, 20));
    // A text-content child does not render on its own.
    let tspan = render(r##"<svg width="40" height="40">
        <filter id="f" x="0" y="0" width="1" height="1"><feImage href="#t"/></filter>
        <text><tspan id="t" x="0" y="20" font-size="30">W</tspan></text>
        <rect y="25" width="40" height="15" fill="red" filter="url(#f)"/></svg>"##);
    assert_eq!(rgba(&tspan, 40, 20, 30).3, 0);
}

#[test]
fn svg_gaussian_blur_with_one_zero_axis_blurs_only_the_other() {
    let data = render(r##"<svg width="40" height="40">
        <filter id="f" x="-50%" y="-50%" width="200%" height="200%"><feGaussianBlur stdDeviation="0 3"/></filter>
        <rect x="10" y="10" width="20" height="20" fill="green" filter="url(#f)"/></svg>"##);
    assert_eq!(rgba(&data, 40, 8, 20).3, 0, "no horizontal spread");
    assert!(rgba(&data, 40, 20, 8).3 > 0, "vertical spread");
}

#[test]
fn svg_offset_numbers_are_bounding_box_fractions_under_object_bounding_box() {
    let data = render(r##"<svg width="40" height="40">
        <filter id="f" primitiveUnits="objectBoundingBox" x="0" y="0" width="2" height="2"><feOffset dx="0.5" dy="0"/></filter>
        <rect width="20" height="20" fill="green" filter="url(#f)"/></svg>"##);
    assert_eq!(rgba(&data, 40, 5, 5).3, 0);
    assert!(near(rgba(&data, 40, 15, 5), (0, 128, 0, 255)));
}

#[test]
fn svg_convolve_matrix_bias_adds_to_premultiplied_channels() {
    // Filter Effects 1 feConvolveMatrix with preserveAlpha="false": every
    // channel convolves premultiplied and the bias adds after the divisor,
    // so transparent input with bias .5 is half-transparent white (Chrome;
    // WPT `feconvolve-region-001`), not half-transparent grey.
    let data = render(r##"<svg width="40" height="40">
        <filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="40" height="40" color-interpolation-filters="sRGB">
          <feConvolveMatrix kernelMatrix="1 1 1 1 1 1 1 1 1" bias="0.5" preserveAlpha="false"/></filter>
        <rect x="20" y="0" width="20" height="40" fill="blue" filter="url(#f)"/></svg>"##);
    let outside = rgba(&data, 40, 5, 20);
    assert!((outside.3 as i32 - 128).abs() <= 2 && (outside.0 as i32 - outside.3 as i32).abs() <= 2, "{outside:?}");
    // Inside the rect: blue plus the bias, clamped to opaque alpha.
    assert!(near(rgba(&data, 40, 30, 20), (128, 128, 255, 255)), "{:?}", rgba(&data, 40, 30, 20));
}

/// Filter Effects 1 §feImage with SVG 2 §image sizing (WPT filter-effects
/// `svg-feimage-003`, `-005`): an SVG image without natural dimensions takes
/// the primitive subregion as its viewport, and the `feImage`'s
/// `preserveAspectRatio` replaces the image root's.
#[test]
fn svg_feimage_lays_out_sizeless_svg_images_in_the_subregion() {
    // A 40x40 subregion: the image's lower half (y=20, 20 tall) lands there,
    // not stretched from a 300x150 default raster.
    let data = render(r##"<svg width="40" height="40">
        <filter id="f" x="0" y="0" width="1" height="1"><feImage preserveAspectRatio="none"
        href="data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg'%3E%3Crect y='20' width='40' height='20' fill='green'/%3E%3C/svg%3E"/></filter>
        <rect width="40" height="40" fill="red" filter="url(#f)"/></svg>"##);
    assert_eq!(rgba(&data, 40, 20, 10).3, 0, "{:?}", rgba(&data, 40, 20, 10));
    assert!(near(rgba(&data, 40, 20, 30), (0, 128, 0, 255)), "{:?}", rgba(&data, 40, 20, 30));
    // A square viewBox stretched over a 20x40 subregion with `none`.
    let stretched = render(r##"<svg width="40" height="40">
        <filter id="f" primitiveUnits="objectBoundingBox" x="0" y="0" width="1" height="1"><feImage x="0" y="0"
        width=".5" height="1" preserveAspectRatio="none" href="data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 1 1'%3E%3Crect width='1' height='1' fill='green'/%3E%3C/svg%3E"/></filter>
        <rect width="40" height="40" fill="red" filter="url(#f)"/></svg>"##);
    assert!(near(rgba(&stretched, 40, 10, 2), (0, 128, 0, 255)), "{:?}", rgba(&stretched, 40, 10, 2));
    assert!(near(rgba(&stretched, 40, 10, 38), (0, 128, 0, 255)));
    assert_eq!(rgba(&stretched, 40, 30, 20).3, 0);
}
