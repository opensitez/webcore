use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

use baby_js::{
    Context, Control, EvalError, ScopedHost, Value, Vm, VmResult,
    module::{ModuleContents, ModuleError, ModuleGraph, ModulePhase, ModuleRequest, ModuleSource},
};

use crate::{
    dom::api::{ScrollBehavior, ScrollToOptions},
    renderer::Renderer,
    script_replay::{
        FrameDoc, PageScript, ReplayInfo, WindowHost, attach_exception_debugger, check_layout,
        check_layout_active, load_page_script_sources_at, load_script_source_at, replay_page_windows,
        replay_position::{self, ConsoleEntry, JsError, log_console, log_error},
    },
    types::Document,
};

use super::{
    FrameScriptPage, FrameTaskLoader, PageScriptContext, PageScriptEngine,
    ParsedScriptPage, ParserScriptContinuation, ParserScriptSource,
};

#[path = "replay_context_animation.rs"]
mod animation;

#[path = "replay_context_canvas.rs"]
mod canvas;

#[path = "replay_context_font_loading.rs"]
mod font_loading;

#[path = "replay_context_video.rs"]
pub(super) mod video;

#[path = "replay_context_frames.rs"]
mod frames;

#[path = "replay_context_images.rs"]
pub(super) mod images;

#[path = "replay_custom_element_reactions.rs"]
mod custom_elements;

#[path = "replay_popup_hosted_context.rs"]
mod popup_context;

#[path = "replay_context_input.rs"]
mod input;

#[path = "replay_context_module_scripts.rs"]
mod module_scripts;

#[path = "replay_context_paint.rs"]
pub(super) mod paint;

#[path = "replay_context_selection.rs"]
mod selection;

#[path = "replay_context_stylesheets.rs"]
mod stylesheets;

#[path = "replay_context_svg_use.rs"]
mod svg_use;

#[path = "replay_context_view_transition.rs"]
mod view_transition;

const MAX_TASKS: usize = 10_000;
const MAX_JOBS: usize = 10_000;
const TEST_RANDOM_SEED: u64 = 0x5eed_0f_7e57;

/// Runs pages in the same ECMAScript runtime as the standalone BabyJS CLI.
pub struct ContextScriptEngine;

impl PageScriptEngine for ContextScriptEngine {
    fn run_page(&self, page: PageScriptContext<'_, '_>) -> Result<Option<ReplayInfo>, String> {
        replay_page_windows(
            page.html,
            page.document,
            page.renderer,
            page.page_dir,
            page.wpt_root,
            page.frames,
            page.load_frame,
            page.windows,
        )
    }

    fn parse_page_scripts(&self, page: ParserScriptSource<'_>) -> Result<Option<ParsedScriptPage>, String> {
        parse_context_page_scripts(page)
    }

    fn runs_frame_tasks(&self) -> bool {
        true
    }

    fn run_page_with_frame_tasks(
        &self,
        page: PageScriptContext<'_, '_>,
        frame_pages: Vec<FrameScriptPage>,
        loader: &mut FrameTaskLoader<'_>,
    ) -> Result<Option<ReplayInfo>, String> {
        let page_url = page.windows.as_ref().map(|host| host.page_url());
        let document_url = page_url
            .as_deref()
            .and_then(|url| reqwest::Url::parse(url).ok())
            .filter(|url| matches!(url.scheme(), "http" | "https"));
        let scripts = load_page_script_sources_at(
            page.html,
            page.page_dir,
            page.wpt_root,
            document_url.as_ref(),
            |script, path| (script, path),
        )?;
        run_context_script_group(
            page.document,
            page.renderer,
            scripts,
            page.page_dir,
            page.wpt_root,
            page_url,
            true,
            true,
            page.frames,
            frame_pages,
            Some(loader),
            page.windows,
        )
    }
}

struct ContextParserContinuation {
    realm: Realm,
    modules: Vec<(PageScript, Option<PathBuf>)>,
}

impl ParserScriptContinuation for ContextParserContinuation {
    fn finish(
        self: Box<Self>,
        page: PageScriptContext<'_, '_>,
        frame_pages: Vec<FrameScriptPage>,
        loader: &mut FrameTaskLoader<'_>,
    ) -> Result<Option<ReplayInfo>, String> {
        let page_url = page.windows.as_ref().map(|host| host.page_url());
        run_context_script_group_from_realm(
            page.document, page.renderer, self.modules, page.page_dir,
            page.wpt_root, page_url, true, true, page.frames, frame_pages,
            Some(loader), page.windows, Some(self.realm),
        )
    }
}

#[inline(never)]
fn parse_context_page_scripts(page: ParserScriptSource<'_>) -> Result<Option<ParsedScriptPage>, String> {
    use crate::html::tokenizer::Token;
    let tokens = crate::html::tokenizer::tokenize(page.html);
    if page.comparison {
        if tokens.iter().any(|token| matches!(
            token,
            Token::OpenTag { tag, attrs, .. }
                if matches!(tag.as_str(), "iframe" | "frame" | "object" | "embed" | "noscript" | "svg")
                    || attrs.contains_key("onload") || attrs.contains_key("onerror")
                    || tag == "script" && attrs.contains_key("src")
                        && (attrs.contains_key("async") || attrs.contains_key("defer"))
        )) {
            return Ok(None);
        }
    } else if !head_only_inline_classics(&tokens) {
        return Ok(None);
    }
    let (width, height) = page.viewport;
    let mut frame = crate::frame::EngineFrame::new_preparsed_streaming(width, height, page.base_url);
    let (_, checkpoint) = frame.feed_html_until_script(page.html);
    if checkpoint.is_none() {
        return Ok(None);
    }
    page.renderer.prepare_html_load(height);
    let epoch = Instant::now();
    let clock = Rc::new(crate::frame::inset_animation_work_tests::Clock::at(epoch));
    let mut realm = Realm::new(&mut frame.doc, None, None, epoch, clock)
        .map_err(|error| error.to_string())?;
    let page_url = page.page_url.as_str();
    realm.window.set_url(Some(page_url.to_owned()));
    realm.window.set_local_corpus(page.wpt_root);
    {
        let mut runtime = realm.bind(&mut frame.doc, Some(&mut *page.renderer));
        runtime.configure_script_sources(page.page_dir, page.wpt_root, Some(page_url))?;
        if page.harness && let Some(root) = runtime.document.document_element() {
            runtime.document.class_list_add(root, "reftest-wait");
        }
    }
    let mut parser = ParserScriptRun {
        renderer: page.renderer, page_dir: page.page_dir, wpt_root: page.wpt_root,
        preloaded: None, opener: None,
    };
    let modules = parser.run(&mut frame, &mut realm, checkpoint)?;
    frame.finish_loading();
    frame.poll_streamed_stylesheets();
    parser.renderer.layout_engine().layout(&mut frame.doc, width);
    Ok(Some(ParsedScriptPage {
        document: frame.doc,
        continuation: Box::new(ContextParserContinuation { realm, modules }),
    }))
}

struct ParserScriptRun<'a> {
    renderer: &'a mut Renderer,
    page_dir: &'a Path,
    wpt_root: &'a Path,
    preloaded: Option<BTreeMap<usize, PageScript>>,
    opener: Option<&'a mut Context>,
}

impl ParserScriptRun<'_> {
    #[inline(never)]
    fn run(&mut self, frame: &mut crate::frame::EngineFrame, realm: &mut Realm, mut checkpoint: Option<u32>)
        -> Result<Vec<(PageScript, Option<PathBuf>)>, String>
    {
        let mut modules = Vec::new();
        let mut ordinal = 0;
        while let Some(id) = checkpoint {
            if frame.doc.is_connected(id) {
                let kind = frame.doc.get_attribute(id, "type");
                let module = kind.as_deref().is_some_and(|value| value.trim().eq_ignore_ascii_case("module"));
                if module || !frame.doc.has_attribute(id, "nomodule") {
                    let src = frame.doc.get_attribute(id, "src");
                    let source = if let Some(preloaded) = &mut self.preloaded {
                        preloaded.remove(&ordinal).map(|script| (script, None))
                    } else {
                        let text = frame.doc.text_content(id);
                        load_script_source_at(
                            ordinal, kind.as_deref(), src.as_deref(), &text, self.page_dir, self.wpt_root, None,
                        )?
                    };
                    let mut runtime = realm.bind(&mut frame.doc, Some(&mut *self.renderer));
                    runtime.opener_context = self.opener.as_deref_mut();
                    match source {
                        Some((script, path)) if script.module.is_some() => modules.push((script, path)),
                        Some((script, _)) => runtime.run_parser_classic(id, &script.source)?,
                        None if src.as_deref().is_some_and(is_test_driver_source) => {
                            runtime.lifecycle("install-test-driver")?;
                        }
                        None => {}
                    }
                }
            }
            ordinal += 1;
            (_, checkpoint) = frame.feed_html_until_script("");
        }
        Ok(modules)
    }
}

fn head_only_inline_classics(tokens: &[crate::html::tokenizer::Token]) -> bool {
    head_classic_scripts(tokens, false)
}

fn head_classic_scripts(tokens: &[crate::html::tokenizer::Token], allow_external: bool) -> bool {
    use crate::html::{head::html_space_prefix, tokenizer::Token};

    let mut raw = None;
    let mut head_closed = false;
    let mut classic = false;
    for token in tokens {
        match token {
            Token::Doctype(_) | Token::Comment(_) => {}
            Token::Text(text) if raw.is_some() || html_space_prefix(text) == text.len() => {}
            Token::OpenTag { tag, attrs, self_closing }
                if !head_closed && raw.is_none()
                    && !attrs.contains_key("onload") && !attrs.contains_key("onerror") =>
            {
                match tag.as_str() {
                    "html" | "head" | "meta" | "link" => {}
                    "title" | "style" if !*self_closing => raw = Some(tag.as_str()),
                    "script" if !*self_closing
                        && (!attrs.contains_key("src") ||
                            allow_external && !attrs.contains_key("async") && !attrs.contains_key("defer"))
                        && !attrs.contains_key("nomodule")
                        && attrs.get("type").is_none_or(|kind| {
                            let kind = kind.trim();
                            kind.is_empty() || kind.eq_ignore_ascii_case("text/javascript")
                        }) =>
                    {
                        raw = Some("script");
                        classic = true;
                    }
                    _ => return false,
                }
            }
            Token::CloseTag { tag } if raw == Some(tag.as_str()) => raw = None,
            Token::CloseTag { tag } if raw.is_none() && matches!(tag.as_str(), "head" | "html") => {
                head_closed = true;
            }
            _ => return false,
        }
    }
    classic && raw.is_none()
}

fn is_test_driver_source(src: &str) -> bool {
    let path = src.split(['?', '#']).next().unwrap_or(src);
    path.rsplit('/').next() == Some("testdriver.js")
}

pub(crate) fn run_context_scripts(
    document: &mut Document,
    renderer: &mut Renderer,
    scripts: Vec<(PageScript, Option<PathBuf>)>,
    page_dir: &Path,
    wpt_root: &Path,
    page_url: Option<String>,
    paint_frames: bool,
) -> Result<Option<ReplayInfo>, String> {
    run_context_scripts_with_windows(
        document, renderer, scripts, page_dir, wpt_root, page_url, paint_frames, None)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_context_scripts_with_windows(
    document: &mut Document,
    renderer: &mut Renderer,
    scripts: Vec<(PageScript, Option<PathBuf>)>,
    page_dir: &Path,
    wpt_root: &Path,
    page_url: Option<String>,
    paint_frames: bool,
    window_host: Option<&mut dyn WindowHost>,
) -> Result<Option<ReplayInfo>, String> {
    run_context_script_group(
        document,
        renderer,
        scripts,
        page_dir,
        wpt_root,
        page_url,
        paint_frames,
        false,
        &mut Vec::new(),
        Vec::new(),
        None,
        window_host,
    )
}

#[allow(clippy::too_many_arguments)]
fn run_context_script_group(
    document: &mut Document,
    renderer: &mut Renderer,
    scripts: Vec<(PageScript, Option<PathBuf>)>,
    page_dir: &Path,
    wpt_root: &Path,
    page_url: Option<String>,
    paint_frames: bool,
    reftest_bootstrap: bool,
    frame_docs: &mut Vec<FrameDoc>,
    frame_pages: Vec<FrameScriptPage>,
    loader: Option<&mut FrameTaskLoader<'_>>,
    window_host: Option<&mut dyn WindowHost>,
) -> Result<Option<ReplayInfo>, String> {
    run_context_script_group_from_realm(
        document, renderer, scripts, page_dir, wpt_root, page_url, paint_frames,
        reftest_bootstrap, frame_docs, frame_pages, loader, window_host, None,
    )
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn run_context_script_group_from_realm(
    document: &mut Document,
    renderer: &mut Renderer,
    scripts: Vec<(PageScript, Option<PathBuf>)>,
    page_dir: &Path,
    wpt_root: &Path,
    page_url: Option<String>,
    paint_frames: bool,
    reftest_bootstrap: bool,
    frame_docs: &mut Vec<FrameDoc>,
    frame_pages: Vec<FrameScriptPage>,
    mut loader: Option<&mut FrameTaskLoader<'_>>,
    window_host: Option<&mut dyn WindowHost>,
    parser_realm: Option<Realm>,
) -> Result<Option<ReplayInfo>, String> {
    let onload = document
        .body()
        .and_then(|id| document.get_attribute(id, "onload"));
    let svg_onload = document
        .document_element()
        .filter(|id| document.tag_name(*id) == Some("svg"))
        .and_then(|id| document.get_attribute(id, "onload"));
    if parser_realm.is_none() && scripts
        .iter()
        .all(|(script, _)| script.source.trim().is_empty())
        && onload.is_none()
        && svg_onload.is_none()
        && frame_pages.is_empty()
        && !inline_svg_load_targets(document).any(|id| document.has_attribute(id, "onload"))
        && !document.get_elements_by_tag_name("img").into_iter().any(|id| {
            images::has_authored_source(document, id)
                && (document.has_attribute(id, "onload") || document.has_attribute(id, "onerror"))
        })
        && !document.get_elements_by_tag_name("image").into_iter()
            .chain(document.get_elements_by_tag_name("use")).any(|id| {
                svg_resource_source(document, id, "href").is_some()
                    && (document.has_attribute(id, "onload") || document.has_attribute(id, "onerror"))
            })
    {
        return Ok(None);
    }
    let parsed = parser_realm.is_some();
    let mut page_realm = if let Some(realm) = parser_realm {
        PageRealm { realm, document, renderer: Some(renderer) }
    } else {
        PageRealm::new(document, Some(renderer), onload.as_deref(), svg_onload.as_deref())
            .map_err(|error| error.to_string())?
    };
    let mut runtime = page_realm.bind();
    let initially_waiting = runtime.waiting_for_capture();
    runtime.state.paint_frames = paint_frames;
    runtime.state.window.set_url(page_url.clone());
    runtime.state.window.set_local_corpus(wpt_root);
    let has_hosted_navigation = window_host.is_some();
    let mut popups = frames::PopupDriver::new(&mut runtime, window_host);
    let mut children = frames::prepare_children(&mut runtime, frame_docs, frame_pages)?;
    runtime.svg_object_documents = frames::SvgObjectDocuments::new(
        runtime.document, frame_docs, page_url.as_deref(), wpt_root,
    );
    let mut retired_errors = 0;
    frames::with_live_child_scopes(&mut children, || {
        runtime.run_page_scripts_with_parser_mode(scripts, page_dir, wpt_root, page_url, parsed)
    })?;
    if let Some(info) = runtime.forward_root_navigation(&mut popups)? { return Ok(Some(info)); }
    let child_ids: Vec<_> = children.keys().copied().collect();
    for id in child_ids {
        let Some(child) = children.get_mut(&id).filter(|child| child.active_in(runtime.document)) else { continue; };
        child.start_at(&mut runtime, wpt_root)?;
        child.notify_owner_load(&mut runtime);
        frames::with_live_child_scopes(&mut children, || {
            while runtime.dispatch_native_event()? {}
            Ok::<_, String>(())
        })?;
        if runtime.state.tasks.root_navigation.is_some() { break; }
    }
    while runtime.state.tasks.root_navigation.is_none() && frames::navigate_pending(
        &mut runtime,
        &mut children,
        loader.as_deref_mut(),
        wpt_root,
        &mut retired_errors,
    )? {
        frames::with_live_child_scopes(&mut children, || {
            while runtime.dispatch_native_event()? {}
            Ok::<_, String>(())
        })?;
    }
    if let Some(info) = runtime.forward_root_navigation(&mut popups)? { return Ok(Some(info)); }
    frames::with_live_child_scopes(&mut children, || {
        if has_hosted_navigation {
            runtime.inbound_navigation(None)?;
        }
        runtime.lifecycle("load")?;
        if runtime.state.tasks.root_navigation.is_none() && reftest_bootstrap && runtime.waiting_for_capture() {
            runtime.lifecycle("reftest-wait-paints")?;
        }
        Ok::<_, String>(())
    })?;
    if let Some(info) = runtime.forward_root_navigation(&mut popups)? { return Ok(Some(info)); }
    let wait_for_capture = initially_waiting || runtime.waiting_for_capture();
    if children.is_empty() && loader.is_none() && !runtime.state.window.has_popup_support() {
        while runtime.state.tasks.frame_loads.is_empty()
            && (!wait_for_capture || runtime.waiting_for_capture()) && runtime.next_timer()? {}
    }
    if !children.is_empty() || loader.is_some() || runtime.state.window.has_popup_support()
        || !runtime.state.tasks.frame_loads.is_empty()
    {
        frames::run_frame_tasks(
            &mut runtime,
            &mut children,
            wait_for_capture,
            loader,
            wpt_root,
            &mut retired_errors,
            &mut popups,
        )?;
    }
    if let Some(info) = runtime.forward_root_navigation(&mut popups)? { return Ok(Some(info)); }
    if runtime.document.paint_images().is_some() {
        runtime.paint();
    }
    let used_frame_tasks = !children.is_empty();
    let mut child_errors = retired_errors + popups.finish();
    if !children.is_empty() {
        flush_style(runtime.document, runtime.renderer.as_deref_mut());
    }
    runtime.state.window.release_exposed_iframe_documents();
    let mut completed_frames = Vec::with_capacity(children.len());
    for (_, mut child) in children {
        child.sync_environment(runtime.document);
        child_errors += child.uncaught();
        completed_frames.push(child.finish()?);
    }
    let waiting_for_capture = runtime.waiting_for_capture();
    if let Some(worklets) = runtime.document.worklets.as_deref_mut() {
        worklets.paint.replay_modules = runtime.state.paint_worklets.take_oracle_modules();
    }
    let info = ReplayInfo {
        frames: runtime.state.frames,
        uncaught: runtime.state.uncaught + child_errors,
        used_frame_tasks,
        used_scroll: runtime.state.tasks.used_scroll,
        used_shadow: runtime.document.arena.has_shadow_roots(),
        used_canvas: runtime.state.tasks.used_canvas,
        used_highlights: runtime.document.highlights.size() > 0,
        animated: !runtime.document.active_animations.is_empty()
            // Fresh markup would restart canceled or script-timed CSS effects.
            || runtime.document.finished_animations.iter()
                .any(|state| !state.web_animation
                    && (state.is_idle() || state.script_timing || state.has_effect_override()))
            || !runtime.document.transition_states.is_empty()
            || runtime.document.active_view_transition().is_some(),
        screenshot_clock: Some(runtime.now()),
        ..ReplayInfo::default()
    };
    drop(runtime);
    frame_docs.extend(completed_frames);
    if waiting_for_capture {
        return Err("reftest-wait remains set after the page became idle".into());
    }
    Ok(Some(info))
}

fn load_module(
    root: &Path,
    page_dir: &Path,
    referrer: Option<&str>,
    request: &ModuleRequest,
) -> Result<ModuleSource, ModuleError> {
    let load_error = |message| ModuleError::Load {
        module: referrer.unwrap_or("page script").to_string(),
        message,
    };
    let specifier = String::from_utf16(&request.specifier)
        .map_err(|_| load_error("module URL contains an isolated surrogate".into()))?;
    let referrer_path = referrer.map(|id| Path::new(id.strip_prefix("file://").unwrap_or(id)));
    let directory = referrer_path.and_then(Path::parent).unwrap_or(page_dir);
    let specifier_path = specifier.split(['?', '#']).next().unwrap_or(&specifier);
    let path = if let Some(absolute) = specifier_path.strip_prefix("file://") {
        PathBuf::from(absolute)
    } else if let Some(rooted) = specifier_path.strip_prefix('/') {
        root.join(rooted)
    } else if specifier_path.starts_with("./") || specifier_path.starts_with("../") {
        directory.join(specifier_path)
    } else {
        return Err(load_error(format!("unsupported module URL {specifier}")));
    };
    let canonical = path
        .canonicalize()
        .map_err(|error| load_error(error.to_string()))?;
    let suffix = &specifier[specifier_path.len()..];
    if request.phase == ModulePhase::Source {
        return Err(load_error(format!(
            "unsupported source-phase module {specifier}"
        )));
    }
    let text =
        std::fs::read_to_string(&canonical).map_err(|error| load_error(error.to_string()))?;
    let contents = match request.attributes.as_slice() {
        [] => ModuleContents::JavaScript(text),
        [(key, value)]
            if key.iter().copied().eq("type".encode_utf16())
                && value.iter().copied().eq("json".encode_utf16()) =>
        {
            ModuleContents::Json(text)
        }
        _ => {
            return Err(load_error(format!(
                "unsupported import attributes on {specifier}"
            )));
        }
    };
    Ok(ModuleSource {
        id: format!("{}{suffix}", canonical.display()),
        contents,
    })
}

enum TimerCallback {
    Script(Value),
    DocumentVisibility,
}

struct Timer {
    callback: TimerCallback,
    arguments: Vec<Value>,
    animation_frame: bool,
}

#[derive(Clone, Copy)]
enum ScheduledTask {
    Timer(u64),
    ModuleScript(u64),
    PopupReveal(u64),
    PopupLoad(u64),
    Render { time: u64, paint: bool, svg_timing: bool },
}

impl ScheduledTask {
    fn time(self) -> u64 {
        match self {
            Self::Timer(time) | Self::ModuleScript(time) | Self::PopupReveal(time)
                | Self::PopupLoad(time) | Self::Render { time, .. } => time,
        }
    }
}

struct PendingReveal {
    params: Option<crate::dom::view_transition::ViewTransitionParams>,
    deadline: Option<u64>,
}

#[derive(Default)]
struct Tasks {
    parser_write_anchor: Option<u32>,
    current_script: Option<u32>,
    timers: BTreeMap<(u64, u32), Timer>,
    parked_animation_frames: BTreeMap<u32, Timer>,
    time: u64,
    next_id: u32,
    executed: usize,
    animation_observers: bool,
    svg_timing_observers: crate::svg::animation::SvgTimingObservers,
    animation_waits: BTreeSet<usize>,
    view_transitions: view_transition::Transitions,
    used_scroll: bool,
    used_canvas: bool,
    svg_resource_loads: BTreeMap<u32, String>,
    stylesheet_loads: BTreeMap<u32, String>,
    dynamic_modules: Option<Box<module_scripts::DynamicModules>>,
    pending_reveal: Option<PendingReveal>,
    popup_load_pending: bool,
    hosted_svg_uses: svg_use::Loads,
    inline_svg_loads: Vec<u32>,
    html_images: images::HtmlImageLoads,
    pointer: input::Pointer,
    touch: input::TouchInput,
    keyboard: input::Keyboard,
    driver_key_prevented: bool,
    frame_loads: BTreeSet<u32>,
    root_navigation: Option<reqwest::Url>,
    custom_element_reactions: Option<custom_elements::Reactions>,
}

impl Tasks {
    fn next_task_id(&mut self) -> Result<u32, Control<Value>> {
        self.next_id = self.next_id.checked_add(1)
            .ok_or_else(|| Control::Bail("page exhausted its timer IDs".into()))?;
        Ok(self.next_id)
    }

    fn resource_deadline(&self, document: &Document) -> Option<Instant> {
        self.hosted_svg_uses.earliest_deadline().into_iter()
            .chain(self.html_images.earliest_deadline(document, false))
            .chain(self.dynamic_modules.as_deref().and_then(module_scripts::DynamicModules::deadline))
            .min()
    }

    fn park_animation_frames(&mut self) {
        self.parked_animation_frames.extend(self.timers
            .extract_if(.., |_, timer| timer.animation_frame)
            .map(|((_, id), timer)| (id, timer)));
    }

    fn resume_animation_frames(&mut self) {
        let frame_time = self.time.saturating_add(16 - self.time % 16);
        for (id, mut timer) in std::mem::take(&mut self.parked_animation_frames) {
            timer.arguments[0] = Value::Number(frame_time as f64);
            self.timers.insert((frame_time, id), timer);
        }
    }
}

/// JavaScript state for one loaded document. The scheduler borrows its Webcore
/// document and renderer only while driving that realm.
enum RealmContext {
    Standalone(Context),
    Hosted(popup_context::HostedPopupContext),
}

impl RealmContext {
    fn run<T>(
        &mut self, opener: Option<&mut Context>, run: impl FnOnce(&mut Context) -> Result<T, EvalError>,
    ) -> Result<T, EvalError> {
        match self {
            Self::Standalone(context) => run(context),
            Self::Hosted(context) => {
                let opener = opener.ok_or_else(|| EvalError::Unsupported("popup has no active opener VM".into()))?;
                context.run(opener, run)?
            }
        }
    }
}

struct Realm {
    context: RealmContext,
    window: frames::Window,
    host: ScopedHost,
    tasks: Tasks,
    animations: animation::Animations,
    paint_worklets: paint::PaintWorklets,
    font_loading: font_loading::FontLoading,
    advance_lifecycle: Value,
    task: Rc<Cell<&'static str>>,
    epoch: Instant,
    clock: Rc<crate::frame::inset_animation_work_tests::Clock>,
    embedder_scheme: Option<String>,
    paint_frames: bool,
    frames: usize,
    uncaught: usize,
}

struct DocumentRuntime<'a> {
    _color_scheme: Option<crate::css::media_query::EmbeddedImageColorScheme>,
    state: &'a mut Realm,
    document: &'a mut Document,
    renderer: Option<&'a mut Renderer>,
    svg_object_documents: Option<frames::SvgObjectDocuments<'a>>,
    opener_context: Option<&'a mut Context>,
}

impl Realm {
    fn new(
        document: &mut Document,
        onload: Option<&str>,
        svg_onload: Option<&str>,
        epoch: Instant,
        clock: Rc<crate::frame::inset_animation_work_tests::Clock>,
    ) -> Result<Self, EvalError> {
        Self::new_with_context(document, onload, svg_onload, epoch, clock,
            RealmContext::Standalone(Context::new()), None)
    }

    fn new_hosted(
        document: &mut Document, onload: Option<&str>, epoch: Instant,
        clock: Rc<crate::frame::inset_animation_work_tests::Clock>, opener: &mut Context,
    ) -> Result<Self, EvalError> {
        let popup = popup_context::HostedPopupContext::create(opener)?;
        Self::new_with_context(document, onload, None, epoch, clock, RealmContext::Hosted(popup), Some(opener))
    }

    fn new_with_context(
        document: &mut Document, onload: Option<&str>, svg_onload: Option<&str>, epoch: Instant,
        clock: Rc<crate::frame::inset_animation_work_tests::Clock>, mut context: RealmContext,
        opener: Option<&mut Context>,
    ) -> Result<Self, EvalError> {
        let (host, advance_lifecycle, task) = context.run(opener, |context| {
            context.set_math_random_seed(TEST_RANDOM_SEED);
            context.set_wall_time_millis(Some(0));
            let host = ScopedHost::default();
            let initialize = context.eval_ecmascript(include_str!("replay_context_bindings.js"))?;
            let native = host.function(&context, "webcore", 1, "browser");
            let onload = onload.map_or(Value::Null, |value| Value::String(value.into()));
            let svg_onload = svg_onload.map_or(Value::Null, |value| Value::String(value.into()));
            let advance_lifecycle = context.call(&initialize, vec![native.clone(), onload, svg_onload])?;
            let install_fonts = context.eval_ecmascript(include_str!("replay_context_font_loading.js"))?;
            context.call(&install_fonts, vec![native])?;
            let task = Rc::new(Cell::new("script"));
            attach_exception_debugger(context, task.clone());
            if check_layout_active() {
                let check = host.function(&context, "checkLayout", 1, "browser");
                let install = context.eval_ecmascript("(function (native) { globalThis.checkLayout = selector => native('checkLayout', String(selector)); globalThis.setup = callback => { if (typeof callback === 'function') callback(); }; globalThis.done = () => {}; })")?;
                context.call(&install, vec![check])?;
            }
            Ok((host, advance_lifecycle, task))
        })?;
        let mut animations = animation::Animations::default();
        animations.install(document, epoch);
        Ok(Self {
            context,
            window: frames::Window::default(),
            host,
            tasks: Tasks::default(),
            animations,
            paint_worklets: paint::PaintWorklets::default(),
            font_loading: font_loading::FontLoading::default(),
            advance_lifecycle,
            task,
            epoch,
            clock,
            embedder_scheme: None,
            paint_frames: false,
            frames: 0,
            uncaught: 0,
        })
    }

    fn hosted_global(&mut self, parent: &mut Context) -> Result<Value, String> {
        self.context.run(Some(parent), |context| {
            context.get_global("globalThis")
                .ok_or_else(|| EvalError::Unsupported("missing child global".into()))
        }).map_err(|error| error.to_string())
    }

    // A root script can access the child through native frame Document wrappers
    // while child script is callable. Borrow the frame only during dispatch.
    fn with_lazy_frame_dispatch<T>(&mut self, frame: &RefCell<FrameDoc>, run: impl FnOnce() -> T) -> T {
        let now = self.epoch + Duration::from_millis(self.tasks.time);
        let lifecycle = &self.advance_lifecycle;
        let tasks = RefCell::new(&mut self.tasks);
        let animations = RefCell::new(&mut self.animations);
        let paint_worklets = RefCell::new(&mut self.paint_worklets);
        let font_loading = RefCell::new(&mut self.font_loading);
        let window = &self.window;
        let scheme = self.embedder_scheme.as_deref();
        self.host.with_dispatch(|context, _, _, args| {
            let _scheme = scheme.map(crate::css::enter_embedded_image_color_scheme);
            let value = {
                let mut frame = frame.try_borrow_mut()
                    .map_err(|_| Control::Bail("child document is already borrowed".into()))?;
                let FrameDoc { doc, renderer, .. } = &mut *frame;
                browser_call(context, &RefCell::new(doc), &RefCell::new(Some(renderer)),
                    &tasks, &animations, &paint_worklets, &font_loading, &RefCell::new(None), window, now, args)?
            };
            let reactions = tasks.borrow().custom_element_reactions.clone();
            if let Some(reactions) = reactions {
                reactions.deliver(context, lifecycle)?;
            }
            Ok(value)
        }, run)
    }

    fn bind<'a>(
        &'a mut self,
        document: &'a mut Document,
        renderer: Option<&'a mut Renderer>,
    ) -> DocumentRuntime<'a> {
        DocumentRuntime {
            _color_scheme: self
                .embedder_scheme
                .as_deref()
                .map(crate::css::enter_embedded_image_color_scheme),
            state: self,
            document,
            renderer,
            svg_object_documents: None,
            opener_context: None,
        }
    }
}

struct PageRealm<'a> {
    realm: Realm,
    document: &'a mut Document,
    renderer: Option<&'a mut Renderer>,
}

impl<'a> PageRealm<'a> {
    fn new(
        document: &'a mut Document,
        renderer: Option<&'a mut Renderer>,
        onload: Option<&str>,
        svg_onload: Option<&str>,
    ) -> Result<Self, EvalError> {
        let epoch = Instant::now();
        let clock = Rc::new(crate::frame::inset_animation_work_tests::Clock::at(epoch));
        let realm = Realm::new(document, onload, svg_onload, epoch, clock)?;
        Ok(Self {
            realm,
            document,
            renderer,
        })
    }

    fn bind(&mut self) -> DocumentRuntime<'_> {
        self.realm.bind(self.document, self.renderer.as_deref_mut())
    }
}

impl Drop for PageRealm<'_> {
    fn drop(&mut self) {
        self.realm.animations.uninstall(self.document);
    }
}

impl DocumentRuntime<'_> {
    fn now(&self) -> Instant {
        self.state.epoch + Duration::from_millis(self.state.tasks.time)
    }

    fn waiting_for_capture(&self) -> bool {
        self.document
            .document_element()
            .is_some_and(|id| self.document.class_list_contains(id, "reftest-wait"))
    }

    fn paint(&mut self) {
        if !self.state.paint_frames || self.state.window.is_popup() && !self.popup_may_reveal() {
            return;
        }
        let Some(renderer) = self.renderer.as_deref_mut() else {
            return;
        };
        let width = self.document.viewport_w.ceil().clamp(1.0, 4096.0) as u32;
        let height = self.document.viewport_h.ceil().clamp(1.0, 4096.0) as u32;
        let Some(mut pixmap) = tiny_skia::Pixmap::new(width, height) else {
            return;
        };
        self.state.paint_worklets.render(self.document, renderer, &mut pixmap);
        self.state.frames += 1;
    }

    fn enter<T>(&mut self, run: impl FnOnce(&mut Context) -> Result<T, EvalError>) -> Result<T, EvalError> {
        let time = self.state.tasks.time;
        self.with_dispatch(|context, opener| context.run(opener, |context| {
            context.set_wall_time_millis(Some(i64::try_from(time).unwrap_or(i64::MAX)));
            run(context)
        }))
    }

    fn with_popup_opener<T>(&mut self, action: impl FnOnce(&mut Context) -> Result<T, String>) -> Result<T, String> {
        self.with_dispatch(|context, _| match context {
            RealmContext::Standalone(context) => action(context),
            RealmContext::Hosted(_) => Err("an auxiliary realm cannot create a hosted realm".into()),
        })
    }

    fn with_dispatch<T>(
        &mut self, run: impl FnOnce(&mut RealmContext, Option<&mut Context>) -> T,
    ) -> T {
        let now = self.now();
        let lifecycle = &self.state.advance_lifecycle;
        let document = RefCell::new(&mut *self.document);
        let renderer = RefCell::new(self.renderer.as_deref_mut());
        let tasks = RefCell::new(&mut self.state.tasks);
        let animations = RefCell::new(&mut self.state.animations);
        let paint_worklets = RefCell::new(&mut self.state.paint_worklets);
        let font_loading = RefCell::new(&mut self.state.font_loading);
        let svg_object_documents = RefCell::new(self.svg_object_documents.as_mut());
        let window = &self.state.window;
        self.state.host.with_dispatch(
            |context, _, _, args| {
                let value = browser_call(
                    context,
                    &document,
                    &renderer,
                    &tasks,
                    &animations,
                    &paint_worklets,
                    &font_loading,
                    &svg_object_documents,
                    window,
                    now,
                    args,
                )?;
                let reactions = tasks.borrow().custom_element_reactions.clone();
                if let Some(reactions) = reactions {
                    reactions.deliver(context, lifecycle)?;
                }
                Ok(value)
            },
            || run(&mut self.state.context, self.opener_context.as_deref_mut()),
        )
    }

    fn configure_script_sources(
        &mut self,
        page_dir: &Path,
        wpt_root: &Path,
        page_url: Option<&str>,
    ) -> Result<(), String> {
        let root = wpt_root.to_path_buf();
        let module_dir = page_dir.to_path_buf();
        self.enter(|context| {
            context.set_module_loader(move |referrer: Option<&str>, request: &ModuleRequest| {
                load_module(&root, &module_dir, referrer, request)
            });
            if let Some(url) = page_url {
                context.set_script_module_referrer(url);
            }
            Ok(())
        }).map_err(|error| error.to_string())?;
        self.state.paint_worklets.set_base(wpt_root, page_dir);
        self.state.font_loading.set_base(wpt_root, page_dir, page_url);
        Ok(())
    }

    fn run_page_scripts(
        &mut self,
        scripts: Vec<(PageScript, Option<PathBuf>)>,
        page_dir: &Path,
        wpt_root: &Path,
        page_url: Option<String>,
    ) -> Result<(), String> {
        self.run_page_scripts_with_parser_mode(scripts, page_dir, wpt_root, page_url, false)
    }

    fn run_page_scripts_with_parser_mode(
        &mut self,
        scripts: Vec<(PageScript, Option<PathBuf>)>,
        page_dir: &Path,
        wpt_root: &Path,
        page_url: Option<String>,
        parsed: bool,
    ) -> Result<(), String> {
        if self.state.tasks.root_navigation.is_some() { return Ok(()); }
        if !parsed {
            self.configure_script_sources(page_dir, wpt_root, page_url.as_deref())?;
        }
        let initial_svg_resources = self.document.get_elements_by_tag_name("image").into_iter()
            .chain(self.document.get_elements_by_tag_name("use"))
            .filter_map(|id| svg_resource_source(self.document, id, "href").map(|source| (id, source)));
        self.state.tasks.svg_resource_loads.extend(initial_svg_resources);
        self.state.tasks.inline_svg_loads.extend(inline_svg_load_targets(self.document));
        self.state.tasks.html_images.queue_authored_images(self.document);
        self.paint();
        if !parsed && self
            .document
            .query_selector_all("script[src]")
            .into_iter()
            .any(|id| {
                self.document.get_attribute(id, "src").as_deref().is_some_and(is_test_driver_source)
            })
        {
            self.lifecycle("install-test-driver")?;
        }

        let mut parser_write_anchors = BTreeMap::new();
        if scripts.iter().any(|(script, _)| script.source.contains("document.write")) {
            for marker in self.document.query_selector_all("span[data-wc-script]") {
                if let Some(ordinal) = self.document.get_attribute(marker, "data-wc-script")
                    .and_then(|value| value.parse::<usize>().ok())
                {
                    parser_write_anchors.insert(ordinal, marker);
                }
            }
        }
        for (script, _) in scripts.iter().filter(|(script, _)| script.module.is_none()) {
            let marker = parser_write_anchors.remove(&script.ordinal);
            self.state.tasks.parser_write_anchor = marker;
            let result = self.eval(&script.source);
            self.state.tasks.parser_write_anchor = None;
            if let Some(marker) = marker { self.document.remove(marker); }
            self.report(result, "script")?;
            self.checkpoint()?;
            if self.state.tasks.root_navigation.is_some() { break; }
        }
        for marker in parser_write_anchors.into_values() { self.document.remove(marker); }
        if self.state.tasks.root_navigation.is_some() { return Ok(()); }
        self.lifecycle("interactive")?;
        for (script, path) in scripts.iter().filter(|(script, _)| script.module.is_some()) {
            let base = script.module.as_ref().expect("module source");
            let id = path.as_ref().map_or_else(
                || {
                    base.dir
                        .join(format!(".webcore-inline-module-{}", script.ordinal))
                },
                |path| path.canonicalize().unwrap_or_else(|_| path.clone()),
            );
            let source = ModuleSource {
                id: id.to_string_lossy().into_owned(),
                contents: ModuleContents::JavaScript(script.source.clone()),
            };
            match ModuleGraph::link(source, |referrer, request| load_module(wpt_root, page_dir, Some(referrer), request)) {
                Ok(graph) => self.module(&graph)?,
                Err(error) => {
                    self.record_error("module script", Some("SyntaxError"), error.to_string())
                }
            }
            if self.state.tasks.root_navigation.is_some() { return Ok(()); }
        }
        self.lifecycle("DOMContentLoaded")
    }

    fn forward_root_navigation(&mut self, windows: &mut frames::PopupDriver<'_>) -> Result<Option<ReplayInfo>, String> {
        let Some(url) = self.state.tasks.root_navigation.take() else { return Ok(None); };
        if !windows.forward_root_navigation(url) {
            return Err("top-level navigation is unavailable in this replay host".into());
        }
        Ok(Some(ReplayInfo { frames: self.state.frames, uncaught: self.state.uncaught, ..Default::default() }))
    }

    fn eval(&mut self, source: &str) -> Result<Value, EvalError> {
        self.state.task.set("script");
        self.enter(|context| context.eval_ecmascript(source))
    }

    #[inline(never)]
    fn run_parser_classic(&mut self, node: u32, source: &str) -> Result<(), String> {
        let previous = self.state.tasks.current_script.replace(node);
        let result = self.eval(source);
        let result = self.report(result, "script").and_then(|()| self.checkpoint());
        self.state.tasks.current_script = previous;
        result
    }

    fn checkpoint(&mut self) -> Result<(), String> {
        for _ in 0..MAX_JOBS {
            self.state.task.set("microtask");
            let result = self.with_dispatch(|context, opener| {
                if let Some(opener) = opener { opener.run_jobs(1) }
                else { context.run(None, |context| context.run_jobs(1)) }
            });
            if matches!(result, Ok(0)) {
                return Ok(());
            }
            self.report(result, "microtask")?;
        }
        Err("page exceeded its microtask budget".into())
    }

    fn lifecycle(&mut self, phase: &'static str) -> Result<(), String> {
        if phase == "load" {
            for _ in 0..MAX_TASKS {
                if self.state.tasks.stylesheet_loads.is_empty() { break; }
                self.load_stylesheets();
                while self.dispatch_native_event()? {}
            }
            if !self.state.tasks.stylesheet_loads.is_empty() {
                return Err("page exceeded its stylesheet task budget".into());
            }
            if !self.state.tasks.svg_resource_loads.is_empty() {
                self.load_svg_resources();
                while self.dispatch_native_event()? {}
            }
            while let Some(deadline) = self.svg_use_deadline() {
                self.wait_for_resource(deadline, None);
                self.load_svg_resources();
                while self.dispatch_native_event()? {}
            }
            for svg in std::mem::take(&mut self.state.tasks.inline_svg_loads) {
                if self.document.is_connected(svg) {
                    let mut event = crate::dom::events::DomEvent::new("load", svg);
                    self.document.dispatch_dom_event(&mut event);
                    while self.dispatch_native_event()? {}
                }
            }
            while self.state.tasks.html_images.has_eager_request(self.document) {
                self.load_html_images(true);
                while self.dispatch_native_event()? {}
                if let Some(deadline) = self.state.tasks.html_images.earliest_deadline(self.document, true) {
                    self.wait_for_resource(deadline, None);
                }
            }
        }
        self.state.task.set(phase);
        let callback = self.state.advance_lifecycle.clone();
        let result =
            self.enter(|context| context.call(&callback, vec![Value::String(phase.into())]));
        self.report(result, phase)?;
        self.checkpoint()
    }

    fn notify_frame_load(&mut self, frame: u32) {
        let mut event = crate::dom::events::DomEvent::new("load", frame);
        self.document.dispatch_dom_event(&mut event);
    }

    fn sample_animations(&mut self) {
        let now = self.now();
        self.state.animations.restore_keyframes(self.document);
        flush_style(self.document, self.renderer.as_deref_mut());
        self.state.animations.restore_keyframes(self.document);
        if self.state.animations.sample(self.document, now) {
            flush_style(self.document, self.renderer.as_deref_mut());
            self.state.animations.restore_keyframes(self.document);
        }
        self.document.tick_smooth_scrolls(now);
        self.load_stylesheets();
        self.load_svg_resources();
        self.load_html_images(false);
        self.document.report_media_query_changes();
        if let Some(renderer) = self.renderer.as_deref_mut() {
            renderer.invalidate_horizontal_input_scrolls(self.document,
                self.document.pending_horizontal_input_scrolls());
        }
        self.document.run_scroll_steps();
        self.document.run_queued_tasks_with_details_events(|event| self.state.animations.observe_dom_event(event));
    }

    #[inline(never)]
    fn load_stylesheets(&mut self) {
        for (owner, requested) in std::mem::take(&mut self.state.tasks.stylesheet_loads) {
            if self.document.connected_stylesheet_link_url(owner).as_deref() != Some(requested.as_str()) {
                continue;
            }
            let (root, origin) = self.state.window.stylesheet_resource_scope();
            let response = stylesheets::load(&requested, root, origin);
            let kind = if response.is_some() { "load" } else { "error" };
            if self.document.complete_dynamic_stylesheet_link(owner, &requested, response) {
                let mut event = crate::dom::events::DomEvent::new(kind, owner);
                self.document.dispatch_dom_event(&mut event);
            }
        }
    }

    fn load_html_images(&mut self, before_window_load: bool) {
        let detached = self.state.tasks.html_images.complete_pending(self.document, self.renderer.as_deref_mut(),
            self.state.window.url(), before_window_load);
        for event in detached {
            self.state.animations.observe_dom_event(&event);
        }
    }

    fn load_svg_resources(&mut self) {
        self.complete_hosted_svg_uses();
        for (image, source) in std::mem::take(&mut self.state.tasks.svg_resource_loads) {
            if self.document.tag_name(image) == Some("use") {
                self.load_svg_use(image, &source);
                continue;
            }
            let mut owner = image;
            while owner != 0
                && self
                    .document
                    .get_node(owner)
                    .is_none_or(|node| node.svg_document.is_none())
            {
                owner = self.document.parent_node(owner);
            }
            let attached = self.document.get_node(owner)
                .and_then(|node| node.svg_document.as_deref())
                .is_some_and(|svg| svg.external_images.contains_key(&source));
            let loaded = attached || {
                let base = &self.document.base_url;
                let resolved = crate::images::resolve_url(&source, base);
                // Let the native loader resolve and decode files and data URLs.
                // The file-based test host does not initiate a network transfer.
                let decoded = if resolved.starts_with("data:") || !resolved.contains("://") {
                    crate::cached_decoded_image_ready(&resolved)
                        .or_else(|| crate::images::load_decoded_image_from_src(&source, base))
                } else {
                    None
                };
                let base = base.clone();
                decoded.is_some_and(|decoded| {
                    let Some(node) = self.document.find_webcore_mut(owner) else { return false };
                    let Some(svg) = node.svg_document.as_deref_mut() else { return false };
                    let attached = svg.attach_external_resource(&resolved, &base, decoded);
                    if attached { node.layout.paint_dirty = true; }
                    attached
                })
            };
            let kind = if loaded { "load" } else { "error" };
            let mut event = crate::dom::events::DomEvent::new(kind, image);
            self.document.dispatch_dom_event(&mut event);
        }
    }

    fn load_svg_use(&mut self, id: u32, href: &str) {
        let Some(source) = current_svg_use_source(self.document, id, href) else { return; };
        if let Some(url) = reqwest::Url::parse(&source.url).ok().filter(crate::replay_runner::is_wpt_http_url) {
            if self.state.window.svg_use_origin().is_some_and(|origin| origin == url.origin().ascii_serialization()) {
                self.state.tasks.hosted_svg_uses.enqueue(id, source, url, self.state.window.resource_wakeup());
            } else {
                self.dispatch_svg_use_completion(id, false);
            }
            return;
        }
        if source.url.contains("://") { return; }
        let Some(svg) = self.document.get_node(source.owner).and_then(|node| node.svg_document.as_deref())
            else { return; };
        let mut loaded = svg.external_documents.contains_key(&source.url);
        if !loaded && svg.pending_external_uses(&source.base).contains(&source.url) {
            let decoded = crate::cached_decoded_image_ready(&source.url)
                .or_else(|| crate::images::load_decoded_image_from_src(&source.url, ""));
            loaded = decoded.is_some_and(|decoded| {
                let decoded = crate::attach_nested_svg_references(decoded, &source.url, None);
                let crate::images::DecodedImage::SvgDocument(ref document, _, _) = decoded
                    else { return false };
                crate::images::cache::publish_decoded_image(&source.url, decoded.clone());
                self.attach_loaded_svg_use(&source, document.clone()).is_some()
            });
        }
        self.dispatch_svg_use_completion(id, loaded);
    }

    fn complete_hosted_svg_uses(&mut self) {
        let completed = self.state.tasks.hosted_svg_uses.poll(|node| self.document.is_connected(node));
        for svg_use::Completion { element, source, document } in completed {
            if current_svg_use_source(self.document, element, &source.href).as_ref() != Some(&source) { continue; }
            let damage = document.and_then(|document| self.attach_loaded_svg_use(&source, document));
            if let (Some(rect), Some(renderer)) = (damage, self.renderer.as_deref_mut()) {
                renderer.invalidate_resource_paint_rects(&[rect]);
            }
            self.dispatch_svg_use_completion(element, damage.is_some());
        }
    }

    fn attach_loaded_svg_use(&mut self, source: &svg_use::Source,
        document: std::sync::Arc<crate::svg::SvgDocument>) -> Option<crate::types::Rect>
    {
        let node = self.document.find_webcore_mut(source.owner)?;
        let svg = node.svg_document.as_deref_mut()?;
        if !svg.attach_external_use(&source.url, &source.base, document) { return None; }
        node.layout.paint_dirty = true;
        Some(node.layout.border_rect)
    }

    fn dispatch_svg_use_completion(&mut self, id: u32, loaded: bool) {
        let mut event = crate::dom::events::DomEvent::new(if loaded { "load" } else { "error" }, id);
        event.bubbles = !loaded;
        self.document.dispatch_dom_event(&mut event);
    }

    fn svg_use_deadline(&self) -> Option<Instant> {
        self.state.tasks.hosted_svg_uses.earliest_deadline()
    }

    fn wait_for_resource(&self, deadline: Instant, next_virtual: Option<u64>) -> bool {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let next = next_virtual.map(|time| Duration::from_millis(time.saturating_sub(self.state.tasks.time)));
        if next == Some(Duration::ZERO) { return false; }
        let wait = next.map_or(remaining, |next| next.min(remaining));
        self.state.window.wait_for_resource_wakeup(wait) || next.is_none_or(|next| remaining <= next)
    }

    fn dispatch_native_event(&mut self) -> Result<bool, String> {
        self.state.animations.dispatch_pending_events(self.document);
        let mut keyboard_default = None;
        let event = match self.state.animations.pop_event(self.document) {
            Some(event) => Some(event),
            None => {
                if self.state.tasks.pointer.motion_waits_for_capture_events() {
                    flush_style(self.document, self.renderer.as_deref_mut());
                    self.state.tasks.pointer.resume_motion_after_capture(self.document);
                    return Ok(true);
                }
                let Some(event) = self.state.tasks.keyboard.next_event() else { return Ok(false) };
                flush_style(self.document, self.renderer.as_deref_mut());
                self.state.tasks.driver_key_prevented = false;
                keyboard_default = self.document.dispatch_keyboard_event(event);
                self.state.animations.pop_event(self.document)
            }
        };
        if self.state.tasks.executed >= MAX_TASKS {
            return Err("page exceeded its task budget".into());
        }
        self.state.tasks.executed += 1;
        self.state.task.set("event listener");
        let handler = self.state.advance_lifecycle.clone();
        if let Some(event) = event {
            let captured_mouse_up = event.is_native_mouse_up();
            let event = event.json();
            let result = self.enter(|context| {
                context.call(&handler, vec![Value::String("native-event".into()), Value::String(event.into())])
            });
            self.report(result, "event listener")?;
            if captured_mouse_up {
                self.document.complete_captured_pointer_up(false, false, false, false);
            }
        }
        if let Some((handled, mut defaults)) = keyboard_default {
            defaults.default_prevented |= self.state.tasks.driver_key_prevented;
            if !defaults.default_prevented && defaults.event_type == crate::dom::HtmlEventType::KeyDown
                && defaults.key_code == 9
            {
                if defaults.shift_key { self.document.focus_prev(); }
                else { self.document.focus_next(); }
            } else {
                self.document.process_keyboard_defaults_with_native_navigation(defaults, handled, &mut |_, _, _| false);
            }
        }
        self.checkpoint()?;
        Ok(true)
    }

    fn resolve_animation_promises(&mut self) -> Result<bool, String> {
        if self.state.tasks.animation_waits.is_empty() {
            return Ok(false);
        }
        let now = self.now();
        let done: Vec<_> = self
            .state
            .tasks
            .animation_waits
            .iter()
            .copied()
            .filter(|&id| {
                matches!(
                    self.state.animations.property(self.document, id, "playState", now),
                    Value::String(state) if &*state == "finished"
                )
            })
            .collect();
        if done.is_empty() {
            return Ok(false);
        }
        for id in done {
            self.state.tasks.animation_waits.remove(&id);
            self.state.task.set("animation finished");
            let handler = self.state.advance_lifecycle.clone();
            let result = self.enter(|context| {
                context.call(
                    &handler,
                    vec![
                        Value::String("animation-finished".into()),
                        Value::Number(id as f64),
                    ],
                )
            });
            self.report(result, "animation finished")?;
        }
        self.checkpoint()?;
        Ok(true)
    }

    fn advance_clock(&mut self, time: u64) {
        self.state.tasks.time = time;
        if let RealmContext::Standalone(context) = &mut self.state.context {
            context.set_wall_time_millis(Some(i64::try_from(time).unwrap_or(i64::MAX)));
        }
        self.state.clock.set(self.now());
    }

    fn next_timer(&mut self) -> Result<bool, String> {
        if self.state.tasks.root_navigation.is_some() { return Ok(false); }
        self.sample_animations();
        if self.resolve_animation_promises()? || self.dispatch_native_event()? {
            return Ok(true);
        }
        // This method also drives standalone modules, which can post to self.
        if let Some(message) = self.state.window.take_own_message() {
            self.dispatch_message(message)?;
            return Ok(true);
        }
        let next = self.next_scheduled(self.waiting_for_capture());
        if let Some(deadline) = self.state.tasks.resource_deadline(self.document)
            && self.wait_for_resource(deadline, next.map(ScheduledTask::time))
        {
            return Ok(true);
        }
        let Some(task) = next else { return Ok(false); };
        self.run_scheduled(task)?;
        Ok(true)
    }

    fn next_scheduled(&mut self, capture_pending: bool) -> Option<ScheduledTask> {
        let tasks = &mut self.state.tasks;
        if tasks.dynamic_modules.as_deref_mut().is_some_and(module_scripts::DynamicModules::collect_ready) {
            return Some(ScheduledTask::ModuleScript(tasks.time));
        }
        if tasks.pending_reveal.is_none() && tasks.popup_load_pending && !self.module_scripts_delay_load() {
            return Some(ScheduledTask::PopupLoad(self.state.tasks.time));
        }
        let pending_reveal = self.next_popup_reveal_time();
        let blocked = self.state.tasks.pending_reveal.is_some() && pending_reveal.is_none();
        if blocked {
            self.state.tasks.park_animation_frames();
        } else if !self.state.tasks.parked_animation_frames.is_empty()
            && !self.document.rendering_suppressed_for_view_transition()
        {
            self.state.tasks.resume_animation_frames();
        }
        let timer_time = self
            .state
            .tasks
            .timers
            .first_key_value()
            .map(|((time, _), _)| *time);
        let animation_time = self
            .state
            .tasks
            .animation_observers
            .then(|| animation::next_sample(self.document, self.now()))
            .flatten()
            .into_iter()
            .chain(self.state.animations.next_completion(
                self.document,
                self.state.tasks.animation_waits.iter().copied(),
                self.now(),
            ))
            .min()
            .map(|delay| self.state.tasks.time.saturating_add(delay));
        let scroll_time = (!self.document.smooth_scrolls.is_empty()).then(|| {
            self.state
                .tasks
                .time
                .saturating_add(16 - self.state.tasks.time % 16)
        });
        let transition_time = self.next_view_transition_render();
        let svg_time = capture_pending.then(|| crate::svg::animation::svg_timing_deadline(
            self.document, &self.state.tasks.svg_timing_observers))
            .flatten().and_then(|deadline| {
                let delta = deadline.saturating_duration_since(self.state.epoch);
                // Replay has a whole-millisecond clock. Keep progress when
                // a positive SVG interval rounds to the current tick.
                u64::try_from(delta.as_nanos().div_ceil(1_000_000)).ok()
                    .map(|time| time.max(self.state.tasks.time.saturating_add(1)))
            });
        let rendering_time = animation_time
            .into_iter()
            .chain(scroll_time)
            .chain(transition_time)
            .chain(svg_time)
            .min();
        if let Some(reveal_time) = pending_reveal
            && timer_time.is_none_or(|timer| reveal_time <= timer)
            && rendering_time.is_none_or(|render| reveal_time <= render)
        {
            return Some(ScheduledTask::PopupReveal(reveal_time));
        }
        let rendering_time = rendering_time.filter(|_| !blocked);
        if let Some(time) =
            rendering_time.filter(|time| timer_time.is_none_or(|timer| *time < timer))
        {
            Some(ScheduledTask::Render {
                time,
                paint: scroll_time == Some(time) || transition_time == Some(time),
                svg_timing: svg_time == Some(time),
            })
        } else {
            timer_time.map(ScheduledTask::Timer)
        }
    }

    #[inline(never)]
    fn sample_svg_timing(&mut self) {
        let now = self.now();
        let (_, _, damage) = crate::svg::animation::tick_svg_document_animations_in_band(self.document, now, None);
        if !damage.is_empty() && let Some(renderer) = self.renderer.as_deref_mut() {
            renderer.invalidate_resource_paint_rects(&damage);
        }
    }

    fn run_scheduled(&mut self, task: ScheduledTask) -> Result<(), String> {
        if self.state.tasks.executed >= MAX_TASKS {
            return Err("page exceeded its task budget".into());
        }
        self.state.tasks.executed += 1;
        self.advance_clock(task.time().max(self.state.tasks.time));
        match task {
            ScheduledTask::ModuleScript(_) => return self.run_dynamic_module(),
            ScheduledTask::PopupReveal(_) => {
                let pending = self.state.tasks.pending_reveal.take().expect("pending popup reveal task");
                self.inbound_navigation(pending.params)?;
                self.render_view_transitions()?;
                self.paint();
                return Ok(());
            }
            ScheduledTask::PopupLoad(_) => {
                self.state.tasks.popup_load_pending = false;
                self.lifecycle("load")?;
                return self.lifecycle("pageshow");
            }
            _ => {}
        }
        if let ScheduledTask::Render { paint, svg_timing, .. } = task {
            self.state.window.set_timeline_time(self.state.tasks.time);
            if svg_timing {
                self.sample_svg_timing();
            }
            if paint {
                self.sample_animations();
            }
            self.render_view_transitions()?;
            if paint {
                self.paint();
            }
            return Ok(());
        }
        let Some((_, timer)) = self.state.tasks.timers.pop_first() else {
            unreachable!("scheduled timer is still pending");
        };
        replay_position::set_round(self.state.tasks.executed as u64);
        let callback = match timer.callback {
            TimerCallback::Script(callback) => callback,
            TimerCallback::DocumentVisibility => {
                if self.document.document_hidden() && let Some(reveal) = &mut self.state.tasks.pending_reveal {
                    reveal.params = None;
                }
                if let Some(end) = self.document.process_view_transition_visibility_change() {
                    self.end_view_transition(end)?;
                }
                return Ok(());
            }
        };
        if timer.animation_frame {
            self.state.window.set_timeline_time(self.state.tasks.time);
            self.sample_animations();
            self.resolve_animation_promises()?;
            while self.dispatch_native_event()? {}
        }
        let task = if timer.animation_frame {
            "animation frame"
        } else {
            "timer"
        };
        self.state.task.set(task);
        let result = self.enter(|context| {
            let receiver = context.get_global("globalThis").unwrap_or(Value::Undefined);
            context.call_with_receiver(&callback, receiver, timer.arguments)
        });
        self.report(result, task)?;
        self.checkpoint()?;
        if timer.animation_frame {
            let later_frame_callback = self
                .state
                .tasks
                .timers
                .range((self.state.tasks.time, 0)..=(self.state.tasks.time, u32::MAX))
                .any(|(_, timer)| timer.animation_frame);
            if !later_frame_callback {
                self.render_view_transitions()?;
            }
            self.paint();
        }
        Ok(())
    }

    fn module_scripts_delay_load(&self) -> bool {
        self.state.tasks.dynamic_modules.as_deref().is_some_and(module_scripts::DynamicModules::delays_load)
    }

    fn popup_may_reveal(&self) -> bool {
        !self.document.document_hidden() &&
            !self.state.tasks.dynamic_modules.as_deref().is_some_and(module_scripts::DynamicModules::blocks_rendering)
    }

    fn next_popup_reveal_time(&mut self) -> Option<u64> {
        let can_reveal = self.popup_may_reveal();
        let now = self.state.tasks.time;
        let pending = self.state.tasks.pending_reveal.as_mut()?;
        if !can_reveal {
            pending.deadline = None;
            return None;
        }
        Some(*pending.deadline.get_or_insert_with(|| now.saturating_add(16 - now % 16)))
    }

    fn finish_or_hold_popup_start(&mut self,
        params: Option<crate::dom::view_transition::ViewTransitionParams>,
    ) -> Result<(), String> {
        if !self.popup_may_reveal() {
            let params = if self.document.document_hidden() { None } else { params };
            self.state.tasks.pending_reveal = Some(PendingReveal { params, deadline: None });
            self.state.tasks.popup_load_pending = true;
            return Ok(());
        }
        self.inbound_navigation(params)?;
        if self.module_scripts_delay_load() {
            self.state.tasks.popup_load_pending = true;
            return Ok(());
        }
        self.lifecycle("load")?;
        self.lifecycle("pageshow")
    }

    #[inline(never)]
    fn run_dynamic_module(&mut self) -> Result<(), String> {
        let tasks = self.state.tasks.dynamic_modules.as_deref_mut().expect("scheduled module script task");
        if let Some((_, completion)) = tasks.pop_completed() {
            return self.report(completion.map_err(EvalError::Exception), "module script");
        }
        let Some((element, external, sources)) = tasks.pop_ready() else { return Ok(()) };
        let Some(graph) = sources.and_then(|source| source.link().ok()) else {
            let mut event = crate::dom::events::DomEvent::new("error", element);
            self.document.dispatch_dom_event(&mut event);
            return Ok(());
        };
        self.state.task.set("module script");
        let evaluation = self.enter(|context| context.evaluate_module_async(&graph));
        match evaluation {
            Ok(evaluation) => self.state.tasks.dynamic_modules.as_deref_mut()
                .expect("module script state").begin_evaluation(element, evaluation.completion),
            Err(error) => self.report::<()>(Err(error), "module script")?,
        }
        self.checkpoint()?;
        if external {
            let mut event = crate::dom::events::DomEvent::new("load", element);
            self.document.dispatch_dom_event(&mut event);
        }
        Ok(())
    }

    fn module(&mut self, graph: &ModuleGraph) -> Result<(), String> {
        self.state.task.set("module script");
        let result = self.enter(|context| context.evaluate_module_async(graph));
        let evaluation = match result {
            Ok(value) => value,
            Err(error) => return self.report::<()>(Err(error), "module script"),
        };
        self.checkpoint()?;
        loop {
            match evaluation.completion.result() {
                Some(result) => {
                    return self.report(result.map_err(EvalError::Exception), "module script");
                }
                None if !self.next_timer()? => return Err("module promise did not settle".into()),
                None => {}
            }
        }
    }

    fn record_error(&mut self, task: &str, kind: Option<&str>, message: String) {
        self.state.uncaught += 1;
        log_error(JsError {
            kind: kind.map(str::to_owned),
            message,
            at: None,
            task: task.to_owned(),
        });
    }

    fn report<T>(&mut self, result: Result<T, EvalError>, task: &str) -> Result<(), String> {
        match result {
            Ok(_) => {}
            Err(EvalError::Exception(value)) => self.record_error(task, None, value.to_string()),
            Err(EvalError::Syntax(message)) => {
                self.record_error(task, Some("SyntaxError"), message)
            }
            Err(error) => return Err(error.to_string()),
        }
        Ok(())
    }
}

fn prepare_dynamic_module(document: &Document, element: u32, tasks: &mut Tasks, window: &frames::Window) {
    let Some(modules) = tasks.dynamic_modules.as_deref_mut() else { return };
    if !modules.has_unprepared() { return; }
    let Ok(base) = reqwest::Url::parse(document_location_base(document, window.url())) else { return };
    let (root, origin) = window.stylesheet_resource_scope();
    modules.prepare(document, element, &base, origin, root, || window.resource_wakeup());
}

fn queue_inserted_resources(document: &Document, child: u32, tasks: &mut Tasks, window: &frames::Window) {
    if !document.is_connected(child) {
        return;
    }
    if matches!(document.tag_name(child), Some("iframe" | "frame")) {
        tasks.frame_loads.insert(child);
    } else if document.has_child_nodes(child) {
        tasks
            .frame_loads
            .extend(document.query_selector_all_within(child, "iframe, frame"));
    }
    queue_inserted_svg_uses(document, child, tasks);
    queue_inserted_stylesheets(document, child, tasks);
    queue_inserted_module_scripts(document, child, tasks, window);
}

fn queue_inserted_module_scripts(document: &Document, root: u32, tasks: &mut Tasks, window: &frames::Window) {
    if tasks.dynamic_modules.as_deref().is_some_and(module_scripts::DynamicModules::has_unprepared) {
        for element in document.get_elements_by_tag_name_in(root, "script", true, false) {
            prepare_dynamic_module(document, element, tasks, window);
        }
    }
}

fn queue_inserted_stylesheets(document: &Document, root: u32, tasks: &mut Tasks) {
    for owner in document.get_elements_by_tag_name_in(root, "link", true, false) {
        if let Some(source) = document.connected_stylesheet_link_url(owner) {
            tasks.stylesheet_loads.insert(owner, source);
        }
    }
}

fn stylesheet_link_attribute_url(document: &Document, owner: u32, name: &str) -> Option<String> {
    ["href", "rel", "disabled"].iter().any(|attribute| name.eq_ignore_ascii_case(attribute))
        .then(|| document.connected_stylesheet_link_url(owner)).flatten()
}

fn queue_stylesheet_link_change(tasks: &mut Tasks, owner: u32, before: Option<String>, after: Option<String>) {
    if before != after {
        if let Some(url) = after {
            tasks.stylesheet_loads.insert(owner, url);
        } else {
            tasks.stylesheet_loads.remove(&owner);
        }
    }
}

fn queue_inserted_svg_uses(document: &Document, child: u32, tasks: &mut Tasks) {
    for node in document.get_elements_by_tag_name_in(child, "use", true, false) {
        if let Some(source) = svg_resource_source(document, node, "href") {
            tasks.hosted_svg_uses.supersede(node);
            tasks.svg_resource_loads.insert(node, source);
        }
    }
}

fn rect_values(context: &mut Context, rect: crate::types::Rect) -> Value {
    context.create_array([rect.x, rect.y, rect.w, rect.h].into_iter()
        .map(|value| Value::Number(f64::from(value))).collect())
}

fn client_rect_values(context: &mut Context, document: &Document, id: u32) -> Value {
    let rects = document.get_client_rects(id).into_iter()
        .map(|rect| rect_values(context, rect)).collect();
    context.create_array(rects)
}

fn document_location_base<'a>(document: &'a Document, window_url: &'a str) -> &'a str {
    let url = document_location_url(document, window_url);
    if reqwest::Url::parse(url).is_ok_and(|url| !url.cannot_be_a_base())
        && document.query_selector("base[href]").is_none()
    {
        url
    } else {
        &document.base_url
    }
}

fn document_location_url<'a>(document: &'a Document, window_url: &'a str) -> &'a str {
    let resource = window_url.split('#').next();
    document.navigation_url.as_deref()
        .filter(|url| url.split('#').next() == resource)
        .unwrap_or(window_url)
}

fn mutate_class_list(document: &mut Document, id: u32, action: &str, token: &str, replacement: Option<&str>) -> Value {
    use crate::dom::token_list::TokenError;

    match action {
        "classAdd" => {
            document.class_list_add(id, token);
            Value::Undefined
        }
        "classRemove" => {
            document.class_list_remove(id, token);
            Value::Undefined
        }
        "classReplace" => match document.class_list_mut(id).replace(token, replacement.unwrap_or_default()) {
            Ok(replaced) => Value::Bool(replaced),
            Err(TokenError::Syntax) => Value::String("SyntaxError".into()),
            Err(TokenError::InvalidCharacter) => Value::String("InvalidCharacterError".into()),
        },
        _ => unreachable!(),
    }
}

fn flush_style(document: &mut Document, renderer: Option<&mut Renderer>) {
    if let Some(renderer) = renderer {
        document.update_computed_style(renderer.layout_engine());
    } else {
        document.flush_standalone_computed_style();
    }
}

fn scrolling_element(document: &Document) -> Option<u32> {
    if document.quirks == crate::html::doctype::QuirksMode::Quirks {
        document.body().filter(|&id| document.cssom_viewport_scroll_owner(id))
    } else {
        document.document_element()
    }
}

fn element_scroll_metric(document: &Document, id: u32, name: &str) -> Value {
    let value = match name {
        "clientWidth" => document.client_width(id).round(),
        "clientHeight" => document.client_height(id).round(),
        "clientLeft" => document.client_left(id).round(),
        "clientTop" => document.client_top(id).round(),
        "scrollLeft" => document.element_scroll_left(id),
        "scrollTop" => document.element_scroll_top(id),
        "scrollWidth" => document.element_scroll_width(id).round(),
        "scrollHeight" => document.element_scroll_height(id).round(),
        _ => unreachable!(),
    };
    Value::Number(f64::from(value))
}

fn scroll_document(document: &mut Document, renderer: Option<&mut Renderer>,
    element: Option<u32>, relative: bool, options: ScrollToOptions, now: Instant,
) {
    flush_style(document, renderer);
    let effective_target = element.filter(|&id| !document.cssom_viewport_scroll_owner(id)).unwrap_or(0);
    let before = document.smooth_scrolls.iter().find(|state| state.element_id == effective_target)
        .map(|state| state.start_time);
    let (width, height) = document.viewport();
    match (element, relative) {
        (Some(id), false) => document.element_scroll_to_with_options(id, options),
        (Some(id), true) => document.element_scroll_by_with_options(id, options),
        (None, false) => { document.viewport_scroll_to_with_options(options, width, height); }
        (None, true) => { document.viewport_scroll_by_with_options(options, width, height); }
    }
    if let Some(state) = document.smooth_scrolls.iter_mut().find(|state|
        state.element_id == effective_target && Some(state.start_time) != before)
    {
        state.start_time = now;
    }
}

fn inline_svg_load_targets(document: &Document) -> impl Iterator<Item = u32> + '_ {
    let document_element = document.document_element();
    document.get_elements_by_tag_name("svg").into_iter().filter(move |&id| {
        Some(id) != document_element && document.get_node(id).is_some_and(|node| {
            node.svg_document.is_some() && node.namespaces.namespace() == &crate::types::Namespace::Svg
        })
    })
}

fn svg_resource_source(document: &Document, node: u32, name: &str) -> Option<String> {
    let tag = document.tag_name(node)?;
    if !matches!(name, "href" | "xlink:href")
        || !matches!(tag, "image" | "use")
        || document.namespace_uri(node).as_deref() != Some("http://www.w3.org/2000/svg")
    {
        return None;
    }
    let source = document.get_attribute_ns(node, "", "href")
        .or_else(|| document.get_attribute_ns(node, "http://www.w3.org/1999/xlink", "href"))?;
    if tag == "image" { return (!source.is_empty()).then_some(source); }
    let href = crate::svg::tree::trim_url(&source);
    (!href.is_empty() && !href.starts_with('#') && !href.ends_with('#')).then(|| href.to_owned())
}

fn queue_svg_resource_change(
    tasks: &mut Tasks,
    node: u32,
    before: Option<String>,
    after: Option<String>,
) {
    if before != after {
        tasks.hosted_svg_uses.supersede(node);
        if let Some(source) = after {
            tasks.svg_resource_loads.insert(node, source);
        } else {
            tasks.svg_resource_loads.remove(&node);
        }
    }
}

fn current_svg_use_source(document: &mut Document, id: u32, href: &str) -> Option<svg_use::Source> {
    if !document.is_connected(id) || svg_resource_source(document, id, "href").as_deref() != Some(href) {
        return None;
    }
    document.flush_svg_structure();
    let mut owner = document.parent_node(id);
    let svg = loop {
        let node = document.get_node(owner)?;
        if let Some(svg) = node.svg_document.as_deref() { break svg; }
        owner = document.parent_node(owner);
    };
    let resource = href.rsplit_once('#').map_or(href, |(resource, _)| resource);
    let base = svg.resource_base.as_deref().unwrap_or(&document.base_url);
    let url = crate::html::resolve_url(resource, base);
    let page = crate::html::resolve_url(base.split('#').next().unwrap_or(base), "");
    (url != page).then(|| svg_use::Source { owner, href: href.to_owned(), url, base: base.to_owned() })
}

fn canvas_filter(input: &str) -> VmResult<Value, Value> {
    let filters: Vec<Vec<(String, String)>> =
        serde_json::from_str(input).map_err(|error| Control::Bail(error.to_string()))?;
    Ok(crate::canvas::canvas_filter_css(&filters)
        .map_or(Value::Null, |text| Value::String(text.into())))
}

fn html_input(document: &Document, id: u32) -> Option<&crate::types::WebCore> {
    if document.namespace_uri(id).as_deref() != Some("http://www.w3.org/1999/xhtml") {
        return None;
    }
    document.find_webcore(id).filter(|node| node.tag == "input")
}

#[inline(never)]
fn input_value_call(document: &mut Document, id: u32, replacement: Option<&str>) -> Value {
    let Some(input) = html_input(document, id) else { return Value::Undefined; };
    let filename = crate::html::forms::value_mode(input) == crate::html::forms::ValueMode::Filename;
    match replacement {
        None if filename => Value::String("".into()),
        None => Value::String(document.value(id).into()),
        Some(value) if filename => {
            if value.is_empty() { Value::Null } else { Value::String("InvalidStateError".into()) }
        }
        Some(value) => {
            document.set_value(id, value);
            Value::Null
        }
    }
}

#[inline(never)]
fn input_type_call(document: &mut Document, id: u32, replacement: Option<String>) -> Value {
    use crate::dom::reflect::Reflected;
    if html_input(document, id).is_none() { return Value::Undefined; }
    if let Some(kind) = replacement {
        document.reflect_set(id, "type", Reflected::Str(kind));
        Value::Null
    } else {
        match document.reflect_get(id, "type") {
            Some(Reflected::Str(kind)) => Value::String(kind.into()),
            _ => Value::Undefined,
        }
    }
}

#[inline(never)]
fn input_indeterminate_call(document: &mut Document, id: u32, replacement: Option<bool>) -> Value {
    if html_input(document, id).is_none() { return Value::Undefined; }
    if let Some(indeterminate) = replacement {
        document.set_indeterminate(id, indeterminate);
        Value::Null
    } else {
        Value::Bool(document.indeterminate(id))
    }
}

fn browser_call(
    context: &mut Context,
    document: &RefCell<&mut Document>,
    renderer: &RefCell<Option<&mut Renderer>>,
    tasks: &RefCell<&mut Tasks>,
    animations: &RefCell<&mut animation::Animations>,
    paint_worklets: &RefCell<&mut paint::PaintWorklets>,
    font_loading: &RefCell<&mut font_loading::FontLoading>,
    svg_object_documents: &RefCell<Option<&mut frames::SvgObjectDocuments<'_>>>,
    window: &frames::Window,
    now: Instant,
    mut args: Vec<Value>,
) -> VmResult<Value, Value> {
    let string = |index: usize| match args.get(index) {
        Some(Value::String(value)) => Ok(value.to_string()),
        Some(Value::Utf16String(value)) => Ok(String::from_utf16_lossy(value)),
        _ => Err(Control::Bail("invalid browser binding string".into())),
    };
    let number = |index: usize| match args.get(index) {
        Some(Value::Number(value)) => Ok(*value),
        _ => Err(Control::Bail("invalid browser binding number".into())),
    };
    let node = |index| number(index).map(|value| value as u32);
    let as_node = |id: u32| Value::Number(f64::from(id));
    let operation = string(0)?;
    Ok(match operation.as_str() {
        "parseGeometryMatrix" => {
            crate::css::transform_parse::parse_geometry_matrix(&string(1)?)
                .map_or(Value::Null, |(is_2d, matrix)| {
                    let members = std::iter::once(Value::Bool(is_2d))
                        .chain(matrix.into_iter().map(Value::Number)).collect();
                    context.create_array(members)
                })
        }
        "windowContext" => {
            let id = window.id();
            let top = if window.is_popup() { id } else { 0 };
            let opener = window.popup_opener().map_or(Value::Null, as_node);
            context.create_array(vec![as_node(id), as_node(top), as_node(top), opener])
        }
        "popupOpen" => window.open_popup(&string(1)?, matches!(args.get(2), Some(Value::Bool(true))))
            .map_or_else(|error| Value::String(error.into()), |id| id.map_or(Value::Null, as_node)),
        "popupClose" => {
            window.close_popup(node(1)?);
            Value::Undefined
        }
        "popupClosed" => Value::Bool(window.popup_closed(node(1)?)),
        "popupReplace" | "popupReload" => {
            let href = (operation == "popupReplace").then(|| string(1)).transpose()?;
            let document = document.borrow();
            let location = document_location_url(&document, window.url());
            window.navigate_popup(location, href.as_deref()).err()
                .map_or(Value::Null, |error| Value::String(error.into()))
        }
        "popupOpenerGlobal" => window.popup_opener_global().unwrap_or(Value::Null),
        "frameParentGlobal" => window.frame_parent_global().unwrap_or(Value::Null),
        "windowURL" => Value::String(window.url().into()),
        "windowLocationURL" => Value::String(document_location_url(&document.borrow(), window.url()).into()),
        "windowNavigateLocation" => {
            let property = string(1)?;
            let value = string(2)?;
            if property == "search" {
                let document = document.borrow();
                let current = document_location_url(&document, window.url());
                let Ok(mut url) = reqwest::Url::parse(current) else {
                    return Ok(Value::String("SyntaxError".into()));
                };
                url.set_query((!value.is_empty()).then(|| value.strip_prefix('?').unwrap_or(&value)));
                if window.is_popup() {
                    return Ok(window.push_popup(current, url.as_str()).err()
                        .map_or(Value::Null, |error| Value::String(error.into())));
                }
                if window.is_child() { window.navigate_child(current, url.as_str()); }
                else { tasks.borrow_mut().root_navigation = Some(url); }
                return Ok(Value::Null);
            }
            let child_base = (property == "href" && window.is_child()).then(|| {
                document_location_base(&document.borrow(), window.url()).to_owned()
            });
            if let Ok(mut resource) = reqwest::Url::parse(window.url()) {
                resource.set_fragment(None);
                let target = if property == "hash" {
                    let mut url = resource.clone();
                    url.set_fragment(Some(value.strip_prefix('#').unwrap_or(&value)));
                    Ok(url)
                } else if let Some(base) = &child_base {
                    reqwest::Url::parse(base).and_then(|base| base.join(&value))
                } else {
                    resource.join(&value)
                };
                if let Ok(target) = target {
                    let mut base = target.clone();
                    base.set_fragment(None);
                    if base != resource && window.is_popup() {
                        let document = document.borrow();
                        let current = document_location_url(&document, window.url());
                        return Ok(window.push_popup(current, target.as_str()).err()
                            .map_or(Value::Null, |error| Value::String(error.into())));
                    }
                    if base == resource && let Some(fragment) = target.fragment() {
                        let mut document = document.borrow_mut();
                        let current = document.navigation_url.as_deref().unwrap_or(window.url());
                        let current_fragment = current.split_once('#').map_or("", |(_, fragment)| fragment);
                        if property == "href" || fragment != current_fragment {
                            document.navigation_url = Some(resource.to_string());
                            // Preserve a '#' inside the fragment while the DOM strips its delimiter.
                            document.set_url_fragment(&format!("#{fragment}"));
                        }
                        return Ok(Value::Null);
                    }
                    if property == "href" && !window.is_child() {
                        if window.is_popup() {
                            let document = document.borrow();
                            let current = document_location_url(&document, window.url());
                            return Ok(window.push_popup(current, target.as_str()).err()
                                .map_or(Value::Null, |error| Value::String(error.into())));
                        }
                        tasks.borrow_mut().root_navigation = Some(target);
                        return Ok(Value::Null);
                    }
                }
            }
            if let Some(base) = child_base {
                window.navigate_child(&base, &value);
            }
            Value::Null
        }
        "fontFetchResource" | "fontFaceCreate" | "fontFaceLoad" | "fontFaceAdd" => {
            let mut document = document.borrow_mut();
            let mut renderer = renderer.borrow_mut();
            font_loading.borrow_mut().call(context, &mut document,
                renderer.as_deref_mut(), &operation, &args[1..])
        }
        "frameWindowGlobal" => window.hosted_child_global(&document.borrow(), node(1)?)
            .map_or_else(|error| Value::String(error.into()), |global| global.unwrap_or(Value::Null)),
        "frameWindowCount" => Value::Number(window.child_owners(&document.borrow()).count() as f64),
        "frameWindowDocument" => window.expose_frame_window_document(&document.borrow(), node(1)?)
            .map_or_else(|error| Value::String(error.into()), as_node),
        "frameWindow" | "frameWindowAt" | "iframeContentDocument" => {
            let doc = document.borrow();
            let requested = node(1)?;
            let owner = if operation == "frameWindowAt" {
                let Some(owner) = window.child_owners(&doc).nth(requested as usize) else { return Ok(Value::Null); };
                owner
            } else {
                requested
            };
            if window.prepare_initial_frame(&doc, owner).map_err(Control::Bail)? {
                tasks.borrow_mut().frame_loads.insert(owner);
            }
            if operation == "iframeContentDocument" {
                return Ok(window.expose_iframe_document(&doc, owner).map_or(Value::Null, as_node));
            }
            if doc.is_connected(owner) && matches!(doc.tag_name(owner), Some("iframe" | "frame")) {
                window.frame_id(owner).map_or(Value::Null, as_node)
            } else {
                Value::Null
            }
        }
        "frameScrollAccess" => window.with_accessible_child(&document.borrow(), node(1)?, |_| ())
            .err().map_or(Value::Null, |error| Value::String(error.into())),
        "navigateFrameWindow" => {
            let target = node(1)?;
            let href = string(2)?;
            let document = document.borrow();
            let base = document_location_base(&document, window.url());
            window.navigate_owned_child(&document, target, base, &href).err()
                .map_or(Value::Null, |error| Value::String(error.into()))
        }
        "reloadFrameWindow" => match window.reloadable_frame(&document.borrow(), node(1)?) {
            Ok(owner) => {
                tasks.borrow_mut().frame_loads.insert(owner);
                Value::Null
            }
            Err(name) => Value::String(name.into()),
        },
        "iframeViewTransitionStart" => {
            use crate::dom::view_transition::VtEnd;

            let generation = node(1)?;
            let parent = document.borrow();
            let active = window.is_active_child_document(&parent, generation);
            if active && window.iframe_document_window(&parent, generation).is_none() {
                return Ok(Value::Null);
            }
            let types = (2..args.len()).map(string).collect::<Result<Vec<_>, _>>()?;
            let Some((id, preempted)) = window.with_iframe_document(generation, |frame| {
                let result = frame.doc.start_view_transition(types);
                if !active { frame.doc.skip_view_transition("AbortError"); }
                result
            }) else { return Ok(Value::Null) };
            let mut tasks = tasks.borrow_mut();
            let (skipped, reason) = match preempted {
                Some(VtEnd::Skipped(id, reason)) => {
                    tasks.view_transitions.remove(&id);
                    (as_node(id), Value::String(reason.into()))
                }
                _ => (Value::Null, Value::Null),
            };
            if active {
                tasks.view_transitions.insert(id, view_transition::Owner::Frame(generation));
            }
            context.create_array(vec![as_node(id), skipped, reason, Value::Bool(!active)])
        }
        "iframeViewTransitionActive" => {
            let generation = node(1)?;
            if window.iframe_document_window(&document.borrow(), generation).is_none() {
                return Ok(Value::Null);
            }
            window.with_iframe_document(generation, |frame| {
                frame.doc.active_view_transition().map(|state| state.id)
            }).flatten().map_or(Value::Null, as_node)
        }
        "iframeDocumentWindow" => window.iframe_document_window(&document.borrow(), node(1)?)
            .map_or(Value::Null, as_node),
        "iframeListenerEndpoint" => match window.hosted_iframe_listener_endpoint(&document.borrow(), node(1)?) {
            Some(Some(endpoint)) => endpoint,
            Some(None) => Value::Null,
            None => Value::Undefined,
        },
        "iframeDocumentElement" => window.with_iframe_document(node(1)?, |frame| {
            frame.doc.document_element()
        }).flatten().map_or(Value::Null, as_node),
        "iframeNode" => {
            let generation = node(1)?;
            let action = string(2)?;
            if matches!(action.as_str(), "bounds" | "clientRects" | "clientWidth" | "clientHeight"
                | "clientLeft" | "clientTop" | "scrollLeft" | "scrollTop" | "scrollWidth" | "scrollHeight"
                | "setScrollLeft" | "setScrollTop")
                && window.iframe_document_window(&document.borrow(), generation).is_none()
            {
                return Ok(Value::Null);
            }
            window.with_iframe_document(generation, |frame| -> Result<Value, Control<Value>> {
                let child = &mut frame.doc;
                if action == "body" { return Ok(child.body().map_or(Value::Null, as_node)); }
                if action == "activeElement" { return Ok(child.active_element().map_or(Value::Null, as_node)); }
                if action == "scrollingElement" { return Ok(scrolling_element(child).map_or(Value::Null, as_node)); }
                if action == "designMode" { return Ok(Value::String(child.design_mode().into())); }
                if action == "documentHidden" { return Ok(Value::Bool(child.document_hidden())); }
                if action == "setDesignMode" {
                    child.set_design_mode(&string(3)?);
                    frame.renderer.invalidate_display_list();
                    return Ok(Value::Undefined);
                }
                if action == "execCommand" {
                    let command = string(3)?;
                    if command.eq_ignore_ascii_case("bold") || command.eq_ignore_ascii_case("selectAll") {
                        flush_style(child, Some(&mut frame.renderer));
                    }
                    return Ok(match child.execute_editing_command(&command, &string(4)?) {
                        Ok(Some(_)) => {
                            frame.renderer.invalidate_display_list();
                            Value::Bool(true)
                        }
                        Ok(None) => Value::Bool(false),
                        Err(name) => Value::String(name.into()),
                    });
                }
                if action == "getElementById" { return Ok(child.get_element_by_id(&string(3)?).map_or(Value::Null, as_node)); }
                if action == "querySelector" {
                    let Some(nodes) = child.query_selector_checked(None, &string(3)?, true) else {
                        return Ok(Value::String("SyntaxError".into()));
                    };
                    return Ok(nodes.first().copied().map_or(Value::Null, as_node));
                }
                if action == "createText" { return Ok(as_node(child.create_text_node(&string(3)?))); }
                let id = node(3)?;
                Ok(match action.as_str() {
                    "type" => Value::Number(f64::from(child.node_type(id))),
                    "name" => Value::String(child.node_name(id).into()),
                    "localName" => Value::String(child.local_name(id).into()),
                    "namespace" => child.namespace_uri(id).map_or(Value::Null, |value| Value::String(value.into())),
                    "connected" => Value::Bool(child.is_connected(id)),
                    "isContentEditable" => Value::Bool(child.is_content_editable(id)),
                    "parent" => match child.parent_node(id) { 0 => Value::Null, parent => as_node(parent) },
                    "children" => context.create_array(child.child_nodes(id).into_iter().map(as_node).collect()),
                    "getAttribute" => child.get_attribute(id, &string(4)?).map_or(Value::Null, |value| Value::String(value.into())),
                    "setAttribute" => {
                        child.set_attribute(id, &string(4)?, &string(5)?);
                        frame.renderer.invalidate_display_list();
                        Value::Undefined
                    }
                    "matches" => Value::Bool(child.matches(id, &string(4)?)),
                    "classContains" => Value::Bool(child.class_list_contains(id, &string(4)?)),
                    "classAdd" | "classRemove" | "classReplace" => {
                        let token = string(4)?;
                        let replacement = (action == "classReplace").then(|| string(5)).transpose()?;
                        let result = mutate_class_list(child, id, &action, &token, replacement.as_deref());
                        frame.renderer.invalidate_display_list();
                        result
                    }
                    "textContent" => Value::String(child.text_content(id).into()),
                    "setTextContent" => {
                        child.set_text_content(id, &string(4)?);
                        frame.renderer.invalidate_display_list();
                        Value::Undefined
                    }
                    "text" => Value::String(child.text_data(id).into()),
                    "setText" => {
                        child.set_text_data(id, &string(4)?);
                        frame.renderer.invalidate_display_list();
                        Value::Undefined
                    }
                    "bounds" | "clientRects" => {
                        child.update_computed_style(frame.renderer.layout_engine());
                        if action == "bounds" {
                            rect_values(context, child.get_bounding_client_rect(id).unwrap_or_default())
                        } else {
                            client_rect_values(context, child, id)
                        }
                    }
                    "clientWidth" | "clientHeight" | "clientLeft" | "clientTop"
                    | "scrollLeft" | "scrollTop" | "scrollWidth" | "scrollHeight" => {
                        flush_style(child, Some(&mut frame.renderer));
                        element_scroll_metric(child, id, &action)
                    }
                    "setScrollLeft" | "setScrollTop" => {
                        let value = number(4)? as f32;
                        let options = ScrollToOptions {
                            left: (action == "setScrollLeft").then_some(value),
                            top: (action == "setScrollTop").then_some(value),
                            behavior: ScrollBehavior::Auto,
                        };
                        scroll_document(child, Some(&mut frame.renderer), Some(id), false, options, now);
                        tasks.borrow_mut().used_scroll = true;
                        Value::Undefined
                    }
                    "innerHTML" => Value::String(child.inner_html(id).into()),
                    "setInnerHTML" => {
                        child.set_inner_html(id, &string(4)?);
                        frame.renderer.invalidate_display_list();
                        Value::Undefined
                    }
                    "innerText" => {
                        child.update_computed_style(frame.renderer.layout_engine());
                        Value::String(child.inner_text(id).into())
                    }
                    "setInnerText" => {
                        child.set_inner_text(id, &string(4)?);
                        frame.renderer.invalidate_display_list();
                        Value::Undefined
                    }
                    "appendData" => {
                        child.append_data(id, &string(4)?);
                        frame.renderer.invalidate_display_list();
                        Value::Undefined
                    }
                    "appendText" => {
                        let text = node(4)?;
                        if child.node_type(id) != 1 || child.node_type(text) != 3 { return Ok(Value::Null); }
                        child.append_child(id, text);
                        frame.renderer.invalidate_display_list();
                        Value::Undefined
                    }
                    _ => Value::Null,
                })
            }).transpose()?.unwrap_or(Value::Null)
        }
        "iframeAdoptNode" => {
            let generation = node(1)?;
            let id = node(2)?;
            let parent = node(3)?;
            let reference = (!matches!(args.get(4), Some(Value::Null))).then(|| node(4)).transpose()?;
            let mut document = document.borrow_mut();
            if !matches!(document.node_type(parent), 1 | 11) {
                return Ok(Value::String("HierarchyRequestError".into()));
            }
            if reference.is_some_and(|child| document.parent_node(child) != parent) {
                return Ok(Value::String("NotFoundError".into()));
            }
            window.with_iframe_document(generation, |frame| {
                let adopted = match frame.doc.node_type(id) {
                    3 => document.adopt_text_node_from(&mut frame.doc, id).map(as_node),
                    1 => document.adopt_element_from(&mut frame.doc, id).map(|nodes| {
                        let pairs = nodes.into_iter().map(|(from, to)|
                            context.create_array(vec![as_node(from), as_node(to)])).collect();
                        context.create_array(pairs)
                    }),
                    _ => None,
                };
                if adopted.is_some() { frame.renderer.invalidate_display_list(); }
                adopted.unwrap_or(Value::Null)
            }).unwrap_or(Value::Null)
        }
        "iframeRootStyle" => {
            let id = node(2)?;
            let action = string(3)?;
            let property = if args.len() > 4 { string(4)? } else { String::new() };
            let value = if args.len() > 5 { string(5)? } else { String::new() };
            let priority = if args.len() > 6 { string(6)? } else { String::new() };
            let call = |inline: &mut Document| {
                if inline.node_type(id) != 1 { return Value::Null; }
                let result = match action.as_str() {
                    "get" => inline.get_style_property(id, &property).unwrap_or_default(),
                    "priority" => inline.get_style_property_priority(id, &property).unwrap_or_default(),
                    "item" => property.parse().ok().and_then(|index| inline.style_property_item(id, index)).unwrap_or_default(),
                    "length" => return Value::Number(inline.style_property_len(id) as f64),
                    "text" => inline.style_css_text(id),
                    "set" => {
                        let value = if value.is_empty() || priority.is_empty() { value } else { format!("{value} !important") };
                        inline.set_style_property(id, &property, &value);
                        return Value::Undefined;
                    }
                    "remove" => inline.remove_style_property(id, &property).unwrap_or_default(),
                    "setText" => {
                        inline.set_style_css_text(id, &value);
                        return Value::Undefined;
                    }
                    _ => return Value::Undefined,
                };
                Value::String(result.into())
            };
            if matches!(args.get(1), Some(Value::Null)) {
                call(&mut document.borrow_mut())
            } else {
                window.with_iframe_document(node(1)?, |frame| {
                    let value = call(&mut frame.doc);
                    if matches!(action.as_str(), "set" | "remove" | "setText") {
                        frame.renderer.invalidate_display_list();
                    }
                    value
                }).unwrap_or(Value::Null)
            }
        }
        "broadcastOpen" => {
            let name = match args.get(1) {
                Some(Value::String(name)) => name.to_string().encode_utf16().collect(),
                Some(Value::Utf16String(name)) => name.to_vec(),
                _ => return Err(Control::Bail("invalid broadcast channel name".into())),
            };
            window.open_broadcast(name).map_or_else(|name| Value::String(name.into()), as_node)
        }
        "broadcastClose" => {
            window.close_broadcast(node(1)?);
            Value::Undefined
        }
        "broadcastPost" => window.post_broadcast(node(1)?, string(2)?).err()
            .map_or(Value::Null, |name| Value::String(name.into())),
        "postMessage" => {
            let target = node(1)?;
            let data = args.get(2).cloned().unwrap_or(Value::Undefined);
            let encoded = matches!(args.get(4), Some(Value::Bool(true)));
            window
                .post(target, data, &string(3)?, encoded)
                .err()
                .map_or(Value::Null, |name| Value::String(name.into()))
        }
        "viewTransitionActive" => {
            let owner = if matches!(args.get(1), Some(Value::Null)) {
                None
            } else {
                Some(node(1)?)
            };
            view_transition::active(&document.borrow(), owner)
                .map_or(Value::Null, |state| as_node(state.id))
        }
        "viewTransitionStart" => {
            use crate::dom::view_transition::VtEnd;

            let owner = if matches!(args.get(1), Some(Value::Null)) {
                None
            } else {
                Some(node(1)?)
            };
            let types = (2..args.len()).map(string).collect::<Result<Vec<_>, _>>()?;
            let mut document = document.borrow_mut();
            let (id, preempted) = match owner {
                Some(owner) => document.start_element_view_transition(owner, types),
                None => document.start_view_transition(types),
            };
            let mut tasks = tasks.borrow_mut();
            let (skipped, reason) = match preempted {
                Some(VtEnd::Skipped(old_id, reason)) => {
                    tasks.view_transitions.remove(&old_id);
                    (as_node(old_id), Value::String(reason.into()))
                }
                _ => (Value::Null, Value::Null),
            };
            if view_transition::active(&document, owner).is_some_and(|state| state.id == id) {
                let owner = owner.filter(|owner| document.root_element_id() != Some(*owner));
                let owner = owner.map_or(view_transition::Owner::Document, view_transition::Owner::Element);
                tasks.view_transitions.insert(id, owner);
            }
            context.create_array(vec![as_node(id), skipped, reason])
        }
        "viewTransitionTypes" => {
            let id = node(1)?;
            if let Some(&owner) = tasks.borrow().view_transitions.get(&id) {
                let types = (2..args.len()).map(string).collect::<Result<Vec<_>, _>>()?;
                owner.with_target(window, &mut document.borrow_mut(), None, |document, _, element| {
                    if let Some(active) = view_transition::active_mut(document, element, id)
                        && active.types != types
                    {
                        active.types = types;
                        document.style_dirty = true;
                    }
                });
            }
            Value::Undefined
        }
        "viewTransitionActivate" => {
            use crate::dom::view_transition::{VtEnd, VtPhase};

            let id = node(1)?;
            let mut tasks = tasks.borrow_mut();
            let Some(&owner) = tasks.view_transitions.get(&id) else {
                return Ok(Value::String("AbortError".into()));
            };
            let mut document = document.borrow_mut();
            let mut renderer = renderer.borrow_mut();
            let result = owner.with_target(window, &mut document, renderer.as_deref_mut(),
                |document, mut renderer, element| {
                    if !view_transition::active(document, element)
                        .is_some_and(|state| state.id == id && state.phase == VtPhase::UpdateCallbackCalled)
                    {
                        return Some(VtEnd::Skipped(id, "AbortError"));
                    }
                    flush_style(document, renderer.as_deref_mut());
                    match (element, renderer) {
                        (None, _) => document.activate_view_transition(),
                        (Some(element), Some(renderer)) => renderer.activate_element_view_transition(document, element, id),
                        (Some(element), None) => view_transition::skip(document, Some(element), id, "InvalidStateError"),
                    }
                });
            if result.is_none()
                && let view_transition::Owner::Frame(generation) = owner
                && window.iframe_document_is_borrowed(&document, generation)
            {
                // A child event can settle the parent's update promise while its
                // frame is still borrowed for dispatch. The parent task retries it.
                return Ok(Value::Undefined);
            }
            let ended = result.unwrap_or_else(|| {
                owner.clear_retired_frame(window, id);
                Some(VtEnd::Skipped(id, "AbortError"))
            });
            match ended {
                Some(VtEnd::Skipped(_, reason)) => {
                    tasks.view_transitions.remove(&id);
                    Value::String(reason.into())
                }
                _ => {
                    if !matches!(owner, view_transition::Owner::Frame(_)) {
                        animations.borrow_mut().reattach_persisted_view_transition_effects(&mut document);
                    }
                    Value::Null
                }
            }
        }
        "viewTransitionHold" | "viewTransitionRelease" => {
            let id = node(1)?;
            let holding = operation == "viewTransitionHold";
            if holding && !matches!(args.get(2), Some(Value::Promise(promise)) if promise.result().is_none()) {
                return Ok(Value::Bool(false));
            }
            let Some(&owner) = tasks.borrow().view_transitions.get(&id) else {
                return Ok(Value::Bool(false));
            };
            Value::Bool(owner.with_target(window, &mut document.borrow_mut(), None, |document, _, element| {
                let Some(state) = view_transition::active_mut(document, element, id) else { return false; };
                if holding {
                    state.lifetime_holds += 1;
                } else {
                    state.lifetime_holds = state.lifetime_holds.saturating_sub(1);
                }
                holding
            }).unwrap_or(false))
        }
        "viewTransitionSkip" | "viewTransitionTimeout" => {
            let id = node(1)?;
            let mut tasks = tasks.borrow_mut();
            let Some(&owner) = tasks.view_transitions.get(&id) else {
                return Ok(Value::Bool(false));
            };
            let reason = if operation == "viewTransitionTimeout" { "TimeoutError" } else { "AbortError" };
            let skipped = owner.with_target(window, &mut document.borrow_mut(), None, |document, _, element| {
                if reason == "TimeoutError" {
                    use crate::dom::view_transition::VtPhase;
                    if !view_transition::active(document, element)
                        .is_some_and(|state| state.id == id && state.phase == VtPhase::UpdateCallbackCalled)
                    {
                        return false;
                    }
                }
                tasks.view_transitions.remove(&id);
                view_transition::skip(document, element, id, reason).is_some()
            });
            Value::Bool(skipped.unwrap_or(false))
        }
        "testPrepareSendKeys" => {
            let id = node(1)?;
            if !input::Keyboard::accepts_text(&string(2)?) {
                return Ok(Value::String("Unsupported WebDriver key".into()));
            }
            let mut document = document.borrow_mut();
            if document.node_type(id) != 1 || !document.is_connected(id) {
                return Ok(Value::String("Keyboard target is detached".into()));
            }
            if document.is_actually_disabled(id) || document.is_inert(id) {
                return Ok(Value::String("Element is not keyboard-interactable".into()));
            }
            if document.active_element_in_tree(document.document_node()) != Some(id) {
                document.focus(id);
                if document.active_element_in_tree(document.document_node()) != Some(id) {
                    return Ok(Value::String("Element is not keyboard-interactable".into()));
                }
                if document.selection_start(id).is_some() {
                    document.set_selection_range(id, u32::MAX, u32::MAX, None);
                } else if document.is_content_editable(id) {
                    let end = document.child_nodes(id).len();
                    document.selection_collapse(id, end);
                }
            }
            Value::Null
        }
        "testKey" => {
            let pressed = matches!(args.get(1), Some(Value::Bool(true)));
            tasks.borrow_mut().keyboard.queue(&string(2)?, pressed).err()
                .map_or(Value::Null, |message| Value::String(message.into()))
        }
        "testKeyPrevented" => {
            tasks.borrow_mut().driver_key_prevented = matches!(args.get(1), Some(Value::Bool(true)));
            Value::Undefined
        }
        "elementPointerCapture" => {
            let id = node(1)?;
            let operation = string(2)?;
            let pointer_id = number(3)? as i32 as u32;
            let mut doc = document.borrow_mut();
            if !doc.is_element(id) {
                return Ok(Value::String("TypeError".into()));
            }
            let outcome = match operation.as_str() {
                "has" => return Ok(Value::Bool(doc.has_pointer_capture(id, pointer_id))),
                "set" => doc.set_pointer_capture(id, pointer_id),
                "release" => doc.release_pointer_capture(id, pointer_id),
                _ => return Err(Control::Bail("unknown pointer capture operation".into())),
            };
            outcome.err().map_or(Value::Null, |name| Value::String(name.into()))
        }
        "testPointerInputDelay" => {
            use crate::dom::view_transition::VtPhase;

            let tasks = tasks.borrow();
            let document = document.borrow();
            let capture_pending = tasks.view_transitions.iter().any(|(&id, &owner)| {
                !matches!(owner, view_transition::Owner::Frame(_))
                    && view_transition::active(&document, owner.element())
                        .is_some_and(|state| state.id == id && state.phase == VtPhase::PendingCapture)
            });
            // The first external input task samples after the pending capture
            // opportunity. Regular input and held update callbacks can still
            // dispatch without waiting on an author animation frame.
            // Timers normally win a tie with the render deadline.
            let delay = if capture_pending { (16 - tasks.time % 16) + 1 } else { 0 };
            Value::Number(delay as f64)
        }
        "testSetDocumentVisibility" => {
            let hidden = matches!(args.get(1), Some(Value::Bool(true)));
            let mut document = document.borrow_mut();
            if document.document_hidden() != hidden {
                let mut tasks = tasks.borrow_mut();
                let id = tasks.next_task_id()?;
                let deadline = tasks.time;
                tasks.timers.insert((deadline, id), Timer {
                    callback: TimerCallback::DocumentVisibility, arguments: Vec::new(), animation_frame: false,
                });
                document.set_document_visibility(hidden);
            }
            Value::Undefined
        }
        "testTouchMove" => {
            let mut document = document.borrow_mut();
            flush_style(&mut document, renderer.borrow_mut().as_deref_mut());
            let origin = if matches!(args.get(3), Some(Value::Null)) { None } else { Some(node(3)?) };
            let relative = matches!(args.get(4), Some(Value::Bool(true)));
            tasks.borrow_mut().touch.move_to(
                &mut document, number(1)? as f32, number(2)? as f32, origin, relative,
            ).err().map_or(Value::Null, |message| Value::String(message.into()))
        }
        "testTouchButton" => {
            let mut document = document.borrow_mut();
            flush_style(&mut document, renderer.borrow_mut().as_deref_mut());
            let pressed = matches!(args.get(1), Some(Value::Bool(true)));
            tasks.borrow().touch.button(&mut document, pressed);
            Value::Null
        }
        "testPointerMove" => {
            let mut document = document.borrow_mut();
            flush_style(&mut document, renderer.borrow_mut().as_deref_mut());
            let origin = if matches!(args.get(3), Some(Value::Null)) {
                None
            } else {
                Some(node(3)?)
            };
            let relative = matches!(args.get(4), Some(Value::Bool(true)));
            tasks
                .borrow_mut()
                .pointer
                .move_to(
                    window,
                    &mut document,
                    number(1)? as f32,
                    number(2)? as f32,
                    origin,
                    relative,
                )
                .err()
                .map_or(Value::Null, |message| Value::String(message.into()))
        }
        "testPointerButton" => {
            let mut document = document.borrow_mut();
            flush_style(&mut document, renderer.borrow_mut().as_deref_mut());
            let pressed = matches!(args.get(1), Some(Value::Bool(true)));
            let button = number(2)? as u8;
            tasks
                .borrow()
                .pointer
                .button(window, &mut document, pressed, button);
            Value::Null
        }
        "canvas" => {
            let operation = string(2)?;
            if operation == "drawCssImage" {
                return Ok(Value::Bool(canvas::draw_css_image(
                    &mut document.borrow_mut(), node(1)?, window.url(), &tasks.borrow().html_images, &args[3..],
                )));
            }
            if operation == "getImageData" {
                let area = [number(3)? as i32, number(4)? as i32, number(5)? as i32, number(6)? as i32];
                return Ok(canvas::read_pixels(context, &mut document.borrow_mut(), node(1)?,
                    area, matches!(args.get(7), Some(Value::Bool(true)))));
            }
            let result = canvas::call(&mut document.borrow_mut(), node(1)?, &operation, &args[3..]);
            if result.as_ref().is_ok_and(|value| {
                matches!(operation.as_str(), "setWidth" | "setHeight")
                    || operation == "getContext" && matches!(value, Value::Bool(true))
            }) {
                tasks.borrow_mut().used_canvas = true;
            }
            return result;
        }
        "canvasFilter" => return canvas_filter(&string(1)?),
        "parseURL" => {
            let input = string(1)?;
            let result = if matches!(args.get(2), Some(Value::Null) | None) {
                reqwest::Url::parse(&input)
            } else {
                reqwest::Url::parse(&string(2)?).and_then(|base| base.join(&input))
            };
            result.map_or(Value::Null, url_record)
        }
        "setURLSearch" => {
            let href = string(1)?;
            let search = string(2)?;
            reqwest::Url::parse(&href).map_or(Value::Null, |mut url| {
                let query = (!search.is_empty()).then(|| search.strip_prefix('?').unwrap_or(&search));
                url.set_query(query);
                url_record(url)
            })
        }
        "parseURLSearchParams" => {
            let query = string(1)?;
            // Standalone form data preserves ASCII tabs and newlines; the URL
            // parser normally strips these before query_pairs can decode them.
            let escaped;
            let query = if query.contains(['\t', '\n', '\r']) {
                escaped = query.replace('\t', "%09").replace('\n', "%0A").replace('\r', "%0D");
                escaped.as_str()
            } else {
                query.as_str()
            };
            let mut url = reqwest::Url::parse("https://example.invalid/").unwrap();
            url.set_query(Some(query));
            context.create_array(url.query_pairs().map(|(name, value)| {
                context.create_array(vec![
                    Value::String(name.into_owned().into()),
                    Value::String(value.into_owned().into()),
                ])
            }).collect())
        }
        "serializeURLSearchParams" => {
            let pairs: Vec<(String, String)> = serde_json::from_str(&string(1)?)
                .map_err(|error| Control::Bail(format!("invalid URL search parameter pairs: {error}")))?;
            let mut url = reqwest::Url::parse("https://example.invalid/").unwrap();
            url.query_pairs_mut().extend_pairs(pairs);
            Value::String(url.query().unwrap_or_default().to_owned().into())
        }
        "paintAddModule" => {
            let url = string(1)?;
            let blob = if matches!(args.get(2), Some(Value::Null)) {
                None
            } else {
                Some(string(2)?)
            };
            match paint_worklets
                .borrow_mut()
                .add_module(&mut document.borrow_mut(), &url, blob)
            {
                Ok(()) => Value::Null,
                Err(error) => Value::String(error.into()),
            }
        }
        "keyframeEffectCreate" => {
            let target = if matches!(args.get(1), Some(Value::Null)) { None } else { Some(node(1)?) };
            let frames = serde_json::from_str(&string(2)?).map_err(|error| Control::Bail(error.to_string()))?;
            let options = serde_json::from_str(&string(3)?).map_err(|error| Control::Bail(error.to_string()))?;
            match animations.borrow_mut().create_keyframe_effect(&document.borrow(), target, &frames, &options) {
                Ok(id) => Value::Number(id as f64),
                Err(error) => Value::String(error.into()),
            }
        }
        "keyframeEffectGet" => animations.borrow_mut().keyframe_effect_property(
            context, &document.borrow(), node(1)? as usize, &string(2)?),
        "keyframeEffectTarget" => {
            let target = if matches!(args.get(2), Some(Value::Null)) { None } else { Some(node(2)?) };
            animations.borrow_mut().set_keyframe_effect_target(&document.borrow(), node(1)? as usize, target)
                .err().map_or(Value::Null, |error| Value::String(error.into()))
        }
        "keyframeEffectDuration" => animations.borrow_mut()
            .update_detached_keyframe_duration(node(1)? as usize, number(2)?)
            .err().map_or(Value::Null, |error| Value::String(error.into())),
        "animationFromEffect" => {
            let mut document = document.borrow_mut();
            let mut renderer = renderer.borrow_mut();
            let mut animations = animations.borrow_mut();
            flush_style(&mut document, renderer.as_deref_mut());
            animations.restore_keyframes(&mut document);
            match animations.construct_from_keyframe_effect(&mut document, node(1)? as usize, now) {
                Ok((id, previous)) => context.create_array(vec![Value::Number(id as f64),
                    previous.map_or(Value::Null, |id| Value::Number(id as f64))]),
                Err(error) => Value::String(error.into()),
            }
        }
        "animationStartTime" => {
            let id = node(1)? as usize;
            let time = tasks.borrow().time as f64 - number(2)?;
            if args.len() == 3 {
                animations.borrow().start_time_value(&document.borrow(), id, now, time)
            } else {
                let mut document = document.borrow_mut();
                let mut renderer = renderer.borrow_mut();
                let mut animations = animations.borrow_mut();
                flush_style(&mut document, renderer.as_deref_mut());
                animations.restore_keyframes(&mut document);
                animations.set_start_time(&mut document, id, now, time, number(3)?)
                    .err().map_or(Value::Null, |error| Value::String(error.into()))
            }
        }
        "animationSetEffect" => {
            let id = node(1)? as usize;
            let effect = if matches!(args.get(2), Some(Value::Null)) { None } else { Some(node(2)? as usize) };
            let mut document = document.borrow_mut();
            let mut renderer = renderer.borrow_mut();
            let mut animations = animations.borrow_mut();
            flush_style(&mut document, renderer.as_deref_mut());
            animations.restore_keyframes(&mut document);
            match animations.set_associated_keyframe_effect(&mut document, id, effect, now) {
                Ok(previous) => {
                    flush_style(&mut document, renderer.as_deref_mut());
                    animations.restore_keyframes(&mut document);
                    previous.map_or(Value::Null, |id| Value::Number(id as f64))
                }
                Err(error) => Value::String(error.into()),
            }
        }
        "animationCreate" => {
            let frames = serde_json::from_str(&string(2)?)
                .map_err(|error| Control::Bail(error.to_string()))?;
            let options = serde_json::from_str(&string(3)?)
                .map_err(|error| Control::Bail(error.to_string()))?;
            let mut document = document.borrow_mut();
            flush_style(&mut document, renderer.borrow_mut().as_deref_mut());
            match animations
                .borrow_mut()
                .create(&mut document, node(1)?, &frames, &options, now)
            {
                Ok(id) => Value::Number(id as f64),
                Err(error) => Value::String(error.into()),
            }
        }
        "animationWatch" => {
            tasks.borrow_mut().animation_waits.insert(node(1)? as usize);
            Value::Undefined
        }
        "animationObservers" => {
            let mut tasks = tasks.borrow_mut();
            tasks.animation_observers = matches!(args.get(1), Some(Value::Bool(true)));
            let mut observed = crate::svg::animation::SvgTimingObservers::default();
            if !matches!(args.get(2), None | Some(Value::Null)) {
                let registrations: Vec<(u32, String, bool)> = serde_json::from_str(&string(2)?)
                    .map_err(|error| Control::Bail(error.to_string()))?;
                for (id, event, capture) in registrations { observed.register(id, &event, capture); }
            }
            tasks.svg_timing_observers = observed;
            Value::Undefined
        }
        "getAnimations" => {
            let mut document = document.borrow_mut();
            flush_style(&mut document, renderer.borrow_mut().as_deref_mut());
            let target = if matches!(args.get(1), Some(Value::Null)) {
                None
            } else {
                Some(node(1)?)
            };
            animations.borrow_mut().list(
                context,
                &document,
                target,
                matches!(args.get(2), Some(Value::Bool(true))),
            )
        }
        "animationGet" => {
            animations
                .borrow()
                .property(&document.borrow(), node(1)? as usize, &string(2)?, now)
        }
        "animationTiming" => animations.borrow_mut()
            .effect_timing(context, &document.borrow(), node(1)? as usize),
        "animationRetarget" => {
            if matches!(args.get(2), Some(Value::Null)) {
                return Ok(Value::String("NotSupportedError".into()));
            }
            let mut document = document.borrow_mut();
            let mut current_animations = animations.borrow_mut();
            match current_animations.retarget(&mut document, node(1)? as usize, node(2)?) {
                Ok(changed) => {
                    if changed {
                        let mut renderer = renderer.borrow_mut();
                        flush_style(&mut document, renderer.as_deref_mut());
                        current_animations.restore_keyframes(&mut document);
                        if current_animations.sample(&mut document, now) {
                            flush_style(&mut document, renderer.as_deref_mut());
                            current_animations.restore_keyframes(&mut document);
                        }
                    }
                    Value::Null
                }
                Err(error) => Value::String(error.into()),
            }
        }
        "animationChange" => {
            let value = if matches!(args.get(3), Some(Value::Undefined) | None) {
                0.0
            } else {
                number(3)?
            };
            let id = node(1)? as usize;
            let action = string(2)?;
            if action == "updateDuration" {
                let mut document = document.borrow_mut();
                let mut renderer = renderer.borrow_mut();
                flush_style(&mut document, renderer.as_deref_mut());
                animations.borrow().restore_keyframes(&mut document);
            }
            match animations.borrow_mut().change(&mut document.borrow_mut(), id, &action, value, now) {
                Ok(()) => {
                    if action == "cancel" { tasks.borrow_mut().animation_waits.remove(&id); }
                    Value::Null
                }
                Err(error) => Value::String(error.into()),
            }
        }
        "performanceNow" => Value::Number(tasks.borrow().time as f64),
        "documentTimelineTime" => Value::Number(window.timeline_time() as f64),
        "iframeDocumentTimelineTime" => window.iframe_document_timeline_time(&document.borrow(), node(1)?)
            .map_or(Value::Null, |time| Value::Number(time as f64)),
        "console" => {
            log_console(ConsoleEntry {
                level: string(1)?,
                text: args
                    .iter()
                    .skip(2)
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(" "),
                at: replay_position::current(),
            });
            Value::Undefined
        }
        "getAttributeNames" => {
            let names = document.borrow().get_attribute_names(node(1)?);
            context.create_array(
                names
                    .into_iter()
                    .map(|name| Value::String(name.into()))
                    .collect(),
            )
        }
        "checkLayout" => {
            let mut document = document.borrow_mut();
            if let Some(renderer) = renderer.borrow_mut().as_deref_mut() {
                document.update_computed_style(renderer.layout_engine());
            }
            check_layout(&mut document, &string(1)?);
            Value::Undefined
        }
        "nodeValue" => document.borrow().node_value(node(1)?)
            .map_or(Value::Null, |value| Value::String(value.into())),
        "setNodeValue" => {
            let id = node(1)?;
            let mut document = document.borrow_mut();
            if document.is_character_data(id) {
                document.set_text_data(id, &string(2)?);
            }
            Value::Undefined
        }
        "characterData" => Value::String(document.borrow().text_data(node(1)?).into()),
        "setCharacterData" => {
            document.borrow_mut().set_text_data(node(1)?, &string(2)?);
            Value::Undefined
        }
        "documentNode" => as_node(document.borrow().document_node()),
        "nodeLength" => Value::Number(document.borrow().node_length(node(1)?) as f64),
        "createComment" => as_node(document.borrow_mut().create_comment(&string(1)?)),
        "cloneNode" => as_node(
            document
                .borrow_mut()
                .clone_node(node(1)?, matches!(args.get(2), Some(Value::Bool(true)))),
        ),
        "selection" => {
            return selection::call(context, &mut document.borrow_mut(), &string(1)?, &args[2..]);
        }
        "highlightSet" | "highlightDelete" | "highlightClear" => {
            use crate::dom::{
                highlight_registry::{Highlight, HighlightRange, HighlightType},
                range::RangeState,
            };

            let mut document = document.borrow_mut();
            match operation.as_str() {
                "highlightSet" => {
                    let name = string(1)?;
                    let priority = number(2)? as i32;
                    let kind = match string(3)?.as_str() {
                        "highlight" => HighlightType::Highlight,
                        "spelling-error" => HighlightType::SpellingError,
                        "grammar-error" => HighlightType::GrammarError,
                        _ => return Err(Control::Bail("invalid highlight type".into())),
                    };
                    let Some(Value::Array(payload)) = args.get(4) else {
                        return Err(Control::Bail("invalid highlight ranges".into()));
                    };
                    let mut ranges = Vec::with_capacity(payload.len() as usize);
                    for index in 0..payload.len() {
                        let range = match payload.get(index) {
                            Some(Value::Number(handle)) => HighlightRange::Live(handle as u32),
                            Some(Value::Array(bounds)) if bounds.len() == 4 => {
                                let point = |index| match bounds.get(index) {
                                    Some(Value::Number(value)) => Ok(value),
                                    _ => Err(Control::Bail("invalid static range boundary".into())),
                                };
                                HighlightRange::Static(RangeState {
                                    start_container: point(0)? as u32,
                                    start_offset: point(1)? as usize,
                                    end_container: point(2)? as u32,
                                    end_offset: point(3)? as usize,
                                })
                            }
                            _ => return Err(Control::Bail("invalid highlight range".into())),
                        };
                        ranges.push(range);
                    }
                    document.highlights.set(&name, Highlight { ranges, priority, kind });
                }
                "highlightDelete" => { document.highlights.delete(&string(1)?); }
                _ => document.highlights.clear(),
            }
            Value::Undefined
        }
        "documentElement" => document
            .borrow()
            .document_element()
            .map_or(Value::Null, as_node),
        "body" => document.borrow().body().map_or(Value::Null, as_node),
        "designMode" => Value::String(document.borrow().design_mode().into()),
        "setDesignMode" => {
            document.borrow_mut().set_design_mode(&string(1)?);
            Value::Undefined
        }
        "execCommand" => {
            let mut document = document.borrow_mut();
            let command = string(1)?;
            if command.eq_ignore_ascii_case("bold") || command.eq_ignore_ascii_case("selectAll") {
                flush_style(&mut document, renderer.borrow_mut().as_deref_mut());
            }
            match document.execute_editing_command(&command, &string(2)?) {
                Ok(Some(inserted)) => {
                    let mut tasks = tasks.borrow_mut();
                    for root in inserted {
                        queue_inserted_resources(&document, root, &mut tasks, window);
                    }
                    Value::Bool(true)
                }
                Ok(None) => Value::Bool(false),
                Err(name) => Value::String(name.into()),
            }
        }
        "isContentEditable" => Value::Bool(document.borrow().is_content_editable(node(1)?)),
        "currentScript" => tasks.borrow().current_script.map_or(Value::Null, as_node),
        "getElementById" => document
            .borrow()
            .get_element_by_id(&string(1)?)
            .map_or(Value::Null, as_node),
        "fragmentElementById" => document
            .borrow()
            .fragment_element_by_id(node(1)?, &string(2)?)
            .map_or(Value::Null, as_node),
        "getElementsByTagName" => {
            let document = document.borrow();
            let html_names = match args.get(4) {
                Some(Value::Bool(value)) => *value,
                _ => document.kind() == crate::types::DocumentKind::Html,
            };
            let matches = document.get_elements_by_tag_name_in(node(1)?, &string(2)?,
                matches!(args.get(3), Some(Value::Bool(true))), html_names);
            context.create_array(matches.into_iter().map(as_node).collect())
        }
        "getElementsByClassName" => {
            let document = document.borrow();
            let quirks = match args.get(4) {
                Some(Value::Bool(value)) => *value,
                _ => document.quirks == crate::html::doctype::QuirksMode::Quirks,
            };
            let matches = document.get_elements_by_class_name_in(node(1)?, &string(2)?,
                matches!(args.get(3), Some(Value::Bool(true))), quirks);
            context.create_array(matches.into_iter().map(as_node).collect())
        }
        "querySelector" | "querySelectorAll" | "querySelectorWithin" | "querySelectorAllWithin" => {
            let root = if operation.ends_with("Within") { Some(node(1)?) } else { None };
            let selector = string(if root.is_some() { 2 } else { 1 })?;
            let first = operation == "querySelector" || operation == "querySelectorWithin";
            let Some(nodes) = document.borrow().query_selector_checked(root, &selector, first) else {
                return Ok(Value::String("SyntaxError".into()));
            };
            if first {
                nodes.first().copied().map_or(Value::Null, as_node)
            } else {
                context.create_array(nodes.into_iter().map(as_node).collect())
            }
        }
        "createElement" | "createElementNS" => {
            let mut doc = document.borrow_mut();
            let id = if operation == "createElement" {
                doc.create_element(&string(1)?)
            } else {
                doc.create_element_ns(&string(1)?, &string(2)?)
            };
            if window.is_popup() && doc.tag_name(id) == Some("script")
                && doc.namespace_uri(id).as_deref() == Some("http://www.w3.org/1999/xhtml")
            {
                tasks.borrow_mut().dynamic_modules.get_or_insert_with(Box::default).created(id);
            }
            as_node(id)
        }
        "customElementDefine" => {
            use crate::types::CustomElementError;

            let name = string(1)?;
            let observed = (2..args.len()).map(string).collect::<Result<Vec<_>, _>>()?;
            let reactions = tasks.borrow_mut().custom_element_reactions
                .get_or_insert_with(custom_elements::Reactions::default).clone();
            let definition = custom_elements::Definition { name: name.clone(), observed, reactions };
            match document.borrow_mut().define_custom_element(&name, definition) {
                Ok(()) => Value::Null,
                Err(CustomElementError::InvalidName) => Value::String("SyntaxError".into()),
                Err(CustomElementError::AlreadyDefined) => Value::String("NotSupportedError".into()),
            }
        }
        "customElementComplete" => {
            document.borrow_mut().complete_custom_element_upgrade(node(1)?);
            Value::Undefined
        }
        "customElementUpgrade" => {
            document.borrow_mut().upgrade_custom_elements(node(1)?);
            Value::Undefined
        }
        "head" => document
            .borrow()
            .query_selector("head")
            .map_or(Value::Null, as_node),
        "createTextNode" => as_node(document.borrow_mut().create_text_node(&string(1)?)),
        "getRootNode" => as_node(document.borrow().get_root_node(node(1)?, matches!(args.get(2), Some(Value::Bool(true))))),
        "hasChildNodes" => Value::Bool(document.borrow().has_child_nodes(node(1)?)),
        "normalizeNode" => {
            document.borrow_mut().normalize(node(1)?);
            Value::Undefined
        }
        "isEqualNode" => Value::Bool(document.borrow().is_equal_node(node(1)?, node(2)?)),
        "compareDocumentPosition" => Value::Number(f64::from(document.borrow().compare_document_position(node(1)?, node(2)?))),
        "attachShadow" => {
            use crate::types::{ShadowMode, SlotAssignment};

            let host = node(1)?;
            let mut document = document.borrow_mut();
            let valid_host = document.find_webcore(host).is_some_and(|element| {
                crate::html::post_process::is_valid_shadow_host(
                    element.namespaces.local_name(&element.tag),
                    element.namespaces.namespace(),
                )
            });
            if !valid_host {
                return Ok(Value::Null);
            }
            let mode = if string(2)? == "open" {
                ShadowMode::Open
            } else {
                ShadowMode::Closed
            };
            let slot_assignment = if string(6)? == "manual" {
                SlotAssignment::Manual
            } else {
                SlotAssignment::Named
            };
            let Some(root) = document.attach_shadow(host, mode) else {
                return Ok(Value::Null);
            };
            document.set_shadow_delegates_focus(root, matches!(args.get(3), Some(Value::Bool(true))));
            document.set_shadow_clonable(root, matches!(args.get(4), Some(Value::Bool(true))));
            document.set_shadow_serializable(root, matches!(args.get(5), Some(Value::Bool(true))));
            document.set_shadow_slot_assignment(root, slot_assignment);
            as_node(root)
        }
        "elementShadowRoot" => document.borrow().shadow_root_of(node(1)?).map_or(Value::Null, as_node),
        "shadowRootProperty" => {
            use crate::types::{ShadowMode, SlotAssignment};

            let root = node(1)?;
            let document = document.borrow();
            let Some(host) = document.shadow_root_host(root) else {
                return Ok(Value::Null);
            };
            match string(2)?.as_str() {
                "host" => as_node(host),
                "mode" => document.shadow_root_mode(root).map_or(Value::Null, |mode| {
                    Value::String(match mode {
                        ShadowMode::Open => "open",
                        ShadowMode::Closed => "closed",
                    }.into())
                }),
                "delegatesFocus" => Value::Bool(document.shadow_delegates_focus(root)),
                "clonable" => Value::Bool(document.shadow_clonable(root)),
                "serializable" => Value::Bool(document.shadow_serializable(root)),
                "slotAssignment" => Value::String(match document.shadow_slot_assignment(root) {
                    SlotAssignment::Manual => "manual",
                    SlotAssignment::Named => "named",
                }.into()),
                _ => return Err(Control::Bail("unknown ShadowRoot property".into())),
            }
        }
        "appendCharacterData" => {
            document.borrow_mut().append_data(node(1)?, &string(2)?);
            Value::Undefined
        }
        "nodeType" => Value::Number(f64::from(document.borrow().node_type(node(1)?))),
        "nodeName" => Value::String(document.borrow().node_name(node(1)?).into()),
        "localName" => Value::String(document.borrow().local_name(node(1)?).into()),
        "namespaceURI" => document
            .borrow()
            .namespace_uri(node(1)?)
            .map_or(Value::Null, |text| Value::String(text.into())),
        "parentNode" => match document.borrow().parent_node(node(1)?) {
            0 => Value::Null,
            id => as_node(id),
        },
        "nodeSibling" => {
            let id = node(1)?;
            let next = matches!(args.get(2), Some(Value::Bool(true)));
            let document = document.borrow();
            let sibling = if next { document.next_sibling(id) } else { document.previous_sibling(id) };
            if sibling != 0 {
                as_node(sibling)
            } else {
                // The document and shadow trees also have children outside the arena.
                let siblings = document.child_nodes(document.parent_node(id));
                siblings.iter().position(|&child| child == id)
                    .and_then(|index| if next { index.checked_add(1) } else { index.checked_sub(1) })
                    .and_then(|index| siblings.get(index).copied())
                    .map_or(Value::Null, as_node)
            }
        }
        "childNodes" => context.create_array(
            document
                .borrow()
                .child_nodes(node(1)?)
                .into_iter()
                .map(as_node)
                .collect(),
        ),
        "removeNode" => {
            let mut document = document.borrow_mut();
            document.remove_child(node(1)?);
            window.retire_disconnected_child_documents(&document);
            if let Some(modules) = tasks.borrow_mut().dynamic_modules.as_deref_mut() {
                modules.release_disconnected_blockers(&document);
            }
            Value::Undefined
        }
        "nodeInsertionError" => {
            let parent = node(1)?;
            let child = node(2)?;
            let document = document.borrow();
            let mut ancestor = parent;
            loop {
                if ancestor == child {
                    return Ok(Value::String("HierarchyRequestError".into()));
                }
                let next = document.parent_node(ancestor);
                if next != 0 {
                    ancestor = next;
                } else if let Some(host) = document.shadow_root_host(ancestor) {
                    ancestor = host;
                } else {
                    break;
                }
            }
            if !matches!(args.get(3), Some(Value::Null))
                && document.parent_node(node(3)?) != parent
            {
                return Ok(Value::String("NotFoundError".into()));
            }
            Value::Null
        }
        "insertBefore" => {
            let mut document = document.borrow_mut();
            let parent = node(1)?;
            let child = node(2)?;
            let was_connected = document.is_connected(child);
            let fragment_children = (document.node_type(child) == 11).then(|| {
                queue_inserted_svg_uses(&document, child, &mut tasks.borrow_mut());
                document.child_nodes(child)
            });
            if matches!(args.get(3), Some(Value::Null)) {
                document.append_child(parent, child);
            } else {
                document.insert_before(parent, child, node(3)?);
            }
            if !was_connected {
                let mut tasks = tasks.borrow_mut();
                queue_inserted_resources(&document, child, &mut tasks, window);
                for root in fragment_children.into_iter().flatten() {
                    queue_inserted_stylesheets(&document, root, &mut tasks);
                    queue_inserted_module_scripts(&document, root, &mut tasks, window);
                }
            }
            Value::Undefined
        }
        "getAttributeNS" => document
            .borrow()
            .get_attribute_ns(node(1)?, &string(2)?, &string(3)?)
            .map_or(Value::Null, |text| Value::String(text.into())),
        "setAttributeNS" | "removeAttributeNS" => {
            let id = node(1)?;
            let namespace = string(2)?;
            let name = string(3)?;
            let href = match (namespace.as_str(), name.rsplit(':').next()) {
                ("", Some("href")) => "href",
                ("http://www.w3.org/1999/xlink", Some("href")) => "xlink:href",
                _ => "",
            };
            let mut document = document.borrow_mut();
            let before = svg_resource_source(&document, id, href);
            let attribute = if namespace.is_empty() { name.as_str() } else { "" };
            let sheet_before = stylesheet_link_attribute_url(&document, id, attribute);
            if sheet_before.is_some() { document.track_existing_stylesheet_link(id); }
            if operation == "setAttributeNS" {
                document.set_attribute_ns(id, &namespace, &name, &string(4)?);
            } else {
                document.remove_attribute_ns(id, &namespace, &name);
            }
            let after = svg_resource_source(&document, id, href);
            let mut tasks = tasks.borrow_mut();
            if before != after && let Some(origin) = window.available_image_origin() {
                tasks.html_images.install_available_svg_raster(&mut document, id, &origin);
            }
            queue_svg_resource_change(&mut tasks, id, before, after);
            queue_stylesheet_link_change(&mut tasks, id, sheet_before,
                stylesheet_link_attribute_url(&document, id, attribute));
            Value::Undefined
        }
        "mediaPlay" => Value::Bool(document.borrow_mut().media_play(node(1)?)),
        "mediaPause" => {
            document.borrow_mut().media_pause(node(1)?);
            Value::Undefined
        }
        "parseDetachedDocument" => {
            let text = string(1)?;
            let mime = string(2)?;
            let mut document = document.borrow_mut();
            let base = document.base_url.clone();
            let parsed = match mime.as_str() {
                "text/html" => crate::html::public_api::parse_html_with_base(&text, &base),
                "image/svg+xml" => {
                    crate::html::public_api::parse_svg_document_with_resource_hooks_defer_cascade(
                        &text,
                        &base,
                        Rc::new(RefCell::new(base.clone())),
                        |_, _| {},
                    )
                }
                _ => {
                    return Err(Control::Bail(format!(
                        "unsupported DOMParser MIME type {mime}"
                    )));
                }
            };
            parsed.document_element().map_or(Value::Null, |root| {
                let imported = document.import_node_from(&parsed, root, true);
                if mime == "text/html" {
                    for details in document.query_selector_all_within(imported, "details[open]") {
                        document.queue_details_toggle(details, true);
                    }
                }
                as_node(imported)
            })
        }
        "createFragment" => as_node(document.borrow_mut().create_document_fragment()),
        "templateContent" => {
            let fragment = document.borrow_mut().template_content(node(1)?);
            if fragment == 0 { Value::Null } else { as_node(fragment) }
        }
        "xmlSerialize" => Value::String(
            document
                .borrow()
                .xml_serialize(node(1)?)
                .map_err(|message| Control::Bail(message.into()))?
                .into(),
        ),
        "svgTotalLength" => document
            .borrow()
            .svg_total_length(node(1)?)
            .map_or(Value::Null, |length| Value::Number(f64::from(length))),
        "svgPointAtLength" => {
            let id = node(1)?;
            let distance = number(2)? as f32;
            let mut document = document.borrow_mut();
            flush_style(&mut document, renderer.borrow_mut().as_deref_mut());
            document.svg_point_at_length(id, distance).map_or(Value::Null, |(x, y)| {
                context.create_array(vec![Value::Number(f64::from(x)), Value::Number(f64::from(y))])
            })
        }
        "svgIsPointInFill" | "svgIsPointInStroke" => {
            let id = node(1)?;
            let point = (number(2)?, number(3)?);
            let mut document = document.borrow_mut();
            flush_style(&mut document, renderer.borrow_mut().as_deref_mut());
            let contains = if operation == "svgIsPointInFill" {
                document.svg_is_point_in_fill(id, point)
            } else {
                document.svg_is_point_in_stroke(id, point)
            };
            contains.map_or(Value::Null, Value::Bool)
        }
        "svgCurrentTranslate" => {
            let document = document.borrow();
            let id = node(1)?;
            let (x, y) = if document.document_element() == Some(id) {
                document
                    .get_node(id)
                    .and_then(|node| node.svg_document.as_deref())
                    .and_then(|svg| svg.current_view)
                    .map_or((0.0, 0.0), |(x, y, _)| (x, y))
            } else {
                (0.0, 0.0)
            };
            context.create_array(vec![
                Value::Number(f64::from(x)),
                Value::Number(f64::from(y)),
            ])
        }
        "setSvgCurrentTranslate" => {
            document.borrow_mut().set_svg_current_translate(
                node(1)?,
                number(2)? as f32,
                number(3)? as f32,
            );
            Value::Undefined
        }
        "svgCurrentScale" => {
            Value::Number(f64::from(document.borrow().svg_current_scale(node(1)?)))
        }
        "setSvgCurrentScale" => {
            document
                .borrow_mut()
                .set_svg_current_scale(node(1)?, number(2)? as f32);
            Value::Undefined
        }
        "svgTime" => Value::Number(f64::from(
            document
                .borrow()
                .svg_animation_current_time(node(1)?)
                .unwrap_or(0.0),
        )),
        "svgAnimationsPaused" => Value::Bool(document.borrow().svg_animations_paused(node(1)?)),
        "svgPause" => {
            document.borrow_mut().svg_set_animations_paused(
                node(1)?, matches!(args.get(2), Some(Value::Bool(true))));
            Value::Undefined
        }
        "svgSetTime" => {
            document
                .borrow_mut()
                .svg_set_current_time(node(1)?, number(2)? as f32);
            Value::Undefined
        }
        "svgBegin" | "svgEnd" => {
            let mut document = document.borrow_mut();
            if operation == "svgBegin" {
                document.svg_begin_element_at(node(1)?, number(2)? as f32);
            } else {
                document.svg_end_element_at(node(1)?, number(2)? as f32);
            }
            Value::Undefined
        }
        "cssPropertyKnown" => Value::Bool(
            crate::css::properties::resolve(&string(1)?)
                != crate::css::properties::PropertyId::Unknown,
        ),
        "computedStyleLonghands" => context.create_array(
            crate::dom::style_declaration::computed_longhand_names().iter()
                .map(|&name| Value::String(name.into())).collect(),
        ),
        "innerHTML" => Value::String(document.borrow().inner_html(node(1)?).into()),
        "outerHTML" => Value::String(document.borrow().outer_html(node(1)?).into()),
        "setInnerHTML" => {
            let mut document = document.borrow_mut();
            let id = node(1)?;
            document.set_inner_html(id, &string(2)?);
            window.retire_disconnected_child_documents(&document);
            {
                let mut tasks = tasks.borrow_mut();
                if let Some(modules) = tasks.dynamic_modules.as_deref_mut() {
                    modules.release_disconnected_blockers(&document);
                }
                prepare_dynamic_module(&document, id, &mut tasks, window);
            }
            if document.is_connected(id) {
                queue_inserted_stylesheets(&document, id, &mut tasks.borrow_mut());
                for child in document.get_elements_by_tag_name_in(id, "use", false, false) {
                    if let Some(source) = svg_resource_source(&document, child, "href") {
                        tasks.borrow_mut().svg_resource_loads.insert(child, source);
                    }
                }
            }
            Value::Undefined
        }
        "parserWriteMarkup" => {
            let marker = tasks.borrow().parser_write_anchor;
            let mut document = document.borrow_mut();
            let Some(marker) = marker.filter(|&id| document.is_connected(id)) else {
                return Ok(Value::String("InvalidStateError".into()));
            };
            match document.insert_adjacent_html(marker, "beforebegin", &string(1)?) {
                Ok(inserted) => {
                    let mut tasks = tasks.borrow_mut();
                    for root in inserted { queue_inserted_resources(&document, root, &mut tasks, window); }
                    Value::Null
                }
                Err(name) => Value::String(name.into()),
            }
        }
        "insertAdjacentHTML" => {
            let mut document = document.borrow_mut();
            match document.insert_adjacent_html(node(1)?, &string(2)?, &string(3)?) {
                Ok(inserted) => {
                    let mut tasks = tasks.borrow_mut();
                    for root in inserted {
                        queue_inserted_resources(&document, root, &mut tasks, window);
                    }
                    Value::Null
                }
                Err(name) => Value::String(name.into()),
            }
        }
        "matches" => Value::Bool(document.borrow().matches(node(1)?, &string(2)?)),
        "closest" => document
            .borrow()
            .closest(node(1)?, &string(2)?)
            .map_or(Value::Null, as_node),
        "contains" => Value::Bool(document.borrow().contains(node(1)?, node(2)?)),
        "connected" => Value::Bool(document.borrow().is_connected(node(1)?)),
        "dialogShowModal" | "dialogClose" => {
            let id = node(1)?;
            let mut document = document.borrow_mut();
            let open = document.dialog_open(id);
            if operation == "dialogShowModal" {
                if open {
                    let modal = document.find_webcore(id).is_some_and(|element|
                        element.top_layer_kind == Some(crate::types::TopLayerKind::ModalDialog));
                    return Ok(if modal { Value::Null } else { Value::String("InvalidStateError".into()) });
                }
                if !document.is_connected(id) || document.popover_open(id) {
                    return Ok(Value::String("InvalidStateError".into()));
                }
                document.show_dialog(id, true);
                if document.dialog_open(id) {
                    flush_style(&mut document, renderer.borrow_mut().as_deref_mut());
                }
            } else if open {
                if !matches!(args.get(2), Some(Value::Null)) {
                    document.set_dialog_return_value(id, &string(2)?);
                }
                document.close_dialog(id);
            }
            Value::Null
        }
        "focus" | "blur" => {
            if operation == "focus" {
                document.borrow_mut().focus(node(1)?);
            } else {
                document.borrow_mut().blur(node(1)?);
            }
            Value::Undefined
        }
        "activeElement" => {
            let document = document.borrow();
            document.active_element_in_tree(document.document_node()).map_or(Value::Null, as_node)
        }
        "shadowActiveElement" => document.borrow().shadow_active_element(node(1)?).map_or(Value::Null, as_node),
        "scriptSourceUrl" => {
            let doc = document.borrow();
            let source = doc.get_attribute(node(1)?, "src");
            let base = document_location_base(&doc, window.url());
            Value::String(source.map_or_else(String::new, |source| {
                reqwest::Url::parse(base).and_then(|base| base.join(&source))
                    .or_else(|_| reqwest::Url::parse(&source))
                    .map_or(source, |url| url.to_string())
            }).into())
        }
        "scriptBlockingTokens" => {
            use crate::dom::token_list::TokenError;

            let id = node(1)?;
            let action = string(2)?;
            let mut doc = document.borrow_mut();
            let mut tokens = doc.blocking_tokens_mut(id);
            let result = match action.as_str() {
                "value" => return Ok(Value::String(tokens.value().into())),
                "setValue" => {
                    tokens.set_value(&string(3)?);
                    return Ok(Value::Undefined);
                }
                "length" => return Ok(Value::Number(tokens.length() as f64)),
                "item" => return Ok(tokens.item(number(3)? as usize)
                    .map_or(Value::Null, |value| Value::String(value.into()))),
                "values" => return Ok(context.create_array(tokens.values().into_iter()
                    .map(|value| Value::String(value.into())).collect())),
                "contains" => return Ok(Value::Bool(tokens.contains(&string(3)?))),
                "supports" => return Ok(Value::Bool(tokens.supports(&string(3)?).unwrap_or(false))),
                "add" | "remove" => {
                    let values = (3..args.len()).map(string).collect::<Result<Vec<_>, _>>()?;
                    let values: Vec<_> = values.iter().map(String::as_str).collect();
                    if action == "add" { tokens.add(&values) } else { tokens.remove(&values) }
                        .map(|()| Value::Null)
                }
                "replace" => tokens.replace(&string(3)?, &string(4)?).map(Value::Bool),
                "toggle" => {
                    let force = match args.get(4) {
                        Some(Value::Bool(value)) => Some(*value),
                        _ => None,
                    };
                    tokens.toggle(&string(3)?, force).map(Value::Bool)
                }
                _ => return Err(Control::Bail("unknown script blocking token operation".into())),
            };
            result.unwrap_or_else(|error| Value::String(match error {
                TokenError::Syntax => "SyntaxError",
                TokenError::InvalidCharacter => "InvalidCharacterError",
            }.into()))
        }
        "documentHidden" => Value::Bool(document.borrow().document_hidden()),
        "viewportScrollX" => Value::Number(f64::from(document.borrow().scroll_x)),
        "viewportScrollY" => Value::Number(f64::from(document.borrow().scroll_y)),
        "viewportWidth" => Value::Number(f64::from(document.borrow().viewport_w.round())),
        "viewportHeight" => Value::Number(f64::from(document.borrow().viewport_h.round())),
        "scrollingElement" => scrolling_element(&document.borrow()).map_or(Value::Null, as_node),
        "scrollIntoView" => {
            let id = node(1)?;
            let mut document = document.borrow_mut();
            flush_style(&mut document, renderer.borrow_mut().as_deref_mut());
            let call_started = Instant::now();
            if matches!(args.get(2), Some(Value::Bool(true))) {
                if document.node_type(id) == 1 && document.is_connected(id) {
                    document.scroll_into_view_inner_aligned(id, true);
                }
            } else {
                document.scroll_into_view(id);
            }
            for state in &mut document.smooth_scrolls {
                if state.start_time >= call_started {
                    state.start_time = now;
                }
            }
            tasks.borrow_mut().used_scroll = true;
            Value::Undefined
        }
        "scrollTo" | "scrollBy" | "frameScrollTo" => {
            let element = if matches!(args.get(1), Some(Value::Null)) {
                None
            } else {
                Some(node(1)?)
            };
            let axis = |index| {
                if matches!(args.get(index), Some(Value::Null)) {
                    Ok(None)
                } else {
                    number(index).map(|value| Some(value as f32))
                }
            };
            let options = ScrollToOptions {
                left: axis(2)?,
                top: axis(3)?,
                behavior: match string(4)?.as_str() {
                    "smooth" => ScrollBehavior::Smooth,
                    "instant" => ScrollBehavior::Instant,
                    _ => ScrollBehavior::Auto,
                },
            };
            if operation == "frameScrollTo" {
                let target = node(1)?;
                if let Err(error) = window.with_accessible_child(&document.borrow(), target, |frame| {
                    scroll_document(&mut frame.doc, Some(&mut frame.renderer), None, false, options, now);
                }) {
                    return Ok(Value::String(error.into()));
                }
            } else {
                scroll_document(&mut document.borrow_mut(), renderer.borrow_mut().as_deref_mut(),
                    element, operation == "scrollBy", options, now);
            }
            tasks.borrow_mut().used_scroll = true;
            Value::Undefined
        }
        "getTextContent" => Value::String(document.borrow().text_content(node(1)?).into()),
        "elementClickDisabled" => Value::Bool(document.borrow().is_actually_disabled(node(1)?)),
        "activateClickedElement" => {
            let id = node(1)?;
            let mut document = document.borrow_mut();
            flush_style(&mut document, renderer.borrow_mut().as_deref_mut());
            if document.get_node(id).is_some_and(crate::types::is_submit_button)
                && let Some(form) = document.form_owner(id)
                && !document.validate_user_form_submission(form, id)
            {
                return Ok(Value::Undefined);
            }
            if document.get_node(id).is_some() {
                document.activate_control_click(id);
            }
            Value::Undefined
        }
        "getInnerText" => {
            let mut document = document.borrow_mut();
            flush_style(&mut document, renderer.borrow_mut().as_deref_mut());
            Value::String(document.inner_text(node(1)?).into())
        }
        "setInnerText" | "setTextContent" => {
            let mut document = document.borrow_mut();
            let id = node(1)?;
            let text = string(2)?;
            if operation == "setInnerText" {
                document.set_inner_text(id, &text);
            } else {
                document.set_text_content(id, &text);
            }
            window.retire_disconnected_child_documents(&document);
            let mut tasks = tasks.borrow_mut();
            if let Some(modules) = tasks.dynamic_modules.as_deref_mut() {
                modules.release_disconnected_blockers(&document);
            }
            prepare_dynamic_module(&document, id, &mut tasks, window);
            Value::Undefined
        }
        "appendChild" => {
            let mut document = document.borrow_mut();
            let child = node(2)?;
            let was_connected = document.is_connected(child);
            let fragment_children = (document.node_type(child) == 11).then(|| {
                queue_inserted_svg_uses(&document, child, &mut tasks.borrow_mut());
                document.child_nodes(child)
            });
            document.append_child(node(1)?, child);
            if !was_connected {
                let mut tasks = tasks.borrow_mut();
                queue_inserted_resources(&document, child, &mut tasks, window);
                for root in fragment_children.into_iter().flatten() {
                    queue_inserted_stylesheets(&document, root, &mut tasks);
                    queue_inserted_module_scripts(&document, root, &mut tasks, window);
                }
            }
            Value::Undefined
        }
        "getAttribute" => document
            .borrow()
            .get_attribute(node(1)?, &string(2)?)
            .map_or(Value::Null, |text| Value::String(text.into())),
        "setAttribute" | "removeAttribute" => {
            let id = node(1)?;
            let name = string(2)?;
            let mut document = document.borrow_mut();
            let before = svg_resource_source(&document, id, &name);
            let image_before = images::source(&document, id, &name);
            let sheet_before = stylesheet_link_attribute_url(&document, id, &name);
            if sheet_before.is_some() { document.track_existing_stylesheet_link(id); }
            let frame_before = if (name.eq_ignore_ascii_case("src")
                || name.eq_ignore_ascii_case("srcdoc"))
                && matches!(document.tag_name(id), Some("iframe" | "frame"))
            {
                Some(crate::script_replay::frame_source(&document, id))
            } else {
                None
            };
            if operation == "setAttribute" {
                document.set_attribute(id, &name, &string(3)?);
            } else {
                document.remove_attribute(id, &name);
            }
            let after = svg_resource_source(&document, id, &name);
            let mut tasks = tasks.borrow_mut();
            if before != after && let Some(origin) = window.available_image_origin() {
                tasks.html_images.install_available_svg_raster(&mut document, id, &origin);
            }
            queue_svg_resource_change(&mut tasks, id, before, after);
            let image_after = images::source(&document, id, &name);
            if image_before != image_after {
                let origin = window.available_image_origin();
                tasks.html_images.changed(&mut document, id, image_before, image_after, origin.as_deref(),
                    || window.resource_wakeup());
            }
            queue_stylesheet_link_change(&mut tasks, id, sheet_before,
                stylesheet_link_attribute_url(&document, id, &name));
            if matches!(name.as_str(), "src" | "type") {
                prepare_dynamic_module(&document, id, &mut tasks, window);
            }
            if frame_before
                .is_some_and(|before| before != crate::script_replay::frame_source(&document, id))
            {
                tasks.frame_loads.insert(id);
            }
            Value::Undefined
        }
        "inputType" => {
            let replacement = (args.len() > 2).then(|| string(2)).transpose()?;
            input_type_call(&mut document.borrow_mut(), node(1)?, replacement)
        }
        "setControlSelectionRange" => {
            let id = node(1)?;
            let start = node(2)?;
            let end = node(3)?;
            let direction = if matches!(args.get(4), None | Some(Value::Null)) {
                None
            } else {
                Some(string(4)?)
            };
            let mut document = document.borrow_mut();
            if !matches!(document.tag_name(id), Some("input" | "textarea")) {
                Value::Undefined
            } else if document.set_selection_range(id, start, end, direction.as_deref()) {
                Value::Null
            } else {
                Value::String("InvalidStateError".into())
            }
        }
        "inputValue" => {
            let value = (args.len() > 2).then(|| string(2)).transpose()?;
            input_value_call(&mut document.borrow_mut(), node(1)?, value.as_deref())
        }
        "inputIndeterminate" => {
            let replacement = args.get(2).map(|value| matches!(value, Value::Bool(true)));
            input_indeterminate_call(&mut document.borrow_mut(), node(1)?, replacement)
        }
        "imageProperty" => {
            let id = node(1)?;
            let document = document.borrow();
            if document.tag_name(id) != Some("img") {
                Value::Undefined
            } else {
                match string(2)?.as_str() {
                    "complete" => Value::Bool(!tasks.borrow().html_images.is_revalidating(id)
                        && document.image_complete(id).unwrap_or(true)),
                    "currentSrc" => Value::String(document.image_current_src(id).unwrap_or_default().into()),
                    "naturalWidth" => Value::Number(document.image_natural_size(id).0 as f64),
                    "naturalHeight" => Value::Number(document.image_natural_size(id).1 as f64),
                    _ => Value::Undefined,
                }
            }
        }
        "inlineStyleGet" => Value::String(
            document
                .borrow()
                .get_style_property(node(1)?, &string(2)?)
                .unwrap_or_default()
                .into(),
        ),
        "inlineStyleSet" => {
            document
                .borrow_mut()
                .set_style_property(node(1)?, &string(2)?, &string(3)?);
            Value::Undefined
        }
        "inlineStyleRemove" => Value::String(
            document
                .borrow_mut()
                .remove_style_property(node(1)?, &string(2)?)
                .unwrap_or_default()
                .into(),
        ),
        "inlineStylePriority" => Value::String(
            document
                .borrow()
                .get_style_property_priority(node(1)?, &string(2)?)
                .unwrap_or_default()
                .into(),
        ),
        "inlineStyleItem" => Value::String(
            document
                .borrow()
                .style_property_item(node(1)?, number(2)? as usize)
                .unwrap_or_default()
                .into(),
        ),
        "inlineStyleLength" => Value::Number(document.borrow().style_property_len(node(1)?) as f64),
        "inlineStyleText" => Value::String(document.borrow().style_css_text(node(1)?).into()),
        "setStyleText" => {
            document
                .borrow_mut()
                .set_style_css_text(node(1)?, &string(2)?);
            Value::Undefined
        }
        "hitTest" => {
            let mut document = document.borrow_mut();
            flush_style(&mut document, renderer.borrow_mut().as_deref_mut());
            document
                .element_from_point(number(1)? as f32, number(2)? as f32)
                .map_or(Value::Null, as_node)
        }
        "hitTestAll" => {
            let mut document = document.borrow_mut();
            flush_style(&mut document, renderer.borrow_mut().as_deref_mut());
            let x = number(1)? as f32;
            let y = number(2)? as f32;
            let ids = if matches!(args.get(3), Some(Value::Null)) {
                document.elements_from_point(x, y)
            } else {
                document.elements_from_point_in_scope(x, y, node(3)?)
            };
            context.create_array(ids.into_iter().map(as_node).collect())
        }
        "iframeHitTestAll" => {
            let generation = node(1)?;
            let x = number(2)? as f32;
            let y = number(3)? as f32;
            if window.iframe_document_window(&document.borrow(), generation).is_none() {
                return Ok(context.create_array(Vec::new()));
            }
            let values = window.with_iframe_document(generation, |frame| {
                frame.doc.update_computed_style(frame.renderer.layout_engine());
                frame.doc.elements_from_point(x, y)
            }).unwrap_or_default();
            context.create_array(values.into_iter().map(as_node).collect())
        }
        "svgObjectDocumentRoot" => {
            let owner = node(1)?;
            let result = svg_object_documents.borrow().as_ref()
                .and_then(|objects| objects.current_root(&document.borrow(), owner));
            result.map_or(Value::Null, |(record, root)| context.create_array(vec![as_node(record), as_node(root)]))
        }
        "svgObjectRootGetAttribute" | "svgObjectRootSetAttribute" | "svgObjectRootRemoveAttribute" => {
            let (record, root, attribute) = (node(1)?, node(2)?, string(3)?);
            let mut objects = svg_object_documents.borrow_mut();
            let Some(child) = objects.as_mut().and_then(|objects| objects.document_for_root(record, root)) else {
                return Ok(Value::Null);
            };
            match operation.as_str() {
                "svgObjectRootGetAttribute" => child.get_attribute(root, &attribute)
                    .map_or(Value::Null, |value| Value::String(value.into())),
                "svgObjectRootSetAttribute" => {
                    child.set_attribute(root, &attribute, &string(4)?);
                    Value::Undefined
                }
                _ => {
                    child.remove_attribute(root, &attribute);
                    Value::Undefined
                }
            }
        }
        "svgTransformList" => {
            let source = string(1)?;
            let mut components = Vec::new();
            if crate::svg::path::visit_transform_list(&source, |name, args, text, matrix| {
                let (kind, angle) = match name {
                    "matrix" => (1, 0.0),
                    "translate" => (2, 0.0),
                    "scale" => (3, 0.0),
                    "rotate" => (4, args[0]),
                    "skewX" => (5, args[0]),
                    "skewY" => (6, args[0]),
                    _ => unreachable!("validated SVG transform"),
                };
                let mut item = vec![Value::Number(f64::from(kind)), Value::Number(f64::from(angle)),
                    Value::String(text.into())];
                item.extend([matrix.sx, matrix.ky, matrix.kx, matrix.sy, matrix.tx, matrix.ty]
                    .into_iter().map(|value| Value::Number(f64::from(value))));
                components.push(context.create_array(item));
            }).is_none() {
                components.clear();
            }
            context.create_array(components)
        }
        "svgBBox" => {
            let id = node(1)?;
            let mut document = document.borrow_mut();
            if document.namespace_uri(id).as_deref() != Some("http://www.w3.org/2000/svg") {
                Value::Null
            } else {
                flush_style(&mut document, renderer.borrow_mut().as_deref_mut());
                let fill = !matches!(args.get(2), Some(Value::Bool(false)));
                let stroke = matches!(args.get(3), Some(Value::Bool(true)));
                let bbox = document.svg_get_bbox_with_fill_stroke(id, fill, stroke);
                context.create_array([bbox.x, bbox.y, bbox.w, bbox.h].into_iter()
                    .map(|component| Value::Number(f64::from(component))).collect())
            }
        }
        "svgIntersectionList" => {
            let svg = node(1)?;
            let rect = crate::types::Rect::new(
                number(2)? as f32,
                number(3)? as f32,
                number(4)? as f32,
                number(5)? as f32,
            );
            let reference = if matches!(args.get(6), None | Some(Value::Null)) {
                None
            } else {
                Some(node(6)?)
            };
            let mut document = document.borrow_mut();
            if document.tag_name(svg) != Some("svg")
                || document.namespace_uri(svg).as_deref() != Some("http://www.w3.org/2000/svg")
            {
                Value::Null
            } else {
                flush_style(&mut document, renderer.borrow_mut().as_deref_mut());
                let matches = document.svg_get_intersection_list(svg, rect, reference);
                context.create_array(matches.into_iter().map(as_node).collect())
            }
        }
        "computedStyleMapValues" => {
            let name = string(2)?;
            let custom = name.starts_with("--");
            let name = if custom { name } else { name.to_ascii_lowercase() };
            if !custom && crate::css::properties::resolve(&name) == crate::css::properties::PropertyId::Unknown {
                Value::Null
            } else {
                let mut document = document.borrow_mut();
                flush_style(&mut document, renderer.borrow_mut().as_deref_mut());
                let value = document.typed_computed_property_current(node(1)?, &name);
                let entries = value.as_deref().map(|value| {
                    let image_property = matches!(name.as_str(), "background-image" | "border-image-source" | "list-style-image" | "mask-image");
                    let values = if matches!(name.as_str(), "background-image" | "mask-image") {
                        crate::css::value_parse::split_top_level_commas(value)
                    } else {
                        vec![value]
                    };
                    values.into_iter().map(|value| {
                        let value = value.trim();
                        let image = image_property && value != "none";
                        let url = image.then(|| crate::css::parse_url_function(value))
                            .flatten().filter(|(_, end)| *end == value.len()).map(|(url, _)| url);
                        context.create_array(vec![
                            Value::String(value.into()),
                            Value::Bool(image),
                            url.map_or(Value::Null, |url| Value::String(url.into())),
                        ])
                    }).collect()
                }).unwrap_or_default();
                context.create_array(entries)
            }
        }
        "computedStyleGet" | "computedStyleCustomNames" | "bounds" | "clientRects" | "offsetWidth" | "offsetHeight" | "offsetLeft"
        | "offsetTop" | "offsetParent" | "clientWidth" | "clientHeight" | "clientLeft"
        | "clientTop" | "scrollLeft" | "scrollTop" | "scrollWidth" | "scrollHeight" => {
            let mut document = document.borrow_mut();
            let id = node(1)?;
            if let Some(renderer) = renderer.borrow_mut().as_deref_mut() {
                document.update_computed_style(renderer.layout_engine());
            } else {
                document.flush_standalone_computed_style();
            }
            match operation.as_str() {
                "computedStyleCustomNames" => document.computed_style_custom_names_current(id, &string(2)?)
                    .map_or(Value::Null, |names| context.create_array(
                        names.into_iter().map(|name| Value::String(name.into())).collect(),
                    )),
                "offsetLeft" => Value::Number(f64::from(document.offset_left(id).round())),
                "offsetTop" => Value::Number(f64::from(document.offset_top(id).round())),
                "offsetParent" => document.offset_parent(id).map_or(Value::Null, as_node),
                "clientWidth" | "clientHeight" | "clientLeft" | "clientTop"
                | "scrollLeft" | "scrollTop" | "scrollWidth" | "scrollHeight" => {
                    element_scroll_metric(&document, id, &operation)
                }
                "offsetWidth" => Value::Number(f64::from(document.offset_width(id).round())),
                "offsetHeight" => Value::Number(f64::from(document.offset_height(id).round())),
                "clientRects" => client_rect_values(context, &document, id),
                "bounds" => rect_values(context, document.get_bounding_client_rect(id).unwrap_or_default()),
                _ => {
                    let property = string(2)?;
                    let value = if args.len() > 3 {
                        document.computed_style_pseudo_property_current(id, &string(3)?, &property)
                    } else {
                        document.computed_style_property_current(id, &property)
                    };
                    Value::String(value.into())
                }
            }
        }
        "shadowStyleSheets" => {
            let document = document.borrow();
            let owners = document.shadow_root_host(node(1)?)
                .filter(|host| document.is_connected(*host))
                .map_or_else(Vec::new, |host| document.shadow_style_sheet_owners(host));
            context.create_array(owners.into_iter()
                .filter(|owner| document.with_shadow_style_sheet(*owner, |_| ()).is_some())
                .map(as_node)
                .collect())
        }
        "shadowElementSheet" => Value::Bool(document.borrow().with_shadow_style_sheet(node(1)?, |_| ()).is_some()),
        "pageSheets" => context.create_array(
            document
                .borrow()
                .style_sheet_list()
                .into_iter()
                .map(|entry| Value::Number(entry.slot as f64))
                .collect(),
        ),
        "elementSheet" => {
            let owner = node(1)?;
            document
                .borrow()
                .style_sheet_list()
                .into_iter()
                .find(|entry| entry.owner == Some(owner))
                .map_or(Value::Null, |entry| Value::Number(entry.slot as f64))
        }
        "retainAuthorSheet" => {
            document.borrow_mut().constructed_sheets.retain_author_handle(node(1)? as usize);
            Value::Undefined
        }
        "sheetOwner" => {
            let id = node(1)?;
            let document = document.borrow();
            if matches!(args.get(2), Some(Value::String(kind)) if kind.as_ref() == "shadow") {
                document.with_shadow_style_sheet(id, |_| as_node(id)).unwrap_or(Value::Null)
            } else {
                document.style_sheet_list().into_iter().find(|entry| entry.slot == id as usize)
                    .and_then(|entry| entry.owner).map_or(Value::Null, as_node)
            }
        }
        "sheetCreate" => as_node(
            document.borrow_mut().create_constructed_sheet(
                match args.get(1) {
                    Some(Value::Null) => None,
                    _ => Some(string(1)?),
                }
                .as_deref(),
            ),
        ),
        "sheetReplace" => {
            document
                .borrow_mut()
                .replace_constructed_sheet(node(1)?, &string(2)?);
            Value::Undefined
        }
        "sheetRules" => {
            let document = document.borrow();
            let id = node(1)?;
            let constructed = matches!(args.get(2), Some(Value::Bool(true)));
            let path = (3..args.len())
                .map(|index| number(index).map(|value| value as usize))
                .collect::<Result<Vec<_>, _>>()?;
            let read = |sheet: &crate::css::Stylesheet| sheet.grouped_css_rules(&path);
            let shadow = matches!(args.get(2), Some(Value::String(kind)) if kind.as_ref() == "shadow");
            let rules = if shadow {
                document.with_shadow_style_sheet(id, read).flatten()
            } else if constructed {
                document.constructed_sheets.get(id).and_then(|entry| read(&entry.sheet))
            } else {
                document.with_author_style_sheet(id as usize, read).flatten()
            };
            rules.map_or(Value::Null, |rules| {
                context.create_array(
                    rules
                        .into_iter()
                        .map(|text| Value::String(text.into()))
                        .collect(),
                )
            })
        }
        "sheetViewTransition" => {
            let document = document.borrow();
            let id = node(1)?;
            let path = (3..args.len())
                .map(|index| number(index).map(|value| value as usize))
                .collect::<Result<Vec<_>, _>>()?;
            let descriptors = |sheet: &crate::css::Stylesheet| {
                let rule = sheet.cssom_view_transition_rule_at(&path)?;
                Some((rule.navigation_text(), rule.types_list()))
            };
            let parsed = match args.get(2) {
                Some(Value::String(kind)) if kind.as_ref() == "shadow" => {
                    document.with_shadow_style_sheet(id, descriptors).flatten()
                }
                Some(Value::Bool(true)) => document.constructed_sheets.get(id)
                    .and_then(|entry| descriptors(&entry.sheet)),
                _ => document.sheet_view_transition_descriptors(id as usize, &path),
            };
            parsed.map_or(Value::Null, |(navigation, types)| {
                let types = context.create_array(types.into_iter().map(|value| Value::String(value.into())).collect());
                context.create_array(vec![Value::String(navigation.into()), types])
            })
        }
        "sheetGroup" => {
            let document = document.borrow();
            let id = node(1)?;
            let path = (3..args.len())
                .map(|index| number(index).map(|value| value as usize))
                .collect::<Result<Vec<_>, _>>()?;
            let group = if matches!(args.get(2), Some(Value::String(kind)) if kind.as_ref() == "shadow") {
                document.with_shadow_style_sheet(id, |sheet| sheet.cssom_group_at(&path).cloned()).flatten()
            } else if matches!(args.get(2), Some(Value::Bool(true))) {
                document
                    .constructed_sheets
                    .get(id)
                    .and_then(|entry| entry.sheet.cssom_group_at(&path))
                    .cloned()
            } else {
                document.with_author_style_sheet(id as usize, |sheet| sheet.cssom_group_at(&path).cloned()).flatten()
            };
            group.map_or(Value::Null, |group| {
                let container = group.container_name_and_query();
                let conditions = group.container_conditions();
                Value::String(
                    serde_json::json!({
                        "conditionText": group.condition_text(),
                        "container": container,
                        "conditions": conditions,
                    })
                    .to_string()
                    .into(),
                )
            })
        }
        "ruleStyleGet" | "ruleStyleSet" | "ruleStyleRemove" | "ruleStylePriority" => {
            let mut document = document.borrow_mut();
            let slot = node(1)? as usize;
            let name = string(2)?;
            let value = string(3)?;
            let priority = string(4)?;
            let path = (5..args.len())
                .map(|index| number(index).map(|value| value as usize))
                .collect::<Result<Vec<_>, _>>()?;
            let Some(index) = document
                .style_sheet_list()
                .iter()
                .position(|entry| entry.slot == slot)
            else {
                return Ok(Value::String("".into()));
            };
            let property = || document.sheet_rule_property_at(index, &path, &name);
            match operation.as_str() {
                "ruleStyleGet" => {
                    Value::String(property().map_or_else(String::new, |(text, _)| text).into())
                }
                "ruleStylePriority" => Value::String(
                    if property().is_some_and(|(_, important)| important) {
                        "important"
                    } else {
                        ""
                    }
                    .into(),
                ),
                "ruleStyleSet" => {
                    document.sheet_set_rule_property_at(index, &path, &name, &value, &priority);
                    Value::Undefined
                }
                _ => {
                    let prior = property().map_or_else(String::new, |(text, _)| text);
                    document.sheet_set_rule_property_at(index, &path, &name, "", "");
                    Value::String(prior.into())
                }
            }
        }
        "pageRuleStyle" => {
            let id = node(1)?;
            let constructed = matches!(args.get(2), Some(Value::Bool(true)));
            let margin = matches!(args.get(3), Some(Value::Bool(true)));
            let action = string(4)?;
            let name = string(5)?.to_ascii_lowercase();
            let text = string(6)?;
            let priority = string(7)?;
            let path = (8..args.len())
                .map(|index| number(index).map(|value| value as usize))
                .collect::<Result<Vec<_>, _>>()?;
            let (margin_index, path) = if margin {
                let Some((&index, path)) = path.split_last() else {
                    return Ok(Value::Undefined);
                };
                (Some(index), path)
            } else {
                (None, path.as_slice())
            };
            let mut document = document.borrow_mut();
            let page_index = (!constructed)
                .then(|| {
                    document
                        .style_sheet_list()
                        .iter()
                        .position(|entry| entry.slot == id as usize)
                })
                .flatten();
            if matches!(
                action.as_str(),
                "set" | "remove" | "setText" | "setSelector"
            ) {
                let edit = |page: &mut crate::css::rule::PageRule| {
                    if action == "setSelector" {
                        return (Value::Undefined, page.set_selector_text(&text));
                    }
                    let (old, changed) = if let Some(index) = margin_index {
                        let Some(rule) = page.margin_rules.get_mut(index) else {
                            return (Value::Undefined, false);
                        };
                        let old = (action == "remove").then(|| rule.style_property_value(&name));
                        let changed = if action == "setText" {
                            rule.set_style_css_text(&text)
                        } else {
                            rule.set_style_property(&name, &text, &priority)
                        };
                        (old, changed)
                    } else {
                        let old = (action == "remove").then(|| page.style_property_value(&name));
                        let changed = if action == "setText" {
                            page.set_style_css_text(&text)
                        } else {
                            page.set_style_property(&name, &text, &priority)
                        };
                        (old, changed)
                    };
                    (
                        old.map_or(Value::Undefined, |value| Value::String(value.into())),
                        changed,
                    )
                };
                let changed = |result: &(Value, bool)| result.1;
                let result = if constructed {
                    document.with_constructed_page_rule(id, path, edit, changed)
                } else {
                    page_index
                        .and_then(|index| document.with_sheet_page_rule(index, path, edit, changed))
                };
                result.map_or(Value::Undefined, |(value, _)| value)
            } else {
                let page = if constructed {
                    document
                        .constructed_sheets
                        .get(id)
                        .and_then(|entry| entry.sheet.cssom_page_rule_at(path))
                        .cloned()
                } else {
                    page_index.and_then(|index| document.sheet_page_rule_at(index, path))
                };
                let Some(page) = page else {
                    return Ok(Value::Undefined);
                };
                if action == "selector" {
                    return Ok(Value::String(page.selector_text().into()));
                }
                let css = if let Some(index) = margin_index {
                    let Some(rule) = page.css_rules().get(index) else {
                        return Ok(Value::Undefined);
                    };
                    rule.style_css_text()
                } else {
                    page.style_css_text()
                };
                let block = crate::dom::style_declaration::Block::parse(&css);
                match action.as_str() {
                    "get" => Value::String(block.get(&name).unwrap_or_default().into()),
                    "priority" => Value::String(
                        if block.priority(&name) == Some(true) {
                            "important"
                        } else {
                            ""
                        }
                        .into(),
                    ),
                    "item" => Value::String(
                        name.parse()
                            .ok()
                            .and_then(|index| block.item(index))
                            .unwrap_or_default()
                            .into(),
                    ),
                    "length" => Value::Number(block.len() as f64),
                    "text" => Value::String(css.into()),
                    _ => Value::Undefined,
                }
            }
        }
        "sheetInsert" | "sheetDelete" => {
            let mut document = document.borrow_mut();
            let id = node(1)?;
            let constructed = matches!(args.get(2), Some(Value::Bool(true)));
            let index = node(3)? as usize;
            let path = (5..args.len())
                .map(|index| number(index).map(|value| value as usize))
                .collect::<Result<Vec<_>, _>>()?;
            if !constructed
                && let Some(sheet) = document.constructed_sheets.detached_author_sheet_mut(id as usize)
            {
                let result = if operation == "sheetInsert" {
                    sheet.insert_rule_in(&path, &string(4)?, index, true)
                } else {
                    sheet.delete_rule_in(&path, index).map(|()| index)
                };
                return Ok(match result {
                    Ok(index) => Value::Number(index as f64),
                    Err(error) => Value::String(error.into()),
                });
            }
            let page_index = if constructed {
                0
            } else {
                let Some(index) = document
                    .style_sheet_list()
                    .iter()
                    .position(|entry| entry.slot == id as usize)
                else {
                    return Ok(Value::String("InvalidStateError".into()));
                };
                index
            };
            let result = if operation == "sheetInsert" {
                let text = string(4)?;
                if constructed {
                    document.constructed_sheet_insert_rule_in(id, &path, &text, index)
                } else {
                    document.sheet_insert_rule_in(page_index, &path, &text, index)
                }
            } else if constructed {
                document
                    .constructed_sheet_delete_rule_in(id, &path, index)
                    .map(|()| index)
            } else {
                document
                    .sheet_delete_rule_in(page_index, &path, index)
                    .map(|()| index)
            };
            match result {
                Ok(index) => Value::Number(index as f64),
                Err(error) => Value::String(error.into()),
            }
        }
        "adoptedSheets" => context.create_array(
            document
                .borrow()
                .document_adopted_stylesheets()
                .into_iter()
                .map(as_node)
                .collect(),
        ),
        "shadowAdoptedSheets" => context.create_array(
            document.borrow().shadow_adopted_stylesheets(node(1)?).into_iter().map(as_node).collect(),
        ),
        "setShadowAdoptedSheets" => {
            let root = node(1)?;
            let ids = (2..args.len()).map(node).collect::<Result<Vec<_>, _>>()?;
            document.borrow_mut().set_shadow_adopted_stylesheets(root, ids);
            Value::Undefined
        }
        "setAdoptedSheets" => {
            let ids = (1..args.len()).map(node).collect::<Result<Vec<_>, _>>()?;
            document.borrow_mut().set_document_adopted_stylesheets(ids);
            Value::Undefined
        }
        "matchMedia" => {
            let mut document = document.borrow_mut();
            let query = document.match_media_list(&string(1)?);
            animations
                .borrow_mut()
                .listen(&mut document, query.target, "change");
            context.create_array(vec![
                as_node(query.target),
                Value::String(query.media.into()),
                Value::Bool(query.matches),
            ])
        }
        "mediaQueryMatches" => document
            .borrow()
            .media_query_list_matches(node(1)?)
            .map_or(Value::Null, Value::Bool),
        "registerProperty" => {
            let name = string(1)?;
            let syntax = string(2)?;
            let inherits = matches!(args.get(3), Some(Value::Bool(true)));
            let initial = if matches!(args.get(4), Some(Value::Null)) {
                None
            } else {
                Some(string(4)?)
            };
            match document.borrow_mut().register_property(
                &name,
                &syntax,
                inherits,
                initial.as_deref(),
            ) {
                Ok(()) => Value::Null,
                Err(error) => Value::String(error.into()),
            }
        }
        "cssSupports" => {
            use crate::css::parser::{supports_condition_matches, supports_declaration_matches};
            let first = string(1)?;
            Value::Bool(if args.len() == 3 {
                supports_declaration_matches(first.trim(), string(2)?.trim())
            } else {
                supports_condition_matches(&first)
                    || supports_condition_matches(&format!("({first})"))
            })
        }
        "classContains" => Value::Bool(document.borrow().class_list_contains(node(1)?, &string(2)?)),
        "classAdd" | "classRemove" | "classReplace" => {
            let id = node(1)?;
            let token = string(2)?;
            let replacement = (operation == "classReplace").then(|| string(3)).transpose()?;
            mutate_class_list(&mut document.borrow_mut(), id, &operation, &token, replacement.as_deref())
        }
        "setTimeout" | "requestAnimationFrame" => {
            let animation_frame = operation == "requestAnimationFrame";
            let delay = if animation_frame {
                0
            } else {
                number(2)? as u64
            };
            let callback = args
                .get(1)
                .cloned()
                .ok_or_else(|| Control::Bail("invalid timer callback".into()))?;
            let arguments = if animation_frame {
                Vec::new()
            } else {
                args.split_off(3)
            };
            let mut tasks = tasks.borrow_mut();
            let id = tasks.next_task_id()?;
            let (deadline, arguments) = if animation_frame {
                let frame_time = tasks.time.saturating_add(16 - tasks.time % 16);
                (frame_time, vec![Value::Number(frame_time as f64)])
            } else {
                (tasks.time.saturating_add(delay), arguments)
            };
            let timer = Timer { callback: TimerCallback::Script(callback), arguments, animation_frame };
            if animation_frame && document.borrow().rendering_suppressed_for_view_transition() {
                tasks.parked_animation_frames.insert(id, timer);
            } else {
                tasks.timers.insert((deadline, id), timer);
            }
            Value::Number(f64::from(id))
        }
        "clearTimeout" | "cancelAnimationFrame" => {
            let animation_frame = operation == "cancelAnimationFrame";
            let id = node(1)?;
            let mut tasks = tasks.borrow_mut();
            if animation_frame && tasks.parked_animation_frames.remove(&id).is_some() {
                return Ok(Value::Undefined);
            }
            let key = tasks
                .timers
                .iter()
                .find(|((_, timer_id), timer)| {
                    *timer_id == id && timer.animation_frame == animation_frame
                        && matches!(&timer.callback, TimerCallback::Script(_))
                })
                .map(|(key, _)| *key);
            if let Some(key) = key {
                tasks.timers.remove(&key);
            }
            Value::Undefined
        }
        _ => {
            return Err(Control::Bail(format!(
                "unknown browser binding {operation}"
            )));
        }
    })
}

fn url_record(url: reqwest::Url) -> Value {
    let hostname = url.host_str().unwrap_or_default();
    let port = url.port().map_or_else(String::new, |port| port.to_string());
    let host = if port.is_empty() {
        hostname.to_string()
    } else {
        format!("{hostname}:{port}")
    };
    let with_prefix = |value: Option<&str>, prefix| {
        value
            .filter(|value| !value.is_empty())
            .map_or_else(String::new, |value| format!("{prefix}{value}"))
    };
    Value::String(
        serde_json::json!({
            "href": url.as_str(),
            "origin": url.origin().ascii_serialization(),
            "protocol": format!("{}:", url.scheme()),
            "username": url.username(),
            "password": url.password().unwrap_or_default(),
            "host": host,
            "hostname": hostname,
            "port": port,
            "pathname": url.path(),
            "search": with_prefix(url.query(), "?"),
            "hash": with_prefix(url.fragment(), "#"),
        })
        .to_string()
        .into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay_runner::{Runner, RunnerConfig};

    #[test]
    fn replay_context_executes_page_language_using_native_dom_bindings() {
        let mut document = crate::html::parse_html("<p id=out></p>");
        {
            let mut page_realm = PageRealm::new(&mut document, None, None, None).unwrap();
            let mut runtime = page_realm.bind();
            let result = runtime.eval("
                const element = document.getElementById('out');
                const direct = function () {
                    const local = 42;
                    return eval('local + 1');
                };
                element.expando = direct();
                queueMicrotask(() => { document.querySelector('#out').textContent = element.expando; });
                document.querySelector('#out') === element && window.document === document;
            ").unwrap();
            assert!(matches!(result, Value::Bool(true)));
            runtime.checkpoint().unwrap();
        }
        assert_eq!(
            document.text_content(document.get_element_by_id("out").unwrap()),
            "43"
        );
    }

    #[test]
    fn replay_context_iterates_live_css_declarations() {
        let mut document = crate::html::parse_html(
            "<style>#target { --Tint: green } #target::before { content:'x'; --Accent: blue }</style>\
             <style>@page { margin-left: 2px }</style>\
             <div id=target style='width:10px;color:red'></div>");
        let mut page_realm = PageRealm::new(&mut document, None, None, None).unwrap();
        let mut runtime = page_realm.bind();
        let result = runtime.eval(r##"
            const element = document.getElementById("target");
            const style = getComputedStyle(element);
            const names = [...style];
            const longhands = names.filter(name => !name.startsWith("--"));
            if (names.length !== style.length || names[0] !== style[0] || names[0] !== style.item(0) ||
                style.item(style.length) !== "" || style[style.length] !== undefined || !(0 in style) ||
                !longhands.every((name, index) => {
                    if (index === 0) return true;
                    const previous = longhands[index - 1];
                    return previous.startsWith("-") === name.startsWith("-") ? previous < name : name.startsWith("-");
                }) ||
                !names.includes("margin-top") || names.includes("margin") ||
                !names.includes("--Tint") || style.getPropertyValue("--Tint") !== "green") {
                throw new Error("computed declarations");
            }
            const pseudo = getComputedStyle(element, "::before");
            if (![...pseudo].includes("--Accent") || pseudo.getPropertyValue("--Accent") !== "blue" ||
                getComputedStyle(element, "::unknown").length !== 0 ||
                getComputedStyle(document.createElement("div")).length !== 0) {
                throw new Error("pseudo and disconnected declarations");
            }
            const iterator = element.style[Symbol.iterator]();
            if (iterator.next().value !== "width") throw new Error("inline order");
            element.style.setProperty("height", "20px");
            const rest = [iterator.next(), iterator.next(), iterator.next()];
            if (rest[0].value !== "color" || rest[1].value !== "height" || !rest[2].done)
                throw new Error("live inline declarations " + JSON.stringify(rest));
            const ruleNames = [...document.styleSheets[1].cssRules[0].style];
            if (!ruleNames.includes("margin-left")) throw new Error("page declarations " + ruleNames.join(","));
            true;
        "##).unwrap_or_else(|error| match error {
            EvalError::Exception(value) => panic!("CSS declaration test threw {value}"),
            error => panic!("CSS declaration test could not run: {error:?}"),
        });
        assert!(matches!(result, Value::Bool(true)));
    }

    #[test]
    fn replay_context_url_search_params_preserve_order_and_live_url() {
        let mut document = crate::html::parse_html("<p></p>");
        let mut page_realm = PageRealm::new(&mut document, None, None, None).unwrap();
        let mut runtime = page_realm.bind();
        let result = runtime.eval(r##"
            const check = (condition, name) => {
                if (!condition) throw new Error(name);
            };
            const params = new URLSearchParams("?x=1&x=2&space=a+b&raw=%FF&hash=a#b&tab=a\tb");
            check(params.size === 6 && params.get("x") === "1" && params.getAll("x").join(",") === "1,2" &&
                params.get("absent") === null && params.has("x", "2") && !params.has("x", "3"),
                "ordered duplicate names");
            check(params.get("space") === "a b" && params.get("raw") === "\uFFFD" &&
                params.get("hash") === "a#b" && params.get("tab") === "a\tb" &&
                String(new URLSearchParams("??x=v")) === "%3Fx=v", "form query decoding");
            const copied = new URLSearchParams(params);
            params.set("x", "first");
            params.append("x", "*~ +");
            params.delete("x", "first");
            check(copied.get("x") === "1" && params.getAll("x").join(",") === "*~ +" &&
                String(params).endsWith("x=*%7E+%2B"), "copy and mutation");
            const record = new URLSearchParams({ b: 2, a: 1 });
            check(String(record) === "b=2&a=1", "record input");
            record.append("a", "3");
            record.sort();
            check([...record].map(pair => pair.join("=")).join(",") === "a=1,a=3,b=2", "stable sort and iteration");

            const url = new URL("https://example.test/path?x=%20#keep");
            const live = url.searchParams;
            check(url.searchParams === live && live instanceof URLSearchParams && live.get("x") === " ",
                "same query object");
            live.append("extra", "#");
            check(url.href === "https://example.test/path?x=+&extra=%23#keep", "params update URL");
            url.search = "?a=1&b=2&c=3";
            const seen = [];
            for (const [key, value] of live) {
                seen.push(key + value);
                if (key === "a") live.delete("b");
            }
            check(seen.join(",") === "a1,c3", "URL updates params and iteration stays live");
            url.href = "https://other.test/elsewhere?first-pseudo=::view-transition-group(first)";
            check(url.searchParams === live && live.get("first-pseudo") === "::view-transition-group(first)" &&
                live.size === 1 && !live.has("a"), "href replacement and caller lookup");
            live.delete("first-pseudo");
            url.href === "https://other.test/elsewhere" && live.size === 0;
        "##).unwrap();
        assert!(matches!(result, Value::Bool(true)));
    }

    #[test]
    fn replay_context_tag_lookup_is_live_and_rooted() {
        let mut document = crate::html::parse_html(
            "<div id=scope><input id=first name=alias></div><input id=outside>\
             <svg><linearGradient id=gradient></linearGradient></svg>");
        let mut page_realm = PageRealm::new(&mut document, None, None, None).unwrap();
        let mut runtime = page_realm.bind();
        let result = runtime.eval(r#"
            const scope = document.getElementById("scope");
            const list = scope.getElementsByTagName("INPUT");
            const all = document.getElementsByTagName("input");
            const first = list.item(0);
            if (!(list instanceof HTMLCollection) || list.length !== 1 || list[0] !== first ||
                list.namedItem("alias") !== first || list.alias !== first ||
                Object.keys(list).join() !== "0" || all.length !== 2) throw new Error("initial lookup");
            scope.appendChild(all[1]);
            if (list.length !== 2 || Array.from(list).map(el => el.id).join() !== "first,outside") {
                throw new Error("live lookup");
            }
            first.remove();
            if (list[0].id !== "outside" || list.item(1) !== null || "alias" in list) {
                throw new Error("live removal");
            }
            const exact = document.getElementsByTagName("linearGradient");
            const folded = document.getElementsByTagName("lineargradient");
            if (exact[0].id !== "gradient" || folded.length !== 0) throw new Error("SVG name");
            const xml = document.implementation.createDocument("urn:test", "Root");
            const child = xml.createElementNS("urn:test", "Child");
            xml.documentElement.appendChild(child);
            xml.getElementsByTagName("Root")[0] === xml.documentElement &&
                xml.getElementsByTagName("Child")[0] === child &&
                xml.getElementsByTagName("child").length === 0;
        "#).unwrap();
        assert!(matches!(result, Value::Bool(true)));
    }

    #[test]
    fn replay_context_dialog_methods_route_to_native_modal_lifecycle() {
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp("<!doctype html><button id=opener>Open</button>\
            <dialog id=first><button>First</button></dialog>\
            <dialog id=second><button>Second</button></dialog><dialog id=plain open></dialog>",
            200.0, 150.0);
        let first = document.get_element_by_id("first").unwrap();
        let second = document.get_element_by_id("second").unwrap();
        let opener = document.get_element_by_id("opener").unwrap();
        document.set_dialog_return_value(first, "initial");
        {
            let mut realm = PageRealm::new(&mut document, Some(&mut renderer), None, None).unwrap();
            let mut runtime = realm.bind();
            let opened = runtime.eval(r#"
                const opener = document.getElementById("opener");
                const first = document.getElementById("first");
                const second = document.getElementById("second");
                function expectError(operation, name) {
                    try { operation(); } catch (error) { return error.name === name; }
                    return false;
                }
                const plain = document.getElementById("plain");
                const detached = document.createElement("dialog");
                if (!expectError(() => plain.showModal(), "InvalidStateError") ||
                    !expectError(() => detached.showModal(), "InvalidStateError") ||
                    !expectError(() => HTMLDialogElement.prototype.close.call(opener, {
                        toString() { throw new Error("converted before receiver check"); }
                    }), "TypeError")) throw new Error("dialog eligibility or receiver");
                opener.focus();
                first.showModal();
                second.showModal();
                first.showModal();
                first instanceof HTMLDialogElement && Object.prototype.toString.call(first) === "[object HTMLDialogElement]" &&
                    first.matches(":modal") && second.matches(":modal") && second.contains(document.activeElement);
            "#).unwrap();
            assert!(matches!(opened, Value::Bool(true)));
            assert_eq!(runtime.document.top_layer_nodes(), &[first, second]);

            let closed = runtime.eval(r#"
                second.close("confirmed");
                if (!first.contains(document.activeElement)) throw new Error("focus did not return to first dialog");
                first.close();
                first.close("ignored");
                !first.hasAttribute("open") && !second.hasAttribute("open") &&
                    plain.hasAttribute("open") && document.activeElement === opener;
            "#).unwrap();
            assert!(matches!(closed, Value::Bool(true)));
        }
        assert!(document.top_layer_nodes().is_empty());
        assert_eq!(document.focused_box, opener);
        assert_eq!(document.dialog_return_value(first), "initial");
        assert_eq!(document.dialog_return_value(second), "confirmed");
    }

    #[test]
    fn replay_context_siblings_include_text_and_update_after_dom_mutation() {
        let mut document = crate::html::parse_html("<!doctype html><div id=host></div>");
        let mut realm = PageRealm::new(&mut document, None, None, None).unwrap();
        let result = realm.bind().eval(r#"
            const host = document.getElementById("host");
            const text = document.createTextNode(" ");
            const child = document.createElement("span");
            host.appendChild(text);
            host.appendChild(child);
            if (host.firstChild.nextSibling !== child || child.previousSibling !== text ||
                text.previousSibling !== null || child.nextSibling !== null) throw new Error("node order");
            text.remove();
            if (child.previousSibling !== null || text.nextSibling !== null) throw new Error("after removal");

            const shadow = host.attachShadow({mode: "open"});
            shadow.appendChild(document.createTextNode(" "));
            shadow.appendChild(document.createElement("span"));
            shadow.firstChild.nextSibling === shadow.lastChild &&
                shadow.lastChild.previousSibling === shadow.firstChild &&
                document.firstChild.nextSibling === document.documentElement &&
                document.documentElement.previousSibling === document.firstChild;
        "#).unwrap();
        assert!(matches!(result, Value::Bool(true)));
    }

    #[test]
    fn replay_context_click_dispatches_inline_handlers_and_native_activation() {
        let mut document = crate::html::parse_html(r#"<!doctype html>
            <div id=parent><input id=check type=checkbox onclick="return false"></div>
            <fieldset disabled><button id=disabled>Disabled</button></fieldset>
            <form><input id=required required><input id=optional>
            <button id=submit>Submit</button><button id=reset type=reset>Reset</button></form>"#);
        let mut page_realm = PageRealm::new(&mut document, None, None, None).unwrap();
        let mut runtime = page_realm.bind();
        let result = runtime.eval(r#"
            const check = document.getElementById('check');
            const parent = document.getElementById('parent');
            const disabled = document.getElementById('disabled');
            const log = [];
            disabled.addEventListener('click', () => log.push('disabled'));
            disabled.click();
            check.click();
            if (check.matches(':checked')) throw new Error('inline handler canceled activation');
            check.removeAttribute('onclick');
            parent.addEventListener('click', event => {
                if (event.target !== check || !event.bubbles || !event.composed || event.isTrusted)
                    throw new Error('wrong synthetic click');
                log.push('bubble');
            });
            check.addEventListener('click', function () {
                if (this !== check) throw new Error('wrong receiver');
                log.push('click');
                this.click();
            });
            check.click();
            if (!check.matches(':checked')) throw new Error('native checkbox activation did not run');
            check.addEventListener('click', event => event.preventDefault(), { once: true });
            check.click();
            if (!check.matches(':checked')) throw new Error('registered handler canceled activation');
            const required = document.getElementById('required');
            const optional = document.getElementById('optional');
            if (required.matches(':user-invalid') || optional.matches(':user-valid'))
                throw new Error('fresh controls have no user validity');
            document.getElementById('submit').click();
            if (!required.matches(':user-invalid') || !optional.matches(':user-valid'))
                throw new Error('submission updated both user validity states');
            document.getElementById('reset').click();
            if (required.matches(':user-invalid') || optional.matches(':user-valid'))
                throw new Error('reset cleared user validity');
            log.join(',');
        "#).unwrap();
        assert!(matches!(result, Value::String(log) if log.as_ref() == "click,bubble,click,bubble"));
    }

    #[test]
    fn replay_context_summary_click_toggles_details() {
        let mut document = crate::html::parse_html(r#"<!doctype html>
            <details id=details style="display:none">
              <div><summary id=nested>Nested summary</summary></div>
              <summary id=summary><span id=label>Label</span><button id=button>Button</button></summary>
              <summary id=second>Second summary</summary>
            </details>"#);
        let mut page_realm = PageRealm::new(&mut document, None, None, None).unwrap();
        let mut runtime = page_realm.bind();
        let result = runtime.eval(r#"
            const byId = id => document.getElementById(id);
            const details = byId('details');
            if (!(details instanceof HTMLDetailsElement) || details.open !== false)
                throw new Error('initial details state');
            const events = [];
            details.addEventListener('toggle', event => {
                if (!(event instanceof ToggleEvent) || event.source !== null || !event.isTrusted ||
                    event.bubbles || event.cancelable) throw new Error('incorrect toggle event');
                events.push(event.oldState + ':' + event.newState);
            });
            details.open = false;
            for (const id of ['nested', 'second', 'button']) byId(id).click();
            if (details.open) throw new Error('another click target opened the disclosure');
            byId('summary').addEventListener('click', event => event.preventDefault(), { once: true });
            byId('summary').click();
            if (details.open) throw new Error('cancelled click opened the disclosure');
            byId('label').click();
            if (!details.open || !details.hasAttribute('open')) throw new Error('summary descendant did not open');
            byId('summary').click();
            if (details.open || details.hasAttribute('open')) throw new Error('summary did not close');
            details.open = true;
            details.open && details.hasAttribute('open') && events.length === 0;
        "#).unwrap();
        assert!(matches!(result, Value::Bool(true)));
        runtime.sample_animations();
        while runtime.dispatch_native_event().unwrap() {}
        let result = runtime.eval("events.join(',')").unwrap();
        assert!(matches!(result, Value::String(events) if events.as_ref() == "closed:open"));
    }

    #[test]
    fn replay_context_class_lookup_is_live_and_rooted() {
        let markup = "<div id=scope class='Grid same'><svg><rect id=first class='Grid same'/></svg>\
            <input id=second class=Grid></div><div id=outside class='Grid same'></div>";
        for (doctype, folded_count) in [("<!doctype html>", 0), ("", 1)] {
            let mut document = crate::html::parse_html(&format!("{doctype}{markup}"));
            let mut page_realm = PageRealm::new(&mut document, None, None, None).unwrap();
            let mut runtime = page_realm.bind();
            let result = runtime.eval(r#"
                const scope = document.getElementById("scope");
                const list = scope.getElementsByClassName(" Grid\tsame  Grid ");
                const folded = scope.getElementsByClassName("grid same").length;
                if (document.getElementsByClassName("Grid same").length !== 3 ||
                    list[0].id !== "first" || list.length !== 1 ||
                    scope.getElementsByClassName(" \t").length !== 0) throw new Error("initial classes");
                const second = document.getElementById("second");
                second.classList.add("same");
                if (list.length !== 2 || list[1] !== second) throw new Error("class addition");
                list[0].classList.remove("Grid");
                if (list.length !== 1 || list.item(0) !== second) throw new Error("class removal");
                folded;
            "#).unwrap();
            assert!(matches!(result, Value::Number(count) if count == folded_count as f64));
        }
    }

    #[test]
    fn replay_context_delivers_parsed_svg_image_load_once_before_window() {
        let source = r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20">
            <image id="tile" width="10" height="10" onload="seen.push('attribute')"
                href="data:image/gif;base64,R0lGODlhAQABAIAAAP///wAAACH5BAEAAAAALAAAAAABAAEAAAICRAEAOw=="/>
        </svg>"#;
        let mut renderer = Renderer::new();
        let mut document = renderer.load_svg_document_with_base(source, "file:///svg-load.svg", 20.0, 20.0);
        let mut realm = PageRealm::new(&mut document, Some(&mut renderer), None, None).unwrap();
        let mut runtime = realm.bind();
        let script = PageScript::classic(0, r#"
            const seen = [];
            document.getElementById("tile").addEventListener("load", () => seen.push("listener"));
            window.addEventListener("load", () => seen.push("window"));
        "#);
        runtime.run_page_scripts(vec![(script, None)], Path::new("."), Path::new("."), None).unwrap();
        runtime.lifecycle("load").unwrap();
        while runtime.next_timer().unwrap() {}
        let actual = runtime.eval("seen.join(',')").unwrap();
        assert!(matches!(actual, Value::String(value) if value.as_ref() == "attribute,listener,window"));
    }

    #[test]
    fn replay_context_delivers_initial_inline_svg_load_to_the_connected_root() {
        let source = r#"<svg id="first" onload="seen.push(this.id + ':attribute')"></svg>
            <svg id="detached" onload="seen.push(this.id)"></svg>"#;
        let mut document = crate::html::parse_html(source);
        let mut realm = PageRealm::new(&mut document, None, None, None).unwrap();
        let mut runtime = realm.bind();
        let script = PageScript::classic(0, r#"
            const seen = [];
            const first = document.getElementById("first");
            document.getElementById("detached").remove();
            first.addEventListener("load", event => {
                if (!event.bubbles && event.target === first && event.currentTarget === first) {
                    seen.push("listener");
                }
            });
            window.addEventListener("load", () => seen.push("window"));
        "#);
        runtime.run_page_scripts(vec![(script, None)], Path::new("."), Path::new("."), None).unwrap();
        runtime.lifecycle("load").unwrap();
        let actual = runtime.eval("seen.join(',')").unwrap();
        assert!(matches!(actual, Value::String(value) if value.as_ref() == "first:attribute,listener,window"));
    }

    #[test]
    fn replay_context_ticks_native_smooth_scroll() {
        let html = "<!doctype html><div id=scroller style='height:50px;overflow:auto'>            <div style='height:500px'></div></div><p id=out></p>";
        let mut renderer =
            Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
        let mut document = renderer.load_html_vp(html, 200.0, 150.0);
        let source = r#"
            const beginning = scroller.scrollTop;
            scroller.addEventListener("scrollend", event => {
                out.textContent = [beginning, event.target === scroller, scroller.scrollTop,
                    scroller.clientHeight, scroller.scrollHeight, Date.now() >= 250].join(",");
            }, {once: true});
            scroller.scrollTo({ top: 120, behavior: "smooth" });
        "#;
        let info = crate::script_replay::replay_scripts(
            &mut document,
            &mut renderer,
            &[source.to_string()],
            false,
        )
        .unwrap();
        assert!(info.used_scroll);
        let node = document.get_element_by_id("out").unwrap();
        assert_eq!(document.text_content(node), "0,true,120,50,500,true");
    }

    #[test]
    fn replay_context_calls_authored_child_methods_and_observes_the_real_transition() {
        use crate::replay_runner::FrameAccessOrigin;
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp(
            "<!doctype html><iframe id=first></iframe><iframe id=peer></iframe>\
             <iframe id=opaque sandbox></iframe><p id=output></p>", 320.0, 200.0,
        );
        let child_html = r#"<!doctype html><body><script>
            function realmWindow() { return this; }
            function startTransition(report) {
                document.body.style.backgroundColor = "red";
                report();
                window.transition = document.startViewTransition(() => {
                    document.body.style.backgroundColor = "green";
                });
                return window.transition;
            }
        </script></body>"#;
        let first_id = document.get_element_by_id("first").unwrap();
        let mut frames = Vec::new();
        let mut pages = Vec::new();
        for id in ["first", "peer", "opaque"] {
            let owner = document.get_element_by_id(id).unwrap();
            let mut renderer = Renderer::new();
            let doc = renderer.load_html_vp(child_html, 120.0, 90.0);
            frames.push(FrameDoc { iframe: owner, source: String::new(), doc, renderer });
            pages.push(FrameScriptPage {
                owner, html: child_html.to_owned(), directory: PathBuf::from("."),
                document_url: reqwest::Url::parse("about:blank").ok(),
                access_origin: if id == "opaque" { FrameAccessOrigin::Opaque } else { FrameAccessOrigin::Inherited },
            });
        }
        let script = PageScript::classic(0, r#"
            const output = document.getElementById("output");
            window.onload = () => {
                const child = frames[0].window;
                const peer = frames[1].window;
                const start = child.startTransition;
                if (typeof start !== "function" || start !== child.startTransition || start === peer.startTransition) {
                    throw new Error("child method identity");
                }
                if (child.realmWindow() !== child) throw new Error("child window alias");
                let restricted = false;
                try { void frames[2].window.startTransition; }
                catch (error) { restricted = error.name === "SecurityError"; }
                if (!restricted || frames[2].window.then !== undefined) throw new Error("opaque child member");
                const transition = child.startTransition(() => {
                    if (child.document.body.style.backgroundColor !== "red") throw new Error("live child frame borrow");
                });
                if (transition !== child.transition || transition.ready !== child.transition.ready) {
                    throw new Error("child transition promise identity");
                }
                Promise.all([transition.ready, transition.finished]).then(() => {
                    if (document.activeViewTransition !== null || peer.document.body.style.backgroundColor !== "") {
                        throw new Error("child transition affected another document");
                    }
                    document.getElementById("first").remove();
                    let obsolete = false;
                    try { start.call(child, () => {}); }
                    catch (error) { obsolete = error.name === "InvalidStateError" || error.name === "SecurityError"; }
                    if (!obsolete) throw new Error("detached child method stayed callable");
                    output.textContent = "authored child finished";
                }).catch(error => { output.textContent = error.name + ":" + error.message; });
            };
        "#);
        let info = run_context_script_group(&mut document, &mut renderer, vec![(script, None)],
            Path::new("."), Path::new("."), None, false, false, &mut frames, pages, None, None)
            .unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        let output = document.get_element_by_id("output").unwrap();
        assert_eq!(document.text_content(output), "authored child finished");
        let child = frames.iter().find(|frame| frame.iframe == first_id).unwrap();
        assert_eq!(child.doc.get_style_property(child.doc.body().unwrap(), "background-color").as_deref(), Some("green"));
    }

    #[test]
    fn replay_context_indexed_frame_windows_follow_current_document_order() {
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp("<!doctype html><body><p id=output></p></body>", 240.0, 170.0);
        let script = PageScript::classic(0, r#"
            const output = document.getElementById("output");
            function mountFrame(sandbox) {
                const frame = document.createElement("iframe");
                if (sandbox) frame.setAttribute("sandbox", "");
                document.body.appendChild(frame);
                return frame;
            }
            const first = mountFrame(false);
            const second = mountFrame(false);
            const opaque = mountFrame(true);
            const initial = frames[0];
            if (frames !== window || length !== 3 || frames.length !== 3 || initial !== first.contentWindow ||
                initial.window !== initial || initial.self !== initial || initial.document !== first.contentDocument ||
                frames[1] !== second.contentWindow || !(1 in frames) || frames[3] !== undefined || 3 in frames) {
                throw new Error("indexed frame aliases");
            }
            if (frames[2] !== opaque.contentWindow || opaque.contentDocument !== null) {
                throw new Error("opaque window identity");
            }
            let restricted = false;
            try { void frames[2].document; }
            catch (error) { restricted = error.name === "SecurityError"; }
            first.remove();
            if (!restricted || frames.length !== 2 || window[0] !== second.contentWindow ||
                frames[1] !== opaque.contentWindow || frames[2] !== undefined) {
                throw new Error("live order and origin restriction");
            }
            const retainedWindow = window[0];
            var length = 17;
            const replacement = Object.getOwnPropertyDescriptor(window, "length");
            if (length !== 17 || frames.length !== 17 || window[0] !== retainedWindow ||
                replacement.value !== 17 || !replacement.writable ||
                !replacement.configurable || !replacement.enumerable) {
                throw new Error("replaceable Window.length");
            }
            output.textContent = "indexed current windows";
        "#);
        let info = run_context_scripts(&mut document, &mut renderer, vec![(script, None)],
            Path::new("."), Path::new("."), None, false).unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        let output = document.get_element_by_id("output").unwrap();
        assert_eq!(document.text_content(output), "indexed current windows");
    }

    #[test]
    fn replay_context_frame_scroll_targets_the_authorized_child_viewport() {
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp("<!doctype html><body><p id=output></p></body>", 240.0, 170.0);
        let script = PageScript::classic(0, r#"
            function mountFrame(id) {
                const frame = document.createElement("iframe");
                frame.id = id;
                document.body.appendChild(frame);
                frame.contentDocument.body.style.height = "600px";
                return frame;
            }
            mountFrame("numeric").contentWindow.scrollTo(0, 75);
            mountFrame("options").contentWindow.scrollTo({top: 100, behavior: "instant"});
            const opaque = document.createElement("iframe");
            opaque.setAttribute("sandbox", "");
            document.body.appendChild(opaque);
            let blocked = false;
            try { opaque.contentWindow.scrollTo(0, 100); }
            catch (error) { blocked = error.name === "SecurityError"; }
            if (!blocked) throw new Error("opaque frame scroll access");
            document.getElementById("output").textContent = "isolated viewports";
        "#);
        let mut frames = Vec::new();
        let info = run_context_script_group(&mut document, &mut renderer, vec![(script, None)],
            Path::new("."), Path::new("."), None, false, false, &mut frames, Vec::new(), None, None)
            .unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        assert_eq!(document.scroll_y, 0.0);
        for (id, expected) in [("numeric", 75.0), ("options", 100.0)] {
            let owner = document.get_element_by_id(id).unwrap();
            let child = frames.iter().find(|child| child.iframe == owner).unwrap();
            assert_eq!(child.doc.scroll_y, expected, "{id} child viewport");
        }
        let output = document.get_element_by_id("output").unwrap();
        assert_eq!(document.text_content(output), "isolated viewports");
    }

    #[test]
    fn replay_context_frame_element_inner_text_uses_the_owning_document() {
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp("<!doctype html><body><p id=output></p></body>", 240.0, 170.0);
        let script = PageScript::classic(0, r#"
            const iframe = document.createElement("iframe");
            const output = document.getElementById("output");
            document.body.appendChild(iframe);
            const old = iframe.contentDocument;
            const body = old.body;
            body.innerText = "first\r\nsecond";
            if (body.innerText !== "first\nsecond" || body.childNodes.length !== 3 ||
                body.childNodes[1].localName !== "br") throw new Error("frame rendered text");
            iframe.remove();
            document.body.appendChild(iframe);
            const current = iframe.contentDocument;
            current.body.innerText = "new document";
            body.innerText = null;
            if (body.childNodes.length !== 0 || current.body.innerText !== "new document" ||
                output.parentNode !== document.body) throw new Error("retained and current text isolation");
            output.textContent = "frame text isolated";
        "#);
        let info = run_context_scripts(&mut document, &mut renderer, vec![(script, None)],
            Path::new("."), Path::new("."), None, false).unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        let output = document.get_element_by_id("output").unwrap();
        assert_eq!(document.text_content(output), "frame text isolated");
    }

    #[test]
    fn document_design_mode_updates_native_selection_and_editable_scope() {
        let mut renderer = crate::Renderer::new();
        let mut document = renderer.load_html_with_base(
            "<div id=plain>text</div><div id=protected contenteditable=false>\
             <span id=nested contenteditable>editable</span></div>\
             <div id=host><span id=light>assigned</span></div>",
            "file:///", 200.0, 150.0,
        );
        let mut realm = PageRealm::new(&mut document, Some(&mut renderer), None, None).unwrap();
        let mut runtime = realm.bind();
        let result = runtime.eval(r#"
            const plain = document.getElementById('plain');
            const protectedNode = document.getElementById('protected');
            const nested = document.getElementById('nested');
            const host = document.getElementById('host');
            const selection = document.getSelection();
            const detached = new Document();
            if (document.defaultView !== window || detached.defaultView !== null)
                throw new Error('document viewport identity');
            const fragment = document.createDocumentFragment();
            const piece = document.createElement('b');
            piece.id = 'literal []';
            fragment.appendChild(piece);
            if (fragment.getElementById('literal []') !== piece || fragment.getElementById('literal') !== null)
                throw new Error('literal fragment lookup');
            const shadow = host.attachShadow({mode: 'open'});
            shadow.innerHTML = '<slot><span id="fallback">fallback</span></slot><span id="inside">shadow</span>';
            host.getBoundingClientRect();
            if (document.designMode !== 'off' || detached.designMode !== 'off' || plain.isContentEditable)
                throw new Error('initial mode');
            detached.designMode = 'on';
            if (detached.designMode !== 'on' || document.designMode !== 'off')
                throw new Error('detached state');
            selection.selectAllChildren(plain);
            document.designMode = 'ON';
            if (document.designMode !== 'on' || document.activeElement !== document.documentElement ||
                selection.anchorNode !== document || selection.anchorOffset !== 0 || !selection.isCollapsed)
                throw new Error('enabling resets selection and focuses the root');
            if (!plain.isContentEditable || protectedNode.isContentEditable || !nested.isContentEditable)
                throw new Error('contenteditable overrides');
            const inside = shadow.getElementById('inside');
            if (inside === null || inside.isContentEditable || shadow.getElementById('fallback') === null ||
                shadow.getElementById('light') !== null || document.getElementById('inside') !== null)
                throw new Error('shadow ID and editing scope');
            selection.collapse(plain.firstChild, 2);
            document.designMode = 'on';
            document.designMode = 'invalid';
            if (document.designMode !== 'on' || selection.anchorNode !== plain.firstChild || selection.anchorOffset !== 2)
                throw new Error('repeated enabling and invalid values preserve the selection');
            document.designMode = 'OFF';
            document.designMode === 'off' && !plain.isContentEditable && nested.isContentEditable;
        "#).unwrap();
        assert!(matches!(result, Value::Bool(true)));
    }

    #[test]
    fn document_insert_html_replaces_the_active_editing_selection() {
        let mut renderer = crate::Renderer::new();
        let mut document = renderer.load_html_with_base(
            "<!doctype html><div id=rich contenteditable>abc</div>\
             <div id=plain contenteditable=plaintext-only>abc</div>\
             <div id=protected contenteditable=false>abc</div>",
            "file:///", 200.0, 150.0,
        );
        let mut realm = PageRealm::new(&mut document, Some(&mut renderer), None, None).unwrap();
        let mut runtime = realm.bind();
        let result = runtime.eval(r##"
            const rich = document.getElementById('rich');
            const plain = document.getElementById('plain');
            const protectedNode = document.getElementById('protected');
            const selection = document.getSelection();
            function selectMiddle(element) {
                selection.setBaseAndExtent(element.firstChild, 1, element.firstChild, 2);
            }
            selectMiddle(rich);
            if (!document.execCommand('InsertHTML', false, '<b>X</b>') || rich.innerHTML !== 'a<b>X</b>c' ||
                !selection.isCollapsed || selection.anchorNode !== rich || selection.anchorOffset !== 2)
                throw new Error('rich replacement and caret');
            selectMiddle(plain);
            if (!document.execCommand('inserthtml', false, '<b>X</b><br><i>Y</i>') ||
                plain.innerHTML !== 'aX<br>Yc')
                throw new Error('plain replacement and line break');
            rich.focus();
            if (!document.execCommand('selectAll') || selection.anchorNode !== rich || selection.toString() !== 'aXc' ||
                !document.execCommand('insertHTML', false, '<i>whole</i>') || rich.innerHTML !== '<i>whole</i>' ||
                plain.innerHTML !== 'aX<br>Yc')
                throw new Error('SelectAll respects the active editing host');
            const inserted = rich.firstElementChild;
            if (!document.execCommand('indent') || rich.firstElementChild.localName !== 'blockquote' ||
                rich.firstElementChild.firstElementChild !== inserted || !selection.isCollapsed ||
                selection.anchorNode !== rich.firstElementChild || selection.anchorOffset !== 1)
                throw new Error('indent moves the inserted content and retains a caret');
            document.designMode = 'on';
            if (!document.execCommand('insertHTML', false, '<div id="inserted-start"></div>') ||
                document.body.firstElementChild.id !== 'inserted-start')
                throw new Error('design-mode initial insertion');
            selectMiddle(protectedNode);
            if (document.execCommand('insertHTML', false, '<b>X</b>') || protectedNode.innerHTML !== 'abc')
                throw new Error('protected content');
            if (document.execCommand('no-such-command')) throw new Error('unsupported command');
            let errorName = null;
            try { (new Document()).execCommand('insertHTML'); } catch (error) { errorName = error.name; }
            errorName === 'InvalidStateError';
        "##).unwrap();
        assert!(matches!(result, Value::Bool(true)));
    }

    #[test]
    fn document_bold_formats_selected_text_and_preserves_the_editing_selection() {
        let mut renderer = crate::Renderer::new();
        let mut document = renderer.load_html_with_base(
            "<!doctype html><div id=plain contenteditable=plaintext-only>ABC</div>\
             <div id=rich contenteditable><span id=left>ax</span><i id=right>yb</i>\
             <span id=protected contenteditable=false>protected</span><em id=last>cz</em></div>",
            "file:///", 240.0, 150.0,
        );
        let mut realm = PageRealm::new(&mut document, Some(&mut renderer), None, None).unwrap();
        let mut runtime = realm.bind();
        let result = runtime.eval(r#"
            const selection = document.getSelection();
            const plain = document.getElementById('plain');
            const source = plain.firstChild;
            selection.setBaseAndExtent(source, 0, source, 3);
            if (document.execCommand('bold') || plain.innerHTML !== 'ABC')
                throw new Error('plaintext-only formatting was accepted');

            document.designMode = 'on';
            selection.setBaseAndExtent(source, 0, source, 3);
            if (!document.execCommand('bold') || plain.innerHTML !== '<b>ABC</b>' ||
                plain.firstChild.firstChild !== source || selection.toString() !== 'ABC')
                throw new Error('formatting lost selected text or identity in design mode');
            if (!document.execCommand('bold') || plain.innerHTML !== 'ABC' || plain.firstChild !== source)
                throw new Error('toggle did not remove the now-unneeded wrapper');

            document.designMode = 'off';
            const left = document.getElementById('left');
            const right = document.getElementById('right');
            selection.setBaseAndExtent(right.firstChild, 1, left.firstChild, 1);
            if (!document.execCommand('bold') || left.innerHTML !== 'a<b>x</b>' ||
                right.innerHTML !== '<b>y</b>b' || selection.toString() !== 'xy' ||
                selection.anchorNode !== right.firstChild.firstChild || selection.focusNode !== left.lastChild.firstChild)
                throw new Error('formatting changed surrounding inline nodes or selection direction');

            const shield = document.getElementById('protected');
            const shieldText = shield.firstChild;
            const last = document.getElementById('last');
            selection.setBaseAndExtent(left.firstChild, 0, last.firstChild, 1);
            if (!document.execCommand('bold') || last.innerHTML !== '<b>c</b>z' ||
                shield.innerHTML !== 'protected' || shield.firstChild !== shieldText)
                throw new Error('formatting crossed a protected editing boundary');
            true;
        "#).unwrap();
        assert!(matches!(result, Value::Bool(true)));
    }

    #[test]
    fn replay_context_child_event_settlement_preserves_current_transition_activation() {
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp(r#"<!doctype html><html class=reftest-wait>
            <style>iframe{position:absolute;left:24px;top:16px;width:100px;height:80px;border:0}</style>
            <script src="/resources/testdriver.js"></script><p id=out></p>"#, 260.0, 180.0);
        let script = PageScript::classic(0, r#"
            const out = document.getElementById('out');
            async function exercise(mode) {
                const frame = document.createElement('iframe');
                const loaded = new Promise(resolve => { frame.onload = resolve; });
                document.body.appendChild(frame);
                const child = frame.contentDocument;
                const root = child.documentElement;
                root.innerHTML = '<style>:root{view-transition-name:none}' +
                    '::view-transition{pointer-events:none;width:0;height:0}' +
                    '::view-transition-group(*){animation-duration:30s}' +
                    '#target,#capture{width:50px;height:40px}' +
                    '#capture{contain:paint;view-transition-name:capture}</style>' +
                    '<div id=target></div><div id=capture></div>';
                await loaded;

                let observed;
                let driver;
                const transition = child.startViewTransition(() => {
                    const delivered = new Promise(resolve => {
                        root.addEventListener('click', event => { observed = event; resolve(); }, {once:true});
                    });
                    driver = new test_driver.Actions().pointerMove(34, 28).pointerDown().pointerUp().send();
                    return mode === 'driver' ? driver : delivered;
                });
                const ready = transition.ready.then(() => 'active', error => error.name);
                await transition.updateCallbackDone;
                if (!observed || !observed.isTrusted || observed.target !== root ||
                    frame.contentDocument !== child || child.defaultView !== frame.contentWindow) {
                    throw new Error('native held input or current child identity: ' + mode);
                }
                if (mode === 'retire') {
                    frame.remove();
                    if (child.defaultView !== null) throw new Error('child did not retire');
                }
                const expected = mode === 'retire' ? 'AbortError' : 'active';
                const outcome = await ready;
                if (outcome !== expected) throw new Error(mode + ': ' + outcome);
                await driver;
                transition.skipTransition();
                frame.remove();
            }
            async function run() {
                await exercise('event');
                await exercise('driver');
                await exercise('retire');
                out.textContent = 'child update activation and retirement';
            }
            run().catch(error => { out.textContent = error.message; })
                .finally(() => document.documentElement.classList.remove('reftest-wait'));
        "#);
        let info = run_context_scripts(&mut document, &mut renderer, vec![(script, None)],
            Path::new("."), Path::new("."), None, false).unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        let out = document.get_element_by_id("out").unwrap();
        assert_eq!(document.text_content(out), "child update activation and retirement");
    }

    #[test]
    fn replay_context_parent_listener_shares_live_child_event_and_generation() {
        use crate::replay_runner::FrameAccessOrigin;

        let source = r#"<!doctype html><html class=reftest-wait><style>
            body { margin: 0 }
            iframe { position: absolute; left: 24px; top: 16px; width: 100px; height: 80px; border: 0 }
            </style><script src="/resources/testdriver.js"></script><p id=out></p>
            <iframe id=child srcdoc="<style>body{margin:0}button{width:60px;height:32px}</style>
              <button id=oldTarget>old</button><script>
                window.proof = [];
                document.addEventListener('click', event => proof.push(event.target.id + ':' + event.defaultPrevented));
              </script>"></iframe>"#;
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp(source, 260.0, 180.0);
        let owner = document.get_element_by_id("child").unwrap();
        let make_child = |parent: &Document| {
            let source = crate::script_replay::frame_source(parent, owner);
            let mut renderer = Renderer::new();
            let doc = renderer.load_html_vp(&source, 100.0, 80.0);
            (
                FrameDoc { iframe: owner, source: source.clone(), doc, renderer },
                FrameScriptPage {
                    owner,
                    html: source,
                    directory: Path::new(".").into(),
                    document_url: None,
                    access_origin: FrameAccessOrigin::Inherited,
                },
            )
        };
        let (first, page) = make_child(&document);
        let mut frames = vec![first];
        let mut loader = |parent: &Document, requested, _: Option<&crate::replay_runner::FrameLocationNavigation>| {
            (requested == owner).then(|| make_child(parent))
        };
        let script = PageScript::classic(0, r#"
            const frame = document.getElementById('child');
            const output = document.getElementById('out');
            function waitForLoad() {
                return new Promise(resolve => { frame.onload = resolve; });
            }
            function click() {
                return new test_driver.Actions().pointerMove(33, 26).pointerDown().pointerUp().send();
            }
            async function run() {
                await waitForLoad();
                const old = frame.contentDocument;
                const root = old.documentElement;
                const target = old.getElementById('oldTarget');
                let calls = 0;
                let heldEvent;
                const capture = function (event) {
                    if (this !== root || event.currentTarget !== root || event.target !== target ||
                        !event.isTrusted || !event.composedPath().includes(old)) {
                        throw new Error('wrong parent child event target');
                    }
                    ++calls;
                    heldEvent = event;
                    event.preventDefault();
                };
                root.addEventListener('click', capture, {capture: true});
                root.addEventListener('click', capture, true);
                root.addEventListener('click', event => {
                    if (event !== heldEvent) throw new Error('parent event view identity changed');
                }, {capture: true, once: true});
                await click();
                if (calls !== 1 || frame.contentWindow.proof.join(',') !== 'oldTarget:true' ||
                    heldEvent.currentTarget !== null || heldEvent.target !== target) {
                    throw new Error('native child event or shared cancel state was lost');
                }
                const next = waitForLoad();
                frame.srcdoc = '<style>body{margin:0}button{width:60px;height:32px}</style><button id=newTarget>new</button>';
                await next;
                const current = frame.contentDocument;
                const replacement = current.getElementById('newTarget');
                if (current === old || old.defaultView !== null) throw new Error('expected a replacement child');
                root.removeEventListener('click', capture, true);
                let nextCalls = 0;
                current.documentElement.addEventListener('click', event => {
                    if (event.target !== replacement || !event.isTrusted) throw new Error('wrong replacement target');
                    ++nextCalls;
                });
                await click();
                if (calls !== 1 || nextCalls !== 1 || heldEvent.target !== target) {
                    throw new Error('event crossed the retired generation');
                }
                output.textContent = 'trusted child event and retirement';
            }
            run().catch(error => { output.textContent = error.message; })
                .finally(() => document.documentElement.classList.remove('reftest-wait'));
        "#);
        let dir = Path::new(".");
        let info = run_context_script_group(&mut document, &mut renderer, vec![(script, None)], dir, dir, None,
            false, false, &mut frames, vec![page], Some(&mut loader), None).unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        let out = document.get_element_by_id("out").unwrap();
        assert_eq!(document.text_content(out), "trusted child event and retirement");
    }

    #[test]
    fn replay_context_same_origin_initial_frame_keeps_its_document_when_hosted() {
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp("<!doctype html><p id=output></p>", 260.0, 180.0);
        let script = PageScript::classic(0, r#"
            const frame = document.createElement('iframe');
            const output = document.getElementById('output');
            frame.onload = () => {
                if (frame.contentDocument !== initial || initial.defaultView !== frame.contentWindow) {
                    throw new Error('promotion replaced a retained initial Document');
                }
                const constructor = frame.contentWindow.Function;
                if (typeof constructor !== 'function') throw new Error('missing hosted blank intrinsic');
                const readChild = new constructor("return document.getElementById('target').textContent");
                if (readChild() !== 'initial child') throw new Error('wrong child realm');
                frame.remove();
                let retired = false;
                try { new constructor("return document"); }
                catch (error) { retired = error.name === 'InvalidStateError'; }
                if (!retired || initial.defaultView !== null ||
                    initial.getElementById('target').textContent !== 'initial child') {
                    throw new Error('child WindowProxy remained current after retirement');
                }
                output.textContent = 'hosted blank with retained document';
            };
            document.body.appendChild(frame);
            const initial = frame.contentDocument;
            initial.documentElement.innerHTML = '<div id=target>initial child</div>';
        "#);
        let info = run_context_scripts(&mut document, &mut renderer, vec![(script, None)],
            Path::new("."), Path::new("."), None, false).unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        let output = document.get_element_by_id("output").unwrap();
        assert_eq!(document.text_content(output), "hosted blank with retained document");
    }

    #[test]
    fn replay_context_initial_iframe_root_inner_html_uses_its_exact_document() {
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp("<!doctype html><p id=output></p>", 260.0, 180.0);
        let script = PageScript::classic(0, r#"
            const frame = document.createElement('iframe');
            document.body.appendChild(frame);
            const initial = frame.contentDocument;
            const root = initial.documentElement;
            root.innerHTML = '<style>#owned { width: 41px; height: 29px }</style><div id=owned>old</div>';
            const child = initial.getElementById('owned');
            const rect = child.getBoundingClientRect();
            if (child.ownerDocument !== initial || child.textContent !== 'old' ||
                rect.width !== 41 || rect.height !== 29 || !root.innerHTML.includes('owned') ||
                document.getElementById('owned') !== null) {
                throw new Error('initial child root markup and style');
            }
            frame.remove();
            document.body.appendChild(frame);
            const current = frame.contentDocument;
            root.innerHTML = '<div id=retired>retained</div>';
            if (current === initial || initial.defaultView !== null ||
                initial.getElementById('retired').textContent !== 'retained' ||
                current.getElementById('retired') !== null || current.getElementById('owned') !== null ||
                child.isConnected || child.ownerDocument !== initial) {
                throw new Error('child root markup crossed document generations');
            }
            document.getElementById('output').textContent = 'child root markup';
        "#);
        let info = run_context_scripts(&mut document, &mut renderer, vec![(script, None)],
            Path::new("."), Path::new("."), None, false).unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        let output = document.get_element_by_id("output").unwrap();
        assert_eq!(document.text_content(output), "child root markup");
    }

    #[test]
    fn replay_context_initial_iframe_document_is_available_and_keeps_its_exact_generation() {
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp("<!doctype html><body><p id=output></p></body>", 200.0, 150.0);
        let script = PageScript::classic(0, r#"
            const result = [];
            const output = document.getElementById("output");
            const frame = document.createElement("iframe");
            const check = (value, label) => { if (!value) throw new Error(label); };
            document.body.appendChild(frame);
            const old = frame.contentDocument;
            check(old !== null && old.body.localName === "body", "initial HTML document");
            check(old === frame.contentDocument && old.defaultView === frame.contentWindow, "same-turn identity");
            const marker = old.createTextNode("old generation");
            old.body.appendChild(marker);
            frame.remove();
            check(frame.contentDocument === null && frame.contentWindow === null && old.defaultView === null,
                "detached child is retired");
            check(marker.ownerDocument === old && old.body.childNodes[0] === marker, "retained tree");
            document.body.appendChild(frame);
            const current = frame.contentDocument;
            check(current !== null && current !== old && current.body.childNodes.length === 0, "new generation");
            const sandboxed = document.createElement("iframe");
            sandboxed.setAttribute("sandbox", "");
            document.body.appendChild(sandboxed);
            check(sandboxed.contentWindow !== null && sandboxed.contentDocument === null, "opaque initial frame");
            const promoted = new Promise(resolve => setTimeout(() => {
                check(frame.contentDocument === current && current.defaultView === frame.contentWindow,
                    "scheduled child retains initial generation");
                result.push("promoted");
                resolve();
            }, 1));
            const transition = old.startViewTransition({types: ["detached", "retained"], update: () => {
                result.push("update");
            }});
            check(transition instanceof ViewTransition && transition.transitionRoot === old.documentElement,
                "branded detached transition");
            const active = document.startViewTransition();
            check(document.activeViewTransition === active, "active document transition");
            for (const value of [active, transition]) {
                check(Object.prototype.toString.call(value) === "[object ViewTransition]", "interface tag");
            }
            active.ready.catch(() => {});
            active.skipTransition();
            check(transition.types.has("detached") && transition.types.has("retained"), "transition types");
            transition.ready.catch(error => { result.push(error.name); });
            Promise.all([transition.finished, promoted]).then(() => { output.textContent = result.join(","); });
        "#);
        let info = run_context_scripts(&mut document, &mut renderer, vec![(script, None)],
            Path::new("."), Path::new("."), None, false).unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        let output = document.get_element_by_id("output").unwrap();
        assert_eq!(document.text_content(output), "AbortError,update,promoted");
    }

    #[test]
    fn replay_context_parent_old_capture_keeps_the_iframes_old_pixels() {
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp(
            "<!doctype html><html class=reftest-wait><style>body { margin:0 }
             iframe { position:absolute; left:10px; top:10px; width:48px; height:32px; border:0 }
             ::view-transition-group(root) { animation-play-state:paused }</style><iframe></iframe></html>",
            160.0, 90.0,
        );
        let script = PageScript::classic(0, r#"
            const child = document.querySelector("iframe").contentDocument;
            child.documentElement.style.backgroundColor = "green";
            const transition = document.startViewTransition(() => {
                child.documentElement.style.backgroundColor = "blue";
            });
            transition.ready.then(() => document.documentElement.classList.remove("reftest-wait"));
        "#);
        let mut frames = Vec::new();
        let info = run_context_script_group(&mut document, &mut renderer, vec![(script, None)],
            Path::new("."), Path::new("."), None, false, false, &mut frames, Vec::new(), None, None)
            .unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        let transition = document.active_view_transition().unwrap();
        let old = transition.named.iter().find(|image| image.name.as_str() == "root")
            .unwrap().old_image.as_ref().unwrap();
        let sample = ((16 * old.width + 16) * 4) as usize;
        assert_eq!(&old.pixels[sample..sample + 4], &[0, 128, 0, 255]);
        assert_eq!(frames.len(), 1);
        let mut child = frames.pop().unwrap();
        assert!(crate::replay_runner::paint_nested_document(&mut document, &mut child, false));
        let published = document.get_node(child.iframe).unwrap();
        assert_eq!((published.image_data_width, published.image_data_height), (48, 32));
        assert_eq!(&published.image_data.as_ref().unwrap()[..4], &[0, 0, 255, 255]);
    }

    #[test]
    fn replay_context_starts_parent_callbacks_on_exact_active_child_generations() {
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp("<!doctype html><body><p id=output></p></body>", 240.0, 170.0);
        let script = PageScript::classic(0, r#"
            const check = (value, label) => { if (!value) throw new Error(label); };
            function mountFrame() {
                const frame = document.createElement("iframe");
                frame.style.cssText = "width: 80px; height: 50px; border: 0";
                document.body.appendChild(frame);
                return frame;
            }
            const left = mountFrame();
            const right = mountFrame();
            const old = left.contentDocument;
            const peer = right.contentDocument;
            const release = Promise.withResolvers();
            const root = document.startViewTransition();
            const sibling = peer.startViewTransition({types: ["peer"], update: () => {
                peer.documentElement.style.background = "green";
            }});
            sibling.waitUntil(release.promise);
            sibling.types.add("persistent");
            let replacement;
            const stale = old.startViewTransition(() => {
                const marker = old.createTextNode("retained");
                old.body.appendChild(marker);
                left.remove();
                check(old.defaultView === null && old.activeViewTransition === null, "old generation inactive");
                document.body.appendChild(left);
                const current = left.contentDocument;
                check(current !== old && current.activeViewTransition === null, "new generation baseline");
                replacement = current.startViewTransition(() => {
                    current.documentElement.style.background = "blue";
                });
                check(current.activeViewTransition === replacement && replacement.transitionRoot === current.documentElement,
                    "new generation owner");
                check(marker.ownerDocument === old && old.body.childNodes[0] === marker, "old document retained");
            });
            check(old.activeViewTransition === stale && peer.activeViewTransition === sibling,
                "independent active child transitions");
            check(document.activeViewTransition === root, "parent owner");
            const staleReady = stale.ready.then(() => false, error => error.name === "AbortError");
            Promise.all([root.ready, sibling.ready, staleReady, stale.finished]).then(async values => {
                check(values[2], "stale generation ready rejection");
                await replacement.ready;
                check(peer.activeViewTransition === sibling && sibling.types.has("persistent"), "held sibling");
                check(peer.documentElement.style.background === "green" &&
                    left.contentDocument.documentElement.style.background === "blue", "per-document authored updates");
                release.resolve();
                await Promise.all([root.finished, sibling.finished, replacement.finished]);
                check(peer.activeViewTransition === null && left.contentDocument.activeViewTransition === null,
                    "completed child cleanup");
                output.textContent = "active,retired,replacement,peer,finished";
            });
        "#);
        let info = run_context_scripts(&mut document, &mut renderer, vec![(script, None)],
            Path::new("."), Path::new("."), None, false).unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        let output = document.get_element_by_id("output").unwrap();
        assert_eq!(document.text_content(output), "active,retired,replacement,peer,finished");
    }

    #[test]
    fn replay_context_preserves_authored_view_transition_identity_for_persisted_effects() {
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp(r##"<!doctype html>
            <style>
              :root { view-transition-name: none; }
              body { margin: 0; }
              div { width: 40px; height: 40px; background: green; }
              #first { view-transition-name: first; }
              #second { view-transition-name: second; }
              ::view-transition-group(*) { animation-name: none; }
            </style>
            <div id=first></div><div id=second></div>"##, 200.0, 100.0);
        let script = PageScript::classic(0, r#"
            const root = document.documentElement;
            const first = document.getElementById("first");
            const firstGroup = "::view-transition-group(first)";
            const secondGroup = "::view-transition-group(second)";
            const result = [];
            const read = pseudo => new DOMMatrix(getComputedStyle(root, pseudo).transform).e;
            async function withTransition(sample) {
                const hold = Promise.withResolvers();
                const transition = document.startViewTransition();
                transition.waitUntil(hold.promise);
                await transition.ready;
                try { sample(); } finally { hold.resolve(); }
                await transition.finished;
            }
            async function verify() {
                let persisted;
                await withTransition(() => {
                    const make = (pseudoElement, offset) => root.animate(
                        [{ transform: "none" }, { transform: "translateX(" + offset + "px)" }],
                        { pseudoElement, duration: 1000, fill: "forwards", composite: "accumulate" });
                    persisted = make(firstGroup, 100);
                    const ordinary = make(secondGroup, 40);
                    result.push(persisted.replaceState);
                    persisted.persist();
                    result.push(persisted.replaceState);
                    persisted.finish();
                    ordinary.finish();
                    result.push(read(firstGroup), read(secondGroup));
                });
                result.push(persisted.playState, persisted.effect.pseudoElement === firstGroup);
                document.body.appendChild(first);
                await withTransition(() => {
                    result.push(read(firstGroup), read(secondGroup),
                        root.getAnimations({subtree: true}).includes(persisted));
                });
            }
            verify();
        "#);
        let mut realm = PageRealm::new(&mut document, Some(&mut renderer), None, None).unwrap();
        let mut runtime = realm.bind();
        runtime.run_page_scripts(vec![(script, None)], Path::new("."), Path::new("."), None).unwrap();
        while runtime.next_timer().unwrap() {}
        let result = runtime.eval("result.join(',')").unwrap();
        assert!(matches!(&result, Value::String(value) if value.as_ref() ==
            "active,persisted,100,40,finished,true,100,0,true"), "{result:?}");
    }

    #[test]
    fn replay_context_composites_ordered_effects_on_the_initialized_view_transition_group() {
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp(r##"<!doctype html>
            <style>
              :root { view-transition-name: none; }
              body { margin: 0; }
              #target { width: 100px; height: 100px; background: green; view-transition-name: box; }
              ::view-transition-group(box) { animation-name: none; }
            </style>
            <div id=target></div>"##, 300.0, 100.0);
        let script = PageScript::classic(0, r#"
            const translations = [];
            async function sampleEffects() {
                const root = document.documentElement;
                const pseudoElement = "::view-transition-group(box)";
                const release = Promise.withResolvers();
                const transition = document.startViewTransition();
                transition.waitUntil(release.promise);
                await transition.ready;
                const observe = () => { translations.push(new DOMMatrix(getComputedStyle(root, pseudoElement).transform).e); };
                const make = (frames, composite) => root.animate(frames, {
                    duration: 1000, fill: "forwards", pseudoElement, composite
                });
                const first = make([{transform: "none"}, {transform: "translateX(100px)"}], "accumulate");
                first.finish();
                observe();
                const second = make([{offset: 1, transform: "translateX(100px)"}], "accumulate");
                second.currentTime = 0;
                observe();
                second.finish();
                observe();
                const replacement = make([{transform: "translateX(40px)", composite: "replace"},
                    {transform: "translateX(40px)", composite: "replace"}], "accumulate");
                replacement.finish();
                observe();
                release.resolve();
                await transition.finished;
            }
            sampleEffects();
        "#);
        let mut realm = PageRealm::new(&mut document, Some(&mut renderer), None, None).unwrap();
        let mut runtime = realm.bind();
        runtime.run_page_scripts(vec![(script, None)], Path::new("."), Path::new("."), None).unwrap();
        while runtime.next_timer().unwrap() {}
        let result = runtime.eval("translations.join(',')").unwrap();
        assert!(matches!(&result, Value::String(value) if value.as_ref() == "100,100,200,40"), "{result:?}");
    }

    #[test]
    fn replay_context_parks_document_animation_frames_during_view_transition_update() {
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp(r##"<!doctype html>
            <style>
              #scope { width: 20px; height: 20px; background: green; }
              ::view-transition-group(*) { animation-duration: 0s; }
            </style>
            <div id=scope></div>"##, 100.0, 100.0);
        let script = PageScript::classic(0, r#"
            const events = [];
            let settledAt, firstFrame;
            requestAnimationFrame(() => {
                const transition = document.startViewTransition(() => {
                    events.push("update");
                    cancelAnimationFrame(cancelled);
                    requestAnimationFrame(timestamp => {
                        events.push("second", timestamp === firstFrame);
                    });
                    return new Promise(resolve => setTimeout(() => {
                        settledAt = performance.now();
                        events.push("settle");
                        resolve();
                    }, 75));
                });
                const cancelled = requestAnimationFrame(() => { events.push("cancelled"); });
                requestAnimationFrame(timestamp => {
                    firstFrame = timestamp;
                    events.push("first", timestamp > settledAt,
                        timestamp === document.timeline.currentTime);
                });
                transition.ready.then(() => { events.push("ready"); });
                transition.finished.then(() => {
                    const scope = document.getElementById("scope");
                    const scoped = scope.startViewTransition(() => new Promise(resolve => {
                        requestAnimationFrame(() => {
                            events.push("scoped-frame");
                            resolve();
                        });
                    }));
                    scoped.ready.then(() => { events.push("scoped-ready"); });
                });
            });
        "#);
        let mut realm = PageRealm::new(&mut document, Some(&mut renderer), None, None).unwrap();
        let mut runtime = realm.bind();
        runtime.run_page_scripts(vec![(script, None)], Path::new("."), Path::new("."), None).unwrap();
        while runtime.next_timer().unwrap() {}
        let result = runtime.eval("events.join(',')").unwrap();
        assert!(matches!(&result, Value::String(value) if value.as_ref() ==
            "update,settle,ready,first,true,true,second,true,scoped-frame,scoped-ready"), "{result:?}");
        assert!(runtime.state.tasks.parked_animation_frames.is_empty());
    }

    #[test]
    fn replay_context_settles_scoped_view_transition_rejections_at_start_and_update() {
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp(
            "<!doctype html><span id=invalid>Inline</span><div id=valid>Block</div><p id=output></p>",
            240.0, 170.0,
        );
        let script = PageScript::classic(0, r#"
            function outcome(promise) {
                return Promise.race([
                    promise.then(() => "resolved", reason => reason.name),
                    new Promise(resolve => setTimeout(() => resolve("pending"), 64))
                ]);
            }
            async function settle(owner, change) {
                let calls = 0;
                const transition = owner.startViewTransition(() => {
                    ++calls;
                    if (change) owner.style.display = "inline";
                });
                const states = await Promise.all([
                    outcome(transition.ready), outcome(transition.updateCallbackDone), outcome(transition.finished)
                ]);
                return [states.join(","), calls, owner.activeViewTransition === null].join(":");
            }
            Promise.all([settle(invalid, false), settle(valid, true)]).then(states => {
                output.textContent = states.join(";");
            });
        "#);
        let info = run_context_scripts(&mut document, &mut renderer, vec![(script, None)],
            Path::new("."), Path::new("."), None, false).unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        let output = document.get_element_by_id("output").unwrap();
        assert_eq!(document.text_content(output),
            "InvalidStateError,resolved,resolved:1:true;InvalidStateError,resolved,resolved:1:true");
    }

    #[test]
    fn replay_context_view_transition_timeout_preserves_update_and_peer_lifetime() {
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp(r##"<!doctype html>
            <style>
              #target, #peer { width: 20px; height: 20px; background: green; }
              ::view-transition-group(*) { animation-duration: 0s; }
            </style>
            <div id=target></div><div id=peer></div>"##, 100.0, 100.0);
        let script = PageScript::classic(0, r#"
            const target = document.getElementById("target");
            const peer = document.getElementById("peer");
            const events = [];
            const update = new Promise(resolve => setTimeout(resolve, 4200));
            const peerDone = new Promise(resolve => setTimeout(resolve, 4300));
            const transition = target.startViewTransition(() => update);
            const held = peer.startViewTransition();
            held.waitUntil(peerDone);
            transition.ready.catch(error => {
                events.push(error.name, target.activeViewTransition === null,
                    peer.activeViewTransition === held);
            });
            transition.updateCallbackDone.then(() => { events.push("update"); });
            transition.finished.then(() => { events.push("finished"); });
            held.finished.then(() => { events.push("peer"); });
        "#);
        let mut realm = PageRealm::new(&mut document, Some(&mut renderer), None, None).unwrap();
        let mut runtime = realm.bind();
        runtime.run_page_scripts(vec![(script, None)], Path::new("."), Path::new("."), None).unwrap();
        while runtime.next_timer().unwrap() {}
        let result = runtime.eval("events.join(',')").unwrap();
        assert!(matches!(&result, Value::String(value)
            if value.as_ref() == "TimeoutError,true,true,update,finished,peer"), "{result:?}");
        assert!(runtime.state.tasks.view_transitions.is_empty());
    }

    #[test]
    fn replay_context_settled_and_replaced_transitions_cancel_update_timeouts() {
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp(r##"<!doctype html>
            <style>::view-transition-group(*) { animation-duration: 0s; }</style>
            <div style="background:green;width:20px;height:20px"></div>"##, 100.0, 100.0);
        let script = PageScript::classic(0, r#"
            const events = [];
            const pending = document.startViewTransition(() => {
                setTimeout(() => {
                    const replacement = document.startViewTransition(() => Promise.resolve());
                    replacement.ready.then(() => { events.push("ready"); });
                    replacement.finished.then(() => { events.push("finished"); });
                }, 50);
                return new Promise(() => {});
            });
            pending.ready.catch(error => { events.push(error.name); });
        "#);
        let mut realm = PageRealm::new(&mut document, Some(&mut renderer), None, None).unwrap();
        let mut runtime = realm.bind();
        runtime.run_page_scripts(vec![(script, None)], Path::new("."), Path::new("."), None).unwrap();
        while runtime.next_timer().unwrap() {}
        let result = runtime.eval("events.join(',')").unwrap();
        assert!(matches!(&result, Value::String(value)
            if value.as_ref() == "AbortError,ready,finished"), "{result:?}");
        assert!(runtime.state.tasks.time < 4000);
        assert!(runtime.state.tasks.view_transitions.is_empty());
    }

    #[test]
    fn replay_context_element_client_rects_wrap_native_fragments_as_a_snapshot() {
        let mut renderer = Renderer::new();
        let html = r#"<!doctype html><style>body { margin: 0; font: 20px / 16px monospace }</style>
            <span id=fragment>AAAA<br>BBBB</span><p id=out></p>"#;
        let mut document = renderer.load_html_vp(html, 200.0, 100.0);
        let script = PageScript::classic(0, r#"
            const element = document.querySelector('#fragment');
            const rects = element.getClientRects();
            const length = rects.length;
            if (!(rects instanceof DOMRectList) || Object.prototype.toString.call(rects) !== '[object DOMRectList]' ||
                length < 2 || !(rects[0] instanceof DOMRect) || rects[0] !== rects.item(0) ||
                [...rects][1] !== rects.item(1) || rects[1].y <= rects[0].y || rects.item(length) !== null) {
                throw new Error('incorrect native rectangle snapshot');
            }
            element.style.display = 'none';
            if (element.getClientRects().length !== 0 || rects.length !== length || rects.item(0) !== rects[0]) {
                throw new Error('the previously returned rectangles changed');
            }
            document.querySelector('#out').textContent = 'rectangles passed';
        "#);
        let directory = Path::new(".");
        let info = run_context_scripts(&mut document, &mut renderer, vec![(script, None)],
            directory, directory, None, false).unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        assert_eq!(document.text_content(document.get_element_by_id("out").unwrap()), "rectangles passed");
    }

    #[test]
    fn replay_context_dom_matrix_reads_css_strings_and_geometry_members() {
        let mut document = crate::html::parse_html("<div></div>");
        let mut page_realm = PageRealm::new(&mut document, None, None, None).unwrap();
        let mut runtime = page_realm.bind();
        let result = runtime.eval(r#"
            const readOnly = new DOMMatrixReadOnly("matrix(1, 0, 0, 1, 10.5, 20.7)");
            const mutable = new DOMMatrix(readOnly);
            const precise = new DOMMatrix("matrix(1, 0, 0, 1, 0.12345678123456, 0)");
            const combined = new DOMMatrix("scale(2) translateX(5px)");
            const three = new DOMMatrix("scale3d(1, 1, 1)");
            const sequence = new DOMMatrix(new Float64Array([2, 0, 0, 2, 3, 4]));
            const invalidTransforms = ["translateX(5em)", "translateX(5rem)",
                "translateX(50%)", "scale(sign(1em))", "unset"];
            const wronglyAccepted = invalidTransforms.filter(source => {
                try { new DOMMatrix(source); return true; }
                catch (error) { return error.name !== "SyntaxError"; }
            });
            mutable.m41 = 50.25;
            mutable.m43 = 10;
            mutable.m43 = 0;
            const readonlyMember = Object.getOwnPropertyDescriptor(DOMMatrixReadOnly.prototype, "e");
            [
                ["readonly setter", readonlyMember.set === undefined],
                ["constructor length " + DOMMatrixReadOnly.length, DOMMatrixReadOnly.length === 0],
                ["readonly CSS values", readOnly.e === 10.5 && readOnly.f === 20.7 && readOnly.is2D],
                ["copy and aliases", mutable.e === 50.25 && mutable.m41 === 50.25 && !mutable.is2D],
                ["literal double " + precise.e, precise.e === 0.12345678123456],
                ["composition " + combined.toString(), combined.e === 10 && combined.a === 2],
                ["syntactic 3D", !three.is2D && three.isIdentity],
                ["typed sequence", sequence.e === 3 && sequence.f === 4],
                ["invalid transform inputs " + wronglyAccepted.join(", "), wronglyAccepted.length === 0],
            ].filter(([, passed]) => !passed).map(([name]) => name).join("; ");
        "#).unwrap();
        let Value::String(failed) = result else { panic!("unexpected probe result: {result:?}") };
        assert_eq!(failed.to_string(), "", "DOMMatrix assertions");
    }

    #[test]
    fn replay_context_location_writes_the_current_document_fragment() {
        let mut document = crate::html::parse_html("<p id=target>Example</p>");
        let mut page_realm = PageRealm::new(&mut document, None, None, None).unwrap();
        let mut runtime = page_realm.bind();
        runtime.state.window.set_url(Some("https://example.test/page?mode=test".into()));
        runtime.eval(r###"
            window.location.hash = "anchor marker";
            if (location.hash !== "#anchor%20marker" || location.search !== "?mode=test") {
                throw new Error("hash setter");
            }
            location.hash = "##anchor";
            if (location.hash !== "##anchor") throw new Error("embedded hash");
            location.href = "#:~:text=Example";
            if (location.hash !== "" || String(location) !== "https://example.test/page?mode=test#") {
                throw new Error("relative text directive href");
            }
            location.href = "https://example.test/page?mode=test#target:~:text=Example";
            if (location.hash !== "#target" || String(location) !== "https://example.test/page?mode=test#target") {
                throw new Error("fragment href setter");
            }
            location.href = "/other#reject";
            if (location.pathname !== "/page" || location.hash !== "#target") {
                throw new Error("current-page location changed");
            }
        "###).unwrap();
        assert_eq!(runtime.document.highlights.text_directive(), Some("text=Example"));
        assert_eq!(runtime.document.fragment_target_id(), runtime.document.get_element_by_id("target").unwrap());

        runtime.eval(r#"
            location.hash = "";
            if (location.hash !== "" || location.href !== "https://example.test/page?mode=test#") {
                throw new Error("cleared hash");
            }
        "#).unwrap();
        assert_eq!(runtime.document.highlights.text_directive(), None);
    }

    #[test]
    fn replay_context_appends_character_data_without_resetting_live_ranges() {
        let mut document = crate::html::parse_html("<p id=target></p>");
        let mut page_realm = PageRealm::new(&mut document, None, None, None).unwrap();
        let mut runtime = page_realm.bind();
        runtime.eval(r#"
            const text = document.createTextNode("a");
            document.getElementById("target").appendChild(text);
            const range = document.createRange();
            range.setStart(text, 1);
            range.setEnd(text, 1);
            text.appendData("😀");
            if (text.data !== "a😀" || text.length !== 3 || range.startOffset !== 1 || range.endOffset !== 1) {
                throw new Error("text data or range endpoint");
            }
            const comment = document.createComment("b");
            comment.appendData(null);
            if (comment.data !== "bnull") throw new Error("comment data conversion");
            let missingArgument = false;
            try { text.appendData(); } catch (error) { missingArgument = error.name === "TypeError"; }
            if (!missingArgument) throw new Error("missing data argument");
            let wrongReceiver = false;
            const value = { toString() { throw new Error("converted argument before receiver check"); } };
            try { CharacterData.prototype.appendData.call(document.body, value); }
            catch (error) { wrongReceiver = error.name === "TypeError"; }
            if (!wrongReceiver) throw new Error("receiver brand check");
        "#).unwrap();
    }

    #[test]
    fn replay_context_restores_deterministic_browser_globals() {
        replay_position::take_log();
        let mut document = crate::html::parse_html("<p id=out title=hello></p>");
        let make_random = || {
            let mut second = crate::html::parse_html("<p></p>");
            let mut page_realm = PageRealm::new(&mut second, None, None, None).unwrap();
            let mut runtime = page_realm.bind();
            runtime.eval("Math.random()").unwrap().to_string()
        };
        let expected = make_random();
        {
            let mut page_realm = PageRealm::new(&mut document, None, None, None).unwrap();
            let mut runtime = page_realm.bind();
            let value = runtime.eval(r#"
                const node = out;
                const first = Math.random();
                const before = Date.now();
                const again = () => globalThis.out === node && window.out === node;
                if (!again() || node.getAttributeNames().join(",") !== "id,title") throw "named element";
                node.setAttribute("id", "renamed");
                if (typeof out !== "undefined" || renamed !== node) throw "named element after ID change";
                { const renamed = 11; if (renamed !== 11) throw "lexical binding"; }
                console.log("loaded", first);
                setTimeout(() => {
                    renamed.textContent = [before, Date.now(), new Date().getTime(), performance.now(), first].join("|");
                }, 7);
                first;
            "#).unwrap();
            assert_eq!(value.to_string(), expected);
            assert!(runtime.next_timer().unwrap());
            assert_eq!(runtime.state.uncaught, 0);
        }
        assert_eq!(
            document.text_content(document.get_element_by_id("renamed").unwrap()),
            format!("0|7|7|7|{expected}"),
        );
        let log = replay_position::take_log();
        assert_eq!(log.console.len(), 1);
        assert_eq!(log.console[0].level, "log");
        assert_eq!(log.console[0].text, format!("loaded {expected}"));
    }

    #[test]
    fn replay_context_engine_runs_a_testharness_page_end_to_end() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/replay_tests");
        let runner = Runner::with_script_engine(
            RunnerConfig::new(&dir),
            Box::new(|_| {}),
            Box::new(ContextScriptEngine),
        );
        let mut report = String::new();
        let path = dir.join("replay-context-page.html");
        let outcome = runner.run_file(path.to_str().unwrap(), &mut report, &mut || {});
        assert_eq!(outcome.result(), ("PASS", None), "{report}");
        assert!(outcome.unsupported.is_empty(), "{report}");
        assert!(
            outcome.replayed.is_some_and(|(_, uncaught)| uncaught == 0),
            "{report}"
        );
        let subtests = outcome.subtests;
        assert_eq!(subtests.len(), 2, "{report}");
        assert!(
            subtests.iter().all(|test| test.status == "PASS"),
            "{report}"
        );
    }

    #[test]
    fn replay_context_cancel_preserves_same_target_effects_and_idle_slots() {
        let html = r#"<!doctype html><style>
            div { width:10px; height:10px }
            #target { animation: widen 60s, tall 60s }
            #duplicates { animation: tall 60s, tall 60s }
            @keyframes widen { from, to { width:40px } }
            @keyframes tall { from, to { height:30px } }
            </style><div id="target"></div><div id="duplicates"></div>"#;
        let script = PageScript::classic(0, r#"
            const target = document.getElementById('target');
            const [widen, tall] = target.getAnimations();
            const duplicateTarget = document.getElementById('duplicates');
            const [first, second] = duplicateTarget.getAnimations();
            const pending = widen.finished;
            let rejected;
            pending.catch(error => { rejected = error.name; });
            widen.cancel();
            first.cancel();
            if (widen.currentTime !== null || widen.playState !== 'idle' || widen.finished === pending ||
                duplicateTarget.getAnimations()[0] !== second || second.playState === 'idle') {
                throw new Error('cancellation lost playback identity');
            }
            target.style.marginLeft = '1px';
            requestAnimationFrame(() => {
                const list = target.getAnimations();
                const style = getComputedStyle(target);
                if (list.length !== 1 || list[0] !== tall || style.width !== '10px' ||
                    style.height !== '30px' || rejected !== 'AbortError') {
                    throw new Error('cancellation changed an independent effect or revived the idle slot');
                }
                widen.play();
                requestAnimationFrame(() => {
                    if (!target.getAnimations().includes(widen) || getComputedStyle(target).width !== '40px')
                        throw new Error('an idle effect did not restart');
                    target.setAttribute('data-proof', 'cancelled-and-restarted');
                });
            });
        "#);
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp(html, 100.0, 100.0);
        let info = run_context_scripts(&mut document, &mut renderer, vec![(script, None)],
            Path::new("."), Path::new("."), None, false).unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        let target = document.get_element_by_id("target").unwrap();
        assert_eq!(document.get_attribute(target, "data-proof").as_deref(), Some("cancelled-and-restarted"));
    }

    #[test]
    #[ignore = "requires a loopback HTTP listener"]
    fn replay_context_hosted_svg_use_revalidates_and_completes_each_element() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let page = format!("http://{}/page", listener.local_addr().unwrap());
        let markup = "<!doctype html><html class=reftest-wait><svg id=s width=20 height=20></svg></html>";
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_with_base(markup, &page, 100.0, 100.0);
        let server = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut headers = Vec::new();
            while headers.len() < 2 && Instant::now() < deadline {
                let mut stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    Err(error) => panic!("HTTP fixture accept: {error}"),
                };
                stream.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
                let mut reader = BufReader::new(&stream);
                let mut request = Vec::new();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" { break; }
                    request.push(line);
                }
                assert!(request[0].starts_with("GET /icons.svg HTTP/1.1"));
                let conditional = request.iter().any(|line| line.trim().eq_ignore_ascii_case("If-None-Match: \"icons\""));
                headers.push(conditional);
                if conditional {
                    write!(stream, "HTTP/1.1 304 Not Modified\r\nConnection: close\r\n\r\n").unwrap();
                } else {
                    let body = r#"<svg xmlns="http://www.w3.org/2000/svg"><rect id="square" width="10" height="10"/></svg>"#;
                    // Leave the current virtual task available while the worker reads HTTP.
                    std::thread::sleep(Duration::from_millis(30));
                    write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: image/svg+xml\r\nCache-Control: max-age=0\r\nETag: \"icons\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                }
            }
            headers
        });
        let script = PageScript::classic(0, r#"
            const svg = document.getElementById('s');
            let immediateTimerRan = false;
            function appendUse(x, next) {
                const use = document.createElementNS('http://www.w3.org/2000/svg', 'use');
                use.setAttribute('href', '/icons.svg#square');
                use.setAttribute('x', String(x));
                use.onerror = () => { throw new Error('hosted SVG use failed'); };
                use.onload = event => {
                    const rect = use.getBoundingClientRect();
                    if (event.target !== use) throw new Error('hosted SVG use load target differs');
                    if (rect.width !== 10 || rect.height !== 10) {
                        throw new Error('hosted SVG use loaded with client size ' + rect.width + '×' + rect.height);
                    }
                    next();
                };
                svg.appendChild(use);
            }
            window.onload = () => requestAnimationFrame(() => {
                appendUse(0, () => {
                    if (!immediateTimerRan) throw new Error('a pending fetch blocked an immediate task');
                    appendUse(10, () => {
                        svg.setAttribute('data-proof', 'two-hosted-loads');
                        document.documentElement.classList.remove('reftest-wait');
                    });
                });
                setTimeout(() => { immediateTimerRan = true; }, 0);
                setTimeout(() => { throw new Error('a later timer outran a pending fetch'); }, 1000);
            });
        "#);
        replay_position::take_log();
        let info = run_context_scripts(&mut document, &mut renderer, vec![(script, None)],
            Path::new("."), Path::new("."), Some(page), false);
        let headers = server.join().unwrap();
        let log = replay_position::take_log();
        assert_eq!(info.unwrap().unwrap().uncaught, 0, "script errors: {:?}", log.errors);
        assert_eq!(headers, [false, true]);
        let svg = document.get_element_by_id("s").unwrap();
        assert_eq!(document.get_attribute(svg, "data-proof").as_deref(), Some("two-hosted-loads"));
    }

    #[test]
    fn replay_context_schedules_only_current_registered_svg_timing_observers() {
        let markup = r#"<main id="outside"></main><section id="timing"><svg id="clock"><rect>
            <animate id="pulse" attributeName="x" from="0" to="1" dur="1s" repeatCount="indefinite"/>
        </rect></svg></section>"#;
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp(markup, 100.0, 100.0);
        let mut realm = PageRealm::new(&mut doc, Some(&mut renderer), None, None).unwrap();
        let mut runtime = realm.bind();
        let epoch = runtime.now();
        let clock = runtime.document.get_element_by_id("clock").unwrap();
        runtime.document.find_webcore_mut(clock).unwrap().svg_animation_start_time = Some(epoch);
        crate::svg::tick_svg_animations(runtime.document, epoch);
        replay_position::take_log();
        runtime.eval(r#"
            const pulse = document.getElementById('pulse');
            const outside = document.getElementById('outside');
            const timing = document.getElementById('timing');
            function never() { throw new Error('unobserved callback fired'); }
            outside.addEventListener('repeatEvent', never);
            timing.addEventListener('repeatEvent', never);
            pulse.addEventListener('repeatEvent', never);
            pulse.removeEventListener('repeatEvent', never);
        "#).unwrap();
        assert!(runtime.next_scheduled(true).is_none());
        runtime.eval(r#"
            let repeatCount = 0;
            timing.addEventListener('repeatEvent', event => {
                if (!event.isTrusted || event.type !== 'repeatEvent' ||
                    event.target !== pulse || event.currentTarget !== timing)
                    throw new Error('wrong registered SVG target or repeat');
                repeatCount++;
                timing.setAttribute('data-observed', 'one');
            }, {capture:true, once:true});
        "#).unwrap();
        assert!(runtime.next_scheduled(false).is_none());
        let task = runtime.next_scheduled(true).expect("registered SVG capture deadline");
        assert_eq!(task.time(), 1000);
        runtime.run_scheduled(task).unwrap();
        runtime.sample_animations();
        while runtime.dispatch_native_event().unwrap() {}
        let log = replay_position::take_log();
        assert_eq!(runtime.state.uncaught, 0, "script errors: {:?}", log.errors);
        assert!(matches!(runtime.eval("repeatCount"), Ok(Value::Number(1.0))));
        let timing = runtime.document.get_element_by_id("timing").unwrap();
        assert_eq!(runtime.document.get_attribute(timing, "data-observed").as_deref(), Some("one"));
        assert!(runtime.next_scheduled(true).is_none());
    }

    #[test]
    fn replay_context_captures_authored_svg_end_without_script_tasks() {
        let markup = r##"<!doctype html><html class="reftest-wait">
            <svg><use href="#hidden"/></svg>
            <svg style="display:none"><symbol id="hidden"><rect width="10" height="10" fill="red">
                <animate id="anim" attributeName="fill" values="red;green" dur="150ms" fill="freeze"
                    onend="capture(event)"/>
            </rect></symbol></svg>
            <svg><rect width="1" height="1"><animate attributeName="x" from="0" to="1"
                dur="10s" repeatCount="indefinite" onrepeat="throw new Error('captured past finish')"/>
            </rect></svg></html>"##;
        let script = PageScript::classic(0, r#"
            function capture(event) {
                if (event.type !== 'endEvent' || event.target !== document.getElementById('anim')) {
                    throw new Error('unexpected SVG timing event');
                }
                document.documentElement.setAttribute('data-sampled', event.type);
                document.documentElement.classList.remove('reftest-wait');
            }
        "#);
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp(markup, 100.0, 100.0);
        let info = run_context_scripts(&mut document, &mut renderer, vec![(script, None)],
            Path::new("."), Path::new("."), None, false).unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        let root = document.document_element().unwrap();
        assert_eq!(document.get_attribute(root, "data-sampled").as_deref(), Some("endEvent"));
    }

    #[test]
    fn replay_context_external_svg_use_loads_each_connected_element() {
        let html = r#"<svg id="sheet"><rect id="local" width="1" height="1"/></svg>"#;
        let script = PageScript::classic(0, r##"
            const sheet = document.getElementById('sheet');
            const svg = 'http://www.w3.org/2000/svg';
            const xlink = 'http://www.w3.org/1999/xlink';
            const calls = [];
            function use(source) {
                const element = document.createElementNS(svg, 'use');
                element.setAttributeNS(xlink, 'xlink:href', source);
                return element;
            }
            const invalid = () => { throw new Error('unexpected use resource event'); };
            const sameDocument = use('#local');
            sameDocument.onload = sameDocument.onerror = invalid;
            sheet.appendChild(sameDocument);
            const removed = use('webcore.svg');
            removed.onload = removed.onerror = invalid;
            sheet.appendChild(removed);
            sheet.removeChild(removed);

            const failed = use('webcore-missing-test-resource.svg');
            failed.onload = invalid;
            failed.onerror = function(event) {
                if (event.target !== failed || this !== failed || !event.isTrusted || !event.bubbles ||
                    event.cancelable) throw new Error('invalid external error event');
                calls.push('error');
            };
            sheet.appendChild(failed);

            const first = use('wrong-file.svg');
            first.onerror = invalid;
            first.onload = function(event) {
                if (event.target !== first || this !== first || !event.isTrusted || event.bubbles) {
                    throw new Error('invalid external completion event');
                }
                calls.push('first');
                const second = first.cloneNode(false);
                second.onload = () => {
                    calls.push('second');
                    sheet.setAttribute('data-loads', calls.join(','));
                };
                second.onerror = invalid;
                const fragment = document.createDocumentFragment();
                fragment.appendChild(second);
                sheet.appendChild(fragment);
            };
            first.setAttribute('href', 'webcore.svg');
            sheet.appendChild(first);
        "##);
        let base = format!("file://{}/src/browser/assets/svg-use.html", env!("CARGO_MANIFEST_DIR"));
        let mut renderer = Renderer::new();
        let mut document = crate::load_html_with_base(html, &base, 100.0, 100.0);
        let info = run_context_scripts(&mut document, &mut renderer, vec![(script, None)],
            Path::new("."), Path::new("."), None, true).unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        assert_eq!(document.get_attribute(document.get_element_by_id("sheet").unwrap(), "data-loads").as_deref(),
            Some("error,first,second"));
    }

    #[test]
    fn replay_context_authored_images_use_the_selected_request_before_window_load() {
        let html = r#"<!doctype html><body>
            <img id=selected src=green-1x1.png srcset="green-16x16.png 1x"
                 onload="document.body.setAttribute('data-picked', this.naturalWidth)">
            <img id=replaced src=green-256x256.png>
        </body>"#;
        let script = PageScript::classic(0, r#"
            const replaced = document.getElementById('replaced');
            replaced.onload = () => document.body.setAttribute('data-replaced', replaced.naturalWidth);
            replaced.src = 'green-2x2.png';
            window.onload = () => {
                const picked = document.body.getAttribute('data-picked');
                const width = document.body.getAttribute('data-replaced');
                document.body.setAttribute('data-at-window-load', picked + ',' + width);
            };
        "#);
        let base = concat!(env!("CARGO_MANIFEST_DIR"), "/data/wpt/wpt/images/image-load-probe.html");
        let mut renderer = Renderer::new();
        let mut document = crate::load_html_with_base(html, base, 100.0, 100.0);
        let info = run_context_scripts(&mut document, &mut renderer, vec![(script, None)],
            Path::new("."), Path::new("."), None, true).unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        assert_eq!(document.get_attribute(document.body().unwrap(), "data-at-window-load").as_deref(), Some("16,2"));
    }

    #[test]
    fn replay_context_image_factory_loads_detached_images_with_real_dimensions() {
        let html = r#"<!doctype html><body></body>"#;
        let script = PageScript::classic(0, r##"
            const image = new Image(7, 8);
            if (!(image instanceof Image && image instanceof HTMLImageElement) || image.isConnected ||
                image.getAttribute('width') !== '7' || image.getAttribute('height') !== '8') {
                throw new Error('wrong factory result');
            }
            const trace = [];
            const url = 'data:image/svg+xml,' + encodeURIComponent(
                `<svg xmlns="http://www.w3.org/2000/svg" width="2" height="3"/>`);
            document.addEventListener('load', () => trace.push('unexpected document capture'), true);
            image.onload = function(event) {
                if (event.target !== image || this !== image || !event.isTrusted || event.bubbles ||
                    image.naturalWidth !== 2 || image.naturalHeight !== 3 || !image.complete) {
                    throw new Error('wrong detached image completion');
                }
                trace.push('early');
            };
            image.src = url;
            window.onload = () => {
                trace.push('window');
                if (!image.complete || image.naturalWidth !== 2) throw new Error('early image missed window load');
                const later = new Image();
                later.src = url;
                later.onload = () => {
                    trace.push('late');
                    document.body.setAttribute('data-result', trace.join(','));
                };
            };
        "##);
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp(html, 100.0, 100.0);
        let info = run_context_scripts(&mut document, &mut renderer, vec![(script, None)],
            Path::new("."), Path::new("."), None, true).unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        assert_eq!(document.get_attribute(document.body().unwrap(), "data-result").as_deref(),
            Some("early,window,late"));
    }

    #[test]
    fn replay_context_clones_live_template_contents_into_the_page() {
        let mut document = crate::html::parse_html(r#"<!doctype html><template id="template">
            <svg><rect id="inTemplate" width="5" height="5"/></svg></template>"#);
        let mut realm = PageRealm::new(&mut document, None, None, None).unwrap();
        let mut runtime = realm.bind();
        let result = runtime.eval(r#"
            const template = document.getElementById('template');
            const content = template.content;
            const live = template instanceof HTMLTemplateElement && content instanceof DocumentFragment &&
                template.content === content && template.childNodes.length === 0 &&
                !content.isConnected && document.getElementById('inTemplate') === null;
            const clone = content.cloneNode(true);
            document.body.appendChild(clone);
            const shape = document.getElementById('inTemplate');
            live && clone !== content && clone.childNodes.length === 0 && content.childNodes.length > 0 &&
                shape.namespaceURI === 'http://www.w3.org/2000/svg' && shape.isConnected;
        "#).unwrap();
        assert!(matches!(result, Value::Bool(true)));
    }

    #[test]
    fn replay_context_svg_object_reads_the_real_authorized_document() {
        use crate::script_replay::{WindowDoc, WindowHost};
        struct LocalPage(String);
        impl WindowHost for LocalPage {
            fn page_url(&self) -> String { self.0.clone() }
            fn load_window(&mut self, _: &str, _: f32, _: f32) -> Option<WindowDoc> { None }
        }
        let temporary = std::env::temp_dir().join(format!("wc_svg_object_replay_{}", std::process::id()));
        let corpus = temporary.join("corpus");
        std::fs::create_dir_all(&corpus).unwrap();
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 8"/>"#;
        std::fs::write(corpus.join("inside.svg"), svg).unwrap();
        std::fs::write(temporary.join("outside.svg"), svg).unwrap();
        #[cfg(unix)]
        let outside = {
            std::os::unix::fs::symlink("../outside.svg", corpus.join("alias.svg")).unwrap();
            "alias.svg"
        };
        #[cfg(not(unix))]
        let outside = "../outside.svg";
        let html = r#"<!doctype html><body>
            <object id="firstObject" data="inside.svg" src="ignored.svg" srcdoc="ignored"></object>
            <object id="secondObject" data="inside.svg"></object>
            <object id="outsideObject" data="OUTSIDE"></object>
            <script>
            const first = document.getElementById('firstObject');
            const second = document.getElementById('secondObject');
            const child = first.contentDocument;
            const root = child.documentElement;
            if (!(first instanceof HTMLObjectElement) || !(child instanceof XMLDocument) ||
                first.contentDocument !== child || child.documentElement !== root ||
                root.ownerDocument !== child || root === second.contentDocument.documentElement ||
                document.getElementById('outsideObject').contentDocument !== null) {
                throw new Error('incorrect object document identity or authorization');
            }
            root.setAttribute('viewBox', '8 4 8 4');
            if (root.getAttribute('viewBox') !== '8 4 8 4' ||
                second.contentDocument.documentElement.getAttribute('viewBox') !== '0 0 16 8') {
                throw new Error('object document mutation was not isolated');
            }
            first.setAttribute('data', 'not-loaded.svg');
            if (first.contentDocument !== null || root.getAttribute('viewBox') !== '8 4 8 4') {
                throw new Error('stale object binding did not retain its own old document');
            }
            document.body.setAttribute('data-result', 'passed');
            </script>"#.replace("OUTSIDE", outside);
        let page_file = corpus.join("objects.html");
        std::fs::write(&page_file, &html).unwrap();
        let page_url = reqwest::Url::from_file_path(&page_file).unwrap().to_string();
        let base = reqwest::Url::from_directory_path(&corpus).unwrap().to_string();
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_with_base(&html, &base, 200.0, 150.0);
        let mut frames = Vec::new();
        for owner in document.get_elements_by_tag_name("object") {
            let mut inner = Renderer::new();
            let child = crate::load_embedded_svg_document(&document, owner, &mut inner).unwrap();
            frames.push(FrameDoc { iframe: owner, source: crate::script_replay::frame_source(&document, owner),
                doc: child, renderer: inner });
        }
        assert_eq!(frames.len(), 3);
        let engine = ContextScriptEngine;
        let info = engine.run_page_with_frame_tasks(PageScriptContext {
            html: &html, document: &mut document, renderer: &mut renderer,
            page_dir: &corpus, wpt_root: &corpus, frames: &mut frames,
            load_frame: &mut |_, _| None, windows: Some(&mut LocalPage(page_url)),
        }, Vec::new(), &mut |_, _, _| None).unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        assert_eq!(document.get_attribute(document.body().unwrap(), "data-result").as_deref(), Some("passed"));
        let actual = &frames[0].doc;
        assert_eq!(actual.get_attribute(actual.document_element().unwrap(), "viewBox").as_deref(), Some("8 4 8 4"));
        let _ = std::fs::remove_dir_all(temporary);
    }

    #[test]
    fn replay_context_clip_path_units_reflects_live_enumeration() {
        let mut document = crate::html::parse_html(
            r#"<!doctype html><svg><clipPath id="clip" transform="scale(2)" clipPathUnits="objectBoundingBox"/></svg>"#,
        );
        let mut realm = PageRealm::new(&mut document, None, None, None).unwrap();
        let mut runtime = realm.bind();
        let result = runtime.eval(r#"
            'use strict';
            const clip = document.getElementById('clip');
            const units = clip.clipPathUnits;
            const before = clip instanceof SVGClipPathElement && units instanceof SVGAnimatedEnumeration &&
                units === clip.clipPathUnits && units.baseVal === 2 && units.animVal === 2 &&
                clip.transform.baseVal.getItem(0).matrix.a === 2;
            units.baseVal = 1;
            const reflected = units.animVal === 1 && clip.getAttribute('clipPathUnits') === 'userSpaceOnUse';
            clip.setAttribute('clipPathUnits', 'invalid');
            const invalid = units.baseVal === 1 && units.animVal === 1;
            clip.removeAttribute('clipPathUnits');
            const removed = units.baseVal === 1 && !clip.hasAttribute('clipPathUnits');
            let rejected = 0;
            try { units.baseVal = 0; } catch (error) { if (error instanceof TypeError) rejected++; }
            try { units.animVal = 2; } catch (error) { if (error instanceof TypeError) rejected++; }
            before && reflected && invalid && removed && rejected === 2 && !clip.hasAttribute('clipPathUnits');
        "#).unwrap();
        assert!(matches!(result, Value::Bool(true)));
    }

    #[test]
    fn replay_context_input_value_updates_live_native_state() {
        let mut document = crate::html::parse_html(
            "<input id=text value=default><input id=check type=checkbox><input id=number type=number value=12><input id=file type=file value=ignored>",
        );
        let mut realm = PageRealm::new(&mut document, None, None, None).unwrap();
        let mut runtime = realm.bind();
        let result = runtime.eval(r#"
            const verify = (condition, message) => { if (!condition) throw new Error(message); };
            const text = document.getElementById('text');
            let events = 0;
            text.addEventListener('input', () => events++);
            verify(text instanceof HTMLInputElement && text.value === 'default', 'input value interface');
            text.value = 42;
            verify(text.value === '42' && text.getAttribute('value') === 'default', 'dirty native value');
            text.setAttribute('value', 'new default');
            verify(text.value === '42' && events === 0, 'default update and event behavior');
            text.value = null;
            verify(text.value === '', 'null conversion');
            const detached = document.createElement('input');
            detached.value = 'detached';
            document.body.append(detached);
            verify(detached.value === 'detached' && detached.getAttribute('value') === null, 'detached input');
            const check = document.getElementById('check');
            verify(check.value === 'on', 'default-on value');
            check.value = 'selected';
            verify(check.getAttribute('value') === 'selected', 'default-on attribute');
            const number = document.getElementById('number');
            number.value = 'invalid';
            verify(number.value === '' && number.getAttribute('value') === '12', 'number sanitization');
            number.value = '01.20e+2';
            verify(number.value === '01.20e+2', 'valid number spelling');
            const file = document.getElementById('file');
            let error;
            try { file.value = 'name'; } catch (exception) { error = exception.name; }
            verify(file.value === '' && error === 'InvalidStateError', 'unselected file input');
            file.value = '';
            const read = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').get;
            try { read.call(document.body); } catch (exception) { error = exception.name; }
            verify(error === 'TypeError', 'input value receiver');
            true;
        "#).unwrap();
        assert!(matches!(result, Value::Bool(true)));
    }

    #[test]
    fn replay_context_link_rel_and_href_reflect_native_attributes() {
        let mut document = crate::html::parse_html("<base href='/assets/'><link id=authored rel=icon href=site.ico>");
        let mut realm = PageRealm::new(&mut document, None, None, None).unwrap();
        let mut runtime = realm.bind();
        runtime.state.window.set_url(Some("https://example.test/page.html".into()));
        let result = runtime.eval(r#"
            const verify = (condition, message) => { if (!condition) throw new Error(message); };
            const authored = document.getElementById('authored');
            verify(authored instanceof HTMLLinkElement && authored.rel === 'icon', 'authored link');
            verify(authored.href === 'https://example.test/assets/site.ico', 'relative link uses the base');
            const link = document.createElement('link');
            verify(link.href === '' && link.rel === '', 'missing attributes');
            link.rel = 'stylesheet';
            link.href = 'data:text/css,body%7Bcolor:red%7D';
            verify(link.getAttribute('href') === link.href, 'data URL is reflected');
            verify(link.getAttribute('rel') === 'stylesheet', 'rel setter updates the attribute');
            link.setAttribute('href', 'style.css');
            verify(link.href === 'https://example.test/assets/style.css', 'attribute updates the property');
            document.head.appendChild(link);
            verify(link.cloneNode(false).rel === 'stylesheet', 'clone preserves attributes');
            const href = Object.getOwnPropertyDescriptor(HTMLLinkElement.prototype, 'href');
            let rejected = false;
            try { href.set.call(document.body, 'wrong'); } catch (error) { rejected = error instanceof TypeError; }
            verify(rejected, 'href rejects a different element type');
            true;
        "#).unwrap();
        assert!(matches!(result, Value::Bool(true)));
    }

    #[test]
    fn replay_context_input_indeterminate_updates_live_native_state() {
        let mut document = crate::html::parse_html("<input id=check type=checkbox checked>");
        let mut realm = PageRealm::new(&mut document, None, None, None).unwrap();
        let mut runtime = realm.bind();
        let result = runtime.eval(r#"
            const verify = (condition, message) => { if (!condition) throw new Error(message); };
            const check = document.getElementById('check');
            verify(check.indeterminate === false && check.matches(':checked'), 'default state');
            check.indeterminate = 'false';
            verify(check.indeterminate && check.matches(':indeterminate'), 'native state and boolean conversion');
            verify(check.matches(':checked') && !check.hasAttribute('indeterminate'), 'independent live state');
            verify(check.cloneNode(false).indeterminate, 'cloning preserves the state');
            check.indeterminate = 0;
            verify(!check.indeterminate && !check.matches(':indeterminate'), 'state clears');
            const text = document.createElement('input');
            text.indeterminate = true;
            document.body.append(text);
            verify(text.indeterminate && !text.matches(':indeterminate'), 'flag only affects checkbox selectors');
            const detached = document.createElement('input');
            verify(detached.type === 'text', 'missing input type defaults to text');
            detached.type = 'invalid type';
            verify(detached.type === 'text' && detached.getAttribute('type') === 'invalid type', 'invalid input type defaults to text');
            detached.type = 'CHECKBOX';
            verify(detached.type === 'checkbox' && detached.getAttribute('type') === 'CHECKBOX', 'input type reflects the content attribute');
            detached.indeterminate = true;
            verify(detached.indeterminate, 'detached input');
            document.body.append(detached);
            verify(detached.indeterminate && detached.matches(':indeterminate'), 'attachment preserves state');
            const state = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'indeterminate');
            let errors = 0;
            try { state.get.call(document.body); } catch (error) { if (error instanceof TypeError) errors++; }
            try { state.set.call(document.body, true); } catch (error) { if (error instanceof TypeError) errors++; }
            verify(errors === 2, 'getter and setter receiver checks');
            true;
        "#).unwrap();
        assert!(matches!(result, Value::Bool(true)));
    }

    #[test]
    fn replay_context_insert_adjacent_html_preserves_order_and_svg_namespaces() {
        let mut document = crate::html::parse_html(
            r#"<!doctype html><main id="main"><div id="target"><span id="existing"></span></div></main>"#,
        );
        let mut realm = PageRealm::new(&mut document, None, None, None).unwrap();
        let mut runtime = realm.bind();
        let result = runtime.eval(r#"
            const verify = (condition, message) => { if (!condition) throw new Error(message); };
            const target = document.getElementById('target');
            const existing = document.getElementById('existing');
            const parent = document.getElementById('main');
            verify(target.insertAdjacentHTML('beforebegin', '<i id="first"></i><i id="second"></i>') === undefined,
                'undefined return');
            target.insertAdjacentHTML('AFTERBEGIN', 'leading<b id="firstChild"></b>');
            target.insertAdjacentHTML('beforeend', '<svg id="inserted"><rect id="shape" /></svg>');
            target.insertAdjacentHTML('afterend', '<i id="last"></i>');
            verify(Array.from(parent.children, child => child.id).join(',') === 'first,second,target,last',
                'outside insertion order');
            verify(target.firstChild.data === 'leading' && target.children[1] === existing &&
                document.getElementById('existing') === existing, 'existing nodes and text identity');
            const shape = document.getElementById('shape');
            verify(shape.namespaceURI === 'http://www.w3.org/2000/svg' &&
                shape.parentElement === document.getElementById('inserted'), 'inline SVG namespace');
            const errorName = run => { try { run(); } catch (error) { return error.name; } };
            verify(errorName(() => target.insertAdjacentHTML('invalid', 'invalid')) === 'SyntaxError',
                'unknown insertion location');
            verify(errorName(() => document.documentElement.insertAdjacentHTML('afterend', 'invalid')) ===
                'NoModificationAllowedError', 'no insertion outside the document element');
            verify(errorName(() => document.createElement('span').insertAdjacentHTML('beforebegin', 'invalid')) ===
                'NoModificationAllowedError', 'no insertion outside a detached element');
            true;
        "#).unwrap();
        assert!(matches!(result, Value::Bool(true)));
    }

    #[test]
    fn replay_context_reflects_svg_transform_list_items_and_clears_the_authored_attribute() {
        let mut document = crate::html::parse_html(r##"<!doctype html><svg>
            <pattern id="peer" patternTransform="scale(2)"/>
            <pattern id="pattern" href="#peer" patternTransform="scale(1)"/>
            <linearGradient id="gradient" gradientTransform="translate(3 4)"/>
            <rect id="shape" style="transform: translate(20px, 20px)"/>
        </svg><div id="html"></div>"##);
        let mut realm = PageRealm::new(&mut document, None, None, None).unwrap();
        let mut runtime = realm.bind();
        let result = runtime.eval(r#"
            const verify = (condition, message) => { if (!condition) throw new Error(message); };
            const shape = document.getElementById('shape');
            const reflected = shape.transform;
            const base = reflected.baseVal;
            const animated = reflected.animVal;
            verify(shape instanceof SVGGraphicsElement && reflected instanceof SVGAnimatedTransformList,
                'graphics transform interface');
            verify(shape.transform === reflected && base === reflected.baseVal && animated === reflected.animVal,
                'same reflected wrappers');
            verify(base !== animated && base.length === 0 && !shape.hasAttribute('transform'), 'CSS-only transform');
            verify(document.getElementById('html').transform === undefined, 'SVG-only exposure');

            shape.setAttribute('transform', 'translate(4 -5), scale(2)');
            const first = base.getItem(0), second = base.getItem(1), firstMatrix = first.matrix;
            verify(base.length === 2 && base.numberOfItems === 2 && first instanceof SVGTransform,
                'nonempty authored list');
            verify(first.type === 2 && firstMatrix.e === 4 && firstMatrix.f === -5 && second.matrix.a === 2,
                'ordered SVG transform components');
            verify(animated.length === 2 && animated.getItem(0) !== first, 'separate read-only peer');
            let readOnly = false;
            try { animated.clear(); } catch (error) { readOnly = error.name === 'NoModificationAllowedError'; }
            verify(readOnly && base.length === 2, 'read-only peer cannot clear');

            shape.setAttribute('transform', 'translate(7) scale(3)');
            verify(base.getItem(0) === first && base.getItem(1) === second && first.matrix === firstMatrix,
                'ordinal and matrix identity survive authored updates');
            verify(firstMatrix.e === 7 && second.matrix.a === 3, 'held item exposes updated transform');
            verify(base.removeItem(0) === first && base.getItem(0) === second &&
                shape.getAttribute('transform') === 'scale(3)' && firstMatrix.e === 7,
                'removal writes back and preserves survivor and detached item');
            shape.setAttribute('transform', 'scale(2) invalid(1)');
            verify(base.length === 0, 'invalid suffix invalidates entire attribute');
            shape.setAttribute('transform', 'scale(4)');
            verify(base.getItem(0) !== second && second.matrix.a === 3, 'removed ordinal stays detached');

            const pattern = document.getElementById('pattern');
            const original = pattern.patternTransform.baseVal;
            verify(pattern instanceof SVGPatternElement && original.getItem(0).matrix.a === 1, 'pattern attribute');
            pattern.setAttribute('patternTransform', '');
            verify(original.length === 0 && pattern.hasAttribute('patternTransform') &&
                pattern.getAttribute('patternTransform') === '', 'explicitly empty attribute remains present');
            pattern.setAttribute('patternTransform', 'scale(1)');
            original.clear();
            verify(original.length === 0 && !pattern.hasAttribute('patternTransform') &&
                pattern.getAttribute('patternTransform') === null &&
                document.getElementById('peer').patternTransform.baseVal.getItem(0).matrix.a === 2,
                'clearing removes only the local pattern attribute');
            const gradient = document.getElementById('gradient');
            verify(gradient instanceof SVGGradientElement &&
                gradient.gradientTransform.baseVal.getItem(0).matrix.f === 4, 'gradient attribute');
            true;
        "#).unwrap();
        assert!(matches!(result, Value::Bool(true)));
    }

    #[test]
    fn replay_context_css_animation_ready_preserves_promise_and_wrapper_identity() {
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp(
            r#"<!doctype html><style>
                @keyframes sampled { from { opacity: 0.25 } to { opacity: 0.75 } }
                #target { animation: sampled 10s linear both }
            </style><div id=target></div>"#, 100.0, 100.0);
        let mut realm = PageRealm::new(&mut document, Some(&mut renderer), None, None).unwrap();
        let mut runtime = realm.bind();
        let synchronous = runtime.eval(r#"
            const sampled = document.getAnimations()[0];
            const ready = sampled.ready;
            const trace = [];
            ready.then(animation => trace.push(animation));
            sampled instanceof CSSAnimation && sampled === document.getElementById("target").getAnimations()[0] &&
                ready === sampled.ready && trace.length === 0;
        "#).unwrap();
        assert!(matches!(synchronous, Value::Bool(true)));
        runtime.checkpoint().unwrap();
        let settled = runtime.eval("trace.length === 1 && trace[0] === sampled && sampled.ready === ready").unwrap();
        assert!(matches!(settled, Value::Bool(true)));
    }

    #[test]
    fn replay_context_retargets_a_script_effect_and_keeps_authored_ownership() {
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp(r#"<!doctype html><style>
            div { width: 10px; height: 10px; }
            #source { animation: authored 60s linear both; }
            @keyframes authored { from, to { opacity: .5; } }
            </style><div id="source"></div><div id="destination"></div>"#, 100.0, 100.0);
        let mut realm = PageRealm::new(&mut document, Some(&mut renderer), None, None).unwrap();
        let mut runtime = realm.bind();
        runtime.eval(r#"
            const source = document.getElementById("source");
            const destination = document.getElementById("destination");
            const authored = source.getAnimations()[0];
            const sibling = source.animate({height: ["30px", "30px"]}, 8000);
            const motion = source.animate({width: ["40px", "60px"]}, {duration: 8000, easing: "linear"});
            motion.pause();
            motion.currentTime = 4000;
            const effect = motion.effect;
            const ready = motion.ready;
            const finished = motion.finished;
        "#).unwrap();
        runtime.sample_animations();
        let prior = runtime.eval(r#"
            getComputedStyle(source).width === "50px" &&
                getComputedStyle(destination).width === "10px";
        "#).unwrap();
        assert!(matches!(prior, Value::Bool(true)));

        let after = runtime.eval(r#"
            let authoredMoveRejected = false;
            try { authored.effect.target = destination; }
            catch (error) { authoredMoveRejected = error.name === "NotSupportedError"; }
            effect.target = destination;
            effect.target = destination;
            const oldList = source.getAnimations();
            const newList = destination.getAnimations();
            authoredMoveRejected && authored.effect.target === source &&
                effect === motion.effect && effect.target === destination &&
                motion.currentTime === 4000 && motion.playState === "paused" &&
                motion.ready === ready && motion.finished === finished &&
                oldList.length === 2 && oldList.includes(authored) && oldList.includes(sibling) &&
                newList.length === 1 && newList[0] === motion &&
                getComputedStyle(source).width === "10px" &&
                getComputedStyle(source).height === "30px" &&
                getComputedStyle(destination).width === "50px";
        "#).unwrap();
        assert!(matches!(after, Value::Bool(true)));

        let return_to_source = runtime.eval(r#"
            effect.target = source;
            source.getAnimations().includes(motion) && destination.getAnimations().length === 0 &&
                motion.effect === effect && motion.currentTime === 4000 &&
                getComputedStyle(source).width === "50px" &&
                getComputedStyle(destination).width === "10px";
        "#).unwrap();
        assert!(matches!(return_to_source, Value::Bool(true)));
    }

    #[test]
    fn replay_context_duration_update_preserves_the_clock_and_other_css_timing() {
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp(r#"<!doctype html><style>
            div { width:10px; height:10px }
            #target, #peer { animation: grow 10s linear -5s }
            @keyframes grow { from { width:0px } to { width:100px } }
            </style><div id="target"></div><div id="peer"></div>"#, 100.0, 100.0);
        let script = PageScript::classic(0, r#"
            const target = document.getElementById('target');
            const peer = document.getElementById('peer');
            const first = target.getAnimations()[0];
            const other = peer.getAnimations()[0];
            const effect = first.effect;
            const ready = first.ready;
            const finished = first.finished;
            let finishedWith;
            finished.then(value => { finishedWith = value; });
            const time = first.currentTime;
            effect.updateTiming({duration: 4999});
            if (first.currentTime !== time || first.ready !== ready || first.effect !== effect ||
                first.playState !== 'finished' || other.playState !== 'running') {
                throw new Error('duration update changed the clock, identity or sibling');
            }
            effect.updateTiming({duration: 10000});
            if (first.playState !== 'running' || first.finished !== finished) {
                throw new Error('an unfulfilled promise was replaced');
            }
            effect.updateTiming({duration: 4999});
            requestAnimationFrame(() => {
                if (getComputedStyle(target).width !== '10px' || finishedWith !== first) {
                    throw new Error('shortened animation did not finish and reveal base style');
                }
                effect.updateTiming({duration: 10000});
                if (first.playState !== 'running' || first.finished === finished) {
                    throw new Error('lengthened animation did not reenter its active phase');
                }
                effect.updateTiming({duration: 4999});
                target.style.animationDuration = '20s';
                target.style.animationDelay = '-2s';
                target.style.animationFillMode = 'both';
                requestAnimationFrame(() => {
                    const width = parseFloat(getComputedStyle(target).width);
                    if (first.playState !== 'running' || !(width > 39 && width < 43)) {
                        throw new Error('style replaced the duration or failed to apply the new delay');
                    }
                    target.style.animationDelay = '-6s';
                    requestAnimationFrame(() => {
                        if (first.playState !== 'finished' || getComputedStyle(target).width !== '100px' ||
                            other.playState !== 'running') {
                            throw new Error('style failed to apply the new fill mode');
                        }
                        target.setAttribute('data-proof', 'duration-preserved');
                    });
                });
            });
        "#);
        let info = run_context_scripts(&mut document, &mut renderer, vec![(script, None)],
            Path::new("."), Path::new("."), None, false).unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        let target = document.get_element_by_id("target").unwrap();
        assert_eq!(document.get_attribute(target, "data-proof").as_deref(), Some("duration-preserved"));
    }

    #[test]
    fn replay_context_replaces_and_removes_associated_effects_without_restarting() {
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp(r#"<!doctype html><style>
            #target { width:10px; height:10px; animation: authored 10s linear both, tall 15s linear both }
            @keyframes authored { from { width:10px } to { width:30px } }
            @keyframes tall { from, to { height:30px } }
            </style><div id="target"></div>"#, 100.0, 100.0);
        let script = PageScript::classic(0, r#"
            const target = document.getElementById('target');
            const [motion, sibling] = target.getAnimations();
            const original = motion.effect;
            const ready = motion.ready;
            motion.pause();
            motion.currentTime = 2000;
            const replacement = new KeyframeEffect(target, [{width:'40px'}, {width:'80px'}],
                {duration:8000, fill:'both', easing:'steps(2, jump-end)'});
            const finished = motion.finished;
            let settled;
            finished.then(animation => { settled = animation; });
            if (target.getAnimations().length !== 2 || motion.effect !== original ||
                !(original instanceof KeyframeEffect) || replacement.getTiming().duration !== 8000) {
                throw new Error('constructing an effect changed an animation');
            }
            motion.effect = replacement;
            if (motion.effect !== replacement || motion.currentTime !== 2000 ||
                motion.ready !== ready || motion.finished !== finished ||
                original.getKeyframes()[0].width !== '10px') {
                throw new Error('replacement lost effect or animation identity');
            }
            target.style.animationDuration = '1s, 15s';
            target.style.animationTimingFunction = 'linear';
            requestAnimationFrame(() => {
                const style = getComputedStyle(target);
                if (style.width !== '40px' || style.height !== '30px' ||
                    replacement.getTiming().duration !== 8000 || replacement.getTiming().easing !== 'steps(2, jump-end)') {
                    throw new Error('the replaced effect did not retain its own keyframes and timing');
                }
                motion.play();
                motion.effect = null;
                if (motion.effect !== null || motion.playState !== 'finished' ||
                    target.getAnimations().includes(motion)) {
                    throw new Error('a removed effect still contributes');
                }
                target.style.color = 'green';
                requestAnimationFrame(() => {
                    if (getComputedStyle(target).width !== '10px' || motion.effect !== null || settled !== motion) {
                        throw new Error('absent effect was revived or failed to settle');
                    }
                    motion.effect = replacement;
                    if (motion.effect !== replacement || motion.finished === finished) {
                        throw new Error('reassociation reused a settled promise');
                    }
                    sibling.effect = replacement;
                    if (motion.effect !== null || sibling.effect !== replacement ||
                        getComputedStyle(target).height !== '10px') {
                        throw new Error('the same effect stayed associated with two animations');
                    }
                    target.setAttribute('data-proof', 'associated-effect');
                });
            });
        "#);
        let info = run_context_scripts(&mut document, &mut renderer, vec![(script, None)],
            Path::new("."), Path::new("."), None, false).unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        let target = document.get_element_by_id("target").unwrap();
        assert_eq!(document.get_attribute(target, "data-proof").as_deref(), Some("associated-effect"));
    }

    #[test]
    fn replay_context_driver_keys_dispatch_before_native_focus_and_text_defaults() {
        let html = r#"<html class=reftest-wait><body><input id=first><input id=second>
            <script src="/resources/testdriver.js"></script></body></html>"#;
        let script = PageScript::classic(0, r#"
            const first = document.getElementById('first');
            const second = document.getElementById('second');
            first.focus();
            const events = [];
            for (const type of ['keydown', 'keyup']) {
                document.addEventListener(type, event => {
                    if (!(event instanceof KeyboardEvent) || !event.isTrusted) throw new Error('wrong event');
                    events.push(type + ':' + event.key + ':' + event.target.id);
                    if (type === 'keydown' && events.length === 1) event.preventDefault();
                });
            }
            new test_driver.Actions().keyDown('\t').keyUp('\t').keyDown('\t').keyUp('\t')
                .keyDown('X').keyUp('X').send().then(() => {
                if (events.join(',') !== 'keydown:Tab:first,keyup:Tab:first,keydown:Tab:first,' +
                    'keyup:Tab:second,keydown:X:second,keyup:X:second' || second.value !== 'X') {
                    throw new Error('wrong default or event order: ' + events.join(',') + ' / ' + second.value);
                }
                document.documentElement.classList.remove('reftest-wait');
            });
        "#);
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp(html, 100.0, 100.0);
        let info = run_context_scripts(&mut document, &mut renderer, vec![(script, None)],
            Path::new("."), Path::new("."), None, false).unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        let root = document.document_element().unwrap();
        assert!(!document.class_list_contains(root, "reftest-wait"));
    }

    #[test]
    fn replay_context_driver_send_keys_focuses_and_types_using_native_keyboard_events() {
        let html = r#"<html class=reftest-wait><body><input id=first><input id=second value=pre>
            <script src="/resources/testdriver.js"></script></body></html>"#;
        let script = PageScript::classic(0, r#"
            const first = document.getElementById('first');
            const second = document.getElementById('second');
            const typed = [];
            first.focus();
            second.setSelectionRange(0, 1);
            second.addEventListener('keydown', event => {
                if (!event.isTrusted) throw new Error('untrusted keyboard event');
                if (event.key === 'a' || event.key === 'B' || event.key === 'x') {
                    typed.push(event.key + ':' + event.altKey + ':' + event.shiftKey);
                }
                if (event.key === 'a') event.preventDefault();
            });
            (async () => {
                await test_driver.send_keys(second, '\uE00Aa\uE000Bx');
                if (document.activeElement !== second || first.value !== '' || second.value !== 'preBx' ||
                    typed.join(',') !== 'a:true:false,B:false:true,x:false:false') {
                    throw new Error('wrong target, caret or modifiers: ' + second.value + ' / ' + typed.join(','));
                }
                second.setSelectionRange(1, 3);
                await test_driver.send_keys(second, 'q');
                if (second.value !== 'pqBx') throw new Error('selection was reset on an already focused input');
                await Promise.all([test_driver.send_keys(first, 'y'), test_driver.send_keys(second, 'z')]);
                if (first.value !== 'y' || second.value !== 'pqBxz') {
                    throw new Error('overlapping requests dispatched to the wrong input');
                }
                document.documentElement.classList.remove('reftest-wait');
            })();
        "#);
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp(html, 200.0, 150.0);
        let info = run_context_scripts(&mut document, &mut renderer, vec![(script, None)],
            Path::new("."), Path::new("."), None, false).unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        let root = document.document_element().unwrap();
        assert!(!document.class_list_contains(root, "reftest-wait"));
    }

    #[test]
    fn replay_context_highlight_registry_repaints_added_and_moving_ranges() {
        fn colored_pixels(page: &mut PageRealm<'_>) -> (usize, usize) {
            let mut pixels = tiny_skia::Pixmap::new(180, 100).unwrap();
            page.renderer.as_deref_mut().unwrap().render(page.document, &mut pixels, 1.0);
            pixels.pixels().iter().fold((0, 0), |(yellow, red), pixel| {
                let color = pixel.demultiply();
                (
                    yellow + usize::from(color.red() == 255 && color.green() == 255 && color.blue() == 0),
                    red + usize::from(color.red() == 255 && color.green() == 0 && color.blue() == 0),
                )
            })
        }

        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_with_base(
            r#"<!doctype html><style>
                body{margin:0;font:20px/1 monospace;background:white}
                ::highlight(first){background-color:yellow}
                ::highlight(second){background-color:red}
            </style><span id="line">abcdefghi</span>"#,
            "", 180.0, 100.0,
        );
        let mut page = PageRealm::new(&mut document, Some(&mut renderer), None, None).unwrap();
        assert_eq!(colored_pixels(&mut page), (0, 0));
        page.bind().eval(r#"
            const text = document.getElementById("line").firstChild;
            const live = new Range();
            live.setStart(text, 0);
            live.setEnd(text, 3);
            const fixed = new StaticRange({
              startContainer: text, startOffset: 0, endContainer: text, endOffset: 3
            });
            const first = new Highlight(live);
            const second = new Highlight(fixed);
            if (!(live instanceof AbstractRange) || !(fixed instanceof AbstractRange) || first.size !== 1) {
              throw new Error("AbstractRange wrapper identity");
            }
            CSS.highlights.set("first", first).set("second", second);
            first.priority = 1;
            if (CSS.highlights.get("first") !== first || [...CSS.highlights.keys()].join() !== "first,second") {
              throw new Error("HighlightRegistry insertion order or identity");
            }
        "#).unwrap();
        let (original, red) = colored_pixels(&mut page);
        assert!(original > 100 && red == 0, "winning live highlight: {original} yellow, {red} red");

        page.bind().eval("live.setEnd(text, 6);").unwrap();
        let (expanded, red) = colored_pixels(&mut page);
        assert!(expanded > original + 100 && red == 0, "changed live boundary: {expanded} yellow, {red} red");

        page.bind().eval("CSS.highlights.delete('first');").unwrap();
        let (yellow, red) = colored_pixels(&mut page);
        assert!(yellow == 0 && red > 100, "fixed range remains: {yellow} yellow, {red} red");
        page.bind().eval("CSS.highlights.clear();").unwrap();
        assert_eq!(colored_pixels(&mut page), (0, 0));
    }

    #[test]
    fn replay_context_auto_checkpoint_accepts_only_head_inline_classics() {
        let eligible = |html| head_only_inline_classics(&crate::html::tokenizer::tokenize(html));
        assert!(eligible(concat!(
            "<html><meta charset=utf-8><title>Title</title><style>body{color:green}</style>",
            "<script>document.documentElement.className='ready';</script></html>",
        )));
        assert!(eligible("<head><script type=text/javascript>run();</script></head>"));
        for markup in [
            "<script>run();</script><body>",
            "<script>run();</script>future",
            "<div></div><script>run();</script>",
            "<script src=classic.js></script>",
            "<script type=module>run();</script>",
            "<script type=application/json>{}</script>",
            "<script nomodule>run();</script>",
            "<head></head><script>run();</script>",
            "<body onload=run()><script>run();</script>",
            "<script>unterminated()",
            "<title>Metadata only</title>",
        ] {
            assert!(!eligible(markup), "{markup}");
        }
    }

    #[test]
    fn replay_context_streamed_classics_preserve_script_identity_through_microtasks() {
        let mut frame = crate::frame::EngineFrame::new_preparsed_streaming(
            320.0, 200.0, "about:parser-script-realm");
        let (_, early) = frame.feed_html_until_script(concat!(
            "<!doctype html><script id=early>early();</script>",
            "<main id=later>Later</main><script id=late>late();</script>",
        ));
        let epoch = Instant::now();
        let clock = Rc::new(crate::frame::inset_animation_work_tests::Clock::at(epoch));
        let mut realm = Realm::new(&mut frame.doc, None, None, epoch, clock).unwrap();
        realm.bind(&mut frame.doc, None).run_parser_classic(early.unwrap(), r#"
            const script = document.currentScript;
            if (script !== document.getElementById("early") || script.parentNode !== document.head ||
                script.textContent !== "early();" || document.body !== null ||
                document.getElementById("later") !== null || document.readyState !== "loading") {
                throw new Error("early parser script boundary");
            }
            const retained = document.createTextNode("retained");
            document.documentElement.append(retained);
            let microtaskMatched = false;
            Promise.resolve().then(() => {
                microtaskMatched = document.currentScript === script && document.body === null;
            });
            document.addEventListener("DOMContentLoaded", () => {
                if (document.currentScript !== null || document.readyState !== "interactive" ||
                    document.body.previousSibling !== retained) {
                    throw new Error("DOMContentLoaded parser boundary");
                }
                document.body.setAttribute("data-parser-proof", "complete");
            });
        "#).unwrap();
        assert!(realm.tasks.current_script.is_none());

        let (_, late) = frame.feed_html_until_script("");
        realm.bind(&mut frame.doc, None).run_parser_classic(late.unwrap(), r#"
            const late = document.currentScript;
            if (!microtaskMatched || late !== document.getElementById("late") ||
                late.parentNode !== document.body || document.body.previousSibling !== retained ||
                document.getElementById("later").parentNode !== document.body) {
                throw new Error("later parser script boundary");
            }
            late.remove();
            if (document.currentScript !== late) throw new Error("retired script identity");
        "#).unwrap();
        assert!(frame.feed_html_until_script("").1.is_none());
        frame.finish_loading();

        let mut runtime = realm.bind(&mut frame.doc, None);
        runtime.lifecycle("interactive").unwrap();
        runtime.lifecycle("DOMContentLoaded").unwrap();
        assert_eq!(runtime.state.uncaught, 0);
        let body = runtime.document.body().unwrap();
        assert_eq!(runtime.document.get_attribute(body, "data-parser-proof").as_deref(),
            Some("complete"));
        realm.animations.uninstall(&mut frame.doc);
    }

    #[test]
    fn replay_context_parser_write_inserts_at_the_current_classic_script() {
        let first = r#"
            document.write('<b id=first>A</b>', '<i id=second>B</i>');
            if (document.getElementById('first').textContent !== 'A') throw new Error('write was deferred');
        "#;
        let second = r#"
            document.writeln('<em id=third>&amp;</em>');
            if (document.getElementById('third').textContent !== '&') throw new Error('write was not parsed');
        "#;
        let markup = format!("<section id=parent><span id=before></span><script>{first}</script>\
            <span id=between></span><script>{second}</script><span id=after></span></section>");
        let html = crate::script_replay::script_write_anchors(&markup);
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp(&html, 100.0, 100.0);
        let scripts = vec![(PageScript::classic(0, first), None), (PageScript::classic(1, second), None)];
        let info = run_context_scripts(&mut document, &mut renderer, scripts,
            Path::new("."), Path::new("."), None, false).unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        let parent = document.get_element_by_id("parent").unwrap();
        let ordered = document.outer_html(parent);
        let positions = ["before", "first", "second", "between", "third", "after"].map(|id| {
            ordered.find(&format!(r#"id="{id}""#)).unwrap()
        });
        assert!(positions.windows(2).all(|pair| pair[0] < pair[1]), "{ordered}");
        assert!(document.query_selector("[data-wc-script]").is_none());
    }

    #[test]
    fn replay_context_explicit_start_time_uses_the_assigned_document_timeline() {
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp(
            "<!doctype html><div id=target style='width:10px;height:10px'></div>", 100.0, 100.0);
        let script = PageScript::classic(0, r#"
            const element = document.getElementById('target');
            const timeline = new DocumentTimeline({originTime: 200});
            const effect = new KeyframeEffect(element, {width: ['0px', '100px']}, 1000);
            const animation = new Animation(effect, timeline);
            if (animation.timeline !== timeline || animation.effect !== effect ||
                animation.currentTime !== null || animation.startTime !== null ||
                animation.playState !== 'idle' || element.getAnimations().length !== 0) {
                throw new Error('construction did not leave the animation idle');
            }
            animation.play();
            animation.startTime = timeline.currentTime - 250;
            if (Math.abs(animation.startTime + 450) > .01 || Math.abs(animation.currentTime - 250) > .01 ||
                getComputedStyle(element).width !== '25px' || element.getAnimations()[0] !== animation) {
                throw new Error('start time and effect sampling used different clocks');
            }
            requestAnimationFrame(() => {
                if (Math.abs(animation.startTime + 450) > .01 || Math.abs(animation.currentTime - 266) > .01 ||
                    timeline.currentTime !== document.timeline.currentTime - 200) {
                    throw new Error('the document clock did not advance together with playback');
                }
                element.setAttribute('data-proof', 'start-time');
            });
        "#);
        let info = run_context_scripts(&mut document, &mut renderer, vec![(script, None)],
            Path::new("."), Path::new("."), None, false).unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        let element = document.get_element_by_id("target").unwrap();
        assert_eq!(document.get_attribute(element, "data-proof").as_deref(), Some("start-time"));
    }

    #[test]
    fn replay_context_resolves_programmatic_animation_on_its_native_timeline() {
        let mut document = crate::html::parse_html("<body><div id=target></div></body>");
        let mut page_realm = PageRealm::new(&mut document, None, None, None).unwrap();
        let mut runtime = page_realm.bind();
        let result = runtime
            .eval(
                r#"
            const target = document.getElementById('target');
            const motion = target.animate({ opacity: [0, 1] }, { duration: 20 });
            const stopped = target.animate([], 100);
            stopped.pause();
            const endless = target.animate([], Infinity);
            let endlessSettled = false;
            endless.finished.then(() => { endlessSettled = true; });
            const pending = motion.finished;
            let received;
            pending.then(animation => { received = [animation, performance.now()]; });
            motion instanceof Animation && !(motion instanceof CSSAnimation) &&
                target.getAnimations().includes(motion) && motion.finished === pending &&
                received === undefined;
        "#,
            )
            .unwrap();
        assert!(matches!(result, Value::Bool(true)));
        while runtime.next_timer().unwrap() {}
        let result = runtime
            .eval(
                r#"
            received[0] === motion && received[1] === 20 && motion.playState === 'finished' &&
                stopped.playState === 'paused' && motion.finished === pending &&
                endless.playState === 'running' && !endlessSettled;
        "#,
            )
            .unwrap();
        assert!(matches!(result, Value::Bool(true)));
        assert_eq!(runtime.state.uncaught, 0);
    }

    #[test]
    fn popup_broadcast_reports_the_committed_no_name_transition_lifecycle() {
        use crate::script_replay::WindowDoc;

        struct NavigationWindow;

        impl WindowHost for NavigationWindow {
            fn page_url(&self) -> String { "https://same.example/index.html".into() }

            fn last_window_load_same_origin_chain(&self) -> bool { true }

            fn load_window(&mut self, url: &str, width: f32, height: f32) -> Option<WindowDoc> {
                let mut renderer = Renderer::new();
                let doc = renderer.load_html_vp("<!doctype html><style>
                    @view-transition { navigation: auto }
                    html { view-transition-name: none }
                </style>", width, height);
                let script = match reqwest::Url::parse(url).ok()?.query()? {
                    "old" => r#"
                        function check(event) {
                            if (!(event instanceof PageTransitionEvent) || !event.isTrusted || event.persisted ||
                                !event.bubbles || !event.cancelable || event.target !== document ||
                                event.currentTarget !== window) throw new Error('wrong page transition event');
                        }
                        onpageshow = event => { check(event); opener.phases.push('pageshow'); };
                        onload = () => requestAnimationFrame(() => requestAnimationFrame(() => location.replace('?new')));
                        onpageswap = event => {
                            if (!event.viewTransition || !event.isTrusted) throw new Error('no outgoing transition');
                            const activation = event.activation;
                            if (!(activation instanceof NavigationActivation) ||
                                activation.from !== navigation.currentEntry || !activation.from.sameDocument ||
                                activation.from.url !== location.href ||
                                activation.entry.url !== "https://same.example/index.html?new" ||
                                activation.entry.sameDocument || activation.navigationType !== "replace" ||
                                new PageSwapEvent("pageswap").activation !== null ||
                                new PageSwapEvent("pageswap", {activation}).activation !== activation) {
                                throw new Error("wrong outgoing navigation activation");
                            }
                            opener.phases.push('pageswap');
                        };
                        onpagehide = event => { check(event); opener.phases.push('pagehide'); };
                    "#,
                    "new" => r#"
                        const channel = new BroadcastChannel('navigation');
                        const activation = navigation.activation;
                        onpagereveal = event => {
                            if (activation !== navigation.activation || !(activation instanceof NavigationActivation) ||
                                activation.entry !== navigation.currentEntry || !activation.entry.sameDocument ||
                                activation.entry.url !== location.href || activation.from.sameDocument ||
                                activation.from.url !== "https://same.example/index.html?old" ||
                                activation.navigationType !== "replace") {
                                throw new Error("wrong incoming navigation activation");
                            }
                            opener.phases.push('pagereveal');
                            event.viewTransition.finished.then(() => {
                                opener.phases.push('finished');
                                channel.postMessage(opener.phases.join(':'));
                                channel.close();
                            });
                        };
                    "#,
                    _ => return None,
                };
                Some(WindowDoc { doc, renderer, scripts: vec![PageScript::classic(0, script)] })
            }
        }

        let directory = Path::new(".");
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp("<!doctype html><html class=reftest-wait><p id=out></p>", 100.0, 100.0);
        let script = PageScript::classic(0, r#"
            window.phases = [];
            const channel = new BroadcastChannel('navigation');
            let popup;
            onload = () => { popup = open('?old'); };
            channel.onmessage = event => {
                if (!event.isTrusted || event.origin !== 'https://same.example' || event.source !== null) {
                    throw new Error('wrong channel delivery');
                }
                document.getElementById('out').textContent = event.data;
                popup.close();
                channel.close();
                document.documentElement.classList.remove('reftest-wait');
            };
        "#);
        let mut host = NavigationWindow;
        let page_url = host.page_url();
        let info = run_context_scripts_with_windows(&mut document, &mut renderer, vec![(script, None)],
            directory, directory, Some(page_url), false, Some(&mut host)).unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        let out = document.get_element_by_id("out").unwrap();
        assert_eq!(document.text_content(out), "pageshow:pageswap:pagehide:pagereveal:finished");
    }

    #[test]
    fn replay_context_driver_bless_clicks_its_button_before_calling_the_action() {
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp(concat!(
            "<!doctype html><html class=reftest-wait>",
            "<script src='/resources/testdriver.js'></script><p id=out></p>"
        ), 320.0, 220.0);
        let page = PageScript::classic(1, r#"
            (async () => {
                const phases = [];
                document.addEventListener('click', event => {
                    if (event.target.tagName !== 'BUTTON' || !event.isTrusted) throw Error('unexpected click');
                    phases.push(event.target.textContent);
                });
                const returned = await test_driver.bless('open the popup', () => {
                    if (document.querySelector('button')) throw Error('button still present in callback');
                    phases.push('action');
                    return Promise.resolve(17);
                });
                if (returned !== 17) throw Error('action result was lost');
                const failure = new Error('expected rejection');
                try {
                    await test_driver.bless('the independent action', () => { throw failure; }, window);
                    throw Error('action exception did not reject');
                } catch (error) {
                    if (error !== failure || document.querySelector('button')) throw error;
                    phases.push('rejected');
                }
                const shield = document.createElement('div');
                shield.setAttribute('style', 'position:fixed;inset:0;z-index:1');
                document.body.appendChild(shield);
                try {
                    await test_driver.bless('the obscured action', () => { throw Error('unexpected action'); });
                    throw Error('obscured button was clicked');
                } catch (error) {
                    if (error.name !== 'InvalidStateError' || document.querySelector('button')) throw error;
                    phases.push('intercepted');
                }
                shield.remove();
                document.getElementById('out').textContent = phases.join(':');
                document.documentElement.classList.remove('reftest-wait');
            })();
        "#);
        let info = run_context_scripts(&mut document, &mut renderer, vec![(page, None)],
            Path::new("."), Path::new("."), None, false).unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        assert_eq!(document.text_content(document.get_element_by_id("out").unwrap()),
            "Allow open the popup:action:Allow the independent action:rejected:intercepted");
    }

    #[test]
    fn replay_context_popup_module_unblocks_before_its_top_level_await_completes() {
        use crate::script_replay::{WindowDoc, WindowParserSource};

        struct ModulePage(Option<WindowParserSource>);
        impl WindowHost for ModulePage {
            fn page_url(&self) -> String { "https://same.example/module-reveal.html".into() }

            fn load_window(&mut self, url: &str, width: f32, height: f32) -> Option<WindowDoc> {
                let document_url = reqwest::Url::parse(url).ok()?;
                let author = match document_url.query()? {
                    "old" => r#"
                        onload = () => requestAnimationFrame(() =>
                            requestAnimationFrame(() => location.replace('?new')));
                    "#,
                    "new" => r#"
                        window.phases = [];
                        const startedInHead = document.body === null;
                        const blocker = document.createElement('script');
                        blocker.type = 'module';
                        blocker.blocking = 'RENDER';
                        blocker.textContent = "window.phases.push('module');" +
                            "await new Promise(resolve => setTimeout(resolve, 100));" +
                            "window.opener.record(window.phases.join(','));";
                        document.head.append(blocker);
                        addEventListener('pagereveal', event => {
                            phases.push(startedInHead && event.viewTransition ? 'ready' : 'incorrect');
                        });
                    "#,
                    _ => return None,
                };
                let html = format!("<!doctype html><style>@view-transition {{ navigation: auto }}</style>                    <script>{author}</script>");
                let mut renderer = Renderer::new();
                let mut doc = renderer.load_html_with_base(&html, url, width, height);
                doc.navigation_url = Some(url.to_owned());
                self.0 = Some(WindowParserSource {
                    html, base_url: url.to_owned(), document_url, directory: PathBuf::from("."),
                });
                Some(WindowDoc { doc, renderer, scripts: vec![PageScript::classic(0, author)] })
            }

            fn last_window_load_same_origin_chain(&self) -> bool { true }
            fn take_window_parser_source(&mut self) -> Option<WindowParserSource> { self.0.take() }
        }

        let mut windows = ModulePage(None);
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp(
            "<!doctype html><html class=reftest-wait><p id=out></p>", 180.0, 90.0);
        let source = PageScript::classic(0, r#"
            let popup;
            window.record = result => {
                document.getElementById('out').textContent = result;
                popup.close();
                document.documentElement.classList.remove('reftest-wait');
            };
            popup = window.open('?old');
        "#);
        let info = run_context_scripts_with_windows(&mut document, &mut renderer, vec![(source, None)],
            Path::new("."), Path::new("."), Some(windows.page_url()), false, Some(&mut windows))
            .unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        assert_eq!(document.text_content(document.get_element_by_id("out").unwrap()), "module,ready");
    }

    #[test]
    fn replay_context_hosted_head_script_observes_the_current_parser_document() {
        use crate::script_replay::{WindowDoc, WindowParserSource};

        struct HostedSource(Option<WindowParserSource>);
        impl WindowHost for HostedSource {
            fn page_url(&self) -> String { "https://same.example/popup-parser.html".into() }

            fn load_window(&mut self, url: &str, width: f32, height: f32) -> Option<WindowDoc> {
                let author = r#"
                    const parserScript = document.currentScript;
                    const validHead = document.body === null && parserScript.parentNode === document.head;
                    document.documentElement.setAttribute('data-from-head', location.search);
                    onload = () => opener.record(
                        validHead && document.body !== null &&
                        document.currentScript === null &&
                        document.documentElement.getAttribute('data-from-head') === '?child'
                    );
                "#;
                let html = format!("<!doctype html><title>Hosted head</title><script>{author}</script>");
                let document_url = reqwest::Url::parse(url).ok()?;
                let mut renderer = Renderer::new();
                let mut doc = renderer.load_html_with_base(&html, url, width, height);
                doc.navigation_url = Some(url.to_owned());
                self.0 = Some(WindowParserSource {
                    html, base_url: url.to_owned(), document_url, directory: PathBuf::from("."),
                });
                Some(WindowDoc { doc, renderer, scripts: vec![PageScript::classic(0, author)] })
            }

            fn take_window_parser_source(&mut self) -> Option<WindowParserSource> { self.0.take() }
        }

        let mut windows = HostedSource(None);
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp(
            "<!doctype html><html class=reftest-wait><p id=out></p>", 180.0, 90.0);
        let source = PageScript::classic(0, r#"
            let popup;
            window.record = success => {
                document.getElementById('out').textContent = success ? 'hosted head' : 'incorrect parser phase';
                popup.close();
                document.documentElement.classList.remove('reftest-wait');
            };
            popup = window.open('?child');
        "#);
        let info = run_context_scripts_with_windows(&mut document, &mut renderer, vec![(source, None)],
            Path::new("."), Path::new("."), Some(windows.page_url()), false, Some(&mut windows))
            .unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        assert_eq!(document.text_content(document.get_element_by_id("out").unwrap()), "hosted head");
    }

    #[test]
    fn replay_context_reveals_the_initial_hosted_page_once() {
        struct InitialWindow;
        impl WindowHost for InitialWindow {
            fn page_url(&self) -> String { "about:blank".into() }
            fn load_window(&mut self, _: &str, _: f32, _: f32) -> Option<crate::script_replay::WindowDoc> {
                None
            }
        }
        let directory = Path::new(".");
        for hosted in [true, false] {
            let mut renderer = Renderer::new();
            let mut document = renderer.load_html_vp("<!doctype html><p id=out></p>", 100.0, 100.0);
            let mut window = InitialWindow;
            let window_host = hosted.then_some(&mut window as &mut dyn WindowHost);
            let script = PageScript::classic(0, r#"
                let reveals = 0;
                addEventListener('pagereveal', event => {
                    if (!(event instanceof PageRevealEvent) || !event.isTrusted ||
                        event.target !== window || event.viewTransition !== null) {
                        throw new Error('incorrect initial page reveal');
                    }
                    ++reveals;
                });
                requestAnimationFrame(() => {
                    const firstFrame = reveals;
                    requestAnimationFrame(() => {
                        out.textContent = firstFrame + ':' + reveals;
                    });
                });
            "#);
            let info = run_context_scripts_with_windows(&mut document, &mut renderer, vec![(script, None)],
                directory, directory, None, false, window_host).unwrap().unwrap();
            assert_eq!(info.uncaught, 0);
            let out = document.get_element_by_id("out").unwrap();
            assert_eq!(document.text_content(out), if hosted { "1:1" } else { "0:0" });
        }
    }

    #[test]
    fn replay_context_delivers_trusted_touch_contacts_and_their_fixed_target() {
        let html = r#"<!doctype html><html class=reftest-wait><style>
            body {margin:0} div {position:absolute; top:0; width:80px; height:45px}
            #owner {left:0} #peer {left:100px}
            </style><script src="/resources/testdriver.js"></script><body>
            <div id=owner></div><div id=peer></div><p id=out></p>"#;
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp(html, 220.0, 110.0);
        let script = PageScript::classic(0, r#"
            const owner = document.getElementById('owner');
            const peer = document.getElementById('peer');
            const out = document.getElementById('out');
            const contacts = [];
            let mouseEvents = 0;
            document.addEventListener('mousedown', () => { mouseEvents++; });
            for (const kind of ['touchstart','touchmove','touchend','touchcancel']) {
                document.addEventListener(kind, event => { contacts.push(event); });
            }
            const source = {sourceName: 'touch1'};
            new test_driver.Actions().setContext(window).addPointer('touch1','touch')
                .pointerMove(12,10,source).pointerDown(source).pause(40)
                .pointerMove(112,12,source).pause(40).pointerUp(source).send().then(() => {
                    const [down, move, up] = contacts;
                    if (contacts.length !== 3 || down.type !== 'touchstart' ||
                        move.type !== 'touchmove' || up.type !== 'touchend' || mouseEvents !== 0) {
                        throw new Error('unexpected input types: ' + contacts.map(event => event.type));
                    }
                    const identifier = down.changedTouches.item(0).identifier;
                    if (contacts.some(event => !(event instanceof TouchEvent) || !event.isTrusted ||
                        event.target !== owner || event.changedTouches.length !== 1 ||
                        !(event.changedTouches[0] instanceof Touch) ||
                        event.changedTouches[0].target !== owner ||
                        event.changedTouches[0].identifier !== identifier)) {
                        throw new Error('touch event identity or target changed');
                    }
                    if (down.changedTouches[0].clientX !== 12 || move.changedTouches[0].clientX !== 112 ||
                        document.elementFromPoint(112,12) !== peer || down.touches.length !== 1 ||
                        move.targetTouches.item(0) !== move.changedTouches[0] ||
                        up.touches.length !== 0 || up.targetTouches.length !== 0 ||
                        up.targetTouches.item(0) !== null) {
                        throw new Error('touch or physical hit coordinates or lists changed');
                    }
                    out.textContent = 'trusted start, move and end retain native owner';
                }).catch(error => { out.textContent = error.message; })
                .finally(() => document.documentElement.classList.remove('reftest-wait'));
        "#);
        let info = run_context_scripts(&mut document, &mut renderer, vec![(script, None)],
            Path::new("."), Path::new("."), None, false).unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        let out = document.get_element_by_id("out").unwrap();
        assert_eq!(document.text_content(out), "trusted start, move and end retain native owner");
    }

    #[test]
    fn replay_context_reflects_script_blocking_as_a_live_native_token_list() {
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_with_base(
            "<!doctype html><p id=out></p>", "https://same.example/path/document.html", 180.0, 90.0);
        let script = PageScript::classic(0, r#"
            const script = document.createElement('script');
            const list = script.blocking;
            script.type = 'module';
            script.src = 'mod.js?mode=first#part';
            script.blocking = '  render   render  custom ';
            if (!(script instanceof HTMLScriptElement) || script.type !== 'module' ||
                script.getAttribute('type') !== 'module' || script.getAttribute('src') !== 'mod.js?mode=first#part' ||
                script.src !== 'https://same.example/path/mod.js?mode=first#part' ||
                script.blocking !== list || list.value !== '  render   render  custom ' ||
                list.length !== 2 || list.item(0) !== 'render' || list.item(2) !== null ||
                !list.supports('RENDER') || list.supports('custom') || !list.contains('custom')) {
                throw new Error('script/DOMTokenList reflection');
            }
            try {
                list.add('first', 'bad token');
                throw new Error('invalid token was accepted');
            } catch (error) {
                if (error.name !== 'InvalidCharacterError' || list.contains('first')) throw error;
            }
            script.setAttribute('blocking', 'render custom');
            if (!list.toggle('third', true) || !list.replace('custom', 'new') ||
                [...list].join(',') !== 'render,new,third') throw new Error('native token mutations');
            list.remove('render', 'new');
            if (script.getAttribute('blocking') !== 'third') throw new Error('mutation was not reflected');
            document.getElementById('out').textContent = 'live script render token';
        "#);
        let info = run_context_scripts(&mut document, &mut renderer, vec![(script, None)],
            Path::new("."), Path::new("."), None, false).unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        assert_eq!(document.text_content(document.get_element_by_id("out").unwrap()),
            "live script render token");
    }

    #[test]
    fn replay_context_delivers_visibility_before_skipping_a_held_transition() {
        let html = "<!doctype html><html class=reftest-wait><script src='/resources/testdriver.js'></script><p id=out></p>";
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp(html, 180.0, 120.0);
        let script = PageScript::classic(0, r#"
            const out = document.getElementById('out');
            const order = [];
            const isVisible = document.visibilityState === 'visible' && document.hidden === false;
            window.addEventListener('visibilitychange', event => {
                if (event.target !== document || event.currentTarget !== window ||
                    !event.isTrusted || !event.bubbles || event.cancelable) {
                    throw new Error('invalid native visibility event');
                }
                order.push(document.visibilityState);
                if (document.hidden) Promise.resolve().then(() => {
                    order.push(document.activeViewTransition === transition ? 'listener job' : 'early skip');
                });
            });
            let rect;
            const transition = document.startViewTransition(async () => {
                rect = await test_driver.minimize_window(window);
                order.push('minimized');
            });
            transition.ready.then(
                () => order.push('unexpected ready'),
                error => order.push(error.name)
            );
            transition.finished.then(async () => {
                if (!isVisible || !document.hidden || document.activeViewTransition !== null ||
                    rect.width !== 180 || rect.height !== 120 ||
                    order.join(',') !== 'hidden,listener job,InvalidStateError,minimized') {
                    throw new Error('unexpected visibility sequence: ' + order.join(','));
                }
                const second = document.startViewTransition(() => order.push('hidden update'));
                try {
                    await second.ready;
                    throw new Error('hidden transition unexpectedly became ready');
                } catch (error) {
                    if (error.name !== 'InvalidStateError') throw error;
                }
                await second.finished;
                await test_driver.set_window_rect(rect);
                if (document.hidden || order.join(',') !==
                    'hidden,listener job,InvalidStateError,minimized,hidden update,visible') {
                    throw new Error('unexpected restore sequence: ' + order.join(','));
                }
                out.textContent = 'native visibility before transitions';
            }).catch(error => { out.textContent = error.message; })
                .finally(() => document.documentElement.classList.remove('reftest-wait'));
        "#);
        let info = run_context_scripts(&mut document, &mut renderer, vec![(script, None)],
            Path::new("."), Path::new("."), None, false).unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        assert!(!document.document_hidden());
        assert!(document.active_view_transition().is_none());
        assert_eq!(document.text_content(document.get_element_by_id("out").unwrap()),
            "native visibility before transitions");
    }

    #[test]
    fn replay_context_reports_the_native_mouse_identity_on_trusted_pointer_events() {
        let html = r#"<!doctype html><html class=reftest-wait><style>
            body { margin: 0 } #target { width: 80px; height: 50px }
            </style><script src="/resources/testdriver.js"></script><div id=target></div><p id=out></p>"#;
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp(html, 180.0, 120.0);
        let script = PageScript::classic(0, r#"
            const target = document.getElementById('target');
            const out = document.getElementById('out');
            const pointers = [];
            let mouseDown;
            let synthetic;
            target.addEventListener('pointerdown', event => { synthetic = event; }, { once: true });
            target.dispatchEvent(new Event('pointerdown'));
            if (!synthetic || synthetic.isTrusted ||
                'pointerId' in synthetic || 'pointerType' in synthetic) {
                throw new Error('synthetic event acquired native pointer identity');
            }
            for (const type of ['pointerdown', 'pointermove', 'pointerup']) {
                target.addEventListener(type, event => { pointers.push(event); });
            }
            target.addEventListener('mousedown', event => { mouseDown = event; });
            new test_driver.Actions().pointerMove(8, 11).pointerDown()
                .pointerMove(24, 16).pointerUp().send().then(() => {
                    const [move, down, drag, up] = pointers;
                    if (pointers.length !== 4 || pointers.some(event => !event.isTrusted ||
                        event.target !== target || event.pointerType !== 'mouse' || event.pointerId !== down.pointerId) ||
                        !Number.isInteger(down.pointerId) || down.pointerId <= 0 ||
                        move.buttons !== 0 || down.buttons !== 1 || drag.buttons !== 1 || up.buttons !== 0 ||
                        drag.clientX !== 24 || drag.clientY !== 16 ||
                        !mouseDown || 'pointerId' in mouseDown || 'pointerType' in mouseDown) {
                        throw new Error('incorrect native mouse pointer identity or compatibility event');
                    }
                    out.textContent = 'trusted native mouse identity';
                }).catch(error => { out.textContent = error.message; })
                .finally(() => document.documentElement.classList.remove('reftest-wait'));
        "#);
        let info = run_context_scripts(&mut document, &mut renderer, vec![(script, None)],
            Path::new("."), Path::new("."), None, false).unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        let out = document.get_element_by_id("out").unwrap();
        assert_eq!(document.text_content(out), "trusted native mouse identity");
    }

    #[test]
    fn replay_context_samples_motion_after_capture_notification_callbacks() {
        for remove in [true, false] {
            let html = format!(r#"<!doctype html><html class=reftest-wait><style>
                body {{ margin: 0 }} div {{ position: absolute; top: 0; width: 80px; height: 50px }}
                #owner {{ left: 0 }} #peer,#cover {{ left: 100px }}
                </style><script src="/resources/testdriver.js"></script><body data-remove={remove}>
                <div id=owner></div><div id=peer></div><div id=cover></div><p id=out></p>"#);
            let mut renderer = Renderer::new();
            let mut document = renderer.load_html_vp(&html, 220.0, 110.0);
            let script = PageScript::classic(0, r#"
                const owner = document.getElementById('owner');
                const peer = document.getElementById('peer');
                const cover = document.getElementById('cover');
                const out = document.getElementById('out');
                const remove = document.body.getAttribute('data-remove') === 'true';
                const trace = [];
                let pointer;
                owner.addEventListener('pointerdown', event => {
                    pointer = event.pointerId;
                    owner.setPointerCapture(pointer);
                }, {once: true});
                owner.addEventListener('gotpointercapture', event => {
                    if (!event.isTrusted || event.pointerId !== pointer) throw new Error('wrong capture event');
                    trace.push('got:owner');
                    if (remove) {
                        owner.remove();
                        cover.remove();
                        document.body.append(owner);
                        if (trace.length !== 1 || owner.hasPointerCapture(pointer)) {
                            throw new Error('capture release ran during removal');
                        }
                    }
                }, {once: true});
                document.addEventListener('lostpointercapture', event => {
                    const target = event.target === document ? 'document' : event.target.id;
                    trace.push('lost:' + target);
                });
                document.addEventListener('pointermove', event => {
                    if (event.clientX === 112 && event.buttons === 1) {
                        if (document.elementFromPoint(112, 10) !== (remove ? peer : cover)) {
                            throw new Error('CSSOM hit lost the current physical target');
                        }
                        trace.push('move:' + event.target.id);
                    }
                });
                new test_driver.Actions().pointerMove(12, 10).pointerDown().pause(40)
                    .pointerMove(112, 10).pause(40).pointerMove(125, 10).pointerUp().send()
                    .then(() => { out.textContent = trace.join(','); })
                    .catch(error => { out.textContent = error.message; })
                    .finally(() => document.documentElement.classList.remove('reftest-wait'));
            "#);
            let info = run_context_scripts(&mut document, &mut renderer, vec![(script, None)],
                Path::new("."), Path::new("."), None, false).unwrap().unwrap();
            assert_eq!(info.uncaught, 0, "remove={remove}");
            let out = document.get_element_by_id("out").unwrap();
            let expected = if remove { "got:owner,lost:document,move:peer" }
                else { "got:owner,move:owner,lost:owner" };
            assert_eq!(document.text_content(out), expected, "remove={remove}");
        }
    }

    #[test]
    fn replay_context_driver_pause_preserves_native_pointer_and_virtual_task_order() {
        let html = r#"<!doctype html><html class=reftest-wait><style>
            body { margin: 0 } #target { width: 60px; height: 40px }
            </style><script src="/resources/testdriver.js"></script><div id=target></div><p id=out></p>"#;
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp(html, 200.0, 100.0);
        let script = PageScript::classic(0, r#"
            const trace = [];
            const target = document.getElementById('target');
            const out = document.getElementById('out');
            let downAt;
            let movedAt;
            target.addEventListener('pointerdown', event => {
                if (!event.isTrusted) throw new Error('pointerdown was not native');
                downAt = performance.now();
                trace.push('down');
                setTimeout(() => trace.push('timer'), 16);
            });
            document.addEventListener('pointermove', event => {
                if (event.clientX <= 60) return;
                if (!event.isTrusted) throw new Error('pointermove was not native');
                movedAt = performance.now();
                trace.push('move');
            });
            document.addEventListener('pointerup', () => trace.push('up'));
            const source = {sourceName:'primary'};
            new test_driver.Actions().setContext(window).addPointer('primary')
                .pointerMove(10, 11, source).pointerDown(source).pause(64)
                .pointerMove(90, 11, source).pointerUp(source).send().then(() => {
                    if (trace.join(',') !== 'down,timer,move,up' || movedAt - downAt < 64) {
                        throw new Error('incorrect mouse pause: ' + trace.join(','));
                    }
                    out.textContent = 'native pointer pause';
                }).catch(error => { out.textContent = error.message; })
                .finally(() => document.documentElement.classList.remove('reftest-wait'));
        "#);
        let info = run_context_scripts(&mut document, &mut renderer, vec![(script, None)],
            Path::new("."), Path::new("."), None, false).unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        let out = document.get_element_by_id("out").unwrap();
        assert_eq!(document.text_content(out), "native pointer pause");
    }

    #[test]
    fn replay_context_named_mouse_reuses_position_across_action_builders() {
        let html = r#"<!doctype html><html class=reftest-wait><style>
            body { margin: 0 } #target { width: 40px; height: 40px }
            </style><script src="/resources/testdriver.js"></script><div id=target></div>"#;
        let script = PageScript::classic(0, r#"
            const target = document.getElementById('target');
            const root = document.documentElement;
            const mouse = () => new test_driver.Actions().setContext(window).addPointer('primary', 'mouse');
            const source = {sourceName: 'primary'};
            let clicks = 0;
            let actualEvent;
            target.addEventListener('click', event => { ++clicks; actualEvent = event; });

            async function run() {
                let unknownRejected = false;
                try { mouse().pointerDown({sourceName: 'missing'}); }
                catch (error) { unknownRejected = error instanceof TypeError; }
                if (!unknownRejected) throw new Error('unknown source accepted');
                await mouse().pointerMove(6, 8, source).send();
                await mouse().pointerDown(source).pointerUp().send();
                if (clicks !== 1 || actualEvent.target !== target || !actualEvent.isTrusted ||
                    actualEvent.clientX !== 6 || actualEvent.clientY !== 8) {
                    throw new Error('named mouse lost native position or event');
                }
                await new test_driver.Actions().setContext(null).pointerDown().pointerUp().send();
                if (clicks !== 2 || actualEvent.clientX !== 6 || actualEvent.clientY !== 8) {
                    throw new Error('unnamed mouse did not share the native device');
                }
                let secondRejected = false;
                try {
                    await new test_driver.Actions().setContext(window).addPointer('second').pointerMove(10, 12).send();
                } catch (error) { secondRejected = error.name === 'NotSupportedError'; }
                if (!secondRejected) throw new Error('independent pointer sources were aliased');
                target.setAttribute('data-proof', 'named mouse');
            }
            run().catch(error => target.setAttribute('data-proof', error.message))
                .finally(() => root.classList.remove('reftest-wait'));
        "#);
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp(html, 100.0, 100.0);
        let info = run_context_scripts(&mut document, &mut renderer, vec![(script, None)],
            Path::new("."), Path::new("."), None, false).unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        let target = document.get_element_by_id("target").unwrap();
        assert_eq!(document.get_attribute(target, "data-proof").as_deref(), Some("named mouse"));
    }

    #[test]
    fn replay_context_delivers_native_input_before_the_driver_promise() {
        let page_dir = Path::new(".");
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_with_base(
            "<!doctype html><html class=reftest-wait><style>body{margin:0}#target{width:40px;height:40px}</style><script src='/resources/testdriver.js'></script><div id=target></div><p id=out></p>",
            "",
            100.0,
            100.0,
        );
        let script = PageScript::classic(
            0,
            r#"
            const target = document.getElementById("target");
            const out = document.getElementById("out");
            target.addEventListener("mouseover", event => {
                if (!event.isTrusted) throw new Error("untrusted mouse event");
                out.textContent += "over;";
            });
            target.addEventListener("click", event => {
                if (!event.isTrusted || event.clientX !== 5 || event.clientY !== 5) {
                    throw new Error("invalid native mouse coordinates");
                }
                out.textContent += "click;";
            });
            setTimeout(() => { out.textContent += ";late"; }, 1000);
            requestAnimationFrame(first => requestAnimationFrame(second => {
                if (second <= first) throw new Error("nested animation frames ran in the same frame");
                new test_driver.Actions().pointerMove(5, 5).pointerDown().pointerUp().send().then(() => {
                    out.textContent += "done";
                    document.documentElement.classList.remove("reftest-wait");
                });
            }));
        "#,
        );
        let info = run_context_scripts(
            &mut document,
            &mut renderer,
            vec![(script, None)],
            page_dir,
            page_dir,
            None,
            false,
        )
        .unwrap()
        .unwrap();
        assert_eq!(info.uncaught, 0);
        assert_eq!(
            document.text_content(document.get_element_by_id("out").unwrap()),
            "over;click;done"
        );
    }

    #[test]
    fn replay_context_moves_text_between_document_arenas() {
        let mut child = crate::html::parse_html("<p id=source></p>");
        let mut parent = crate::html::parse_html("<p id=target></p>");
        let source = child.get_element_by_id("source").unwrap();
        let target = parent.get_element_by_id("target").unwrap();
        let old_id = child.create_text_node("a😀");
        child.append_child(source, old_id);
        let new_id = parent.adopt_text_node_from(&mut child, old_id).unwrap();
        assert_eq!(child.node_type(old_id), 0);
        assert!(child.child_nodes(source).is_empty());
        assert_eq!(parent.parent_node(new_id), 0);
        assert_eq!(parent.text_data(new_id), "a😀");
        parent.append_child(target, new_id);
        assert_eq!(parent.child_nodes(target), [new_id]);
        assert_eq!(parent.text_content(target), "a😀");
    }

    #[test]
    fn replay_context_iframe_document_is_live_across_reload_and_origin_checks() {
        use crate::replay_runner::FrameAccessOrigin;

        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_vp(r#"<!doctype html>
            <iframe id="child" srcdoc="<body>child</body>"></iframe>
            <iframe id="opaque" sandbox srcdoc="<body>opaque</body>"></iframe>"#, 300.0, 200.0);
        let child = document.get_element_by_id("child").unwrap();
        let opaque = document.get_element_by_id("opaque").unwrap();
        let make_child = |parent: &Document, owner, access_origin| {
            let source = crate::script_replay::frame_source(parent, owner);
            let mut renderer = Renderer::new();
            let doc = renderer.load_html_vp(&source, 100.0, 80.0);
            (FrameDoc { iframe: owner, source: source.clone(), doc, renderer },
                FrameScriptPage {
                    owner, html: source, directory: Path::new(".").into(),
                    document_url: None, access_origin,
                })
        };
        let (first, first_page) = make_child(&document, child, FrameAccessOrigin::Inherited);
        let (unreadable, unreadable_page) = make_child(&document, opaque, FrameAccessOrigin::Opaque);
        let mut frames = vec![first, unreadable];
        let mut loader = |parent: &Document, owner, _: Option<&crate::replay_runner::FrameLocationNavigation>| {
            (owner == child).then(|| make_child(parent, owner, FrameAccessOrigin::Inherited))
        };
        let script = PageScript::classic(0, r#"
            const child = document.getElementById('child');
            const opaque = document.getElementById('opaque');
            if (opaque.contentDocument !== null) throw new Error('opaque document exposed');
            let blocked = false;
            try { opaque.contentWindow.location.reload(); }
            catch (error) { blocked = error.name === 'SecurityError'; }
            if (!blocked) throw new Error('opaque reload allowed');
            const windowProxy = child.contentWindow;
            const locationProxy = windowProxy.location;
            let first;
            let retainedText;
            child.onload = () => {
                const current = child.contentDocument;
                const element = current.documentElement;
                if (current !== child.contentDocument || element !== current.documentElement ||
                    current.defaultView !== windowProxy || element.ownerDocument !== current ||
                    element.localName !== 'html' || child.contentWindow.location !== locationProxy) {
                    throw new Error('frame identity mismatch');
                }
                if (first === undefined) {
                    first = current;
                    if (current.querySelector('body') !== current.body || current.querySelector('html') !== element ||
                        current.querySelector('#missing') !== null) {
                        throw new Error('child selector identity');
                    }
                    if (current.body.getClientRects().length === 0) throw new Error('active frame client rects');
                    const activeBounds = current.body.getBoundingClientRect();
                    if (!(activeBounds instanceof DOMRect) || activeBounds.width <= 0 || activeBounds.height <= 0) {
                        throw new Error('active frame bounding rect');
                    }
                    current.body.style.height = '190px';
                    if (current.scrollingElement !== element || current.body.clientHeight !== 190 ||
                        element.clientHeight !== 80 || element.scrollHeight <= element.clientHeight) {
                        throw new Error('child scroll geometry');
                    }
                    element.scrollTop = 35;
                    if (element.scrollTop !== 35 || document.documentElement.scrollTop !== 0) {
                        throw new Error('child scroll assignment reached the wrong viewport');
                    }
                    element.scrollTop = 0;
                    const hits = current.elementsFromPoint(activeBounds.x + activeBounds.width / 2,
                        activeBounds.y + activeBounds.height / 2);
                    if (!hits.includes(current.body) || hits[hits.length - 1] !== element ||
                        current.elementsFromPoint(1000, 1000).length !== 0) {
                        throw new Error('active frame ordered hits');
                    }
                    const detached = document.implementation.createHTMLDocument('detached');
                    if (detached.elementsFromPoint(0, 0).length !== 0) {
                        throw new Error('detached document has a hit viewport');
                    }
                    let invalidReceiver = false;
                    try { Document.prototype.elementsFromPoint.call({}, 0, 0); }
                    catch (error) { invalidReceiver = error instanceof TypeError; }
                    if (!invalidReceiver) throw new Error('ordered hit receiver brand');
                    if (current.body.textContent !== 'child') throw new Error('child text content');
                    current.body.textContent = 'line one\nline two';
                    if (current.body.textContent !== 'line one\nline two' || current.body.childNodes.length !== 1) {
                        throw new Error('child text content replacement');
                    }
                    current.body.textContent = null;
                    if (current.body.textContent !== '' || current.body.childNodes.length !== 0) {
                        throw new Error('child text content clearing');
                    }
                    current.body.textContent = 'child';
                    retainedText = current.createTextNode('retained ');
                    if (current.body.parentNode !== element || current.body.appendChild(retainedText) !== retainedText) {
                        throw new Error('child body or text identity');
                    }
                    retainedText.appendData('😀');
                    if (current.body.lastChild !== retainedText || retainedText.parentNode !== current.body ||
                        retainedText.ownerDocument !== current || !retainedText.isConnected || retainedText.length !== 11) {
                        throw new Error('child text attachment');
                    }
                    element.style.height = '99px';
                    locationProxy.reload();
                } else {
                    if (current === first || first.defaultView !== null ||
                        first.documentElement.style.height !== '99px' || element.style.height !== '') {
                        throw new Error('navigation reused or lost a document');
                    }
                    if (first.querySelector('body') !== first.body || current.querySelector('body') !== current.body ||
                        first.querySelector('body') === current.querySelector('body')) {
                        throw new Error('selector crossed document generations');
                    }
                    if (first.body.getClientRects().length !== 0 || current.body.getClientRects().length === 0) {
                        throw new Error('client rects crossed frame generations');
                    }
                    const retiredScroller = first.scrollingElement;
                    retiredScroller.scrollTop = 35;
                    if (retiredScroller.clientHeight !== 0 || retiredScroller.scrollTop !== 0 ||
                        current.scrollingElement !== element || element.scrollTop !== 0) {
                        throw new Error('scroll metrics crossed frame generations');
                    }
                    const staleBounds = first.body.getBoundingClientRect();
                    if (staleBounds.x !== 0 || staleBounds.y !== 0 || staleBounds.width !== 0 ||
                        staleBounds.height !== 0 || current.body.getBoundingClientRect().width <= 0) {
                        throw new Error('bounding rect crossed frame generations');
                    }
                    if (first.elementsFromPoint(8, 8).length !== 0 ||
                        !current.elementsFromPoint(8, 8).includes(element)) {
                        throw new Error('ordered hits crossed frame generations');
                    }
                    if (first.body.textContent !== 'childretained 😀' || current.body.textContent !== 'child' ||
                        first.body.lastChild !== retainedText || current.body.childNodes.includes(retainedText)) {
                        throw new Error('text crossed document generations');
                    }
                    let invalidReference = false;
                    try { document.body.insertBefore(retainedText, document.documentElement); }
                    catch (error) { invalidReference = error.name === 'NotFoundError'; }
                    if (!invalidReference || first.body.lastChild !== retainedText) {
                        throw new Error('failed insertion moved child Text');
                    }
                    document.body.appendChild(retainedText);
                    if (retainedText !== document.body.lastChild || retainedText.ownerDocument !== document ||
                        first.body.childNodes.includes(retainedText) || retainedText.data !== 'retained 😀') {
                        throw new Error('text identity after adoption');
                    }
                    retainedText.appendData('!');
                    if (retainedText.data !== 'retained 😀!') throw new Error('adopted text data');
                    element.style.height = '111px';
                    document.body.setAttribute('data-proof', 'live');
                }
            };
        "#);
        let info = run_context_script_group(&mut document, &mut renderer, vec![(script, None)],
            Path::new("."), Path::new("."), None, false, false, &mut frames,
            vec![first_page, unreadable_page], Some(&mut loader), None).unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        assert_eq!(document.get_attribute(document.body().unwrap(), "data-proof").as_deref(), Some("live"));
        let actual = &frames.iter().find(|frame| frame.iframe == child).unwrap().doc;
        assert_eq!(actual.get_style_property(actual.document_element().unwrap(), "height").as_deref(), Some("111px"));
    }

    #[test]
    fn replay_context_exposed_iframe_focus_and_class_list_are_live_during_load() {
        let mut renderer = Renderer::new();
        let mut parent = renderer.load_html_vp("<!doctype html><div id=container><iframe id=child src=child.html></iframe></div>", 800.0, 600.0);
        let owner = parent.get_element_by_id("child").unwrap();
        let mut child_renderer = Renderer::new();
        let child_html = r#"<!doctype html><html class=reftest-wait><body><div id=group>
            <div id=first tabindex=1></div><div id=second tabindex=2></div></div><script>
            document.getElementById('first').focus();
            document.getElementById('second').focus();
            document.documentElement.classList.remove('reftest-wait');
        </script></body>"#;
        let child = child_renderer.load_html_vp(child_html, 300.0, 150.0);
        let mut children = vec![FrameDoc { iframe: owner, source: "child.html".into(), doc: child, renderer: child_renderer }];
        let pages = vec![FrameScriptPage {
            owner, html: child_html.to_owned(), directory: PathBuf::from("."),
            document_url: None, access_origin: crate::replay_runner::FrameAccessOrigin::Inherited,
        }];
        let script = PageScript::classic(0, r#"
            const frame = document.getElementById('child');
            frame.addEventListener('load', () => {
                const child = frame.contentWindow.document;
                const root = child.documentElement;
                const classes = root.classList;
                if (child !== frame.contentDocument || classes !== root.classList || classes.contains('reftest-wait'))
                    throw new Error('the parent sees the child after its setup');
                if (child.activeElement !== child.getElementById('second') || child.activeElement.id !== 'second')
                    throw new Error('child focus finished before load');
                if (!child.getElementById('group').matches(':focus-within') || frame.matches(':focus-within') ||
                    document.getElementById('container').matches(':focus-within')) throw new Error('focus selector scope');
                classes.add('first');
                if (!classes.replace('first', 'second') || classes.contains('first')) throw new Error('replace class');
                root.setAttribute('class', 'updated');
                if (!classes.contains('updated') || classes.toggle('updated', false)) throw new Error('live class list');
                document.body.setAttribute('data-focus-checked', 'yes');
            });
        "#);
        let dir = Path::new(".");
        let mut loader = |_: &Document, _: u32, _: Option<&crate::replay_runner::FrameLocationNavigation>| None;
        let info = run_context_script_group(&mut parent, &mut renderer, vec![(script, None)], dir, dir, None,
            false, false, &mut children, pages, Some(&mut loader), None).unwrap().unwrap();
        assert_eq!(info.uncaught, 0);
        assert_eq!(parent.get_attribute(parent.body().unwrap(), "data-focus-checked").as_deref(), Some("yes"));
    }

    #[test]
    fn replay_context_shares_frame_message_tasks_and_live_viewport() {
        let page_dir = Path::new(".");
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html_with_base(
            "<!doctype html><iframe id=child src='child.html' style='width:320px;height:200px;border:0'></iframe><p id=out></p>",
            "",
            800.0,
            600.0,
        );
        let owner = document.get_element_by_id("child").unwrap();
        let mut child_renderer = Renderer::new();
        let child_html = r#"<!doctype html><body><script>
            if (window.parent === window) throw new Error("missing parent");
            const payload = { kind: "ready", list: [undefined, -0, 11n] };
            payload.self = payload;
            parent.postMessage(payload, "*");
            payload.kind = "changed";
            setTimeout(() => parent.postMessage(document.documentElement.clientHeight, "*"), 20);
        </script></body>"#;
        let child_document = child_renderer.load_html_with_base(child_html, "", 320.0, 200.0);
        let mut children = vec![FrameDoc {
            iframe: owner,
            source: "child.html".into(),
            doc: child_document,
            renderer: child_renderer,
        }];
        let script = PageScript::classic(
            0,
            r#"
            const child = document.getElementById("child");
            let loaded = false;
            child.addEventListener("load", () => { loaded = true; });
            window.onload = () => { if (!loaded) throw new Error("child load event missing"); };
            addEventListener("message", event => {
                if (event.source !== child.contentWindow || event.origin !== "null" || !event.isTrusted) {
                    throw new Error("unexpected message event");
                }
                if (event.data?.kind === "ready") {
                    const { data } = event;
                    if (data.self !== data || data.list[0] !== undefined ||
                            !Object.is(data.list[1], -0) || data.list[2] !== 11n) {
                        throw new Error("message was not cloned");
                    }
                    setTimeout(() => { child.style.height = "300px"; }, 10);
                } else {
                    const output = document.getElementById("out");
                    output.textContent = event.data + "@" + performance.now();
                }
            });
        "#,
        );
        let info = run_context_script_group(
            &mut document,
            &mut renderer,
            vec![(script, None)],
            page_dir,
            page_dir,
            None,
            false,
            false,
            &mut children,
            vec![FrameScriptPage {
                owner,
                html: child_html.into(),
                directory: page_dir.into(),
                document_url: None,
                access_origin: crate::replay_runner::FrameAccessOrigin::Opaque,
            }],
            None,
            None,
        )
        .unwrap()
        .unwrap();
        assert!(info.used_frame_tasks);
        assert_eq!(info.uncaught, 0);
        assert_eq!(
            document.text_content(document.get_element_by_id("out").unwrap()),
            "300@20"
        );
        assert_eq!(children[0].doc.viewport(), (320.0, 300.0));
    }

    #[test]
    #[ignore = "requires wptserve, WC_WPT_ORIGIN, and optionally WC_WPT_HOSTS_FILE"]
    fn replay_context_served_iframe_reftests() {
        use crate::replay_runner::{WptOrigin, configure_wpt_hosts};

        let wpt = Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt").canonicalize().unwrap();
        let mut config = RunnerConfig::new(&wpt);
        config.wpt_origin = Some(WptOrigin::parse(&std::env::var("WC_WPT_ORIGIN").unwrap()).unwrap());
        config.fail_on_error = true;
        if let Some(hosts) = std::env::var_os("WC_WPT_HOSTS_FILE") {
            configure_wpt_hosts(Path::new(&hosts)).unwrap();
        }
        let runner = Runner::new(config, Box::new(|_| {}));
        for path in [
            "css/css-view-transitions/iframe-transition.sub.html",
            "css/css-color-adjust/rendering/dark-color-scheme/color-scheme-iframe-preferred-change-cross-origin.sub.html",
        ] {
            let mut report = String::new();
            let file = runner.run_file(wpt.join(path).to_str().unwrap(), &mut report, &mut || {});
            assert_eq!(file.result(), ("PASS", None), "{report}");
            assert!(file.replayed.is_some_and(|(_, errors)| errors == 0), "{report}");
            assert!(file.edges.iter().any(|edge| edge.differing == 0), "{report}");
        }
    }

    #[test]
    fn replay_context_engine_runs_existing_rendering_and_layout_fixtures() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/replay_tests");
        let runner = Runner::with_script_engine(
            RunnerConfig::new(&dir),
            Box::new(|_| {}),
            Box::new(ContextScriptEngine),
        );
        for (name, subtests) in [
            ("script-box.html", 0),
            ("testharness.html", 6),
            ("iframe-navigation.html", 1),
            ("node-relationships.html", 2),
            ("svg-onload.svg", 0),
        ] {
            let mut report = String::new();
            let path = dir.join(name);
            let outcome = runner.run_file(path.to_str().unwrap(), &mut report, &mut || {});
            assert_eq!(outcome.result(), ("PASS", None), "{report}");
            assert!(outcome.unsupported.is_empty(), "{report}");
            assert!(
                outcome.replayed.is_some_and(|(_, uncaught)| uncaught == 0),
                "{report}"
            );
            assert_eq!(outcome.subtests.len(), subtests, "{report}");
        }
    }
}
