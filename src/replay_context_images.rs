use std::{
    cell::RefCell,
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Weak, mpsc},
    time::{Duration, Instant},
};

use reqwest::{Url, header::HeaderValue};

use crate::{Document, Renderer, dom::events::DomEvent, html::DecodedImage,
    types::image_request::ImageRequestAvailability};

use super::canvas::{HttpImageResponse, request_image_response};

const MAX_RETAINED_RASTER_BYTES: usize = 16 * 1024 * 1024;
const MAX_RETAINED_RASTERS: usize = 32;
const REVALIDATION_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone)]
struct CachedRaster {
    url: Url,
    decoded: DecodedImage,
    validator: HeaderValue,
    generation: u8,
}

#[derive(Default)]
struct NavigationImages {
    generation: u8,
    entries: VecDeque<CachedRaster>,
}

thread_local! {
    static NAVIGATION_IMAGES: RefCell<Option<NavigationImages>> = const { RefCell::new(None) };
}

/// Keep validated pixels alive across a single renderer's document replacements.
pub(in crate::replay_runner) struct NavigationImageCache(Option<NavigationImages>);

impl NavigationImageCache {
    pub(in crate::replay_runner) fn enter() -> Self {
        Self(NAVIGATION_IMAGES.with(|slot| slot.replace(Some(NavigationImages::default()))))
    }

    pub(in crate::replay_runner) fn navigate(&self) {
        NAVIGATION_IMAGES.with_borrow_mut(|images| {
            if let Some(images) = images { images.generation += 1; }
        });
    }

    fn previous(url: &Url) -> Option<CachedRaster> {
        NAVIGATION_IMAGES.with_borrow(|images| {
            let images = images.as_ref()?;
            images.entries.iter().find(|entry| entry.url == *url && entry.generation < images.generation).cloned()
        })
    }

    fn store(url: Url, decoded: &DecodedImage, validator: Option<HeaderValue>) {
        NAVIGATION_IMAGES.with_borrow_mut(|images| {
            let Some(images) = images else { return; };
            images.entries.retain(|entry| entry.url != url);
            let Some(validator) = validator else { return; };
            let DecodedImage::Raster(pixels, ..) = decoded else { return; };
            if pixels.len() > MAX_RETAINED_RASTER_BYTES { return; }
            images.entries.push_back(CachedRaster { url, decoded: decoded.clone(), validator,
                generation: images.generation });
            let retained_bytes = |entry: &CachedRaster| match &entry.decoded {
                DecodedImage::Raster(pixels, ..) => pixels.len(),
                _ => 0,
            };
            let mut bytes: usize = images.entries.iter().map(retained_bytes).sum();
            while images.entries.len() > MAX_RETAINED_RASTERS || bytes > MAX_RETAINED_RASTER_BYTES {
                bytes -= retained_bytes(&images.entries.pop_front().unwrap());
            }
        });
    }
}

impl Drop for NavigationImageCache {
    fn drop(&mut self) {
        NAVIGATION_IMAGES.with(|slot| slot.replace(self.0.take()));
    }
}

#[derive(Clone, Debug)]
struct Response {
    url: Arc<str>,
    origin_clean: bool,
    raster: Option<RasterResponse>,
}

impl Response {
    fn available_raster(&self, request_origin: &str, orientation_none: bool) -> Option<DecodedImage> {
        let mut raster = self.raster.as_ref()?.decoded(request_origin)?;
        if self.origin_clean && orientation_none
            && let DecodedImage::Raster(pixels, ..) = &raster
            && let Some((stored, width, height)) = crate::images::unoriented_raster(pixels)
        {
            raster = DecodedImage::Raster(stored, width, height);
        }
        Some(raster)
    }
}

#[derive(Clone, Debug)]
struct RasterResponse {
    pixels: Weak<Vec<u8>>,
    width: u32,
    height: u32,
    request_origin: Arc<str>,
}

impl RasterResponse {
    fn new(decoded: &DecodedImage, request_origin: &str) -> Option<Self> {
        let DecodedImage::Raster(pixels, width, height) = decoded else { return None; };
        Some(Self {
            pixels: Arc::downgrade(pixels), width: *width, height: *height,
            request_origin: Arc::from(request_origin),
        })
    }

    fn decoded(&self, request_origin: &str) -> Option<DecodedImage> {
        if self.request_origin.as_ref() != request_origin { return None; }
        Some(DecodedImage::Raster(self.pixels.upgrade()?, self.width, self.height))
    }
}

#[derive(Default)]
pub(super) struct HtmlImageLoads {
    queued: BTreeMap<u32, Request>,
    responses: BTreeMap<String, Response>,
}

enum Request {
    Authored,
    SrcChanged(String),
    Available(String),
    Revalidating {
        src: String,
        url: Url,
        deadline: Instant,
        reply: mpsc::Receiver<Option<HostedImage>>,
    },
}

struct HostedImage {
    decoded: DecodedImage,
    response: Response,
    validator: Option<HeaderValue>,
}

pub(super) fn has_authored_source(document: &Document, id: u32) -> bool {
    authored_image(document, id).is_some()
}

fn authored_image(document: &Document, id: u32) -> Option<&crate::types::WebCore> {
    document.get_node(id).or_else(|| document.find_webcore(id)).filter(|node| {
        node.namespaces.namespace() == &crate::types::Namespace::Html
            && (!node.resolved_src.is_empty() || node.attributes.contains_key("src")
                || node.attributes.contains_key("srcset"))
    })
}

fn emit_completion(doc: &mut Document, id: u32, connected: bool, kind: &str, detached: &mut Vec<DomEvent>) {
    let mut event = DomEvent::new(kind, id);
    if connected {
        doc.dispatch_dom_event(&mut event);
    } else {
        // A window capture listener cannot see a disconnected image.
        let mut cursor = id;
        while cursor != 0 {
            event.composed_path.push(cursor);
            cursor = doc.parent_node(cursor);
        }
        detached.push(event);
    }
}

pub(super) fn source(document: &Document, id: u32, name: &str) -> Option<String> {
    if !name.eq_ignore_ascii_case("src") || document.tag_name(id) != Some("img")
        || document.namespace_uri(id).as_deref() != Some("http://www.w3.org/1999/xhtml")
    {
        return None;
    }
    document.get_attribute(id, "src")
}

fn can_reuse_plain_src(document: &Document, id: u32) -> bool {
    let Some(node) = document.find_webcore(id) else { return false; };
    node.tag == "img" && node.namespaces.namespace() == &crate::types::Namespace::Html
        && !node.attributes.contains_key("crossorigin") && !node.attributes.contains_key("srcset")
        && document.tag_name(document.parent_node(id)) != Some("picture")
}

fn waits_for_window_load(document: &Document, id: u32) -> bool {
    !document.get_attribute(id, "loading").is_some_and(|value| value.eq_ignore_ascii_case("lazy"))
}

impl HtmlImageLoads {
    pub(super) fn queue_authored_images(&mut self, document: &Document) {
        for id in document.get_elements_by_tag_name("img") {
            if has_authored_source(document, id) {
                self.queued.entry(id).or_insert(Request::Authored);
            }
        }
    }

    pub(super) fn changed(
        &mut self, document: &mut Document, id: u32,
        before: Option<String>, after: Option<String>, owner_origin: Option<&str>,
        wake: impl FnOnce() -> mpsc::SyncSender<()>,
    ) {
        if before == after { return; }
        if let Some(src) = after {
            let request = match owner_origin {
                Some(origin) if self.install_available_raster(document, id, &src, origin) => Request::Available(src),
                Some(origin) => self.revalidate(document, id, &src, origin, wake)
                    .unwrap_or(Request::SrcChanged(src)),
                None => Request::SrcChanged(src),
            };
            self.queued.insert(id, request);
        } else {
            self.queued.remove(&id);
        }
    }

    fn revalidate(
        &self, document: &mut Document, id: u32, src: &str, origin: &str,
        wake: impl FnOnce() -> mpsc::SyncSender<()>,
    ) -> Option<Request> {
        if !can_reuse_plain_src(document, id) { return None; }
        let requested = crate::images::resolve_url(src, &document.base_url);
        let url = Url::parse(&requested).ok().filter(crate::replay_runner::is_wpt_http_url)?;
        if url.origin().ascii_serialization() != origin { return None; }
        let cached = NavigationImageCache::previous(&url)?;
        let node = document.find_webcore_for_layout_mut(id)?;
        let response = Response { url: Arc::from(url.as_str()), origin_clean: true,
            raster: RasterResponse::new(&cached.decoded, origin) };
        let decoded = response.available_raster(origin, node.style.rare().image_orientation_none)?;
        node.image_source_density = 1.0;
        install_decoded(node, &requested, decoded, Some(&response));
        dirty_image(node);

        let wake = wake();
        let (sender, reply) = mpsc::channel();
        let deadline = Instant::now() + REVALIDATION_TIMEOUT;
        let origin = origin.to_owned();
        let worker_url = url.clone();
        crate::spawn_image_resource_task(move || {
            if sender.send(fetch_hosted_image(worker_url, &origin, Some(cached))).is_ok() {
                let _ = wake.try_send(());
            }
        });
        Some(Request::Revalidating { src: src.to_owned(), url, deadline, reply })
    }

    /// Admit an already complete plain src response synchronously.
    /// The queued completion retains the ordinary load-event turn.
    fn install_available_raster(&self, document: &mut Document, id: u32, src: &str, owner_origin: &str) -> bool {
        if !can_reuse_plain_src(document, id) { return false; }
        let requested = crate::images::resolve_url(src, &document.base_url);
        let Some(response) = self.responses.get(&requested) else { return false; };
        let Some(node) = document.find_webcore_for_layout_mut(id) else { return false; };
        let Some(decoded) = response.available_raster(owner_origin, node.style.rare().image_orientation_none)
            else { return false; };
        node.image_source_density = 1.0;
        install_decoded(node, &requested, decoded, Some(response));
        dirty_image(node);
        true
    }

    /// Publish the exact available response to a projected SVG image,
    /// so ordinary SVG paint and Canvas read the same resource.
    pub(super) fn install_available_svg_raster(&self, document: &mut Document, id: u32, owner_origin: &str) {
        if document.get_attribute(id, "crossorigin").is_some() { return; }
        let Some((owner, href, _)) = document.svg_canvas_image_source(id) else { return; };
        let base = owner.resource_base.as_deref().unwrap_or(&document.base_url);
        let requested = crate::images::resolve_url(href, base);
        let Some(response) = self.responses.get(&requested) else { return; };
        let Some(decoded) = response.available_raster(owner_origin, false) else { return; };
        document.attach_svg_available_raster(id, &requested, decoded, response.origin_clean);
    }

    pub(super) fn response(&self, requested: &str) -> Option<(&str, bool)> {
        self.responses.get(requested).map(|response| (response.url.as_ref(), response.origin_clean))
    }

    pub(super) fn has_eager_request(&self, document: &Document) -> bool {
        self.queued.keys().any(|&id| waits_for_window_load(document, id))
    }

    pub(super) fn earliest_deadline(&self, document: &Document, eager_only: bool) -> Option<Instant> {
        self.queued.iter().filter_map(|(&id, request)| match request {
            Request::Revalidating { deadline, .. } if !eager_only || waits_for_window_load(document, id) => Some(*deadline),
            _ => None,
        }).min()
    }

    pub(super) fn is_revalidating(&self, id: u32) -> bool {
        matches!(self.queued.get(&id), Some(Request::Revalidating { .. }))
    }

    pub(super) fn complete_pending(&mut self, doc: &mut Document, renderer: Option<&mut Renderer>,
        page_url: &str, before_window_load: bool) -> Vec<DomEvent>
    {
        let mut detached_events = Vec::new();
        let mut invalidate = false;
        for (id, request) in std::mem::take(&mut self.queued) {
            if before_window_load && !waits_for_window_load(doc, id) {
                self.queued.insert(id, request);
                continue;
            }
            let connected = doc.is_connected(id);
            let (requested, loaded, revalidated) = match request {
                Request::Available(src) => {
                    if source(doc, id, "src").as_deref() != Some(src.as_str()) { continue; }
                    if can_reuse_plain_src(doc, id) {
                        emit_completion(doc, id, connected, "load", &mut detached_events);
                        invalidate |= connected;
                        continue;
                    }
                    self.load_source(doc, id, src, &doc.base_url, page_url)
                }
                Request::Authored => {
                    let Some(node) = authored_image(doc, id) else { continue };
                    let kind = match node.native_image_current_state() {
                        ImageRequestAvailability::Complete if node.native_image_complete() => Some("load"),
                        ImageRequestAvailability::Broken if node.native_image_complete() => Some("error"),
                        _ => None,
                    };
                    if let Some(kind) = kind {
                        emit_completion(doc, id, connected, kind, &mut detached_events);
                        continue;
                    }
                    if node.resolved_src.is_empty() {
                        self.load_source(doc, id, source(doc, id, "src").unwrap_or_default(), &doc.base_url, page_url)
                    } else {
                        self.load_source(doc, id, node.resolved_src.clone(), "", page_url)
                    }
                }
                Request::SrcChanged(src) => {
                    if source(doc, id, "src").as_deref() != Some(src.as_str()) { continue; }
                    self.load_source(doc, id, src, &doc.base_url, page_url)
                }
                Request::Revalidating { src, url, deadline, reply } => {
                    if source(doc, id, "src").as_deref() != Some(src.as_str()) { continue; }
                    let loaded = match reply.try_recv() {
                        Ok(loaded) => loaded,
                        Err(mpsc::TryRecvError::Empty) if Instant::now() < deadline => {
                            self.queued.insert(id, Request::Revalidating { src, url, deadline, reply });
                            continue;
                        }
                        Err(_) => None,
                    };
                    let requested = crate::images::resolve_url(&src, &doc.base_url);
                    if !can_reuse_plain_src(doc, id) || Url::parse(&requested).ok().as_ref() != Some(&url) {
                        self.load_source(doc, id, src, &doc.base_url, page_url)
                    } else {
                        (requested, Self::retain_hosted_image(url, loaded, true), true)
                    }
                }
            };
            let reusable = can_reuse_plain_src(doc, id);
            let Some(node) = doc.find_webcore_for_layout_mut(id) else { continue };
            let kind = if let Some((decoded, response)) = loaded {
                crate::images::cache::publish_decoded_image(&requested, decoded.clone());
                let decoded = response.as_ref().and_then(|response| {
                    let origin = response.raster.as_ref()?.request_origin.as_ref();
                    (revalidated && node.style.rare().image_orientation_none)
                        .then(|| response.available_raster(origin, true)).flatten()
                }).unwrap_or(decoded);
                install_decoded(node, &requested, decoded, response.as_ref());
                if let Some(mut response) = response {
                    if !reusable { response.raster = None; }
                    self.responses.insert(requested.clone(), response);
                }
                "load"
            } else {
                node.begin_native_image_request(&requested);
                node.resolved_src.clone_from(&requested);
                self.responses.remove(&requested);
                if revalidated && node.native_image_current_source() == requested {
                    node.clear_native_image_payload();
                }
                if requested.is_empty() { node.clear_native_image_payload(); }
                else { node.fail_native_image_request(&requested); }
                node.image_load_failed = true;
                "error"
            };
            dirty_image(node);
            invalidate |= connected;
            emit_completion(doc, id, connected, kind, &mut detached_events);
        }
        if invalidate && let Some(renderer) = renderer {
            renderer.invalidate_display_list();
        }
        detached_events
    }

    fn load_source(&self, doc: &Document, id: u32, src: String, base: &str, page_url: &str)
        -> (String, Option<(DecodedImage, Option<Response>)>, bool)
    {
        let requested = if src.trim().is_empty() { String::new() }
            else { crate::images::resolve_url(&src, base) };
        let loaded = self.load(&src, &requested, base, page_url, can_reuse_plain_src(doc, id));
        (requested, loaded, false)
    }

    fn load(&self, src: &str, requested: &str, base: &str, page_url: &str, reusable: bool)
        -> Option<(DecodedImage, Option<Response>)>
    {
        if requested.is_empty() { return None; }
        if let Ok(url) = Url::parse(requested)
            && crate::replay_runner::is_wpt_http_url(&url)
        {
            // A served page uses its own HTTP origin. Local replay still uses
            // the file/data resource policy and cannot initiate HTTP loads.
            let page = reqwest::Url::parse(page_url).ok().filter(crate::replay_runner::is_wpt_http_url)?;
            let origin = page.origin().ascii_serialization();
            if let Some(response) = self.responses.get(requested) {
                if reusable && let Some(decoded) = response.available_raster(&origin, false) {
                    return Some((decoded, Some(response.clone())));
                }
                if response.raster.is_none()
                    && let Some(decoded) = crate::cached_decoded_image_ready(requested)
                    && !matches!(decoded, DecodedImage::Raster(..))
                {
                    return Some((decoded, Some(response.clone())));
                }
            }
            let loaded = fetch_hosted_image(url.clone(), &origin, None);
            let retain = reusable && url.origin().ascii_serialization() == origin;
            return Self::retain_hosted_image(url, loaded, retain);
        }
        if requested.starts_with("data:") || !requested.contains("://") {
            let decoded = crate::cached_decoded_image_ready(requested)
                .or_else(|| crate::images::load_decoded_image_from_src(src, base))?;
            return Some((decoded, None));
        }
        None
    }

    fn retain_hosted_image(url: Url, loaded: Option<HostedImage>, retain: bool)
        -> Option<(DecodedImage, Option<Response>)>
    {
        if retain {
            if let Some(image) = &loaded {
                NavigationImageCache::store(url, &image.decoded, image.validator.clone());
            } else {
                NAVIGATION_IMAGES.with_borrow_mut(|images| {
                    if let Some(images) = images { images.entries.retain(|entry| entry.url != url); }
                });
            }
        }
        let image = loaded?;
        Some((image.decoded, Some(image.response)))
    }
}

fn fetch_hosted_image(url: Url, origin: &str, cached: Option<CachedRaster>) -> Option<HostedImage> {
    let received = request_image_response(url.clone(), Some(origin), cached.as_ref().map(|image| &image.validator))?;
    let (decoded, final_url, origin_clean, validator) = match received {
        HttpImageResponse::Downloaded { bytes, url: final_url, origin_clean, validator } => {
            let decoded = crate::images::decode_image_bytes_ex(&bytes)?;
            (crate::images::svg_image_fragment(decoded, url.as_str()), final_url, origin_clean, validator)
        }
        HttpImageResponse::NotModified { validator } => (cached?.decoded, url, true, validator),
    };
    let raster = RasterResponse::new(&decoded, origin);
    let response = Response { url: Arc::from(final_url.as_str()), origin_clean, raster };
    Some(HostedImage { decoded, response, validator })
}

fn install_decoded(node: &mut crate::types::WebCore, requested: &str, decoded: DecodedImage, response: Option<&Response>) {
    node.begin_native_image_request(requested);
    node.resolved_src.clear();
    node.resolved_src.push_str(requested);
    crate::images::set_decoded_image_on_node(node, decoded);
    if let Some(response) = response {
        node.record_native_image_response(requested, response.url.clone(), response.origin_clean);
    }
}

fn dirty_image(node: &mut crate::types::WebCore) {
    node.layout.paint_dirty = true;
    node.layout.layout_dirty = true;
    node.layout.intrinsic_dirty = true;
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER: &str = "http://doc.example.test";
    const REMOTE: &str = "http://cdn.example.test/raster.png";
    const GREEN: [u8; 4] = [0, 128, 0, 255];

    fn insert_response(images: &mut HtmlImageLoads) -> DecodedImage {
        let decoded = DecodedImage::Raster(Arc::new(GREEN.to_vec()), 1, 1);
        images.responses.insert(REMOTE.into(), Response {
            url: Arc::from(REMOTE), origin_clean: false, raster: RasterResponse::new(&decoded, OWNER),
        });
        decoded
    }

    #[test]
    #[ignore = "requires a loopback HTTP listener"]
    fn replay_raster_paints_while_navigation_image_revalidates() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let resource = format!("{origin}/image.png");
        let (conditional_sent, conditional_received) = mpsc::channel();
        let (allow_response, wait_for_preview) = mpsc::channel();
        let server = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut requests = 0;
            while requests < 2 && Instant::now() < deadline {
                let mut stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    Err(error) => panic!("HTTP fixture accept: {error}"),
                };
                stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                let mut reader = BufReader::new(&stream);
                let mut request = String::new();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" { break; }
                    request.push_str(&line);
                }
                assert!(request.starts_with("GET /image.png HTTP/1.1"));
                let conditional = request.lines().find_map(|header| {
                    let (name, value) = header.split_once(':')?;
                    name.eq_ignore_ascii_case("If-None-Match").then(|| value.trim())
                });
                if requests == 0 {
                    assert_eq!(conditional, None);
                    let mut pixmap = tiny_skia::Pixmap::new(1, 1).unwrap();
                    pixmap.data_mut().copy_from_slice(&GREEN);
                    let body = pixmap.encode_png().unwrap();
                    write!(stream, "HTTP/1.1 200 OK\r\nCache-Control: max-age=0\r\nETag: \"green\"\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
                    stream.write_all(&body).unwrap();
                } else {
                    assert_eq!(conditional, Some("\"green\""));
                    conditional_sent.send(()).unwrap();
                    wait_for_preview.recv_timeout(Duration::from_secs(3)).unwrap();
                    write!(stream, "HTTP/1.1 304 Not Modified\r\nConnection: close\r\n\r\n").unwrap();
                }
                requests += 1;
            }
            assert_eq!(requests, 2);
        });

        let cache = NavigationImageCache::enter();
        let page = format!("{origin}/page.html");
        let (wake_sender, wake) = mpsc::sync_channel(1);
        let initial = {
            let mut doc = crate::html::parse_html_with_base("<img id='image'>", &page);
            let image = doc.get_element_by_id("image").unwrap();
            let mut images = HtmlImageLoads::default();
            doc.set_attribute(image, "src", &resource);
            images.changed(&mut doc, image, None, Some(resource.clone()), Some(&origin), || unreachable!());
            images.complete_pending(&mut doc, None, &page, false);
            assert!(doc.image_complete(image).unwrap());
            Arc::downgrade(doc.get_node(image).unwrap().image_data.as_ref().unwrap())
        };
        cache.navigate();

        let mut doc = crate::html::parse_html_with_base(
            "<img id='image'><canvas id='output' width='1' height='1'></canvas>", &page);
        let image = doc.get_element_by_id("image").unwrap();
        let canvas = doc.get_element_by_id("output").unwrap();
        let mut images = HtmlImageLoads::default();
        doc.set_attribute(image, "src", &resource);
        images.changed(&mut doc, image, None, Some(resource.clone()), Some(&origin), || wake_sender);
        conditional_received.recv_timeout(Duration::from_secs(3)).unwrap();
        images.complete_pending(&mut doc, None, &page, false);
        assert!(images.is_revalidating(image));
        assert_eq!(doc.image_natural_size(image), (1, 1));
        assert!(doc.get_context_2d(canvas));
        assert_eq!(doc.canvas_draw_image(canvas, image, &[0.0, 0.0]), Some(()));
        assert_eq!(&doc.get_node(canvas).unwrap().image_data.as_ref().unwrap()[..4], &GREEN);

        allow_response.send(()).unwrap();
        wake.recv_timeout(Duration::from_secs(3)).unwrap();
        images.complete_pending(&mut doc, None, &page, false);
        assert!(!images.is_revalidating(image));
        assert!(doc.image_complete(image).unwrap());
        assert!(Arc::ptr_eq(doc.get_node(image).unwrap().image_data.as_ref().unwrap(), &initial.upgrade().unwrap()));
        server.join().unwrap();
    }

    #[test]
    fn draw_image_after_src_change_uses_its_available_response_and_taints_readback() {
        let mut doc = crate::html::parse_html_with_base(
            "<svg><foreignObject width='30' height='30'>
                <img id='source' src='before.png'/>
            </foreignObject></svg><canvas id='output' width='1' height='1'></canvas>",
            "http://doc.example.test/",
        );
        let image = doc.get_element_by_id("source").unwrap();
        let canvas = doc.get_element_by_id("output").unwrap();
        let mut images = HtmlImageLoads::default();
        let red = [255, 0, 0, 255];
        let previous = doc.find_webcore_for_layout_mut(image).unwrap();
        previous.image_source_density = 2.0;
        install_decoded(previous, "http://doc.example.test/before.png",
            DecodedImage::Raster(Arc::new(red.repeat(2)), 2, 1), None);
        assert_eq!(&doc.get_node(image).unwrap().image_data.as_ref().unwrap()[..4], &red);
        let retained_response = insert_response(&mut images);
        doc.set_attribute(image, "src", REMOTE);
        images.changed(&mut doc, image, Some("before.png".into()), Some(REMOTE.into()), Some(OWNER), || unreachable!());
        assert!(matches!(images.queued.get(&image), Some(Request::Available(_))));
        assert!(doc.get_node(image).unwrap().native_image_complete());
        assert_eq!(doc.image_natural_size(image), (1, 1));
        assert_eq!(doc.canvas_draw_image(canvas, image, &[0.0, 0.0]), Some(()));
        assert_eq!(&doc.get_node(canvas).unwrap().image_data.as_ref().unwrap()[..4], &GREEN);
        assert_eq!(doc.canvas_to_data_url_checked(canvas, "image/png", None), Err("SecurityError"));

        images.complete_pending(&mut doc, None, OWNER, false);
        assert!(images.queued.is_empty());
        let cold = "http://cdn.example.test/not-ready.png";
        doc.set_attribute(image, "src", cold);
        images.changed(&mut doc, image, Some(REMOTE.into()), Some(cold.into()), Some(OWNER), || unreachable!());
        assert!(matches!(images.queued.get(&image), Some(Request::SrcChanged(_))));
        assert_eq!(doc.get_node(image).unwrap().native_image_current_source(), REMOTE);
        drop(retained_response);
    }

    #[test]
    fn svg_canvas_source_uses_its_actual_owners_available_raster() {
        let mut doc = crate::html::parse_html_with_base(
            "<svg><image id='source' href='before.png'/></svg>
             <canvas id='output' width='1' height='1'></canvas>",
            "http://doc.example.test/",
        );
        let source = doc.get_element_by_id("source").unwrap();
        let output = doc.get_element_by_id("output").unwrap();
        let mut images = HtmlImageLoads::default();
        let retained_response = insert_response(&mut images);
        doc.set_attribute(source, "href", REMOTE);
        images.install_available_svg_raster(&mut doc, source, "http://unrelated.example.test");
        let (owner, _, _) = doc.svg_canvas_image_source(source).unwrap();
        assert!(!owner.external_images.contains_key(REMOTE));
        images.install_available_svg_raster(&mut doc, source, OWNER);
        assert_eq!(doc.canvas_draw_image(output, source, &[0.0, 0.0]), Some(()));
        assert_eq!(&doc.get_node(output).unwrap().image_data.as_ref().unwrap()[..4], &GREEN);
        assert_eq!(doc.canvas_to_data_url_checked(output, "image/png", None), Err("SecurityError"));
        drop(retained_response);
    }

    #[test]
    fn available_source_uses_the_current_base_for_each_mutation() {
        let mut doc = crate::html::parse_html_with_base(
            "<img id='source' src='old.png'>", "http://doc.example.test/old/",
        );
        let image = doc.get_element_by_id("source").unwrap();
        let mut images = HtmlImageLoads::default();
        let decoded = DecodedImage::Raster(Arc::new(GREEN.to_vec()), 1, 1);
        let old_key = "http://doc.example.test/old/raster.png";
        images.responses.insert(old_key.into(), Response {
            url: Arc::from(REMOTE), origin_clean: false, raster: RasterResponse::new(&decoded, OWNER),
        });
        doc.base_url = "http://doc.example.test/new/".into();
        doc.set_attribute(image, "src", "raster.png");
        images.changed(&mut doc, image, Some("old.png".into()), Some("raster.png".into()), Some(OWNER), || unreachable!());
        assert!(matches!(images.queued.get(&image), Some(Request::SrcChanged(_))));
        doc.set_attribute(image, "src", old_key);
        images.changed(&mut doc, image, Some("raster.png".into()), Some(old_key.into()), Some(OWNER), || unreachable!());
        assert!(matches!(images.queued.get(&image), Some(Request::Available(_))));
        let image = doc.get_node(image).unwrap();
        assert_eq!(image.native_image_current_source(), old_key);
        assert_eq!(image.native_image_response_url(), Some(REMOTE));
        assert_eq!(image.native_image_response_origin_clean(), Some(false));
    }
}
