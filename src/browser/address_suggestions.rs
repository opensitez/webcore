//! Library-owned address completion overlay; input remains in the address bar.

use crate::{Document,Renderer,Rect};
use tiny_skia::{Pixmap,PixmapPaint,Transform};
use super::history::Entry;

const ROW_HEIGHT: f32 = 48.0;
const INSET: f32 = 8.0;

pub(super) struct Suggestions {
    entries: Vec<Entry>,
    document: Document,
    renderer: Renderer,
    pixels: Option<Pixmap>,
    pub(super) selected: Option<usize>,
    rect: Rect,
    dirty: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggestions_use_tab_monograms_until_a_saved_icon_is_available() {
        let history = super::super::history::History::new(None, || {});
        history.visit("https://example.test/page", "Example");
        history.flush_on_exit();
        let anchor = Rect::new(0.0, 0.0, 400.0, 40.0);
        let fallback = Suggestions::new(history.suggestions("example"), anchor, 40.0, false);
        let letter = crate::dom::query_selector(&fallback.document.root, ".fallback").unwrap();
        assert_eq!(crate::layout::inline_layout::collect_flat_text(letter),
            super::super::app::domain_letter("https://example.test/page"));
        let icon = super::super::BrowserIcon::from_rgba(
            std::sync::Arc::new(vec![255, 0, 0, 255]), 1, 1).unwrap();
        history.set_icon("https://example.test/page", &icon);
        history.flush_on_exit();
        let cached = Suggestions::new(history.suggestions("example"), anchor, 40.0, false);
        assert!(crate::dom::query_selector(&cached.document.root, ".fallback").is_none());
        let image = cached.document.get_node(cached.document.get_element_by_id("suggestion-icon-0").unwrap()).unwrap();
        assert!(image.image_data.is_some());
    }
}

impl Suggestions {
    pub(super) fn new(entries: Vec<Entry>, anchor: Rect, top: f32, dark: bool) -> Self {
        let width = anchor.w.max(1.0);
        let height = INSET*2.0 + ROW_HEIGHT*entries.len() as f32;
        let (background,ink,muted,hover,border) = if dark {
            ("#26343c","#edf5f5","#afc2ca","#384b57","#526671")
        } else { ("#ffffff","#23353c","#60767f","#e7f0f5","#b9ccd4") };
        let mut rows = String::new();
        for (index,entry) in entries.iter().enumerate() {
            let title = if entry.title.is_empty() { &entry.url } else { &entry.title };
            let icon = if entry.favicon.is_some() {
                format!("<img id=suggestion-icon-{index} width=20 height=20>")
            } else {
                format!("<span class=fallback aria-hidden=true style='background:{}'>{}</span>",
                    super::app::domain_color(&entry.url),
                    super::app::escape_html(&super::app::domain_letter(&entry.url)))
            };
            rows.push_str(&format!("<div class=suggestion role=option tabindex=-1 id=suggestion-{index}>{icon}<div class=labels><span>{}</span><small>{}</small></div></div>",
                super::app::escape_html(title),super::app::escape_html(&entry.url)));
        }
        let html = format!(r#"<style>
*{{box-sizing:border-box}}html,body{{margin:0;background:transparent;overflow:hidden}}
#suggestions{{width:{width}px;height:{height}px;padding:{INSET}px;border:1px solid {border};border-radius:8px;background:{background};color:{ink}}}
.suggestion{{display:flex;align-items:center;gap:12px;width:100%;height:{ROW_HEIGHT}px;padding:4px 12px;margin:0;border:0;border-radius:5px;background:transparent;color:inherit;text-align:left;font:14px -apple-system,BlinkMacSystemFont,'Segoe UI',sans-serif}}
.suggestion img,.fallback{{width:20px;height:20px;flex-shrink:0;object-fit:contain;text-align:center;color:{muted}}}
.suggestion .fallback{{display:flex;align-items:center;justify-content:center;border-radius:3px;color:white;font-size:12px;font-weight:600}}
.labels{{flex:1;min-width:0;overflow:hidden}}
.suggestion:focus{{background:{hover};outline:none}}span,small{{display:block;max-width:100%;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}}
small{{font-size:12px;color:{muted}}}
</style><div id=suggestions role=listbox>{rows}</div>"#);
        let mut document = crate::parse_html(&html);
        for (index, entry) in entries.iter().enumerate() {
            if let Some(icon) = &entry.favicon
                && let Some(id) = document.get_element_by_id(&format!("suggestion-icon-{index}"))
                && let Some(node) = document.find_webcore_mut(id) {
                crate::images::set_decoded_image_on_node(node, crate::html::DecodedImage::Raster(
                    icon.paint_pixels().clone(), icon.width(), icon.height()));
            }
        }
        let mut renderer = Renderer::new_streaming_fonts();
        renderer.layout_engine().viewport_h = height;
        renderer.layout_engine().layout(&mut document,width);
        Self { entries,document,renderer,pixels:None,selected:None,
            rect:Rect {x:anchor.x,y:top,w:width,h:height},dirty:true }
    }

    pub(super) fn contains(&self,x:f32,y:f32) -> bool {
        x>=self.rect.x && x<self.rect.right() && y>=self.rect.y && y<self.rect.bottom()
    }

    pub(super) fn hit(&self,x:f32,y:f32) -> Option<usize> {
        if !self.contains(x,y) { return None; }
        self.entries.iter().enumerate().find_map(|(index,_)| {
            let node = self.document.find_webcore(self.document.get_element_by_id(&format!("suggestion-{index}"))?)?;
            let rect = node.layout.border_rect;
            (x>=self.rect.x+rect.x && x<self.rect.x+rect.right()
                && y>=self.rect.y+rect.y && y<self.rect.y+rect.bottom()).then_some(index)
        })
    }

    pub(super) fn select(&mut self,index:Option<usize>) -> bool {
        if self.selected==index {return false;}
        self.selected=index;
        if let Some(index)=index {
            self.document.focus(self.document.get_element_by_id(&format!("suggestion-{index}")).unwrap());
        } else if self.document.focused_box!=0 {self.document.blur(self.document.focused_box);}
        self.renderer.layout_engine().layout(&mut self.document,self.rect.w);
        self.renderer.invalidate_display_list();
        self.dirty=true;
        true
    }

    pub(super) fn move_selection(&mut self,forward:bool) {
        let count=self.entries.len();
        let next=match self.selected {Some(index) if forward=>(index+1)%count,
            Some(index)=>(index+count-1)%count,None if forward=>0,None=>count-1};
        self.select(Some(next));
    }

    pub(super) fn url(&self,index:usize) -> &str {&self.entries[index].url}
    pub(super) fn selected_url(&self) -> Option<String> {self.selected.map(|index|self.entries[index].url.clone())}

    pub(super) fn debug_state(&self) -> serde_json::Value {
        serde_json::json!({"selected":self.selected,"items":self.entries.iter().enumerate().map(|(index,entry)|
            serde_json::json!({"selector":format!("#suggestion-{index}"),"url":entry.url,"title":entry.title,"favicon":entry.favicon.is_some(),
                "point":[self.rect.x+self.rect.w/2.0,self.rect.y+INSET+ROW_HEIGHT*(index as f32+0.5)]})).collect::<Vec<_>>()})
    }

    pub(super) fn control_point(&self, selector: &str) -> Option<(f32, f32)> {
        let node = crate::dom::query_selector(&self.document.root, selector)?;
        let rect = node.layout.border_rect;
        Some((self.rect.x + rect.x + rect.w / 2.0, self.rect.y + rect.y + rect.h / 2.0))
    }

    pub(super) fn paint(&mut self,target:&mut Pixmap,scale:f32) {
        let dimensions=((self.rect.w*scale).ceil() as u32,(self.rect.h*scale).ceil() as u32);
        if self.pixels.as_ref().is_none_or(|pixels|(pixels.width(),pixels.height())!=dimensions) {
            self.pixels=Pixmap::new(dimensions.0,dimensions.1);self.dirty=true;
        }
        if let Some(pixels)=&mut self.pixels {
            if self.dirty {
                pixels.fill(tiny_skia::Color::TRANSPARENT);
                self.renderer.render(&mut self.document,pixels,scale);self.dirty=false;
            }
            target.draw_pixmap((self.rect.x*scale).round() as i32,(self.rect.y*scale).round() as i32,
                pixels.as_ref(),&PixmapPaint::default(),Transform::identity(),None);
        }
    }
}
