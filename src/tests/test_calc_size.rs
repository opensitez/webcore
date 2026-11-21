//! `calc-size()` (css-values-5 §6.2). Expected sizes are the WPT
//! css-values/calc-size reftests' and Chrome 155's on the same markup.
use crate::layout::LayoutEngine;
use crate::types::*;
use crate::{Document, parse_html};

fn laid_out(body: &str) -> Document {
    let mut doc = parse_html(&format!("<!DOCTYPE html><style>body{{margin:0;font:16px/20px sans-serif}}</style>{body}"));
    LayoutEngine::new().layout(&mut doc, 800.0);
    doc
}

fn rect(doc: &Document, id: &str) -> Rect {
    doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().layout.border_rect
}

fn parse(value: &str) -> Option<String> {
    crate::css::value_parse::parse_calc_size(value)
        .map(|size| crate::html::serializer::serialize_length(&CssLength::CalcSize(Box::new(size))))
}

#[test]
fn parsing_keeps_keyword_bases_and_canonicalises_length_bases() {
    assert_eq!(parse("calc-size(auto, size + 10px)").as_deref(), Some("calc-size(auto, size + 10px)"));
    assert_eq!(parse("calc-size(min-content, size * 2)").as_deref(), Some("calc-size(min-content, 2 * size)"));
    // A length or nested basis serializes as written (WPT `calc-size-parsing`,
    // Chrome 155 in the specified and computed value alike)…
    assert_eq!(parse("calc-size(50px, size + 10px)").as_deref(), Some("calc-size(50px, size + 10px)"));
    assert_eq!(parse("calc-size(calc-size(any, 30px), size)").as_deref(), Some("calc-size(calc-size(any, 30px), size)"));
    assert_eq!(parse("calc-size(calc-size(fit-content, size + 1px), size * 2)").as_deref(),
        Some("calc-size(calc-size(fit-content, size + 1px), 2 * size)"));
    // …while layout reads the canonical form (§6.2.1): the basis substituted
    // for `size`, leaving a keyword or `any`.
    let canonical = crate::css::value_parse::parse_calc_size("calc-size(calc-size(fit-content, size + 1px), size * 2)").unwrap();
    assert_eq!(canonical.basis, CalcSizeBasis::FitContent);
    assert_eq!(crate::css::value_parse::parse_calc_size("calc-size(50px, size + 10px)").unwrap().basis, CalcSizeBasis::Any);
    // `size` is only a length when there is a basis to name.
    assert_eq!(parse("calc-size(any, size)"), None);
    assert_eq!(parse("calc-size(auto, 10)"), None);
    assert_eq!(parse("calc-size(none, size)"), None);
    assert_eq!(parse("calc-size(auto)"), None);
}

#[test]
fn sizing_properties_accept_calc_size_but_max_sizes_reject_an_auto_basis() {
    use crate::css::properties::PropertyId;
    let parse = crate::css::value_parse::parse_sizing_length;
    assert!(matches!(parse(PropertyId::Width, "calc-size(auto, size)"), Some(CssLength::CalcSize(_))));
    assert!(parse(PropertyId::MaxWidth, "calc-size(auto, size)").is_none());
    assert!(matches!(parse(PropertyId::MaxWidth, "calc-size(max-content, size)"), Some(CssLength::CalcSize(_))));
}

#[test]
fn auto_basis_adds_to_the_stretch_width_and_content_height() {
    let doc = laid_out("<div style='width:200px'><div id=a style='width:calc-size(auto, size - 50px);\
        height:calc-size(auto, size * 2)'><div style='height:30px'></div></div></div>");
    let a = rect(&doc, "a");
    assert_eq!((a.w, a.h), (150.0, 60.0));
}

#[test]
fn intrinsic_basis_sizes_from_the_content() {
    let doc = laid_out("<div id=a style='width:calc-size(max-content, size + 10px)'>\
        <span style='display:inline-block;width:40px'></span></div>");
    assert_eq!(rect(&doc, "a").w, 50.0);
}

#[test]
fn border_box_sizing_measures_size_in_the_border_box() {
    let doc = laid_out("<div style='width:200px'><div id=a style='box-sizing:border-box;padding:0 10px;\
        width:calc-size(auto, size / 2)'></div></div>");
    assert_eq!(rect(&doc, "a").w, 100.0);
}

#[test]
fn aspect_ratio_auto_height_is_the_basis() {
    // WPT calc-size-aspect-ratio-002: the ratio-transferred 50px plus 50px.
    let doc = laid_out("<div id=a style='aspect-ratio:2/1;width:100px;height:calc-size(auto, size + 50px)'></div>");
    assert_eq!(rect(&doc, "a").h, 100.0);
}

#[test]
fn intrinsic_contributions_pass_through_the_calculation() {
    // WPT calc-size-min-max-sizes-002: min-content 20+60, max-content 40+60,
    // so the fit-content parent in 200px is 100px wide.
    let doc = laid_out("<div style='width:200px'><div id=p style='width:fit-content'>\
        <div style='width:calc-size(auto, size + 60px)'><span style='display:inline-block;width:20px'></span>\
        <span style='display:inline-block;width:20px'></span></div></div></div>");
    assert_eq!(rect(&doc, "p").w, 100.0);
}

#[test]
fn calc_size_auto_height_is_not_auto_for_the_body_quirk() {
    // WPT calc-size-no-body-height-quirk-001 (quirks mode: no doctype).
    let mut doc = parse_html("<style>body{height:calc-size(auto, size);margin:0}</style><body id=b><div style='height:20px'></div>");
    LayoutEngine::new().layout(&mut doc, 800.0);
    assert_eq!(rect(&doc, "b").h, 20.0);
}

#[test]
fn flex_item_base_size_is_its_calculated_max_content() {
    // The flex base size of an `auto` basis is the item's max-content
    // contribution, which passes through the calculation: 40px + 10px.
    let doc = laid_out("<div style='display:flex;width:300px'><div id=a style='width:calc-size(auto, size + 10px)'>\
        <span style='display:inline-block;width:40px'></span></div></div>");
    assert_eq!(rect(&doc, "a").w, 50.0);
}

fn width_of(body: &str, id: &str) -> f32 { rect(&laid_out(body), id).w }
fn height_of(body: &str, id: &str) -> f32 { rect(&laid_out(body), id).h }

#[test]
fn flex_row_automatic_minimum_passes_through_the_calculation() {
    // WPT calc-size-flex-001/002/003/009: content 80 → 100; specified 60
    // caps it → 100; min(80, 50) * 2 → 100.
    let row = |item: &str, inner: f32| width_of(&format!("<div style='display:flex;width:0;height:100px'>\
        <div id=a style='{item}'><div style='width:{inner}px'></div></div></div>"), "a");
    assert_eq!(row("min-width:calc-size(auto, size + 20px)", 80.0), 100.0);
    assert_eq!(row("min-width:calc-size(auto, size + 40px);width:60px", 80.0), 100.0);
    assert_eq!(row("min-width:calc-size(auto, size + 40px);width:80px", 60.0), 100.0);
    // A scroll container's automatic minimum is 0, then 0 + 20px.
    assert_eq!(row("min-width:calc-size(auto, size + 20px);overflow:hidden", 80.0), 20.0);
}

#[test]
fn flex_column_automatic_minimum_passes_through_the_calculation() {
    // WPT calc-size-flex-004/005/006.
    let column = |item: &str, inner: f32| height_of(&format!("<div style='display:flex;flex-direction:column;\
        width:100px;height:0'><div id=a style='{item}'><div style='height:{inner}px'></div></div></div>"), "a");
    assert_eq!(column("min-height:calc-size(auto, size + 20px)", 80.0), 100.0);
    assert_eq!(column("min-height:calc-size(auto, size + 40px);height:60px", 80.0), 100.0);
    assert_eq!(column("min-height:calc-size(auto, size + 40px);height:80px", 60.0), 100.0);
}

#[test]
fn ratio_transferred_sizes_are_the_basis() {
    // WPT calc-size-aspect-ratio-001: 50px through the ratio, plus 50px.
    assert_eq!(width_of("<div id=a style='aspect-ratio:1/2;height:100px;width:calc-size(auto, size + 50px)'></div>", "a"),
        100.0);
    // WPT calc-size-aspect-ratio-003: the automatic minimum (150px of
    // content) through the calculation is 100px, over the 50px ratio height.
    assert_eq!(height_of("<div id=a style='aspect-ratio:2/1;width:100px;min-height:calc-size(auto, size - 50px)'>\
        <div style='height:150px'></div></div>", "a"), 100.0);
}

#[test]
fn flex_basis_calc_size_sizes_the_basis_keyword_then_calculates() {
    // WPT calc-size-flex-basis-on-row: content 600px at max-content, 400px
    // at min-content, in a 500px container.
    let row = |item: &str| width_of(&format!("<div style='display:flex;width:500px'>\
        <div id=a style='flex:none;{item}'><div style='display:flex;flex-wrap:wrap'>\
        <div style='width:200px;flex:none'></div><div style='width:400px;flex:none'></div></div></div></div>"), "a");
    assert_eq!(row("width:125px;flex-basis:calc-size(auto, size)"), 125.0);
    assert_eq!(row("width:125px;flex-basis:calc-size(auto, size * 1.6 + 23px)"), 223.0);
    assert_eq!(row("flex-basis:calc-size(auto, size * 2)"), 1200.0);
    assert_eq!(row("flex-basis:calc-size(auto, size + 14px);width:calc-size(auto, size * 1.5)"), 914.0);
    assert_eq!(row("flex-basis:calc-size(content, size * 1.5 + 4px);width:321px"), 904.0);
    assert_eq!(row("width:125px;flex-basis:calc-size(stretch, size / 2 - 10%)"), 200.0);
    assert_eq!(row("width:125px;flex-basis:calc-size(any, 31%)"), 155.0);
    assert_eq!(row("width:125px;flex-basis:calc-size(max-content, size * 1.2)"), 720.0);
    assert_eq!(row("flex-basis:calc-size(auto, size + 4px);width:calc-size(fit-content, size + 12px)"), 516.0);
}

#[test]
fn content_basis_is_flex_basis_only() {
    use crate::css::properties::PropertyId;
    assert!(crate::css::value_parse::parse_sizing_length(PropertyId::Width, "calc-size(content, size)").is_none());
    assert!(crate::css::parser::declaration_is_valid("flex-basis", "calc-size(content, size)"));
    assert!(!crate::css::parser::declaration_is_valid("width", "calc-size(content, size)"));
}

#[test]
fn positioned_auto_basis_is_the_shrink_to_fit_or_stretched_width() {
    let body = |style: &str| format!("<div style='position:relative;width:300px;height:100px'>\
        <div id=a style='position:absolute;{style}'><span style='display:inline-block;width:40px'></span></div></div>");
    assert_eq!(width_of(&body("width:calc-size(auto, size + 10px)"), "a"), 50.0);
    assert_eq!(width_of(&body("left:0;right:0;width:calc-size(auto, size / 2)"), "a"), 150.0);
    assert_eq!(height_of(&body("top:0;bottom:0;height:calc-size(auto, size / 2)"), "a"), 50.0);
}

#[test]
fn grid_item_auto_basis_is_the_stretched_size() {
    let doc = laid_out("<div style='display:grid;width:300px;height:100px'>\
        <div id=a style='width:calc-size(auto, size / 2);height:calc-size(auto, size - 20px)'></div></div>");
    let a = rect(&doc, "a");
    assert_eq!((a.w, a.h), (150.0, 80.0));
}

#[test]
fn inline_content_blocks_take_the_hooks_too() {
    let doc = laid_out("<div style='width:200px'><div id=a style='width:calc-size(auto, size - 50px);\
        height:calc-size(auto, size * 2)'>text</div></div>");
    let a = rect(&doc, "a");
    assert_eq!((a.w, a.h), (150.0, 40.0));
}

#[test]
fn flex_column_container_calculates_its_main_size_after_line_collection() {
    // WPT calc-size-flex-008: one line (the main size is indefinite while
    // collecting), then min(120px, 100px) and the items shrink to 50px each.
    let doc = laid_out("<div id=f style='display:flex;flex-direction:column;flex-wrap:wrap;width:100px;\
        height:calc-size(auto, min(size, 100px))'><div id=a style='width:100px;height:60px'></div>\
        <div style='width:100px;height:60px'></div></div>");
    assert_eq!(rect(&doc, "f").h, 100.0);
    assert_eq!(rect(&doc, "a").h, 50.0);
}

#[test]
fn flex_and_grid_containers_take_their_auto_sizes_through_the_calculation() {
    let doc = laid_out("<div style='width:300px'>\
        <div id=f style='display:flex;width:calc-size(auto, size / 2);height:calc-size(auto, size + 10px)'>\
        <div style='height:20px;width:10px'></div></div>\
        <div id=g style='display:grid;width:calc-size(auto, size - 100px);height:calc-size(auto, size * 2)'>\
        <div style='height:20px'></div></div></div>");
    let (f, g) = (rect(&doc, "f"), rect(&doc, "g"));
    assert_eq!((f.w, f.h), (150.0, 30.0));
    assert_eq!((g.w, g.h), (200.0, 40.0));
}

#[test]
fn table_auto_basis_is_its_shrink_to_fit_width_and_a_cell_feeds_its_column() {
    // The table box takes the calculation (40px + 50px). A cell's width is
    // an input to its column (css-tables-3 §3.9.2): `size` is its 40px
    // max-content width, so the column, the cell and the table are 90px.
    // Chrome 155 ignores calc-size() on cells (40px); this follows the spec.
    let doc = laid_out("<table id=t style='border-spacing:0;width:calc-size(auto, size + 50px)'><tr>\
        <td style='padding:0'><div style='width:40px'></div></td></tr></table>\
        <table id=u style='border-spacing:0'><tr><td id=c style='padding:0;width:calc-size(auto, size + 50px)'>\
        <div style='width:40px'></div></td></tr></table>");
    assert_eq!(rect(&doc, "t").w, 90.0);
    assert_eq!(rect(&doc, "c").w, 90.0);
    assert_eq!(rect(&doc, "u").w, 90.0);
}

#[test]
fn a_cell_calc_size_width_feeds_its_column_max_content() {
    // css-tables-3 §3.9.2: the cell's width is a column input; its used
    // width is the column's. Content max-content 40px, plus 20px: the cell's
    // max-content contribution passes through the calculation like every
    // intrinsic contribution (top of `max_content_width_inner`).
    let doc = laid_out("<table id=t style='border-spacing:0'><tr>\
        <td id=c style='padding:0;width:calc-size(max-content, size + 20px)'>\
        <div style='width:40px'></div></td></tr></table>");
    assert_eq!(rect(&doc, "c").w, 60.0);
    assert_eq!(rect(&doc, "t").w, 60.0);
}

#[test]
fn ratio_automatic_minimum_width_passes_through_the_calculation() {
    // css-sizing-4 §5.1: the 50px ratio width has a 150px automatic minimum
    // (min-content); WPT calc-size-aspect-ratio-004 takes it through the
    // calculation to 100px. A scroll container has none.
    let ratio = |extra: &str| width_of(&format!("<div id=a style='aspect-ratio:1/2;height:100px;{extra}'>\
        <div style='width:150px'></div></div>"), "a");
    assert_eq!(ratio(""), 150.0);
    assert_eq!(ratio("min-width:calc-size(auto, size - 50px)"), 100.0);
    assert_eq!(ratio("overflow:hidden"), 50.0);
    assert_eq!(ratio("max-width:120px"), 120.0);
    // WPT calc-size-aspect-ratio-005: the contribution to a fit-content
    // parent takes the same minimum.
    let parent = |extra: &str| width_of(&format!("<div id=p style='width:fit-content'>\
        <div style='aspect-ratio:1/2;height:100px;{extra}'><div style='width:150px'></div></div></div>"), "p");
    assert_eq!(parent("min-width:calc-size(auto, size - 50px)"), 100.0);
    assert_eq!(parent(""), 150.0);
    assert_eq!(parent("overflow:hidden"), 50.0);
    // The content is measured at the box's height: a `height:100%` canvas
    // is 100px wide, so the minimum stays 100px (WPT css-sizing
    // intrinsic-percent-replaced-027).
    assert_eq!(width_of("<div style='display:flex;width:100px;height:100px'>\
        <div id=a style='aspect-ratio:1/1;height:100%'>\
        <canvas width=200 height=200 style='height:100%;display:block'></canvas></div></div>", "a"), 100.0);
}

/// css-sizing-4 §3.1: `max-height: stretch` is the containing block's block
/// size less the box's margins, borders and padding, and `none` when that
/// size is indefinite; it was resolved as a length of 0 (WPT css-multicol
/// `max-height-stretch-relayout`).
#[test]
fn max_height_stretch_fills_a_definite_containing_block_and_is_none_otherwise() {
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base("<!doctype html><body style=margin:0>\
        <div style='height:200px'><div id=a style='max-height:stretch;margin:10px;border:5px solid;padding:5px'>\
        <div style='height:500px'></div></div></div>\
        <div><div id=b style='max-height:stretch'><div style='height:300px'></div></div></div>", "", 800.0, 600.0);
    let height = |id: &str| doc.get_client_rects(doc.get_element_by_id(id).unwrap())[0].h;
    // 200 - 2*10 margins = 180 border box.
    assert_eq!(height("a"), 180.0);
    assert_eq!(height("b"), 300.0);
}
