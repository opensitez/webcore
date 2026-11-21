//! Container `style()` range queries (css-conditional-5 §6.2) comparing
//! with `ex`/`ch`/`cap` and `lh` under `line-height: normal`, measured from
//! the container's font as Chrome 156 does. Every case is false with the
//! fontless ratios (0.5em `ex`/`ch`, a 1.2 `normal` line height).

#[test]
fn style_range_queries_use_measured_font_metrics() {
    let html = r#"<!doctype html><style>
@property --x { syntax: '<length>'; inherits: false; initial-value: 0px }
body{margin:0;font:20px Arial}
.a{container-name:a; --x: 10.2px; --u: 10.2px}
.b{container-name:b; --x: 11.8px; --u: 11.8px}
.c{container-name:c; --x: 11px}
@container a style(--x < 1ex){ #t1{color:green} }
@container a style(--u < 1ex){ #t2{color:green} }
@container b style(--x > 0.5lh){ #t3{color:green} }
@container b style(--u > 0.5lh){ #t4{color:green} }
@container c style(--x < 1ch){ #t5{color:green} }
@container c style(--x < calc(1ex + 1px)){ #t7{color:green} }
</style>
<div class=a><span id=t1>1</span><span id=t2>2</span></div>
<div class=b><span id=t3>3</span><span id=t4>4</span></div>
<div class=c><span id=t5>5</span><span id=t7>7</span></div>"#;
    // A renderer, for its font system: without one these units stay unknown.
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(html, 800.0);
    for id in ["t1", "t2", "t3", "t4", "t5", "t7"] {
        let node = doc.get_element_by_id(id).unwrap();
        assert_eq!(doc.computed_style_property_current(node, "color"), "rgb(0, 128, 0)", "#{id}");
    }
}
