//! Opt-in developer-tools request capture. Inactive fetches only read an atomic.
use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock, atomic::{AtomicU64, Ordering}};
use std::time::Instant;

const CAPACITY: usize = 4096;
static ACTIVE: AtomicU64 = AtomicU64::new(0);
static NEXT: AtomicU64 = AtomicU64::new(1);
static STATE: OnceLock<Mutex<Option<Session>>> = OnceLock::new();

#[derive(Clone, Debug)]
pub(crate) struct Entry {
    pub id: u64,
    pub url: String,
    pub final_url: String,
    pub kind: &'static str,
    pub source: &'static str,
    pub status: Option<u16>,
    pub mime: String,
    pub bytes: usize,
    pub start_ms: f64,
    pub headers_ms: Option<f64>,
    pub end_ms: Option<f64>,
    pub error: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct Snapshot {
    pub entries: Vec<Entry>,
    pub elapsed_ms: f64,
    pub dropped: u64,
}

struct Session {
    token: u64,
    started: Instant,
    next_id: u64,
    entries: VecDeque<Entry>,
    dropped: u64,
}

fn state() -> &'static Mutex<Option<Session>> { STATE.get_or_init(|| Mutex::new(None)) }

fn captured_text(text: &str, limit: usize) -> String {
    let mut end = text.len().min(limit);
    while !text.is_char_boundary(end) { end -= 1; }
    text[..end].to_owned()
}

pub(crate) fn start() -> Option<u64> {
    let mut state = state().lock().unwrap_or_else(|p| p.into_inner());
    if state.is_some() { return None; }
    let token = NEXT.fetch_add(1, Ordering::Relaxed);
    *state = Some(Session { token, started: Instant::now(), next_id: 1,
        entries: VecDeque::new(), dropped: 0 });
    ACTIVE.store(token, Ordering::Release);
    Some(token)
}

fn capture(session: &Session) -> Snapshot {
    Snapshot { entries: session.entries.iter().cloned().collect(),
        elapsed_ms: session.started.elapsed().as_secs_f64() * 1000.0, dropped: session.dropped }
}

pub(crate) fn snapshot(token: u64) -> Option<Snapshot> {
    let state = state().lock().unwrap_or_else(|p| p.into_inner());
    state.as_ref().filter(|session| session.token == token).map(capture)
}

pub(crate) fn stop(token: u64) -> Option<Snapshot> {
    let mut state = state().lock().unwrap_or_else(|p| p.into_inner());
    if state.as_ref()?.token != token { return None; }
    ACTIVE.store(0, Ordering::Release);
    state.take().map(|session| capture(&session))
}

pub(crate) struct Request { identity: Option<(u64, u64)> }

impl Request {
    pub(crate) fn new(kind: &'static str, url: &str, source: &'static str) -> Self {
        let token = ACTIVE.load(Ordering::Acquire);
        if token == 0 { return Self { identity: None }; }
        let mut state = state().lock().unwrap_or_else(|p| p.into_inner());
        let Some(session) = state.as_mut().filter(|s| s.token == token) else { return Self { identity: None }; };
        let id = session.next_id;
        session.next_id += 1;
        if session.entries.len() == CAPACITY {
            session.entries.pop_front();
            session.dropped += 1;
        }
        session.entries.push_back(Entry { id, url: captured_text(url, 4096), final_url: String::new(), kind, source,
            status: None, mime: String::new(), bytes: 0,
            start_ms: session.started.elapsed().as_secs_f64() * 1000.0,
            headers_ms: None, end_ms: None, error: None });
        Self { identity: Some((token, id)) }
    }

    pub(crate) fn active(&self) -> bool { self.identity.is_some() }

    fn update(&self, update: impl FnOnce(&mut Entry, f64)) {
        let Some((token, id)) = self.identity else { return; };
        if ACTIVE.load(Ordering::Acquire) != token { return; }
        let mut state = state().lock().unwrap_or_else(|p| p.into_inner());
        let Some(session) = state.as_mut().filter(|s| s.token == token) else { return; };
        let now = session.started.elapsed().as_secs_f64() * 1000.0;
        if let Some(entry) = session.entries.iter_mut().rev().find(|entry| entry.id == id) { update(entry, now); }
    }

    pub(crate) fn response(&self, response: &reqwest::blocking::Response) {
        self.update(|entry, now| {
            entry.status = Some(response.status().as_u16());
            entry.final_url = captured_text(response.url().as_str(), 4096);
            entry.mime = captured_text(response.headers().get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()).unwrap_or(""), 512);
            entry.headers_ms = Some(now);
        });
    }

    pub(crate) fn finish(&mut self, bytes: usize, error: Option<&str>) {
        self.update(|entry, now| {
            entry.bytes = bytes;
            entry.end_ms = Some(now);
            entry.error = error.map(|error| captured_text(error, 2048));
        });
        self.identity = None;
    }
}

impl Drop for Request {
    fn drop(&mut self) { self.finish(0, Some("Request interrupted")); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "process-global request capture: run alone"]
    fn network_log_is_opt_in_bounded_ordered_and_session_isolated() {
        assert_eq!(ACTIVE.load(Ordering::Acquire), 0);
        assert!(!Request::new("image", "https://example.test/inactive", "network").active());
        let token = start().unwrap();
        assert!(start().is_none());
        let mut pending = Request::new("document", "https://example.test/", "network");
        let mut failed = Request::new("stylesheet", "https://example.test/missing.css", "network");
        failed.finish(0, Some("HTTP 404"));
        let snap = snapshot(token).unwrap();
        assert_eq!(snap.entries.len(), 2);
        assert!(snap.entries[0].end_ms.is_none());
        assert_eq!(snap.entries[1].error.as_deref(), Some("HTTP 404"));
        assert!(snap.entries[0].start_ms <= snap.entries[1].start_ms);
        assert!(stop(token + 1).is_none());
        pending.finish(123, None);
        for i in 0..CAPACITY {
            Request::new("image", &format!("memory:{i}"), "cache").finish(i, None);
        }
        let snap = stop(token).unwrap();
        assert_eq!(snap.entries.len(), CAPACITY);
        assert_eq!(snap.dropped, 2);
        assert_eq!(snap.entries.first().unwrap().url, "memory:0");
        assert_eq!(ACTIVE.load(Ordering::Acquire), 0);
        let mut old = Request { identity: Some((token, 1)) };
        let next = start().unwrap();
        old.finish(999, None);
        assert!(stop(next).unwrap().entries.is_empty());
    }

    #[test]
    #[ignore = "process-global request capture and loopback server: run alone"]
    fn network_log_captures_real_fetch_status_mime_size_and_failure_without_profiling() {
        use std::io::{Read, Write};
        assert!(!crate::profile::is_enabled());
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for status in ["200 OK", "404 Not Found"] {
                let (mut stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
                let mut request = Vec::new();
                let mut buffer = [0; 1024];
                while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                    let count = stream.read(&mut buffer).unwrap();
                    assert!(count > 0);
                    request.extend_from_slice(&buffer[..count]);
                }
                write!(stream, "HTTP/1.1 {status}\r\nContent-Type: image/png\r\nContent-Length: 4\r\nConnection: close\r\n\r\ntest").unwrap();
            }
        });
        let token = start().unwrap();
        assert_eq!(crate::loading::fetch_bytes(&format!("{url}/ok.png")).unwrap(), b"test");
        assert!(crate::loading::fetch_bytes(&format!("{url}/missing.png")).is_err());
        server.join().unwrap();
        let snapshot = stop(token).unwrap();
        assert_eq!(snapshot.entries.len(), 2);
        assert_eq!(snapshot.entries[0].status, Some(200));
        assert_eq!(snapshot.entries[0].mime, "image/png");
        assert_eq!(snapshot.entries[0].bytes, 4);
        assert!(snapshot.entries[0].headers_ms.unwrap() >= snapshot.entries[0].start_ms);
        assert!(snapshot.entries[0].end_ms.unwrap() >= snapshot.entries[0].headers_ms.unwrap());
        assert_eq!(snapshot.entries[1].status, Some(404));
        assert!(snapshot.entries[1].error.as_ref().unwrap().contains("404"));
        assert!(!crate::profile::is_enabled());
    }
}
