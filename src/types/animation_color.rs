//! Frame-local color dependencies for paint interpolation.

use super::*;

#[derive(Clone, Copy)]
enum EffectPosition { Before(bool), At(f32) }

fn effect_position(state: &AnimState, now: std::time::Instant) -> Option<EffectPosition> {
    let animation = &state.animation;
    let sample = if animation.play_state_paused { state.paused_at.unwrap_or(now) } else { now };
    let elapsed = sample.duration_since(state.start_time).as_secs_f32() * 1000.0
        - animation.delay_ms;
    if elapsed < 0.0 {
        return matches!(animation.fill_mode, FillMode::Backwards | FillMode::Both).then_some(
            EffectPosition::Before(matches!(animation.direction,
                AnimDirection::Reverse | AnimDirection::AlternateReverse)));
    }
    let duration = animation.duration_ms;
    let count = animation.iteration_count;
    let (iteration, progress) = if duration <= 0.0 || (!count.is_infinite() && elapsed >= duration * count) {
        if !matches!(animation.fill_mode, FillMode::Forwards | FillMode::Both) { return None; }
        let count = if duration <= 0.0 && count.is_infinite() { 1.0 } else { count };
        let fraction = count.fract();
        if fraction == 0.0 { ((count - 1.0).max(0.0).floor(), 1.0) }
        else { (count.floor(), fraction) }
    } else {
        let total = elapsed / duration;
        (total.floor(), total.fract())
    };
    let reverse = match animation.direction {
        AnimDirection::Normal => false,
        AnimDirection::Reverse => true,
        AnimDirection::Alternate => (iteration as u32) % 2 != 0,
        AnimDirection::AlternateReverse => (iteration as u32) % 2 == 0,
    };
    Some(EffectPosition::At(if reverse { 1.0 - progress } else { progress }))
}

fn dependent_paint(name: &str) -> bool {
    matches!(name, "fill" | "stroke" | "fill-color" | "stroke-color"
        | "-webkit-text-stroke" | "-webkit-text-stroke-color" | "-webkit-text-fill-color")
}

fn parent_node<'a>(root: &'a WebCore, target: &WebCore,
    index: &HashMap<u32, Vec<u32>>) -> Option<&'a WebCore>
{
    if std::ptr::eq(root, target) { return None; }
    let element = |node: &WebCore| node.is_element() && !node.tag.starts_with("anonymous-");
    if let Some(path) = index.get(&target.node_id) {
        let mut current = root;
        let mut parent = None;
        let mut valid = true;
        for &step in path {
            if element(current) { parent = Some(current); }
            let Some(child) = current.children.get(step as usize) else { valid = false; break; };
            current = child;
        }
        if valid && std::ptr::eq(current, target) { return parent; }
    }
    fn find<'a>(node: &'a WebCore, target: &WebCore, parent: Option<&'a WebCore>)
        -> Option<Option<&'a WebCore>>
    {
        if std::ptr::eq(node, target) { return Some(parent); }
        let parent = if node.is_element() && !node.tag.starts_with("anonymous-") { Some(node) } else { parent };
        node.children.iter().find_map(|child| find(child, target, parent)).or_else(||
            node.shadow_root.as_ref().and_then(|shadow|
                shadow.children.iter().find_map(|child| find(child, target, parent))))
    }
    find(root, target, None).flatten()
}

struct Colors<'a> {
    document: &'a Document,
    now: std::time::Instant,
    effects: HashMap<u32, Vec<&'a AnimState>>,
    sampled: HashMap<u32, Color>,
    keyframes: crate::css::tree_scope::Keyframes<'a>,
}

impl Colors<'_> {
    fn color(&mut self, id: u32) -> Option<Color> {
        if let Some(color) = self.sampled.get(&id) { return Some(*color); }
        let document = self.document;
        let node = indexed_keyframe_sample_node(&document.root, &document.node_index, id)?;
        let inherited = parent_node(&document.root, node, &document.node_index)
            .and_then(|parent| self.color(parent.node_id)).unwrap_or(node.style.text.color);
        let owns_color = !node.tag.starts_with('#') && node.style.local_inherited_properties
            & crate::css::property_defs::inherited_property_mask(crate::css::properties::PropertyId::Color) != 0;
        let mut color = if owns_color { node.style.text.color } else { inherited };
        let context = node_transform_sample_context(node, self.document.root_font_px(),
            self.document.viewport_w, self.document.viewport_h);
        if let Some(effects) = self.effects.get(&id) {
            for state in effects {
                let Some(position) = effect_position(state, self.now) else { continue; };
                let Some(source) = state.effect_keyframes(&self.keyframes) else { continue; };
                let underlying = HashMap::from([("color".to_owned(), color_to_rgba(color))]);
                let stops: Vec<_> = source.iter().filter_map(|stop| {
                    let (_, value) = stop.properties.iter().find(|(name, _)| name == "color")?;
                    let value = resolve_var_references_for_color_scheme(value, &node.style.custom_props,
                        &node.style.text.color_scheme);
                    let _scheme = crate::css::enter_color_scheme(&node.style.text.color_scheme, false);
                    let value = if crate::css::syntax::keyword_eq(&value, "currentcolor")
                        || matches!(crate::css::rule::css_wide_keyword(&value), Some("inherit" | "unset"))
                    { Some(inherited) }
                    else if crate::css::syntax::keyword_eq(&value, "initial") { crate::css::parse_color("CanvasText") }
                    else if crate::css::syntax::keyword_eq(&value, "revert-layer") { Some(color) }
                    else { crate::css::parse_color(&value) }?;
                    Some(KeyframeStop { offset: stop.offset, timing_fn: stop.timing_fn.clone(), composition: stop.composition.clone(),
                        properties: vec![("color".into(), color_to_rgba(value))] })
                }).collect();
                if stops.is_empty() { continue; }
                let mut stops = keyframes_with_synthesized_endpoints(&stops, &underlying);
                compose_keyframe_stops(&mut stops, &underlying, &state.animation.composition, &context);
                let properties = match position {
                    EffectPosition::Before(reverse) => {
                        let offset = if reverse { 1.0 } else { 0.0 };
                        stops.iter().rev().find(|stop| stop.offset == offset)
                            .map(|stop| stop.properties.clone()).unwrap_or_default()
                    }
                    EffectPosition::At(t) => {
                        let (t, easing) = super::web_effect_easing(state, t);
                        interpolate_keyframe_stops_with_context(&stops, t, easing, &context)
                    }
                };
                if let Some(sample) = properties.iter().find(|(name, _)| name == "color")
                    .and_then(|(_, value)| crate::css::parse_color(value)) { color = sample; }
            }
        }
        if let Some(transitions) = self.document.transition_states.get(&id) {
            for transition in transitions.iter().filter(|transition| transition.property == "color") {
                if let Some(sample) = crate::css::parse_color(
                    &transition_value_at_time(transition, self.now, &context)) { color = sample; }
            }
        }
        self.sampled.insert(id, color);
        Some(color)
    }
}

pub(super) fn frame_colors(document: &Document, now: std::time::Instant) -> HashMap<u32, Color> {
    let keyframes = crate::css::tree_scope::Keyframes::new(&document.stylesheet.keyframes, &document.root);
    let paint_effect = document.active_animations.iter().chain(&document.finished_animations)
        .filter(|state| !state.is_idle()).any(|state|
        state.effect_keyframes(&keyframes).is_some_and(|stops|
            stops.iter().any(|stop| stop.properties.iter().any(|(name, _)| dependent_paint(name)))))
        || document.transition_states.values().any(|states|
            states.iter().any(|state| dependent_paint(&state.property)));
    if !paint_effect { return HashMap::new(); }
    let mut targets = HashSet::new();
    let mut effects: HashMap<u32, Vec<&AnimState>> = HashMap::new();
    for state in document.active_animations.iter().chain(&document.finished_animations) {
        if state.is_idle() { continue; }
        let Some(stops) = state.effect_keyframes(&keyframes) else { continue; };
        let has = |predicate: fn(&str) -> bool| stops.iter().any(|stop|
            stop.properties.iter().any(|(name, _)| predicate(name)));
        if has(|name| name == "color") { effects.entry(state.element_id).or_default().push(state); }
        if has(dependent_paint) { targets.insert(state.element_id); }
    }
    let color_transition = document.transition_states.values().any(|states|
        states.iter().any(|state| state.property == "color"));
    if effects.is_empty() && !color_transition { return HashMap::new(); }
    for (&id, states) in &document.transition_states {
        if states.iter().any(|state| dependent_paint(&state.property)) { targets.insert(id); }
    }
    if targets.is_empty() { return HashMap::new(); }
    for states in effects.values_mut() { states.sort_by_key(|state| state.list_order); }
    let mut colors = Colors { document, now, effects, sampled: HashMap::new(), keyframes };
    for id in targets { colors.color(id); }
    colors.sampled
}

#[cfg(test)]
#[path = "../tests/test_animation_current_color.rs"]
mod tests;
