//! An outer `<svg>`'s `width`/`height` attributes are presentation attributes
//! for the CSS properties (SVG 2 §8.2), so font- and viewport-relative
//! lengths apply. react.dev's `<svg width="1em" height="1em" viewBox="0 0 20
//! 20">` search icon was a ratio-only svg filling the line (584px over the
//! header). Expected values: Chrome 157 (sitesr2/chr_svgem.html), 1280px
//! viewport, 16px font.

use super::harness::*;

fn size(doc: &crate::Document, id: &str) -> (f32, f32) {
    let node = find_box(&doc.root, &|node: &crate::WebCore| node.attributes.get("id").map(String::as_str) == Some(id))
        .unwrap_or_else(|| panic!("#{id}"));
    (node.layout.border_rect.w, node.layout.border_rect.h)
}

#[test]
fn svg_width_height_attributes_take_css_lengths() {
    let doc = parse_and_layout("<!doctype html><body style='margin:0'>\
        <div style='display:flex;width:600px'><button type=button style='display:flex;align-items:center;width:100%;height:40px;font-size:16px'>\
        <svg id=icon width='1em' height='1em' viewBox='0 0 20 20' style='flex-shrink:0'></svg>Search</button></div>\
        <svg id=em width='1em' height='1em' viewBox='0 0 20 20'></svg>\
        <svg id=rem width='2rem' height='10' viewBox='0 0 20 20'></svg>\
        <svg id=vw width='5vw' height='calc(1em + 4px)'></svg>\
        <svg id=px width='12' height='7px'></svg>", 1280.0);
    let near = |(w, h): (f32, f32), (ew, eh): (f32, f32), id: &str| assert!(
        (w - ew).abs() < 0.5 && (h - eh).abs() < 0.5, "#{id}: {w}x{h}, Chrome {ew}x{eh}");
    near(size(&doc, "icon"), (16.0, 16.0), "icon");
    near(size(&doc, "em"), (16.0, 16.0), "em");
    near(size(&doc, "rem"), (32.0, 10.0), "rem");
    near(size(&doc, "vw"), (64.0, 20.0), "vw");
    near(size(&doc, "px"), (12.0, 7.0), "px");
}

#[test]
fn svg_dimension_hint_maps_numbers_to_px_and_rejects_negatives() {
    use crate::html::svg_dimension_hint;
    assert_eq!(svg_dimension_hint("svg", "10").as_deref(), Some("10px"));
    assert_eq!(svg_dimension_hint("svg", "1em").as_deref(), Some("1em"));
    assert_eq!(svg_dimension_hint("svg", "calc(1em + 4px)").as_deref(), Some("calc(1em + 4px)"));
    assert_eq!(svg_dimension_hint("svg", "-5em"), None);
    assert_eq!(svg_dimension_hint("svg", "-5px"), None);
    assert_eq!(svg_dimension_hint("svg", "-5"), None);
    assert_eq!(svg_dimension_hint("svg", "auto"), None);
    assert_eq!(svg_dimension_hint("svg", "min-content"), None);
    assert_eq!(svg_dimension_hint("svg", "1emx"), None);
    assert_eq!(svg_dimension_hint("svg", ""), None);
    assert_eq!(svg_dimension_hint("img", "1em"), None);
}
