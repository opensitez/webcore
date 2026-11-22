use std::{collections::BTreeMap, path::{Path, PathBuf}};

use reqwest::Url;

use crate::{
    dom::view_transition::ViewTransitionParams,
    script_replay::{PageScript, WindowDoc, WindowHost, WindowParserSource},
};

use super::super::{ParserScriptRun, document_location_url, head_classic_scripts, view_transition::NavigationActivation};
use super::{
    DocumentRuntime, MAX_TASKS, Realm, RealmContext, ScheduledTask, Window, WindowMessage,
    popup_registry::{PopupCommand, PopupNavigation, same_document_origin},
};

pub(crate) struct PopupDriver<'a> {
    loader: Option<&'a mut dyn WindowHost>,
    live: BTreeMap<u32, PopupRealm>,
}

struct PopupRealm {
    document: WindowDoc,
    realm: Realm,
    directory: PathBuf,
}

impl<'a> PopupDriver<'a> {
    pub(crate) fn new(root: &mut DocumentRuntime<'_>, loader: Option<&'a mut dyn WindowHost>) -> Self {
        if loader.is_some() {
            root.state.window.contexts.popups.borrow_mut().enable();
        }
        if let RealmContext::Standalone(context) = &root.state.context {
            root.state.window.contexts.root_global.replace(context.get_global("globalThis"));
        }
        Self { loader, live: BTreeMap::new() }
    }

    pub(crate) fn forward_root_navigation(&mut self, url: Url) -> bool {
        self.loader.as_deref_mut().is_some_and(|loader| loader.request_root_navigation(url))
    }

    pub(super) fn apply_pending(
        &mut self, root: &mut DocumentRuntime<'_>, wpt_root: &Path, retired_errors: &mut usize,
    ) -> Result<bool, String> {
        let command = root.state.window.contexts.popups.borrow_mut().next_command();
        let Some(command) = command else { return Ok(false); };
        if root.state.tasks.executed >= MAX_TASKS {
            return Err("page exceeded its task budget".into());
        }
        root.state.tasks.executed += 1;
        match command {
            PopupCommand::Close(id) => {
                if let Some(popup) = self.live.remove(&id) {
                    *retired_errors += popup.retire();
                }
                root.state.window.contexts.origins.borrow_mut().remove(&id);
            }
            PopupCommand::Load { id, generation, requested_url, kind } => {
                self.load(root, wpt_root, retired_errors, id, generation, requested_url, kind)?;
            }
        }
        Ok(true)
    }

    fn load(
        &mut self,
        root: &mut DocumentRuntime<'_>,
        wpt_root: &Path,
        retired_errors: &mut usize,
        id: u32,
        generation: u32,
        requested_url: Url,
        kind: PopupNavigation,
    ) -> Result<(), String> {
        let contexts = root.state.window.contexts.clone();
        if !contexts.popups.borrow().active(id, generation) {
            return Ok(());
        }
        let (width, height) = self.live.get(&id)
            .map_or_else(|| root.document.viewport(), |popup| popup.document.doc.viewport());
        let loaded = self.loader.as_mut().and_then(|loader| {
            let document = loader.load_window(requested_url.as_str(), width, height)?;
            let source = loader.take_window_parser_source();
            Some((document, loader.last_window_load_same_origin_chain(), source))
        });
        let Some((document, same_origin_chain, parser_source)) = loaded else {
            if matches!(kind, PopupNavigation::Initial) {
                contexts.popups.borrow_mut().close(id);
            }
            return Ok(());
        };
        let committed_url = document.doc.navigation_url.as_deref()
            .and_then(|url| Url::parse(url).ok()).unwrap_or_else(|| requested_url.clone());
        let mut activation = NavigationActivation {
            from: None,
            destination: committed_url.to_string(),
            navigation_type: match kind {
                PopupNavigation::Initial | PopupNavigation::Replace => "replace",
                PopupNavigation::Push => "push",
                PopupNavigation::Reload => "reload",
            },
        };
        let params = if let Some(mut old) = self.live.remove(&id) {
            if same_origin_chain && Url::parse(old.realm.window.url()).is_ok_and(|previous| {
                let corpus = contexts.local_corpus.borrow();
                same_document_origin(&previous, &requested_url, corpus.as_deref())
                    && same_document_origin(&previous, &committed_url, corpus.as_deref())
            }) {
                activation.from = Some(document_location_url(&old.document.doc, old.realm.window.url()).to_owned());
            }
            let outgoing = activation.from.is_some().then_some(&activation);
            let eligible = outgoing.is_some() && matches!(kind, PopupNavigation::Push | PopupNavigation::Replace);
            let result = old.with_runtime(root, |runtime| {
                let params = runtime.outbound_navigation(eligible, outgoing)?;
                runtime.lifecycle("pagehide")?;
                Ok(params)
            });
            *retired_errors += old.retire();
            result?
        } else {
            None
        };
        let next = contexts.popups.borrow_mut().commit(id, generation, committed_url.clone());
        let Some(next) = next else { return Ok(()); };
        let mut popup = PopupRealm::new(root, wpt_root, id, next, committed_url, document)?;
        popup.start(root, wpt_root, params, &activation, parser_source)?;
        self.live.insert(id, popup);
        Ok(())
    }

    pub(super) fn next_tasks(&mut self, capture_pending: bool) -> impl Iterator<Item = (u32, ScheduledTask)> + '_ {
        self.live.iter_mut().filter_map(move |(&id, popup)| {
            popup.runtime().next_scheduled(capture_pending).map(|task| (id, task))
        })
    }

    pub(super) fn resource_deadline(&self) -> Option<std::time::Instant> {
        self.live.values().filter_map(|popup| popup.realm.tasks.resource_deadline(&popup.document.doc)).min()
    }

    pub(super) fn advance_clock(&mut self, clock: u64) {
        for popup in self.live.values_mut() {
            popup.runtime().advance_clock(clock);
        }
    }

    pub(super) fn sample_animations(&mut self) {
        for popup in self.live.values_mut() {
            popup.runtime().sample_animations();
        }
    }

    pub(super) fn dispatch_events(&mut self, root: &mut DocumentRuntime<'_>) -> Result<bool, String> {
        for popup in self.live.values_mut() {
            let dispatched = popup.with_runtime(root, |runtime| {
                Ok(runtime.resolve_animation_promises()? || runtime.dispatch_native_event()?)
            })?;
            if dispatched { return Ok(true); }
        }
        Ok(false)
    }

    pub(super) fn message(
        &mut self, root: &mut DocumentRuntime<'_>, id: u32, message: WindowMessage,
    ) -> Result<(), String> {
        if let Some(popup) = self.live.get_mut(&id) {
            if message.matches_receiver(popup.realm.window.url()) {
                popup.with_runtime(root, |runtime| runtime.dispatch_message(message))?;
            }
        }
        Ok(())
    }

    pub(super) fn run(
        &mut self, root: &mut DocumentRuntime<'_>, id: u32, task: ScheduledTask,
    ) -> Result<(), String> {
        if let Some(popup) = self.live.get_mut(&id) {
            popup.with_runtime(root, |runtime| runtime.run_scheduled(task))?;
        }
        Ok(())
    }

    pub(super) fn with_live_scopes<T>(&mut self, run: impl FnOnce() -> T) -> T {
        fn enter<'a, T>(mut popups: impl Iterator<Item = &'a mut PopupRealm>, run: impl FnOnce() -> T) -> T {
            if let Some(popup) = popups.next() {
                popup.runtime().with_dispatch(|_, _| enter(popups, run))
            } else {
                run()
            }
        }
        enter(self.live.values_mut(), run)
    }

    pub(crate) fn finish(self) -> usize {
        self.live.into_values().map(PopupRealm::retire).sum()
    }
}

impl PopupRealm {
    fn new(
        root: &mut DocumentRuntime<'_>, wpt_root: &Path, id: u32, generation: u32, url: Url, mut document: WindowDoc,
    ) -> Result<Self, String> {
        let onload = document.doc.body().and_then(|id| document.doc.get_attribute(id, "onload"));
        let epoch = root.state.epoch;
        let clock = root.state.clock.clone();
        let mut realm = root.with_popup_opener(|opener| {
            Realm::new_hosted(&mut document.doc, onload.as_deref(), epoch, clock, opener)
                .map_err(|error| error.to_string())
        })?;
        realm.window = Window::for_popup(&root.state.window, id, generation);
        let path = url.to_file_path().ok().or_else(|| crate::replay_runner::wpt_resource_path(wpt_root, &url));
        let directory = path.as_deref().and_then(Path::parent).unwrap_or(wpt_root).to_path_buf();
        realm.window.set_url(Some(url.to_string()));
        realm.tasks.time = root.state.tasks.time;
        realm.paint_frames = root.state.paint_frames;
        Ok(Self { document, realm, directory })
    }

    fn runtime(&mut self) -> DocumentRuntime<'_> {
        self.realm.bind(&mut self.document.doc, Some(&mut self.document.renderer))
    }

    fn with_runtime<T>(
        &mut self, root: &mut DocumentRuntime<'_>,
        action: impl FnOnce(&mut DocumentRuntime<'_>) -> Result<T, String>,
    ) -> Result<T, String> {
        root.with_popup_opener(|opener| {
            let mut runtime = self.runtime();
            runtime.opener_context = Some(opener);
            action(&mut runtime)
        })
    }

    fn start(
        &mut self, root: &mut DocumentRuntime<'_>, wpt_root: &Path, params: Option<ViewTransitionParams>,
        activation: &NavigationActivation, parser_source: Option<WindowParserSource>,
    ) -> Result<(), String> {
        let parser_modules = parser_source.filter(|source| {
            head_classic_scripts(&crate::html::tokenizer::tokenize(&source.html), true)
        }).map(|source| self.parse_head(root, wpt_root, activation, source)).transpose()?.flatten();
        let parsed = parser_modules.is_some();
        let scripts = parser_modules.unwrap_or_else(|| {
            std::mem::take(&mut self.document.scripts).into_iter().map(|script| (script, None)).collect()
        });
        let url = self.realm.window.url().to_owned();
        let directory = self.directory.clone();
        self.with_runtime(root, |runtime| {
            if !parsed { runtime.install_navigation_activation(activation)?; }
            runtime.run_page_scripts_with_parser_mode(scripts, &directory, wpt_root, Some(url), parsed)?;
            runtime.finish_or_hold_popup_start(params)
        })
    }

    #[inline(never)]
    fn parse_head(
        &mut self, root: &mut DocumentRuntime<'_>, wpt_root: &Path, activation: &NavigationActivation,
        source: WindowParserSource,
    ) -> Result<Option<Vec<(PageScript, Option<PathBuf>)>>, String> {
        let (width, height) = self.document.doc.viewport();
        let mut frame = crate::frame::EngineFrame::new_preparsed_streaming(width, height, &source.base_url);
        let (_, checkpoint) = frame.feed_html_until_script(&source.html);
        if checkpoint.is_none() { return Ok(None); }
        frame.doc.navigation_url = Some(source.document_url.to_string());
        self.document.renderer.prepare_html_load(height);
        self.realm.animations.uninstall(&mut self.document.doc);
        self.realm.animations.install(&mut frame.doc, self.realm.epoch);

        let preloaded = std::mem::take(&mut self.document.scripts).into_iter()
            .map(|script| (script.ordinal, script)).collect();
        let modules = root.with_popup_opener(|opener| {
            let document_url = source.document_url.as_str();
            {
                let mut runtime = self.realm.bind(&mut frame.doc, Some(&mut self.document.renderer));
                runtime.opener_context = Some(&mut *opener);
                runtime.configure_script_sources(&source.directory, wpt_root, Some(document_url))?;
                runtime.install_navigation_activation(activation)?;
            }
            ParserScriptRun {
                renderer: &mut self.document.renderer, page_dir: &source.directory,
                wpt_root, preloaded: Some(preloaded), opener: Some(opener),
            }.run(&mut frame, &mut self.realm, checkpoint)
        })?;
        frame.finish_loading();
        frame.poll_streamed_stylesheets();
        self.document.renderer.layout_engine().layout(&mut frame.doc, width);
        self.document.doc = frame.doc;
        Ok(Some(modules))
    }

    fn retire(mut self) -> usize {
        self.realm.animations.uninstall(&mut self.document.doc);
        self.realm.uncaught
    }
}

