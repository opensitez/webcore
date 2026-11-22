//! Replay-owned preparation and network scheduling for dynamic modules.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    path::{Path, PathBuf},
    rc::Rc,
    sync::mpsc,
    time::{Duration, Instant},
};

use baby_js::{
    Promise, Value,
    module::{ModuleContents, ModuleError, ModuleGraph, ModulePhase, ModuleRequest, ModuleSource},
};
use reqwest::Url;

use crate::types::Document;

const DEADLINE: Duration = Duration::from_secs(15);

#[derive(Clone)]
struct LoadedModule {
    url: Url,
    text: String,
}

pub(super) struct LoadedGraphSources {
    entry: LoadedModule,
    imports: HashMap<(String, ModuleRequest), LoadedModule>,
}

impl LoadedGraphSources {
    pub(super) fn link(self) -> Result<ModuleGraph, ModuleError> {
        let Self { entry, imports } = self;
        ModuleGraph::link(entry.into_source(), |referrer, request| {
            imports
                .get(&(referrer.to_owned(), request.clone()))
                .cloned()
                .map(LoadedModule::into_source)
                .ok_or_else(|| ModuleError::Load {
                    module: referrer.to_owned(),
                    message: "Missing prefetched module dependency".into(),
                })
        })
    }
}

impl LoadedModule {
    fn into_source(self) -> ModuleSource {
        ModuleSource {
            id: self.url.to_string(),
            contents: ModuleContents::JavaScript(self.text),
        }
    }
}

/// A prepared script's fetch and its render-blocking membership have
/// different lifetimes. Removing the node only releases the latter.
struct PendingModule {
    block_rendering: bool,
    delay_load: bool,
    external: bool,
    deadline: Instant,
}

#[derive(Default)]
pub(super) struct DynamicModules {
    created: BTreeSet<u32>,
    pending: BTreeMap<u32, PendingModule>,
    ready: VecDeque<(u32, Option<LoadedGraphSources>)>,
    evaluations: BTreeMap<u32, Rc<Promise>>,
    replies: Option<(
        mpsc::Sender<(u32, Option<LoadedGraphSources>)>,
        mpsc::Receiver<(u32, Option<LoadedGraphSources>)>,
    )>,
}

impl DynamicModules {
    pub(super) fn created(&mut self, element: u32) {
        self.created.insert(element);
    }

    pub(super) fn has_unprepared(&self) -> bool {
        !self.created.is_empty()
    }

    pub(super) fn begin_evaluation(&mut self, element: u32, completion: Rc<Promise>) {
        self.evaluations.insert(element, completion);
    }

    pub(super) fn pop_completed(&mut self) -> Option<(u32, Result<Value, Value>)> {
        let (element, result) = self
            .evaluations
            .iter()
            .find_map(|(&node, completion)| completion.result().map(|result| (node, result)))?;
        self.evaluations.remove(&element);
        Some((element, result))
    }

    pub(super) fn delays_load(&self) -> bool {
        self.pending.values().any(|request| request.delay_load)
    }

    pub(super) fn prepare(
        &mut self,
        doc: &Document,
        element: u32,
        base: &Url,
        origin: Option<String>,
        local_root: Option<PathBuf>,
        wake: impl FnOnce() -> mpsc::SyncSender<()>,
    ) {
        if !self.created.contains(&element)
            || !doc.is_connected(element)
            || !doc
                .get_attribute(element, "type")
                .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("module"))
        {
            return;
        }
        let src = doc.get_attribute(element, "src");
        let inline = src.is_none().then(|| doc.text_content(element));
        if inline.as_deref() == Some("") {
            return;
        }
        self.created.remove(&element);

        let description = if let Some(text) = inline {
            let mut url = base.clone();
            url.set_fragment(Some(&format!("replay-inline-module-{element}")));
            Some(PendingSource::Inline(LoadedModule { url, text }))
        } else {
            src.as_ref()
                .filter(|src| !src.is_empty())
                .and_then(|src| base.join(src).ok())
                .map(PendingSource::External)
        };
        let delay_load = description.is_some();
        let block_rendering = delay_load
            && doc.content_type() == "text/html"
            && doc.body().is_none()
            && doc.head().is_some_and(|head| doc.contains(head, element))
            && doc.get_attribute(element, "blocking").is_some_and(|value| {
                value
                    .split_ascii_whitespace()
                    .any(|token| token.eq_ignore_ascii_case("render"))
            });
        let deadline = Instant::now() + DEADLINE;
        self.pending.insert(
            element,
            PendingModule {
                block_rendering,
                delay_load,
                external: src.is_some(),
                deadline,
            },
        );

        let Some(description) = description else {
            self.ready.push_back((element, None));
            return;
        };
        let origin = origin.unwrap_or_else(|| "null".into());
        let replies = self.replies.get_or_insert_with(mpsc::channel).0.clone();
        let wake = wake();
        crate::spawn_image_resource_task(move || {
            let entry = match description {
                PendingSource::Inline(entry) => Some(entry),
                PendingSource::External(url) => {
                    read_module(url, &origin, local_root.as_deref(), deadline)
                }
            };
            let result = entry.and_then(|entry| {
                prefetch_graph(entry, &origin, local_root.as_deref(), deadline).ok()
            });
            if replies.send((element, result)).is_ok() {
                let _ = wake.try_send(());
            }
        });
    }

    pub(super) fn release_disconnected_blockers(&mut self, doc: &Document) {
        for (&element, request) in &mut self.pending {
            if request.block_rendering && !doc.is_connected(element) {
                request.block_rendering = false;
            }
        }
    }

    pub(super) fn blocks_rendering(&self) -> bool {
        self.pending.values().any(|request| request.block_rendering)
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        self.pending.values().map(|request| request.deadline).min()
    }

    pub(super) fn collect_ready(&mut self) -> bool {
        if let Some((_, replies)) = &self.replies {
            self.ready.extend(replies.try_iter());
        }
        !self.ready.is_empty()
            || self
                .evaluations
                .values()
                .any(|completion| completion.result().is_some())
            || self
                .deadline()
                .is_some_and(|deadline| deadline <= Instant::now())
    }

    pub(super) fn pop_ready(&mut self) -> Option<(u32, bool, Option<LoadedGraphSources>)> {
        while let Some((element, result)) = self.ready.pop_front() {
            if let Some(request) = self.pending.remove(&element) {
                return Some((element, request.external, result));
            }
        }
        let now = Instant::now();
        let timed_out = self
            .pending
            .iter()
            .find_map(|(&element, request)| (request.deadline <= now).then_some(element))?;
        let request = self.pending.remove(&timed_out)?;
        Some((timed_out, request.external, None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dynamic_module_render_membership_requires_the_initial_head_and_releases_on_removal() {
        let base = Url::parse("https://same.example/page.html").unwrap();
        let mut frame =
            crate::frame::EngineFrame::new_preparsed_streaming(180.0, 90.0, base.as_str());
        let (_, checkpoint) = frame.feed_html_until_script(
            "<!doctype html><title>Head</title><script>checkpoint()</script>",
        );
        assert!(checkpoint.is_some());
        assert!(frame.doc.body().is_none());

        let mut modules = DynamicModules::default();
        let (wake, _receiver) = mpsc::sync_channel(1);
        let prepare = |modules: &mut DynamicModules, doc: &Document, script| {
            modules.prepare(doc, script, &base, None, None, || wake.clone());
        };
        let setup = |modules: &mut DynamicModules, doc: &mut Document| {
            let script = doc.create_element("script");
            doc.set_attribute(script, "type", "module");
            doc.set_attribute(script, "blocking", "render");
            doc.set_text_content(script, "export {};");
            modules.created(script);
            script
        };
        let script = setup(&mut modules, &mut frame.doc);
        prepare(&mut modules, &frame.doc, script);
        assert!(!modules.blocks_rendering());

        let head = frame.doc.head().unwrap();
        let root = frame.doc.document_element().unwrap();
        let non_head_script = setup(&mut modules, &mut frame.doc);
        frame.doc.append_child(root, non_head_script);
        prepare(&mut modules, &frame.doc, non_head_script);
        assert!(!modules.blocks_rendering());
        frame.doc.remove_child(non_head_script);

        frame.doc.append_child(head, script);
        prepare(&mut modules, &frame.doc, script);
        assert!(modules.blocks_rendering());
        assert!(modules.delays_load());

        frame.doc.remove_child(script);
        modules.release_disconnected_blockers(&frame.doc);
        assert!(!modules.blocks_rendering());
        assert!(modules.delays_load());
        frame.doc.append_child(head, script);
        prepare(&mut modules, &frame.doc, script);
        assert!(!modules.blocks_rendering());

        assert!(frame.feed_html_until_script("<body>Body").1.is_none());
        frame.finish_loading();
        assert!(frame.doc.body().is_some());
        let script = setup(&mut modules, &mut frame.doc);
        frame.doc.append_child(head, script);
        prepare(&mut modules, &frame.doc, script);
        assert!(!modules.blocks_rendering());
        assert!(modules.delays_load());
    }
}

enum PendingSource {
    Inline(LoadedModule),
    External(Url),
}

/// Fetch actual dependencies under the preparation document's source
/// authority. Only source records travel back to the browser thread.
fn prefetch_graph(
    entry: LoadedModule,
    origin: &str,
    local_root: Option<&Path>,
    deadline: Instant,
) -> Result<LoadedGraphSources, ModuleError> {
    let mut imports = HashMap::new();
    ModuleGraph::link(entry.clone().into_source(), |base, request| {
        let error = |message: String| ModuleError::Load {
            module: base.to_owned(),
            message,
        };
        if request.phase == ModulePhase::Source || !request.attributes.is_empty() {
            return Err(error("Unsupported module import type".into()));
        }
        let specifier = String::from_utf16(&request.specifier)
            .map_err(|_| error("Module URL contains an isolated surrogate".into()))?;
        if !specifier.starts_with('/')
            && !specifier.starts_with("./")
            && !specifier.starts_with("../")
            && Url::parse(&specifier).is_err()
        {
            return Err(error(format!(
                "Unsupported bare module specifier {specifier}"
            )));
        }
        let base_url = Url::parse(base).map_err(|err| error(err.to_string()))?;
        let url = base_url
            .join(&specifier)
            .map_err(|err| error(err.to_string()))?;
        let resource = read_module(url, origin, local_root, deadline)
            .ok_or_else(|| error(format!("Could not load module {specifier}")))?;
        let source = resource.clone().into_source();
        imports.insert((base.to_owned(), request.clone()), resource);
        Ok(source)
    })?;
    Ok(LoadedGraphSources { entry, imports })
}

fn read_module(
    url: Url,
    origin: &str,
    local_root: Option<&Path>,
    deadline: Instant,
) -> Option<LoadedModule> {
    let text = if crate::replay_runner::is_wpt_http_url(&url) {
        if url.origin().ascii_serialization() != origin {
            return None;
        }
        let timeout = deadline.checked_duration_since(Instant::now())?;
        let response = super::font_loading::wpt_binary_client()?
            .get(url)
            .header("Accept", "text/javascript,application/javascript,*/*;q=0.1")
            .header("Sec-Fetch-Dest", "script")
            .timeout(timeout)
            .send()
            .ok()?
            .error_for_status()
            .ok()?;
        let url = response.url().clone();
        if !crate::replay_runner::is_wpt_http_url(&url)
            || url.origin().ascii_serialization() != origin
        {
            return None;
        }
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)?
            .to_str()
            .ok()?
            .parse::<mime::Mime>()
            .ok()?;
        if !matches!(
            content_type.essence_str(),
            "text/javascript"
                | "application/javascript"
                | "text/ecmascript"
                | "application/ecmascript"
        ) {
            return None;
        }
        let text = String::from_utf8(super::font_loading::read_resource(response)?).ok()?;
        return Some(LoadedModule { url, text });
    } else {
        let path = url.to_file_path().ok()?.canonicalize().ok()?;
        if !path.starts_with(local_root?) || !path.is_file() {
            return None;
        }
        let file = std::fs::File::open(path).ok()?;
        String::from_utf8(super::font_loading::read_resource(file)?).ok()?
    };
    Some(LoadedModule { url, text })
}
