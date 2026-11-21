use super::*;

fn fixture() -> Document {
    let mut renderer = crate::Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false));
    renderer.load_html_vp("<!doctype html><style>html{color:blue}\
        #parent{font-size:10px;fill-color:green;fill-opacity:.2;stroke-width:2em;fill-origin:border-box}\
        #child{font-size:40px;color:blue;fill-color:white;fill-opacity:.8;stroke-width:5px}\
        </style><div id=parent><span id=child>x</span></div>", 800.0, 600.0)
}

fn endpoints(doc: &Document, id: u32, body: &str, preceding: Option<(&str, &str)>) -> Vec<KeyframeStop> {
    let mut rules = crate::css::extract_keyframes(&format!("@keyframes sample{{{body}}}"));
    let source = rules.remove("sample").unwrap();
    let node = doc.get_box_by_id(id).unwrap();
    let prepared = crate::css::keyframes::prepare_text_stroke_keyframes(&source, &node.style);
    let source = prepared.as_deref().unwrap_or(&source);
    let mut underlying = extract_animation_style_for(&node.style, |property|
        source.iter().any(|stop| stop.properties.iter().any(|(name, _)| name == property)));
    if let Some((name, value)) = preceding { underlying.insert(name.into(), value.into()); }
    let mut stops = keyframes_with_synthesized_endpoints(source, &underlying);
    resolve_keyframe_values_for_element(&mut stops, node, doc.root_font_px(), 800.0, 600.0,
        Some(PaintKeyframeEndpointContext { root: &doc.root, index: &doc.node_index, underlying: &underlying }));
    stops
}

fn midpoint(doc: &Document, id: u32, stops: &[KeyframeStop]) -> HashMap<String, String> {
    let node = doc.get_box_by_id(id).unwrap();
    interpolate_keyframe_stops_with_context(stops, 0.5, &EasingFn::Linear,
        &node_transform_sample_context(node, doc.root_font_px(), 800.0, 600.0)).into_iter().collect()
}

#[test]
fn fill_stroke_keyframe_endpoints_initial_shorthand_computes_before_interpolation() {
    let doc = fixture();
    let id = doc.get_element_by_id("child").unwrap();
    let stops = endpoints(&doc, id, "from{fill:initial}to{fill:red}", None);
    let sample = midpoint(&doc, id, &stops);
    assert_eq!(crate::css::parse_color(&sample["fill-color"]), Some(Color::rgb(128, 0, 128)));
    assert!(stops.iter().flat_map(|stop| &stop.properties).all(|(name, value)|
        name != "fill" && crate::css::rule::css_wide_keyword(value).is_none()));
}

#[test]
fn fill_stroke_keyframe_endpoints_inherit_and_unset_read_parent_not_underlying() {
    let doc = fixture();
    let id = doc.get_element_by_id("child").unwrap();
    for keyword in ["inherit", "unset"] {
        let stops = endpoints(&doc, id, &format!(
            "from{{fill-color:{keyword};fill-opacity:{keyword};stroke-width:{keyword}}}\
             to{{fill-color:red;fill-opacity:.6;stroke-width:40px}}"), None);
        let from: HashMap<_, _> = stops[0].properties.iter().cloned().collect();
        assert_eq!(crate::css::parse_color(&from["fill-color"]), Some(Color::rgb(0, 128, 0)));
        assert_eq!(from["stroke-width"], "20px", "parent em must already be computed");
        let sample = midpoint(&doc, id, &stops);
        assert_eq!(crate::css::parse_color(&sample["fill-color"]), Some(Color::rgb(128, 64, 0)));
        let declaration = crate::css::fill_stroke::parse("stroke-width", &sample["stroke-width"]).unwrap();
        let crate::css::fill_stroke::Declaration::StrokeWidths(widths) = declaration else { panic!("width") };
        assert_eq!(widths[0].resolve(40.0, 0.0, 16.0), 30.0);
        assert!((sample["fill-opacity"].parse::<f32>().unwrap() - 0.4).abs() < 1e-6);
    }
    let stops = endpoints(&doc, id, "from{fill-origin:unset}to{fill-origin:border-box}", None);
    assert_eq!(stops[0].properties.iter().find(|(name, _)| name == "fill-origin").unwrap().1, "match-parent");
}

#[test]
fn fill_stroke_keyframe_endpoints_revert_layer_uses_underlying_and_stale_index_falls_back() {
    let mut doc = fixture();
    let id = doc.get_element_by_id("child").unwrap();
    doc.node_index.insert(id, vec![u32::MAX]);
    let inherited = endpoints(&doc, id, "from{fill-opacity:inherit}to{fill-opacity:.6}", None);
    assert!((midpoint(&doc, id, &inherited)["fill-opacity"].parse::<f32>().unwrap() - 0.4).abs() < 1e-6);
    let reverted = endpoints(&doc, id, "from{fill-opacity:revert-layer}to{fill-opacity:.6}",
        Some(("fill-opacity", "0.4")));
    assert_eq!(midpoint(&doc, id, &reverted)["fill-opacity"].parse::<f32>().unwrap(), 0.5);
}

/// css-animations-1 §3: `clip-path: inherit` in a keyframe is the parent's
/// computed value, so it interpolates with the other keyframe (WPT
/// css-masking `clip-path-animation-inherit`: halfway between
/// `circle(20px at 20px 20px)` and the parent's `circle(50% at 0 0)`).
#[test]
fn clip_path_inherit_keyframes_read_the_parents_computed_value() {
    let mut renderer = crate::Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false));
    let doc = renderer.load_html_vp("<!doctype html><style>#parent{clip-path:circle(50% at 0 0)}\
        #child{width:100px;height:100px}</style><div id=parent><div id=child></div></div>", 800.0, 600.0);
    let id = doc.get_element_by_id("child").unwrap();
    let stops = endpoints(&doc, id, "from{clip-path:circle(20px at 20px 20px)}to{clip-path:inherit}", None);
    let to: HashMap<_, _> = stops.last().unwrap().properties.iter().cloned().collect();
    assert_eq!(to["clip-path"], "circle(50% at 0px 0px)");
    let sample = midpoint(&doc, id, &stops);
    assert_eq!(sample["clip-path"], "circle(calc(25% + 10px) at 10px 10px)");
}
