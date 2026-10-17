pub mod compositor;
pub mod display_list;
pub mod display_list_builder;
pub mod display_list_replay;
mod background_position;
mod background_attachment;
pub(crate) mod background_geometry;
mod retained_scroll;
pub(crate) mod image_sampling;
mod svg_raster_cache;
mod glyph_paint_cache;
mod validation_overlay;
pub(crate) type RetainedScrollLayer = (
    accelerate::CroppedLayerFrame,
    Option<accelerate::RgbaSurface>,
);
pub mod tiles;

use crate::layout::inline_layout::collect_flat_text;
use crate::layout::inline_layout::{resolve_css_family, stretch_from_percent, weight_from_style};
use crate::types::*;
use cosmic_text::{
    Attrs, Buffer, Color as CTextColor, FontSystem, Metrics, Shaping, Style as CTextStyle,
    SwashCache,
};
use tiny_skia::{FillRule, Mask, Paint, PathBuilder, Pixmap, Rect as SkRect, Stroke, Transform};
use winit::event::{TouchPhase, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow};
use winit::keyboard::Key;

const NATIVE_CONTROL_CARET_WIDTH_PX: f32 = 1.5;

#[test]
fn css_svg_mask_reference_production_render_dpr_zoom_and_warm_switch() {
    let html = r##"<style>html,body{margin:0;background:blue}
        #target{width:20px;height:10px;background:red;mask-image:url(#m)}</style>
        <svg width="0" height="0" style="position:absolute"><defs>
        <mask id="m" mask-type="alpha" maskContentUnits="objectBoundingBox">
        <rect width=".5" height="1" fill="black"/></mask></defs></svg><div id="target"></div>"##;
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 80.0, 60.0);
    let mut first = None;
    for (scale, zoom) in [(1.0, 1.0), (2.0, 1.0), (1.5, 1.0), (1.0, 1.0), (1.5, 2.0)] {
        renderer.zoom = zoom;
        let effective = scale * zoom;
        let mut framebuffer = Pixmap::new((80.0 * scale) as u32, (60.0 * scale) as u32).unwrap();
        renderer.render(&mut doc, &mut framebuffer, scale);
        let (pixels, width, height, tile) = renderer.cached_display_list.as_ref().unwrap().commands.iter()
            .find_map(|command| match command {
                display_list::PaintCmd::PushMask { data, tile, .. } => data.shared_parts()
                    .map(|(pixels, width, height)| (pixels.clone(), width, height, *tile)),
                _ => None,
            }).expect("native SVG mask raster in production display list");
        assert!((tile.w * effective - width as f32).abs() < 0.001);
        assert!((tile.h * effective - height as f32).abs() < 0.001);
        assert_eq!(pixels.len(), width as usize * height as usize * 4);
        let visible = framebuffer.pixel((3.0 * effective) as u32, (3.0 * effective) as u32).unwrap();
        let hidden = framebuffer.pixel((15.0 * effective) as u32, (3.0 * effective) as u32).unwrap();
        assert_eq!((visible.red(), visible.green(), visible.blue()), (255, 0, 0));
        assert_eq!((hidden.red(), hidden.green(), hidden.blue()), (0, 0, 255));
        if scale == 1.0 && zoom == 1.0 {
            if let Some(first) = first.as_ref() { assert!(std::sync::Arc::ptr_eq(first, &pixels)); }
            else { first = Some(pixels.clone()); }
        }
        let expected = framebuffer.data().to_vec();
        renderer.render(&mut doc, &mut framebuffer, scale);
        assert_eq!(framebuffer.data(), expected, "warm DPR={scale}, zoom={zoom}");
    }
}

#[cfg(test)]
thread_local! {
    static RENDERER_CONSTRUCTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn renderer_construction_count() -> usize {
    RENDERER_CONSTRUCTIONS.with(std::cell::Cell::get)
}

fn idle_animation_sample_due(next: &mut Option<std::time::Instant>, now: std::time::Instant) -> bool {
    if next.is_some_and(|deadline| now < deadline) { return false; }
    *next = Some(now + crate::scheduling::ANIMATION_FRAME_INTERVAL);
    true
}

#[test]
fn idle_animation_cadence_does_not_resample_on_presentation_or_worker_wakes() {
    let now = std::time::Instant::now();
    let interval = crate::scheduling::ANIMATION_FRAME_INTERVAL;
    let mut next = None;
    assert!(idle_animation_sample_due(&mut next, now));
    for _ in 0..10_000 {
        assert!(!idle_animation_sample_due(&mut next, now + interval / 2));
    }
    assert_eq!(next, Some(now + interval));
    assert!(idle_animation_sample_due(&mut next, now + interval));
    let later = now + interval * 100;
    assert!(idle_animation_sample_due(&mut next, later));
    assert_eq!(next, Some(later + interval), "missed ticks must not schedule a catch-up spin");
    next = None;
    assert!(idle_animation_sample_due(&mut next, later), "new active work samples immediately");
}

pub(crate) use display_list_builder::VisibleCheckpointCanvas;

/// An owner-font recording, separate from all committed document caches.
/// The preparation owner remains responsible for source/job revision checks.
pub(crate) struct VisibleCheckpointPaint {
    list: display_list::DisplayList,
    band: Rect,
    generation: u64,
    font_generation: u64,
    scale: f32,
    zoom: f32,
    pixels: (u32, u32),
    clear_color: tiny_skia::Color,
    canvas_background: tiny_skia::Color,
}

impl VisibleCheckpointPaint {
    pub(crate) fn input_generation(&self) -> u64 { self.generation }
    pub(crate) fn visible_band(&self) -> Rect { self.band }
}

#[cfg(test)]
mod visible_checkpoint_tests {
    use super::*;
    use crate::layout::preparation::{VisibleAncestorScaffold, VisibleCompletedSubtree, VisibleGeometrySnapshot};
    use std::sync::Arc;

    fn fixture(root_color: Color, body_color: Color, scroll_y: f32) -> (Document, VisibleGeometrySnapshot) {
        fixture_viewport(root_color, body_color, scroll_y, 100.0, 60.0)
    }

    fn fixture_viewport(root_color: Color, body_color: Color, scroll_y: f32,
        width: f32, height: f32) -> (Document, VisibleGeometrySnapshot) {
        fn node(tag: &str, id: u32, height: CssLength, color: Color) -> WebCore {
            let mut node = WebCore::new(tag);
            node.node_id = id;
            node.cascade_dirty = false;
            let mut style = ComputedStyle::default();
            style.display = Display::Block;
            style.height = height;
            style.background_color = color;
            node.style = Arc::new(style);
            node
        }
        let mut doc = crate::parse_html("");
        doc.root = node("html", 1, CssLength::Auto, root_color);
        let mut body = node("body", 2, CssLength::Auto, body_color);
        body.children = vec![node("div", 3, CssLength::Px(30.0), Color::rgba(220, 30, 40, 255)),
            node("div", 4, CssLength::Px(100.0), Color::rgba(25, 150, 210, 255)),
            node("div", 5, CssLength::Px(200.0), Color::rgba(30, 180, 70, 255))];
        for child in &mut body.children[..2] { Arc::make_mut(&mut child.style).width = CssLength::Px(60.0); }
        doc.root.children.push(body);
        doc.viewport_w = width; doc.viewport_h = height;
        doc.scroll_y = scroll_y;
        let mut engine = crate::layout::LayoutEngine::new();
        engine.viewport_w = width; engine.viewport_h = height;
        engine.layout_no_cascade(&mut doc, width);
        let scaffold = |node: &WebCore, path, completed_children| VisibleAncestorScaffold {
            path, node_id: node.node_id, style: node.style.clone(),
            content_x: node.layout.content_rect.x, content_y: node.layout.content_rect.y,
            content_width: node.layout.content_rect.w, completed_children,
        };
        let snapshot = VisibleGeometrySnapshot {
            scaffolds: vec![scaffold(&doc.root, vec![], 0), scaffold(&doc.root.children[0], vec![0], 2)],
            completed: doc.root.children[0].children[..2].iter().enumerate().map(|(index, node)|
                VisibleCompletedSubtree { path: vec![0, index], node: node.clone() }).collect(),
            visible_band: Rect::new(0.0, scroll_y, width, height), input_generation: doc.layout_generation,
        };
        (doc, snapshot)
    }

    fn canvas() -> VisibleCheckpointCanvas {
        VisibleCheckpointCanvas { root_is_html: true, body_node_id: Some(2) }
    }

    fn assert_pixel_parity(doc: &Document, snapshot: &VisibleGeometrySnapshot, scale: f32) {
        let mut renderer = Box::new(Renderer::new());
        let visited = std::collections::HashSet::new();
        let paint = renderer.prepare_visible_checkpoint(snapshot, canvas(), scale, 0, 0, &visited, "").unwrap();
        let band = snapshot.visible_band;
        let full = display_list_builder::build_display_list_viewport_with_selection(&doc.root,
            band.w, band.h, band.x, band.y, band.y, band.bottom(), 0, 0, &visited, "",
            Some(&mut renderer.font_system as *mut _), &[]);
        let mut expected = Pixmap::new((band.w * scale).ceil() as u32, (band.h * scale).ceil() as u32).unwrap();
        expected.fill(renderer.canvas_background);
        display_list_replay::replay_with_scroll(&full, &mut expected, scale,
            &mut renderer.font_system, &mut renderer.swash_cache, band.x, band.y);
        let mut actual = Pixmap::new(expected.width(), expected.height()).unwrap();
        assert!(renderer.render_visible_checkpoint(&paint, &mut actual, scale));
        let mismatch = actual.pixels().iter().zip(expected.pixels()).enumerate()
            .find(|(_, (a, b))| a != b).map(|(index, (a, b))| (index, *a, *b));
        assert_eq!(mismatch, None, "checkpoint/full pixels DPR={scale} band={band:?}");
    }

    #[test]
    fn visible_checkpoint_images_and_preceding_sibling_order_match_full_pixels() {
        let (mut doc, mut snapshot) = fixture(Color::rgba(50, 70, 90, 255), Color::rgba(240, 230, 220, 255), 0.0);
        let image = &mut doc.root.children[0].children[0];
        image.tag = "img".into();
        image.image_data = Some(Arc::new(vec![250, 210, 20, 255]));
        image.image_width = 1; image.image_height = 1;
        image.image_data_width = 1; image.image_data_height = 1;
        let mut engine = crate::layout::LayoutEngine::new();
        engine.viewport_w = 100.0; engine.viewport_h = 60.0;
        engine.layout_no_cascade(&mut doc, 100.0);
        snapshot.completed[0].node = doc.root.children[0].children[0].clone();
        snapshot.input_generation = doc.layout_generation;
        assert_pixel_parity(&doc, &snapshot, 1.0);
        assert_pixel_parity(&doc, &snapshot, 1.5);

        let mut preceding = doc.root.children[0].children[2].clone();
        preceding.node_id = 6;
        Arc::make_mut(&mut preceding.style).height = CssLength::Px(10.0);
        let mut overflowing = preceding.clone();
        overflowing.node_id = 7;
        Arc::make_mut(&mut overflowing.style).height = CssLength::Px(30.0);
        preceding.children.push(overflowing);
        doc.root.children.insert(0, preceding);
        engine.layout_no_cascade(&mut doc, 100.0);
        snapshot.scaffolds[0].completed_children = 1;
        snapshot.scaffolds[1].path = vec![1];
        snapshot.scaffolds[1].content_y = doc.root.children[1].layout.content_rect.y;
        snapshot.completed = vec![VisibleCompletedSubtree { path: vec![0], node: doc.root.children[0].clone() },
            VisibleCompletedSubtree { path: vec![1, 0], node: doc.root.children[1].children[0].clone() },
            VisibleCompletedSubtree { path: vec![1, 1], node: doc.root.children[1].children[1].clone() }];
        snapshot.input_generation = doc.layout_generation;
        assert_pixel_parity(&doc, &snapshot, 1.0);
    }

    #[test]
    fn visible_checkpoint_owner_font_replacement_fails_closed() {
        let (_, snapshot) = fixture(Color::TRANSPARENT, Color::TRANSPARENT, 0.0);
        let mut renderer = Box::new(Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false)));
        let paint = renderer.prepare_visible_checkpoint(&snapshot, canvas(), 1.0, 0, 0,
            &std::collections::HashSet::new(), "").unwrap();
        renderer.font_system = crate::layout::inline_layout::cache_test_font_system(true);
        let mut target = Pixmap::new(100, 60).unwrap();
        target.fill(tiny_skia::Color::from_rgba8(12, 34, 56, 255));
        let before = target.data().to_vec();
        assert!(!renderer.render_visible_checkpoint(&paint, &mut target, 1.0));
        assert_eq!(target.data(), before.as_slice());
    }

    #[test]
    fn visible_checkpoint_canvas_and_scrolled_subtrees_match_full_recording_pixels() {
        for (root, body) in [(Color::TRANSPARENT, Color::rgba(245, 245, 250, 255)),
            (Color::rgba(80, 90, 100, 255), Color::rgba(230, 225, 220, 255)),
            (Color::rgba(80, 90, 100, 120), Color::rgba(230, 225, 220, 90)),
            (Color::TRANSPARENT, Color::TRANSPARENT)]
        {
            for scroll in [0.0, 20.0] {
                let (doc, snapshot) = fixture(root, body, scroll);
                let mut renderer = Box::new(Renderer::new());
                let visited = std::collections::HashSet::new();
                let paint = renderer.prepare_visible_checkpoint(&snapshot, canvas(), 1.0, 0, 0, &visited, "").unwrap();
                assert_eq!(paint.input_generation(), doc.layout_generation);
                assert_eq!(paint.visible_band(), snapshot.visible_band);
                let full = display_list_builder::build_display_list_viewport_with_selection(&doc.root,
                    100.0, 60.0, 0.0, scroll, scroll, scroll + 60.0, 0, 0, &visited, "",
                    Some(&mut renderer.font_system as *mut _), &[]);
                let mut expected = Pixmap::new(100, 60).unwrap();
                expected.fill(renderer.canvas_background);
                display_list_replay::replay_with_scroll(&full, &mut expected, 1.0,
                    &mut renderer.font_system, &mut renderer.swash_cache, 0.0, scroll);
                let mut actual = Pixmap::new(100, 60).unwrap();
                assert!(renderer.render_visible_checkpoint(&paint, &mut actual, 1.0));
                assert_eq!(actual.data(), expected.data());
            }
        }
    }

    #[test]
    fn visible_checkpoint_replay_failures_leave_target_and_document_caches_untouched() {
        let (_, snapshot) = fixture(Color::TRANSPARENT, Color::TRANSPARENT, 0.0);
        let mut renderer = Box::new(Renderer::new());
        let paint = renderer.prepare_visible_checkpoint(&snapshot, canvas(), 1.0, 0, 0,
            &std::collections::HashSet::new(), "").unwrap();
        let key = renderer.cached_tile_paint_key;
        let dirty = renderer.display_list_dirty;
        let mut target = Pixmap::new(100, 60).unwrap();
        target.fill(tiny_skia::Color::from_rgba8(12, 34, 56, 255));
        let original = target.data().to_vec();
        assert!(!renderer.render_visible_checkpoint(&paint, &mut target, 2.0));
        renderer.zoom = 2.0;
        assert!(!renderer.render_visible_checkpoint(&paint, &mut target, 1.0));
        renderer.zoom = 1.0;
        renderer.system_font_reflow_pending = true;
        assert!(!renderer.render_visible_checkpoint(&paint, &mut target, 1.0));
        renderer.system_font_reflow_pending = false;
        let mut wrong_size = Pixmap::new(99, 60).unwrap();
        assert!(!renderer.render_visible_checkpoint(&paint, &mut wrong_size, 1.0));
        assert_eq!(target.data(), original.as_slice());
        assert_eq!(renderer.cached_tile_paint_key, key);
        assert_eq!(renderer.display_list_dirty, dirty);
        assert!(renderer.render_visible_checkpoint(&paint, &mut target, 1.0));
        assert_eq!(renderer.cached_tile_paint_key, key);
        assert_eq!(renderer.display_list_dirty, dirty);
    }

    #[test]
    fn visible_checkpoint_fractional_viewport_uses_canonical_pixel_ceiling() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let (doc, snapshot) = fixture_viewport(Color::rgba(50, 70, 90, 255),
                Color::rgba(240, 230, 220, 255), 0.0, 100.25, 60.25);
            let mut renderer = Box::new(Renderer::new());
            let visited = std::collections::HashSet::new();
            let paint = renderer.prepare_visible_checkpoint(&snapshot, canvas(), scale,
                0, 0, &visited, "").unwrap();
            let pixels = ((snapshot.visible_band.w * scale).ceil() as u32,
                (snapshot.visible_band.h * scale).ceil() as u32);
            assert_eq!(paint.pixels, pixels);
            assert_pixel_parity(&doc, &snapshot, scale);
        }
    }

    #[test]
    fn visible_checkpoint_fixed_background_does_not_follow_overflow_child_extent() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let (mut doc, mut snapshot) = fixture_viewport(Color::rgba(50, 70, 90, 255),
                Color::rgba(240, 230, 220, 255), 0.0, 100.25, 60.25);
            Arc::make_mut(&mut doc.root.children[0].style).height = CssLength::Px(60.25);
            crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
            let mut engine = crate::layout::LayoutEngine::new();
            engine.viewport_w = 100.25;
            engine.viewport_h = 60.25;
            engine.layout_no_cascade(&mut doc, 100.25);
            snapshot.scaffolds[1].style = doc.root.children[0].style.clone();
            for (index, subtree) in snapshot.completed.iter_mut().enumerate() {
                subtree.node = doc.root.children[0].children[index].clone();
            }
            assert!(snapshot.completed[1].node.layout.margin_rect.bottom() > 60.25);
            assert_pixel_parity(&doc, &snapshot, scale);
        }
    }

    #[test]
    fn visible_checkpoint_builder_rejects_bad_paths_effects_and_incomplete_subtrees() {
        for change in 0..5 {
            let (_, mut snapshot) = fixture(Color::TRANSPARENT, Color::TRANSPARENT, 0.0);
            let mut identity = canvas();
            match change {
                0 => snapshot.completed[0].path = vec![0, 1],
                1 => Arc::make_mut(&mut snapshot.scaffolds[1].style).transform = "translateY(10px)".into(),
                2 => snapshot.completed[0].node.layout.layout_dirty = true,
                3 => snapshot.scaffolds[1].content_y += 1.0,
                _ => identity.body_node_id = Some(999),
            }
            assert!(display_list_builder::build_visible_checkpoint(&snapshot, identity, 0, 0,
                &std::collections::HashSet::new(), "", None).is_none());
        }
    }
}

/// A pixel replacement for an established command, never a new paint slot.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CommittedPixelUpdate {
    pub old: std::sync::Arc<Vec<u8>>,
    pub new: std::sync::Arc<Vec<u8>>,
    pub width: u32,
    pub height: u32,
}

fn patch_committed_image_commands(
    list: &mut display_list::DisplayList,
    updates: &[CommittedPixelUpdate],
) -> bool {
    use display_list::{ImageRef, PaintCmd};
    if !list.fixed_commands.is_empty() { return false; }
    // Validate every replacement before changing any command. Aliases and
    // non-image uses of a payload are not an unambiguous established slot.
    for (index, update) in updates.iter().enumerate() {
        if update.width == 0 || update.height == 0
            || !crate::gpu::software::rgba_size_matches(update.new.len(), update.width, update.height)
            || updates[..index].iter().any(|other| std::sync::Arc::ptr_eq(&other.old, &update.old))
        { return false; }
        let mut matches = 0;
        for command in list.commands.iter().chain(&list.fixed_commands) {
            let aliases = |data: &ImageRef| data.shared_parts()
                .is_some_and(|(pixels, _, _)| std::sync::Arc::ptr_eq(pixels, &update.old));
            let non_image_alias = match command {
                PaintCmd::BackgroundImage { data, .. } | PaintCmd::PushMask { data, .. } => aliases(data),
                PaintCmd::BorderImage { data: display_list::BorderImageSource::Raster(data), .. } => aliases(data),
                PaintCmd::ListMarker { image: Some(data), .. } => aliases(data),
                PaintCmd::PushMaskGroup { layers } => layers.iter().any(|layer|
                    layer.data.as_ref().is_some_and(aliases)),
                _ => false,
            };
            if non_image_alias { return false; }
            if let PaintCmd::Image { data, .. } = command
                && let Some((old, width, height)) = data.shared_parts()
                && std::sync::Arc::ptr_eq(old, &update.old)
            {
                if width != update.width || height != update.height { return false; }
                matches += 1;
            }
        }
        if matches != 1 { return false; }
    }
    for command in &mut list.commands {
        if let PaintCmd::Image { data, .. } = command
            && let Some((old, _, _)) = data.shared_parts_mut()
            && let Some(update) = updates.iter().find(|update| std::sync::Arc::ptr_eq(old, &update.old))
        { *old = update.new.clone(); }
    }
    !updates.is_empty()
}

#[cfg(test)]
mod committed_pixel_command_tests {
    use super::*;
    use display_list::{DisplayList, ImageRef, PaintCmd};
    use std::sync::Arc;

    #[test]
    fn overlapping_images_patch_by_arc_not_rectangle() {
        let old = Arc::new(vec![255, 0, 0, 255]);
        let other = Arc::new(vec![255, 0, 0, 255]);
        let new = Arc::new(vec![0, 255, 0, 255]);
        let rect = Rect::new(0.0, 0.0, 20.0, 20.0);
        let mut list = DisplayList::new();
        for pixels in [&old, &other] {
            list.push(PaintCmd::Image { rect, data: ImageRef::Shared(pixels.clone(), 1, 1) });
        }
        assert!(patch_committed_image_commands(&mut list, &[CommittedPixelUpdate {
            old, new: new.clone(), width: 1, height: 1,
        }]));
        let PaintCmd::Image { rect: after, data: ImageRef::Shared(pixels, _, _), .. } = &list.commands[0]
            else { panic!("expected image"); };
        assert_eq!(*after, rect);
        assert!(Arc::ptr_eq(pixels, &new));
        let PaintCmd::Image { data: ImageRef::Shared(pixels, _, _), .. } = &list.commands[1]
            else { panic!("expected image"); };
        assert!(Arc::ptr_eq(pixels, &other));
    }

    #[test]
    fn missing_ambiguous_or_resized_slots_fail_without_partial_patch() {
        let old = Arc::new(vec![255, 0, 0, 255]);
        for (copies, width) in [(0, 1), (1, 2), (2, 1)] {
            let mut list = DisplayList::new();
            for _ in 0..copies {
                list.push(PaintCmd::Image { rect: Rect::new(0.0, 0.0, 20.0, 20.0),
                    data: ImageRef::Shared(old.clone(), 1, 1) });
            }
            let before = list.commands.clone();
            assert!(!patch_committed_image_commands(&mut list, &[CommittedPixelUpdate {
                old: old.clone(), new: Arc::new(vec![0, 255, 0, 255].repeat(width as usize)),
                width, height: 1,
            }]));
            assert_eq!(list.commands, before);
        }
        let mut list = DisplayList::new();
        list.push(PaintCmd::Image { rect: Rect::new(0.0, 0.0, 20.0, 20.0),
            data: ImageRef::Shared(old.clone(), 1, 1) });
        let before = list.commands.clone();
        assert!(!patch_committed_image_commands(&mut list, &[
            CommittedPixelUpdate { old, new: Arc::new(vec![0, 255, 0, 255]), width: 1, height: 1 },
            CommittedPixelUpdate { old: Arc::new(vec![0; 4]), new: Arc::new(vec![0; 4]), width: 1, height: 1 },
        ]));
        assert_eq!(list.commands, before);
    }

    #[test]
    fn dynamic_bitmap_payload_non_image_aliases_reject_without_mutation() {
        let old = Arc::new(vec![255, 0, 0, 255]);
        let rect = Rect::new(0.0, 0.0, 20.0, 20.0);
        let data = ImageRef::Shared(old.clone(), 1, 1);
        for command in [
            PaintCmd::PushMask { rect, no_clip: false, origin: rect, tile: rect,
                data: data.clone(), luminance: false, repeat_x_mode: 0, repeat_y_mode: 0 },
            PaintCmd::BorderImage { rect, widths: [1.0; 4], slices: [1.0; 4],
                repeat_x_mode: 0, repeat_y_mode: 0, fill_center: false, data: data.clone().into() },
            PaintCmd::PushMaskGroup { layers: vec![display_list::MaskPaintLayer {
                rect, no_clip: false, origin: rect, tile: rect, data: Some(data.clone()), gradient: None,
                luminance: false, repeat_x_mode: 0, repeat_y_mode: 0, composite: 0,
            }] },
        ] {
            let mut list = DisplayList::new();
            list.push(PaintCmd::Image { rect, data: data.clone() });
            list.push(command);
            let before = list.clone();
            assert!(!patch_committed_image_commands(&mut list, &[CommittedPixelUpdate {
                old: old.clone(), new: Arc::new(vec![0, 0, 255, 255]), width: 1, height: 1,
            }]));
            assert_eq!(list.commands, before.commands);
            assert_eq!(list.fixed_commands, before.fixed_commands);
        }
    }
}

fn isolated_picture_descendants_are_static(
    root: &WebCore,
    overrides: &std::collections::HashMap<u32, Vec<(String, String)>>,
) -> bool {
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        if node.shadow_root.is_some()
            || matches!(
                node.tag.as_str(),
                "video" | "canvas" | "iframe" | "frame" | "input" | "textarea" | "select"
            )
            || (node.node_id != root.node_id && overrides.contains_key(&node.node_id))
        {
            return false;
        }
        pending.extend(node.children.iter());
    }
    true
}

#[cfg(test)]
fn isolated_picture_font_generation(fonts: &FontSystem) -> u64 {
    isolated_picture_font_generation_from_signature(
        fonts,
        webcanvas::fonts::font_resource_signature(fonts),
    )
}

fn isolated_picture_font_generation_from_signature(fonts: &FontSystem, signature: u64) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    signature.hash(&mut hash);
    crate::layout::inline_layout::font_paint_cache_scope(fonts).hash(&mut hash);
    hash.finish()
}

fn render_font_generation_snapshot(
    fonts: &FontSystem,
    cache: &mut SwashCache,
    snapshot: &mut Option<u64>,
) -> u64 {
    *snapshot.get_or_insert_with(|| {
        let signature = webcanvas::fonts::font_resource_signature(fonts);
        webcanvas::fonts::bind_glyph_cache(cache, signature);
        isolated_picture_font_generation_from_signature(fonts, signature)
    })
}

fn text_ink_at_retained_origins(
    command: &display_list::PaintCmd, fonts: &mut FontSystem, glyphs: &mut SwashCache,
    scale: f32, origin: (f32, f32), retained: Option<&tiles::TileManager>,
) -> Option<Rect> {
    if retained.is_some_and(|tiles| tiles.tiles.len() > 64) { return None; }
    let mut ink = display_list_replay::text_command_ink_bounds(command, fonts, glyphs, scale, origin)?;
    if let Some(tiles) = retained {
        for &(tx, ty) in tiles.tiles.keys() {
            let bounds = display_list_replay::text_command_ink_bounds(command, fonts, glyphs, scale,
                (tx as f32 * tiles::TILE_SIZE, ty as f32 * tiles::TILE_SIZE))?;
            if bounds.w == 0.0 || bounds.h == 0.0 { continue; }
            if ink.w == 0.0 || ink.h == 0.0 { ink = bounds; continue; }
            let x = ink.x.min(bounds.x);
            let y = ink.y.min(bounds.y);
            ink = Rect::new(x, y, ink.right().max(bounds.right()) - x,
                ink.bottom().max(bounds.bottom()) - y);
        }
    }
    Some(ink)
}

fn retain_segment_rasters_with_text_ink(
    next: &mut compositor::PaintSegments, previous: compositor::PaintSegments,
    previous_generation: Option<u64>, generation: &mut u64,
    fonts: &mut FontSystem, glyphs: &mut SwashCache,
) -> usize {
    retain_segment_rasters_with_text_ink_using(next, previous, previous_generation, generation,
        fonts, glyphs, |command, scale, retained, fonts, glyphs| {
            text_ink_at_retained_origins(command, fonts, glyphs, scale, (0.0, 0.0), Some(retained))
        })
}

fn retain_segment_rasters_with_text_ink_using(
    next: &mut compositor::PaintSegments, previous: compositor::PaintSegments,
    previous_generation: Option<u64>, generation: &mut u64,
    fonts: &mut FontSystem, glyphs: &mut SwashCache,
    mut measure: impl FnMut(&display_list::PaintCmd, f32, &tiles::TileManager,
        &mut FontSystem, &mut SwashCache) -> Option<Rect>,
) -> usize {
    if previous_generation != Some(*generation) {
        return next.retain_unchanged_rasters_with_fonts(previous, previous_generation, *generation);
    }
    let mut attempted = false;
    let mut fresh_before = *generation;
    let retained = next.retain_rasters_with_text_ink(previous, *generation, |command, scale, tiles| {
        if !attempted {
            fresh_before = isolated_picture_font_generation_from_signature(fonts,
                webcanvas::fonts::font_resource_signature(fonts));
            attempted = true;
        }
        if fresh_before != *generation { return None; }
        measure(command, scale, tiles, fonts, glyphs)
    });
    if attempted {
        let fresh_after = render_font_generation_snapshot(fonts, glyphs, &mut None);
        if fresh_before != *generation || fresh_after != *generation {
            // Equality/fixed-surface candidates may have been accepted before
            // measurement discovered a font change. None may escape this batch.
            next.discard_retained_rasters();
            *generation = fresh_after;
            return 0;
        }
    }
    retained
}

#[cfg(test)]
mod segment_text_ink_retention_tests {
    use super::*;
    use display_list::{DisplayList, PaintCmd};

    #[test]
    fn list_marker_ink_font_arrival_rejects_all_retained_rasters() {
        for during in [false, true] {
            let mut before = text_list();
            before.commands[2] = display_list_replay::list_marker_ink_test_command(3);
            let mut after = before.clone();
            if let PaintCmd::ListMarker { y, .. } = &mut after.commands[2] { *y += 20.0; }
            let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
            let mut glyphs = SwashCache::new();
            let arrive = |fonts: &mut FontSystem| {
                let mut face = fonts.db().faces().next().unwrap().clone();
                face.id = fontdb::ID::dummy();
                face.families = vec![("UnavailableMarkerFamily".into(), fontdb::Language::English_UnitedStates)];
                fonts.db_mut().push_face_info(face);
            };
            let mut generation = isolated_picture_font_generation(&fonts);
            let old_generation = generation;
            let mut old = segment(before, false);
            old.tiles.ensure_tile(0, 0); old.tiles.mark_clean(0, 0);
            let mut next = compositor::PaintSegments { segments: vec![segment(after, false)] };
            if !during { arrive(&mut fonts); }
            let mut measured = false;
            assert_eq!(retain_segment_rasters_with_text_ink_using(&mut next,
                compositor::PaintSegments { segments: vec![old] }, Some(old_generation),
                &mut generation, &mut fonts, &mut glyphs, |cmd, scale, origins, fonts, glyphs| {
                    if !measured { arrive(fonts); measured = true; }
                    text_ink_at_retained_origins(cmd, fonts, glyphs, scale, (0.0, 0.0), Some(origins))
                }), 0);
            assert_eq!(measured, during);
            assert_ne!(generation, old_generation);
            assert!(next.segments[0].tiles.tiles.is_empty());
        }
    }

    #[test]
    fn list_marker_ink_retained_tiles_exact_cold_pixels_and_unchanged_zero_rasters() {
        for scale in [1.0, 2.0] {
            for kind in 0..5 {
                let mut before = text_list();
                before.commands[2] = display_list_replay::list_marker_ink_test_command(kind);
                let mut after = before.clone();
                if let PaintCmd::ListMarker { y, color, .. } = &mut after.commands[2] {
                    *y += 19.375; *color = crate::types::Color::rgb(20, 140, 90);
                }
                let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
                let mut glyphs = SwashCache::new();
                let mut old = segment(before.clone(), false);
                old.tiles.scale = scale;
                for tx in [-1, 0, 2] {
                    old.tiles.ensure_tile(tx, 0);
                    display_list_replay::replay_with_scroll(&before,
                        &mut old.tiles.tiles.get_mut(&(tx, 0)).unwrap().pixmap, scale,
                        &mut fonts, &mut glyphs, tx as f32 * tiles::TILE_SIZE, 0.0);
                    old.tiles.mark_clean(tx, 0);
                }
                let allocation = old.tiles.tiles[&(2, 0)].pixmap.data().as_ptr();
                let mut generation = isolated_picture_font_generation(&fonts);
                let mut next = compositor::PaintSegments { segments: vec![segment(after.clone(), false)] };
                assert_eq!(retain_segment_rasters_with_text_ink(&mut next,
                    compositor::PaintSegments { segments: vec![old] }, Some(generation), &mut generation,
                    &mut fonts, &mut glyphs), 1, "kind={kind} DPR={scale}");
                assert_eq!(next.segments[0].tiles.tiles[&(2, 0)].pixmap.data().as_ptr(), allocation);
                assert!(!next.segments[0].tiles.tiles[&(2, 0)].dirty);
                let mut rasters = 0;
                for (&(tx, ty), tile) in &mut next.segments[0].tiles.tiles {
                    if tile.dirty {
                        rasters += 1;
                        tile.pixmap.fill(tiny_skia::Color::TRANSPARENT);
                        display_list_replay::replay_with_scroll(&after, &mut tile.pixmap, scale,
                            &mut fonts, &mut glyphs, tx as f32 * tiles::TILE_SIZE, ty as f32 * tiles::TILE_SIZE);
                    }
                    let mut cold = Pixmap::new(tile.pixmap.width(), tile.pixmap.height()).unwrap();
                    display_list_replay::replay_with_scroll(&after, &mut cold, scale,
                        &mut fonts, &mut glyphs, tx as f32 * tiles::TILE_SIZE, ty as f32 * tiles::TILE_SIZE);
                    pixels_equal(&tile.pixmap, &cold, &format!("marker kind={kind} DPR={scale} tile={tx},{ty}"));
                    tile.dirty = false;
                }
                assert!(rasters > 0 && rasters <= 2);
                let mut same = compositor::PaintSegments { segments: vec![segment(after, false)] };
                assert_eq!(retain_segment_rasters_with_text_ink_using(&mut same, next,
                    Some(generation), &mut generation, &mut fonts, &mut glyphs,
                    |_, _, _, _, _| panic!("unchanged marker must not measure ink")), 1);
                assert!(same.segments[0].tiles.tiles.values().all(|tile| !tile.dirty));
            }
        }
    }

    fn text_list() -> DisplayList {
        let mut list = DisplayList::new();
        list.commands = vec![PaintCmd::BeginStackingContext { node_id: 7, z_index: 1 },
            PaintCmd::PushOpacity { alpha: 0.65 }, PaintCmd::Text {
                font_synthesis: Default::default(),
                font_features: None, selection: None, x: -3.25, y: 15.625,
                text: "fÁgj WWii".into(), font_family: "Late Retained, sans-serif".into(),
                font_size: 22.0, font_weight: 400, font_style: 1, font_stretch: 100.0,
                line_height: 27.5, color: crate::types::Color::BLACK,
                decoration: Default::default(), letter_spacing: 0.375,
                word_spacing: 0.0, small_caps: false,
            }, PaintCmd::PopOpacity, PaintCmd::EndStackingContext,
            PaintCmd::FillRect { rect: Rect::new(1040.0, 24.0, 20.0, 20.0),
                color: crate::types::Color::rgb(30, 150, 80), radius: [0.0; 4], radius_y: [0.0; 4] }];
        list
    }

    fn changed_text(before: &DisplayList) -> DisplayList {
        let mut after = before.clone();
        if let PaintCmd::Text { color, .. } = &mut after.commands[2] {
            *color = crate::types::Color::rgb(180, 20, 70);
        }
        after
    }

    fn segment(list: DisplayList, fixed: bool) -> compositor::PaintSegment {
        compositor::PaintSegment { list, fixed, backdrop_dependent: false,
            tiles: tiles::TileManager::new(), fixed_surface: None, direct_image_update: false }
    }

    fn pixels_equal(actual: &Pixmap, expected: &Pixmap, context: &str) {
        assert_eq!((actual.width(), actual.height()), (expected.width(), expected.height()));
        if let Some(index) = actual.data().iter().zip(expected.data()).position(|(a, b)| a != b) {
            panic!("{context}: first different pixel ({}, {}), actual={:?} expected={:?}",
                index / 4 % actual.width() as usize, index / 4 / actual.width() as usize,
                &actual.data()[index / 4 * 4..index / 4 * 4 + 4],
                &expected.data()[index / 4 * 4..index / 4 * 4 + 4]);
        }
    }

    #[test]
    fn segment_text_ink_retention_exact_tiles_negative_fractional_dpr_and_zero_unchanged_rasters() {
        for scale in [1.0, 2.0] {
            let before = text_list();
            let after = changed_text(&before);
            let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
            let mut glyphs = SwashCache::new();
            let mut old = segment(before.clone(), false);
            old.tiles.scale = scale;
            for (tx, ty) in [(-1, 0), (0, 0), (2, 0)] {
                old.tiles.ensure_tile(tx, ty);
                display_list_replay::replay_with_scroll(&before,
                    &mut old.tiles.tiles.get_mut(&(tx, ty)).unwrap().pixmap, scale,
                    &mut fonts, &mut glyphs, tx as f32 * tiles::TILE_SIZE, ty as f32 * tiles::TILE_SIZE);
                old.tiles.mark_clean(tx, ty);
            }
            let allocation = old.tiles.tiles[&(2, 0)].pixmap.data().as_ptr();
            let mut generation = isolated_picture_font_generation(&fonts);
            let previous_generation = generation;
            let mut next = compositor::PaintSegments { segments: vec![segment(after.clone(), false)] };
            assert_eq!(retain_segment_rasters_with_text_ink(&mut next,
                compositor::PaintSegments { segments: vec![old] }, Some(generation), &mut generation,
                &mut fonts, &mut glyphs), 1);
            assert_eq!(generation, previous_generation);
            let retained = &mut next.segments[0].tiles;
            assert_eq!(retained.tiles.len(), 3);
            assert_eq!(retained.tiles[&(2, 0)].pixmap.data().as_ptr(), allocation);
            assert!(!retained.tiles[&(2, 0)].dirty, "unchanged tile needs zero rasters");
            let mut rasters = 0;
            for (&(tx, ty), tile) in &mut retained.tiles {
                if tile.dirty {
                    rasters += 1;
                    tile.pixmap.fill(tiny_skia::Color::TRANSPARENT);
                    display_list_replay::replay_with_scroll(&after, &mut tile.pixmap, scale,
                        &mut fonts, &mut glyphs, tx as f32 * tiles::TILE_SIZE, ty as f32 * tiles::TILE_SIZE);
                    tile.dirty = false;
                }
                let mut cold = Pixmap::new(tile.pixmap.width(), tile.pixmap.height()).unwrap();
                display_list_replay::replay_with_scroll(&after, &mut cold, scale,
                    &mut fonts, &mut glyphs, tx as f32 * tiles::TILE_SIZE, ty as f32 * tiles::TILE_SIZE);
                pixels_equal(&tile.pixmap, &cold, &format!("tile={tx},{ty} DPR={scale}"));
            }
            assert!(rasters > 0 && rasters <= 2, "only changed-ink tiles may rasterize");
            let previous = next;
            let mut same = compositor::PaintSegments { segments: vec![segment(after, false)] };
            let mut measures = 0;
            assert_eq!(retain_segment_rasters_with_text_ink_using(&mut same, previous, Some(generation),
                &mut generation, &mut fonts, &mut glyphs, |_, _, _, _, _| {
                    measures += 1; panic!("equal commands must not measure ink")
                }), 1);
            assert_eq!(measures, 0);
            assert_eq!(same.segments[0].tiles.tiles.values().filter(|tile| tile.dirty).count(), 0);
        }
    }

    #[test]
    fn segment_text_ink_retention_origin_cap_and_canonical_proof_skip_measurement() {
        let before = text_list();
        let after = changed_text(&before);
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        let mut glyphs = SwashCache::new();
        let mut generation = isolated_picture_font_generation(&fonts);
        for count in [64, 65] {
            let mut old = segment(before.clone(), false);
            // Repeated small allocations establish enumeration size without a
            // 65 * DPR2 full-tile allocation in the cap-only fixture.
            for tx in 0..count {
                old.tiles.tiles.insert((tx, 0), tiles::RasterTile { tile_x: tx, tile_y: 0,
                    pixmap: Pixmap::new(1, 1).unwrap(), dirty: false, bitmap_damage: None });
            }
            let mut next = compositor::PaintSegments { segments: vec![segment(after.clone(), false)] };
            let mut measures = 0;
            let retained = retain_segment_rasters_with_text_ink_using(&mut next,
                compositor::PaintSegments { segments: vec![old] }, Some(generation), &mut generation,
                &mut fonts, &mut glyphs, |command, scale, origins, fonts, glyphs| {
                    measures += 1;
                    assert_eq!(origins.tiles.len(), 64);
                    text_ink_at_retained_origins(command, fonts, glyphs, scale, (0.0, 0.0), Some(origins))
                });
            assert_eq!(retained, usize::from(count == 64));
            assert_eq!(measures > 0, count == 64);
        }
        let fill = |color| {
            let mut list = DisplayList::new();
            list.push(PaintCmd::FillRect { rect: Rect::new(0.0, 0.0, 20.0, 20.0), color,
                radius: [0.0; 4], radius_y: [0.0; 4] }); list
        };
        let mut next = compositor::PaintSegments { segments: vec![segment(fill(crate::types::Color::WHITE), false)] };
        assert_eq!(retain_segment_rasters_with_text_ink_using(&mut next,
            compositor::PaintSegments { segments: vec![segment(fill(crate::types::Color::BLACK), false)] },
            Some(generation), &mut generation, &mut fonts, &mut glyphs,
            |_, _, _, _, _| panic!("canonical bounded proof must run first")), 1);
    }

    #[test]
    fn segment_text_ink_retention_font_arrival_discards_all_tiles_and_fixed_surfaces() {
        for during in [false, true] {
            let before = text_list();
            let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
            let mut glyphs = SwashCache::new();
            let arrive = |fonts: &mut FontSystem| {
                let count = fonts.db().len();
                let mut face = fonts.db().faces().next().unwrap().clone();
                face.id = fontdb::ID::dummy();
                face.families = vec![("Late Retained".into(), fontdb::Language::English_UnitedStates)];
                fonts.db_mut().push_face_info(face);
                assert_eq!(fonts.db().len(), count + 1);
            };
            let mut generation = isolated_picture_font_generation(&fonts);
            let before_generation = generation;
            let mut fixed = segment(DisplayList::new(), true);
            fixed.fixed_surface = Some(compositor::FixedSurface::from_viewport(Pixmap::new(10, 10).unwrap(), 1.0));
            let mut equal = segment(DisplayList::new(), false);
            equal.tiles.ensure_tile(0, 0); equal.tiles.mark_clean(0, 0);
            let mut changing = segment(before.clone(), false);
            changing.tiles.ensure_tile(0, 0); changing.tiles.mark_clean(0, 0);
            let old = compositor::PaintSegments { segments: vec![fixed, equal, changing] };
            let mut next = compositor::PaintSegments { segments: vec![segment(DisplayList::new(), true),
                segment(DisplayList::new(), false), segment(changed_text(&before), false)] };
            if !during { arrive(&mut fonts); }
            let mut measured = false;
            assert_eq!(retain_segment_rasters_with_text_ink_using(&mut next, old,
                Some(before_generation), &mut generation, &mut fonts, &mut glyphs,
                |command, scale, origins, fonts, glyphs| {
                    if !measured { arrive(fonts); measured = true; }
                    text_ink_at_retained_origins(command, fonts, glyphs, scale, (0.0, 0.0), Some(origins))
                }), 0);
            assert_eq!(measured, during);
            assert_ne!(generation, before_generation, "arrival must change the actual font resource identity");
            assert!(next.segments.iter().all(|segment| segment.tiles.tiles.is_empty()
                && segment.fixed_surface.is_none() && !segment.direct_image_update));
        }
    }

    #[test]
    fn segment_text_ink_retention_unsupported_commands_keep_canonical_fallback() {
        for kind in ["transform", "filter", "selection", "decoration", "malformed", "control"] {
            let mut before = text_list();
            match kind {
                "transform" | "filter" => {
                    let (start, end) = if kind == "transform" {
                        (PaintCmd::PushTransform { node_id: 7,
                            transform: [1.0, 0.0, 0.0, 1.0, 2.0, 0.0] }, PaintCmd::PopTransform)
                    } else {
                        (PaintCmd::PushFilter { filters: vec![(0, 2.0, 0.0, 0.0, crate::types::Color::BLACK)] }, PaintCmd::PopFilter)
                    };
                    before.commands.insert(0, start); before.commands.push(end);
                }
                "selection" | "decoration" => {
                    if let PaintCmd::Text { selection, decoration, .. } = &mut before.commands[2] {
                        if kind == "selection" {
                            *selection = Some(display_list::NormalTextSelection {
                                rects: vec![Rect::new(0.0, 0.0, 10.0, 10.0)].into(),
                                background: crate::types::Color::BLACK, foreground: crate::types::Color::WHITE });
                        } else { decoration.underline = true; }
                    }
                }
                "malformed" => { before.commands.remove(4); }
                "control" => {
                    let mut renderer = Box::new(Renderer::from_font_system(
                        crate::layout::inline_layout::cache_test_font_system(false)));
                    let mut doc = renderer.load_html_vp("<input type=checkbox checked>", 100.0, 60.0);
                    let mut pixels = Pixmap::new(100, 60).unwrap();
                    renderer.render(&mut doc, &mut pixels, 1.0);
                    before.commands = vec![renderer.cached_display_list.as_ref().unwrap().commands.iter()
                        .find(|command| matches!(command, PaintCmd::FormElement { .. })).unwrap().clone()];
                }
                _ => unreachable!(),
            }
            let mut after = before.clone();
            for command in &mut after.commands {
                match command {
                    PaintCmd::Text { color, .. } => *color = crate::types::Color::WHITE,
                    PaintCmd::FormElement { checked, .. } => *checked = !*checked,
                    _ => {}
                }
            }
            assert_ne!(before.commands, after.commands);
            assert!(compositor::simple_paint_damage(&before, &after, 1.0).is_none(), "{kind}");
            let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
            let mut glyphs = SwashCache::new();
            let mut generation = isolated_picture_font_generation(&fonts);
            let mut next = compositor::PaintSegments { segments: vec![segment(after, false)] };
            let mut old = segment(before, false);
            old.tiles.ensure_tile(0, 0);
            old.tiles.mark_clean(0, 0);
            assert_eq!(retain_segment_rasters_with_text_ink(&mut next,
                compositor::PaintSegments { segments: vec![old] },
                Some(generation), &mut generation, &mut fonts, &mut glyphs), 0, "{kind}");
            assert!(next.segments[0].tiles.tiles.is_empty());
        }
    }

    #[test]
    fn global_text_ink_retention_sticky_scroll_matches_cold_pixels() {
        let html = "<style>html,body{margin:0;background:white;font:18px/24px sans-serif}\
            #sticky{position:sticky;top:3.25px;width:180px;height:44px;opacity:.65;background:#edf}\
            #tail{height:2400px;margin-left:600px}</style>\
            <div id=sticky>Sticky fractional glyphs</div><div id=tail>Unchanged distant text</div>";
        for scale in [1.0, 2.0] {
            let mut renderer = Box::new(Renderer::from_font_system(
                crate::layout::inline_layout::cache_test_font_system(false)));
            renderer.use_tiles = true;
            renderer.retained_pictures_native = false;
            renderer.retained_pictures_software = false;
            let mut doc = renderer.load_html_vp(html, 1200.0, 180.0);
            let mut actual = Pixmap::new((1200.0 * scale) as u32, (180.0 * scale) as u32).unwrap();
            renderer.render(&mut doc, &mut actual, scale);
            assert!(renderer.paint_segments.is_none(), "exercise global tiles, not fixed segments");
            assert!(renderer.cached_display_list.as_ref().unwrap().has_scroll_dependent_sticky);
            for scroll in [24.375, 70.5, 0.0] {
                doc.scroll_y = scroll;
                let before = renderer.bitmap_region_test_work[2];
                renderer.render(&mut doc, &mut actual, scale);
                let retained_pixels = renderer.bitmap_region_test_work[2] - before;
                renderer.cached_content_surface = None;
                renderer.tile_manager.invalidate_all();
                renderer.invalidate_display_list();
                let before = renderer.bitmap_region_test_work[2];
                let mut cold = Pixmap::new(actual.width(), actual.height()).unwrap();
                renderer.render(&mut doc, &mut cold, scale);
                let cold_pixels = renderer.bitmap_region_test_work[2] - before;
                pixels_equal(&actual, &cold, &format!("global root={scroll} DPR={scale}"));
                assert!(retained_pixels < cold_pixels,
                    "unchanged distant tiles must survive: {retained_pixels} vs {cold_pixels}");
            }
        }
    }

    #[test]
    fn segment_text_ink_retention_root_inner_sticky_band_entry_matches_cold_pixels() {
        let html = "<style>html,body{margin:0;background:white;font:18px/24px sans-serif}\
            #sticky{position:sticky;top:3.25px;opacity:.65;height:40px;background:#edf}\
            #inner{height:100px;width:280px;overflow:auto;opacity:.7}\
            #inner>div{height:750px}#tail{height:2400px}</style>\
            <div id=sticky>Sticky fractional glyphs</div><div id=inner><div>Inner scrolling glyphs</div></div>\
            <div id=tail>Band entry glyphs</div>";
        for scale in [1.0, 2.0] {
            let mut renderer = Box::new(Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false)));
            renderer.use_tiles = true;
            renderer.retained_pictures_native = false;
            renderer.retained_pictures_software = false;
            let mut doc = renderer.load_html_vp(html, 320.0, 180.0);
            let inner = doc.get_element_by_id("inner").unwrap();
            let mut actual = Pixmap::new((320.0 * scale) as u32, (180.0 * scale) as u32).unwrap();
            renderer.render(&mut doc, &mut actual, scale);
            for (root, nested) in [(24.375, 0.0), (0.0, 17.625), (540.5, 33.25), (1100.25, 33.25), (0.0, 0.0)] {
                doc.scroll_y = root;
                doc.find_webcore_mut(inner).unwrap().layout.scroll_top = nested;
                renderer.invalidate_scroll_display_list();
                renderer.render(&mut doc, &mut actual, scale);
                // Force the same authoritative command tree through cold
                // rasterization, rather than maintaining a second DOM oracle.
                renderer.paint_segments = None;
                renderer.cached_content_surface = None;
                renderer.tile_manager.invalidate_all();
                renderer.invalidate_display_list();
                let mut cold = Pixmap::new(actual.width(), actual.height()).unwrap();
                renderer.render(&mut doc, &mut cold, scale);
                pixels_equal(&actual, &cold, &format!("root={root} inner={nested} DPR={scale}"));
            }
        }
    }
}

#[test]
fn font_paint_generation_isolates_cross_thread_fixture_invalidation() {
    use crate::layout::inline_layout::{clear_font_family_caches, reset_font_family_caches};

    let renderer =
        Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
    let signature = webcanvas::fonts::font_resource_signature(&renderer.font_system);
    let generation = isolated_picture_font_generation(&renderer.font_system);

    // Joining puts the other thread's explicit clear between our two snapshots.
    std::thread::spawn(clear_font_family_caches).join().unwrap();
    assert_eq!(webcanvas::fonts::font_resource_signature(&renderer.font_system), signature);
    assert_eq!(isolated_picture_font_generation(&renderer.font_system), generation,
        "another fixture owner must not invalidate unchanged painted resources");

    reset_font_family_caches();
    assert_eq!(isolated_picture_font_generation(&renderer.font_system), generation,
        "lookup housekeeping must not invalidate painted resources");
    clear_font_family_caches();
    assert_eq!(webcanvas::fonts::font_resource_signature(&renderer.font_system), signature);
    let invalidated = isolated_picture_font_generation(&renderer.font_system);
    assert_ne!(invalidated, generation,
        "same-thread explicit invalidation must still invalidate painted resources");
    assert_eq!(isolated_picture_font_generation(&renderer.font_system), invalidated);
}

#[test]
fn render_binds_glyph_cache_to_same_count_font_source_replacements() {
    let mut renderer =
        Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
    let mut doc = renderer.load_html_vp(
        "<style>body{margin:0;font:18px 'Rune Cache Fixture'}</style><p>Font cache</p>",
        240.0,
        120.0,
    );
    let mut image = Pixmap::new(240, 120).unwrap();
    renderer.render(&mut doc, &mut image, 1.0);
    let original = image.clone();
    // Ordinary text uses the synthesis-aware cache. Seed the legacy cache
    // explicitly so this test still exercises its resource binding boundary.
    assert!(original.data().chunks_exact(4).any(|pixel|
        pixel[3] != 0 && pixel[0] < 128 && pixel[1] < 128 && pixel[2] < 128),
        "fixture must visibly paint text");
    let mut probe = cosmic_text::Buffer::new(&mut renderer.font_system,
        cosmic_text::Metrics::new(18.0, 24.0));
    probe.set_text(&mut renderer.font_system, "F",
        &cosmic_text::Attrs::new().family(cosmic_text::Family::Name("Rune Cache Fixture")),
        cosmic_text::Shaping::Advanced, None);
    probe.shape_until_scroll(&mut renderer.font_system, false);
    let key = probe.layout_runs().next().unwrap().glyphs[0]
        .physical((0.0, 0.0), 1.0).cache_key;
    assert!(webcanvas::fonts::glyph_image(&mut renderer.font_system,
        &mut renderer.swash_cache, key).is_some());
    renderer.swash_cache.image_cache.insert(key, None);
    let replacement = crate::layout::inline_layout::cache_test_font_system(false);
    assert_eq!(renderer.font_system.db().len(), replacement.db().len());
    assert_eq!(
        renderer.font_system.db().faces().next().unwrap().id,
        replacement.db().faces().next().unwrap().id
    );
    assert_ne!(
        isolated_picture_font_generation(&renderer.font_system),
        isolated_picture_font_generation(&replacement)
    );
    renderer.font_system = replacement;
    renderer.render(&mut doc, &mut image, 1.0);
    assert!(!renderer.swash_cache.image_cache.get(&key).is_some_and(Option::is_none),
        "new resource ownership must discard the poisoned old glyph entry");
    assert!(webcanvas::fonts::glyph_image(&mut renderer.font_system,
        &mut renderer.swash_cache, key).is_some(),
        "the replacement resource must regenerate the glyph");
    assert!(
        image.data() == original.data(),
        "same font bytes must retain pixel parity"
    );
}

fn retained_picture_root_clip_width(scale: f32, width: f32, vertical: bool, scrollbar: f32) -> f32 {
    if vertical && scrollbar > 0.0 {
        // The existing root scrollbar paints at window-logical width-scrollbar,
        // without page zoom. Stop before its first partially covered pixel.
        ((width - scrollbar).max(0.0) * scale).floor() / scale
    } else {
        width
    }
}

fn retained_picture_clear_of_root_scrollbar(
    plan: &compositor::IsolatedPicturePlan,
    scroll_x: f32,
    scale: f32,
    zoom: f32,
    width: f32,
    vertical: bool,
    scrollbar: f32,
) -> bool {
    if !vertical || scrollbar <= 0.0 {
        return true;
    }
    let right = plan.viewport_right(scroll_x, scale * zoom) * zoom;
    right.is_finite()
        && right <= retained_picture_root_clip_width(scale, width, vertical, scrollbar)
}

fn native_control_content_rect(node: &WebCore) -> Rect {
    let mut rect = node.layout.content_rect;
    if node.tag == "input" && crate::types::is_text_input(node) {
        // Single-line native editors center and clip vertically inside the
        // padding edge, even when author padding overconstrains the content box.
        rect.y = node.layout.padding_rect.y;
        rect.h = node.layout.padding_rect.h;
    }
    if node.tag == "textarea" {
        rect.x += node.scrollbar_gutter_widths().0;
        rect.w = node.scrollport_content_width();
    }
    rect
}

#[test]
fn repeating_conic_background_repeats_its_angular_period() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(
        "<style>body{margin:0}div{width:40px;height:40px;background:\
         repeating-conic-gradient(red 0deg 45deg,lime 45deg 90deg)}</style><div></div>",
        40.0, 40.0,
    );
    let mut image = Pixmap::new(40, 40).unwrap();
    renderer.render(&mut doc, &mut image, 1.0);
    for (x, y) in [(25, 5), (35, 25), (15, 35), (5, 15)] {
        let pixel = image.pixel(x, y).unwrap();
        assert_eq!([pixel.red(), pixel.green(), pixel.blue()], [255, 0, 0]);
    }
    for (x, y) in [(35, 15), (25, 35), (5, 25), (15, 5)] {
        let pixel = image.pixel(x, y).unwrap();
        assert_eq!([pixel.red(), pixel.green(), pixel.blue()], [0, 255, 0]);
    }
}

#[test]
fn conic_background_renders_clockwise_color_sectors() {
    for scale in [1.0, 2.0] {
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp(
            "<style>body{margin:0}div{width:40px;height:40px;background:\
             conic-gradient(red 0deg 90deg,lime 90deg 180deg,blue 180deg 270deg,yellow 270deg 360deg)}</style><div></div>",
            40.0, 40.0,
        );
        let mut image = Pixmap::new((40.0 * scale) as u32, (40.0 * scale) as u32).unwrap();
        renderer.render(&mut doc, &mut image, scale);
        for ((x, y), expected) in [((30, 10), [255, 0, 0]), ((30, 30), [0, 255, 0]),
            ((10, 30), [0, 0, 255]), ((10, 10), [255, 255, 0])] {
            let pixel = image.pixel((x as f32 * scale) as u32, (y as f32 * scale) as u32).unwrap();
            assert_eq!([pixel.red(), pixel.green(), pixel.blue()], expected, "DPR {scale}: {x},{y}");
        }
    }
}

#[test]
fn animated_pseudo_glow_paints_after_its_opacity_fill() {
    let mut renderer = Renderer::new();
    renderer.use_tiles = true;
    let mut doc = renderer.load_html_vp(
        r#"<style>body{margin:0;background:white}
        #button{position:relative;isolation:isolate;margin:20px;width:120px;height:40px}
        #glow{position:absolute;inset:-3px;z-index:-1;overflow:hidden;border-radius:30px}
        #glow:before{content:"";position:absolute;top:50%;left:50%;width:300%;aspect-ratio:1;
            background:conic-gradient(lime,green,lime);opacity:0;
            transform:translate(-50%,-50%);animation:fade 1s forwards,spin 10s linear infinite}
        @keyframes fade{from{opacity:0}to{opacity:1}}
        @keyframes spin{from{transform:translate(-50%,-50%) rotate(0deg)}
            to{transform:translate(-50%,-50%) rotate(1turn)}}
        </style><div id="button"><div id="glow"></div></div>"#,
        200.0, 100.0,
    );
    let start = std::time::Instant::now();
    doc.sync_animations(start);
    let mut image = Pixmap::new(200, 100).unwrap();
    renderer.render(&mut doc, &mut image, 1.0);
    doc.tick_animations(start + std::time::Duration::from_millis(1500));
    let glow = doc.get_node(doc.get_element_by_id("glow").unwrap()).unwrap();
    let pseudo = glow.children.iter().find(|node| node.tag == "::before").unwrap();
    assert!(doc.animation_overrides.get(&pseudo.node_id).is_some_and(|props|
        props.iter().any(|(name, value)| name == "opacity" && value == "1")),
        "sampled pseudo styles: {:?}", doc.animation_overrides);
    renderer.invalidate_display_list();
    renderer.render(&mut doc, &mut image, 1.0);
    assert!(image.pixels().iter().any(|pixel| pixel.green() > pixel.red().saturating_add(40)),
        "filled opacity must expose the animated generated gradient: {:?}",
        renderer.cached_display_list.as_ref().unwrap().commands);
}

#[test]
fn retained_picture_extraction_is_opt_in_and_disable_invalidates_base() {
    let mut renderer = Renderer::new();
    assert!(!renderer.retained_pictures_native);
    assert!(!renderer.retained_pictures_software);
    assert!(renderer.take_retained_pictures().is_empty());
    assert!(renderer.retained_picture_base().is_none());
    assert!(renderer.retained_isolated_picture.is_none());
    renderer.set_retained_pictures_native(true);
    assert!(renderer.retained_pictures_native);
    renderer.cached_content_surface = Pixmap::new(16, 16);
    renderer.display_list_dirty = false;
    renderer.set_retained_pictures_native(false);
    assert!(renderer.display_list_dirty);
    assert!(renderer.cached_content_surface.is_none());
    assert!(renderer.take_retained_pictures().is_empty());
}

#[test]
fn retained_picture_rejects_independent_animation_and_native_descendants() {
    let mut renderer = Renderer::new();
    let doc = renderer.load_html_vp(
        "<div id='outer'><span id='inner'>Text</span></div>",
        160.0,
        80.0,
    );
    let outer = doc.get_element_by_id("outer").unwrap();
    let inner = doc.get_element_by_id("inner").unwrap();
    let node = doc.get_node(outer).unwrap();
    let mut overrides = std::collections::HashMap::new();
    assert!(isolated_picture_descendants_are_static(node, &overrides));
    overrides.insert(outer, vec![("transform".into(), "translateX(4px)".into())]);
    assert!(isolated_picture_descendants_are_static(node, &overrides));
    overrides.insert(inner, vec![("opacity".into(), "0.5".into())]);
    assert!(!isolated_picture_descendants_are_static(node, &overrides));
    let doc = renderer.load_html_vp("<div id='outer'><input></div>", 160.0, 80.0);
    let outer = doc.get_element_by_id("outer").unwrap();
    assert!(!isolated_picture_descendants_are_static(
        doc.get_node(outer).unwrap(),
        &Default::default()
    ));
}

#[test]
fn retained_picture_tiled_renderer_exports_once_and_cpu_disable_matches() {
    let html = r#"<style>
        html, body { margin:0; background:#1d2f3d; }
        #picture { position:absolute; left:8px; top:8px; width:96px; height:40px;
            opacity:.75; transform:translateX(0px); overflow:hidden;
            background:#ad3b29; color:white; font:12px sans-serif; }
        </style><div id="picture">Retained text</div>"#;
    for (scale, zoom) in [(1.0, 1.0), (2.0, 1.0), (2.0, 2.0)] {
        let mut renderer = Renderer::new();
        renderer.use_tiles = true;
        renderer.zoom = zoom;
        renderer.canvas_background = Color::rgb(29, 47, 61).to_tiny_skia();
        let mut doc = renderer.load_html_vp(html, 320.0 / zoom, 180.0 / zoom);
        let id = doc.get_element_by_id("picture").unwrap();
        let mut framebuffer = Pixmap::new((320.0 * scale) as u32, (180.0 * scale) as u32).unwrap();
        renderer.set_retained_pictures_native(true);
        let mut previous_raster = None;
        for translation in [0, 16, 32] {
            doc.animation_overrides.insert(
                id,
                vec![("transform".into(), format!("translateX({translation}px)"))],
            );
            renderer.render(&mut doc, &mut framebuffer, scale);
            let pictures = renderer.take_retained_pictures();
            assert_eq!(pictures.len(), 1, "DPR={scale}, zoom={zoom}");
            assert_eq!(
                renderer.take_retained_pictures().len(),
                1,
                "unchanged-frame presentation must still have its picture"
            );
            if let Some(old) = &previous_raster {
                assert!(std::sync::Arc::ptr_eq(old, pictures[0].surface.pixels()));
            }
            previous_raster = Some(pictures[0].surface.pixels().clone());
            let mut composed = framebuffer.clone();
            assert!(accelerate::draw_pictures(&mut composed, &pictures, scale));
            let mut reference = Pixmap::new(framebuffer.width(), framebuffer.height()).unwrap();
            reference.fill(renderer.canvas_background);
            let list = renderer.cached_display_list.as_ref().unwrap();
            let transforms = animation_transform_matrices(
                &doc.root,
                &doc.animation_overrides,
                320.0 / zoom,
                180.0 / zoom,
            );
            display_list_replay::replay_with_scroll_and_transform_overrides(
                list,
                &mut reference,
                scale * zoom,
                &mut renderer.font_system,
                &mut renderer.swash_cache,
                doc.scroll_x,
                doc.scroll_y,
                &transforms,
            );
            assert_eq!(
                composed.data(),
                reference.data(),
                "DPR={scale}, zoom={zoom}, translation={translation}"
            );
            assert_ne!(
                framebuffer.data(),
                composed.data(),
                "group must not also be in the CPU base"
            );
        }
        assert_eq!(renderer.retained_picture_statistics(), (3, 3, 1, 2));
        renderer.set_retained_pictures_native(false);
        renderer.render(&mut doc, &mut framebuffer, scale);
        assert!(renderer.take_retained_pictures().is_empty());
        assert!(renderer.retained_isolated_picture.is_none());
        let mut reference = framebuffer.clone();
        reference.fill(renderer.canvas_background);
        let list = renderer.cached_display_list.as_ref().unwrap();
        let transforms = animation_transform_matrices(
            &doc.root,
            &doc.animation_overrides,
            320.0 / zoom,
            180.0 / zoom,
        );
        display_list_replay::replay_with_scroll_and_transform_overrides(
            list,
            &mut reference,
            scale * zoom,
            &mut renderer.font_system,
            &mut renderer.swash_cache,
            doc.scroll_x,
            doc.scroll_y,
            &transforms,
        );
        assert_eq!(
            framebuffer.data(),
            reference.data(),
            "disable must repaint original tiled CPU content"
        );
    }
}

#[test]
fn retained_picture_root_scrollbar_preserves_cpu_order_and_rejects_overlap() {
    let html = r#"<style>
        html, body { margin:0; background:#1d2f3d; }
        #spacer { height:600px; }
        #picture { position:absolute; left:8px; top:8px; width:96px; height:40px;
            opacity:.75; transform:translateX(0px); overflow:hidden;
            background:#ad3b29; color:white; font:12px sans-serif; }
        </style><div id="spacer"></div><div id="picture">Retained text</div>"#;
    for scale in [1.0, 2.0] {
        let mut renderer = Renderer::new();
        renderer.use_tiles = true;
        let mut doc = renderer.load_html_vp(html, 320.0, 180.0);
        let id = doc.get_element_by_id("picture").unwrap();
        assert!(doc.cached_scroll_height() > 180.0);
        assert!(doc.root.style.scrollbar_width_px() > 0.0);
        let mut base = Pixmap::new((320.0 * scale) as u32, (180.0 * scale) as u32).unwrap();
        for (translation, expected_count) in [(0, 1), (240, 0)] {
            renderer.set_retained_pictures_native(true);
            doc.animation_overrides.insert(
                id,
                vec![("transform".into(), format!("translateX({translation}px)"))],
            );
            renderer.render(&mut doc, &mut base, scale);
            let pictures = renderer.take_retained_pictures();
            assert_eq!(pictures.len(), expected_count);
            if let Some(picture) = pictures.first() {
                assert_eq!(
                    picture.clip.unwrap()[2],
                    retained_picture_root_clip_width(
                        scale,
                        320.0,
                        true,
                        doc.root.style.scrollbar_width_px()
                    )
                );
                assert!(picture.clip.unwrap()[2] < 320.0);
            }
            let mut composed = base.clone();
            assert!(accelerate::draw_pictures(&mut composed, &pictures, scale));
            renderer.set_retained_pictures_native(false);
            renderer.render(&mut doc, &mut base, scale);
            assert_eq!(
                composed.data(),
                base.data(),
                "scrollbar order at DPR={scale}, translation={translation}"
            );
        }
    }
}

#[test]
fn global_tiles_retain_unchanged_filter_hero_across_sibling_hover() {
    let html = r#"<style>
        html, body { margin:0; background:#234; }
        #hero { position:absolute; left:16px; top:16px; width:96px; height:64px;
            background:#f80; filter:blur(3px); }
        #card { position:absolute; left:600px; top:16px; width:40px; height:40px;
            background:blue; }
        #card:hover { background:red; }
        </style><div id="hero"></div><div id="card"></div>"#;
    for scale in [1.0, 2.0] {
        let mut renderer = Renderer::new();
        renderer.use_tiles = true;
        let mut doc = renderer.load_html_vp(html, 1200.0, 180.0);
        let card = doc.get_element_by_id("card").unwrap();
        let mut actual = Pixmap::new((1200.0 * scale) as u32, (180.0 * scale) as u32).unwrap();
        renderer.render(&mut doc, &mut actual, scale);
        assert!(
            renderer.paint_segments.is_none(),
            "exercise the global tile fallback"
        );
        assert!(renderer.retained_isolated_picture.is_none());
        for hovered in [card, 0, card, 0] {
            let generation = renderer.tile_manager.generation;
            let hero = renderer.tile_manager.tiles[&(0, 0)].pixmap.data().to_vec();
            doc.hovered_box = hovered;
            doc.hover_changed = true;
            renderer.layout_engine().viewport_h = 180.0;
            renderer.layout_engine().layout(&mut doc, 1200.0);
            renderer.invalidate_display_list();
            renderer.render(&mut doc, &mut actual, scale);
            assert_eq!(
                generation, renderer.tile_manager.generation,
                "sibling hover must not invalidate every global tile"
            );
            assert_eq!(hero, renderer.tile_manager.tiles[&(0, 0)].pixmap.data());
            let retained = actual.data().to_vec();
            renderer.tile_manager.invalidate_all();
            renderer.render(&mut doc, &mut actual, scale);
            assert_eq!(
                retained,
                actual.data(),
                "retained vs cold DPR={scale}, hovered={hovered}"
            );
        }
    }
}

#[test]
fn tiled_blurred_image_crosses_512_boundaries_without_sampling_seams() {
    // Independently measured plain-gradient tile/halo phase error is <=1.
    // Permit it only in the gradient backdrop, never in the filtered bitmap.
    const MAX_BACKEND_GRADIENT_PHASE_ERROR: u8 = 1;
    let html = "<style>html,body{margin:0;background:white}\
        #holder{position:absolute;left:635px;top:302px;width:580px;height:288px}\
        #wrapper{position:relative;width:100%;height:100%;overflow:hidden}\
        #inner{position:absolute;inset:0;overflow:hidden}\
        #image{width:100%;height:100%;filter:blur(20px);transform:scale(1.01)}\
        #neighbor{position:absolute;left:400px;top:400px;width:80px;height:80px;background:blue}\
        #neighbor:hover{background:red}</style>\
        <div id=holder><div id=wrapper><div id=inner><img id=image width=580 height=288></div></div></div>\
        <div id=neighbor></div>";
    for background in ["white", "linear-gradient(125deg,#357cbb,#dc9c42)"] {
    let html = html.replace("background:white", &format!("background:{background}"));
    for scale in [1.0, 2.0] {
        let mut renderer = Renderer::new();
        renderer.use_tiles = true;
        let mut doc = renderer.load_html_vp(&html, 1280.0, 650.0);
        let image = doc.get_element_by_id("image").unwrap();
        let node = doc.find_webcore_mut(image).unwrap();
        let bytes: Vec<_> = (0..288).flat_map(|y| (0..580).flat_map(move |x| {
            [((x / 23) % 2 * 140 + 30) as u8, ((y / 19) % 2 * 150 + 40) as u8, 90, 255]
        })).collect();
        node.image_data = Some(std::sync::Arc::new(bytes));
        node.image_width = 580;
        node.image_height = 288;
        node.image_data_width = 580;
        node.image_data_height = 288;
        let neighbor = doc.get_element_by_id("neighbor").unwrap();
        let mut actual = Pixmap::new((1280.0 * scale) as u32, (650.0 * scale) as u32).unwrap();
        for hovered in [0, neighbor, 0, neighbor, 0] {
            doc.hovered_box = hovered;
            doc.hover_changed = true;
            renderer.layout_engine().layout(&mut doc, 1280.0);
            renderer.invalidate_display_list();
            renderer.render(&mut doc, &mut actual, scale);
            let mut expected = actual.clone();
            expected.fill(renderer.canvas_background);
            display_list_replay::replay_with_scroll(
                renderer.cached_display_list.as_ref().unwrap(), &mut expected, scale,
                &mut renderer.font_system, &mut renderer.swash_cache, doc.scroll_x, doc.scroll_y);
            let mut max_error = [[0_u8; 4]; 2];
            let mut differences = [0_usize; 2];
            for (index, (a, b)) in actual.data().chunks_exact(4).zip(expected.data().chunks_exact(4)).enumerate() {
                let x = (index % actual.width() as usize) as f32 / scale;
                let y = (index / actual.width() as usize) as f32 / scale;
                let region = usize::from(x >= 635.0 && x < 1215.0 && y >= 302.0 && y < 590.0);
                differences[region] += usize::from(a != b);
                for channel in 0..4 {
                    max_error[region][channel] = max_error[region][channel].max(a[channel].abs_diff(b[channel]));
                }
            }
            println!("filtered-bitmap backdrop={background} DPR={scale} hovered={hovered} differing_pixels_outside_inside={differences:?} max_rgba_error_outside_inside={max_error:?}");
            assert_eq!(max_error[1], [0; 4], "filtered image must match exactly");
            if background == "white" {
                assert_eq!(max_error[0], [0; 4], "flat backdrop must match exactly");
            } else {
                assert!(max_error[0][..3].iter().all(|error| *error <= MAX_BACKEND_GRADIENT_PHASE_ERROR),
                    "gradient backdrop RGB error: {:?}", max_error[0]);
                assert_eq!(max_error[0][3], 0, "opaque gradient backdrop alpha must match exactly");
            }
        }
    }
    }
}

#[test]
fn retained_picture_native_smoke_fixture_reuses_fractional_translation() {
    // Same styles as /tmp/rune-retained-text.html; the id only locates the node.
    let html = r#"<!doctype html><html><head><meta charset="utf-8"><style>
        html,body { margin:0; width:100%; height:100%; overflow:hidden; background:#202428; }
        .picture { position:absolute; left:180px; top:180px; width:320px; height:120px;
            overflow:hidden; color:#153f43; background:#f4f7f8; padding:20px;
            font:32px sans-serif; animation:drift 3s linear infinite alternate; }
        @keyframes drift { from {transform:translateX(0px);} to {transform:translateX(180px);} }
        </style></head><body><div class="picture" id="picture">Retained glyphs</div></body></html>"#;
    for scale in [1.0, 2.0] {
        let mut renderer = Renderer::new();
        renderer.use_tiles = true;
        let mut doc = renderer.load_html_vp(html, 1024.0, 768.0);
        let id = doc.get_element_by_id("picture").unwrap();
        renderer.set_retained_pictures_native(true);
        let mut target = Pixmap::new((1024.0 * scale) as u32, (768.0 * scale) as u32).unwrap();
        let mut first_picture: Option<accelerate::PictureLayer> = None;
        let mut first_base: Option<Pixmap> = None;
        let mut first_base_identity: Option<std::sync::Arc<Pixmap>> = None;
        for x in [0.0, 12.25, 24.125] {
            doc.animation_overrides
                .insert(id, vec![("transform".into(), format!("translateX({x}px)"))]);
            renderer.render(&mut doc, &mut target, scale);
            let pictures = renderer.take_retained_pictures();
            assert_eq!(
                pictures.len(),
                1,
                "real smoke must activate at DPR={scale}, x={x}"
            );
            let immutable_base = renderer
                .retained_picture_base()
                .expect("exported prefix identity");
            if let Some(first) = &first_base_identity {
                assert!(
                    std::sync::Arc::ptr_eq(first, &immutable_base),
                    "transform-only frames must preserve prefix identity"
                );
            } else {
                first_base_identity = Some(immutable_base);
            }
            let mut composed = target.clone();
            assert!(accelerate::draw_pictures(&mut composed, &pictures, scale));
            assert_ne!(
                target.data(),
                composed.data(),
                "glyph picture must not be in the base too"
            );
            if let Some(first) = &first_picture {
                assert!(std::sync::Arc::ptr_eq(
                    first.surface.pixels(),
                    pictures[0].surface.pixels()
                ));
                let mut reference_picture = first.clone();
                reference_picture.transform[4] += x;
                let mut reference = first_base.as_ref().unwrap().clone();
                assert!(accelerate::draw_pictures(
                    &mut reference,
                    &[reference_picture],
                    scale
                ));
                assert_eq!(
                    composed.data(),
                    reference.data(),
                    "shared bilinear retained policy DPR={scale}, x={x}"
                );
            } else {
                // At integer phase the opaque path must also match original CPU replay.
                let mut reference = target.clone();
                reference.fill(renderer.canvas_background);
                let transforms = animation_transform_matrices(
                    &doc.root,
                    &doc.animation_overrides,
                    1024.0,
                    768.0,
                );
                display_list_replay::replay_with_scroll_and_transform_overrides(
                    renderer.cached_display_list.as_ref().unwrap(),
                    &mut reference,
                    scale,
                    &mut renderer.font_system,
                    &mut renderer.swash_cache,
                    doc.scroll_x,
                    doc.scroll_y,
                    &transforms,
                );
                assert_eq!(
                    composed.data(),
                    reference.data(),
                    "opaque alpha-1 parity DPR={scale}"
                );
                first_picture = Some(pictures[0].clone());
                first_base = Some(target.clone());
            }
        }
        assert_eq!(renderer.retained_picture_statistics(), (3, 3, 1, 2));
    }
}

#[cfg(test)]
const RETAINED_SOFTWARE_TEST_HTML: &str = r#"<style>
    html,body { margin:0; width:100%; height:100%; overflow:hidden; background:#202428; }
    #picture { position:absolute; left:32px; top:32px; width:160px; height:64px;
        opacity:.75; transform:translateX(0px); overflow:hidden; padding:8px;
        background:#f4f7f8; color:#153f43; font:16px sans-serif;
        box-shadow:0 4px 7px rgba(0,0,0,.6); }
    </style><div id="picture">Software retained text</div>"#;

#[test]
fn retained_picture_software_matches_native_batch_and_restores_original_cpu() {
    for (scale, zoom) in [(1.0, 1.0), (2.0, 1.0), (2.0, 1.25)] {
        let mut software = Renderer::new();
        let mut native = Renderer::new();
        software.use_tiles = true;
        native.use_tiles = true;
        software.zoom = zoom;
        native.zoom = zoom;
        let mut cpu_doc =
            software.load_html_vp(RETAINED_SOFTWARE_TEST_HTML, 320.0 / zoom, 180.0 / zoom);
        let mut native_doc =
            native.load_html_vp(RETAINED_SOFTWARE_TEST_HTML, 320.0 / zoom, 180.0 / zoom);
        let cpu_id = cpu_doc.get_element_by_id("picture").unwrap();
        let native_id = native_doc.get_element_by_id("picture").unwrap();
        software.set_retained_pictures_software(true);
        native.set_retained_pictures_native(true);
        let mut cpu_frame = Pixmap::new((320.0 * scale) as u32, (180.0 * scale) as u32).unwrap();
        let mut native_frame = cpu_frame.clone();
        for (x, opacity) in [(0.0, "0.75"), (12.25, "0.75"), (24.125, "0.5")] {
            let properties = vec![
                ("transform".into(), format!("translateX({x}px)")),
                ("opacity".into(), opacity.into()),
            ];
            cpu_doc
                .animation_overrides
                .insert(cpu_id, properties.clone());
            native_doc.animation_overrides.insert(native_id, properties);
            software.invalidate_display_list();
            native.invalidate_display_list();
            software.render(&mut cpu_doc, &mut cpu_frame, scale);
            native.render(&mut native_doc, &mut native_frame, scale);
            let pictures = native.take_retained_pictures();
            assert_eq!(pictures.len(), 1);
            assert!(software.take_retained_pictures().is_empty());
            assert!(software.retained_picture_base().is_none());
            assert!(accelerate::draw_pictures(
                &mut native_frame,
                &pictures,
                scale
            ));
            assert_eq!(
                cpu_frame.data(),
                native_frame.data(),
                "shared retained composition DPR={scale}, zoom={zoom}, x={x}"
            );
            if x == 0.0 {
                let mut original = cpu_frame.clone();
                original.fill(software.canvas_background);
                let transforms = animation_transform_matrices(
                    &cpu_doc.root,
                    &cpu_doc.animation_overrides,
                    320.0 / zoom,
                    180.0 / zoom,
                );
                display_list_replay::replay_with_scroll_and_transform_overrides(
                    software.cached_display_list.as_ref().unwrap(),
                    &mut original,
                    scale * zoom,
                    &mut software.font_system,
                    &mut software.swash_cache,
                    cpu_doc.scroll_x,
                    cpu_doc.scroll_y,
                    &transforms,
                );
                assert_eq!(
                    cpu_frame.data(),
                    original.data(),
                    "integer-phase original CPU parity"
                );
            }
        }
        assert_eq!(software.retained_picture_statistics(), (3, 0, 1, 2));
        assert_eq!(native.retained_picture_statistics(), (3, 3, 1, 2));
        assert!(
            software.cached_content_surface.is_none(),
            "software cache needs no extra full-frame backing"
        );
        software.set_retained_pictures_software(false);
        native.set_retained_pictures_native(false);
        software.render(&mut cpu_doc, &mut cpu_frame, scale);
        native.render(&mut native_doc, &mut native_frame, scale);
        assert_eq!(
            cpu_frame.data(),
            native_frame.data(),
            "disabled mode restores original CPU replay"
        );
        assert!(software.retained_isolated_picture.is_none());
    }
}

#[test]
fn retained_picture_affine_software_matches_native_batch_and_restores_cpu() {
    for scale in [1.0, 2.0] {
        let make_renderer = || {
            let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
            fonts.db_mut().set_sans_serif_family("Rune Cache Fixture");
            let mut renderer = Renderer::from_font_system(fonts);
            renderer.use_tiles = true;
            renderer
        };
        let mut software = make_renderer();
        let mut native = make_renderer();
        let mut software_doc = software.load_html_vp(RETAINED_SOFTWARE_TEST_HTML, 320.0, 180.0);
        let mut native_doc = native.load_html_vp(RETAINED_SOFTWARE_TEST_HTML, 320.0, 180.0);
        let software_id = software_doc.get_element_by_id("picture").unwrap();
        let native_id = native_doc.get_element_by_id("picture").unwrap();
        software.set_retained_pictures_software(true);
        native.set_retained_pictures_native(true);
        let mut cpu = Pixmap::new((320.0 * scale) as u32, (180.0 * scale) as u32).unwrap();
        let mut gpu_base = cpu.clone();
        let mut storage = None;
        for transform in [
            "rotate(0deg)",
            "rotate(8deg) scale(1.1)",
            "rotate(-7deg) scale(.9)",
        ] {
            software_doc
                .animation_overrides
                .insert(software_id, vec![("transform".into(), transform.into())]);
            native_doc
                .animation_overrides
                .insert(native_id, vec![("transform".into(), transform.into())]);
            software.invalidate_display_list();
            native.invalidate_display_list();
            software.render(&mut software_doc, &mut cpu, scale);
            native.render(&mut native_doc, &mut gpu_base, scale);
            let pictures = native.take_retained_pictures();
            assert_eq!(
                pictures.len(),
                1,
                "actual HTML affine sample must extract: {transform}"
            );
            assert!(software.take_retained_pictures().is_empty());
            if let Some(previous) = &storage {
                assert!(std::sync::Arc::ptr_eq(
                    previous,
                    pictures[0].surface.pixels()
                ));
            }
            storage = Some(pictures[0].surface.pixels().clone());
            let mut composed = gpu_base.clone();
            assert!(accelerate::draw_pictures(&mut composed, &pictures, scale));
            assert_eq!(
                cpu.data(),
                composed.data(),
                "shared affine CPU/native composition DPR={scale}, {transform}"
            );
        }
        assert_eq!(software.retained_picture_statistics(), (3, 0, 1, 2));
        assert_eq!(native.retained_picture_statistics(), (3, 3, 1, 2));
        software.set_retained_pictures_software(false);
        native.set_retained_pictures_native(false);
        software.render(&mut software_doc, &mut cpu, scale);
        native.render(&mut native_doc, &mut gpu_base, scale);
        assert_eq!(
            cpu.data(),
            gpu_base.data(),
            "default CPU fallback must restore original replay"
        );
        assert!(software.retained_isolated_picture.is_none());
        assert!(native.retained_isolated_picture.is_none());
    }
}

#[test]
fn retained_picture_software_invalidates_content_fonts_clip_and_dpr() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(RETAINED_SOFTWARE_TEST_HTML, 320.0, 180.0);
    let id = doc.get_element_by_id("picture").unwrap();
    doc.animation_overrides
        .insert(id, vec![("transform".into(), "translateX(12.25px)".into())]);
    renderer.set_retained_pictures_software(true);
    let mut frame = Pixmap::new(320, 180).unwrap();
    renderer.render(&mut doc, &mut frame, 1.0);
    assert_eq!(renderer.retained_picture_statistics().2, 1);
    let initial_commands = renderer
        .cached_display_list
        .as_ref()
        .unwrap()
        .commands
        .clone();
    doc.set_text_content(id, "Updated software text");
    renderer.layout_engine().viewport_h = 180.0;
    renderer.layout_engine().layout(&mut doc, 320.0);
    // Layout ticks the animation runtime, which removes synthetic samples for
    // this non-animated fixture. Restore the sample to keep testing retention.
    doc.animation_overrides
        .insert(id, vec![("transform".into(), "translateX(12.25px)".into())]);
    renderer.invalidate_display_list();
    renderer.render(&mut doc, &mut frame, 1.0);
    let updated_commands = &renderer.cached_display_list.as_ref().unwrap().commands;
    assert_ne!(&initial_commands, updated_commands);
    assert!(
        updated_commands.iter().any(|command| matches!(command,
        display_list::PaintCmd::Text { text, .. } if text.contains("Updated"))),
        "public DOM mutation must reach the recorded text before checking cache invalidation"
    );
    assert_eq!(renderer.retained_picture_statistics().2, 2);
    renderer
        .font_system
        .db_mut()
        .set_serif_family("retained-test-missing-serif");
    renderer.invalidate_display_list();
    renderer.render(&mut doc, &mut frame, 1.0);
    assert_eq!(renderer.retained_picture_statistics().2, 3);
    doc.find_webcore_mut(id).unwrap().layout.padding_rect.w -= 4.0;
    renderer.invalidate_display_list();
    renderer.render(&mut doc, &mut frame, 1.0);
    assert_eq!(renderer.retained_picture_statistics().2, 4);
    let mut retina = Pixmap::new(640, 360).unwrap();
    renderer.render(&mut doc, &mut retina, 2.0);
    assert_eq!(renderer.retained_picture_statistics().2, 5);
    assert!(renderer.take_retained_pictures().is_empty());
}

#[test]
fn renderer_fixed_clipped_hover_refreshes_region_before_cache_match_at_dpr() {
    let html = r#"<style>
        html,body { margin:0; background:#203040; }
        html { overflow:hidden; }
        #document { height:800px; background:#304860; }
        #fixed { position:fixed; left:12.25px; top:10.5px;
            width:320px; height:96px; opacity:.65; background:rgba(100,50,180,.4); }
        #clip { position:absolute; left:12.25px; top:8.5px;
            width:120.5px; height:58.25px; overflow:hidden; border-radius:7px; }
        #hover { width:46px; height:24px; background:#2040b4; }
        #hover:hover { background:#b41428; }
        #overlap { position:absolute; left:30.25px; top:12.5px;
            width:60px; height:25px; background:rgba(40,120,180,.3); }
        #static { position:absolute; left:200px; top:20px;
            width:96px; height:32px; background:rgba(160,30,80,.7); }
        </style><div id="document"></div><div id="fixed"><div id="clip">
        <div id="hover"></div><div id="overlap"></div></div><div id="static"></div></div>"#;
    for scale in [1.0, 2.0] {
        let mut renderer = Renderer::from_font_system(webcanvas::fonts::bootstrap_font_system());
        renderer.use_tiles = true;
        renderer.retained_pictures_native = false;
        renderer.retained_pictures_software = false;
        let mut doc = renderer.load_html_vp(html, 512.0, 160.0);
        let hovered = doc.get_element_by_id("hover").unwrap();
        let mut actual = Pixmap::new((512.0 * scale) as u32, (160.0 * scale) as u32).unwrap();
        renderer.render(&mut doc, &mut actual, scale);
        assert!(renderer.paint_segments.as_ref().unwrap().segments.iter()
            .any(|segment| segment.fixed && segment.fixed_surface.is_some()));
        for target in [hovered, 0, hovered] {
            let before = actual.clone();
            doc.hovered_box = target;
            doc.hover_changed = true;
            renderer.layout_engine().viewport_h = 160.0;
            renderer.layout_engine().layout(&mut doc, 512.0);
            renderer.invalidate_display_list();
            compositor::take_fixed_region_statistics_for_test();
            renderer.render(&mut doc, &mut actual, scale);
            let stats = compositor::take_fixed_region_statistics_for_test();
            assert_eq!(stats[1], 1, "DPR={scale}, hover={target}: render must reach regional refresh");
            assert_eq!(stats[2], 0, "DPR={scale}, hover={target}: no full fixed rebuild");
            assert!(stats[3] > 0 && stats[3] < u64::from(actual.width()) * u64::from(actual.height()) / 2);
            assert!(actual.data() != before.data(), "hover must change visible pixels");
            assert!(renderer.paint_segments.as_ref().unwrap().segments.iter().filter(|segment| segment.fixed)
                .all(|segment| segment.fixed_surface.as_ref().is_some_and(|surface| {
                    surface.matches(actual.width(), actual.height(), scale)
                })));
            let retained = actual.clone();
            // Same document/font database; remove all rasters rather than
            // constructing another renderer that could invalidate font caches.
            renderer.invalidate_display_list();
            renderer.paint_segments.as_mut().unwrap().invalidate_all();
            renderer.render(&mut doc, &mut actual, scale);
            let cold_stats = compositor::take_fixed_region_statistics_for_test();
            assert_eq!(cold_stats[1], 0);
            assert!(cold_stats[2] > 0, "reference must regenerate the fixed layer");
            if let Some(index) = retained.data().chunks_exact(4).zip(actual.data().chunks_exact(4))
                .position(|(a, b)| a != b) {
                let at = index * 4;
                panic!("DPR={scale}, hover={target}: pixel ({},{}) {:?} != {:?}",
                    index % actual.width() as usize, index / actual.width() as usize,
                    &retained.data()[at..at + 4], &actual.data()[at..at + 4]);
            }
        }
    }
}

#[test]
fn renderer_font_database_change_does_not_retain_equal_segment_commands() {
    let mut renderer = Renderer::new();
    renderer.use_tiles = true;
    let mut doc = renderer.load_html_vp(
        r#"<style>
        html,body { margin:0; background:#202428; }
        div { color:white; font:16px sans-serif; }
        #fixed { position:fixed; left:20px; top:40px; }
        </style><div>Document text</div><div id="fixed">Fixed text</div>"#,
        320.0,
        180.0,
    );
    let mut frame = Pixmap::new(320, 180).unwrap();
    renderer.render(&mut doc, &mut frame, 1.0);
    let commands = renderer
        .cached_display_list
        .as_ref()
        .unwrap()
        .commands
        .clone();
    let old_generation = renderer.cached_tile_paint_key.unwrap().0;
    let poison = tiny_skia::Color::from_rgba8(255, 0, 255, 255);
    let segments = renderer
        .paint_segments
        .as_mut()
        .expect("fixed and document segments");
    assert!(
        segments
            .segments
            .iter()
            .any(|segment| !segment.tiles.tiles.is_empty())
    );
    assert!(
        segments
            .segments
            .iter()
            .any(|segment| segment.fixed_surface.is_some())
    );
    for segment in &mut segments.segments {
        for tile in segment.tiles.tiles.values_mut() {
            tile.pixmap.fill(poison);
        }
        if let Some(surface) = &mut segment.fixed_surface {
            surface.image.fill(poison);
        }
    }
    renderer
        .font_system
        .db_mut()
        .set_serif_family("retained-renderer-font-change");
    assert_ne!(
        old_generation,
        isolated_picture_font_generation(&renderer.font_system)
    );
    renderer.invalidate_display_list();
    renderer.render(&mut doc, &mut frame, 1.0);
    assert_eq!(
        commands,
        renderer.cached_display_list.as_ref().unwrap().commands,
        "font source metadata changed without a paint-command change"
    );
    assert!(
        frame
            .pixels()
            .iter()
            .all(|pixel| pixel.red() != 255 || pixel.green() != 0 || pixel.blue() != 255),
        "equal commands must not retain poisoned document tiles or fixed surfaces across font changes"
    );
}

#[test]
#[ignore = "global profiler counters: run this test alone"]
fn retained_picture_software_warm_frames_do_not_raster_text_or_shadow() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(RETAINED_SOFTWARE_TEST_HTML, 320.0, 180.0);
    let id = doc.get_element_by_id("picture").unwrap();
    renderer.set_retained_pictures_software(true);
    let mut frame = Pixmap::new(640, 360).unwrap();
    doc.animation_overrides
        .insert(id, vec![("transform".into(), "translateX(0px)".into())]);
    crate::profile::enable();
    renderer.render(&mut doc, &mut frame, 2.0);
    let cold = crate::profile::snapshot();
    let text = crate::profile::Phase::RasterText as usize;
    let shadow = crate::profile::Phase::RasterShadowBuild as usize;
    assert!(cold.timings[text].count > 0);
    assert!(cold.timings[shadow].count > 0);
    for transform in [
        "translateX(12.25px)",
        "translateX(24.125px) rotate(8deg) scale(1.1)",
        "translateX(33.75px) rotate(-7deg) scale(.9)",
        "translateX(60.5px) rotate(4deg)",
    ] {
        doc.animation_overrides
            .insert(id, vec![("transform".into(), transform.into())]);
        renderer.invalidate_display_list();
        renderer.render(&mut doc, &mut frame, 2.0);
    }
    let warm = crate::profile::snapshot();
    assert_eq!(warm.timings[text].count, cold.timings[text].count);
    assert_eq!(warm.timings[shadow].count, cold.timings[shadow].count);
    assert_eq!(renderer.retained_picture_statistics(), (5, 0, 1, 4));
    eprintln!(
        "affine warm frames: text rasters {} -> {}, shadow builds {} -> {}, retained {:?}",
        cold.timings[text].count,
        warm.timings[text].count,
        cold.timings[shadow].count,
        warm.timings[shadow].count,
        renderer.retained_picture_statistics()
    );
}

#[test]
fn renderer_idle_ready_font_waits_for_atomic_geometry_commit() {
    let html = "<style>body{margin:0}p{font-family:'Delayed Font','Rune Cache Fixture';font-size:20px;line-height:24px}</style><p id=text>WWii 123 <span>WWii 123</span></p>";
    let mut renderer = Renderer::new();
    renderer.font_system = crate::layout::inline_layout::cache_test_font_system(true);
    let mut doc = renderer.load_html_vp(html, 320.0, 240.0);
    let id = doc.get_element_by_id("text").unwrap();
    let generation = doc.layout_generation;
    let style = doc.get_node(id).unwrap().style.clone();
    let faces = renderer.font_system.db().len();
    let database_fingerprint = svg_raster_cache::font_fingerprint(Some(&renderer.font_system));
    let now = std::time::Instant::now();
    renderer.last_resource_relayout = Some(now + std::time::Duration::from_secs(1));
    renderer.layout_engine().queue_ready_font_for_test(
        crate::css::FontFaceDecl {
            family: "Delayed Font".into(),
            ..Default::default()
        },
        include_bytes!("../tests/fixtures/fonts/roboto-v20-latin-regular.eot").to_vec(),
    );
    assert_eq!(
        renderer.commit_idle_layout_and_fonts(&mut doc, 320.0, 240.0, now, false, true),
        (false, false)
    );
    assert_eq!(renderer.font_system.db().len(), faces);
    assert_eq!(
        database_fingerprint,
        svg_raster_cache::font_fingerprint(Some(&renderer.font_system)),
        "deferred local database contents and immutable source identities must not change"
    );
    assert_eq!(doc.layout_generation, generation);
    assert!(renderer.layout_engine().has_pending_fonts());
    renderer.last_resource_relayout = Some(now - std::time::Duration::from_millis(33));
    // Scroll-priority updates still defer both installation and geometry.
    assert_eq!(
        renderer.commit_idle_layout_and_fonts(&mut doc, 320.0, 240.0, now, false, false),
        (false, false)
    );
    assert_eq!(renderer.font_system.db().len(), faces);
    let committed_at = std::time::Instant::now();
    assert_eq!(
        renderer.commit_idle_layout_and_fonts(&mut doc, 320.0, 240.0, committed_at, false, true),
        (true, true)
    );
    assert!(renderer.font_system.db().len() > faces);
    assert_eq!(doc.layout_generation, generation + 1);
    assert!(
        std::sync::Arc::ptr_eq(&style, &doc.get_node(id).unwrap().style),
        "font-only commit must not recascade"
    );
    assert!(!doc.style_dirty);
    assert!(!doc.has_dirty_layout());
    assert!(!renderer.pending_resource_relayout);
    assert!(renderer.last_resource_relayout.unwrap() >= committed_at);
    assert_eq!(
        renderer.commit_idle_layout_and_fonts(
            &mut doc,
            320.0,
            240.0,
            std::time::Instant::now(),
            false,
            true
        ),
        (false, false)
    );
    assert_eq!(doc.layout_generation, generation + 1);

    let mut fresh = crate::html::parse_html(html);
    let mut engine = crate::layout::LayoutEngine::new();
    engine.font_system = Some(&mut renderer.font_system);
    engine.viewport_h = 240.0;
    engine.layout(&mut fresh, 320.0);
    let mut actual = Pixmap::new(320, 240).unwrap();
    let mut reference = actual.clone();
    renderer.invalidate_display_list();
    renderer.render(&mut doc, &mut actual, 1.0);
    renderer.invalidate_display_list();
    renderer.render(&mut fresh, &mut reference, 1.0);
    assert_eq!(
        actual.data(),
        reference.data(),
        "committed font geometry and glyph origins must match fresh layout"
    );
}

#[test]
fn renderer_idle_explicit_style_layout_consumes_ready_font_batch() {
    let mut renderer = Renderer::new();
    renderer.font_system = crate::layout::inline_layout::cache_test_font_system(true);
    let mut doc = renderer.load_html_vp(
        r#"<p id=text style="font-family:'Delayed Font'">WWii 123</p>"#,
        320.0,
        240.0,
    );
    let id = doc.get_element_by_id("text").unwrap();
    let faces = renderer.font_system.db().len();
    let now = std::time::Instant::now();
    renderer.last_resource_relayout = Some(now + std::time::Duration::from_secs(1));
    renderer.pending_resource_relayout = true;
    renderer.layout_engine().queue_ready_font_for_test(
        crate::css::FontFaceDecl {
            family: "Delayed Font".into(),
            ..Default::default()
        },
        include_bytes!("../tests/fixtures/fonts/roboto-v20-latin-regular.eot").to_vec(),
    );
    doc.set_attribute(id, "style", "font-family:'Delayed Font';color:blue");
    assert!(doc.style_dirty);
    assert_eq!(
        renderer.commit_idle_layout_and_fonts(&mut doc, 320.0, 240.0, now, true, true),
        (true, true)
    );
    assert!(renderer.font_system.db().len() > faces);
    assert_eq!(doc.get_node(id).unwrap().style.color, Color::rgb(0, 0, 255));
    assert!(!renderer.pending_resource_relayout);
    assert!(!doc.style_dirty);
    let generation = doc.layout_generation;
    assert_eq!(
        renderer.commit_idle_layout_and_fonts(
            &mut doc,
            320.0,
            240.0,
            std::time::Instant::now(),
            false,
            true
        ),
        (false, false)
    );
    assert_eq!(doc.layout_generation, generation);
}

#[test]
#[ignore = "changes global font-cache revision: run this test alone"]
fn retained_picture_explicit_font_revision_rebuilds_equal_metadata() {
    let mut renderer = Renderer::new();
    renderer.font_system = crate::layout::inline_layout::cache_test_font_system(true);
    let mut doc = renderer.load_html_vp(RETAINED_SOFTWARE_TEST_HTML, 320.0, 180.0);
    let id = doc.get_element_by_id("picture").unwrap();
    doc.animation_overrides
        .insert(id, vec![("transform".into(), "translateX(12.25px)".into())]);
    renderer.set_retained_pictures_software(true);
    let mut frame = Pixmap::new(320, 180).unwrap();
    renderer.render(&mut doc, &mut frame, 1.0);
    let metadata = svg_raster_cache::font_fingerprint(Some(&renderer.font_system));
    let generation = isolated_picture_font_generation(&renderer.font_system);
    let commands = renderer
        .cached_display_list
        .as_ref()
        .unwrap()
        .commands
        .clone();
    crate::layout::inline_layout::clear_font_family_caches();
    assert_eq!(
        metadata,
        svg_raster_cache::font_fingerprint(Some(&renderer.font_system))
    );
    assert_ne!(
        generation,
        isolated_picture_font_generation(&renderer.font_system)
    );
    renderer.render(&mut doc, &mut frame, 1.0);
    assert_eq!(
        commands,
        renderer.cached_display_list.as_ref().unwrap().commands
    );
    assert_eq!(renderer.retained_picture_statistics(), (2, 0, 2, 0));
}

#[test]
fn renderer_supplied_fonts_preserve_usable_defaults_and_render_immediately() {
    let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
    fonts.db_mut().set_sans_serif_family("Rune Cache Fixture");
    let ids = fonts.db().faces().map(|face| face.id).collect::<Vec<_>>();
    let text = "WWii 123";
    let default_face = fonts
        .db()
        .query(&fontdb::Query {
            families: &[cosmic_text::Family::SansSerif],
            ..fontdb::Query::default()
        })
        .expect("supplied default family must resolve to a real face");
    assert_eq!(
        fonts.db().with_face_data(default_face, |data, index| {
            let font = swash::FontRef::from_index(data, index as usize).unwrap();
            text.chars()
                .all(|character| font.charmap().map(character) != 0)
        }),
        Some(true),
        "default face must cover the actual test text, not only advertise a family"
    );
    let mut renderer = Renderer::from_font_system(fonts);
    assert_eq!(
        renderer
            .font_system
            .db()
            .family_name(&cosmic_text::Family::SansSerif),
        "Rune Cache Fixture"
    );
    assert_eq!(
        renderer
            .font_system
            .db()
            .faces()
            .map(|face| face.id)
            .collect::<Vec<_>>(),
        ids
    );
    let mut doc = renderer.load_html_vp(
        "<style>body{margin:0;font-family:sans-serif}</style>WWii 123",
        240.0,
        100.0,
    );
    let mut image = Pixmap::new(240, 100).unwrap();
    renderer.render(&mut doc, &mut image, 1.0);
    assert!(
        image
            .pixels()
            .iter()
            .any(|pixel| pixel.red() != 255 || pixel.green() != 255 || pixel.blue() != 255)
    );
    assert!(!renderer.system_font_reflow_pending);
}

#[test]
fn renderer_system_font_reflow_commits_before_paint_and_preserves_page_faces() {
    let html = "<style>body{margin:0}p{font-family:'System Arriving','Rune Cache Fixture';font-size:20px;line-height:24px}</style><p id=text>WWii 123</p>";
    let mut renderer =
        Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(true));
    let mut doc = renderer.load_html_vp(html, 320.0, 160.0);
    let id = doc.get_element_by_id("text").unwrap();
    let style = doc.get_node(id).unwrap().style.clone();
    let generation = doc.layout_generation;
    let page_faces = renderer
        .font_system
        .db()
        .faces()
        .map(|face| face.id)
        .collect::<Vec<_>>();
    // Deterministic worker completion: append a real arriving face, without
    // consulting or initializing the process-wide system-font baseline.
    let incoming = crate::layout::inline_layout::cache_test_font_system(false);
    let mut face = incoming.db().faces().next().unwrap().clone();
    face.id = fontdb::ID::dummy();
    face.families = vec![(
        "System Arriving".into(),
        fontdb::Language::English_UnitedStates,
    )];
    renderer.font_system.db_mut().push_face_info(face);
    crate::layout::inline_layout::clear_font_family_caches();
    renderer.system_font_reflow_pending = true;
    renderer.invalidate_display_list();
    let mut image = Pixmap::new(320, 160).unwrap();
    renderer.render(&mut doc, &mut image, 1.0);
    assert_eq!(doc.layout_generation, generation + 1);
    assert!(std::sync::Arc::ptr_eq(
        &style,
        &doc.get_node(id).unwrap().style
    ));
    assert!(!renderer.system_font_reflow_pending);
    for face in page_faces {
        assert!(renderer.font_system.db().face(face).is_some());
    }
    let mut fresh = crate::html::parse_html(html);
    let mut engine = crate::layout::LayoutEngine::new();
    engine.font_system = Some(&mut renderer.font_system);
    engine.viewport_h = 160.0;
    engine.layout(&mut fresh, 320.0);
    let mut reference = Pixmap::new(320, 160).unwrap();
    renderer.invalidate_display_list();
    renderer.render(&mut fresh, &mut reference, 1.0);
    assert_eq!(image.data(), reference.data());
    renderer.render(&mut doc, &mut image, 1.0);
    assert_eq!(
        doc.layout_generation,
        generation + 1,
        "one baseline completion must not repeatedly relayout"
    );
}

#[test]
fn renderer_ready_constructor_matches_complete_sync_fonts() {
    let synchronous = Renderer::new();
    let ready = Renderer::try_new().expect("synchronous discovery has published complete fonts");
    assert_eq!(synchronous.font_system.locale(), ready.font_system.locale());
    assert_eq!(
        synchronous
            .font_system
            .db()
            .faces()
            .map(|face| face.id)
            .collect::<Vec<_>>(),
        ready
            .font_system
            .db()
            .faces()
            .map(|face| face.id)
            .collect::<Vec<_>>()
    );
    for family in [
        cosmic_text::Family::Serif,
        cosmic_text::Family::SansSerif,
        cosmic_text::Family::Monospace,
        cosmic_text::Family::Cursive,
        cosmic_text::Family::Fantasy,
    ] {
        assert_eq!(
            synchronous.font_system.db().family_name(&family),
            ready.font_system.db().family_name(&family)
        );
    }
    assert!(!ready.retained_pictures_native);
    assert!(!ready.retained_pictures_software);
    assert_eq!(ready.retained_picture_statistics(), (0, 0, 0, 0));
}

#[test]
#[ignore = "explicit process-wide font invalidation assertions: run this test alone"]
fn retained_picture_unrelated_renderer_construction_preserves_parent_rasters() {
    for scale in [1.0, 2.0] {
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        fonts.db_mut().set_sans_serif_family("Rune Cache Fixture");
        let mut parent = Renderer::from_font_system(fonts);
        parent.set_retained_pictures_native(true);
        let mut doc = parent.load_html_vp(RETAINED_SOFTWARE_TEST_HTML, 320.0, 180.0);
        let picture_id = doc.get_element_by_id("picture").unwrap();
        doc.animation_overrides.insert(
            picture_id,
            vec![("transform".into(), "translateX(0px)".into())],
        );
        let mut frame = Pixmap::new((320.0 * scale) as u32, (180.0 * scale) as u32).unwrap();
        parent.render(&mut doc, &mut frame, scale);
        let before = parent.retained_picture_statistics();
        assert_eq!(before, (1, 1, 1, 0));
        let pixels = parent.take_retained_pictures()[0].surface.pixels().clone();
        let prefix = parent.retained_picture_base().unwrap();
        let metadata = svg_raster_cache::font_fingerprint(Some(&parent.font_system));
        let shaping = crate::layout::inline_layout::font_cache_scope(&parent.font_system);
        let paint = isolated_picture_font_generation(&parent.font_system);
        let _unrelated = Renderer::new();
        assert_eq!(
            metadata,
            svg_raster_cache::font_fingerprint(Some(&parent.font_system))
        );
        assert_ne!(
            shaping,
            crate::layout::inline_layout::font_cache_scope(&parent.font_system)
        );
        assert_eq!(paint, isolated_picture_font_generation(&parent.font_system));
        parent.invalidate_display_list();
        parent.render(&mut doc, &mut frame, scale);
        let after = parent.retained_picture_statistics();
        eprintln!("parent DPR={scale}: before={before:?}, after unrelated constructor={after:?}");
        assert_eq!(after, (2, 2, 1, 1));
        assert!(std::sync::Arc::ptr_eq(
            &pixels,
            parent.take_retained_pictures()[0].surface.pixels()
        ));
        assert!(std::sync::Arc::ptr_eq(
            &prefix,
            &parent.retained_picture_base().unwrap()
        ));
        let _ready = Renderer::try_new().unwrap();
        let _streaming = Renderer::new_streaming_fonts();
        parent.invalidate_display_list();
        parent.render(&mut doc, &mut frame, scale);
        assert_eq!(parent.retained_picture_statistics(), (3, 3, 1, 2));
        crate::layout::inline_layout::clear_font_family_caches();
        parent.render(&mut doc, &mut frame, scale);
        let explicitly_invalidated = parent.retained_picture_statistics();
        eprintln!("parent DPR={scale}: after explicit clear={explicitly_invalidated:?}");
        assert_eq!(explicitly_invalidated, (4, 4, 2, 2));
        assert!(!std::sync::Arc::ptr_eq(
            &pixels,
            parent.take_retained_pictures()[0].surface.pixels()
        ));
    }
}

#[test]
#[ignore = "global font paint revision assertions: run this test alone"]
fn renderer_constructor_refreshes_shared_font_cache_revision() {
    let first = Renderer::new();
    let metadata = svg_raster_cache::font_fingerprint(Some(&first.font_system));
    let scope = crate::layout::inline_layout::font_cache_scope(&first.font_system);
    let paint = isolated_picture_font_generation(&first.font_system);
    let _second = Renderer::new();
    assert_eq!(
        metadata,
        svg_raster_cache::font_fingerprint(Some(&first.font_system))
    );
    assert_ne!(
        scope,
        crate::layout::inline_layout::font_cache_scope(&first.font_system),
        "constructor must invalidate aliases and metric/shape bindings even when old DB metadata is unchanged"
    );
    assert_eq!(paint, isolated_picture_font_generation(&first.font_system));
    let scope = crate::layout::inline_layout::font_cache_scope(&first.font_system);
    let _ready = Renderer::try_new().expect("complete system fonts are ready");
    assert_eq!(
        metadata,
        svg_raster_cache::font_fingerprint(Some(&first.font_system))
    );
    assert_ne!(
        scope,
        crate::layout::inline_layout::font_cache_scope(&first.font_system),
        "ready-only construction must perform the same font-cache invalidation"
    );
    assert_eq!(paint, isolated_picture_font_generation(&first.font_system));
}

#[test]
#[ignore = "global profiler and font paint revision assertions: run this test alone"]
fn renderer_unrelated_constructor_retains_normal_tiles_and_fixed_segments() {
    for fixed in [false, true] {
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        fonts.db_mut().set_sans_serif_family("Rune Cache Fixture");
        let mut parent = Renderer::from_font_system(fonts);
        parent.use_tiles = true;
        let overlay = if fixed {
            "<div style='position:fixed;left:20px;top:40px'>Fixed text</div>"
        } else {
            ""
        };
        let html = format!(
            "<style>html,body{{margin:0;background:#202428;font:16px sans-serif;color:white}}</style><div>Document text</div>{overlay}"
        );
        let mut doc = parent.load_html_vp(&html, 320.0, 180.0);
        let mut image = Pixmap::new(320, 180).unwrap();
        crate::profile::enable();
        parent.render(&mut doc, &mut image, 1.0);
        assert_eq!(parent.paint_segments.is_some(), fixed);
        let original = image.clone();
        let before = crate::profile::snapshot();
        let key = parent.cached_tile_paint_key;
        let tile_generation = parent.tile_manager.generation;
        let _unrelated = Renderer::new();
        parent.invalidate_display_list();
        parent.render(&mut doc, &mut image, 1.0);
        let after = crate::profile::snapshot();
        assert_eq!(key, parent.cached_tile_paint_key);
        for phase in [
            crate::profile::Phase::RasterText,
            crate::profile::Phase::TileRaster,
        ] {
            assert_eq!(
                before.timings[phase as usize].count, after.timings[phase as usize].count,
                "unchanged parent fixed={fixed} must retain {phase:?}"
            );
        }
        if !fixed {
            assert_eq!(tile_generation, parent.tile_manager.generation);
        }
        assert_eq!(original.data(), image.data());
    }
}

#[test]
fn renderer_new_document_load_entries_discard_previous_font_requests() {
    for entry in 0..4 {
        let mut renderer = Renderer::new();
        renderer.font_system = crate::layout::inline_layout::cache_test_font_system(true);
        let mut first = renderer.load_html_with_base(
            "<p>Document A</p>",
            "https://example.test/a",
            320.0,
            180.0,
        );
        renderer.layout_engine().queue_ready_font_for_test(
            crate::css::FontFaceDecl {
                family: "Queued Font From A".into(),
                ..Default::default()
            },
            include_bytes!("../tests/fixtures/fonts/roboto-v20-latin-regular.eot").to_vec(),
        );
        assert!(renderer.layout_engine().has_pending_fonts());
        renderer.layout_engine().layout(&mut first, 360.0);
        assert!(
            renderer.layout_engine().has_pending_fonts(),
            "ordinary relayout must preserve document A requests"
        );
        let faces = renderer.font_system.db().len();
        let source_fingerprint = svg_raster_cache::font_fingerprint(Some(&renderer.font_system));
        let sheet_loader: std::sync::Arc<dyn Fn(&str) -> Result<String, String> + Send + Sync> =
            std::sync::Arc::new(|_| Err("fixture has no external stylesheets".into()));
        let html = "<p id=b>Document B</p>";
        let second = match entry {
            0 => renderer.load_html_with_base(html, "https://example.test/b", 320.0, 180.0),
            1 => renderer.load_html_with_base_and_stylesheet_loader(
                html,
                "https://example.test/b",
                320.0,
                180.0,
                sheet_loader,
            ),
            2 => renderer.load_html_with_base_and_stylesheet_loader_css_wait(
                html,
                "https://example.test/b",
                320.0,
                180.0,
                sheet_loader,
                std::time::Duration::ZERO,
            ),
            _ => renderer.load_html_with_base_and_resource_loaders_css_wait(
                html,
                "https://example.test/b",
                320.0,
                180.0,
                sheet_loader,
                None,
                None,
                false,
                std::time::Duration::ZERO,
            ),
        };
        assert!(second.get_element_by_id("b").is_some());
        assert!(
            !renderer.layout_engine().has_pending_fonts(),
            "load entry {entry} must discard A's result channel"
        );
        assert!(
            !renderer
                .layout_engine()
                .poll_pending_fonts_budgeted(8, std::time::Duration::ZERO)
        );
        assert_eq!(faces, renderer.font_system.db().len());
        assert_eq!(
            source_fingerprint,
            svg_raster_cache::font_fingerprint(Some(&renderer.font_system))
        );
        assert!(
            renderer
                .font_system
                .db()
                .query(&fontdb::Query {
                    families: &[fontdb::Family::Name("Queued Font From A")],
                    ..Default::default()
                })
                .is_none(),
            "old queued font must not install into document B"
        );
    }
}

fn native_control_text_rect(node: &WebCore) -> Rect {
    let rect = native_control_content_rect(node);
    if node.tag == "input"
        && node.attributes.get("type").is_some_and(|kind| {
            crate::widgets::DateKind::for_input(crate::html::forms::normalized_input_type(kind)).is_some()
        })
    {
        crate::widgets::DateField::text_rect(rect)
    } else {
        rect
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct NativeControlPaintState {
    node_id: u32,
    value_hash: u64,
    selection: Option<(usize, usize)>,
    scroll_bits: (u32, u32),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct NativeControlStatePaint {
    pub node_id: u32,
    pub before: std::sync::Arc<ComputedStyle>,
    pub border_rect: Rect,
    pub content_rect: Rect,
}

pub(crate) fn ordinary_hover_context_supported(node: &WebCore) -> bool {
    let style = &node.style;
    let rare = style.rare();
    node.shadow_root.is_none()
        && matches!(style.position, Position::Static | Position::Relative)
        && style.float == Float::None
        && style.visibility && style.opacity == 1.0
        && !style.has_transform() && !style.will_change_transform
        && (style.perspective.is_empty() || style.perspective == "none")
        && (style.transform_style_3d.is_empty() || style.transform_style_3d == "flat")
        && style.css_filter.ops.is_empty() && rare.filter.is_empty() && rare.backdrop_filter.is_empty()
        && style.mix_blend_mode == MixBlendMode::Normal
        && rare.mask_image_url.is_empty() && rare.mask_gradient.is_none()
        && rare.mask_image_set_source.is_none() && rare.additional_mask_images.is_empty()
        && style.clip_path.kind == ClipPathKind::None && style.clip_rect.is_none()
        && style.overflow_x == Overflow::Visible && style.overflow_y == Overflow::Visible
        && node.layout.scroll_left == 0.0 && node.layout.scroll_top == 0.0
        && !node.has_layout_containment() && !node.has_paint_containment()
        && style.column_count.is_none() && style.column_width == CssLength::Auto
        && style.box_shadow.is_empty() && style.text_shadow.is_empty()
        && style.background_clip != BackgroundClip::Text
        && style.background_image_url.is_empty() && rare.additional_background_layers.is_empty()
        && style.before_content.is_empty() && style.after_content.is_empty()
        && style.before_style.is_none() && style.after_style.is_none()
        && !matches!(node.tag.as_str(), "svg" | "math" | "canvas" | "iframe" | "img"
            | "input" | "textarea" | "select" | "button" | "video" | "audio" | "progress" | "meter")
}

pub(crate) fn ordinary_hover_range_owner_supported(node: &WebCore) -> bool {
    node.node_id != 0 && !matches!(node.tag.as_str(), "html" | "body")
        && matches!(node.used_display(), Display::Block | Display::FlowRoot)
        && (node.style.isolation
            || (node.style.position == Position::Relative && !node.style.z_index_is_auto))
}

#[derive(Default)]
struct NativeControlCommandIndex {
    unsafe_effects: bool,
    controls: std::collections::HashMap<u32, NativeControlCommandLocation>,
}

struct NativeControlCommandLocation {
    command: usize,
    segments: Vec<(usize, usize)>,
    rect: Rect,
    fixed: bool,
    eligible: bool,
    progress_geometry: Option<NativeProgressCommandGeometry>,
}

#[derive(Clone)]
struct NativeProgressTransformContext {
    to_document: tiny_skia::Transform,
    commands: Vec<(usize, [f32; 6])>,
}

impl NativeProgressTransformContext {
    fn new(commands: &[(usize, [f32; 6])]) -> Option<Self> {
        let mut to_document = tiny_skia::Transform::identity();
        for &(_, matrix) in commands {
            if !matrix.iter().all(|value| value.is_finite()) { return None; }
            to_document = to_document.pre_concat(tiny_skia::Transform::from_row(
                matrix[0], matrix[1], matrix[2], matrix[3], matrix[4], matrix[5]));
        }
        if ![to_document.sx, to_document.ky, to_document.kx, to_document.sy,
            to_document.tx, to_document.ty].iter().all(|value| value.is_finite())
            || to_document.invert().is_none()
        { return None; }
        Some(Self { to_document, commands: commands.to_vec() })
    }

    fn matches(&self, commands: &[display_list::PaintCmd]) -> bool {
        self.commands.iter().all(|(position, matrix)| matches!(commands.get(*position),
            Some(display_list::PaintCmd::PushTransform { transform, .. }) if transform == matrix))
    }
}

struct NativeProgressCommandGeometry {
    local_rect: Rect,
    context: NativeProgressTransformContext,
    segment_contexts: Vec<NativeProgressTransformContext>,
}

/// Complete Gauge support in document CSS pixels, not a clipped scheduling rect.
struct NativeProgressPaintDamage(Rect);

impl NativeProgressCommandGeometry {
    fn new(local_rect: Rect, transforms: &[(usize, [f32; 6])]) -> Option<Self> {
        if local_rect.w <= 0.0 || local_rect.h <= 0.0
            || ![local_rect.x, local_rect.y, local_rect.right(), local_rect.bottom()]
                .iter().all(|value| value.is_finite())
        { return None; }
        Some(Self { local_rect, context: NativeProgressTransformContext::new(transforms)?,
            segment_contexts: Vec::new() })
    }

    fn paint_damage(&self, device_scale: f32) -> Option<NativeProgressPaintDamage> {
        if !device_scale.is_finite() || device_scale <= 0.0 { return None; }
        // Stroke expands in local space; raster AA expands in device space.
        let local_support = inflate_rect(self.local_rect, crate::widgets::Gauge::BORDER_WIDTH / 2.0);
        let mut corners = [
            tiny_skia::Point::from_xy(local_support.x, local_support.y),
            tiny_skia::Point::from_xy(local_support.right(), local_support.y),
            tiny_skia::Point::from_xy(local_support.x, local_support.bottom()),
            tiny_skia::Point::from_xy(local_support.right(), local_support.bottom()),
        ];
        self.context.to_document.map_points(&mut corners);
        if !corners.iter().all(|point| point.x.is_finite() && point.y.is_finite()) { return None; }
        let support = crate::types::transformed_rect(local_support, self.context.to_document);
        let damage = inflate_rect(support, 1.0 / device_scale);
        (damage.w > 0.0 && damage.h > 0.0
            && [damage.x, damage.y, damage.right(), damage.bottom()]
                .iter().all(|value| value.is_finite()))
            .then_some(NativeProgressPaintDamage(damage))
    }
}

impl NativeControlCommandIndex {
    fn progress_payload_changed(
        &self,
        before: &display_list::DisplayList,
        after: &display_list::DisplayList,
    ) -> bool {
        after.commands.iter().chain(&after.fixed_commands).any(|command| {
            let display_list::PaintCmd::FormElement { tag, node_id, progress_animation, .. } = command
                else { return false; };
            if tag != "progress" { return false; }
            let previous = self.controls.get(node_id)
                .and_then(|location| before.commands.get(location.command));
            match previous {
                Some(display_list::PaintCmd::FormElement {
                    tag, node_id: previous_id, progress_animation: previous_sample, ..
                }) if tag == "progress" && previous_id == node_id => previous_sample != progress_animation,
                _ => progress_animation.is_some(),
            }
        })
    }

    fn build(
        list: &display_list::DisplayList,
        segments: Option<&compositor::PaintSegments>,
    ) -> Self {
        use display_list::PaintCmd;
        let mut index = Self {
            unsafe_effects: !list.fixed_commands.is_empty(),
            ..Self::default()
        };
        let mut transforms = Vec::new();
        let mut fixed_depth = 0usize;
        for (position, command) in list.commands.iter().enumerate() {
            match command {
                PaintCmd::PushFilter { .. } | PaintCmd::BackdropFilter { .. } => {
                    index.unsafe_effects = true
                }
                PaintCmd::PushTransform { transform, .. } => transforms.push((position, *transform)),
                PaintCmd::PopTransform => {
                    transforms.pop();
                }
                PaintCmd::BeginFixedPosition => fixed_depth += 1,
                PaintCmd::EndFixedPosition => fixed_depth = fixed_depth.saturating_sub(1),
                PaintCmd::FormElement { node_id, rect, tag, .. } => {
                    let location = NativeControlCommandLocation {
                        command: position,
                        segments: Vec::new(),
                        rect: *rect,
                        fixed: fixed_depth != 0,
                        eligible: transforms
                            .iter()
                            .all(|(_, m)| *m == [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
                        progress_geometry: if tag == "progress" && fixed_depth == 0 {
                            NativeProgressCommandGeometry::new(*rect, &transforms)
                        } else { None },
                    };
                    match index.controls.entry(*node_id) {
                        std::collections::hash_map::Entry::Vacant(entry) => {
                            entry.insert(location);
                        }
                        // Fragmented/multiple paint instances require separate
                        // coordinate validation; keep the original fallback.
                        std::collections::hash_map::Entry::Occupied(mut entry) => {
                            entry.get_mut().eligible = false;
                            entry.get_mut().progress_geometry = None;
                        }
                    }
                }
                _ => {}
            }
        }
        if let Some(segments) = segments {
            for (segment_index, segment) in segments.segments.iter().enumerate() {
                let mut transforms = Vec::new();
                let mut fixed_depth = 0usize;
                for (command_index, command) in segment.list.commands.iter().enumerate() {
                    match command {
                        PaintCmd::PushTransform { transform, .. } => transforms.push((command_index, *transform)),
                        PaintCmd::PopTransform => { transforms.pop(); }
                        PaintCmd::BeginFixedPosition => fixed_depth += 1,
                        PaintCmd::EndFixedPosition => fixed_depth = fixed_depth.saturating_sub(1),
                        _ => {}
                    }
                    if let PaintCmd::FormElement { node_id, rect, tag, .. } = command {
                        if let Some(location) = index.controls.get_mut(node_id) {
                            location.eligible &= *rect == location.rect;
                            if let Some(geometry) = &mut location.progress_geometry {
                                let context = NativeProgressTransformContext::new(&transforms);
                                if tag == "progress" && *rect == geometry.local_rect
                                    && !segment.fixed && fixed_depth == 0
                                    && context.as_ref().is_some_and(|context|
                                        context.to_document == geometry.context.to_document)
                                {
                                    geometry.segment_contexts.push(context.unwrap());
                                } else {
                                    location.eligible = false;
                                    location.progress_geometry = None;
                                }
                            }
                            location.segments.push((segment_index, command_index));
                        } else {
                            index.unsafe_effects = true;
                        }
                    }
                }
            }
        }
        index
    }
}

fn install_native_progress_samples(list: &mut display_list::DisplayList,
    samples: &std::collections::HashMap<u32, crate::types::native_progress::ProgressAnimationSample>)
{
    for command in list.commands.iter_mut().chain(&mut list.fixed_commands) {
        if let display_list::PaintCmd::FormElement { tag, node_id, progress_animation, .. } = command {
            if tag == "progress" { *progress_animation = samples.get(node_id).copied(); }
        }
    }
}

#[test]
fn native_progress_alternate_document_loaders_reset_clock_and_samples() {
    let mut renderer = Box::new(Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false)));
    let now = std::time::Instant::now();
    for loader in 0..3 {
        let old = renderer.load_html_vp("<body><progress></progress>", 240.0, 160.0);
        assert!(renderer.sample_native_progress_at(&old, now, 240.0, 160.0));
        let old_epoch = renderer.native_progress_epoch.unwrap();
        assert!(!renderer.native_progress_samples.is_empty());
        let css: std::sync::Arc<dyn Fn(&str) -> Result<String, String> + Send + Sync> =
            std::sync::Arc::new(|_| Ok(String::new()));
        let new = match loader {
            0 => renderer.load_html_with_base_and_stylesheet_loader(
                "<body><progress></progress>", "about:new-progress", 240.0, 160.0, css),
            1 => renderer.load_html_with_base_and_stylesheet_loader_css_wait(
                "<body><progress></progress>", "about:new-progress", 240.0, 160.0, css,
                std::time::Duration::ZERO),
            _ => renderer.load_html_with_base_and_resource_loaders_css_wait(
                "<body><progress></progress>", "about:new-progress", 240.0, 160.0, css,
                None, None, false, std::time::Duration::ZERO),
        };
        assert!(renderer.native_progress_epoch.is_none());
        assert!(renderer.native_progress_samples.is_empty());
        assert!(renderer.native_progress_clock.deadline().is_none());
        assert!(renderer.sample_native_progress_at(&new, now, 240.0, 160.0));
        assert_ne!(renderer.native_progress_epoch, Some(old_epoch),
            "loader {loader}: navigation identity must not depend on reused node IDs");
    }
}

#[test]
fn native_progress_partial_samples_match_fresh_pixels_without_layout() {
    use crate::types::native_progress::PROGRESS_ANIMATION_PERIOD;
    for tiled in [false, true] {
        for scale in [1.0, 2.0] {
            for context in ["plain", "surface-edge", "scroller", "fixed", "filter", "vertical-rtl"] {
                let mut renderer = Box::new(Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false)));
                renderer.use_tiles = tiled;
                let owner = match context {
                    "surface-edge" => "margin:0",
                    "scroller" => "height:45px;overflow:auto",
                    "filter" => "filter:blur(2px)",
                    "fixed" => "width:1px;height:1px;overflow:hidden",
                    _ => "",
                };
                let control = match context {
                    "fixed" => "position:fixed;left:30px;top:30px",
                    "vertical-rtl" => "writing-mode:vertical-rl;direction:rtl;width:20px;height:120px",
                    _ => "",
                };
                let before = if context == "scroller" { "<div style='height:80px'></div>" } else { "" };
                let after = if context == "scroller" { "<div style='height:200px'></div>" } else { "" };
                let mut doc = renderer.load_html_vp(&format!(
                    "<style>body{{margin:0;background:white}}#owner{{margin:20px;width:160px;{owner}}}\
                    progress{{display:block;width:120px;height:20px;accent-color:red;{control}}}</style>\
                    <div id=owner>{before}<progress id=g></progress>{after}</div>"), 240.0, 180.0);
                if context == "scroller" {
                    let id = doc.get_element_by_id("owner").unwrap();
                    doc.find_webcore_mut(id).unwrap().layout.scroll_top = 70.0;
                }
                let now = std::time::Instant::now();
                assert!(renderer.sample_native_progress_at(&doc, now, 240.0, 180.0), "{context}");
                let mut actual = Pixmap::new((240.0 * scale) as u32, (180.0 * scale) as u32).unwrap();
                renderer.render(&mut doc, &mut actual, scale);
                let generation = doc.layout_generation;
                let initial = actual.data().to_vec();
                for elapsed in [PROGRESS_ANIMATION_PERIOD / 4, PROGRESS_ANIMATION_PERIOD / 2] {
                    let work = renderer.animation_command_work_for_test();
                    assert!(renderer.sample_native_progress_at(&doc, now + elapsed, 240.0, 180.0));
                    renderer.render(&mut doc, &mut actual, scale);
                    let records = renderer.animation_command_work_for_test()[1] - work[1];
                    assert_eq!(doc.layout_generation, generation, "native animation must not recascade/layout");
                    if matches!(context, "plain" | "surface-edge" | "scroller" | "vertical-rtl") {
                        assert_eq!(records, 0, "{context}, DPR={scale}, tiled={tiled}: patch retained control commands");
                    } else {
                        assert!(records <= 1, "unsupported retained effects may record once, not relayout");
                    }
                    assert!(actual.data() != initial.as_slice(), "{context}: supplied phase must visibly move");
                    let mut expected = actual.clone();
                    // Measure work before this intentionally destructive oracle.
                    renderer.invalidate_display_list();
                    renderer.invalidate_raster_tiles_for_test();
                    renderer.render(&mut doc, &mut expected, scale);
                    let difference = actual.data().chunks_exact(4).zip(expected.data().chunks_exact(4))
                        .enumerate().find(|(_, (a, b))| a != b);
                    assert!(difference.is_none(), "{context}, DPR={scale}, tiled={tiled}: first differing pixel {difference:?}");
                    let work = renderer.animation_command_work_for_test();
                    assert!(!renderer.sample_native_progress_at(&doc, now + elapsed, 240.0, 180.0));
                    renderer.render(&mut doc, &mut expected, scale);
                    assert!(actual.data() == expected.data(), "same-time replay must be immutable");
                    assert_eq!(renderer.animation_command_work_for_test()[1], work[1]);
                }
            }
        }
    }
}

#[test]
fn native_progress_affine_damage_transforms_stroke_before_device_aa() {
    let geometry = NativeProgressCommandGeometry::new(Rect::new(10.0, 20.0, 80.0, 20.0),
        &[(0, [2.0, 0.5, -1.0, 3.0, 40.0, 10.0])]).unwrap();
    for (scale, expected) in [
        (1.0, Rect::new(17.5, 72.25, 185.0, 105.5)),
        (2.0, Rect::new(18.0, 72.75, 184.0, 104.5)),
    ] {
        assert_eq!(geometry.paint_damage(scale).unwrap().0, expected);
    }
    for scale in [0.0, -1.0, f32::NAN, f32::INFINITY] {
        assert!(geometry.paint_damage(scale).is_none());
    }
}

#[test]
fn native_progress_affine_mixed_batch_matches_fresh_pixels_without_recording() {
    use crate::types::native_progress::PROGRESS_ANIMATION_PERIOD;
    for tiled in [false, true] {
        for scale in [1.0, 2.0] {
            for transform in ["rotate(90deg)", "scale(1.7,.8)", "scale(-1,1)", "matrix(1,.3,.4,1,0,0)"] {
                let mut renderer = Box::new(Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false)));
                renderer.use_tiles = tiled;
                let mut doc = renderer.load_html_vp(&format!(
                    "<style>html,body{{margin:0;background:white}}progress{{display:block;\
                    width:100px;height:20px;margin:0;padding:3px;border:2px solid #999;accent-color:red}}\
                    #plain{{position:absolute;left:20px;top:20px}}\
                    #edge{{position:absolute;left:490px;top:200px;transform:scale(1.4,.8)}}\
                    #owner{{position:absolute;left:420.25px;top:70.5px;width:180px;height:90px;\
                    overflow:hidden;border-radius:7px;opacity:.6;transform:{transform};transform-origin:50% 50%}}\
                    #nested{{width:160px;height:60px;transform:translate(5.25px,3.5px) rotate(-7deg)}}\
                    #affine{{margin:12px}}</style><progress id=plain></progress>\
                    <div id=owner><div id=nested><progress id=affine></progress></div></div>\
                    <progress id=edge></progress>"), 768.0, 320.0);
                let now = std::time::Instant::now();
                assert!(renderer.sample_native_progress_at(&doc, now, 768.0, 320.0));
                let mut actual = Pixmap::new((768.0 * scale) as u32, (320.0 * scale) as u32).unwrap();
                renderer.render(&mut doc, &mut actual, scale);
                let generation = doc.layout_generation;
                let initial = actual.data().to_vec();
                for elapsed in [PROGRESS_ANIMATION_PERIOD / 4, PROGRESS_ANIMATION_PERIOD / 2] {
                    let records = renderer.animation_command_work_for_test()[1];
                    let updates = renderer.native_control_paint_statistics().0;
                    let regional = renderer.bitmap_region_test_work;
                    assert!(renderer.sample_native_progress_at(&doc, now + elapsed, 768.0, 320.0));
                    assert_eq!(renderer.pending_native_controls.len(), 3);
                    renderer.render(&mut doc, &mut actual, scale);
                    assert_eq!(renderer.animation_command_work_for_test()[1], records,
                        "no full list record: DPR={scale}, tiled={tiled}, {transform}");
                    assert_eq!(renderer.native_control_paint_statistics().0, updates + 1);
                    assert_eq!(doc.layout_generation, generation);
                    assert_ne!(actual.data(), initial.as_slice());
                    if tiled {
                        assert!(renderer.bitmap_region_test_work[0] > regional[0], "regional tile replay");
                        assert_eq!(renderer.bitmap_region_test_work[2], regional[2], "no full tile clears");
                    }
                    let mut expected = actual.clone();
                    renderer.invalidate_display_list();
                    renderer.invalidate_raster_tiles_for_test();
                    renderer.render(&mut doc, &mut expected, scale);
                    let difference = actual.pixels().iter().zip(expected.pixels()).enumerate()
                        .find(|(_, (actual, expected))| actual != expected);
                    assert!(difference.is_none(),
                        "DPR={scale}, tiled={tiled}, {transform}, elapsed={elapsed:?}: {difference:?}");
                }
            }
        }
    }
}

#[test]
fn native_progress_affine_patch_authenticates_segment_transform_context_atomically() {
    use display_list::PaintCmd;
    for case in 0..8 {
        let mut renderer = Box::new(Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false)));
        let doc = renderer.load_html_vp("<style>progress{width:100px;height:20px;\
            transform:rotate(15deg)}</style><progress id=g></progress>", 512.0, 160.0);
        let id = doc.get_element_by_id("g").unwrap();
        let mut list = display_list_builder::build_display_list(&doc.root, 512.0, 160.0);
        // Force real document/fixed projections; the progress itself stays nonfixed.
        list.commands.extend([PaintCmd::BeginFixedPosition,
            PaintCmd::FillRect { rect: Rect::new(400.0, 100.0, 2.0, 2.0),
                color: Color::BLACK, radius: [0.0; 4], radius_y: [0.0; 4] },
            PaintCmd::EndFixedPosition]);
        let mut segments = compositor::PaintSegments::from_display_list(&list, 512.0, 160.0).unwrap();
        let control = list.commands.iter().find(|command|
            matches!(command, PaintCmd::FormElement { node_id, .. } if *node_id == id)).unwrap().clone();
        let change_transform = |commands: &mut Vec<PaintCmd>| {
            let PaintCmd::PushTransform { transform, .. } = commands.iter_mut().find(|command|
                matches!(command, PaintCmd::PushTransform { .. })).unwrap() else { unreachable!() };
            transform[4] += 9.0;
        };
        if case == 1 { change_transform(&mut segments.segments[0].list.commands); }
        if case == 5 { list.commands.push(control); }
        if case == 6 || case == 7 {
            let PaintCmd::PushTransform { transform, .. } = list.commands.iter_mut().find(|command|
                matches!(command, PaintCmd::PushTransform { .. })).unwrap() else { unreachable!() };
            *transform = if case == 6 { [0.0; 6] } else { [f32::INFINITY; 6] };
        }
        renderer.native_control_commands = NativeControlCommandIndex::build(&list, Some(&segments));
        assert!(!renderer.native_control_commands.controls[&id].segments.is_empty());
        if case == 2 { change_transform(&mut segments.segments[0].list.commands); }
        if case == 3 { change_transform(&mut list.commands); }
        if case == 4 {
            let (segment, position) = renderer.native_control_commands.controls[&id].segments[0];
            let PaintCmd::FormElement { rect, .. } = &mut segments.segments[segment].list.commands[position]
                else { unreachable!() };
            rect.x += 1.0;
        }
        renderer.cached_display_list = Some(list);
        renderer.paint_segments = Some(segments);
        renderer.cached_surface_scale = 1.0;
        renderer.cached_surface_zoom = 1.0;
        renderer.native_progress_samples.insert(id,
            crate::types::native_progress::ProgressAnimationSample::at_elapsed(std::time::Duration::from_millis(400)));
        renderer.pending_native_controls.insert(id);
        let before = renderer.cached_display_list.as_ref().unwrap().commands.clone();
        let segment_before: Vec<_> = renderer.paint_segments.as_ref().unwrap().segments.iter()
            .map(|segment| segment.list.commands.clone()).collect();
        assert_eq!(renderer.patch_native_control_commands(&doc), case == 0, "case={case}");
        if case == 0 {
            assert_ne!(renderer.cached_display_list.as_ref().unwrap().commands, before);
        } else {
            assert_eq!(renderer.cached_display_list.as_ref().unwrap().commands, before, "case={case}");
            for (segment, before) in renderer.paint_segments.as_ref().unwrap().segments.iter().zip(segment_before) {
                assert_eq!(segment.list.commands, before, "case={case}");
            }
        }
    }
}

#[test]
fn native_progress_affine_patch_keeps_fixed_filter_and_generic_control_fallbacks() {
    for (tag, extra) in [("progress", "position:fixed;left:20px;top:20px"),
        ("progress", "filter:blur(2px)"), ("progress", "backdrop-filter:blur(2px)"),
        ("input", ""), ("textarea", ""), ("select", "")]
    {
        let mut renderer = Box::new(Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false)));
        let doc = renderer.load_html_vp(&format!("<style>#{tag}{{display:block;width:100px;\
            height:20px;transform:translateX(7px);{extra}}}</style><{tag} id={tag}></{tag}>"), 240.0, 160.0);
        let id = doc.get_element_by_id(tag).unwrap();
        let list = display_list_builder::build_display_list(&doc.root, 240.0, 160.0);
        renderer.native_control_commands = NativeControlCommandIndex::build(&list, None);
        renderer.cached_display_list = Some(list);
        renderer.pending_native_controls.insert(id);
        let before = renderer.cached_display_list.as_ref().unwrap().commands.clone();
        assert!(!renderer.patch_native_control_commands(&doc), "{tag}: {extra}");
        assert_eq!(renderer.cached_display_list.as_ref().unwrap().commands, before);
    }
}

#[test]
fn native_progress_affine_ancestor_animation_and_unrelated_damage_keep_full_fallback() {
    use crate::types::native_progress::PROGRESS_ANIMATION_PERIOD;
    for tiled in [false, true] {
    for scale in [1.0, 2.0] {
    for width in [240.0, 1024.0] {
    for animated in [false, true] {
        let mut renderer = Box::new(Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false)));
        renderer.use_tiles = tiled;
        let mut doc = renderer.load_html_vp("<style>body{margin:0;background:white}\
            #owner{margin:30px;width:180px;transform:rotate(15deg);opacity:.6}\
            progress{display:block;width:100px;height:20px}</style>\
            <div id=owner><progress id=g></progress></div>", width, 160.0);
        if animated {
            let owner = doc.get_element_by_id("owner").unwrap();
            doc.animation_overrides.insert(owner, vec![("opacity".into(), "0.6".into())]);
        }
        let now = std::time::Instant::now();
        renderer.sample_native_progress_at(&doc, now, width, 160.0);
        let mut actual = Pixmap::new((width * scale) as u32, (160.0 * scale) as u32).unwrap();
        renderer.render(&mut doc, &mut actual, scale);
        for elapsed in [PROGRESS_ANIMATION_PERIOD / 4, PROGRESS_ANIMATION_PERIOD / 2] {
            let work = renderer.animation_command_work_for_test();
            let updates = renderer.native_control_paint_statistics().0;
            let unaffected = if tiled && width > tiles::TILE_SIZE && !animated {
                let tile = renderer.tile_manager.tiles.get(&(1, 0)).unwrap();
                assert!(!tile.dirty);
                Some((tile.pixmap.data().as_ptr(), tile.pixmap.data().to_vec()))
            } else { None };
            if !animated {
                renderer.invalidate_paint_only_display_list();
                renderer.invalidate_paint_rects([Rect::new(180.0, 120.0, 10.0, 10.0)]);
            }
            assert!(renderer.sample_native_progress_at(&doc, now + elapsed, width, 160.0));
            if !animated { assert!(renderer.pending_native_controls.is_empty()); }
            renderer.render(&mut doc, &mut actual, scale);
            assert_eq!(renderer.native_control_paint_statistics().0, updates);
            assert_eq!(renderer.animation_command_work_for_test()[1], work[1] + 1,
                "fallback still records and publishes exactly once");
            if let Some((allocation, pixels)) = unaffected {
                let tile = renderer.tile_manager.tiles.get(&(1, 0)).unwrap();
                assert!(!tile.dirty);
                assert_eq!(tile.pixmap.data().as_ptr(), allocation, "retain unrelated tile allocation");
                assert!(tile.pixmap.data() == pixels.as_slice(), "retain unrelated tile pixels");
                assert_eq!(renderer.animation_command_work_for_test()[3], work[3] + 1,
                    "only the damaged tile replays at its canonical origin, DPR={scale}");
            }
            let list = renderer.cached_display_list.as_ref().unwrap();
            for command in list.commands.iter().chain(&list.fixed_commands) {
                if let display_list::PaintCmd::FormElement { tag, node_id, progress_animation, .. } = command {
                    if tag == "progress" {
                        assert_eq!(progress_animation.as_ref(), renderer.native_progress_samples.get(node_id),
                            "fallback must install the supplied sample before replay/publication");
                    }
                }
            }
            let mut expected = actual.clone();
            renderer.invalidate_display_list();
            renderer.invalidate_raster_tiles_for_test();
            renderer.render(&mut doc, &mut expected, scale);
            let difference = actual.data().chunks_exact(4).zip(expected.data().chunks_exact(4))
                .enumerate().find(|(_, (actual, expected))| actual != expected)
                .map(|(index, (actual_pixel, expected_pixel))| (index % actual.width() as usize,
                    index / actual.width() as usize, actual_pixel, expected_pixel));
            assert!(difference.is_none(),
                "tiled={tiled}, DPR={scale}, width={width}, animated={animated}, elapsed={elapsed:?}: first differing pixel {difference:?}");
        }
        if !animated {
            // Resource-only damage with the same progress sample must keep the
            // ordinary cropped path, not acquire the canonical fallback above.
            let work = renderer.animation_command_work_for_test();
            renderer.invalidate_paint_only_display_list();
            renderer.invalidate_paint_rects([Rect::new(180.0, 120.0, 10.0, 10.0)]);
            let mut unchanged = actual.clone();
            renderer.render(&mut doc, &mut unchanged, scale);
            assert_eq!(renderer.animation_command_work_for_test()[1], work[1] + 1);
            assert_eq!(renderer.animation_command_work_for_test()[3], work[3],
                "unchanged progress payload must not force canonical tile replay");
            let difference = actual.pixels().iter().zip(unchanged.pixels()).enumerate()
                .find(|(_, (before, after))| before != after);
            assert!(difference.is_none(), "resource-only damage: {difference:?}");
        }
    }
    }
    }
    }
}

#[test]
fn native_checked_repaint_matches_live_state_and_erases_tick() {
    use crate::dom::HtmlEventType;
    use display_list::PaintCmd;
    let assert_pixels = |actual: &Pixmap, expected: &Pixmap, context: String| {
        assert_eq!((actual.width(), actual.height()), (expected.width(), expected.height()));
        let difference = actual.data().chunks_exact(4).zip(expected.data().chunks_exact(4))
            .enumerate().find(|(_, (a, b))| a != b)
            .map(|(index, (a, b))| (index % actual.width() as usize,
                index / actual.width() as usize, a, b));
        assert!(difference.is_none(), "{context}: first differing pixel {difference:?}");
    };
    for scale in [1.0, 2.0] {
        for mode in 0..3 {
            let mut renderer = Renderer::from_font_system(
                crate::layout::inline_layout::cache_test_font_system(false));
            if mode == 1 { renderer.set_retained_pictures_native(true); }
            if mode == 2 { renderer.set_retained_pictures_software(true); }
            let mut doc = renderer.load_html_vp(
                "<style>body{margin:0;background:white}input{width:24px;height:24px;margin:20px;accent-color:green}</style><input id=c type=checkbox><input id=a type=radio name=g><input id=b type=radio name=g>",
                240.0, 120.0);
            let c = doc.get_element_by_id("c").unwrap();
            let a = doc.get_element_by_id("a").unwrap();
            let b = doc.get_element_by_id("b").unwrap();
            doc.focus(c);
            renderer.layout_engine().layout(&mut doc, 240.0);
            let mut image = Pixmap::new((240.0 * scale) as u32, (120.0 * scale) as u32).unwrap();
            renderer.render(&mut doc, &mut image, scale);
            let empty = image.clone();
            let initial_style = doc.get_node(c).unwrap().style.clone();
            for turn in 0..12 {
                let rect = doc.get_node(c).unwrap().layout.border_rect;
                let point = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
                doc.process_mouse_event(HtmlEventType::MouseDown, point, 0);
                doc.process_mouse_event(HtmlEventType::MouseUp, point, 0);
                assert_eq!(doc.get_node(c).unwrap().checkedness, turn % 2 == 0);
                assert_eq!(doc.get_node(c).unwrap().style.as_ref(), initial_style.as_ref());
                renderer.render(&mut doc, &mut image, scale);
                let list = renderer.cached_display_list.as_ref().unwrap();
                let checked = list.commands.iter().find_map(|command| match command {
                    PaintCmd::FormElement { node_id, checked, .. } if *node_id == c => Some(*checked),
                    _ => None,
                }).unwrap();
                assert_eq!(checked, doc.get_node(c).unwrap().checkedness);
                if checked {
                    assert!(image.data() != empty.data(), "tick must paint DPR={scale} mode={mode}");
                } else {
                    assert_pixels(&image, &empty, format!("tick must erase turn={turn} DPR={scale} mode={mode}"));
                }
                let mut full = image.clone();
                renderer.invalidate_display_list();
                renderer.render(&mut doc, &mut full, scale);
                assert_pixels(&image, &full, format!("retained/full parity turn={turn} DPR={scale} mode={mode}"));
            }
            // Keyboard activation and unfocused radio peers use the same
            // retained-command baseline as pointer and IDL changes.
            doc.focus(c);
            for kind in [HtmlEventType::KeyDown, HtmlEventType::KeyUp] {
                doc.process_key_event(kind, 32, Some(' '), false, false, false, false);
            }
            assert!(doc.get_node(c).unwrap().checkedness);
            renderer.render(&mut doc, &mut image, scale);
            assert!(renderer.cached_display_list.as_ref().unwrap().commands.iter().any(|command|
                matches!(command, PaintCmd::FormElement { node_id, checked: true, .. } if *node_id == c)));
            assert!(doc.activate_control_click(a));
            renderer.render(&mut doc, &mut image, scale);
            assert!(doc.activate_control_click(b));
            renderer.render(&mut doc, &mut image, scale);
            doc.set_checked(c, false);
            renderer.render(&mut doc, &mut image, scale);
            for id in [c, a, b] {
                let checked = renderer.cached_display_list.as_ref().unwrap().commands.iter()
                    .find_map(|command| match command {
                        PaintCmd::FormElement { node_id, checked, .. } if *node_id == id => Some(*checked),
                        _ => None,
                    }).unwrap();
                assert_eq!(checked, doc.get_node(id).unwrap().checkedness,
                    "native state DPR={scale} mode={mode} id={id}");
            }
            renderer.reconcile_native_checked_paint(&doc);
            assert!(renderer.pending_native_controls.is_empty(), "unchanged controls need no damage");
        }
    }
}

#[test]
fn native_checked_repaint_preserves_checked_pseudo_style_fallback() {
    let mut renderer = Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false));
    let mut doc = renderer.load_html_vp(
        "<style>body{margin:0;background:white}input{width:24px;height:24px;margin:20px}label{display:block;width:40px;height:40px;background:red}input:checked+label{background:green}input:checked+label::before{content:'x';display:block}</style><input id=c type=checkbox><label></label>",
        240.0, 120.0);
    let id = doc.get_element_by_id("c").unwrap();
    let mut image = Pixmap::new(240, 120).unwrap();
    renderer.render(&mut doc, &mut image, 1.0);
    let empty = image.clone();
    for checked in [true, false, true, false] {
        assert!(doc.activate_control_click(id));
        assert_eq!(doc.get_node(id).unwrap().checkedness, checked);
        renderer.layout_engine().layout(&mut doc, 240.0);
        renderer.render(&mut doc, &mut image, 1.0);
        let mut full = image.clone();
        renderer.invalidate_display_list();
        renderer.render(&mut doc, &mut full, 1.0);
        assert_eq!(image.data(), full.data(), "checked pseudo retained/full parity");
        if checked {
            assert_ne!(image.data(), empty.data());
        } else {
            assert_eq!(image.data(), empty.data(), "unchecked pseudo and native tick must disappear");
        }
    }
}

#[test]
fn native_control_typing_reuses_commands_and_bounds_raster_at_each_dpr() {
    for scale in [1.0, 2.0] {
        for mode in 0..3 {
            for fixed in [false, true] {
                let html = format!(
                    "<style>body{{margin:0;background:#eef}}.host{{position:{};left:20px;top:24px;overflow:hidden;opacity:.9;width:230px;height:65px}}input{{width:180px;height:28px;font-family:'Rune Cache Fixture'}}.other{{margin-top:100px;height:400px;background:#bcd}}</style><div class=host><input id=edit value=a></div><div class=other>Unchanged content</div>",
                    if fixed { "fixed" } else { "absolute" }
                );
                let make = || {
                    let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
                    fonts.db_mut().set_sans_serif_family("Rune Cache Fixture");
                    Renderer::from_font_system(fonts)
                };
                let mut renderer = make();
                let mut reference = make();
                let mut doc = renderer.load_html_vp(&html, 360.0, 180.0);
                let mut reference_doc = reference.load_html_vp(&html, 360.0, 180.0);
                let id = doc.get_element_by_id("edit").unwrap();
                let reference_id = reference_doc.get_element_by_id("edit").unwrap();
                doc.focused_box = id;
                reference_doc.focused_box = reference_id;
                for (document, node_id) in [(&mut doc, id), (&mut reference_doc, reference_id)] {
                    let node = document.find_webcore_mut(node_id).unwrap();
                    node.input_cursor = 1;
                    node.input_sel_anchor = 1;
                }
                if mode == 1 {
                    renderer.set_retained_pictures_native(true);
                }
                if mode == 2 {
                    renderer.set_retained_pictures_software(true);
                }
                let mut image =
                    Pixmap::new((360.0 * scale) as u32, (180.0 * scale) as u32).unwrap();
                let mut full = image.clone();
                renderer.render(&mut doc, &mut image, scale);
                let regional_before = renderer.bitmap_region_test_work;
                let commands = renderer
                    .cached_display_list
                    .as_ref()
                    .unwrap()
                    .commands
                    .as_ptr();
                let generation = doc.layout_generation;
                let border = doc.get_node(id).unwrap().layout.border_rect;
                for character in ['b', 'c', 'd', 'e'] {
                    let before = image.clone();
                    for document in [&mut doc, &mut reference_doc] {
                        assert!(document.process_key_event(
                            crate::dom::HtmlEventType::KeyDown,
                            character as u32,
                            Some(character),
                            false,
                            false,
                            false,
                            false
                        ));
                        assert!(!document.style_dirty && !document.has_dirty_layout());
                    }
                    renderer.invalidate_native_control(id, border);
                    renderer.render(&mut doc, &mut image, scale);
                    reference.invalidate_display_list();
                    reference.render(&mut reference_doc, &mut full, scale);
                    let mismatch = image
                        .pixels()
                        .iter()
                        .zip(full.pixels())
                        .enumerate()
                        .find(|(_, (local, reference))| local != reference)
                        .map(|(index, (local, reference))| {
                            (
                                index % image.width() as usize,
                                index / image.width() as usize,
                                *local,
                                *reference,
                            )
                        });
                    assert_eq!(
                        mismatch, None,
                        "exact local/full parity DPR={scale} mode={mode} fixed={fixed}"
                    );
                    assert_eq!(
                        commands,
                        renderer
                            .cached_display_list
                            .as_ref()
                            .unwrap()
                            .commands
                            .as_ptr()
                    );
                    assert_eq!(doc.layout_generation, generation);
                    assert!(renderer.take_retained_pictures().is_empty());
                    let damage = inflate_rect(border, 8.0);
                    for y in 0..image.height() {
                        for x in 0..image.width() {
                            let logical_x = x as f32 / scale;
                            let logical_y = y as f32 / scale;
                            if logical_x < damage.x
                                || logical_x >= damage.right()
                                || logical_y < damage.y
                                || logical_y >= damage.bottom()
                            {
                                let index = ((y * image.width() + x) * 4) as usize;
                                assert_eq!(
                                    &image.data()[index..index + 4],
                                    &before.data()[index..index + 4]
                                );
                            }
                        }
                    }
                }
                let (updates, pixels) = renderer.native_control_paint_statistics();
                if !fixed && renderer.use_tiles {
                    assert!(renderer.bitmap_region_test_work[0] > regional_before[0]);
                    assert_eq!(renderer.bitmap_region_test_work[2], regional_before[2],
                        "supported typing must not clear full tiles");
                }
                assert_eq!(
                    updates, 4,
                    "ordinary and supported fixed controls must use bounded replay"
                );
                let damage = inflate_rect(border, 8.0);
                let per_key = ((damage.w * scale).ceil() + 2.0) * ((damage.h * scale).ceil() + 2.0);
                assert!(
                    pixels <= (per_key * 4.0 * if fixed { 2.0 } else { 1.0 }) as u64,
                    "raster area must stay bounded by the control, including its transparent fixed layer"
                );
                for key in [65, 39] {
                    for document in [&mut doc, &mut reference_doc] {
                        assert!(document.process_key_event(
                            crate::dom::HtmlEventType::KeyDown,
                            key,
                            None,
                            key == 65,
                            false,
                            false,
                            false
                        ));
                        assert!(!document.style_dirty && !document.has_dirty_layout());
                    }
                    // Selection changes are detected even without an explicit
                    // BrowserView paint request (e.g. direct Document users).
                    renderer.render(&mut doc, &mut image, scale);
                    reference.invalidate_display_list();
                    reference.render(&mut reference_doc, &mut full, scale);
                    let mismatch = image
                        .pixels()
                        .iter()
                        .zip(full.pixels())
                        .enumerate()
                        .find(|(_, (local, reference))| local != reference)
                        .map(|(index, (local, reference))| {
                            (
                                index % image.width() as usize,
                                index / image.width() as usize,
                                *local,
                                *reference,
                            )
                        });
                    assert_eq!(
                        mismatch, None,
                        "exact selection/full parity DPR={scale} key={key} fixed={fixed}"
                    );
                    assert_eq!(
                        commands,
                        renderer
                            .cached_display_list
                            .as_ref()
                            .unwrap()
                            .commands
                            .as_ptr()
                    );
                }
                assert_eq!(renderer.native_control_paint_statistics().0, 6);
            }
        }
    }
}

#[test]
fn native_control_regional_shared_fixture_keeps_full_tile_work_zero_and_exact_pixels() {
    assert_native_control_regional_shared_fixture(false);
}

#[test]
#[ignore = "global profiler assertions: run this test alone"]
fn native_control_regional_shared_fixture_skips_unrelated_profile_work() {
    crate::profile::enable();
    assert_native_control_regional_shared_fixture(true);
}

#[cfg(test)]
fn assert_native_control_regional_shared_fixture(profile: bool) {
    let html = "<style>body{margin:0;background:#eef}input{position:absolute;left:20px;top:30px;width:180px;height:30px;font-family:'Rune Cache Fixture'}.distant{position:absolute;left:800px;top:300px}.fixed{position:fixed;right:20px;top:30px}</style><input id=edit value=a><p class=distant>Unrelated text must not raster again</p><div class=fixed>Unrelated fixed overlay</div>";
    for scale in [1.0, 2.0] {
      for mode in 0..3 {
        let make = || Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false));
        let mut renderer = make();
        let mut cold = make();
        renderer.use_tiles = true;
        cold.use_tiles = true;
        if mode == 1 { renderer.set_retained_pictures_native(true); cold.set_retained_pictures_native(true); }
        if mode == 2 { renderer.set_retained_pictures_software(true); cold.set_retained_pictures_software(true); }
        let mut doc = renderer.load_html_vp(html, 1280.0, 900.0);
        let mut reference = cold.load_html_vp(html, 1280.0, 900.0);
        let id = doc.get_element_by_id("edit").unwrap();
        let other_id = reference.get_element_by_id("edit").unwrap();
        for (document, focused) in [(&mut doc, id), (&mut reference, other_id)] {
            assert!(document.set_focus_target(focused, false));
            let input = document.find_webcore_mut(focused).unwrap();
            input.input_cursor = 1;
            input.input_sel_anchor = 1;
        }
        for (document, painter) in [(&mut doc, &mut renderer), (&mut reference, &mut cold)] {
            assert!(document.process_key_event(crate::dom::HtmlEventType::KeyDown,
                66, Some('b'), false, false, false, false));
            if document.style_dirty || document.native_state_dirty || document.has_dirty_layout() {
                let engine = painter.layout_engine();
                engine.viewport_h = 900.0;
                engine.layout(document, 1280.0);
            }
            assert!(!document.style_dirty && !document.native_state_dirty && !document.has_dirty_layout());
        }
        let mut pixels = Pixmap::new((1280.0 * scale) as u32, (900.0 * scale) as u32).unwrap();
        let mut expected = pixels.clone();
        renderer.render(&mut doc, &mut pixels, scale);
        cold.render(&mut reference, &mut expected, scale);
        let initial_mismatch = pixels.pixels().iter().zip(expected.pixels()).position(|(a, b)| a != b);
        assert_eq!(initial_mismatch, None, "initial full tiled baseline must match DPR={scale}");
        let records = renderer.animation_command_test_work[1];
        let work = renderer.bitmap_region_test_work;
        let cache_work = renderer.native_control_cache_copy_work;
        let copies = renderer.native_control_framebuffer_copy_bytes;
        let cache_allocation = renderer.cached_content_surface.as_ref().unwrap().data().as_ptr();
        let border = doc.get_node(id).unwrap().layout.border_rect;
        let damage = inflate_rect(border, 8.0);
        let clip = viewport_clip_from_doc_rect(damage, doc.scroll_x, doc.scroll_y, 1280.0, 900.0).unwrap();
        let roi = control_damage_device_rect(clip, scale, pixels.width(), pixels.height()).unwrap();
        let bytes_per_key = u64::from(roi.width()) * u64::from(roi.height()) * 4;
        for character in ['c', 'd', 'e', 'f'] {
            let before = pixels.clone();
            for document in [&mut doc, &mut reference] {
                assert!(document.process_key_event(crate::dom::HtmlEventType::KeyDown,
                    character as u32, Some(character), false, false, false, false));
                assert!(!document.style_dirty && !document.has_dirty_layout());
                assert!(!document.native_state_dirty, "measured edit must be value-only key={character}");
            }
            renderer.invalidate_native_control(id, border);
            let profile_before = profile.then(crate::profile::snapshot);
            renderer.render(&mut doc, &mut pixels, scale);
            if let Some(before) = profile_before {
                let after = crate::profile::snapshot();
                for phase in [crate::profile::Phase::TileRaster,
                    crate::profile::Phase::RasterText, crate::profile::Phase::FixedReplay,
                    crate::profile::Phase::DisplayListRecord, crate::profile::Phase::DisplayListSegments] {
                    assert_eq!(before.timings[phase as usize].count, after.timings[phase as usize].count,
                        "native regional replay must skip {phase:?} DPR={scale} key={character}");
                }
                assert!(after.timings[crate::profile::Phase::DirectReplay as usize].count
                    > before.timings[crate::profile::Phase::DirectReplay as usize].count);
            }
            cold.invalidate_display_list();
            // Force the reference through full tile raster, never the retained
            // viewport/direct damage path selected by a changed command list.
            cold.cached_content_surface = None;
            cold.tile_manager.invalidate_all();
            if let Some(segments) = cold.paint_segments.as_mut() { segments.invalidate_all(); }
            let cold_full_pixels = cold.bitmap_region_test_work[2];
            cold.render(&mut reference, &mut expected, scale);
            assert!(cold.bitmap_region_test_work[2] > cold_full_pixels,
                "reference must execute full tiled raster DPR={scale} key={character}");
            let mismatch = pixels.pixels().iter().zip(expected.pixels()).enumerate()
                .find(|(_, (actual, expected))| actual != expected)
                .map(|(index, (actual, expected))|
                    (index % pixels.width() as usize, index / pixels.width() as usize, *actual, *expected));
            assert_eq!(mismatch, None, "DPR={scale} key={character}");
            let actual_cache = renderer.cached_content_surface.as_ref().unwrap();
            let expected_cache = cold.cached_content_surface.as_ref().unwrap();
            let cache_mismatch = actual_cache.pixels().iter().zip(expected_cache.pixels()).enumerate()
                .find(|(_, (a, b))| a != b)
                .map(|(index, (a, b))| (index % actual_cache.width() as usize,
                    index / actual_cache.width() as usize, *a, *b));
            assert_eq!(cache_mismatch, None, "cache/base pixel parity DPR={scale} mode={mode} key={character}");
            assert_eq!(actual_cache.data().as_ptr(), cache_allocation);
            assert_eq!(renderer.animation_command_test_work[1], records);
            assert_eq!(renderer.bitmap_region_test_work[2], work[2], "no full tile clear/replay");
            let damage = inflate_rect(border, 8.0);
            for y in 0..pixels.height() {
                for x in 0..pixels.width() {
                    let (lx, ly) = (x as f32 / scale, y as f32 / scale);
                    if lx < damage.x || lx >= damage.right() || ly < damage.y || ly >= damage.bottom() {
                        let offset = ((y * pixels.width() + x) * 4) as usize;
                        assert_eq!(&pixels.data()[offset..offset + 4], &before.data()[offset..offset + 4]);
                    }
                }
            }
        }
        assert_eq!(renderer.bitmap_region_test_work[0] - work[0], 4);
        let (_, raster_pixels) = renderer.native_control_paint_statistics();
        assert_eq!(raster_pixels, renderer.bitmap_region_test_work[1] - work[1]);
        let damage = inflate_rect(border, 8.0);
        let bound = ((damage.w * scale).ceil() + 2.0) * ((damage.h * scale).ceil() + 2.0);
        assert!(raster_pixels <= (4.0 * bound) as u64);
        assert_eq!(renderer.native_control_cache_copy_work[0] - cache_work[0], 4 * bytes_per_key);
        assert_eq!(renderer.native_control_cache_copy_work[1], cache_work[1], "no full viewport cache copy");
        assert_eq!(renderer.native_control_cache_copy_work[2], cache_work[2], "no new viewport cache allocation");
        assert_eq!(renderer.native_control_framebuffer_copy_bytes - copies, 4 * bytes_per_key,
            "tiled replay does not restore a full backing surface");
        assert!(4 * bytes_per_key < pixels.data().len() as u64);
      }
    }
}

#[test]
fn native_control_regional_tiles_preserve_edges_scroll_and_device_phase() {
    for scale in [1.0, 2.0] {
        for scroll in [0.0, 40.0] {
            let html = "<style>body{margin:0;height:1600px;background:#eef}.host{position:absolute;left:495px;top:495px;overflow:hidden;border-radius:9px;opacity:.9;width:230px;height:65px}input{width:180px;height:28px;font-family:'Rune Cache Fixture'}</style><div class=host><input id=edit value=a></div>";
            let make = || Renderer::from_font_system(
                crate::layout::inline_layout::cache_test_font_system(false));
            let mut renderer = make();
            let mut reference = make();
            let mut doc = renderer.load_html_vp(html, 1100.0, 900.0);
            let mut reference_doc = reference.load_html_vp(html, 1100.0, 900.0);
            doc.scroll_y = scroll;
            reference_doc.scroll_y = scroll;
            let id = doc.get_element_by_id("edit").unwrap();
            let reference_id = reference_doc.get_element_by_id("edit").unwrap();
            let mut image = Pixmap::new((1100.0 * scale) as u32, (900.0 * scale) as u32).unwrap();
            let mut full = image.clone();
            renderer.render(&mut doc, &mut image, scale);
            let before = renderer.bitmap_region_test_work;
            doc.find_webcore_mut(id).unwrap().value_state = Some("changed".into());
            reference_doc.find_webcore_mut(reference_id).unwrap().value_state = Some("changed".into());
            let border = doc.get_node(id).unwrap().layout.border_rect;
            renderer.invalidate_native_control(id, border);
            renderer.render(&mut doc, &mut image, scale);
            reference.render(&mut reference_doc, &mut full, scale);
            let mismatch = image.pixels().iter().zip(full.pixels()).enumerate()
                .find(|(_, (actual, expected))| actual != expected)
                .map(|(index, (actual, expected))|
                    (index % image.width() as usize, index / image.width() as usize, *actual, *expected));
            assert_eq!(mismatch, None, "tile-edge parity DPR={scale} scroll={scroll}");
            assert!(renderer.bitmap_region_test_work[0] - before[0] >= 4);
            assert_eq!(renderer.bitmap_region_test_work[2], before[2]);
            let damage = inflate_rect(border, 8.0);
            let bound = ((damage.w * scale).ceil() + 2.0) * ((damage.h * scale).ceil() + 2.0);
            let (updates, pixels) = renderer.native_control_paint_statistics();
            assert_eq!(updates, 1);
            assert_eq!(pixels, renderer.bitmap_region_test_work[1] - before[1]);
            assert!(pixels <= bound as u64, "regional clear area DPR={scale} scroll={scroll}");
        }
    }
}

#[test]
fn native_control_regional_tiles_reject_mixed_damage_dirty_tiles_and_effects() {
    for case in 0..4 {
        let effect = if case == 3 { "filter:blur(2px);" } else { "opacity:.9;" };
        let html = format!("<style>body{{margin:0;background:#eef}}.host{{position:absolute;left:20px;top:24px;overflow:hidden;border-radius:9px;{effect}width:230px;height:65px}}input{{width:180px;height:28px;font-family:'Rune Cache Fixture'}}</style><div class=host><input id=edit value=a></div>");
        let make = || Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false));
        let mut renderer = make();
        let mut reference = make();
        let mut doc = renderer.load_html_vp(&html, 360.0, 180.0);
        let mut reference_doc = reference.load_html_vp(&html, 360.0, 180.0);
        let id = doc.get_element_by_id("edit").unwrap();
        let reference_id = reference_doc.get_element_by_id("edit").unwrap();
        let mut image = Pixmap::new(360, 180).unwrap();
        let mut full = image.clone();
        renderer.render(&mut doc, &mut image, 1.0);
        let before = renderer.bitmap_region_test_work;
        doc.find_webcore_mut(id).unwrap().value_state = Some("changed".into());
        reference_doc.find_webcore_mut(reference_id).unwrap().value_state = Some("changed".into());
        let rect = doc.get_node(id).unwrap().layout.border_rect;
        let unrelated = Rect::new(300.0, 120.0, 12.0, 12.0);
        if case == 1 { renderer.invalidate_paint_rects([unrelated]); }
        if case == 2 { renderer.tile_manager.invalidate_all(); }
        renderer.invalidate_native_control(id, rect);
        if case == 0 { renderer.invalidate_paint_rects([unrelated]); }
        renderer.render(&mut doc, &mut image, 1.0);
        reference.render(&mut reference_doc, &mut full, 1.0);
        let mismatch = image.pixels().iter().zip(full.pixels()).enumerate()
            .find(|(_, (actual, expected))| actual != expected)
            .map(|(index, (actual, expected))| (index % 360, index / 360, *actual, *expected));
        assert_eq!(mismatch, None, "fallback exact pixels case={case}");
        assert_eq!(renderer.bitmap_region_test_work[0], before[0],
            "unproven native batch must not acquire regional eligibility case={case}");
        if case == 2 {
            assert!(renderer.bitmap_region_test_work[2] > before[2],
                "already dirty tiles must charge actual full-tile clears");
        }
    }
}

#[test]
fn native_control_patch_rejects_transforms_and_unrelated_damage_atomically() {
    let mut renderer =
        Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
    let mut doc = renderer.load_html_vp(
        "<style>input{transform:translateX(7px);width:100px}</style><input id=edit value=a>",
        240.0,
        120.0,
    );
    let id = doc.get_element_by_id("edit").unwrap();
    doc.focused_box = id;
    let mut image = Pixmap::new(480, 240).unwrap();
    renderer.render(&mut doc, &mut image, 2.0);
    let original = renderer.cached_display_list.as_ref().unwrap().clone();
    let rect = doc.get_node(id).unwrap().layout.border_rect;
    doc.find_webcore_mut(id).unwrap().value_state = Some("changed".into());
    renderer.invalidate_native_control(id, rect);
    assert!(!renderer.patch_native_control_commands(&doc));
    assert_eq!(
        renderer.cached_display_list.as_ref().unwrap().commands,
        original.commands
    );
    renderer.render(&mut doc, &mut image, 2.0);
    assert_eq!(renderer.native_control_paint_statistics(), (0, 0));
    renderer.invalidate_paint_only_display_list();
    renderer.invalidate_paint_rects([Rect::new(180.0, 80.0, 10.0, 10.0)]);
    renderer.invalidate_native_control(id, rect);
    assert!(
        renderer.pending_native_controls.is_empty(),
        "unrelated paint cannot be converted to a control-only update"
    );
}

#[test]
fn native_control_fixed_size_textarea_refreshes_internal_metrics_without_geometry() {
    for scale in [1.0, 2.0] {
        let make = || {
            Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false))
        };
        let mut renderer = make();
        let mut reference = make();
        let html = "<style>body{margin:0}textarea{width:180px;height:48px;overflow:hidden;font-family:'Rune Cache Fixture';font-size:16px}</style><textarea id=edit>a</textarea><p>Unchanged text below</p>";
        let mut doc = renderer.load_html_vp(html, 360.0, 180.0);
        let mut reference_doc = reference.load_html_vp(html, 360.0, 180.0);
        let id = doc.get_element_by_id("edit").unwrap();
        let reference_id = reference_doc.get_element_by_id("edit").unwrap();
        doc.focused_box = id;
        reference_doc.focused_box = reference_id;
        for (document, node_id) in [(&mut doc, id), (&mut reference_doc, reference_id)] {
            let node = document.find_webcore_mut(node_id).unwrap();
            node.input_cursor = 1;
            node.input_sel_anchor = 1;
        }
        let mut image = Pixmap::new((360.0 * scale) as u32, (180.0 * scale) as u32).unwrap();
        let mut full = image.clone();
        renderer.render(&mut doc, &mut image, scale);
        reference.render(&mut reference_doc, &mut full, scale);
        let generation = doc.layout_generation;
        let border = doc.get_node(id).unwrap().layout.border_rect;
        let commands = renderer
            .cached_display_list
            .as_ref()
            .unwrap()
            .commands
            .as_ptr();
        for (key, ch) in [
            (66, Some('b')),
            (13, None),
            (67, Some('c')),
            (13, None),
            (68, Some('d')),
            (13, None),
            (69, Some('e')),
        ] {
            for document in [&mut doc, &mut reference_doc] {
                assert!(document.process_key_event(
                    crate::dom::HtmlEventType::KeyDown,
                    key,
                    ch,
                    false,
                    false,
                    false,
                    false
                ));
                assert!(!document.style_dirty && !document.has_dirty_layout());
            }
            renderer.invalidate_native_control(id, border);
            renderer.reveal_native_control_caret(&mut doc);
            renderer.render(&mut doc, &mut image, scale);
            crate::css::cascade::mark_layout_subtree_dirty(&mut reference_doc.root);
            reference
                .layout_engine()
                .layout_no_cascade(&mut reference_doc, 360.0);
            reference.reveal_native_control_caret(&mut reference_doc);
            reference.invalidate_display_list();
            reference.render(&mut reference_doc, &mut full, scale);
            let mismatch = image
                .pixels()
                .iter()
                .zip(full.pixels())
                .enumerate()
                .find(|(_, (a, b))| a != b)
                .map(|(index, (a, b))| (index, *a, *b));
            assert_eq!(
                mismatch, None,
                "textarea local/full parity DPR={scale}, key={key}"
            );
            let local = doc.get_node(id).unwrap();
            let expected = reference_doc.get_node(reference_id).unwrap();
            assert_eq!(local.layout.border_rect, border);
            assert_eq!(doc.layout_generation, generation);
            assert_eq!(local.layout.scroll_width, expected.layout.scroll_width);
            assert_eq!(local.layout.scroll_height, expected.layout.scroll_height);
            assert_eq!(local.layout.scroll_top, expected.layout.scroll_top);
            assert_eq!(
                commands,
                renderer
                    .cached_display_list
                    .as_ref()
                    .unwrap()
                    .commands
                    .as_ptr()
            );
        }
        assert_eq!(renderer.native_control_paint_statistics().0, 7);
    }
}

#[test]
fn loader_viewport_height_survives_engine_access_before_first_render() {
    let html = "<!doctype html><style>html,body{margin:0}#probe{height:50vh}</style><div id=probe></div>";
    for mode in 0..4 {
        let mut renderer = Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false));
        let sheet = std::sync::Arc::new(|_: &str| Ok(String::new()));
        for height in [120.0, 360.0] {
            let mut doc = match mode {
                0 => renderer.load_html_with_base(html, "https://example.test/", 320.0, height),
                1 => renderer.load_html_with_base_and_stylesheet_loader(html,
                    "https://example.test/", 320.0, height, sheet.clone()),
                2 => renderer.load_html_with_base_and_stylesheet_loader_css_wait(html,
                    "https://example.test/", 320.0, height, sheet.clone(), std::time::Duration::ZERO),
                _ => renderer.load_html_with_base_and_resource_loaders_css_wait(html,
                    "https://example.test/", 320.0, height, sheet.clone(), None, None, false,
                    std::time::Duration::ZERO),
            };
            assert_eq!(renderer.viewport_h, height);
            assert_eq!(renderer.layout_engine().viewport_h, height);
            assert_eq!(doc.viewport_h, height);
            let id = doc.get_element_by_id("probe").unwrap();
            let initial = doc.get_node(id).unwrap().layout.border_rect;
            assert_eq!(initial.h, height / 2.0);
            crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
            renderer.layout_engine().layout_no_cascade(&mut doc, 320.0);
            assert_eq!(doc.get_node(id).unwrap().layout.border_rect, initial,
                "loader={mode} height={height}");
        }
    }
}

#[test]
fn completed_viewport_rejection_matches_stationary_contract_for_each_guard() {
    fn contract(r: &Renderer, doc: &Document, scale: f32, width: f32, height: f32) -> bool {
        !r.display_list_dirty && !r.paint_only_display_list_dirty
            && !r.system_font_reflow_pending && !r.pending_resource_relayout
            && !r.dynamic_bitmap_paint_pending && r.dynamic_bitmap_damage_batch.is_none()
            && r.committed_pixel_list.is_none() && r.pending_native_controls.is_empty()
            && r.dirty_paint_rects.is_empty() && !r.retained_scroll_native
            && !r.retained_pictures_native && !r.retained_pictures_software
            && r.retained_scroll_layer.is_none() && r.retained_pictures.is_empty()
            && r.painted_validation_overlay.is_none() && doc.validation_report().is_none()
            && doc.open_select == 0 && doc.open_picker == 0
            && !doc.editor.has_focus && !doc.editor.has_selection() && doc.focused_box == 0
            && doc.animation_overrides == r.cached_display_list_animation_sample
            && r.cached_display_list_animation_sample == r.cached_surface_animation_sample
            && r.cached_layout_generation == doc.layout_generation && r.cached_display_list.is_some()
            && r.scale == scale && r.cached_display_list_viewport ==
                (width / r.zoom.clamp(0.1, 8.0), height / r.zoom.clamp(0.1, 8.0))
    }
    let reasons = ["display_list_dirty", "paint_only_display_list_dirty", "system_font_reflow_pending",
        "pending_resource_relayout", "dynamic_bitmap_paint_pending", "dynamic_bitmap_damage_batch",
        "committed_pixel_list", "pending_native_controls", "dirty_paint_rects", "retained_scroll_native",
        "retained_pictures_native", "retained_pictures_software", "retained_scroll_layer",
        "retained_pictures", "painted_validation_overlay", "validation_report", "open_select",
        "open_picker", "editor_focus", "editor_selection", "focused_box", "display_list_animation_sample_mismatch",
        "display_list_animation_sample_mismatch", "surface_animation_sample_mismatch", "layout_generation",
        "no_display_list", "scale", "viewport", "display_list_dirty"];
    for (case, expected) in reasons.into_iter().enumerate() {
        let mut renderer = Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false));
        let mut doc = renderer.load_html_vp(
            "<style>body{margin:0;background:white}</style><input id=invalid required>", 320.0, 180.0);
        let mut pixels = Pixmap::new(320, 180).unwrap();
        renderer.render_in_viewport(&mut doc, &mut pixels, 1.0, Some((320.0, 180.0)));
        assert!(contract(&renderer, &doc, 1.0, 320.0, 180.0));
        assert_eq!(renderer.completed_viewport_rejection(&doc, 1.0, 320.0, 180.0), None);
        let rect = Rect::new(1.0, 1.0, 2.0, 2.0);
        match case {
            0 => renderer.display_list_dirty = true,
            1 => renderer.paint_only_display_list_dirty = true,
            2 => renderer.system_font_reflow_pending = true,
            3 => renderer.pending_resource_relayout = true,
            4 => renderer.dynamic_bitmap_paint_pending = true,
            5 => renderer.dynamic_bitmap_damage_batch = Some(Vec::new()),
            6 => renderer.committed_pixel_list = Some(display_list::DisplayList::new()),
            7 => { renderer.pending_native_controls.insert(1); }
            8 => renderer.dirty_paint_rects.push(rect),
            9 => renderer.retained_scroll_native = true,
            10 => renderer.retained_pictures_native = true,
            11 => renderer.retained_pictures_software = true,
            12 => renderer.retained_scroll_layer = Some((accelerate::CroppedLayerFrame {
                frame: accelerate::LayerFrame { rgba: std::sync::Arc::new(vec![0; 4]),
                    source_width: 1, source_height: 1, presentation_size: None,
                    x: 0.0, y: 0.0, width: 1.0, height: 1.0, cover: false,
                    corner_radius: 0.0, tint: None, foreground: None },
                crop: [0.0, 0.0, 1.0, 1.0],
            }, None)),
            13 => renderer.retained_pictures.push(accelerate::PictureLayer {
                surface: accelerate::RgbaSurface::new(std::sync::Arc::new(vec![0; 4]), 1, 1).unwrap(),
                transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], opacity: 1.0, clip: None,
            }),
            14 => renderer.painted_validation_overlay = Some(rect),
            15 => {
                let id = doc.get_element_by_id("invalid").unwrap();
                assert!(!doc.report_validity(id));
                assert!(doc.validation_report().is_some());
            }
            16 => doc.open_select = 1,
            17 => doc.open_picker = 1,
            18 => doc.editor.has_focus = true,
            19 => doc.editor.sel_end = 1,
            20 => doc.focused_box = 1,
            21 => { doc.animation_overrides.insert(1, vec![("opacity".into(), "1".into())]); }
            22 => { renderer.cached_display_list_animation_sample.insert(1, Vec::new()); }
            23 => { renderer.cached_surface_animation_sample.insert(1, Vec::new()); }
            24 => renderer.cached_layout_generation = doc.layout_generation.wrapping_add(1),
            25 => renderer.cached_display_list = None,
            26 => renderer.scale = 2.0,
            27 => renderer.cached_display_list_viewport.0 += 1.0,
            _ => {
                renderer.display_list_dirty = true;
                doc.animation_overrides.insert(1, Vec::new());
                renderer.retained_pictures_software = true;
            }
        }
        let reason = renderer.completed_viewport_rejection(&doc, 1.0, 320.0, 180.0);
        assert_eq!(reason, Some(expected), "case={case}");
        assert_eq!(reason.is_none(), contract(&renderer, &doc, 1.0, 320.0, 180.0), "case={case}");
        assert_eq!(renderer.completed_viewport_reusable(&doc, 1.0, 320.0, 180.0), reason.is_none());
    }
}

#[test]
fn stationary_animation_completed_viewport_rejects_cached_map_and_old_transform_surface() {
    for scale in [1.0, 2.0] {
        for case in 0..3 {
            let mut renderer = Renderer::from_font_system(
                crate::layout::inline_layout::cache_test_font_system(false));
            let mut doc = renderer.load_html_vp(
                "<style>body{margin:0;background:white}#probe{width:40px;height:20px;background:red;transform:translateX(0px)}</style><div id=probe></div>",
                96.0, 64.0);
            let id = doc.get_element_by_id("probe").unwrap();
            doc.animation_overrides.insert(id, vec![("transform".into(), "translateX(4px)".into())]);
            let mut pixels = Pixmap::new((96.0 * scale) as u32, (64.0 * scale) as u32).unwrap();
            renderer.render_in_viewport(&mut doc, &mut pixels, scale, Some((96.0, 64.0)));
            assert!(renderer.completed_viewport_reusable(&doc, scale, 96.0, 64.0));
            assert!(!doc.animation_overrides.is_empty());
            let old_pixels = renderer.cached_content_surface.as_ref().unwrap().data().to_vec();
            match case {
                0 => renderer.cached_display_list_animation_sample.clear(),
                1 => renderer.cached_surface_animation_sample.clear(),
                _ => {
                    // Transform-only partial painting may leave the retained
                    // full surface at its prior sample even with fresh commands.
                    doc.animation_overrides.insert(id,
                        vec![("transform".into(), "translateX(8px)".into())]);
                    renderer.cached_display_list_animation_sample.clone_from(&doc.animation_overrides);
                    assert_eq!(renderer.cached_content_surface.as_ref().unwrap().data(), old_pixels);
                }
            }
            assert_eq!(renderer.completed_viewport_rejection(&doc, scale, 96.0, 64.0),
                Some(if case == 0 { "display_list_animation_sample_mismatch" }
                    else { "surface_animation_sample_mismatch" }));
            assert!(!renderer.completed_viewport_reusable(&doc, scale, 96.0, 64.0));
            let mut cold = Renderer::from_font_system(
                crate::layout::inline_layout::cache_test_font_system(false));
            let mut reference_doc = doc.clone();
            let mut expected = pixels.clone();
            cold.render_in_viewport(&mut reference_doc, &mut expected, scale, Some((96.0, 64.0)));
            renderer.invalidate_display_list();
            renderer.render_in_viewport(&mut doc, &mut pixels, scale, Some((96.0, 64.0)));
            assert_eq!(pixels.data(), expected.data(), "case={case} DPR={scale}");
            assert!(renderer.completed_viewport_reusable(&doc, scale, 96.0, 64.0));
        }
    }
}

#[test]
fn completed_viewport_reuse_rejects_pending_page_and_overlay_work() {
    let mut renderer = Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false));
    let mut doc = renderer.load_html_vp(
        "<style>body{margin:0;background:white}div{width:80px;height:40px;background:red}</style><div id=probe></div>",
        320.0, 180.0);
    let mut image = Pixmap::new(320, 180).unwrap();
    renderer.render_in_viewport(&mut doc, &mut image, 1.0, Some((320.0, 180.0)));
    assert!(renderer.completed_viewport_reusable(&doc, 1.0, 320.0, 180.0));
    assert!(!renderer.completed_viewport_reusable(&doc, 2.0, 320.0, 180.0));
    assert!(!renderer.completed_viewport_reusable(&doc, 1.0, 320.25, 180.0));
    doc.focused_box = doc.get_element_by_id("probe").unwrap();
    assert!(!renderer.completed_viewport_reusable(&doc, 1.0, 320.0, 180.0));
    doc.focused_box = 0;
    renderer.dynamic_bitmap_paint_pending = true;
    assert!(!renderer.completed_viewport_reusable(&doc, 1.0, 320.0, 180.0));
    renderer.dynamic_bitmap_paint_pending = false;
    renderer.pending_resource_relayout = true;
    assert!(!renderer.completed_viewport_reusable(&doc, 1.0, 320.0, 180.0));
    renderer.pending_resource_relayout = false;
    renderer.set_retained_scroll_native(true);
    assert!(!renderer.completed_viewport_reusable(&doc, 1.0, 320.0, 180.0));
    renderer.set_retained_scroll_native(false);
    assert!(renderer.completed_viewport_reusable(&doc, 1.0, 320.0, 180.0));
    renderer.invalidate_paint_only_display_list();
    assert!(!renderer.completed_viewport_reusable(&doc, 1.0, 320.0, 180.0));
}

#[test]
fn native_tiled_focus_damage_matches_cold_tiles_without_root_record() {
    for scale in [1.0_f32, 2.0] {
        let mut renderer = Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false));
        renderer.use_tiles = true;
        let mut doc = renderer.load_html_vp(
            "<style>body{margin:0;background:white}input{position:absolute;left:340px;top:140px;width:180px;height:28px;outline:none}div{height:1600px}</style><input id=edit value=a><div></div>",
            1100.0, 240.0);
        let id = doc.get_element_by_id("edit").unwrap();
        let mut image = Pixmap::new((1100.0 * scale) as u32, (240.0 * scale) as u32).unwrap();
        renderer.render(&mut doc, &mut image, scale);
        let before = renderer.animation_command_test_work;
        // Native focus ink alone; no author focus rules or geometry mutation.
        doc.focused_box = id;
        renderer.render(&mut doc, &mut image, scale);
        let after = renderer.animation_command_test_work;
        assert_eq!(after[1], before[1], "focus must retain root commands DPR={scale}");
        assert!(after[3] - before[3] <= 2,
            "only the two control-overlapping tiles may raster DPR={scale}");
        let mut cold = image.clone();
        renderer.invalidate_display_list();
        renderer.invalidate_raster_tiles_for_test();
        renderer.render(&mut doc, &mut cold, scale);
        assert_eq!(image.data(), cold.data(), "canonical tiled native AA DPR={scale}");
    }
}

#[test]
fn native_control_state_box_patch_matches_full_pixels_at_each_dpr() {
    for scale in [1.0, 2.0] {
        for html in [
            "<style>body{margin:0;background:#eef}input{position:absolute;left:20px;top:30px;width:180px;height:30px;outline:none;background:white;border:1px solid #888}input:focus{background:#abcdef;border-color:#123456}.other{position:absolute;left:260px;top:100px}</style><input id=edit value=a><p class=other>Unrelated text</p>",
            "<style>html{font-size:24px}body{margin:0;background:#eef}input{position:absolute;left:20px;top:30px;width:180px;height:30px;font-family:'Rune Cache Fixture';font-size:14px;line-height:1rem;border-radius:.25rem;outline:none;background:white;border:1px solid #888}input:focus{background:#abcdef;border-color:#123456}.other{position:absolute;left:260px;top:100px}</style><input id=edit value=abc><p class=other>Unrelated text</p>",
        ] {
        let make = || {
            Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false))
        };
        let mut renderer = make();
        let mut reference = make();
        let mut doc = renderer.load_html_vp(html, 360.0, 180.0);
        let mut oracle = reference.load_html_vp(html, 360.0, 180.0);
        let id = doc.get_element_by_id("edit").unwrap();
        let mut image = Pixmap::new((360.0 * scale) as u32, (180.0 * scale) as u32).unwrap();
        let mut full = image.clone();
        renderer.render(&mut doc, &mut image, scale);
        reference.render(&mut oracle, &mut full, scale);
        let untouched = image.data().to_vec();
        let node = doc.get_node(id).unwrap();
        let change = NativeControlStatePaint {
            node_id: id,
            before: node.style.clone(),
            border_rect: node.layout.border_rect,
            content_rect: node.layout.content_rect,
        };
        assert!(doc.set_focus_target(id, false));
        renderer.layout_engine().reset_layout_call_count();
        renderer.layout_engine().layout(&mut doc, 360.0);
        assert_eq!(
            renderer.layout_engine().layout_call_count(),
            0,
            "fixture must prove geometry reuse"
        );
        assert!(renderer.invalidate_native_control_state_paints(&doc, &[change]));
        let source_commands = renderer
            .cached_display_list
            .as_ref()
            .unwrap()
            .commands
            .as_ptr();
        image.fill(tiny_skia::Color::BLACK);
        renderer.render(&mut doc, &mut image, scale);
        assert_eq!(
            source_commands,
            renderer
                .cached_display_list
                .as_ref()
                .unwrap()
                .commands
                .as_ptr(),
            "render must not record the page again"
        );
        assert_eq!(renderer.native_control_paint_statistics().0, 1);
        let (boxes, commands) = renderer.native_control_local_record_statistics();
        assert_eq!(boxes, 1);
        assert!(
            commands < 20,
            "only the small control source may be recorded"
        );
        oracle.focused_box = oracle.get_element_by_id("edit").unwrap();
        oracle.style_dirty = true;
        reference.layout_engine().layout(&mut oracle, 360.0);
        reference.invalidate_display_list();
        reference.render(&mut oracle, &mut full, scale);
        let mismatch = image
            .pixels()
            .iter()
            .zip(full.pixels())
            .enumerate()
            .find(|(_, (a, b))| a != b)
            .map(|(index, (a, b))| (index, *a, *b));
        assert_eq!(mismatch, None, "state patch/full parity DPR={scale}");
        let row = (120.0 * scale) as usize;
        let start = (row * image.width() as usize + (270.0 * scale) as usize) * 4;
        assert_eq!(
            &image.data()[start..start + 4],
            &untouched[start..start + 4]
        );
        }
    }
}

#[test]
fn native_control_state_subtree_rejects_effects_without_command_mutation() {
    for effect in [
        "transform:translateX(7px)",
        "filter:blur(1px)",
        "backdrop-filter:blur(1px)",
        "box-shadow:2px 2px 3px red",
        "text-shadow:1px 1px red",
        "position:fixed",
    ] {
        let mut renderer = Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false));
        let html = format!("<style>body{{margin:0}}input{{position:absolute;left:20px;top:30px;width:180px;height:30px;outline:none;{effect}}}input:focus{{background:red}}</style><input id=edit value=abc>");
        let mut doc = renderer.load_html_vp(&html, 360.0, 180.0);
        let id = doc.get_element_by_id("edit").unwrap();
        let mut image = Pixmap::new(360, 180).unwrap();
        renderer.render(&mut doc, &mut image, 1.0);
        let original = renderer.cached_display_list.as_ref().unwrap().clone();
        let node = doc.get_node(id).unwrap();
        let change = NativeControlStatePaint {
            node_id: id, before: node.style.clone(),
            border_rect: node.layout.border_rect, content_rect: node.layout.content_rect,
        };
        assert!(doc.set_focus_target(id, false));
        renderer.layout_engine().layout(&mut doc, 360.0);
        assert!(!renderer.invalidate_native_control_state_paints(&doc, &[change]), "{effect}");
        assert_eq!(renderer.cached_display_list.as_ref().unwrap().commands,
            original.commands, "rejection must be atomic: {effect}");
        assert_eq!(renderer.cached_display_list.as_ref().unwrap().fixed_commands,
            original.fixed_commands, "fixed rejection must be atomic: {effect}");
    }
}

#[test]
fn native_control_outline_changes_reuse_geometry_and_clear_old_ink() {
    for scale in [1.0, 2.0] {
        for focus_outline in [
            "outline:5px dashed red;outline-offset:8px",
            "outline:50px solid red;outline-offset:-100px",
            "outline:6px double red;outline-offset:-100px",
        ] {
        let make = || {
            Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false))
        };
        let mut renderer = make();
        let mut reference = make();
        let html = format!("<style>body{{margin:0;background:#eef}}input{{position:absolute;left:40px;top:40px;width:180px;height:30px;outline:2px solid blue;outline-offset:3px}}input:focus{{{focus_outline}}}</style><input id=edit value=a>");
        let mut doc = renderer.load_html_vp(&html, 300.0, 150.0);
        let mut oracle = reference.load_html_vp(&html, 300.0, 150.0);
        let id = doc.get_element_by_id("edit").unwrap();
        let mut image = Pixmap::new((300.0 * scale) as u32, (150.0 * scale) as u32).unwrap();
        let mut full = image.clone();
        renderer.render(&mut doc, &mut image, scale);
        reference.render(&mut oracle, &mut full, scale);
        for focused in [true, false, true, false] {
            let node = doc.get_node(id).unwrap();
            let change = NativeControlStatePaint {
                node_id: id,
                before: node.style.clone(),
                border_rect: node.layout.border_rect,
                content_rect: node.layout.content_rect,
            };
            assert!(doc.set_focus_target(if focused { id } else { 0 }, false));
            renderer.layout_engine().reset_layout_call_count();
            renderer.layout_engine().layout(&mut doc, 300.0);
            assert_eq!(renderer.layout_engine().layout_call_count(), 0);
            assert!(renderer.invalidate_native_control_state_paints(&doc, &[change]));
            renderer.render(&mut doc, &mut image, scale);
            oracle.focused_box = if focused { oracle.get_element_by_id("edit").unwrap() } else { 0 };
            oracle.style_dirty = true;
            reference.layout_engine().layout(&mut oracle, 300.0);
            reference.invalidate_display_list();
            reference.render(&mut oracle, &mut full, scale);
            assert!(image.data() == full.data(), "outline patch/full parity DPR={scale} focus={focused} declaration={focus_outline}");
        }
        }
    }
}

#[test]
fn native_control_stable_unrelated_animation_does_not_force_page_record() {
    for scale in [1.0, 2.0] {
        let mut renderer =
            Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
        let html = "<style>body{margin:0;background:#eef}input{position:absolute;left:20px;top:30px;width:180px;height:30px;outline:none}#pulse{position:absolute;left:300px;top:120px;width:18px;height:18px;background:red;opacity:.5}</style><input id=edit value=a><div id=pulse></div>";
        let mut doc = renderer.load_html_vp(html, 360.0, 180.0);
        let id = doc.get_element_by_id("edit").unwrap();
        let pulse = doc.get_element_by_id("pulse").unwrap();
        doc.focused_box = id;
        doc.animation_overrides
            .insert(pulse, vec![("opacity".into(), "0.5".into())]);
        let mut image = Pixmap::new((360.0 * scale) as u32, (180.0 * scale) as u32).unwrap();
        renderer.render(&mut doc, &mut image, scale);
        let unchanged = image.clone();
        let commands = renderer
            .cached_display_list
            .as_ref()
            .unwrap()
            .commands
            .as_ptr();
        let border = doc.get_node(id).unwrap().layout.border_rect;
        assert!(doc.process_key_event(
            crate::dom::HtmlEventType::KeyDown,
            66,
            Some('b'),
            false,
            false,
            false,
            false
        ));
        renderer.invalidate_native_control(id, border);
        renderer.render(&mut doc, &mut image, scale);
        assert_eq!(
            commands,
            renderer
                .cached_display_list
                .as_ref()
                .unwrap()
                .commands
                .as_ptr()
        );
        assert_eq!(renderer.native_control_paint_statistics().0, 1);
        let mut reference =
            Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
        let mut full = image.clone();
        reference.render(&mut doc, &mut full, scale);
        let mismatch = image
            .pixels()
            .iter()
            .zip(full.pixels())
            .enumerate()
            .find(|(_, (a, b))| a != b)
            .map(|(index, (a, b))| (index, *a, *b));
        assert_eq!(mismatch, None, "animation/control full parity DPR={scale}");
        let start =
            ((125.0 * scale) as usize * image.width() as usize + (305.0 * scale) as usize) * 4;
        assert_eq!(
            &image.data()[start..start + 4],
            &unchanged.data()[start..start + 4]
        );
    }
}

#[test]
fn native_control_content_sized_and_vertical_textareas_preserve_geometry_invalidation() {
    for css in [
        "field-sizing:content;width:180px",
        "writing-mode:vertical-rl;width:180px;height:80px",
    ] {
        let mut renderer =
            Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
        let mut doc = renderer.load_html_vp(
            &format!("<textarea id=edit style='{css}'>a</textarea>"),
            360.0,
            180.0,
        );
        let id = doc.get_element_by_id("edit").unwrap();
        doc.focused_box = id;
        assert!(!doc.has_dirty_layout());
        assert!(doc.process_key_event(
            crate::dom::HtmlEventType::KeyDown,
            66,
            Some('b'),
            false,
            false,
            false,
            false
        ));
        assert!(
            doc.has_dirty_layout(),
            "real geometry-dependent textarea must stay dirty: {css}"
        );
    }
}

#[test]
fn native_control_command_index_tracks_list_lifetime_and_effect_guards() {
    use display_list::PaintCmd;
    let mut renderer =
        Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
    let mut doc = renderer.load_html_vp("<input id=edit value=a>", 240.0, 120.0);
    let id = doc.get_element_by_id("edit").unwrap();
    let mut image = Pixmap::new(240, 120).unwrap();
    renderer.render(&mut doc, &mut image, 1.0);
    let original = renderer.cached_display_list.as_ref().unwrap().clone();
    let control = renderer
        .native_control_commands
        .controls
        .get(&id)
        .unwrap()
        .command;
    let command = original.commands[control].clone();
    let build = |commands| {
        let mut list = display_list::DisplayList::new();
        list.commands = commands;
        NativeControlCommandIndex::build(&list, None)
    };
    assert!(!build(vec![command.clone()]).unsafe_effects);
    assert!(
        !build(vec![
            PaintCmd::PushTransform {
                node_id: id,
                transform: [1.0, 0.0, 0.0, 1.0, 7.0, 0.0]
            },
            command.clone(),
            PaintCmd::PopTransform
        ])
        .controls[&id]
            .eligible
    );
    assert!(
        build(vec![
            PaintCmd::PushTransform {
                node_id: id,
                transform: [1.0, 0.0, 0.0, 1.0, 7.0, 0.0]
            },
            PaintCmd::PopTransform,
            command.clone()
        ])
        .controls[&id]
            .eligible
    );
    assert!(!build(vec![command.clone(), command.clone()]).controls[&id].eligible);
    assert!(
        build(vec![
            PaintCmd::PushFilter {
                filters: Vec::new()
            },
            PaintCmd::PopFilter,
            command.clone()
        ])
        .unsafe_effects
    );
    assert!(
        build(vec![
            PaintCmd::BeginFixedPosition,
            command,
            PaintCmd::EndFixedPosition
        ])
        .controls[&id]
            .fixed
    );
    // A stale location must fail before mutating anything. Real list
    // publication always builds a replacement index at the same callsite.
    let other = original
        .commands
        .iter()
        .position(|command| !matches!(command, PaintCmd::FormElement { .. }))
        .unwrap();
    renderer
        .cached_display_list
        .as_mut()
        .unwrap()
        .commands
        .swap(other, control);
    let stale = renderer.cached_display_list.as_ref().unwrap().clone();
    renderer.pending_native_controls.insert(id);
    assert!(!renderer.patch_native_control_commands(&doc));
    assert_eq!(
        stale.commands,
        renderer.cached_display_list.as_ref().unwrap().commands
    );
    renderer.native_control_commands = NativeControlCommandIndex::build(&stale, None);
    assert!(renderer.patch_native_control_commands(&doc));
}

#[test]
#[ignore = "isolated command-update benchmark; run alone in release mode"]
fn native_control_command_index_many_unrelated_commands_benchmark() {
    let mut renderer =
        Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
    let mut doc = renderer.load_html_vp("<input id=edit value=a>", 360.0, 180.0);
    let id = doc.get_element_by_id("edit").unwrap();
    let mut image = Pixmap::new(720, 360).unwrap();
    renderer.render(&mut doc, &mut image, 2.0);
    let original = renderer.cached_display_list.as_ref().unwrap().clone();
    let mut cases = Vec::new();
    for count in [100usize, 1_000, 10_000] {
        let mut list = original.clone();
        for _ in 0..count {
            list.commands.push(display_list::PaintCmd::FillRect {
                rect: Rect::new(300.0, 140.0, 1.0, 1.0),
                color: Color::rgb(1, 2, 3),
                radius: [0.0; 4],
                radius_y: [0.0; 4],
            });
        }
        let index = NativeControlCommandIndex::build(&list, None);
        cases.push((count, list, index, Vec::new()));
    }
    renderer.paint_segments = None;
    for run in 0..12 {
        let order = if run % 2 == 0 { [0, 1, 2] } else { [2, 1, 0] };
        for case in order {
            let (count, list, index, samples) = &mut cases[case];
            std::mem::swap(renderer.cached_display_list.as_mut().unwrap(), list);
            std::mem::swap(&mut renderer.native_control_commands, index);
            let start = std::time::Instant::now();
            for edit in 0..2_000 {
                doc.find_webcore_mut(id).unwrap().value_state =
                    Some(if edit % 2 == 0 { "ab" } else { "a" }.into());
                renderer.pending_native_controls.insert(id);
                assert!(renderer.patch_native_control_commands(&doc));
            }
            let elapsed = start.elapsed().as_nanos() as f64 / 2_000.0;
            samples.push(elapsed);
            std::mem::swap(renderer.cached_display_list.as_mut().unwrap(), list);
            std::mem::swap(&mut renderer.native_control_commands, index);
            eprintln!("indexed control update unrelated={count} run={run} ns/edit={elapsed:.1}");
        }
    }
    for (count, _, _, mut samples) in cases {
        samples.sort_by(f64::total_cmp);
        eprintln!(
            "indexed control update unrelated={count} median_ns/edit={:.1}",
            samples[samples.len() / 2]
        );
    }
}

pub struct Renderer {
    pub font_system: FontSystem,
    system_fonts_pending: bool,
    system_font_reflow_pending: bool,
    pub swash_cache: SwashCache,
    pub component_registry: ComponentRegistry,
    layout_engine_inner: crate::layout::LayoutEngine,
    pub zoom: f32,
    scale: f32,
    canvas_background: tiny_skia::Color,
    retained_scroll: Option<retained_scroll::RetainedScroll>,
    retained_scroll_native: bool,
    retained_scroll_layer: Option<RetainedScrollLayer>,
    shape_buf: Option<Buffer>,
    ctrl_held: bool,
    shift_held: bool,
    touches: std::collections::HashMap<u64, (f64, f64)>,
    pinch_dist: Option<f32>,
    touch_centroid: Option<(f32, f32)>,
    cursor_physical: (f32, f32),
    viewport_h: f32,
    cached_display_list: Option<display_list::DisplayList>,
    background_attachments: background_attachment::BackgroundAttachments,
    // Samples baked into published commands, independent of presented pixels.
    cached_display_list_animation_sample: std::collections::HashMap<u32, Vec<(String, String)>>,
    background_position_commands: background_position::BackgroundPositionCommands,
    #[cfg(test)]
    animation_command_test_work: [u64; 4],
    committed_pixel_list: Option<display_list::DisplayList>,
    cached_display_list_viewport: (f32, f32),
    cached_display_list_raster_scale: f32,
    cached_display_list_scroll: (f32, f32),
    cached_animation_nested_scroll: Vec<(u32, u32, u32)>,
    cached_text_selection: Vec<(u32, usize, usize)>,
    cached_tile_paint_key: Option<(u64, f32, f32, f32, tiny_skia::Color)>,
    cached_scroll_x: f32,
    cached_scroll_y: f32,
    cached_paint_top: f32,
    cached_paint_bottom: f32,
    cached_hovered_id: u32,
    display_list_dirty: bool,
    cached_layout_generation: u64,
    cached_content_surface: Option<Pixmap>,
    painted_validation_overlay: Option<Rect>,
    cached_surface_animation_rects: Vec<Rect>,
    cached_surface_scale: f32,
    cached_surface_zoom: f32,
    cached_surface_scroll_x: f32,
    cached_surface_scroll_y: f32,
    cached_surface_layout_generation: u64,
    cached_surface_hovered_id: u32,
    cached_surface_active_id: u32,
    cached_surface_caret_visible: bool,
    cached_native_control: Option<NativeControlPaintState>,
    pending_native_controls: std::collections::HashSet<u32>,
    native_progress_clock: crate::types::native_progress::NativeProgressAnimations,
    native_progress_epoch: Option<crate::types::native_progress::NativeProgressDocumentEpoch>,
    native_progress_samples: std::collections::HashMap<u32, crate::types::native_progress::ProgressAnimationSample>,
    #[cfg(test)]
    native_control_local_records: (u64, u64),
    cached_surface_animation_sample: std::collections::HashMap<u32, Vec<(String, String)>>,
    native_control_commands: NativeControlCommandIndex,
    #[cfg(test)]
    native_control_paint_counts: (u64, u64),
    #[cfg(test)]
    native_control_framebuffer_copy_bytes: u64,
    #[cfg(test)]
    native_control_cache_copy_work: [u64; 3], // ROI bytes, full bytes, surface allocations
    native_vertical_goal: Option<(u32, usize, u64, Option<f32>)>,
    paint_only_display_list_dirty: bool,
    paint_only_animation_update: bool,
    dynamic_bitmap_paint_pending: bool,
    ordinary_hover_paint_pending: bool,
    dynamic_bitmap_damage_batch: Option<Vec<Rect>>,
    native_control_damage_batch: Option<Vec<Rect>>,
    #[cfg(test)]
    bitmap_region_test_work: [u64; 3],
    pending_resource_relayout: bool,
    last_resource_relayout: Option<std::time::Instant>,
    last_animation_layout_values: std::collections::HashMap<u32, Vec<(String, String)>>,
    next_idle_animation_sample: Option<std::time::Instant>,
    last_idle_scroll_x: f32,
    last_idle_scroll_y: f32,
    dirty_paint_rects: Vec<Rect>,
    pub content_offset_y: f32,
    /// Compositor layer tree — built after layout, used for scroll/transform/opacity.
    pub compositor: compositor::Compositor,
    /// Tile manager — caches rasterized tiles for fast scroll.
    pub tile_manager: tiles::TileManager,
    paint_segments: Option<compositor::PaintSegments>,
    retained_isolated_picture: Option<compositor::RetainedIsolatedPicture>,
    retained_group_rasters: std::sync::Arc<std::sync::Mutex<compositor::GroupRasterCache>>,
    retained_pictures_native: bool,
    retained_pictures_software: bool,
    retained_pictures: Vec<accelerate::PictureLayer>,
    retained_picture_counts: [u64; 4],
    retained_picture_trace_last: Option<&'static str>,
    retained_picture_trace_lines: u8,
    /// Whether to use tiled rendering (can be disabled for debugging).
    pub use_tiles: bool,
    #[cfg(test)]
    disable_opaque_occlusion: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct RendererMemoryStats {
    pub cached_content_surface_bytes: usize,
    pub cached_surface_bytes: usize,
    pub tile_surface_bytes: usize,
    pub tile_count: usize,
    pub display_list_commands: usize,
    pub display_list_estimated_bytes: usize,
    pub display_list_inline_bytes: usize,
    pub display_list_heap_bytes: usize,
    pub display_list_text_bytes: usize,
    pub display_list_image_bytes: usize,
    pub display_list_vector_bytes: usize,
}

fn copy_surface_shifted_y(src: &[u8], dst: &mut [u8], width: u32, height: u32, dy_px: i32) {
    let row_bytes = width as usize * 4;
    let height = height as i32;
    if row_bytes == 0 || height <= 0 {
        return;
    }
    if dy_px > 0 {
        let dy = dy_px.min(height) as usize;
        let rows = height as usize - dy;
        for row in 0..rows {
            let src_off = (row + dy) * row_bytes;
            let dst_off = row * row_bytes;
            if src_off + row_bytes <= src.len() && dst_off + row_bytes <= dst.len() {
                dst[dst_off..dst_off + row_bytes]
                    .copy_from_slice(&src[src_off..src_off + row_bytes]);
            }
        }
    } else if dy_px < 0 {
        let dy = (-dy_px).min(height) as usize;
        let rows = height as usize - dy;
        for row in (0..rows).rev() {
            let src_off = row * row_bytes;
            let dst_off = (row + dy) * row_bytes;
            if src_off + row_bytes <= src.len() && dst_off + row_bytes <= dst.len() {
                dst[dst_off..dst_off + row_bytes]
                    .copy_from_slice(&src[src_off..src_off + row_bytes]);
            }
        }
    }
}

fn bitmap_region_replay_supported(list: &display_list::DisplayList) -> bool {
    use display_list::PaintCmd;
    list.fixed_commands.is_empty() && !list.commands.iter().any(|command| matches!(command,
        PaintCmd::PushFilter { .. } | PaintCmd::BackdropFilter { .. }
        | PaintCmd::PushBlendMode { .. } | PaintCmd::PushTextGradient { .. }
        | PaintCmd::PushTextStroke { .. } | PaintCmd::PushGlyphPaint { .. })
        || matches!(command, PaintCmd::TextShadow { blur, .. } | PaintCmd::BoxShadow { blur, .. } if *blur > 0.0))
}

fn retained_tile_replay_phase(regional: bool, native_control: bool) -> crate::profile::Phase {
    if regional && native_control {
        crate::profile::Phase::DirectReplay
    } else {
        crate::profile::Phase::TileRaster
    }
}

#[cfg(test)]
mod native_cache_roi_tests {
    use super::*;

    thread_local! {
        static FORCE_FULL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static CHANGE_FONT_AFTER_PAINT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    pub(super) fn force_full() -> bool { FORCE_FULL.with(std::cell::Cell::get) }

    pub(super) fn after_paint(fonts: &mut FontSystem) {
        if CHANGE_FONT_AFTER_PAINT.with(|flag| flag.replace(false)) {
            let before = crate::layout::inline_layout::font_cache_scope(fonts);
            fonts.db_mut().set_sans_serif_family("ROI Postpaint Fence");
            assert_ne!(crate::layout::inline_layout::font_cache_scope(fonts), before);
        }
    }

    fn render(renderer: &mut Renderer, doc: &mut Document, pixels: &mut Pixmap,
        scale: f32, full: bool, change_fonts: bool) {
        struct Restore(bool, bool);
        impl Drop for Restore {
            fn drop(&mut self) {
                FORCE_FULL.with(|flag| flag.set(self.0));
                CHANGE_FONT_AFTER_PAINT.with(|flag| flag.set(self.1));
            }
        }
        let _restore = Restore(FORCE_FULL.with(|flag| flag.replace(full)),
            CHANGE_FONT_AFTER_PAINT.with(|flag| flag.replace(change_fonts)));
        renderer.render(doc, pixels, scale);
    }

    fn fixture(scale: f32, mode: usize) -> (Box<Renderer>, Document, Pixmap, u32) {
        let html = "<style>body{margin:0;height:1600px;background:#eef}input{position:absolute;left:20px;top:60px;width:180px;height:30px;font-family:'Rune Cache Fixture'}img{position:absolute;left:220px;top:80px;width:20px;height:20px}.fixed{position:fixed;right:10px;top:10px;font-family:'Rune Cache Fixture'}</style><input id=edit value=a><img id=image><div class=fixed>Fixed</div>";
        let mut renderer = Box::new(Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false)));
        renderer.use_tiles = true;
        if mode == 1 { renderer.set_retained_pictures_native(true); }
        if mode == 2 { renderer.set_retained_pictures_software(true); }
        let mut doc = renderer.load_html_vp(html, 300.0, 180.0);
        install_image(&mut doc, 40);
        let id = doc.get_element_by_id("edit").unwrap();
        assert!(doc.set_focus_target(id, false));
        let node = doc.find_webcore_mut(id).unwrap();
        node.input_cursor = 1;
        node.input_sel_anchor = 1;
        assert!(doc.process_key_event(crate::dom::HtmlEventType::KeyDown,
            66, Some('b'), false, false, false, false));
        if doc.style_dirty || doc.native_state_dirty || doc.has_dirty_layout() {
            let engine = renderer.layout_engine();
            engine.viewport_h = 180.0;
            engine.layout(&mut doc, 300.0);
        }
        assert!(!doc.style_dirty && !doc.native_state_dirty && !doc.has_dirty_layout());
        let mut pixels = Pixmap::new((300.0 * scale) as u32, (180.0 * scale) as u32).unwrap();
        renderer.render(&mut doc, &mut pixels, scale);
        (renderer, doc, pixels, id)
    }

    fn install_image(doc: &mut Document, value: u8) {
        let id = doc.get_element_by_id("image").unwrap();
        let node = doc.find_webcore_mut(id).unwrap();
        node.image_data = Some(std::sync::Arc::new(vec![value, 90, 150, 255]));
        node.image_width = 1;
        node.image_height = 1;
    }

    fn edit(renderer: &mut Renderer, doc: &mut Document, id: u32, character: char) {
        assert!(doc.process_key_event(crate::dom::HtmlEventType::KeyDown,
            character as u32, Some(character), false, false, false, false));
        assert!(!doc.style_dirty && !doc.native_state_dirty && !doc.has_dirty_layout());
        renderer.invalidate_native_control(id, doc.get_node(id).unwrap().layout.border_rect);
    }

    fn assert_pixels(actual: &Pixmap, expected: &Pixmap, context: &str) {
        assert_eq!((actual.width(), actual.height()), (expected.width(), expected.height()));
        let difference = actual.pixels().iter().zip(expected.pixels()).enumerate()
            .find(|(_, (a, b))| a != b)
            .map(|(index, (a, b))| (index % actual.width() as usize,
                index / actual.width() as usize, *a, *b));
        assert_eq!(difference, None, "{context}");
    }

    #[test]
    fn native_cache_roi_matches_full_copy_with_strict_traffic_and_no_allocations() {
        for scale in [1.0, 2.0] {
            for mode in 0..3 {
                let (mut actual, mut doc, mut pixels, id) = fixture(scale, mode);
                let (mut old, mut reference, mut expected, old_id) = fixture(scale, mode);
                let bytes = pixels.data().len() as u64;
                let a = actual.native_control_cache_copy_work;
                let b = old.native_control_cache_copy_work;
                let allocation = actual.cached_content_surface.as_ref().unwrap().data().as_ptr();
                for ch in ['c', 'd', 'e', 'f'] {
                    edit(&mut actual, &mut doc, id, ch);
                    edit(&mut old, &mut reference, old_id, ch);
                    render(&mut actual, &mut doc, &mut pixels, scale, false, false);
                    render(&mut old, &mut reference, &mut expected, scale, true, false);
                    assert_pixels(&pixels, &expected, "ROI versus full-copy output");
                    assert_pixels(actual.cached_content_surface.as_ref().unwrap(),
                        old.cached_content_surface.as_ref().unwrap(), "ROI versus full-copy cached base");
                    assert_eq!(actual.cached_content_surface.as_ref().unwrap().data().as_ptr(), allocation);
                }
                let roi = actual.native_control_cache_copy_work[0] - a[0];
                assert!(roi > 0 && roi < bytes, "four ROI copies must cost less than one viewport copy");
                assert_eq!(actual.native_control_cache_copy_work[1], a[1]);
                assert_eq!(actual.native_control_cache_copy_work[2], a[2]);
                assert_eq!(old.native_control_cache_copy_work[0], b[0]);
                assert_eq!(old.native_control_cache_copy_work[1] - b[1], bytes * 4);
                assert_eq!(old.native_control_cache_copy_work[2], b[2]);
                assert_eq!(roi, actual.native_control_paint_statistics().1 * 4);
            }
        }
    }

    #[test]
    fn native_cache_roi_rejects_mixed_full_font_scroll_resize_and_postpaint_font_changes() {
        for scale in [1.0, 2.0] {
            for mode in 0..3 {
                for case in ["mixed", "full-tile", "font", "scroll", "resize", "postpaint-font"] {
                    let (mut actual, mut doc, mut pixels, id) = fixture(scale, mode);
                    let (mut old, mut reference, mut expected, old_id) = fixture(scale, mode);
                    for (renderer, document, pixels, node_id) in [
                        (&mut actual, &mut doc, &mut pixels, id),
                        (&mut old, &mut reference, &mut expected, old_id),
                    ] {
                        if case == "mixed" {
                            install_image(document, 210);
                            let image = document.get_element_by_id("image").unwrap();
                            let rect = document.get_node(image).unwrap().layout.border_rect;
                            renderer.invalidate_resource_paint_rects(&[rect]);
                        } else if case == "font" {
                            renderer.font_system.db_mut().set_sans_serif_family("ROI Prepaint Fence");
                        } else if case == "scroll" {
                            document.scroll_y = 40.0;
                        } else if case == "resize" {
                            renderer.viewport_h = 190.0;
                            let engine = renderer.layout_engine();
                            engine.viewport_h = 190.0;
                            engine.layout_no_cascade(document, 300.0);
                            *pixels = Pixmap::new((300.0 * scale) as u32, (190.0 * scale) as u32).unwrap();
                        }
                        edit(renderer, document, node_id, 'c');
                        if case == "full-tile" {
                            renderer.tile_manager.invalidate_all();
                            if let Some(segments) = &mut renderer.paint_segments { segments.invalidate_all(); }
                        }
                    }
                    let before = actual.native_control_cache_copy_work;
                    let reference_before = old.native_control_cache_copy_work;
                    let font_matches_before = actual.cached_tile_paint_key.map(|key| key.0)
                        == Some(isolated_picture_font_generation(&actual.font_system));
                    let layout_matches_before = actual.cached_surface_layout_generation == doc.layout_generation;
                    let scroll_matches_before = (actual.cached_surface_scroll_x, actual.cached_surface_scroll_y)
                        == (doc.scroll_x, doc.scroll_y);
                    render(&mut actual, &mut doc, &mut pixels, scale, false, case == "postpaint-font");
                    render(&mut old, &mut reference, &mut expected, scale, true, case == "postpaint-font");
                    assert_pixels(&pixels, &expected, case);
                    assert_pixels(actual.cached_content_surface.as_ref().unwrap(),
                        old.cached_content_surface.as_ref().unwrap(), case);
                    assert_eq!(actual.native_control_cache_copy_work[0], before[0], "case={case}");
                    assert_eq!(actual.native_control_cache_copy_work[1] - before[1], pixels.data().len() as u64,
                        "fallback must execute a real full cache copy case={case}");
                    let allocations = actual.native_control_cache_copy_work[2] - before[2];
                    let canonical_allocations = old.native_control_cache_copy_work[2] - reference_before[2];
                    assert_eq!(allocations, canonical_allocations,
                        "exact canonical allocation oracle case={case} DPR={scale} mode={mode} prepaint font_match={font_matches_before} layout_match={layout_matches_before} scroll_match={scroll_matches_before}");
                    // Full-tile and post-paint font rejection alone do not
                    // retire backing storage. Pre-paint font/scroll/resize
                    // rejection invokes invalidate_display_list, which does.
                    if matches!(case, "full-tile" | "postpaint-font") {
                        assert_eq!(allocations, 0, "compatible backing must remain allocated case={case} DPR={scale} mode={mode}");
                    } else if matches!(case, "font" | "scroll" | "resize") {
                        assert_eq!(allocations, 1, "canonical invalidation retires the old backing case={case} DPR={scale} mode={mode}");
                    }
                }
            }
        }
    }
}

#[cfg(test)]
#[test]
fn native_control_regional_profile_classification_keeps_full_tile_fallback_visible() {
    use crate::profile::Phase;
    assert_eq!(retained_tile_replay_phase(true, true), Phase::DirectReplay);
    assert_eq!(retained_tile_replay_phase(false, true), Phase::TileRaster);
    assert_eq!(retained_tile_replay_phase(true, false), Phase::TileRaster);
    assert_eq!(retained_tile_replay_phase(false, false), Phase::TileRaster);
}

fn replay_bitmap_tile_region(
    list: &display_list::DisplayList, tile: &mut tiles::RasterTile,
    scale: f32, clear: tiny_skia::Color,
    fonts: &mut FontSystem, swash: &mut SwashCache, viewport_scroll: (f32, f32),
) -> bool {
    let Some(damage) = tile.bitmap_damage.take() else { return false; };
    if !bitmap_region_replay_supported(list) { return false; }
    tiles::refresh_retained_tile_region(tile, damage, scale, clear, |pixels, x, y, clip| {
        display_list_replay::replay_commands_on_surface(
            &list.commands, pixels, scale, Some((fonts, swash)), x, y,
            Some(viewport_scroll), Some(clip), None,
        );
    })
}

#[cfg(test)]
mod bitmap_region_tests {
    use super::*;
    use display_list::{DisplayList, ImageRef, PaintCmd};
    use std::sync::Arc;

    fn scene(state: usize, masked: bool) -> DisplayList {
        let mut list = DisplayList::new();
        list.commands.push(PaintCmd::FillRect {
            rect: Rect::new(-1024.0, -1024.0, 4096.0, 4096.0),
            color: Color::rgba(50, 100, 140, 85), radius: [0.0; 4], radius_y: [0.0; 4],
        });
        let rect = Rect::new(500.25, 498.5, 34.5, 26.75);
        let colors = [[200, 30, 60, 255], [25, 90, 230, 130], [0, 0, 0, 0]];
        list.commands.extend([
            PaintCmd::PushOpacity { alpha: 0.65 },
            PaintCmd::PushClip { rect, radius: [8.25; 4], radius_y: [5.5; 4] },
        ]);
        if masked {
            let data = (0..64).flat_map(|index| [255, 255, 255, if index % 3 == 0 { 50 } else { 200 }]).collect();
            list.commands.push(PaintCmd::PushMask {
                rect, no_clip: false, origin: rect, tile: rect,
                data: ImageRef::Owned(data, 8, 8), luminance: false,
                repeat_x_mode: 0, repeat_y_mode: 0,
            });
        }
        list.commands.extend([
            PaintCmd::PushOpacity { alpha: 0.55 },
            PaintCmd::Image { rect, data: ImageRef::Shared(Arc::new(colors[state].repeat(4)), 2, 2) },
            PaintCmd::PopOpacity,
        ]);
        if masked { list.commands.push(PaintCmd::PopMask); }
        list.commands.extend([
            PaintCmd::PopClip, PaintCmd::PopOpacity,
            PaintCmd::BeginFixedPosition,
            PaintCmd::FillRect {
                rect: Rect::new(509.5, 470.0, 3.25, 20.0), color: Color::rgba(20, 200, 80, 120),
                radius: [1.0; 4], radius_y: [1.0; 4],
            },
            PaintCmd::EndFixedPosition,
        ]);
        list
    }

    fn assert_pixels(actual: &Pixmap, expected: &Pixmap, context: &str) {
        let mismatch = actual.data().chunks_exact(4).zip(expected.data().chunks_exact(4))
            .enumerate().find(|(_, (a, b))| a != b)
            .map(|(index, (a, b))| (index % actual.width() as usize, index / actual.width() as usize,
                [a[0], a[1], a[2], a[3]], [b[0], b[1], b[2], b[3]]));
        assert!(mismatch.is_none(), "{context}: first pixel mismatch {mismatch:?}");
    }

    #[test]
    fn bitmap_region_tiles_resolved_rounded_outline_keeps_full_tiled_aa_exact() {
        use display_list::PaintCmd;
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        let mut swash = SwashCache::new();
        for scale in [1.0, 2.0] {
            for context in 0..3 {
                let mut list = display_list::DisplayList::new();
                list.commands.push(PaintCmd::FillRect {
                    rect: Rect::new(0.0, 0.0, 512.0, 512.0), color: Color::rgb(238, 238, 255),
                    radius: [0.0; 4], radius_y: [0.0; 4],
                });
                // Neutral focus ring: 2px width + 2px offset have already
                // expanded the 20,30,180,30 border into this outer ink rect.
                let rect = Rect::new(16.0, 26.0, 188.0, 38.0);
                if context == 1 {
                    list.commands.push(PaintCmd::PushClip { rect,
                        radius: [7.0; 4], radius_y: [7.0; 4] });
                } else if context == 2 {
                    list.commands.push(PaintCmd::PushOpacity { alpha: 0.7 });
                    list.commands.push(PaintCmd::PushFilter {
                        filters: vec![(0, 1.0, 0.0, 0.0, Color::TRANSPARENT)],
                    });
                }
                list.commands.push(PaintCmd::Outline {
                    rect, width: 2.0, color: Color::rgb(0, 95, 204), style: 1, offset: 2.0,
                    radii: [7.0; 4], radii_y: [7.0; 4],
                });
                if context == 1 { list.commands.push(PaintCmd::PopClip); }
                else if context == 2 {
                    list.commands.push(PaintCmd::PopFilter);
                    list.commands.push(PaintCmd::PopOpacity);
                }
                let side = (512.0_f32 * scale).ceil() as u32;
                let mut full = Pixmap::new(side, side).unwrap();
                display_list_replay::replay_commands_on_surface(&list.commands, &mut full, scale,
                    Some((&mut fonts, &mut swash)), 0.0, 0.0, Some((0.0, 0.0)), None, None);
                let mut tile = tiles::RasterTile {
                    tile_x: 0, tile_y: 0, pixmap: full.clone(), dirty: true,
                    bitmap_damage: Some(Rect::new(12.0, 22.0, 196.0, 46.0)),
                };
                let cleared = tiles::regional_clear_pixels_for_test();
                let regional = replay_bitmap_tile_region(&list, &mut tile, scale, tiny_skia::Color::TRANSPARENT,
                    &mut fonts, &mut swash, (0.0, 0.0));
                if context == 2 {
                    assert!(!regional, "mixed spatial effects must keep full tile fallback");
                    assert_eq!(tiles::regional_clear_pixels_for_test(), cleared);
                    assert_pixels(&tile.pixmap, &full, "rejected mixed replay must not write pixels");
                    tile.pixmap.fill(tiny_skia::Color::TRANSPARENT);
                    display_list_replay::replay_commands_on_surface(&list.commands, &mut tile.pixmap, scale,
                        Some((&mut fonts, &mut swash)), 0.0, 0.0, Some((0.0, 0.0)), None, None);
                } else {
                    assert!(regional);
                    assert_eq!(tiles::regional_clear_pixels_for_test() - cleared,
                        (196.0 * 46.0 * scale * scale) as u64);
                }
                assert_pixels(&tile.pixmap, &full, &format!("resolved outline DPR={scale} context={context}"));
            }
        }
    }

    #[test]
    fn bitmap_region_tiles_contained_rounded_border_keeps_full_tiled_aa_exact() {
        use display_list::PaintCmd;
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        let mut swash = SwashCache::new();
        for scale in [1.0, 2.0] {
            for css_clip in [false, true] {
                let mut list = display_list::DisplayList::new();
                list.commands.push(PaintCmd::FillRect {
                    rect: Rect::new(0.0, 0.0, 512.0, 512.0), color: Color::rgb(238, 238, 255),
                    radius: [0.0; 4], radius_y: [0.0; 4],
                });
                let rect = Rect::new(20.0, 30.0, 180.0, 30.0);
                if css_clip {
                    list.commands.push(PaintCmd::PushClip {
                        rect, radius: [3.0; 4], radius_y: [3.0; 4],
                    });
                }
                list.commands.extend([
                    PaintCmd::FillRect { rect, color: Color::rgb(255, 255, 255),
                        radius: [3.0; 4], radius_y: [3.0; 4] },
                    PaintCmd::Border { rect, widths: [1.0; 4], colors: [Color::rgb(171, 171, 171); 4],
                        styles: [1; 4], radii: [3.0; 4], radii_y: [3.0; 4], opacity: 1.0 },
                ]);
                if css_clip { list.commands.push(PaintCmd::PopClip); }
                let side = (512.0_f32 * scale).ceil() as u32;
                let mut full = Pixmap::new(side, side).unwrap();
                display_list_replay::replay_commands_on_surface(&list.commands, &mut full, scale,
                    Some((&mut fonts, &mut swash)), 0.0, 0.0, Some((0.0, 0.0)), None, None);
                let mut tile = tiles::RasterTile {
                    tile_x: 0, tile_y: 0, pixmap: full.clone(), dirty: true,
                    bitmap_damage: Some(inflate_rect(rect, 8.0)),
                };
                let cleared = tiles::regional_clear_pixels_for_test();
                assert!(replay_bitmap_tile_region(&list, &mut tile, scale, tiny_skia::Color::TRANSPARENT,
                    &mut fonts, &mut swash, (0.0, 0.0)));
                assert_eq!(tiles::regional_clear_pixels_for_test() - cleared,
                    (196.0 * 46.0 * scale * scale) as u64);
                assert_pixels(&tile.pixmap, &full, &format!("rounded numeric DPR={scale} CSS clip={css_clip}"));
            }
        }
    }

    #[test]
    fn bitmap_region_tiles_document_origin_fractional_dpr_masks_and_transparency_are_exact() {
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        let mut swash = SwashCache::new();
        let damage = Rect::new(499.0, 497.0, 37.0, 30.0);
        for scale in [1.0, 1.25, 2.0] {
            for clear in [tiny_skia::Color::TRANSPARENT, tiny_skia::Color::from_rgba8(230, 240, 250, 160)] {
                for masked in [false, true] {
                    for (tx, ty) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        let side = (512.0_f32 * scale).ceil() as u32;
                        let origin = (tx as f32 * 512.0, ty as f32 * 512.0);
                        let viewport = (0.0, 40.0);
                        let mut tile = tiles::RasterTile { tile_x: tx, tile_y: ty,
                            pixmap: Pixmap::new(side, side).unwrap(), dirty: false, bitmap_damage: None };
                        tile.pixmap.fill(clear);
                        display_list_replay::replay_tile_with_scroll_and_transform_overrides(
                            &scene(0, masked), &mut tile.pixmap, scale, &mut fonts, &mut swash,
                            origin.0, origin.1, viewport.0, viewport.1, None);
                        let allocation = tile.pixmap.data().as_ptr();
                        for state in [1, 2, 0] {
                            let before = tile.pixmap.clone();
                            let list = scene(state, masked);
                            let mut expected = Pixmap::new(side, side).unwrap();
                            expected.fill(clear);
                            display_list_replay::replay_tile_with_scroll_and_transform_overrides(
                                &list, &mut expected, scale, &mut fonts, &mut swash,
                                origin.0, origin.1, viewport.0, viewport.1, None);
                            tile.bitmap_damage = Some(damage);
                            let cleared = tiles::regional_clear_pixels_for_test();
                            assert!(replay_bitmap_tile_region(&list, &mut tile, scale, clear,
                                &mut fonts, &mut swash, viewport), "DPR {scale} must keep the full-coordinate regional path");
                            let cleared = tiles::regional_clear_pixels_for_test() - cleared;
                            assert!(cleared > 0 && cleared < u64::from(side) * u64::from(side) / 16,
                                "strictly smaller clear: {cleared} vs {}", side * side);
                            assert_eq!(allocation, tile.pixmap.data().as_ptr());
                            assert_pixels(&tile.pixmap, &expected,
                                &format!("DPR={scale}, tile={tx},{ty}, mask={masked}, state={state}, clear={clear:?}"));
                            assert!(before.data() != tile.pixmap.data(), "real pixels must change");
                        }
                    }
                }
            }
        }
    }

    #[test]
    #[ignore = "isolated operation-count regression: process-wide RasterText profiler"]
    fn bitmap_region_tiles_skip_static_text_raster() {
        // RasterText is the existing process-wide profiler: run this focused
        // operation-count fixture alone, as with other profiling regressions.
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        let mut swash = SwashCache::new();
        let mut before = scene(0, false);
        before.commands.push(PaintCmd::Text {
            font_synthesis: Default::default(),
            font_features: None,
            selection: None, x: 20.0, y: 80.0, text: "Static table text".into(),
            font_family: "sans-serif".into(), font_size: 16.0, font_weight: 400,
            font_style: 0, font_stretch: 100.0, line_height: 20.0, color: Color::BLACK,
            decoration: Default::default(), letter_spacing: 0.0, word_spacing: 0.0, small_caps: false,
        });
        let mut after = scene(1, false);
        after.commands.push(before.commands.last().unwrap().clone());
        let mut tile = tiles::RasterTile { tile_x: 0, tile_y: 0,
            pixmap: Pixmap::new(512, 512).unwrap(), dirty: false, bitmap_damage: None };
        tile.pixmap.fill(tiny_skia::Color::WHITE);
        display_list_replay::replay_tile_with_scroll_and_transform_overrides(
            &before, &mut tile.pixmap, 1.0, &mut fonts, &mut swash, 0.0, 0.0, 0.0, 40.0, None);
        crate::profile::enable();
        let text = crate::profile::Phase::RasterText as usize;
        let start = crate::profile::snapshot().timings[text].count;
        tile.bitmap_damage = Some(Rect::new(499.0, 497.0, 37.0, 30.0));
        assert!(replay_bitmap_tile_region(&after, &mut tile, 1.0, tiny_skia::Color::WHITE,
            &mut fonts, &mut swash, (0.0, 40.0)));
        let regional = crate::profile::snapshot().timings[text].count - start;
        let mut expected = Pixmap::new(512, 512).unwrap();
        expected.fill(tiny_skia::Color::WHITE);
        let start = crate::profile::snapshot().timings[text].count;
        display_list_replay::replay_tile_with_scroll_and_transform_overrides(
            &after, &mut expected, 1.0, &mut fonts, &mut swash, 0.0, 0.0, 0.0, 40.0, None);
        let full = crate::profile::snapshot().timings[text].count - start;
        assert_eq!(regional, 0, "static text outside bitmap damage must not rasterize");
        assert_eq!(full, 1, "canonical full tile must rasterize that same text");
        assert_pixels(&tile.pixmap, &expected, "local damage must retain static glyph pixels exactly");
    }

    #[test]
    fn bitmap_region_tiles_spatial_effects_keep_the_full_replay_fallback() {
        let mut list = scene(1, false);
        list.commands.insert(0, PaintCmd::PushFilter { filters: vec![(0, 12.0, 0.0, 0.0, Color::BLACK)] });
        list.commands.push(PaintCmd::PopFilter);
        assert!(!bitmap_region_replay_supported(&list));
        let mut tile = tiles::RasterTile { tile_x: 0, tile_y: 0,
            pixmap: Pixmap::new(512, 512).unwrap(), dirty: true,
            bitmap_damage: Some(Rect::new(10.0, 10.0, 5.0, 5.0)) };
        tile.pixmap.fill(tiny_skia::Color::WHITE);
        let before = tile.pixmap.clone();
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        assert!(!replay_bitmap_tile_region(&list, &mut tile, 1.0, tiny_skia::Color::WHITE,
            &mut fonts, &mut SwashCache::new(), (0.0, 40.0)));
        assert_pixels(&tile.pixmap, &before, "unsupported effect must not clear pixels");
        assert!(tile.bitmap_damage.is_none() && tile.dirty);
        let mut blend = scene(1, false);
        blend.commands.insert(0, PaintCmd::PushBlendMode { mode: 1 });
        blend.commands.push(PaintCmd::PopBlendMode);
        assert!(!bitmap_region_replay_supported(&blend));
    }
}

fn fill_physical_rect(
    pixmap: &mut Pixmap,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    color: tiny_skia::Color,
) {
    if w == 0 || h == 0 {
        return;
    }
    if color.is_opaque() {
        let x0 = x.min(pixmap.width()) as usize;
        let y0 = y.min(pixmap.height()) as usize;
        let x1 = x.saturating_add(w).min(pixmap.width()) as usize;
        let y1 = y.saturating_add(h).min(pixmap.height()) as usize;
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let stride = pixmap.width() as usize;
        let pixel = color.premultiply().to_color_u8();
        let pixels = pixmap.pixels_mut();
        for row in y0..y1 {
            pixels[row * stride + x0..row * stride + x1].fill(pixel);
        }
        return;
    }
    let mut paint = Paint::default();
    paint.set_color(color);
    if let Some(rect) = SkRect::from_xywh(x as f32, y as f32, w as f32, h as f32) {
        pixmap.fill_rect(rect, &paint, Transform::identity(), None);
    }
}

#[test]
fn opaque_physical_fill_matches_tiny_skia() {
    let color = tiny_skia::Color::from_rgba8(23, 87, 151, 255);
    for (x, y, w, h) in [(2, 3, 7, 6), (0, 0, 16, 12), (13, 9, 9, 9)] {
        let mut actual = Pixmap::new(16, 12).unwrap();
        let mut expected = Pixmap::new(16, 12).unwrap();
        actual.fill(tiny_skia::Color::from_rgba8(17, 19, 29, 255));
        expected.fill(tiny_skia::Color::from_rgba8(17, 19, 29, 255));
        fill_physical_rect(&mut actual, x, y, w, h, color);
        let mut paint = Paint::default();
        paint.set_color(color);
        expected.fill_rect(
            SkRect::from_xywh(x as f32, y as f32, w as f32, h as f32).unwrap(),
            &paint,
            Transform::identity(),
            None,
        );
        assert_eq!(actual.data(), expected.data());
    }
}

#[test]
fn offscreen_image_publication_invalidates_retained_preview() {
    let mut renderer = Renderer::new();
    renderer.use_tiles = true;
    let mut doc = renderer.load_html_vp(
        "<style>body{margin:0}</style><div style='height:2000px'></div><img id='image' width='80' height='40'><div style='height:100px'></div>",
        160.0, 80.0,
    );
    let id = doc.get_element_by_id("image").unwrap();
    let install = |doc: &mut Document, red: u8| {
        crate::html::set_image_on_node(
            doc.find_webcore_mut(id).unwrap(),
            vec![red, 0, 0, 255],
            1,
            1,
        );
    };
    install(&mut doc, 40);
    let rect = doc.find_webcore(id).unwrap().layout.border_rect;
    let mut surface = Pixmap::new(160, 80).unwrap();
    doc.scroll_y = rect.y;
    renderer.render(&mut doc, &mut surface, 1.0);
    assert_eq!(surface.pixel(10, 10).unwrap().red(), 40);
    doc.scroll_y = 0.0;
    renderer.render(&mut doc, &mut surface, 1.0);
    install(&mut doc, 200);
    assert!(
        !renderer.invalidate_resource_paint_rects(&[rect]),
        "offscreen resources must not repaint the current viewport"
    );
    doc.scroll_y = rect.y;
    renderer.render(&mut doc, &mut surface, 1.0);
    assert_eq!(
        surface.pixel(10, 10).unwrap().red(),
        200,
        "scrolling back must use the final buffer, not the retained preview"
    );
}

#[test]
fn software_video_updates_retain_static_overlays_and_match_fresh_paint() {
    let html = r#"<style>
        html, body { width:100%; height:100%; overflow:hidden; }
        body { margin:0; background:#234; }
        video { position:fixed; inset:0; width:100%; height:100%; object-fit:cover; }
        #overlay { position:fixed; left:20px; top:30px; color:white;
            font:20px sans-serif; text-shadow:0 2px 12px black; }
        </style><video id="video" controls></video><div id="overlay">Video overlay</div>"#;
    for (opaque_background, scale) in [(false, 1.0), (false, 2.0), (true, 1.0), (true, 2.0)] {
        let html = if opaque_background {
            html.replace("video {", "video { background:black;")
        } else {
            html.to_owned()
        };
        let mut renderer = Renderer::new();
        renderer.use_tiles = true;
        let mut doc = renderer.load_html_vp(&html, 320.0, 180.0);
        let id = doc.get_element_by_id("video").unwrap();
        let mut actual = Pixmap::new((320.0 * scale) as u32, (180.0 * scale) as u32).unwrap();
        let mut retained_overlay = None;
        for frame in 0..3 {
            let node = doc.find_webcore_mut(id).unwrap();
            node.image_data = Some(std::sync::Arc::new(
                [40 + frame * 50, 100, 180, 255].repeat(64),
            ));
            node.image_width = 8;
            node.image_height = 8;
            node.media_paused = false;
            node.media_duration = Some(10.0);
            node.media_current_time = frame as f32;
            let rect = node.layout.content_rect;
            if frame != 0 {
                renderer.invalidate_paint_only_display_list();
                renderer.invalidate_paint_rects([rect]);
            }
            renderer.render(&mut doc, &mut actual, scale);
            if opaque_background {
                assert!(
                    renderer
                        .paint_segments
                        .as_ref()
                        .unwrap()
                        .segments
                        .iter()
                        .filter(|segment| !segment.fixed)
                        .all(|segment| segment.tiles.tiles.is_empty()),
                    "fully hidden background was rasterized"
                );
            }
            if frame != 0 {
                let video = renderer
                    .paint_segments
                    .as_ref()
                    .unwrap()
                    .segments
                    .iter()
                    .find(|segment| {
                        segment
                            .list
                            .commands
                            .iter()
                            .any(|cmd| matches!(cmd, display_list::PaintCmd::Image { .. }))
                    })
                    .unwrap();
                assert_eq!(
                    video.fixed_surface.is_none(),
                    opaque_background,
                    "opaque_background={opaque_background}, scale={scale}"
                );
            }
            let overlay = renderer
                .paint_segments
                .as_ref()
                .unwrap()
                .segments
                .iter()
                .find(|segment| {
                    segment.list.commands.iter().any(|cmd| {
                        matches!(cmd,
                    display_list::PaintCmd::TextShadow { text, .. } if text == "Video overlay")
                    })
                })
                .unwrap()
                .fixed_surface
                .as_ref()
                .unwrap();
            if let Some(previous) = retained_overlay {
                assert_eq!(
                    overlay.image.data().as_ptr(),
                    previous,
                    "static overlay was rerasterized"
                );
            }
            retained_overlay = Some(overlay.image.data().as_ptr());
            let mut reference = Renderer::new();
            reference.use_tiles = true;
            reference.disable_opaque_occlusion = true;
            let mut expected = Pixmap::new(actual.width(), actual.height()).unwrap();
            reference.render(&mut doc, &mut expected, scale);
            if opaque_background {
                assert!(
                    reference
                        .paint_segments
                        .as_ref()
                        .unwrap()
                        .segments
                        .iter()
                        .filter(|segment| !segment.fixed)
                        .any(|segment| !segment.tiles.tiles.is_empty()),
                    "reference did not paint the hidden background"
                );
            }
            let difference = actual
                .data()
                .iter()
                .zip(expected.data())
                .position(|(a, b)| a != b);
            assert_eq!(
                difference, None,
                "frame={frame}, scale={scale}, opaque={opaque_background}"
            );
        }
    }
}

#[test]
#[ignore = "run explicitly when measuring fullscreen software video composition"]
fn benchmark_fullscreen_video_occlusion() {
    let html = "<style>html,body{width:100%;height:100%;overflow:hidden}body{margin:0;background:#234}
        video{position:fixed;inset:0;width:100%;height:100%;object-fit:cover;background:black}
        #overlay{position:fixed;left:20px;top:30px;color:white;font:20px sans-serif;text-shadow:0 2px 12px black}
        </style><video id='video' controls></video><div id='overlay'>Video overlay</div>";
    let frames = [
        std::sync::Arc::new([40, 100, 180, 255].repeat(1920 * 1080)),
        std::sync::Arc::new([90, 100, 180, 255].repeat(1920 * 1080)),
    ];
    for trial in 0..4 {
        for disabled in if trial % 2 == 0 {
            [true, false]
        } else {
            [false, true]
        } {
            let mut renderer = Renderer::new();
            renderer.use_tiles = true;
            renderer.disable_opaque_occlusion = disabled;
            let mut doc = renderer.load_html_vp(html, 1920.0, 1080.0);
            let id = doc.get_element_by_id("video").unwrap();
            let mut pixels = Pixmap::new(3840, 2160).unwrap();
            let mut total = std::time::Duration::ZERO;
            for frame in 0..16 {
                let node = doc.find_webcore_mut(id).unwrap();
                node.image_data = Some(frames[frame % 2].clone());
                node.image_width = 1920;
                node.image_height = 1080;
                node.media_paused = false;
                node.media_duration = Some(20.0);
                node.media_current_time = frame as f32;
                let rect = node.layout.content_rect;
                renderer.invalidate_paint_only_display_list();
                renderer.invalidate_paint_rects([rect]);
                let start = std::time::Instant::now();
                renderer.render(&mut doc, &mut pixels, 2.0);
                if frame >= 4 {
                    total += start.elapsed();
                }
                std::hint::black_box(pixels.data());
            }
            eprintln!(
                "fullscreen CPU composition trial={trial} occlusion={} x12: {total:?}",
                !disabled
            );
        }
    }
}

fn fill_viewport_clip(pixmap: &mut Pixmap, clip: Rect, scale: f32, color: tiny_skia::Color) {
    let x = (clip.x * scale).floor().max(0.0) as u32;
    let y = (clip.y * scale).floor().max(0.0) as u32;
    let right = (clip.right() * scale)
        .ceil()
        .min(pixmap.width() as f32)
        .max(x as f32) as u32;
    let bottom = (clip.bottom() * scale)
        .ceil()
        .min(pixmap.height() as f32)
        .max(y as f32) as u32;
    fill_physical_rect(
        pixmap,
        x,
        y,
        right.saturating_sub(x),
        bottom.saturating_sub(y),
        color,
    );
}

fn control_damage_device_rect(
    clip: Rect,
    scale: f32,
    width: u32,
    height: u32,
) -> Option<tiny_skia::IntRect> {
    tiny_skia::IntRect::from_ltrb(
        (clip.x * scale).floor().max(0.0).min(width as f32) as i32,
        (clip.y * scale).floor().max(0.0).min(height as f32) as i32,
        (clip.right() * scale).ceil().max(0.0).min(width as f32) as i32,
        (clip.bottom() * scale).ceil().max(0.0).min(height as f32) as i32,
    )
}

fn replace_pixmap_region(target: &mut Pixmap, source: &Pixmap, rect: tiny_skia::IntRect) -> u64 {
    let stride = target.width() as usize * 4;
    let row_bytes = rect.width() as usize * 4;
    for row in 0..rect.height() as usize {
        let start = (rect.y() as usize + row) * stride + rect.x() as usize * 4;
        target.data_mut()[start..start + row_bytes]
            .copy_from_slice(&source.data()[start..start + row_bytes]);
    }
    row_bytes as u64 * rect.height() as u64
}

fn viewport_clip_from_doc_rect(
    rect: Rect,
    scroll_x: f32,
    scroll_y: f32,
    view_w: f32,
    view_h: f32,
) -> Option<Rect> {
    let x0 = (rect.x - scroll_x).max(0.0);
    let y0 = (rect.y - scroll_y).max(0.0);
    let x1 = (rect.right() - scroll_x).min(view_w);
    let y1 = (rect.bottom() - scroll_y).min(view_h);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some(Rect::new(x0, y0, x1 - x0, y1 - y0))
}

fn inflate_rect(rect: Rect, amount: f32) -> Rect {
    Rect::new(
        rect.x - amount,
        rect.y - amount,
        rect.w + amount * 2.0,
        rect.h + amount * 2.0,
    )
}

fn rect_union(a: Rect, b: Rect) -> Rect {
    let left = a.x.min(b.x);
    let top = a.y.min(b.y);
    let right = a.right().max(b.right());
    let bottom = a.bottom().max(b.bottom());
    Rect::new(left, top, right - left, bottom - top)
}

fn rect_intersects(a: Rect, b: Rect) -> bool {
    a.x < b.right() && a.right() > b.x && a.y < b.bottom() && a.bottom() > b.y
}

pub fn retained_paint_band_for_doc(doc: &Document, viewport_w: f32, viewport_h: f32) -> Rect {
    let doc_h = doc.cached_scroll_height().max(viewport_h);
    const OVERSCAN_VIEWPORTS: f32 = 1.5;
    const MIN_OVERSCAN_CSS_PX: f32 = 1200.0;
    let overscan = (viewport_h * OVERSCAN_VIEWPORTS).max(MIN_OVERSCAN_CSS_PX);
    let top = (doc.scroll_y - overscan).max(0.0);
    let bottom = (doc.scroll_y + viewport_h + overscan).min(doc_h);
    Rect::new(
        doc.scroll_x,
        top,
        doc.root.layout.margin_rect.w.max(viewport_w).max(1.0),
        (bottom - top).max(0.0),
    )
}

#[cfg(test)]
mod retained_paint_band_tests {
    use super::*;

    #[test]
    fn far_offscreen_media_enters_band_only_when_scrolled_near() {
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp("<div style='height:10000px'></div>", 1280.0, 820.0);
        let initial = retained_paint_band_for_doc(&doc, 1280.0, 820.0);
        assert!(initial.bottom() < 3200.0);
        doc.scroll_y = 3000.0;
        let scrolled = retained_paint_band_for_doc(&doc, 1280.0, 820.0);
        assert!(scrolled.y <= 3200.0 && scrolled.bottom() > 3200.0);
    }
}

#[cfg(test)]
mod idle_media_damage_tests {
    use super::*;

    fn frame(time: f32, color: [u8; 4]) -> crate::video::VideoFrame {
        crate::video::VideoFrame { presentation_size: None, width: 2, height: 2,
            rgba: std::sync::Arc::new(color.repeat(4)), timestamp: time }
    }

    fn fixture(top: usize, controls: bool) -> (Renderer, Document, u32, std::time::Instant) {
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp(&format!(
            "<style>body{{margin:0}}video{{display:block;width:80px;height:40px}}</style>\
             <div style='height:{top}px'></div><video id=clip src='test:synthetic' preload=none {}></video>",
            if controls { "controls" } else { "" }), 320.0, 180.0);
        let id = doc.get_element_by_id("clip").unwrap();
        assert!(doc.media_present_video_frame(id, frame(0.0, [180, 40, 90, 255])));
        assert!(doc.media_play(id));
        renderer.layout_engine().layout(&mut doc, 320.0);
        let mut image = Pixmap::new(320, 180).unwrap();
        renderer.render(&mut doc, &mut image, 1.0);
        assert!(!renderer.display_list_dirty);
        let now = std::time::Instant::now();
        doc.media_states.get_mut(&id).unwrap().last_tick = Some(now);
        (renderer, doc, id, now)
    }

    #[test]
    fn idle_media_clock_without_new_frame_preserves_commands_and_pixels() {
        for controls in [false, true] {
            let (mut renderer, mut doc, id, now) = fixture(0, controls);
            let old = doc.find_webcore(id).unwrap().image_data.clone().unwrap();
            let work = renderer.animation_command_work_for_test();
            for elapsed in [10, 30, 60] {
                assert_eq!(renderer.tick_idle_media(&mut doc,
                    now + std::time::Duration::from_millis(elapsed), 320.0, 180.0), (true, false));
                assert!(!renderer.display_list_dirty);
                assert!(renderer.dirty_paint_rects.is_empty());
                assert!(std::sync::Arc::ptr_eq(&old, doc.find_webcore(id).unwrap().image_data.as_ref().unwrap()));
            }
            assert_eq!(renderer.animation_command_work_for_test(), work);
        }
    }

    #[test]
    fn idle_media_accepted_offscreen_frame_refreshes_scroll_entry_without_redraw() {
        let (mut renderer, mut doc, id, now) = fixture(7000, false);
        let next = frame(0.01, [20, 170, 210, 255]);
        let new = next.rgba.clone();
        assert!(doc.media_queue_video_frames(id, vec![next]));
        assert_eq!(renderer.tick_idle_media(&mut doc,
            now + std::time::Duration::from_millis(20), 320.0, 180.0), (true, false));
        assert!(std::sync::Arc::ptr_eq(&new, doc.find_webcore(id).unwrap().image_data.as_ref().unwrap()));
        doc.scroll_y = 6950.0;
        let mut actual = Pixmap::new(320, 180).unwrap();
        renderer.render(&mut doc, &mut actual, 1.0);
        let mut fresh = Renderer::new();
        let mut expected = Pixmap::new(320, 180).unwrap();
        fresh.render(&mut doc, &mut expected, 1.0);
        assert_eq!(actual.data(), expected.data());
    }

    #[test]
    fn idle_media_accepted_visible_frame_and_controls_request_paint() {
        for controls in [false, true] {
            let (mut renderer, mut doc, id, now) = fixture(0, controls);
            assert!(doc.media_queue_video_frames(id, vec![frame(0.01, [20, 170, 210, 255])]));
            assert_eq!(renderer.tick_idle_media(&mut doc,
                now + std::time::Duration::from_millis(20), 320.0, 180.0), (true, true));
            assert!(!renderer.dirty_paint_rects.is_empty());
            let mut actual = Pixmap::new(320, 180).unwrap();
            renderer.render(&mut doc, &mut actual, 1.0);
            let mut fresh = Renderer::new();
            let mut expected = Pixmap::new(320, 180).unwrap();
            fresh.render(&mut doc, &mut expected, 1.0);
            assert_eq!(actual.data(), expected.data(), "controls={controls}");
        }
    }

    #[test]
    fn idle_media_transformed_publication_uses_canonical_fallback_pixels() {
        for (top, translation) in [(7000, -7000), (0, 7000)] {
            for controls in [false, true] {
                let (mut renderer, mut doc, id, now) = fixture(top, controls);
                crate::css::apply_property(std::sync::Arc::make_mut(
                    &mut doc.find_webcore_mut(id).unwrap().style), "transform",
                    &format!("translateY({translation}px)"));
                renderer.invalidate_display_list();
                let mut actual = Pixmap::new(320, 180).unwrap();
                renderer.render(&mut doc, &mut actual, 1.0);
                assert!(doc.media_queue_video_frames(id, vec![frame(0.01, [20, 170, 210, 255])]));
                assert_eq!(renderer.tick_idle_media(&mut doc,
                    now + std::time::Duration::from_millis(20), 320.0, 180.0), (true, true));
                assert!(renderer.display_list_dirty, "unproven transformed damage must use full fallback");
                renderer.render(&mut doc, &mut actual, 1.0);
                let mut fresh = Renderer::new();
                let mut expected = Pixmap::new(320, 180).unwrap();
                fresh.render(&mut doc, &mut expected, 1.0);
                assert_eq!(actual.data(), expected.data(), "top={top}/controls={controls}");
            }
        }
    }
}

fn rect_area(rect: Rect) -> f32 {
    rect.w.max(0.0) * rect.h.max(0.0)
}

fn coalesce_dirty_rects(mut rects: Vec<Rect>, viewport: Rect) -> Vec<Rect> {
    const MAX_RECTS: usize = 16;
    const MERGE_PAD: f32 = 24.0;
    if rects.is_empty() {
        return rects;
    }
    let mut merged: Vec<Rect> = Vec::new();
    for mut rect in rects.drain(..) {
        let x0 = rect.x.max(viewport.x);
        let y0 = rect.y.max(viewport.y);
        let x1 = rect.right().min(viewport.right());
        let y1 = rect.bottom().min(viewport.bottom());
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        rect = Rect::new(x0, y0, x1 - x0, y1 - y0);
        let padded = inflate_rect(rect, MERGE_PAD);
        if let Some(existing) = merged
            .iter_mut()
            .find(|existing| rect_intersects(inflate_rect(**existing, MERGE_PAD), padded))
        {
            *existing = rect_union(*existing, rect);
        } else {
            merged.push(rect);
        }
    }
    if merged.len() > MAX_RECTS {
        let total_area: f32 = merged.iter().copied().map(rect_area).sum();
        let union = merged.into_iter().reduce(rect_union).unwrap_or(viewport);
        if rect_area(union) <= total_area * 2.5 {
            return vec![union];
        }
        return vec![viewport];
    }
    merged
}

#[test]
fn opacity_animation_damage_includes_shifted_descendants() {
    let mut renderer = Renderer::new();
    let doc = renderer.load_html_vp(
        "<style>body{margin:0}#popup{position:absolute;left:40px;top:20px;width:200px}\
         #menu{position:relative;left:20px;width:200px;height:80px;background:white}</style>\
         <div id=popup><div id=menu></div></div>",
        320.0, 180.0,
    );
    let popup = doc.get_element_by_id("popup").unwrap();
    let menu = doc.get_element_by_id("menu").unwrap();
    let overrides = std::collections::HashMap::from([
        (popup, vec![("opacity".into(), "0.5".into())]),
    ]);
    let damage = animation_override_rects_with_ids(&doc.root, &overrides, 320.0, 180.0);
    let child = doc.find_webcore(menu).unwrap().layout.border_rect;
    assert!(damage.iter().any(|(id, rect)| *id == popup
        && rect.x <= child.x && rect.y <= child.y
        && rect.x + rect.w >= child.x + child.w
        && rect.y + rect.h >= child.y + child.h));
    assert!(damage.iter().all(|(id, _)| *id == popup));
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AnimationPaintDamage {
    pub owner_id: u32,
    pub rect: Rect,
    pub transform_only: bool,
}

#[test]
fn sampled_animation_damage_excludes_stable_owners_and_keeps_old_transform_bounds() {
    let mut doc = crate::parse_html("<!doctype html><div id=moving></div><div id=steady></div>");
    let moving = doc.get_element_by_id("moving").unwrap();
    let steady = doc.get_element_by_id("steady").unwrap();
    doc.get_box_by_id_mut(moving).unwrap().layout.border_rect = Rect::new(0.0, 600.0, 24.0, 24.0);
    doc.get_box_by_id_mut(steady).unwrap().layout.border_rect = Rect::new(0.0, 20.0, 24.0, 24.0);
    for transform in [false, true] {
        doc.animation_overrides = std::collections::HashMap::from([
            (moving, if transform { vec![("transform".into(), "translateY(-600px)".into())] }
                else { vec![("opacity".into(), "0.2".into())] }),
            (steady, vec![("opacity".into(), "0.5".into())]),
        ]);
        let previous = animation_override_rects_with_ids(&doc.root, &doc.animation_overrides, 240.0, 160.0);
        doc.animation_overrides.insert(moving, if transform {
            vec![("transform".into(), "translateY(600px)".into())]
        } else { vec![("opacity".into(), "0.8".into())] });
        let sample = crate::types::animation_runtime::AnimationSample {
            changed: true, changed_owners: std::collections::HashMap::from([(moving, transform)]),
        };
        let damage = sampled_animation_paint_damage(&doc, previous, &sample, 240.0, 160.0);
        assert!(!damage.is_empty());
        assert!(damage.iter().all(|damage| damage.owner_id == moving));
        let mut renderer = Renderer::new();
        let before = renderer.display_list_dirty;
        let result = renderer.invalidate_sampled_animation_paint_damage(&damage, &doc, 240.0, 160.0);
        assert_eq!(result, if transform { (true, true) } else { (false, false) },
            "old visible transform bounds need repaint and missing slots require recording");
        assert_eq!(renderer.display_list_dirty, before);
    }
}

pub(crate) fn sampled_animation_paint_damage(
    doc: &Document,
    previous: Vec<(u32, Rect)>,
    sample: &crate::types::animation_runtime::AnimationSample,
    viewport_w: f32,
    viewport_h: f32,
) -> Vec<AnimationPaintDamage> {
    if sample.changed_owners.is_empty() { return Vec::new(); }
    // Keep all override context for inherited paint and subtree compositing;
    // select owners only after collecting conservative geometry on each side.
    let current = animation_override_rects_for_document(
        doc, &doc.animation_overrides, viewport_w, viewport_h);
    previous.into_iter().chain(current).filter_map(|(owner_id, rect)| {
        sample.changed_owners.get(&owner_id).map(|&transform_only|
            AnimationPaintDamage { owner_id, rect, transform_only })
    }).collect()
}

pub(crate) fn animation_override_rects_with_ids(
    root: &WebCore,
    overrides: &std::collections::HashMap<u32, Vec<(String, String)>>,
    viewport_w: f32,
    viewport_h: f32,
) -> Vec<(u32, Rect)> {
    animation_override_rects_projected(root, overrides, viewport_w, viewport_h, None, (0.0, 0.0), false, None, false).bounds
}

struct AnimationTransformPath {
    node_id: u32,
    owners: usize,
    children: Vec<(usize, AnimationTransformPath)>,
}

struct AnimationTransformPlan {
    layout_generation: u64,
    owners: Vec<u32>,
    root: AnimationTransformPath,
}

/// Retains paths, never node pointers, style/layout snapshots, or sampled matrices.
#[derive(Default)]
pub(crate) struct AnimationGeometryCache {
    plan: Option<AnimationTransformPlan>,
}

#[derive(Default)]
struct AnimationPaintGeometry {
    bounds: Vec<(u32, Rect)>,
    transforms: std::collections::HashMap<u32, [f32; 6]>,
    nested_scroll_epoch: Vec<(u32, u32, u32)>,
    retained_path: Option<AnimationTransformPath>,
    valid_paths: bool,
}

fn animation_paint_geometry_for_document(
    doc: &Document,
    overrides: &std::collections::HashMap<u32, Vec<(String, String)>>,
    viewport_w: f32,
    viewport_h: f32,
    collect_transforms: bool,
) -> AnimationPaintGeometry {
    let admitted = !overrides.is_empty() && !doc.style_dirty
        && !doc.root.layout.layout_dirty && !doc.root.has_dirty_layout_descendant
        && overrides.iter().all(|(&id, props)| id != 0 && !props.is_empty()
            && props.iter().all(|(property, _)|
                crate::types::animation_runtime::animation_property_is_transform(property)));
    let mut cache = doc.animation_geometry_cache.try_borrow_mut().ok();
    let run = |path: Option<&AnimationTransformPath>, build_path| animation_override_rects_projected(
        &doc.root, overrides, viewport_w, viewport_h,
        Some(display_list_builder::StickyGeometryContext::new(doc)),
        (doc.scroll_x, doc.scroll_y), collect_transforms, path, build_path);
    if !admitted || cache.is_none() {
        if let Some(cache) = &mut cache { cache.plan = None; }
        return run(None, false);
    }
    let cache = cache.as_mut().unwrap();
    if let Some(plan) = &cache.plan {
        if plan.layout_generation == doc.layout_generation
            && plan.owners.len() == overrides.len()
            && overrides.keys().all(|id| plan.owners.binary_search(id).is_ok())
        {
            let geometry = run(Some(&plan.root), false);
            if geometry.valid_paths {
                #[cfg(test)]
                ANIMATION_PLAN_REUSES.with(|count| count.set(count.get() + 1));
                return geometry;
            }
        }
    }
    cache.plan = None;
    let mut geometry = run(None, true);
    if let Some(root) = geometry.retained_path.take().filter(|root| root.owners == overrides.len()) {
        let mut owners: Vec<_> = overrides.keys().copied().collect();
        owners.sort_unstable();
        cache.plan = Some(AnimationTransformPlan { layout_generation: doc.layout_generation, owners, root });
        #[cfg(test)]
        ANIMATION_PLAN_BUILDS.with(|count| count.set(count.get() + 1));
    }
    geometry
}

#[cfg(test)]
pub(crate) fn animation_transform_matrices_for_document(
    doc: &Document,
    overrides: &std::collections::HashMap<u32, Vec<(String, String)>>,
    viewport_w: f32,
    viewport_h: f32,
) -> std::collections::HashMap<u32, [f32; 6]> {
    animation_paint_geometry_for_document(doc, overrides, viewport_w, viewport_h, true).transforms
}

/// Conservative paint bounds in document space, including viewport-fixed paint.
pub(crate) fn animation_override_rects_for_document(
    doc: &Document,
    overrides: &std::collections::HashMap<u32, Vec<(String, String)>>,
    viewport_w: f32,
    viewport_h: f32,
) -> Vec<(u32, Rect)> {
    animation_paint_geometry_for_document(doc, overrides, viewport_w, viewport_h, false).bounds
}

fn animation_override_rects_projected(
    root: &WebCore,
    overrides: &std::collections::HashMap<u32, Vec<(String, String)>>,
    viewport_w: f32,
    viewport_h: f32,
    sticky: Option<display_list_builder::StickyGeometryContext>,
    document_scroll: (f32, f32),
    collect_transforms: bool,
    path: Option<&AnimationTransformPath>,
    build_path: bool,
) -> AnimationPaintGeometry {
    #[cfg(test)]
    ANIMATION_BOUNDS_QUERIES.with(|count| count.set(count.get() + 1));
    if overrides.is_empty() { return AnimationPaintGeometry::default(); }
    #[cfg(test)]
    if path.is_none() { ANIMATION_FULL_WALKS.with(|count| count.set(count.get() + 1)); }
    struct PaintOwner<'a> {
        properties: u128,
        node_id: u32,
        parent: Option<&'a PaintOwner<'a>>,
    }
    struct OpacityOwner<'a> {
        damage_index: usize,
        parent: Option<&'a OpacityOwner<'a>>,
    }
    #[derive(Clone, Copy)]
    struct Geometry {
        sticky: Option<display_list_builder::StickyGeometryContext>,
        offset: (f32, f32),
        transform: tiny_skia::Transform,
        fixed: bool,
        document_scroll: (f32, f32),
    }
    fn note_scroll_epoch(
        node: &WebCore,
        transforms_before: usize,
        transforms: &std::collections::HashMap<u32, [f32; 6]>,
        epoch: &mut Vec<(u32, u32, u32)>,
    ) {
        if transforms.len() > transforms_before
            && (node.layout.scroll_left != 0.0 || node.layout.scroll_top != 0.0)
        {
            epoch.push((node.node_id, node.layout.scroll_left.to_bits(), node.layout.scroll_top.to_bits()));
        }
    }
    fn walk(
        node: &WebCore,
        overrides: &std::collections::HashMap<u32, Vec<(String, String)>>,
        out: &mut Vec<(u32, Rect)>,
        ctx: &crate::types::TransformCtx,
        inherited_paint: u128,
        owners: Option<&PaintOwner<'_>>,
        opacity_owners: Option<&OpacityOwner<'_>>,
        mut geometry: Geometry,
        transforms: &mut std::collections::HashMap<u32, [f32; 6]>,
        nested_scroll_epoch: &mut Vec<(u32, u32, u32)>,
        collect_transforms: bool,
        path: Option<&AnimationTransformPath>,
        build_path: bool,
    ) -> Result<Option<AnimationTransformPath>, ()> {
        #[cfg(test)]
        ANIMATION_BOUNDS_NODE_VISITS.with(|count| count.set(count.get() + 1));
        if path.is_some_and(|path| path.node_id != node.node_id) { return Err(()); }
        if path.is_some() && (node.layout.layout_dirty || node.has_dirty_layout_descendant) {
            return Err(());
        }
        if node.used_display() == Display::None {
            return if path.is_some() { Err(()) } else { Ok(None) };
        }
        let transforms_before = transforms.len();
        if node.is_viewport_fixed() {
            geometry.offset = (0.0, 0.0);
            geometry.transform = tiny_skia::Transform::identity();
            geometry.fixed = true;
            geometry.sticky = geometry.sticky.map(|context|
                context.for_viewport_fixed(ctx.viewport_w, ctx.viewport_h));
        }
        if let Some(sticky) = &mut geometry.sticky {
            let (dx, dy) = sticky.enter(node);
            geometry.offset.0 += dx;
            geometry.offset.1 += dy;
        }
        let props = overrides.get(&node.node_id);
        let affects_transform = crate::types::animation_runtime::animation_property_is_transform;
        let sampled_style = props.filter(|props| props.iter().any(|(property, _)|
            affects_transform(property))).map(|props| {
                let mut style = node.style.as_ref().clone();
                for (property, value) in props {
                    if affects_transform(property) || property == "font-size" {
                        crate::css::apply_property(&mut style, property, value);
                    }
                }
                style
            });
        let style = sampled_style.as_ref().unwrap_or(&node.style);
        let mut child_geometry = geometry;
        if node.transform_applies() && style.has_transform() {
            let mut reference = crate::types::transform_reference_rect_for_style(node, style);
            reference.x += geometry.offset.0;
            reference.y += geometry.offset.1;
            let local_ctx = crate::types::TransformCtx {
                font_px: style.font_size_px(ctx.root_font_px, ctx.root_font_px),
                ..*ctx
            };
            let [a, b, c, d, e, f] = display_list_builder::compute_transform_matrix(
                style, &reference, &local_ctx);
            if collect_transforms && sampled_style.is_some() {
                transforms.insert(node.node_id, [a, b, c, d, e, f]);
            }
            child_geometry.transform = geometry.transform.pre_concat(
                tiny_skia::Transform::from_row(a, b, c, d, e, f));
        } else if collect_transforms && sampled_style.is_some() && node.transform_applies() {
            // A sampled `none` must replace an existing recorded transform.
            transforms.insert(node.node_id, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        }
        child_geometry.offset.0 -= node.layout.scroll_left;
        child_geometry.offset.1 -= node.layout.scroll_top;
        let inherited_paint = inherited_paint & !node.style.local_inherited_properties;
        let own_paint = props.into_iter().flatten().fold(0, |mask, (property, _)| {
            if crate::types::animation_runtime::animation_property_affects_layout(property) {
                mask
            } else {
                mask | crate::css::property_defs::inherited_property_mask(
                    crate::css::properties::resolve(property),
                )
            }
        });
        let propagated_paint = inherited_paint | own_paint;
        let owner = PaintOwner {
            properties: own_paint,
            node_id: node.node_id,
            parent: owners,
        };
        let child_owners = if own_paint == 0 { owners } else { Some(&owner) };
        // Opacity composites a whole subtree, unlike an inherited color.
        // Accumulate its descendants into the existing owner's damage entry
        // during this traversal, including relative/absolute visible overflow.
        let opacity_index = props
            .filter(|props| props.iter().any(|(property, _)| property == "opacity"))
            .map(|_| {
                let index = out.len();
                out.push((node.node_id, Rect::default()));
                index
            });
        let opacity_owner = OpacityOwner {
            damage_index: opacity_index.unwrap_or(0),
            parent: opacity_owners,
        };
        let child_opacity_owners = if opacity_index.is_some() {
            Some(&opacity_owner)
        } else {
            opacity_owners
        };
        if props.is_some() || inherited_paint != 0 || opacity_owners.is_some() {
            let mut rect = node.layout.border_rect;
            if rect.w <= 0.0 || rect.h <= 0.0 {
                rect = node.layout.margin_rect;
            }
            if rect.w > 0.0 && rect.h > 0.0 {
            rect.x += geometry.offset.0;
            rect.y += geometry.offset.1;
            let untransformed = rect;
            rect = crate::types::transformed_rect(rect, geometry.transform);
            if sampled_style.is_some() || child_geometry.transform != tiny_skia::Transform::identity() {
                // A translation can travel arbitrarily far beyond the original
                // box. Include all transformed corners, not a fixed travel pad.
                let corners = [
                    (untransformed.x, untransformed.y),
                    (untransformed.x + untransformed.w, untransformed.y),
                    (untransformed.x, untransformed.y + untransformed.h),
                    (untransformed.x + untransformed.w, untransformed.y + untransformed.h),
                ];
                let mut left = rect.x;
                let mut top = rect.y;
                let mut right = rect.x + rect.w;
                let mut bottom = rect.y + rect.h;
                let tiny_skia::Transform { sx: a, ky: b, kx: c, sy: d, tx: e, ty: f } = child_geometry.transform;
                for (x, y) in corners {
                    let tx = a * x + c * y + e;
                    let ty = b * x + d * y + f;
                    left = left.min(tx);
                    top = top.min(ty);
                    right = right.max(tx);
                    bottom = bottom.max(ty);
                }
                let transformed = Rect::new(left, top, right - left, bottom - top);
                let long_inline_strip = rect.w > rect.h.max(1.0) * 8.0;
                let pad = if long_inline_strip {
                    rect.h.max(32.0).min(192.0)
                } else {
                    rect.w.max(rect.h).max(32.0).min(384.0)
                };
                rect = inflate_rect(rect, pad);
                let left = rect.x.min(transformed.x);
                let top = rect.y.min(transformed.y);
                rect = Rect::new(
                    left,
                    top,
                    (rect.x + rect.w).max(transformed.x + transformed.w) - left,
                    (rect.y + rect.h).max(transformed.y + transformed.h) - top,
                );
            }
            if geometry.fixed {
                rect.x += geometry.document_scroll.0;
                rect.y += geometry.document_scroll.1;
            }
            let mut opacity_ancestor = child_opacity_owners;
            while let Some(owner) = opacity_ancestor {
                let bounds = &mut out[owner.damage_index].1;
                if bounds.w <= 0.0 || bounds.h <= 0.0 {
                    *bounds = rect;
                } else {
                    let x = bounds.x.min(rect.x);
                    let y = bounds.y.min(rect.y);
                    *bounds = Rect::new(x, y,
                        (bounds.x + bounds.w).max(rect.x + rect.w) - x,
                        (bounds.y + bounds.h).max(rect.y + rect.h) - y);
                }
                opacity_ancestor = owner.parent;
            }
            if props.is_some() && opacity_index.is_none() {
                out.push((node.node_id, rect));
            }
            // Keep damage attached to its sampled owner, not to a descendant
            // with no override (which would be mistaken for a finished animation).
            let mut pending = inherited_paint & !own_paint;
            let mut inherited_owner = owners;
            while let Some(owner) = inherited_owner {
                if pending & owner.properties != 0 {
                    out.push((owner.node_id, rect));
                    pending &= !owner.properties;
                }
                if pending == 0 {
                    break;
                }
                inherited_owner = owner.parent;
            }
            }
        }
        let mut retained = AnimationTransformPath {
            node_id: node.node_id,
            owners: usize::from(props.is_some()),
            children: Vec::new(),
        };
        if let Some(path) = path {
            for (index, child_path) in &path.children {
                let child = node.children.get(*index).ok_or(())?;
                walk(child, overrides, out, ctx, propagated_paint, child_owners, child_opacity_owners,
                    child_geometry, transforms, nested_scroll_epoch, collect_transforms,
                    Some(child_path), false)?;
            }
        } else {
            for (index, child) in node.children.iter().enumerate() {
                if let Some(child_path) = walk(child, overrides, out, ctx, propagated_paint, child_owners,
                    child_opacity_owners, child_geometry, transforms, nested_scroll_epoch,
                    collect_transforms, None, build_path)?
                {
                    retained.owners += child_path.owners;
                    retained.children.push((index, child_path));
                }
            }
        }
        // Only scrolling ancestors of sampled transforms affect slot coordinates.
        // Collect their exact identity during this walk, including zero/nonzero transitions.
        note_scroll_epoch(node, transforms_before, transforms, nested_scroll_epoch);
        Ok((build_path && retained.owners != 0
            && !node.layout.layout_dirty && !node.has_dirty_layout_descendant).then_some(retained))
    }
    let mut out = Vec::new();
    let mut transforms = std::collections::HashMap::new();
    let mut nested_scroll_epoch = Vec::new();
    let initial = ComputedStyle::INITIAL_FONT_SIZE_PX;
    let root_font_px = root.style.font_size_px(initial, initial);
    let retained = walk(
        root,
        overrides,
        &mut out,
        &crate::types::TransformCtx {
            font_px: root_font_px,
            root_font_px,
            viewport_w,
            viewport_h,
        },
        0,
        None,
        None,
        Geometry {
            sticky,
            offset: (0.0, 0.0),
            transform: tiny_skia::Transform::identity(),
            fixed: false,
            document_scroll,
        },
        &mut transforms,
        &mut nested_scroll_epoch,
        collect_transforms,
        path,
        build_path,
    );
    let valid_paths = retained.is_ok();
    AnimationPaintGeometry {
        bounds: out, transforms, nested_scroll_epoch,
        retained_path: retained.ok().flatten(), valid_paths,
    }
}

fn animation_overrides_are_transform_only_for_ids(
    overrides: &std::collections::HashMap<u32, Vec<(String, String)>>,
    ids: &std::collections::HashSet<u32>,
) -> bool {
    !ids.is_empty()
        && ids.iter().all(|id| {
            overrides.get(id).is_some_and(|props| {
                !props.is_empty()
                    && props.iter().all(|(prop, _)| {
                        crate::types::animation_runtime::animation_property_is_transform(prop)
                    })
            })
        })
}

fn display_list_has_transform_slots_for_ids(
    list: &display_list::DisplayList,
    ids: &std::collections::HashSet<u32>,
) -> bool {
    !ids.is_empty()
        && ids.iter().all(|node_id| {
            list.commands.iter().chain(&list.fixed_commands).any(|cmd| {
                matches!(cmd, display_list::PaintCmd::PushTransform { node_id: id, .. } if id == node_id)
            })
        })
}

pub(crate) fn animation_transform_matrix(
    node: &WebCore,
    samples: &[(String, String)],
    context: &crate::types::TransformCtx,
) -> Option<[f32; 6]> {
    let affects_transform = crate::types::animation_runtime::animation_property_is_transform;
    if !node.transform_applies() || !samples.iter().any(|(property, _)| affects_transform(property)) {
        return None;
    }
    let mut style = node.style.as_ref().clone();
    for (property, value) in samples {
        if affects_transform(property) || property == "font-size" {
            crate::css::apply_property(&mut style, property, value);
        }
    }
    let context = crate::types::TransformCtx {
        font_px: style.font_size_px(context.root_font_px, context.root_font_px),
        ..*context
    };
    Some(display_list_builder::compute_transform_matrix(
        &style,
        &crate::types::transform_reference_rect_for_style(node, &style),
        &context,
    ))
}

#[cfg(test)]
thread_local! {
    static ANIMATION_MATRIX_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static ANIMATION_BOUNDS_QUERIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static ANIMATION_BOUNDS_NODE_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static ANIMATION_FULL_WALKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static ANIMATION_PLAN_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static ANIMATION_PLAN_REUSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static RENDER_ANIMATION_BOUNDS_REFERENCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static RENDER_ANIMATION_BOUNDS_REUSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod retained_animation_geometry_tests {
    use super::*;

    fn fixture() -> (Document, u32, u32, u32) {
        let html = format!("<!doctype html><body style='margin:0'><div id=scroll style='position:relative;overflow:auto;width:180px;height:100px'><div id=host style='position:relative;transform:translate(10px,5px);width:400px;height:500px'><div id=arc style='position:absolute;left:90px;top:60px;width:20px;height:20px;transform:rotate(0deg)'></div></div></div><div id=other style='width:20px;height:20px;transform:rotate(0deg)'></div>{}", "<div style='height:1px'></div>".repeat(512));
        let doc = Renderer::new().load_html_vp(&html, 200.0, 120.0);
        assert!(!doc.style_dirty && !doc.root.layout.layout_dirty && !doc.root.has_dirty_layout_descendant);
        let arc = doc.get_element_by_id("arc").unwrap();
        let scroll = doc.get_element_by_id("scroll").unwrap();
        let other = doc.get_element_by_id("other").unwrap();
        (doc, arc, scroll, other)
    }

    fn reset_work() {
        ANIMATION_FULL_WALKS.with(|count| count.set(0));
        ANIMATION_BOUNDS_NODE_VISITS.with(|count| count.set(0));
        ANIMATION_PLAN_BUILDS.with(|count| count.set(0));
        ANIMATION_PLAN_REUSES.with(|count| count.set(0));
    }

    fn path_nodes(path: &AnimationTransformPath) -> usize {
        1 + path.children.iter().map(|(_, child)| path_nodes(child)).sum::<usize>()
    }

    fn reference(doc: &Document) -> AnimationPaintGeometry {
        animation_override_rects_projected(&doc.root, &doc.animation_overrides,
            doc.viewport_w, doc.viewport_h,
            Some(display_list_builder::StickyGeometryContext::new(doc)),
            (doc.scroll_x, doc.scroll_y), true, None, false)
    }

    fn assert_geometry(actual: &AnimationPaintGeometry, expected: &AnimationPaintGeometry) {
        assert_eq!(actual.bounds, expected.bounds);
        assert_eq!(actual.transforms, expected.transforms);
        assert_eq!(actual.nested_scroll_epoch, expected.nested_scroll_epoch);
    }

    fn geometry(doc: &Document) -> AnimationPaintGeometry {
        animation_paint_geometry_for_document(doc, &doc.animation_overrides,
            doc.viewport_w, doc.viewport_h, true)
    }

    #[test]
    fn retained_animation_geometry_warm_frame_sampling_and_render_skip_full_walks() {
        let (mut doc, arc, _, _) = fixture();
        doc.animation_overrides.insert(arc, vec![("transform".into(), "rotate(0deg)".into())]);
        reset_work();
        let previous = animation_override_rects_for_document(&doc, &doc.animation_overrides, 200.0, 120.0);
        assert_eq!(ANIMATION_FULL_WALKS.with(std::cell::Cell::get), 1);
        assert_eq!(ANIMATION_PLAN_BUILDS.with(std::cell::Cell::get), 1);
        let retained_nodes = path_nodes(&doc.animation_geometry_cache.borrow().plan.as_ref().unwrap().root);
        assert!(retained_nodes < 16, "the 512 unrelated branches must not be retained");
        doc.animation_overrides.get_mut(&arc).unwrap()[0].1 = "rotate(45deg)".into();
        reset_work();
        let sample = crate::types::animation_runtime::AnimationSample {
            changed: true, changed_owners: std::collections::HashMap::from([(arc, true)]),
        };
        let damage = sampled_animation_paint_damage(&doc, previous, &sample, 200.0, 120.0);
        let current = geometry(&doc);
        assert_eq!(damage.len(), 2);
        assert_eq!(damage[1].rect, current.bounds[0].1);
        assert_eq!(ANIMATION_FULL_WALKS.with(std::cell::Cell::get), 0);
        assert_eq!(ANIMATION_PLAN_REUSES.with(std::cell::Cell::get), 2);
        assert_eq!(ANIMATION_BOUNDS_NODE_VISITS.with(std::cell::Cell::get), 2 * retained_nodes);
        assert_geometry(&current, &reference(&doc));
    }

    #[test]
    fn retained_animation_geometry_scroll_viewport_and_transform_samples_recompute_live_coordinates() {
        let (mut doc, arc, scroll, _) = fixture();
        doc.animation_overrides.insert(arc, vec![("transform".into(), "rotate(0deg)".into())]);
        geometry(&doc);
        let mut last_transform = None;
        for (document_y, nested_x, nested_y, width, value) in [
            (500.0, 17.0, 30.0, 200.0, "rotate(45deg)"),
            (500.25, 17.25, 30.25, 300.0, "translateX(10vw)"),
            (0.0, 0.0, 0.0, 200.0, "none"),
        ] {
            doc.scroll_y = document_y;
            doc.viewport_w = width;
            let node = doc.get_box_by_id_mut(scroll).unwrap();
            node.layout.scroll_left = nested_x;
            node.layout.scroll_top = nested_y;
            doc.animation_overrides.get_mut(&arc).unwrap()[0].1 = value.into();
            let expected = reference(&doc);
            reset_work();
            let actual = geometry(&doc);
            assert_geometry(&actual, &expected);
            assert_eq!(ANIMATION_FULL_WALKS.with(std::cell::Cell::get), 0);
            assert_eq!(ANIMATION_PLAN_REUSES.with(std::cell::Cell::get), 1);
            if let Some(previous) = last_transform { assert_ne!(actual.transforms[&arc], previous); }
            last_transform = Some(actual.transforms[&arc]);
        }
    }

    #[test]
    fn retained_animation_geometry_generation_dirty_owners_and_clone_invalidate() {
        let (mut doc, arc, _, other) = fixture();
        doc.animation_overrides.insert(arc, vec![("transform".into(), "rotate(20deg)".into())]);
        geometry(&doc);
        assert!(doc.clone().animation_geometry_cache.borrow().plan.is_none());
        for change in 0..7 {
            match change {
                0 => doc.layout_generation = doc.layout_generation.wrapping_add(1),
                1 => doc.style_dirty = true,
                2 => { doc.style_dirty = false; doc.root.layout.layout_dirty = true; }
                3 => { doc.root.layout.layout_dirty = false; doc.root.has_dirty_layout_descendant = true; }
                4 => { doc.root.has_dirty_layout_descendant = false; }
                5 => { doc.animation_overrides.insert(other, vec![("transform".into(), "scale(2)".into())]); }
                _ => { doc.animation_overrides.remove(&arc); }
            }
            let expected = reference(&doc);
            reset_work();
            assert_geometry(&geometry(&doc), &expected);
            assert_eq!(ANIMATION_FULL_WALKS.with(std::cell::Cell::get), 1, "change={change}");
            assert_eq!(ANIMATION_PLAN_REUSES.with(std::cell::Cell::get), 0, "change={change}");
            assert_eq!(doc.animation_geometry_cache.borrow().plan.is_none(), (1..=3).contains(&change));
        }
    }

    #[test]
    fn retained_animation_geometry_path_id_mismatch_rebuilds_without_stale_results() {
        let (mut doc, arc, _, _) = fixture();
        doc.animation_overrides.insert(arc, vec![("transform".into(), "rotate(45deg)".into())]);
        geometry(&doc);
        let host = doc.get_element_by_id("host").unwrap();
        // Deliberately bypass mutation epochs to exercise path/ID validation.
        doc.get_box_by_id_mut(host).unwrap().children.insert(0, WebCore::new("div"));
        let expected = reference(&doc);
        reset_work();
        assert_geometry(&geometry(&doc), &expected);
        assert_eq!(ANIMATION_FULL_WALKS.with(std::cell::Cell::get), 1);
        assert_eq!(ANIMATION_PLAN_BUILDS.with(std::cell::Cell::get), 1);
        assert_eq!(ANIMATION_PLAN_REUSES.with(std::cell::Cell::get), 0);
        reset_work();
        assert_geometry(&geometry(&doc), &expected);
        assert_eq!(ANIMATION_FULL_WALKS.with(std::cell::Cell::get), 0);
        // A removed slot must fail bounds-checked lookup, not publish partial results.
        doc.get_box_by_id_mut(host).unwrap().children.pop();
        let expected = reference(&doc);
        reset_work();
        assert_geometry(&geometry(&doc), &expected);
        assert_eq!(ANIMATION_FULL_WALKS.with(std::cell::Cell::get), 1);
        assert!(doc.animation_geometry_cache.borrow().plan.is_none());
    }

    #[test]
    fn retained_animation_geometry_dirty_retained_node_cannot_republish_a_plan() {
        let (mut doc, arc, _, _) = fixture();
        doc.animation_overrides.insert(arc, vec![("transform".into(), "rotate(45deg)".into())]);
        geometry(&doc);
        // A local dirty bit is conservative even if its aggregate was not published.
        doc.get_box_by_id_mut(arc).unwrap().layout.layout_dirty = true;
        let expected = reference(&doc);
        reset_work();
        assert_geometry(&geometry(&doc), &expected);
        assert_eq!(ANIMATION_FULL_WALKS.with(std::cell::Cell::get), 1);
        assert!(doc.animation_geometry_cache.borrow().plan.is_none());
        doc.get_box_by_id_mut(arc).unwrap().layout.layout_dirty = false;
        reset_work();
        assert_geometry(&geometry(&doc), &expected);
        assert_eq!(ANIMATION_FULL_WALKS.with(std::cell::Cell::get), 1);
        assert!(doc.animation_geometry_cache.borrow().plan.is_some());
    }

    #[test]
    fn retained_animation_geometry_non_transform_and_reentrant_borrow_fall_back() {
        let (mut doc, arc, _, _) = fixture();
        doc.animation_overrides.insert(arc, vec![("transform".into(), "rotate(45deg)".into())]);
        geometry(&doc);
        let expected = reference(&doc);
        let held = doc.animation_geometry_cache.borrow_mut();
        reset_work();
        assert_geometry(&geometry(&doc), &expected);
        assert_eq!(ANIMATION_FULL_WALKS.with(std::cell::Cell::get), 1);
        drop(held);
        for property in ["opacity", "color"] {
            doc.animation_overrides.insert(arc, vec![(property.into(), if property == "opacity" { ".5" } else { "red" }.into())]);
            let expected = reference(&doc);
            reset_work();
            assert_geometry(&geometry(&doc), &expected);
            assert_eq!(ANIMATION_FULL_WALKS.with(std::cell::Cell::get), 1);
            assert!(doc.animation_geometry_cache.borrow().plan.is_none());
        }
    }

    #[test]
    #[ignore = "release-only ABBA geometry benchmark; run explicitly with --ignored --nocapture"]
    fn retained_animation_geometry_release_abba_benchmark() {
        assert!(!cfg!(debug_assertions), "run this benchmark with cargo test --release");
        let (mut doc, arc, _, _) = fixture();
        crate::css::apply_property(std::sync::Arc::make_mut(
            &mut doc.get_box_by_id_mut(arc).unwrap().style), "background-color", "#168b70");
        doc.animation_overrides.insert(arc, vec![("transform".into(), "rotate(45deg)".into())]);
        let cached = geometry(&doc);
        assert_geometry(&cached, &reference(&doc));

        // Establish visible pixel equivalence before timing geometry alone.
        let mut canonical = doc.clone();
        let _restore = crate::css::apply_animation_overrides_scoped(
            &mut canonical.root, &doc.animation_overrides);
        let retained_list = display_list_builder::build_display_list(&doc.root, 200.0, 120.0);
        let canonical_list = display_list_builder::build_display_list(&canonical.root, 200.0, 120.0);
        let mut fonts = cosmic_text::FontSystem::new();
        let mut swash = cosmic_text::SwashCache::new();
        for scale in [1.0, 2.0] {
            let mut expected = Pixmap::new((200.0 * scale) as u32, (120.0 * scale) as u32).unwrap();
            expected.fill(tiny_skia::Color::WHITE);
            let mut actual = expected.clone();
            display_list_replay::replay_with_scroll(
                &canonical_list, &mut expected, scale, &mut fonts, &mut swash, 0.0, 0.0);
            display_list_replay::replay_with_scroll_and_transform_overrides(
                &retained_list, &mut actual, scale, &mut fonts, &mut swash, 0.0, 0.0, &cached.transforms);
            assert_eq!(actual.data(), expected.data(), "pixel prerequisite, DPR={scale}");
            assert!(actual.data().chunks_exact(4).any(|pixel|
                pixel[1] > pixel[0] && pixel[1] > pixel[2]), "prerequisite must contain visible target ink");
        }

        let iterations = std::env::var("WEBCORE_GEOMETRY_BENCH_ITERS").ok()
            .and_then(|value| value.parse::<usize>().ok()).filter(|value| *value > 0).unwrap_or(512);
        let retained_nodes = path_nodes(&doc.animation_geometry_cache.borrow().plan.as_ref().unwrap().root);
        reset_work();
        std::hint::black_box(reference(&doc));
        let full_nodes = ANIMATION_BOUNDS_NODE_VISITS.with(std::cell::Cell::get);
        for _ in 0..64 {
            std::hint::black_box(geometry(&doc));
            std::hint::black_box(reference(&doc));
        }
        let mut timings = [Vec::new(), Vec::new()];
        for round in 0..8 {
            for cached in [true, false, false, true] {
                reset_work();
                let started = std::time::Instant::now();
                for _ in 0..iterations {
                    std::hint::black_box(if cached { geometry(&doc) } else { reference(&doc) });
                }
                let elapsed = started.elapsed();
                let visits = ANIMATION_BOUNDS_NODE_VISITS.with(std::cell::Cell::get);
                let full_walks = ANIMATION_FULL_WALKS.with(std::cell::Cell::get);
                assert_eq!(visits, iterations * if cached { retained_nodes } else { full_nodes });
                assert_eq!(full_walks, if cached { 0 } else { iterations });
                assert_eq!(ANIMATION_PLAN_BUILDS.with(std::cell::Cell::get), 0);
                timings[usize::from(!cached)].push(elapsed.as_nanos() / iterations as u128);
                eprintln!("geometry ABBA round={round} path={} ns/query={} visits/query={} full_walks={full_walks}",
                    if cached { "warm" } else { "uncached" }, elapsed.as_nanos() / iterations as u128,
                    visits / iterations);
            }
        }
        for samples in &mut timings { samples.sort_unstable(); }
        eprintln!("geometry ABBA median block ns/query: warm={} uncached={}; retained_nodes={retained_nodes} full_nodes={full_nodes} iterations/block={iterations}; pixel prerequisites DPR1/2 passed; geometry-only, not FPS",
            timings[0][timings[0].len() / 2], timings[1][timings[1].len() / 2]);
    }
}

#[test]
fn aws_spinner_geometry_collects_bounds_and_matrices_in_one_walk() {
    let doc = Renderer::new().load_html_vp(
        "<!doctype html><body style='margin:0'><div id=scroll style='overflow:auto;width:100px;height:80px'><div id=arc style='width:20px;height:200px;transform:rotate(0deg)'></div></div>",
        200.0, 120.0);
    let id = doc.get_element_by_id("arc").unwrap();
    let overrides = std::collections::HashMap::from([
        (id, vec![("transform".into(), "rotate(45deg)".into())]),
    ]);
    let mut expected_visits = 0;
    Document::walk_all(&doc.root, &mut |_| expected_visits += 1);
    ANIMATION_BOUNDS_QUERIES.with(|count| count.set(0));
    ANIMATION_BOUNDS_NODE_VISITS.with(|count| count.set(0));
    ANIMATION_MATRIX_VISITS.with(|count| count.set(0));
    let geometry = animation_paint_geometry_for_document(&doc, &overrides, 200.0, 120.0, true);
    assert_eq!(geometry.bounds.len(), 1);
    assert_eq!(geometry.transforms.len(), 1);
    assert_eq!(ANIMATION_BOUNDS_QUERIES.with(std::cell::Cell::get), 1);
    assert_eq!(ANIMATION_BOUNDS_NODE_VISITS.with(std::cell::Cell::get), expected_visits);
    assert_eq!(ANIMATION_MATRIX_VISITS.with(std::cell::Cell::get), 0);
}

#[test]
fn empty_css_animation_bounds_skip_dom_walk_on_other_frame_clocks() {
    let mut root = WebCore::new("div");
    root.children = (0..1024).map(|_| WebCore::new("span")).collect();
    let unknown_owner = std::collections::HashMap::from([
        (u32::MAX, vec![("opacity".into(), "0.5".into())]),
    ]);
    ANIMATION_BOUNDS_NODE_VISITS.with(|count| count.set(0));
    assert!(animation_override_rects_with_ids(&root, &unknown_owner, 1280.0, 816.0).is_empty());
    assert_eq!(ANIMATION_BOUNDS_NODE_VISITS.with(std::cell::Cell::get), 1025);
    ANIMATION_BOUNDS_NODE_VISITS.with(|count| count.set(0));
    let empty = std::collections::HashMap::new();
    for _ in 0..240 {
        assert!(animation_override_rects_with_ids(&root, &empty, 1280.0, 816.0).is_empty());
    }
    assert_eq!(ANIMATION_BOUNDS_NODE_VISITS.with(std::cell::Cell::get), 0);
}

#[cfg(test)]
mod render_animation_bounds_transaction_tests {
    use super::*;

    fn reference<R>(legacy: bool, run: impl FnOnce() -> R) -> R {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { RENDER_ANIMATION_BOUNDS_REFERENCE.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(RENDER_ANIMATION_BOUNDS_REFERENCE.with(|flag| flag.replace(legacy)));
        run()
    }

    fn fixture(tiled: bool) -> (Renderer, Document) {
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        fonts.db_mut().set_sans_serif_family("Rune Cache Fixture");
        fonts.db_mut().set_serif_family("Rune Cache Fixture");
        let mut renderer = Renderer::from_font_system(fonts);
        renderer.use_tiles = tiled;
        renderer.retained_pictures_native = false;
        renderer.retained_pictures_software = false;
        let doc = renderer.load_html_vp("<!doctype html><style>html{scrollbar-width:none}\
            body{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}\
            #target{position:relative;width:100px;height:60px;margin:20px;background:#4c9678}\
            #escape{position:absolute;left:110px;top:40px;width:30px;height:20px;background:#d44253}\
            #text{margin:0;color:inherit}#tail{height:800px}\
            input{width:80px;height:20px}</style>\
            <div id=target><p id=text>Neutral words</p><div id=escape></div></div>\
            <input id=control><div id=tail></div>", 320.0, 200.0);
        (renderer, doc)
    }

    fn assert_pixels(actual: &Pixmap, expected: &Pixmap, context: &str) {
        assert_eq!((actual.width(), actual.height()), (expected.width(), expected.height()));
        assert!(actual.data() == expected.data(), "first pixel difference {:?}: {context}",
            actual.data().chunks_exact(4).zip(expected.data().chunks_exact(4))
                .enumerate().find(|(_, (a, b))| a != b));
    }

    fn paint(renderer: &mut Renderer, doc: &mut Document, pixels: &mut Pixmap,
        scale: f32, legacy: bool) -> (usize, usize) {
        let mut styles = Vec::new();
        Document::walk_all(&doc.root, &mut |node| styles.push((node.node_id, node.style.clone())));
        ANIMATION_BOUNDS_QUERIES.with(|count| count.set(0));
        RENDER_ANIMATION_BOUNDS_REUSES.with(|count| count.set(0));
        reference(legacy, || renderer.render(doc, pixels, scale));
        let counts = (ANIMATION_BOUNDS_QUERIES.with(std::cell::Cell::get),
            RENDER_ANIMATION_BOUNDS_REUSES.with(std::cell::Cell::get));
        let mut index = 0;
        Document::walk_all(&doc.root, &mut |node| {
            assert_eq!(styles[index].0, node.node_id, "recording must not restructure geometry");
            assert!(std::sync::Arc::ptr_eq(&styles[index].1, &node.style),
                "scoped animation style must restore the original Arc: {}", node.node_id);
            index += 1;
        });
        assert_eq!(index, styles.len());
        counts
    }

    fn damage(renderer: &mut Renderer, doc: &Document) {
        renderer.invalidate_animation_paint_only_display_list();
        assert!(renderer.invalidate_animation_paint_damage(doc, 320.0, 200.0).0);
    }

    #[test]
    fn render_animation_bounds_transaction_warm_query_reduction_matches_legacy_and_cold_pixels() {
        for scale in [1.0, 2.0] {
            for tiled in [false, true] {
                for property in ["opacity", "color"] {
                    let (mut renderer, mut doc) = fixture(tiled);
                    let id = doc.get_element_by_id("target").unwrap();
                    let mut pixels = Pixmap::new((320.0 * scale) as u32, (200.0 * scale) as u32).unwrap();
                    renderer.render(&mut doc, &mut pixels, scale);
                    for sample in [0, 1, 2] {
                        let value = match (property, sample) {
                            ("opacity", 0) => "0.7", ("opacity", 1) => "0.4", ("opacity", _) => "0.9",
                            (_, 0) => "#184cc0", (_, 1) => "#c03054", _ => "#205b38",
                        };
                        doc.animation_overrides.insert(id, vec![(property.into(), value.into())]);
                        damage(&mut renderer, &doc);
                        let actual_work = paint(&mut renderer, &mut doc, &mut pixels, scale, false);
                        assert_eq!(actual_work, (1, 1), "{property} sample={sample} DPR={scale} tiled={tiled}");
                        let actual = pixels.clone();
                        let bounds = renderer.cached_surface_animation_rects.clone();
                        let commands = renderer.cached_display_list.as_ref().unwrap().commands.clone();
                        damage(&mut renderer, &doc);
                        assert_eq!(paint(&mut renderer, &mut doc, &mut pixels, scale, true), (2, 0));
                        assert_eq!(renderer.cached_surface_animation_rects, bounds);
                        assert_eq!(renderer.cached_display_list.as_ref().unwrap().commands, commands);
                        assert_pixels(&actual, &pixels, "legacy final bounds query");
                        renderer.invalidate_display_list();
                        renderer.tile_manager.invalidate_all();
                        if let Some(segments) = &mut renderer.paint_segments { segments.invalidate_all(); }
                        assert_eq!(paint(&mut renderer, &mut doc, &mut pixels, scale, false), (2, 0),
                            "cold recording must retain final-query fallback");
                        assert_eq!(renderer.cached_surface_animation_rects, bounds);
                        assert_pixels(&actual, &pixels, "canonical cold raster");
                        if property == "opacity" {
                            assert!(bounds.iter().any(|rect| rect.right() >= 160.0 && rect.bottom() >= 80.0),
                                "opacity damage must include the escaping descendant: {bounds:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn render_animation_bounds_transaction_context_mutations_keep_final_query_fallback() {
        for scale in [1.0, 2.0] {
            for tiled in [false, true] {
                for mutation in 0..6 {
                    let run = |legacy| {
                    let (mut renderer, mut doc) = fixture(tiled);
                    let target = doc.get_element_by_id("target").unwrap();
                    let mut pixels = Pixmap::new((320.0 * scale) as u32, (200.0 * scale) as u32).unwrap();
                    if mutation == 3 {
                        doc.focused_box = doc.get_element_by_id("control").unwrap();
                    }
                    doc.animation_overrides.insert(target, vec![("opacity".into(), "0.7".into())]);
                    assert_eq!(paint(&mut renderer, &mut doc, &mut pixels, scale, legacy), (2, 0));
                    doc.animation_overrides.insert(target, vec![("opacity".into(), "0.4".into())]);
                    damage(&mut renderer, &doc);
                    match mutation {
                        0 => { doc.scroll_y = 20.0; }
                        1 => { pixels = Pixmap::new((300.0 * scale) as u32, (200.0 * scale) as u32).unwrap(); }
                        2 => {
                            let changed = crate::layout::inline_layout::cache_test_font_system(true);
                            let mut face = changed.db().faces().next().unwrap().clone();
                            face.id = fontdb::ID::dummy();
                            face.families = vec![("Rune Bounds Arrival".into(), fontdb::Language::English_UnitedStates)];
                            renderer.font_system.db_mut().push_face_info(face);
                        }
                        3 => {
                            // Prime focus through the canonical baseline above.
                            // Focus still forbids bounds reuse, without mixing
                            // the unrelated first-focus regional raster issue.
                            assert_ne!(doc.focused_box, 0);
                        }
                        4 => {
                            doc.set_attribute(target, "style", "height:80px;width:120px");
                            renderer.layout_engine().viewport_h = 200.0;
                            renderer.layout_engine().layout(&mut doc, 320.0);
                            renderer.invalidate_display_list();
                        }
                        _ => {
                            doc.animation_overrides.insert(target, vec![("opacity".into(), "0.4".into()),
                                ("transform".into(), "translateX(16px)".into())]);
                            renderer.invalidate_animation_paint_damage(&doc, 320.0, 200.0);
                        }
                    }
                    let (_, reused) = paint(&mut renderer, &mut doc, &mut pixels, scale, legacy);
                    assert_eq!(reused, 0, "mutation={mutation} DPR={scale} tiled={tiled}");
                    let actual = pixels.clone();
                    let bounds = renderer.cached_surface_animation_rects.clone();
                    renderer.invalidate_display_list();
                    renderer.tile_manager.invalidate_all();
                    if let Some(segments) = &mut renderer.paint_segments { segments.invalidate_all(); }
                    assert_eq!(paint(&mut renderer, &mut doc, &mut pixels, scale, legacy).1, 0);
                    assert_eq!(renderer.cached_surface_animation_rects, bounds);
                    (actual, pixels, bounds)
                    };
                    let (actual, actual_cold, actual_bounds) = run(false);
                    let (expected, expected_cold, expected_bounds) = run(true);
                    let context = format!("mutation={mutation} DPR={scale} tiled={tiled}");
                    assert_eq!(actual_bounds, expected_bounds, "{context}");
                    assert_pixels(&actual, &expected, &format!("enabled/reference incremental: {context}"));
                    assert_pixels(&actual_cold, &expected_cold, &format!("enabled/reference cold: {context}"));
                    if mutation != 5 {
                        assert_pixels(&actual, &actual_cold, &format!("canonical cold: {context}"));
                    }
                    // Mixed transform damage overlaps the unchanged native input.
                    // Its existing partial/cold edge discrepancy is covered by
                    // the dedicated reference-path oracle, not a tolerance here.
                }
            }
        }
    }

    #[test]
    fn render_animation_bounds_transaction_removed_sample_restores_base_bounds_and_pixels() {
        for scale in [1.0, 2.0] {
            for tiled in [false, true] {
                let (mut renderer, mut doc) = fixture(tiled);
                let id = doc.get_element_by_id("target").unwrap();
                let mut pixels = Pixmap::new((320.0 * scale) as u32, (200.0 * scale) as u32).unwrap();
                renderer.render(&mut doc, &mut pixels, scale);
                let base = pixels.clone();
                doc.animation_overrides.insert(id, vec![("opacity".into(), "0.4".into())]);
                damage(&mut renderer, &doc);
                paint(&mut renderer, &mut doc, &mut pixels, scale, false);
                assert!(pixels.data() != base.data());
                doc.animation_overrides.clear();
                renderer.invalidate_animation_paint_only_display_list();
                let old_bounds = renderer.cached_surface_animation_rects.clone();
                assert!(renderer.invalidate_paint_rects(old_bounds));
                assert_eq!(paint(&mut renderer, &mut doc, &mut pixels, scale, false), (1, 0));
                assert!(renderer.cached_surface_animation_rects.is_empty());
                assert_pixels(&base, &pixels, "removed opacity sample");
            }
        }
    }

    #[test]
    fn render_animation_bounds_transaction_first_native_focus_matches_reference_paths() {
        let run = |legacy, transform| {
            let (mut renderer, mut doc) = fixture(false);
            let target = doc.get_element_by_id("target").unwrap();
            let mut pixels = Pixmap::new(320, 200).unwrap();
            doc.animation_overrides.insert(target, vec![("opacity".into(), "0.7".into())]);
            paint(&mut renderer, &mut doc, &mut pixels, 1.0, legacy);
            doc.animation_overrides.insert(target, vec![("opacity".into(), "0.4".into())]);
            damage(&mut renderer, &doc);
            if transform {
                doc.animation_overrides.insert(target, vec![("opacity".into(), "0.4".into()),
                    ("transform".into(), "translateX(16px)".into())]);
                renderer.invalidate_animation_paint_damage(&doc, 320.0, 200.0);
            } else {
                let control = doc.get_element_by_id("control").unwrap();
                doc.focused_box = control;
                renderer.invalidate_native_control(control, doc.get_node(control).unwrap().layout.border_rect);
            }
            assert_eq!(paint(&mut renderer, &mut doc, &mut pixels, 1.0, legacy).1, 0);
            let incremental = pixels.clone();
            renderer.invalidate_display_list();
            paint(&mut renderer, &mut doc, &mut pixels, 1.0, legacy);
            (incremental, pixels)
        };
        for transform in [false, true] {
            let (expected, cold) = run(true, transform);
            let (actual, actual_cold) = run(false, transform);
            assert_pixels(&actual, &expected, "native-edge enabled versus reference incremental pixels");
            assert_pixels(&actual_cold, &cold, "native-edge enabled versus reference cold pixels");
            if let Some((index, (incremental, cold))) = expected.data().chunks_exact(4)
                .zip(cold.data().chunks_exact(4)).enumerate().find(|(_, (a, b))| a != b) {
                eprintln!("reference native edge remains open: transform={transform} pixel=({},{}) incremental={incremental:?} cold={cold:?}",
                    index % expected.width() as usize, index / expected.width() as usize);
            }
        }
    }
}

pub(crate) fn animation_transform_matrices(
    root: &WebCore,
    overrides: &std::collections::HashMap<u32, Vec<(String, String)>>,
    viewport_w: f32,
    viewport_h: f32,
) -> std::collections::HashMap<u32, [f32; 6]> {
    if !overrides.values().any(|samples| samples.iter().any(|(property, _)|
        crate::types::animation_runtime::animation_property_is_transform(property)))
    {
        return std::collections::HashMap::new();
    }
    fn walk(
        node: &WebCore,
        overrides: &std::collections::HashMap<u32, Vec<(String, String)>>,
        out: &mut std::collections::HashMap<u32, [f32; 6]>,
        root_font_px: f32,
        viewport_w: f32,
        viewport_h: f32,
    ) {
        #[cfg(test)]
        ANIMATION_MATRIX_VISITS.with(|visits| visits.set(visits.get() + 1));
        if let Some(props) = overrides.get(&node.node_id)
            && let Some(matrix) = animation_transform_matrix(node, props, &crate::types::TransformCtx {
                font_px: node.style.font_size_px(root_font_px, root_font_px),
                root_font_px,
                viewport_w,
                viewport_h,
            })
        {
            out.insert(node.node_id, matrix);
        }
        for child in &node.children {
            walk(child, overrides, out, root_font_px, viewport_w, viewport_h);
        }
    }

    let initial_font_px = ComputedStyle::INITIAL_FONT_SIZE_PX;
    let root_font_px = root.style.font_size_px(initial_font_px, initial_font_px);
    let mut out = std::collections::HashMap::new();
    walk(
        root,
        overrides,
        &mut out,
        root_font_px,
        viewport_w,
        viewport_h,
    );
    out
}

#[test]
fn animation_matrix_sampling_skips_tree_for_non_transform_samples() {
    let doc = crate::parse_html(&format!("<!doctype html><div id=target></div>{}",
        "<section><p>Unrelated</p></section>".repeat(256)));
    let id = doc.get_element_by_id("target").unwrap();
    let mut samples = std::collections::HashMap::from([(id, vec![
        ("opacity".into(), "0.6".into()), ("color".into(), "red".into()),
        ("font-size".into(), "20px".into()),
    ])]);
    ANIMATION_MATRIX_VISITS.with(|visits| visits.set(0));
    assert!(animation_transform_matrices(&doc.root, &samples, 640.0, 480.0).is_empty());
    assert_eq!(ANIMATION_MATRIX_VISITS.with(std::cell::Cell::get), 0);
    samples.get_mut(&id).unwrap().push(("transform".into(), "translateX(12px)".into()));
    let matrices = animation_transform_matrices(&doc.root, &samples, 640.0, 480.0);
    let node = doc.get_node(id).unwrap();
    let root_font_px = doc.root.style.font_size_px(ComputedStyle::INITIAL_FONT_SIZE_PX,
        ComputedStyle::INITIAL_FONT_SIZE_PX);
    let expected = animation_transform_matrix(node, &samples[&id], &crate::types::TransformCtx {
        font_px: node.style.font_size_px(root_font_px, root_font_px), root_font_px,
        viewport_w: 640.0, viewport_h: 480.0,
    }).unwrap();
    assert_eq!(matrices[&id], expected);
    assert!(ANIMATION_MATRIX_VISITS.with(std::cell::Cell::get) > 256);
}

#[test]
fn animation_paint_damage_shares_bounds_with_exact_visibility_and_damage() {
    let mut doc = crate::parse_html("<!doctype html><div id=outer><div id=target></div></div><div id=moving></div>");
    let outer = doc.get_element_by_id("outer").unwrap();
    let target = doc.get_element_by_id("target").unwrap();
    let moving = doc.get_element_by_id("moving").unwrap();
    let mut original = Renderer::new();
    let mut shared = Renderer::new();
    for scroll in [0.0, 300.0, 600.0] {
        for surface in [false, true] {
            for props in [vec![("opacity".into(), "0.6".into())],
                vec![("color".into(), "red".into())],
                vec![("transform".into(), "translateY(-320px)".into())], vec![]] {
                doc.scroll_y = scroll;
                for (id, rect) in [(outer, Rect::new(0.0, 500.0, 32.0, 40.0)),
                    (target, Rect::new(0.0, 20.0, 24.0, 24.0)),
                    (moving, Rect::new(32.0, 320.0, 24.0, 24.0))] {
                    doc.get_box_by_id_mut(id).unwrap().layout.border_rect = rect;
                }
                doc.animation_overrides = std::collections::HashMap::from([
                    (outer, props), (moving, vec![("transform".into(), "translateX(4px)".into())]),
                ]);
                for renderer in [&mut original, &mut shared] {
                    renderer.cached_scroll_y = scroll;
                    renderer.cached_content_surface = surface.then(|| Pixmap::new(64, 80).unwrap());
                    renderer.cached_surface_scale = 1.0;
                    renderer.dirty_paint_rects = vec![Rect::new(2.0, scroll + 2.0, 8.0, 8.0)];
                }
                ANIMATION_BOUNDS_QUERIES.with(|count| count.set(0));
                let non_transform = original.invalidate_non_transform_animation_paint_rects(&doc, 64.0, 80.0);
                let visible = original.invalidate_animation_paint_rects(&doc, 64.0, 80.0);
                assert_eq!(ANIMATION_BOUNDS_QUERIES.with(std::cell::Cell::get), 2);
                ANIMATION_BOUNDS_QUERIES.with(|count| count.set(0));
                assert_eq!(shared.invalidate_animation_paint_damage(&doc, 64.0, 80.0),
                    (visible, non_transform));
                assert_eq!(ANIMATION_BOUNDS_QUERIES.with(std::cell::Cell::get), 1);
                assert_eq!(shared.dirty_paint_rects, original.dirty_paint_rects);
            }
        }
    }
    doc.animation_overrides.clear();
    ANIMATION_BOUNDS_QUERIES.with(|count| count.set(0));
    assert_eq!(shared.invalidate_animation_paint_damage(&doc, 64.0, 80.0), (false, false));
    assert_eq!(ANIMATION_BOUNDS_QUERIES.with(std::cell::Cell::get), 0);
}

impl Renderer {
    /// Reuse eligible isolated pictures through shared software composition.
    /// Native export takes precedence if both modes are enabled. Default is off.
    pub fn set_retained_pictures_software(&mut self, enabled: bool) {
        if self.retained_pictures_software != enabled {
            self.retained_pictures_software = enabled;
            self.retained_pictures.clear();
            self.retained_isolated_picture = None;
            self.invalidate_display_list();
            self.tile_manager.invalidate_all();
        }
    }

    /// Opt in only when the embedder submits the framebuffer and pictures together.
    /// Disabling extraction restores the original CPU replay path.
    pub fn set_retained_pictures_native(&mut self, enabled: bool) {
        if self.retained_pictures_native != enabled {
            self.retained_pictures_native = enabled;
            self.retained_pictures.clear();
            self.retained_isolated_picture = None;
            self.invalidate_display_list();
            self.tile_manager.invalidate_all();
        }
    }

    /// Pictures use page-local logical coordinates at device scale (zoom included).
    /// Submit with the current framebuffer in one ordered native submission.
    /// The immutable snapshot is retained for unchanged-frame presentations.
    pub fn take_retained_pictures(&mut self) -> Vec<accelerate::PictureLayer> {
        self.retained_pictures.clone()
    }

    /// Immutable page prefix identity, available only for an extracted frame.
    /// This excludes chrome and subsequent root-scrollbar paint; embedders cache
    /// their completed framebuffer using this identity, not these pixels alone.
    pub fn retained_picture_base(&self) -> Option<std::sync::Arc<Pixmap>> {
        if self.retained_pictures.is_empty() {
            return None;
        }
        self.retained_isolated_picture.as_ref()?.base()
    }

    /// Retention attempts, native exports, local rasterizations, reused presentations.
    /// Collected only with profiling or retained-picture tracing enabled.
    pub fn retained_picture_statistics(&self) -> (u64, u64, u64, u64) {
        let [attempts, exports, rasterizations, reused] = self.retained_picture_counts;
        (attempts, exports, rasterizations, reused)
    }

    pub fn new() -> Self {
        let font_system = {
            let _setup = crate::profile::span(crate::profile::Phase::FontSystemSetup);
            Self::configure_complete_font_system(webcanvas::fonts::new_font_system())
        };
        Self::new_with_font_system(font_system)
    }

    /// Construct only after complete system-font discovery has been published.
    /// Never starts discovery or waits for an in-progress prewarm.
    pub fn try_new() -> Option<Self> {
        let font_system = {
            let _setup = crate::profile::span(crate::profile::Phase::FontSystemSetup);
            Self::configure_complete_font_system(webcanvas::fonts::try_new_font_system()?)
        };
        Some(Self::new_with_font_system(font_system))
    }

    /// Initialize from caller-supplied real fonts without system discovery.
    #[cfg(test)]
    pub(crate) fn from_font_system(fonts: FontSystem) -> Self {
        let font_system = {
            let _setup = crate::profile::span(crate::profile::Phase::FontSystemSetup);
            Self::configure_complete_font_system(fonts)
        };
        Self::new_with_font_system(font_system)
    }

    /// Use real default fonts immediately while full discovery runs elsewhere.
    pub fn new_streaming_fonts() -> Self {
        let (font_system, pending) = {
            let _setup = crate::profile::span(crate::profile::Phase::FontSystemSetup);
            let pending = !webcanvas::fonts::system_fonts_ready();
            let fonts = webcanvas::fonts::new_streaming_font_system();
            (Self::configure_complete_font_system(fonts), pending)
        };
        let mut renderer = Self::new_with_font_system(font_system);
        renderer.system_fonts_pending = pending;
        renderer
    }

    /// Merge a published baseline once, preserving page face IDs and aliases.
    /// Hosts must commit document geometry in the same update before painting.
    pub fn refresh_system_fonts(&mut self) -> bool {
        if !self.system_fonts_pending {
            return false;
        }
        let Some(changed) = webcanvas::fonts::try_merge_system_fonts(&mut self.font_system) else {
            return false;
        };
        self.system_fonts_pending = false;
        if changed {
            configure_generic_font_families(&mut self.font_system);
            crate::layout::inline_layout::reset_font_family_caches();
            self.shape_buf = None;
            self.system_font_reflow_pending = true;
            self.invalidate_display_list();
        }
        changed
    }

    /// Call only after the refreshed fonts have been committed to geometry.
    pub(crate) fn acknowledge_system_font_reflow(&mut self) {
        self.system_font_reflow_pending = false;
    }

    fn configure_complete_font_system(mut fonts: FontSystem) -> FontSystem {
        configure_generic_font_families(&mut fonts);
        crate::layout::inline_layout::reset_font_family_caches();
        fonts
    }

    fn new_with_font_system(font_system: FontSystem) -> Self {
        #[cfg(test)]
        RENDERER_CONSTRUCTIONS.with(|count| count.set(count.get() + 1));
        Self {
            font_system,
            system_fonts_pending: false,
            system_font_reflow_pending: false,
            swash_cache: SwashCache::new(),
            component_registry: ComponentRegistry::default(),
            layout_engine_inner: crate::layout::LayoutEngine::new(),
            zoom: 1.0,
            scale: 1.0,
            canvas_background: tiny_skia::Color::WHITE,
            retained_scroll: None,
            retained_scroll_native: false,
            retained_scroll_layer: None,
            shape_buf: None,
            ctrl_held: false,
            shift_held: false,
            touches: std::collections::HashMap::new(),
            pinch_dist: None,
            touch_centroid: None,
            cursor_physical: (0.0, 0.0),
            viewport_h: 700.0,
            cached_display_list: None,
            background_attachments: Default::default(),
            cached_display_list_animation_sample: Default::default(),
            background_position_commands: Default::default(),
            #[cfg(test)]
            animation_command_test_work: [0; 4],
            committed_pixel_list: None,
            cached_display_list_viewport: (f32::NAN, f32::NAN),
            cached_display_list_raster_scale: f32::NAN,
            cached_display_list_scroll: (f32::NAN, f32::NAN),
            cached_animation_nested_scroll: Vec::new(),
            cached_text_selection: Vec::new(),
            cached_tile_paint_key: None,
            cached_scroll_x: 0.0,
            cached_scroll_y: 0.0,
            cached_paint_top: 0.0,
            cached_paint_bottom: 0.0,
            cached_hovered_id: 0,
            display_list_dirty: true,
            cached_layout_generation: 0,
            cached_content_surface: None,
            painted_validation_overlay: None,
            cached_surface_animation_rects: Vec::new(),
            cached_surface_scale: 0.0,
            cached_surface_zoom: 0.0,
            cached_surface_scroll_x: f32::NAN,
            cached_surface_scroll_y: f32::NAN,
            cached_surface_layout_generation: 0,
            cached_surface_hovered_id: 0,
            cached_surface_active_id: 0,
            cached_surface_caret_visible: false,
            cached_native_control: None,
            pending_native_controls: std::collections::HashSet::new(),
            native_progress_clock: Default::default(),
            native_progress_epoch: None,
            native_progress_samples: Default::default(),
            #[cfg(test)]
            native_control_local_records: (0, 0),
            cached_surface_animation_sample: Default::default(),
            native_control_commands: NativeControlCommandIndex::default(),
            #[cfg(test)]
            native_control_paint_counts: (0, 0),
            #[cfg(test)]
            native_control_framebuffer_copy_bytes: 0,
            #[cfg(test)]
            native_control_cache_copy_work: [0; 3],
            native_vertical_goal: None,
            paint_only_display_list_dirty: false,
            paint_only_animation_update: false,
            dynamic_bitmap_paint_pending: false,
            ordinary_hover_paint_pending: false,
            dynamic_bitmap_damage_batch: None,
            native_control_damage_batch: None,
            #[cfg(test)]
            bitmap_region_test_work: [0; 3],
            pending_resource_relayout: false,
            last_resource_relayout: None,
            last_animation_layout_values: std::collections::HashMap::new(),
            next_idle_animation_sample: None,
            last_idle_scroll_x: f32::NAN,
            last_idle_scroll_y: f32::NAN,
            dirty_paint_rects: Vec::new(),
            content_offset_y: 0.0,
            compositor: compositor::Compositor::new(),
            tile_manager: tiles::TileManager::new(),
            paint_segments: None,
            retained_isolated_picture: None,
            retained_group_rasters: Default::default(),
            retained_pictures_native: false,
            retained_pictures_software: false,
            retained_pictures: Vec::new(),
            retained_picture_counts: [0; 4],
            retained_picture_trace_last: None,
            retained_picture_trace_lines: 0,
            use_tiles: std::env::var_os("WEBCORE_DISABLE_TILES").is_none(),
            #[cfg(test)]
            disable_opaque_occlusion: false,
        }
    }

    pub(crate) fn set_canvas_background(&mut self, color: tiny_skia::Color) {
        if self.canvas_background != color {
            self.canvas_background = color;
            self.invalidate_display_list();
            self.tile_manager.invalidate_all();
            self.paint_segments = None;
        }
    }

    pub(crate) fn document_canvas_color(&self, doc: &Document) -> tiny_skia::Color {
        display_list_builder::canvas_background_color(&doc.root)
            .map(|c| c.to_tiny_skia())
            .unwrap_or(self.canvas_background)
    }

    pub(crate) fn canvas_background_color(root: &WebCore) -> Option<Color> {
        display_list_builder::canvas_background_color(root)
    }

    pub fn invalidate_display_list(&mut self) {
        self.background_position_commands = Default::default();
        self.ordinary_hover_paint_pending = false;
        self.dynamic_bitmap_paint_pending = false;
        self.dynamic_bitmap_damage_batch = None;
        self.native_control_damage_batch = None;
        self.tile_manager.discard_bitmap_damage();
        if let Some(segments) = &mut self.paint_segments {
            for segment in &mut segments.segments { segment.tiles.discard_bitmap_damage(); }
        }
        self.committed_pixel_list = None;
        self.pending_native_controls.clear();
        self.retained_scroll = None;
        self.display_list_dirty = true;
        // Keep the old segments until the rebuilt list can identify which
        // raster layers are unchanged. Changed layers are discarded there.
        self.paint_only_display_list_dirty = false;
        self.cached_paint_top = 0.0;
        self.cached_paint_bottom = 0.0;
        self.cached_content_surface = None;
        self.cached_surface_animation_rects.clear();
        self.dirty_paint_rects.clear();
    }

    pub(crate) fn retained_display_list(&self) -> Option<&display_list::DisplayList> {
        self.cached_display_list.as_ref()
    }

    pub(crate) fn acknowledge_unpainted_hover(&mut self, hovered: u32) {
        self.cached_hovered_id = hovered;
    }

    /// A completed host-offset viewport can be copied without entering page
    /// rendering only when neither retained commands nor overlays need work.
    pub(crate) fn completed_viewport_reusable(
        &self, doc: &Document, scale: f32, width: f32, height: f32,
    ) -> bool {
        self.completed_viewport_rejection(doc, scale, width, height).is_none()
    }

    pub(crate) fn completed_viewport_rejection(
        &self, doc: &Document, scale: f32, width: f32, height: f32,
    ) -> Option<&'static str> {
        if self.display_list_dirty { return Some("display_list_dirty"); }
        if self.paint_only_display_list_dirty { return Some("paint_only_display_list_dirty"); }
        if self.system_font_reflow_pending { return Some("system_font_reflow_pending"); }
        if self.pending_resource_relayout { return Some("pending_resource_relayout"); }
        if self.dynamic_bitmap_paint_pending { return Some("dynamic_bitmap_paint_pending"); }
        if self.dynamic_bitmap_damage_batch.is_some() { return Some("dynamic_bitmap_damage_batch"); }
        if self.committed_pixel_list.is_some() { return Some("committed_pixel_list"); }
        if !self.pending_native_controls.is_empty() { return Some("pending_native_controls"); }
        if !self.dirty_paint_rects.is_empty() { return Some("dirty_paint_rects"); }
        if self.retained_scroll_native { return Some("retained_scroll_native"); }
        if self.retained_pictures_native { return Some("retained_pictures_native"); }
        if self.retained_pictures_software { return Some("retained_pictures_software"); }
        if self.retained_scroll_layer.is_some() { return Some("retained_scroll_layer"); }
        if !self.retained_pictures.is_empty() { return Some("retained_pictures"); }
        if self.painted_validation_overlay.is_some() { return Some("painted_validation_overlay"); }
        if doc.validation_report().is_some() { return Some("validation_report"); }
        if doc.open_select != 0 { return Some("open_select"); }
        if doc.open_picker != 0 { return Some("open_picker"); }
        if doc.editor.has_focus { return Some("editor_focus"); }
        if doc.editor.has_selection() { return Some("editor_selection"); }
        if doc.focused_box != 0 { return Some("focused_box"); }
        // Stationary samples are reusable only after both commands and pixels
        // authenticate that exact sample. Active clocks are fenced by the host.
        if doc.animation_overrides != self.cached_display_list_animation_sample {
            return Some("display_list_animation_sample_mismatch");
        }
        if self.cached_display_list_animation_sample != self.cached_surface_animation_sample {
            return Some("surface_animation_sample_mismatch");
        }
        if self.cached_layout_generation != doc.layout_generation { return Some("layout_generation"); }
        if self.cached_display_list.is_none() { return Some("no_display_list"); }
        if self.scale != scale { return Some("scale"); }
        if self.cached_display_list_viewport !=
            (width / self.zoom.clamp(0.1, 8.0), height / self.zoom.clamp(0.1, 8.0)) {
            return Some("viewport");
        }
        None
    }

    fn committed_pixels_compatible(&self, doc: &Document, scale: f32, width: f32, height: f32) -> bool {
        let zoom = self.zoom.clamp(0.1, 8.0);
        !self.display_list_dirty && !self.paint_only_display_list_dirty
            && !self.system_font_reflow_pending
            && self.pending_native_controls.is_empty()
            && self.cached_surface_animation_sample.is_empty()
            && doc.animation_overrides.is_empty()
            && self.cached_layout_generation == doc.layout_generation
            && self.cached_surface_layout_generation == doc.layout_generation
            && self.cached_surface_hovered_id == doc.hovered_box
            && self.cached_surface_active_id == doc.active_box
            && self.cached_surface_scale == scale && self.cached_surface_zoom == zoom
            && self.cached_surface_scroll_x == doc.scroll_x && self.cached_surface_scroll_y == doc.scroll_y
            && self.cached_display_list_viewport == (width / zoom, height / zoom)
            && self.cached_display_list.as_ref().is_some_and(|list| list.fixed_commands.is_empty())
            && self.cached_content_surface.is_some()
            && self.cached_tile_paint_key.is_some_and(|key| key.0 ==
                isolated_picture_font_generation_from_signature(&self.font_system,
                    webcanvas::fonts::font_resource_signature(&self.font_system)))
    }

    pub(crate) fn patch_committed_pixels(
        &mut self, doc: &Document, updates: &[CommittedPixelUpdate],
        scale: f32, width: f32, height: f32,
    ) -> bool {
        if updates.is_empty() || !self.committed_pixels_compatible(doc, scale, width, height) {
            return false;
        }
        let list = self.committed_pixel_list.as_ref().or(self.cached_display_list.as_ref()).unwrap();
        let mut patched = list.clone();
        if !patch_committed_image_commands(&mut patched, updates) {
            return false;
        }
        // Keep normal raster/segment caches untouched until the full commit.
        self.committed_pixel_list = Some(patched);
        true
    }

    /// Replace established bitmap payloads without recording live DOM. Damage
    /// admission remains independent: effects with unproven bounds fall back.
    pub(crate) fn patch_dynamic_bitmap_pixels(
        &mut self, doc: &Document, updates: &[CommittedPixelUpdate],
        scale: f32, width: f32, height: f32,
    ) -> bool {
        self.patch_dynamic_bitmap_pixels_with_damage(doc, updates, scale, width, height, &[])
    }

    /// Native edits and decoded bitmap ticks share one retained baseline and
    /// damage publication. A failed stage can never reach a partial replay.
    pub(crate) fn patch_native_and_bitmap_pixels(
        &mut self, doc: &Document, updates: &[CommittedPixelUpdate],
        changes: Option<&[NativeControlStatePaint]>, scale: f32, width: f32, height: f32,
    ) -> bool {
        if updates.is_empty() { return false; }
        if self.pending_native_controls.is_empty() && changes.is_none() {
            return self.patch_dynamic_bitmap_pixels(doc, updates, scale, width, height);
        }
        let zoom = self.zoom.clamp(0.1, 8.0);
        let eligible = !updates.is_empty() && (scale * zoom == 1.0 || scale * zoom == 2.0)
            && (!self.use_tiles || ((doc.scroll_x * scale * zoom).fract() == 0.0
                && (doc.scroll_y * scale * zoom).fract() == 0.0))
            && !doc.style_dirty && !doc.hover_changed && !doc.native_state_dirty && !doc.has_dirty_layout()
            && doc.animation_overrides.is_empty() && self.cached_surface_animation_sample.is_empty()
            && !self.native_control_commands.unsafe_effects
            && self.cached_surface_hovered_id == doc.hovered_box
            && self.cached_surface_active_id == doc.active_box
            && self.cached_surface_scroll_x == doc.scroll_x && self.cached_surface_scroll_y == doc.scroll_y;
        if !eligible {
            #[cfg(test)]
            eprintln!("mixed rejection=owner-context style={} hover={} native={} layout={} unsafe={} pending={:?}",
                doc.style_dirty, doc.hover_changed, doc.native_state_dirty, doc.has_dirty_layout(),
                self.native_control_commands.unsafe_effects, self.pending_native_controls);
            self.invalidate_display_list(); return false;
        }
        if let Some(changes) = changes {
            if !self.invalidate_native_control_state_paints(doc, changes) {
                #[cfg(test)]
                eprintln!("mixed rejection=native-state changes={}", changes.len());
                self.invalidate_display_list(); return false;
            }
        }
        if self.pending_native_controls.iter().any(|id|
            self.native_control_commands.controls.get(id).is_none_or(|location| location.fixed))
        {
            self.invalidate_display_list(); return false;
        }
        // Independent damage cannot be relabeled as native-control damage.
        let viewport = Rect::new(doc.scroll_x, doc.scroll_y, width / zoom, height / zoom);
        let native_bounds = coalesce_dirty_rects(self.pending_native_controls.iter()
            .filter_map(|id| doc.get_node(*id))
            .map(|node| inflate_rect(node.layout.border_rect, 8.0)).collect(), viewport);
        let unrelated_damage = self.dirty_paint_rects.iter().any(|rect| !native_bounds.iter().any(|bound|
            rect.x >= bound.x && rect.y >= bound.y
                && rect.right() <= bound.right() && rect.bottom() <= bound.bottom()));
        if unrelated_damage || (!self.pending_native_controls.is_empty() && !self.patch_native_control_commands(doc))
        {
            #[cfg(test)]
            eprintln!("mixed rejection=native-damage-or-command unrelated={unrelated_damage} damage={:?} bounds={native_bounds:?} pending={:?}",
                self.dirty_paint_rects, self.pending_native_controls);
            self.invalidate_display_list(); return false;
        }
        let native_damage = std::mem::take(&mut self.dirty_paint_rects);
        let pending = std::mem::take(&mut self.pending_native_controls);
        let patched = self.patch_dynamic_bitmap_pixels_with_damage(doc, updates, scale, width, height, &native_damage);
        if !patched {
            #[cfg(test)]
            eprintln!("mixed rejection=bitmap-baseline cached_generation={} generation={} font_match={} dirty={} paint_only={}",
                self.cached_layout_generation, doc.layout_generation,
                self.cached_tile_paint_key.is_some_and(|key| key.0 == isolated_picture_font_generation(&self.font_system)),
                self.display_list_dirty, self.paint_only_display_list_dirty);
            self.dirty_paint_rects.extend(native_damage);
            self.pending_native_controls = pending;
            self.invalidate_display_list();
        } else {
            let control = Self::native_control_paint_state(doc);
            if !pending.is_empty() && [self.cached_native_control, control].into_iter().flatten()
                .all(|state| pending.contains(&state.node_id)) {
                self.cached_native_control = control;
            }
            // Keep native damage classified through render's guarded replay.
            // Generic damage clipping adds an AA mask to native border paths;
            // the existing native path uses natural, document-phased bounds.
            self.pending_native_controls = pending;
        }
        patched
    }

    fn native_control_paint_state(doc: &Document) -> Option<NativeControlPaintState> {
        doc.get_node(doc.focused_box)
            .filter(|node| crate::types::is_text_input(node) || node.tag == "select"
                || doc.is_range_input(node.node_id))
            .map(|node| NativeControlPaintState {
                node_id: node.node_id,
                value_hash: {
                    use std::hash::{Hash, Hasher};
                    let mut hash = std::collections::hash_map::DefaultHasher::new();
                    crate::types::input_value(node).hash(&mut hash);
                    hash.finish()
                },
                selection: (crate::types::is_text_input(node)
                    && node.input_cursor != node.input_sel_anchor)
                    .then_some((node.input_cursor.min(node.input_sel_anchor),
                        node.input_cursor.max(node.input_sel_anchor))),
                scroll_bits: (node.layout.scroll_left.to_bits(), node.layout.scroll_top.to_bits()),
            })
    }

    fn patch_dynamic_bitmap_pixels_with_damage(
        &mut self, doc: &Document, updates: &[CommittedPixelUpdate],
        scale: f32, width: f32, height: f32, extra_damage: &[Rect],
    ) -> bool {
        use display_list::PaintCmd;
        let zoom = self.zoom.clamp(0.1, 8.0);
        if updates.is_empty() || self.display_list_dirty || self.paint_only_display_list_dirty
            || !self.dirty_paint_rects.is_empty() || !self.pending_native_controls.is_empty()
            || self.committed_pixel_list.is_some() || self.system_font_reflow_pending
            || doc.style_dirty || doc.hover_changed || doc.native_state_dirty || doc.has_dirty_layout()
            || !doc.animation_overrides.is_empty() || !self.cached_display_list_animation_sample.is_empty()
            || self.cached_layout_generation != doc.layout_generation
            || self.cached_surface_layout_generation != doc.layout_generation
            || self.cached_surface_hovered_id != doc.hovered_box
            || self.cached_surface_active_id != doc.active_box
            || self.cached_surface_scale != scale || self.cached_surface_zoom != zoom
            || self.cached_scroll_x != doc.scroll_x || self.cached_scroll_y != doc.scroll_y
            || self.cached_surface_scroll_x != doc.scroll_x || self.cached_surface_scroll_y != doc.scroll_y
            || self.cached_display_list_viewport != (width / zoom, height / zoom)
            || self.cached_content_surface.as_ref().is_none_or(|surface|
                surface.width() != (width * scale).ceil() as u32
                    || surface.height() != (height * scale).ceil() as u32)
            || self.cached_tile_paint_key.is_none_or(|key| key.0 !=
                isolated_picture_font_generation_from_signature(&self.font_system,
                    webcanvas::fonts::font_resource_signature(&self.font_system)))
        { return false; }
        let Some(before) = self.cached_display_list.as_ref() else { return false; };
        let mut fixed = false;
        for command in &before.commands {
            match command {
                PaintCmd::BeginFixedPosition => fixed = true,
                PaintCmd::EndFixedPosition => fixed = false,
                PaintCmd::Image { data, .. } if fixed && data.shared_parts().is_some_and(|(pixels, _, _)|
                    updates.iter().any(|update| std::sync::Arc::ptr_eq(pixels, &update.old))) => return false,
                _ => {}
            }
        }
        let mut after = before.clone();
        if !patch_committed_image_commands(&mut after, updates) { return false; }
        let Some(mut damage) = compositor::simple_paint_damage(before, &after, scale * zoom)
            else { return false; };
        damage.extend_from_slice(extra_damage);
        let main_regions = if self.use_tiles && self.paint_segments.is_none()
            && bitmap_region_replay_supported(&after) {
            self.tile_manager.capture_bitmap_damage(&damage)
        } else { Default::default() };
        let segment_regions: Vec<_> = self.paint_segments.as_ref().map(|segments|
            segments.segments.iter().map(|segment|
                if self.use_tiles && !segment.fixed && bitmap_region_replay_supported(&segment.list) {
                    segment.tiles.capture_bitmap_damage(&damage)
                } else { Default::default() }).collect()).unwrap_or_default();
        let mut segments = if self.paint_segments.is_some() {
            let Some(segments) = compositor::PaintSegments::from_display_list(
                &after, width / zoom, doc.cached_scroll_height()) else { return false; };
            Some(segments)
        } else { None };
        // All fallible validation is complete before publishing any replacement.
        if let Some(next) = &mut segments {
            next.retain_unchanged_rasters_with_fonts(self.paint_segments.take().unwrap(),
                self.cached_tile_paint_key.map(|key| key.0), self.cached_tile_paint_key.unwrap().0);
        }
        for rect in &damage { self.tile_manager.invalidate_rect(rect); }
        self.paint_segments = segments;
        self.background_attachments = background_attachment::BackgroundAttachments::capture_with_ink(doc, &after,
            self.paint_segments.as_ref(), &mut self.font_system, &mut self.swash_cache,
            self.scale * self.zoom.clamp(0.1, 8.0), &self.tile_manager);
        self.cached_display_list = Some(after);
        self.background_position_commands = Default::default();
        self.dynamic_bitmap_paint_pending = true;
        self.retained_scroll = None;
        self.invalidate_paint_rects(damage);
        self.dynamic_bitmap_damage_batch = Some(self.dirty_paint_rects.clone());
        self.tile_manager.publish_bitmap_damage(main_regions);
        if let Some(segments) = &mut self.paint_segments {
            for (segment, regions) in segments.segments.iter_mut().zip(segment_regions) {
                segment.tiles.publish_bitmap_damage(regions);
            }
        }
        true
    }

    /// Visibility was already computed by the admitted bitmap publication's
    /// canonical damage clipping. Reading it must not register that batch twice.
    pub(crate) fn dynamic_bitmap_paint_visible(&self) -> bool {
        self.dynamic_bitmap_damage_batch.as_ref().is_some_and(|rects| !rects.is_empty())
    }

    #[cfg(test)]
    pub(crate) fn dynamic_bitmap_commands_for_test(&self) -> display_list::DisplayList {
        self.cached_display_list.as_ref().unwrap().clone()
    }

    #[cfg(test)]
    pub(crate) fn invalidate_raster_tiles_for_test(&mut self) {
        self.tile_manager.invalidate_all();
        if let Some(segments) = &mut self.paint_segments {
            segments.invalidate_all();
        }
    }

    #[cfg(test)]
    pub(crate) fn dynamic_bitmap_tile_work_for_test(&self) -> (usize, usize) {
        if let Some(segments) = &self.paint_segments {
            segments.segments.iter().fold((0, 0), |(dirty, total), segment|
                (dirty + segment.tiles.tiles.values().filter(|tile| tile.dirty).count(),
                    total + segment.tiles.tiles.len()))
        } else {
            (self.tile_manager.tiles.values().filter(|tile| tile.dirty).count(), self.tile_manager.tiles.len())
        }
    }

    #[cfg(test)]
    pub(crate) fn bitmap_region_work_for_test(&self) -> [u64; 3] {
        // Regional tiles, regional cleared pixels, canonical full cleared pixels.
        self.bitmap_region_test_work
    }

    /// Replay only committed commands. A miss never falls back to DOM recording.
    /// TODO: Preserve a committed validation-overlay raster here. The base
    /// excludes the report, and live DOM bounds may belong to deferred geometry.
    pub(crate) fn render_committed_pixels(
        &mut self, doc: &Document, target: &mut Pixmap,
        scale: f32, width: f32, height: f32,
    ) -> bool {
        if !self.committed_pixels_compatible(doc, scale, width, height)
            || self.cached_content_surface.as_ref().is_none_or(|surface|
                surface.width() != target.width() || surface.height() != target.height())
        { return false; }
        if let Some(list) = &self.committed_pixel_list {
            target.fill(self.cached_tile_paint_key.unwrap().4);
            display_list_replay::replay_with_scroll(list, target,
                scale * self.zoom.clamp(0.1, 8.0), &mut self.font_system,
                &mut self.swash_cache, doc.scroll_x, doc.scroll_y);
        } else {
            target.data_mut().copy_from_slice(self.cached_content_surface.as_ref().unwrap().data());
        }
        true
    }

    /// Requires an admitted snapshot and canvas identities from its validated
    /// source revision. No live DOM, geometry commit or ordinary cache mutation.
    pub(crate) fn prepare_visible_checkpoint(
        &mut self,
        snapshot: &crate::layout::preparation::VisibleGeometrySnapshot,
        canvas: VisibleCheckpointCanvas,
        scale: f32,
        hovered_id: u32,
        active_id: u32,
        visited_hrefs: &std::collections::HashSet<String>,
        base_url: &str,
    ) -> Option<VisibleCheckpointPaint> {
        let zoom = self.zoom.clamp(0.1, 8.0);
        let w = snapshot.visible_band.w * scale * zoom;
        let h = snapshot.visible_band.h * scale * zoom;
        if self.system_font_reflow_pending || !scale.is_finite() || scale <= 0.0 || !zoom.is_finite()
            || !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0
            || w.ceil() >= u32::MAX as f32 || h.ceil() >= u32::MAX as f32
        { return None; }
        let list = display_list_builder::build_visible_checkpoint(snapshot, canvas,
            hovered_id, active_id, visited_hrefs, base_url, Some(&mut self.font_system as *mut _))?;
        // Recording can lazily promote font sources, so capture after recording.
        let font_generation = render_font_generation_snapshot(&self.font_system, &mut self.swash_cache, &mut None);
        let clear_color = self.canvas_background;
        Some(VisibleCheckpointPaint {
            list, band: snapshot.visible_band, generation: snapshot.input_generation,
            font_generation, scale, zoom, pixels: (w.ceil() as u32, h.ceil() as u32),
            clear_color, canvas_background: self.canvas_background,
        })
    }

    /// Replay only the immutable checkpoint. A mismatch never records live DOM.
    /// Caller must retain the preparation's source/scroll/job validity fence.
    pub(crate) fn render_visible_checkpoint(
        &mut self, paint: &VisibleCheckpointPaint, target: &mut Pixmap, scale: f32,
    ) -> bool {
        if self.system_font_reflow_pending || scale != paint.scale || self.zoom.clamp(0.1, 8.0) != paint.zoom
            || (target.width(), target.height()) != paint.pixels
            || self.canvas_background != paint.canvas_background
            || render_font_generation_snapshot(&self.font_system, &mut self.swash_cache, &mut None) != paint.font_generation
        { return false; }
        target.fill(paint.clear_color);
        display_list_replay::replay_with_scroll(&paint.list, target, paint.scale * paint.zoom,
            &mut self.font_system, &mut self.swash_cache, paint.band.x, paint.band.y);
        true
    }

    pub(crate) fn invalidate_paint_only_display_list(&mut self) {
        self.native_control_damage_batch = None;
        self.committed_pixel_list = None;
        self.pending_native_controls.clear();
        self.paint_only_animation_update = false;
        self.retained_scroll = None;
        self.display_list_dirty = true;
        self.paint_only_display_list_dirty = true;
        // render() invalidates tiles intersecting the accumulated damage.
        // Clearing every tile here discarded unchanged scroll content on each
        // image or animation frame, even for an offscreen animation.
    }

    pub(crate) fn invalidate_animation_paint_only_display_list(&mut self) {
        let pending = std::mem::take(&mut self.pending_native_controls);
        self.invalidate_paint_only_display_list();
        self.pending_native_controls = pending;
        self.paint_only_animation_update = true;
    }

    pub(crate) fn invalidate_scroll_display_list(&mut self) {
        let retained = self.retained_scroll.take();
        self.invalidate_display_list();
        // The retained key checks content/style/layout changes independently;
        // changing only a scroll offset does not invalidate its source pixels.
        self.retained_scroll = retained;
    }

    pub(crate) fn invalidate_native_control(&mut self, node_id: u32, rect: Rect) {
        let regional_batch = (!self.display_list_dirty && self.dirty_paint_rects.is_empty())
            || (!self.pending_native_controls.is_empty()
                && self.native_control_damage_batch.as_ref() == Some(&self.dirty_paint_rects));
        // Never treat an earlier resource/style invalidation as a control edit.
        let can_patch = (!self.display_list_dirty && self.dirty_paint_rects.is_empty())
            || !self.pending_native_controls.is_empty()
            || self.paint_only_animation_update
            || (self.dynamic_bitmap_paint_pending
                && self.dynamic_bitmap_damage_batch.as_ref() == Some(&self.dirty_paint_rects)
                && !self.display_list_dirty && !self.paint_only_display_list_dirty);
        let animation_update = self.paint_only_animation_update;
        let mut pending = std::mem::take(&mut self.pending_native_controls);
        self.invalidate_paint_only_display_list();
        self.paint_only_animation_update = animation_update;
        if can_patch {
            pending.insert(node_id);
            self.pending_native_controls = pending;
        }
        self.invalidate_paint_rects([rect]);
        if can_patch && regional_batch && !animation_update && !self.dynamic_bitmap_paint_pending {
            self.native_control_damage_batch = Some(self.dirty_paint_rects.clone());
        }
    }

    pub(crate) fn invalidate_native_progress_discovery(&mut self) {
        self.native_progress_clock.invalidate();
    }

    pub(crate) fn native_progress_debug_snapshot(&self)
        -> crate::types::native_progress::NativeProgressDebugSnapshot
    {
        self.native_progress_clock.debug_snapshot()
    }

    #[cfg(test)]
    pub(crate) fn native_progress_discovery_visits_for_test(&self) -> usize {
        self.native_progress_clock.discovery_visits_for_test()
    }

    pub(crate) fn reset_native_progress(&mut self) {
        self.native_progress_clock.reset();
        self.native_progress_epoch = None;
        self.native_progress_samples.clear();
    }

    pub(crate) fn apply_native_progress_tick(&mut self,
        tick: &crate::types::native_progress::NativeProgressTick) -> bool
    {
        if tick.reset || tick.epoch.is_some() && tick.epoch != self.native_progress_epoch {
            self.native_progress_samples.clear();
        }
        if tick.epoch.is_some() { self.native_progress_epoch = tick.epoch; }
        for &(id, sample) in &tick.samples {
            if let Some(sample) = sample { self.native_progress_samples.insert(id, sample); }
            else { self.native_progress_samples.remove(&id); }
        }
        for &(id, rect) in &tick.damage { self.invalidate_native_control(id, rect); }
        !tick.damage.is_empty()
    }

    pub(crate) fn sample_native_progress_at(&mut self, doc: &Document,
        now: std::time::Instant, width: f32, height: f32) -> bool
    {
        if doc.style_dirty { self.native_progress_clock.invalidate(); }
        let tick = self.native_progress_clock.sample(doc, now, width, height);
        self.apply_native_progress_tick(&tick)
    }

    fn reconcile_native_checked_paint(&mut self, doc: &Document) {
        if self.display_list_dirty {
            return;
        }
        // The retained command is the paint baseline, including radio peers
        // changed without focus. Inspect indexed controls, not the DOM tree.
        let damage: Vec<_> = self.cached_display_list.as_ref().into_iter()
            .flat_map(|list| self.native_control_commands.controls.iter().filter_map(move |(id, location)| {
                let display_list::PaintCmd::FormElement { input_type, checked, .. } =
                    list.commands.get(location.command)? else { return None; };
                if !matches!(input_type.as_str(), "checkbox" | "radio") {
                    return None;
                }
                let node = doc.get_node(*id)?;
                (node.checkedness != *checked).then_some((*id, node.layout.border_rect))
            })).collect();
        for (id, rect) in damage {
            self.invalidate_native_control(id, rect);
        }
    }

    /// Successful local command updates and their device-pixel damage area.
    #[cfg(test)]
    pub(crate) fn native_control_paint_statistics(&self) -> (u64, u64) {
        self.native_control_paint_counts
    }

    #[cfg(test)]
    pub(crate) fn native_control_framebuffer_copy_bytes(&self) -> u64 {
        self.native_control_framebuffer_copy_bytes
    }

    #[cfg(test)]
    pub(crate) fn native_control_cache_copy_work_for_test(&self) -> [u64; 3] {
        self.native_control_cache_copy_work
    }

    #[cfg(test)]
    pub(crate) fn native_control_local_record_statistics(&self) -> (u64, u64) {
        self.native_control_local_records
    }

    /// Replace one authenticated ordinary stacking range; retain canonical
    /// command ordering, damage calculation and raster paths.
    pub(crate) fn invalidate_ordinary_hover_paint_delta(
        &mut self, doc: &Document, delta: &crate::frame::OrdinaryHoverPaintDelta,
    ) -> bool {
        use display_list::PaintCmd;
        if self.display_list_dirty || self.paint_only_display_list_dirty
            || !self.dirty_paint_rects.is_empty() || !self.pending_native_controls.is_empty()
            || self.dynamic_bitmap_paint_pending || self.committed_pixel_list.is_some()
            || self.system_font_reflow_pending || self.pending_resource_relayout
            || self.zoom.clamp(0.1, 8.0) != 1.0
            || self.cached_surface_scale != doc.device_pixel_ratio
            || self.cached_surface_zoom != 1.0
            || self.cached_display_list_viewport != (doc.viewport_w, doc.viewport_h)
            || self.cached_scroll_x != doc.scroll_x || self.cached_scroll_y != doc.scroll_y
            || self.cached_surface_scroll_x != doc.scroll_x || self.cached_surface_scroll_y != doc.scroll_y
            || !self.cached_display_list_animation_sample.is_empty()
            || !self.cached_surface_animation_sample.is_empty()
            || doc.focused_box != 0 || doc.editor.has_focus || doc.editor.has_selection()
            || doc.open_select != 0 || doc.open_picker != 0 || doc.validation_report().is_some()
        { return false; }
        let Some((node, styles)) = delta.validated_owner(doc,
            self.cached_layout_generation, self.cached_hovered_id) else {
            return false;
        };
        if !ordinary_hover_range_owner_supported(node) { return false; }
        // Authenticate the indexed path and reject contexts the standalone
        // canonical subtree entry cannot reconstruct (including inline parents).
        let Some(path) = doc.node_index.get(&node.node_id) else { return false; };
        let mut ancestor = &doc.root;
        for step in path {
            if !ordinary_hover_context_supported(ancestor)
                || !matches!(ancestor.used_display(), Display::Block | Display::FlowRoot)
            { return false; }
            let Some(child) = ancestor.children.get(*step as usize) else { return false; };
            ancestor = child;
        }
        if ancestor.node_id != node.node_id { return false; }
        let mut pending = vec![node];
        while let Some(child) = pending.pop() {
            if !ordinary_hover_context_supported(child)
                || !matches!(child.used_display(), Display::Block | Display::FlowRoot | Display::Inline)
                || (child.node_id != node.node_id && child.style.position != Position::Static)
            { return false; }
            pending.extend(child.children.iter());
        }
        let Some(surface) = self.cached_content_surface.as_ref() else { return false; };
        if surface.width() != (doc.viewport_w * doc.device_pixel_ratio).ceil() as u32
            || surface.height() != (doc.viewport_h * doc.device_pixel_ratio).ceil() as u32
        { return false; }
        let Some(list) = self.cached_display_list.as_ref() else { return false; };
        if !list.fixed_commands.is_empty() || list.has_scroll_dependent_sticky
            || list.commands.iter().any(|command| matches!(command,
                PaintCmd::PushFilter { .. } | PaintCmd::BackdropFilter { .. }
                | PaintCmd::PushMask { .. } | PaintCmd::PushMaskGroup { .. }
                | PaintCmd::PushBlendMode { .. } | PaintCmd::PushTransform { .. }
                | PaintCmd::BeginFixedPosition))
        { return false; }
        let font_generation = isolated_picture_font_generation_from_signature(&self.font_system,
            webcanvas::fonts::font_resource_signature(&self.font_system));
        if self.cached_tile_paint_key.map(|key| key.0) != Some(font_generation) {
            return false;
        }
        let mut stack = Vec::new();
        let mut range = None;
        let mut owners = 0;
        for (index, command) in list.commands.iter().enumerate() {
            match command {
                PaintCmd::BeginStackingContext { node_id, .. } => {
                    if *node_id == node.node_id { owners += 1; }
                    stack.push((index, *node_id));
                }
                PaintCmd::EndStackingContext => {
                    let Some((start, id)) = stack.pop() else { return false; };
                    if id == node.node_id { range = Some(start..index + 1); }
                }
                _ => {}
            }
        }
        if owners != 1 || !stack.is_empty() { return false; }
        let Some(range) = range else { return false; };
        let mut before_node = node.clone();
        let mut before_nodes = vec![&mut before_node];
        let mut before_styles = styles.iter();
        while let Some(before) = before_nodes.pop() {
            let Some(style) = before_styles.next() else { return false; };
            before.style = style.clone();
            if !ordinary_hover_context_supported(before) { return false; }
            before_nodes.extend(before.children.iter_mut());
        }
        if before_styles.next().is_some() || !ordinary_hover_range_owner_supported(&before_node) {
            return false;
        }
        let font_system = Some(&mut self.font_system as *mut cosmic_text::FontSystem);
        let build = |node: &WebCore| display_list_builder::build_display_list_subtree_with_font_system(
            node, &doc.root, doc.viewport_w, doc.viewport_h, doc.scroll_x, doc.scroll_y,
            doc.hovered_box, doc.active_box, &doc.visited_urls, &doc.base_url, font_system);
        let before = build(&before_node);
        let replacement = build(node);
        if !before.fixed_commands.is_empty() || !replacement.fixed_commands.is_empty()
            || before.has_scroll_dependent_sticky || replacement.has_scroll_dependent_sticky
            || before.commands.as_slice() != &list.commands[range.clone()]
            || !matches!(replacement.commands.first(), Some(PaintCmd::BeginStackingContext { node_id, .. })
                if *node_id == node.node_id)
            || replacement.commands.last() != Some(&PaintCmd::EndStackingContext)
            || before.commands.first() != replacement.commands.first()
        { return false; }
        let mut after = list.clone();
        after.commands.splice(range, replacement.commands);
        // Measure the actual retained tile phases, including negative origins.
        // Large retained sets keep the canonical full-record fallback.
        if self.use_tiles && self.tile_manager.tiles.len() > 64 { return false; }
        let origin = if self.use_tiles { (0.0, 0.0) } else { (doc.scroll_x, doc.scroll_y) };
        let retained_tiles = self.use_tiles.then_some(&self.tile_manager);
        let font_system = &mut self.font_system;
        let swash_cache = &mut self.swash_cache;
        let Some(damage) = compositor::simple_paint_damage_with_text_ink(
            list, &after, doc.device_pixel_ratio, |command| {
                text_ink_at_retained_origins(command, font_system, swash_cache,
                    doc.device_pixel_ratio, origin, retained_tiles)
            })
            else { return false; };
        if isolated_picture_font_generation_from_signature(&self.font_system,
            webcanvas::fonts::font_resource_signature(&self.font_system)) != font_generation
        { return false; }
        let mut segments = if self.paint_segments.is_some() {
            let Some(segments) = compositor::PaintSegments::from_display_list(&after,
                doc.viewport_w, doc.cached_scroll_height()) else { return false; };
            Some(segments)
        } else { None };
        // No fallible recording/range/damage checks remain at publication.
        if let Some(next) = &mut segments {
            next.retain_unchanged_rasters_with_fonts(self.paint_segments.take().unwrap(),
                Some(font_generation), font_generation);
        }
        for rect in &damage { self.tile_manager.invalidate_rect(rect); }
        self.native_control_commands = NativeControlCommandIndex::build(&after, segments.as_ref());
        self.paint_segments = segments;
        self.background_attachments = background_attachment::BackgroundAttachments::capture_with_ink(doc, &after,
            self.paint_segments.as_ref(), &mut self.font_system, &mut self.swash_cache,
            self.scale * self.zoom.clamp(0.1, 8.0), &self.tile_manager);
        self.cached_display_list = Some(after);
        self.background_position_commands = Default::default();
        self.cached_layout_generation = doc.layout_generation;
        self.cached_surface_layout_generation = doc.layout_generation;
        self.cached_hovered_id = doc.hovered_box;
        self.retained_scroll = None;
        self.ordinary_hover_paint_pending = true;
        self.invalidate_paint_rects(damage);
        true
    }

    pub(crate) fn invalidate_native_control_hover_delta(
        &mut self, doc: &Document, delta: &crate::frame::NativeControlHoverDelta,
    ) -> bool {
        let Some(changes) = delta.validated_changes(
            doc, self.cached_layout_generation, self.cached_hovered_id,
        ) else { return false; };
        if !self.invalidate_native_control_state_paints(doc, changes) {
            return false;
        }
        // Commands and all endpoint damage are accepted atomically above.
        // The old surface remains unauthenticated until canonical replay paints it.
        self.cached_hovered_id = doc.hovered_box;
        true
    }

    #[cfg(test)]
    pub(crate) fn native_hover_state_for_test(&self) -> (u32, u32) {
        (self.cached_hovered_id, self.cached_surface_hovered_id)
    }

    pub(crate) fn invalidate_native_control_state_paints(
        &mut self,
        doc: &Document,
        changes: &[NativeControlStatePaint],
    ) -> bool {
        use display_list::PaintCmd;
        if self.native_control_commands.unsafe_effects || self.cached_content_surface.is_none() {
            return false;
        }
        let font_system = Some(&mut self.font_system as *mut cosmic_text::FontSystem);
        let Some(list) = self.cached_display_list.as_ref() else {
            return false;
        };
        if changes.is_empty() {
            self.cached_layout_generation = doc.layout_generation;
            self.cached_surface_layout_generation = doc.layout_generation;
            return true;
        }
        let surface = self.cached_content_surface.as_ref().unwrap();
        let scale = self.cached_surface_scale * self.cached_surface_zoom;
        let width = surface.width() as f32 / scale;
        let height = surface.height() as f32 / scale;
        let mut replacements = Vec::new();
        let mut segment_replacements = Vec::new();
        let mut damage = Vec::new();
        #[cfg(test)]
        let mut recorded = 0;
        for change in changes {
            let Some(node) = doc.get_node(change.node_id) else {
                return false;
            };
            let Some(location) = self.native_control_commands.controls.get(&change.node_id) else {
                return false;
            };
            if !location.eligible
                || !matches!(node.tag.as_str(), "input" | "textarea" | "select")
                || node.style.position == Position::Fixed
                || change.before.position == Position::Fixed
                || node.layout.border_rect != change.border_rect
                || node.layout.content_rect != change.content_rect
                || !node.style.reuses_geometry_from_with_paint_color(&change.before)
                || node.shadow_root.is_some()
                || !node.style.box_shadow.is_empty()
                || !change.before.box_shadow.is_empty()
                || !node.style.text_shadow.is_empty()
                || !change.before.text_shadow.is_empty()
            {
                return false;
            }
            let mut old = node.clone();
            old.style = change.before.clone();
            let build = |node: &WebCore| {
                display_list_builder::build_display_list_subtree_with_font_system(
                    node,
                    &doc.root,
                    width,
                    height,
                    doc.scroll_x,
                    doc.scroll_y,
                    doc.hovered_box,
                    doc.active_box,
                    &doc.visited_urls,
                    &doc.base_url,
                    font_system,
                )
            };
            let before = build(&old);
            let after = build(node);
            let anchor = |commands: &[PaintCmd]| {
                let mut matching = commands.iter().enumerate().filter_map(|(i, command)|
                    matches!(command, PaintCmd::FormElement { node_id, .. } if *node_id == change.node_id).then_some(i));
                let first = matching.next()?;
                matching.next().is_none().then_some(first)
            };
            let Some(old_anchor) = anchor(&before.commands) else {
                return false;
            };
            if anchor(&after.commands).is_none()
                || !before.fixed_commands.is_empty()
                || !after.fixed_commands.is_empty()
            {
                return false;
            }
            let valid_range = |commands: &[PaintCmd], anchor: usize| {
                let start = anchor.checked_sub(old_anchor)?;
                let end = start.checked_add(before.commands.len())?;
                let candidate = commands.get(start..end)?;
                let equal = candidate
                    .iter()
                    .zip(&before.commands)
                    .all(|(a, b)| match (a, b) {
                        (
                            PaintCmd::FormElement {
                                node_id: a,
                                rect: ar,
                                ..
                            },
                            PaintCmd::FormElement {
                                node_id: b,
                                rect: br,
                                ..
                            },
                        ) => a == b && ar == br,
                        _ => a == b,
                    });
                equal.then_some(start..end)
            };
            let Some(range) = valid_range(&list.commands, location.command) else {
                #[cfg(test)]
                {
                    let start = location.command.saturating_sub(old_anchor);
                    let candidate = list.commands.get(start..start.saturating_add(before.commands.len()));
                    eprintln!("native-state range rejection id={} anchor={} old_anchor={} count={} candidate={:?} expected={:?}",
                        change.node_id, location.command, old_anchor, before.commands.len(), candidate, before.commands);
                }
                return false;
            };
            replacements.push((range, after.commands.clone()));
            for &(segment, position) in &location.segments {
                let Some(layer) = self
                    .paint_segments
                    .as_ref()
                    .and_then(|segments| segments.segments.get(segment))
                else {
                    return false;
                };
                let Some(range) = valid_range(&layer.list.commands, position) else {
                    return false;
                };
                segment_replacements.push((segment, range, after.commands.clone()));
            }
            let mut rect = node.layout.border_rect;
            // Erase old ink as well as painting the new outline; neither
            // extent participates in layout or scrollable overflow.
            for style in [node.style.as_ref(), change.before.as_ref()] {
                if style.outline_style != BorderStyle::None {
                    let initial = ComputedStyle::INITIAL_FONT_SIZE_PX;
                    let root_font = doc.root.style.font_size_px(initial, initial);
                    let outline = style.outline_geometry(node.layout.border_rect, crate::types::TransformCtx {
                        font_px: style.font_size_px(root_font, root_font), root_font_px: root_font,
                        viewport_w: width, viewport_h: height,
                    }).rect;
                    let left = rect.x.min(outline.x);
                    let top = rect.y.min(outline.y);
                    let right = rect.right().max(outline.right());
                    let bottom = rect.bottom().max(outline.bottom());
                    rect = Rect::new(left, top, right - left, bottom - top);
                }
            }
            if location.fixed {
                rect.x += doc.scroll_x;
                rect.y += doc.scroll_y;
            }
            damage.push(rect);
            #[cfg(test)]
            {
                recorded += after.commands.len() as u64;
            }
        }
        replacements.sort_by_key(|(range, _)| range.start);
        if replacements
            .windows(2)
            .any(|pair| pair[0].0.end > pair[1].0.start)
        {
            return false;
        }
        for (range, commands) in replacements.into_iter().rev() {
            self.cached_display_list
                .as_mut()
                .unwrap()
                .commands
                .splice(range, commands);
        }
        segment_replacements.sort_by_key(|(segment, range, _)| (*segment, range.start));
        for (segment, range, commands) in segment_replacements.into_iter().rev() {
            self.paint_segments.as_mut().unwrap().segments[segment]
                .list
                .commands
                .splice(range, commands);
        }
        self.native_control_commands = NativeControlCommandIndex::build(
            self.cached_display_list.as_ref().unwrap(),
            self.paint_segments.as_ref(),
        );
        #[cfg(test)]
        {
            self.native_control_local_records.0 += changes.len() as u64;
            self.native_control_local_records.1 += recorded;
        }
        self.cached_layout_generation = doc.layout_generation;
        self.cached_surface_layout_generation = doc.layout_generation;
        for change in changes {
            self.pending_native_controls.insert(change.node_id);
        }
        self.invalidate_paint_rects(damage);
        self.display_list_dirty = true;
        self.paint_only_display_list_dirty = true;
        true
    }

    fn patch_native_control_commands(&mut self, doc: &Document) -> bool {
        use display_list::PaintCmd;
        let regional_batch = self.native_control_damage_batch.as_ref() == Some(&self.dirty_paint_rects)
            && !self.paint_only_animation_update && !self.dynamic_bitmap_paint_pending;
        let Some(list) = self.cached_display_list.as_ref() else {
            return false;
        };
        if self.native_control_commands.unsafe_effects {
            return false;
        }
        let fixed = self.pending_native_controls.iter().any(|id| {
            self.native_control_commands
                .controls
                .get(id)
                .is_some_and(|location| location.fixed)
        });
        if fixed {
            let scale = self.cached_surface_scale * self.cached_surface_zoom;
            let Some(surface) = self.cached_content_surface.as_ref() else {
                return false;
            };
            if !self.use_tiles
                || self.pending_native_controls.iter().any(|id| {
                    !self
                        .native_control_commands
                        .controls
                        .get(id)
                        .is_some_and(|location| location.fixed && !location.segments.is_empty())
                })
                || (doc.scroll_x * scale).fract() != 0.0
                || (doc.scroll_y * scale).fract() != 0.0
                || !self.paint_segments.as_ref().is_some_and(|segments| {
                    segments.can_repaint_fixed_controls(surface.width(), surface.height(), scale)
                })
            {
                return false;
            }
        }
        let mut replacements = Vec::with_capacity(self.pending_native_controls.len());
        let mut damage = Vec::new();
        for node_id in &self.pending_native_controls {
            let Some(location) = self.native_control_commands.controls.get(node_id) else {
                return false;
            };
            let progress_geometry = location.progress_geometry.as_ref();
            if !location.eligible && progress_geometry.is_none() {
                return false;
            }
            // Validate locations without scanning either command vector. The
            // index is replaced atomically whenever its owning lists change.
            let valid = |command: Option<&PaintCmd>| {
                matches!(command,
                Some(PaintCmd::FormElement { node_id: id, rect, tag, .. })
                    if id == node_id && *rect == location.rect
                        && (progress_geometry.is_none() || tag == "progress"))
            };
            if !valid(list.commands.get(location.command)) {
                return false;
            }
            if let Some(geometry) = progress_geometry {
                if !geometry.context.matches(&list.commands)
                    || geometry.segment_contexts.len() != location.segments.len()
                { return false; }
            }
            for (ordinal, &(segment, command)) in location.segments.iter().enumerate() {
                let segment = self.paint_segments
                    .as_ref()
                    .and_then(|segments| segments.segments.get(segment));
                if !valid(segment.and_then(|segment| segment.list.commands.get(command))) {
                    return false;
                }
                if let Some(geometry) = progress_geometry {
                    if !geometry.segment_contexts[ordinal].matches(&segment.unwrap().list.commands) {
                        return false;
                    }
                }
            }
            let Some(node) = doc.get_node(*node_id) else {
                return false;
            };
            if !matches!(node.tag.as_str(), "input" | "textarea" | "select" | "progress") {
                return false;
            }
            if progress_geometry.is_some() && node.tag != "progress" { return false; }
            let cr = native_control_content_rect(node);
            if cr.w != location.rect.w || cr.h != location.rect.h {
                return false;
            }
            let sx = cr.x - location.rect.x;
            let sy = cr.y - location.rect.y;
            let mut replacement = display_list::DisplayList::new();
            display_list_builder::build_form_element(
                node,
                &mut replacement,
                sx,
                sy,
                doc.root_font_px(),
                Some(&mut self.font_system),
                &doc.root.style,
            );
            install_native_progress_samples(&mut replacement, &self.native_progress_samples);
            let [command] = replacement.commands.as_slice() else {
                return false;
            };
            if let Some(geometry) = progress_geometry {
                let Some(NativeProgressPaintDamage(bounds)) = geometry.paint_damage(
                    self.cached_surface_scale * self.cached_surface_zoom)
                else { return false; };
                damage.push(bounds);
            } else {
                let mut border = node.layout.border_rect;
                border.x -= sx;
                border.y -= sy;
                if location.fixed {
                    border.x += doc.scroll_x;
                    border.y += doc.scroll_y;
                }
                damage.push(border);
            }
            replacements.push((location, command.clone()));
        }
        // Validate first; only then update the main list and its retained layers.
        for (location, command) in replacements {
            self.cached_display_list.as_mut().unwrap().commands[location.command] = command.clone();
            for &(segment, position) in &location.segments {
                let segment = &mut self.paint_segments.as_mut().unwrap().segments[segment];
                segment.list.commands[position] = command.clone();
                if !fixed {
                    segment.fixed_surface = None;
                }
            }
        }
        let previous_damage = std::mem::take(&mut self.dirty_paint_rects);
        self.invalidate_paint_rects(damage);
        self.dirty_paint_rects.extend(previous_damage);
        self.invalidate_paint_rects(std::iter::empty());
        // Damage bookkeeping does not invalidate tiles. Capture the original
        // clean allocations before the segment tile invalidations below.
        let main_regions = if regional_batch && !fixed && self.use_tiles
            && self.paint_segments.is_none()
            && bitmap_region_replay_supported(self.cached_display_list.as_ref().unwrap()) {
            self.tile_manager.capture_bitmap_damage(&self.dirty_paint_rects)
        } else { Default::default() };
        let affected_segments: std::collections::HashSet<_> = self.pending_native_controls.iter()
            .filter_map(|id| self.native_control_commands.controls.get(id))
            .flat_map(|location| location.segments.iter().map(|(segment, _)| *segment)).collect();
        let segment_regions: Vec<_> = self.paint_segments.as_ref().map(|segments|
            segments.segments.iter().enumerate().map(|(index, segment)|
                if regional_batch && !fixed && self.use_tiles && !segment.fixed
                    && affected_segments.contains(&index)
                    && bitmap_region_replay_supported(&segment.list) {
                    segment.tiles.capture_bitmap_damage(&self.dirty_paint_rects)
                } else { Default::default() }).collect()).unwrap_or_default();
        if !fixed && let Some(segments) = &mut self.paint_segments {
            for (index, segment) in segments.segments.iter_mut().enumerate() {
                if !affected_segments.contains(&index) { continue; }
                for rect in &self.dirty_paint_rects { segment.tiles.invalidate_rect(rect); }
            }
        }
        if regional_batch && !fixed {
            self.native_control_damage_batch = Some(self.dirty_paint_rects.clone());
            self.tile_manager.publish_bitmap_damage(main_regions);
            if let Some(segments) = &mut self.paint_segments {
                for (segment, regions) in segments.segments.iter_mut().zip(segment_regions) {
                    segment.tiles.publish_bitmap_damage(regions);
                }
            }
        }
        self.display_list_dirty = false;
        self.paint_only_display_list_dirty = false;
        true
    }

    #[cfg(test)]
    pub(crate) fn dirty_paint_rect_count_for_test(&self) -> usize {
        self.dirty_paint_rects.len()
    }

    #[cfg(test)]
    pub(crate) fn paint_only_display_list_dirty_for_test(&self) -> bool {
        self.paint_only_display_list_dirty
    }

    #[cfg(test)]
    pub(crate) fn display_list_dirty_for_test(&self) -> bool {
        self.display_list_dirty
    }

    pub fn invalidate_paint_rects<I>(&mut self, rects: I) -> bool
    where
        I: IntoIterator<Item = Rect>,
    {
        self.dynamic_bitmap_damage_batch = None;
        self.native_control_damage_batch = None;
        for rect in rects {
            if rect.w > 0.0 && rect.h > 0.0 {
                self.dirty_paint_rects.push(inflate_rect(rect, 8.0));
            }
        }
        if self.dirty_paint_rects.is_empty() {
            return false;
        }
        let Some(surface) = self.cached_content_surface.as_ref() else {
            return true;
        };
        let viewport = Rect::new(
            self.cached_scroll_x,
            self.cached_scroll_y,
            surface.width() as f32 / self.cached_surface_scale.max(0.001),
            surface.height() as f32 / self.cached_surface_scale.max(0.001),
        );
        self.dirty_paint_rects =
            coalesce_dirty_rects(std::mem::take(&mut self.dirty_paint_rects), viewport);
        !self.dirty_paint_rects.is_empty()
    }

    pub(crate) fn invalidate_resource_paint_rects(&mut self, rects: &[Rect]) -> bool {
        if rects.is_empty() {
            return false;
        }
        // Resource publication changes captured pixel buffers even outside the
        // viewport. Retained tiles must not survive until a later scroll with
        // their old preview, but offscreen damage need not paint immediately.
        for rect in rects {
            let rect = inflate_rect(*rect, 8.0);
            self.tile_manager.invalidate_rect(&rect);
            if let Some(segments) = &mut self.paint_segments {
                segments.invalidate_rect(&rect);
            }
        }
        self.invalidate_paint_only_display_list();
        self.invalidate_paint_rects(rects.iter().copied())
    }

    pub(crate) fn invalidate_animation_paint_rects(
        &mut self,
        doc: &Document,
        viewport_w: f32,
        viewport_h: f32,
    ) -> bool {
        if doc.animation_overrides.is_empty() {
            return false;
        }
        let viewport = Rect::new(doc.scroll_x, doc.scroll_y, viewport_w, viewport_h);
        let rects = animation_override_rects_for_document(
            doc,
            &doc.animation_overrides,
            viewport_w,
            viewport_h,
        )
        .into_iter()
        .filter_map(|(_, rect)| rect_intersects(rect, viewport).then_some(rect))
        .collect::<Vec<_>>();
        if rects.is_empty() {
            return false;
        }
        self.invalidate_paint_rects(rects)
    }

    pub(crate) fn invalidate_sampled_animation_paint_damage(
        &mut self,
        damage: &[AnimationPaintDamage],
        doc: &Document,
        viewport_w: f32,
        viewport_h: f32,
    ) -> (bool, bool) {
        let viewport = Rect::new(doc.scroll_x, doc.scroll_y, viewport_w, viewport_h);
        let visible: Vec<_> = damage.iter()
            .filter(|damage| rect_intersects(damage.rect, viewport)).collect();
        if visible.is_empty() { return (false, false); }
        let ids = visible.iter().map(|damage| damage.owner_id).collect();
        let can_replay = visible.iter().all(|damage| damage.transform_only)
            && self.cached_display_list.as_ref().is_some_and(|list|
                display_list_has_transform_slots_for_ids(list, &ids));
        let changed = self.invalidate_paint_rects(visible.iter().map(|damage| damage.rect));
        (changed, changed && !can_replay)
    }

    pub(crate) fn invalidate_animation_paint_damage(
        &mut self,
        doc: &Document,
        viewport_w: f32,
        viewport_h: f32,
    ) -> (bool, bool) {
        if doc.animation_overrides.is_empty() { return (false, false); }
        let viewport = Rect::new(doc.scroll_x, doc.scroll_y, viewport_w, viewport_h);
        let mut all = Vec::new();
        let mut non_transform = Vec::new();
        for (id, rect) in animation_override_rects_for_document(
            doc, &doc.animation_overrides, viewport_w, viewport_h,
        ) {
            if !rect_intersects(rect, viewport) { continue; }
            all.push(rect);
            if let Some(props) = doc.animation_overrides.get(&id) {
                let transform_only = !props.is_empty() && props.iter().all(|(property, _)|
                    crate::types::animation_runtime::animation_property_is_transform(property));
                if !transform_only { non_transform.push(rect); }
            }
        }
        let non_transform_visible = !non_transform.is_empty()
            && self.invalidate_paint_rects(non_transform);
        let visible = !all.is_empty() && self.invalidate_paint_rects(all);
        (visible, non_transform_visible)
    }

    #[cfg(test)]
    pub(crate) fn invalidate_non_transform_animation_paint_rects(
        &mut self,
        doc: &Document,
        viewport_w: f32,
        viewport_h: f32,
    ) -> bool {
        if doc.animation_overrides.is_empty() {
            return false;
        }
        let viewport = Rect::new(doc.scroll_x, doc.scroll_y, viewport_w, viewport_h);
        let rects = animation_override_rects_for_document(
            doc,
            &doc.animation_overrides,
            viewport_w,
            viewport_h,
        )
        .into_iter()
        .filter_map(|(node_id, rect)| {
            let props = doc.animation_overrides.get(&node_id)?;
            let transform_only = !props.is_empty()
                && props.iter().all(|(prop, _)| {
                    crate::types::animation_runtime::animation_property_is_transform(prop)
                });
            (!transform_only && rect_intersects(rect, viewport)).then_some(rect)
        })
        .collect::<Vec<_>>();
        if rects.is_empty() {
            return false;
        }
        self.invalidate_paint_rects(rects)
    }

    fn commit_idle_layout_and_fonts(
        &mut self,
        doc: &mut Document,
        viewport_w: f32,
        viewport_h: f32,
        now: std::time::Instant,
        layout_requested: bool,
        allow_font_poll: bool,
    ) -> (bool, bool) {
        let font_batch_due = layout_requested
            || doc.style_dirty
            || doc.hover_changed
            || self.last_resource_relayout.is_none_or(|last| {
                now.saturating_duration_since(last) >= std::time::Duration::from_millis(32)
            });
        let mut fonts_changed = self.system_font_reflow_pending;
        if allow_font_poll && font_batch_due {
            fonts_changed |= self.refresh_system_fonts();
            fonts_changed |= self
                .layout_engine()
                .poll_pending_fonts_budgeted(8, std::time::Duration::from_millis(8));
        }
        if fonts_changed {
            crate::frame::mark_font_layout_dirty(&mut doc.root);
        }
        if !layout_requested && !fonts_changed {
            return (false, false);
        }

        let consumes_resource_batch = self.pending_resource_relayout || fonts_changed;
        self.invalidate_display_list();
        let engine = self.layout_engine();
        engine.viewport_h = viewport_h;
        if fonts_changed && !layout_requested && !doc.style_dirty && !doc.hover_changed {
            engine.layout_no_cascade(doc, viewport_w);
        } else {
            engine.layout(doc, viewport_w);
        }
        self.system_font_reflow_pending = false;
        if consumes_resource_batch {
            self.pending_resource_relayout = false;
            self.last_resource_relayout = Some(std::time::Instant::now());
        }
        (true, fonts_changed)
    }

    fn tick_idle_media(&mut self, doc: &mut Document, now: std::time::Instant,
        width: f32, height: f32) -> (bool, bool) {
        let controls = doc.media_states.keys().filter_map(|&id| {
            let node = doc.find_webcore(id)?;
            node.attributes.contains_key("controls").then_some((id, (
                node.media_current_time.to_bits(), node.media_duration.map(f32::to_bits),
                node.media_paused, node.media_ended, node.media_seeking, node.media_muted,
            )))
        }).collect::<Vec<_>>();
        let (running, presented, pixels, complete) =
            doc.tick_media_with_external_clocks_and_pixels(now, &[]);
        let changed_controls = controls.into_iter().filter_map(|(id, before)| {
            let node = doc.find_webcore(id)?;
            let after = (node.media_current_time.to_bits(), node.media_duration.map(f32::to_bits),
                node.media_paused, node.media_ended, node.media_seeking, node.media_muted);
            (before != after).then_some(id)
        }).collect::<Vec<_>>();
        if presented.is_empty() && changed_controls.is_empty() { return (running, false); }
        if complete && !pixels.is_empty() && changed_controls.is_empty()
            && self.patch_dynamic_bitmap_pixels(doc, &pixels, self.scale, width, height) {
            return (running, self.dynamic_bitmap_paint_visible());
        }
        let rects = presented.into_iter().filter(|&id|
            doc.find_webcore(id).is_some_and(|node| !node.external_video_overlay))
            .chain(changed_controls).filter_map(|id|
                doc.find_webcore(id).map(|node| node.layout.border_rect)).collect::<Vec<_>>();
        if rects.is_empty() { return (running, false); }
        if self.cached_display_list.is_none() || self.native_control_commands.unsafe_effects
            || self.cached_display_list.as_ref().is_some_and(|list|
                !bitmap_region_replay_supported(list) || list.commands.iter().any(|command|
                    matches!(command, display_list::PaintCmd::PushTransform { .. }
                        | display_list::PaintCmd::BeginFixedPosition)))
            || doc.style_dirty || doc.has_dirty_layout() {
            self.invalidate_display_list();
            return (running, true);
        }
        // Retain updated offscreen payloads for scroll entry without painting the
        // viewport merely because the playback clock is running.
        let visible = self.invalidate_resource_paint_rects(&rects);
        (running, visible)
    }

    /// Run browser-owned idle work for a document and configure the next event
    /// loop wakeup. Browser shells should call this from `about_to_wait` instead
    /// of scheduling individual engine features themselves.
    pub fn drive_document_idle(
        &mut self,
        event_loop: &ActiveEventLoop,
        doc: Option<&mut Document>,
        viewport_w: f32,
        viewport_h: f32,
    ) -> bool {
        let Some(doc) = doc else {
            event_loop.set_control_flow(ControlFlow::Wait);
            return false;
        };

        let scroll_update = doc.tick_smooth_scrolls(std::time::Instant::now());
        doc.run_scroll_steps();
        if scroll_update.element_changed {
            self.invalidate_scroll_display_list();
        }

        let trace_idle = std::env::var_os("WEBCORE_TRACE_IDLE").is_some();
        let mut trace_reasons: Vec<&'static str> = Vec::new();
        let mut needs_redraw = scroll_update.element_changed || scroll_update.viewport_changed
            || doc.validation_report_update_pending();
        let mut needs_relayout = false;
        let now = std::time::Instant::now();
        if doc.style_dirty { self.native_progress_clock.invalidate(); }
        let mut resource_requested_relayout = false;
        let scroll_changed = (doc.scroll_x - self.last_idle_scroll_x).abs() >= 0.5
            || (doc.scroll_y - self.last_idle_scroll_y).abs() >= 0.5;
        let editor_overlay_active =
            doc.editor.has_focus && (doc.editor.caret_box.is_some() || doc.editor.has_selection());

        if editor_overlay_active && doc.editor.blink_update() {
            needs_redraw = true;
            if trace_idle {
                trace_reasons.push("editor-blink");
            }
        }
        if scroll_changed {
            needs_redraw = true;
            if trace_idle {
                trace_reasons.push("scroll-priority");
            }
        } else {
            if doc.poll_pending_stylesheets_budgeted(32, std::time::Duration::from_millis(6)) {
                self.layout_engine().invalidate_cascade();
                resource_requested_relayout = true;
                if trace_idle {
                    trace_reasons.push("stylesheet");
                }
            }
            let image_poll =
                doc.poll_pending_images_budgeted(32, std::time::Duration::from_millis(8));
            if image_poll.loaded_any {
                resource_requested_relayout |= image_poll.needs_relayout;
                let mut visible_image_damage = false;
                if image_poll.needs_relayout {
                    // Intrinsic size changes are folded into the coalesced
                    // resource relayout below. Do not throw away the display
                    // list here for every arriving image.
                } else {
                    let paint_band = retained_paint_band_for_doc(doc, viewport_w, viewport_h);
                    let visible_rects = image_poll
                        .paint_rects
                        .iter()
                        .copied()
                        .filter(|rect| rect_intersects(*rect, paint_band))
                        .collect::<Vec<_>>();
                    visible_image_damage = self.invalidate_paint_rects(visible_rects);
                }
                needs_redraw |= visible_image_damage;
                if trace_idle {
                    trace_reasons.push(if image_poll.needs_relayout {
                        "image-layout"
                    } else {
                        "image-paint"
                    });
                }
            }
        }
        if resource_requested_relayout {
            self.pending_resource_relayout = true;
        }
        let pending_resources = doc.pending_images.is_some()
            || doc.pending_stylesheets.is_some()
            || self.layout_engine().has_pending_fonts();
        if self.pending_resource_relayout {
            let elapsed = self
                .last_resource_relayout
                .map(|last| now.saturating_duration_since(last))
                .unwrap_or(std::time::Duration::from_millis(100));
            if !scroll_changed
                && (!pending_resources || elapsed >= std::time::Duration::from_millis(32))
            {
                needs_relayout = true;
                if trace_idle {
                    trace_reasons.push("resource-layout");
                }
            }
        }
        if !doc.needs_animation_frame {
            self.next_idle_animation_sample = None;
        }
        if doc.needs_animation_frame && !needs_relayout && !scroll_changed
            && idle_animation_sample_due(&mut self.next_idle_animation_sample, now)
        {
            let previous_rects = animation_override_rects_for_document(
                doc,
                &doc.animation_overrides,
                viewport_w,
                viewport_h,
            );
            let sample = doc.tick_animations_with_changed_owners(now);
            let overrides_changed = sample.changed;
            let animation_damage = sampled_animation_paint_damage(
                doc, previous_rects, &sample, viewport_w, viewport_h);
            let css_animations_running = doc.needs_animation_frame;
            let (svg_animations_running, svg_damage) =
                crate::svg::animation::tick_svg_animations_with_damage(&mut doc.root, now);
            if !svg_damage.is_empty() && self.invalidate_paint_rects(svg_damage) {
                self.invalidate_paint_only_display_list();
                needs_redraw = true;
            }
            let (media_running, media_visible) = self.tick_idle_media(doc, now, viewport_w, viewport_h);
            if svg_animations_running {
                doc.needs_animation_frame = true;
            }
            needs_redraw |= media_visible;
            let layout_values =
                crate::types::animation_runtime::layout_animation_values(&doc.animation_overrides, doc);
            let animation_needs_layout = layout_values != self.last_animation_layout_values;
            self.last_animation_layout_values = layout_values;
            if animation_needs_layout {
                self.invalidate_display_list();
                needs_redraw = true;
                if trace_idle {
                    trace_reasons.push("css-animation-layout");
                }
            } else if overrides_changed {
                let (visible, needs_record) = self.invalidate_sampled_animation_paint_damage(
                    &animation_damage, doc, viewport_w, viewport_h);
                if needs_record {
                    self.invalidate_animation_paint_only_display_list();
                }
                needs_redraw |= visible;
                if trace_idle {
                    trace_reasons.push("css-animation-paint");
                }
            }
            if animation_needs_layout {
                needs_relayout = true;
                self.invalidate_display_list();
            }
            doc.needs_animation_frame =
                css_animations_running || svg_animations_running || media_running;
        } else if doc.needs_animation_frame && needs_relayout {
            self.invalidate_display_list();
            if trace_idle {
                trace_reasons.push("animation-deferred");
            }
        }
        if !scroll_changed && doc.hover_changed {
            let hover_needs_style = crate::css::hover_change_requires_style(
                &doc.root,
                &doc.stylesheet,
                doc.prev_hovered_box,
                doc.hovered_box,
                &doc.hover_sensitive_nodes,
            );
            if hover_needs_style {
                needs_relayout = true;
                self.invalidate_display_list();
                if trace_idle {
                    trace_reasons.push("hover");
                }
            } else {
                doc.hover_changed = false;
                doc.prev_hovered_box = doc.hovered_box;
            }
        }
        if !needs_relayout && !scroll_changed && (doc.style_dirty || doc.has_dirty_layout()) {
            needs_relayout = true;
            self.invalidate_display_list();
            if trace_idle {
                trace_reasons.push("dom-mutation");
            }
        }
        let (layout_committed, fonts_changed) = self.commit_idle_layout_and_fonts(
            doc,
            viewport_w,
            viewport_h,
            now,
            needs_relayout,
            !scroll_changed,
        );
        if fonts_changed && trace_idle {
            trace_reasons.push("font");
        }
        if layout_committed {
            needs_redraw = true;
            if trace_idle {
                trace_reasons.push("layout");
            }
        }
        if !scroll_changed {
            let image_tick =
                doc.tick_animated_images_in_viewport_detailed(now, doc.scroll_y, viewport_h);
            if image_tick.changed_any {
                // Image commands carry the decoded pixel buffer captured when
                // the display list was built. Animated image ticks replace the
                // node's current frame buffer, so the visible viewport paint
                // list has to be rebuilt even when geometry is unchanged. Keep
                // the stable page surface and limit damage to the image boxes
                // when the ticker reported them.
                if image_tick.paint_rects.is_empty() {
                    self.invalidate_display_list();
                } else {
                    self.invalidate_paint_only_display_list();
                    let _ = self.invalidate_paint_rects(image_tick.paint_rects);
                }
                needs_redraw = true;
                if trace_idle {
                    trace_reasons.push("animated-image");
                }
            }
        }

        needs_redraw |= self.sample_native_progress_at(doc, now, viewport_w, viewport_h);
        let next_native_progress_deadline = self.native_progress_clock.deadline();
        let next_animated_image_deadline =
            doc.next_visible_animated_image_deadline(now, doc.scroll_y, viewport_h);
        doc.needs_animation_frame |= !doc.smooth_scrolls.is_empty();
        let has_visible_animated_images = next_animated_image_deadline.is_some();
        let has_timed_work = editor_overlay_active
            || next_native_progress_deadline.is_some()
            || doc.has_pending_scroll_events()
            || doc.needs_animation_frame
            || has_visible_animated_images
            || doc.pending_images.is_some()
            || doc.pending_stylesheets.is_some()
            || self.layout_engine().has_pending_fonts()
            || self.pending_resource_relayout;

        if has_timed_work {
            if doc.needs_animation_frame || doc.has_pending_scroll_events() {
                // CSS/SVG animations need a browser frame clock while active,
                // not an unbounded spin loop. Schedule the next sample at
                // roughly 60Hz; the host only wakes us, webcore owns the timer.
                event_loop.set_control_flow(ControlFlow::WaitUntil(
                    self.next_idle_animation_sample.filter(|deadline| *deadline > now)
                        .unwrap_or(now + crate::scheduling::ANIMATION_FRAME_INTERVAL),
                ));
            } else {
                let resource_work_pending = doc.pending_images.is_some()
                    || doc.pending_stylesheets.is_some()
                    || self.layout_engine().has_pending_fonts()
                    || self.pending_resource_relayout;
                let mut deadline = if doc.needs_animation_frame || resource_work_pending {
                    now + std::time::Duration::from_millis(16)
                } else {
                    now + std::time::Duration::from_millis(250)
                };
                if let Some(image_deadline) = next_animated_image_deadline {
                    deadline = deadline.min(image_deadline.max(now));
                }
                if let Some(progress_deadline) = next_native_progress_deadline {
                    deadline = deadline.min(progress_deadline.max(now));
                }
                if self.pending_resource_relayout {
                    deadline = deadline.min(now + std::time::Duration::from_millis(50));
                }
                if editor_overlay_active {
                    deadline = deadline.min(doc.editor.next_blink_deadline());
                }
                event_loop.set_control_flow(ControlFlow::WaitUntil(deadline));
            }
        } else {
            event_loop.set_control_flow(ControlFlow::Wait);
        }

        if trace_idle && (!trace_reasons.is_empty() || has_timed_work) {
            eprintln!(
                "[webcore idle] redraw={} timed={} reasons={} pending_images={} pending_css={} pending_fonts={} anim_frame={}",
                needs_redraw,
                has_timed_work,
                if trace_reasons.is_empty() {
                    "none".to_string()
                } else {
                    trace_reasons.join(",")
                },
                doc.pending_images.is_some(),
                doc.pending_stylesheets.is_some(),
                self.layout_engine().has_pending_fonts(),
                doc.needs_animation_frame,
            );
        }

        self.last_idle_scroll_x = doc.scroll_x;
        self.last_idle_scroll_y = doc.scroll_y;
        needs_redraw
    }

    #[cfg(test)]
    pub(crate) fn display_list_cache_state(&self) -> Option<(u64, usize, usize, bool)> {
        self.cached_display_list.as_ref().map(|list| {
            (
                self.cached_layout_generation,
                list.commands.len(),
                list.fixed_commands.len(),
                self.display_list_dirty,
            )
        })
    }

    #[cfg(test)]
    pub(crate) fn has_cached_content_surface(&self) -> bool {
        self.cached_content_surface.is_some()
    }

    pub(crate) fn memory_stats(&self) -> RendererMemoryStats {
        let cached_content_surface_bytes = self
            .cached_content_surface
            .as_ref()
            .map(|surface| surface.data().len())
            .unwrap_or(0)
            + self
                .retained_scroll
                .as_ref()
                .map(|cache| cache.memory_bytes())
                .unwrap_or(0);
        let cached_surface_bytes = self.cached_surface_bytes();
        let mut tile_surface_bytes: usize = self
            .tile_manager
            .tiles
            .values()
            .map(|tile| tile.pixmap.data().len())
            .sum();
        let mut tile_count = self.tile_manager.tiles.len();
        if let Some(segments) = &self.paint_segments {
            for segment in &segments.segments {
                tile_count += segment.tiles.tiles.len();
                tile_surface_bytes += segment
                    .tiles
                    .tiles
                    .values()
                    .map(|tile| tile.pixmap.data().len())
                    .sum::<usize>();
            }
        }
        let display_list = self
            .cached_display_list
            .as_ref()
            .map(|list| list.memory_estimate())
            .unwrap_or_default();
        RendererMemoryStats {
            cached_content_surface_bytes,
            cached_surface_bytes,
            tile_surface_bytes,
            tile_count,
            display_list_commands: display_list.commands,
            display_list_estimated_bytes: display_list.total_bytes(),
            display_list_inline_bytes: display_list.inline_command_bytes,
            display_list_heap_bytes: display_list.heap_bytes,
            display_list_text_bytes: display_list.text_bytes,
            display_list_image_bytes: display_list.image_bytes,
            display_list_vector_bytes: display_list.vector_bytes,
        }
    }

    pub(crate) fn cached_surface_bytes(&self) -> usize {
        self
            .paint_segments
            .as_ref()
            .map(|segments| {
                segments
                    .segments
                    .iter()
                    .filter_map(|segment| segment.fixed_surface.as_ref())
                    .map(|surface| surface.image.data().len())
                    .sum()
            })
            .unwrap_or(0)
            + self
                .retained_isolated_picture
                .as_ref()
                .map_or(0, compositor::RetainedIsolatedPicture::memory_bytes)
            + self.retained_group_rasters.lock().map_or(0, |cache|
                cache.memory_bytes_excluding(self.retained_isolated_picture.as_ref()))
    }

    pub fn handle_window_event(
        &mut self,
        event: &WindowEvent,
        mut doc: Option<&mut crate::types::Document>,
    ) -> bool {
        match event {
            WindowEvent::Focused(false) => {
                self.reset_input_state();
                doc.as_deref_mut()
                    .is_some_and(|doc| doc.cancel_pending_input())
            }
            WindowEvent::ModifiersChanged(mods) => {
                self.ctrl_held = mods.state().control_key();
                self.shift_held = mods.state().shift_key();
                false
            }
            WindowEvent::PinchGesture { delta, .. } => {
                self.zoom = (self.zoom * (1.0 + *delta as f32)).clamp(0.1, 8.0);
                true
            }
            WindowEvent::PanGesture { delta, .. } => {
                if let Some(doc) = doc {
                    let zoom = self.zoom;
                    doc.scroll_x = (doc.scroll_x - delta.x / zoom).max(0.0);
                    doc.scroll_y = (doc.scroll_y - delta.y / zoom).max(0.0);
                }
                true
            }
            WindowEvent::Touch(winit::event::Touch {
                phase,
                location,
                id,
                ..
            }) => match phase {
                TouchPhase::Started => {
                    self.touches.insert(*id, (location.x, location.y));
                    if self.touches.len() < 2 {
                        self.pinch_dist = None;
                        self.touch_centroid = None;
                    }
                    false
                }
                TouchPhase::Moved => {
                    self.touches.insert(*id, (location.x, location.y));
                    if self.touches.len() == 2 {
                        let pts: Vec<(f64, f64)> = self.touches.values().copied().collect();
                        let cx = ((pts[0].0 + pts[1].0) / 2.0) as f32;
                        let cy = ((pts[0].1 + pts[1].1) / 2.0) as f32;
                        let dx = pts[0].0 - pts[1].0;
                        let dy = pts[0].1 - pts[1].1;
                        let new_dist = ((dx * dx + dy * dy) as f32).sqrt();
                        if let Some(prev_dist) = self.pinch_dist {
                            if prev_dist > 1.0 {
                                self.zoom = (self.zoom * new_dist / prev_dist).clamp(0.1, 8.0);
                            }
                        }
                        if let (Some((px, py)), Some(doc)) =
                            (self.touch_centroid, doc.as_deref_mut())
                        {
                            let sc = self.scale.max(1.0);
                            let zoom = self.zoom;
                            doc.scroll_x = (doc.scroll_x - (cx - px) / sc / zoom).max(0.0);
                            doc.scroll_y -= (cy - py) / sc / zoom;
                        }
                        self.pinch_dist = Some(new_dist);
                        self.touch_centroid = Some((cx, cy));
                        true
                    } else {
                        false
                    }
                }
                TouchPhase::Ended | TouchPhase::Cancelled => {
                    self.touches.remove(id);
                    if self.touches.len() < 2 {
                        self.pinch_dist = None;
                        self.touch_centroid = None;
                    }
                    false
                }
            },
            WindowEvent::MouseWheel { delta, .. } if self.ctrl_held => {
                let dy = match delta {
                    winit::event::MouseScrollDelta::LineDelta(_, y) => *y,
                    winit::event::MouseScrollDelta::PixelDelta(p) => p.y as f32 / 20.0,
                };
                self.zoom = (self.zoom * 1.1f32.powf(dy)).clamp(0.1, 8.0);
                true
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let sc = self.scale.max(1.0);
                let (dx, dy) = match delta {
                    winit::event::MouseScrollDelta::LineDelta(x, y) => (*x * 20.0, -*y * 20.0),
                    winit::event::MouseScrollDelta::PixelDelta(p) => {
                        (p.x as f32 / sc, -(p.y as f32 / sc))
                    }
                };
                if let Some(doc) = doc {
                    let client_x = self.cursor_physical.0 / sc;
                    let client_y = self.cursor_physical.1 / sc;
                    let doc_pt = (
                        client_x / self.zoom + doc.scroll_x,
                        client_y / self.zoom + doc.scroll_y,
                    );
                    let mut evt = crate::dom::HtmlEvent::new(crate::dom::HtmlEventType::Wheel);
                    evt.client_pos = (client_x, client_y);
                    evt.doc_pos = doc_pt;
                    evt.delta_x = dx;
                    evt.delta_y = dy;
                    let hit_id = crate::layout::hit_test::point_to_hit_scrolled(
                        &doc.root,
                        doc_pt,
                        (doc.scroll_x, doc.scroll_y),
                        0,
                    )
                    .map(|h| h.node_id)
                    .unwrap_or(0);
                    evt.target = hit_id;
                    doc.dispatch_input_event(evt);
                    return doc.process_wheel_event_xy(doc_pt, -dx, -dy);
                }
                false
            }
            WindowEvent::KeyboardInput { event, .. }
                if self.ctrl_held && event.state == winit::event::ElementState::Pressed =>
            {
                match &event.logical_key {
                    Key::Character(s) if s == "=" || s == "+" => {
                        self.zoom = (self.zoom * 1.2).clamp(0.1, 8.0);
                        true
                    }
                    Key::Character(s) if s == "-" => {
                        self.zoom = (self.zoom / 1.2).clamp(0.1, 8.0);
                        true
                    }
                    Key::Character(s) if s == "0" => {
                        self.zoom = 1.0;
                        true
                    }
                    _ => false,
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor_physical = (position.x as f32, position.y as f32);
                if let Some(doc) = doc {
                    let sc = self.scale.max(1.0);
                    let zoom = self.zoom;
                    let sx = self.cursor_physical.0 / sc;
                    let sy = (self.cursor_physical.1 / sc) - self.content_offset_y;
                    if sy < 0.0 {
                        return false;
                    }
                    let pt = (sx / zoom + doc.scroll_x, sy / zoom + doc.scroll_y);
                    return doc.process_pointer_motion(pt);
                }
                false
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let bt = match button {
                    winit::event::MouseButton::Left => 0u8,
                    winit::event::MouseButton::Middle => 1,
                    winit::event::MouseButton::Right => 2,
                    _ => 0,
                };
                if let Some(doc) = doc {
                    let sc = self.scale.max(1.0);
                    let zoom = self.zoom;
                    let sx = self.cursor_physical.0 / sc;
                    let sy = (self.cursor_physical.1 / sc) - self.content_offset_y;
                    if sy < 0.0 {
                        return false;
                    }
                    let pt = (sx / zoom + doc.scroll_x, sy / zoom + doc.scroll_y);
                    let (mouse_type, ptr_type) = if *state == winit::event::ElementState::Pressed {
                        (
                            crate::dom::HtmlEventType::MouseDown,
                            crate::dom::HtmlEventType::PointerDown,
                        )
                    } else {
                        (
                            crate::dom::HtmlEventType::MouseUp,
                            crate::dom::HtmlEventType::PointerUp,
                        )
                    };
                    let mut redraw = doc.process_mouse_event(mouse_type, pt, bt);
                    redraw |= doc.process_mouse_event(ptr_type, pt, bt);
                    if bt == 2 && *state == winit::event::ElementState::Released {
                        redraw |=
                            doc.process_mouse_event(crate::dom::HtmlEventType::ContextMenu, pt, bt);
                    }
                    return redraw;
                }
                false
            }
            WindowEvent::Resized(size) => {
                if let Some(doc) = doc {
                    let mut evt = crate::dom::HtmlEvent::new(crate::dom::HtmlEventType::Resize);
                    evt.client_pos = (size.width as f32, size.height as f32);
                    doc.dispatch_input_event(evt);
                }
                false
            }
            WindowEvent::KeyboardInput { event, .. }
                if event.state == winit::event::ElementState::Pressed =>
            {
                if let Key::Named(winit::keyboard::NamedKey::Tab) = &event.logical_key {
                    if let Some(doc) = doc {
                        return if self.shift_held {
                            doc.focus_prev()
                        } else {
                            doc.focus_next()
                        };
                    }
                }
                if let Some(doc) = doc {
                    let ch = match &event.logical_key {
                        Key::Character(s) => s.chars().next(),
                        Key::Named(winit::keyboard::NamedKey::Space) => Some(' '),
                        _ => None,
                    };
                    let kc = match &event.logical_key {
                        Key::Named(winit::keyboard::NamedKey::Backspace) => 8u32,
                        Key::Named(winit::keyboard::NamedKey::Delete) => 46,
                        Key::Named(winit::keyboard::NamedKey::Enter) => 13,
                        Key::Named(winit::keyboard::NamedKey::ArrowLeft) => 37,
                        Key::Named(winit::keyboard::NamedKey::ArrowRight) => 39,
                        Key::Named(winit::keyboard::NamedKey::Home) => 36,
                        Key::Named(winit::keyboard::NamedKey::End) => 35,
                        Key::Named(winit::keyboard::NamedKey::Space) => 32,
                        Key::Character(_) => 0,
                        _ => 0,
                    };
                    if kc != 0 || ch.is_some() {
                        let effective_kc = if kc != 0 {
                            kc
                        } else {
                            ch.unwrap_or(' ') as u32
                        };
                        if doc.process_key_event(
                            crate::dom::HtmlEventType::KeyDown,
                            effective_kc,
                            ch,
                            self.ctrl_held,
                            self.shift_held,
                            false,
                            false,
                        ) {
                            return true;
                        }
                    }
                }
                false
            }
            _ => false,
        }
    }

    pub fn is_shift_held(&self) -> bool {
        self.shift_held
    }

    pub(crate) fn reset_input_state(&mut self) {
        self.ctrl_held = false;
        self.shift_held = false;
        self.touches.clear();
        self.pinch_dist = None;
        self.touch_centroid = None;
    }

    pub(crate) fn place_native_control_caret(
        &mut self,
        doc: &mut Document,
        point: (f32, f32),
        anchor: Option<usize>,
    ) -> bool {
        self.native_vertical_goal = None;
        let id = doc.focused_box;
        let Some(node) = doc.get_node(id) else {
            return false;
        };
        if (node.tag != "textarea" && (node.tag != "input" || !crate::types::is_text_input(node)))
            || doc.is_actually_disabled(id)
        {
            return false;
        }
        let rect = native_control_text_rect(node);
        let point = (point.0 + doc.scroll_x, point.1 + doc.scroll_y);
        if anchor.is_none() && !rect.contains(point.0, point.1) {
            return false;
        }
        let initial = ComputedStyle::INITIAL_FONT_SIZE_PX;
        let root_font = doc.root.style.font_size_px(initial, initial);
        let control_metrics = self.layout_engine().control_font_metrics(&node.style);
        let typography = display_list_builder::native_control_typography(
            node,
            &node.style,
            root_font,
            root_font,
            rect.w,
            &control_metrics,
        );
        let raw = crate::types::input_value(node);
        let password = node
            .attributes
            .get("type")
            .is_some_and(|value| value.eq_ignore_ascii_case("password"));
        let display = |value: &str| {
            if password {
                value.chars().map(|_| '\u{2022}').collect::<String>()
            } else {
                display_list_builder::apply_text_transform(value, typography.text_transform)
            }
        };
        let text = display(&raw);
        let scale = self.scale.max(f32::EPSILON);
        let width = if typography.layout.is_some() {
            0.0
        } else {
            crate::layout::inline_layout::measure_text_width_fs_attrs_features(
                &mut self.font_system,
                &text,
                typography.font_size,
                cosmic_text::Weight(typography.font_weight),
                match typography.font_style {
                    1 => cosmic_text::Style::Italic,
                    2 => cosmic_text::Style::Oblique,
                    _ => cosmic_text::Style::Normal,
                },
                scale,
                &typography.font_family,
                crate::layout::inline_layout::stretch_from_percent(typography.font_stretch),
                typography.font_features.as_deref(),
            ) + typography.letter_spacing * text.chars().count().saturating_sub(1) as f32
                + typography.word_spacing * text.chars().filter(|ch| *ch == ' ').count() as f32
        };
        let rtl = node.style.direction == Direction::RTL;
        let alignment = match node.style.text_align {
            TextAlign::Center => 0.5,
            TextAlign::Right => 1.0,
            TextAlign::Start if rtl => 1.0,
            TextAlign::End if !rtl => 1.0,
            _ => 0.0,
        };
        let indent = display_list_builder::native_control_text_indent(node, typography.font_size,
            root_font, rect.w, &control_metrics);
        let origin_x = rect.x
            + if typography.layout.is_some() {
                0.0
            } else {
                (rect.w - width).max(0.0) * alignment
            }
            + indent * if rtl { -1.0 } else { 1.0 };
        let line_height = typography.used_line_height(
            &mut self.font_system,
            node.tag == "input"
                && crate::types::input_uses_minimum_normal_line_height(
                    node.attributes.get("type").map_or("text", String::as_str),
                ),
        );
        let origin_y = rect.y
            + if node.tag == "textarea" {
                0.0
            } else {
                (rect.h - line_height) / 2.0
            };
        let Some(display_index) = display_list_replay::painted_control_hit(
            &mut self.font_system,
            &text,
            &typography,
            line_height,
            scale,
            (
                point.0 - origin_x + node.layout.scroll_left,
                point.1 - origin_y + node.layout.scroll_top,
            ),
        ) else {
            return false;
        };
        // CSS text transforms can expand a character, while the value stays unchanged.
        let cursor = if password || typography.text_transform == TextTransform::None {
            display_index.min(raw.chars().count())
        } else {
            let boundaries: Vec<_> = std::iter::once(0)
                .chain(raw.char_indices().map(|(at, ch)| at + ch.len_utf8()))
                .collect();
            boundaries
                .partition_point(|&at| display(&raw[..at]).chars().count() < display_index)
                .min(boundaries.len().saturating_sub(1))
        };
        let Some(node) = doc.get_box_by_id_mut(id) else {
            return false;
        };
        node.input_cursor = cursor;
        node.input_sel_anchor = anchor.unwrap_or(cursor).min(raw.chars().count());
        node.input_sel_direction = if node.input_cursor < node.input_sel_anchor {
            SelectionDirection::Backward
        } else if node.input_cursor > node.input_sel_anchor {
            SelectionDirection::Forward
        } else {
            SelectionDirection::None
        };
        doc.editor.caret_visible = true;
        doc.editor.last_blink = std::time::Instant::now();
        true
    }

    pub(crate) fn move_native_control_vertically(
        &mut self,
        node: &mut WebCore,
        root_font: f32,
        key_code: u32,
        shift: bool,
    ) -> bool {
        let typography = display_list_builder::native_control_typography(
            node,
            &node.style,
            root_font,
            root_font,
            native_control_text_rect(node).w,
            &self.layout_engine().control_font_metrics(&node.style),
        );
        let value = crate::types::input_value(node);
        let display = |text: &str| {
            display_list_builder::apply_text_transform(text, typography.text_transform)
        };
        let text = display(&value);
        let cursor = display(&value.chars().take(node.input_cursor).collect::<String>())
            .chars()
            .count();
        let previous = self
            .native_vertical_goal
            .filter(|(id, _, _, _)| *id == node.node_id)
            .map(|(_, cursor, key, goal)| (cursor, key, goal));
        let line_height = typography.used_line_height(&mut self.font_system, false);
        let Some((next, key, goal)) = display_list_replay::painted_control_vertical_motion(
            &mut self.font_system,
            &text,
            cursor,
            &typography,
            line_height,
            self.scale.max(f32::EPSILON),
            key_code == 40,
            previous,
        ) else {
            return false;
        };
        node.input_cursor = if typography.text_transform == TextTransform::None {
            next
        } else {
            let boundaries: Vec<_> = std::iter::once(0)
                .chain(value.char_indices().map(|(at, ch)| at + ch.len_utf8()))
                .collect();
            boundaries
                .partition_point(|&at| display(&value[..at]).chars().count() < next)
                .min(boundaries.len().saturating_sub(1))
        };
        if !shift {
            node.input_sel_anchor = node.input_cursor;
        }
        node.input_sel_direction = if node.input_cursor < node.input_sel_anchor {
            SelectionDirection::Backward
        } else if node.input_cursor > node.input_sel_anchor {
            SelectionDirection::Forward
        } else {
            SelectionDirection::None
        };
        self.native_vertical_goal = Some((node.node_id, next, key, goal));
        true
    }

    pub(crate) fn reset_native_vertical_goal(&mut self) {
        self.native_vertical_goal = None;
    }

    pub(crate) fn reveal_native_control_caret(&mut self, doc: &mut Document) -> bool {
        let id = doc.focused_box;
        self.refresh_native_textarea_metrics(doc, id);
        let Some(node) = doc.get_node(id) else {
            return false;
        };
        if !crate::types::is_text_input(node) || doc.is_actually_disabled(id) {
            return false;
        }
        let initial = ComputedStyle::INITIAL_FONT_SIZE_PX;
        let root_font = doc.root.style.font_size_px(initial, initial);
        let typography = display_list_builder::native_control_typography(
            node,
            &node.style,
            root_font,
            root_font,
            native_control_text_rect(node).w,
            &self.layout_engine().control_font_metrics(&node.style),
        );
        let value = crate::types::input_value(node);
        let password = node.tag == "input"
            && node
                .attributes
                .get("type")
                .is_some_and(|value| value.eq_ignore_ascii_case("password"));
        let text = if password {
            value.chars().map(|_| '\u{2022}').collect()
        } else {
            display_list_builder::apply_text_transform(&value, typography.text_transform)
        };
        let prefix: String = value.chars().take(node.input_cursor).collect();
        let cursor = if password {
            prefix.chars().count()
        } else {
            display_list_builder::apply_text_transform(&prefix, typography.text_transform)
                .chars()
                .count()
        };
        let line_height = typography.used_line_height(
            &mut self.font_system,
            node.tag == "input"
                && crate::types::input_uses_minimum_normal_line_height(
                    node.attributes.get("type").map_or("text", String::as_str),
                ),
        );
        let scale = self.scale.max(f32::EPSILON);
        let Some((x, y)) = display_list_replay::painted_control_cursor(
            &mut self.font_system,
            &text,
            cursor,
            &typography,
            line_height,
            scale,
        ) else {
            return false;
        };
        if node.tag == "input" {
            let width = native_control_text_rect(node).w;
            let old = node.layout.scroll_left;
            // Reveal the entire painted caret, not just its insertion coordinate.
            let caret_width = NATIVE_CONTROL_CARET_WIDTH_PX;
            let next = if x < old {
                x
            } else if x + caret_width > old + width {
                x + caret_width - width
            } else {
                old
            }
            .max(0.0);
            if (next - old).abs() < f32::EPSILON {
                return false;
            }
            doc.get_box_by_id_mut(id).unwrap().layout.scroll_left = next;
            doc.note_scroll_action(id);
            doc.queue_scroll_event(id);
            return true;
        }
        let width = native_control_text_rect(node).w;
        let old_left = node.layout.scroll_left;
        let next_left = if x < old_left {
            x
        } else if x + NATIVE_CONTROL_CARET_WIDTH_PX > old_left + width {
            x + NATIVE_CONTROL_CARET_WIDTH_PX - width
        } else {
            old_left
        }
        .clamp(0.0, (node.layout.scroll_width - width).max(0.0));
        let height = node.layout.content_rect.h;
        let old = node.layout.scroll_top;
        let next = if y < old {
            y
        } else if y + line_height > old + height {
            y + line_height - height
        } else {
            old
        };
        let next = next.clamp(0.0, (node.layout.scroll_height - height).max(0.0));
        if (next - old).abs() < f32::EPSILON && (next_left - old_left).abs() < f32::EPSILON {
            return false;
        }
        let node = doc.get_box_by_id_mut(id).unwrap();
        node.layout.scroll_top = next;
        node.layout.scroll_left = next_left;
        let scrollbar_damage = (node.style.scrollbar_width_px() > 0.0
            && (matches!(node.style.overflow_x, Overflow::Auto | Overflow::Scroll)
                || matches!(node.style.overflow_y, Overflow::Auto | Overflow::Scroll)))
        .then_some(node.layout.border_rect);
        doc.note_scroll_action(id);
        doc.queue_scroll_event(id);
        if let Some(rect) = scrollbar_damage {
            self.invalidate_paint_only_display_list();
            self.invalidate_paint_rects([rect]);
        }
        true
    }

    fn refresh_native_textarea_metrics(&mut self, doc: &mut Document, id: u32) {
        if doc.style_dirty || doc.has_dirty_layout() {
            return;
        }
        let Some(node) = doc.get_node(id) else {
            return;
        };
        if node.tag != "textarea"
            || node.style.field_sizing.eq_ignore_ascii_case("content")
            || node.style.writing_mode != WritingMode::HorizontalTB
        {
            return;
        }
        let root_font = doc.root_font_px();
        let value = crate::types::input_value(node);
        let text = if value.is_empty() {
            node.attributes
                .get("placeholder")
                .cloned()
                .unwrap_or_default()
        } else {
            value
        };
        let old = (
            node.layout.scroll_width,
            node.layout.scroll_height,
            node.layout.scroll_left,
            node.layout.scroll_top,
            node.scrollbar_gutter_widths(),
        );
        let border = node.layout.border_rect;
        let has_scrollbars = |node: &WebCore| {
            node.style.scrollbar_width_px() > 0.0
                && (node.style.overflow_y == Overflow::Scroll
                    || (node.style.overflow_y == Overflow::Auto
                        && node.layout.scroll_height > node.layout.content_rect.h)
                    || node.style.overflow_x == Overflow::Scroll
                    || (node.style.overflow_x == Overflow::Auto
                        && node.layout.scroll_width > node.scrollport_content_width()))
        };
        let old_bars = has_scrollbars(node);
        // Same typography, extent and two-pass gutter stabilization as layout;
        // update only the control's internal scroll metrics, never its box.
        for _ in 0..2 {
            let node = doc.get_node(id).unwrap();
            let width = node.scrollport_content_width();
            let typography = display_list_builder::native_control_typography(
                node,
                &node.style,
                root_font,
                root_font,
                width,
                &self.layout_engine().control_font_metrics(&node.style),
            );
            let transformed =
                display_list_builder::apply_text_transform(&text, typography.text_transform);
            let line_height = typography.used_line_height(&mut self.font_system, false);
            let extent = display_list_replay::painted_control_extent(
                &mut self.font_system,
                &transformed,
                &typography,
                line_height,
                1.0,
            );
            let node = doc.get_box_by_id_mut(id).unwrap();
            node.layout.scroll_height = node.layout.content_rect.h.max(extent.1);
            node.layout.scroll_width = width.max(extent.0);
            if node.scrollport_content_width() == width {
                break;
            }
        }
        let node = doc.get_box_by_id_mut(id).unwrap();
        node.layout.scroll_left = node.layout.scroll_left.clamp(
            0.0,
            (node.layout.scroll_width - node.scrollport_content_width()).max(0.0),
        );
        node.layout.scroll_top = node.layout.scroll_top.clamp(
            0.0,
            (node.layout.scroll_height - node.layout.content_rect.h).max(0.0),
        );
        let new = (
            node.layout.scroll_width,
            node.layout.scroll_height,
            node.layout.scroll_left,
            node.layout.scroll_top,
            node.scrollbar_gutter_widths(),
        );
        if new != old && (old_bars || has_scrollbars(node)) {
            // Scrollbar commands sit outside FormElement. Preserve them via
            // existing paint-only recording until they have indexed ranges.
            self.invalidate_paint_only_display_list();
            self.invalidate_paint_rects([border]);
        }
    }

    pub fn cursor_icon(&self, doc: &crate::types::Document) -> CSSCursor {
        let hovered_id = doc.hovered_box;
        if hovered_id == 0 {
            return CSSCursor::Default;
        }
        let node = match doc.get_node(hovered_id) {
            Some(n) => n,
            None => return CSSCursor::Default,
        };
        if node.style.cursor != CSSCursor::Auto {
            return node.style.cursor;
        }
        fn is_link_or_button(n: &crate::types::WebCore) -> bool {
            match n.tag.as_str() {
                "a" => n.attributes.contains_key("href"),
                "button" | "summary" | "label" => true,
                "input" => matches!(
                    n.attributes.get("type").map(|s| s.as_str()),
                    Some("submit") | Some("button") | Some("reset") | Some("image")
                ),
                _ => false,
            }
        }
        if is_link_or_button(node) {
            return CSSCursor::Pointer;
        }
        if crate::types::is_text_input(node) {
            return CSSCursor::Text;
        }
        CSSCursor::Default
    }

    pub fn register_component(
        &mut self,
        tag: &str,
        measure: ComponentMeasureFn,
        paint: ComponentPaintFn,
    ) {
        self.component_registry.register(tag, measure, paint);
    }

    /// Register a trait-based custom component (new API).
    pub fn register_trait_component(
        &mut self,
        tag: &str,
        component: impl crate::types::Component + 'static,
    ) {
        self.component_registry.register_component(tag, component);
    }
    pub fn set_scale(&mut self, scale: f32) {
        self.scale = scale;
    }

    pub fn layout_engine(&mut self) -> &mut crate::layout::LayoutEngine {
        self.layout_engine_inner.font_system = Some(&mut self.font_system as *mut _);
        self.layout_engine_inner.component_registry = self.component_registry.clone();
        self.layout_engine_inner.viewport_h = self.viewport_h;
        self.layout_engine_inner.scale = self.scale;
        &mut self.layout_engine_inner
    }

    pub fn load_html(&mut self, html: &str, viewport_width: f32) -> crate::Document {
        self.load_html_vp(html, viewport_width, 700.0)
    }
    pub fn load_html_vp(
        &mut self,
        html: &str,
        viewport_width: f32,
        viewport_height: f32,
    ) -> crate::Document {
        self.load_html_with_base(html, "", viewport_width, viewport_height)
    }
    pub fn load_html_with_base(
        &mut self,
        html: &str,
        base_url: &str,
        viewport_width: f32,
        viewport_height: f32,
    ) -> crate::Document {
        self.reset_native_progress();
        self.viewport_h = viewport_height;
        self.layout_engine().reset_document_font_requests();
        // Pass our component registry so the initial layout uses the same
        // intrinsic measurements as subsequent relayouts.
        // ⛔ `self`, not a fresh `Renderer`. This called `load_html_with_registry`,
        // which built its own — a second `FontSystem` (3.2 s cold, 173 ms warm)
        // constructed, used for one layout and dropped, while ours sat unused.
        let registry = self.component_registry.clone();
        let doc = crate::load_html_reusing(
            html,
            base_url,
            viewport_width,
            viewport_height,
            registry,
            Some(self),
        );
        // Sync engine state so subsequent layout() calls use the right viewport
        let engine = self.layout_engine();
        engine.viewport_h = viewport_height;
        doc
    }

    pub fn load_html_with_base_and_stylesheet_loader(
        &mut self,
        html: &str,
        base_url: &str,
        viewport_width: f32,
        viewport_height: f32,
        stylesheet_loader: std::sync::Arc<
            dyn Fn(&str) -> Result<String, String> + Send + Sync + 'static,
        >,
    ) -> crate::Document {
        self.reset_native_progress();
        self.viewport_h = viewport_height;
        self.layout_engine().reset_document_font_requests();
        let registry = self.component_registry.clone();
        let doc = crate::load_html_reusing_with_stylesheet_loader(
            html,
            base_url,
            viewport_width,
            viewport_height,
            registry,
            Some(self),
            Some(stylesheet_loader),
        );
        let engine = self.layout_engine();
        engine.viewport_h = viewport_height;
        doc
    }

    pub fn load_html_with_base_and_stylesheet_loader_css_wait(
        &mut self,
        html: &str,
        base_url: &str,
        viewport_width: f32,
        viewport_height: f32,
        stylesheet_loader: std::sync::Arc<
            dyn Fn(&str) -> Result<String, String> + Send + Sync + 'static,
        >,
        css_wait: std::time::Duration,
    ) -> crate::Document {
        self.reset_native_progress();
        self.viewport_h = viewport_height;
        self.layout_engine().reset_document_font_requests();
        let registry = self.component_registry.clone();
        let doc = crate::load_html_reusing_with_stylesheet_loader_and_wait(
            html,
            base_url,
            viewport_width,
            viewport_height,
            registry,
            Some(self),
            Some(stylesheet_loader),
            css_wait,
        );
        let engine = self.layout_engine();
        engine.viewport_h = viewport_height;
        doc
    }

    pub fn load_html_with_base_and_resource_loaders_css_wait(
        &mut self,
        html: &str,
        base_url: &str,
        viewport_width: f32,
        viewport_height: f32,
        stylesheet_loader: std::sync::Arc<
            dyn Fn(&str) -> Result<String, String> + Send + Sync + 'static,
        >,
        streaming_stylesheet_loader: Option<crate::StreamingStylesheetLoader>,
        image_loader: Option<
            std::sync::Arc<
                dyn Fn(&str) -> Option<crate::html::DecodedImage> + Send + Sync + 'static,
            >,
        >,
        load_images: bool,
        css_wait: std::time::Duration,
    ) -> crate::Document {
        self.reset_native_progress();
        self.viewport_h = viewport_height;
        self.layout_engine().reset_document_font_requests();
        let registry = self.component_registry.clone();
        let doc = crate::load_html_reusing_with_resource_loaders_and_wait(
            html,
            base_url,
            viewport_width,
            viewport_height,
            registry,
            Some(self),
            Some(stylesheet_loader),
            streaming_stylesheet_loader,
            image_loader,
            load_images,
            css_wait,
        );
        let engine = self.layout_engine();
        engine.viewport_h = viewport_height;
        doc
    }

    pub fn render(&mut self, doc: &mut Document, pixmap: &mut Pixmap, scale: f32) {
        self.render_in_viewport(doc, pixmap, scale, None);
    }

    #[cfg(test)]
    pub(crate) fn animation_command_work_for_test(&self) -> [u64; 4] {
        // Render entries, command publications, painted frames, tile rasters.
        self.animation_command_test_work
    }

    pub(crate) fn render_in_viewport(
        &mut self,
        doc: &mut Document,
        pixmap: &mut Pixmap,
        scale: f32,
        logical_viewport: Option<(f32, f32)>,
    ) {
        #[cfg(test)]
        { self.animation_command_test_work[0] += 1; }
        self.committed_pixel_list = None;
        let validation_overlay_changed = doc.take_validation_report_update();
        let _profile_render = crate::profile::span(crate::profile::Phase::Render);
        let _group_raster_scope = compositor::GroupRasterScope::enter(self.retained_group_rasters.clone());
        let text_selection = doc.editor.selection_segments(&doc.root);
        if self.cached_text_selection != text_selection {
            self.cached_text_selection.clone_from(&text_selection);
            self.invalidate_display_list();
        }
        if self.system_font_reflow_pending {
            let zoom = self.zoom.clamp(0.1, 8.0);
            self.commit_idle_layout_and_fonts(
                doc,
                logical_viewport.map_or(pixmap.width() as f32 / scale, |size| size.0) / zoom,
                logical_viewport.map_or(pixmap.height() as f32 / scale, |size| size.1) / zoom,
                std::time::Instant::now(),
                false,
                false,
            );
        }
        let font_signature = webcanvas::fonts::font_resource_signature(&self.font_system);
        let font_generation =
            isolated_picture_font_generation_from_signature(&self.font_system, font_signature);
        if webcanvas::fonts::bind_glyph_cache(&mut self.swash_cache, font_signature) {
            // Retained pixels depend on font ownership too, not just the glyph cache.
            self.invalidate_display_list();
            self.tile_manager.invalidate_all();
            self.paint_segments = None;
        }
        let retained_pictures_enabled =
            self.retained_pictures_native || self.retained_pictures_software;
        self.reconcile_native_checked_paint(doc);
        // Hidden samples do not request paint. Before scroll-entry reuse, refresh
        // commands through the normal recorder, including removed overrides.
        // Use the last render scroll, not a surface that may be absent or older.
        // Stationary visible animation frames keep their partial-paint path.
        let scroll_animation_commands_stale = self.cached_display_list.is_some()
            && (self.cached_scroll_x != doc.scroll_x || self.cached_scroll_y != doc.scroll_y)
            && self.cached_display_list_animation_sample != doc.animation_overrides;
        if scroll_animation_commands_stale {
            self.display_list_dirty = true;
        }
        if !retained_pictures_enabled
            && !scroll_animation_commands_stale
            && !validation_overlay_changed && doc.validation_report().is_none()
            && self.painted_validation_overlay.is_none()
            && self.pending_native_controls.is_empty()
            && logical_viewport.is_none_or(|size|
                size == (pixmap.width() as f32 / scale, pixmap.height() as f32 / scale))
            && std::env::var("WEBCORE_RETAINED_SCROLL").is_ok_and(|value| value == "1")
            && self.render_retained_scroll(doc, pixmap, scale)
        {
            return;
        }
        let trace_render = std::env::var_os("WEBCORE_TRACE_RENDER").is_some();
        let profile_render = crate::profile::is_enabled();
        let render_start = trace_render.then(std::time::Instant::now);
        let mut build_ms = 0u128;
        let mut replay_ms = 0u128;
        let mut render_font_generation = Some(font_generation);
        let mut rebuilt_display_list = false;
        self.scale = scale;
        let zoom = self.zoom.clamp(0.1, 8.0);
        let w = pixmap.width() as f32 / scale;
        let h = pixmap.height() as f32 / scale;
        let (logical_w, logical_h) = logical_viewport.unwrap_or((w, h));
        let view_w = logical_w / zoom;
        let view_h = logical_h / zoom;
        if self.cached_display_list_viewport != (view_w, view_h)
            || self.cached_display_list_raster_scale != scale * zoom {
            self.invalidate_display_list();
        }
        self.viewport_h = view_h;
        let doc_h = doc.cached_scroll_height();
        let doc_w = doc.cached_scroll_width();
        doc.scroll_y = doc.scroll_y.max(0.0).min((doc_h - view_h).max(0.0));
        doc.scroll_x = doc.scroll_x.max(0.0).min((doc_w - view_w).max(0.0));
        let surface_hover_changed = self.cached_surface_hovered_id != doc.hovered_box
            && (doc.hover_sensitive_nodes.contains(&doc.hovered_box)
                || doc
                    .hover_sensitive_nodes
                    .contains(&self.cached_surface_hovered_id));
        let editor_overlay_active =
            doc.editor.has_focus && (doc.editor.caret_box.is_some() || doc.editor.has_selection());
        let viewport = Rect::new(doc.scroll_x, doc.scroll_y, view_w, view_h);
        let animation_bounds_generation = doc.layout_generation;
        let animation_bounds_scroll = (doc.scroll_x, doc.scroll_y);
        let AnimationPaintGeometry {
            bounds: render_animation_rects,
            transforms: animation_transform_overrides,
            nested_scroll_epoch: animation_nested_scroll,
            ..
        } = animation_paint_geometry_for_document(
            doc, &doc.animation_overrides, view_w, view_h, true);
        self.update_background_attachments_with_transforms(doc, viewport,
            (!animation_transform_overrides.is_empty()).then_some(&animation_transform_overrides));
        let animation_coordinate_epoch_changed = !animation_transform_overrides.is_empty()
            && self.cached_animation_nested_scroll != animation_nested_scroll;
        if animation_coordinate_epoch_changed {
            self.display_list_dirty = true;
            self.paint_only_display_list_dirty = false;
        }
        let visible_animation_ids = render_animation_rects.iter()
            .filter(|(_, rect)| rect_intersects(*rect, viewport))
            .map(|(id, _)| *id)
            .collect::<std::collections::HashSet<_>>();
        let visible_transform_only_animation = animation_overrides_are_transform_only_for_ids(
            &doc.animation_overrides,
            &visible_animation_ids,
        );
        // Do not keep a second full-frame exact surface here. The platform
        // pixmap already contains the presented frame, and `cached_content_surface`
        // below is the retained scroll/compositor surface. Keeping both doubled
        // viewport backing memory and made browser.rs look far heavier than it is.
        // CSS canvas backgrounds are commands; the backing surface is not a
        // second CSS layer, especially for translucent or image backgrounds.
        let canvas_color = self.canvas_background;

        // Keep a deep retained paint band around the viewport. A shallow band
        // made ordinary wheel/scrollbar movement fall out of the cached display
        // list almost immediately, so scrolling paid a full record/replay pass
        // instead of shifting the existing backing surface and painting only
        // the newly exposed strip.
        let paint_band = retained_paint_band_for_doc(doc, view_w, view_h);
        let paint_top = paint_band.y;
        let paint_bottom = paint_band.bottom();

        // Native selection/scroll changes must refresh retained commands,
        // even when the value, cascade and layout generation are unchanged.
        let focused_control = doc.focused_box;
        self.refresh_native_textarea_metrics(doc, focused_control);
        let control = Self::native_control_paint_state(doc);
        if control != self.cached_native_control {
            let content_changed =
                control
                    .zip(self.cached_native_control)
                    .is_some_and(|(current, previous)| {
                        current.node_id == previous.node_id
                            && (current.scroll_bits != previous.scroll_bits
                                || current.value_hash != previous.value_hash)
                    });
            let damage: Vec<_> = [self.cached_native_control, control]
                .into_iter()
                .flatten()
                .filter(|state| content_changed || state.selection.is_some())
                .filter_map(|state| {
                    doc.get_node(state.node_id)
                        .map(|node| (node.node_id, node.layout.border_rect))
                })
                .collect();
            if !damage.is_empty() {
                for (id, rect) in damage {
                    self.invalidate_native_control(id, rect);
                }
            }
            self.cached_native_control = control;
        }

        // Check what changed since last render
        let layout_changed = doc.layout_generation != self.cached_layout_generation;
        let hover_changed = doc.hovered_box != self.cached_hovered_id
            && (doc.hover_sensitive_nodes.contains(&doc.hovered_box)
                || doc.hover_sensitive_nodes.contains(&self.cached_hovered_id));
        let scroll_outside_cached_band = self.cached_display_list.is_none()
            || doc.scroll_y < self.cached_paint_top
            || doc.scroll_y + view_h > self.cached_paint_bottom;
        let scroll_changed_since_surface = (self.cached_surface_scroll_x - doc.scroll_x).abs()
            >= 0.5
            || (self.cached_surface_scroll_y - doc.scroll_y).abs() >= 0.5;
        let sticky_scroll_changed = self.cached_display_list_scroll != (doc.scroll_x, doc.scroll_y)
            && self
                .cached_display_list
                .as_ref()
                .is_some_and(|list| list.has_scroll_dependent_sticky);
        let native_control_requested = !self.pending_native_controls.is_empty();
        let native_font_scope_before = native_control_requested
            .then(|| crate::layout::inline_layout::font_cache_scope(&self.font_system));
        let fixed_control_segments: std::collections::HashSet<_> = self
            .pending_native_controls
            .iter()
            .filter_map(|id| self.native_control_commands.controls.get(id))
            .filter(|location| location.fixed)
            .flat_map(|location| location.segments.iter().map(|(segment, _)| *segment))
            .collect();
        let native_animation_context_safe = self.pending_native_controls.iter().all(|id| {
            crate::css::build_hover_chain(&doc.root, *id)
                .iter()
                .all(|ancestor| !doc.animation_overrides.contains_key(ancestor))
        });
        let patched_native_control = native_control_requested
            && native_animation_context_safe
            && !doc.style_dirty
            && !doc.has_dirty_layout()
            && (doc.animation_overrides == self.cached_surface_animation_sample
                || visible_transform_only_animation)
            && !layout_changed
            && !hover_changed
            && !scroll_outside_cached_band
            && !scroll_changed_since_surface
            && !sticky_scroll_changed
            && (!self.use_tiles
                || ((doc.scroll_x * scale * zoom).fract() == 0.0
                    && (doc.scroll_y * scale * zoom).fract() == 0.0))
            && (scale * zoom == 1.0 || scale * zoom == 2.0)
            && self.cached_tile_paint_key.map(|key| key.0)
                == Some(render_font_generation_snapshot(
                    &self.font_system,
                    &mut self.swash_cache,
                    &mut render_font_generation,
                ))
            && self.cached_content_surface.as_ref().is_some_and(|surface| {
                surface.width() == pixmap.width()
                    && surface.height() == pixmap.height()
                    && (self.cached_surface_scale - scale).abs() < 0.001
                    && (self.cached_surface_zoom - zoom).abs() < 0.001
            })
            && self.patch_native_control_commands(doc);
        let patched_native_fixed = patched_native_control && !fixed_control_segments.is_empty();
        self.pending_native_controls.clear();
        let combined_animation_paint = native_control_requested
            && !patched_native_control
            && self.paint_only_animation_update
            && native_animation_context_safe
            && fixed_control_segments.is_empty()
            && !self.native_control_commands.unsafe_effects
            && !layout_changed
            && !hover_changed
            && !doc.style_dirty
            && !doc.has_dirty_layout()
            && !scroll_outside_cached_band
            && !scroll_changed_since_surface
            && !sticky_scroll_changed
            && !doc.animation_overrides.is_empty()
            && self.cached_content_surface.is_some();
        if native_control_requested && !patched_native_control && !combined_animation_paint {
            // Unsupported control contexts must use the original compositor,
            // not another clipped replay of the same unsafe fixed/effect group.
            self.invalidate_display_list();
        }
        let _scroll_only = !layout_changed
            && !hover_changed
            && !self.display_list_dirty
            && !scroll_outside_cached_band
            && self.cached_display_list.is_some();

        // Erase the last presented popup through the guarded page-damage path.
        // Client-space pixels stay at the same viewport position; a changed
        // scroll/scale/layout rejects partial surface reuse below.
        let validation_overlay_restore_only = self.painted_validation_overlay.is_some()
            && self.dirty_paint_rects.is_empty()
            && !self.paint_only_display_list_dirty
            && doc.animation_overrides.is_empty()
            && self.cached_surface_animation_sample.is_empty();
        if let Some(bounds) = self.painted_validation_overlay {
            self.invalidate_paint_rects([Rect::new(
                bounds.x + doc.scroll_x, bounds.y + doc.scroll_y, bounds.w, bounds.h,
            )]);
        }
        let mut global_tile_invalidation_reason = "retained-dirty";
        let mut dirty_paint_rects = self.dirty_paint_rects.clone();
        if !dirty_paint_rects.is_empty()
            && (!patched_native_control
                || doc.animation_overrides != self.cached_surface_animation_sample)
        {
            // The retained surface may contain an earlier animation sample.
            // Erase its footprint as well as painting the new position.
            dirty_paint_rects.extend(self.cached_surface_animation_rects.iter().copied());
            dirty_paint_rects = coalesce_dirty_rects(dirty_paint_rects, viewport);
        }
        let native_only_regional_replay = patched_native_control && !patched_native_fixed
            && !self.dynamic_bitmap_paint_pending && !self.paint_only_animation_update
            && self.native_control_damage_batch.as_ref() == Some(&dirty_paint_rects);
        let native_cache_roi_input = self.use_tiles && native_only_regional_replay
            && !dirty_paint_rects.is_empty() && !self.ordinary_hover_paint_pending
            && !self.pending_resource_relayout && !self.system_font_reflow_pending
            && !doc.style_dirty && !doc.hover_changed && !doc.has_dirty_layout()
            && doc.animation_overrides.is_empty() && self.cached_surface_animation_sample.is_empty()
            && self.cached_display_list_animation_sample.is_empty()
            && self.cached_display_list_viewport == (view_w, view_h)
            && self.cached_surface_layout_generation == doc.layout_generation
            && self.cached_surface_hovered_id == doc.hovered_box
            && self.cached_surface_active_id == doc.active_box
            && self.cached_surface_scroll_x == doc.scroll_x && self.cached_surface_scroll_y == doc.scroll_y
            && self.cached_surface_scale == scale && self.cached_surface_zoom == zoom
            && self.painted_validation_overlay.is_none() && doc.validation_report().is_none()
            && doc.open_select == 0 && doc.open_picker == 0
            && self.cached_tile_paint_key == Some((font_generation, scale * zoom, view_w, view_h, canvas_color))
            && self.cached_content_surface.as_ref().is_some_and(|surface|
                surface.width() == pixmap.width() && surface.height() == pixmap.height());
        if self.use_tiles {
            let bitmap_batch = self.dynamic_bitmap_paint_pending
                && self.dynamic_bitmap_damage_batch.as_ref() == Some(&dirty_paint_rects)
                && !native_control_requested;
            let native_batch = patched_native_control && !patched_native_fixed
                && self.native_control_damage_batch.as_ref() == Some(&dirty_paint_rects);
            let same_bitmap_batch = (bitmap_batch || native_batch)
                && !self.display_list_dirty && !layout_changed && !hover_changed
                && !scroll_changed_since_surface
                && !sticky_scroll_changed && !doc.style_dirty && !doc.hover_changed
                && doc.animation_overrides.is_empty()
                && self.cached_tile_paint_key.is_some_and(|key|
                    key.0 == font_generation && key.1 == scale * zoom
                        && key.2 == view_w && key.3 == view_h && key.4 == canvas_color)
                && self.cached_surface_scale == scale && self.cached_surface_zoom == zoom;
            if !same_bitmap_batch && !dirty_paint_rects.is_empty() {
                self.tile_manager.discard_bitmap_damage();
                if let Some(segments) = &mut self.paint_segments {
                    for segment in &mut segments.segments { segment.tiles.discard_bitmap_damage(); }
                }
            }
            if !dirty_paint_rects.is_empty() {
                global_tile_invalidation_reason = "dirty-rect";
            }
            for rect in &dirty_paint_rects {
                if same_bitmap_batch { self.tile_manager.invalidate_bitmap_batch_rect(rect); }
                else { self.tile_manager.invalidate_rect(rect); }
                // Rebuilt command lists determine which segments changed.
                // Invalidating them first destroys unchanged fixed overlays.
                if !self.display_list_dirty
                    && !patched_native_fixed
                    && let Some(segments) = &mut self.paint_segments
                {
                    if same_bitmap_batch && !native_batch {
                        for segment in &mut segments.segments {
                            if segment.fixed { segment.fixed_surface = None; }
                            else { segment.tiles.invalidate_bitmap_batch_rect(rect); }
                        }
                    } else if !same_bitmap_batch { segments.invalidate_rect(rect); }
                }
            }
            if self.paint_segments.is_none()
                && scroll_changed_since_surface
                && self.cached_display_list.as_ref().is_some_and(|list| {
                    list.commands
                        .iter()
                        .any(|cmd| matches!(cmd, display_list::PaintCmd::BeginFixedPosition))
                })
            {
                let sample = crate::profile::is_enabled()
                    .then(|| (crate::profile::epoch(), std::time::Instant::now()));
                let mut rejection = ("eligible", 0);
                let damage = self.cached_display_list.as_ref().and_then(|list| {
                    if sample.is_none() {
                        return compositor::fixed_scroll_damage(
                            list,
                            (self.cached_surface_scroll_x, self.cached_surface_scroll_y),
                            (doc.scroll_x, doc.scroll_y), scale * zoom,
                        );
                    }
                    compositor::fixed_scroll_damage_with_reason(
                        list,
                        (self.cached_surface_scroll_x, self.cached_surface_scroll_y),
                        (doc.scroll_x, doc.scroll_y),
                        scale * zoom,
                        &mut rejection,
                    )
                });
                let damage_count = damage.as_ref().map(Vec::len);
                if let Some(damage) = damage {
                    global_tile_invalidation_reason = "fixed-scroll-bounded";
                    for rect in damage {
                        self.tile_manager.invalidate_rect(&rect);
                    }
                } else {
                    global_tile_invalidation_reason = "fixed-scroll-full";
                    self.tile_manager.invalidate_all();
                }
                if let Some((epoch, started)) = sample {
                    let elapsed = started.elapsed();
                    crate::profile::record_resource_for(
                        epoch,
                        "global-tile-invalidation",
                        &format!(
                            "tiles:{} scroll:{},{} previous:{},{} damage_rects:{damage_count:?} rejection:{} command:{}",
                            self.tile_manager.tiles.len(), doc.scroll_x, doc.scroll_y,
                            self.cached_surface_scroll_x, self.cached_surface_scroll_y,
                            rejection.0, rejection.1,
                        ),
                        global_tile_invalidation_reason,
                        0,
                        elapsed,
                    );
                }
            }
        }
        let transform_only_animation_frame =
            !animation_transform_overrides.is_empty() && visible_transform_only_animation;
        let dirty_base_surface = self.cached_content_surface.as_ref();
        // Font arrivals must rebuild the complete retained band, not repaint only
        // the small animation/resource rectangles using an old text surface.
        let paint_only_fonts_changed = self.paint_only_display_list_dirty
            && self.cached_tile_paint_key.map(|key| key.0)
                != Some(render_font_generation_snapshot(
                    &self.font_system,
                    &mut self.swash_cache,
                    &mut render_font_generation,
                ));
        // Popup-only damage needs the cached base, not another page replay.
        // Mixed fixed damage must use the canonical compositor/direct replay;
        // clipped replay can change translucent alpha in either raster mode.
        let validation_overlay_fixed_damage = self.painted_validation_overlay.is_some()
            && !validation_overlay_restore_only
            && (self.paint_segments.is_some()
                || self.cached_display_list.as_ref().is_some_and(|list| {
                    !list.fixed_commands.is_empty() || list.commands.iter().any(|command|
                        matches!(command, display_list::PaintCmd::BeginFixedPosition))
                }));
        let mut dirty_paint_only = !dirty_paint_rects.is_empty()
            // Rounded masks must use the same document-tile raster origin as
            // canonical tiled paint, not a viewport-clipped mask at scroll edges.
            && !(self.use_tiles && (self.dynamic_bitmap_paint_pending || self.ordinary_hover_paint_pending))
            && (!validation_overlay_fixed_damage || patched_native_fixed)
            && !paint_only_fonts_changed
            && !layout_changed
            && !hover_changed
            && !scroll_outside_cached_band
            && !sticky_scroll_changed
            && !self.display_list_dirty
            && self.cached_display_list.is_some()
            && dirty_base_surface.is_some_and(|surface| {
                surface.width() == pixmap.width()
                    && surface.height() == pixmap.height()
                    && (self.cached_surface_scale - scale).abs() < 0.001
                    && (self.cached_surface_zoom - zoom).abs() < 0.001
                    && (self.cached_surface_scroll_x - doc.scroll_x).abs() < 0.5
                    && (self.cached_surface_scroll_y - doc.scroll_y).abs() < 0.5
                    && self.cached_surface_layout_generation == doc.layout_generation
            });
        let mut dirty_display_list_paint_only = (!retained_pictures_enabled || control.is_some())
            && !validation_overlay_fixed_damage
            && !control.is_some_and(|control| {
                self.native_control_commands
                    .controls
                    .get(&control.node_id)
                    .is_some_and(|location| location.fixed)
            })
            && !paint_only_fonts_changed
            && self.paint_only_display_list_dirty
            && !dirty_paint_rects.is_empty()
            && !layout_changed
            && !hover_changed
            && !scroll_outside_cached_band
            && !sticky_scroll_changed
            && self.cached_display_list.is_some()
            && dirty_base_surface.is_some_and(|surface| {
                surface.width() == pixmap.width()
                    && surface.height() == pixmap.height()
                    && (self.cached_surface_scale - scale).abs() < 0.001
                    && (self.cached_surface_zoom - zoom).abs() < 0.001
                    && (self.cached_surface_scroll_x - doc.scroll_x).abs() < 0.5
                    && (self.cached_surface_scroll_y - doc.scroll_y).abs() < 0.5
                    && self.cached_surface_layout_generation == doc.layout_generation
            });

        // This vector belongs only to this render. Native metrics and geometry
        // work retain the final query; scoped paint styles are restored before
        // publication and do not change these retained layout bounds.
        let reuse_render_animation_bounds = dirty_display_list_paint_only
            && self.paint_only_animation_update
            && !render_animation_rects.is_empty()
            && !retained_pictures_enabled
            && focused_control == 0 && !native_control_requested
            && !doc.style_dirty && !doc.has_dirty_layout()
            && doc.animation_overrides.values().all(|props| props.iter().all(|(property, _)|
                !crate::types::animation_runtime::animation_property_affects_layout(property)
                    && !crate::types::animation_runtime::animation_property_is_transform(property)))
            && !scroll_changed_since_surface
            && self.cached_surface_scroll_x == doc.scroll_x
            && self.cached_surface_scroll_y == doc.scroll_y
            && self.cached_surface_scale == scale && self.cached_surface_zoom == zoom;

        let opacity_command_update = !self.cached_display_list_animation_sample.is_empty()
            && background_position::opacity_only_samples(&self.cached_display_list_animation_sample)
            && background_position::opacity_only_samples(&doc.animation_overrides);
        let mut background_position_patched = dirty_display_list_paint_only && self.paint_only_animation_update
            && !retained_pictures_enabled && (self.paint_segments.is_none() || opacity_command_update)
            && (!opacity_command_update || (!scroll_changed_since_surface
                && self.cached_surface_scroll_x == doc.scroll_x && self.cached_surface_scroll_y == doc.scroll_y
                && self.cached_surface_scale == scale && self.cached_surface_zoom == zoom))
            && !native_control_requested && !self.dynamic_bitmap_paint_pending
            && !self.ordinary_hover_paint_pending && !self.pending_resource_relayout
            && self.painted_validation_overlay.is_none() && doc.validation_report().is_none()
            && !doc.style_dirty && !doc.has_dirty_layout()
            && self.cached_surface_hovered_id == doc.hovered_box
            && self.cached_surface_active_id == doc.active_box
            && self.cached_display_list.as_mut().is_some_and(|list|
                self.background_position_commands.patch(doc, list, &self.cached_display_list_animation_sample));
        if background_position_patched && self.paint_segments.is_some() {
            if let Some(mut next) = compositor::PaintSegments::from_display_list(
                self.cached_display_list.as_ref().unwrap(), view_w, doc_h) {
                let generation = render_font_generation_snapshot(
                    &self.font_system, &mut self.swash_cache, &mut render_font_generation);
                next.retain_unchanged_rasters_with_fonts(self.paint_segments.take().unwrap(),
                    self.cached_tile_paint_key.map(|key| key.0), generation);
                self.paint_segments = Some(next);
            } else {
                // A failed projection must re-record before any pixels publish.
                background_position_patched = false;
                self.display_list_dirty = true;
                dirty_display_list_paint_only = false;
                dirty_paint_only = false;
            }
        }
        if background_position_patched {
            self.cached_display_list_animation_sample.clone_from(&doc.animation_overrides);
            self.display_list_dirty = false;
            self.paint_only_display_list_dirty = false;
            dirty_display_list_paint_only = false;
            // Keep canonical raster origins; only command recording is elided.
            dirty_paint_only = false;
        } else if dirty_display_list_paint_only && self.paint_only_animation_update
            && background_position::position_only_samples(&doc.animation_overrides)
            && background_position::position_only_samples(&self.cached_display_list_animation_sample)
        {
            // Unsupported position samples still need canonical raster origins.
            // Clipped replay over the prior surface can accumulate rounded-edge
            // coverage differently from fresh tiled or viewport replay.
            self.display_list_dirty = true;
            dirty_display_list_paint_only = false;
            dirty_paint_only = false;
        }

        // Only rebuild display list when layout/hover changed — NOT on scroll
        // and NOT for paint-only dirty rects. Paint-only invalidation reuses
        // the existing list and cached surface below; rebuilding here made
        // every small animation/image update pay the full page recording cost.
        let needs_rebuild = sticky_scroll_changed || animation_coordinate_epoch_changed
            || (!dirty_display_list_paint_only
            && (self.display_list_dirty
                || self.cached_display_list.is_none()
                || layout_changed
                || hover_changed
                || sticky_scroll_changed
                || scroll_outside_cached_band));
        let scroll_band_rebuild_only = scroll_outside_cached_band
            && !self.display_list_dirty
            && !layout_changed
            && !hover_changed
            && self.cached_display_list.is_some()
            && self.cached_content_surface.is_some();

        if needs_rebuild {
            let build_start = (profile_render || trace_render).then(std::time::Instant::now);
            let animation_restore = if doc.animation_overrides.is_empty() {
                Vec::new()
            } else {
                let root_font_px = doc.root_font_px();
                crate::css::apply_animation_overrides_scoped_with_context(&mut doc.root,
                    &doc.animation_overrides, Some(&mut self.font_system), [view_w, view_h], root_font_px)
            };
            // Build only a generous viewport band, still in document
            // coordinates. Scrolling inside the band reuses the same list; when
            // the viewport leaves the band we rebuild a new slice instead of
            // traversing and recording the whole page.
            let font_system = Some(&mut self.font_system as *mut _);
            let record_start = profile_render.then(std::time::Instant::now);
            let (mut list, background_positions) = display_list_builder::build_display_list_with_background_positions(
                &doc.root,
                view_w,
                view_h,
                doc.scroll_x,
                doc.scroll_y,
                paint_top,
                paint_bottom,
                doc.hovered_box,
                doc.active_box,
                &doc.visited_urls,
                &doc.base_url,
                font_system,
                &text_selection,
                background_position::recording_samples(doc),
                scale * zoom,
            );
            install_native_progress_samples(&mut list, &self.native_progress_samples);
            // Recording may lazily promote file fonts to shared source data.
            render_font_generation = None;
            if let Some(started) = record_start {
                crate::profile::record(
                    crate::profile::Phase::DisplayListRecord,
                    started.elapsed(),
                );
            }
            if !animation_restore.is_empty() {
                crate::css::restore_animation_overrides(&mut doc.root, animation_restore);
            }
            let background_position_commands = background_position::BackgroundPositionCommands::capture(
                doc, &list, background_positions);
            let segments_start = profile_render.then(std::time::Instant::now);
            let mut paint_segments = self
                .use_tiles
                .then(|| compositor::PaintSegments::from_display_list(&list, view_w, doc_h))
                .flatten();
            if let Some(started) = segments_start {
                crate::profile::record(
                    crate::profile::Phase::DisplayListSegments,
                    started.elapsed(),
                );
            }
            let previous_segment_count = self
                .paint_segments
                .as_ref()
                .map_or(0, |segments| segments.segments.len());
            let mut retained_segment_count = 0;
            let retain_start = profile_render.then(std::time::Instant::now);
            let mut tile_paint_key = (
                render_font_generation_snapshot(
                    &self.font_system,
                    &mut self.swash_cache,
                    &mut render_font_generation,
                ),
                scale * zoom,
                view_w,
                view_h,
                canvas_color,
            );
            let global_damage = if self.use_tiles
                && self.paint_segments.is_none()
                && paint_segments.is_none()
                && self.cached_tile_paint_key == Some(tile_paint_key)
            {
                self.cached_display_list.as_ref().and_then(|old| {
                    let generation = tile_paint_key.0;
                    let mut measured = false;
                    let damage = compositor::simple_paint_damage_with_text_ink(
                        old, &list, self.tile_manager.scale, |command| {
                            measured = true;
                            text_ink_at_retained_origins(command, &mut self.font_system,
                                &mut self.swash_cache, self.tile_manager.scale,
                                (0.0, 0.0), Some(&self.tile_manager))
                        });
                    if measured {
                        // Measurement can promote a lazily loaded face. In that
                        // case none of the previous tiles has authenticated ink.
                        let fresh = render_font_generation_snapshot(&self.font_system,
                            &mut self.swash_cache, &mut None);
                        if fresh != generation {
                            tile_paint_key.0 = fresh;
                            render_font_generation = Some(fresh);
                            return None;
                        }
                    }
                    damage
                })
            } else {
                None
            };
            if crate::profile::is_enabled() && compositor::paint_damage_trace_enabled() && self.use_tiles
                && self.paint_segments.is_none() && paint_segments.is_none()
                && global_damage.is_none()
            {
                let reason = if self.cached_tile_paint_key != Some(tile_paint_key) {
                    "tile_key_or_font_changed"
                } else if self.cached_display_list.is_none() {
                    "no_previous_list"
                } else {
                    "damage_proof_rejected"
                };
                eprintln!("[webcore global-tile-proof] {}", serde_json::json!({
                    "reason":reason,"key_matches":self.cached_tile_paint_key == Some(tile_paint_key),
                    "font_previous":self.cached_tile_paint_key.map(|key| key.0),
                    "font_current":tile_paint_key.0,"tile_count":self.tile_manager.tiles.len(),
                    "commands_previous":self.cached_display_list.as_ref().map(|list| list.commands.len()),
                    "commands_current":list.commands.len(),"layout_changed":layout_changed,
                    "hover_changed":hover_changed,"scroll":[doc.scroll_x, doc.scroll_y],
                }));
            }
            if let (Some(new), Some(previous)) = (&mut paint_segments, self.paint_segments.take()) {
                if trace_render {
                    for (segment, (before, after)) in previous.segments.iter().zip(&new.segments).enumerate() {
                        let first = before.list.commands.iter().zip(&after.list.commands)
                            .position(|(a, b)| a != b)
                            .unwrap_or(before.list.commands.len().min(after.list.commands.len()));
                        eprintln!(
                            "[webcore render] paint_segments diff segment={segment} fixed={} old_commands={} new_commands={} first={first} old_kind={:?} new_kind={:?}",
                            after.fixed, before.list.commands.len(), after.list.commands.len(),
                            before.list.commands.get(first).map(std::mem::discriminant),
                            after.list.commands.get(first).map(std::mem::discriminant),
                        );
                    }
                }
                let generation_before_retention = tile_paint_key.0;
                retained_segment_count = retain_segment_rasters_with_text_ink(
                    new,
                    previous,
                    self.cached_tile_paint_key.map(|key| key.0),
                    &mut tile_paint_key.0,
                    &mut self.font_system,
                    &mut self.swash_cache,
                );
                render_font_generation = Some(tile_paint_key.0);
                if tile_paint_key.0 != generation_before_retention {
                    self.cached_content_surface = None;
                    self.retained_scroll = None;
                }
            }
            if let Some(started) = retain_start {
                crate::profile::record(
                    crate::profile::Phase::DisplayListRetain,
                    started.elapsed(),
                );
            }
            if trace_render {
                eprintln!(
                    "[webcore render] paint_segments previous={} current={} retained={} font_generation_previous={:?} font_generation_current={} tile_key_matches={}",
                    previous_segment_count,
                    paint_segments
                        .as_ref()
                        .map_or(0, |segments| segments.segments.len()),
                    retained_segment_count,
                    self.cached_tile_paint_key.map(|key| key.0),
                    tile_paint_key.0,
                    self.cached_tile_paint_key == Some(tile_paint_key),
                );
            }
            self.native_control_commands =
                NativeControlCommandIndex::build(&list, paint_segments.as_ref());
            self.paint_segments = paint_segments;
            self.background_attachments = background_attachment::BackgroundAttachments::capture_with_ink(doc, &list,
                self.paint_segments.as_ref(), &mut self.font_system, &mut self.swash_cache,
                self.scale * self.zoom.clamp(0.1, 8.0), &self.tile_manager);
            self.cached_display_list = Some(list);
            self.background_position_commands = background_position_commands;
            self.cached_display_list_animation_sample.clone_from(&doc.animation_overrides);
            #[cfg(test)]
            { self.animation_command_test_work[1] += 1; }
            self.cached_display_list_viewport = (view_w, view_h);
            self.cached_display_list_raster_scale = scale * zoom;
            self.cached_display_list_scroll = (doc.scroll_x, doc.scroll_y);
            self.cached_animation_nested_scroll.clone_from(&animation_nested_scroll);
            self.cached_paint_top = paint_top;
            self.cached_paint_bottom = paint_bottom;
            self.cached_hovered_id = doc.hovered_box;
            self.cached_layout_generation = doc.layout_generation;
            self.display_list_dirty = false;
            self.paint_only_display_list_dirty = false;
            if let Some(damage) = global_damage {
                if !damage.is_empty() {
                    global_tile_invalidation_reason = "list-damage";
                }
                for rect in damage {
                    self.tile_manager.invalidate_rect(&rect);
                }
            } else {
                global_tile_invalidation_reason = if scroll_outside_cached_band {
                    "band-rebuild-full"
                } else {
                    "list-rebuild-full"
                };
                let sample = crate::profile::is_enabled()
                    .then(|| (crate::profile::epoch(), std::time::Instant::now()));
                self.tile_manager.invalidate_all();
                if let Some((epoch, started)) = sample {
                    let elapsed = started.elapsed();
                    crate::profile::record_resource_for(
                        epoch,
                        "global-tile-invalidation",
                        &format!(
                            "tiles:{} commands:{} key_matches:{} layout_changed:{layout_changed} hover_changed:{hover_changed} scroll:{},{} band:{paint_top}-{paint_bottom}",
                            self.tile_manager.tiles.len(),
                            self.cached_display_list.as_ref().map_or(0, |list| list.commands.len()),
                            self.cached_tile_paint_key == Some(tile_paint_key),
                            doc.scroll_x, doc.scroll_y,
                        ),
                        global_tile_invalidation_reason,
                        0,
                        elapsed,
                    );
                }
            }
            self.cached_tile_paint_key = Some(tile_paint_key);

            // Rebuild compositor layer tree on layout change
            if layout_changed {
                self.compositor.build_layers(&doc.root, view_w, view_h);
            }
            if let Some(started) = build_start {
                let elapsed = started.elapsed();
                if trace_render {
                    build_ms = elapsed.as_millis();
                }
                if profile_render {
                    crate::profile::record(crate::profile::Phase::DisplayList, elapsed);
                }
            }
            rebuilt_display_list = true;
        }
        self.cached_scroll_x = doc.scroll_x;
        self.cached_scroll_y = doc.scroll_y;

        // Replay display list (cached — only rebuilt on layout/hover change)
        // Oversized convolution support uses the existing viewport raster rather
        // than allocating enormous halos or quietly shortening the blur radius.
        let filter_tiles_fit_budget = self.cached_display_list.as_ref().is_none_or(|list| {
            let tile_size = (tiles::TILE_SIZE * scale * zoom).ceil().max(1.0) as u32;
            display_list_replay::tile_filters_fit_budget(&list.commands, tile_size, tile_size, scale * zoom)
        });
        let mut used_scroll_surface = false;
        let mut used_dirty_surface = false;
        let mut segment_font_changed = false;
        let mut page_content_repainted = false;
        let mut canonical_progress_fallback = false;
        if dirty_display_list_paint_only && filter_tiles_fit_budget {
            if let Some(surface) = self.cached_content_surface.as_ref() {
                let replay_start = trace_render.then(std::time::Instant::now);
                let tile_scale = scale * zoom;
                if dirty_paint_rects.is_empty() {
                    pixmap.data_mut().copy_from_slice(surface.data());
                }
                if !dirty_paint_rects.is_empty() {
                    // Refresh the retained command band as well as its damaged
                    // pixels. A transient list leaves old opacity/image commands
                    // in the cache, resurrecting them on the next tile replay.
                    let clip_top = self.cached_paint_top;
                    let clip_bottom = self.cached_paint_bottom;
                    let animation_restore = if doc.animation_overrides.is_empty() {
                        Vec::new()
                    } else {
                        let root_font_px = doc.root_font_px();
                        crate::css::apply_animation_overrides_scoped_with_context(&mut doc.root,
                            &doc.animation_overrides, Some(&mut self.font_system), [view_w, view_h], root_font_px)
                    };
                    let font_system = Some(&mut self.font_system as *mut _);
                    let record_start = profile_render.then(std::time::Instant::now);
                    let (mut paint_list, background_positions) =
                        display_list_builder::build_display_list_with_background_positions(
                            &doc.root,
                            view_w,
                            view_h,
                            doc.scroll_x,
                            doc.scroll_y,
                            clip_top,
                            clip_bottom,
                            doc.hovered_box,
                            doc.active_box,
                            &doc.visited_urls,
                            &doc.base_url,
                            font_system,
                            &text_selection,
                            background_position::recording_samples(doc),
                            scale * zoom,
                        );
                    install_native_progress_samples(&mut paint_list, &self.native_progress_samples);
                    // Mixed resource damage can empty the pending-control set.
                    // Compare recorded payloads, not invalidation provenance.
                    canonical_progress_fallback = self.cached_display_list.as_ref().is_some_and(|before|
                        self.native_control_commands.progress_payload_changed(before, &paint_list));
                    if let Some(started) = record_start {
                        crate::profile::record(
                            crate::profile::Phase::DisplayListRecord,
                            started.elapsed(),
                        );
                    }
                    render_font_generation = None;
                    if !animation_restore.is_empty() {
                        crate::css::restore_animation_overrides(&mut doc.root, animation_restore);
                    }
                    let background_position_commands = background_position::BackgroundPositionCommands::capture(
                        doc, &paint_list, background_positions);
                    let mut segments = self
                        .use_tiles
                        .then(|| {
                            compositor::PaintSegments::from_display_list(&paint_list, view_w, doc_h)
                        })
                        .flatten();
                    if let (Some(new), Some(previous)) = (&mut segments, self.paint_segments.take())
                    {
                        let mut generation = render_font_generation_snapshot(
                            &self.font_system, &mut self.swash_cache, &mut render_font_generation);
                        let generation_before_retention = generation;
                        retain_segment_rasters_with_text_ink(
                            new,
                            previous,
                            self.cached_tile_paint_key.map(|key| key.0),
                            &mut generation,
                            &mut self.font_system,
                            &mut self.swash_cache,
                        );
                        render_font_generation = Some(generation);
                        segment_font_changed = generation != generation_before_retention;
                    }
                    // Large paint updates should composite retained layers;
                    // a clipped replay would rerasterize all static overlays.
                    let retained_layers = segments.is_some()
                        && (segment_font_changed || dirty_paint_rects.iter().any(|rect| {
                            viewport_clip_from_doc_rect(
                                *rect,
                                doc.scroll_x,
                                doc.scroll_y,
                                view_w,
                                view_h,
                            )
                            .is_some_and(|clip| clip.w * clip.h >= view_w * view_h * 0.5)
                        }));
                    // Native AA must use the same origins and surface sizes as
                    // fresh paint. Publish the new list, then use canonical
                    // tiles (only damaged ones) or the direct viewport below.
                    let cropped_replay = !retained_layers && !canonical_progress_fallback;
                    if cropped_replay {
                        pixmap.data_mut().copy_from_slice(surface.data());
                    }
                    for rect in dirty_paint_rects.iter().filter(|_| cropped_replay) {
                        if let Some(clip) = viewport_clip_from_doc_rect(
                            *rect,
                            doc.scroll_x,
                            doc.scroll_y,
                            view_w,
                            view_h,
                        ) {
                            fill_viewport_clip(pixmap, clip, tile_scale, canvas_color);
                            display_list_replay::replay_with_scroll_clip(
                                &paint_list,
                                pixmap,
                                tile_scale,
                                &mut self.font_system,
                                &mut self.swash_cache,
                                doc.scroll_x,
                                doc.scroll_y,
                                clip,
                            );
                        }
                    }
                    if segment_font_changed {
                        self.cached_content_surface = None;
                        self.retained_scroll = None;
                    }
                    self.native_control_commands =
                        NativeControlCommandIndex::build(&paint_list, segments.as_ref());
                    self.paint_segments = segments;
                    self.background_attachments = background_attachment::BackgroundAttachments::capture_with_ink(doc, &paint_list,
                        self.paint_segments.as_ref(), &mut self.font_system, &mut self.swash_cache,
                        self.scale * self.zoom.clamp(0.1, 8.0), &self.tile_manager);
                    self.cached_display_list = Some(paint_list);
                    self.cached_display_list_scroll = (doc.scroll_x, doc.scroll_y);
                    self.cached_animation_nested_scroll.clone_from(&animation_nested_scroll);
                    self.background_position_commands = background_position_commands;
                    self.cached_display_list_animation_sample.clone_from(&doc.animation_overrides);
                    #[cfg(test)]
                    { self.animation_command_test_work[1] += 1; }
                    if let Some(started) = replay_start {
                        replay_ms = started.elapsed().as_millis();
                    }
                    used_dirty_surface = cropped_replay;
                    page_content_repainted = true;
                    self.display_list_dirty = false;
                    self.paint_only_display_list_dirty = false;
                    self.dirty_paint_rects.clear();
                }
            }
        }
        #[cfg(test)]
        let native_tile_raster_before = self.bitmap_region_test_work;
        let mut native_cache_all_regional = true;
        let mut native_cache_saw_region = false;
        if dirty_paint_only
            && !used_dirty_surface
            && !canonical_progress_fallback
            && !segment_font_changed
            && (!retained_pictures_enabled || patched_native_control)
            // Cropping before rasterization changes rounded native border AA
            // relative to a canonical tile (including at integral DPR/scroll).
            // Keep the patched commands, but let the already-invalidated tiles
            // replay at their original raster origins and surface dimensions.
            && ((!patched_native_control && !background_position_patched) || !self.use_tiles || patched_native_fixed)
        {
            if let (Some(surface), Some(list)) = (
                self.cached_content_surface.as_ref(),
                self.cached_display_list.as_ref(),
            ) {
                let tile_scale = scale * zoom;
                let can_repaint_dirty = surface.width() == pixmap.width()
                    && surface.height() == pixmap.height()
                    && (self.cached_surface_scale - scale).abs() < 0.001
                    && (self.cached_surface_zoom - zoom).abs() < 0.001
                    && (self.cached_surface_scroll_x - doc.scroll_x).abs() < 0.5
                    && (self.cached_surface_scroll_y - doc.scroll_y).abs() < 0.5
                    && self.cached_surface_layout_generation == doc.layout_generation;
                if can_repaint_dirty {
                    let replay_start = trace_render.then(std::time::Instant::now);
                    {
                        let _copy = crate::profile::span(crate::profile::Phase::ContentCache);
                        pixmap.data_mut().copy_from_slice(surface.data());
                    }
                    #[cfg(test)]
                    if patched_native_control {
                        self.native_control_framebuffer_copy_bytes += surface.data().len() as u64;
                    }
                    let mut repaint_failed = false;
                    for rect in dirty_paint_rects.iter().filter(|_| !validation_overlay_restore_only) {
                        if let Some(clip) = viewport_clip_from_doc_rect(
                            *rect,
                            doc.scroll_x,
                            doc.scroll_y,
                            view_w,
                            view_h,
                        ) {
                            #[cfg(test)]
                            if patched_native_control {
                                let width = ((clip.x + clip.w) * tile_scale).ceil()
                                    - (clip.x * tile_scale).floor();
                                let height = ((clip.y + clip.h) * tile_scale).ceil()
                                    - (clip.y * tile_scale).floor();
                                let surfaces = if patched_native_fixed {
                                    1 + fixed_control_segments.len()
                                } else {
                                    1
                                };
                                self.native_control_paint_counts.1 +=
                                    (width * height) as u64 * surfaces as u64;
                            }
                            let _replay = crate::profile::span(crate::profile::Phase::DirectReplay);
                            if patched_native_fixed {
                                let left = (clip.x * tile_scale).floor().max(0.0) as i32;
                                let top = (clip.y * tile_scale).floor().max(0.0) as i32;
                                let right = (clip.right() * tile_scale)
                                    .ceil()
                                    .min(pixmap.width() as f32)
                                    as i32;
                                let bottom = (clip.bottom() * tile_scale)
                                    .ceil()
                                    .min(pixmap.height() as f32)
                                    as i32;
                                let Some(region) =
                                    tiny_skia::IntRect::from_ltrb(left, top, right, bottom)
                                else {
                                    continue;
                                };
                                let repainted = self
                                    .paint_segments
                                    .as_mut()
                                    .unwrap()
                                    .repaint_fixed_control_region(
                                        &fixed_control_segments,
                                        pixmap,
                                        region,
                                        (doc.scroll_x, doc.scroll_y),
                                        tile_scale,
                                        canvas_color,
                                        &mut self.font_system,
                                        &mut self.swash_cache,
                                    );
                                if !repainted {
                                    // Allocation failure leaves the old cache reusable;
                                    // force the original compositor for this frame.
                                    repaint_failed = true;
                                    break;
                                }
                                continue;
                            }
                            fill_viewport_clip(pixmap, clip, tile_scale, canvas_color);
                            if patched_native_control {
                                let Some(region) = control_damage_device_rect(
                                    clip,
                                    tile_scale,
                                    pixmap.width(),
                                    pixmap.height(),
                                ) else {
                                    continue;
                                };
                                let Some(mut local) = pixmap.clone_rect(region) else {
                                    repaint_failed = true;
                                    break;
                                };
                                // Natural pixel bounds avoid adding another opaque mask
                                // to the tile reference's antialiased border coverage.
                                display_list_replay::replay_tile_with_scroll_and_transform_overrides(
                                    list, &mut local, tile_scale, &mut self.font_system,
                                    &mut self.swash_cache,
                                    doc.scroll_x + region.x() as f32 / tile_scale,
                                    doc.scroll_y + region.y() as f32 / tile_scale,
                                    doc.scroll_x, doc.scroll_y,
                                    (!animation_transform_overrides.is_empty()).then_some(&animation_transform_overrides),
                                );
                                let stride = pixmap.width() as usize * 4;
                                let row_bytes = local.width() as usize * 4;
                                for (row, pixels) in
                                    local.data().chunks_exact(row_bytes).enumerate()
                                {
                                    let start = (region.y() as usize + row) * stride
                                        + region.x() as usize * 4;
                                    pixmap.data_mut()[start..start + row_bytes]
                                        .copy_from_slice(pixels);
                                }
                                continue;
                            }
                            if animation_transform_overrides.is_empty() {
                                display_list_replay::replay_with_scroll_clip(
                                    list,
                                    pixmap,
                                    tile_scale,
                                    &mut self.font_system,
                                    &mut self.swash_cache,
                                    doc.scroll_x,
                                    doc.scroll_y,
                                    clip,
                                );
                            } else {
                                // The dirty rectangle can also contain unrelated content.
                                // Repainting only the animated transform subtree after
                                // clearing it erases everything else beneath that rectangle.
                                display_list_replay::replay_with_scroll_clip_and_transform_overrides(
                                    list,
                                    pixmap,
                                    tile_scale,
                                    &mut self.font_system,
                                    &mut self.swash_cache,
                                    doc.scroll_x,
                                    doc.scroll_y,
                                    clip,
                                    &animation_transform_overrides,
                                );
                            }
                        }
                    }
                    if let Some(started) = replay_start {
                        replay_ms = started.elapsed().as_millis();
                    }
                    if repaint_failed {
                        pixmap.fill(canvas_color);
                        for &index in &fixed_control_segments {
                            self.paint_segments.as_mut().unwrap().segments[index].fixed_surface =
                                None;
                        }
                    }
                    used_dirty_surface = !repaint_failed;
                    page_content_repainted = used_dirty_surface;
                    #[cfg(test)]
                    if patched_native_control && used_dirty_surface {
                        self.native_control_paint_counts.0 += 1;
                    }
                    self.display_list_dirty = false;
                    self.dirty_paint_rects.clear();
                }
            }
        }
        // Do not shift the previous viewport bitmap as a scroll shortcut.
        //
        // The display list is already cached in document coordinates, so a
        // scroll can be replayed without rebuilding layout or re-recording the
        // list. Shifting the last viewport surface and repainting only the
        // exposed strip was faster on simple pages, but it made any stale clip,
        // text paint ownership, image/font update, or newly applied style stick
        // to the scrolled pixels. Real pages then looked correct on first paint
        // but lost/overlapped text after scrolling away and back.
        const ENABLE_SCROLL_SURFACE_SHIFT: bool = false;
        if ENABLE_SCROLL_SURFACE_SHIFT
            && !retained_pictures_enabled
            && !self.use_tiles
            && !used_dirty_surface
            && (!needs_rebuild || scroll_band_rebuild_only)
        {
            if let (Some(surface), Some(list)) = (
                self.cached_content_surface.as_ref(),
                self.cached_display_list.as_ref(),
            ) {
                let tile_scale = scale * zoom;
                let dx_px = ((doc.scroll_x - self.cached_surface_scroll_x) * tile_scale).round();
                let dy_px = ((doc.scroll_y - self.cached_surface_scroll_y) * tile_scale).round();
                let scroll_surface_reject = if surface.width() != pixmap.width()
                    || surface.height() != pixmap.height()
                {
                    Some("surface-size")
                } else if (self.cached_surface_scale - scale).abs() >= 0.001
                    || (self.cached_surface_zoom - zoom).abs() >= 0.001
                {
                    Some("scale")
                } else if dx_px.abs() >= 0.5 {
                    Some("horizontal-scroll")
                } else if dy_px.abs() < 1.0 {
                    Some("no-scroll-delta")
                } else if dy_px.abs() >= pixmap.height() as f32 {
                    Some("large-scroll-delta")
                } else if self.cached_surface_layout_generation != doc.layout_generation {
                    Some("layout-generation")
                } else if surface_hover_changed {
                    Some("hover")
                } else if editor_overlay_active && self.cached_surface_active_id != doc.active_box {
                    Some("active")
                } else if editor_overlay_active
                    && self.cached_surface_caret_visible != doc.editor.caret_visible
                {
                    Some("caret-visibility")
                } else if !self.component_registry.map.is_empty()
                    || !self.component_registry.components.is_empty()
                {
                    Some("custom-components")
                } else if doc.open_select != 0 || doc.open_picker != 0 || doc.validation_report().is_some() {
                    Some("popup")
                } else if editor_overlay_active {
                    Some("editing-overlay")
                } else {
                    None
                };
                let can_shift_surface = scroll_surface_reject.is_none();
                if can_shift_surface {
                    let replay_start = trace_render.then(std::time::Instant::now);
                    let dy_px = dy_px as i32;
                    let pm_w = pixmap.width();
                    let pm_h = pixmap.height();
                    copy_surface_shifted_y(surface.data(), pixmap.data_mut(), pm_w, pm_h, dy_px);
                    let abs_dy = dy_px.unsigned_abs().min(pixmap.height());
                    let dirty_clip = if dy_px > 0 {
                        let y_px = pixmap.height().saturating_sub(abs_dy);
                        fill_physical_rect(pixmap, 0, y_px, pixmap.width(), abs_dy, canvas_color);
                        Rect::new(
                            0.0,
                            y_px as f32 / tile_scale.max(0.001),
                            view_w,
                            abs_dy as f32 / tile_scale.max(0.001) + 2.0,
                        )
                    } else {
                        fill_physical_rect(pixmap, 0, 0, pixmap.width(), abs_dy, canvas_color);
                        Rect::new(
                            0.0,
                            0.0,
                            view_w,
                            abs_dy as f32 / tile_scale.max(0.001) + 2.0,
                        )
                    };
                    if animation_transform_overrides.is_empty() {
                        display_list_replay::replay_with_scroll_clip(
                            list,
                            pixmap,
                            tile_scale,
                            &mut self.font_system,
                            &mut self.swash_cache,
                            doc.scroll_x,
                            doc.scroll_y,
                            dirty_clip,
                        );
                    } else {
                        display_list_replay::replay_with_scroll_clip_and_transform_overrides(
                            list,
                            pixmap,
                            tile_scale,
                            &mut self.font_system,
                            &mut self.swash_cache,
                            doc.scroll_x,
                            doc.scroll_y,
                            dirty_clip,
                            &animation_transform_overrides,
                        );
                    }
                    let scrollbar_w = doc.root.style.scrollbar_width_px();
                    if scrollbar_w > 0.0 {
                        let x = pixmap
                            .width()
                            .saturating_sub((scrollbar_w * scale).ceil() as u32);
                        fill_physical_rect(
                            pixmap,
                            x,
                            0,
                            pixmap.width().saturating_sub(x),
                            pixmap.height(),
                            canvas_color,
                        );
                    }
                    if let Some(started) = replay_start {
                        replay_ms = started.elapsed().as_millis();
                    }
                    used_scroll_surface = true;
                    page_content_repainted = true;
                } else if trace_render && dy_px.abs() >= 1.0 {
                    eprintln!(
                        "[webcore render] scroll_surface_reject={} dx_px={:.0} dy_px={:.0}",
                        scroll_surface_reject.unwrap_or("unknown"),
                        dx_px,
                        dy_px,
                    );
                }
            }
        }

        let opaque_base_segment = if self.use_tiles && filter_tiles_fit_budget
            && view_w * scale * zoom >= pixmap.width() as f32
            && view_h * scale * zoom >= pixmap.height() as f32
        {
            self.paint_segments.as_ref().and_then(|segments| {
                segments.segments.iter().rposition(|segment| {
                    segment.fixed
                        && !segment.backdrop_dependent
                        && !segment.has_animated_transform(&animation_transform_overrides)
                        && segment.starts_with_opaque_viewport_base(view_w, view_h)
                })
            })
        } else {
            None
        };
        #[cfg(test)]
        let opaque_base_segment = if self.disable_opaque_occlusion {
            None
        } else {
            opaque_base_segment
        };
        if !used_dirty_surface && !used_scroll_surface && opaque_base_segment.is_none() {
            pixmap.fill(canvas_color);
        }
        if !used_dirty_surface
            && !used_scroll_surface
            && let Some(ref list) = self.cached_display_list
        {
            let replay_start = trace_render.then(std::time::Instant::now);
            self.retained_pictures.clear();
            let rasterizations_before = self
                .retained_isolated_picture
                .as_ref()
                .map_or(0, compositor::RetainedIsolatedPicture::rasterizations);
            let mut picture_reason = "page-overlay-fixed-or-viewport-guard";
            // Extraction is opt-in and precedes both tiled and direct replay.
            // Later page overlays must never be lifted beneath an exported group.
            let extracted = if retained_pictures_enabled && filter_tiles_fit_budget
                && list.fixed_commands.is_empty()
                && self.component_registry.map.is_empty()
                && self.component_registry.components.is_empty()
                && doc.open_select == 0
                && doc.open_picker == 0
                && doc.validation_report().is_none()
                && doc.focused_box == 0
                && !doc.editor.has_selection()
                && doc.editor.caret_info().is_none()
                && doc.root.style.direction != Direction::RTL
                && doc_w <= view_w
                && let Some(plan) = compositor::IsolatedPicturePlan::topmost_with_reason(
                    &list.commands,
                    &animation_transform_overrides,
                    &mut picture_reason,
                )
                && retained_picture_clear_of_root_scrollbar(
                    &plan,
                    doc.scroll_x,
                    scale,
                    zoom,
                    w,
                    doc_h > view_h,
                    doc.root.style.scrollbar_width_px(),
                )
                && doc.animation_overrides.keys().all(|id| *id == plan.node_id)
                && doc.get_node(plan.node_id).is_some_and(|node| {
                    isolated_picture_descendants_are_static(node, &doc.animation_overrides)
                })
                && let Some(mut picture) = compositor::RetainedIsolatedPicture::prepare(
                    &mut self.retained_isolated_picture,
                    &plan,
                    scale * zoom,
                    render_font_generation_snapshot(
                        &self.font_system,
                        &mut self.swash_cache,
                        &mut render_font_generation,
                    ),
                    (doc.scroll_x, doc.scroll_y),
                    &mut self.font_system,
                    &mut self.swash_cache,
                )
                && picture.is_valid()
            {
                // Export in device-scale logical coordinates: the embedder applies
                // only its chrome offset, not a second page zoom.
                for value in &mut picture.transform {
                    *value *= zoom;
                }
                let clip_width = retained_picture_root_clip_width(
                    scale,
                    w,
                    doc_h > view_h,
                    doc.root.style.scrollbar_width_px(),
                );
                let external = picture.clip.map(|rect| rect.map(|value| value * zoom));
                let clip = external.unwrap_or([0.0, 0.0, clip_width, h]);
                let x = clip[0].max(0.0);
                let y = clip[1].max(0.0);
                let right = (clip[0] + clip[2]).min(clip_width);
                let bottom = (clip[1] + clip[3]).min(h);
                picture.clip = Some([x, y, (right - x).max(0.0), (bottom - y).max(0.0)]);
                if picture.is_valid() && {
                    let cache = self.retained_isolated_picture.as_mut().unwrap();
                    cache.update_base_overlay_key((
                        doc_h,
                        if doc_h > view_h {
                            doc.root.style.scrollbar_width_px()
                        } else {
                            0.0
                        },
                        doc.root.style.scrollbar_thumb_color,
                        doc.root.style.scrollbar_track_color,
                    ));
                    cache.replay_prefix(
                        &plan,
                        pixmap,
                        (doc.scroll_x, doc.scroll_y),
                        canvas_color,
                        &mut self.font_system,
                        &mut self.swash_cache,
                    )
                } {
                    if self.retained_pictures_native {
                        self.retained_pictures.push(picture);
                        true
                    } else if accelerate::draw_pictures(pixmap, &[picture], scale) {
                        true
                    } else {
                        // Prefix copy preceded the atomic composition attempt.
                        // Restore the original base before replaying the whole list.
                        pixmap.fill(canvas_color);
                        picture_reason = "software-composition-failed";
                        false
                    }
                } else {
                    false
                }
            } else {
                false
            };
            let trace_pictures = std::env::var_os("WEBCORE_TRACE_RETAINED_PICTURES").is_some();
            if retained_pictures_enabled && (cfg!(test) || profile_render || trace_pictures) {
                let written = self
                    .retained_isolated_picture
                    .as_ref()
                    .map_or(0, compositor::RetainedIsolatedPicture::rasterizations)
                    .saturating_sub(rasterizations_before);
                self.retained_picture_counts[0] += 1;
                self.retained_picture_counts[1] +=
                    u64::from(extracted && self.retained_pictures_native);
                self.retained_picture_counts[2] += written;
                self.retained_picture_counts[3] += u64::from(extracted && written == 0);
                if extracted {
                    picture_reason = match (self.retained_pictures_native, written == 0) {
                        (true, true) => "exported-reused",
                        (true, false) => "exported-rasterized",
                        (false, true) => "software-reused",
                        (false, false) => "software-rasterized",
                    };
                } else if picture_reason == "eligible-plan" {
                    picture_reason = "post-plan-scrollbar-animation-or-raster-guard";
                }
                if trace_pictures
                    && self.retained_picture_trace_lines < 8
                    && self.retained_picture_trace_last != Some(picture_reason)
                {
                    eprintln!(
                        "[retained-picture] reason={} attempts={} exports={} rasters={} reused={}",
                        picture_reason,
                        self.retained_picture_counts[0],
                        self.retained_picture_counts[1],
                        self.retained_picture_counts[2],
                        self.retained_picture_counts[3]
                    );
                    self.retained_picture_trace_last = Some(picture_reason);
                    self.retained_picture_trace_lines += 1;
                }
            }
            if extracted {
                // Native exports or software composition handled the group once.
            } else if self.use_tiles && filter_tiles_fit_budget {
                if let Some(segments) = &mut self.paint_segments {
                    let tile_scale = scale * zoom;
                    // The opaque base overwrites every destination pixel, making
                    // all preceding segments irrelevant to this composition.
                    for (segment_index, segment) in segments
                        .segments
                        .iter_mut()
                        .enumerate()
                        .skip(opaque_base_segment.unwrap_or(0))
                    {
                        if segment.fixed {
                            // Unrelated fixed pixels must already be published,
                            // not rebuilt/refreshed during this native transaction.
                            native_cache_all_regional &= !segment.backdrop_dependent
                                && !segment.direct_image_update
                                && !segment.has_animated_transform(&animation_transform_overrides)
                                && segment.fixed_surface.as_ref().is_some_and(|surface|
                                    surface.matches(pixmap.width(), pixmap.height(), tile_scale));
                            let fixed_profiling = crate::profile::is_enabled();
                            let fixed_start = fixed_profiling.then(std::time::Instant::now);
                            let direct_update = segment.direct_image_update
                                && view_w * tile_scale >= pixmap.width() as f32
                                && view_h * tile_scale >= pixmap.height() as f32
                                && segment.starts_with_opaque_viewport_base(view_w, view_h);
                            let _direct_span = direct_update
                                .then(|| crate::profile::span(crate::profile::Phase::DirectReplay));
                            // Backdrop effects need the real destination; other fixed
                            // segments can be composited from a retained viewport layer.
                            if segment.has_animated_transform(&animation_transform_overrides)
                                || segment.backdrop_dependent
                                || direct_update
                            {
                                let _fixed_direct = fixed_profiling
                                    .then(|| crate::profile::span(crate::profile::Phase::FixedDirect));
                                segment.direct_image_update = false;
                                segment.fixed_surface = None;
                                if animation_transform_overrides.is_empty() {
                                    display_list_replay::replay_commands_with_scroll(
                                        &segment.list.commands,
                                        pixmap,
                                        tile_scale,
                                        &mut self.font_system,
                                        &mut self.swash_cache,
                                        0.0,
                                        0.0,
                                    );
                                } else {
                                    display_list_replay::replay_commands_with_scroll_and_transform_overrides(
                                        &segment.list.commands,
                                        pixmap,
                                        tile_scale,
                                        &mut self.font_system,
                                        &mut self.swash_cache,
                                        0.0,
                                        0.0,
                                        &animation_transform_overrides,
                                    );
                                }
                            } else {
                                let generation = render_font_generation_snapshot(
                                    &self.font_system,
                                    &mut self.swash_cache,
                                    &mut render_font_generation,
                                );
                                segment.refresh_fixed_surface_regions(
                                    pixmap.width(),
                                    pixmap.height(),
                                    tile_scale,
                                    generation,
                                    &animation_transform_overrides,
                                    &mut self.font_system,
                                    &mut self.swash_cache,
                                );
                                let cache_matches =
                                    segment.fixed_surface.as_ref().is_some_and(|surface| {
                                        surface.matches(pixmap.width(), pixmap.height(), tile_scale)
                                    });
                                if !cache_matches {
                                    let _fixed_build = fixed_profiling
                                        .then(|| crate::profile::span(crate::profile::Phase::FixedBuild));
                                    segment.fixed_surface = None;
                                    if let Some(mut surface) =
                                        Pixmap::new(pixmap.width(), pixmap.height())
                                    {
                                        display_list_replay::replay_commands_with_scroll(
                                            &segment.list.commands,
                                            &mut surface,
                                            tile_scale,
                                            &mut self.font_system,
                                            &mut self.swash_cache,
                                            0.0,
                                            0.0,
                                        );
                                        segment.fixed_surface =
                                            Some(compositor::FixedSurface::from_viewport(
                                                surface, tile_scale,
                                            ));
                                        if fixed_profiling {
                                            crate::profile::record_count(crate::profile::Phase::FixedFullRebuiltPixels,
                                                u64::from(pixmap.width()) * u64::from(pixmap.height()));
                                        }
                                    }
                                }
                                if let Some(surface) = &segment.fixed_surface {
                                    let _fixed_composite = fixed_profiling
                                        .then(|| crate::profile::span(crate::profile::Phase::FixedComposite));
                                    if fixed_profiling {
                                        crate::profile::record_count(crate::profile::Phase::FixedCompositePixels,
                                            surface.composite_pixel_count());
                                    }
                                    surface.composite(pixmap);
                                } else {
                                    let _fixed_direct = fixed_profiling
                                        .then(|| crate::profile::span(crate::profile::Phase::FixedDirect));
                                    display_list_replay::replay_commands_with_scroll(
                                        &segment.list.commands,
                                        pixmap,
                                        tile_scale,
                                        &mut self.font_system,
                                        &mut self.swash_cache,
                                        0.0,
                                        0.0,
                                    );
                                }
                            }
                            if let Some(started) = fixed_start {
                                crate::profile::record(
                                    crate::profile::Phase::FixedReplay,
                                    started.elapsed(),
                                );
                            }
                            continue;
                        }
                        segment.tiles.doc_width = doc_w.max(view_w);
                        segment.tiles.doc_height = doc_h.max(view_h);
                        let needed = segment.tiles.update_viewport(
                            Rect::new(doc.scroll_x, doc.scroll_y, view_w, view_h),
                            tile_scale,
                        );
                        for (tx, ty) in needed {
                            let tile_sample = crate::profile::is_enabled().then(|| {
                                let physical_size =
                                    (tiles::TILE_SIZE * tile_scale).ceil().max(1.0) as u32;
                                let reason = match segment.tiles.tiles.get(&(tx, ty)) {
                                    None => "missing",
                                    Some(tile)
                                        if tile.pixmap.width() != physical_size
                                            || tile.pixmap.height() != physical_size =>
                                    {
                                        "scale-resize"
                                    }
                                    Some(tile) if tile.dirty => "dirty",
                                    Some(_) => "clean",
                                };
                                (crate::profile::epoch(), reason, physical_size)
                            });
                            if segment.tiles.ensure_tile(tx, ty) {
                                let tile_profile_start =
                                    crate::profile::is_enabled().then(std::time::Instant::now);
                                let mut regional_replay = false;
                                if let Some(tile) = segment.tiles.tiles.get_mut(&(tx, ty)) {
                                    #[cfg(test)]
                                    { self.animation_command_test_work[3] += 1; }
                                    #[cfg(test)]
                                    let cleared = tiles::regional_clear_pixels_for_test();
                                    let regional = animation_transform_overrides.is_empty()
                                        && replay_bitmap_tile_region(&segment.list, tile, tile_scale,
                                            tiny_skia::Color::TRANSPARENT, &mut self.font_system,
                                            &mut self.swash_cache, (doc.scroll_x, doc.scroll_y));
                                    regional_replay = regional;
                                    native_cache_all_regional &= regional;
                                    native_cache_saw_region |= regional;
                                    #[cfg(test)]
                                    {
                                        self.bitmap_region_test_work[0] += u64::from(regional);
                                        self.bitmap_region_test_work[1] += tiles::regional_clear_pixels_for_test() - cleared;
                                        if !regional { self.bitmap_region_test_work[2] += u64::from(tile.pixmap.width()) * u64::from(tile.pixmap.height()); }
                                    }
                                    if !regional {
                                        tile.pixmap.fill(tiny_skia::Color::TRANSPARENT);
                                        display_list_replay::replay_tile_with_scroll_and_transform_overrides(
                                            &segment.list,
                                            &mut tile.pixmap,
                                            tile_scale,
                                            &mut self.font_system,
                                            &mut self.swash_cache,
                                            tx as f32 * tiles::TILE_SIZE,
                                            ty as f32 * tiles::TILE_SIZE,
                                            doc.scroll_x,
                                            doc.scroll_y,
                                            (!animation_transform_overrides.is_empty())
                                                .then_some(&animation_transform_overrides),
                                        );
                                    }
                                }
                                segment.tiles.mark_clean(tx, ty);
                                if let Some(started) = tile_profile_start {
                                    let elapsed = started.elapsed();
                                    crate::profile::record(
                                        retained_tile_replay_phase(regional_replay, native_only_regional_replay),
                                        elapsed,
                                    );
                                    if let Some((epoch, reason, physical_size)) = tile_sample {
                                        crate::profile::record_resource_for(
                                            epoch,
                                            "segment-tile",
                                            &format!(
                                                "segment:{segment_index} tile:{tx},{ty} commands:{} scroll:{},{} scale:{tile_scale}",
                                                segment.list.commands.len(), doc.scroll_x, doc.scroll_y,
                                            ),
                                            if regional_replay && native_only_regional_replay { "native-control-region" }
                                            else if regional_replay { "bitmap-region" } else { reason },
                                            (physical_size as usize)
                                                .saturating_mul(physical_size as usize)
                                                .saturating_mul(4),
                                            elapsed,
                                        );
                                    }
                                }
                            }
                        }
                        segment.tiles.evict_distant();
                        segment.tiles.composite_over(
                            pixmap,
                            doc.scroll_x,
                            doc.scroll_y,
                            tile_scale,
                        );
                    }
                } else {
                    self.tile_manager.doc_width = doc_w.max(view_w);
                    self.tile_manager.doc_height = doc_h.max(view_h);
                    let tile_scale = scale * zoom;
                    let needed_tiles = self.tile_manager.update_viewport(
                        Rect::new(doc.scroll_x, doc.scroll_y, view_w, view_h),
                        tile_scale,
                    );
                    for (tx, ty) in needed_tiles {
                        let tile_sample = crate::profile::is_enabled().then(|| {
                            let physical_size =
                                (tiles::TILE_SIZE * tile_scale).ceil().max(1.0) as u32;
                            let reason = match self.tile_manager.tiles.get(&(tx, ty)) {
                                None => "missing",
                                Some(tile)
                                    if tile.pixmap.width() != physical_size
                                        || tile.pixmap.height() != physical_size =>
                                {
                                    "scale-resize"
                                }
                                Some(tile) if tile.dirty => global_tile_invalidation_reason,
                                Some(_) => "clean",
                            };
                            (crate::profile::epoch(), reason, physical_size)
                        });
                        let needs_tile = self.tile_manager.ensure_tile(tx, ty);
                        if needs_tile {
                            let tile_profile_start =
                                crate::profile::is_enabled().then(std::time::Instant::now);
                            let mut regional_replay = false;
                            if let Some(tile) = self.tile_manager.tiles.get_mut(&(tx, ty)) {
                                #[cfg(test)]
                                { self.animation_command_test_work[3] += 1; }
                                #[cfg(test)]
                                let cleared = tiles::regional_clear_pixels_for_test();
                                let regional = animation_transform_overrides.is_empty()
                                    && replay_bitmap_tile_region(list, tile, tile_scale, canvas_color,
                                        &mut self.font_system, &mut self.swash_cache, (doc.scroll_x, doc.scroll_y));
                                regional_replay = regional;
                                native_cache_all_regional &= regional;
                                native_cache_saw_region |= regional;
                                #[cfg(test)]
                                {
                                    self.bitmap_region_test_work[0] += u64::from(regional);
                                    self.bitmap_region_test_work[1] += tiles::regional_clear_pixels_for_test() - cleared;
                                    if !regional { self.bitmap_region_test_work[2] += u64::from(tile.pixmap.width()) * u64::from(tile.pixmap.height()); }
                                }
                                if !regional {
                                    tile.pixmap.fill(canvas_color);
                                    let tile_scroll_x = tx as f32 * tiles::TILE_SIZE;
                                    let tile_scroll_y = ty as f32 * tiles::TILE_SIZE;
                                    display_list_replay::replay_tile_with_scroll_and_transform_overrides(
                                        list,
                                        &mut tile.pixmap,
                                        tile_scale,
                                        &mut self.font_system,
                                        &mut self.swash_cache,
                                        tile_scroll_x,
                                        tile_scroll_y,
                                        doc.scroll_x,
                                        doc.scroll_y,
                                        (!animation_transform_overrides.is_empty())
                                            .then_some(&animation_transform_overrides),
                                    );
                                }
                                tile.dirty = false;
                                tile.bitmap_damage = None;
                            }
                            if let Some(started) = tile_profile_start {
                                let elapsed = started.elapsed();
                                crate::profile::record(
                                    retained_tile_replay_phase(regional_replay, native_only_regional_replay),
                                    elapsed,
                                );
                                if let Some((epoch, reason, physical_size)) = tile_sample {
                                    crate::profile::record_resource_for(
                                        epoch,
                                        "global-tile",
                                        &format!(
                                            "tile:{tx},{ty} commands:{} scroll:{},{} scale:{tile_scale} invalidation:{global_tile_invalidation_reason}",
                                            list.commands.len(), doc.scroll_x, doc.scroll_y,
                                        ),
                                        if regional_replay && native_only_regional_replay { "native-control-region" }
                                        else if regional_replay { "bitmap-region" } else { reason },
                                        (physical_size as usize)
                                            .saturating_mul(physical_size as usize)
                                            .saturating_mul(4),
                                        elapsed,
                                    );
                                }
                            }
                        }
                    }
                    self.tile_manager.evict_distant();
                    let composite_profile_start =
                        crate::profile::is_enabled().then(std::time::Instant::now);
                    self.tile_manager
                        .composite_to(pixmap, doc.scroll_x, doc.scroll_y, tile_scale);
                    if let Some(started) = composite_profile_start {
                        crate::profile::record(
                            crate::profile::Phase::TileComposite,
                            started.elapsed(),
                        );
                    }
                }
            } else {
                let direct_profile_start =
                    crate::profile::is_enabled().then(std::time::Instant::now);
                // The scroll offset is applied HERE, at replay, which is what makes
                // one cached list serve every scroll position.
                if animation_transform_overrides.is_empty() {
                    display_list_replay::replay_with_scroll(
                        list,
                        pixmap,
                        scale * zoom,
                        &mut self.font_system,
                        &mut self.swash_cache,
                        doc.scroll_x,
                        doc.scroll_y,
                    );
                } else {
                    display_list_replay::replay_with_scroll_and_transform_overrides(
                        list,
                        pixmap,
                        scale * zoom,
                        &mut self.font_system,
                        &mut self.swash_cache,
                        doc.scroll_x,
                        doc.scroll_y,
                        &animation_transform_overrides,
                    );
                }
                if let Some(started) = direct_profile_start {
                    crate::profile::record(crate::profile::Phase::DirectReplay, started.elapsed());
                }
            }
            page_content_repainted = true;
            if let Some(started) = replay_start {
                replay_ms = started.elapsed().as_millis();
            }
        }
        let should_cache_content_surface = page_content_repainted
            && (!transform_only_animation_frame || !used_dirty_surface)
            && !(self.retained_pictures_software
                && !self.retained_pictures_native
                && doc.focused_box == 0);
        #[cfg(test)]
        if patched_native_control && page_content_repainted && !used_dirty_surface {
            self.native_control_paint_counts.0 += 1;
            self.native_control_paint_counts.1 +=
                (self.bitmap_region_test_work[1] - native_tile_raster_before[1])
                    + (self.bitmap_region_test_work[2] - native_tile_raster_before[2]);
        }
        if should_cache_content_surface {
            let cache_start = crate::profile::is_enabled().then(std::time::Instant::now);
            #[cfg(test)]
            native_cache_roi_tests::after_paint(&mut self.font_system);
            let tiled_native_roi = native_cache_roi_input && native_cache_all_regional
                && native_cache_saw_region && !rebuilt_display_list && !segment_font_changed
                && native_font_scope_before == Some(crate::layout::inline_layout::font_cache_scope(&self.font_system))
                && self.cached_content_surface.as_ref().is_some_and(|surface|
                    surface.width() == pixmap.width() && surface.height() == pixmap.height());
            #[cfg(test)]
            let tiled_native_roi = tiled_native_roi && !native_cache_roi_tests::force_full();
            if patched_native_control && used_dirty_surface || tiled_native_roi {
                if let Some(surface) = self.cached_content_surface.as_mut() {
                    for rect in &dirty_paint_rects {
                        if let Some(clip) = viewport_clip_from_doc_rect(
                            *rect,
                            doc.scroll_x,
                            doc.scroll_y,
                            view_w,
                            view_h,
                        ) && let Some(region) = control_damage_device_rect(
                            clip,
                            scale * zoom,
                            pixmap.width(),
                            pixmap.height(),
                        ) {
                            let copied_bytes = replace_pixmap_region(surface, pixmap, region);
                            #[cfg(test)]
                            {
                                self.native_control_framebuffer_copy_bytes += copied_bytes;
                                self.native_control_cache_copy_work[0] += copied_bytes;
                            }
                            #[cfg(not(test))]
                            let _ = copied_bytes;
                        }
                    }
                }
            } else {
                #[cfg(test)]
                let full_copy_before = self.native_control_cache_copy_work[1];
                self.cache_content_surface(pixmap);
                #[cfg(test)]
                if patched_native_control {
                    self.native_control_framebuffer_copy_bytes +=
                        self.native_control_cache_copy_work[1] - full_copy_before;
                }
            }
            let reuse_bounds = reuse_render_animation_bounds
                && !rebuilt_display_list
                && doc.layout_generation == animation_bounds_generation
                && (doc.scroll_x, doc.scroll_y) == animation_bounds_scroll
                && self.cached_display_list_animation_sample == doc.animation_overrides
                && self.cached_tile_paint_key.map(|key| key.0) == Some(font_generation)
                && render_font_generation_snapshot(&self.font_system, &mut self.swash_cache,
                    &mut render_font_generation) == font_generation;
            #[cfg(test)]
            let reuse_bounds = reuse_bounds && !RENDER_ANIMATION_BOUNDS_REFERENCE.with(|flag| flag.get());
            let rects = if reuse_bounds {
                #[cfg(test)]
                RENDER_ANIMATION_BOUNDS_REUSES.with(|count| count.set(count.get() + 1));
                render_animation_rects
            } else if doc.animation_overrides.is_empty() {
                Vec::new()
            } else {
                animation_override_rects_for_document(doc, &doc.animation_overrides, view_w, view_h)
            };
            self.cached_surface_animation_rects = rects.into_iter().map(|(_, rect)| rect).collect();
            self.cached_surface_animation_sample = doc.animation_overrides.clone();
            if let Some(started) = cache_start {
                crate::profile::record(crate::profile::Phase::ContentCache, started.elapsed());
            }
            self.cached_surface_scale = scale;
            self.cached_surface_zoom = zoom;
            self.cached_surface_scroll_x = doc.scroll_x;
            self.cached_surface_scroll_y = doc.scroll_y;
            self.cached_surface_layout_generation = doc.layout_generation;
            self.cached_surface_hovered_id = doc.hovered_box;
            self.cached_surface_active_id = doc.active_box;
            self.cached_surface_caret_visible = doc.editor.caret_visible;
        }
        if page_content_repainted {
            self.ordinary_hover_paint_pending = false;
            self.dynamic_bitmap_paint_pending = false;
            self.dynamic_bitmap_damage_batch = None;
            self.native_control_damage_batch = None;
            #[cfg(test)]
            { self.animation_command_test_work[2] += 1; }
            self.dirty_paint_rects.clear();
            self.paint_only_display_list_dirty = false;
        }
        if page_content_repainted
            && let Some(ref list) = self.cached_display_list
            && !list.fixed_commands.is_empty()
        {
            let fixed_start = crate::profile::is_enabled().then(std::time::Instant::now);
            let _fixed_direct = fixed_start.is_some()
                .then(|| crate::profile::span(crate::profile::Phase::FixedDirect));
            if animation_transform_overrides.is_empty() {
                display_list_replay::replay_commands_with_scroll(
                    &list.fixed_commands,
                    pixmap,
                    scale * zoom,
                    &mut self.font_system,
                    &mut self.swash_cache,
                    0.0,
                    0.0,
                );
            } else {
                display_list_replay::replay_commands_with_scroll_and_transform_overrides(
                    &list.fixed_commands,
                    pixmap,
                    scale * zoom,
                    &mut self.font_system,
                    &mut self.swash_cache,
                    0.0,
                    0.0,
                    &animation_transform_overrides,
                );
            }
            if let Some(started) = fixed_start {
                crate::profile::record(crate::profile::Phase::FixedReplay, started.elapsed());
            }
        }
        // Paint custom components on top of the display list
        if !self.component_registry.map.is_empty() || !self.component_registry.components.is_empty()
        {
            self.paint_custom_components(
                &doc.root,
                pixmap,
                doc.scroll_x,
                doc.scroll_y,
                scale * zoom,
            );
        }
        if doc.open_select != 0 {
            if let Some(sel_node) = doc.get_node(doc.open_select)
                && let Some(popup) = doc.select_popup()
            {
                self.scale = scale * zoom;
                self.draw_select_dropdown(
                    sel_node,
                    pixmap,
                    doc.scroll_x,
                    doc.scroll_y,
                    doc.dropdown_hover_idx,
                    &popup,
                );
            }
        }
        // The colour picker sits on the SAME overlay surface as the dropdown,
        // drawn after the page for the same reason: a popup is not in the flow
        // and must paint over whatever it covers.
        if doc.open_picker != 0 {
            self.scale = scale * zoom;
            self.draw_color_picker(doc, pixmap, doc.scroll_x, doc.scroll_y);
        }
        self.scale = scale * zoom;
        self.painted_validation_overlay =
            self.draw_validation_overlay(doc, pixmap, (view_w, view_h));
        if doc.editor.caret_visible {
            if let Some((caret_id, caret_local)) = doc.editor.caret_info() {
                if !doc.editor.read_only
                    || crate::dom::is_in_contenteditable_by_id(&doc.root, caret_id)
                {
                    self.scale = scale * zoom;
                    self.draw_caret(
                        &doc.root,
                        pixmap,
                        doc.scroll_x,
                        doc.scroll_y,
                        caret_id,
                        caret_local,
                    );
                }
            }
        }
        if let Some(node) = doc.get_node(doc.focused_box)
            && doc.editor.caret_visible
            && node.input_cursor == node.input_sel_anchor
            && (node.tag == "textarea"
                || (node.tag == "input" && crate::types::is_text_input(node)))
            && !doc.is_actually_disabled(doc.focused_box)
        {
            let initial_font_px = ComputedStyle::INITIAL_FONT_SIZE_PX;
            let root_font_px = doc
                .root
                .style
                .font_size_px(initial_font_px, initial_font_px);
            let control_metrics = self.layout_engine().control_font_metrics(&node.style);
            let typography = display_list_builder::native_control_typography(
                node,
                &node.style,
                root_font_px,
                root_font_px,
                native_control_text_rect(node).w,
                &control_metrics,
            );
            let font_px = typography.font_size;
            let value = crate::types::input_value(node);
            let password = node
                .attributes
                .get("type")
                .is_some_and(|kind| kind.eq_ignore_ascii_case("password"));
            let displayed = |text: &str| {
                if password {
                    text.chars().map(|_| '\u{2022}').collect::<String>()
                } else {
                    display_list_builder::apply_text_transform(text, typography.text_transform)
                }
            };
            let prefix = displayed(&value.chars().take(node.input_cursor).collect::<String>());
            let value = displayed(&value);
            let mut measure = |text: &str| {
                crate::layout::inline_layout::measure_text_width_fs_attrs_features(
                    &mut self.font_system,
                    text,
                    font_px,
                    cosmic_text::Weight(typography.font_weight),
                    match typography.font_style {
                        1 => cosmic_text::Style::Italic,
                        2 => cosmic_text::Style::Oblique,
                        _ => cosmic_text::Style::Normal,
                    },
                    scale * zoom,
                    &typography.font_family,
                    crate::layout::inline_layout::stretch_from_percent(typography.font_stretch),
                    typography.font_features.as_deref(),
                ) + typography.letter_spacing * text.chars().count().saturating_sub(1) as f32
                    + typography.word_spacing * text.chars().filter(|ch| *ch == ' ').count() as f32
            };
            let advance = if typography.layout.is_some() {
                0.0
            } else {
                measure(&prefix)
            };
            let value_width = if typography.layout.is_some() || prefix == value {
                advance
            } else {
                measure(&value)
            };
            let rect = native_control_text_rect(node);
            let rtl = node.style.direction == crate::types::Direction::RTL;
            let alignment = match node.style.text_align {
                crate::types::TextAlign::Center => 0.5,
                crate::types::TextAlign::Right => 1.0,
                crate::types::TextAlign::Start if rtl => 1.0,
                crate::types::TextAlign::End if !rtl => 1.0,
                _ => 0.0,
            };
            let indent = display_list_builder::native_control_text_indent(node, font_px,
                root_font_px, rect.w, &control_metrics);
            let text_x = rect.x
                + if typography.layout.is_some() {
                    0.0
                } else {
                    (rect.w - value_width).max(0.0) * alignment
                }
                + indent * if rtl { -1.0 } else { 1.0 };
            let line_height = typography.used_line_height(
                &mut self.font_system,
                node.tag == "input"
                    && crate::types::input_uses_minimum_normal_line_height(
                        node.attributes.get("type").map_or("text", String::as_str),
                    ),
            );
            let (cursor_x, cursor_y) = display_list_replay::painted_control_cursor(
                &mut self.font_system,
                &value,
                prefix.chars().count(),
                &typography,
                line_height,
                scale * zoom,
            )
            .unwrap_or((advance, 0.0));
            let caret_x = (text_x + cursor_x - node.layout.scroll_left).clamp(
                rect.x,
                (rect.right() - NATIVE_CONTROL_CARET_WIDTH_PX).max(rect.x),
            ) - doc.scroll_x;
            let text_y = if node.tag == "textarea" {
                rect.y
            } else {
                rect.y + (rect.h - line_height) / 2.0
            };
            let caret_top = text_y + cursor_y - node.layout.scroll_top;
            let clipped_top = caret_top.max(rect.y);
            let caret_h = ((caret_top + line_height).min(rect.bottom()) - clipped_top).max(0.0);
            let caret_y = clipped_top - doc.scroll_y;
            let color = node.style.caret_color.unwrap_or(node.style.color);
            let mut paint = Paint::default();
            paint.set_color(color.to_tiny_skia());
            if let Some(caret) =
                SkRect::from_xywh(caret_x, caret_y, NATIVE_CONTROL_CARET_WIDTH_PX, caret_h)
            {
                pixmap.fill_rect(
                    caret,
                    &paint,
                    Transform::from_scale(scale * zoom, scale * zoom),
                    None,
                );
            }
        }
        self.scale = scale;
        let scrollbar_w = doc.root.style.scrollbar_width_px();
        if doc_h > view_h && scrollbar_w > 0.0 && !doc.viewport_y_scroll_locked() {
        let (default_thumb, default_track) = crate::types::scrollbar_hit::default_scrollbar_colors();
        let thumb_col = doc
                .root
                .style
                .scrollbar_thumb_color
                .unwrap_or(default_thumb);
            let track_col = doc
                .root
                .style
                .scrollbar_track_color
                .unwrap_or(default_track);
            let track_h = h;
            let (thumb_h, thumb_y, _) = crate::types::scrollbar_hit::viewport_scrollbar_thumb(
                track_h,
                view_h,
                doc_h,
                doc.scroll_y,
            );
            let track_x = w - scrollbar_w;
            let ts = Transform::from_scale(self.scale, self.scale);
            let mut paint = Paint::default();
            paint.set_color(track_col.to_tiny_skia());
            if let Some(r) = SkRect::from_xywh(track_x, 0.0, scrollbar_w, track_h) {
                pixmap.fill_rect(r, &paint, ts, None);
            }
            paint.set_color(thumb_col.to_tiny_skia());
            if let Some(path) = rounded_rect_path(
                track_x + 1.0,
                thumb_y + 1.0,
                (scrollbar_w - 2.0).max(1.0),
                thumb_h - 2.0,
                3.0,
            ) {
                pixmap.fill_path(&path, &paint, FillRule::Winding, ts, None);
            }
        }
        if let Some(started) = render_start {
            let commands = self
                .cached_display_list
                .as_ref()
                .map(|list| list.commands.len() + list.fixed_commands.len())
                .unwrap_or(0);
            eprintln!(
                "[webcore render] total={}ms build={}ms replay={}ms rebuilt={} scroll_surface={} dirty_surface={} commands={} layout_changed={} hover_changed={} dirty={} scroll_band={} scroll=({:.1},{:.1})",
                started.elapsed().as_millis(),
                build_ms,
                replay_ms,
                rebuilt_display_list,
                used_scroll_surface,
                used_dirty_surface,
                commands,
                layout_changed,
                hover_changed,
                self.display_list_dirty,
                scroll_outside_cached_band,
                doc.scroll_x,
                doc.scroll_y,
            );
        }
        if transform_only_animation_frame && used_dirty_surface {
            // Transform-only CSS animations are composited from the retained
            // unanimated page surface. Do not overwrite that base surface with
            // the current animated sample, or the next frame has to erase the
            // previous sample before drawing the new one and marquee/ticker
            // animations visibly crawl or leave stale strips.
            return;
        }
    }

    fn cache_content_surface(&mut self, pixmap: &Pixmap) {
        if self.cached_content_surface.as_ref().is_none_or(|surface| {
            surface.width() != pixmap.width() || surface.height() != pixmap.height()
        }) {
            self.cached_content_surface = Pixmap::new(pixmap.width(), pixmap.height());
            #[cfg(test)]
            if self.cached_content_surface.is_some() { self.native_control_cache_copy_work[2] += 1; }
        }
        if let Some(surface) = self.cached_content_surface.as_mut() {
            surface.data_mut().copy_from_slice(pixmap.data());
            #[cfg(test)]
            { self.native_control_cache_copy_work[1] += pixmap.data().len() as u64; }
        }
    }

    fn draw_text_run(
        &mut self,
        text: &str,
        x: f32,
        y: f32,
        font_px: f32,
        line_h: f32,
        weight: FontWeight,
        font_style: FontStyle,
        font_family: &str,
        color: CTextColor,
        pixmap: &mut Pixmap,
        mask: Option<&Mask>,
    ) -> f32 {
        self.draw_text_run_ex(
            text,
            x,
            y,
            font_px,
            line_h,
            weight,
            font_style,
            font_family,
            100.0,
            &[],
            color,
            pixmap,
            mask,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_text_run_ex(
        &mut self,
        text: &str,
        x: f32,
        y: f32,
        font_px: f32,
        line_h: f32,
        weight: FontWeight,
        font_style: FontStyle,
        font_family: &str,
        font_stretch: f32,
        variation: &[(String, f32)],
        color: CTextColor,
        pixmap: &mut Pixmap,
        mask: Option<&Mask>,
    ) -> f32 {
        if text.is_empty() || font_px <= 0.0 || self.scale <= 0.0 {
            return 0.0;
        }
        let sc = self.scale;
        let phys_px = font_px * sc;
        let phys_lh = (line_h * sc).max(1.0);
        let metrics = Metrics::new(phys_px, phys_lh);
        let resolved = resolve_css_family(&self.font_system, font_family);
        let family = resolved.as_family();
        let ct_w = weight_from_style(weight, variation);
        let ct_s = match font_style {
            FontStyle::Italic => CTextStyle::Italic,
            FontStyle::Oblique => CTextStyle::Oblique,
            FontStyle::Normal => CTextStyle::Normal,
        };
        let ct_stretch = stretch_from_percent(font_stretch);
        let attrs = Attrs::new()
            .weight(ct_w)
            .style(ct_s)
            .stretch(ct_stretch)
            .family(family);
        if self.shape_buf.is_none() {
            self.shape_buf = Some(Buffer::new(&mut self.font_system, metrics));
        }
        let mut buf = self.shape_buf.take().unwrap();
        buf.set_metrics(&mut self.font_system, metrics);
        buf.set_size(&mut self.font_system, None, Some((phys_lh + 4.0).max(1.0)));
        buf.set_text(&mut self.font_system, text, &attrs, Shaping::Advanced, None);
        buf.shape_until_scroll(&mut self.font_system, false);
        let mut phys_advance = 0.0f32;
        for run in buf.layout_runs() {
            if run.line_w > phys_advance {
                phys_advance = run.line_w;
            }
        }
        let logical_advance = phys_advance / sc;
        let phys_x = x * sc;
        let phys_y = y * sc;
        let color_a = color.a() as u32;
        if mask.is_none() {
            let pix_w = pixmap.width() as i32;
            let pix_h = pixmap.height() as i32;
            let stride = pix_w as usize;
            let pixels = pixmap.pixels_mut();
            buf.draw(
                &mut self.font_system,
                &mut self.swash_cache,
                color,
                |gx, gy, gw, gh, gc| {
                    let ga = gc.a();
                    if ga == 0 {
                        return;
                    }
                    let eff_a = ga as u32 * color_a / 255;
                    if eff_a == 0 {
                        return;
                    }
                    let bx = phys_x as i32 + gx;
                    let by = phys_y as i32 + gy;
                    let sa = eff_a;
                    let ia = 255 - sa;
                    let pr = gc.r() as u32 * sa / 255;
                    let pg = gc.g() as u32 * sa / 255;
                    let pb = gc.b() as u32 * sa / 255;
                    for dy in 0..gh as i32 {
                        let py = by + dy;
                        if py < 0 || py >= pix_h {
                            continue;
                        }
                        let row = py as usize * stride;
                        for dx in 0..gw as i32 {
                            let px = bx + dx;
                            if px < 0 || px >= pix_w {
                                continue;
                            }
                            let dst = &mut pixels[row + px as usize];
                            let r = (pr + dst.red() as u32 * ia / 255) as u8;
                            let g = (pg + dst.green() as u32 * ia / 255) as u8;
                            let b = (pb + dst.blue() as u32 * ia / 255) as u8;
                            let a = (sa + dst.alpha() as u32 * ia / 255) as u8;
                            if let Some(p) = tiny_skia::PremultipliedColorU8::from_rgba(r, g, b, a)
                            {
                                *dst = p;
                            }
                        }
                    }
                },
            );
        } else {
            buf.draw(
                &mut self.font_system,
                &mut self.swash_cache,
                color,
                |gx, gy, gw, gh, gc| {
                    let eff_a = (gc.a() as u32 * color_a / 255) as u8;
                    if eff_a == 0 {
                        return;
                    }
                    if let Some(rect) = SkRect::from_xywh(
                        phys_x + gx as f32,
                        phys_y + gy as f32,
                        gw as f32,
                        gh as f32,
                    ) {
                        let mut paint = Paint::default();
                        paint.set_color_rgba8(gc.r(), gc.g(), gc.b(), eff_a);
                        paint.anti_alias = true;
                        pixmap.fill_rect(rect, &paint, Transform::identity(), mask);
                    }
                },
            );
        }
        self.shape_buf = Some(buf);
        logical_advance
    }

    fn stroke_rect(
        &self,
        pixmap: &mut Pixmap,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: [u8; 4],
        width: f32,
        mask: Option<&Mask>,
    ) {
        let mut paint = Paint::default();
        paint.set_color_rgba8(color[0], color[1], color[2], color[3]);
        let ts = Transform::from_scale(self.scale, self.scale);
        let mut pb = PathBuilder::new();
        pb.move_to(x, y);
        pb.line_to(x + w, y);
        pb.line_to(x + w, y + h);
        pb.line_to(x, y + h);
        pb.close();
        if let Some(path) = pb.finish() {
            let mut stroke = Stroke::default();
            stroke.width = width;
            pixmap.stroke_path(&path, &paint, &stroke, ts, mask);
        }
    }

    fn paint_custom_components(
        &self,
        node: &WebCore,
        pixmap: &mut Pixmap,
        sx: f32,
        sy: f32,
        scale: f32,
    ) {
        // Trait-based component — same coordinate contract as legacy: logical coords, scale passed separately
        if let Some(component) = self.component_registry.get_component(&node.tag) {
            let r = &node.layout.content_rect;
            component.paint(node, pixmap, r.x - sx, r.y - sy, r.w, r.h, scale);
        }
        // Legacy callback-based component
        else if let Some(callbacks) = self.component_registry.map.get(&node.tag) {
            let r = &node.layout.content_rect;
            (callbacks.paint)(node, pixmap, r.x - sx, r.y - sy, r.w, r.h, scale);
        }
        for child in &node.children {
            self.paint_custom_components(child, pixmap, sx, sy, scale);
        }
    }

    pub(crate) const TEXT_CARET_STROKE_WIDTH: f32 = 1.5;

    fn draw_caret(
        &mut self,
        root: &WebCore,
        pixmap: &mut Pixmap,
        sx: f32,
        sy: f32,
        caret_node_id: u32,
        caret_local: usize,
    ) {
        if let Some((owner, offset)) = crate::layout::hit_test::caret_layout_owner(root, caret_node_id, caret_local) {
            self.draw_caret_in_box(owner, pixmap, sx, sy, offset);
        }
    }

    fn draw_caret_in_box(
        &mut self,
        node: &WebCore,
        pixmap: &mut Pixmap,
        sx: f32,
        sy: f32,
        caret_local: usize,
    ) {
        let flat = collect_flat_text(node);
        let root_font_px = self.layout_engine_inner.root_font_px;
        let font_px = node.layout.inline_runs.iter().filter(|run| {
            run.text_offset <= caret_local
                && caret_local <= run.text_offset.saturating_add(run.length)
        }).max_by_key(|run| run.text_offset).and_then(|run| run.metrics)
            .map_or_else(|| node.style.font_size_px(root_font_px, root_font_px), |metrics| metrics.font_size);
        let segment = if let Some(line) = crate::layout::hit_test::caret_line_for_offset(
            &node.layout.line_cache, caret_local,
        ) {
            let cx = crate::layout::hit_test::get_caret_x(
                &flat, &node.layout.inline_runs, line, caret_local,
            );
            node.layout.caret_segment(line, cx, line.height.max(font_px))
        } else {
            let extent = crate::layout::inline_layout::strut_line_height(
                self.layout_engine(), node, font_px, root_font_px, 0.0,
            );
            let rect = node.layout.inline_flow_geometry().map_or(node.layout.content_rect,
                |geometry| geometry.logical_content);
            let line = LayoutLine {
                x: if node.style.direction == Direction::RTL { rect.right() } else { rect.x },
                y: rect.y, height: extent, ..Default::default()
            };
            node.layout.caret_segment(&line, line.x, extent)
        };
        let [(x1, y1), (x2, y2)] = segment.map(|(x, y)| (x - sx, y - sy));
        let col = node.style.caret_color.unwrap_or(node.style.color);
        let mut paint = Paint::default();
        paint.set_color(col.to_tiny_skia());
        let mut stroke = Stroke::default();
        stroke.width = Self::TEXT_CARET_STROKE_WIDTH;
        if let Some(path) = line_path(x1, y1, x2, y2) {
            pixmap.stroke_path(
                &path, &paint, &stroke, Transform::from_scale(self.scale, self.scale), None,
            );
        }
    }

    /// The open colour picker: the palette, over the page.
    ///
    /// Geometry comes from `Document::picker_rect`, which the hit test also
    /// uses — one source, so a click cannot land on a swatch the paint drew
    /// somewhere else.
    fn draw_color_picker(
        &mut self,
        doc: &crate::types::Document,
        pixmap: &mut Pixmap,
        sx: f32,
        sy: f32,
    ) {
        let Some((px, py, pw, ph)) = doc.picker_rect(doc.open_picker) else {
            return;
        };
        let (x, y) = (px - sx, py - sy);
        let ts = tiny_skia::Transform::from_scale(self.scale, self.scale);
        let mut paint = tiny_skia::Paint::default();
        paint.anti_alias = true;

        // A card under the swatches: the popup has to read as a surface of its
        // own, not as colours floating on the page.
        let inset = crate::types::PickerKind::FRAME_INSET_PX;
        paint.set_color_rgba8(250, 250, 250, 255);
        if let Some(r) =
            tiny_skia::Rect::from_xywh(x - inset, y - inset, pw + inset * 2.0, ph + inset * 2.0)
        {
            pixmap.fill_rect(r, &paint, ts, None);
        }
        paint.set_color_rgba8(150, 150, 150, 255);
        if let Some(r) =
            tiny_skia::Rect::from_xywh(x - inset, y - inset, pw + inset * 2.0, ph + inset * 2.0)
        {
            pixmap.stroke_path(
                &tiny_skia::PathBuilder::from_rect(r),
                &paint,
                &tiny_skia::Stroke {
                    width: 1.0,
                    ..Default::default()
                },
                ts,
                None,
            );
        }

        // A calendar is the same popup with a different face: the card above
        // is already drawn, so only the contents differ.
        let calendar_mode = matches!(
            doc.picker_kind(doc.open_picker),
            Some(crate::types::PickerKind::Calendar | crate::types::PickerKind::Month)
        );
        if calendar_mode {
            self.draw_calendar(doc, pixmap, x, y);
        }
        if let Some((tx, ty, _, _)) = doc.time_picker_rect(doc.open_picker) {
            let (x, y) = (tx - sx, ty - sy);
            if let Some(draft) = doc.picker_time.as_ref() {
                let row = crate::widgets::TimePicker::ROW;
                let column_width =
                    crate::widgets::Calendar::width() / crate::widgets::TimePicker::COLUMNS as f32;
                let font_px = row * 0.55;
                let parts = draft.parts();
                for column in 0..crate::widgets::TimePicker::COLUMNS {
                    let left = x + column as f32 * column_width;
                    if column == draft.active {
                        paint.set_color_rgba8(210, 230, 255, 255);
                        if let Some(rect) =
                            SkRect::from_xywh(left, y + row * 2.0, column_width, row)
                        {
                            pixmap.fill_rect(rect, &paint, ts, None);
                        }
                    }
                    let value = if column == 3 {
                        format!("{:03}", parts[column])
                    } else {
                        format!("{:02}", parts[column])
                    };
                    for (index, label) in [
                        crate::widgets::TimePicker::LABELS[column],
                        "+",
                        value.as_str(),
                        "-",
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        self.draw_text_run(
                            label,
                            left + column_width * 0.1,
                            y + row * index as f32 + row * 0.2,
                            font_px,
                            row,
                            FontWeight::Normal,
                            FontStyle::Normal,
                            "sans-serif",
                            CTextColor::rgb(30, 30, 30),
                            pixmap,
                            None,
                        );
                    }
                }
                for (index, label) in ["Clear", "Done"].into_iter().enumerate() {
                    let color = if index == 1
                        && !doc
                            .time_picker_value(doc.open_picker)
                            .is_some_and(|value| doc.picker_value_allowed(doc.open_picker, &value))
                    {
                        CTextColor::rgb(140, 140, 140)
                    } else {
                        CTextColor::rgb(30, 30, 30)
                    };
                    self.draw_text_run(
                        label,
                        x + index as f32 * column_width * 2.0 + column_width * 0.1,
                        y + row * 4.2,
                        font_px,
                        row,
                        FontWeight::Normal,
                        FontStyle::Normal,
                        "sans-serif",
                        color,
                        pixmap,
                        None,
                    );
                }
            }
            return;
        }
        if calendar_mode {
            return;
        }

        let cell = crate::widgets::PALETTE_CELL;
        let cols = crate::widgets::PALETTE_COLUMNS;
        for (i, (r, g, b)) in crate::widgets::PALETTE.iter().enumerate() {
            let cx = x + (i % cols) as f32 * cell;
            let cy = y + (i / cols) as f32 * cell;
            paint.set_color_rgba8(*r, *g, *b, 255);
            // Inset by a pixel so each swatch is separated — a grid of touching
            // colours reads as one smear.
            if let Some(rect) =
                tiny_skia::Rect::from_xywh(cx + 1.0, cy + 1.0, cell - 2.0, cell - 2.0)
            {
                pixmap.fill_rect(rect, &paint, ts, None);
            }
        }
    }

    /// The month grid of an open date picker.
    ///
    /// Geometry is `widgets::Calendar`'s, which the hit test also uses — one
    /// source, so a click cannot land on a day the paint drew elsewhere.
    fn draw_calendar(&mut self, doc: &crate::types::Document, pixmap: &mut Pixmap, x: f32, y: f32) {
        const MONTHS: [&str; 12] = [
            "January",
            "February",
            "March",
            "April",
            "May",
            "June",
            "July",
            "August",
            "September",
            "October",
            "November",
            "December",
        ];
        // Monday first, matching `first_weekday`'s zero.
        const DAYS: [&str; 7] = ["M", "T", "W", "T", "F", "S", "S"];

        let (year, month, selected) = doc.picker_month(doc.open_picker);
        let first = crate::widgets::first_weekday(year, month);
        let count = crate::widgets::days_in_month(year, month);
        let cell = crate::widgets::Calendar::CELL;
        let font_px = 12.0;

        if let Some(height) = doc.calendar_picker_height(doc.open_picker) {
            self.draw_text_run(
                "Clear",
                x + cell,
                y + height - cell + 4.0,
                font_px,
                font_px,
                crate::types::FontWeight::Normal,
                crate::types::FontStyle::Normal,
                "sans-serif",
                CTextColor::rgba(30, 30, 30, 255),
                pixmap,
                None,
            );
        }

        let month_mode = doc.picker_kind(doc.open_picker) == Some(crate::types::PickerKind::Month);
        let caption = if month_mode {
            year.to_string()
        } else {
            format!("{} {year}", MONTHS[(month as usize - 1).min(11)])
        };
        self.draw_text_run(
            &caption,
            x + cell,
            y + 6.0,
            font_px,
            font_px,
            crate::types::FontWeight::Bold,
            crate::types::FontStyle::Normal,
            "sans-serif",
            CTextColor::rgba(30, 30, 30, 255),
            pixmap,
            None,
        );
        for (label, left) in [
            ("<", x),
            (">", x + crate::widgets::Calendar::width() - cell),
        ] {
            self.draw_text_run(
                label,
                left + cell / 3.0,
                y + 6.0,
                font_px,
                font_px,
                crate::types::FontWeight::Bold,
                crate::types::FontStyle::Normal,
                "sans-serif",
                CTextColor::rgba(30, 30, 30, 255),
                pixmap,
                None,
            );
        }
        if month_mode {
            let selected_month = doc
                .find_webcore(doc.open_picker)
                .map(crate::types::input_value)
                .and_then(|value| {
                    crate::html::temporal::month_parts(&value).map(|(y, m)| (y.to_owned(), m))
                })
                .filter(|(y, _)| y.parse::<i32>().ok() == Some(year))
                .map(|(_, m)| m);
            let width =
                crate::widgets::Calendar::width() / crate::widgets::MonthGrid::COLUMNS as f32;
            let row_height = crate::widgets::MonthGrid::ROW_HEIGHT;
            let ts = tiny_skia::Transform::from_scale(self.scale, self.scale);
            for (i, label) in MONTHS.iter().enumerate() {
                let cx = x + (i % crate::widgets::MonthGrid::COLUMNS) as f32 * width;
                let cy = y
                    + crate::widgets::Calendar::HEADER
                    + (i / crate::widgets::MonthGrid::COLUMNS) as f32 * row_height;
                let allowed =
                    doc.picker_value_allowed(doc.open_picker, &format!("{year:04}-{:02}", i + 1));
                let selected = selected_month == Some(i as u32 + 1);
                if selected {
                    let mut paint = tiny_skia::Paint::default();
                    paint.set_color_rgba8(0, 120, 215, 255);
                    if let Some(rect) = tiny_skia::Rect::from_xywh(
                        cx + 1.0,
                        cy + 1.0,
                        width - 2.0,
                        row_height - 2.0,
                    ) {
                        pixmap.fill_rect(rect, &paint, ts, None);
                    }
                }
                self.draw_text_run(
                    &label[..3],
                    cx + 6.0,
                    cy + (row_height - font_px) / 2.0,
                    font_px,
                    font_px,
                    crate::types::FontWeight::Normal,
                    crate::types::FontStyle::Normal,
                    "sans-serif",
                    if selected {
                        CTextColor::rgba(255, 255, 255, 255)
                    } else if !allowed {
                        CTextColor::rgba(150, 150, 150, 255)
                    } else {
                        CTextColor::rgba(30, 30, 30, 255)
                    },
                    pixmap,
                    None,
                );
            }
            return;
        }
        for (i, d) in DAYS.iter().enumerate() {
            self.draw_text_run(
                d,
                x + i as f32 * cell + cell / 2.0 - 3.0,
                y + 24.0,
                font_px,
                font_px,
                crate::types::FontWeight::Normal,
                crate::types::FontStyle::Normal,
                "sans-serif",
                CTextColor::rgba(120, 120, 120, 255),
                pixmap,
                None,
            );
        }

        let ts = tiny_skia::Transform::from_scale(self.scale, self.scale);
        let mut paint = tiny_skia::Paint::default();
        paint.anti_alias = true;
        for day in 1..=count {
            let index = first + day as usize - 1;
            let cx = x + (index % 7) as f32 * cell;
            let cy = y + crate::widgets::Calendar::HEADER + (index / 7) as f32 * cell;
            let candidate = doc.calendar_value(doc.open_picker, year, month, day);
            let allowed = candidate
                .as_ref()
                .is_some_and(|value| doc.picker_value_allowed(doc.open_picker, value));
            let selected_week = doc.find_webcore(doc.open_picker).is_some_and(|node| {
                node.attributes
                    .get("type")
                    .is_some_and(|kind| kind.eq_ignore_ascii_case("week"))
                    && candidate.as_deref() == Some(crate::types::input_value(node).as_str())
            });
            let mut ink = CTextColor::rgba(30, 30, 30, 255);
            if !allowed {
                ink = CTextColor::rgba(150, 150, 150, 255);
            }
            if selected == Some(day) || selected_week {
                paint.set_color_rgba8(0, 120, 215, 255);
                if let Some(r) =
                    tiny_skia::Rect::from_xywh(cx + 1.0, cy + 1.0, cell - 2.0, cell - 2.0)
                {
                    pixmap.fill_rect(r, &paint, ts, None);
                }
                ink = CTextColor::rgba(255, 255, 255, 255);
            }
            let label = day.to_string();
            // Nudged for the width of a two-digit day, so the column reads
            // straight rather than drifting after the 9th.
            let dx = if day < 10 {
                cell / 2.0 - 3.0
            } else {
                cell / 2.0 - 6.0
            };
            self.draw_text_run(
                &label,
                cx + dx,
                cy + 4.0,
                font_px,
                font_px,
                crate::types::FontWeight::Normal,
                crate::types::FontStyle::Normal,
                "sans-serif",
                ink,
                pixmap,
                None,
            );
        }
    }

    fn draw_select_dropdown(
        &mut self,
        node: &WebCore,
        pixmap: &mut Pixmap,
        sx: f32,
        sy: f32,
        hovered_index: i32,
        popup: &crate::types::select_popup::SelectPopup<'_>,
    ) {
        use crate::types::select_popup::SELECT_POPUP_PADDING;
        let rect = Rect::new(
            popup.rect.x - sx,
            popup.rect.y - sy,
            popup.rect.w,
            popup.rect.h,
        );
        let Some(bounds) = SkRect::from_xywh(rect.x, rect.y, rect.w, rect.h) else {
            return;
        };
        let transform = Transform::from_scale(self.scale, self.scale);
        let mut paint = Paint::default();
        let background = if node.style.background_color.a > 0 {
            node.style.background_color
        } else {
            Color::WHITE
        };
        paint.set_color(background.to_tiny_skia());
        pixmap.fill_path(
            &PathBuilder::from_rect(bounds),
            &paint,
            FillRule::Winding,
            transform,
            None,
        );
        self.stroke_rect(
            pixmap,
            rect.x,
            rect.y,
            rect.w,
            rect.h,
            [180, 180, 180, 255],
            1.0,
            None,
        );
        let Some(mut clip) = tiny_skia::Mask::new(pixmap.width(), pixmap.height()) else {
            return;
        };
        clip.fill_path(
            &PathBuilder::from_rect(bounds),
            FillRule::Winding,
            false,
            transform,
        );
        let selected = crate::html::forms::selected_index(node);
        for row in &popup.rows {
            let y = rect.y + SELECT_POPUP_PADDING + row.top - popup.scroll;
            if y + row.height <= rect.y || y >= rect.bottom() {
                continue;
            }
            let is_group = row.index.is_none();
            let is_selected = row.index.is_some_and(|i| i as i32 == selected);
            let is_hovered = row.index.is_some_and(|i| i as i32 == hovered_index) && !row.disabled;
            let row_color = if is_selected {
                Color::rgba(66, 133, 244, 255)
            } else if is_hovered {
                Color::rgba(229, 239, 255, 255)
            } else {
                row.node.style.background_color
            };
            paint.set_color(row_color.to_tiny_skia());
            if let Some(row_rect) =
                SkRect::from_xywh(rect.x + 1.0, y, (rect.w - 2.0).max(0.0), row.height)
            {
                pixmap.fill_rect(row_rect, &paint, transform, Some(&clip));
            }
            let text = if is_group {
                row.node
                    .attributes
                    .get("label")
                    .cloned()
                    .unwrap_or_default()
            } else {
                crate::renderer::display_list_builder::option_label(row.node)
            };
            let mut color = if is_selected {
                Color::WHITE
            } else {
                row.node.style.color
            };
            if row.disabled {
                color.a = (color.a as f32 * 0.5) as u8;
            }
            let font_px = popup.font_px;
            display_list_replay::draw_text_cmd_features(
                pixmap,
                &mut self.font_system,
                &mut self.swash_cache,
                self.scale,
                rect.x + SELECT_POPUP_PADDING * 2.0,
                y + (row.height - font_px * 1.2) / 2.0,
                &text,
                if row.node.style.font_family.is_empty() {
                    &node.style.font_family
                } else {
                    &row.node.style.font_family
                },
                font_px,
                if is_group {
                    FontWeight::Bold
                } else {
                    row.node.style.font_weight
                }.value(),
                match row.node.style.font_style {
                    FontStyle::Normal => 0,
                    FontStyle::Italic => 1,
                    FontStyle::Oblique => 2,
                },
                row.node.style.font_stretch,
                font_px * 1.2,
                &color,
                &display_list::TextDecoration::default(),
                0.0,
                0.0,
                false,
                Some(&clip),
                row.node.style.shaping_font_features().as_deref(),
                row.node.style.font_synthesis(),
            );
        }
    }
}

fn configure_generic_font_families(font_system: &mut FontSystem) {
    fn installed_name(db: &fontdb::Database, candidates: &[&str]) -> Option<String> {
        candidates.iter().find_map(|candidate| {
            db.faces()
                .flat_map(|face| face.families.iter())
                .find(|(name, _)| name.eq_ignore_ascii_case(candidate))
                .map(|(name, _)| name.clone())
        })
    }

    let db = font_system.db_mut();
    if db
        .query(&fontdb::Query {
            families: &[cosmic_text::Family::Serif],
            ..fontdb::Query::default()
        })
        .is_none()
    {
        if let Some(name) = installed_name(
            db,
            &[
                "Times New Roman",
                "Georgia",
                "Liberation Serif",
                "Noto Serif",
                "DejaVu Serif",
                "Times",
            ],
        ) {
            db.set_serif_family(name);
        }
    }
    if db
        .query(&fontdb::Query {
            families: &[cosmic_text::Family::SansSerif],
            ..fontdb::Query::default()
        })
        .is_none()
    {
        if let Some(name) = installed_name(
            db,
            &[
                "Arial",
                "Helvetica",
                "Segoe UI",
                "Liberation Sans",
                "Noto Sans",
                "DejaVu Sans",
                "Open Sans",
            ],
        ) {
            db.set_sans_serif_family(name);
        }
    }
    if db
        .query(&fontdb::Query {
            families: &[cosmic_text::Family::Monospace],
            ..fontdb::Query::default()
        })
        .is_none()
    {
        if let Some(name) = installed_name(
            db,
            &[
                "Menlo",
                "Consolas",
                "Liberation Mono",
                "Noto Sans Mono",
                "DejaVu Sans Mono",
                "Courier New",
            ],
        ) {
            db.set_monospace_family(name);
        }
    }
}

fn rect_path(x: f32, y: f32, w: f32, h: f32) -> Option<tiny_skia::Path> {
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let mut pb = PathBuilder::new();
    pb.move_to(x, y);
    pb.line_to(x + w, y);
    pb.line_to(x + w, y + h);
    pb.line_to(x, y + h);
    pb.close();
    pb.finish()
}
fn rounded_rect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    rounded_rect_path_corners(x, y, w, h, r, r, r, r)
}
fn rounded_rect_path_corners(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    tl: f32,
    tr: f32,
    br: f32,
    bl: f32,
) -> Option<tiny_skia::Path> {
    let max_r = (w / 2.0).min(h / 2.0);
    let tl = tl.min(max_r);
    let tr = tr.min(max_r);
    let br = br.min(max_r);
    let bl = bl.min(max_r);
    if tl <= 0.0 && tr <= 0.0 && br <= 0.0 && bl <= 0.0 {
        return rect_path(x, y, w, h);
    }
    let k = 0.5522848_f32;
    let mut pb = PathBuilder::new();
    pb.move_to(x + tl, y);
    pb.line_to(x + w - tr, y);
    if tr > 0.0 {
        pb.cubic_to(
            x + w - tr + tr * k,
            y,
            x + w,
            y + tr - tr * k,
            x + w,
            y + tr,
        );
    }
    pb.line_to(x + w, y + h - br);
    if br > 0.0 {
        pb.cubic_to(
            x + w,
            y + h - br + br * k,
            x + w - br + br * k,
            y + h,
            x + w - br,
            y + h,
        );
    }
    pb.line_to(x + bl, y + h);
    if bl > 0.0 {
        pb.cubic_to(
            x + bl - bl * k,
            y + h,
            x,
            y + h - bl + bl * k,
            x,
            y + h - bl,
        );
    }
    pb.line_to(x, y + tl);
    if tl > 0.0 {
        pb.cubic_to(x, y + tl - tl * k, x + tl - tl * k, y, x + tl, y);
    }
    pb.close();
    pb.finish()
}
fn line_path(x1: f32, y1: f32, x2: f32, y2: f32) -> Option<tiny_skia::Path> {
    let mut pb = PathBuilder::new();
    pb.move_to(x1, y1);
    pb.line_to(x2, y2);
    pb.finish()
}

impl Default for Renderer {
    fn default() -> Self {
        Self::new()
    }
}

pub fn draw_inspect_overlay(
    node: &WebCore,
    pixmap: &mut Pixmap,
    scroll_x: f32,
    scroll_y: f32,
    scale: f32,
) {
    let fill_rect =
        |pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: u8, g: u8, b: u8, a: u8| {
            if w <= 0.0 || h <= 0.0 {
                return;
            }
            let mut paint = tiny_skia::Paint::default();
            paint.set_color_rgba8(r, g, b, a);
            if let Some(rect) =
                tiny_skia::Rect::from_xywh(x * scale, y * scale, w * scale, h * scale)
            {
                pm.fill_rect(rect, &paint, Transform::identity(), None);
            }
        };
    let m = node.layout.margin_rect;
    let b = node.layout.border_rect;
    let p = node.layout.padding_rect;
    let c = node.layout.content_rect;
    let sx = scroll_x;
    let sy = scroll_y;
    fill_rect(pixmap, m.x - sx, m.y - sy, m.w, b.y - m.y, 255, 152, 0, 80);
    fill_rect(
        pixmap,
        m.x - sx,
        b.y + b.h - sy,
        m.w,
        (m.y + m.h) - (b.y + b.h),
        255,
        152,
        0,
        80,
    );
    fill_rect(pixmap, m.x - sx, b.y - sy, b.x - m.x, b.h, 255, 152, 0, 80);
    fill_rect(
        pixmap,
        b.x + b.w - sx,
        b.y - sy,
        (m.x + m.w) - (b.x + b.w),
        b.h,
        255,
        152,
        0,
        80,
    );
    fill_rect(
        pixmap,
        p.x - sx,
        p.y - sy,
        p.w,
        c.y - p.y,
        128,
        200,
        120,
        80,
    );
    fill_rect(
        pixmap,
        p.x - sx,
        c.y + c.h - sy,
        p.w,
        (p.y + p.h) - (c.y + c.h),
        128,
        200,
        120,
        80,
    );
    fill_rect(
        pixmap,
        p.x - sx,
        c.y - sy,
        c.x - p.x,
        c.h,
        128,
        200,
        120,
        80,
    );
    fill_rect(
        pixmap,
        c.x + c.w - sx,
        c.y - sy,
        (p.x + p.w) - (c.x + c.w),
        c.h,
        128,
        200,
        120,
        80,
    );
    fill_rect(pixmap, c.x - sx, c.y - sy, c.w, c.h, 100, 150, 255, 60);
}
