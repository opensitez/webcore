use std::{
    cell::RefCell,
    collections::BTreeMap,
    sync::{Arc, OnceLock, mpsc},
    time::{Duration, Instant},
};

use reqwest::{Url, header::{CACHE_CONTROL, ETAG, HeaderValue, IF_NONE_MATCH}};

const TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Default)]
pub(super) struct Wakeups(RefCell<Option<(mpsc::SyncSender<()>, mpsc::Receiver<()>)>>);

impl Wakeups {
    pub(super) fn sender(&self) -> mpsc::SyncSender<()> {
        self.0.borrow_mut().get_or_insert_with(|| mpsc::sync_channel(1)).0.clone()
    }

    pub(super) fn wait(&self, timeout: Duration) -> bool {
        self.0.borrow().as_ref().is_some_and(|(_, receiver)| receiver.recv_timeout(timeout).is_ok())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Source {
    pub(super) owner: u32,
    pub(super) href: String,
    pub(super) url: String,
    pub(super) base: String,
}

#[derive(Clone)]
struct Response {
    final_url: Url,
    document: Arc<crate::svg::SvgDocument>,
    validator: Option<HeaderValue>,
}

struct Request {
    source: Source,
    token: u64,
    deadline: Instant,
}

struct WorkerReply {
    element: u32,
    token: u64,
    response: Option<Response>,
}

pub(super) struct Completion {
    pub(super) element: u32,
    pub(super) source: Source,
    pub(super) document: Option<Arc<crate::svg::SvgDocument>>,
}

#[derive(Default)]
pub(super) struct Loads {
    next_token: u64,
    queue: Option<(mpsc::Sender<WorkerReply>, mpsc::Receiver<WorkerReply>)>,
    pending: BTreeMap<u32, Request>,
    responses: BTreeMap<String, Response>,
}

impl Loads {
    pub(super) fn supersede(&mut self, element: u32) {
        self.pending.remove(&element);
    }

    pub(super) fn earliest_deadline(&self) -> Option<Instant> {
        self.pending.values().map(|request| request.deadline).min()
    }

    pub(super) fn enqueue(&mut self, element: u32, source: Source, url: Url, wake: mpsc::SyncSender<()>) {
        let token = self.next_token;
        self.next_token = self.next_token.wrapping_add(1);
        let cached = self.responses.get(&source.url).cloned();
        let deadline = Instant::now() + TIMEOUT;
        self.pending.insert(element, Request { source, token, deadline });
        let sender = self.queue.get_or_insert_with(mpsc::channel).0.clone();
        crate::spawn_image_resource_task(move || {
            let response = fetch_svg_document(&url, cached.as_ref(), deadline);
            if sender.send(WorkerReply { element, token, response }).is_ok() {
                let _ = wake.try_send(());
            }
        });
    }

    pub(super) fn poll(&mut self, connected: impl Fn(u32) -> bool) -> Vec<Completion> {
        self.pending.retain(|&element, _| connected(element));
        let mut completed = Vec::new();
        if let Some((_, queue)) = &self.queue {
            while let Ok(WorkerReply { element, token, response }) = queue.try_recv() {
                if !self.pending.get(&element).is_some_and(|request| request.token == token) { continue; }
                let request = self.pending.remove(&element).expect("pending SVG use request");
                let document = response.map(|response| {
                    let document = response.document.clone();
                    if response.validator.is_some() {
                        self.responses.insert(request.source.url.clone(), response);
                    } else {
                        self.responses.remove(&request.source.url);
                    }
                    document
                });
                completed.push(Completion { element, source: request.source, document });
            }
        }
        let now = Instant::now();
        self.pending.retain(|&element, request| {
            if request.deadline > now { return true; }
            completed.push(Completion { element, source: request.source.clone(), document: None });
            false
        });
        completed
    }
}

fn same_origin_client() -> Option<&'static reqwest::blocking::Client> {
    static CLIENT: OnceLock<Option<reqwest::blocking::Client>> = OnceLock::new();
    CLIENT.get_or_init(|| {
        let policy = reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 10
                || !crate::replay_runner::is_wpt_http_url(attempt.url())
                || !attempt.previous().first().is_some_and(|first| first.origin() == attempt.url().origin())
            {
                attempt.error("SVG external use redirect is outside its authorized origin")
            } else {
                attempt.follow()
            }
        });
        crate::replay_runner::configure_wpt_http_client(
            reqwest::blocking::Client::builder().redirect(policy).timeout(TIMEOUT),
        ).build().ok()
    }).as_ref()
}

fn fetch_svg_document(url: &Url, cached: Option<&Response>, deadline: Instant) -> Option<Response> {
    let timeout = deadline.checked_duration_since(Instant::now())?;
    let mut request = same_origin_client()?.get(url.clone()).timeout(timeout);
    let validator = cached.filter(|entry| &entry.final_url == url)
        .and_then(|entry| entry.validator.as_ref());
    if let Some(validator) = validator {
        request = request.header(IF_NONE_MATCH, validator.clone());
    }
    let response = request.send().ok()?;
    let final_url = response.url().clone();
    if !crate::replay_runner::is_wpt_http_url(&final_url) || final_url.origin() != url.origin() { return None; }
    if response.status() == reqwest::StatusCode::NOT_MODIFIED {
        return cached.filter(|entry| validator.is_some() && entry.final_url == final_url).cloned();
    }
    if !response.status().is_success() { return None; }
    let no_store = response.headers().get_all(CACHE_CONTROL).iter()
        .filter_map(|value| value.to_str().ok()).flat_map(|value| value.split(','))
        .any(|directive| directive.trim().eq_ignore_ascii_case("no-store"));
    let validator = (!no_store).then(|| response.headers().get(ETAG).cloned()).flatten();
    let bytes = response.bytes().ok()?;
    let decoded = crate::images::decode_image_bytes_ex(&bytes)?;
    let decoded = crate::images::svg_image_fragment(decoded, final_url.as_str());
    let origin = final_url.origin();
    let load_nested = move |source: &str| {
        if source.starts_with("data:") {
            return crate::images::load_decoded_image_from_src(source, "");
        }
        let url = Url::parse(source).ok()?;
        if !crate::replay_runner::is_wpt_http_url(&url) || url.origin() != origin { return None; }
        let timeout = deadline.checked_duration_since(Instant::now())?;
        let response = same_origin_client()?.get(url).timeout(timeout).send().ok()?;
        if !response.status().is_success() { return None; }
        let final_url = response.url().clone();
        let bytes = response.bytes().ok()?;
        Some(crate::images::svg_image_fragment(crate::images::decode_image_bytes_ex(&bytes)?, final_url.as_str()))
    };
    let decoded = crate::attach_nested_svg_references_with(decoded, final_url.as_str(), load_nested);
    let crate::images::DecodedImage::SvgDocument(document, _, _) = decoded else { return None; };
    Some(Response { final_url, document, validator })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resource_wakeups_coalesce_without_blocking_producers() {
        let wakeups = Wakeups::default();
        let signal = wakeups.sender();
        assert!(signal.try_send(()).is_ok());
        assert!(matches!(signal.try_send(()), Err(mpsc::TrySendError::Full(()))));
        assert!(wakeups.wait(Duration::ZERO));
        assert!(!wakeups.wait(Duration::ZERO));
    }

    #[test]
    fn hosted_svg_use_queue_drops_superseded_and_disconnected_completions() {
        let mut loads = Loads::default();
        let (sender, receiver) = mpsc::channel();
        loads.queue = Some((sender.clone(), receiver));
        let base = "https://example.test/page.html";
        let url = "https://example.test/image.svg";
        let response = Response {
            final_url: Url::parse(url).unwrap(),
            document: Arc::new(crate::svg::parse_svg_document(
                r#"<svg xmlns="http://www.w3.org/2000/svg"><rect id="square" width="10" height="10"/></svg>"#,
            ).unwrap()),
            validator: Some(HeaderValue::from_static("icons")),
        };
        let source = Source { owner: 1, href: "image.svg#square".into(), url: url.into(), base: base.into() };
        let deadline = Instant::now() + TIMEOUT;
        loads.pending.insert(8, Request { source: source.clone(), token: 0, deadline });
        loads.supersede(8);
        loads.pending.insert(8, Request { source: source.clone(), token: 1, deadline });
        loads.pending.insert(9, Request { source: source.clone(), token: 2, deadline });
        assert!(sender.send(WorkerReply { element: 8, token: 0, response: Some(response.clone()) }).is_ok());
        assert!(sender.send(WorkerReply { element: 9, token: 2, response: Some(response.clone()) }).is_ok());
        assert!(loads.poll(|id| id == 8).is_empty());
        assert!(loads.responses.is_empty());
        assert!(sender.send(WorkerReply { element: 8, token: 1, response: Some(response) }).is_ok());
        let complete = loads.poll(|_| true).pop().unwrap();
        assert_eq!((complete.element, complete.source), (8, source));
        assert!(complete.document.is_some());
        assert!(loads.earliest_deadline().is_none());
        assert_eq!(loads.responses[url].validator, Some(HeaderValue::from_static("icons")));
    }
}
