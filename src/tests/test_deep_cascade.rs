//! Deeply nested documents cascade to the shared depth limit
//! (`layout::stack_guard::MAX_TREE_DEPTH`, 600), so deep elements match their
//! own rules instead of only inheriting. The parser caps parsed nesting at
//! 513 (`html::depth_cap`); in debug builds the stack check may stop sooner.
use crate::types::Color;

/// `levels` nested divs; the one at depth `class_at` is `.deep` and holds
/// `#leaf` before the rest of the nesting.
fn nested(levels: usize, class_at: usize) -> String {
    let mut html = String::from("<style>div{color:red}.deep{color:rgb(0,128,0)}.deep span{color:rgb(0,0,255)}</style>");
    for depth in 0..levels {
        html.push_str(if depth == class_at { "<div class=deep id=deep><span id=leaf>x</span>" } else { "<div>" });
    }
    html.push('y');
    html.push_str(&"</div>".repeat(levels));
    html
}

/// 1,000 nested blocks on a 2 MiB thread: the element 300 levels deep
/// (past the old fixed limit of 256) matches its class rule, and the leaf below
/// it matches a descendant combinator through it; the 700 levels under it
/// cascade as far as the stack allows without overflowing.
#[test]
fn elements_below_the_fixed_cascade_depth_still_match_rules_on_a_small_thread() {
    let colors = std::thread::Builder::new().stack_size(2 * 1024 * 1024).spawn(|| {
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html(&nested(1000, 300), 300.0);
        let color = |id: &str| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().style.text.color;
        (color("deep"), color("leaf"))
    }).unwrap().join().expect("overflowed or panicked");
    assert_eq!(colors.0, Color::rgb(0, 128, 0), "the element at depth 300 matches `.deep`");
    assert_eq!(colors.1, Color::rgb(0, 0, 255), "the leaf matches `.deep span`");
}

/// The same document on the test thread: the element at depth 300 keeps
/// its rule after a relayout at another width (the incremental paths keep
/// the deep styles).
#[test]
fn deep_elements_keep_their_matched_rules_across_relayout() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(&nested(1000, 300), 300.0);
    let color = |doc: &crate::types::Document, id: &str|
        doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().style.text.color;
    assert_eq!(color(&doc, "deep"), Color::rgb(0, 128, 0));
    renderer.layout_engine().layout(&mut doc, 640.0);
    assert_eq!(color(&doc, "deep"), Color::rgb(0, 128, 0));
    assert_eq!(color(&doc, "leaf"), Color::rgb(0, 0, 255));
}
