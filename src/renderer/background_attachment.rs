use super::display_list::{BackgroundPaintSpace, DisplayList, PaintCmd};
use super::{Renderer, compositor, display_list_replay, tiles};
use crate::types::{ComputedStyle, Document, Rect};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tiny_skia::Transform;

fn space(command: &PaintCmd) -> Option<BackgroundPaintSpace> {
    match command {
        PaintCmd::BackgroundColor { space, .. } | PaintCmd::BackgroundImage { space, .. }
        | PaintCmd::Gradient { space, .. } | PaintCmd::PushTextGradient { space, .. } => Some(*space),
        _ => None,
    }
}

fn union(a: Rect, b: Rect) -> Rect {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    Rect::new(x, y, a.right().max(b.right()) - x, a.bottom().max(b.bottom()) - y)
}

fn intersection(a: Rect, b: Rect) -> Rect {
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    Rect::new(x, y, (a.right().min(b.right()) - x).max(0.0),
        (a.bottom().min(b.bottom()) - y).max(0.0))
}

fn finite(rect: Rect) -> bool {
    [rect.x, rect.y, rect.w, rect.h, rect.right(), rect.bottom()]
        .into_iter().all(f32::is_finite) && rect.w >= 0.0 && rect.h >= 0.0
}

struct Owner {
    style: Arc<ComputedStyle>,
    geometry: [Rect; 3],
    extent: (f32, f32),
    ancestors: Vec<(u32, f32, f32)>,
}

impl Owner {
    fn capture(doc: &Document, id: u32) -> Option<Self> {
        let owner = doc.get_node(id)?;
        let mut node = &doc.root;
        let mut ancestors = Vec::new();
        for &index in doc.node_index.get(&id)? {
            if node.node_id != 0 {
                ancestors.push((node.node_id, node.layout.scroll_left, node.layout.scroll_top));
            }
            node = node.children.get(index as usize)?;
        }
        if node.node_id != id { return None; }
        Some(Self {
            style: owner.style.clone(),
            geometry: [owner.layout.content_rect, owner.layout.padding_rect, owner.layout.border_rect],
            extent: (owner.layout.scroll_width, owner.layout.scroll_height), ancestors,
        })
    }

    fn valid(&self, doc: &Document, id: u32) -> bool {
        doc.get_node(id).is_some_and(|node| Arc::ptr_eq(&self.style, &node.style)
            && node.layout.scroll_left.is_finite() && node.layout.scroll_top.is_finite()
            && self.geometry == [node.layout.content_rect, node.layout.padding_rect, node.layout.border_rect]
            && self.extent == (node.layout.scroll_width, node.layout.scroll_height))
            && self.ancestors.iter().all(|&(id, x, y)| doc.get_node(id).is_some_and(|node|
                node.layout.scroll_left == x && node.layout.scroll_top == y))
    }
}

struct Slot {
    command: usize,
    space: BackgroundPaintSpace,
    bounds: Rect,
    transform: Transform,
    clip: Option<Rect>,
    fixed: bool,
    anchor: Positions,
    anchor_bounds: Rect,
    anchor_space: BackgroundPaintSpace,
    text: bool,
    text_ink: Option<Rect>,
    contexts: Vec<usize>,
}

#[derive(PartialEq)]
enum ContextValue {
    Transform(u32, [f32; 6]),
    Clip(Rect, [f32; 4], [f32; 4]),
}

impl ContextValue {
    fn read(command: &PaintCmd, overrides: Option<&HashMap<u32, [f32; 6]>>) -> Option<Self> {
        match command {
            PaintCmd::PushTransform { node_id, transform } => Some(Self::Transform(*node_id,
                overrides.and_then(|map| map.get(node_id)).copied().unwrap_or(*transform))),
            PaintCmd::PushClip { rect, radius, radius_y } => Some(Self::Clip(*rect, *radius, *radius_y)),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
struct Positions([(f32, f32); 3]);

impl Positions {
    fn capture(command: &PaintCmd) -> Self {
        let point = |rect: &Rect| (rect.x, rect.y);
        Self(match command {
            PaintCmd::Gradient { rect, container, clip, .. } => [point(rect), point(container), point(clip)],
            PaintCmd::BackgroundImage { container, clip, pos_x, pos_y, .. } =>
                [point(container), point(clip), (*pos_x, *pos_y)],
            PaintCmd::PushTextGradient { rect, clip, .. } =>
                [point(rect), point(clip), point(clip)],
            PaintCmd::BackgroundColor { rect, .. } => [point(rect); 3],
            _ => unreachable!("attachment command"),
        })
    }
}

#[derive(Default)]
struct ListIndex {
    slots: Vec<Slot>,
    owners: HashMap<u32, Option<Owner>>,
    padding: Option<(u32, u32)>,
    contexts: Vec<(usize, ContextValue)>,
}

impl ListIndex {
    fn capture(list: &DisplayList, doc: &Document) -> Self {
        Self::capture_with_transforms(list, doc, None)
    }

    fn capture_with_transforms(list: &DisplayList, doc: &Document,
        overrides: Option<&HashMap<u32, [f32; 6]>>) -> Self {
        let mut result = Self::default();
        if !list.commands.iter().any(|command| space(command).is_some_and(|space|
            space != BackgroundPaintSpace::Scroll)) { return result; }
        result.padding = display_list_replay::tile_filter_sampling_padding(&list.commands, 1.0);
        let mut transform = Transform::identity();
        let mut transforms = Vec::new();
        let mut transform_commands = Vec::new();
        let mut clip = None;
        let mut clips = Vec::new();
        let mut clip_commands = Vec::new();
        let mut fixed = false;
        let mut fixed_stack = Vec::new();
        let mut seen_contexts = HashSet::new();
        let mut clip_transforms = Vec::new();
        for (index, command) in list.commands.iter().enumerate() {
            match command {
                PaintCmd::PushTransform { node_id, transform: m } => {
                    transforms.push(transform);
                    transform_commands.push(index);
                    let m = overrides.and_then(|map| map.get(node_id)).unwrap_or(m);
                    transform = transform.pre_concat(Transform::from_row(m[0], m[1], m[2], m[3], m[4], m[5]));
                }
                PaintCmd::PopTransform => {
                    transform = transforms.pop().unwrap_or_default(); transform_commands.pop();
                }
                PaintCmd::BeginFixedPosition => {
                    fixed_stack.push((fixed, transform, std::mem::take(&mut transform_commands)));
                    fixed = true; transform = Transform::identity();
                }
                PaintCmd::EndFixedPosition => {
                    if let Some(previous) = fixed_stack.pop() { (fixed, transform, transform_commands) = previous; }
                }
                PaintCmd::PushClip { rect, .. } => {
                    clips.push(clip);
                    clip_commands.push(index);
                    clip_transforms.push(transform_commands.clone());
                    let rect = crate::types::transformed_rect(*rect, transform);
                    clip = Some(clip.map_or(rect, |previous| intersection(previous, rect)));
                }
                PaintCmd::PushClipPath { .. } | PaintCmd::PushClipSvgPath { .. } => {
                    clips.push(clip); clip_commands.push(index);
                    clip_transforms.push(transform_commands.clone());
                }
                PaintCmd::PopClip => {
                    clip = clips.pop().unwrap_or(None); clip_commands.pop(); clip_transforms.pop();
                }
                _ => {}
            }
            let Some(space) = space(command).filter(|space| *space != BackgroundPaintSpace::Scroll) else {
                continue;
            };
            if let BackgroundPaintSpace::Local { node_id, .. } = space {
                result.owners.entry(node_id).or_insert_with(|| Owner::capture(doc, node_id));
            }
            let mut contexts = Vec::new();
            for &command in transform_commands.iter().chain(&clip_commands)
                .chain(clip_transforms.iter().flatten()) {
                if !contexts.contains(&command) { contexts.push(command); }
                if seen_contexts.insert(command) {
                    if let Some(value) = ContextValue::read(&list.commands[command], overrides) {
                        result.contexts.push((command, value));
                    }
                }
            }
            let bounds = match command {
                PaintCmd::PushTextGradient { .. } => Rect::default(),
                _ => display_list_replay::cmd_bounds(command).unwrap_or_default(),
            };
            let bounds = crate::types::transformed_rect(bounds, transform);
            result.slots.push(Slot { command: index, space, bounds, transform, clip, fixed,
                anchor: Positions::capture(command), anchor_bounds: bounds, anchor_space: space,
                text: matches!(command, PaintCmd::PushTextGradient { .. }), text_ink: None, contexts });
        }
        for slot in &mut result.slots { slot.anchor_bounds = slot.bounds; }
        result
    }

    fn validate(&self, list: &DisplayList, doc: &Document) -> bool {
        self.slots.iter().all(|slot| list.commands.get(slot.command).and_then(space) == Some(slot.space))
            && self.owners.iter().all(|(&id, owner)| owner.as_ref().is_some_and(|owner| owner.valid(doc, id)))
    }

    fn context_changed(&self, list: &DisplayList, overrides: Option<&HashMap<u32, [f32; 6]>>) -> bool {
        self.contexts.iter().any(|(index, previous)| list.commands.get(*index)
            .and_then(|command| ContextValue::read(command, overrides)).as_ref() != Some(previous))
    }

    fn resolve_text_ink(&mut self, list: &DisplayList, fonts: &mut cosmic_text::FontSystem,
        glyphs: &mut cosmic_text::SwashCache, scale: f32, origin: (f32, f32),
        retained: Option<&tiles::TileManager>) {
        for slot in self.slots.iter_mut().filter(|slot| slot.text) {
            // The existing ink API covers ordinary retained glyph placement.
            // Transformed/fixed glyph scratch rasters retain the clip fallback.
            if slot.fixed || slot.transform != Transform::identity() { continue; }
            let mut depth = 1;
            let mut bounds = None;
            let mut complete = false;
            for command in &list.commands[slot.command + 1..] {
                match command {
                    PaintCmd::PushTextGradient { .. } => depth += 1,
                    PaintCmd::PopTextGradient => {
                        depth -= 1;
                        if depth == 0 { complete = true; break; }
                    }
                    PaintCmd::PushTransform { .. } | PaintCmd::PopTransform
                    | PaintCmd::BeginFixedPosition | PaintCmd::EndFixedPosition => break,
                    PaintCmd::Text { .. } if depth == 1 => {
                        let Some(ink) = super::text_ink_at_retained_origins(command, fonts, glyphs,
                            scale, origin, retained) else { break; };
                        if ink.w > 0.0 && ink.h > 0.0 {
                            bounds = Some(bounds.map_or(ink, |previous| union(previous, ink)));
                        }
                    }
                    _ => {}
                }
            }
            if complete { slot.text_ink = Some(bounds.unwrap_or_default()); }
        }
    }

    fn changed(&self, doc: &Document, viewport_changed: bool) -> bool {
        self.owners.iter().any(|(&id, owner)| owner.as_ref().is_some_and(|owner| !owner.valid(doc, id)))
            || self.slots.iter().any(|slot| match slot.space {
            BackgroundPaintSpace::Viewport => viewport_changed && !slot.fixed,
            BackgroundPaintSpace::Local { node_id, scroll_x, scroll_y } => doc.get_node(node_id)
                .is_none_or(|node| node.layout.scroll_left != scroll_x || node.layout.scroll_top != scroll_y),
            BackgroundPaintSpace::Scroll => false,
        })
    }
}

#[derive(Default)]
pub(super) struct BackgroundAttachments {
    main: ListIndex,
    segments: Vec<ListIndex>,
    viewport: (f32, f32),
}

impl BackgroundAttachments {
    pub(super) fn capture(doc: &Document, list: &DisplayList, segments: Option<&compositor::PaintSegments>) -> Self {
        let main = ListIndex::capture(list, doc);
        if main.slots.is_empty() {
            return Self { main, viewport: (doc.scroll_x, doc.scroll_y), ..Self::default() };
        }
        Self {
            main,
            segments: segments.map(|segments| segments.segments.iter()
                .map(|segment| ListIndex::capture(&segment.list, doc)).collect()).unwrap_or_default(),
            viewport: (doc.scroll_x, doc.scroll_y),
        }
    }

    pub(super) fn capture_with_ink(doc: &Document, list: &DisplayList,
        segments: Option<&compositor::PaintSegments>, fonts: &mut cosmic_text::FontSystem,
        glyphs: &mut cosmic_text::SwashCache, scale: f32, retained: &tiles::TileManager) -> Self {
        let mut index = Self::capture(doc, list, segments);
        index.main.resolve_text_ink(list, fonts, glyphs, scale, (doc.scroll_x, doc.scroll_y), Some(retained));
        if let Some(segments) = segments {
            for (index, segment) in index.segments.iter_mut().zip(&segments.segments) {
                index.resolve_text_ink(&segment.list, fonts, glyphs, scale,
                    (doc.scroll_x, doc.scroll_y), Some(&segment.tiles));
            }
        }
        index
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{Color, GradientDirection};

    fn fixture() -> (Document, u32) {
        let mut doc = crate::parse_html("<main><div id=owner></div><aside>Independent</aside></main>");
        let id = doc.get_element_by_id("owner").unwrap();
        let node = doc.find_webcore_mut(id).unwrap();
        node.layout.content_rect = Rect::new(10.0, 10.0, 80.0, 60.0);
        node.layout.padding_rect = node.layout.content_rect;
        node.layout.border_rect = node.layout.content_rect;
        node.layout.scroll_width = 300.0;
        node.layout.scroll_height = 240.0;
        doc.rebuild_node_index();
        doc.style_dirty = false;
        (doc, id)
    }

    fn gradient(space: BackgroundPaintSpace) -> PaintCmd {
        PaintCmd::Gradient {
            space, rect: Rect::new(10.0, 10.0, 300.0, 240.0),
            container: Rect::new(10.0, 10.0, 300.0, 240.0),
            clip: Rect::new(10.0, 10.0, 300.0, 240.0),
            repeat_x_mode: 1, repeat_y_mode: 1, gradient_type: 1,
            angle: 90.0, direction: GradientDirection::Angle(90.0),
            radial_center_x: 0.0, radial_center_y: 0.0,
            radial_radius_x: 0.0, radial_radius_y: 0.0,
            stops: vec![(Color::rgb(255, 0, 0), 0.0), (Color::rgb(0, 0, 255), 1.0)],
            radii: [0.0; 4], radii_y: [0.0; 4], opacity: 1.0, blend_mode: 0,
        }
    }

    fn renderer(doc: &Document, list: DisplayList) -> Renderer {
        let mut renderer = Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
        renderer.background_attachments = BackgroundAttachments::capture(doc, &list, None);
        renderer.cached_display_list = Some(list);
        renderer.tile_manager.ensure_tile(0, 0);
        renderer.tile_manager.ensure_tile(2, 0);
        renderer.tile_manager.mark_clean(0, 0);
        renderer.tile_manager.mark_clean(2, 0);
        renderer
    }

    #[test]
    fn background_attachment_local_text_patch_preserves_distinct_coverage_anchor() {
        let mut command = PaintCmd::PushTextGradient {
            space: BackgroundPaintSpace::Local { node_id: 42, scroll_x: 0.0, scroll_y: 0.0 },
            rect: Rect::new(20.0, 30.0, 300.0, 240.0),
            clip: Rect::new(10.0, 15.0, 80.0, 60.0),
            background_color: Color::TRANSPARENT, gradient_type: 1,
            angle: 90.0, direction: GradientDirection::Angle(90.0),
            radial_center_x: 0.0, radial_center_y: 0.0,
            radial_radius_x: 0.0, radial_radius_y: 0.0,
            stops: vec![(Color::rgb(255, 0, 0), 0.0), (Color::rgb(0, 0, 255), 1.0)], layers: None,
        };
        let anchor = Positions::capture(&command);
        for (x, y) in [(3.25, 7.5), (11.125, 31.75), (3.25, 7.5), (0.0, 0.0)] {
            shift(&mut command, anchor, -x, -y,
                BackgroundPaintSpace::Local { node_id: 42, scroll_x: x, scroll_y: y });
            let PaintCmd::PushTextGradient { rect, clip, .. } = &command else { unreachable!() };
            assert_eq!(*rect, Rect::new(20.0 - x, 30.0 - y, 300.0, 240.0));
            assert_eq!(*clip, Rect::new(10.0 - x, 15.0 - y, 80.0, 60.0));
        }
    }

    #[test]
    fn background_attachment_local_patch_keeps_stationary_clip_and_untouched_tiles() {
        let (mut doc, id) = fixture();
        let local = BackgroundPaintSpace::Local { node_id: id, scroll_x: 0.0, scroll_y: 0.0 };
        let clip = PaintCmd::PushClip { rect: Rect::new(10.0, 10.0, 80.0, 60.0),
            radius: [4.0; 4], radius_y: [4.0; 4] };
        let mut list = DisplayList::new();
        list.commands = vec![clip.clone(), gradient(local), PaintCmd::BackgroundColor {
            space: local, rect: Rect::new(10.0, 10.0, 300.0, 240.0), color: Color::WHITE,
            radius: [0.0; 4], radius_y: [0.0; 4],
        }, PaintCmd::BackgroundImage {
            space: local, container: Rect::new(10.0, 10.0, 300.0, 240.0),
            clip: Rect::new(10.0, 10.0, 300.0, 240.0),
            data: super::super::display_list::ImageRef::Owned(vec![255; 4], 1, 1),
            size_mode: 3, draw_w: 7.0, draw_h: 9.0, pos_x: 12.0, pos_y: 14.0,
            repeat_x_mode: 1, repeat_y_mode: 1, radii: [0.0; 4], radii_y: [0.0; 4], blend_mode: 0,
        }, PaintCmd::PopClip];
        list.commands.extend([PaintCmd::BeginFixedPosition, PaintCmd::FillRect {
            rect: Rect::new(2.0, 2.0, 4.0, 4.0), color: Color::WHITE,
            radius: [0.0; 4], radius_y: [0.0; 4],
        }, PaintCmd::EndFixedPosition]);
        let original = list.commands.clone();
        let mut renderer = renderer(&doc, list);
        renderer.paint_segments = compositor::PaintSegments::from_display_list(
            renderer.cached_display_list.as_ref().unwrap(), 200.0, 400.0);
        assert!(renderer.paint_segments.is_some());
        renderer.background_attachments = BackgroundAttachments::capture(&doc,
            renderer.cached_display_list.as_ref().unwrap(), renderer.paint_segments.as_ref());
        let commands = renderer.cached_display_list.as_ref().unwrap().commands.as_ptr();
        let distant = renderer.tile_manager.tiles[&(2, 0)].pixmap.data().as_ptr();
        let viewport = Rect::new(0.0, 0.0, 200.0, 160.0);
        renderer.update_background_attachments(&doc, viewport);
        assert_eq!(renderer.cached_display_list.as_ref().unwrap().commands, original);
        assert!(!renderer.tile_manager.tiles[&(0, 0)].dirty);
        for (x, y) in [(3.25, 5.5), (27.125, 19.75), (3.25, 5.5), (0.0, 0.0)] {
            let owner = doc.find_webcore_mut(id).unwrap();
            owner.layout.scroll_left = x; owner.layout.scroll_top = y;
            renderer.update_background_attachments(&doc, viewport);
            let list = renderer.cached_display_list.as_ref().unwrap();
            assert_eq!(list.commands.as_ptr(), commands, "no display-list replacement");
            assert_eq!(list.commands[0], clip, "stationary rounded scrollport clip");
            let PaintCmd::Gradient { rect, container, clip, space, .. } = &list.commands[1] else { unreachable!() };
            assert_eq!(*rect, Rect::new(10.0 - x, 10.0 - y, 300.0, 240.0));
            assert_eq!(rect, container); assert_eq!(rect, clip);
            assert_eq!(*space, BackgroundPaintSpace::Local { node_id: id, scroll_x: x, scroll_y: y });
            let segment_command = renderer.paint_segments.as_ref().unwrap().segments.iter()
                .flat_map(|segment| &segment.list.commands)
                .find(|command| matches!(command, PaintCmd::Gradient { .. })).unwrap();
            assert_eq!(segment_command, &list.commands[1], "segmented replay copy must patch too");
            assert!(renderer.tile_manager.tiles[&(0, 0)].dirty);
            assert!(!renderer.tile_manager.tiles[&(2, 0)].dirty);
            assert_eq!(renderer.tile_manager.tiles[&(2, 0)].pixmap.data().as_ptr(), distant);
            assert!(!doc.style_dirty);
        }
        assert_eq!(renderer.cached_display_list.as_ref().unwrap().commands, original,
            "returning to the captured offset must not accumulate coordinate drift");
        renderer.tile_manager.mark_clean(0, 0);
        renderer.dirty_paint_rects.clear();
        renderer.update_background_attachments(&doc, viewport);
        assert!(!renderer.tile_manager.tiles[&(0, 0)].dirty);
        assert!(renderer.dirty_paint_rects.is_empty());
    }

    #[test]
    fn background_attachment_viewport_scroll_only_invalidates_covered_retained_tiles() {
        let (mut doc, _) = fixture();
        let mut list = DisplayList::new();
        let mut command = gradient(BackgroundPaintSpace::Viewport);
        if let PaintCmd::Gradient { clip, .. } = &mut command { *clip = Rect::new(10.0, 10.0, 80.0, 60.0); }
        list.push(command);
        let original = list.commands.clone();
        let mut renderer = renderer(&doc, list);
        let commands = renderer.cached_display_list.as_ref().unwrap().commands.as_ptr();
        for y in [13.25, 31.5, 0.0] {
            doc.scroll_y = y;
            renderer.update_background_attachments(&doc, Rect::new(0.0, y, 200.0, 160.0));
            assert_eq!(renderer.cached_display_list.as_ref().unwrap().commands, original);
            assert_eq!(renderer.cached_display_list.as_ref().unwrap().commands.as_ptr(), commands);
            assert!(renderer.tile_manager.tiles[&(0, 0)].dirty);
            assert!(!renderer.tile_manager.tiles[&(2, 0)].dirty);
        }
    }

    #[test]
    fn background_attachment_changed_extent_rejects_local_patch_without_partial_mutation() {
        let (mut doc, id) = fixture();
        let mut list = DisplayList::new();
        list.push(gradient(BackgroundPaintSpace::Local { node_id: id, scroll_x: 0.0, scroll_y: 0.0 }));
        let original = list.commands.clone();
        let mut renderer = renderer(&doc, list);
        renderer.display_list_dirty = false;
        let owner = doc.find_webcore_mut(id).unwrap();
        owner.layout.scroll_top = 10.0;
        owner.layout.scroll_height = 400.0;
        renderer.update_background_attachments(&doc, Rect::new(0.0, 0.0, 200.0, 160.0));
        assert!(renderer.display_list_dirty);
        assert_eq!(renderer.cached_display_list.as_ref().unwrap().commands, original);
        assert!(!renderer.tile_manager.tiles[&(0, 0)].dirty);
        assert!(!doc.style_dirty);
    }

    #[test]
    fn background_attachment_local_warm_matches_cold_fractional_raster_and_nested_scroll_guard() {
        let (mut doc, id) = fixture();
        let mut list = DisplayList::new();
        list.commands = vec![PaintCmd::PushTransform {
            node_id: 77, transform: [1.1, 0.0, 0.0, 0.9, 3.25, 2.5],
        }, PaintCmd::PushClip { rect: Rect::new(10.0, 10.0, 80.0, 60.0),
            radius: [5.0; 4], radius_y: [5.0; 4] }, gradient(BackgroundPaintSpace::Local {
                node_id: id, scroll_x: 0.0, scroll_y: 0.0,
            }), PaintCmd::PopClip, PaintCmd::PopTransform];
        let original = list.clone();
        let mut renderer = renderer(&doc, list);
        let viewport = Rect::new(0.0, 0.0, 120.0, 90.0);
        for (x, y) in [(3.25, 7.5), (11.125, 31.75), (0.0, 0.0)] {
            let owner = doc.find_webcore_mut(id).unwrap();
            owner.layout.scroll_left = x; owner.layout.scroll_top = y;
            renderer.update_background_attachments(&doc, viewport);
            let mut cold = original.clone();
            if let PaintCmd::Gradient { rect, container, clip, space, .. } = &mut cold.commands[2] {
                *rect = Rect::new(10.0 - x, 10.0 - y, 300.0, 240.0);
                *container = *rect; *clip = *rect;
                *space = BackgroundPaintSpace::Local { node_id: id, scroll_x: x, scroll_y: y };
            }
            assert_eq!(renderer.cached_display_list.as_ref().unwrap().commands, cold.commands);
            for scale in [1.0, 1.5, 2.0] {
                let render = |list: &DisplayList| {
                    let mut pixels = tiny_skia::Pixmap::new((120.0 * scale) as u32, (90.0 * scale) as u32).unwrap();
                    display_list_replay::replay(list, &mut pixels, scale);
                    pixels
                };
                assert_eq!(render(renderer.cached_display_list.as_ref().unwrap()).data(), render(&cold).data(),
                    "DPR={scale} scroll=({x},{y})");
            }
        }
        // A changed ancestor scroll changes the enclosing coordinate space,
        // not merely the owner's own local offset. Reject that proof before
        // publishing any partial command changes.
        let ancestor = renderer.background_attachments.main.owners[&id].as_ref().unwrap()
            .ancestors.last().unwrap().0;
        doc.find_webcore_mut(ancestor).unwrap().layout.scroll_top = 9.5;
        let before = renderer.cached_display_list.as_ref().unwrap().commands.clone();
        renderer.display_list_dirty = false;
        renderer.update_background_attachments(&doc, viewport);
        assert!(renderer.display_list_dirty);
        assert_eq!(renderer.cached_display_list.as_ref().unwrap().commands, before);
    }

    #[test]
    fn background_attachment_transform_override_and_clip_patch_refresh_only_dependent_damage() {
        let (mut doc, id) = fixture();
        let mut list = DisplayList::new();
        let local = BackgroundPaintSpace::Local { node_id: id, scroll_x: 0.0, scroll_y: 0.0 };
        list.commands = vec![PaintCmd::PushTransform { node_id: 77,
            transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] },
            PaintCmd::PushClip { rect: Rect::new(10.0, 10.0, 80.0, 60.0),
                radius: [0.0; 4], radius_y: [0.0; 4] },
            gradient(local), PaintCmd::PopClip, PaintCmd::PopTransform];
        let mut viewport_layer = gradient(BackgroundPaintSpace::Viewport);
        if let PaintCmd::Gradient { clip, .. } = &mut viewport_layer {
            *clip = Rect::new(1040.0, 10.0, 80.0, 60.0);
        }
        list.push(viewport_layer);
        let mut renderer = renderer(&doc, list);
        for x in [1, 3] { renderer.tile_manager.ensure_tile(x, 0); renderer.tile_manager.mark_clean(x, 0); }
        renderer.display_list_dirty = false;
        let overrides = HashMap::from([(77, [2.0, 0.0, 0.0, 1.0, 600.25, 0.0])]);
        let viewport = Rect::new(0.0, 0.0, 1600.0, 160.0);
        renderer.update_background_attachments_with_transforms(&doc, viewport, Some(&overrides));
        assert!(renderer.tile_manager.tiles[&(0, 0)].dirty, "old transformed coverage");
        assert!(renderer.tile_manager.tiles[&(1, 0)].dirty, "new transformed coverage");
        assert!(!renderer.tile_manager.tiles[&(2, 0)].dirty, "independent viewport layer is unchanged");
        assert!(!renderer.tile_manager.tiles[&(3, 0)].dirty);
        assert!(!renderer.display_list_dirty, "known context updates need no list recording");
        for x in 0..4 { renderer.tile_manager.mark_clean(x, 0); }
        doc.find_webcore_mut(id).unwrap().layout.scroll_top = 3.5;
        renderer.update_background_attachments_with_transforms(&doc, viewport, Some(&overrides));
        assert!(!renderer.tile_manager.tiles[&(0, 0)].dirty, "local damage uses refreshed transform");
        assert!(renderer.tile_manager.tiles[&(1, 0)].dirty);
        assert!(!renderer.tile_manager.tiles[&(2, 0)].dirty);
        for x in 0..4 { renderer.tile_manager.mark_clean(x, 0); }
        doc.scroll_y = 9.25;
        renderer.update_background_attachments_with_transforms(&doc,
            Rect::new(0.0, 9.25, 1600.0, 160.0), Some(&overrides));
        assert!(!renderer.tile_manager.tiles[&(1, 0)].dirty);
        assert!(renderer.tile_manager.tiles[&(2, 0)].dirty, "fixed image phase changed");
        assert!(!renderer.tile_manager.tiles[&(3, 0)].dirty);
        for x in 0..4 { renderer.tile_manager.mark_clean(x, 0); }
        if let PaintCmd::PushClip { rect, .. } = &mut renderer.cached_display_list.as_mut().unwrap().commands[1] {
            rect.x += 200.0;
        }
        renderer.update_background_attachments_with_transforms(&doc,
            Rect::new(0.0, 9.25, 1600.0, 160.0), Some(&overrides));
        assert!(renderer.tile_manager.tiles[&(1, 0)].dirty, "old clip coverage");
        assert!(renderer.tile_manager.tiles[&(2, 0)].dirty, "new clip coverage");
        assert!(!renderer.tile_manager.tiles[&(3, 0)].dirty);
    }

    #[test]
    fn background_attachment_long_wide_text_uses_canonical_ink_for_viewport_phase_damage() {
        for repeat in [128, 512] {
        let (mut doc, _) = fixture();
        let text = PaintCmd::Text {
            font_features: None, font_synthesis: Default::default(), selection: None,
            x: 0.0, y: 0.0, text: "W".repeat(repeat), font_family: "Rune Cache Fixture".into(),
            font_size: 128.0, font_weight: 400, font_style: 0, font_stretch: 100.0,
            line_height: 160.0, color: Color::TRANSPARENT, decoration: Default::default(),
            letter_spacing: 0.0, word_spacing: 0.0, small_caps: false,
        };
        let heuristic = display_list_replay::cmd_bounds(&text).unwrap();
        let mut list = DisplayList::new();
        list.commands = vec![PaintCmd::PushTextGradient {
            space: BackgroundPaintSpace::Viewport, rect: Rect::new(0.0, 0.0, 512.0, 256.0),
            clip: Rect::new(0.0, 0.0, repeat as f32 * 128.0, 256.0),
            background_color: Color::TRANSPARENT, gradient_type: 1,
            angle: 90.0, direction: GradientDirection::Angle(90.0),
            radial_center_x: 0.0, radial_center_y: 0.0,
            radial_radius_x: 0.0, radial_radius_y: 0.0,
            stops: vec![(Color::rgb(255, 0, 0), 0.0), (Color::rgb(0, 0, 255), 1.0)], layers: None,
        }, text, PaintCmd::PopTextGradient];
        let mut renderer = renderer(&doc, list);
        let scale = 1.5;
        renderer.background_attachments = BackgroundAttachments::capture_with_ink(&doc,
            renderer.cached_display_list.as_ref().unwrap(), None, &mut renderer.font_system,
            &mut renderer.swash_cache, scale, &renderer.tile_manager);
        let ink = renderer.background_attachments.main.slots[0].text_ink.expect("canonical plain-text ink");
        assert!(ink.right() > heuristic.right(), "fixture must extend beyond the former heuristic");
        let tile_x = ((ink.right() - 128.0) / tiles::TILE_SIZE).floor() as i32;
        let far = (ink.right() / tiles::TILE_SIZE).ceil() as i32 + 2;
        for x in [tile_x, far] {
            renderer.tile_manager.ensure_tile(x, 0); renderer.tile_manager.mark_clean(x, 0);
        }
        let raster_x = tile_x as f32 * tiles::TILE_SIZE;
        let render = |renderer: &mut Renderer, viewport_x| {
            let mut pixels = tiny_skia::Pixmap::new((512.0 * scale) as u32, (256.0 * scale) as u32).unwrap();
            display_list_replay::replay_commands_on_surface(
                &renderer.cached_display_list.as_ref().unwrap().commands, &mut pixels, scale,
                Some((&mut renderer.font_system, &mut renderer.swash_cache)), raster_x, 0.0,
                Some((viewport_x, 0.0)), None, None);
            pixels
        };
        let previous = render(&mut renderer, 0.0);
        doc.scroll_x = raster_x + 13.25;
        renderer.update_background_attachments(&doc, Rect::new(doc.scroll_x, 0.0, 512.0, 256.0));
        assert!(renderer.tile_manager.tiles[&(tile_x, 0)].dirty, "trailing wide glyphs need fresh phase");
        assert!(!renderer.tile_manager.tiles[&(far, 0)].dirty, "known ink bounds preserve unrelated tiles");
        let current = render(&mut renderer, doc.scroll_x);
        assert!(current.pixels().iter().any(|pixel| pixel.alpha() > 0));
        assert_ne!(previous.data(), current.data(), "stale viewport-phase glyph pixels must not survive");
        }
    }
}

fn shift(command: &mut PaintCmd, anchor: Positions, x: f32, y: f32, next: BackgroundPaintSpace) {
    let move_rect = |rect: &mut Rect, point: (f32, f32)| { rect.x = point.0 + x; rect.y = point.1 + y; };
    match command {
        PaintCmd::Gradient { rect, container, clip, space, .. } => {
            move_rect(rect, anchor.0[0]); move_rect(container, anchor.0[1]);
            move_rect(clip, anchor.0[2]); *space = next;
        }
        PaintCmd::BackgroundImage { container, clip, pos_x, pos_y, space, .. } => {
            move_rect(container, anchor.0[0]); move_rect(clip, anchor.0[1]);
            *pos_x = anchor.0[2].0 + x; *pos_y = anchor.0[2].1 + y; *space = next;
        }
        PaintCmd::PushTextGradient { rect, clip, space, .. } => {
            move_rect(rect, anchor.0[0]);
            move_rect(clip, anchor.0[1]);
            *space = next;
        }
        PaintCmd::BackgroundColor { rect, space, .. } => {
            move_rect(rect, anchor.0[0]); *space = next;
        }
        _ => unreachable!("validated attachment command"),
    }
}

fn invalidate_tiles(manager: &mut tiles::TileManager, damage: Option<Rect>) {
    // Iterate retained allocations, not the possibly enormous CSS rectangle.
    for (&(x, y), tile) in &mut manager.tiles {
        let rect = Rect::new(x as f32 * tiles::TILE_SIZE, y as f32 * tiles::TILE_SIZE,
            tiles::TILE_SIZE, tiles::TILE_SIZE);
        if damage.is_none_or(|damage| intersection(rect, damage).w > 0.0 && intersection(rect, damage).h > 0.0) {
            tile.dirty = true;
            tile.bitmap_damage = None;
        }
    }
}

fn damage_bounds(slot: &Slot, bounds: Rect, padding: Option<(u32, u32)>, viewport: Rect) -> Option<Rect> {
    // Text's image rect does not bound its glyphs. Until canonical ink is
    // available, only an enclosing geometry clip is a valid finite proof.
    let mut bounds = if slot.text {
        let ink = slot.text_ink.or(slot.clip)?;
        slot.clip.map_or(ink, |clip| intersection(ink, clip))
    } else {
        slot.clip.map_or(bounds, |clip| intersection(bounds, clip))
    };
    if slot.fixed { bounds.x += viewport.x; bounds.y += viewport.y; }
    let (x, y) = padding?;
    let bounds = Rect::new(bounds.x - x as f32 - 2.0, bounds.y - y as f32 - 2.0,
        bounds.w + 2.0 * x as f32 + 4.0, bounds.h + 2.0 * y as f32 + 4.0);
    finite(bounds).then_some(bounds)
}

fn emit_slot_damage(slot: &Slot, padding: Option<(u32, u32)>, viewport: Rect,
    invalidate: &mut impl FnMut(Option<Rect>), damage: &mut Vec<Rect>) {
    let bounds = damage_bounds(slot, slot.bounds, padding, viewport);
    invalidate(bounds);
    let visible = bounds.map_or(viewport, |bounds| intersection(bounds, viewport));
    if visible.w > 0.0 && visible.h > 0.0 { damage.push(visible); }
}

fn refresh_context(index: &mut ListIndex, list: &DisplayList, doc: &Document,
    overrides: Option<&HashMap<u32, [f32; 6]>>, old_viewport: Rect, viewport: Rect,
    mut invalidate: impl FnMut(Option<Rect>), damage: &mut Vec<Rect>) {
    if !index.context_changed(list, overrides) { return; }
    let mut next = ListIndex::capture_with_transforms(list, doc, overrides);
    for (old, new) in index.slots.iter().zip(&mut next.slots) {
        let affected = old.contexts.iter().any(|command| {
            let old = index.contexts.iter().find(|(id, _)| id == command).map(|(_, value)| value);
            let new = next.contexts.iter().find(|(id, _)| id == command).map(|(_, value)| value);
            old != new
        });
        if affected {
            emit_slot_damage(old, index.padding, old_viewport, &mut invalidate, damage);
            emit_slot_damage(new, next.padding, viewport, &mut invalidate, damage);
        } else {
            new.text_ink = old.text_ink;
        }
    }
    *index = next;
}

fn patch(index: &mut ListIndex, list: &mut DisplayList, doc: &Document, viewport_changed: bool,
    viewport: Rect, mut invalidate: impl FnMut(Option<Rect>), damage: &mut Vec<Rect>) {
    for slot in &mut index.slots {
        let old = slot.bounds;
        match slot.space {
            BackgroundPaintSpace::Viewport if !viewport_changed || slot.fixed => continue,
            BackgroundPaintSpace::Viewport => {}
            BackgroundPaintSpace::Local { node_id, scroll_x, scroll_y } => {
                let node = doc.get_node(node_id).unwrap();
                let (next_x, next_y) = (node.layout.scroll_left, node.layout.scroll_top);
                if (next_x, next_y) == (scroll_x, scroll_y) { continue; }
                let BackgroundPaintSpace::Local { scroll_x: anchor_x, scroll_y: anchor_y, .. }
                    = slot.anchor_space else { unreachable!() };
                let (x, y) = (anchor_x - next_x, anchor_y - next_y);
                let next = BackgroundPaintSpace::Local { node_id, scroll_x: next_x, scroll_y: next_y };
                shift(&mut list.commands[slot.command], slot.anchor, x, y, next);
                slot.space = next;
                slot.bounds.x = slot.anchor_bounds.x + slot.transform.sx * x + slot.transform.kx * y;
                slot.bounds.y = slot.anchor_bounds.y + slot.transform.ky * x + slot.transform.sy * y;
            }
            BackgroundPaintSpace::Scroll => continue,
        }
        let bounded = damage_bounds(slot, union(old, slot.bounds), index.padding, viewport);
        invalidate(bounded);
        let visible = bounded.map_or(viewport, |bounds| intersection(bounds, viewport));
        if visible.w > 0.0 && visible.h > 0.0 { damage.push(visible); }
    }
}

impl Renderer {
    #[cfg(test)]
    pub(super) fn update_background_attachments(&mut self, doc: &Document, viewport: Rect) {
        self.update_background_attachments_with_transforms(doc, viewport, None);
    }

    pub(super) fn update_background_attachments_with_transforms(&mut self, doc: &Document, viewport: Rect,
        overrides: Option<&HashMap<u32, [f32; 6]>>) {
        let changed = self.background_attachments.viewport != (doc.scroll_x, doc.scroll_y);
        let Some(list) = self.cached_display_list.as_ref() else { return; };
        let refresh = self.background_attachments.main.context_changed(list, overrides)
            || self.paint_segments.as_ref().is_some_and(|segments| segments.segments.iter()
                .zip(&self.background_attachments.segments)
                .any(|(segment, index)| index.context_changed(&segment.list, overrides)));
        if !refresh && !self.background_attachments.main.changed(doc, changed) { return; }
        let valid = self.background_attachments.main.validate(list, doc)
            && match &self.paint_segments {
                Some(segments) => segments.segments.len() == self.background_attachments.segments.len()
                    && segments.segments.iter().zip(&self.background_attachments.segments)
                        .all(|(segment, index)| index.validate(&segment.list, doc)),
                None => self.background_attachments.segments.is_empty(),
            };
        if !valid {
            self.display_list_dirty = true;
            return;
        }
        let mut damage = Vec::new();
        if refresh {
            let old_viewport = Rect::new(self.background_attachments.viewport.0,
                self.background_attachments.viewport.1, viewport.w, viewport.h);
            refresh_context(&mut self.background_attachments.main, list, doc, overrides, old_viewport, viewport,
                |bounds| invalidate_tiles(&mut self.tile_manager, bounds), &mut damage);
            if let Some(segments) = &mut self.paint_segments {
                for (segment, index) in segments.segments.iter_mut().zip(&mut self.background_attachments.segments) {
                    refresh_context(index, &segment.list, doc, overrides, old_viewport, viewport, |bounds| {
                        if segment.fixed { segment.fixed_surface = None; }
                        else { invalidate_tiles(&mut segment.tiles, bounds); }
                    }, &mut damage);
                }
            }
        }
        patch(&mut self.background_attachments.main, self.cached_display_list.as_mut().unwrap(), doc,
            changed, viewport, |bounds| invalidate_tiles(&mut self.tile_manager, bounds), &mut damage);
        if let Some(segments) = &mut self.paint_segments {
            for (segment, index) in segments.segments.iter_mut().zip(&mut self.background_attachments.segments) {
                patch(index, &mut segment.list, doc, changed, viewport, |bounds| {
                    if segment.fixed { segment.fixed_surface = None; }
                    else { invalidate_tiles(&mut segment.tiles, bounds); }
                }, &mut damage);
            }
        }
        self.background_attachments.viewport = (doc.scroll_x, doc.scroll_y);
        self.invalidate_paint_rects(damage);
    }
}
