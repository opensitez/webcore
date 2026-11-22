use super::*;

#[cfg(test)]
thread_local! {
    static WORK: std::cell::Cell<[usize; 4]> = const { std::cell::Cell::new([0; 4]) };
}

#[cfg(test)]
pub(super) fn count_work(index: usize) {
    WORK.with(|work| {
        let mut counts = work.get();
        counts[index] += 1;
        work.set(counts);
    });
}

pub(super) fn position_only_samples(
    samples: &std::collections::HashMap<u32, Vec<(String, String)>>,
) -> bool {
    samples.values().all(|properties| {
        !properties.is_empty()
            && properties.iter().all(|(property, _)| {
                matches!(
                    property.as_str(),
                    "background-position" | "background-position-x" | "background-position-y"
                )
            })
    })
}

pub(super) fn opacity_only_samples(
    samples: &std::collections::HashMap<u32, Vec<(String, String)>>,
) -> bool {
    samples.values().all(|properties| !properties.is_empty()
        && properties.iter().all(|(property, _)| property == "opacity"))
}

pub(super) fn recordable_gradient(node: &WebCore) -> bool {
    let style = &node.style;
    node.node_id != 0
        && !matches!(node.tag.as_str(), "html" | "body")
        && style.background.gradient_type == GradientType::Linear
        && style.background.background_attachment == crate::types::BackgroundAttachment::Scroll
        && style.rare().additional_background_layers.is_empty()
        && style.background.background_image_url.is_empty()
        && matches!(style.background.background_blend_mode.as_str(), "" | "normal")
        && style.effects.opacity == 1.0
        && !(node.transform_applies() && (style.has_transform() || style.effects.will_change_transform))
        && matches!(style.rare().filter.as_str(), "" | "none")
        && matches!(style.rare().backdrop_filter.as_str(), "" | "none")
        && style.rare().mask_image_url.is_empty()
        && style.rare().mask_gradient.is_none()
        && node.layout.box_fragments.is_empty()
}

pub(super) fn recording_samples(
    doc: &Document,
) -> Option<&std::collections::HashMap<u32, Vec<(String, String)>>> {
    let samples = &doc.animation_overrides;
    (!samples.is_empty()
        && samples.len() <= 1024
        && position_only_samples(samples)
        && samples
            .keys()
            .all(|id| doc.get_node(*id).is_some_and(recordable_gradient)))
    .then_some(samples)
}

pub(super) struct RecordedBackgroundPosition {
    pub node_id: u32,
    pub command: usize,
    pub geometry: [Rect; 3],
    pub lengths: crate::types::TransformCtx,
}

struct Slot {
    recorded: RecordedBackgroundPosition,
    style: std::sync::Arc<crate::types::ComputedStyle>,
    command: display_list::PaintCmd,
    opacity_scope: Option<(display_list::PaintCmd, usize)>,
}

impl Slot {
    fn matches_source(&self, node: &WebCore, list: &display_list::DisplayList) -> bool {
        std::sync::Arc::ptr_eq(&self.style, &node.style)
            && self.recorded.geometry == [node.layout.border_rect, node.layout.padding_rect, node.layout.content_rect]
            && list.commands.get(self.recorded.command) == Some(&self.command)
            && self.opacity_scope.as_ref().is_none_or(|(owner, end)| {
                self.recorded.command.checked_sub(1).and_then(|index| list.commands.get(index)) == Some(owner)
                    && list.commands.get(*end) == Some(&display_list::PaintCmd::EndStackingContext)
                    && end.checked_sub(1).and_then(|index| list.commands.get(index)) == Some(&display_list::PaintCmd::PopOpacity)
            })
    }
}

#[derive(Default)]
pub(super) struct BackgroundPositionCommands {
    slots: std::collections::HashMap<u32, Slot>,
    root_style: Option<std::sync::Arc<crate::types::ComputedStyle>>,
    generation: u64,
    opacity: bool,
    scroll: Option<(f32, f32)>,
}

impl BackgroundPositionCommands {
    pub(super) fn capture(
        doc: &Document,
        list: &display_list::DisplayList,
        recorded: Vec<RecordedBackgroundPosition>,
    ) -> Self {
        use display_list::PaintCmd;
        if !doc.animation_overrides.is_empty() && opacity_only_samples(&doc.animation_overrides) {
            return Self::capture_opacity(doc, list);
        }
        if recorded.is_empty() || recorded.len() > 1024 {
            return Self::default();
        }
        #[cfg(test)]
        count_work(1);
        if !list.fixed_commands.is_empty()
            || list.commands.iter().any(|command| {
                matches!(
                    command,
                    PaintCmd::PushFilter { .. }
                        | PaintCmd::BackdropFilter { .. }
                        | PaintCmd::PushTransform { .. }
                        | PaintCmd::PushOpacity { .. }
                        | PaintCmd::PushMask { .. }
                        | PaintCmd::PushMaskGroup { .. }
                        | PaintCmd::PushBlendMode { .. }
                        | PaintCmd::PushTextGradient { .. }
                        | PaintCmd::PushClipPath { .. }
                        | PaintCmd::PushClipSvgPath { .. }
                        | PaintCmd::BeginFixedPosition
                        | PaintCmd::EndFixedPosition
                )
            })
        {
            return Self::default();
        }
        let mut result = Self {
            slots: Default::default(),
            root_style: Some(doc.root.style.clone()),
            generation: doc.layout_generation,
            ..Default::default()
        };
        for recorded in recorded {
            #[cfg(test)]
            count_work(2);
            let Some(node) = doc.get_node(recorded.node_id) else {
                return Self::default();
            };
            let Some(command) = list.commands.get(recorded.command) else {
                return Self::default();
            };
            if result.slots.contains_key(&recorded.node_id) {
                return Self::default();
            }
            result.slots.insert(
                recorded.node_id,
                Slot {
                    style: node.style.clone(),
                    command: command.clone(),
                    opacity_scope: None,
                    recorded,
                },
            );
        }
        result
    }

    fn capture_opacity(doc: &Document, list: &display_list::DisplayList) -> Self {
        use display_list::PaintCmd;
        if doc.animation_overrides.len() > 1024 { return Self::default(); }
        #[cfg(test)]
        count_work(1);
        let mut result = Self { root_style: Some(doc.root.style.clone()),
            generation: doc.layout_generation, opacity: true,
            scroll: Some((doc.scroll_x, doc.scroll_y)), ..Default::default() };
        let mut stack = Vec::new();
        let mut owners = std::collections::HashSet::new();
        let mut fixed_depth = 0usize;
        for (index, command) in list.commands.iter().enumerate() {
            match command {
                PaintCmd::BeginFixedPosition => fixed_depth += 1,
                PaintCmd::EndFixedPosition => {
                    let Some(depth) = fixed_depth.checked_sub(1) else { return Self::default(); };
                    fixed_depth = depth;
                }
                PaintCmd::BeginStackingContext { node_id, .. } => {
                    if doc.animation_overrides.contains_key(node_id) && !owners.insert(*node_id) {
                        return Self::default();
                    }
                    stack.push((index, *node_id, fixed_depth));
                }
                PaintCmd::EndStackingContext => {
                    let Some((begin, id, fixed)) = stack.pop() else { return Self::default(); };
                    if !doc.animation_overrides.contains_key(&id) { continue; }
                    let Some(node) = doc.get_node(id) else { return Self::default(); };
                    let Some(PaintCmd::PushOpacity { alpha }) = list.commands.get(begin + 1) else { return Self::default(); };
                    if id == 0 || fixed != 0 || fixed_depth != 0
                        || !alpha.is_finite() || *alpha <= 0.0 || *alpha >= 1.0
                        || list.commands.get(index.wrapping_sub(1)) != Some(&PaintCmd::PopOpacity)
                        || matches!(node.used_display(), Display::None | Display::Contents)
                        || matches!(node.tag.as_str(), "html" | "body" | "input" | "textarea" | "select" | "button" | "svg")
                    { return Self::default(); }
                    #[cfg(test)]
                    count_work(2);
                    result.slots.insert(id, Slot {
                        recorded: RecordedBackgroundPosition { node_id: id, command: begin + 1,
                            geometry: [node.layout.border_rect, node.layout.padding_rect, node.layout.content_rect],
                            lengths: Default::default() },
                        style: node.style.clone(), command: list.commands[begin + 1].clone(),
                        opacity_scope: Some((list.commands[begin].clone(), index)),
                    });
                }
                _ => {}
            }
        }
        if !stack.is_empty() || fixed_depth != 0 || result.slots.len() != doc.animation_overrides.len() {
            return Self::default();
        }
        result
    }

    pub(super) fn patch(
        &mut self,
        doc: &Document,
        list: &mut display_list::DisplayList,
        previous: &std::collections::HashMap<u32, Vec<(String, String)>>,
    ) -> bool {
        use display_list::PaintCmd;
        if self.slots.is_empty()
            || self.generation != doc.layout_generation
            || !self
                .root_style
                .as_ref()
                .is_some_and(|style| std::sync::Arc::ptr_eq(style, &doc.root.style))
            || if self.opacity {
                !opacity_only_samples(&doc.animation_overrides) || !opacity_only_samples(previous)
                    || self.scroll != Some((doc.scroll_x, doc.scroll_y))
                    || previous.keys().any(|id| !doc.animation_overrides.contains_key(id))
            } else {
                !position_only_samples(&doc.animation_overrides) || !position_only_samples(previous)
            }
        {
            return false;
        }
        if self.opacity && self.slots.iter().any(|(id, slot)|
            doc.get_node(*id).is_none_or(|node| !slot.matches_source(node, list))) {
            return false;
        }
        let changed: std::collections::HashSet<_> = previous
            .keys()
            .chain(doc.animation_overrides.keys())
            .copied()
            .filter(|id| previous.get(id) != doc.animation_overrides.get(id))
            .collect();
        if changed.is_empty() {
            return false;
        }
        let mut replacements = Vec::with_capacity(changed.len());
        for id in changed {
            let Some(slot) = self.slots.get(&id) else {
                return false;
            };
            let Some(node) = doc.get_node(id) else {
                return false;
            };
            if !slot.matches_source(node, list) {
                return false;
            }
            let mut style = node.style.as_ref().clone();
            if let Some(properties) = doc.animation_overrides.get(&id) {
                for (property, value) in properties {
                    crate::css::apply_property(&mut style, property, value);
                }
            }
            let mut command = slot.command.clone();
            if slot.opacity_scope.is_some() {
                let mut old_style = node.style.as_ref().clone();
                if let Some(properties) = previous.get(&id) {
                    for (property, value) in properties { crate::css::apply_property(&mut old_style, property, value); }
                }
                let PaintCmd::PushOpacity { alpha } = &mut command else { return false; };
                if *alpha != old_style.effects.opacity || !alpha.is_finite()
                    || *alpha <= 0.0 || *alpha >= 1.0
                    || !style.effects.opacity.is_finite() || style.effects.opacity <= 0.0 || style.effects.opacity >= 1.0
                { return false; }
                *alpha = style.effects.opacity;
                replacements.push((id, command));
                continue;
            }
            let PaintCmd::Gradient {
                rect, container, ..
            } = &mut command
            else {
                return false;
            };
            let replacement = display_list_builder::background_gradient_rect(
                style.background.background_size,
                &style.background.background_size_w,
                &style.background.background_size_h,
                &style.background.background_position_x,
                &style.background.background_position_y,
                slot.recorded.lengths,
                *container,
                style.background.background_repeat,
            );
            if replacement.w != rect.w
                || replacement.h != rect.h
                || ![replacement.x, replacement.y, replacement.w, replacement.h]
                    .into_iter()
                    .all(f32::is_finite)
            {
                return false;
            }
            *rect = replacement;
            replacements.push((id, command));
        }
        // Validate the complete batch before mutating any published commands.
        for (id, command) in replacements {
            let slot = self.slots.get_mut(&id).unwrap();
            list.commands[slot.recorded.command] = command.clone();
            slot.command = command;
        }
        #[cfg(test)]
        count_work(3);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn make_renderer(tiled: bool) -> Renderer {
        let mut renderer =
            Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
        renderer.use_tiles = tiled;
        renderer
    }

    fn source(extra: &str, top: u32, repeat: &str) -> String {
        format!(
            "<!doctype html><style>body{{margin:0;background:white;font:16px 'Rune Cache Fixture'}}\
            @keyframes neutral{{from{{background-position:100% 0}}to{{background-position:-100% 0}}}}\
            #owner{{position:absolute;left:11.375px;top:{top}px;width:137.5px;height:43.25px;\
            border:2px solid #246;border-radius:7.5px;padding:3.25px;\
            background:linear-gradient(to right,#e34556 50%,#2467bc 50%);\
            background-size:200% 100%;background-repeat:{repeat};animation:neutral 10s linear infinite;{extra}}}\
            .static{{margin:3px;height:18px}}#spacer{{height:2600px}}\
            </style><body><div id=owner></div><div id=spacer>{}</div></body>",
            "<p class=static>Unchanged static text</p>".repeat(24)
        )
    }

    fn sample(renderer: &mut Renderer, doc: &mut Document, seconds: u64) -> bool {
        let now = Instant::now();
        for state in doc
            .active_animations
            .iter_mut()
            .chain(doc.finished_animations.iter_mut())
        {
            state.start_time = now - Duration::from_secs(seconds);
            state.paused_at = Some(now);
            state.animation.play_state_paused = true;
        }
        let previous =
            animation_override_rects_with_ids(&doc.root, &doc.animation_overrides, 240.0, 160.0);
        let sampled = doc.tick_animations_with_changed_owners(now);
        let damage = sampled_animation_paint_damage(doc, previous, &sampled, 240.0, 160.0);
        let (visible, record) =
            renderer.invalidate_sampled_animation_paint_damage(&damage, doc, 240.0, 160.0);
        if record {
            renderer.invalidate_animation_paint_only_display_list();
        }
        visible
    }

    fn paint(renderer: &mut Renderer, doc: &mut Document, scale: f32) -> Pixmap {
        let mut pixels = Pixmap::new((240.0 * scale) as u32, (160.0 * scale) as u32).unwrap();
        renderer.render_in_viewport(doc, &mut pixels, scale, Some((240.0, 160.0)));
        pixels
    }

    fn assert_canonical(reference: &mut Renderer, doc: &Document, actual: &Pixmap, scale: f32) {
        reference.invalidate_display_list();
        reference.tile_manager.invalidate_all();
        reference.paint_segments = None;
        let expected = paint(reference, &mut doc.clone(), scale);
        let first = actual
            .data()
            .chunks_exact(4)
            .zip(expected.data().chunks_exact(4))
            .enumerate()
            .find(|(_, (a, b))| a != b)
            .map(|(index, (a, b))| {
                (
                    index % actual.width() as usize,
                    index / actual.width() as usize,
                    a,
                    b,
                )
            });
        assert!(
            first.is_none(),
            "DPR={scale}: first pixel difference {first:?}"
        );
    }

    fn opacity_source(fixed: bool) -> String {
        format!("<!doctype html><style>html,body{{margin:0;background:white;font:16px 'Rune Cache Fixture'}}\
            @keyframes alpha{{from{{opacity:.2}}to{{opacity:.8}}}}\
            #outer,#inner,#sibling{{animation:alpha 10s linear infinite}}\
            #outer{{position:absolute;left:11.375px;top:19.25px;width:137.5px;height:65.25px;\
            border:2px solid #246;border-radius:7.5px;background:#daebfa;overflow:hidden}}\
            #inner{{position:relative;margin:7.25px;width:97.5px;height:35.5px;background:#fca;border:1px solid #853}}\
            #sibling{{position:absolute;left:162.25px;top:34.5px;width:64.5px;height:55.25px;background:#acd}}\
            #picture{{width:18.5px;height:15.25px}}#spacer{{height:260px}}\
            #fixed{{position:fixed;left:0;top:0;width:240px;height:160px;z-index:10;background:rgba(10,20,30,.04)}}\
            </style><body><div id=outer>Neutral parent<div id=inner>Nested text<img id=picture width=2 height=2></div></div>\
            <div id=sibling>Sibling text</div><div id=spacer>Static text</div>{}</body>",
            if fixed { "<div id=fixed></div>" } else { "" })
    }

    fn opacity_fixture(renderer: &mut Renderer, fixed: bool) -> Document {
        opacity_fixture_with_effects(renderer, fixed, "")
    }

    fn opacity_fixture_with_effects(renderer: &mut Renderer, fixed: bool, effects: &str) -> Document {
        let html = opacity_source(fixed).replace("border:2px solid #246;",
            &format!("border:2px solid #246;{effects}"));
        let mut doc = renderer.load_html_vp(&html, 240.0, 160.0);
        let id = doc.get_element_by_id("picture").unwrap();
        let image = doc.find_webcore_mut(id).unwrap();
        image.image_data = Some(std::sync::Arc::new(vec![180, 30, 50, 255, 40, 150, 200, 200,
            20, 180, 80, 255, 220, 160, 30, 150]));
        image.image_width = 2; image.image_height = 2;
        image.image_data_width = 2; image.image_data_height = 2;
        doc
    }

    #[test]
    fn opacity_command_patch_nested_siblings_text_images_and_segments_match_cold_pixels_without_records() {
        for tiled in [false, true] {
            for scale in [1.0, 2.0] {
                for fixed in [false, true] {
                    let mut renderer = make_renderer(tiled);
                    let mut reference = make_renderer(tiled);
                    let mut doc = opacity_fixture(&mut renderer, fixed);
                    assert!(sample(&mut renderer, &mut doc, 1));
                    let initial = paint(&mut renderer, &mut doc, scale);
                    assert_canonical(&mut reference, &doc, &initial, scale);
                    assert!(renderer.background_position_commands.opacity);
                    assert_eq!(renderer.background_position_commands.slots.len(), 3);
                    if tiled && fixed { assert!(renderer.paint_segments.is_some(), "fixture must exercise projection"); }
                    let records = renderer.animation_command_test_work[1];
                    WORK.with(|work| work.set([0; 4]));
                    for seconds in [3, 5, 7, 9] {
                        assert!(sample(&mut renderer, &mut doc, seconds));
                        let actual = paint(&mut renderer, &mut doc, scale);
                        assert_eq!(renderer.animation_command_test_work[1], records,
                            "tiled={tiled} DPR={scale} fixed={fixed} seconds={seconds}");
                        assert_canonical(&mut reference, &doc, &actual, scale);
                    }
                    assert_eq!(WORK.with(|work| work.get()[3]), 4);
                }
            }
        }
    }

    #[test]
    fn opacity_command_patch_static_effects_and_fixed_siblings_keep_canonical_pixels_without_records() {
        for tiled in [false, true] {
            for scale in [1.0, 2.0] {
                for effects in [
                    "transform:translate(.25px,.5px);",
                    "filter:blur(.5px);",
                    "mask-image:linear-gradient(to right,transparent,black);",
                    "clip-path:polygon(0 0,100% 0,90% 100%,0 100%);",
                ] {
                    let mut renderer = make_renderer(tiled);
                    let mut reference = make_renderer(tiled);
                    let mut doc = opacity_fixture_with_effects(&mut renderer, true, effects);
                    sample(&mut renderer, &mut doc, 1);
                    let initial = paint(&mut renderer, &mut doc, scale);
                    assert_canonical(&mut reference, &doc, &initial, scale);
                    assert!(renderer.background_position_commands.opacity, "effects={effects}");
                    assert_eq!(renderer.background_position_commands.slots.len(), 3);
                    if tiled { assert!(renderer.paint_segments.is_some(), "must exercise fixed projection: {effects}"); }
                    let records = renderer.animation_command_test_work[1];
                    WORK.with(|work| work.set([0; 4]));
                    for seconds in [3, 7] {
                        assert!(sample(&mut renderer, &mut doc, seconds));
                        let actual = paint(&mut renderer, &mut doc, scale);
                        assert_eq!(renderer.animation_command_test_work[1], records,
                            "tiled={tiled} DPR={scale} effects={effects}");
                        assert_canonical(&mut reference, &doc, &actual, scale);
                    }
                    assert_eq!(WORK.with(|work| work.get()[3]), 2);
                }
            }
        }
    }

    #[test]
    fn opacity_command_patch_boundaries_mixed_removed_samples_and_stale_slots_are_atomic() {
        for mutation in 0..10 {
            let mut renderer = make_renderer(true);
            let mut doc = opacity_fixture(&mut renderer, true);
            sample(&mut renderer, &mut doc, 1);
            paint(&mut renderer, &mut doc, 1.0);
            let owner = doc.get_element_by_id("outer").unwrap();
            let inner = doc.get_element_by_id("inner").unwrap();
            sample(&mut renderer, &mut doc, 3);
            match mutation {
                0 | 1 => { doc.animation_overrides.insert(inner, vec![("opacity".into(),
                    if mutation == 0 { "0" } else { "1" }.into())]); }
                2 => { doc.animation_overrides.get_mut(&owner).unwrap().push(("background-color".into(), "red".into())); }
                3 => { doc.animation_overrides.remove(&inner); }
                4 => { renderer.background_position_commands.slots.get_mut(&inner).unwrap().recorded.command = usize::MAX; }
                5 => {
                    let node = doc.find_webcore_mut(inner).unwrap();
                    std::sync::Arc::make_mut(&mut node.style).background.background_color = Color::rgb(200, 50, 80);
                }
                6 => { doc.find_webcore_mut(inner).unwrap().layout.border_rect.x += 0.25; }
                7 => { doc.layout_generation += 1; }
                8 => { doc.scroll_y += 0.25; }
                _ => {
                    doc.animation_overrides.insert(inner,
                        renderer.cached_display_list_animation_sample[&inner].clone());
                    let node = doc.find_webcore_mut(inner).unwrap();
                    std::sync::Arc::make_mut(&mut node.style).background.background_color = Color::rgb(100, 150, 200);
                }
            }
            let before = renderer.cached_display_list.as_ref().unwrap().commands.clone();
            assert!(!renderer.background_position_commands.patch(&doc,
                renderer.cached_display_list.as_mut().unwrap(), &renderer.cached_display_list_animation_sample),
                "mutation={mutation}");
            assert_eq!(renderer.cached_display_list.as_ref().unwrap().commands, before);
        }
        // A duplicate canonical owner is not an authenticated single slot.
        let mut renderer = make_renderer(false);
        let mut doc = opacity_fixture(&mut renderer, false);
        sample(&mut renderer, &mut doc, 1);
        paint(&mut renderer, &mut doc, 1.0);
        let owner = doc.get_element_by_id("outer").unwrap();
        let mut list = renderer.cached_display_list.as_ref().unwrap().clone();
        list.commands.extend([
            display_list::PaintCmd::BeginStackingContext { node_id: owner, z_index: 0 },
            display_list::PaintCmd::PushOpacity { alpha: 0.5 },
            display_list::PaintCmd::PopOpacity, display_list::PaintCmd::EndStackingContext,
        ]);
        assert!(BackgroundPositionCommands::capture(&doc, &list, Vec::new()).slots.is_empty());
    }

    #[test]
    fn opacity_command_patch_font_image_source_resize_and_boundary_fallbacks_match_cold_pixels() {
        for scale in [1.0, 2.0] {
            for mutation in 0..8 {
                let mut renderer = make_renderer(true);
                let mut reference = make_renderer(true);
                let mut doc = opacity_fixture(&mut renderer, true);
                sample(&mut renderer, &mut doc, 1);
                paint(&mut renderer, &mut doc, scale);
                let owner = doc.get_element_by_id("outer").unwrap();
                sample(&mut renderer, &mut doc, 3);
                match mutation {
                    0 | 1 => { doc.animation_overrides.insert(owner, vec![("opacity".into(),
                        if mutation == 0 { "0" } else { "1" }.into())]); }
                    2 => { doc.animation_overrides.get_mut(&owner).unwrap().push(("background-color".into(), "red".into())); }
                    3 => { doc.animation_overrides.remove(&owner); }
                    4 => {
                        let node = doc.find_webcore_mut(owner).unwrap();
                        std::sync::Arc::make_mut(&mut node.style).background.background_color = Color::rgb(200, 50, 80);
                    }
                    5 => { renderer.font_system.db_mut().set_sans_serif_family("Changed opacity font environment"); }
                    6 => {
                        let id = doc.get_element_by_id("picture").unwrap();
                        doc.find_webcore_mut(id).unwrap().image_data = Some(std::sync::Arc::new([30, 200, 90, 255].repeat(4)));
                        renderer.dynamic_bitmap_paint_pending = true;
                    }
                    _ => {
                        doc.viewport_w = 220.0;
                        let engine = renderer.layout_engine();
                        engine.viewport_h = 160.0;
                        engine.layout_no_cascade(&mut doc, 220.0);
                    }
                }
                let records = renderer.animation_command_test_work[1];
                let actual = paint(&mut renderer, &mut doc, scale);
                assert!(renderer.animation_command_test_work[1] > records, "mutation={mutation} DPR={scale}");
                assert_canonical(&mut reference, &doc, &actual, scale);
            }
        }
    }

    #[test]
    fn background_position_static_recording_has_zero_sidecar_work_or_storage() {
        let mut renderer = make_renderer(true);
        let html = format!(
            "<style>div{{height:20px;background:linear-gradient(red,blue)}}</style>{}",
            "<div>Static gradient</div>".repeat(20)
        );
        let mut doc = renderer.load_html_vp(&html, 240.0, 160.0);
        assert!(doc.animation_overrides.is_empty());
        WORK.with(|work| work.set([0; 4]));
        for _ in 0..3 {
            renderer.invalidate_display_list();
            paint(&mut renderer, &mut doc, 1.0);
            assert_eq!(renderer.background_position_commands.slots.capacity(), 0);
            assert!(renderer.background_position_commands.root_style.is_none());
        }
        assert_eq!(WORK.with(std::cell::Cell::get), [0; 4]);
    }

    #[test]
    fn background_position_samples_and_removal_have_exact_pixels_without_band_records() {
        for tiled in [false, true] {
            for scale in [1.0, 2.0] {
                for repeat in ["repeat", "no-repeat", "round", "space"] {
                    let mut renderer = make_renderer(tiled);
                    let mut reference = make_renderer(tiled);
                    let mut doc = renderer.load_html_vp(&source("", 19, repeat), 240.0, 160.0);
                    assert!(!doc.active_animations.is_empty());
                    sample(&mut renderer, &mut doc, 1);
                    let initial = paint(&mut renderer, &mut doc, scale);
                    assert!(
                        !renderer.background_position_commands.slots.is_empty(),
                        "must seed authenticated slots"
                    );
                    assert_canonical(&mut reference, &doc, &initial, scale);
                    let generation = doc.layout_generation;
                    let records = renderer.animation_command_test_work[1];
                    for seconds in [3, 5, 7] {
                        assert!(sample(&mut renderer, &mut doc, seconds));
                        let patched = WORK.with(std::cell::Cell::get)[3];
                        let pixels = paint(&mut renderer, &mut doc, scale);
                        assert_eq!(WORK.with(std::cell::Cell::get)[3], patched + 1);
                        assert_eq!(
                            renderer.animation_command_test_work[1], records,
                            "stationary background-position samples must not record a band"
                        );
                        assert_eq!(doc.layout_generation, generation);
                        assert_canonical(&mut reference, &doc, &pixels, scale);
                    }
                    let old = animation_override_rects_with_ids(
                        &doc.root,
                        &doc.animation_overrides,
                        240.0,
                        160.0,
                    );
                    doc.active_animations.clear();
                    doc.finished_animations.clear();
                    let sampled = doc.tick_animations_with_changed_owners(Instant::now());
                    assert!(sampled.changed && doc.animation_overrides.is_empty());
                    let damage = sampled_animation_paint_damage(&doc, old, &sampled, 240.0, 160.0);
                    assert!(
                        renderer
                            .invalidate_sampled_animation_paint_damage(&damage, &doc, 240.0, 160.0)
                            .1
                    );
                    renderer.invalidate_animation_paint_only_display_list();
                    let pixels = paint(&mut renderer, &mut doc, scale);
                    assert_eq!(
                        renderer.animation_command_test_work[1], records,
                        "removal restores base commands without recording"
                    );
                    assert_canonical(&mut reference, &doc, &pixels, scale);
                }
            }
        }
    }

    #[test]
    fn background_position_offscreen_ticks_and_scroll_entry_keep_current_sample() {
        for tiled in [false, true] {
            for scale in [1.0, 2.0] {
                let mut renderer = make_renderer(tiled);
                let mut reference = make_renderer(tiled);
                let mut doc = renderer.load_html_vp(&source("", 2000, "repeat"), 240.0, 160.0);
                sample(&mut renderer, &mut doc, 1);
                let initial = paint(&mut renderer, &mut doc, scale);
                let work = renderer.animation_command_test_work;
                for seconds in [3, 5, 7] {
                    assert!(!sample(&mut renderer, &mut doc, seconds));
                    assert_eq!(renderer.animation_command_test_work, work);
                }
                assert_canonical(&mut reference, &doc, &initial, scale);
                doc.viewport_scroll_to(0.0, 1960.0, 240.0, 160.0);
                let pixels = paint(&mut renderer, &mut doc, scale);
                assert_eq!(
                    renderer.animation_command_test_work[1],
                    work[1] + 1,
                    "scroll entry must refresh commands for the current hidden sample"
                );
                assert_canonical(&mut reference, &doc, &pixels, scale);
            }
        }
    }

    #[test]
    fn background_position_unsupported_effects_and_layers_record_canonically() {
        for tiled in [false, true] {
            for scale in [1.0, 2.0] {
                for extra in [
                    "filter:blur(2px)",
                    "opacity:0.7",
                    "transform:translateX(3px)",
                    "translate:3px 0",
                    "rotate:3deg",
                    "scale:1.1",
                    "will-change:transform",
                    "background-image:linear-gradient(red,blue),linear-gradient(green,white)",
                ] {
                    let mut renderer = make_renderer(tiled);
                    let mut reference = make_renderer(tiled);
                    let mut doc = renderer.load_html_vp(&source(extra, 19, "repeat"), 240.0, 160.0);
                    sample(&mut renderer, &mut doc, 1);
                    WORK.with(|work| work.set([0; 4]));
                    paint(&mut renderer, &mut doc, scale);
                    assert_eq!(
                        WORK.with(std::cell::Cell::get),
                        [0; 4],
                        "unsupported owner inputs must keep the original recorder: {extra}"
                    );
                    let records = renderer.animation_command_test_work[1];
                    assert!(sample(&mut renderer, &mut doc, 3));
                    let pixels = paint(&mut renderer, &mut doc, scale);
                    assert!(
                        renderer.animation_command_test_work[1] > records,
                        "{extra} must fall back"
                    );
                    assert_canonical(&mut reference, &doc, &pixels, scale);
                }
            }
        }
    }

    #[test]
    fn background_position_sidecar_rejects_stale_sources_and_indices_atomically() {
        for mutation in 0..5 {
            let mut renderer = make_renderer(false);
            let mut doc = renderer.load_html_vp(&source("", 19, "repeat"), 240.0, 160.0);
            sample(&mut renderer, &mut doc, 1);
            paint(&mut renderer, &mut doc, 1.0);
            let owner = doc.get_element_by_id("owner").unwrap();
            assert!(
                renderer
                    .background_position_commands
                    .slots
                    .contains_key(&owner)
            );
            sample(&mut renderer, &mut doc, 3);
            match mutation {
                0 => {
                    renderer
                        .background_position_commands
                        .slots
                        .get_mut(&owner)
                        .unwrap()
                        .recorded
                        .command = usize::MAX
                }
                1 => {
                    let node = doc.find_webcore_mut(owner).unwrap();
                    node.style = std::sync::Arc::new(node.style.as_ref().clone());
                }
                2 => doc.find_webcore_mut(owner).unwrap().layout.border_rect.x += 1.0,
                3 => doc.layout_generation += 1,
                _ => {
                    doc.animation_overrides
                        .get_mut(&owner)
                        .unwrap()
                        .push(("opacity".into(), "0.5".into()));
                }
            }
            let before = renderer
                .cached_display_list
                .as_ref()
                .unwrap()
                .commands
                .clone();
            assert!(!renderer.background_position_commands.patch(
                &doc,
                renderer.cached_display_list.as_mut().unwrap(),
                &renderer.cached_display_list_animation_sample
            ));
            assert_eq!(
                renderer.cached_display_list.as_ref().unwrap().commands,
                before,
                "failed validation must not publish a partial batch: mutation {mutation}"
            );
        }
    }

    #[test]
    fn background_position_environment_and_resource_fences_record_canonically() {
        for tiled in [false, true] {
            for mutation in 0..6 {
                let mut renderer = make_renderer(tiled);
                let mut reference = make_renderer(tiled);
                let mut doc = renderer.load_html_vp(&source("", 19, "repeat"), 240.0, 160.0);
                sample(&mut renderer, &mut doc, 1);
                paint(&mut renderer, &mut doc, 1.0);
                let records = renderer.animation_command_test_work[1];
                assert!(sample(&mut renderer, &mut doc, 3));
                match mutation {
                    0 => renderer.cached_tile_paint_key.as_mut().unwrap().0 += 1,
                    1 => renderer.pending_resource_relayout = true,
                    2 => {
                        let id = doc.get_element_by_id("owner").unwrap();
                        let node = doc.find_webcore_mut(id).unwrap();
                        std::sync::Arc::make_mut(&mut node.style).font.font_size = CssLength::Px(20.0);
                    }
                    3 => {
                        doc.layout_generation += 1;
                        doc.rebuild_node_index();
                    }
                    4 => renderer.cached_display_list_viewport.0 += 1.0,
                    _ => renderer.invalidate_display_list(),
                }
                let pixels = paint(&mut renderer, &mut doc, 1.0);
                assert!(
                    renderer.animation_command_test_work[1] > records,
                    "an invalidation fence must use canonical recording: mutation {mutation}"
                );
                assert_canonical(&mut reference, &doc, &pixels, 1.0);
            }
        }
    }

    #[test]
    fn background_position_batch_index_failure_never_patches_another_owner() {
        let mut renderer = make_renderer(false);
        let html = source("", 19, "repeat").replace(
            "<div id=owner></div>",
            "<div id=owner></div><div id=second style='position:absolute;left:170px;top:20px;\
            width:30px;height:30px;background:linear-gradient(red,blue);background-size:200%;\
            animation:neutral 10s linear infinite'></div>",
        );
        let mut doc = renderer.load_html_vp(&html, 240.0, 160.0);
        sample(&mut renderer, &mut doc, 1);
        paint(&mut renderer, &mut doc, 1.0);
        let second = doc.get_element_by_id("second").unwrap();
        assert_eq!(renderer.background_position_commands.slots.len(), 2);
        sample(&mut renderer, &mut doc, 3);
        renderer
            .background_position_commands
            .slots
            .get_mut(&second)
            .unwrap()
            .recorded
            .command = usize::MAX;
        let before = renderer
            .cached_display_list
            .as_ref()
            .unwrap()
            .commands
            .clone();
        assert!(!renderer.background_position_commands.patch(
            &doc,
            renderer.cached_display_list.as_mut().unwrap(),
            &renderer.cached_display_list_animation_sample
        ));
        assert_eq!(
            renderer.cached_display_list.as_ref().unwrap().commands,
            before
        );
    }
}
