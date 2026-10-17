//! Native save requests run independently of navigation and the UI thread.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(super) const URL: &str = "about:downloads";
const MAX_ACTIVE: usize = 4;
const MAX_HISTORY: usize = 1024;

#[derive(Debug)]
enum State {
    Choosing,
    Receiving,
    Complete,
    Cancelled,
    Failed(String),
}

struct Job {
    id: u64,
    url: String,
    name: String,
    path: Option<PathBuf>,
    received: u64,
    total: Option<u64>,
    state: State,
}

struct Update {
    path: Option<PathBuf>,
    received: u64,
    total: Option<u64>,
    state: State,
}

pub(super) struct Downloads {
    jobs: Vec<Job>,
    next_id: u64,
    updates: Arc<Mutex<HashMap<u64, Update>>>,
}

impl Downloads {
    pub(super) fn new() -> Self {
        Self {
            jobs: Vec::new(),
            next_id: 0,
            updates: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub(super) fn start(
        &mut self,
        url: String,
        name: Option<String>,
        bytes: Option<Vec<u8>>,
        options: crate::PageLoadOptions,
        proxy: winit::event_loop::EventLoopProxy<()>,
    ) {
        let Some((id, name)) = self.reserve(&url, name.as_deref()) else {
            return;
        };
        let updates = self.updates.clone();
        std::thread::spawn(move || {
            let send = |path, received, total, state| {
                // Coalesce both progress and wake events while the UI is blocked.
                let wake = updates
                    .lock()
                    .map(|mut updates| {
                        updates
                            .insert(
                                id,
                                Update {
                                    path,
                                    received,
                                    total,
                                    state,
                                },
                            )
                            .is_none()
                    })
                    .unwrap_or(false);
                if wake {
                    let _ = proxy.send_event(());
                }
            };
            let Some(path) = rfd::FileDialog::new()
                .set_title("Save As")
                .set_file_name(&name)
                .save_file()
            else {
                send(None, 0, None, State::Cancelled);
                return;
            };
            let mut received = 0;
            let mut total = None;
            let mut last_update = Instant::now();
            let result = save_resource(&url, bytes, &path, &options, |count, length| {
                received = count;
                total = length;
                if count == 0 || last_update.elapsed() >= Duration::from_millis(100) {
                    send(Some(path.clone()), count, length, State::Receiving);
                    last_update = Instant::now();
                }
            });
            send(
                Some(path),
                received,
                total,
                match result {
                    Ok(()) => State::Complete,
                    Err(error) => State::Failed(error),
                },
            );
        });
    }

    fn reserve(&mut self, url: &str, hint: Option<&str>) -> Option<(u64, String)> {
        let active = self
            .jobs
            .iter()
            .filter(|job| matches!(job.state, State::Choosing | State::Receiving))
            .count();
        if self.jobs.len() >= MAX_HISTORY {
            let Some(index) = self
                .jobs
                .iter()
                .position(|job| !matches!(job.state, State::Choosing | State::Receiving))
            else {
                return None;
            };
            self.jobs.remove(index);
        }
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let name = suggested_name(url, hint);
        self.jobs.push(Job {
            id,
            url: url.to_string(),
            name: name.clone(),
            path: None,
            received: 0,
            total: None,
            state: if active >= MAX_ACTIVE {
                State::Failed("Download manager is busy (four active downloads)".into())
            } else {
                State::Choosing
            },
        });
        if active >= MAX_ACTIVE {
            None
        } else {
            Some((id, name))
        }
    }

    pub(super) fn poll(&mut self) -> bool {
        let mut changed = false;
        let pending = self
            .updates
            .lock()
            .map(|mut updates| std::mem::take(&mut *updates))
            .unwrap_or_default();
        for (id, update) in pending {
            if let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) {
                job.path = update.path;
                job.received = update.received;
                job.total = update.total;
                job.state = update.state;
                changed = true;
            }
        }
        changed
    }

    pub(super) fn html(&self) -> String {
        let mut html = String::from(
            "<!doctype html><html><head><title>Downloads</title><style>body{font-family:Arial,sans-serif;color:#222;background:#fff;margin:32px}h1{font-size:24px}table{border-collapse:collapse;width:100%;table-layout:fixed}th,td{text-align:left;padding:12px 8px;border-bottom:1px solid #ddd;overflow-wrap:anywhere}th{background:#f2f3f4}small{color:#555}progress{width:100%;height:12px}</style></head><body><h1>Downloads</h1>",
        );
        if self.jobs.is_empty() {
            html.push_str("<p>No downloads</p>");
        } else {
            html.push_str("<table><thead><tr><th>File</th><th>Status</th><th>Transferred</th></tr></thead><tbody>");
            for job in self.jobs.iter().rev() {
                let status = match &job.state {
                    State::Choosing => "Choosing destination".to_string(),
                    State::Receiving => "Downloading".to_string(),
                    State::Complete => "Complete".to_string(),
                    State::Cancelled => "Cancelled".to_string(),
                    State::Failed(error) => format!("Failed: {error}"),
                };
                html.push_str(&format!(
                    "<tr><td>{}<br><small>{}</small>",
                    escape(&job.name),
                    escape(&job.url)
                ));
                if let Some(path) = &job.path {
                    html.push_str(&format!(
                        "<br><small>{}</small>",
                        escape(&path.to_string_lossy())
                    ));
                }
                html.push_str(&format!(
                    "</td><td>{}</td><td>{} bytes",
                    escape(&status),
                    job.received
                ));
                if let Some(total) = job.total {
                    html.push_str(&format!(" / {total} bytes"));
                    if total > 0 && matches!(job.state, State::Receiving | State::Complete) {
                        html.push_str(&format!(
                            "<progress value='{}' max='{total}'></progress>",
                            job.received.min(total)
                        ));
                    }
                }
                html.push_str("</td></tr>");
            }
            html.push_str("</tbody></table>");
        }
        html.push_str("</body></html>");
        html
    }
}

fn suggested_name(url: &str, hint: Option<&str>) -> String {
    let parsed = reqwest::Url::parse(url).ok();
    let fallback = parsed
        .as_ref()
        .and_then(|url| url.path_segments())
        .and_then(|mut parts| parts.next_back())
        .unwrap_or("download");
    let name = hint
        .filter(|name| !name.trim().is_empty())
        .unwrap_or(fallback);
    let name: String = name
        .chars()
        .map(|ch| {
            if ch.is_control() || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
            {
                '_'
            } else {
                ch
            }
        })
        .take(180)
        .collect();
    let name = name.trim().trim_matches('.');
    if name.is_empty() {
        "download".into()
    } else {
        name.into()
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn save_resource(
    url: &str,
    bytes: Option<Vec<u8>>,
    path: &Path,
    options: &crate::PageLoadOptions,
    mut progress: impl FnMut(u64, Option<u64>),
) -> Result<(), String> {
    let (reader, total): (Box<dyn Read>, Option<u64>) = if let Some(bytes) = bytes {
        let total = bytes.len() as u64;
        (Box::new(std::io::Cursor::new(bytes)), Some(total))
    } else {
        let parsed = reqwest::Url::parse(url).map_err(|error| error.to_string())?;
        match parsed.scheme() {
            "file" => {
                let source = parsed
                    .to_file_path()
                    .map_err(|_| "Invalid file URL".to_string())?;
                let file = std::fs::File::open(source).map_err(|error| error.to_string())?;
                let total = file.metadata().ok().map(|metadata| metadata.len());
                (Box::new(file), total)
            }
            "http" | "https" => {
                let mut request = crate::http_client().get(url);
                if let Some(cookie) = options
                    .cookie_jar
                    .as_ref()
                    .and_then(|jar| jar.lock().ok().and_then(|jar| jar.cookie_header(url)))
                {
                    request = request.header(reqwest::header::COOKIE, cookie);
                }
                let response = request
                    .send()
                    .and_then(|response| response.error_for_status())
                    .map_err(|error| error.to_string())?;
                if let Some(jar) = options.cookie_jar.as_ref() {
                    if let Ok(mut jar) = jar.lock() {
                        jar.store_from_headers(response.url().as_str(), response.headers());
                    }
                }
                let total = response.content_length();
                (Box::new(response), total)
            }
            _ => return Err("Only HTTP, HTTPS and local files can be downloaded".into()),
        }
    };
    progress(0, total);
    write_resource(reader, path, |received| progress(received, total))
}

// Keep an existing destination intact until the complete stream is on disk.
fn write_resource(
    mut reader: impl Read,
    path: &Path,
    mut progress: impl FnMut(u64),
) -> Result<(), String> {
    static NEXT_FILE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let mut temporary;
    let mut file;
    loop {
        let id = NEXT_FILE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        temporary = parent.join(format!(
            ".webcore-download-{}-{id}.part",
            std::process::id()
        ));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(opened) => {
                file = opened;
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.to_string()),
        }
    }
    let result = (|| {
        let mut buffer = [0u8; 64 * 1024];
        let mut received = 0;
        loop {
            let count = reader.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            file.write_all(&buffer[..count])?;
            received += count as u64;
            progress(received);
        }
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result.map_err(|error: std::io::Error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_jobs_and_history_are_bounded_without_spawning() {
        let mut downloads = Downloads::new();
        for _ in 0..MAX_ACTIVE {
            assert!(
                downloads
                    .reserve("https://example.test/file", None)
                    .is_some()
            );
        }
        for _ in 0..(MAX_HISTORY * 2) {
            assert!(
                downloads
                    .reserve("https://example.test/busy", None)
                    .is_none()
            );
        }
        assert_eq!(downloads.jobs.len(), MAX_HISTORY);
        assert_eq!(
            downloads
                .jobs
                .iter()
                .filter(|job| matches!(job.state, State::Choosing))
                .count(),
            MAX_ACTIVE
        );
        downloads.jobs[0].state = State::Complete;
        assert!(
            downloads
                .reserve("https://example.test/next", None)
                .is_some()
        );
        assert_eq!(downloads.jobs.len(), MAX_HISTORY);
    }

    #[test]
    fn progress_is_coalesced_and_completion_releases_a_slot() {
        let mut downloads = Downloads::new();
        let (id, _) = downloads
            .reserve("https://example.test/file", None)
            .unwrap();
        for received in 0..10000 {
            downloads.updates.lock().unwrap().insert(
                id,
                Update {
                    path: None,
                    received,
                    total: Some(10000),
                    state: State::Receiving,
                },
            );
        }
        assert_eq!(downloads.updates.lock().unwrap().len(), 1);
        assert!(downloads.poll());
        assert_eq!(downloads.jobs[0].received, 9999);
        downloads.updates.lock().unwrap().insert(
            id,
            Update {
                path: None,
                received: 10000,
                total: Some(10000),
                state: State::Complete,
            },
        );
        assert!(downloads.poll());
        assert!(matches!(downloads.jobs[0].state, State::Complete));
        assert!(!downloads.poll());
    }

    #[test]
    fn names_cannot_escape_the_destination() {
        assert_eq!(
            suggested_name("https://example.test/file.bin?q=1", None),
            "file.bin"
        );
        assert_eq!(
            suggested_name("https://example.test/", Some("../bad\\name")),
            "_bad_name"
        );
        assert_eq!(suggested_name("about:blank", Some("...")), "download");
    }

    #[test]
    fn manager_escapes_untrusted_content() {
        let mut downloads = Downloads::new();
        downloads.jobs.push(Job {
            id: 0,
            url: "<script>".into(),
            name: "<name>".into(),
            path: None,
            received: 12,
            total: Some(100),
            state: State::Failed("<failure>".into()),
        });
        let html = downloads.html();
        assert!(!html.contains("<script>"));
        assert!(html.contains("&lt;failure&gt;"));
        assert!(html.contains("12 bytes / 100 bytes"));
    }

    #[test]
    fn failed_stream_preserves_destination() {
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("broken stream"))
            }
        }
        let path =
            std::env::temp_dir().join(format!("webcore-download-test-{}", std::process::id()));
        std::fs::write(&path, b"original").unwrap();
        assert!(write_resource(Broken, &path, |_| {}).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"original");
        let mut count = 0;
        write_resource(std::io::Cursor::new(b"replacement"), &path, |bytes| {
            count = bytes
        })
        .unwrap();
        assert_eq!(count, 11);
        assert_eq!(std::fs::read(&path).unwrap(), b"replacement");
        std::fs::remove_file(path).unwrap();
    }
}
