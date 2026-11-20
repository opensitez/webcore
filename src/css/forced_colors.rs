//! css-color-adjust-1 §3: forced colors mode.
//!
//! The host reports the platform signal with [`set_forced_colors`]. While it
//! is active, elements whose `forced-color-adjust` is `auto` have their
//! colors replaced by system colors at computed-value time.
use crate::types::{Color, ComputedStyle, GradientType, WebCore};
use std::sync::atomic::{AtomicBool, Ordering};

static FORCED_COLORS: AtomicBool = AtomicBool::new(false);

/// Provenance slots: `color`, `background-color`, the four border sides
/// (top, right, bottom, left), `outline-color`, `column-rule-color`,
/// `text-decoration-color`, then the inherited `fill`, `stroke`,
/// `text-emphasis-color`, `caret-color`, `-webkit-text-fill-color` and
/// `-webkit-text-stroke-color`, then the SVG `flood-color`, `stop-color` and
/// `lighting-color`.
pub(crate) const SYSTEM_COLOR_SLOTS: usize = 18;
const SLOT_COLOR: usize = 0;
const SLOT_BACKGROUND: usize = 1;
const SLOT_BORDER_TOP: usize = 2;
const SLOT_OUTLINE: usize = 6;
const SLOT_COLUMN_RULE: usize = 7;
const SLOT_DECORATION: usize = 8;
const SLOT_FILL: usize = 9;
const SLOT_STROKE: usize = 10;
const SLOT_EMPHASIS: usize = 11;
const SLOT_CARET: usize = 12;
const SLOT_TEXT_FILL: usize = 13;
const SLOT_TEXT_STROKE: usize = 14;
const SLOT_FLOOD: usize = 15;
const SLOT_STOP: usize = 16;
const SLOT_LIGHTING: usize = 17;
/// Slots of inherited properties: their provenance inherits with the value,
/// since an inherited system color is still a system color (§3.1).
const INHERITED_SLOTS: [usize; 7] = [SLOT_COLOR, SLOT_FILL, SLOT_STROKE, SLOT_EMPHASIS, SLOT_CARET,
    SLOT_TEXT_FILL, SLOT_TEXT_STROKE];

/// The provenance slots a declaration of `id` sets.
fn slots_for(id: crate::css::properties::PropertyId) -> Option<std::ops::Range<usize>> {
    use crate::css::properties::PropertyId as P;
    let one = |slot: usize| Some(slot..slot + 1);
    match id {
        P::Color => one(SLOT_COLOR),
        P::BackgroundColor | P::Background => one(SLOT_BACKGROUND),
        P::BorderTopColor | P::BorderTop => one(SLOT_BORDER_TOP),
        P::BorderRightColor | P::BorderRight => one(SLOT_BORDER_TOP + 1),
        P::BorderBottomColor | P::BorderBottom => one(SLOT_BORDER_TOP + 2),
        P::BorderLeftColor | P::BorderLeft => one(SLOT_BORDER_TOP + 3),
        P::BorderColor | P::Border => Some(SLOT_BORDER_TOP..SLOT_BORDER_TOP + 4),
        P::OutlineColor | P::Outline => one(SLOT_OUTLINE),
        P::ColumnRuleColor | P::ColumnRule | P::RuleColor => one(SLOT_COLUMN_RULE),
        P::TextDecorationColor | P::TextDecoration => one(SLOT_DECORATION),
        P::Fill | P::FillColor => one(SLOT_FILL),
        P::Stroke | P::StrokeColor => one(SLOT_STROKE),
        P::TextEmphasisColor | P::TextEmphasis => one(SLOT_EMPHASIS),
        P::CaretColor | P::Caret => one(SLOT_CARET),
        P::WebkitTextFillColor => one(SLOT_TEXT_FILL),
        P::WebkitTextStrokeColor | P::WebkitTextStroke => one(SLOT_TEXT_STROKE),
        P::FloodColor => one(SLOT_FLOOD),
        P::StopColor => one(SLOT_STOP),
        P::LightingColor => one(SLOT_LIGHTING),
        _ => None,
    }
}

/// `inherit`, `revert` and `revert-layer` copy a property from `source`; its
/// provenance comes along, so `color: inherit` under `color: LinkText` keeps
/// LinkText unforced.
pub(crate) fn copy_system_color(style: &mut ComputedStyle, source: &ComputedStyle,
    id: crate::css::properties::PropertyId)
{
    let Some(slots) = slots_for(id) else { return };
    let from = source.rare.as_deref().map_or([0; SYSTEM_COLOR_SLOTS], |rare| rare.system_color_keywords);
    let current = style.rare.as_deref().map_or([0; SYSTEM_COLOR_SLOTS], |rare| rare.system_color_keywords);
    if from[slots.clone()] != current[slots.clone()] {
        style.rare_mut().system_color_keywords[slots.clone()].copy_from_slice(&from[slots]);
    }
}

/// Inheritance keeps the parent's provenance for inherited properties and
/// clears the rest.
pub(crate) fn inherit_system_colors(style: &mut ComputedStyle, parent: &ComputedStyle) {
    let from = parent.rare.as_deref().map_or([0; SYSTEM_COLOR_SLOTS], |rare| rare.system_color_keywords);
    let current = style.rare.as_deref().map_or([0; SYSTEM_COLOR_SLOTS], |rare| rare.system_color_keywords);
    let mut next = [0; SYSTEM_COLOR_SLOTS];
    for slot in INHERITED_SLOTS { next[slot] = from[slot]; }
    if next != current {
        style.rare_mut().system_color_keywords = next;
    }
}

/// Record whether the declaration `id: value` sets a provenance slot to a
/// system color keyword, clearing the slot otherwise, so a later non-system
/// declaration of the same property wins. css-color-adjust-1 §3.1 forces only
/// colors "other than a system color"; the computed `Color` alone cannot
/// tell `Canvas` from `white`.
///
/// Recorded only while forced colors mode is active (a mode change
/// recascades), so ordinary styles never allocate `RareStyle` for it — the UA
/// sheet gives every form control system colors.
pub(crate) fn note_system_color(style: &mut ComputedStyle, id: crate::css::properties::PropertyId, value: &str) {
    use crate::css::properties::PropertyId as P;
    if !forced_colors() {
        return;
    }
    let Some(slots) = slots_for(id) else { return };
    let current = style.rare.as_deref().map_or([0; SYSTEM_COLOR_SLOTS], |rare| rare.system_color_keywords);
    if current[slots.clone()].iter().all(|&keyword| keyword == 0)
        && !super::value_parse::mentions_system_color(value)
    {
        return;
    }
    let keyword = |token: &str| super::value_parse::system_color_index(token).map_or(0, |index| index as u8 + 1);
    let tokens = super::syntax::split_component_tokens(value);
    let keywords = if id == P::BorderColor {
        let sides = match tokens.len() {
            1 => [0, 0, 0, 0],
            2 => [0, 1, 0, 1],
            3 => [0, 1, 2, 1],
            4 => [0, 1, 2, 3],
            _ => return style.rare_mut().system_color_keywords[slots].fill(0),
        };
        sides.map(|side| keyword(tokens[side]))
    } else {
        // Shorthands: the color component is the one system color token.
        [tokens.iter().rev().map(|token| keyword(token)).find(|&found| found != 0).unwrap_or(0); 4]
    };
    let mut next = current;
    for (index, slot) in slots.enumerate() {
        next[slot] = keywords[index];
    }
    if next != current {
        style.rare_mut().system_color_keywords = next;
    }
}

/// A typed (never system-color) declaration of `id` clears its slots.
pub(crate) fn clear_system_color(style: &mut ComputedStyle, id: crate::css::properties::PropertyId) {
    if style.rare.as_deref().is_some_and(|rare| rare.system_color_keywords.iter().any(|&keyword| keyword != 0)) {
        note_system_color(style, id, "");
    }
}

/// The color a provenance slot keeps in forced colors mode, if any.
fn kept(style: &ComputedStyle, slot: usize, dark: bool) -> Option<Color> {
    let keyword = style.rare().system_color_keywords[slot];
    (keyword != 0).then(|| system(super::value_parse::SYSTEM_COLOR_NAMES[keyword as usize - 1], dark))
}

fn color_is_local(style: &ComputedStyle) -> bool {
    let mask = super::property_defs::inherited_property_mask(crate::css::properties::PropertyId::Color);
    style.local_inherited_properties & mask != 0
}

/// css-color-adjust-1 §2: elements that opt out of forcing. Runs before
/// `currentColor` is finalized. A `none` element whose `color` inherits takes
/// its parent's computed (unforced) color, since forcing is a used-value
/// adjustment the parent's descendants do not inherit; `preserve-parent-color`
/// keeps the parent's used (forced) color, which inheritance already gave it.
/// Either way the element itself holds no forced color to remember.
pub(crate) fn restore_unforced_color(style: &mut ComputedStyle, parent: Option<&ComputedStyle>) {
    if !forced_colors() {
        return;
    }
    fn restore(style: &mut ComputedStyle, parent: Option<&ComputedStyle>) {
        if style.text.forced_color_adjust == "auto" {
            return;
        }
        if style.text.forced_color_adjust == "none" && !color_is_local(style)
            && let Some(color) = parent.and_then(|parent| parent.text.unforced_color)
            && style.text.color != color
        {
            style.text.color = color;
        }
        if style.text.unforced_color.is_some() {
            style.text.unforced_color = None;
        }
    }
    restore(style, parent);
    for state in [&mut style.hover_style, &mut style.active_style, &mut style.visited_style]
        .into_iter().flatten()
    {
        restore(state, parent);
    }
}

/// Set the platform forced-colors signal. Hosts follow this with the same
/// media-preference change notification used for `prefers-color-scheme`.
pub fn set_forced_colors(active: bool) {
    FORCED_COLORS.store(active, Ordering::Relaxed);
}

/// Whether forced colors mode is active (`@media (forced-colors: active)`).
pub fn forced_colors() -> bool {
    #[cfg(test)]
    if let Some(active) = TEST_FORCED_COLORS.with(|value| value.get()) { return active; }
    FORCED_COLORS.load(Ordering::Relaxed)
}

#[cfg(test)]
thread_local! {
    static TEST_FORCED_COLORS: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Test-only per-thread signal, so parallel tests never see each other's mode.
#[cfg(test)]
pub(crate) fn with_test_forced_colors<T>(active: bool, run: impl FnOnce() -> T) -> T {
    struct Restore(Option<bool>);
    impl Drop for Restore {
        fn drop(&mut self) { TEST_FORCED_COLORS.with(|value| value.set(self.0)); }
    }
    let _restore = Restore(TEST_FORCED_COLORS.with(|value| value.replace(Some(active))));
    run()
}

/// The system colors an empty author style sheet would give an element:
/// its text color, if it has a role of its own, and the matching background.
fn role_colors(node: &WebCore) -> Option<(&'static str, &'static str)> {
    let tag = node.tag.as_str();
    if matches!(tag, "a" | "area") && node.attributes.get("href").is_some() {
        return Some(("linktext", "canvas"));
    }
    if tag == "textarea" || tag == "input" && crate::types::is_text_input(node) {
        return Some(("fieldtext", "field"));
    }
    let button_input = tag == "input" && node.attributes.get("type").is_some_and(|kind|
        ["button", "submit", "reset", "color", "file", "image"].iter()
            .any(|button| kind.eq_ignore_ascii_case(button)));
    if tag == "button" || tag == "select" || button_input {
        return Some(("buttontext", "buttonface"));
    }
    None
}

fn system(name: &str, dark: bool) -> Color {
    super::value_parse::forced_system_color(name, dark)
}

/// css-color-adjust-1 §3.1: force `style`'s colors when the mode is active and
/// the element's `forced-color-adjust` is `auto`. `parent` is the parent's
/// final (already forced) style, so an element without a role inherits its
/// forced text color. System colors use the forced `color-scheme: light dark`.
pub(crate) fn force_colors(style: &mut ComputedStyle, node: &WebCore, parent: Option<&ComputedStyle>) {
    if !forced_colors() || style.text.forced_color_adjust != "auto" || node.is_text_node() {
        return;
    }
    let dark = super::value_parse::used_dark_scheme("light dark", super::color_scheme_preference());
    // A role-less element inherits its parent's forced text color and takes
    // the Canvas background.
    let (color, background) = match role_colors(node) {
        Some((text, background)) => (system(text, dark), system(background, dark)),
        None => (parent.map_or_else(|| system("canvastext", dark), |parent| parent.text.color),
            system("canvas", dark)),
    };
    // Remember the unforced color for `forced-color-adjust: none` descendants.
    let unforced = if color_is_local(style) { style.text.color }
        else { style.text.unforced_color.unwrap_or(style.text.color) };
    force_style(style, color, background, dark);
    if style.text.unforced_color != Some(unforced) {
        style.text.unforced_color = Some(unforced);
    }
    for state in [&mut style.hover_style, &mut style.active_style, &mut style.visited_style]
        .into_iter().flatten()
    {
        force_style(state, color, background, dark);
    }
}

/// Force a pseudo-element's colors against its element's forced `color`.
/// `::selection` takes the Highlight pair instead.
pub(crate) fn force_pseudo_colors(pseudo: &mut ComputedStyle, element_color: Color, selection: bool) {
    if !forced_colors() || pseudo.text.forced_color_adjust != "auto" {
        return;
    }
    let dark = super::value_parse::used_dark_scheme("light dark", super::color_scheme_preference());
    if selection {
        force_style(pseudo, system("highlighttext", dark), system("highlight", dark), dark);
        if pseudo.rare().system_color_keywords[SLOT_BACKGROUND] == 0 {
            pseudo.background.background_color = system("highlight", dark);
        }
    } else {
        force_style(pseudo, element_color, system("canvas", dark), dark);
    }
}

/// Force `style`'s colors to `color`/`background`, except the components
/// whose declared value was a system color (`kept`): those keep that system
/// color, resolved in the forced `light dark` scheme.
fn force_style(style: &mut ComputedStyle, color: Color, background: Color, dark: bool) {
    let color = kept(style, SLOT_COLOR, dark).unwrap_or(color);
    style.text.color = color;
    match kept(style, SLOT_BACKGROUND, dark) {
        Some(kept) => style.background.background_color = kept,
        None => {
            // The alpha channel survives, so transparent backgrounds stay transparent.
            let alpha = style.background.background_color.a;
            style.background.background_color = Color { a: alpha, ..background };
        }
    }
    let keep: [Option<Color>; 6] = [SLOT_BORDER_TOP, SLOT_BORDER_TOP + 1, SLOT_BORDER_TOP + 2,
        SLOT_BORDER_TOP + 3, SLOT_OUTLINE, SLOT_COLUMN_RULE].map(|slot| kept(style, slot, dark));
    let decoration = kept(style, SLOT_DECORATION, dark);
    let border = &mut *style.border;
    for (side, keep) in [&mut border.border_top_color, &mut border.border_right_color,
        &mut border.border_bottom_color, &mut border.border_left_color, &mut border.outline_color,
        &mut style.layout.column_rule_color].into_iter().zip(keep)
    {
        *side = keep.unwrap_or(color);
    }
    if let Some(pattern) = style.layout.gap_rule_colors[0].as_mut() {
        std::sync::Arc::make_mut(pattern).force(color, dark);
    }
    if let Some(pattern) = style.layout.gap_rule_colors[1].as_mut() {
        std::sync::Arc::make_mut(pattern).force(color, dark);
    } else if style.layout.row_rule_color.is_some() || style.layout.row_rule_color_function.is_some() {
        style.layout.row_rule_color = Some(color);
        style.layout.row_rule_color_function = None;
    }
    if style.box_.text_decoration_color.is_some() {
        style.box_.text_decoration_color = Some(decoration.unwrap_or(color));
    }
    let [emphasis, caret, fill, stroke, text_fill, text_stroke] =
        [SLOT_EMPHASIS, SLOT_CARET, SLOT_FILL, SLOT_STROKE, SLOT_TEXT_FILL, SLOT_TEXT_STROKE]
            .map(|slot| kept(style, slot, dark).unwrap_or(color));
    let text = &mut *style.text;
    for (optional, forced) in [(&mut text.text_emphasis_color, emphasis), (&mut text.caret_color, caret),
        (&mut text.caret_text_color, color), (&mut style.svg_fill, fill), (&mut style.svg_stroke, stroke)]
    {
        if optional.is_some() { *optional = Some(forced); }
    }
    style.scrollbar_thumb_color = None;
    style.scrollbar_track_color = None;
    style.effects.box_shadow.clear();
    style.text_shadow = std::sync::Arc::from(Vec::new());
    style.text.color_scheme = "light dark".to_string();
    // §3.1: `normal`/`unicode` emoji are forced to their monochrome variant.
    if matches!(style.font.font_variant_emoji.as_str(), "normal" | "unicode") {
        style.font.font_variant_emoji = "text".to_string();
    }
    // `background-image` computes to `none` unless it contains `url()`.
    if style.background.gradient_type != GradientType::None && style.background.background_image_url.is_empty() {
        style.background.gradient_type = GradientType::None;
    }
    // css-color-adjust-1 §3.1 lists the SVG `flood-color`, `stop-color` and
    // `lighting-color` among the forced properties.
    let [flood, stop, lighting] = [SLOT_FLOOD, SLOT_STOP, SLOT_LIGHTING]
        .map(|slot| kept(style, slot, dark).unwrap_or(color));
    let rare = style.rare_mut();
    rare.svg_flood_color = flood;
    rare.svg_stop_color = stop;
    rare.svg_lighting_color = lighting;
    rare.accent_color = None;
    rare.text_fill_color = rare.text_fill_color.map(|_| text_fill);
    rare.text_stroke_color = rare.text_stroke_color.map(|_| text_stroke);
    rare.box_shadow_values = None;
    rare.text_shadow_values = None;
    for layer in &mut rare.additional_background_layers {
        if layer.image_url.is_empty() { layer.gradient_type = GradientType::None; }
    }
}
