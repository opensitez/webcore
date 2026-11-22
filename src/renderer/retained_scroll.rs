//! Opt-in retained raster for one independent rectangular scroll pane.

use super::{Renderer, display_list_builder, display_list_replay};
use super::display_list::{DisplayList, PaintCmd};
use crate::types::{Display, Document, Overflow, Position, Rect, WebCore};
use accelerate::{CroppedLayerFrame, RgbaSurface};
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use tiny_skia::Pixmap;

pub(super) struct RetainedScroll {
    key: u64,
    node_id: u32,
    base: Pixmap,
    scrollbar_clips: DisplayList,
    texture: RgbaSurface,
    rect: Rect,
    visible: Rect,
    mask: Option<RgbaSurface>,
}

impl RetainedScroll {
    pub(super) fn memory_bytes(&self) -> usize {
        self.texture.pixels().len() + self.base.data().len()
            + self.mask.as_ref().map_or(0, |mask| mask.pixels().len())
    }
}

fn intersection(a: Rect, b: Rect) -> Rect {
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    Rect::new(x, y, (a.right().min(b.right()) - x).max(0.0),
        (a.bottom().min(b.bottom()) - y).max(0.0))
}

fn scroll_clip_list(root: &WebCore, id: u32, rect: Rect, viewport: Rect) -> Option<(Rect, DisplayList)> {
    fn path<'a>(node: &'a WebCore, id: u32, result: &mut Vec<&'a WebCore>) -> bool {
        result.push(node);
        if node.node_id == id || node.children.iter().any(|child| path(child, id, result)) { return true; }
        result.pop();
        false
    }
    let mut ancestors = Vec::new();
    if !path(root, id, &mut ancestors) { return None; }
    let root_font = root.style.font_size_px(16.0, 16.0);
    let mut visible = intersection(rect, viewport);
    let mut list = DisplayList::new();
    for node in ancestors {
        if unsafe_effect(node) || (node.node_id != id
            && (node.layout.scroll_left != 0.0 || node.layout.scroll_top != 0.0)) { return None; }
        if node.used_display() == Display::Contents { continue; }
        let clips = node.has_paint_containment()
            || !matches!(node.style.box_.overflow_x, Overflow::Visible)
            || !matches!(node.style.box_.overflow_y, Overflow::Visible);
        if clips {
            let font = node.style.font_size_px(root_font, root_font);
            let clip = crate::css::overflow_clip_rect_for_node(node, 0.0, 0.0, font, root_font);
            let (radius, radius_y) = crate::css::overflow_clip_radii_for_node(node, font, root_font);
            visible = intersection(visible, clip);
            list.push(PaintCmd::PushClip { rect: clip, radius, radius_y });
        }
    }
    if visible.w <= 0.0 || visible.h <= 0.0 { return None; }
    let clips = list.commands.len();
    list.push(PaintCmd::FillRect { rect: visible, color: crate::types::Color::WHITE,
        radius: [0.0; 4], radius_y: [0.0; 4] });
    for _ in 0..clips { list.push(PaintCmd::PopClip); }
    Some((visible, list))
}

fn intersects(a: Rect, b: Rect) -> bool {
    a.w > 0.0 && a.h > 0.0 && b.w > 0.0 && b.h > 0.0
        && a.x < b.right() && a.right() > b.x && a.y < b.bottom() && a.bottom() > b.y
}

fn unsafe_effect(node: &WebCore) -> bool {
    !node.style.effects.transform.is_empty() && node.style.effects.transform != "none"
        || node.style.effects.opacity != 1.0
        || !node.style.rare().filter.is_empty() && node.style.rare().filter != "none"
        || !node.style.rare().mask_image_url.is_empty()
        || node.style.rare().mask_image_set_source.is_some()
        || !node.style.rare().additional_mask_images.is_empty()
        || node.style.effects.clip_path.is_set()
        || node.style.box_.clip_rect.is_some()
}

fn choose_pane(root: &WebCore, viewport: Rect) -> Option<u32> {
    fn walk(node: &WebCore, viewport: Rect, blocked: bool, best: &mut Option<(u32, f32)>) {
        if node.used_display() == Display::None || !node.style.text.visibility || node.style.effects.opacity == 0.0 {
            return;
        }
        let blocked = blocked || unsafe_effect(node);
        let rect = node.layout.content_rect;
        if !blocked && matches!(node.style.box_.overflow_y, Overflow::Auto | Overflow::Scroll)
            && node.layout.scroll_height > rect.h + 32.0
            && rect.w > 100.0 && rect.h > 100.0
            && intersects(rect, viewport)
            && best.is_none_or(|(_, area)| rect.w * rect.h > area)
        {
            *best = Some((node.node_id, rect.w * rect.h));
        }
        for child in &node.children { walk(child, viewport, blocked, best); }
    }
    let mut best = None;
    walk(root, viewport, false, &mut best);
    best.map(|(id, _)| id)
}

fn eligible_subtree(node: &WebCore) -> bool {
    if node.used_display() == Display::None { return true; }
    if matches!(node.style.box_.position, Position::Fixed | Position::Sticky)
        || matches!(node.tag.as_str(), "video" | "canvas" | "iframe" | "frame")
        || node.shows_nested_document()
        || node.shadow_root.is_some()
        || node.svg_document.is_some() || node.tag == "svg"
        || unsupported_attachment(node)
        || (matches!(node.style.box_.overflow_y, Overflow::Auto | Overflow::Scroll)
            && node.layout.scroll_height > node.layout.content_rect.h + 1.0)
    { return false; }
    node.children.iter().all(eligible_subtree)
}

fn unsupported_attachment(node: &WebCore) -> bool {
    use crate::types::{BackgroundAttachment, GradientType};
    let style = &node.style;
    let paint = |source: Option<&str>| crate::css::paint_function::is_paint_source(source);
    (style.background.background_attachment != BackgroundAttachment::Scroll
        && (!style.background.background_image_url.is_empty() || style.background.gradient_type != GradientType::None
            || paint(style.rare().background_image_source.as_deref())
            || (style.background.background_attachment == BackgroundAttachment::Local && style.background.background_color.a > 0)))
        || style.rare().additional_background_layers.iter().any(|layer|
            layer.attachment != BackgroundAttachment::Scroll
                && (!layer.image_url.is_empty() || layer.gradient_type != GradientType::None
                    || paint(layer.image_source.as_deref())
                    || (layer.attachment == BackgroundAttachment::Local && style.background.background_color.a > 0)))
}

#[test]
fn background_attachment_retained_pane_guard_is_limited_to_affected_paint() {
    let doc = crate::parse_html("<div id=plain style='background:red'></div>\
        <div id=fixed style='background-image:linear-gradient(red,blue);background-attachment:fixed'></div>\
        <div id=local style='background:red;background-attachment:local'></div>\
        <div id=empty style='background-attachment:local'></div>");
    let node = |id| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap();
    assert!(eligible_subtree(node("plain")));
    assert!(!eligible_subtree(node("fixed")));
    assert!(!eligible_subtree(node("local")));
    assert!(eligible_subtree(node("empty")), "an attachment keyword with no paint needs no guard");
}

fn no_overlapping_siblings(root: &WebCore, id: u32, rect: Rect) -> bool {
    let ancestors = crate::css::build_hover_chain(root, id);
    fn walk(node: &WebCore, id: u32, rect: Rect, ancestors: &std::collections::HashSet<u32>) -> bool {
        if node.node_id == id || node.used_display() == Display::None || !node.style.text.visibility
            || node.style.effects.opacity == 0.0 { return true; }
        if !ancestors.contains(&node.node_id) && intersects(node.layout.border_rect, rect) { return false; }
        node.children.iter().all(|child| walk(child, id, rect, ancestors))
    }
    walk(root, id, rect, &ancestors)
}

fn content_key(doc: &Document, scale: f32, width: f32, height: f32, pane: u32) -> u64 {
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    doc.layout_generation.hash(&mut hash);
    // `paint()` images are drawn into the texture.
    doc.paint_images().map(|images| images.epoch()).hash(&mut hash);
    doc.hovered_box.hash(&mut hash);
    doc.active_box.hash(&mut hash);
    scale.to_bits().hash(&mut hash);
    width.to_bits().hash(&mut hash);
    height.to_bits().hash(&mut hash);
    fn walk(node: &WebCore, pane: u32, hash: &mut impl Hasher) {
        node.node_id.hash(hash);
        (Arc::as_ptr(&node.style) as usize).hash(hash);
        node.text.hash(hash);
        for value in [node.layout.border_rect.x, node.layout.border_rect.y,
            node.layout.border_rect.w, node.layout.border_rect.h] { value.to_bits().hash(hash); }
        if node.node_id != pane {
            node.layout.scroll_left.to_bits().hash(hash);
            node.layout.scroll_top.to_bits().hash(hash);
        }
        node.image_data.as_ref().map(|data| Arc::as_ptr(data) as usize).hash(hash);
        node.children.len().hash(hash);
        for child in &node.children { walk(child, pane, hash); }
    }
    walk(&doc.root, pane, &mut hash);
    hash.finish()
}

impl Renderer {
    #[cfg(test)]
    pub(crate) fn retained_scroll_pixels_for_test(&self) -> Option<Arc<Vec<u8>>> {
        self.retained_scroll.as_ref().map(|cache| cache.texture.pixels().clone())
    }

    #[cfg(test)]
    pub(crate) fn prime_retained_scroll_for_test(&mut self, doc: &Document, target: &mut Pixmap) -> bool {
        self.render_retained_scroll(doc, target, 1.0)
    }

    pub(crate) fn set_retained_scroll_native(&mut self, enabled: bool) {
        self.retained_scroll_native = enabled;
    }

    pub(crate) fn take_retained_scroll_layer(&mut self) -> Option<super::RetainedScrollLayer> {
        self.retained_scroll_layer.take()
    }

    pub(super) fn render_retained_scroll(&mut self, doc: &Document, target: &mut Pixmap, scale: f32) -> bool {
        self.retained_scroll_layer = None;
        if self.zoom != 1.0
            || doc.focused_box != 0 || doc.editor.has_selection() || !doc.top_layer.is_empty()
            || !doc.animation_overrides.is_empty() || doc.scroll_x != 0.0 || doc.scroll_y != 0.0
            || !scale.is_finite() || scale <= 0.0
        { self.retained_scroll = None; return false; }
        let width = target.width() as f32 / scale;
        let height = target.height() as f32 / scale;
        // An exported pane can cover the bottom viewport overlay.
        if doc.cached_scroll_width() > width && doc.root.style.scrollbar_width_px() > 0.0
            && !doc.viewport_x_scroll_locked()
        { return false; }
        let Some(id) = choose_pane(&doc.root, Rect::new(0.0, 0.0, width, height)) else { return false; };
        let Some(node) = doc.get_box_by_id(id) else { return false; };
        let mut rect = node.layout.content_rect;
        rect.x += node.scrollbar_gutter_widths().0;
        rect.w = node.scrollport_content_width();
        if !node.text.trim().is_empty()
            || unsupported_attachment(node)
            || !node.style.before_content.is_empty() || !node.style.after_content.is_empty()
            || !node.layout.line_cache.is_empty() || !node.layout.inline_runs.is_empty()
            || node.children.iter().any(|child| child.tag == "anonymous-block" || !child.text.trim().is_empty())
            || node.layout.padding_rect != node.layout.content_rect
            || node.children.iter().any(|child| !eligible_subtree(child))
            || !no_overlapping_siblings(&doc.root, id, rect)
            || node.layout.scroll_left != 0.0
        {
            if std::env::var_os("WEBCORE_TRACE_RENDER").is_some() {
                eprintln!("[retained-scroll] declined pane={id} own-lines={} children-safe={} siblings-safe={}",
                    node.layout.line_cache.len(), node.children.iter().all(eligible_subtree),
                    no_overlapping_siblings(&doc.root, id, rect));
            }
            self.retained_scroll = None;
            return false;
        }
        let Some((visible, clip_list)) = scroll_clip_list(&doc.root, id, rect,
            Rect::new(0.0, 0.0, width, height)) else { return false; };
        if [rect.x, rect.y, rect.w, visible.x, visible.y, visible.w, visible.h].iter()
            .any(|value| (value * scale - (value * scale).round()).abs() > 0.00001) {
            return false;
        }
        let source_w = (rect.w * scale).ceil() as u32;
        let source_h = (node.layout.scroll_height * scale).ceil() as u32;
        if source_w == 0 || source_h == 0 || source_h > 16384
            || u64::from(source_w) * u64::from(source_h) > 24 * 1024 * 1024
        { return false; }
        let key = content_key(doc, scale, width, height, id);
        if self.retained_scroll.as_ref().is_none_or(|cache| cache.key != key || cache.node_id != id) {
            let _profile = crate::profile::span(crate::profile::Phase::RetainedScrollBuild);
            let Some(mut pixels) = Pixmap::new(source_w, source_h) else { return false; };
            let mut content = node.clone();
            content.layout.scroll_left = 0.0;
            content.layout.scroll_top = 0.0;
            let style = Arc::make_mut(&mut content.style);
            style.box_.display = Display::Contents;
            style.font.font_size = doc.root.style.font.font_size.clone();
            // The texture is replayed at the device scale (`scale` below), so
            // it is built at that raster scale: `paint()` images are then
            // requested at the main build's size and ratio, one cache entry.
            let list = display_list_builder::build_display_list_full_at_scale(
                &content, (width, height), (0.0, 0.0), doc.hovered_box, doc.active_box,
                &doc.visited_urls, &doc.base_url, Some(&mut self.font_system), scale, doc.paint_images());
            display_list_replay::replay_with_scroll(&list, &mut pixels, scale,
                &mut self.font_system, &mut self.swash_cache, rect.x, rect.y);
            let Ok(texture) = RgbaSurface::new(Arc::new(pixels.take()), source_w, source_h) else { return false; };
            let Some(mut viewport_mask) = Pixmap::new(target.width(), target.height()) else { return false; };
            display_list_replay::replay_with_text(&clip_list, &mut viewport_mask, scale,
                &mut self.font_system, &mut self.swash_cache);
            let Some(mut mask_pixels) = Pixmap::new((visible.w * scale).round() as u32,
                (visible.h * scale).round() as u32) else { return false; };
            let left = (visible.x * scale).round() as usize;
            let top = (visible.y * scale).round() as usize;
            let row_bytes = mask_pixels.width() as usize * 4;
            for (row, destination) in mask_pixels.data_mut().chunks_exact_mut(row_bytes).enumerate() {
                let start = ((top + row) * viewport_mask.width() as usize + left) * 4;
                destination.copy_from_slice(&viewport_mask.data()[start..start + row_bytes]);
            }
            let mask = if mask_pixels.pixels().iter().all(|pixel| pixel.alpha() == 255) {
                None
            } else {
                let width = mask_pixels.width();
                let height = mask_pixels.height();
                let Ok(mask) = RgbaSurface::new(Arc::new(mask_pixels.take()), width, height) else { return false; };
                Some(mask)
            };
            let mut base_root = doc.root.clone();
            let Some(base_pane) = crate::dom::find_box_mut(&mut base_root, id) else { return false; };
            base_pane.children.clear();
            base_pane.layout.line_cache.clear();
            base_pane.layout.inline_runs.clear();
            Arc::make_mut(&mut base_pane.style).scrollbar_width = "none".into();
            let base_list = display_list_builder::build_display_list_viewport_with_font_system(
                &base_root, width, height, 0.0, 0.0, 0.0, height, doc.hovered_box,
                doc.active_box, &doc.visited_urls, &doc.base_url, Some(&mut self.font_system));
            let Some(mut base) = Pixmap::new(target.width(), target.height()) else { return false; };
            base.fill(self.canvas_background);
            display_list_replay::replay_with_text(&base_list, &mut base, scale,
                &mut self.font_system, &mut self.swash_cache);
            let mut scrollbar_clips = DisplayList::new();
            for command in &clip_list.commands {
                if matches!(command, PaintCmd::PushClip { .. }) { scrollbar_clips.push(command.clone()); }
            }
            self.retained_scroll = Some(RetainedScroll { key, node_id: id, base, scrollbar_clips,
                texture, rect, visible, mask });
        }
        let cache = self.retained_scroll.as_mut().unwrap();
        let _profile = crate::profile::span(crate::profile::Phase::RetainedScrollComposite);
        target.data_mut().copy_from_slice(cache.base.data());
        let mut scrollbar = cache.scrollbar_clips.clone();
        let clips = scrollbar.commands.len();
        display_list_builder::build_element_scrollbar(node, &node.style, &mut scrollbar, 0.0, 0.0);
        for _ in 0..clips { scrollbar.push(PaintCmd::PopClip); }
        display_list_replay::replay_with_text(&scrollbar, target, scale,
            &mut self.font_system, &mut self.swash_cache);
        let layer = CroppedLayerFrame {
            frame: cache.texture.layer_frame([cache.visible.x, cache.visible.y, cache.visible.w, cache.visible.h]),
            crop: [(cache.visible.x - cache.rect.x) * scale / source_w as f32,
                (node.layout.scroll_top + cache.visible.y - cache.rect.y) * scale / source_h as f32,
                cache.visible.w * scale / source_w as f32, cache.visible.h * scale / source_h as f32],
        };
        if !layer.is_valid() { self.retained_scroll = None; return false; }
        if self.retained_scroll_native { self.retained_scroll_layer = Some((layer, cache.mask.clone())); }
        else if !layer.draw_software_masked(target, scale, cache.mask.as_ref()) { return false; }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retained_scroll_matches_reference_and_reuses_texture() {
        let mut reference = Renderer::new();
        let mut doc = reference.load_html_vp("<body style='margin:0;background:#ddd'><div id='pane' style='width:200px;height:120px;overflow:auto'><div style='height:140px;background:red'>First</div><div style='height:160px;background:blue'>Second</div></div></body>", 300.0, 240.0);
        let id = doc.get_element_by_id("pane").unwrap();
        let mut cached = Renderer::new();
        let mut previous = None;
        for top in [0.0, 40.0, 140.0, 0.0] {
            doc.get_box_by_id_mut(id).unwrap().layout.scroll_top = top;
            cached.invalidate_scroll_display_list();
            reference.invalidate_display_list();
            let mut expected = Pixmap::new(300, 240).unwrap();
            reference.render(&mut doc, &mut expected, 1.0);
            let mut actual = Pixmap::new(300, 240).unwrap();
            assert!(cached.render_retained_scroll(&doc, &mut actual, 1.0));
            let pixels = cached.retained_scroll.as_ref().unwrap().texture.pixels().clone();
            if let Some(old) = &previous { assert!(Arc::ptr_eq(old, &pixels)); }
            previous = Some(pixels);
            // Text antialiasing can differ at the texture boundary; solid content
            // and fixed viewport pixels must agree exactly.
            for (x, y) in [(50, 60), (50, 100), (50, 150), (250, 150)] {
                assert_eq!(actual.pixel(x, y), expected.pixel(x, y), "scroll={top} at {x},{y}");
            }
        }
        cached.set_retained_scroll_native(true);
        let mut background = Pixmap::new(300, 240).unwrap();
        assert!(cached.render_retained_scroll(&doc, &mut background, 1.0));
        let layer = cached.take_retained_scroll_layer().unwrap();
        assert!(layer.0.draw_software_masked(&mut background, 1.0, layer.1.as_ref()));
        let mut software = Pixmap::new(300, 240).unwrap();
        cached.set_retained_scroll_native(false);
        assert!(cached.render_retained_scroll(&doc, &mut software, 1.0));
        assert_eq!(background.data(), software.data());
    }

    #[test]
    fn unsupported_clips_content_and_overlays_stay_on_reference_path() {
        for html in [
            "<div id=p style='width:200px;height:120px;overflow:auto'><div style='position:sticky;top:0;height:20px'>Sticky</div><div style='height:400px'>Content</div></div>",
            "<div id=p style='width:200px;height:120px;overflow:auto'><div style='height:400px'>Content</div></div><div style='position:absolute;top:20px;left:20px;width:40px;height:40px'>Overlay</div>",
            "<div style='width:200px;height:120px;padding:10px;overflow:auto'><div style='height:400px'>Content</div></div>",
            "<div style='width:200px;height:120px;overflow:auto'>Pane text<div style='height:400px'>Content</div></div>",
            "<div style='width:200px;height:120px;overflow:auto'><svg width=100 height=400><rect width=100 height=400 fill=red /></svg></div>",
        ] {
            let mut renderer = Renderer::new();
            let doc = renderer.load_html_vp(html, 300.0, 240.0);
            assert!(!renderer.render_retained_scroll(&doc, &mut Pixmap::new(300, 240).unwrap(), 1.0), "{html}");
        }
    }

    /// A `paint()` background inside the retained scroll texture draws the
    /// image the main build requested: the texture is built at the device
    /// scale, so both builds ask for the same request and no repaint
    /// follows the retained frame.
    #[test]
    fn retained_scroll_draws_paint_worklet_images_at_both_scales() {
        struct Green;
        impl crate::dom::paint_worklet::PaintHost for Green {
            fn paint(&mut self, work: &crate::dom::paint_worklet::PaintWork,
                canvas: &mut crate::dom::paint_worklet::PaintCanvas) -> bool {
                canvas.with_context(|ctx| {
                    ctx.set_fill_style_css("rgb(0, 128, 0)");
                    ctx.fill_rect(0.0, 0.0, work.width, work.height);
                });
                true
            }
        }
        for scale in [1.0f32, 2.0] {
            let mut reference = Renderer::new();
            let mut doc = reference.load_html_vp("<body style='margin:0;background:white'><div id=p style='width:200px;height:120px;overflow:scroll'><div style='height:60px'></div><div style='height:80px;background-image:paint(plain)'></div><div style='height:300px'></div></div></body>", 300.0, 240.0);
            doc.register_paint("plain", &[], &[], true).unwrap();
            let px = |v: f32| (v * scale) as u32;
            let mut expected = Pixmap::new(px(300.0), px(240.0)).unwrap();
            reference.invalidate_display_list();
            reference.render(&mut doc, &mut expected, scale);
            assert!(doc.run_paint_worklets(&mut Green));
            let id = doc.get_element_by_id("p").unwrap();
            doc.get_box_by_id_mut(id).unwrap().layout.scroll_top = 40.0;
            reference.invalidate_display_list();
            reference.render(&mut doc, &mut expected, scale);
            assert!(doc.collect_paint_work().is_empty(), "scale={scale}: the main build is painted");
            assert_eq!(expected.pixel(px(50.0), px(40.0)).unwrap().green(), 128, "scale={scale}");
            let mut cached = Renderer::new();
            let mut actual = Pixmap::new(px(300.0), px(240.0)).unwrap();
            assert!(cached.render_retained_scroll(&doc, &mut actual, scale), "scale={scale}");
            assert_eq!(actual.pixel(px(50.0), px(40.0)), expected.pixel(px(50.0), px(40.0)),
                "scale={scale}: the texture draws the painted image");
            assert!(doc.collect_paint_work().is_empty(), "scale={scale}: the retained build asks for the same image");
        }
    }

    #[test]
    fn retained_scroll_preserves_rounded_ancestor_clips_at_both_scales() {
        for scale in [1.0, 2.0] {
            let mut reference = Renderer::new();
            let mut doc = reference.load_html_vp("<body style='margin:0;background:white'><div style='width:200px;height:120px;border-radius:16px;overflow:hidden'><div id=p style='width:200px;height:180px;overflow:auto'><div style='height:400px;background:red'></div></div></div></body>", 300.0, 240.0);
            let id = doc.get_element_by_id("p").unwrap();
            let mut cached = Renderer::new();
            for scroll in [0.0, 40.0, 90.0] {
                doc.get_box_by_id_mut(id).unwrap().layout.scroll_top = scroll;
                reference.invalidate_display_list();
                cached.invalidate_scroll_display_list();
                let mut expected = Pixmap::new((300.0 * scale) as u32, (240.0 * scale) as u32).unwrap();
                let mut actual = expected.clone();
                reference.render(&mut doc, &mut expected, scale);
                assert!(cached.render_retained_scroll(&doc, &mut actual, scale));
                assert!(cached.retained_scroll.as_ref().unwrap().mask.is_some());
                let difference = actual.data().iter().zip(expected.data()).position(|(a, b)| a != b);
                if difference.is_some() {
                    actual.save_png("/tmp/rune-retained-actual.png").unwrap();
                    expected.save_png("/tmp/rune-retained-expected.png").unwrap();
                    let cache = cached.retained_scroll.as_ref().unwrap();
                    eprintln!("visible={:?}, source={:?}, clips={:?}, alpha185={:?}", cache.visible, cache.rect,
                        cache.scrollbar_clips.commands, cache.mask.as_ref().map(|mask| mask.pixels()[185 * 4 + 3]));
                    let list = display_list_builder::build_display_list(&doc.root, 300.0, 240.0);
                    eprintln!("reference clips={:?}", list.commands.iter().filter(|cmd| matches!(cmd, PaintCmd::PushClip { .. })).collect::<Vec<_>>());
                }
                assert!(difference.is_none(), "scale={scale}, scroll={scroll}, first differing byte={difference:?}, actual={:?}, expected={:?}",
                    difference.map(|index| actual.data()[index]), difference.map(|index| expected.data()[index]));
            }
        }
    }
}
