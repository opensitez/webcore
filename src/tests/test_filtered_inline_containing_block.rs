//! Filter Effects 1 §5: a `filter` other than `none` makes the element the
//! containing block of its absolutely and fixed positioned descendants, an
//! inline box included (its first and last fragments bound it; CSS 2.1
//! §10.1). WPT filter-effects `filtered-inline-is-container`.

#[test]
fn a_filtered_inline_contains_its_fixed_descendants() {
    let mut r = crate::Renderer::new();
    let d = r.load_html("<style>body{margin:0;font:20px/20px monospace}#pad{height:200px}\
        #f{filter:blur(0px)}#x{position:fixed;top:10px;left:30px;width:10px;height:10px}\
        #y{position:absolute;top:10px;left:30px;width:10px;height:10px}</style>\
        <div id=pad></div><span id=f>a<div id=x></div><div id=y></div></span>", 400.0);
    let rect = |name| {
        let r = d.get_bounding_client_rect(d.get_element_by_id(name).unwrap()).unwrap();
        (r.x, r.y)
    };
    let inline = rect("f");
    assert!((inline.1 - 200.0).abs() < 4.0, "{inline:?}");
    for name in ["y", "x"] {
        let (x, y) = rect(name);
        assert!((x - inline.0 - 30.0).abs() < 0.5 && (y - inline.1 - 10.0).abs() < 0.5,
            "{name}: {:?} against the inline at {inline:?}", (x, y));
    }
}
