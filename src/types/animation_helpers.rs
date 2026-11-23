//! Helpers for driving CSS animations.

#![allow(unused_imports)]
use super::*;
use crate::css::*;
use crate::dom::*;
use crate::html::*;
use std::collections::{HashMap, HashSet};

// ─── CSS Animation helpers ────────────────────────────────────────────────────

/// Extract the CSS properties that can participate in transitions from a style.
/// Values are serialised to `rgba(…)` or `Npx` strings for comparison/interpolation.
/// Find the node_id of the nearest ancestor of `target_id` that has a valid node_id.
/// Used when hit-test returns a node with node_id=0 (e.g. pseudo-elements, post-process nodes).
pub fn find_parent_node_id_by_id(root: &WebCore, target_id: u32) -> u32 {
    fn walk(node: &WebCore, target_id: u32) -> Option<u32> {
        for child in &node.children {
            if child.node_id == target_id {
                return if node.node_id != 0 {
                    Some(node.node_id)
                } else {
                    None
                };
            }
            if let Some(id) = walk(child, target_id) {
                return Some(id);
            }
        }
        None
    }
    walk(root, target_id).unwrap_or(0)
}

/// Find the node_id of an <a> element with the given href.
pub fn find_link_node_id(root: &WebCore, href: &str) -> Option<u32> {
    if root.tag == "a" && root.node_id != 0 && root.style.href == href {
        return Some(root.node_id);
    }
    for child in &root.children {
        if let Some(id) = find_link_node_id(child, href) {
            return Some(id);
        }
    }
    None
}

pub(crate) fn extract_transitionable(node: &WebCore) -> HashMap<String, String> {
    extract_transitionable_style_for(&node.style, |property| {
        node.style
            .rare()
            .transitions
            .iter()
            .any(|definition| transition_property_matches_for(&definition.property, property, &node.style))
    })
}

pub(crate) fn extract_transitionable_style_for(
    s: &ComputedStyle,
    keyword_requested: impl Fn(&str) -> bool,
) -> HashMap<String, String> {
    extract_style_properties::<true, false>(s, keyword_requested)
}

/// Serialize only animation properties requested by the caller.
#[cfg(test)]
pub(crate) fn extract_animation_style_for(
    s: &ComputedStyle,
    requested: impl Fn(&str) -> bool,
) -> HashMap<String, String> {
    extract_style_properties::<false, false>(s, requested)
}

/// Keep used-value color dependencies symbolic for keyframe effect sampling.
pub(crate) fn extract_keyframe_style_for(
    s: &ComputedStyle,
    requested: impl Fn(&str) -> bool,
) -> HashMap<String, String> {
    extract_style_properties::<false, true>(s, requested)
}

#[cfg(test)]
thread_local! {
    static STYLE_PROPERTIES_SERIALIZED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

const FILL_STROKE_ANIMATION_LONGHANDS: &[&str] = &[
    "fill-color", "fill-image", "fill-origin", "fill-position", "fill-size", "fill-repeat",
    "fill-opacity", "fill-rule", "fill-break", "stroke-color", "stroke-image",
    "stroke-origin", "stroke-position", "stroke-size", "stroke-repeat", "stroke-opacity",
    "stroke-width", "stroke-align", "stroke-linecap", "stroke-linejoin", "stroke-miterlimit",
    "stroke-break", "stroke-dasharray", "stroke-dashoffset", "stroke-dash-corner", "stroke-dash-justify",
];

/// Keyword longhands whose animation type is discrete: each runs an
/// `allow-discrete` transition in Chrome 154 (`$S/animations/discrete.html`).
/// `direction`, `unicode-bidi`, `writing-mode`, `text-orientation` and
/// `contain` are not animatable and stay out.
pub(crate) const DISCRETE_KEYWORD_LONGHANDS: &[&str] = &[
    "position", "float", "clear", "box-sizing", "flex-wrap",
    "list-style-position", "list-style-type", "list-style-image", "caption-side",
    "backface-visibility", "transform-style", "transform-box",
    "font-family", "font-feature-settings", "font-kerning", "font-variant-caps",
    "font-variant-ligatures", "font-variant-numeric", "font-variant-east-asian",
    "font-variant-position", "font-variant-alternates", "font-variant-emoji", "font-palette",
    "font-synthesis-weight", "font-synthesis-style", "font-synthesis-small-caps",
    "font-synthesis-position", "text-decoration-line", "text-decoration-skip-ink",
    "text-underline-position", "text-emphasis-style", "text-emphasis-position",
    "ruby-position", "ruby-align", "ruby-overhang", "text-justify", "line-break", "text-rendering", "touch-action", "text-autospace", "text-spacing-trim", "hanging-punctuation", "word-space-transform", "text-fit", "text-overflow", "overflow-anchor",
    "scroll-snap-stop", "background-repeat", "background-attachment", "background-clip",
    "background-origin", "appearance", "border-collapse", "empty-cells", "table-layout",
    "isolation", "mix-blend-mode", "scroll-behavior",
    // css-scroll-snap-1 §5/§6, css-overscroll-1 §2: animation type discrete.
    "scroll-snap-type", "scroll-snap-align", "overscroll-behavior-x", "overscroll-behavior-y",
    // css-ui-4 §6.2: animation type discrete.
    "caret-shape", "caret-animation",
    // css-rhythm-1 §2.2-2.4: animation type discrete.
    "block-step-insert", "block-step-align", "block-step-round",
];

/// The computed keyword value, through the shared CSSOM serializer. No
/// keyword here depends on font or viewport metrics.
fn discrete_keyword_value(style: &ComputedStyle, property: &str) -> Option<String> {
    let keyword = |on: bool, yes: &str, no: &str| Some(if on { yes } else { no }.to_owned());
    match property {
        "border-collapse" => return keyword(style.text.border_collapse, "collapse", "separate"),
        "block-step-insert" => return Some(crate::css::rhythm::insert_css(style.rare().block_step.insert()).into()),
        "block-step-align" => return Some(crate::css::rhythm::align_css(style.rare().block_step.align()).into()),
        "block-step-round" => return Some(crate::css::rhythm::round_css(style.rare().block_step.round()).into()),
        "empty-cells" => return keyword(style.text.empty_cells_hide, "hide", "show"),
        "table-layout" => return keyword(style.table_layout_fixed, "fixed", "auto"),
        "isolation" => return keyword(style.effects.isolation, "isolate", "auto"),
        "scroll-behavior" => return keyword(style.scroll_behavior == crate::types::ScrollBehavior::Smooth,
            "smooth", "auto"),
        "scroll-snap-type" => {
            use crate::types::ScrollSnapAxis as Axis;
            let snap = style.scroll_snap_type;
            let axis = match snap.axis { Axis::None => return Some("none".into()), Axis::X => "x",
                Axis::Y => "y", Axis::Both => "both", Axis::Block => "block", Axis::Inline => "inline" };
            return Some(if snap.mandatory { format!("{axis} mandatory") } else { axis.into() });
        }
        "scroll-snap-align" => {
            use crate::types::ScrollSnapAlignValue as Align;
            let word = |value| match value { Align::None => "none", Align::Start => "start",
                Align::End => "end", Align::Center => "center" };
            let (block, inline) = (style.scroll_snap_align.block(), style.scroll_snap_align.inline());
            return Some(if block == inline { word(block).into() }
                else { format!("{} {}", word(block), word(inline)) });
        }
        "overscroll-behavior-x" | "overscroll-behavior-y" => {
            use crate::types::OverscrollBehavior as Overscroll;
            let value = if property.ends_with('x') { style.overscroll_behavior_x } else { style.overscroll_behavior_y };
            return Some(match value { Overscroll::Auto => "auto", Overscroll::Contain => "contain",
                Overscroll::None => "none" }.into());
        }
        // `ColorDodge` -> `color-dodge`.
        "mix-blend-mode" => return Some(format!("{:?}", style.effects.mix_blend_mode).chars()
            .enumerate().fold(String::new(), |mut out, (index, c)| {
                if c.is_ascii_uppercase() && index > 0 { out.push('-'); }
                out.push(c.to_ascii_lowercase());
                out
            })),
        _ => {}
    }
    crate::dom::computed_style::computed_property_value(style, property,
        crate::dom::computed_style::ComputedPropertyContext {
            font_px: 16.0, root_font_px: 16.0, viewport_w: 0.0, viewport_h: 0.0, base_url: None,
        })
}

/// One background list longhand as a comma list of its authored layers
/// (`slots` index `background_list_lengths`); `None` is the first layer.
fn background_layer_list(s: &ComputedStyle, slots: &[usize],
    layer: impl Fn(Option<&crate::types::BackgroundLayer>) -> String) -> String
{
    let rare = s.rare();
    let count = slots.iter().map(|&slot| usize::from(rare.background_list_lengths[slot])).max().unwrap_or(1)
        .clamp(1, rare.additional_background_layers.len() + 1);
    std::iter::once(layer(None))
        .chain(rare.additional_background_layers[..count - 1].iter().map(|extra| layer(Some(extra))))
        .collect::<Vec<_>>().join(", ")
}

/// The background longhands whose animation type is "repeatable list".
const BACKGROUND_LIST_PROPERTIES: &[&str] =
    &["background-position", "background-position-x", "background-position-y", "background-size"];

/// css-values-4 §3 "repeatable list": both lists repeat to their least
/// common multiple length and each pair combines; `None` when a list has
/// one item on each side.
fn repeatable_list_pairs<'a>(from: &'a str, to: &'a str) -> Option<Vec<(&'a str, &'a str)>> {
    let a = crate::css::value_parse::split_top_level_commas(from);
    let b = crate::css::value_parse::split_top_level_commas(to);
    if a.len() <= 1 && b.len() <= 1 { return None; }
    fn gcd(a: usize, b: usize) -> usize { if b == 0 { a } else { gcd(b, a % b) } }
    let lcm = a.len() / gcd(a.len(), b.len()) * b.len();
    Some((0..lcm.min(1024)).map(|index| (a[index % a.len()].trim(), b[index % b.len()].trim())).collect())
}

/// The before-change value of one longhand, for a property newly selected by
/// `transition-property` and therefore absent from the old snapshot.
pub(crate) fn transition_before_change_value(style: &ComputedStyle, property: &str) -> Option<String> {
    extract_style_properties::<false, false>(style, |candidate| candidate == property).remove(property)
}

#[cfg(test)]
#[path = "../tests/test_fill_stroke_animation_values.rs"]
mod fill_stroke_animation_values_tests;

#[cfg(test)]
#[path = "../tests/test_border_spacing_animation_values.rs"]
mod border_spacing_animation_values_tests;

fn extract_style_properties<const INCLUDE_COMMON: bool, const SYMBOLIC_PAINT: bool>(
    s: &ComputedStyle,
    requested: impl Fn(&str) -> bool,
) -> HashMap<String, String> {
    let mut m = HashMap::new();
    macro_rules! insert_requested {
        ($property:expr, $value:expr $(,)?) => {{
            #[cfg(test)]
            STYLE_PROPERTIES_SERIALIZED.with(|count| count.set(count.get() + 1));
            m.insert(($property).into(), $value);
        }};
    }
    macro_rules! insert {
        ($property:expr, $value:expr $(,)?) => {
            if INCLUDE_COMMON || requested($property) {
                insert_requested!($property, $value);
            }
        };
    }
    insert!("opacity", format!("{}", s.effects.opacity));
    insert!("visibility",
        format!("{:?}", s.text.visibility).to_ascii_lowercase(),
    );
    insert!("pointer-events",
        transition_pointer_events(s.text.pointer_events),
    );
    insert!("cursor", transition_cursor(s.text.cursor));
    insert!("user-select", transition_user_select(s.user_select));
    insert!("resize", transition_resize(s.resize));
    insert!("display", crate::css::display_value::computed_display_keyword(&s.box_).to_string());
    insert!("content-visibility",
        match s.box_.content_visibility {
            ContentVisibility::Visible => "visible",
            ContentVisibility::Auto => "auto",
            ContentVisibility::Hidden => "hidden",
        }
        .to_string(),
    );
    insert!("color", color_to_rgba(s.text.color));
    insert!("background-color", color_to_rgba(s.background.background_color));
    // css-backgrounds-3: each layer of these repeatable lists animates.
    insert!("background-position", background_layer_list(s, &[1, 2], |layer| match layer {
        Some(layer) => format!("{} {}", transition_length(&layer.position_x), transition_length(&layer.position_y)),
        None => format!("{} {}", transition_length(&s.background.background_position_x),
            transition_length(&s.background.background_position_y)),
    }));
    insert!("background-position-x", background_layer_list(s, &[1], |layer|
        transition_length(layer.map_or(&s.background.background_position_x, |layer| &layer.position_x))));
    insert!("background-position-y", background_layer_list(s, &[2], |layer|
        transition_length(layer.map_or(&s.background.background_position_y, |layer| &layer.position_y))));
    if let Some(fill) = s.svg_fill {
        insert!("fill", color_to_rgba(fill));
    }
    if let Some(stroke) = s.svg_stroke {
        insert!("stroke", color_to_rgba(stroke));
    }
    insert!("flood-color", color_to_rgba(s.rare().svg_flood_color));
    insert!("flood-opacity", s.rare().svg_flood_opacity.to_string());
    insert!("stop-color", color_to_rgba(s.rare().svg_stop_color));
    insert!("stop-opacity", s.rare().svg_stop_opacity.to_string());
    insert!("lighting-color", color_to_rgba(s.rare().svg_lighting_color));
    insert!("border-top-color", color_to_rgba(s.border.border_top_color));
    insert!("border-right-color",
        color_to_rgba(s.border.border_right_color),
    );
    insert!("border-bottom-color",
        color_to_rgba(s.border.border_bottom_color),
    );
    insert!("border-left-color",
        color_to_rgba(s.border.border_left_color),
    );
    insert!("border-color", color_to_rgba(s.border.border_top_color));
    insert!("-webkit-text-stroke-width", transition_length(&s.rare().text_stroke_width));
    insert!("-webkit-text-stroke-color", match s.rare().text_stroke_color {
        None if SYMBOLIC_PAINT => "currentcolor".to_owned(),
        color => color_to_rgba(color.unwrap_or(s.text.color)),
    });
    insert!("-webkit-text-fill-color", match s.rare().text_fill_color {
        None if SYMBOLIC_PAINT => "currentcolor".to_owned(),
        color => color_to_rgba(color.unwrap_or(s.text.color)),
    });
    insert!("paint-order", s.paint_order().to_css());
    insert!("transform", s.effects.transform.clone());
    for (property, transform) in [("translate", &s.effects.css_translate),
        ("rotate", &s.effects.css_rotate), ("scale", &s.effects.css_scale)]
    {
        insert!(property, individual_transform_value(transform));
    }
    if requested("transform-origin") {
        let half = CssLength::Percent(50.0);
        let zero = CssLength::Zero;
        let (x, y, z) = s.rare().transform_origin.as_ref()
            .map(|origin| (&origin.x, &origin.y, &origin.z))
            .unwrap_or((&half, &half, &zero));
        insert_requested!("transform-origin", format!("{} {} {}",
            transition_length(x), transition_length(y), transition_length(z)));
    }
    if requested("perspective-origin") {
        let half = CssLength::Percent(50.0);
        let (x, y) = s.rare().perspective_origin.as_ref()
            .map(|pair| (&pair[0], &pair[1])).unwrap_or((&half, &half));
        insert_requested!("perspective-origin", format!("{} {}",
            transition_length(x), transition_length(y)));
    }
    insert!("filter", s.rare().filter.clone());
    insert!("backdrop-filter", s.rare().backdrop_filter.clone());
    insert!("box-shadow", transition_box_shadow(&s.effects.box_shadow));
    // The clip path serializes from its declared source, in unzoomed CSS
    // pixels; animation values live in the zoomed space the other lengths
    // here are in (WPT css-masking `clip-path-shape-transition-with-zoom`).
    insert!("clip-path", {
        let zoom = crate::css::zoom::effective(s);
        let css = crate::css::clip_path_value::computed_css(s, crate::css::clip_path_value::Lengths {
            font_px: s.font_size_px(16.0, 16.0) / zoom, root_font_px: 16.0, viewport: None });
        crate::css::zoom::zoom_declared_value("clip-path", &css, zoom, zoom).unwrap_or(css)
    });
    insert!("text-shadow", transition_text_shadow(&s.text_shadow));
    insert!("font-size",
        format!("{}px", s.font_size_px(16.0, 16.0)),
    );
    insert!("font-weight", s.font.font_weight.value().to_string());
    insert!("font-style", crate::dom::computed_style::serialize_font_style(&s.font));
    insert!("width", transition_length(&s.box_.width));
    insert!("height", transition_length(&s.box_.height));
    insert!("min-width", transition_length(&s.box_.min_width));
    insert!("min-height", transition_length(&s.box_.min_height));
    insert!("max-width", transition_length(&s.box_.max_width));
    insert!("max-height", transition_length(&s.box_.max_height));
    insert!("margin-top", transition_length(&s.spacing.margin_top));
    insert!("margin-right", transition_length(&s.spacing.margin_right));
    insert!("margin-bottom", transition_length(&s.spacing.margin_bottom));
    insert!("margin-left", transition_length(&s.spacing.margin_left));
    insert!("padding-top", transition_length(&s.spacing.padding_top));
    insert!("padding-right", transition_length(&s.spacing.padding_right));
    insert!("padding-bottom",
        transition_length(&s.spacing.padding_bottom),
    );
    insert!("padding-left", transition_length(&s.spacing.padding_left));
    insert!("top", transition_length(&s.box_.top));
    insert!("right", transition_length(&s.box_.right));
    insert!("bottom", transition_length(&s.box_.bottom));
    insert!("left", transition_length(&s.box_.left));
    insert!("border-top-width",
        transition_length(&s.border.border_top_width),
    );
    insert!("border-right-width",
        transition_length(&s.border.border_right_width),
    );
    insert!("border-bottom-width",
        transition_length(&s.border.border_bottom_width),
    );
    insert!("border-left-width",
        transition_length(&s.border.border_left_width),
    );
    insert!("border-radius", transition_length(&s.border.border_radius));
    insert!("border-top-left-radius",
        transition_radius_pair(&s.border.border_top_left_radius, &s.border.border_top_left_radius_y),
    );
    insert!("border-top-right-radius",
        transition_radius_pair(&s.border.border_top_right_radius, &s.border.border_top_right_radius_y),
    );
    insert!("border-bottom-right-radius",
        transition_radius_pair(
            &s.border.border_bottom_right_radius,
            &s.border.border_bottom_right_radius_y,
        ),
    );
    insert!("border-bottom-left-radius",
        transition_radius_pair(&s.border.border_bottom_left_radius, &s.border.border_bottom_left_radius_y),
    );
    insert!("outline-width",
        transition_length(&s.border.outline_width),
    );
    insert!("outline-offset",
        transition_length(&s.border.outline_offset),
    );
    insert!("outline-style",
        if s.border.outline_auto { "auto".to_string() } else { transition_border_style(s.border.outline_style) },
    );
    insert!("outline-color", color_to_rgba(s.border.outline_color));
    insert!("text-decoration-style",
        transition_text_decoration_style(s.box_.text_decoration_style),
    );
    if let Some(color) = s.box_.text_decoration_color {
        insert!("text-decoration-color", color_to_rgba(color));
    }
    insert!("text-decoration-thickness",
        if s.rare().text_decoration_from_font { "from-font".into() }
        else { transition_length(&s.box_.text_decoration_thickness) },
    );
    // A two-value `caret-color` (css-ui-4 §6.2.1) snapshots both
    // components, so it animates discretely rather than losing the second.
    match (s.text.caret_color, s.text.caret_text_color) {
        (first, Some(second)) => insert!("caret-color",
            format!("{} {}", first.map_or_else(|| "auto".into(), color_to_rgba), color_to_rgba(second))),
        (Some(color), None) => insert!("caret-color", color_to_rgba(color)),
        (None, None) => {}
    }
    insert!("accent-color",
        s.rare()
            .accent_color
            .map(color_to_rgba)
            .unwrap_or_else(|| "auto".into()),
    );
    insert!("column-rule-width",
        transition_length(&s.layout.column_rule_width),
    );
    insert!("column-rule-style",
        transition_border_style(s.layout.column_rule_style),
    );
    insert!("column-rule-color",
        color_to_rgba(s.layout.column_rule_color),
    );
    insert!("letter-spacing",
        transition_length(&s.font.letter_spacing),
    );
    insert!("word-spacing", transition_length(&s.font.word_spacing));
    insert!("line-height", transition_line_height(&s.font.line_height, s.font_size_px(16.0, 16.0)));
    insert!("text-indent", transition_length(&s.text.text_indent));
    insert!("gap", transition_length(&s.layout.gap));
    insert!("row-gap", transition_length(&s.layout.row_gap));
    insert!("column-gap", transition_length(&s.layout.column_gap));
    insert!("flex-basis", transition_length(&s.layout.flex_basis));
    // Integer, number and length-or-keyword longhands serialize only on
    // request, so `transition: all` snapshots stay as cheap as before.
    let mut on_request = |property: &str, value: &dyn Fn() -> String| {
        if requested(property) { insert_requested!(property, value()); }
    };
    on_request("z-index", &|| if s.box_.z_index_is_auto { "auto".into() } else { s.box_.z_index.to_string() });
    on_request("order", &|| s.layout.order.to_string());
    on_request("flex-grow", &|| format_css_number(s.layout.flex_grow));
    on_request("flex-shrink", &|| format_css_number(s.layout.flex_shrink));
    on_request("column-count", &|| s.layout.column_count.map_or_else(|| "auto".into(), |count| count.to_string()));
    on_request("column-width", &|| transition_length(&s.layout.column_width));
    on_request("column-height", &|| transition_length(&s.layout.column_height));
    on_request("font-stretch", &|| format!("{}%", format_css_number(s.font.font_stretch)));
    on_request("text-underline-offset", &|| transition_length(&s.text.text_underline_offset));
    on_request("text-emphasis-color", &|| match s.text.text_emphasis_color {
        None if SYMBOLIC_PAINT => "currentcolor".to_owned(),
        color => color_to_rgba(color.unwrap_or(s.text.color)),
    });
    on_request("shape-margin", &|| transition_length(&s.shape_margin));
    // css-rhythm-1 §2.1: by computed value type (`none` flips discretely).
    on_request("block-step-size", &|| s.rare().block_step_size.as_ref()
        .map_or_else(|| "none".into(), |length| transition_length(length)));
    on_request("tab-size", &|| match &s.text.tab_size {
        crate::types::TabSize::Number(number) => format_css_number(*number),
        crate::types::TabSize::Length(length) => transition_length(length),
    });
    on_request("vertical-align", &|| {
        crate::dom::computed_style::serialize_vertical_align(&s.box_.vertical_align, &transition_length)
    });
    on_request("object-position", &|| format!("{} {}",
        transition_length(&s.box_.object_position_x), transition_length(&s.box_.object_position_y)));
    on_request("background-size", &|| background_layer_list(s, &[0], |layer| {
        let (size, w, h) = match layer {
            Some(layer) => (layer.size, &layer.size_w, &layer.size_h),
            None => (s.background.background_size, &s.background.background_size_w, &s.background.background_size_h),
        };
        match size {
            crate::types::BackgroundSize::Auto => "auto auto".into(),
            crate::types::BackgroundSize::Cover => "cover".into(),
            crate::types::BackgroundSize::Contain => "contain".into(),
            crate::types::BackgroundSize::Explicit => format!("{} {}", transition_length(w), transition_length(h)),
        }
    }));
    on_request("scrollbar-color", &|| match (s.scrollbar_thumb_color, s.scrollbar_track_color) {
        (Some(thumb), Some(track)) => format!("{} {}", color_to_rgba(thumb), color_to_rgba(track)),
        _ => "auto".into(),
    });
    if requested("border-spacing") {
        insert_requested!("border-spacing", format!("{} {}",
            transition_length(&s.border_spacing_h), transition_length(&s.border_spacing_v)));
    }
    for &property in crate::css::scroll_spacing::ANIMATION_LONGHANDS {
        if !requested(property) { continue; }
        if let Some(value) = scroll_spacing_style_value(s, property) {
            insert_requested!(property, value);
        }
    }
    for &property in crate::dom::computed_style::GRID_LONGHANDS {
        if property == "grid-auto-flow" { continue; } // Shared keyword snapshot below.
        if requested(property) {
            if let Some(value) = crate::dom::computed_style::grid_style_value(s, property, &transition_length) {
                insert_requested!(property, value);
            }
        }
    }
    for &property in crate::dom::computed_style::DISCRETE_STYLE_PROPERTIES {
        if !requested(property) {
            continue;
        }
        if let Some(value) = crate::dom::computed_style::discrete_style_value(s, property) {
            insert_requested!(property, value);
        }
    }
    for &property in DISCRETE_KEYWORD_LONGHANDS {
        if !requested(property) { continue; }
        if let Some(value) = discrete_keyword_value(s, property) {
            insert_requested!(property, value);
        }
    }
    // Unlike common snapshots, paint payloads/defaults are serialized only on
    // demand. Reading a computed initial value never selects its paint source.
    for &property in FILL_STROKE_ANIMATION_LONGHANDS {
        if !requested(property) { continue; }
        let id = crate::css::properties::resolve(property);
        if let Some(value) = crate::css::fill_stroke::value(s, id) {
            insert_requested!(property, crate::css::fill_stroke::serialize(value.as_ref(),
                if SYMBOLIC_PAINT { None } else { Some(s.text.color) }, &transition_length, None));
        }
    }
    m
}

#[cfg(test)]
mod animation_style_extraction_tests {
    use super::*;

    #[test]
    fn whitespace_snapshots_keep_all_three_independent_axes() {
        let mut style = ComputedStyle::default();
        apply_property(&mut style, "white-space", "break-spaces nowrap");
        apply_property(&mut style, "text-wrap-style", "balance");
        let requested = |property: &str| matches!(property,
            "white-space-collapse" | "text-wrap-mode" | "text-wrap-style");
        let expected: HashMap<String, String> = [
            ("white-space-collapse", "break-spaces"),
            ("text-wrap-mode", "nowrap"), ("text-wrap-style", "balance"),
        ].into_iter().map(|(k, v)| (k.into(), v.into())).collect();
        assert_eq!(extract_animation_style_for(&style, requested), expected);
        let transition = extract_transitionable_style_for(&style, requested);
        for (property, value) in &expected {
            assert_eq!(transition.get(property), Some(value));
            assert!(transition_values_are_discrete(property, value, "auto"));
        }
        assert!(!transition.contains_key("white-space"));
        assert!(!transition.contains_key("text-wrap"));
        apply_property(&mut style, "text-wrap-mode", "wrap");
        let next = extract_keyframe_style_for(&style, requested);
        assert_eq!(next["white-space-collapse"], "break-spaces");
        assert_eq!(next["text-wrap-mode"], "wrap");
        assert_eq!(next["text-wrap-style"], "balance");
    }

    #[test]
    fn decoration_animation_keeps_font_keyword_identity_and_discrete_endpoints() {
        let property = "text-decoration-thickness";
        let mut style = ComputedStyle::default();
        apply_property(&mut style, property, "from-font");
        let requested = |name: &str| name == property;
        assert_eq!(extract_animation_style_for(&style, requested)[property], "from-font");
        assert_eq!(extract_transitionable_style_for(&style, requested)[property], "from-font");
        assert!(extract_animation_style_for(&style, |_| false).is_empty());
        for (from, to) in [("from-font", "2px"), ("auto", "10%"), ("from-font", "auto")] {
            assert!(transition_values_are_discrete(property, from, to));
            assert_eq!(interpolate_property_value(property, from, to, 0.25), from);
            assert_eq!(interpolate_property_value(property, from, to, 0.5), to);
        }
        assert!(!transition_values_are_discrete(property, "10%", "2px"));
        apply_property(&mut style, property, "auto");
        assert_eq!(extract_animation_style_for(&style, requested)[property], "auto");
    }

    fn complex_style() -> ComputedStyle {
        let mut style = ComputedStyle::default();
        for (property, value) in [
            ("opacity", "0.35"), ("color", "rgba(12,34,56,0.5)"),
            ("background-color", "rgb(80,90,100)"),
            ("background-position", "25% 2em"),
            ("width", "calc(25% + 3em)"), ("height", "min(20vh, 80px)"),
            ("min-width", "min-content"), ("max-height", "clamp(10px, 20vh, 90px)"),
            ("font-size", "1.5em"), ("margin-left", "auto"), ("padding-top", "2rem"),
            ("border-radius", "20% / 3px"), ("outline", "2px dotted green"),
            ("transform", "translate(25%, -3px) rotate(12deg)"),
            ("transform-origin", "25% 2em 3px"), ("perspective-origin", "left bottom"),
            ("filter", "blur(2px) brightness(0.8)"), ("backdrop-filter", "contrast(1.2)"),
            ("display", "inline-flex"), ("content-visibility", "auto"),
            ("pointer-events", "visiblePainted"), ("cursor", "crosshair"),
            ("user-select", "all"), ("resize", "inline"),
            ("white-space", "pre-wrap"), ("text-align", "end"),
            ("overflow-x", "hidden"), ("object-fit", "contain"),
            ("grid-auto-flow", "column dense"), ("letter-spacing", "0.1em"),
            ("gap", "2rem"), ("flex-basis", "max-content"),
            ("text-decoration-thickness", "3px"), ("accent-color", "purple"),
        ] { apply_property(&mut style, property, value); }
        style.svg_fill = Some(Color::rgb(10, 20, 30));
        style.svg_stroke = Some(Color::rgb(40, 50, 60));
        style.text.caret_color = Some(Color::rgb(70, 80, 90));
        style.box_.text_decoration_color = Some(Color::rgb(100, 110, 120));
        style.effects.box_shadow = vec![BoxShadow {
            offset_x: -1.25, offset_y: 2.5, blur: 3.75, spread: -0.5,
            color: Color::rgb(130, 140, 150), inset: true, current_color: false,
        }];
        style.text_shadow = std::sync::Arc::from([TextShadow {
            offset_x: -2.25, offset_y: 1.5, blur: 4.0, color: Color::rgb(160, 170, 180),
            current_color: false,
        }]);
        style
    }

    fn assert_filtered(style: &ComputedStyle, requested: &[&str]) {
        let full = extract_transitionable_style_for(style, |_| true);
        let expected: HashMap<_, _> = full.into_iter()
            .filter(|(property, _)| requested.contains(&property.as_str())).collect();
        let actual = extract_animation_style_for(style, |property| requested.contains(&property));
        assert_eq!(actual, expected, "requested {requested:?}");
    }

    #[test]
    fn animation_style_extraction_filtered_matches_full_values_and_mutations() {
        let mut mutated = complex_style();
        mutated.effects.opacity = 0.8;
        mutated.box_.width = CssLength::Cqw(9.0);
        mutated.background.background_position_x = CssLength::Vw(3.0);
        mutated.svg_fill = None;
        mutated.svg_stroke = None;
        mutated.text.caret_color = None;
        mutated.box_.text_decoration_color = None;
        mutated.effects.box_shadow.clear();
        mutated.text_shadow = std::sync::Arc::from([]);
        mutated.rare_mut().transform_origin = None;
        mutated.rare_mut().perspective_origin = None;
        for style in [ComputedStyle::default(), complex_style(), mutated] {
            let full = extract_transitionable_style_for(&style, |_| true);
            assert_eq!(extract_animation_style_for(&style, |_| true), full);
            for property in full.keys() { assert_filtered(&style, &[property.as_str()]); }
            for properties in [
                &[][..], &["unknown-property"][..],
                &["opacity", "transform", "filter", "backdrop-filter", "box-shadow", "text-shadow"][..],
                &["width", "height", "max-height", "border-top-left-radius", "background-position"][..],
                &["transform-origin", "perspective-origin", "white-space", "display"][..],
                &["fill", "stroke", "caret-color", "text-decoration-color", "accent-color"][..],
            ] { assert_filtered(&style, properties); }
        }
        let first = complex_style();
        let mut next = first.clone();
        apply_property(&mut next, "opacity", "0.75");
        apply_property(&mut next, "transform", "none");
        assert_ne!(extract_animation_style_for(&first, |p| p == "opacity" || p == "transform"),
            extract_animation_style_for(&next, |p| p == "opacity" || p == "transform"));
        assert_filtered(&next, &["opacity", "transform"]);
    }

    #[test]
    fn animation_style_extraction_preserves_transition_keyword_only_filtering() {
        let style = complex_style();
        let full = extract_transitionable_style_for(&style, |_| true);
        let calls = std::cell::RefCell::new(Vec::new());
        let actual = extract_transitionable_style_for(&style, |property| {
            calls.borrow_mut().push(property.to_string());
            property == "white-space"
        });
        let mut keywords = vec!["transform-origin", "perspective-origin"];
        keywords.extend_from_slice(&["z-index", "order", "flex-grow", "flex-shrink", "column-count",
            "column-width", "column-height", "font-stretch", "text-underline-offset", "text-emphasis-color",
            "shape-margin", "block-step-size", "tab-size", "vertical-align", "object-position", "background-size",
            "scrollbar-color"]);
        keywords.push("border-spacing");
        keywords.extend_from_slice(crate::css::scroll_spacing::ANIMATION_LONGHANDS);
        keywords.extend_from_slice(&[
            "grid-template-rows", "grid-template-columns", "grid-template-areas",
            "grid-auto-rows", "grid-auto-columns",
        ]);
        keywords.extend_from_slice(crate::dom::computed_style::DISCRETE_STYLE_PROPERTIES);
        keywords.extend_from_slice(DISCRETE_KEYWORD_LONGHANDS);
        keywords.extend_from_slice(FILL_STROKE_ANIMATION_LONGHANDS);
        assert_eq!(*calls.borrow(), keywords.iter().map(|p| p.to_string()).collect::<Vec<_>>());
        let expected = full.into_iter().filter(|(property, _)|
            !keywords.contains(&property.as_str()) || property == "white-space").collect::<HashMap<_, _>>();
        assert_eq!(actual, expected);
        assert!(actual.contains_key("opacity"));
        assert!(actual.contains_key("box-shadow"));
        assert!(actual.contains_key("display"));
        assert!(!actual.contains_key("transform-origin"));
    }

    #[test]
    fn animation_style_extraction_serializes_only_requested_properties() {
        let style = complex_style();
        STYLE_PROPERTIES_SERIALIZED.with(|count| count.set(0));
        let full = extract_transitionable_style_for(&style, |_| true);
        let full_count = STYLE_PROPERTIES_SERIALIZED.with(|count| count.get());
        assert_eq!(full_count, full.len());
        assert!(full_count > 64, "the full extractor must exercise the broad serializer set");
        for requested in [
            &[][..], &["unknown-property"][..], &["opacity"][..],
            &["filter", "text-shadow", "transform-origin", "white-space"][..],
        ] {
            STYLE_PROPERTIES_SERIALIZED.with(|count| count.set(0));
            let actual = extract_animation_style_for(&style, |property| requested.contains(&property));
            let count = STYLE_PROPERTIES_SERIALIZED.with(|count| count.get());
            let expected: HashMap<_, _> = full.iter().filter(|(property, _)| requested.contains(&property.as_str()))
                .map(|(property, value)| (property.clone(), value.clone())).collect();
            assert_eq!(actual, expected);
            assert_eq!(count, expected.len(), "no serializer may run for an unrequested property");
            assert!(count * 16 < full_count, "strict serializer reduction: {count} / {full_count}");
        }
    }
}

#[cfg(test)]
mod text_stroke_animation_tests {
    use super::*;

    #[test]
    fn text_stroke_animation_sparse_snapshots_keep_defaults_and_distinct_svg_paint() {
        let mut style = ComputedStyle::default();
        STYLE_PROPERTIES_SERIALIZED.with(|count| count.set(0));
        assert!(extract_animation_style_for(&style, |_| false).is_empty());
        assert_eq!(STYLE_PROPERTIES_SERIALIZED.with(std::cell::Cell::get), 0);
        assert!(style.rare.is_none());
        style.text.color = Color::rgb(255, 0, 0);
        style.svg_fill = Some(Color::rgb(0, 128, 0));
        style.rare_mut().text_stroke_width = CssLength::Px(2.0);
        style.rare_mut().text_stroke_color = Some(Color::rgb(0, 0, 255));
        STYLE_PROPERTIES_SERIALIZED.with(|count| count.set(0));
        let snapshot = extract_animation_style_for(&style, |property| property.starts_with("-webkit-text-"));
        assert_eq!(snapshot.len(), 3);
        assert_eq!(STYLE_PROPERTIES_SERIALIZED.with(std::cell::Cell::get), 3);
        assert_eq!(snapshot["-webkit-text-stroke-width"], "2px");
        assert_eq!(crate::css::parse_color(&snapshot["-webkit-text-stroke-color"]), Some(Color::rgb(0, 0, 255)));
        assert_eq!(crate::css::parse_color(&snapshot["-webkit-text-fill-color"]), Some(style.text.color));
        let snapshot = extract_animation_style_for(&style, |property| property == "fill" || property == "-webkit-text-fill-color");
        assert_ne!(snapshot["fill"], snapshot["-webkit-text-fill-color"]);
    }

    #[test]
    fn text_stroke_animation_width_is_discrete_and_colors_interpolate() {
        assert!(is_discrete_transition_property("-webkit-text-stroke-width"));
        assert!(transition_values_are_discrete("-webkit-text-stroke-width", "1px", "5px"));
        for (t, expected) in [(0.0, "1px"), (0.499, "1px"), (0.5, "5px"), (1.0, "5px")] {
            assert_eq!(interpolate_property_value("-webkit-text-stroke-width", "1px", "5px", t), expected);
        }
        for property in ["-webkit-text-stroke-color", "-webkit-text-fill-color"] {
            assert!(!is_discrete_transition_property(property));
            let value = interpolate_property_value(property, "rgba(255,0,0,1)", "rgba(0,0,255,1)", 0.5);
            assert_eq!(crate::css::parse_color(&value), Some(Color::rgb(128, 0, 128)), "{value}");
        }
    }

    #[test]
    fn text_stroke_animation_transition_shorthand_does_not_alias_fill_or_svg_stroke() {
        for property in ["-webkit-text-stroke-width", "-webkit-text-stroke-color"] {
            assert!(transition_property_matches("-webkit-text-stroke", property));
            assert!(transition_property_matches("all", property));
        }
        for property in ["-webkit-text-fill-color", "stroke", "stroke-width", "fill", "text-stroke-width"] {
            assert!(!transition_property_matches("-webkit-text-stroke", property), "{property}");
        }
    }
}

fn transition_pointer_events(pointer_events: PointerEvents) -> String {
    pointer_events.css_keyword().to_owned()
}

fn transition_cursor(cursor: CSSCursor) -> String {
    match cursor {
        CSSCursor::Auto => "auto",
        CSSCursor::Default => "default",
        CSSCursor::Pointer => "pointer",
        CSSCursor::Text => "text",
        CSSCursor::Move => "move",
        CSSCursor::Crosshair => "crosshair",
        CSSCursor::Wait => "wait",
        CSSCursor::Help => "help",
        CSSCursor::NotAllowed => "not-allowed",
        CSSCursor::Grab => "grab",
        CSSCursor::Grabbing => "grabbing",
        CSSCursor::Copy => "copy",
        CSSCursor::Cell => "cell",
        CSSCursor::ContextMenu => "context-menu",
        CSSCursor::AllScroll => "all-scroll",
        CSSCursor::ZoomIn => "zoom-in",
        CSSCursor::ZoomOut => "zoom-out",
        CSSCursor::ColResize => "col-resize",
        CSSCursor::RowResize => "row-resize",
        CSSCursor::NResize => "n-resize",
        CSSCursor::EResize => "e-resize",
        CSSCursor::SResize => "s-resize",
        CSSCursor::WResize => "w-resize",
        CSSCursor::NEResize => "ne-resize",
        CSSCursor::NWResize => "nw-resize",
        CSSCursor::SEResize => "se-resize",
        CSSCursor::SWResize => "sw-resize",
        CSSCursor::None => "none",
    }
    .to_string()
}

fn transition_user_select(user_select: UserSelect) -> String {
    match user_select {
        UserSelect::Auto => "auto",
        UserSelect::None => "none",
        UserSelect::Text => "text",
        UserSelect::All => "all",
        UserSelect::Contain => "contain",
    }
    .to_string()
}

fn transition_resize(resize: Resize) -> String {
    match resize {
        Resize::None => "none",
        Resize::Both => "both",
        Resize::Horizontal => "horizontal",
        Resize::Vertical => "vertical",
        Resize::Block => "block",
        Resize::Inline => "inline",
    }
    .to_string()
}

/// A lazy single-property endpoint, also usable for newly requested transitions.
pub(crate) fn scroll_spacing_style_value(style: &ComputedStyle, property: &str) -> Option<String> {
    crate::css::scroll_spacing::animation_value(style, property).map(transition_length)
}

/// `normal` is stored as `auto` and a number as `em`; a bare number
/// re-applies to the same value and interpolates as a `<number>`. A length or
/// percentage computes to an absolute length (CSS 2 §10.8.1), so `em`/`%`
/// forms sample as px of the element's font size.
fn transition_line_height(v: &CssLength, font_px: f32) -> String {
    match v {
        CssLength::Auto => "normal".to_string(),
        CssLength::Em(n) => format!("{n}"),
        other => other.inherited_line_height(font_px)
            .map_or_else(|| transition_length(other), |absolute| transition_length(&absolute)),
    }
}

fn transition_length(v: &CssLength) -> String {
    match v {
        CssLength::Px(n) => format!("{n}px"),
        CssLength::Em(n) => format!("{n}em"),
        CssLength::Rem(n) => format!("{n}rem"),
        CssLength::FontRelative(n, unit) => format!("{n}{}", unit.as_css_str()),
        CssLength::LogicalViewport(n, unit) => format!("{n}{}", unit.as_css_str()),
        CssLength::Percent(n) => format!("{n}%"),
        CssLength::Vw(n) => format!("{n}vw"),
        CssLength::Vh(n) => format!("{n}vh"),
        CssLength::Vmin(n) => format!("{n}vmin"),
        CssLength::Vmax(n) => format!("{n}vmax"),
        CssLength::Cqw(n) => format!("{n}cqw"),
        CssLength::Cqh(n) => format!("{n}cqh"),
        CssLength::Cqi(n) => format!("{n}cqi"),
        CssLength::Cqb(n) => format!("{n}cqb"),
        CssLength::Cqmin(n) => format!("{n}cqmin"),
        CssLength::Cqmax(n) => format!("{n}cqmax"),
        CssLength::Zero => "0px".to_string(),
        CssLength::Auto => "auto".to_string(),
        CssLength::None => "none".to_string(),
        CssLength::Content => "content".to_string(),
        CssLength::MinContent => "min-content".to_string(),
        CssLength::MaxContent => "max-content".to_string(),
        CssLength::FitContent => "fit-content".to_string(),
        CssLength::Stretch => "stretch".to_string(),
        CssLength::Anchor(anchor) => anchor.source().to_owned(),
        CssLength::FitContentArg(_)
        | CssLength::CalcSize(_)
        | CssLength::Calc(_)
        | CssLength::CalcExpr(_)
        | CssLength::Min(_)
        | CssLength::Max(_)
        | CssLength::Clamp(_) => {
            crate::html::serializer::serialize_length(v)
        }
    }
}

pub(super) fn color_to_rgba(c: Color) -> String {
    format!("rgba({},{},{},{:.4})", c.r, c.g, c.b, c.a as f32 / 255.0)
}

fn transition_box_shadow(shadows: &[BoxShadow]) -> String {
    if shadows.is_empty() {
        return "none".to_string();
    }
    shadows
        .iter()
        .map(|shadow| {
            let inset = if shadow.inset { "inset " } else { "" };
            format!(
                "{}{}px {}px {}px {}px {}",
                inset,
                format_css_number(shadow.offset_x),
                format_css_number(shadow.offset_y),
                format_css_number(shadow.blur),
                format_css_number(shadow.spread),
                color_to_rgba(shadow.color)
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn transition_text_shadow(shadows: &[TextShadow]) -> String {
    if shadows.is_empty() {
        return "none".to_string();
    }
    shadows
        .iter()
        .map(|shadow| {
            format!(
                "{}px {}px {}px {}",
                format_css_number(shadow.offset_x),
                format_css_number(shadow.offset_y),
                format_css_number(shadow.blur),
                color_to_rgba(shadow.color)
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn transition_radius_pair(x: &CssLength, y: &CssLength) -> String {
    let x = transition_length(x);
    let y = transition_length(y);
    if x == y { x } else { format!("{x} {y}") }
}

fn transition_border_style(style: BorderStyle) -> String {
    match style {
        BorderStyle::None => "none",
        BorderStyle::Hidden => "hidden",
        BorderStyle::Solid => "solid",
        BorderStyle::Dashed => "dashed",
        BorderStyle::Dotted => "dotted",
        BorderStyle::Double => "double",
        BorderStyle::Groove => "groove",
        BorderStyle::Ridge => "ridge",
        BorderStyle::Inset => "inset",
        BorderStyle::Outset => "outset",
    }
    .to_string()
}

fn transition_text_decoration_style(style: TextDecorationStyle) -> String {
    match style {
        TextDecorationStyle::Solid => "solid",
        TextDecorationStyle::Double => "double",
        TextDecorationStyle::Dotted => "dotted",
        TextDecorationStyle::Dashed => "dashed",
        TextDecorationStyle::Wavy => "wavy",
    }
    .to_string()
}

/// Sample each property's own keyframe intervals (CSS Animations 1).
#[cfg(test)]
pub(crate) fn interpolate_keyframe_stops(stops: &[KeyframeStop], t: f32) -> Vec<(String, String)> {
    interpolate_keyframe_stops_with_easing(stops, t, &EasingFn::Linear)
}

#[cfg(test)]
pub(crate) fn interpolate_keyframe_stops_with_easing(
    stops: &[KeyframeStop],
    t: f32,
    default_easing: &EasingFn,
) -> Vec<(String, String)> {
    interpolate_keyframe_stops_with_context(
        stops,
        t,
        default_easing,
        &TransformSampleContext::default(),
    )
}

pub(crate) fn interpolate_keyframe_stops_with_context(
    stops: &[KeyframeStop],
    t: f32,
    default_easing: &EasingFn,
    context: &TransformSampleContext,
) -> Vec<(String, String)> {
    interpolate_keyframe_stops_by(stops, t, default_easing, &|property, from, to, eased|
        interpolate_property_value_with_context(property, from, to, eased, context))
}

/// [`interpolate_keyframe_stops_with_context`] with the per-pair sampler
/// supplied: `interpolate(property, from, to, eased progress)`.
pub(crate) fn interpolate_keyframe_stops_by(
    stops: &[KeyframeStop],
    t: f32,
    default_easing: &EasingFn,
    interpolate: &dyn Fn(&str, &str, &str, f32) -> String,
) -> Vec<(String, String)> {
    let mut properties = Vec::new();
    for stop in stops {
        for (name, _) in &stop.properties {
            if !properties.contains(&name.as_str()) {
                properties.push(name.as_str());
            }
        }
    }
    properties
        .into_iter()
        .filter_map(|property| {
            let mut track = stops.iter().filter_map(|stop| {
                stop.properties
                    .iter()
                    .find(|(name, _)| name == property)
                    .map(|(_, value)| (stop, value))
            });
            if !t.is_nan() && !(0.0..=1.0).contains(&t) {
                return extrapolated_keyframe_value(property, track.collect(), t, default_easing, interpolate)
                    .map(|value| (property.to_owned(), value));
            }
            let mut from = track.next()?;
            if t < from.0.offset {
                return Some((property.to_owned(), from.1.clone()));
            }
            let mut track = track.peekable();
            while let Some(to) = track.next() {
                if to.0.offset > from.0.offset && (t < to.0.offset || (t == to.0.offset && track.peek().is_none())) {
                    let progress = (t - from.0.offset) / (to.0.offset - from.0.offset);
                    let eased = apply_easing(
                        from.0.timing_fn.as_ref().unwrap_or(default_easing),
                        progress,
                    );
                    return Some((property.to_owned(), interpolate(property, from.1, to.1, eased)));
                }
                from = to;
            }
            Some((property.to_owned(), from.1.clone()))
        })
        .collect()
}

/// Web Animations 1 §5.4.4 for an iteration progress outside [0, 1] (an
/// overshooting effect easing): a property with several keyframes at the
/// end it overshoots keeps that end's first (below 0) or last (above 1)
/// value; otherwise the interval starts at the last keyframe whose offset is
/// at most the progress and below 1 (the first keyframe below 0), and the
/// value extrapolates through it and the next keyframe.
fn extrapolated_keyframe_value(
    property: &str,
    track: Vec<(&KeyframeStop, &String)>,
    t: f32,
    default_easing: &EasingFn,
    interpolate: &dyn Fn(&str, &str, &str, f32) -> String,
) -> Option<String> {
    let (first, last) = (*track.first()?, *track.last()?);
    if t < 0.0 && track.iter().filter(|(stop, _)| stop.offset == 0.0).count() > 1 {
        return Some(first.1.clone());
    }
    if t > 1.0 && track.iter().filter(|(stop, _)| stop.offset == 1.0).count() > 1 {
        return Some(last.1.clone());
    }
    let start = track.iter().rposition(|(stop, _)| stop.offset <= t && stop.offset < 1.0).unwrap_or(0);
    let (Some(from), Some(to)) = (track.get(start), track.get(start + 1)) else {
        return Some(track[start].1.clone());
    };
    if to.0.offset <= from.0.offset {
        return Some(if t < 0.0 { first.1.clone() } else { last.1.clone() });
    }
    let progress = (t - from.0.offset) / (to.0.offset - from.0.offset);
    let eased = apply_easing(from.0.timing_fn.as_ref().unwrap_or(default_easing), progress);
    Some(interpolate(property, from.1, to.1, eased))
}

#[cfg(test)]
mod keyframe_extrapolation_tests {
    use super::*;

    fn stop(offset: f32, value: &str) -> KeyframeStop {
        KeyframeStop { offset, properties: vec![("opacity".into(), value.into())], timing_fn: None, composition: None }
    }

    /// Web Animations 1 §5.4.4: a transformed progress outside [0, 1]
    /// (an overshooting effect easing) extrapolates the first or last
    /// interval; duplicated end keyframes hold that end's value.
    #[test]
    fn progress_outside_the_unit_interval_extrapolates_the_end_intervals() {
        let sample = |stops: &[KeyframeStop], t: f32| interpolate_keyframe_stops(stops, t)[0].1.clone();
        let stops = [stop(0.0, "0.2"), stop(0.5, "0.4"), stop(1.0, "0.6")];
        assert_eq!(sample(&stops, 1.25), "0.7");
        assert_eq!(sample(&stops, -0.25), "0.1");
        assert_eq!(sample(&stops, 1.0), "0.6");
        let doubled = [stop(0.0, "0.2"), stop(1.0, "0.6"), stop(1.0, "0.9")];
        assert_eq!(sample(&doubled, 1.5), "0.9");
        let mut eased = [stop(0.0, "0"), stop(1.0, "1")];
        eased[0].timing_fn = Some(EasingFn::Ease);
        assert_eq!(sample(&eased, 1.5), "1", "ease is flat past its end");
    }
}

/// Snap sampled border, outline and column-rule widths to whole device
/// pixels as computed line widths (css-values-4 §5.1.1). Only absolute `px`
/// samples change; other units keep resolving in layout.
pub(crate) fn snap_line_width_samples(properties: &mut [(String, String)], device_pixel_ratio: f32) {
    for (name, value) in properties.iter_mut() {
        let line_width = matches!(name.as_str(), "outline-width" | "column-rule-width" | "border-width")
            || name.starts_with("border-") && name.ends_with("-width") && !name.starts_with("border-image");
        if !line_width || !value.contains("px") { continue; }
        let mut changed = false;
        let snapped = crate::css::syntax::split_component_values(value).into_iter().map(|token| match crate::css::parse_length_checked(token) {
            Some(CssLength::Px(px)) if px.is_finite() => {
                let snapped = crate::css::apply::snap_as_line_width(px.max(0.0), device_pixel_ratio);
                if snapped != px { changed = true; }
                format!("{}px", format_css_number(snapped))
            }
            _ => token.to_owned(),
        }).collect::<Vec<_>>().join(" ");
        if changed { *value = snapped; }
    }
}

/// Interpolate a named CSS property between two value strings.
#[cfg(test)]
pub(crate) fn interpolate_property_value(prop: &str, from: &str, to: &str, t: f32) -> String {
    interpolate_property_value_with_context(prop, from, to, t, &TransformSampleContext::default())
}

#[derive(Clone, Copy, Default)]
pub(crate) struct TransformSampleContext {
    pub current_color: Option<Color>,
    pub reference_w: f32,
    pub reference_h: f32,
    pub lengths: crate::types::TransformCtx,
    pub viewport_axes: ViewportAxes,
}

const ORIGIN_SAMPLE_CACHE_ENTRIES: usize = 128;
const ORIGIN_SAMPLE_CACHE_SOURCE_BYTES: usize = 1024;
// Origins and spacing share a bounded component-syntax cache. Reference boxes
// and font metrics remain per-sample inputs, never cached resolutions.
thread_local! {
    static ORIGIN_SAMPLE_CACHE: std::cell::RefCell<HashMap<&'static str, HashMap<String, Option<CssValue>>>> =
        std::cell::RefCell::new(HashMap::new());
}

fn parsed_origin_sample(prop: &str, value: &str) -> Option<CssValue> {
    parsed_length_component_sample(prop, value)
}

fn parsed_length_component_sample(prop: &str, value: &str) -> Option<CssValue> {
    let kind = match prop {
        "transform-origin" => "transform-origin",
        "perspective-origin" => "perspective-origin",
        "border-spacing" => "border-spacing",
        _ => return None,
    };
    let cacheable = value.len() <= ORIGIN_SAMPLE_CACHE_SOURCE_BYTES
        && !crate::css::apply::value_needs_substitution(value);
    if cacheable && let Some(parsed) = ORIGIN_SAMPLE_CACHE.with(|cache| {
        cache.borrow().get(kind).and_then(|values| values.get(value)).cloned()
    }) {
        return parsed;
    }
    let parsed = if kind == "transform-origin" {
        crate::css::transform_parse::parse_transform_origin_checked(value)
            .map(|origin| CssValue::TransformOrigin(std::sync::Arc::new(origin)))
    } else if kind == "border-spacing" {
        crate::css::value_parse::parse_border_spacing(value)
            .map(|pair| CssValue::LengthPair(std::sync::Arc::new(pair)))
    } else {
        crate::css::property_defs::parse_object_position_pair(value)
            .map(|(x, y)| CssValue::LengthPair(std::sync::Arc::new([x, y])))
    };
    if cacheable {
        ORIGIN_SAMPLE_CACHE.with(|cache| {
            let mut cache = cache.borrow_mut();
            if cache.values().map(HashMap::len).sum::<usize>() >= ORIGIN_SAMPLE_CACHE_ENTRIES {
                cache.clear();
            }
            cache.entry(kind).or_default().insert(value.to_owned(), parsed.clone());
        });
    }
    parsed
}

fn origin_sample_lengths(value: &CssValue) -> (&CssLength, &CssLength, Option<&CssLength>) {
    match value {
        CssValue::TransformOrigin(origin) => (&origin.x, &origin.y, Some(&origin.z)),
        CssValue::LengthPair(pair) => (&pair[0], &pair[1], None),
        _ => unreachable!("origin samples are checked component values"),
    }
}

pub(crate) fn computed_origin_sample(prop: &str, value: &str, context: &TransformSampleContext) -> Option<String> {
    let parsed = parsed_origin_sample(prop, value)?;
    let (x, y, z) = origin_sample_lengths(&parsed);
    let compute = |value: &CssLength| {
        let mut value = value.clone();
        value.bind_viewport_axes(context.viewport_axes);
        crate::css::compute_length_percentage(&mut value, &|length| length.resolve_vp_in(
            context.lengths.font_px, 0.0, context.lengths.root_font_px,
            context.lengths.viewport_w, context.lengths.viewport_h, context.viewport_axes));
        transition_length(&value)
    };
    let mut result = format!("{} {}", compute(x), compute(y));
    if let Some(z) = z {
        result.push(' ');
        result.push_str(&compute(z));
    }
    Some(result)
}

fn interpolate_origin_sample(prop: &str, from: &str, to: &str, t: f32, context: &TransformSampleContext) -> Option<String> {
    let from = parsed_origin_sample(prop, from)?;
    let to = parsed_origin_sample(prop, to)?;
    let (ax, ay, az) = origin_sample_lengths(&from);
    let (bx, by, bz) = origin_sample_lengths(&to);
    let sample = |a: &CssLength, b: &CssLength, basis| {
        let resolve = |value: &CssLength| value.resolve_vp_in(context.lengths.font_px, basis,
            context.lengths.root_font_px, context.lengths.viewport_w, context.lengths.viewport_h,
            context.viewport_axes);
        format!("{}px", format_css_number(lerp(resolve(a), resolve(b), t)))
    };
    let mut result = format!("{} {}", sample(ax, bx, context.reference_w), sample(ay, by, context.reference_h));
    if let (Some(a), Some(b)) = (az, bz) {
        result.push(' ');
        result.push_str(&sample(a, b, 0.0));
    }
    Some(result)
}

#[cfg(test)]
mod origin_sample_tests {
    use super::*;

    fn context() -> TransformSampleContext {
        TransformSampleContext {
            current_color: None,
            reference_w: 200.0,
            reference_h: 80.0,
            viewport_axes: ViewportAxes::Horizontal,
            lengths: TransformCtx {
                font_px: 40.0,
                root_font_px: 20.0,
                viewport_w: 800.0,
                viewport_h: 600.0,
            },
        }
    }

    #[test]
    fn origin_samples_normalize_axes_depth_and_easing_overshoot() {
        let ctx = context();
        assert_eq!(interpolate_origin_sample("transform-origin", "left top", "right bottom -20px", 0.25, &ctx).as_deref(), Some("50px 20px -5px"));
        assert_eq!(interpolate_origin_sample("perspective-origin", "left top", "right 10px bottom 1em", 0.5, &ctx).as_deref(), Some("95px 20px"));
        assert_eq!(interpolate_origin_sample("transform-origin", "0px top", "100px top", 1.2, &ctx).as_deref(), Some("120px 0px 0px"));
    }

    #[test]
    fn origin_samples_resolve_nonlinear_endpoints_before_interpolation() {
        let mut ctx = context();
        ctx.reference_w = 100.0;
        assert_eq!(interpolate_origin_sample("transform-origin", "min(100%,60px) top", "min(100%,200px) top", 0.5, &ctx).as_deref(), Some("80px 0px 0px"));
    }

    #[test]
    fn origin_samples_capture_font_metrics_without_freezing_percentages() {
        let mut ctx = context();
        let computed = computed_origin_sample("transform-origin", "calc(50% + 1em) top calc(1rem - 1em)", &ctx).unwrap();
        ctx.lengths.font_px = 10.0;
        ctx.reference_w = 300.0;
        assert_eq!(interpolate_origin_sample("transform-origin", &computed, &computed, 0.5, &ctx).as_deref(), Some("190px 0px -20px"));
    }

    #[test]
    fn origin_sample_cache_shares_values_and_remains_bounded() {
        ORIGIN_SAMPLE_CACHE.with(|cache| cache.borrow_mut().clear());
        let Some(CssValue::TransformOrigin(a)) = parsed_origin_sample("transform-origin", "left top") else { panic!("valid origin") };
        let Some(CssValue::TransformOrigin(b)) = parsed_origin_sample("transform-origin", "left top") else { panic!("valid origin") };
        assert!(std::sync::Arc::ptr_eq(&a, &b));
        for index in 0..(ORIGIN_SAMPLE_CACHE_ENTRIES * 2) {
            assert!(parsed_origin_sample("transform-origin", &format!("{index}px top")).is_some());
        }
        ORIGIN_SAMPLE_CACHE.with(|cache| assert!(cache.borrow().values().map(HashMap::len).sum::<usize>() <= ORIGIN_SAMPLE_CACHE_ENTRIES));
        let before = ORIGIN_SAMPLE_CACHE.with(|cache| cache.borrow().values().map(HashMap::len).sum::<usize>());
        let long = format!("{}left top", " ".repeat(ORIGIN_SAMPLE_CACHE_SOURCE_BYTES));
        assert!(parsed_origin_sample("transform-origin", &long).is_some());
        ORIGIN_SAMPLE_CACHE.with(|cache| assert_eq!(cache.borrow().values().map(HashMap::len).sum::<usize>(), before));
    }

    #[test]
    fn origin_logical_viewport_axes_reuse_cached_ast_with_changed_context() {
        let source = "calc(50% + 1vi) 2vb 1dvi";
        let Some(CssValue::TransformOrigin(original)) = parsed_origin_sample("transform-origin", source)
            else { panic!("valid logical origin"); };
        let mut ctx = context();
        for (axes, width, height, expected) in [
            (ViewportAxes::Horizontal, 800.0, 600.0, "108px 12px 8px"),
            (ViewportAxes::Vertical, 800.0, 600.0, "106px 16px 6px"),
            (ViewportAxes::Vertical, 1000.0, 400.0, "104px 20px 4px"),
            (ViewportAxes::Horizontal, 800.0, 600.0, "108px 12px 8px"),
        ] {
            ctx.viewport_axes = axes;
            ctx.lengths.viewport_w = width;
            ctx.lengths.viewport_h = height;
            assert_eq!(interpolate_origin_sample("transform-origin", source, source, 0.5, &ctx).as_deref(), Some(expected));
            let Some(CssValue::TransformOrigin(cached)) = parsed_origin_sample("transform-origin", source)
                else { panic!("cached logical origin"); };
            assert!(std::sync::Arc::ptr_eq(&original, &cached));
            assert!(cached.x.has_logical_viewport());
        }
        ctx.viewport_axes = ViewportAxes::Vertical;
        let captured = computed_origin_sample("transform-origin", source, &ctx).unwrap();
        ctx.viewport_axes = ViewportAxes::Horizontal;
        ctx.lengths.viewport_w = 1000.0;
        ctx.lengths.viewport_h = 400.0;
        assert_eq!(interpolate_origin_sample("transform-origin", &captured, &captured, 0.5, &ctx).as_deref(), Some("106px 16px 6px"));
        assert_eq!(interpolate_origin_sample("perspective-origin", "1vi 2vb", "1vi 2vb", 0.5, &ctx).as_deref(), Some("10px 8px"));
    }

    #[test]
    fn origin_logical_viewport_transform_matrix_fallback_uses_sampling_axes() {
        let mut ctx = context();
        for (axes, x) in [(ViewportAxes::Horizontal, 40.0),
            (ViewportAxes::Vertical, 30.0), (ViewportAxes::Horizontal, 40.0)] {
            ctx.viewport_axes = axes;
            let sample = interpolate_property_value_with_context("transform",
                "translateX(10vi)", "rotate(0deg)", 0.5, &ctx);
            let mut style = ComputedStyle::default();
            style.effects.css_transform = crate::css::parse_css_transform_checked(&sample).unwrap();
            let matrix = crate::renderer::display_list_builder::compute_transform_matrix_raw(
                &style, ctx.reference_w, ctx.reference_h, &ctx.lengths);
            assert!((matrix[4] - x).abs() < 0.00001, "{sample}: {} != {x}", matrix[4]);
        }
    }

    #[test]
    fn transition_math_snapshot_retains_contextual_units() {
        let length = crate::css::parse_length("min(50%,6em)");
        let snapshot = transition_length(&length);
        let parsed = crate::css::parse_length(&snapshot);
        assert_eq!(parsed.resolve_vp(20.0, 200.0, 20.0, 800.0, 600.0), 100.0);
        let snapshot = transition_length(&crate::css::parse_length("calc(1rem - 2em)"));
        assert_eq!(crate::css::parse_length(&snapshot).resolve_vp(40.0, 0.0, 20.0, 800.0, 600.0), -60.0);
    }
}

/// css-ui-4 §6.2.1 two-value `caret-color` (`[auto | <color>]{1,2}`)
/// animates by computed value: component-wise, with an omitted second
/// component meaning `auto`. Colours interpolate as single `caret-color`
/// values do; `auto` against a colour has no interpolation (WPT
/// `caret-color-interpolation`: `auto` to `green` is discrete), which makes
/// the whole value discrete. `None` leaves one-value pairs to the colour path.
fn interpolate_two_value_caret_color(from: &str, to: &str, t: f32, context: &TransformSampleContext)
    -> Option<String>
{
    let split = crate::css::property_defs::split_top_level_whitespace;
    let (a, b) = (split(from.trim()), split(to.trim()));
    if (a.len() < 2 && b.len() < 2) || a.len() > 2 || b.len() > 2 {
        return None;
    }
    fn component<'a>(value: &[&'a str], index: usize) -> &'a str {
        value.get(index).copied().unwrap_or("auto")
    }
    let mut sample = Vec::with_capacity(2);
    for index in 0..2 {
        let (x, y) = (component(&a, index), component(&b, index));
        match (x.eq_ignore_ascii_case("auto"), y.eq_ignore_ascii_case("auto")) {
            (true, true) => sample.push("auto".to_owned()),
            (false, false) => sample.push(interpolate_property_value_with_context("caret-color", x, y, t, context)),
            _ => return Some(discrete_transition_value("caret-color", from, to, t)),
        }
    }
    // The computed value omits a second `auto`.
    if sample[1] == "auto" {
        sample.pop();
    }
    Some(sample.join(" "))
}

/// Whether a two-value `caret-color` pair pits `auto` against a colour in
/// either component; `None` for one-value pairs.
fn two_value_caret_color_is_discrete(from: &str, to: &str) -> Option<bool> {
    let split = crate::css::property_defs::split_top_level_whitespace;
    let (a, b) = (split(from.trim()), split(to.trim()));
    if (a.len() < 2 && b.len() < 2) || a.len() > 2 || b.len() > 2 {
        return None;
    }
    let auto = |value: &[&str], index: usize| value.get(index).is_none_or(|v| v.eq_ignore_ascii_case("auto"));
    Some((0..2).any(|index| auto(&a, index) != auto(&b, index)))
}

pub(crate) fn interpolate_property_value_with_context(
    prop: &str,
    from: &str,
    to: &str,
    t: f32,
    context: &TransformSampleContext,
) -> String {
    if prop == "caret-color" && let Some(sample) = interpolate_two_value_caret_color(from, to, t, context) {
        return sample;
    }
    if is_calc_size_pair(prop, from, to) {
        return interpolate_calc_size_value(from, to, t).unwrap_or_else(|| discrete_transition_value(prop, from, to, t));
    }
    if BACKGROUND_LIST_PROPERTIES.contains(&prop) && let Some(pairs) = repeatable_list_pairs(from, to) {
        if pairs.iter().any(|(a, b)| transition_values_are_discrete(prop, a, b)) {
            return discrete_transition_value(prop, from, to, t);
        }
        return pairs.into_iter().map(|(a, b)| interpolate_property_value_with_context(prop, a, b, t, context))
            .collect::<Vec<_>>().join(", ");
    }
    if prop == "text-decoration-thickness" && transition_values_are_discrete(prop, from, to) {
        return discrete_transition_value(prop, from, to, t);
    }
    if prop == "path-length" {
        let from_length = crate::css::svg_props::parse_path_length(from).flatten();
        let to_length = crate::css::svg_props::parse_path_length(to).flatten();
        if let (Some(from_length), Some(to_length)) = (from_length, to_length) {
            let resolve = |length: &CssLength| length.resolve_vp_in(context.lengths.font_px, 0.0,
                context.lengths.root_font_px, context.lengths.viewport_w, context.lengths.viewport_h,
                context.viewport_axes).max(0.0);
            let value = lerp(resolve(&from_length), resolve(&to_length), t).max(0.0);
            return format!("{}px", format_css_number(value));
        }
        return discrete_transition_value(prop, from, to, t);
    }
    if prop == "border-spacing" {
        return interpolate_border_spacing_value(from, to, t)
            .unwrap_or_else(|| discrete_transition_value(prop, from, to, t));
    }
    if crate::css::scroll_spacing::longhand_is_padding(prop).is_some() {
        return interpolate_scroll_spacing_value(prop, from, to, t)
            .unwrap_or_else(|| discrete_transition_value(prop, from, to, t));
    }
    if prop.starts_with("corner-") && prop.ends_with("-shape")
        && let (Some(from), Some(to)) = (crate::css::corner_shape::parse_shape(from), crate::css::corner_shape::parse_shape(to))
    {
        return crate::css::corner_shape::serialize_shape(super::corner_geometry::interpolate_superellipse(from, to, t));
    }
    if let Some(sample) = interpolate_scalar_value(prop, from, to, t) {
        return sample.unwrap_or_else(|| discrete_transition_value(prop, from, to, t));
    }
    // Digits inside `font-feature-settings` or a URL are not components.
    if DISCRETE_KEYWORD_LONGHANDS.contains(&prop) {
        return discrete_transition_value(prop, from, to, t);
    }
    // Compatibility defines stroke width as discrete, unlike stroke/fill colors.
    if crate::css::box_alignment::is_property(crate::css::properties::resolve(prop)) {
        return discrete_transition_value(prop, from, to, t);
    }
    if crate::dom::computed_style::GRID_LONGHANDS.contains(&prop) {
        return interpolate_grid_tracks(prop, from, to, t)
            .unwrap_or_else(|| discrete_transition_value(prop, from, to, t));
    }
    if matches!(prop, "column-fill" | "-webkit-text-stroke-width" | "paint-order") {
        return discrete_transition_value(prop, from, to, t);
    }
    if matches!(prop, "-webkit-text-stroke-color" | "-webkit-text-fill-color" | "text-emphasis-color") {
        use crate::css::fill_stroke::PaintColor;
        let sample = || {
            let parse = |value| crate::css::text_stroke::parse_color(value)
                .map(|color| color.map_or(PaintColor::CurrentColor, PaintColor::Color));
            let color = paint_color_sample(parse(from)?, parse(to)?, t, context.current_color)?;
            Some(match color {
                PaintColor::CurrentColor => "currentcolor".to_owned(),
                color => color_to_rgba(color.resolve(Color::BLACK)),
            })
        };
        return sample().unwrap_or_else(|| discrete_transition_value(prop, from, to, t));
    }
    if FILL_STROKE_ANIMATION_LONGHANDS.contains(&prop) {
        if is_discrete_transition_property(prop) {
            return discrete_transition_value(prop, from, to, t);
        }
        return interpolate_fill_stroke_value(prop, from, to, t, context.current_color)
            .unwrap_or_else(|| discrete_transition_value(prop, from, to, t));
    }
    if prop == "font-style" {
        if let (Some(from), Some(to)) = (font_style_oblique_degrees(from), font_style_oblique_degrees(to)) {
            let angle = (lerp(from, to, t).clamp(-90.0, 90.0) * 1e4).round() / 1e4;
            return if angle == 0.0 { "normal".into() } else { format!("oblique {}deg", format_css_number(angle)) };
        }
        return if t < 0.5 { from } else { to }.to_owned();
    }
    if prop == "font-weight" {
        if let (Some(from), Some(to)) = (
            crate::css::font::parse_absolute_font_weight_number(from),
            crate::css::font::parse_absolute_font_weight_number(to),
        ) {
            return format_css_number(lerp(from, to, t).clamp(
                crate::css::font::MIN_FONT_WEIGHT, crate::css::font::MAX_FONT_WEIGHT));
        }
        return if t < 0.5 { from } else { to }.to_owned();
    }
    if prop == "font-size-adjust" {
        return crate::css::font_adjust::interpolate_css(from, to, t)
            .unwrap_or_else(|| if t < 0.5 { from } else { to }.to_owned());
    }
    if matches!(prop, "transform-origin" | "perspective-origin") {
        return interpolate_origin_sample(prop, from, to, t, context)
            .unwrap_or_else(|| if t < 0.5 { from } else { to }.to_owned());
    }
    if prop == "rotate" {
        return interpolate_individual_rotation(from, to, t)
            .unwrap_or_else(|| if t < 0.5 { from } else { to }.to_owned());
    }
    if matches!(prop, "translate" | "scale") {
        // `none` is the identity value of the same shape (css-transforms-2 §6).
        return match (individual_transform_sample(prop, from), individual_transform_sample(prop, to)) {
            (Some(a), Some(b)) => {
                // A zero component takes the other side's unit, so
                // `50%` -> `none` stays a percentage.
                let (a, b): (Vec<_>, Vec<_>) = a.split(' ').zip(b.split(' ')).map(|(x, y)| {
                    let single = |v: &str| crate::css::numeric_components(v).into_iter().next()
                        .filter(|n| n.range == (0..v.len())).map(|n| (n.value, n.unit.into_owned()));
                    let zero = |v: &str| single(v).is_some_and(|(value, _)| value == 0.0);
                    let unit = |v: &str| single(v).map(|(_, unit)| unit).unwrap_or_default();
                    if zero(x) && !zero(y) { (format!("0{}", unit(y)), y.to_owned()) }
                    else if zero(y) && !zero(x) { (x.to_owned(), format!("0{}", unit(x))) }
                    else { (x.to_owned(), y.to_owned()) }
                }).unzip();
                interpolate_numeric(&a.join(" "), &b.join(" "), t)
            }
            _ => if t < 0.5 { from } else { to }.to_owned(),
        };
    }
    if prop == "transform" {
        return interpolate_transform_list(from, to, t, context)
            .unwrap_or_else(|| if t < 0.5 { from } else { to }.to_owned());
    }
    // css-shapes-1 §basic-shape-interpolation, shared by `shape-outside`.
    if matches!(prop, "clip-path" | "shape-outside") {
        let lengths = crate::css::clip_path_value::Lengths {
            font_px: context.lengths.font_px, root_font_px: context.lengths.root_font_px,
            viewport: Some((context.lengths.viewport_w, context.lengths.viewport_h)),
        };
        return crate::css::clip_path_value::interpolate(from, to, t, lengths)
            .unwrap_or_else(|| discrete_transition_value(prop, from, to, t));
    }
    if matches!(prop, "box-shadow" | "text-shadow") {
        return crate::css::shadow::interpolate_shadow_css(from, to, prop == "box-shadow", t)
            .unwrap_or_else(|| if t < 0.5 { from } else { to }.to_owned());
    }
    if matches!(prop, "filter" | "backdrop-filter") {
        if let (Some(from_ops), Some(to_ops)) = (
            crate::css::parse_css_filter_checked(from, Color::BLACK),
            crate::css::parse_css_filter_checked(to, Color::BLACK),
        ) {
            if let Some(result) = from_ops.interpolate(&to_ops, t) {
                return result.to_css();
            }
        }
        return if t < 0.5 { from } else { to }.to_owned();
    }
    if prop == "visibility" && (from == "visible" || to == "visible") {
        if t > 0.0 && t < 1.0 {
            return "visible".to_string();
        }
    }
    if matches!(
        prop,
        "opacity" | "fill-opacity" | "stroke-opacity" | "stop-opacity"
    ) {
        let from = parse_css_alpha(from).unwrap_or(1.0);
        let to = parse_css_alpha(to).unwrap_or(from);
        return format_css_number(lerp(from, to, t).clamp(0.0, 1.0));
    }
    interpolate_value(from, to, t)
}

fn individual_transform_value(transform: &CssTransform) -> String {
    match transform.ops.as_slice() {
        [TransformOp::Translate(x, y), TransformOp::TranslateZ(z)] =>
            format!("{} {} {}", transition_length(x), transition_length(y), transition_length(z)),
        [TransformOp::Translate(x, y), ..] => format!("{} {}", transition_length(x), transition_length(y)),
        [TransformOp::Rotate(angle), ..] => format!("{}deg", format_css_number(*angle)),
        [TransformOp::Rotate3d(x, y, z, angle), ..] => format!("{} {} {} {}deg",
            format_css_number(*x), format_css_number(*y), format_css_number(*z), format_css_number(*angle)),
        [TransformOp::Scale(x, y), TransformOp::Matrix3d(m)] =>
            format!("{} {} {}", format_css_number(*x), format_css_number(*y), format_css_number(m[10])),
        [TransformOp::Scale(x, y), ..] => format!("{} {}", format_css_number(*x), format_css_number(*y)),
        _ => "none".to_owned(),
    }
}

/// An individual transform value with every component spelled out (`none`
/// as the identity), so two samples share one component structure:
/// `translate` as three lengths, `scale` as three factors (css-transforms-2
/// §6: a missing z is `0px` or `1`). `rotate` goes through
/// `individual_rotation` instead.
pub(crate) fn individual_transform_sample(prop: &str, value: &str) -> Option<String> {
    let parsed = match prop {
        "translate" => crate::css::parse_individual_translate(value),
        "rotate" => crate::css::parse_individual_rotate(value),
        _ => crate::css::parse_individual_scale(value),
    }?;
    if parsed.ops.is_empty() {
        return Some(match prop { "translate" => "0px 0px 0px", "rotate" => "0deg", _ => "1 1 1" }.to_owned());
    }
    if prop == "translate" {
        // Keep authored units: percentages resolve against the reference box.
        let parts = crate::css::syntax::split_component_values(value.trim());
        return Some(format!("{} {} {}", parts[0], parts.get(1).copied().unwrap_or("0px"),
            parts.get(2).copied().unwrap_or("0px")));
    }
    let value = individual_transform_value(&parsed);
    if prop == "scale" && value.split(' ').count() == 2 {
        return Some(format!("{value} 1"));
    }
    Some(value)
}

/// css-transforms-2 §6.2: a `rotate` value as a unit axis and an angle in
/// degrees; `Some(None)` is `none`. A zero axis is a zero rotation.
fn individual_rotation(value: &str) -> Option<Option<([f64; 3], f64)>> {
    let parsed = crate::css::parse_individual_rotate(value)?;
    Some(match parsed.ops.first() {
        None => None,
        Some(TransformOp::Rotate(angle)) => Some(([0.0, 0.0, 1.0], f64::from(*angle))),
        Some(TransformOp::Rotate3d(x, y, z, angle)) => {
            let [x, y, z] = [f64::from(*x), f64::from(*y), f64::from(*z)];
            let length = (x * x + y * y + z * z).sqrt();
            if length == 0.0 || !length.is_finite() { Some(([0.0, 0.0, 1.0], 0.0)) }
            else { Some(([x / length, y / length, z / length], f64::from(*angle))) }
        }
        Some(_) => return None,
    })
}

fn serialize_rotation(axis: [f64; 3], degrees: f64) -> String {
    let angle = format_css_number(degrees as f32);
    if axis[0].abs() < 1e-9 && axis[1].abs() < 1e-9 {
        return if axis[2] < 0.0 { format!("{}deg", format_css_number(-degrees as f32)) } else { format!("{angle}deg") };
    }
    format!("{} {} {} {angle}deg", format_css_number(axis[0] as f32),
        format_css_number(axis[1] as f32), format_css_number(axis[2] as f32))
}

fn rotation_quaternion(axis: [f64; 3], degrees: f64) -> [f64; 4] {
    let (sin, cos) = (degrees.to_radians() / 2.0).sin_cos();
    [axis[0] * sin, axis[1] * sin, axis[2] * sin, cos]
}

fn quaternion_rotation(q: [f64; 4]) -> String {
    let w = q[3].clamp(-1.0, 1.0);
    let sin = (1.0 - w * w).max(0.0).sqrt();
    if sin < 1e-9 {
        return "0deg".to_owned();
    }
    serialize_rotation([q[0] / sin, q[1] / sin, q[2] / sin], 2.0 * w.acos().to_degrees())
}

fn same_rotation_axis(a: [f64; 3], b: [f64; 3]) -> bool {
    a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 1e-6)
}

/// css-transforms-2 §6 "Interpolation of `rotate`": `none` takes the other
/// side's axis; equal axes interpolate the angle; others slerp quaternions
/// (§"Interpolation of Quaternions").
fn interpolate_individual_rotation(from: &str, to: &str, t: f32) -> Option<String> {
    let (a, b) = (individual_rotation(from)?, individual_rotation(to)?);
    let t = f64::from(t);
    let (a, b) = match (a, b) {
        (None, None) => return Some("0deg".to_owned()),
        (None, Some((axis, angle))) => ((axis, 0.0), (axis, angle)),
        (Some((axis, angle)), None) => ((axis, angle), (axis, 0.0)),
        (Some(a), Some(b)) => (a, b),
    };
    if same_rotation_axis(a.0, b.0) || (a.1 == 0.0 && b.1 == 0.0) {
        return Some(serialize_rotation(a.0, a.1 + (b.1 - a.1) * t));
    }
    if a.1 == 0.0 { return Some(serialize_rotation(b.0, b.1 * t)); }
    if b.1 == 0.0 { return Some(serialize_rotation(a.0, a.1 * (1.0 - t))); }
    let (qa, qb) = (rotation_quaternion(a.0, a.1), rotation_quaternion(b.0, b.1));
    let product = (0..4).map(|i| qa[i] * qb[i]).sum::<f64>().clamp(-1.0, 1.0);
    let q = if product >= 1.0 - 1e-12 { qa } else {
        let theta = product.acos();
        let weight = (t * theta).sin() / (1.0 - product * product).sqrt();
        std::array::from_fn(|i| qa[i] * ((t * theta).cos() - product * weight) + qb[i] * weight)
    };
    Some(quaternion_rotation(q))
}

/// css-transforms-2 §6 addition and accumulation of `rotate`: equal axes add
/// their angles; others compose (base first) as quaternions.
pub(crate) fn add_individual_rotation(base: &str, effect: &str) -> Option<String> {
    let (a, b) = (individual_rotation(base)?, individual_rotation(effect)?);
    let (a, b) = match (a, b) {
        (None, None) => return Some("0deg".to_owned()),
        (None, Some(b)) => return Some(serialize_rotation(b.0, b.1)),
        (Some(a), None) => return Some(serialize_rotation(a.0, a.1)),
        (Some(a), Some(b)) => (a, b),
    };
    if same_rotation_axis(a.0, b.0) || b.1 == 0.0 {
        return Some(serialize_rotation(a.0, a.1 + b.1));
    }
    if a.1 == 0.0 { return Some(serialize_rotation(b.0, b.1)); }
    let (p, q) = (rotation_quaternion(a.0, a.1), rotation_quaternion(b.0, b.1));
    // Hamilton product p·q: q applies to a point first, as in R_base·R_effect.
    let product = [
        p[3] * q[0] + p[0] * q[3] + p[1] * q[2] - p[2] * q[1],
        p[3] * q[1] - p[0] * q[2] + p[1] * q[3] + p[2] * q[0],
        p[3] * q[2] + p[0] * q[1] - p[1] * q[0] + p[2] * q[3],
        p[3] * q[3] - p[0] * q[0] - p[1] * q[1] - p[2] * q[2],
    ];
    Some(quaternion_rotation(product))
}

pub(crate) fn transform_functions(value: &str) -> Option<Vec<(String, Vec<String>)>> {
    // Computed initial transforms are also represented by an empty string.
    if value.trim().is_empty() {
        return Some(Vec::new());
    }
    crate::css::parse_css_transform_checked(value)?;
    if value.trim().eq_ignore_ascii_case("none") {
        return Some(Vec::new());
    }
    let mut rest = value.trim();
    let mut result = Vec::new();
    while !rest.is_empty() {
        let start = rest.find('(')?;
        let name = rest[..start].trim();
        // css-transforms-2 §16 interpolates the 3D functions too (see
        // `interpolate_transform_list`); unknown names stay discrete.
        if !matches!(
            name.to_ascii_lowercase().as_str(),
            "translate"
                | "translatex"
                | "translatey"
                | "translatez"
                | "translate3d"
                | "scale"
                | "scalex"
                | "scaley"
                | "scalez"
                | "scale3d"
                | "rotate"
                | "rotatex"
                | "rotatey"
                | "rotatez"
                | "rotate3d"
                | "skew"
                | "skewx"
                | "skewy"
                | "matrix"
                | "matrix3d"
                | "perspective"
        ) {
            return None;
        }
        let mut depth = 0;
        let end = rest[start..].char_indices().find_map(|(offset, ch)| {
            if ch == '(' {
                depth += 1;
            }
            if ch == ')' {
                depth -= 1;
            }
            (depth == 0).then_some(start + offset)
        })?;
        result.push((
            rest[..start].trim().to_owned(),
            split_transform_args(&rest[start + 1..end])
                .into_iter()
                .map(str::to_owned)
                .collect(),
        ));
        rest = rest[end + 1..].trim();
    }
    Some(result)
}

pub(crate) fn canonical_transform(name: &str, args: &[String]) -> Option<(String, Vec<String>)> {
    crate::css::parse_css_transform_checked(&format!("{name}({})", args.join(", ")))?;
    let first = args.first()?.clone();
    let lower = name.to_ascii_lowercase();
    let zero = "0".to_owned();
    let one = "1".to_owned();
    Some(match lower.as_str() {
        "translatex" => ("translate".into(), vec![first, zero]),
        "translatey" => ("translate".into(), vec![zero, first]),
        "translate" => (
            "translate".into(),
            vec![first, args.get(1).cloned().unwrap_or(zero)],
        ),
        "scalex" => ("scale".into(), vec![first, one]),
        "scaley" => ("scale".into(), vec![one, first]),
        "scale" => (
            "scale".into(),
            vec![first.clone(), args.get(1).cloned().unwrap_or(first)],
        ),
        "rotate" | "rotatez" => ("rotate".into(), args.to_vec()),
        "skew" => (lower, vec![first, args.get(1).cloned().unwrap_or(zero)]),
        "skewx" | "skewy" => (lower, args.to_vec()),
        // css-transforms-2 §16: the 3D primitives.
        "translatez" => ("translate3d".into(), vec!["0px".into(), "0px".into(), first]),
        "translate3d" if args.len() == 3 => (lower, args.to_vec()),
        "scalez" => ("scale3d".into(), vec![one.clone(), one, first]),
        "scale3d" if args.len() == 3 => (lower, args.to_vec()),
        "rotatex" => ("rotate3d".into(), vec![one, zero.clone(), zero, first]),
        "rotatey" => ("rotate3d".into(), vec![zero.clone(), one, zero, first]),
        "rotate3d" if args.len() == 4 => (lower, args.to_vec()),
        "perspective" => (lower, vec![first]),
        _ => return None,
    })
}

/// css-transforms-2 §16: a 2D primitive meeting its 3D form converts to it.
fn promote_transform_primitive(primitive: &(String, Vec<String>), other: &str) -> Option<(String, Vec<String>)> {
    let args = &primitive.1;
    Some(match (primitive.0.as_str(), other) {
        ("translate", "translate3d") => (other.into(), vec![args[0].clone(), args[1].clone(), "0px".into()]),
        ("scale", "scale3d") => (other.into(), vec![args[0].clone(), args[1].clone(), "1".into()]),
        ("rotate", "rotate3d") => (other.into(), vec!["0".into(), "0".into(), "1".into(), args.first()?.clone()]),
        _ => return None,
    })
}

/// A `rotate3d()` primitive as its unit axis and angle in degrees.
fn rotate3d_axis_angle(args: &[String]) -> Option<([f64; 3], f64)> {
    let number = |value: &String| value.trim().parse::<f64>().ok().filter(|value| value.is_finite());
    let [x, y, z] = [number(&args[0])?, number(&args[1])?, number(&args[2])?];
    let angle = crate::css::calc::parse_math_angle_deg(&format!("calc({})", args[3]))
        .or_else(|| (args[3].trim() == "0").then_some(0.0))?;
    let length = (x * x + y * y + z * z).sqrt();
    let axis = if length > 0.0 { [x / length, y / length, z / length] } else { [0.0, 0.0, 1.0] };
    Some((axis, f64::from(angle)))
}

/// css-transforms-2 §16: `perspective()` interpolates its reciprocal depth
/// (Chrome 154: 100px -> 400px gives 160px at 50%); `none` (and a zero
/// identity) is an infinite depth.
fn interpolate_perspective(a: &str, b: &str, t: f32) -> Option<String> {
    let inverse = |value: &str| -> Option<f64> {
        let value = value.trim();
        if value.eq_ignore_ascii_case("none") { return Some(0.0); }
        match crate::css::parse_length(value) {
            CssLength::Px(depth) if depth >= 0.0 => Some(1.0 / f64::from(depth.max(1.0))),
            CssLength::Zero => Some(1.0),
            _ => None,
        }
    };
    let inverse = inverse(a)? + (inverse(b)? - inverse(a)?) * f64::from(t);
    Some(if inverse <= 0.0 { "perspective(none)".into() }
        else { format!("perspective({}px)", format_css_number((1.0 / inverse) as f32)) })
}

/// css-transforms-2 §"Interpolation of 3D matrices": decompose into
/// translation, scale, skew, perspective and a quaternion, interpolate each
/// (the quaternion by spherical linear interpolation) and recompose.
/// Column-major (`m[column * 4 + row]`), as `matrix3d()` lists it.
pub(crate) fn interpolate_matrix4(a: &crate::types::Matrix4, b: &crate::types::Matrix4, t: f32)
    -> Option<crate::types::Matrix4>
{
    let (from, to) = (decompose_matrix4(a)?, decompose_matrix4(b)?);
    let t = f64::from(t);
    let mix = |x: f64, y: f64| x + (y - x) * t;
    let translate: [f64; 3] = std::array::from_fn(|i| mix(from.translate[i], to.translate[i]));
    let scale: [f64; 3] = std::array::from_fn(|i| mix(from.scale[i], to.scale[i]));
    let skew: [f64; 3] = std::array::from_fn(|i| mix(from.skew[i], to.skew[i]));
    let perspective: [f64; 4] = std::array::from_fn(|i| mix(from.perspective[i], to.perspective[i]));
    let (qa, qb) = (from.quaternion, to.quaternion);
    let product = (0..4).map(|i| qa[i] * qb[i]).sum::<f64>().clamp(-1.0, 1.0);
    let quaternion: [f64; 4] = if product.abs() >= 1.0 - 1e-12 { qa } else {
        let theta = product.acos();
        let weight = (t * theta).sin() / (1.0 - product * product).sqrt();
        std::array::from_fn(|i| qa[i] * ((t * theta).cos() - product * weight) + qb[i] * weight)
    };
    recompose_matrix4(&Decomposed4 { translate, scale, skew, perspective, quaternion })
}

/// css-transforms-2 §"Recomposing to a 3D matrix".
pub(crate) fn recompose_matrix4(d: &Decomposed4) -> Option<crate::types::Matrix4> {
    let Decomposed4 { translate, scale, skew, perspective, quaternion } = d;
    let identity: [f64; 16] = std::array::from_fn(|index| if index % 5 == 0 { 1.0 } else { 0.0 });
    let mut m = identity;
    for i in 0..4 { m[i * 4 + 3] = perspective[i]; }
    for i in 0..3 {
        for j in 0..4 { m[12 + j] += translate[i] * m[i * 4 + j]; }
    }
    let [x, y, z, w] = *quaternion;
    let mut rotation = identity;
    rotation[0] = 1.0 - 2.0 * (y * y + z * z);
    rotation[1] = 2.0 * (x * y + z * w);
    rotation[2] = 2.0 * (x * z - y * w);
    rotation[4] = 2.0 * (x * y - z * w);
    rotation[5] = 1.0 - 2.0 * (x * x + z * z);
    rotation[6] = 2.0 * (y * z + x * w);
    rotation[8] = 2.0 * (x * z + y * w);
    rotation[9] = 2.0 * (y * z - x * w);
    rotation[10] = 1.0 - 2.0 * (x * x + y * y);
    m = multiply_matrix4_f64(&m, &rotation);
    for (index, value) in [(9, skew[2]), (8, skew[1]), (4, skew[0])] {
        if value != 0.0 {
            let mut shear = identity;
            shear[index] = value;
            m = multiply_matrix4_f64(&m, &shear);
        }
    }
    for i in 0..3 {
        for j in 0..4 { m[i * 4 + j] *= scale[i]; }
    }
    let out: crate::types::Matrix4 = std::array::from_fn(|index| m[index] as f32);
    out.iter().all(|value| value.is_finite()).then_some(out)
}

/// A 4x4 matrix decomposed per css-transforms-2 §"Decomposing a 3D matrix".
pub(crate) struct Decomposed4 {
    pub translate: [f64; 3], pub scale: [f64; 3], pub skew: [f64; 3],
    pub perspective: [f64; 4], pub quaternion: [f64; 4],
}
fn invert_matrix4_f64(m: &[f64; 16]) -> Option<[f64; 16]> {
    // Gauss-Jordan on rows `A[r][c] = m[c * 4 + r]`.
    let mut rows = [[0.0f64; 8]; 4];
    for (r, row) in rows.iter_mut().enumerate() {
        for c in 0..4 { row[c] = m[c * 4 + r]; }
        row[4 + r] = 1.0;
    }
    for column in 0..4 {
        let pivot = (column..4).max_by(|&x, &y| rows[x][column].abs().total_cmp(&rows[y][column].abs()))?;
        if rows[pivot][column].abs() < 1e-12 { return None; }
        rows.swap(column, pivot);
        let divisor = rows[column][column];
        for value in &mut rows[column] { *value /= divisor; }
        for r in 0..4 {
            if r != column {
                let factor = rows[r][column];
                let source = rows[column];
                for (value, source) in rows[r].iter_mut().zip(source) { *value -= factor * source; }
            }
        }
    }
    let mut out = [0.0; 16];
    for c in 0..4 { for r in 0..4 { out[c * 4 + r] = rows[r][4 + c]; } }
    Some(out)
}
pub(crate) fn decompose_matrix4(m: &crate::types::Matrix4) -> Option<Decomposed4> {
    let mut m: [f64; 16] = std::array::from_fn(|index| f64::from(m[index]));
    if m[15] == 0.0 || m.iter().any(|value| !value.is_finite()) { return None; }
    let w = m[15];
    for value in &mut m { *value /= w; }
    let mut perspective_matrix = m;
    perspective_matrix[3] = 0.0;
    perspective_matrix[7] = 0.0;
    perspective_matrix[11] = 0.0;
    perspective_matrix[15] = 1.0;
    let inverse = invert_matrix4_f64(&perspective_matrix)?;
    let perspective = if m[3] != 0.0 || m[7] != 0.0 || m[11] != 0.0 {
        let rhs = [m[3], m[7], m[11], m[15]];
        // rhs · (P⁻¹)ᵀ, the spec's multVecMatrix with the transposed inverse.
        std::array::from_fn(|i| (0..4).map(|j| rhs[j] * inverse[i * 4 + j]).sum())
    } else { [0.0, 0.0, 0.0, 1.0] };
    let translate = [m[12], m[13], m[14]];
    let mut row: [[f64; 3]; 3] = std::array::from_fn(|i| std::array::from_fn(|j| m[i * 4 + j]));
    let length = |v: &[f64; 3]| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    let dot = |a: &[f64; 3], b: &[f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let combine = |a: &[f64; 3], b: &[f64; 3], scale: f64| -> [f64; 3] { std::array::from_fn(|i| a[i] + scale * b[i]) };
    let normalize = |v: &[f64; 3]| -> Option<[f64; 3]> {
        let l = length(v);
        (l > 0.0).then(|| std::array::from_fn(|i| v[i] / l))
    };
    let mut scale = [0.0; 3];
    let mut skew = [0.0; 3];
    scale[0] = length(&row[0]);
    row[0] = normalize(&row[0])?;
    skew[0] = dot(&row[0], &row[1]);
    row[1] = combine(&row[1], &row[0], -skew[0]);
    scale[1] = length(&row[1]);
    row[1] = normalize(&row[1])?;
    skew[0] /= scale[1];
    skew[1] = dot(&row[0], &row[2]);
    row[2] = combine(&row[2], &row[0], -skew[1]);
    skew[2] = dot(&row[1], &row[2]);
    row[2] = combine(&row[2], &row[1], -skew[2]);
    scale[2] = length(&row[2]);
    row[2] = normalize(&row[2])?;
    skew[1] /= scale[2];
    skew[2] /= scale[2];
    let cross = [row[1][1] * row[2][2] - row[1][2] * row[2][1],
        row[1][2] * row[2][0] - row[1][0] * row[2][2],
        row[1][0] * row[2][1] - row[1][1] * row[2][0]];
    if dot(&row[0], &cross) < 0.0 {
        for i in 0..3 {
            scale[i] = -scale[i];
            for value in &mut row[i] { *value = -*value; }
        }
    }
    let quaternion = quaternion_from_rotation(row);
    Some(Decomposed4 { translate, scale, skew, perspective, quaternion })
}

fn quaternion_from_rotation(matrix: [[f64; 3]; 3]) -> [f64; 4] {
    // Use a substantial component as the divisor. A half-turn has a zero
    // scalar component, so its spatial signs come from the symmetric products.
    let diagonal = [matrix[0][0], matrix[1][1], matrix[2][2]];
    let trace = diagonal.iter().sum::<f64>();
    let skew = [
        matrix[1][2] - matrix[2][1],
        matrix[2][0] - matrix[0][2],
        matrix[0][1] - matrix[1][0],
    ];
    let mut quaternion = [0.0; 4];
    if trace > 0.0 {
        quaternion[3] = 0.5 * (1.0 + trace).sqrt();
        let divisor = 4.0 * quaternion[3];
        for (value, component) in quaternion[..3].iter_mut().zip(skew) {
            *value = component / divisor;
        }
    } else {
        let axis = (1..3).fold(0, |best, index| {
            if diagonal[index] > diagonal[best] { index } else { best }
        });
        let next = (axis + 1) % 3;
        let last = (axis + 2) % 3;
        quaternion[axis] = 0.5 * (1.0 + diagonal[axis] - diagonal[next] - diagonal[last]).sqrt();
        let divisor = 4.0 * quaternion[axis];
        quaternion[next] = (matrix[axis][next] + matrix[next][axis]) / divisor;
        quaternion[last] = (matrix[axis][last] + matrix[last][axis]) / divisor;
        quaternion[3] = skew[axis] / divisor;
    }
    // The matrix is supplied in f32. Rounding at an exact half-turn can
    // introduce a tiny scalar of either sign. Keep the dominant axis sign
    // in that case and use the positive scalar convention elsewhere.
    if quaternion[3].abs() <= f64::from(f32::EPSILON) {
        quaternion[3] = 0.0;
    } else if quaternion[3] < 0.0 {
        quaternion = quaternion.map(|value| -value);
    }
    let length = quaternion.iter().map(|value| value * value).sum::<f64>().sqrt();
    quaternion.map(|value| value / length)
}
fn multiply_matrix4_f64(a: &[f64; 16], b: &[f64; 16]) -> [f64; 16] {
    std::array::from_fn(|index| {
        let (column, row) = (index / 4, index % 4);
        (0..4).map(|k| a[k * 4 + row] * b[column * 4 + k]).sum()
    })
}
fn serialize_matrix3d(m: &crate::types::Matrix4) -> String {
    format!("matrix3d({})", m.iter().map(|value| format_css_number(*value)).collect::<Vec<_>>().join(", "))
}

fn interpolate_transform_list(
    from: &str,
    to: &str,
    t: f32,
    context: &TransformSampleContext,
) -> Option<String> {
    let mut a = transform_functions(from)?;
    let mut b = transform_functions(to)?;
    if a.is_empty() && b.is_empty() {
        return Some("none".into());
    }
    while a.len() < b.len() {
        let (name, args) = &b[a.len()];
        let identity = if name.eq_ignore_ascii_case("matrix") {
            "matrix(1, 0, 0, 1, 0, 0)".into()
        } else if name.eq_ignore_ascii_case("matrix3d") {
            "matrix3d(1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1)".into()
        } else {
            transform_identity(&format!("{name}({})", args.join(", ")))
        };
        a.push(transform_functions(&identity)?.into_iter().next()?);
    }
    while b.len() < a.len() {
        let (name, args) = &a[b.len()];
        let identity = if name.eq_ignore_ascii_case("matrix") {
            "matrix(1, 0, 0, 1, 0, 0)".into()
        } else if name.eq_ignore_ascii_case("matrix3d") {
            "matrix3d(1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1)".into()
        } else {
            transform_identity(&format!("{name}({})", args.join(", ")))
        };
        b.push(transform_functions(&identity)?.into_iter().next()?);
    }
    let serialize = |(name, args): &(String, Vec<String>)| format!("{name}({})", args.join(", "));
    let mut result = Vec::new();
    let matrix4 = |ops: &[(String, Vec<String>)]| -> Option<(crate::types::Matrix4, bool)> {
        let value = ops.iter().map(&serialize).collect::<Vec<_>>().join(" ");
        let mut style = ComputedStyle::default();
        style.text.writing_mode = if context.viewport_axes == ViewportAxes::Vertical {
            WritingMode::VerticalRL
        } else { WritingMode::HorizontalTB };
        style.effects.css_transform = crate::css::parse_css_transform_checked(&value)?;
        Some((crate::renderer::display_list_builder::transform_matrix4(
            &style, context.reference_w, context.reference_h, &context.lengths),
            crate::renderer::transform_3d::has_depth_ops(&style)))
    };
    for i in 0..a.len() {
        let mut ca = canonical_transform(&a[i].0, &a[i].1);
        let mut cb = canonical_transform(&b[i].0, &b[i].1);
        let promoted = match (&ca, &cb) {
            (Some(x), Some(y)) if x.0 != y.0 =>
                (promote_transform_primitive(x, &y.0), promote_transform_primitive(y, &x.0)),
            _ => (None, None),
        };
        match promoted {
            (Some(promoted), _) => ca = Some(promoted),
            (None, Some(promoted)) => cb = Some(promoted),
            (None, None) => {}
        }
        if let (Some(ca), Some(cb)) = (&ca, &cb) && ca.0 == cb.0 && ca.0 == "perspective" {
            result.push(interpolate_perspective(&ca.1[0], &cb.1[0], t)?);
            continue;
        }
        if let (Some(ca), Some(cb)) = (&ca, &cb) && ca.0 == cb.0 && ca.0 == "rotate3d" {
            let ((axis_a, angle_a), (axis_b, angle_b)) = (rotate3d_axis_angle(&ca.1)?, rotate3d_axis_angle(&cb.1)?);
            let same_axis = axis_a.iter().zip(&axis_b).all(|(x, y)| (x - y).abs() < 1e-6);
            if same_axis || angle_a == 0.0 || angle_b == 0.0 {
                let axis = if same_axis || angle_b == 0.0 { axis_a } else { axis_b };
                let axis = if angle_a == 0.0 && !same_axis { axis_b } else { axis };
                let angle = format!("{}deg", format_css_number((angle_a + (angle_b - angle_a) * f64::from(t)) as f32));
                let name = a[i].0.to_ascii_lowercase();
                result.push(if name == b[i].0.to_ascii_lowercase() && matches!(name.as_str(), "rotatex" | "rotatey") {
                    format!("{}({angle})", a[i].0)
                } else {
                    format!("rotate3d({}, {angle})", axis.map(|value| format_css_number(value as f32)).join(", "))
                });
            } else {
                // Different axes: this pair interpolates through its matrices.
                let (ma, _) = matrix4(&a[i..=i])?;
                let (mb, _) = matrix4(&b[i..=i])?;
                result.push(serialize_matrix3d(&interpolate_matrix4(&ma, &mb, t)?));
            }
            continue;
        }
        if let (Some(ca), Some(cb)) = (ca, cb) {
            if ca.0 == cb.0 {
                // Preserve the original spelling when no primitive conversion is needed.
                let (left, right) =
                    if a[i].0.eq_ignore_ascii_case(&b[i].0) && a[i].1.len() == b[i].1.len() {
                        (serialize(&a[i]), serialize(&b[i]))
                    } else {
                        (serialize(&ca), serialize(&cb))
                    };
                let left_args = transform_functions(&left)?.into_iter().next()?.1;
                let right_args = transform_functions(&right)?.into_iter().next()?.1;
                let args = left_args
                    .iter()
                    .zip(&right_args)
                    .map(|(a, b)| {
                        if ca.0 == "translate" && (a.contains("calc(") || b.contains("calc(")) {
                            format!(
                                "calc(({a}) * {} + ({b}) * {})",
                                format_css_number(1.0 - t),
                                format_css_number(t)
                            )
                        } else if matches!(ca.0.as_str(), "rotate" | "skew" | "skewx" | "skewy") {
                            let angle = |value: &str| {
                                crate::css::calc::parse_math_angle_deg(&format!("calc({value})"))
                            };
                            match (angle(a), angle(b)) {
                                (Some(a), Some(b)) => {
                                    format!("{}deg", format_css_number(lerp(a, b, t)))
                                }
                                _ => interpolate_numeric(a, b, t),
                            }
                        } else {
                            interpolate_numeric(a, b, t)
                        }
                    })
                    .collect::<Vec<_>>();
                let name = left.split('(').next()?;
                result.push(format!("{name}({})", args.join(", ")));
                continue;
            }
        }
        let matrix = |ops: &[(String, Vec<String>)]| {
            let value = ops.iter().map(&serialize).collect::<Vec<_>>().join(" ");
            let mut style = ComputedStyle::default();
            style.text.writing_mode = if context.viewport_axes == ViewportAxes::Vertical {
                WritingMode::VerticalRL
            } else { WritingMode::HorizontalTB };
            style.effects.css_transform = crate::css::parse_css_transform_checked(&value)?;
            Some(
                crate::renderer::display_list_builder::compute_transform_matrix_raw(
                    &style,
                    context.reference_w,
                    context.reference_h,
                    &context.lengths,
                ),
            )
        };
        // Equal matrix primitives decompose only this pair. A mismatched
        // function still collapses the rest of both lists (CSS Transforms §9).
        let matching_matrices = a[i].0.eq_ignore_ascii_case(&b[i].0)
            && (a[i].0.eq_ignore_ascii_case("matrix") || a[i].0.eq_ignore_ascii_case("matrix3d"));
        let end = if matching_matrices { i + 1 } else { a.len() };
        let from = &a[i..end];
        let to = &b[i..end];
        let (from4, from_3d) = matrix4(from)?;
        let (to4, to_3d) = matrix4(to)?;
        if from_3d || to_3d {
            result.push(serialize_matrix3d(&interpolate_matrix4(&from4, &to4, t)?));
        } else {
            let m = interpolate_transform_matrices(matrix(from)?, matrix(to)?, t)?;
            result.push(format!(
                "matrix({})",
                m.into_iter()
                    .map(format_css_number)
                    .collect::<Vec<_>>()
                    .join(",")
            ));
        }
        if !matching_matrices { break; }
    }
    Some(result.join(" "))
}

// CSS Transforms 1: decompose only the unmatched suffix, preserving turns in
// matching rotate functions and resolving relative lengths at sampling time.
fn interpolate_transform_matrices(a: [f32; 6], b: [f32; 6], t: f32) -> Option<[f32; 6]> {
    let decompose = |m: [f32; 6]| {
        let det = m[0] * m[3] - m[1] * m[2];
        if !det.is_finite() || det == 0.0 {
            return None;
        }
        let mut sx = m[0].hypot(m[1]);
        let mut sy = m[2].hypot(m[3]);
        if det < 0.0 {
            if m[0] < m[3] {
                sx = -sx;
            } else {
                sy = -sy;
            }
        }
        let angle = (m[1] / sx).atan2(m[0] / sx);
        let (sin, cos) = angle.sin_cos();
        Some([
            m[4],
            m[5],
            sx,
            sy,
            angle,
            (cos * m[0] + sin * m[1]) / sx,
            (-sin * m[0] + cos * m[1]) / sx,
            (cos * m[2] + sin * m[3]) / sy,
            (-sin * m[2] + cos * m[3]) / sy,
        ])
    };
    let mut a = decompose(a)?;
    let mut b = decompose(b)?;
    if (a[2] < 0.0 && b[3] < 0.0) || (a[3] < 0.0 && b[2] < 0.0) {
        a[2] = -a[2];
        a[3] = -a[3];
        a[4] += if a[4] < 0.0 {
            std::f32::consts::PI
        } else {
            -std::f32::consts::PI
        };
    }
    if a[4] == 0.0 {
        a[4] = std::f32::consts::TAU;
    }
    if b[4] == 0.0 {
        b[4] = std::f32::consts::TAU;
    }
    if (a[4] - b[4]).abs() > std::f32::consts::PI {
        if a[4] > b[4] {
            a[4] -= std::f32::consts::TAU;
        } else {
            b[4] -= std::f32::consts::TAU;
        }
    }
    let v: [f32; 9] = std::array::from_fn(|i| lerp(a[i], b[i], t));
    let (sin, cos) = v[4].sin_cos();
    let m = [
        (cos * v[5] - sin * v[6]) * v[2],
        (sin * v[5] + cos * v[6]) * v[2],
        (cos * v[7] - sin * v[8]) * v[3],
        (sin * v[7] + cos * v[8]) * v[3],
        v[0],
        v[1],
    ];
    m.iter().all(|v| v.is_finite()).then_some(m)
}

// Repeatable lists can have a quadratic LCM; bound materialized samples just
// as other animation caches bound their retained input/output payloads.
const MAX_PAINT_ANIMATION_LIST_ITEMS: usize = 4096;

fn paint_repeat_count(a: usize, b: usize) -> Option<usize> {
    if a == 0 || b == 0 { return None; }
    let (mut x, mut y) = (a, b);
    while y != 0 { (x, y) = (y, x % y); }
    let count = (a / x).checked_mul(b)?;
    (count <= MAX_PAINT_ANIMATION_LIST_ITEMS).then_some(count)
}

fn paint_length_sample(a: &CssLength, b: &CssLength, t: f32) -> Option<CssLength> {
    if a == b || t == 0.0 { return Some(a.clone()); }
    if t == 1.0 { return Some(b.clone()); }
    if a.is_auto() || b.is_auto() { return None; }
    Some(CssLength::CalcExpr(Box::new(CalcNode::Add(
        Box::new(CalcNode::Mul(Box::new(CalcNode::Value(a.clone())), 1.0 - t)),
        Box::new(CalcNode::Mul(Box::new(CalcNode::Value(b.clone())), t)),
    ))))
}

fn interpolate_border_spacing_value(from: &str, to: &str, t: f32) -> Option<String> {
    let CssValue::LengthPair(from) = parsed_length_component_sample("border-spacing", from)? else { return None; };
    let CssValue::LengthPair(to) = parsed_length_component_sample("border-spacing", to)? else { return None; };
    let nonnegative = |value| CssLength::Max(Box::new(vec![CssLength::Zero, value]));
    let sample = |axis: usize| {
        // Computed endpoints clamp first (including negative math), then the
        // sampled value clamps again because easing may overshoot its range.
        let value = paint_length_sample(&nonnegative(from[axis].clone()),
            &nonnegative(to[axis].clone()), t)?;
        Some(transition_length(&nonnegative(value)))
    };
    Some(format!("{} {}", sample(0)?, sample(1)?))
}

fn interpolate_scroll_spacing_value(prop: &str, from: &str, to: &str, t: f32) -> Option<String> {
    use crate::css::scroll_spacing;
    let is_padding = scroll_spacing::longhand_is_padding(prop)?;
    let from = scroll_spacing::parse_animation_value(prop, from)?;
    let to = scroll_spacing::parse_animation_value(prop, to)?;
    if from.is_auto() || to.is_auto() {
        return (from == to).then(|| transition_length(&from));
    }
    let endpoint = |value: CssLength| {
        // Numeric functions clamp at computed time when their basis is known.
        // A mixed length-percentage instead retains its used-value range.
        if is_padding && !value.has_percentage() {
            CssLength::Max(Box::new(vec![CssLength::Zero, value]))
        } else if let CssLength::Percent(value) = value {
            CssLength::Percent(if is_padding { value.max(0.0) } else { value })
        } else { value }
    };
    let value = paint_length_sample(&endpoint(from), &endpoint(to), t)?;
    // Easing can overshoot. Keep the result in the property's range without
    // resolving any percentage/font/viewport/container basis during sampling.
    let value = if is_padding { CssLength::Max(Box::new(vec![CssLength::Zero, value])) } else { value };
    Some(transition_length(&value))
}

fn parsed_paint_animation_value(prop: &str, source: &str) -> Option<crate::css::fill_stroke::Declaration> {
    use crate::css::fill_stroke::Declaration;
    crate::css::fill_stroke::parse(prop, source).or_else(|| {
        // SVG's user-unit numbers remain valid on the shared geometry names.
        match prop {
            "stroke-width" => Some(Declaration::StrokeWidths(std::sync::Arc::from([
                crate::css::svg_stroke::parse_distance(source, true)?,
            ]))),
            "stroke-dasharray" => Some(Declaration::DashArray(crate::css::svg_stroke::parse_dasharray(source)?)),
            "stroke-dashoffset" => Some(Declaration::DashOffset(crate::css::svg_stroke::parse_distance(source, false)?)),
            _ => None,
        }
    })
}

fn paint_length_list_sample(a: &[CssLength], b: &[CssLength], t: f32)
    -> Option<std::sync::Arc<[CssLength]>> {
    let count = paint_repeat_count(a.len(), b.len())?;
    (0..count).map(|index| paint_length_sample(&a[index % a.len()], &b[index % b.len()], t))
        .collect::<Option<Vec<_>>>().map(Into::into)
}

fn bounded_paint_opacity(node: CalcNode) -> CalcNode {
    CalcNode::Function(CssMathFunction::Clamp, vec![
        CalcNode::Scalar(0.0, CalcScalarUnit::Number), node,
        CalcNode::Scalar(1.0, CalcScalarUnit::Number),
    ])
}

fn paint_opacity_number(value: &crate::css::fill_stroke::PaintOpacity) -> CalcNode {
    use crate::css::fill_stroke::PaintOpacity;
    match value {
        PaintOpacity::Number(value) => CalcNode::Scalar(*value, CalcScalarUnit::Number),
        PaintOpacity::Calculation(node, percentage) => {
            // Cancel the percentage dimension, not just its numeric scale, so
            // the result can be added to a number-typed endpoint and reparsed.
            let number = if *percentage {
                CalcNode::Quotient(Box::new(node.as_ref().clone()),
                    Box::new(CalcNode::Scalar(100.0, CalcScalarUnit::Percent)))
            } else { node.as_ref().clone() };
            // Opacity animates its clamped computed endpoints, not raw values.
            bounded_paint_opacity(number)
        }
    }
}

fn paint_color_sample(a: crate::css::fill_stroke::PaintColor,
    b: crate::css::fill_stroke::PaintColor, t: f32, current_color: Option<Color>)
    -> Option<crate::css::fill_stroke::PaintColor> {
    use crate::css::fill_stroke::PaintColor;
    if !t.is_finite() { return None; }
    Some(match (a, b) {
        (PaintColor::Color(a), PaintColor::Color(b)) =>
            PaintColor::Color(interpolate_srgb_color(a, b, t)),
        (PaintColor::CurrentColor, PaintColor::CurrentColor) if current_color.is_none() =>
            PaintColor::CurrentColor,
        (a, b) => {
            let current = current_color?;
            PaintColor::Color(interpolate_srgb_color(a.resolve(current), b.resolve(current), t))
        }
    })
}

fn interpolate_fill_stroke_value(prop: &str, from: &str, to: &str, t: f32,
    current_color: Option<Color>) -> Option<String> {
    use crate::css::fill_stroke::{self, Declaration, PaintOpacity, PaintSize};
    if !t.is_finite() { return None; }
    let from = parsed_paint_animation_value(prop, from)?;
    let to = parsed_paint_animation_value(prop, to)?;
    let sampled = match (&from, &to) {
        (Declaration::Colors(target, a), Declaration::Colors(_, b)) => {
            // Stroke-color is by-computed-value, not a repeatable color list.
            if a.len() != b.len() { return None; }
            let colors = a.iter().zip(b.iter()).map(|(a, b)|
                paint_color_sample(*a, *b, t, current_color)).collect::<Option<Vec<_>>>()?;
            Declaration::Colors(*target, colors.into())
        }
        (Declaration::StrokeWidths(a), Declaration::StrokeWidths(b)) => {
            // Unlike dash arrays, stroke-width is by-computed-value.
            if a.len() != b.len() { return None; }
            let widths = a.iter().zip(b.iter()).map(|(a, b)| paint_length_sample(a, b, t))
                .collect::<Option<Vec<_>>>()?;
            Declaration::StrokeWidths(widths.into())
        }
        (Declaration::DashArray(a), Declaration::DashArray(b)) => {
            if a.is_empty() && b.is_empty() { from.clone() }
            else { Declaration::DashArray(paint_length_list_sample(a, b, t)?) }
        }
        (Declaration::DashOffset(a), Declaration::DashOffset(b)) =>
            Declaration::DashOffset(paint_length_sample(a, b, t)?),
        (Declaration::DashCorner(Some(a)), Declaration::DashCorner(Some(b))) =>
            Declaration::DashCorner(Some(paint_length_sample(a, b, t)?)),
        (Declaration::DashCorner(None), Declaration::DashCorner(None)) => from.clone(),
        (Declaration::Opacity(target, PaintOpacity::Number(a)),
            Declaration::Opacity(_, PaintOpacity::Number(b))) =>
            Declaration::Opacity(*target, PaintOpacity::Number(lerp(*a, *b, t).clamp(0.0, 1.0))),
        (Declaration::Opacity(target, a), Declaration::Opacity(_, b)) => {
            let blended = CalcNode::Add(
                Box::new(CalcNode::Mul(Box::new(paint_opacity_number(a)), 1.0 - t)),
                Box::new(CalcNode::Mul(Box::new(paint_opacity_number(b)), t)),
            );
            Declaration::Opacity(*target, PaintOpacity::Calculation(
                std::sync::Arc::new(bounded_paint_opacity(blended)), false))
        }
        (Declaration::Positions(target, a), Declaration::Positions(_, b)) => {
            let count = paint_repeat_count(a.len(), b.len())?;
            let positions = (0..count).map(|i| {
                let (a, b) = (&a[i % a.len()], &b[i % b.len()]);
                Some((paint_length_sample(&a.0, &b.0, t)?, paint_length_sample(&a.1, &b.1, t)?))
            }).collect::<Option<Vec<_>>>()?;
            Declaration::Positions(*target, positions.into())
        }
        (Declaration::Sizes(target, a), Declaration::Sizes(_, b)) => {
            let count = paint_repeat_count(a.len(), b.len())?;
            let sizes = (0..count).map(|i| {
                let (a, b) = (&a[i % a.len()], &b[i % b.len()]);
                if a.mode != b.mode { return None; }
                Some(PaintSize { mode: a.mode,
                    width: paint_length_sample(&a.width, &b.width, t)?,
                    height: paint_length_sample(&a.height, &b.height, t)?,
                })
            }).collect::<Option<Vec<_>>>()?;
            Declaration::Sizes(*target, sizes.into())
        }
        (Declaration::Images(target, a), Declaration::Images(_, b)) => {
            let count = paint_repeat_count(a.len(), b.len())?;
            let images = (0..count).map(|i| {
                let (a, b) = (&a[i % a.len()], &b[i % b.len()]);
                (a == b).then(|| a.clone())
            }).collect::<Option<Vec<_>>>()?;
            Declaration::Images(*target, images.into())
        }
        _ => return None,
    };
    Some(fill_stroke::serialize(&sampled, None, &transition_length, None))
}

#[cfg(test)]
mod scroll_spacing_animation_tests {
    use super::*;

    fn parsed_sample(property: &str, from: &str, to: &str, progress: f32) -> CssLength {
        let value = interpolate_property_value(property, from, to, progress);
        crate::css::scroll_spacing::parse_animation_value(property, &value)
            .unwrap_or_else(|| panic!("invalid sample {property}: {value}"))
    }

    #[test]
    fn scroll_spacing_animation_snapshots_map_axes_and_only_serialize_requests() {
        let mut style = ComputedStyle::default();
        crate::css::apply_property(&mut style, "scroll-margin", "1px 2px 3px 4px");
        crate::css::apply_property(&mut style, "scroll-padding", "auto 20% 3em 4vw");
        crate::css::apply_property(&mut style, "writing-mode", "vertical-rl");
        crate::css::apply_property(&mut style, "direction", "rtl");
        let before = style.clone();
        STYLE_PROPERTIES_SERIALIZED.with(|count| count.set(0));
        assert!(extract_keyframe_style_for(&style, |_| false).is_empty());
        STYLE_PROPERTIES_SERIALIZED.with(|count| assert_eq!(count.get(), 0));
        let values = extract_keyframe_style_for(&style, |name| name == "scroll-padding-inline-start"
            || name == "scroll-margin-block-end");
        assert_eq!(values.len(), 2);
        assert_eq!(values["scroll-padding-inline-start"], "3em");
        assert_eq!(values["scroll-margin-block-end"], "4px");
        STYLE_PROPERTIES_SERIALIZED.with(|count| assert_eq!(count.get(), 2));
        let values = extract_animation_style_for(&style, |name|
            crate::css::scroll_spacing::ANIMATION_LONGHANDS.contains(&name));
        assert_eq!(values.len(), 16);
        assert_eq!(values["scroll-padding-top"], "auto");
        assert_eq!(values["scroll-margin-inline-end"], "1px");
        assert_eq!(values["scroll-padding-block-start"], "20%");
        assert_eq!(style, before);
        assert_eq!(scroll_spacing_style_value(&ComputedStyle::default(), "scroll-padding-left").as_deref(), Some("auto"));
        assert_eq!(scroll_spacing_style_value(&ComputedStyle::default(), "scroll-margin-inline-end").as_deref(), Some("0px"));
    }

    #[test]
    fn scroll_spacing_animation_transition_requests_have_independent_longhand_endpoints() {
        for shorthand in ["scroll-margin", "scroll-padding", "scroll-margin-block",
            "scroll-margin-inline", "scroll-padding-block", "scroll-padding-inline"] {
            let names = crate::css::scroll_spacing::shorthand_longhands(shorthand).unwrap();
            let mut before = ComputedStyle::default();
            let mut after = before.clone();
            crate::css::apply_property(&mut before, shorthand, "2px");
            crate::css::apply_property(&mut after, shorthand, "6px 10px");
            crate::css::finalize_logical(&mut before);
            crate::css::finalize_logical(&mut after);
            let requested = |property: &str| transition_property_matches(shorthand, property);
            let from = extract_transitionable_style_for(&before, requested);
            let to = extract_transitionable_style_for(&after, requested);
            for name in names {
                assert_eq!(from[*name], "2px");
                assert!(!transition_values_are_discrete(name, &from[*name], &to[*name]));
                let sample = parsed_sample(name, &from[*name], &to[*name], 0.25);
                let endpoint = crate::css::scroll_spacing::parse_animation_value(name, &to[*name]).unwrap();
                let expected = 2.0 * 0.75 + endpoint.resolve_vp(16.0, 100.0, 16.0, 800.0, 600.0) * 0.25;
                assert!((sample.resolve_vp(16.0, 100.0, 16.0, 800.0, 600.0) - expected).abs() < 0.001);
            }
            for name in crate::css::scroll_spacing::ANIMATION_LONGHANDS {
                assert_eq!(requested(name), names.contains(name));
                assert_eq!(to.contains_key(*name), names.contains(name));
            }
        }
    }

    #[test]
    fn scroll_spacing_animation_typed_samples_preserve_mixed_context_and_signed_margins() {
        let margin = parsed_sample("scroll-margin-inline-start", "calc(2em - 4px)", "calc(3vw + 8px)", 0.25);
        assert!((margin.resolve_vp(10.0, 0.0, 16.0, 200.0, 100.0) - 15.5).abs() < 0.001);
        assert!((margin.resolve_vp(20.0, 0.0, 16.0, 400.0, 100.0) - 32.0).abs() < 0.001);
        let padding = parsed_sample("scroll-padding-block-end", "calc(10% + 2em)", "30%", 0.5);
        assert!((padding.resolve_vp(10.0, 200.0, 16.0, 800.0, 600.0) - 50.0).abs() < 0.001);
        assert!((padding.resolve_vp(20.0, 400.0, 16.0, 800.0, 600.0) - 100.0).abs() < 0.001);
        let signed = parsed_sample("scroll-margin-left", "-20px", "4px", 0.25);
        assert_eq!(signed.resolve_vp(16.0, 0.0, 16.0, 800.0, 600.0), -14.0);
        let nested = parsed_sample("scroll-padding-top", "min(2em, 20%)", "clamp(1px, 10%, 30px)", 0.5);
        assert_eq!(nested.resolve_vp(10.0, 200.0, 16.0, 800.0, 600.0), 20.0);
    }

    #[test]
    fn scroll_spacing_animation_auto_is_discrete_and_padding_range_survives_math_easing() {
        for name in ["scroll-padding-top", "scroll-padding-inline-start"] {
            assert!(transition_values_are_discrete(name, "auto", "10%"));
            assert_eq!(interpolate_property_value(name, "auto", "10%", 0.49), "auto");
            assert_eq!(interpolate_property_value(name, "auto", "10%", 0.5), "10%");
            assert_eq!(interpolate_property_value(name, "auto", "auto", 0.5), "auto");
            let sample = parsed_sample(name, "calc(-10px)", "10px", 0.5);
            assert_eq!(sample.resolve_vp(16.0, 200.0, 16.0, 800.0, 600.0), 5.0);
            let sample = parsed_sample(name, "10px", "20px", -2.0);
            assert_eq!(sample.resolve_vp(16.0, 200.0, 16.0, 800.0, 600.0), 0.0);
        }
        assert!(transition_values_are_discrete("scroll-margin-top", "10%", "1px"));
        assert!(transition_values_are_discrete("scroll-padding-left", "none", "1px"));
    }

    #[test]
    fn scroll_spacing_animation_runtime_sparse_pending_pair_samples_both_segments() {
        let mut renderer = crate::Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false));
        let mut doc = renderer.load_html_vp("<!doctype html><style>body{margin:0}\
            #owner{--spacing:20px 40px;scroll-margin-inline:4px 8px;direction:rtl;\
                animation:spacing 1s linear}@keyframes spacing{50%{scroll-margin-inline:var(--spacing)}}\
            </style><div id=owner></div>", 320.0, 160.0);
        let id = doc.get_element_by_id("owner").unwrap();
        let start = doc.active_animations[0].start_time;
        for elapsed in [250, 750] {
            doc.tick_animations(start + std::time::Duration::from_millis(elapsed));
            let samples = &doc.animation_overrides[&id];
            assert!(samples.iter().all(|(name, _)| name != "scroll-margin-inline"));
            for (name, expected) in [("scroll-margin-inline-start", 12.0), ("scroll-margin-inline-end", 24.0)] {
                let value = &samples.iter().find(|(property, _)| property == name).unwrap().1;
                let value = crate::css::scroll_spacing::parse_animation_value(name, value).unwrap();
                assert!((value.resolve_vp(16.0, 0.0, 16.0, 320.0, 160.0) - expected).abs() < 0.001);
            }
        }
    }
}

// Matching simple tracks interpolate structurally. Repeat structure, subgrid,
// mixed breadth types and calculation interpolation remain discrete here.
#[cfg(test)]
mod box_alignment_animation_tests {
    use super::*;

    #[test]
    fn box_alignment_animation_snapshots_keep_safety_logical_and_legacy_identity() {
        let mut style = ComputedStyle::default();
        for (name, value) in [("align-items", "unsafe self-start"), ("justify-items", "legacy center"),
            ("align-self", "safe self-end"), ("justify-self", "unsafe right"),
            ("align-content", "last baseline"), ("justify-content", "safe end")]
        { crate::css::apply_property(&mut style, name, value); }
        let values = extract_animation_style_for(&style, |name| crate::css::box_alignment::LONGHANDS.contains(&name));
        assert_eq!(values.len(), 6);
        assert_eq!(values["align-items"], "unsafe self-start");
        assert_eq!(values["justify-items"], "legacy center");
        assert_eq!(values["align-self"], "safe self-end");
        assert_eq!(values["justify-self"], "unsafe right");
        assert_eq!(values["align-content"], "last baseline");
        assert_eq!(values["justify-content"], "safe end");
        assert!(extract_animation_style_for(&style, |_| false).is_empty());
        assert!(transition_property_matches("place-items", "justify-items"));
        assert!(!transition_property_matches("place-items", "align-content"));
    }

    #[test]
    fn box_alignment_animation_classification_and_samples_are_discrete() {
        for &name in crate::css::box_alignment::LONGHANDS {
            assert!(is_discrete_transition_property(name), "{name}");
            assert!(transition_values_are_discrete(name, "safe center", "unsafe end"), "{name}");
            assert_eq!(discrete_transition_value(name, "safe center", "unsafe end", 0.49), "safe center");
            assert_eq!(discrete_transition_value(name, "safe center", "unsafe end", 0.5), "unsafe end");
        }
    }
}

#[cfg(test)]
mod grid_animation_integration_tests {
    use super::*;

    #[test]
    fn grid_animation_snapshots_include_all_six_initial_and_reset_values() {
        let mut style = ComputedStyle::default();
        crate::css::apply_property(&mut style, "grid", "20px / auto-flow dense 30px 40px");
        let requested = |name: &str| crate::dom::computed_style::GRID_LONGHANDS.contains(&name);
        let snapshot = extract_animation_style_for(&style, requested);
        assert_eq!(snapshot.len(), 6);
        assert_eq!(snapshot["grid-auto-columns"], "30px 40px");
        assert_eq!(snapshot["grid-auto-flow"], "column dense");
        crate::css::apply_property(&mut style, "grid", "initial");
        let snapshot = extract_animation_style_for(&style, requested);
        for (name, expected) in [("grid-template-rows", "none"), ("grid-template-columns", "none"),
            ("grid-template-areas", "none"), ("grid-auto-rows", "auto"),
            ("grid-auto-columns", "auto"), ("grid-auto-flow", "row")]
        { assert_eq!(snapshot[name], expected, "{name}"); }
        assert!(transition_property_matches("grid", "grid-auto-columns"));
        assert!(!transition_property_matches("grid-template", "grid-auto-columns"));
        assert!(!transition_property_matches("grid", "row-gap"));
    }

    #[test]
    fn grid_animation_simple_tracks_interpolate_and_unsupported_shapes_are_discrete() {
        assert_eq!(interpolate_grid_tracks("grid-template-columns", "20px 1fr", "40px 3fr", 0.5).as_deref(),
            Some("30px 2fr"));
        assert_eq!(interpolate_grid_tracks("grid-auto-rows", "10px 20%", "30px 40%", 0.5).as_deref(),
            Some("20px 30%"));
        for (from, to) in [("20px", "20px 30px"), ("20px", "20%"),
            ("repeat(2, 20px)", "repeat(2, 40px)"), ("subgrid", "20px"),
            ("[a] 20px", "[b] 40px")]
        { assert!(transition_values_are_discrete("grid-template-columns", from, to), "{from} -> {to}"); }
        assert!(is_discrete_transition_property("grid-template-areas"));
        assert!(is_discrete_transition_property("grid-auto-flow"));
    }
}

fn interpolate_grid_tracks(property: &str, from: &str, to: &str, t: f32) -> Option<String> {
    use crate::css::grid_parse::{parse_single_track_checked, parse_track_list_checked};
    use crate::dom::computed_style::{grid_track_css, parsed_grid_tracks_css};
    fn track(a: &GridTrackSize, b: &GridTrackSize, t: f32) -> Option<GridTrackSize> {
        if a == b { return Some(a.clone()); }
        if a.kind != b.kind { return None; }
        let mut result = a.clone();
        match a.kind {
            GridTrackKind::Fixed | GridTrackKind::Percent | GridTrackKind::Fractional => {
                result.value = lerp(a.value, b.value, t).max(0.0);
            }
            GridTrackKind::MinMax => {
                let breadth = |kind, value, calc_length| GridTrackSize {
                    kind, value, calc_length, ..Default::default()
                };
                let min = track(&breadth(a.min_kind, a.min_value, a.min_calc_length.clone()),
                    &breadth(b.min_kind, b.min_value, b.min_calc_length.clone()), t)?;
                let max = track(&breadth(a.max_kind, a.max_value, a.max_calc_length.clone()),
                    &breadth(b.max_kind, b.max_value, b.max_calc_length.clone()), t)?;
                result.min_value = min.value;
                result.max_value = max.value;
            }
            _ => return None,
        }
        Some(result)
    }
    if matches!(property, "grid-template-columns" | "grid-template-rows") {
        // The current flattened model cannot authenticate authored repeat trees.
        if [from, to].iter().any(|source| crate::css::property_defs::split_top_level_whitespace(source)
            .iter().any(|token| token.split_once('(')
                .is_some_and(|(name, _)| crate::css::syntax::keyword_eq(name, "repeat")))) { return None; }
        let mut a = parse_track_list_checked(from)?;
        let b = parse_track_list_checked(to)?;
        if a.tracks.len() != b.tracks.len() || a.line_names != b.line_names
            || !a.auto_repeat.is_empty() || !b.auto_repeat.is_empty()
            || a.tracks.iter().chain(&b.tracks).any(|track| track.is_subgrid()) { return None; }
        a.tracks = a.tracks.iter().zip(&b.tracks).map(|(a, b)| track(a, b, t)).collect::<Option<Vec<_>>>()?;
        Some(parsed_grid_tracks_css(&a))
    } else if matches!(property, "grid-auto-columns" | "grid-auto-rows") {
        let a = crate::css::property_defs::split_top_level_whitespace(from);
        let b = crate::css::property_defs::split_top_level_whitespace(to);
        if a.len() != b.len() { return None; }
        a.iter().zip(&b).map(|(a, b)| {
            let value = track(&parse_single_track_checked(a)?, &parse_single_track_checked(b)?, t)?;
            Some(grid_track_css(&value, &crate::html::serializer::serialize_length))
        }).collect::<Option<Vec<_>>>().map(|parts| parts.join(" "))
    } else { None }
}

/// Length properties whose computed value may also be a keyword.
const LENGTH_KEYWORD_PROPERTIES: &[&str] = &[
    "width", "height", "min-width", "min-height", "max-width", "max-height",
    "margin-top", "margin-right", "margin-bottom", "margin-left",
    "top", "right", "bottom", "left", "flex-basis",
    // `auto` and the `vertical-align` keywords likewise only flip discretely.
    "column-width", "column-height", "text-underline-offset", "vertical-align", "shape-margin",
    "block-step-size",
];

/// `<integer>` and `<number>`-typed longhands (css-values-4 §3.1): `None`
/// when `prop` is not one of them, `Some(None)` when a keyword (`auto`) or a
/// `<number>`/`<length>` mix makes the pair discrete. Integers interpolate
/// as reals and round to the nearest integer, halfway toward +∞; each value
/// is clamped to its property's range under overshooting easings.
fn interpolate_scalar_value(prop: &str, from: &str, to: &str, t: f32) -> Option<Option<String>> {
    let number = |value: &str| value.trim().parse::<f32>().ok().filter(|value| value.is_finite());
    let numbers = || number(from).zip(number(to)).map(|(a, b)| lerp(a, b, t));
    let integer = |min: f32| numbers().map(|value| format!("{}", ((value + 0.5).floor().max(min)) as i64));
    Some(match prop {
        "z-index" | "order" => integer(f32::MIN),
        "column-count" => integer(1.0),
        "flex-grow" | "flex-shrink" => numbers().map(|value| format_css_number(value.max(0.0))),
        // WPT's property list and Chrome interpolate it as a number (4 -> 14
        // gives 7 at 30%), although the 2017 fill-stroke-3 draft says "no";
        // values stay at or above the minimum of 1.
        "stroke-miterlimit" => numbers().map(|value| format_css_number(value.max(1.0))),
        "font-stretch" => {
            let percent = |value: &str| value.trim().strip_suffix('%').and_then(number);
            percent(from).zip(percent(to))
                .map(|(a, b)| format!("{}%", format_css_number(lerp(a, b, t).max(0.0))))
        }
        // A `<number>` of spaces and a `<length>` share no type.
        "tab-size" => match (number(from), number(to)) {
            (Some(_), Some(_)) => numbers().map(|value| format_css_number(value.max(0.0))),
            (None, None) if is_length_percentage_sample(from) && is_length_percentage_sample(to) =>
                Some(interpolate_numeric(from, to, t)),
            _ => None,
        },
        // Each `<bg-size>` axis interpolates as a length-percentage; `auto`
        // only matches `auto`, and `cover`/`contain` are discrete.
        "background-size" => {
            let axes = |value: &str| -> Option<Vec<String>> {
                let parts: Vec<_> = crate::css::syntax::split_component_values(value);
                (parts.len() == 2).then(|| parts.into_iter().map(str::to_owned).collect())
            };
            axes(from).zip(axes(to)).and_then(|(a, b)| a.iter().zip(&b).map(|(a, b)| match (a.as_str(), b.as_str()) {
                ("auto", "auto") => Some("auto".to_owned()),
                (a, b) if is_length_percentage_sample(a) && is_length_percentage_sample(b) =>
                    Some(interpolate_numeric(a, b, t)),
                _ => None,
            }).collect::<Option<Vec<_>>>()).map(|axes| axes.join(" "))
        }
        // Thumb and track colors interpolate independently; `auto` is discrete.
        "scrollbar-color" => {
            fn colors(value: &str) -> Option<(&str, &str)> {
                value.split_once(' ').filter(|_| value != "auto")
            }
            colors(from).zip(colors(to)).and_then(|((thumb_a, track_a), (thumb_b, track_b))|
                Some(format!("{} {}", interpolate_color(thumb_a, thumb_b, t)?, interpolate_color(track_a, track_b, t)?)))
        }
        _ => return None,
    })
}

/// The sizing properties whose values may be `calc-size()` (css-values-5 §6.2).
const CALC_SIZE_PROPERTIES: &[&str] = &["width", "height", "min-width", "min-height", "max-width", "max-height"];

/// Whether a pair of `prop` values interpolates as `calc-size()`: one side
/// is a `calc-size()`. A string test first, so pages without it pay nothing.
fn is_calc_size_pair(prop: &str, from: &str, to: &str) -> bool {
    CALC_SIZE_PROPERTIES.contains(&prop) && (from.contains("calc-size(") || to.contains("calc-size("))
}

/// css-values-5 §6.3: `calc-size()` interpolation. Each side becomes a
/// canonical `calc-size()`: a sizing keyword `K` is `calc-size(K, size)`, a
/// `<length-percentage>` is `calc-size(any, L)`. Two values interpolate when
/// their bases match or one is `any` (the result takes the other basis), as
/// `calc-size(B, A * (1 - t) + B * t)`, which layout resolves against the
/// content at each sample, so content that changes mid-transition is followed.
/// A keyword does not pair with a written length basis (WPT
/// `calc-size-width-interpolation`: `auto` to `calc-size(50px, size)` is
/// discrete, to `calc-size(any, 50px)` smooth). Pairs without a `calc-size()`
/// (keyword and length under `interpolate-size: allow-keywords`) are the
/// caller's: it substitutes `calc-size(K, size)` for the keyword.
pub(crate) fn interpolate_calc_size_value(from: &str, to: &str, t: f32) -> Option<String> {
    use crate::types::{CalcNode, CalcSize, CalcSizeBasis, CalcSizeSpecifiedBasis};
    #[derive(PartialEq)]
    enum Side { Keyword, Length, Calc { length_basis: bool } }
    let side = |value: &str| -> Option<(CalcSize, Side)> {
        let value = value.trim();
        if value.get(..10).is_some_and(|head| head.eq_ignore_ascii_case("calc-size(")) {
            let size = crate::css::value_parse::parse_calc_size(value)?;
            let length_basis = size.specified.as_deref()
                .is_some_and(|written| matches!(written.basis, CalcSizeSpecifiedBasis::Length(_)));
            return Some((size, Side::Calc { length_basis }));
        }
        if matches!(value, "auto" | "min-content" | "max-content" | "fit-content" | "stretch") {
            return Some((crate::css::value_parse::parse_calc_size(&format!("calc-size({value}, size)"))?, Side::Keyword));
        }
        is_length_percentage_sample(value).then(|| crate::css::value_parse::parse_calc_size(
            &format!("calc-size(any, {value})"))).flatten().map(|size| (size, Side::Length))
    };
    let ((a, side_a), (b, side_b)) = (side(from)?, side(to)?);
    if !matches!(side_a, Side::Calc { .. }) && !matches!(side_b, Side::Calc { .. }) { return None; }
    if matches!((&side_a, &side_b), (Side::Keyword, Side::Calc { length_basis: true })
        | (Side::Calc { length_basis: true }, Side::Keyword)) { return None; }
    let basis = match (a.basis, b.basis) {
        (x, y) if x == y => x,
        (CalcSizeBasis::Any, y) => y,
        (x, CalcSizeBasis::Any) => x,
        _ => return None,
    };
    let calculation = CalcNode::Add(Box::new(CalcNode::Mul(Box::new(a.calculation), 1.0 - t)),
        Box::new(CalcNode::Mul(Box::new(b.calculation), t)));
    Some(crate::html::serializer::serialize_length(&CssLength::CalcSize(Box::new(
        CalcSize { basis, calculation, specified: None }))))
}

pub(crate) fn is_length_percentage_sample(value: &str) -> bool {
    let value = value.trim();
    value.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '-' | '+' | '.'))
        || ["calc(", "min(", "max(", "clamp("].into_iter().any(|function| value.starts_with(function))
}

pub(crate) fn is_discrete_transition_property(prop: &str) -> bool {
    crate::dom::computed_style::DISCRETE_STYLE_PROPERTIES.contains(&prop)
        || DISCRETE_KEYWORD_LONGHANDS.contains(&prop)
        || matches!(
            prop,
            // `overlay`: Chrome 155 starts no transition without
            // `allow-discrete` (css-position-4's prose reads visibility-like;
            // every WPT overlay test sets `allow-discrete`).
            "display" | "overlay"
                | "content-visibility"
                | "pointer-events"
                | "cursor"
                | "user-select"
                | "resize"
                | "outline-style"
                | "column-rule-style"
                | "text-decoration-style"
                | "-webkit-text-stroke-width"
                | "paint-order"
                | "grid-template-areas"
                | "fill-origin" | "stroke-origin" | "fill-repeat" | "stroke-repeat"
                | "fill-rule" | "fill-break" | "stroke-break" | "stroke-align"
                | "stroke-linecap" | "stroke-linejoin"
                | "stroke-dash-justify"
                | "font-optical-sizing" | "font-language-override"
        )
}

/// css-fonts-4 §2.4: `font-style` interpolates as an oblique angle, with
/// `normal` as `oblique 0deg` and a bare `oblique` as 14deg; `italic` has no
/// angle and animates discretely.
fn font_style_oblique_degrees(value: &str) -> Option<f32> {
    match crate::css::font_face::parse_font_style(value)? {
        (crate::types::FontStyle::Normal, _) => Some(0.0),
        (crate::types::FontStyle::Oblique, angle) => Some(angle.unwrap_or(14.0)),
        (crate::types::FontStyle::Italic, _) => None,
    }
}

pub(crate) fn transition_values_are_discrete(prop: &str, from: &str, to: &str) -> bool {
    if is_discrete_transition_property(prop) {
        return true;
    }
    if BACKGROUND_LIST_PROPERTIES.contains(&prop) && let Some(pairs) = repeatable_list_pairs(from, to) {
        return pairs.into_iter().any(|(a, b)| transition_values_are_discrete(prop, a, b));
    }
    if prop == "font-style" {
        return font_style_oblique_degrees(from).zip(font_style_oblique_degrees(to)).is_none();
    }
    if prop == "caret-color" && let Some(discrete) = two_value_caret_color_is_discrete(from, to) {
        return discrete;
    }
    if is_calc_size_pair(prop, from, to) {
        return interpolate_calc_size_value(from, to, 0.5).is_none();
    }
    // Without `interpolate-size: allow-keywords`, a keyword size (and `none`)
    // has no interpolation with a length-percentage.
    if LENGTH_KEYWORD_PROPERTIES.contains(&prop) && from != to
        && [from, to].into_iter().any(|value| !is_length_percentage_sample(value))
    {
        return true;
    }
    // `normal`, `<number>` and `<length-percentage>` only interpolate with
    // their own type.
    if prop == "line-height" {
        let number = |value: &str| value.trim().parse::<f32>().is_ok();
        let length = |value: &str| !number(value) && is_length_percentage_sample(value);
        return from != to && !((number(from) && number(to)) || (length(from) && length(to)));
    }
    if prop == "text-decoration-thickness" {
        return [from, to].into_iter().any(|value|
            crate::css::value_parse::parse_decoration_thickness(value)
                .is_none_or(|value| value.is_auto()));
    }
    if prop == "border-spacing" {
        return interpolate_border_spacing_value(from, to, 0.5).is_none();
    }
    if crate::css::scroll_spacing::longhand_is_padding(prop).is_some() {
        return interpolate_scroll_spacing_value(prop, from, to, 0.5).is_none();
    }
    if let Some(sample) = interpolate_scalar_value(prop, from, to, 0.5) {
        return sample.is_none();
    }
    if crate::dom::computed_style::GRID_LONGHANDS.contains(&prop) {
        return interpolate_grid_tracks(prop, from, to, 0.5).is_none();
    }
    if FILL_STROKE_ANIMATION_LONGHANDS.contains(&prop) {
        if matches!(prop, "fill-color" | "stroke-color") {
            return match (parsed_paint_animation_value(prop, from), parsed_paint_animation_value(prop, to)) {
                (Some(crate::css::fill_stroke::Declaration::Colors(_, a)),
                    Some(crate::css::fill_stroke::Declaration::Colors(_, b))) => a.len() != b.len(),
                _ => true,
            };
        }
        return interpolate_fill_stroke_value(prop, from, to, 0.5, None).is_none();
    }
    if matches!(prop, "clip-path" | "shape-outside") {
        let lengths = crate::css::clip_path_value::Lengths { font_px: 16.0, root_font_px: 16.0, viewport: None };
        return from != to && crate::css::clip_path_value::interpolate(from, to, 0.5, lengths).is_none();
    }
    if matches!(prop, "box-shadow" | "text-shadow") {
        return !crate::css::shadow::shadow_lists_interpolate(from, to, prop == "box-shadow");
    }
    if matches!(prop, "filter" | "backdrop-filter") {
        return match (
            crate::css::parse_css_filter_checked(from, Color::BLACK),
            crate::css::parse_css_filter_checked(to, Color::BLACK),
        ) {
            (Some(from), Some(to)) => !from.can_interpolate(&to),
            _ => true,
        };
    }
    false
}

pub(crate) fn transition_property_matches(request: &str, longhand: &str) -> bool {
    // css-position-4 §3.4 / WPT `overlay-interpolation`: `transition: all`
    // does not select the UA-controlled `overlay`; only its own name does.
    if longhand == "overlay" { return request == "overlay"; }
    // A custom property is selected only by its own (case-sensitive) name.
    // `all` leaves custom properties out, as Chrome does for registered and
    // unregistered ones (`agent-tools/cv5/chrome/tall.html`); whether `all`
    // covers registered ones is open (csswg-drafts#8456).
    if longhand.starts_with("--") { return request == longhand; }
    request == "all"
        || request == longhand
        || crate::css::properties::includes_longhand(
            crate::css::properties::resolve(request),
            crate::css::properties::resolve(longhand),
        )
}

/// css-logical-1 §4: a logical `transition-property` (or a shorthand over
/// logical longhands) selects the physical longhand it maps to under the
/// element's writing mode and direction, as in Chrome 154
/// (`$S/animations/logical.html`).
pub(crate) fn transition_property_matches_for(request: &str, longhand: &str, style: &ComputedStyle) -> bool {
    use crate::css::properties::{PropertyId, physical_longhand, resolve};
    fn maps(id: PropertyId, candidate: PropertyId, style: &ComputedStyle) -> bool {
        let longhands = crate::css::property_defs::get(id).longhands;
        if longhands.is_empty() {
            let (mode, direction) = style.logical_property_axes();
            return physical_longhand(id, mode, direction) == candidate;
        }
        longhands.iter().any(|&longhand| maps(longhand, candidate, style))
    }
    if transition_property_matches(request, longhand) { return true; }
    let (request, candidate) = (resolve(request), resolve(longhand));
    request != PropertyId::Unknown && candidate != PropertyId::Unknown && maps(request, candidate, style)
}

pub(crate) fn discrete_transition_value(prop: &str, from: &str, to: &str, t: f32) -> String {
    match prop {
        // css-position-4 §3.4: `auto` is a discrete step whose intermediate
        // values (0 < p < 1) map to `auto`; p ≤ 0 and p ≥ 1 take the closer
        // endpoint (WPT `overlay-interpolation`: none→auto is `none` at 0).
        "overlay" => {
            if t <= 0.0 { from } else if t >= 1.0 { to }
            else if from == "auto" || to == "auto" { "auto" } else if t < 0.5 { from } else { to }
        }.to_string(),
        "display" => {
            if from == "none" && to != "none" {
                to.to_string()
            } else if to == "none" && from != "none" {
                if t >= 1.0 { to } else { from }.to_string()
            } else if t < 0.5 {
                from.to_string()
            } else {
                to.to_string()
            }
        }
        "content-visibility" => {
            if from == "hidden" && to != "hidden" {
                to.to_string()
            } else if to == "hidden" && from != "hidden" {
                if t >= 1.0 { to } else { from }.to_string()
            } else if t < 0.5 {
                from.to_string()
            } else {
                to.to_string()
            }
        }
        _ => {
            if t < 0.5 {
                from.to_string()
            } else {
                to.to_string()
            }
        }
    }
}

/// Interpolate between two CSS value strings.
/// Handles `rgba(…)` colors and strings containing numbers.
pub(crate) fn interpolate_value(from: &str, to: &str, t: f32) -> String {
    use std::borrow::Cow;
    if let Some(c) = interpolate_color(from, to, t) {
        return c;
    }
    // For transforms, if one side is empty/none, synthesize the identity form.
    let (from, to) = if from.is_empty() || from == "none" {
        (Cow::Owned(transform_identity(to)), Cow::Borrowed(to))
    } else if to.is_empty() || to == "none" {
        (Cow::Borrowed(from), Cow::Owned(transform_identity(from)))
    } else {
        (Cow::Borrowed(from), Cow::Borrowed(to))
    };
    interpolate_numeric(&from, &to, t)
}

/// Given a CSS transform string like `rotate(180deg)`, return the identity form
/// with the same function and matching zero-ish arguments: `rotate(0deg)`.
fn transform_identity(transform: &str) -> String {
    let s = transform.trim();
    if s.is_empty() || s == "none" {
        return String::new();
    }

    let mut out = Vec::new();
    let mut rest = s;
    while let Some(open) = rest.find('(') {
        let func = rest[..open].trim();
        if func.is_empty() {
            break;
        }
        let mut depth = 0usize;
        let mut close = None;
        for (i, ch) in rest[open..].char_indices() {
            match ch {
                '(' => depth += 1,
                ')' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        close = Some(open + i);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(close) = close else { break };
        let inner = &rest[open + 1..close];
        if func.eq_ignore_ascii_case("perspective") {
            out.push("perspective(none)".to_owned());
            rest = rest[close + 1..].trim_start();
            continue;
        }
        let identity_val = if func.starts_with("scale") { "1" } else { "0" };
        let args: Vec<String> = split_transform_args(inner)
            .into_iter()
            .map(|arg| format!("{}{}", identity_val, transform_arg_unit(arg)))
            .collect();
        out.push(format!("{}({})", func, args.join(", ")));
        rest = rest[close + 1..].trim_start();
    }
    out.join(" ")
}

fn split_transform_args(inner: &str) -> Vec<&str> {
    crate::css::value_parse::split_top_level_commas(inner)
        .into_iter()
        .map(str::trim)
        .collect()
}

fn transform_arg_unit(arg: &str) -> std::borrow::Cow<'_, str> {
    let arg = arg.trim();
    if let Some(component) = numeric_components(arg).into_iter().next() {
        if component.range == (0..arg.len()) {
            return component.unit;
        }
    }
    std::borrow::Cow::Borrowed("")
}

fn interpolate_color(from: &str, to: &str, t: f32) -> Option<String> {
    let (fr, fg, fb, fa) = parse_rgba(from)?;
    let (tr, tg, tb, ta) = parse_rgba(to)?;
    let (r, g, b, a) = interpolate_rgba((fr, fg, fb, fa), (tr, tg, tb, ta), t);
    Some(format!("rgba({},{},{},{:.4})", r, g, b, a))
}

pub(crate) fn interpolate_srgb_color(from: Color, to: Color, t: f32) -> Color {
    let channels = |color: Color| {
        (
            color.r as f32,
            color.g as f32,
            color.b as f32,
            color.a as f32 / 255.0,
        )
    };
    let (r, g, b, a) = interpolate_rgba(channels(from), channels(to), t);
    Color::rgba(r, g, b, (a * 255.0).round().clamp(0.0, 255.0) as u8)
}

fn interpolate_rgba(
    (fr, fg, fb, fa): (f32, f32, f32, f32),
    (tr, tg, tb, ta): (f32, f32, f32, f32),
    t: f32,
) -> (u8, u8, u8, f32) {
    let a = lerp(fa, ta, t);
    let pr = lerp(fr * fa, tr * ta, t);
    let pg = lerp(fg * fa, tg * ta, t);
    let pb = lerp(fb * fa, tb * ta, t);
    let unpremul = |c: f32| {
        if a <= 0.0 {
            0
        } else {
            (c / a).round().clamp(0.0, 255.0) as u8
        }
    };
    let r = unpremul(pr);
    let g = unpremul(pg);
    let b = unpremul(pb);
    (r, g, b, a)
}

fn parse_rgba(s: &str) -> Option<(f32, f32, f32, f32)> {
    let s = s.trim();
    let inner = s.strip_prefix("rgba(")?.strip_suffix(')')?;
    let mut it = inner.split(',');
    let r = it.next()?.trim().parse::<f32>().ok()?;
    let g = it.next()?.trim().parse::<f32>().ok()?;
    let b = it.next()?.trim().parse::<f32>().ok()?;
    let a = it.next()?.trim().parse::<f32>().ok()?;
    Some((r, g, b, a))
}

/// Interpolate numeric CSS tokens without interpreting digits in names or URLs.
fn interpolate_numeric(from: &str, to: &str, t: f32) -> String {
    let from_nums = numeric_components(from);
    let to_nums = numeric_components(to);

    if from_nums.is_empty() || from_nums.len() != to_nums.len() {
        return if t < 0.5 {
            from.to_string()
        } else {
            to.to_string()
        };
    }

    let mut result = String::with_capacity(from.len());
    let mut cursor = 0;
    for (from_num, to_num) in from_nums.iter().zip(to_nums.iter()) {
        result.push_str(&from[cursor..from_num.range.start]);
        cursor = from_num.range.end;
        let v = lerp(from_num.value, to_num.value, t);
        let mut s = format_css_number(v);
        let from_unit = from_num.unit.as_ref();
        let to_unit = to_num.unit.as_ref();
        if !from_unit.is_empty() && !to_unit.is_empty() && !from_unit.eq_ignore_ascii_case(to_unit)
        {
            let from_length = &from[from_num.range.clone()];
            let to_length = &to[to_num.range.clone()];
            let angle_unit = |unit: &str| {
                ["deg", "rad", "grad", "turn"]
                    .iter()
                    .any(|angle| unit.eq_ignore_ascii_case(angle))
            };
            if angle_unit(from_unit) && angle_unit(to_unit) {
                if let (Some(from_deg), Some(to_deg)) = (
                    crate::css::calc::parse_css_angle_deg(from_length),
                    crate::css::calc::parse_css_angle_deg(to_length),
                ) {
                    let value = format!("{}deg", format_css_number(lerp(from_deg, to_deg, t)));
                    result.push_str(&value);
                    continue;
                }
            }
            if crate::css::parse_length_checked(from_length).is_some()
                && crate::css::parse_length_checked(to_length).is_some()
            {
                // Preserve percentage/font/viewport dependencies until used
                // value resolution, instead of adding incompatible magnitudes.
                let value = format!(
                    "calc({from_length} * {} + {to_length} * {})",
                    format_css_number(1.0 - t),
                    format_css_number(t)
                );
                result.push_str(&value);
                continue;
            }
        }
        if from_unit.is_empty() && !to_unit.is_empty() && from_num.value == 0.0 {
            s.push_str(to_unit);
        } else {
            s.push_str(from_unit);
        }
        result.push_str(&s);
    }
    result.push_str(&from[cursor..]);
    result
}

pub(crate) fn parse_css_alpha(value: &str) -> Option<f32> {
    let value = value.trim();
    if let Some(percent) = value.strip_suffix('%') {
        percent.trim().parse::<f32>().ok().map(|v| v / 100.0)
    } else {
        value.parse::<f32>().ok()
    }
}

pub(crate) fn format_css_number(value: f32) -> String {
    if !value.is_finite() {
        return "0".to_string();
    }
    let rounded = (value * 10000.0).round() / 10000.0;
    if rounded.abs() < 0.00005 {
        return "0".to_string();
    }
    if (rounded - rounded.round()).abs() < 0.00005 && rounded.abs() < 1e9 {
        return format!("{}", rounded.round() as i64);
    }
    let mut out = format!("{rounded:.4}");
    while out.contains('.') && out.ends_with('0') {
        out.pop();
    }
    if out.ends_with('.') {
        out.pop();
    }
    out
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Apply an easing function to a linear progress value in 0.0..=1.0.
pub(crate) fn apply_easing(easing: &EasingFn, t: f32) -> f32 {
    apply_easing_with_before(easing, t, false)
}

pub(crate) fn apply_easing_with_before(easing: &EasingFn, t: f32, before: bool) -> f32 {
    match easing {
        EasingFn::Linear => t,
        EasingFn::Ease => cubic_bezier(0.25, 0.1, 0.25, 1.0, t),
        EasingFn::EaseIn => cubic_bezier(0.42, 0.0, 1.0, 1.0, t),
        EasingFn::EaseOut => cubic_bezier(0.0, 0.0, 0.58, 1.0, t),
        EasingFn::EaseInOut => cubic_bezier(0.42, 0.0, 0.58, 1.0, t),
        EasingFn::CubicBezier(x1, y1, x2, y2) => cubic_bezier(*x1, *y1, *x2, *y2, t),
        // `step-start` IS `steps(1, jump-start)` and `step-end` is
        // `steps(1, jump-end)` — css-easing-2 §2.3. Written out separately
        // they drifted: `step-start` returned 0 at t=0, which is step-END's
        // answer, so the first frame of every step-start animation was wrong.
        EasingFn::StepStart => steps_easing(1, StepPosition::JumpStart, t, before),
        EasingFn::StepEnd => steps_easing(1, StepPosition::JumpEnd, t, before),
        EasingFn::Steps(n, pos) => steps_easing(*n, *pos, t, before),
        EasingFn::LinearPoints(pts) => linear_points_easing(pts, t, before),
    }
}

/// A `steps()` easing — css-easing-2 §2.3's own algorithm.
///
/// The output is `current step / jumps`, where the number of JUMPS depends on
/// the position: `steps` for jump-start/jump-end, `steps - 1` for jump-none
/// and `steps + 1` for jump-both. That is why the position cannot be a
/// boolean: it changes the denominator, not only the offset.
fn steps_easing(steps: u32, pos: StepPosition, t: f32, before: bool) -> f32 {
    let steps = steps.max(1) as i64;
    let mut current = (t * steps as f32).floor() as i64;
    if matches!(pos, StepPosition::JumpStart | StepPosition::JumpBoth) {
        current += 1;
    }
    if before && (t * steps as f32).fract() == 0.0 {
        current -= 1;
    }
    if t >= 0.0 && current < 0 {
        current = 0;
    }
    let jumps = match pos {
        StepPosition::JumpNone => steps - 1,
        StepPosition::JumpBoth => steps + 1,
        _ => steps,
    };
    if jumps <= 0 {
        return 0.0;
    }
    if t <= 1.0 && current > jumps {
        current = jumps;
    }
    current as f32 / jumps as f32
}

/// A `linear()` easing — css-easing-2 §2.1: linear interpolation between the
/// control points, extrapolating along the nearest endpoint segment.
fn linear_points_easing(pts: &[LinearEasingPoint], t: f32, before: bool) -> f32 {
    if pts.is_empty() || t.is_nan() {
        return t;
    }
    if pts.len() == 1 {
        return pts[0].output;
    }
    if before && t == pts[0].input {
        return pts[0].output;
    }
    let upper = pts.partition_point(|point| point.input <= t);
    if upper != 0 && pts[upper - 1].input == t {
        return pts[upper - 1].output;
    }
    let last = pts.len() - 1;
    let (a, b) = if upper == 0 {
        (pts[0], pts[1])
    } else if upper == pts.len() {
        (pts[last - 1], pts[last])
    } else {
        (pts[upper - 1], pts[upper])
    };
    if a.input == b.input {
        return if t < a.input { a.output } else { b.output };
    }
    a.output + (b.output - a.output) * (t - a.input) / (b.input - a.input)
}

const BEZIER_NEWTON_STEPS: usize = 8;
const BEZIER_BISECTION_STEPS: usize = 32;
const BEZIER_PARAMETER_TOLERANCE: f64 = 1e-9;
const BEZIER_DERIVATIVE_FLOOR: f64 = 1e-9;

/// Newton's fast path retains a root bracket for flat-tangent fallback.
fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, t: f32) -> f32 {
    if t < 0.0 {
        return if x1 > 0.0 { t * y1 / x1 }
            else if x2 > 0.0 { t * y2 / x2 } else { 0.0 };
    }
    if t > 1.0 {
        return if x2 < 1.0 { 1.0 + (t - 1.0) * (1.0 - y2) / (1.0 - x2) }
            else if x1 < 1.0 { 1.0 + (t - 1.0) * (1.0 - y1) / (1.0 - x1) } else { 1.0 };
    }
    if t == 0.0 || t == 1.0 || (x1 == y1 && x2 == y2) { return t; }
    let (x1, y1, x2, y2, t) = (f64::from(x1), f64::from(y1), f64::from(x2), f64::from(y2), f64::from(t));
    let (mut low, mut high) = (0.0, 1.0);
    let mut u = t;
    for _ in 0..BEZIER_NEWTON_STEPS {
        let error = bcoord(x1, x2, u) - t;
        if error == 0.0 { return bcoord(y1, y2, u) as f32; }
        if error < 0.0 { low = u; } else { high = u; }
        let derivative = bderiv(x1, x2, u);
        if derivative.abs() < BEZIER_DERIVATIVE_FLOOR { break; }
        let candidate = u - error / derivative;
        if candidate <= low || candidate >= high { break; }
        if (candidate - u).abs() <= BEZIER_PARAMETER_TOLERANCE {
            return bcoord(y1, y2, candidate) as f32;
        }
        u = candidate;
    }
    for _ in 0..BEZIER_BISECTION_STEPS {
        u = (low + high) * 0.5;
        let error = bcoord(x1, x2, u) - t;
        if error == 0.0 || high - low <= BEZIER_PARAMETER_TOLERANCE { break; }
        if error < 0.0 { low = u; } else { high = u; }
    }
    bcoord(y1, y2, u) as f32
}

fn bcoord(p1: f64, p2: f64, t: f64) -> f64 {
    let t2 = t * t;
    let t3 = t2 * t;
    3.0 * (1.0 - t) * (1.0 - t) * t * p1 + 3.0 * (1.0 - t) * t2 * p2 + t3
}

fn bderiv(p1: f64, p2: f64, t: f64) -> f64 {
    3.0 * (1.0 - t) * (1.0 - t) * p1 + 6.0 * (1.0 - t) * t * (p2 - p1) + 3.0 * t * t * (1.0 - p2)
}

#[cfg(test)]
mod tests {
    use super::{interpolate_property_value, interpolate_value};

    #[test]
    fn opacity_interpolation_outputs_one_valid_number() {
        assert_eq!(
            interpolate_property_value("opacity", "0", ".5", 0.5),
            "0.25"
        );
        let opacity = interpolate_property_value("fill-opacity", "0%", "100%", 0.2942414);
        assert!((opacity.parse::<f32>().expect("one valid number") - 0.2942414).abs()
            <= f32::EPSILON);
        assert_eq!(
            interpolate_property_value("stroke-opacity", "1", "67", 0.5),
            "1"
        );
    }

    #[test]
    fn numeric_interpolation_accepts_leading_decimal_values() {
        assert_eq!(
            interpolate_value("translate(0%)", "translate(.5%)", 0.5),
            "translate(0.25%)"
        );
        assert_eq!(
            interpolate_value("rotate(-.5deg)", "rotate(.5deg)", 0.5),
            "rotate(0deg)"
        );
    }
}

impl Document {
    /// Dispatch a DOM event from inside the engine.
    ///
    /// Moves the listener map out so handlers can be given `&mut Document`,
    /// merges back anything they registered, and sweeps `once` listeners.
    /// Every engine dispatch goes through here so none of them can forget a
    /// step.
    pub fn dispatch_dom_event(&mut self, event: &mut crate::dom::events::DomEvent) -> bool {
        if event.target == 0 || self.event_targets.is_empty() {
            return false;
        }
        // DOM §2.9's dispatch flag: an event already in flight cannot be
        // dispatched again. Without the guard a handler that re-dispatches its
        // own event recurses until the stack runs out.
        if event.is_dispatching() {
            return false;
        }
        if event.svg_use_route.is_some() {
            let map = std::mem::take(&mut self.event_targets);
            let handled = map.dispatch_svg_use_route(event, self);
            let added = std::mem::replace(&mut self.event_targets, map);
            self.event_targets.merge_from(added);
            self.event_targets.sweep_removed();
            return handled;
        }
        // `Window` is an EventTarget but not a node, so it has no tree path —
        // the event fires on it directly.
        if crate::dom::events::is_window_target(event.target) {
            let map = std::mem::take(&mut self.event_targets);
            let handled = map.dispatch_path(event, &[crate::dom::events::WINDOW_TARGET], self);
            let added = std::mem::replace(&mut self.event_targets, map);
            self.event_targets.merge_from(added);
            self.event_targets.sweep_removed();
            return handled;
        }
        // A `MediaQueryList` or the `VisualViewport` fires on itself only.
        if crate::dom::events::is_media_query_list_target(event.target)
            || crate::dom::events::is_visual_viewport_target(event.target)
        {
            let map = std::mem::take(&mut self.event_targets);
            let handled = map.dispatch_path(event, &[event.target], self);
            let added = std::mem::replace(&mut self.event_targets, map);
            self.event_targets.merge_from(added);
            self.event_targets.sweep_removed();
            return handled;
        }
        if crate::dom::events::is_document_target(event.target) {
            let map = std::mem::take(&mut self.event_targets);
            let handled = map.dispatch_path(
                event,
                &[
                    crate::dom::events::WINDOW_TARGET,
                    crate::dom::events::DOCUMENT_TARGET,
                ],
                self,
            );
            let added = std::mem::replace(&mut self.event_targets, map);
            self.event_targets.merge_from(added);
            self.event_targets.sweep_removed();
            return handled;
        }
        let path = self.input_propagation_path(event.target);
        let map = std::mem::take(&mut self.event_targets);
        let handled = map.dispatch_tree_path(event, &path, self);
        let added = std::mem::replace(&mut self.event_targets, map);
        self.event_targets.merge_from(added);
        self.event_targets.sweep_removed();
        handled
    }
}

impl Document {
    /// The `Window` event target — `window.addEventListener(...)`.
    pub fn window_target(&self) -> u32 {
        crate::dom::events::WINDOW_TARGET
    }

    /// The `window.visualViewport` event target, for its `resize` listeners.
    pub fn visual_viewport_target(&self) -> u32 {
        crate::dom::events::VISUAL_VIEWPORT_TARGET
    }

    /// cssom-view-1 "run the resize steps", visual-viewport half: the visual
    /// viewport's size changed, with the layout viewport or the pinch zoom.
    pub fn fire_visual_viewport_resize(&mut self) {
        let mut event = crate::dom::events::DomEvent::new("resize", crate::dom::events::VISUAL_VIEWPORT_TARGET);
        event.bubbles = false;
        event.cancelable = false;
        self.dispatch_dom_event(&mut event);
    }

    /// Fire a window-level event: `load`, `resize`, `scroll`, `popstate`,
    /// `hashchange`, `beforeunload` and the rest of `WindowEventHandlers`.
    ///
    /// Returns false if a handler cancelled it, which is what `beforeunload`
    /// and `unload` are asked for.
    pub fn fire_window_event(&mut self, event_type: &str) -> bool {
        let mut e =
            crate::dom::events::DomEvent::new(event_type, crate::dom::events::WINDOW_TARGET);
        self.dispatch_dom_event(&mut e);
        !e.default_prevented()
    }
}

impl Document {
    /// Dispatch an engine input event to BOTH listener systems.
    ///
    /// `HtmlEvent` is the engine's internal input record and `DomEvent` is the
    /// WHATWG one; every input has to reach both or half the listeners on a
    /// page never run. Only `click`, `mouseover`, `mouseout` and the keyboard
    /// types were bridged, so `addEventListener("input")`, `"change"`,
    /// `"submit"`, `"focus"` and `"blur"` — among the most-used handlers on the
    /// web — were registered, stored, and never called.
    ///
    /// Returns whether anything handled it. A DOM listener that cancels the
    /// event cancels the default action too.
    pub fn dispatch_input_event(
        &mut self,
        evt: crate::dom::HtmlEvent,
    ) -> (bool, crate::dom::HtmlEvent) {
        self.dispatch_input_event_with_svg_use(evt, None, None)
    }

    pub(crate) fn dispatch_input_event_with_svg_use(
        &mut self,
        mut evt: crate::dom::HtmlEvent,
        svg_path: Option<&[crate::svg::instance::SvgUseEventHandle]>,
        related_path: Option<&[crate::svg::instance::SvgUseEventHandle]>,
    ) -> (bool, crate::dom::HtmlEvent) {
        let handled = false;
        if evt.target == 0 {
            return (handled, evt);
        }
        let mut dom = crate::dom::events::DomEvent::new(evt.event_type.as_str(), evt.target);
        dom.client_x = evt.client_pos.0;
        dom.client_y = evt.client_pos.1;
        dom.button = evt.button;
        dom.set_buttons(self.pointer_buttons);
        use crate::dom::HtmlEventType;
        if matches!(evt.event_type,
            HtmlEventType::PointerDown | HtmlEventType::PointerUp | HtmlEventType::PointerMove
                | HtmlEventType::PointerCancel | HtmlEventType::PointerEnter | HtmlEventType::PointerLeave
                | HtmlEventType::PointerOver | HtmlEventType::PointerOut)
        {
            dom.mouse_pointer_id = std::num::NonZeroU32::new(crate::types::input_mouse::MOUSE_POINTER_ID);
        }
        dom.key_code = evt.key_code;
        dom.char_code = evt.char_code;
        dom.ctrl_key = evt.ctrl_key;
        dom.shift_key = evt.shift_key;
        dom.alt_key = evt.alt_key;
        dom.meta_key = evt.meta_key;
        dom.delta_x = evt.delta_x;
        dom.delta_y = evt.delta_y;
        dom.related_target = evt.related_target;
        dom.key = match evt.char_code {
            Some(c) => c.to_string(),
            None => crate::dom::events::key_name_for_code(evt.key_code).to_string(),
        };
        dom.set_scroll_offset(self.scroll_x, self.scroll_y);
        if let Some(svg_path) = svg_path.filter(|path| path.last().is_some_and(|leaf|
            self.svg_use_event_handle(leaf.id).is_some()))
        {
            let route = self.svg_use_input_event_route(&dom, svg_path, related_path);
            let Some(first) = route.first() else { return (false, evt) };
            dom.target = first.id;
            dom.svg_use_route = Some(route.into());
        }
        let dom_handled = self.dispatch_dom_event(&mut dom);
        if dom.default_prevented() {
            evt.default_prevented = true;
        }
        (handled || dom_handled, evt)
    }

    fn svg_use_input_event_route(
        &self,
        event: &crate::dom::events::DomEvent,
        instances: &[crate::svg::instance::SvgUseEventHandle],
        related_instances: Option<&[crate::svg::instance::SvgUseEventHandle]>,
    ) -> Vec<crate::dom::events::SvgUseEventRouteEntry> {
        use crate::dom::events::SvgUseEventRouteEntry;

        let Some(leaf) = instances.last() else { return Vec::new() };
        let mut target = leaf.id;
        let mut hidden = 0;
        let mut scope = leaf.scope_host;
        let mut route = Vec::with_capacity(instances.len());
        let local_path = instances.iter().rev().map(|entry| {
            (entry.id, entry.corresponding, Some(entry.outer_host), entry.scope_host)
        });
        let outer_path = if event.composed { self.input_propagation_path(event.target) } else { Vec::new() };
        let outer_path = outer_path.into_iter().rev().map(|(id, host)| (id, Some(id), None, host));
        for (id, source, host, own_scope) in local_path.chain(outer_path) {
            if id == scope {
                if !event.composed { break; }
                target = id;
                hidden = route.len();
                scope = own_scope;
            }
            let related = related_instances.and_then(|path| {
                path.iter().rev()
                    .find(|related| related.scope_host == own_scope && related.corresponding.is_some())
                    .map(|related| related.id)
            }).unwrap_or(event.related_target);
            if related == target { break; }
            route.push(SvgUseEventRouteEntry { id, source, host, target, hidden, related });
        }
        route
    }
}
