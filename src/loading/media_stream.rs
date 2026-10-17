//! Network delivery and decoder cursors have independent lifetimes. A spool
//! bounds RAM usage while allowing progressive reads, seeks, and loop replay.

use crate::video::playback::Control;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, atomic::{AtomicU64, Ordering}};
use std::time::Duration;

const TRANSFER_CHUNK: usize = 64 * 1024;
const READER_POLL: Duration = Duration::from_millis(50);
const MAX_CONSECUTIVE_TIMEOUTS: usize = 3;
const MAX_ORIGIN_DOWNLOADS: usize = 4;
static NEXT_SPOOL: AtomicU64 = AtomicU64::new(0);
static DOWNLOADS: std::sync::LazyLock<(Mutex<std::collections::HashMap<String, usize>>, Condvar)> =
    std::sync::LazyLock::new(|| (Mutex::new(std::collections::HashMap::new()), Condvar::new()));

struct DownloadPermit(String);

impl DownloadPermit {
    fn acquire(url: &str, control: &Control) -> io::Result<Self> {
        let origin = reqwest::Url::parse(url).map_err(io::Error::other)?.origin().ascii_serialization();
        let (downloads, changed) = &*DOWNLOADS;
        let mut downloads = downloads.lock().unwrap_or_else(|error| error.into_inner());
        loop {
            if control.cancelled() { return Err(io::ErrorKind::Interrupted.into()); }
            let count = downloads.entry(origin.clone()).or_default();
            if *count < MAX_ORIGIN_DOWNLOADS {
                *count += 1;
                return Ok(Self(origin));
            }
            downloads = changed.wait_timeout(downloads, READER_POLL)
                .unwrap_or_else(|error| error.into_inner()).0;
        }
    }
}

impl Drop for DownloadPermit {
    fn drop(&mut self) {
        let (downloads, changed) = &*DOWNLOADS;
        let mut downloads = downloads.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(count) = downloads.get_mut(&self.0) {
            *count -= 1;
            if *count == 0 { downloads.remove(&self.0); }
        }
        changed.notify_all();
    }
}

struct State {
    path: PathBuf,
    available: u64,
    finished: bool,
    error: Option<(io::ErrorKind, String)>,
    temporary: bool,
}

pub(crate) struct MediaStream {
    state: Mutex<State>,
    changed: Condvar,
    control: Arc<Control>,
}

impl Drop for MediaStream {
    fn drop(&mut self) {
        if let Ok(state) = self.state.get_mut() {
            if state.temporary {
                let _ = std::fs::remove_file(&state.path);
            }
        }
    }
}

impl MediaStream {
    pub(crate) fn start(url: String, cache_dir: Option<&str>, control: Arc<Control>) -> io::Result<Arc<Self>> {
        let destination = cache_dir.filter(|_| !super::should_bypass_snapshot_cache(&url))
            .map(|dir| super::url_cache_path(&url, dir));
        if let Some(path) = &destination {
            if let Ok(file) = File::open(path) {
                let available = file.metadata()?.len();
                if available > 0 {
                    return Ok(Arc::new(Self {
                        state: Mutex::new(State { path: path.clone(), available, finished: true,
                            error: None, temporary: false }),
                        changed: Condvar::new(), control,
                    }));
                }
            }
        }
        let directory = destination.as_ref().and_then(|path| path.parent())
            .map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        std::fs::create_dir_all(&directory)?;
        let (path, file) = loop {
            let id = NEXT_SPOOL.fetch_add(1, Ordering::Relaxed);
            let path = directory.join(format!(".webcore-media-{}-{id}.part", std::process::id()));
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => break (path, file),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        };
        let stream = Arc::new(Self {
            state: Mutex::new(State { path, available: 0, finished: false, error: None, temporary: true }),
            changed: Condvar::new(), control,
        });
        let worker = stream.clone();
        std::thread::Builder::new().name("webcore-media-fetch".into()).spawn(move || {
            let result = worker.download(&url, file, destination);
            let mut state = worker.state.lock().unwrap_or_else(|error| error.into_inner());
            if let Err(error) = result {
                // Exhausted transport retries are terminal, not another timed
                // read for the decoder's cancellation-aware retry loop.
                let kind = if is_timeout(&error) { io::ErrorKind::Other } else { error.kind() };
                state.error = Some((kind, format!("{error:?}")));
            }
            state.finished = true;
            worker.changed.notify_all();
        })?;
        Ok(stream)
    }

    pub(crate) fn reader(self: &Arc<Self>) -> io::Result<Box<dyn Read + Send>> {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        // Open independently: File::try_clone shares its seek position on Unix.
        let file = File::open(&state.path)?;
        Ok(Box::new(MediaReader { stream: self.clone(), file, position: 0,
            generation: self.control.generation() }))
    }

    fn download(&self, url: &str, mut file: File, destination: Option<PathBuf>) -> io::Result<()> {
        let _permit = DownloadPermit::acquire(url, &self.control)?;
        let mut response = {
            let mut attempts = 0;
            loop {
                if self.control.cancelled() { return Err(io::ErrorKind::Interrupted.into()); }
                let result = {
                    let _span = crate::profile::span(crate::profile::Phase::MediaOpen);
                    crate::http_client().get(url).send()
                };
                match result {
                    Err(error) if (error.is_timeout() || error.is_connect()) && attempts < MAX_CONSECUTIVE_TIMEOUTS => {
                        attempts += 1;
                        std::thread::sleep(READER_POLL);
                    }
                    result => break result.and_then(reqwest::blocking::Response::error_for_status)
                        .map_err(io::Error::other)?,
                }
            }
        };
        let mut bytes = [0; TRANSFER_CHUNK];
        let mut timeouts = 0;
        loop {
            if self.control.cancelled() { return Err(io::ErrorKind::Interrupted.into()); }
            let result = {
                let _span = crate::profile::span(crate::profile::Phase::MediaRead);
                response.read(&mut bytes)
            };
            let count = match result {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) if is_timeout(&error) && timeouts < MAX_CONSECUTIVE_TIMEOUTS => {
                    timeouts += 1;
                    continue;
                }
                result => result?,
            };
            if count == 0 { break; }
            timeouts = 0;
            file.write_all(&bytes[..count])?;
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.available += count as u64;
            self.changed.notify_all();
        }
        drop(file);
        if let Some(destination) = destination {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            // Only complete responses become cache entries; partial/error bodies
            // remain private spools and are removed with the final reader.
            if std::fs::rename(&state.path, &destination).is_ok() {
                state.path = destination;
                state.temporary = false;
            }
        }
        Ok(())
    }
}

fn is_timeout(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::TimedOut
        || error.get_ref().and_then(|source| source.downcast_ref::<reqwest::Error>())
            .is_some_and(reqwest::Error::is_timeout)
}

struct MediaReader {
    stream: Arc<MediaStream>,
    file: File,
    position: u64,
    generation: u64,
}

impl Read for MediaReader {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if bytes.is_empty() { return Ok(0); }
        let mut state = self.stream.state.lock().unwrap_or_else(|error| error.into_inner());
        loop {
            if self.stream.control.cancelled() || self.stream.control.generation() != self.generation {
                return Err(io::ErrorKind::Interrupted.into());
            }
            if state.available > self.position {
                let count = (state.available - self.position).min(bytes.len() as u64) as usize;
                drop(state);
                let count = self.file.read(&mut bytes[..count])?;
                self.position += count as u64;
                return Ok(count);
            }
            if state.finished {
                return match &state.error {
                    Some((kind, message)) => Err(io::Error::new(*kind, message.clone())),
                    None => Ok(0),
                };
            }
            state = self.stream.changed.wait_timeout(state, READER_POLL)
                .unwrap_or_else(|error| error.into_inner()).0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_stream_origin_admission_is_bounded_and_cancellable() {
        let (playback, _pcm) = crate::video::playback::Playback::new(0.0);
        let url = "https://media-stream-permits.test/video";
        let permits: Vec<_> = (0..MAX_ORIGIN_DOWNLOADS)
            .map(|_| DownloadPermit::acquire(url, &playback.control).unwrap()).collect();
        let (waiting, _pcm) = crate::video::playback::Playback::new(0.0);
        let control = waiting.control.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            tx.send(DownloadPermit::acquire(url, &control).err().map(|error| error.kind())).unwrap();
        });
        assert!(rx.recv_timeout(READER_POLL).is_err(), "origin limit must prevent another active request");
        let other = DownloadPermit::acquire("https://other-media-stream-permits.test/video", &playback.control).unwrap();
        drop(waiting);
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), Some(io::ErrorKind::Interrupted));
        worker.join().unwrap();
        drop(permits);
        drop(other);
        drop(DownloadPermit::acquire(url, &playback.control).unwrap());
        assert!(!DOWNLOADS.0.lock().unwrap().contains_key("https://media-stream-permits.test"));
    }

    #[test]
    fn media_stream_downloads_independently_and_replays_without_refetching() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (continue_tx, continue_rx) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut byte = [0];
            while !request.ends_with(b"\r\n\r\n") {
                socket.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nabc").unwrap();
            continue_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            socket.write_all(b"def").unwrap();
        });
        let (playback, _pcm) = crate::video::playback::Playback::new(0.0);
        let stream = MediaStream::start(format!("http://{address}/clip.webm"), None, playback.control.clone()).unwrap();
        let path = stream.state.lock().unwrap().path.clone();
        let mut reader = stream.reader().unwrap();
        let mut first = [0; 3];
        reader.read_exact(&mut first).unwrap();
        assert_eq!(&first, b"abc", "first bytes must be readable before EOF");
        assert!(!stream.state.lock().unwrap().finished);
        continue_tx.send(()).unwrap();
        // Do not consume the reader: downloading must finish anyway.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !stream.state.lock().unwrap().finished {
            assert!(std::time::Instant::now() < deadline, "decoder pause blocked the fetch worker");
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut remaining = Vec::new();
        reader.read_to_end(&mut remaining).unwrap();
        assert_eq!(remaining, b"def");
        let mut replay = Vec::new();
        stream.reader().unwrap().read_to_end(&mut replay).unwrap();
        assert_eq!(replay, b"abcdef");
        server.join().unwrap();
        drop(reader);
        while Arc::strong_count(&stream) > 1 {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(stream);
        assert!(!path.exists(), "only this source's temporary spool must be removed");
    }

    #[test]
    fn media_stream_preserves_buffered_prefix_before_terminal_failure() {
        let (playback, _pcm) = crate::video::playback::Playback::new(0.0);
        let path = std::env::temp_dir().join(format!("webcore-media-failure-{}-{}",
            std::process::id(), NEXT_SPOOL.fetch_add(1, Ordering::Relaxed)));
        let mut file = OpenOptions::new().create_new(true).write(true).open(&path).unwrap();
        file.write_all(b"abc").unwrap();
        drop(file);
        let stream = Arc::new(MediaStream {
            state: Mutex::new(State { path, available: 3, finished: true,
                error: Some((io::ErrorKind::Other, "truncated response".into())), temporary: true }),
            changed: Condvar::new(), control: playback.control.clone(),
        });
        let mut reader = stream.reader().unwrap();
        let mut bytes = [0; 8];
        assert_eq!(reader.read(&mut bytes).unwrap(), 3);
        assert_eq!(&bytes[..3], b"abc");
        assert_eq!(reader.read(&mut bytes).unwrap_err().to_string(), "truncated response");
    }

    #[test]
    fn media_stream_cached_source_retains_independent_cursors() {
        let directory = std::env::temp_dir().join(format!("webcore-media-cache-{}-{}",
            std::process::id(), NEXT_SPOOL.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir(&directory).unwrap();
        let url = "https://media-stream-cache.test/clip.webm";
        let path = super::super::url_cache_path(url, directory.to_str().unwrap());
        std::fs::write(&path, b"cached video").unwrap();
        let (playback, _pcm) = crate::video::playback::Playback::new(0.0);
        let stream = MediaStream::start(url.into(), directory.to_str(), playback.control.clone()).unwrap();
        let mut first = stream.reader().unwrap();
        let mut second = stream.reader().unwrap();
        let mut prefix = [0; 6];
        first.read_exact(&mut prefix).unwrap();
        assert_eq!(&prefix, b"cached");
        let mut replay = Vec::new();
        second.read_to_end(&mut replay).unwrap();
        assert_eq!(replay, b"cached video");
        let mut tail = Vec::new();
        first.read_to_end(&mut tail).unwrap();
        assert_eq!(tail, b" video");
        drop(first);
        drop(second);
        drop(stream);
        assert!(path.exists(), "dropping a source must not delete its completed cache entry");
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn media_stream_seek_and_navigation_interrupt_waiting_reader() {
        let (mut playback, _pcm) = crate::video::playback::Playback::new(0.0);
        let path = std::env::temp_dir().join(format!("webcore-media-wait-{}-{}",
            std::process::id(), NEXT_SPOOL.fetch_add(1, Ordering::Relaxed)));
        drop(OpenOptions::new().create_new(true).write(true).open(&path).unwrap());
        let stream = Arc::new(MediaStream {
            state: Mutex::new(State { path, available: 0, finished: false, error: None, temporary: true }),
            changed: Condvar::new(), control: playback.control.clone(),
        });
        let mut reader = stream.reader().unwrap();
        let worker = std::thread::spawn(move || reader.read(&mut [0; 1]).unwrap_err().kind());
        playback.update(2.0, false, true, 1.0, false, 1.0, 1);
        assert_eq!(worker.join().unwrap(), io::ErrorKind::Interrupted);
        let mut reader = stream.reader().unwrap();
        let worker = std::thread::spawn(move || reader.read(&mut [0; 1]).unwrap_err().kind());
        drop(playback);
        assert_eq!(worker.join().unwrap(), io::ErrorKind::Interrupted);
    }
}
