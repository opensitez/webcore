//! Page icon discovery and worker loading. Wire `PageIconLoader::reset` to navigation.
//! ICO uses the existing image decoder and requires its `ico` feature to be enabled.

use std::io::Read;
use std::sync::{Arc, atomic::{AtomicBool, Ordering}, mpsc};

use crate::{Document, PageLoadOptions};

const MAX_ICON_BYTES: usize = 2 * 1024 * 1024;
const MAX_ICON_PIXELS: u64 = 1024 * 1024;
const MAX_CANDIDATES: usize = 32;
const SVG_ICON_SIZE: u32 = 32;

pub type IconWake = Arc<dyn Fn() + Send + Sync>;
type IconCookieJar = Arc<std::sync::Mutex<crate::loading::CookieJar>>;

/// Validated, tightly packed RGBA8. Native APIs use straight pixels; painting
/// uses the separately prepared premultiplied buffer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrowserIcon {
    pixels: Arc<Vec<u8>>,
    premultiplied_pixels: Arc<Vec<u8>>,
    width: u32,
    height: u32,
}

impl BrowserIcon {
    pub fn from_rgba(pixels: Arc<Vec<u8>>, width: u32, height: u32) -> Result<Self, String> {
        validate_pixels(&pixels, width, height)?;
        let premultiplied_pixels = if pixels.chunks_exact(4).all(|pixel| pixel[3] == 255) {
            pixels.clone()
        } else {
            let mut premultiplied = pixels.as_ref().clone();
            webmedia::bitmap::premultiply_rgba(&mut premultiplied);
            Arc::new(premultiplied)
        };
        Ok(Self { pixels, premultiplied_pixels, width, height })
    }

    pub fn pixels(&self) -> &Arc<Vec<u8>> { &self.pixels }
    pub fn paint_pixels(&self) -> &Arc<Vec<u8>> { &self.premultiplied_pixels }
    pub fn width(&self) -> u32 { self.width }
    pub fn height(&self) -> u32 { self.height }

    pub(super) fn from_premultiplied(pixels: Arc<Vec<u8>>, width: u32, height: u32) -> Result<Self, String> {
        validate_pixels(&pixels, width, height)?;
        if pixels.chunks_exact(4).any(|pixel| pixel[..3].iter().any(|channel| *channel > pixel[3])) {
            return Err("invalid premultiplied icon pixels".into());
        }
        if pixels.chunks_exact(4).all(|pixel| pixel[3] == 255) {
            return Ok(Self { pixels: pixels.clone(), premultiplied_pixels: pixels, width, height });
        }
        let pixmap = tiny_skia::PixmapRef::from_bytes(&pixels, width, height)
            .ok_or("invalid icon pixmap")?;
        let mut straight = Vec::with_capacity(pixels.len());
        for pixel in pixmap.pixels() {
            let pixel = pixel.demultiply();
            straight.extend_from_slice(&[pixel.red(), pixel.green(), pixel.blue(), pixel.alpha()]);
        }
        Ok(Self { pixels: Arc::new(straight), premultiplied_pixels: pixels, width, height })
    }
}

fn validate_dimensions(width: u32, height: u32) -> Result<(), String> {
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_ICON_PIXELS {
        return Err("icon dimensions exceed limits or are empty".into());
    }
    Ok(())
}

fn validate_pixels(pixels: &[u8], width: u32, height: u32) -> Result<(), String> {
    validate_dimensions(width, height)?;
    let expected = (u64::from(width) * u64::from(height) * 4) as usize;
    if pixels.len() != expected { return Err("icon RGBA byte length does not match dimensions".into()); }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IconCandidate {
    pub url: String,
}

fn size_rank(sizes: &str) -> (u8, u32) {
    let mut rank = if sizes.trim().is_empty() { (2, 0) } else { (4, 0) };
    for size in sizes.split_ascii_whitespace() {
        if size.eq_ignore_ascii_case("any") { rank = rank.min((1, 0)); continue; }
        let Some((width, height)) = size.split_once(['x', 'X']) else { continue; };
        let (Ok(width), Ok(height)) = (width.parse::<u32>(), height.parse::<u32>()) else { continue; };
        if width == 0 || width != height { continue; }
        rank = rank.min(if matches!(width, 16 | 32) { (0, 0) }
            else { (3, width.abs_diff(16).min(width.abs_diff(32))) });
    }
    rank
}

fn usable_url(url: &str) -> bool {
    if url.len() > MAX_ICON_BYTES * 3 + 256 { return false; }
    if url.starts_with("http://") || url.starts_with("https://") {
        return reqwest::Url::parse(url).is_ok_and(|url| url.host_str().is_some());
    }
    if url.starts_with("data:") { return url.contains(','); }
    // Explicit local links are supported, but arbitrary URL schemes are not.
    !url.is_empty() && (url.starts_with("file:") || !url.contains(':'))
}

/// Preferred links first: 16/32, scalable, unspecified, other sizes. Equal
/// candidates use last tree order. Body, templates and shadow trees are excluded.
pub fn icon_candidates(doc: &Document, current_url: &str, viewport: (f32, f32)) -> Vec<IconCandidate> {
    let base = if doc.base_url.is_empty() { current_url } else { &doc.base_url };
    let remote_document = reqwest::Url::parse(current_url)
        .is_ok_and(|url| matches!(url.scheme(), "http" | "https"));
    let mut pending = vec![&doc.root];
    let mut candidates = Vec::new();
    let mut order = 0usize;
    while let Some(node) = pending.pop() {
        if node.tag.eq_ignore_ascii_case("link") {
            order += 1;
            let rel = node.attributes.get("rel").map(String::as_str).unwrap_or("");
            if !rel.split_ascii_whitespace().any(|token| token.eq_ignore_ascii_case("icon")) { continue; }
            let Some(href) = node.attributes.get("href").map(|href| href.trim()).filter(|href| !href.is_empty()) else { continue; };
            let media = node.attributes.get("media").map(String::as_str).unwrap_or("");
            if !crate::css::evaluate_media(media, viewport.0, viewport.1) { continue; }
            let url = crate::html::resolve_url(href, base);
            let remote_safe = !remote_document || reqwest::Url::parse(&url)
                .is_ok_and(|url| matches!(url.scheme(), "http" | "https" | "data"));
            if remote_safe && usable_url(&url) {
                let sizes = node.attributes.get("sizes").map(String::as_str).unwrap_or("");
                candidates.push((size_rank(sizes), order, IconCandidate { url }));
            }
        } else if std::ptr::eq(node, &doc.root) || node.tag.eq_ignore_ascii_case("html")
            || node.tag.eq_ignore_ascii_case("head")
        {
            pending.extend(node.children.iter().rev().filter(|child| {
                matches!(child.tag.as_str(), "html" | "head" | "link")
            }));
        }
    }
    candidates.sort_by_key(|(rank, order, _)| (*rank, std::cmp::Reverse(*order)));
    let mut seen = std::collections::HashSet::new();
    let mut links: Vec<_> = candidates.into_iter().map(|(_, _, candidate)| candidate)
        .filter(|candidate| seen.insert(candidate.url.clone())).take(MAX_CANDIDATES).collect();
    if links.is_empty() && remote_document {
        let url = crate::html::resolve_url("/favicon.ico", current_url);
        if usable_url(&url) { links.push(IconCandidate { url }); }
    }
    links
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RequestKey {
    page_url: String,
    base_url: String,
    cache_dir: Option<String>,
    cookie_jar_id: Option<usize>,
    candidates: Vec<IconCandidate>,
}

/// Call refresh when content changes, poll during idle, and reset at the start
/// of every navigation (including reloads of the same URL).
#[derive(Default)]
pub struct PageIconLoader {
    key: Option<RequestKey>,
    receiver: Option<mpsc::Receiver<Option<BrowserIcon>>>,
    cancelled: Option<Arc<AtomicBool>>,
    icon: Option<BrowserIcon>,
}

impl PageIconLoader {
    /// Returns true when refresh synchronously removes the displayed icon.
    pub fn refresh(&mut self, doc: &Document, options: &PageLoadOptions, viewport: (f32, f32), wake: IconWake) -> bool {
        let current_url = doc.navigation_url.as_deref().unwrap_or(&doc.base_url);
        self.refresh_with_url(doc, current_url, options, viewport, wake)
    }

    /// Returns true when refresh synchronously removes the displayed icon.
    pub fn refresh_with_url(&mut self, doc: &Document, current_url: &str, options: &PageLoadOptions, viewport: (f32, f32), wake: IconWake) -> bool {
        let key = RequestKey {
            page_url: current_url.into(), base_url: doc.base_url.clone(),
            cache_dir: options.cache_dir.clone(),
            cookie_jar_id: options.cookie_jar.as_ref().map(|jar| Arc::as_ptr(jar) as usize),
            candidates: icon_candidates(doc, current_url, viewport),
        };
        if self.key.as_ref() == Some(&key) { return false; }
        let changed = self.icon.is_some();
        self.reset();
        self.key = Some(key.clone());
        if key.candidates.is_empty() { return changed; }
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = cancelled.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        self.receiver = Some(receiver);
        self.cancelled = Some(cancelled);
        let cookie_jar = options.cookie_jar.clone();
        crate::spawn_image_resource_task_with_priority(crate::ResourceTaskPriority::Background, move || {
            let mut icon = None;
            for candidate in key.candidates {
                if worker_cancelled.load(Ordering::Acquire) { return; }
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    load_icon(&candidate.url, key.cache_dir.as_deref(), cookie_jar.clone(), &worker_cancelled)
                }));
                if let Ok(Ok(loaded)) = result { icon = Some(loaded); break; }
            }
            if !worker_cancelled.load(Ordering::Acquire) && sender.send(icon).is_ok() {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| wake()));
            }
        });
        changed
    }

    /// Returns true only when the displayed icon changes; never waits.
    pub fn poll(&mut self) -> bool {
        let Some(receiver) = &self.receiver else { return false; };
        match receiver.try_recv() {
            Ok(icon) => {
                self.receiver = None;
                self.cancelled = None;
                let changed = self.icon != icon;
                self.icon = icon;
                changed
            }
            Err(mpsc::TryRecvError::Disconnected) => { self.receiver = None; self.cancelled = None; false }
            Err(mpsc::TryRecvError::Empty) => false,
        }
    }

    pub fn icon(&self) -> Option<&BrowserIcon> { self.icon.as_ref() }

    pub fn reset(&mut self) {
        if let Some(cancelled) = self.cancelled.take() { cancelled.store(true, Ordering::Release); }
        self.receiver = None;
        self.key = None;
        self.icon = None;
    }
}

impl Drop for PageIconLoader {
    fn drop(&mut self) { self.reset(); }
}

fn read_bounded(mut reader: impl Read, cancelled: &AtomicBool) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    let mut buffer = [0u8; 16 * 1024];
    loop {
        if cancelled.load(Ordering::Acquire) { return Err("icon request cancelled".into()); }
        let count = reader.read(&mut buffer).map_err(|error| error.to_string())?;
        if count == 0 { break; }
        if bytes.len() + count > MAX_ICON_BYTES { return Err("icon response exceeds byte limit".into()); }
        bytes.extend_from_slice(&buffer[..count]);
    }
    if bytes.is_empty() { return Err("empty icon response".into()); }
    Ok(bytes)
}

fn fetch_icon_bytes(url: &str, cache_dir: Option<&str>, cookie_jar: Option<&IconCookieJar>, cancelled: &AtomicBool) -> Result<Arc<Vec<u8>>, String> {
    if !usable_url(url) { return Err("unsupported icon URL".into()); }
    if url.starts_with("data:") {
        let bytes = crate::html::image_data_url_bytes(url).ok_or("invalid icon data URL")?;
        if bytes.len() > MAX_ICON_BYTES { return Err("icon data URL exceeds byte limit".into()); }
        return Ok(Arc::new(bytes));
    }
    if !url.starts_with("http://") && !url.starts_with("https://") {
        let file = std::fs::File::open(crate::loading::local_resource_path(url)?)
            .map_err(|error| error.to_string())?;
        if file.metadata().map_err(|error| error.to_string())?.len() > MAX_ICON_BYTES as u64 {
            return Err("icon file exceeds byte limit".into());
        }
        return read_bounded(file, cancelled).map(Arc::new);
    }
    // URL-only caches cannot distinguish authenticated sessions, even when the
    // jar currently has no matching cookies (a response may set them).
    if cookie_jar.is_none() && let Some(dir) = cache_dir && let Some(bytes) = crate::loading::cached_bytes_if_present(url, dir) {
        if bytes.len() > MAX_ICON_BYTES { return Err("cached icon exceeds byte limit".into()); }
        return Ok(bytes);
    }
    let mut request = crate::http_client().get(url)
        .timeout(std::time::Duration::from_secs(10))
        .header("Accept", "image/*,*/*;q=0.8")
        .header("Sec-Fetch-Dest", "image");
    if let Some(header) = cookie_jar
        .and_then(|jar| jar.lock().ok())
        .and_then(|jar| jar.cookie_header(url))
    {
        request = request.header(reqwest::header::COOKIE, header);
    }
    let response = request.send().map_err(|error| error.to_string())?;
    if let Some(jar) = cookie_jar && let Ok(mut jar) = jar.lock() {
        jar.store_from_headers(response.url().as_str(), response.headers());
    }
    let response = response.error_for_status().map_err(|error| error.to_string())?;
    if response.content_length().is_some_and(|length| length > MAX_ICON_BYTES as u64) {
        return Err("icon response exceeds byte limit".into());
    }
    let bytes = read_bounded(response, cancelled)?;
    if cookie_jar.is_none() && let Some(dir) = cache_dir {
        crate::loading::cache_fetched_bytes(url, dir, bytes.clone());
    }
    Ok(Arc::new(bytes))
}

fn load_icon(url: &str, cache_dir: Option<&str>, cookie_jar: Option<IconCookieJar>, cancelled: &Arc<AtomicBool>) -> Result<BrowserIcon, String> {
    let bypass_cache = cookie_jar.is_some();
    let cache_dir = cache_dir.map(str::to_string);
    let cancelled = cancelled.clone();
    let loader = move |url: &str| {
        let bytes = fetch_icon_bytes(url, cache_dir.as_deref(), cookie_jar.as_ref(), &cancelled)?;
        decode_icon_bytes(bytes)
    };
    let decoded = if bypass_cache { loader(url) }
        else { crate::images::cache::cached_decoded_image_result(url, Some(&loader)) };
    icon_from_decoded(decoded?)
}

fn decode_icon_bytes(bytes: Arc<Vec<u8>>) -> Result<crate::html::DecodedImage, String> {
    match webmedia::bitmap::dimensions(&bytes) {
        Ok((width, height)) => {
            validate_dimensions(width, height)?;
            crate::images::decode_image_bytes_arc_result(bytes)
        }
        Err(error) => {
            let decoded = crate::images::decode_image_bytes_arc_result(bytes)?;
            if matches!(&decoded, crate::html::DecodedImage::Svg(..) | crate::html::DecodedImage::SvgDocument(..)) {
                Ok(decoded)
            } else {
                Err(format!("icon raster metadata preflight failed: {error}"))
            }
        }
    }
}

fn icon_from_decoded(decoded: crate::html::DecodedImage) -> Result<BrowserIcon, String> {
    use crate::html::DecodedImage;
    let (pixels, width, height) = match decoded {
        DecodedImage::Svg(source, _, _) => {
            let doc = crate::svg::parse_svg_document(&source).map_err(|error| format!("icon SVG: {error:?}"))?;
            return icon_from_decoded(DecodedImage::SvgDocument(Arc::new(doc), 0.0, 0.0));
        }
        DecodedImage::SvgDocument(doc, _, _) => {
            let intrinsic = crate::svg::geometry::intrinsic_size(&doc).unwrap_or((SVG_ICON_SIZE as f32, SVG_ICON_SIZE as f32));
            let pixels = crate::svg::rasterize_svg_document_to_rgba(&doc, SVG_ICON_SIZE, SVG_ICON_SIZE,
                intrinsic, crate::types::Color::BLACK, Some(crate::types::Color::BLACK), None)
                .ok_or("icon SVG rasterization failed")?;
            (Arc::new(pixels), SVG_ICON_SIZE, SVG_ICON_SIZE)
        }
        decoded => crate::images::decoded_image_pixels_arc(decoded).ok_or("icon has no pixels")?,
    };
    BrowserIcon::from_premultiplied(pixels, width, height)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn rgba_validation_and_alpha_buffers() {
        assert!(BrowserIcon::from_rgba(Arc::new(vec![]), 0, 0).is_err());
        assert!(BrowserIcon::from_rgba(Arc::new(vec![0; 3]), 1, 1).is_err());
        assert!(BrowserIcon::from_rgba(Arc::new(vec![]), u32::MAX, u32::MAX).is_err());
        let icon = BrowserIcon::from_rgba(Arc::new(vec![200, 100, 50, 128]), 1, 1).unwrap();
        assert_eq!(icon.pixels().as_slice(), &[200, 100, 50, 128]);
        assert_eq!(icon.paint_pixels().as_slice(), &[100, 50, 25, 128]);
        let decoded = BrowserIcon::from_premultiplied(icon.paint_pixels().clone(), 1, 1).unwrap();
        assert!(Arc::ptr_eq(decoded.paint_pixels(), icon.paint_pixels()));
        assert!(decoded.pixels()[0] > decoded.paint_pixels()[0]);
    }

    #[test]
    fn discovery_ranks_tokens_media_and_last_tree_order() {
        let doc = crate::parse_html_with_base(
            "<head><link rel='shortcut ICON' href='first.png' sizes='16x16'>\
             <link rel=icon href='second.png' sizes='32X32'>\
             <link rel=icon href='large.png' sizes='128x128'>\
             <link rel=icon href='print.png' sizes='16x16' media=print>\
             <link rel=apple-touch-icon href='touch.png'></head>\
             <body><link rel=icon href='body.png'></body>",
            "https://example.test/assets/page.html",
        );
        let urls: Vec<_> = icon_candidates(&doc, "https://example.test/page", (800.0, 600.0))
            .into_iter().map(|candidate| candidate.url).collect();
        assert_eq!(urls, vec!["https://example.test/assets/second.png",
            "https://example.test/assets/first.png", "https://example.test/assets/large.png"]);
    }

    #[test]
    fn fallback_uses_navigation_origin_only_without_usable_links() {
        let doc = crate::parse_html_with_base("<link rel=icon href='javascript:bad'>", "https://cdn.test/assets/");
        assert_eq!(icon_candidates(&doc, "https://page.test/path", (800.0, 600.0)),
            vec![IconCandidate { url: "https://page.test/favicon.ico".into() }]);
        assert!(icon_candidates(&doc, "/tmp/page.html", (800.0, 600.0)).is_empty());
    }

    #[test]
    fn remote_documents_reject_local_icons_even_with_file_base() {
        let current_url = "https://page.test/path";
        let fallback = vec![IconCandidate { url: "https://page.test/favicon.ico".into() }];
        let mut doc = crate::parse_html_with_base(
            "<head><link rel=icon href='file:///private/icon.png'></head>", current_url);
        assert_eq!(icon_candidates(&doc, current_url, (800.0, 600.0)), fallback);
        doc = crate::parse_html_with_base(
            "<head><link rel=icon href='icon.png'></head>", current_url);
        doc.base_url = "file:///private/".into();
        assert_eq!(icon_candidates(&doc, current_url, (800.0, 600.0)), fallback);
        doc.base_url = "/private/".into();
        assert_eq!(icon_candidates(&doc, current_url, (800.0, 600.0)), fallback);
        let data_url = "data:image/png;base64,aA==";
        doc = crate::parse_html_with_base(
            &format!("<head><link rel=icon href='{data_url}'></head>"), current_url);
        doc.base_url = "file:///private/".into();
        assert_eq!(icon_candidates(&doc, current_url, (800.0, 600.0)),
            vec![IconCandidate { url: data_url.into() }]);
    }

    #[test]
    fn stale_receiver_cannot_commit_after_reset() {
        let mut loader = PageIconLoader::default();
        let (sender, receiver) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        loader.receiver = Some(receiver);
        loader.cancelled = Some(cancelled.clone());
        sender.send(Some(BrowserIcon::from_rgba(Arc::new(vec![255; 4]), 1, 1).unwrap())).unwrap();
        loader.reset();
        assert!(cancelled.load(Ordering::Acquire));
        assert!(!loader.poll());
        assert!(loader.icon().is_none());
    }

    #[test]
    fn refresh_reports_icon_removal_even_without_worker_result() {
        let doc = crate::parse_html_with_base("<head></head>", "/tmp/icon-removal.html");
        let options = PageLoadOptions::default();
        let wake: IconWake = Arc::new(|| {});
        let mut loader = PageIconLoader::default();
        loader.icon = Some(BrowserIcon::from_rgba(Arc::new(vec![255; 4]), 1, 1).unwrap());
        assert!(loader.refresh_with_url(&doc, "/tmp/icon-removal.html", &options,
            (800.0, 600.0), wake.clone()));
        assert!(loader.icon().is_none());
        assert!(!loader.poll());
        assert!(!loader.refresh(&doc, &options, (800.0, 600.0), wake));
    }

    #[test]
    fn raster_metadata_preflight_rejects_excessive_pixel_count() {
        let image = image::DynamicImage::ImageRgba8(image::RgbaImage::new(1025, 1024));
        let mut encoded = Cursor::new(Vec::new());
        image.write_to(&mut encoded, image::ImageFormat::Png).unwrap();
        let error = decode_icon_bytes(Arc::new(encoded.into_inner())).err().unwrap();
        assert!(error.contains("icon dimensions exceed limits"));
    }

    #[test]
    fn cookie_jar_bypasses_decoded_cache_without_replacing_shared_entry() {
        let url = "data:image/svg+xml,%3Csvg%20xmlns='http://www.w3.org/2000/svg'%20viewBox='0%200%2016%2016'%20id='cookie-cache-isolation'%3E%3Crect%20width='16'%20height='16'%20fill='red'/%3E%3C/svg%3E";
        let seed = |_: &str| Ok(crate::html::DecodedImage::Raster(Arc::new(vec![0, 0, 255, 255]), 1, 1));
        crate::images::cache::cached_decoded_image_result(url, Some(&seed)).unwrap();
        let cancelled = Arc::new(AtomicBool::new(false));
        let jar = Arc::new(std::sync::Mutex::new(crate::loading::CookieJar::default()));
        let authenticated = load_icon(url, None, Some(jar), &cancelled).unwrap();
        assert_eq!((authenticated.width(), authenticated.height()), (32, 32));
        let anonymous = load_icon(url, None, None, &cancelled).unwrap();
        assert_eq!((anonymous.width(), anonymous.height()), (1, 1));
        assert_eq!(anonymous.pixels().as_slice(), &[0, 0, 255, 255]);
    }

    #[test]
    fn byte_limits_and_svg_data_url() {
        let cancelled = Arc::new(AtomicBool::new(false));
        assert!(read_bounded(Cursor::new(vec![0; MAX_ICON_BYTES + 1]), &cancelled).is_err());
        let icon = load_icon("data:image/svg+xml,%3Csvg%20xmlns='http://www.w3.org/2000/svg'%20viewBox='0%200%2016%2016'%3E%3Crect%20width='16'%20height='16'%20fill='red'/%3E%3C/svg%3E", None, None, &cancelled).unwrap();
        assert_eq!((icon.width(), icon.height()), (32, 32));
        assert!(icon.pixels().chunks_exact(4).any(|pixel| pixel[0] == 255 && pixel[3] == 255));
    }

    #[test]
    fn png_and_ico_use_the_common_decoder() {
        for format in [image::ImageFormat::Png, image::ImageFormat::Ico] {
            let pixels = image::RgbaImage::from_raw(2, 1,
                vec![200, 100, 50, 128, 10, 20, 30, 255]).unwrap();
            let mut encoded = Cursor::new(Vec::new());
            image::DynamicImage::ImageRgba8(pixels).write_to(&mut encoded, format).unwrap();
            let decoded = decode_icon_bytes(Arc::new(encoded.into_inner())).unwrap();
            let icon = icon_from_decoded(decoded).unwrap();
            assert_eq!((icon.width(), icon.height()), (2, 1));
            assert_eq!(icon.paint_pixels().as_slice(), &[100, 50, 25, 128, 10, 20, 30, 255]);
            assert_eq!(icon.pixels()[3], 128);
        }
    }

    #[test]
    fn worker_tries_next_candidate_and_refresh_does_not_enqueue_again() {
        let doc = crate::parse_html_with_base(
            "<link rel=icon href=\"data:image/svg+xml,%3Csvg%20xmlns='http://www.w3.org/2000/svg'%20viewBox='0%200%2016%2016'%3E%3Crect%20width='16'%20height='16'%20fill='blue'/%3E%3C/svg%3E\">\
             <link rel=icon href='data:image/png,invalid'>",
            "https://icon-worker.test/page",
        );
        let (sender, receiver) = mpsc::channel();
        let wake: IconWake = Arc::new(move || { let _ = sender.send(()); });
        let mut loader = PageIconLoader::default();
        loader.refresh(&doc, &PageLoadOptions::default(), (800.0, 600.0), wake.clone());
        receiver.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert!(loader.poll());
        assert_eq!(loader.icon().unwrap().width(), 32);
        loader.refresh(&doc, &PageLoadOptions::default(), (800.0, 600.0), wake);
        assert!(loader.receiver.is_none());
        assert!(!loader.poll());
        assert!(receiver.try_recv().is_err());
    }
}
