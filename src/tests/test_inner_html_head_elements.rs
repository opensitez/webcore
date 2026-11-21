//! HTML §13.4 fragment parsing: `innerHTML` keeps `<meta>`/`<style>` in place
//! (the document parser would hoist them into the head), and an inserted
//! `<meta>` runs its pragma (HTML §4.2.5.3). Chrome 155 agrees: childNodes
//! `META,STYLE,SPAN`, `:lang(fr)` matches, and the inserted style applies.

#[test]
fn inner_html_keeps_head_elements_in_place_and_runs_meta_pragmas() {
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html("<!doctype html><style>p:lang(fr){color:rgb(1,2,3)}</style>\
        <div id=d></div><p id=p>x</p>", 400.0);
    let d = doc.get_element_by_id("d").unwrap();
    let p = doc.get_element_by_id("p").unwrap();
    assert_eq!(doc.computed_style_property(p, "color"), "rgb(0, 0, 0)");
    doc.set_inner_html(d, "<meta http-equiv=content-language content=fr>\
        <style>#s{color:rgb(9,9,9)}</style><span id=s>t</span>");
    let names: Vec<String> = doc.child_nodes(d).into_iter().map(|child| doc.node_name(child)).collect();
    assert_eq!(names, ["META", "STYLE", "SPAN"]);
    assert_eq!(doc.computed_style_property(p, "color"), "rgb(1, 2, 3)", "the inserted pragma sets the default language");
    let style = doc.child_nodes(d)[1];
    assert!(doc.is_connected(style));
    assert_eq!(doc.text_content(style), "#s{color:rgb(9,9,9)}");
    assert!(doc.stylesheet.rules.iter().any(|rule| rule.declarations.get("color").is_some_and(|v| v.contains("9,9,9"))),
        "the inserted sheet joins the document's rules");
    let s = doc.get_element_by_id("s").unwrap();
    assert_eq!(doc.computed_style_property(s, "color"), "rgb(9, 9, 9)", "the inserted style sheet applies");
}
