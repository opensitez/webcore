//! The `<canvas>` element's DOM surface — HTML §4.12.5.

use crate::canvas::{CanvasContextMode, ImageBitmap};
use crate::types::Document;

// ─── Canvas ─────────────────────────────────────────────────────────────────
//
// `canvas.getContext("2d")` — HTML §4.12.5.
//
// A page reaches a canvas the way it reaches anything else: it looks the
// element up, asks it for a context, and draws. Nothing above this layer names
// an engine, which is the same contract the rest of this file keeps — the
// identical surface exists on `vybe_widgets`, so which one is compiled in stays
// a build-time choice.

impl Document {
    /// Synchronous encoding core for `HTMLCanvasElement.toBlob()`.
    /// The browser-facing callback is scheduled by the caller.
    pub fn canvas_to_blob(&mut self, id: u32, mime: &str, quality: Option<f32>) -> Option<Vec<u8>> {
        self.canvas_to_blob_checked(id, mime, quality)
            .ok()
            .flatten()
    }

    pub fn canvas_to_blob_checked(
        &mut self,
        id: u32,
        mime: &str,
        quality: Option<f32>,
    ) -> Result<Option<Vec<u8>>, &'static str> {
        if !self.ensure_canvas_bitmap(id) {
            return Ok(None);
        }
        if !self.canvas_surfaces.origin_clean(id) {
            return Err("SecurityError");
        }
        let Some(node) = self.find_webcore_mut(id) else {
            return Ok(None);
        };
        let Some(size) = tiny_skia::IntSize::from_wh(node.image_data_width, node.image_data_height)
        else {
            return Ok(None);
        };
        let Some(mut pixmap) = node
            .image_data
            .as_ref()
            .and_then(|data| tiny_skia::Pixmap::from_vec(data.as_ref().clone(), size))
        else {
            return Ok(None);
        };
        let canvas = crate::canvas::TinySkiaCanvas::new(&mut pixmap);
        Ok(crate::canvas::Canvas::to_blob(
            &canvas,
            crate::canvas::canvas_encoder_mime(mime),
            quality,
        ))
    }

    pub fn canvas_to_data_url(
        &mut self,
        id: u32,
        mime: &str,
        quality: Option<f32>,
    ) -> Option<String> {
        self.canvas_to_data_url_checked(id, mime, quality)
            .ok()
            .flatten()
    }

    pub fn canvas_to_data_url_checked(
        &mut self,
        id: u32,
        mime: &str,
        quality: Option<f32>,
    ) -> Result<Option<String>, &'static str> {
        if !self.ensure_canvas_bitmap(id) {
            return Ok(None);
        }
        let mime = crate::canvas::canvas_encoder_mime(mime);
        let Some(bytes) = self.canvas_to_blob_checked(id, mime, quality)? else {
            return Ok(Some("data:,".to_string()));
        };
        use base64::Engine as _;
        let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
        Ok(Some(format!("data:{mime};base64,{encoded}")))
    }

    /// `canvas.getContext("2d")` — HTML §4.12.5.1.
    ///
    /// Answers whether `id` is a `<canvas>` that now has a 2D context,
    /// allocating its bitmap if it does not have one yet. An element built by
    /// `createElement("canvas")` has never been through the parser, so this is
    /// where it gets the transparent-black bitmap the spec says a canvas
    /// starts with.
    ///
    /// There is no context OBJECT to return here on purpose. The context's
    /// identity is the element — every call arrives naming the node — so a
    /// handle would be a second name for something that already has one.
    pub fn get_context_2d(&mut self, id: u32) -> bool {
        self.ensure_canvas_bitmap(id)
            && self
                .canvas_surfaces
                .select_mode(id, CanvasContextMode::TwoD)
    }

    /// `getContext("2d", {alpha})` (HTML §4.12.5.1): the settings are taken
    /// only when the context is first created; a later call returns the
    /// same context and ignores them. With `alpha: false` the canvas is
    /// opaque: its bitmap starts as opaque black and its alpha stays 1
    /// (`CanvasSurfaces::force_opaque`).
    pub fn get_context_2d_with_alpha(&mut self, id: u32, alpha: bool) -> bool {
        let first = self.canvas_surfaces.mode(id).is_none();
        if !self.get_context_2d(id) {
            return false;
        }
        if first && !alpha {
            self.canvas_surfaces.set_opaque(id);
            if let Some(node) = self.find_webcore_mut(id)
                && let Some(pixels) = node.image_data.as_mut()
            {
                crate::canvas::CanvasSurfaces::force_opaque(std::sync::Arc::make_mut(pixels).as_mut_slice());
            }
        }
        true
    }

    /// `canvas.getContext("bitmaprenderer")` shares the element bitmap with
    /// the 2D context, but the first successful context type is permanent.
    pub fn get_bitmap_context(&mut self, id: u32) -> bool {
        self.ensure_canvas_bitmap(id)
            && self
                .canvas_surfaces
                .select_mode(id, CanvasContextMode::BitmapRenderer)
    }

    /// `ImageBitmapRenderingContext.transferFromImageBitmap()` consumes its
    /// source. Passing `None` clears the output bitmap to transparent black.
    pub fn canvas_transfer_from_image_bitmap(
        &mut self,
        id: u32,
        image: Option<&mut ImageBitmap>,
    ) -> Result<(), &'static str> {
        if !self.get_bitmap_context(id) {
            return Err("InvalidStateError");
        }
        let (width, height, pixels, origin_clean) = if let Some(image) = image {
            image.take_pixels().ok_or("InvalidStateError")?
        } else {
            let node = self.find_webcore_mut(id).ok_or("InvalidStateError")?;
            let width = node.image_width;
            let height = node.image_height;
            let len = (width as usize)
                .checked_mul(height as usize)
                .and_then(|n| n.checked_mul(4))
                .ok_or("RangeError")?;
            let mut pixels = Vec::new();
            pixels.try_reserve_exact(len).map_err(|_| "RangeError")?;
            pixels.resize(len, 0);
            (width, height, pixels, true)
        };
        let node = self.find_webcore_mut(id).ok_or("InvalidStateError")?;
        node.image_data_width = width;
        node.image_data_height = height;
        node.image_data = Some(std::sync::Arc::new(pixels));
        self.canvas_surfaces.set_origin_clean(id, origin_clean);
        Ok(())
    }

    /// Give `id` the bitmap a `<canvas>` element is defined to have, and say
    /// whether it is a canvas at all.
    ///
    /// §4.12.5 gives the ELEMENT the bitmap, not the context — a `<canvas>`
    /// has one from the moment it exists, and `getContext` hands out a way to
    /// draw on what is already there. So this is what `getContext` does and
    /// also what drawing does, rather than two paths that could disagree about
    /// whether a surface exists. The parser allocates the same buffer for a
    /// parsed `<canvas>`; an element from `createElement("canvas")` has never
    /// been through it, and gets its bitmap here.
    fn ensure_canvas_bitmap(&mut self, id: u32) -> bool {
        let bitmap_renderer =
            self.canvas_surfaces.mode(id) == Some(CanvasContextMode::BitmapRenderer);
        let Some(node) = self.find_webcore_mut(id) else {
            return false;
        };
        if node.tag != "canvas" {
            return false;
        }
        // §4.12.5: the bitmap is `width` × `height` CSS pixels, 300 × 150
        // when an attribute is missing or invalid. Only one of the HTML
        // parsers records the size on the node; a canvas from the other (a
        // `<!DOCTYPE html>` page) still had a 0 × 0 bitmap here, so
        // `getContext('2d')` drew nothing (WPT references that paint with
        // `fillRect`).
        let attribute = |name: &str, fallback: u32| node.attributes.get(name)
            .and_then(|value| crate::html::forms::parse_non_negative_integer(value))
            .unwrap_or(fallback);
        if node.image_width == 0 {
            node.image_width = attribute("width", 300);
        }
        if node.image_height == 0 {
            node.image_height = attribute("height", 150);
        }
        if bitmap_renderer && node.image_data.is_some() {
            return true;
        }
        node.image_data_width = node.image_width;
        node.image_data_height = node.image_height;
        let Some(want) = (node.image_width as usize)
            .checked_mul(node.image_height as usize)
            .and_then(|n| n.checked_mul(4))
        else {
            return false;
        };
        match node.image_data {
            Some(ref data) if data.len() == want => {}
            // Transparent black, which is what the spec initialises the
            // bitmap to — and what a zeroed RGBA buffer already is.
            _ => {
                let mut pixels = Vec::new();
                if pixels.try_reserve_exact(want).is_err() {
                    return false;
                }
                pixels.resize(want, 0);
                node.image_data = Some(std::sync::Arc::new(pixels));
            }
        }
        true
    }

    /// Draw on the canvas `id` through the WHATWG 2D context.
    ///
    /// The context state persists across calls; see `canvas::CanvasSurfaces`.
    /// `None` when `id` is not a `<canvas>` — which is the only thing that can
    /// fail here, because the element owns its bitmap and
    /// [`ensure_canvas_bitmap`](Self::ensure_canvas_bitmap) is the same
    /// allocation `getContext` performs.
    pub fn with_canvas_2d<R>(
        &mut self,
        id: u32,
        f: impl FnOnce(&mut dyn crate::canvas::Canvas) -> R,
    ) -> Option<R> {
        if !self.get_context_2d(id) {
            return None;
        }
        // The bitmap is MOVED out of the element and back, so the element and
        // the surface store are never borrowed at the same time — and a canvas
        // is never copied to be drawn on.
        let (mut pixels, w, h) = {
            let node = self.find_webcore_mut(id)?;
            (
                std::sync::Arc::unwrap_or_clone(node.image_data.take()?),
                node.image_width,
                node.image_height,
            )
        };
        let out = self.canvas_surfaces.with_context_syntax(
            id,
            &mut pixels,
            w,
            h,
            crate::canvas::browser_canvas_syntax(),
            f,
        );
        if let Some(node) = self.find_webcore_mut(id) {
            node.image_data_width = w;
            node.image_data_height = h;
            node.image_data = Some(std::sync::Arc::new(pixels));
        }
        out
    }

    /// `context.drawImage(image, …)` (HTML §4.12.5.1.15) on canvas `id`,
    /// with an HTML image, SVG raster image, or canvas as the source. `args` are the
    /// numbers after the image: `dx, dy` (natural size), `dx, dy, dw, dh`, or
    /// `sx, sy, sw, sh, dx, dy, dw, dh`, the source rectangle in the image's
    /// natural (density-corrected) pixels. An unavailable image draws
    /// nothing. `None` when `id` is not a canvas or `args` has another length.
    pub fn canvas_draw_image(&mut self, id: u32, source: u32, args: &[f32]) -> Option<()> {
        if !matches!(args.len(), 2 | 4 | 8) {
            return None;
        }
        let node = self.find_webcore(source)?;
        let (pixels, width, height, natural, origin_clean) = match node.tag.as_str() {
            "img" if !node.image_load_failed => {
                if node.svg_document.is_some() {
                    return self.canvas_draw_svg_image(id, source, args);
                }
                let Some(pixels) = node.image_data.clone() else { return self.get_context_2d(id).then_some(()) };
                let (w, h) = self.image_natural_size(source);
                let node = self.find_webcore(source)?;
                (
                    pixels, node.image_data_width, node.image_data_height, (w as f32, h as f32),
                    node.native_image_response_origin_clean().unwrap_or(true),
                )
            }
            "image" if node.svg_tree_path.is_some() => {
                let Some((owner, href, orientation_none)) = self.svg_canvas_image_source(source)
                    else { return self.get_context_2d(id).then_some(()); };
                let Some(resource) = owner.external_images.get(href).filter(|resource|
                    matches!(resource.decoded.as_ref(), crate::html::DecodedImage::Raster(..)))
                    else { return self.get_context_2d(id).then_some(()); };
                let Some(pixels) = resource.pixels() else { return self.get_context_2d(id).then_some(()); };
                let origin_clean = resource.canvas_origin_clean == Some(true);
                let (pixels, width, height) = if orientation_none && origin_clean
                    && resource.allows_orientation_none
                {
                    crate::images::unoriented_raster(&pixels.0).unwrap_or(pixels)
                } else { pixels };
                (pixels, width, height, (width as f32, height as f32), origin_clean)
            }
            "canvas" => {
                let (w, h) = (node.image_data_width, node.image_data_height);
                let Some(pixels) = node.image_data.clone() else { return self.get_context_2d(id).then_some(()) };
                (pixels, w, h, (w as f32, h as f32), self.canvas_surfaces.origin_clean(source))
            }
            _ => return self.get_context_2d(id).then_some(()),
        };
        let image = crate::canvas::Image { width, height, pixels, origin_clean };
        self.canvas_draw_image_pixels(id, image, natural, args)
    }

    /// SVG image elements keep a decoded document rather than a bitmap.
    /// Use its natural size or resolve missing dimensions against the
    /// output bitmap (HTML §4.12.5.1.15 and CSS Images §5.3).
    fn canvas_draw_svg_image(&mut self, id: u32, source: u32, args: &[f32]) -> Option<()> {
        use crate::svg::geometry::{SvgImageViewport, has_explicit_zero_dimension, natural_dimensions};

        if !self.get_context_2d(id) { return None; }
        let canvas = self.find_webcore(id)?;
        let default_size = (canvas.image_data_width as f32, canvas.image_data_height as f32);
        let node = self.find_webcore(source)?;
        let svg = node.svg_document.as_deref()?;
        if has_explicit_zero_dimension(svg) || args.iter().any(|value| !value.is_finite()) {
            return Some(());
        }

        let density = if node.image_is_fallback { 1.0 }
            else { node.image_source_density.max(f32::MIN_POSITIVE) };
        let (width, height, ratio) = natural_dimensions(svg);
        let natural = (width.map(|w| w / density), height.map(|h| h / density), ratio);
        let source_size = crate::renderer::display_list_builder::svg_image_concrete_size(
            natural, crate::types::BackgroundSize::Auto, (None, None), default_size,
        );
        let Some(viewport) = SvgImageViewport::new(source_size.0 * density, source_size.1 * density)
            else { return Some(()) };

        let width = viewport.width.ceil() as u32;
        let height = viewport.height.ceil() as u32;
        let Some(pixels) = crate::svg::paint::rasterize_svg_image_in_viewport(
            svg, width, height, viewport, None,
        ) else { return Some(()) };
        let origin_clean = node.native_image_response_origin_clean().unwrap_or(true);
        let image = crate::canvas::Image { width, height, pixels: std::sync::Arc::new(pixels), origin_clean };
        self.canvas_draw_image_pixels(id, image, source_size, args)
    }

    pub(crate) fn canvas_draw_image_pixels(
        &mut self, id: u32, image: crate::canvas::Image, natural: (f32, f32), args: &[f32],
    ) -> Option<()> {
        let (width, height) = (image.width, image.height);
        let expected = (width as usize).checked_mul(height as usize)?.checked_mul(4)?;
        if expected == 0 || image.pixels.len() != expected {
            return self.get_context_2d(id).then_some(());
        }
        // The bitmap may be denser than the natural size (`srcset` density).
        let (kx, ky) = (width as f32 / natural.0.max(f32::MIN_POSITIVE), height as f32 / natural.1.max(f32::MIN_POSITIVE));
        self.with_canvas_2d(id, |ctx| match *args {
            [dx, dy] => ctx.draw_image(&image, dx, dy, natural.0, natural.1),
            [dx, dy, dw, dh] => ctx.draw_image(&image, dx, dy, dw, dh),
            [sx, sy, sw, sh, dx, dy, dw, dh] => ctx.draw_image_rect(&image, sx * kx, sy * ky, sw * kx, sh * ky, dx, dy, dw, dh),
            _ => {}
        })
    }

    /// `canvas.width` / `canvas.height` — HTML §4.12.5.
    ///
    /// Assigning either one **reinitialises the bitmap to transparent black
    /// and resets the drawing state**, and the spec is explicit that this
    /// happens even when the value assigned is the one already there. So this
    /// is not a resize that preserves content: `canvas.width = canvas.width`
    /// is the documented way a page clears a canvas, and an implementation
    /// that kept the pixels would break it silently.
    pub fn set_canvas_size(&mut self, id: u32, width: u32, height: u32) {
        let Some(len) = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4))
        else {
            return;
        };
        let mut pixels = Vec::new();
        if pixels.try_reserve_exact(len).is_err() {
            return;
        }
        pixels.resize(len, 0);
        if self.canvas_surfaces.is_opaque(id) {
            crate::canvas::CanvasSurfaces::force_opaque(&mut pixels);
        }
        let Some(node) = self.find_webcore_mut(id) else {
            return;
        };
        if node.tag != "canvas" {
            return;
        }
        node.image_width = width;
        node.image_height = height;
        node.image_data_width = width;
        node.image_data_height = height;
        node.image_data = Some(std::sync::Arc::new(pixels));
        node.attributes.insert("width", width.to_string());
        node.attributes.insert("height", height.to_string());
        self.canvas_surfaces.reset(id);
    }
}

#[cfg(test)]
mod tests {
    use crate::canvas::{Color, Image, OffscreenCanvas};

    /// HTML §4.8.4.3: a detached `<img>` (`new Image()`) fetches its source,
    /// and `drawImage` paints its pixels (§4.12.5.1.15); one dropped before
    /// its fetch completes leaves nothing behind and its result applies
    /// nowhere (`lib::collect_detached_element_images`).
    #[test]
    fn detached_images_fetch_and_draw_and_a_dropped_one_is_ignored() {
        let base = format!("file://{}/src/images/testdata/", env!("CARGO_MANIFEST_DIR"));
        let mut document = crate::load_html_with_base(r#"<canvas id="c" width="8" height="8"></canvas>"#, &base, 800.0, 600.0);
        let canvas = document.get_element_by_id("c").unwrap();
        let image = document.create_element("img");
        document.set_attribute(image, "src", "interlaced_rgba.png");
        let dropped = document.create_element("img");
        document.set_attribute(dropped, "src", "interlaced_rgba.png");
        assert_eq!(document.canvas_draw_image(canvas, image, &[0.0, 0.0]), Some(()), "an unavailable image draws nothing");
        crate::restart_async_image_fetches(&mut document);
        document.pending_nodes.remove(&dropped);
        for _ in 0..400 {
            let idle = document.images_in_flight.load(std::sync::atomic::Ordering::Acquire) == 0;
            if !document.poll_pending_images() && idle {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(document.images_in_flight.load(std::sync::atomic::Ordering::Acquire), 0);
        assert!(document.pending_images.is_none(), "every result was received");
        assert!(document.find_webcore(dropped).is_none());
        assert!(document.root.image_data.is_none(), "the dropped image's result reached no other node");
        assert!(document.find_webcore(image).unwrap().image_data.is_some(), "the detached image decoded");
        assert_eq!(document.image_natural_size(image), (96, 96));
        assert_eq!(document.canvas_draw_image(canvas, image, &[0.0, 0.0, 8.0, 8.0]), Some(()));
        let pixels = document.find_webcore(canvas).unwrap().image_data.clone().unwrap();
        assert!(pixels.chunks_exact(4).any(|pixel| pixel[3] > 0), "the image was drawn");
        assert_eq!(document.canvas_draw_image(canvas, image, &[1.0, 2.0, 3.0]), None, "three numbers is no overload");
    }

    #[test]
    fn canvas_draws_loaded_svg_in_natural_coordinates_and_preserves_response_taint() {
        let mut document = crate::load_html(r#"<canvas id="c" width="8" height="6"></canvas>"#, 800.0);
        let canvas = document.get_element_by_id("c").unwrap();
        let source = document.create_element("img");
        document.set_attribute(source, "width", "99");
        document.set_attribute(source, "height", "99");

        let requested = "https://example.test/source.svg";
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="2">
            <rect width="2" height="2" fill="red"/>
            <rect x="2" width="2" height="2" fill="lime"/>
        </svg>"#;
        let decoded = crate::images::decode_image_bytes_ex(svg).unwrap();
        let node = document.find_webcore_for_layout_mut(source).unwrap();
        node.resolved_src = requested.to_owned();
        crate::images::set_decoded_image_on_node(node, decoded);
        assert_eq!(document.image_natural_size(source), (4, 2));

        document.canvas_draw_image(canvas, source, &[1.0, 0.0]).unwrap();
        document.canvas_draw_image(canvas, source, &[2.0, 0.0, 2.0, 2.0, 0.0, 2.0, 2.0, 2.0]).unwrap();
        let pixels = document.with_canvas_2d(canvas, |ctx| ctx.get_image_data(0, 0, 8, 6))
            .unwrap().unwrap().data;
        let pixel = |x: usize, y: usize| &pixels[(y * 8 + x) * 4..(y * 8 + x) * 4 + 4];
        assert_eq!(pixel(0, 0), [0, 0, 0, 0]);
        assert_eq!(pixel(1, 0), [255, 0, 0, 255]);
        assert_eq!(pixel(4, 0), [0, 255, 0, 255]);
        assert_eq!(pixel(5, 0), [0, 0, 0, 0]);
        assert_eq!(pixel(0, 2), [0, 255, 0, 255]);

        let node = document.find_webcore_for_layout_mut(source).unwrap();
        node.record_native_image_response(requested, std::sync::Arc::from("https://other.test/final.svg"), false);
        document.canvas_draw_image(canvas, source, &[0.0, 0.0, 8.0, 4.0]).unwrap();
        assert_eq!(document.canvas_to_data_url_checked(canvas, "image/png", None), Err("SecurityError"));

        document.set_canvas_size(canvas, 8, 6);
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 2 2">
            <rect width="2" height="2" fill="lime"/>
        </svg>"#;
        let node = document.find_webcore_for_layout_mut(source).unwrap();
        crate::images::set_decoded_image_on_node(node, crate::images::decode_image_bytes_ex(svg).unwrap());
        assert_eq!(document.image_natural_size(source), (0, 0));
        document.canvas_draw_image(canvas, source, &[0.0, 0.0]).unwrap();
        let pixels = document.with_canvas_2d(canvas, |ctx| ctx.get_image_data(0, 0, 8, 1))
            .unwrap().unwrap().data;
        assert_eq!(&pixels[20..24], &[0, 255, 0, 255]);
        assert_eq!(&pixels[24..28], &[0, 0, 0, 0]);
    }

    #[test]
    fn tainted_canvas_export_throws_until_dimension_reset() {
        let mut document =
            crate::load_html(r#"<canvas id="c" width="1" height="1"></canvas>"#, 800.0);
        let id = document.get_element_by_id("c").unwrap();
        let image = Image::from_rgba(1, 1, vec![255, 0, 0, 255]).with_origin_clean(false);
        document
            .with_canvas_2d(id, |ctx| ctx.draw_image(&image, 0.0, 0.0, 1.0, 1.0))
            .unwrap();
        assert_eq!(
            document.canvas_to_blob_checked(id, "image/png", None),
            Err("SecurityError")
        );
        assert_eq!(
            document.canvas_to_data_url_checked(id, "image/png", None),
            Err("SecurityError")
        );
        document.set_canvas_size(id, 1, 1);
        assert!(
            document
                .canvas_to_blob_checked(id, "image/png", None)
                .unwrap()
                .is_some()
        );
    }

    /// HTML §4.12.5.1: `getContext('2d', {alpha: false})` gives an opaque
    /// canvas: opaque black to start with, after `clearRect` and after a
    /// resize; drawing keeps alpha 1; a second call cannot change it, and
    /// an `alpha: true` canvas stays transparent.
    #[test]
    fn opaque_canvas_keeps_alpha_one() {
        let mut document = crate::load_html(
            r#"<canvas id="o" width="4" height="1"></canvas><canvas id="t" width="4" height="1"></canvas>"#,
            800.0,
        );
        let opaque = document.get_element_by_id("o").unwrap();
        let clear = document.get_element_by_id("t").unwrap();
        assert!(document.get_context_2d_with_alpha(opaque, false));
        assert!(document.get_context_2d_with_alpha(opaque, true), "same context");
        assert!(document.get_context_2d_with_alpha(clear, true));
        let pixels = |d: &crate::types::Document, id: u32| d.find_webcore(id).unwrap().image_data.clone().unwrap();
        assert!(pixels(&document, opaque).chunks_exact(4).all(|p| p == [0, 0, 0, 255]), "starts opaque black");
        for id in [opaque, clear] {
            document
                .with_canvas_2d(id, |ctx| {
                    ctx.set_fill_color(Color::rgb(0, 0, 255));
                    ctx.fill_rect(0.0, 0.0, 4.0, 1.0);
                    ctx.clear_rect(0.0, 0.0, 2.0, 1.0);
                })
                .unwrap();
        }
        let o = pixels(&document, opaque);
        assert_eq!(&o[0..4], &[0, 0, 0, 255], "clearRect gives opaque black");
        assert_eq!(&o[8..12], &[0, 0, 255, 255]);
        let t = pixels(&document, clear);
        assert_eq!(&t[0..4], &[0, 0, 0, 0]);
        assert_eq!(&t[8..12], &[0, 0, 255, 255]);
        document.set_canvas_size(opaque, 2, 1);
        assert!(pixels(&document, opaque).chunks_exact(4).all(|p| p == [0, 0, 0, 255]), "resize keeps it opaque");
    }

    #[test]
    fn context_type_is_locked_even_after_resize() {
        let mut document =
            crate::load_html(r#"<canvas id="c" width="2" height="1"></canvas>"#, 800.0);
        let id = document.get_element_by_id("c").unwrap();
        assert!(document.get_bitmap_context(id));
        assert!(!document.get_context_2d(id));
        assert!(document.with_canvas_2d(id, |_| ()).is_none());
        document.set_canvas_size(id, 2, 1);
        assert!(document.get_bitmap_context(id));
        assert!(!document.get_context_2d(id));
    }

    #[test]
    fn bitmap_renderer_consumes_image_and_exports_transferred_pixels() {
        let mut source = OffscreenCanvas::new(2, 1).unwrap();
        source
            .with_context_2d(|ctx| {
                ctx.set_fill_color(Color::rgb(255, 0, 0));
                ctx.fill_rect(0.0, 0.0, 1.0, 1.0);
            })
            .unwrap();
        let mut image = source.transfer_to_image_bitmap().unwrap();
        let mut document =
            crate::load_html(r#"<canvas id="c" width="2" height="1"></canvas>"#, 800.0);
        let id = document.get_element_by_id("c").unwrap();
        document
            .canvas_transfer_from_image_bitmap(id, Some(&mut image))
            .unwrap();
        assert_eq!(image.width(), 0);
        assert_eq!(image.height(), 0);
        assert_eq!(
            &document.get_node(id).unwrap().image_data.as_ref().unwrap()[..4],
            &[255, 0, 0, 255]
        );
        let blob = document.canvas_to_blob(id, "image/png", None).unwrap();
        let decoded = image::load_from_memory(&blob).unwrap().to_rgba8();
        assert_eq!(decoded.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert!(
            document
                .canvas_transfer_from_image_bitmap(id, Some(&mut image))
                .is_err()
        );
        document
            .canvas_transfer_from_image_bitmap(id, None)
            .unwrap();
        assert_eq!(
            &document.get_node(id).unwrap().image_data.as_ref().unwrap()[..4],
            &[0, 0, 0, 0]
        );
    }

    #[test]
    fn svg_raster_canvas_source_uses_source_pixels_and_response_origin() {
        use crate::html::DecodedImage;
        use std::sync::Arc;

        let data = "data:image/png;base64,";
        let remote = "https://images.example.test/file.png";
        let verified = "https://doc.example.test/verified.png";
        let unverified = "https://doc.example.test/unverified.png";
        let base = "https://doc.example.test/";
        let mut doc = crate::html::parse_html(&format!(
            "<svg id='root'>
                <image id='local' href='{data}' x='30' y='40'/>
                <image id='remote' href='{remote}'/>
                <image id='verified' href='{verified}'/>
                <image id='unverified' href='{unverified}'/>
                <image id='pending' href='https://doc.example.test/pending.png'/>
            </svg>
            <canvas id='local-output' width='1' height='1'></canvas>
            <canvas id='remote-output' width='1' height='1'></canvas>
            <canvas id='verified-output' width='1' height='1'></canvas>
            <canvas id='unverified-output' width='1' height='1'></canvas>
            <canvas id='pending-output' width='1' height='1'></canvas>"
        ));
        let root = doc.get_element_by_id("root").unwrap();
        let decoded = DecodedImage::Raster(Arc::new(vec![0, 128, 0, 255, 255, 0, 0, 255]), 2, 1);
        let svg = doc.find_webcore_mut(root).unwrap().svg_document.as_deref_mut().unwrap();
        assert!(svg.attach_external_resource(data, base, decoded.clone()));
        assert!(svg.attach_external_resource_with_origin(remote, base, decoded.clone(), Some(false)));
        assert!(svg.attach_external_resource_with_origin(verified, base, decoded.clone(), Some(true)));
        assert!(svg.attach_external_resource(unverified, base, decoded));
        let crop = &[1.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 1.0];
        for (name, clean) in [
            ("local", true), ("remote", false), ("verified", true), ("unverified", false),
        ] {
            let source = doc.get_element_by_id(name).unwrap();
            let output = doc.get_element_by_id(&format!("{name}-output")).unwrap();
            assert_eq!(doc.canvas_draw_image(output, source, crop), Some(()));
            assert_eq!(&doc.get_node(output).unwrap().image_data.as_ref().unwrap()[..4], &[255, 0, 0, 255]);
            let encoded = doc.canvas_to_data_url_checked(output, "image/png", None);
            if clean {
                assert!(encoded.unwrap().is_some());
            } else {
                assert_eq!(encoded, Err("SecurityError"));
            }
        }
        let pending = doc.get_element_by_id("pending").unwrap();
        let output = doc.get_element_by_id("pending-output").unwrap();
        assert_eq!(doc.canvas_draw_image(output, pending, crop), Some(()));
        assert_eq!(&doc.get_node(output).unwrap().image_data.as_ref().unwrap()[..4], &[0; 4]);
        assert!(doc.canvas_to_data_url_checked(output, "image/png", None).unwrap().is_some());
    }

    #[test]
    fn explicit_zero_width_is_not_replaced_with_the_default() {
        let mut document =
            crate::load_html(r#"<canvas id="c" width="0" height="8"></canvas>"#, 800.0);
        let id = document.get_element_by_id("c").unwrap();
        assert!(document.get_context_2d(id));
        let node = document.get_node(id).unwrap();
        assert_eq!((node.image_width, node.image_height), (0, 8));
        assert!(node.image_data.as_ref().unwrap().is_empty());
        let read = document
            .with_canvas_2d(id, |ctx| ctx.get_image_data(0, 0, 1, 1))
            .unwrap()
            .unwrap();
        assert_eq!(read.data, vec![0, 0, 0, 0]);
        assert_eq!(
            document.canvas_to_data_url(id, "image/png", None),
            Some("data:,".into())
        );
    }

    #[test]
    fn canvas_export_uses_png_for_an_unsupported_type() {
        let mut document =
            crate::load_html(r#"<canvas id="c" width="2" height="1"></canvas>"#, 800.0);
        let id = document.get_element_by_id("c").unwrap();
        document
            .with_canvas_2d(id, |ctx| {
                ctx.set_fill_color(crate::canvas::Color::rgb(255, 0, 0));
                ctx.fill_rect(0.0, 0.0, 2.0, 1.0);
            })
            .unwrap();
        let url = document
            .canvas_to_data_url(id, "image/unsupported", None)
            .unwrap();
        assert!(url.starts_with("data:image/png;base64,"));
        let bytes = document
            .canvas_to_blob(id, "image/unsupported", None)
            .unwrap();
        assert_eq!(&bytes[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        let decoded = image::load_from_memory(&bytes).unwrap().to_rgba8();
        assert_eq!(decoded.get_pixel(0, 0).0, [255, 0, 0, 255]);
    }
}
