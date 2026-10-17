//! Persistent visited history, independent of tab session-history traversal.

use std::path::PathBuf;
use std::collections::HashMap;
use std::sync::{Arc, RwLock, mpsc};
use std::sync::atomic::{AtomicU64, Ordering};
use base64::Engine as _;
use super::BrowserIcon;

const MAX_ENTRIES: usize = 2048;
const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_SUGGESTIONS: usize = 8;
const HISTORY_ICON_SIZE: u32 = 32;
const MAX_ENCODED_ICON_BYTES: usize = 16384;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Entry {
    pub url: String,
    pub title: String,
    pub favicon: Option<BrowserIcon>,
    visited: u64,
    visits: u64,
}

enum Command { Visit(Entry), Icon(String, BrowserIcon), Flush(mpsc::Sender<()>) }
struct Shared {
    entries: RwLock<HistorySnapshot>,
    revision: AtomicU64,
}

#[derive(Default)]
struct HistorySnapshot {
    entries: Vec<Entry>,
    icons_by_url: HashMap<String, BrowserIcon>,
}

impl HistorySnapshot {
    fn new(entries: Vec<Entry>) -> Self {
        let mut snapshot = Self { entries, ..Default::default() };
        for entry in &snapshot.entries {
            let Some(icon) = &entry.favicon else { continue; };
            snapshot.icons_by_url.insert(entry.url.clone(), icon.clone());
        }
        snapshot
    }
}

#[derive(Clone)]
pub(super) struct History {
    shared: Arc<Shared>,
    sender: mpsc::Sender<Command>,
}

pub(super) fn default_path() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Application Support"));
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let base = std::env::var_os("XDG_STATE_HOME").map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")));
    base.map(|base| base.join("Webcore/history.json"))
}

fn safe_url(source: &str) -> Option<String> {
    if source.len() > 4096 { return None; }
    let mut url = reqwest::Url::parse(source).ok()?;
    if !matches!(url.scheme(), "http" | "https" | "file") { return None; }
    let _ = url.set_username("");
    let _ = url.set_password(None);
    Some(url.into())
}

fn upsert(entries: &mut Vec<Entry>, mut entry: Entry) {
    if let Some(index) = entries.iter().position(|old| old.url == entry.url) {
        let old = entries.remove(index);
        entry.visits = old.visits.saturating_add(entry.visits);
        entry.visited = entry.visited.max(old.visited);
        if entry.title.is_empty() { entry.title = old.title; }
        if entry.favicon.is_none() { entry.favicon = old.favicon; }
    }
    entries.push(entry);
    entries.sort_by(|a,b| b.visited.cmp(&a.visited).then_with(|| a.url.cmp(&b.url)));
    entries.truncate(MAX_ENTRIES);
}

fn read(path: &std::path::Path) -> Vec<Entry> {
    if std::fs::metadata(path).map_or(true, |info| info.len() > MAX_FILE_BYTES) { return Vec::new(); }
    let Ok(bytes) = std::fs::read(path) else { return Vec::new(); };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else { return Vec::new(); };
    let mut entries = Vec::new();
    for item in value.get("entries").and_then(|entries| entries.as_array()).into_iter().flatten().take(MAX_ENTRIES) {
        let Some(url) = item.get("url").and_then(|value| value.as_str()).and_then(safe_url) else { continue; };
        let title = item.get("title").and_then(|value| value.as_str()).unwrap_or("").chars().take(512).collect();
        let favicon = item["favicon"].as_str().filter(|encoded| encoded.len() <= MAX_ENCODED_ICON_BYTES)
            .and_then(|encoded| base64::engine::general_purpose::STANDARD.decode(encoded).ok())
            .filter(|bytes| image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Png)
                .into_dimensions().is_ok_and(|(width, height)| width <= HISTORY_ICON_SIZE && height <= HISTORY_ICON_SIZE))
            .and_then(|bytes| tiny_skia::Pixmap::decode_png(&bytes).ok())
            .filter(|pixmap| pixmap.width() <= HISTORY_ICON_SIZE && pixmap.height() <= HISTORY_ICON_SIZE)
            .and_then(|pixmap| BrowserIcon::from_premultiplied(Arc::new(pixmap.data().to_vec()), pixmap.width(), pixmap.height()).ok());
        upsert(&mut entries, Entry { url, title, favicon, visited:item["visited"].as_u64().unwrap_or(0), visits:item["visits"].as_u64().unwrap_or(1) });
    }
    entries
}

fn save(path: &std::path::Path, entries: &[Entry]) -> std::io::Result<()> {
    if let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) { std::fs::create_dir_all(parent)?; }
    let mut value = serde_json::json!({"version":2,"entries":entries.iter().map(|entry|
        serde_json::json!({"url":entry.url,"title":entry.title,"visited":entry.visited,"visits":entry.visits,
            "favicon":entry.favicon.as_ref().and_then(|icon| tiny_skia::PixmapRef::from_bytes(icon.paint_pixels(), icon.width(), icon.height())
                .and_then(|pixels| pixels.encode_png().ok())).map(|bytes| base64::engine::general_purpose::STANDARD.encode(bytes))})).collect::<Vec<_>>()});
    let bytes = loop {
        let bytes = serde_json::to_vec(&value)?;
        if bytes.len() as u64 <= MAX_FILE_BYTES { break bytes; }
        let entries = value["entries"].as_array_mut().unwrap();
        // Preserve navigation history before optional decoration when space is tight.
        if let Some(entry) = entries.iter_mut().rev().find(|entry| !entry["favicon"].is_null()) {
            entry["favicon"] = serde_json::Value::Null;
        } else { entries.pop(); }
    };
    let temporary = path.with_extension(format!("{}.tmp",std::process::id()));
    let mut file = std::fs::File::create(&temporary)?;
    use std::io::Write;
    file.write_all(&bytes)?;
    file.sync_all()?;
    std::fs::rename(temporary,path)
}

impl History {
    pub(super) fn new(path: Option<PathBuf>, wake: impl Fn() + Send + 'static) -> Self {
        let shared = Arc::new(Shared { entries:RwLock::new(HistorySnapshot::default()), revision:AtomicU64::new(0) });
        let (sender,receiver) = mpsc::channel();
        let worker = shared.clone();
        std::thread::Builder::new().name("webcore-history".into()).spawn(move || {
            let mut entries = path.as_deref().map(read).unwrap_or_default();
            *worker.entries.write().unwrap() = HistorySnapshot::new(entries.clone());
            worker.revision.fetch_add(1,Ordering::Release);
            wake();
            while let Ok(command) = receiver.recv() {
                let mut flushes = Vec::new();
                let mut changed = false;
                for command in std::iter::once(command).chain(receiver.try_iter()) {
                    match command {
                        Command::Visit(entry) => { upsert(&mut entries, entry); changed = true; }
                        Command::Icon(url, icon) => {
                            if let Some(entry) = entries.iter_mut().find(|entry| entry.url == url)
                                && entry.favicon.as_ref() != Some(&icon) {
                                entry.favicon = Some(icon);
                                changed = true;
                            }
                        }
                        Command::Flush(sender) => flushes.push(sender),
                    }
                }
                if changed {
                    *worker.entries.write().unwrap() = HistorySnapshot::new(entries.clone());
                    worker.revision.fetch_add(1,Ordering::Release);
                    wake();
                }
                if (changed || !flushes.is_empty()) && let Some(path) = &path {
                    if let Err(error) = save(path,&entries) { eprintln!("[browser] History save failed: {error}"); }
                }
                for sender in flushes { let _ = sender.send(()); }
            }
        }).expect("history worker");
        Self { shared,sender }
    }

    pub(super) fn visit(&self,url: &str,title: &str) {
        let Some(url) = safe_url(url) else { return; };
        let visited = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis().min(u64::MAX as u128) as u64;
        let title = title.chars().take(512).collect();
        let _ = self.sender.send(Command::Visit(Entry {url,title,favicon:None,visited,visits:1}));
    }

    pub(super) fn set_icon(&self, url: &str, icon: &BrowserIcon) {
        let Some(url) = safe_url(url) else { return; };
        // Persist only a small thumbnail, never the original multi-megapixel icon.
        let Some(mut pixels) = tiny_skia::Pixmap::new(HISTORY_ICON_SIZE, HISTORY_ICON_SIZE) else { return; };
        if let Some(source) = tiny_skia::PixmapRef::from_bytes(icon.paint_pixels(), icon.width(), icon.height()) {
            let size = HISTORY_ICON_SIZE as f32;
            let scale = (size / icon.width() as f32).min(size / icon.height() as f32);
            let transform = tiny_skia::Transform::from_row(scale, 0.0, 0.0, scale,
                (size - icon.width() as f32 * scale) / 2.0,
                (size - icon.height() as f32 * scale) / 2.0);
            pixels.draw_pixmap(0, 0, source, &tiny_skia::PixmapPaint::default(), transform, None);
            if let Ok(icon) = BrowserIcon::from_premultiplied(Arc::new(pixels.take()), HISTORY_ICON_SIZE, HISTORY_ICON_SIZE) {
                let _ = self.sender.send(Command::Icon(url, icon));
            }
        }
    }

    pub(super) fn revision(&self) -> u64 { self.shared.revision.load(Ordering::Acquire) }

    pub(super) fn icon(&self, source: &str) -> Option<BrowserIcon> {
        let snapshot = self.shared.entries.try_read().ok()?;
        snapshot.icons_by_url.get(source).cloned()
    }

    pub(super) fn suggestions(&self,query: &str) -> Vec<Entry> {
        let Ok(snapshot) = self.shared.entries.try_read() else { return Vec::new(); };
        let entries = &snapshot.entries;
        let query = query.trim().to_lowercase();
        let terms: Vec<_> = query.split_whitespace().collect();
        let mut matches: Vec<_> = entries.iter().filter_map(|entry| {
            let url = entry.url.to_lowercase();
            let title = entry.title.to_lowercase();
            if !terms.iter().all(|term| url.contains(term) || title.contains(term)) { return None; }
            let address = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")).unwrap_or(&url);
            let prefix = !query.is_empty() && (url.starts_with(&query) || address.starts_with(&query));
            Some((prefix,entry))
        }).collect();
        matches.sort_by(|(pa,a),(pb,b)| pb.cmp(pa).then_with(|| b.visits.cmp(&a.visits))
            .then_with(|| b.visited.cmp(&a.visited)).then_with(|| a.url.cmp(&b.url)));
        matches.into_iter().take(MAX_SUGGESTIONS).map(|(_,entry)| entry.clone()).collect()
    }

    // Waiting is confined to native-window shutdown, never typing/navigation.
    pub(super) fn flush_on_exit(&self) {
        let (sender,receiver) = mpsc::channel();
        if self.sender.send(Command::Flush(sender)).is_ok() { let _ = receiver.recv_timeout(std::time::Duration::from_secs(2)); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn suggestions_rank_frequency_before_recency_without_counting_icon_updates() {
        let history = History::new(None, || {});
        for _ in 0..3 { history.visit("https://frequent.test/", "Frequent"); }
        history.visit("https://recent.test/", "Recent");
        let icon = BrowserIcon::from_rgba(Arc::new(vec![255, 0, 0, 255]), 1, 1).unwrap();
        history.set_icon("https://frequent.test/", &icon);
        history.flush_on_exit();
        let entries = history.suggestions("");
        assert_eq!(entries[0].url, "https://frequent.test/");
        assert_eq!(entries[0].visits, 3);
        assert!(entries[0].favicon.is_some());
        assert_eq!(history.suggestions("recent")[0].url, "https://recent.test/");
    }

    #[test]
    fn history_roundtrip_matches_titles_deduplicates_and_strips_credentials() {
        let path = std::env::temp_dir().join(format!("webcore-history-{}.json",rand::random::<u64>()));
        let history = History::new(Some(path.clone()), || {});
        history.visit("https://user:secret@example.test/article","Sample title");
        history.visit("https://example.test/article","Updated title");
        let icon = BrowserIcon::from_rgba(Arc::new(vec![255, 0, 0, 255]), 1, 1).unwrap();
        history.set_icon("https://example.test/article", &icon);
        history.visit("about:settings","Settings");
        history.flush_on_exit();
        let stored = read(&path);
        assert_eq!(stored.len(),1);
        assert_eq!(stored[0].url,"https://example.test/article");
        assert_eq!(stored[0].visits,2);
        assert_eq!(stored[0].favicon.as_ref().map(|icon| (icon.width(), icon.height())), Some((32,32)));
        let reloaded = History::new(Some(path.clone()), || {});
        reloaded.flush_on_exit();
        assert!(reloaded.icon("https://example.test/article").is_some());
        assert!(reloaded.icon("https://example.test/another-page").is_none());
        assert!(reloaded.icon("http://example.test/article").is_none());
        assert!(reloaded.icon("https://example.test:8443/article").is_none());
        assert!(reloaded.icon("https://other.test/article").is_none());
        assert_eq!(reloaded.suggestions("updated")[0].title,"Updated title");
        assert!(reloaded.suggestions("other").is_empty());
        assert_eq!(reloaded.suggestions("example.test").len(),1);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn localhost_pages_keep_independent_favicons() {
        let history = History::new(None, || {});
        let cbs = "http://localhost/websites/cbs.html";
        let other = "http://localhost/websites/other.html";
        history.visit(cbs, "CBS");
        history.visit(other, "Other");
        let red = BrowserIcon::from_rgba(Arc::new(vec![255, 0, 0, 255]), 1, 1).unwrap();
        let blue = BrowserIcon::from_rgba(Arc::new(vec![0, 0, 255, 255]), 1, 1).unwrap();
        history.set_icon(cbs, &red);
        history.flush_on_exit();
        let cbs_icon = history.icon(cbs).unwrap();
        assert!(history.icon(other).is_none());
        assert!(history.icon("http://localhost/").is_none());
        history.set_icon(other, &blue);
        history.flush_on_exit();
        assert_eq!(history.icon(cbs), Some(cbs_icon.clone()));
        assert_ne!(history.icon(other), Some(cbs_icon));
        assert!(history.icon("http://localhost/websites/unvisited.html").is_none());
    }
}
