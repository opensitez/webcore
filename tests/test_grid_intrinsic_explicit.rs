use webcore::layout::LayoutEngine;
use webcore::{Document, parse_html};

fn layout(html: &str) -> (Document, LayoutEngine) {
    let mut doc = parse_html(html);
    let mut engine = LayoutEngine::new();
    engine.viewport_h = 400.0;
    engine.layout(&mut doc, 800.0);
    (doc, engine)
}

#[test]
fn explicit_spanning_author_grid_keeps_intrinsic_width_in_flex_footer() {
    for explicit_text in [true, false] {
        let html = r#"
            <style>
                body { margin:0; font:16px/20px sans-serif }
                footer { display:flex; width:600px; align-items:center }
                #author { display:grid; flex:0 1 auto; column-gap:16px;
                    grid-template-columns:repeat(3,auto); grid-template-rows:repeat(3,auto) }
                #avatar { grid-column:1 / 3; grid-row:1 / 3; width:48px; height:48px }
                #name { grid-column:3; grid-row:1; font-weight:normal }
                #role { grid-column:3; grid-row:2; font-style:normal }
                #count { margin-left:auto; width:64px; flex:none }
            </style>
            <footer><div id=author><span id=avatar></span>
                <strong id=name>Rekha_DR</strong><em id=role>Developer Advocate</em>
            </div><span id=count>268</span></footer>
        "#;
        let html = if explicit_text { html.to_owned() } else {
            html.replace("grid-column:3; grid-row:1;", "")
                .replace("grid-column:3; grid-row:2;", "")
        };
        let (doc, engine) = layout(&html);
        let node = |id| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap();
        let author = node("author");
        let name = node("name");
        let role = node("role");
        let expected_max = 64.0 + engine.max_content_width(name, 16.0, 16.0)
            .max(engine.max_content_width(role, 16.0, 16.0));
        let expected_min = 64.0 + engine.min_content_width(name, 16.0, 16.0)
            .max(engine.min_content_width(role, 16.0, 16.0));
        assert!((engine.max_content_width(author, 16.0, 16.0) - expected_max).abs() < 0.1,
            "max-content must include the spanning avatar and both column gaps");
        assert!((engine.min_content_width(author, 16.0, 16.0) - expected_min).abs() < 0.1,
            "automatic minimum must include the spanning avatar and text minimum");
        assert!((author.layout.content_rect.w - expected_max).abs() < 0.1,
            "flex basis must use the grid's max-content width: {:?}", author.layout.content_rect);
        assert_eq!(name.layout.line_cache.len(), 1);
        assert_eq!(role.layout.line_cache.len(), 1, "the author role must not wrap");
        assert!((author.layout.content_rect.h - 48.0).abs() < 0.1);
        assert!((role.layout.border_rect.x - node("avatar").layout.border_rect.right() - 16.0).abs() < 0.1);
    }
}

#[test]
fn numeric_end_lines_and_spans_use_the_explicit_grid() {
    for placement in ["1 / 3", "1 / span 2", "-4 / -2"] {
        let (doc, engine) = layout(&format!(r#"
            <style>
                body {{ margin:0 }}
                #grid {{ display:grid; grid-template-columns:repeat(3,auto); column-gap:10px }}
                #wide {{ grid-column:{placement}; grid-row:1 / span 2; width:70px; height:20px }}
                #tail {{ grid-column:-2 / -1; grid-row:2; width:30px; height:10px }}
            </style><div id=grid><div id=wide></div><div id=tail></div></div>
        "#));
        let grid = doc.get_node(doc.get_element_by_id("grid").unwrap()).unwrap();
        for width in [engine.min_content_width(grid, 16.0, 16.0),
            engine.max_content_width(grid, 16.0, 16.0)]
        {
            assert!((width - 110.0).abs() < 0.1,
                "numeric placement {placement} must contribute 70 + gap 10 + tail 30, got {width}");
        }
    }
}

#[test]
fn spanning_contribution_does_not_grow_fixed_tracks() {
    let (doc, engine) = layout(r#"
        <style>
            body { margin:0 }
            #grid { display:grid; grid-template-columns:20px auto auto; column-gap:10px }
            #wide { grid-column:1 / 3; grid-row:1 / 3; width:70px; height:20px }
            #tail { grid-column:3; grid-row:1; width:30px; height:10px }
        </style><div id=grid><div id=wide></div><div id=tail></div></div>
    "#);
    let grid = doc.get_node(doc.get_element_by_id("grid").unwrap()).unwrap();
    assert!((engine.min_content_width(grid, 16.0, 16.0) - 110.0).abs() < 0.1);
    assert!((engine.max_content_width(grid, 16.0, 16.0) - 110.0).abs() < 0.1);
}

#[test]
fn end_only_numeric_placement_retains_the_intrinsic_fallback() {
    for (column, row) in [
        ("auto / 3", "1 / 3"),
        ("span 2 / 3", "1 / 3"),
        ("1 / 3", "auto / 3"),
        ("1 / 3", "span 2 / 3"),
    ] {
        let (doc, engine) = layout(&format!(r#"
            <style>
                body {{ margin:0 }}
                #grid {{ display:grid; grid-template-columns:repeat(3,auto); column-gap:10px }}
                #wide {{ grid-column:{column}; grid-row:{row}; width:70px; height:20px }}
                #tail {{ grid-column:3; grid-row:2; width:30px; height:10px }}
            </style><div id=grid><div id=wide></div><div id=tail></div></div>
        "#));
        let grid = doc.get_node(doc.get_element_by_id("grid").unwrap()).unwrap();
        for width in [engine.min_content_width(grid, 16.0, 16.0),
            engine.max_content_width(grid, 16.0, 16.0)]
        {
            assert!((width - 70.0).abs() < 0.1,
                "end-only column {column}, row {row} must retain fallback, got {width}");
        }
    }
}

#[test]
fn percentage_height_image_and_wrapper_retain_the_intrinsic_fallback() {
    for wrapped in [false, true] {
        let image = "<img width=100 height=50 style='width:auto;height:100%'>";
        let item = if wrapped {
            format!("<div id=wide>{image}</div>")
        } else {
            image.replace("<img ", "<img id=wide ")
        };
        let (doc, engine) = layout(&format!(r#"
            <style>
                body {{ margin:0 }}
                #grid {{ display:grid; grid-template-columns:repeat(3,auto);
                    grid-template-rows:60px 60px; column-gap:10px }}
                #wide {{ grid-column:1 / 3; grid-row:1 / 3 }}
                #tail {{ grid-column:3; grid-row:1; width:30px; height:10px }}
            </style><div id=grid>{item}<div id=tail></div></div>
        "#));
        let node = |id| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap();
        let minimum = engine.min_content_width(node("wide"), 16.0, 16.0)
            .max(engine.min_content_width(node("tail"), 16.0, 16.0));
        let maximum = engine.max_content_width(node("wide"), 16.0, 16.0)
            .max(engine.max_content_width(node("tail"), 16.0, 16.0));
        assert!((engine.min_content_width(node("grid"), 16.0, 16.0) - minimum).abs() < 0.1,
            "percentage-height dependency must retain fallback, wrapped={wrapped}");
        assert!((engine.max_content_width(node("grid"), 16.0, 16.0) - maximum).abs() < 0.1,
            "percentage-height dependency must not use basis-free track contributions, wrapped={wrapped}");
    }
}
