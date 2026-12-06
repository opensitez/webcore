//! Hover tooltip: browser-chrome overlay for an element's advisory text,
//! shown after the pointer rests, separate from page layout and hit testing.
use crate::{Document, Renderer};
use tiny_skia::{Pixmap, PixmapPaint, Transform};

/// How long the pointer rests on an element before its tooltip appears.
pub(super) const TOOLTIP_DELAY: std::time::Duration = std::time::Duration::from_millis(600);
const MAX_WIDTH: f32 = 360.0;

pub(super) struct Tooltip {
    pub(super) text: String,
    /// Window position (logical px) the tooltip hangs from: below the pointer.
    origin: (f32, f32),
    dark: bool,
    document: Document,
    renderer: Renderer,
    pixels: Option<Pixmap>,
}

impl Tooltip {
    pub(super) fn new(text: String, pointer: (f32, f32), dark: bool) -> Self {
        let (background, ink, border) = if dark {
            ("#2b2f33", "#eef1f3", "#5a6168")
        } else { ("#fdfdf6", "#202428", "#b9bcbf") };
        let html = format!(r#"<style>*{{box-sizing:border-box}}html,body{{margin:0;background:transparent}}
div{{display:inline-block;max-width:{MAX_WIDTH}px;padding:3px 6px;border:1px solid {border};border-radius:3px;background:{background};color:{ink};font:12px sans-serif;white-space:pre-wrap;overflow-wrap:break-word}}</style><div id=tooltip>{}</div>"#, super::app::escape_html(&text));
        let mut document = crate::parse_html(&html);
        let mut renderer = Renderer::new_streaming_fonts();
        renderer.layout_engine().viewport_h = 400.0;
        renderer.layout_engine().layout(&mut document, MAX_WIDTH);
        Self { text, origin: (pointer.0, pointer.1 + 20.0), dark, document, renderer, pixels: None }
    }

    pub(super) fn matches(&self, text: &str, dark: bool) -> bool {
        self.text == text && self.dark == dark
    }

    fn size(&self) -> (f32, f32) {
        self.document.get_element_by_id("tooltip")
            .and_then(|id| self.document.find_webcore(id))
            .map_or((MAX_WIDTH, 20.0), |node| (node.layout.border_rect.w.min(MAX_WIDTH), node.layout.border_rect.h))
    }

    pub(super) fn paint(&mut self, target: &mut Pixmap, scale: f32) {
        let (width, height) = self.size();
        let dimensions = ((width * scale).ceil().max(1.0) as u32, (height * scale).ceil().max(1.0) as u32);
        if self.pixels.as_ref().is_none_or(|p| (p.width(), p.height()) != dimensions) {
            self.pixels = Pixmap::new(dimensions.0, dimensions.1);
            if let Some(pixels) = &mut self.pixels {
                self.renderer.render(&mut self.document, pixels, scale);
            }
        }
        let Some(pixels) = &self.pixels else { return; };
        // Keep the tooltip inside the window: flip above the pointer near the
        // bottom edge and slide left near the right edge.
        let (target_w, target_h) = (target.width() as f32, target.height() as f32);
        let mut x = self.origin.0 * scale;
        let mut y = self.origin.1 * scale;
        if x + pixels.width() as f32 > target_w { x = (target_w - pixels.width() as f32).max(0.0); }
        if y + pixels.height() as f32 > target_h {
            y = (self.origin.1 - 20.0 - height - 4.0).max(0.0) * scale;
        }
        target.draw_pixmap(x as i32, y as i32, pixels.as_ref(), &PixmapPaint::default(),
            Transform::identity(), None);
    }
}
