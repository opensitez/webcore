use webcore::{LayoutEngine, load_html};
use webcore::types::CssLength;

fn font_px(doc: &webcore::Document, id: &str) -> f32 {
    let node = doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap();
    match node.style.font.font_size {
        CssLength::Px(value) => value,
        ref other => panic!("expected computed font pixels, got {other:?}"),
    }
}

#[test]
fn amazon_heading_uses_card_query_width_without_container_rule() {
    let doc = load_html(
        "<style>body{margin:0}#card{container-type:inline-size;width:300px}\
         h2{font-size:11.8cqi}</style><div id=card><h2 id=heading>Shop</h2></div>",
        1600.0,
    );
    assert!((font_px(&doc, "heading") - 35.4).abs() < 0.01);
}

#[test]
fn query_font_inherits_computed_pixels_and_relative_children() {
    let doc = load_html(
        "<style>#card{container-type:inline-size;width:300px}\
         #heading{font-size:10cqi}#child{font-size:2em}</style>\
         <div id=card><div id=heading>Shop<span id=inherited>Start</span>\
         <span id=child>Toys for</span></div></div>",
        1600.0,
    );
    assert!((font_px(&doc, "heading") - 30.0).abs() < 0.01);
    assert!((font_px(&doc, "inherited") - 30.0).abs() < 0.01);
    assert!((font_px(&doc, "child") - 60.0).abs() < 0.01);
}

#[test]
fn query_font_tracks_resized_container() {
    let mut doc = load_html(
        "<style>body{margin:0}#card{container-type:inline-size;width:50%}\
         h2{font-size:10cqi}</style><div id=card><h2 id=heading>Shop</h2></div>",
        600.0,
    );
    assert!((font_px(&doc, "heading") - 30.0).abs() < 0.01);
    LayoutEngine::new().layout(&mut doc, 1200.0);
    assert!((font_px(&doc, "heading") - 60.0).abs() < 0.01);
}
