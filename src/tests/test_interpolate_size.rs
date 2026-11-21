//! css-values-5 §6.1 `interpolate-size: allow-keywords`: a sizing keyword
//! transitions to a length as `calc-size(<keyword>, size)` (§6.3), so the
//! samples follow the used size. Chrome 155
//! (`$S/values2/isz.html`, 10s linear sampled at 3s): `auto → 0px` with 50px
//! content gives 35px; a border-box `fit-content` 90×60 box gives width 63px
//! and height 42px; `numeric-only` flips to 0px. The other direction
//! (`$S/to/is.html`, 1s linear at 300ms): `20px → auto` with 50px content
//! gives 29px, a border-box box with 5px padding and 2px borders 33.1875px,
//! and `40px → auto` over 10px of content shrinks through 31px.

use crate::css::apply_property;
use crate::html::parse_html;
use crate::layout::LayoutEngine;
use std::time::{Duration, Instant};

/// The samples are `calc-size()` values (css-values-5 §6.3), resolved by
/// layout: lay out at the last tick's instant (layout samples the timeline
/// itself), then read the box (border box for `border-box` boxes, else the
/// content box).
fn sampled_size(doc: &mut crate::Document, id: u32, property: &str) -> Option<f32> {
    doc.animation_overrides.get(&id)?.iter().find(|(p, _)| p == property)?;
    let _clock = crate::frame::inset_animation_work_tests::Clock::at(doc.animation_sample_time?);
    // The tests edit styles in place; lay the whole tree out again.
    fn dirty(node: &mut crate::types::WebCore) {
        node.layout.layout_dirty = true;
        node.layout.cached_intrinsic_w.set(f32::NAN);
        node.layout.intrinsic_dirty = true;
        node.has_dirty_layout_descendant = true;
        node.children.iter_mut().for_each(dirty);
    }
    dirty(&mut doc.root);
    LayoutEngine::new().layout(doc, 400.0);
    let node = doc.get_box_by_id(id)?;
    let rect = if node.style.box_.box_sizing == crate::types::BoxSizing::BorderBox {
        node.layout.border_rect } else { node.layout.content_rect };
    Some(if property.ends_with("width") { rect.w } else { rect.h })
}

#[test]
fn allow_keywords_transitions_auto_to_a_length_from_the_used_size() {
    let mut doc = parse_html("<style>:root{interpolate-size:allow-keywords}\
        .t{transition:height 10s linear, width 10s linear;overflow:hidden}\
        #b{box-sizing:border-box;padding:5px;width:fit-content}</style>\
        <div id=a class=t><div style='height:50px'></div></div>\
        <div id=b class=t><div style='height:50px;width:80px'></div></div>\
        <div id=c class=t style='interpolate-size:numeric-only'><div style='height:50px'></div></div>");
    LayoutEngine::new().layout(&mut doc, 400.0);
    let start = Instant::now();
    doc.sync_transitions(start);
    let ids = ["a", "b", "c"].map(|id| doc.get_element_by_id(id).unwrap());
    for (index, &id) in ids.iter().enumerate() {
        let style = std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style);
        apply_property(style, "height", "0px");
        if index == 1 { apply_property(style, "width", "0px"); }
    }
    doc.sync_transitions(start);
    doc.tick_animations(start + Duration::from_secs(3));
    assert_eq!(sampled_size(&mut doc, ids[0], "height"), Some(35.0));
    assert_eq!(sampled_size(&mut doc, ids[1], "height"), Some(42.0));
    assert_eq!(sampled_size(&mut doc, ids[1], "width"), Some(63.0));
    assert_eq!(sampled_size(&mut doc, ids[2], "height"), None);
}

#[test]
fn allow_keywords_transitions_a_length_to_auto_toward_the_natural_height() {
    let mut doc = parse_html("<style>:root{interpolate-size:allow-keywords}\
        .t{transition:height 1s linear;overflow:hidden;width:200px;height:20px}\
        #b{box-sizing:border-box;padding:5px;border:2px solid} #d{height:40px}</style>\
        <div id=a class=t><div style='height:50px'></div></div>\
        <div id=b class=t><div style='height:50px'></div></div>\
        <div id=d class=t><div style='height:10px'></div></div>\
        <div id=e class=t style='interpolate-size:numeric-only'><div style='height:50px'></div></div>");
    LayoutEngine::new().layout(&mut doc, 400.0);
    let start = Instant::now();
    doc.sync_transitions(start);
    let ids = ["a", "b", "d", "e"].map(|id| doc.get_element_by_id(id).unwrap());
    for &id in &ids {
        let style = std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style);
        apply_property(style, "height", "auto");
    }
    doc.sync_transitions(start);
    doc.tick_animations(start + Duration::from_millis(300));
    assert_eq!(sampled_size(&mut doc, ids[0], "height"), Some(29.0));
    let b = sampled_size(&mut doc, ids[1], "height").unwrap();
    assert!((b - 33.2).abs() < 0.05, "{b}");
    assert_eq!(sampled_size(&mut doc, ids[2], "height"), Some(31.0));
    assert_eq!(sampled_size(&mut doc, ids[3], "height"), None, "numeric-only flips");
}

/// Chrome 155 (`$S/to/isw.html`, 1s linear at 300ms): `width: 20px → auto`
/// in a 300px block gives 104px, and 98px for a border-box box with 10px
/// side margins. A float's `auto` is shrink-to-fit (Chrome 14px over empty
/// content), which is not recorded, so it still flips.
#[test]
fn allow_keywords_transitions_a_width_to_auto_toward_the_fill_width() {
    let mut doc = parse_html("<style>:root{interpolate-size:allow-keywords}\
        .p{width:300px} .t{transition:width 1s linear;height:10px;width:20px}\
        #b{box-sizing:border-box;padding:5px;border:2px solid;margin:0 10px}</style>\
        <div class=p><div id=a class=t></div><div id=b class=t></div><div id=c class=t style='float:left'></div></div>");
    LayoutEngine::new().layout(&mut doc, 400.0);
    let start = Instant::now();
    doc.sync_transitions(start);
    let ids = ["a", "b", "c"].map(|id| doc.get_element_by_id(id).unwrap());
    for &id in &ids {
        let style = std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style);
        apply_property(style, "width", "auto");
    }
    doc.sync_transitions(start);
    doc.tick_animations(start + Duration::from_millis(300));
    assert_eq!(sampled_size(&mut doc, ids[0], "width"), Some(104.0));
    assert_eq!(sampled_size(&mut doc, ids[1], "width"), Some(98.0));
    // A float's `auto` is shrink-to-fit: an empty float ends at 0 (Chrome 157 14px).
    assert_eq!(sampled_size(&mut doc, ids[2], "width"), Some(14.0));
}

/// `width: 20px → min-content | max-content | fit-content` (1s linear, at
/// 300ms) over 30px + 50px inline-blocks: Chrome 157 gives 29px, 38px and
/// 38px, 42.1875px for a border-box max-content box with 5px padding and 2px
/// borders, and 14px for an empty absolutely positioned box going to `auto`.
/// The 42.1875px is Chrome sampling at progress 0.2998 (a frame just short
/// of 300ms) toward the same 94px border box; exactly 0.3 gives 42.2px.
#[test]
fn allow_keywords_transitions_a_width_toward_intrinsic_keywords() {
    let items = "<i style='width:30px'></i><i style='width:50px'></i>";
    let mut doc = parse_html(&format!("<style>:root{{interpolate-size:allow-keywords}} body{{margin:0}}\
        .p{{width:300px;position:relative}} .t{{transition:width 1s linear;height:10px;width:20px}}\
        i{{display:inline-block;height:5px}}</style><div class=p>\
        <div id=a class=t>{items}</div><div id=b class=t>{items}</div><div id=c class=t>{items}</div>\
        <div id=e class=t style='position:absolute'></div>\
        <div id=f class=t style='box-sizing:border-box;padding:0 5px;border:2px solid'>{items}</div></div>"));
    LayoutEngine::new().layout(&mut doc, 400.0);
    let start = Instant::now();
    doc.sync_transitions(start);
    let cases = [("a", "min-content", 29.0), ("b", "max-content", 38.0), ("c", "fit-content", 38.0),
        ("e", "auto", 14.0), ("f", "max-content", 42.2)];
    for (id, keyword, _) in cases {
        let id = doc.get_element_by_id(id).unwrap();
        let style = std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style);
        apply_property(style, "width", keyword);
    }
    doc.sync_transitions(start);
    doc.tick_animations(start + Duration::from_millis(300));
    for (id, keyword, expected) in cases {
        let node = doc.get_element_by_id(id).unwrap();
        let sampled = sampled_size(&mut doc, node, "width").unwrap();
        assert!((sampled - expected).abs() < 0.05, "#{id} 20px -> {keyword}: {sampled}");
    }
}

/// css-values-5 §6.3 pairs (WPT `calc-size-width-interpolation`): a keyword
/// interpolates with a `calc-size()` of its own basis or `any`, never with a
/// written length basis or another keyword's basis.
#[test]
fn calc_size_values_interpolate_by_basis() {
    use crate::types::animation_helpers::interpolate_calc_size_value as lerp;
    assert!(lerp("auto", "calc-size(auto, size * 2)", 0.5).is_some());
    assert!(lerp("auto", "calc-size(any, 50px)", 0.5).is_some_and(|value| value.starts_with("calc-size(auto,")));
    assert_eq!(lerp("auto", "calc-size(50px, size)", 0.5), None);
    assert_eq!(lerp("fit-content", "calc-size(min-content, size)", 0.5), None);
    assert!(lerp("calc-size(20px, size)", "calc-size(60px, size)", 0.25).is_some());
    assert_eq!(lerp("20px", "30px", 0.5), None);
}

/// A sample is resolved against the content at each layout, so content
/// that grows mid-transition is followed (css-values-5 §6.1).
#[test]
fn keyword_transition_follows_content_changed_mid_transition() {
    let mut doc = parse_html("<style>:root{interpolate-size:allow-keywords}\
        .t{transition:height 1s linear;overflow:hidden;height:0}</style>\
        <div id=a class=t><div id=c style='height:50px'></div></div>");
    let start = Instant::now();
    let (a, c) = (doc.get_element_by_id("a").unwrap(), doc.get_element_by_id("c").unwrap());
    assert_eq!(height_at(&mut doc, a, start), 0.0);
    doc.set_attribute(a, "style", "height:auto");
    height_at(&mut doc, a, start);
    assert_eq!(height_at(&mut doc, a, start + Duration::from_millis(500)), 25.0);
    doc.set_attribute(c, "style", "height:100px");
    assert_eq!(height_at(&mut doc, a, start + Duration::from_millis(500)), 50.0);
}

/// Lays `doc` out with the timeline at `at` (styles through the cascade,
/// transitions started and sampled by layout) and returns `id`'s content
/// height.
fn height_at(doc: &mut crate::Document, id: u32, at: Instant) -> f32 {
    let _clock = crate::frame::inset_animation_work_tests::Clock::at(at);
    LayoutEngine::new().layout(doc, 400.0);
    doc.get_box_by_id(id).unwrap().layout.content_rect.h
}

/// A keyword `min-*`/`max-*` interpolates with a length under
/// `allow-keywords` too.
#[test]
fn allow_keywords_transitions_min_and_max_sizes() {
    let mut doc = parse_html("<style>:root{interpolate-size:allow-keywords}\
        .t{transition:max-width 1s linear;max-width:0;width:300px;height:10px}\
        i{display:inline-block;width:80px;height:5px}</style>\
        <div id=a class=t><i></i></div>");
    LayoutEngine::new().layout(&mut doc, 400.0);
    let start = Instant::now();
    doc.sync_transitions(start);
    let a = doc.get_element_by_id("a").unwrap();
    apply_property(std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(a).unwrap().style), "max-width", "max-content");
    doc.sync_transitions(start);
    doc.tick_animations(start + Duration::from_millis(500));
    assert_eq!(sampled_size(&mut doc, a, "max-width"), Some(40.0));
}

/// `height: auto ↔ 100px` under `allow-keywords`, both ways: the sample is
/// `calc-size(auto, …)`, so content that grows mid-transition moves it.
#[test]
fn auto_to_and_from_a_length_follows_content_changed_mid_transition() {
    for (from, to) in [("auto", "100px"), ("100px", "auto")] {
        let mut doc = parse_html(&format!("<style>:root{{interpolate-size:allow-keywords}}\
            .t{{transition:height 1s linear;overflow:hidden;height:{from}}}</style>\
            <div id=a class=t><div id=c style='height:50px'></div></div>"));
        let start = Instant::now();
        let (a, c) = (doc.get_element_by_id("a").unwrap(), doc.get_element_by_id("c").unwrap());
        height_at(&mut doc, a, start);
        doc.set_attribute(a, "style", &format!("height:{to}"));
        height_at(&mut doc, a, start);
        let middle = start + Duration::from_millis(500);
        assert_eq!(height_at(&mut doc, a, middle), 75.0, "{from} -> {to}");
        doc.set_attribute(c, "style", "height:150px");
        assert_eq!(height_at(&mut doc, a, middle), 125.0, "{from} -> {to}, content grown to 150px");
    }
}
