use webcore::{layout::LayoutEngine, parse_html};

#[test]
fn positioned_ancestor_preserves_flex_descendant_static_alignment() {
    for alignment in ["center", "flex-end"] {
        for margin in [0.0, 4.0] {
            let mut doc = parse_html(&format!(
                r#"
            <style>
                body {{ margin:0 }}
                article {{ position:relative; width:600px; padding:20px; margin:30px 0 0 40px }}
                header {{ height:80px }}
                footer {{ display:flex; height:48px; align-items:center }}
                #avatar {{ width:48px; height:48px }}
                #stats {{ position:absolute; right:24px; width:200px; height:24px;
                    align-self:{alignment}; margin:{margin}px }}
            </style>
            <article><header></header><footer><div id=avatar></div><div id=stats></div></footer></article>
        "#
            ));
            let mut engine = LayoutEngine::new();
            engine.viewport_h = 400.0;
            engine.layout(&mut doc, 800.0);
            let avatar = doc
                .get_node(doc.get_element_by_id("avatar").unwrap())
                .unwrap();
            let stats = doc
                .get_node(doc.get_element_by_id("stats").unwrap())
                .unwrap();
            let expected = if alignment == "center" {
                12.0
            } else {
                24.0 - margin
            };
            assert!(
                (stats.layout.border_rect.y - avatar.layout.border_rect.y - expected).abs() < 0.1,
                "{alignment}: stats {:?}, avatar {:?}",
                stats.layout.border_rect,
                avatar.layout.border_rect
            );
            assert!(
                (stats.layout.border_rect.right() - (656.0 - margin)).abs() < 0.1,
                "explicit inset must still use the ancestor padding box"
            );
            engine.layout_no_cascade(&mut doc, 801.0);
            let avatar = doc
                .get_node(doc.get_element_by_id("avatar").unwrap())
                .unwrap();
            let stats = doc
                .get_node(doc.get_element_by_id("stats").unwrap())
                .unwrap();
            assert!(
                (stats.layout.border_rect.y - avatar.layout.border_rect.y - expected).abs() < 0.1
            );
        }
    }
}
