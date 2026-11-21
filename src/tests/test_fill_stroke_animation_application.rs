use super::*;

fn setup() -> (crate::Renderer, crate::Document) {
    let mut renderer = crate::Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false));
    let document = renderer.load_html_vp("<!doctype html><style>\
        html{font:12px 'Rune Cache Fixture'}body{margin:0}\
        #container{container-type:size;width:300px;height:200px}\
        #owner{font-size:20px;stroke-color:blue;fill-color:yellow}\
        #child,#local{font-size:80px}#local{stroke-width:6px;fill-color:green}\
        </style><div id=container><div id=owner>owner<span id=child>child</span>\
        <span id=local>local</span></div></div>", 800.0, 600.0);
    (renderer, document)
}

fn typed(style: &ComputedStyle, id: properties::PropertyId) -> super::super::fill_stroke::Declaration {
    super::super::fill_stroke::value(style, id).unwrap().into_owned()
}

#[test]
fn fill_stroke_animation_application_inherits_declaring_context_and_restores_arcs() {
    use properties::PropertyId::*;
    use super::super::fill_stroke::{Declaration, PaintOpacity, Target};
    let (mut renderer, mut document) = setup();
    let ids: Vec<_> = ["owner", "child", "local"].iter()
        .map(|id| document.get_element_by_id(id).unwrap()).collect();
    let before: Vec<_> = ids.iter().map(|id| document.get_box_by_id(*id).unwrap().style.clone()).collect();
    let ch = crate::layout::inline_layout::font_relative_ratios(
        &mut renderer.font_system, &before[0]).ch.unwrap();
    let samples = HashMap::from([(ids[0], vec![
        ("stroke-width".into(), "calc(10% + 1ch + 1cqi + 1vi)".into()),
        ("stroke-dasharray".into(), "1ch 1em".into()),
        ("stroke-dashoffset".into(), "-1ch".into()),
        ("fill-opacity".into(), "calc(1cqi / 10px)".into()),
    ])]);
    let root_font = document.root_font_px();
    let restore = apply_animation_overrides_scoped_with_context(&mut document.root, &samples,
        Some(&mut renderer.font_system), [800.0, 600.0], root_font);
    let owner = &document.get_box_by_id(ids[0]).unwrap().style;
    let Declaration::StrokeWidths(widths) = typed(owner, StrokeWidth) else { panic!("widths"); };
    let expected = (10.0 + f64::from(ch * 20.0) + 3.0 + 8.0) as f32;
    assert_eq!(widths[0].resolve(20.0, 100.0, root_font), expected);
    assert_eq!(typed(owner, StrokeWidth), typed(&document.get_box_by_id(ids[1]).unwrap().style, StrokeWidth));
    assert_eq!(typed(&document.get_box_by_id(ids[2]).unwrap().style, StrokeWidth),
        Declaration::StrokeWidths(std::sync::Arc::from([CssLength::Px(6.0)])));
    assert_eq!(typed(owner, FillOpacity), Declaration::Opacity(Target::Fill, PaintOpacity::Number(0.3)));
    for &id in &ids {
        let style = &document.get_box_by_id(id).unwrap().style;
        assert_eq!(typed(style, StrokeDashoffset), Declaration::DashOffset(CssLength::Px(-ch * 20.0)));
        let Declaration::DashArray(dashes) = typed(style, StrokeDasharray) else { panic!("dashes"); };
        assert_eq!(dashes.as_ref(), [CssLength::Px(ch * 20.0), CssLength::Px(20.0)]);
    }
    restore_animation_overrides(&mut document.root, restore);
    for (&id, original) in ids.iter().zip(&before) {
        assert!(std::sync::Arc::ptr_eq(original, &document.get_box_by_id(id).unwrap().style));
    }
}

#[test]
fn fill_stroke_animation_application_shorthand_inherits_each_channel_independently() {
    use properties::PropertyId::*;
    use super::super::fill_stroke::{Declaration, PaintColor, PaintSource, Target};
    let (mut renderer, mut document) = setup();
    let owner = document.get_element_by_id("owner").unwrap();
    let local = document.get_element_by_id("local").unwrap();
    let local_style = document.get_box_by_id(local).unwrap().style.clone();
    let samples = HashMap::from([(owner, vec![("fill".into(), "red".into())])]);
    let root_font = document.root_font_px();
    let restore = apply_animation_overrides_scoped_with_context(&mut document.root, &samples,
        Some(&mut renderer.font_system), [800.0, 600.0], root_font);
    let child = &document.get_box_by_id(local).unwrap().style;
    assert_eq!(typed(child, FillColor), Declaration::Colors(Target::Fill,
        std::sync::Arc::from([PaintColor::Color(crate::types::Color::rgb(0, 128, 0))])));
    assert_eq!(typed(child, FillImage), Declaration::Images(Target::Fill,
        std::sync::Arc::from([PaintSource::None])));
    assert_eq!(child.local_inherited_properties, local_style.local_inherited_properties);
    restore_animation_overrides(&mut document.root, restore);
    assert!(std::sync::Arc::ptr_eq(&local_style, &document.get_box_by_id(local).unwrap().style));
}

#[test]
fn fill_stroke_animation_application_reaches_inherited_pseudos_and_preserves_local_paint() {
    use properties::PropertyId::*;
    let (mut renderer, mut document) = setup();
    let owner = document.get_element_by_id("owner").unwrap();
    let child = document.get_element_by_id("child").unwrap();
    for id in [owner, child] {
        let node = document.get_box_by_id_mut(id).unwrap();
        let mut inherited = ComputedStyle::default();
        copy_property_from_parent(&mut inherited, &node.style, "fill-color");
        let mut local = inherited.clone();
        apply_property(&mut local, "fill-color", "green");
        apply_property(&mut local, "color", "green");
        let mask = property_defs::inherited_property_mask(FillColor);
        local.local_inherited_properties |= mask | property_defs::inherited_property_mask(Color);
        let style = std::sync::Arc::make_mut(&mut node.style);
        style.before_style = Some(std::sync::Arc::new(inherited));
        style.after_style = Some(std::sync::Arc::new(local));
    }
    let before: Vec<_> = [owner, child].into_iter().map(|id|
        document.get_box_by_id(id).unwrap().style.clone()).collect();
    let samples = HashMap::from([(owner, vec![("fill-color".into(), "red".into()),
        ("color".into(), "blue".into())])]);
    let root_font = document.root_font_px();
    let restore = apply_animation_overrides_scoped_with_context(&mut document.root, &samples,
        Some(&mut renderer.font_system), [800.0, 600.0], root_font);
    for id in [owner, child] {
        let style = &document.get_box_by_id(id).unwrap().style;
        assert_eq!(typed(style.before_style.as_ref().unwrap(), FillColor), typed(style, FillColor));
        assert_eq!(typed(style.after_style.as_ref().unwrap(), FillColor),
            typed(before[0].after_style.as_ref().unwrap(), FillColor));
        assert_eq!(style.before_style.as_ref().unwrap().text.color, crate::types::Color::rgb(0, 0, 255));
        assert_eq!(style.after_style.as_ref().unwrap().text.color, crate::types::Color::rgb(0, 128, 0));
    }
    restore_animation_overrides(&mut document.root, restore);
    for (id, original) in [owner, child].into_iter().zip(before) {
        assert!(std::sync::Arc::ptr_eq(&original, &document.get_box_by_id(id).unwrap().style));
    }
}
