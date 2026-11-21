//! Webcore script loading, diagnostics and test adapters for baby-js.

use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
};

use crate::{Renderer, replay_runner, types::Document};

#[path = "replay_debugger.rs"]
mod replay_debugger;
pub use replay_debugger::{ReplayDebugFrame, ReplayException, with_exception_debugger};

#[path = "replay_position.rs"]
pub mod replay_position;

#[cfg(test)]
#[path = "replay_input.rs"]
mod replay_input;
#[cfg(test)]
#[path = "replay_bindings.rs"]
mod replay_bindings;

pub(crate) use replay_debugger::attach_exception_debugger;

/// A nested browsing context of the page under replay: an `<iframe>`'s
/// document, loaded by the probe at the frame's size before the page's
/// scripts run, reached through `iframe.contentDocument` and painted into
/// the frame afterwards (css-highlight-api `custom-highlight-painting-iframe-*`).
pub struct FrameDoc {
    pub iframe: u32,
    /// The `srcdoc` or `src` the document was loaded from (empty when the
    /// caller built it), so a `src` the page's script changes reloads it.
    pub source: String,
    pub doc: Document,
    pub renderer: Renderer,
}

/// Loads the nested document of a frame element of the page (by its node
/// id) from the frame's current `srcdoc`/`src`, at its laid-out size: the
/// probe's navigation of a nested browsing context (HTML §7.4.1 "navigate",
/// done synchronously from local files). `None` when the frame shows no
/// document (no box, no source, an unreadable file).
pub type FrameLoader<'l> = dyn FnMut(&Document, u32) -> Option<FrameDoc> + 'l;

/// Source key of a loaded object or frame. Object navigation uses `data`,
/// while iframe/frame navigation uses `srcdoc` or `src`.
pub fn frame_source(doc: &Document, id: u32) -> String {
    let url_attribute = if doc.tag_name(id) == Some("object") {
        "data"
    } else {
        if let Some(srcdoc) = doc.get_attribute(id, "srcdoc") { return srcdoc; }
        "src"
    };
    doc.get_attribute(id, url_attribute).map(|source| source.trim().to_owned()).unwrap_or_default()
}

/// What the runner provides for the windows the page opens.
pub trait WindowHost {
    /// `file://` URL of the test file (relative URLs of the page resolve
    /// against it; the page's own document URL is its folder).
    fn page_url(&self) -> String;
    /// Loads the document at `url` (a `file://` URL, query and fragment
    /// included) at the given viewport, through the same pipeline as the
    /// test page, without running its scripts. `None`: not loadable.
    fn load_window(&mut self, url: &str, width: f32, height: f32) -> Option<WindowDoc>;

    /// Source already normalized by the loader for the exact last destination,
    /// when the host has source-order parser input available.
    fn take_window_parser_source(&mut self) -> Option<WindowParserSource> { None }

    /// Whether the last load stayed same-origin throughout its redirect chain.
    fn last_window_load_same_origin_chain(&self) -> bool { false }

    /// Hand a top-level document replacement back to the runner after its
    /// requesting task completes.
    fn request_root_navigation(&mut self, _url: reqwest::Url) -> bool { false }
}

#[doc(hidden)]
pub struct WindowParserSource {
    pub(crate) html: String,
    pub(crate) base_url: String,
    pub(crate) document_url: reqwest::Url,
    pub(crate) directory: PathBuf,
}

/// A document `WindowHost::load_window` loaded.
pub struct WindowDoc {
    pub doc: Document,
    pub renderer: Renderer,
    /// Its `<script>` elements (testharness.js already swapped).
    pub scripts: Vec<PageScript>,
}

/// What a replay did, for the probe's report.
#[derive(Debug, Clone, Copy, Default)]
pub struct ReplayInfo {
    /// Frames painted (one before any script, then one per animation frame).
    pub frames: usize,
    /// A scroll offset was set (not in serialized markup).
    pub used_scroll: bool,
    /// A shadow root was attached (not in serialized markup).
    pub used_shadow: bool,
    /// A canvas was drawn on (its bitmap is not in serialized markup).
    pub used_canvas: bool,
    /// Nested documents ran on the same task clock as the parent.
    pub used_frame_tasks: bool,
    /// A custom highlight was registered (the registry is not in markup).
    pub used_highlights: bool,
    /// Animations or transitions were running at the screenshot (a fresh
    /// layout of the serialized markup restarts them).
    pub animated: bool,
    /// Tasks ended by an uncaught exception (each aborts only its task).
    pub uncaught: usize,
    /// A user-input listener (`click`, …) was dropped (see `addEventListener`):
    /// a scripted `click()` would then skip it, so it bails instead.
    pub dropped_input_listener: bool,
    /// The virtual clock at the screenshot. The capture's own style and
    /// layout passes must sample animations at this instant rather than
    /// the wall clock, which lags or leads the virtual one run by run.
    pub screenshot_clock: Option<std::time::Instant>,
}

/// The page's classic scripts in document order: inline text, or the file a
/// `src` names (root-relative and `file://` URLs resolve into the WPT
/// checkout). `rendering-utils.js` is native. The
/// markup is parsed again with the parser's script hook, which sees head,
/// body and SVG scripts alike (the document keeps no head script nodes).
pub fn page_scripts(html: &str, test_dir: &Path, wpt_root: &Path) -> Result<Vec<String>, String> {
    Ok(page_script_sources(html, test_dir, wpt_root)?.into_iter().map(|script| script.source).collect())
}

/// With `document.write` in a page, a hidden marker follows each inline
/// script that calls it: the replay runs after parsing, when the parser has
/// dropped the script element, so the marker stands for the parser's
/// insertion point. The marker carries the script's ordinal in the page,
/// which [`page_script_sources`] numbers the same way; the replay removes
/// the markers when it is done.
pub fn script_write_anchors(html: &str) -> String {
    if !html.contains("document.write") {
        return html.to_string();
    }
    let mut out = String::with_capacity(html.len() + 64);
    let mut rest = html;
    let mut k = 0usize;
    while let Some(at) = rest.find("<script") {
        let Some(open_end) = crate::replay_runner::tag_close(rest, at) else { break };
        let after_open = open_end + 1;
        let Some(close) = rest[after_open..].find("</script>") else { break };
        let content = &rest[after_open..after_open + close];
        let end = after_open + close + "</script>".len();
        out.push_str(&rest[..end]);
        if content.contains("document.write") {
            out.push_str(&format!("<span style=\"display:none\" data-wc-script=\"{k}\"></span>"));
        }
        rest = &rest[end..];
        k += 1;
    }
    out.push_str(rest);
    out
}

/// One page script: its text and its element's ordinal among all
/// `<script>` elements of the page.
#[derive(Clone, Debug)]
pub struct PageScript {
    pub ordinal: usize,
    pub source: String,
    /// A module script (`type=module`, HTML §8.1.3.1): where its relative
    /// `import` specifiers resolve.
    pub module: Option<ModuleBase>,
}

/// Where a module's specifiers resolve: `./`/`../` against `dir` (the
/// module's own location), `/` against the WPT checkout `root`.
#[derive(Clone, Debug)]
pub struct ModuleBase {
    pub dir: PathBuf,
    pub root: PathBuf,
}

impl PageScript {
    pub fn classic(ordinal: usize, source: impl Into<String>) -> Self {
        PageScript { ordinal, source: source.into(), module: None }
    }
}

/// Script `src` paths (relative to the WPT root) that do not exist in
/// web-platform-tests itself, so the page loads without them in a browser.
const KNOWN_404_SCRIPTS: &[&str] = &[
    // css-ruby `ruby-overhang-spaces-020`, `-vertical-006`: css-ruby has no
    // `support/variant-class.js` upstream (only css-inline and css-text do).
    "css/css-ruby/support/variant-class.js",
    // `viewport-script-dynamic`: the broken load is the point of the test.
    "css/mediaqueries/intentionally-broken-url.js",
    // `content-138.xht`: `src="PASS PASS"`.
    "css/CSS2/generated-content/PASS PASS",
];

/// The page's script sources in document order, each with its script
/// element's ordinal among all `<script>` elements of the page.
pub fn page_script_sources(html: &str, test_dir: &Path, wpt_root: &Path) -> Result<Vec<PageScript>, String> {
    load_page_script_sources(html, test_dir, wpt_root, |script, _path| script)
}

pub(crate) fn load_page_script_sources<T>(
    html: &str, test_dir: &Path, wpt_root: &Path,
    loaded: impl FnMut(PageScript, Option<PathBuf>) -> T,
) -> Result<Vec<T>, String> {
    load_page_script_sources_at(html, test_dir, wpt_root, None, loaded)
}

pub(crate) fn load_page_script_sources_at<T>(
    html: &str, test_dir: &Path, wpt_root: &Path, document_url: Option<&reqwest::Url>,
    mut loaded: impl FnMut(PageScript, Option<PathBuf>) -> T,
) -> Result<Vec<T>, String> {
    let found: Rc<RefCell<Vec<(usize, Option<String>, Option<String>, String)>>> = Rc::default();
    let sink = found.clone();
    let _ = crate::html::public_api::parse_html_with_scripts(html, "about:blank", |_, _| {}, move |tag, attrs, content| {
        if tag == "script" {
            let src = attrs.get("src").or_else(|| attrs.get("xlink:href")).or_else(|| attrs.get("href")).cloned();
            let mut sink = sink.borrow_mut();
            let ordinal = sink.len();
            sink.push((ordinal, attrs.get("type").cloned(), src, content.to_string()));
        }
        false
    });
    let mut out = Vec::new();
    for (ordinal, kind, src, content) in found.take() {
        if let Some((script, path)) = load_script_source_at(
            ordinal, kind.as_deref(), src.as_deref(), &content,
            test_dir, wpt_root, document_url,
        )? {
            out.push(loaded(script, path));
        }
    }
    Ok(out)
}

/// Resolve a script from either its parsed token or its committed DOM element.
#[inline(never)]
pub(crate) fn load_script_source_at(
    ordinal: usize,
    kind: Option<&str>,
    src: Option<&str>,
    content: &str,
    test_dir: &Path,
    wpt_root: &Path,
    document_url: Option<&reqwest::Url>,
) -> Result<Option<(PageScript, Option<PathBuf>)>, String> {
    let mut module = false;
    if let Some(kind) = kind {
        let kind = kind.trim().to_ascii_lowercase();
        module = kind == "module";
        if !module && !kind.is_empty() && !matches!(kind.as_str(), "text/javascript" | "application/javascript"
            | "application/ecmascript" | "text/ecmascript" | "application/x-javascript")
        {
            return Ok(None);
        }
    }
    let Some(src) = src else {
        // Foreign-content (`<svg><script>`) text may keep its CDATA markers.
        return Ok(Some((PageScript {
            ordinal,
            source: content.replace("<![CDATA[", "").replace("]]>", ""),
            module: module.then(|| ModuleBase { dir: test_dir.to_path_buf(), root: wpt_root.to_path_buf() }),
        }, None)));
    };
    // The native driver supplies these entry points. The reftest-wait helper
    // is loaded as ordinary JavaScript.
    let file = src.split(['?', '#']).next().unwrap_or(src);
    if matches!(file.rsplit('/').next(), Some("testdriver.js" | "testdriver-actions.js" | "testdriver-vendor.js" | "ui-helper.js")) {
        return Ok(None);
    }
    if let Some(base) = document_url {
        let url = base.join(src).map_err(|error| format!("script src {src}: {error}"))?;
        let (source, final_url) = match replay_runner::read_wpt_http(url) {
            Ok(response) => response,
            Err(_) if src.ends_with("reftest-wait.js") || KNOWN_404_SCRIPTS.iter().any(|known| file.ends_with(*known)) => return Ok(None),
            Err(error) => return Err(format!("script src {src}: {error}")),
        };
        let path = replay_runner::wpt_resource_path(wpt_root, &final_url);
        let module = module.then(|| ModuleBase {
            dir: path.as_deref().and_then(Path::parent).unwrap_or(test_dir).to_path_buf(),
            root: wpt_root.to_path_buf(),
        });
        return Ok(Some((PageScript { ordinal, source, module }, path)));
    }
    let path = if let Some(abs) = src.strip_prefix("file://") {
        PathBuf::from(abs)
    } else if let Some(rooted) = src.strip_prefix('/') {
        wpt_root.join(rooted)
    } else {
        // css-pseudo highlight tests share support folders with their
        // ancestors, and the local WPT checkout may lack the symlinks.
        let direct = test_dir.join(src);
        match src.strip_prefix("support/") {
            Some(rest) if !direct.exists() => {
                let root = std::fs::canonicalize(wpt_root).unwrap_or_else(|_| wpt_root.to_path_buf());
                let dir = std::fs::canonicalize(test_dir).unwrap_or_else(|_| test_dir.to_path_buf());
                dir.ancestors()
                    .take_while(|dir| dir.starts_with(&root))
                    .map(|dir| dir.join("support").join(rest))
                    .find(|candidate| candidate.exists())
                    .unwrap_or(direct)
            }
            _ => direct,
        }
    };
    let source = match std::fs::read_to_string(&path) {
        Ok(source) => source,
        // These missing script URLs still let the authored page run.
        Err(_) if src.ends_with("reftest-wait.js")
            || KNOWN_404_SCRIPTS.iter().any(|known| path.ends_with(*known)) => return Ok(None),
        Err(_) => return Err(format!("script src {src}")),
    };
    let module = module.then(|| ModuleBase {
        dir: path.parent().map_or_else(|| test_dir.to_path_buf(), Path::to_path_buf),
        root: wpt_root.to_path_buf(),
    });
    Ok(Some((PageScript { ordinal, source, module }, Some(path))))
}

/// Replays `sources` (and `<body onload>`) against a loaded document.
/// `paint_frames` paints each frame with `renderer`, so later paints are
/// incremental too. Every source is parsed before anything runs; an
/// `Err(reason)` from a later runtime bail can leave the DOM half-mutated,
/// so the caller reloads the page then.
pub fn replay_scripts(doc: &mut Document, renderer: &mut Renderer, sources: &[String], paint_frames: bool)
    -> Result<ReplayInfo, String>
{
    let indexed: Vec<PageScript> = sources.iter().enumerate().map(|(i, s)| PageScript::classic(i, s.clone())).collect();
    replay_scripts_indexed(doc, renderer, &indexed, paint_frames, &mut Vec::new())
}

/// [`replay_scripts`] with each source's script ordinal (see
/// [`page_script_sources`]) and the page's nested documents (`FrameDoc`).
pub fn replay_scripts_indexed(doc: &mut Document, renderer: &mut Renderer, sources: &[PageScript], paint_frames: bool,
    frames: &mut Vec<FrameDoc>) -> Result<ReplayInfo, String>
{
    replay_scripts_loading(doc, renderer, sources, paint_frames, frames, &mut |_: &Document, _: u32| None)
}

/// [`replay_scripts_indexed`] with a [`FrameLoader`]: frames the script
/// inserts, points elsewhere or reloads load while it runs.
pub fn replay_scripts_loading(doc: &mut Document, renderer: &mut Renderer, sources: &[PageScript], paint_frames: bool,
    frames: &mut Vec<FrameDoc>, frame_loader: &mut FrameLoader<'_>) -> Result<ReplayInfo, String>
{
    replay_scripts_windows(doc, renderer, sources, paint_frames, frames, frame_loader, None)
}

/// [`replay_scripts_loading`] with a [`WindowHost`]: `window.open()` loads
/// its documents through it and they run in the same event loop.
pub fn replay_scripts_windows(doc: &mut Document, renderer: &mut Renderer, sources: &[PageScript], paint_frames: bool,
    frames: &mut Vec<FrameDoc>, frame_loader: &mut FrameLoader<'_>, window_host: Option<&mut dyn WindowHost>)
    -> Result<ReplayInfo, String>
{
    let _ = (frames, frame_loader);
    let base = sources.iter().find_map(|script| script.module.as_ref());
    let cwd = std::env::current_dir().map_err(|error| error.to_string())?;
    let page_dir = base.map_or(cwd.as_path(), |base| base.dir.as_path());
    let root = base.map_or(page_dir, |base| base.root.as_path());
    let page_url = window_host.as_ref().map(|host| host.page_url());
    let scripts: Vec<_> = sources.iter().cloned().map(|script| (script, None)).collect();
    replay_runner::run_context_scripts_with_windows(
        doc, renderer, scripts, page_dir, root, page_url, paint_frames, window_host)
        .map(Option::unwrap_or_default)
}

/// [`page_scripts`] then [`replay_scripts`]; `Ok(None)` when the page has no
/// script and no `<body onload>`.
pub fn replay_page(html: &str, doc: &mut Document, renderer: &mut Renderer, test_dir: &Path, wpt_root: &Path,
    frames: &mut Vec<FrameDoc>) -> Result<Option<ReplayInfo>, String>
{
    replay_page_loading(html, doc, renderer, test_dir, wpt_root, frames, &mut |_: &Document, _: u32| None)
}

/// [`replay_page`] with a [`FrameLoader`] (see [`replay_scripts_loading`]).
pub fn replay_page_loading(html: &str, doc: &mut Document, renderer: &mut Renderer, test_dir: &Path, wpt_root: &Path,
    frames: &mut Vec<FrameDoc>, frame_loader: &mut FrameLoader<'_>) -> Result<Option<ReplayInfo>, String>
{
    replay_page_windows(html, doc, renderer, test_dir, wpt_root, frames, frame_loader, None)
}

/// [`replay_page_loading`] with a [`WindowHost`] (see [`replay_scripts_windows`]).
pub fn replay_page_windows(html: &str, doc: &mut Document, renderer: &mut Renderer, test_dir: &Path, wpt_root: &Path,
    frames: &mut Vec<FrameDoc>, frame_loader: &mut FrameLoader<'_>, window_host: Option<&mut dyn WindowHost>)
    -> Result<Option<ReplayInfo>, String>
{
    let _ = (frames, frame_loader);
    let page_url = window_host.as_ref().map(|host| host.page_url());
    let document_url = reqwest::Url::parse(page_url.as_deref().unwrap_or(&doc.base_url))
        .ok().filter(replay_runner::is_wpt_http_url);
    let page_url = page_url.or_else(|| doc.navigation_url.clone())
        .or_else(|| document_url.as_ref().map(reqwest::Url::to_string));
    let scripts = load_page_script_sources_at(html, test_dir, wpt_root, document_url.as_ref(), |script, path| (script, path))?;
    replay_runner::run_context_scripts_with_windows(
        doc, renderer, scripts, test_dir, wpt_root, page_url, true, window_host)
}

/// The check-layout harness's `checkLayout(selector)` callback; see
/// [`with_check_layout`].
type CheckLayoutHook = Box<dyn FnMut(&mut Document, &str)>;

thread_local! {
    static CHECK_LAYOUT: RefCell<Option<CheckLayoutHook>> = RefCell::new(None);
}

/// Runs `f` with `checkLayout`, `setup` and `done` defined as page globals
/// (WPT `check-layout-th.js`): each `checkLayout(selector)` flushes style and
/// layout and calls `hook` with the document and the selector. Outside this
/// call those names stay undefined, so the reftest probe is unchanged.
pub fn with_check_layout<T>(hook: CheckLayoutHook, f: impl FnOnce() -> T) -> T {
    let previous = CHECK_LAYOUT.with(|slot| slot.borrow_mut().replace(hook));
    let out = f();
    CHECK_LAYOUT.with(|slot| *slot.borrow_mut() = previous);
    out
}

pub(crate) fn check_layout_active() -> bool {
    CHECK_LAYOUT.with(|hook| hook.borrow().is_some())
}

pub(crate) fn check_layout(document: &mut Document, selector: &str) {
    CHECK_LAYOUT.with(|slot| {
        if let Some(hook) = slot.borrow_mut().as_mut() {
            hook(document, selector);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiny_skia::Pixmap;

    fn page(html: &str) -> (Renderer, Document) {
        let mut renderer = Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
        let doc = renderer.load_html_vp(html, 200.0, 150.0);
        (renderer, doc)
    }

    fn run(html: &str, script: &str) -> (Renderer, Document, ReplayInfo) {
        let (mut renderer, mut doc) = page(html);
        let info = replay_scripts(&mut doc, &mut renderer, &[script.to_string()], true).unwrap();
        (renderer, doc, info)
    }

    fn text(doc: &Document, id: &str) -> String {
        doc.text_content(doc.get_element_by_id(id).unwrap())
    }

    #[test]
    fn script_replay_debugger_inspects_callers_before_catch_and_finally() {
        let stops = Rc::new(RefCell::new(Vec::new()));
        let captured = stops.clone();
        let (_, doc, info) = with_exception_debugger(move |stop| {
            let leaf = stop.frames[0].variables.iter().find(|(name, _)| &**name == "leaf")
                .and_then(|(_, value)| value.clone());
            let parent = stop.frames[1].variables.iter().find(|(name, _)| &**name == "parent")
                .and_then(|(_, value)| value.clone());
            captured.borrow_mut().push((stop.reason.clone(), stop.frames.len(), leaf, parent));
        }, || run("<p id=out></p>", r#"
            function inner(n) {
                let leaf = n + 1;
                try { throw 'pause'; } finally { out.textContent = 'finally'; }
            }
            function outer(n) {
                let parent = n + 1;
                inner(parent);
            }
            try { outer(40); } catch (error) { out.textContent += ' caught'; }
        "#));
        assert_eq!(info.uncaught, 0);
        assert_eq!(text(&doc, "out"), "finally caught");
        assert_eq!(&*stops.borrow(), &[(String::from("\"pause\""), 3, Some(String::from("42")), Some(String::from("41")))]);
    }

    #[test]
    fn script_replay_location_exposes_document_protocol_and_origin() {
        let (mut renderer, mut doc) = page("<p id=out></p>");
        doc.navigation_url = Some("https://example.test:443/test?q=1#hash".into());
        replay_scripts(&mut doc, &mut renderer, &["out.textContent = location.protocol + ' ' + location.origin".into()], false).unwrap();
        assert_eq!(text(&doc, "out"), "https: https://example.test");
    }

    /// css-paint-api-1 through the replay: a module from a Blob URL
    /// registers a paint class that reads an input property and an
    /// argument; the frame paints it and the next frame shows it.
    #[test]
    fn script_replay_paint_worklet_paints_a_background() {
        let html = "<html class=reftest-wait><style>body{margin:0}#t{width:20px;height:10px;--c:rgb(0, 0, 255);\
            background-image:paint(box, rgb(255, 0, 0))}#u{width:20px;height:10px;background-image:paint(box)}</style>\
            <div id=t></div><div id=u></div>";
        let (mut renderer, mut doc, _) = run(html, r##"
            const code = `registerPaint('box', class {
                static get inputProperties() { return ['--c']; }
                static get inputArguments() { return ['<color>']; }
                paint(ctx, size, styleMap, args) {
                    ctx.fillStyle = args[0].constructor.name == 'CSSStyleValue' ? styleMap.get('--c').toString() : 'black';
                    ctx.fillRect(0, 0, size.width, size.height / 2);
                }
            });`;
            CSS.paintWorklet.addModule(URL.createObjectURL(new Blob([code]))).then(() =>
                requestAnimationFrame(() => requestAnimationFrame(() =>
                    document.documentElement.classList.remove('reftest-wait'))));
        "##);
        let mut pixmap = tiny_skia::Pixmap::new(200, 150).unwrap();
        renderer.render(&mut doc, &mut pixmap, 1.0);
        let at = |x: u32, y: u32| { let i = (y * 200 + x) as usize * 4; pixmap.data()[i..i + 4].to_vec() };
        assert_eq!(at(5, 2), [0, 0, 255, 255], "painted with the input property");
        assert_eq!(at(5, 7), [255, 255, 255, 255], "the rest of the image is transparent");
        assert_eq!(at(5, 12), [255, 255, 255, 255], "a missing argument makes the image invalid");
    }

    /// Window bindings that need no second window (replay r10): `opener`
    /// of a top-level page is null, `URLSearchParams(location.search)`,
    /// `history.pushState/replaceState/state/length`, the page and
    /// event constructors, and `postMessage` without a window host bails.
    #[test]
    fn script_replay_window_members_history_and_event_constructors() {
        let (_, doc, _) = run("<p id=o></p>", r##"
            const log = [];
            log.push(window.opener === null, new URLSearchParams(location.search).has('x'), history.length);
            history.pushState({ n: 1 }, "", "#a");
            log.push(history.length, history.state.n, location.hash);
            history.replaceState({ n: 2 }, "");
            log.push(history.length, history.state.n);
            const e = new PageRevealEvent("pagereveal", {});
            log.push(e instanceof PageRevealEvent, e.type, e.viewTransition === null, e instanceof PageSwapEvent);
            const s = new PageSwapEvent("pageswap", { activation: 5 });
            log.push(s instanceof PageSwapEvent, s.activation);
            document.getElementById('o').textContent = log.join(',');
        "##);
        assert_eq!(text(&doc, "o"), "true,false,1,2,1,#a,2,2,true,pagereveal,true,false,true,5");
    }

    /// `postMessage` without a window host (a frame document's own
    /// replay) bails instead of delivering to itself.
    #[test]
    fn script_replay_post_message_bails_without_a_window_host() {
        let (mut renderer, mut doc) = page("<p></p>");
        let r = replay_scripts(&mut doc, &mut renderer, &["postMessage('x', '*');".to_string()], true);
        assert!(r.is_err_and(|why| why.contains("postMessage")));
    }

    /// `getTransform()` models `a`…`f` of its `DOMMatrix`; any other
    /// member leaves the subset instead of reading `undefined`.
    #[test]
    fn script_replay_get_transform_bails_on_unmodelled_dommatrix_members() {
        let (_, doc, _) = run("<canvas id=c></canvas><p id=o></p>", r##"
            const ctx = document.getElementById('c').getContext('2d');
            const m = ctx.getTransform();
            m.a = 2; m.d = 3;
            ctx.setTransform(m);
            const n = ctx.getTransform();
            document.getElementById('o').textContent = [n.a, n.b, n.d, n.e].join(',');
        "##);
        assert_eq!(text(&doc, "o"), "2,0,3,0");
        let (mut renderer, mut page) = page("<canvas id=c></canvas>");
        let result = replay_scripts(&mut page, &mut renderer,
            &["document.getElementById('c').getContext('2d').getTransform().inverse();".to_string()], true);
        assert!(result.is_err_and(|why| why.contains("DOMMatrix member inverse")));
    }

    /// `Object.entries`/`values`/`assign`, `JSON.stringify` and
    /// `[].constructor === Array` (css-paint-api `resources/utils.js`).
    #[test]
    fn script_replay_object_entries_assign_and_json_stringify() {
        let (_, doc, _) = run("<p id=o></p>", r##"
            const ensureArray = x => x.constructor === Array ? x : [x];
            const e = Object.entries({a: ['1'], '--b': 'x'}).map(([k, v]) => [k, ensureArray(v)])
                .map(x => ({[x[0]]: x[1]})).reduce((a, b) => Object.assign(a, b), {});
            document.getElementById('o').textContent = JSON.stringify(e) + ' ' + Object.values({p: 2, q: 3}).join()
                + ' ' + JSON.stringify({s: 'a"\n', n: null, u: undefined, f: [1, undefined]});
        "##);
        assert_eq!(text(&doc, "o"), r#"{"a":["1"],"--b":["x"]} 2,3 {"s":"a\"\n","n":null,"f":[1,null]}"#);
    }

    /// Bitwise compound assignment (ECMA-262 §13.15) and CSSUnitValue's
    /// `value`/`unit` (css-typed-om-1 §4.3.1).
    #[test]
    fn script_replay_bitwise_assignment_and_unit_values() {
        let (_, doc, _) = run("<p id=o></p>", r##"
            let p = true; p &= 1; p &= 0;
            let q = 5; q |= 2; q ^= 1; q <<= 2; q >>= 1; let r = -8; r >>>= 28;
            document.getElementById('o').textContent = [p, q, r].join(',');
        "##);
        assert_eq!(text(&doc, "o"), "0,12,15");
    }

    /// `Array.prototype.sort`: stable, `undefined` last, default order by
    /// UTF-16 code units, a comparator's sign; `toSorted` copies.
    #[test]
    fn script_replay_array_sort_follows_ecma_262() {
        let (_, doc, _) = run("<p id=o></p>", r##"
            const a = [10, 9, 1, undefined, 'b', 'B'];
            a.sort();
            const n = [3, 1, 2];
            const c = n.toSorted((x, y) => y - x);
            const s = [{k: 1, v: 'a'}, {k: 0, v: 'b'}, {k: 1, v: 'c'}].sort((x, y) => x.k - y.k).map(o => o.v).join('');
            document.getElementById('o').textContent = a.join(',') + ' ' + n.join('') + ' ' + c.join('') + ' ' + s;
        "##);
        assert_eq!(text(&doc, "o"), "1,10,9,B,b, 312 321 bac");
    }

    /// JSON.stringify per ECMA-262 §25.5.2 on the modelled values: a cycle
    /// throws a TypeError; `toJSON`, a replacer or an indent leave the subset.
    #[test]
    fn script_replay_json_stringify_follows_the_spec_subset() {
        let (_, doc, _) = run("<p id=o></p>", r##"
            const a = [NaN, Infinity, -Infinity, function() {}, 1.5, true, '\u0001é'];
            const c = {}; c.self = c;
            let cycle = 'none';
            try { JSON.stringify(c); } catch (e) { cycle = 'threw'; }
            document.getElementById('o').textContent = JSON.stringify(a) + ' '
                + JSON.stringify({z: 1, a: function() {}, m: 2}) + ' ' + (JSON.stringify(undefined) === undefined) + ' ' + cycle;
        "##);
        assert_eq!(text(&doc, "o"), r#"[null,null,null,null,1.5,true,"\u0001é"] {"z":1,"m":2} true threw"#);
        for script in ["JSON.stringify({toJSON() { return 1; }});", "JSON.stringify({}, null, 2);",
            "JSON.stringify({}, ['a']);"] {
            let (mut renderer, mut page) = page("<p></p>");
            assert!(replay_scripts(&mut page, &mut renderer, &[script.to_string()], true).is_err(), "{script}");
        }
    }

    /// The screenshot settles paint worklets; images still pending after
    /// the last round leave the subset rather than screenshot half-painted.
    #[test]
    fn script_replay_paint_settles_before_screenshot() {
        let html = "<style>body{margin:0}#t{width:20px;height:10px;background-image:paint(g)}</style><div id=t></div>";
        let script = r##"
            const code = `registerPaint('g', class { paint(ctx, size) { ctx.fillStyle = 'green'; ctx.fillRect(0, 0, 20, 10); } });`;
            CSS.paintWorklet.addModule(URL.createObjectURL(new Blob([code]))).then(() => takeScreenshot());
        "##;
        let (mut renderer, mut doc) = page(&format!("<html class=reftest-wait>{html}"));
        assert!(replay_scripts(&mut doc, &mut renderer, &[script.to_string()], true).is_ok());
        let mut pixmap = tiny_skia::Pixmap::new(200, 150).unwrap();
        renderer.render(&mut doc, &mut pixmap, 1.0);
        assert_eq!(pixmap.pixel(5, 5).unwrap().green(), 128, "settled before the screenshot");
    }

    /// css-paint-api-1 §6.1: the PaintRenderingContext2D takes `Path2D`
    /// (HTML §4.12.5.1.6): `fill(path, rule)` and `stroke(path)` draw the
    /// path and leave the current path alone, `fill('evenodd')` takes a
    /// rule, `setLineDash` dashes strokes, and `new Path2D(svgData)` parses.
    #[test]
    fn script_replay_paint_context_draws_path2d() {
        let html = "<style>body{margin:0}#t{width:100px;height:60px;background-image:paint(p)}</style><div id=t></div>";
        let script = r##"
            const code = `registerPaint('p', class { paint(ctx, size) {
                ctx.beginPath(); ctx.rect(60, 0, 40, 20);
                const sq = new Path2D(); sq.rect(0, 0, 20, 20);
                ctx.fillStyle = 'green'; ctx.fill(sq, 'nonzero');
                ctx.fillStyle = 'blue'; ctx.fill();
                ctx.beginPath(); ctx.arc(30, 45, 12, 0, Math.PI * 2, true); ctx.arc(30, 45, 5, 0, Math.PI * 2, true);
                ctx.fillStyle = 'red'; ctx.fill('evenodd');
                ctx.strokeStyle = 'black'; ctx.lineWidth = 4; ctx.setLineDash([4, 4]);
                ctx.stroke(new Path2D('M 60 40 L 100 40'));
            } });`;
            CSS.paintWorklet.addModule(URL.createObjectURL(new Blob([code]))).then(() => takeScreenshot());
        "##;
        let (mut renderer, mut doc) = page(&format!("<html class=reftest-wait>{html}"));
        assert!(replay_scripts(&mut doc, &mut renderer, &[script.to_string()], true).is_ok());
        let mut pixmap = tiny_skia::Pixmap::new(200, 150).unwrap();
        renderer.render(&mut doc, &mut pixmap, 1.0);
        let rgb = |x: u32, y: u32| { let p = pixmap.pixel(x, y).unwrap(); (p.red(), p.green(), p.blue()) };
        assert_eq!(rgb(10, 10), (0, 128, 0), "the Path2D fill");
        assert_eq!(rgb(80, 10), (0, 0, 255), "the current path survived fill(path)");
        assert_eq!(rgb(30, 45), (255, 255, 255), "the evenodd hole");
        assert_eq!(rgb(20, 45), (255, 0, 0), "the evenodd ring");
        assert_eq!(rgb(62, 40), (0, 0, 0), "a dash");
        assert_eq!(rgb(66, 40), (255, 255, 255), "a gap");
        let (_, doc, _) = run("<p id=o></p>", "const p = new Path2D(); p.moveTo(0, 0); \
            try { p.arc(0, 0, -1, 0, 1); } catch (e) { o.textContent = e.name; } p.addPath(p);");
        assert_eq!(text(&doc, "o"), "IndexSizeError");
    }

    /// css-paint-api-1 §6.2: a `paint()` background of an inline box, a
    /// `::before` box and a `::first-letter` box paints at the box's
    /// background positioning area (WPT css-paint-api `style-before-pseudo`,
    /// `style-first-letter-pseudo`).
    #[test]
    fn script_replay_paint_worklet_images_on_inline_and_pseudo_boxes() {
        for (case, html) in [
            ("span", "<div><span style='background-image:paint(g)'>XXX</span></div>"),
            ("before", "<style>#d::before{content:'XXX';background-image:paint(g)}</style><div id=d></div>"),
            ("first-letter", "<style>#d::first-letter{background-image:paint(g)}</style><div id=d>XXX</div>"),
        ] {
            let html = format!("<style>body{{margin:0;font:10px/1 Ahem}}*{{color:transparent}}</style>{html}");
            let script = r##"
                const code = `registerPaint('g', class { paint(ctx, size) { ctx.fillStyle = 'green'; ctx.fillRect(0, 0, size.width, size.height); } });`;
                CSS.paintWorklet.addModule(URL.createObjectURL(new Blob([code]))).then(() => takeScreenshot());
            "##;
            let (mut renderer, mut doc) = page(&format!("<html class=reftest-wait>{html}"));
            assert!(replay_scripts(&mut doc, &mut renderer, &[script.to_string()], true).is_ok(), "{case}");
            let mut pixmap = tiny_skia::Pixmap::new(200, 150).unwrap();
            renderer.render(&mut doc, &mut pixmap, 1.0);
            let p = pixmap.pixel(2, 2).unwrap();
            assert_eq!((p.red(), p.green(), p.blue()), (0, 128, 0), "{case}: the paint image under the first glyph");
        }
    }

    /// css-paint-api-1 §6.1: `drawImage` of a `CSSImageValue` input (WPT
    /// css-paint-api `paint2d-image`) draws the element's decoded image.
    #[test]
    fn script_replay_paint_context_draws_a_css_image_value() {
        // A 30x30 lime PNG. The border is transparent and `border-image-slice: 0`
        // draws nothing from the image itself; the image is still fetched.
        let lime = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAB4AAAAeCAYAAAA7MK6iAAAAJ0lEQVR42u3NQREAAAwCIPuX1hjbgyMASY+IxWKxWCwWi8VisfhvPFTDAWLFo9LWAAAAAElFTkSuQmCC";
        let html = format!("<style>body{{margin:0}}#t{{width:100px;height:100px;background-image:paint(p);\
            border:10px solid transparent;border-image-source:url(\"{lime}\");border-image-slice:0}}</style><div id=t></div>");
        let script = r##"
            const code = `registerPaint('p', class {
                static get inputProperties() { return ['border-image-source']; }
                paint(ctx, size, styleMap) { ctx.drawImage(styleMap.get('border-image-source'), 10, 10); }
            });`;
            CSS.paintWorklet.addModule(URL.createObjectURL(new Blob([code]))).then(() => takeScreenshot());
        "##;
        let (mut renderer, mut doc) = page(&format!("<html class=reftest-wait>{html}"));
        assert!(replay_scripts(&mut doc, &mut renderer, &[script.to_string()], true).is_ok());
        let mut pixmap = tiny_skia::Pixmap::new(200, 150).unwrap();
        renderer.render(&mut doc, &mut pixmap, 1.0);
        let rgb = |x: u32, y: u32| { let p = pixmap.pixel(x, y).unwrap(); (p.red(), p.green(), p.blue()) };
        assert_eq!(rgb(25, 25), (0, 255, 0), "the image at (10, 10) of the padding box");
        assert_eq!(rgb(5, 5), (255, 255, 255), "nothing outside it");
    }

    /// A worklet global scope has no window, document or page globals.
    #[test]
    fn script_replay_worklet_scope_is_isolated_from_the_page() {
        let (_, doc, _) = run("<p>x</p>", r##"
            var pageVar = 1;
            const code = `registerPaint([typeof document, typeof window, typeof pageVar, typeof Math,
                typeof devicePixelRatio].join('-'), class { paint() {} });`;
            CSS.paintWorklet.addModule(URL.createObjectURL(new Blob([code])));
        "##);
        assert!(doc.paint_definition("undefined-undefined-undefined-object-number").is_some());
    }

    #[test]
    fn script_replay_paint_worklet_runs_callback_microtasks() {
        let (mut renderer, mut doc, info) = run(
            "<html class=reftest-wait><style>body{margin:0}div{width:20px;height:10px;background:blue paint(box)}</style><div></div>",
            r##"
                const code = `registerPaint('box', class {
                    async paint(ctx, size) {
                        try {
                            await import('./paint-dependency.js');
                        } catch (error) {
                            if (error.constructor === TypeError) {
                                await Promise.resolve();
                                ctx.fillStyle = 'green';
                                ctx.fillRect(0, 0, size.width, size.height);
                            }
                        }
                    }
                });`;
                CSS.paintWorklet.addModule(URL.createObjectURL(new Blob([code])))
                    .then(() => document.documentElement.classList.remove('reftest-wait'));
            "##,
        );
        assert_eq!(info.uncaught, 0);
        let mut pixmap = Pixmap::new(200, 150).unwrap();
        renderer.render(&mut doc, &mut pixmap, 1.0);
        let pixel = pixmap.pixel(5, 5).unwrap();
        assert_eq!((pixel.red(), pixel.green(), pixel.blue()), (0, 128, 0));
    }

    #[test]
    fn script_replay_object_literals_take_computed_keys() {
        let (_, doc, _) = run("<p id=o></p>", r##"
            const name = '--prop', x = 5, k = 'b';
            const o = { a: 1, [name]: 2, ['b' + 'c']: 3, a: 4, x, m() { return 6; } };
            const d = { a: 1, [k]: 2, a: 3 };
            document.getElementById('o').textContent = Object.keys(o).join(' ') + ' ' + o['--prop'] + o.bc + o.a
                + o.x + o.m() + ' ' + Object.keys(d).join(' ') + d.a;
        "##);
        assert_eq!(text(&doc, "o"), "a --prop bc x m 23456 a b3");
        // Spread stays outside the subset, with or without computed keys.
        for source in ["const o = {...{a: 1}};", "const k = 'a'; const o = {[k]: 1, ...{b: 2}};"] {
            let (mut renderer, mut page) = page("<p>x</p>");
            assert!(replay_scripts(&mut page, &mut renderer, &[source.to_string()], true).is_err(), "{source}");
        }
    }

    #[test]
    fn script_replay_builds_and_moves_nodes() {
        let (_, doc, info) = run("<div id=a><span id=s>x</span></div><div id=b></div>", r##"
            var newNode = document.createElement("p");
            newNode.appendChild(document.createTextNode("new"));
            document.getElementById("a")
                .insertBefore(newNode, document.getElementById("s"));
            var r = document.getElementById("s");
            r.parentNode.removeChild(r);
            document.getElementById("b").appendChild(r);
            b.append("!", document.createElement("i"));
        "##);
        assert_eq!(text(&doc, "a"), "new");
        assert_eq!(text(&doc, "b"), "x!");
        let b = doc.get_element_by_id("b").unwrap();
        assert_eq!(doc.child_nodes(b).len(), 3);
        assert!(info.frames >= 1, "a frame is painted before the script");
    }

    /// `switch` with fall-through and `default`, `element.dataset` and `in`
    /// (WPT css-ruby `support/ruby-dynamic-insertion.js`, `ruby-autohide-002`).
    #[test]
    fn script_replay_switch_dataset_and_in() {
        let (_, doc, _) = run("<div id=t data-insert-at=start data-tag=b></div><div id=o></div>", r##"
            var e = document.getElementById("t"), out = "";
            switch (e.dataset.insertAt) {
                case 'end': out += "end"; break;
                case 'start': out += "start";
                case 'fall': out += "+fall"; break;
                default: out += "default";
            }
            switch (3) { case 1: out += "one"; break; default: out += ",none"; }
            out += ('tag' in e.dataset) + "," + ('text' in e.dataset);
            document.getElementById("o").textContent = out;
        "##);
        assert_eq!(text(&doc, "o"), "start+fall,nonetrue,false");
    }

    #[test]
    fn script_replay_runs_only_called_functions_and_recursion() {
        let (_, doc, _) = run("<div id=t>a</div><div id=log></div>", r##"
            function insertABlockAtBeginning() { t.textContent = "begin"; }
            function insertABlockAtEnd() { t.textContent = "end"; }
            var depth = 0;
            function flushLayout(elt) {
                elt.offsetWidth;
                depth++;
                for (var i = 0; i < elt.childNodes.length; ++i)
                    flushLayout(elt.childNodes[i]);
            }
            flushLayout(document.documentElement);
            insertABlockAtEnd()
            document.getElementById("log").textContent = depth > 3 ? `deep ${depth > 3}` : "shallow"
        "##);
        assert_eq!(text(&doc, "t"), "end", "a defined but uncalled function must not run");
        assert_eq!(text(&doc, "log"), "deep true");
    }

    #[test]
    fn script_replay_attributes_classes_styles_and_markup() {
        let (_, doc, _) = run("<div id=t class='a b'></div><div id=h></div>", r##"
            const t = document.querySelector("#t");
            t.classList.add("c");
            t.classList.remove("a");
            t.classList.toggle("b");
            t.classList.toggle("d", true);
            t.setAttribute("data-x", "1");
            t.setAttribute("title", "gone");
            t.removeAttribute("title");
            t.style.setProperty("margin-left", "5px");
            t.style.backgroundColor = "rgb(0, 128, 0)";
            t.style.cssFloat = "left";
            document.getElementById("h").innerHTML = "<b>bold</b> text";
        "##);
        let t = doc.get_element_by_id("t").unwrap();
        assert_eq!(doc.class_name(t), "c d");
        assert_eq!(doc.get_attribute(t, "data-x").as_deref(), Some("1"));
        assert!(!doc.has_attribute(t, "title"));
        assert_eq!(doc.get_style_property(t, "margin-left").as_deref(), Some("5px"));
        assert_eq!(doc.get_style_property(t, "background-color").as_deref(), Some("rgb(0, 128, 0)"));
        assert_eq!(doc.get_style_property(t, "float").as_deref(), Some("left"));
        assert_eq!(text(&doc, "h"), "bold text");
    }

    #[test]
    fn script_replay_insert_adjacent_html_places_parsed_nodes_in_order() {
        let (_, doc, _) = run("<main id=m><i id=a>a</i></main><p id=out></p>", r##"
            var a = document.getElementById("a");
            a.insertAdjacentHTML("afterend", "<b>1</b> <b>2</b>");
            a.insertAdjacentHTML("beforebegin", "<u>0</u>");
            a.insertAdjacentHTML("afterbegin", "<s>[</s>");
            a.insertAdjacentHTML("beforeend", "<s>]</s>");
        "##);
        let main = doc.get_element_by_id("m").unwrap();
        assert_eq!(doc.inner_html(main), "<u>0</u><i id=\"a\"><s>[</s>a<s>]</s></i><b>1</b> <b>2</b>");
    }

    /// A page that sets `style.animation` and waits for `animationend`: the
    /// animation starts at the next style flush, its events reach the
    /// listeners, and a later `animationDelay` edit restarts it with an
    /// `animationstart` (WPT css-animations `animation-delay-010`).
    #[test]
    fn script_replay_waits_for_events_of_a_script_started_animation() {
        let (_, doc, _) = run("<html class=reftest-wait><style>@keyframes k{from{opacity:1}to{opacity:1}}</style>\
            <div id=d>x</div><p id=out></p></html>", r##"
            var d = document.getElementById("d");
            d.style.animation = "k 1000s -999.99s";
            d.addEventListener("animationend", function() {
                out.textContent += "end;";
                d.addEventListener("animationstart", function() {
                    out.textContent += "start;";
                    d.style.animation = "none";
                });
                d.style.animationDelay = "0s";
                requestAnimationFrame(function() { document.documentElement.removeAttribute("class"); });
            });
        "##);
        assert_eq!(text(&doc, "out"), "end;start;");
    }

    /// `document.styleSheets[0].cssRules[0]` is the author's first rule: the
    /// UA sheet's `@namespace` statements in the aggregate list are skipped,
    /// so a `style` edit restyles (WPT css-pseudo `target-text-dynamic-001`).
    #[test]
    fn script_replay_first_author_rule_skips_ua_statements_and_restyles() {
        let (_, mut doc, _) = run("<style>#t{background-color:rgb(255,0,0)}</style><div id=t>a</div><p id=out></p>", r##"
            var rule = document.styleSheets[0].cssRules[0];
            out.textContent = rule.selectorText;
            rule.style.backgroundColor = "rgb(0, 128, 0)";
        "##);
        assert_eq!(text(&doc, "out"), "#t");
        let t = doc.get_element_by_id("t").unwrap();
        assert_eq!(doc.computed_style_property(t, "background-color"), "rgb(0, 128, 0)");
    }

    #[test]
    fn script_replay_closest_matches_and_svg_attr_case() {
        // WPT css-values svg-attr-case-sensitivity: `setAttribute` keeps case
        // on SVG elements, and `attr()` names are case-sensitive there.
        let (_, mut doc, info) = run("<style>.exact rect{fill:attr(myAttr type(<color>), red)}\
            .lower rect{fill:attr(myattr type(<color>), green)}</style>\
            <svg class=exact width=10 height=10><rect id=a width=10 height=10 /></svg>\
            <svg class=lower width=10 height=10><rect id=b width=10 height=10 /></svg><p id=out></p>", r##"
            for (const rect of document.querySelectorAll(".exact rect, .lower rect"))
              rect.setAttribute("myAttr", rect.closest(".exact") ? "green" : "red");
            out.textContent = String(document.getElementById("a").matches("svg rect"));
        "##);
        assert_eq!(info.uncaught, 0);
        assert_eq!(text(&doc, "out"), "true");
        for id in ["a", "b"] {
            let node = doc.get_element_by_id(id).unwrap();
            assert_eq!(doc.computed_style_property(node, "fill"), "rgb(0, 128, 0)", "#{id}");
        }
    }

    /// Module scripts (HTML §8.1.3.1, ECMA-262 §16.2): deferred after the
    /// classic scripts in document order, top-level `await`, and named,
    /// default, namespace and re-exported imports resolved against the
    /// module's own location, each module run once (WPT css-compositing
    /// `*-plus-lighter*`, css-anchor-position
    /// `anchor-scroll-composited-scrolling-006`).
    /// css-layout-api-1 §5.2: `CSS.layoutWorklet.addModule()` loads a file
    /// beside the page (with its imports) and `registerLayout` defines the
    /// layout on the document. The module base belongs to one replay: test
    /// threads are reused, so it is cleared when the replay returns.
    #[test]
    fn script_replay_layout_worklet_base_is_per_replay() {
        let root = std::env::temp_dir().join(format!("wc_replay_layout_worklet_{}", std::process::id()));
        for (name, layout) in [("a", "first"), ("b", "second")] {
            let dir = root.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("dep.js"), format!("export const NAME = '{layout}';")).unwrap();
            std::fs::write(dir.join("worklet.js"), "import { NAME } from './dep.js';\n\
                registerLayout(NAME, class {\n\
                  static get inputProperties() { return ['--x']; }\n\
                  static layoutOptions = { childDisplay: 'normal' };\n\
                  async intrinsicSizes() {}\n\
                  async layout() { return { autoBlockSize: JSON.parse('{\"a\":1,\"a\":7}').a }; }\n\
                });").unwrap();
        }
        let html = "<div id=t style='display:layout(first)'></div><script>CSS.layoutWorklet.addModule('worklet.js');</script>";
        let (mut renderer, mut doc) = page(html);
        replay_page(html, &mut doc, &mut renderer, &root.join("a"), &root, &mut Vec::new()).unwrap();
        let first = doc.layout_definition("first").expect("registered from a/worklet.js");
        assert_eq!(first.input_properties, ["--x"]);
        assert!(doc.layout_definition("second").is_none());
        let t = doc.get_element_by_id("t").unwrap();
        let (mut renderer2, mut doc2) = page(html);
        replay_page(html, &mut doc2, &mut renderer2, &root.join("b"), &root, &mut Vec::new()).unwrap();
        assert!(doc2.layout_definition("second").is_some() && doc2.layout_definition("first").is_none());
        // The layout ran through the host after the replay: autoBlockSize 7
        // (the duplicate key's last value).
        doc.update_computed_style(renderer.layout_engine());
        renderer.layout_engine().layout(&mut doc, 200.0);
        assert_eq!(doc.get_box_by_id(t).unwrap().layout.border_rect.h, 7.0);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// css-layout-api-1 §6.2: a `layout()` box laid out by a running
    /// callback runs its own callback, nested in the host, with
    /// `layoutNextFragment({data})` and the result's `data` structured-cloned
    /// between them (WPT `constraints-data`, `fragment-data`). 64 nested
    /// levels on a 2 MiB thread: the first `MAX_NESTED_LAYOUT_CALLBACKS`
    /// run their callbacks, deeper boxes fall back to flow layout.
    #[test]
    fn script_replay_layout_callbacks_nest_with_data_and_a_depth_bound() {
        const MAX_NESTED_LAYOUT_CALLBACKS: usize = 8;
        let worker = std::thread::Builder::new().stack_size(2 << 20).spawn(|| {
            let dir = std::env::temp_dir().join(format!("wc_replay_layout_nest_{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("worklet.js"), "registerLayout('nest', class {\n\
                  async intrinsicSizes() {}\n\
                  async layout(children, edges, constraints) {\n\
                    const fragments = [];\n\
                    const depth = constraints.data === null ? 0 : constraints.data.d;\n\
                    let size = 1;\n\
                    for (const child of children) {\n\
                      const f = await child.layoutNextFragment({data: {d: depth + 1}});\n\
                      f.blockOffset = 1;\n\
                      size += f.blockSize + (f.data === null || f.data.depth === depth + 1 ? 0 : 1000);\n\
                      fragments.push(f);\n\
                    }\n\
                    return {autoBlockSize: size, childFragments: fragments, data: {depth: depth}};\n\
                  }\n\
                });").unwrap();
            let mut body = String::new();
            for i in 0..64 { body.push_str(&format!("<div id=n{i} class=n>")); }
            for _ in 0..64 { body.push_str("</div>"); }
            let html = format!("<style>.n{{display:layout(nest);width:100px}}</style>{body}\
                <script>CSS.layoutWorklet.addModule('worklet.js');</script>");
            let (mut renderer, mut doc) = page(&html);
            replay_page(&html, &mut doc, &mut renderer, &dir, &dir, &mut Vec::new()).unwrap();
            doc.update_computed_style(renderer.layout_engine());
            renderer.layout_engine().layout(&mut doc, 200.0);
            let rect = |i: usize| doc.get_box_by_id(doc.get_element_by_id(&format!("n{i}")).unwrap()).unwrap().layout.border_rect;
            for i in 0..MAX_NESTED_LAYOUT_CALLBACKS - 2 {
                assert_eq!(rect(i + 1).y - rect(i).y, 1.0, "level {i} placed its child");
            }
            // Each callback got its depth from its parent and handed it back
            // (a mismatch would add 1000): 1px per callback level; the
            // flow-laid-out rest is empty. At most the bound's levels ran.
            let outer = rect(0).h;
            assert!((MAX_NESTED_LAYOUT_CALLBACKS as f32 - 1.0..=MAX_NESTED_LAYOUT_CALLBACKS as f32).contains(&outer),
                "outer {outer}");
            let _ = std::fs::remove_dir_all(&dir);
        }).unwrap();
        worker.join().unwrap();
    }

    #[test]
    fn script_replay_runs_module_scripts_deferred_with_imports() {
        let dir = std::env::temp_dir().join(format!("wc_replay_modules_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub/b.js"), "export let k = 3; export const runs = (globalThis.runs = (globalThis.runs || 0) + 1);").unwrap();
        std::fs::write(dir.join("sub/a.js"), "import { k } from './b.js';\nexport * from './b.js';\n\
            export function f(x) { return x * k; }\nexport default 5;\nexport const list = [1, 2];").unwrap();
        let html = "<p id=out></p><script type=module>\
            import five, { f, list as l } from './sub/a.js';\n\
            import * as ns from './sub/a.js';\n\
            import { k } from './sub/b.js';\n\
            out.textContent += '|m' + five + f(2) + l.length + ns.k + k + runs;\n\
            await new Promise(r => requestAnimationFrame(r));\n\
            out.textContent += '|r';\n\
            </script><script>out.textContent += 'c';</script>";
        let (mut renderer, mut doc) = page(html);
        let sources = page_script_sources(html, &dir, &dir).unwrap();
        assert!(sources[0].module.is_some() && sources[1].module.is_none());
        let info = replay_scripts_indexed(&mut doc, &mut renderer, &sources, true, &mut Vec::new()).unwrap();
        assert_eq!(text(&doc, "out"), "c|m562331|r", "module after the classic script, one run of b.js");
        assert!(info.frames >= 2);
        // `import`/`export` stay syntax errors in a classic script.
        assert!(page_script_sources("<script>import { a } from './x.js';</script>", &dir, &dir).is_ok());
        let (mut renderer, mut doc) = page("<p id=out></p>");
        assert!(replay_scripts(&mut doc, &mut renderer, &["import { a } from './x.js';".to_string()], true).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `ResizeObserver` (Resize Observer §3): the engine reports the first
    /// size at the next rendering update, the callback runs with entries,
    /// a disconnected observer reports nothing more, and an invalid box is
    /// a TypeError (WPT css-anchor-position
    /// `position-visibility-anchors-visible-dynamic-anchor-toggle`).
    #[test]
    fn script_replay_resize_observer_delivers_entries() {
        let (_, doc, _) = run("<div id=t style='width:40px;height:10px'></div><p id=out></p>", r##"
            const ro = new ResizeObserver((entries, observer) => {
                const e = entries[0];
                out.textContent += e.target.id + ':' + e.contentRect.width + 'x' + e.contentRect.height
                    + ':' + e.borderBoxSize[0].inlineSize + ':' + (observer === ro) + ';';
                t.style.width = '60px';
                if (out.textContent.length > 40) ro.disconnect();
            });
            ro.observe(t);
            let threw = false;
            try { ro.observe(t, { box: 'nope' }); } catch (e) { threw = true; }
            out.textContent = threw + ';';
            requestAnimationFrame(() => {});
        "##);
        assert_eq!(text(&doc, "out"), "true;t:40x10:40:true;t:60x10:60:true;");
    }

    /// `getBBox()` (SVG 2 §5.10.1): fill geometry in the element's user
    /// space through `Document::svg_get_bbox`, the stroke left out; a shape
    /// the script then adds from those numbers paints.
    #[test]
    fn script_replay_get_bbox_reads_svg_geometry() {
        let (_, doc, _) = run("<svg width=200 height=100><g transform='translate(5,5)'>\
            <rect id=r x=10 y=20 width=30 height=40 stroke=black stroke-width=8 /></g></svg><p id=out></p>", r##"
            const b = r.getBBox();
            out.textContent = [b.x, b.y, b.width, b.height].join(',');
        "##);
        assert_eq!(text(&doc, "out"), "10,20,30,40");
    }

    /// SVG 2 §5.10.1 and WPT `SVGGraphicsElement.getBBox-09`: the stroke
    /// option includes stroke geometry while the default stays fill-only.
    #[test]
    fn script_replay_get_bbox_stroke_option_includes_stroke_shape() {
        let (_, doc, _) = run("<svg width=100 height=80><line id=l x1=10 y1=20 x2=50 y2=20 stroke=red stroke-width=4 /></svg><p id=out></p>", r##"
            const a = l.getBBox();
            const b = l.getBBox({stroke: true});
            out.textContent = [a.x, a.y, a.width, a.height, b.x, b.y, b.width, b.height].join(',');
        "##);
        assert_eq!(text(&doc, "out"), "10,20,40,0,10,18,40,4");
    }

    /// `getBBox()` of a `<text>` follows a scripted `writing-mode` change:
    /// after `style.writingMode = "vertical-rl"` the box is the static
    /// vertical one, taller than wide (WPT svg `writing-mode-dynamic-change`;
    /// Chrome 102×22 before, 22×86 after and for the static ref).
    #[test]
    fn script_replay_get_bbox_follows_dynamic_writing_mode() {
        let markup = "<svg width=200 height=150><text id=t y=0 x=50 font-size=16>abcdefgh</text>\
            <text id=u y=0 x=50 font-size=16 writing-mode=vertical-rl>abcdefgh</text></svg><p id=out></p>";
        let (_, doc, _) = run(markup, r##"
            const t = document.getElementById("t");
            const h = t.getBBox();
            t.style.writingMode = "vertical-rl";
            const v = t.getBBox();
            const s = document.getElementById("u").getBBox();
            out.textContent = [h.width, h.height, v.width, v.height, s.width, s.height].join(",");
        "##);
        let n: Vec<f64> = text(&doc, "out").split(',').map(|x| x.parse().unwrap()).collect();
        assert!(n[0] > n[1], "horizontal text is wider than tall: {n:?}");
        assert!(n[3] > n[2], "vertical text is taller than wide: {n:?}");
        assert!((n[2] - n[4]).abs() < 0.5 && (n[3] - n[5]).abs() < 0.5, "dynamic equals static: {n:?}");
    }

    #[test]
    fn script_replay_const_assignment_is_a_catchable_type_error() {
        let (_, doc, _) = run("<p id=out></p>", r#"
            const value = 2;
            try { value++; }
            catch (error) { out.textContent = error.name + " " + value; }
        "#);
        assert_eq!(text(&doc, "out"), "TypeError 2");
    }

    /// WPT's `testdriver.js`, `testdriver-actions.js` and
    /// `testdriver-vendor.js` parse (they were SCRIPT-UNSUPPORTED with
    /// "expected `,`, found `subscribe`" in 10 css reftests).
    #[test]
    fn script_replay_parses_testdriver_support_files() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt/resources");
        for name in ["testdriver.js", "testdriver-actions.js", "testdriver-vendor.js"] {
            let Ok(source) = std::fs::read_to_string(root.join(name)) else { continue };
            baby_js::compile_ecmascript(&source, baby_js::SourceKind::Script, None).unwrap_or_else(|e| panic!("{name}: {e}"));
        }
    }

    /// WPT's `common/reftest-wait.js` runs as script, so its helpers
    /// besides the native `takeScreenshot` exist: a failed `failIfNot`
    /// shows "Precondition Failed" and ends the wait (never a silent pass),
    /// and `failOnError` reports unless only a mismatch reference is linked.
    #[test]
    fn script_replay_runs_reftest_wait_helpers() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt/common/reftest-wait.js");
        let Ok(helpers) = std::fs::read_to_string(path) else { return };
        let replay = |html: &str, script: &str| {
            let (mut renderer, mut doc) = page(html);
            replay_scripts(&mut doc, &mut renderer, &[helpers.clone(), script.to_string()], true).unwrap();
            let root = doc.document_element().unwrap();
            let waits = doc.class_list_contains(root, "reftest-wait");
            (doc.text_content(root), waits)
        };
        let (text, waits) = replay("<html class=reftest-wait><p id=o></p>",
            "if (failIfNot(true, 'never')) o.textContent = 'ok'; takeScreenshot();");
        assert_eq!((text.trim(), waits), ("ok", false));
        let (text, waits) = replay("<html class=reftest-wait><body><p id=o>content</p>",
            "failIfNot(document.getElementById('nope'), 'Missing feature');");
        assert_eq!((text.trim(), waits), ("Precondition Failed: Missing feature", false));
        let matching = "<html class=reftest-wait><link rel=match href=r.html><body><p>x</p>";
        let (text, waits) = replay(matching, "reftestStep(() => { throw { message: 'boom' }; })();");
        assert!(text.contains("Uncaught exception: boom") && !waits, "{text}");
        let (text, waits) = replay(matching, "reftestPromise(() => { throw { message: 'sync' }; });");
        assert!(text.contains("Uncaught exception: sync") && !waits, "{text}");
        let (text, waits) = replay(matching, "const r = reftestStep((a, b) => a + b)(2, 3); document.body.textContent = r;");
        assert_eq!((text.trim(), waits), ("5", true));
        let (text, waits) = replay("<html class=reftest-wait><link rel=mismatch href=r.html><body><p>x</p>",
            "failOnError({ message: 'quiet' });");
        assert_eq!((text.trim(), waits), ("x", true));
    }

    /// HTML §4.8.5: an `<iframe>` whose document the probe could not load
    /// (here: no source) still has its initial `about:blank` document, so
    /// `contentWindow.document` answers instead of bailing (selectors
    /// `focus-within-013`).
    #[test]
    fn script_replay_unloaded_iframe_has_initial_blank_document() {
        let (_, doc, _) = run("<iframe id=f width=100 height=50></iframe><p id=out></p>", r##"
            const f = document.getElementById("f");
            const d = f.contentWindow.document;
            out.textContent = [d.documentElement.classList.contains("reftest-wait"),
                f.contentDocument.body.childNodes.length].join(",");
        "##);
        assert_eq!(text(&doc, "out"), "false,0");
    }

    /// HTML §4.13.4/§4.13.5: `customElements.define` upgrades the parsed
    /// elements through the engine registry. The class constructor runs
    /// with the element as `this` after `super()`, and an attribute it sets
    /// reaches the cascade. `:defined` flips on define, and a class method
    /// is callable on the element.
    #[test]
    fn script_replay_custom_element_upgrade_runs_constructor() {
        let (_, mut doc, _) = run("<style>my-el{color:rgb(255,0,0)} my-el:defined{color:rgb(0,0,255)}\
            my-el[ok]{background-color:rgb(0,128,0)}</style><my-el id=e>x</my-el><p id=out></p>", r##"
            const before = e.matches(":defined");
            class Base extends HTMLElement {
                constructor() { super(); this.setAttribute("ok", ""); }
                label() { return "base"; }
            }
            class MyEl extends Base {
                constructor() { super(); out.textContent += "ctor:" + this.hasAttribute("ok") + ";"; }
                label() { return "my"; }
            }
            out.textContent = before + ";";
            customElements.define("my-el", MyEl);
            out.textContent += e.matches(":defined") + ";" + e.label() + ";" + (customElements.get("my-el") === MyEl)
                + ";" + typeof MyEl + ";" + MyEl.name;
        "##);
        assert_eq!(text(&doc, "out"), "false;ctor:true;true;my;true;function;MyEl");
        let e = doc.get_element_by_id("e").unwrap();
        assert_eq!(doc.computed_style_property(e, "color"), "rgb(0, 0, 255)");
        assert_eq!(doc.computed_style_property(e, "background-color"), "rgb(0, 128, 0)");
    }

    /// Reactions run in order at the end of the DOM call that caused them
    /// ([CEReactions]). Each element is constructed and then connected, in
    /// tree order. An element its constructor builds inside a shadow tree is
    /// upgraded inside that call. A later define reaches elements inside
    /// shadow trees (shadow-including order).
    #[test]
    fn script_replay_custom_element_reaction_order() {
        let (_, doc, _) = run("<a-b id=one><a-b id=two></a-b></a-b><c-d id=three></c-d><p id=out></p>", r##"
            const log = (s) => { out.textContent += s + " "; };
            customElements.define("a-b", class extends HTMLElement {
                constructor() { super(); log("ctor:" + this.id); }
                connectedCallback() { log("conn:" + this.id); }
            });
            customElements.define("c-d", class extends HTMLElement {
                constructor() {
                    super();
                    log("ctor:" + this.id);
                    this.attachShadow({ mode: "closed" }).innerHTML = "<e-f id=inner></e-f>";
                    log("after-inner");
                }
                connectedCallback() { log("conn:" + this.id); }
            });
            customElements.define("e-f", class extends HTMLElement {
                connectedCallback() { log("conn:" + this.id); }
            });
            const made = document.createElement("a-b");
            made.id = "made";
            log("created");
            document.body.appendChild(made);
            log("done");
        "##);
        assert_eq!(text(&doc, "out").trim(), "ctor:one conn:one ctor:two conn:two ctor:three after-inner conn:three \
            conn:inner ctor: created conn:made done");
    }

    /// Static setters, ordinary `in` on class instances, host-object
    /// `instanceof` and fields on custom elements report SCRIPT-UNSUPPORTED.
    #[test]
    fn script_replay_unsupported_class_features_bail() {
        for script in ["class A { static set x(v) { } }",
            "class A { x = 1; }; 'x' in new A();",
            "class A {}; document.body instanceof A;",
            "class E extends HTMLElement { x = 1; }; customElements.define('x-e', E); document.body.appendChild(document.createElement('x-e'));"] {
            let (mut renderer, mut doc) = page("<p>x</p>");
            assert!(replay_scripts(&mut doc, &mut renderer, &[script.to_string()], true).is_err(), "{script}");
        }
        // ECMA-262 §15.8 AsyncMethod is in the subset: it returns a promise.
        let (_, doc, _) = run("<p id=out></p>", "class A { async m(x) { return x + 1; } static async s() { return 5; } }\n\
            new A().m(1).then(v => A.s().then(w => out.textContent = v + ',' + w));");
        assert_eq!(text(&doc, "out"), "2,5");
    }

    /// `CSS.registerProperty()` registers through the engine: the property
    /// then has its initial value and inheritance, wins over an `@property`
    /// rule of the same name, and an invalid or repeated registration
    /// throws (css-properties-values-api-1 §3.1).
    #[test]
    fn script_replay_register_property() {
        let (_, doc, _) = run("<style>@property --w { syntax: '<length>'; inherits: true; initial-value: 7px }\
            #t { width: var(--w); height: var(--h); }</style><div id=p><div id=t></div></div><p id=out></p>", r##"
            CSS.registerProperty({ name: "--w", syntax: "<length>", inherits: false, initialValue: "30px" });
            CSS.registerProperty({ name: "--h", syntax: "<length>", inherits: false, initialValue: "12px" });
            const errs = [];
            try { CSS.registerProperty({ name: "--h", syntax: "<length>", inherits: false, initialValue: "1px" }); } catch (e) { errs.push("dup"); }
            try { CSS.registerProperty({ name: "--bad", syntax: "<length>", inherits: false, initialValue: "red" }); } catch (e) { errs.push("bad"); }
            try { CSS.registerProperty({ name: "--x", syntax: "<length>", inherits: false }); } catch (e) { errs.push("noinit"); }
            CSS.registerProperty({ name: "--any", inherits: true });
            out.textContent = errs.join(",") + ";" + getComputedStyle(t).getPropertyValue("--h");
        "##);
        assert_eq!(text(&doc, "out"), "dup,bad,noinit;12px");
        let t = doc.get_element_by_id("t").unwrap();
        assert_eq!(doc.computed_style_property_current(t, "width"), "30px", "the script registration wins over @property");
        assert_eq!(doc.computed_style_property_current(t, "height"), "12px");
    }

    /// SVG DOM reflections: `viewBox.baseVal` reads and writes the
    /// attribute (svg `viewBox-baseVal-change-invalid`), a transform list's
    /// `length` counts the attribute's functions and `clear()` empties it
    /// (svg `pattern-transform-clear`, css-transforms
    /// `css-transforms-transformlist`); `animVal` is read-only.
    #[test]
    fn script_replay_svg_view_box_and_transform_lists() {
        let (_, doc, _) = run("<svg id=s viewBox='0 0 50 50' width=100 height=100><defs><pattern id=p patternTransform='rotate(45) scale(2)'/></defs>\
            <rect id=r width=10 height=10/></svg><p id=out></p>", r##"
            const vb = s.viewBox.baseVal;
            const before = [vb.x, vb.y, vb.width, vb.height].join(",");
            vb.width = -100;
            const errs = [];
            try { s.viewBox.animVal.x = 3; } catch (e) { errs.push("anim"); }
            const pt = document.getElementById("p").patternTransform;
            const n = pt.baseVal.length;
            pt.baseVal.clear();
            out.textContent = before + ";" + s.getAttribute("viewBox") + ";" + n + ";" + pt.baseVal.numberOfItems + ";"
              + r.transform.baseVal.length + ";" + errs.join(",") + ";" + "[" + document.getElementById("p").getAttribute("patternTransform") + "]";
        "##);
        assert_eq!(text(&doc, "out"), "0,0,50,50;0 0 -100 50;2;0;0;anim;[null]");
        for script in ["s2.viewBox.baseVal.x", "s2.transform.baseVal.getItem(0)"] {
            let (mut renderer, mut doc) = page("<svg id=s2 transform='rotate(4)'></svg>");
            let script = format!("const v = {script};");
            assert!(replay_scripts(&mut doc, &mut renderer, &[script.clone()], true).is_err(), "{script}");
        }
    }

    /// `Math.random()` is deterministic (a fixed seed), in [0, 1), and does
    /// not repeat over a short run.
    /// Promise jobs run in ECMA-262 §27.2 order: each `then` queues its
    /// reaction when its promise settles, so two chains interleave.
    #[test]
    fn script_replay_promise_job_order() {
        let (_, doc, info) = run("<p id=out></p>", r##"
            const log = [];
            Promise.resolve().then(() => log.push('a')).then(() => log.push('b'));
            Promise.resolve().then(() => log.push('c')).then(() => log.push('d'));
            Promise.reject('r').then(() => log.push('no'), (r) => log.push('then2 ' + r));
            Promise.reject('s').catch((r) => log.push('catch ' + r)).finally(() => log.push('fin'));
            queueMicrotask(() => log.push('micro'));
            setTimeout(() => { out.textContent = log.join(','); }, 0);
        "##);
        assert_eq!(text(&doc, "out"), "a,c,then2 r,catch s,micro,b,d,fin");
        assert_eq!(info.uncaught, 0);
    }

    /// `element.title` reflects the attribute; `Promise.withResolvers()`
    /// (§27.2.4.8); `arr[0]()` calls the element.
    #[test]
    fn script_replay_title_with_resolvers_and_array_element_call() {
        let (_, doc, info) = run("<p id=out></p>", r##"
            const log = [out.title];
            out.title = 'hi';
            log.push(out.title, out.getAttribute('title'));
            const r = Promise.withResolvers();
            r.promise.then((v) => { log.push('r' + v); out.textContent = log.join(','); });
            const fns = [() => 'zero'];
            log.push(out.getAttributeNames().join('|'));
            log.push(fns[0]());
            r.resolve(5);
        "##);
        assert_eq!(text(&doc, "out"), ",hi,hi,id|title,zero,r5");
        assert_eq!(info.uncaught, 0);
    }

    #[test]
    fn script_replay_element_names_preserve_foreign_namespace_and_prefix() {
        let markup = r#"<p id=out></p><svg><linearGradient id="parsed"/></svg>"#;
        let (_, doc, info) = run(markup, r##"
            const svg = document.createElementNS('http://www.w3.org/2000/svg', 's:linearGradient');
            const math = document.createElementNS('http://www.w3.org/1998/Math/MathML', 'mi');
            const text = document.createTextNode('a');
            out.textContent = [out.tagName, out.localName, svg.tagName, svg.nodeName,
                svg.localName, parsed.tagName, math.tagName, text.nodeName,
                typeof text.tagName].join('|');
        "##);
        assert_eq!(text(&doc, "out"), "P|p|s:linearGradient|s:linearGradient|linearGradient|linearGradient|mi|#text|undefined");
        assert_eq!(info.uncaught, 0);
    }

    /// Rejections (ECMA-262 §27.2): a throwing executor, an async function
    /// that throws, `await` of a rejected promise, the combinators, thenable
    /// adoption, and `finally` passing a value through. An unhandled
    /// rejection does not stop the page.
    #[test]
    fn script_replay_promise_rejections() {
        let (_, doc, info) = run("<p id=out></p>", r##"
            const log = [];
            new Promise(() => { throw 'exec'; }).catch((e) => log.push(e));
            new Promise((res, rej) => { res('first'); rej('ignored'); throw 'late'; }).then((v) => log.push(v));
            async function f() { throw 'async'; }
            f().catch((e) => log.push(e));
            Promise.allSettled([1, Promise.reject(2)]).then((r) => log.push(r.map((x) => x.status + (x.value || x.reason)).join('/')));
            Promise.race([new Promise(() => {}), Promise.resolve('race')]).then((v) => log.push(v));
            Promise.any([Promise.reject(1), Promise.resolve('any')]).then((v) => log.push(v));
            Promise.any([Promise.reject(1)]).catch((e) => log.push(e.name + e.errors.length));
            Promise.all([1, Promise.reject('allrej')]).catch((e) => log.push(e));
            Promise.all([1, Promise.resolve(2)]).then((v) => log.push('all' + v.join('+')));
            Promise.resolve({ then(res) { res('thenable'); } }).then((v) => log.push(v));
            Promise.resolve('kept').finally(() => 'dropped').then((v) => log.push(v));
            Promise.reject('unhandled');
            async function g() {
              try { await Promise.reject('awaited'); } catch (e) { log.push(e); }
              setTimeout(() => { out.textContent = log.slice().sort().join(','); }, 0);
            }
            g();
        "##);
        assert_eq!(text(&doc, "out"),
            "AggregateError1,all1+2,allrej,any,async,awaited,exec,first,fulfilled1/rejected2,kept,race,thenable");
        assert_eq!(info.uncaught, 1, "the one unhandled rejection");
    }

    /// Keyed collections (ECMA-262 §24): insertion order, SameValueZero
    /// keys, live iteration, iterators, spread, `Array.from`, and weak
    /// collections that take only objects (css-borders
    /// `corner-shape/resources/render-corner-shape.js` uses `new Map`).
    #[test]
    fn script_replay_map_and_set() {
        let (_, doc, _) = run("<p id=out></p>", r##"
            const m = new Map([['a', 1], ['b', 2]]);
            m.set(NaN, 'nan').set(-0, 'zero').set('a', 3);
            const parts = [m.size, m.get('a'), m.get(NaN), m.get(0), m.has('b'), m.delete('b'), m.has('b'), m.size];
            const seen = [];
            for (const [k, v] of m) { seen.push(String(k) + '=' + v); if (k === 'a') m.set('late', 4); }
            const s = new Set([1, 2, 2, 3]);
            s.add(1);
            const it = s.values();
            const first = it.next();
            let each = '';
            m.forEach((v, k) => { each += k; });
            const w = new WeakMap();
            const key = {};
            w.set(key, 'w');
            let threw = false;
            try { w.set('str', 1); } catch (e) { threw = e.name; }
            out.textContent = [parts.join(' '), seen.join(' '), [...s].join(''), s.size, first.value, first.done,
              Array.from(m.keys()).length, [...m.entries()][0].join(':'), each, w.get(key), w.has({}), threw,
              typeof Map, String(new Set())].join('|');
        "##);
        assert_eq!(text(&doc, "out"),
            "4 3 nan zero true true false 3|a=3 NaN=nan 0=zero late=4|123|3|1|false|4|a:3|aNaN0late|w|false|TypeError|function|[object Set]");
    }

    /// `Function.prototype.bind` (ECMA-262 §20.2.3.2): bound `this` and
    /// leading arguments; a bound function binds again.
    #[test]
    fn script_replay_function_bind() {
        let (_, doc, _) = run("<p id=out></p>", r##"
            function f(a, b, c) { return this.k + a + b + c; }
            const g = f.bind({ k: 'K' }, 1);
            const h = g.bind(null, 2);
            out.textContent = [g(2, 3), h(3), typeof g].join(' ');
        "##);
        assert_eq!(text(&doc, "out"), "K123 K123 function");
    }

    /// `document.fonts` is setlike (css-font-loading-3 §5): `size`,
    /// `keys()`/`values()`/`entries()` iterators, `forEach`; a CSS-connected
    /// face cannot be deleted (§5.1 step 1).
    #[test]
    fn script_replay_font_face_set_iteration() {
        let (_, doc, _) = run("<style>@font-face{font-family:A;src:local(x)}@font-face{font-family:B;src:local(y)}</style><p id=out></p>", r##"
            const fonts = document.fonts;
            const first = fonts.keys().next().value;
            const names = [];
            fonts.forEach((f) => names.push(f.family));
            out.textContent = [fonts.size, first.family, fonts.delete(first), fonts.size, names.join(''),
              [...fonts.entries()].length].join(' ');
        "##);
        assert_eq!(text(&doc, "out"), "2 A false 2 AB 2");
    }

    /// `splice` (ECMA-262 §23.1.3.31), `Object.fromEntries` (§20.1.2.7)
    /// and `URLSearchParams` iteration (URL §6.2).
    #[test]
    fn script_replay_splice_from_entries_and_params_iteration() {
        let (_, doc, _) = run("<p id=out></p>", r##"
            const xs = [1, 2, 3, 4, 5];
            const removed = xs.splice(1, 2, 'a', 'b', 'c');
            const tail = xs.splice(-2);
            const params = new URLSearchParams('w=10&h=20');
            const o = Object.fromEntries(params.entries());
            out.textContent = [removed.join(''), tail.join(''), xs.join(''), o.w + o.h, [...params.keys()].join('')].join(' ');
        "##);
        assert_eq!(text(&doc, "out"), "23 45 1abc 1020 wh");
    }

    /// Typed OM values (css-typed-om-1 §4.3, serialization §6.7) set
    /// through `attributeStyleMap` reach the engine's inline style.
    #[test]
    fn script_replay_typed_om_factories_and_attribute_style_map() {
        let (_, doc, info) = run("<div id=t style='font-size:10px'></div><p id=out></p>", r##"
            const w = new CSSMathMax(CSS.em(10), CSS.px(90));
            t.attributeStyleMap.set('width', w);
            const angle = new CSSMathSum(CSS.deg(45), CSS.turn(0.125));
            t.attributeStyleMap.set('transform', new CSSTransformValue([new CSSRotate(angle)]));
            let threw = '';
            try { t.attributeStyleMap.set('width', CSS.deg(1)); } catch (e) { threw = e.name; }
            out.textContent = [w.toString(), String(new CSSMathClamp(CSS.px(90), CSS.em(10), CSS.px(110))),
              String(CSS.percent(50)), String(new CSSMathProduct(2, new CSSMathSum(CSS.px(1), CSS.px(2)))),
              threw, t.attributeStyleMap.has('width'), t.attributeStyleMap.has('height')].join('|');
        "##);
        assert_eq!(text(&doc, "out"), "max(10em, 90px)|clamp(90px, 10em, 110px)|50%|calc(2 * (1px + 2px))|\
            TypeError|true|false");
        assert_eq!(info.uncaught, 0);
        let t = doc.get_element_by_id("t").unwrap();
        assert_eq!(doc.get_node(t).unwrap().layout.border_rect.w, 100.0);
    }

    #[test]
    fn script_replay_svg_point_at_length_is_detached_and_checks_receiver() {
        let (_, doc, info) = run(r#"<p id=out></p><svg><path id="shape" display="none"
            d="M20 70H100V100" pathLength="440"/><path id="empty"/></svg>"#, r#"
            const shape = document.getElementById("shape");
            const result = shape.getPointAtLength(90);
            const original = result.toJSON();
            result.x = "3";
            const next = shape.getPointAtLength(90);
            shape.setAttribute("d", "M1 2H11");
            const changed = shape.getPointAtLength(90);
            const point = DOMPoint.fromPoint({ x: 7 });
            const readonly = DOMPointReadOnly.fromPoint(point);
            const errors = [];
            for (const query of [
                () => shape.getPointAtLength(),
                () => shape.getPointAtLength(Infinity),
                () => SVGGeometryElement.prototype.getPointAtLength.call(document.body, 1),
                () => document.getElementById("empty").getPointAtLength(0)
            ]) {
                try { query(); } catch (error) { errors.push(error.name); }
            }
            document.getElementById("out").textContent = [
                shape instanceof SVGGeometryElement, shape instanceof SVGGraphicsElement,
                result instanceof DOMPoint, result instanceof DOMPointReadOnly,
                JSON.stringify(original), result.x, next.x, next !== result,
                changed.x, changed.y, readonly.x, readonly.w, errors.join(",")
            ].join("|");
        "#);
        assert_eq!(info.uncaught, 0);
        assert_eq!(text(&doc, "out"), concat!(
            r#"true|true|true|true|{"x":100,"y":80,"z":0,"w":1}|3|100|true|11|2|7|1|"#,
            "TypeError,TypeError,TypeError,InvalidStateError"));
    }

    #[test]
    fn script_replay_svg_rect_boundaries_return_detached_domrect_objects() {
        let (_, doc, info) = run(r#"<p id=out></p><svg id="svg"><rect id="shape" x="5" y="8"
            width="40" height="20"/></svg>"#, r#"
            const svg = document.getElementById("svg");
            const shape = document.getElementById("shape");
            const coordinates = svg.createSVGRect();
            const box = shape.getBBox();
            const client = shape.getBoundingClientRect();
            const other = document.getElementById("out");
            coordinates.x = "10";
            coordinates.width = -4;
            box.width = 99;
            client.height = 99;
            other.textContent = [
                coordinates instanceof DOMRect, box instanceof DOMRect, client instanceof DOMRectReadOnly,
                coordinates.x, coordinates.left, coordinates.right,
                box.left, box.top, box.width, shape.getBBox().width,
                client.height, shape.getBoundingClientRect().height,
                svg.createSVGRect() !== coordinates, shape.getBBox() !== box,
                Number.isNaN(DOMRect.fromRect({width: NaN}).left),
                other.getBoundingClientRect() instanceof DOMRect,
                typeof other.createSVGRect
            ].join("|");
        "#);
        assert_eq!(info.uncaught, 0);
        assert_eq!(text(&doc, "out"), "true|true|true|10|6|10|5|8|99|40|99|20|true|true|true|true|undefined");
    }

    /// Geometry values (geometry-1 §2, §4): defaults, derived rectangle
    /// edges for negative sizes, mutability, `fromRect`, `toJSON`.
    #[test]
    fn script_replay_dom_point_and_rect() {
        let (_, doc, _) = run("<p id=out></p>", r##"
            const p = new DOMPoint(1, 2);
            p.x = 5;
            const ro = new DOMPointReadOnly(3);
            ro.x = 9;
            const r = new DOMRect(10, 20, -4, 6);
            r.width = -6;
            const f = DOMRect.fromRect({ x: 1, width: 2 });
            out.textContent = [p.x, p.y, p.z, p.w, ro.x, ro.y, r.left, r.right, r.top, r.bottom,
              f.x, f.y, f.width, f.height, JSON.stringify(new DOMRectReadOnly(1, 2, 3, 4).toJSON())].join(' ');
        "##);
        assert_eq!(text(&doc, "out"),
            r#"5 2 0 1 3 0 4 10 20 26 1 0 2 0 {"x":1,"y":2,"width":3,"height":4,"top":2,"right":4,"bottom":6,"left":1}"#);
    }

    #[test]
    fn script_replay_math_random_is_seeded() {
        let script = "const v = []; for (let i = 0; i < 50; i++) v.push(Math.random()); \
            out.textContent = v.every((x) => x >= 0 && x < 1) + ';' + v.filter((x, i) => v.indexOf(x) === i).length + ';' + v[0];";
        let (_, first, _) = run("<p id=out></p>", script);
        let (_, second, _) = run("<p id=out></p>", script);
        let text1 = text(&first, "out");
        assert!(text1.starts_with("true;50;"), "{text1}");
        assert_eq!(text1, text(&second, "out"));
    }

    /// Plain class instances (ECMA-262 §15.7): `new` runs the constructor
    /// chain; public fields initialize before a base constructor's body and
    /// right after `super()` in a derived one; methods come from the class
    /// chain; static fields and methods live on the class; `instanceof`
    /// walks the chain (css-borders `corner-shape/resources/render-corner-shape.js`).
    #[test]
    fn script_replay_plain_class_instances_and_fields() {
        let (_, doc, _) = run("<p id=out></p>", r##"
            class V {
              x;
              y = 2;
              static count = 0;
              static origin = new V(0, 0);
              constructor(x, y) { this.x = x; if (y !== undefined) this.y = y; V.count += 1; }
              scale(s) { return new V(this.x * s, this.y * s); }
              static sum(a, b) { return new V(a.x + b.x, a.y + b.y); }
            }
            class W extends V {
              tag = "w:" + this.x;
              constructor(x) { super(x); this.after = this.tag; }
              scale(s) { return "W"; }
            }
            class Z extends V {}
            const v = new V(3).scale(2);
            const w = new W(5);
            const z = new Z(1, 1);
            out.textContent = [v.x, v.y, V.sum(v, V.origin).x, V.count, w.tag, w.after, w.y,
              w instanceof V, w instanceof W, v instanceof W, z.y, z.constructor === Z,
              Object.keys(w).join(",")].join(";");
        "##);
        assert_eq!(text(&doc, "out"), "6;4;6;6;w:5;w:5;2;true;true;false;1;true;x,y,tag,after");
    }

    /// `ctx.font` (HTML §4.12.5.1.11) reads back serialized, and
    /// `fillText` draws with it; relative sizes and `@font-face` families
    /// bail, since the canvas font cannot resolve them as a page does.
    /// css-viewport `zoom/canvas`.
    #[test]
    fn script_replay_canvas_font_and_fill_text() {
        let (mut renderer, mut doc, _) = run("<!DOCTYPE html><style>body{margin:0}</style><canvas id=c width=200 height=60></canvas>",
            "const ctx = c.getContext('2d'); ctx.font = '48px serif'; ctx.fillText(ctx.font, 0, 50); \
             c.setAttribute('data-font', ctx.font); ctx.save(); ctx.beginPath(); ctx.rect(150, 0, 10, 10); ctx.clip(); \
             ctx.fillRect(140, 0, 60, 60); ctx.restore();");
        let c = doc.get_element_by_id("c").unwrap();
        assert_eq!(doc.get_attribute(c, "data-font").as_deref(), Some("48px serif"));
        let mut pixmap = Pixmap::new(220, 80).unwrap();
        renderer.render(&mut doc, &mut pixmap, 1.0);
        let inked = (0..130).flat_map(|x| (10..55).map(move |y| (x, y)))
            .filter(|&(x, y)| pixmap.pixel(x, y).is_some_and(|p| p.red() < 128)).count();
        assert!(inked > 100, "fillText drew the font's text: {inked} dark pixels");
        let p = pixmap.pixel(155, 5).unwrap();
        assert_eq!((p.red(), p.green(), p.blue()), (0, 0, 0), "inside the clip");
        let p = pixmap.pixel(145, 30).unwrap();
        assert!(p.red() > 250, "the clip kept the fill out: {p:?}");
        for script in ["c.getContext('2d').font = '2em serif';", "c.getContext('2d').font = 'larger serif';"] {
            let (mut renderer, mut doc) = page("<canvas id=c></canvas>");
            assert!(replay_scripts(&mut doc, &mut renderer, &[script.to_string()], true).is_err(), "{script}");
        }
        let (mut renderer, mut doc) = page("<style>@font-face { font-family: Webby; src: url(x.woff) }</style><canvas id=c></canvas>");
        let script = "c.getContext('2d').font = '10px Webby, serif';".to_string();
        assert!(replay_scripts(&mut doc, &mut renderer, &[script], true).is_err());
    }

    /// CSSOM View §13.1: a script scroll that moves an element queues
    /// `scroll` and `scrollend` in the engine. The next frame's scroll steps
    /// fire them at the listeners (`addEventListener`, and the
    /// `onscrollend` handler, which a second assignment replaces). This is
    /// css-overflow `targeted-column-scroll-marker-selection-002..004`.
    #[test]
    fn script_replay_scroll_steps_fire_scroll_and_scrollend() {
        let (_, doc, _) = run("<div id=s style='overflow:auto;height:50px;width:50px'><div style='height:200px'></div></div>\
            <p id=out></p>", r##"
            s.addEventListener("scroll", (e) => { out.textContent += e.type + ";"; });
            s.onscrollend = () => { out.textContent += "old;"; };
            s.onscrollend = (e) => { out.textContent += "end:" + e.target.id + ";"; };
            s.scrollTop = 30;
            out.textContent += "set;";
            requestAnimationFrame(() => { out.textContent += "raf;"; });
        "##);
        assert_eq!(text(&doc, "out"), "set;scroll;end:s;raf;");
    }

    const TESTDRIVER: &str = "<script src='/resources/testdriver.js'></script>\
        <script src='/resources/testdriver-actions.js'></script><script src='/resources/testdriver-vendor.js'></script>";

    /// `test_driver.Actions` drives the engine's input: the pointer move
    /// hovers the element (`:hover` restyles), and the press and release
    /// make the engine dispatch pointer, mouse and click events, which reach
    /// the script's listeners in the engine's order (WebDriver §17.5;
    /// selectors `remove-hovered-element`, css-text-decor
    /// `invalidation/text-decoration-thickness`). Before, input listeners
    /// were dropped and `test_driver` was unsupported.
    #[test]
    fn script_replay_test_driver_actions_drive_engine_input() {
        let html = format!("{TESTDRIVER}<style>body{{margin:0}} #t{{width:50px;height:40px;background:red}}\
            #t:hover{{background:lime}}</style><div id=t></div><p id=out></p>");
        let (_, doc, _) = run(&html, r##"
            for (const kind of ["pointerdown", "mousedown", "pointerup", "mouseup", "click"]) {
                t.addEventListener(kind, (e) => { out.textContent += e.type + "@" + e.clientX + "," + e.clientY + ";"; });
            }
            document.addEventListener("click", (e) => { out.textContent += "doc:" + e.target.id + ";"; });
            new test_driver.Actions().pointerMove(0, 0, {origin: t}).pointerDown().pointerUp().send()
                .then(() => { out.textContent += "sent"; });
        "##);
        let out = text(&doc, "out");
        for kind in ["pointerdown@25,20;", "mousedown@25,20;", "pointerup@25,20;", "mouseup@25,20;", "click@25,20;doc:t;"] {
            assert!(out.contains(kind), "{kind} missing from {out}");
        }
        assert!(out.find("mousedown").unwrap() < out.find("mouseup").unwrap(), "{out}");
        assert!(out.ends_with("sent"), "the promise settles after the dispatch: {out}");
        let t = doc.get_element_by_id("t").unwrap();
        assert_eq!(doc.computed_style_property_current(t, "background-color"), "rgb(0, 255, 0)", "the pointer hovers #t");
    }

    /// Key actions go to the focused element, and Tab moves sequential
    /// focus as the browser does (`BrowserView::handle_key_payload`), so
    /// `focus` listeners run; `test_driver.bless` clicks its own button
    /// before running the action (css-shadow
    /// `part/interaction-with-nested-pseudo-class`, css-grid
    /// `grid-layout-stale-001`).
    #[test]
    fn script_replay_test_driver_keys_tab_focus_and_bless() {
        let html = format!("{TESTDRIVER}<input id=a><input id=b><p id=out></p>");
        let (_, doc, _) = run(&html, r##"
            a.addEventListener("keydown", (e) => { out.textContent += "key:" + e.key + ";"; });
            b.addEventListener("focus", () => { out.textContent += "focus-b;"; });
            test_driver.bless("focus a", () => { a.focus(); out.textContent += "blessed;"; return "r"; })
                .then((v) => {
                    out.textContent += v + ";";
                    return new test_driver.Actions().keyDown("x").keyUp("x").keyDown("").keyUp("").send();
                })
                .then(() => { out.textContent += document.activeElement.id + ";" + document.querySelectorAll("button").length; });
        "##);
        // Chrome: Tab's keydown goes to the focused input before focus moves.
        assert_eq!(text(&doc, "out"), "blessed;r;key:x;key:Tab;focus-b;b;0");
        let a = doc.get_element_by_id("a").unwrap();
        assert_eq!(doc.value(a), "x", "the key reached the focused input through the engine's editing defaults");
    }

    /// A listener that cancels or stops a dispatched input event cannot be
    /// honoured (the default action ran first): the replay bails instead of
    /// ignoring the call. A pointer move outside the viewport is WebDriver's
    /// "move target out of bounds", also a bail.
    #[test]
    fn script_replay_test_driver_unsupported_cases_bail() {
        let html = format!("{TESTDRIVER}<div id=t style='width:50px;height:50px'></div>");
        for script in [
            "t.addEventListener('click', (e) => e.preventDefault()); new test_driver.Actions().pointerMove(20, 20).pointerDown().pointerUp().send();",
            "new test_driver.Actions().pointerMove(5000, 5).send();",
            "new test_driver.Actions().pointerMove(5, 5, {origin: t, button: 1, tiltX: 3}).send();",
        ] {
            let (mut renderer, mut doc) = page(&html);
            assert!(replay_scripts(&mut doc, &mut renderer, &[script.to_string()], true).is_err(), "{script}");
        }
        // Without testdriver.js on the page there is no `test_driver`.
        let (mut renderer, mut doc) = page("<div id=t></div><script src=other.js></script>");
        let r = replay_scripts(&mut doc, &mut renderer, &["try { test_driver.click(t) } catch (e) { t.id = 'thrown' }".to_string()], true);
        assert!(r.is_ok() && doc.get_element_by_id("thrown").is_some());
    }

    /// `new CSSStyleSheet()` and `shadowRoot.adoptedStyleSheets` go to the
    /// engine's constructed sheets: assignment replaces the set, `push()`
    /// adds to it, a later `insertRule` restyles, and adopting a sheet that
    /// was not constructed throws NotAllowedError (CSSOM §6.1).
    #[test]
    fn script_replay_constructed_sheets_and_adopted_style_sheets() {
        let (_, doc, _) = run("<div id=h></div><style id=st>p{}</style><p id=out></p>", r##"
            const root = h.attachShadow({mode: "open"});
            root.innerHTML = "<span id=s>x</span>";
            const a = new CSSStyleSheet();
            a.replaceSync("span { color: rgb(255, 0, 0) }");
            const b = new CSSStyleSheet();
            root.adoptedStyleSheets = [a];
            root.adoptedStyleSheets = [b];
            root.adoptedStyleSheets.push(b);
            b.insertRule("span { letter-spacing: 4px }");
            out.textContent = root.adoptedStyleSheets.length + ";" + b.cssRules.length + ";"
                + (root.adoptedStyleSheets[0] === b) + ";";
            try { root.adoptedStyleSheets = [st.sheet]; } catch (e) { out.textContent += "threw"; }
        "##);
        assert_eq!(text(&doc, "out"), "2;1;true;threw");
        let host = doc.get_element_by_id("h").unwrap();
        let span = doc.shadow_query_selector(host, "span").unwrap();
        assert_ne!(doc.computed_style_property_current(span, "color"), "rgb(255, 0, 0)", "the replaced sheet still applies");
        assert_eq!(doc.computed_style_property_current(span, "letter-spacing"), "4px");
    }

    /// `document.adoptedStyleSheets` reads and writes the document's list
    /// of constructed sheet ids; adopted sheets cascade after the
    /// document's own (CSSOM §6.1), and an edit to one restyles the page.
    #[test]
    fn script_replay_document_adopted_style_sheets() {
        let (_, doc, _) = run("<style id=st>#t { color: rgb(255, 0, 0) }</style><p id=t>x</p><p id=out></p>", r##"
            const a = new CSSStyleSheet();
            a.replaceSync("#t { color: rgb(0, 128, 0) }");
            document.adoptedStyleSheets = [a];
            const b = new CSSStyleSheet();
            document.adoptedStyleSheets.push(b);
            b.insertRule("#t { letter-spacing: 4px }");
            out.textContent = document.adoptedStyleSheets.length + ";"
                + (document.adoptedStyleSheets[1] === b) + ";" + document.styleSheets.length + ";";
            try { document.adoptedStyleSheets = [st.sheet]; } catch (e) { out.textContent += "threw"; }
        "##);
        assert_eq!(text(&doc, "out"), "2;true;1;threw");
        let t = doc.get_element_by_id("t").unwrap();
        assert_eq!(doc.computed_style_property_current(t, "color"), "rgb(0, 128, 0)");
        assert_eq!(doc.computed_style_property_current(t, "letter-spacing"), "4px");
    }

    /// `input.indeterminate` drives `:indeterminate`; `table.tFoot = x`
    /// moves the tfoot to the table's end (HTML §4.9.1) and a non-tfoot
    /// throws; a readonly attribute write is ignored in a sloppy script.
    #[test]
    fn script_replay_indeterminate_table_sections_and_readonly_writes() {
        let (_, doc, _) = run("<style>input:indeterminate{width:77px}</style><input type=checkbox id=c>            <table id=t><tbody id=b></tbody></table><div id=f><table><tfoot id=tf></tfoot></table></div><p id=out></p>", r##"
            c.indeterminate = true;
            t.tFoot = tf;
            try { t.tFoot = b; } catch (e) { out.textContent += "threw;"; }
            const left = t.offsetLeft;
            t.offsetLeft = left + 5;
            out.textContent += c.indeterminate + ";" + (t.offsetLeft === left) + ";" + t.lastChild.id;
        "##);
        assert_eq!(text(&doc, "out"), "threw;true;true;tf");
        let c = doc.get_element_by_id("c").unwrap();
        assert_eq!(doc.computed_style_property_current(c, "width"), "77px");
        // An IDL-only flag: no content attribute appears (HTML §4.10.5.4).
        assert_eq!(doc.get_attribute(c, "indeterminate"), None);
        assert!(!doc.outer_html(c).contains("indeterminate"), "{}", doc.outer_html(c));
        let (mut renderer, mut doc) = page("<div id=t></div>");
        let strict = "'use strict'; t.offsetLeft = 3;".to_string();
        let info = replay_scripts(&mut doc, &mut renderer, &[strict], true).unwrap();
        assert_eq!(info.uncaught, 1, "a readonly write throws in strict code");
    }

    /// RegExp literals run on the replay's matcher (ECMA-262 §22.2):
    /// String replace/match/split/search, test/exec and lastIndex; an
    /// unsupported construct (lookahead) is SCRIPT-UNSUPPORTED.
    #[test]
    fn script_replay_regexp_literals_match_like_ecmascript() {
        let (_, doc, _) = run("<p id=out></p>", r##"
            const parts = "rgb(1, 2, 3)".substring(4).replace(/\s/g, "").split(",").map(parseFloat);
            const r = [];
            r.push(parts.join("|"));
            r.push("a-b_c d".replace(/[-_ ](\w)/g, "<$1>"));
            r.push("x".replace(/(y)?x/, "[$1$&$$]"));
            r.push(/^ab+c$/i.test("ABBBC"), /a.c/.test("a\nc"), /a.c/s.test("a\nc"));
            r.push("aaa".match(/a*?/)[0].length, "aaa".match(/a{2}/g).length, "abc".search(/c/));
            r.push("a1b22c".split(/\d+/).join(","), "ab".split(/(?:)/).join(","), "a,b".split(/(,)/).length);
            const g = /o/g;
            g.test("foo"); r.push(g.lastIndex); g.test("foo"); r.push(g.lastIndex); g.test("foo"); r.push(g.lastIndex);
            r.push(String(/a\/b/g), "x".match(/y/) === null, (/(a)|(b)/.exec("b"))[1] === undefined);
            out.textContent = r.join(";");
        "##);
        assert_eq!(text(&doc, "out"), "1|2|3;a<b><c><d>;[x$];true;false;true;0;1;2;a,b,c;a,b;3;2;3;0;/a\\/b/g;true;true");
        let (mut renderer, mut doc) = page("<p id=out></p>");
        let look = "out.textContent = /a(?=b)/.test('ab');".to_string();
        let err = replay_scripts(&mut doc, &mut renderer, &[look], true).unwrap_err();
        assert!(err.contains("lookaround"), "{err}");
    }

    /// `entries()`/`keys()`/`values()` iterate like the array iterators
    /// (css-ui `transparent-accent-color-001`: `for (const [i, c] of
    /// list.entries())`).
    #[test]
    fn script_replay_array_iterators_in_for_of() {
        let (_, doc, _) = run("<p class=c>a</p><p class=c>b</p><p id=out></p>", r##"
            const r = [];
            for (const [i, p] of document.querySelectorAll(".c").entries()) r.push(i + p.textContent);
            r.push([...["x", "y"].keys()].join(""), [..."pq".split("").values()].join(""));
            out.textContent = r.join(";");
        "##);
        assert_eq!(text(&doc, "out"), "0a;1b;01;pq");
    }

    /// `document.currentScript` (HTML §3.1.4) is the running classic
    /// script's element, and null once it has ended (in callbacks).
    #[test]
    fn script_replay_current_script_is_the_running_script_element() {
        let html = "<script id=s1>out.textContent += document.currentScript.id + ';'; \
            setTimeout(() => { out.textContent += document.currentScript + ';'; });</script>\
            <script id=s2>out.textContent += document.currentScript.id + ';';</script><p id=out></p>";
        let (mut renderer, mut doc) = page(html);
        let dir = Path::new(".");
        replay_page(html, &mut doc, &mut renderer, dir, dir, &mut Vec::new()).unwrap();
        assert_eq!(text(&doc, "out"), "s1;s2;null;");
        // Sources that are not the DOM's scripts: no element to answer with.
        let (mut renderer, mut doc) = page("<p id=out></p>");
        let err = replay_scripts(&mut doc, &mut renderer, &["out.textContent = document.currentScript;".into()], true).unwrap_err();
        assert!(err.contains("currentScript"), "{err}");
    }

    /// `document.elementFromPoint` (CSSOM View §5.1) hit-tests the current
    /// layout: a box moved by script is found at its new place; outside the
    /// viewport gives null.
    #[test]
    fn script_replay_element_from_point_hit_tests_layout() {
        let (_, doc, _) = run("<style>body{margin:0}</style><div id=a style='width:40px;height:40px'></div>\
            <div id=b style='width:40px;height:40px'></div><p id=out></p>", r##"
            const first = document.elementFromPoint(10, 50).id;
            a.style.height = "80px";
            const second = document.elementFromPoint(10, 50).id;
            out.textContent = first + "," + second + "," + document.elementFromPoint(5000, 5);
        "##);
        assert_eq!(text(&doc, "out"), "b,a,null");
    }

    /// Small bindings over engine state: `input.checked` is checkedness and
    /// leaves the attribute alone, `document.dir` sets the root's `dir`,
    /// `style.media` re-evaluates the sheet, and `CSS.supports` uses the
    /// @supports evaluator. Also `toReversed()`.
    #[test]
    fn script_replay_checked_dir_media_supports_bindings() {
        let (_, mut doc, _) = run("<style id=st>#t{color:rgb(0,128,0)}</style><input id=c type=checkbox>\
            <div id=t>x</div><p id=out></p>", r##"
            c.checked = true;
            st.media = "print";
            document.dir = "rtl";
            out.textContent = [c.checked, c.hasAttribute("checked"), st.media, document.documentElement.getAttribute("dir"),
                CSS.supports("display", "grid"), CSS.supports("display: nonsense"), CSS.supports("(color: red) and (top: 0)"),
                CSS.supports("color: red"), [1, 2, 3].toReversed().join("")].join(",");
        "##);
        assert_eq!(text(&doc, "out"), "true,false,print,rtl,true,false,true,true,321");
        let c = doc.get_element_by_id("c").unwrap();
        assert!(doc.matches(c, ":checked"));
        let t = doc.get_element_by_id("t").unwrap();
        assert_eq!(doc.computed_style_property(t, "color"), "rgb(0, 0, 0)");
    }

    /// `style.disabled` (HTML §4.2.6) and `sheet.disabled` (cssom-1 §6.1)
    /// set the sheet's disabled flag in the engine; the sheet stays in
    /// `document.styleSheets` (WPT CSS2 `table-anonymous-objects-015`).
    #[test]
    fn script_replay_style_and_sheet_disabled_flag() {
        let (_, mut doc, _) = run("<style id=s>#t{color:rgb(255,0,0)}</style><style>#u{color:rgb(0,0,255)}</style>\
            <div id=t>a</div><div id=u>b</div><p id=out></p>", r##"
            var s = document.getElementById("s");
            var before = s.disabled;
            s.disabled = true;
            document.styleSheets[1].disabled = true;
            document.styleSheets[1].disabled = false;
            out.textContent = before + "|" + s.disabled + "|" + document.styleSheets[0].disabled
                + "|" + document.styleSheets.length + "|" + document.styleSheets[1].disabled;
        "##);
        assert_eq!(text(&doc, "out"), "false|true|true|2|false");
        let t = doc.get_element_by_id("t").unwrap();
        assert_eq!(doc.computed_style_property(t, "color"), "rgb(0, 0, 0)");
        let u = doc.get_element_by_id("u").unwrap();
        assert_eq!(doc.computed_style_property(u, "color"), "rgb(0, 0, 255)");
    }

    /// `rule.selectorText = …` re-selects and restyles (WPT cssom
    /// `selectorText-modification-restyle-001`), `sheet.media.mediaText`
    /// re-evaluates the sheet's media (`medialist-dynamic-001`), and
    /// `replaceData` on a `<style>`'s text rebuilds it
    /// (`stylesheet-replacedata-dynamic`).
    #[test]
    fn script_replay_selector_text_media_text_and_replace_data_restyle() {
        let (_, mut doc, _) = run("<style>@namespace bogus url(http://example.com/bogus);\
            bogus|div{color:rgb(0,128,0)}</style><div id=t>a</div><p id=out></p>", r##"
            document.querySelector("style").sheet.cssRules[1].selectorText = "div";
            out.textContent = document.styleSheets[0].cssRules[1].selectorText;
        "##);
        assert_eq!(text(&doc, "out"), "div");
        let t = doc.get_element_by_id("t").unwrap();
        assert_eq!(doc.computed_style_property(t, "color"), "rgb(0, 128, 0)");

        let (_, mut doc, _) = run("<style media=all>#t{color:rgb(255,0,0)}</style><div id=t>a</div><p id=out></p>", r##"
            document.body.offsetTop;
            document.styleSheets[0].media.mediaText = "not all";
            out.textContent = document.styleSheets[0].media.mediaText;
        "##);
        assert_eq!(text(&doc, "out"), "not all");
        let t = doc.get_element_by_id("t").unwrap();
        assert_eq!(doc.computed_style_property(t, "color"), "rgb(0, 0, 0)");

        let (_, mut doc, info) = run("<style>.fail{color:rgb(0,128,0)}</style><div id=t class=pass>a</div>", r##"
            document.body.offsetTop;
            document.querySelector('style').firstChild.replaceData(1, 4, "pass");
        "##);
        assert_eq!(info.uncaught, 0);
        let t = doc.get_element_by_id("t").unwrap();
        assert_eq!(doc.computed_style_property(t, "color"), "rgb(0, 128, 0)");
    }

    /// Per-sheet `document.styleSheets` (`dom/cssom_sheets.rs`): each
    /// `<style>` is its own sheet with its own `cssRules`, `ownerNode` and
    /// `parentStyleSheet`; an `insertRule` on the second sheet applies and
    /// survives the aggregate rebuild a new `<style>` causes.
    #[test]
    fn script_replay_style_sheets_are_per_owner() {
        let (_, mut doc, info) = run("<style id=a>p{color:rgb(255,0,0)}</style><style id=b>#t{color:rgb(255,0,0)}</style>\
            <p id=t>x</p><p id=out></p>", r##"
            const b = document.getElementById('b').sheet;
            b.insertRule('#t { color: rgb(0, 128, 0) }', 1);
            out.textContent = document.styleSheets.length + '|' + b.cssRules.length + '|' + b.ownerNode.id
                + '|' + b.cssRules[1].parentStyleSheet.ownerNode.id + '|' + b.cssRules[0].type
                + '|' + document.styleSheets[0].cssRules.length;
            const s = document.createElement('style');
            s.textContent = 'i { color: blue }';
            document.head.appendChild(s);
            document.body.offsetTop;
        "##);
        assert_eq!(info.uncaught, 0);
        assert_eq!(text(&doc, "out"), "2|2|b|b|1|1");
        let t = doc.get_element_by_id("t").unwrap();
        assert_eq!(doc.computed_style_property(t, "color"), "rgb(0, 128, 0)");
    }

    /// A CSS event handler content attribute runs as a listener with
    /// `event` (HTML §8.1.8.1; WPT css-animations `nested-scale-animations`).
    #[test]
    fn script_replay_css_event_handler_attributes_run() {
        let (_, doc, _) = run("<style>@keyframes a{to{opacity:0.5}} #t{animation:a 1s}</style>\
            <div id=t onanimationstart=\"document.getElementById('out').textContent = 'started:' + event.animationName\">x</div>\
            <p id=out></p>", r##"
            requestAnimationFrame(() => requestAnimationFrame(() => {}));
        "##);
        assert_eq!(text(&doc, "out"), "started:a");
    }

    #[test]
    fn script_replay_css_animation_events_keep_view_transition_pseudo_names() {
        let html = "<html class=reftest-wait><style>\
            :root { view-transition-name: none }\
            #t { width:20px;height:20px;background:blue;view-transition-name:shared }\
            ::view-transition-group(*),::view-transition-old(*),::view-transition-new(*) { animation-duration:600s }\
            @keyframes fade { from { opacity: 0 } }\
            ::view-transition-image-pair(*) { animation:fade 600s both }\
            </style><div id=t></div><p id=out></p></html>";
        let (_, doc, _) = run(html, r##"
            let events = 0;
            document.documentElement.addEventListener("animationstart", e => {
                out.textContent += e.pseudoElement + ";";
                if (++events === 6) document.documentElement.classList.remove("reftest-wait");
            });
            document.startViewTransition();
        "##);
        let actual = text(&doc, "out");
        let mut names: Vec<_> = actual.split_terminator(';').collect();
        names.sort_unstable();
        assert_eq!(names, [
            "::view-transition-group(shared)", "::view-transition-image-pair(shared)",
            "::view-transition-new(shared)", "::view-transition-new(shared)",
            "::view-transition-old(shared)", "::view-transition-old(shared)",
        ]);
    }

    /// `getComputedStyle(element, "::first-line")` reads the pseudo-element's
    /// style (WPT css-pseudo `first-line-nested-gcs`).
    #[test]
    fn script_replay_get_computed_style_reads_pseudo_elements() {
        let (_, doc, _) = run("<style>#t::first-line{color:rgb(0,128,0)}#t::before{content:'x';color:rgb(0,0,255)}</style>\
            <div id=t>a</div><div id=out></div>", r##"
            out.textContent = getComputedStyle(t, "::first-line").color + "|" + getComputedStyle(t, "::before").color
                + "|" + getComputedStyle(t, null).display;
        "##);
        assert_eq!(text(&doc, "out"), "rgb(0, 128, 0)|rgb(0, 0, 255)|block");
    }

    /// The root's `overflow` decides whether the body's propagates to the
    /// viewport; changing it relays the body out, so the body's margins
    /// collapse with its child's as from scratch (WPT css-pseudo
    /// `first-letter-width-2`).
    #[test]
    fn script_replay_root_overflow_change_relays_out_the_body() {
        let html = "<style>html,body{overflow:scroll}p{margin:16px 0}</style><p id=p>x</p>";
        let (mut renderer, mut doc, _) = run(html, r##"
            document.body.offsetWidth;
            document.documentElement.style.overflow = "initial";
        "##);
        let mut pixmap = Pixmap::new(200, 150).unwrap();
        renderer.render(&mut doc, &mut pixmap, 1.0);
        let p = doc.get_element_by_id("p").unwrap();
        let incremental = doc.get_bounding_client_rect(p).unwrap().y;
        let (mut fresh_renderer, mut fresh) = page(
            "<html style='overflow:initial'><style>html,body{overflow:scroll}p{margin:16px 0}</style><p id=p>x</p>");
        fresh_renderer.render(&mut fresh, &mut pixmap, 1.0);
        let expected = fresh.get_bounding_client_rect(fresh.get_element_by_id("p").unwrap()).unwrap().y;
        assert!((incremental - expected).abs() < 0.5, "{incremental} {expected}");
    }

    /// CSS2 `first-letter-dynamic-001`: a `:first-letter` rule added through a
    /// `<style>` element's `textContent` recolours a letter that sits in
    /// `::before` content, after an incremental restyle and relayout.
    #[test]
    fn script_replay_added_first_letter_rule_recolours_generated_letter() {
        let simple = r##"
                document.body.offsetWidth;
                var s = document.createElement("style");
                document.getElementsByTagName("head")[0].appendChild(s);
                s.textContent = ":first-letter { color: rgb(0, 128, 0); }";
            "##;
        // The test's own sequence: hidden style elements, an `:after` border
        // rule and a `:before` counter rule alongside.
        let fuzzer = r##"
                var stylesheets = [];
                document.body.offsetWidth;
                var holder = document.getElementsByTagName("head")[0];
                for (var i = 0; i < 25; ++i) {
                    var s = document.createElementNS("http://www.w3.org/1999/xhtml", 'style');
                    s.style.display = "none";
                    holder.appendChild(s);
                    stylesheets.push(s);
                }
                stylesheets[1].textContent = "*:after { border: 3px solid green; } :first-letter { color: rgb(0, 128, 0); }";
                stylesheets[2].textContent = "*:before { counter-reset: chicken; }";
            "##;
        let quotes = "<style>span:before{content:open-quote}span:after{content:close-quote}span{quotes:'\"' '\"'}</style>\
            <p><span>Foo</span></p><p><span></span></p>";
        for (html, script) in [("<style>span:before{content:'\"'}</style><p><span>Foo</span></p>", simple),
            ("<p><span>Foo</span></p>", simple), (quotes, fuzzer)] {
            let (mut renderer, mut doc, _) = run(html, script);
            let mut pixmap = Pixmap::new(200, 150).unwrap();
            renderer.render(&mut doc, &mut pixmap, 1.0);
            let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 200.0, 150.0);
            let texts: Vec<_> = list.commands.iter().filter_map(|cmd| match cmd {
                crate::renderer::display_list::PaintCmd::Text { text, color, .. } => Some((text.clone(), *color)),
                _ => None,
            }).collect();
            let green = crate::types::Color::rgb(0, 128, 0);
            fn dump(node: &crate::types::WebCore, depth: usize) {
                eprintln!("{}{} {:?} letter={} run={:?} runs={:?}", "  ".repeat(depth), node.tag, node.text,
                    node.style.first_letter_style.is_some(), node.layout.first_letter_run(),
                    node.layout.inline_runs.iter().map(|run| (run.text_offset, run.length, run.style.text.color)).collect::<Vec<_>>());
                for child in &node.children { dump(child, depth + 1); }
            }
            if texts.first().is_none_or(|first| first.1 != green) { dump(&doc.root, 0); }
            assert!(texts.first().is_some_and(|first| first.1 == green && first.0.chars().count() == 1), "{html}: {texts:?}");
        }
    }

    #[test]
    fn script_replay_layout_reads_see_mutations() {
        let (_, doc, _) = run("<style>body{margin:0}#t{width:10px;height:10px}</style><div id=t></div><div id=out></div>", r##"
            var t = document.getElementById("t");
            var before = t.offsetWidth;
            t.style.width = "30px";
            var after = t.getBoundingClientRect().width;
            var cs = getComputedStyle(t);
            out.textContent = before + "," + after + "," + cs.width + "," + cs.getPropertyValue("height");
        "##);
        assert_eq!(text(&doc, "out"), "10,30,30px,10px");
    }

    #[test]
    fn script_replay_frames_and_reftest_wait_run_in_order() {
        let (_, doc, info) = run("<html class=reftest-wait><div id=log></div>", r##"
            var log = [];
            requestAnimationFrame(() => {
                log.push("raf1");
                requestAnimationFrame(function() {
                    log.push("raf2");
                    document.getElementById("log").textContent = log.join(" ");
                    document.documentElement.classList.remove('reftest-wait');
                    requestAnimationFrame(() => { document.getElementById("log").textContent = "too late"; });
                });
            });
            Promise.resolve().then(() => log.push("micro"));
            log.push("sync");
            window.onload = () => log.push("load");
            waitForAtLeastOneFrame().then(() => log.push("frames"));
        "##);
        assert_eq!(text(&doc, "log"), "sync micro load raf1 raf2", "the frame stops once reftest-wait is gone");
        let html = doc.document_element().unwrap();
        assert!(!doc.class_list_contains(html, "reftest-wait"));
        assert!(info.frames >= 3);
    }

    #[test]
    fn script_replay_scrolls_elements_and_window() {
        let (_, doc, info) = run(r##"<style>body{margin:0}#s{width:50px;height:50px;overflow:hidden}#s div{height:500px}
            #tall{height:2000px}</style><div id=s><div></div></div><div id=tall></div>"##, r##"
            document.getElementById("s").scrollTop = 40;
            s.scrollTo(0, 60);
            s.scrollBy({top: 5});
            window.scrollTo(0, 100);
        "##);
        let s = doc.get_element_by_id("s").unwrap();
        assert_eq!(doc.element_scroll_top(s), 65.0);
        assert_eq!(doc.scroll_y, 100.0);
        assert!(info.used_scroll);
    }

    #[test]
    fn script_replay_body_onload_and_helpers_with_closures() {
        let (mut renderer, mut doc) = page(r##"<body onload="run()"><div id=host></div><div id=out></div></body>"##);
        let script = r##"
            function span(s) { var e = document.createElement("span"); e.appendChild(document.createTextNode(s)); return e; }
            function make(prefix) { return (s) => prefix + s; }
            function run() {
                var f = make("p-");
                [1, 2, 3].forEach(function(n) { host.appendChild(span(f(n))); });
                var all = document.querySelectorAll("#host span");
                out.textContent = all.length + ":" + all[2].textContent;
            }
        "##;
        replay_scripts(&mut doc, &mut renderer, &[script.into()], true).unwrap();
        assert_eq!(text(&doc, "host"), "p-1p-2p-3");
        assert_eq!(text(&doc, "out"), "3:p-3");
    }

    #[test]
    fn script_replay_computed_class_keys_precede_static_and_instance_initializers() {
        let (_, doc, _) = run("<p id=out></p>", r#"
            let log = "";
            function mark(label, value) { log += label; return value; }
            class Base { constructor() { mark("B"); } }
            function base() { return mark("H", Base); }
            class C extends base() {
                [mark("a", "field")] = mark("i", 40);
                method() { return 1; }
                [mark("b", "method")]() { return 7; }
                static [mark("c", "")] = mark("s", C === this ? 2 : 0);
                static { mark("t"); }
                [mark("d", "second")] = mark("j", this.field + 1);
                get [mark("e", "sum")]() { return this.field + this.second; }
                set [mark("f", "sum")](value) { this.field = value; }
                [true] = 9;
            }
            const first = new C();
            const second = new C();
            first.sum = 4;
            out.textContent = log + ":" + C[""] + ":" + first.sum + ":" + second.sum
                + ":" + first.method() + ":" + first[true];
        "#);
        assert_eq!(text(&doc, "out"), "HabcdefstBijBij:2:45:81:7:9");
    }

    #[test]
    fn script_replay_computed_class_key_errors_stop_later_keys_and_initializers() {
        let (_, doc, _) = run("<p id=out></p>", r#"
            let log = "";
            function mark(label, value) { log += label; return value; }
            let tdz;
            try {
                const C = class Inner {
                    static { mark("static"); }
                    [mark("a", "field")];
                    [Inner] = 1;
                    [mark("late", "tail")];
                };
            } catch (error) { tdz = error.name; }
            let prototype;
            try {
                class C {
                    static { mark("static"); }
                    static [mark("b", "prototype")] = mark("initializer", 1);
                    [mark("late", "tail")];
                }
            } catch (error) { prototype = error.name; }
            out.textContent = log + ":" + tdz + ":" + prototype;
        "#);
        assert_eq!(text(&doc, "out"), "ab:ReferenceError:TypeError");
    }

    #[test]
    fn script_replay_async_generator_execution_bails_before_body() {
        let (mut renderer, mut doc) = page("<p id=out>initial</p>");
        let script = r#"
            class C { static async *g() { out.textContent = "ran"; yield 1; } }
            out.textContent = typeof C.g;
            C.g();
        "#;
        let error = replay_scripts(&mut doc, &mut renderer, &[script.into()], false).unwrap_err();
        assert!(error.contains("async generator execution"), "{error}");
        assert_eq!(text(&doc, "out"), "function");
    }

    #[test]
    fn script_replay_bails_outside_the_subset() {
        let (mut renderer, mut doc) = page("<div id=t></div>");
        let err = replay_scripts(&mut doc, &mut renderer, &["var x = /(a)\\1/.test('aa');".into()], false).unwrap_err();
        assert!(err.contains("regular expression escape"), "{err}");
        let err = replay_scripts(&mut doc, &mut renderer,
            &["t.animate({opacity: [0, 1]}, {duration: 100, pseudoElement: '::before'});".into()], false).unwrap_err();
        assert!(err.contains("pseudoElement"), "{err}");
        let err = replay_scripts(&mut doc, &mut renderer, &["new DOMParser().parseFromString('<a/>', 'text/html');".into()], false).unwrap_err();
        assert!(err.contains("DOMParser"), "{err}");
        // A page error aborts only its task; the next script still runs.
        let info = replay_scripts(&mut doc, &mut renderer,
            &["t.textContent = 'a'; missing.foo = 1; t.textContent = 'never';".into(), "t.textContent += 'b';".into()], false).unwrap();
        assert_eq!(info.uncaught, 1);
        assert_eq!(text(&doc, "t"), "ab");
    }

    #[test]
    fn script_replay_collects_inline_page_scripts_in_order() {
        let html = "<head><script>var early = 'one';</script></head><div id=t></div><script>t.textContent = early;</script>\
            <script type=text/plain>t.textContent = 'never';</script><svg><script>t.textContent += ' two';</script></svg>";
        let (mut renderer, mut doc) = page(html);
        let dir = std::path::Path::new(".");
        let info = replay_page(html, &mut doc, &mut renderer, dir, dir, &mut Vec::new()).unwrap();
        assert!(info.is_some());
        assert_eq!(text(&doc, "t"), "one two");
    }

    #[test]
    fn script_replay_collects_scripts_after_document_end_tags_in_order() {
        let dir = Path::new(".");
        for (open, end) in [
            ("", "</body>"),
            ("", "</body></html>"),
            ("<html><body>", "</body></html>"),
        ] {
            let html = format!("{open}<div id=t></div><script>t.textContent = 'first';</script>{end}\
                <textarea><script>t.textContent = 'ignored';</script></textarea>\
                <script>t.textContent += ' second';</script><script>t.textContent += ' third';</script>");
            let scripts = page_scripts(&html, dir, dir).unwrap();
            assert_eq!(scripts, [
                "t.textContent = 'first';",
                "t.textContent += ' second';",
                "t.textContent += ' third';",
            ], "{open}{end}");
            let (mut renderer, mut doc) = page(&html);
            let info = replay_page(&html, &mut doc, &mut renderer, dir, dir, &mut Vec::new()).unwrap().unwrap();
            assert_eq!(info.uncaught, 0, "{open}{end}");
            assert_eq!(text(&doc, "t"), "first second third", "{open}{end}");
        }
    }

    /// A scroll offset set after a painted frame reaches the next paint
    /// (WPT `attachment-local-clipping-*`), and `TestRendered` fires.
    #[test]
    fn script_replay_scroll_after_a_frame_repaints() {
        let html = r##"<html class=reftest-wait><style>body{margin:0}#s{width:50px;height:50px;overflow:hidden}
            #s div{height:50px}</style><div id=s><div style="background:rgb(255,0,0)"></div><div style="background:rgb(0,128,0)"></div></div>"##;
        let (mut renderer, mut doc) = page(html);
        let script = r##"document.addEventListener("TestRendered", event => {
            const root = document.documentElement;
            if (event.target !== root || event.currentTarget !== document || !event.bubbles || event.isTrusted) {
                throw new Error("unexpected TestRendered event");
            }
            const scroller = document.getElementById("s");
            if (scroller.scrollHeight !== 100 || scroller.clientHeight !== 50) {
                throw new Error("unexpected test scroll metrics");
            }
            scroller.scrollTop = 50;
            if (scroller.scrollTop !== 50) throw new Error("scroll offset did not apply");
            root.classList.remove("reftest-wait");
        });"##;
        use crate::replay_runner::{ContextScriptEngine, PageScriptContext, PageScriptEngine};
        let html = format!("{html}<script>{script}</script>");
        let dir = std::path::Path::new(".");
        let engine = ContextScriptEngine;
        let info = engine.run_page_with_frame_tasks(PageScriptContext {
            html: &html,
            document: &mut doc,
            renderer: &mut renderer,
            page_dir: dir,
            wpt_root: dir,
            frames: &mut Vec::new(),
            load_frame: &mut |_, _| None,
            windows: None,
        }, Vec::new(), &mut |_, _, _| None).unwrap().unwrap();
        assert!(info.frames >= 2);
        // The reftest runner settles layout after Replay and before capture.
        renderer.layout_engine().layout(&mut doc, 200.0);
        assert_eq!(doc.element_scroll_top(doc.get_element_by_id("s").unwrap()), 50.0);
        let mut pixels = Pixmap::new(200, 150).unwrap();
        renderer.render(&mut doc, &mut pixels, 1.0);
        let p = pixels.pixel(25, 25).unwrap();
        assert_eq!((p.red(), p.green(), p.blue()), (0, 128, 0));
    }

    /// Engine fix (WPT `CSS2/box-display/display-change-001`): a block laid
    /// out beside a float is not reused as clean once the float is gone; its
    /// line moves up beside nothing, as a fresh layout puts it.
    #[test]
    fn removing_a_float_relays_out_the_block_beside_it() {
        let html = "<style>body{margin:0;font:20px/20px sans-serif}#f{float:left;width:100%;height:20px}\
            #d{width:100px}</style><div id=f></div><div id=d><span id=x>X</span></div>";
        let (mut renderer, mut doc) = page(html);
        let x = doc.get_element_by_id("x").unwrap();
        replay_scripts(&mut doc, &mut renderer, &["f.style.display = 'none'; x.offsetTop;".into()], true).unwrap();
        let incremental = doc.get_bounding_client_rect(x).unwrap();
        let (_, fresh) = page(&html.replace("<div id=f>", "<div id=f style='display:none'>"));
        let x = fresh.get_element_by_id("x").unwrap();
        assert_eq!(incremental, fresh.get_bounding_client_rect(x).unwrap());
        assert!(incremental.y < 10.0, "the line moved up beside nothing: {incremental:?}");
    }

    /// The WPT shape: a float holding text, a narrow block with text, the
    /// change made from `<body onload>` after a painted frame.
    #[test]
    fn removing_a_text_float_from_body_onload_matches_a_fresh_layout() {
        let html = "<style>#float{width:100%;float:left}div{color:green;font-size:20px;width:1em;line-height:1}</style>\
            <body onload=\"document.getElementById('float').style.display = 'none'\"><p>text</p>\
            <div id=float>X</div><div id=d>X</div></body>";
        let (mut renderer, mut doc) = page(html);
        replay_scripts(&mut doc, &mut renderer, &[], true).unwrap();
        let d = doc.get_element_by_id("d").unwrap();
        let incremental = doc.get_node(d).unwrap().layout.border_rect;
        {
            let n = doc.get_node(d).unwrap();
            eprintln!("DIAG d dirty={} desc={} beside={} lines={:?}", n.layout.layout_dirty,
                n.has_dirty_layout_descendant, n.layout.laid_out_beside_floats,
                n.layout.line_cache.iter().map(|l| l.y).collect::<Vec<_>>());
            let f = doc.get_element_by_id("float").unwrap();
            let f = doc.get_node(f).unwrap();
            eprintln!("DIAG float display={:?} rect={:?}", f.used_display(), f.layout.margin_rect);
        }
        replay_scripts(&mut doc, &mut renderer, &["d.style.width = '21px'".into()], true).unwrap();
        eprintln!("DIAG after forced d={:?}", doc.get_node(d).unwrap().layout.border_rect);
        let (_, fresh) = page(&html.replace("<div id=float>", "<div id=float style='display:none'>"));
        let d = fresh.get_element_by_id("d").unwrap();
        assert_eq!(incremental, fresh.get_node(d).unwrap().layout.border_rect);
    }

    /// The replay's flush is the incremental path: a style write on one box
    /// relays out that box without dirtying an unrelated sibling subtree.
    #[test]
    fn script_replay_mutation_relays_out_incrementally() {
        let (mut renderer, mut doc) = page("<style>body{margin:0}</style><div id=a style='height:10px'></div>\
            <div id=b><p id=deep>text</p></div>");
        let deep = doc.get_element_by_id("deep").unwrap();
        let before = doc.get_node(deep).unwrap().layout.border_rect;
        replay_scripts(&mut doc, &mut renderer, &["a.style.height = '30px'; deep.offsetTop;".into()], false).unwrap();
        let a = doc.get_element_by_id("a").unwrap();
        assert_eq!(doc.get_node(a).unwrap().layout.border_rect.h, 30.0);
        let after = doc.get_node(deep).unwrap().layout.border_rect;
        assert_eq!(after.y, before.y + 20.0, "the sibling moves down");
        assert!(!doc.get_node(deep).unwrap().layout.layout_dirty);
    }

    /// WPT `css-position/overlay/*` and `position-sticky-fixed-ancestor`:
    /// `showModal()`/`close()`, `document.activeElement.blur()` and a
    /// click listener on an element that nothing clicks.
    #[test]
    fn script_replay_runs_dialogs_focus_and_input_listeners() {
        let (mut renderer, mut doc) = page("<dialog id=d>dialog</dialog><button id=b>x</button>");
        replay_scripts(&mut doc, &mut renderer, &["b.addEventListener('click', () => d.close()); \
            d.showModal(); document.activeElement.blur();".into()], false).unwrap();
        let d = doc.get_element_by_id("d").unwrap();
        assert!(doc.dialog_open(d));
        assert_ne!(doc.active_element(), Some(d));
        replay_scripts(&mut doc, &mut renderer, &["d.close()".into()], false).unwrap();
        assert!(!doc.dialog_open(d));
        replay_scripts(&mut doc, &mut renderer, &["b.addEventListener('transitionend', () => d.close())".into()],
            false).unwrap();
        assert!(!doc.dialog_open(d), "a CSS event listener registers; it runs only when the engine dispatches the event");
    }

    /// `async` functions and `await`: the awaited frames run before the
    /// function goes on; `Promise.all` gathers values and promises; a
    /// regular expression literal lexes.
    #[test]
    fn script_replay_runs_async_functions_and_promise_all() {
        let (_, doc, info) = run("<html class=reftest-wait><div id=o></div></html>",
            "function unused(s) { return /^\\d+$/.test(s) && 6 / 2 / 3; } \
             function frames(n) { return new Promise(r => { function f() { if (--n <= 0) r(n); else requestAnimationFrame(f); } requestAnimationFrame(f); }); } \
             async function go() { o.textContent += 'a'; const v = await frames(3); o.textContent += 'b' + v; \
               const all = await Promise.all([Promise.resolve(1), 2, frames(1)]); o.textContent += all.length; return 7; } \
             onload = async () => { const r = await go(); o.textContent += r + (null?.x === undefined) + (5)?.toString() + (true ? .5 : 1); \
               document.documentElement.classList.remove('reftest-wait'); };");
        // `7 + true` is 8.
        assert_eq!(text(&doc, "o"), "ab03850.5");
        assert!(info.frames >= 4, "frames ran while awaiting: {}", info.frames);
    }

    /// `new Range()`, `document.createRange()` and `getSelection()` drive
    /// the engine's range store and selection.
    #[test]
    fn script_replay_ranges_and_the_selection() {
        let (_, doc, info) = run("<p id=p>hello <b id=b>bold</b> world</p><div id=o></div>",
            "const r = new Range(); r.setStart(p.firstChild, 1); r.setEnd(b.firstChild, 2); \
             const s = getSelection(); s.removeAllRanges(); s.addRange(r); \
             let out = s.rangeCount + s.toString() + '|' + s.anchorOffset + s.type; \
             const q = document.createRange(); q.selectNodeContents(b); out += '|' + q.toString() + q.startOffset + q.endOffset; \
             window.getSelection().setBaseAndExtent(b.firstChild, 3, p.firstChild, 0); \
             out += '|' + s.toString() + s.direction + (s.focusNode === p.firstChild); \
             try { r.setStart(p.firstChild, 99); } catch (e) { out += '|threw'; } \
             o.textContent = out;");
        assert_eq!(info.uncaught, 0);
        assert_eq!(text(&doc, "o"), "1ello bo|1Range|bold01|hello bolbackwardtrue|threw");
    }

    /// `getContext('2d')` draws through the engine's 2D context, and the
    /// canvas paints what was drawn (WPT references draw with `fillRect`).
    #[test]
    fn script_replay_draws_on_a_2d_canvas() {
        let (mut renderer, mut doc, _) = run("<!DOCTYPE html><style>body{margin:0}</style><canvas id=c width=40 height=40></canvas>",
            "const ctx = c.getContext('2d'); ctx.fillStyle = 'rgb(100, 100, 0)'; ctx.fillRect(0, 0, 40, 20); \
             c.setAttribute('data-fill', ctx.fillStyle);");
        let c = doc.get_element_by_id("c").unwrap();
        assert_eq!(doc.get_attribute(c, "data-fill").as_deref(), Some("#646400"));
        // The viewport size of the replay's painted frames: the retained
        // paint must have been invalidated by the drawing.
        let mut pixmap = Pixmap::new(200, 150).unwrap();
        renderer.render(&mut doc, &mut pixmap, 1.0);
        let p = pixmap.pixel(10, 10).unwrap();
        assert_eq!((p.red(), p.green(), p.blue()), (100, 100, 0));
        let p = pixmap.pixel(10, 30).unwrap();
        assert!(p.red() > 250 && p.blue() > 250, "the undrawn half stays clear: {p:?}");
    }

    /// `canvas.width = …` (even to the same value) reinitialises the bitmap
    /// to transparent black and resizes it (HTML §4.12.5), through the
    /// engine's `set_attribute` (css-images `support/testHelper.js`).
    #[test]
    fn script_replay_setting_canvas_width_clears_and_resizes_the_bitmap() {
        let (mut renderer, mut doc, _) = run("<!DOCTYPE html><style>body{margin:0}</style><canvas id=c width=40 height=40></canvas>",
            "const ctx = c.getContext('2d'); ctx.fillStyle = 'rgb(100, 100, 0)'; ctx.fillRect(0, 0, 40, 40); \
             c.width = c.width; ctx.fillRect(0, 0, 10, 10); c.height = 60; \
             c.getContext('2d').fillRect(0, 50, 10, 10); c.setAttribute('data-size', c.width + 'x' + c.height);");
        let c = doc.get_element_by_id("c").unwrap();
        assert_eq!(doc.get_attribute(c, "data-size").as_deref(), Some("40x60"));
        let mut pixmap = Pixmap::new(200, 150).unwrap();
        renderer.render(&mut doc, &mut pixmap, 1.0);
        let p = pixmap.pixel(5, 5).unwrap();
        assert!(p.red() > 250 && p.blue() > 250, "the height reset cleared the square drawn after the width reset: {p:?}");
        let p = pixmap.pixel(30, 30).unwrap();
        assert!(p.red() > 250 && p.blue() > 250, "the width reset cleared the first fill: {p:?}");
        let p = pixmap.pixel(5, 55).unwrap();
        assert_eq!((p.red(), p.green(), p.blue()), (0, 0, 0), "the reset context draws black in the 60px-high bitmap");
    }

    /// Reflected attributes go through `dom/reflect.rs` (HTML §2.6.1),
    /// `normalize()` through the engine, and a ShadowRoot answers its Node
    /// members from its arena node and `undefined` for element-only ones.
    #[test]
    fn script_replay_reflects_attributes_normalizes_and_reads_shadow_roots() {
        let (_, doc, _) = run("<!DOCTYPE html><div id=h></div><input id=i><video id=v></video><p id=t></p><div id=o></div>",
            "i.type = 'CHECKBOX'; v.poster = 'p.jpg'; t.appendChild(document.createTextNode('a')); \
             t.appendChild(document.createTextNode('b')); document.normalize(); \
             const root = h.attachShadow({mode: 'open'}); root.innerHTML = '<slot name=x></slot>'; \
             const s = document.createElement('slot'); s.name = 'y'; root.insertBefore(s, root.firstChild); \
             o.textContent = [i.type, i.getAttribute('type'), v.poster.endsWith('p.jpg'), t.childNodes.length, \
               root.firstChild.getAttribute('name'), root.childNodes.length, root.offsetTop === undefined, root.nodeType].join(',');");
        assert_eq!(text(&doc, "o"), "checkbox,CHECKBOX,true,1,y,2,true,11");
    }

    /// `element.animate()` runs a keyframe effect through the engine:
    /// property-indexed and keyframe-list forms, seeking, `finished`, and
    /// `fill: 'none'` handing the value back to style afterwards.
    #[test]
    fn script_replay_element_animate_drives_keyframe_effects() {
        let (_, doc, _) = run("<html class=reftest-wait><style>body{margin:0}</style>\
            <div id=a style='width:10px;height:10px'></div><div id=o></div></html>",
            "onload = async () => { \
               const w = a.animate({width: ['0px', '100px']}, {duration: 1000, fill: 'forwards'}); \
               const h = a.animate([{height: '0px'}, {height: '40px', offset: 0.5}, {height: '40px'}], 100); \
               o.textContent = document.getAnimations().length + ':' + (w.animationName === undefined); \
               await w.ready; w.pause(); w.currentTime = 250; \
               await h.finished; o.textContent += ':' + h.playState; \
               document.documentElement.classList.remove('reftest-wait'); };");
        assert_eq!(text(&doc, "o"), "2:true:finished");
        let a = doc.get_element_by_id("a").unwrap();
        let rect = doc.get_node(a).unwrap().layout.border_rect;
        assert!((24.0..=26.0).contains(&rect.w), "paused a quarter in: {}", rect.w);
        assert_eq!(rect.h, 10.0, "the finished effect without fill no longer applies");
    }

    /// `getAnimations()` exposes the engine's CSS animations: seeking a
    /// paused animation moves the rendered value, and later frames keep it.
    #[test]
    fn script_replay_drives_css_animations_through_get_animations() {
        let (_, doc, _) = run("<html class=reftest-wait><style>body{margin:0}\
            @keyframes grow{from{width:0}to{width:100px}}\
            #a{height:10px;animation:grow 1000s linear}</style><div id=a></div><div id=o></div></html>",
            "const anim = document.getAnimations()[0]; \
             o.textContent = document.getAnimations().length + anim.animationName + a.getAnimations().length + o.getAnimations().length; \
             anim.ready.then(() => { anim.pause(); anim.currentTime = 250000; \
               o.textContent += anim.playState + Math.round(anim.currentTime / 1000) + anim.effect.getTiming().duration; \
               requestAnimationFrame(() => requestAnimationFrame(() => \
                 document.documentElement.classList.remove('reftest-wait'))); });");
        assert_eq!(text(&doc, "o"), "1grow10paused2501000000");
        let a = doc.get_element_by_id("a").unwrap();
        let width = doc.get_node(a).unwrap().layout.border_rect.w;
        assert!((24.0..=26.0).contains(&width), "paused a quarter in, not moved by later frames: {width}");
    }

    /// A page that waits 500ms before its snapshot is sampled 500ms into a
    /// CSS animation started by the script: the animation timeline runs on
    /// the replay's virtual clock, not on wall time.
    #[test]
    fn script_replay_samples_animations_at_the_virtual_clock() {
        let (_, doc, _) = run("<html class=reftest-wait><style>body{margin:0}\
            @keyframes grow{from{width:0}to{width:100px}}\
            .go{animation:grow 1s linear forwards}</style><div id=a style='height:10px'></div></html>",
            "a.className = 'go'; requestAnimationFrame(() => setTimeout(() => \
             document.documentElement.classList.remove('reftest-wait'), 500));");
        let a = doc.get_element_by_id("a").unwrap();
        let width = doc.get_node(a).unwrap().layout.border_rect.w;
        assert!((40.0..=60.0).contains(&width), "about half way: {width}");
    }
    /// `CSS.highlights`, `Highlight`, `StaticRange` and fragment navigation
    /// write the document's highlight registry; a registered `Highlight`
    /// object stays in sync with it.
    #[test]
    fn script_replay_registers_custom_highlights() {
        let (_, doc, _) = run("<div id=t>hello</div><div id=o></div>", r##"
            const text = t.firstChild;
            const r = new Range(); r.setStart(text, 1); r.setEnd(text, 3);
            const s = new StaticRange({startContainer: text, startOffset: 0, endContainer: text, endOffset: 1});
            const h = new Highlight(r);
            CSS.highlights.set('x', h);
            h.add(s); h.add(r); h.priority = 2;
            o.textContent = CSS.highlights.size + '' + h.size + (CSS.highlights.get('x') === h)
                + CSS.highlights.has('y') + s.collapsed + h.type;
            location.hash = '#:~:text=hello';
        "##);
        assert_eq!(text(&doc, "o"), "12truefalsefalsehighlight");
        let x = doc.highlights.get("x").unwrap();
        assert_eq!((x.ranges.len(), x.priority), (2, 2));
        assert_eq!(doc.highlights.text_directive(), Some("text=hello"));
    }

    /// `innerHTML` on a detached element reaches the DOM arena, so `Range`
    /// offsets count its children once it is appended (css-highlight-api
    /// `custom-highlight-painting-text-decoration-001`); `classList = "x"`
    /// forwards to the class attribute (css-text-decor
    /// `text-decoration-propagation-dynamic-001`).
    #[test]
    fn script_replay_ranges_over_children_set_while_detached() {
        let (_, doc, _) = run("<div id=o></div>", r##"
            const el = document.createElement('div');
            el.innerHTML = 'solid <b>green</b>';
            document.body.appendChild(el);
            const r = new Range(); r.setStart(el, 0); r.setEnd(el, 2);
            el.classList = 'restyled';
            o.textContent = el.childNodes.length + '|' + r.toString() + '|' + el.className + '|' + r.collapsed;
        "##);
        assert_eq!(text(&doc, "o"), "2|solid green|restyled|false");
    }

    /// `new URL()`, `new FontFace()` + `document.fonts.add()` (an
    /// `@font-face` rule in a new `<style>`), and `new Image()` whose `load`
    /// handler, set after the window's `load`, runs as a task.
    #[test]
    fn script_replay_constructs_urls_font_faces_and_images() {
        let (_, doc, _) = run("<div id=o></div>", r##"
            const u = new URL('../x/y.html?q=1#h', 'http://example.com/a/b/');
            const face = new FontFace('DelayedAhem', 'url("Ahem.ttf")', {weight: 'bold'});
            document.fonts.add(face);
            let out = u.pathname + u.search + u.hash + '|' + u.origin + '|' + face.status;
            face.load().then(() => { out += '|loaded'; });
            onload = () => {
                const probe = new Image(10, 20);
                probe.onload = () => { o.textContent = out + '|' + probe.getAttribute('width'); };
                probe.src = 'x.png';
            };
        "##);
        assert_eq!(text(&doc, "o"), "/a/x/y.html?q=1#h|http://example.com|loaded|loaded|10");
        let root = doc.document_element().unwrap();
        assert!(doc.outer_html(root).contains(r#"@font-face{font-family:"DelayedAhem";src:url("Ahem.ttf");font-weight:bold;}"#),
            "{}", doc.outer_html(root));
    }

    /// CSS animation events reach script listeners, including the first
    /// frame's `animationstart`, which the engine dispatched before the
    /// script listened (css-masking `clip-path-animation-neutral-keyframe-svg-smil`).
    #[test]
    fn script_replay_delivers_css_animation_events() {
        let (_, doc, _) = run("<html class=reftest-wait><style>@keyframes k{from{width:10px}to{width:20px}} \
            #a{animation:k 100ms;width:10px;height:10px}</style>            <div id=wrap><div id=a></div></div><div id=o></div>", r##"
            let log = '';
            a.addEventListener('animationstart', e => { log += e.type + ':' + e.animationName; });
            a.onanimationend = e => {
                log += '|' + e.type + ':' + e.elapsedTime + ':' + (e.target === a);
            };
            wrap.onanimationend = function (e) {
                o.textContent = log + ':' + (e.target === a && e.currentTarget === wrap
                    && this === wrap && e.bubbles);
                document.documentElement.classList.remove('reftest-wait');
            };
        "##);
        assert_eq!(text(&doc, "o"), "animationstart:k|animationend:0.1:true:true");
    }

    /// `shadowRoot.appendChild()` builds the shadow tree from markup, and
    /// `String.fromCodePoint()` (css-text-decor `text-decoration-propagation-shadow`,
    /// `text-emphasis-style-property-010*`).
    #[test]
    fn script_replay_appends_to_shadow_roots_and_builds_strings_from_code_points() {
        let (_, doc, _) = run("<div id=host><span id=light>x</span></div><div id=o></div>", r##"
            const root = host.attachShadow({mode: 'open'});
            root.innerHTML = '<b>a</b>';
            root.appendChild(document.createElement('slot'));
            o.textContent = String.fromCodePoint(0x1F600, 65) + String.fromCharCode(66) + root.querySelectorAll('*').length;
        "##);
        assert_eq!(text(&doc, "o"), "\u{1F600}AB2");
        let host = doc.get_element_by_id("host").unwrap();
        assert!(doc.shadow_query_selector(host, "slot").is_some());
    }

    /// `SVGAnimatedEnumeration` attributes: `clipPathUnits.baseVal` reads
    /// and writes the attribute (css-masking `clip-path-dom-clippathunits`).
    #[test]
    fn script_replay_svg_animated_enumerations_write_the_attribute() {
        let (_, doc, _) = run("<svg width=100 height=100><clipPath id=c clipPathUnits=objectBoundingBox><rect width=1 height=1/></clipPath>\
            <rect id=r width=100 height=100 clip-path='url(#c)'/></svg><div id=o></div>", r##"
            const units = c.clipPathUnits;
            const before = units.baseVal;
            units.baseVal = 1;
            o.textContent = before + ':' + c.clipPathUnits.baseVal + ':' + c.getAttribute('clipPathUnits');
        "##);
        assert_eq!(text(&doc, "o"), "2:1:userSpaceOnUse");
    }

    /// `offsetParent` (CSSOM View): the nearest positioned ancestor, the
    /// body for static content, null for the body and fixed boxes;
    /// `offsetLeft`/`offsetTop` measure from it (filter-effects
    /// `support/simulate-backdrop-blur.js`).
    #[test]
    fn script_replay_offset_parent_chain() {
        let (_, doc, _) = run("<style>body{margin:0} #p{position:relative;left:30px;top:20px;padding:5px} \
            #f{position:fixed}</style><div id=p><div id=c>x</div></div><div id=f></div><div id=o></div>", r##"
            o.textContent = (c.offsetParent === p) + ':' + c.offsetLeft + ':' + c.offsetTop + ':' + (p.offsetParent === document.body)
                + ':' + document.body.offsetParent + ':' + f.offsetParent;
        "##);
        assert_eq!(text(&doc, "o"), "true:5:5:true:null:null");
    }

    /// `animate()` with `pseudoElement` targets the generated box
    /// (css-pseudo `marker-animate-002`).
    #[test]
    fn script_replay_animates_pseudo_elements() {
        let (_, doc, _) = run("<style>body{margin:0} #a::before{content:'x';display:block;height:10px;width:10px}</style>\
            <div id=a></div><div id=o></div>",
            "const anim = a.animate({width: ['50px', '50px']}, {duration: 1000, pseudoElement: '::before'}); \
             o.textContent = (anim.effect.target === a) + anim.playState;");
        assert_eq!(text(&doc, "o"), "falserunning");
        let a = doc.get_element_by_id("a").unwrap();
        let before = doc.get_node(a).unwrap().children.iter().find(|c| c.tag == "::before").unwrap();
        assert_eq!(before.layout.border_rect.w, 50.0, "the ::before box is animated");
        assert_ne!(doc.get_node(a).unwrap().layout.border_rect.w, 50.0, "the element itself is not");
    }

    /// Script timing on a CSS animation survives the style sync that
    /// otherwise re-reads `animation-*`: `updateTiming` ends it, a negative
    /// seek puts it before its start, and a class change does not reset
    /// either (`AnimState::script_timing`; css-masking
    /// `clip-path-animation-set-duration-animation-finish`, `-set-currenttime-negative`).
    #[test]
    fn script_replay_script_timing_on_css_animations_outlives_style_syncs() {
        let (_, doc, _) = run("<html class=reftest-wait><style>body{margin:0} div{height:10px;width:10px}\
            @keyframes grow{from{width:0}to{width:100px}}\
            #a{animation:grow 10s linear -5s} #b{animation:grow 10s linear} .x{color:red}</style>\
            <div id=a></div><div id=b></div><div id=o></div></html>",
            "const [first] = document.getAnimations(); const a1 = a.getAnimations()[0]; const b1 = b.getAnimations()[0]; \
             a1.ready.then(() => { a1.effect.updateTiming({duration: 4999}); b1.currentTime = -1000; \
               a.classList.add('x'); b.classList.add('x'); \
               requestAnimationFrame(() => { o.textContent = (first.effect.target === a) + a1.playState + Math.round(b1.currentTime); \
                 document.documentElement.classList.remove('reftest-wait'); }); });");
        let o = text(&doc, "o");
        assert!(o.starts_with("truefinished"), "composite order is tree order, then finished: {o}");
        let width = |id: &str| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().layout.border_rect.w;
        assert_eq!(width("a"), 10.0, "finished without fill after the class change");
        assert_eq!(width("b"), 10.0, "before the start without fill after the class change");
    }

    /// `setInterval` repeats on the virtual clock until `clearInterval`
    /// (css-pseudo `support/selections.js` `trySpellcheck`).
    #[test]
    fn script_replay_runs_intervals_until_cleared() {
        let (_, doc, _) = run("<html class=reftest-wait><div id=o></div></html>",
            "let n = 0; const id = setInterval(() => { n++; o.textContent = n; if (n === 3) { clearInterval(id); \
             setTimeout(() => document.documentElement.classList.remove('reftest-wait'), 600); } }, 250);");
        assert_eq!(text(&doc, "o"), "3");
    }

    /// `cancel()` drops a script animation's effect and leaves a CSS animation
    /// idle past its end; a negative `currentTime` puts an effect before its
    /// start (css-masking `clip-path-animation-cancel`,
    /// `-set-currenttime-negative`).
    #[test]
    fn script_replay_cancels_and_seeks_before_the_start() {
        let (_, doc, _) = run("<html class=reftest-wait><style>body{margin:0} div{height:10px;width:10px}\
            @keyframes grow{from{width:0}to{width:100px}}\
            #a{animation:grow 1000s linear -500s}</style><div id=a></div><div id=b></div><div id=c></div><div id=o></div></html>",
            "const css = document.getAnimations()[0]; \
             const web = b.animate({width: ['0px', '100px']}, {duration: 1000, fill: 'both'}); \
             const neg = c.animate({width: ['0px', '100px']}, {duration: 1000, delay: -500}); \
             neg.pause(); neg.currentTime = -1000; \
             css.ready.then(() => { css.cancel(); web.cancel(); \
               o.textContent = css.playState + web.playState + document.getAnimations().length + Math.round(neg.currentTime); \
               requestAnimationFrame(() => document.documentElement.classList.remove('reftest-wait')); });");
        assert_eq!(text(&doc, "o"), "idleidle1-1000");
        let width = |id: &str| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().layout.border_rect.w;
        assert_eq!(width("a"), 10.0, "the cancelled CSS animation no longer applies");
        assert_eq!(width("b"), 10.0, "the cancelled script animation is gone");
        assert_eq!(width("c"), 10.0, "before the start without fill: the style's width");
    }

    /// Array and object destructuring declarations bind their elements and
    /// properties (css-backgrounds `clip-text-animated-text`,
    /// `box-shadow-radius-generated-ref`).
    #[test]
    fn script_replay_destructures_declarations() {
        let (_, doc, _) = run("<div id=o></div>",
            "const [a, , b] = ['x', 'skip', 'y']; let {p, q: renamed} = {p: 1, q: 2}; \
             var [first] = 'm n'.split(' '); o.textContent = a + b + p + renamed + first;");
        assert_eq!(text(&doc, "o"), "xy12m");
    }

    #[test]
    fn script_replay_nested_bindings_read_getters_once_and_observe_array_changes() {
        let (_, doc, _) = run("<div id=o></div>", r#"
            var reads = 0;
            class Source { get nested() { reads++; return [undefined, 2]; } }
            const {nested: [first = 4, second] = []} = new Source();
            const values = [undefined, 3];
            const [initial = (values[1] = 7), next] = values;
            let error = "";
            try { const [] = {}; } catch (e) { error = e.name; }
            o.textContent = reads + ":" + first + ":" + second + ":" + initial + ":" + next + ":" + error;
        "#);
        assert_eq!(text(&doc, "o"), "1:4:2:7:7:TypeError");
    }

    /// `new Animation(new KeyframeEffect(…))` starts idle and runs from
    /// `play()`/`startTime`; `effect.target` retargets a running effect;
    /// `effect.updateTiming` reshapes it; `animation.effect` replaces it
    /// (css-masking `clip-path-animation-{start-time,retarget,set-duration-animation-finish,set-effect}`).
    #[test]
    fn script_replay_constructs_and_retargets_web_animations() {
        let (_, doc, _) = run("<html class=reftest-wait><style>body{margin:0} div{height:10px;width:10px}</style>\
            <div id=a></div><div id=b></div><div id=c></div><div id=d></div><div id=o></div></html>",
            "const anim = new Animation(new KeyframeEffect(a, {width: ['0px', '100px']}, {duration: 1000, fill: 'forwards'}), document.timeline); \
             o.textContent = anim.playState + document.getAnimations().length; \
             anim.play(); anim.startTime = document.timeline.currentTime - 250; \
             const moved = b.animate({width: ['0px', '100px']}, {duration: 1000, fill: 'forwards'}); \
             moved.pause(); moved.currentTime = 500; moved.effect.target = c; \
             const short = d.animate({width: ['0px', '100px']}, {duration: 1000, delay: -600}); \
             short.pause(); short.effect.updateTiming({duration: 500}); \
             o.textContent += ':' + short.playState + ':' + (moved.effect.target === c); \
             requestAnimationFrame(() => { anim.pause(); \
               document.documentElement.classList.remove('reftest-wait'); });");
        // A paused animation reads "paused" even past its end (§4.5.19).
        assert_eq!(text(&doc, "o"), "idle0:paused:true");
        let width = |id: &str| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().layout.border_rect.w;
        assert!((20.0..=45.0).contains(&width("a")), "started 250ms before the first frame: {}", width("a"));
        assert_eq!(width("b"), 10.0, "the retargeted effect left b");
        assert!((49.0..=51.0).contains(&width("c")), "half way on c: {}", width("c"));
        assert_eq!(width("d"), 10.0, "finished without fill: back to style");
    }

    /// `createLinearGradient` + `addColorStop` as `fillStyle` paints a ramp,
    /// and `canvas.width`/`height` read the bitmap size (css-backgrounds
    /// `bg-color-with-gradient-ref`, `hidpi/simple-bg-color-ref`).
    #[test]
    fn script_replay_canvas_gradients_and_bitmap_size() {
        let (mut renderer, mut doc, _) = run("<style>body{margin:0}</style><canvas id=c width=100 height=100></canvas><div id=o></div>",
            "const ctx = c.getContext('2d'); const g = ctx.createLinearGradient(0, 0, 0, 100); \
             g.addColorStop(0, 'red'); g.addColorStop(1, 'black'); ctx.fillStyle = g; ctx.fillRect(0, 0, 100, 100); \
             o.textContent = c.width + 'x' + c.height;");
        assert_eq!(text(&doc, "o"), "100x100");
        let mut pixmap = Pixmap::new(200, 150).unwrap();
        renderer.render(&mut doc, &mut pixmap, 1.0);
        let top = pixmap.pixel(50, 5).unwrap();
        let bottom = pixmap.pixel(50, 95).unwrap();
        assert!(top.red() > 200 && bottom.red() < 40, "red fading to black: {top:?} {bottom:?}");
    }

    /// Playback rates through the engine (Web Animations §4.4.15/§4.4.16):
    /// −1 runs the current time backwards, 2 runs it at double speed, 0
    /// holds it (start time unresolved, still "running"); a pending rate
    /// from `updatePlaybackRate()` applies at the next frame.
    #[test]
    fn script_replay_playback_rates() {
        let (_, doc, info) = run("<html class=reftest-wait><style>body{margin:0}#a{height:10px}</style>\
            <div id=a></div><div id=o></div></html>", r##"
            const log = [];
            const anim = a.animate({ width: ['0px', '100px'] }, { duration: 10000 });
            anim.currentTime = 5000;
            anim.playbackRate = -1;
            setTimeout(() => {
              log.push(Math.round(anim.currentTime / 100), anim.playbackRate);
              anim.playbackRate = 2;
              setTimeout(() => {
                log.push(Math.round(anim.currentTime / 100));
                anim.playbackRate = 0;
                setTimeout(() => {
                  log.push(Math.round(anim.currentTime / 100), anim.playState, String(anim.startTime));
                  anim.updatePlaybackRate(1);
                  log.push(anim.playbackRate);
                  anim.ready.then(() => {
                    log.push(anim.playbackRate);
                    o.textContent = log.join(' ');
                    document.documentElement.classList.remove('reftest-wait');
                  });
                }, 500);
              }, 1000);
            }, 1000);
        "##);
        assert_eq!(text(&doc, "o"), "40 -1 60 60 running null 0 1");
        assert_eq!(info.uncaught, 0);
        let a = doc.get_element_by_id("a").unwrap();
        let width = doc.get_node(a).unwrap().layout.border_rect.w;
        assert!((59.0..=62.0).contains(&width), "six tenths in: {width}");
    }

    /// `reverse()` of a finished animation (Web Animations §4.4.18): the
    /// current time runs back from the end; at zero the animation finishes
    /// (the finished state holds the time at 0, §4.4.13), `finished`
    /// resolves, and without backwards fill the effect no longer applies.
    /// A start time in the future gives a negative current time (§4.4.4).
    #[test]
    fn script_replay_reverse_finished_animation_and_negative_current_time() {
        let (_, doc, info) = run("<html class=reftest-wait><style>body{margin:0}#b,#c{height:10px;width:50px}</style>\
            <div id=b></div><div id=c></div><div id=o></div></html>", r##"
            const log = [];
            const anim = b.animate({ width: ['0px', '100px'] }, { duration: 1000, fill: 'forwards' });
            anim.finish();
            log.push(anim.playState + Math.round(anim.currentTime));
            anim.reverse();
            log.push(anim.playbackRate, anim.playState);
            const late = c.animate({ width: ['0px', '100px'] }, 10000);
            late.startTime = document.timeline.currentTime + 1000;
            log.push(Math.round(late.currentTime), late.playState);
            anim.finished.then((value) => {
              log.push(value === anim, anim.playState, Math.round(anim.currentTime), anim.playbackRate);
              requestAnimationFrame(() => {
                log.push(Math.round(anim.currentTime));
                o.textContent = log.join(' ');
                document.documentElement.classList.remove('reftest-wait');
              });
            });
        "##);
        assert_eq!(text(&doc, "o"), "finished1000 1 running -1000 running true finished 0 -1 0");
        assert_eq!(info.uncaught, 0);
        let b = doc.get_element_by_id("b").unwrap();
        assert_eq!(doc.get_node(b).unwrap().layout.border_rect.w, 50.0, "no effect before the start without backwards fill");
    }

    /// `animation.playbackRate = 0` holds the current time: later frames do
    /// not move the animated value (css-backgrounds
    /// `background-color-animation-with-zero-playbackRate`).
    #[test]
    fn script_replay_zero_playback_rate_holds_the_animation() {
        let (_, doc, _) = run("<html class=reftest-wait><style>body{margin:0}\
            @keyframes grow{from{width:0}to{width:100px}}\
            #a{height:10px;animation:grow 1000s linear}</style><div id=a></div><div id=o></div></html>",
            "const anim = document.getAnimations()[0]; \
             anim.ready.then(() => { anim.currentTime = 250000; anim.playbackRate = 0; \
               setTimeout(() => { o.textContent = Math.round(anim.currentTime / 1000); \
                 document.documentElement.classList.remove('reftest-wait'); }, 500); });");
        assert_eq!(text(&doc, "o"), "250");
        let a = doc.get_element_by_id("a").unwrap();
        let width = doc.get_node(a).unwrap().layout.border_rect.w;
        assert!((24.0..=26.0).contains(&width), "held a quarter in: {width}");
    }

    /// `document.styleSheets[0].cssRules[i].style` writes rewrite the rule in
    /// place through the engine's `deleteRule`/`insertRule`; `insertRule`
    /// adds rules; `execCommand('selectAll')` and `input.select()` select.
    #[test]
    fn script_replay_edits_stylesheet_rules_and_selects_all() {
        let (_, doc, _) = run("<style>#t{color:red;height:10px} #u{width:5px}</style>\
            <div id=t>hello</div><div id=u></div><input id=i value=abc><div id=o></div>", r##"
            const sheet = document.styleSheets[0];
            const n = sheet.cssRules.length;
            const rule = sheet.cssRules[0];
            const before = rule.style.color + rule.style.getPropertyValue('height');
            rule.style.color = 'blue';
            rule.style.setProperty('width', '20px');
            sheet.insertRule('#u { height: 30px }', sheet.cssRules.length);
            sheet.cssRules[1].style.removeProperty('width');
            document.execCommand('selectAll');
            i.select();
            o.textContent = n + before + rule.style.color + sheet.cssRules.length + rule.selectorText
                + getSelection().rangeCount + getSelection().anchorNode.nodeName;
        "##);
        // Emptying `#u {width}` keeps that rule as `#u {}` (CSSOM; replay r11,
        // see `set_rule_property`).
        assert_eq!(text(&doc, "o"), "2red10pxblue3#t1BODY");
        let t = doc.get_element_by_id("t").unwrap();
        let rect = doc.get_node(t).unwrap().layout.border_rect;
        assert_eq!((rect.w, rect.h), (20.0, 10.0), "the rewritten rule applies: {rect:?}");
        assert_eq!(doc.computed_style_property_current(t, "color"), "rgb(0, 0, 255)");
        let u = doc.get_element_by_id("u").unwrap();
        let rect = doc.get_node(u).unwrap().layout.border_rect;
        assert_eq!(rect.h, 30.0, "the inserted rule applies: {rect:?}");
        assert!(rect.w > 100.0, "`width` was removed from #u's rule: {rect:?}");
    }

    /// `element.sheet.rules[i]` of an `@counter-style` rule is a
    /// `CSSCounterStyleRule`: its setters change the rule (an invalid value
    /// is ignored) and `selectorText` is undefined on it (css-counter-styles
    /// `cssom/cssom-pad-setter`, `-invalid`, `symbols-function-dynamic`).
    #[test]
    fn script_replay_counter_style_rule_setters() {
        let (_, doc, _) = run("<style id=sheet>@counter-style foo { system: extends decimal; } ol { list-style-type: foo }</style>\
            <ol style='list-style-position:inside'><li id=li></li><li></li></ol><div id=o></div>", r##"
            const rule = sheet.sheet.rules[0];
            const before = rule.pad + '|' + rule.name + '|' + rule.selectorText + '|' + rule.system + '|' + rule.type;
            rule.pad = '3 "0"';
            rule.pad = '-1 "0"';
            rule.pad = '3';
            rule.system = 'cyclic';
            const styleRule = [...sheet.sheet.cssRules].find(r => r.selectorText === 'ol');
            o.textContent = before + '|' + rule.pad + '|' + rule.system + '|' + styleRule.style.listStyleType;
        "##);
        assert_eq!(text(&doc, "o"), "|foo|undefined|extends decimal|11|3 \"0\"|extends decimal|foo");
        let rule = &doc.counter_style_rules()[0];
        assert_eq!((rule.descriptor("pad").as_str(), rule.counter_style_name().as_str()), ("3 \"0\"", "foo"));
    }

    /// `document.write()` from an inline script inserts its markup at the
    /// script's position, through the marker `script_write_anchors` leaves
    /// there (css-counter-styles `system-additive-ref` builds its 60-symbol
    /// lines so); the marker is gone afterwards.
    #[test]
    fn script_replay_document_write_at_the_script() {
        let html = script_write_anchors("<div id=d>a<script>document.write(Array(4).join('&#x2685;') + '<b>x</b>');</script>b</div>\
            <script>var later = 1;</script><div id=o></div>");
        assert!(html.contains("data-wc-script=\"0\"") && !html.contains("data-wc-script=\"1\""), "{html}");
        let (mut renderer, mut doc) = page(&html);
        let sources = page_script_sources(&html, Path::new("."), Path::new(".")).unwrap();
        assert_eq!(sources.iter().map(|s| s.ordinal).collect::<Vec<_>>(), [0, 1]);
        replay_scripts_indexed(&mut doc, &mut renderer, &sources, true, &mut Vec::new()).unwrap();
        // The script element and its source (its Text child) stay in the DOM.
        assert_eq!(text(&doc, "d"), "adocument.write(Array(4).join('&#x2685;') + '<b>x</b>');\u{2685}\u{2685}\u{2685}xb");
        assert!(doc.query_selector("[data-wc-script]").is_none(), "the markers are removed");
    }

    /// `innerText` reads the rendered text, `splitText` splits a text node,
    /// and `iframe.height = n` sets the attribute (css-contain
    /// `content-visibility-hidden-and-innertext`, `dynamic-change-with-slotted-text`,
    /// `content-visibility-032`).
    #[test]
    fn script_replay_inner_text_split_text_and_dimension_attributes() {
        let (_, doc, _) = run("<div id=d>hello world<span style='display:none'>x</span></div><iframe id=f height=20></iframe><div id=o></div>", r##"
            const t1 = d.firstChild;
            const t2 = t1.splitText(5);
            const inner = d.innerText;
            f.height = 300;
            o.textContent = t1.data + '|' + t2.data + '|' + d.childNodes.length + '|' + inner + '|' + f.getAttribute('height');
        "##);
        assert_eq!(text(&doc, "o"), "hello| world|3|hello world|300");
    }

    /// `number.toString(radix)` (css-fonts `font-variant-features.js`
    /// builds `&#x…;` entities from feature code points).
    #[test]
    fn script_replay_number_to_string_radix() {
        let (_, doc, _) = run("<div id=o></div>",
            "o.innerHTML = (0xe034).toString(16) + '|' + (255).toString(2) + '|' + (-10).toString(16) + '|' + (1.5).toString(16) \
             + '|' + (7).toString() + '|&#x' + (0xe035).toString(16) + ';';");
        assert_eq!(text(&doc, "o"), "e034|11111111|-a|1.5|7|\u{e035}");
    }

    /// `URLSearchParams` over `location.search` and `new URL().searchParams`
    /// (css-text `support/variant-class.js`, css-backgrounds
    /// `box-shadow-radius-generated`), `[...document.fonts]` (css-fonts
    /// `font-palette-add`) and the `dir` getter.
    #[test]
    fn script_replay_search_params_font_list_and_dir() {
        let (_, doc, _) = run("<style>@font-face{font-family:Fam;src:url(x.ttf)}</style><div id=d dir=rtl></div><div id=o></div>", r##"
            const p = new URLSearchParams('?class=a,b&class=c&x=1%202+3');
            let pairs = '';
            for (const [k, v] of new URL('http://h/p?q=1&r=2').searchParams) pairs += k + '=' + v + ';';
            const empty = new URLSearchParams(location.search);
            const faces = [...document.fonts];
            let out = p.has('class') + ':' + p.getAll('class').flatMap(v => v.split(',')).join('|') + ':' + p.get('x') + ':' + p.get('none')
                + ':' + pairs + ':' + empty.has('class') + ':' + faces.length + faces[0].family + ':' + d.dir;
            if (d.dir == 'rtl') d.dir = 'ltr';
            faces[0].load().then(() => { o.textContent = out + ':' + d.dir; });
        "##);
        assert_eq!(text(&doc, "o"), "true:a|b|c:1 2 3:null:q=1;r=2;:false:1Fam:rtl:ltr");
    }

    /// Destructuring parameters and defaults, in function declarations and
    /// arrows, and defaults inside a destructuring declaration (css-text
    /// `text-group-align/support/test-helpers.js`).
    #[test]
    fn script_replay_parameter_patterns_and_defaults() {
        let (_, doc, _) = run("<div id=o></div>", r##"
            function f({ a, b: renamed, c = 'dc' }, d = 4, [e, , g = 'dg'] = ['E']) { return a + renamed + c + d + e + g; }
            const arrow = ({ x = 1 } = {}, y = x + 1) => x + ':' + y;
            const { p = 'dp', q } = { q: 'Q' };
            o.textContent = f({ a: 'A', b: 'B' }) + '|' + f({ a: 'A', b: 'B', c: 'C' }, 0, ['e', 'skip', 'g']) + '|' + arrow() + '|' + arrow({ x: 5 }, 0) + '|' + p + q;
        "##);
        assert_eq!(text(&doc, "o"), "ABdc4Edg|ABC0eg|1:2|5:0|dpQ");
    }

    /// `iframe.contentDocument` reaches a frame document the probe loaded:
    /// its nodes are queried and mutated through the page's script, a page
    /// `Range` set to a frame node becomes the frame's range, and
    /// `contentWindow.CSS.highlights` registers in the frame's registry
    /// while the page's registry keeps only its own ranges
    /// (css-highlight-api `custom-highlight-painting-iframe-002/003`).
    #[test]
    fn script_replay_reaches_iframe_documents() {
        let (mut renderer, mut doc) = page("<iframe id=f></iframe><span id=ps>page</span><div id=o></div>");
        let mut frame_renderer = Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
        let frame_doc = frame_renderer.load_html_vp("<style>::highlight(foo){color:blue}</style><span id=s>abc</span>", 100.0, 50.0);
        let iframe = doc.get_element_by_id("f").unwrap();
        let mut frames = vec![FrameDoc { iframe, source: String::new(), doc: frame_doc, renderer: frame_renderer }];
        let src = r##"
            const fd = f.contentDocument;
            const span = fd.querySelector('#s');
            const r = new Range(); r.setStart(span, 0); r.setEnd(span, 1);
            const pr = new Range(); pr.selectNodeContents(ps);
            const h = new Highlight(r, pr);
            f.contentWindow.CSS.highlights.set('foo', h);
            CSS.highlights.set('foo', h);
            span.setAttribute('data-x', '1');
            span.style.color = 'red';
            o.textContent = (span.ownerDocument === fd) + ':' + fd.body.childNodes.length + ':' + r.toString() + ':'
                + span.textContent + ':' + fd.querySelectorAll('span').length + ':' + (fd === f.contentDocument) + ':' + ps.textContent;
        "##;
        replay_scripts_indexed(&mut doc, &mut renderer, &[PageScript::classic(0, src)], true, &mut frames).unwrap();
        assert_eq!(text(&doc, "o"), "true:1:abc:abc:1:true:page");
        let frame = &frames[0];
        let s = frame.doc.get_element_by_id("s").unwrap();
        assert_eq!(frame.doc.get_attribute(s, "data-x").as_deref(), Some("1"));
        assert_eq!(frame.doc.get_attribute(s, "style").as_deref(), Some("color: red;"));
        assert_eq!(frame.doc.highlights.get("foo").map(|h| h.ranges.len()), Some(1), "the frame's registry holds the frame range");
        assert_eq!(doc.highlights.get("foo").map(|h| h.ranges.len()), Some(1), "the page's registry keeps only its own range");
        assert!(doc.get_element_by_id("s").is_none(), "the frame's nodes are not the page's");
    }

    #[test]
    fn script_replay_indexed_frames_follow_document_order() {
        let (mut renderer, mut doc) = page("<iframe id=blank></iframe><iframe id=first></iframe><iframe id=second></iframe><p id=out></p>");
        let mut frames: Vec<_> = ["first", "second"].into_iter().map(|id| {
            let iframe = doc.get_element_by_id(id).unwrap();
            let mut renderer = Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
            let doc = renderer.load_html_vp(&format!("<p>{id}</p>"), 100.0, 50.0);
            FrameDoc { iframe, source: String::new(), doc, renderer }
        }).collect();
        let source = r##"
            const before = frames[1].window.document.body.textContent;
            const initial = frames[0];
            document.body.append(first);
            out.textContent = [initial === blank.contentWindow, initial === frames[0], before,
                frames[1].window.document.body.textContent,
                frames[2].window.document.body.textContent, frames[3] === undefined].join();
        "##;
        replay_scripts_indexed(&mut doc, &mut renderer, &[PageScript::classic(0, source)], true, &mut frames).unwrap();
        assert_eq!(text(&doc, "out"), "true,true,first,second,first,true");
    }

    /// A frame the script creates loads while the script runs, and its
    /// element's `load` listeners run on every load with the element as
    /// `this`; `contentWindow.location.reload()` navigates the frame again
    /// as a later task, with a new document (HTML §4.8.5 "iframe load event
    /// steps", §7.2.4 `reload()`; css-fonts `font-size-adjust-reload`).
    #[test]
    fn script_replay_loads_and_reloads_a_script_created_frame() {
        let (mut renderer, mut doc) = page("<html class=reftest-wait><body><div id=o></div></body></html>");
        let mut loads = 0;
        let mut load_frame = |page: &Document, id: u32| {
            loads += 1;
            assert_eq!(frame_source(page, id), "frame.html");
            let mut frame_renderer = Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
            let frame_doc = frame_renderer.load_html_vp(&format!("<p>doc{loads}</p>"), 100.0, 50.0);
            Some(FrameDoc { iframe: id, source: frame_source(page, id), doc: frame_doc, renderer: frame_renderer })
        };
        let src = r##"
            let loadCount = 0;
            const log = [];
            const iframe = document.createElement("iframe");
            iframe.addEventListener("load", function() {
                log.push("load" + loadCount + ":" + frames[0].window.document.body.textContent + ":" +
                    (this === iframe && frames[0] === initial && frames[0] === iframe.contentWindow &&
                        frames[1] === undefined));
                if (loadCount == 2) {
                    o.textContent = log.join(",");
                    document.documentElement.classList.remove("reftest-wait");
                    return;
                }
                iframe.contentWindow.location.reload();
                log.push("after" + loadCount);
                loadCount++;
            });
            iframe.src = "frame.html";
            document.body.append(iframe);
            const initial = frames[0];
            log.push("blank:" + (initial.document.body.textContent === ""));
        "##;
        let mut frames = Vec::new();
        replay_scripts_loading(&mut doc, &mut renderer, &[PageScript::classic(0, src)], true, &mut frames, &mut load_frame).unwrap();
        assert_eq!(text(&doc, "o"), "blank:true,load0:doc1:true,after0,load1:doc2:true,after1,load2:doc3:true");
        let html = doc.document_element().unwrap();
        assert!(!doc.class_list_contains(html, "reftest-wait"));
        assert_eq!(frames.len(), 1, "a reload reuses the frame's slot");
        assert_eq!(frames[0].source, "frame.html");
    }

    /// A registered page range moved onto a frame's node is the frame's
    /// range now: the page's registry stops painting it, and the frame's
    /// registry, where the Highlight was never set, does not start
    /// (css-highlight-api `custom-highlight-painting-iframe-006`).
    #[test]
    fn script_replay_page_range_moved_into_a_frame_leaves_the_page_registry() {
        let (mut renderer, mut doc) = page("<iframe id=f></iframe><span id=ps>page</span>");
        let mut frame_renderer = Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
        let frame_doc = frame_renderer.load_html_vp("<span id=s>abc</span>", 100.0, 50.0);
        let iframe = doc.get_element_by_id("f").unwrap();
        let mut frames = vec![FrameDoc { iframe, source: String::new(), doc: frame_doc, renderer: frame_renderer }];
        let src = r##"
            const r = new Range(); r.setStart(ps, 0); r.setEnd(ps, 1);
            const h = new Highlight(r);
            CSS.highlights.set('foo', h);
            const span = f.contentDocument.querySelector('#s');
            r.setStart(span, 0); r.setEnd(span, 1);
        "##;
        replay_scripts_indexed(&mut doc, &mut renderer, &[PageScript::classic(0, src)], true, &mut frames).unwrap();
        assert_eq!(doc.highlights.get("foo").map(|h| h.ranges.len()), Some(0), "the page's entry drops the moved range");
        assert!(frames[0].doc.highlights.get("foo").is_none(), "the frame's registry never had the Highlight");
    }

    /// `document.startViewTransition()` replays through the engine: the
    /// old state is captured at the next rendering opportunity, the update
    /// callback runs as a task, then `ready` and, once its animations end,
    /// `finished` resolve.
    #[test]
    fn script_replay_runs_a_view_transition_to_its_end() {
        let (mut renderer, mut doc) = page("<style>#t{view-transition-name:t;width:10px;height:10px}\
            ::view-transition-group(*){animation-duration:50ms}</style><div id=t></div><div id=o></div>");
        replay_scripts(&mut doc, &mut renderer, &["const vt = document.startViewTransition(() => { o.textContent += 'u'; }); \
            vt.updateCallbackDone.then(() => o.textContent += 'd'); \
            vt.ready.then(() => o.textContent += 'r' + (document.activeViewTransition === vt)); \
            vt.finished.then(() => o.textContent += 'f' + (document.activeViewTransition === null));".to_string()], true).unwrap();
        assert_eq!(text(&doc, "o"), "udrtrueftrue");
        assert!(doc.active_view_transition().is_none());
    }

    /// A skipped transition's `ready` rejects (css-view-transitions-1
    /// §7.5): duplicate names give an InvalidStateError, a newer transition
    /// an AbortError, a throwing update callback its own exception, which
    /// `updateCallbackDone` and `finished` carry too. `ready` is handled
    /// from the start, so leaving it alone is no uncaught error.
    #[test]
    fn script_replay_rejects_skipped_view_transition_promises() {
        let (mut renderer, mut doc) = page("<style>div{view-transition-name:dup}</style><div></div><div></div><p id=o></p>");
        let info = replay_scripts(&mut doc, &mut renderer,
            &["const t = document.startViewTransition(); t.ready.then(() => o.textContent = 'no', (e) => o.textContent = e.name);                t.finished.then(() => o.textContent += ' finished');".to_string()], true).unwrap();
        assert_eq!(text(&doc, "o"), "InvalidStateError finished");
        assert_eq!(info.uncaught, 0);
        let (mut renderer, mut doc) = page("<p id=o></p>");
        replay_scripts(&mut doc, &mut renderer,
            &["const a = document.startViewTransition(); document.startViewTransition();                a.ready.catch((e) => o.textContent = e.name);".to_string()], true).unwrap();
        assert_eq!(text(&doc, "o"), "AbortError");
        let (mut renderer, mut doc) = page("<p id=o></p>");
        replay_scripts(&mut doc, &mut renderer,
            &["const t = document.startViewTransition(() => { throw 'boom'; });                Promise.allSettled([t.updateCallbackDone, t.ready, t.finished]).then((r) =>                  o.textContent = r.map((x) => x.status + ':' + x.reason).join(' '));".to_string()], true).unwrap();
        assert_eq!(text(&doc, "o"), "rejected:boom rejected:boom rejected:boom");
    }

    /// A named function expression sees its own name (ECMA-262 §15.2.5),
    /// as WPT testcommon `waitForAnimationFramesWithDelay` needs; the name
    /// does not leak to the enclosing scope.
    #[test]
    fn script_replay_named_function_expression_binds_its_name() {
        let (_, doc, info) = run("<p id=out></p>", r##"
            let n = 0;
            (function tick() { if (++n < 3) tick(); }());
            const f = async function self() { return typeof self; };
            f().then((t) => { out.textContent = n + ' ' + t + ' ' + typeof tick; });
        "##);
        assert_eq!(text(&doc, "out"), "3 function undefined");
        assert_eq!(info.uncaught, 0);
    }

    /// The replay's own unwinding after the screenshot (`Ctl::Halt`) is not
    /// a script exception: `catch`/`finally` skip it and an async update
    /// callback's promise stays pending, so the transition is not skipped
    /// (WPT css-view-transitions `no-painting-while-render-blocked`).
    #[test]
    fn script_replay_halt_after_screenshot_is_not_a_rejection() {
        let (mut renderer, mut doc) = page("<html class=reftest-wait><p id=o></p>");
        let info = replay_scripts(&mut doc, &mut renderer, &["\
            const t = document.startViewTransition(async () => { \
              try { takeScreenshot(); await new Promise(() => {}); } \
              catch (e) { o.textContent += 'caught'; } finally { o.textContent += 'finally'; } }); \
            t.updateCallbackDone.catch(() => o.textContent += 'rejected'); \
            t.ready.catch(() => o.textContent += 'skipped');".to_string()], true).unwrap();
        assert_eq!(text(&doc, "o"), "");
        assert_eq!(info.uncaught, 0);
        assert!(doc.active_view_transition().is_some(), "the transition is still waiting on its callback");
    }

    /// A screenshot taken once `ready` resolves shows the pseudo-element
    /// tree, whose root an author `html::view-transition` rule styles (WPT
    /// css-view-transitions `fractional-box-new`).
    #[test]
    fn script_replay_screenshot_after_ready_paints_the_transition() {
        let (mut renderer, mut doc, _) = run("<style>#t{view-transition-name:t;width:10px;height:10px;background:green}\
            html::view-transition-group(*){animation-duration:300s}\
            html::view-transition-group(root){animation:unset;opacity:0}\
            html::view-transition{background:lightpink}</style><div id=t></div>",
            "document.startViewTransition().ready.then(() => {});");
        assert!(doc.active_view_transition().is_some());
        let mut pixmap = Pixmap::new(200, 150).unwrap();
        renderer.render(&mut doc, &mut pixmap, 1.0);
        let at = |x: u32, y: u32| { let p = pixmap.pixel(x, y).unwrap(); (p.red(), p.green(), p.blue()) };
        assert_eq!(at(150, 120), (255, 182, 193));
    }

    /// An animation the load started begins at the replay's first frame,
    /// whatever wall time loading took, and the replay reports the clock
    /// the capture must sample at.
    #[test]
    fn script_replay_starts_load_time_animations_at_its_epoch() {
        let (mut renderer, mut doc) = page("<style>@keyframes grow{from{width:0}to{width:100px}}\
            #a{height:10px;animation:grow 1000s linear}</style><div id=a></div><div id=o></div>");
        std::thread::sleep(std::time::Duration::from_millis(30));
        let info = replay_scripts(&mut doc, &mut renderer,
            &["o.textContent = document.getAnimations()[0].currentTime;".to_string()], true).unwrap();
        assert_eq!(text(&doc, "o"), "0");
        assert!(info.screenshot_clock.is_some() && info.animated);
    }

    /// Replay r8: `replaceChildren` (DOM §4.2.6) keeps an argument that is
    /// already a child and orders the rest after it; an inclusive ancestor
    /// throws.
    #[test]
    fn script_replay_replace_children() {
        let (_, doc, _) = run("<div id=m><b id=x>x</b><i>y</i></div><p id=o></p>", r##"
            const m = document.getElementById('m');
            const b = document.createElement('span'); b.textContent = 's';
            m.replaceChildren(b, 't', document.getElementById('x'));
            let e = '';
            try { m.replaceChildren(document.body); } catch (err) { e = 'threw'; }
            o.textContent = m.textContent + ' ' + m.childNodes.length + ' ' + e;
        "##);
        assert_eq!(text(&doc, "o"), "stx 3 threw");
    }

    #[test]
    fn script_replay_initial_svg_time_event_uses_the_native_queue() {
        let (_, doc, _) = run(r#"<svg width="20" height="20">
            <rect width="20" height="20">
              <set id="animation" attributeName="fill" to="green" dur="2s"
                   onbegin="recordBegin(event)"/>
            </rect>
        </svg><p id="out"></p>"#, r#"
            const out = document.getElementById("out");
            function recordBegin(event) { out.textContent += "inline-" + event.type + " "; }
            document.getElementById("animation").addEventListener("beginEvent", event => {
                out.textContent += "listener-" + event.detail;
            });
        "#);
        assert_eq!(text(&doc, "out"), "inline-beginEvent listener-0");
    }

    #[test]
    fn script_replay_svg_onbegin_can_start_a_second_interval() {
        let (_, doc, _) = run(r#"<svg width="20" height="20">
            <rect width="20" height="20">
              <set attributeName="fill" to="green" dur="2s" onbegin="later.beginElement()"/>
              <set id="later" attributeName="fill" to="red" begin="indefinite" dur="2s"/>
            </rect>
        </svg><p id="out"></p>"#, r#"
            const later = document.getElementById("later");
            const out = document.getElementById("out");
            later.addEventListener("beginEvent", event => {
                out.textContent = event.type;
                later.endElement();
            });
            later.addEventListener("endEvent", event => { out.textContent += " " + event.type; });
        "#);
        assert_eq!(text(&doc, "out"), "beginEvent endEvent");
    }

    /// Replay r8: `range.surroundContents()` wraps the range's contents
    /// (DOM §5.5) and selects the new parent's contents.
    #[test]
    fn script_replay_range_surround_contents() {
        let (_, doc, _) = run("<p id=p>abcdef</p><p id=o></p>", r##"
            const r = document.createRange();
            const t = document.getElementById('p').firstChild;
            r.setStart(t, 2); r.setEnd(t, 4);
            const b = document.createElement('b');
            r.surroundContents(b);
            o.textContent = document.getElementById('p').innerHTML + ' ' + r.toString();
        "##);
        assert_eq!(text(&doc, "o"), "ab<b>cd</b>ef cd");
    }

    #[test]
    fn script_replay_insert_rule_preserves_dom_exception_identity() {
        let (_, doc, _) = run("<style></style><p id=out></p>", r##"
            const sheet = document.styleSheets[0];
            try {
                sheet.insertRule('@view-transition foo {}');
                out.textContent = 'did not throw';
            } catch (error) {
                const other = new DOMException('abort', 'AbortError');
                out.textContent = [error instanceof DOMException, error.name, error.code,
                    error.constructor === DOMException, sheet.cssRules.length,
                    other instanceof DOMException, other.name, other.code].join();
            }
        "##);
        assert_eq!(text(&doc, "out"), "true,SyntaxError,12,true,0,true,AbortError,20");
    }

    /// Replay r8: `viewTransition.types` is a live `ViewTransitionTypeSet`
    /// whose changes reach the engine's transition.
    #[test]
    fn script_replay_view_transition_types_set() {
        let (mut renderer, mut doc) = page("<p id=o></p>");
        replay_scripts(&mut doc, &mut renderer, &[r##"
            const t = document.startViewTransition({types: ['a']});
            t.types.add('b'); t.types.add('a'); t.types.delete('zz');
            o.textContent = [...t.types].join(',') + ' ' + t.types.size + ' ' + t.types.has('b');
            for (const x of t.types) o.textContent += ' ' + x;
        "##.to_string()], true).unwrap();
        assert_eq!(text(&doc, "o"), "a,b 2 true a b");
    }

    /// Replay r8: a `let` loop head gives each iteration its own binding
    /// (ECMA-262 §14.7.4.4), so closures keep their iteration's value; a
    /// `var` head shares one.
    #[test]
    fn script_replay_per_iteration_let_bindings() {
        let (_, doc, _) = run("<p id=o></p>", r##"
            const fs = [], gs = [];
            for (let i = 0; i < 3; i++) fs.push(() => i);
            for (var j = 0; j < 3; j++) gs.push(() => j);
            o.textContent = fs.map(f => f()).join() + ' ' + gs.map(g => g()).join();
        "##);
        assert_eq!(text(&doc, "o"), "0,1,2 3,3,3");
    }

    /// Replay r8: a computed `CSSStyleDeclaration` iterates its longhands
    /// (CSSOM §6.6), sorted, with no shorthand among them.
    #[test]
    fn script_replay_iterates_computed_style_longhands() {
        let (_, doc, _) = run("<p id=o></p>", r##"
            const names = [];
            for (const n of getComputedStyle(document.body)) names.push(n);
            const sorted = names.every((n, i) => i == 0 || names[i - 1] < n);
            o.textContent = [names.includes('color'), names.includes('margin-top'), names.includes('margin'), sorted].join();
        "##);
        assert_eq!(text(&doc, "o"), "true,true,false,true");
    }

    /// Replay r8: `adoptNode()` into a `document.implementation` document
    /// takes the node out of this one; later use of it bails.
    #[test]
    fn script_replay_adopt_node_into_another_document() {
        let (_, doc, _) = run("<div id=c>x</div><p id=o></p>", r##"
            const c = document.getElementById('c');
            document.implementation.createDocument('', null).adoptNode(c);
            o.textContent = String(document.getElementById('c'));
        "##);
        assert_eq!(text(&doc, "o"), "null");
        let (mut renderer, mut page) = page("<div id=c></div>");
        let result = replay_scripts(&mut page, &mut renderer, &["const c = document.getElementById('c'); \
            document.implementation.createHTMLDocument().adoptNode(c); c.id;".to_string()], true);
        assert!(result.is_err_and(|why| why.contains("adopted into another document")));
    }

    /// Replay r8: SVG time control seeks the `<svg>` time container and a
    /// pause holds the seeked time across frames; `beginElement()` starts
    /// an `indefinite` animation at the current document time.
    #[test]
    fn script_replay_svg_pause_seek_and_begin_element() {
        let html = "<html class=reftest-wait><style>body{margin:0}</style><svg id=s width=40 height=20>\
            <rect width=20 height=20 fill=red><set attributeName=fill to=lime begin=1s dur=1s/></rect>\
            <rect x=20 width=20 height=20 fill=red><set id=b attributeName=fill to=lime begin=indefinite/></rect>\
            </svg><p id=o></p>";
        let (mut renderer, mut doc, _) = run(html, r##"
            const s = document.getElementById('s');
            s.pauseAnimations();
            s.setCurrentTime(1.5);
            document.getElementById('b').beginElement();
            requestAnimationFrame(() => requestAnimationFrame(() => {
                o.textContent = s.getCurrentTime() + ' ' + s.animationsPaused();
                document.documentElement.classList.remove('reftest-wait');
            }));
        "##);
        assert_eq!(text(&doc, "o"), "1.5 true");
        let mut pixmap = Pixmap::new(200, 150).unwrap();
        renderer.render(&mut doc, &mut pixmap, 1.0);
        let at = |x: u32, y: u32| { let p = pixmap.pixel(x, y).unwrap(); (p.red(), p.green(), p.blue()) };
        assert_eq!(at(10, 10), (0, 255, 0), "seeked into the set's interval");
        assert_eq!(at(30, 10), (0, 255, 0), "begun by beginElement()");
    }

    /// Replay r8: `registerPaint` takes a constructor function whose
    /// `prototype` holds `paint` (css-paint-api-1 §3.2), and refuses a
    /// non-object prototype or a `paint` getter that gives a non-function.
    #[test]
    fn script_replay_register_paint_with_functions_and_getters() {
        let (_, doc, _) = run("<p>x</p>", r##"
            const code = `var r = [];
                try { var a = function() {}; a.prototype = 42; registerPaint('a', a); } catch (e) { r.push(e.name); }
                try { registerPaint('b', class { get paint() { return 42; } }); } catch (e) { r.push(e.name); }
                var c = function() {}; c.prototype.paint = function() {}; registerPaint('c', c);
                registerPaint(r.join('-'), class { paint() {} });`;
            CSS.paintWorklet.addModule(URL.createObjectURL(new Blob([code])));
        "##);
        assert!(doc.paint_definition("c").is_some());
        assert!(doc.paint_definition("a").is_none() && doc.paint_definition("b").is_none());
        assert!(doc.paint_definition("TypeError-TypeError").is_some());
    }

    /// Replay r8: instance getters run with the instance as `this`.
    #[test]
    fn script_replay_class_instance_getter() {
        let (_, doc, _) = run("<p id=o></p>", r##"
            class A { constructor() { this.x = 2; } get double() { return this.x * 2; } }
            class B extends A { }
            o.textContent = new B().double;
        "##);
        assert_eq!(text(&doc, "o"), "4");
    }

    /// Replay r8: `XMLSerializer` and `canvas.toDataURL()`.
    #[test]
    fn script_replay_xml_serializer_and_to_data_url() {
        let (_, doc, _) = run("<svg id=s><rect width='1' height='1'/></svg><p id=o></p>", r##"
            const c = document.createElement('canvas');
            c.width = 2; c.height = 2;
            c.getContext('2d').fillRect(0, 0, 1, 1);
            o.textContent = new XMLSerializer().serializeToString(s) + ' ' + c.toDataURL().slice(0, 22);
        "##);
        assert_eq!(text(&doc, "o"),
            "<svg xmlns=\"http://www.w3.org/2000/svg\" id=\"s\"><rect width=\"1\" height=\"1\"/></svg> data:image/png;base64,");
    }

    /// Replay r8: `new DocumentTimeline()` with a zero origin runs an
    /// animation on the document's time; another origin bails.
    #[test]
    fn script_replay_new_document_timeline() {
        let (_, doc, _) = run("<div id=d></div><p id=o></p>", r##"
            const t = new DocumentTimeline();
            const a = new Animation(new KeyframeEffect(d, [{opacity: 0}, {opacity: 1}], 1000), t);
            a.play();
            o.textContent = a.playState + ' ' + (t.currentTime === document.timeline.currentTime);
        "##);
        assert_eq!(text(&doc, "o"), "running true");
        let (mut renderer, mut page) = page("<p></p>");
        let result = replay_scripts(&mut page, &mut renderer, &["new DocumentTimeline({originTime: 5});".to_string()], true);
        assert!(result.is_err_and(|why| why.contains("originTime")));
    }

    /// Replay r8: generators (ECMA-262 §27.5) parse and run eagerly:
    /// `yield`, `yield*`, generator methods; a host call inside one and
    /// `next(value)` bail.
    #[test]
    fn script_replay_generators_run_eagerly() {
        let (_, doc, _) = run("<p id=o></p>", r##"
            const range = function*(n) { for (let i = 0; i < n; i++) yield i; };
            function* both(a) { yield* range(a); yield 'end'; }
            const o2 = { *twice(x) { yield x; yield x; } };
            class C { static *ids() { yield 7; } }
            const it = both(2);
            const first = it.next().value;
            o.textContent = first + ' ' + [...it].join() + ' ' + [...o2.twice(3)].join() + ' ' + [...C.ids()];
        "##);
        assert_eq!(text(&doc, "o"), "0 1,end 3,3 7");
        for script in ["function* g() { document.body.textContent = 'x'; yield 1; } [...g()];",
            "function* g() { yield 1; } g().next(5);"] {
            let (mut renderer, mut page) = page("<p></p>");
            assert!(replay_scripts(&mut page, &mut renderer, &[script.to_string()], true).is_err(), "{script}");
        }
    }

    /// Replay r8: private names, static blocks, computed method keys and
    /// instance setters in classes (ECMA-262 §15.7).
    #[test]
    fn script_replay_class_private_static_block_computed_setter() {
        let (_, doc, _) = run("<p id=o></p>", r##"
            const k = 'dyn';
            class A {
                #v = 1;
                static n = 0;
                static { this.n = 5; }
                #bump() { this.#v++; }
                get v() { return this.#v; }
                set v(x) { this.#v = x * 10; }
                [k + 'Method']() { return 'd'; }
                static has(o) { return #v in o; }
            }
            const a = new A();
            a.v = 2;
            o.textContent = [a.v, A.n, a.dynMethod(), A.has(a), A.has({}), Object.keys(a).length].join();
        "##);
        assert_eq!(text(&doc, "o"), "20,5,d,true,false,0");
    }

    /// Replay r8: ECMA-262 §19.2.6 URI encoding and decoding.
    #[test]
    fn script_replay_uri_encoding() {
        let (_, doc, _) = run("<p id=o></p>", r##"
            let e = '';
            try { decodeURIComponent('%E0%A4%A'); } catch (x) { e = x.name; }
            o.textContent = [encodeURIComponent('a b/<é>'), encodeURI('a b/?#'), decodeURIComponent('%3Cp%3E%C3%A9'),
                decodeURI('%2F%20'), e].join('|');
        "##);
        assert_eq!(text(&doc, "o"), "a%20b%2F%3C%C3%A9%3E|a%20b/?#|<p>é|%2F |URIError");
    }

    /// Replay r8: `getTotalLength()` measures the painter's shape path.
    #[test]
    fn script_replay_svg_get_total_length() {
        let (_, doc, _) = run("<svg width=100 height=100><rect id=r width=30 height=20/><line id=l x2=3 y2=4/></svg><p id=o></p>", r##"
            o.textContent = Math.round(document.getElementById('r').getTotalLength()) + ' '
                + Math.round(document.getElementById('l').getTotalLength());
        "##);
        assert_eq!(text(&doc, "o"), "100 5");
    }
}

