//! HTML §15.3.8: the `type` attribute of `ol`, `ul` and `li` maps to
//! `list-style-type` (case-sensitively for `a`/`A`/`i`/`I`), below author
//! rules; redefined counter styles then apply (WPT
//! `css-counter-styles/counter-style-at-rule/redefine-attr-mapping`).

#[test]
fn list_type_attributes_map_to_list_style_type() {
    let html = r#"<style>@counter-style lower-roman { system: extends hiragana; }
        ul.author { list-style-type: square; }</style>
        <ol id=o1 type=1><li></ol><ol id=oa type=a><li></ol><ol id=oA type=A><li></ol>
        <ol id=oi type=i><li></ol><ol id=oI type=I><li></ol><ol id=ox type=x><li></ol>
        <ul id=uc type=CIRCLE><li></ul><ul id=un type=none><li></ul><ul id=ua class=author type=circle><li></ul>
        <ul><li id=li type=square><li id=lA type=A></ul>"#;
    let mut doc = crate::tests::harness::parse_and_layout(html, 800.0);
    let mut value = |id: &str| {
        let node = doc.get_element_by_id(id).unwrap();
        doc.computed_style_property(node, "list-style-type")
    };
    for (id, expected) in [("o1", "decimal"), ("oa", "lower-alpha"), ("oA", "upper-alpha"), ("oi", "lower-roman"),
        ("oI", "upper-roman"), ("ox", "decimal"), ("uc", "circle"), ("un", "none"), ("ua", "square"),
        ("li", "square"), ("lA", "upper-alpha")]
    {
        assert_eq!(value(id), expected, "{id}");
    }
}
