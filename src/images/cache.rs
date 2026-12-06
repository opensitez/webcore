//! Decoded image cache and in-flight decode coordination.

use crate::{CacheMemoryStats, html, svg};

const DECODED_IMAGE_CACHE_MAX_BYTES: usize = 128 * 1024 * 1024;

struct DecodedImageCache {
    entries: std::collections::HashMap<String, (html::DecodedImage, usize, u64)>,
    order: std::collections::VecDeque<(String, u64)>,
    bytes: usize,
    next_generation: u64,
}

impl DecodedImageCache {
    fn new() -> Self {
        Self {
            entries: std::collections::HashMap::new(),
            order: std::collections::VecDeque::new(),
            bytes: 0,
            next_generation: 1,
        }
    }

    fn get(&mut self, url: &str) -> Option<html::DecodedImage> {
        let generation = self.next_generation;
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        let decoded = self.entries.get_mut(url).map(|(decoded, _, entry_gen)| {
            *entry_gen = generation;
            decoded.clone()
        })?;
        self.order.push_back((url.to_string(), generation));
        self.compact_order_if_needed();
        Some(decoded)
    }

    fn insert(&mut self, url: String, decoded: html::DecodedImage) {
        let bytes = decoded_image_footprint(&decoded);
        if bytes > DECODED_IMAGE_CACHE_MAX_BYTES {
            return;
        }
        let generation = self.next_generation;
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        if let Some((_, old_bytes, _)) = self.entries.remove(&url) {
            self.bytes = self.bytes.saturating_sub(old_bytes);
        }
        while self.bytes.saturating_add(bytes) > DECODED_IMAGE_CACHE_MAX_BYTES {
            let Some((oldest, oldest_generation)) = self.order.pop_front() else {
                break;
            };
            let should_remove = self
                .entries
                .get(&oldest)
                .is_some_and(|(_, _, entry_generation)| *entry_generation == oldest_generation);
            if should_remove && let Some((_, old_bytes, _)) = self.entries.remove(&oldest) {
                self.bytes = self.bytes.saturating_sub(old_bytes);
            }
        }
        self.bytes = self.bytes.saturating_add(bytes);
        self.order.push_back((url.clone(), generation));
        self.entries.insert(url, (decoded, bytes, generation));
        self.compact_order_if_needed();
    }

    fn compact_order_if_needed(&mut self) {
        let live = self.entries.len().max(1);
        if self.order.len() <= live.saturating_mul(4).saturating_add(32) {
            return;
        }
        self.order.retain(|(key, generation)| {
            self.entries
                .get(key)
                .is_some_and(|(_, _, entry_generation)| entry_generation == generation)
        });
    }
}

static DECODED_IMAGE_CACHE: std::sync::LazyLock<std::sync::Mutex<DecodedImageCache>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(DecodedImageCache::new()));

pub(crate) fn decoded_image_cache_stats() -> CacheMemoryStats {
    DECODED_IMAGE_CACHE
        .lock()
        .map(|cache| CacheMemoryStats {
            entries: cache.entries.len(),
            bytes: cache.bytes,
        })
        .unwrap_or_default()
}

fn decoded_image_footprint(decoded: &html::DecodedImage) -> usize {
    match decoded {
        html::DecodedImage::Raster(data, _, _) => data.len(),
        html::DecodedImage::Animated(animated) => {
            animated
                .frames
                .iter()
                .map(|frame| frame.pixels.len())
                .sum::<usize>()
                + animated
                    .source_bytes
                    .as_ref()
                    .map(|bytes| bytes.len())
                    .unwrap_or(0)
        }
        html::DecodedImage::Svg(markup, _, _) => markup.len(),
        html::DecodedImage::SvgDocument(doc, _, _) => retained_svg_document_bytes(doc, &mut Default::default()),
    }
}

fn svg_document_footprint(doc: &svg::SvgDocument) -> usize {
    fn node_heap_bytes(node: &svg::SvgNode) -> usize {
        let attributes = node.attributes.capacity() * std::mem::size_of::<svg::SvgAttribute>()
            + node
                .attributes
                .iter()
                .map(|attr| {
                    attr.namespace.as_ref().map_or(0, String::capacity)
                        + attr.name.capacity()
                        + attr.value.capacity()
                })
                .sum::<usize>();
        let children = node.children.capacity() * std::mem::size_of::<svg::SvgNode>()
            + node.children.iter().map(node_heap_bytes).sum::<usize>();
        let animation = node.animation.as_ref().map_or(0, std::mem::size_of_val);
        node.text.capacity() + attributes + children + animation
    }

    std::mem::size_of_val(doc) + node_heap_bytes(&doc.root)
}

/// Estimated retained SVG graph storage, sharing the caller's pixel/Arc set.
pub(crate) fn retained_svg_document_bytes(
    document: &std::sync::Arc<svg::SvgDocument>,
    seen: &mut std::collections::HashSet<usize>,
) -> usize {
    enum Work<'a> {
        Document(&'a std::sync::Arc<svg::SvgDocument>),
        Image(&'a std::sync::Arc<html::DecodedImage>),
    }
    let mut work = vec![Work::Document(document)];
    let mut bytes = 0usize;
    while let Some(item) = work.pop() {
        match item {
            Work::Document(doc) => {
                if !seen.insert(std::sync::Arc::as_ptr(doc) as usize) { continue; }
                bytes = bytes.saturating_add(svg_document_footprint(doc))
                    .saturating_add(doc.resource_base.as_ref().map_or(0, String::capacity));
                if let Some(target) = doc.target_id.as_ref()
                    && seen.insert(std::sync::Arc::as_ptr(target) as *const u8 as usize) {
                    bytes = bytes.saturating_add(target.len());
                }
                if seen.insert(std::sync::Arc::as_ptr(&doc.external_documents) as usize) {
                    bytes = bytes.saturating_add(std::mem::size_of_val(&*doc.external_documents))
                        .saturating_add(doc.external_documents.capacity().saturating_mul(
                            std::mem::size_of::<(String, std::sync::Arc<svg::SvgDocument>)>()));
                    for (source, child) in doc.external_documents.iter() {
                        bytes = bytes.saturating_add(source.capacity());
                        work.push(Work::Document(child));
                    }
                }
                if let Some(gradients) = doc.cors_gradient_documents.as_ref()
                    && seen.insert(std::sync::Arc::as_ptr(gradients) as usize)
                {
                    bytes = bytes.saturating_add(std::mem::size_of_val(gradients.as_ref()))
                        .saturating_add(gradients.capacity().saturating_mul(
                            std::mem::size_of::<(String, std::sync::Arc<svg::SvgDocument>)>()));
                    for (source, gradient) in gradients.iter() {
                        bytes = bytes.saturating_add(source.capacity());
                        work.push(Work::Document(gradient));
                    }
                }
                if seen.insert(std::sync::Arc::as_ptr(&doc.external_images) as usize) {
                    bytes = bytes.saturating_add(std::mem::size_of_val(&*doc.external_images))
                        .saturating_add(doc.external_images.capacity().saturating_mul(
                            std::mem::size_of::<(String, svg::tree::SvgImageResource)>()));
                    for (source, image) in doc.external_images.iter() {
                        bytes = bytes.saturating_add(source.capacity())
                            .saturating_add(image.cached_pixel_bytes(seen));
                        work.push(Work::Image(&image.decoded));
                    }
                }
            }
            Work::Image(image) => {
                if !seen.insert(std::sync::Arc::as_ptr(image) as usize) { continue; }
                bytes = bytes.saturating_add(std::mem::size_of_val(&**image));
                match image.as_ref() {
                    html::DecodedImage::Raster(pixels, _, _) => {
                        if seen.insert(std::sync::Arc::as_ptr(pixels) as usize) { bytes = bytes.saturating_add(pixels.len()); }
                    }
                    html::DecodedImage::Animated(animated) => {
                        bytes = bytes.saturating_add(animated.frames.capacity().saturating_mul(std::mem::size_of::<html::AnimatedImageFrame>()));
                        for frame in &animated.frames {
                            if seen.insert(std::sync::Arc::as_ptr(&frame.pixels) as usize) { bytes = bytes.saturating_add(frame.pixels.len()); }
                        }
                        if let Some(source) = animated.source_bytes.as_ref()
                            && seen.insert(std::sync::Arc::as_ptr(source) as usize) { bytes = bytes.saturating_add(source.len()); }
                    }
                    html::DecodedImage::Svg(source, _, _) => { bytes = bytes.saturating_add(source.capacity()); }
                    html::DecodedImage::SvgDocument(doc, _, _) => work.push(Work::Document(doc)),
                }
            }
        }
    }
    bytes
}

#[cfg(test)]
mod retained_mask_memory_tests {
    use super::*;

    #[test]
    fn svg_mask_retained_memory_deduplicates_external_documents_and_pixels() {
        let pixels = std::sync::Arc::new(vec![255; 4 * 8 * 8]);
        let mut document = svg::parse_svg_document("<svg><image href='texture.png'/></svg>").unwrap();
        assert!(document.attach_external_resource("https://example.test/texture.png", "https://example.test/root.svg",
            html::DecodedImage::Raster(pixels.clone(), 8, 8)));
        let child = std::sync::Arc::new(svg::parse_svg_document("<svg><mask id='m'/></svg>").unwrap());
        let children = std::sync::Arc::make_mut(&mut document.external_documents);
        children.insert("first.svg".into(), child.clone());
        children.insert("second.svg".into(), child.clone());
        let document = std::sync::Arc::new(document);
        let counts = (std::sync::Arc::strong_count(&document), std::sync::Arc::strong_count(&child),
            std::sync::Arc::strong_count(&pixels));
        let mut seen = std::collections::HashSet::new();
        let complete = retained_svg_document_bytes(&document, &mut seen);
        assert!(complete > pixels.len());
        assert_eq!(retained_svg_document_bytes(&document, &mut seen), 0);
        assert_eq!(retained_svg_document_bytes(&child, &mut seen), 0);
        let mut seen_pixels = std::collections::HashSet::new();
        seen_pixels.insert(std::sync::Arc::as_ptr(&pixels) as usize);
        assert_eq!(complete - retained_svg_document_bytes(&document, &mut seen_pixels), pixels.len());
        assert_eq!(counts, (std::sync::Arc::strong_count(&document), std::sync::Arc::strong_count(&child),
            std::sync::Arc::strong_count(&pixels)));
    }
}

struct ImageDecodeState {
    result: std::sync::Mutex<Option<Result<html::DecodedImage, String>>>,
    done: std::sync::Condvar,
}

static DECODED_IMAGE_IN_FLIGHT: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, std::sync::Arc<ImageDecodeState>>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

#[cfg(test)]
thread_local! {
    static AFTER_DECODED_IMAGE_MISS: std::cell::RefCell<Option<Box<dyn FnOnce()>>>
        = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn cached_decoded_image(
    url: &str,
    loader: Option<&(dyn Fn(&str) -> Option<html::DecodedImage> + Send + Sync + 'static)>,
) -> Option<html::DecodedImage> {
    cached_decoded_image_result_from_option_loader(url, loader).ok()
}

pub(crate) fn cached_decoded_image_result(
    url: &str,
    loader: Option<&(dyn Fn(&str) -> Result<html::DecodedImage, String> + Send + Sync + 'static)>,
) -> Result<html::DecodedImage, String> {
    cached_decoded_image_result_inner(url, loader)
}

pub(crate) fn cached_decoded_image_result_from_option_loader(
    url: &str,
    loader: Option<&(dyn Fn(&str) -> Option<html::DecodedImage> + Send + Sync + 'static)>,
) -> Result<html::DecodedImage, String> {
    let wrapped = loader.map(|loader| {
        move |src: &str| loader(src).ok_or_else(|| format!("fetch or decode failed for {src}"))
    });
    cached_decoded_image_result_inner(
        url,
        wrapped.as_ref().map(|loader| {
            loader as &(dyn Fn(&str) -> Result<html::DecodedImage, String> + Send + Sync)
        }),
    )
}

fn cached_decoded_image_result_inner(
    url: &str,
    loader: Option<&(dyn Fn(&str) -> Result<html::DecodedImage, String> + Send + Sync)>,
) -> Result<html::DecodedImage, String> {
    if let Some(decoded) = DECODED_IMAGE_CACHE
        .lock()
        .ok()
        .and_then(|mut cache| cache.get(url))
    {
        return Ok(decoded);
    }
    #[cfg(test)]
    {
        let hook = AFTER_DECODED_IMAGE_MISS.with(|hook| hook.borrow_mut().take());
        if let Some(hook) = hook { hook(); }
    }
    let (decode_state, owns_decode) = {
        let mut in_flight = DECODED_IMAGE_IN_FLIGHT
            .lock()
            .expect("decoded image in-flight cache poisoned");
        if let Some(state) = in_flight.get(url) {
            (state.clone(), false)
        } else {
            let state = std::sync::Arc::new(ImageDecodeState {
                result: std::sync::Mutex::new(None),
                done: std::sync::Condvar::new(),
            });
            in_flight.insert(url.to_string(), state.clone());
            (state, true)
        }
    };
    if !owns_decode {
        let mut guard = decode_state
            .result
            .lock()
            .expect("decoded image result poisoned");
        while guard.is_none() {
            guard = decode_state
                .done
                .wait(guard)
                .expect("decoded image result poisoned");
        }
        return guard
            .as_ref()
            .expect("decoded image result set")
            .as_ref()
            .cloned()
            .map_err(Clone::clone);
    }
    let decoded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // A previous owner may have completed between our miss and registration.
        if let Some(decoded) = cached_decoded_image_ready(url) {
            return Ok(decoded);
        }
        let decoded = match loader {
            Some(loader) => loader(url),
            None => html::load_decoded_image_from_src(url, "")
                .ok_or_else(|| format!("fetch or decode failed for {url}")),
        }.map(|decoded| crate::images::svg_image_fragment(decoded, url));
        if let Ok(decoded) = decoded.as_ref()
            && let Ok(mut cache) = DECODED_IMAGE_CACHE.lock()
        {
            cache.insert(url.to_string(), decoded.clone());
        }
        decoded
    })).unwrap_or_else(|_| Err("image fetch or decode panicked".to_string()));
    {
        let mut guard = decode_state
            .result
            .lock()
            .expect("decoded image result poisoned");
        *guard = Some(decoded.clone());
        decode_state.done.notify_all();
    }
    if let Ok(mut in_flight) = DECODED_IMAGE_IN_FLIGHT.lock() {
        in_flight.remove(url);
    }
    decoded
}

static SHAPE_IMAGE_URLS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, String>>> =
    std::sync::LazyLock::new(Default::default);

/// Records how image discovery resolved a `shape-outside` URL, so float
/// layout, which has no base URL, can find the decoded pixels.
pub(crate) fn register_shape_image_url(raw: &str, resolved: &str) {
    if let Ok(mut urls) = SHAPE_IMAGE_URLS.lock() && urls.get(raw).is_none_or(|old| old != resolved) {
        if urls.len() > 4096 { urls.clear(); }
        urls.insert(raw.to_string(), resolved.to_string());
    }
}

/// The decoded pixels of a `shape-outside` URL, if discovery fetched them;
/// `data:` URLs decode here on first use.
pub(crate) fn shape_image_pixels(raw: &str) -> Option<html::DecodedImage> {
    if raw.trim_start().starts_with("data:") {
        return cached_decoded_image_result(raw.trim(), None).ok();
    }
    let resolved = SHAPE_IMAGE_URLS.lock().ok()?.get(raw).cloned()?;
    cached_decoded_image_ready(&resolved)
}

/// css-shapes-1 §6: a cross-origin `shape-outside` image is fetched in CORS
/// mode and shapes the float only once that fetch succeeded (it is then
/// CORS-same-origin); until then, or when the server does not allow the
/// document's origin, `shape-outside` acts as `none`. Keyed by resolved
/// URL: `None` while the CORS fetch is pending, `Some(allowed)` after it.
static SHAPE_IMAGE_CORS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, Option<bool>>>> =
    std::sync::LazyLock::new(Default::default);

/// Records that a `shape-outside` image is cross-origin to its document, so
/// its pixels stay unusable for the shape until a CORS fetch allows them.
pub(crate) fn register_cross_origin_shape_image(resolved: &str) {
    if let Ok(mut states) = SHAPE_IMAGE_CORS.lock() {
        if states.len() > 4096 { states.clear(); }
        states.entry(resolved.to_string()).or_insert(None);
    }
}

/// The outcome of a cross-origin shape image's CORS fetch.
pub(crate) fn set_shape_image_cors(resolved: &str, allowed: bool) {
    if let Ok(mut states) = SHAPE_IMAGE_CORS.lock() {
        states.insert(resolved.to_string(), Some(allowed));
    }
}

/// `None`: not registered as cross-origin (same-origin, local, `data:`);
/// `Some(None)`: CORS fetch pending; `Some(Some(allowed))`: decided.
pub(crate) fn shape_image_cors_state(resolved: &str) -> Option<Option<bool>> {
    SHAPE_IMAGE_CORS.lock().ok()?.get(resolved).copied()
}

/// Whether the pixels of a `shape-outside` URL (as written) may shape the
/// float: same-origin always, cross-origin only after an allowing CORS
/// fetch.
pub(crate) fn shape_image_usable(raw: &str) -> bool {
    let raw = raw.trim();
    if raw.starts_with("data:") { return true; }
    let Some(resolved) = SHAPE_IMAGE_URLS.lock().ok().and_then(|urls| urls.get(raw).cloned()) else { return true };
    !matches!(shape_image_cors_state(&resolved), Some(None) | Some(Some(false)))
}

/// Publishes pixels decoded outside `cached_decoded_image_result` (a CORS
/// shape fetch) to the decoded-image cache.
pub(crate) fn publish_decoded_image(url: &str, decoded: html::DecodedImage) {
    if let Ok(mut cache) = DECODED_IMAGE_CACHE.lock() {
        cache.insert(url.to_string(), decoded);
    }
}

/// Whether a decode of `url` is running (`cached_decoded_image_result`).
pub(crate) fn decode_in_flight(url: &str) -> bool {
    DECODED_IMAGE_IN_FLIGHT.lock().is_ok_and(|in_flight| in_flight.contains_key(url))
}

pub(crate) fn cached_decoded_image_ready(url: &str) -> Option<html::DecodedImage> {
    DECODED_IMAGE_CACHE
        .lock()
        .ok()
        .and_then(|mut cache| cache.get(url))
}

#[cfg(test)]
mod panic_tests {
    use super::*;

    #[test]
    fn late_decode_owner_rechecks_ready_cache_and_publishes_to_waiter() {
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}, mpsc};
        let url = "memory:late-decode-owner-ready-cache-race";
        let timeout = std::time::Duration::from_secs(5);
        let calls = Arc::new(AtomicUsize::new(0));
        let pixels = Arc::new(vec![19, 41, 73, 255]);
        let (old_started_tx, old_started_rx) = mpsc::channel();
        let (old_release_tx, old_release_rx) = mpsc::channel();
        let old_calls = calls.clone();
        let old_pixels = pixels.clone();
        let old = std::thread::spawn(move || {
            let release = std::sync::Mutex::new(old_release_rx);
            let loader = move |_: &str| -> Result<html::DecodedImage, String> {
                old_calls.fetch_add(1, Ordering::SeqCst);
                old_started_tx.send(()).unwrap();
                release.lock().unwrap().recv_timeout(timeout).unwrap();
                Ok(html::DecodedImage::Raster(old_pixels.clone(), 1, 1))
            };
            cached_decoded_image_result(url, Some(&loader))
        });
        old_started_rx.recv_timeout(timeout).unwrap();
        let (miss_tx, miss_rx) = mpsc::channel();
        let (finished_tx, finished_rx) = mpsc::channel();
        let (late_release_tx, late_release_rx) = mpsc::channel();
        let (waiter_release_tx, waiter_release_rx) = mpsc::channel();
        let spawn_late = |label: &'static str, release: mpsc::Receiver<()>| {
            let miss_tx = miss_tx.clone();
            let finished_tx = finished_tx.clone();
            let calls = calls.clone();
            std::thread::spawn(move || {
                AFTER_DECODED_IMAGE_MISS.with(|hook| *hook.borrow_mut() = Some(Box::new(move || {
                    miss_tx.send(label).unwrap();
                    release.recv_timeout(timeout).unwrap();
                })));
                let loader = move |_: &str| -> Result<html::DecodedImage, String> {
                    calls.fetch_add(1, Ordering::SeqCst);
                    panic!("late caller must reuse the previous owner's decoded pixels");
                };
                let result = cached_decoded_image_result(url, Some(&loader));
                let _ = finished_tx.send((label, result));
            })
        };
        let late = spawn_late("late", late_release_rx);
        let waiter = spawn_late("waiter", waiter_release_rx);
        let mut misses = [miss_rx.recv_timeout(timeout).unwrap(), miss_rx.recv_timeout(timeout).unwrap()];
        misses.sort();
        assert_eq!(misses, ["late", "waiter"]);
        old_release_tx.send(()).unwrap();
        let old_result = old.join().unwrap().unwrap();
        assert!(!DECODED_IMAGE_IN_FLIGHT.lock().unwrap().contains_key(url));

        // Hold only the ready-cache mutex: the new owner must register before
        // it can recheck, and the other already-missed caller can join its state.
        let cache = DECODED_IMAGE_CACHE.lock().unwrap();
        assert!(cache.entries.contains_key(url));
        late_release_tx.send(()).unwrap();
        let deadline = std::time::Instant::now() + timeout;
        loop {
            if DECODED_IMAGE_IN_FLIGHT.lock().unwrap().contains_key(url) { break; }
            if std::time::Instant::now() >= deadline {
                drop(cache);
                panic!("late caller must register a new owner");
            }
            std::thread::yield_now();
        }
        waiter_release_tx.send(()).unwrap();
        let state = loop {
            let in_flight = DECODED_IMAGE_IN_FLIGHT.lock().unwrap();
            if let Some(state) = in_flight.get(url)
                && Arc::strong_count(state) >= 3
            { break state.clone(); }
            drop(in_flight);
            if std::time::Instant::now() >= deadline {
                drop(cache);
                panic!("waiter must attach to the new owner");
            }
            std::thread::yield_now();
        };
        let unpublished = state.result.lock().unwrap().is_none();
        drop(cache);
        assert!(unpublished);
        let (first_label, late_result) = finished_rx.recv_timeout(timeout).unwrap();
        let (second_label, waiter_result) = finished_rx.recv_timeout(timeout).unwrap();
        assert_ne!(first_label, second_label);
        late.join().unwrap();
        waiter.join().unwrap();
        let published = state.result.lock().unwrap().clone().unwrap().unwrap();
        for decoded in [old_result, late_result.unwrap(), waiter_result.unwrap(), published,
            cached_decoded_image_ready(url).unwrap()]
        {
            let html::DecodedImage::Raster(data, 1, 1) = decoded else { panic!("exact raster expected"); };
            assert!(Arc::ptr_eq(&data, &pixels));
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(!DECODED_IMAGE_IN_FLIGHT.lock().unwrap().contains_key(url));
    }

    #[test]
    fn panicking_decode_owner_publishes_error_to_two_waiters_and_allows_retry() {
        let url = "memory:panicking-decode-owner-two-waiters";
        let timeout = std::time::Duration::from_secs(5);
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let (result_tx, result_rx) = std::sync::mpsc::channel();
        let owner_tx = result_tx.clone();
        std::thread::spawn(move || {
            let release = std::sync::Mutex::new(release_rx);
            let loader = move |_: &str| -> Result<html::DecodedImage, String> {
                started_tx.send(()).unwrap();
                release.lock().unwrap().recv_timeout(timeout).unwrap();
                panic!("test decode owner panic");
            };
            let _ = owner_tx.send(cached_decoded_image_result(url, Some(&loader)));
        });
        started_rx.recv_timeout(timeout).unwrap();
        for _ in 0..2 {
            let tx = result_tx.clone();
            std::thread::spawn(move || {
                let loader = |_: &str| -> Result<html::DecodedImage, String> {
                    Err("waiter unexpectedly became owner".into())
                };
                let _ = tx.send(cached_decoded_image_result(url, Some(&loader)));
            });
        }
        let deadline = std::time::Instant::now() + timeout;
        loop {
            let attached = DECODED_IMAGE_IN_FLIGHT.lock().unwrap().get(url)
                .is_some_and(|state| std::sync::Arc::strong_count(state) >= 4);
            if attached { break; }
            assert!(std::time::Instant::now() < deadline, "both waiters must attach before owner release");
            std::thread::yield_now();
        }
        release_tx.send(()).unwrap();
        for _ in 0..3 {
            assert!(matches!(result_rx.recv_timeout(timeout).unwrap(), Err(error)
                if error == "image fetch or decode panicked"));
        }
        assert!(!DECODED_IMAGE_IN_FLIGHT.lock().unwrap().contains_key(url));
        assert!(cached_decoded_image_ready(url).is_none());
        let loader = |_: &str| -> Result<html::DecodedImage, String> {
            Ok(html::DecodedImage::Raster(std::sync::Arc::new(vec![255; 4]), 1, 1))
        };
        assert!(cached_decoded_image_result(url, Some(&loader)).is_ok());
    }
}
