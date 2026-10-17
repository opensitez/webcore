//! Reuse only available navigation workers; never queue behind a running job.
//!
//! A navigation can block on I/O or presentation indefinitely. Fixed-capacity
//! resource pools are therefore unsuitable here. Busy workers are not retained
//! in the ready list, and only a bounded number of completed workers stay idle.

use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, LazyLock, Mutex, Weak};

type Job = Box<dyn FnOnce() + Send + 'static>;
const MAX_IDLE_PER_ROLE: usize = 2;

static PARSERS: LazyLock<Arc<ReadyWorkers>> =
    LazyLock::new(|| ReadyWorkers::new("webcore-html-parser", MAX_IDLE_PER_ROLE));
static FETCHERS: LazyLock<Arc<ReadyWorkers>> =
    LazyLock::new(|| ReadyWorkers::new("webcore-html-fetch", MAX_IDLE_PER_ROLE));

pub(super) fn spawn_parser(job: impl FnOnce() + Send + 'static) {
    PARSERS.dispatch(job);
}

pub(super) fn spawn_fetch(job: impl FnOnce() + Send + 'static) {
    FETCHERS.dispatch(job);
}

struct ReadyWorkers {
    name: &'static str,
    max_idle: usize,
    idle: Mutex<Vec<Sender<Job>>>,
    #[cfg(test)]
    idle_changed: std::sync::Condvar,
}

impl ReadyWorkers {
    fn new(name: &'static str, max_idle: usize) -> Arc<Self> {
        Arc::new(Self {
            name,
            max_idle,
            idle: Mutex::new(Vec::new()),
            #[cfg(test)]
            idle_changed: std::sync::Condvar::new(),
        })
    }

    fn dispatch(self: &Arc<Self>, job: impl FnOnce() + Send + 'static) {
        let mut job: Job = Box::new(job);
        loop {
            let ready = self.idle.lock().unwrap_or_else(|error| error.into_inner()).pop();
            let Some(ready) = ready else {
                let workers = Arc::downgrade(self);
                std::thread::Builder::new()
                    .name(self.name.into())
                    .spawn(move || Self::run(workers, job))
                    .expect("webcore navigation worker");
                return;
            };
            // Removing the sender reserves this worker for exactly one job.
            match ready.send(job) {
                Ok(()) => return,
                Err(error) => job = error.0,
            }
        }
    }

    fn run(workers: Weak<Self>, mut job: Job) {
        loop {
            job();
            let Some(pool) = workers.upgrade() else { return; };
            let (tx, rx) = mpsc::channel();
            {
                let mut idle = pool.idle.lock().unwrap_or_else(|error| error.into_inner());
                if idle.len() >= pool.max_idle { return; }
                idle.push(tx);
                #[cfg(test)]
                pool.idle_changed.notify_all();
            }
            // No self-owned sender or strong pool reference survives this wait.
            // Dropping a scoped pool disconnects its idle workers as well.
            drop(pool);
            job = match rx.recv() {
                Ok(job) => job,
                Err(_) => return,
            };
        }
    }

    #[cfg(test)]
    fn wait_idle(&self, count: usize) {
        let idle = self.idle.lock().unwrap();
        let (idle, timeout) = self.idle_changed.wait_timeout_while(
            idle, std::time::Duration::from_secs(2), |idle| idle.len() < count,
        ).unwrap();
        assert!(!timeout.timed_out() || idle.len() >= count, "navigation workers did not become idle");
        assert!(idle.len() <= self.max_idle);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    #[test]
    fn ready_workers_reuse_threads_without_running_idle_jobs() {
        let workers = ReadyWorkers::new("navigation-reuse-test", 1);
        let runs = Arc::new(AtomicUsize::new(0));
        let (tx, rx) = mpsc::channel();
        assert!(workers.idle.lock().unwrap().is_empty());
        let mut first = None;
        for expected in 1..=3 {
            let job_runs = runs.clone();
            let tx = tx.clone();
            workers.dispatch(move || {
                job_runs.fetch_add(1, Ordering::SeqCst);
                tx.send(std::thread::current().id()).unwrap();
            });
            let id = rx.recv_timeout(Duration::from_secs(2)).unwrap();
            if let Some(first) = first { assert_eq!(id, first); } else { first = Some(id); }
            workers.wait_idle(1);
            assert_eq!(runs.load(Ordering::SeqCst), expected);
            assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
        }
        assert!(rx.recv_timeout(Duration::from_millis(20)).is_err());
        assert_eq!(runs.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn reused_parser_worker_starts_with_fresh_navigation_state() {
        use super::super::{RawPageLoadEvent, ParsedPageLoadEvent, PageLoadOptions, html_parser_job};
        let workers = ReadyWorkers::new("navigation-parser-reuse-test", 1);
        let mut first_thread = None;
        for (url, html, expected) in [
            ("about:first", "<body><p id=first>First</p>", "First"),
            ("about:second", "<body><p id=second>Second</p>", "Second"),
        ] {
            let (raw_tx, raw_rx) = mpsc::sync_channel(2);
            let (parsed_tx, parsed_rx) = mpsc::sync_channel(2);
            raw_tx.send(RawPageLoadEvent::Chunk { url: url.into(), html: html.into() }).unwrap();
            raw_tx.send(RawPageLoadEvent::Complete { url: url.into() }).unwrap();
            let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let job = html_parser_job(raw_rx, parsed_tx, url.into(),
                PageLoadOptions { load_images: false, ..Default::default() }, cancelled, None);
            let (done, done_rx) = mpsc::channel();
            workers.dispatch(move || {
                job();
                done.send(std::thread::current().id()).unwrap();
            });
            let mut bytes = 0;
            let mut text = String::new();
            loop {
                let (event_url, source_bytes, mutations, complete) = match parsed_rx.recv_timeout(Duration::from_secs(2)).unwrap() {
                    ParsedPageLoadEvent::Chunk { url, source_bytes, mutations } => (url, source_bytes, mutations, false),
                    ParsedPageLoadEvent::Complete { url, source_bytes, mutations } => (url, source_bytes, mutations, true),
                    _ => panic!("unexpected raw event"),
                };
                assert_eq!(event_url, url);
                bytes += source_bytes;
                for mutation in mutations {
                    if let crate::DomMutation::AppendText { text: part, .. } = mutation { text.push_str(&part); }
                }
                if complete { break; }
            }
            assert_eq!(bytes, html.len());
            assert_eq!(text, expected);
            let id = done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
            if let Some(first) = first_thread { assert_eq!(id, first); } else { first_thread = Some(id); }
            workers.wait_idle(1);
        }
    }

    #[test]
    fn stalled_jobs_do_not_starve_new_jobs_and_idle_retention_is_bounded() {
        let workers = ReadyWorkers::new("navigation-independence-test", 2);
        let (started, started_rx) = mpsc::channel();
        let (finished, finished_rx) = mpsc::channel();
        let mut gates = Vec::new();
        for _ in 0..4 {
            let (release, gate) = mpsc::channel::<()>();
            gates.push(release);
            let started = started.clone();
            let finished = finished.clone();
            workers.dispatch(move || {
                started.send(()).unwrap();
                let _ = gate.recv();
                finished.send(()).unwrap();
            });
        }
        for _ in 0..4 { started_rx.recv_timeout(Duration::from_secs(2)).unwrap(); }
        let (ready, ready_rx) = mpsc::channel();
        workers.dispatch(move || ready.send(()).unwrap());
        ready_rx.recv_timeout(Duration::from_secs(2)).expect("new navigation queued behind stalled jobs");
        assert!(matches!(finished_rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
        drop(gates);
        for _ in 0..4 { finished_rx.recv_timeout(Duration::from_secs(2)).unwrap(); }
        workers.wait_idle(2);
        assert_eq!(workers.idle.lock().unwrap().len(), 2);
    }

    #[test]
    fn parser_and_fetch_roles_are_independent() {
        let parsers = ReadyWorkers::new("navigation-parser-test", 1);
        let fetchers = ReadyWorkers::new("navigation-fetch-test", 1);
        let (release, gate) = mpsc::channel::<()>();
        let (started, started_rx) = mpsc::channel();
        let (finished, finished_rx) = mpsc::channel();
        fetchers.dispatch(move || {
            started.send(()).unwrap();
            let _ = gate.recv();
            finished.send(()).unwrap();
        });
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let (ready, ready_rx) = mpsc::channel();
        parsers.dispatch(move || ready.send(()).unwrap());
        ready_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(matches!(finished_rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
        drop(release);
        finished_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        parsers.wait_idle(1);
        fetchers.wait_idle(1);
    }
}
