//! Browser view/widget owned by webcore.
//!
//! Hosts create a view, give it a viewport, ask it to navigate, forward raw
//! input in host coordinates, and paint it into a surface. Loading, progressive
//! resource updates, form navigation, animation frames, scroll presentation, and
//! render caching stay inside webcore.

use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use tiny_skia::{Pixmap, Transform};
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow};

use crate::dom::HtmlEventType;
use crate::frame::EngineFrame;
use crate::html::resolve_url;
use crate::loading::{PageLoadOptions, ParsedPageLoadEvent, ParsedPageLoadReceiver, spawn_parsed_page_load};
#[cfg(test)]
use crate::loading::PageLoadEvent;
use crate::renderer::Renderer;
use crate::types::{
    CSSCursor, DecodedBackgroundImage, Document, FormEvent, FormEventKind, FormSubmitter, WebCore,
    build_form_submit_url, collect_form_data_with_submitter, encode_form_urlencoded,
    find_form_parent_id, find_parent_form_action, form_owner_id, submitter_form_method,
};

use crate::scheduling::ANIMATION_FRAME_INTERVAL;
#[path = "browser_view/embedded.rs"]
mod embedded;
#[path = "browser_view/visual_zoom.rs"]
mod visual_zoom;
#[cfg(test)]
mod visual_zoom_view_tests {
    use super::*;

    #[test]
    fn visual_zoom_wheel_pans_before_document_scroll_and_honors_cancellation() {
        for cancelled in [false, true] {
            let mut doc = crate::parse_html("<!doctype html><style>body{margin:0}#page{height:1000px;width:200px}</style><div id=page></div>");
            let id = doc.get_element_by_id("page").unwrap();
            if cancelled {
                doc.add_event_listener(id, "wheel",
                    Box::new(|event, _| event.prevent_default()),
                    crate::dom::events::ListenerOptions::default());
            }
            let mut view = BrowserView::new(200.0, 120.0, PageLoadOptions::default());
            view.attach_document(crate::browser::BrowserDocument::new(doc));
            view.set_visual_zoom(2.0, Some((0.0, 0.0)));
            view.handle_mouse_move(20.0, 20.0);
            let generation = view.document().unwrap().layout_generation;
            view.handle_wheel(40.0, 40.0);
            if cancelled {
                assert_eq!(view.visual_zoom.offset, (0.0, 0.0));
                assert_eq!(view.scroll_y(), 0.0);
            } else {
                assert_eq!(view.visual_zoom.offset, (20.0, 20.0));
                assert_eq!(view.scroll_y(), 0.0);
                assert_eq!(view.pointer_position, (30.0, 30.0));
                view.handle_wheel(0.0, 160.0);
                assert_eq!(view.visual_zoom.offset.1, 60.0);
                assert_eq!(view.scroll_y(), 40.0, "only unconsumed movement scrolls the document");
            }
            assert_eq!(view.document().unwrap().layout_generation, generation);
        }
    }

    #[test]
    fn visual_zoom_view_preserves_layout_and_maps_checkbox_at_each_dpr() {
        for scale in [1.0, 2.0] {
            let doc = crate::parse_html("<!doctype html><style>html{scrollbar-width:none}body{margin:0}input{position:absolute;left:30px;top:30px;width:20px;height:20px}</style><input id=check type=checkbox>");
            let mut view = BrowserView::new(200.0, 120.0, PageLoadOptions::default());
            view.attach_document(crate::browser::BrowserDocument::new(doc));
            let mut target = Pixmap::new((200.0 * scale) as u32, (140.0 * scale) as u32).unwrap();
            target.fill(tiny_skia::Color::from_rgba8(255, 0, 255, 255));
            view.paint_into(&mut target, 0, (20.0 * scale) as i32, scale);
            let (generation, rect, id) = {
                let doc = view.document().unwrap();
                let id = doc.get_element_by_id("check").unwrap();
                (doc.layout_generation, doc.get_node(id).unwrap().layout.border_rect, id)
            };
            view.handle_mouse_move(100.0, 80.0);
            assert!(view.set_visual_zoom(2.0, Some((0.0, 0.0))));
            assert_eq!(view.pointer_position, (50.0, 40.0), "stationary pointer follows visual mapping");
            assert!(!view.set_visual_zoom(f32::NAN, None));
            view.paint_into(&mut target, 0, (20.0 * scale) as i32, scale);
            let doc = view.document().unwrap();
            assert_eq!(doc.layout_generation, generation);
            assert_eq!(doc.get_node(id).unwrap().layout.border_rect, rect);
            assert!(!doc.style_dirty && !doc.has_dirty_layout());
            drop(doc);
            assert_eq!(&target.data()[..4], &[255, 0, 255, 255], "chrome must not zoom");
            let point = ((rect.x + rect.w * 0.5) * 2.0, (rect.y + rect.h * 0.5) * 2.0);
            view.handle_mouse_move(point.0, point.1);
            view.handle_mouse_button(HtmlEventType::MouseDown, point.0, point.1, 0);
            view.handle_mouse_button(HtmlEventType::MouseUp, point.0, point.1, 0);
            assert!(view.document().unwrap().get_node(id).unwrap().checkedness);
            assert!(view.set_visual_zoom(1.0, None));
            assert_eq!(view.visual_zoom(), 1.0);
            view.handle_mouse_leave();
            view.set_visual_zoom(2.0, None);
            assert_eq!(view.pointer_position, (-1.0, -1.0));
        }
    }
}
#[cfg(test)]
#[path = "browser_view/input_priority_tests.rs"]
mod input_priority_tests;
#[cfg(test)]
#[path = "browser_view/canvas_publication_tests.rs"]
mod canvas_publication_tests;
#[cfg(test)]
#[path = "browser_view/completed_viewport_tests.rs"]
mod completed_viewport_tests;
#[cfg(test)]
#[path = "browser_view/fragment_skipped_contents_tests.rs"]
mod fragment_skipped_contents_tests;
#[cfg(test)]
#[path = "browser_view/resize_line_publication_tests.rs"]
mod resize_line_publication_tests;
const BACKGROUND_MEDIA_INTERVAL: Duration = Duration::from_millis(250);

/// A wheel transaction keeps its first target until the pointer moves, the
/// target leaves the document or wheel input pauses this long. Layout changes
/// do not end it (UI Events, wheel event transactions).
const WHEEL_TRANSACTION_TIMEOUT: Duration = Duration::from_millis(1500);

/// A decoded `cursor` image ready for the platform cursor
/// (`BrowserView::cursor_image_at`): straight RGBA pixels, the hotspot in
/// those pixels, and the `image-set()` resolution it was chosen at (1 for a
/// plain `url()`), so `width / resolution` CSS px is its natural size.
#[derive(Clone, Debug)]
pub struct CursorImage {
    pub rgba: std::sync::Arc<Vec<u8>>,
    pub width: u32,
    pub height: u32,
    pub hotspot: (u32, u32),
    pub resolution: f32,
}

impl CursorImage {
    /// The bitmap and hotspot for a platform cursor that counts
    /// `units_per_css_px` of its own units per CSS pixel: the image's natural
    /// CSS size (bitmap ÷ resolution) times that. winit 0.30 on macOS builds
    /// the `NSImage` with the RGBA size in points (`platform_impl/macos/
    /// cursor.rs`: `NSImage::initWithSize(width, height)`), so it takes 1;
    /// platforms whose cursors are in device pixels take the device pixel
    /// ratio. The bitmap is used as is when it already has that size, else
    /// resampled (bilinear) once per platform cursor.
    pub fn for_platform_units(&self, units_per_css_px: f32) -> (std::borrow::Cow<'_, [u8]>, u32, u32, (u32, u32)) {
        let scale = units_per_css_px / self.resolution.max(f32::MIN_POSITIVE);
        let width = ((self.width as f32 * scale).round() as u32).max(1);
        let height = ((self.height as f32 * scale).round() as u32).max(1);
        let hotspot = (((self.hotspot.0 as f32 * scale).round() as u32).min(width - 1),
            ((self.hotspot.1 as f32 * scale).round() as u32).min(height - 1));
        if (width, height) == (self.width, self.height) {
            return (std::borrow::Cow::Borrowed(self.rgba.as_slice()), width, height, self.hotspot);
        }
        let (sw, sh) = (self.width as usize, self.height as usize);
        let (tw, th) = (width as usize, height as usize);
        let mut out = vec![0u8; tw * th * 4];
        if self.rgba.len() >= sw * sh * 4 {
            for y in 0..th {
                let fy = ((y as f32 + 0.5) * sh as f32 / th as f32 - 0.5).clamp(0.0, (sh - 1) as f32);
                let (y0, ty) = (fy.floor() as usize, fy.fract());
                let y1 = (y0 + 1).min(sh - 1);
                for x in 0..tw {
                    let fx = ((x as f32 + 0.5) * sw as f32 / tw as f32 - 0.5).clamp(0.0, (sw - 1) as f32);
                    let (x0, tx) = (fx.floor() as usize, fx.fract());
                    let x1 = (x0 + 1).min(sw - 1);
                    for c in 0..4 {
                        let at = |xx: usize, yy: usize| f32::from(self.rgba[(yy * sw + xx) * 4 + c]);
                        let top = at(x0, y0) * (1.0 - tx) + at(x1, y0) * tx;
                        let bottom = at(x0, y1) * (1.0 - tx) + at(x1, y1) * tx;
                        out[(y * tw + x) * 4 + c] = (top * (1.0 - ty) + bottom * ty).round() as u8;
                    }
                }
            }
        }
        (std::borrow::Cow::Owned(out), width, height, hotspot)
    }
}

/// The cursor a mouse move samples (`handle_mouse_move_with_cursor_image`).
struct CursorSample {
    keyword: Option<CSSCursor>,
    image_dpr: Option<f32>,
    image: Option<CursorImage>,
}

#[derive(Clone, Copy, Debug)]
struct WheelTransaction {
    target: Option<u32>,
    client: (f32, f32),
    expires: Instant,
}

enum BrowserViewLoadResult {
    ParsedChunk {
        load_id: usize,
        url: String,
        source_bytes: usize,
        mutations: Vec<crate::DomMutation>,
    },
    ParsedComplete {
        load_id: usize,
        url: String,
        source_bytes: usize,
        mutations: Vec<crate::DomMutation>,
    },
    /// The navigation loaded a standalone SVG document
    /// (`ParsedPageLoadEvent::SvgDocument`).
    SvgDocument {
        load_id: usize,
        url: String,
        markup: String,
    },
    #[cfg(test)]
    HtmlChunk {
        load_id: usize,
        url: String,
        html: String,
    },
    #[cfg(test)]
    Complete {
        load_id: usize,
        url: String,
        html: String,
    },
}

impl BrowserViewLoadResult {
    fn from_prepared(load_id: usize, event: ParsedPageLoadEvent) -> Self {
        match event {
            #[cfg(test)]
            ParsedPageLoadEvent::Raw(PageLoadEvent::Chunk { url, html }) => Self::HtmlChunk { load_id, url, html },
            #[cfg(test)]
            ParsedPageLoadEvent::Raw(PageLoadEvent::Complete { url, html }) => Self::Complete { load_id, url, html },
            ParsedPageLoadEvent::Chunk { url, source_bytes, mutations } =>
                Self::ParsedChunk { load_id, url, source_bytes, mutations },
            ParsedPageLoadEvent::Complete { url, source_bytes, mutations } =>
                Self::ParsedComplete { load_id, url, source_bytes, mutations },
            ParsedPageLoadEvent::SvgDocument { url, markup } => Self::SvgDocument { load_id, url, markup },
        }
    }
}

pub(crate) struct PreparedBrowserNavigation {
    url: String,
    options: PageLoadOptions,
    rx: ParsedPageLoadReceiver,
    profile_started: Option<Instant>,
}

pub(crate) fn prepare_browser_navigation(
    url: String,
    mut options: PageLoadOptions,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
) -> PreparedBrowserNavigation {
    let _prepare_profile = crate::profile::span(crate::profile::Phase::NavigationPrepare);
    let profile_started = crate::profile::is_enabled().then(Instant::now);
    ensure_cookie_jar(&mut options);
    options.emit_preview = true;
    let rx = spawn_parsed_page_load(url.clone(), options.clone(), wake);
    PreparedBrowserNavigation { url, options, rx, profile_started }
}

fn next_frame_deadline(previous: Option<Instant>, now: Instant, interval: Duration) -> Instant {
    let Some(previous) = previous else {
        return now + interval;
    };
    if previous > now && previous <= now + interval {
        return previous;
    }
    if previous > now {
        return now + interval;
    }
    let missed = now.duration_since(previous).as_nanos() / interval.as_nanos();
    previous + interval * (missed.min((u32::MAX - 1) as u128) as u32 + 1)
}

struct IdlePollBudget {
    deadline: Instant,
    work_started: std::cell::Cell<bool>,
}

impl IdlePollBudget {
    fn new() -> Self {
        Self {
            deadline: Instant::now() + Duration::from_millis(16),
            work_started: std::cell::Cell::new(false),
        }
    }

    fn exhausted(&self) -> bool {
        Instant::now() >= self.deadline
    }
}

#[derive(Clone, Copy)]
struct VisibleInputPresentation {
    serial: u64,
    deadline: Instant,
}

#[derive(PartialEq)]
struct CheckpointPaintContext {
    hovered: u32,
    active: u32,
    visited: std::collections::HashSet<String>,
    base_url: String,
    viewport: (f32, f32),
    scale: f32,
    zoom: f32,
}

struct BrowserCheckpointPaint {
    identity: crate::layout::preparation::GeometryJobIdentity,
    paint: crate::renderer::VisibleCheckpointPaint,
    context: CheckpointPaintContext,
    backing: Pixmap,
}

#[derive(Clone, Copy, PartialEq)]
struct CompletedViewportStamp {
    publication: u64,
    document_address: usize,
    load_id: usize,
    generation: u64,
    viewport: (f32, f32),
    document_viewport: (f32, f32),
    scale: f32,
    zoom: f32,
    scroll: (f32, f32),
    hovered: u32,
    active: u32,
}

#[derive(Clone, Copy, PartialEq)]
enum CompletedViewportSource {
    Backing,
    Direct,
}

#[derive(Clone, Copy, PartialEq)]
struct CompletedViewportPaint {
    stamp: CompletedViewportStamp,
    fonts: (u64, crate::layout::inline_layout::FontCacheScope),
    source: CompletedViewportSource,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct CompletedViewportPresentationKey {
    paint: CompletedViewportPaint,
    document_address: usize,
    physical_dimensions: (u32, u32),
}

impl CompletedViewportPresentationKey {
    pub(crate) fn physical_dimensions(self) -> (u32, u32) {
        self.physical_dimensions
    }
}

#[cfg(test)]
mod completed_page_presentation_tests {
    use super::*;

    fn event_local_warm(view: &mut BrowserView, pixels: &mut Pixmap, scale: f32) {
        view.handle_mouse_move(10.0, 10.0);
        view.update_streamed_frame_before_paint();
        view.paint_into(pixels, 3, 4, scale);
        let doc = view.document().unwrap();
        assert_eq!(doc.hovered_box, doc.get_element_by_id("content").unwrap());
        assert!(BrowserView::pointer_cursor_shareable(&doc), "fixture must admit sharing");
    }

    /// css-ui-4 §6.1 with css-images-4 §4.2: the first loadable cursor image
    /// wins (a remote URL not yet in the decoded cache is skipped), its
    /// `image-set()` option follows the device pixel ratio, the hotspot is in
    /// the chosen bitmap's pixels, and keyword and image share one hit test.
    #[test]
    fn cursor_images_choose_by_density_from_one_hit_test() {
        // Unique sources: the decoded-image cache is process-wide.
        let svg = |w: u32, h: u32| format!("data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' id='dpr-cursor' width='{w}' height='{h}'/>");
        let extra = format!("<style>#cur{{position:absolute;left:0;top:30px;width:40px;height:20px;margin:0;\
            cursor:url(missing-cursor.png), image-set(url(\"{}\") 1x, url(\"{}\") 2x) 2 1, pointer}}</style><p id=cur></p>",
            svg(8, 4), svg(16, 8));
        let mut view = Box::new(BrowserView::new(96.0, 64.0, PageLoadOptions::default()));
        view.renderer = Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false));
        view.stream_frame = Some(EngineFrame::empty(96.0, 64.0));
        let base = "https://cursor-images.test/";
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(base, &format!("<!doctype html><body style='margin:0'>{extra}"));
        view.stream_frame.as_mut().unwrap().finish_loading();
        assert!(view.update_streamed_frame_before_paint());
        let mut pixels = Pixmap::new(96, 64).unwrap();
        view.paint_into(&mut pixels, 0, 0, 1.0);
        // Cursor images decode on the resource workers (`lib::push_cursor_images`
        // schedules the option for the document's ratio); `cursor_image_at`
        // only looks them up. Frames run until the decode lands.
        let settle = |view: &mut BrowserView, url: &str| {
            for _ in 0..1000 {
                if crate::cached_decoded_image_ready(url).is_some() { return; }
                view.update_streamed_frame_before_paint();
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            panic!("{url} never decoded");
        };
        settle(&mut view, &svg(8, 4));
        assert!(crate::cached_decoded_image_ready(&svg(16, 8)).is_none(), "only the 1x option is requested at ratio 1");
        let check = |view: &BrowserView, dpr: f32, size: (u32, u32), hotspot: (u32, u32)| {
            let before = crate::dom::top_layer::pointer_hit_samples();
            let (keyword, image) = view.cursor_and_image_at(10.0, 40.0, Some(dpr));
            assert_eq!(crate::dom::top_layer::pointer_hit_samples() - before, 1, "one hit test");
            assert_eq!(keyword, CSSCursor::Pointer);
            let image = image.expect("a cursor image");
            assert_eq!(((image.width, image.height), image.hotspot, image.resolution), (size, hotspot, dpr));
        };
        check(&view, 1.0, (8, 4), (2, 1));
        // Moving to a 2x display rescans the document's image requests
        // (`pending_density_reselection`): the 2x option loads.
        assert!(view.stream_frame.as_mut().unwrap().set_device_pixel_ratio(2.0));
        settle(&mut view, &svg(16, 8));
        check(&view, 2.0, (16, 8), (4, 2));
        // Platform units: macOS cursors are in points (1 per CSS px), so the
        // 2x bitmap becomes its 8×4 CSS size with the hotspot scaled down;
        // a device-pixel platform at DPR 2 takes it as is.
        let (_, image) = view.cursor_and_image_at(10.0, 40.0, Some(2.0));
        let image = image.unwrap();
        let (pixels, w, h, hotspot) = image.for_platform_units(1.0);
        assert_eq!((pixels.len(), w, h, hotspot), (8 * 4 * 4, 8, 4, (2, 1)));
        let (pixels, w, h, hotspot) = image.for_platform_units(2.0);
        assert!(matches!(pixels, std::borrow::Cow::Borrowed(_)));
        assert_eq!((w, h, hotspot), (16, 8, (4, 2)));
        // Elsewhere, and without a requested image, only the keyword.
        assert!(view.cursor_and_image_at(10.0, 10.0, Some(1.0)).1.is_none());
        assert_eq!(view.cursor_at(10.0, 40.0), CSSCursor::Pointer);
    }

    #[test]
    fn event_local_pointer_cursor_one_sample_exact_dpr_pixels() {
        for scale in [1.0, 2.0] {
            let (mut actual, mut pixels) = painted(scale);
            let (mut baseline, mut expected) = painted(scale);
            event_local_warm(&mut actual, &mut pixels, scale);
            event_local_warm(&mut baseline, &mut expected, scale);
            for step in 0..24 {
                let point = (10.0 + (step % 12) as f32, 10.0);
                let before = crate::dom::top_layer::pointer_hit_samples();
                let result = actual.handle_mouse_move_with_cursor(point.0, point.1);
                assert_eq!(crate::dom::top_layer::pointer_hit_samples() - before, 1,
                    "event-local admitted DPR={scale} step={step}");
                let before = crate::dom::top_layer::pointer_hit_samples();
                let changed = baseline.handle_mouse_move(point.0, point.1);
                let cursor = baseline.cursor_at(point.0, point.1);
                assert_eq!(crate::dom::top_layer::pointer_hit_samples() - before, 2);
                assert_eq!(result, (changed, cursor));
                let a = actual.document().unwrap();
                let b = baseline.document().unwrap();
                assert_eq!((a.hovered_box, a.prev_hovered_box, a.hover_changed, a.style_dirty),
                    (b.hovered_box, b.prev_hovered_box, b.hover_changed, b.style_dirty));
                drop((a, b));
                actual.paint_into(&mut pixels, 3, 4, scale);
                baseline.paint_into(&mut expected, 3, 4, scale);
                assert!(pixels.data() == expected.data(), "DPR={scale} step={step}");
            }
        }
    }

    #[test]
    fn event_local_pointer_cursor_callbacks_mutation_and_handler_drain_fallback() {
        for idl in [false, true] {
            let (mut view, mut pixels) = painted(1.0);
            event_local_warm(&mut view, &mut pixels, 1.0);
            let id = view.document().unwrap().get_element_by_id("content").unwrap();
            let handler: crate::dom::events::EventHandler = Box::new(move |_, doc| {
                // Deliberately bypass any generation bump: the callback guard,
                // not the generation stamp, must force the post-event query.
                Arc::make_mut(&mut doc.find_webcore_mut(id).unwrap().style).text.cursor = CSSCursor::Pointer;
            });
            let token = if idl {
                view.document_mut().unwrap().set_event_handler(id, "onmousemove", handler).unwrap()
            } else {
                view.document_mut().unwrap().add_event_listener(id, "mousemove", handler,
                    crate::dom::events::ListenerOptions::default())
            };
            let before = crate::dom::top_layer::pointer_hit_samples();
            let (_, cursor) = view.handle_mouse_move_with_cursor(10.0, 10.0);
            assert_eq!(cursor, CSSCursor::Pointer);
            assert_eq!(crate::dom::top_layer::pointer_hit_samples() - before, 2);
            if idl { view.document_mut().unwrap().remove_event_handler(id, "onmousemove"); }
            else { view.document_mut().unwrap().remove_event_listener(token); }
            // There is no saved hit from the callback-bearing call to resurrect.
            let before = crate::dom::top_layer::pointer_hit_samples();
            assert_eq!(view.handle_mouse_move_with_cursor(10.0, 10.0).1, CSSCursor::Pointer);
            assert_eq!(crate::dom::top_layer::pointer_hit_samples() - before, 1);
        }
    }

    #[test]
    fn event_local_pointer_cursor_public_mutation_is_resampled_without_epoch() {
        let (mut view, mut pixels) = painted(1.0);
        event_local_warm(&mut view, &mut pixels, 1.0);
        let id = view.document().unwrap().get_element_by_id("content").unwrap();
        let generation = view.document().unwrap().layout_generation;
        Arc::make_mut(&mut view.document_mut().unwrap().find_webcore_mut(id).unwrap().style).text.cursor = CSSCursor::Text;
        assert_eq!(view.document().unwrap().layout_generation, generation);
        let before = crate::dom::top_layer::pointer_hit_samples();
        assert_eq!(view.handle_mouse_move_with_cursor(10.0, 10.0).1, CSSCursor::Text);
        assert_eq!(crate::dom::top_layer::pointer_hit_samples() - before, 1);
        // Direct geometry mutation is also observed by a fresh hit, not by an epoch.
        view.document_mut().unwrap().find_webcore_mut(id).unwrap().layout.border_rect.x = 80.0;
        let (_, cursor) = view.handle_mouse_move_with_cursor(10.0, 10.0);
        assert_eq!(cursor, view.cursor_at(10.0, 10.0));
    }

    #[test]
    fn event_local_pointer_cursor_transition_and_missing_index_fallback() {
        let (mut view, mut pixels) = painted(1.0);
        let before = crate::dom::top_layer::pointer_hit_samples();
        view.handle_mouse_move_with_cursor(10.0, 10.0);
        assert_eq!(crate::dom::top_layer::pointer_hit_samples() - before, 2,
            "new target cannot share without authenticating SVG boundary ancestry");
        event_local_warm(&mut view, &mut pixels, 1.0);
        let id = view.document().unwrap().get_element_by_id("content").unwrap();
        view.document_mut().unwrap().node_index.remove(&id);
        let before = crate::dom::top_layer::pointer_hit_samples();
        let (_, cursor) = view.handle_mouse_move_with_cursor(10.0, 10.0);
        assert_eq!(crate::dom::top_layer::pointer_hit_samples() - before, 2,
            "admission must not replace missing index authentication with a new tree walk");
        assert_eq!(cursor, view.cursor_at(10.0, 10.0));
    }

    #[test]
    fn event_local_pointer_cursor_raw_text_identity_fallback() {
        let (mut view, mut pixels) = painted_with_extra(1.0,
            "<div id=text_owner style='position:fixed;left:68px;top:4px;width:24px;height:24px;border:0;cursor:pointer'>Raw</div>");
        let (owner, text) = {
            let doc = view.document().unwrap();
            let owner = doc.get_element_by_id("text_owner").unwrap();
            (owner, doc.get_node(owner).unwrap().children[0].node_id)
        };
        view.handle_mouse_move(72.0, 10.0);
        view.update_streamed_frame_before_paint();
        view.paint_into(&mut pixels, 3, 4, 1.0);
        {
            let mut doc = view.document_mut().unwrap();
            let rect = doc.get_node(owner).unwrap().layout.border_rect;
            let node = doc.find_webcore_mut(text).unwrap();
            assert!(node.is_text_node());
            // Force a raw text box with a distinguishable cursor. Input still
            // normalizes it to its element owner; cursor_at does not.
            let style = Arc::make_mut(&mut node.style);
            style.box_.display = crate::types::Display::Block;
            style.text.cursor = CSSCursor::Text;
            node.layout.border_rect = rect;
            assert_eq!(doc.pointer_hit((72.0, 10.0), 0), Some(text));
            assert_eq!(doc.hovered_box, owner);
        }
        let expected = view.cursor_at(72.0, 10.0);
        assert_eq!(expected, CSSCursor::Text);
        let before = crate::dom::top_layer::pointer_hit_samples();
        assert_eq!(view.handle_mouse_move_with_cursor(72.0, 10.0), (false, expected));
        assert_eq!(crate::dom::top_layer::pointer_hit_samples() - before, 2);
        assert_eq!(view.document().unwrap().hovered_box, owner);
    }

    #[test]
    fn event_local_pointer_cursor_resize_grip_precedence_dpr() {
        for scale in [1.0, 2.0] {
            for (direction, expected) in [("ltr", CSSCursor::SEResize), ("rtl", CSSCursor::SWResize)] {
                let (mut view, mut pixels) = painted_with_extra(scale,
                    &format!("<style>#content{{overflow:hidden;resize:both;cursor:pointer;direction:{direction}}}</style>"));
                event_local_warm(&mut view, &mut pixels, scale);
                let rect = {
                    let doc = view.document().unwrap();
                    doc.get_node(doc.hovered_box).unwrap().layout.border_rect
                };
                let x = if direction == "rtl" { rect.x + 3.0 } else { rect.right() - 3.0 };
                let y = rect.bottom() - 3.0;
                assert_eq!(view.cursor_at(x, y), expected);
                let before = crate::dom::top_layer::pointer_hit_samples();
                assert_eq!(view.handle_mouse_move_with_cursor(x, y), (false, expected));
                assert_eq!(crate::dom::top_layer::pointer_hit_samples() - before, 1,
                    "DPR={scale} direction={direction}");
            }
        }
    }

    #[test]
    fn event_local_pointer_cursor_callback_map_restoration_and_frames_fallback() {
        let (mut view, mut pixels) = painted(1.0);
        event_local_warm(&mut view, &mut pixels, 1.0);
        let id = view.document().unwrap().get_element_by_id("content").unwrap();
        view.document_mut().unwrap().add_event_listener(id, "mousemove", Box::new(move |_, doc| {
            // dispatch_dom_event temporarily owns the listener map; newly added
            // handlers must still be present and force fallback on the next call.
            doc.add_event_listener(id, "pointermove", Box::new(|_, doc| {
                doc.scroll_x = 1.0;
            }), crate::dom::events::ListenerOptions::default());
        }), crate::dom::events::ListenerOptions { once: true, ..Default::default() });
        for _ in 0..2 {
            let before = crate::dom::top_layer::pointer_hit_samples();
            let (_, cursor) = view.handle_mouse_move_with_cursor(10.0, 10.0);
            assert_eq!(crate::dom::top_layer::pointer_hit_samples() - before, 2);
            assert_eq!(cursor, view.cursor_at(10.0, 10.0));
            assert!(!view.document().unwrap().event_targets.is_empty());
        }
        assert_eq!(view.document().unwrap().scroll_x, 1.0);
        let (mut view, _) = painted_with_extra(1.0, HIDDEN_PUBLICATION_CHILD);
        assert!(!view.embedded_views.is_empty());
        let before = crate::dom::top_layer::pointer_hit_samples();
        let (_, cursor) = view.handle_mouse_move_with_cursor(10.0, 10.0);
        assert_eq!(crate::dom::top_layer::pointer_hit_samples() - before, 2);
        assert_eq!(cursor, view.cursor_at(10.0, 10.0));
    }

    #[test]
    fn event_local_pointer_cursor_native_and_svg_guards() {
        let (mut view, mut pixels) = painted(1.0);
        event_local_warm(&mut view, &mut pixels, 1.0);
        for case in 0..8 {
            let doc = &mut view.stream_frame.as_mut().unwrap().doc;
            match case {
                0 => doc.dragging_range = 1,
                1 => doc.editor.mouse_down = true,
                2 => doc.pointer_buttons = 1,
                3 => doc.drag_source = 1,
                4 => doc.open_picker = 1,
                5 => doc.open_select = 1,
                6 => doc.style_dirty = true,
                _ => doc.needs_animation_frame = true,
            }
            assert!(!BrowserView::pointer_cursor_shareable(doc), "case={case}");
            doc.dragging_range = 0; doc.editor.mouse_down = false; doc.pointer_buttons = 0;
            doc.drag_source = 0; doc.open_picker = 0; doc.open_select = 0;
            doc.on_form_event = None; doc.style_dirty = false; doc.needs_animation_frame = false;
        }
        let id = view.document().unwrap().get_element_by_id("content").unwrap();
        // Exercise the canonical SVG-trigger target marker without a document-wide scan.
        view.document_mut().unwrap().find_webcore_mut(id).unwrap().svg_tree_path = Some(Vec::new());
        let before = crate::dom::top_layer::pointer_hit_samples();
        view.handle_mouse_move_with_cursor(10.0, 10.0);
        assert_eq!(crate::dom::top_layer::pointer_hit_samples() - before, 2);
    }

    #[test]
    fn event_local_pointer_cursor_shared_read_guards_and_zoom_fallback() {
        let mut view = BrowserView::new(96.0, 64.0, PageLoadOptions::default());
        let handle = crate::browser::BrowserDocument::new(crate::parse_html(
            "<style>body{margin:0}div{width:60px;height:30px;cursor:pointer}</style><div></div>"));
        view.attach_document(handle.clone());
        let mut pixels = Pixmap::new(96, 64).unwrap();
        view.paint_into(&mut pixels, 0, 0, 1.0);
        let before = crate::dom::top_layer::pointer_hit_samples();
        let (_, cursor) = view.handle_mouse_move_with_cursor(10.0, 10.0);
        assert_eq!(crate::dom::top_layer::pointer_hit_samples() - before, 2);
        // The event's mutable guard must have been dropped before cursor_at reads.
        let read = handle.read();
        assert_ne!(read.hovered_box, 0);
        drop(read);
        assert_eq!(cursor, view.cursor_at(10.0, 10.0));
        let (mut view, mut pixels) = painted(1.0);
        event_local_warm(&mut view, &mut pixels, 1.0);
        assert!(view.visual_zoom.set(2.0, (0.0, 0.0), (96.0, 64.0)));
        let before = crate::dom::top_layer::pointer_hit_samples();
        let (_, cursor) = view.handle_mouse_move_with_cursor(10.0, 10.0);
        assert_eq!(crate::dom::top_layer::pointer_hit_samples() - before, 2);
        assert_eq!(cursor, view.cursor_at(10.0, 10.0));
    }

    #[test]
    fn event_local_pointer_cursor_completed_navigation_form_handler_admits() {
        let (mut view, mut pixels) = painted(1.0);
        view.install_form_navigation_handler("https://completed-presentation.test/");
        assert!(view.document().unwrap().on_form_event.is_some());
        event_local_warm(&mut view, &mut pixels, 1.0);
        let called = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let callback_count = called.clone();
        view.document_mut().unwrap().on_form_event = Some(Box::new(move |_| {
            callback_count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }));
        let before = crate::dom::top_layer::pointer_hit_samples();
        view.handle_mouse_move_with_cursor(10.0, 10.0);
        assert_eq!(crate::dom::top_layer::pointer_hit_samples() - before, 1);
        assert_eq!(called.load(std::sync::atomic::Ordering::SeqCst), 0);
        view.document_mut().unwrap().dragging_range = 1;
        assert!(!BrowserView::pointer_cursor_shareable(&view.document().unwrap()),
            "the default action capable of invoking the form callback must deny sharing");
    }

    #[test]
    fn hovered_tooltip_uses_the_nearest_title_then_failed_image_alt() {
        let (mut view, _) = painted_with_extra(1.0,
            "<p title='Outer' style='position:fixed;left:0;top:30px;margin:0;width:96px;height:30px'>\
             <b id=inner style='position:absolute;left:0;top:0;width:20px;height:10px'>x</b>\
             <i title='' style='position:absolute;left:30px;top:0;width:20px;height:10px'>y</i>\
             </p><img src='' alt=' Missing picture ' style='position:fixed;left:70px;top:2px'>");
        let mut tooltip_at = |x: f32, y: f32| { view.handle_mouse_move(x, y); view.hovered_tooltip() };
        assert_eq!(tooltip_at(5.0, 35.0).as_deref(), Some("Outer"), "an untitled child inherits");
        assert_eq!(tooltip_at(35.0, 35.0), None, "an empty title hides its ancestors'");
        assert_eq!(tooltip_at(10.0, 10.0), None, "no title anywhere");
        assert_eq!(tooltip_at(5.0, 50.0).as_deref(), Some("Outer"));
        assert_eq!(tooltip_at(78.0, 8.0).as_deref(), Some("Missing picture"),
            "an untitled failed image offers its alt text");
    }

    #[test]
    fn event_local_pointer_cursor_native_control_motion_preserves_value_dpr() {
        for scale in [1.0, 2.0] {
            let (mut view, mut pixels) = painted_with_extra(scale,
                "<input id=control type=checkbox checked style='position:fixed;left:70px;top:4px;width:20px;height:20px;margin:0'>");
            let id = view.document().unwrap().get_element_by_id("control").unwrap();
            let before_checked = view.document().unwrap().get_node(id).unwrap().checkedness;
            view.handle_mouse_move(76.0, 10.0);
            view.update_streamed_frame_before_paint();
            view.paint_into(&mut pixels, 3, 4, scale);
            assert_eq!(view.document().unwrap().hovered_box, id);
            assert!(BrowserView::pointer_cursor_shareable(&view.document().unwrap()));
            let before = crate::dom::top_layer::pointer_hit_samples();
            let (_, cursor) = view.handle_mouse_move_with_cursor(76.0, 10.0);
            assert_eq!(crate::dom::top_layer::pointer_hit_samples() - before, 1);
            assert_eq!(cursor, view.cursor_at(76.0, 10.0));
            assert_eq!(view.document().unwrap().get_node(id).unwrap().checkedness, before_checked);
        }
    }

    #[test]
    fn event_local_pointer_cursor_scroll_resize_hover_exact_original_sequence_dpr() {
        for scale in [1.0, 2.0] {
            let extra = "<style>#content{position:fixed;left:4px;top:4px;cursor:pointer}\
                #content:hover{background:#d53048;transform:translateX(2px)}\
                </style><div style='height:600px;width:700px'></div>";
            let (mut actual, _) = painted_with_extra(scale, extra);
            let (mut baseline, _) = painted_with_extra(scale, extra);
            for phase in 0..5 {
                match phase {
                    1 => { assert_eq!(actual.scroll_to(20.0, 60.0), baseline.scroll_to(20.0, 60.0)); }
                    2 => { actual.resize(104.0, 72.0); baseline.resize(104.0, 72.0); }
                    3 => { assert_eq!(actual.handle_wheel(0.0, 20.0), baseline.handle_wheel(0.0, 20.0)); }
                    4 => { assert_eq!(actual.scroll_to(0.0, 0.0), baseline.scroll_to(0.0, 0.0)); }
                    _ => {}
                }
                for point in [(10.0, 10.0), (12.0, 10.0), (85.0, 45.0), (10.0, 10.0)] {
                    let before = crate::dom::top_layer::pointer_hit_samples();
                    let result = actual.handle_mouse_move_with_cursor(point.0, point.1);
                    let samples = crate::dom::top_layer::pointer_hit_samples() - before;
                    assert!((1..=2).contains(&samples), "phase={phase} DPR={scale} samples={samples}");
                    let changed = baseline.handle_mouse_move(point.0, point.1);
                    let cursor = baseline.cursor_at(point.0, point.1);
                    assert_eq!(result, (changed, cursor), "phase={phase} DPR={scale}");
                    let a = actual.document().unwrap();
                    let b = baseline.document().unwrap();
                    assert_eq!((a.hovered_box, a.prev_hovered_box, a.hover_changed, a.scroll_x, a.scroll_y),
                        (b.hovered_box, b.prev_hovered_box, b.hover_changed, b.scroll_x, b.scroll_y));
                    drop((a, b));
                    actual.update_streamed_frame_before_paint();
                    baseline.update_streamed_frame_before_paint();
                    let mut pixels = Pixmap::new((actual.width * scale) as u32 + 6,
                        (actual.height * scale) as u32 + 8).unwrap();
                    let mut expected = pixels.clone();
                    actual.paint_into(&mut pixels, 3, 4, scale);
                    baseline.paint_into(&mut expected, 3, 4, scale);
                    assert!(pixels.data() == expected.data(), "phase={phase} point={point:?} DPR={scale}");
                }
            }
        }
    }

    fn painted(scale: f32) -> (Box<BrowserView>, Pixmap) {
        painted_with_extra(scale, "")
    }

    impl BrowserView {
        pub(crate) fn assert_persistent_rgba_completed_publication(
            mut attempt: impl FnMut(&mut BrowserView, &mut Pixmap, u32, f32,
                Option<(CompletedViewportPresentationKey, u32)>, bool)
                -> (Option<CompletedViewportPresentationKey>, usize),
        ) {
            fn host(view: &BrowserView, rows: u32, scale: f32) -> Pixmap {
                Pixmap::new((view.width * scale).ceil() as u32,
                    (view.height * scale).ceil() as u32 + rows).unwrap()
            }
            fn cold(view: &BrowserView, pixels: &Pixmap, rows: u32, scale: f32) -> Pixmap {
                let mut renderer = Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false));
                let mut doc = view.stream_frame.as_ref().unwrap().doc.clone();
                let mut page = Pixmap::new((view.width * scale).ceil() as u32,
                    (view.height * scale).ceil() as u32).unwrap();
                renderer.render_in_viewport(&mut doc, &mut page, scale, Some((view.width, view.height)));
                let mut expected = pixels.clone();
                expected.draw_pixmap(0, rows as i32, page.as_ref(), &tiny_skia::PixmapPaint::default(),
                    tiny_skia::Transform::identity(), None);
                expected
            }
            for scale in [1.0, 2.0] {
                for case in 0..8 {
                    let (mut view, _) = painted_with_extra(scale,
                        "<img id=late width=8 height=8><div style='height:200px'></div>");
                    let rows = (12.0 * scale) as u32;
                    let mut pixels = host(&view, rows, scale);
                    let (key, calls) = attempt(&mut view, &mut pixels, rows, scale, None, true);
                    assert_eq!(calls, 1, "first copy must actually paint DPR={scale}");
                    let key = key.expect("actual copy returns the real completed page key");
                    assert!(view.completed_viewport_presentation_key(scale) == Some(key));
                    assert!(pixels.data() == cold(&view, &pixels, rows, scale).data());
                    if case == 0 {
                        let reuses = view.completed_viewport_reuses;
                        let paints = view.completed_viewport_renderer_paints;
                        for sample in 0..24 {
                            let mut paint = tiny_skia::Paint::default();
                            paint.set_color_rgba8(20 + sample, 140, 60, 255);
                            pixels.fill_rect(tiny_skia::Rect::from_xywh(0.0, 0.0,
                                pixels.width() as f32, rows as f32).unwrap(), &paint,
                                tiny_skia::Transform::identity(), None);
                            let expected = cold(&view, &pixels, rows, scale);
                            let (returned, calls) = attempt(&mut view, &mut pixels, rows, scale,
                                Some((key, rows)), true);
                            assert!(returned == Some(key));
                            assert_eq!(calls, 0, "DPR={scale} chrome sample={sample}");
                            assert!(pixels.data() == expected.data(), "exact cold DPR={scale} sample={sample}");
                        }
                        assert_eq!(view.completed_viewport_reuses, reuses, "no backing-copy entry");
                        assert_eq!(view.completed_viewport_renderer_paints, paints, "no page engine entry");
                        continue;
                    }
                    match case {
                        1 => view.renderer.font_system = crate::layout::inline_layout::cache_test_font_system(true),
                        2 => {
                            let frame = view.stream_frame.as_mut().unwrap();
                            let id = frame.doc.get_element_by_id("late").unwrap();
                            let url = "https://completed-presentation.test/late.png";
                            let image = frame.doc.find_webcore_for_layout_mut(id).unwrap();
                            image.attributes.insert("src", url);
                            crate::html::resolve_img_source_for_device_pixel_ratio(
                                image, "https://completed-presentation.test/", 96.0, 64.0, scale);
                            assert_eq!(image.resolved_src, url);
                            let (tx, rx) = mpsc::sync_channel(1);
                            frame.doc.pending_images = Some(rx);
                            tx.send(crate::types::PendingImageResult::Loaded {
                                node_id: id, path: Vec::new(), target: crate::types::PendingImageTarget::Element,
                                url: url.into(), decoded: crate::html::DecodedImage::Raster(
                                    Arc::new(vec![180, 20, 60, 255].repeat(64)), 8, 8),
                            }).unwrap();
                            drop(tx);
                            view.last_stream_frame_update = Some(Instant::now() - STREAM_PROGRESS_INTERVAL);
                            assert!(view.drive_headless_idle());
                            assert!(view.document().unwrap().get_node(id).unwrap().image_data.is_some());
                        }
                        3 => { view.resize(100.0, 68.0); pixels = host(&view, rows, scale); }
                        4 => { view.document_navigation_pending = true; view.load_id += 1; }
                        5 => view.request_visible_input_presentation(),
                        6 => { assert!(view.scroll_to(0.0, 10.0)); }
                        _ => {} // A host overlay leaves page pixels current but makes reuse ineligible.
                    }
                    let eligible = case != 7;
                    if eligible {
                        assert!(view.completed_viewport_presentation_key(scale).is_none(),
                            "mutation must reject before publication case={case} DPR={scale}");
                    } else {
                        assert!(view.completed_viewport_presentation_key(scale).is_some());
                    }
                    let (_, calls) = attempt(&mut view, &mut pixels, rows, scale, Some((key, rows)), eligible);
                    assert_eq!(calls, 1, "stale/obscured destination case={case} DPR={scale}");
                    if case == 4 { view.document_navigation_pending = false; }
                    if case == 5 {
                        let token = view.visible_input_presentation_token().expect("fallback painted pending input");
                        assert!(view.acknowledge_visible_input_presentation(token));
                    }
                    // Do not rehabilitate old pixels merely by removing a blocker.
                    view.completed_viewport_paint = None;
                    view.scroll_priority_frame = false;
                    view.update_streamed_frame_before_paint();
                    view.renderer.invalidate_display_list();
                    let (fresh, calls) = attempt(&mut view, &mut pixels, rows, scale, Some((key, rows)), true);
                    assert_eq!(calls, 1);
                    assert!(fresh.is_none(), "canonical paint does not certify a backing copy");
                    assert!(view.completed_viewport_presentation_key(scale).is_some(),
                        "fresh publication case={case} DPR={scale}: {}", view.page_reuse_diagnostic(scale));
                    assert!(pixels.data() == cold(&view, &pixels, rows, scale).data(),
                        "fresh canonical pixels case={case} DPR={scale}");
                    let (fresh, calls) = attempt(&mut view, &mut pixels, rows, scale, None, true);
                    assert_eq!(calls, 1, "new platform certificate requires an actual backing copy");
                    let fresh = fresh.expect("actual backing copy certifies the fresh publication");
                    assert!(fresh != key);
                    if case == 2 {
                        let doc = view.document().unwrap();
                        let image = doc.get_node(doc.get_element_by_id("late").unwrap()).unwrap();
                        assert_eq!(image.resolved_src, "https://completed-presentation.test/late.png");
                        assert_eq!((image.image_width, image.image_height), (8, 8));
                        assert_eq!(image.image_data.as_deref().map(Vec::as_slice),
                            Some(vec![180, 20, 60, 255].repeat(64).as_slice()));
                    }
                    assert!(pixels.data() == cold(&view, &pixels, rows, scale).data(),
                        "fresh canonical pixels case={case} DPR={scale}");
                    let expected = pixels.clone();
                    let (returned, calls) = attempt(&mut view, &mut pixels, rows, scale, Some((fresh, rows)), true);
                    assert!(returned == Some(fresh));
                    assert_eq!(calls, 0);
                    assert!(pixels.data() == expected.data());
                }
            }
        }
    }

    fn painted_with_extra(scale: f32, extra: &str) -> (Box<BrowserView>, Pixmap) {
        let mut view = Box::new(BrowserView::new(96.0, 64.0, PageLoadOptions::default()));
        view.renderer = Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false));
        view.stream_frame = Some(EngineFrame::empty(96.0, 64.0));
        let base = "https://completed-presentation.test/";
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(base,
            &format!("<!doctype html><style>body{{margin:0;background:white}}div{{width:60px;height:22px;background:#19b969;border:2px solid red}}</style><body><div id=content></div>{extra}"));
        view.stream_frame.as_mut().unwrap().finish_loading();
        view.stream_frame.as_mut().unwrap().set_device_pixel_ratio(scale);
        assert!(view.update_streamed_frame_before_paint());
        if !extra.is_empty() {
            for _ in 0..8 { view.update_embedded_views(); }
            view.update_streamed_frame_before_paint();
        }
        let mut pixels = Pixmap::new((96.0 * scale).ceil() as u32 + 6,
            (64.0 * scale).ceil() as u32 + 8).unwrap();
        view.paint_into(&mut pixels, 3, 4, scale);
        assert!(view.completed_viewport_presentation_key(scale).is_some());
        (view, pixels)
    }

    #[test]
    fn svg_use_hover_switches_leaves_in_a_retained_browser_view() {
        let (mut view, mut pixels) = painted_with_extra(1.0, concat!(
            "<style>rect { fill: red } rect:hover { fill: green }</style>",
            "<svg width='96' height='20' style='position:absolute;left:0;top:30px'>",
            "<defs><g id='icon'><rect width='20' height='20'/>",
            "<rect x='22' width='20' height='20'/></g></defs>",
            "<use id='host' href='#icon'/></svg>",
        ));
        let view = view.as_mut();
        let ink = |pixels: &Pixmap| [13, 35].map(|x| {
            let color = pixels.pixel(x, 44).unwrap();
            (color.red(), color.green(), color.blue())
        });
        let red = (255, 0, 0);
        let green = (0, 128, 0);
        assert_eq!(ink(&pixels), [red; 2]);

        assert!(view.handle_mouse_move(10.0, 40.0));
        view.paint_into(&mut pixels, 3, 4, 1.0);
        assert_eq!(ink(&pixels), [green, red]);
        if let Some(token) = view.visible_input_presentation_token() {
            assert!(view.acknowledge_visible_input_presentation(token));
        }
        view.paint_into(&mut pixels, 3, 4, 1.0);
        assert!(view.completed_viewport_presentation_key(1.0).is_some());
        let host = view.stream_frame.as_ref().unwrap().doc.hovered_box;
        assert!(host != 0);
        let mut committed = Pixmap::new(96, 64).unwrap();
        let frame = view.stream_frame.as_ref().unwrap();
        assert!(view.renderer.render_committed_pixels(&frame.doc, &mut committed, 1.0, 96.0, 64.0));

        assert!(view.handle_mouse_move(32.0, 40.0));
        let frame = view.stream_frame.as_ref().unwrap();
        assert_eq!(frame.doc.hovered_box, host);
        assert_eq!(view.renderer.completed_viewport_rejection(&frame.doc, 1.0, 96.0, 64.0), Some("svg_use_hover"));
        assert!(!view.renderer.render_committed_pixels(&frame.doc, &mut committed, 1.0, 96.0, 64.0));
        assert!(view.completed_viewport_presentation_key(1.0).is_none());
        view.paint_into(&mut pixels, 3, 4, 1.0);
        assert_eq!(ink(&pixels), [red, green]);
    }

    #[test]
    fn unfocused_input_scroll_rejects_stale_retained_viewport_before_idle() {
        let (mut view, mut pixels) = painted_with_extra(1.0, concat!(
            "<input id='editor' value='WWWWWWiiiiii' style='position:absolute;left:0;top:24px;",
            "appearance:none;border:0;padding:0;width:44px;height:24px;",
            "font:20px/1 Rune Cache Fixture;background:yellow'>",
        ));
        let before = pixels.data().to_vec();
        let mut committed = Pixmap::new(96, 64).unwrap();
        let css_box = view.stream_frame.as_ref().unwrap();
        let id = css_box.doc.get_element_by_id("editor").unwrap();
        let limit = css_box.doc.element_scroll_width(id) - css_box.doc.client_width(id);
        assert!(limit > 0.0);
        assert_eq!(css_box.doc.focused_box, 0);
        assert!(view.renderer.render_committed_pixels(&css_box.doc, &mut committed, 1.0, 96.0, 64.0));
        assert!(view.completed_viewport_presentation_key(1.0).is_some());

        let frame = view.stream_frame.as_mut().unwrap();
        frame.doc.element_scroll_to(id, 10000.0, 0.0);
        assert_eq!(frame.doc.element_scroll_left(id), limit);
        assert_eq!(view.renderer.completed_viewport_rejection(&frame.doc, 1.0, 96.0, 64.0),
            Some("horizontal_input_scroll"));
        assert!(!view.renderer.render_committed_pixels(&frame.doc, &mut committed, 1.0, 96.0, 64.0));
        assert!(view.completed_viewport_presentation_key(1.0).is_none());
        view.paint_into(&mut pixels, 3, 4, 1.0);
        assert!(pixels.data() != before.as_slice(), "immediate paint reveals new input pixels");
        let frame = view.stream_frame.as_mut().unwrap();
        assert_eq!(view.renderer.completed_viewport_rejection(&frame.doc, 1.0, 96.0, 64.0), None);
        frame.doc.run_scroll_steps();
        view.paint_into(&mut pixels, 3, 4, 1.0);
        assert!(view.completed_viewport_presentation_key(1.0).is_some(), "recorded offset permits reuse");
    }

    const HIDDEN_PUBLICATION_CHILD: &str = "<iframe id=child style='visibility:hidden;position:absolute;left:10px;top:30px;width:24px;height:18px;border:0' srcdoc='Hidden'></iframe>";

    fn stationary_painted(scale: f32, property: &str, value: &str) -> (Box<BrowserView>, Pixmap, u32) {
        let (mut view, mut pixels) = painted(scale);
        let doc = &mut view.stream_frame.as_mut().unwrap().doc;
        let id = doc.get_element_by_id("content").unwrap();
        doc.animation_overrides.insert(id, vec![(property.into(), value.into())]);
        assert!(view.completed_viewport_presentation_key(scale).is_none());
        view.renderer.invalidate_display_list();
        pixels.fill(tiny_skia::Color::from_rgba8(23, 47, 91, 255));
        view.paint_into(&mut pixels, 3, 4, scale);
        assert!(view.completed_viewport_presentation_key(scale).is_some());
        (view, pixels, id)
    }

    fn stationary_cold_pixels(view: &BrowserView, host: &Pixmap, scale: f32) -> Pixmap {
        let mut renderer = Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false));
        let mut doc = view.stream_frame.as_ref().unwrap().doc.clone();
        let mut backing = Pixmap::new((view.width * scale).ceil() as u32,
            (view.height * scale).ceil() as u32).unwrap();
        renderer.render_in_viewport(&mut doc, &mut backing, scale, Some((view.width, view.height)));
        let mut expected = host.clone();
        expected.fill(tiny_skia::Color::from_rgba8(23, 47, 91, 255));
        expected.draw_pixmap(3, 4, backing.as_ref(), &tiny_skia::PixmapPaint::default(),
            tiny_skia::Transform::identity(), None);
        expected
    }

    #[test]
    fn scoped_transition_activation_replaces_the_retained_owner_pixels() {
        use crate::dom::view_transition::{VtEnd, VtPhase};

        let (mut view, mut pixels) = painted_with_extra(1.0, "
            <style>
            #content { background:red }
            #peer { position:absolute; left:67px; top:0; width:22px; height:22px; background:blue }
            ::view-transition-group(root), ::view-transition-image-pair(root),
            ::view-transition-old(root), ::view-transition-new(root) { animation:none }
            ::view-transition-old(root) { opacity:0 }
            ::view-transition-new(root) { opacity:1 }
            </style><div id=peer></div>");
        let pixel = |image: &Pixmap, x, y| {
            let color = image.pixel(x, y).unwrap();
            (color.red(), color.green(), color.blue())
        };
        let (one, two, first, second) = {
            let view = view.as_mut();
            let doc = &mut view.stream_frame.as_mut().unwrap().doc;
            let one = doc.get_element_by_id("content").unwrap();
            let two = doc.get_element_by_id("peer").unwrap();
            let (first, _) = doc.start_element_view_transition(one, vec![]);
            let (second, _) = doc.start_element_view_transition(two, vec![]);
            assert_eq!(view.renderer.capture_element_view_transition_old(doc, one, first), None);
            assert_eq!(view.renderer.capture_element_view_transition_old(doc, two, second), None);
            doc.set_attribute(one, "style", "background:lime");
            doc.set_attribute(two, "style", "background:yellow");
            (one, two, first, second)
        };
        view.update_streamed_frame_before_paint();
        view.paint_into(&mut pixels, 3, 4, 1.0);
        assert_eq!(pixel(&pixels, 13, 14), (255, 0, 0));
        assert_eq!(pixel(&pixels, 76, 14), (0, 0, 255));
        let held = view.completed_viewport_presentation_key(1.0);
        assert!(held.is_some(), "{:?}", view.page_reuse_diagnostic(1.0));

        let activate = |view: &mut BrowserView, owner, id| {
            let doc = &mut view.stream_frame.as_mut().unwrap().doc;
            view.renderer.activate_element_view_transition(doc, owner, id)
        };
        assert_eq!(activate(view.as_mut(), one, second), None);
        assert!(view.completed_viewport_presentation_key(1.0) == held);
        assert_eq!(activate(view.as_mut(), one, first), None);
        let frame = view.stream_frame.as_ref().unwrap();
        assert_eq!(view.renderer.completed_viewport_rejection(&frame.doc, 1.0, view.width, view.height),
            Some("scoped_view_transition_frame"));
        assert!(view.completed_viewport_presentation_key(1.0).is_none());
        view.paint_into(&mut pixels, 3, 4, 1.0);
        assert_eq!(pixel(&pixels, 13, 14), (0, 255, 0));
        assert_eq!(pixel(&pixels, 76, 14), (0, 0, 255));

        let doc = &mut view.stream_frame.as_mut().unwrap().doc;
        assert_eq!(doc.active_element_view_transition(one).unwrap().phase, VtPhase::Animating);
        assert_eq!(doc.active_element_view_transition(two).unwrap().phase, VtPhase::UpdateCallbackCalled);
        assert_eq!(doc.element_view_transition_frame(one, first), Some(VtEnd::Finished(first)));
        assert_eq!(doc.active_element_view_transition(two).unwrap().id, second);
        view.update_streamed_frame_before_paint();
        view.paint_into(&mut pixels, 3, 4, 1.0);
        assert_eq!(pixel(&pixels, 13, 14), (0, 255, 0));
        assert_eq!(pixel(&pixels, 76, 14), (0, 0, 255));
    }

    #[test]
    fn stationary_animation_completed_viewport_exact_pixels_and_zero_repaints() {
        for scale in [1.0, 2.0] {
            for (property, value) in [("opacity", ".55"), ("transform", "translate(6px,3px)")] {
                let (mut view, expected, _) = stationary_painted(scale, property, value);
                assert_eq!(expected.data(), stationary_cold_pixels(&view, &expected, scale).data());
                let paints = view.completed_viewport_renderer_paints;
                let key = view.completed_viewport_presentation_key(scale).unwrap();
                for _ in 0..8 {
                    let mut actual = expected.clone();
                    actual.fill(tiny_skia::Color::from_rgba8(23, 47, 91, 255));
                    assert!(view.paint_into_with_presentation_key(&mut actual, 3, 4, scale) == Some(key));
                    assert_eq!(actual.data(), expected.data());
                    assert_eq!(view.completed_viewport_renderer_paints, paints);
                }
            }
        }
    }

    #[test]
    fn stationary_animation_completed_viewport_change_and_removal_require_canonical_paint() {
        for scale in [1.0, 2.0] {
            let (mut view, mut pixels, id) = stationary_painted(scale, "opacity", ".55");
            for value in [Some(".25"), None] {
                let doc = &mut view.stream_frame.as_mut().unwrap().doc;
                if let Some(value) = value {
                    doc.animation_overrides.insert(id, vec![("opacity".into(), value.into())]);
                } else { doc.animation_overrides.remove(&id); }
                assert!(view.completed_viewport_presentation_key(scale).is_none());
                assert!(!view.reuse_completed_viewport(&mut pixels, 3, 4, scale));
                let expected = stationary_cold_pixels(&view, &pixels, scale);
                view.renderer.invalidate_display_list();
                view.paint_into(&mut pixels, 3, 4, scale);
                assert_eq!(pixels.data(), expected.data());
                assert!(view.completed_viewport_presentation_key(scale).is_some());
            }
        }
    }

    #[test]
    fn stationary_animation_completed_viewport_preserves_owner_and_font_fences() {
        for scale in [1.0, 2.0] {
            for case in 0..8 {
                let (mut view, mut pixels, id) = stationary_painted(scale, "opacity", ".55");
                match case {
                    0 => view.stream_frame.as_mut().unwrap().doc.active_animations.push(crate::types::AnimState {
                        element_id: id, animation: crate::types::ParsedAnimation::default(),
                        start_time: Instant::now(), paused_at: None, start_event_fired: false,
                        last_iteration_event: 0, list_order: 0, end_event_fired: false,
                        phase: crate::types::AnimationPhase::Active, script_play_state: None,
                        web_animation: false, persist_view_transition_target: false, script_timing: false,
                        effect_override: Default::default(), playback_rate: 1.0,
                    }),
                    1 => { view.stream_frame.as_mut().unwrap().doc.transition_states.insert(id, Vec::new()); }
                    2 => view.stream_frame.as_mut().unwrap().doc.style_dirty = true,
                    3 => view.stream_frame.as_mut().unwrap().doc.root.layout.layout_dirty = true,
                    4 => view.stream_frame.as_mut().unwrap().doc.open_select = id,
                    5 => view.renderer.font_system = crate::layout::inline_layout::cache_test_font_system(true),
                    6 => view.width += 1.0,
                    _ => view.request_visible_input_presentation(),
                }
                assert!(view.completed_viewport_presentation_key(scale).is_none(), "case={case} DPR={scale}");
                assert!(!view.reuse_completed_viewport(&mut pixels, 3, 4, scale), "case={case} DPR={scale}");
            }
        }
    }

    #[test]
    fn hidden_publication_pending_work_preserves_exact_parent_pixels() {
        for scale in [1.0, 2.0] {
            let (mut view, expected) = painted_with_extra(scale, HIDDEN_PUBLICATION_CHILD);
            let id = view.document().unwrap().get_element_by_id("child").unwrap();
            let child = view.embedded_views.get_mut(&id).unwrap();
            child.load_event_pending = true;
            child.view.loading = true;
            child.view.request_visible_input_presentation();
            child.view.embedded_work_deferred = true;
            view.embedded_work_deferred = true;
            assert!(view.embedded_publication_owners_ready());
            let mut actual = expected.clone();
            actual.fill(tiny_skia::Color::TRANSPARENT);
            assert!(view.reuse_completed_viewport(&mut actual, 3, 4, scale));
            assert!(actual.data() == expected.data());
            let child = &view.embedded_views[&id];
            assert!(child.load_event_pending && child.view.loading && child.view.embedded_work_deferred);
            assert!(child.view.visible_input_presentation.is_some());
            assert!(view.embedded_work_deferred);
        }
    }

    #[test]
    fn hidden_publication_visibility_unknown_and_navigation_reject() {
        for case in 0..4 {
            let (mut view, mut pixels) = painted_with_extra(1.0, HIDDEN_PUBLICATION_CHILD);
            let id = view.document().unwrap().get_element_by_id("child").unwrap();
            view.embedded_views.get_mut(&id).unwrap().load_event_pending = true;
            match case {
                0 => {
                    view.document_mut().unwrap().set_attribute(id, "style",
                        "visibility:visible;position:absolute;left:10px;top:30px;width:24px;height:18px;border:0");
                    assert!(view.completed_viewport_paint.is_none());
                    view.relayout();
                }
                1 => view.embedded_discovery = None,
                2 => view.embedded_views.get_mut(&id).unwrap().view.document_navigation_pending = true,
                _ => view.embedded_views.get_mut(&id).unwrap().view.joint_navigation_pending = true,
            }
            assert!(!view.embedded_publication_owners_ready(), "case={case}");
            assert!(!view.reuse_completed_viewport(&mut pixels, 3, 4, 1.0), "case={case}");
        }
    }

    #[test]
    fn hidden_publication_mixed_ready_visible_child_keeps_exact_pixels() {
        for scale in [1.0, 2.0] {
            let extra = format!("{HIDDEN_PUBLICATION_CHILD}<iframe id=visible style='position:absolute;left:65px;top:30px;width:24px;height:18px;border:0' srcdoc='&lt;body style=background:red&gt;'></iframe>");
            let (mut view, expected) = painted_with_extra(scale, &extra);
            // The first child raster installation invalidates discovery. A
            // normal idle pass refreshes membership without replacing pixels.
            view.update_embedded_views();
            let hidden = view.document().unwrap().get_element_by_id("child").unwrap();
            let visible = view.document().unwrap().get_element_by_id("visible").unwrap();
            assert!(view.embedded_views[&visible].visible);
            assert!(view.completed_visible_children_current(scale));
            let child = view.embedded_views.get_mut(&hidden).unwrap();
            child.load_event_pending = true;
            child.view.loading = true;
            child.view.request_visible_input_presentation();
            child.view.embedded_work_deferred = true;
            assert!(!view.embedded_work_deferred);
            assert!(view.embedded_publication_owners_ready());
            let diagnostic = view.page_reuse_diagnostic(scale);
            assert_eq!(diagnostic["eligible"], true);
            assert!(diagnostic["owner_blockers"].as_array().unwrap().is_empty());
            let mut actual = expected.clone();
            actual.fill(tiny_skia::Color::TRANSPARENT);
            assert!(view.reuse_completed_viewport(&mut actual, 3, 4, scale));
            assert!(actual.data() == expected.data());
            assert!(view.embedded_views[&hidden].load_event_pending);
            view.embedded_work_deferred = true;
            assert!(!view.embedded_publication_owners_ready());
            assert!(!view.reuse_completed_viewport(&mut actual, 3, 4, scale));
            view.embedded_work_deferred = false;
            view.embedded_views.get_mut(&visible).unwrap().load_event_pending = true;
            assert!(!view.embedded_publication_owners_ready());
            assert!(!view.reuse_completed_viewport(&mut actual, 3, 4, scale));
        }
    }

    #[test]
    fn hidden_publication_load_callback_parent_mutation_retires_proof() {
        let (mut view, _) = painted_with_extra(1.0, HIDDEN_PUBLICATION_CHILD);
        let id = view.document().unwrap().get_element_by_id("child").unwrap();
        let content = view.document().unwrap().get_element_by_id("content").unwrap();
        view.document_mut().unwrap().add_event_listener(id, "load", Box::new(move |_, doc| {
            doc.set_attribute(content, "style", "background:blue");
        }), Default::default());
        for _ in 0..2 { view.update_embedded_views(); }
        let mut before = Pixmap::new(102, 72).unwrap();
        view.paint_into(&mut before, 3, 4, 1.0);
        assert!(view.completed_viewport_paint.is_some());
        view.embedded_views.get_mut(&id).unwrap().load_event_pending = true;
        assert!(view.completed_viewport_presentation_key(1.0).is_some());
        view.update_embedded_views();
        assert!(!view.embedded_views[&id].load_event_pending);
        assert!(view.completed_viewport_paint.is_none());
        assert!(!view.reuse_completed_viewport(&mut before, 3, 4, 1.0));
        assert_eq!(view.document().unwrap().get_node(content).unwrap().attributes.get("style").map(String::as_str),
            Some("background:blue"));
    }

    #[test]
    fn page_reuse_diagnostic_preserves_completed_publication_and_pixels() {
        for scale in [1.0, 2.0] {
            let (view, _) = painted(scale);
            let previous = view.completed_viewport_paint;
            let serial = view.completed_viewport_serial;
            let pixels = view.viewport_pixmap.as_ref().unwrap().data().to_vec();
            let report = view.page_reuse_diagnostic(scale);
            assert_eq!(report["eligible"], true);
            assert!(report["first_reason"].is_null());
            assert!(report["publication_candidate_reason"].is_null());
            assert_eq!(report["owner_current"], true);
            assert_eq!(report["renderer_reusable"], true);
            assert_eq!(report["availability"]["frame_private_idle_inputs"], true);
            assert_eq!(report["frame"]["idle_inputs"]["needs_layout"], false);
            assert!(report["frame"]["idle_inputs"]["first_dirty_node"].is_null());
            assert!(view.completed_viewport_paint == previous);
            assert_eq!(view.completed_viewport_serial, serial);
            assert_eq!(view.viewport_pixmap.as_ref().unwrap().data(), pixels);
            assert!(serde_json::from_str::<serde_json::Value>(&report.to_string()).is_ok());
        }
    }

    #[test]
    fn page_reuse_diagnostic_reports_missing_publication_current_blocker() {
        let (mut view, _) = painted(1.0);
        view.completed_viewport_paint = None;
        view.loading = true;
        let report = view.page_reuse_diagnostic(1.0);
        assert_eq!(report["first_reason"], "no_publication");
        assert_eq!(report["publication_candidate_reason"], "loading");
        assert_eq!(report["owner_current"], false);
        assert!(view.completed_viewport_paint.is_none());
    }

    #[test]
    fn page_reuse_diagnostic_reports_renderer_stamp_backing_and_invalid_scale() {
        let (mut view, _) = painted(1.0);
        view.set_retained_pictures_software(true);
        assert_eq!(view.page_reuse_diagnostic(1.0)["publication_candidate_reason"], "renderer_not_reusable");
        assert_eq!(view.page_reuse_diagnostic(1.0)["renderer_inner_reason"], "display_list_dirty");
        assert_eq!(view.page_reuse_diagnostic(1.0)["availability"]["renderer_inner_reason"], true);
        let (mut view, _) = painted(1.0);
        view.width += 1.0;
        assert_eq!(view.page_reuse_diagnostic(1.0)["first_reason"], "stamp_mismatch");
        let (mut view, _) = painted(1.0);
        view.viewport_pixmap = None;
        assert_eq!(view.page_reuse_diagnostic(1.0)["first_reason"], "no_backing");
        let report = view.page_reuse_diagnostic(f32::NAN);
        assert!(report["scale"].is_null());
        assert!(serde_json::from_str::<serde_json::Value>(&report.to_string()).is_ok());
    }

    #[test]
    fn completed_page_presentation_key_survives_exact_reuse_without_rendering() {
        for scale in [1.0, 1.25, 2.0] {
            let (mut view, expected) = painted(scale);
            let key = view.completed_viewport_presentation_key(scale).unwrap();
            let paints = view.completed_viewport_renderer_paints;
            for step in 1..=3 {
                assert!(view.completed_viewport_presentation_key(scale) == Some(key));
                let mut actual = Pixmap::new(expected.width(), expected.height()).unwrap();
                let returned = view.paint_into_with_presentation_key(&mut actual, 3, 4, scale);
                assert!(returned == Some(key));
                assert_eq!(actual.data(), expected.data());
                assert!(view.completed_viewport_presentation_key(scale) == Some(key));
                assert_eq!(view.completed_viewport_renderer_paints, paints);
                assert_eq!(view.completed_viewport_reuses, step);
            }
        }
    }

    #[test]
    fn completed_page_presentation_rejects_other_document_with_identical_stamp_fields() {
        let (first, _) = painted(1.0);
        let (mut second, _) = painted(1.0);
        let key = first.completed_viewport_presentation_key(1.0).unwrap();
        let mut other_stamp = second.completed_viewport_stamp(1.0).unwrap();
        assert_ne!(key.document_address, other_stamp.document_address);
        other_stamp.document_address = key.document_address;
        assert!(key.paint.stamp == other_stamp, "fixture must differ only in document identity");
        second.completed_viewport_paint = Some(key.paint);
        assert!(second.completed_viewport_presentation_key(1.0).is_none());
    }

    #[test]
    fn completed_page_presentation_return_requires_actual_complete_backing_reuse() {
        let (mut view, expected) = painted(1.0);
        view.completed_viewport_paint = None;
        let paints = view.completed_viewport_renderer_paints;
        let mut actual = Pixmap::new(expected.width(), expected.height()).unwrap();
        assert!(view.paint_into_with_presentation_key(&mut actual, 3, 4, 1.0).is_none());
        assert_eq!(view.completed_viewport_renderer_paints, paints + 1);
        assert_eq!(actual.data(), expected.data());
        let key = view.completed_viewport_presentation_key(1.0).unwrap();
        assert!(view.paint_into_with_presentation_key(&mut actual, 3, 4, 1.0) == Some(key));
        assert_eq!(view.completed_viewport_renderer_paints, paints + 1);
        assert_eq!(actual.data(), expected.data());

        view.completed_viewport_paint = None;
        let mut direct = Pixmap::new(96, 64).unwrap();
        assert!(view.paint_into_with_presentation_key(&mut direct, 0, 0, 1.0).is_none());
        assert!(view.completed_viewport_paint.is_some_and(|proof|
            proof.source == CompletedViewportSource::Direct));
        assert!(view.completed_viewport_presentation_key(1.0).is_none());
        assert!(view.paint_into_with_presentation_key(&mut actual, 3, 4, 1.0).is_none());
        assert_eq!(actual.data(), expected.data());
        assert!(view.completed_viewport_presentation_key(1.0).is_some());
        assert!(view.paint_into_with_presentation_key(&mut direct, -1, 0, 1.0).is_none());
        assert!(view.completed_viewport_presentation_key(1.0).is_none());
    }

    #[test]
    fn completed_page_presentation_rejects_stale_inputs_and_non_backing_pixels() {
        for case in 0..10 {
            let (mut view, _) = painted(1.0);
            let paints = view.completed_viewport_renderer_paints;
            match case {
                0 => view.stream_frame.as_mut().unwrap().doc.scroll_y = 1.0,
                1 => view.stream_frame.as_mut().unwrap().doc.style_dirty = true,
                2 => view.stream_frame.as_mut().unwrap().doc.native_state_dirty = true,
                3 => view.stream_frame.as_mut().unwrap().doc.layout_generation += 1,
                4 => view.width += 1.0,
                5 => view.viewport_pixmap = Some(Pixmap::new(95, 64).unwrap()),
                6 => view.viewport_pixmap = None,
                7 => view.completed_viewport_paint.as_mut().unwrap().source = CompletedViewportSource::Direct,
                8 => { drop(view.document_mut().unwrap()); }
                9 => view.renderer.font_system = crate::layout::inline_layout::cache_test_font_system(false),
                _ => unreachable!(),
            }
            assert!(view.completed_viewport_presentation_key(1.0).is_none(), "case {case}");
            assert_eq!(view.completed_viewport_renderer_paints, paints);
        }
        let (view, _) = painted(1.0);
        for scale in [2.0, 0.0, f32::NAN, f32::INFINITY] {
            assert!(view.completed_viewport_presentation_key(scale).is_none());
        }
    }
}

#[cfg(test)]
mod external_video_overlay_tests {
    use super::*;

    #[test]
    fn layout_memory_accounts_control_length_context_allocation() {
        let mut layout = crate::types::LayoutBox::default();
        let without_context = layout_bytes(&layout);
        layout.control_length_context = Some(Box::new(crate::types::ControlLengthContext::default()));
        assert_eq!(layout_bytes(&layout) - without_context,
            std::mem::size_of::<crate::types::ControlLengthContext>());
    }

    #[test]
    fn svg_mask_retained_memory_counts_shared_slots_and_documents_once() {
        let mut view = owned_view();
        let mut baseline = BrowserMemoryStats::default();
        view.add_document_memory_stats(&mut baseline);
        let document = std::sync::Arc::new(crate::svg::parse_svg_document(
            "<svg><defs><mask id='m'><rect width='20' height='10' fill='white'/></mask></defs></svg>").unwrap());
        let document_bytes = crate::images::cache::retained_svg_document_bytes(&document, &mut Default::default());
        let mut masks = crate::types::DecodedMaskImages::default();
        masks.set_svg_with_source(0, crate::types::RetainedSvgMaskSource {
            document, fragment: "m".into(),
        }, "sprite.svg#m".into());
        let slot_bytes = std::mem::size_of_val(&masks) + masks.heap_storage_bytes();
        let masks = std::sync::Arc::new(masks);
        let doc = &mut view.stream_frame.as_mut().unwrap().doc;
        for name in ["first", "second"] {
            let id = doc.get_element_by_id(name).unwrap();
            doc.find_webcore_mut(id).unwrap().mask_images = Some(masks.clone());
        }
        let mut shared = BrowserMemoryStats::default();
        view.add_document_memory_stats(&mut shared);
        assert_eq!(shared.dom_estimated_bytes - baseline.dom_estimated_bytes, slot_bytes);
        assert_eq!(shared.decoded_dom_image_bytes - baseline.decoded_dom_image_bytes, document_bytes);
        let doc = &mut view.stream_frame.as_mut().unwrap().doc;
        let second = doc.get_element_by_id("second").unwrap();
        let copied = std::sync::Arc::make_mut(doc.find_webcore_mut(second).unwrap().mask_images.as_mut().unwrap());
        assert_eq!(copied.svg_sources().count(), 1);
        let mut separate_slots = BrowserMemoryStats::default();
        view.add_document_memory_stats(&mut separate_slots);
        assert_eq!(separate_slots.decoded_dom_image_bytes, shared.decoded_dom_image_bytes);
        assert!(separate_slots.dom_estimated_bytes > shared.dom_estimated_bytes);
        let doc = &mut view.stream_frame.as_mut().unwrap().doc;
        for name in ["first", "second"] {
            let id = doc.get_element_by_id(name).unwrap();
            doc.find_webcore_mut(id).unwrap().mask_images = None;
        }
        let mut retired = BrowserMemoryStats::default();
        view.add_document_memory_stats(&mut retired);
        assert_eq!(retired.dom_estimated_bytes, baseline.dom_estimated_bytes);
        assert_eq!(retired.decoded_dom_image_bytes, baseline.decoded_dom_image_bytes);
    }

    #[test]
    fn svg_background_retained_memory_shares_documents_and_resources_with_masks() {
        let mut view = owned_view();
        let mut baseline = BrowserMemoryStats::default();
        view.add_document_memory_stats(&mut baseline);
        let pixels = std::sync::Arc::new(vec![255; 8 * 4 * 4]);
        let mut document = crate::svg::parse_svg_document(
            "<svg width='20' height='10'><image href='photo.png' width='20' height='10'/></svg>").unwrap();
        assert!(document.attach_external_resource("https://example.test/photo.png", "https://example.test/",
            crate::html::DecodedImage::Raster(pixels.clone(), 8, 4)));
        let document = std::sync::Arc::new(document);
        let document_bytes = crate::images::cache::retained_svg_document_bytes(&document, &mut Default::default());
        let source = crate::types::SvgBackgroundSource { layer_index: None,
            document: document.clone(), source_key: String::new(), resolution: 1.0,
            animation_eligible: false, start_time: None, overrides: Vec::new() };
        let doc = &mut view.stream_frame.as_mut().unwrap().doc;
        for name in ["first", "second"] {
            let id = doc.get_element_by_id(name).unwrap();
            let node = doc.find_webcore_mut(id).unwrap();
            node.svg_background_sources.push(source.clone());
            let mut additional = source.clone();
            additional.layer_index = Some(0);
            node.svg_background_sources.push(additional);
            let snapshot = node.clone();
            assert!(std::sync::Arc::ptr_eq(&snapshot.svg_background_sources[0].document, &document));
        }
        let second = doc.get_element_by_id("second").unwrap();
        doc.find_webcore_mut(second).unwrap().image_data = Some(pixels);
        let mut shared = BrowserMemoryStats::default();
        view.add_document_memory_stats(&mut shared);
        assert_eq!(shared.decoded_dom_image_bytes - baseline.decoded_dom_image_bytes, document_bytes);
        assert!(shared.dom_estimated_bytes > baseline.dom_estimated_bytes);
        let doc = &mut view.stream_frame.as_mut().unwrap().doc;
        let first = doc.get_element_by_id("first").unwrap();
        let mut masks = crate::types::DecodedMaskImages::default();
        masks.set_svg_with_source(0, crate::types::RetainedSvgMaskSource {
            document, fragment: "m".into(),
        }, "sprite.svg#m".into());
        doc.find_webcore_mut(first).unwrap().mask_images = Some(std::sync::Arc::new(masks));
        let mut with_mask = BrowserMemoryStats::default();
        view.add_document_memory_stats(&mut with_mask);
        assert_eq!(with_mask.decoded_dom_image_bytes, shared.decoded_dom_image_bytes);
    }

    fn owned_view() -> BrowserView {
        let mut view = BrowserView::new(320.0, 200.0, PageLoadOptions::default());
        view.stream_frame = Some(EngineFrame::new(crate::parse_html(
            "<video id=first></video><div><video id=second></video></div>"), 320.0, 200.0));
        view
    }

    #[test]
    fn external_video_overlay_warm_idle_and_setter_do_not_rescan_tree() {
        let mut view = owned_view();
        let first = view.document().unwrap().get_element_by_id("first").unwrap();
        assert!(view.external_video_overlay_ids().is_empty());
        let scans = view.external_video_overlay_scans;
        for _ in 0..64 { assert!(view.external_video_overlay_ids().is_empty()); }
        assert_eq!(view.external_video_overlay_scans, scans);
        assert!(view.set_external_video_overlay(first, true));
        for _ in 0..64 { assert_eq!(view.external_video_overlay_ids(), vec![first]); }
        assert!(!view.set_external_video_overlay(first, true));
        assert_eq!(view.external_video_overlay_scans, scans);
        assert!(view.set_external_video_overlay(first, false));
        assert!(view.external_video_overlay_ids().is_empty());
        assert_eq!(view.external_video_overlay_scans, scans);
    }

    #[test]
    fn external_video_overlay_mutable_escapes_reconcile_added_removed_and_changed_ids() {
        let mut view = owned_view();
        let (first, second) = {
            let doc = view.document().unwrap();
            (doc.get_element_by_id("first").unwrap(), doc.get_element_by_id("second").unwrap())
        };
        assert!(view.set_external_video_overlay(first, true));
        let scans = view.external_video_overlay_scans;
        {
            let mut doc = view.document_mut().unwrap();
            doc.find_webcore_mut(second).unwrap().external_video_overlay = true;
            doc.remove(first);
        }
        assert_eq!(view.external_video_overlay_ids(), vec![second]);
        assert_eq!(view.external_video_overlay_scans, scans + 1);
        {
            let (mut doc, _) = view.document_and_renderer_current_mut().unwrap();
            doc.find_webcore_mut(second).unwrap().external_video_overlay = false;
        }
        assert!(view.external_video_overlay_ids().is_empty());
        assert_eq!(view.external_video_overlay_scans, scans + 2);
        let added = {
            let mut doc = view.document_mut().unwrap();
            let mut video = WebCore::new("video"); video.external_video_overlay = true;
            let id = video.node_id; doc.root.children.push(video); id
        };
        assert_eq!(view.external_video_overlay_ids(), vec![added]);
    }

    #[test]
    fn external_video_overlay_navigation_replacement_and_empty_document_retire_old_ids() {
        let mut view = owned_view();
        let first = view.document().unwrap().get_element_by_id("first").unwrap();
        assert!(view.set_external_video_overlay(first, true));
        view.load_id = view.load_id.wrapping_add(1);
        view.stream_frame.as_mut().unwrap().doc = crate::parse_html(
            "<p>Prefix</p><section><span>Different structure</span></section><video id=replacement></video>");
        assert!(view.external_video_overlay_ids().is_empty());
        let replacement = view.document().unwrap().get_element_by_id("replacement").unwrap();
        assert_ne!(replacement, first, "distinct-document fixture must not reuse the old video's ID");
        assert!(!view.set_external_video_overlay(first, true));
        assert!(view.set_external_video_overlay(replacement, true));
        assert_eq!(view.external_video_overlay_ids(), vec![replacement]);
        view.load_id = view.load_id.wrapping_add(1);
        view.stream_frame.as_mut().unwrap().doc = crate::parse_html("<video id=reused></video>");
        let reused = view.document().unwrap().get_element_by_id("reused").unwrap();
        assert_eq!(reused, first, "parser IDs are scoped to the current document");
        assert!(view.external_video_overlay_ids().is_empty(), "replacement must not inherit overlay flags");
        assert!(view.set_external_video_overlay(reused, true), "reused numeric ID identifies a valid new video");
        assert_eq!(view.external_video_overlay_ids(), vec![reused]);
        view.stream_frame = None;
        assert!(view.external_video_overlay_ids().is_empty());
        view.stream_frame = Some(EngineFrame::new(crate::parse_html("<p>Different document</p>"), 320.0, 200.0));
        assert!(view.external_video_overlay_ids().is_empty());
    }

    #[test]
    fn external_video_overlay_shared_writer_cannot_leave_stale_cached_ids() {
        let document = crate::browser::BrowserDocument::new(crate::parse_html("<video id=shared></video>"));
        let id = document.read().get_element_by_id("shared").unwrap();
        let mut view = BrowserView::new(320.0, 200.0, PageLoadOptions::default());
        view.attach_document(document.clone());
        assert!(view.external_video_overlay_ids().is_empty());
        document.write().find_webcore_mut(id).unwrap().external_video_overlay = true;
        assert_eq!(view.external_video_overlay_ids(), vec![id]);
        document.write().remove(id);
        assert!(view.external_video_overlay_ids().is_empty());
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ExternalVideoOverlayStamp {
    load_id: usize,
    document: usize,
    root: u32,
    layout_generation: u64,
    streamed_html_len: usize,
}

struct ExternalVideoOverlayIndex {
    stamp: ExternalVideoOverlayStamp,
    ids: Vec<u32>,
}

/// Opaque browser-page area. This is the unit a GUI toolkit should embed.
/// An uncanceled page context-menu request. Embedders choose their own UI.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContextMenuRequest {
    pub target: u32,
    pub x: f32,
    pub y: f32,
}

pub struct BrowserView {
    renderer: Renderer,
    visual_zoom: visual_zoom::VisualZoom,
    visual_zoom_pixmap: Option<Pixmap>,
    visual_zoom_redraw: bool,
    doc: Option<crate::browser::BrowserDocument>,
    stream_frame: Option<EngineFrame>,
    history_cache: std::collections::VecDeque<CachedHistoryPage>,
    history_cache_bytes: usize,
    current_history_id: Option<u64>,
    same_document_history: Vec<SameDocumentEntry>,
    fragment_scroll_pending: bool,
    pending_hash_events: Vec<(String, String)>,
    streamed_html_len: usize,
    initial_stream_batch_started: Option<Instant>,
    stream_paint_ready: bool,
    stream_canvas_color: Option<crate::Color>,
    stream_needs_layout: bool,
    stream_layout_committed: bool,
    background_geometry_preparation: bool,
    viewport_first_layout: bool,
    checkpoint_native_presentation: bool,
    checkpoint_paint: Option<BrowserCheckpointPaint>,
    #[cfg(test)]
    checkpoint_recordings: usize,
    media_presentation_gating: bool,
    external_video_overlays: Option<ExternalVideoOverlayIndex>,
    #[cfg(test)]
    external_video_overlay_scans: usize,
    embedded_visual_deferred: bool,
    html_parse_backlog: bool,
    interaction_layout_pending: bool,
    /// Target of the current wheel transaction, reused while it holds.
    wheel_transaction: Option<WheelTransaction>,
    native_caret_reveal_pending: bool,
    url: String,
    title: String,
    loading: bool,
    scroll_priority_frame: bool,
    visible_input_presentation: Option<VisibleInputPresentation>,
    visible_input_serial: u64,
    visible_input_painted: Option<u64>,
    input_background_turn_due: bool,
    pointer_position: (f32, f32),
    native_selection_drag: Option<(u32, usize)>,
    context_menu_request: Option<ContextMenuRequest>,
    next_frame_deadline: Option<Instant>,
    last_stream_frame_update: Option<Instant>,
    navigation_paint_started: Option<Instant>,
    width: f32,
    height: f32,
    viewport_pixmap: Option<Pixmap>,
    completed_viewport_paint: Option<CompletedViewportPaint>,
    completed_viewport_serial: u64,
    #[cfg(test)]
    completed_viewport_reuses: usize,
    #[cfg(test)]
    completed_viewport_renderer_paints: usize,
    options: PageLoadOptions,
    load_id: usize,
    document_navigation_pending: bool,
    joint_navigation_pending: bool,
    #[cfg(test)]
    tx: mpsc::Sender<BrowserViewLoadResult>,
    rx: mpsc::Receiver<BrowserViewLoadResult>,
    prepared_rx: Option<(usize, ParsedPageLoadReceiver)>,
    deferred_load_result: Option<BrowserViewLoadResult>,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
    pending_navigate: Arc<Mutex<Option<String>>>,
    embedded_views: std::collections::HashMap<u32, embedded::EmbeddedView>,
    empty_embedded_discovery: Option<embedded::EmptyEmbeddedDiscovery>,
    embedded_discovery: Option<embedded::EmbeddedDiscovery>,
    embedded_poll_cursor: usize,
    embedded_work_deferred: bool,
    #[cfg(test)]
    embedded_discovery_scans: usize,
    embedded_depth: usize,
    focused_embedded: Option<u32>,
    hovered_embedded: Option<u32>,
    embedded_scale: f32,
    embedded_count: Arc<std::sync::atomic::AtomicUsize>,
    embedded_pixels: Arc<std::sync::atomic::AtomicUsize>,
    embedded_sandbox: embedded::SandboxRestrictions,
    inherited_origin_url: Option<String>,
    pending_target_navigation: Vec<embedded::TargetNavigation>,
    auxiliary_navigations: std::collections::VecDeque<embedded::TargetNavigation>,
    pending_downloads: std::collections::VecDeque<(String, Option<String>)>,
}

const HISTORY_CACHE_MAX_PAGES: usize = 2;
const HISTORY_CACHE_MAX_BYTES: usize = 128 * 1024 * 1024;
const STREAM_PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

struct CachedHistoryPage {
    id: u64,
    title: String,
    frame: EngineFrame,
    streamed_html_len: usize,
    bytes: usize,
    entries: Vec<SameDocumentEntry>,
    embedded_views: std::collections::HashMap<u32, embedded::EmbeddedView>,
}

#[derive(Clone)]
struct SameDocumentEntry {
    id: u64,
    url: String,
    scroll: (f32, f32),
    children: Vec<(u32, String)>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct BrowserMemoryStats {
    pub history_cache_entries: usize,
    pub history_cache_bytes: usize,
    pub viewport_surface_bytes: usize,
    pub renderer_cached_content_surface_bytes: usize,
    pub renderer_cached_surface_bytes: usize,
    pub tile_surface_bytes: usize,
    pub tile_count: usize,
    pub display_list_commands: usize,
    pub display_list_estimated_bytes: usize,
    pub display_list_inline_bytes: usize,
    pub display_list_heap_bytes: usize,
    pub display_list_text_bytes: usize,
    pub display_list_image_bytes: usize,
    pub display_list_vector_bytes: usize,
    pub raw_resource_cache_entries: usize,
    pub raw_resource_cache_bytes: usize,
    pub parsed_css_cache_entries: usize,
    pub parsed_css_cache_bytes: usize,
    pub decoded_image_cache_entries: usize,
    pub decoded_image_cache_bytes: usize,
    pub dom_nodes: usize,
    pub image_nodes: usize,
    pub dom_estimated_bytes: usize,
    pub layout_estimated_bytes: usize,
    pub style_estimated_bytes: usize,
    pub unique_styles: usize,
    pub line_cache_estimated_bytes: usize,
    pub matched_rules_estimated_bytes: usize,
    pub stylesheet_estimated_bytes: usize,
    pub decoded_dom_image_bytes: usize,
}

fn string_bytes(value: &str) -> usize {
    value.len()
}

fn fallback_title_from_url(url: &str) -> String {
    url.split('/')
        .filter(|part| !part.is_empty())
        .next_back()
        .unwrap_or("Untitled")
        .to_string()
}

fn node_string_bytes(node: &WebCore) -> usize {
    let mut bytes = string_bytes(&node.tag)
        .saturating_add(string_bytes(&node.text))
        .saturating_add(string_bytes(&node.resolved_src));
    if let Some(value) = &node.value_state {
        bytes = bytes.saturating_add(string_bytes(value));
    }
    for (key, value) in node.attributes.iter() {
        bytes = bytes
            .saturating_add(string_bytes(key))
            .saturating_add(string_bytes(value));
    }
    bytes = bytes.saturating_add(
        node.data
            .capacity()
            .saturating_mul(std::mem::size_of::<(String, String)>()),
    );
    for (key, value) in &node.data {
        bytes = bytes
            .saturating_add(string_bytes(key))
            .saturating_add(string_bytes(value));
    }
    bytes
}

fn line_cache_bytes(layout: &crate::types::LayoutBox) -> usize {
    let mut bytes = layout
        .line_cache
        .capacity()
        .saturating_mul(std::mem::size_of::<crate::types::LayoutLine>());
    for line in &layout.line_cache {
        bytes = bytes
            .saturating_add(
                line.visual_segments
                    .capacity()
                    .saturating_mul(std::mem::size_of::<crate::types::VisualSegment>()),
            )
            .saturating_add(
                line.char_x
                    .capacity()
                    .saturating_mul(std::mem::size_of::<f32>()),
            );
    }
    bytes
}

fn layout_bytes(layout: &crate::types::LayoutBox) -> usize {
    std::mem::size_of::<crate::types::LayoutBox>()
        .saturating_add(layout.control_length_context.as_ref().map_or(0, |_| {
            std::mem::size_of::<crate::types::ControlLengthContext>()
        }))
        .saturating_add(line_cache_bytes(layout))
        .saturating_add(layout.box_fragments.capacity()
            .saturating_mul(std::mem::size_of::<crate::types::Rect>()))
        .saturating_add(layout.client_rect_publication.as_deref().map_or(0, |publication| {
            std::mem::size_of_val(publication)
                .saturating_add(publication.sources.as_deref().map_or(0, std::mem::size_of_val))
                .saturating_add(publication.sources.as_deref().unwrap_or(&[]).iter().map(|source| match source {
                crate::types::ClientRectSource::DescendantBox { path, .. } => std::mem::size_of_val(path.as_ref()),
                _ => 0,
            }).sum::<usize>())
        }))
        .saturating_add(
            layout
                .inline_runs
                .capacity()
                .saturating_mul(std::mem::size_of::<crate::types::InlineRun>()),
        )
        .saturating_add(
            layout
                .collapsed_border_segments
                .capacity()
                .saturating_mul(std::mem::size_of::<crate::types::CollapsedBorderSegment>()),
        )
}

fn style_string_bytes(style: &crate::types::ComputedStyle) -> usize {
    let mut bytes = 0usize;
    macro_rules! add {
        ($($field:ident).+) => {
            bytes = bytes.saturating_add(string_bytes(&style.$($field).+));
        };
    }
    add!(font.font_family);
    add!(text.custom_list_style_type);
    add!(layout.grid_column_start_name);
    add!(layout.grid_column_end_name);
    add!(layout.grid_row_start_name);
    add!(layout.grid_row_end_name);
    add!(layout.grid_area);
    bytes = bytes.saturating_add(style.box_.text_overflow.heap_bytes());
    add!(font.font_variant_alternates);
    add!(font.font_variant_caps);
    add!(font.font_variant_east_asian);
    add!(font.font_variant_emoji);
    add!(font.font_palette);
    add!(font.font_variant_ligatures);
    add!(font.font_variant_numeric);
    add!(font.font_variant_position);
    add!(before_content);
    add!(after_content);
    add!(marker_content);
    add!(border.border_image_source);
    add!(border.border_image_slice);
    add!(border.border_image_width);
    add!(border.border_image_outset);
    add!(border.border_image_repeat);
    add!(background.background_image_url);
    add!(text.text_combine_upright);
    add!(container_name);
    add!(text.list_style_image);
    add!(text.text_decoration_skip_ink);
    add!(text.text_emphasis_style);
    add!(text.text_emphasis_position);
    add!(text.ruby_position);
    add!(text.ruby_align);
    add!(text.ruby_overhang);
    add!(text.text_justify);
    add!(text.text_autospace);
    add!(text.text_spacing_trim);
    bytes = bytes.saturating_add(style.text.hyphenate_character.as_deref().map_or(0, string_bytes));
    add!(background.background_blend_mode);
    add!(overflow_anchor);
    add!(overflow_clip_margin);
    add!(anchor_name);
    add!(position_anchor);
    add!(view_transition_name);
    add!(animation_timeline);
    add!(scroll_timeline);
    add!(offset_path);
    add!(scrollbar_width);
    add!(scrollbar_gutter);
    add!(appearance);
    add!(field_sizing);
    add!(text.interpolate_size);
    add!(margin_trim);
    add!(text.forced_color_adjust);
    bytes
}

fn style_bytes(
    style: &crate::types::ComputedStyle,
    seen_custom_props: &mut std::collections::HashSet<usize>,
) -> usize {
    let mut bytes = std::mem::size_of::<crate::types::ComputedStyle>()
        .saturating_add(style_string_bytes(style))
        .saturating_add(
            style
                .effects.box_shadow
                .capacity()
                .saturating_mul(std::mem::size_of::<crate::types::BoxShadow>()),
        )
        .saturating_add(
            style
                .layout.grid_col_line_names
                .capacity()
                .saturating_mul(std::mem::size_of::<(String, Vec<usize>)>()),
        )
        .saturating_add(
            style
                .layout.grid_row_line_names
                .capacity()
                .saturating_mul(std::mem::size_of::<(String, Vec<usize>)>()),
        );
    for map in [&style.layout.grid_col_line_names, &style.layout.grid_row_line_names] {
        for (key, value) in map {
            bytes = bytes.saturating_add(string_bytes(key)).saturating_add(
                value
                    .capacity()
                    .saturating_mul(std::mem::size_of::<usize>()),
            );
        }
    }
    let props_ptr = std::sync::Arc::as_ptr(&style.custom_props) as usize;
    if seen_custom_props.insert(props_ptr) {
        bytes = bytes
            .saturating_add(std::mem::size_of::<usize>() * 2)
            .saturating_add(std::mem::size_of::<std::collections::HashMap<String, String>>())
            .saturating_add(
                style
                    .custom_props
                    .capacity()
                    .saturating_mul(std::mem::size_of::<(String, String)>() + 1),
            );
        for (name, value) in style.custom_props.iter() {
            bytes = bytes
                .saturating_add(string_bytes(name))
                .saturating_add(string_bytes(value));
        }
    }
    if let Some(rare) = &style.rare {
        bytes = bytes.saturating_add(std::mem::size_of_val(rare.as_ref()));
    }
    bytes = bytes.saturating_add(crate::css::box_alignment::retained_heap_bytes(style));
    bytes = bytes.saturating_add(crate::css::grid_parse::retained_grid_placement_heap_bytes(style, seen_custom_props));
    bytes = bytes.saturating_add(crate::css::decoration_thickness::retained_heap_bytes(style, seen_custom_props));
    macro_rules! boxed_style {
        ($field:ident) => {
            if let Some(child) = &style.$field {
                bytes = bytes.saturating_add(style_bytes(child, seen_custom_props));
            }
        };
    }
    boxed_style!(before_style);
    boxed_style!(after_style);
    boxed_style!(selection_style);
    boxed_style!(placeholder_style);
    boxed_style!(marker_style);
    boxed_style!(backdrop_style);
    boxed_style!(file_selector_button_style);
    boxed_style!(details_content_style);
    boxed_style!(spelling_error_style);
    boxed_style!(grammar_error_style);
    boxed_style!(first_line_style);
    boxed_style!(first_letter_style);
    boxed_style!(hover_style);
    boxed_style!(active_style);
    boxed_style!(visited_style);
    bytes
}

#[cfg(test)]
mod box_alignment_memory_tests {
    use super::*;

    #[test]
    fn box_alignment_memory_reports_sparse_array_once_per_style() {
        let mut style = crate::types::ComputedStyle::default();
        let before = style_bytes(&style, &mut Default::default());
        assert_eq!(crate::css::box_alignment::retained_heap_bytes(&style), 0);
        crate::css::apply_property(&mut style, "align-items", "unsafe center");
        let payload = crate::css::box_alignment::retained_heap_bytes(&style);
        assert!(payload > 0);
        let allocated = style_bytes(&style, &mut Default::default());
        assert_eq!(allocated - before, std::mem::size_of::<crate::types::RareStyle>() + payload);
        crate::css::apply_property(&mut style, "justify-self", "safe end");
        assert_eq!(style_bytes(&style, &mut Default::default()), allocated,
            "another slot shares the existing fixed-size array");
        crate::css::apply_property(&mut style, "align-items", "initial");
        crate::css::apply_property(&mut style, "justify-self", "initial");
        assert_eq!(crate::css::box_alignment::retained_heap_bytes(&style), 0);
        assert_eq!(style_bytes(&style, &mut Default::default()), allocated - payload);
    }
}

fn matched_rules_bytes(node: &WebCore) -> usize {
    let mut bytes = node
        .matched_rules
        .capacity()
        .saturating_mul(std::mem::size_of::<crate::types::MatchedRule>());
    for rule in &node.matched_rules {
        bytes = bytes
            .saturating_add(string_bytes(&rule.selector))
            .saturating_add(string_bytes(&rule.source))
            .saturating_add(string_bytes(&rule.layer))
            .saturating_add(
                rule.declarations
                    .capacity()
                    .saturating_mul(std::mem::size_of::<(String, String)>()),
            );
        for (name, value) in &rule.declarations {
            bytes = bytes
                .saturating_add(string_bytes(name))
                .saturating_add(string_bytes(value));
        }
    }
    bytes
}

fn stylesheet_bytes(sheet: &crate::css::Stylesheet) -> usize {
    let mut bytes = crate::css::grid_parse::prepared_grid_template_heap_bytes(sheet.rules.iter()
        .flat_map(|rule| rule.compiled_decls.iter().chain(rule.compiled_important.iter()))
        .map(|(_, value)| value))
        .saturating_add(std::mem::size_of::<crate::css::Stylesheet>())
        .saturating_add(
            sheet
                .rules
                .capacity()
                .saturating_mul(std::mem::size_of::<crate::css::CssRule>()),
        )
        .saturating_add(
            sheet
                .font_faces
                .capacity()
                .saturating_mul(std::mem::size_of::<crate::css::FontFaceDecl>()),
        )
        .saturating_add(
            sheet
                .page_rules
                .capacity()
                .saturating_mul(std::mem::size_of::<crate::css::PageRule>()),
        )
        .saturating_add(
            sheet
                .counter_styles
                .capacity()
                .saturating_mul(std::mem::size_of::<crate::css::CounterStyleRule>()),
        );
    for (name, value) in &sheet.variables {
        bytes = bytes
            .saturating_add(string_bytes(name))
            .saturating_add(string_bytes(value));
    }
    bytes = bytes.saturating_add(sheet.keyframes_heap_bytes());
    for layer in &sheet.layer_order {
        bytes = bytes.saturating_add(string_bytes(layer));
    }
    for (layer, condition) in &sheet.layer_declarations {
        bytes = bytes
            .saturating_add(string_bytes(layer))
            .saturating_add(condition.heap_bytes());
    }
    for rule in &sheet.rules {
        bytes = bytes
            .saturating_add(string_bytes(&rule.layer))
            .saturating_add(rule.media_condition.heap_bytes())
            .saturating_add(string_bytes(&rule.container_condition))
            .saturating_add(string_bytes(&rule.container_name))
            .saturating_add(string_bytes(&rule.original_selector))
            .saturating_add(
                rule.selectors
                    .capacity()
                    .saturating_mul(std::mem::size_of::<crate::css::CssSelector>()),
            )
            .saturating_add(
                rule.compiled_decls
                    .capacity()
                    .saturating_mul(std::mem::size_of::<(
                        crate::css::properties::PropertyId,
                        crate::types::CssValue,
                    )>()),
            )
            .saturating_add(rule.compiled_important.capacity().saturating_mul(
                std::mem::size_of::<(crate::css::properties::PropertyId, crate::types::CssValue)>(),
            ))
            .saturating_add(
                rule.scopes
                    .capacity()
                    .saturating_mul(std::mem::size_of::<crate::css::ScopeFrame>()),
            );
        for (name, value) in rule
            .declarations
            .iter()
            .chain(rule.important_declarations.iter())
        {
            bytes = bytes
                .saturating_add(string_bytes(name))
                .saturating_add(string_bytes(value));
        }
    }
    bytes
}

fn add_arc_bytes(
    seen: &mut std::collections::HashSet<usize>,
    total: &mut usize,
    data: &Option<Arc<Vec<u8>>>,
) {
    let Some(data) = data.as_ref() else {
        return;
    };
    let ptr = Arc::as_ptr(data) as usize;
    if seen.insert(ptr) {
        *total = total.saturating_add(data.len());
    }
}

fn add_arc_bytes_ref(
    seen: &mut std::collections::HashSet<usize>,
    total: &mut usize,
    data: &Arc<Vec<u8>>,
) {
    let ptr = Arc::as_ptr(data) as usize;
    if seen.insert(ptr) {
        *total = total.saturating_add(data.len());
    }
}

impl BrowserView {
    pub fn new(width: f32, height: f32, options: PageLoadOptions) -> Self {
        Self::with_renderer(width, height, options, Renderer::new())
    }

    pub fn new_streaming_fonts(width: f32, height: f32, options: PageLoadOptions) -> Self {
        Self::with_renderer(width, height, options, Renderer::new_streaming_fonts())
    }

    /// Install the completed baseline and commit text geometry before returning.
    pub fn refresh_system_fonts(&mut self) -> bool {
        if !self.renderer.refresh_system_fonts() {
            return false;
        }
        self.commit_system_font_change();
        true
    }

    fn commit_system_font_change(&mut self) {
        self.wire_streamed_font_resources();
        for page in &mut self.history_cache {
            crate::frame::mark_font_layout_dirty(&mut page.frame.doc.root);
            page.frame.mark_layout_dirty();
        }
        if let Some(frame) = self.stream_frame.as_mut() {
            frame.set_viewport(self.width, self.height);
            frame.commit_font_change();
            self.stream_needs_layout = false;
            self.stream_layout_committed |= frame.has_committed_body_layout();
            self.last_stream_frame_update = Some(Instant::now());
        } else if let Some(document) = self.doc.as_ref() {
            let mut doc = document.write_trusted();
            crate::frame::mark_font_layout_dirty(&mut doc.root);
            let engine = self.renderer.layout_engine();
            engine.viewport_h = self.height;
            if doc.style_dirty || doc.hover_changed {
                engine.layout(&mut doc, self.width);
            } else {
                engine.layout_no_cascade(&mut doc, self.width);
            }
        }
        self.interaction_layout_pending = false;
        self.renderer.acknowledge_system_font_reflow();
        self.renderer.invalidate_display_list();
        self.invalidate_backing();
        self.wake();
    }

    #[cfg(test)]
    pub(crate) fn try_new(width: f32, height: f32, options: PageLoadOptions) -> Option<Self> {
        Some(Self::with_renderer(
            width,
            height,
            options,
            Renderer::try_new()?,
        ))
    }

    fn with_renderer(
        width: f32,
        height: f32,
        mut options: PageLoadOptions,
        renderer: Renderer,
    ) -> Self {
        crate::prewarm_http_clients();
        crate::css::initialize_ua_stylesheet();
        let (tx, rx) = mpsc::channel();
        #[cfg(not(test))]
        drop(tx);
        ensure_cookie_jar(&mut options);
        Self {
            renderer,
            visual_zoom: visual_zoom::VisualZoom::default(),
            visual_zoom_pixmap: None,
            visual_zoom_redraw: false,
            doc: None,
            stream_frame: None,
            history_cache: std::collections::VecDeque::new(),
            history_cache_bytes: 0,
            current_history_id: None,
            same_document_history: Vec::new(),
            fragment_scroll_pending: false,
            pending_hash_events: Vec::new(),
            streamed_html_len: 0,
            initial_stream_batch_started: None,
            stream_paint_ready: false,
            stream_canvas_color: None,
            stream_needs_layout: false,
            stream_layout_committed: false,
            background_geometry_preparation: false,
            viewport_first_layout: false,
            checkpoint_native_presentation: false,
            checkpoint_paint: None,
            #[cfg(test)]
            checkpoint_recordings: 0,
            media_presentation_gating: false,
            external_video_overlays: None,
            #[cfg(test)]
            external_video_overlay_scans: 0,
            embedded_visual_deferred: false,
            html_parse_backlog: false,
            interaction_layout_pending: false,
            wheel_transaction: None,
            native_caret_reveal_pending: false,
            url: String::new(),
            title: String::new(),
            loading: false,
            scroll_priority_frame: false,
            visible_input_presentation: None,
            visible_input_serial: 0,
            visible_input_painted: None,
            input_background_turn_due: false,
            pointer_position: (0.0, 0.0),
            native_selection_drag: None,
            context_menu_request: None,
            next_frame_deadline: None,
            last_stream_frame_update: None,
            navigation_paint_started: None,
            width,
            height,
            viewport_pixmap: None,
            completed_viewport_paint: None,
            completed_viewport_serial: 0,
            #[cfg(test)]
            completed_viewport_reuses: 0,
            #[cfg(test)]
            completed_viewport_renderer_paints: 0,
            options,
            load_id: 0,
            #[cfg(test)]
            tx,
            rx,
            prepared_rx: None,
            deferred_load_result: None,
            wake: None,
            pending_navigate: Arc::new(Mutex::new(None)),
            document_navigation_pending: false,
            joint_navigation_pending: false,
            embedded_views: Default::default(),
            empty_embedded_discovery: None,
            embedded_discovery: None,
            embedded_poll_cursor: 0,
            embedded_work_deferred: false,
            #[cfg(test)]
            embedded_discovery_scans: 0,
            embedded_depth: 0,
            focused_embedded: None,
            hovered_embedded: None,
            embedded_scale: 1.0,
            embedded_count: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            embedded_pixels: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            embedded_sandbox: Default::default(),
            inherited_origin_url: None,
            pending_target_navigation: Vec::new(),
            auxiliary_navigations: Default::default(),
            pending_downloads: Default::default(),
        }
    }

    pub fn set_wake_callback(&mut self, wake: impl Fn() + Send + Sync + 'static) {
        self.wake = Some(Arc::new(wake));
        if let Some(document) = &self.doc {
            document.set_wake_callback(self.wake.clone());
        }
        // Registering a callback does not mutate DOM topology or invalidate
        // embedded-frame discovery, unlike the public document edit accessor.
        let doc = if let Some(frame) = self.stream_frame.as_mut() {
            Some(crate::browser::DocumentWrite::Borrowed(&mut frame.doc))
        } else {
            self.doc.as_ref().map(|document| document.write_trusted())
        };
        if let Some(mut doc) = doc {
            doc.validation_report_wake = self.wake.clone();
            if doc.validation_report_dirty {
                if let Some(wake) = &doc.validation_report_wake { wake(); }
            }
        }
    }

    /// Attach an existing live DOM without serializing or replacing its nodes.
    pub fn attach_document(&mut self, document: crate::browser::BrowserDocument) {
        self.reset_touch_for_document_switch();
        self.renderer.reset_native_progress();
        if let Some(previous) = &self.doc { previous.set_wake_callback(None); }
        document.set_wake_callback(self.wake.clone());
        self.reset_visible_input_presentation();
        self.navigation_paint_started = None;
        self.empty_embedded_discovery = None;
        self.embedded_discovery = None;
        self.native_selection_drag = None;
        self.load_id = self.load_id.wrapping_add(1);
        self.prepared_rx = None;
        self.stream_frame = None;
        self.checkpoint_paint = None;
        self.history_cache.clear();
        self.history_cache_bytes = 0;
        self.embedded_views.clear();
        self.focused_embedded = None;
        self.loading = false;
        {
            let mut doc = document.write_trusted();
            doc.validation_report_wake = self.wake.clone();
            self.url = doc.base_url.clone();
            self.title = doc.title.clone();
        }
        self.doc = Some(document);
        self.layout_active();
        self.invalidate_backing();
        self.wake();
    }

    pub fn register_trait_component(
        &mut self,
        tag: &str,
        component: impl crate::types::Component + 'static,
    ) {
        self.renderer.register_trait_component(tag, component);
        if let Some(frame) = self.stream_frame.as_mut() {
            frame.engine.component_registry = self.renderer.component_registry.clone();
        }
    }

    fn wake(&self) {
        if let Some(wake) = self.wake.as_ref() {
            wake();
        }
    }

    fn active_doc(&self) -> Option<crate::browser::DocumentRead<'_>> {
        if let Some(frame) = self.stream_frame.as_ref() {
            Some(crate::browser::DocumentRead::Borrowed(&frame.doc))
        } else {
            self.doc.as_ref().map(|document| document.read())
        }
    }

    fn queue_interaction_layout(&mut self) {
        if self
            .active_doc()
            .is_some_and(|doc| doc.style_dirty || doc.hover_changed || doc.has_dirty_layout())
        {
            self.interaction_layout_pending = true;
            if self.stream_frame.is_some() {
                self.stream_needs_layout = true;
            }
        }
    }

    fn reset_visible_input_presentation(&mut self) {
        self.visible_input_presentation = None;
        self.visible_input_painted = None;
        self.input_background_turn_due = false;
    }

    fn request_visible_input_presentation(&mut self) {
        if self.stream_content_uncommitted() { return; }
        self.visible_input_serial = self.visible_input_serial.wrapping_add(1);
        let deadline = self.visible_input_presentation.map_or_else(
            || Instant::now() + ANIMATION_FRAME_INTERVAL, |pending| pending.deadline);
        self.visible_input_presentation = Some(VisibleInputPresentation {
            serial: self.visible_input_serial, deadline,
        });
        self.visible_input_painted = None;
    }

    fn visible_input_priority_at(&self, now: Instant) -> bool {
        !self.input_background_turn_due
            && self.visible_input_presentation.is_some_and(|pending| now < pending.deadline)
    }

    pub(crate) fn visible_input_presentation_token(&self) -> Option<u64> {
        let pending = self.visible_input_presentation?;
        (self.visible_input_painted == Some(pending.serial)).then_some(pending.serial)
    }

    pub(crate) fn acknowledge_visible_input_presentation(&mut self, serial: u64) -> bool {
        if self.visible_input_presentation_token() != Some(serial) { return false; }
        self.visible_input_presentation = None;
        self.visible_input_painted = None;
        self.input_background_turn_due = true;
        for child in self.embedded_views.values_mut() {
            if let Some(token) = child.view.visible_input_presentation_token() {
                child.view.acknowledge_visible_input_presentation(token);
            }
        }
        self.wake();
        true
    }

    fn active_doc_mut(&mut self) -> Option<crate::browser::DocumentWrite<'_>> {
        self.active_doc_access_mut(false)
    }

    fn active_doc_access_mut(&mut self, external: bool) -> Option<crate::browser::DocumentWrite<'_>> {
        self.external_video_overlays = None;
        self.completed_viewport_paint = None;
        self.empty_embedded_discovery = None;
        self.embedded_discovery = None;
        let mut doc = if let Some(frame) = self.stream_frame.as_mut() {
            if external {
                Some(crate::browser::DocumentWrite::ExternalBorrowed {
                    document: Some(&mut frame.doc), changed: false,
                    pending: &mut self.stream_needs_layout, wake: self.wake.as_ref(),
                })
            } else { Some(crate::browser::DocumentWrite::Borrowed(&mut frame.doc)) }
        } else {
            self.doc.as_ref().map(|document| if external { document.write() } else { document.write_trusted() })
        }?;
        if !external { doc.validation_report_wake = self.wake.clone(); }
        Some(doc)
    }

    fn feed_streaming_chunk(&mut self, url: &str, html: &str) {
        self.empty_embedded_discovery = None;
        self.embedded_discovery = None;
        if self.stream_frame.is_none() {
            let mut frame = EngineFrame::new_preparsed_streaming(self.width, self.height, url);
            frame.engine.component_registry = self.renderer.component_registry.clone();
            frame.set_cache_dir(self.options.cache_dir.clone());
            frame.set_resource_wake(crate::profile::source_wake(self.wake.clone(),
                crate::profile::Phase::WakeFrameCallback));
            frame.doc.validation_report_wake = self.wake.clone();
            frame.set_media_presentation_gating(self.media_presentation_gating);
            frame.set_device_pixel_ratio(self.embedded_scale);
            self.stream_frame = Some(frame);
            self.checkpoint_paint = None;
            self.streamed_html_len = 0;
            self.initial_stream_batch_started = None;
            self.stream_paint_ready = false;
            self.stream_canvas_color = None;
            self.stream_needs_layout = true;
            self.stream_layout_committed = false;
            self.last_stream_frame_update = None;
        } else if self.streamed_html_len == 0
            && self
                .stream_frame
                .as_ref()
                .is_some_and(|frame| frame.doc.base_url != url)
        {
            if let Some(frame) = self.stream_frame.as_mut() {
                frame.start_preparsed_streaming(url);
            }
            self.stream_canvas_color = None;
            self.last_stream_frame_update = None;
        }
        if !html.is_empty() {
            self.initial_stream_batch_started.get_or_insert_with(Instant::now);
            if let Some(frame) = self.stream_frame.as_mut() {
                frame.feed_html_chunk(html.as_bytes());
                if !frame.doc.title.is_empty() {
                    self.title = frame.doc.title.clone();
                }
                let first_body = !self.stream_paint_ready && streamed_tree_can_paint(&frame.doc.root);
                self.stream_paint_ready |= first_body;
                if first_body {
                    frame.request_initial_body_cascade();
                }
            }
            self.streamed_html_len = self.streamed_html_len.saturating_add(html.len());
            self.stream_needs_layout = true;
        }
    }

    #[cfg(test)]
    fn feed_preparsed_chunk(&mut self, url: &str, source_bytes: usize, mutations: &[crate::DomMutation]) -> bool {
        let mut pending = crate::frame::ReadyHtmlPostprocessing::default();
        let changed = self.feed_preparsed_chunk_ready(url, source_bytes, mutations, &mut pending);
        if let Some(frame) = self.stream_frame.as_mut() {
            frame.finish_ready_html_postprocessing(&mut pending);
        }
        changed
    }

    fn feed_preparsed_chunk_ready(&mut self, url: &str, source_bytes: usize,
        mutations: &[crate::DomMutation], pending: &mut crate::frame::ReadyHtmlPostprocessing,
    ) -> bool {
        let total_bytes = self.streamed_html_len.saturating_add(source_bytes);
        if mutations.is_empty() {
            if self.streamed_html_len == 0 && self.stream_frame.as_ref()
                .is_some_and(|frame| frame.doc.base_url != url)
            {
                self.feed_streaming_chunk(url, "");
            }
            self.advance_embedded_discovery_byte_progress(self.streamed_html_len, total_bytes);
            self.streamed_html_len = total_bytes;
            return false;
        }
        self.feed_streaming_chunk(url, "");
        self.initial_stream_batch_started.get_or_insert_with(Instant::now);
        if let Some(frame) = self.stream_frame.as_mut() {
            frame.feed_preparsed_mutations_ready(mutations, pending);
            if !frame.doc.title.is_empty() {
                self.title = frame.doc.title.clone();
            }
            let first_body = !self.stream_paint_ready && streamed_tree_can_paint(&frame.doc.root);
            self.stream_paint_ready |= first_body;
            if first_body {
                frame.request_initial_body_cascade_ready(pending);
            }
        }
        self.streamed_html_len = total_bytes;
        self.stream_needs_layout = true;
        true
    }

    fn install_form_navigation_handler(&mut self, base_url: &str) {
        let _ = base_url;
        let handler = Box::new(move |event: &FormEvent| {
            if let FormEventKind::Submit(action) = &event.kind {
                let _ = action;
            }
        });
        if let Some(frame) = self.stream_frame.as_mut() {
            frame.doc.on_form_event = Some(handler);
        } else if let Some(document) = self.doc.as_ref() {
            let mut doc = document.write_trusted();
            doc.on_form_event = Some(handler);
        }
    }

    fn layout_active(&mut self) -> bool {
        if self.stream_frame.is_some() && !self.stream_layout_committed {
            return self.update_streamed_frame_before_paint();
        }
        self.wire_streamed_font_resources();
        let input_priority = self.visible_input_priority_at(Instant::now());
        if let Some(frame) = self.stream_frame.as_mut() {
            frame.set_viewport(self.width, self.height);
            let previous_generation = frame.doc.layout_generation;
            let scroll_priority = std::mem::take(&mut self.scroll_priority_frame)
                && self.stream_layout_committed;
            let update = {
                let _profile = crate::profile::span(if self.embedded_depth == 0 {
                    crate::profile::Phase::RootFrameUpdate
                } else {
                    crate::profile::Phase::ChildFrameUpdate
                });
                if input_priority && !scroll_priority {
                    frame.update_frame_detailed_with_visible_input_priority()
                } else { frame.update_frame_detailed_with_scroll_priority(scroll_priority) }
            };
            // Resolve caret scroll and possible metric-font promotion before
            // publishing a combined control/bitmap baseline.
            #[cfg(test)]
            if self.native_caret_reveal_pending {
                eprintln!("native owner layout update input_priority={input_priority} rebuild={} paint_only={} pixels={} native_changes={:?} layout_calls={} generation={previous_generation}->{}",
                    update.rebuild_display_list, update.paint_only_display_list_rebuild, update.pixel_updates.len(),
                    update.native_control_state_paints.as_ref().map(Vec::len), frame.engine.layout_call_count(), frame.doc.layout_generation);
            }
            if self.native_caret_reveal_pending
                && (self.stream_layout_committed || frame.doc.layout_generation != previous_generation)
                && !frame.doc.style_dirty && !frame.doc.has_dirty_layout()
            {
                self.native_caret_reveal_pending = false;
                self.renderer.reveal_native_control_caret(&mut frame.doc);
            }
            let resource_visible = self
                .renderer
                .invalidate_resource_paint_rects(&update.resource_paint_rects);
            if update.hover_paint_unchanged {
                self.renderer.acknowledge_unpainted_hover(frame.doc.hovered_box);
            }
            let mut visual_changed = update.changed || resource_visible;
            let mut native_bitmap_patched = false;
            if update.paint_only_display_list_rebuild && !update.rebuild_display_list {
                let bitmap_patched = update.pixel_updates_complete
                    && update.paint_rects == update.pixel_paint_rects
                    && update.resource_paint_rects.is_empty()
                    && self.renderer.patch_native_and_bitmap_pixels(&frame.doc,
                        &update.pixel_updates, update.native_control_state_paints.as_deref(),
                        self.embedded_scale, self.width, self.height);
                native_bitmap_patched = bitmap_patched;
                #[cfg(test)]
                if !bitmap_patched && !update.pixel_updates.is_empty() {
                    eprintln!("mixed BV layout admission rebuild={} paint_only={} complete={} rects_equal={} native_changes={:?} resources={}",
                        update.rebuild_display_list, update.paint_only_display_list_rebuild,
                        update.pixel_updates_complete, update.paint_rects == update.pixel_paint_rects,
                        update.native_control_state_paints.as_ref().map(Vec::len), update.resource_paint_rects.len());
                }
                if !bitmap_patched && !update.pixel_updates.is_empty() && update.paint_rects.is_empty() {
                    // No visible redraw, but scroll entry must not reuse stale payloads.
                    self.renderer.invalidate_paint_only_display_list();
                }
                let image_visible = if bitmap_patched {
                    self.renderer.dynamic_bitmap_paint_visible()
                } else {
                    self.renderer.invalidate_paint_rects(update.paint_rects.iter().copied())
                };
                let (animation_visible, non_transform_visible) = self
                    .renderer
                    .invalidate_sampled_animation_paint_damage(
                        update.animation_paint_damage.as_deref().unwrap_or_default(),
                        &frame.doc,
                        self.width,
                        self.height,
                    );
                visual_changed = animation_visible || resource_visible
                    || non_transform_visible
                    || image_visible;
                if non_transform_visible || (image_visible && !bitmap_patched) {
                    if !bitmap_patched && !update.pixel_updates.is_empty() {
                        // Rejected bitmap damage may extend through filters or
                        // destination effects beyond the reported image box.
                        self.renderer.invalidate_display_list();
                    } else if !image_visible && !resource_visible {
                        self.renderer.invalidate_animation_paint_only_display_list();
                    } else {
                        self.renderer.invalidate_paint_only_display_list();
                    }
                }
            } else if update.rebuild_display_list {
                self.renderer.invalidate_display_list();
            } else if update.changed {
                let (animation_visible, needs_record) = self.renderer.invalidate_sampled_animation_paint_damage(
                    update.animation_paint_damage.as_deref().unwrap_or_default(),
                    &frame.doc,
                    self.width,
                    self.height,
                );
                if needs_record { self.renderer.invalidate_animation_paint_only_display_list(); }
                visual_changed = animation_visible || resource_visible;
            }
            if let Some(delta) = &update.ordinary_hover_paint_delta {
                if !update.resource_paint_rects.is_empty()
                    || !self.renderer.invalidate_ordinary_hover_paint_delta(&frame.doc, delta)
                { self.renderer.invalidate_display_list(); }
                visual_changed = true;
            }
            if let Some(delta) = &update.native_control_hover_delta {
                if !update.resource_paint_rects.is_empty()
                    || !self.renderer.invalidate_native_control_hover_delta(&frame.doc, delta)
                {
                    self.renderer.invalidate_display_list();
                }
                visual_changed = true;
            }
            if let Some(changes) = &update.native_control_state_paints && !native_bitmap_patched {
                if !update.resource_paint_rects.is_empty()
                    || !self.renderer.invalidate_native_control_state_paints(&frame.doc, changes)
                {
                    self.renderer.invalidate_display_list();
                }
                visual_changed = true;
            }
            self.stream_needs_layout = false;
            visual_changed |= self.renderer.invalidate_horizontal_input_scrolls(&frame.doc,
                update.horizontal_input_scrolls.iter().copied());
            visual_changed |= self.renderer.apply_native_progress_tick(&update.native_progress);
            let body_committed = frame.has_committed_body_layout();
            visual_changed |= !self.stream_layout_committed && body_committed;
            self.stream_layout_committed |= body_committed;
            self.interaction_layout_pending = false;
            self.last_stream_frame_update = Some(Instant::now());
            return visual_changed;
        }
        self.empty_embedded_discovery = None;
        self.embedded_discovery = None;
        let Some(document) = self.doc.as_ref() else {
            return false;
        };
        let mut doc = document.write_trusted();
        if document.take_external_writes() { self.renderer.invalidate_native_progress_discovery(); }
        if doc.viewport_w != self.width || doc.viewport_h != self.height {
            crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
            doc.reevaluate_stylesheet_media_on_resize(self.width, self.height,
                crate::css::color_scheme_preference());
        }
        // Layout consumes style dirtiness. Preserve discovery invalidation
        // before that proof disappears, without invalidating on pure input.
        if doc.style_dirty { self.renderer.invalidate_native_progress_discovery(); }
        let engine = self.renderer.layout_engine();
        engine.viewport_h = self.height;
        engine.layout(&mut doc, self.width);
        self.renderer.invalidate_display_list();
        self.interaction_layout_pending = false;
        true
    }

    fn update_streamed_frame_before_paint(&mut self) -> bool {
        self.update_streamed_frame_once(None).0
    }

    fn update_streamed_frame_draining_ready_html(&mut self, budget: &IdlePollBudget) -> bool {
        let mut changed = false;
        loop {
            let (frame_changed, ready_html) = self.update_streamed_frame_once(Some(budget));
            changed |= frame_changed;
            if !ready_html { return changed; }
            changed |= self.poll_with_input_deadline(budget);
            if self.drain_pending_navigation() { return true; }
        }
    }

    fn update_streamed_frame_once(&mut self, budget: Option<&IdlePollBudget>) -> (bool, bool) {
        self.wire_streamed_font_resources();
        let input_priority = self.visible_input_priority_at(Instant::now());
        let budget = budget.filter(|_| !self.interaction_layout_pending
            && !self.scroll_priority_frame && !self.stream_layout_committed
            && !self.embedded_visual_deferred);
        let Some(frame) = self.stream_frame.as_mut() else {
            return (false, false);
        };
        frame.set_viewport(self.width, self.height);
        let defer_body = self.stream_paint_ready && !self.stream_layout_committed
            && frame.defer_initial_style_until_ready();
        if defer_body && !frame.initial_cascade_preparation_enabled() {
            return (false, false);
        }
        let canvas_only = !self.stream_paint_ready || defer_body;
        let previous_generation = frame.doc.layout_generation;
        let scroll_priority = std::mem::take(&mut self.scroll_priority_frame)
            && self.stream_layout_committed;
        let mut ready_html = false;
        let update = {
            let _profile = crate::profile::span(if self.embedded_depth == 0 {
                crate::profile::Phase::RootFrameUpdate
            } else {
                crate::profile::Phase::ChildFrameUpdate
            });
            if !canvas_only {
                if input_priority && !scroll_priority {
                    frame.update_frame_detailed_with_visible_input_priority()
                } else if !scroll_priority && let Some(budget) = budget {
                    let deferred = &mut self.deferred_load_result;
                    let rx = &self.rx;
                    let prepared = &self.prepared_rx;
                    let load_id = self.load_id;
                    frame.update_frame_with_initial_launch_guard(&mut || {
                        loop {
                            if budget.exhausted() { return true; }
                            let Some(result) = Self::take_ready_load_result_parts(deferred, rx, prepared)
                                else { return true; };
                            let id = match &result {
                                BrowserViewLoadResult::ParsedChunk { load_id, .. }
                                | BrowserViewLoadResult::ParsedComplete { load_id, .. }
                                | BrowserViewLoadResult::SvgDocument { load_id, .. } => *load_id,
                                #[cfg(test)]
                                BrowserViewLoadResult::HtmlChunk { load_id, .. }
                                | BrowserViewLoadResult::Complete { load_id, .. } => *load_id,
                            };
                            if id != load_id { continue; }
                            *deferred = Some(result);
                            ready_html = true;
                            return false;
                        }
                    })
                } else { frame.update_frame_detailed_with_scroll_priority(scroll_priority) }
            } else {
                frame.update_stream_canvas_styles()
            }
        };
        #[cfg(test)]
        if self.native_caret_reveal_pending {
            eprintln!("native owner stream update input_priority={input_priority} rebuild={} paint_only={} pixels={} native_changes={:?} layout_calls={} generation={previous_generation}->{}",
                update.rebuild_display_list, update.paint_only_display_list_rebuild, update.pixel_updates.len(),
                update.native_control_state_paints.as_ref().map(Vec::len), frame.engine.layout_call_count(), frame.doc.layout_generation);
        }
        if self.native_caret_reveal_pending
            && (self.stream_layout_committed || frame.doc.layout_generation != previous_generation)
            && !frame.doc.style_dirty && !frame.doc.has_dirty_layout()
        {
            self.native_caret_reveal_pending = false;
            self.renderer.reveal_native_control_caret(&mut frame.doc);
        }
        let previous_canvas = self.stream_canvas_color;
        let color = update.canvas_color.or_else(|| (canvas_only && update.rebuild_display_list).then(||
                Renderer::canvas_background_color(&frame.doc.root)
                    .unwrap_or(crate::types::Color::TRANSPARENT)));
        // Known transparency is a published canvas too; only None means unknown.
        self.stream_canvas_color = color.or(previous_canvas);
        let canvas_changed = previous_canvas != self.stream_canvas_color;
        if canvas_only {
            self.stream_needs_layout = false;
            self.interaction_layout_pending = false;
            self.last_stream_frame_update = Some(Instant::now());
            return (update.visible_geometry_ready || canvas_changed, ready_html);
        }
        let resource_visible = self
            .renderer
            .invalidate_resource_paint_rects(&update.resource_paint_rects);
        if update.hover_paint_unchanged {
            self.renderer.acknowledge_unpainted_hover(frame.doc.hovered_box);
        }
        let mut visual_changed = update.changed || resource_visible;
        let mut native_bitmap_patched = false;
        if update.paint_only_display_list_rebuild && !update.rebuild_display_list {
            let bitmap_patched = update.pixel_updates_complete
                && update.paint_rects == update.pixel_paint_rects
                && update.resource_paint_rects.is_empty()
                && self.renderer.patch_native_and_bitmap_pixels(&frame.doc,
                    &update.pixel_updates, update.native_control_state_paints.as_deref(),
                    self.embedded_scale, self.width, self.height);
            native_bitmap_patched = bitmap_patched;
            #[cfg(test)]
            if !bitmap_patched && !update.pixel_updates.is_empty() {
                eprintln!("mixed BV stream admission rebuild={} paint_only={} complete={} rects_equal={} native_changes={:?} resources={}",
                    update.rebuild_display_list, update.paint_only_display_list_rebuild,
                    update.pixel_updates_complete, update.paint_rects == update.pixel_paint_rects,
                    update.native_control_state_paints.as_ref().map(Vec::len), update.resource_paint_rects.len());
            }
            if !bitmap_patched && !update.pixel_updates.is_empty() && update.paint_rects.is_empty() {
                self.renderer.invalidate_paint_only_display_list();
            }
            let image_visible = if bitmap_patched {
                self.renderer.dynamic_bitmap_paint_visible()
            } else {
                self.renderer.invalidate_paint_rects(update.paint_rects.iter().copied())
            };
            let (animation_visible, non_transform_visible) = self
                .renderer
                .invalidate_sampled_animation_paint_damage(
                    update.animation_paint_damage.as_deref().unwrap_or_default(),
                    &frame.doc,
                    self.width,
                    self.height,
                );
            visual_changed = animation_visible || resource_visible
                    || non_transform_visible
                    || image_visible;
            if non_transform_visible || (image_visible && !bitmap_patched) {
                if !bitmap_patched && !update.pixel_updates.is_empty() {
                    self.renderer.invalidate_display_list();
                } else if !image_visible && !resource_visible {
                    self.renderer.invalidate_animation_paint_only_display_list();
                } else {
                    self.renderer.invalidate_paint_only_display_list();
                }
            }
        } else if update.rebuild_display_list {
            self.renderer.invalidate_display_list();
        } else if update.changed && !update.visible_geometry_ready {
            let (animation_visible, needs_record) = self.renderer.invalidate_sampled_animation_paint_damage(
                update.animation_paint_damage.as_deref().unwrap_or_default(),
                &frame.doc, self.width, self.height);
            if needs_record { self.renderer.invalidate_animation_paint_only_display_list(); }
            visual_changed = animation_visible || resource_visible;
        }
        if update.scroll.element_changed {
            self.renderer.invalidate_scroll_display_list();
        }
        visual_changed |= self.renderer.invalidate_horizontal_input_scrolls(&frame.doc,
            update.horizontal_input_scrolls.iter().copied());
        if let Some(delta) = &update.ordinary_hover_paint_delta {
            if !update.resource_paint_rects.is_empty()
                || !self.renderer.invalidate_ordinary_hover_paint_delta(&frame.doc, delta)
            { self.renderer.invalidate_display_list(); }
            visual_changed = true;
        }
        if let Some(delta) = &update.native_control_hover_delta {
            if !update.resource_paint_rects.is_empty()
                || !self.renderer.invalidate_native_control_hover_delta(&frame.doc, delta)
            {
                self.renderer.invalidate_display_list();
            }
            visual_changed = true;
        }
        if let Some(changes) = &update.native_control_state_paints && !native_bitmap_patched {
            if !update.resource_paint_rects.is_empty()
                || !self.renderer.invalidate_native_control_state_paints(&frame.doc, changes)
            {
                self.renderer.invalidate_display_list();
            }
            visual_changed = true;
        }
        visual_changed |= update.visible_geometry_ready
            || update.scroll.viewport_changed || update.scroll.element_changed
            || (canvas_changed && !self.stream_layout_committed);
        self.stream_needs_layout = false;
        visual_changed |= self.renderer.apply_native_progress_tick(&update.native_progress);
        let body_committed = frame.has_committed_body_layout();
        visual_changed |= !self.stream_layout_committed && body_committed;
        self.stream_layout_committed |= body_committed;
        self.interaction_layout_pending = false;
        self.last_stream_frame_update = Some(Instant::now());
        (visual_changed, ready_html)
    }

    fn update_deferred_stream_pixels(&mut self) -> bool {
        if !self.stream_layout_committed || !self.stream_paint_ready || self.embedded_visual_deferred {
            return false;
        }
        let Some(frame) = self.stream_frame.as_mut() else { return false; };
        let updates = frame.update_committed_pixel_paint();
        self.renderer.patch_committed_pixels(&frame.doc, &updates,
            self.embedded_scale, self.width, self.height)
    }

    fn ensure_streamed_layout_current(&mut self) -> bool {
        let needs_update = self
            .stream_frame
            .as_ref()
            .is_some_and(|frame| self.stream_needs_layout || frame.needs_render())
            && (self.stream_paint_ready || self.stream_frame_update_due());
        if needs_update {
            self.update_streamed_frame_before_paint()
        } else {
            self.wire_streamed_font_resources();
            false
        }
    }

    fn wire_streamed_font_resources(&mut self) {
        let cache_dir = self.options.cache_dir.clone();
        let font_system = &mut self.renderer.font_system as *mut _;
        if let Some(frame) = self.stream_frame.as_mut() {
            // Preparation currently captures an unzoomed viewport. Native
            // retained presentation has no checkpoint consumer yet.
            frame.set_visible_geometry_consumer_enabled(self.background_geometry_preparation
                && !self.embedded_visual_deferred
                && !self.checkpoint_native_presentation && self.renderer.zoom == 1.0);
            frame.set_geometry_preparation_enabled(self.background_geometry_preparation);
            frame.set_initial_cascade_preparation_enabled(
                self.background_geometry_preparation && self.stream_paint_ready);
            frame.set_viewport_first_layout(self.viewport_first_layout);
            frame.set_media_presentation_gating(self.media_presentation_gating);
            frame.engine.font_system = Some(font_system);
            frame.engine.resource_cache_dir = cache_dir.clone();
        }
        self.renderer.layout_engine().resource_cache_dir = cache_dir;
    }

    /// Lay out the viewport first on owner passes; block flow below it follows
    /// on later frames.
    pub fn set_viewport_first_layout(&mut self, enabled: bool) {
        self.viewport_first_layout = enabled;
        if let Some(frame) = self.stream_frame.as_mut() { frame.set_viewport_first_layout(enabled); }
    }

    /// Prepare eligible initial cascade and geometry-only updates on owned snapshots.
    /// Font-install commits and unsupported requests retain synchronous barriers.
    pub fn set_background_geometry_preparation(&mut self, enabled: bool) {
        self.background_geometry_preparation = enabled;
        if let Some(frame) = self.stream_frame.as_mut() {
            frame.set_geometry_preparation_enabled(enabled);
            frame.set_initial_cascade_preparation_enabled(enabled && self.stream_paint_ready);
        }
        self.wire_streamed_font_resources();
        if !enabled { self.checkpoint_paint = None; }
        self.wake();
    }

    pub(crate) fn geometry_preparation_pending(&self) -> bool {
        self.stream_frame.as_ref().is_some_and(|frame|
            frame.geometry_preparation_pending() || frame.initial_cascade_preparation_pending())
    }

    pub(crate) fn set_media_presentation_gating(&mut self, enabled: bool) {
        self.media_presentation_gating = enabled;
        if let Some(frame) = self.stream_frame.as_mut() {
            frame.set_media_presentation_gating(enabled);
        }
    }

    pub(crate) fn video_startup_presentation_tokens(&self) -> Vec<crate::frame::MediaPresentationToken> {
        if self.stream_content_uncommitted() { return Vec::new(); }
        self.stream_frame.as_ref().map(EngineFrame::video_startup_presentation_tokens)
            .unwrap_or_default()
    }

    pub(crate) fn acknowledge_video_startup_presentation(&mut self, token: &crate::frame::MediaPresentationToken) -> bool {
        let acknowledged = self.stream_frame.as_mut()
            .is_some_and(|frame| frame.acknowledge_video_startup_presentation(token));
        if acknowledged { self.wake(); }
        acknowledged
    }

    pub(crate) fn scroll_presentation_pending(&self) -> bool {
        self.scroll_priority_frame
    }

    pub(crate) fn paint_exposed_scroll_canvas(
        &self, target: &mut Pixmap, x: u32, y: u32, width: u32, height: u32, scale: f32,
    ) {
        if !self.scroll_presentation_pending() { return; }
        let old_width = ((self.width * scale).ceil() as u32).min(width);
        let old_height = ((self.height * scale).ceil() as u32).min(height);
        let color = self.active_doc().map(|doc| self.renderer.document_canvas_color(&doc))
            .unwrap_or(tiny_skia::Color::WHITE);
        let mut paint = tiny_skia::Paint::default();
        paint.set_color(color);
        paint.blend_mode = tiny_skia::BlendMode::Source;
        for (left, top, w, h) in [
            (x + old_width, y, width - old_width, old_height),
            (x, y + old_height, width, height - old_height),
        ] {
            if let Some(rect) = tiny_skia::Rect::from_xywh(left as f32, top as f32, w as f32, h as f32) {
                target.fill_rect(rect, &paint, Transform::identity(), None);
            }
        }
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    /// Resolved destination of the current pointer target, including child frames.
    /// Reads committed hover state without triggering style or layout work.
    pub fn hovered_link_url(&self) -> Option<String> {
        if self.pointer_position.0 < 0.0 || self.pointer_position.1 < 0.0 { return None; }
        if let Some(id) = self.hovered_embedded {
            return self.embedded_views.get(&id)?.view.hovered_link_url();
        }
        let doc = self.document()?;
        if doc.is_inert(doc.hovered_box) { return None; }
        crate::layout::hit_test::link_for_pointer_target(&doc.root, doc.hovered_box)
            .map(|href| resolve_url(&href, &doc.base_url))
    }

    /// The advisory text to show as a tooltip for the hovered element: the
    /// nearest `title` attribute (HTML §6.4: an empty one hides its
    /// ancestors'), else the alt text of a hovered image that shows it.
    pub fn hovered_tooltip(&self) -> Option<String> {
        if self.pointer_position.0 < 0.0 || self.pointer_position.1 < 0.0 { return None; }
        if let Some(id) = self.hovered_embedded {
            return self.embedded_views.get(&id)?.view.hovered_tooltip();
        }
        let doc = self.document()?;
        if doc.hovered_box == 0 || doc.is_inert(doc.hovered_box) { return None; }
        let mut id = doc.hovered_box;
        while id != 0 && doc.node_type(id) != 1 { id = doc.parent_node(id); }
        let hovered = id;
        while id != 0 && doc.node_type(id) == 1 {
            if let Some(title) = doc.get_attribute(id, "title") {
                let title = title.trim().to_string();
                return (!title.is_empty()).then_some(title);
            }
            id = doc.parent_node(id);
        }
        doc.find_webcore(hovered)
            .and_then(|node| node.html_image_alternative_text())
            .map(|alt| alt.trim().to_string())
            .filter(|alt| !alt.is_empty())
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn is_loading(&self) -> bool {
        self.loading
    }

    pub fn set_options(&mut self, options: PageLoadOptions) {
        let mut options = options;
        if options.cookie_jar.is_none() {
            options.cookie_jar = self.options.cookie_jar.clone();
        }
        ensure_cookie_jar(&mut options);
        self.options = options;
    }

    pub fn document(&self) -> Option<crate::browser::DocumentRead<'_>> {
        self.active_doc()
    }

    pub(crate) fn native_progress_debug_snapshot(&self)
        -> crate::types::native_progress::NativeProgressDebugSnapshot
    {
        self.stream_frame.as_ref().map_or_else(
            || self.renderer.native_progress_debug_snapshot(),
            |frame| frame.native_progress_debug_snapshot())
    }

    pub fn document_mut(&mut self) -> Option<crate::browser::DocumentWrite<'_>> {
        self.invalidate_native_progress_discovery();
        self.empty_embedded_discovery = None;
        self.embedded_discovery = None;
        self.active_doc_access_mut(true)
    }

    pub(crate) fn external_video_overlay_ids(&mut self) -> Vec<u32> {
        if self.stream_frame.is_none() && self.doc.is_none() {
            self.external_video_overlays = None;
            return Vec::new();
        }
        let owned = self.stream_frame.is_some();
        let doc = self.active_doc().expect("active overlay document checked above");
        let stamp = ExternalVideoOverlayStamp {
            load_id: self.load_id, document: &*doc as *const Document as usize,
            root: doc.root.node_id, layout_generation: doc.layout_generation,
            streamed_html_len: self.streamed_html_len,
        };
        if owned && let Some(index) = &self.external_video_overlays
            && index.stamp == stamp
        {
            // Validate retained IDs, never retain tree references across a turn.
            let ids: Vec<_> = index.ids.iter().copied().filter(|id|
                doc.find_webcore(*id).is_some_and(|node| node.tag == "video" && node.external_video_overlay)).collect();
            drop(doc);
            self.external_video_overlays.as_mut().unwrap().ids = ids.clone();
            return ids;
        }
        let mut ids = Vec::new();
        let mut seen = std::collections::HashSet::new();
        Document::walk_all(&doc.root, &mut |node| {
            if node.tag == "video" && node.node_id != 0 && node.external_video_overlay
                && seen.insert(node.node_id) { ids.push(node.node_id); }
        });
        drop(doc);
        #[cfg(test)]
        { self.external_video_overlay_scans += 1; }
        // Shared BrowserDocument handles can write without entering this view.
        // They require a writer revision before discovery can be retained safely.
        self.external_video_overlays = owned.then(|| ExternalVideoOverlayIndex { stamp, ids: ids.clone() });
        ids
    }

    pub fn set_external_video_overlay(&mut self, id: u32, enabled: bool) -> bool {
        self.external_video_overlay_ids();
        let mut doc = if let Some(frame) = self.stream_frame.as_mut() {
            crate::browser::DocumentWrite::Borrowed(&mut frame.doc)
        } else if let Some(document) = &self.doc { document.write_trusted() } else { return false; };
        let Some(node) = doc.find_webcore_mut(id) else { return false; };
        if node.tag != "video" || node.external_video_overlay == enabled { return false; }
        node.external_video_overlay = enabled;
        drop(doc);
        if let Some(index) = &mut self.external_video_overlays {
            if enabled { if !index.ids.contains(&id) { index.ids.push(id); } }
            else { index.ids.retain(|candidate| *candidate != id); }
        }
        self.completed_viewport_paint = None;
        self.empty_embedded_discovery = None;
        self.embedded_discovery = None;
        self.renderer.invalidate_display_list();
        true
    }

    pub fn document_and_renderer_mut(
        &mut self,
    ) -> Option<(crate::browser::DocumentWrite<'_>, &mut Renderer)> {
        self.ensure_streamed_layout_current();
        self.document_and_renderer_current_mut()
    }

    /// Access the already-updated page after `drive_idle`, without starting another frame update.
    pub fn document_and_renderer_current_mut(
        &mut self,
    ) -> Option<(crate::browser::DocumentWrite<'_>, &mut Renderer)> {
        self.invalidate_native_progress_discovery();
        self.document_and_renderer_access_mut(true)
    }

    fn invalidate_native_progress_discovery(&mut self) {
        self.renderer.invalidate_native_progress_discovery();
        if let Some(frame) = self.stream_frame.as_mut() { frame.invalidate_native_progress_discovery(); }
    }

    /// Internal paint/input access. DOM-changing operations must retain their
    /// normal style invalidation; unlike public escapes this is not arbitrary mutation.
    pub(crate) fn document_and_renderer_current_trusted_mut(
        &mut self,
    ) -> Option<(crate::browser::DocumentWrite<'_>, &mut Renderer)> {
        self.document_and_renderer_access_mut(false)
    }

    fn document_and_renderer_access_mut(
        &mut self, external: bool,
    ) -> Option<(crate::browser::DocumentWrite<'_>, &mut Renderer)> {
        self.external_video_overlays = None;
        self.completed_viewport_paint = None;
        self.empty_embedded_discovery = None;
        self.embedded_discovery = None;
        if let Some(frame) = self.stream_frame.as_mut() {
            if !external { frame.doc.validation_report_wake = self.wake.clone(); }
            return Some((
                if external {
                    crate::browser::DocumentWrite::ExternalBorrowed {
                        document: Some(&mut frame.doc), changed: false,
                        pending: &mut self.stream_needs_layout, wake: self.wake.as_ref(),
                    }
                } else { crate::browser::DocumentWrite::Borrowed(&mut frame.doc) },
                &mut self.renderer,
            ));
        }
        let document = self.doc.as_ref()?;
        let mut doc = if external { document.write() } else { document.write_trusted() };
        if !external { doc.validation_report_wake = self.wake.clone(); }
        Some((doc, &mut self.renderer))
    }

    pub fn memory_stats(&self) -> BrowserMemoryStats {
        let renderer = self.renderer.memory_stats();
        let raw = crate::loading::raw_resource_cache_stats();
        let parsed_css = crate::parsed_css_cache_stats();
        let decoded = crate::decoded_image_cache_stats();
        let mut stats = BrowserMemoryStats {
            history_cache_entries: self.history_cache.len(),
            history_cache_bytes: self.history_cache_bytes,
            viewport_surface_bytes: self
                .viewport_pixmap
                .as_ref()
                .map(|surface| surface.data().len())
                .unwrap_or(0),
            renderer_cached_content_surface_bytes: renderer.cached_content_surface_bytes,
            renderer_cached_surface_bytes: renderer.cached_surface_bytes,
            tile_surface_bytes: renderer.tile_surface_bytes,
            tile_count: renderer.tile_count,
            display_list_commands: renderer.display_list_commands,
            display_list_estimated_bytes: renderer.display_list_estimated_bytes,
            display_list_inline_bytes: renderer.display_list_inline_bytes,
            display_list_heap_bytes: renderer.display_list_heap_bytes,
            display_list_text_bytes: renderer.display_list_text_bytes,
            display_list_image_bytes: renderer.display_list_image_bytes,
            display_list_vector_bytes: renderer.display_list_vector_bytes,
            raw_resource_cache_entries: raw.entries,
            raw_resource_cache_bytes: raw.bytes,
            parsed_css_cache_entries: parsed_css.entries,
            parsed_css_cache_bytes: parsed_css.bytes,
            decoded_image_cache_entries: decoded.entries,
            decoded_image_cache_bytes: decoded.bytes,
            ..Default::default()
        };
        self.add_document_memory_stats(&mut stats);
        stats
    }

    fn add_document_memory_stats(&self, stats: &mut BrowserMemoryStats) {
        if let Some(doc) = self.active_doc() {
            let mut seen = std::collections::HashSet::<usize>::new();
            let mut seen_styles = std::collections::HashSet::<usize>::new();
            let mut seen_custom_props = std::collections::HashSet::<usize>::new();
            stats.stylesheet_estimated_bytes = stylesheet_bytes(&doc.stylesheet);
            for cached in doc.inline_stylesheet_cache.values() {
                stats.stylesheet_estimated_bytes = stats
                    .stylesheet_estimated_bytes
                    .saturating_add(stylesheet_bytes(&cached.sheet))
                    .saturating_add(cached.source.len())
                    .saturating_add(cached.base_url.capacity());
            }
            Document::walk_all(&doc.root, &mut |node| {
                stats.dom_nodes += 1;
                if node.tag.eq_ignore_ascii_case("img") {
                    stats.image_nodes += 1;
                }
                stats.dom_estimated_bytes = stats
                    .dom_estimated_bytes
                    .saturating_add(std::mem::size_of::<WebCore>())
                    .saturating_add(node_string_bytes(node))
                    .saturating_add(
                        node.children
                            .capacity()
                            .saturating_mul(std::mem::size_of::<WebCore>()),
                    )
                    .saturating_add(
                        node.additional_bg_images
                            .capacity()
                            .saturating_mul(std::mem::size_of::<Option<DecodedBackgroundImage>>()),
                    )
                    .saturating_add(
                        node.svg_animation_overrides
                            .capacity()
                            .saturating_mul(std::mem::size_of::<(Vec<usize>, String, String)>()),
                    )
                    .saturating_add(
                        node.svg_animation_controls
                            .capacity()
                            .saturating_mul(std::mem::size_of::<(Vec<usize>, String, f32)>()),
                    );
                stats.layout_estimated_bytes = stats
                    .layout_estimated_bytes
                    .saturating_add(layout_bytes(&node.layout));
                stats.line_cache_estimated_bytes = stats
                    .line_cache_estimated_bytes
                    .saturating_add(line_cache_bytes(&node.layout));
                stats.matched_rules_estimated_bytes = stats
                    .matched_rules_estimated_bytes
                    .saturating_add(matched_rules_bytes(node));
                let style_ptr = std::sync::Arc::as_ptr(&node.style) as usize;
                if seen_styles.insert(style_ptr) {
                    stats.unique_styles += 1;
                    stats.style_estimated_bytes = stats
                        .style_estimated_bytes
                        .saturating_add(style_bytes(&node.style, &mut seen_custom_props));
                }
                add_arc_bytes(
                    &mut seen,
                    &mut stats.decoded_dom_image_bytes,
                    &node.image_data,
                );
                if let Some(animated) = node.animated_image.as_ref() {
                    for frame in &animated.frames {
                        add_arc_bytes_ref(
                            &mut seen,
                            &mut stats.decoded_dom_image_bytes,
                            &frame.pixels,
                        );
                    }
                    if let Some(bytes) = animated.source_bytes.as_ref() {
                        add_arc_bytes_ref(&mut seen, &mut stats.decoded_dom_image_bytes, bytes);
                    }
                }
                add_arc_bytes(
                    &mut seen,
                    &mut stats.decoded_dom_image_bytes,
                    &node.bg_image_data,
                );
                stats.dom_estimated_bytes = stats.dom_estimated_bytes.saturating_add(
                    node.svg_background_sources.capacity()
                        .saturating_mul(std::mem::size_of::<crate::types::SvgBackgroundSource>()));
                for source in &node.svg_background_sources {
                    stats.dom_estimated_bytes = stats.dom_estimated_bytes
                        .saturating_add(source.source_key.capacity())
                        .saturating_add(source.overrides.capacity()
                            .saturating_mul(std::mem::size_of::<(Vec<usize>, String, String)>()));
                    for (path, name, value) in &source.overrides {
                        stats.dom_estimated_bytes = stats.dom_estimated_bytes
                            .saturating_add(path.capacity().saturating_mul(std::mem::size_of::<usize>()))
                            .saturating_add(name.capacity()).saturating_add(value.capacity());
                    }
                    stats.decoded_dom_image_bytes = stats.decoded_dom_image_bytes
                        .saturating_add(crate::images::cache::retained_svg_document_bytes(&source.document, &mut seen));
                }
                if let Some(masks) = node.mask_images.as_ref() {
                    if seen.insert(std::sync::Arc::as_ptr(masks) as usize) {
                        stats.dom_estimated_bytes = stats.dom_estimated_bytes
                            .saturating_add(std::mem::size_of_val(&**masks))
                            .saturating_add(masks.heap_storage_bytes());
                        for source in masks.svg_sources() {
                            stats.decoded_dom_image_bytes = stats.decoded_dom_image_bytes
                                .saturating_add(crate::images::cache::retained_svg_document_bytes(
                                    &source.document, &mut seen));
                        }
                    }
                    for mask in masks.first.iter().chain(masks.additional.iter().flatten()) {
                        add_arc_bytes_ref(
                            &mut seen,
                            &mut stats.decoded_dom_image_bytes,
                            &mask.data,
                        );
                    }
                }
                for layer in &node.additional_bg_images {
                    if let Some(layer) = layer.as_ref() {
                        add_arc_bytes_ref(
                            &mut seen,
                            &mut stats.decoded_dom_image_bytes,
                            &layer.data,
                        );
                    }
                }
            });
        }
    }

    pub fn handle_window_event(&mut self, event: &WindowEvent) {
        if let WindowEvent::PinchGesture { delta, .. } = event {
            self.set_visual_zoom(self.visual_zoom() * (1.0 + *delta as f32), None);
            return;
        }
        if let WindowEvent::PanGesture { delta, .. } = event
            && self.visual_zoom.is_active()
        {
            self.pan_visual_zoom(-delta.x / self.embedded_scale, -delta.y / self.embedded_scale);
            return;
        }
        if matches!(event, WindowEvent::Focused(false)) {
            self.cancel_input();
        }
        if let Some(frame) = self.stream_frame.as_mut() {
            self.renderer
                .handle_window_event(event, Some(&mut frame.doc));
        } else {
            let mut doc = self.doc.as_ref().map(|document| document.write_trusted());
            self.renderer.handle_window_event(event, doc.as_deref_mut());
        }
    }

    pub fn is_shift_held(&self) -> bool {
        self.renderer.is_shift_held()
    }

    /// Disarm pending input without synthesizing a click or key release.
    /// Native window focus loss calls this automatically; embedded hosts can
    /// use it when their view loses input ownership.
    pub fn cancel_input(&mut self) -> bool {
        self.renderer.reset_input_state();
        let mut changed = self
            .active_doc_mut()
            .is_some_and(|mut doc| doc.cancel_pending_input());
        changed |= self.native_selection_drag.take().is_some();
        for child in self.embedded_views.values_mut() {
            let child_changed = child.view.cancel_input();
            child.dirty |= child_changed;
            changed |= child_changed;
        }
        if changed {
            self.queue_interaction_layout();
            self.invalidate_backing();
            self.wake();
        }
        changed
    }

    pub fn zoom(&self) -> f32 {
        self.renderer.zoom
    }

    /// Magnification of the visual viewport; this does not change page layout.
    pub fn visual_zoom(&self) -> f32 {
        self.visual_zoom.scale()
    }

    /// Magnify around a view-local logical point, or the center when omitted.
    /// Values are clamped to 1..8; non-finite values are ignored.
    pub fn set_visual_zoom(&mut self, scale: f32, anchor: Option<(f32, f32)>) -> bool {
        let anchor = anchor.unwrap_or((self.width * 0.5, self.height * 0.5));
        let pointer = self.visual_pointer_position();
        let before = self.visual_zoom;
        if !self.visual_zoom.set(scale, anchor, (self.width, self.height)) {
            return false;
        }
        self.report_visual_viewport_change(before);
        self.visual_zoom_redraw = true;
        self.set_retained_scroll_native(false);
        self.set_retained_pictures_native(false);
        self.set_retained_pictures_software(false);
        if self.visual_zoom.is_active() {
            let mut overlays = Vec::new();
            if let Some(doc) = self.active_doc() {
                Document::walk_all(&doc.root, &mut |node| {
                    if node.external_video_overlay { overlays.push(node.node_id); }
                });
            }
            for id in overlays { self.set_external_video_overlay(id, false); }
        }
        self.handle_mouse_move(pointer.0, pointer.1);
        self.wake();
        true
    }

    fn visual_pointer_position(&self) -> (f32, f32) {
        let (x, y) = self.pointer_position;
        if x < 0.0 || y < 0.0 { return (x, y); }
        ((x - self.visual_zoom.offset.0) * self.visual_zoom.scale(),
            (y - self.visual_zoom.offset.1) * self.visual_zoom.scale())
    }

    /// cssom-view-1 §12: a pinch-zoom scale change fires `resize` at the
    /// document's `visualViewport`, and a pan fires `scroll` there.
    fn report_visual_viewport_change(&mut self, before: visual_zoom::VisualZoom) {
        let (resized, scrolled) = (before.scale != self.visual_zoom.scale,
            before.offset != self.visual_zoom.offset);
        if !resized && !scrolled { return; }
        // Viewport events change no DOM, so they bypass the editing accessor
        // and its invalidation. The scroll event waits for the scroll steps.
        let report = |doc: &mut Document| {
            if resized { doc.fire_visual_viewport_resize(); }
            if scrolled {
                let target = crate::dom::events::VISUAL_VIEWPORT_TARGET;
                doc.queue_scroll_event(target);
                // A pinch pan completes after the user-scroll quiet period.
                doc.note_user_scroll(target, std::time::Instant::now());
            }
        };
        if let Some(frame) = self.stream_frame.as_mut() {
            report(&mut frame.doc);
        } else if let Some(document) = self.doc.as_ref() {
            report(&mut document.write_trusted());
        }
    }

    /// Pan the magnified viewport using view-local logical scroll deltas.
    pub fn pan_visual_zoom(&mut self, dx: f32, dy: f32) -> bool {
        let pointer = self.visual_pointer_position();
        let before = self.visual_zoom;
        if !self.visual_zoom.pan((dx, dy), (self.width, self.height)) { return false; }
        self.report_visual_viewport_change(before);
        self.visual_zoom_redraw = true;
        self.handle_mouse_move(pointer.0, pointer.1);
        self.wake();
        true
    }

    pub fn invalidate_display(&mut self) {
        self.renderer.invalidate_display_list();
        self.invalidate_backing();
        self.wake();
    }

    pub(crate) fn media_preferences_changed(&mut self) {
        if self.stream_frame.is_none() {
            let (width, height) = (self.width, self.height);
            if let Some(mut document) = self.document_mut() {
                document.reevaluate_stylesheet_media(width, height);
            }
            self.interaction_layout_pending = true;
        }
        // Streamed frames detect the preference epoch in their ordinary idle
        // pass; never synchronously recascade every open tab from Settings.
        self.invalidate_display();
    }

    pub fn set_inspect_mode(&mut self, on: bool) -> bool {
        self.set_inspect_mode_with_layout(on, true)
    }

    pub(crate) fn set_inspect_mode_deferred(&mut self, on: bool) -> bool {
        self.set_inspect_mode_with_layout(on, false)
    }

    pub(crate) fn inspector_node_at(&self, x: f32, y: f32) -> Option<u32> {
        if x < 0.0 || y < 0.0 || x >= self.width || y >= self.height { return None; }
        let (x, y) = self.visual_zoom.point((x, y));
        let doc = self.active_doc()?;
        let hit = crate::layout::hit_test::point_to_hit_scrolled(&doc.root,
            (x + doc.scroll_x, y + doc.scroll_y), (doc.scroll_x, doc.scroll_y), 0)?;
        crate::dom::events::EventTargetMap::propagation_path(&doc.root, hit.node_id).into_iter().rev()
            .map(|(id, _)| id).find(|id| doc.node_type(*id) == 1)
    }

    pub(crate) fn edit_inspected_node(&mut self, node: u32, name: &str, value: &str,
        attribute: bool, remove: bool) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() { return Err("Name is required".into()); }
        if !attribute && !remove && !value.trim().is_empty() {
            let (value, _) = crate::dom::api::split_important_suffix(value);
            let property = if name.starts_with("--") { name.to_owned() } else { name.to_ascii_lowercase() };
            if !crate::css::parser::declaration_is_valid(&property, &value) {
                return Err("Invalid or unsupported CSS declaration".into());
            }
        }
        {
            let mut doc = self.document_mut().ok_or("No document")?;
            if doc.get_node(node).is_none() || doc.node_type(node) != 1 { return Err("Select an element to edit".into()); }
            if attribute {
                if remove { doc.remove_attribute(node, name); }
                else {
                    doc.set_attribute(node, name, value);
                    if doc.get_attribute(node, name).as_deref() != Some(value) { return Err("Invalid attribute name".into()); }
                }
            } else { doc.set_style_property(node, name, if remove { "" } else { value }); }
        }
        self.inspector_mutation_complete();
        Ok(())
    }

    pub(crate) fn inspector_mutation_complete(&mut self) {
        self.queue_interaction_layout();
        self.invalidate_display();
    }

    fn set_inspect_mode_with_layout(&mut self, on: bool, immediate: bool) -> bool {
        // An unchanged inspector state must not dirty styles or discovery caches.
        match self.active_doc() {
            None => return false,
            Some(doc) if doc.stylesheet.inspect_mode == on => return true,
            Some(_) => {}
        }
        let Some(mut doc) = self.active_doc_mut() else {
            return false;
        };
        doc.stylesheet.inspect_mode = on;
        if on {
            doc.style_dirty = true;
        } else {
            crate::types::Document::walk_all_mut(&mut doc.root, &mut |node| {
                node.matched_rules.clear();
                node.matched_rules.shrink_to_fit();
            });
        }
        drop(doc);
        if on {
            if immediate { self.layout_active(); }
            else { self.queue_interaction_layout(); }
        }
        self.invalidate_backing();
        self.wake();
        true
    }

    pub fn relayout(&mut self) -> bool {
        if self
            .stream_frame
            .as_ref()
            .is_some_and(|frame| !self.stream_needs_layout && !frame.needs_render())
        {
            return false;
        }
        if !self.layout_active() {
            return false;
        }
        self.invalidate_backing();
        self.wake();
        true
    }

    pub fn benchmark_progressive_layout(&mut self) -> Option<(f64, f64)> {
        if self.stream_frame.is_some() {
            return None;
        }
        let Some(document) = self.doc.as_ref() else {
            return None;
        };
        let mut doc = document.write_trusted();
        let width = self.width;
        fn mark_dirty(node: &mut WebCore) {
            node.layout.layout_dirty = true;
            for child in &mut node.children {
                mark_dirty(child);
            }
        }

        let engine = self.renderer.layout_engine();
        mark_dirty(&mut doc.root);
        let t0 = std::time::Instant::now();
        engine.layout(&mut doc, width);
        let full_ms = t0.elapsed().as_micros() as f64 / 1000.0;

        mark_dirty(&mut doc.root);
        let t1 = std::time::Instant::now();
        let _more = engine.layout_above_fold(&mut doc, width);
        let above_ms = t1.elapsed().as_micros() as f64 / 1000.0;
        engine.layout_remainder(&mut doc, width);
        drop(doc);
        self.renderer.invalidate_display_list();
        self.invalidate_backing();
        self.wake();
        Some((full_ms, above_ms))
    }

    pub fn resize(&mut self, width: f32, height: f32) {
        self.resize_with_layout(width, height, true);
    }

    pub(crate) fn resize_deferred(&mut self, width: f32, height: f32) {
        self.resize_with_layout(width, height, false);
    }

    fn resize_with_layout(&mut self, width: f32, height: f32, immediate: bool) {
        let width = width.max(1.0);
        let height = height.max(1.0);
        if self.width == width && self.height == height {
            return;
        }
        self.width = width;
        self.height = height;
        self.visual_zoom.pan((0.0, 0.0), (self.width, self.height));
        self.invalidate_backing();
        if immediate {
            // A scroll-only frame uses the previous viewport geometry. An
            // immediate resize must lay out the new viewport before paint.
            self.scroll_priority_frame = false;
            self.layout_active();
        } else {
            self.interaction_layout_pending = true;
            if self.stream_frame.is_some() { self.stream_needs_layout = true; }
        }
        self.wake();
    }

    pub(crate) fn viewport_size(&self) -> (f32, f32) {
        (self.width, self.height)
    }

    pub fn navigate(&mut self, url: String) {
        self.context_menu_request = None;
        self.document_navigation_pending = true;
        if self.navigate_fragment(&url, false) {
            return;
        }
        self.navigate_with_options(url, self.options.clone());
    }

    fn remember_current_history_entry(&mut self) {
        let Some(id) = self.current_history_id else {
            return;
        };
        let scroll = self
            .active_doc()
            .map(|doc| (doc.scroll_x, doc.scroll_y))
            .unwrap_or_default();
        let children = if self.joint_navigation_pending {
            self.same_document_history
                .iter()
                .find(|entry| entry.id == id)
                .map(|entry| entry.children.clone())
                .unwrap_or_else(|| self.embedded_history_urls(id))
        } else {
            self.embedded_history_urls(id)
        };
        let entry = SameDocumentEntry {
            id,
            url: self.url.clone(),
            scroll,
            children,
        };
        if let Some(old) = self
            .same_document_history
            .iter_mut()
            .find(|entry| entry.id == id)
        {
            *old = entry;
        } else {
            self.same_document_history.push(entry);
        }
    }

    fn navigate_fragment(&mut self, url: &str, traversal: bool) -> bool {
        let (Ok(mut current), Ok(mut next)) =
            (reqwest::Url::parse(&self.url), reqwest::Url::parse(url))
        else {
            return false;
        };
        if !traversal && next.fragment().is_none() {
            return false;
        }
        let hash_changed = current.fragment() != next.fragment();
        current.set_fragment(None);
        next.set_fragment(None);
        if current != next || self.active_doc().is_none() {
            return false;
        }
        self.remember_current_history_entry();
        if hash_changed {
            self.pending_hash_events
                .push((self.url.clone(), url.to_string()));
        }
        self.url = url.to_string();
        if let Some(mut doc) = self.active_doc_mut() {
            doc.navigation_url = Some(url.to_string());
            doc.style_dirty = true;
        }
        self.fragment_scroll_pending = true;
        self.queue_interaction_layout();
        self.wake();
        true
    }

    fn apply_pending_fragment_scroll(&mut self) {
        if !self.fragment_scroll_pending {
            return;
        }
        let loading = self.loading;
        let Some(mut doc) = self.active_doc_mut() else {
            return;
        };
        let fragment = crate::dom::url::parse(doc.document_uri(), None)
            .map(|url| crate::dom::url::decode_fragment(&url.fragment))
            .unwrap_or_default();
        let target = doc.fragment_target_id();
        let found = target != 0 || fragment.is_empty() || fragment.eq_ignore_ascii_case("top");
        if target != 0 {
            doc.scroll_into_view(target);
        } else if found {
            doc.scroll_x = 0.0;
            doc.scroll_y = 0.0;
        }
        let max_y = (doc.cached_scroll_height() - doc.viewport_h).max(0.0);
        doc.scroll_y = doc.scroll_y.min(max_y);
        drop(doc);
        if found || !loading {
            self.fragment_scroll_pending = false;
        }
    }

    fn dispatch_pending_hash_events(&mut self) -> bool {
        let events = std::mem::take(&mut self.pending_hash_events);
        if events.is_empty() {
            return false;
        }
        if let Some(mut doc) = self.active_doc_mut() {
            for (old, new) in events {
                let mut event = crate::dom::events::DomEvent::new("hashchange", doc.root.node_id);
                event.old_url = old;
                event.new_url = new;
                doc.dispatch_dom_event(&mut event);
            }
        }
        self.queue_interaction_layout();
        true
    }

    /// Navigate to a history entry. Restoring a cached entry preserves its DOM,
    /// computed styles, layout, form state, and scroll position.
    pub fn navigate_history(&mut self, url: String, entry_id: u64, restore: bool) {
        self.context_menu_request = None;
        self.empty_embedded_discovery = None;
        self.embedded_discovery = None;
        self.document_navigation_pending = false;
        self.joint_navigation_pending = false;
        let entry = self
            .same_document_history
            .iter()
            .find(|entry| entry.id == entry_id && entry.url == url)
            .cloned();
        if restore && entry.is_some() && self.navigate_fragment(&url, true) {
            self.current_history_id = Some(entry_id);
            let entry = entry.unwrap();
            if let Some(mut doc) = self.active_doc_mut() {
                let scroll = entry.scroll;
                doc.scroll_x = scroll.0;
                doc.scroll_y = scroll.1;
            }
            self.restore_embedded_history(&entry.children, entry_id);
            self.fragment_scroll_pending = false;
            return;
        }
        if !restore
            && self.current_history_id != Some(entry_id)
            && self.navigate_fragment(&url, false)
        {
            self.current_history_id = Some(entry_id);
            return;
        }
        self.cache_current_history_page();
        if restore {
            if let Some(index) = self.history_cache.iter().position(|page| {
                page.entries.iter().any(|entry| entry.id == entry_id && entry.url == url)
            }) {
                let page = self
                    .history_cache
                    .remove(index)
                    .expect("cached history entry");
                self.history_cache_bytes = self.history_cache_bytes.saturating_sub(page.bytes);
                self.load_id = self.load_id.wrapping_add(1);
                self.prepared_rx = None;
                self.pending_hash_events.clear();
                let scroll = page
                    .entries
                    .iter()
                    .find(|entry| entry.id == entry_id)
                    .map(|entry| entry.scroll);
                self.url = url.clone();
                self.title = page.title;
                self.streamed_html_len = page.streamed_html_len;
                self.reset_visible_input_presentation();
                self.stream_frame = Some(page.frame);
                self.renderer.reset_native_progress();
                self.checkpoint_paint = None;
                if let Some(frame) = self.stream_frame.as_mut() {
                    frame.resume_media_playback();
                }
                if let Some(previous) = self.doc.take() { previous.set_wake_callback(None); }
                self.current_history_id = Some(entry_id);
                self.same_document_history = page.entries;
                self.embedded_views = page.embedded_views;
                self.set_embedded_media_playback(true);
                let children = self
                    .same_document_history
                    .iter()
                    .find(|entry| entry.id == entry_id)
                    .map(|entry| entry.children.clone())
                    .unwrap_or_default();
                self.restore_embedded_history(&children, entry_id);
                self.focused_embedded = None;
                if let Some(frame) = self.stream_frame.as_mut() {
                    frame.note_history_geometry_invalidation();
                    frame.invalidate_native_progress_discovery();
                    frame.doc.navigation_url = Some(url);
                    // Cached styles and geometry are exact for this document. The
                    // next update reapplies a changed viewport, color scheme or
                    // pixel ratio; :visited resolves at paint.
                    if let Some(scroll) = scroll {
                        frame.doc.scroll_x = scroll.0;
                        frame.doc.scroll_y = scroll.1;
                    }
                }
                self.loading = false;
                self.navigation_paint_started = None;
                self.stream_paint_ready = true;
                self.stream_needs_layout = true;
                self.stream_layout_committed = true;
                self.html_parse_backlog = false;
                self.interaction_layout_pending = true;
                self.native_caret_reveal_pending = false;
                self.deferred_load_result = None;
                self.renderer.invalidate_display_list();
                self.invalidate_backing();
                self.wake();
                return;
            }
        }
        self.history_cache.retain(|page| {
            page.id != entry_id && !page.entries.iter().any(|entry| entry.id == entry_id)
        });
        self.history_cache_bytes = self.history_cache.iter().map(|page| page.bytes).sum();
        self.navigate_with_options(url, self.options.clone());
        self.current_history_id = Some(entry_id);
    }

    /// Associate a navigation initiated by the document, such as a form submit,
    /// with the history entry assigned by the embedding browser.
    pub fn set_history_entry(&mut self, entry_id: u64) {
        self.joint_navigation_pending = false;
        self.current_history_id = Some(entry_id);
        for child in self.embedded_views.values_mut() {
            child.view.set_history_entry(entry_id);
        }
        self.remember_current_history_entry();
    }

    pub(crate) fn take_document_navigation(&mut self) -> bool {
        std::mem::take(&mut self.document_navigation_pending)
    }

    fn reset_touch_for_document_switch(&mut self) {
        self.renderer.reset_platform_touch_gesture();
        if let Some(mut doc) = self.active_doc_mut() {
            doc.cancel_touch_contacts();
        }
    }

    fn cache_current_history_page(&mut self) {
        let _profile = crate::profile::span(crate::profile::Phase::NavigationHistoryStore);
        self.reset_touch_for_document_switch();
        self.remember_current_history_entry();
        self.set_embedded_media_playback(false);
        if let Some(frame) = self.stream_frame.as_mut() {
            frame.stop_media_playback();
        }
        let Some(id) = self.current_history_id.take() else {
            return;
        };
        if self.loading || !self.stream_layout_committed || self.stream_frame.is_none() {
            return;
        }
        let mut stats = BrowserMemoryStats::default();
        self.add_document_memory_stats(&mut stats);
        let bytes = stats
            .dom_estimated_bytes
            .saturating_add(stats.layout_estimated_bytes)
            .saturating_add(stats.style_estimated_bytes)
            .saturating_add(stats.line_cache_estimated_bytes)
            .saturating_add(stats.stylesheet_estimated_bytes)
            .saturating_add(stats.decoded_dom_image_bytes)
            .saturating_add(self.embedded_memory_bytes())
            .saturating_add(
                self.same_document_history.capacity() * std::mem::size_of::<SameDocumentEntry>(),
            )
            .saturating_add(
                self.same_document_history
                    .iter()
                    .map(|entry| entry.url.capacity())
                    .sum::<usize>(),
            );
        if bytes > HISTORY_CACHE_MAX_BYTES {
            return;
        }
        self.history_cache.retain(|page| page.id != id);
        self.history_cache_bytes = self.history_cache.iter().map(|page| page.bytes).sum();
        let page = CachedHistoryPage {
            id,
            title: self.title.clone(),
            frame: self.stream_frame.take().expect("completed history frame"),
            streamed_html_len: self.streamed_html_len,
            bytes,
            entries: std::mem::take(&mut self.same_document_history),
            embedded_views: std::mem::take(&mut self.embedded_views),
        };
        self.history_cache_bytes = self.history_cache_bytes.saturating_add(bytes);
        self.history_cache.push_back(page);
        while self.history_cache.len() > HISTORY_CACHE_MAX_PAGES
            || self.history_cache_bytes > HISTORY_CACHE_MAX_BYTES
        {
            if let Some(oldest) = self.history_cache.pop_front() {
                self.history_cache_bytes = self.history_cache_bytes.saturating_sub(oldest.bytes);
            }
        }
    }

    fn navigate_with_options(&mut self, url: String, options: PageLoadOptions) {
        self.context_menu_request = None;
        self.empty_embedded_discovery = None;
        self.embedded_discovery = None;
        let prepared = prepare_browser_navigation(url, options, self.wake.clone());
        // A document-initiated navigation has no entry until the browser assigns
        // one. The departing document's ID belongs only to its cached state.
        self.adopt_prepared_navigation(prepared, None);
    }

    pub(crate) fn adopt_prepared_navigation(
        &mut self,
        prepared: PreparedBrowserNavigation,
        history_entry: Option<u64>,
    ) {
        self.renderer.reset_native_progress();
        self.visual_zoom = visual_zoom::VisualZoom::default();
        self.visual_zoom_pixmap = None;
        self.reset_visible_input_presentation();
        let PreparedBrowserNavigation { url, options, rx, profile_started } = prepared;
        // First-paint admission uses this lifetime even when profiling is off.
        self.navigation_paint_started = Some(profile_started.unwrap_or_else(Instant::now));
        self.cache_current_history_page();
        self.options.cookie_jar = options.cookie_jar.clone();
        self.current_history_id = history_entry;
        self.embedded_views.clear();
        self.focused_embedded = None;
        self.same_document_history.clear();
        self.fragment_scroll_pending = reqwest::Url::parse(&url)
            .ok()
            .is_some_and(|url| url.fragment().is_some());
        self.pending_hash_events.clear();
        self.url = url.clone();
        self.title = "Loading...".to_string();
        self.loading = true;
        if let Some(previous) = self.doc.take() { previous.set_wake_callback(None); }
        self.stream_frame = Some(EngineFrame::empty(self.width, self.height));
        self.checkpoint_paint = None;
        if let Some(frame) = self.stream_frame.as_mut() {
            frame.engine.component_registry = self.renderer.component_registry.clone();
            frame.set_cache_dir(options.cache_dir.clone());
            frame.set_resource_wake(crate::profile::source_wake(self.wake.clone(),
                crate::profile::Phase::WakeFrameCallback));
            frame.start_streaming(&url);
            frame.set_device_pixel_ratio(self.embedded_scale);
        }
        self.streamed_html_len = 0;
        self.initial_stream_batch_started = None;
        self.stream_paint_ready = false;
        self.stream_canvas_color = None;
        self.stream_needs_layout = true;
        self.stream_layout_committed = false;
        self.last_stream_frame_update = None;
        self.html_parse_backlog = false;
        self.interaction_layout_pending = false;
        self.native_caret_reveal_pending = false;
        self.deferred_load_result = None;
        self.renderer.invalidate_display_list();
        self.invalidate_backing();
        self.load_id = self.load_id.wrapping_add(1);
        self.prepared_rx = Some((self.load_id, rx));
        self.wake();
    }

    #[cfg(test)]
    fn navigate_form_submission(
        &mut self,
        target: String,
        method: &str,
        data: Vec<(String, String)>,
    ) {
        self.navigate_form_submission_to(target, method, data, String::new());
    }

    fn navigate_form_submission_to(
        &mut self,
        target: String,
        method: &str,
        data: Vec<(String, String)>,
        target_name: String,
    ) {
        if self.embedded_sandbox.forms {
            return;
        }
        let (url, options) = self.form_submission_request(target, method, data);
        self.navigate_target_request(url, target_name, Some(options));
    }

    fn form_submission_request(
        &self,
        target: String,
        method: &str,
        data: Vec<(String, String)>,
    ) -> (String, PageLoadOptions) {
        if method.eq_ignore_ascii_case("post") {
            let mut options = self.options.clone();
            options.request_method = "POST".to_string();
            options.request_body = Some(encode_form_urlencoded(&data).into_bytes());
            options.request_content_type = Some("application/x-www-form-urlencoded".to_string());
            (target, options)
        } else {
            let url = build_form_submit_url(&target, method, &data);
            (url, self.options.clone())
        }
    }

    pub fn load_until_ready(&mut self, url: String, timeout: std::time::Duration) -> bool {
        self.navigate(url);
        let deadline = std::time::Instant::now() + timeout;
        let mut changed = false;
        loop {
            changed |= self.poll();
            if self.active_doc().is_some() && !self.loading {
                self.stream_paint_ready = true;
                self.stream_needs_layout = true;
                self.ensure_streamed_layout_current();
                return true;
            }
            if std::time::Instant::now() >= deadline {
                return changed;
            }
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
    }

    pub fn poll(&mut self) -> bool {
        self.poll_with_input_deadline(&IdlePollBudget::new())
    }

    fn poll_with_input_deadline(&mut self, budget: &IdlePollBudget) -> bool {
        if self.visible_input_presentation.is_some_and(|pending| Instant::now() >= pending.deadline) {
            self.reset_visible_input_presentation();
        }
        self.poll_with_budget(budget)
    }

    fn take_ready_load_result_parts(
        deferred: &mut Option<BrowserViewLoadResult>,
        rx: &std::sync::mpsc::Receiver<BrowserViewLoadResult>,
        prepared: &Option<(usize, crate::loading::ParsedPageLoadReceiver)>,
    ) -> Option<BrowserViewLoadResult> {
        deferred.take().or_else(|| rx.try_recv().ok()).or_else(|| {
            let (load_id, rx) = prepared.as_ref()?;
            rx.try_recv().ok().map(|event| BrowserViewLoadResult::from_prepared(*load_id, event))
        })
    }

    fn poll_with_budget(&mut self, budget: &IdlePollBudget) -> bool {
        let mut changed = false;
        let mut completed = None::<(String, String)>;
        let mut html_chunks = 0usize;
        let mut budget_exhausted = false;
        let mut waiting_for_presentation = false;
        let mut replacement_retired_at = None;
        let mut html_postprocessing = crate::frame::ReadyHtmlPostprocessing::default();
        loop {
            let result = Self::take_ready_load_result_parts(
                &mut self.deferred_load_result, &self.rx, &self.prepared_rx);
            let Some(result) = result else {
                break;
            };
            if self.first_stream_paint_pending()
                && matches!(&result,
                    BrowserViewLoadResult::ParsedChunk { .. }
                    | BrowserViewLoadResult::ParsedComplete { .. }
                    | BrowserViewLoadResult::SvgDocument { .. })
            {
                crate::profile::record_count(crate::profile::Phase::IdleHtmlPresentationWait, 1);
                self.deferred_load_result = Some(result);
                budget_exhausted = true;
                waiting_for_presentation = true;
                break;
            }
            // Consume the ready batch within the input budget. Yielding merely
            // because a body prefix became paintable forces redundant cascades
            // when the rest of a cached/local document is already available.
            if html_chunks > 0 && budget.exhausted() {
                self.deferred_load_result = Some(result);
                budget_exhausted = true;
                break;
            }
            let valid_preparation_before = self.stream_frame.as_ref().is_some_and(|frame|
                frame.initial_cascade_preparation_pending()
                    && frame.initial_cascade_snapshot_started().is_none());
            let style_clean_before = self.stream_frame.as_ref().is_some_and(|frame| !frame.doc.style_dirty);
            match result {
                BrowserViewLoadResult::ParsedChunk { load_id, url, source_bytes, mutations }
                    if load_id == self.load_id =>
                {
                    budget.work_started.set(true);
                    if self.active_doc().is_none_or(|doc| doc.navigation_url.is_none()) {
                        self.url = url.clone();
                    }
                    changed |= self.feed_preparsed_chunk_ready(&url, source_bytes, &mutations, &mut html_postprocessing);
                    self.loading = true;
                    html_chunks += 1;
                }
                BrowserViewLoadResult::ParsedComplete { load_id, url, source_bytes, mutations }
                    if load_id == self.load_id =>
                {
                    budget.work_started.set(true);
                    self.feed_preparsed_chunk_ready(&url, source_bytes, &mutations, &mut html_postprocessing);
                    completed = Some((url, String::new()));
                }
                BrowserViewLoadResult::SvgDocument { load_id, url, markup }
                    if load_id == self.load_id =>
                {
                    budget.work_started.set(true);
                    if self.active_doc().is_none_or(|doc| doc.navigation_url.is_none()) {
                        self.url = url.clone();
                    }
                    // The stream frame for this navigation, then the whole
                    // document at once; the `ParsedComplete` that follows
                    // (no mutations) completes the load.
                    self.feed_streaming_chunk(&url, "");
                    if let Some(frame) = self.stream_frame.as_mut() {
                        frame.load_svg_from_navigation(&markup, &url, self.embedded_sandbox.opaque_origin);
                    }
                    self.streamed_html_len = markup.len();
                    self.stream_paint_ready = true;
                    self.stream_needs_layout = true;
                    self.loading = true;
                    changed = true;
                }
                #[cfg(test)]
                BrowserViewLoadResult::HtmlChunk { load_id, url, html }
                    if load_id == self.load_id =>
                {
                    if let Some(frame) = self.stream_frame.as_mut() {
                        frame.finish_ready_html_postprocessing(&mut html_postprocessing);
                    }
                    html_postprocessing = crate::frame::ReadyHtmlPostprocessing::default();
                    budget.work_started.set(true);
                    if self
                        .active_doc()
                        .is_none_or(|doc| doc.navigation_url.is_none())
                    {
                        self.url = url.clone();
                    }
                    self.feed_streaming_chunk(&url, &html);
                    self.loading = true;
                    html_chunks += 1;
                    changed = true;
                }
                #[cfg(test)]
                BrowserViewLoadResult::Complete { load_id, url, html }
                    if load_id == self.load_id =>
                {
                    budget.work_started.set(true);
                    completed = Some((url, html));
                }
                _ => {}
            }
            if valid_preparation_before && self.stream_frame.as_ref().is_some_and(|frame|
                frame.initial_cascade_snapshot_started().is_some()
                    || (style_clean_before && frame.doc.style_dirty))
            {
                replacement_retired_at.get_or_insert_with(Instant::now);
            }
        }
        if let Some(frame) = self.stream_frame.as_mut() {
            frame.finish_ready_html_postprocessing(&mut html_postprocessing);
        }
        self.html_parse_backlog = budget_exhausted;
        if let Some(retired_at) = replacement_retired_at
            && budget_exhausted && self.held_current_html_chunk()
            && !self.stream_layout_committed && self.stream_paint_ready
        {
            // Renew once for the retiring mutation, not each subsequent chunk.
            // Only a packet already held by this poll can acquire this fence.
            self.initial_stream_batch_started = Some(retired_at);
        }
        if let Some((url, _html)) = completed {
            if self.stream_frame.is_none() {
                let source_bytes = self.streamed_html_len;
                self.feed_streaming_chunk(&url, "");
                self.streamed_html_len = source_bytes;
            }
            if self
                .active_doc()
                .is_none_or(|doc| doc.navigation_url.is_none())
            {
                self.url = url.clone();
            }
            self.empty_embedded_discovery = None;
            self.embedded_discovery = None;
            if let Some(frame) = self.stream_frame.as_mut() {
                frame.finish_loading();
                self.stream_paint_ready = true;
                self.stream_needs_layout |= frame.needs_immediate_update();
            }
            let title = self.active_doc().map(|doc| doc.title.clone());
            self.title = title
                .filter(|title| !title.is_empty())
                .unwrap_or_else(|| fallback_title_from_url(&url));
            self.loading = false;
            self.html_parse_backlog = false;
            self.install_form_navigation_handler(&url);
            changed = true;
        }
        if changed {
            self.invalidate_backing();
            if self.wake.is_some() {
                crate::profile::record_count(crate::profile::Phase::WakeBrowserChanged, 1);
            }
            self.wake();
        }
        if budget_exhausted && !waiting_for_presentation {
            if self.wake.is_some() {
                crate::profile::record_count(crate::profile::Phase::WakeHtmlReadyBatch, 1);
            }
            self.wake();
        }
        // HTML §8.1.7.3: an attached document's queued element tasks run on
        // the view's next turn (a stream frame drains its own in
        // `update_frame`).
        if self.stream_frame.is_none() && self.active_doc().is_some_and(|doc| doc.has_pending_tasks())
            && let Some(mut doc) = self.active_doc_mut()
        {
            doc.run_queued_tasks();
            changed = true;
        }
        let changed = changed | self.update_embedded_views_with_budget(budget);
        if self.stream_frame.is_none() && self.active_doc().is_some_and(|doc| doc.has_pending_tasks()) {
            self.wake();
        }
        changed
    }

    pub fn drain_pending_navigation(&mut self) -> bool {
        let target = self.pending_navigate.lock().unwrap().take();
        if let Some(url) = target {
            self.navigate(url);
            true
        } else {
            false
        }
    }

    // Shared nonblocking work; OS scheduling is handled by the caller.
    fn update_idle_frame(&mut self) -> (bool, bool, bool) {
        // Validation presentation changes no DOM topology. Do not clear the
        // embedded discovery cache through the document-edit accessor here.
        let validation_changed = if let Some(frame) = self.stream_frame.as_mut() {
            frame.doc.validation_report_update_pending()
        } else {
            self.doc.as_ref().is_some_and(|document| {
                let mut doc = document.write_trusted();
                if document.take_external_writes() { self.renderer.invalidate_native_progress_discovery(); }
                doc.validation_report_update_pending()
            })
        };
        if self.scroll_priority_frame {
            self.empty_embedded_discovery = None;
            self.embedded_discovery = None;
            if let Some(frame) = self.stream_frame.as_mut() {
                frame.doc.run_queued_tasks();
                self.renderer.invalidate_horizontal_input_scrolls(&frame.doc,
                    frame.doc.pending_horizontal_input_scrolls());
                frame.doc.run_scroll_steps();
            }
        }
        let hash_changed = self.dispatch_pending_hash_events();
        if let Some(document) = self.doc.as_ref() {
            self.title = document.read().title.clone();
        }
        if let Some(document) = self.doc.as_ref() {
            if document.take_resource_changes() {
                crate::restart_async_image_fetches(&mut document.write_trusted());
            }
        }
        let scroll_priority = self.scroll_priority_frame;
        let input_priority = self.visible_input_priority_at(Instant::now());
        let budget = IdlePollBudget::new();
        let changed = if scroll_priority || input_priority { false } else { self.poll_with_input_deadline(&budget) };
        let nav_changed = self.drain_pending_navigation();
        let stream_update_pending = self.stream_update_pending();
        let defer_html = self.defer_queued_html_layout() && !input_priority;
        let deferred_update =
            stream_update_pending && !self.embedded_visual_deferred && !scroll_priority
                && !defer_html && !self.stream_frame_update_due();
        let stream_layout_changed =
            if defer_html && !scroll_priority
                && !self.embedded_visual_deferred && self.stream_frame_update_due()
            {
                crate::profile::record_count(crate::profile::Phase::IdleStreamUpdateAttempt, 1);
                self.update_deferred_stream_pixels()
            } else if !stream_update_pending || self.embedded_visual_deferred || scroll_priority || defer_html || deferred_update {
                if stream_update_pending {
                    crate::profile::record_count(crate::profile::Phase::IdleStreamUpdateDeferred, 1);
                }
                false
            } else {
                crate::profile::record_count(crate::profile::Phase::IdleStreamUpdateAttempt, 1);
                self.update_streamed_frame_draining_ready_html(&budget)
            };
        let result = (
            validation_changed || hash_changed || changed || nav_changed || stream_layout_changed,
            deferred_update,
            stream_layout_changed,
        );
        self.input_background_turn_due = false;
        result
    }

    pub fn drive_idle(&mut self, event_loop: &ActiveEventLoop) -> bool {
        let mut flow = ControlFlow::Wait;
        let changed = self.collect_idle_flow(&mut flow);
        event_loop.set_control_flow(flow);
        changed
    }

    pub(crate) fn collect_idle_flow(&mut self, flow: &mut ControlFlow) -> bool {
        let visual_zoom_redraw = std::mem::take(&mut self.visual_zoom_redraw);
        let input_priority = self.visible_input_priority_at(Instant::now());
        let (changed, deferred_update, stream_layout_changed) = self.update_idle_frame();
        let scroll_priority = self.scroll_priority_frame;
        let needs_redraw = if self.stream_frame.is_some() {
            let (stream_needs_wake, stream_needs_redraw) = self.stream_idle_state();
            if scroll_priority {
                self.next_frame_deadline = None;
                *flow = ControlFlow::WaitUntil(
                    Instant::now() + Duration::from_millis(1),
                );
            } else if stream_needs_wake || deferred_update {
                let deadline = next_frame_deadline(
                    self.next_frame_deadline,
                    Instant::now(),
                    self.stream_frame_interval(),
                );
                self.next_frame_deadline = Some(deadline);
                *flow = ControlFlow::WaitUntil(deadline);
            } else {
                self.next_frame_deadline = None;
                *flow = ControlFlow::Wait;
            }
            scroll_priority || stream_layout_changed || (stream_needs_redraw && !deferred_update)
        } else if let Some(pending) = self.visible_input_presentation.filter(|_| input_priority) {
            *flow = ControlFlow::WaitUntil(pending.deadline);
            self.visible_input_painted.is_none()
        } else {
            let mut doc = self.doc.as_ref().map(|document| document.write_trusted());
            if let Some(document) = &self.doc
                && document.take_external_writes()
            { self.renderer.invalidate_native_progress_discovery(); }
            let parent_redraw = self.renderer.collect_document_idle_flow(
                flow,
                doc.as_deref_mut(),
                self.width,
                self.height,
            );
            drop(doc);
            let (child_wake, child_redraw) = self.stream_idle_state();
            if child_wake {
                let child_deadline = next_frame_deadline(
                    self.next_frame_deadline, Instant::now(), self.stream_frame_interval(),
                );
                // The document renderer may already need an earlier animation,
                // resource or caret tick. Never postpone that for hidden media.
                *flow = crate::scheduling::merge_idle_control_flow(*flow, ControlFlow::WaitUntil(child_deadline));
                if let ControlFlow::WaitUntil(deadline) = *flow {
                    self.next_frame_deadline = Some(deadline);
                }
            }
            parent_redraw || child_redraw
        };
        if needs_redraw {
            self.invalidate_backing();
        }
        match *flow {
            ControlFlow::Wait => crate::profile::record_count(crate::profile::Phase::IdleSchedulerWait, 1),
            ControlFlow::WaitUntil(_) => crate::profile::record_count(crate::profile::Phase::IdleSchedulerTimer, 1),
            _ => {}
        }
        changed || needs_redraw || visual_zoom_redraw
    }

    /// Progress streamed resources and animation work without a native event loop.
    /// Uses the GUI's bounded polling and frame cadence, never network waits.
    pub(crate) fn drive_headless_idle(&mut self) -> bool {
        let visual_zoom_redraw = std::mem::take(&mut self.visual_zoom_redraw);
        let (changed, deferred_update, stream_layout_changed) = self.update_idle_frame();
        let scroll_priority = self.scroll_priority_frame;
        let needs_redraw = if self.stream_frame.is_some() {
            let (_, stream_needs_redraw) = self.stream_idle_state();
            scroll_priority || stream_layout_changed || (stream_needs_redraw && !deferred_update)
        } else {
            self.stream_idle_state().1
        };
        if needs_redraw {
            self.invalidate_backing();
        }
        changed || needs_redraw || visual_zoom_redraw
    }

    #[cfg(test)]
    fn drive_idle_for_test(&mut self) -> bool {
        self.drive_headless_idle()
    }

    fn stream_idle_state(&self) -> (bool, bool) {
        let child_needs_wake = self.embedded_work_deferred || self
            .embedded_views
            .values()
            .any(|child| child.load_event_pending || child.view.stream_idle_state().0);
        let child_needs_redraw = self
            .embedded_views
            .values()
            .any(|child| child.dirty && child.visible);
        let Some(frame) = self.stream_frame.as_ref() else {
            return (child_needs_wake, child_needs_redraw);
        };
        let pending_resources = frame.doc.pending_images.is_some()
            || frame.doc.pending_stylesheets.is_some()
            || frame.doc.has_pending_async_inline_stylesheets()
            || frame.engine.has_pending_fonts();
        if self.embedded_visual_deferred {
            return (self.loading || self.html_parse_backlog || self.deferred_load_result.is_some()
                || !self.pending_hash_events.is_empty() || pending_resources
                || self.geometry_preparation_pending()
                || frame.needs_media_progress() || child_needs_wake, false);
        }
        let readiness = frame.readiness();
        let frame_needs_work = readiness.needs_render() || frame.has_pending_style_or_resource_commit();
        let frame_needs_redraw = frame.needs_visible_render();
        let has_animations = readiness.has_animations();
        let needs_wake = self.loading
            || pending_resources
            || frame_needs_work
            || has_animations
            || frame.needs_media_progress()
            || self.stream_needs_layout
            || child_needs_wake;
        let needs_redraw = self.stream_paint_ready && !self.defer_queued_html_layout()
            && (frame_needs_redraw || self.stream_needs_layout || child_needs_redraw);
        (needs_wake, needs_redraw)
    }

    fn stream_update_pending(&self) -> bool {
        self.stream_needs_layout
            || self.interaction_layout_pending
            || self.stream_frame.as_ref().is_some_and(EngineFrame::needs_idle_update)
    }

    fn stream_frame_update_due(&self) -> bool {
        self.stream_frame_update_due_at(Instant::now())
    }

    fn stream_frame_update_due_at(&self, now: Instant) -> bool {
        if self.visible_input_priority_at(now) { return true; }
        // An acknowledged input paint grants one resource turn, even when
        // that paint just reset the normal frame cadence.
        if self.input_background_turn_due { return true; }
        let Some(frame) = self.stream_frame.as_ref() else {
            return true;
        };
        if frame.needs_immediate_media_update() {
            return true;
        }
        if !self.stream_paint_ready {
            return self.last_stream_frame_update.is_none_or(|last| {
                now.saturating_duration_since(last) >= self.stream_frame_interval()
            });
        }
        self.stream_needs_layout
            || self.interaction_layout_pending
            || frame.needs_immediate_update()
            // The native deadline already accounts for frame cadence. Measuring
            // again from update completion would skip a tick after any work.
            || self.next_frame_deadline.is_some_and(|deadline| now >= deadline)
            || self.last_stream_frame_update.is_none_or(|last| {
                now.saturating_duration_since(last) >= self.stream_frame_interval()
            })
    }

    fn stream_frame_interval(&self) -> Duration {
        if self.only_hidden_media_work() {
            return BACKGROUND_MEDIA_INTERVAL;
        }
        let Some(frame) = self.stream_frame.as_ref() else {
            return ANIMATION_FRAME_INTERVAL;
        };
        if self.loading
            || frame.doc.pending_images.is_some()
            || frame.doc.pending_stylesheets.is_some()
            || frame.engine.has_pending_fonts()
            || !frame.media_only_idle()
        {
            ANIMATION_FRAME_INTERVAL
        } else {
            BACKGROUND_MEDIA_INTERVAL
        }
    }

    fn only_hidden_media_work(&self) -> bool {
        if self.loading || self.html_parse_backlog || self.deferred_load_result.is_some()
            || self.embedded_work_deferred || self.scroll_priority_frame
            || !self.pending_hash_events.is_empty()
        {
            return false;
        }
        let mut media = false;
        if let Some(frame) = self.stream_frame.as_ref() {
            if frame.doc.pending_images.is_some() || frame.doc.pending_stylesheets.is_some()
                || frame.doc.has_pending_async_inline_stylesheets() || frame.engine.has_pending_fonts()
                || (!self.embedded_visual_deferred
                    && (self.stream_needs_layout || self.interaction_layout_pending || frame.needs_idle_update()))
            {
                return false;
            }
            media = self.embedded_visual_deferred && frame.needs_media_progress();
        }
        for child in self.embedded_views.values() {
            if child.load_event_pending || (child.dirty && child.visible) {
                return false;
            }
            if child.view.stream_idle_state().0 {
                if !child.view.only_hidden_media_work() { return false; }
                media = true;
            }
        }
        media
    }

    fn first_stream_paint_pending(&self) -> bool {
        self.navigation_paint_started.is_some()
            && self.stream_paint_ready && self.stream_layout_committed
            && !self.stream_frame.as_ref().is_some_and(EngineFrame::initial_cascade_preparation_pending)
            && !self.interaction_layout_pending
            && self.last_stream_frame_update.is_some_and(|last| {
                Instant::now().saturating_duration_since(last) < STREAM_PROGRESS_INTERVAL
            })
    }

    fn stream_content_uncommitted(&self) -> bool {
        self.stream_frame.as_ref().is_some_and(|frame|
            !self.stream_paint_ready || !self.stream_layout_committed
                || frame.initial_cascade_preparation_pending())
    }

    fn paint_visible_checkpoint(&mut self, target: &mut Pixmap, x: i32, y: i32, scale: f32) -> bool {
        let Some(frame) = self.stream_frame.as_ref() else {
            self.checkpoint_paint = None;
            return false;
        };
        if !self.stream_paint_ready || self.checkpoint_native_presentation || self.renderer.zoom != 1.0 {
            self.checkpoint_paint = None;
            return false;
        }
        let Some((identity, snapshot)) = frame.visible_geometry_checkpoint() else {
            self.checkpoint_paint = None;
            return false;
        };
        if !scale.is_finite() || scale <= 0.0
            || snapshot.visible_band.w != self.width || snapshot.visible_band.h != self.height
        {
            self.checkpoint_paint = None;
            return false;
        }
        let reuse = self.checkpoint_paint.as_ref().is_some_and(|cached|
            cached.context.hovered == frame.doc.hovered_box
                && cached.context.active == frame.doc.active_box
                && cached.context.visited == frame.doc.visited_urls
                && cached.context.base_url == frame.doc.base_url
                && cached.context.viewport == (self.width, self.height)
                && cached.context.scale == scale
                && cached.context.zoom == self.renderer.zoom
                && frame.visible_geometry_checkpoint_for(&cached.identity).is_some()
                && cached.paint.input_generation() == snapshot.input_generation
                && cached.paint.visible_band() == snapshot.visible_band
                && cached.paint.scroll_height() == snapshot.scroll_height);
        if !reuse {
            self.checkpoint_paint = None;
            let context = CheckpointPaintContext {
                hovered: frame.doc.hovered_box, active: frame.doc.active_box,
                visited: frame.doc.visited_urls.clone(), base_url: frame.doc.base_url.clone(),
                viewport: (self.width, self.height), scale, zoom: self.renderer.zoom,
            };
            let identity = identity.clone();
            let canvas = crate::renderer::VisibleCheckpointCanvas {
                root_is_html: frame.doc.root.tag == "html",
                body_node_id: frame.doc.root.children.iter()
                    .find(|node| node.tag == "body").map(|node| node.node_id),
            };
            #[cfg(test)]
            { self.checkpoint_recordings += 1; }
            let Some(paint) = self.renderer.prepare_visible_checkpoint(snapshot, canvas, scale,
                context.hovered, context.active, &context.visited, &context.base_url)
            else { return false; };
            // Recording may promote fonts. Never publish against stale inputs.
            if frame.visible_geometry_checkpoint_for(&identity).is_none() { return false; }
            let w = (self.width * scale).ceil();
            let h = (self.height * scale).ceil();
            if !w.is_finite() || !h.is_finite() || w < 1.0 || h < 1.0
                || w >= u32::MAX as f32 || h >= u32::MAX as f32 { return false; }
            let Some(backing) = Pixmap::new(w as u32, h as u32) else { return false; };
            self.checkpoint_paint = Some(BrowserCheckpointPaint { identity, paint, context, backing });
        }
        let cached = self.checkpoint_paint.as_mut().unwrap();
        if x as i64 >= target.width() as i64 || y as i64 >= target.height() as i64
            || x as i64 + cached.backing.width() as i64 <= 0
            || y as i64 + cached.backing.height() as i64 <= 0 { return false; }
        let font_before = (webcanvas::fonts::font_resource_signature(&self.renderer.font_system),
            crate::layout::inline_layout::font_paint_cache_scope(&self.renderer.font_system));
        if !self.renderer.render_visible_checkpoint(&cached.paint, &mut cached.backing, scale)
            || frame.visible_geometry_checkpoint_for(&cached.identity).is_none()
            || font_before != (webcanvas::fonts::font_resource_signature(&self.renderer.font_system),
                crate::layout::inline_layout::font_paint_cache_scope(&self.renderer.font_system))
        {
            self.checkpoint_paint = None;
            return false;
        }
        // Only immutable replay reaches the external target; partial geometry
        // never enters committed renderer caches or input hit testing.
        blit_viewport_from_backing(&cached.backing, target, x, y, 0,
            cached.backing.width(), cached.backing.height());
        self.stream_frame.as_mut().unwrap().acknowledge_visible_geometry_paint(&cached.identity);
        if let Some(started) = self.navigation_paint_started.take() {
            crate::profile::record(crate::profile::Phase::NavigationToContentPaint, started.elapsed());
        }
        true
    }

    fn defer_queued_html_layout(&self) -> bool {
        self.defer_queued_html_layout_at(Instant::now())
    }

    fn held_current_html_chunk(&self) -> bool {
        self.deferred_load_result.as_ref().is_some_and(|result| match result {
            BrowserViewLoadResult::ParsedChunk { load_id, .. } => *load_id == self.load_id,
            BrowserViewLoadResult::ParsedComplete { .. } | BrowserViewLoadResult::SvgDocument { .. } => false,
            #[cfg(test)]
            BrowserViewLoadResult::HtmlChunk { load_id, .. } => *load_id == self.load_id,
            #[cfg(test)]
            BrowserViewLoadResult::Complete { .. } => false,
        })
    }

    fn defer_queued_html_layout_at(&self, now: Instant) -> bool {
        // Yield between ready HTML batches before paying for prefix geometry.
        // A paused/empty stream never enters this fence; the deadline also lets
        // large documents publish progress while their tail keeps arriving.
        let ready_current_html = self.held_current_html_chunk();
        // Each actual snapshot renews replacement batching, not the lifetime of
        // the navigation. The frame excludes still-valid preparation work.
        let batch_started = self.initial_stream_batch_started.into_iter()
            .chain(self.stream_frame.as_ref().and_then(EngineFrame::initial_cascade_snapshot_started))
            .max();
        if self.html_parse_backlog && ready_current_html
            && !self.stream_layout_committed
            && self.stream_paint_ready && !self.interaction_layout_pending
            && batch_started.is_some_and(|started|
                now.saturating_duration_since(started) < STREAM_PROGRESS_INTERVAL)
        {
            return true;
        }
        // A temporarily empty parser channel is not the end of the stream.
        // Keep staggered HTML arrivals in the same bounded progress batch.
        (self.html_parse_backlog || (self.loading && self.stream_needs_layout))
            && (self.stream_layout_committed
                || (!self.stream_paint_ready && self.last_stream_frame_update.is_some()))
            && !self.interaction_layout_pending
            && self.last_stream_frame_update.is_some_and(|last| {
                now.saturating_duration_since(last) < STREAM_PROGRESS_INTERVAL
            })
    }

    fn completed_viewport_owner_ready(&self) -> bool {
        self.stream_frame.is_some() && self.doc.is_none()
            && self.stream_layout_committed && self.stream_paint_ready
            // ParsedComplete ends loading; its receiver may remain retained.
            && !self.loading && !self.html_parse_backlog
            && self.deferred_load_result.is_none()
            && !self.stream_needs_layout && !self.interaction_layout_pending
            && !self.scroll_priority_frame && self.visible_input_presentation.is_none()
            && !self.native_caret_reveal_pending && !self.fragment_scroll_pending
            && self.pending_hash_events.is_empty() && !self.document_navigation_pending
            && !self.joint_navigation_pending && !self.embedded_visual_deferred
            && self.embedded_publication_owners_ready()
            && !self.checkpoint_native_presentation
    }

    fn completed_viewport_stamp(&self, scale: f32) -> Option<CompletedViewportStamp> {
        if !self.completed_viewport_owner_ready() || !scale.is_finite() || scale <= 0.0
            || !self.width.is_finite() || !self.height.is_finite()
            || self.width <= 0.0 || self.height <= 0.0 || !self.renderer.zoom.is_finite() {
            return None;
        }
        let doc = &self.stream_frame.as_ref()?.doc;
        Some(CompletedViewportStamp {
            publication: self.completed_viewport_serial,
            document_address: doc as *const crate::Document as usize,
            load_id: self.load_id, generation: doc.layout_generation,
            viewport: (self.width, self.height),
            document_viewport: (doc.viewport_w, doc.viewport_h),
            scale, zoom: self.renderer.zoom, scroll: (doc.scroll_x, doc.scroll_y),
            hovered: doc.hovered_box, active: doc.active_box,
        })
    }

    fn completed_viewport_fonts(&self) -> (u64, crate::layout::inline_layout::FontCacheScope) {
        (webcanvas::fonts::font_resource_signature(&self.renderer.font_system),
            crate::layout::inline_layout::font_paint_cache_scope(&self.renderer.font_system))
    }

    fn completed_visible_children_current(&self, scale: f32) -> bool {
        let parent_scale = scale;
        self.embedded_views.iter().filter(|(_, child)| child.visible).all(|(id, child)| {
            // A zoomed frame paints at the parent scale times its zoom.
            let scale = child.paint_scale(parent_scale);
            if child.dirty || child.scale != scale
                || child.view.embedded_views.values().any(|nested| nested.visible) {
                return false;
            }
            let Some(published) = child.view.completed_viewport_paint else { return false; };
            if published.source != CompletedViewportSource::Direct
                || child.published_paint != Some(published) { return false; }
            let Some(node) = self.stream_frame.as_ref().and_then(|frame| frame.doc.get_node(*id))
                else { return false; };
            let Some(pixels) = node.image_data.as_ref() else { return false; };
            if child.published_pixels.as_ptr() != Arc::as_ptr(pixels)
                || node.image_data_width != (child.view.width * scale).ceil().max(1.0) as u32
                || node.image_data_height != (child.view.height * scale).ceil().max(1.0) as u32 {
                return false;
            }
            let Some(stamp) = child.view.completed_viewport_stamp(scale) else { return false; };
            // Raw child exposure clears the very proof authenticated at its
            // direct publication. Never bless an old bitmap with fresh inputs.
            published.stamp == stamp
                && child.view.completed_viewport_current(stamp, CompletedViewportSource::Direct)
                    == Some(published)
        })
    }

    fn completed_viewport_current(&self, stamp: CompletedViewportStamp,
        source: CompletedViewportSource) -> Option<CompletedViewportPaint> {
        let frame = self.stream_frame.as_ref()?;
        let doc = &frame.doc;
        // Cheap state and renderer rejection precede the Frame's dirty-tree
        // validation. Shared documents cannot supply this ownership proof.
        if doc.style_dirty || doc.native_state_dirty || doc.hover_changed
            || !doc.active_animations.is_empty() || !doc.transition_states.is_empty()
            || !self.renderer.completed_viewport_reusable(doc, stamp.scale, self.width, self.height)
            || !self.completed_visible_children_current(stamp.scale)
            || frame.completed_viewport_work_pending() || frame.needs_media_progress() {
            return None;
        }
        Some(CompletedViewportPaint { stamp, fonts: self.completed_viewport_fonts(), source })
    }

    fn complete_viewport_destination(&self, target: &Pixmap, x: i32, y: i32, scale: f32) -> bool {
        let width = (self.width * scale).ceil();
        let height = (self.height * scale).ceil();
        x >= 0 && y >= 0 && width.is_finite() && height.is_finite()
            && width > 0.0 && height > 0.0
            && x as f64 + f64::from(width) <= f64::from(target.width())
            && y as f64 + f64::from(height) <= f64::from(target.height())
    }

    /// Authenticates already-painted page pixels, not a new publication or a
    /// platform presentation. Callers retain this opaque key only after their
    /// own successful presentation and compare it again before skipping paint.
    pub(crate) fn completed_viewport_presentation_key(&self, scale: f32) -> Option<CompletedViewportPresentationKey> {
        if self.visual_zoom.is_active() { return None; }
        let previous = self.completed_viewport_paint?;
        if previous.source != CompletedViewportSource::Backing { return None; }
        let stamp = self.completed_viewport_stamp(scale)?;
        // Reject changed stamps before fonts, subtree scans or renderer work.
        if previous.stamp != stamp { return None; }
        let viewport = self.viewport_pixmap.as_ref()?;
        let width = (self.width * scale).ceil() as u32;
        let height = (self.height * scale).ceil() as u32;
        if viewport.width() != width || viewport.height() != height
            || self.completed_viewport_current(stamp, CompletedViewportSource::Backing) != Some(previous) {
            return None;
        }
        Some(CompletedViewportPresentationKey {
            paint: previous,
            document_address: stamp.document_address,
            physical_dimensions: (width, height),
        })
    }

    /// Explicit debug-command snapshot; never called by painting or scheduling.
    pub(crate) fn page_reuse_diagnostic(&self, scale: f32) -> serde_json::Value {
        let embedded_ready = self.embedded_publication_owners_ready();
        let owner_checks = [
            ("no_stream_frame", self.stream_frame.is_none()),
            ("shared_document", self.doc.is_some()),
            ("layout_uncommitted", !self.stream_layout_committed),
            ("paint_not_ready", !self.stream_paint_ready),
            ("loading", self.loading),
            ("html_parse_backlog", self.html_parse_backlog),
            ("deferred_load_result", self.deferred_load_result.is_some()),
            ("stream_needs_layout", self.stream_needs_layout),
            ("interaction_layout_pending", self.interaction_layout_pending),
            ("scroll_priority_frame", self.scroll_priority_frame),
            ("visible_input_pending", self.visible_input_presentation.is_some()),
            ("caret_reveal_pending", self.native_caret_reveal_pending),
            ("fragment_scroll_pending", self.fragment_scroll_pending),
            ("hash_events_pending", !self.pending_hash_events.is_empty()),
            ("document_navigation_pending", self.document_navigation_pending),
            ("joint_navigation_pending", self.joint_navigation_pending),
            ("embedded_visual_deferred", self.embedded_visual_deferred),
            ("embedded_publication_owners_pending", !embedded_ready),
            ("checkpoint_native_presentation", self.checkpoint_native_presentation),
        ];
        let owner_reason = owner_checks.iter().find(|(_, blocked)| *blocked).map(|(name, _)| *name);
        let stamp = self.completed_viewport_stamp(scale);
        let previous = self.completed_viewport_paint;
        let renderer_reusable = self.stream_frame.as_ref().map(|frame|
            self.renderer.completed_viewport_reusable(&frame.doc, scale, self.width, self.height));
        let renderer_inner_reason = self.stream_frame.as_ref().and_then(|frame|
            self.renderer.completed_viewport_rejection(&frame.doc, scale, self.width, self.height));
        let children_current = self.completed_visible_children_current(scale);
        let idle_pending = self.stream_frame.as_ref().map(|frame| frame.needs_idle_update());
        let viewport_work_pending = self.stream_frame.as_ref().map(|frame|
            frame.completed_viewport_work_pending());
        let media_pending = self.stream_frame.as_ref().map(|frame| frame.needs_media_progress());
        let doc_reason = self.stream_frame.as_ref().and_then(|frame| {
            let doc = &frame.doc;
            [ ("style_dirty", doc.style_dirty), ("native_state_dirty", doc.native_state_dirty),
              ("hover_changed", doc.hover_changed), ("active_animations", !doc.active_animations.is_empty()),
              ("transition_states", !doc.transition_states.is_empty()) ]
                .into_iter().find(|(_, blocked)| *blocked).map(|(name, _)| name)
        });
        let current_reason = owner_reason
            .or_else(|| stamp.is_none().then_some("invalid_viewport_scale_or_zoom"))
            .or(doc_reason)
            .or_else(|| (renderer_reusable == Some(false)).then_some("renderer_not_reusable"))
            .or_else(|| (!children_current).then_some("children_not_current"))
            .or_else(|| (viewport_work_pending == Some(true)).then_some("frame_completed_viewport_work_pending"))
            .or_else(|| (media_pending == Some(true)).then_some("frame_media_pending"));
        let backing = self.viewport_pixmap.as_ref().map(|p| (p.width(), p.height()));
        let required = ((self.width * scale).ceil() as u32, (self.height * scale).ceil() as u32);
        let fonts_current = previous.map(|paint| paint.fonts == self.completed_viewport_fonts());
        let stamp_matches = previous.zip(stamp).map(|(paint, stamp)| paint.stamp == stamp);
        let stamp_json = |s: CompletedViewportStamp| serde_json::json!({
            "publication": s.publication, "load_id": s.load_id, "generation": s.generation,
            "viewport": s.viewport, "document_viewport": s.document_viewport,
            "scale": s.scale, "zoom": s.zoom, "scroll": s.scroll,
            "hovered": s.hovered, "active": s.active
        });
        let first_reason = if self.visual_zoom.is_active() { Some("visual_zoom_active") }
            else if previous.is_none() { Some("no_publication") }
            else if previous.is_some_and(|p| p.source != CompletedViewportSource::Backing) { Some("direct_publication") }
            else if stamp.is_none() { owner_reason.or(Some("invalid_viewport_scale_or_zoom")) }
            else if stamp_matches == Some(false) { Some("stamp_mismatch") }
            else if backing.is_none() { Some("no_backing") }
            else if backing != Some(required) { Some("backing_dimensions_mismatch") }
            else { current_reason.or_else(|| (fonts_current == Some(false)).then_some("font_mismatch")) };
        serde_json::json!({
            "ok": true, "eligible": self.completed_viewport_presentation_key(scale).is_some(),
            "first_reason": first_reason, "publication_candidate_reason": current_reason,
            "owner_current": self.completed_viewport_owner_ready(),
            "embedded_publication_owners_ready": embedded_ready,
            "embedded_pending_work": {
                "aggregate_deferred": self.embedded_work_deferred,
                "child_loads": self.embedded_views.values().filter(|child| child.load_event_pending).count(),
                "child_input": self.embedded_views.values().filter(|child|
                    child.view.visible_input_presentation.is_some()).count(),
                "child_deferred": self.embedded_views.values().filter(|child|
                    child.view.embedded_work_deferred).count()
            },
            "owner_blockers": owner_checks.into_iter().filter(|(_, blocked)| *blocked)
                .map(|(name, _)| name).collect::<Vec<_>>(),
            "renderer_reusable": renderer_reusable, "children_current": children_current,
            "renderer_inner_reason": renderer_inner_reason,
            "frame_idle_pending": idle_pending, "frame_media_pending": media_pending,
            "frame_completed_viewport_work_pending": viewport_work_pending,
            "publication": previous.map(|p| p.stamp.publication),
            "source": previous.map(|p| if p.source == CompletedViewportSource::Backing { "backing" } else { "direct" }),
            "stamp_matches": stamp_matches, "fonts_current": fonts_current,
            "published_stamp": previous.map(|p| stamp_json(p.stamp)),
            "current_stamp": stamp.map(stamp_json),
            "document_address_matches": previous.zip(stamp)
                .map(|(p, s)| p.stamp.document_address == s.document_address),
            "scale": scale, "viewport": [self.width, self.height],
            "backing_dimensions": backing, "required_dimensions": required,
            "frame": self.stream_frame.as_ref().map(|frame| serde_json::json!({
                "needs_render": frame.needs_render(), "dirty_layout": frame.doc.has_dirty_layout(),
                "style_or_resource_commit": frame.has_pending_style_or_resource_commit(),
                "pending_images": frame.doc.pending_images.is_some(),
                "pending_stylesheets": frame.doc.pending_stylesheets.is_some(),
                "pending_inline_stylesheets": frame.doc.has_pending_async_inline_stylesheets(),
                "animations": frame.has_animations(),
                "idle_inputs": frame.page_reuse_idle_diagnostic()
            })),
            "availability": { "renderer_inner_reason": self.stream_frame.is_some(),
                "frame_private_idle_inputs": self.stream_frame.is_some() }
        })
    }

    #[cfg(test)]
    fn reuse_completed_viewport(&mut self, target: &mut Pixmap, x: i32, y: i32, scale: f32) -> bool {
        self.reuse_completed_viewport_with_key(target, x, y, scale).is_some()
    }

    fn reuse_completed_viewport_with_key(&mut self, target: &mut Pixmap, x: i32, y: i32, scale: f32)
        -> Option<CompletedViewportPresentationKey> {
        if !self.complete_viewport_destination(target, x, y, scale) { return None; }
        let key = self.completed_viewport_presentation_key(scale)?;
        let viewport = self.viewport_pixmap.as_ref().unwrap();
        let width = (self.width * scale).ceil() as u32;
        let height = (self.height * scale).ceil() as u32;
        blit_viewport_from_backing(viewport, target, x, y, 0, width, height);
        crate::profile::record_count(crate::profile::Phase::CompletedViewportReuse, 1);
        #[cfg(test)]
        { self.completed_viewport_reuses += 1; }
        Some(key)
    }

    pub fn paint_into(&mut self, target: &mut Pixmap, x: i32, y: i32, scale: f32) {
        let _ = self.paint_into_with_presentation_key(target, x, y, scale);
    }

    pub(crate) fn paint_into_with_presentation_key(&mut self, target: &mut Pixmap,
        x: i32, y: i32, scale: f32) -> Option<CompletedViewportPresentationKey> {
        let _profile = crate::profile::span(crate::profile::Phase::BrowserPagePaint);
        self.visible_input_painted = None;
        self.embedded_scale = scale;
        if self.visual_zoom.is_active() {
            let width = (self.width * scale).ceil().max(1.0) as u32;
            let height = (self.height * scale).ceil().max(1.0) as u32;
            let mut source = self.visual_zoom_pixmap.take().filter(|p|
                p.width() == width && p.height() == height)
                .or_else(|| Pixmap::new(width, height));
            if let Some(source) = source.as_mut() {
                self.paint_into_unreused(source, 0, 0, scale);
                self.visual_zoom.paint(source, target, x, y, scale);
            }
            self.visual_zoom_pixmap = source;
            self.completed_viewport_paint = None;
            return None;
        }
        if let Some(key) = self.reuse_completed_viewport_with_key(target, x, y, scale) {
            crate::profile::finish_scroll_paint();
            return Some(key);
        }
        self.paint_into_unreused(target, x, y, scale);
        None
    }

    fn paint_into_unreused(&mut self, target: &mut Pixmap, x: i32, y: i32, scale: f32) {
        // Every fallback may overwrite the existing viewport scratch pixels.
        self.completed_viewport_paint = None;
        if self.stream_layout_committed && self.defer_queued_html_layout()
            && !self.scroll_priority_frame && !self.visible_input_priority_at(Instant::now())
            && !self.first_stream_paint_pending()
        {
            if let Some(frame) = self.stream_frame.as_mut()
                && frame.set_device_pixel_ratio(scale)
            {
                self.stream_needs_layout = true;
                self.wake();
            }
            // The live streamed DOM is newer than the committed commands.
            // Even a failed patch must never fall through to live recording.
            let view_w = ((self.width * scale).ceil() as u32).max(1).min(target.width());
            let view_h = ((self.height * scale).ceil() as u32).max(1).min(target.height());
            if x == 0 && y == 0 && target.width() == view_w && target.height() == view_h {
                if let Some(frame) = self.stream_frame.as_ref() {
                    self.renderer.render_committed_pixels(&frame.doc, target, scale, self.width, self.height);
                }
            } else {
                if self.viewport_pixmap.as_ref().is_none_or(|pm| pm.width() != view_w || pm.height() != view_h) {
                    self.viewport_pixmap = Pixmap::new(view_w, view_h);
                }
                if let (Some(frame), Some(viewport)) = (self.stream_frame.as_ref(), self.viewport_pixmap.as_mut())
                    && self.renderer.render_committed_pixels(&frame.doc, viewport, scale, self.width, self.height)
                {
                    blit_viewport_from_backing(viewport, target, x, y, 0, view_w, view_h);
                }
            }
            return;
        }
        if self.stream_frame.is_none() && self.interaction_layout_pending {
            self.layout_active();
        }
        if let Some(frame) = self.stream_frame.as_mut() {
            if frame.set_device_pixel_ratio(scale) {
                self.stream_needs_layout = true;
                self.wake();
            }
        }
        // Painting must not synchronously drain network/resources, but it does
        // have to consume already-queued interaction style work. Otherwise a
        // hover/focus change can set stream_needs_layout and then render the
        // stale display list forever until an unrelated resource tick happens.
        if (self.stream_needs_layout || (!self.stream_layout_committed && self.geometry_preparation_pending()))
            && !self.scroll_priority_frame
            && (!self.defer_queued_html_layout() || self.visible_input_priority_at(Instant::now()))
        {
            self.ensure_streamed_layout_current();
        }
        // A settled resize can publish a dependency-closed viewport before its
        // offscreen tail finishes, just like the initial streamed layout.
        if self.paint_visible_checkpoint(target, x, y, scale) {
            crate::profile::finish_scroll_paint();
            self.scroll_priority_frame = false;
            return;
        }
        if self.stream_content_uncommitted() {
            let view_w = ((self.width * scale).ceil() as u32).max(1).min(target.width());
            let view_h = ((self.height * scale).ceil() as u32).max(1).min(target.height());
            if let Some(color) = self.stream_canvas_color {
                fill_stream_canvas(target, x, y, view_w, view_h, color, self.embedded_depth > 0);
            } else { fill_placeholder(target, x, y, view_w, view_h); }
            crate::profile::finish_scroll_paint();
            self.scroll_priority_frame = false;
            return;
        }
        self.checkpoint_paint = None;
        if self.stream_frame.is_none() || self.stream_paint_ready {
            self.apply_pending_fragment_scroll();
            self.paint_embedded_surfaces(scale);
        }
        if std::mem::take(&mut self.native_caret_reveal_pending) {
            if let Some(frame) = self.stream_frame.as_mut() {
                self.renderer.reveal_native_control_caret(&mut frame.doc);
            } else if let Some(document) = self.doc.as_ref() {
                self.renderer
                    .reveal_native_control_caret(&mut document.write_trusted());
            }
        }
        let width_px = target.width().max(1);
        let height_px = target.height().max(1);
        let view_w = ((self.width * scale).ceil() as u32).max(1).min(width_px);
        let view_h = ((self.height * scale).ceil() as u32).max(1).min(height_px);
        if self.stream_content_uncommitted() {
            if let Some(color) = self.stream_canvas_color {
                fill_stream_canvas(target, x, y, view_w, view_h, color, self.embedded_depth > 0);
            } else {
                fill_placeholder(target, x, y, view_w, view_h);
            }
            crate::profile::finish_scroll_paint();
            self.scroll_priority_frame = false;
            return;
        }
        let mut painted_content = false;
        let complete_destination = self.complete_viewport_destination(target, x, y, scale);
        let fonts_before = (complete_destination && self.completed_viewport_owner_ready())
            .then(|| self.completed_viewport_fonts());
        let mut painted_backing = false;
        if x == 0 && y == 0 && target.width() == view_w && target.height() == view_h {
            if let Some(frame) = self.stream_frame.as_mut() {
                if self.stream_paint_ready {
                    #[cfg(test)]
                    { self.completed_viewport_renderer_paints += 1; }
                    self.renderer.render_in_viewport(&mut frame.doc, target, scale, Some((self.width, self.height)));
                    painted_content = true;
                } else {
                    fill_placeholder(target, x, y, view_w, view_h);
                }
            } else if let Some(document) = self.doc.as_ref() {
                #[cfg(test)]
                { self.completed_viewport_renderer_paints += 1; }
                self.renderer.render_in_viewport(&mut document.write_trusted(), target, scale, Some((self.width, self.height)));
                painted_content = true;
            } else {
                fill_placeholder(target, x, y, view_w, view_h);
            }
        } else {
            let needs_pixmap = self
                .viewport_pixmap
                .as_ref()
                .is_none_or(|pm| pm.width() != view_w || pm.height() != view_h);
            if needs_pixmap {
                self.viewport_pixmap = Pixmap::new(view_w, view_h);
            }
            if let Some(viewport) = self.viewport_pixmap.as_mut() {
                if let Some(frame) = self.stream_frame.as_mut() {
                    if self.stream_paint_ready {
                        #[cfg(test)]
                        { self.completed_viewport_renderer_paints += 1; }
                        self.renderer.render_in_viewport(&mut frame.doc, viewport, scale, Some((self.width, self.height)));
                        painted_content = true;
                        painted_backing = true;
                        blit_viewport_from_backing(viewport, target, x, y, 0, view_w, view_h);
                    } else {
                        fill_placeholder(target, x, y, view_w, view_h);
                    }
                } else if let Some(document) = self.doc.as_ref() {
                    #[cfg(test)]
                    { self.completed_viewport_renderer_paints += 1; }
                    self.renderer.render_in_viewport(&mut document.write_trusted(), viewport, scale, Some((self.width, self.height)));
                    painted_content = true;
                    blit_viewport_from_backing(viewport, target, x, y, 0, view_w, view_h);
                } else {
                    fill_placeholder(target, x, y, view_w, view_h);
                }
            } else {
                fill_placeholder(target, x, y, view_w, view_h);
            }
        }
        if painted_content && let Some(started) = self.navigation_paint_started.take() {
            crate::profile::record(crate::profile::Phase::NavigationToContentPaint, started.elapsed());
        }
        // Direct paints authenticate child publications, not scratch pixels.
        // Both sources share the same readiness/font/renderer proof.
        let source = if painted_backing { CompletedViewportSource::Backing }
            else { CompletedViewportSource::Direct };
        if painted_content && complete_destination
            && let Some(stamp) = self.completed_viewport_stamp(scale)
            && let Some(mut completed) = self.completed_viewport_current(stamp, source)
            && fonts_before == Some(completed.fonts)
            && let Some(serial) = self.completed_viewport_serial.checked_add(1)
        {
            self.completed_viewport_serial = serial;
            completed.stamp.publication = serial;
            self.completed_viewport_paint = Some(completed);
        }
        let full_view_w = (self.width * scale).ceil();
        let full_view_h = (self.height * scale).ceil();
        let complete_visible_viewport = x >= 0 && y >= 0 && full_view_w > 0.0 && full_view_h > 0.0
            && (x as f64 + f64::from(full_view_w)) <= f64::from(target.width())
            && (y as f64 + f64::from(full_view_h)) <= f64::from(target.height());
        if painted_content && complete_visible_viewport && self.visible_input_presentation.is_some()
            && !self.interaction_layout_pending && !self.stream_needs_layout
            && self.active_doc().is_some_and(|doc|
                !doc.style_dirty && !doc.native_state_dirty && !doc.has_dirty_layout())
        {
            self.visible_input_painted = self.visible_input_presentation.map(|pending| pending.serial);
        }
        crate::profile::finish_scroll_paint();
        self.scroll_priority_frame = false;
    }

    pub(crate) fn set_retained_scroll_native(&mut self, enabled: bool) {
        self.renderer.set_retained_scroll_native(enabled && !self.visual_zoom.is_active());
    }

    pub(crate) fn set_retained_pictures_native(&mut self, enabled: bool) {
        let enabled = enabled && !self.visual_zoom.is_active();
        if self.checkpoint_native_presentation != enabled {
            self.checkpoint_native_presentation = enabled;
            self.checkpoint_paint = None;
            self.wire_streamed_font_resources();
        }
        self.renderer.set_retained_pictures_native(enabled);
    }

    pub(crate) fn set_retained_pictures_software(&mut self, enabled: bool) {
        self.renderer.set_retained_pictures_software(enabled && !self.visual_zoom.is_active());
    }

    pub(crate) fn retained_picture_base(&self) -> Option<Arc<Pixmap>> {
        self.renderer.retained_picture_base()
    }

    pub(crate) fn take_retained_pictures(&mut self, y: f32) -> Vec<crate::gpu::PictureLayer> {
        let mut pictures = self.renderer.take_retained_pictures();
        for picture in &mut pictures {
            picture.transform[5] += y;
            let [x, source_top, width, height] =
                picture.clip.unwrap_or([0.0, 0.0, self.width, self.height]);
            let left = x.max(0.0).min(self.width);
            let top = source_top.max(0.0).min(self.height);
            let right = (x + width).max(left).min(self.width);
            let bottom = (source_top + height).max(top).min(self.height);
            picture.clip = Some([left, top + y, right - left, bottom - top]);
        }
        pictures
    }

    pub(crate) fn take_retained_scroll_layer(
        &mut self,
        y: f32,
    ) -> Option<crate::renderer::RetainedScrollLayer> {
        let mut layer = self.renderer.take_retained_scroll_layer()?;
        layer.0.frame.y += y;
        Some(layer)
    }

    pub fn handle_mouse_move(&mut self, x: f32, y: f32) -> bool {
        self.handle_mouse_move_inner(x, y, None)
    }

    pub(crate) fn handle_mouse_move_with_cursor(&mut self, x: f32, y: f32) -> (bool, CSSCursor) {
        let (changed, cursor, _) = self.handle_mouse_move_with_cursor_image(x, y, None);
        (changed, cursor)
    }

    /// `handle_mouse_move_with_cursor`, plus the cursor image for
    /// `image_dpr` (`cursor_image_for_sample`) from the same hit test.
    pub(crate) fn handle_mouse_move_with_cursor_image(&mut self, x: f32, y: f32, image_dpr: Option<f32>)
        -> (bool, CSSCursor, Option<CursorImage>) {
        let mut sample = CursorSample { keyword: None, image_dpr, image: None };
        let changed = self.handle_mouse_move_inner(x, y, Some(&mut sample));
        // In particular, release a shared document's non-reentrant write guard
        // in the inner call before cursor_at acquires its read guard.
        match sample.keyword {
            Some(keyword) => (changed, keyword, sample.image),
            None => {
                let (keyword, image) = self.cursor_and_image_at(x, y, image_dpr);
                (changed, keyword, image)
            }
        }
    }

    fn pointer_cursor_shareable(doc: &Document) -> bool {
        // Canonical DOM listeners (including compiled inline/IDL handlers) all
        // use this map. Never infer callback freedom from an event's return value.
        doc.event_targets.is_empty()
            // on_form_event is installed by ordinary completed navigation.
            // MouseMove can invoke it only through drag_range_to, excluded below.
            && doc.on_navigate.is_none()
            && doc.on_dom_mutation.is_none()
            && doc.on_visibility_change.is_none()
            && doc.on_title_change.is_none()
            && doc.top_layer.is_empty()
            && doc.open_picker == 0 && doc.open_select == 0 && doc.select_popup().is_none()
            && doc.scrollbar_drag.is_none() && doc.resize_drag.is_none()
            && doc.dragging_range == 0 && doc.drag_source == 0 && !doc.drag_active
            && doc.pointer_buttons == 0 && doc.mousedown_target == 0 && !doc.editor.mouse_down
            && !doc.style_dirty && !doc.native_state_dirty && !doc.hover_changed
            && !doc.root.layout.layout_dirty && !doc.root.has_dirty_layout_descendant
            && !doc.needs_animation_frame && doc.animation_overrides.is_empty()
    }

    fn hover_has_effective_svg_classes(&self) -> bool {
        self.stream_frame.as_ref().map_or_else(
            || self.renderer.has_effective_svg_classes(),
            |frame| frame.engine.has_effective_svg_classes(),
        )
    }

    fn handle_mouse_move_inner(
        &mut self, x: f32, y: f32, mut cursor: Option<&mut CursorSample>,
    ) -> bool {
        let _profile = crate::profile::span(crate::profile::Phase::InputMouseMove);
        if self.stream_content_uncommitted() {
            self.pointer_position = self.visual_zoom.point((x, y));
            return false;
        }
        if x < 0.0 || y < 0.0 || x >= self.width || y >= self.height {
            return self.handle_mouse_leave();
        }
        let (x, y) = self.visual_zoom.point((x, y));
        self.pointer_position = (x, y);
        let private_pointer_sample = self.stream_frame.is_some() && self.doc.is_none();
        let share_cursor = cursor.is_some() && private_pointer_sample
            && self.embedded_views.is_empty() && self.hovered_embedded.is_none()
            && self.native_selection_drag.is_none() && !self.visual_zoom.is_active()
            && x.is_finite() && y.is_finite();
        let sampled_hit = (!self.embedded_views.is_empty()).then(|| {
            self.active_doc().and_then(|doc| doc.viewport_pointer_hit(x, y)).unwrap_or(0)
        });
        let embedded = sampled_hit.and_then(|id| self.embedded_at_target(x, y, id));
        let mut boundary_changed = false;
        if self.hovered_embedded != embedded.map(|(id, _, _)| id) {
            if let Some(previous) = self.hovered_embedded.take()
                && let Some(child) = self.embedded_views.get_mut(&previous)
            {
                boundary_changed = child.view.handle_mouse_leave();
                child.dirty |= boundary_changed;
            }
        }
        if let Some((id, local_x, local_y)) = embedded {
            if self.hovered_embedded != Some(id) {
                boundary_changed |= self.handle_mouse_leave();
            }
            self.pointer_position = (x, y);
            self.hovered_embedded = Some(id);
            let child = self.embedded_views.get_mut(&id).unwrap();
            let changed = child.view.handle_mouse_move(local_x, local_y);
            child.dirty |= changed;
            if changed || boundary_changed {
                self.request_visible_input_presentation();
            }
            return changed || boundary_changed;
        }
        let width = self.width;
        let height = self.height;
        let effective_svg_classes = self.hover_has_effective_svg_classes();
        let (mut redraw, needs_style) = {
            let Some(mut doc) = self.active_doc_mut() else {
                return false;
            };
            let old_scroll = (doc.scroll_x, doc.scroll_y);
            let inner_drag = doc.scrollbar_drag.as_ref().is_some_and(|drag| {
                !matches!(drag.kind, crate::types::ScrollbarDragKind::Viewport
                    | crate::types::ScrollbarDragKind::ViewportHorizontal)
            });
            if doc.process_scrollbar_event(HtmlEventType::MouseMove, x, y, width, height) {
                let scrolled = inner_drag || (doc.scroll_x - old_scroll.0).abs() >= 0.5
                    || (doc.scroll_y - old_scroll.1).abs() >= 0.5;
                drop(doc);
                if inner_drag {
                    self.renderer.invalidate_scroll_display_list();
                }
                if scrolled {
                    crate::profile::mark_scroll_input();
                    self.scroll_priority_frame = true;
                }
                self.queue_interaction_layout();
                self.invalidate_backing();
                self.wake();
                return true;
            }
            let doc_pt = (x + doc.scroll_x, y + doc.scroll_y);
            let shared_hit = (share_cursor && Self::pointer_cursor_shareable(&doc))
                .then(|| doc.pointer_hit(doc_pt, 0));
            // Keep the raw sample separate from the event's normalized target.
            // Same-element motion cannot dispatch ancestor SVG enter/leave.
            let same_element = shared_hit.flatten().is_some_and(|id| {
                id == doc.hovered_box && Document::indexed_box_by_id(&doc.root, &doc.node_index, id).is_some_and(|node|
                    node.is_element() && node.svg_document.is_none() && node.svg_tree_path.is_none())
            });
            let stamp = (doc.layout_generation, doc.scroll_x.to_bits(), doc.scroll_y.to_bits());
            let redraw = match shared_hit.map(|hit| hit.unwrap_or(0)).or_else(||
                sampled_hit.filter(|_| !boundary_changed && private_pointer_sample)) {
                Some(hit) => doc.process_pointer_motion_with_hit(doc_pt, Some(hit)),
                None => doc.process_pointer_motion(doc_pt),
            };
            let needs_style = doc.hover_changed
                && (effective_svg_classes || crate::css::hover_change_requires_style(
                    &doc.root,
                    &doc.stylesheet,
                    doc.prev_hovered_box,
                    doc.hovered_box,
                    &doc.hover_sensitive_nodes,
                ));
            if !needs_style && doc.hover_changed {
                doc.hover_changed = false;
                doc.prev_hovered_box = doc.hovered_box;
            }
            // This is an event-local proof under the exclusive owned-document
            // borrow, not a generation cache. No callback/job drain occurs here.
            if same_element && !redraw && !needs_style && Self::pointer_cursor_shareable(&doc)
                && stamp == (doc.layout_generation, doc.scroll_x.to_bits(), doc.scroll_y.to_bits())
                && let Some(output) = cursor.as_deref_mut()
            {
                let _profile = crate::profile::span(crate::profile::Phase::InputCursor);
                let hit = shared_hit.flatten();
                output.keyword = Some(Self::cursor_for_sample(&doc, hit, x, y));
                output.image = output.image_dpr.and_then(|dpr| Self::cursor_image_for_sample(&doc, hit, x, y, dpr));
            }
            (redraw, needs_style)
        };
        let mut selection_changed = false;
        if let Some((id, anchor)) = self.native_selection_drag
            && let Some((mut doc, renderer)) = self.document_and_renderer_current_trusted_mut()
            && doc.focused_box == id
        {
            selection_changed = renderer.place_native_control_caret(&mut doc, (x, y), Some(anchor));
            redraw |= selection_changed;
        }
        if selection_changed || needs_style || redraw || boundary_changed {
            self.request_visible_input_presentation();
        }
        if needs_style || redraw {
            self.queue_interaction_layout();
            self.invalidate_backing();
            self.wake();
        }
        redraw || needs_style || boundary_changed
    }

    pub fn handle_mouse_leave(&mut self) -> bool {
        self.pointer_position = (-1.0, -1.0);
        if self.stream_content_uncommitted() {
            return false;
        }
        let mut changed = false;
        if let Some(id) = self.hovered_embedded.take()
            && let Some(child) = self.embedded_views.get_mut(&id)
        {
            let left = child.view.handle_mouse_leave();
            child.dirty |= left;
            changed |= left;
        }
        let effective_svg_classes = self.hover_has_effective_svg_classes();
        if let Some(mut doc) = self.active_doc_mut() {
            changed |= doc.leave_pointer();
            if doc.hover_changed
                && !effective_svg_classes
                && !crate::css::hover_change_requires_style(
                    &doc.root,
                    &doc.stylesheet,
                    doc.prev_hovered_box,
                    doc.hovered_box,
                    &doc.hover_sensitive_nodes,
                )
            {
                doc.hover_changed = false;
                doc.prev_hovered_box = 0;
            }
        }
        if changed {
            self.request_visible_input_presentation();
            self.queue_interaction_layout();
            self.invalidate_backing();
            self.wake();
        }
        changed
    }

    pub fn handle_mouse_button(&mut self, kind: HtmlEventType, x: f32, y: f32, button: u8) -> bool {
        self.handle_mouse_button_with_modifiers(kind, x, y, button, false, false, false, false)
    }

    /// Take the default menu request after page listeners have had a chance to cancel it.
    /// No native menu or inspector is opened by BrowserView itself.
    pub fn take_context_menu_request(&mut self) -> Option<ContextMenuRequest> {
        self.context_menu_request.take()
    }

    pub fn handle_mouse_button_with_modifiers(
        &mut self,
        kind: HtmlEventType,
        x: f32,
        y: f32,
        button: u8,
        ctrl: bool,
        shift: bool,
        alt: bool,
        meta: bool,
    ) -> bool {
        self.context_menu_request = None;
        let client_point = (x, y);
        let (x, y) = self.visual_zoom.point((x, y));
        self.pointer_position = (x, y);
        if self.stream_content_uncommitted() {
            return false;
        }
        if let Some((id, local_x, local_y)) = self.embedded_at(x, y) {
            self.focused_embedded = Some(id);
            let child = self.embedded_views.get_mut(&id).unwrap();
            let changed = child.view.handle_mouse_button_with_modifiers(
                kind, local_x, local_y, button, ctrl, shift, alt, meta,
            );
            child.dirty |= changed;
            self.context_menu_request = child.view.take_context_menu_request().map(|_| ContextMenuRequest {
                target: id, x: client_point.0, y: client_point.1,
            });
            if changed { self.request_visible_input_presentation(); }
            return changed;
        }
        self.focused_embedded = None;
        let width = self.width;
        let height = self.height;
        let drag_anchor = self.native_selection_drag;
        let Some(mut doc) = self.active_doc_mut() else {
            return false;
        };
        let old_scroll = (doc.scroll_x, doc.scroll_y);
        let selection_release = matches!(kind, HtmlEventType::MouseUp)
            && doc.editor.mouse_down
            && doc.editor.has_selection();
        let selection_anchor = drag_anchor.or_else(|| {
            shift
                .then(|| {
                    doc.get_node(doc.focused_box)
                        .map(|node| (doc.focused_box, node.input_sel_anchor))
                })
                .flatten()
        });
        let inner_drag = doc
            .scrollbar_drag
            .as_ref()
            .is_some_and(|drag| !matches!(drag.kind, crate::types::ScrollbarDragKind::Viewport
                    | crate::types::ScrollbarDragKind::ViewportHorizontal));
        if button == 0 && doc.process_scrollbar_event(kind, x, y, width, height) {
            let inner_drag = inner_drag
                || doc.scrollbar_drag.as_ref().is_some_and(|drag| {
                    !matches!(drag.kind, crate::types::ScrollbarDragKind::Viewport
                    | crate::types::ScrollbarDragKind::ViewportHorizontal)
                });
            let scrolled = inner_drag || (doc.scroll_x - old_scroll.0).abs() >= 0.5
                || (doc.scroll_y - old_scroll.1).abs() >= 0.5;
            drop(doc);
            if inner_drag {
                self.renderer.invalidate_scroll_display_list();
            }
            if scrolled {
                crate::profile::mark_scroll_input();
                self.scroll_priority_frame = true;
            }
            self.queue_interaction_layout();
            self.invalidate_backing();
            self.wake();
            return true;
        }
        let doc_pt = (x + doc.scroll_x, y + doc.scroll_y);
        let popup_input = doc.open_select != 0 || doc.open_picker != 0;
        let captured_up = if kind == HtmlEventType::MouseUp && !popup_input {
            doc.begin_captured_pointer_up(doc_pt, button, ctrl, shift, alt, meta)
        } else {
            None
        };
        let mut changed = if let Some(pointer_changed) = captured_up {
            pointer_changed | doc.complete_captured_pointer_up(ctrl, shift, alt, meta)
        } else {
            let mut changed =
                doc.process_mouse_event_with_modifiers(kind, doc_pt, button, ctrl, shift, alt, meta);
            let pointer_kind = match kind {
                HtmlEventType::MouseDown => Some(HtmlEventType::PointerDown),
                HtmlEventType::MouseUp => Some(HtmlEventType::PointerUp),
                _ => None,
            };
            if let Some(pointer_kind) = pointer_kind
                && !popup_input
            {
                changed |= doc.process_mouse_event_with_modifiers(
                    pointer_kind, doc_pt, button, ctrl, shift, alt, meta,
                );
            }
            changed
        };
        let context_menu = if !popup_input && button == 2 && matches!(kind, HtmlEventType::MouseUp) {
            let (redraw, event) = doc.process_context_menu(doc_pt, ctrl, shift, alt, meta);
            changed |= redraw;
            (!event.default_prevented && event.target != 0).then_some(ContextMenuRequest {
                target: event.target, x: client_point.0, y: client_point.1,
            })
        } else { None };
        let activation = if matches!(kind, HtmlEventType::MouseUp) {
            doc.pointer_activation_target.take()
        } else {
            None
        };
        drop(doc);
        self.context_menu_request = context_menu;
        let mut next_drag = None;
        if !popup_input
            && button == 0
            && matches!(kind, HtmlEventType::MouseDown | HtmlEventType::MouseUp)
            && let Some((mut doc, renderer)) = self.document_and_renderer_current_trusted_mut()
        {
            let anchor = selection_anchor
                .filter(|(id, _)| *id == doc.focused_box)
                .map(|(_, anchor)| anchor);
            let placed = renderer.place_native_control_caret(&mut doc, (x, y), anchor);
            changed |= placed;
            next_drag = placed.then(|| {
                let id = doc.focused_box;
                (id, doc.get_node(id).unwrap().input_sel_anchor)
            });
        }
        if button == 0 && matches!(kind, HtmlEventType::MouseDown) {
            self.native_selection_drag = next_drag;
        }
        if button == 0 && matches!(kind, HtmlEventType::MouseUp) {
            self.native_selection_drag = None;
        }
        if button == 0
            && !popup_input
            && !selection_release
            && matches!(kind, HtmlEventType::MouseUp)
            && activation.is_some()
        {
            self.handle_activation_target(activation.unwrap(), Some((x, y)));
        }
        if changed {
            self.request_visible_input_presentation();
            self.queue_interaction_layout();
            self.invalidate_backing();
            self.wake();
        }
        changed
    }

    pub fn handle_wheel(&mut self, dx: f32, dy: f32) -> bool {
        let dx = dx / self.visual_zoom();
        let dy = dy / self.visual_zoom();
        let mut visual = self.visual_zoom;
        let viewport = (self.width, self.height);
        let physical_pointer = self.visual_pointer_position();
        let _profile = crate::profile::span(crate::profile::Phase::InputWheel);
        if self.stream_content_uncommitted() {
            return false;
        }
        let pointer = self.pointer_position;
        let now = Instant::now();
        // One hit per transaction: the latched target also routes the wheel
        // into an embedded view.
        let previous = self.wheel_transaction.take();
        let target = {
            let Some(doc) = self.active_doc() else {
                return false;
            };
            match previous {
                Some(transaction) if transaction.client == pointer && now < transaction.expires
                    && transaction.target.is_none_or(|id| doc.get_node(id).is_some()) => transaction.target,
                _ => doc.pointer_hit((pointer.0 + doc.scroll_x, pointer.1 + doc.scroll_y), 0),
            }
        };
        let transaction = WheelTransaction {
            target, client: pointer,
            expires: now + WHEEL_TRANSACTION_TIMEOUT,
        };
        self.wheel_transaction = Some(transaction);
        if let Some((id, _, _)) = target.and_then(|id| self.embedded_at_target(pointer.0, pointer.1, id)) {
            let child = self.embedded_views.get_mut(&id).unwrap();
            if child.view.handle_wheel(dx, dy) {
                child.dirty = true;
                return true;
            }
        }
        let Some(mut doc) = self.active_doc_mut() else {
            return false;
        };
        let doc_point = (pointer.0 + doc.scroll_x, pointer.1 + doc.scroll_y);
        let mut wheel = crate::dom::HtmlEvent::new(HtmlEventType::Wheel);
        wheel.client_pos = pointer;
        wheel.doc_pos = doc_point;
        wheel.delta_x = dx;
        wheel.delta_y = dy;
        wheel.target = target.unwrap_or(0);
        let popup_wheel = doc
            .select_popup()
            .is_some_and(|popup| popup.contains(doc_point));
        let (mut changed, wheel) = if popup_wheel {
            (false, wheel)
        } else {
            doc.dispatch_input_event(wheel)
        };
        let previous_offset = visual.offset;
        let panned = visual.is_active() && !wheel.default_prevented && !popup_wheel
            && visual.pan((dx * visual.scale(), dy * visual.scale()), viewport);
        let remaining_x = dx - (visual.offset.0 - previous_offset.0);
        let remaining_y = dy - (visual.offset.1 - previous_offset.1);
        let old = (doc.scroll_x, doc.scroll_y);
        let scrolled = !wheel.default_prevented
            && (remaining_x != 0.0 || remaining_y != 0.0)
            && doc.process_wheel_event_for_target(doc_point, -remaining_x, -remaining_y, target);
        let inner_scroll = !popup_wheel && scrolled && (doc.scroll_x, doc.scroll_y) == old;
        drop(doc);
        if panned {
            self.visual_zoom = visual;
            self.visual_zoom_redraw = true;
            self.handle_mouse_move(physical_pointer.0, physical_pointer.1);
            self.wake();
            changed = true;
        }
        if scrolled {
            crate::profile::mark_scroll_input();
            self.scroll_priority_frame = true;
            self.wake();
            changed = true;
        }
        if inner_scroll {
            // Inner scroll offsets are recorded in paint commands, unlike the
            // viewport offset. Re-record, retaining unchanged paint segments.
            self.renderer.invalidate_scroll_display_list();
        }
        if changed {
            if self
                .active_doc()
                .is_some_and(|doc| doc.style_dirty || doc.has_dirty_layout())
            {
                self.stream_needs_layout = true;
            }
            self.invalidate_backing();
        } else {
            return false;
        }
        true
    }

    pub fn scroll_by(&mut self, dx: f32, dy: f32) -> bool {
        self.handle_wheel(dx, dy)
    }

    pub fn scroll_to(&mut self, x: f32, y: f32) -> bool {
        let height = self.height;
        let Some(mut doc) = self.active_doc_mut() else {
            return false;
        };
        let max_y = (doc.cached_scroll_height() - height).max(0.0);
        crate::types::abort_smooth_scroll_for(&mut doc.smooth_scrolls, 0);
        let old = (doc.scroll_x, doc.scroll_y);
        doc.scroll_x = doc.clamp_viewport_x_to_origin(x);
        doc.scroll_y = y.clamp(0.0, max_y);
        let changed = (doc.scroll_y - old.1).abs() >= 0.5 || (doc.scroll_x - old.0).abs() >= 0.5;
        if changed {
            doc.queue_completed_scroll(0);
        }
        drop(doc);
        if changed {
            crate::profile::mark_scroll_input();
            self.scroll_priority_frame = true;
            self.wake();
            true
        } else {
            false
        }
    }

    pub fn scroll_y(&self) -> f32 {
        self.active_doc().map(|doc| doc.scroll_y).unwrap_or(0.0)
    }

    /// CSSOM View window.scrollTo(options). Unlike the direct host scrollbar
    /// positioning API, Auto consults the document's computed scroll behavior.
    pub fn scroll_to_with_options(&mut self, options: crate::dom::api::ScrollToOptions) -> bool {
        self.programmatic_scroll(options, false)
    }

    /// CSSOM View window.scrollBy(options), independent of pointer wheel routing.
    pub fn scroll_by_with_options(&mut self, options: crate::dom::api::ScrollToOptions) -> bool {
        self.programmatic_scroll(options, true)
    }

    pub fn scroll_element_to_with_options(
        &mut self,
        id: u32,
        options: crate::dom::api::ScrollToOptions,
    ) -> bool {
        self.programmatic_element_scroll(id, options, false)
    }

    pub fn scroll_element_by_with_options(
        &mut self,
        id: u32,
        options: crate::dom::api::ScrollToOptions,
    ) -> bool {
        self.programmatic_element_scroll(id, options, true)
    }

    fn programmatic_element_scroll(
        &mut self,
        id: u32,
        options: crate::dom::api::ScrollToOptions,
        relative: bool,
    ) -> bool {
        let Some(mut doc) = self.active_doc_mut() else {
            return false;
        };
        let before = (doc.element_scroll_left(id), doc.element_scroll_top(id));
        let viewport_owner = doc.cssom_viewport_scroll_owner(id);
        let scroll_owner = if viewport_owner { 0 } else { id };
        let pending = doc
            .smooth_scrolls
            .iter()
            .any(|scroll| scroll.element_id == scroll_owner);
        if relative {
            doc.element_scroll_by_with_options(id, options);
        } else {
            doc.element_scroll_to_with_options(id, options);
        }
        let moved = before != (doc.element_scroll_left(id), doc.element_scroll_top(id));
        let scheduled = doc
            .smooth_scrolls
            .iter()
            .any(|scroll| scroll.element_id == scroll_owner);
        drop(doc);
        if moved {
            if viewport_owner {
                self.scroll_priority_frame = true;
                crate::profile::mark_scroll_input();
            } else {
                self.renderer.invalidate_scroll_display_list();
            }
            self.invalidate_backing();
        }
        if moved || scheduled || pending {
            self.wake();
        }
        moved || scheduled || pending
    }

    fn programmatic_scroll(
        &mut self,
        options: crate::dom::api::ScrollToOptions,
        relative: bool,
    ) -> bool {
        let (width, height) = (self.width, self.height);
        let Some(mut doc) = self.active_doc_mut() else {
            return false;
        };
        let before = (doc.scroll_x, doc.scroll_y);
        let pending = doc
            .smooth_scrolls
            .iter()
            .any(|scroll| scroll.element_id == 0);
        let changed = if relative {
            doc.viewport_scroll_by_with_options(options, width, height)
        } else {
            doc.viewport_scroll_to_with_options(options, width, height)
        };
        let moved = before != (doc.scroll_x, doc.scroll_y);
        drop(doc);
        if moved {
            self.invalidate_backing();
            self.scroll_priority_frame = true;
            crate::profile::mark_scroll_input();
        }
        if changed || pending {
            self.wake();
        }
        changed || pending
    }

    pub fn handle_key(
        &mut self,
        event_type: HtmlEventType,
        key_code: u32,
        ch: Option<char>,
        ctrl: bool,
        shift: bool,
        alt: bool,
        meta: bool,
    ) -> bool {
        self.handle_key_payload(event_type, key_code, ch, ctrl, shift, alt, meta, None)
    }

    pub fn handle_keyboard_event(&mut self, event: crate::dom::events::DomEvent) -> bool {
        let kind = match event.event_type.as_str() {
            "keydown" => HtmlEventType::KeyDown,
            "keyup" => HtmlEventType::KeyUp,
            "keypress" => HtmlEventType::KeyPress,
            _ => return false,
        };
        self.handle_key_payload(kind, event.key_code, event.char_code,
            event.ctrl_key, event.shift_key, event.alt_key, event.meta_key, Some(event))
    }

    fn handle_key_payload(&mut self, event_type: HtmlEventType, key_code: u32,
        ch: Option<char>, ctrl: bool, shift: bool, alt: bool, meta: bool,
        payload: Option<crate::dom::events::DomEvent>) -> bool {
        if self.stream_content_uncommitted() {
            return false;
        }
        if let Some(child) = self
            .focused_embedded
            .and_then(|id| self.embedded_views.get_mut(&id))
        {
            let changed = child
                .view
                .handle_key_payload(event_type, key_code, ch, ctrl, shift, alt, meta, payload);
            child.dirty |= changed;
            if changed { self.request_visible_input_presentation(); }
            return changed;
        }
        let Some((handled, evt)) = self.active_doc_mut().map(|mut doc| {
            if let Some(payload) = payload {
                doc.dispatch_keyboard_event(payload).expect("keyboard event type checked")
            } else {
                doc.dispatch_keyboard_input(event_type, key_code, ch, ctrl, shift, alt, meta)
            }
        }) else {
            return false;
        };
        if !evt.default_prevented && matches!(event_type, HtmlEventType::KeyDown) {
            if key_code == 27 && self.active_doc_mut().is_some_and(|mut doc| doc.dismiss_validation_report()) {
                self.request_visible_input_presentation();
                self.wake();
                return true;
            }
            if key_code == 9 {
                let moved = self.active_doc_mut().is_some_and(|mut doc| {
                    doc.open_picker = 0;
                    doc.picker_calendar = None;
                    doc.picker_time = None;
                    if shift {
                        doc.focus_prev()
                    } else {
                        doc.focus_next()
                    }
                });
                if moved || handled {
                    self.request_visible_input_presentation();
                    self.queue_interaction_layout();
                    self.invalidate_backing();
                    self.wake();
                }
                return moved || handled;
            }
            if key_code == 13 && self.submit_focused_text_control() {
                self.request_visible_input_presentation();
                return true;
            }
        }
        let changed =
            self.document_and_renderer_current_trusted_mut()
                .is_some_and(|(mut doc, renderer)| {
                    if !matches!(key_code, 38 | 40) {
                        renderer.reset_native_vertical_goal();
                    }
                    let initial = crate::ComputedStyle::INITIAL_FONT_SIZE_PX;
                    let root_font = doc.root.style.font_size_px(initial, initial);
                    doc.process_keyboard_defaults_with_native_navigation(
                        evt,
                        handled,
                        &mut |node, key, extend| {
                            renderer.move_native_control_vertically(node, root_font, key, extend)
                        },
                    )
                });
        let activation = self
            .active_doc_mut()
            .and_then(|mut doc| doc.keyboard_activation_target.take());
        if let Some(target) = activation {
            self.handle_activation_target(target, None);
        }
        if changed {
            let control_damage = self.active_doc().and_then(|doc| {
                if doc.style_dirty || doc.has_dirty_layout() {
                    return None;
                }
                doc.get_node(doc.focused_box)
                    .filter(|node| crate::types::is_text_input(node))
                    .map(|node| (node.node_id, node.layout.border_rect))
            });
            if let Some((node_id, rect)) = control_damage {
                self.renderer.invalidate_native_control(node_id, rect);
            }
            self.request_visible_input_presentation();
            self.queue_interaction_layout();
            self.native_caret_reveal_pending = true;
            self.invalidate_backing();
            self.wake();
        }
        changed
    }

    pub fn cursor_at(&self, x: f32, y: f32) -> CSSCursor {
        self.cursor_and_image_at(x, y, None).0
    }

    /// The cursor keyword under (`x`, `y`) and, when `image_dpr` is given,
    /// the cursor image that replaces it (`cursor_image_for_sample`), from
    /// one hit test.
    pub fn cursor_and_image_at(&self, x: f32, y: f32, image_dpr: Option<f32>) -> (CSSCursor, Option<CursorImage>) {
        let _profile = crate::profile::span(crate::profile::Phase::InputCursor);
        if self.stream_content_uncommitted() {
            return (CSSCursor::Auto, None);
        }
        if let Some(doc) = self.active_doc() {
            let target = doc.pointer_hit((x + doc.scroll_x, y + doc.scroll_y), 0);
            if x.is_finite() && y.is_finite() && x >= 0.0 && y >= 0.0
                && let Some((id, local_x, local_y)) = target.and_then(|target|
                    self.embedded_at_target_in_document(&doc, x, y, target))
            {
                drop(doc);
                return self.embedded_views[&id].view.cursor_and_image_at(local_x, local_y, image_dpr);
            }
            let image = image_dpr.and_then(|dpr| Self::cursor_image_for_sample(&doc, target, x, y, dpr));
            return (Self::cursor_for_sample(&doc, target, x, y), image);
        }
        (CSSCursor::Auto, None)
    }

    /// css-ui-4 §6.1: the first loadable `cursor` image of the hit `target`
    /// for `device_pixel_ratio`, or `None` to use the keyword (the list's
    /// fallback, also used while a resize grip is active). `image-set()`
    /// picks its option by the device pixel ratio (css-images-4 §4.2) and the
    /// hotspot is in the bitmap's pixels
    /// (`CursorImageCandidate::hotspot_in_pixels`). Data URLs and local
    /// files decode here; remote images are read from the decoded-image
    /// cache, which `push_cursor_images` warms. Elements with a keyword
    /// cursor pay one rare-field test.
    fn cursor_image_for_sample(doc: &Document, target: Option<u32>, x: f32, y: f32,
        device_pixel_ratio: f32) -> Option<CursorImage> {
        let node = doc.get_box_by_id(target?)?;
        let images = node.style.rare().cursor_images.as_deref()?;
        if doc.resize_drag.is_some() || doc.resize_grip_for_target(target?, x, y).is_some() {
            return None;
        }
        crate::css::property_defs::cursor_image_candidates(images, device_pixel_ratio).into_iter()
            .find_map(|candidate| {
                let (rgba, width, height) = crate::images::load_paint_image_cached(&candidate.url, &doc.base_url)
                    .filter(|(_, width, height)| *width > 0 && *height > 0)?;
                let hotspot = candidate.hotspot_in_pixels(width, height);
                Some(CursorImage { rgba, width, height, hotspot, resolution: candidate.resolution })
            })
    }

    fn cursor_for_sample(doc: &Document, target: Option<u32>, x: f32, y: f32) -> CSSCursor {
        let resize_axes = doc
            .resize_drag
            .as_ref()
            .map(|drag| (drag.axes, drag.from_left))
            .or_else(|| target.and_then(|target| doc.resize_grip_for_target(target, x, y))
                .map(|drag| (drag.axes, drag.from_left)));
        if let Some((axes, from_left)) = resize_axes {
            return match axes {
                (true, true) if from_left => CSSCursor::SWResize,
                (true, true) => CSSCursor::SEResize,
                (true, false) if from_left => CSSCursor::WResize,
                (true, false) => CSSCursor::EResize,
                (false, true) => CSSCursor::SResize,
                (false, false) => CSSCursor::Auto,
            };
        }
        target.and_then(|target| doc.get_box_by_id(target))
            .map(|node| node.style.text.cursor).unwrap_or(CSSCursor::Auto)
    }

    fn handle_activation_target(&mut self, target_id: u32, point: Option<(f32, f32)>) {
        let view_url = self.url.clone();
        let download_origin = self.effective_origin_url().to_string();
        let downloads_blocked = self.embedded_sandbox.downloads || self.embedded_sandbox.opaque_origin;
        let pending_navigate = self.pending_navigate.clone();
        let Some(mut doc) = self.active_doc_mut() else {
            return;
        };
        let current_url = if doc.base_url.is_empty() {
            view_url.clone()
        } else {
            doc.base_url.clone()
        };
        let mut ancestor = target_id;
        let mut href = None;
        let mut link_target = None;
        let mut download_name = None;
        while ancestor != 0 {
            let Some(node) = doc.get_node(ancestor) else {
                break;
            };
            if matches!(node.tag.as_str(), "a" | "area") {
                href = node.attributes.get("href").cloned();
                link_target = node.attributes.get("target").cloned();
                download_name = node.attributes.get("download").cloned();
                break;
            }
            ancestor = doc.parent_node(ancestor);
        }
        if let Some(href) = href {
            let resolved = resolve_browser_target(&href, &current_url, &view_url);
            if let Some(name) = download_name {
                if downloads_blocked { return; }
                if download_same_origin(&resolved, &download_origin) {
                    drop(doc);
                    if self.pending_downloads.len() < 32 {
                        self.pending_downloads.push_back((resolved, (!name.is_empty()).then_some(name)));
                        self.wake();
                    }
                    return;
                }
            }
            if link_target.is_none() {
                Document::walk_all(&doc.root, &mut |node| {
                    if link_target.is_none() && node.tag == "base" {
                        link_target = node.attributes.get("target").cloned();
                    }
                });
            }
            doc.visited_urls.insert(href.clone());
            drop(doc);
            self.navigate_link_target(
                resolved,
                link_target.unwrap_or_default(),
            );
            return;
        }
        {
            let control_id = find_form_parent_id(&doc.root, target_id);
            if doc.is_actually_disabled(control_id) || doc.is_inert(control_id) {
                return;
            }
            let Some(node) = doc.get_box_by_id(control_id) else {
                return;
            };
            if matches!(node.tag.as_str(), "button" | "input") {
                let input_type = node
                    .attributes
                    .get("type")
                    .map(|s| s.trim().to_ascii_lowercase())
                    .unwrap_or_else(|| {
                        if node.tag == "button" {
                            "submit".to_string()
                        } else {
                            "text".to_string()
                        }
                    });
                let is_submit = if node.tag == "button" {
                    !matches!(input_type.as_str(), "button" | "reset")
                } else {
                    matches!(input_type.as_str(), "submit" | "image")
                };
                if input_type == "reset" { doc.dismiss_validation_report(); }
                if is_submit {
                    let Some(form_id) = form_owner_id(&doc.root, control_id) else {
                        return;
                    };
                    if !doc.validate_user_form_submission(form_id, control_id) {
                        *pending_navigate.lock().unwrap() = None;
                        drop(doc);
                        self.queue_interaction_layout();
                        self.native_caret_reveal_pending = true;
                        self.wake();
                        return;
                    }
                    let mut submit_event = crate::dom::events::DomEvent::new("submit", form_id);
                    doc.dispatch_dom_event(&mut submit_event);
                    if submit_event.default_prevented() {
                        *pending_navigate.lock().unwrap() = None;
                        return;
                    }
                    let action = find_parent_form_action(&doc.root, control_id);
                    let method = submitter_form_method(&doc.root, control_id);
                    let target_name = form_navigation_target(&doc, form_id, control_id);
                    if method == "dialog" {
                        doc.submit_dialog_form(form_id, control_id);
                        return;
                    }
                    let target = if action.is_empty() {
                        current_url.clone()
                    } else {
                        resolve_browser_target(&action, &current_url, &view_url)
                    };
                    let rect = doc.get_box_by_id(control_id).unwrap().layout.content_rect;
                    let image_coordinates = point
                        .map(|(x, y)| {
                            (
                                (x + doc.scroll_x - rect.x).max(0.0).floor() as u32,
                                (y + doc.scroll_y - rect.y).max(0.0).floor() as u32,
                            )
                        })
                        .unwrap_or((0, 0));
                    let data = collect_form_data_with_submitter(
                        &doc.root,
                        form_id,
                        Some(FormSubmitter {
                            node_id: control_id,
                            image_coordinates,
                        }),
                    );
                    *pending_navigate.lock().unwrap() = None;
                    drop(doc);
                    self.navigate_form_submission_to(target, &method, data, target_name);
                }
            }
        }
    }

    /// Download activation is separate from history/navigation and frame ownership.
    pub fn take_download_request(&mut self) -> Option<(String, Option<String>)> {
        if let Some(request) = self.pending_downloads.pop_front() { return Some(request); }
        self.embedded_views.values_mut().find_map(|child| child.view.take_download_request())
    }

    fn submit_focused_text_control(&mut self) -> bool {
        let view_url = self.url.clone();
        let pending_navigate = self.pending_navigate.clone();
        let submit = {
            let Some(mut doc) = self.active_doc_mut() else {
                return false;
            };
            let focused = doc.focused_box;
            if doc.open_picker != 0 || doc.open_select != 0 {
                return false;
            }
            if focused == 0 {
                return false;
            }
            let Some(node) = doc.get_box_by_id(focused) else {
                return false;
            };
            if node.tag != "input" {
                return false;
            }
            if doc.is_actually_disabled(focused) || doc.is_inert(focused) {
                return false;
            }
            let input_type = doc.input_type(focused);
            if !matches!(
                input_type.as_str(),
                "text"
                    | "password"
                    | "email"
                    | "search"
                    | "url"
                    | "tel"
                    | "number"
                    | "date"
                    | "month"
                    | "week"
                    | "time"
                    | "datetime-local"
            ) {
                return false;
            }
            let Some(form_id) = doc.form_owner(focused) else {
                return false;
            };
            let Some(target) = doc.implicit_submission_target(form_id) else {
                return true;
            };
            let submitter = (target != form_id).then_some(target);
            if let Some(submitter) = submitter {
                let mut click = crate::dom::events::DomEvent::new("click", submitter);
                click.is_trusted = true;
                doc.dispatch_dom_event(&mut click);
                if click.default_prevented()
                    || doc.is_actually_disabled(submitter)
                    || doc.is_inert(submitter)
                    || doc.form_owner(submitter) != Some(form_id)
                {
                    *pending_navigate.lock().unwrap() = None;
                    return true;
                }
            }
            if !doc.validate_user_form_submission(form_id, submitter.unwrap_or(0)) {
                *pending_navigate.lock().unwrap() = None;
                drop(doc);
                self.queue_interaction_layout();
                self.native_caret_reveal_pending = true;
                self.wake();
                return true;
            }
            let mut submit_event = crate::dom::events::DomEvent::new("submit", form_id);
            doc.dispatch_dom_event(&mut submit_event);
            if submit_event.default_prevented() {
                *pending_navigate.lock().unwrap() = None;
                return true;
            }
            let action = find_parent_form_action(&doc.root, target);
            let method = submitter_form_method(&doc.root, target);
            let target_name = form_navigation_target(&doc, form_id, submitter.unwrap_or(0));
            if method == "dialog" {
                doc.submit_dialog_form(form_id, target);
                return true;
            }
            let data = collect_form_data_with_submitter(
                &doc.root,
                form_id,
                submitter.map(|node_id| FormSubmitter {
                    node_id,
                    image_coordinates: (0, 0),
                }),
            );
            let target = if action.is_empty() {
                view_url.clone()
            } else {
                let base_url = if doc.base_url.is_empty() {
                    view_url.as_str()
                } else {
                    doc.base_url.as_str()
                };
                resolve_browser_target(&action, base_url, &view_url)
            };
            (target, method, data, target_name)
        };
        *self.pending_navigate.lock().unwrap() = None;
        let (target, method, data, target_name) = submit;
        self.navigate_form_submission_to(target, &method, data, target_name);
        true
    }

    fn invalidate_backing(&mut self) {
        self.checkpoint_paint = None;
        self.completed_viewport_paint = None;
    }
}

fn download_same_origin(target: &str, origin: &str) -> bool {
    let (Ok(target), Ok(origin)) = (reqwest::Url::parse(target), reqwest::Url::parse(origin)) else { return false; };
    match (target.scheme(), origin.scheme()) {
        ("file", "file") => true,
        ("http" | "https", "http" | "https") => target.origin() == origin.origin(),
        _ => false,
    }
}

fn form_navigation_target(doc: &Document, form_id: u32, submitter: u32) -> String {
    let explicit = doc
        .get_node(submitter)
        .and_then(|node| node.attributes.get("formtarget"))
        .or_else(|| {
            doc.get_node(form_id)
                .and_then(|node| node.attributes.get("target"))
        });
    if let Some(target) = explicit {
        return target.clone();
    }
    let mut target = None;
    Document::walk_all(&doc.root, &mut |node| {
        if target.is_none() && node.tag == "base" {
            target = node.attributes.get("target").cloned();
        }
    });
    target.unwrap_or_default()
}

pub(crate) fn ensure_cookie_jar(options: &mut PageLoadOptions) {
    if options.cookie_jar.is_none() {
        options.cookie_jar = Some(Arc::new(Mutex::new(crate::loading::CookieJar::default())));
    }
}

use crate::frame::streamed_tree_can_paint;

fn resolve_browser_target(raw: &str, document_base_url: &str, view_url: &str) -> String {
    let base = if document_base_url.is_empty() {
        view_url
    } else {
        document_base_url
    };
    let base_url = crate::dom::url::parse(base, None);
    crate::dom::url::parse(raw, base_url.as_ref())
        .map(|url| url.href())
        .unwrap_or_else(|| resolve_url(raw, base))
}

fn fill_placeholder(target: &mut Pixmap, x: i32, y: i32, w: u32, h: u32) {
    let mut paint = tiny_skia::Paint::default();
    paint.set_color(tiny_skia::Color::from_rgba8(26, 26, 29, 255));
    if let Some(rect) = tiny_skia::Rect::from_xywh(x as f32, y as f32, w as f32, h as f32) {
        target.fill_rect(rect, &paint, Transform::identity(), None);
    }
}

fn fill_stream_canvas(
    target: &mut Pixmap, x: i32, y: i32, w: u32, h: u32,
    color: crate::Color, embedded: bool,
) {
    let Some(rect) = tiny_skia::Rect::from_xywh(x as f32, y as f32, w as f32, h as f32) else {
        return;
    };
    let mut paint = tiny_skia::Paint::default();
    // Match the renderer's white top-level and transparent embedded canvas bases.
    paint.set_color(if embedded { tiny_skia::Color::TRANSPARENT } else { tiny_skia::Color::WHITE });
    paint.blend_mode = tiny_skia::BlendMode::Source;
    target.fill_rect(rect, &paint, Transform::identity(), None);
    paint.set_color(color.to_tiny_skia());
    paint.blend_mode = tiny_skia::BlendMode::SourceOver;
    target.fill_rect(rect, &paint, Transform::identity(), None);
}

fn blit_viewport_from_backing(
    backing: &Pixmap,
    target: &mut Pixmap,
    dst_x: i32,
    dst_y: i32,
    src_y: u32,
    width: u32,
    height: u32,
) {
    // Clip the source offset before restricting the destination width.
    let max_w = width.min(backing.width());
    if max_w == 0 || height == 0 || src_y >= backing.height() {
        return;
    }
    let backing_stride = backing.width() as usize * 4;
    let target_stride = target.width() as usize * 4;
    let copy_rows = height.min(backing.height().saturating_sub(src_y));
    let src_x_skip = if dst_x < 0 { (-dst_x) as u32 } else { 0 };
    let dst_x = dst_x.max(0) as u32;
    let dst_y_skip = if dst_y < 0 { (-dst_y) as u32 } else { 0 };
    let dst_y = dst_y.max(0) as u32;
    if src_x_skip >= max_w || dst_x >= target.width() || dst_y >= target.height() {
        return;
    }
    let copy_w = max_w
        .saturating_sub(src_x_skip)
        .min(target.width().saturating_sub(dst_x));
    let copy_h = copy_rows
        .saturating_sub(dst_y_skip)
        .min(target.height().saturating_sub(dst_y));
    if copy_w == 0 || copy_h == 0 {
        return;
    }
    let src_x = src_x_skip as usize;
    let dst_x = dst_x as usize;
    let src_start_y = src_y.saturating_add(dst_y_skip) as usize;
    let dst_start_y = dst_y as usize;
    let bytes = copy_w as usize * 4;
    let src = backing.data();
    let dst = target.data_mut();
    if src_x == 0 && dst_x == 0 && bytes == backing_stride && bytes == target_stride {
        let src_off = src_start_y * backing_stride;
        let dst_off = dst_start_y * target_stride;
        let len = copy_h as usize * bytes;
        dst[dst_off..dst_off + len].copy_from_slice(&src[src_off..src_off + len]);
        return;
    }
    for row in 0..copy_h as usize {
        let src_off = (src_start_y + row) * backing_stride + src_x * 4;
        let dst_off = (dst_start_y + row) * target_stride + dst_x * 4;
        dst[dst_off..dst_off + bytes].copy_from_slice(&src[src_off..src_off + bytes]);
    }
}

#[cfg(test)]
mod idle_flow_collection_tests {
    use super::*;

    fn settled_stream() -> BrowserView {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.stream_frame = Some(EngineFrame::empty(480.0, 320.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(base,
            "<!doctype html><body><div id=content style='height:2000px'>Ready</div>");
        view.stream_frame.as_mut().unwrap().finish_loading();
        assert!(view.update_streamed_frame_before_paint());
        assert_eq!(view.stream_idle_state(), (false, false));
        view
    }

    fn stale_flows() -> [ControlFlow; 2] {
        [ControlFlow::Poll, ControlFlow::WaitUntil(Instant::now() - Duration::from_secs(1))]
    }

    #[test]
    fn collect_idle_flow_no_document_clears_inherited_poll_and_deadline() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        assert!(view.doc.is_none() && view.stream_frame.is_none());
        for mut flow in stale_flows() {
            assert!(!view.collect_idle_flow(&mut flow));
            assert_eq!(flow, ControlFlow::Wait);
            assert!(view.doc.is_none() && view.stream_frame.is_none());
            assert!(view.visible_input_presentation.is_none());
        }
    }

    #[test]
    fn collect_idle_flow_quiet_stream_clears_stale_flow_without_frame_work() {
        let mut view = settled_stream();
        let updated = Instant::now() - Duration::from_secs(1);
        view.last_stream_frame_update = Some(updated);
        let generation = view.stream_frame.as_ref().unwrap().doc.layout_generation;
        for mut flow in stale_flows() {
            assert!(!view.collect_idle_flow(&mut flow));
            assert_eq!(flow, ControlFlow::Wait);
            assert_eq!(view.next_frame_deadline, None);
            assert_eq!(view.last_stream_frame_update, Some(updated));
            let frame = view.stream_frame.as_ref().unwrap();
            assert_eq!(frame.doc.layout_generation, generation);
            assert!(!frame.doc.style_dirty && !frame.doc.has_dirty_layout());
            assert!(!view.stream_update_pending());
            assert_eq!(view.stream_idle_state(), (false, false));
        }
    }

    #[test]
    fn collect_idle_flow_stream_resources_keep_existing_cadence_and_pending_work() {
        for mut flow in stale_flows() {
            let mut view = settled_stream();
            let (_sender, receiver) = mpsc::channel();
            view.stream_frame.as_mut().unwrap().doc.pending_stylesheets = Some(receiver);
            view.last_stream_frame_update = Some(Instant::now() + Duration::from_secs(60));
            let generation = view.stream_frame.as_ref().unwrap().doc.layout_generation;
            assert_eq!(view.stream_frame_interval(), ANIMATION_FRAME_INTERVAL);
            let before = Instant::now();
            assert!(!view.collect_idle_flow(&mut flow));
            let after = Instant::now();
            let ControlFlow::WaitUntil(deadline) = flow else {
                panic!("pending resources must select a timer, got {flow:?}");
            };
            assert!(deadline >= before + ANIMATION_FRAME_INTERVAL);
            assert!(deadline <= after + ANIMATION_FRAME_INTERVAL);
            assert_eq!(view.next_frame_deadline, Some(deadline));
            assert_eq!(view.stream_idle_state(), (true, false));
            let frame = view.stream_frame.as_ref().unwrap();
            assert!(frame.doc.pending_stylesheets.is_some());
            assert_eq!(frame.doc.layout_generation, generation);
            assert!(!frame.doc.style_dirty && !frame.doc.has_dirty_layout());
            assert!(!view.stream_needs_layout);

            view.stream_frame.as_mut().unwrap().doc.pending_stylesheets = None;
            assert!(!view.collect_idle_flow(&mut flow));
            assert_eq!(flow, ControlFlow::Wait, "completed work must clear the timer");
            assert_eq!(view.next_frame_deadline, None);
        }
    }

    #[test]
    fn collect_idle_flow_scroll_keeps_one_ms_deadline_and_defers_resources() {
        let mut view = settled_stream();
        assert!(view.handle_wheel(0.0, 80.0));
        assert!(view.scroll_priority_frame && view.scroll_presentation_pending());
        let (_sender, receiver) = mpsc::channel();
        view.stream_frame.as_mut().unwrap().doc.pending_stylesheets = Some(receiver);
        let generation = view.stream_frame.as_ref().unwrap().doc.layout_generation;
        let scroll_y = view.scroll_y();
        view.next_frame_deadline = Some(Instant::now() + Duration::from_secs(60));
        let mut flow = ControlFlow::Poll;
        let before = Instant::now();
        assert!(view.collect_idle_flow(&mut flow));
        let after = Instant::now();
        let ControlFlow::WaitUntil(deadline) = flow else {
            panic!("pending scroll must select a timer, got {flow:?}");
        };
        assert!(deadline >= before + Duration::from_millis(1));
        assert!(deadline <= after + Duration::from_millis(1));
        assert_eq!(view.next_frame_deadline, None);
        assert!(view.scroll_priority_frame && view.scroll_presentation_pending());
        assert_eq!(view.scroll_y(), scroll_y);
        let frame = view.stream_frame.as_ref().unwrap();
        assert!(frame.doc.pending_stylesheets.is_some());
        assert_eq!(frame.doc.layout_generation, generation);
    }

    #[test]
    fn collect_idle_flow_visible_input_preserves_exact_deadline_and_paint_ack() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        let pending = VisibleInputPresentation {
            serial: 7, deadline: Instant::now() + Duration::from_secs(60),
        };
        view.visible_input_presentation = Some(pending);
        for mut flow in stale_flows() {
            assert!(view.collect_idle_flow(&mut flow));
            assert_eq!(flow, ControlFlow::WaitUntil(pending.deadline));
            assert_eq!(view.visible_input_presentation.unwrap().serial, pending.serial);
            assert_eq!(view.visible_input_presentation.unwrap().deadline, pending.deadline);
            assert_eq!(view.visible_input_painted, None);
        }
        view.visible_input_painted = Some(pending.serial);
        let mut flow = ControlFlow::Poll;
        assert!(!view.collect_idle_flow(&mut flow));
        assert_eq!(flow, ControlFlow::WaitUntil(pending.deadline));
        assert!(view.acknowledge_visible_input_presentation(pending.serial));
        assert!(view.visible_input_presentation.is_none());
        assert!(!view.collect_idle_flow(&mut flow));
        assert_eq!(flow, ControlFlow::Wait);
    }

    #[test]
    fn collect_idle_flow_processes_dirty_frames_like_headless_idle() {
        for layout_dirty in [false, true] {
            let mut collected = settled_stream();
            let mut headless = settled_stream();
            let mut generations = Vec::new();
            for view in [&mut collected, &mut headless] {
                view.last_stream_frame_update = Some(Instant::now() - Duration::from_secs(1));
                let frame = view.stream_frame.as_mut().unwrap();
                generations.push(frame.doc.layout_generation);
                if layout_dirty {
                    let id = frame.doc.get_element_by_id("content").unwrap();
                    frame.doc.find_webcore_for_layout_mut(id).unwrap().layout.layout_dirty = true;
                } else {
                    frame.doc.style_dirty = true;
                }
                assert!(view.stream_update_pending());
            }
            let mut flow = ControlFlow::Poll;
            let changed = collected.collect_idle_flow(&mut flow);
            assert!(changed, "dirty work must still produce a redraw");
            assert_eq!(changed, headless.drive_idle_for_test());
            for (view, generation) in [&collected, &headless].into_iter().zip(generations) {
                let frame = view.stream_frame.as_ref().unwrap();
                assert!(!frame.doc.style_dirty && !frame.doc.has_dirty_layout());
                assert!(frame.doc.layout_generation > generation);
                assert!(!view.stream_update_pending());
            }
            assert_eq!(collected.stream_idle_state(), headless.stream_idle_state());
        }
    }

    #[test]
    fn renderer_collect_absent_document_clears_stale_flow_without_cache_changes() {
        let mut renderer = Renderer::new();
        let cache = renderer.display_list_cache_state();
        for mut flow in stale_flows() {
            assert!(!renderer.collect_document_idle_flow(&mut flow, None, 480.0, 320.0));
            assert_eq!(flow, ControlFlow::Wait);
            assert_eq!(renderer.display_list_cache_state(), cache);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_progress_attached_public_guards_wake_current_document_only() {
        let mut view = Box::new(BrowserView::new(240.0, 160.0, PageLoadOptions::default()));
        view.renderer.font_system = crate::layout::inline_layout::cache_test_font_system(false);
        let doc = view.renderer.load_html_vp("<body><div id=host></div>", 240.0, 160.0);
        let handle = crate::browser::BrowserDocument::new(doc);
        view.attach_document(handle.clone());
        let wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed = wakes.clone();
        view.set_wake_callback(move || { observed.fetch_add(1, std::sync::atomic::Ordering::SeqCst); });
        for escape in 0..3 {
            let baseline = wakes.load(std::sync::atomic::Ordering::SeqCst);
            {
                let mut doc = match escape {
                    0 => view.document_mut().unwrap(),
                    1 => view.document_and_renderer_current_mut().unwrap().0,
                    _ => view.document_and_renderer_mut().unwrap().0,
                };
                let host = doc.get_element_by_id("host").unwrap();
                doc.set_inner_html(host, "<progress></progress>");
                assert_eq!(wakes.load(std::sync::atomic::Ordering::SeqCst), baseline);
            }
            assert_eq!(wakes.load(std::sync::atomic::Ordering::SeqCst), baseline + 1);
            view.update_idle_frame();
        }
        let replacement = crate::browser::BrowserDocument::new(crate::parse_html("<body>New document</body>"));
        view.attach_document(replacement.clone());
        let baseline = wakes.load(std::sync::atomic::Ordering::SeqCst);
        let host = handle.read().get_element_by_id("host").unwrap();
        handle.write().set_inner_html(host, "<progress></progress>");
        assert_eq!(wakes.load(std::sync::atomic::Ordering::SeqCst), baseline,
            "detached document must not wake its former view");
        assert_eq!(view.native_progress_debug_snapshot().candidates, 0,
            "navigation resets the discovery epoch independently of numeric node IDs");
        assert!(!view.native_progress_debug_snapshot().scheduled);
    }

    #[test]
    fn native_progress_public_stream_mutation_wakes_and_discovers_from_settled_idle() {
        for escape in 0..3 {
            let mut view = Box::new(BrowserView::new(240.0, 160.0, PageLoadOptions::default()));
            view.renderer.font_system = crate::layout::inline_layout::cache_test_font_system(false);
            view.set_background_geometry_preparation(false);
            view.feed_streaming_chunk("about:progress-guard", "<style>body{margin:0}\
                progress{display:block;width:120px;height:20px}</style><body><div id=host></div>");
            view.stream_frame.as_mut().unwrap().finish_loading();
            let mut pixels = Pixmap::new(240, 160).unwrap();
            let settle_deadline = Instant::now() + Duration::from_secs(10);
            loop {
                view.drive_idle_for_test();
                view.paint_into(&mut pixels, 0, 0, 1.0);
                if view.stream_layout_committed && !view.geometry_preparation_pending()
                    && !view.stream_frame.as_ref().unwrap().doc.has_pending_async_inline_stylesheets()
                    && !view.stream_idle_state().0
                { break; }
                assert!(Instant::now() < settle_deadline,
                    "fixture did not finish CSS/body/geometry work before the idle baseline");
                std::thread::sleep(ANIMATION_FRAME_INTERVAL);
            }
            assert!(!view.stream_idle_state().0, "fixture must be asleep before mutation");
            assert!(!view.native_progress_debug_snapshot().scheduled);
            let wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let observed = wakes.clone();
            view.set_wake_callback(move || { observed.fetch_add(1, std::sync::atomic::Ordering::SeqCst); });
            {
                let mut doc = match escape {
                    0 => view.document_mut().unwrap(),
                    1 => view.document_and_renderer_current_mut().unwrap().0,
                    _ => view.document_and_renderer_mut().unwrap().0,
                };
                let host = doc.get_element_by_id("host").unwrap();
                doc.set_inner_html(host, "<progress id=p></progress>");
                assert_eq!(wakes.load(std::sync::atomic::Ordering::SeqCst), 0,
                    "public callback must not run while the borrowed guard is live");
            }
            assert_eq!(wakes.load(std::sync::atomic::Ordering::SeqCst), 1);
            {
                let mut doc = view.document_mut().unwrap();
                let host = doc.get_element_by_id("host").unwrap();
                doc.set_inner_html(host, "<progress id=p></progress>");
            }
            assert_eq!(wakes.load(std::sync::atomic::Ordering::SeqCst), 1,
                "pending streamed writes coalesce");
            assert!(view.stream_idle_state().0);
            // Follow the ordinary idle cadence, not explicit layout or sampling.
            let deadline = Instant::now() + Duration::from_secs(1);
            while !view.native_progress_debug_snapshot().scheduled && Instant::now() < deadline {
                view.drive_idle_for_test();
                if !view.native_progress_debug_snapshot().scheduled {
                    std::thread::sleep(ANIMATION_FRAME_INTERVAL);
                }
            }
            let snapshot = view.native_progress_debug_snapshot();
            assert!(snapshot.scheduled && snapshot.samples.len() == 1,
                "escape {escape}: ordinary idle must discover and schedule the new control");
            assert!(!view.stream_frame.as_ref().unwrap().doc.needs_animation_frame,
                "native scheduling must not fabricate CSS animation work");
        }
    }

    #[test]
    fn native_progress_shared_mutation_survives_another_consumers_style_flush() {
        let mut view = Box::new(BrowserView::new(240.0, 160.0, PageLoadOptions::default()));
        view.renderer.font_system = crate::layout::inline_layout::cache_test_font_system(false);
        let doc = view.renderer.load_html_vp(
            "<style>body{margin:0}progress{display:block;width:120px;height:20px}</style><body><div id=host></div>",
            240.0, 160.0);
        let handle = crate::browser::BrowserDocument::new(doc);
        view.attach_document(handle.clone());
        let now = Instant::now();
        assert!(!view.renderer.sample_native_progress_at(&handle.read(), now, 240.0, 160.0));
        let visits = view.renderer.native_progress_discovery_visits_for_test();
        let other = handle.clone();
        {
            let mut doc = handle.write();
            let host = doc.get_element_by_id("host").unwrap();
            doc.set_inner_html(host, "<progress id=new></progress>");
            assert!(doc.style_dirty);
        }
        {
            let mut doc = other.write();
            view.renderer.layout_engine().layout(&mut doc, 240.0);
            assert!(!doc.style_dirty, "second consumer really consumed the style signal");
        }
        let generation = handle.read().layout_generation;
        view.update_idle_frame();
        assert!(view.renderer.sample_native_progress_at(&handle.read(), now, 240.0, 160.0));
        assert!(view.renderer.native_progress_discovery_visits_for_test() > visits);
        assert_eq!(handle.read().layout_generation, generation, "discovery requires no duplicate layout");
        let warm = view.renderer.native_progress_discovery_visits_for_test();
        for _ in 0..10 {
            view.update_idle_frame();
            drop(view.document_and_renderer_current_trusted_mut().unwrap());
            assert!(!view.renderer.sample_native_progress_at(&handle.read(), now, 240.0, 160.0));
        }
        assert_eq!(view.renderer.native_progress_discovery_visits_for_test(), warm);
    }

    #[test]
    fn native_progress_trusted_input_keeps_index_public_mutation_discovers_new_controls() {
        for escape in 0..3 {
            let mut view = Box::new(BrowserView::new(240.0, 160.0, PageLoadOptions::default()));
            view.renderer.font_system = crate::layout::inline_layout::cache_test_font_system(false);
            let doc = view.renderer.load_html_vp(
                "<style>body{margin:0}progress{display:block;width:120px;height:20px}</style><body><div id=host></div>",
                240.0, 160.0);
            let handle = crate::browser::BrowserDocument::new(doc);
            view.attach_document(handle.clone());
            let now = Instant::now();
            assert!(!view.renderer.sample_native_progress_at(&handle.read(), now, 240.0, 160.0));
            let visits = view.renderer.native_progress_discovery_visits_for_test();
            for _ in 0..20 {
                view.handle_mouse_move(200.0, 100.0);
                drop(view.document_and_renderer_current_trusted_mut().unwrap());
                assert!(!view.renderer.sample_native_progress_at(&handle.read(), now, 240.0, 160.0));
            }
            assert_eq!(view.renderer.native_progress_discovery_visits_for_test(), visits,
                "trusted pointer/presentation access must not rediscover the page");
            {
                let mut doc = match escape {
                    0 => view.document_mut().unwrap(),
                    1 => view.document_and_renderer_current_mut().unwrap().0,
                    _ => view.document_and_renderer_mut().unwrap().0,
                };
                let host = doc.get_element_by_id("host").unwrap();
                doc.set_inner_html(host, "<progress id=p></progress>");
            }
            view.layout_active();
            assert!(view.renderer.sample_native_progress_at(&handle.read(), now, 240.0, 160.0),
                "escape {escape}: new control survives layout consuming style dirtiness");
            assert!(view.renderer.native_progress_discovery_visits_for_test() > visits);
            let warm = view.renderer.native_progress_discovery_visits_for_test();
            drop(view.document_and_renderer_current_trusted_mut().unwrap());
            assert!(!view.renderer.sample_native_progress_at(&handle.read(), now, 240.0, 160.0));
            assert_eq!(view.renderer.native_progress_discovery_visits_for_test(), warm);
        }
    }

    #[test]
    fn native_progress_streamed_clock_repaints_locally_and_reenters_on_scroll() {
        use crate::types::native_progress::PROGRESS_ANIMATION_PERIOD;
        let mut view = Box::new(BrowserView::new(240.0, 160.0, PageLoadOptions::default()));
        view.renderer.font_system = crate::layout::inline_layout::cache_test_font_system(false);
        view.set_background_geometry_preparation(false);
        view.feed_streaming_chunk("about:native-progress", "<style>body{margin:0;background:white}\
            progress{display:block;width:120px;height:20px;accent-color:red}</style>\
            <body><progress id=p></progress><div style='height:800px'></div>");
        view.stream_frame.as_mut().unwrap().finish_loading();
        assert!(view.update_streamed_frame_before_paint());
        assert!(view.stream_layout_committed && view.stream_idle_state().0);
        let mut actual = Pixmap::new(240, 160).unwrap();
        view.paint_into(&mut actual, 0, 0, 1.0);
        let generation = view.stream_frame.as_ref().unwrap().doc.layout_generation;
        let before = actual.data().to_vec();
        let work = view.renderer.animation_command_work_for_test();
        let now = Instant::now() + PROGRESS_ANIMATION_PERIOD / 4;
        let tick = view.stream_frame.as_mut().unwrap().sample_native_progress_at(now);
        assert!(view.renderer.apply_native_progress_tick(&tick));
        view.paint_into(&mut actual, 0, 0, 1.0);
        assert!(before.as_slice() != actual.data());
        assert_eq!(view.renderer.animation_command_work_for_test()[1], work[1]);
        assert_eq!(view.stream_frame.as_ref().unwrap().doc.layout_generation, generation);
        let mut expected = actual.clone();
        view.renderer.invalidate_display_list();
        view.renderer.invalidate_raster_tiles_for_test();
        view.paint_into(&mut expected, 0, 0, 1.0);
        assert!(actual.data() == expected.data(), "streamed phase patch matches a fresh record");
        assert!(view.scroll_to(0.0, 300.0));
        view.update_streamed_frame_before_paint();
        assert!(!view.stream_frame.as_ref().unwrap().has_animations());
        assert!(!view.stream_idle_state().0, "offscreen progress must not leave an idle timer running");
        assert!(view.scroll_to(0.0, 0.0));
        assert!(view.update_streamed_frame_before_paint());
        assert!(view.stream_frame.as_ref().unwrap().has_animations());
        assert!(view.stream_idle_state().0, "scroll publication resumes animation without mouse input");
    }

    fn body_commit_fixture() -> Box<BrowserView> {
        // Allocate before wiring the frame's borrowed font-system pointer.
        let mut view = Box::new(BrowserView::new(160.0, 100.0, PageLoadOptions::default()));
        let doc = crate::parse_html("<style>body{margin:0;background:white}#probe{width:80px;height:40px;background:rgb(13,71,153)}</style><body><div id=probe></div>");
        view.stream_frame = Some(EngineFrame::new(doc, 160.0, 100.0));
        view.stream_paint_ready = true;
        view.stream_needs_layout = true;
        view.wire_streamed_font_resources();
        view.stream_frame.as_mut().unwrap().set_initial_cascade_preparation_enabled(false);
        view
    }

    #[test]
    fn body_commit_saved_html_ready_before_view_generation_baseline_paints() {
        let mut view = body_commit_fixture();
        let frame = view.stream_frame.as_mut().unwrap();
        frame.update_frame();
        assert!(frame.has_committed_body_layout());
        let generation = frame.doc.layout_generation;
        assert!(!view.stream_layout_committed);
        assert!(view.update_streamed_frame_before_paint(),
            "observing an existing body publication must request its first visible paint");
        assert_eq!(view.stream_frame.as_ref().unwrap().doc.layout_generation, generation,
            "the frame's real commit must not need duplicate geometry just to notify the view");
        assert!(view.stream_layout_committed && !view.stream_content_uncommitted());
        let mut pixels = Pixmap::new(160, 100).unwrap();
        view.paint_into(&mut pixels, 0, 0, 1.0);
        assert_eq!(&pixels.data()[(10 * 160 + 10) * 4..][..4], &[13, 71, 153, 255]);
    }

    #[test]
    fn body_commit_debug_inspection_after_legacy_canvas_callback_paints() {
        let mut view = body_commit_fixture();
        let frame = view.stream_frame.as_mut().unwrap();
        frame.update_stream_canvas_styles();
        let generation = frame.doc.layout_generation;
        let state = frame.page_reuse_idle_diagnostic();
        assert_eq!(state["first_paint_done"], true);
        assert_eq!(state["initial_body_cascade_pending"], true);
        assert!(!frame.has_committed_body_layout());
        view.set_background_geometry_preparation(true);
        assert!(!view.stream_layout_committed);
        // The same accessor used by paint-dump/other debug inspection must not
        // strand first-body work after the head-canvas callback has fired.
        assert!(view.document_and_renderer_mut().is_some());
        same_turn_finish(&mut view);
        let frame = view.stream_frame.as_ref().unwrap();
        assert!(frame.doc.layout_generation > generation);
        assert!(frame.has_committed_body_layout());
        assert!(!view.stream_content_uncommitted());
        let report = view.page_reuse_diagnostic(1.0);
        assert!(!report["owner_blockers"].as_array().unwrap().iter()
            .any(|reason| reason == "layout_uncommitted"));
        let mut pixels = Pixmap::new(160, 100).unwrap();
        view.paint_into(&mut pixels, 0, 0, 1.0);
        assert_eq!(&pixels.data()[(10 * 160 + 10) * 4..][..4], &[13, 71, 153, 255]);
    }

    const SAME_TURN_BASE: &str = "about:same-turn-ready";

    fn same_turn_ready_fixture(scale: f32, tiled: bool) -> (BrowserView, crate::StreamingParser) {
        let mut view = BrowserView::new(320.0, 200.0, PageLoadOptions::default());
        view.renderer.font_system = crate::layout::inline_layout::cache_test_font_system(false);
        view.renderer.font_system.db_mut().set_serif_family("Rune Cache Fixture");
        view.renderer.font_system.db_mut().set_sans_serif_family("Rune Cache Fixture");
        view.renderer.use_tiles = tiled;
        let prefix = "<!doctype html><style>body{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}main{width:300px}.item{height:24px;color:blue}.item:last-child{color:purple}.item+.item{padding-left:4px}.item::before{content:'Row ';color:green}</style><body><main><div id=first class=item>First</div>";
        view.feed_streaming_chunk(SAME_TURN_BASE, prefix);
        view.stream_frame.as_mut().unwrap().set_device_pixel_ratio(scale);
        view.set_background_geometry_preparation(true);
        view.loading = true;
        view.initial_stream_batch_started = Some(Instant::now() - STREAM_PROGRESS_INTERVAL);
        let mut parser = crate::StreamingParser::new(SAME_TURN_BASE);
        let _ = parser.feed_str(prefix);
        (view, parser)
    }

    fn same_turn_test_budget() -> IdlePollBudget {
        // Generous deterministic test budget, not a production scheduling change.
        IdlePollBudget { deadline: Instant::now() + Duration::from_secs(30),
            work_started: std::cell::Cell::new(false) }
    }

    fn same_turn_finish(view: &mut BrowserView) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !view.stream_layout_committed || view.geometry_preparation_pending()
            || view.stream_frame.as_ref().is_some_and(|frame|
                frame.doc.style_dirty || frame.doc.has_dirty_layout())
        {
            assert!(Instant::now() < deadline, "same-turn fixture failed to publish geometry");
            view.update_streamed_frame_before_paint();
            std::thread::yield_now();
        }
    }

    #[test]
    fn streamed_grid_auto_fit_offset_roundtrip_matches_fresh_pixels() {
        fn first_pixel_difference(actual: &Pixmap, expected: &Pixmap, top: u32)
            -> Option<(u32, u32, [u8; 4], [u8; 4])>
        {
            assert_eq!(actual.width(), expected.width());
            assert_eq!(actual.height(), expected.height() + top);
            let width = expected.width();
            let offset = (top * actual.width()) as usize * 4;
            actual.data()[offset..].chunks_exact(4).zip(expected.data().chunks_exact(4))
                .enumerate().find_map(|(index, (actual, expected))| {
                    (actual != expected).then(|| (index as u32 % width, index as u32 / width,
                        [actual[0], actual[1], actual[2], actual[3]],
                        [expected[0], expected[1], expected[2], expected[3]]))
                })
        }

        fn settle(view: &mut BrowserView) {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                assert!(Instant::now() < deadline, "streamed grid did not publish ready geometry");
                view.update_streamed_frame_before_paint();
                let frame = view.stream_frame.as_ref().unwrap();
                if view.stream_layout_committed && !view.stream_needs_layout
                    && !view.geometry_preparation_pending()
                    && !frame.doc.has_pending_async_inline_stylesheets()
                    && !frame.doc.style_dirty && !frame.doc.has_dirty_layout()
                { break; }
                std::thread::yield_now();
            }
        }

        fn paint_window(view: &mut BrowserView, window: &mut Pixmap, scale: f32, stage: &str) -> usize {
            view.paint_into(window, 0, (84.0 * scale) as i32, scale);
            if let Some(layer) = view.take_retained_scroll_layer(84.0) {
                assert!(layer.0.draw_software_masked(window, scale, layer.1.as_ref()),
                    "exported native scroll layer failed composition at {stage}");
                1
            } else { 0 }
        }

        fn check(view: &mut BrowserView, window: &mut Pixmap, scale: f32, stage: &str) -> usize {
            let (width, height) = (view.width, view.height);
            let chrome_rows = (84.0 * scale) as u32;
            let physical_width = (width * scale) as u32;
            let physical_height = (height * scale) as u32;
            assert_eq!((window.width(), window.height()),
                (physical_width, physical_height + chrome_rows));
            let chrome_bytes = (chrome_rows * physical_width) as usize * 4;
            let chrome = window.data()[..chrome_bytes].to_vec();
            let mut exported_layers = paint_window(view, window, scale, stage);
            assert_eq!(&window.data()[..chrome_bytes], chrome.as_slice(), "toolbar changed at {stage}");

            // Capture each retained owner before the screenshot's direct paint
            // can update renderer state or replace its publication certificate.
            let backing = view.viewport_pixmap.as_ref().expect("offset paint needs backing").clone();
            let proof = view.page_reuse_diagnostic(scale);
            let mut committed = Pixmap::new(physical_width, physical_height).unwrap();
            let available = {
                let doc = &view.stream_frame.as_ref().unwrap().doc;
                view.renderer.render_committed_pixels(doc, &mut committed, scale, width, height)
            };
            let mut document = view.stream_frame.as_ref().unwrap().doc.clone_for_geometry();
            let mut fresh_renderer = Renderer::from_font_system(
                crate::layout::inline_layout::cache_test_font_system(false));
            fresh_renderer.font_system.db_mut().set_sans_serif_family("Rune Cache Fixture");
            // Only the independent oracle bypasses retained raster state.
            fresh_renderer.use_tiles = false;
            let mut fresh = Pixmap::new(physical_width, physical_height).unwrap();
            fresh_renderer.render_in_viewport(&mut document, &mut fresh, scale, Some((width, height)));
            let grid = document.get_node(document.get_element_by_id("auto-fit").unwrap()).unwrap();
            if width == 800.0 && grid.children.len() == 3 {
                for (index, child) in grid.children.iter().enumerate() {
                    let rect = child.layout.border_rect;
                    assert_eq!((rect.x, rect.w, rect.h), (24.0 + index as f32 * 136.0, 128.0, 30.0),
                        "auto-fit fixture geometry at {stage}");
                    let (x, y) = (((rect.x + rect.w / 2.0) * scale) as u32,
                        ((rect.y + rect.h / 2.0) * scale) as u32);
                    let offset = (y * fresh.width() + x) as usize * 4;
                    let color = if index == 0 { [24, 125, 112, 255] } else { [196, 66, 98, 255] };
                    assert_eq!(&fresh.data()[offset..offset + 4], &color,
                        "fresh oracle must paint auto-fit child {index} at {stage}");
                }
            }
            let retained_commands = view.renderer.dynamic_bitmap_commands_for_test();
            let fresh_commands = fresh_renderer.dynamic_bitmap_commands_for_test();
            let command_difference = retained_commands.commands.iter().zip(&fresh_commands.commands)
                .position(|(a, b)| a != b).or_else(||
                    (retained_commands.commands.len() != fresh_commands.commands.len())
                        .then_some(retained_commands.commands.len().min(fresh_commands.commands.len())));
            let window_difference = first_pixel_difference(window, &fresh, chrome_rows);
            let backing_difference = first_pixel_difference(&backing, &fresh, 0);
            let committed_difference = available.then(|| first_pixel_difference(&committed, &fresh, 0));

            // Exercise an ordinary warm GUI copy before the debug screenshot
            // path (same-size resize followed by direct, zero-offset painting).
            let publication = view.completed_viewport_presentation_key(scale);
            exported_layers += paint_window(view, window, scale, stage);
            let warm_difference = first_pixel_difference(window, &fresh, chrome_rows);
            if let Some(publication) = publication {
                assert!(view.completed_viewport_presentation_key(scale) == Some(publication),
                    "warm reuse replaced publication at {stage}");
            }
            view.resize(width, height);
            let mut direct = Pixmap::new(physical_width, physical_height).unwrap();
            view.paint_into(&mut direct, 0, 0, scale);
            let direct_difference = first_pixel_difference(&direct, &fresh, 0);
            exported_layers += paint_window(view, window, scale, stage);
            let after_direct_difference = first_pixel_difference(window, &fresh, chrome_rows);
            assert_eq!(&window.data()[..chrome_bytes], chrome.as_slice(), "toolbar changed at {stage}");
            assert!(window_difference.is_none() && backing_difference.is_none()
                && committed_difference.flatten().is_none() && warm_difference.is_none()
                && direct_difference.is_none() && after_direct_difference.is_none(),
                "{stage} DPR={scale} tiled={} window={window_difference:?} backing={backing_difference:?} \
                 committed_available={available} committed={committed_difference:?} warm={warm_difference:?} \
                 direct={direct_difference:?} after_direct={after_direct_difference:?} \
                 first_command_difference={command_difference:?} exported_layers={exported_layers} \
                 eligible={} source={} publication={}",
                view.renderer.use_tiles, proof["eligible"], proof["source"], proof["publication"]);
            exported_layers
        }

        let html = include_str!("../examples/html/grid_track_grammar.html");
        let opening = "<div class=\"grid\" id=\"auto-fit\">";
        let children = html.find(opening).unwrap() + opening.len();
        let child_bytes = "<div></div>".len();
        assert!(html[children..].starts_with("<div></div><div></div><div></div>"));
        for tiled in [false, true] {
            for scale in [1.0, 2.0] {
                for (split, native) in [(false, false), (true, false), (false, true), (true, true)] {
                    let base = "about:streamed-grid-auto-fit";
                    let mut view = BrowserView::new(800.0, 916.0, PageLoadOptions::default());
                    view.renderer = Renderer::from_font_system(
                        crate::layout::inline_layout::cache_test_font_system(false));
                    view.renderer.font_system.db_mut().set_sans_serif_family("Rune Cache Fixture");
                    view.renderer.use_tiles = tiled;
                    view.set_retained_scroll_native(native);
                    view.set_background_geometry_preparation(true);
                    view.loading = true;
                    let mut parser = crate::StreamingParser::new(base);
                    let ends = if split {
                        vec![children + child_bytes, children + 2 * child_bytes,
                            children + 3 * child_bytes, html.len()]
                    } else { vec![html.len()] };
                    let mut window = Pixmap::new((800.0 * scale) as u32, (1000.0 * scale) as u32).unwrap();
                    window.fill(tiny_skia::Color::from_rgba8(31, 43, 57, 255));
                    let mut start = 0;
                    let mut exported_layers = 0;
                    for (chunk, end) in ends.into_iter().enumerate() {
                        let source = &html[start..end];
                        view.feed_preparsed_chunk(base, source.len(), &parser.feed_str(source));
                        view.stream_frame.as_mut().unwrap().set_device_pixel_ratio(scale);
                        view.initial_stream_batch_started = Some(Instant::now() - STREAM_PROGRESS_INTERVAL);
                        settle(&mut view);
                        exported_layers += check(&mut view, &mut window, scale,
                            &format!("native={native} split={split} chunk={chunk}"));
                        start = end;
                    }
                    view.feed_preparsed_chunk(base, 0, &parser.finish());
                    view.stream_frame.as_mut().unwrap().finish_loading();
                    view.loading = false;
                    settle(&mut view);
                    for (step, width) in [800.0, 400.0, 800.0].into_iter().enumerate() {
                        view.resize(width, 916.0);
                        settle(&mut view);
                        if window.width() != (width * scale) as u32 {
                            window = Pixmap::new((width * scale) as u32, (1000.0 * scale) as u32).unwrap();
                            window.fill(tiny_skia::Color::from_rgba8(31, 43, 57, 255));
                        }
                        exported_layers += check(&mut view, &mut window, scale,
                            &format!("native={native} split={split} roundtrip={step} width={width}"));
                    }
                    eprintln!("streamed grid DPR={scale} tiled={tiled} split={split} \
                        native={native} exported_scroll_layers={exported_layers}");
                }
            }
        }
    }

    fn same_turn_compare_nodes(a: &crate::types::WebCore, b: &crate::types::WebCore) {
        assert_eq!((&a.tag, a.node_id, &a.text, &a.attributes),
            (&b.tag, b.node_id, &b.text, &b.attributes));
        assert_eq!(a.style, b.style, "style {}", a.tag);
        assert_eq!(a.layout.content_rect, b.layout.content_rect, "content {}", a.tag);
        assert_eq!(a.layout.border_rect, b.layout.border_rect, "border {}", a.tag);
        assert_eq!(a.layout.baseline, b.layout.baseline, "baseline {}", a.tag);
        assert_eq!(a.svg_tree_path, b.svg_tree_path);
        assert_eq!(a.svg_document, b.svg_document);
        assert_eq!(a.layout.line_cache.len(), b.layout.line_cache.len());
        for (a, b) in a.layout.line_cache.iter().zip(&b.layout.line_cache) {
            assert_eq!((a.text_start, a.text_length, a.x, a.y, a.width, a.height),
                (b.text_start, b.text_length, b.x, b.y, b.width, b.height));
            assert_eq!(a.char_x, b.char_x);
        }
        assert_eq!(a.children.len(), b.children.len());
        for (a, b) in a.children.iter().zip(&b.children) { same_turn_compare_nodes(a, b); }
    }

    #[test]
    fn same_turn_ready_html_snapshot_work_and_cold_pixels_match_without_eof() {
        for scale in [1.0, 2.0] {
            for tiled in [false, true] {
                let run = |mode| {
                    let (mut view, mut parser) = same_turn_ready_fixture(scale, tiled);
                    let chunks = [
                        "<div id=second class=item>Second \u{05d0}\u{05d1}</div><svg id=icon width=48 height=32><g>",
                        "<svg id=inner x=4 y=4 width=20 height=20><rect width=12 height=12 fill=red/></svg>",
                        "<circle cx=30 cy=16 r=8 fill=blue/></g></svg><div id=last class=item>Last</div>",
                    ];
                    let events = chunks.into_iter().map(|html| BrowserViewLoadResult::ParsedChunk {
                        load_id: view.load_id, url: SAME_TURN_BASE.into(), source_bytes: html.len(),
                        mutations: parser.feed_str(html),
                    }).collect::<Vec<_>>();
                    let before_bytes = view.streamed_html_len;
                    let budget = same_turn_test_budget();
                    let deadline = budget.deadline;
                    let batch_started = view.initial_stream_batch_started;
                    if mode == 2 {
                        // Fresh canonical full cascade/layout with no obsolete job.
                        view.set_background_geometry_preparation(false);
                        for event in events { view.tx.send(event).unwrap(); }
                        view.poll_with_input_deadline(&budget);
                    } else {
                        let tx = view.tx.clone();
                        let _hook = crate::frame::tests::InitialCssHookScope::new(move |_| {
                            for event in events { tx.send(event).unwrap(); }
                        });
                        if mode == 0 {
                            view.update_streamed_frame_draining_ready_html(&budget);
                            assert_eq!(view.stream_frame.as_ref().unwrap().initial_launch_work_for_test(), [1, 0]);
                        } else {
                            view.update_streamed_frame_before_paint();
                            assert_eq!(view.stream_frame.as_ref().unwrap().initial_launch_work_for_test(), [1, 0]);
                            view.poll_with_input_deadline(&budget);
                            assert_eq!(view.stream_frame.as_ref().unwrap().initial_launch_work_for_test(), [1, 1]);
                        }
                    }
                    same_turn_finish(&mut view);
                    assert_eq!(budget.deadline, deadline, "never renew the shared owner deadline");
                    assert_eq!(view.initial_stream_batch_started, batch_started);
                    assert_eq!(view.streamed_html_len, before_bytes + chunks.iter().map(|s| s.len()).sum::<usize>());
                    assert!(view.loading, "publish before EOF without waiting for a future tail");
                    assert!(view.deferred_load_result.is_none() && !view.html_parse_backlog);
                    let work = view.stream_frame.as_ref().unwrap().initial_launch_work_for_test();
                    assert_eq!(work, match mode { 0 => [1, 0], 1 => [2, 1], _ => [0, 0] });
                    let mut pixels = Pixmap::new((320.0 * scale) as u32, (200.0 * scale) as u32).unwrap();
                    view.paint_into(&mut pixels, 0, 0, scale);
                    (view.stream_frame.as_ref().unwrap().doc.clone_for_geometry(), pixels.data().to_vec())
                };
                let actual = run(0);
                for expected in [run(1), run(2)] {
                    same_turn_compare_nodes(&actual.0.root, &expected.0.root);
                    let first = actual.1.iter().zip(&expected.1).position(|(a, b)| a != b);
                    assert_eq!(actual.1.len(), expected.1.len());
                    assert!(first.is_none(), "exact pixels DPR={scale} tiled={tiled} first_byte={first:?}");
                }
            }
        }
    }

    #[test]
    fn same_turn_ready_html_expired_budget_preserves_progress_and_queued_source() {
        let (mut view, mut parser) = same_turn_ready_fixture(1.0, false);
        let tx = view.tx.clone();
        let event = BrowserViewLoadResult::ParsedChunk { load_id: view.load_id, url: SAME_TURN_BASE.into(),
            source_bytes: 19, mutations: parser.feed_str("<p id=held>Held</p>") };
        let _hook = crate::frame::tests::InitialCssHookScope::new(move |_| { tx.send(event).unwrap(); });
        let budget = IdlePollBudget { deadline: Instant::now() - Duration::from_secs(1),
            work_started: std::cell::Cell::new(true) };
        let deadline = budget.deadline;
        let bytes = view.streamed_html_len;
        view.update_streamed_frame_draining_ready_html(&budget);
        assert_eq!(view.stream_frame.as_ref().unwrap().initial_launch_work_for_test(), [1, 0],
            "expired original deadline must not become a fresh drain budget");
        assert_eq!(view.streamed_html_len, bytes);
        assert!(view.document().unwrap().get_element_by_id("held").is_none());
        assert_eq!(budget.deadline, deadline);
        assert!(view.deferred_load_result.is_none(), "no queue probe at exhaustion");
        assert!(matches!(view.rx.try_recv(), Ok(BrowserViewLoadResult::ParsedChunk { source_bytes: 19, .. })));
    }

    #[test]
    fn same_turn_ready_html_empty_input_and_valid_job_do_not_wait_or_consume() {
        let (mut view, mut parser) = same_turn_ready_fixture(1.0, false);
        let budget = same_turn_test_budget();
        view.update_streamed_frame_draining_ready_html(&budget);
        assert_eq!(view.stream_frame.as_ref().unwrap().initial_launch_work_for_test(), [1, 0],
            "a connected but paused producer must launch immediately");
        let before = view.streamed_html_len;
        view.tx.send(BrowserViewLoadResult::ParsedChunk { load_id: view.load_id,
            url: SAME_TURN_BASE.into(), source_bytes: 7,
            mutations: parser.feed_str("<p id=later>Later</p>") }).unwrap();
        view.update_streamed_frame_draining_ready_html(&budget);
        assert_eq!(view.streamed_html_len, before);
        assert!(view.deferred_load_result.is_none(), "valid job is polled before launch guard");
        assert!(view.document().unwrap().get_element_by_id("later").is_none());

        let (mut input, mut parser) = same_turn_ready_fixture(1.0, false);
        input.visible_input_presentation = Some(VisibleInputPresentation {
            serial: 7, deadline: budget.deadline,
        });
        let tx = input.tx.clone();
        let event = BrowserViewLoadResult::ParsedChunk { load_id: input.load_id,
            url: SAME_TURN_BASE.into(), source_bytes: 9,
            mutations: parser.feed_str("<p id=background>Background</p>") };
        let _hook = crate::frame::tests::InitialCssHookScope::new(move |_| { tx.send(event).unwrap(); });
        let before = input.streamed_html_len;
        input.update_streamed_frame_draining_ready_html(&budget);
        assert_eq!(input.streamed_html_len, before, "optional HTML must not outrank visible input");
        assert_eq!(input.visible_input_presentation.unwrap().serial, 7);
        assert_eq!(input.visible_input_presentation.unwrap().deadline, budget.deadline);
        assert!(input.deferred_load_result.is_none());
    }

    #[test]
    fn same_turn_ready_html_preserves_deferred_raw_prepared_order_eof_and_title_callbacks() {
        struct Titles(Arc<std::sync::Mutex<Vec<String>>>);
        impl crate::frame::EngineCallbacks for Titles {
            fn on_title_changed(&mut self, title: &str) { self.0.lock().unwrap().push(title.into()); }
        }
        let (mut view, mut parser) = same_turn_ready_fixture(1.0, false);
        let titles = Arc::new(std::sync::Mutex::new(Vec::new()));
        view.stream_frame.as_mut().unwrap().set_callbacks(Titles(titles.clone()));
        let chunks = ["<div id=a class=item>A</div>", "<div id=b class=item>B</div>",
            "<div id=c class=item>C</div>"];
        let mut events = chunks.into_iter().enumerate().map(|(i, html)| {
            let mut mutations = parser.feed_str(html);
            mutations.push(crate::DomMutation::TitleChanged { title: format!("title-{i}") });
            BrowserViewLoadResult::ParsedChunk { load_id: view.load_id, url: SAME_TURN_BASE.into(),
                source_bytes: html.len(), mutations }
        }).collect::<std::collections::VecDeque<_>>();
        view.deferred_load_result = events.pop_front();
        view.tx.send(events.pop_front().unwrap()).unwrap();
        let BrowserViewLoadResult::ParsedChunk { url, source_bytes, mutations, .. } = events.pop_front().unwrap()
            else { unreachable!() };
        let (sender, receiver) = std::sync::mpsc::channel();
        sender.send(crate::loading::ParsedPageLoadEvent::Chunk { url, source_bytes, mutations }).unwrap();
        sender.send(crate::loading::ParsedPageLoadEvent::Complete { url: SAME_TURN_BASE.into(),
            source_bytes: 0, mutations: parser.finish() }).unwrap();
        view.prepared_rx = Some((view.load_id, receiver.into()));
        let before = view.streamed_html_len;
        let budget = same_turn_test_budget();
        view.update_streamed_frame_draining_ready_html(&budget);
        assert_eq!(*titles.lock().unwrap(), ["title-0", "title-1", "title-2"]);
        assert_eq!(view.title, "title-2");
        assert_eq!(view.streamed_html_len, before + chunks.iter().map(|s| s.len()).sum::<usize>());
        assert!(!view.loading && !view.html_parse_backlog && view.deferred_load_result.is_none());
        let doc = view.document().unwrap();
        let a = doc.get_element_by_id("a").unwrap();
        let b = doc.get_element_by_id("b").unwrap();
        let c = doc.get_element_by_id("c").unwrap();
        assert!(a < b && b < c, "insertion IDs expose reordered source application");
    }

    #[test]
    fn same_turn_ready_html_stale_and_post_probe_arrivals_keep_canonical_rejection() {
        let (mut view, _) = same_turn_ready_fixture(1.0, false);
        view.tx.send(BrowserViewLoadResult::ParsedChunk { load_id: view.load_id.wrapping_add(1),
            url: "about:obsolete".into(), source_bytes: 999,
            mutations: vec![crate::DomMutation::TitleChanged { title: "obsolete".into() }] }).unwrap();
        let before = view.streamed_html_len;
        view.update_streamed_frame_draining_ready_html(&same_turn_test_budget());
        assert_eq!(view.streamed_html_len, before);
        assert_ne!(view.title, "obsolete");
        assert_eq!(view.stream_frame.as_ref().unwrap().initial_launch_work_for_test(), [1, 0]);

        let (mut view, mut parser) = same_turn_ready_fixture(1.0, false);
        view.update_streamed_frame_draining_ready_html(&same_turn_test_budget());
        // Deliberately AFTER the no-ready launch probe; this race remains real.
        view.tx.send(BrowserViewLoadResult::ParsedChunk { load_id: view.load_id,
            url: SAME_TURN_BASE.into(), source_bytes: 23,
            mutations: parser.feed_str("<p id=postprobe>Post-probe</p>") }).unwrap();
        view.poll_with_input_deadline(&same_turn_test_budget());
        assert_eq!(view.stream_frame.as_ref().unwrap().initial_launch_work_for_test(), [1, 1]);
        same_turn_finish(&mut view);
        assert_eq!(view.stream_frame.as_ref().unwrap().initial_launch_work_for_test(), [2, 1]);
        assert!(view.document().unwrap().get_element_by_id("postprobe").is_some());
    }

    #[test]
    fn same_turn_ready_html_keeps_resource_state_and_later_css_delivery() {
        let run = |coalesce: bool| {
            let (mut view, mut parser) = same_turn_ready_fixture(1.0, false);
            let url = "https://same-turn-image.test/already-decoded.png";
            let image_html = format!("<img id=late src='{url}' width=16 height=16>");
            let image_mutations = parser.feed_str(&image_html);
            view.feed_preparsed_chunk(SAME_TURN_BASE, image_html.len(), &image_mutations);
            let frame = view.stream_frame.as_mut().unwrap();
            let image = frame.doc.get_element_by_id("late").unwrap();
            frame.doc.find_webcore_mut(image).unwrap().resolved_src = url.into();
            let (sender, receiver) = std::sync::mpsc::sync_channel(1);
            frame.doc.pending_images = Some(receiver);
            let rgba = Arc::new(vec![255, 0, 0, 255].repeat(16 * 16));
            sender.send(crate::types::PendingImageResult::Loaded {
                node_id: image, path: Vec::new(), target: crate::types::PendingImageTarget::Element,
                url: url.into(), decoded: crate::html::DecodedImage::Raster(rgba.clone(), 16, 16),
            }).unwrap();
            let tx = view.tx.clone();
            let html = "<style>#css-tail{color:rgb(35,122,69)}</style><div id=css-tail class=item>CSS delivery</div>";
            let event = BrowserViewLoadResult::ParsedChunk { load_id: view.load_id,
                url: SAME_TURN_BASE.into(), source_bytes: html.len(), mutations: parser.feed_str(html) };
            let _hook = crate::frame::tests::InitialCssHookScope::new(move |frame| {
                assert!(Arc::ptr_eq(frame.doc.get_node(image).unwrap().image_data.as_ref().unwrap(), &rgba),
                    "resource was consumed before the launch guard");
                tx.send(event).unwrap();
            });
            if coalesce {
                view.update_streamed_frame_draining_ready_html(&same_turn_test_budget());
            } else {
                view.update_streamed_frame_before_paint();
                view.poll_with_input_deadline(&same_turn_test_budget());
            }
            // Late inline CSS remains asynchronously prepared and must eventually
            // settle. It is not held back merely to make launch counts attractive.
            let deadline = Instant::now() + Duration::from_secs(10);
            while view.stream_frame.as_ref().unwrap().doc.has_pending_async_inline_stylesheets() {
                assert!(Instant::now() < deadline);
                view.stream_frame.as_mut().unwrap().poll_streamed_stylesheets();
                std::thread::yield_now();
            }
            view.update_streamed_frame_before_paint();
            same_turn_finish(&mut view);
            let doc = &view.stream_frame.as_ref().unwrap().doc;
            let tail = doc.get_element_by_id("css-tail").unwrap();
            assert_eq!(doc.get_node(tail).unwrap().style.text.color, crate::types::Color::rgb(35, 122, 69));
            assert!(doc.get_node(image).unwrap().image_data.is_some());
            assert!(view.last_stream_frame_update.is_some());
            let mut pixels = Pixmap::new(320, 200).unwrap();
            view.paint_into(&mut pixels, 0, 0, 1.0);
            assert!(pixels.data().chunks_exact(4).any(|pixel| pixel == [255, 0, 0, 255]));
            (view.stream_frame.as_ref().unwrap().doc.clone_for_geometry(), pixels.data().to_vec())
        };
        let actual = run(true);
        let expected = run(false);
        same_turn_compare_nodes(&actual.0.root, &expected.0.root);
        let first = actual.1.iter().zip(&expected.1).position(|(a, b)| a != b);
        assert!(first.is_none(), "exact resource/CSS delivery pixels first_byte={first:?}");
    }

    #[test]
    fn same_turn_ready_html_valid_visible_checkpoint_keeps_its_snapshot_and_input_fence() {
        let (mut view, release) = paused_browser_checkpoint(crate::types::Display::Block, false, 1.0, 0.0);
        let mut before = Pixmap::new(100, 50).unwrap();
        view.paint_into(&mut before, 0, 0, 1.0);
        let records = view.checkpoint_recordings;
        let bytes = view.streamed_html_len;
        view.tx.send(BrowserViewLoadResult::ParsedChunk { load_id: view.load_id,
            url: SAME_TURN_BASE.into(), source_bytes: 37,
            mutations: vec![crate::DomMutation::TitleChanged { title: "unconsumed".into() }] }).unwrap();
        view.update_streamed_frame_draining_ready_html(&same_turn_test_budget());
        assert_eq!(view.streamed_html_len, bytes);
        assert!(view.deferred_load_result.is_none());
        let mut after = Pixmap::new(100, 50).unwrap();
        view.paint_into(&mut after, 0, 0, 1.0);
        assert_eq!(before.data(), after.data());
        assert_eq!(view.checkpoint_recordings, records);
        assert!(view.stream_content_uncommitted() && !view.stream_layout_committed);
        release();
    }

    fn paused_browser_checkpoint(display: crate::types::Display, mixed: bool, scale: f32, scroll: f32)
        -> (Box<BrowserView>, impl FnOnce() + use<>)
    {
        let mut view = Box::new(BrowserView::new(100.0, 50.0, PageLoadOptions::default()));
        view.renderer.font_system = crate::layout::inline_layout::cache_test_font_system(false);
        view.renderer.font_system.db_mut().set_serif_family("Rune Cache Fixture");
        view.renderer.font_system.db_mut().set_sans_serif_family("Rune Cache Fixture");
        let mut frame = crate::frame::tests::browser_checkpoint_fixture(display);
        if mixed {
            let mut block = crate::types::WebCore::new("div");
            block.node_id = 8;
            block.cascade_dirty = false;
            block.text = "Canonical block after inline text".into();
            Arc::make_mut(&mut block.style).box_.display = crate::types::Display::Block;
            frame.doc.root.children[0].children[0].children.push(block);
            frame.doc.rebuild_node_index();
        }
        frame.doc.scroll_y = scroll;
        frame.doc.device_pixel_ratio = scale;
        frame.engine.scale = scale;
        // This fixture supplies already-cascaded styles, including their DPR
        // environment; changing only Document DPR correctly rejects admission.
        frame.doc.stylesheet.set_media_environment(100.0, 50.0, scale);
        assert_eq!(frame.doc.stylesheet.device_pixel_ratio(), frame.doc.device_pixel_ratio);
        assert_eq!(frame.engine.scale, frame.doc.device_pixel_ratio);
        view.stream_frame = Some(frame);
        view.stream_paint_ready = true;
        view.background_geometry_preparation = true;
        view.wire_streamed_font_resources();
        let release = crate::frame::tests::pause_browser_checkpoint(view.stream_frame.as_mut().unwrap());
        view.navigation_paint_started = Some(Instant::now());
        (view, release)
    }

    #[test]
    fn browser_view_visible_checkpoint_paused_tail_exact_pixels_and_cached_replay() {
        use crate::types::Display;
        for (display, mixed) in [(Display::Block, false), (Display::Block, true),
            (Display::Flex, false), (Display::Grid, false)] {
            for scale in [1.0, 1.333, 2.0] {
                for scroll in [0.0, 25.0] {
                    let (mut view, release) = paused_browser_checkpoint(display, mixed, scale, scroll);
                    let frame = view.stream_frame.as_ref().unwrap();
                    let generation = frame.doc.layout_generation;
                    let rect = frame.doc.root.layout.border_rect;
                    let mut full = frame.doc.clone_for_geometry();
                    let mut engine = crate::layout::LayoutEngine::new();
                    engine.scale = scale;
                    engine.viewport_w = 100.0;
                    engine.viewport_h = 50.0;
                    engine.root_font_px = frame.engine.root_font_px;
                    engine.font_system = Some(&mut view.renderer.font_system);
                    crate::css::cascade::mark_layout_subtree_dirty(&mut full.root);
                    engine.layout_no_cascade(&mut full, 100.0);
                    let list = crate::renderer::display_list_builder::build_display_list_viewport_with_font_system(
                        &full.root, 100.0, 50.0, 0.0, scroll, scroll, scroll + 50.0,
                        0, 0, &full.visited_urls, &full.base_url, Some(&mut view.renderer.font_system));
                    let mut expected = Pixmap::new((100.0 * scale).ceil() as u32, (50.0 * scale).ceil() as u32).unwrap();
                    expected.fill(tiny_skia::Color::WHITE);
                    crate::renderer::display_list_replay::replay_with_scroll(&list, &mut expected, scale,
                        &mut view.renderer.font_system, &mut view.renderer.swash_cache, 0.0, scroll);
                    let mut actual = Pixmap::new(expected.width(), expected.height()).unwrap();
                    view.set_retained_pictures_native(false);
                    view.paint_into(&mut actual, 0, 0, scale);
                    assert!(view.checkpoint_paint.is_some(), "{display:?} mixed={mixed} DPR={scale} scroll={scroll}");
                    // The full render paints the root viewport scrollbar after its list;
                    // a paused-tail frame shows the extent its admitted checkpoint
                    // published, not the not-yet-laid-out full height.
                    let published = view.stream_frame.as_ref().unwrap().visible_geometry_checkpoint()
                        .expect("admitted checkpoint").1.scroll_height;
                    assert!(published > 50.0 && published <= full.cached_scroll_height(),
                        "published prefix extent {published} overflows the viewport within the full height");
                    let (logical_w, logical_h) = (expected.width() as f32 / scale, expected.height() as f32 / scale);
                    crate::renderer::paint_root_viewport_scrollbar(&mut expected, scale, logical_w, logical_h, 50.0,
                        published, scroll, &full.root.style, full.viewport_y_scroll_locked());
                    assert_eq!(actual.data(), expected.data(), "{display:?} mixed={mixed} DPR={scale} scroll={scroll}");
                    let cached = view.checkpoint_paint.as_ref().unwrap().backing.data().as_ptr();
                    assert_eq!(view.checkpoint_recordings, 1);
                    for _ in 0..3 {
                        view.set_retained_pictures_native(false);
                        assert_eq!(view.checkpoint_paint.as_ref().unwrap().backing.data().as_ptr(), cached);
                        view.paint_into(&mut actual, 0, 0, scale);
                        assert_eq!(actual.data(), expected.data());
                        assert_eq!(view.checkpoint_paint.as_ref().unwrap().backing.data().as_ptr(), cached);
                        assert_eq!(view.checkpoint_recordings, 1);
                    }
                    assert!(view.navigation_paint_started.is_none());
                    assert!(view.stream_content_uncommitted() && !view.stream_layout_committed);
                    assert!(!view.handle_mouse_move(10.0, 10.0));
                    let frame = view.stream_frame.as_ref().unwrap();
                    assert_eq!(frame.doc.layout_generation, generation);
                    assert_eq!(frame.doc.root.layout.border_rect, rect);
                    assert_eq!(frame.engine.layout_call_count(), 0);
                    let deadline = Instant::now() + Duration::from_secs(5);
                    release();
                    while !view.stream_layout_committed {
                        assert!(Instant::now() < deadline);
                        view.update_streamed_frame_before_paint();
                        std::thread::yield_now();
                    }
                    view.paint_into(&mut actual, 0, 0, scale);
                    assert!(view.checkpoint_paint.is_none());
                    assert_eq!(view.stream_frame.as_ref().unwrap().doc.layout_generation, generation + 1);
                }
            }
        }
    }

    #[test]
    fn browser_view_visible_checkpoint_paints_after_prior_body_publication() {
        for scale in [1.0, 2.0] {
            let (mut view, release) = paused_browser_checkpoint(
                crate::types::Display::Block, false, scale, 0.0);
            let mut expected = Pixmap::new((100.0 * scale) as u32, (50.0 * scale) as u32).unwrap();
            view.paint_into(&mut expected, 0, 0, scale);
            assert!(view.checkpoint_paint.is_some());
            let generation = view.stream_frame.as_ref().unwrap().doc.layout_generation;
            let recordings = view.checkpoint_recordings;
            // Exercise the presentation gate independently of job admission:
            // settled resize has an old body publication while its tail runs.
            crate::frame::tests::mark_browser_checkpoint_previously_published(
                view.stream_frame.as_mut().unwrap());
            view.stream_layout_committed = true;
            view.stream_needs_layout = false;
            view.scroll_priority_frame = true;
            assert!(!view.stream_content_uncommitted());
            let mut actual = Pixmap::new(expected.width(), expected.height()).unwrap();
            view.paint_into(&mut actual, 0, 0, scale);
            assert_eq!(actual.data(), expected.data());
            assert!(view.checkpoint_paint.is_some());
            assert_eq!(view.checkpoint_recordings, recordings);
            let frame = view.stream_frame.as_ref().unwrap();
            assert_eq!(frame.doc.layout_generation, generation);
            assert_eq!(frame.engine.layout_call_count(), 0);
            release();
        }
    }

    #[test]
    fn browser_view_visible_checkpoint_offset_clipping_and_no_offscreen_ack() {
        let (mut view, release) = paused_browser_checkpoint(crate::types::Display::Block, false, 1.333, 0.0);
        assert!(view.update_streamed_frame_before_paint());
        let mut full = Pixmap::new(134, 67).unwrap();
        assert!(view.paint_visible_checkpoint(&mut full, 0, 0, 1.333));
        for (x, y, w, h) in [(7, 9, 151, 80), (-7, -9, 151, 80), (-7, -9, 20, 20)] {
            let mut expected = Pixmap::new(w, h).unwrap();
            expected.fill(tiny_skia::Color::from_rgba8(20, 30, 40, 255));
            let mut actual = expected.clone();
            for dy in 0..h {
                for dx in 0..w {
                    let sx = dx as i32 - x;
                    let sy = dy as i32 - y;
                    if sx >= 0 && sy >= 0 && sx < 134 && sy < 67 {
                        let src = (sy as usize * 134 + sx as usize) * 4;
                        let dst = (dy as usize * w as usize + dx as usize) * 4;
                        expected.data_mut()[dst..dst + 4].copy_from_slice(&full.data()[src..src + 4]);
                    }
                }
            }
            assert!(view.paint_visible_checkpoint(&mut actual, x, y, 1.333));
            assert_eq!(actual.data(), expected.data());
        }
        view.navigation_paint_started = Some(Instant::now());
        let mut target = Pixmap::new(20, 20).unwrap();
        let before = target.data().to_vec();
        assert!(!view.paint_visible_checkpoint(&mut target, 21, 0, 1.333));
        assert_eq!(target.data(), before);
        assert!(view.navigation_paint_started.is_some());
        release();
    }

    #[test]
    fn browser_view_visible_checkpoint_stale_fences_leave_target_untouched() {
        for change in 0..10 {
            let (mut view, release) = paused_browser_checkpoint(crate::types::Display::Block, false, 1.0, 0.0);
            assert!(view.update_streamed_frame_before_paint());
            let mut target = Pixmap::new(100, 50).unwrap();
            assert!(view.paint_visible_checkpoint(&mut target, 0, 0, 1.0));
            view.navigation_paint_started = Some(Instant::now());
            let before = target.data().to_vec();
            let frame = view.stream_frame.as_mut().unwrap();
            match change {
                0 => frame.doc.root.children[0].children[2].text.push_str(" changed"),
                1 => Arc::make_mut(&mut frame.doc.root.children[0].children[0].style).text.color = crate::Color::rgb(1, 2, 3),
                2 => frame.doc.root.children[0].children[0].image_data = Some(Arc::new(vec![0; 4])),
                3 => frame.doc.scroll_y = 1.0,
                4 => { view.width += 1.0; frame.set_viewport(view.width, view.height); }
                5 => frame.doc.layout_generation += 1,
                6 => view.renderer.font_system = crate::layout::inline_layout::cache_test_font_system(true),
                7 => frame.set_visible_geometry_consumer_enabled(false),
                8 => { frame.set_device_pixel_ratio(2.0); }
                _ => view.stream_frame = Some(crate::frame::tests::browser_checkpoint_fixture(crate::types::Display::Block)),
            }
            assert!(!view.paint_visible_checkpoint(&mut target, 0, 0, 1.0), "fence {change}");
            assert_eq!(target.data(), before, "fence {change}");
            assert!(view.checkpoint_paint.is_none());
            assert!(view.navigation_paint_started.is_some());
            release();
        }
    }

    #[test]
    fn browser_view_visible_checkpoint_paint_context_rebuild_and_consumer_disable() {
        let (mut view, release) = paused_browser_checkpoint(crate::types::Display::Block, false, 1.0, 0.0);
        view.update_streamed_frame_before_paint();
        let mut target = Pixmap::new(100, 50).unwrap();
        assert!(view.paint_visible_checkpoint(&mut target, 0, 0, 1.0));
        assert_eq!(view.checkpoint_recordings, 1);
        for change in 0..5 {
            let frame = view.stream_frame.as_mut().unwrap();
            match change {
                0 => frame.doc.hovered_box = 7,
                1 => frame.doc.active_box = 7,
                2 => { frame.doc.visited_urls.insert("https://example.test/".into()); }
                3 => frame.doc.base_url = "https://example.test/".into(),
                _ => {
                    assert!(frame.doc.visited_urls.remove("https://example.test/"));
                    frame.doc.visited_urls.insert("https://other.example.test/".into());
                    assert_eq!(frame.doc.visited_urls.len(), 1);
                }
            }
            assert!(view.paint_visible_checkpoint(&mut target, 0, 0, 1.0));
            let frame = view.stream_frame.as_ref().unwrap();
            let cached = view.checkpoint_paint.as_ref().unwrap();
            assert_eq!(cached.context.hovered, frame.doc.hovered_box);
            assert_eq!(cached.context.active, frame.doc.active_box);
            assert_eq!(cached.context.visited, frame.doc.visited_urls);
            assert_eq!(cached.context.base_url, frame.doc.base_url);
            assert_eq!(view.checkpoint_recordings, change + 2);
            let context_url = cached.context.base_url.as_ptr();
            let pixels = target.data().to_vec();
            view.set_retained_pictures_native(false);
            assert!(view.paint_visible_checkpoint(&mut target, 0, 0, 1.0));
            assert_eq!(view.checkpoint_recordings, change + 2);
            assert_eq!(view.checkpoint_paint.as_ref().unwrap().context.base_url.as_ptr(), context_url);
            assert_eq!(target.data(), pixels);
        }
        view.set_retained_pictures_native(true);
        assert!(view.checkpoint_paint.is_none());
        assert!(view.stream_frame.as_ref().unwrap().visible_geometry_checkpoint().is_none());
        assert!(!view.paint_visible_checkpoint(&mut target, 0, 0, 1.0));
        release();
    }

    #[test]
    fn browser_view_visible_checkpoint_ack_once_then_full_commit_and_navigation_reset() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct Callbacks(Arc<[AtomicUsize; 2]>);
        impl crate::frame::EngineCallbacks for Callbacks {
            fn on_first_paint(&mut self) { self.0[0].fetch_add(1, Ordering::Relaxed); }
            fn on_layout_complete(&mut self, _: f32) { self.0[1].fetch_add(1, Ordering::Relaxed); }
        }
        let (mut view, release) = paused_browser_checkpoint(crate::types::Display::Block, false, 1.0, 0.0);
        let counts = Arc::new([AtomicUsize::new(0), AtomicUsize::new(0)]);
        view.stream_frame.as_mut().unwrap().set_callbacks(Callbacks(counts.clone()));
        assert!(view.update_streamed_frame_before_paint());
        assert_eq!(counts[0].load(Ordering::Relaxed), 0);
        let mut target = Pixmap::new(100, 50).unwrap();
        view.paint_into(&mut target, 0, 0, 1.0);
        view.paint_into(&mut target, 0, 0, 1.0);
        assert_eq!(counts[0].load(Ordering::Relaxed), 1);
        assert_eq!(counts[1].load(Ordering::Relaxed), 0);
        assert!(view.navigation_paint_started.is_none());
        release();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !view.stream_layout_committed {
            assert!(Instant::now() < deadline);
            view.update_streamed_frame_before_paint();
            std::thread::yield_now();
        }
        view.paint_into(&mut target, 0, 0, 1.0);
        assert_eq!(counts[0].load(Ordering::Relaxed), 1);
        assert_eq!(counts[1].load(Ordering::Relaxed), 1);
        assert!(view.checkpoint_paint.is_none());

        let (mut view, release) = paused_browser_checkpoint(crate::types::Display::Block, false, 1.0, 0.0);
        view.update_streamed_frame_before_paint();
        assert!(view.paint_visible_checkpoint(&mut target, 0, 0, 1.0));
        view.attach_document(crate::browser::BrowserDocument::new(crate::parse_html("<p>Replacement</p>")));
        assert!(view.checkpoint_paint.is_none());
        assert!(!view.paint_visible_checkpoint(&mut target, 0, 0, 1.0));
        release();
    }

    #[test]
    fn browser_view_visible_checkpoint_unsupported_consumers_remain_full_only() {
        for mode in 0..3 {
            let mut view = Box::new(BrowserView::new(100.0, 50.0, PageLoadOptions::default()));
            view.renderer.font_system = crate::layout::inline_layout::cache_test_font_system(false);
            view.stream_frame = Some(crate::frame::tests::browser_checkpoint_fixture(crate::types::Display::Block));
            view.stream_paint_ready = true;
            match mode {
                0 => {}
                1 => { view.background_geometry_preparation = true; view.set_retained_pictures_native(true); }
                _ => { view.background_geometry_preparation = true; view.renderer.zoom = 1.25; }
            }
            view.wire_streamed_font_resources();
            let mut target = Pixmap::new(100, 50).unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            while !view.stream_layout_committed {
                assert!(Instant::now() < deadline);
                view.update_streamed_frame_before_paint();
                assert!(view.stream_frame.as_ref().unwrap().visible_geometry_checkpoint().is_none());
                assert!(!view.paint_visible_checkpoint(&mut target, 0, 0, 1.0));
                std::thread::yield_now();
            }
            assert!(view.checkpoint_paint.is_none());
        }
    }

    #[test]
    fn download_activation_is_separate_from_navigation_and_respects_sandbox() {
        let mut doc = crate::parse_html("<a id=save href='/image.png?q=1' download='image.png'><span id=child>Save</span></a>");
        doc.base_url = "https://example.com/view".into();
        let child = doc.get_element_by_id("child").unwrap();
        let mut view = BrowserView::new(320.0, 200.0, PageLoadOptions::default());
        view.url = doc.base_url.clone();
        view.attach_document(crate::browser::BrowserDocument::new(doc));
        view.handle_activation_target(child, None);
        assert_eq!(view.take_download_request(), Some(("https://example.com/image.png?q=1".into(), Some("image.png".into()))));
        assert!(view.take_download_request().is_none());
        assert_eq!(view.url(), "https://example.com/view");
        assert!(view.document().unwrap().navigation_url.is_none());
        view.embedded_sandbox.downloads = true;
        view.handle_activation_target(child, None);
        assert!(view.take_download_request().is_none());
        assert!(view.document().unwrap().navigation_url.is_none());
    }

    #[test]
    fn download_origin_check_cannot_be_changed_by_a_base_element() {
        assert!(download_same_origin("https://example.com/file", "https://example.com/view"));
        for target in ["https://other.example/file", "http://example.com/file", "file:///etc/passwd", "javascript:alert(1)", "data:text/plain,x"] {
            assert!(!download_same_origin(target, "https://example.com/view"));
        }
    }
    use crate::types::collect_form_data_for_form;

    #[test]
    fn unchanged_inspect_mode_does_not_layout_or_wake() {
        let html = "<style>#target{width:40px;height:20px}</style><div id=target></div>";
        for streamed in [false, true] {
            let mut view = BrowserView::new(320.0, 200.0, PageLoadOptions::default());
            if streamed {
                let mut frame = EngineFrame::empty(320.0, 200.0);
                frame.load_html(html);
                view.stream_frame = Some(frame);
                view.stream_paint_ready = true;
                view.stream_needs_layout = true;
                view.update_streamed_frame_before_paint();
            } else {
                view.attach_document(crate::browser::BrowserDocument::new(crate::parse_html(html)));
            }
            let wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let wake_count = wakes.clone();
            view.set_wake_callback(move || {
                wake_count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            });
            for on in [false, true, false] {
                if view.document().unwrap().stylesheet.inspect_mode != on {
                    let generation = view.document().unwrap().layout_generation;
                    assert!(view.set_inspect_mode(on));
                    let doc = view.document().unwrap();
                    assert_eq!(doc.stylesheet.inspect_mode, on);
                    if on {
                        assert!(doc.layout_generation > generation);
                        let target = doc.get_element_by_id("target").unwrap();
                        assert!(!doc.get_node(target).unwrap().matched_rules.is_empty());
                    } else {
                        assert_eq!(doc.layout_generation, generation);
                        crate::types::Document::walk_all(&doc.root, &mut |node| {
                            assert!(node.matched_rules.is_empty());
                            assert_eq!(node.matched_rules.capacity(), 0);
                        });
                    }
                }
                let generation = view.document().unwrap().layout_generation;
                let before = wakes.load(std::sync::atomic::Ordering::Relaxed);
                assert!(view.set_inspect_mode(on));
                let doc = view.document().unwrap();
                assert_eq!(doc.layout_generation, generation);
                assert!(!doc.style_dirty);
                assert_eq!(wakes.load(std::sync::atomic::Ordering::Relaxed), before);
            }
            // The no-op is not a substitute for consuming real style changes.
            view.document_mut().unwrap().style_dirty = true;
            let generation = view.document().unwrap().layout_generation;
            assert!(view.set_inspect_mode(false));
            assert!(view.document().unwrap().style_dirty);
            assert_eq!(view.document().unwrap().layout_generation, generation);
            view.layout_active();
            assert!(!view.document().unwrap().style_dirty);
        }
        let mut empty = BrowserView::new(320.0, 200.0, PageLoadOptions::default());
        assert!(!empty.set_inspect_mode(false));
    }

    #[test]
    fn inspector_deferred_open_and_resize_share_one_layout() {
        let mut view = BrowserView::new(800.0, 600.0, PageLoadOptions::default());
        view.attach_document(crate::browser::BrowserDocument::new(crate::parse_html(
            "<style>#target{color:red}</style><div id=target>Target</div>")));
        let generation = view.document().unwrap().layout_generation;
        assert!(view.set_inspect_mode_deferred(true));
        view.resize_deferred(520.0, 600.0);
        assert_eq!(view.document().unwrap().layout_generation, generation);
        assert!(view.interaction_layout_pending);
        view.layout_active();
        let doc = view.document().unwrap();
        assert!(doc.layout_generation > generation);
        assert!(!doc.get_node(doc.get_element_by_id("target").unwrap()).unwrap().matched_rules.is_empty());
    }

    #[test]
    fn inspector_edits_use_cssom_validation_and_invalidation() {
        let mut view = BrowserView::new(800.0, 600.0, PageLoadOptions::default());
        view.attach_document(crate::browser::BrowserDocument::new(crate::parse_html(
            "<style>#target{width:40px;height:20px}</style><div id=target>Target</div>")));
        view.layout_active();
        let target = view.document().unwrap().get_element_by_id("target").unwrap();
        assert!(view.edit_inspected_node(target, "width", "120px !important", false, false).is_ok());
        assert!(view.interaction_layout_pending);
        view.layout_active();
        assert_eq!(view.document().unwrap().get_node(target).unwrap().layout.content_rect.w, 120.0);
        assert!(view.edit_inspected_node(target, "width", "not-a-width", false, false).is_err());
        assert_eq!(view.document().unwrap().get_node(target).unwrap().layout.content_rect.w, 120.0);
        assert!(view.edit_inspected_node(target, "width", "", false, true).is_ok());
        view.layout_active();
        assert_eq!(view.document().unwrap().get_node(target).unwrap().layout.content_rect.w, 40.0);
        assert!(view.edit_inspected_node(target, "data-example", "updated", true, false).is_ok());
        assert_eq!(view.document().unwrap().get_attribute(target, "data-example").as_deref(), Some("updated"));
        assert!(view.edit_inspected_node(target, "data-example", "", true, true).is_ok());
        assert!(view.document().unwrap().get_attribute(target, "data-example").is_none());
    }

    #[test]
    fn inspector_picker_uses_scrolled_transformed_geometry_without_page_input() {
        let mut view = BrowserView::new(800.0, 600.0, PageLoadOptions::default());
        view.attach_document(crate::browser::BrowserDocument::new(crate::parse_html(
            "<style>body{height:2000px}#target{position:absolute;left:40px;top:140px;width:80px;height:30px;transform:translate(20px,10px)}</style><button id=target>Text</button>")));
        view.layout_active();
        let target = view.document().unwrap().get_element_by_id("target").unwrap();
        view.document_mut().unwrap().scroll_y = 80.0;
        let rect = view.document().unwrap().get_bounding_client_rect(target).unwrap();
        let point = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
        let generation = view.document().unwrap().layout_generation;
        assert_eq!(view.inspector_node_at(point.0, point.1), Some(target));
        assert_eq!(view.document().unwrap().focused_box, 0);
        assert_eq!(view.document().unwrap().active_box, 0);
        assert_eq!(view.document().unwrap().layout_generation, generation);
        view.set_visual_zoom(2.0, Some((0.0, 0.0)));
        assert_eq!(view.inspector_node_at(point.0 * 2.0, point.1 * 2.0), Some(target));
    }

    #[test]
    fn fractional_viewport_resize_updates_media_in_both_document_modes() {
        let html = "<style>body{margin:0}#marker{width:10px;height:10px}@media(min-width:768.25px){#marker{width:20px}}@media(min-height:300.25px){#marker{height:30px}}</style><div id=marker></div>";
        for streamed in [false, true] {
            let mut view = BrowserView::new(768.0, 300.0, PageLoadOptions::default());
            if streamed {
                let mut frame = EngineFrame::empty(768.0, 300.0);
                frame.load_html(html);
                view.stream_frame = Some(frame);
                view.stream_paint_ready = true;
                view.stream_needs_layout = true;
                view.update_streamed_frame_before_paint();
            } else {
                view.attach_document(crate::browser::BrowserDocument::new(crate::parse_html(html)));
            }
            for (width, height) in [(768.25, 300.25), (768.5, 300.0),
                (768.0, 300.5), (768.75, 300.5)] {
                view.resize(width, height);
                let doc = view.document().unwrap();
                assert_eq!((doc.viewport_w, doc.viewport_h), (width, height), "streamed={streamed}");
                let marker = doc.get_node(doc.get_element_by_id("marker").unwrap()).unwrap();
                assert_eq!(marker.layout.content_rect.w, if width >= 768.25 { 20.0 } else { 10.0 });
                assert_eq!(marker.layout.content_rect.h, if height >= 300.25 { 30.0 } else { 10.0 });
            }
            let generation = view.document().unwrap().layout_generation;
            view.resize(view.width, view.height);
            assert_eq!(view.document().unwrap().layout_generation, generation);
        }
    }

    #[test]
    fn fractional_viewport_resize_updates_sheet_media_and_percentage_geometry() {
        let html = "<style>body{margin:0}#marker{width:100%;height:100vh;background:blue}</style><style media='(max-height:300.125px)'>#marker{background:red}</style><div id=marker></div>";
        for streamed in [false, true] {
            let mut view = BrowserView::new(768.0, 300.0, PageLoadOptions::default());
            if streamed {
                let mut frame = EngineFrame::empty(768.0, 300.0);
                frame.load_html(html);
                view.stream_frame = Some(frame);
                view.stream_paint_ready = true;
                view.stream_needs_layout = true;
                view.update_streamed_frame_before_paint();
            } else {
                view.attach_document(crate::browser::BrowserDocument::new(crate::parse_html(html)));
            }
            for (width, height) in [(768.005, 300.0), (768.25, 300.25), (768.0, 300.0)] {
                view.resize(width, height);
                let doc = view.document().unwrap();
                let marker = doc.get_node(doc.get_element_by_id("marker").unwrap()).unwrap();
                assert!((marker.layout.content_rect.w - width).abs() < 0.001,
                    "streamed={streamed}, width={width}: {:?}", marker.layout.content_rect);
                assert!((marker.layout.content_rect.h - height).abs() < 0.001);
                let expected = if height <= 300.125 { crate::Color::rgb(255, 0, 0) }
                    else { crate::Color::rgb(0, 0, 255) };
                assert_eq!(marker.style.background.background_color, expected, "streamed={streamed}, height={height}");
            }
        }
    }

    #[test]
    fn resized_multiline_heading_matches_fresh_pixels_at_device_scales() {
        let html = "<!doctype html><style>body{margin:24px;background:white;font:20px/32px Arial,sans-serif}h1{font-size:40px}p{margin:20px 0}</style><h1>Direct counter overrides</h1><p>Resize keeps the heading and text visible.</p>";
        for streamed in [false, true] {
            for scale in [1.0_f32, 1.25, 2.0] {
                let mut view = BrowserView::new(900.0, 300.0, PageLoadOptions::default());
                if streamed {
                    let mut frame = EngineFrame::empty(900.0, 300.0);
                    frame.load_html(html);
                    view.stream_frame = Some(frame);
                    view.stream_paint_ready = true;
                    view.stream_needs_layout = true;
                    view.update_streamed_frame_before_paint();
                } else {
                    view.attach_document(crate::browser::BrowserDocument::new(crate::parse_html(html)));
                }
                let offset = (80.0 * scale) as i32;
                let mut target = Pixmap::new((900.0 * scale).ceil() as u32,
                    (380.0 * scale).ceil() as u32).unwrap();
                view.paint_into(&mut target, 0, offset, scale);
                for width in [500.0_f32, 900.0, 350.0] {
                    view.resize(width, 300.0);
                    view.paint_into(&mut target, 0, offset, scale);
                    let mut reference = EngineFrame::empty(width, 300.0);
                    reference.engine.font_system = Some(&mut view.renderer.font_system);
                    reference.doc = crate::parse_html(html);
                    reference.set_device_pixel_ratio(scale);
                    reference.update_frame();
                    let mut expected = Pixmap::new((width * scale).ceil() as u32,
                        (300.0 * scale).ceil() as u32).unwrap();
                    view.renderer.invalidate_display_list();
                    view.renderer.render(&mut reference.doc, &mut expected, scale);
                    for y in 0..expected.height() {
                        let actual_start = ((y + offset as u32) * target.width()) as usize * 4;
                        let expected_start = (y * expected.width()) as usize * 4;
                        let length = expected.width() as usize * 4;
                        let difference = target.data()[actual_start..actual_start + length]
                            .chunks_exact(4).zip(expected.data()[expected_start..expected_start + length].chunks_exact(4))
                            .position(|(actual, expected)| actual != expected);
                        assert_eq!(difference, None,
                            "resized row {y}: width={width}, scale={scale}, streamed={streamed}");
                    }
                }
            }
        }
    }

    #[test]
    fn system_font_commit_matches_fresh_streamed_and_attached_geometry() {
        let html = "<style>body{margin:0}p{font:20px/24px 'Completed Baseline','Rune Cache Fixture'}</style><p id=text>WWii 123 WWii</p>";
        for streamed in [false, true] {
            let renderer = Renderer::from_font_system(
                crate::layout::inline_layout::cache_test_font_system(true),
            );
            let mut view = BrowserView::with_renderer(
                320.0, 240.0, PageLoadOptions::default(), renderer,
            );
            view.renderer.use_tiles = false;
            if streamed {
                let mut frame = EngineFrame::empty(320.0, 240.0);
                frame.load_html(html);
                view.stream_frame = Some(frame);
                view.stream_paint_ready = true;
                view.stream_needs_layout = true;
                view.update_streamed_frame_before_paint();
            } else {
                view.attach_document(crate::browser::BrowserDocument::new(crate::parse_html(html)));
            }
            let generation = view.active_doc().unwrap().layout_generation;
            let text_id = view.active_doc().unwrap().get_element_by_id("text").unwrap();
            let before = view.active_doc().unwrap().get_box_by_id(text_id)
                .unwrap().layout.line_cache[0].width;
            let css_ids: Vec<_> = view.renderer.font_system.db().faces().map(|face| face.id).collect();
            assert!(view.renderer.layout_engine().load_font_face_bytes_for_page(
                &crate::css::FontFaceDecl {
                    family: "Completed Baseline".into(), ..Default::default()
                },
                include_bytes!("tests/fixtures/fonts/roboto-v20-latin-regular.eot").to_vec(),
                "https://example.test/",
            ));
            view.commit_system_font_change();
            assert_eq!(view.active_doc().unwrap().layout_generation, generation + 1);
            for id in css_ids {
                assert!(view.renderer.font_system.db().face(id).is_some());
            }
            // Build fresh geometry on the exact live DB without a constructor
            // or cache clear between the installed batch and the comparison.
            let mut reference = EngineFrame::empty(320.0, 240.0);
            reference.engine.font_system = Some(&mut view.renderer.font_system);
            reference.doc = crate::parse_html(html);
            reference.update_frame();
            {
                let actual = view.active_doc().unwrap();
                let expected = &reference.doc;
                let reference_id = expected.get_element_by_id("text").unwrap();
                let lines = &actual.get_box_by_id(text_id).unwrap().layout.line_cache;
                let reference_lines = &expected.get_box_by_id(reference_id).unwrap().layout.line_cache;
                assert_ne!(lines[0].width, before);
                assert_eq!(lines.len(), reference_lines.len());
                for (line, expected) in lines.iter().zip(reference_lines) {
                    assert_eq!(line.width, expected.width);
                    assert_eq!(line.char_x, expected.char_x);
                }
            }
            let mut actual = Pixmap::new(320, 240).unwrap();
            let mut expected = Pixmap::new(320, 240).unwrap();
            view.paint_into(&mut actual, 0, 0, 1.0);
            view.renderer.invalidate_display_list();
            view.renderer.render(&mut reference.doc, &mut expected, 1.0);
            let first_difference = actual.data().chunks_exact(4)
                .zip(expected.data().chunks_exact(4))
                .position(|(pixel, reference)| pixel != reference);
            assert_eq!(first_difference, None, "first differing pixel; streamed={streamed}");
        }
    }

    #[test]
    fn streaming_font_constructor_uses_ready_baseline_without_repeat_reflow() {
        let _complete = Renderer::new();
        let mut view = BrowserView::new_streaming_fonts(320.0, 240.0, PageLoadOptions::default());
        assert!(!view.renderer.font_system.db().is_empty());
        view.attach_document(crate::browser::BrowserDocument::new(crate::parse_html("<p>Ready fonts</p>")));
        let generation = view.active_doc().unwrap().layout_generation;
        assert!(!view.refresh_system_fonts());
        assert_eq!(view.active_doc().unwrap().layout_generation, generation);
    }

    #[test]
    fn prepared_navigation_fetches_once_before_renderer_construction() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}/prepared", listener.local_addr().unwrap());
        let (seen_tx, seen_rx) = mpsc::channel();
        let server = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(Instant::now() < deadline, "request was not started");
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    Err(error) => panic!("accept failed: {error}"),
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = [0; 4096];
            assert!(stream.read(&mut request).unwrap() > 0);
            seen_tx.send(()).unwrap();
            let html = "<title>Prepared</title><p>one request</p>";
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
                html.len()
            )
            .unwrap();
            stream.flush().unwrap();
            let deadline = Instant::now() + Duration::from_millis(200);
            while Instant::now() < deadline {
                assert!(listener.accept().is_err(), "duplicate document request");
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        // No BrowserView or Renderer exists when the request reaches the server.
        let prepared = prepare_browser_navigation(url, PageLoadOptions::default(), None);
        seen_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let mut view = BrowserView::new(320.0, 200.0, PageLoadOptions::default());
        view.adopt_prepared_navigation(prepared, Some(1));
        let deadline = Instant::now() + Duration::from_secs(5);
        while view.loading && Instant::now() < deadline {
            view.poll();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(!view.loading);
        assert_eq!(view.title, "Prepared");
        assert_eq!(view.current_history_id, Some(1));
        server.join().unwrap();
    }

    #[test]
    fn prepared_navigation_cookies_survive_later_normal_navigation() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (request_tx, request_rx) = mpsc::channel();
        let server = std::thread::spawn(move || {
            for index in 0..2 {
                let deadline = Instant::now() + Duration::from_secs(10);
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            assert!(Instant::now() < deadline, "missing request {index}");
                            std::thread::sleep(Duration::from_millis(1));
                        }
                        Err(error) => panic!("accept failed: {error}"),
                    }
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut request = Vec::new();
                let mut buffer = [0; 1024];
                while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                    let count = stream.read(&mut buffer).unwrap();
                    assert!(count > 0 && request.len() + count <= 16 * 1024);
                    request.extend_from_slice(&buffer[..count]);
                }
                request_tx
                    .send(String::from_utf8(request).unwrap())
                    .unwrap();
                let cookie = if index == 0 {
                    "Set-Cookie: prepared_session=kept; Path=/\r\n"
                } else {
                    ""
                };
                let html = "<title>Cookie page</title>";
                write!(stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n{cookie}Connection: close\r\n\r\n{html}",
                    html.len(),
                ).unwrap();
                stream.flush().unwrap();
            }
        });
        let mut request_options = PageLoadOptions::default();
        request_options.request_method = "POST".into();
        request_options.request_body = Some(b"initial=1".to_vec());
        request_options.request_content_type = Some("application/x-www-form-urlencoded".into());
        let prepared = prepare_browser_navigation(format!("{base}/initial"), request_options, None);
        let prepared_jar = prepared.options.cookie_jar.clone().unwrap();
        let mut view = BrowserView::new(320.0, 200.0, PageLoadOptions::default());
        assert!(!Arc::ptr_eq(
            view.options.cookie_jar.as_ref().unwrap(),
            &prepared_jar
        ));
        view.adopt_prepared_navigation(prepared, Some(1));
        assert!(Arc::ptr_eq(
            view.options.cookie_jar.as_ref().unwrap(),
            &prepared_jar
        ));
        assert_eq!(view.options.request_method, "GET");
        assert!(view.options.request_body.is_none());
        assert!(view.options.request_content_type.is_none());
        let deadline = Instant::now() + Duration::from_secs(10);
        while view.loading && Instant::now() < deadline {
            view.poll();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(!view.loading);
        assert!(
            request_rx
                .recv_timeout(Duration::from_secs(1))
                .unwrap()
                .starts_with("POST /initial ")
        );
        view.navigate(format!("{base}/later"));
        let deadline = Instant::now() + Duration::from_secs(10);
        while view.loading && Instant::now() < deadline {
            view.poll();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(!view.loading);
        let later = request_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(later.starts_with("GET /later "));
        assert!(
            later.to_ascii_lowercase().lines().any(|line| {
                line.starts_with("cookie:") && line.contains("prepared_session=kept")
            }),
            "later request lost the prepared response cookie: {later}"
        );
        server.join().unwrap();
    }

    #[test]
    fn prepared_parser_worker_paints_canvas_while_body_is_withheld() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/canvas", listener.local_addr().unwrap());
        let (release_tx, release_rx) = mpsc::channel();
        let prefix = "<!doctype html><html><head><title>Canvas ready</title><style>:root{--canvas:#123}html{background:var(--canvas)}head{display:block;color:red}</style><!--Hidden head text-->";
        let tail = "</head><body><p id=body>Body ready</p></body></html>";
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut request = [0; 4096];
            socket.read(&mut request).unwrap();
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{prefix}", prefix.len() + tail.len()).unwrap();
            socket.flush().unwrap();
            release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            socket.write_all(tail.as_bytes()).unwrap();
        });
        let mut view = BrowserView::new(160.0, 100.0, PageLoadOptions::default());
        view.adopt_prepared_navigation(prepare_browser_navigation(url, PageLoadOptions::default(), None), None);
        view.navigation_paint_started = Some(Instant::now());
        let deadline = Instant::now() + Duration::from_secs(4);
        while view.stream_canvas_color != Some(crate::Color::rgb(17, 34, 51)) && Instant::now() < deadline {
            view.drive_headless_idle();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(view.stream_canvas_color, Some(crate::Color::rgb(17, 34, 51)));
        assert_eq!(view.title, "Canvas ready");
        assert!(view.loading);
        assert!(!view.stream_paint_ready);
        assert!(!view.stream_layout_committed);
        assert!(view.active_doc().unwrap().query_selector("body").is_none());
        let mut target = Pixmap::new(160, 100).unwrap();
        view.paint_into(&mut target, 0, 0, 1.0);
        assert!(target.data().chunks_exact(4).all(|pixel| pixel == [17, 34, 51, 255]));
        assert!(view.navigation_paint_started.is_some());
        assert!(!view.handle_mouse_move(10.0, 10.0));
        assert!(!view.handle_mouse_button(HtmlEventType::MouseDown, 10.0, 10.0, 0));
        assert_eq!(view.cursor_at(10.0, 10.0), CSSCursor::Auto);
        assert_eq!(view.active_doc().unwrap().hovered_box, 0);
        release_tx.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while view.loading && Instant::now() < deadline {
            view.drive_headless_idle();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(!view.loading);
        assert!(view.stream_paint_ready);
        assert!(view.stream_layout_committed);
        let generation = view.active_doc().unwrap().layout_generation;
        view.paint_into(&mut target, 0, 0, 1.0);
        assert_eq!(view.active_doc().unwrap().layout_generation, generation,
            "paint must reuse the body's idle preparation");
        assert!(view.navigation_paint_started.is_none());
        server.join().unwrap();
    }

    #[test]
    fn prepared_parser_worker_publishes_body_while_download_waits_for_eof() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/early", listener.local_addr().unwrap());
        let (release_tx, release_rx) = mpsc::channel();
        let prefix = "<head><title>Early</title><style>body{margin:0;background:#123;min-height:200px}</style></head><body><p id=early>Useful body</p>";
        let tail = "<p id=late>Tail</p></body>";
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut request = [0; 4096];
            socket.read(&mut request).unwrap();
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{prefix}", prefix.len() + tail.len()).unwrap();
            socket.flush().unwrap();
            release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            socket.write_all(tail.as_bytes()).unwrap();
        });
        let mut view = BrowserView::new(320.0, 200.0, PageLoadOptions::default());
        view.adopt_prepared_navigation(prepare_browser_navigation(url.clone(), PageLoadOptions::default(), None), None);
        let deadline = Instant::now() + Duration::from_secs(4);
        while !view.active_doc().is_some_and(|doc| doc.get_element_by_id("early").is_some())
            && Instant::now() < deadline
        {
            view.poll();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(view.loading, "body must publish before EOF completion");
        assert!(view.stream_paint_ready);
        assert_eq!(view.streamed_html_len, prefix.len());
        assert!(view.active_doc().unwrap().get_element_by_id("early").is_some());
        assert!(view.active_doc().unwrap().get_element_by_id("late").is_none());
        assert_eq!(view.title, "Early");
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            view.drive_headless_idle();
            if !view.active_doc().unwrap().has_pending_async_inline_stylesheets() {
                break;
            }
            assert!(Instant::now() < deadline, "ready head CSS must apply before EOF");
            std::thread::sleep(Duration::from_millis(1));
        }
        {
            let doc = view.active_doc().unwrap();
            assert_eq!(doc.title, "Early");
            let body = doc.query_selector("body").unwrap();
            assert_eq!(doc.get_node(body).unwrap().style.background.background_color, crate::Color::rgb(17, 34, 51));
            let early = doc.get_node(doc.get_element_by_id("early").unwrap()).unwrap();
            assert_eq!(crate::dom::get_text_content(early), "Useful body");
            assert!(early.layout.border_rect.h > 0.0);
        }
        let mut first_paint = Pixmap::new(320, 200).unwrap();
        view.paint_into(&mut first_paint, 0, 0, 1.0);
        let background_pixel = (150 * 320 + 250) * 4;
        assert_eq!(&first_paint.data()[background_pixel..background_pixel + 4], &[17, 34, 51, 255]);
        assert!(view.loading, "background, title and body must apply before EOF is released");
        release_tx.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while view.loading && Instant::now() < deadline {
            view.poll();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(!view.loading);
        assert_eq!(view.streamed_html_len, prefix.len() + tail.len());
        assert!(view.active_doc().unwrap().get_element_by_id("late").is_some());
        server.join().unwrap();
    }

    #[test]
    fn prepared_byte_progress_does_not_request_layout_or_wake() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let base = "about:byte-progress";
        let prefix = "<body><p id=ready>Ready</p>";
        let mut parser = crate::StreamingParser::new(base);
        let mut view = BrowserView::new(160.0, 100.0, PageLoadOptions::default());
        assert!(view.feed_preparsed_chunk(base, prefix.len(), &parser.feed_str(prefix)));
        let mut target = Pixmap::new(160, 100).unwrap();
        view.paint_into(&mut target, 0, 0, 1.0);
        view.poll();
        let generation = view.active_doc().unwrap().layout_generation;
        let scans = view.embedded_discovery_scans;
        let wakes = Arc::new(AtomicUsize::new(0));
        let observed = wakes.clone();
        view.set_wake_callback(move || { observed.fetch_add(1, Ordering::Relaxed); });
        for _ in 0..3 {
            view.tx.send(BrowserViewLoadResult::ParsedChunk {
                load_id: view.load_id, url: base.into(), source_bytes: 256, mutations: Vec::new(),
            }).unwrap();
            assert!(!view.poll());
            assert!(!view.stream_needs_layout);
            assert!(!view.active_doc().unwrap().style_dirty);
            assert_eq!(view.active_doc().unwrap().layout_generation, generation);
            assert_eq!(view.embedded_discovery_scans, scans);
        }
        assert_eq!(view.streamed_html_len, prefix.len() + 768);
        assert_eq!(wakes.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn prepared_empty_document_completion_retains_byte_progress() {
        let mut view = BrowserView::new(160.0, 100.0, PageLoadOptions::default());
        assert!(!view.feed_preparsed_chunk("about:empty", 7, &[]));
        assert!(view.stream_frame.is_none());
        view.loading = true;
        view.tx.send(BrowserViewLoadResult::ParsedComplete {
            load_id: view.load_id, url: "about:empty".into(), source_bytes: 11, mutations: Vec::new(),
        }).unwrap();
        assert!(view.poll());
        assert!(!view.loading);
        assert_eq!(view.streamed_html_len, 18);
        assert!(view.active_doc().is_some());
        assert!(view.stream_paint_ready);
    }

    #[test]
    fn prepared_redirected_empty_document_uses_final_base_url() {
        let (tx, rx) = mpsc::sync_channel(2);
        let mut view = BrowserView::new(160.0, 100.0, PageLoadOptions::default());
        view.adopt_prepared_navigation(PreparedBrowserNavigation {
            url: "about:requested".into(), options: PageLoadOptions::default(),
            rx: rx.into(), profile_started: None,
        }, None);
        tx.send(ParsedPageLoadEvent::Complete {
            url: "about:final".into(), source_bytes: 19, mutations: Vec::new(),
        }).unwrap();
        assert!(view.poll());
        assert!(!view.loading);
        assert_eq!(view.url, "about:final");
        assert_eq!(view.active_doc().unwrap().base_url, "about:final");
        assert_eq!(view.streamed_html_len, 19);
    }

    #[test]
    fn prepared_navigation_replacement_drops_old_generation() {
        fn prepared(url: &str) -> (PreparedBrowserNavigation, mpsc::SyncSender<ParsedPageLoadEvent>) {
            let (tx, rx) = mpsc::sync_channel(2);
            (
                PreparedBrowserNavigation {
                    url: url.into(),
                    options: PageLoadOptions::default(),
                    rx: rx.into(),
                    profile_started: None,
                },
                tx,
            )
        }
        let mut view = BrowserView::new(320.0, 200.0, PageLoadOptions::default());
        let (a, a_tx) = prepared("about:a");
        view.adopt_prepared_navigation(a, Some(1));
        let a_id = view.load_id;
        a_tx.send(PageLoadEvent::Chunk {
            url: "about:a".into(),
            html: "<title>Old A</title>".into(),
        }.into())
        .unwrap();
        let (b, b_tx) = prepared("about:b");
        view.adopt_prepared_navigation(b, Some(2));
        assert_ne!(view.load_id, a_id);
        assert!(
            a_tx.send(PageLoadEvent::Complete {
                url: "about:a".into(),
                html: String::new(),
            }.into())
            .is_err()
        );
        view.tx
            .send(BrowserViewLoadResult::Complete {
                load_id: a_id,
                url: "about:a".into(),
                html: String::new(),
            })
            .unwrap();
        b_tx.send(PageLoadEvent::Chunk {
            url: "about:b".into(),
            html: "<title>Current B</title>".into(),
        }.into())
        .unwrap();
        b_tx.send(PageLoadEvent::Complete {
            url: "about:b".into(),
            html: String::new(),
        }.into())
        .unwrap();
        view.poll();
        assert_eq!(view.url, "about:b");
        assert_eq!(view.title, "Current B");
        assert_eq!(view.current_history_id, Some(2));
        assert!(!view.loading);
    }

    #[test]
    fn prepared_navigation_preserves_history_and_restore_cancels_receiver() {
        let mut view = fragment_test_view();
        let original_url = view.url.clone();
        view.stream_frame.as_mut().unwrap().doc.scroll_y = 42.0;
        let (tx, rx) = mpsc::sync_channel::<ParsedPageLoadEvent>(2);
        view.adopt_prepared_navigation(
            PreparedBrowserNavigation {
                url: "about:prepared-history".into(),
                options: PageLoadOptions::default(),
                rx: rx.into(),
                profile_started: None,
            },
            Some(2),
        );
        assert_eq!(view.history_cache.len(), 1);
        assert_eq!(view.current_history_id, Some(2));
        view.navigate_history(original_url.clone(), 1, true);
        assert_eq!(view.url, original_url);
        assert_eq!(view.current_history_id, Some(1));
        assert_eq!(view.stream_frame.as_ref().unwrap().doc.scroll_y, 42.0);
        assert!(view.prepared_rx.is_none());
        assert!(
            tx.send(PageLoadEvent::Complete {
                url: "about:prepared-history".into(),
                html: String::new(),
            }.into())
            .is_err()
        );
        assert!(!view.loading);
    }

    #[test]
    fn browser_view_try_new_uses_ready_renderer_and_preserves_options() {
        // Synchronous construction publishes the baseline; try_new only reads it.
        let _sync = BrowserView::new(320.0, 200.0, PageLoadOptions::default());
        let mut options = PageLoadOptions::default();
        options.embedding_ancestors = vec!["https://parent.test/".into()];
        let ready = BrowserView::try_new(640.0, 400.0, options.clone()).unwrap();
        assert_eq!(ready.width, 640.0);
        assert_eq!(ready.height, 400.0);
        assert_eq!(
            ready.options.embedding_ancestors,
            options.embedding_ancestors
        );
        assert!(ready.prepared_rx.is_none());
        assert!(!ready.loading);
    }

    #[test]
    fn textarea_enter_reveals_caret_without_scrolling_the_page() {
        let doc = crate::parse_html(
            "<body style='margin:0'><textarea id=t style='width:250px;height:60px;font:20px/30px sans-serif'>a</textarea></body>",
        );
        let handle = crate::browser::BrowserDocument::new(doc);
        let mut view = BrowserView::new(400.0, 240.0, PageLoadOptions::default());
        view.attach_document(handle.clone());
        let id = handle.read().get_element_by_id("t").unwrap();
        let rect = handle.read().get_node(id).unwrap().layout.content_rect;
        for kind in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
            view.handle_mouse_button(kind, rect.x + 1.0, rect.y + 15.0, 0);
        }
        for _ in 0..6 {
            assert!(view.handle_key(HtmlEventType::KeyDown, 13, None, false, false, false, false));
        }
        assert!(view.native_caret_reveal_pending);
        let mut target = Pixmap::new(400, 240).unwrap();
        view.paint_into(&mut target, 0, 0, 1.0);
        let doc = handle.read();
        let node = doc.get_node(id).unwrap();
        assert!(node.layout.scroll_top > 0.0);
        assert!(
            (node.layout.scroll_top - (node.layout.scroll_height - node.layout.content_rect.h))
                .abs()
                < 1.0,
            "the trailing caret line must fit the content viewport: {:?}",
            node.layout
        );
        assert_eq!(doc.scroll_y, 0.0);
    }

    #[test]
    fn native_vertical_control_pointer_uses_painted_line_and_column() {
        let font = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("data/wpt/wpt/fonts/Ahem.ttf");
        if !font.is_file() {
            eprintln!("WPT Ahem fixture unavailable");
            return;
        }

        let controls = [
            ("horizontal-tb", "input", (25.0, 60.0), (45.0, 60.0), 1),
            ("vertical-lr", "input", (60.0, 25.0), (60.0, 45.0), 1),
            ("vertical-rl", "input", (60.0, 25.0), (60.0, 45.0), 1),
            ("sideways-lr", "input", (60.0, 95.0), (60.0, 75.0), 1),
            ("sideways-rl", "input", (60.0, 25.0), (60.0, 45.0), 1),
            ("vertical-lr", "textarea", (30.0, 25.0), (30.0, 45.0), 4),
            ("vertical-rl", "textarea", (90.0, 25.0), (90.0, 45.0), 4),
            ("sideways-lr", "textarea", (30.0, 95.0), (30.0, 75.0), 4),
            ("sideways-rl", "textarea", (90.0, 25.0), (90.0, 45.0), 4),
        ];
        let mut mismatches = Vec::new();
        for (mode, tag, start, end, offset) in controls {
            let control = if tag == "input" {
                "<input id=editor value='ABCD'>"
            } else {
                "<textarea id=editor>AB\nCDEF</textarea>"
            };
            let html = format!(
                "<!doctype html><style>body{{margin:0}} #editor{{display:block;appearance:none;
                 writing-mode:{mode};font:20px/1 Ahem;box-sizing:border-box;width:120px;height:120px;
                 margin:16px;padding:0;border:0;overflow:hidden;resize:none}}</style>{control}"
            );
            let document = crate::browser::BrowserDocument::new(crate::parse_html(&html));
            let mut view = BrowserView::new(240.0, 180.0, PageLoadOptions::default());
            view.renderer.font_system.db_mut().load_font_file(&font).unwrap();
            view.attach_document(document.clone());
            let mut pixels = Pixmap::new(240, 180).unwrap();
            view.paint_into(&mut pixels, 0, 0, 1.0);

            let id = document.read().get_element_by_id("editor").unwrap();
            let rect = document.read().get_node(id).unwrap().layout.content_rect;
            let start = (rect.x + start.0, rect.y + start.1);
            let end = (rect.x + end.0, rect.y + end.1);

            view.handle_mouse_button(HtmlEventType::MouseDown, start.0, start.1, 0);
            let caret = {
                let doc = document.read();
                (doc.selection_start(id), doc.selection_end(id))
            };
            view.handle_mouse_move(end.0, end.1);
            view.handle_mouse_button(HtmlEventType::MouseUp, end.0, end.1, 0);
            let doc = document.read();
            let drag = (doc.selection_start(id), doc.selection_end(id));
            let forward = doc.selection_direction(id) == Some("forward");
            let expected_caret = (Some(offset), Some(offset));
            let expected_drag = (Some(offset), Some(offset + 1));
            let matches = caret == expected_caret && drag == expected_drag && forward;
            eprintln!("{mode} {tag} caret {caret:?} expected {expected_caret:?}; drag {drag:?} expected {expected_drag:?}; forward {forward}");
            if !matches {
                mismatches.push((mode, tag));
            }
            assert_eq!((doc.scroll_x, doc.scroll_y), (0.0, 0.0));
        }
        assert!(mismatches.is_empty(), "mismatched controls: {mismatches:?}");
    }

    #[test]
    fn native_vertical_caret_bar_follows_the_painted_insertion_offset() {
        let ahem = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("data/wpt/wpt/fonts/Ahem.ttf");
        if !ahem.is_file() {
            eprintln!("WPT Ahem fixture unavailable");
            return;
        }

        let mut mismatches = Vec::new();
        for (mode, markup, position, physical_y) in [
            ("vertical-lr", "<input id=editor value=ABCD>", (60.0, 25.0), 20.0),
            ("vertical-rl", "<input id=editor value=ABCD>", (60.0, 25.0), 20.0),
            ("sideways-rl", "<input id=editor value=ABCD>", (60.0, 25.0), 20.0),
            ("sideways-lr", "<input id=editor value=ABCD>", (60.0, 95.0), 100.0),
            ("vertical-lr", "<textarea id=editor>AB\nCDEF</textarea>", (30.0, 25.0), 20.0),
            ("vertical-rl", "<textarea id=editor>AB\nCDEF</textarea>", (90.0, 25.0), 20.0),
            ("sideways-lr", "<input id=editor placeholder=ABCD>", (60.0, 115.0), 119.0),
        ] {
            for scale in [1.0, 2.0] {
                let css = format!(
                    "<!doctype html><style>body{{margin:0;background:white}} #editor{{display:block;
                     appearance:none;writing-mode:{mode};font:20px/1 Ahem;box-sizing:border-box;
                     width:120px;height:120px;margin:16px;padding:0;border:0;overflow:hidden;
                     resize:none;outline:0;color:black;caret-color:blue}}</style>{markup}"
                );
                let document = crate::browser::BrowserDocument::new(crate::parse_html(&css));
                let mut view = BrowserView::new(240.0, 180.0, PageLoadOptions::default());
                view.renderer.font_system.db_mut().load_font_file(&ahem).unwrap();
                view.attach_document(document.clone());
                let mut pixels = Pixmap::new((240.0 * scale) as u32, (180.0 * scale) as u32).unwrap();
                view.paint_into(&mut pixels, 0, 0, scale);
                let id = document.read().get_element_by_id("editor").unwrap();
                let rect = document.read().get_node(id).unwrap().layout.content_rect;
                for event in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
                    view.handle_mouse_button(event, rect.x + position.0, rect.y + position.1, 0);
                }
                view.paint_into(&mut pixels, 0, 0, scale);

                let mut bounds = None;
                for (at, pixel) in pixels.pixels().iter().enumerate() {
                    if pixel.red() < 64 && pixel.green() < 64 && pixel.blue() > 192 {
                        let x = at % pixels.width() as usize;
                        let y = at / pixels.width() as usize;
                        bounds = Some(bounds.map_or((x, y, x, y), |(l, t, r, b): (usize, usize, usize, usize)| {
                            (l.min(x), t.min(y), r.max(x), b.max(y))
                        }));
                    }
                }
                let ok = bounds.is_some_and(|(l, t, r, b)| {
                    let (l, t, r, b) = (l as f32 / scale, t as f32 / scale,
                        (r + 1) as f32 / scale, (b + 1) as f32 / scale);
                    r - l >= 15.0 && b - t <= 2.0 && (t - rect.y - physical_y).abs() <= 1.0
                        && l >= rect.x && r <= rect.right() && t >= rect.y && b <= rect.bottom()
                });
                eprintln!("{mode} {markup} DPR {scale}: bounds {bounds:?} from {rect:?}");
                if !ok {
                    mismatches.push((mode, markup, scale));
                }
            }
        }
        assert!(mismatches.is_empty(), "mismatched caret masks: {mismatches:?}");
    }

    #[test]
    fn native_vertical_caret_reveal_scrolls_the_editor_without_moving_the_viewport() {
        let ahem = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("data/wpt/wpt/fonts/Ahem.ttf");
        if !ahem.is_file() {
            eprintln!("WPT Ahem fixture unavailable");
            return;
        }

        let mut mismatches = Vec::new();
        for (control, expected_offset, scroll_x, scroll_y) in [
            ("<input id=editor value=ABCDEFGH>", 8, false, true),
            ("<textarea id=editor>AB\nCD\nEF\nGH\nIJ</textarea>", 14, true, false),
        ] {
            let html = format!(
                "<!doctype html><style>body{{margin:0;min-height:500px}} #editor{{display:block;
                 appearance:none; writing-mode:vertical-lr;font:20px/1 Ahem;box-sizing:border-box;
                 width:40px;height:60px;margin:16px;padding:0;border:0;overflow:hidden;
                 resize:none;caret-color:blue}}</style>{control}"
            );
            let doc = crate::browser::BrowserDocument::new(crate::parse_html(&html));
            let mut view = BrowserView::new(240.0, 180.0, PageLoadOptions::default());
            view.renderer.font_system.db_mut().load_font_file(&ahem).unwrap();
            view.attach_document(doc.clone());
            let mut pixels = Pixmap::new(240, 180).unwrap();
            view.paint_into(&mut pixels, 0, 0, 1.0);
            let id = doc.read().get_element_by_id("editor").unwrap();
            let rect = doc.read().get_node(id).unwrap().layout.content_rect;
            for event in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
                view.handle_mouse_button(event, rect.x + 10.0, rect.y + 5.0, 0);
            }
            let mac = cfg!(target_os = "macos");
            assert!(view.handle_key(HtmlEventType::KeyDown, 35, None, !mac, false, false, mac));
            view.paint_into(&mut pixels, 0, 0, 1.0);

            let doc = doc.read();
            let offset = doc.selection_end(id);
            let editor = doc.get_node(id).unwrap();
            let scroll = (editor.layout.scroll_left, editor.layout.scroll_top);
            let viewport = (doc.scroll_x, doc.scroll_y);
            eprintln!("{control} offset={offset:?} editor={scroll:?} viewport={viewport:?}");
            let matches = offset == Some(expected_offset) && (scroll.0 > 0.0) == scroll_x
                && (scroll.1 > 0.0) == scroll_y && viewport == (0.0, 0.0);
            if !matches {
                mismatches.push(control);
            }
        }
        assert!(mismatches.is_empty(), "mismatched reveal cases: {mismatches:?}");
    }

    #[test]
    fn native_signed_vertical_editor_reveals_the_caret_without_moving_the_viewport() {
        let ahem = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("data/wpt/wpt/fonts/Ahem.ttf");
        if !ahem.is_file() {
            eprintln!("WPT Ahem fixture unavailable");
            return;
        }
        let single = "<input id=editor value=ABCDEFGH>";
        let long = "<textarea id=editor wrap=off>ABCDEFGH</textarea>";
        let columns = "<textarea id=editor>AB\nCD\nEF\nGH\nIJ</textarea>";
        for (markup, flow, end_offset, extent, home_scroll, end_scroll, requested_scroll) in [
            (columns, "vertical-rl", 14, (100.0, 60.0), (0.0, 0.0), (-60.0, 0.0), Some((-60.0, 0.0))),
            (single, "sideways-lr", 8, (40.0, 160.0), (0.0, 0.0), (0.0, -100.0), None),
            (long, "vertical-lr;direction:rtl", 8, (40.0, 160.0), (0.0, -100.0), (0.0, 0.0), Some((0.0, -100.0))),
            (columns, "vertical-lr", 14, (100.0, 60.0), (0.0, 0.0), (60.0, 0.0), Some((60.0, 0.0))),
            (single, "vertical-lr", 8, (40.0, 60.0), (0.0, 0.0), (0.0, 101.5), None),
        ] {
            let html = format!("<!doctype html><style>body{{margin:0;min-height:500px}}
                #editor{{display:block;appearance:none;font:20px/1 Ahem;box-sizing:border-box;
                width:40px;height:60px;margin:16px;padding:0;border:0;outline:none;overflow:hidden;
                white-space:pre;resize:none;caret-color:blue;color:black;background:white;writing-mode:{flow}}}
                </style>{markup}");
            let doc = crate::browser::BrowserDocument::new(crate::parse_html(&html));
            let mut view = BrowserView::new(240.0, 180.0, PageLoadOptions::default());
            view.renderer.font_system.db_mut().load_font_file(&ahem).unwrap();
            view.attach_document(doc.clone());
            let mut pixels = Pixmap::new(240, 180).unwrap();
            view.paint_into(&mut pixels, 0, 0, 1.0);
            let id = doc.read().get_element_by_id("editor").unwrap();
            let rect = doc.read().get_node(id).unwrap().layout.content_rect;
            for event in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
                view.handle_mouse_button(event, rect.x + rect.w / 2.0, rect.y + rect.h / 2.0, 0);
            }

            let mac = cfg!(target_os = "macos");
            for (key, offset, scroll) in [(36, 0, home_scroll), (35, end_offset, end_scroll)] {
                assert!(view.handle_key(HtmlEventType::KeyDown, key, None, !mac, false, false, mac));
                view.paint_into(&mut pixels, 0, 0, 1.0);
                let doc = doc.read();
                let editor = doc.get_node(id).unwrap();
                let caret_pixels: Vec<_> = pixels.data().chunks_exact(4).enumerate()
                    .filter(|(_, p)| p[2] > 200 && p[0] < 25 && p[1] < 25 && p[3] > 200)
                    .map(|(index, _)| ((index % pixels.width() as usize) as f32,
                        (index / pixels.width() as usize) as f32)).collect();
                assert!(!caret_pixels.is_empty() && caret_pixels.iter().all(|&(x, y)|
                    x >= rect.x && x < rect.right() && y >= rect.y && y < rect.bottom()),
                    "{flow} {markup}, key {key}: caret must be visible inside the editor ({rect:?})");
                assert_eq!((doc.selection_start(id), doc.selection_end(id)), (Some(offset), Some(offset)),
                    "{flow} {markup}, key {key}: source selection");
                assert_eq!((editor.layout.scroll_width, editor.layout.scroll_height), extent,
                    "{flow} {markup}: measured value extent");
                assert_eq!((doc.element_scroll_left(id), doc.element_scroll_top(id)), scroll,
                    "{flow} {markup}, key {key}: signed editor offset");
                assert_eq!((doc.scroll_x, doc.scroll_y), (0.0, 0.0), "{flow} {markup}: viewport");
            }

            if let Some((x, y)) = requested_scroll {
                let mut doc = doc.write();
                doc.element_scroll_to(id, x * 10.0, y * 10.0);
                assert_eq!((doc.element_scroll_left(id), doc.element_scroll_top(id)), (x, y), "{flow}: CSSOM range");
                assert_eq!(doc.selection_start(id), Some(end_offset), "{flow}: CSSOM preserves selection");
            }
            if let Some(token) = view.visible_input_presentation_token() {
                assert!(view.acknowledge_visible_input_presentation(token));
            }
            let value = doc.read().value(id);
            let assert_short_value = |action| {
                let doc = doc.read();
                assert_eq!(doc.value(id), "A", "{flow} {markup}: {action} replaces the value");
                assert_eq!((doc.element_scroll_width(id), doc.element_scroll_height(id)), (40.0, 60.0),
                    "{flow} {markup}: {action} shrinks the scrollable extent");
                assert_eq!((doc.element_scroll_left(id), doc.element_scroll_top(id)), (0.0, 0.0),
                    "{flow} {markup}: {action} retires stale offsets");
                assert_eq!(doc.selection_start(id), Some(1), "{flow}: {action} preserves the caret index");
            };
            let settle_external_value = |view: &mut BrowserView| {
                assert!(doc.read().has_dirty_layout(), "{flow}: value setter invalidates layout");
                let mut idle = ControlFlow::Wait;
                view.collect_idle_flow(&mut idle);
                // A preexisting scroll change can take priority on the first idle turn.
                if doc.read().has_dirty_layout() {
                    view.collect_idle_flow(&mut idle);
                }
                assert!(!doc.read().has_dirty_layout(), "{flow}: idle commits the external edit");
            };
            doc.write().set_value(id, "A");
            settle_external_value(&mut view);
            view.paint_into(&mut pixels, 0, 0, 1.0);
            assert_short_value("IDL setter");

            if extent != (40.0, 60.0) {
                {
                    let mut doc = doc.write();
                    doc.set_value(id, &value);
                    assert!(doc.set_selection_range(id, 1, end_offset, None));
                }
                settle_external_value(&mut view);
                {
                    let doc = doc.read();
                    assert_eq!((doc.element_scroll_width(id), doc.element_scroll_height(id)), extent,
                        "{flow} {markup}: restore the full value before deleting it");
                }
                assert!(view.handle_key(HtmlEventType::KeyDown, 8, None, false, false, false, false));
                assert!(doc.read().has_dirty_layout(), "{flow}: Backspace invalidates layout");
                view.paint_into(&mut pixels, 0, 0, 1.0);
                assert_short_value("Backspace");
            }
        }
    }

    #[test]
    fn native_input_cssom_scroll_repaints_unfocused_editors_without_layout() {
        let ahem = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("data/wpt/wpt/fonts/Ahem.ttf");
        if !ahem.is_file() {
            eprintln!("WPT Ahem fixture unavailable");
            return;
        }
        let page = |markup: &str| format!("<!doctype html><style>body{{margin:0}}
            input{{display:block;appearance:none;box-sizing:border-box;width:160px;
            font:20px/1 Ahem;border:0;padding-inline:20px 60px;background:yellow}}
            .panned{{padding-inline-start:40px}}</style>{markup}");
        let view_for = |markup: &str| {
            let doc = crate::browser::BrowserDocument::new(crate::parse_html(&page(markup)));
            let mut view = BrowserView::new(240.0, 180.0, PageLoadOptions::default());
            view.renderer.font_system.db_mut().load_font_file(&ahem).unwrap();
            view.attach_document(doc.clone());
            (view, doc)
        };
        let (mut view, doc) = view_for(r#"<input id=ltr value="X  XpX" dir=ltr>
            <input id=rtl value="XpX  X" dir=rtl><input id=hold value="X  XpX" dir=ltr>
            <input id=fitting value="X  X" dir=ltr>"#);
        let mut initial = Pixmap::new(240, 180).unwrap();
        view.paint_into(&mut initial, 0, 0, 1.0);
        let (ltr, rtl, hold, fitting, generation) = {
            let doc = doc.read();
            let id = |name| doc.get_element_by_id(name).unwrap();
            (id("ltr"), id("rtl"), id("hold"), id("fitting"), doc.layout_generation)
        };
        {
            let mut doc = doc.write();
            for (editor, limit) in [(ltr, 40.0), (rtl, -40.0)] {
                assert_eq!(doc.client_width(editor), 160.0);
                assert_eq!(doc.element_scroll_width(editor), 200.0);
                assert_eq!(doc.element_scroll_left(editor), 0.0);
                doc.element_scroll_to(editor, limit * 25.0, 1000.0);
                assert_eq!(doc.element_scroll_left(editor), limit);
                assert_eq!(doc.element_scroll_top(editor), 0.0);
                doc.element_scroll_to(editor, -limit * 25.0, -1000.0);
                assert_eq!(doc.element_scroll_left(editor), 0.0);
                doc.element_scroll_by(editor, limit, 10.0);
                assert_eq!(doc.element_scroll_left(editor), limit);
            }
            doc.element_scroll_to(fitting, 1000.0, 1000.0);
            assert_eq!(doc.element_scroll_left(fitting), 0.0);
            assert_eq!(doc.element_scroll_width(fitting), 160.0);
            assert_eq!(doc.element_scroll_left(hold), 0.0);
            assert_eq!(doc.focused_box, 0);
            assert_eq!((doc.scroll_x, doc.scroll_y), (0.0, 0.0));
        }
        let mut panned = Pixmap::new(240, 180).unwrap();
        let mut idle = ControlFlow::Wait;
        view.collect_idle_flow(&mut idle);
        view.paint_into(&mut panned, 0, 0, 1.0);
        assert_eq!(doc.read().layout_generation, generation);

        let (mut reference, _) = view_for(r#"<input class=panned value=XpX dir=ltr>
            <input class=panned value=XpX dir=rtl><input value="X  X" dir=ltr>
            <input value="X  X" dir=ltr>"#);
        let mut expected = Pixmap::new(240, 180).unwrap();
        reference.paint_into(&mut expected, 0, 0, 1.0);
        assert!(panned.data() == expected.data(), "the retained editors repaint with both signed pans");
        assert!(panned.data() != initial.data(), "the test reaches visibly different text");

        {
            let mut doc = doc.write();
            doc.element_scroll_to(ltr, 0.0, 0.0);
            doc.element_scroll_to(rtl, 0.0, 0.0);
        }
        view.collect_idle_flow(&mut idle);
        view.paint_into(&mut panned, 0, 0, 1.0);
        assert_eq!(doc.read().layout_generation, generation);
        assert!(panned.data() == initial.data(), "returning to the origins restores the old LTR and RTL pixels");

        {
            let mut doc = doc.write();
            for (editor, limit) in [(ltr, 40.0), (rtl, -40.0)] {
                doc.element_scroll_to_with_options(editor, crate::dom::api::ScrollToOptions {
                    left: Some(limit), top: None, behavior: crate::dom::api::ScrollBehavior::Smooth,
                });
                assert_eq!(doc.element_scroll_left(editor), 0.0);
            }
            let update = doc.tick_smooth_scrolls(Instant::now() + Duration::from_secs(1));
            assert!(update.element_changed);
            assert_eq!(doc.element_scroll_left(ltr), 40.0);
            assert_eq!(doc.element_scroll_left(rtl), -40.0);
        }
        view.collect_idle_flow(&mut idle);
        view.paint_into(&mut panned, 0, 0, 1.0);
        assert_eq!(doc.read().layout_generation, generation);
        assert!(panned.data() == expected.data(), "a smooth input scroll repaints at the same signed limits");
    }

    #[test]
    fn native_horizontal_input_uses_one_origin_for_value_caret_and_selection() {
        let ahem = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("data/wpt/wpt/fonts/Ahem.ttf");
        if !ahem.is_file() {
            eprintln!("WPT Ahem fixture unavailable");
            return;
        }
        for (direction, clicked, home, end) in [("ltr", 1, 0.0, 101.5), ("rtl", 6, -100.0, 0.0)] {
            let html = format!("<!doctype html><style>body{{margin:0;min-height:500px}}
                input{{display:block;appearance:none;font:20px/1 Ahem;box-sizing:border-box;
                width:60px;height:40px;margin:16px;padding:0;border:0;outline:none;caret-color:blue;
                color:black;background:white;direction:{direction}}}</style><input id=editor value=ABCDEFGH>");
            let document = crate::browser::BrowserDocument::new(crate::parse_html(&html));
            let mut view = BrowserView::new(240.0, 180.0, PageLoadOptions::default());
            view.renderer.font_system.db_mut().load_font_file(&ahem).unwrap();
            view.attach_document(document.clone());
            let mut pixels = Pixmap::new(240, 180).unwrap();
            view.paint_into(&mut pixels, 0, 0, 1.0);
            let id = document.read().get_element_by_id("editor").unwrap();
            let rect = document.read().get_node(id).unwrap().layout.content_rect;
            for event in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
                view.handle_mouse_button(event, rect.x + 20.0, rect.y + 20.0, 0);
            }
            assert_eq!(document.read().selection_start(id), Some(clicked), "{direction}: hit at editor origin");
            let mac = cfg!(target_os = "macos");
            for (key, offset, scroll) in [(36, 0, home), (35, 8, end)] {
                assert!(view.handle_key(HtmlEventType::KeyDown, key, None, !mac, false, false, mac));
                view.paint_into(&mut pixels, 0, 0, 1.0);
                let doc = document.read();
                assert_eq!((doc.selection_start(id), doc.selection_end(id)), (Some(offset), Some(offset)),
                    "{direction}, key {key}: native selection tracks the source index");
                assert_eq!((doc.element_scroll_left(id), doc.element_scroll_top(id)), (scroll, 0.0),
                    "{direction}, key {key}: native caret reveals from the value origin");
                assert_eq!((doc.scroll_x, doc.scroll_y), (0.0, 0.0));
                assert!(pixels.data().chunks_exact(4).any(|p| p[2] > 200 && p[0] < 25 && p[1] < 25),
                    "{direction}, key {key}: caret ink remains visible");
            }
            if direction == "ltr" {
                let mut doc = document.write();
                let options = crate::dom::api::ScrollToOptions {
                    left: None, top: Some(20.0), behavior: crate::dom::api::ScrollBehavior::Auto,
                };
                doc.element_scroll_to_with_options(id, options);
                doc.element_scroll_by_with_options(id, options);
                assert_eq!(doc.element_scroll_left(id), end, "omitted x preserves the caret overhang");
                assert_eq!(doc.element_scroll_top(id), 0.0);
            }
            if direction == "rtl" {
                assert_eq!(document.read().element_scroll_width(id), 160.0);
                assert!(view.handle_key(HtmlEventType::KeyDown, 36, None, !mac, false, false, mac));
                view.paint_into(&mut pixels, 0, 0, 1.0);
                assert_eq!(document.read().element_scroll_left(id), -100.0);
                let generation = document.read().layout_generation;
                assert!(document.write().set_selection_range(id, 1, 8, None));
                assert!(view.handle_key(HtmlEventType::KeyDown, 8, None, false, false, false, false));
                view.paint_into(&mut pixels, 0, 0, 1.0);
                let doc = document.read();
                assert_eq!(doc.value(id), "A");
                assert_eq!(doc.selection_start(id), Some(1));
                assert_eq!(doc.element_scroll_width(id), 60.0);
                assert_eq!(doc.element_scroll_left(id), 0.0);
                assert_eq!(doc.layout_generation, generation, "editing refreshes inner metrics without page layout");
            }
        }
    }

    #[test]
    fn native_rtl_input_indent_participates_in_alignment_and_reveal() {
        let ahem = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("data/wpt/wpt/fonts/Ahem.ttf");
        if !ahem.is_file() {
            eprintln!("WPT Ahem fixture unavailable");
            return;
        }
        for (style, value, extent, home, end) in [
            ("text-align:left;text-indent:20px", "ABCDEFGH", 180.0, (-120.0, 0), (-18.5, 58)),
            ("text-align:center;text-indent:-20px", "ABCDEFGH", 140.0, (-80.0, 0), (0.0, 58)),
            ("text-align:center;text-indent:20px", "AB", 60.0, (0.0, 0), (0.0, 40)),
            ("text-align:left;text-indent:-20px", "AB", 60.0, (0.0, 0), (0.0, 40)),
            ("text-align:center;text-indent:-30px", "ABCD", 60.0, (0.0, 5), (0.0, 58)),
        ] {
            let html = format!("<!doctype html><style>body{{margin:0}}
                input{{display:block;appearance:none;font:20px/1 Ahem;box-sizing:border-box;
                width:60px;height:40px;margin:16px;padding:0;border:0;outline:none;caret-color:blue;
                color:black;background:white;{style}}}</style><input id=editor dir=rtl value={value}>");
            let document = crate::browser::BrowserDocument::new(crate::parse_html(&html));
            let mut view = BrowserView::new(240.0, 180.0, PageLoadOptions::default());
            view.renderer.font_system.db_mut().load_font_file(&ahem).unwrap();
            view.attach_document(document.clone());
            let mut pixels = Pixmap::new(240, 180).unwrap();
            view.paint_into(&mut pixels, 0, 0, 1.0);
            let id = document.read().get_element_by_id("editor").unwrap();
            let rect = document.read().get_node(id).unwrap().layout.content_rect;
            assert_eq!(document.read().element_scroll_width(id), extent, "{style}: cold value extent");
            for event in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
                view.handle_mouse_button(event, rect.x + 25.0, rect.y + 20.0, 0);
            }
            let mac = cfg!(target_os = "macos");
            for (key, offset, (scroll, caret_x)) in [(36, 0, home), (35, value.len() as u32, end)] {
                assert!(view.handle_key(HtmlEventType::KeyDown, key, None, !mac, false, false, mac));
                view.paint_into(&mut pixels, 0, 0, 1.0);
                let doc = document.read();
                assert_eq!((doc.selection_start(id), doc.selection_end(id)), (Some(offset), Some(offset)),
                    "{style}, key {key}: exact source end");
                assert_eq!((doc.element_scroll_left(id), doc.element_scroll_top(id)), (scroll, 0.0),
                    "{style}, key {key}: signed editor offset");
                assert_eq!(doc.element_scroll_width(id), extent, "{style}: warm extent equals cold extent");
                let min_x = pixels.data().chunks_exact(4).enumerate()
                    .filter(|(_, p)| p[2] > 200 && p[0] < 25 && p[1] < 25)
                    .map(|(index, _)| index % pixels.width() as usize).min();
                assert_eq!(min_x, Some(rect.x as usize + caret_x), "{style}, key {key}: visible caret column");
            }
        }
    }

    #[test]
    fn native_horizontal_textarea_scrolls_and_reveals_from_its_inline_start() {
        let ahem = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("data/wpt/wpt/fonts/Ahem.ttf");
        if !ahem.is_file() {
            eprintln!("WPT Ahem fixture unavailable");
            return;
        }
        for (direction, home, end, limit, clicked) in [
            ("ltr", 0.0, 100.0, 100.0, 6),
            ("rtl", -100.0, 0.0, -100.0, 1),
        ] {
            let html = format!("<!doctype html><style>body{{margin:0;min-height:500px}}
                #editor{{display:block;appearance:none;font:20px/1 Ahem;box-sizing:border-box;
                width:60px;height:40px;margin:16px;padding:0;border:0;outline:none;overflow:hidden;
                white-space:pre;resize:none;caret-color:blue;color:black;background:white;direction:{direction}}}
                </style><textarea id=editor wrap=off>ABCDEFGH</textarea>");
            let doc = crate::browser::BrowserDocument::new(crate::parse_html(&html));
            let mut view = BrowserView::new(240.0, 180.0, PageLoadOptions::default());
            view.renderer.font_system.db_mut().load_font_file(&ahem).unwrap();
            view.attach_document(doc.clone());
            let mut pixels = Pixmap::new(240, 180).unwrap();
            view.paint_into(&mut pixels, 0, 0, 1.0);
            let id = doc.read().get_element_by_id("editor").unwrap();
            let rect = doc.read().get_node(id).unwrap().layout.content_rect;
            let click = |view: &mut BrowserView, x: f32| {
                for event in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
                    view.handle_mouse_button(event, rect.x + x, rect.y + 10.0, 0);
                }
            };
            click(&mut view, 25.0);
            let mac = cfg!(target_os = "macos");
            for (key, offset, scroll) in [(36, 0, home), (35, 8, end)] {
                assert!(view.handle_key(HtmlEventType::KeyDown, key, None, !mac, false, false, mac));
                view.paint_into(&mut pixels, 0, 0, 1.0);
                let doc = doc.read();
                assert_eq!((doc.selection_start(id), doc.selection_end(id)), (Some(offset), Some(offset)),
                    "{direction}, key {key}: the source selection remains exact");
                assert_eq!((doc.element_scroll_left(id), doc.element_scroll_top(id)), (scroll, 0.0),
                    "{direction}, key {key}: the caret reveals across the signed range");
                assert_eq!((doc.scroll_x, doc.scroll_y), (0.0, 0.0), "{direction}: viewport stays still");
                assert!(pixels.data().chunks_exact(4).any(|p| p[2] > 200 && p[0] < 25 && p[1] < 25),
                    "{direction}, key {key}: the caret remains visible");
            }
            doc.write().element_scroll_to(id, limit * -10.0, 0.0);
            assert_eq!(doc.read().element_scroll_left(id), 0.0, "{direction}: the opposite side clamps to origin");
            doc.write().element_scroll_to(id, limit * 10.0, 0.0);
            view.paint_into(&mut pixels, 0, 0, 1.0);
            assert_eq!(doc.read().element_scroll_left(id), limit, "{direction}: full signed CSSOM scroll survives paint");
            click(&mut view, 20.0);
            assert_eq!(doc.read().selection_start(id), Some(clicked), "{direction}: hit sees the revealed glyphs");

            assert!(doc.write().set_selection_range(id, 1, 8, None));
            assert!(view.handle_key(HtmlEventType::KeyDown, 8, None, false, false, false, false));
            view.paint_into(&mut pixels, 0, 0, 1.0);
            let doc = doc.read();
            assert_eq!(doc.value(id), "A");
            assert_eq!(doc.element_scroll_width(id), 60.0, "{direction}: the short value retires overflow");
            assert_eq!(doc.element_scroll_left(id), 0.0, "{direction}: no stale offset after Backspace");
        }
    }

    #[test]
    fn native_text_pointer_places_caret_on_clicked_line_and_rtl_edge() {
        for scale in [1.0, 2.0] {
            let doc = crate::parse_html(
                "<body style='margin:0'><textarea id=t style='display:block;width:250px;height:100px;font:20px/30px sans-serif'>abc\ndef</textarea><input id=r dir=rtl value='مرحبا' style='display:block;width:250px;height:40px;font:20px/30px sans-serif'></body>",
            );
            let handle = crate::browser::BrowserDocument::new(doc);
            let mut view = BrowserView::new(400.0, 240.0, PageLoadOptions::default());
            view.attach_document(handle.clone());
            let mut pixels = Pixmap::new((400.0 * scale) as u32, (240.0 * scale) as u32).unwrap();
            view.paint_into(&mut pixels, 0, 0, scale);
            for (name, index) in [("t", 4), ("r", 0)] {
                let id = handle.read().get_element_by_id(name).unwrap();
                let rect = handle.read().get_node(id).unwrap().layout.content_rect;
                let point = if name == "t" {
                    (rect.x + 1.0, rect.y + 45.0)
                } else {
                    (rect.right() - 1.0, rect.y + rect.h / 2.0)
                };
                for kind in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
                    view.handle_mouse_button(kind, point.0, point.1, 0);
                }
                let doc = handle.read();
                assert_eq!(
                    doc.get_node(id).unwrap().input_cursor,
                    index,
                    "{name} at {scale}x"
                );
            }
        }
    }

    #[test]
    fn time_picker_enter_commits_without_submitting_its_form() {
        let handle = crate::browser::BrowserDocument::new(crate::parse_html(
            "<form action='https://example.com/submitted'><input id=p type=time value=12:30><button>Submit</button></form>",
        ));
        let mut view = BrowserView::new(400.0, 240.0, PageLoadOptions::default());
        view.attach_document(handle.clone());
        let id = handle.read().get_element_by_id("p").unwrap();
        let rect = handle.read().get_node(id).unwrap().layout.border_rect;
        for kind in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
            view.handle_mouse_button(kind, rect.x + rect.w / 2.0, rect.y + rect.h / 2.0, 0);
        }
        assert_eq!(handle.read().open_picker, id);
        view.handle_key(HtmlEventType::KeyDown, 38, None, false, false, false, false);
        view.handle_key(HtmlEventType::KeyDown, 13, None, false, false, false, false);
        assert_eq!(handle.read().value(id), "13:30");
        assert_eq!(handle.read().open_picker, 0);
        assert!(!view.url().contains("submitted"));
        assert!(!view.is_loading());
    }

    #[test]
    fn temporal_caret_hit_uses_the_painted_label_inset_at_each_scale() {
        for scale in [1.0, 1.5, 2.0] {
            for (kind, value) in [
                ("date", "2026-10-05"),
                ("month", "2026-10"),
                ("week", "2026-W41"),
                ("time", "12:30"),
                ("datetime-local", "2026-10-05T12:30"),
            ] {
                let handle = crate::browser::BrowserDocument::new(crate::parse_html(&format!(
                    "<input id=p type={kind} value='{value}' style='font:10px/20px monospace;width:240px'>"
                )));
                let mut view = BrowserView::new(400.0, 240.0, PageLoadOptions::default());
                view.attach_document(handle.clone());
                let mut pixels =
                    Pixmap::new((400.0 * scale) as u32, (240.0 * scale) as u32).unwrap();
                view.paint_into(&mut pixels, 0, 0, scale);
                let id = handle.read().get_element_by_id("p").unwrap();
                let rect = handle.read().get_node(id).unwrap().layout.content_rect;
                // The visible first character starts four CSS pixels inside
                // the temporal label, not at the unadorned content edge.
                view.handle_mouse_button(
                    HtmlEventType::MouseDown,
                    rect.x + crate::widgets::DateField::TEXT_INSET_PX,
                    rect.y + rect.h / 2.0,
                    0,
                );
                assert_eq!(
                    handle.read().get_node(id).unwrap().input_cursor,
                    0,
                    "{kind} at {scale}x"
                );
            }
        }
    }

    #[test]
    fn native_picker_surface_does_not_activate_a_link_underneath() {
        let doc = crate::parse_html(
            "<body style='margin:0'><input id=p type=month value=2026-08><a href=about:blank style='display:block;height:250px'>Under the picker</a></body>",
        );
        let handle = crate::browser::BrowserDocument::new(doc);
        let mut view = BrowserView::new(400.0, 400.0, PageLoadOptions::default());
        view.attach_document(handle.clone());
        let id = handle.read().get_element_by_id("p").unwrap();
        let rect = handle.read().get_node(id).unwrap().layout.border_rect;
        for kind in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
            view.handle_mouse_button(kind, rect.x + rect.w / 2.0, rect.y + rect.h / 2.0, 0);
        }
        let (x, y, w, _) = handle.read().picker_rect(id).unwrap();
        for kind in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
            view.handle_mouse_button(
                kind,
                x + w - crate::widgets::Calendar::CELL / 2.0,
                y + crate::widgets::Calendar::CELL / 2.0,
                0,
            );
        }
        assert_eq!(handle.read().open_picker, id);
        assert_eq!(handle.read().focused_box, id);
        assert_eq!(handle.read().picker_month(id).0, 2027);
        assert_eq!(view.url(), "");
        assert!(!view.loading);
    }

    #[test]
    fn native_listbox_pointer_preserves_modifiers_after_scroll() {
        let doc = crate::parse_html(
            "<body style='margin:0'><select id=s multiple size=3 style='width:150px'><option id=a>A</option><option id=b>B</option><option id=c>C</option><option id=d>D</option><option id=e>E</option><option id=f>F</option></select></body>",
        );
        let handle = crate::browser::BrowserDocument::new(doc);
        let mut view = BrowserView::new(320.0, 200.0, PageLoadOptions::default());
        view.attach_document(handle.clone());
        let id = handle.read().get_element_by_id("s").unwrap();
        let rect = handle.read().get_node(id).unwrap().layout.content_rect;
        let row = crate::html::forms::list_box_row_height(
            handle
                .read()
                .get_node(id)
                .unwrap()
                .style
                .font_size_px(16.0, 16.0),
        );
        let mut click = |index: usize, shift: bool, meta: bool, offset: f32| {
            let y =
                rect.y + crate::html::forms::LIST_BOX_PADDING + row * (index as f32 + 0.5) - offset;
            for kind in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
                view.handle_mouse_button_with_modifiers(
                    kind,
                    rect.x + 5.0,
                    y,
                    0,
                    false,
                    shift,
                    false,
                    meta,
                );
            }
        };
        click(0, false, false, 0.0);
        click(2, true, false, 0.0);
        assert_eq!(handle.read().query_selector_all("option:checked").len(), 3);
        click(1, false, true, 0.0);
        assert_eq!(handle.read().query_selector_all("option:checked").len(), 2);
        drop(click);
        handle
            .write()
            .process_wheel_event((rect.x + 5.0, rect.y + 5.0), -row * 3.0);
        let offset = handle.read().get_node(id).unwrap().layout.scroll_top;
        assert!(offset > 0.0);
        let y = rect.y + crate::html::forms::LIST_BOX_PADDING + row * 4.5 - offset;
        assert_eq!(
            handle
                .read()
                .pointer_hit((rect.x + 5.0, y), 0),
            Some(id),
            "scrolled control must retain its pointer target; rect={rect:?}, row={row}, offset={offset}, y={y}"
        );
        for kind in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
            view.handle_mouse_button(kind, rect.x + 5.0, y, 0);
        }
        let doc = handle.read();
        assert_eq!(
            doc.query_selector_all("option:checked"),
            [doc.get_element_by_id("e").unwrap()],
            "scrolled row click: target={}, focus={}, drag={}, scroll={}, rect={:?}",
            doc.mousedown_target,
            doc.focused_box,
            doc.drag_active,
            doc.get_node(id).unwrap().layout.scroll_top,
            doc.get_node(id).unwrap().layout.content_rect,
        );
    }

    #[test]
    fn attached_document_keeps_nodes_listeners_and_host_mutations() {
        let mut doc = crate::parse_html(
            "<body style='margin:0'><button id='button'>Click</button><div id='status'>Before</div></body>",
        );
        let button = doc.get_element_by_id("button").unwrap();
        let status = doc.get_element_by_id("status").unwrap();
        let clicks = Arc::new(Mutex::new(0));
        let observed = clicks.clone();
        doc.add_event_listener(
            button,
            "click",
            Box::new(move |_, _| {
                *observed.lock().unwrap() += 1;
            }),
            crate::dom::events::ListenerOptions::default(),
        );
        let handle = crate::browser::BrowserDocument::new(doc);
        let mut view = BrowserView::new(320.0, 200.0, PageLoadOptions::default());
        view.attach_document(handle.clone());
        let rect = handle.read().get_node(button).unwrap().layout.border_rect;
        let (x, y) = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
        view.handle_mouse_button(HtmlEventType::MouseDown, x, y, 0);
        view.handle_mouse_button(HtmlEventType::MouseUp, x, y, 0);
        assert_eq!(*clicks.lock().unwrap(), 1);
        handle.write().set_text_content(status, "After");
        view.relayout();
        assert_eq!(view.document().unwrap().text_content(status), "After");
        assert_eq!(
            view.document().unwrap().get_element_by_id("button"),
            Some(button)
        );
        let mut target = Pixmap::new(320, 200).unwrap();
        view.paint_into(&mut target, 0, 0, 1.0);
        assert!(target.data().chunks_exact(4).any(|pixel| pixel[3] != 0));
    }

    #[test]
    fn keyboard_control_edits_coalesce_layout_until_paint() {
        for tag in ["input", "textarea"] {
            let doc = crate::parse_html(&format!(
                "<body><{tag} id=entry style='width:100px;height:40px'></{tag}></body>"
            ));
            let entry = doc.get_element_by_id("entry").unwrap();
            let handle = crate::browser::BrowserDocument::new(doc);
            let mut view = BrowserView::new(320.0, 200.0, PageLoadOptions::default());
            view.attach_document(handle.clone());
            handle.write().focus(entry);
            view.relayout();
            let generation = handle.read().layout_generation;
            for ch in "abcdef".chars() {
                view.handle_key(
                    HtmlEventType::KeyDown,
                    ch as u32,
                    Some(ch),
                    false,
                    false,
                    false,
                    false,
                );
                assert_eq!(
                    handle.read().layout_generation,
                    generation,
                    "{tag}: input must not force layout"
                );
            }
            assert_eq!(
                crate::types::input_value(handle.read().get_node(entry).unwrap()),
                "abcdef"
            );
            assert!(view.native_caret_reveal_pending);
            let mut pixels = Pixmap::new(320, 200).unwrap();
            view.paint_into(&mut pixels, 0, 0, 1.0);
            assert!(!view.native_caret_reveal_pending);
            assert!(!view.interaction_layout_pending);
        }
    }

    #[test]
    fn native_keyboard_payload_dispatches_once_and_preserves_control_and_repeat() {
        let mut doc = crate::parse_html("<body><input id='entry' value=''></body>");
        let entry = doc.get_element_by_id("entry").unwrap();
        let observed = Arc::new(Mutex::new(Vec::new()));
        for kind in ["keydown", "keypress", "keyup"] {
            let events = observed.clone();
            doc.add_event_listener(entry, kind, Box::new(move |event, _| {
                events.lock().unwrap().push((event.event_type.clone(), event.key.clone(),
                    event.code().to_string(), event.repeat(), event.ctrl_key, event.shift_key));
            }), crate::dom::events::ListenerOptions::default());
        }
        let handle = crate::browser::BrowserDocument::new(doc);
        let mut view = BrowserView::new(320.0, 200.0, PageLoadOptions::default());
        view.attach_document(handle.clone());
        handle.write().focus(entry);
        let expected: Vec<(String, String, String, bool, bool, bool)> = vec![
            ("keydown".into(), "Control".into(), "ControlLeft".into(), false, true, false),
            ("keyup".into(), "Control".into(), "ControlLeft".into(), false, false, false),
            ("keydown".into(), "A".into(), "KeyQ".into(), true, false, true),
            ("keypress".into(), "A".into(), "KeyQ".into(), true, false, true),
            ("keyup".into(), "A".into(), "KeyQ".into(), false, false, true),
        ];
        for (kind, key, code, repeat, ctrl, shift) in &expected {
            let mut event = crate::dom::events::DomEvent::new(kind.clone(), 0);
            event.key = key.clone();
            event.key_code = if key == "Control" { 17 } else { 81 };
            event.char_code = if key == "Control" { None } else { Some('A') };
            event.set_code(code.clone());
            event.set_repeat(*repeat);
            event.ctrl_key = *ctrl;
            event.shift_key = *shift;
            view.handle_keyboard_event(event);
        }
        assert_eq!(*observed.lock().unwrap(), expected);
        assert_eq!(crate::types::input_value(handle.read().get_node(entry).unwrap()), "A");
    }

    #[test]
    fn native_keyboard_payload_cancellation_precedes_tab_default_once() {
        let mut doc = crate::parse_html("<body><input id='first'><input id='second'></body>");
        let first = doc.get_element_by_id("first").unwrap();
        let calls = Arc::new(Mutex::new(0));
        let observed = calls.clone();
        doc.add_event_listener(first, "keydown", Box::new(move |event, _| {
            *observed.lock().unwrap() += 1;
            event.prevent_default();
        }), crate::dom::events::ListenerOptions::default());
        let handle = crate::browser::BrowserDocument::new(doc);
        let mut view = BrowserView::new(320.0, 200.0, PageLoadOptions::default());
        view.attach_document(handle.clone());
        handle.write().focus(first);
        let mut event = crate::dom::events::DomEvent::new("keydown", 0);
        event.key = "Tab".into();
        event.key_code = 9;
        event.set_code("Tab");
        view.handle_keyboard_event(event);
        assert_eq!(*calls.lock().unwrap(), 1);
        assert_eq!(handle.read().focused_box, first);
    }

    #[test]
    fn attached_document_keyboard_events_edit_once_and_keep_modifiers() {
        let mut doc = crate::parse_html("<body><input id='entry' value=''></body>");
        let entry = doc.get_element_by_id("entry").unwrap();
        let observed = Arc::new(Mutex::new(Vec::new()));
        for kind in ["keydown", "keypress", "keyup"] {
            let events = observed.clone();
            doc.add_event_listener(
                entry,
                kind,
                Box::new(move |event, _| {
                    events.lock().unwrap().push((
                        event.event_type.clone(),
                        event.key.clone(),
                        event.shift_key,
                    ));
                }),
                crate::dom::events::ListenerOptions::default(),
            );
        }
        let handle = crate::browser::BrowserDocument::new(doc);
        let mut view = BrowserView::new(320.0, 200.0, PageLoadOptions::default());
        view.attach_document(handle.clone());
        handle.write().focus(entry);
        for event_type in [
            HtmlEventType::KeyDown,
            HtmlEventType::KeyPress,
            HtmlEventType::KeyUp,
        ] {
            view.handle_key(event_type, 65, Some('A'), false, true, false, false);
        }
        let doc = handle.read();
        assert_eq!(crate::types::input_value(doc.get_node(entry).unwrap()), "A");
        assert_eq!(
            *observed.lock().unwrap(),
            vec![
                ("keydown".into(), "A".into(), true),
                ("keypress".into(), "A".into(), true),
                ("keyup".into(), "A".into(), true),
            ],
        );
    }

    #[test]
    fn viewport_bulk_copy_matches_clipped_row_copy() {
        let mut source = Pixmap::new(8, 9).unwrap();
        for (index, pixel) in source.data_mut().chunks_exact_mut(4).enumerate() {
            pixel.copy_from_slice(&[index as u8, index as u8 * 3, index as u8 * 2, 255]);
        }
        for (width, x, y, source_y) in [(8, 0, 2, 1), (8, 0, -2, 1), (10, 2, 1, 2), (8, -2, 0, 0)] {
            let mut expected = Pixmap::new(width, 12).unwrap();
            expected.fill(tiny_skia::Color::from_rgba8(17, 19, 23, 255));
            let mut actual = expected.clone();
            for row in 0..8i32 {
                for column in 0..8i32 {
                    let (dst_x, dst_y) = (x + column, y + row);
                    let src_y = source_y + row;
                    if dst_x >= 0 && dst_x < width as i32 && dst_y >= 0 && dst_y < 12 && src_y < 9 {
                        let src = (src_y as usize * 8 + column as usize) * 4;
                        let dst = (dst_y as usize * width as usize + dst_x as usize) * 4;
                        expected.data_mut()[dst..dst + 4]
                            .copy_from_slice(&source.data()[src..src + 4]);
                    }
                }
            }
            blit_viewport_from_backing(&source, &mut actual, x, y, source_y as u32, 8, 8);
            assert_eq!(
                actual.data(),
                expected.data(),
                "width={width} offset=({x},{y})"
            );
        }
    }

    #[test]
    fn history_document_accounting_matches_diagnostics_without_renderer_accounting() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        let url = "about:history-accounting";
        view.url = url.into();
        view.stream_frame = Some(EngineFrame::empty(480.0, 320.0));
        view.stream_frame.as_mut().unwrap().start_streaming(url);
        view.feed_streaming_chunk(url,
            "<style>p { color: red; padding: 4px }</style><body><p>History accounting</p></body>");
        view.stream_frame.as_mut().unwrap().finish_loading();
        view.update_streamed_frame_before_paint();
        view.loading = false;
        view.current_history_id = Some(1);
        view.viewport_pixmap = Pixmap::new(480, 320);
        view.remember_current_history_entry();

        let diagnostic = view.memory_stats();
        let mut document = BrowserMemoryStats::default();
        view.add_document_memory_stats(&mut document);
        let counts = |stats: &BrowserMemoryStats| [
            stats.dom_nodes, stats.image_nodes, stats.unique_styles,
            stats.dom_estimated_bytes, stats.layout_estimated_bytes,
            stats.style_estimated_bytes, stats.line_cache_estimated_bytes,
            stats.matched_rules_estimated_bytes, stats.stylesheet_estimated_bytes,
            stats.decoded_dom_image_bytes,
        ];
        assert_eq!(counts(&document), counts(&diagnostic));
        assert!(document.dom_nodes > 0);
        assert!(diagnostic.viewport_surface_bytes > 0);
        assert_eq!(document.viewport_surface_bytes, 0);
        assert_eq!(document.display_list_estimated_bytes, 0);
        assert_eq!(document.raw_resource_cache_bytes, 0);
        let bytes = document.dom_estimated_bytes
            .saturating_add(document.layout_estimated_bytes)
            .saturating_add(document.style_estimated_bytes)
            .saturating_add(document.line_cache_estimated_bytes)
            .saturating_add(document.stylesheet_estimated_bytes)
            .saturating_add(document.decoded_dom_image_bytes)
            .saturating_add(view.same_document_history.capacity()
                * std::mem::size_of::<SameDocumentEntry>())
            .saturating_add(view.same_document_history.iter()
                .map(|entry| entry.url.capacity()).sum::<usize>());
        view.cache_current_history_page();
        assert_eq!(view.history_cache.len(), 1);
        assert_eq!(view.history_cache[0].bytes, bytes);
        assert_eq!(view.history_cache_bytes, bytes);
    }

    #[test]
    fn history_restores_page_state_without_reloading() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        let first_url = "about:history-first";
        view.url = first_url.into();
        view.stream_frame = Some(EngineFrame::empty(480.0, 320.0));
        view.stream_frame
            .as_mut()
            .unwrap()
            .start_streaming(first_url);
        view.feed_streaming_chunk(first_url, "<body><p>First page</p></body>");
        view.stream_frame.as_mut().unwrap().finish_loading();
        view.update_streamed_frame_before_paint();
        view.loading = false;
        view.current_history_id = Some(1);
        view.stream_frame.as_mut().unwrap().doc.scroll_y = 42.0;

        view.navigate_history("about:history-second".into(), 2, false);
        assert_eq!(view.history_cache.len(), 1);
        view.navigate_history(first_url.into(), 1, true);

        assert_eq!(view.url, first_url);
        assert!(!view.loading);
        assert_eq!(view.stream_frame.as_ref().unwrap().doc.scroll_y, 42.0);
        assert!(
            view.stream_frame
                .as_ref()
                .unwrap()
                .doc
                .root
                .text_content()
                .contains("First page")
        );
        // The cached document's styles and geometry are reused, not recomputed.
        let frame = view.stream_frame.as_ref().unwrap();
        assert!(!frame.doc.style_dirty && frame.has_committed_body_layout());
        let generation = frame.doc.layout_generation;
        let ((), counts) = crate::layout::resize_provenance_counts::measure(|| {
            view.update_streamed_frame_before_paint();
        });
        assert_eq!(counts[..2], [0, 0], "restore runs no cascade: {counts:?}");
        assert_eq!(view.stream_frame.as_ref().unwrap().doc.layout_generation, generation);
        let mut pixels = Pixmap::new(480, 320).unwrap();
        view.paint_into(&mut pixels, 0, 0, 1.0);
        assert!(pixels.data().chunks_exact(4).any(|pixel| pixel[0] < 128), "restored page paints its text");
    }

    #[test]
    fn horizontal_rtl_viewport_history_preserves_the_right_relative_scroll_on_resize() {
        let mut view = BrowserView::new(300.0, 100.0, PageLoadOptions::default());
        let first_url = "about:rtl-history-first";
        view.url = first_url.into();
        view.stream_frame = Some(EngineFrame::empty(300.0, 100.0));
        view.stream_frame.as_mut().unwrap().start_streaming(first_url);
        view.feed_streaming_chunk(first_url, "<!doctype html><html dir=rtl><style>\
            html{width:1200px;overflow:hidden;background:red}body{margin:0}\
            .row{display:flex;height:100px}.tile{flex:0 0 100px}\
            #second{background:green}.after{flex:0 0 1000px}</style><body>\
            <div class=row><div class=tile></div><div id=second class=tile></div><div class=after></div></div>");
        view.stream_frame.as_mut().unwrap().finish_loading();
        view.update_streamed_frame_before_paint();
        view.loading = false;
        view.set_history_entry(1);

        assert!(view.scroll_to(-100.0, 0.0));
        let second = view.document().unwrap().get_element_by_id("second").unwrap();
        assert_eq!(view.document().unwrap().get_bounding_client_rect(second).unwrap().right(), 300.0);

        assert!(view.scroll_presentation_pending());
        view.resize(100.0, 100.0);
        assert!(!view.scroll_presentation_pending());
        let doc = view.document().unwrap();
        assert_eq!(doc.scroll_x, -100.0);
        assert_eq!(doc.get_bounding_client_rect(second).unwrap().right(), 100.0);
        drop(doc);

        view.resize(300.0, 100.0);
        assert!(view.scroll_to(0.0, 0.0));
        assert!(view.scroll_to(-100.0, 0.0));
        view.navigate_history("about:rtl-history-second".into(), 2, false);
        assert_eq!(view.history_cache.len(), 1);
        view.navigate_history(first_url.into(), 1, true);
        assert_eq!(view.document().unwrap().scroll_x, -100.0);
        view.resize(100.0, 100.0);
        let mut pixels = Pixmap::new(100, 100).unwrap();
        view.paint_into(&mut pixels, 0, 0, 1.0);
        let doc = view.document().unwrap();
        assert_eq!(doc.scroll_x, -100.0);
        assert_eq!(doc.get_bounding_client_rect(second).unwrap().right(), 100.0);
        assert!(pixels.data().chunks_exact(4).all(|pixel| pixel == [0, 128, 0, 255]));
    }

    #[test]
    fn document_navigation_does_not_reuse_departing_history_identity() {
        let mut view = fragment_test_view();
        view.navigate("about:history-destination".into());
        assert_eq!(view.history_cache.len(), 1);
        assert_eq!(view.history_cache[0].id, 1);
        assert_eq!(view.current_history_id, None,
            "the new document must wait for its own history entry, not inherit the old one");
        view.set_history_entry(2);
        view.navigate_history("https://example.test/page".into(), 1, true);
        assert_eq!(view.document().unwrap().base_url, "https://example.test/page");
        view.navigate("about:history-branch".into());
        assert_eq!(view.current_history_id, None);
        view.set_history_entry(3);
        view.navigate_history("https://example.test/page".into(), 1, true);
        assert_eq!(view.document().unwrap().base_url, "https://example.test/page");
    }

    #[test]
    fn cached_history_restore_requires_the_entry_url_to_match() {
        let mut view = fragment_test_view();
        view.navigate_history("about:history-second".into(), 2, false);
        assert_eq!(view.history_cache[0].id, 1);
        view.navigate_history("about:history-different-document".into(), 1, true);
        assert!(view.is_loading(), "a mismatched cache entry must load the requested document");
        assert_eq!(view.url(), "about:history-different-document");
        assert!(!view.document().unwrap().root.text_content().contains("Destination"));
    }

    #[test]
    fn repeated_history_traversal_and_branch_keep_document_and_url_together() {
        let mut view = fragment_test_view();
        let first = view.url.clone();
        let finish = |view: &mut BrowserView, url: &str, marker: &str, id| {
            view.prepared_rx = None;
            let background = if id == 2 { "red" } else { "blue" };
            view.feed_streaming_chunk(url, &format!(
                "<style>body{{background:{background}}}</style><body><p>{marker}</p></body>"));
            view.stream_frame.as_mut().unwrap().finish_loading();
            view.update_streamed_frame_before_paint();
            view.loading = false;
            view.set_history_entry(id);
        };
        let check = |view: &mut BrowserView, url: &str, marker: &str, id| {
            assert_eq!(view.url(), url);
            assert_eq!(view.current_history_id, Some(id));
            let doc = view.document().unwrap();
            assert_eq!(doc.navigation_url.as_deref().unwrap_or(&doc.base_url), url);
            assert!(doc.root.text_content().contains(marker));
            drop(doc);
            let mut pixels = Pixmap::new(360, 180).unwrap();
            view.paint_into(&mut pixels, 0, 0, 1.0);
            let expected = match id {
                1 => [255, 255, 255, 255],
                2 => [255, 0, 0, 255],
                _ => [0, 0, 255, 255],
            };
            assert_eq!(&pixels.data()[..4], &expected, "paint must belong to history entry {id}");
            assert!(view.document().unwrap().root.text_content().contains(marker));
        };
        view.navigate("about:history-second".into());
        finish(&mut view, "about:history-second", "Second document", 2);
        for _ in 0..3 {
            view.navigate_history(first.clone(), 1, true);
            check(&mut view, &first, "Destination", 1);
            view.navigate_history("about:history-second".into(), 2, true);
            check(&mut view, "about:history-second", "Second document", 2);
        }
        view.navigate_history(first.clone(), 1, true);
        view.navigate("about:history-redirect-start".into());
        finish(&mut view, "about:history-final", "Redirected branch", 3);
        view.url = "about:history-final".into();
        for _ in 0..3 {
            view.navigate_history(first.clone(), 1, true);
            check(&mut view, &first, "Destination", 1);
            view.navigate_history("about:history-final".into(), 3, true);
            check(&mut view, "about:history-final", "Redirected branch", 3);
        }
    }

    fn fragment_test_view() -> BrowserView {
        let url = "https://example.test/page";
        let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
        view.url = url.into();
        view.stream_frame = Some(EngineFrame::empty(360.0, 180.0));
        view.stream_frame.as_mut().unwrap().start_streaming(url);
        view.feed_streaming_chunk(url, "<style>:target{color:red}</style><body><input id=value value=default><input id=check type=checkbox><div style='height:400px'></div><h2 id=target>Destination</h2><a name=legacy>Legacy</a><div id='café'>Encoded</div><div style='height:200px'></div></body>");
        view.stream_frame.as_mut().unwrap().finish_loading();
        view.update_streamed_frame_before_paint();
        view.loading = false;
        view.current_history_id = Some(1);
        view
    }

    #[test]
    fn fragment_navigation_preserves_live_document_and_applies_target_style() {
        let mut view = fragment_test_view();
        let doc = &mut view.stream_frame.as_mut().unwrap().doc;
        let input = doc.get_element_by_id("value").unwrap();
        let check = doc.get_element_by_id("check").unwrap();
        doc.set_value(input, "live");
        doc.get_box_by_id_mut(check).unwrap().checkedness = true;
        doc.base_url = "https://cdn.example.test/resources/".into();
        let load_id = view.load_id;
        view.navigate("https://example.test/page#target".into());
        assert_eq!(view.load_id, load_id);
        assert!(!view.loading);
        assert!(view.history_cache.is_empty());
        view.paint_into(&mut Pixmap::new(360, 180).unwrap(), 0, 0, 1.0);
        let doc = view.document().unwrap();
        assert_eq!(doc.get_element_by_id("value"), Some(input));
        assert_eq!(
            crate::types::input_value(doc.get_node(input).unwrap()),
            "live"
        );
        assert!(doc.get_node(check).unwrap().checkedness);
        assert_eq!(doc.base_url, "https://cdn.example.test/resources/");
        assert_eq!(doc.location_component("hash"), "#target");
        assert_eq!(doc.document_uri(), "https://example.test/page#target");
        assert!(doc.scroll_y > 0.0);
        let target = doc.fragment_target_id();
        assert_eq!(
            doc.get_node(target).unwrap().style.text.color,
            crate::Color::rgb(255, 0, 0)
        );
    }

    #[test]
    fn fragment_history_shares_live_state_and_restores_cached_document_group() {
        let mut view = fragment_test_view();
        let input = view.document().unwrap().get_element_by_id("value").unwrap();
        view.navigate_history("https://example.test/page#target".into(), 2, false);
        view.paint_into(&mut Pixmap::new(360, 180).unwrap(), 0, 0, 1.0);
        let target_scroll = view.document().unwrap().scroll_y;
        view.stream_frame
            .as_mut()
            .unwrap()
            .doc
            .set_value(input, "shared");
        view.navigate_history("https://example.test/page".into(), 1, true);
        assert_eq!(view.document().unwrap().scroll_y, 0.0);
        assert_eq!(
            crate::types::input_value(view.document().unwrap().get_node(input).unwrap()),
            "shared"
        );
        view.navigate_history("https://example.test/page#target".into(), 2, true);
        assert_eq!(view.document().unwrap().scroll_y, target_scroll);
        view.navigate_history("about:other-page".into(), 3, false);
        assert_eq!(view.history_cache.len(), 1);
        view.navigate_history("https://example.test/page".into(), 1, true);
        assert_eq!(view.url(), "https://example.test/page");
        assert!(!view.loading);
        assert_eq!(
            crate::types::input_value(view.document().unwrap().get_node(input).unwrap()),
            "shared"
        );
        assert_eq!(view.document().unwrap().scroll_y, 0.0);
        view.navigate_history("https://example.test/page#target".into(), 2, true);
        assert_eq!(view.document().unwrap().scroll_y, target_scroll);
        assert!(view.history_cache.is_empty());
    }

    #[test]
    fn fragment_hash_events_are_queued_with_url_payloads() {
        let mut view = fragment_test_view();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let observed = seen.clone();
        let doc = &mut view.stream_frame.as_mut().unwrap().doc;
        doc.add_event_listener(
            doc.root.node_id,
            "hashchange",
            Box::new(move |event, _| {
                assert!(event.is_trusted);
                observed
                    .lock()
                    .unwrap()
                    .push((event.old_url.clone(), event.new_url.clone()));
            }),
            crate::dom::events::ListenerOptions::default(),
        );
        view.navigate("https://example.test/page#legacy".into());
        assert!(seen.lock().unwrap().is_empty());
        view.drive_idle_for_test();
        assert_eq!(
            seen.lock().unwrap().as_slice(),
            &[(
                "https://example.test/page".to_string(),
                "https://example.test/page#legacy".to_string()
            )]
        );
        view.navigate("https://example.test/page#legacy".into());
        view.drive_idle_for_test();
        assert_eq!(seen.lock().unwrap().len(), 1);
        assert_ne!(view.document().unwrap().fragment_target_id(), 0);
        view.navigate("https://example.test/page#caf%C3%A9".into());
        assert_eq!(
            view.document().unwrap().fragment_target_id(),
            view.document().unwrap().get_element_by_id("café").unwrap()
        );
    }

    #[test]
    fn late_streaming_results_do_not_undo_fragment_navigation() {
        let mut view = fragment_test_view();
        view.loading = true;
        let load_id = view.load_id;
        view.navigate("https://example.test/page#target".into());
        view.tx
            .send(BrowserViewLoadResult::Complete {
                load_id,
                url: "https://example.test/page".into(),
                html: String::new(),
            })
            .unwrap();
        view.poll();
        assert_eq!(view.url(), "https://example.test/page#target");
        assert_eq!(view.load_id, load_id);
        assert!(!view.loading);
    }

    #[test]
    fn fragment_scroll_waits_for_streamed_target_without_restarting_load() {
        let url = "https://example.test/stream";
        let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
        view.url = url.into();
        view.loading = true;
        view.stream_frame = Some(EngineFrame::empty(360.0, 180.0));
        view.stream_frame.as_mut().unwrap().start_streaming(url);
        view.feed_streaming_chunk(
            url,
            "<!doctype html><body><p>First chunk</p><div style='height:400px'></div>",
        );
        view.update_streamed_frame_before_paint();
        let load_id = view.load_id;
        view.navigate("https://example.test/stream#late".into());
        view.paint_into(&mut Pixmap::new(360, 180).unwrap(), 0, 0, 1.0);
        assert!(view.fragment_scroll_pending);
        view.feed_streaming_chunk(
            url,
            "<h2 id=late>Late target</h2><div style='height:200px'></div></body>",
        );
        view.update_streamed_frame_before_paint();
        assert!(!view.defer_queued_html_layout(), "explicitly committed target geometry must be paintable");
        assert!(view.document().unwrap().get_element_by_id("late").is_some());
        view.paint_into(&mut Pixmap::new(360, 180).unwrap(), 0, 0, 1.0);
        assert!(!view.fragment_scroll_pending);
        assert!(view.document().unwrap().scroll_y > 0.0);
        assert!(view.loading);
        assert_eq!(view.load_id, load_id);
    }

    #[test]
    fn streamed_idle_scheduler_leaves_clean_app_frames_untouched() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.stream_frame = Some(EngineFrame::empty(480.0, 320.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(base, "<!doctype html><body><input><p>Ready</p>");
        view.stream_frame.as_mut().unwrap().finish_loading();
        assert!(view.update_streamed_frame_before_paint());
        let updated = Instant::now() - Duration::from_secs(1);
        view.last_stream_frame_update = Some(updated);
        let generation = view.stream_frame.as_ref().unwrap().doc.layout_generation;
        assert!(!view.stream_update_pending());
        for _ in 0..32 {
            assert!(!view.drive_idle_for_test());
            assert_eq!(view.last_stream_frame_update, Some(updated));
            assert_eq!(view.stream_frame.as_ref().unwrap().doc.layout_generation, generation);
        }
    }

    #[test]
    fn streamed_idle_scheduler_preserves_raw_style_and_layout_requests() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.stream_frame = Some(EngineFrame::empty(480.0, 320.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(base, "<!doctype html><body><p id=message>Ready</p>");
        view.stream_frame.as_mut().unwrap().finish_loading();
        assert!(view.update_streamed_frame_before_paint());
        view.last_stream_frame_update = Some(Instant::now() - Duration::from_secs(1));
        view.stream_frame.as_mut().unwrap().doc.style_dirty = true;
        assert!(view.stream_update_pending());
        assert!(view.drive_idle_for_test());
        assert!(!view.stream_frame.as_ref().unwrap().doc.style_dirty);

        let frame = view.stream_frame.as_mut().unwrap();
        let id = frame.doc.get_element_by_id("message").unwrap();
        frame.doc.find_webcore_for_layout_mut(id).unwrap().layout.layout_dirty = true;
        view.last_stream_frame_update = Some(Instant::now() - Duration::from_secs(1));
        assert!(view.stream_update_pending());
        assert!(view.drive_idle_for_test());
        assert!(!view.stream_frame.as_ref().unwrap().doc.has_dirty_layout());
    }

    #[test]
    fn streamed_idle_scheduler_skips_redundant_updates_but_not_dirty_frames() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.stream_frame = Some(EngineFrame::empty(480.0, 320.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(base, "<!doctype html><body><p>Ready</p>");
        assert!(view.update_streamed_frame_before_paint());
        view.last_stream_frame_update = Some(Instant::now() + Duration::from_secs(1));
        assert!(!view.stream_frame_update_due());

        view.stream_frame.as_mut().unwrap().mark_paint_dirty();
        assert!(!view.stream_frame_update_due());

        view.stream_frame.as_mut().unwrap().mark_style_dirty();
        assert!(view.stream_frame_update_due());
    }

    #[test]
    fn video_overlay_toggle_does_not_advance_the_frame_clock() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.stream_frame = Some(EngineFrame::empty(480.0, 320.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(base, "<!doctype html><body><video id=clip></video>");
        assert!(view.update_streamed_frame_before_paint());
        let id = view.document().unwrap().get_element_by_id("clip").unwrap();
        let updated_at = view.last_stream_frame_update;
        view.stream_frame
            .as_mut()
            .unwrap()
            .doc
            .needs_animation_frame = true;

        assert!(view.set_external_video_overlay(id, true));
        assert_eq!(view.last_stream_frame_update, updated_at);
        assert!(!view.set_external_video_overlay(id, true));
    }

    #[test]
    fn animation_deadline_is_due_even_when_previous_update_finished_late() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.stream_frame = Some(EngineFrame::empty(480.0, 320.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(base, "<!doctype html><body><p>Ready</p>");
        view.stream_frame.as_mut().unwrap().finish_loading();
        assert!(view.update_streamed_frame_before_paint());
        assert!(!view.stream_frame.as_ref().unwrap().needs_immediate_update());
        let start = Instant::now();
        let deadline = start + ANIMATION_FRAME_INTERVAL;
        view.next_frame_deadline = Some(deadline);
        view.last_stream_frame_update = Some(start + Duration::from_millis(2));
        assert!(!view.stream_frame_update_due_at(deadline - Duration::from_nanos(1)));
        assert!(view.stream_frame_update_due_at(deadline));
        assert!(view.stream_frame_update_due_at(deadline + Duration::from_millis(1)));
    }

    #[test]
    fn animation_deadlines_do_not_add_paint_time_to_each_frame() {
        let start = Instant::now();
        let interval = Duration::from_nanos(16_666_667);
        let first = next_frame_deadline(None, start, interval);
        assert_eq!(first, start + interval);
        assert_eq!(
            next_frame_deadline(Some(first), start + Duration::from_millis(8), interval),
            first
        );
        assert_eq!(
            next_frame_deadline(Some(first), first + Duration::from_millis(8), interval),
            start + interval * 2,
        );
        assert_eq!(
            next_frame_deadline(Some(first), first + Duration::from_millis(40), interval),
            start + interval * 4,
        );
        assert_eq!(
            next_frame_deadline(
                Some(start + BACKGROUND_MEDIA_INTERVAL),
                start,
                ANIMATION_FRAME_INTERVAL,
            ),
            start + ANIMATION_FRAME_INTERVAL,
            "a visible animation must not inherit a distant background-media deadline"
        );
    }

    #[test]
    fn decoded_media_arrival_bypasses_background_deadline() {
        let mut view = BrowserView::new(320.0, 180.0, PageLoadOptions::default());
        let doc = crate::html::parse_html("<video id='clip' src='clip.mp4'></video>");
        let mut frame = EngineFrame::new(doc, 320.0, 180.0);
        let id = frame.doc.get_element_by_id("clip").unwrap();
        assert!(frame.doc.media_play(id));
        assert!(frame.update_frame());
        frame.doc.get_box_by_id_mut(id).unwrap().layout.border_rect =
            crate::types::Rect::new(0.0, 3000.0, 80.0, 60.0);
        view.stream_frame = Some(frame);
        view.last_stream_frame_update = Some(Instant::now());
        assert_eq!(view.stream_frame_interval(), BACKGROUND_MEDIA_INTERVAL);
        assert!(!view.stream_frame_update_due());

        view.stream_frame
            .as_ref()
            .unwrap()
            .signal_video_update_for_test();
        assert!(
            !view.stream_frame_update_due(),
            "offscreen decoded frames should wait for the background media tick"
        );
        view.stream_frame
            .as_mut()
            .unwrap()
            .doc
            .get_box_by_id_mut(id)
            .unwrap()
            .layout
            .border_rect = crate::types::Rect::new(0.0, 0.0, 80.0, 60.0);
        assert!(
            view.stream_frame_update_due(),
            "a visible decoded frame is urgent"
        );
        view.stream_frame
            .as_mut()
            .unwrap()
            .doc
            .get_box_by_id_mut(id)
            .unwrap()
            .layout
            .border_rect = crate::types::Rect::new(0.0, 3000.0, 80.0, 60.0);
        view.stream_frame
            .as_ref()
            .unwrap()
            .signal_urgent_video_update_for_test();
        assert!(view.stream_frame_update_due());
    }

    #[test]
    fn file_document_relative_links_stay_file_urls() {
        let target = resolve_browser_target(
            "overflow.html",
            "file:///tmp/webcore/examples/html/demo.html",
            "file:///tmp/webcore/examples/html/demo.html",
        );
        assert_eq!(target, "file:///tmp/webcore/examples/html/overflow.html");

        let explicit = resolve_browser_target(
            "file:///tmp/webcore/examples/html/forms_demo.html",
            "file:///tmp/webcore/examples/html/demo.html",
            "file:///tmp/webcore/examples/html/demo.html",
        );
        assert_eq!(
            explicit,
            "file:///tmp/webcore/examples/html/forms_demo.html"
        );
    }

    #[test]
    fn right_mouse_button_dispatches_contextmenu_with_button_two() {
        let seen = Arc::new(Mutex::new(None::<u8>));
        let mut doc = crate::parse_html(
            r#"<html><body style="margin:0"><div id="target" style="width:120px;height:80px"></div></body></html>"#,
        );
        let target = doc.get_element_by_id("target").unwrap();
        let seen_listener = seen.clone();
        doc.add_event_listener(
            target,
            "contextmenu",
            Box::new(move |evt, _doc| {
                *seen_listener.lock().unwrap() = Some(evt.button);
            }),
            crate::dom::events::ListenerOptions::default(),
        );

        let mut view = BrowserView::new(240.0, 160.0, PageLoadOptions::default());
        view.doc = Some(crate::browser::BrowserDocument::new(doc));
        view.layout_active();
        let rect = view
            .doc
            .as_ref()
            .unwrap()
            .read()
            .get_box_by_id(target)
            .unwrap()
            .layout
            .border_rect;
        let x = rect.x + rect.w * 0.5;
        let y = rect.y + rect.h * 0.5;

        view.handle_mouse_button(HtmlEventType::MouseDown, x, y, 2);
        assert!(view.take_context_menu_request().is_none());
        view.handle_mouse_button(HtmlEventType::MouseUp, x, y, 2);

        assert_eq!(*seen.lock().unwrap(), Some(2));
        assert_eq!(view.take_context_menu_request(), Some(ContextMenuRequest { target, x, y }));
        assert!(view.take_context_menu_request().is_none());
        assert!(!view.document().unwrap().stylesheet.inspect_mode);
    }

    #[test]
    fn contextmenu_bubbles_and_prevent_default_suppresses_host_menu() {
        let mut doc = crate::parse_html("<body style='margin:0'><div id='parent'><button id='target'>Menu</button></div></body>");
        let target = doc.get_element_by_id("target").unwrap();
        let parent = doc.get_element_by_id("parent").unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let captured = seen.clone();
        doc.add_event_listener(parent, "contextmenu", Box::new(move |event, _| {
            captured.lock().unwrap().push((event.target, event.button, event.ctrl_key,
                event.shift_key, event.alt_key, event.meta_key));
            event.prevent_default();
        }), crate::dom::events::ListenerOptions::default());
        let mut view = BrowserView::new(240.0, 160.0, PageLoadOptions::default());
        view.doc = Some(crate::browser::BrowserDocument::new(doc));
        view.layout_active();
        let rect = view.document().unwrap().get_box_by_id(target).unwrap().layout.border_rect;
        let (x, y) = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
        for kind in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
            view.handle_mouse_button_with_modifiers(kind, x, y, 2, true, true, true, true);
        }
        assert_eq!(*seen.lock().unwrap(), vec![(target, 2, true, true, true, true)]);
        assert!(view.take_context_menu_request().is_none());
        assert!(!view.document().unwrap().stylesheet.inspect_mode);
    }

    #[test]
    fn contextmenu_does_not_activate_range_or_arm_primary_drag() {
        let doc = crate::parse_html("<body style='margin:0'><input id='target' type='range' min='0' max='100' value='25' style='width:200px'></body>");
        let target = doc.get_element_by_id("target").unwrap();
        let mut view = BrowserView::new(240.0, 160.0, PageLoadOptions::default());
        view.doc = Some(crate::browser::BrowserDocument::new(doc));
        view.layout_active();
        let rect = view.document().unwrap().get_box_by_id(target).unwrap().layout.border_rect;
        let (x, y) = (rect.right() - 4.0, rect.y + rect.h / 2.0);
        for kind in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
            view.handle_mouse_button(kind, x, y, 2);
            let doc = view.document().unwrap();
            assert_eq!(crate::types::input_value(doc.get_box_by_id(target).unwrap()), "25");
            assert_eq!(doc.drag_source, 0);
            assert_eq!(doc.dragging_range, 0);
        }
        assert!(view.take_context_menu_request().is_some());
    }

    #[test]
    fn browser_document_attachment_cancels_the_previous_native_touch() {
        use crate::dom::events::{ListenerOptions, WINDOW_TARGET};
        use winit::dpi::PhysicalPosition;
        use winit::event::{DeviceId, Touch, TouchPhase};

        let html = "<!doctype html><style>body{margin:0}#owner{width:80px;height:50px}</style><div id=owner></div>";
        let mut old = crate::parse_html(html);
        let owner = old.get_element_by_id("owner").unwrap();
        let trace = Arc::new(Mutex::new(Vec::new()));
        let observed = trace.clone();
        old.add_event_listener(WINDOW_TARGET, "touchcancel", Box::new(move |event, _| {
            observed.lock().unwrap().push(event.target);
        }), ListenerOptions::capture(true));
        let mut replacement = crate::parse_html(html);
        assert_eq!(replacement.get_element_by_id("owner"), Some(owner));
        replacement.add_event_listener(WINDOW_TARGET, "touchend", Box::new(|_, _| {
            panic!("a late contact end must not be delivered into the replacement");
        }), ListenerOptions::capture(true));

        let mut view = BrowserView::new(190.0, 120.0, PageLoadOptions::default());
        let touch = |phase| WindowEvent::Touch(Touch {
            device_id: DeviceId::dummy(), phase,
            location: PhysicalPosition::new(12.0, 10.0), force: None, id: 17,
        });
        view.attach_document(crate::browser::BrowserDocument::new(old));
        view.handle_window_event(&touch(TouchPhase::Started));
        view.attach_document(crate::browser::BrowserDocument::new(replacement));
        assert_eq!(*trace.lock().unwrap(), [owner]);
        view.handle_window_event(&touch(TouchPhase::Ended));
        assert_eq!(*trace.lock().unwrap(), [owner]);
    }

    #[test]
    fn captured_browser_mouse_release_clicks_the_pointerup_owner() {
        use crate::dom::events::{ListenerOptions, WINDOW_TARGET};
        use crate::types::input_mouse::MOUSE_POINTER_ID;

        let mut doc = crate::parse_html(
            "<style>body{margin:0}div{position:absolute;top:0;width:70px;height:50px}             #press{left:0;width:12px}#owner{left:100px}#peer{left:12px}</style>             <div id=press></div><div id=owner></div><div id=peer></div>",
        );
        let press = doc.get_element_by_id("press").unwrap();
        let owner = doc.get_element_by_id("owner").unwrap();
        let peer = doc.get_element_by_id("peer").unwrap();
        doc.add_event_listener(press, "pointerdown", Box::new(move |event, doc| {
            assert_eq!(event.target, press);
            assert_eq!(doc.set_pointer_capture(owner, MOUSE_POINTER_ID), Ok(()));
        }), ListenerOptions::default());

        let trace = Arc::new(Mutex::new(Vec::new()));
        for kind in ["gotpointercapture", "pointermove", "pointerup", "lostpointercapture", "click"] {
            let trace = trace.clone();
            doc.add_event_listener(WINDOW_TARGET, kind, Box::new(move |event, doc| {
                trace.lock().unwrap().push((
                    event.event_type.clone(),
                    event.target,
                    doc.has_pointer_capture(owner, MOUSE_POINTER_ID),
                ));
            }), ListenerOptions::capture(true));
        }

        let mut view = BrowserView::new(250.0, 100.0, PageLoadOptions::default());
        view.doc = Some(crate::browser::BrowserDocument::new(doc));
        view.layout_active();
        view.handle_mouse_button(HtmlEventType::MouseDown, 10.0, 12.0, 0);
        view.handle_mouse_move(13.0, 14.0);
        assert_eq!(view.document().unwrap().element_from_point(13.0, 14.0), Some(peer));
        view.handle_mouse_button(HtmlEventType::MouseUp, 13.0, 14.0, 0);
        assert_eq!(*trace.lock().unwrap(), vec![
            ("gotpointercapture".to_owned(), owner, true),
            ("pointermove".to_owned(), owner, true),
            ("pointerup".to_owned(), owner, true),
            ("lostpointercapture".to_owned(), owner, false),
            ("click".to_owned(), owner, false),
        ]);
    }

    #[test]
    fn resize_grip_drag_reflows_without_clicking_element() {
        let clicks = Arc::new(Mutex::new(0usize));
        let mut doc = crate::parse_html(
            r#"<html><body style="margin:0"><div id="box" style="width:80px;height:60px;overflow:hidden;resize:both"></div></body></html>"#,
        );
        let id = doc.get_element_by_id("box").unwrap();
        let observed = clicks.clone();
        doc.add_event_listener(
            id,
            "click",
            Box::new(move |_, _| *observed.lock().unwrap() += 1),
            crate::dom::events::ListenerOptions::default(),
        );
        let mut view = BrowserView::new(240.0, 160.0, PageLoadOptions::default());
        view.doc = Some(crate::browser::BrowserDocument::new(doc));
        view.layout_active();
        let rect = view
            .doc
            .as_ref()
            .unwrap()
            .read()
            .get_node(id)
            .unwrap()
            .layout
            .border_rect;
        let press = (rect.x + rect.w - 5.0, rect.y + rect.h - 5.0);
        assert_eq!(view.cursor_at(press.0, press.1), CSSCursor::SEResize);
        view.handle_mouse_button(HtmlEventType::MouseDown, press.0, press.1, 0);
        view.handle_mouse_move(press.0 + 20.0, press.1 + 10.0);
        view.handle_mouse_button(HtmlEventType::MouseUp, press.0 + 20.0, press.1 + 10.0, 0);
        assert_eq!(
            view.doc
                .as_ref()
                .unwrap()
                .read()
                .get_node(id)
                .unwrap()
                .layout
                .border_rect,
            rect,
            "resize input must coalesce geometry work until the next frame"
        );
        let mut target = Pixmap::new(240, 160).unwrap();
        view.paint_into(&mut target, 0, 0, 1.0);

        let doc = view.doc.as_ref().unwrap().read();
        let resized = doc.get_node(id).unwrap().layout.border_rect;
        assert!(
            (resized.w - rect.w - 20.0).abs() < 1.0,
            "width: {resized:?}"
        );
        assert!(
            (resized.h - rect.h - 10.0).abs() < 1.0,
            "height: {resized:?}"
        );
        assert_eq!(*clicks.lock().unwrap(), 0);
    }

    #[test]
    fn implicit_submission_uses_default_button_and_blocking_fields() {
        for (markup, expected) in [
            (
                "<form id=f action='/submit'><input id=t name=q value=hello><button name=go value=first>Go</button><button name=go value=second>Other</button></form>",
                "https://example.test/submit?q=hello&go=first",
            ),
            (
                "<button form=f name=go value=external formaction='/other'>Go</button><form id=f action='/submit'><input id=t name=q value=hello><button>Internal</button></form>",
                "https://example.test/other?go=external&q=hello",
            ),
            (
                "<form id=f action='/submit'><input id=t name=q value=hello><input type=image name=map><button>Other</button></form>",
                "https://example.test/submit?q=hello&map.x=0&map.y=0",
            ),
            (
                "<form id=f action='/submit'><input id=t name=q value=hello><button disabled>Blocked</button><button>Other</button></form>",
                "https://example.test/form",
            ),
            (
                "<form id=f action='/submit'><input id=t name=q value=hello><input name=second></form>",
                "https://example.test/form",
            ),
            (
                "<form id=f action='/submit'><input id=t name=q value=hello formaction='/invalid' formmethod=post></form>",
                "https://example.test/submit?q=hello",
            ),
            (
                "<form id=f action='/submit'><input id=t name=q required><button formnovalidate name=go value=unchecked>Go</button></form>",
                "https://example.test/submit?q=&go=unchecked",
            ),
        ] {
            let mut doc = crate::parse_html(markup);
            let text = doc.get_element_by_id("t").unwrap();
            doc.focus(text);
            let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
            view.url = "https://example.test/form".into();
            view.doc = Some(crate::browser::BrowserDocument::new(doc));
            assert!(view.submit_focused_text_control(), "{markup}");
            assert_eq!(view.url, expected, "{markup}");
        }
    }

    #[test]
    fn textarea_placeholder_soft_wrap_uses_control_font_without_pseudo_rule() {
        let doc = crate::parse_html(
            "<body style='background:white'><textarea id=t placeholder='alpha beta gamma delta epsilon zeta' style='width:95px;height:120px;border:0;padding:0;color:black;background:white;font:20px/30px sans-serif'></textarea></body>",
        );
        let id = doc.get_element_by_id("t").unwrap();
        let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
        view.attach_document(crate::browser::BrowserDocument::new(doc));
        let rect = view
            .document()
            .unwrap()
            .get_node(id)
            .unwrap()
            .layout
            .content_rect;
        let mut target = Pixmap::new(360, 180).unwrap();
        view.paint_into(&mut target, 0, 0, 1.0);
        let second_line_has_text = (rect.y as u32 + 35..rect.y as u32 + 55).any(|y| {
            (rect.x as u32 + 2..(rect.x + rect.w) as u32 - 2).any(|x| {
                let offset = (y * target.width() + x) as usize * 4;
                let pixel = &target.data()[offset..offset + 4];
                pixel[0] < 200 && pixel[1] < 200 && pixel[2] < 200
            })
        });
        assert!(
            second_line_has_text,
            "default placeholder must paint its second visual row"
        );
    }

    #[test]
    fn textarea_soft_wrapping_publishes_scroll_extent_and_reveals_caret() {
        for scale in [1.0, 2.0] {
            let doc = crate::parse_html(
                "<textarea id=t style='width:95px;height:35px;font:20px/30px sans-serif'>alpha beta gamma delta epsilon zeta</textarea>",
            );
            let id = doc.get_element_by_id("t").unwrap();
            let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
            view.attach_document(crate::browser::BrowserDocument::new(doc));
            {
                let mut doc = view.doc.as_ref().unwrap().write();
                let node = doc.get_node(id).unwrap();
                assert!(
                    node.layout.scroll_height > 90.0,
                    "wrapped extent: {:?}",
                    node.layout
                );
                doc.focus(id);
            }
            view.handle_key(HtmlEventType::KeyDown, 35, None, false, false, false, false);
            let mut target = Pixmap::new((360.0 * scale) as u32, (180.0 * scale) as u32).unwrap();
            view.paint_into(&mut target, 0, 0, scale);
            let doc = view.document().unwrap();
            let node = doc.get_node(id).unwrap();
            assert_eq!(
                node.input_cursor,
                crate::types::input_value(node).chars().count()
            );
            assert!(
                node.layout.scroll_top > 0.0,
                "wrapped caret reveal, scale={scale}"
            );
        }
    }

    #[test]
    fn textarea_wrap_off_reveals_horizontal_caret() {
        let doc = crate::parse_html(
            "<textarea id=t wrap=off style='width:95px;height:60px;font:20px/30px sans-serif'>alpha beta gamma delta epsilon zeta</textarea>",
        );
        let id = doc.get_element_by_id("t").unwrap();
        let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
        view.attach_document(crate::browser::BrowserDocument::new(doc));
        view.doc.as_ref().unwrap().write().focus(id);
        view.handle_key(HtmlEventType::KeyDown, 35, None, false, false, false, false);
        view.paint_into(&mut Pixmap::new(360, 180).unwrap(), 0, 0, 1.0);
        assert!(
            view.document()
                .unwrap()
                .get_node(id)
                .unwrap()
                .layout
                .scroll_left
                > 0.0
        );
        view.handle_key(HtmlEventType::KeyDown, 36, None, false, false, false, false);
        view.paint_into(&mut Pixmap::new(360, 180).unwrap(), 0, 0, 1.0);
        assert_eq!(
            view.document()
                .unwrap()
                .get_node(id)
                .unwrap()
                .layout
                .scroll_left,
            0.0
        );
    }

    #[test]
    fn content_sized_textarea_uses_wrapped_rows_and_height_limits() {
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html(
            "<textarea id=grow style='field-sizing:content;max-width:95px;font:20px/30px sans-serif'>alpha beta gamma delta epsilon zeta</textarea><textarea id=limit style='field-sizing:content;max-width:95px;max-height:60px;font:20px/30px sans-serif'>alpha beta gamma delta epsilon zeta</textarea>",
            360.0,
        );
        let grow = doc
            .get_node(doc.get_element_by_id("grow").unwrap())
            .unwrap();
        assert!(grow.layout.content_rect.w <= 95.0);
        assert!(grow.layout.content_rect.h >= 90.0);
        let limit = doc
            .get_node(doc.get_element_by_id("limit").unwrap())
            .unwrap();
        assert!(limit.layout.border_rect.h <= 60.0);
        assert!(limit.layout.scroll_height > limit.layout.content_rect.h);
    }

    #[test]
    fn textarea_wrapping_respects_author_break_policy() {
        let mut renderer = crate::Renderer::new();
        for (policy, wraps) in [
            ("", true),
            ("overflow-wrap:normal", false),
            ("overflow-wrap:normal;word-break:break-all", true),
            ("white-space:pre;word-break:break-all", false),
        ] {
            let doc = renderer.load_html(&format!(
                "<textarea id=t style='width:95px;height:60px;font:20px/30px sans-serif;{policy}'>ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz</textarea>"
            ), 360.0);
            let node = doc.get_node(doc.get_element_by_id("t").unwrap()).unwrap();
            assert_eq!(
                node.layout.scroll_height > node.layout.content_rect.h,
                wraps,
                "{policy}"
            );
            assert_eq!(
                node.layout.scroll_width > node.layout.content_rect.w,
                !wraps,
                "{policy}"
            );
        }
    }

    #[test]
    fn textarea_wrap_off_is_a_cascadable_ua_default() {
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html(
            "<textarea id=off wrap=off style='width:95px;height:60px;font:20px/30px sans-serif'>alpha beta gamma delta epsilon</textarea><textarea id=override wrap=off style='white-space:pre-wrap;width:95px;height:60px;font:20px/30px sans-serif'>alpha beta gamma delta epsilon</textarea>",
            360.0,
        );
        let off = doc.get_node(doc.get_element_by_id("off").unwrap()).unwrap();
        assert_eq!(off.style.text.white_space, crate::types::WhiteSpace::Pre);
        assert!(off.layout.scroll_width > off.layout.content_rect.w);
        assert_eq!(off.layout.scroll_height, off.layout.content_rect.h);
        let wrapped = doc
            .get_node(doc.get_element_by_id("override").unwrap())
            .unwrap();
        assert!(wrapped.layout.scroll_height > wrapped.layout.content_rect.h);
    }

    #[test]
    fn textarea_system_colors_are_cascadable_ua_defaults() {
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html(
            "<body style='background:black;color:red'><textarea id=default></textarea><textarea id=authored style='background:transparent;color:inherit'></textarea>",
            360.0,
        );
        let default = doc
            .get_node(doc.get_element_by_id("default").unwrap())
            .unwrap();
        assert_eq!(
            default.style.background.background_color,
            crate::types::Color::rgb(255, 255, 255)
        );
        assert_eq!(default.style.text.color, crate::types::Color::rgb(0, 0, 0));
        let authored = doc
            .get_node(doc.get_element_by_id("authored").unwrap())
            .unwrap();
        assert_eq!(authored.style.background.background_color.a, 0);
        assert_eq!(authored.style.text.color, crate::types::Color::rgb(255, 0, 0));
    }

    #[test]
    fn keyboard_cancellation_precedes_tab_and_implicit_submission() {
        for (code, name) in [(9, "Tab"), (13, "Enter")] {
            let mut doc = crate::parse_html(
                "<form action='/submit'><input id=t name=q value=hello><button>Go</button></form>",
            );
            let id = doc.get_element_by_id("t").unwrap();
            let keys = Arc::new(Mutex::new(0));
            let observed = keys.clone();
            doc.add_event_listener(
                id,
                "keydown",
                Box::new(move |event, _| {
                    assert_eq!(event.key, name);
                    *observed.lock().unwrap() += 1;
                    event.prevent_default();
                }),
                crate::dom::events::ListenerOptions::default(),
            );
            doc.focus(id);
            let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
            view.url = "https://example.test/form".into();
            view.doc = Some(crate::browser::BrowserDocument::new(doc));
            view.handle_key(
                HtmlEventType::KeyDown,
                code,
                None,
                false,
                false,
                false,
                false,
            );
            assert_eq!(*keys.lock().unwrap(), 1);
            assert_eq!(view.url, "https://example.test/form");
            assert_eq!(view.document().unwrap().focused_box, id);
        }
    }

    #[test]
    fn keyboard_enter_activates_links_and_image_submitters() {
        for (markup, target) in [
            (
                "<a id=go href='#next'>Next</a><div id=next>Destination</div>",
                "https://example.test/form#next",
            ),
            (
                "<form action='/submit'><input id=go type=image name=pic></form>",
                "https://example.test/submit?pic.x=0&pic.y=0",
            ),
            (
                "<form action='/submit'><button id=go name=action value=go>Go</button></form>",
                "https://example.test/submit?action=go",
            ),
        ] {
            let mut doc = crate::parse_html(markup);
            let id = doc.get_element_by_id("go").unwrap();
            doc.focus(id);
            let count = Arc::new(Mutex::new(0));
            let observed = count.clone();
            doc.add_event_listener(
                id,
                "click",
                Box::new(move |event, _| {
                    assert!(event.is_trusted);
                    *observed.lock().unwrap() += 1;
                }),
                crate::dom::events::ListenerOptions::default(),
            );
            let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
            view.url = "https://example.test/form".into();
            view.doc = Some(crate::browser::BrowserDocument::new(doc));
            assert!(view.handle_key(HtmlEventType::KeyDown, 13, None, false, false, false, false));
            assert_eq!(view.url, target, "{markup}");
            assert_eq!(*count.lock().unwrap(), 1);
        }
    }

    #[test]
    fn keyboard_space_activates_once_on_release_and_shows_pressed_state() {
        let mut doc = crate::parse_html("<input id=go type=checkbox>");
        let id = doc.get_element_by_id("go").unwrap();
        doc.focus(id);
        let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
        view.doc = Some(crate::browser::BrowserDocument::new(doc));
        for repetition in 0..3 {
            assert_eq!(
                view.handle_key(
                    HtmlEventType::KeyDown,
                    32,
                    Some(' '),
                    false,
                    false,
                    false,
                    false
                ),
                repetition == 0
            );
            assert!(!view.document().unwrap().get_node(id).unwrap().checkedness);
            assert_eq!(view.document().unwrap().active_box, id);
        }
        assert!(view.handle_key(
            HtmlEventType::KeyUp,
            32,
            Some(' '),
            false,
            false,
            false,
            false
        ));
        assert!(view.document().unwrap().get_node(id).unwrap().checkedness);
        assert_eq!(view.document().unwrap().active_box, 0);
        view.handle_key(
            HtmlEventType::KeyUp,
            32,
            Some(' '),
            false,
            false,
            false,
            false,
        );
        assert!(view.document().unwrap().get_node(id).unwrap().checkedness);
    }

    #[test]
    fn repeated_held_space_does_not_recascade_or_repaint() {
        let doc = crate::parse_html("<button id=go type=button>Go</button>");
        let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
        view.attach_document(crate::browser::BrowserDocument::new(doc));
        view.handle_key(HtmlEventType::KeyDown, 9, None, false, false, false, false);
        let mut target = Pixmap::new(360, 180).unwrap();
        view.paint_into(&mut target, 0, 0, 1.0);
        assert!(view.handle_key(
            HtmlEventType::KeyDown,
            32,
            Some(' '),
            false,
            false,
            false,
            false
        ));
        view.paint_into(&mut target, 0, 0, 1.0);
        let generation = view.document().unwrap().layout_generation;
        for _ in 0..5 {
            assert!(!view.handle_key(
                HtmlEventType::KeyDown,
                32,
                Some(' '),
                false,
                false,
                false,
                false
            ));
            assert!(!view.document().unwrap().style_dirty);
            assert!(!view.handle_key(
                HtmlEventType::KeyPress,
                32,
                Some(' '),
                false,
                false,
                false,
                false
            ));
            assert!(!view.interaction_layout_pending);
            view.paint_into(&mut target, 0, 0, 1.0);
            assert_eq!(view.document().unwrap().layout_generation, generation);
        }
        assert!(view.handle_key(
            HtmlEventType::KeyUp,
            32,
            Some(' '),
            false,
            false,
            false,
            false
        ));
    }

    #[test]
    fn native_focus_loss_disarms_input_without_activation_or_synchronous_layout() {
        for keyboard in [false, true] {
            let doc = crate::parse_html("<input id=go type=checkbox>");
            let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
            view.attach_document(crate::browser::BrowserDocument::new(doc));
            let go = view.document().unwrap().get_element_by_id("go").unwrap();
            let rect = view
                .document()
                .unwrap()
                .get_node(go)
                .unwrap()
                .layout
                .border_rect;
            let point = (rect.x + 2.0, rect.y + 2.0);
            if keyboard {
                view.handle_key(HtmlEventType::KeyDown, 9, None, false, false, false, false);
                view.handle_key(
                    HtmlEventType::KeyDown,
                    32,
                    Some(' '),
                    false,
                    false,
                    false,
                    false,
                );
            } else {
                view.handle_mouse_button(HtmlEventType::MouseDown, point.0, point.1, 0);
            }
            let generation = view.document().unwrap().layout_generation;
            view.handle_window_event(&WindowEvent::ModifiersChanged(
                winit::event::Modifiers::from(
                    winit::keyboard::ModifiersState::SHIFT
                        | winit::keyboard::ModifiersState::CONTROL,
                ),
            ));
            assert!(view.is_shift_held());
            view.handle_window_event(&WindowEvent::Focused(false));
            assert!(!view.is_shift_held());
            {
                let doc = view.document().unwrap();
                assert_eq!(doc.active_box, 0);
                assert_eq!(doc.keyboard_space_target, 0);
                assert_eq!(doc.mousedown_target, 0);
                assert_eq!(doc.layout_generation, generation);
            }
            if keyboard {
                view.handle_key(
                    HtmlEventType::KeyUp,
                    32,
                    Some(' '),
                    false,
                    false,
                    false,
                    false,
                );
            } else {
                view.handle_mouse_button(HtmlEventType::MouseUp, point.0, point.1, 0);
            }
            assert!(!view.document().unwrap().get_node(go).unwrap().checkedness);
            assert!(!view.cancel_input());
        }
    }

    #[test]
    fn keyboard_active_geometry_coalesces_at_paint_and_survives_hover() {
        let doc = crate::parse_html(
            "<style>button{display:block;width:100px;background:blue}\
             button:active{width:160px;background:red}\
             button:hover{color:green}</style><button id=go type=button>Go</button>",
        );
        let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
        view.attach_document(crate::browser::BrowserDocument::new(doc));
        let go = view.document().unwrap().get_element_by_id("go").unwrap();
        view.handle_key(HtmlEventType::KeyDown, 9, None, false, false, false, false);
        let mut target = Pixmap::new(360, 180).unwrap();
        view.paint_into(&mut target, 0, 0, 1.0);
        let generation = view.document().unwrap().layout_generation;
        for _ in 0..3 {
            view.handle_key(
                HtmlEventType::KeyDown,
                32,
                Some(' '),
                false,
                false,
                false,
                false,
            );
            assert_eq!(view.document().unwrap().layout_generation, generation);
        }
        view.paint_into(&mut target, 0, 0, 1.0);
        {
            let doc = view.document().unwrap();
            assert_eq!(doc.layout_generation, generation + 1);
            assert_eq!(doc.get_node(go).unwrap().layout.border_rect.w, 160.0);
            assert_eq!(
                doc.get_node(go).unwrap().style.background.background_color,
                crate::Color::rgb(255, 0, 0)
            );
        }
        let rect = view
            .document()
            .unwrap()
            .get_node(go)
            .unwrap()
            .layout
            .border_rect;
        view.handle_mouse_move(rect.x + 3.0, rect.y + 3.0);
        view.paint_into(&mut target, 0, 0, 1.0);
        {
            let doc = view.document().unwrap();
            let node = doc.get_node(go).unwrap();
            assert_eq!(node.layout.border_rect.w, 160.0);
            assert_eq!(node.style.text.color, crate::Color::rgb(0, 128, 0));
            assert_eq!(node.style.background.background_color, crate::Color::rgb(255, 0, 0));
        }
        view.handle_key(
            HtmlEventType::KeyUp,
            32,
            Some(' '),
            false,
            false,
            false,
            false,
        );
        view.paint_into(&mut target, 0, 0, 1.0);
        let doc = view.document().unwrap();
        assert_eq!(doc.get_node(go).unwrap().layout.border_rect.w, 100.0);
        assert_eq!(
            doc.get_node(go).unwrap().style.background.background_color,
            crate::Color::rgb(0, 0, 255)
        );
    }

    #[test]
    fn keyboard_activation_honors_cancellation_and_disabled_state() {
        for (markup, canceled) in [
            ("<a id=go href='/next'>Next</a>", "click"),
            ("<a id=go href='/next'>Next</a>", "keydown"),
            (
                "<form action='/submit'><button id=go>Go</button></form>",
                "click",
            ),
            (
                "<form action='/submit'><button id=go disabled>Go</button></form>",
                "",
            ),
            ("<div inert><a id=go href='/next'>Next</a></div>", ""),
        ] {
            let mut doc = crate::parse_html(markup);
            let id = doc.get_element_by_id("go").unwrap();
            doc.focus(id);
            if !canceled.is_empty() {
                doc.add_event_listener(
                    id,
                    canceled,
                    Box::new(|event, _| event.prevent_default()),
                    crate::dom::events::ListenerOptions::default(),
                );
            }
            let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
            view.url = "https://example.test/form".into();
            view.doc = Some(crate::browser::BrowserDocument::new(doc));
            view.handle_key(HtmlEventType::KeyDown, 13, None, false, false, false, false);
            assert_eq!(view.url, "https://example.test/form", "{markup} {canceled}");
        }
    }

    #[test]
    fn keyboard_space_cancellation_and_focus_changes_disarm_activation() {
        for cancel in ["keydown", "keyup", "click", "blur"] {
            let mut doc =
                crate::parse_html("<input id=go type=checkbox><button id=other>Other</button>");
            let id = doc.get_element_by_id("go").unwrap();
            let other = doc.get_element_by_id("other").unwrap();
            doc.focus(id);
            if cancel != "blur" {
                doc.add_event_listener(
                    id,
                    cancel,
                    Box::new(|event, _| event.prevent_default()),
                    crate::dom::events::ListenerOptions::default(),
                );
            }
            let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
            view.doc = Some(crate::browser::BrowserDocument::new(doc));
            view.handle_key(
                HtmlEventType::KeyDown,
                32,
                Some(' '),
                false,
                false,
                false,
                false,
            );
            if cancel == "blur" {
                let mut doc = view.active_doc_mut().unwrap();
                doc.focus(other);
                doc.focus(id);
            }
            view.handle_key(
                HtmlEventType::KeyUp,
                32,
                Some(' '),
                false,
                false,
                false,
                false,
            );
            assert!(
                !view.document().unwrap().get_node(id).unwrap().checkedness,
                "{cancel}"
            );
            assert_eq!(view.document().unwrap().keyboard_space_target, 0);
        }
    }

    #[test]
    fn implicit_submission_default_click_can_cancel_before_validation() {
        let mut doc = crate::parse_html(
            "<form action='/submit'><input id=t name=q required><button id=go>Go</button></form>",
        );
        let text = doc.get_element_by_id("t").unwrap();
        let go = doc.get_element_by_id("go").unwrap();
        let clicks = Arc::new(Mutex::new(0));
        let observed = clicks.clone();
        doc.add_event_listener(
            go,
            "click",
            Box::new(move |event, _| {
                *observed.lock().unwrap() += 1;
                assert!(event.is_trusted);
                event.prevent_default();
            }),
            crate::dom::events::ListenerOptions::default(),
        );
        doc.focus(text);
        let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
        view.url = "https://example.test/form".into();
        view.doc = Some(crate::browser::BrowserDocument::new(doc));
        assert!(view.submit_focused_text_control());
        assert_eq!(*clicks.lock().unwrap(), 1);
        assert_eq!(view.url, "https://example.test/form");
        assert!(!view.interaction_layout_pending);
    }

    #[test]
    fn browser_view_submission_validates_before_submit_event() {
        for (form_attrs, button_attrs, should_submit) in [
            ("", "", false),
            ("novalidate", "", true),
            ("", "formnovalidate", true),
        ] {
            let mut doc = crate::parse_html(&format!(
                "<body style='margin:0'><form id=f action='/submit' {form_attrs}><input id=required required name=value><button id=go {button_attrs}>Submit</button></form></body>"
            ));
            let form = doc.get_element_by_id("f").unwrap();
            let required = doc.get_element_by_id("required").unwrap();
            let go = doc.get_element_by_id("go").unwrap();
            let submits = Arc::new(Mutex::new(0));
            let count = submits.clone();
            doc.add_event_listener(
                form,
                "submit",
                Box::new(move |_, _| {
                    *count.lock().unwrap() += 1;
                }),
                crate::dom::events::ListenerOptions::default(),
            );
            let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
            view.url = "https://example.test/form".into();
            view.doc = Some(crate::browser::BrowserDocument::new(doc));
            view.layout_active();
            let rect = view
                .doc
                .as_ref()
                .unwrap()
                .read()
                .get_node(go)
                .unwrap()
                .layout
                .border_rect;
            for kind in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
                view.handle_mouse_button(kind, rect.x + 4.0, rect.y + 4.0, 0);
            }
            assert_eq!(*submits.lock().unwrap(), usize::from(should_submit));
            if should_submit {
                assert_eq!(view.url, "https://example.test/submit?value=");
            } else {
                assert_eq!(view.url, "https://example.test/form");
                assert_eq!(view.doc.as_ref().unwrap().read().focused_box, required);
                assert!(view.interaction_layout_pending);
            }
        }
    }

    #[test]
    fn browser_view_validation_report_blocks_click_and_enter_submission() {
        for control in [
            "<input id=required type=email required name=email>",
            "<input id=required type=email required name=email value=not-an-email>",
            "<input id=required type=checkbox required name=terms>",
        ] {
            for enter in [false, true] {
                let mut doc = crate::parse_html(&format!(
                    "<body style='margin:0'><form id=f action='/submit'><input id=text name=q value=hello>{control}<button id=go>Submit</button></form></body>"
                ));
                doc.base_url = "https://example.test/form".into();
                let form = doc.get_element_by_id("f").unwrap();
                let required = doc.get_element_by_id("required").unwrap();
                let text = doc.get_element_by_id("text").unwrap();
                let go = doc.get_element_by_id("go").unwrap();
                let submits = Arc::new(Mutex::new(0));
                let observed = submits.clone();
                doc.add_event_listener(
                    form, "submit",
                    Box::new(move |event, _| {
                        *observed.lock().unwrap() += 1;
                        event.prevent_default();
                    }),
                    crate::dom::events::ListenerOptions::default(),
                );
                let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
                view.attach_document(crate::browser::BrowserDocument::new(doc));
                if enter {
                    view.document_mut().unwrap().focus(text);
                    assert!(view.handle_key(HtmlEventType::KeyDown, 13, None, false, false, false, false));
                } else {
                    let rect = view.document().unwrap().get_node(go).unwrap().layout.border_rect;
                    for kind in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
                        view.handle_mouse_button(kind, rect.x + rect.w * 0.5, rect.y + rect.h * 0.5, 0);
                    }
                }
                assert_eq!(*submits.lock().unwrap(), 0, "{control}, enter={enter}");
                assert_eq!(view.url(), "https://example.test/form");
                assert!(!view.loading);
                assert!(view.pending_navigate.lock().unwrap().is_none());
                {
                    let doc = view.document().unwrap();
                    assert!(doc.on_form_event.is_none());
                    assert_eq!(doc.focused_box, required);
                    let report = doc.validation_report().expect("engine-owned visible report");
                    assert_eq!(report.node_id, required);
                    assert_eq!(report.message, doc.validation_message(required));
                    assert!(!report.message.is_empty());
                }
                assert!(view.drive_idle_for_test());
                assert!(view.document().unwrap().validation_report().is_some());
            }
        }
    }

    #[test]
    fn browser_view_validation_report_canceled_invalid_blocks_without_bubble() {
        for enter in [false, true] {
            let mut doc = crate::parse_html(
                "<body style='margin:0'><form id=f action='/submit'><input id=text><input id=required type=email required><button id=go>Submit</button></form></body>",
            );
            doc.base_url = "https://example.test/form".into();
            let form = doc.get_element_by_id("f").unwrap();
            let required = doc.get_element_by_id("required").unwrap();
            let text = doc.get_element_by_id("text").unwrap();
            let go = doc.get_element_by_id("go").unwrap();
            let invalids = Arc::new(Mutex::new(0));
            let observed = invalids.clone();
            doc.add_event_listener(
                required, "invalid",
                Box::new(move |event, _| {
                    *observed.lock().unwrap() += 1;
                    event.prevent_default();
                }),
                crate::dom::events::ListenerOptions::default(),
            );
            let submits = Arc::new(Mutex::new(0));
            let observed = submits.clone();
            doc.add_event_listener(
                form, "submit",
                Box::new(move |event, _| {
                    *observed.lock().unwrap() += 1;
                    event.prevent_default();
                }),
                crate::dom::events::ListenerOptions::default(),
            );
            let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
            view.attach_document(crate::browser::BrowserDocument::new(doc));
            if enter {
                view.document_mut().unwrap().focus(text);
                assert!(view.handle_key(HtmlEventType::KeyDown, 13, None, false, false, false, false));
            } else {
                let rect = view.document().unwrap().get_node(go).unwrap().layout.border_rect;
                for kind in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
                    view.handle_mouse_button(kind, rect.x + rect.w * 0.5, rect.y + rect.h * 0.5, 0);
                }
            }
            assert_eq!(*invalids.lock().unwrap(), 1);
            assert_eq!(*submits.lock().unwrap(), 0);
            assert_eq!(view.url(), "https://example.test/form");
            assert!(!view.loading);
            assert!(view.pending_navigate.lock().unwrap().is_none());
            let doc = view.document().unwrap();
            assert!(doc.validation_report().is_none());
            assert!(!doc.validation_report_dirty);
            assert_ne!(doc.focused_box, required);
        }
    }

    #[test]
    fn browser_view_validation_report_submission_bypass_uses_local_callback() {
        for (form_attrs, button_attrs) in [("novalidate", ""), ("", "formnovalidate")] {
            for enter in [false, true] {
                let mut doc = crate::parse_html(&format!(
                    "<body style='margin:0'><form id=f action='/submit' {form_attrs}><input id=text><input id=email type=email required><input id=terms type=checkbox required><button id=go {button_attrs}>Submit</button></form></body>"
                ));
                doc.base_url = "https://example.test/form".into();
                let form = doc.get_element_by_id("f").unwrap();
                let text = doc.get_element_by_id("text").unwrap();
                let go = doc.get_element_by_id("go").unwrap();
                for id in ["email", "terms"] {
                    let control = doc.get_element_by_id(id).unwrap();
                    doc.add_event_listener(
                        control, "invalid",
                        Box::new(|_, _| panic!("bypass must not dispatch invalid")),
                        crate::dom::events::ListenerOptions::default(),
                    );
                }
                let submits = Arc::new(Mutex::new(0));
                let observed = submits.clone();
                doc.add_event_listener(
                    form, "submit",
                    Box::new(move |event, doc| {
                        *observed.lock().unwrap() += 1;
                        assert!(doc.validation_report().is_none());
                        // Capture the local submission path without starting a page load.
                        event.prevent_default();
                    }),
                    crate::dom::events::ListenerOptions::default(),
                );
                let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
                view.attach_document(crate::browser::BrowserDocument::new(doc));
                if enter {
                    view.document_mut().unwrap().focus(text);
                    assert!(view.handle_key(HtmlEventType::KeyDown, 13, None, false, false, false, false));
                } else {
                    let rect = view.document().unwrap().get_node(go).unwrap().layout.border_rect;
                    for kind in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
                        view.handle_mouse_button(kind, rect.x + rect.w * 0.5, rect.y + rect.h * 0.5, 0);
                    }
                }
                assert_eq!(*submits.lock().unwrap(), 1, "{form_attrs}, {button_attrs}, enter={enter}");
                assert_eq!(view.url(), "https://example.test/form");
                assert!(!view.loading);
                assert!(view.pending_navigate.lock().unwrap().is_none());
                let doc = view.document().unwrap();
                assert!(doc.validation_report().is_none());
                assert!(!doc.validation_report_dirty);
            }
        }
    }

    #[test]
    fn browser_view_validation_report_programmatic_wakes_and_dismisses_without_handlers() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let doc = crate::parse_html("<input id=email type=email required>");
        let email = doc.get_element_by_id("email").unwrap();
        let wakes = Arc::new(AtomicUsize::new(0));
        let observed = wakes.clone();
        let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
        view.set_wake_callback(move || { observed.fetch_add(1, Ordering::Relaxed); });
        view.attach_document(crate::browser::BrowserDocument::new(doc));
        let mut target = Pixmap::new(360, 180).unwrap();
        view.paint_into(&mut target, 0, 0, 1.0);
        let before = wakes.load(Ordering::Relaxed);
        {
            let mut doc = view.document_mut().unwrap();
            assert!(doc.on_form_event.is_none());
            assert!(doc.on_navigate.is_none());
            assert!(!doc.report_validity(email));
            assert_eq!(doc.validation_report().unwrap().node_id, email);
            assert!(doc.validation_report_dirty);
        }
        assert!(wakes.load(Ordering::Relaxed) > before);
        assert!(view.drive_idle_for_test());
        view.paint_into(&mut target, 0, 0, 1.0);
        assert!(!view.document().unwrap().validation_report_dirty);
        let before = wakes.load(Ordering::Relaxed);
        assert!(view.handle_key(HtmlEventType::KeyDown, 27, None, false, false, false, false));
        assert!(view.document().unwrap().validation_report().is_none());
        assert!(wakes.load(Ordering::Relaxed) > before);
        assert!(view.drive_idle_for_test());
        view.paint_into(&mut target, 0, 0, 1.0);
        assert!(!view.document().unwrap().validation_report_dirty);

        assert!(!view.document_mut().unwrap().report_validity(email));
        view.paint_into(&mut target, 0, 0, 1.0);
        let before = wakes.load(Ordering::Relaxed);
        view.document_mut().unwrap().set_value(email, "valid@example.test");
        assert!(view.drive_idle_for_test());
        assert!(view.document().unwrap().validation_report().is_none());
        assert!(wakes.load(Ordering::Relaxed) > before);
        view.paint_into(&mut target, 0, 0, 1.0);
        assert!(!view.document().unwrap().validation_report_dirty);
        assert!(view.document_mut().unwrap().report_validity(email));
        assert!(view.document().unwrap().validation_report().is_none());
        assert!(!view.loading);
    }

    #[test]
    fn browser_view_disabled_submitters_do_not_navigate() {
        for markup in [
            "<button id=go disabled>Submit</button>",
            "<input id=go type=submit disabled value=Submit>",
            "<input id=go type=image disabled width=40 height=30 alt=Submit>",
            "<fieldset disabled><button id=go>Submit</button></fieldset>",
        ] {
            let doc = crate::parse_html(&format!(
                "<body style='margin:0'><form action='/submitted'>{markup}</form></body>"
            ));
            let id = doc.get_element_by_id("go").unwrap();
            let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
            view.url = "https://example.test/form".into();
            view.doc = Some(crate::browser::BrowserDocument::new(doc));
            view.layout_active();
            let rect = view
                .doc
                .as_ref()
                .unwrap()
                .read()
                .get_node(id)
                .unwrap()
                .layout
                .border_rect;
            for kind in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
                view.handle_mouse_button(kind, rect.x + 4.0, rect.y + 4.0, 0);
            }
            assert_eq!(view.url, "https://example.test/form", "{markup}");
        }
    }

    #[test]
    fn typing_preserves_relational_validity_cascade() {
        let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
        view.attach_document(crate::browser::BrowserDocument::new(crate::parse_html(
            "<style>#host:has(input:invalid){background:red}#host:has(input:valid){background:blue}input:placeholder-shown{color:red}input:not(:placeholder-shown){color:blue}</style><div id=host><input id=edit required placeholder=Type></div>",
        )));
        let host = view.document().unwrap().get_element_by_id("host").unwrap();
        let edit = view.document().unwrap().get_element_by_id("edit").unwrap();
        let rect = view
            .document()
            .unwrap()
            .get_node(edit)
            .unwrap()
            .layout
            .border_rect;
        view.handle_mouse_button(HtmlEventType::MouseDown, rect.x + 4.0, rect.y + 4.0, 0);
        view.handle_mouse_button(HtmlEventType::MouseUp, rect.x + 4.0, rect.y + 4.0, 0);
        let mut target = Pixmap::new(360, 180).unwrap();
        view.paint_into(&mut target, 0, 0, 1.0);
        for (key, ch, color) in [
            (65, Some('A'), crate::Color::rgb(0, 0, 255)),
            (8, None, crate::Color::rgb(255, 0, 0)),
        ] {
            view.handle_key(HtmlEventType::KeyDown, key, ch, false, false, false, false);
            {
                let doc = view.document().unwrap();
                assert!(doc.native_state_dirty);
                assert!(doc.get_node(host).unwrap().cascade_dirty);
                assert!(doc.get_node(edit).unwrap().cascade_dirty);
            }
            view.paint_into(&mut target, 0, 0, 1.0);
            let doc = view.document().unwrap();
            assert_eq!(doc.get_node(host).unwrap().style.background.background_color, color);
            assert_eq!(doc.get_node(edit).unwrap().style.text.color, color);
        }
    }

    #[test]
    fn typing_plain_control_preserves_geometry_and_repaints_at_each_scale() {
        for scale in [1.0, 2.0] {
            let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
            view.attach_document(crate::browser::BrowserDocument::new(crate::parse_html(
                "<input id=edit type=text placeholder=Type>",
            )));
            let id = view.document().unwrap().get_element_by_id("edit").unwrap();
            let rect = view
                .document()
                .unwrap()
                .get_node(id)
                .unwrap()
                .layout
                .border_rect;
            view.handle_mouse_button(HtmlEventType::MouseDown, rect.x + 4.0, rect.y + 4.0, 0);
            view.handle_mouse_button(HtmlEventType::MouseUp, rect.x + 4.0, rect.y + 4.0, 0);
            let mut target = Pixmap::new((360.0 * scale) as u32, (180.0 * scale) as u32).unwrap();
            view.paint_into(&mut target, 0, 0, scale);
            let before = target.data().to_vec();
            let generation = view.document().unwrap().layout_generation;
            view.handle_key(
                HtmlEventType::KeyDown,
                65,
                Some('A'),
                false,
                false,
                false,
                false,
            );
            assert!(!view.document().unwrap().style_dirty);
            assert!(!view.interaction_layout_pending);
            view.paint_into(&mut target, 0, 0, scale);
            assert_eq!(view.document().unwrap().layout_generation, generation);
            assert_eq!(
                crate::types::input_value(view.document().unwrap().get_node(id).unwrap()),
                "A"
            );
            assert_ne!(
                target.data(),
                before.as_slice(),
                "typed value must repaint at scale {scale}"
            );
        }
    }

    #[test]
    #[ignore = "global profiler assertions: run this test alone"]
    fn native_control_value_only_edits_skip_page_work_at_each_dpr() {
        for scale in [1.0, 2.0] {
            for mode in 0..3 {
                let mut view = BrowserView::new(1280.0, 900.0, PageLoadOptions::default());
                view.attach_document(crate::browser::BrowserDocument::new(crate::parse_html(
                    "<style>body{margin:0;background:#eef}input{position:absolute;left:20px;top:30px;width:180px;height:30px}.distant{position:absolute;left:800px;top:300px}.fixed{position:fixed;right:20px;top:30px}</style><input id=edit value=a><p class=distant>Unrelated text must not raster again</p><div class=fixed>Unrelated fixed overlay</div>",
                )));
                if mode == 1 { view.set_retained_pictures_native(true); }
                if mode == 2 { view.set_retained_pictures_software(true); }
                let id = view.document().unwrap().get_element_by_id("edit").unwrap();
                let border = view.document().unwrap().get_node(id).unwrap().layout.border_rect;
                for kind in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
                    view.handle_mouse_button(kind, border.x + 4.0, border.y + 4.0, 0);
                }
                let mut image = Pixmap::new((1280.0 * scale) as u32, (900.0 * scale) as u32).unwrap();
                // Consume the genuine focus/first user-value transition first.
                view.handle_key(HtmlEventType::KeyDown, 66, Some('b'), false, false, false, false);
                view.paint_into(&mut image, 0, 0, scale);
                let generation = view.document().unwrap().layout_generation;
                let local_before = view.renderer.native_control_paint_statistics();
                let copy_before = view.renderer.native_control_framebuffer_copy_bytes();
                let cache_copy_before = view.renderer.native_control_cache_copy_work_for_test();
                crate::profile::enable();
                let before = crate::profile::snapshot();
                for character in ['c', 'd', 'e', 'f'] {
                    assert!(view.handle_key(HtmlEventType::KeyDown, character as u32,
                        Some(character), false, false, false, false));
                    assert!(!view.interaction_layout_pending && !view.stream_needs_layout);
                    assert!(!view.document().unwrap().style_dirty);
                    assert!(!view.document().unwrap().has_dirty_layout());
                    view.paint_into(&mut image, 0, 0, scale);
                    assert_eq!(view.document().unwrap().layout_generation, generation);
                    assert!(view.renderer.take_retained_pictures().is_empty());
                }
                let after = crate::profile::snapshot();
                for phase in [crate::profile::Phase::Cascade,
                    crate::profile::Phase::LayoutFullCascade,
                    crate::profile::Phase::LayoutIncrementalCascade,
                    crate::profile::Phase::LayoutNoCascade,
                    crate::profile::Phase::Geometry,
                    crate::profile::Phase::DisplayListRecord,
                    crate::profile::Phase::DisplayListSegments,
                    crate::profile::Phase::TileRaster,
                    crate::profile::Phase::FixedReplay,
                    crate::profile::Phase::RasterText] {
                    assert_eq!(before.timings[phase as usize].count,
                        after.timings[phase as usize].count,
                        "value-only input must skip {phase:?}, DPR={scale}, mode={mode}");
                }
                let local_after = view.renderer.native_control_paint_statistics();
                assert_eq!(local_after.0 - local_before.0, 4);
                let damage_width = ((border.w + 16.0) * scale).ceil() + 2.0;
                let damage_height = ((border.h + 16.0) * scale).ceil() + 2.0;
                let raster_pixels = local_after.1 - local_before.1;
                assert!(raster_pixels <= (4.0 * damage_width * damage_height) as u64);
                let copied = view.renderer.native_control_framebuffer_copy_bytes() - copy_before;
                let cache_copy_after = view.renderer.native_control_cache_copy_work_for_test();
                assert_eq!(cache_copy_after[0] - cache_copy_before[0], raster_pixels * 4,
                    "exact damaged cache rows, DPR={scale}, mode={mode}");
                assert_eq!(cache_copy_after[1], cache_copy_before[1], "no full cache copy per value-only edit");
                assert_eq!(cache_copy_after[2], cache_copy_before[2], "no cache allocation per value-only edit");
                let restored = if view.renderer.use_tiles { 0 } else { image.data().len() as u64 * 4 };
                assert_eq!(copied, restored + raster_pixels * 4,
                    "tiled replay copies only cache ROI; direct replay additionally restores its backing");
                assert!(copied <= restored + (4.0 * damage_width * damage_height) as u64 * 4);
                eprintln!("local input DPR={scale} mode={mode} keys=4 raster_pixels={raster_pixels} framebuffer_copy_bytes={copied} copy_ms={:.3} clipped_replay_ms={:.3}",
                    (after.timings[crate::profile::Phase::ContentCache as usize].total_ns
                        - before.timings[crate::profile::Phase::ContentCache as usize].total_ns) as f64 / 1_000_000.0,
                    (after.timings[crate::profile::Phase::DirectReplay as usize].total_ns
                        - before.timings[crate::profile::Phase::DirectReplay as usize].total_ns) as f64 / 1_000_000.0);
            }
        }
    }

    #[test]
    fn dom_tree_and_character_data_mutations_invalidate_style_without_pointer_dispatch() {
        let mut doc =
            crate::parse_html("<style id=sheet>div{color:red}</style><div id=host></div>");
        let host = doc.get_element_by_id("host").unwrap();
        let child = doc.create_element("span");
        doc.style_dirty = false;
        doc.append_child(host, child);
        assert!(doc.style_dirty);
        let sibling = doc.create_element("span");
        doc.style_dirty = false;
        doc.insert_before(host, sibling, child);
        assert!(doc.style_dirty);
        doc.style_dirty = false;
        doc.remove_child(sibling);
        assert!(doc.style_dirty);
        let text = doc.create_text_node("");
        doc.append_child(host, text);
        doc.style_dirty = false;
        doc.set_text_data(text, "not empty");
        assert!(doc.style_dirty);
        let sheet = doc.create_element("style");
        let sheet_text = doc.create_text_node("div{color:red}");
        doc.append_child(sheet, sheet_text);
        doc.append_child(doc.root.node_id, sheet);
        doc.style_dirty = false;
        doc.set_text_data(sheet_text, "div{color:blue}");
        assert!(doc.style_dirty);
        let mut engine = crate::layout::LayoutEngine::new();
        engine.layout(&mut doc, 360.0);
        assert_eq!(
            doc.get_node(host).unwrap().style.text.color,
            crate::Color::rgb(0, 0, 255)
        );
    }

    #[test]
    fn pointer_noop_listener_does_not_recascade_and_leave_clears_hover() {
        let mut doc = crate::parse_html("<button id=go type=button>Move</button>");
        let id = doc.get_element_by_id("go").unwrap();
        doc.add_event_listener(
            id,
            "mousemove",
            Box::new(|_, _| {}),
            crate::dom::events::ListenerOptions::default(),
        );
        let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
        view.attach_document(crate::browser::BrowserDocument::new(doc));
        let mut target = Pixmap::new(360, 180).unwrap();
        view.paint_into(&mut target, 0, 0, 1.0);
        let rect = view
            .document()
            .unwrap()
            .get_node(id)
            .unwrap()
            .layout
            .border_rect;
        view.handle_mouse_move(rect.x + 4.0, rect.y + 4.0);
        view.paint_into(&mut target, 0, 0, 1.0);
        view.handle_mouse_move(rect.x + 5.0, rect.y + 4.0);
        assert!(!view.document().unwrap().style_dirty);
        assert!(!view.interaction_layout_pending);
        assert_eq!(view.document().unwrap().hovered_box, id);
        view.handle_mouse_leave();
        assert_eq!(view.document().unwrap().hovered_box, 0);
        assert!(!view.document().unwrap().style_dirty);
    }

    #[test]
    fn pointer_motion_with_iframes_uses_one_parent_hit_sample() {
        for shared in [false, true] {
            let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
            let html = "<style>body{margin:0}button{position:fixed;left:10px;top:10px;width:80px;height:40px}\
                iframe{position:absolute;left:160px;top:60px;width:100px;height:80px}</style>\
                <button id=go>Move</button><iframe srcdoc='<p>Child</p>'></iframe><div style='height:1000px'></div>";
            if shared {
                view.attach_document(crate::browser::BrowserDocument::new(crate::parse_html(html)));
            } else {
                view.feed_streaming_chunk("http://example.test/", html);
                view.stream_frame.as_mut().unwrap().finish_loading();
                view.update_streamed_frame_before_paint();
            }
            for _ in 0..8 { view.update_embedded_views(); }
            let mut pixels = Pixmap::new(360, 180).unwrap();
            view.paint_into(&mut pixels, 0, 0, 1.0);
            assert!(!view.embedded_views.is_empty());
            assert!(view.embedded_at(170.0, 70.0).is_some(),
                "iframe lookup must release a shared document guard before resolving its content box");
            let id = view.document().unwrap().get_element_by_id("go").unwrap();
            for scroll in [0.0, 60.0, 0.0] {
                view.active_doc_mut().unwrap().scroll_y = scroll;
                for dx in [4.0, 5.0] {
                    let before = crate::dom::top_layer::pointer_hit_samples();
                    view.handle_mouse_move(10.0 + dx, 14.0);
                    assert_eq!(crate::dom::top_layer::pointer_hit_samples() - before,
                        if shared { 2 } else { 1 });
                    assert_eq!(view.document().unwrap().hovered_box, id);
                }
            }
        }
    }

    #[test]
    fn presentation_background_grant_services_pixels_despite_recent_input_cadence() {
        use crate::types::{PendingImageResult, PendingImageTarget};
        let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
        view.feed_streaming_chunk("https://presentation-fairness.test/",
            "<style>body{margin:0}img{width:20px;height:20px}</style><body><img id=image><button>A</button><button>B</button>");
        view.stream_frame.as_mut().unwrap().finish_loading();
        assert!(view.update_streamed_frame_before_paint());
        let mut pixels = Pixmap::new(360, 180).unwrap();
        view.paint_into(&mut pixels, 0, 0, 1.0);
        view.loading = false;
        view.html_parse_backlog = false;
        let frame = view.stream_frame.as_mut().unwrap();
        let image_id = frame.doc.get_element_by_id("image").unwrap();
        let image = frame.doc.find_webcore_mut(image_id).unwrap();
        image.attributes.insert("src", "memory:presentation-pixels");
        image.resolved_src = "memory:presentation-pixels".into();
        image.native_image_requests = None;
        image.image_load_failed = false;
        let (tx, rx) = std::sync::mpsc::sync_channel(128);
        frame.doc.pending_images = Some(rx);
        frame.doc.images_in_flight.store(1, std::sync::atomic::Ordering::SeqCst);
        let generation = frame.doc.layout_generation;
        for value in 1..=32u8 {
            tx.try_send(PendingImageResult::Loaded {
                node_id: image_id, path: vec![], target: PendingImageTarget::Element,
                url: "memory:presentation-pixels".into(),
                decoded: crate::html::DecodedImage::Raster(
                    std::sync::Arc::new([value, 40, 80, 255].repeat(400)), 20, 20),
            }).unwrap();
            view.request_visible_input_presentation();
            let serial = view.visible_input_presentation.unwrap().serial;
            // Isolate the scheduler from rasterization after a validated paint.
            view.visible_input_painted = Some(serial);
            assert!(view.acknowledge_visible_input_presentation(serial));
            view.request_visible_input_presentation();
            assert!(!view.visible_input_priority_at(Instant::now()));
            view.last_stream_frame_update = Some(Instant::now() + Duration::from_secs(1));
            assert!(view.stream_frame_update_due(), "acknowledged background grant must run");
            let (_, deferred, _) = view.update_idle_frame();
            assert!(!deferred);
            assert!(!view.input_background_turn_due);
            let frame = view.stream_frame.as_ref().unwrap();
            assert_eq!(frame.doc.get_node(image_id).unwrap().image_data.as_ref().unwrap()[0], value);
            assert!(frame.doc.pending_images.as_ref().unwrap().try_recv().is_err());
            assert_eq!(frame.doc.layout_generation, generation, "fixed-size pixels must not relayout");
        }
    }

    #[test]
    fn presentation_before_ack_preserves_input_priority_and_cadence() {
        let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
        view.feed_streaming_chunk("https://presentation-fairness.test/", "<body><p>Ready</p>");
        view.stream_frame.as_mut().unwrap().finish_loading();
        view.update_streamed_frame_before_paint();
        view.last_stream_frame_update = Some(Instant::now() + Duration::from_secs(1));
        view.request_visible_input_presentation();
        let pending = view.visible_input_presentation.unwrap();
        for _ in 0..32 {
            view.request_visible_input_presentation();
            assert_eq!(view.visible_input_presentation.unwrap().deadline, pending.deadline);
        }
        assert!(view.visible_input_priority_at(pending.deadline - Duration::from_nanos(1)));
        assert!(!view.visible_input_priority_at(pending.deadline));
        assert!(!view.input_background_turn_due);
        assert!(!view.stream_frame_update_due_at(pending.deadline));
    }

    #[test]
    fn hover_presentation_priority_is_bounded_and_unchanged_motion_is_idle() {
        let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
        view.attach_document(crate::browser::BrowserDocument::new(crate::parse_html(
            "<style>body{margin:0}button{width:80px;height:40px}\
            button:hover{background:red}</style><button id=a>A</button><button id=b>B</button>")));
        let mut pixels = Pixmap::new(360, 180).unwrap();
        view.paint_into(&mut pixels, 0, 0, 1.0);
        let points = ["a", "b"].map(|name| {
            let doc = view.document().unwrap();
            let node = doc.get_node(doc.get_element_by_id(name).unwrap()).unwrap();
            (node.layout.border_rect.x + 4.0, node.layout.border_rect.y + 4.0)
        });
        assert!(view.handle_mouse_move(points[0].0, points[0].1));
        let first = view.visible_input_presentation.unwrap();
        assert!(view.visible_input_priority_at(Instant::now()));
        assert!(view.handle_mouse_move(points[1].0, points[1].1));
        let second = view.visible_input_presentation.unwrap();
        assert_eq!(first.deadline, second.deadline, "motion must not starve background work");
        assert_ne!(first.serial, second.serial);
        view.paint_into(&mut pixels, 0, 0, 1.0);
        let token = view.visible_input_presentation_token().unwrap();
        assert!(view.acknowledge_visible_input_presentation(token));
        assert!(!view.handle_mouse_move(points[1].0 + 1.0, points[1].1));
        assert!(view.visible_input_presentation.is_none());
        assert!(!view.interaction_layout_pending);
        assert!(view.handle_mouse_leave());
        assert!(view.visible_input_presentation.is_some());
    }

    #[test]
    fn pointer_boundaries_keep_previous_target_and_client_coordinates() {
        use std::sync::{Arc, Mutex};
        let mut doc = crate::parse_html(
            "<style>body{margin:0;width:1000px}button{position:absolute;top:20px;width:80px;height:40px}#a{left:140px}#b{left:260px}</style><button id=a>A</button><button id=b>B</button>",
        );
        let a = doc.get_element_by_id("a").unwrap();
        let b = doc.get_element_by_id("b").unwrap();
        let events = Arc::new(Mutex::new(Vec::new()));
        for id in [a, b] {
            for kind in ["mouseover", "mouseout", "pointerover", "pointerout"] {
                let events = events.clone();
                doc.add_event_listener(
                    id,
                    kind,
                    Box::new(move |event, _| {
                        events.lock().unwrap().push((
                            event.event_type.clone(),
                            event.target,
                            event.related_target,
                            event.client_x,
                            event.client_y,
                        ));
                    }),
                    crate::dom::events::ListenerOptions::default(),
                );
            }
        }
        let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
        view.attach_document(crate::browser::BrowserDocument::new(doc));
        view.active_doc_mut().unwrap().scroll_x = 100.0;
        view.handle_mouse_move(50.5, 30.25);
        view.handle_mouse_move(170.5, 30.25);
        assert_eq!(view.document().unwrap().hovered_box, b);
        let observed = events.lock().unwrap();
        assert_eq!(observed.len(), 6);
        assert_eq!(
            (observed[0].0.as_str(), observed[0].1, observed[0].2),
            ("pointerover", a, 0)
        );
        assert_eq!(
            (observed[2].0.as_str(), observed[2].1, observed[2].2),
            ("pointerout", a, b)
        );
        // Pointer boundary events precede the compatibility mouse ones
        // (Pointer Events, Blink): pointerout, pointerover, mouseout, mouseover.
        assert_eq!(
            (observed[3].0.as_str(), observed[3].1, observed[3].2),
            ("pointerover", b, a)
        );
        assert_eq!(
            (observed[4].0.as_str(), observed[4].1, observed[4].2),
            ("mouseout", a, b)
        );
        assert_eq!((observed[3].3, observed[3].4), (170.5, 30.25));
        drop(observed);
        view.handle_mouse_move(-1.0, -1.0);
        assert_eq!(view.document().unwrap().hovered_box, 0);
        let events = events.lock().unwrap();
        assert_eq!(events.len(), 8);
        assert_eq!(
            (events[6].0.as_str(), events[6].1, events[6].2),
            ("pointerout", b, 0)
        );
    }

    #[test]
    fn pointer_move_listener_updates_are_committed_at_paint() {
        let mut doc = crate::parse_html(
            "<body><button id=go type=button>Update</button><div id=status>Before</div></body>",
        );
        let id = doc.get_element_by_id("go").unwrap();
        let status = doc.get_element_by_id("status").unwrap();
        doc.add_event_listener(
            id,
            "mousemove",
            Box::new(move |_, doc| doc.set_text_content(status, "After")),
            crate::dom::events::ListenerOptions::default(),
        );
        let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
        view.attach_document(crate::browser::BrowserDocument::new(doc));
        let rect = view
            .document()
            .unwrap()
            .get_node(id)
            .unwrap()
            .layout
            .border_rect;
        let generation = view.document().unwrap().layout_generation;
        for offset in 1..5 {
            assert!(view.handle_mouse_move(rect.x + offset as f32, rect.y + 4.0));
            assert_eq!(view.document().unwrap().layout_generation, generation);
        }
        assert_eq!(view.document().unwrap().text_content(status), "After");
        assert!(view.interaction_layout_pending);
        let mut target = Pixmap::new(360, 180).unwrap();
        view.paint_into(&mut target, 0, 0, 1.0);
        assert!(view.document().unwrap().layout_generation > generation);
        assert!(!view.interaction_layout_pending);
    }

    #[test]
    fn streamed_checked_same_style_idle_paint_erases_retained_tick_at_each_dpr() {
        for scale in [1.0, 2.0] {
            for mode in 0..3 {
                let mut view = BrowserView::new(320.0, 160.0, PageLoadOptions::default());
                if mode == 1 { view.set_retained_pictures_native(true); }
                if mode == 2 { view.set_retained_pictures_software(true); }
                let base = "https://example.test/consent";
                view.stream_frame = Some(EngineFrame::empty(320.0, 160.0));
                view.stream_frame.as_mut().unwrap().start_streaming(base);
                view.feed_streaming_chunk(base, r#"<!doctype html><html><head><style>
                    body{margin:0;background:white}
                    input{position:absolute;left:20px;top:24px;width:22px;height:22px;accent-color:green;outline:none}
                    input:checked{accent-color:green}
                    label{position:absolute;left:52px;top:24px;font:16px/22px sans-serif}
                    </style></head><body><input id=consent type=checkbox><label for=consent>I agree</label></body></html>"#);
                view.stream_frame.as_mut().unwrap().finish_loading();
                view.stream_paint_ready = true;
                view.stream_needs_layout = true;
                view.update_streamed_frame_before_paint();
                let id = view.document().unwrap().get_element_by_id("consent").unwrap();
                view.stream_frame.as_mut().unwrap().doc.focus(id);
                view.stream_needs_layout = true;
                view.drive_idle_for_test();
                let mut pixels = Pixmap::new((320.0 * scale) as u32, (160.0 * scale) as u32).unwrap();
                view.paint_into(&mut pixels, 0, 0, scale);
                let rect = view.document().unwrap().get_node(id).unwrap().layout.border_rect;
                let style = view.document().unwrap().get_node(id).unwrap().style.clone();
                let crop = |image: &Pixmap| {
                    let mut bytes = Vec::new();
                    for y in (rect.y * scale).floor() as u32..(rect.bottom() * scale).ceil() as u32 {
                        let start = ((y * image.width() + (rect.x * scale).floor() as u32) * 4) as usize;
                        let end = ((y * image.width() + (rect.right() * scale).ceil() as u32) * 4) as usize;
                        bytes.extend_from_slice(&image.data()[start..end]);
                    }
                    bytes
                };
                let empty = crop(&pixels);
                for turn in 0..12 {
                    for kind in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
                        view.handle_mouse_button(kind, rect.x + rect.w / 2.0, rect.y + rect.h / 2.0, 0);
                    }
                    let checked = turn % 2 == 0;
                    assert_eq!(view.document().unwrap().get_node(id).unwrap().checkedness, checked);
                    assert!(view.document().unwrap().native_state_dirty,
                        "equal-value :checked rule must enter the native CSS batch");
                    view.drive_idle_for_test();
                    view.paint_into(&mut pixels, 0, 0, scale);
                    let doc = view.document().unwrap();
                    let node = doc.get_node(id).unwrap();
                    assert_eq!(node.checkedness, checked);
                    assert!(node.dirty_checked);
                    assert_eq!(node.style.as_ref(), style.as_ref(), "same-style native batch");
                    assert_eq!(node.layout.border_rect, rect, "same-geometry native batch");
                    assert!(!doc.native_state_dirty);
                    if checked {
                        assert_ne!(crop(&pixels), empty, "tick must appear turn={turn} DPR={scale} mode={mode}");
                    } else {
                        assert_eq!(crop(&pixels), empty, "DOM false must erase tick turn={turn} DPR={scale} mode={mode}");
                    }
                }
            }
        }
    }

    #[test]
    fn pointer_listener_updates_coalesce_layout_until_paint() {
        let mut doc = crate::parse_html(
            "<body><button id=go type=button>Update</button><div id=status>Before</div></body>",
        );
        let id = doc.get_element_by_id("go").unwrap();
        let status = doc.get_element_by_id("status").unwrap();
        doc.add_event_listener(
            id,
            "mouseup",
            Box::new(move |_, doc| doc.set_text_content(status, "After")),
            crate::dom::events::ListenerOptions::default(),
        );
        let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
        view.attach_document(crate::browser::BrowserDocument::new(doc));
        let rect = view
            .document()
            .unwrap()
            .get_node(id)
            .unwrap()
            .layout
            .border_rect;
        let generation = view.document().unwrap().layout_generation;
        for _ in 0..4 {
            for kind in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
                view.handle_mouse_button(kind, rect.x + 4.0, rect.y + 4.0, 0);
            }
            assert_eq!(view.document().unwrap().layout_generation, generation);
            assert_eq!(view.document().unwrap().text_content(status), "After");
        }
        let mut target = Pixmap::new(360, 180).unwrap();
        view.paint_into(&mut target, 0, 0, 1.0);
        assert!(view.document().unwrap().layout_generation > generation);
    }

    #[test]
    fn tab_bursts_coalesce_focus_geometry_and_preserve_pointer_hover() {
        let doc = crate::parse_html(
            "<style>button:focus{width:120px;outline:3px solid red}button:hover{background:blue}</style><button id=a>A</button><button id=b>B</button>",
        );
        let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
        view.attach_document(crate::browser::BrowserDocument::new(doc));
        let a = view.document().unwrap().get_element_by_id("a").unwrap();
        let rect = view
            .document()
            .unwrap()
            .get_node(a)
            .unwrap()
            .layout
            .border_rect;
        view.handle_mouse_move(rect.x + 2.0, rect.y + 2.0);
        let mut target = Pixmap::new(360, 180).unwrap();
        view.paint_into(&mut target, 0, 0, 1.0);
        let generation = view.document().unwrap().layout_generation;
        let hover = view.document().unwrap().hovered_box;
        for _ in 0..3 {
            assert!(view.handle_key(HtmlEventType::KeyDown, 9, None, false, false, false, false));
            assert_eq!(view.document().unwrap().layout_generation, generation);
            assert_eq!(view.document().unwrap().hovered_box, hover);
        }
        assert_eq!(view.document().unwrap().focused_box, a);
        view.paint_into(&mut target, 0, 0, 1.0);
        let doc = view.document().unwrap();
        assert_eq!(doc.layout_generation, generation + 1);
        let node = doc.get_node(a).unwrap();
        assert_eq!(node.style.border.outline_color, crate::Color::rgb(255, 0, 0));
        assert_eq!(node.style.background.background_color, crate::Color::rgb(0, 0, 255));
        assert!((node.layout.border_rect.w - 120.0).abs() < 0.1);
    }

    #[test]
    fn positioned_pointer_events_bubble_without_synchronous_layout() {
        for style in [
            "position:absolute;left:80px;top:40px",
            "position:relative;left:80px;top:40px",
            "float:left;margin-left:80px;margin-top:40px",
        ] {
            let doc = crate::parse_html(&format!(
                "<style>body{{margin:0}}#host{{position:relative;width:300px;height:140px}}#target{{{style};width:80px;height:40px}}#leaf{{display:block;width:50px;height:30px}}</style><div id=host><div id=target><span id=leaf>Hit</span></div></div>"
            ));
            let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
            view.attach_document(crate::browser::BrowserDocument::new(doc));
            let count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let (leaf, point, generation) = {
                let mut doc = view.document_mut().unwrap();
                let leaf = doc.get_element_by_id("leaf").unwrap();
                let rect = doc.get_node(leaf).unwrap().layout.border_rect;
                let host = doc.get_element_by_id("host").unwrap();
                let count = count.clone();
                doc.add_event_listener(host, "click", Box::new(move |event, _| {
                    assert_eq!(event.target, leaf);
                    count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }), crate::dom::events::ListenerOptions::default());
                (leaf, (rect.x + 10.0, rect.y + 10.0), doc.layout_generation)
            };
            let started = std::time::Instant::now();
            for _ in 0..100 {
                view.handle_mouse_move(point.0, point.1);
                for kind in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
                    view.handle_mouse_button(kind, point.0, point.1, 0);
                }
                let doc = view.document().unwrap();
                assert_eq!(doc.hovered_box, leaf);
                assert_eq!(doc.layout_generation, generation,
                    "pointer dispatch must defer layout: {style}");
            }
            assert_eq!(count.load(std::sync::atomic::Ordering::Relaxed), 100);
            eprintln!("100 positioned move/click turns ({style}): {:?}", started.elapsed());
        }
    }

    #[test]
    fn browser_view_inline_image_link_activates_from_image_center() {
        let doc = crate::parse_html("<body style='margin:0;font:14px/20px sans-serif'><a href='about:blank'><span><img id=logo width=220 height=40 style='margin-top:5px'></span></a></body>");
        let id = doc.get_element_by_id("logo").unwrap();
        let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
        view.url = "https://example.test/page".into();
        view.doc = Some(crate::browser::BrowserDocument::new(doc));
        view.layout_active();
        let rect = view.document().unwrap().get_node(id).unwrap().layout.border_rect;
        for kind in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
            view.handle_mouse_button(kind, rect.x + rect.w / 2.0, rect.y + rect.h / 2.0, 0);
        }
        assert_eq!(view.url, "about:blank");
    }

    #[test]
    fn browser_view_canceled_click_does_not_activate_links_or_submitters() {
        for markup in [
            "<a id=go href='/next'>Link</a>",
            "<form action='/next'><button id=go>Submit</button></form>",
            "<form action='/next'><input id=go type=image width=40 height=30></form>",
        ] {
            let mut doc = crate::parse_html(&format!("<body style='margin:0'>{markup}</body>"));
            let id = doc.get_element_by_id("go").unwrap();
            doc.add_event_listener(
                id,
                "click",
                Box::new(|event, _| event.prevent_default()),
                crate::dom::events::ListenerOptions::default(),
            );
            let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
            view.url = "https://example.test/form".into();
            view.doc = Some(crate::browser::BrowserDocument::new(doc));
            view.layout_active();
            let rect = view
                .document()
                .unwrap()
                .get_node(id)
                .unwrap()
                .layout
                .border_rect;
            for kind in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
                view.handle_mouse_button(kind, rect.x + 4.0, rect.y + 4.0, 0);
            }
            assert_eq!(view.url, "https://example.test/form", "{markup}");
            assert!(view.document().unwrap().visited_urls.is_empty(), "{markup}");
        }
    }

    #[test]
    fn browser_view_release_without_matching_press_does_not_activate() {
        for markup in [
            "<a id=go href='/next'>Link</a>",
            "<form action='/next'><input id=go type=image width=40 height=30></form>",
        ] {
            let doc = crate::parse_html(&format!("<body style='margin:0'>{markup}</body>"));
            let id = doc.get_element_by_id("go").unwrap();
            let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
            view.url = "https://example.test/form".into();
            view.doc = Some(crate::browser::BrowserDocument::new(doc));
            view.layout_active();
            let rect = view
                .document()
                .unwrap()
                .get_node(id)
                .unwrap()
                .layout
                .border_rect;
            view.handle_mouse_button(HtmlEventType::MouseDown, 350.0, 170.0, 0);
            view.handle_mouse_button(HtmlEventType::MouseUp, rect.x + 4.0, rect.y + 4.0, 0);
            assert_eq!(view.url, "https://example.test/form", "{markup}");
            assert!(view.document().unwrap().visited_urls.is_empty());
        }
    }

    #[test]
    fn browser_view_secondary_click_does_not_activate_links_or_submitters() {
        for markup in [
            "<a id=go href='/next'>Link</a>",
            "<form action='/next'><button id=go>Submit</button></form>",
        ] {
            let doc = crate::parse_html(&format!("<body style='margin:0'>{markup}</body>"));
            let id = doc.get_element_by_id("go").unwrap();
            let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
            view.url = "https://example.test/form".into();
            view.doc = Some(crate::browser::BrowserDocument::new(doc));
            view.layout_active();
            let rect = view
                .doc
                .as_ref()
                .unwrap()
                .read()
                .get_node(id)
                .unwrap()
                .layout
                .border_rect;
            for kind in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
                view.handle_mouse_button(kind, rect.x + 4.0, rect.y + 4.0, 2);
            }
            assert_eq!(view.url, "https://example.test/form", "{markup}");
        }
    }

    #[test]
    fn browser_view_image_submit_uses_content_box_css_coordinates() {
        let doc = crate::parse_html(
            "<body style='margin:0'><form action='/submit'><input id=go type=image name=map style='width:40px;height:30px;border:2px solid black;padding:3px'></form></body>",
        );
        let id = doc.get_element_by_id("go").unwrap();
        let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
        view.url = "https://example.test/form".into();
        view.doc = Some(crate::browser::BrowserDocument::new(doc));
        view.layout_active();
        let rect = view
            .doc
            .as_ref()
            .unwrap()
            .read()
            .get_node(id)
            .unwrap()
            .layout
            .content_rect;
        for kind in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
            view.handle_mouse_button(kind, rect.x + 8.75, rect.y + 6.25, 0);
        }
        assert_eq!(view.url, "https://example.test/submit?map.x=8&map.y=6");
    }

    #[test]
    fn browser_view_submit_button_navigates_with_successful_controls() {
        let doc = crate::parse_html(
            r#"<html><body style="margin:0">
                <form action="https://example.test/login" method="get">
                    <input id="user" name="user" value="Youness">
                    <button id="submit" type="submit">Go</button>
                </form>
            </body></html>"#,
        );
        let submit_id = doc.get_element_by_id("submit").unwrap();

        let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
        view.url = "https://example.test/form".to_string();
        view.doc = Some(crate::browser::BrowserDocument::new(doc));
        view.layout_active();

        let rect = view
            .doc
            .as_ref()
            .unwrap()
            .read()
            .get_box_by_id(submit_id)
            .unwrap()
            .layout
            .border_rect;
        let x = rect.x + rect.w * 0.5;
        let y = rect.y + rect.h * 0.5;

        view.handle_mouse_button(HtmlEventType::MouseDown, x, y, 0);
        view.handle_mouse_button(HtmlEventType::MouseUp, x, y, 0);

        assert_eq!(view.url, "https://example.test/login?user=Youness");
    }

    #[test]
    fn browser_view_post_submit_sends_successful_controls_in_body() {
        let view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
        let (url, options) = view.form_submission_request(
            "https://example.test/submit".to_string(),
            "post",
            vec![
                ("csrf_token".to_string(), "abc 123".to_string()),
                ("login".to_string(), "youness".to_string()),
                ("password".to_string(), "secret".to_string()),
            ],
        );

        assert_eq!(url, "https://example.test/submit");
        assert_eq!(options.request_method, "POST");
        assert_eq!(
            options.request_content_type.as_deref(),
            Some("application/x-www-form-urlencoded")
        );
        assert_eq!(
            options.request_body.as_deref(),
            Some("csrf_token=abc+123&login=youness&password=secret".as_bytes())
        );
    }

    #[test]
    fn browser_view_collects_hidden_csrf_control_from_form_dom() {
        let doc = crate::parse_html(
            r#"<form id="login" method="post">
                <input type="hidden" name="csrf_token" value="abc 123">
                <input name="login" value="youness">
                <button type="submit">Connecter</button>
            </form>"#,
        );
        let form_id = doc.get_element_by_id("login").unwrap();

        let data = collect_form_data_for_form(&doc.root, form_id);

        assert_eq!(
            data,
            vec![
                ("csrf_token".to_string(), "abc 123".to_string()),
                ("login".to_string(), "youness".to_string()),
            ]
        );
    }

    #[test]
    fn browser_view_collects_table_login_controls_with_hidden_csrf() {
        let doc = crate::parse_html(
            r#"<table>
                <form id="login" method="post">
                    <input type="hidden" name="csrf_token" value="abc123">
                    <tr>
                        <td><label>Login</label></td>
                        <td><input name="username" value="admin"></td>
                    </tr>
                    <tr>
                        <td><label>Password</label></td>
                        <td><input type="password" name="password" value="admin"></td>
                    </tr>
                    <tr>
                        <td colspan="2"><button type="submit">Connecter</button></td>
                    </tr>
                </form>
            </table>"#,
        );
        let form_id = doc.get_element_by_id("login").unwrap();

        let data = collect_form_data_for_form(&doc.root, form_id);

        assert_eq!(
            data,
            vec![
                ("csrf_token".to_string(), "abc123".to_string()),
                ("username".to_string(), "admin".to_string()),
                ("password".to_string(), "admin".to_string()),
            ]
        );
    }

    #[test]
    fn browser_view_set_options_preserves_cookie_jar_by_default() {
        let mut view = BrowserView::new(360.0, 180.0, PageLoadOptions::default());
        let jar = view.options.cookie_jar.clone().expect("browser cookie jar");

        view.set_options(PageLoadOptions {
            cache_dir: Some("cache".to_string()),
            ..Default::default()
        });

        let after = view
            .options
            .cookie_jar
            .clone()
            .expect("preserved cookie jar");
        assert!(Arc::ptr_eq(&jar, &after));
    }

    #[test]
    fn browser_view_feeds_html_chunks_into_streaming_frame() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.stream_frame = Some(EngineFrame::empty(480.0, 320.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);

        let first =
            "<!doctype html><html><head><style>p{color:red}</style></head><body><p id='hello'>";
        view.feed_streaming_chunk(base, first);
        assert!(
            view.document()
                .unwrap()
                .get_element_by_id("hello")
                .is_some()
        );
        assert_eq!(view.streamed_html_len, first.len());

        let second = "Hello</p>";
        view.feed_streaming_chunk(base, second);
        let doc = view.document().unwrap();
        let node_id = doc.get_element_by_id("hello").unwrap();
        let node = doc.get_box_by_id(node_id).unwrap();
        assert_eq!(node.children.len(), 1);
        assert_eq!(node.children[0].text, "Hello");
        assert_eq!(view.streamed_html_len, first.len() + second.len());
    }

    #[test]
    fn browser_view_does_not_paint_head_only_stream_as_a_page() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.stream_frame = Some(EngineFrame::empty(480.0, 320.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);

        view.feed_streaming_chunk(
            base,
            "<!doctype html><html><head><title>T</title><style>body{margin:0}</style>",
        );
        assert!(
            !view.stream_paint_ready,
            "head-only streamed chunks should preload resources, not paint as malformed content"
        );

        view.feed_streaming_chunk(base, "</head><body><p>Ready</p>");
        assert!(view.stream_paint_ready);
    }

    #[test]
    fn streamed_canvas_idle_does_not_redraw_unchanged_head_or_poll_css_too_soon() {
        let mut view = BrowserView::new(160.0, 100.0, PageLoadOptions::default());
        // Text after </style> implicitly opens a body; keep this genuinely
        // head-only so its canvas may publish without admitting body geometry.
        view.feed_streaming_chunk("about:canvas", "<html><head><style>html{background:#123}head{display:block}</style>");
        assert!(view.drive_headless_idle());
        // Establish the ready-canvas precondition before testing idle polling:
        // inline CSS parses on a worker, so its completion can race the first tick.
        let deadline = Instant::now() + Duration::from_secs(5);
        while view.stream_canvas_color != Some(crate::Color::rgb(17,34,51)) {
            assert!(Instant::now() < deadline, "ready inline CSS must publish its canvas");
            view.last_stream_frame_update = Some(Instant::now() - STREAM_PROGRESS_INTERVAL);
            view.drive_headless_idle();
            std::thread::sleep(Duration::from_millis(1));
        }
        let generation = view.active_doc().unwrap().layout_generation;
        let (tx, rx) = mpsc::channel();
        let frame = view.stream_frame.as_mut().unwrap();
        let slot = frame.doc.document_stylesheets.len();
        frame.doc.document_stylesheets.push(crate::types::DocumentStylesheet::Linked {
            href: "about:canvas.css".into(), media: String::new(),
        });
        frame.doc.pending_stylesheets = Some(rx);
        for _ in 0..3 {
            view.last_stream_frame_update = Some(Instant::now() - STREAM_PROGRESS_INTERVAL);
            assert!(!view.drive_headless_idle(), "unchanged canvas must not request redraw");
            assert_eq!(view.active_doc().unwrap().layout_generation, generation);
            assert!(!view.stream_idle_state().1);
        }
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_author("html{background:#456}");
        tx.send(crate::types::PendingStylesheetResult::fragment(
            slot, "about:canvas.css".into(), sheet, String::new(),
        )).unwrap();
        view.last_stream_frame_update = Some(Instant::now());
        assert!(!view.stream_frame_update_due());
        assert!(!view.drive_headless_idle());
        assert_eq!(view.stream_canvas_color, Some(crate::Color::rgb(17, 34, 51)));
        view.last_stream_frame_update = Some(Instant::now() - STREAM_PROGRESS_INTERVAL);
        assert!(view.drive_headless_idle());
        assert_eq!(view.stream_canvas_color, Some(crate::Color::rgb(68, 85, 102)));
        let generation = view.active_doc().unwrap().layout_generation;
        view.last_stream_frame_update = Some(Instant::now() - STREAM_PROGRESS_INTERVAL);
        assert!(!view.drive_headless_idle());
        assert_eq!(view.active_doc().unwrap().layout_generation, generation);
        assert!(!view.stream_paint_ready);
    }

    #[test]
    fn streamed_canvas_uses_computed_media_variables_and_source_updates() {
        fn receive_ready_css(view: &mut BrowserView) {
            let deadline = Instant::now() + Duration::from_secs(5);
            while view.active_doc().unwrap().has_pending_async_inline_stylesheets() {
                assert!(Instant::now() < deadline, "inline CSS worker must finish before EOF");
                view.stream_frame.as_mut().unwrap().poll_streamed_stylesheets();
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        let mut view = BrowserView::new(160.0, 100.0, PageLoadOptions::default());
        let base = "https://example.test/canvas";
        let mut parser = crate::StreamingParser::new(base);
        let prefix = "<html><head><title>Head</title><style>:root{--canvas:#123}@media(min-width:200px){html{background:var(--canvas)}}</style>";
        view.feed_preparsed_chunk(base, prefix.len(), &parser.feed_str(prefix));
        view.drive_headless_idle();
        receive_ready_css(&mut view);
        assert_eq!(view.stream_canvas_color, Some(crate::Color::TRANSPARENT));
        let mut target = Pixmap::new(160, 100).unwrap();
        view.paint_into(&mut target, 0, 0, 1.0);
        assert_eq!(&target.data()[..4], &[255, 255, 255, 255]);
        view.resize(240.0, 100.0);
        assert_eq!(view.stream_canvas_color, Some(crate::Color::rgb(17, 34, 51)));
        let update = "<style>:root{--canvas:#456}</style>";
        view.feed_preparsed_chunk(base, update.len(), &parser.feed_str(update));
        let generation = view.active_doc().unwrap().layout_generation;
        view.last_stream_frame_update = Some(Instant::now());
        assert!(!view.stream_frame_update_due());
        view.drive_headless_idle();
        assert_eq!(view.active_doc().unwrap().layout_generation, generation);
        receive_ready_css(&mut view);
        view.last_stream_frame_update = Some(Instant::now() - STREAM_PROGRESS_INTERVAL);
        view.drive_headless_idle();
        assert_eq!(view.stream_canvas_color, Some(crate::Color::rgb(68, 85, 102)));
        let reset = "<style>html{background:transparent}</style>";
        view.feed_preparsed_chunk(base, reset.len(), &parser.feed_str(reset));
        receive_ready_css(&mut view);
        view.last_stream_frame_update = Some(Instant::now() - STREAM_PROGRESS_INTERVAL);
        view.drive_headless_idle();
        view.paint_into(&mut target, 0, 0, 1.0);
        assert!(target.data().chunks_exact(4).all(|pixel| pixel == [255, 255, 255, 255]));
        assert!(!view.stream_paint_ready);
        assert!(!view.stream_layout_committed);

        view.html_parse_backlog = true;
        assert!(view.defer_queued_html_layout());
        view.initial_stream_batch_started = Some(Instant::now() - STREAM_PROGRESS_INTERVAL);
        let body = "</head><body><p id=first>First body</p>";
        view.feed_preparsed_chunk(base, body.len(), &parser.feed_str(body));
        assert!(!view.defer_queued_html_layout(), "canvas preparation must not restart the initial batch deadline");
        assert!(view.update_streamed_frame_before_paint());
        let generation = view.active_doc().unwrap().layout_generation;
        view.paint_into(&mut target, 0, 0, 1.0);
        assert_eq!(view.active_doc().unwrap().layout_generation, generation);
    }

    #[test]
    fn streamed_canvas_preserves_offset_dpr_embedded_alpha_and_navigation_reset() {
        let mut view = BrowserView::new(20.0, 10.0, PageLoadOptions::default());
        view.embedded_depth = 1;
        view.renderer.set_canvas_background(tiny_skia::Color::TRANSPARENT);
        let base = "https://example.test/alpha";
        view.feed_streaming_chunk(base, "<html><head><style>html{background:rgba(255,0,0,0.5)}head{display:block;background:blue;cursor:pointer}</style>Hidden");
        view.drive_headless_idle();
        let mut target = Pixmap::new(60, 40).unwrap();
        target.fill(tiny_skia::Color::from_rgba8(0, 0, 255, 255));
        view.paint_into(&mut target, 5, 7, 2.0);
        assert_eq!(&target.data()[..4], &[0, 0, 255, 255]);
        let inside = (8 * 60 + 6) * 4;
        let pixel = &target.data()[inside..inside + 4];
        assert!((127..=128).contains(&pixel[0]));
        assert_eq!(&pixel[1..3], &[0, 0]);
        assert!((127..=128).contains(&pixel[3]));
        let outside = (8 * 60 + 45) * 4;
        assert_eq!(&target.data()[outside..outside + 4], &[0, 0, 255, 255]);
        assert_eq!(view.cursor_at(1.0, 1.0), CSSCursor::Auto);
        view.feed_streaming_chunk(base, "<style>html{background:transparent}</style>");
        view.last_stream_frame_update = Some(Instant::now() - STREAM_PROGRESS_INTERVAL);
        view.drive_headless_idle();
        view.paint_into(&mut target, 5, 7, 2.0);
        assert_eq!(&target.data()[inside..inside + 4], &[0, 0, 0, 0]);

        let (_tx, rx) = mpsc::sync_channel(2);
        view.adopt_prepared_navigation(PreparedBrowserNavigation {
            url: "about:next".into(), options: PageLoadOptions::default(), rx: rx.into(),
            profile_started: None,
        }, None);
        assert_eq!(view.stream_canvas_color, None);
        view.paint_into(&mut target, 5, 7, 2.0);
        assert_eq!(view.stream_canvas_color, Some(crate::Color::TRANSPARENT));
        assert_eq!(&target.data()[inside..inside + 4], &[0, 0, 0, 0]);
    }

    #[test]
    fn navigation_content_paint_timing_ignores_placeholder_and_records_once() {
        let mut view = BrowserView::new(160.0, 100.0, PageLoadOptions::default());
        view.navigation_paint_started = Some(Instant::now());
        let mut target = Pixmap::new(160, 100).unwrap();
        view.paint_into(&mut target, 0, 0, 1.0);
        assert!(view.navigation_paint_started.is_some());
        view.feed_streaming_chunk("https://example.test/", "<body><p>Ready</p>");
        view.paint_into(&mut target, 0, 0, 1.0);
        assert!(view.navigation_paint_started.is_none());
        view.paint_into(&mut target, 0, 0, 1.0);
        assert!(view.navigation_paint_started.is_none());
    }

    #[test]
    fn streamed_columns_layout_before_image_metadata_or_pixels() {
        for image_style in ["width:120px;height:80px", ""] {
            let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
            view.feed_streaming_chunk("https://example.test/", &format!(
                "<style>body{{margin:0}}main{{display:grid;grid-template-columns:240px 240px}}p{{margin:0}}</style><body><main><section><img id=photo style='{image_style}'><p id=left>Left text</p></section><aside><p id=right>Right text</p></aside></main>"
            ));
            // Keep the completion channel open, but deliver neither a header
            // nor pixels. First paint must not depend on either arriving.
            let (_tx, rx) = std::sync::mpsc::channel();
            let frame = view.stream_frame.as_mut().unwrap();
            frame.doc.pending_images = Some(rx);
            frame.doc.images_in_flight.store(1, std::sync::atomic::Ordering::SeqCst);
            view.loading = true;
            assert!(view.update_streamed_frame_before_paint());
            let doc = view.document().unwrap();
            for id in ["left", "right"] {
                let node = doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap();
                assert!(node.layout.border_rect.w > 0.0 && node.layout.border_rect.h > 0.0,
                    "{id} must have geometry without image metadata");
            }
            let right = doc.get_node(doc.get_element_by_id("right").unwrap()).unwrap();
            assert!(right.layout.border_rect.x >= 240.0);
            let photo = doc.get_node(doc.get_element_by_id("photo").unwrap()).unwrap();
            assert_eq!((photo.image_width, photo.image_height), (0, 0));
            if !image_style.is_empty() {
                assert_eq!((photo.layout.border_rect.w, photo.layout.border_rect.h), (120.0, 80.0));
            }
            drop(doc);
            let mut target = Pixmap::new(480, 320).unwrap();
            view.paint_into(&mut target, 0, 0, 1.0);
            assert!(view.stream_frame.as_ref().unwrap().doc.pending_images.is_some());
            assert!(target.data().chunks_exact(4).any(|pixel| pixel[0] < 128 && pixel[3] > 0),
                "text must paint while the image is pending");
        }
    }

    #[test]
    fn queued_body_and_ready_tail_share_first_paint_without_waiting_for_image_metadata() {
        let mut view = BrowserView::new(320.0, 200.0, PageLoadOptions::default());
        let base = "about:queued-first-body";
        let mut parser = crate::StreamingParser::new(base);
        for html in [
            "<body style='margin:0'><img id=photo><p id=top style='margin:0;height:40px;background:red'>Top</p><div style='height:800px'></div>",
            "<p id=tail style='margin:0;height:40px'>Later</p></body>",
        ] {
            view.tx.send(BrowserViewLoadResult::ParsedChunk {
                load_id: view.load_id, url: base.into(), source_bytes: html.len(),
                mutations: parser.feed_str(html),
            }).unwrap();
        }
        let budget = IdlePollBudget {
            deadline: Instant::now() + Duration::from_secs(5),
            work_started: std::cell::Cell::new(false),
        };
        assert!(view.poll_with_budget(&budget));
        assert!(!view.html_parse_backlog);
        assert!(view.deferred_load_result.is_none());
        assert!(view.active_doc().unwrap().get_element_by_id("tail").is_some());
        let (_tx, rx) = mpsc::channel();
        let frame = view.stream_frame.as_mut().unwrap();
        frame.doc.pending_images = Some(rx);
        frame.doc.images_in_flight.store(1, std::sync::atomic::Ordering::SeqCst);
        assert!(view.update_streamed_frame_before_paint());
        let mut target = Pixmap::new(320, 200).unwrap();
        view.paint_into(&mut target, 0, 0, 1.0);
        assert!(target.data().chunks_exact(4).any(|pixel| pixel[0] > 200 && pixel[1] < 30));
        {
            let doc = view.active_doc().unwrap();
            let photo = doc.get_node(doc.get_element_by_id("photo").unwrap()).unwrap();
            assert_eq!((photo.image_width, photo.image_height), (0, 0));
            assert!(doc.get_node(doc.get_element_by_id("top").unwrap()).unwrap().layout.border_rect.h > 0.0);
        }
        view.scroll_to(0.0, 120.0);
        view.paint_into(&mut target, 0, 0, 1.0);
        assert!(view.active_doc().unwrap().scroll_y > 0.0);
        assert!(view.active_doc().unwrap().get_element_by_id("tail").is_some());
        assert!(!view.poll(), "the ready tail was already consumed in the initial batch");
        assert!(view.active_doc().unwrap().get_element_by_id("tail").is_some());
        view.update_streamed_frame_before_paint();
        let doc = view.active_doc().unwrap();
        assert!(doc.get_node(doc.get_element_by_id("tail").unwrap()).unwrap().layout.border_rect.h > 0.0);
        assert!(doc.pending_images.is_some());
    }

    #[test]
    fn browser_view_lays_out_streamed_body_before_first_paint() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.stream_frame = Some(EngineFrame::empty(480.0, 320.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(
            base,
            "<!doctype html><html><head><style>body{margin:0}p{display:block;margin:0;height:24px}</style></head><body><p>Ready</p>",
        );

        assert!(view.stream_paint_ready);
        let before = view
            .stream_frame
            .as_ref()
            .unwrap()
            .doc
            .root
            .layout
            .margin_rect
            .h;
        assert!(before <= 0.0 || before.is_nan());

        assert!(
            view.update_streamed_frame_before_paint(),
            "browser update/idle should prepare the streamed frame before paint"
        );
        let mut target = Pixmap::new(480, 320).unwrap();
        view.paint_into(&mut target, 0, 0, 1.0);

        let after = view
            .stream_frame
            .as_ref()
            .unwrap()
            .doc
            .root
            .layout
            .margin_rect
            .h;
        assert!(
            after > 0.0,
            "first streamed update must consume UA/inline/current CSS through layout before rendering"
        );
    }

    #[test]
    fn browser_view_update_drives_frame_resource_scheduler() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.stream_frame = Some(EngineFrame::empty(480.0, 320.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(
            base,
            "<!doctype html><html><head><style>.logo{display:block;width:16px;height:16px;background-image:url(/logo.png)}</style></head><body><div class='logo'></div>",
        );

        assert!(
            view.update_streamed_frame_before_paint(),
            "browser update/idle should discover CSS background dependencies"
        );

        assert!(
            view.stream_frame
                .as_ref()
                .unwrap()
                .doc
                .pending_images
                .is_some(),
            "BrowserView must let EngineFrame discover CSS background dependencies"
        );
    }

    #[test]
    fn browser_view_paint_does_not_poll_streamed_resource_queues_after_layout() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.stream_frame = Some(EngineFrame::empty(480.0, 320.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(base, "<!doctype html><body><p>Ready</p>");

        let mut target = Pixmap::new(480, 320).unwrap();
        assert!(view.update_streamed_frame_before_paint());
        view.paint_into(&mut target, 0, 0, 1.0);
        assert!(!view.stream_needs_layout);

        let (tx, rx) = std::sync::mpsc::channel();
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_author("p{color:red}");
        tx.send(
            (
                0,
                "https://example.test/late.css".to_string(),
                sheet,
                String::new(),
            )
                .into(),
        )
        .unwrap();
        view.stream_frame.as_mut().unwrap().doc.pending_stylesheets = Some(rx);

        view.paint_into(&mut target, 0, 0, 1.0);

        assert!(
            view.stream_frame
                .as_ref()
                .unwrap()
                .doc
                .pending_stylesheets
                .is_some(),
            "paint must not drain async resources; BrowserView::drive_idle owns frame updates"
        );
        assert!(
            view.update_streamed_frame_before_paint(),
            "the browser idle/update loop should consume pending resources"
        );
    }

    #[test]
    fn headless_idle_installs_completed_image_after_clean_layout() {
        let mut view = BrowserView::new(160.0, 120.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.stream_frame = Some(EngineFrame::empty(160.0, 120.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(base,
            "<!doctype html><body style='margin:0'><img id='late' width='16' height='16'>");
        view.stream_frame.as_mut().unwrap().finish_loading();
        assert!(view.update_streamed_frame_before_paint());
        let mut target = Pixmap::new(160, 120).unwrap();
        view.paint_into(&mut target, 0, 0, 1.0);
        let frame = view.stream_frame.as_mut().unwrap();
        let generation = frame.doc.layout_generation;
        let node_id = frame.doc.get_element_by_id("late").unwrap();
        let url = "https://example.test/late.png";
        frame.doc.find_webcore_mut(node_id).unwrap().resolved_src = url.into();
        let (tx, rx) = mpsc::sync_channel(1);
        frame.doc.pending_images = Some(rx);
        tx.send(crate::types::PendingImageResult::Loaded {
            node_id,
            path: Vec::new(),
            target: crate::types::PendingImageTarget::Element,
            url: url.into(),
            decoded: crate::html::DecodedImage::Raster(Arc::new(vec![255, 0, 0, 255].repeat(16 * 16)), 16, 16),
        }).unwrap();
        drop(tx);
        view.last_stream_frame_update = Some(Instant::now() - Duration::from_secs(1));

        // The debugger's document accessor must not be the resource scheduler.
        assert!(view.document_and_renderer_mut().is_some());
        assert!(view.document().unwrap().get_box_by_id(node_id).unwrap().image_data.is_none());
        assert!(view.drive_headless_idle());
        assert!(view.document().unwrap().get_box_by_id(node_id).unwrap().image_data.is_some());
        assert_eq!(view.document().unwrap().layout_generation, generation);
        view.paint_into(&mut target, 0, 0, 1.0);
        let pixel = target.pixel(8, 8).unwrap();
        assert_eq!((pixel.red(), pixel.green(), pixel.blue(), pixel.alpha()), (255, 0, 0, 255));
        assert!(!view.drive_headless_idle());
        assert_eq!(view.document().unwrap().layout_generation, generation);
    }

    #[test]
    fn browser_view_paint_consumes_streamed_hover_style_work() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.stream_frame = Some(EngineFrame::empty(480.0, 320.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(
            base,
            r#"
            <!doctype html><html><head><style>
              body { margin: 0; }
              mdn-dropdown { display: contents; }
              .menu { display: flex; }
              .menu__tab-button {
                display: flex;
                align-items: center;
                padding: 8px 12px;
                background: rgb(0, 0, 0);
                color: white;
              }
              .menu__tab-button:is([aria-expanded=true], :hover) {
                background: rgb(0, 96, 223);
              }
            </style></head><body>
              <nav class="menu">
                <mdn-dropdown>
                  <button id="tab" class="menu__tab-button">HTML</button>
                </mdn-dropdown>
              </nav>
            "#,
        );
        assert!(view.update_streamed_frame_before_paint());

        let tab_id = view.document().unwrap().get_element_by_id("tab").unwrap();
        let rect = view
            .document()
            .unwrap()
            .get_node(tab_id)
            .unwrap()
            .layout
            .border_rect;
        assert!(view.handle_mouse_move(rect.x + rect.w * 0.5, rect.y + rect.h * 0.5));
        assert!(
            view.stream_needs_layout,
            "streamed hover should queue style/layout work for the browser frame"
        );

        let mut target = Pixmap::new(480, 320).unwrap();
        view.paint_into(&mut target, 0, 0, 1.0);
        assert!(
            !view.stream_needs_layout,
            "paint should consume queued interaction layout without polling resources"
        );
        let document = view.document().unwrap();
        let tab = document.get_node(tab_id).unwrap();
        assert_eq!(tab.style.background.background_color.r, 0);
        assert_eq!(tab.style.background.background_color.g, 96);
        assert_eq!(tab.style.background.background_color.b, 223);
    }

    #[test]
    fn browser_view_popup_pick_does_not_activate_covered_link_or_pointer_listener() {
        let mut view = BrowserView::new(320.0, 200.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.stream_frame = Some(EngineFrame::empty(320.0, 200.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(base,
            "<body style='margin:0'><a id='covered' href='https://example.test/wrong' style='position:absolute;top:0;left:0;width:320px;height:140px'>Covered link</a>\
             <select id='s' style='position:absolute;top:160px;width:160px'><option>A</option><option>B</option><option>C</option></select></body>");
        assert!(view.update_streamed_frame_before_paint());
        let calls = Arc::new(Mutex::new(0));
        let observed = calls.clone();
        let (point, id) = {
            let mut doc = view.active_doc_mut().unwrap();
            let covered = doc.get_element_by_id("covered").unwrap();
            doc.add_event_listener(
                covered,
                "pointerup",
                Box::new(move |_, _| {
                    *observed.lock().unwrap() += 1;
                }),
                crate::dom::events::ListenerOptions::default(),
            );
            let id = doc.get_element_by_id("s").unwrap();
            doc.open_select = id;
            let popup = doc.select_popup().unwrap();
            let row = &popup.rows[1];
            (
                (
                    popup.rect.x + 10.0,
                    popup.rect.y + 4.0 + row.top + row.height / 2.0,
                ),
                id,
            )
        };
        let before_url = view.url.clone();
        view.handle_mouse_button(HtmlEventType::MouseDown, point.0, point.1, 0);
        view.handle_mouse_button(HtmlEventType::MouseUp, point.0, point.1, 0);
        assert_eq!(view.document().unwrap().selected_index(id), 1);
        assert_eq!(
            view.url, before_url,
            "popup must not navigate the covered link"
        );
        assert_eq!(
            *calls.lock().unwrap(),
            0,
            "popup must not dispatch pointerup beneath itself"
        );
    }

    #[test]
    fn browser_view_select_popup_wheel_repaints_without_page_layout() {
        let mut view = BrowserView::new(320.0, 200.0, PageLoadOptions::default());
        let base = "https://example.test/";
        let options: String = (0..30)
            .map(|i| format!("<option>Item {i}</option>"))
            .collect();
        view.stream_frame = Some(EngineFrame::empty(320.0, 200.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(base, &format!(
            "<body style='margin:0'><select id='s' style='position:absolute;top:160px;width:160px'>{options}</select></body>"));
        assert!(view.update_streamed_frame_before_paint());
        let mut target = Pixmap::new(320, 200).unwrap();
        view.paint_into(&mut target, 0, 0, 1.0);
        let (point, generation) = {
            let mut doc = view.active_doc_mut().unwrap();
            doc.open_select = doc.get_element_by_id("s").unwrap();
            let popup = doc.select_popup().unwrap();
            (
                (popup.rect.x + 20.0, popup.rect.y + 20.0),
                doc.layout_generation,
            )
        };
        view.handle_mouse_move(point.0, point.1);
        assert!(view.handle_wheel(0.0, 80.0));
        view.paint_into(&mut target, 0, 0, 1.0);
        let doc = view.document().unwrap();
        assert_eq!(doc.dropdown_scroll, 80.0);
        assert_eq!(doc.scroll_y, 0.0);
        assert_eq!(
            doc.layout_generation, generation,
            "popup wheel must not relayout the page"
        );
    }

    #[test]
    fn canceled_wheel_preserves_smooth_motion_and_host_scroll_aborts_it() {
        let doc = crate::parse_html(
            "<style>html{scroll-behavior:smooth}body{margin:0;height:900px}</style><main>Page</main>",
        );
        let mut view = BrowserView::new(400.0, 300.0, PageLoadOptions::default());
        view.attach_document(crate::browser::BrowserDocument::new(doc));
        view.handle_mouse_move(20.0, 20.0);
        let generation = view.document().unwrap().layout_generation;
        {
            let mut doc = view.active_doc_mut().unwrap();
            let root = doc.root.node_id;
            doc.add_event_listener(
                root,
                "wheel",
                Box::new(|event, _| {
                    event.prevent_default();
                }),
                crate::dom::events::ListenerOptions::default(),
            );
            doc.viewport_scroll_to(0.0, 120.0, 400.0, 300.0);
        }
        view.handle_wheel(0.0, 40.0);
        assert_eq!(view.document().unwrap().smooth_scrolls.len(), 1);
        assert_eq!(view.scroll_y(), 0.0);
        view.scroll_to(0.0, 0.0);
        assert!(view.document().unwrap().smooth_scrolls.is_empty());
        assert_eq!(view.document().unwrap().layout_generation, generation);
    }

    #[test]
    fn streamed_smooth_scroll_requests_repaint_viewport_and_element_offsets() {
        use crate::dom::api::{ScrollBehavior, ScrollToOptions};
        for element in [false, true] {
            let mut view = BrowserView::new(400.0, 300.0, PageLoadOptions::default());
            let base = "https://example.test/";
            view.stream_frame = Some(EngineFrame::empty(400.0, 300.0));
            view.stream_frame.as_mut().unwrap().start_streaming(base);
            let html = if element {
                "<body style='margin:0'><div id=box style='overflow:auto;width:100px;height:100px'><div style='height:100px;background:red'></div><div style='height:100px;background:blue'></div></div></body>"
            } else {
                "<body style='margin:0'><div style='height:300px;background:red'></div><div style='height:300px;background:blue'></div></body>"
            };
            view.feed_streaming_chunk(base, html);
            view.update_streamed_frame_before_paint();
            let mut pixels = Pixmap::new(400, 300).unwrap();
            view.paint_into(&mut pixels, 0, 0, 1.0);
            assert_eq!(pixels.pixel(50, 50).unwrap().red(), 255);
            let generation = view.document().unwrap().layout_generation;
            let options = ScrollToOptions {
                top: Some(if element { 100.0 } else { 300.0 }),
                behavior: ScrollBehavior::Smooth,
                ..Default::default()
            };
            if element {
                let id = view.document().unwrap().get_element_by_id("box").unwrap();
                view.scroll_element_to_with_options(id, options);
            } else {
                view.scroll_to_with_options(options);
            }
            view.stream_frame.as_mut().unwrap().doc.smooth_scrolls[0].start_time -=
                std::time::Duration::from_millis(300);
            assert!(
                view.update_streamed_frame_before_paint(),
                "scroll damage must request visible paint"
            );
            view.paint_into(&mut pixels, 0, 0, 1.0);
            assert_eq!(
                pixels.pixel(50, 50).unwrap().blue(),
                255,
                "element={element}"
            );
            assert_eq!(view.document().unwrap().layout_generation, generation);
        }
    }

    #[test]
    fn wheel_at_scroll_bounds_does_not_request_repaint() {
        let doc = crate::parse_html(
            "<body style='margin:0'><div style='height:100px'>Short page</div></body>",
        );
        let mut view = BrowserView::new(400.0, 300.0, Default::default());
        view.attach_document(crate::browser::BrowserDocument::new(doc));
        view.paint_into(&mut Pixmap::new(400, 300).unwrap(), 0, 0, 1.0);
        view.handle_mouse_move(50.0, 50.0);
        assert!(!view.handle_wheel(0.0, 40.0));
        assert!(!view.handle_wheel(0.0, -40.0));
        assert_eq!(view.document().unwrap().scroll_y, 0.0);
    }

    #[test]
    fn streamed_wheel_samples_coalesce_at_the_browser_update_boundary() {
        let mut view = BrowserView::new(400.0, 300.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.stream_frame = Some(EngineFrame::empty(400.0, 300.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(base, "<body style='margin:0'><div id=box style='width:100px;height:100px;overflow:auto'><div style='height:400px'></div></div></body>");
        view.update_streamed_frame_before_paint();
        view.handle_mouse_move(50.0, 50.0);
        view.paint_into(&mut Pixmap::new(400, 300).unwrap(), 0, 0, 1.0);
        let generation = view.document().unwrap().layout_generation;
        let count = std::sync::Arc::new(std::sync::Mutex::new(0));
        let seen = count.clone();
        {
            let mut doc = view.active_doc_mut().unwrap();
            let id = doc.get_element_by_id("box").unwrap();
            doc.add_event_listener(
                id,
                "scroll",
                Box::new(move |_, doc| {
                    assert_eq!(doc.element_scroll_top(id), 60.0);
                    *seen.lock().unwrap() += 1;
                }),
                crate::dom::events::ListenerOptions::default(),
            );
        }
        for _ in 0..3 {
            assert!(view.handle_wheel(0.0, 20.0));
        }
        assert_eq!(*count.lock().unwrap(), 0);
        view.drive_idle_for_test();
        assert_eq!(*count.lock().unwrap(), 1);
        assert_eq!(view.document().unwrap().layout_generation, generation);
    }

    #[test]
    fn browser_view_sticky_sidebar_routes_wheel_and_scrollbar_without_layout() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        view.attach_document(crate::browser::BrowserDocument::new(crate::parse_html(
            "<style>body{margin:0}#wrapper{height:2000px;padding-top:100px}#pane{position:sticky;top:24px;width:180px;height:260px;overflow:auto}#content{height:800px}</style><div id=wrapper><div id=pane><div id=content></div></div></div>",
        )));
        let mut target = Pixmap::new(480, 320).unwrap();
        view.paint_into(&mut target, 0, 0, 1.0);
        view.scroll_to(0.0, 600.0);
        view.paint_into(&mut target, 0, 0, 1.0);
        let generation = view.document().unwrap().layout_generation;
        let pane = view.document().unwrap().get_element_by_id("pane").unwrap();
        view.handle_mouse_move(50.0, 100.0);
        assert!(view.handle_wheel(0.0, 60.0));
        assert_eq!(view.scroll_y(), 600.0);
        assert_eq!(
            view.document()
                .unwrap()
                .get_node(pane)
                .unwrap()
                .layout
                .scroll_top,
            60.0
        );
        assert!(view.handle_mouse_button(HtmlEventType::MouseDown, 178.0, 200.0, 0));
        assert!(
            view.document()
                .unwrap()
                .get_node(pane)
                .unwrap()
                .layout
                .scroll_top
                > 60.0
        );
        let before_drag = view
            .document()
            .unwrap()
            .get_node(pane)
            .unwrap()
            .layout
            .scroll_top;
        assert!(view.handle_mouse_move(178.0, 230.0));
        assert!(
            view.document()
                .unwrap()
                .get_node(pane)
                .unwrap()
                .layout
                .scroll_top
                > before_drag
        );
        view.handle_mouse_button(HtmlEventType::MouseUp, 178.0, 230.0, 0);
        assert_eq!(view.scroll_y(), 600.0);
        view.handle_mouse_move(250.0, 100.0);
        assert!(view.handle_wheel(0.0, 60.0));
        assert_eq!(view.scroll_y(), 660.0);
        view.paint_into(&mut target, 0, 0, 1.0);
        assert_eq!(view.document().unwrap().layout_generation, generation);
    }

    #[test]
    fn browser_view_wheel_scrolls_inner_container_without_layout() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.stream_frame = Some(EngineFrame::empty(480.0, 320.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(base, "<!doctype html><body style='margin:0'><div id='mail' style='width:100px;height:100px;overflow:auto'><div style='position:relative;height:100px;background:red'></div><div style='position:relative;height:100px;background:blue'></div></div></body>");
        assert!(view.update_streamed_frame_before_paint());
        let mut target = Pixmap::new(480, 320).unwrap();
        view.paint_into(&mut target, 0, 0, 1.0);
        assert_eq!(target.pixel(50, 50).unwrap().red(), 255);
        let generation = view.document().unwrap().layout_generation;
        view.handle_mouse_move(50.0, 50.0);
        assert!(view.handle_wheel(0.0, 60.0));
        let doc = view.document().unwrap();
        let id = doc.get_element_by_id("mail").unwrap();
        assert_eq!(doc.get_node(id).unwrap().layout.scroll_top, 60.0);
        assert_eq!(doc.scroll_y, 0.0);
        assert_eq!(doc.layout_generation, generation);
        drop(doc);
        view.paint_into(&mut target, 0, 0, 1.0);
        assert_eq!(target.pixel(50, 50).unwrap().blue(), 255);
        let outside = target.pixel(50, 150).unwrap();
        assert_eq!(
            (outside.red(), outside.green(), outside.blue()),
            (255, 255, 255),
            "deferred positioned rows must remain clipped to the scrollport"
        );
        assert_eq!(view.document().unwrap().layout_generation, generation);
    }

    #[test]
    fn scrollbar_drag_defers_pending_control_layout_until_paint() {
        let mut view = BrowserView::new(400.0, 300.0, PageLoadOptions::default());
        view.attach_document(crate::browser::BrowserDocument::new(crate::parse_html(
            "<style>body{margin:0;height:1200px}</style><input id=field value=hello>",
        )));
        let mut pixels = Pixmap::new(400, 300).unwrap();
        view.paint_into(&mut pixels, 0, 0, 1.0);
        let generation = view.document().unwrap().layout_generation;
        {
            let mut doc = view.active_doc_mut().unwrap();
            let field = doc.get_element_by_id("field").unwrap();
            doc.set_style_property(field, "width", "200px");
            doc.scrollbar_drag = Some(crate::types::ScrollbarDrag {
                kind: crate::types::ScrollbarDragKind::Viewport,
                start_mouse_x: 395.0,
                start_mouse_y: 20.0,
                start_scroll: 0.0,
                scroll_per_px: 4.0,
            });
        }
        for y in [30.0, 40.0, 50.0] {
            assert!(view.handle_mouse_move(395.0, y));
            assert_eq!(
                view.document().unwrap().layout_generation,
                generation,
                "pointer dispatch must not synchronously flush pending layout"
            );
        }
        assert_eq!(view.scroll_y(), 120.0);
        assert!(view.handle_mouse_button(HtmlEventType::MouseUp, 395.0, 50.0, 0));
        assert_eq!(view.document().unwrap().layout_generation, generation);
        view.paint_into(&mut pixels, 0, 0, 1.0);
        assert!(view.document().unwrap().layout_generation > generation);
        assert!(view.document().unwrap().scrollbar_drag.is_none());
    }

    #[test]
    fn inner_scrollbar_drag_reuses_retained_pixels_and_updates_content() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        view.attach_document(crate::browser::BrowserDocument::new(crate::parse_html(
            "<body style='margin:0;background:white'><div id=pane style='width:200px;height:120px;overflow:auto'><div style='height:140px;background:red'></div><div style='height:160px;background:blue'></div></div></body>",
        )));
        let mut target = Pixmap::new(480, 320).unwrap();
        view.paint_into(&mut target, 0, 0, 1.0);
        {
            let document = view.doc.as_ref().unwrap().clone();
            let doc = document.read();
            assert!(
                view.renderer
                    .prime_retained_scroll_for_test(&doc, &mut target)
            );
        }
        let retained = view.renderer.retained_scroll_pixels_for_test().unwrap();
        let generation = view.document().unwrap().layout_generation;
        {
            let mut doc = view.active_doc_mut().unwrap();
            let pane = doc.get_element_by_id("pane").unwrap();
            doc.scrollbar_drag = Some(crate::types::ScrollbarDrag {
                kind: crate::types::ScrollbarDragKind::ElementVertical(pane),
                start_mouse_x: 195.0,
                start_mouse_y: 0.0,
                start_scroll: 0.0,
                scroll_per_px: 1.0,
            });
        }
        for (y, expected) in [(140.0, (0, 255)), (0.0, (255, 0))] {
            assert!(view.handle_mouse_move(195.0, y));
            view.paint_into(&mut target, 0, 0, 1.0);
            let pixel = target.pixel(50, 50).unwrap();
            assert_eq!((pixel.red(), pixel.blue()), expected);
            assert_eq!(view.document().unwrap().layout_generation, generation);
            assert!(Arc::ptr_eq(
                &retained,
                &view.renderer.retained_scroll_pixels_for_test().unwrap()
            ));
        }
    }

    #[test]
    fn resized_streamed_view_recomputes_viewport_transforms() {
        let mut view = BrowserView::new(600.0, 200.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.stream_frame = Some(EngineFrame::empty(600.0, 200.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(base, "<!doctype html><style>body{margin:0;background:white}#box{position:relative;left:calc(100vw + 10px);transform:translateX(calc(-100vw));width:40px;height:40px;background:red}</style><div id=box></div>");
        assert!(view.update_streamed_frame_before_paint());
        for scale in [1, 2] {
            for width in [600, 1000, 600] {
                view.resize(width as f32, 200.0);
                let mut cropped = Pixmap::new(400 * scale, 200 * scale).unwrap();
                view.paint_into(&mut cropped, 0, 0, scale as f32);
                let pixel = cropped.pixel(15 * scale, 15 * scale).unwrap();
                assert!(pixel.red() > 200 && pixel.green() < 40,
                    "viewport {width}, DPR {scale}: cropped target changed CSS viewport: {pixel:?}");
                let mut pixels = Pixmap::new(width * scale, 200 * scale).unwrap();
                view.paint_into(&mut pixels, 0, 0, scale as f32);
                let pixel = pixels.pixel(15 * scale, 15 * scale).unwrap();
                assert!(pixel.red() > 200 && pixel.green() < 40,
                    "viewport {width}, DPR {scale}: transformed box moved away: {pixel:?}");
            }
        }
    }

    #[test]
    fn programmatic_scroll_reuses_retained_pixels_without_relayout() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.stream_frame = Some(EngineFrame::empty(480.0, 320.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(base, "<!doctype html><body style='margin:0;background:white'><div id='pane' style='width:200px;height:120px;overflow:auto'><div style='height:140px;background:red'></div><div style='height:160px;background:blue'></div></div></body>");
        assert!(view.update_streamed_frame_before_paint());
        let mut target = Pixmap::new(480, 320).unwrap();
        view.paint_into(&mut target, 0, 0, 1.0);
        assert!(
            view.renderer.prime_retained_scroll_for_test(
                &view.stream_frame.as_ref().unwrap().doc,
                &mut target
            )
        );
        let pixels = view.renderer.retained_scroll_pixels_for_test().unwrap();
        let doc = view.document().unwrap();
        let pane = doc.get_element_by_id("pane").unwrap();
        let generation = doc.layout_generation;
        drop(doc);
        for top in [140.0, 0.0] {
            assert!(view.scroll_element_to_with_options(
                pane,
                crate::dom::api::ScrollToOptions {
                    top: Some(top),
                    behavior: crate::dom::api::ScrollBehavior::Instant,
                    ..Default::default()
                }
            ));
            view.paint_into(&mut target, 0, 0, 1.0);
            assert!(Arc::ptr_eq(
                &pixels,
                &view.renderer.retained_scroll_pixels_for_test().unwrap()
            ));
            assert_eq!(view.document().unwrap().layout_generation, generation);
            let pixel = target.pixel(50, 50).unwrap();
            assert_eq!(
                (pixel.red(), pixel.blue()),
                if top == 0.0 { (255, 0) } else { (0, 255) }
            );
        }
    }

    #[test]
    fn inner_bidi_ellipsis_scroll_updates_visibility_without_relayout() {
        use crate::renderer::display_list::PaintCmd;
        for scale in [1, 2] {
            let mut view = BrowserView::new(400.0, 160.0, PageLoadOptions::default());
            view.renderer = crate::Renderer::from_font_system(
                crate::layout::inline_layout::cache_test_font_system(false));
            view.attach_document(crate::browser::BrowserDocument::new(crate::parse_html(
                "<!doctype html><body style='margin:0;background:white;font:16px/24px Rune Cache Fixture'>\
                 <div id=pane style='width:78px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis'>\
                 abc&#x5d0;&#x5d1;&#x5d2;&#x5d3;&#x5d4;&#x5d5;123456789</div></body>")));
            let mut target = Pixmap::new(400 * scale, 160 * scale).unwrap();
            view.paint_into(&mut target, 0, 0, scale as f32);
            let initial_pixels = target.data().to_vec();
            let masks = |view: &BrowserView| {
                view.renderer.retained_display_list().expect("retained paint").commands.iter()
                    .filter_map(|command| match command {
                        PaintCmd::PushGlyphPaint { paint } => paint.text_visibility.clone(),
                        _ => None,
                    }).collect::<Vec<_>>()
            };
            let initial_masks = masks(&view);
            assert!(!initial_masks.is_empty(), "initial bidi overflow requires source visibility");
            let doc = view.document().unwrap();
            let pane = doc.get_element_by_id("pane").unwrap();
            let end = doc.element_scroll_width(pane) - doc.client_width(pane);
            let generation = doc.layout_generation;
            assert!(end > 25.0);
            drop(doc);
            for left in [25.0, end, 0.0] {
                assert!(view.scroll_element_to_with_options(pane, crate::dom::api::ScrollToOptions {
                    left: Some(left), behavior: crate::dom::api::ScrollBehavior::Instant,
                    ..Default::default()
                }));
                view.paint_into(&mut target, 0, 0, scale as f32);
                let doc = view.document().unwrap();
                assert_eq!(doc.layout_generation, generation, "inner scroll must not relayout");
                assert_eq!((doc.scroll_x, doc.scroll_y), (0.0, 0.0));
                drop(doc);
                if left == 0.0 {
                    assert_eq!(masks(&view), initial_masks);
                    assert_eq!(target.data(), initial_pixels, "DPR={scale}: returning to start restores pixels");
                } else if left == end {
                    assert!(masks(&view).is_empty(), "no ellipsis mask once the line end is visible");
                } else {
                    assert_ne!(masks(&view), initial_masks, "inner scroll must replace stale source ranges");
                }
            }
        }
    }

    #[test]
    fn cssom_viewport_element_scroll_survives_paint_and_wakes_smooth_frames() {
        for quirks in [false, true] {
            let mut view = BrowserView::new(400.0, 300.0, PageLoadOptions::default());
            let doctype = if quirks { "" } else { "<!doctype html>" };
            view.attach_document(crate::browser::BrowserDocument::new(crate::parse_html(&format!(
                "{doctype}<html><head><style>body{{margin:0}}main{{width:900px;height:1200px;background:green}}</style></head><body><main></main></body></html>"
            ))));
            let mut target = Pixmap::new(400, 300).unwrap();
            view.paint_into(&mut target, 0, 0, 1.0);
            let doc = view.document().unwrap();
            let owner = if quirks { doc.body().unwrap() } else { doc.root.node_id };
            let generation = doc.layout_generation;
            drop(doc);
            assert!(view.scroll_element_to_with_options(owner, crate::dom::api::ScrollToOptions {
                left: Some(50.0), top: Some(100.0), behavior: crate::dom::api::ScrollBehavior::Instant,
            }));
            assert!(view.scroll_priority_frame);
            view.paint_into(&mut target, 0, 0, 1.0);
            let doc = view.document().unwrap();
            assert_eq!((doc.scroll_x, doc.scroll_y), (50.0, 100.0));
            assert_eq!(doc.layout_generation, generation);
            drop(doc);
            assert!(view.scroll_element_to_with_options(owner, crate::dom::api::ScrollToOptions {
                top: Some(200.0), behavior: crate::dom::api::ScrollBehavior::Smooth,
                ..Default::default()
            }));
            assert_eq!(view.document().unwrap().smooth_scrolls[0].element_id, 0);
            assert!(view.scroll_element_to_with_options(owner, crate::dom::api::ScrollToOptions {
                top: Some(100.0), behavior: crate::dom::api::ScrollBehavior::Instant,
                ..Default::default()
            }));
            assert!(view.document().unwrap().smooth_scrolls.is_empty());
        }
    }

    #[test]
    fn browser_view_trackpad_scrolls_both_axes_of_inner_container() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.stream_frame = Some(EngineFrame::empty(480.0, 320.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(base, "<!doctype html><body style='margin:0'><div id='pane' style='width:100px;height:100px;overflow:auto'><div style='width:300px;height:300px;background:red'></div></div></body>");
        assert!(view.update_streamed_frame_before_paint());
        let generation = view.document().unwrap().layout_generation;
        view.handle_mouse_move(50.0, 50.0);
        assert!(view.handle_wheel(40.0, 60.0));
        let doc = view.document().unwrap();
        let pane = doc
            .get_node(doc.get_element_by_id("pane").unwrap())
            .unwrap();
        assert_eq!(pane.layout.scroll_left, 40.0);
        assert_eq!(pane.layout.scroll_top, 60.0);
        assert_eq!(doc.scroll_x, 0.0);
        assert_eq!(doc.scroll_y, 0.0);
        assert_eq!(doc.layout_generation, generation);
    }

    #[test]
    fn browser_view_wheel_uses_painted_hit_target_not_offscreen_drawer() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.stream_frame = Some(EngineFrame::empty(480.0, 320.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(base, "<!doctype html><body style='margin:0'><nav style='position:fixed;top:0;left:0;width:200px;height:200px;transform:translateX(-100%);z-index:10'><div id='drawer' style='height:200px;overflow:auto'><div style='height:600px'>Offscreen</div></div></nav><main style='height:2000px'>Page</main></body>");
        assert!(view.update_streamed_frame_before_paint());
        let generation = view.document().unwrap().layout_generation;
        view.handle_mouse_move(100.0, 100.0);
        assert!(view.handle_wheel(0.0, 60.0));
        let doc = view.document().unwrap();
        assert_eq!(doc.scroll_y, 60.0);
        assert_eq!(doc.element_scroll_top(doc.get_element_by_id("drawer").unwrap()), 0.0);
        assert_eq!(doc.layout_generation, generation);
    }

    #[test]
    fn browser_view_wheel_targets_transformed_scroller_and_respects_occlusion() {
        for cover in [false, true] {
            let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
            let base = "https://example.test/";
            view.stream_frame = Some(EngineFrame::empty(480.0, 320.0));
            view.stream_frame.as_mut().unwrap().start_streaming(base);
            let overlay = if cover { "<div style='position:fixed;top:0;left:200px;width:100px;height:100px;z-index:20;background:blue'>Cover</div>" } else { "" };
            view.feed_streaming_chunk(base, &format!("<!doctype html><body style='margin:0'><div id='pane' style='position:fixed;top:0;left:0;width:100px;height:100px;transform:translateX(200px);overflow:auto;z-index:10'><div style='height:300px;background:red'>Inside</div></div>{overlay}<main style='height:2000px'>Page</main></body>"));
            assert!(view.update_streamed_frame_before_paint());
            let generation = view.document().unwrap().layout_generation;
            view.handle_mouse_move(250.0, 50.0);
            assert!(view.handle_wheel(0.0, 60.0));
            let doc = view.document().unwrap();
            assert_eq!(doc.element_scroll_top(doc.get_element_by_id("pane").unwrap()), if cover { 0.0 } else { 60.0 });
            assert_eq!(doc.scroll_y, if cover { 60.0 } else { 0.0 });
            assert_eq!(doc.layout_generation, generation);
        }
    }

    #[test]
    fn browser_view_wheel_reaches_scroller_through_contents_wrappers() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.stream_frame = Some(EngineFrame::empty(480.0, 320.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(base, "<!doctype html><body style='margin:0'><div style='display:contents'><div style='display:contents'><div id='mail' style='width:200px;height:100px;overflow:auto'><div style='height:100px;background:red'></div><div style='height:100px;background:blue'></div></div></div></div></body>");
        assert!(view.update_streamed_frame_before_paint());
        let mut target = Pixmap::new(480, 320).unwrap();
        view.paint_into(&mut target, 0, 0, 1.0);
        let generation = view.document().unwrap().layout_generation;
        view.handle_mouse_move(50.0, 50.0);
        assert!(view.handle_wheel(0.0, 60.0));
        view.paint_into(&mut target, 0, 0, 1.0);
        let doc = view.document().unwrap();
        let id = doc.get_element_by_id("mail").unwrap();
        assert_eq!(doc.element_scroll_top(id), 60.0);
        assert_eq!(doc.scroll_y, 0.0);
        assert_eq!(doc.layout_generation, generation);
        assert_eq!(target.pixel(50, 50).unwrap().blue(), 255);
    }

    #[test]
    fn browser_view_scroll_priority_defers_streamed_resource_update() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.stream_frame = Some(EngineFrame::empty(480.0, 320.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(
            base,
            "<!doctype html><body><div style='height:2000px'>Ready</div>",
        );
        assert!(view.update_streamed_frame_before_paint());
        assert!(view.handle_wheel(0.0, 80.0));

        let (tx, rx) = std::sync::mpsc::channel();
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_author("div{color:red}");
        tx.send(
            (
                0,
                "https://example.test/late.css".to_string(),
                sheet,
                String::new(),
            )
                .into(),
        )
        .unwrap();
        view.stream_frame.as_mut().unwrap().doc.pending_stylesheets = Some(rx);

        let changed = view.drive_idle_for_test();
        assert!(changed, "scroll-priority idle should request a redraw");
        assert!(
            view.stream_frame
                .as_ref()
                .unwrap()
                .doc
                .pending_stylesheets
                .is_some(),
            "scroll-priority idle must not drain resource queues before presenting scroll"
        );
    }

    #[test]
    fn exposed_scroll_canvas_fills_only_expanded_gutters_at_each_scale() {
        for scale in [1.0_f32, 1.25, 2.0] {
            let mut view = BrowserView::new(320.0, 200.0, PageLoadOptions::default());
            view.feed_streaming_chunk("https://example.test/",
                "<html style='background:rgb(17,51,85)'><body style='margin:0'><div style='height:1200px;background:green'></div></body></html>");
            assert!(view.update_streamed_frame_before_paint());
            let x = 7_u32;
            let y = 20_u32; // Chrome offset stays physical at both scales.
            let width = (400.0 * scale) as u32;
            let height = (300.0 * scale) as u32;
            let old_width = (320.0 * scale) as u32;
            let old_height = (200.0 * scale) as u32;
            let mut target = Pixmap::new(x + width + 9, y + height + 11).unwrap();
            target.fill(tiny_skia::Color::from_rgba8(241, 19, 203, 255));
            view.paint_into(&mut target, x as i32, y as i32, scale);
            let content = target.pixel(x + 10, y + 10).unwrap();
            assert_eq!((content.red(), content.green(), content.blue()), (0, 128, 0));
            let before = target.data().to_vec();
            let generation = view.document().unwrap().layout_generation;
            assert!(view.handle_wheel(0.0, 80.0));
            assert!(view.scroll_presentation_pending());

            view.paint_exposed_scroll_canvas(&mut target, x, y, width, height, scale);
            for py in 0..target.height() {
                for px in 0..target.width() {
                    let offset = ((py * target.width() + px) * 4) as usize;
                    let exposed = px >= x && px < x + width && py >= y && py < y + height
                        && (px >= x + old_width || py >= y + old_height);
                    let expected = if exposed { &[17, 51, 85, 255][..] }
                        else { &before[offset..offset + 4] };
                    assert_eq!(&target.data()[offset..offset + 4], expected,
                        "unexpected gutter/content/chrome pixel at ({px},{py}), scale={scale}");
                }
            }
            assert_eq!(view.document().unwrap().layout_generation, generation);
            assert_eq!(view.document().unwrap().scroll_y, 80.0);
            assert!(view.scroll_presentation_pending(), "gutter fill is not scroll presentation");
            view.paint_into(&mut target, x as i32, y as i32, scale);
            assert!(!view.scroll_presentation_pending());
            assert_eq!(view.document().unwrap().layout_generation, generation);
        }
    }

    #[test]
    fn exposed_scroll_canvas_does_not_overwrite_on_shrink() {
        for scale in [1.0_f32, 1.25, 2.0] {
            let mut view = BrowserView::new(320.0, 200.0, PageLoadOptions::default());
            view.feed_streaming_chunk("https://example.test/",
                "<html style='background:rgb(17,51,85)'><body style='margin:0'><div style='height:1200px;background:green'></div></body></html>");
            assert!(view.update_streamed_frame_before_paint());
            let mut target = Pixmap::new((400.0 * scale) as u32, 20 + (300.0 * scale) as u32).unwrap();
            target.fill(tiny_skia::Color::from_rgba8(241, 19, 203, 255));
            view.paint_into(&mut target, 0, 20, scale);
            let before = target.data().to_vec();
            let generation = view.document().unwrap().layout_generation;
            assert!(view.handle_wheel(0.0, 80.0));
            view.paint_exposed_scroll_canvas(&mut target, 0, 20,
                (280.0 * scale) as u32, (160.0 * scale) as u32, scale);
            assert_eq!(target.data(), before.as_slice(), "shrink must not paint, scale={scale}");
            assert_eq!(view.document().unwrap().layout_generation, generation);
            assert_eq!(view.document().unwrap().scroll_y, 80.0);
            assert!(view.scroll_presentation_pending());
        }
    }

    #[test]
    fn exposed_scroll_canvas_mixed_axis_resize_clips_to_target() {
        for scale in [1.0_f32, 1.25, 2.0] {
            for (width_css, height_css, target_width_css, target_height_css) in [
                (400.0_f32, 160.0_f32, 360.0_f32, 140.0_f32),
                (280.0_f32, 300.0_f32, 260.0_f32, 240.0_f32),
            ] {
                let mut view = BrowserView::new(320.0, 200.0, PageLoadOptions::default());
                view.feed_streaming_chunk("https://example.test/",
                    "<html style='background:rgb(17,51,85)'><body style='margin:0'><div style='height:1200px;background:green'></div></body></html>");
                assert!(view.update_streamed_frame_before_paint());
                let x = 7_u32;
                let y = 20_u32;
                let width = (width_css * scale).ceil() as u32;
                let height = (height_css * scale).ceil() as u32;
                let old_width = ((320.0 * scale).ceil() as u32).min(width);
                let old_height = ((200.0 * scale).ceil() as u32).min(height);
                let mut target = Pixmap::new(
                    x + (target_width_css * scale).ceil() as u32,
                    y + (target_height_css * scale).ceil() as u32,
                ).unwrap();
                target.fill(tiny_skia::Color::from_rgba8(241, 19, 203, 255));
                view.paint_into(&mut target, x as i32, y as i32, scale);
                let before = target.data().to_vec();
                let generation = view.document().unwrap().layout_generation;
                assert!(view.handle_wheel(0.0, 80.0));

                view.paint_exposed_scroll_canvas(&mut target, x, y, width, height, scale);
                for py in 0..target.height() {
                    for px in 0..target.width() {
                        let offset = ((py * target.width() + px) * 4) as usize;
                        let exposed = px >= x && px < x + width && py >= y && py < y + height
                            && (px >= x + old_width || py >= y + old_height);
                        let expected = if exposed { &[17, 51, 85, 255][..] }
                            else { &before[offset..offset + 4] };
                        assert_eq!(&target.data()[offset..offset + 4], expected,
                            "mixed resize clipped pixel ({px},{py}), scale={scale}, extent={width_css}x{height_css}");
                    }
                }
                assert_eq!(view.document().unwrap().layout_generation, generation);
                assert_eq!(view.document().unwrap().scroll_y, 80.0);
                assert!(view.scroll_presentation_pending());
            }
        }
    }

    fn committed_video_fixture() -> (Box<BrowserView>, u32, Pixmap) {
        // Retained font keys include the database address: keep the renderer
        // at the same address across the fixture's initial paint and return.
        let mut view = Box::new(BrowserView::new(80.0, 60.0, PageLoadOptions::default()));
        let base = "https://pixels.test/";
        view.stream_frame = Some(EngineFrame::empty(80.0, 60.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(base,
            "<body style='margin:0'><video id=clip width=40 height=20 style='display:block;object-fit:fill'></video>");
        let frame = view.stream_frame.as_mut().unwrap();
        let id = frame.doc.get_element_by_id("clip").unwrap();
        assert!(frame.doc.media_present_video_frame(id, crate::video::backend::VideoFrame {
            presentation_size: None, width: 2, height: 2,
            rgba: std::sync::Arc::new(vec![255, 0, 0, 255].repeat(4)), timestamp: 0.0,
        }));
        assert!(view.update_streamed_frame_before_paint());
        let mut pixels = Pixmap::new(80, 60).unwrap();
        view.paint_into(&mut pixels, 0, 0, 1.0);
        assert_eq!(pixels.pixel(20, 10).unwrap().red(), 255);
        (view, id, pixels)
    }

    #[test]
    fn deferred_html_replays_buffered_video_without_publishing_tail_or_consuming_work() {
        let (mut view, id, mut pixels) = committed_video_fixture();
        let generation = view.stream_frame.as_ref().unwrap().doc.layout_generation;
        view.feed_streaming_chunk("https://pixels.test/",
            "<div id=tail style='position:fixed;inset:0;background:lime'>uncommitted</div>");
        view.loading = true;
        view.html_parse_backlog = true;
        let last_update = Instant::now() - ANIMATION_FRAME_INTERVAL;
        view.last_stream_frame_update = Some(last_update);
        assert!(view.defer_queued_html_layout());
        let frame = view.stream_frame.as_mut().unwrap();
        frame.engine.reset_layout_call_count();
        assert!(frame.doc.media_queue_video_frames(id, vec![crate::video::backend::VideoFrame {
            presentation_size: None, width: 2, height: 2,
            rgba: std::sync::Arc::new(vec![0, 0, 255, 255].repeat(4)), timestamp: 0.04,
        }]));
        let state = frame.doc.media_states.get_mut(&id).unwrap();
        state.paused = false;
        state.current_time = 0.05;
        state.last_tick = Some(Instant::now());
        let (css_tx, css_rx) = std::sync::mpsc::channel();
        css_tx.send(crate::types::PendingStylesheetResult::fragment(
            0, "https://pixels.test/later.css".into(), crate::css::Stylesheet::default(), String::new())).unwrap();
        frame.doc.pending_stylesheets = Some(css_rx);
        assert!(view.stream_frame_update_due(), "stream_needs_layout must bypass the source interval");
        assert!(view.drive_headless_idle());
        view.paint_into(&mut pixels, 0, 0, 1.0);
        let sample = pixels.pixel(20, 10).unwrap();
        assert_eq!((sample.red(), sample.green(), sample.blue()), (0, 0, 255));
        let frame = view.stream_frame.as_ref().unwrap();
        assert_eq!(frame.doc.layout_generation, generation);
        assert_eq!(frame.engine.layout_call_count(), 0);
        assert!(frame.doc.pending_stylesheets.as_ref().unwrap().try_recv().is_ok(),
            "pixel mode must not ingest CSS");
        assert!(view.stream_needs_layout);
        assert_eq!(view.last_stream_frame_update, Some(last_update));
        assert!(view.defer_queued_html_layout());
        assert!(frame.doc.find_webcore(frame.doc.get_element_by_id("tail").unwrap()).is_some());
    }

    #[test]
    fn deferred_pixel_cache_mismatch_never_records_uncommitted_dom() {
        let (mut view, _, mut pixels) = committed_video_fixture();
        view.feed_streaming_chunk("https://pixels.test/",
            "<div style='position:fixed;inset:0;background:lime'>uncommitted</div>");
        view.loading = true;
        view.html_parse_backlog = true;
        view.last_stream_frame_update = Some(Instant::now());
        let before = pixels.data().to_vec();
        view.renderer.invalidate_display_list();
        view.paint_into(&mut pixels, 0, 0, 1.0);
        assert_eq!(pixels.data(), before.as_slice());
        assert!(view.stream_needs_layout);
        assert!(view.defer_queued_html_layout());
    }

    #[test]
    fn initial_body_cascade_preparation_keeps_uncommitted_content_out_of_paint() {
        let mut view = BrowserView::new(320.0, 200.0, PageLoadOptions::default());
        view.set_background_geometry_preparation(true);
        view.feed_streaming_chunk("https://example.test/",
            "<style>body{margin:0}#probe{width:40px;height:20px;background:red}</style>\
             <body><div id=probe></div></body>");
        view.update_streamed_frame_before_paint();
        assert!(view.stream_frame.as_ref().unwrap().initial_cascade_preparation_pending());
        assert!(view.stream_content_uncommitted());
        assert!(!view.stream_layout_committed);
        let generation = view.stream_frame.as_ref().unwrap().doc.layout_generation;
        let mut pixels = Pixmap::new(320, 200).unwrap();
        view.paint_into(&mut pixels, 0, 0, 1.0);
        assert_eq!(view.stream_frame.as_ref().unwrap().doc.layout_generation, generation);
        assert!(view.stream_content_uncommitted());

        let deadline = Instant::now() + Duration::from_secs(5);
        while view.stream_content_uncommitted() {
            assert!(Instant::now() < deadline, "initial cascade completion must be admitted");
            view.update_streamed_frame_before_paint();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(view.stream_layout_committed);
        view.paint_into(&mut pixels, 0, 0, 1.0);
        assert_eq!(pixels.pixel(10, 10).unwrap().red(), 255);
        assert_eq!(pixels.pixel(10, 10).unwrap().green(), 0);
    }

    #[test]
    fn browser_view_wheel_paints_while_geometry_preparation_pending_without_restart() {
        let mut view = BrowserView::new(320.0, 200.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.stream_frame = Some(EngineFrame::empty(320.0, 200.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(base,
            "<body style='margin:0'><img id=probe width=40 height=20 style='display:block'><div style='height:60px;background:red'></div><div style='height:1200px;background:blue'></div></body>");
        assert!(view.update_streamed_frame_before_paint());
        let mut target = Pixmap::new(320, 200).unwrap();
        view.paint_into(&mut target, 0, 0, 1.0);
        assert_eq!(target.pixel(10, 30).unwrap().red(), 255);
        view.set_background_geometry_preparation(true);

        let (wake_tx, wake_rx) = std::sync::mpsc::channel();
        let wakes = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed_wakes = wakes.clone();
        let frame = view.stream_frame.as_mut().unwrap();
        frame.set_resource_wake(Some(std::sync::Arc::new(move || {
            observed_wakes.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let _ = wake_tx.send(());
        })));
        let id = frame.doc.get_element_by_id("probe").unwrap();
        let node = frame.doc.get_box_by_id_mut(id).unwrap();
        node.style = std::sync::Arc::new({
            let mut style = node.style.as_ref().clone();
            style.box_.width = crate::types::CssLength::Px(80.0);
            style
        });
        crate::css::cascade::mark_layout_subtree_dirty(&mut frame.doc.root);
        frame.mark_layout_dirty();
        frame.engine.reset_layout_call_count();
        let generation = frame.doc.layout_generation;
        let serial = frame.doc.scroll_action_serial.get(&0).copied().unwrap_or(0);
        view.update_streamed_frame_before_paint();
        // Launch does not poll: the job remains pending even if its result is ready.
        assert!(view.geometry_preparation_pending());
        assert_eq!(view.stream_frame.as_ref().unwrap().doc.layout_generation, generation);

        assert!(view.handle_wheel(0.0, 80.0));
        assert!(view.scroll_priority_frame);
        assert!(view.scroll_presentation_pending());
        assert!(view.drive_idle_for_test(), "pending geometry must not suppress scroll redraw");
        view.paint_into(&mut target, 0, 0, 1.0);
        assert!(!view.scroll_priority_frame);
        assert!(!view.scroll_presentation_pending());
        assert!(view.geometry_preparation_pending(), "scroll paint must not retire or consume the job");
        let frame = view.stream_frame.as_ref().unwrap();
        assert_eq!(frame.doc.scroll_y, 80.0);
        assert_eq!(frame.doc.scroll_action_serial.get(&0), Some(&(serial + 1)));
        assert_eq!(frame.doc.layout_generation, generation);
        assert_eq!(frame.engine.layout_call_count(), 0, "scroll paint must not synchronously layout");
        assert_eq!(frame.doc.get_node(id).unwrap().layout.content_rect.w, 40.0);
        assert_eq!(target.pixel(10, 30).unwrap().blue(), 255,
            "scroll must paint already-committed content before prepared geometry is admitted");

        // The wake follows result publication. Admit it on the next normal idle,
        // without relying on worker duration or sleeping to keep a job pending.
        wake_rx.recv_timeout(Duration::from_secs(5)).expect("geometry worker did not complete");
        view.last_stream_frame_update = Some(Instant::now() - Duration::from_secs(1));
        assert!(view.drive_idle_for_test());
        assert!(!view.geometry_preparation_pending(), "scroll must not stale or restart the completed job");
        let frame = view.stream_frame.as_ref().unwrap();
        assert_eq!(frame.doc.layout_generation, generation + 1);
        assert_eq!(frame.engine.layout_call_count(), 0);
        assert_eq!(frame.doc.scroll_y, 80.0);
        assert_eq!(frame.doc.scroll_action_serial.get(&0), Some(&(serial + 1)));
        assert!((frame.doc.get_node(id).unwrap().layout.content_rect.w - 80.0).abs() < 0.1);
        assert_eq!(wakes.load(std::sync::atomic::Ordering::SeqCst), 1,
            "scroll must retain the original job, not launch another worker");
        view.paint_into(&mut target, 0, 0, 1.0);
        assert_eq!(view.stream_frame.as_ref().unwrap().doc.layout_generation, generation + 1);
        assert_eq!(view.stream_frame.as_ref().unwrap().doc.scroll_y, 80.0);
        assert_eq!(target.pixel(10, 30).unwrap().blue(), 255);
    }

    #[test]
    fn browser_view_prepared_resize_pending_wheel_pointer_hit_pixels_and_single_commit_dpr_1_2() {
        const HTML: &str = "<!doctype html><style>body{margin:0;background:white}\
            #row{display:flex;height:80px}#left,#right{width:50%;height:80px}\
            #left{background:red}#right{background:blue}#tail{height:1200px;background:lime}\
            </style><body><div id=row><div id=left></div><div id=right></div></div>\
            <div id=tail></div></body>";
        fn settled(width: u32, scale: u32) -> (Box<BrowserView>, Pixmap) {
            let mut view = Box::new(BrowserView::new(width as f32, 200.0, PageLoadOptions::default()));
            let base = "https://resize-input.test/";
            view.stream_frame = Some(EngineFrame::empty(width as f32, 200.0));
            view.stream_frame.as_mut().unwrap().start_streaming(base);
            view.feed_streaming_chunk(base, HTML);
            view.update_streamed_frame_before_paint();
            let mut pixels = Pixmap::new(width * scale, 200 * scale).unwrap();
            view.paint_into(&mut pixels, 0, 0, scale as f32);
            assert!(view.stream_layout_committed && !view.stream_content_uncommitted());
            assert!(!view.geometry_preparation_pending());
            (view, pixels)
        }
        for scale in [1, 2] {
            let (mut view, mut old_pixels) = settled(320, scale);
            // Establish hover before snapshot capture. Same-target motion later
            // exercises callbacks without invalidating the interaction environment.
            view.handle_mouse_move(180.0, 20.0);
            view.update_streamed_frame_before_paint();
            view.paint_into(&mut old_pixels, 0, 0, scale as f32);
            let frame = view.stream_frame.as_ref().unwrap();
            let left = frame.doc.get_element_by_id("left").unwrap();
            let right = frame.doc.get_element_by_id("right").unwrap();
            assert_eq!(frame.doc.pointer_hit((181.0, 20.0), 0), Some(right));
            assert_eq!(old_pixels.pixel(181 * scale, 20 * scale).unwrap().blue(), 255);
            let generation = frame.doc.layout_generation;
            let style = frame.doc.get_node(right).unwrap().style.clone();
            let old_rect = frame.doc.get_node(right).unwrap().layout.border_rect;
            let serial = frame.doc.scroll_action_serial.get(&0).copied().unwrap_or(0);
            view.set_background_geometry_preparation(true);
            let (wake_tx, wake_rx) = std::sync::mpsc::channel();
            let wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let observed = wakes.clone();
            view.stream_frame.as_mut().unwrap().set_resource_wake(Some(Arc::new(move || {
                observed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let _ = wake_tx.send(());
            })));
            let (_, paths) = crate::layout::resize_provenance_counts::measure(|| view.resize(400.0, 200.0));
            assert_eq!(paths, [0, 0, 1], "actual prepared-resize owner phase, not an ordinary geometry fixture");
            assert!(view.geometry_preparation_pending() && view.stream_layout_committed);
            assert!(!view.stream_content_uncommitted(), "settled input must not use the initial-content gate");

            let moves = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let wheels = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let scrolls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            for (event, target, observed) in [
                ("mousemove", right, moves.clone()), ("wheel", right, wheels.clone()),
                ("scroll", crate::dom::events::DOCUMENT_TARGET, scrolls.clone()),
            ] {
                view.stream_frame.as_mut().unwrap().doc.add_event_listener(target, event,
                    Box::new(move |event, _| {
                        assert_eq!(event.target, target);
                        observed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    }), crate::dom::events::ListenerOptions::default());
            }
            view.handle_mouse_move(181.0, 20.0);
            assert_eq!(moves.load(std::sync::atomic::Ordering::SeqCst), 1);
            assert!(view.handle_wheel(0.0, 20.0));
            assert_eq!(wheels.load(std::sync::atomic::Ordering::SeqCst), 1);
            assert!(view.scroll_priority_frame && view.scroll_presentation_pending());
            // Scroll priority deterministically avoids result collection even
            // if this very small worker has already published its result.
            assert!(view.drive_idle_for_test());
            let mut pixels = Pixmap::new(400 * scale, 200 * scale).unwrap();
            view.paint_into(&mut pixels, 0, 0, scale as f32);
            assert!(!view.scroll_priority_frame && !view.scroll_presentation_pending());
            assert!(view.geometry_preparation_pending());
            assert_eq!(scrolls.load(std::sync::atomic::Ordering::SeqCst), 1);
            let frame = view.stream_frame.as_ref().unwrap();
            assert_eq!(frame.doc.layout_generation, generation);
            assert_eq!(frame.engine.layout_call_count(), 0);
            assert!(Arc::ptr_eq(&style, &frame.doc.get_node(right).unwrap().style));
            assert_eq!(frame.doc.get_node(right).unwrap().layout.border_rect, old_rect);
            assert_eq!(frame.doc.scroll_y, 20.0);
            assert_eq!(frame.doc.scroll_action_serial.get(&0), Some(&(serial + 1)));
            assert_eq!(frame.doc.pointer_hit((181.0, 40.0), 0), Some(right));
            assert_eq!(pixels.pixel(181 * scale, 20 * scale).unwrap().blue(), 255,
                "old right target must still be the blue painted box while resize is pending");

            wake_rx.recv_timeout(Duration::from_secs(5)).expect("prepared resize did not complete");
            let deadline = Instant::now() + Duration::from_secs(5);
            while view.geometry_preparation_pending() {
                assert!(Instant::now() < deadline);
                view.last_stream_frame_update = Some(Instant::now() - Duration::from_secs(1));
                view.drive_idle_for_test();
                if view.geometry_preparation_pending() { std::thread::sleep(Duration::from_millis(1)); }
            }
            let frame = view.stream_frame.as_ref().unwrap();
            assert_eq!(frame.doc.layout_generation, generation.wrapping_add(1));
            assert_eq!(frame.engine.layout_call_count(), 0);
            assert_eq!(frame.doc.scroll_y, 20.0, "old resize anchors must not undo user wheel input");
            assert_eq!(frame.doc.scroll_action_serial.get(&0), Some(&(serial + 1)));
            assert_eq!(frame.doc.pointer_hit((181.0, 40.0), 0), Some(left));
            assert_eq!(wakes.load(std::sync::atomic::Ordering::SeqCst), 1, "no stale restart/second worker");
            view.paint_into(&mut pixels, 0, 0, scale as f32);
            assert_eq!(pixels.pixel(181 * scale, 20 * scale).unwrap().red(), 255);
            let (mut cold, mut cold_pixels) = settled(400, scale);
            assert!(cold.scroll_to(0.0, 20.0));
            cold.paint_into(&mut cold_pixels, 0, 0, scale as f32);
            assert_eq!(pixels.data(), cold_pixels.data(), "independent cold viewport oracle at DPR={scale}");
        }
    }

    #[test]
    fn browser_view_wheel_does_not_synchronously_flush_dirty_stream_layout() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.stream_frame = Some(EngineFrame::empty(480.0, 320.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(
            base,
            "<!doctype html><body><div style='height:2000px'>Ready</div>",
        );
        assert!(view.update_streamed_frame_before_paint());

        let doc = &mut view.stream_frame.as_mut().unwrap().doc;
        doc.style_dirty = true;
        view.stream_needs_layout = false;

        assert!(view.handle_wheel(0.0, 80.0));
        let doc = &view.stream_frame.as_ref().unwrap().doc;
        assert!(
            doc.style_dirty,
            "wheel scrolling must not run a blocking recascade/layout inline"
        );
        assert!(
            view.stream_needs_layout,
            "dirty work should be scheduled for the browser frame loop"
        );

        assert!(view.drive_idle_for_test());
        let mut target = Pixmap::new(480, 320).unwrap();
        view.paint_into(&mut target, 0, 0, 1.0);
        assert!(
            view.stream_frame.as_ref().unwrap().doc.style_dirty,
            "the scroll presentation must not consume queued style/layout work"
        );
        assert!(!view.scroll_priority_frame);
        assert!(view.drive_idle_for_test());
        assert!(
            !view.stream_frame.as_ref().unwrap().doc.style_dirty,
            "the following frame should process the queued work"
        );
    }

    #[test]
    fn browser_view_scroll_priority_defers_loader_chunks() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        let base = "https://example.test/".to_string();
        view.load_id = 7;
        view.stream_frame = Some(EngineFrame::empty(480.0, 320.0));
        view.stream_frame.as_mut().unwrap().start_streaming(&base);
        view.feed_streaming_chunk(
            &base,
            "<!doctype html><body><div style='height:2000px'>Ready</div>",
        );
        assert!(view.update_streamed_frame_before_paint());
        let before_len = view.streamed_html_len;
        assert!(view.handle_wheel(0.0, 80.0));

        view.tx
            .send(BrowserViewLoadResult::HtmlChunk {
                load_id: 7,
                url: base,
                html: "<p>late</p>".to_string(),
            })
            .unwrap();

        let changed = view.drive_idle_for_test();
        assert!(changed, "scroll-priority idle should request a redraw");
        assert_eq!(
            view.streamed_html_len, before_len,
            "scroll-priority idle must present scroll before ingesting queued HTML"
        );

        // Scroll priority lasts until presentation, not just one idle callback.
        let mut target = Pixmap::new(480, 320).unwrap();
        view.paint_into(&mut target, 0, 0, 1.0);
        assert!(view.drive_idle_for_test());
        assert!(
            view.streamed_html_len > before_len,
            "the idle turn after presenting scroll must resume HTML ingestion"
        );
    }

    #[test]
    fn browser_view_batches_streamed_chunks_into_one_layout_before_paint() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.stream_frame = Some(EngineFrame::empty(480.0, 320.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);

        view.feed_streaming_chunk(
            base,
            "<!doctype html><html><head><style>body{margin:0}p{display:block;height:20px}</style></head><body>",
        );
        view.feed_streaming_chunk(base, "<p>A</p><p>B</p>");

        assert!(view.stream_needs_layout);
        let doc = &view.stream_frame.as_ref().unwrap().doc;
        let paragraph_id = doc.query_selector("p").unwrap();
        assert!(
            doc.node_index.contains_key(&paragraph_id),
            "streamed nodes should be indexed before layout"
        );
        assert_eq!(doc.get_box_by_id(paragraph_id).unwrap().tag, "p");
        assert!(view.update_streamed_frame_before_paint());
        assert!(!view.stream_needs_layout);

        let height_after = view
            .stream_frame
            .as_ref()
            .unwrap()
            .doc
            .root
            .layout
            .margin_rect
            .h;
        assert!(height_after > 0.0);

        assert!(
            !view.update_streamed_frame_before_paint(),
            "no new streamed DOM/style work should mean no surprise second layout"
        );
    }

    #[test]
    fn browser_view_relayout_is_noop_when_streamed_frame_is_clean() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.stream_frame = Some(EngineFrame::empty(480.0, 320.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);

        view.feed_streaming_chunk(
            base,
            "<!doctype html><html><head><style>body{margin:0}p{display:block;height:20px}</style></head><body><p>A</p>",
        );
        assert!(view.update_streamed_frame_before_paint());
        assert!(!view.stream_needs_layout);
        assert!(!view.stream_frame.as_ref().unwrap().doc.style_dirty);

        assert!(
            !view.relayout(),
            "a clean streamed frame should not force a full cascade/layout"
        );
    }

    #[test]
    fn pending_stream_resources_wake_without_forcing_repaint() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.stream_frame = Some(EngineFrame::empty(480.0, 320.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(base, "<!doctype html><body><p>Ready</p>");
        assert!(view.update_streamed_frame_before_paint());
        assert!(!view.stream_needs_layout);

        let (_tx, rx) = std::sync::mpsc::channel();
        view.stream_frame.as_mut().unwrap().doc.pending_stylesheets = Some(rx);

        let (needs_wake, needs_redraw) = view.stream_idle_state();
        assert!(
            needs_wake,
            "pending resources should keep the browser loop alive"
        );
        assert!(
            !needs_redraw,
            "queued resources alone should not discard a valid painted frame"
        );
    }

    #[test]
    fn queued_style_commit_keeps_idle_alive_without_forcing_early_paint() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        view.feed_streaming_chunk("https://example.test/", "<body><p id=ready>Ready</p>");
        view.stream_frame.as_mut().unwrap().finish_loading();
        view.update_streamed_frame_before_paint();
        let frame = view.stream_frame.as_mut().unwrap();
        let slot = frame.doc.document_stylesheets.len();
        frame.doc.document_stylesheets.push(crate::types::DocumentStylesheet::Linked {
            href: "late.css".into(), media: String::new(),
        });
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_author("#ready{color:red}");
        let (tx, rx) = mpsc::channel();
        tx.send(crate::types::PendingStylesheetResult::fragment(
            slot, "https://example.test/late.css".into(), sheet, String::new())).unwrap();
        frame.doc.pending_stylesheets = Some(rx);
        assert!(frame.poll_streamed_stylesheets());
        frame.doc.pending_stylesheets = None;
        assert!(!frame.doc.style_dirty);
        assert!(!frame.needs_render());
        assert_eq!(view.stream_idle_state(), (true, false),
            "queued CSS commit must survive after delivery receiver closes");
        view.last_stream_frame_update = Some(Instant::now() - ANIMATION_FRAME_INTERVAL);
        view.update_streamed_frame_before_paint();
        let frame = view.stream_frame.as_ref().unwrap();
        let ready = frame.doc.get_node(frame.doc.get_element_by_id("ready").unwrap()).unwrap();
        assert_eq!(ready.style.text.color, crate::Color::rgb(255, 0, 0));
        assert!(!frame.has_pending_style_or_resource_commit());
    }

    #[test]
    fn document_only_style_dirtiness_keeps_stream_idle_alive() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        view.feed_streaming_chunk("https://example.test/", "<body><p>Ready</p>");
        view.stream_frame.as_mut().unwrap().finish_loading();
        view.update_streamed_frame_before_paint();
        assert_eq!(view.stream_idle_state(), (false, false));
        view.stream_frame.as_mut().unwrap().doc.style_dirty = true;
        assert_eq!(view.stream_idle_state(), (true, false));
    }

    #[test]
    fn streamed_animation_clock_wakes_without_unconditional_repaint() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.stream_frame = Some(EngineFrame::empty(480.0, 320.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(base, "<!doctype html><body><p>Ready</p>");
        assert!(view.update_streamed_frame_before_paint());
        assert!(!view.stream_needs_layout);

        view.stream_frame
            .as_mut()
            .unwrap()
            .doc
            .needs_animation_frame = true;

        let (needs_wake, needs_redraw) = view.stream_idle_state();
        assert!(
            needs_wake,
            "active animations should keep the browser clock alive"
        );
        assert!(
            !needs_redraw,
            "the animation clock alone should not repaint a clean streamed frame"
        );
    }

    #[test]
    fn streamed_media_clock_wakes_without_pointer_or_unconditional_repaint() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        view.feed_streaming_chunk("https://example.test/", "<video id=clip></video>");
        view.stream_frame.as_mut().unwrap().finish_loading();
        view.update_streamed_frame_before_paint();
        let frame = view.stream_frame.as_mut().unwrap();
        let id = frame.doc.get_element_by_id("clip").unwrap();
        frame.doc.media_paused(id).unwrap();
        // Isolate clock ownership from play/pause selector invalidation.
        frame.doc.media_states.get_mut(&id).unwrap().paused = false;
        frame.doc.needs_animation_frame = false;
        assert!(!frame.has_animations());
        assert!(!frame.needs_render());
        assert_eq!(view.stream_idle_state(), (true, false),
            "media needs its own clock even without CSS animations or pointer events");
        view.stream_frame.as_mut().unwrap().doc.media_states.get_mut(&id).unwrap().paused = true;
        assert_eq!(view.stream_idle_state(), (false, false));
    }

    fn animation_command_entry_fixture(tiled: bool, top: u32, properties: &str, effect: &str) -> BrowserView {
        let mut view = BrowserView::new(240.0, 160.0, PageLoadOptions::default());
        view.renderer = Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
        view.renderer.use_tiles = tiled;
        view.stream_frame = Some(EngineFrame::empty(240.0, 160.0));
        let base = "https://example.test/";
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(base, &format!(
            "<!doctype html><style>@keyframes entry{{{properties}}}body{{margin:0;background:white}}\
             #entry{{position:absolute;left:30px;top:{top}px;width:80px;height:40px;\
             background:red;animation:entry 10s linear;{effect}}}</style>\
             <body><div style='height:2400px'></div><div id=entry></div></body>"));
        view.stream_frame.as_mut().unwrap().finish_loading();
        assert!(view.update_streamed_frame_before_paint());
        assert!(view.stream_layout_committed);
        assert_eq!(view.stream_frame.as_ref().unwrap().doc.active_animations.len(), 1);
        view
    }

    fn dynamic_bitmap_fixture(tiled: bool, effect: &str, overlay: bool) -> (Box<BrowserView>, Vec<u32>, Pixmap) {
        dynamic_bitmap_fixture_with_control(tiled, effect, overlay, "")
    }

    fn dynamic_bitmap_fixture_with_control(tiled: bool, effect: &str, overlay: bool, control: &str)
        -> (Box<BrowserView>, Vec<u32>, Pixmap)
    {
        dynamic_bitmap_fixture_with_control_css(tiled, effect, overlay, control, "")
    }

    fn dynamic_bitmap_fixture_with_control_css(tiled: bool, effect: &str, overlay: bool,
        control: &str, control_css: &str) -> (Box<BrowserView>, Vec<u32>, Pixmap)
    {
        let mut view = Box::new(BrowserView::new(1100.0, 240.0, PageLoadOptions::default()));
        view.renderer = Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
        view.renderer.use_tiles = tiled;
        view.stream_frame = Some(EngineFrame::empty(1100.0, 240.0));
        let base = "https://pixels.test/";
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(base, &format!(
            "<style>body{{margin:0;background:white}}img{{position:absolute;top:30px;width:160px;height:80px;\
             object-fit:fill;border:3px solid black;border-radius:9px;{effect}}}\
             #a{{left:30px}}#b{{left:600px}}{control_css}</style><body><div style='height:1600px'></div>\
             <img id=a width=160 height=80><img id=b width=160 height=80>{}{control}",
            if overlay { "<div style='position:fixed;left:950px;top:180px;width:30px;height:20px;background:lime'></div>" } else { "" }));
        view.stream_frame.as_mut().unwrap().finish_loading();
        assert!(view.update_streamed_frame_before_paint());
        assert!(view.stream_layout_committed);
        // Install decoded resources after parser/style/geometry publication.
        // Do not manufacture a resolved source absent from the authored img.
        let frame = view.stream_frame.as_mut().unwrap();
        let ids: Vec<_> = ["a", "b"].iter().map(|id| frame.doc.get_element_by_id(id).unwrap()).collect();
        for &id in &ids {
            let frames: Vec<_> = [[220, 20, 40, 255], [30, 80, 230, 255], [30, 190, 70, 255]]
                .into_iter().map(|color| crate::html::AnimatedImageFrame {
                    pixels: Arc::new(color.repeat(4)), duration_ms: 1000,
                }).collect();
            let node = frame.doc.find_webcore_mut(id).unwrap();
            node.image_data = Some(frames[0].pixels.clone());
            node.image_width = 2; node.image_height = 2;
            node.image_data_width = 2; node.image_data_height = 2;
            node.animated_image = Some(crate::html::AnimatedImage {
                intrinsic_width: 2, intrinsic_height: 2, width: 2, height: 2,
                frames, source_bytes: None, fully_decoded: true, pending_decode: None, _live: Default::default(),
            });
        }
        let mut pixels = Pixmap::new(1100, 240).unwrap();
        view.paint_into(&mut pixels, 0, 0, 1.0);
        for &id in &ids {
            assert!(view.stream_frame.as_ref().unwrap().doc.find_webcore(id).unwrap().image_data.is_some());
        }
        assert_eq!(view.renderer.dynamic_bitmap_commands_for_test().commands.iter().filter(|command|
            matches!(command, crate::renderer::display_list::PaintCmd::Image { .. })).count(), 2);
        (view, ids, pixels)
    }

    fn advance_dynamic_bitmaps(view: &mut BrowserView, ids: &[u32]) {
        for &id in ids {
            view.stream_frame.as_mut().unwrap().doc.find_webcore_mut(id).unwrap()
                .animated_image_last_tick = Some(Instant::now() - Duration::from_millis(1100));
        }
        view.last_stream_frame_update = Some(Instant::now() - ANIMATION_FRAME_INTERVAL);
    }

    #[test]
    fn mixed_native_bitmap_focus_baseline_matches_cold_raster() {
        for tiled in [false, true] {
            for scale in [1.0, 2.0] {
                let control = "<input id=edit value=a style='position:absolute;left:340px;top:140px;width:180px;height:28px;outline:none'>";
                let (mut view, _, _) = dynamic_bitmap_fixture_with_control(tiled, "", true, control);
                let mut pixels = Pixmap::new((1100.0 * scale) as u32, (240.0 * scale) as u32).unwrap();
                view.paint_into(&mut pixels, 0, 0, scale);
                eprintln!("native cold parity stage=unfocused tiled={tiled} DPR={scale}");
                assert_animation_command_entry_fresh_pixels(&mut view, &pixels, scale);
                let edit = view.active_doc().unwrap().get_element_by_id("edit").unwrap();
                let border = view.active_doc().unwrap().get_node(edit).unwrap().layout.border_rect;
                for kind in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
                    view.handle_mouse_button(kind, border.x + 4.0, border.y + 4.0, 0);
                }
                view.paint_into(&mut pixels, 0, 0, scale);
                assert_eq!(view.active_doc().unwrap().focused_box, edit);
                eprintln!("native cold parity stage=focused tiled={tiled} DPR={scale}");
                assert_animation_command_entry_fresh_pixels(&mut view, &pixels, scale);
            }
        }
    }

    #[test]
    fn mixed_native_bitmap_pixels_skip_root_records_and_match_canonical() {
        for tiled in [false, true] {
            for scale in [1.0, 2.0] {
                for control_case in 0..3 {
                    let control = match control_case {
                        0 => "<input id=edit value=a style='position:absolute;left:340px;top:140px;width:180px;height:28px;outline:none'>",
                        1 => "<input id=edit placeholder=Type style='position:absolute;left:340px;top:140px;width:180px;height:28px;outline:none'>",
                        _ => "<input id=edit value=abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyz style='position:absolute;left:340px;top:140px;width:60px;height:28px;outline:none'>",
                    };
                    let control_css = if control_case == 1 { "input:placeholder-shown{color:red}" } else { "" };
                    let (mut view, ids, _) = dynamic_bitmap_fixture_with_control_css(tiled, "", true, control, control_css);
                    let mut pixels = Pixmap::new((1100.0 * scale) as u32, (240.0 * scale) as u32).unwrap();
                    view.paint_into(&mut pixels, 0, 0, scale);
                    let edit = view.active_doc().unwrap().get_element_by_id("edit").unwrap();
                    let border = view.active_doc().unwrap().get_node(edit).unwrap().layout.border_rect;
                    for kind in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
                        view.handle_mouse_button(kind, border.x + 4.0, border.y + 4.0, 0);
                    }
                    if control_case == 2 {
                        view.handle_key(HtmlEventType::KeyDown, 35, None, false, false, false, false);
                    }
                    if control_case == 1 {
                        assert_eq!(view.active_doc().unwrap().get_node(edit).unwrap().style.text.color,
                            crate::Color::rgb(255, 0, 0));
                    }
                    view.paint_into(&mut pixels, 0, 0, scale);
                    if control_case == 2 {
                        assert!(view.active_doc().unwrap().get_node(edit).unwrap().layout.scroll_left > 0.0,
                            "long-value fixture must exercise horizontal caret reveal");
                    }
                    let stable = |list: crate::renderer::display_list::DisplayList| list.commands.into_iter()
                        .filter(|command| !matches!(command, crate::renderer::display_list::PaintCmd::Image { .. }
                            | crate::renderer::display_list::PaintCmd::FormElement { .. }))
                        .collect::<Vec<_>>();
                    let static_commands = stable(view.renderer.dynamic_bitmap_commands_for_test());
                    for (step, character) in ['c', 'd', 'e'].into_iter().enumerate() {
                        let records = view.renderer.animation_command_work_for_test()[1];
                        assert!(view.handle_key(HtmlEventType::KeyDown, character as u32, Some(character),
                            false, false, false, false));
                        view.visible_input_presentation.as_mut().unwrap().deadline = Instant::now();
                        advance_dynamic_bitmaps(&mut view, &ids);
                        let redraw = if step % 2 == 0 { view.layout_active() }
                            else { view.update_streamed_frame_before_paint() };
                        assert!(redraw);
                        if control_case == 1 && step == 0 {
                            assert_eq!(view.active_doc().unwrap().get_node(edit).unwrap().style.text.color,
                                crate::Color::rgb(0, 0, 0), "placeholder selector must genuinely transition");
                        }
                        assert!(!view.renderer.display_list_dirty_for_test(),
                            "mixed publication must retain commands: tiled={tiled} DPR={scale} control_case={control_case} step={step}");
                        assert!(!view.renderer.paint_only_display_list_dirty_for_test());
                        assert!(!view.native_caret_reveal_pending,
                            "caret metrics must settle before mixed publication: tiled={tiled} DPR={scale} control_case={control_case} step={step}");
                        assert_eq!(static_commands, stable(view.renderer.dynamic_bitmap_commands_for_test()));
                        view.paint_into(&mut pixels, 0, 0, scale);
                        assert_eq!(view.renderer.animation_command_work_for_test()[1], records,
                            "simultaneous input/GIF must record zero root commands: tiled={tiled} DPR={scale} control_case={control_case} step={step}");
                        assert_animation_command_entry_fresh_pixels(&mut view, &pixels, scale);
                    }
                }
            }
        }
    }

    #[test]
    fn mixed_native_bitmap_pixels_unsafe_context_uses_canonical_fallback() {
        for tiled in [false, true] {
            for scale in [1.0, 2.0] {
                for control_effect in ["filter:blur(2px);", "position:fixed;", ""] {
                    let control = format!("<input id=edit value=a style='position:absolute;left:340px;top:140px;width:180px;height:28px;outline:none;{control_effect}'>");
                    let bitmap_effect = if control_effect.is_empty() { "filter:blur(12px);" } else { "" };
                    let (mut view, ids, _) = dynamic_bitmap_fixture_with_control(tiled, bitmap_effect, false, &control);
                    let mut pixels = Pixmap::new((1100.0 * scale) as u32, (240.0 * scale) as u32).unwrap();
                    view.paint_into(&mut pixels, 0, 0, scale);
                    let edit = view.active_doc().unwrap().get_element_by_id("edit").unwrap();
                    let border = view.active_doc().unwrap().get_node(edit).unwrap().layout.border_rect;
                    for kind in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
                        view.handle_mouse_button(kind, border.x + 4.0, border.y + 4.0, 0);
                    }
                    view.paint_into(&mut pixels, 0, 0, scale);
                    let records = view.renderer.animation_command_work_for_test()[1];
                    assert!(view.handle_key(HtmlEventType::KeyDown, 66, Some('b'), false, false, false, false));
                    view.visible_input_presentation.as_mut().unwrap().deadline = Instant::now();
                    advance_dynamic_bitmaps(&mut view, &ids);
                    assert!(view.update_streamed_frame_before_paint());
                    assert!(view.renderer.display_list_dirty_for_test());
                    view.paint_into(&mut pixels, 0, 0, scale);
                    assert!(view.renderer.animation_command_work_for_test()[1] > records);
                    assert_animation_command_entry_fresh_pixels(&mut view, &pixels, scale);
                }
            }
        }
    }

    fn static_bitmap_commands(list: &crate::renderer::display_list::DisplayList) -> Vec<crate::renderer::display_list::PaintCmd> {
        list.commands.iter().filter(|cmd| !matches!(cmd,
            crate::renderer::display_list::PaintCmd::Image { .. })).cloned().collect()
    }

    #[test]
    fn dynamic_bitmap_regions_keep_document_tile_phase_and_skip_full_clears() {
        for scale in [1.0_f32, 1.25, 2.0] {
            for overlay in [false, true] {
                let (mut view, ids, _) = dynamic_bitmap_fixture(true, "opacity:.65;", overlay);
                let mut pixels = Pixmap::new((1100.0 * scale).ceil() as u32, (240.0 * scale).ceil() as u32).unwrap();
                view.paint_into(&mut pixels, 0, 0, scale);
                assert!(view.scroll_to(0.0, 40.0));
                assert!(view.drive_headless_idle());
                view.paint_into(&mut pixels, 0, 0, scale);
                // Start from canonical pixels at the same sampled scroll/scale.
                assert_animation_command_entry_fresh_pixels(&mut view, &pixels, scale);
                let commands = static_bitmap_commands(&view.renderer.dynamic_bitmap_commands_for_test());
                let records = view.renderer.animation_command_work_for_test()[1];
                for turn in 0..2 {
                    let work = view.renderer.bitmap_region_work_for_test();
                    advance_dynamic_bitmaps(&mut view, &ids);
                    let redraw = if turn == 0 { view.update_streamed_frame_before_paint() }
                        else { view.layout_active() };
                    assert!(redraw);
                    assert!(view.renderer.dynamic_bitmap_paint_visible(),
                        "both consumers must preserve the already-clipped bitmap batch");
                    assert!(!view.renderer.display_list_dirty_for_test());
                    view.paint_into(&mut pixels, 0, 0, scale);
                    let after = view.renderer.bitmap_region_work_for_test();
                    assert_eq!(after[0] - work[0], 2, "two bitmap tiles remain regional: DPR={scale}, overlay={overlay}");
                    assert_eq!(after[2], work[2], "bitmap ticks must not clear a full tile");
                    let full = 2 * (512.0 * scale).ceil() as u64 * (512.0 * scale).ceil() as u64;
                    assert!(after[1] > work[1] && after[1] - work[1] < full / 2,
                        "strictly fewer cleared pixels: {} vs {full}", after[1] - work[1]);
                    assert_eq!(view.renderer.animation_command_work_for_test()[1], records,
                        "regional refresh must not introduce root recording");
                    assert_eq!(commands, static_bitmap_commands(&view.renderer.dynamic_bitmap_commands_for_test()));
                }
                assert_animation_command_entry_fresh_pixels(&mut view, &pixels, scale);
            }
        }
    }

    #[test]
    fn dynamic_bitmap_regions_unrelated_damage_cannot_keep_batch_proof() {
        let (mut view, ids, mut pixels) = dynamic_bitmap_fixture(true, "opacity:.65;", false);
        let records = view.renderer.animation_command_work_for_test()[1];
        let work = view.renderer.bitmap_region_work_for_test();
        advance_dynamic_bitmaps(&mut view, &ids);
        assert!(view.update_streamed_frame_before_paint());
        // Even identical bounds from a separate invalidation are not the
        // already-published bitmap batch; never infer eligibility from equality.
        view.renderer.invalidate_paint_rects([crate::types::Rect::new(30.0, 30.0, 166.0, 86.0)]);
        view.paint_into(&mut pixels, 0, 0, 1.0);
        let after = view.renderer.bitmap_region_work_for_test();
        assert_eq!(after[0], work[0], "ordinary paint damage must discard regional eligibility");
        assert!(after[2] > work[2], "fallback must execute canonical full-tile clears");
        assert_eq!(view.renderer.animation_command_work_for_test()[1], records);
        assert_animation_command_entry_fresh_pixels(&mut view, &pixels, 1.0);
    }

    #[test]
    fn dynamic_bitmap_payload_ticks_skip_recording_and_match_fresh_pixels() {
        for tiled in [false, true] {
            for overlay in [false, true] {
                let (mut view, ids, mut pixels) = dynamic_bitmap_fixture(tiled, "opacity:.65;", overlay);
                let commands = static_bitmap_commands(&view.renderer.dynamic_bitmap_commands_for_test());
                let generation = view.active_doc().unwrap().layout_generation;
                let records = view.renderer.animation_command_work_for_test()[1];
                for turn in 0..4 {
                    advance_dynamic_bitmaps(&mut view, &ids);
                    let redraw = if turn % 2 == 0 { view.layout_active() }
                        else { view.update_streamed_frame_before_paint() };
                    assert!(redraw);
                    assert!(!view.renderer.display_list_dirty_for_test());
                    assert!(!view.renderer.paint_only_display_list_dirty_for_test());
                    if tiled {
                        let (dirty, total) = view.renderer.dynamic_bitmap_tile_work_for_test();
                        assert!(dirty > 0 && dirty < total, "local bitmap tiles: {dirty}/{total}");
                    }
                    view.paint_into(&mut pixels, 0, 0, 1.0);
                    assert_eq!(view.renderer.animation_command_work_for_test()[1], records,
                        "four two-slot bitmap ticks must record zero root commands");
                    assert_eq!(view.active_doc().unwrap().layout_generation, generation);
                    assert_eq!(commands, static_bitmap_commands(&view.renderer.dynamic_bitmap_commands_for_test()));
                }
                assert_animation_command_entry_fresh_pixels(&mut view, &pixels, 1.0);
            }
        }
    }

    #[test]
    fn dynamic_bitmap_payload_context_fallback_and_scroll_entry_are_exact() {
        for tiled in [false, true] {
            let (mut view, ids, mut pixels) = dynamic_bitmap_fixture(tiled, "filter:blur(12px);", false);
            let records = view.renderer.animation_command_work_for_test()[1];
            advance_dynamic_bitmaps(&mut view, &ids);
            assert!(view.update_streamed_frame_before_paint());
            assert!(view.renderer.display_list_dirty_for_test(), "unproven filter damage must use canonical replay");
            assert!(!view.renderer.paint_only_display_list_dirty_for_test(), "unproven filter damage must not use an image-box clipped replay");
            view.paint_into(&mut pixels, 0, 0, 1.0);
            assert_eq!(view.renderer.animation_command_work_for_test()[1], records + 1);
            eprintln!("dynamic bitmap parity stage=filter-fallback tiled={tiled}");
            assert_animation_command_entry_fresh_pixels(&mut view, &pixels, 1.0);

            let (mut view, ids, mut pixels) = dynamic_bitmap_fixture(tiled, "", false);
            advance_dynamic_bitmaps(&mut view, &ids);
            assert!(view.scroll_to(0.0, 40.0));
            assert!(view.drive_headless_idle());
            view.paint_into(&mut pixels, 0, 0, 1.0);
            eprintln!("dynamic bitmap parity stage=scroll-priority-arrival tiled={tiled}");
            assert_animation_command_entry_fresh_pixels(&mut view, &pixels, 1.0);
            let work = view.renderer.animation_command_work_for_test();
            assert!(view.update_streamed_frame_before_paint());
            assert!(!view.renderer.display_list_dirty_for_test(), "post-scroll bitmap payload must stay on the fast path");
            view.paint_into(&mut pixels, 0, 0, 1.0);
            let after = view.renderer.animation_command_work_for_test();
            assert_eq!(after[1], work[1], "scroll-edge masks must not force root recording");
            if tiled {
                assert_eq!(after[3] - work[3], 2, "only the two bitmap tiles need canonical rerasterization");
            }
            eprintln!("dynamic bitmap parity stage=post-scroll-frame tiled={tiled}");
            assert_animation_command_entry_fresh_pixels(&mut view, &pixels, 1.0);
            assert!(view.scroll_to(0.0, 500.0));
            assert!(view.drive_headless_idle());
            view.paint_into(&mut pixels, 0, 0, 1.0);
            let work = view.renderer.animation_command_work_for_test();
            advance_dynamic_bitmaps(&mut view, &ids);
            assert!(!view.update_streamed_frame_before_paint());
            assert_eq!(work, view.renderer.animation_command_work_for_test());
            assert!(view.scroll_to(0.0, 0.0));
            assert!(view.drive_headless_idle());
            view.paint_into(&mut pixels, 0, 0, 1.0);
            eprintln!("dynamic bitmap parity stage=offscreen-entry tiled={tiled}");
            assert_animation_command_entry_fresh_pixels(&mut view, &pixels, 1.0);
        }
    }

    #[test]
    fn dynamic_bitmap_payload_guards_reject_atomically_and_offscreen_collapse_is_not_paint() {
        use crate::renderer::CommittedPixelUpdate;
        let (mut view, ids, mut pixels) = dynamic_bitmap_fixture(true, "", false);
        let old = view.stream_frame.as_ref().unwrap().doc.find_webcore(ids[0]).unwrap().image_data.clone().unwrap();
        let update = CommittedPixelUpdate { old: old.clone(), new: Arc::new(vec![20, 30, 40, 255].repeat(4)), width: 2, height: 2 };
        let before = view.renderer.dynamic_bitmap_commands_for_test();
        for mode in 0..8 {
            let mut batch = vec![update.clone()];
            let scale = if mode == 0 { 2.0 } else { 1.0 };
            match mode {
                1 => batch[0].width = 3,
                2 => batch.push(CommittedPixelUpdate { old: Arc::new(vec![0; 16]), ..update.clone() }),
                3 => view.stream_frame.as_mut().unwrap().doc.style_dirty = true,
                4 => view.stream_frame.as_mut().unwrap().doc.hovered_box = ids[0],
                5 => { view.renderer.invalidate_resource_paint_rects(&[crate::types::Rect::new(900.0, 10.0, 20.0, 20.0)]); },
                7 => view.renderer.font_system.db_mut().set_serif_family("dynamic-bitmap-missing-serif"),
                _ => {}
            }
            let frame = view.stream_frame.as_ref().unwrap();
            let width = if mode == 6 { 1000.0 } else { 1100.0 };
            assert!(!view.renderer.patch_dynamic_bitmap_pixels(&frame.doc, &batch, scale, width, 240.0));
            let after = view.renderer.dynamic_bitmap_commands_for_test();
            assert_eq!(before.commands, after.commands);
            assert_eq!(before.fixed_commands, after.fixed_commands);
            view.stream_frame.as_mut().unwrap().doc.style_dirty = false;
            view.stream_frame.as_mut().unwrap().doc.hovered_box = 0;
            if mode == 5 { view.paint_into(&mut pixels, 0, 0, 1.0); }
        }
        view.paint_into(&mut pixels, 0, 0, 1.0);
        let node = view.stream_frame.as_mut().unwrap().doc.find_webcore_mut(ids[1]).unwrap();
        node.image_data = Some(old.clone());
        view.renderer.invalidate_display_list();
        view.paint_into(&mut pixels, 0, 0, 1.0);
        let before = view.renderer.dynamic_bitmap_commands_for_test();
        let frame = view.stream_frame.as_ref().unwrap();
        assert!(!view.renderer.patch_dynamic_bitmap_pixels(&frame.doc, &[update], 1.0, 1100.0, 240.0));
        let after = view.renderer.dynamic_bitmap_commands_for_test();
        assert_eq!(before.commands, after.commands, "shared image aliases stay on fallback");
        assert_eq!(before.fixed_commands, after.fixed_commands);

        let (mut view, ids, mut pixels) = dynamic_bitmap_fixture(false, "", false);
        let node = view.stream_frame.as_mut().unwrap().doc.find_webcore_mut(ids[0]).unwrap();
        node.animated_image.as_mut().unwrap().source_bytes = Some(Arc::new(vec![0]));
        let old = node.image_data.clone().unwrap();
        assert!(view.scroll_to(0.0, 500.0));
        assert!(view.drive_headless_idle());
        view.paint_into(&mut pixels, 0, 0, 1.0);
        let work = view.renderer.animation_command_work_for_test();
        assert!(!view.update_streamed_frame_before_paint());
        let node = view.stream_frame.as_ref().unwrap().doc.find_webcore(ids[0]).unwrap();
        assert!(Arc::ptr_eq(&old, node.image_data.as_ref().unwrap()));
        assert_eq!(node.animated_image.as_ref().unwrap().frames.len(), 1);
        assert!(!node.animated_image.as_ref().unwrap().fully_decoded);
        assert_eq!(work, view.renderer.animation_command_work_for_test(), "offscreen memory collapse does zero paint work");
    }

    fn set_animation_command_entry_time(view: &mut BrowserView, seconds: u64) {
        let frame = view.stream_frame.as_mut().unwrap();
        let now = Instant::now();
        // Freeze a real timeline sample, not synthetic overrides that tick removes.
        for state in frame.doc.active_animations.iter_mut().chain(frame.doc.finished_animations.iter_mut()) {
            state.start_time = now - Duration::from_secs(seconds);
            state.paused_at = Some(now);
            state.animation.play_state_paused = true;
        }
        frame.doc.needs_animation_frame = true;
        view.last_stream_frame_update = Some(now - ANIMATION_FRAME_INTERVAL);
    }

    fn assert_animation_command_entry_fresh_pixels(view: &mut BrowserView, actual: &Pixmap, scale: f32) {
        // Record the identical sampled document without layout or another tick.
        let before = (view.scroll_y(), view.stream_needs_layout, view.scroll_priority_frame,
            view.active_doc().unwrap().layout_generation, view.active_doc().unwrap().cached_scroll_height());
        let mut fresh = Pixmap::new(actual.width(), actual.height()).unwrap();
        view.renderer.invalidate_display_list();
        // A canonical oracle must not reuse the pixels under examination.
        view.renderer.invalidate_raster_tiles_for_test();
        view.paint_into(&mut fresh, 0, 0, scale);
        let mut first = None;
        let mut count = 0usize;
        let mut bounds = (actual.width(), actual.height(), 0u32, 0u32);
        let mut max_error = [0u8; 4];
        for (index, (a, b)) in actual.data().chunks_exact(4).zip(fresh.data().chunks_exact(4)).enumerate() {
            if a == b { continue; }
            let x = index as u32 % actual.width();
            let y = index as u32 / actual.width();
            first.get_or_insert((index, x, y, [a[0], a[1], a[2], a[3]], [b[0], b[1], b[2], b[3]]));
            count += 1;
            bounds = (bounds.0.min(x), bounds.1.min(y), bounds.2.max(x), bounds.3.max(y));
            for channel in 0..4 { max_error[channel] = max_error[channel].max(a[channel].abs_diff(b[channel])); }
        }
        if first.is_some() {
            let commands = view.renderer.dynamic_bitmap_commands_for_test();
            let image_rects: Vec<_> = commands.commands.iter().filter_map(|command| match command {
                crate::renderer::display_list::PaintCmd::Image { rect, .. } => Some(*rect),
                _ => None,
            }).collect();
            let scrollbar_left = actual.width().saturating_sub(
                (view.active_doc().unwrap().root.style.scrollbar_width_px() * scale).ceil() as u32);
            let mut regions = [0usize; 3];
            let mut first_image = None;
            for (index, (a, b)) in actual.data().chunks_exact(4).zip(fresh.data().chunks_exact(4)).enumerate() {
                if a == b { continue; }
                let x = index as u32 % actual.width();
                let y = index as u32 / actual.width();
                let dx = x as f32 / scale + view.active_doc().unwrap().scroll_x;
                let dy = y as f32 / scale + view.scroll_y();
                let image = image_rects.iter().any(|rect|
                    dx >= rect.x && dx < rect.right() && dy >= rect.y && dy < rect.bottom());
                let region = if x >= scrollbar_left { 0 } else if image { 1 } else { 2 };
                regions[region] += 1;
                if image {
                    first_image.get_or_insert((x, y, [a[0], a[1], a[2], a[3]], [b[0], b[1], b[2], b[3]]));
                }
            }
            let filters = commands.commands.iter().filter(|command| matches!(command,
                crate::renderer::display_list::PaintCmd::PushFilter { .. })).count();
            panic!("fresh command parity: first=(pixel_index,x,y,actual,expected) {first:?}; differing={count} bbox={bounds:?} max_rgba={max_error:?}; regions=(scrollbar_strip,image_rect,other) {regions:?} scrollbar_left={scrollbar_left} first_image={first_image:?}; DPR={scale} tiled={} filters={filters} viewport={}x{} pixels={}x{} before=(scroll,needs_layout,scroll_priority,generation,scroll_height) {before:?} after=(scroll,generation,scroll_height) {:?}",
                view.renderer.use_tiles, view.width, view.height, actual.width(), actual.height(),
                (view.scroll_y(), view.active_doc().unwrap().layout_generation, view.active_doc().unwrap().cached_scroll_height()));
        }
    }

    #[test]
    fn animation_command_freshness_hidden_ticks_and_first_scroll_entry() {
        for tiled in [false, true] {
            for top in [600, 2000] {
                for scale in [1.0, 1.25] {
                    let mut view = animation_command_entry_fixture(tiled, top,
                        "from{opacity:0.2;background:red}to{opacity:0.8;background:blue}", "");
                    let mut pixels = Pixmap::new((240.0 * scale) as u32, (160.0 * scale) as u32).unwrap();
                    set_animation_command_entry_time(&mut view, 1);
                    assert!(!view.update_streamed_frame_before_paint());
                    view.paint_into(&mut pixels, 0, 0, scale);
                    let work = view.renderer.animation_command_work_for_test();
                    let generation = view.active_doc().unwrap().layout_generation;
                    for seconds in [3, 5, 7] {
                        set_animation_command_entry_time(&mut view, seconds);
                        let redraw = if seconds == 3 { view.layout_active() }
                            else { view.drive_headless_idle() };
                        assert!(!redraw, "hidden timeline must not request a paint");
                        assert_eq!(view.renderer.animation_command_work_for_test(), work,
                            "hidden ticks must do zero record/replay/tile raster work");
                    }
                    let props = &view.stream_frame.as_ref().unwrap().doc.animation_overrides;
                    assert!(props.values().flatten().any(|(property, value)| property == "opacity" && value != "0.2"));
                    assert_eq!(view.active_doc().unwrap().layout_generation, generation);
                    assert!(view.scroll_to(0.0, top as f32 - 50.0));
                    assert!(view.drive_headless_idle());
                    assert_eq!(view.renderer.animation_command_work_for_test(), work,
                        "scroll priority must not tick or paint before presentation");
                    view.paint_into(&mut pixels, 0, 0, scale);
                    assert_eq!(view.renderer.animation_command_work_for_test()[1], work[1] + 1,
                        "one record refresh for within/outside-band entry");
                    assert_animation_command_entry_fresh_pixels(&mut view, &pixels, scale);
                }
            }
        }
    }

    #[test]
    fn offscreen_background_position_animation_keeps_clock_without_paint_until_scroll_entry() {
        for tiled in [false, true] {
            for top in [300, 2000] {
                for scale in [1.0, 2.0] {
                    let mut view = animation_command_entry_fixture(tiled, top,
                        "from{background-position:100% 0}to{background-position:0% 0}",
                        "background:linear-gradient(to right,#ddd,#eee,#ddd);background-size:200% 100%;border-radius:8px;overflow:hidden;");
                    let mut pixels = Pixmap::new((240.0 * scale) as u32, (160.0 * scale) as u32).unwrap();
                    set_animation_command_entry_time(&mut view, 1);
                    assert!(!view.update_streamed_frame_before_paint());
                    view.paint_into(&mut pixels, 0, 0, scale);
                    let work = view.renderer.animation_command_work_for_test();
                    let generation = view.active_doc().unwrap().layout_generation;
                    let entry = view.active_doc().unwrap().get_element_by_id("entry").unwrap();
                    let initial = pixels.data().to_vec();
                    let mut previous = view.active_doc().unwrap().animation_overrides[&entry].clone();
                    for seconds in [3, 5, 7] {
                        set_animation_command_entry_time(&mut view, seconds);
                        assert!(!view.drive_headless_idle(), "offscreen gradient must not request paint");
                        let doc = view.active_doc().unwrap();
                        assert_ne!(doc.animation_overrides[&entry], previous);
                        previous = doc.animation_overrides[&entry].clone();
                        assert_eq!(doc.layout_generation, generation);
                        assert_eq!(view.renderer.animation_command_work_for_test(), work);
                        assert_eq!(pixels.data(), initial.as_slice());
                    }
                    assert!(view.scroll_to(0.0, top as f32 - 50.0));
                    assert!(view.drive_headless_idle());
                    view.paint_into(&mut pixels, 0, 0, scale);
                    assert_animation_command_entry_fresh_pixels(&mut view, &pixels, scale);
                }
            }
        }
    }

    #[test]
    fn changed_offscreen_owner_does_not_damage_unchanged_visible_animation() {
        for tiled in [false, true] {
            for top in [600, 2000] {
                for scale in [1.0, 1.25] {
                    let mut view = BrowserView::new(240.0, 160.0, PageLoadOptions::default());
                    view.renderer = Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
                    view.renderer.use_tiles = tiled;
                    view.stream_frame = Some(EngineFrame::empty(240.0, 160.0));
                    let base = "https://example.test/";
                    view.stream_frame.as_mut().unwrap().start_streaming(base);
                    view.feed_streaming_chunk(base, &format!(
                        "<!doctype html><style>body{{margin:0;background:white}}\
                         @keyframes entry{{from{{opacity:0.2;background:red}}to{{opacity:0.8;background:blue}}}}\
                         @keyframes steady{{from{{opacity:0.5}}to{{opacity:0.5}}}}\
                         #entry{{position:absolute;left:30px;top:{top}px;width:80px;height:40px;animation:entry 10s linear}}\
                         #steady{{position:absolute;left:20px;top:20px;width:60px;height:30px;background:lime;animation:steady 100s linear both paused}}\
                         </style><body><div style='height:2400px'></div><div id=entry></div><div id=steady></div></body>"));
                    view.stream_frame.as_mut().unwrap().finish_loading();
                    assert!(view.update_streamed_frame_before_paint());
                    set_animation_command_entry_time(&mut view, 1);
                    view.update_streamed_frame_before_paint();
                    let mut pixels = Pixmap::new((240.0 * scale) as u32, (160.0 * scale) as u32).unwrap();
                    view.paint_into(&mut pixels, 0, 0, scale);
                    let frame = view.stream_frame.as_ref().unwrap();
                    let entry = frame.doc.get_element_by_id("entry").unwrap();
                    let steady = frame.doc.get_element_by_id("steady").unwrap();
                    let steady_sample = frame.doc.animation_overrides[&steady].clone();
                    let mut previous_entry = frame.doc.animation_overrides[&entry].clone();
                    let generation = frame.doc.layout_generation;
                    let work = view.renderer.animation_command_work_for_test();
                    let initial_pixels = pixels.data().to_vec();
                    for seconds in [3, 5, 7] {
                        set_animation_command_entry_time(&mut view, seconds);
                        let redraw = if seconds == 3 { view.layout_active() }
                            else { view.drive_headless_idle() };
                        assert!(!redraw, "an unchanged visible owner is not sampled damage");
                        let frame = view.stream_frame.as_ref().unwrap();
                        assert_eq!(frame.doc.animation_overrides[&steady], steady_sample);
                        assert_ne!(frame.doc.animation_overrides[&entry], previous_entry);
                        previous_entry = frame.doc.animation_overrides[&entry].clone();
                        assert_eq!(frame.doc.layout_generation, generation);
                        assert_eq!(view.renderer.animation_command_work_for_test(), work);
                        assert_eq!(pixels.data(), initial_pixels.as_slice());
                    }
                    assert!(view.scroll_to(0.0, top as f32 - 50.0));
                    assert!(view.drive_headless_idle());
                    view.paint_into(&mut pixels, 0, 0, scale);
                    assert_eq!(view.renderer.animation_command_work_for_test()[1], work[1] + 1);
                    assert_animation_command_entry_fresh_pixels(&mut view, &pixels, scale);
                }
            }
        }
    }

    #[test]
    fn animation_command_freshness_hidden_completion_and_removed_transform() {
        for tiled in [false, true] {
            for (properties, effect) in [
                ("from{opacity:0.2}to{opacity:0.8}", ""),
                ("from{background:red}to{background:blue}", "filter:blur(2px);"),
                ("from{opacity:0.2}to{opacity:0.8}", "backdrop-filter:blur(2px);"),
                ("from{transform:translateX(25px)}to{transform:translateX(45px)}", ""),
            ] {
                let mut view = animation_command_entry_fixture(tiled, 600, properties, effect);
                let mut pixels = Pixmap::new(240, 160).unwrap();
                set_animation_command_entry_time(&mut view, 1);
                assert!(!view.update_streamed_frame_before_paint());
                view.paint_into(&mut pixels, 0, 0, 1.0);
                let work = view.renderer.animation_command_work_for_test();
                set_animation_command_entry_time(&mut view, 11);
                assert!(!view.drive_headless_idle());
                assert!(view.stream_frame.as_ref().unwrap().doc.animation_overrides.is_empty(),
                    "fill:none completion must remove the baked sample");
                assert_eq!(view.renderer.animation_command_work_for_test(), work);
                assert!(view.scroll_to(0.0, 550.0));
                assert!(view.drive_headless_idle());
                view.paint_into(&mut pixels, 0, 0, 1.0);
                assert_eq!(view.renderer.animation_command_work_for_test()[1], work[1] + 1);
                assert_animation_command_entry_fresh_pixels(&mut view, &pixels, 1.0);
            }
        }
    }

    #[test]
    fn animation_command_freshness_preserves_stationary_animation_paths() {
        for tiled in [false, true] {
            for transform_only in [false, true] {
                let properties = if transform_only {
                    "from{transform:translateX(5px)}to{transform:translateX(25px)}"
                } else { "from{opacity:0.2}to{opacity:0.8}" };
                let mut view = animation_command_entry_fixture(tiled, 600, properties, "");
                let mut pixels = Pixmap::new(240, 160).unwrap();
                set_animation_command_entry_time(&mut view, 1);
                assert!(!view.update_streamed_frame_before_paint());
                view.paint_into(&mut pixels, 0, 0, 1.0);
                assert!(view.scroll_to(0.0, 550.0));
                assert!(view.drive_headless_idle());
                view.paint_into(&mut pixels, 0, 0, 1.0);
                for seconds in [3, 5] {
                    let work = view.renderer.animation_command_work_for_test();
                    set_animation_command_entry_time(&mut view, seconds);
                    let redraw = if seconds == 3 { view.layout_active() }
                        else { view.update_streamed_frame_before_paint() };
                    assert!(redraw);
                    assert_eq!(view.renderer.paint_only_display_list_dirty_for_test(), !transform_only);
                    view.paint_into(&mut pixels, 0, 0, 1.0);
                    let recordings = view.renderer.animation_command_work_for_test()[1] - work[1];
                    assert_animation_command_entry_fresh_pixels(&mut view, &pixels, 1.0);
                    assert!(recordings <= u64::from(!transform_only),
                        "stationary transforms record zero; opacity records at most once");
                }
                assert_animation_command_entry_fresh_pixels(&mut view, &pixels, 1.0);
                assert!(view.scroll_to(0.0, 0.0));
                assert!(view.drive_headless_idle());
                view.paint_into(&mut pixels, 0, 0, 1.0);
                assert_animation_command_entry_fresh_pixels(&mut view, &pixels, 1.0);
            }
        }
    }

    #[test]
    fn streamed_style_commit_wins_over_same_frame_animation_damage() {
        let mut view = BrowserView::new(240.0, 160.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.stream_frame = Some(EngineFrame::empty(240.0, 160.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(base,
            r#"<!doctype html><body style="margin:0"><svg width="40" height="40"><rect width="40" height="40" fill="red"><animate attributeName="fill" values="red;blue" dur="2s" repeatCount="indefinite"/></rect></svg><div id="changed" style="width:100px;height:40px;background:red"></div></body>"#);
        view.stream_frame.as_mut().unwrap().finish_loading();
        assert!(view.update_streamed_frame_before_paint());
        let mut pixels = Pixmap::new(240, 160).unwrap();
        view.paint_into(&mut pixels, 0, 0, 1.0);
        let frame = view.stream_frame.as_mut().unwrap();
        let id = frame.doc.get_element_by_id("changed").unwrap();
        frame.doc.set_attribute(id, "style", "width:100px;height:40px;background:lime");
        frame.mark_style_dirty();
        fn advance(node: &mut crate::types::WebCore) {
            if node.svg_animation_start_time.is_some() {
                node.svg_animation_start_time = Some(std::time::Instant::now()
                    - std::time::Duration::from_secs(1));
            }
            for child in &mut node.children { advance(child); }
        }
        advance(&mut frame.doc.root);
        assert!(view.update_streamed_frame_before_paint());
        view.paint_into(&mut pixels, 0, 0, 1.0);
        let rect = view.stream_frame.as_ref().unwrap().doc.get_bounding_client_rect(id).unwrap();
        let pixel = pixels.pixel((rect.x + 10.0) as u32, (rect.y + 10.0) as u32).unwrap();
        assert_eq!((pixel.red(), pixel.green(), pixel.blue()), (0, 255, 0));
    }

    #[test]
    fn streamed_svg_animation_repaints_only_its_box() {
        let mut view = BrowserView::new(240.0, 160.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.stream_frame = Some(EngineFrame::empty(240.0, 160.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(
            base,
            r#"<!doctype html><body style="margin:0">
            <svg width="40" height="40"><rect width="40" height="40" fill="red">
            <animate attributeName="fill" values="red;blue" dur="2s" repeatCount="indefinite"/>
            </rect></svg><div style="height:80px;background:green">Static content</div></body>"#,
        );
        view.stream_frame.as_mut().unwrap().finish_loading();
        assert!(view.update_streamed_frame_before_paint());
        let mut target = Pixmap::new(240, 160).unwrap();
        view.paint_into(&mut target, 0, 0, 1.0);
        let before = target.data().to_vec();
        fn advance(node: &mut crate::types::WebCore) {
            if node.svg_animation_start_time.is_some() {
                node.svg_animation_start_time =
                    Some(std::time::Instant::now() - std::time::Duration::from_secs(1));
            }
            for child in &mut node.children {
                advance(child);
            }
        }
        advance(&mut view.stream_frame.as_mut().unwrap().doc.root);
        assert!(view.update_streamed_frame_before_paint());
        assert!(view.renderer.paint_only_display_list_dirty_for_test());
        assert_eq!(view.renderer.dirty_paint_rect_count_for_test(), 1);
        view.paint_into(&mut target, 0, 0, 1.0);
        let center = (20 * 240 + 20) * 4;
        assert_ne!(
            &before[center..center + 4],
            &target.data()[center..center + 4]
        );
        assert_eq!(
            &before[60 * 240 * 4..],
            &target.data()[60 * 240 * 4..],
            "unchanged content below the animated SVG must retain its pixels"
        );
    }

    #[test]
    fn initial_ready_html_backlog_coalesces_without_waiting_for_future_chunks() {
        let mut view = BrowserView::new(120.0, 80.0, PageLoadOptions::default());
        view.feed_streaming_chunk("about:initial-batch", "<body><p>Ready</p>");
        view.loading = true;
        view.html_parse_backlog = true;
        view.initial_stream_batch_started = Some(Instant::now());
        view.deferred_load_result = Some(BrowserViewLoadResult::HtmlChunk {
            load_id: view.load_id, url: "about:initial-batch".into(), html: "<p>Tail</p>".into(),
        });
        assert!(view.defer_queued_html_layout());
        assert_eq!(view.active_doc().unwrap().layout_generation, 0);
        view.html_parse_backlog = false;
        view.deferred_load_result = None;
        assert!(!view.defer_queued_html_layout(), "empty channel must not wait for a future tail");
        view.html_parse_backlog = true;
        assert!(!view.defer_queued_html_layout(), "a backlog flag alone is not a ready payload");
        view.deferred_load_result = Some(BrowserViewLoadResult::HtmlChunk {
            load_id: view.load_id, url: "about:initial-batch".into(), html: "<p>Tail</p>".into(),
        });
        view.initial_stream_batch_started = Some(Instant::now() - STREAM_PROGRESS_INTERVAL);
        assert!(!view.defer_queued_html_layout(), "large streams must still publish bounded progress");
        assert!(view.update_streamed_frame_before_paint());
        assert!(view.stream_layout_committed);
    }

    fn snapshot_cycle_batch_fixture() -> BrowserView {
        let mut view = BrowserView::new(120.0, 80.0, PageLoadOptions::default());
        view.set_background_geometry_preparation(true);
        view.feed_streaming_chunk("about:snapshot-cycle",
            "<style>body{margin:0}.box{display:block;width:30px;height:12px;background:red}.box::before{content:'';display:block;width:6px;height:3px;background:blue}</style><body><div id=first class=box></div>");
        view.loading = true;
        view.initial_stream_batch_started = Some(Instant::now() - STREAM_PROGRESS_INTERVAL);
        view.update_streamed_frame_before_paint();
        assert!(view.stream_frame.as_ref().unwrap().initial_cascade_preparation_pending());
        assert!(view.stream_frame.as_ref().unwrap().initial_cascade_snapshot_started().is_none(),
            "valid worker polling must not acquire a replacement batching fence");
        view.stream_frame.as_mut().unwrap().mark_style_dirty();
        assert!(view.stream_frame.as_ref().unwrap().initial_cascade_snapshot_started().is_some());
        view
    }

    #[test]
    fn replacement_html_batching_old_snapshot_held_chunks_no_intermediate_restart() {
        let base = "about:replacement-html";
        let mut parser = crate::StreamingParser::new(base);
        let mut view = BrowserView::new(120.0, 80.0, PageLoadOptions::default());
        view.set_background_geometry_preparation(true);
        let prefix = "<style>body{margin:0}.box{width:30px;height:12px;background:red}</style><body><div id=first class=box></div>";
        // Establish ready CSS synchronously, as in snapshot_cycle_batch_fixture.
        // Preparsed inline styles otherwise await their separate CSS worker and
        // this first update is not yet eligible to launch cascade preparation.
        view.feed_streaming_chunk(base, prefix);
        let _ = parser.feed_str(prefix);
        view.loading = true;
        view.initial_stream_batch_started = Some(Instant::now() - STREAM_PROGRESS_INTERVAL);
        view.update_streamed_frame_before_paint();
        assert!(view.stream_frame.as_ref().unwrap().initial_cascade_preparation_pending());
        assert!(view.stream_frame.as_ref().unwrap().initial_cascade_snapshot_started().is_none());
        // Age the outstanding snapshot without polling/committing it.
        std::thread::sleep(STREAM_PROGRESS_INTERVAL + Duration::from_millis(1));
        for id in ["second", "third", "fourth"] {
            let html = format!("<div id={id} class=box></div>");
            view.tx.send(BrowserViewLoadResult::ParsedChunk {
                load_id: view.load_id, url: base.into(), source_bytes: html.len(), mutations: parser.feed_str(&html),
            }).unwrap();
        }
        let expired = IdlePollBudget { deadline: Instant::now() - Duration::from_secs(1),
            work_started: std::cell::Cell::new(true) };
        assert!(view.poll_with_budget(&expired));
        let old_snapshot = view.stream_frame.as_ref().unwrap().initial_cascade_snapshot_started().unwrap();
        let retired_at = view.initial_stream_batch_started.unwrap();
        assert!(retired_at.saturating_duration_since(old_snapshot) >= STREAM_PROGRESS_INTERVAL);
        assert!(view.defer_queued_html_layout_at(retired_at));
        assert!(view.poll_with_budget(&expired));
        assert_eq!(view.initial_stream_batch_started, Some(retired_at), "later chunks must not renew deadline");
        assert_eq!(view.stream_frame.as_ref().unwrap().initial_cascade_snapshot_started(), Some(old_snapshot),
            "no replacement snapshot between known-ready budget chunks");
        assert!(view.defer_queued_html_layout_at(retired_at));
        assert!(view.document().unwrap().get_element_by_id("fourth").is_none());
        assert!(view.poll_with_budget(&expired));
        assert!(!view.defer_queued_html_layout_at(retired_at), "empty ready queue must launch immediately");
        assert!(view.loading, "paused transport is not EOF");
        let deadline = Instant::now() + Duration::from_secs(5);
        while view.stream_frame.as_ref().unwrap().initial_cascade_snapshot_started() == Some(old_snapshot) {
            assert!(Instant::now() < deadline);
            view.update_streamed_frame_before_paint();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(view.document().unwrap().get_element_by_id("fourth").is_some());
    }

    #[test]
    fn replacement_html_batching_empty_eof_input_deadline_and_valid_poll_fences() {
        let mut view = snapshot_cycle_batch_fixture();
        let retired_at = Instant::now();
        view.initial_stream_batch_started = Some(retired_at);
        view.html_parse_backlog = true;
        assert!(!view.defer_queued_html_layout_at(retired_at), "empty channel cannot wait for future input");
        view.deferred_load_result = Some(BrowserViewLoadResult::ParsedChunk {
            load_id: view.load_id, url: "about:snapshot-cycle".into(), source_bytes: 1, mutations: Vec::new(),
        });
        assert!(view.defer_queued_html_layout_at(retired_at));
        assert!(!view.defer_queued_html_layout_at(retired_at + STREAM_PROGRESS_INTERVAL));
        view.interaction_layout_pending = true;
        assert!(!view.defer_queued_html_layout_at(retired_at));
        view.interaction_layout_pending = false;
        view.deferred_load_result = Some(BrowserViewLoadResult::ParsedComplete {
            load_id: view.load_id, url: "about:snapshot-cycle".into(), source_bytes: 0, mutations: Vec::new(),
        });
        assert!(!view.defer_queued_html_layout_at(retired_at), "held EOF must bypass replacement fence");
        view.deferred_load_result = Some(BrowserViewLoadResult::ParsedChunk {
            load_id: view.load_id.wrapping_add(1), url: "about:stale".into(), source_bytes: 1, mutations: Vec::new(),
        });
        assert!(!view.defer_queued_html_layout_at(retired_at));

        let mut valid = BrowserView::new(120.0, 80.0, PageLoadOptions::default());
        valid.set_background_geometry_preparation(true);
        valid.feed_streaming_chunk("about:valid-replacement", "<body><div>Valid prefix</div>");
        valid.update_streamed_frame_before_paint();
        let original = valid.initial_stream_batch_started;
        assert!(valid.stream_frame.as_ref().unwrap().initial_cascade_snapshot_started().is_none());
        valid.poll();
        assert_eq!(valid.initial_stream_batch_started, original, "poll without retirement cannot acquire renewed batching");
        assert!(!valid.defer_queued_html_layout(), "valid job remains immediately pollable on an empty queue");
    }

    #[test]
    fn replacement_html_batching_eof_styles_geometry_pixels_dpr_1_2() {
        fn exact_tree(a: &crate::types::WebCore, b: &crate::types::WebCore) {
            assert_eq!((&a.tag, &a.text, a.style.as_ref()), (&b.tag, &b.text, b.style.as_ref()));
            assert_eq!([a.layout.content_rect, a.layout.padding_rect, a.layout.border_rect, a.layout.margin_rect],
                [b.layout.content_rect, b.layout.padding_rect, b.layout.border_rect, b.layout.margin_rect]);
            assert_eq!(a.children.len(), b.children.len());
            for (a, b) in a.children.iter().zip(&b.children) { exact_tree(a, b); }
        }
        let base = "about:replacement-pixels";
        let prefix = "<style>body{margin:0}.box{display:block;width:30px;height:12px;background:red}.box::before{content:'';display:block;width:6px;height:3px;background:blue}</style><body><div id=first class=box></div>";
        let tail = "<div id=tail class=box style='background:green'></div></body>";
        for scale in [1.0, 2.0] {
            let mut parser = crate::StreamingParser::new(base);
            let mut view = BrowserView::new(120.0, 80.0, PageLoadOptions::default());
            view.set_background_geometry_preparation(true);
            view.tx.send(BrowserViewLoadResult::ParsedChunk { load_id: view.load_id, url: base.into(),
                source_bytes: prefix.len(), mutations: parser.feed_str(prefix) }).unwrap();
            view.poll();
            view.stream_frame.as_mut().unwrap().set_device_pixel_ratio(scale);
            view.update_streamed_frame_before_paint();
            view.tx.send(BrowserViewLoadResult::ParsedChunk { load_id: view.load_id, url: base.into(),
                source_bytes: tail.len(), mutations: parser.feed_str(tail) }).unwrap();
            view.tx.send(BrowserViewLoadResult::ParsedComplete { load_id: view.load_id, url: base.into(),
                source_bytes: 0, mutations: parser.finish() }).unwrap();
            let expired = IdlePollBudget { deadline: Instant::now() - Duration::from_secs(1),
                work_started: std::cell::Cell::new(true) };
            view.poll_with_budget(&expired);
            assert!(!view.defer_queued_html_layout(), "held EOF must not start replacement batching");
            view.poll();
            let deadline = Instant::now() + Duration::from_secs(5);
            while view.stream_content_uncommitted() {
                assert!(Instant::now() < deadline);
                view.update_streamed_frame_before_paint();
                std::thread::sleep(Duration::from_millis(1));
            }
            let mut canonical = BrowserView::new(120.0, 80.0, PageLoadOptions::default());
            canonical.feed_streaming_chunk(base, &format!("{prefix}{tail}"));
            canonical.stream_frame.as_mut().unwrap().set_device_pixel_ratio(scale);
            canonical.stream_frame.as_mut().unwrap().finish_loading();
            canonical.update_streamed_frame_before_paint();
            exact_tree(&view.document().unwrap().root, &canonical.document().unwrap().root);
            let mut actual = Pixmap::new((120.0 * scale) as u32, (80.0 * scale) as u32).unwrap();
            let mut expected = Pixmap::new(actual.width(), actual.height()).unwrap();
            view.paint_into(&mut actual, 0, 0, scale);
            canonical.paint_into(&mut expected, 0, 0, scale);
            assert!(actual.data() == expected.data(), "DPR={scale} firstdiff={:?}",
                actual.data().iter().zip(expected.data()).position(|(a, b)| a != b));
        }
    }

    #[test]
    fn snapshot_cycle_batching_renews_after_retirement_and_preserves_budget() {
        let mut view = snapshot_cycle_batch_fixture();
        let started = view.stream_frame.as_ref().unwrap().initial_cascade_snapshot_started().unwrap();
        for id in ["second", "third", "fourth"] {
            view.tx.send(BrowserViewLoadResult::HtmlChunk {
                load_id: view.load_id, url: "about:snapshot-cycle".into(),
                html: format!("<div id={id} class=box></div>"),
            }).unwrap();
        }
        let expired = IdlePollBudget {
            deadline: Instant::now() - Duration::from_secs(1),
            work_started: std::cell::Cell::new(true),
        };
        for id in ["second", "third"] {
            assert!(view.poll_with_budget(&expired));
            assert!(view.document().unwrap().get_element_by_id(id).is_some());
            assert!(view.defer_queued_html_layout_at(started));
            assert_eq!(view.stream_frame.as_ref().unwrap().initial_cascade_snapshot_started(), Some(started));
            assert!(!view.stream_layout_committed);
        }
        assert!(view.document().unwrap().get_element_by_id("fourth").is_none());
        assert!(view.poll_with_budget(&expired));
        assert!(view.document().unwrap().get_element_by_id("fourth").is_some());
        assert!(!view.defer_queued_html_layout_at(started), "drained queue launches without waiting for EOF");
        assert!(view.loading, "transport remains open");
        let deadline = Instant::now() + Duration::from_secs(5);
        while view.stream_frame.as_ref().unwrap().initial_cascade_snapshot_started() == Some(started) {
            assert!(Instant::now() < deadline, "retirement cleanup must allow the combined replacement");
            view.update_streamed_frame_before_paint();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(view.stream_frame.as_ref().unwrap().initial_cascade_preparation_pending());
        assert!(view.document().unwrap().get_element_by_id("fourth").is_some());
    }

    #[test]
    fn snapshot_cycle_batching_deadline_input_and_current_payload_fences() {
        let mut view = snapshot_cycle_batch_fixture();
        let started = view.stream_frame.as_ref().unwrap().initial_cascade_snapshot_started().unwrap();
        view.html_parse_backlog = true;
        assert!(!view.defer_queued_html_layout_at(started), "backlog alone is not a received packet");
        view.deferred_load_result = Some(BrowserViewLoadResult::HtmlChunk {
            load_id: view.load_id, url: "about:snapshot-cycle".into(), html: "<div></div>".into(),
        });
        assert!(view.defer_queued_html_layout_at(started));
        assert!(!view.defer_queued_html_layout_at(started + STREAM_PROGRESS_INTERVAL),
            "continuous ready backlog cannot postpone bounded progress indefinitely");
        view.interaction_layout_pending = true;
        assert!(!view.defer_queued_html_layout_at(started));
        view.interaction_layout_pending = false;
        view.deferred_load_result = Some(BrowserViewLoadResult::HtmlChunk {
            load_id: view.load_id.wrapping_add(1), url: "about:stale".into(), html: "<div></div>".into(),
        });
        assert!(!view.defer_queued_html_layout_at(started), "stale navigation payload cannot delay first paint");
    }

    #[test]
    fn snapshot_cycle_batching_eof_canonical_geometry_and_pixels_dpr_1_2() {
        fn assert_tree(a: &crate::types::WebCore, b: &crate::types::WebCore) {
            assert_eq!(a.tag, b.tag);
            assert_eq!(a.text, b.text);
            assert_eq!(a.style, b.style);
            assert_eq!(a.layout.content_rect, b.layout.content_rect);
            assert_eq!(a.layout.border_rect, b.layout.border_rect);
            assert_eq!(a.children.len(), b.children.len(), "generated topology");
            for (a, b) in a.children.iter().zip(&b.children) { assert_tree(a, b); }
        }
        for scale in [1.0, 2.0] {
            let mut view = snapshot_cycle_batch_fixture();
            view.stream_frame.as_mut().unwrap().set_device_pixel_ratio(scale);
            view.deferred_load_result = Some(BrowserViewLoadResult::HtmlChunk {
                load_id: view.load_id, url: "about:snapshot-cycle".into(),
                html: "<div id=tail class=box style='background:green'></div></body>".into(),
            });
            view.html_parse_backlog = true;
            assert!(view.poll());
            view.stream_frame.as_mut().unwrap().finish_loading();
            view.loading = false;
            let deadline = Instant::now() + Duration::from_secs(5);
            while view.stream_content_uncommitted() {
                assert!(Instant::now() < deadline, "cancelled worker must release the replacement launch");
                view.update_streamed_frame_before_paint();
                std::thread::sleep(Duration::from_millis(1));
            }
            let mut canonical = BrowserView::new(120.0, 80.0, PageLoadOptions::default());
            canonical.feed_streaming_chunk("about:snapshot-cycle",
                "<style>body{margin:0}.box{display:block;width:30px;height:12px;background:red}.box::before{content:'';display:block;width:6px;height:3px;background:blue}</style><body><div id=first class=box></div><div id=tail class=box style='background:green'></div></body>");
            canonical.stream_frame.as_mut().unwrap().set_device_pixel_ratio(scale);
            canonical.stream_frame.as_mut().unwrap().finish_loading();
            canonical.update_streamed_frame_before_paint();
            assert_tree(&view.document().unwrap().root, &canonical.document().unwrap().root);
            let mut actual = Pixmap::new((120.0 * scale) as u32, (80.0 * scale) as u32).unwrap();
            let mut expected = Pixmap::new(actual.width(), actual.height()).unwrap();
            view.paint_into(&mut actual, 0, 0, scale);
            canonical.paint_into(&mut expected, 0, 0, scale);
            assert_eq!(actual.data(), expected.data(), "DPR={scale}");
        }
    }

    #[test]
    fn poll_budget_preserves_deferred_html_chunks() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        for html in ["<!doctype html><body><p id=first>First</p>", "<p id=second>Second</p>"] {
            view.tx.send(BrowserViewLoadResult::HtmlChunk {
                load_id: view.load_id, url: "https://example.test/".into(), html: html.into(),
            }).unwrap();
        }
        let expired = IdlePollBudget {
            deadline: Instant::now() - Duration::from_secs(1),
            work_started: std::cell::Cell::new(true),
        };
        assert!(view.poll_with_budget(&expired));
        assert!(view.html_parse_backlog);
        assert!(view.document().unwrap().get_element_by_id("first").is_some());
        assert!(view.document().unwrap().get_element_by_id("second").is_none());
        assert!(view.poll());
        assert!(view.document().unwrap().get_element_by_id("second").is_some());
        assert!(!view.html_parse_backlog);
    }

    #[test]
    fn ready_html_postprocessing_poll_flushes_budget_stale_payload_and_eof() {
        let base = "about:ready-html";
        let mut view = BrowserView::new(320.0, 200.0, PageLoadOptions::default());
        view.load_id = 42;
        let mut parser = crate::StreamingParser::new(base);
        let prefix = "<!doctype html><body><svg id=icon width=20 height=20><g>";
        let tail = "<rect width='10' height='10'/></g></svg><p id=tail>Tail</p>";
        view.tx.send(BrowserViewLoadResult::ParsedChunk {
            load_id: 41, url: base.into(), source_bytes: 999,
            mutations: vec![crate::DomMutation::TitleChanged { title: "Stale".into() }],
        }).unwrap();
        view.tx.send(BrowserViewLoadResult::ParsedChunk {
            load_id: 42, url: base.into(), source_bytes: prefix.len(), mutations: parser.feed_str(prefix),
        }).unwrap();
        view.tx.send(BrowserViewLoadResult::ParsedChunk {
            load_id: 42, url: base.into(), source_bytes: tail.len(), mutations: parser.feed_str(tail),
        }).unwrap();
        let budget = IdlePollBudget { deadline: Instant::now() - Duration::from_millis(1),
            work_started: std::cell::Cell::new(false) };
        assert!(view.poll_with_budget(&budget));
        assert_eq!(view.streamed_html_len, prefix.len());
        assert!(view.html_parse_backlog);
        assert!(view.deferred_load_result.is_some());
        let doc = view.active_doc().unwrap();
        let icon = doc.get_element_by_id("icon").unwrap();
        assert!(doc.get_node(icon).unwrap().svg_document.is_some(), "budget return must finalize SVG");
        assert!(doc.get_element_by_id("tail").is_none());
        assert_ne!(doc.title, "Stale");
        drop(doc);
        view.tx.send(BrowserViewLoadResult::ParsedComplete {
            load_id: 42, url: base.into(), source_bytes: 0, mutations: parser.finish(),
        }).unwrap();
        let budget = IdlePollBudget { deadline: Instant::now() + Duration::from_secs(5),
            work_started: std::cell::Cell::new(false) };
        assert!(view.poll_with_budget(&budget));
        assert_eq!(view.streamed_html_len, prefix.len() + tail.len());
        assert!(!view.loading && !view.html_parse_backlog);
        let doc = view.active_doc().unwrap();
        let icon = doc.get_element_by_id("icon").unwrap();
        assert_eq!(doc.get_node(icon).unwrap().svg_document.as_deref().unwrap()
            .root.children[0].children.len(), 1);
        assert!(doc.get_element_by_id("tail").is_some());
    }

    #[test]
    fn browser_view_poll_coalesces_ready_html_chunks() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        let base = "https://example.test/".to_string();
        view.load_id = 42;

        for idx in 0..12 {
            let html = if idx == 0 {
                "<!doctype html><body><p>0</p>".to_string()
            } else {
                format!("<p>{idx}</p>")
            };
            view.tx
                .send(BrowserViewLoadResult::HtmlChunk {
                    load_id: 42,
                    url: base.clone(),
                    html,
                })
                .unwrap();
        }

        let first_len = "<!doctype html><body><p>0</p>".len();
        let total_len = first_len
            + (1..12)
                .map(|idx| format!("<p>{idx}</p>").len())
                .sum::<usize>();

        let mut polls = 0;
        while view.streamed_html_len < total_len && polls < 12 {
            assert!(view.poll());
            assert!(view.stream_needs_layout);
            polls += 1;
        }
        assert_eq!(
            view.streamed_html_len, total_len,
            "ready chunks should reach layout within bounded parser turns"
        );
        assert!(view.update_streamed_frame_before_paint());
        assert!(!view.stream_needs_layout);
    }

    #[test]
    fn queued_html_defers_repeat_layout_but_not_first_paint_or_interaction() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        view.html_parse_backlog = true;
        assert!(!view.defer_queued_html_layout());
        view.stream_layout_committed = true;
        view.last_stream_frame_update = Some(Instant::now());
        assert!(view.defer_queued_html_layout());
        view.interaction_layout_pending = true;
        assert!(!view.defer_queued_html_layout());
        view.interaction_layout_pending = false;
        view.html_parse_backlog = false;
        assert!(!view.defer_queued_html_layout());
    }

    #[test]
    fn prepared_first_frame_is_presented_before_admitting_html_tail() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.navigation_paint_started = Some(Instant::now());
        view.feed_streaming_chunk(base, "<body><p id=first>First</p>");
        assert!(view.update_streamed_frame_before_paint());
        let generation = view.active_doc().unwrap().layout_generation;
        let mut parser = crate::StreamingParser::new(base);
        let _ = parser.feed_str("<body><p id=first>First</p>");
        let mutations = parser.feed_str("<p id=tail>Tail</p>");
        view.deferred_load_result = Some(BrowserViewLoadResult::ParsedChunk {
            load_id: view.load_id, url: base.into(), source_bytes: 32, mutations,
        });
        assert!(view.first_stream_paint_pending());
        let wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = wakes.clone();
        view.set_wake_callback(move || { counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed); });
        for _ in 0..4 {
            view.last_stream_frame_update = Some(Instant::now());
            view.poll();
        }
        assert_eq!(wakes.load(std::sync::atomic::Ordering::Relaxed), 0,
            "waiting for presentation must not continuously self-wake");
        assert!(view.deferred_load_result.is_some());
        assert!(view.active_doc().unwrap().get_element_by_id("tail").is_none());
        assert_eq!(view.active_doc().unwrap().layout_generation, generation);
        let mut target = Pixmap::new(480, 320).unwrap();
        view.paint_into(&mut target, 0, 0, 1.0);
        assert!(!view.first_stream_paint_pending());
        view.poll();
        assert!(view.active_doc().unwrap().get_element_by_id("tail").is_some());
        assert!(wakes.load(std::sync::atomic::Ordering::Relaxed) > 0,
            "runnable HTML must still wake after presentation");
    }

    fn first_author_sheet_view(media: &[&str]) -> (
        BrowserView, std::sync::mpsc::Sender<crate::types::PendingStylesheetResult>,
    ) {
        let mut view = BrowserView::new(320.0, 200.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.stream_frame = Some(EngineFrame::empty(320.0, 200.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(base, "<body><p id=first>First</p><p id=second>Second</p></body>");
        view.navigation_paint_started = Some(Instant::now());
        let frame = view.stream_frame.as_mut().unwrap();
        for (slot, media) in media.iter().enumerate() {
            frame.doc.document_stylesheets.push(crate::types::DocumentStylesheet::Linked {
                href: format!("sheet-{slot}.css"), media: (*media).into(),
            });
        }
        let (tx, rx) = std::sync::mpsc::channel();
        frame.doc.pending_stylesheets = Some(rx);
        (view, tx)
    }

    fn send_first_paint_sheet(tx: &std::sync::mpsc::Sender<crate::types::PendingStylesheetResult>) {
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_author(
            "body{margin:0}p{display:block;margin:0;height:40px;background:red;color:red}");
        tx.send(crate::types::PendingStylesheetResult::fragment(
            0, "https://example.test/sheet-0.css".into(), sheet, String::new(),
        )).unwrap();
    }

    fn assert_first_paint_sheet_geometry(view: &BrowserView) {
        let doc = view.document().unwrap();
        let first = doc.get_node(doc.get_element_by_id("first").unwrap()).unwrap();
        let second = doc.get_node(doc.get_element_by_id("second").unwrap()).unwrap();
        assert_eq!(first.style.box_.display, crate::types::Display::Block);
        assert_eq!(first.style.text.color, crate::Color::rgb(255, 0, 0));
        assert_eq!(first.style.background.background_color, crate::Color::rgb(255, 0, 0));
        assert_eq!(first.layout.content_rect.h, 40.0);
        assert_eq!(second.layout.content_rect.h, 40.0);
        assert_eq!(first.layout.content_rect.y, 0.0);
        assert_eq!(second.layout.content_rect.y, 40.0);
        assert!(second.layout.border_rect.y >= first.layout.border_rect.y + first.layout.border_rect.h);
    }

    #[test]
    fn first_body_waits_for_applicable_author_sheet_without_content_paint() {
        let (mut view, _tx) = first_author_sheet_view(&[""]);
        assert!(view.stream_paint_ready);
        assert!(!view.update_streamed_frame_before_paint());
        assert!(!view.layout_active());
        assert!(!view.stream_layout_committed);
        assert_eq!(view.document().unwrap().layout_generation, 0);
        let input_state = {
            let doc = view.document().unwrap();
            (doc.hovered_box, doc.focused_box, doc.active_box)
        };
        assert!(!view.handle_mouse_move(20.0, 20.0));
        assert_eq!(view.pointer_position, (20.0, 20.0));
        assert_eq!(view.cursor_at(20.0, 20.0), CSSCursor::Auto);
        assert!(!view.handle_mouse_button(HtmlEventType::MouseDown, 20.0, 20.0, 0));
        assert!(!view.handle_mouse_button(HtmlEventType::MouseUp, 20.0, 20.0, 0));
        assert!(!view.handle_mouse_button(HtmlEventType::Click, 20.0, 20.0, 0));
        assert!(!view.handle_key(HtmlEventType::KeyDown, 9, None, false, false, false, false));
        assert!(!view.handle_key(HtmlEventType::KeyDown, 66, Some('b'), false, false, false, false));
        assert!(!view.handle_wheel(0.0, 80.0));
        assert!(!view.scroll_presentation_pending());
        assert!(!view.handle_mouse_leave());
        assert_eq!(view.pointer_position, (-1.0, -1.0));
        let doc = view.document().unwrap();
        assert_eq!((doc.hovered_box, doc.focused_box, doc.active_box), input_state);
        assert_eq!(doc.layout_generation, 0);
        assert_eq!(doc.scroll_y, 0.0);
        drop(doc);
        let mut target = Pixmap::new(320, 200).unwrap();
        view.paint_into(&mut target, 0, 0, 1.0);
        assert!(view.navigation_paint_started.is_some(), "placeholder must not record content paint");
        assert_eq!(view.document().unwrap().layout_generation, 0);
        assert!(!view.stream_layout_committed);
        assert!(view.stream_frame.as_ref().unwrap().doc.pending_stylesheets.is_some());
    }

    #[test]
    fn head_only_layout_and_wheel_do_not_admit_unstyled_first_body() {
        let mut view = BrowserView::new(320.0, 200.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.navigation_paint_started = Some(Instant::now());
        view.feed_streaming_chunk(base,
            "<html style='background:white'><head><meta name=test content=head>");
        view.update_streamed_frame_before_paint();
        assert!(!view.stream_paint_ready);
        assert!(!view.stream_layout_committed);
        let head_generation = view.document().unwrap().layout_generation;
        assert!(head_generation > 0, "fixture must have already laid out the head canvas");
        view.feed_streaming_chunk(base,
            "</head><body><p id=first>First</p><p id=second>Second</p><div style='height:1200px'></div></body>");
        assert!(view.stream_paint_ready);
        let frame = view.stream_frame.as_mut().unwrap();
        frame.doc.document_stylesheets.push(crate::types::DocumentStylesheet::Linked {
            href: "sheet-0.css".into(), media: String::new(),
        });
        let (tx, rx) = std::sync::mpsc::channel();
        frame.doc.pending_stylesheets = Some(rx);
        assert!(!view.handle_wheel(0.0, 80.0));
        assert!(!view.scroll_presentation_pending());
        assert!(!view.update_streamed_frame_before_paint());
        view.paint_into(&mut Pixmap::new(320, 200).unwrap(), 0, 0, 1.0);
        assert_eq!(view.document().unwrap().layout_generation, head_generation);
        assert_eq!(view.document().unwrap().scroll_y, 0.0);
        assert!(!view.stream_layout_committed, "head geometry is not a first-body commit");
        assert!(view.navigation_paint_started.is_some());
        send_first_paint_sheet(&tx);
        assert!(view.update_streamed_frame_before_paint());
        assert!(view.document().unwrap().layout_generation > head_generation);
        assert!(view.stream_layout_committed);
        assert_first_paint_sheet_geometry(&view);
        view.paint_into(&mut Pixmap::new(320, 200).unwrap(), 0, 0, 1.0);
        assert!(view.navigation_paint_started.is_none());
        assert!(view.handle_wheel(0.0, 80.0), "wheel becomes available after first-body commit");
    }

    #[test]
    fn resize_layout_active_commits_first_styled_body_without_later_resource() {
        let (mut view, tx) = first_author_sheet_view(&["", ""]);
        assert!(!view.update_streamed_frame_before_paint());
        let generation = view.document().unwrap().layout_generation;
        send_first_paint_sheet(&tx);
        view.last_stream_frame_update = None;
        view.resize(400.0, 300.0);
        assert!(view.stream_layout_committed, "resize's layout_active must record the body commit");
        assert!(view.last_stream_frame_update.is_some());
        assert!(view.document().unwrap().layout_generation > generation);
        assert_first_paint_sheet_geometry(&view);
        let doc = view.document().unwrap();
        let first = doc.get_node(doc.get_element_by_id("first").unwrap()).unwrap();
        assert_eq!(first.layout.content_rect.w, 400.0);
        assert!(doc.pending_stylesheets.is_some());
        assert!(!doc.loaded_stylesheet_slots.contains_key(&1));
        let generation = doc.layout_generation;
        drop(doc);
        let mut target = Pixmap::new(400, 300).unwrap();
        view.paint_into(&mut target, 0, 0, 1.0);
        assert!(view.navigation_paint_started.is_none());
        assert_eq!(target.pixel(350, 20).unwrap().red(), 255);
        assert_eq!(target.pixel(350, 20).unwrap().green(), 0);
        assert_eq!(view.document().unwrap().layout_generation, generation);
        assert!(view.stream_frame.as_ref().unwrap().doc.pending_stylesheets.is_some());
        view.paint_into(&mut target, 0, 0, 1.0);
        assert_eq!(view.document().unwrap().layout_generation, generation,
            "first content paint must not require another resource-driven layout");
    }

    #[test]
    fn first_applicable_sheet_allows_styled_paint_while_second_sheet_pending() {
        let (mut view, tx) = first_author_sheet_view(&["", ""]);
        assert!(!view.update_streamed_frame_before_paint());
        send_first_paint_sheet(&tx);
        assert!(view.update_streamed_frame_before_paint());
        assert!(view.stream_layout_committed);
        assert_first_paint_sheet_geometry(&view);
        let frame = view.stream_frame.as_ref().unwrap();
        assert!(frame.doc.loaded_stylesheet_slots.contains_key(&0));
        assert!(!frame.doc.loaded_stylesheet_slots.contains_key(&1));
        assert!(frame.doc.pending_stylesheets.is_some());
        let generation = frame.doc.layout_generation;
        assert!(generation > 0);
        let mut target = Pixmap::new(320, 200).unwrap();
        view.paint_into(&mut target, 0, 0, 1.0);
        assert!(view.navigation_paint_started.is_none());
        assert_eq!(target.pixel(200, 20).unwrap().red(), 255);
        assert_eq!(target.pixel(200, 20).unwrap().green(), 0);
        assert_eq!(target.pixel(200, 60).unwrap().red(), 255);
        assert_eq!(target.pixel(200, 60).unwrap().green(), 0);
        assert_eq!(view.document().unwrap().layout_generation, generation);
        assert!(view.stream_frame.as_ref().unwrap().doc.pending_stylesheets.is_some());
    }

    #[test]
    fn no_author_or_inactive_author_sheet_allows_immediate_ua_paragraph_layout() {
        for media in [vec![], vec!["(min-width:1000px)"]] {
            let (mut view, _tx) = first_author_sheet_view(&media);
            assert!(view.update_streamed_frame_before_paint());
            assert!(view.stream_layout_committed);
            let doc = view.document().unwrap();
            assert!(doc.layout_generation > 0);
            let first = doc.get_node(doc.get_element_by_id("first").unwrap()).unwrap();
            let second = doc.get_node(doc.get_element_by_id("second").unwrap()).unwrap();
            assert_eq!(first.style.box_.display, crate::types::Display::Block);
            assert_eq!(second.style.box_.display, crate::types::Display::Block);
            assert!(first.layout.content_rect.h > 0.0);
            assert!(second.layout.border_rect.y >= first.layout.border_rect.y + first.layout.border_rect.h);
            drop(doc);
            view.paint_into(&mut Pixmap::new(320, 200).unwrap(), 0, 0, 1.0);
            assert!(view.navigation_paint_started.is_none());
        }
    }

    #[test]
    fn later_author_sheet_does_not_gate_an_already_committed_body() {
        let (mut view, tx) = first_author_sheet_view(&[]);
        assert!(view.update_streamed_frame_before_paint());
        view.paint_into(&mut Pixmap::new(320, 200).unwrap(), 0, 0, 1.0);
        let generation = view.document().unwrap().layout_generation;
        let frame = view.stream_frame.as_mut().unwrap();
        frame.doc.document_stylesheets.push(crate::types::DocumentStylesheet::Linked {
            href: "sheet-0.css".into(), media: String::new(),
        });
        frame.mark_style_dirty();
        view.stream_needs_layout = true;
        assert!(view.layout_active(), "later pending CSS must not re-arm the first-body gate");
        assert!(view.document().unwrap().layout_generation > generation);
        let doc = view.document().unwrap();
        assert_eq!(doc.get_node(doc.get_element_by_id("first").unwrap()).unwrap().style.box_.display,
            crate::types::Display::Block);
        drop(doc);
        assert!(view.stream_frame.as_ref().unwrap().doc.pending_stylesheets.is_some());
        assert!(view.stream_layout_committed);
        send_first_paint_sheet(&tx);
        view.stream_frame.as_mut().unwrap().mark_layout_dirty();
        view.stream_needs_layout = true;
        assert!(view.layout_active());
        assert_first_paint_sheet_geometry(&view);
        view.paint_into(&mut Pixmap::new(320, 200).unwrap(), 0, 0, 1.0);
        assert!(view.navigation_paint_started.is_none());
    }

    #[test]
    fn first_stream_paint_fence_releases_for_input_and_unpainted_views() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        view.navigation_paint_started = Some(Instant::now());
        view.stream_paint_ready = true;
        view.stream_layout_committed = true;
        view.last_stream_frame_update = Some(Instant::now());
        assert!(view.first_stream_paint_pending());
        view.interaction_layout_pending = true;
        assert!(!view.first_stream_paint_pending());
        view.interaction_layout_pending = false;
        view.last_stream_frame_update = Some(Instant::now() - STREAM_PROGRESS_INTERVAL);
        assert!(!view.first_stream_paint_pending());
    }

    #[test]
    fn queued_html_releases_progressive_layout_before_backlog_finishes() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.feed_streaming_chunk(base, "<body><p id=first>First</p>");
        assert!(view.update_streamed_frame_before_paint());
        view.feed_streaming_chunk(base, "<p id=next>Next</p>");
        view.html_parse_backlog = true;
        assert!(view.defer_queued_html_layout());
        view.last_stream_frame_update = Some(Instant::now() - STREAM_PROGRESS_INTERVAL);
        assert!(!view.defer_queued_html_layout());
        assert!(view.update_streamed_frame_before_paint());
        assert!(view.html_parse_backlog, "progress must not pretend parsing has finished");
        let doc = view.document().unwrap();
        let node = doc.get_node(doc.get_element_by_id("next").unwrap()).unwrap();
        assert!(node.layout.border_rect.h > 0.0);
        drop(doc);
        assert!(view.defer_queued_html_layout(), "new progress restarts coalescing");
    }

    #[test]
    fn staggered_html_coalesces_after_queue_drains_without_delaying_eof_or_input() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.loading = true;
        view.feed_streaming_chunk(base, "<body><p id=first>First</p>");
        assert!(!view.defer_queued_html_layout(), "first content must not wait");
        assert!(view.update_streamed_frame_before_paint());
        let generation = view.active_doc().unwrap().layout_generation;
        view.feed_streaming_chunk(base, "<p id=next>Next</p>");
        assert!(!view.html_parse_backlog, "fixture models a drained arrival queue");
        assert!(view.defer_queued_html_layout());
        view.update_idle_frame();
        assert_eq!(view.active_doc().unwrap().layout_generation, generation);
        view.interaction_layout_pending = true;
        assert!(!view.defer_queued_html_layout(), "input bypasses HTML coalescing");
        view.interaction_layout_pending = false;
        view.last_stream_frame_update = Some(Instant::now() - STREAM_PROGRESS_INTERVAL);
        assert!(!view.defer_queued_html_layout(), "progress remains bounded");
        assert!(view.update_streamed_frame_before_paint());
        assert!(view.active_doc().unwrap().layout_generation > generation);
        view.feed_streaming_chunk(base, "<p id=last>Last</p>");
        assert!(view.defer_queued_html_layout());
        view.loading = false;
        assert!(!view.defer_queued_html_layout(), "EOF flushes without a timer wait");
        assert!(view.update_streamed_frame_before_paint());
        let doc = view.active_doc().unwrap();
        assert!(doc.get_node(doc.get_element_by_id("last").unwrap()).unwrap()
            .layout.border_rect.h > 0.0);
    }

    #[test]
    fn browser_view_feeds_delta_chunks_without_chopping_tag_boundaries() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        let base = "https://example.test/";

        view.feed_streaming_chunk(base, "<html><body><svg viewB");
        view.feed_streaming_chunk(
            base,
            r#"ox="0 0 24 24"><path d="M0 0h24v24H0z"/></svg><main><article>Post</article></main>"#,
        );

        let html = crate::html::serialize_html(&view.stream_frame.as_ref().unwrap().doc);
        assert!(
            html.contains("<article>Post</article>"),
            "delta chunks must advance the streamed body: {html}"
        );
        assert_eq!(
            html.matches("ox=&quot;0 0 24 24&quot;&gt;").count(),
            0,
            "split attributes must remain inside the tag, not leak as text: {html}"
        );
    }

    #[test]
    fn streamed_frame_inherits_browser_wake_callback() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        view.set_wake_callback(|| {});

        view.feed_streaming_chunk("https://example.test/", "<html><body>ready");

        assert!(
            view.stream_frame
                .as_ref()
                .is_some_and(|frame| frame.has_resource_wake()),
            "resource workers must wake the browser view instead of waiting for timer/input polling"
        );
    }

    #[test]
    fn streamed_picture_resolves_without_final_tree_pass() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        let base = "https://example.test/articles/";
        view.stream_frame = Some(EngineFrame::empty(480.0, 320.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);

        view.feed_streaming_chunk(
            base,
            r#"<html><body><picture><source media="(min-width: 1px)" srcset="https://cdn.example.test/wide.webp 1x"><img id="hero" src="fallback.jpg"></picture>"#,
        );

        let doc = view.document().unwrap();
        let hero_id = doc.get_element_by_id("hero").unwrap();
        let hero = doc.get_box_by_id(hero_id).unwrap();
        assert_eq!(hero.resolved_src, "https://cdn.example.test/wide.webp");
    }

    #[test]
    fn browser_view_mouse_move_recascades_ancestor_hover_dropdowns() {
        fn find<'a>(node: &'a WebCore, id: &str) -> Option<&'a WebCore> {
            if node.attributes.get("id").map(String::as_str) == Some(id) {
                return Some(node);
            }
            node.children.iter().find_map(|child| find(child, id))
        }

        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        let doc = view.renderer.load_html(
            r#"<style>
               body { margin: 0 }
               ul, li { margin: 0; padding: 0 }
               li { display: block; width: 180px; height: 40px }
               a { display: block; width: 180px; height: 40px }
               .panel { display: block; position: absolute; width: 200px; max-height: 0; overflow: hidden }
               .panel p { height: 60px; margin: 0 }
               li:hover .panel { max-height: 80px }
               </style>
               <ul><li id="item"><a id="trigger">Products</a><div id="panel" class="panel"><p>Firefox</p></div></li></ul>"#,
            480.0,
        );
        view.doc = Some(crate::browser::BrowserDocument::new(doc));

        let trigger_id = view
            .document()
            .unwrap()
            .get_element_by_id("trigger")
            .expect("trigger");
        let trigger_rect = view
            .document()
            .unwrap()
            .get_bounding_client_rect(trigger_id)
            .expect("trigger rect");
        assert!(
            find(&view.document().unwrap().root, "panel")
                .unwrap()
                .layout
                .border_rect
                .h
                < 1.0
        );

        assert!(
            view.handle_mouse_move(trigger_rect.x + 8.0, trigger_rect.y + 8.0),
            "moving over a child of an ancestor-hover trigger must request style work"
        );
        view.relayout();

        assert!(
            find(&view.document().unwrap().root, "panel")
                .unwrap()
                .layout
                .border_rect
                .h
                > 50.0,
            "real BrowserView mouse movement must open li:hover descendant panels"
        );
    }

    #[test]
    fn browser_view_mouse_move_prepares_hover_transition_frame_before_redraw() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        let doc = view.renderer.load_html(
            r#"<style>
               body { margin: 0 }
               #outline {
                 display: block;
                 width: 120px;
                 height: 40px;
                 background-color: transparent;
                 color: #7c6af7;
                 transition: background-color 250ms linear, color 250ms linear;
               }
               #outline:hover {
                 background-color: #7c6af7;
                 color: white;
               }
               </style>
               <div id="outline">Outline</div>"#,
            480.0,
        );
        view.doc = Some(crate::browser::BrowserDocument::new(doc));
        let generation = view.document().unwrap().layout_generation;

        assert!(
            view.handle_mouse_move(10.0, 10.0),
            "hovering a transitioning element must request redraw"
        );
        assert!(view.interaction_layout_pending);
        assert_eq!(
            view.document().unwrap().layout_generation,
            generation,
            "hover event handlers should queue, not synchronously execute, layout"
        );
        let mut pixels = Pixmap::new(480, 320).unwrap();
        view.paint_into(&mut pixels, 0, 0, 1.0);
        assert!(!view.interaction_layout_pending);

        let doc = view.document().unwrap();
        let id = doc.get_element_by_id("outline").expect("outline");
        assert!(
            !doc.hover_changed,
            "BrowserView should consume hover style work at the requested paint boundary"
        );
        let states = doc
            .transition_states
            .get(&id)
            .expect("hover transition states");
        assert!(
            states
                .iter()
                .any(|state| state.property == "background-color"
                    && state.to_value == "rgba(124,106,247,1.0000)"),
            "background transition should target hovered purple"
        );
        assert!(
            states
                .iter()
                .any(|state| state.property == "color"
                    && state.to_value == "rgba(255,255,255,1.0000)"),
            "text color transition should target hovered white"
        );
        let first_frame = doc
            .animation_overrides
            .get(&id)
            .expect("first transition frame");
        assert!(
            first_frame
                .iter()
                .any(|(prop, value)| prop == "color" && value == "rgba(124,106,247,1.0000)"),
            "first requested redraw should paint the transition start, not stale hover/fallback text"
        );
    }

    #[test]
    fn hovered_destination_resolves_nested_link_and_clears_on_leave() {
        let mut view = BrowserView::new(480.0, 200.0, PageLoadOptions::default());
        let base = "https://example.test/folder/page";
        view.stream_frame = Some(EngineFrame::empty(480.0, 200.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(base, "<style>body{margin:0}a{display:block;width:200px;height:40px}</style><a href='../destination#section'><span id=label>Destination</span></a>");
        view.stream_paint_ready = true;
        view.stream_needs_layout = true;
        view.update_streamed_frame_before_paint();
        let point = {
            let doc = view.document().unwrap();
            let rect = doc.get_node(doc.get_element_by_id("label").unwrap()).unwrap().layout.border_rect;
            (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0)
        };
        view.handle_mouse_move(point.0, point.1);
        assert_eq!(view.hovered_link_url().as_deref(), Some("https://example.test/destination#section"));
        view.handle_mouse_leave();
        assert_eq!(view.hovered_link_url(), None);
    }

    #[test]
    fn streamed_inline_links_reset_hover_paint_after_coalesced_pointer_moves() {
        use crate::Color;
        let mut view = BrowserView::new(480.0, 200.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.stream_frame = Some(EngineFrame::empty(480.0, 200.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(base, r#"<html><head><style>
            body{margin:0}nav{padding:20px;background:linear-gradient(white,#ddd);font:16px/24px sans-serif}
            a{color:#777;padding:2px 12px;border-radius:4px}a:hover{color:white;background:#346}
            </style></head><body><nav><a id=about>About</a> <a id=links>Links</a></nav></body></html>"#);
        view.stream_paint_ready = true;
        view.stream_needs_layout = true;
        view.update_streamed_frame_before_paint();
        let positions: Vec<_> = ["about", "links"].iter().map(|name| {
            let doc = view.document().unwrap();
            let rect = doc.get_node(doc.get_element_by_id(name).unwrap()).unwrap().layout.border_rect;
            (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0, rect.x + rect.w / 2.0, rect.y + 2.0)
        }).collect();
        let mut pixels = Pixmap::new(480, 200).unwrap();
        view.paint_into(&mut pixels, 0, 0, 1.0);
        for selected in [0usize, 1, 0, 1, 0] {
            for index in [selected, 1 - selected, selected] {
                view.handle_mouse_move(positions[index].0, positions[index].1);
            }
            view.update_streamed_frame_before_paint();
            view.paint_into(&mut pixels, 0, 0, 1.0);
            let doc = view.document().unwrap();
            for (index, name) in ["about", "links"].iter().enumerate() {
                let node = doc.get_node(doc.get_element_by_id(name).unwrap()).unwrap();
                assert_eq!(node.style.text.color, if index == selected { Color::WHITE } else { Color::rgb(119,119,119) });
                let sample = pixels.pixel(positions[index].2 as u32, positions[index].3 as u32).unwrap();
                if index == selected {
                    assert_eq!((sample.red(), sample.green(), sample.blue()), (51,68,102));
                } else {
                    assert!(sample.red() > 200 && sample.green() > 200 && sample.blue() > 200,
                        "selected={selected}, unhovered {name} kept dark paint: {sample:?}, positions={positions:?}");
                }
            }
        }
    }

    #[test]
    fn streamed_browser_view_mouse_move_dirties_renderer_after_hover_transition_layout() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        let base = "https://example.test/";
        view.stream_frame = Some(EngineFrame::empty(480.0, 320.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(
            base,
            r#"<html><head><style>
               body { margin: 0 }
               #outline {
                 display: block;
                 width: 120px;
                 height: 40px;
                 background-color: transparent;
                 color: #7c6af7;
                 transition: background-color 250ms linear, color 250ms linear;
               }
               #outline:hover {
                 background-color: #7c6af7;
                 color: white;
               }
               </style></head><body><div id="outline">Outline</div>"#,
        );
        view.stream_paint_ready = true;
        view.stream_needs_layout = true;
        assert!(view.update_streamed_frame_before_paint());

        let mut target = Pixmap::new(480, 320).unwrap();
        view.paint_into(&mut target, 0, 0, 1.0);
        assert!(
            !view.renderer.display_list_dirty_for_test(),
            "initial paint should consume the display-list dirty flag"
        );

        assert!(
            view.handle_mouse_move(10.0, 10.0),
            "hovering a streamed transitioning element must request redraw"
        );
        assert!(
            view.stream_needs_layout,
            "streamed hover should queue style/layout work for the browser frame loop"
        );
        assert!(
            view.update_streamed_frame_before_paint(),
            "the browser frame loop should consume queued hover style work"
        );

        let doc = view.document().unwrap();
        let id = doc.get_element_by_id("outline").expect("outline");
        assert!(
            doc.transition_states.contains_key(&id),
            "streamed hover should create transition states during the next frame update"
        );
        assert!(
            view.renderer.display_list_dirty_for_test(),
            "streamed hover layout must dirty the renderer so the requested redraw cannot reuse stale paint"
        );
    }

    #[test]
    fn streamed_picture_source_dimensions_override_fallback_image_hint() {
        let mut view = BrowserView::new(800.0, 320.0, PageLoadOptions::default());
        let base = "https://example.test/articles/";
        view.stream_frame = Some(EngineFrame::empty(800.0, 320.0));
        view.stream_frame.as_mut().unwrap().start_streaming(base);

        view.feed_streaming_chunk(
            base,
            r#"<html><body><picture><source media="(min-width: 500px)" srcset="wide.svg" width="84" height="29"><img id="badge" src="small.svg" width="25" height="25"></picture>"#,
        );

        let doc = view.document().unwrap();
        let badge_id = doc.get_element_by_id("badge").unwrap();
        let badge = doc.get_box_by_id(badge_id).unwrap();
        assert_eq!(badge.resolved_src, "https://example.test/articles/wide.svg");
        let dimensions = badge.selected_source_dimensions.as_deref().unwrap();
        assert_eq!(dimensions.width, Some(crate::types::CssLength::Px(84.0)));
        assert_eq!(dimensions.height, Some(crate::types::CssLength::Px(29.0)));
    }

    #[test]
    fn first_streamed_chunk_can_correct_redirected_base_url() {
        let mut view = BrowserView::new(480.0, 320.0, PageLoadOptions::default());
        view.stream_frame = Some(EngineFrame::empty(480.0, 320.0));
        view.stream_frame
            .as_mut()
            .unwrap()
            .start_streaming("https://example.test/requested/");

        view.feed_streaming_chunk(
            "https://cdn.example.test/final/",
            r#"<html><body><img id="hero" src="image.png">"#,
        );

        assert!(!view.take_document_navigation());

        let doc = view.document().unwrap();
        assert_eq!(doc.base_url, "https://cdn.example.test/final/");
        let hero_id = doc.get_element_by_id("hero").unwrap();
        let hero = doc.get_box_by_id(hero_id).unwrap();
        assert_eq!(
            hero.resolved_src,
            "https://cdn.example.test/final/image.png"
        );
    }

    #[test]
    fn browser_navigation_resolves_targets_against_document_base() {
        let base = "https://www.bbc.co.uk/news/";
        let view_url = "https://www.bbc.co.uk/";

        assert_eq!(
            resolve_browser_target("/sport", base, view_url),
            "https://www.bbc.co.uk/sport"
        );
        assert_eq!(
            resolve_browser_target("articles/c123", base, view_url),
            "https://www.bbc.co.uk/news/articles/c123"
        );
        assert_eq!(
            resolve_browser_target("//static.files.bbci.co.uk/account", base, view_url),
            "https://static.files.bbci.co.uk/account"
        );
        assert_eq!(
            resolve_browser_target("", base, view_url),
            "https://www.bbc.co.uk/news/"
        );
    }

    #[test]
    fn browser_navigation_preserves_php_query_links_in_same_directory() {
        let base = "http://localhost/genie/";
        let view_url = "http://localhost/genie/";

        assert_eq!(
            resolve_browser_target("index.php?page=individuals", base, view_url),
            "http://localhost/genie/index.php?page=individuals"
        );
        assert_eq!(
            resolve_browser_target("?page=individuals", base, view_url),
            "http://localhost/genie/?page=individuals"
        );
    }

    #[test]
    fn browser_navigation_falls_back_to_view_url_without_document_base() {
        assert_eq!(
            resolve_browser_target("next", "", "https://example.test/dir/page.html"),
            "https://example.test/dir/next"
        );
    }
}

#[cfg(test)]
mod saved_page_frame_survey {
    use super::*;

    fn median(mut times: Vec<u128>) -> (u128, u128) {
        times.sort();
        (times[times.len() / 2], times[times.len() - 1])
    }

    /// Idle, scroll and resize frame costs on a served saved page, as the browser
    /// drives them: the input call itself, then `poll`, then paint. With
    /// `pause`, the phases repeat after `animation: none` on that selector.
    fn survey_page(page: &str, pause: Option<&str>) {
        let (width, height) = (1280.0, 800.0);
        let mut view = BrowserView::new(width, height, PageLoadOptions::default());
        assert!(view.load_until_ready(format!("http://localhost/websites/{page}"), Duration::from_secs(30)));
        // The embedding browser takes each navigation as it records history.
        view.take_document_navigation();
        let mut target = Pixmap::new(width as u32, height as u32).unwrap();
        let frame = |view: &mut BrowserView, target: &mut Pixmap| {
            let started = Instant::now();
            view.poll();
            let polled = started.elapsed().as_micros();
            view.paint_into(target, 0, 0, 1.0);
            (polled, started.elapsed().as_micros() - polled)
        };
        for _ in 0..150 {
            frame(&mut view, &mut target);
            std::thread::sleep(Duration::from_millis(16));
        }
        let phases = [("idle", 0), ("scroll", 1), ("resize", 2)];
        let paused = [("paused idle", 0), ("paused scroll", 1), ("paused resize", 2)];
        for (index, (label, action)) in phases.iter().chain(pause.map_or(&[][..], |_| &paused[..])).enumerate() {
            if index == 3 && let Some(selector) = pause {
                let mut doc = view.document_mut().unwrap();
                let node = doc.query_selector(selector).unwrap();
                doc.set_style_property(node, "animation", "none");
                drop(doc);
                for _ in 0..30 {
                    frame(&mut view, &mut target);
                    std::thread::sleep(Duration::from_millis(16));
                }
            }
            let (mut inputs, mut polls, mut paints) = (Vec::new(), Vec::new(), Vec::new());
            let filters_before = crate::renderer::display_list_replay::completed_filter_work();
            for step in 0..60 {
                std::thread::sleep(Duration::from_millis(16));
                let started = Instant::now();
                match action {
                    1 => { view.scroll_by(0.0, if step < 30 { 40.0 } else { -40.0 }); }
                    2 => {
                        view.resize(width - (step % 2) as f32 * 40.0, height);
                        // A window's surface follows its size.
                        target = Pixmap::new(view.width as u32, height as u32).unwrap();
                    }
                    _ => {}
                }
                inputs.push(started.elapsed().as_micros());
                let (poll, paint) = frame(&mut view, &mut target);
                polls.push(poll);
                paints.push(paint);
            }
            let (input, input_max) = median(inputs);
            let (poll, poll_max) = median(polls);
            let (paint, paint_max) = median(paints);
            let filters = crate::renderer::display_list_replay::completed_filter_work();
            println!("{page} {label}: input median {input} us (max {input_max}), poll median {poll} us (max {poll_max}), \
                paint median {paint} us (max {paint_max}); filter runs {}, filter cache hits {}",
                filters[0] - filters_before[0], filters[1] - filters_before[1]);
            if *action == 0 {
                println!("{page} {label} reuse: {}", view.page_reuse_diagnostic(1.0));
            }
            if *action == 2 {
                // Why resizes leave the cheap lanes, outside the timed frames.
                crate::profile::enable();
                for step in 0..4 {
                    let previous = (view.width, height);
                    let current = (width - (step % 2) as f32 * 40.0, height);
                    if let Some(frame) = view.stream_frame.as_ref() {
                        println!("{page} {label} before {current:?}: owner refusal {:?}",
                            frame.resize_owner_styles_refusal(frame.has_geometry_preparation()));
                        fn dirty_paths(node: &crate::types::WebCore, path: &mut Vec<String>, out: &mut Vec<String>) {
                            path.push(format!("{}.{}[{:?}{}]", node.tag,
                                node.attributes.get("class").map_or(String::new(), |c| c.chars().take(24).collect()),
                                node.used_display(), if node.has_dirty_layout_descendant { " d" } else { "" }));
                            if node.layout.layout_dirty && out.len() < 3 {
                                out.push(path[path.len().saturating_sub(7)..].join(" > "));
                            }
                            for child in &node.children { dirty_paths(child, path, out); }
                            path.pop();
                        }
                        let mut paths = Vec::new();
                        dirty_paths(&frame.doc.root, &mut Vec::new(), &mut paths);
                        println!("{page} {label} layout-dirty paths: {paths:#?}");
                    }
                    view.resize(current.0, current.1);
                    if let Some(doc) = view.document() {
                        println!("{page} {label} {previous:?}->{current:?}: style_dirty {}, flipped rules {:?}, variable refusal {:?}",
                            doc.style_dirty, doc.stylesheet.flipped_media_rules(previous, current).map(|rules| rules.len()),
                            crate::css::media_flip_variables_refusal(&doc, previous, current));
                        // The share `variable_flip_is_local` weighs, on a copy.
                        let mut probe = crate::Document::clone(&doc);
                        let marking = crate::css::cascade_incremental::mark_media_flip_subjects(&mut probe, previous, current);
                        let (mut dirty, mut elements) = (0usize, 0usize);
                        crate::Document::walk_all(&probe.root, &mut |node| if node.is_element() {
                            elements += 1;
                            dirty += usize::from(node.cascade_dirty);
                        });
                        println!("{page} {label} {previous:?}->{current:?}: flip marking {marking:?}, restyles {dirty} of {elements} elements");
                    }
                    target = Pixmap::new(view.width as u32, height as u32).unwrap();
                    frame(&mut view, &mut target);
                }
                let mut reasons = std::collections::BTreeMap::<String, usize>::new();
                for rejection in crate::profile::snapshot().rejections {
                    *reasons.entry(format!("{}: {}", rejection.stage, rejection.reason)).or_default() += 1;
                }
                crate::profile::disable();
                println!("{page} {label} rejections: {reasons:?}");
                view.resize(width, height);
                target = Pixmap::new(width as u32, height as u32).unwrap();
                frame(&mut view, &mut target);
            }
        }
    }

    #[test]
    #[ignore = "requires http://localhost/websites/webex.html; diagnostic"]
    fn webex_idle_scroll_resize_frames() {
        survey_page("webex.html", Some(".cmp-cx-hero__logo-track"));
    }

    #[test]
    #[ignore = "requires http://localhost/websites/yahoofinance.html; diagnostic"]
    fn yahoo_idle_scroll_resize_frames() {
        survey_page("yahoofinance.html", None);
    }

    #[test]
    #[ignore = "requires http://localhost/websites/apnews.htm; diagnostic"]
    fn apnews_idle_scroll_resize_frames() {
        survey_page("apnews.htm", None);
    }

    /// Resizes a page for 20 seconds so a sampler can attribute the resize work.
    #[test]
    #[ignore = "requires http://localhost/websites/webex.html; diagnostic"]
    fn webex_resize_sampling_target() {
        resize_sampling_target("webex.html");
    }

    #[test]
    #[ignore = "requires http://localhost/websites/apnews.htm; diagnostic"]
    fn apnews_resize_sampling_target() {
        resize_sampling_target("apnews.htm");
    }

    #[test]
    #[ignore = "requires http://localhost/websites/yahoofinance.html; diagnostic"]
    fn yahoo_resize_sampling_target() {
        resize_sampling_target("yahoofinance.html");
    }

    fn resize_sampling_target(page: &str) {
        let (width, height) = (1280.0, 800.0);
        let mut view = BrowserView::new(width, height, PageLoadOptions::default());
        assert!(view.load_until_ready(format!("http://localhost/websites/{page}"), Duration::from_secs(30)));
        view.take_document_navigation();
        let mut target = Pixmap::new(width as u32, height as u32).unwrap();
        for _ in 0..150 {
            view.poll();
            view.paint_into(&mut target, 0, 0, 1.0);
            std::thread::sleep(Duration::from_millis(16));
        }
        println!("resizing");
        let started = Instant::now();
        let mut step = 0;
        while started.elapsed() < Duration::from_secs(20) {
            view.resize(width - (step % 2) as f32 * 40.0, height);
            target = Pixmap::new(view.width as u32, height as u32).unwrap();
            view.poll();
            view.paint_into(&mut target, 0, 0, 1.0);
            step += 1;
        }
        println!("resized {step} times");
    }
}
