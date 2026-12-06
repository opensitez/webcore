//! Document loading utilities owned by webcore.
//!
//! Hosts should ask webcore to navigate and then repaint when events arrive;
//! they should not need to know how to fetch, cache, decode, or progressively
//! surface document bytes.

use std::io::{Read, Seek};
use std::sync::{Arc, Mutex};

#[path = "loading/frame_policy.rs"]
mod frame_policy;

#[path = "loading/navigation_workers.rs"]
mod navigation_workers;

#[path = "loading/media_stream.rs"]
pub(crate) mod media_stream;

const RAW_RESOURCE_CACHE_MAX_BYTES: usize = 128 * 1024 * 1024;
const MAX_DOCUMENT_BYTES: usize = 32 * 1024 * 1024;

struct RawResourceCache {
    entries: std::collections::HashMap<String, (Arc<Vec<u8>>, u64)>,
    order: std::collections::VecDeque<(String, u64)>,
    bytes: usize,
    next_generation: u64,
}

impl RawResourceCache {
    fn new() -> Self {
        Self {
            entries: std::collections::HashMap::new(),
            order: std::collections::VecDeque::new(),
            bytes: 0,
            next_generation: 1,
        }
    }

    fn get(&mut self, key: &str) -> Option<Arc<Vec<u8>>> {
        let generation = self.next_generation;
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        let data = self
            .entries
            .get_mut(key)
            .and_then(|(data, entry_generation)| {
                if data.is_empty() {
                    None
                } else {
                    *entry_generation = generation;
                    Some(data.clone())
                }
            })?;
        self.order.push_back((key.to_string(), generation));
        self.compact_order_if_needed();
        Some(data)
    }

    fn insert(&mut self, key: String, data: Arc<Vec<u8>>) {
        if data.is_empty() || data.len() > RAW_RESOURCE_CACHE_MAX_BYTES {
            return;
        }
        let generation = self.next_generation;
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        if let Some((old, _)) = self.entries.remove(&key) {
            self.bytes = self.bytes.saturating_sub(old.len());
        }
        while self.bytes.saturating_add(data.len()) > RAW_RESOURCE_CACHE_MAX_BYTES {
            let Some((oldest, oldest_generation)) = self.order.pop_front() else {
                break;
            };
            let should_remove = self
                .entries
                .get(&oldest)
                .is_some_and(|(_, entry_generation)| *entry_generation == oldest_generation);
            if should_remove && let Some((old, _)) = self.entries.remove(&oldest) {
                self.bytes = self.bytes.saturating_sub(old.len());
            }
        }
        self.bytes = self.bytes.saturating_add(data.len());
        self.order.push_back((key.clone(), generation));
        self.entries.insert(key, (data, generation));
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
                .is_some_and(|(_, entry_generation)| entry_generation == generation)
        });
    }
}

static RAW_RESOURCE_CACHE: std::sync::LazyLock<Mutex<RawResourceCache>> =
    std::sync::LazyLock::new(|| Mutex::new(RawResourceCache::new()));

pub(crate) fn raw_resource_cache_stats() -> crate::CacheMemoryStats {
    RAW_RESOURCE_CACHE
        .lock()
        .map(|cache| crate::CacheMemoryStats {
            entries: cache.entries.len(),
            bytes: cache.bytes,
        })
        .unwrap_or_default()
}

enum CacheWrite {
    Bytes {
        path: std::path::PathBuf,
        data: Arc<Vec<u8>>,
    },
    Text {
        path: std::path::PathBuf,
        text: Arc<String>,
    },
}

static CACHE_WRITE_TX: std::sync::LazyLock<std::sync::mpsc::Sender<CacheWrite>> =
    std::sync::LazyLock::new(|| {
        let (tx, rx) = std::sync::mpsc::channel::<CacheWrite>();
        std::thread::Builder::new()
            .name("webcore-cache-writer".to_string())
            .spawn(move || {
                while let Ok(write) = rx.recv() {
                    match write {
                        CacheWrite::Bytes { path, data } => {
                            if let Some(parent) = path.parent() {
                                let _ = std::fs::create_dir_all(parent);
                            }
                            let _ = std::fs::write(path, data.as_slice());
                        }
                        CacheWrite::Text { path, text } => {
                            if let Some(parent) = path.parent() {
                                let _ = std::fs::create_dir_all(parent);
                            }
                            let _ = std::fs::write(path, text.as_bytes());
                        }
                    }
                }
            })
            .expect("webcore cache writer");
        tx
    });

fn raw_cache_key(cache_dir: &str, url: &str) -> String {
    format!("{cache_dir}\n{url}")
}

pub(crate) fn should_bypass_snapshot_cache(url: &str) -> bool {
    let Some(parsed) = crate::dom::url::parse(url, None) else {
        return false;
    };
    if !matches!(parsed.scheme.as_str(), "http" | "https") {
        return false;
    }
    let host = parsed
        .hostname
        .trim_matches(['[', ']'])
        .to_ascii_lowercase();
    if host.is_empty() {
        return false;
    }
    if host == "localhost" || host == "::1" || host.ends_with(".localhost") {
        return true;
    }
    if host == "127.0.0.1" || host.starts_with("127.") {
        return true;
    }
    if host.starts_with("10.") || host.starts_with("192.168.") {
        return true;
    }
    if let Some(rest) = host.strip_prefix("172.")
        && let Some(first) = rest
            .split('.')
            .next()
            .and_then(|part| part.parse::<u8>().ok())
        && (16..=31).contains(&first)
    {
        return true;
    }
    !host.contains('.')
}

fn raw_cache_get(key: &str) -> Option<Arc<Vec<u8>>> {
    RAW_RESOURCE_CACHE
        .lock()
        .ok()
        .and_then(|mut cache| cache.get(key))
}

fn raw_cache_put(key: String, data: Arc<Vec<u8>>) {
    if let Ok(mut cache) = RAW_RESOURCE_CACHE.lock() {
        cache.insert(key, data);
    }
}

fn enqueue_cache_bytes(path: std::path::PathBuf, data: Arc<Vec<u8>>) {
    let _ = CACHE_WRITE_TX.send(CacheWrite::Bytes { path, data });
}

fn enqueue_cache_text(path: std::path::PathBuf, text: Arc<String>) {
    let _ = CACHE_WRITE_TX.send(CacheWrite::Text { path, text });
}

struct ByteFetchState {
    result: Mutex<Option<Result<Arc<Vec<u8>>, String>>>,
    done: std::sync::Condvar,
}

static BYTE_FETCH_IN_FLIGHT: std::sync::LazyLock<
    Mutex<std::collections::HashMap<String, Arc<ByteFetchState>>>,
> = std::sync::LazyLock::new(|| Mutex::new(std::collections::HashMap::new()));

pub const DEFAULT_NEW_TAB_HTML: &str = include_str!("browser/new_tab.html");

fn about_document_html(url: &str) -> &'static str {
    if url == "about:newtab" {
        DEFAULT_NEW_TAB_HTML
    } else {
        "<!doctype html><title></title><body></body>"
    }
}

fn should_emit_early_preview(html: &str, sent_preview: bool) -> bool {
    if sent_preview || html.len() < 256 {
        return false;
    }
    if html.len() >= 4 * 1024 {
        return true;
    }
    let bytes = html.as_bytes();
    [b"</style".as_slice(), b"</head".as_slice(), b"<body".as_slice()]
        .iter()
        .any(|tag| bytes.windows(tag.len()).any(|part| part.eq_ignore_ascii_case(tag)))
}

fn contains_head_end(html: &str) -> bool {
    html.as_bytes()
        .windows(b"</head".len())
        .any(|window| window.eq_ignore_ascii_case(b"</head"))
}

fn head_preview_needs_body(html: &str) -> bool {
    let bytes = html.as_bytes();
    let Some(head_end) = bytes
        .windows(b"</head".len())
        .position(|window| window.eq_ignore_ascii_case(b"</head"))
    else {
        return false;
    };
    let Some(tag_end) = bytes[head_end..].iter().position(|&byte| byte == b'>') else {
        return false;
    };
    bytes[head_end + tag_end + 1..]
        .iter()
        .all(u8::is_ascii_whitespace)
}

#[derive(Clone, Debug)]
pub struct CookieJar {
    cookies: Vec<CookieEntry>,
}

#[derive(Clone, Debug)]
struct CookieEntry {
    name: String,
    value: String,
    domain: String,
    host_only: bool,
    path: String,
    secure: bool,
}

impl CookieJar {
    pub fn new() -> Self {
        Self {
            cookies: Vec::new(),
        }
    }

    pub(crate) fn cookie_header(&self, url: &str) -> Option<String> {
        let parsed = reqwest::Url::parse(url).ok()?;
        let host = parsed.host_str()?.to_ascii_lowercase();
        let path = parsed.path();
        let is_https = parsed.scheme().eq_ignore_ascii_case("https");
        let values = self
            .cookies
            .iter()
            .filter(|cookie| {
                (!cookie.secure || is_https)
                    && cookie_domain_matches(cookie, &host)
                    && cookie_path_matches(cookie, path)
            })
            .map(|cookie| format!("{}={}", cookie.name, cookie.value))
            .collect::<Vec<_>>();
        if values.is_empty() {
            None
        } else {
            Some(values.join("; "))
        }
    }

    pub(crate) fn store_from_headers(&mut self, url: &str, headers: &reqwest::header::HeaderMap) {
        for value in headers.get_all(reqwest::header::SET_COOKIE) {
            let Ok(text) = value.to_str() else {
                continue;
            };
            if let Some(cookie) = parse_set_cookie(url, text) {
                self.cookies.retain(|old| {
                    !(old.name == cookie.name
                        && old.domain == cookie.domain
                        && old.path == cookie.path)
                });
                if !cookie.value.is_empty() {
                    self.cookies.push(cookie);
                }
            }
        }
    }
}

impl Default for CookieJar {
    fn default() -> Self {
        Self::new()
    }
}

fn parse_set_cookie(url: &str, header: &str) -> Option<CookieEntry> {
    let parsed = reqwest::Url::parse(url).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    let mut parts = header.split(';');
    let name_value = parts.next()?.trim();
    let (name, value) = name_value.split_once('=')?;
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let mut domain = host.clone();
    let mut host_only = true;
    let mut path = default_cookie_path(parsed.path());
    let mut secure = false;
    let mut remove = false;
    for attr in parts {
        let attr = attr.trim();
        let (key, value) = attr.split_once('=').unwrap_or((attr, ""));
        match key.trim().to_ascii_lowercase().as_str() {
            "domain" => {
                let candidate = value.trim().trim_start_matches('.').to_ascii_lowercase();
                if !candidate.is_empty()
                    && (host == candidate || host.ends_with(&format!(".{candidate}")))
                {
                    domain = candidate;
                    host_only = false;
                }
            }
            "path" => {
                let candidate = value.trim();
                if candidate.starts_with('/') {
                    path = candidate.to_string();
                }
            }
            "secure" => secure = true,
            "max-age" => {
                if value.trim().parse::<i64>().ok().is_some_and(|age| age <= 0) {
                    remove = true;
                }
            }
            _ => {}
        }
    }
    Some(CookieEntry {
        name: name.to_string(),
        value: if remove {
            String::new()
        } else {
            value.trim().to_string()
        },
        domain,
        host_only,
        path,
        secure,
    })
}

fn default_cookie_path(path: &str) -> String {
    if !path.starts_with('/') {
        return "/".to_string();
    }
    match path.rfind('/') {
        Some(0) | None => "/".to_string(),
        Some(idx) => path[..idx].to_string(),
    }
}

fn cookie_domain_matches(cookie: &CookieEntry, host: &str) -> bool {
    if cookie.host_only {
        host == cookie.domain
    } else {
        host == cookie.domain || host.ends_with(&format!(".{}", cookie.domain))
    }
}

fn cookie_path_matches(cookie: &CookieEntry, path: &str) -> bool {
    path == cookie.path
        || (path.starts_with(&cookie.path)
            && (cookie.path.ends_with('/')
                || path
                    .as_bytes()
                    .get(cookie.path.len())
                    .is_some_and(|b| *b == b'/')))
}

#[derive(Clone, Debug)]
pub struct PageLoadOptions {
    /// Nearest parent through top ancestor URLs; empty for top-level loads.
    /// URL-only ancestry cannot represent inherited or sandboxed opaque origins.
    pub embedding_ancestors: Vec<String>,
    pub cache_dir: Option<String>,
    pub emit_preview: bool,
    pub preview_after_bytes: usize,
    pub preview_interval_bytes: usize,
    pub load_images: bool,
    pub request_method: String,
    pub request_body: Option<Vec<u8>>,
    pub request_content_type: Option<String>,
    pub cookie_jar: Option<Arc<Mutex<CookieJar>>>,
    /// Where the document response's protocol metadata is written once its
    /// headers arrive (the HTTP `Content-Language` header, HTML §3.2.6.2).
    pub document_response: Option<Arc<Mutex<DocumentResponse>>>,
}

/// Protocol-level metadata of a loaded document's response.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DocumentResponse {
    /// The raw `Content-Language` header value, if the response carried one.
    pub content_language: Option<String>,
    /// The fetch failed: a network error or a non-2xx status. The document
    /// shown is then the engine's error page. Only `<object>` acts on it
    /// (HTML §4.8.7 shows fallback content when "the load failed"); an
    /// iframe keeps showing the page it got.
    pub load_failed: bool,
}

impl Default for PageLoadOptions {
    fn default() -> Self {
        Self {
            embedding_ancestors: Vec::new(),
            cache_dir: None,
            emit_preview: true,
            preview_after_bytes: 16 * 1024,
            preview_interval_bytes: 128 * 1024,
            load_images: true,
            request_method: "GET".to_string(),
            request_body: None,
            request_content_type: None,
            cookie_jar: None,
            document_response: None,
        }
    }
}

pub struct PageSession {
    options: PageLoadOptions,
}

#[derive(Default)]
struct PreloadState {
    scheduled: std::collections::HashSet<String>,
}

pub enum PageSessionEvent {
    Page {
        url: String,
        doc: Box<crate::Document>,
        preview: bool,
    },
}

impl PageSession {
    pub fn new(options: PageLoadOptions) -> Self {
        Self { options }
    }

    pub fn navigate<F>(&self, url: String, viewport_w: f32, viewport_h: f32, mut on_event: F)
    where
        F: FnMut(PageSessionEvent) + Send + 'static,
    {
        let options = self.options.clone();
        std::thread::spawn(move || {
            if url.starts_with("about:") {
                let mut frame = crate::EngineFrame::empty(viewport_w, viewport_h);
                frame.set_cache_dir(options.cache_dir.clone());
                frame.start_streaming(&url);
                frame.feed_html_chunk(about_document_html(&url).as_bytes());
                frame.finish_loading();
                frame.update_frame();
                on_event(PageSessionEvent::Page {
                    url,
                    doc: Box::new(frame.doc.clone()),
                    preview: false,
                });
                return;
            }

            let loading_html = "<!doctype html><title>Loading</title><body></body>";
            let mut loading_renderer = crate::Renderer::new();
            let loading_doc = build_page_document(
                &mut loading_renderer,
                loading_html,
                &url,
                viewport_w,
                viewport_h,
                &options,
                true,
            );
            on_event(PageSessionEvent::Page {
                url: url.clone(),
                doc: Box::new(loading_doc),
                preview: true,
            });

            let mut frame = crate::EngineFrame::empty(viewport_w, viewport_h);
            frame.set_cache_dir(options.cache_dir.clone());
            frame.start_streaming(&url);
            let mut streamed_bytes = 0usize;
            let mut last_preview = None::<std::time::Instant>;
            let mut awaiting_body_preview = false;
            let min_preview_gap = std::time::Duration::from_millis(32);
            let mut stream_options = options.clone();
            stream_options.emit_preview = true;
            let result =
                load_document_streaming_chunks(&url, &stream_options, |event_url, chunk| {
                    if streamed_bytes == 0 && frame.doc.base_url != event_url {
                        frame.start_streaming(&event_url);
                    }
                    streamed_bytes = streamed_bytes.saturating_add(chunk.len());
                    frame.feed_html_chunk(chunk.as_bytes());
                    if options.emit_preview {
                        let whitespace_only = chunk.as_bytes().iter().all(u8::is_ascii_whitespace);
                        let now = std::time::Instant::now();
                        let can_emit = (awaiting_body_preview && !whitespace_only)
                            || last_preview
                                .map(|last| now.saturating_duration_since(last) >= min_preview_gap)
                                .unwrap_or(true);
                        if can_emit {
                            awaiting_body_preview = (awaiting_body_preview && whitespace_only)
                                || head_preview_needs_body(&chunk);
                            frame.update_frame();
                            on_event(PageSessionEvent::Page {
                                url: event_url,
                                doc: Box::new(frame.doc.clone()),
                                preview: true,
                            });
                            last_preview = Some(now);
                        }
                    }
                });
            let final_url = match result {
                Ok((_, final_url)) => final_url,
                Err(e) => {
                    let html = error_page(&url, &e);
                    if streamed_bytes == 0 {
                        frame.start_streaming(&url);
                    }
                    frame.feed_html_chunk(html.as_bytes());
                    url.clone()
                }
            };
            frame.finish_loading();
            frame.update_frame();
            on_event(PageSessionEvent::Page {
                url: final_url,
                doc: Box::new(frame.doc.clone()),
                preview: false,
            });
        });
    }
}

#[derive(Clone, Debug)]
pub enum PageLoadEvent {
    Chunk { url: String, html: String },
    Complete { url: String, html: String },
}

#[derive(Clone, Default)]
struct DocumentStreamControl {
    decoded_reads: bool,
    // Only parsed navigation discards the returned body; collectors remain default.
    stream_only: bool,
    cancelled: Option<Arc<std::sync::atomic::AtomicBool>>,
}

impl DocumentStreamControl {
    fn collecting(&self) -> Self {
        Self { stream_only: false, ..self.clone() }
    }

    fn check(&self) -> Result<(), String> {
        if self.cancelled.as_ref().is_some_and(|cancelled| {
            cancelled.load(std::sync::atomic::Ordering::Acquire)
        }) {
            Err("document load cancelled".into())
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
thread_local! {
    static DOCUMENT_AGGREGATE_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn append_document_aggregate(html: &mut String, text: &str) {
    #[cfg(test)]
    DOCUMENT_AGGREGATE_BYTES.with(|count| count.set(count.get() + text.len()));
    html.push_str(text);
}

struct ParsedDocumentLoad {
    final_url: String,
    decoded_bytes: usize,
    /// The resource was a standalone SVG document (`image/svg+xml`): its
    /// markup, returned whole and never chunked as HTML.
    svg_markup: Option<String>,
}

#[derive(Debug)]
pub(crate) enum ParsedPageLoadEvent {
    #[cfg(test)]
    Raw(PageLoadEvent),
    Chunk {
        url: String,
        source_bytes: usize,
        mutations: Vec<crate::DomMutation>,
    },
    Complete {
        url: String,
        source_bytes: usize,
        mutations: Vec<crate::DomMutation>,
    },
    /// The navigation's resource is a standalone SVG document
    /// (`image/svg+xml`): its whole markup, for `Frame::load_svg_with_base`.
    /// A `Complete` with no mutations follows.
    SvgDocument {
        url: String,
        markup: String,
    },
}

pub(crate) struct ParsedPageLoadReceiver {
    rx: std::sync::mpsc::Receiver<ParsedPageLoadEvent>,
    cancelled: Arc<std::sync::atomic::AtomicBool>,
    raw_wake: Option<std::sync::Weak<std::sync::mpsc::SyncSender<RawPageLoadEvent>>>,
}

impl ParsedPageLoadReceiver {
    pub(crate) fn try_recv(&self) -> Result<ParsedPageLoadEvent, std::sync::mpsc::TryRecvError> {
        self.rx.try_recv()
    }
}

impl Drop for ParsedPageLoadReceiver {
    fn drop(&mut self) {
        self.cancelled.store(true, std::sync::atomic::Ordering::Release);
        // An empty raw queue needs an explicit wake. A full queue is already
        // runnable; dropping rx also releases a parser blocked on output.send.
        if let Some(raw) = self.raw_wake.as_ref().and_then(std::sync::Weak::upgrade) {
            let _ = raw.try_send(RawPageLoadEvent::Cancel);
        }
    }
}

#[cfg(test)]
impl From<std::sync::mpsc::Receiver<ParsedPageLoadEvent>> for ParsedPageLoadReceiver {
    fn from(rx: std::sync::mpsc::Receiver<ParsedPageLoadEvent>) -> Self {
        Self { rx, cancelled: Arc::new(std::sync::atomic::AtomicBool::new(false)), raw_wake: None }
    }
}

#[cfg(test)]
impl From<PageLoadEvent> for ParsedPageLoadEvent {
    fn from(event: PageLoadEvent) -> Self {
        Self::Raw(event)
    }
}

const HTML_WORKER_CHUNK_BYTES: usize = 16 * 1024;

#[derive(Debug)]
enum RawPageLoadEvent {
    Chunk { url: String, html: String },
    Complete { url: String },
    /// A standalone SVG document's whole markup (`ParsedPageLoadEvent::SvgDocument`).
    SvgDocument { url: String, markup: String },
    Cancel,
}

struct CancelHtmlWorkers(Arc<std::sync::atomic::AtomicBool>);

impl Drop for CancelHtmlWorkers {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Release);
    }
}

fn send_raw_html_event(
    tx: &std::sync::mpsc::SyncSender<RawPageLoadEvent>,
    event: RawPageLoadEvent,
) -> Result<(), std::sync::mpsc::SendError<RawPageLoadEvent>> {
    let _handoff = crate::profile::span(crate::profile::Phase::HtmlRawHandoff);
    tx.send(event)
}

fn send_raw_html_chunks(
    tx: &std::sync::mpsc::SyncSender<RawPageLoadEvent>,
    cancelled: &std::sync::atomic::AtomicBool,
    url: &str,
    mut html: &str,
) {
    while !html.is_empty() && !cancelled.load(std::sync::atomic::Ordering::Acquire) {
        let mut end = html.len().min(HTML_WORKER_CHUNK_BYTES);
        while !html.is_char_boundary(end) { end -= 1; }
        if send_raw_html_event(tx, RawPageLoadEvent::Chunk { url: url.into(), html: html[..end].into() }).is_err() {
            cancelled.store(true, std::sync::atomic::Ordering::Release);
            return;
        }
        html = &html[end..];
    }
}

fn send_raw_html_owned(
    tx: &std::sync::mpsc::SyncSender<RawPageLoadEvent>,
    cancelled: &std::sync::atomic::AtomicBool,
    url: &str,
    html: String,
) {
    if html.len() > HTML_WORKER_CHUNK_BYTES {
        send_raw_html_chunks(tx, cancelled, url, &html);
    } else if !html.is_empty() && !cancelled.load(std::sync::atomic::Ordering::Acquire)
        && send_raw_html_event(tx, RawPageLoadEvent::Chunk { url: url.into(), html }).is_err()
    {
        cancelled.store(true, std::sync::atomic::Ordering::Release);
    }
}

fn html_parser_job(
    raw: std::sync::mpsc::Receiver<RawPageLoadEvent>,
    output: std::sync::mpsc::SyncSender<ParsedPageLoadEvent>,
    initial_url: String,
    options: PageLoadOptions,
    cancelled: Arc<std::sync::atomic::AtomicBool>,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
) -> impl FnOnce() + Send + 'static {
    let wake = crate::profile::source_wake(wake, crate::profile::Phase::WakeHtmlPublish);
    move || {
        let _cancel_on_exit = CancelHtmlWorkers(cancelled.clone());
        let mut parser = crate::StreamingParser::new(&initial_url);
        let mut current_url = initial_url;
        let mut started = false;
        let mut pending_source_bytes = 0usize;
        let preloads = Arc::new(Mutex::new(PreloadState::default()));
        let publish = |event| {
            let handoff = crate::profile::span(crate::profile::Phase::HtmlParsedHandoff);
            let sent = output.send(event).is_ok();
            drop(handoff);
            if !sent { return false; }
            if let Some(wake) = &wake { wake(); }
            true
        };
        loop {
            if cancelled.load(std::sync::atomic::Ordering::Acquire) { return; }
            let event = match raw.recv() {
                Ok(event) => event,
                Err(std::sync::mpsc::RecvError) => {
                    if cancelled.load(std::sync::atomic::Ordering::Acquire) { return; }
                    let html = error_page(&current_url, "document download worker disconnected");
                    let source_bytes = html.len();
                    let mut mutations = parser.feed_owned(html);
                    mutations.retain(|mutation| !matches!(mutation, crate::DomMutation::CloseElement));
                    if !publish(ParsedPageLoadEvent::Chunk {
                        url: current_url.clone(), source_bytes: pending_source_bytes.saturating_add(source_bytes), mutations,
                    }) { return; }
                    pending_source_bytes = 0;
                    RawPageLoadEvent::Complete { url: current_url.clone() }
                }
            };
            match event {
                RawPageLoadEvent::Cancel => return,
                // Not HTML: handed on whole, and the HTML parser never runs.
                RawPageLoadEvent::SvgDocument { url, markup } => {
                    let source_bytes = markup.len();
                    if publish(ParsedPageLoadEvent::SvgDocument { url: url.clone(), markup }) {
                        publish(ParsedPageLoadEvent::Complete { url, source_bytes, mutations: Vec::new() });
                    }
                    return;
                }
                RawPageLoadEvent::Chunk { url, html } => {
                    if !started {
                        parser = crate::StreamingParser::new(&url);
                        started = true;
                    }
                    current_url = url.clone();
                    let source_bytes = html.len();
                    let mut mutations = {
                        let _profile = crate::profile::span(crate::profile::Phase::HtmlParse);
                        parser.feed_owned(html)
                    };
                    // The prepared consumer uses absolute insertion paths;
                    // closing notifications have no document effect there.
                    mutations.retain(|mutation| !matches!(mutation, crate::DomMutation::CloseElement));
                    pending_source_bytes = pending_source_bytes.saturating_add(source_bytes);
                    let _ = parser.take_resource_hints();
                    for mutation in &mutations {
                        match mutation {
                            crate::DomMutation::StylesheetHint { url, .. } => {
                                schedule_preload(crate::ResourceKind::Stylesheet, url.clone(), &options, &preloads);
                            }
                            crate::DomMutation::ResourceHint { kind, url } => {
                                schedule_preload(kind.clone(), url.clone(), &options, &preloads);
                            }
                            _ => {}
                        }
                    }
                    if mutations.is_empty() {
                        crate::profile::record_count(crate::profile::Phase::HtmlEmptyBatches, 1);
                        continue;
                    }
                    if !publish(ParsedPageLoadEvent::Chunk { url, source_bytes: std::mem::take(&mut pending_source_bytes), mutations }) {
                        return;
                    }
                }
                RawPageLoadEvent::Complete { url } => {
                    let mut mutations = {
                        let _profile = crate::profile::span(crate::profile::Phase::HtmlParse);
                        parser.finish()
                    };
                    mutations.retain(|mutation| !matches!(mutation, crate::DomMutation::CloseElement));
                    let _ = parser.take_resource_hints();
                    publish(ParsedPageLoadEvent::Complete { url, source_bytes: pending_source_bytes, mutations });
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
fn spawn_html_parser_worker(
    raw: std::sync::mpsc::Receiver<RawPageLoadEvent>,
    output: std::sync::mpsc::SyncSender<ParsedPageLoadEvent>,
    initial_url: String,
    options: PageLoadOptions,
    cancelled: Arc<std::sync::atomic::AtomicBool>,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(html_parser_job(raw, output, initial_url, options, cancelled, wake))
}

pub(crate) fn spawn_parsed_page_load(
    url: String,
    options: PageLoadOptions,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
) -> ParsedPageLoadReceiver {
    let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let receiver_cancelled = cancelled.clone();
    let (raw_tx, raw_rx) = std::sync::mpsc::sync_channel(2);
    let raw_tx = Arc::new(raw_tx);
    let raw_wake = Some(Arc::downgrade(&raw_tx));
    let (tx, rx) = std::sync::mpsc::sync_channel(2);
    navigation_workers::spawn_parser(html_parser_job(raw_rx, tx, url.clone(), options.clone(), cancelled.clone(), wake));
    let control = DocumentStreamControl { cancelled: Some(cancelled.clone()), ..Default::default() };
    let profile_epoch = crate::profile::epoch();
    navigation_workers::spawn_fetch(move || {
        let _profile = crate::profile::span(crate::profile::Phase::HtmlFetch);
        let started = crate::profile::is_enabled().then(std::time::Instant::now);
        let loaded = load_parsed_document_streaming_chunks(&url, &options, &control, |url, html| {
            send_raw_html_owned(&raw_tx, &cancelled, &url, html);
        });
        if let Some(started) = started {
            crate::profile::record_resource_for(profile_epoch, "document", &url, "load",
                loaded.as_ref().map_or(0, |load| load.decoded_bytes), started.elapsed());
        }
        if control.check().is_err() { return; }
        let final_url = match loaded {
            Ok(ParsedDocumentLoad { final_url, svg_markup: Some(markup), .. }) => {
                let _ = send_raw_html_event(&raw_tx, RawPageLoadEvent::SvgDocument { url: final_url.clone(), markup });
                final_url
            }
            Ok(load) => load.final_url,
            Err(error) => {
                if let Some(response) = options.document_response.as_ref()
                    && let Ok(mut response) = response.lock() {
                    response.load_failed = true;
                }
                send_raw_html_owned(&raw_tx, &cancelled, &url, error_page(&url, &error));
                url
            }
        };
        let _ = send_raw_html_event(&raw_tx, RawPageLoadEvent::Complete { url: final_url });
    });
    ParsedPageLoadReceiver { rx, cancelled: receiver_cancelled, raw_wake }
}

pub fn spawn_page_load<F>(url: String, options: PageLoadOptions, mut on_event: F)
where
    F: FnMut(PageLoadEvent) + Send + 'static,
{
    let profile_epoch = crate::profile::epoch();
    let profile_fetch = crate::profile::span(crate::profile::Phase::HtmlFetch);
    std::thread::spawn(move || {
        let started = crate::profile::is_enabled().then(std::time::Instant::now);
        let loaded = load_document_streaming_chunks(&url, &options, |url, html| {
            on_event(PageLoadEvent::Chunk { url, html });
        });
        if let Some(started) = started {
            crate::profile::record_resource_for(
                profile_epoch,
                "document",
                &url,
                "load",
                loaded.as_ref().map_or(0, |(html, _)| html.len()),
                started.elapsed(),
            );
        }
        drop(profile_fetch);
        let event = match loaded {
            Ok((html, final_url)) => PageLoadEvent::Complete {
                url: final_url,
                html,
            },
            Err(e) => {
                let html = error_page(&url, &e);
                on_event(PageLoadEvent::Chunk {
                    url: url.clone(),
                    html: html.clone(),
                });
                PageLoadEvent::Complete {
                    url: url.clone(),
                    html,
                }
            }
        };
        on_event(event);
    });
}

fn load_document_streaming_chunks<F>(
    url: &str,
    options: &PageLoadOptions,
    mut on_chunk: F,
) -> Result<(String, String), String>
where
    F: FnMut(String, String),
{
    let (body, final_url, kind) =
        load_document_streaming_chunks_controlled(url, options, &DocumentStreamControl::default(), &mut on_chunk)?;
    if kind == crate::MarkupKind::Svg {
        // This loader's consumers take HTML only: an SVG document shows as
        // its image, as before SVG documents loaded as documents.
        let html = media_document_with_content_type(&final_url, MediaKind::Image, Some("image/svg+xml"));
        on_chunk(final_url.clone(), html.clone());
        return Ok((html, final_url));
    }
    Ok((body, final_url))
}

fn load_parsed_document_streaming_chunks<F>(
    url: &str,
    options: &PageLoadOptions,
    control: &DocumentStreamControl,
    mut on_chunk: F,
) -> Result<ParsedDocumentLoad, String>
where
    F: FnMut(String, String),
{
    let control = DocumentStreamControl { decoded_reads: true, stream_only: true, ..control.clone() };
    let mut decoded_bytes = 0usize;
    let (body, final_url, kind) = load_document_streaming_chunks_controlled(url, options, &control, |url, html| {
        decoded_bytes = decoded_bytes.saturating_add(html.len());
        on_chunk(url, html);
    })?;
    let svg_markup = (kind == crate::MarkupKind::Svg).then(|| {
        decoded_bytes = body.len();
        body
    });
    Ok(ParsedDocumentLoad { final_url, decoded_bytes, svg_markup })
}

/// The document at `url`: an HTML document streamed through `on_chunk`
/// and returned with its final URL and `MarkupKind::Html`, or a standalone
/// SVG document (`MarkupKind::Svg`) returned whole, never chunked.
fn load_document_streaming_chunks_controlled<F>(
    url: &str,
    options: &PageLoadOptions,
    control: &DocumentStreamControl,
    mut on_chunk: F,
) -> Result<(String, String, crate::MarkupKind), String>
where
    F: FnMut(String, String),
{
    use crate::MarkupKind::Html;
    control.check()?;
    if url.starts_with("about:") {
        let html = about_document_html(url).to_string();
        on_chunk(url.to_string(), html.clone());
        return Ok((html, url.to_string(), Html));
    }
    // A file has no content type: its `.svg` extension makes it an SVG
    // document (a response's MIME type decides instead: `svg_document_type`).
    if options.request_body.is_none()
        && options.request_method.eq_ignore_ascii_case("get")
        && reqwest::Url::parse(url).is_ok_and(|url| url.scheme() == "file"
            && url.path().to_ascii_lowercase().ends_with(".svg"))
        && let Ok(path) = local_resource_path(url)
        // An object reports a failed document load and shows its fallback.
        // Ordinary navigation retains the broken image document below.
        && (path.is_file() || options.document_response.is_some())
    {
        let bytes = std::fs::read(&path).map_err(|e| format!("failed to read file {}: {e}", path.display()))?;
        return Ok((decode_svg_document(&bytes, None), url.to_string(), crate::MarkupKind::Svg));
    }
    if options.request_body.is_none()
        && options.request_method.eq_ignore_ascii_case("get")
        && reqwest::Url::parse(url).is_ok_and(|url| url.scheme() == "file")
        && let Some(kind) = media_kind_from_url(url)
    {
        let html = media_document(url, kind);
        on_chunk(url.to_string(), html.clone());
        return Ok((html, url.to_string(), Html));
    }
    if url.starts_with("file:") {
        let path = local_resource_path(url)?;
        let file = std::fs::File::open(&path)
            .map_err(|e| format!("failed to read file {}: {e}", path.display()))?;
        let content_type = path.extension().and_then(|extension| extension.to_str())
            .filter(|extension| matches!(extension.to_ascii_lowercase().as_str(), "html" | "htm" | "xhtml"))
            .map(|_| "text/html");
        return stream_resource_reader_controlled(file, url.to_string(), content_type, options, control, on_chunk)
            .map(|(html, url)| (html, url, Html));
    }
    // Remote media needs response MIME precedence, including over headerless snapshots.
    if media_kind_from_url(url).is_some() {
        return fetch_document_streaming_chunks_controlled(url, options, control, on_chunk);
    }
    if options.request_body.is_none()
        && options.request_method.eq_ignore_ascii_case("get")
        && options.embedding_ancestors.is_empty()
        && let Some(cache_dir) = options.cache_dir.as_deref()
        && !should_bypass_snapshot_cache(url)
    {
        return cached_fetch_document_streaming_chunks_controlled(url, cache_dir, options, control, on_chunk);
    }
    fetch_document_streaming_chunks_controlled(url, options, control, on_chunk)
}

#[cfg(test)]
fn stream_document_reader<R, F>(
    reader: R,
    final_url: String,
    options: &PageLoadOptions,
    on_chunk: F,
) -> Result<(String, String), String>
where
    R: Read,
    F: FnMut(String, String),
{
    stream_document_reader_controlled(reader, final_url, options, &DocumentStreamControl::default(), on_chunk)
}

fn stream_document_reader_controlled<R, F>(
    mut reader: R,
    final_url: String,
    options: &PageLoadOptions,
    control: &DocumentStreamControl,
    mut on_chunk: F,
) -> Result<(String, String), String>
where
    R: Read,
    F: FnMut(String, String),
{
    let mut decoder = encoding_rs::UTF_8.new_decoder();
    let mut html = String::new();
    let collect_body = !control.stream_only || !control.decoded_reads;
    let mut pending_emit = String::new();
    let mut sent_preview = false;
    let mut sent_head = false;
    let mut awaiting_body = false;
    let mut next_preview_at = options.preview_after_bytes.max(1024);
    let preview_interval = options.preview_interval_bytes.max(32 * 1024);
    let mut buf = [0u8; 16 * 1024];
    let mut bytes_read = 0usize;
    loop {
        control.check()?;
        let read = {
            let _read = crate::profile::span(crate::profile::Phase::HtmlRead);
            reader.read(&mut buf)
        };
        let n = read.map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        bytes_read = bytes_read.saturating_add(n);
        if bytes_read > MAX_DOCUMENT_BYTES || is_binary_document_chunk(&buf[..n], bytes_read == n) {
            return Err("refusing binary or oversized document input".to_string());
        }
        let text = decode_streaming_text(&mut decoder, &buf[..n], false);
        if !text.is_empty() {
            if collect_body { append_document_aggregate(&mut html, &text); }
            if control.decoded_reads {
                on_chunk(final_url.clone(), text);
            } else if options.emit_preview {
                pending_emit.push_str(&text);
                let whitespace_only = text.as_bytes().iter().all(u8::is_ascii_whitespace);
                let head_complete = !sent_head && contains_head_end(&pending_emit);
                if html.len() >= next_preview_at
                    || should_emit_early_preview(&html, sent_preview)
                    || head_complete
                    || (awaiting_body && !whitespace_only)
                {
                    // A head-only preview must not consume the body's early delivery.
                    // Whitespace keeps the one-shot release armed without extra previews.
                    awaiting_body = (awaiting_body && whitespace_only)
                        || (head_complete && head_preview_needs_body(&pending_emit));
                    on_chunk(final_url.clone(), std::mem::take(&mut pending_emit));
                    sent_preview = true;
                    sent_head |= head_complete;
                    while next_preview_at <= html.len() {
                        next_preview_at = next_preview_at.saturating_add(preview_interval);
                    }
                }
            }
        }
    }
    control.check()?;
    let tail = decode_streaming_text(&mut decoder, &[], true);
    if !tail.is_empty() {
        if collect_body { append_document_aggregate(&mut html, &tail); }
        if control.decoded_reads {
            on_chunk(final_url.clone(), tail);
        } else if options.emit_preview {
            pending_emit.push_str(&tail);
        }
    }
    if options.emit_preview && !pending_emit.is_empty() {
        on_chunk(final_url.clone(), pending_emit);
    }
    control.check()?;
    Ok((html, final_url))
}

#[cfg(test)]
fn stream_resource_reader<R, F>(
    reader: R,
    final_url: String,
    content_type: Option<&str>,
    options: &PageLoadOptions,
    on_chunk: F,
) -> Result<(String, String), String>
where
    R: Read,
    F: FnMut(String, String),
{
    stream_resource_reader_controlled(reader, final_url, content_type, options, &DocumentStreamControl::default(), on_chunk)
}

fn stream_resource_reader_controlled<R, F>(
    reader: R,
    final_url: String,
    content_type: Option<&str>,
    options: &PageLoadOptions,
    control: &DocumentStreamControl,
    mut on_chunk: F,
) -> Result<(String, String), String>
where
    R: Read,
    F: FnMut(String, String),
{
    control.check()?;
    use std::io::BufRead;
    let mime = content_type.and_then(|value| value.parse::<mime::Mime>().ok());
    let explicit_html = mime.as_ref().is_some_and(|mime| {
        matches!(mime.essence_str(), "text/html" | "application/xhtml+xml")
    });
    let unsupported_type = mime.as_ref().is_some_and(|mime| {
        mime.type_() != mime::TEXT
            && !matches!(mime.essence_str(),
                "application/xhtml+xml" | "application/xml" | "application/octet-stream")
            && mime.suffix() != Some(mime::XML)
    });
    let mut reader = std::io::BufReader::with_capacity(16 * 1024, reader);
    // Explicit HTML continues through the guarded reader, even if its bytes are garbage.
    if !explicit_html
        && (unsupported_type
            || is_binary_document_chunk({
                let _read = crate::profile::span(crate::profile::Phase::HtmlRead);
                reader.fill_buf()
            }.map_err(|e| e.to_string())?, true))
    {
        let html = download_document(&final_url);
        on_chunk(final_url.clone(), html.clone());
        return Ok((html, final_url));
    }
    stream_document_reader_controlled(reader, final_url, options, control, on_chunk)
}

fn is_binary_document_chunk(bytes: &[u8], first_chunk: bool) -> bool {
    if first_chunk
        && (bytes.starts_with(b"ID3")
            || bytes.starts_with(b"OggS")
            || bytes.starts_with(b"fLaC")
            || bytes.starts_with(b"RIFF")
            || bytes.starts_with(b"\x1a\x45\xdf\xa3")
            || bytes.starts_with(b"\x89PNG")
            || bytes.starts_with(b"\xff\xd8\xff")
            || bytes.starts_with(b"%PDF-")
            || bytes.get(4..8) == Some(b"ftyp")
            || bytes
                .get(..2)
                .is_some_and(|head| head[0] == 0xff && head[1] & 0xe0 == 0xe0))
    {
        return true;
    }
    bytes
        .iter()
        .any(|&byte| byte == 0 || (byte < 0x20 && !matches!(byte, b'\t' | b'\n' | b'\x0c' | b'\r')))
}

#[cfg(test)]
fn cached_fetch_document_streaming_chunks<F>(
    url: &str,
    cache_dir: &str,
    options: &PageLoadOptions,
    on_chunk: F,
) -> Result<(String, String), String>
where
    F: FnMut(String, String),
{
    cached_fetch_document_streaming_chunks_controlled(url, cache_dir, options, &DocumentStreamControl::default(), on_chunk)
        .map(|(body, final_url, _)| (body, final_url))
}

fn cached_fetch_document_streaming_chunks_controlled<F>(
    url: &str,
    cache_dir: &str,
    options: &PageLoadOptions,
    control: &DocumentStreamControl,
    mut on_chunk: F,
) -> Result<(String, String, crate::MarkupKind), String>
where
    F: FnMut(String, String),
{
    use crate::MarkupKind::Html;
    control.check()?;
    // Raw snapshots have no response security headers, including on memory hits.
    if !options.embedding_ancestors.is_empty() {
        return fetch_document_streaming_chunks_controlled(url, options, control, on_chunk);
    }
    let key = raw_cache_key(cache_dir, url);
    let path = url_cache_path(url, cache_dir);
    let url_path = format!("{}.url", path.display());
    let final_url = || {
        std::fs::read_to_string(&url_path)
            .map(|s| s.trim().to_string())
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| url.to_string())
    };
    if let Some(data) = raw_cache_get(&key) {
        let mut request = crate::network_log::Request::new("document", url, "memory-cache");
        let result = stream_document_reader_controlled(std::io::Cursor::new(data.as_slice()), final_url(), options, control, on_chunk);
        request.finish(data.len(), result.as_ref().err().map(String::as_str));
        return result.map(|(html, final_url)| (html, final_url, Html));
    }
    if let Ok(file) = std::fs::File::open(&path) {
        let mut request = crate::network_log::Request::new("document", url, "disk-cache");
        let bytes = file.metadata().map_or(0, |m| m.len() as usize);
        let final_url = final_url();
        // Cold disk hits still need the decoded body to populate the raw cache.
        let result = stream_document_reader_controlled(file, final_url, options, &control.collecting(), &mut on_chunk);
        request.finish(bytes, result.as_ref().err().map(String::as_str));
        let (html, final_url) = result?;
        raw_cache_put(key, Arc::new(html.as_bytes().to_vec()));
        return Ok((if control.stream_only { String::new() } else { html }, final_url, Html));
    }

    let (body, final_url, kind) = fetch_document_streaming_chunks_controlled(
        url,
        &PageLoadOptions {
            embedding_ancestors: options.embedding_ancestors.clone(),
            cache_dir: None,
            emit_preview: options.emit_preview,
            preview_after_bytes: options.preview_after_bytes,
            preview_interval_bytes: options.preview_interval_bytes,
            load_images: options.load_images,
            request_method: options.request_method.clone(),
            request_body: options.request_body.clone(),
            request_content_type: options.request_content_type.clone(),
            cookie_jar: options.cookie_jar.clone(),
            document_response: options.document_response.clone(),
        },
        control,
        &mut on_chunk,
    )?;
    // An SVG document is not snapshotted: the snapshot would replay as HTML.
    if kind == crate::MarkupKind::Svg { return Ok((body, final_url, kind)); }
    let body = Arc::new(body);
    raw_cache_put(key, Arc::new(body.as_bytes().to_vec()));
    enqueue_cache_text(path, body.clone());
    if final_url != url {
        enqueue_cache_text(
            std::path::PathBuf::from(url_path),
            Arc::new(final_url.clone()),
        );
    }
    Ok((if control.stream_only { String::new() } else { (*body).clone() }, final_url, Html))
}

fn fetch_document_streaming_chunks_controlled<F>(
    url: &str,
    options: &PageLoadOptions,
    control: &DocumentStreamControl,
    mut on_chunk: F,
) -> Result<(String, String, crate::MarkupKind), String>
where
    F: FnMut(String, String),
{
    use crate::MarkupKind::Html;
    // HTTP success/empty-response checks and snapshot persistence require a body.
    let collecting = control.collecting();
    let control = &collecting;
    let do_fetch = |client: &reqwest::blocking::Client,
                    on_chunk: &mut dyn FnMut(String, String)|
     -> Result<(String, String, bool, crate::MarkupKind), (String, bool)> {
        let mut request = crate::network_log::Request::new("document", url, "network");
        let mut bytes = 0usize;
        let active = request.active();
        let mut observed = |url, html: String| {
            if active { bytes = bytes.saturating_add(html.len()); }
            on_chunk(url, html);
        };
        let on_chunk: &mut dyn FnMut(String, String) = &mut observed;
        let result = (|| {
        control.check().map_err(|err| (err, true))?;
        let method = reqwest::Method::from_bytes(options.request_method.as_bytes())
            .unwrap_or(reqwest::Method::GET);
        let mut req = client
            .request(method, url)
            .header(
                "Accept",
                "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
            )
            .header("Sec-Fetch-Dest", "document")
            .header("Sec-Fetch-Mode", "navigate")
            .header("Sec-Fetch-Site", "none")
            .header("Sec-Fetch-User", "?1")
            .header("Upgrade-Insecure-Requests", "1");
        if let Some(content_type) = options.request_content_type.as_deref() {
            req = req.header("Content-Type", content_type);
        }
        if let Some(cookie_header) = options
            .cookie_jar
            .as_ref()
            .and_then(|jar| jar.lock().ok())
            .and_then(|jar| jar.cookie_header(url))
        {
            req = req.header(reqwest::header::COOKIE, cookie_header);
        }
        if let Some(body) = options.request_body.clone() {
            req = req.body(body);
        }
        let resp = req.send().map_err(|e| (crate::http_error_message(&e), false))?;
        request.response(&resp);
        let final_url = resp.url().to_string();
        let status = resp.status();
        let headers = resp.headers().clone();
        // A policy rejection is terminal: do not retry with the lenient client.
        frame_policy::validate(resp.url(), &headers, &options.embedding_ancestors)
            .map_err(|err| (err, true))?;
        if let Some(cookie_jar) = options.cookie_jar.as_ref()
            && let Ok(mut jar) = cookie_jar.lock()
        {
            jar.store_from_headers(&final_url, &headers);
        }
        if let Some(response) = options.document_response.as_ref()
            && let Ok(mut response) = response.lock()
        {
            response.content_language = headers.get(reqwest::header::CONTENT_LANGUAGE)
                .and_then(|value| value.to_str().ok()).map(|value| value.trim().to_owned());
        }
        if !status.is_success() {
            return Err((format!("HTTP {status} loading {final_url}"), false));
        }
        // A navigation to an `image/svg+xml` response is an SVG document:
        // its MIME type decides, whatever the URL's extension.
        let content_type = headers.get(reqwest::header::CONTENT_TYPE).and_then(|value| value.to_str().ok());
        if options.request_body.is_none()
            && options.request_method.eq_ignore_ascii_case("get")
            && svg_document_type(content_type)
        {
            let bytes = resp.bytes().map_err(|e| (e.to_string(), true))?;
            return Ok((decode_svg_document(&bytes, content_type), final_url, true, crate::MarkupKind::Svg));
        }
        if options.request_body.is_none()
            && options.request_method.eq_ignore_ascii_case("get")
            && let Some(kind) = media_kind_from_response(
                &final_url,
                headers.get(reqwest::header::CONTENT_TYPE).and_then(|value| value.to_str().ok()),
            )
        {
            let content_type = headers.get(reqwest::header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok());
            let html = media_document_with_content_type(&final_url, kind, content_type);
            on_chunk(final_url.clone(), html.clone());
            return Ok((html, final_url, true, Html));
        }
        let saw_streamed_bytes = true;
        let content_type = headers
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok());
        stream_resource_reader_controlled(resp, final_url, content_type, options, control, on_chunk)
            .map(|(html, final_url)| (html, final_url, saw_streamed_bytes, Html))
            .map_err(|e| (e, saw_streamed_bytes))
        })();
        request.finish(bytes, result.as_ref().err().map(|(error, _)| error.as_str()));
        result
    };

    match do_fetch(&crate::http_client(), &mut on_chunk) {
        Ok((body, final_url, _, kind)) if !body.is_empty() => Ok((body, final_url, kind)),
        Err((err, true)) => Err(err),
        Err((_, false)) => match do_fetch(&crate::http_client_lenient(), &mut on_chunk) {
            Ok((body, final_url, _, kind)) if !body.is_empty() => Ok((body, final_url, kind)),
            Ok((_, final_url, _, _)) => Err(format!("empty streamed document from {final_url}")),
            Err((err, _)) => Err(err),
        },
        Ok((_, _, true, _)) => Err("empty streamed document".to_string()),
        Ok((_, _, false, _)) => match do_fetch(&crate::http_client_lenient(), &mut on_chunk) {
            Ok((body, final_url, _, kind)) if !body.is_empty() => Ok((body, final_url, kind)),
            Ok((_, final_url, _, _)) => Err(format!("empty streamed document from {final_url}")),
            Err((err, _)) => Err(err),
        },
    }
}

/// Whether a navigation response's `Content-Type` makes it a standalone SVG
/// document (`image/svg+xml`). Its MIME type decides; a URL's `.svg`
/// extension counts only for a file, which has no content type.
fn svg_document_type(content_type: Option<&str>) -> bool {
    content_type.and_then(|value| value.parse::<mime::Mime>().ok())
        .is_some_and(|mime| mime.essence_str() == "image/svg+xml")
}

/// The text of a standalone SVG document. A byte order mark decides first,
/// then the `Content-Type` charset, then the XML declaration's `encoding`,
/// else UTF-8; undecodable bytes become U+FFFD (XML's fatal decoding
/// errors are not reported: `data/wcdoc/cssgaps.md` row 57).
fn decode_svg_document(bytes: &[u8], content_type: Option<&str>) -> String {
    let label = content_type.and_then(|value| value.parse::<mime::Mime>().ok())
        .and_then(|mime| mime.get_param(mime::CHARSET).map(|charset| charset.as_str().to_owned()))
        .or_else(|| xml_declared_encoding(bytes));
    let encoding = label.and_then(|label| encoding_rs::Encoding::for_label(label.trim().as_bytes()))
        .unwrap_or(encoding_rs::UTF_8);
    encoding.decode(bytes).0.into_owned()
}

/// The `encoding` of an ASCII-compatible XML declaration (`<?xml version="1.0"
/// encoding="ISO-8859-1"?>`).
fn xml_declared_encoding(bytes: &[u8]) -> Option<String> {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(256)]);
    let declaration = head.strip_prefix("<?xml")?;
    let declaration = &declaration[..declaration.find("?>")?];
    let value = declaration[declaration.find("encoding")? + "encoding".len()..].trim_start().strip_prefix('=')?.trim_start();
    let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let value = &value[1..];
    Some(value[..value.find(quote)?].to_string())
}

#[derive(Clone, Copy)]
enum MediaKind {
    Video,
    Audio,
    Hls,
    Image,
}

fn media_kind_from_url(url: &str) -> Option<MediaKind> {
    let parsed = reqwest::Url::parse(url).ok()?;
    let path = parsed.path().to_ascii_lowercase();
    let extension = path.rsplit('.').next()?;
    match extension {
        "png" | "apng" | "jpg" | "jpeg" | "jpe" | "jfif" | "pjpeg" | "pjp"
        | "gif" | "webp" | "bmp" | "dib" | "avif" | "avifs" | "jxl" | "svg"
        | "svgz" | "ico" | "cur" | "tif" | "tiff" | "tga" | "dds" | "exr"
        | "hdr" | "pbm" | "pgm" | "ppm" | "pnm" | "pam" | "qoi" | "ff"
        | "heic" | "heif" | "heics" | "heifs" | "jp2" | "j2k" | "jpf" | "jpx"
        | "jpm" | "mj2" | "psd" | "pcx" | "xbm" | "xpm"
            if matches!(parsed.scheme(), "http" | "https" | "file") => Some(MediaKind::Image),
        "m3u8" => Some(MediaKind::Hls),
        "mp4" | "m4v" | "mov" | "webm" | "ogv" | "y4m" => Some(MediaKind::Video),
        "mp3" | "m4a" | "aac" | "ogg" | "oga" | "opus" | "flac" | "wav" | "wave" | "weba" => {
            Some(MediaKind::Audio)
        }
        _ => None,
    }
}

fn media_kind_from_content_type(content_type: &str) -> Option<MediaKind> {
    if crate::video::source_hls_mime(content_type) { return Some(MediaKind::Hls); }
    let mime: mime::Mime = content_type.parse().ok()?;
    match mime.type_() {
        mime::VIDEO => Some(MediaKind::Video),
        mime::AUDIO => Some(MediaKind::Audio),
        mime::IMAGE => Some(MediaKind::Image),
        mime::APPLICATION if mime.essence_str() == "application/mp4" => Some(MediaKind::Video),
        _ => None,
    }
}

fn media_kind_from_response(url: &str, content_type: Option<&str>) -> Option<MediaKind> {
    content_type.and_then(media_kind_from_content_type).or_else(|| {
        let mime = content_type.and_then(|value| value.parse::<mime::Mime>().ok());
        // A generic response may still identify its media format through the final URL.
        // An explicit HTML MIME type must keep the existing guarded HTML path.
        if mime.as_ref().is_none_or(|mime| mime.essence_str() == "application/octet-stream") {
            media_kind_from_url(url)
        } else {
            None
        }
    })
}

fn media_document(url: &str, kind: MediaKind) -> String {
    media_document_with_content_type(url, kind, None)
}

fn media_document_with_content_type(url: &str, kind: MediaKind, content_type: Option<&str>) -> String {
    let name = reqwest::Url::parse(url)
        .ok()
        .and_then(|parsed| parsed.path_segments()?.next_back().map(str::to_string))
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Media".to_string());
    let src = escape_html(url).replace('"', "&quot;");
    if matches!(kind, MediaKind::Image) {
        let alt = escape_html(&name).replace('"', "&quot;");
        return format!(
            "<!doctype html><html><head><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{}</title><style>html,body{{margin:0;width:100%;height:100%;background:#202124}}body{{display:flex;align-items:center;justify-content:center}}img{{display:block;max-width:100vw;max-height:100vh;object-fit:contain}}</style></head><body><img id=\"image-document\" src=\"{src}\" alt=\"{alt}\"></body></html>",
            escape_html(&name)
        );
    }
    let tag = match kind {
        MediaKind::Video | MediaKind::Hls => "video",
        MediaKind::Audio => "audio",
        MediaKind::Image => unreachable!(),
    };
    let declared_type = content_type.filter(|value| media_kind_from_content_type(value).is_some())
        .or_else(|| matches!(kind, MediaKind::Hls).then_some("application/vnd.apple.mpegurl"));
    let media_type = declared_type.map(|value| {
        format!(" data-media-type=\"{}\"", escape_html(value).replace('"', "&quot;"))
    }).unwrap_or_default();
    format!(
        "<!doctype html><html><head><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{}</title><style>html,body{{margin:0;width:100%;height:100%;background:#111}}body{{display:flex;align-items:center;justify-content:center}}video{{width:100%;height:100%;object-fit:contain}}audio{{width:min(600px,calc(100% - 32px))}}</style></head><body><{tag} controls preload=\"metadata\" src=\"{src}\"{media_type}></{tag}></body></html>",
        escape_html(&name)
    )
}

fn download_document(url: &str) -> String {
    let parsed = reqwest::Url::parse(url).ok().filter(|parsed| {
        matches!(parsed.scheme(), "http" | "https" | "file")
    });
    let name = parsed.as_ref()
        .and_then(|parsed| parsed.path_segments()?.next_back())
        .filter(|name| !name.is_empty())
        .unwrap_or("Download");
    let name = escape_html(name).replace('"', "&quot;");
    let link = if parsed.is_some() {
        let href = escape_html(url).replace('"', "&quot;");
        format!("<a download=\"{name}\" href=\"{href}\">Download</a>")
    } else {
        String::new()
    };
    format!(
        "<!doctype html><html><head><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{name}</title></head><body><h1>{name}</h1>{link}</body></html>"
    )
}

fn build_page_document(
    renderer: &mut crate::Renderer,
    html: &str,
    url: &str,
    viewport_w: f32,
    viewport_h: f32,
    options: &PageLoadOptions,
    preview: bool,
) -> crate::Document {
    let cache_dir_for_css = options.cache_dir.clone();
    let cache_dir_for_stream_css = options.cache_dir.clone();
    let cache_dir_for_images = options.cache_dir.clone();
    let image_loader = if options.load_images && !preview {
        cache_dir_for_images.map(|cache_dir| {
            std::sync::Arc::new(move |src: &str| {
                cached_fetch_bytes_arc(src, &cache_dir)
                    .ok()
                    .and_then(crate::html::decode_image_bytes_arc)
            }) as crate::ImageLoader
        })
    } else {
        None
    };
    let stylesheet_loader: crate::StylesheetLoader = if preview {
        std::sync::Arc::new(|_| Ok(String::new()))
    } else {
        std::sync::Arc::new(move |css_url| {
            fetch_text_resource(css_url, cache_dir_for_css.as_deref())
        })
    };
    let streaming_stylesheet_loader: Option<crate::StreamingStylesheetLoader> = if preview {
        None
    } else {
        Some(std::sync::Arc::new(move |css_url, emit| {
            fetch_text_resource_streaming(css_url, cache_dir_for_stream_css.as_deref(), emit)
        }))
    };
    let resource_stylesheet_scheduler: Option<crate::ResourceStylesheetScheduler> = if preview {
        None
    } else {
        let cache_dir = options.cache_dir.clone();
        Some(Arc::new(move |css_url, media, subscriber| {
            schedule_resource_stylesheet(css_url, media, cache_dir.as_deref(), subscriber)
        }))
    };

    crate::load_html_with_resource_loaders_and_initial_layout(
        html,
        url,
        viewport_w,
        viewport_h,
        renderer.component_registry.clone(),
        Some(renderer),
        Some(stylesheet_loader),
        streaming_stylesheet_loader,
        image_loader,
        options.load_images && !preview,
        !preview,
        true,
        std::time::Duration::ZERO,
        true,
        resource_stylesheet_scheduler,
        crate::MarkupKind::Html,
    )
}

fn scan_html_chunk_for_resources(
    parser: &mut crate::StreamingParser,
    chunk: &[u8],
    options: &PageLoadOptions,
    state: &Arc<Mutex<PreloadState>>,
) {
    for mutation in parser.feed(chunk) {
        match mutation {
            crate::DomMutation::ResourceHint { kind, url } => {
                schedule_preload(kind, url, options, state);
            }
            crate::DomMutation::StylesheetHint { url, .. } => {
                schedule_preload(crate::ResourceKind::Stylesheet, url, options, state);
            }
            _ => {}
        }
    }
    // The mutations above already deliver these hints; do not retain a second
    // URL list for the lifetime of a progressively loaded document.
    let _ = parser.take_resource_hints();
}

fn schedule_preload(
    kind: crate::ResourceKind,
    url: String,
    options: &PageLoadOptions,
    state: &Arc<Mutex<PreloadState>>,
) {
    if !matches!(kind, crate::ResourceKind::Stylesheet)
        && !(matches!(kind, crate::ResourceKind::Image) && options.load_images)
    {
        return;
    }
    let ready = match kind {
        crate::ResourceKind::Stylesheet => {
            crate::cached_parsed_stylesheet_shared(&crate::stylesheet_loader_cache_key(&url, "")).is_some()
        }
        crate::ResourceKind::Image => crate::cached_decoded_image_ready(&url).is_some(),
        _ => false,
    };
    if ready {
        return;
    }
    let key = format!("{kind:?}\n{url}");
    {
        let Ok(mut state) = state.lock() else {
            return;
        };
        if !state.scheduled.insert(key) {
            return;
        }
    }

    match kind {
        crate::ResourceKind::Stylesheet => {
            let cache_dir = options.cache_dir.clone();
            // A speculative hint may be skipped on contention; the required
            // link load is independently scheduled when parsing discovers it.
            let _ = schedule_resource_stylesheet(url, String::new(), cache_dir.as_deref(), None);
        }
        crate::ResourceKind::Image if options.load_images => {
            preload_selected_image(url, options.cache_dir.clone());
        }
        _ => {}
    }
}

pub(crate) fn preload_selected_image(url: String, cache_dir: Option<String>) {
    crate::spawn_image_resource_task_with_priority(crate::ResourceTaskPriority::Background, move || {
        let loader = cache_dir.map(|cache_dir| {
            std::sync::Arc::new(move |src: &str| {
                let bytes = crate::loading::cached_fetch_bytes_arc(src, &cache_dir)?;
                crate::html::decode_image_bytes_arc(bytes.clone()).ok_or_else(|| {
                    format!("unsupported image bytes: {} bytes from {src}", bytes.len())
                })
            }) as std::sync::Arc<
                dyn Fn(&str) -> Result<crate::html::DecodedImage, String> + Send + Sync + 'static,
            >
        });
        let _ = crate::cached_decoded_image_result(&url, loader.as_deref());
    });
}

pub fn load_document_progressive<F>(
    url: &str,
    options: &PageLoadOptions,
    mut preview: F,
) -> Result<(String, String), String>
where
    F: FnMut(String, String),
{
    let mut stream_options = options.clone();
    stream_options.emit_preview = true;
    let mut parser = crate::StreamingParser::new(url);
    let state = Arc::new(Mutex::new(PreloadState::default()));
    let mut html = String::new();
    let mut bytes_read = 0usize;
    let mut sent_preview = false;
    let mut sent_head_preview = false;
    let mut awaiting_body = false;
    let mut next_preview_at = options.preview_after_bytes.max(1024);
    let preview_interval = options.preview_interval_bytes.max(32 * 1024);

    load_document_streaming_chunks(url, &stream_options, |chunk_url, chunk| {
        scan_html_chunk_for_resources(&mut parser, chunk.as_bytes(), options, &state);
        bytes_read = bytes_read.saturating_add(chunk.len());
        html.push_str(&chunk);
        let whitespace_only = chunk.as_bytes().iter().all(u8::is_ascii_whitespace);
        let head_complete = !sent_head_preview && contains_head_end(&html);
        if options.emit_preview
            && (bytes_read >= next_preview_at
                || should_emit_early_preview(&html, sent_preview)
                || head_complete
                || (awaiting_body && !whitespace_only))
        {
            awaiting_body = (awaiting_body && whitespace_only)
                || (head_complete && head_preview_needs_body(&html));
            preview(chunk_url, html.clone());
            sent_preview = true;
            sent_head_preview |= head_complete;
            while next_preview_at <= bytes_read {
                next_preview_at = next_preview_at.saturating_add(preview_interval);
            }
        }
    })
    .map(|(final_html, final_url)| {
        if options.emit_preview && !sent_preview && !final_html.is_empty() {
            preview(final_url.clone(), final_html.clone());
        }
        (final_html, final_url)
    })
}

/// Built-in resource-loader scheduling. Limit/Contended are not accepted;
/// required callers retain their sender and use the independent uncached fallback.
pub(crate) fn schedule_resource_stylesheet(
    css_url: String,
    media: String,
    cache_dir: Option<&str>,
    subscriber: Option<(usize, std::sync::mpsc::Sender<crate::types::PendingStylesheetResult>)>,
) -> crate::StylesheetSchedule {
    schedule_resource_stylesheet_with_wake(css_url, media, cache_dir, subscriber, None)
}

pub(crate) fn schedule_resource_stylesheet_with_wake<S: Into<crate::StylesheetSender>>(
    css_url: String,
    media: String,
    cache_dir: Option<&str>,
    subscriber: Option<(usize, S)>,
    wake: Option<crate::StylesheetWake>,
) -> crate::StylesheetSchedule {
    let ready = ready_css_bytes(&css_url, cache_dir);
    let cache_dir = cache_dir.map(str::to_string);
    let loader: crate::StylesheetLoader = {
        let cache_dir = cache_dir.clone();
        Arc::new(move |url| fetch_text_resource(url, cache_dir.as_deref()))
    };
    let stream: crate::StreamingStylesheetLoader = Arc::new(move |url, emit| {
        fetch_text_resource_streaming(url, cache_dir.as_deref(), emit)
    });
    crate::schedule_stylesheet_cached_with_ready_bytes_and_wake(
        crate::stylesheet_loader_cache_key(&css_url, &media), css_url, media, loader, Some(stream),
        subscriber.map(|(slot, sender)| (slot, sender.into())), ready, wake,
    )
}

pub(crate) struct ReadyCssBytes(Arc<Vec<u8>>);

/// Memory only: no disk fallback, byte decoding, or blocking mutex acquisition.
fn ready_css_bytes(url: &str, cache_dir: Option<&str>) -> Option<ReadyCssBytes> {
    let cache_dir = cache_dir?;
    if should_bypass_snapshot_cache(url) {
        return None;
    }
    let key = raw_cache_key(cache_dir, &css_raw_cache_url(url));
    RAW_RESOURCE_CACHE.try_lock().ok()?.get(&key).map(ReadyCssBytes)
}

impl ReadyCssBytes {
    pub(crate) fn decode(&self) -> Result<String, String> {
        let mut text = String::new();
        decode_cached_css_streaming(&self.0, |chunk| text.push_str(chunk))?;
        Ok(text)
    }
}

fn decode_cached_css_streaming(
    data: &[u8],
    mut on_chunk: impl FnMut(&str),
) -> Result<(), String> {
    let (http_encoding, bytes) = css_cache_body(data)?;
    let mut decoder = CssByteDecoder { http_encoding, ..Default::default() };
    for chunk in bytes.chunks(16 * 1024) {
        let text = decoder.push(chunk, false);
        if !text.is_empty() {
            on_chunk(&text);
        }
    }
    let tail = decoder.push(&[], true);
    if !tail.is_empty() {
        on_chunk(&tail);
    }
    Ok(())
}

pub fn fetch_text_resource(url: &str, cache_dir: Option<&str>) -> Result<String, String> {
    let mut text = String::new();
    fetch_text_resource_streaming(url, cache_dir, |chunk| text.push_str(chunk))?;
    Ok(text)
}

pub fn fetch_text_resource_streaming<F>(
    url: &str,
    cache_dir: Option<&str>,
    mut on_chunk: F,
) -> Result<(), String>
where
    F: FnMut(&str),
{
    let _profile_fetch = crate::profile::span(crate::profile::Phase::CssFetch);
    let mut decoder = CssByteDecoder::default();
    let cache_url = css_raw_cache_url(url);
    if let Some(cache_dir) = cache_dir
        && !should_bypass_snapshot_cache(url)
    {
        let key = raw_cache_key(cache_dir, &cache_url);
        if let Some(data) = raw_cache_get(&key) {
            if decode_cached_css_streaming(&data, &mut on_chunk).is_ok() {
                crate::network_log::Request::new("stylesheet", url, "memory-cache").finish(data.len(), None);
                return Ok(());
            }
        }
        let path = url_cache_path(&cache_url, cache_dir);
        if let Ok(mut file) = std::fs::File::open(&path) {
            if let Ok(http_encoding) = read_css_cache_header(&mut file) {
                decoder.http_encoding = http_encoding;
                let mut body = css_cache_header(http_encoding);
                let mut saw_bytes = false;
                let mut buf = [0u8; 16 * 1024];
                loop {
                    let n = file.read(&mut buf).map_err(|e| e.to_string())?;
                    if n == 0 {
                        break;
                    }
                    saw_bytes = true;
                    body.extend_from_slice(&buf[..n]);
                    let text = decoder.push(&buf[..n], false);
                    if !text.is_empty() {
                        on_chunk(&text);
                    }
                }
                if saw_bytes {
                    let tail = decoder.push(&[], true);
                    if !tail.is_empty() {
                        on_chunk(&tail);
                    }
                    raw_cache_put(key, Arc::new(body));
                    crate::network_log::Request::new("stylesheet", url, "disk-cache").finish(file.metadata().map_or(0, |m| m.len() as usize), None);
                    return Ok(());
                }
            }
            let _ = std::fs::remove_file(&path);
        }
        let mut body = Vec::new();
        fetch_text_resource_uncached_streaming(url, |bytes, http_encoding| {
            if body.is_empty() {
                body.extend_from_slice(&css_cache_header(http_encoding));
                decoder.http_encoding = http_encoding;
            }
            body.extend_from_slice(bytes);
            let text = decoder.push(bytes, false);
            if !text.is_empty() {
                on_chunk(&text);
            }
        })?;
        let tail = decoder.push(&[], true);
        if !tail.is_empty() {
            on_chunk(&tail);
        }
        let body = Arc::new(body);
        raw_cache_put(key, body.clone());
        enqueue_cache_bytes(path, body);
        return Ok(());
    }

    fetch_text_resource_uncached_streaming(url, |bytes, http_encoding| {
        decoder.http_encoding = http_encoding;
        let text = decoder.push(bytes, false);
        if !text.is_empty() {
            on_chunk(&text);
        }
    })?;
    let tail = decoder.push(&[], true);
    if !tail.is_empty() {
        on_chunk(&tail);
    }
    Ok(())
}

pub fn cached_fetch_bytes(url: &str, cache_dir: &str) -> Result<Vec<u8>, String> {
    cached_fetch_bytes_arc(url, cache_dir).map(|bytes| bytes.as_ref().clone())
}

pub fn cached_fetch_bytes_arc(url: &str, cache_dir: &str) -> Result<Arc<Vec<u8>>, String> {
    let _profile_fetch = crate::profile::span(crate::profile::Phase::ImageFetch);
    if url.starts_with("data:") {
        return crate::html::image_data_url_bytes(url)
            .map(Arc::new)
            .ok_or_else(|| format!("invalid data URL bytes: {url}"));
    }
    if should_bypass_snapshot_cache(url) {
        return fetch_bytes(url).map(Arc::new);
    }
    let key = format!("{cache_dir}\n{url}");
    let state = {
        let mut in_flight = BYTE_FETCH_IN_FLIGHT
            .lock()
            .map_err(|_| "byte fetch lock poisoned".to_string())?;
        if let Some(state) = in_flight.get(&key) {
            state.clone()
        } else {
            let state = Arc::new(ByteFetchState {
                result: Mutex::new(None),
                done: std::sync::Condvar::new(),
            });
            in_flight.insert(key.clone(), state.clone());
            drop(in_flight);
            let result = cached_fetch_bytes_uncached(url, cache_dir);
            if let Ok(mut slot) = state.result.lock() {
                *slot = Some(result);
                state.done.notify_all();
            }
            if let Ok(mut in_flight) = BYTE_FETCH_IN_FLIGHT.lock() {
                in_flight.remove(&key);
            }
            let slot = state
                .result
                .lock()
                .map_err(|_| "byte fetch result lock poisoned".to_string())?;
            return slot
                .as_ref()
                .expect("byte fetch result set")
                .as_ref()
                .cloned()
                .map_err(Clone::clone);
        }
    };
    let mut slot = state
        .result
        .lock()
        .map_err(|_| "byte fetch result lock poisoned".to_string())?;
    while slot.is_none() {
        slot = state
            .done
            .wait(slot)
            .map_err(|_| "byte fetch wait lock poisoned".to_string())?;
    }
    match slot.as_ref().expect("byte fetch result set") {
        Ok(bytes) => Ok(bytes.clone()),
        Err(err) => Err(err.clone()),
    }
}

fn cached_fetch_bytes_uncached(url: &str, cache_dir: &str) -> Result<Arc<Vec<u8>>, String> {
    if let Some(data) = cached_bytes_if_present(url, cache_dir) {
        crate::network_log::Request::new("resource", url, "cache").finish(data.len(), None);
        return Ok(data);
    }
    let data = Arc::new(fetch_bytes(url)?);
    cache_fetched_bytes_arc(url, cache_dir, data.clone());
    Ok(data)
}

pub(crate) fn cached_bytes_if_present(url: &str, cache_dir: &str) -> Option<Arc<Vec<u8>>> {
    if should_bypass_snapshot_cache(url) {
        return None;
    }
    let key = raw_cache_key(cache_dir, url);
    if let Some(data) = raw_cache_get(&key) {
        return Some(data);
    }
    let path = url_cache_path(url, cache_dir);
    if let Ok(data) = std::fs::read(&path) {
        if data.is_empty() {
            let _ = std::fs::remove_file(&path);
        } else {
            let data = Arc::new(data);
            raw_cache_put(key, data.clone());
            return Some(data);
        }
    }
    if let Some(scheme_end) = url.find("://") {
        let after = &url[scheme_end + 3..];
        if let Some(slash) = after.find('/') {
            let old_url = format!("{}/.{}", &url[..scheme_end + 3], &after[slash..]);
            let old_path = url_cache_path(&old_url, cache_dir);
            if let Ok(data) = std::fs::read(&old_path) {
                if data.is_empty() {
                    let _ = std::fs::remove_file(&old_path);
                } else {
                    let data = Arc::new(data);
                    raw_cache_put(key, data.clone());
                    enqueue_cache_bytes(path, data.clone());
                    return Some(data);
                }
            }
        }
    }
    None
}

pub(crate) fn cache_fetched_bytes(url: &str, cache_dir: &str, data: Vec<u8>) {
    cache_fetched_bytes_arc(url, cache_dir, Arc::new(data));
}

fn cache_fetched_bytes_arc(url: &str, cache_dir: &str, data: Arc<Vec<u8>>) {
    if should_bypass_snapshot_cache(url) {
        return;
    }
    let key = raw_cache_key(cache_dir, url);
    let path = url_cache_path(url, cache_dir);
    raw_cache_put(key, data.clone());
    enqueue_cache_bytes(path, data.clone());
}

pub(crate) fn local_resource_path(url: &str) -> Result<std::path::PathBuf, String> {
    if url.starts_with("file:") {
        reqwest::Url::parse(url)
            .map_err(|error| format!("invalid file URL: {error}"))?
            .to_file_path()
            .map_err(|_| format!("file URL cannot be converted to a local path: {url}"))
    } else {
        Ok(std::path::PathBuf::from(url))
    }
}

/// The serialized origin of an `http(s)` URL (`scheme://host[:port]`).
pub fn http_origin(url: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(url).ok()?;
    matches!(parsed.scheme(), "http" | "https").then(|| parsed.origin().ascii_serialization())
}

/// Whether a resource at `url` is cross-origin to a document at `base_url`
/// (HTML "same origin"). Only network origins are compared: a local file or
/// `data:` resource counts as same-origin to any document, and a network
/// resource is cross-origin to a document that has no network origin (its
/// origin is opaque, `Origin: null`).
pub fn is_cross_origin(url: &str, base_url: &str) -> bool {
    match (http_origin(url), http_origin(base_url)) {
        (Some(resource), Some(document)) => resource != document,
        (Some(_), None) => true,
        (None, _) => false,
    }
}

/// The CORS check (Fetch §3.2.3) for a response to a request without
/// credentials from `origin`: `Access-Control-Allow-Origin` is `*` or the
/// origin itself.
pub fn cors_allows(headers: &reqwest::header::HeaderMap, origin: &str) -> Result<(), String> {
    match headers.get("access-control-allow-origin").and_then(|value| value.to_str().ok()).map(str::trim) {
        Some("*") => Ok(()),
        Some(value) if value == origin => Ok(()),
        Some(value) => Err(format!("CORS: Access-Control-Allow-Origin {value:?} does not allow {origin}")),
        None => Err(format!("CORS: no Access-Control-Allow-Origin header for a request from {origin}")),
    }
}

/// `fetch_bytes` in CORS request mode (Fetch "cors"): the request carries
/// the document's `Origin` and the response must pass `cors_allows`, else
/// the bytes are not exposed. css-shapes-1 §6 fetches `shape-outside`
/// images this way. `origin` is the document's serialized origin, or `null`
/// for an opaque one. Local resources need no check.
pub fn fetch_bytes_cors(url: &str, origin: &str) -> Result<Vec<u8>, String> {
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return fetch_bytes(url);
    }
    let mut request = crate::network_log::Request::new("resource", url, "network");
    let do_fetch = |client: &reqwest::blocking::Client| -> Result<Vec<u8>, (String, bool)> {
        let resp = client
            .get(url)
            .header("Accept", "image/avif,image/webp,image/apng,image/*,*/*;q=0.8")
            .header("Origin", origin)
            .header("Sec-Fetch-Dest", "image")
            .header("Sec-Fetch-Mode", "cors")
            .header("Sec-Fetch-Site", "cross-site")
            .send()
            .map_err(|e| (crate::http_error_message(&e), true))?;
        request.response(&resp);
        if !resp.status().is_success() {
            return Err((format!("HTTP {}", resp.status()), false));
        }
        cors_allows(resp.headers(), origin).map_err(|error| (error, false))?;
        let bytes = resp.bytes().map_err(|e| (crate::http_error_message(&e), false))?;
        Ok(bytes.to_vec())
    };
    let result = match do_fetch(&crate::http_client()) {
        Ok(bytes) if !bytes.is_empty() => Ok(bytes),
        Err((_, true)) if url.starts_with("https://") => {
            do_fetch(&crate::http_client_lenient()).map_err(|(e, _)| e)
        }
        Err((error, _)) => Err(error),
        Ok(_) => Err("empty image response".to_string()),
    };
    request.finish(result.as_ref().map_or(0, Vec::len), result.as_ref().err().map(String::as_str));
    result
}

pub fn fetch_bytes(url: &str) -> Result<Vec<u8>, String> {
    let mut request = crate::network_log::Request::new("resource", url,
        if url.starts_with("http:") || url.starts_with("https:") { "network" } else { "file" });
    let started = crate::profile::is_enabled().then(std::time::Instant::now);
    let profile_epoch = crate::profile::epoch();
    if !url.starts_with("http://") && !url.starts_with("https://") {
        let path = local_resource_path(url)?;
        let result = std::fs::read(path).map_err(|e| e.to_string());
        request.finish(result.as_ref().map_or(0, Vec::len), result.as_ref().err().map(String::as_str));
        if let Some(started) = started {
            crate::profile::record_resource_for(
                profile_epoch,
                "image",
                url,
                "file",
                result.as_ref().map_or(0, Vec::len),
                started.elapsed(),
            );
        }
        return result;
    }
    let do_fetch = |client: &reqwest::blocking::Client| -> Result<Vec<u8>, (String, bool)> {
        let resp = client
            .get(url)
            .header(
                "Accept",
                "image/avif,image/webp,image/apng,image/*,*/*;q=0.8",
            )
            .header("Sec-Fetch-Dest", "image")
            .header("Sec-Fetch-Mode", "no-cors")
            .header("Sec-Fetch-Site", "cross-site")
            .send()
            .map_err(|e| (crate::http_error_message(&e), true))?;
        request.response(&resp);
        if !resp.status().is_success() {
            return Err((format!("HTTP {}", resp.status()), false));
        }
        let bytes = resp.bytes().map_err(|e| (crate::http_error_message(&e), false))?;
        Ok(bytes.to_vec())
    };
    let result = match do_fetch(&crate::http_client()) {
        Ok(bytes) if !bytes.is_empty() => Ok(bytes),
        Err((_, true)) if url.starts_with("https://") => {
            do_fetch(&crate::http_client_lenient()).map_err(|(e, _)| e)
        }
        Err((error, _)) => Err(error),
        Ok(_) => Err("empty image response".to_string()),
    };
    request.finish(result.as_ref().map_or(0, Vec::len), result.as_ref().err().map(String::as_str));
    if let Some(started) = started {
        crate::profile::record_resource_for(
            profile_epoch,
            "image",
            url,
            "network",
            result.as_ref().map_or(0, Vec::len),
            started.elapsed(),
        );
    }
    result
}

#[derive(Default)]
struct CssFetchTimings {
    request_to_headers: std::time::Duration,
    client_acquire: std::time::Duration,
    body_read: std::time::Duration,
    chunk_callback: std::time::Duration,
    bytes: usize,
}

#[inline]
fn acquire_css_client<const PROFILE: bool, T>(
    timings: &mut CssFetchTimings,
    acquire: impl FnOnce() -> T,
    mut clock: impl FnMut() -> std::time::Instant,
) -> T {
    let started = PROFILE.then(&mut clock);
    let client = acquire();
    if let Some(started) = started {
        timings.client_acquire += clock().saturating_duration_since(started);
    }
    client
}

fn consume_css_body<const PROFILE: bool>(
    reader: &mut impl Read,
    encoding: Option<&'static encoding_rs::Encoding>,
    on_chunk: &mut dyn FnMut(&[u8], Option<&'static encoding_rs::Encoding>),
    timings: &mut CssFetchTimings,
    mut clock: impl FnMut() -> std::time::Instant,
) -> Result<bool, String> {
    let mut buf = [0u8; 16 * 1024];
    let mut saw = false;
    loop {
        let started = PROFILE.then(&mut clock);
        let read = reader.read(&mut buf);
        if let Some(started) = started {
            timings.body_read += clock().saturating_duration_since(started);
        }
        let n = read.map_err(|error| error.to_string())?;
        if n == 0 { break; }
        saw = true;
        let started = PROFILE.then(&mut clock);
        on_chunk(&buf[..n], encoding);
        if let Some(started) = started {
            timings.chunk_callback += clock().saturating_duration_since(started);
            timings.bytes = timings.bytes.saturating_add(n);
        }
    }
    Ok(saw)
}

fn fetch_text_resource_uncached_streaming<F>(url: &str, mut on_chunk: F) -> Result<(), String>
where
    F: FnMut(&[u8], Option<&'static encoding_rs::Encoding>),
{
    if url.starts_with("data:") {
        let request = url.split_once('#').map_or(url, |(request, _)| request);
        let (header, bytes) = crate::images::data_url_parts(request)
            .ok_or("invalid stylesheet data URL")?;
        let media: mime::Mime = header.trim().parse().map_err(|_| "invalid stylesheet MIME type")?;
        if media.essence_str() != "text/css" {
            return Err("stylesheet data URL requires text/css".into());
        }
        let encoding = media.get_param(mime::CHARSET)
            .and_then(|label| encoding_rs::Encoding::for_label(label.as_str().as_bytes()));
        on_chunk(&bytes, encoding);
        return Ok(());
    }
    if !url.starts_with("http://") && !url.starts_with("https://") {
        let path = local_resource_path(url)?;
        let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let mut buf = [0u8; 16 * 1024];
        loop {
            let n = file.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            on_chunk(&buf[..n], None);
        }
        return Ok(());
    }
    let profile = crate::profile::is_enabled()
        .then(|| (std::time::Instant::now(), crate::profile::epoch()));
    let mut timings = CssFetchTimings::default();
    let mut do_fetch = |lenient: bool,
                    on_chunk: &mut dyn FnMut(&[u8], Option<&'static encoding_rs::Encoding>)|
     -> Result<(), (String, bool)> {
        let mut request = crate::network_log::Request::new("stylesheet", url, "network");
        let active = request.active();
        let mut bytes = 0usize;
        let mut observed = |chunk: &[u8], encoding| {
            if active { bytes = bytes.saturating_add(chunk.len()); }
            on_chunk(chunk, encoding);
        };
        let on_chunk: &mut dyn FnMut(&[u8], Option<&'static encoding_rs::Encoding>) = &mut observed;
        let result = (|| {
        let request_started = profile.map(|_| std::time::Instant::now());
        let acquire = || if lenient { crate::http_client_lenient() } else { crate::http_client() };
        let client = if profile.is_some() {
            acquire_css_client::<true, _>(&mut timings, acquire, std::time::Instant::now)
        } else {
            acquire_css_client::<false, _>(&mut timings, acquire, std::time::Instant::now)
        };
        let response = client
            .get(url)
            .header("Accept", "text/css,*/*;q=0.1")
            .header("Sec-Fetch-Dest", "style")
            .header("Sec-Fetch-Mode", "no-cors")
            .send();
        if let Some(started) = request_started {
            timings.request_to_headers += started.elapsed();
        }
        let mut resp = response.map_err(|e| (crate::http_error_message(&e), true))?;
        request.response(&resp);
        let status = resp.status();
        if !status.is_success() {
            return Err((format!("HTTP {status} loading stylesheet {url}"), false));
        }
        let http_encoding = css_http_encoding(resp.headers());
        let saw = if profile.is_some() {
            consume_css_body::<true>(&mut resp, http_encoding, on_chunk, &mut timings, std::time::Instant::now)
        } else {
            consume_css_body::<false>(&mut resp, http_encoding, on_chunk, &mut timings, std::time::Instant::now)
        }.map_err(|error| (error, false))?;
        if !saw {
            return Err((format!("empty stylesheet response from {url}"), false));
        }
        Ok(())
        })();
        request.finish(bytes, result.as_ref().err().map(|(error, _)| error.as_str()));
        result
    };
    let mut saw = false;
    let mut first = |bytes: &[u8], encoding| {
        saw = true;
        on_chunk(bytes, encoding);
    };
    let result = match do_fetch(false, &mut first) {
        Ok(()) => Ok(()),
        Err((_, true)) if !saw && url.starts_with("https://") => {
            do_fetch(true, &mut on_chunk).map_err(|(err, _)| err)
        }
        Err((err, _)) => Err(err),
    };
    if let Some((started, profile_epoch)) = profile {
        let total = started.elapsed();
        crate::profile::record_resource_for(
            profile_epoch,
            "stylesheet",
            url,
            "network+consume",
            0,
            total,
        );
        for (source, bytes, duration) in [
            ("request-to-headers", 0, timings.request_to_headers),
            ("client-acquire", 0, timings.client_acquire),
            ("body-read", timings.bytes, timings.body_read),
            ("chunk-callback", timings.bytes, timings.chunk_callback),
        ] {
            crate::profile::record_resource_for(profile_epoch, "stylesheet", url, source, bytes, duration);
        }
    }
    result
}

fn css_http_encoding(
    headers: &reqwest::header::HeaderMap,
) -> Option<&'static encoding_rs::Encoding> {
    let content_type = headers.get(reqwest::header::CONTENT_TYPE)?.to_str().ok()?;
    let mime: mime::Mime = content_type.parse().ok()?;
    let label = mime.get_param(mime::CHARSET)?.as_str();
    encoding_rs::Encoding::for_label(label.as_bytes())
}

#[derive(Default)]
struct CssByteDecoder {
    prefix: Vec<u8>,
    decoder: Option<encoding_rs::Decoder>,
    http_encoding: Option<&'static encoding_rs::Encoding>,
}

impl CssByteDecoder {
    fn push(&mut self, bytes: &[u8], last: bool) -> String {
        if let Some(decoder) = self.decoder.as_mut() {
            return decode_streaming_text(decoder, bytes, last);
        }
        self.prefix.extend_from_slice(bytes);
        let Some((encoding, bom_len)) =
            css_encoding_from_prefix(&self.prefix, last, self.http_encoding)
        else {
            return String::new();
        };
        let mut decoder = encoding.new_decoder_without_bom_handling();
        let prefix = std::mem::take(&mut self.prefix);
        let text = decode_streaming_text(&mut decoder, &prefix[bom_len..], last);
        self.decoder = Some(decoder);
        text
    }
}

#[cfg(any(test, feature = "replay"))]
pub(crate) fn decode_replay_stylesheet(bytes: &[u8], encoding: Option<&'static encoding_rs::Encoding>) -> String {
    CssByteDecoder { http_encoding: encoding, ..Default::default() }.push(bytes, true)
}

fn css_encoding_from_prefix(
    bytes: &[u8],
    last: bool,
    http_encoding: Option<&'static encoding_rs::Encoding>,
) -> Option<(&'static encoding_rs::Encoding, usize)> {
    use encoding_rs::{Encoding, UTF_8, UTF_16BE, UTF_16LE};

    if !last
        && ((bytes.len() < 3 && b"\xef\xbb\xbf".starts_with(bytes))
            || (bytes.len() < 2 && b"\xfe\xff".starts_with(bytes))
            || (bytes.len() < 2 && b"\xff\xfe".starts_with(bytes)))
    {
        return None;
    }
    if let Some((encoding, bom_len)) = Encoding::for_bom(bytes) {
        return Some((encoding, bom_len));
    }
    if let Some(encoding) = http_encoding {
        return Some((encoding, 0));
    }

    const CHARSET_PREFIX: &[u8] = b"@charset \"";
    if bytes.len() < CHARSET_PREFIX.len() && CHARSET_PREFIX.starts_with(bytes) && !last {
        return None;
    }
    if bytes.starts_with(CHARSET_PREFIX) {
        let label_start = CHARSET_PREFIX.len();
        for i in label_start..bytes.len().min(1024) {
            if bytes[i] == b'"' && i + 1 < 1024 && bytes.get(i + 1) == Some(&b';') {
                let label = &bytes[label_start..i];
                let encoding = Encoding::for_label(label).unwrap_or(UTF_8);
                return Some((
                    if encoding == UTF_16LE || encoding == UTF_16BE {
                        UTF_8
                    } else {
                        encoding
                    },
                    0,
                ));
            }
            if bytes[i] == b'"' && i + 1 == bytes.len() && !last {
                return None;
            }
            if bytes[i] > 0x7f || bytes[i] == b'"' {
                return Some((UTF_8, 0));
            }
        }
        if bytes.len() < 1024 && !last {
            return None;
        }
    }
    Some((UTF_8, 0))
}

fn decode_streaming_text(decoder: &mut encoding_rs::Decoder, bytes: &[u8], last: bool) -> String {
    let mut out = String::with_capacity(bytes.len().saturating_add(16));
    let mut input = bytes;
    loop {
        let before_in = input.len();
        let before_out = out.len();
        let (result, read, _) = decoder.decode_to_string(input, &mut out, last);
        input = &input[read..];
        match result {
            encoding_rs::CoderResult::InputEmpty => break,
            encoding_rs::CoderResult::OutputFull => {
                let remaining = input.len().max(1024);
                out.reserve(remaining);
                if input.len() == before_in && out.len() == before_out {
                    break;
                }
            }
        }
    }
    out
}

pub(crate) fn url_cache_path(url: &str, cache_dir: &str) -> std::path::PathBuf {
    use std::hash::{Hash, Hasher};

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut hasher);
    let hash = hasher.finish();
    let suffix: String = url
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '.')
        .take(40)
        .collect();
    std::path::PathBuf::from(cache_dir).join(format!("{hash:016x}_{suffix}"))
}

fn css_raw_cache_url(url: &str) -> String {
    format!("css-raw-v2:{url}")
}

const CSS_CACHE_MAGIC: &[u8; 6] = b"\0WCSS\x01";

fn css_cache_header(http_encoding: Option<&'static encoding_rs::Encoding>) -> Vec<u8> {
    let label = http_encoding.map_or(b"".as_slice(), |encoding| encoding.name().as_bytes());
    let mut header = Vec::with_capacity(CSS_CACHE_MAGIC.len() + 1 + label.len());
    header.extend_from_slice(CSS_CACHE_MAGIC);
    header.push(label.len() as u8);
    header.extend_from_slice(label);
    header
}

fn css_cache_body(bytes: &[u8]) -> Result<(Option<&'static encoding_rs::Encoding>, &[u8]), String> {
    if !bytes.starts_with(CSS_CACHE_MAGIC) {
        return Ok((None, bytes));
    }
    let label_len = *bytes
        .get(CSS_CACHE_MAGIC.len())
        .ok_or("truncated cached CSS header")? as usize;
    let body_start = CSS_CACHE_MAGIC.len() + 1 + label_len;
    let label = bytes
        .get(CSS_CACHE_MAGIC.len() + 1..body_start)
        .ok_or("truncated cached CSS charset")?;
    let encoding = if label.is_empty() {
        None
    } else {
        Some(encoding_rs::Encoding::for_label(label).ok_or("invalid cached CSS charset")?)
    };
    let body = bytes.get(body_start..).ok_or("truncated cached CSS body")?;
    if body.is_empty() {
        return Err("empty cached CSS body".to_string());
    }
    Ok((encoding, body))
}

fn read_css_cache_header(
    file: &mut std::fs::File,
) -> Result<Option<&'static encoding_rs::Encoding>, String> {
    let mut header = [0u8; 7];
    if let Err(err) = file.read_exact(&mut header) {
        if err.kind() != std::io::ErrorKind::UnexpectedEof {
            return Err(err.to_string());
        }
        file.rewind().map_err(|err| err.to_string())?;
        return Ok(None);
    }
    if &header[..CSS_CACHE_MAGIC.len()] != CSS_CACHE_MAGIC {
        file.rewind().map_err(|err| err.to_string())?;
        return Ok(None);
    }
    let mut label = vec![0u8; header[CSS_CACHE_MAGIC.len()] as usize];
    file.read_exact(&mut label).map_err(|err| err.to_string())?;
    if label.is_empty() {
        Ok(None)
    } else {
        encoding_rs::Encoding::for_label(&label)
            .ok_or("invalid cached CSS charset".to_string())
            .map(Some)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn stylesheet_data_urls_decode_in_both_author_resource_paths() {
        for (url, expected) in [
            ("data:text/css,%23target%7Bwidth%3A37px%7D#ignored", "#target{width:37px}"),
            ("data:text/css;base64,Ym9keXt9", "body{}"),
            ("data:text/css;charset=windows-1252,/*%20caf%E9%20*/", "/* café */"),
        ] {
            assert_eq!(super::fetch_text_resource(url, None).unwrap(), expected);
            assert_eq!(crate::fetch_text(url).unwrap(), expected);
        }
        assert!(super::fetch_text_resource("data:text/plain,body%7B%7D", None).is_err());
    }

    struct ParsedStreamTestDir(std::path::PathBuf);

    impl ParsedStreamTestDir {
        fn new(label: &str) -> Self {
            let serial = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
            let path = std::env::temp_dir().join(format!("webcore-parsed-stream-{label}-{}-{serial}", std::process::id()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for ParsedStreamTestDir {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }

    #[test]
    fn parsed_stream_only_omits_warm_and_local_aggregate_writes_but_keeps_legacy_body() {
        let dir = ParsedStreamTestDir::new("warm-local");
        let cache_dir = dir.0.to_str().unwrap();
        let html = format!("<!doctype html><body>{}</body>", "<p>caf\u{e9} \u{20ac}</p>".repeat(4000));
        assert!(html.len() > 2 * super::HTML_WORKER_CHUNK_BYTES);
        let warm_url = "https://example.test/stream-only-warm.html";
        let data = std::sync::Arc::new(html.clone().into_bytes());
        super::raw_cache_put(super::raw_cache_key(cache_dir, warm_url), data.clone());
        let local_path = dir.0.join("local.html");
        std::fs::write(&local_path, html.as_bytes()).unwrap();
        let local_url = reqwest::Url::from_file_path(&local_path).unwrap().to_string();
        let options = super::PageLoadOptions { cache_dir: Some(cache_dir.into()), ..Default::default() };
        for url in [warm_url, local_url.as_str()] {
            let mut delivered = String::new();
            super::DOCUMENT_AGGREGATE_BYTES.with(|count| count.set(0));
            let result = super::load_parsed_document_streaming_chunks(
                url, &options, &super::DocumentStreamControl::default(), |chunk_url, text| {
                    assert_eq!(chunk_url, url);
                    delivered.push_str(&text);
                },
            ).unwrap();
            assert_eq!(result.final_url, url);
            assert_eq!(result.decoded_bytes, html.len());
            assert_eq!(delivered, html);
            assert_eq!(super::DOCUMENT_AGGREGATE_BYTES.with(|count| count.replace(0)), 0);
            let (body, final_url) = super::load_document_streaming_chunks(url, &options, |_, _| {}).unwrap();
            assert_eq!(body, html);
            assert_eq!(final_url, url);
            assert_eq!(super::DOCUMENT_AGGREGATE_BYTES.with(|count| count.replace(0)), html.len());
        }
        assert!(std::sync::Arc::ptr_eq(&data, &super::raw_cache_get(&super::raw_cache_key(cache_dir, warm_url)).unwrap()));
    }

    #[test]
    fn parsed_stream_only_collects_cold_disk_body_for_promotion_then_omits_warm_writes() {
        let dir = ParsedStreamTestDir::new("disk");
        let cache_dir = dir.0.to_str().unwrap();
        let url = "https://example.test/stream-only-disk.html";
        let final_url = "https://example.test/redirected/disk.html";
        let path = super::url_cache_path(url, cache_dir);
        let html = format!("<body>{}</body>", "<p>Disk content</p>".repeat(4000));
        std::fs::write(&path, &html).unwrap();
        std::fs::write(format!("{}.url", path.display()), final_url).unwrap();
        let key = super::raw_cache_key(cache_dir, url);
        assert!(super::raw_cache_get(&key).is_none());
        let options = super::PageLoadOptions { cache_dir: Some(cache_dir.into()), ..Default::default() };
        for expected_writes in [html.len(), 0] {
            super::DOCUMENT_AGGREGATE_BYTES.with(|count| count.set(0));
            let mut delivered = String::new();
            let result = super::load_parsed_document_streaming_chunks(
                url, &options, &super::DocumentStreamControl::default(), |chunk_url, text| {
                    assert_eq!(chunk_url, final_url);
                    delivered.push_str(&text);
                },
            ).unwrap();
            assert_eq!(delivered, html);
            assert_eq!(result.final_url, final_url);
            assert_eq!(result.decoded_bytes, html.len());
            assert_eq!(super::DOCUMENT_AGGREGATE_BYTES.with(|count| count.replace(0)), expected_writes);
            assert_eq!(super::raw_cache_get(&key).unwrap().as_slice(), html.as_bytes());
        }
        let (body, returned_url) = super::load_document_streaming_chunks(url, &options, |_, _| {}).unwrap();
        assert_eq!(body, html);
        assert_eq!(returned_url, final_url);

    }

    #[test]
    fn parsed_stream_only_preserves_network_body_persistence_and_redirect() {
        let dir = ParsedStreamTestDir::new("network");
        let cache_dir = dir.0.to_str().unwrap();
        let html = format!("<body>{}</body>", "<p>Network content</p>".repeat(4000));
        let (base, server) = frame_policy_server(vec![
            "HTTP/1.1 302 Found\r\nLocation: /final\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
            format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}", html.len()),
        ]);
        let url = format!("{base}/start");
        let final_url = format!("{base}/final");
        let control = super::DocumentStreamControl { decoded_reads: true, stream_only: true, ..Default::default() };
        let mut delivered = String::new();
        super::DOCUMENT_AGGREGATE_BYTES.with(|count| count.set(0));
        // Exercise the cache branch directly: normal loopback navigation bypasses snapshots.
        let (body, returned_url, _) = super::cached_fetch_document_streaming_chunks_controlled(
            &url, cache_dir, &super::PageLoadOptions::default(), &control, |chunk_url, text| {
                assert_eq!(chunk_url, final_url);
                delivered.push_str(&text);
            },
        ).unwrap();
        assert!(body.is_empty());
        assert_eq!(returned_url, final_url);
        assert_eq!(delivered, html);
        assert_eq!(super::DOCUMENT_AGGREGATE_BYTES.with(|count| count.replace(0)), html.len());
        assert_eq!(server.join().unwrap(), 2);
        assert_eq!(super::raw_cache_get(&super::raw_cache_key(cache_dir, &url)).unwrap().as_slice(), html.as_bytes());
        let path = super::url_cache_path(&url, cache_dir);
        let sidecar = format!("{}.url", path.display());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if std::fs::read(&path).ok().as_deref() == Some(html.as_bytes())
                && std::fs::read_to_string(&sidecar).ok().as_deref() == Some(final_url.as_str()) { break; }
            assert!(std::time::Instant::now() < deadline, "cache writer must persist body and final URL");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let (body, returned_url) = super::cached_fetch_document_streaming_chunks(
            &url, cache_dir, &super::PageLoadOptions::default(), |_, _| {},
        ).unwrap();
        assert_eq!(body, html);
        assert_eq!(returned_url, final_url);
        let (empty_url, empty_server) = frame_policy_server(vec![
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
        ]);
        let empty = super::fetch_document_streaming_chunks_controlled(
            &empty_url, &super::PageLoadOptions::default(), &control,
            |_, _| panic!("empty HTTP response must not publish"),
        );
        assert!(empty.unwrap_err().contains("empty streamed document"));
        assert_eq!(empty_server.join().unwrap(), 1);
    }

    #[test]
    fn parsed_stream_only_preserves_decoder_tail_byte_limit_binary_and_cancellation() {
        use std::io::Read;
        use std::sync::atomic::{AtomicBool, Ordering};
        struct ByteReader(std::io::Cursor<Vec<u8>>);
        impl Read for ByteReader {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                self.0.read(&mut buf[..1])
            }
        }
        let mut source = "<body>caf\u{e9} \u{20ac}</body>".as_bytes().to_vec();
        source.extend_from_slice(&[0xe2, 0x82]);
        let expected = String::from_utf8_lossy(&source).into_owned();
        for stream_only in [false, true] {
            let control = super::DocumentStreamControl { decoded_reads: true, stream_only, ..Default::default() };
            let mut delivered = String::new();
            super::DOCUMENT_AGGREGATE_BYTES.with(|count| count.set(0));
            let (body, _) = super::stream_document_reader_controlled(
                ByteReader(std::io::Cursor::new(source.clone())), "about:tail".into(),
                &super::PageLoadOptions::default(), &control, |_, text| delivered.push_str(&text),
            ).unwrap();
            assert_eq!(delivered, expected);
            assert_eq!(body, if stream_only { "" } else { expected.as_str() });
            assert_eq!(super::DOCUMENT_AGGREGATE_BYTES.with(|count| count.replace(0)),
                if stream_only { 0 } else { expected.len() });
        }
        let control = super::DocumentStreamControl { decoded_reads: true, stream_only: true, ..Default::default() };
        let binary = super::stream_resource_reader_controlled(
            std::io::Cursor::new(b"<body>\0"), "about:binary".into(), Some("text/html"), &super::PageLoadOptions::default(),
            &control, |_, _| panic!("binary chunk must not publish"),
        );
        assert!(binary.unwrap_err().contains("binary or oversized"));
        let mut wrapper = String::new();
        let (body, _) = super::stream_resource_reader_controlled(
            std::io::Cursor::new(b"%PDF-1.7"), "https://example.test/file.pdf".into(), Some("application/pdf"),
            &super::PageLoadOptions::default(), &control, |_, text| wrapper.push_str(&text),
        ).unwrap();
        assert_eq!(wrapper, body);
        assert!(wrapper.contains("<!doctype html>"));
        assert!(!wrapper.contains("%PDF-1.7"));
        let oversized = super::stream_document_reader_controlled(
            std::io::repeat(b'x').take(super::MAX_DOCUMENT_BYTES as u64 + 1), "about:limit".into(),
            &super::PageLoadOptions::default(), &control, |_, _| {},
        );
        assert!(oversized.unwrap_err().contains("binary or oversized"));
        assert_eq!(super::DOCUMENT_AGGREGATE_BYTES.with(|count| count.replace(0)), 0);
        let cancelled = std::sync::Arc::new(AtomicBool::new(false));
        let control = super::DocumentStreamControl { cancelled: Some(cancelled.clone()), ..control };
        let result = super::stream_document_reader_controlled(
            std::io::Cursor::new(b"<body>Ready</body>"), "about:cancel".into(),
            &super::PageLoadOptions::default(), &control, |_, _| cancelled.store(true, Ordering::Release),
        );
        assert!(result.unwrap_err().contains("cancelled"));
    }

    #[test]
    fn html_parser_worker_types_are_send() {
        fn assert_send<T: Send>() {}
        assert_send::<crate::StreamingParser>();
        assert_send::<crate::DomMutation>();
        assert_send::<super::ParsedPageLoadEvent>();
    }

    #[test]
    fn raw_html_owned_handoff_moves_small_chunks_and_preserves_split_order() {
        use std::sync::atomic::{AtomicBool, Ordering};
        for source in ["<p>\u{20ac}\u{6f22}\u{1f642}&amp;</p>".to_string(),
            format!("{}\u{20ac}\u{6f22}{}", "a".repeat(super::HTML_WORKER_CHUNK_BYTES - 1),
                "\u{1f642}".repeat(super::HTML_WORKER_CHUNK_BYTES))] {
            let (tx, rx) = std::sync::mpsc::sync_channel(16);
            let (old_tx, old_rx) = std::sync::mpsc::sync_channel(16);
            let cancelled = AtomicBool::new(false);
            super::send_raw_html_chunks(&old_tx, &cancelled, "about:owned", &source);
            let expected = source.clone();
            let allocation = source.as_ptr();
            let capacity = source.capacity();
            super::send_raw_html_owned(&tx, &cancelled, "about:owned", source);
            super::send_raw_html_event(&tx, super::RawPageLoadEvent::Complete { url: "about:owned".into() }).unwrap();
            let mut joined = String::new();
            for old in old_rx.try_iter() {
                let super::RawPageLoadEvent::Chunk { url: old_url, html: old_html } = old else { panic!("expected chunk") };
                let super::RawPageLoadEvent::Chunk { url, html } = rx.try_recv().unwrap() else { panic!("expected chunk") };
                assert_eq!(url, old_url);
                assert_eq!(html, old_html);
                assert!(html.len() <= super::HTML_WORKER_CHUNK_BYTES);
                if expected.len() <= super::HTML_WORKER_CHUNK_BYTES {
                    assert_eq!(html.as_ptr(), allocation);
                    assert_eq!(html.capacity(), capacity);
                }
                joined.push_str(&html);
            }
            assert_eq!(joined, expected);
            assert!(matches!(rx.try_recv().unwrap(), super::RawPageLoadEvent::Complete { .. }));
            assert!(!cancelled.load(Ordering::Acquire));
            cancelled.store(true, Ordering::Release);
            super::send_raw_html_owned(&tx, &cancelled, "about:owned", "cancelled".into());
            assert!(rx.try_recv().is_err());
        }
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        drop(rx);
        let cancelled = AtomicBool::new(false);
        super::send_raw_html_owned(&tx, &cancelled, "about:owned", "disconnected".into());
        assert!(cancelled.load(Ordering::Acquire));
    }

    #[test]
    fn raw_html_handoff_preserves_fifo_completion_and_cancellation() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let (tx, rx) = std::sync::mpsc::sync_channel(2);
        let cancelled = std::sync::Arc::new(AtomicBool::new(false));
        let html = "\u{20ac}".repeat(super::HTML_WORKER_CHUNK_BYTES);
        let expected = html.clone();
        let writer = tx.clone();
        let producer_cancelled = cancelled.clone();
        let producer = std::thread::spawn(move || {
            super::send_raw_html_chunks(&writer, &producer_cancelled, "about:handoff", &html);
            super::send_raw_html_event(&writer, super::RawPageLoadEvent::Complete {
                url: "about:handoff".into(),
            }).unwrap();
        });
        let mut joined = String::new();
        loop {
            match rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap() {
                super::RawPageLoadEvent::Chunk { url, html } => {
                    assert_eq!(url, "about:handoff");
                    assert!(html.len() <= super::HTML_WORKER_CHUNK_BYTES);
                    joined.push_str(&html);
                }
                super::RawPageLoadEvent::Complete { url } => {
                    assert_eq!(url, "about:handoff");
                    assert_eq!(joined, expected);
                    break;
                }
                super::RawPageLoadEvent::Cancel => panic!("unexpected cancellation"),
                super::RawPageLoadEvent::SvgDocument { .. } => panic!("unexpected SVG document"),
            }
        }
        producer.join().unwrap();
        assert!(!cancelled.load(Ordering::Acquire));
        assert!(matches!(rx.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)));
        cancelled.store(true, Ordering::Release);
        super::send_raw_html_chunks(&tx, &cancelled, "about:handoff", "cancelled");
        assert!(matches!(rx.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)));
        cancelled.store(false, Ordering::Release);
        drop(rx);
        super::send_raw_html_chunks(&tx, &cancelled, "about:handoff", "disconnected");
        assert!(cancelled.load(Ordering::Acquire));
        assert!(super::send_raw_html_event(&tx, super::RawPageLoadEvent::Complete {
            url: "about:handoff".into(),
        }).is_err());
    }

    #[test]
    fn html_parser_worker_decoded_reads_publish_body_before_next_read() {
        use std::sync::atomic::{AtomicBool, Ordering};
        struct Reader { read: usize, published: std::sync::Arc<AtomicBool> }
        impl std::io::Read for Reader {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let piece: &[u8] = match self.read {
                    0 => b"<head></head><body>",
                    1 => b"<p>Useful body</p>",
                    _ => {
                        assert!(self.published.load(Ordering::Acquire));
                        return Err(std::io::Error::other("test stops before EOF"));
                    }
                };
                self.read += 1;
                buf[..piece.len()].copy_from_slice(piece);
                Ok(piece.len())
            }
        }
        let published = std::sync::Arc::new(AtomicBool::new(false));
        let result = super::stream_document_reader_controlled(
            Reader { read: 0, published: published.clone() }, "about:worker".into(),
            &super::PageLoadOptions::default(),
            &super::DocumentStreamControl { decoded_reads: true, ..Default::default() },
            |_, text| {
                if text.contains("Useful body") { published.store(true, Ordering::Release); }
            },
        );
        assert!(result.unwrap_err().contains("before EOF"));
    }

    #[test]
    fn html_parser_worker_decoding_and_queue_chunks_preserve_split_utf8() {
        struct ByteReader(std::io::Cursor<Vec<u8>>);
        impl std::io::Read for ByteReader {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                std::io::Read::read(&mut self.0, &mut buf[..1])
            }
        }
        let html = "<body>caf\u{e9} \u{20ac} \u{1f600}</body>";
        let mut decoded = String::new();
        let (full, _) = super::stream_document_reader_controlled(
            ByteReader(std::io::Cursor::new(html.as_bytes().to_vec())), "about:utf8".into(),
            &super::PageLoadOptions::default(),
            &super::DocumentStreamControl { decoded_reads: true, ..Default::default() },
            |_, text| decoded.push_str(&text),
        ).unwrap();
        assert_eq!(decoded, html);
        assert_eq!(full, html);
        let (tx, rx) = std::sync::mpsc::sync_channel(2);
        let large = "\u{20ac}".repeat(super::HTML_WORKER_CHUNK_BYTES);
        let expected = large.clone();
        let writer = std::thread::spawn(move || {
            super::send_raw_html_chunks(&tx, &std::sync::atomic::AtomicBool::new(false), "about:utf8", &large);
        });
        let mut joined = String::new();
        while let Ok(super::RawPageLoadEvent::Chunk { html, .. }) = rx.recv() {
            assert!(html.len() <= super::HTML_WORKER_CHUNK_BYTES);
            joined.push_str(&html);
        }
        writer.join().unwrap();
        assert_eq!(joined, expected);
    }

    fn parser_worker_for_test() -> (
        std::sync::Arc<std::sync::mpsc::SyncSender<super::RawPageLoadEvent>>,
        super::ParsedPageLoadReceiver,
        std::thread::JoinHandle<()>,
    ) {
        parser_worker_with_wake_for_test(None)
    }

    fn parser_worker_with_wake_for_test(wake: Option<std::sync::Arc<dyn Fn() + Send + Sync>>) -> (
        std::sync::Arc<std::sync::mpsc::SyncSender<super::RawPageLoadEvent>>,
        super::ParsedPageLoadReceiver,
        std::thread::JoinHandle<()>,
    ) {
        let (raw_tx, raw_rx) = std::sync::mpsc::sync_channel(2);
        let raw_tx = std::sync::Arc::new(raw_tx);
        let raw_wake = Some(std::sync::Arc::downgrade(&raw_tx));
        let (tx, rx) = std::sync::mpsc::sync_channel(2);
        let cancelled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let worker = super::spawn_html_parser_worker(raw_rx, tx, "about:worker".into(),
            super::PageLoadOptions { load_images: false, ..Default::default() }, cancelled.clone(), wake);
        (raw_tx, super::ParsedPageLoadReceiver { rx, cancelled, raw_wake }, worker)
    }

    #[test]
    fn html_parser_worker_coalesces_empty_batches_without_consumer_backpressure() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let wakes = std::sync::Arc::new(AtomicUsize::new(0));
        let observed = wakes.clone();
        let (raw, parsed, worker) = parser_worker_with_wake_for_test(Some(std::sync::Arc::new(move || {
            observed.fetch_add(1, Ordering::Relaxed);
        })));
        let prefix = "<head><script>";
        raw.send(super::RawPageLoadEvent::Chunk { url: "about:worker".into(), html: prefix.into() }).unwrap();
        let first = parsed.rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
        assert!(matches!(first, super::ParsedPageLoadEvent::Chunk { source_bytes, ref mutations, .. }
            if source_bytes == prefix.len() && !mutations.is_empty()));
        let ignored = "var text='<p>not DOM</p>';".repeat(128);
        let ignored_bytes = ignored.len() * 64;
        let tail = "</script></head><body><p id=ready>Ready</p>";
        let writer = raw.clone();
        let (sent, sent_rx) = std::sync::mpsc::channel();
        let producer = std::thread::spawn(move || {
            for _ in 0..64 {
                writer.send(super::RawPageLoadEvent::Chunk { url: "about:worker".into(), html: ignored.clone() }).unwrap();
            }
            writer.send(super::RawPageLoadEvent::Chunk { url: "about:worker".into(), html: tail.into() }).unwrap();
            sent.send(()).unwrap();
        });
        sent_rx.recv_timeout(std::time::Duration::from_secs(3)).expect("empty parse batches must not fill the output queue");
        match parsed.rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap() {
            super::ParsedPageLoadEvent::Chunk { source_bytes, mutations, .. } => {
                assert_eq!(source_bytes, ignored_bytes + tail.len());
                assert!(mutations.iter().any(|mutation| matches!(mutation, crate::DomMutation::AppendText { text, .. } if text == "Ready")));
            }
            _ => panic!("ready body must arrive before EOF"),
        }
        assert!(matches!(parsed.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)));
        raw.send(super::RawPageLoadEvent::Complete { url: "about:worker".into() }).unwrap();
        assert!(matches!(parsed.rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap(),
            super::ParsedPageLoadEvent::Complete { source_bytes: 0, .. }));
        producer.join().unwrap();
        worker.join().unwrap();
        assert_eq!(wakes.load(Ordering::Relaxed), 3, "only prefix, ready body and EOF should wake the consumer");
    }

    #[test]
    fn html_parser_worker_coalesces_close_only_updates() {
        let (raw, parsed, worker) = parser_worker_for_test();
        raw.send(super::RawPageLoadEvent::Chunk {
            url: "about:worker".into(), html: "<body><section><div><p>Ready".into(),
        }).unwrap();
        assert!(matches!(parsed.rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap(),
            super::ParsedPageLoadEvent::Chunk { .. }));
        for closing in ["</p>", "</div>", "</section>"] {
            raw.send(super::RawPageLoadEvent::Chunk { url: "about:worker".into(), html: closing.into() }).unwrap();
        }
        raw.send(super::RawPageLoadEvent::Complete { url: "about:worker".into() }).unwrap();
        assert!(matches!(parsed.rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap(),
            super::ParsedPageLoadEvent::Complete { source_bytes: 20, .. }));
        worker.join().unwrap();
    }

    #[test]
    fn html_parser_worker_carries_trailing_empty_batch_bytes_in_completion() {
        let (raw, parsed, worker) = parser_worker_for_test();
        let prefix = "<body><script>";
        let ignored = "var currency='\u{20ac}';";
        raw.send(super::RawPageLoadEvent::Chunk { url: "about:worker".into(), html: prefix.into() }).unwrap();
        assert!(matches!(parsed.rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap(),
            super::ParsedPageLoadEvent::Chunk { source_bytes, .. } if source_bytes == prefix.len()));
        let (sent, sent_rx) = std::sync::mpsc::channel();
        let producer = std::thread::spawn(move || {
            for _ in 0..8 {
                raw.send(super::RawPageLoadEvent::Chunk { url: "about:worker".into(), html: ignored.into() }).unwrap();
            }
            raw.send(super::RawPageLoadEvent::Complete { url: "about:worker".into() }).unwrap();
            sent.send(()).unwrap();
        });
        sent_rx.recv_timeout(std::time::Duration::from_secs(3)).expect("suppressed batches must not block the producer");
        assert!(matches!(parsed.rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap(),
            super::ParsedPageLoadEvent::Complete { source_bytes, .. } if source_bytes == ignored.len() * 8));
        producer.join().unwrap();
        worker.join().unwrap();
    }

    #[test]
    fn html_parser_worker_preserves_raw_text_styles_resources_and_eof() {
        let (raw, parsed, worker) = parser_worker_for_test();
        let pieces = [
            "<head><style>p{color:",
            "red}</style><script>var x='<p>fake</p>';</scr",
            "ipt></head><body><p id=ready>caf\u{e9}</p><img src='data:image/png,unused'><style>p{background:blue}</sty",
            "le><title>EOF title",
        ];
        let mut mutations = Vec::new();
        let mut bytes = 0;
        for piece in pieces {
            raw.send(super::RawPageLoadEvent::Chunk { url: "about:worker".into(), html: piece.into() }).unwrap();
            match parsed.rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap() {
                super::ParsedPageLoadEvent::Chunk { source_bytes, mutations: batch, .. } => {
                    bytes += source_bytes;
                    mutations.extend(batch);
                }
                _ => panic!("completion before EOF"),
            }
        }
        assert_eq!(bytes, pieces.iter().map(|piece| piece.len()).sum::<usize>());
        assert!(mutations.iter().any(|mutation| matches!(mutation, crate::DomMutation::AppendText { text, .. } if text == "caf\u{e9}")));
        assert!(mutations.iter().any(|mutation| matches!(mutation, crate::DomMutation::ResourceHint { kind: crate::ResourceKind::Image, .. })));
        // The script's source is its Text child (HTML §13.2.6.4.4), one
        // raw string: the `<p>` inside it is not markup.
        let fake: Vec<_> = mutations.iter().filter_map(|mutation| match mutation {
            crate::DomMutation::AppendText { text, .. } if text.contains("fake") => Some(text.as_str()), _ => None,
        }).collect();
        assert_eq!(fake, ["var x='<p>fake</p>';"]);
        assert_eq!(mutations.iter().filter(|mutation| matches!(mutation,
            crate::DomMutation::InsertElement { tag, .. } if tag == "p")).count(), 1);
        raw.send(super::RawPageLoadEvent::Complete { url: "about:worker".into() }).unwrap();
        match parsed.rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap() {
            super::ParsedPageLoadEvent::Complete { mutations: tail, .. } => mutations.extend(tail),
            _ => panic!("expected completion"),
        }
        let css: Vec<_> = mutations.iter().filter_map(|mutation| match mutation {
            crate::DomMutation::AddStylesheet { css, .. } => Some(css.as_str()), _ => None,
        }).collect();
        assert_eq!(css, ["p{color:red}", "p{background:blue}"]);
        assert!(mutations.iter().any(|mutation| matches!(mutation, crate::DomMutation::TitleChanged { title } if title == "EOF title")));
        worker.join().unwrap();
    }

    #[test]
    fn html_parser_worker_decodes_character_references_across_batches() {
        let (raw, parsed, worker) = parser_worker_for_test();
        let pieces = ["<body><p>caf\u{e9} &am", "p; \u{20ac} &#x1", "F600;</p><title>A &am", "p; B"];
        let mut mutations = Vec::new();
        let producer = std::thread::spawn(move || {
            for piece in pieces {
                raw.send(super::RawPageLoadEvent::Chunk { url: "about:worker".into(), html: piece.into() }).unwrap();
            }
            raw.send(super::RawPageLoadEvent::Complete { url: "about:worker".into() }).unwrap();
        });
        let mut bytes = 0;
        loop {
            match parsed.rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap() {
                super::ParsedPageLoadEvent::Chunk { source_bytes, mutations: batch, .. } => {
                    bytes += source_bytes;
                    mutations.extend(batch);
                }
                super::ParsedPageLoadEvent::Complete { source_bytes, mutations: tail, .. } => {
                    bytes += source_bytes;
                    mutations.extend(tail);
                    break;
                }
                _ => panic!("unexpected raw event"),
            }
        }
        assert_eq!(bytes, pieces.iter().map(|piece| piece.len()).sum::<usize>());
        let text: String = mutations.iter().filter_map(|mutation| match mutation {
            crate::DomMutation::AppendText { text, .. }
            | crate::DomMutation::AppendTextContinuation { text, .. } => Some(text.as_str()),
            _ => None,
        }).collect();
        assert_eq!(text, "caf\u{e9} & \u{20ac} \u{1f600}");
        assert!(mutations.iter().any(|mutation| matches!(mutation, crate::DomMutation::TitleChanged { title } if title == "A & B")));
        producer.join().unwrap();
        worker.join().unwrap();
    }

    #[test]
    fn html_parser_worker_drop_cancels_after_suppressed_batches() {
        let (raw, parsed, worker) = parser_worker_for_test();
        raw.send(super::RawPageLoadEvent::Chunk { url: "about:worker".into(), html: "<body><script>".into() }).unwrap();
        parsed.rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
        let writer = raw.clone();
        let (sent, sent_rx) = std::sync::mpsc::channel();
        let producer = std::thread::spawn(move || {
            for _ in 0..8 {
                writer.send(super::RawPageLoadEvent::Chunk { url: "about:worker".into(), html: "var ignored=1;".into() }).unwrap();
            }
            sent.send(()).unwrap();
        });
        sent_rx.recv_timeout(std::time::Duration::from_secs(3)).expect("cancellation setup must not block");
        producer.join().unwrap();
        drop(parsed);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !worker.is_finished() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(worker.is_finished());
        worker.join().unwrap();
        assert!(raw.send(super::RawPageLoadEvent::Complete { url: "about:worker".into() }).is_err());
    }

    #[test]
    fn html_parser_worker_drop_cancels_idle_and_backpressured_workers() {
        for fill in [false, true] {
            let (raw, parsed, worker) = parser_worker_for_test();
            if fill {
                for _ in 0..3 {
                    raw.send(super::RawPageLoadEvent::Chunk { url: "about:worker".into(), html: "<p>x</p>".into() }).unwrap();
                }
            }
            drop(parsed);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
            while !worker.is_finished() && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            assert!(worker.is_finished(), "parser must not stay blocked after receiver drop");
            worker.join().unwrap();
            assert!(raw.send(super::RawPageLoadEvent::Complete { url: "about:worker".into() }).is_err());
        }
    }

    #[test]
    fn pooled_navigation_progresses_and_cancels_parser_while_old_fetch_is_stalled() {
        use std::sync::{Arc, atomic::AtomicBool, mpsc};
        use std::time::Duration;
        for fill_output in [false, true] {
            let cancelled = Arc::new(AtomicBool::new(false));
            let (raw_tx, raw_rx) = mpsc::sync_channel(2);
            let raw_tx = Arc::new(raw_tx);
            let (tx, rx) = mpsc::sync_channel(2);
            let old = super::ParsedPageLoadReceiver {
                rx, cancelled: cancelled.clone(), raw_wake: Some(Arc::downgrade(&raw_tx)),
            };
            let (published, published_rx) = mpsc::channel();
            let job = super::html_parser_job(raw_rx, tx, "about:old".into(),
                super::PageLoadOptions { load_images: false, ..Default::default() }, cancelled.clone(),
                Some(Arc::new(move || { let _ = published.send(()); })));
            let (parser_done, parser_done_rx) = mpsc::channel();
            super::navigation_workers::spawn_parser(move || {
                job();
                parser_done.send(()).unwrap();
            });
            let (started, started_rx) = mpsc::channel();
            let (release, gate) = mpsc::channel();
            let (fetch_done, fetch_done_rx) = mpsc::channel();
            super::navigation_workers::spawn_fetch(move || {
                if fill_output {
                    for _ in 0..3 {
                        super::send_raw_html_chunks(&raw_tx, &cancelled, "about:old", "<body><p id=old>Old</p>");
                    }
                }
                started.send(()).unwrap();
                // Model a reader call that cannot be interrupted by cancellation.
                let _ = gate.recv();
                drop(raw_tx);
                fetch_done.send(()).unwrap();
            });
            started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
            if fill_output {
                for _ in 0..2 { published_rx.recv_timeout(Duration::from_secs(2)).unwrap(); }
            }
            let next = super::spawn_parsed_page_load("about:ready".into(),
                super::PageLoadOptions { load_images: false, ..Default::default() }, None);
            let mut bytes = 0;
            loop {
                match next.rx.recv_timeout(Duration::from_secs(2)).expect("new navigation was starved") {
                    super::ParsedPageLoadEvent::Chunk { url, source_bytes, .. } => {
                        assert_eq!(url, "about:ready");
                        bytes += source_bytes;
                    }
                    super::ParsedPageLoadEvent::Complete { url, source_bytes, .. } => {
                        assert_eq!(url, "about:ready");
                        bytes += source_bytes;
                        break;
                    }
                    _ => panic!("unexpected raw navigation event"),
                }
            }
            assert_eq!(bytes, super::about_document_html("about:ready").len());
            drop(old);
            parser_done_rx.recv_timeout(Duration::from_secs(2)).expect("cancellation did not wake parser");
            assert!(matches!(fetch_done_rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
            release.send(()).unwrap();
            fetch_done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        }
    }

    #[test]
    fn html_parser_worker_unexpected_download_end_reports_error_and_finishes() {
        let (raw, parsed, worker) = parser_worker_for_test();
        drop(raw);
        let batch = parsed.rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
        assert!(matches!(batch, super::ParsedPageLoadEvent::Chunk { mutations, .. } if !mutations.is_empty()));
        assert!(matches!(parsed.rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap(), super::ParsedPageLoadEvent::Complete { .. }));
        worker.join().unwrap();
    }

    fn schedule_ready_resource_for_test(
        url: &str,
        media: &str,
        cache_dir: &str,
        sender: std::sync::mpsc::Sender<crate::types::PendingStylesheetResult>,
    ) -> crate::StylesheetSchedule {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let status = super::schedule_resource_stylesheet(
                url.into(), media.into(), Some(cache_dir), Some((4, sender.clone())),
            );
            if status != crate::StylesheetSchedule::Contended {
                return status;
            }
            assert!(std::time::Instant::now() < deadline, "CSS coordinator stayed contended");
            std::thread::yield_now();
        }
    }

    fn collect_ready_resource_for_test(
        receiver: std::sync::mpsc::Receiver<crate::types::PendingStylesheetResult>,
    ) -> crate::css::Stylesheet {
        let mut sheet = crate::css::Stylesheet::default();
        loop {
            match receiver.recv_timeout(std::time::Duration::from_secs(10)) {
                Ok(update) => {
                    assert_eq!(update.slot, 4);
                    match update.kind {
                        crate::types::StylesheetUpdateKind::Fragment => sheet.append_fragment(update.sheet),
                        crate::types::StylesheetUpdateKind::Replace => sheet = update.sheet,
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return sheet,
                Err(error) => panic!("ready CSS did not complete: {error}"),
            }
        }
    }

    struct BlockedCssResourcePool {
        gate: std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
        exited: std::sync::mpsc::Receiver<()>,
        workers: usize,
    }

    impl BlockedCssResourcePool {
        fn new() -> Self {
            let workers = crate::CSS_RESOURCE_POOL.current_num_threads();
            let gate = std::sync::Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
            let (started_tx, started_rx) = std::sync::mpsc::channel();
            let (exited_tx, exited) = std::sync::mpsc::channel();
            let blocked = Self { gate, exited, workers };
            for _ in 0..workers {
                let gate = blocked.gate.clone();
                let started = started_tx.clone();
                let exited = exited_tx.clone();
                crate::spawn_css_resource_task(move || {
                    let _ = started.send(());
                    let mut released = gate.0.lock().unwrap();
                    while !*released {
                        released = gate.1.wait(released).unwrap();
                    }
                    let _ = exited.send(());
                });
            }
            for _ in 0..workers {
                started_rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
            }
            blocked
        }
    }

    impl Drop for BlockedCssResourcePool {
        fn drop(&mut self) {
            *self.gate.0.lock().unwrap_or_else(|error| error.into_inner()) = true;
            self.gate.1.notify_all();
            for _ in 0..self.workers {
                let _ = self.exited.recv_timeout(std::time::Duration::from_secs(10));
            }
        }
    }

    #[test]
    fn stylesheet_loader_all_resource_delivery_reuses_preload_owner_and_original_media() {
        let url = "https://all-media-resource-delivery.test/style.css";
        let cache_dir = "all-media-resource-delivery";
        super::raw_cache_put(super::raw_cache_key(cache_dir, &super::css_raw_cache_url(url)),
            Arc::new(b".plain { color:red } @media (min-width:300px) { .internal { color:blue } }".to_vec()));
        let (sender, receiver) = std::sync::mpsc::channel();
        assert!(matches!(schedule_ready_resource_for_test(url, "", cache_dir, sender),
            crate::StylesheetSchedule::Queued | crate::StylesheetSchedule::Joined));
        let first = collect_ready_resource_for_test(receiver);
        assert_eq!(first.rules.len(), 2);
        let key = crate::stylesheet_loader_cache_key(url, "");
        let retained = crate::cached_parsed_stylesheet_shared(&key).unwrap();
        for media in ["all", " \tAlL\r\n\u{000c}"] {
            let (sender, receiver) = std::sync::mpsc::channel();
            assert_eq!(schedule_ready_resource_for_test(url, media, cache_dir, sender),
                crate::StylesheetSchedule::Queued);
            let update = receiver.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
            assert_eq!(update.media, media, "subscriber retains original link media");
            assert_eq!(update.slot, 4);
            assert_eq!(update.url, url);
            assert_eq!(update.sheet.rules.len(), first.rules.len());
            for (actual, expected) in update.sheet.rules.iter().zip(&first.rules) {
                assert_eq!(actual.original_selector, expected.original_selector);
                assert_eq!(actual.declarations, expected.declarations);
                assert_eq!(actual.media_condition, expected.media_condition);
            }
            assert!(Arc::ptr_eq(&retained, &crate::cached_parsed_stylesheet_shared(&key).unwrap()),
                "resource loader reused the completed preload parse");
            assert!(matches!(receiver.recv_timeout(std::time::Duration::from_secs(10)),
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected)), "one cached delivery only");
        }
    }

    #[test]
    fn ready_raw_css_parses_while_resource_fetch_pool_is_blocked() {
        let url = "https://ready-raw-css.test/assets/root.css";
        let cache_dir = "ready-raw-css-saturated-pool";
        let mut bytes = super::css_cache_header(Some(encoding_rs::WINDOWS_1252));
        bytes.extend_from_slice(b"@layer theme { :root { --asset: url(icon.png); --tone: red } .caf\xe9 { color: var(--tone) } }");
        super::raw_cache_put(super::raw_cache_key(cache_dir, &super::css_raw_cache_url(url)), std::sync::Arc::new(bytes));
        let blocked = BlockedCssResourcePool::new();
        let (sender, receiver) = std::sync::mpsc::channel();
        assert_eq!(schedule_ready_resource_for_test(url, "(min-width: 500px)", cache_dir, sender), crate::StylesheetSchedule::Queued);
        let sheet = collect_ready_resource_for_test(receiver);
        // Completion precedes release of every CSS resource-pool worker.
        assert!(!*blocked.gate.0.lock().unwrap());
        assert_eq!(sheet.rules[1].original_selector, ".caf\u{e9}");
        assert_eq!(sheet.layer_order, vec!["theme"]);
        assert_eq!(sheet.variables["--tone"], "red");
        assert!(sheet.variables["--asset"].contains("/assets/icon.png"));
        assert!(sheet.rules.iter().all(|rule| !rule.media_condition.matches(400.0, 600.0)));
    }

    #[test]
    fn build_page_document_required_ready_css_bypasses_blocked_fetch_pool() {
        required_css_document_bypasses_blocked_pool(false);
    }

    #[test]
    fn build_page_document_required_parsed_css_bypasses_blocked_fetch_pool() {
        required_css_document_bypasses_blocked_pool(true);
    }

    fn required_css_document_bypasses_blocked_pool(warm_parsed: bool) {
        let (base, first, second, cache_dir) = if warm_parsed {
            ("https://required-parsed-css.test/page.html", "https://required-parsed-css.test/assets/first.css", "https://required-parsed-css.test/assets/second.css", "required-parsed-css-no-disk")
        } else {
            ("https://required-ready-css.test/page.html", "https://required-ready-css.test/assets/first.css", "https://required-ready-css.test/assets/second.css", "required-ready-css-no-disk")
        };
        super::raw_cache_put(super::raw_cache_key(cache_dir, &super::css_raw_cache_url(first)), std::sync::Arc::new(b".required-first { color: red; background-image: url(icon.png) }".to_vec()));
        super::raw_cache_put(super::raw_cache_key(cache_dir, &super::css_raw_cache_url(second)), std::sync::Arc::new(b".required-second { color: blue }".to_vec()));
        if warm_parsed {
            let loader: crate::StylesheetLoader = std::sync::Arc::new(move |url| {
                super::fetch_text_resource(url, Some(cache_dir))
            });
            for url in [first, second] {
                crate::load_stylesheet_cached(format!("{url}\n"), url.into(), String::new(), loader.clone(), None, true, |_| {});
            }
        }
        let mut renderer = crate::Renderer::new();
        let blocked = BlockedCssResourcePool::new();
        // No resource-hint scan/preload: required link discovery must schedule
        // parsing/delivery itself. build_page_document uses zero CSS wait.
        let mut doc = super::build_page_document(
            &mut renderer,
            "<link rel=stylesheet href='./assets/../assets/first.css'><link rel=stylesheet href='./assets/second.css'><style>.required-after { color: green }</style><div class='required-first'>Text</div>",
            base, 800.0, 600.0,
            &super::PageLoadOptions { cache_dir: Some(cache_dir.into()), load_images: false, ..Default::default() },
            false,
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while doc.pending_stylesheets.is_some() {
            assert!(std::time::Instant::now() < deadline, "required ready CSS waited behind blocked fetches");
            doc.poll_pending_stylesheets_budgeted(usize::MAX, std::time::Duration::ZERO);
            std::thread::yield_now();
        }
        assert!(!*blocked.gate.0.lock().unwrap());
        assert_eq!(doc.loaded_stylesheet_slots[&0].rules[0].original_selector, ".required-first");
        assert_eq!(doc.loaded_stylesheet_slots[&1].rules[0].original_selector, ".required-second");
        assert!(doc.loaded_linked_stylesheets.contains_key(first));
        assert!(doc.loaded_linked_stylesheets.contains_key(second));
        let asset = first.replace("first.css", "icon.png");
        assert!(doc.loaded_stylesheet_slots[&0].rules[0].declarations.get("background-image").unwrap().contains(&asset));
        assert_eq!(doc.loaded_stylesheet_slots[&0].rules.len(), 1);
        assert_eq!(doc.loaded_stylesheet_slots[&1].rules.len(), 1);
        let position = |selector: &str| doc.stylesheet.rules.iter().position(|rule| rule.original_selector == selector).unwrap();
        assert!(position(".required-first") < position(".required-second"));
        assert!(position(".required-second") < position(".required-after"));
    }

    #[test]
    fn ready_raw_css_probe_is_memory_only_nonblocking_and_pins_storage() {
        let url = "https://ready-probe.test/root.css";
        let cache_dir = "ready-probe-no-disk";
        let key = super::raw_cache_key(cache_dir, &super::css_raw_cache_url(url));
        let bytes = std::sync::Arc::new(b".old { color: red }".to_vec());
        super::raw_cache_put(key.clone(), bytes.clone());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let ready = loop {
            if let Some(ready) = super::ready_css_bytes(url, Some(cache_dir)) { break ready; }
            assert!(std::time::Instant::now() < deadline, "raw CSS cache stayed contended");
            std::thread::yield_now();
        };
        assert!(std::sync::Arc::ptr_eq(&ready.0, &bytes));
        super::raw_cache_put(key, std::sync::Arc::new(b".new { color: blue }".to_vec()));
        assert_eq!(ready.decode().unwrap(), ".old { color: red }");
        assert!(super::ready_css_bytes(url, None).is_none());
        assert!(super::ready_css_bytes("https://ready-probe.test/missing.css", Some(cache_dir)).is_none());
        let local = "http://localhost/ready-probe.css";
        super::raw_cache_put(super::raw_cache_key(cache_dir, &super::css_raw_cache_url(local)), bytes);
        assert!(super::ready_css_bytes(local, Some(cache_dir)).is_none());
        let _cache = super::RAW_RESOURCE_CACHE.lock().unwrap();
        assert!(super::ready_css_bytes(url, Some(cache_dir)).is_none());
    }

    #[test]
    fn custom_css_scheduler_does_not_substitute_ready_resource_bytes() {
        let url = "https://custom-ready-isolation.test/root.css";
        let cache_dir = "custom-ready-isolation";
        super::raw_cache_put(super::raw_cache_key(cache_dir, &super::css_raw_cache_url(url)), std::sync::Arc::new(b".wrong { color: red }".to_vec()));
        let loader: crate::StylesheetLoader = std::sync::Arc::new(|_| Ok(".custom { color: blue }".into()));
        let (sender, receiver) = std::sync::mpsc::channel();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let status = crate::schedule_stylesheet_cached(format!("{url}\n"), url.into(), String::new(), loader.clone(), None, Some((4, sender.clone())));
            if status == crate::StylesheetSchedule::Queued { break; }
            assert_eq!(status, crate::StylesheetSchedule::Contended);
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        drop(sender);
        let sheet = collect_ready_resource_for_test(receiver);
        assert_eq!(sheet.rules[0].original_selector, ".custom");
    }

    #[test]
    fn ready_raw_css_import_handoff_preserves_base_layer_and_source_order() {
        let root = "https://ready-imports.test/assets/root.css";
        let child = "https://ready-imports.test/assets/nested/child.css";
        let cache_dir = "ready-imports-no-disk";
        super::raw_cache_put(super::raw_cache_key(cache_dir, &super::css_raw_cache_url(root)), std::sync::Arc::new(b"@import 'nested/child.css' layer(theme); .tail { color: blue }".to_vec()));
        super::raw_cache_put(super::raw_cache_key(cache_dir, &super::css_raw_cache_url(child)), std::sync::Arc::new(b":root { --asset: url(icon.png) } .child { color: red }".to_vec()));
        let (sender, receiver) = std::sync::mpsc::channel();
        assert_eq!(schedule_ready_resource_for_test(root, "", cache_dir, sender), crate::StylesheetSchedule::Queued);
        let sheet = collect_ready_resource_for_test(receiver);
        let selectors: Vec<_> = sheet.rules.iter().map(|rule| rule.original_selector.as_str()).collect();
        assert_eq!(selectors, vec![":root", ".child", ".tail"]);
        assert_eq!(sheet.rules[1].layer, "theme");
        assert!(sheet.rules[2].layer.is_empty());
        assert!(sheet.variables["--asset"].contains("/assets/nested/icon.png"));
    }

    fn frame_policy_server(responses: Vec<String>) -> (String, std::thread::JoinHandle<usize>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let handle = std::thread::spawn(move || {
            use std::io::{Read, Write};
            let mut count = 0;
            for response in responses {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                            if std::time::Instant::now() >= deadline {
                                return count;
                            }
                            std::thread::sleep(std::time::Duration::from_millis(5));
                        }
                        Err(err) => panic!("{err}"),
                    }
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                    .unwrap();
                let mut request = [0; 4096];
                stream.read(&mut request).unwrap();
                count += 1;
                let _ = stream.write_all(response.as_bytes());
            }
            count
        });
        (url, handle)
    }

    fn frame_policy_response(headers: &str) -> String {
        let body = "<!doctype html><p>fresh response</p>";
        format!(
            "HTTP/1.1 200 OK\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    #[test]
    fn embedded_response_policy_rejects_before_chunks_without_retry() {
        use super::*;
        for headers in [
            "X-Frame-Options: DENY\r\n",
            "X-Frame-Options: SAMEORIGIN\r\n",
            "Content-Security-Policy: frame-ancestors 'none'\r\n",
            "Content-Security-Policy: frame-ancestors 'self'\r\n",
            "Content-Security-Policy: frame-ancestors * unsupported:\r\n",
            "Content-Type: video/mp4\r\nX-Frame-Options: DENY\r\n",
        ] {
            let (base, server) = frame_policy_server(vec![frame_policy_response(headers)]);
            let mut chunks = Vec::new();
            let result = load_document_streaming_chunks(
                &format!("{base}/movie.mp4"),
                &PageLoadOptions {
                    embedding_ancestors: vec![base, "https://outer.test".to_string()],
                    ..Default::default()
                },
                |_, chunk| chunks.push(chunk),
            );
            assert!(result.unwrap_err().contains("embedding blocked"));
            assert!(chunks.is_empty());
            assert_eq!(server.join().unwrap(), 1);
        }
    }

    #[test]
    fn embedded_host_source_paths_gate_streaming_against_ancestor_origins() {
        use super::*;
        for (path, alternative, intersect, allowed) in [
            ("", false, false, true),
            ("/", false, false, true),
            ("/test", false, false, false),
            ("/test", true, false, true),
            ("/", false, true, false),
        ] {
            // The wildcard host lets this loopback fixture test host sources
            // without implying support for literal-IP CSP source syntax.
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let base = format!("http://{address}");
            let port = address.port();
            let mut policy = format!("frame-ancestors http://*:{port}{path}");
            if alternative {
                policy.push_str(&format!(" http://*:{port}/"));
            }
            if intersect {
                policy.push_str(&format!(", frame-ancestors http://*:{port}/test"));
            }
            let response = frame_policy_response(&format!(
                "X-Frame-Options: DENY\r\nContent-Security-Policy: {policy}\r\n"
            ));
            let server = std::thread::spawn(move || {
                use std::io::{Read, Write};
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                    .unwrap();
                let mut request = [0; 4096];
                stream.read(&mut request).unwrap();
                let _ = stream.write_all(response.as_bytes());
            });
            let mut chunks = String::new();
            let result = load_document_streaming_chunks(
                &base,
                &PageLoadOptions {
                    embedding_ancestors: vec![
                        format!("{base}/test"),
                        format!("http://outer.test:{port}/top"),
                    ],
                    ..Default::default()
                },
                |_, chunk| chunks.push_str(&chunk),
            );
            server.join().unwrap();
            if allowed {
                let (body, _) = result.unwrap();
                assert_eq!(body, chunks);
                assert!(body.contains("fresh response"));
            } else {
                let error = result.unwrap_err();
                assert!(error.contains("CSP frame-ancestors rejects"), "{error}");
                assert!(!error.contains("unsupported"), "{error}");
                assert!(chunks.is_empty());
            }
        }
    }

    #[test]
    fn embedded_csp_override_and_top_level_deny_stream_normally() {
        use super::*;
        for embedded in [true, false] {
            let (base, server) = frame_policy_server(vec![frame_policy_response(
                "X-Frame-Options: DENY\r\nContent-Security-Policy: frame-ancestors 'self'\r\n",
            )]);
            let mut chunks = String::new();
            let (body, _) = load_document_streaming_chunks(
                &base,
                &PageLoadOptions {
                    embedding_ancestors: if embedded {
                        vec![base.clone()]
                    } else {
                        Vec::new()
                    },
                    ..Default::default()
                },
                |_, chunk| chunks.push_str(&chunk),
            )
            .unwrap();
            assert!(body.contains("fresh response"));
            assert_eq!(body, chunks);
            assert_eq!(server.join().unwrap(), 1);
        }
    }

    #[test]
    fn embedded_raw_memory_and_disk_snapshots_are_never_replayed() {
        use super::*;
        for memory in [true, false] {
            let (base, server) =
                frame_policy_server(vec![frame_policy_response("X-Frame-Options: DENY\r\n")]);
            let cache_dir = std::env::temp_dir().join(format!(
                "webcore-frame-policy-{}-{}",
                std::process::id(),
                base.rsplit(':').next().unwrap()
            ));
            std::fs::create_dir_all(&cache_dir).unwrap();
            let dir = cache_dir.to_string_lossy().into_owned();
            std::fs::write(url_cache_path(&base, &dir), "<p>insecure disk snapshot</p>").unwrap();
            if memory {
                raw_cache_put(
                    raw_cache_key(&dir, &base),
                    Arc::new(b"<p>insecure memory snapshot</p>".to_vec()),
                );
            }
            let options = PageLoadOptions {
                embedding_ancestors: vec![base.clone()],
                cache_dir: Some(dir.clone()),
                ..Default::default()
            };
            let mut chunks = Vec::new();
            // Exercise the cache helper directly too: loopback already bypasses
            // snapshots at the public dispatcher independently of embedding.
            let result =
                cached_fetch_document_streaming_chunks(&base, &dir, &options, |_, chunk| {
                    chunks.push(chunk)
                });
            let count = server.join().unwrap();
            std::fs::remove_dir_all(cache_dir).unwrap();
            assert_eq!(count, 1);
            assert!(result.unwrap_err().contains("X-Frame-Options DENY"));
            assert!(chunks.is_empty());
        }
    }

    #[test]
    fn embedded_redirect_checks_final_response_and_final_origin() {
        use super::*;
        // Redirect from localhost to 127.0.0.1: 'self' must use the final URL.
        for deny in [true, false] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let initial = format!("http://localhost:{port}/start");
            let final_url = format!("http://127.0.0.1:{port}/final");
            let redirect = format!(
                "HTTP/1.1 302 Found\r\nLocation: {final_url}\r\nContent-Security-Policy: frame-ancestors *\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            let final_response = frame_policy_response(if deny {
                "X-Frame-Options: DENY\r\n"
            } else {
                "X-Frame-Options: DENY\r\nContent-Security-Policy: frame-ancestors 'self'\r\n"
            });
            let server = std::thread::spawn(move || {
                use std::io::{Read, Write};
                for response in [redirect, final_response] {
                    let (mut stream, _) = listener.accept().unwrap();
                    stream
                        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                        .unwrap();
                    let mut request = [0; 4096];
                    stream.read(&mut request).unwrap();
                    let _ = stream.write_all(response.as_bytes());
                }
            });
            let mut chunks = String::new();
            let result = load_document_streaming_chunks(
                &initial,
                &PageLoadOptions {
                    embedding_ancestors: vec![final_url.clone()],
                    ..Default::default()
                },
                |url, chunk| {
                    assert_eq!(url, final_url);
                    chunks.push_str(&chunk);
                },
            );
            server.join().unwrap();
            if deny {
                assert!(result.unwrap_err().contains("X-Frame-Options DENY"));
                assert!(chunks.is_empty());
            } else {
                let (body, url) = result.unwrap();
                assert_eq!(url, final_url);
                assert_eq!(body, chunks);
            }
        }
    }

    #[test]
    fn file_url_resource_paths_decode_names_but_exclude_query_and_fragment() {
        let path = std::env::temp_dir().join("webcore a#b.html");
        let mut url = reqwest::Url::from_file_path(&path).unwrap();
        url.set_query(Some("q=ready"));
        url.set_fragment(Some("section"));
        assert_eq!(super::local_resource_path(url.as_str()).unwrap(), path);
        assert!(super::local_resource_path("file://remote.example:8080/file.html").is_err());
    }

    #[test]
    fn file_url_loaders_preserve_navigation_query_without_reading_it_as_a_path() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("examples/html/implicit_submission.html");
        let mut url = reqwest::Url::from_file_path(path).unwrap();
        url.set_query(Some("go=external&q=ready"));
        url.set_fragment(Some("form"));
        let url = url.as_str();
        let mut delivered = String::new();
        let (html, final_url) = super::load_document_streaming_chunks(
            url,
            &super::PageLoadOptions::default(),
            |chunk_url, chunk| {
                assert_eq!(chunk_url, url);
                delivered.push_str(&chunk);
            },
        )
        .unwrap();
        assert_eq!(final_url, url);
        assert!(html.contains("Implicit Submission Audit"));
        assert_eq!(delivered, html);
        let bytes = super::fetch_bytes(url).unwrap();
        let mut text_bytes = Vec::new();
        super::fetch_text_resource_uncached_streaming(url, |chunk, _| {
            text_bytes.extend_from_slice(chunk);
        })
        .unwrap();
        assert_eq!(bytes, text_bytes);
        assert!(
            String::from_utf8(bytes)
                .unwrap()
                .contains("Implicit Submission Audit")
        );
    }

    use super::*;

    #[test]
    fn new_tab_document_is_not_the_blank_document() {
        assert!(about_document_html("about:newtab").contains("<h1>Webcore</h1>"));
        assert!(about_document_html("about:newtab").contains("name=\"q\""));
        assert!(!about_document_html("about:blank").contains("<h1>"));
        let mut streamed = String::new();
        let (html, url) = load_document_streaming_chunks(
            "about:newtab",
            &PageLoadOptions::default(),
            |_, chunk| streamed.push_str(&chunk),
        )
        .unwrap();
        assert_eq!(streamed, DEFAULT_NEW_TAB_HTML);
        assert_eq!(html, DEFAULT_NEW_TAB_HTML);
        assert_eq!(url, "about:newtab");
    }

    #[test]
    fn document_reader_rejects_binary_even_when_caller_expects_html() {
        let options = PageLoadOptions::default();
        for bytes in [
            b"ID3\x04\x00\x00audio".as_slice(),
            b"<!doctype html>\0garbage".as_slice(),
            b"<html>\x01</html>".as_slice(),
            b"\x00\x00\x00\x18ftypisom".as_slice(),
            b"\x1a\x45\xdf\xa3\x00".as_slice(),
        ] {
            let mut chunks = Vec::new();
            let result = stream_document_reader(
                std::io::Cursor::new(bytes),
                "file:///bad.html".to_string(),
                &options,
                |_, chunk| chunks.push(chunk),
            );
            assert!(result.is_err(), "binary input was accepted: {bytes:?}");
            assert!(chunks.is_empty());
        }
    }

    #[test]
    fn document_reader_rejects_binary_after_valid_html_prefix() {
        let mut bytes = b"<html><body>safe".to_vec();
        bytes.extend_from_slice(&vec![b' '; 16 * 1024]);
        bytes.extend_from_slice(b"\x00binary");
        let result = stream_document_reader(
            std::io::Cursor::new(bytes),
            "file:///bad.html".to_string(),
            &PageLoadOptions::default(),
            |_, _| {},
        );
        assert!(result.is_err());
    }

    #[test]
    fn direct_media_url_opens_paused_player_without_reading_binary() {
        let url = "file:///nonexistent/clip.mp4?name=%22sample%22";
        let mut chunks = Vec::new();
        let (html, final_url) =
            load_document_streaming_chunks(url, &PageLoadOptions::default(), |chunk_url, chunk| {
                chunks.push((chunk_url, chunk))
            })
            .unwrap();
        assert_eq!(final_url, url);
        assert_eq!(chunks, [(url.to_string(), html.clone())]);
        assert!(html.contains("<video controls preload=\"metadata\""));
        assert!(!html.contains("autoplay"));
        assert!(html.contains("name=%22sample%22"));
    }

    #[test]
    fn media_document_recognizes_audio_and_escapes_source_attributes() {
        assert!(matches!(
            media_kind_from_url("https://example.com/tone.mp3?download=1"),
            Some(MediaKind::Audio)
        ));
        assert!(matches!(
            media_kind_from_content_type("video/mp4; codecs=avc1"),
            Some(MediaKind::Video)
        ));
        let html = media_document("https://example.com/tone.mp3?a=1&b=\"2\"", MediaKind::Audio);
        assert!(html.contains("<audio controls preload=\"metadata\""));
        assert!(html.contains("a=1&amp;b=&quot;2&quot;"));
    }

    #[test]
    fn direct_image_urls_cover_formats_and_reactos_png() {
        for extension in [
            "png", "apng", "jpg", "jpeg", "gif", "webp", "bmp", "avif", "jxl",
            "svg", "svgz", "ico", "cur", "tif", "tiff", "tga", "dds", "exr",
            "hdr", "pbm", "pgm", "ppm", "pnm", "pam", "qoi", "heic", "heif",
            "jp2", "psd", "pcx", "xbm", "xpm",
        ] {
            let url = format!("file:///nonexistent/image.{}?q=1#view", extension.to_uppercase());
            assert!(matches!(media_kind_from_url(&url), Some(MediaKind::Image)));
            let (html, final_url) = load_document_streaming_chunks(
                &url, &PageLoadOptions::default(), |_, _| {},
            ).unwrap();
            assert_eq!(final_url, url);
            assert!(html.contains("<img id=\"image-document\""));
            assert!(!html.contains("download="));
        }
        let url = "https://reactos.org/img/blogs/hbelusca_gui-setup/usetup_partition_list.png";
        assert!(matches!(media_kind_from_url(url), Some(MediaKind::Image)));
        let kind = media_kind_from_response(url, Some("image/png")).unwrap();
        let html = media_document(url, kind);
        assert!(html.contains(&format!("src=\"{url}\"")));
        for url in ["javascript:alert(1).png", "data:image/png,anything"] {
            assert!(media_kind_from_url(url).is_none());
        }
    }

    #[test]
    fn image_mime_and_response_precedence_preserve_html_and_hls() {
        for mime in ["image/png", "IMAGE/TIFF; charset=binary", "image/x-icon", "image/heic", "image/vnd.custom"] {
            assert!(matches!(media_kind_from_content_type(mime), Some(MediaKind::Image)));
        }
        let url = "https://example.test/image.png";
        for mime in [None, Some("application/octet-stream"), Some("invalid")] {
            assert!(matches!(media_kind_from_response(url, mime), Some(MediaKind::Image)));
        }
        for mime in ["text/html", "application/xhtml+xml", "text/plain", "application/pdf"] {
            assert!(media_kind_from_response(url, Some(mime)).is_none());
        }
        assert!(matches!(media_kind_from_url("https://example.test/live.m3u8"), Some(MediaKind::Hls)));
        assert!(matches!(media_kind_from_content_type("application/vnd.apple.mpegurl"), Some(MediaKind::Hls)));
        let html = media_document("https://example.test/live.m3u8", MediaKind::Hls);
        assert!(html.contains("data-media-type=\"application/vnd.apple.mpegurl\""));
        assert!(!html.contains("autoplay"));
    }

    #[test]
    fn media_viewer_retains_declared_container_and_escapes_mime_parameters() {
        for (mime, kind, tag) in [
            ("Video/MP4; codecs=\"avc1.640028\"", MediaKind::Video, "video"),
            ("AUDIO/WEBM; codecs=\"opus\"", MediaKind::Audio, "audio"),
            ("audio/x-m4a", MediaKind::Audio, "audio"),
            ("application/mp4", MediaKind::Video, "video"),
            ("video/quicktime", MediaKind::Video, "video"),
            ("audio/mpeg", MediaKind::Audio, "audio"),
        ] {
            assert!(matches!(media_kind_from_content_type(mime), Some(MediaKind::Audio | MediaKind::Video)));
            let html = media_document_with_content_type(
                "https://example.test/resource?x=1&y=2", kind, Some(mime),
            );
            assert!(html.contains(&format!("<{tag} controls preload=\"metadata\"")));
            assert!(html.contains(&format!("data-media-type=\"{}\"", mime.replace('"', "&quot;"))));
            assert!(html.contains("resource?x=1&amp;y=2"));
            assert!(!html.contains("autoplay"));
            assert!(!html.contains("download="));
        }
        for mime in ["text/html", "application/xhtml+xml"] {
            for suffix in ["MP4", "M4A", "WEBM", "M3U8"] {
                let url = format!("https://example.test/resource.{suffix}");
                assert!(media_kind_from_response(&url, Some(mime)).is_none());
            }
        }
        assert!(matches!(media_kind_from_response("https://example.test/TRACK.M4A", None), Some(MediaKind::Audio)));
        assert!(matches!(media_kind_from_response("https://example.test/MOVIE.WEBM", Some("application/octet-stream")), Some(MediaKind::Video)));
    }

    #[test]
    fn generated_image_document_discovers_its_same_url_resource() {
        for url in [
            "https://reactos.org/img/project-news/reactos-0416-released/gui-setup-2.png",
            "https://reactos.org/img/blogs/hbelusca_gui-setup/usetup_partition_list.png",
            "https://example.test/image.png?a=1&b=2",
        ] {
            let html = media_document(url, MediaKind::Image);
            let mut parser = crate::StreamingParser::new(url);
            let mutations = parser.feed(html.as_bytes());
            assert!(mutations.iter().any(|mutation| matches!(
                mutation,
                crate::DomMutation::ResourceHint { kind: crate::ResourceKind::Image, url: source }
                    if source == url
            )), "image document must discover its own source: {url}");
            let mut renderer = crate::Renderer::new();
            let doc = build_page_document(
                &mut renderer, &html, url, 800.0, 600.0,
                &PageLoadOptions::default(), true,
            );
            let image = doc.get_element_by_id("image-document").unwrap();
            assert_eq!(doc.get_box_by_id(image).unwrap().resolved_src, url);
            assert!(!html.contains("download="));
        }
    }

    #[test]
    fn streaming_image_document_adopts_ready_pixels_without_another_fetch() {
        let url = format!("https://example.test/native-image-{}.png", std::process::id());
        let pixels = Arc::new(vec![255, 0, 0, 255, 0, 255, 0, 255]);
        assert!(crate::cached_decoded_image(
            &url,
            Some(&move |_| Some(crate::html::DecodedImage::Raster(pixels.clone(), 2, 1))),
        ).is_some());
        let html = media_document(&url, MediaKind::Image);
        let mut frame = crate::EngineFrame::empty(800.0, 600.0);
        frame.start_streaming(&url);
        frame.feed_html_chunk(html.as_bytes());
        frame.finish_loading();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            // BrowserView uses this streaming frame, not the standalone preview loader.
            frame.update_frame();
            let image = frame.doc.get_element_by_id("image-document").unwrap();
            let image = frame.doc.get_box_by_id(image).unwrap();
            if image.image_data.is_some() && frame.doc.pending_images.is_none() {
                assert_eq!((image.image_width, image.image_height), (2, 1));
                break;
            }
            assert!(std::time::Instant::now() < deadline,
                "streaming image document must adopt the ready cache entry");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn resource_wrappers_escape_attributes_and_disallow_active_download_schemes() {
        let url = "https://example.test/image.png?q=\"><script>alert(1)</script>&x=1";
        for html in [
            media_document(url, MediaKind::Image),
            media_document(url, MediaKind::Video),
            media_document(url, MediaKind::Audio),
            media_document(url, MediaKind::Hls),
        ] {
            assert!(!html.contains("<script>"));
            assert!(html.contains("&quot;&gt;&lt;script&gt;"));
            assert!(html.contains("&amp;x=1"));
            assert!(html.contains("src=\"https://example.test/image.png?q=&quot;&gt;&lt;script&gt;alert(1)&lt;/script&gt;&amp;x=1\""));
            assert!(!html.contains("<a "));
            assert!(!html.contains("download="));
            assert!(!html.contains("position:fixed"));
        }
        let fallback = download_document(url);
        assert!(fallback.contains("download=\"image.png\""));
        assert!(fallback.contains("href=\"https://example.test/image.png?q=&quot;&gt;&lt;script&gt;alert(1)&lt;/script&gt;&amp;x=1\""));
        assert!(!fallback.contains("<script>"));
        for url in ["javascript:alert(1)", "data:text/html,<script>alert(1)</script>"] {
            let html = download_document(url);
            assert!(!html.contains("href="));
            assert!(!html.contains("<script>"));
        }
    }

    #[test]
    fn binary_resource_wrapper_never_delivers_payload_as_html() {
        for (mime, bytes) in [
            (Some("application/pdf"), b"%PDF-<script>bad</script>".as_slice()),
            (Some("application/zip"), b"PK\x03\x04<script>bad</script>".as_slice()),
            (Some("application/octet-stream"), b"\0<script>bad</script>".as_slice()),
            (None, b"\x89PNG\0<script>bad</script>".as_slice()),
        ] {
            let mut delivered = String::new();
            let (html, _) = stream_resource_reader(
                std::io::Cursor::new(bytes), "https://example.test/download".to_string(),
                mime, &PageLoadOptions::default(), |_, chunk| delivered.push_str(&chunk),
            ).unwrap();
            assert_eq!(delivered, html);
            assert!(html.contains("<a download="));
            assert!(!html.contains("<script>bad</script>"));
        }
        for mime in ["text/html", "application/xhtml+xml"] {
            let mut chunks = Vec::new();
            assert!(stream_resource_reader(
                std::io::Cursor::new(b"<!doctype html>\0garbage"),
                "https://example.test/bad.png".to_string(), Some(mime),
                &PageLoadOptions::default(), |_, chunk| chunks.push(chunk),
            ).is_err());
            assert!(chunks.is_empty());
        }
    }

    #[test]
    fn http_document_routes_image_and_binary_mime_before_reading_html() {
        use std::io::Write;
        for (mime, path, payload, expected) in [
            ("Video/MP4; codecs=\"avc1.640028\"", "resource", b"\0media".as_slice(), "data-media-type=\"Video/MP4; codecs=&quot;avc1.640028&quot;\""),
            ("AUDIO/WEBM", "resource", b"\0media".as_slice(), "<audio controls preload=\"metadata\""),
            ("application/mp4", "resource", b"\0media".as_slice(), "data-media-type=\"application/mp4\""),
            ("audio/x-m4a", "resource", b"\0media".as_slice(), "data-media-type=\"audio/x-m4a\""),
            ("video/quicktime", "resource", b"\0media".as_slice(), "data-media-type=\"video/quicktime\""),
            ("application/octet-stream", "MOVIE.MP4", b"\0media".as_slice(), "<video controls preload=\"metadata\""),
            ("text/html", "MOVIE.MP4", b"<!doctype html>\0garbage".as_slice(), ""),
            ("application/xhtml+xml", "TRACK.M4A", b"<!doctype html>\0garbage".as_slice(), ""),
            ("image/tiff", "resource.png", b"II\x2a\0image".as_slice(), "<img id=\"image-document\""),
            ("application/pdf", "resource.png", b"%PDF-\0binary".as_slice(), "<a download="),
            ("application/octet-stream", "resource", b"\0binary".as_slice(), "<a download="),
            ("text/html", "resource.png", b"<!doctype html>\0garbage".as_slice(), ""),
            ("application/xhtml+xml", "resource.png", b"<!doctype html>\0garbage".as_slice(), ""),
            ("text/html", "resource.png", b"<!doctype html><title>HTML, not an image</title>".as_slice(), "<title>HTML, not an image</title>"),
        ] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/{path}", listener.local_addr().unwrap());
            let server = std::thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                let mut request = [0u8; 4096];
                socket.read(&mut request).unwrap();
                write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", payload.len()).unwrap();
                socket.write_all(payload).unwrap();
            });
            let mut chunks = String::new();
            let result = load_document_streaming_chunks(
                &url, &PageLoadOptions::default(), |_, chunk| chunks.push_str(&chunk),
            );
            server.join().unwrap();
            if expected.is_empty() {
                assert!(result.is_err());
                assert!(chunks.is_empty());
            } else {
                let (html, final_url) = result.unwrap();
                assert_eq!(final_url, url);
                assert_eq!(chunks, html);
                assert!(html.contains(expected));
                assert!(!html.contains("binary"));
                if mime == "text/html" {
                    assert!(!html.contains("image-document"));
                    assert_eq!(html.as_bytes(), payload);
                }
            }
        }
    }

    #[test]
    fn css_decoder_recognizes_split_charset_without_delaying_plain_css() {
        let mut plain = CssByteDecoder::default();
        assert_eq!(plain.push(b"b", false), "b");
        assert_eq!(plain.push(b"ody{}", true), "ody{}");

        let bytes = b"@charset \"windows-1252\"; .caf\xe9 { color: red }";
        let mut decoder = CssByteDecoder::default();
        let mut decoded = String::new();
        for byte in bytes {
            decoded.push_str(&decoder.push(std::slice::from_ref(byte), false));
        }
        decoded.push_str(&decoder.push(&[], true));
        assert_eq!(decoded, "@charset \"windows-1252\"; .café { color: red }");

        let mut invalid = CssByteDecoder::default();
        assert!(
            invalid
                .push(b"@charset 'windows-1252'; .caf\xe9 {}", true)
                .contains(".caf�")
        );
    }

    #[test]
    fn css_decoder_bom_overrides_charset_and_survives_byte_chunks() {
        let css = "body::before { content: 'é' }";
        let mut bytes = vec![0xff, 0xfe];
        for code_unit in css.encode_utf16() {
            bytes.extend_from_slice(&code_unit.to_le_bytes());
        }
        let mut decoder = CssByteDecoder::default();
        let mut decoded = String::new();
        for byte in &bytes {
            decoded.push_str(&decoder.push(std::slice::from_ref(byte), false));
        }
        decoded.push_str(&decoder.push(&[], true));
        assert_eq!(decoded, css);

        let bytes = b"\xef\xbb\xbf@charset \"windows-1252\"; .caf\xc3\xa9 {}";
        let mut decoder = CssByteDecoder::default();
        let mut decoded = String::new();
        for byte in bytes {
            decoded.push_str(&decoder.push(std::slice::from_ref(byte), false));
        }
        decoded.push_str(&decoder.push(&[], true));
        assert_eq!(decoded, "@charset \"windows-1252\"; .café {}");

        let mut late = CssByteDecoder::default();
        let mut bytes = b"@charset \"".to_vec();
        bytes.extend(std::iter::repeat_n(b' ', 1013));
        bytes.extend_from_slice(b"\"; .caf\xe9 {}");
        assert!(late.push(&bytes, true).contains(".caf�"));
    }

    #[test]
    fn css_http_charset_precedes_declaration_but_not_bom() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            reqwest::header::CONTENT_TYPE,
            "text/css; charset=windows-1252".parse().unwrap(),
        );
        let http_encoding = css_http_encoding(&headers);
        assert_eq!(http_encoding, Some(encoding_rs::WINDOWS_1252));

        let mut decoder = CssByteDecoder {
            http_encoding,
            ..Default::default()
        };
        assert_eq!(
            decoder.push(b"@charset \"UTF-8\"; .caf\xe9 {}", true),
            "@charset \"UTF-8\"; .café {}"
        );
        let mut decoder = CssByteDecoder {
            http_encoding,
            ..Default::default()
        };
        assert_eq!(
            decoder.push(b"\xef\xbb\xbf.caf\xc3\xa9 {}", true),
            ".café {}"
        );

        headers.insert(
            reqwest::header::CONTENT_TYPE,
            "text/css; charset=not-an-encoding".parse().unwrap(),
        );
        assert_eq!(css_http_encoding(&headers), None);
    }

    #[test]
    fn stylesheet_http_charset_decodes_streamed_response() {
        use std::io::{Read, Write};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/style.css", listener.local_addr().unwrap());
        let body = b"@charset \"UTF-8\"; .caf\xe9 { color: red }";
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 4096];
            stream.read(&mut request).unwrap();
            let headers = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/css; charset=windows-1252\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(headers.as_bytes()).unwrap();
            stream.write_all(body).unwrap();
        });

        let css = fetch_text_resource(&url, None).unwrap();
        server.join().unwrap();
        assert!(css.contains(".café"));
    }

    #[test]
    fn cached_css_keeps_raw_bytes_for_streamed_and_complete_loads() {
        let cache_dir =
            std::env::temp_dir().join(format!("webcore-css-encoding-cache-{}", std::process::id()));
        std::fs::create_dir_all(&cache_dir).unwrap();
        let source = cache_dir.join("source.css");
        let bytes = b"@charset \"windows-1252\"; .caf\xe9 { color: red }";
        std::fs::write(&source, bytes).unwrap();
        let url = source.to_string_lossy().to_string();
        let cache_dir_str = cache_dir.to_string_lossy().to_string();

        let complete = fetch_text_resource(&url, Some(&cache_dir_str)).unwrap();
        let mut streamed = String::new();
        fetch_text_resource_streaming(&url, Some(&cache_dir_str), |chunk| streamed.push_str(chunk))
            .unwrap();
        let raw_key = raw_cache_key(&cache_dir_str, &css_raw_cache_url(&url));
        let cached = raw_cache_get(&raw_key).unwrap();
        let (encoding, cached_bytes) = css_cache_body(&cached).unwrap();
        assert_eq!(encoding, None);
        assert_eq!(cached_bytes, bytes);
        assert_eq!(complete, streamed);
        assert!(complete.contains(".café"));
        let _ = std::fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn cached_css_disk_replays_http_charset() {
        let cache_dir =
            std::env::temp_dir().join(format!("webcore-css-http-cache-{}", std::process::id()));
        std::fs::create_dir_all(&cache_dir).unwrap();
        let url = cache_dir.join("source.css").to_string_lossy().to_string();
        let cache_dir_str = cache_dir.to_string_lossy().to_string();
        let path = url_cache_path(&css_raw_cache_url(&url), &cache_dir_str);
        let mut cached = css_cache_header(Some(encoding_rs::WINDOWS_1252));
        cached.extend_from_slice(b".caf\xe9 { color: red }");
        std::fs::write(path, cached).unwrap();

        let css = fetch_text_resource(&url, Some(&cache_dir_str)).unwrap();
        assert_eq!(css, ".café { color: red }");
        let _ = std::fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn css_fetch_timing_disabled_has_no_clock_calls_and_preserves_delivery() {
        let source = vec![b'x'; 17 * 1024];
        let mut reader = std::io::Cursor::new(&source);
        let mut delivered = Vec::new();
        let mut timings = CssFetchTimings::default();
        let acquisitions = std::cell::Cell::new(0);
        let client = acquire_css_client::<false, _>(&mut timings, || {
            acquisitions.set(acquisitions.get() + 1);
            "unchanged client"
        }, || panic!("disabled CSS client timing must never read the clock"));
        assert_eq!(client, "unchanged client");
        assert_eq!(acquisitions.get(), 1);
        let saw = consume_css_body::<false>(
            &mut reader, Some(encoding_rs::WINDOWS_1252),
            &mut |bytes, encoding| {
                assert_eq!(encoding.unwrap().name(), encoding_rs::WINDOWS_1252.name());
                delivered.extend_from_slice(bytes);
            },
            &mut timings, || panic!("disabled CSS timing must never read the clock"),
        ).unwrap();
        assert!(saw);
        assert_eq!(delivered, source);
        assert_eq!(timings.bytes, 0);
        assert_eq!(timings.client_acquire, std::time::Duration::ZERO);
        assert_eq!(timings.request_to_headers, std::time::Duration::ZERO);
        assert_eq!(timings.body_read, std::time::Duration::ZERO);
        assert_eq!(timings.chunk_callback, std::time::Duration::ZERO);
    }

    #[test]
    fn css_fetch_timing_client_acquisition_subspan_preserves_inclusive_headers() {
        let mut timings = CssFetchTimings::default();
        let ticks = std::cell::Cell::new(0u64);
        let clock_calls = std::cell::Cell::new(0);
        let acquisitions = std::cell::Cell::new(0);
        let base = std::time::Instant::now();
        let clock = || {
            clock_calls.set(clock_calls.get() + 1);
            base + std::time::Duration::from_millis(ticks.get())
        };
        for (acquire_ms, send_ms) in [(35, 481), (7, 11)] {
            let request_started = clock();
            let client = acquire_css_client::<true, _>(&mut timings, || {
                acquisitions.set(acquisitions.get() + 1);
                ticks.set(ticks.get() + acquire_ms);
                acquisitions.get()
            }, clock);
            assert_eq!(client, acquisitions.get());
            ticks.set(ticks.get() + send_ms);
            timings.request_to_headers += clock().saturating_duration_since(request_started);
        }
        assert_eq!(acquisitions.get(), 2);
        assert_eq!(clock_calls.get(), 8);
        assert_eq!(timings.client_acquire, std::time::Duration::from_millis(42));
        assert_eq!(timings.request_to_headers, std::time::Duration::from_millis(534));
        assert_eq!(timings.body_read, std::time::Duration::ZERO);
        assert_eq!(timings.chunk_callback, std::time::Duration::ZERO);
        assert_eq!(timings.bytes, 0);
    }

    #[test]
    fn css_fetch_timing_split_counts_reads_callbacks_and_failed_read_exactly() {
        let source = vec![b'x'; 17 * 1024];
        let mut reader = std::io::Cursor::new(&source);
        let mut delivered = Vec::new();
        let mut timings = CssFetchTimings::default();
        let ticks = std::cell::Cell::new(0u64);
        let base = std::time::Instant::now();
        let clock = || {
            let tick = ticks.get();
            ticks.set(tick + 1);
            base + std::time::Duration::from_millis(tick * 7)
        };
        assert!(consume_css_body::<true>(
            &mut reader, None,
            &mut |bytes, encoding| {
                assert!(encoding.is_none());
                delivered.extend_from_slice(bytes);
            },
            &mut timings, clock,
        ).unwrap());
        assert_eq!(delivered, source);
        assert_eq!(timings.bytes, source.len());
        // Two successful reads and the EOF read; two callbacks, separately timed.
        assert_eq!(timings.body_read, std::time::Duration::from_millis(21));
        assert_eq!(timings.chunk_callback, std::time::Duration::from_millis(14));
        assert_eq!(ticks.get(), 10);

        struct FailedRead;
        impl Read for FailedRead {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("CSS read failure"))
            }
        }
        let mut failed = CssFetchTimings::default();
        let result = consume_css_body::<true>(
            &mut FailedRead, None,
            &mut |_, _| panic!("failed read cannot deliver a chunk"),
            &mut failed, clock,
        );
        assert_eq!(result.unwrap_err(), "CSS read failure");
        assert_eq!(failed.body_read, std::time::Duration::from_millis(7));
        assert_eq!(failed.chunk_callback, std::time::Duration::ZERO);
        assert_eq!(failed.bytes, 0);
        assert_eq!(ticks.get(), 12);
    }

    #[test]
    fn css_fetch_timing_callback_cost_is_excluded_from_reads_and_delivery_survives_late_error() {
        struct TimedReader<'a> {
            source: std::io::Cursor<&'a [u8]>,
            ticks: &'a std::cell::Cell<u64>,
            fail_at_eof: bool,
        }
        impl Read for TimedReader<'_> {
            fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
                self.ticks.set(self.ticks.get() + 3);
                let n = self.source.read(bytes)?;
                if n == 0 && self.fail_at_eof {
                    Err(std::io::Error::other("CSS late read failure"))
                } else {
                    Ok(n)
                }
            }
        }
        for length in [0, 17 * 1024] {
            for fail_at_eof in [false, true] {
                let source = vec![b'x'; length];
                let ticks = std::cell::Cell::new(0u64);
                let base = std::time::Instant::now();
                let mut reader = TimedReader {
                    source: std::io::Cursor::new(source.as_slice()),
                    ticks: &ticks,
                    fail_at_eof,
                };
                let mut delivered = Vec::new();
                let mut timings = CssFetchTimings::default();
                let result = consume_css_body::<true>(
                    &mut reader, None,
                    &mut |bytes, encoding| {
                        assert!(encoding.is_none());
                        delivered.extend_from_slice(bytes);
                        ticks.set(ticks.get() + 17);
                    },
                    &mut timings,
                    || base + std::time::Duration::from_millis(ticks.get()),
                );
                if fail_at_eof {
                    assert_eq!(result.unwrap_err(), "CSS late read failure");
                } else {
                    assert_eq!(result.unwrap(), length > 0);
                }
                assert_eq!(delivered, source);
                assert_eq!(timings.bytes, length);
                let reads = if length == 0 { 1 } else { 3 };
                let callbacks = if length == 0 { 0 } else { 2 };
                assert_eq!(timings.body_read, std::time::Duration::from_millis(reads * 3));
                assert_eq!(timings.chunk_callback, std::time::Duration::from_millis(callbacks * 17));
                assert_eq!(timings.body_read + timings.chunk_callback,
                    std::time::Duration::from_millis(ticks.get()));
            }
        }
    }

    #[test]
    fn local_stylesheet_streams_file_chunks_without_splitting_utf8_text() {
        let path = std::env::temp_dir().join(format!(
            "webcore-css-file-stream-{}.css",
            std::process::id()
        ));
        let source = format!("{}é.tail {{ color: red }}", "a".repeat(16 * 1024 - 1));
        std::fs::write(&path, source.as_bytes()).unwrap();
        let url = format!("file://{}", path.display());

        let mut chunks = Vec::new();
        fetch_text_resource_uncached_streaming(&url, |bytes, encoding| {
            assert!(encoding.is_none());
            chunks.push(bytes.to_vec());
        })
        .unwrap();
        assert!(chunks.len() > 1);
        assert!(chunks.iter().all(|chunk| chunk.len() <= 16 * 1024));

        let mut decoded = String::new();
        fetch_text_resource_streaming(&url, None, |chunk| decoded.push_str(chunk)).unwrap();
        assert_eq!(decoded, source);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn image_bytes_load_from_file_urls_and_resolved_local_paths() {
        let path = std::env::temp_dir().join(format!(
            "webcore-local-image-bytes-{}.png",
            std::process::id()
        ));
        let bytes = b"local image bytes";
        std::fs::write(&path, bytes).unwrap();
        let file_url = format!("file://{}", path.display());
        assert_eq!(fetch_bytes(&file_url).unwrap(), bytes);
        assert_eq!(fetch_bytes(path.to_str().unwrap()).unwrap(), bytes);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn image_http_error_is_not_retried_with_certificate_fallback() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/image", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let running = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let server_running = running.clone();
        let server = std::thread::spawn(move || {
            let mut requests = 0;
            while server_running.load(std::sync::atomic::Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        let mut request = [0; 2048];
                        let mut received = Vec::new();
                        loop {
                            let count = stream.read(&mut request).unwrap();
                            if count == 0 {
                                break;
                            }
                            received.extend_from_slice(&request[..count]);
                            if received.windows(4).any(|window| window == b"\r\n\r\n") {
                                break;
                            }
                        }
                        stream
                            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .unwrap();
                        requests += 1;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                    Err(e) => panic!("local image server: {e}"),
                }
            }
            requests
        });
        let error = fetch_bytes(&url).unwrap_err();
        running.store(false, std::sync::atomic::Ordering::Relaxed);
        assert!(error.contains("403"));
        assert_eq!(server.join().unwrap(), 1);
    }

    #[test]
    fn stylesheet_http_error_is_not_retried_with_certificate_fallback() {
        use std::io::{Read, Write};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/missing.css", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let running = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let server_running = running.clone();
        let server = std::thread::spawn(move || {
            let mut requests = 0;
            while server_running.load(std::sync::atomic::Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let mut request = [0; 2048];
                        let mut received = Vec::new();
                        loop {
                            let count = stream.read(&mut request).unwrap();
                            if count == 0 {
                                break;
                            }
                            received.extend_from_slice(&request[..count]);
                            if received.windows(4).any(|window| window == b"\r\n\r\n") {
                                break;
                            }
                        }
                        stream
                            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .unwrap();
                        requests += 1;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                    Err(e) => panic!("local stylesheet server: {e}"),
                }
            }
            requests
        });

        let error = fetch_text_resource(&url, None).unwrap_err();
        running.store(false, std::sync::atomic::Ordering::Relaxed);
        assert!(error.contains("404"));
        assert_eq!(server.join().unwrap(), 1);
    }

    #[test]
    fn page_session_emits_loading_preview_before_final_result() {
        let session = PageSession::new(PageLoadOptions {
            emit_preview: false,
            load_images: false,
            ..Default::default()
        });
        let (tx, rx) = std::sync::mpsc::channel();
        session.navigate(
            "file:///definitely/not/a/real/webcore/file.html".to_string(),
            320.0,
            240.0,
            move |event| {
                let PageSessionEvent::Page { preview, doc, .. } = event;
                let _ = tx.send((preview, doc.title));
            },
        );

        let first = rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("loading preview event");
        assert!(first.0, "first event should be a non-blocking preview");
        assert_eq!(first.1, "Loading");

        let final_event = rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("final event");
        assert!(!final_event.0, "second event should be final");
    }

    #[test]
    fn file_document_loading_emits_streaming_preview() {
        let path = std::env::temp_dir().join(format!(
            "webcore-streaming-preview-{}.html",
            std::process::id()
        ));
        let html = format!(
            "<!doctype html><title>x</title><body>{}</body>",
            "hello ".repeat(400)
        );
        std::fs::write(&path, html).unwrap();
        let url = format!("file://{}", path.display());
        let mut previews = 0usize;
        let result = load_document_progressive(
            &url,
            &PageLoadOptions {
                emit_preview: true,
                preview_after_bytes: 128,
                preview_interval_bytes: usize::MAX / 4,
                load_images: false,
                ..Default::default()
            },
            |preview_url, preview_html| {
                assert_eq!(preview_url, url);
                assert!(!preview_html.is_empty());
                previews += 1;
            },
        );
        let _ = std::fs::remove_file(&path);
        let (final_html, final_url) = result.expect("file load should complete");
        assert_eq!(final_url, url);
        assert!(final_html.contains("hello"));
        assert_eq!(previews, 1, "file loading should emit one early preview");
    }

    #[test]
    fn inline_style_boundary_emits_preview_before_byte_threshold() {
        let path = std::env::temp_dir().join(format!(
            "webcore-inline-style-preview-{}.html",
            std::process::id()
        ));
        let html = concat!(
            "<!doctype html><html><head>",
            "<style>body{background:#123;color:white}.hero{font-size:32px}</style>",
            "</head><body><div class=hero>Ready early</div>",
            "</body></html>"
        );
        std::fs::write(&path, html).unwrap();
        let url = format!("file://{}", path.display());
        let mut previews = Vec::new();
        let result = load_document_progressive(
            &url,
            &PageLoadOptions {
                emit_preview: true,
                preview_after_bytes: 64 * 1024,
                preview_interval_bytes: usize::MAX / 4,
                load_images: false,
                ..Default::default()
            },
            |preview_url, preview_html| {
                assert_eq!(preview_url, url);
                previews.push(preview_html);
            },
        );
        let _ = std::fs::remove_file(&path);
        result.expect("file load should complete");
        assert_eq!(
            previews.len(),
            1,
            "closing an inline <style> should produce an early styled preview"
        );
        assert!(previews[0].contains("font-size:32px"));
    }

    #[test]
    fn early_preview_handles_multibyte_html_and_case_without_tail_allocation() {
        let large = "\u{20ac}".repeat(4097);
        assert!(super::should_emit_early_preview(&large, false));
        assert!(!super::should_emit_early_preview(&large, true));
        let prefix = "\u{20ac}".repeat(100);
        for tag in ["</StYlE>", "</HeAd>", "<BoDy>"] {
            assert!(super::should_emit_early_preview(&format!("{prefix}{tag}"), false));
        }
        assert!(!super::should_emit_early_preview(&prefix, false));
        assert!(!super::should_emit_early_preview("<body>", false));
    }

    #[test]
    fn head_only_preview_releases_body_before_next_read() {
        assert_head_only_body_release(&[]);
    }

    #[test]
    fn head_only_preview_preserves_body_release_through_whitespace() {
        assert_head_only_body_release(&[" \n\t", "\r\n \x0c"]);
    }

    fn assert_head_only_body_release(whitespace: &[&str]) {
        use std::cell::Cell;
        use std::rc::Rc;

        struct Reader {
            chunks: std::vec::IntoIter<Vec<u8>>,
            reads: usize,
            before_later_read: usize,
            body_seen: Rc<Cell<bool>>,
            previews: Rc<Cell<usize>>,
        }

        impl std::io::Read for Reader {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if (1..self.before_later_read).contains(&self.reads) {
                    assert_eq!(
                        self.previews.get(),
                        1,
                        "whitespace must not force extra previews before body delivery"
                    );
                }
                if self.reads == self.before_later_read {
                    assert!(
                        self.body_seen.get(),
                        "body must be laid out before the next read"
                    );
                }
                self.reads += 1;
                let Some(chunk) = self.chunks.next() else {
                    return Ok(0);
                };
                assert!(chunk.len() <= buf.len());
                buf[..chunk.len()].copy_from_slice(&chunk);
                Ok(chunk.len())
            }
        }

        let head = format!("<html><head>{}</head>", " ".repeat(16 * 1024 - 19));
        let body = "<body><div id='useful'>Inbox ready</div>";
        let tail = "<div id='later'>Later content</div></body></html>";
        let body_seen = Rc::new(Cell::new(false));
        let previews = Rc::new(Cell::new(0));
        let mut input_chunks = vec![head.as_bytes().to_vec()];
        input_chunks.extend(whitespace.iter().map(|text| text.as_bytes().to_vec()));
        input_chunks.push(body.as_bytes().to_vec());
        input_chunks.push(tail.as_bytes().to_vec());
        let mut frame = crate::EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("https://example.test/");
        let mut chunks = Vec::new();
        let (html, _) = super::stream_document_reader(
            Reader {
                chunks: input_chunks.into_iter(),
                reads: 0,
                before_later_read: whitespace.len() + 2,
                body_seen: body_seen.clone(),
                previews: previews.clone(),
            },
            "https://example.test/".to_string(),
            &super::PageLoadOptions::default(),
            |_, chunk| {
                previews.set(previews.get() + 1);
                frame.feed_html_chunk(chunk.as_bytes());
                if let Some(id) = frame.doc.get_element_by_id("useful") {
                    frame.update_frame();
                    assert_eq!(frame.get_text_content(id).as_deref(), Some("Inbox ready"));
                    assert!(frame.doc.get_box_by_id(id).unwrap().layout.border_rect.h > 0.0);
                    body_seen.set(true);
                } else {
                    assert!(!body_seen.get());
                }
                chunks.push(chunk);
            },
        )
        .unwrap();
        let whitespace = whitespace.concat();
        assert_eq!(
            chunks,
            vec![
                head.clone(),
                format!("{whitespace}{body}"),
                tail.to_string()
            ]
        );
        assert_eq!(html, format!("{head}{whitespace}{body}{tail}"));
    }

    #[test]
    fn head_only_progressive_preview_releases_body_once() {
        let path = std::env::temp_dir().join(format!(
            "webcore-head-only-preview-{}.html",
            std::process::id()
        ));
        let head = format!("<html><head>{}</head>", " ".repeat(16 * 1024 - 19));
        assert_eq!(head.len(), 16 * 1024);
        let body_prefix = "<body><div id='useful'>Inbox ready</div>";
        let body = format!("{body_prefix}{}", " ".repeat(16 * 1024 - body_prefix.len()));
        let html = format!("{head}{body}<div id='later'>Later content</div></body></html>");
        std::fs::write(&path, &html).unwrap();
        let url = format!("file://{}", path.display());
        let mut previews = Vec::new();
        let result = super::load_document_progressive(
            &url,
            &super::PageLoadOptions {
                load_images: false,
                ..Default::default()
            },
            |_, html| previews.push(html),
        );
        let _ = std::fs::remove_file(&path);
        assert_eq!(result.unwrap().0, html);
        assert_eq!(previews, vec![head.clone(), format!("{head}{body}")]);
        assert!(previews[1].contains("Inbox ready"));
        assert!(!previews[1].contains("Later content"));
    }

    #[test]
    fn head_only_page_session_preview_does_not_throttle_first_body() {
        let path = std::env::temp_dir().join(format!(
            "webcore-head-only-session-{}.html",
            std::process::id()
        ));
        let head = format!("<html><head>{}</head>", " ".repeat(16 * 1024 - 19));
        let body_prefix = "<body><div id='useful'>Inbox ready</div>";
        let body = format!("{body_prefix}{}", " ".repeat(16 * 1024 - body_prefix.len()));
        std::fs::write(&path, format!("{head}{body}</body></html>")).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        super::PageSession::new(super::PageLoadOptions {
            load_images: false,
            ..Default::default()
        })
        .navigate(
            format!("file://{}", path.display()),
            320.0,
            240.0,
            move |event| {
                let super::PageSessionEvent::Page { doc, preview, .. } = event;
                let useful = doc.get_element_by_id("useful").map(|id| {
                    let node = doc.get_box_by_id(id).unwrap();
                    (crate::dom::get_text_content(node), node.layout.border_rect.h)
                });
                let _ = tx.send((preview, useful));
            },
        );
        let mut first_useful = None;
        loop {
            let (preview, useful) = rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .expect("page session should complete");
            if first_useful.is_none() && useful.is_some() {
                first_useful = Some((preview, useful.unwrap()));
            }
            if !preview {
                break;
            }
        }
        let _ = std::fs::remove_file(&path);
        let (preview, (text, height)) = first_useful.expect("body content should be emitted");
        assert!(preview, "first useful body must not wait for completion");
        assert_eq!(text, "Inbox ready");
        assert!(height > 0.0);
    }

    #[test]
    fn head_preview_with_body_keeps_normal_batching() {
        assert!(super::head_preview_needs_body("<HEAD></HeAd> \n\t"));
        assert!(!super::head_preview_needs_body(
            "<head></head><body>Inbox ready"
        ));
        assert!(!super::head_preview_needs_body("<head></head"));
        let first = format!("<html><head></head><body>{}", "hello ".repeat(100));
        let html = format!("{first}{}", "content ".repeat(3000));
        let mut chunks = Vec::new();
        super::stream_document_reader(
            std::io::Cursor::new(html.as_bytes()),
            "https://example.test/".to_string(),
            &super::PageLoadOptions::default(),
            |_, chunk| chunks.push(chunk),
        )
        .unwrap();
        assert_eq!(
            chunks.len(),
            2,
            "no extra body preview when head preview already has body"
        );
        assert_eq!(chunks.concat(), html);
    }

    #[test]
    fn head_stylesheet_links_are_emitted_before_body_batch_threshold() {
        let head_prefix = format!(
            "<html><head>{}",
            "<meta name='filler' content='a'>".repeat(700)
        );
        assert!(head_prefix.len() > 16 * 1024);
        assert!(head_prefix.len() < 32 * 1024);
        let html = format!(
            "{head_prefix}<link rel='stylesheet' href='critical.css'></head><body>{}</body></html>",
            "content".repeat(20_000)
        );
        let mut chunks = Vec::new();
        stream_document_reader(
            std::io::Cursor::new(html.as_bytes()),
            "https://example.test/".to_string(),
            &PageLoadOptions {
                emit_preview: true,
                preview_after_bytes: 16 * 1024,
                preview_interval_bytes: 128 * 1024,
                ..Default::default()
            },
            |_, chunk| chunks.push(chunk),
        )
        .unwrap();
        assert!(chunks.len() >= 3);
        assert!(!chunks[0].contains("critical.css"));
        assert!(chunks[1].contains("critical.css"));
        assert!(chunks[1].contains("</head>"));
        assert!(chunks[0].len() + chunks[1].len() < 128 * 1024);
        assert_eq!(chunks.concat(), html);
    }

    #[test]
    fn preview_uses_cached_linked_stylesheet_without_fetching() {
        let dir =
            std::env::temp_dir().join(format!("webcore-cached-preview-css-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let css = dir.join("style.css");
        std::fs::write(
            &css,
            "#hero { color: rgb(9, 8, 7); background: rgb(1, 2, 3); }",
        )
        .unwrap();
        let html =
            r#"<!doctype html><link rel="stylesheet" href="style.css"><p id="hero">Styled</p>"#;
        let base = format!("file://{}/index.html", dir.display());

        let warmed = crate::load_html_reusing_with_resource_loaders_and_wait_mode(
            html,
            &base,
            800.0,
            600.0,
            crate::types::ComponentRegistry::default(),
            None,
            None,
            None,
            None,
            false,
            true,
            true,
            std::time::Duration::from_secs(1),
        );
        let hero = warmed.get_element_by_id("hero").unwrap();
        let hero_box = warmed.get_box_by_id(hero).unwrap();
        assert_eq!(hero_box.style.text.color, crate::Color::rgb(9, 8, 7));

        std::fs::write(&css, "#hero { color: rgb(200, 0, 0); }").unwrap();
        let preview = crate::load_html_reusing_with_resource_loaders_and_wait_mode(
            html,
            &base,
            800.0,
            600.0,
            crate::types::ComponentRegistry::default(),
            None,
            None,
            None,
            None,
            false,
            false,
            true,
            std::time::Duration::ZERO,
        );

        let _ = std::fs::remove_dir_all(&dir);
        let hero = preview.get_element_by_id("hero").unwrap();
        let hero_box = preview.get_box_by_id(hero).unwrap();
        assert_eq!(
            hero_box.style.text.color,
            crate::Color::rgb(9, 8, 7),
            "preview should use the already parsed linked stylesheet without fetching the changed file"
        );
        assert_eq!(hero_box.style.background.background_color, crate::Color::rgb(1, 2, 3));
    }

    #[test]
    fn hot_document_cache_still_emits_streaming_preview() {
        let cache_dir =
            std::env::temp_dir().join(format!("webcore-hot-document-cache-{}", std::process::id()));
        std::fs::create_dir_all(&cache_dir).unwrap();
        let cache_dir_str = cache_dir.to_string_lossy().to_string();
        let url = "https://example.test/cached-stream.html";
        let html = format!(
            "{}{}",
            concat!(
                "<!doctype html><html><head>",
                "<style>body{color:rgb(4,5,6)}</style>",
                "</head><body><p>first paint</p>"
            ),
            "<div>tail</div>".repeat(4000)
        );
        raw_cache_put(
            raw_cache_key(&cache_dir_str, url),
            Arc::new(html.clone().into_bytes()),
        );

        let mut previews = Vec::new();
        let result = load_document_progressive(
            url,
            &PageLoadOptions {
                cache_dir: Some(cache_dir_str),
                emit_preview: true,
                preview_after_bytes: 512 * 1024,
                preview_interval_bytes: usize::MAX / 4,
                load_images: false,
                ..Default::default()
            },
            |_, preview_html| previews.push(preview_html),
        );

        let _ = std::fs::remove_dir_all(&cache_dir);
        let (final_html, final_url) = result.expect("cached document should load");
        assert_eq!(final_url, url);
        assert_eq!(final_html.len(), html.len());
        assert_eq!(previews.len(), 1);
        assert!(
            previews[0].len() < html.len(),
            "hot cache should emit an early chunk preview instead of waiting for the complete document"
        );
        assert!(previews[0].contains("body{color:rgb(4,5,6)}"));
    }

    #[test]
    fn snapshot_cache_bypasses_local_and_intranet_urls() {
        for url in [
            "http://localhost/genie/",
            "http://127.0.0.1/genie/",
            "http://192.168.1.5/app/",
            "http://172.16.4.2/app/",
            "http://10.0.0.2/app/",
            "http://hermes/tdc/",
        ] {
            assert!(
                should_bypass_snapshot_cache(url),
                "local app URL must not replay stale snapshot cache: {url}"
            );
        }
        assert!(!should_bypass_snapshot_cache("https://finance.yahoo.com/"));
    }

    #[test]
    fn cached_byte_fetch_reuses_raw_cache_storage() {
        let url = "https://example.test/shared-raw-cache-storage.png";
        let cache_dir = format!("webcore-shared-raw-cache-storage-{}", std::process::id());
        let bytes = Arc::new(vec![0x42; 64 * 1024]);
        raw_cache_put(raw_cache_key(&cache_dir, url), bytes.clone());

        let first = cached_fetch_bytes_arc(url, &cache_dir).unwrap();
        let second = cached_fetch_bytes_arc(url, &cache_dir).unwrap();
        assert!(Arc::ptr_eq(&bytes, &first));
        assert!(Arc::ptr_eq(&first, &second));
        assert!(Arc::ptr_eq(
            &bytes,
            &cached_bytes_if_present(url, &cache_dir).unwrap()
        ));
        // The owned-byte API must still return independently mutable storage.
        let mut owned = cached_fetch_bytes(url, &cache_dir).unwrap();
        owned[0] = 0;
        assert_eq!(bytes[0], 0x42);
    }

    #[test]
    fn preload_ignores_unsupported_and_disabled_resource_hints() {
        let options = PageLoadOptions {
            load_images: false,
            ..Default::default()
        };
        let state = Arc::new(Mutex::new(PreloadState::default()));
        let mut parser = crate::StreamingParser::new("https://example.test/");
        for _ in 0..3 {
            scan_html_chunk_for_resources(
                &mut parser,
                br#"<link rel="preload" as="font" href="font.woff2"><link rel="preload" as="script" href="app.js"><img src="photo.png">"#,
                &options,
                &state,
            );
            assert!(parser.take_resource_hints().is_empty());
            assert!(state.lock().unwrap().scheduled.is_empty());
        }
        schedule_preload(
            crate::ResourceKind::Preconnect,
            "https://example.test/".into(),
            &options,
            &state,
        );
        assert!(state.lock().unwrap().scheduled.is_empty());
    }

    #[test]
    fn stylesheet_preload_warms_parsed_css_cache() {
        let dir =
            std::env::temp_dir().join(format!("webcore-preload-parsed-css-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let css = dir.join("early.css");
        std::fs::write(&css, "#hero { color: rgb(12, 34, 56); }").unwrap();
        let base = format!("file://{}/index.html", dir.display());
        let resolved = crate::html::resolve_url("early.css", &base);
        let cache_key = format!("{resolved}\n");
        let mut parser = crate::StreamingParser::new(&base);
        let state = Arc::new(Mutex::new(PreloadState::default()));

        scan_html_chunk_for_resources(
            &mut parser,
            br#"<head><link rel="stylesheet" href="early.css"></head>"#,
            &PageLoadOptions {
                emit_preview: false,
                load_images: false,
                ..Default::default()
            },
            &state,
        );
        assert!(parser.take_resource_hints().is_empty());

        let mut cached = None;
        for _ in 0..50 {
            cached = crate::cached_parsed_stylesheet(&cache_key);
            if cached.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let _ = std::fs::remove_dir_all(&dir);
        let sheet = cached.expect("stylesheet preload should parse into the shared CSS cache");
        assert!(
            sheet
                .rules
                .iter()
                .any(|rule| rule.original_selector.contains("#hero")),
            "preloaded parsed stylesheet should retain its rules"
        );
        let ready_state = Arc::new(Mutex::new(PreloadState::default()));
        schedule_preload(
            crate::ResourceKind::Stylesheet,
            resolved,
            &PageLoadOptions::default(),
            &ready_state,
        );
        assert!(ready_state.lock().unwrap().scheduled.is_empty());
    }

    #[test]
    fn image_preload_warms_decoded_image_cache() {
        let image_url =
            "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='3' height='2'/%3E";
        let mut parser = crate::StreamingParser::new("https://example.test/news/");
        let state = Arc::new(Mutex::new(PreloadState::default()));

        scan_html_chunk_for_resources(
            &mut parser,
            format!(r#"<img loading="lazy" data-src="{image_url}">"#).as_bytes(),
            &PageLoadOptions {
                emit_preview: false,
                load_images: true,
                ..Default::default()
            },
            &state,
        );

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let decoded = loop {
            if let Some(decoded) = crate::cached_decoded_image_ready(image_url) {
                break decoded;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "image preload should decode into the shared image cache"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        let (_, w, h) = crate::html::decoded_image_pixels(decoded).expect("decoded pixels");
        assert_eq!((w, h), (3, 2));
        let ready_state = Arc::new(Mutex::new(PreloadState::default()));
        schedule_preload(
            crate::ResourceKind::Image,
            image_url.into(),
            &PageLoadOptions::default(),
            &ready_state,
        );
        assert!(ready_state.lock().unwrap().scheduled.is_empty());
    }

    #[test]
    fn preview_uses_ready_decoded_image_cache_without_fetching() {
        let image_url = format!("https://example.test/ready-{}.png", std::process::id());
        let pixels = Arc::new(vec![
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
        ]);
        let loader_pixels = pixels.clone();
        let warmed = crate::cached_decoded_image(
            &image_url,
            Some(&move |_| {
                Some(crate::html::DecodedImage::Raster(
                    loader_pixels.clone(),
                    2,
                    2,
                ))
            }),
        );
        assert!(
            warmed.is_some(),
            "test setup should warm decoded image cache"
        );

        let html = format!(r#"<!doctype html><img id="hero" src="{image_url}">"#);
        let preview = crate::load_html_reusing_with_resource_loaders_and_wait_mode(
            &html,
            "https://example.test/index.html",
            800.0,
            600.0,
            crate::types::ComponentRegistry::default(),
            None,
            None,
            None,
            None,
            false,
            false,
            true,
            std::time::Duration::ZERO,
        );
        let hero = preview.get_element_by_id("hero").unwrap();
        let hero_box = preview.get_box_by_id(hero).unwrap();
        assert_eq!(hero_box.image_width, 2);
        assert_eq!(hero_box.image_height, 2);
        assert!(
            hero_box.image_data.is_some(),
            "preview should adopt already-decoded image pixels without scheduling image fetch"
        );
        assert!(preview.pending_images.is_none());
    }

    #[test]
    fn cached_text_resource_reuses_process_memory_before_disk() {
        let cache_dir =
            std::env::temp_dir().join(format!("webcore-resource-cache-{}", std::process::id()));
        let source = cache_dir.join("source.css");
        std::fs::create_dir_all(&cache_dir).unwrap();
        std::fs::write(&source, "body { color: red; }").unwrap();
        let url = source.to_string_lossy().to_string();
        let cache_dir_str = cache_dir.to_string_lossy().to_string();

        let first = fetch_text_resource(&url, Some(&cache_dir_str)).unwrap();
        std::fs::write(&source, "body { color: blue; }").unwrap();
        let second = fetch_text_resource(&url, Some(&cache_dir_str)).unwrap();

        let _ = std::fs::remove_dir_all(&cache_dir);
        assert_eq!(first, "body { color: red; }");
        assert_eq!(
            second, first,
            "hot process cache should avoid immediate refetch/reparse work for the same resource"
        );
    }

    #[test]
    fn cached_byte_resource_accepts_data_image_urls() {
        let cache_dir =
            std::env::temp_dir().join(format!("webcore-data-url-cache-{}", std::process::id()));
        let cache_dir_str = cache_dir.to_string_lossy().to_string();
        let url =
            "data:image/gif;base64,R0lGODlhAQABAIAAAP///wAAACH5BAEAAAAALAAAAAABAAEAAAICRAEAOw==";

        let bytes = cached_fetch_bytes(url, &cache_dir_str).unwrap();

        let _ = std::fs::remove_dir_all(&cache_dir);
        assert!(crate::html::decode_image_bytes_ex(&bytes).is_some());
    }

    #[test]
    fn zero_byte_disk_cache_entry_is_refetched() {
        let cache_dir = std::env::temp_dir().join(format!(
            "webcore-empty-resource-cache-{}",
            std::process::id()
        ));
        let source = cache_dir.join("source.css");
        std::fs::create_dir_all(&cache_dir).unwrap();
        std::fs::write(&source, "body { color: green; }").unwrap();
        let url = source.to_string_lossy().to_string();
        let cache_dir_str = cache_dir.to_string_lossy().to_string();
        let cache_path = url_cache_path(&css_raw_cache_url(&url), &cache_dir_str);
        std::fs::write(&cache_path, "").unwrap();

        let text = fetch_text_resource(&url, Some(&cache_dir_str)).unwrap();

        let _ = std::fs::remove_dir_all(&cache_dir);
        assert_eq!(text, "body { color: green; }");
    }
}

fn error_page(url: &str, err: &str) -> String {
    format!(
        "<!doctype html><title>Load error</title><body><h2>Could not load {}</h2><pre>{}</pre></body>",
        escape_html(url),
        escape_html(err)
    )
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod cors_fetch_tests {
    use super::*;

    fn serve(response: &'static str) -> (String, std::thread::JoinHandle<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/shape.png", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            use std::io::{Read, Write};
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
            let mut request = [0; 4096];
            let read = stream.read(&mut request).unwrap();
            stream.write_all(response.as_bytes()).unwrap();
            String::from_utf8_lossy(&request[..read]).into_owned()
        });
        (url, handle)
    }

    #[test]
    fn cross_origin_compares_network_origins_only() {
        assert!(is_cross_origin("http://images.test/a.png", "http://example.test/page.html"));
        assert!(is_cross_origin("http://example.test:8080/a.png", "http://example.test/page.html"));
        assert!(!is_cross_origin("http://example.test/a.png", "http://example.test/dir/page.html"));
        assert!(is_cross_origin("http://example.test/a.png", "file:///tmp/page.html"));
        assert!(!is_cross_origin("file:///tmp/a.png", "file:///tmp/page.html"));
        assert!(!is_cross_origin("data:image/png;base64,AAAA", "http://example.test/"));
        assert_eq!(http_origin("https://example.test:8443/x").as_deref(), Some("https://example.test:8443"));
    }

    #[test]
    fn cors_fetch_sends_origin_and_requires_allow_origin() {
        let (url, server) = serve("HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nPNG!");
        let error = fetch_bytes_cors(&url, "http://example.test").unwrap_err();
        assert!(error.starts_with("CORS:"), "{error}");
        let request = server.join().unwrap().to_ascii_lowercase();
        assert!(request.contains("origin: http://example.test\r\n"), "{request}");
        assert!(request.contains("sec-fetch-mode: cors\r\n"), "{request}");

        let (url, server) = serve("HTTP/1.1 200 OK\r\nContent-Length: 4\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\nPNG!");
        assert_eq!(fetch_bytes_cors(&url, "http://example.test").unwrap(), b"PNG!");
        server.join().unwrap();

        let (url, server) = serve("HTTP/1.1 200 OK\r\nContent-Length: 4\r\nAccess-Control-Allow-Origin: http://other.test\r\nConnection: close\r\n\r\nPNG!");
        assert!(fetch_bytes_cors(&url, "http://example.test").is_err());
        server.join().unwrap();

        let (url, server) = serve("HTTP/1.1 200 OK\r\nContent-Length: 4\r\nAccess-Control-Allow-Origin: http://example.test\r\nConnection: close\r\n\r\nPNG!");
        assert_eq!(fetch_bytes_cors(&url, "http://example.test").unwrap(), b"PNG!");
        server.join().unwrap();
    }
}
