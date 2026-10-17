//! Cached browser-chrome overlay, separate from page layout and hit testing.
use crate::{Document, Renderer};
use tiny_skia::{Pixmap, PixmapPaint, Transform};

pub(super) struct LinkPreview {
    pub(super) url: String,
    width: f32,
    dark: bool,
    document: Document,
    renderer: Renderer,
    pixels: Option<Pixmap>,
}

impl LinkPreview {
    pub(super) fn new(url: String, width: f32, dark: bool) -> Self {
        let (background, ink, border) = if dark {
            ("#26343c", "#edf5f5", "#526671")
        } else { ("#f5f9f9", "#24383e", "#ccdce0") };
        let html = format!(r#"<style>*{{box-sizing:border-box}}html,body{{margin:0;background:transparent}}
div{{display:inline-block;max-width:{width}px;height:26px;padding:4px 8px;border:1px solid {border};border-radius:0 5px 0 0;background:{background};color:{ink};font:12px sans-serif;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}}</style><div id=link-destination>{}</div>"#, super::app::escape_html(&url));
        let mut document = crate::parse_html(&html);
        let mut renderer = Renderer::new_streaming_fonts();
        renderer.layout_engine().viewport_h = 26.0;
        renderer.layout_engine().layout(&mut document, width);
        Self { url, width, dark, document, renderer, pixels: None }
    }

    pub(super) fn matches(&self, url: &str, width: f32, dark: bool) -> bool {
        self.url == url && self.width == width && self.dark == dark
    }

    pub(super) fn paint(&mut self, target: &mut Pixmap, scale: f32) {
        let width = self.document.get_element_by_id("link-destination")
            .and_then(|id| self.document.find_webcore(id))
            .map_or(self.width, |node| node.layout.border_rect.w.min(self.width));
        let dimensions = ((width * scale).ceil().max(1.0) as u32, (26.0 * scale).ceil().max(1.0) as u32);
        if self.pixels.as_ref().is_none_or(|p| (p.width(),p.height()) != dimensions) {
            self.pixels = Pixmap::new(dimensions.0, dimensions.1);
            if let Some(pixels) = &mut self.pixels {
                self.renderer.render(&mut self.document, pixels, scale);
            }
        }
        if let Some(pixels) = &self.pixels {
            target.draw_pixmap(0, target.height().saturating_sub(pixels.height()) as i32,
                pixels.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        }
    }
}
