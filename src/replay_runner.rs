//! The scripted-test runner shared by the WPT reftest probe
//! (`tests::test_render::probe_wpt_reftests`) and the `wcdriver` application
//! (`crates/wcdriver/src/main.rs`).
//!
//! [`Runner::run_file`] renders a test at 800×600 — its scripts replayed by
//! the JavaScript-subset interpreter in [`crate::script_replay`] — and
//! compares it with each `rel=match`/`rel=mismatch` reference under the WPT
//! fuzzy rules. Its report lines are the probe's, byte for byte: the probe
//! is a loop over this function, so the two cannot drift.
//!
//! With [`RunnerConfig::testharness`] (the binary's default), a page that
//! loads `/resources/testharness.js` and links no reference is a
//! testharness test: the harness is swapped for a small one written in the
//! replay's subset (`replay_testharness.js`, see [`harness_markup`]), whose
//! subtest results the runner reads back from the DOM.
//!
//! Session seam (not built yet): an agent/MCP "session" mode would keep one
//! [`Runner`] and one loaded page alive across stdin JSON-lines commands
//! (`load`, `run` a script, `query` a selector, `screenshot`). The split
//! point is `Runner::render`: its first half (markup rewriting, load,
//! settle, frames) would become a `load_page` returning the live
//! `Document`/`Renderer`; a session would hold those, feed each `run` to
//! `script_replay::replay_scripts`, answer queries from the `Document`, and
//! paint with `Renderer::render` on demand.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};

use tiny_skia::Pixmap;

use crate::renderer::Renderer;
#[path = "replay_context_host.rs"]
mod replay_context_host;
pub use replay_context_host::ContextScriptEngine;
pub(crate) use replay_context_host::{run_context_scripts, run_context_scripts_with_windows};

use crate::script_replay;
use crate::script_replay::replay_position::{self, ConsoleEntry, JsError, Where};
use crate::types::Document;
use reqwest::Url;
#[path = "replay_wpt_origin.rs"]
mod replay_wpt_origin;
pub use replay_wpt_origin::{WptOrigin, configure_wpt_hosts};
pub(crate) use replay_wpt_origin::configure_http_client as configure_wpt_http_client;
pub(crate) use replay_wpt_origin::{is_http as is_wpt_http_url, local_path as wpt_resource_path, read_http as read_wpt_http};

thread_local! {
    static WPT_FILE_ROOT: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

/// A local WPT checkout stands in for the HTTP server's origin for one case.
struct WptFileRoot(Option<PathBuf>);

impl WptFileRoot {
    fn enter(root: &Path) -> Self {
        let root = root.is_absolute().then(|| root.to_path_buf());
        Self(WPT_FILE_ROOT.with(|slot| slot.replace(root)))
    }
}

impl Drop for WptFileRoot {
    fn drop(&mut self) {
        WPT_FILE_ROOT.with(|slot| slot.replace(self.0.take()));
    }
}

pub(crate) fn resolve_wpt_file_path(source: &str, base: &str) -> Option<String> {
    let relative = source.strip_prefix('/')?;
    if relative.starts_with('/') { return None; }
    let base = Path::new(base.strip_prefix("file://").unwrap_or(base));
    WPT_FILE_ROOT.with(|slot| {
        let root = slot.borrow();
        let root = root.as_deref()?;
        if !base.starts_with(root) || Path::new(source).starts_with(root) { return None; }
        // A path above the server root still resolves from its origin.
        let (relative, suffix) = relative.split_at(relative.find(['?', '#']).unwrap_or(relative.len()));
        let mut path = PathBuf::new();
        for part in Path::new(relative).components() {
            match part {
                std::path::Component::Normal(name) => path.push(name),
                std::path::Component::ParentDir => { path.pop(); }
                _ => {}
            }
        }
        let mut path = root.join(path).to_string_lossy().into_owned();
        path.push_str(suffix);
        Some(path)
    })
}

/// What the runner does besides rendering. The probe sets the flags from
/// its `WC_REFTEST_*` environment variables ([`RunnerConfig::from_probe_env`]).
#[derive(Clone, Debug)]
pub struct RunnerConfig {
    /// The WPT checkout: root-relative URLs (`/fonts/Ahem.ttf`) resolve here.
    pub wpt_root: PathBuf,
    /// Serve pages and resources from wptserve instead of reading the checkout.
    pub wpt_origin: Option<WptOrigin>,
    /// Replay page scripts (`WC_REFTEST_SCRIPT`).
    pub script: bool,
    /// Evaluate HTML classic scripts at their committed parser checkpoints.
    pub parser_script_checkpoints: bool,
    /// XHTML parsing rules the HTML parser lacks (`WC_REFTEST_XML`).
    pub xml: bool,
    /// Keep linked sheets as links (`WC_REFTEST_RAW_LINKS`).
    pub raw_links: bool,
    /// Emulate the css-ui `compute-kind-widget-fallback-*` script (`WC_REFTEST_SETPROPS`).
    pub setprops: bool,
    /// Focus `#target` for caret tests without the script mode (`WC_REFTEST_FOCUS`).
    pub focus: bool,
    /// Run testharness.js pages with the native-subset harness.
    pub testharness: bool,
    /// A file whose scripts threw an uncaught error or left an unhandled
    /// rejection fails (`--fail-on-error`), even when its pixels match.
    pub fail_on_error: bool,
}

impl RunnerConfig {
    pub fn new(wpt_root: impl Into<PathBuf>) -> Self {
        RunnerConfig { wpt_root: wpt_root.into(), wpt_origin: None, script: true, parser_script_checkpoints: false, xml: false, raw_links: false, setprops: false,
            focus: false, testharness: true, fail_on_error: false }
    }

    /// The probe's settings: flags from `WC_REFTEST_*`, no testharness mode.
    pub fn from_probe_env(wpt_root: impl Into<PathBuf>) -> Self {
        let set = |name: &str| std::env::var_os(name).is_some();
        RunnerConfig { wpt_root: wpt_root.into(), wpt_origin: None, script: set("WC_REFTEST_SCRIPT"),
            parser_script_checkpoints: set("WC_REFTEST_PARSER_SCRIPTS"), xml: set("WC_REFTEST_XML"),
            raw_links: set("WC_REFTEST_RAW_LINKS"), setprops: set("WC_REFTEST_SETPROPS"), focus: set("WC_REFTEST_FOCUS"),
            testharness: false, fail_on_error: false }
    }
}

/// What kind of test a file is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TestKind {
    /// Not a test: no reference link and no testharness.
    #[default]
    None,
    /// Unreadable file.
    Missing,
    Reftest,
    Testharness,
}

/// One reported reference comparison (one probe result line).
#[derive(Clone, Debug)]
pub struct EdgeOutcome {
    /// `rel=match` (else `mismatch`).
    pub matching: bool,
    pub href: String,
    /// Pixels differing by more than 48 in a channel.
    pub differing: usize,
    pub pass: bool,
}

/// One testharness subtest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Subtest {
    pub name: String,
    /// `PASS`, `FAIL`, `TIMEOUT` (still running when the page settled) or
    /// `NOTRUN` (a queued `promise_test` never started).
    pub status: String,
    pub message: String,
}

/// Everything [`Runner::run_file`] learned about one file.
#[derive(Default)]
pub struct FileOutcome {
    pub path: String,
    pub kind: TestKind,
    /// `(frames, uncaught)` when the test's scripts replayed.
    pub replayed: Option<(usize, usize)>,
    /// `<page> <reason>` of each page that could not be replayed.
    pub unsupported: Vec<String>,
    /// The reported reference comparisons.
    pub edges: Vec<EdgeOutcome>,
    /// Whether any alternative reference holds.
    pub any_pass: bool,
    /// The test page could not be rendered.
    pub render_failed: bool,
    /// The replayed page painted unlike its serialized markup laid out from scratch.
    pub incr_diff: Option<usize>,
    pub oracle_skipped: Option<String>,
    pub subtests: Vec<Subtest>,
    /// Setup failure reported by the harness itself.
    pub harness_error: Option<String>,
    /// The test's own pixels and the first reference's, when no alternative holds.
    pub failure: Option<(Pixmap, Pixmap)>,
    /// `(oracle, incremental)` pixels for an `INCR-DIFF`.
    pub incr_pixmaps: Option<(Pixmap, Pixmap)>,
    /// The page's uncaught errors and unhandled rejections (a replay limitation is
    /// not one: see `unsupported`), up to 200.
    pub errors: Vec<JsError>,
    pub errors_dropped: usize,
    /// The page's `console.log/info/warn/error/debug` calls, up to 200.
    pub console: Vec<ConsoleEntry>,
    pub console_dropped: usize,
    pub fail_on_error: bool,
}

impl FileOutcome {
    /// The file-level verdict and its reason: `PASS`, `FAIL`, `HOLLOW`
    /// (passed with a side that ran without its script), `ERROR`,
    /// `SCRIPT-UNSUPPORTED`, `MISSING` or `NOTEST`. With
    /// [`RunnerConfig::fail_on_error`] a `PASS` with a page error is a
    /// `FAIL` ("js error").
    pub fn result(&self) -> (&'static str, Option<String>) {
        match self.pixel_result() {
            ("PASS", _) if self.fail_on_error && !self.errors.is_empty() => ("FAIL", Some("js error".into())),
            other => other,
        }
    }

    fn pixel_result(&self) -> (&'static str, Option<String>) {
        let unsupported = (!self.unsupported.is_empty()).then(|| self.unsupported.join(" | "));
        match self.kind {
            TestKind::Missing => ("MISSING", None),
            _ if self.render_failed => ("ERROR", Some("the page could not be rendered".into())),
            TestKind::None => ("NOTEST", None),
            TestKind::Reftest if self.edges.is_empty() => ("FAIL", Some("no reference could be rendered".into())),
            TestKind::Reftest if self.any_pass => match unsupported {
                None => ("PASS", None),
                Some(why) => ("HOLLOW", Some(why)),
            },
            TestKind::Reftest => ("FAIL", unsupported),
            TestKind::Testharness if self.replayed.is_none() => ("SCRIPT-UNSUPPORTED", unsupported),
            TestKind::Testharness if self.harness_error.is_some() => ("ERROR", self.harness_error.clone()),
            TestKind::Testharness if self.subtests.is_empty() => ("ERROR", Some("no subtests".into())),
            TestKind::Testharness if self.replayed.is_some_and(|(_, uncaught)| uncaught > 0) => {
                ("ERROR", Some("uncaught exception outside a test".into()))
            }
            TestKind::Testharness if self.subtests.iter().all(|t| t.status == "PASS") => ("PASS", None),
            TestKind::Testharness => ("FAIL", None),
        }
    }

    /// The diff of the first reported reference comparison.
    pub fn diff(&self) -> Option<usize> {
        self.edges.first().map(|edge| edge.differing)
    }

    /// Moves what this thread's scripts reported into the outcome.
    fn take_log(&mut self) {
        let log = replay_position::take_log();
        (self.errors, self.errors_dropped) = (log.errors, log.errors_dropped);
        (self.console, self.console_dropped) = (log.console, log.console_dropped);
    }
}

/// `<page> <reason>` of every page the replay could not run for the
/// current file, logged as `SCRIPT-UNSUPPORTED <page> <reason>`.
#[derive(Default)]
pub(crate) struct UnsupportedLog(RefCell<Vec<String>>);

impl UnsupportedLog {
    pub(crate) fn note(&self, log: &dyn Fn(&str), page: &str, why: &str) {
        log(&format!("SCRIPT-UNSUPPORTED {page} {why}\n"));
        self.0.borrow_mut().push(format!("{page} {why}"));
    }

    pub(crate) fn clear(&self) { self.0.borrow_mut().clear(); }

    pub(crate) fn seen(&self) -> Vec<String> { self.0.borrow().clone() }
}

/// One result line of the probe. A comparison that holds while the test or
/// a reference ran without its script (`SCRIPT-UNSUPPORTED`) is `HOLLOW`,
/// never `PASS`: the side that bailed rendered its unscripted markup, so
/// the match says nothing (css-ui `transparent-accent-color-001` matched
/// with both sides blank). Failures stay `FAIL`.
pub fn reftest_result_line(pass: bool, line: &str, matching: bool, href: &str, differing: usize, unsupported: &[String]) -> String {
    let relation = if matching { "==" } else { "!=" };
    match (pass, unsupported.is_empty()) {
        (true, true) => format!("PASS {line} {relation} {href} diff={differing}\n"),
        (true, false) => format!("HOLLOW {line} {relation} {href} diff={differing} unsupported={}\n", unsupported.join(" | ")),
        (false, _) => format!("FAIL {line} {relation} {href} diff={differing}\n"),
    }
}

/// A page's `rel=match` (true) and `rel=mismatch` (false) reference hrefs,
/// in document order, without duplicates.
pub fn reftest_links(html: &str) -> Vec<(bool, String)> {
    let mut out = Vec::new();
    // Standalone SVG reftests write `<html:link rel="match" …/>` or
    // `<h:link …/>` (the prefix bound to the XHTML namespace).
    for tag in html.split("<link").skip(1).chain(html.split("<html:link").skip(1))
        .chain(html.split("<h:link").skip(1))
    {
        let tag = &tag[..tag.find('>').unwrap_or(tag.len())];
        let attr = |name: &str| -> Option<String> {
            let at = tag.find(&format!("{name}="))? + name.len() + 1;
            let rest = &tag[at..];
            let (quote, rest) = match rest.chars().next()? { q @ ('"' | '\'') => (Some(q), &rest[1..]), _ => (None, rest) };
            let end = match quote { Some(q) => rest.find(q)?, None => rest.find(|c: char| c.is_whitespace()).unwrap_or(rest.len()) };
            Some(rest[..end].to_string())
        };
        match attr("rel").as_deref() {
            Some("match") => out.extend(attr("href").map(|href| (true, href))),
            Some("mismatch") => out.extend(attr("href").map(|href| (false, href))),
            _ => {}
        }
    }
    // A file may name the same reference through several prefixes.
    let mut seen = std::collections::HashSet::new();
    out.retain(|entry| seen.insert(entry.clone()));
    out
}

/// Upper bounds `(maxDifference, totalPixels)` of the `<meta name=fuzzy>`
/// that applies to `href`.
pub fn fuzzy_bounds(html: &str, href: &str) -> Option<(u32, u32)> {
    // XML tests write the tag with a prefix (`<html:meta>`, `<h:meta>`).
    // Only the `meta` element itself: the next character ends the name
    // (not `<metadata>`/`<svg:metadata>`).
    for tag in html.split("<meta").skip(1).chain(html.split(":meta").skip(1))
        .filter(|tag| tag.starts_with(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/'))
    {
        let tag = &tag[..tag.find('>').unwrap_or(tag.len())];
        if !tag.contains("fuzzy") { continue; }
        let at = tag.find("content=")? + 8;
        let quote = tag[at..].chars().next()?;
        let content = &tag[at + 1..];
        let content = &content[..content.find(quote)?];
        let content = match content.split_once(':') {
            Some((name, rest)) if !name.contains('=') => {
                if !href.ends_with(name.trim()) { continue; }
                rest
            }
            _ => content,
        };
        let mut ranges = content.split(';').map(str::trim).filter(|p| !p.is_empty())
            .map(|p| p.rsplit('=').next().unwrap_or(p))
            .map(|r| r.rsplit('-').next().unwrap_or(r).trim().parse::<u32>().ok());
        return Some((ranges.next()??, ranges.next()??));
    }
    None
}

/// `(differing, exact_count, exact_max)`: pixels differing by more than 48
/// in a channel, pixels differing at all, and the largest channel
/// difference. Different sizes (a print test with another page count or
/// page size) never match.
pub fn compare_pixmaps(test: &Pixmap, reference: &Pixmap) -> (usize, usize, u8) {
    if (test.width(), test.height()) != (reference.width(), reference.height()) {
        let all = test.data().len().max(reference.data().len()) / 4;
        return (all.max(1), all.max(1), u8::MAX);
    }
    let differing = test.data().chunks_exact(4).zip(reference.data().chunks_exact(4))
        .filter(|(a, b)| a.iter().zip(b.iter()).any(|(x, y)| x.abs_diff(*y) > 48)).count();
    // `<meta name=fuzzy>` allows up to `maxDifference` per channel on
    // up to `totalPixels` pixels (WPT reftest fuzzy matching).
    let (mut exact_count, mut exact_max) = (0usize, 0u8);
    for (a, b) in test.data().chunks_exact(4).zip(reference.data().chunks_exact(4)) {
        let d = a.iter().zip(b.iter()).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(0);
        if d > 0 { exact_count += 1; exact_max = exact_max.max(d); }
    }
    (differing, exact_count, exact_max)
}

/// Whether a comparison holds: identical (within 48 per channel), or
/// within the page's fuzzy bounds for `href`, as `matching` asks.
pub fn comparison_holds(page_html: &str, href: &str, matching: bool, (differing, exact_count, exact_max): (usize, usize, u8)) -> bool {
    let fuzzy_ok = fuzzy_bounds(page_html, href).is_some_and(|(max_diff, total)|
        exact_max as u32 <= max_diff && exact_count as u32 <= total);
    (differing == 0 || fuzzy_ok) == matching
}

/// A reference href: root-relative ones name the WPT root, others the
/// linking page's folder.
pub fn resolve_reference(wpt_root: &Path, from: &Path, href: &str) -> PathBuf {
    // `about:blank` (HTML §7.1.3) is an empty document: the corpus's own
    // intentionally blank reference renders exactly that.
    if href.eq_ignore_ascii_case("about:blank") { return wpt_root.join("css/reference/blank.html"); }
    if let Some(rooted) = href.strip_prefix('/') { wpt_root.join(rooted) } else { from.parent().unwrap().join(href) }
}

/// A diff image: the test faded, every pixel that differs from the
/// reference in red (bright when over the 48 threshold).
pub fn diff_pixmap(test: &Pixmap, reference: &Pixmap) -> Option<Pixmap> {
    let (w, h) = (test.width().max(reference.width()), test.height().max(reference.height()));
    let mut out = Pixmap::new(w, h)?;
    let px = |pm: &Pixmap, x: u32, y: u32| -> [u8; 4] {
        if x < pm.width() && y < pm.height() {
            let at = ((y * pm.width() + x) * 4) as usize;
            let d = pm.data();
            [d[at], d[at + 1], d[at + 2], d[at + 3]]
        } else { [0, 0, 0, 0] }
    };
    let data = out.data_mut();
    for y in 0..h {
        for x in 0..w {
            let (a, b) = (px(test, x, y), px(reference, x, y));
            let d = a.iter().zip(b.iter()).map(|(p, q)| p.abs_diff(*q)).max().unwrap_or(0);
            let at = ((y * w + x) * 4) as usize;
            let pixel = if d > 48 { [255, 0, 0, 255] } else if d > 0 { [255, 160, 160, 255] } else {
                let grey = |c: u8| 191 + c / 4;
                [grey(a[0]), grey(a[1]), grey(a[2]), 255]
            };
            data[at..at + 4].copy_from_slice(&pixel);
        }
    }
    Some(out)
}

/// Whether a page is a testharness.js test (it loads the harness).
pub fn is_testharness_page(html: &str) -> bool {
    script_srcs(html).iter().any(|script| harness_script(&script.src) == Some(HarnessScript::Harness))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HarnessScript { Harness, Report }

fn harness_script(src: &str) -> Option<HarnessScript> {
    let file = src.split(['?', '#']).next().unwrap_or(src);
    match file.rsplit('/').next() {
        Some("testharness.js") => Some(HarnessScript::Harness),
        Some("testharnessreport.js") => Some(HarnessScript::Report),
        _ => None,
    }
}

struct ScriptSourceTag<'a> {
    start: usize,
    end: usize,
    qualified: bool,
    attributes: &'a str,
    src: String,
}

/// Each `<script src>` element, including XML-qualified and self-closing tags.
fn script_srcs(html: &str) -> Vec<ScriptSourceTag<'_>> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(found) = html[from..].find('<') {
        let at = from + found;
        let qualified = html[at + 1..].split(|c: char| c.is_ascii_whitespace() || matches!(c, '>' | '/'))
            .next().unwrap_or_default();
        if qualified.rsplit(':').next() != Some("script") {
            from = at + 1;
            continue;
        }
        let Some(open_end) = tag_close(html, at) else { break };
        let tag = &html[at..=open_end];
        let end = if tag.ends_with("/>") {
            open_end + 1
        } else {
            let closing = if qualified == "script" {
                std::borrow::Cow::Borrowed("</script>")
            } else {
                std::borrow::Cow::Owned(format!("</{qualified}>"))
            };
            let Some(close) = html[open_end + 1..].find(closing.as_ref()) else { break };
            open_end + 1 + close + closing.len()
        };
        let src = tag.find("src=").and_then(|pos| {
            let ok = tag[..pos].ends_with(|c: char| c.is_ascii_whitespace());
            let rest = &tag[pos + 4..];
            let value = match rest.chars().next()? {
                q @ ('"' | '\'') => rest[1..].split(q).next()?,
                _ => rest.split(|c: char| c.is_ascii_whitespace() || c == '>').next()?,
            };
            ok.then(|| value.to_string())
        });
        if let Some(src) = src {
            let attributes = &tag[1 + qualified.len()..tag.len() - 1];
            out.push(ScriptSourceTag {
                start: at, end, qualified: qualified != "script",
                attributes: attributes.strip_suffix('/').unwrap_or(attributes),
                src,
            });
        }
        from = end;
    }
    out
}

/// The harness the runner swaps in for testharness.js: plain script in the
/// replay's subset. It records each subtest in a hidden
/// `#__wc_testharness` element (`data-name`, `data-status`,
/// `data-message`) and removes `reftest-wait` from the root, which the
/// runner adds before the replay so timers advance, once every test has
/// finished.
pub const TESTHARNESS_JS: &str = include_str!("replay_testharness.js");

/// `html` with its testharness.js and testharnessreport.js `<script src>`
/// elements replaced by inline scripts (the native-subset harness, and
/// nothing for the report), so script ordinals stay the same.
pub fn harness_markup(html: &str) -> String {
    script_markup_for_document(html, false, true)
}

fn script_markup_for_document(html: &str, svg: bool, harness: bool) -> String {
    let mut out = String::with_capacity(html.len() + TESTHARNESS_JS.len());
    let mut last = 0;
    for script in script_srcs(html) {
        let kind = if harness { harness_script(&script.src) } else { None };
        if kind.is_none() && !(svg && script.qualified) { continue; }
        out.push_str(&html[last..script.start]);
        match kind {
            Some(HarnessScript::Harness) => {
                out.push_str("<script>");
                if svg { out.push_str("<![CDATA["); }
                out.push_str(TESTHARNESS_JS);
                if svg { out.push_str("]]>"); }
            }
            Some(HarnessScript::Report) => out.push_str("<script>"),
            None => {
                // Replay extracts source with the HTML parser. Give it an
                // ordinary script element for the SVG test's XML helpers.
                out.push_str("<script");
                out.push_str(script.attributes);
                out.push('>');
            }
        }
        out.push_str("</script>");
        last = script.end;
    }
    out.push_str(&html[last..]);
    out
}

struct HarnessReport {
    subtests: Vec<Subtest>,
    error: Option<String>,
}

/// The subtests and harness-wide errors recorded in `doc`.
fn harness_results(doc: &Document) -> HarnessReport {
    let error = doc.get_element_by_id("__wc_testharness").and_then(|id| {
        doc.get_attribute(id, "data-harness-error")
            .map(|message| format!("promise_setup failed ({message})"))
            .or_else(|| doc.get_attribute(id, "data-harness-cleanup-error")
                .map(|message| format!("promise_test cleanup failed ({message})")))
    });
    let subtests = doc.query_selector_all("#__wc_testharness > div").into_iter().map(|id| {
        let attr = |name: &str| doc.get_attribute(id, name).unwrap_or_default();
        let status = match attr("data-status").as_str() {
            "RUNNING" => "TIMEOUT".to_string(),
            other => other.to_string(),
        };
        Subtest { name: attr("data-name"), status, message: attr("data-message") }
    }).collect();
    HarnessReport { subtests, error }
}

// ─── Markup rewriting (WPT server URLs, XML) ────────────────────────────────

/// Root-relative URLs in a WPT page name the WPT server root; this points
/// them at the local corpus (`root` is its `file://` URL).
/// `url(...)` values of a stylesheet made absolute: root-relative ones name
/// the WPT server root, so they point at the local corpus (`root`), and
/// relative ones resolve against the sheet's own folder (`sheet_dir`, a
/// `file://` URL ending in `/`), which an inlined copy of the sheet no
/// longer has.
fn localize_css_urls(css: &str, sheet_dir: &str, root: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(at) = rest.find("url(") {
        out.push_str(&rest[..at + 4]);
        rest = &rest[at + 4..];
        let trimmed = rest.trim_start();
        let (quote, body) = match trimmed.chars().next() {
            Some(q @ ('"' | '\'')) => (Some(q), &trimmed[1..]),
            _ => (None, trimmed),
        };
        let end = match quote {
            Some(q) => body.find(q),
            None => body.find(')'),
        };
        let Some(end) = end else { continue };
        let target = &body[..end];
        let absolute = if let Some(rooted) = target.strip_prefix('/') {
            format!("{root}{rooted}")
        } else if target.starts_with('#') || target.contains(':') || target.is_empty() {
            target.to_string()
        } else {
            format!("{sheet_dir}{target}")
        };
        if let Some(q) = quote { out.push(q); }
        out.push_str(&absolute);
        rest = &body[end..];
    }
    out.push_str(rest);
    out
}

/// A local stylesheet's text with its URLs absolute and its plain
/// `@import` statements (no media, layer or supports condition) replaced
/// by the imported sheets, recursively. `url` is the sheet's `file://` URL.
fn inline_stylesheet(url: &str, root: &str, depth: usize) -> Option<String> {
    let path = url.strip_prefix("file://")?;
    let css = std::fs::read_to_string(path).ok()?;
    let css = css.trim_start_matches('\u{feff}').to_string();
    let dir = format!("{}/", std::path::Path::new(path).parent()?.display());
    let dir = format!("file://{dir}");
    let css = localize_css_urls(&css, &dir, root);
    if depth > 4 || !css.contains("@import") {
        return Some(css);
    }
    let mut out = String::with_capacity(css.len());
    let mut rest = css.as_str();
    while let Some(at) = rest.find("@import") {
        out.push_str(&rest[..at]);
        let statement = &rest[at..];
        let Some(end) = statement.find(';') else { break };
        let (statement, after) = (&statement[..=end], &statement[end + 1..]);
        let spec = statement["@import".len()..statement.len() - 1].trim();
        let (target, tail) = if let Some(inner) = spec.strip_prefix("url(") {
            let close = inner.find(')').unwrap_or(inner.len());
            (inner[..close].trim().trim_matches(['"', '\'']).to_string(), inner[close.min(inner.len())..].trim_start_matches(')').trim())
        } else if let Some(q) = spec.chars().next().filter(|c| matches!(c, '"' | '\'')) {
            let inner = &spec[1..];
            let close = inner.find(q).unwrap_or(inner.len());
            (inner[..close].to_string(), inner[(close + 1).min(inner.len())..].trim())
        } else {
            (String::new(), spec)
        };
        // The imported sheet's URL, resolved like the sheet's own `url()`s.
        let target = if target.starts_with('/') { format!("{root}{}", &target[1..]) }
            else if target.contains(':') || target.is_empty() { target }
            else { format!("{dir}{target}") };
        match (tail.is_empty() && !target.is_empty()).then(|| inline_stylesheet(&target, root, depth + 1)).flatten() {
            Some(imported) => out.push_str(&imported),
            None => out.push_str(statement),
        }
        rest = after;
    }
    out.push_str(rest);
    Some(out)
}

/// `<link rel=stylesheet href>` elements naming local files become
/// `<style>` elements holding the sheet (`inline_stylesheet`): a
/// root-relative `url(/fonts/Ahem.ttf)` inside an external sheet then
/// reaches the local corpus like one in the page does (css-variables
/// `variable-external-font-face-01`). `page_dir` resolves relative hrefs;
/// `root` is the corpus root as a `file://` URL ending in `/`.
pub(crate) fn inline_linked_stylesheets(html: &str, page_dir: &std::path::Path, root: &str) -> String {
    if !html.contains("<link") { return html.to_string(); }
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(at) = rest.find("<link") {
        let Some(end) = tag_close(rest, at) else { break };
        let tag = &rest[at..=end];
        out.push_str(&rest[..at]);
        rest = &rest[end + 1..];
        let attr = |name: &str| -> Option<String> {
            let mut search = &tag[5..];
            loop {
                let pos = search.find(name)?;
                let before_ok = pos == 0 || search[..pos].ends_with(|c: char| c.is_whitespace());
                let after = &search[pos + name.len()..];
                if before_ok && after.trim_start().starts_with('=') {
                    let value = after.trim_start()[1..].trim_start();
                    return Some(match value.chars().next()? {
                        q @ ('"' | '\'') => value[1..].split(q).next()?.to_string(),
                        _ => value.split(|c: char| c.is_whitespace() || c == '>' || c == '/').next()?.to_string(),
                    });
                }
                search = &search[pos + name.len()..];
            }
        };
        let is_sheet = attr("rel").is_some_and(|rel| rel.split_ascii_whitespace().any(|t| t.eq_ignore_ascii_case("stylesheet")))
            && attr("type").is_none_or(|t| t.trim().is_empty() || t.eq_ignore_ascii_case("text/css"));
        let href = attr("href").map(|h| h.split(['?', '#']).next().unwrap_or("").to_string()).filter(|h| !h.is_empty());
        let inlined = match (is_sheet, href) {
            (true, Some(href)) => {
                let url = if href.starts_with("file://") { href }
                    else if href.contains(':') { String::new() }
                    else { format!("file://{}", page_dir.join(&href).display()) };
                inline_stylesheet(&url, root, 0)
            }
            _ => None,
        };
        match inlined {
            Some(css) => {
                out.push_str("<style");
                if let Some(media) = attr("media") {
                    out.push_str(&format!(" media=\"{media}\""));
                }
                out.push('>');
                out.push_str(&css);
                out.push_str("</style>");
            }
            None => out.push_str(tag),
        }
    }
    out.push_str(rest);
    out
}

pub(crate) fn localize_urls(mut html: String, root: &str) -> String {
    for (from, to) in [("href=\"/", "href=\""), ("src=\"/", "src=\""), ("href='/", "href='"),
        ("src='/", "src='"), ("url(/", "url("), ("url(\"/", "url(\""), ("url('/", "url('"),
        // `srcset` and the string form of `image-set()` name URLs too.
        ("srcset=\"/", "srcset=\""), ("srcset='/", "srcset='"),
        ("image-set(\"/", "image-set(\""), ("image-set('/", "image-set('"),
        // A video's poster image and an `<object>`'s resource (HTML §4.8.9,
        // §4.8.7; css-borders `corner-shape-video-border`).
        ("poster=\"/", "poster=\""), ("poster='/", "poster='"), (" data=\"/", " data=\""), (" data='/", " data='")] {
        html = html.replace(from, &format!("{to}{root}"));
    }
    // A `srcset` is a comma-separated candidate list (HTML §4.8.4.2): every
    // root-relative candidate URL is localized, not just the first.
    for quote in ['"', '\''] {
        let open = format!("srcset={quote}");
        let mut out = String::with_capacity(html.len());
        let mut rest = html.as_str();
        while let Some(at) = rest.find(&open) {
            let start = at + open.len();
            out.push_str(&rest[..start]);
            let end = rest[start..].find(quote).map_or(rest.len(), |len| start + len);
            let value = rest[start..end].split(',').map(|candidate| {
                let trimmed = candidate.trim_start();
                match trimmed.strip_prefix('/') {
                    Some(path) if !path.starts_with('/') => format!("{}{root}{path}", &candidate[..candidate.len() - trimmed.len()]),
                    _ => candidate.to_string(),
                }
            }).collect::<Vec<_>>().join(",");
            out.push_str(&value);
            rest = &rest[end..];
        }
        out.push_str(rest);
        html = out;
    }
    if html.contains("pipe=trickle(") { html = delay_trickled_urls(html); }
    html
}

/// wptserve's `?pipe=trickle(dN)` delays a resource by N seconds; one of 5 s
/// or more is still loading at the screenshot (css-masking
/// `backdrop-filter-mask-image-while-loading`). A local read ignores the
/// query, so the URL gets an unreadable path and stays pending.
#[inline(never)]
fn delay_trickled_urls(html: String) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html.as_str();
    while let Some(at) = rest.find("?pipe=trickle(d") {
        let digits: String = rest[at + 15..].chars().take_while(char::is_ascii_digit).collect();
        out.push_str(&rest[..at]);
        if digits.parse::<u32>().is_ok_and(|seconds| seconds >= 5) { out.push_str(".wptserve-trickle"); }
        out.push_str("?pipe=trickle(d");
        rest = &rest[at + 15..];
    }
    out.push_str(rest);
    out
}

/// An `<iframe>`'s content is fallback for user agents without frames
/// (HTML §4.8.5) and never renders; the engine lays it out as children, so
/// the probe drops it.
/// The index of the `>` that ends the tag opening at `at`, skipping quoted
/// attribute values (an `<iframe srcdoc="<style>…">` holds `>` in its
/// markup; css-highlight-api `custom-highlight-painting-iframe-*`).
pub fn tag_close(html: &str, at: usize) -> Option<usize> {
    let bytes = html.as_bytes();
    let mut i = at;
    let mut quote = None;
    while i < bytes.len() {
        match (quote, bytes[i]) {
            (Some(q), b) if b == q => quote = None,
            (Some(_), _) => {}
            (None, b'"' | b'\'') => quote = Some(bytes[i]),
            (None, b'>') => return Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}

pub(crate) fn strip_iframe_fallback(html: &str) -> String {
    use crate::css::find_case_insensitive;
    use crate::html::tokenizer::{ContentModel, Token, TokenScan, html_content_model, next_complete_token_with_scan};

    if find_case_insensitive(html, "<iframe").is_none() { return html.to_string(); }
    let mut out = String::with_capacity(html.len());
    let mut copied = 0;
    let mut cursor = 0;
    let mut scan = TokenScan::default();
    while let Some(at) = html[cursor..].find('<').map(|offset| cursor + offset) {
        let Some(token) = next_complete_token_with_scan(&html[at..], &mut scan) else { break };
        cursor = at + token.end;
        let Token::OpenTag { tag, self_closing: false, .. } = token.token else { continue };
        let Some(model) = html_content_model(&tag) else { continue };
        if model == ContentModel::PlainText { break; }
        // Raw-text and RCDATA contents are opaque to this markup rewrite.
        // Accept only an end tag with the actual element name.
        let prefix = format!("</{tag}");
        let mut search = cursor;
        let close = loop {
            let Some(at) = find_case_insensitive(&html[search..], &prefix).map(|offset| search + offset)
                else { break None };
            let after = at + prefix.len();
            if matches!(html.as_bytes().get(after), Some(b'>' | b'/' | b' ' | b'\t' | b'\n' | b'\r' | 0x0c)) {
                break Some(at);
            }
            search = after;
        };
        let Some(close) = close else { break };
        if tag == "iframe" {
            out.push_str(&html[copied..cursor]);
            copied = close;
        }
        cursor = close;
    }
    out.push_str(&html[copied..]);
    out
}

/// Rewrites `svg:`-prefixed elements to plain SVG ones and `<tag .../>`
/// of non-void HTML elements to `<tag ...></tag>`, as an XML parser reads them.
pub(crate) fn xml_to_html(xml: &str) -> String {
    let xml = if xml.contains("xmlns:svg") { xml.replace("<svg:", "<").replace("</svg:", "</") } else { xml.to_string() };
    const VOID: [&str; 14] = ["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta",
        "param", "source", "track", "wbr"];
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml.as_str();
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let Some(end) = rest.find('>') else { break };
        let tag = &rest[..=end];
        let name: String = tag[1..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
        if tag.ends_with("/>") && !name.is_empty() && !VOID.contains(&name.to_ascii_lowercase().as_str()) {
            out.push_str(&tag[..tag.len() - 2]);
            out.push_str(&format!("></{name}>"));
        } else {
            out.push_str(tag);
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    // An XML document is never in quirks mode (HTML §13.2.6.4.1 applies to
    // the HTML parser only): without a doctype the HTML parser would put
    // it there (`box-sizing: border-box` text areas in
    // `flexbox-basic-textarea-horiz-001`).
    if !out.to_ascii_lowercase().contains("<!doctype") { out.insert_str(0, "<!DOCTYPE html>"); }
    // An XML document without a `body` element has none: its content are
    // children of the root (WPT css-ruby `root-ruby`, whose root is the
    // ruby container). The HTML parser adds a `body`; it generates no box.
    if !out.to_ascii_lowercase().contains("<body") {
        let at = out.to_ascii_lowercase().find("<!doctype").and_then(|at| out[at..].find('>').map(|end| at + end + 1))
            .unwrap_or(0);
        out.insert_str(at, "<style>body{display:contents}</style>");
    }
    strip_xml_style_comments(&decode_xml_script_entities(&out))
}

/// An XML comment inside `<style>` is a comment node, not style text; the
/// HTML parser keeps it as text, where its words prefix and void the next
/// rule (WPT css-flexbox `flexbox-margin-auto-horiz-001-ref`).
fn strip_xml_style_comments(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(at) = rest.find("<style") {
        let Some(open_end) = rest[at..].find('>').map(|end| at + end + 1) else { break };
        let Some(close) = rest[open_end..].find("</style>").map(|end| open_end + end) else { break };
        out.push_str(&rest[..open_end]);
        let mut sheet = &rest[open_end..close];
        while let Some(start) = sheet.find("<!--") {
            out.push_str(&sheet[..start]);
            sheet = sheet[start..].find("-->").map_or("", |end| &sheet[start + end + 3..]);
        }
        out.push_str(sheet);
        rest = &rest[close..];
    }
    out.push_str(rest);
    out
}

/// An XML `<script>`'s or `<style>`'s text is parsed character data, so
/// `&lt;` there is `<` (CSS2 `first-letter-dynamic-001`: `for (var i = 0;
/// i &lt; 25; ++i)`; CSS2 `inline-block-zorder-005`: `div#test &gt; span`);
/// the HTML parser keeps script and style text raw.
fn decode_xml_script_entities(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    loop {
        let script = rest.find("<script");
        let style = rest.find("<style");
        let Some(at) = script.into_iter().chain(style).min() else { break };
        let closing = if Some(at) == script { "</script>" } else { "</style>" };
        let Some(open_end) = rest[at..].find('>').map(|end| at + end + 1) else { break };
        let Some(close) = rest[open_end..].find(closing).map(|end| open_end + end) else { break };
        out.push_str(&rest[..open_end]);
        out.push_str(&rest[open_end..close].replace("&lt;", "<").replace("&gt;", ">")
            .replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&"));
        rest = &rest[close..];
        out.push_str(closing);
        rest = &rest[closing.len()..];
    }
    out.push_str(rest);
    out
}

/// Whether a reftest's scripts only end `reftest-wait`: once every
/// `classList.remove('reftest-wait')` / `className = ""` is taken out, none
/// names a DOM, style or scrolling API (`probe_wpt_reftests`).
fn reftest_wait_only(html: &str) -> bool {
    let mut scripts = String::new();
    for part in html.split("<script").skip(1) {
        let Some((head, rest)) = part.split_once('>') else { return false };
        if head.contains("src") { return false }
        scripts.push_str(rest.split("</script>").next().unwrap_or(""));
    }
    let mut rest: String = scripts.split_whitespace().collect();
    for end in ["document.documentElement.classList.remove('reftest-wait')",
        "document.documentElement.classList.remove(\"reftest-wait\")",
        "document.documentElement.className=''", "document.documentElement.className=\"\""] {
        rest = rest.replace(end, "");
    }
    const TOUCHES: [&str; 24] = ["className", "classList", "style", "append", "insert", "remove", "textContent",
        "innerHTML", "innerText", "outerHTML", "Attribute", "createElement", "replace", "data", "value", "scroll",
        "focus", "src", "href", "import", "animate", "CSS.", "Selection", "getElementById"];
    !TOUCHES.iter().any(|name| rest.contains(name))
}

// ─── Print reftests and the incremental oracle ─────────────────────────────

/// WPT print reftests: `-print` ends the file name before its extensions,
/// or a directory is named `print` (`docs/writing-tests/print-reftests.md`).
pub fn is_print_reftest(path: &std::path::Path) -> bool {
    let stem = path.file_name().and_then(|name| name.to_str()).and_then(|name| name.split('.').next());
    stem.is_some_and(|stem| stem.ends_with("-print"))
        || path.parent().is_some_and(|dir| dir.components().any(|part| part.as_os_str() == "print"))
}

/// Selects the `print` media type while alive (process-global), restoring
/// the previous type on drop, panics included.
pub struct PrintMediaScope(bool);

impl PrintMediaScope {
    pub fn enter(print: bool) -> Self {
        let previous = crate::css::print_media();
        crate::css::set_print_media(print || previous);
        Self(previous)
    }
}

impl Drop for PrintMediaScope {
    fn drop(&mut self) { crate::css::set_print_media(self.0); }
}

/// `<meta name=reftest-pages content="-2,4,6-">`: the 1-based pages a print
/// reftest compares; `None` compares all.
pub(crate) fn reftest_pages(html: &str) -> Option<Vec<(usize, usize)>> {
    let tag = html.split("<meta").skip(1).map(|tag| &tag[..tag.find('>').unwrap_or(tag.len())])
        .find(|tag| tag.contains("reftest-pages"))?;
    let at = tag.find("content=")? + 8;
    let rest = &tag[at..];
    let content = match rest.chars().next()? {
        quote @ ('"' | '\'') => &rest[1..][..rest[1..].find(quote)?],
        _ => rest.split_whitespace().next()?,
    };
    content.split(',').map(str::trim).filter(|item| !item.is_empty()).map(|item| {
        let bound = |text: &str, open: usize| if text.trim().is_empty() { Some(open) } else { text.trim().parse().ok() };
        match item.split_once('-') {
            Some((from, to)) => Some((bound(from, 1)?, bound(to, usize::MAX)?)),
            None => item.parse().ok().map(|page| (page, page)),
        }
    }).collect()
}

/// The printer's safe printable inset a print reftest asks for with
/// `<meta name="safe-printable-inset" content="<cm>">` (WPT css-page
/// `tentative/safe-printable-inset-*`), in CSS px; 0 without one.
fn safe_printable_inset(html: &str) -> f32 {
    let Some(at) = html.find("name=\"safe-printable-inset\"") else { return 0.0 };
    let tag_start = html[..at].rfind('<').unwrap_or(at);
    let tag = &html[tag_start..html[at..].find('>').map_or(html.len(), |end| at + end)];
    let Some(content) = tag.find("content=\"").map(|start| &tag[start + 9..]) else { return 0.0 };
    content.split('"').next().and_then(|value| value.trim().parse::<f32>().ok())
        .filter(|cm| cm.is_finite() && *cm >= 0.0).map_or(0.0, |cm| cm * 96.0 / 2.54)
}

/// Stacks the selected pages top to bottom into one image (as wide as the
/// widest), so page count and size take part in the comparison.
fn stack_pages(pages: Vec<Pixmap>, ranges: &Option<Vec<(usize, usize)>>) -> Pixmap {
    let pages: Vec<Pixmap> = pages.into_iter().enumerate()
        .filter(|(index, _)| ranges.as_ref().is_none_or(|ranges|
            ranges.iter().any(|&(from, to)| (from..=to).contains(&(index + 1)))))
        .map(|(_, page)| page).collect();
    let width = pages.iter().map(Pixmap::width).max().unwrap_or(1);
    let height = pages.iter().map(Pixmap::height).sum::<u32>().max(1);
    let mut sheet = Pixmap::new(width, height).unwrap();
    let mut y = 0;
    for page in &pages {
        sheet.draw_pixmap(0, y as i32, page.as_ref(), &tiny_skia::PixmapPaint::default(),
            tiny_skia::Transform::identity(), None);
        y += page.height();
    }
    sheet
}

/// One selection boundary, carried into the INCR oracle: the child-index
/// path from the document element, the offset, the node type, and a text
/// node's data (checked against the re-parsed node).
type OracleBoundary = (Vec<usize>, usize, u16, String);

struct OracleSelection {
    start: OracleBoundary,
    end: OracleBoundary,
    backward: Option<bool>,
}

struct OracleSvgHover {
    hosts: Vec<Vec<usize>>,
    leaf: Vec<usize>,
}

/// Document state a replayed script leaves that serialized markup drops,
/// carried into the INCR oracle: the CSSOM rules of each sheet (rule edits
/// do not rewrite `<style>` text), the URL fragment (`:target`, and
/// `::target-text` through its `:~:` directive), the focused element, live
/// text control values and selections, plus direct HTML root Text and the
/// document selection, or why the selection cannot be carried (an editor selection
/// without a DOM range, a boundary outside the document element).
#[derive(Default)]
struct OracleState {
    sheets: Vec<Vec<String>>,
    properties: Vec<crate::css::PropertyRegistration>,
    paint_modules: Option<crate::dom::paint_worklet::ReplayPaintModules>,
    root_text: Vec<(usize, String)>,
    fragment: Option<String>,
    focus: Option<(Vec<usize>, bool)>,
    control_values: Vec<(Vec<usize>, String)>,
    controls: Vec<(Vec<usize>, u32, u32, &'static str)>,
    submission_controls: Vec<Vec<usize>>,
    validation_report: Option<(Vec<usize>, crate::dom::validation_api::ValidationReport)>,
    selection: Option<Result<OracleSelection, &'static str>>,
    svg_hover: Option<Result<OracleSvgHover, &'static str>>,
}

/// `node`'s child-index path from the document element.
fn oracle_node_path(doc: &Document, node: u32) -> Option<Vec<usize>> {
    let root = doc.document_element()?;
    let (mut path, mut at) = (Vec::new(), node);
    while at != root {
        let parent = doc.parent_node(at);
        if parent == 0 || crate::dom::events::is_document_target(parent) { return None; }
        path.push(doc.child_nodes(parent).iter().position(|&child| child == at)?);
        at = parent;
    }
    path.reverse();
    Some(path)
}

fn oracle_resolve_path(doc: &Document, path: &[usize]) -> Option<u32> {
    let mut node = doc.document_element()?;
    for &index in path { node = *doc.child_nodes(node).get(index)?; }
    Some(node)
}

/// Describe the virtual hover by the real use hosts and leaf in source order.
#[inline(never)]
fn oracle_svg_hover(doc: &Document) -> Option<OracleSvgHover> {
    let path = doc.svg_use_hover_path();
    let mut hosts = vec![oracle_node_path(doc, path.first()?.outer_host)?];
    for pair in path.windows(2) {
        if pair[1].corresponding.is_none() {
            hosts.push(oracle_node_path(doc, pair[0].corresponding?)?);
        }
    }
    Some(OracleSvgHover { hosts, leaf: oracle_node_path(doc, path.last()?.corresponding?)? })
}

/// Restore CSS hover with event identities belonging to the new document.
#[inline(never)]
fn apply_oracle_svg_hover(doc: &mut Document, hover: &OracleSvgHover) -> Option<()> {
    let steps = hover.hosts.iter().map(|path| {
        let host = oracle_resolve_path(doc, path)?;
        let root = doc.svg_hit_use_target(host)?;
        Some(crate::svg::instance::SvgUseStep { host, root })
    }).collect::<Option<Vec<_>>>()?;
    let host = steps.first()?.host;
    let leaf = oracle_resolve_path(doc, &hover.leaf)?;
    let path = doc.resolve_svg_use_event_path(&crate::svg::instance::SvgUseHit { steps, leaf })?;
    doc.set_svg_use_hover_path(Some(path));
    doc.prev_hovered_box = doc.hovered_box;
    doc.hovered_box = host;
    doc.hover_changed = true;
    Some(())
}

fn oracle_sheets(doc: &Document) -> Vec<Vec<String>> {
    (0..512).map_while(|sheet| doc.sheet_css_rules(sheet)).collect()
}

fn oracle_state(doc: &Document) -> OracleState {
    let fragment = doc.navigation_url.as_deref().and_then(|url| url.split_once('#')).map(|(_, f)| f.to_owned());
    let fragment = match (fragment, doc.highlights.text_directive()) {
        (fragment, Some(directive)) => Some(format!("{}:~:{directive}", fragment.unwrap_or_default())),
        (fragment, None) => fragment,
    };
    let boundary = |node: u32, offset: usize| -> Option<OracleBoundary> {
        let kind = doc.node_type(node);
        Some((oracle_node_path(doc, node)?, offset, kind, if kind == 3 { doc.text_content(node) } else { String::new() }))
    };
    let selection = match doc.dom_selection_snapshot() {
        Some((range, backward)) => Some(boundary(range.start_container, range.start_offset)
            .zip(boundary(range.end_container, range.end_offset))
            .map(|(start, end)| OracleSelection { start, end, backward })
            .ok_or("unmappable selection")),
        None if doc.editor.has_selection() => Some(Err("unmappable selection")),
        None => None,
    };
    let mut control_values = Vec::new();
    let mut controls = Vec::new();
    let mut submission_controls = Vec::new();
    for control in doc.query_selector_all("input, textarea, select") {
        let Some(node) = doc.get_node(control) else { continue; };
        if node.data.contains_key(crate::dom::validation_api::SUBMISSION_USER_VALIDITY)
            && let Some(path) = oracle_node_path(doc, control)
        {
            submission_controls.push(path);
        }
        if node.tag == "select" { continue; }
        if node.dirty_value && let Some(value) = node.value_state.as_ref()
            && let Some(path) = oracle_node_path(doc, control)
        {
            control_values.push((path, value.clone()));
        }
        if let (Some(start), Some(end)) = (doc.selection_start(control), doc.selection_end(control))
            && start != end && let Some(path) = oracle_node_path(doc, control)
        {
            controls.push((path, start, end, doc.selection_direction(control).unwrap_or("none")));
        }
    }
    let focus = doc.active_element().and_then(|id| oracle_node_path(doc, id))
        .map(|path| (path, doc.keyboard_focus));
    let validation_report = doc.validation_report().and_then(|report| {
        oracle_node_path(doc, report.node_id).map(|path| (path, report.clone()))
    });
    let root_text = if doc.kind() == crate::types::DocumentKind::Html && doc.root.tag == "html" {
        doc.document_element().into_iter().flat_map(|root| doc.child_nodes(root))
            .enumerate().filter(|(_, id)| doc.node_type(*id) == 3)
            .map(|(index, id)| (index, doc.text_content(id))).collect()
    } else {
        Vec::new()
    };
    let paint_modules = doc.worklets.as_deref().and_then(|worklets| worklets.paint.replay_modules.clone());
    OracleState { sheets: oracle_sheets(doc), properties: doc.script_property_registrations().to_vec(),
        paint_modules, root_text, fragment, focus, control_values, controls,
        submission_controls, validation_report, selection,
        svg_hover: (!doc.svg_use_hover_path().is_empty() && doc.stylesheet.has_hover_selectors())
            .then(|| oracle_svg_hover(doc).ok_or("unmappable SVG use hover")) }
}

fn oracle_markup(doc: &Document, state: &OracleState) -> String {
    if state.root_text.is_empty() {
        doc.document_element().map(|root| doc.outer_html(root)).unwrap_or_default()
    } else {
        crate::html::serializer::serialize_html_root_without_text(doc)
    }
}

/// Applies `state` to the re-parsed document; `Err` names why it cannot.
fn apply_oracle_state(doc: &mut Document, state: &OracleState) -> Result<(), &'static str> {
    if !state.root_text.is_empty() {
        let root = doc.document_element().ok_or("unmappable root text")?;
        for (index, data) in &state.root_text {
            let children = doc.child_nodes(root);
            if *index > children.len() { return Err("unmappable root text"); }
            let text = doc.create_text_node(data);
            if let Some(&reference) = children.get(*index) {
                doc.insert_before(root, text, reference);
            } else {
                doc.append_child(root, text);
            }
        }
    }
    let sheets = oracle_sheets(doc);
    if sheets.len() != state.sheets.len() { return Err("cssom sheet count"); }
    for (index, (fresh, carried)) in sheets.iter().zip(&state.sheets).enumerate() {
        if fresh == carried { continue; }
        for rule in (0..fresh.len()).rev() {
            doc.sheet_delete_rule(index, rule).map_err(|_| "cssom rule")?;
        }
        for (rule, text) in carried.iter().enumerate() {
            doc.sheet_insert_rule(index, text, rule).map_err(|_| "cssom rule")?;
        }
    }
    for property in &state.properties {
        doc.register_property(&property.name, &property.syntax, property.inherits, property.initial_value.as_deref())
            .map_err(|_| "script custom property registration")?;
    }
    if let Some(fragment) = &state.fragment { doc.set_url_fragment(fragment); }
    if let Some(hover) = &state.svg_hover {
        apply_oracle_svg_hover(doc, hover.as_ref().map_err(|why| *why)?)
            .ok_or("unmappable SVG use hover")?;
    }
    for (path, value) in &state.control_values {
        let control = oracle_resolve_path(doc, path).filter(|&id| matches!(doc.tag_name(id), Some("input" | "textarea")))
            .ok_or("unmappable control value")?;
        doc.set_value(control, value);
    }
    let submission_controls: Vec<_> = state.submission_controls.iter().map(|path| {
        oracle_resolve_path(doc, path)
            .filter(|&id| matches!(doc.tag_name(id), Some("input" | "textarea" | "select")))
            .ok_or("unmappable submission control")
    }).collect::<Result<_, _>>()?;
    doc.mark_submission_user_validity(&submission_controls);
    if let Some((path, keyboard)) = &state.focus {
        doc.keyboard_focus = *keyboard;
        doc.focus(oracle_resolve_path(doc, path).ok_or("unmappable focus")?);
    }
    if let Some((path, report)) = &state.validation_report {
        let control = oracle_resolve_path(doc, path).ok_or("unmappable validation report")?;
        if !doc.restore_validation_report(control, report) { return Err("unmappable validation report"); }
    }
    for (path, start, end, direction) in &state.controls {
        let control = oracle_resolve_path(doc, path).ok_or("unmappable control selection")?;
        if !doc.set_selection_range(control, *start, *end, Some(direction)) { return Err("unmappable control selection"); }
    }
    let Some(selection) = &state.selection else { return Ok(()) };
    let selection = selection.as_ref().map_err(|why| *why)?;
    let resolve = |doc: &Document, (path, offset, kind, text): &OracleBoundary| -> Option<(u32, usize)> {
        let node = oracle_resolve_path(doc, path)?;
        (doc.node_type(node) == *kind && *offset <= doc.node_length(node)
            && (*kind != 3 || doc.text_content(node) == *text)).then_some((node, *offset))
    };
    let (Some(start), Some(end)) = (resolve(doc, &selection.start), resolve(doc, &selection.end)) else {
        return Err("unmappable selection");
    };
    doc.restore_dom_selection(
        crate::dom::range::RangeState {
            start_container: start.0,
            start_offset: start.1,
            end_container: end.0,
            end_offset: end.1,
        },
        selection.backward,
    );
    Ok(())
}

// ─── The runner ─────────────────────────────────────────────────────────────

/// How a page's scripts ran.
enum ScriptRun {
    Off,
    Replayed(script_replay::ReplayInfo, String, OracleState),
    Unsupported(String),
}

/// The print setup and page selection shared by a replay and its fresh oracle.
struct PrintReftest {
    setup: crate::layout::paged::PageSetup,
    viewport: (f32, f32),
    pages: Option<Vec<(usize, usize)>>,
}

/// A rendered page: its pixels, how its scripts ran, and the subtests the
/// native testharness recorded (a testharness page only).
struct RenderedPage {
    pixmap: Pixmap,
    source: Option<(String, Url)>,
    run: ScriptRun,
    harness: Option<HarnessReport>,
    print: Option<PrintReftest>,
}

enum RenderStep {
    Painted(RenderedPage),
    Navigate(Url, script_replay::ReplayInfo),
}

struct LoadedMarkup {
    path: PathBuf,
    html: String,
    // The committed URL for served pages and offline reftest links.
    document_url: Option<Url>,
}

impl LoadedMarkup {
    fn served_url(&self) -> Option<&Url> {
        self.document_url.as_ref().filter(|url| matches!(url.scheme(), "http" | "https"))
    }

    fn base_url(&self) -> Option<String> {
        if let Some(url) = self.served_url() { return Some(url.to_string()); }
        Some(format!("file://{}/", self.path.parent()?.display()))
    }

    fn page_url(&self) -> Option<Url> {
        self.document_url.clone().or_else(|| Url::from_file_path(&self.path).ok())
    }

    fn localize(&self, html: String, root: &str) -> String {
        if self.served_url().is_some() { html } else { localize_urls(html, root) }
    }
}

/// One reference comparison while a file is evaluated.
struct Edge { matching: bool, href: String, differing: usize, pass: bool, reference: Pixmap }

/// The page and host services supplied to a scripted reftest backend.
pub struct PageScriptContext<'a, 'host> {
    pub html: &'a str,
    pub document: &'a mut Document,
    pub renderer: &'a mut Renderer,
    pub page_dir: &'a Path,
    pub wpt_root: &'a Path,
    pub frames: &'a mut Vec<script_replay::FrameDoc>,
    pub load_frame: &'a mut script_replay::FrameLoader<'host>,
    pub windows: Option<&'a mut dyn script_replay::WindowHost>,
}

#[doc(hidden)]
pub struct ParserScriptSource<'a> {
    pub html: &'a str,
    pub renderer: &'a mut Renderer,
    pub base_url: &'a str,
    pub page_dir: &'a Path,
    pub wpt_root: &'a Path,
    pub page_url: Url,
    pub viewport: (f32, f32),
    pub harness: bool,
    pub comparison: bool,
}

#[doc(hidden)]
pub struct ParsedScriptPage {
    pub document: Document,
    pub continuation: Box<dyn ParserScriptContinuation>,
}

#[doc(hidden)]
pub trait ParserScriptContinuation {
    fn finish(
        self: Box<Self>,
        page: PageScriptContext<'_, '_>,
        frame_pages: Vec<FrameScriptPage>,
        loader: &mut FrameTaskLoader<'_>,
    ) -> Result<Option<script_replay::ReplayInfo>, String>;
}

/// Executes a page's scripts and drives tasks until it is ready to paint.
/// Return `Ok(None)` when there are no scripts, or an error when the page
/// needs a capability the backend cannot provide.
pub trait PageScriptEngine {
    fn run_page(&self, page: PageScriptContext<'_, '_>) -> Result<Option<script_replay::ReplayInfo>, String>;

    #[doc(hidden)]
    fn parse_page_scripts(&self, _: ParserScriptSource<'_>) -> Result<Option<ParsedScriptPage>, String> {
        Ok(None)
    }

    #[doc(hidden)]
    fn runs_frame_tasks(&self) -> bool { false }

    #[doc(hidden)]
    fn run_page_with_frame_tasks(&self, page: PageScriptContext<'_, '_>, _: Vec<FrameScriptPage>, _: &mut FrameTaskLoader<'_>)
        -> Result<Option<script_replay::ReplayInfo>, String>
    {
        self.run_page(page)
    }
}

#[doc(hidden)]
pub type FrameTaskLoader<'a> = dyn FnMut(&Document, u32, Option<&FrameLocationNavigation>)
    -> Option<(script_replay::FrameDoc, FrameScriptPage)> + 'a;

#[doc(hidden)]
pub struct FrameLocationNavigation {
    pub(crate) base: String,
    pub(crate) href: String,
    pub(crate) local_source: Option<PathBuf>,
}

#[derive(Clone)]
pub(crate) enum FrameAccessOrigin {
    Inherited,
    Local(PathBuf),
    Http(String),
    Opaque,
}

struct FramePaintOrigin {
    origin: FrameAccessOrigin,
    sandboxed: bool,
}

#[derive(Default)]
struct LoadedFramePaintOrigins {
    documents: std::collections::HashMap<u64, FramePaintOrigin>,
    current_frames: std::collections::HashMap<(u64, u32), u64>,
}

/// Origin attestations produced by this render's actual frame loaders.
struct FramePaintOrigins {
    root: (u64, FrameAccessOrigin),
    local_corpus: Option<PathBuf>,
    loaded: RefCell<LoadedFramePaintOrigins>,
}

impl FramePaintOrigins {
    fn new(root: &Document, page_url: Option<&Url>, wpt_root: &Path) -> Self {
        let root_origin = page_url.map_or(FrameAccessOrigin::Opaque, |url| {
            if url.scheme() == "file" {
                return url.to_file_path().ok().and_then(|path| path.canonicalize().ok())
                    .map_or(FrameAccessOrigin::Opaque, FrameAccessOrigin::Local);
            }
            let origin = url.origin().ascii_serialization();
            if origin == "null" { FrameAccessOrigin::Opaque } else { FrameAccessOrigin::Http(origin) }
        });
        let local_corpus = matches!(root_origin, FrameAccessOrigin::Local(_))
            .then(|| wpt_root.canonicalize().ok()).flatten();
        Self { root: (root.document_serial, root_origin), local_corpus, loaded: RefCell::default() }
    }

    fn origin_for<'a>(&'a self, loaded: &'a LoadedFramePaintOrigins, serial: u64) -> Option<&'a FrameAccessOrigin> {
        if serial == self.root.0 { return Some(&self.root.1); }
        loaded.documents.get(&serial).map(|document| &document.origin)
    }

    fn sandboxed(&self, document: &Document) -> bool {
        self.loaded.borrow().documents.get(&document.document_serial).is_some_and(|loaded| loaded.sandboxed)
    }

    fn register(&self, parent: &Document, owner: u32, child: &Document, origin: &FrameAccessOrigin, sandboxed: bool) {
        let mut loaded = self.loaded.borrow_mut();
        let origin = if sandboxed {
            FrameAccessOrigin::Opaque
        } else if matches!(origin, FrameAccessOrigin::Inherited) {
            self.origin_for(&loaded, parent.document_serial).cloned().unwrap_or(FrameAccessOrigin::Opaque)
        } else {
            origin.clone()
        };
        let owner = (parent.document_serial, owner);
        if let Some(previous) = loaded.current_frames.insert(owner, child.document_serial)
            && previous != child.document_serial
        {
            loaded.documents.remove(&previous);
        }
        loaded.documents.insert(child.document_serial, FramePaintOrigin { origin, sandboxed });
    }

    fn allows_svg_filter(&self, parent: &Document, frame: &script_replay::FrameDoc) -> bool {
        let loaded = self.loaded.borrow();
        if loaded.current_frames.get(&(parent.document_serial, frame.iframe)) != Some(&frame.doc.document_serial)
            || !parent.is_connected(frame.iframe)
            || script_replay::frame_source(parent, frame.iframe) != frame.source
        {
            return false;
        }
        let first = self.origin_for(&loaded, parent.document_serial);
        let second = self.origin_for(&loaded, frame.doc.document_serial);
        match (first, second) {
            (Some(FrameAccessOrigin::Http(first)), Some(FrameAccessOrigin::Http(second))) =>
                first != "null" && first == second,
            (Some(FrameAccessOrigin::Local(first)), Some(FrameAccessOrigin::Local(second))) =>
                self.local_corpus.as_ref().is_some_and(|root| first.starts_with(root) && second.starts_with(root)),
            _ => false,
        }
    }
}

#[doc(hidden)]
pub struct FrameScriptPage {
    pub(crate) owner: u32,
    pub(crate) html: String,
    pub(crate) directory: PathBuf,
    /// Committed URL for a served or local-file child. Inline served documents inherit it.
    pub(crate) document_url: Option<Url>,
    pub(crate) access_origin: FrameAccessOrigin,
}

/// Renders tests and references and compares them (see the module docs).
/// One system font scan; each page gets a fresh renderer, because a
/// renderer retains paint state between documents.
pub struct Runner {
    script_engine: Box<dyn PageScriptEngine>,
    config: RunnerConfig,
    locale: String,
    db: cosmic_text::fontdb::Database,
    /// The width settling lays pages out at: the 800px viewport, or a print
    /// test's page area.
    settle_w: Cell<f32>,
    unsupported: UnsupportedLog,
    log: Box<dyn Fn(&str)>,
    /// Receives the phase a page is in (see [`Runner::set_phase_hook`]).
    phase_hook: RefCell<Option<Box<dyn Fn(&str)>>>,
}

impl Runner {
    /// `log` receives the probe's progress lines (`START`,
    /// `SCRIPT-UNSUPPORTED`, `INCR-DIFF`, result lines) as they happen.
    pub fn new(config: RunnerConfig, log: Box<dyn Fn(&str)>) -> Self {
        Self::with_script_engine(config, log, Box::new(ContextScriptEngine))
    }

    pub fn with_script_engine(
        mut config: RunnerConfig,
        log: Box<dyn Fn(&str)>,
        script_engine: Box<dyn PageScriptEngine>,
    ) -> Self {
        // The debug probe locates WPT with `data/wpt/wpt`, while its
        // test lists contain canonical absolute paths. Give both the same
        // file origin before mapping runtime root-relative URLs.
        if !config.wpt_root.as_os_str().is_empty()
            && let Ok(root) = std::fs::canonicalize(&config.wpt_root)
        {
            config.wpt_root = root;
        }
        let wpt = &config.wpt_root;
        let mut fonts = webcanvas::fonts::new_font_system();
        let _ = fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf"));
        // The CSSTest fonts (`fonts/CSSTest/`) are installed fonts in a WPT run
        // (css-fonts `font-family-name-*`, `font-weight-{bolder,lighter,normal}-001`).
        fonts.db_mut().load_fonts_dir(wpt.join("fonts/CSSTest"));
        let (locale, db) = (fonts.locale().to_string(), fonts.db().clone());
        Runner { script_engine, config, locale, db, settle_w: Cell::new(800.0), unsupported: UnsupportedLog::default(), log,
            phase_hook: RefCell::new(None) }
    }

    pub fn config(&self) -> &RunnerConfig { &self.config }

    fn wpt(&self) -> &Path { &self.config.wpt_root }

    /// `hook` is told each phase a page enters (`load`, `settle`,
    /// `script replay`, `nested documents`, `paint`), with the page's file
    /// name: the `--timeout` supervisor names where a file hung.
    pub fn set_phase_hook(&self, hook: Box<dyn Fn(&str)>) {
        *self.phase_hook.borrow_mut() = Some(hook);
    }

    fn phase(&self, what: &str, path: &Path) {
        if let Some(hook) = self.phase_hook.borrow().as_ref() {
            let name = path.file_name().map(|name| name.to_string_lossy()).unwrap_or_default();
            hook(&format!("{what} ({name})"));
        }
    }

    fn note_script_unsupported(&self, page: &str, why: &str) {
        self.unsupported.note(&*self.log, page, why);
    }

    fn new_renderer(&self) -> Renderer {
        Renderer::from_font_system(cosmic_text::FontSystem::new_with_locale_and_db(self.locale.clone(), self.db.clone()))
    }

    /// Reftests are compared after `load`: wait for web fonts (e.g.
    /// `/fonts/ahem.css`, whose block period hides text) and images.
    fn settle(&self, renderer: &mut Renderer, doc: &mut Document) {
        for _ in 0..200 {
            // Read the in-flight count before polling: a decode task sends
            // its result and then decrements, so a zero seen after the poll
            // can hide a result sent in between (images then went missing
            // at random in batched runs).
            let idle = doc.images_in_flight.load(std::sync::atomic::Ordering::Acquire) == 0;
            let fonts = renderer.layout_engine().poll_pending_fonts_budgeted(64, std::time::Duration::from_millis(20));
            if fonts { crate::frame::mark_font_layout_dirty(&mut doc.root); }
            let changed = doc.poll_pending_images() | fonts;
            if changed { renderer.layout_engine().layout(doc, self.settle_w.get()); }
            if !changed && idle && !renderer.layout_engine().has_pending_fonts() { break; }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    fn settle_initial(&self, renderer: &mut Renderer, doc: &mut Document, committed_base: &str) {
        self.settle(renderer, doc);
        if replay_context_host::video::present_initial_frames(doc, self.wpt(), committed_base) {
            renderer.invalidate_display_list();
            if doc.has_dirty_layout() {
                let (width, _) = doc.viewport();
                renderer.layout_engine().layout(doc, width);
                self.settle(renderer, doc);
            }
        }
    }

    /// A page's markup loaded into a fresh renderer, settled and painted: the
    /// from-scratch oracle for a replayed page's incremental result.
    /// (`svg`: an SVG document's markup, loaded as one, as `render` does.)
    fn fresh(&self, html: &str, base: &str, page_url: Option<&Url>, svg: bool, state: &OracleState,
        print: Option<&PrintReftest>) -> Result<Pixmap, &'static str> {
        let mut renderer = self.new_renderer();
        renderer.layout_engine().paged = print.map(|print| print.setup);
        let (vw, vh) = print.map_or((800.0, 600.0), |print| print.viewport);
        let mut doc = if svg { renderer.load_svg_document_with_base(html, base, vw, vh) }
            else { renderer.load_html_with_base(html, base, vw, vh) };
        let previous_width = self.settle_w.replace(vw);
        self.settle_initial(&mut renderer, &mut doc, base);
        // Carry restored tree, cascade, hover and form state through layout.
        let restored = apply_oracle_state(&mut doc, state);
        if restored.is_ok() && (print.is_some() || doc.style_dirty || doc.hover_changed
            || doc.native_state_dirty || doc.has_dirty_layout())
        {
            renderer.layout_engine().layout(&mut doc, vw);
            self.settle(&mut renderer, &mut doc);
        }
        self.settle_w.set(previous_width);
        restored?;
        let dir = PathBuf::from(base.strip_prefix("file://").unwrap_or(base));
        // Nested documents run their own scripts again, as in the replay.
        let origins = FramePaintOrigins::new(&doc, page_url, self.wpt());
        self.embed_nested_documents(&mut doc, &mut renderer, &dir, self.config.script, 0, &origins);
        if let Some(modules) = &state.paint_modules {
            let mut paint = replay_context_host::paint::PaintWorklets::from_oracle(&mut doc, modules)?;
            let extent = |dimension: f32| dimension.ceil().clamp(1.0, 4096.0) as u32;
            let mut pixmap = Pixmap::new(extent(vw), extent(vh)).ok_or("paint worklet viewport")?;
            paint.render(&mut doc, &mut renderer, &mut pixmap);
            return if let Some(print) = print {
                Ok(stack_pages(renderer.render_pages(&mut doc, 1.0), &print.pages))
            } else {
                Ok(pixmap)
            };
        }
        if let Some(print) = print {
            return Ok(stack_pages(renderer.render_pages(&mut doc, 1.0), &print.pages));
        }
        let mut pixmap = Pixmap::new(800, 600).unwrap();
        renderer.render(&mut doc, &mut pixmap, 1.0);
        Ok(pixmap)
    }

    fn load_markup(&self, path: &Path) -> Result<LoadedMarkup, String> {
        if let Some(origin) = &self.config.wpt_origin {
            return self.load_served_markup(origin.for_path(self.wpt(), path)?);
        }
        let path = std::path::absolute(path).map_err(|error| error.to_string())?;
        let html = std::fs::read_to_string(&path).map_err(|error| error.to_string())?;
        Ok(LoadedMarkup { path, html, document_url: None })
    }

    fn load_served_markup(&self, url: Url) -> Result<LoadedMarkup, String> {
        let (html, document_url) = read_wpt_http(url)?;
        let path = wpt_resource_path(self.wpt(), &document_url).ok_or_else(|| format!("invalid WPT path {document_url}"))?;
        Ok(LoadedMarkup { path, html, document_url: Some(document_url) })
    }

    fn load_root_navigation_markup(&self, from: &LoadedMarkup, target: Url) -> Result<LoadedMarkup, String> {
        if from.served_url().is_some() {
            return self.load_served_markup(target);
        }
        let path = self.local_navigation_path(&target, &from.path)
            .ok_or_else(|| format!("unavailable local navigation target {target}"))?;
        let mut markup = self.load_markup(&path)?;
        markup.document_url = Some(target);
        Ok(markup)
    }

    fn load_reference(&self, page: &LoadedMarkup, href: &str) -> Result<LoadedMarkup, String> {
        let href = href.trim();
        if href.eq_ignore_ascii_case("about:blank") {
            return self.load_markup(&resolve_reference(self.wpt(), &page.path, href));
        }
        if let Some(url) = page.served_url() {
            return self.load_served_markup(url.join(href).map_err(|error| error.to_string())?);
        }
        if href.starts_with("//") || Url::parse(href).is_ok() {
            return Err(format!("unsupported offline reftest reference {href}"));
        }
        let url = if let Some(path) = href.strip_prefix('/') {
            let root = std::path::absolute(self.wpt()).map_err(|error| error.to_string())?;
            let base = Url::from_directory_path(root).map_err(|()| "invalid WPT root path")?;
            base.join(&format!("./{path}"))
        } else {
            page.page_url().ok_or("invalid local reftest path")?.join(href)
        }.map_err(|error| error.to_string())?;
        // The file path locates the markup; the URL also carries the
        // query and fragment seen by the reference's scripts.
        let path = url.to_file_path().map_err(|()| format!("invalid local reftest reference {url}"))?;
        let mut reference = self.load_markup(&path)?;
        reference.document_url = Some(url);
        Ok(reference)
    }

    /// Renders a loaded page: WPT print reftests (`docs/writing-tests/print-reftests.md`)
    /// and every reference of one render paged (the WPT print settings,
    /// page area as the viewport, pages stacked top to bottom).
    fn render(&self, page: &LoadedMarkup, script: bool, print: bool) -> Option<RenderedPage> {
        let image_cache = page.served_url().filter(|_| script)
            .map(|_| replay_context_host::images::NavigationImageCache::enter());
        let mut destination = None;
        let mut frames = 0usize;
        let mut uncaught = 0usize;
        // Each step replaces and drops the previous document before the next
        // one runs. Do not put nested navigation depth on the rendering stack.
        for _ in 0..=16 {
            let current = destination.as_ref().unwrap_or(page);
            match self.render_document(current, script, print)? {
                RenderStep::Painted(mut result) => {
                    if let ScriptRun::Replayed(info, ..) = &mut result.run {
                        info.frames += frames;
                        info.uncaught += uncaught;
                    }
                    return Some(result);
                }
                RenderStep::Navigate(url, info) => {
                    frames += info.frames;
                    uncaught += info.uncaught;
                    match self.load_root_navigation_markup(current, url) {
                        Ok(markup) => {
                            if let Some(cache) = &image_cache { cache.navigate(); }
                            destination = Some(markup);
                        }
                        Err(error) => return Self::unsupported_render(error),
                    }
                }
            }
        }
        Self::unsupported_render("page exceeded its top-level navigation budget".into())
    }

    fn unsupported_render(why: String) -> Option<RenderedPage> {
        Some(RenderedPage { pixmap: Pixmap::new(1, 1)?,
            run: ScriptRun::Unsupported(why), harness: None, print: None, source: None })
    }

    #[inline(never)]
    fn render_document(&self, page: &LoadedMarkup, script: bool, print: bool) -> Option<RenderStep> {
        let path = page.path.as_path();
        self.phase("load", path);
        let wpt = self.wpt();
        let html = &page.html;
        // The byte decoder strips a UTF-8 BOM; `load_html` takes decoded text.
        let html = html.trim_start_matches('\u{feff}');
        let print_setup = crate::layout::paged::PageSetup { inset: [safe_printable_inset(html); 4],
            ..crate::layout::paged::PageSetup::WPT_PRINT };
        // Root-relative URLs name the WPT server root; point them at the
        // local corpus, and resolve relative ones against the test's folder.
        let root = format!("file://{}/", wpt.display());
        let mut html = html.to_string();
        let mut _xml_tree = None;
        // A `.svg` test or reference is a standalone SVG document
        // (`image/svg+xml`): loaded as one (`load_svg_document_with_base`),
        // from its markup with only the URLs localized — the HTML rewrites
        // below would break its XML.
        let mut svg_markup = path.extension().is_some_and(|ext| ext == "svg")
            .then(|| page.localize(html.clone(), &root));
        // XHTML tests and references are XML: a `<![CDATA[ ... ]]>` style
        // sheet is plain CSS there, but raw text to the HTML parser, where
        // the marker would swallow the first rule.
        if path.extension().is_some_and(|ext| ext == "xht" || ext == "xhtml" || ext == "xml") {
            html = html.replace("<![CDATA[", "").replace("]]>", "");
            // With `WC_REFTEST_XML` set, more XML parsing rules the HTML
            // parser lacks: `svg:`-prefixed SVG elements, self-closing
            // non-void elements (`<div/>`), and a tree without foster
            // parenting or dropped table parts (`xml_tree`).
            if self.config.xml {
                html = xml_to_html(&html);
                _xml_tree = Some(crate::html::XmlTreeScope::enter());
            }
        }
        html = strip_iframe_fallback(&page.localize(html, &root));
        // `WC_REFTEST_RAW_LINKS` keeps linked sheets as links, to measure
        // the inlining against the same binary.
        if page.served_url().is_none() && !self.config.raw_links {
            html = inline_linked_stylesheets(&html, path.parent()?, &root);
        }
        // A testharness page (no reference) runs the native-subset harness.
        let harness = script && self.config.testharness
            && is_testharness_page(&html) && reftest_links(&html).is_empty();
        let svg = svg_markup.is_some();
        if harness || script && svg && html.contains(":script") {
            html = script_markup_for_document(&html, svg, harness);
        }
        // Without the script mode no script runs. A `reftest-wait` test
        // whose scripts do nothing but end the wait (after frames, a timeout
        // or `load`) is compared in its final state: the class is renamed so
        // nothing matches it. Any script that touches the DOM or styles
        // keeps the wait state. With it, the scripts end the wait themselves.
        let scripted = script && (html.contains("<script") || html.contains("onload="));
        if scripted {
            html = script_replay::script_write_anchors(&html);
        }
        if html.contains("reftest-wait") && !scripted && reftest_wait_only(&html) {
            html = html.replace("reftest-wait", "reftest-done");
            svg_markup = svg_markup.map(|markup| markup.replace("reftest-wait", "reftest-done"));
        }
        let base = page.base_url()?;
        let mut renderer = self.new_renderer();
        // A print page's viewport is its first page's page area, known once
        // its `@page` rules are parsed.
        let (vw, vh) = if print {
            let mut probe = self.new_renderer();
            probe.layout_engine().paged = Some(print_setup);
            let doc = probe.load_html_with_base(&html, &base, 384.0, 192.0);
            doc.first_page_area(print_setup)
        } else { (800.0, 600.0) };
        if print { renderer.layout_engine().paged = Some(print_setup); }
        self.settle_w.set(vw);
        // The checkpoint path has its own HTML streaming cursor. XML,
        // raw linked styles, and marker-based document.write use the existing loader.
        let comparison = self.config.parser_script_checkpoints;
        let parser_document = if scripted
            && (comparison || !harness && !html.contains("<body"))
            && !print && !svg && !self.config.raw_links && page.served_url().is_none()
            && path.extension().is_some_and(|ext| ext == "html" || ext == "htm")
            && !html.contains("data-wc-script")
        {
            self.phase("parser scripts", path);
            match self.script_engine.parse_page_scripts(ParserScriptSource {
                html: &html, renderer: &mut renderer, base_url: &base,
                page_dir: path.parent()?, wpt_root: wpt, page_url: page.page_url()?,
                viewport: (vw, vh), harness, comparison,
            }) {
                Ok(page) => page,
                Err(why) => return Self::unsupported_render(why).map(RenderStep::Painted),
            }
        } else {
            None
        };
        let (mut doc, parser_continuation) = match (parser_document, &svg_markup) {
            (Some(page), _) => (page.document, Some(page.continuation)),
            (None, Some(markup)) => {
                let paint = page.served_url().and_then(|url| {
                    static CLIENT: std::sync::OnceLock<Option<crate::svg::paint_fetch::SvgPaintClient>> =
                        std::sync::OnceLock::new();
                    let client = CLIENT.get_or_init(||
                        crate::svg::paint_fetch::SvgPaintClient::new(configure_wpt_http_client).ok()
                    ).as_ref()?.clone();
                    Some(crate::svg::paint_fetch::SvgPaintNavigation {
                        client, origin: url.origin().ascii_serialization(), wake: None,
                    })
                });
                (renderer.load_svg_document_from_navigation(markup, &base, vw, vh, paint), None)
            },
            (None, None) => (renderer.load_html_with_base(&html, &base, vw, vh), None),
        };
        let page_url = page.page_url();
        let origins = FramePaintOrigins::new(&doc, page_url.as_ref(), wpt);
        self.phase("settle", path);
        self.settle_initial(&mut renderer, &mut doc, &base);
        // With `WC_REFTEST_SETPROPS` set, the generated css-ui
        // `compute-kind-widget-fallback-*` script is emulated: each child of
        // `#container` gets the listed properties' computed values as inline
        // style (author-level CSS equal to the UA's).
        if self.config.setprops
            && html.contains("el.style.setProperty(prop, getComputedStyle(el).getPropertyValue(prop))")
            && let Some(props) = html.split("const props = \"").nth(1).and_then(|rest| rest.split('"').next())
        {
            doc.update_computed_style(renderer.layout_engine());
            let elements = doc.query_selector_all("#container > *");
            let mut sets = Vec::new();
            for &id in &elements {
                for prop in props.split(',') {
                    sets.push((id, prop.to_string(), doc.computed_style_property_current(id, prop)));
                }
            }
            for (id, prop, value) in sets {
                doc.set_style_property(id, &prop, &value);
                if doc.get_style_property(id, &prop).is_none_or(|value| value.is_empty()) {
                    eprintln!("SETPROPS rejected {prop}: {value:?}");
                }
            }
            renderer.layout_engine().layout(&mut doc, vw);
        }
        // No script runs here. With `WC_REFTEST_FOCUS` set, a test whose
        // script calls `.focus()` gets `#target` focused with the caret at
        // offset 0, as `target.focus()` leaves it in Chrome (caret tests).
        if self.config.focus && html.contains(".focus()")
            && let Some(id) = doc.get_element_by_id("target")
        {
            doc.focus(id);
            let control = doc.get_node(id).is_some_and(|node| matches!(node.tag.as_str(), "textarea" | "input"));
            if control {
                doc.set_selection_range(id, 0, 0, None);
            } else {
                doc.editor.has_focus = true;
                doc.editor.caret_box = Some(id);
                doc.editor.caret_local = 0;
            }
            doc.editor.caret_visible = true;
            renderer.layout_engine().layout(&mut doc, vw);
        }
        // The native harness ends the wait once every subtest finished, so
        // the replay advances timers until then.
        if harness && parser_continuation.is_none() && let Some(root) = doc.document_element() {
            doc.class_list_add(root, "reftest-wait");
        }
        let mut run = ScriptRun::Off;
        // Held through the capture: the replay's animations were sampled on
        // its virtual clock.
        let mut _clock = None;
        // The frames' documents exist before the page's scripts run, so
        // `iframe.contentDocument` reaches them; they are painted after.
        let mut frame_tasks = Vec::new();
        let mut frames = if scripted {
            self.build_nested_documents(&mut doc, &mut renderer, path.parent()?, script, 0, &[],
                self.script_engine.runs_frame_tasks().then_some(&mut frame_tasks), &origins)
        } else {
            Vec::new()
        };
        let object_documents = if scripted {
            let (objects, loaded) = self.build_object_svg_documents(&mut doc);
            frames.extend(objects);
            loaded
        } else {
            Vec::new()
        };
        if scripted {
            // A frame the script inserts, points elsewhere or reloads
            // (`contentWindow.location.reload()`) loads while it runs, so
            // its `load` listeners see it (css-fonts `font-size-adjust-reload`).
            let page_dir = path.parent()?.to_path_buf();
            let mut load_frame = |page: &Document, id: u32| self.build_nested_document(page, id, &page_dir, script, 0, None, None, &origins);
            let mut load_frame_task = |page: &Document, id: u32, navigation: Option<&FrameLocationNavigation>| {
                let mut pages = Vec::with_capacity(1);
                let frame = self.build_nested_document(page, id, &page_dir, script, 0, Some(&mut pages), navigation, &origins)?;
                Some((frame, pages.pop()?))
            };
            let mut windows = RunnerWindows { runner: self, same_origin_chain: false,
                page_url: page.page_url()?.to_string(), root_navigation: None, parser_source: None };
            self.phase("script replay", path);
            let context = PageScriptContext {
                html: &html,
                document: &mut doc,
                renderer: &mut renderer,
                page_dir: &page_dir,
                wpt_root: wpt,
                frames: &mut frames,
                load_frame: &mut load_frame,
                windows: Some(&mut windows),
            };
            let result = match parser_continuation {
                Some(continuation) => continuation.finish(context, frame_tasks, &mut load_frame_task),
                None => self.script_engine.run_page_with_frame_tasks(context, frame_tasks, &mut load_frame_task),
            };
            match result {
                Ok(None) => {}
                Ok(Some(info)) => {
                    if let Some(url) = windows.root_navigation.take() {
                        return Some(RenderStep::Navigate(url, info));
                    }
                    _clock = info.screenshot_clock.map(crate::frame::inset_animation_work_tests::Clock::at);
                    // Nodes the script added may still load fonts or images.
                    // A browser frame schedules newly referenced images every
                    // frame; do the same once after the script's changes.
                    renderer.layout_engine().layout(&mut doc, vw);
                    crate::restart_async_image_fetches(&mut doc);
                    self.settle(&mut renderer, &mut doc);
                    // Frames the script added or pointed elsewhere (css-fonts
                    // `downloadable-font-scoped-to-document` sets `iframe.src`
                    // on load) load now; the others keep their documents.
                    frames.retain(|frame| doc.get_node(frame.iframe).is_some() && script_replay::frame_source(&doc, frame.iframe) == frame.source);
                    let built: Vec<u32> = frames.iter().map(|frame| frame.iframe).collect();
                    frames.extend(self.build_nested_documents(&mut doc, &mut renderer, path.parent()?, script, 0, &built, None, &origins));
                    let lower = html.to_ascii_lowercase();
                    let doctype = lower.find("<!doctype")
                        .and_then(|at| html[at..].find('>').map(|end| html[at..=at + end].to_string()))
                        .unwrap_or_default();
                    let state = oracle_state(&doc);
                    let markup = oracle_markup(&doc, &state);
                    run = ScriptRun::Replayed(info, format!("{doctype}{markup}"), state);
                }
                Err(why) => return Self::unsupported_render(why).map(RenderStep::Painted),
            }
        }
        let harness = harness.then(|| harness_results(&doc));
        self.phase("nested documents", path);
        if scripted {
            if present_object_svg_documents(&mut doc, &mut frames, &object_documents) {
                renderer.layout_engine().layout(&mut doc, vw);
                self.settle(&mut renderer, &mut doc);
            }
            paint_nested_documents(&mut doc, &mut renderer, frames, &origins);
        } else {
            self.embed_nested_documents(&mut doc, &mut renderer, path.parent()?, script, 0, &origins);
        }
        self.settle_w.set(800.0);
        self.phase("paint", path);
        if print {
            let pages = renderer.render_pages(&mut doc, 1.0);
            let print = PrintReftest { setup: print_setup, viewport: (vw, vh), pages: reftest_pages(&html) };
            return Some(RenderStep::Painted(RenderedPage {
                pixmap: stack_pages(pages, &print.pages), run, harness, print: Some(print),
                source: page_url.map(|url| (base, url)),
            }));
        }
        let mut pixmap = Pixmap::new(800, 600).unwrap();
        renderer.render(&mut doc, &mut pixmap, 1.0);
        Some(RenderStep::Painted(RenderedPage {
            pixmap, run, harness, print: None, source: page_url.map(|url| (base, url)),
        }))
    }

    /// Replays when the mode is on, else (or when the replay bails) renders
    /// as before.
    fn render_page(&self, page: &LoadedMarkup, print: bool) -> Option<RenderedPage> {
        let mark = replay_position::log_mark();
        let first = self.render(page, self.config.script, print)?;
        if let ScriptRun::Unsupported(why) = &first.run {
            // A replay limitation is not a page error: what the bailed run
            // logged is dropped.
            replay_position::log_truncate(mark);
            self.note_script_unsupported(&page.path.display().to_string(), why);
            return self.render(page, false, print);
        }
        Some(first)
    }

    /// Evaluates one file, appending the probe's report lines for it to
    /// `report` as they are produced (a later panic keeps them). `started`
    /// runs once the file is readable, after its `START` log line.
    ///
    /// WPT reftest semantics: a page's reference links are alternatives
    /// (the test passes when any one of them holds), and a reference that
    /// links references of its own must in turn match one of them (a
    /// chain). One `PASS` line names the first alternative that holds;
    /// otherwise every alternative gets a `FAIL` line, so a test never
    /// counts on both sides.
    pub fn run_file(&self, line: &str, report: &mut String, started: &mut dyn FnMut()) -> FileOutcome {
        let _wpt_file = WptFileRoot::enter(self.wpt());
        let log = &*self.log;
        let mut outcome = FileOutcome { path: line.to_string(), fail_on_error: self.config.fail_on_error, ..FileOutcome::default() };
        let path = PathBuf::from(line);
        let markup = match self.load_markup(&path) {
            Ok(markup) => markup,
            Err(error) => {
                *report += &format!("MISSING {line}\n");
                if self.config.wpt_origin.is_some() { log(&format!("LOAD-ERROR {line}: {error}\n")); }
                outcome.kind = TestKind::Missing;
                return outcome;
            }
        };
        let html = &markup.html;
        log(&format!("START {line}\n"));
        started();
        replay_position::reset();
        replay_position::clear_sources();
        replay_position::take_log();
        self.unsupported.clear();
        let links = reftest_links(&html);
        outcome.kind = if !links.is_empty() { TestKind::Reftest }
            else if self.config.testharness && self.config.script && is_testharness_page(&html) { TestKind::Testharness }
            else { TestKind::None };
        let print = is_print_reftest(&path);
        // Print media for this test and its references only, reset on
        // every exit (also a panic).
        let _print_media = PrintMediaScope::enter(print);
        let Some(page) = self.render_page(&markup, print) else {
            outcome.render_failed = true;
            outcome.unsupported = self.unsupported.seen();
            outcome.take_log();
            return outcome;
        };
        let test = page.pixmap;
        if let Some(harness) = page.harness {
            outcome.subtests = harness.subtests;
            outcome.harness_error = harness.error;
        }
        if let ScriptRun::Replayed(info, replayed_markup, state) = &page.run {
            outcome.replayed = Some((info.frames, info.uncaught));
            *report += &format!("SCRIPT-REPLAYED {line} frames={} uncaught={}\n", info.frames, info.uncaught);
            // The replayed DOM, serialized and laid out from scratch, must
            // paint like the incremental result; a difference is an
            // invalidation or incremental-relayout bug whatever the
            // reference says. Scroll offsets, shadow trees and canvas
            // bitmaps do not serialize, and running animations restart, so those
            // pages are skipped.
            if info.used_frame_tasks {
                // Reconstructing the parent markup alone loses child documents' live state.
                let why = "live frame script state";
                *report += &format!("ORACLE-SKIPPED {line} {why}\n");
                outcome.oracle_skipped = Some(why.to_string());
            } else if !info.used_scroll && !info.used_shadow && !info.used_canvas && !info.used_highlights && !info.animated {
                let fallback_base;
                let (base, page_url) = if let Some((base, page_url)) = &page.source {
                    (base.as_str(), Some(page_url))
                } else {
                    fallback_base = markup.base_url().unwrap_or_default();
                    (fallback_base.as_str(), None)
                };
                // The script's selection and URL fragment do not serialize;
                // they are carried over (`OracleState`), or the page is
                // skipped with the reason.
                // The oracle runs nested documents' scripts again: what they
                // log is not the page's.
                let mark = replay_position::log_mark();
                let fresh = self.fresh(replayed_markup, base, page_url, path.extension().is_some_and(|ext| ext == "svg"),
                    state, page.print.as_ref());
                replay_position::log_truncate(mark);
                match fresh {
                    Err(why) => {
                        *report += &format!("ORACLE-SKIPPED {line} {why}\n");
                        log(&format!("ORACLE-SKIPPED {line} {why}\n"));
                        outcome.oracle_skipped = Some(why.to_string());
                    }
                    Ok(oracle) => {
                        let differing = if page.print.is_some() {
                            compare_pixmaps(&test, &oracle).0
                        } else {
                            test.data().chunks_exact(4).zip(oracle.data().chunks_exact(4))
                                .filter(|(a, b)| a.iter().zip(b.iter()).any(|(x, y)| x.abs_diff(*y) > 48)).count()
                        };
                        if differing > 0 {
                            *report += &format!("INCR-DIFF {line} diff={differing}\n");
                            log(&format!("INCR-DIFF {line} diff={differing}\n"));
                            outcome.incr_diff = Some(differing);
                            outcome.incr_pixmaps = Some((oracle, test.clone()));
                        }
                    }
                }
            }
        }
        if let Some((edges, any)) = self.edges_of(line, &markup, &test, print, 0, report) {
            outcome.any_pass = any;
            for edge in &edges {
                if any && !edge.pass { continue; }
                let unsupported = self.unsupported.seen();
                let result = reftest_result_line(edge.pass, line, edge.matching, &edge.href, edge.differing, &unsupported);
                log(&result);
                *report += &result;
                outcome.edges.push(EdgeOutcome { matching: edge.matching, href: edge.href.clone(), differing: edge.differing, pass: edge.pass });
            }
            if !any && let Some(edge) = edges.into_iter().next() {
                outcome.failure = Some((test, edge.reference));
            }
        }
        outcome.unsupported = self.unsupported.seen();
        outcome.take_log();
        outcome
    }

    /// The edges out of `page` (each with its result) and whether any
    /// alternative holds; `None` when the page links no references.
    #[allow(clippy::too_many_arguments)]
    fn edges_of(&self, line: &str, page: &LoadedMarkup, pixmap: &Pixmap, print: bool, depth: usize, report: &mut String)
        -> Option<(Vec<Edge>, bool)> {
        let page_html = &page.html;
        let links = reftest_links(page_html);
        if links.is_empty() { return None; }
        let mut edges = Vec::new();
        let mut any = false;
        for (matching, href) in links {
            if any { break; }
            let Ok(ref_markup) = self.load_reference(page, &href) else { *report += &format!("NOREF {line} {href}\n"); continue; };
            let Some(reference) = self.render_page(&ref_markup, print) else { *report += &format!("NOREF {line} {href}\n"); continue; };
            let reference = reference.pixmap;
            let compared = compare_pixmaps(pixmap, &reference);
            let differing = compared.0;
            let mut pass = comparison_holds(page_html, &href, matching, compared);
            if pass && matching && depth < 3 {
                let ref_html = &ref_markup.html;
                // A reference with references of its own continues the
                // chain; its alternatives are evaluated the same way.
                let chained: Vec<(bool, String)> = reftest_links(&ref_html);
                if !chained.is_empty() {
                    let mut chain_ok = false;
                    for (c_matching, c_href) in chained {
                        let Ok(c_markup) = self.load_reference(&ref_markup, &c_href) else { continue; };
                        let Some(c_ref) = self.render_page(&c_markup, print) else { continue; };
                        if comparison_holds(&ref_html, &c_href, c_matching, compare_pixmaps(&reference, &c_ref.pixmap)) {
                            chain_ok = true;
                            break;
                        }
                    }
                    pass = chain_ok;
                }
            }
            any |= pass;
            edges.push(Edge { matching, href, differing, pass, reference });
        }
        Some((edges, any))
    }

    // ─── Nested documents ───────────────────────────────────────────────────

    /// Nested browsing contexts: an `<iframe src|srcdoc>` (and an
    /// `<object data>` naming a document, HTML §4.8.7)
    /// renders as its own document at the frame's content size, and its bitmap
    /// paints like the browser's embedded views do (`browser_view/embedded.rs`).
    /// Returns whether any frame was embedded.
    fn embed_nested_documents(&self, doc: &mut Document, renderer: &mut Renderer, page_dir: &Path,
        script: bool, depth: usize, origins: &FramePaintOrigins) -> bool {
        let frames = self.build_nested_documents(doc, renderer, page_dir, script, depth, &[], None, origins);
        paint_nested_documents(doc, renderer, frames, origins)
    }

    /// The nested documents of `doc`'s frames, loaded, settled and (in script
    /// mode) replayed, but not yet painted into their frames: the page's own
    /// scripts may reach them first (`iframe.contentDocument`). Frames in
    /// `skip` are already built.
    fn build_nested_documents(&self, doc: &mut Document, renderer: &mut Renderer, page_dir: &Path, script: bool,
        depth: usize, skip: &[u32], mut tasks: Option<&mut Vec<FrameScriptPage>>, origins: &FramePaintOrigins)
        -> Vec<script_replay::FrameDoc> {
        let mut frames = Vec::new();
        if depth > 2 { return frames; }
        let mut failed_object = false;
        for id in doc.query_selector_all("iframe, frame, object, embed") {
            if skip.contains(&id) { continue; }
            let object = doc.tag_name(id) == Some("object");
            if matches!(doc.tag_name(id), Some("object" | "embed"))
                && !doc.get_node(id).is_some_and(|node| node.shows_nested_document()) { continue; }
            if let Some(frame) = self.build_nested_document(doc, id, page_dir, script, depth, tasks.as_deref_mut(), None, origins) {
                frames.push(frame);
            } else if object && let Some(node) = doc.find_webcore_mut(id) {
                // HTML §4.8.7 "if the load failed": the object shows its
                // fallback content, as `browser_view/embedded.rs` does.
                node.image_load_failed = true;
                crate::css::cascade::mark_layout_subtree_dirty(node);
                failed_object = true;
            }
        }
        if failed_object {
            let width = renderer.layout_engine().viewport_w;
            renderer.layout_engine().layout(doc, width);
        }
        frames
    }

    fn local_navigation_path(&self, requested: &Url, source: &Path) -> Option<PathBuf> {
        let path = requested.to_file_path().ok()?.canonicalize().ok()?;
        let source = source.canonicalize().ok()?;
        let corpus = self.wpt().canonicalize().ok();
        let allowed = corpus.as_deref().filter(|corpus| source.starts_with(corpus))
            .or_else(|| source.parent())?;
        path.starts_with(allowed).then_some(path)
    }

    fn load_frame_location_markup(&self, navigation: &FrameLocationNavigation)
        -> Option<(LoadedMarkup, FrameAccessOrigin)> {
        let base = Url::parse(&navigation.base).ok()?;
        let href = navigation.href.trim();
        if self.config.wpt_origin.is_some() {
            let requested = base.join(href).ok()?;
            let (html, final_url, _) = replay_wpt_origin::read_navigation(requested).ok()?;
            let path = wpt_resource_path(self.wpt(), &final_url)?;
            let origin = FrameAccessOrigin::Http(final_url.origin().ascii_serialization());
            return Some((LoadedMarkup { path, html, document_url: Some(final_url) }, origin));
        }

        let source = navigation.local_source.as_deref()?;
        let target = if let Some(path) = href.strip_prefix('/').filter(|path| !path.starts_with('/')) {
            let base = Url::from_directory_path(self.wpt().canonicalize().ok()?).ok()?;
            base.join(&format!("./{path}"))
        } else {
            base.join(href)
        }.ok()?;
        let path = self.local_navigation_path(&target, source)?;
        let mut page = self.load_markup(&path).ok()?;
        page.document_url = Some(target);
        Some((page, FrameAccessOrigin::Local(path)))
    }

    /// The document a window the page opened shows (`window.open()`, a
    /// navigation of that window): the response at `url` through the page's
    /// own pipeline, with
    /// testharness.js swapped for the native harness, settled, its scripts
    /// returned instead of run (they run in the replay's event loop).
    fn load_window_document(
        &self, url: &str, opening_url: &str, w: f32, h: f32,
    ) -> Option<(script_replay::WindowDoc, bool, script_replay::WindowParserSource)> {
        let wpt = self.wpt();
        let requested = Url::parse(url).ok()?;
        let (markup, same_origin_chain) = if self.config.wpt_origin.is_some() {
            let (html, final_url, same_origin_chain) = replay_wpt_origin::read_navigation(requested.clone()).ok()?;
            let path = wpt_resource_path(wpt, &final_url)?;
            (LoadedMarkup { path, html, document_url: Some(final_url) }, same_origin_chain)
        } else {
            let source = Url::parse(opening_url).ok()?.to_file_path().ok()?;
            let path = self.local_navigation_path(&requested, &source)?;
            (self.load_markup(&path).ok()?, true)
        };
        let committed = markup.document_url.as_ref().unwrap_or(&requested).clone();
        let path = &markup.path;
        let dir = path.parent()?.to_path_buf();
        let mut html = markup.html.trim_start_matches('\u{feff}').to_string();
        let root = format!("file://{}/", wpt.display());
        if path.extension().is_some_and(|ext| ext == "xht" || ext == "xhtml" || ext == "xml") {
            html = html.replace("<![CDATA[", "").replace("]]>", "");
            if self.config.xml {
                html = xml_to_html(&html);
            }
        }
        html = strip_iframe_fallback(&markup.localize(html, &root));
        if markup.served_url().is_none() && !self.config.raw_links {
            html = inline_linked_stylesheets(&html, &dir, &root);
        }
        if self.config.testharness && is_testharness_page(&html) && reftest_links(&html).is_empty() {
            html = harness_markup(&html);
        }
        let ordinary_html = script_replay::script_write_anchors(&html);
        let scripts = script_replay::load_page_script_sources_at(&ordinary_html, &dir, wpt,
            markup.document_url.as_ref(), |script, _| script).ok()?;
        let base = markup.base_url()?;
        let mut renderer = self.new_renderer();
        let mut doc = renderer.load_html_with_base(&ordinary_html, &base, w, h);
        doc.navigation_url = Some(committed.to_string());
        self.settle_initial(&mut renderer, &mut doc, &base);
        let source = script_replay::WindowParserSource {
            html, base_url: base, document_url: committed, directory: dir,
        };
        Some((script_replay::WindowDoc { doc, renderer, scripts }, same_origin_chain, source))
    }

    /// The nested document of the frame `id` of `doc`: its `srcdoc`/`src`
    /// loaded at the frame's content size, settled and (in script mode)
    /// replayed. `None` for a frame with no box, no source or an unreadable
    /// one. The replay calls it too, for a frame its script inserted or
    /// pointed elsewhere and for `contentWindow.location.reload()`
    /// (`script_replay::replay_page_loading`).
    fn build_nested_document(&self, doc: &Document, id: u32, page_dir: &Path, script: bool, depth: usize,
        tasks: Option<&mut Vec<FrameScriptPage>>, navigation: Option<&FrameLocationNavigation>, origins: &FramePaintOrigins)
        -> Option<script_replay::FrameDoc> {
        let wpt = self.wpt();
        let node = doc.get_node(id)?;
        let _scheme = crate::css::enter_embedded_image_color_scheme(&node.style.text.color_scheme);
        let svg = node.typed_svg_object_source().is_some();
        let (w, h) = (node.layout.content_rect.w.round(), node.layout.content_rect.h.round());
        if !(w >= 1.0 && h >= 1.0) { return None; }
        let srcdoc = doc.get_attribute(id, "srcdoc");
        let src = doc.get_attribute(id, if node.tag == "object" { "data" } else { "src" })
            .map(|src| src.trim().to_string())
            .filter(|src| !src.is_empty() && src != "about:blank");
        let inherited_url = self.config.wpt_origin.as_ref()
            .and_then(|_| Url::parse(&doc.base_url).ok()).filter(is_wpt_http_url);
        let (html, base_dir, document_url, access_origin) = if let Some(navigation) = navigation {
            let (page, access) = self.load_frame_location_markup(navigation)?;
            (frame_markup(&page.html, svg), page.path.parent()?.to_path_buf(), page.document_url, access)
        } else if let Some(markup) = srcdoc {
            (markup, page_dir.to_path_buf(), inherited_url, FrameAccessOrigin::Inherited)
        } else if let Some(data) = src.as_deref().and_then(|src| src.strip_prefix("data:text/html,")) {
            // A `data:` URL's markup, percent-decoded (css-writing-modes
            // `orthogonal-root-resize-icb-*`).
            let bytes: Vec<u8> = {
                let mut out = Vec::new();
                let raw = data.as_bytes();
                let mut i = 0;
                while i < raw.len() {
                    if raw[i] == b'%' && let Some(hex) = data.get(i + 1..i + 3) && let Ok(byte) = u8::from_str_radix(hex, 16) {
                        out.push(byte);
                        i += 3;
                    } else {
                        out.push(raw[i]);
                        i += 1;
                    }
                }
                out
            };
            (String::from_utf8_lossy(&bytes).into_owned(), page_dir.to_path_buf(), None, FrameAccessOrigin::Opaque)
        } else if let Some(src) = src {
            if self.config.wpt_origin.is_some() {
                let url = match inherited_url {
                    Some(base) => base.join(&src),
                    None => Url::parse(&src),
                }.ok()?;
                let page = match self.load_served_markup(url) {
                    Ok(page) => page,
                    Err(error) => {
                        (self.log)(&format!("FRAME-LOAD-ERROR {src}: {error}\n"));
                        return None;
                    }
                };
                let base_dir = page.path.parent()?.to_path_buf();
                let access = page.document_url.as_ref().map_or(FrameAccessOrigin::Opaque,
                    |url| FrameAccessOrigin::Http(url.origin().ascii_serialization()));
                (frame_markup(&page.html, svg), base_dir, page.document_url, access)
            } else {
                let (request, fragment) = src.split_once('#')
                    .map_or((src.as_str(), None), |(request, fragment)| (request, Some(fragment)));
                let (file, query) = request.split_once('?')
                    .map_or((request, None), |(file, query)| (file, Some(query)));
                let path = if let Some(rooted) = file.strip_prefix('/') { wpt.join(rooted) }
                    else if let Some(local) = file.strip_prefix("file://") { PathBuf::from(local) }
                    else { page_dir.join(file) };
                let canonical = path.canonicalize().ok();
                let read_path = canonical.as_deref().unwrap_or(&path);
                let Ok(markup) = std::fs::read_to_string(read_path) else { return None };
                let access = canonical.map_or(FrameAccessOrigin::Opaque, FrameAccessOrigin::Local);
                let document_url = std::path::absolute(&path).ok()
                    .and_then(|path| Url::from_file_path(path).ok())
                    .map(|mut url| {
                        url.set_query(query);
                        url.set_fragment(fragment);
                        url
                    });
                (frame_markup(&markup, svg), path.parent()?.to_path_buf(), document_url, access)
            }
        } else { return None };
        let root = format!("file://{}/", wpt.display());
        let offline = self.config.wpt_origin.is_none();
        let html = if offline { localize_urls(html, &root) } else { html };
        let html = if svg { html } else { strip_iframe_fallback(&html) };
        let html = if offline && !svg && !self.config.raw_links { inline_linked_stylesheets(&html, &base_dir, &root) } else { html };
        let html = if script { script_replay::script_write_anchors(&html) } else { html };
        let base = if offline {
            format!("file://{}/", base_dir.display())
        } else {
            document_url.as_ref().map_or_else(|| "about:blank".into(), Url::to_string)
        };
        let mut nested_renderer = self.new_renderer();
        // An embedded document paints on a transparent canvas, as the
        // browser's embedded views do (`browser_view/embedded.rs`).
        nested_renderer.set_canvas_background(tiny_skia::Color::TRANSPARENT);
        let mut nested = if svg {
            let nested = nested_renderer.load_svg_document_with_base(&html, &base, w, h);
            if nested.document_element().and_then(|root| nested.tag_name(root)) != Some("svg") { return None; }
            nested
        } else {
            nested_renderer.load_html_with_base(&html, &base, w, h)
        };
        if matches!(node.tag.as_str(), "iframe" | "frame") && let Some(url) = &document_url {
            nested.navigation_url = Some(url.to_string());
        }
        // HTML §15.3.3: the frame's `marginwidth`/`marginheight` reach the
        // nested body, as `browser_view/embedded.rs` passes them.
        if let Some(node) = doc.get_node(id) && nested.set_container_frame_margins(crate::html::container_frame_margins(node)) {
            nested_renderer.layout_engine().layout(&mut nested, w);
        }
        self.settle_initial(&mut nested_renderer, &mut nested, &base);
        let sandboxed = origins.sandboxed(doc) || node.attributes.get("sandbox").is_some_and(|tokens| !tokens
            .split_ascii_whitespace().any(|token| token.eq_ignore_ascii_case("allow-same-origin")));
        let access_origin = if sandboxed { FrameAccessOrigin::Opaque } else { access_origin };
        origins.register(doc, id, &nested, &access_origin, sandboxed);
        // With the script mode on, the nested page's own scripts replay in
        // its document (css-highlight-api `custom-highlight-painting-iframe-001`
        // registers a highlight inside the frame).
        if let Some(tasks) = tasks.filter(|_| matches!(node.tag.as_str(), "iframe" | "frame")) {
            tasks.push(FrameScriptPage { owner: id, html, directory: base_dir.clone(), document_url, access_origin });
        } else if script && (html.contains("<script") || html.contains("onload=")) {
            match self.script_engine.run_page(PageScriptContext {
                html: &html,
                document: &mut nested,
                renderer: &mut nested_renderer,
                page_dir: &base_dir,
                wpt_root: wpt,
                frames: &mut Vec::new(),
                load_frame: &mut |_: &Document, _: u32| None,
                windows: None,
            }) {
                Ok(Some(_)) => {
                    nested_renderer.layout_engine().layout(&mut nested, w);
                    crate::restart_async_image_fetches(&mut nested);
                    self.settle(&mut nested_renderer, &mut nested);
                }
                Ok(None) => {}
                Err(why) => self.note_script_unsupported(&format!("nested {}", base_dir.display()), &why),
            }
        }
        self.embed_nested_documents(&mut nested, &mut nested_renderer, &base_dir, script, depth + 1, origins);
        let source = script_replay::frame_source(doc, id);
        Some(script_replay::FrameDoc { iframe: id, source, doc: nested, renderer: nested_renderer })
    }

    /// The SVG documents `<object data=x.svg>` elements show (HTML §4.8.7),
    /// loaded as standalone SVG documents so the page's script reaches them
    /// through `object.contentDocument`, each with its markup as loaded.
    fn build_object_svg_documents(&self, doc: &mut Document) -> (Vec<script_replay::FrameDoc>, Vec<(u32, String)>) {
        let (mut frames, mut loaded) = (Vec::new(), Vec::new());
        for id in doc.query_selector_all("object") {
            if doc.get_node(id).is_some_and(|node| node.typed_svg_object_source().is_some()) { continue; }
            let mut renderer = self.new_renderer();
            let Some(nested) = crate::load_embedded_svg_document(doc, id, &mut renderer) else { continue };
            let markup = nested.document_element().map(|root| nested.outer_html(root)).unwrap_or_default();
            loaded.push((id, markup));
            frames.push(script_replay::FrameDoc { iframe: id, source: script_replay::frame_source(doc, id), doc: nested, renderer });
        }
        (frames, loaded)
    }
}

fn frame_markup(markup: &str, svg: bool) -> String {
    let markup = markup.trim_start_matches('\u{feff}');
    if svg { markup.to_owned() } else { markup.replace("<![CDATA[", "").replace("]]>", "") }
}

/// The windows a replayed page opens (`window.open()`), loaded by the runner.
struct RunnerWindows<'r> {
    runner: &'r Runner,
    page_url: String,
    same_origin_chain: bool,
    root_navigation: Option<Url>,
    parser_source: Option<script_replay::WindowParserSource>,
}

impl script_replay::WindowHost for RunnerWindows<'_> {
    fn page_url(&self) -> String {
        self.page_url.clone()
    }

    fn load_window(&mut self, url: &str, width: f32, height: f32) -> Option<script_replay::WindowDoc> {
        self.same_origin_chain = false;
        self.parser_source = None;
        let (document, same_origin_chain, source) =
            self.runner.load_window_document(url, &self.page_url, width, height)?;
        self.same_origin_chain = same_origin_chain;
        self.parser_source = Some(source);
        Some(document)
    }

    fn take_window_parser_source(&mut self) -> Option<script_replay::WindowParserSource> {
        self.parser_source.take()
    }

    fn last_window_load_same_origin_chain(&self) -> bool {
        self.same_origin_chain
    }

    fn request_root_navigation(&mut self, url: Url) -> bool {
        self.root_navigation = Some(url);
        true
    }
}

/// The `<object>` SVG documents the page's script changed become their
/// objects' images again (`crate::present_embedded_svg_document`); all
/// object documents leave `frames`, which then holds the iframes only.
fn present_object_svg_documents(doc: &mut Document, frames: &mut Vec<script_replay::FrameDoc>,
    loaded: &[(u32, String)]) -> bool {
    let mut changed = false;
    frames.retain(|frame| {
        let Some((_, before)) = loaded.iter().find(|(id, _)| *id == frame.iframe) else { return true };
        let now = frame.doc.document_element().map(|root| frame.doc.outer_html(root)).unwrap_or_default();
        if now != *before {
            changed |= crate::present_embedded_svg_document(doc, frame.iframe, &frame.doc);
        }
        false
    });
    changed
}

/// Paints each nested document into its frame's box, as the browser's
/// embedded views do (`browser_view/embedded.rs`). Returns whether any
/// frame was painted.
fn paint_nested_documents(doc: &mut Document, renderer: &mut Renderer,
    frames: Vec<script_replay::FrameDoc>, origins: &FramePaintOrigins) -> bool {
    let mut embedded = false;
    for mut frame in frames {
        let allows_svg_reference = origins.allows_svg_filter(doc, &frame);
        embedded |= paint_nested_document(doc, &mut frame, allows_svg_reference);
    }
    if embedded { renderer.invalidate_paint_only_display_list(); }
    embedded
}

pub(super) fn paint_nested_document(doc: &mut Document, frame: &mut script_replay::FrameDoc,
    allows_svg_reference: bool,
) -> bool {
    let Some(node) = doc.get_node(frame.iframe) else { return false };
    let (w, h) = (node.layout.content_rect.w.round(), node.layout.content_rect.h.round());
    if !(w >= 1.0 && h >= 1.0) || (w as u64).saturating_mul(h as u64) > 16 * 1024 * 1024 {
        return false;
    }
    let _scheme = crate::css::enter_embedded_image_color_scheme(&node.style.text.color_scheme);
    // The page's script may have changed the frame's document.
    let engine = frame.renderer.layout_engine();
    engine.viewport_h = h;
    engine.layout(&mut frame.doc, w);
    let Some(mut surface) = Pixmap::new(w as u32, h as u32) else { return false };
    frame.renderer.render(&mut frame.doc, &mut surface, 1.0);
    let Some(node) = doc.get_box_by_id_mut(frame.iframe) else { return false };
    node.publish_embedded_bitmap(std::sync::Arc::new(surface.take()), w as u32, h as u32,
        allows_svg_reference);
    true
}

// ─── Reports, the worker and the `--timeout` supervisor ─────────────────────

/// One file's printed lines (text or one JSON object) and its verdict.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileReport {
    pub lines: Vec<String>,
    pub result: String,
}

/// The probe's line for a file that ran out of time (`ProbeWatchdog`).
pub fn timeout_line(path: &str, secs: u64) -> String {
    format!("TIMEOUT {path} after {secs}s\n")
}

/// [`timeout_line`] plus the script statement the page hung in, when known.
pub fn timeout_line_at(path: &str, secs: u64, at: Option<&Where>) -> String {
    let mut line = timeout_line(path, secs);
    if let Some(at) = at {
        line.pop();
        line += &format!(" at {}\n", at.describe());
    }
    line
}

/// A file's JSON object (crates/wcdriver/README.md).
pub fn outcome_json(file: &FileOutcome, result: &str, reason: &Option<String>) -> String {
    let references: Vec<serde_json::Value> = file.edges.iter().map(|edge| serde_json::json!({
        "href": edge.href,
        "relation": if edge.matching { "==" } else { "!=" },
        "diff": edge.differing,
        "pass": edge.pass,
    })).collect();
    let subtests: Vec<serde_json::Value> = file.subtests.iter().map(|t| serde_json::json!({
        "name": t.name, "status": t.status, "message": t.message,
    })).collect();
    let kind = match file.kind {
        TestKind::Reftest => "reftest",
        TestKind::Testharness => "testharness",
        TestKind::Missing => "missing",
        TestKind::None => "none",
    };
    serde_json::json!({
        "path": file.path,
        "kind": kind,
        "result": result,
        "diff": file.diff(),
        "reason": reason,
        "references": references,
        "subtests": subtests,
        "unsupported": file.unsupported,
        "frames": file.replayed.map(|(frames, _)| frames),
        "uncaught": file.replayed.map(|(_, uncaught)| uncaught),
        "incr_diff": file.incr_diff,
        "errors": file.errors.iter().map(JsError::to_json).collect::<Vec<_>>(),
        "errors_dropped": file.errors_dropped,
        "console": file.console.iter().map(ConsoleEntry::to_json).collect::<Vec<_>>(),
        "console_dropped": file.console_dropped,
    }).to_string()
}

/// `JSERROR <path> <Type>: <message> at script <n> line <l>:<c> (<task>)`.
pub fn jserror_line(path: &str, error: &JsError) -> String {
    let at = error.at.as_ref().map(|at| format!(" at script {} line {}:{}", at.script, at.line, at.column)).unwrap_or_default();
    format!("JSERROR {path} {}{at} ({})", error.text().replace('\n', "\\n"), error.task)
}

/// `CONSOLE <path> <level> <text>`.
pub fn console_line(path: &str, entry: &ConsoleEntry) -> String {
    format!("CONSOLE {path} {} {}", entry.level, entry.text.replace('\n', "\\n"))
}

/// A file the runner could not finish (`PANIC`, `TIMEOUT`, `CRASH`): the
/// text lines, or its JSON object.
fn abort_report(path: &str, result: &str, reason: &str, first: Option<String>, json: bool) -> FileReport {
    let lines = if json {
        vec![serde_json::json!({ "path": path, "kind": "unknown", "result": result, "diff": null, "reason": reason,
            "references": [], "subtests": [], "unsupported": [] }).to_string()]
    } else {
        first.into_iter().chain([format!("RESULT {result} {path} {reason}")]).collect()
    };
    FileReport { lines, result: result.to_string() }
}

/// The report of a file stopped after `secs`, in `phase` when known and
/// at the script statement `at` when it hung in one.
pub fn timeout_report(path: &str, secs: u64, phase: Option<&str>, at: Option<&Where>, json: bool) -> FileReport {
    let phase = phase.filter(|phase| !phase.is_empty());
    let reason = match phase {
        Some(phase) => format!("after {secs}s in {phase}"),
        None => format!("after {secs}s"),
    };
    let mut line = timeout_line(path, secs);
    line.pop();
    if let Some(phase) = phase { line += &format!(" in {phase}"); }
    if let Some(at) = at { line += &format!(" at {}", at.describe()); }
    let mut report = abort_report(path, "TIMEOUT", &reason, Some(line), json);
    if json && let Ok(mut object) = serde_json::from_str::<serde_json::Value>(&report.lines[0]) {
        object["where"] = at.map_or(serde_json::Value::Null, Where::to_json);
        report.lines[0] = object.to_string();
    }
    report
}

/// Writes `<name>.test.png`, `.ref.png` and `.diff.png` for a failed reftest.
pub fn write_failure_pngs(dir: &Path, file: &FileOutcome) {
    let Some((test, reference)) = &file.failure else { return };
    let _ = std::fs::create_dir_all(dir);
    let stem = Path::new(&file.path).file_stem().unwrap_or_default().to_string_lossy().to_string();
    let _ = test.save_png(dir.join(format!("{stem}.test.png")));
    let _ = reference.save_png(dir.join(format!("{stem}.ref.png")));
    if let Some(diff) = diff_pixmap(test, reference) {
        let _ = diff.save_png(dir.join(format!("{stem}.diff.png")));
    }
}

/// Runs one file and formats it as the `wcdriver` binary prints it: the
/// probe's lines, the subtests and a `RESULT` line, or one JSON object.
/// `out_dir` receives the PNGs of a file that does not pass.
pub fn report_file(runner: &Runner, path: &str, json: bool, out_dir: Option<&Path>) -> FileReport {
    let mut report = String::new();
    let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| runner.run_file(path, &mut report, &mut || {})));
    let Ok(outcome) = run else { return abort_report(path, "PANIC", "the runner panicked", Some(format!("PANIC {path}")), json) };
    let (result, reason) = outcome.result();
    if let Some(dir) = out_dir && result != "PASS" {
        write_failure_pngs(dir, &outcome);
    }
    // The console goes to the progress log (stderr with `-v`).
    for entry in &outcome.console {
        (runner.log)(&format!("{}\n", console_line(path, entry)));
    }
    if outcome.console_dropped > 0 {
        (runner.log)(&format!("CONSOLE {path} ({} more calls not kept)\n", outcome.console_dropped));
    }
    if json {
        return FileReport { lines: vec![outcome_json(&outcome, result, &reason)], result: result.to_string() };
    }
    let mut lines: Vec<String> = outcome.unsupported.iter().map(|page| format!("SCRIPT-UNSUPPORTED {page}")).collect();
    lines.extend(report.lines().map(str::to_string));
    for t in &outcome.subtests {
        let message = if t.message.is_empty() { String::new() } else { format!(": {}", t.message) };
        lines.push(format!("  {} {}{message}", t.status, t.name));
    }
    lines.extend(outcome.errors.iter().map(|error| jserror_line(path, error)));
    if outcome.errors_dropped > 0 {
        lines.push(format!("JSERROR {path} {} more errors not listed", outcome.errors_dropped));
    }
    let reason = reason.map(|why| format!(" {why}")).unwrap_or_default();
    lines.push(format!("RESULT {result} {path}{reason}"));
    FileReport { lines, result: result.to_string() }
}

/// Starts the worker protocol lines on the worker's stdout.
const WORKER_MARK: char = '\u{1e}';

fn worker_emit(kind: char, text: &str) {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    // One protocol line per text line: a supervisor reads lines.
    for line in text.split('\n') {
        let _ = writeln!(out, "{WORKER_MARK}{kind} {line}");
    }
    let _ = out.flush();
}

/// The kind and text of a worker protocol line. Other output (libtest's,
/// the engine's timing prints) may precede the mark on the same line.
fn worker_mark(line: &str) -> Option<(char, &str)> {
    let rest = &line[line.find(WORKER_MARK)? + WORKER_MARK.len_utf8()..];
    let mut chars = rest.chars();
    let kind = chars.next()?;
    Some((kind, chars.as_str().strip_prefix(' ').unwrap_or(chars.as_str())))
}

/// Asks a stuck worker where its page is (`where` on its stdin) and waits
/// up to 500 ms for the `W` line.
fn ask_where(stdin: &mut std::process::ChildStdin, lines: &std::sync::mpsc::Receiver<String>) -> Option<Where> {
    use std::io::Write;
    writeln!(stdin, "where").ok()?;
    stdin.flush().ok()?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
    loop {
        let line = lines.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())).ok()?;
        if let Some(('W', text)) = worker_mark(&line) {
            return Where::from_wire(text);
        }
    }
}

/// The `--timeout` worker: runs `files[start..]`, writing each file's
/// start (`S`), phases (`P`), lines (`O`) and verdict (`R`) to stdout as
/// protocol lines a [`supervise`] parent reads; other stdout lines are
/// ignored there. A thread answers the parent's `where` request line on
/// stdin with the script statement the page is in (`W`: a tab-separated
/// [`Where`], or empty), which works while the main thread is stuck.
pub fn run_worker(runner: &Runner, files: &[String], start: usize, json: bool, out_dir: Option<&Path>) {
    runner.set_phase_hook(Box::new(|phase| worker_emit('P', phase)));
    std::thread::spawn(|| {
        use std::io::BufRead;
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if line.trim() == "where" {
                worker_emit('W', &replay_position::current().map(|at| at.to_wire()).unwrap_or_default());
            }
        }
    });
    for (index, path) in files.iter().enumerate().skip(start) {
        worker_emit('S', &index.to_string());
        let report = report_file(runner, path, json, out_dir);
        for line in &report.lines {
            worker_emit('O', line);
        }
        worker_emit('R', &report.result);
    }
}

/// Runs `files` in worker processes (`spawn(start)` starts one on
/// `files[start..]` with its stdout piped) and hands each file's report to
/// `emit`, in order, exactly once. A file still running after `timeout`
/// is reported `TIMEOUT` (with its last phase), the worker is killed and a
/// new one continues after it; a worker that dies mid-file reports it
/// `CRASH`. A Rust thread cannot be stopped, so a hung file costs one
/// process restart, and only then. When the worker's stdin is piped, a
/// timed-out file's report also names the script statement it hung in: the
/// parent asks (`where`) and waits up to 500 ms before killing the worker.
pub fn supervise(files: &[String], timeout: std::time::Duration, json: bool,
    spawn: &mut dyn FnMut(usize) -> std::io::Result<std::process::Child>, emit: &mut dyn FnMut(FileReport))
    -> std::io::Result<()>
{
    use std::io::BufRead;
    use std::sync::mpsc::RecvTimeoutError;
    let mut next = 0;
    while next < files.len() {
        let mut child = spawn(next)?;
        let stdout = child.stdout.take().ok_or_else(|| std::io::Error::other("worker stdout is not piped"))?;
        let mut stdin = child.stdin.take();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() { break; }
            }
        });
        let mut current: Option<(usize, std::time::Instant)> = None;
        let (mut phase, mut lines) = (String::new(), Vec::new());
        loop {
            let wait = current.map_or(std::time::Duration::from_secs(24 * 3600), |(_, started)| timeout.saturating_sub(started.elapsed()));
            match rx.recv_timeout(wait) {
                Ok(line) => {
                    let Some((kind, text)) = worker_mark(&line) else { continue };
                    match Some(kind) {
                        Some('S') => {
                            current = text.trim().parse().ok().map(|index| (index, std::time::Instant::now()));
                            phase.clear();
                            lines.clear();
                        }
                        Some('P') => phase = text.to_string(),
                        Some('O') => lines.push(text.to_string()),
                        Some('R') => {
                            if let Some((index, _)) = current.take() {
                                emit(FileReport { lines: std::mem::take(&mut lines), result: text.trim().to_string() });
                                next = index + 1;
                            }
                        }
                        _ => {}
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    let at = stdin.as_mut().and_then(|stdin| ask_where(stdin, &rx));
                    let _ = child.kill();
                    let _ = child.wait();
                    if let Some((index, _)) = current {
                        emit(timeout_report(&files[index], timeout.as_secs(), Some(&phase), at.as_ref(), json));
                        next = index + 1;
                    }
                    break;
                }
                Err(RecvTimeoutError::Disconnected) => {
                    let status = child.wait();
                    // A worker gone before finishing its files: the file it
                    // was in (else the next one) is reported, never retried.
                    if next < files.len() {
                        let index = current.map_or(next, |(index, _)| index);
                        let why = match status {
                            Ok(status) => format!("the worker exited ({status})"),
                            Err(err) => format!("the worker was lost ({err})"),
                        };
                        emit(abort_report(&files[index], "CRASH", &why, Some(format!("CRASH {}", files[index])), json));
                        next = index + 1;
                    }
                    break;
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_wpt_root_resolves_runtime_urls_only_within_the_replay_case() {
        let resolve = crate::images::resolve_url;
        let base = "file:///wpt/svg/test.svg";
        assert_eq!(resolve("/images/green.png", base), "/images/green.png");
        {
            let _scope = WptFileRoot::enter(Path::new("/wpt"));
            assert_eq!(resolve("/images/green.png", base), "/wpt/images/green.png");
            assert_eq!(resolve("/../images/green.png", base), "/wpt/images/green.png");
            assert_eq!(resolve("/images/green.png?token=/../#fragment", base),
                "/wpt/images/green.png?token=/../#fragment");
            assert_eq!(resolve("green.png", base), "/wpt/svg/green.png");
            assert_eq!(resolve("/wpt/images/green.png", base), "/wpt/images/green.png");
            assert_eq!(resolve("file:///images/green.png", base), "/images/green.png");
            assert_eq!(resolve("/images/green.png", "/outside/test.svg"), "/images/green.png");
        }
        assert_eq!(resolve("/images/green.png", base), "/images/green.png");
    }

    #[test]
    fn embedded_svg_filter_proof_tracks_exact_current_replay_frame() {
        let parent = crate::parse_html("<iframe id='child' src='child.html'></iframe>");
        let owner = parent.get_element_by_id("child").unwrap();
        let source = script_replay::frame_source(&parent, owner);
        let url = Url::parse("https://same.test/parent.html").unwrap();
        let origins = FramePaintOrigins::new(&parent, Some(&url), Path::new("."));
        let frame = || script_replay::FrameDoc {
            iframe: owner,
            source: source.clone(),
            doc: crate::parse_html("<p>Child</p>"),
            renderer: Renderer::new(),
        };
        let eligible = frame();
        let same = FrameAccessOrigin::Http("https://same.test".into());
        assert!(!origins.allows_svg_filter(&parent, &eligible));
        origins.register(&parent, owner, &eligible.doc, &same, false);
        assert!(origins.allows_svg_filter(&parent, &eligible));

        let replacement = frame();
        origins.register(&parent, owner, &replacement.doc, &FrameAccessOrigin::Http("https://other.test".into()), false);
        assert!(!origins.allows_svg_filter(&parent, &eligible), "previous generation with the same source");
        assert!(!origins.allows_svg_filter(&parent, &replacement), "current alternate origin");

        let opaque = frame();
        origins.register(&parent, owner, &opaque.doc, &same, true);
        assert!(!origins.allows_svg_filter(&parent, &opaque), "same response with an opaque sandbox");
    }

    #[test]
    fn reftest_links_read_match_and_mismatch_through_prefixes_once() {
        let html = r#"<link rel="match" href="a-ref.html"><link rel=mismatch href=b-notref.html>
            <html:link rel='match' href='a-ref.html'/><h:link rel="match" href="/c-ref.svg"/><link rel=stylesheet href=s.css>"#;
        assert_eq!(reftest_links(html), vec![(true, "a-ref.html".into()), (false, "b-notref.html".into()),
            (true, "/c-ref.svg".into())]);
        assert!(reftest_links("<p>no links</p>").is_empty());
    }

    #[test]
    fn fuzzy_bounds_take_upper_ends_and_respect_a_named_reference() {
        let html = r#"<meta name="fuzzy" content="maxDifference=0-3;totalPixels=10-200">"#;
        assert_eq!(fuzzy_bounds(html, "x-ref.html"), Some((3, 200)));
        let named = r#"<meta name=fuzzy content="other-ref.html:5;100"><meta name=fuzzy content="x-ref.html:0-2;0-50">"#;
        assert_eq!(fuzzy_bounds(named, "x-ref.html"), Some((2, 50)));
        // `<metadata>` is not a meta element.
        assert_eq!(fuzzy_bounds(r#"<svg:metadata content="fuzzy=1;1"/>"#, "x"), None);
    }

    #[test]
    fn comparisons_apply_the_threshold_fuzz_and_size_rules() {
        let mut a = Pixmap::new(4, 4).unwrap();
        let b = Pixmap::new(4, 4).unwrap();
        assert_eq!(compare_pixmaps(&a, &b), (0, 0, 0));
        a.data_mut()[0] = 20;
        assert_eq!(compare_pixmaps(&a, &b), (0, 1, 20));
        a.data_mut()[4] = 200;
        assert_eq!(compare_pixmaps(&a, &b), (1, 2, 200));
        let fuzzy = r#"<meta name=fuzzy content="0-200;0-2">"#;
        assert!(comparison_holds(fuzzy, "r.html", true, compare_pixmaps(&a, &b)));
        assert!(!comparison_holds("", "r.html", true, compare_pixmaps(&a, &b)));
        assert!(comparison_holds("", "r.html", false, compare_pixmaps(&a, &b)));
        let tall = Pixmap::new(4, 8).unwrap();
        assert_eq!(compare_pixmaps(&b, &tall).0, 32);
        let diff = diff_pixmap(&a, &b).unwrap();
        assert_eq!(&diff.data()[4..8], &[255, 0, 0, 255]);
        assert_eq!(&diff.data()[0..4], &[255, 160, 160, 255]);
    }

    #[test]
    fn relative_replay_paths_produce_local_navigation_urls() {
        let runner = Runner::new(RunnerConfig::new("."), Box::new(|_| {}));
        let path = Path::new("examples/replay_tests/replay-context-page.html");
        let page = runner.load_markup(path).unwrap();
        assert_eq!(page.path, std::path::absolute(path).unwrap());
        assert_eq!(page.page_url().unwrap().to_file_path().unwrap(), page.path);

        let path = page.path.with_file_name("reserved # name.html");
        let page = LoadedMarkup { path: path.clone(), ..page };
        let url = page.page_url().unwrap();
        assert!(url.fragment().is_none());
        assert_eq!(url.to_file_path().unwrap(), path);
    }

    #[test]
    fn local_reference_links_keep_url_query_and_fragment() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
        let runner = Runner::new(RunnerConfig::new(&root), Box::new(|_| {}));
        let page = runner.load_markup(&root.join("replay_tests/script-box.html")).unwrap();
        let path = root.join("replay_tests/blank-ref.html");
        let direct = runner.load_markup(&path).unwrap();
        for href in [
            "blank-ref.html?scale=%23#view",
            "/replay_tests/blank-ref.html?scale=%23#view",
        ] {
            let reference = runner.load_reference(&page, href).unwrap();
            assert_eq!(reference.path, path);
            assert_eq!(reference.html, direct.html);
            assert_eq!(reference.base_url(), direct.base_url());
            assert!(reference.served_url().is_none());
            let url = reference.page_url().unwrap();
            assert_eq!(url.query(), Some("scale=%23"));
            assert_eq!(url.fragment(), Some("view"));
            let nested = runner.load_reference(&reference, "#other").unwrap();
            assert_eq!(nested.path, path);
            let nested_url = nested.page_url().unwrap();
            assert_eq!(nested_url.query(), Some("scale=%23"));
            assert_eq!(nested_url.fragment(), Some("other"));
        }
        for href in ["//example.test/ref.html", "https://example.test/ref.html", "file:///ref.html"] {
            assert!(runner.load_reference(&page, href).is_err());
        }
    }

    #[test]
    fn local_frame_location_keeps_query_fragment_and_relative_scripts() {
        let directory = std::env::temp_dir().join(format!("wc-local-frame-url-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let parent = directory.join("parent.html");
        std::fs::write(&parent, r#"<!doctype html><html class=reftest-wait><p id=result></p>
            <script>
            addEventListener('message', event => {
                document.getElementById('result').textContent = event.data;
                document.documentElement.classList.remove('reftest-wait');
            });
            </script>
            <iframe src="child.html?mode=ready%20now#view"></iframe>"#).unwrap();
        std::fs::write(directory.join("child.html"),
            "<!doctype html><script src='child-script.js'></script>").unwrap();
        std::fs::write(directory.join("child-script.js"), r#"
            addEventListener('load', () => {
                const mode = new URLSearchParams(location.search).get('mode');
                parent.postMessage([location.protocol, location.search, location.hash, mode].join('|'), '*');
            });"#).unwrap();
        let runner = Runner::new(RunnerConfig::new(&directory), Box::new(|_| {}));
        let page = runner.load_markup(&parent).unwrap();
        let rendered = runner.render(&page, true, false);
        std::fs::remove_dir_all(&directory).unwrap();
        match rendered.unwrap().run {
            ScriptRun::Replayed(info, markup, _) => {
                assert_eq!(info.uncaught, 0);
                assert!(markup.contains("file:|?mode=ready%20now|#view|ready now"), "{markup}");
            }
            ScriptRun::Unsupported(reason) => panic!("local frame replay: {reason}"),
            ScriptRun::Off => panic!("local frame replay was disabled"),
        }
    }

    #[test]
    fn attached_child_parent_reads_use_the_live_global_and_origin_checks() {
        let directory = std::env::temp_dir().join(format!("wc-frame-parent-global-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("owner.html");
        std::fs::write(&path, r#"<!doctype html><html class=reftest-wait>
            <p id="result"></p><iframe id="live"></iframe><iframe id="opaque" sandbox="allow-scripts"></iframe>
            <script>
            const outcomes = [];
            window.privateMarker = "root window";
            function reportFromChild() { return window; }
            addEventListener('message', ({data}) => {
                outcomes.push(data);
                if (outcomes.length === 2) {
                    document.querySelector('#result').textContent = outcomes.sort().join('|');
                    document.documentElement.classList.remove('reftest-wait');
                }
            });
            window.onload = () => {
                const live = 'if (parent === top && parent.privateMarker === "root window" && ' +
                    'parent.reportFromChild() === parent) parent.postMessage("same-origin parent", "*");';
                const opaque = 'let blocked = false; try { void parent.privateMarker; } ' +
                    'catch (error) { blocked = error.name === "SecurityError"; } ' +
                    'parent.postMessage(blocked && parent.then === undefined ? "opaque parent blocked" : "opaque access leaked", "*");';
                document.querySelector('#live').srcdoc = '<script>' + live + '</' + 'script>';
                document.querySelector('#opaque').srcdoc = '<script>' + opaque + '</' + 'script>';
            };
            </script>"#).unwrap();
        let runner = Runner::new(RunnerConfig::new(&directory), Box::new(|_| {}));
        let page = runner.load_markup(&path).unwrap();
        let rendered = runner.render(&page, true, false).unwrap();
        std::fs::remove_dir_all(&directory).unwrap();
        match rendered.run {
            ScriptRun::Replayed(info, markup, _) => {
                assert_eq!(info.uncaught, 0, "{markup}");
                assert!(markup.contains(">opaque parent blocked|same-origin parent</p>"), "{markup}");
            }
            ScriptRun::Unsupported(reason) => panic!("frame parent access replay: {reason}"),
            ScriptRun::Off => panic!("frame parent access replay was disabled"),
        }
    }

    #[test]
    fn srcdoc_window_location_loads_a_new_document_without_replacing_its_owner_source() {
        let directory = std::env::temp_dir().join(format!("wc-own-frame-location-{}", std::process::id()));
        let pages = directory.join("pages");
        std::fs::create_dir_all(&pages).unwrap();
        let parent = pages.join("parent.html");
        std::fs::write(&parent, r#"<!doctype html><html class=reftest-wait>
            <p id="result"></p><iframe id="child"></iframe>
            <script>
            const child = document.querySelector('#child');
            const proxy = child.contentWindow;
            let first;
            let loads = 0;
            const source = '<script>parent.rememberDocument(); ' +
                'window.location = "/next.html?state=ready%20now#anchor";</' + 'script>';
            function rememberDocument() {
                first = child.contentDocument;
                if (first.defaultView !== proxy) throw new Error('first window identity');
                child.addEventListener('load', () => {
                    ++loads;
                    const current = child.contentDocument;
                    if (child.contentWindow !== proxy || current === first || current.defaultView !== proxy ||
                        first.defaultView !== null || child.getAttribute('srcdoc') !== source ||
                        child.getAttribute('src') !== null || !location.pathname.endsWith('/pages/parent.html')) {
                        throw new Error('incorrect frame replacement');
                    }
                    const result = current.querySelector('#location').textContent;
                    requestAnimationFrame(() => {
                        document.querySelector('#result').textContent = result + '|' + loads;
                        document.documentElement.classList.remove('reftest-wait');
                    });
                });
            }
            window.onload = () => { child.setAttribute('srcdoc', source); };
            </script>"#).unwrap();
        std::fs::write(directory.join("next.html"), r#"<!doctype html><p id="location"></p>
            <script>
            if (location.hash !== '#anchor') throw new Error('missing initial hash');
            location.hash = '#updated';
            document.querySelector('#location').textContent = location.search + '|' + location.hash;
            </script>"#).unwrap();
        let runner = Runner::new(RunnerConfig::new(&directory), Box::new(|_| {}));
        let page = runner.load_markup(&parent).unwrap();
        let rendered = runner.render(&page, true, false).unwrap();
        std::fs::remove_dir_all(&directory).unwrap();
        match rendered.run {
            ScriptRun::Replayed(info, markup, _) => {
                assert_eq!(info.uncaught, 0, "{markup}");
                assert!(markup.contains("?state=ready%20now|#updated|1"), "{markup}");
            }
            ScriptRun::Unsupported(reason) => panic!("frame navigation replay: {reason}"),
            ScriptRun::Off => panic!("frame navigation replay was disabled"),
        }
    }

    #[test]
    fn parent_source_replacement_supersedes_the_old_childs_location_request() {
        let directory = std::env::temp_dir().join(format!("wc-stale-frame-location-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let parent = directory.join("parent.html");
        std::fs::write(&parent, r#"<!doctype html><html class=reftest-wait>
            <p id="result"></p><iframe id="child"></iframe>
            <script>
            const child = document.querySelector('#child');
            function replaceSource() {
                child.setAttribute('srcdoc', '<p id="expected">new parent source</p>');
                child.addEventListener('load', () => {
                    const value = child.contentDocument.querySelector('#expected').textContent;
                    requestAnimationFrame(() => {
                        document.querySelector('#result').textContent = value;
                        document.documentElement.classList.remove('reftest-wait');
                    });
                });
            }
            window.onload = () => {
                child.setAttribute('srcdoc', '<script>window.location = "/unexpected.html"; ' +
                    'parent.replaceSource();</' + 'script>');
            };
            </script>"#).unwrap();
        std::fs::write(directory.join("unexpected.html"), r#"<!doctype html><script>
            parent.document.querySelector('#result').textContent = 'stale navigation ran';
            </script>"#).unwrap();
        let runner = Runner::new(RunnerConfig::new(&directory), Box::new(|_| {}));
        let page = runner.load_markup(&parent).unwrap();
        let rendered = runner.render(&page, true, false).unwrap();
        std::fs::remove_dir_all(&directory).unwrap();
        match rendered.run {
            ScriptRun::Replayed(info, markup, _) => {
                assert_eq!(info.uncaught, 0, "{markup}");
                assert!(markup.contains(">new parent source</p>"), "{markup}");
                assert!(!markup.contains(">stale navigation ran</p>"), "{markup}");
            }
            ScriptRun::Unsupported(reason) => panic!("frame replacement replay: {reason}"),
            ScriptRun::Off => panic!("frame replacement replay was disabled"),
        }
    }

    #[test]
    fn child_location_base_cannot_expand_the_local_file_navigation_scope() {
        let directory = std::env::temp_dir().join(format!("wc-frame-nav-scope-{}", std::process::id()));
        let corpus = directory.join("corpus");
        std::fs::create_dir_all(&corpus).unwrap();
        let parent = corpus.join("parent.html");
        std::fs::write(&parent, "<p>authorized origin page").unwrap();
        std::fs::write(corpus.join("child.html"), "<p>inside corpus").unwrap();
        std::fs::write(directory.join("outside.html"), "<p>outside corpus").unwrap();
        let runner = Runner::new(RunnerConfig::new(&corpus), Box::new(|_| {}));
        let base = Url::from_directory_path(&directory).unwrap().to_string();
        let request = |href: &str| FrameLocationNavigation {
            base: base.clone(), href: href.to_owned(), local_source: Some(parent.clone()),
        };
        let allowed = runner.load_frame_location_markup(&request("/child.html"));
        let escaped = runner.load_frame_location_markup(&request("outside.html"));
        let traversal = runner.load_frame_location_markup(&request("/../outside.html"));
        let mut opaque = request("/child.html");
        opaque.local_source = None;
        let opaque_file = runner.load_frame_location_markup(&opaque);
        std::fs::remove_dir_all(&directory).unwrap();
        assert!(allowed.is_some());
        assert!(escaped.is_none());
        assert!(traversal.is_none());
        assert!(opaque_file.is_none());
    }

    #[test]
    fn standalone_local_frame_scripts_use_the_committed_location() {
        let directory = std::env::temp_dir().join(format!("wc-standalone-frame-url-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let page = "<!doctype html><body style='margin:0'>\
            <iframe style='display:block;width:30px;height:30px;border:0' src='child.html?mode=paint%20lime#view'></iframe>";
        let standalone = directory.join("standalone.html");
        let scheduled = directory.join("scheduled.html");
        std::fs::write(&standalone, page).unwrap();
        std::fs::write(&scheduled, format!("{page}<script>void 0;</script>")).unwrap();
        std::fs::write(directory.join("child.html"), "<!doctype html><script src='child-script.js'></script>").unwrap();
        std::fs::write(directory.join("child-script.js"), r#"
            addEventListener('load', () => {
                if (location.protocol === 'file:' && location.hash === '#view' &&
                    new URLSearchParams(location.search).get('mode') === 'paint lime') {
                    document.body.style.backgroundColor = 'lime';
                }
            });"#).unwrap();
        let runner = Runner::new(RunnerConfig::new(&directory), Box::new(|_| {}));
        let standalone_page = runner.load_markup(&standalone).unwrap();
        let scheduled_page = runner.load_markup(&scheduled).unwrap();
        let standalone = runner.render(&standalone_page, true, false);
        let scheduled = runner.render(&scheduled_page, true, false);
        let no_script = runner.render(&standalone_page, false, false);
        std::fs::remove_dir_all(&directory).unwrap();

        for (name, rendered, expected) in [
            ("standalone", standalone, [0, 255, 0, 255]),
            ("scheduled", scheduled, [0, 255, 0, 255]),
            ("scripts disabled", no_script, [255, 255, 255, 255]),
        ] {
            let image = rendered.unwrap().pixmap;
            let pixel = image.pixel(5, 5).unwrap();
            assert_eq!([pixel.red(), pixel.green(), pixel.blue(), pixel.alpha()], expected, "{name}");
        }
    }

    #[test]
    fn references_resolve_against_the_wpt_root_or_the_page() {
        let root = Path::new("/wpt");
        assert_eq!(resolve_reference(root, Path::new("/t/a/test.html"), "/x/r.html"), PathBuf::from("/wpt/x/r.html"));
        assert_eq!(resolve_reference(root, Path::new("/t/a/test.html"), "r.html"), PathBuf::from("/t/a/r.html"));
    }

    #[test]
    fn harness_markup_swaps_the_harness_scripts_and_keeps_ordinals() {
        let html = "<script src=\"/resources/testharness.js\"></script>\n<script src='/resources/testharnessreport.js'></script>\
            <script src=\"other.js\"></script><script>test(f)</script>";
        assert!(is_testharness_page(html));
        assert!(!is_testharness_page("<script src=\"a.js\"></script>"));
        let out = harness_markup(html);
        assert_eq!(out.matches("<script").count(), 4);
        assert!(out.starts_with(&format!("<script>{TESTHARNESS_JS}")));
        assert!(!out.contains("testharness.js\""));
        assert!(out.contains("\n<script></script><script src=\"other.js\"></script><script>test(f)</script>"));
        assert!(!TESTHARNESS_JS.contains("</script"));

        let svg = "<svg xmlns='http://www.w3.org/2000/svg' xmlns:h='http://www.w3.org/1999/xhtml'>\
            <h:script src='/resources/testharness.js'/>\
            <h:script src='/resources/testharnessreport.js'/>\
            <script>test(f)</script></svg>";
        assert!(is_testharness_page(svg));
        let out = harness_markup(svg);
        assert!(out.contains(&format!("<script>{TESTHARNESS_JS}")));
        assert!(out.ends_with("<script></script><script>test(f)</script></svg>"));
        assert!(!out.contains("<h:script"));
        let out = script_markup_for_document(svg, true, true);
        assert!(out.contains(&format!("<script><![CDATA[{TESTHARNESS_JS}")));
        assert!(out.contains("]]></script><script></script>"));
    }

    #[test]
    fn svg_harness_loads_qualified_script_sources_in_order() {
        let svg = "<svg xmlns='http://www.w3.org/2000/svg' xmlns:h='http://www.w3.org/1999/xhtml'>\
            <h:script src='/resources/testharness.js'/>\
            <h:script type='module' src='/replay-context-page-support.js'/>\
            <script>test(f)</script></svg>";
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/replay_tests");
        let out = script_markup_for_document(svg, true, true);
        let sources = script_replay::page_script_sources(&out, &fixtures, &fixtures).unwrap();
        assert_eq!(sources.len(), 3);
        assert_eq!(sources[0].source, TESTHARNESS_JS);
        assert_eq!(sources[1].ordinal, 1);
        assert!(sources[1].source.contains("export function write"));
        assert!(sources[1].module.is_some());
        assert_eq!(sources[2].source, "test(f)");

        let reftest = svg.replace("<h:script src='/resources/testharness.js'/>", "");
        let out = script_markup_for_document(&reftest, true, false);
        let sources = script_replay::page_script_sources(&out, &fixtures, &fixtures).unwrap();
        assert_eq!(sources.len(), 2);
        assert!(sources[0].source.contains("export function write"));
        assert_eq!(sources[1].source, "test(f)");
    }

    #[test]
    fn strip_iframe_fallback_preserves_scripts_and_comments() {
        let input = "<!-- <iframe> in a comment -->\
            <script>// a comment about the <iframe>\nconst end = '</iframe>';\n</script>\
            <textarea><iframe>literal</iframe></textarea>\
            <IFRAME srcdoc='<p>content</p>'>fallback</IFRAME>\
            <script>const after = true;</script>";
        let expected = input.replace(">fallback</IFRAME>", "></IFRAME>");
        assert_eq!(strip_iframe_fallback(input), expected);
    }

    #[test]
    fn tag_close_skips_quoted_angle_brackets() {
        let html = r#"<iframe srcdoc="<b>x</b>" id='a>b'>"#;
        assert_eq!(tag_close(html, 0), Some(html.len() - 1));
        assert_eq!(tag_close("<p", 0), None);
    }

    #[test]
    fn file_results_follow_the_probe_verdicts() {
        let edge = |pass| EdgeOutcome { matching: true, href: "r.html".into(), differing: 3, pass };
        let mut file = FileOutcome { kind: TestKind::Reftest, edges: vec![edge(true)], any_pass: true, ..FileOutcome::default() };
        assert_eq!(file.result(), ("PASS", None));
        assert_eq!(file.diff(), Some(3));
        file.unsupported = vec!["/t.html Intl".into()];
        assert_eq!(file.result(), ("HOLLOW", Some("/t.html Intl".into())));
        file.any_pass = false;
        assert_eq!(file.result().0, "FAIL");
        file.edges.clear();
        assert_eq!(file.result().0, "FAIL");
        let subtest = |status: &str| Subtest { name: "s".into(), status: status.into(), message: String::new() };
        let mut harness = FileOutcome { kind: TestKind::Testharness, replayed: Some((1, 0)),
            subtests: vec![subtest("PASS")], ..FileOutcome::default() };
        assert_eq!(harness.result(), ("PASS", None));
        harness.subtests.push(subtest("TIMEOUT"));
        assert_eq!(harness.result().0, "FAIL");
        harness.replayed = Some((1, 1));
        assert_eq!(harness.result().0, "ERROR");
        harness.replayed = None;
        harness.unsupported = vec!["/t.html Intl".into()];
        assert_eq!(harness.result(), ("SCRIPT-UNSUPPORTED", Some("/t.html Intl".into())));
        assert_eq!(FileOutcome { kind: TestKind::Missing, ..FileOutcome::default() }.result().0, "MISSING");
    }

    #[test]
    fn timeout_reports_keep_the_probe_line_and_name_the_phase() {
        assert_eq!(timeout_line("/t/a.html", 30), "TIMEOUT /t/a.html after 30s\n");
        let text = timeout_report("/t/a.html", 2, Some("script replay (a.html)"), None, false);
        assert_eq!(text.result, "TIMEOUT");
        assert_eq!(text.lines, vec!["TIMEOUT /t/a.html after 2s in script replay (a.html)".to_string(),
            "RESULT TIMEOUT /t/a.html after 2s in script replay (a.html)".to_string()]);
        let json = timeout_report("/t/a.html", 2, None, None, true);
        let value: serde_json::Value = serde_json::from_str(&json.lines[0]).unwrap();
        assert_eq!(value["result"], "TIMEOUT");
        assert_eq!(value["reason"], "after 2s");
        assert_eq!(value["path"], "/t/a.html");
        assert!(value["where"].is_null());
    }

    #[test]
    fn timeout_reports_name_the_hung_statement() {
        let at = Where { script: 1, line: 3, column: 5, round: 2, snippet: "d.offsetWidth;".into() };
        let text = timeout_report("/t/a.html", 2, Some("script replay (a.html)"), Some(&at), false);
        assert_eq!(text.lines[0], "TIMEOUT /t/a.html after 2s in script replay (a.html) at script 1 line 3:5 round 2: d.offsetWidth;");
        assert_eq!(text.lines[1], "RESULT TIMEOUT /t/a.html after 2s in script replay (a.html)");
        let json = timeout_report("/t/a.html", 2, Some("script replay (a.html)"), Some(&at), true);
        let value: serde_json::Value = serde_json::from_str(&json.lines[0]).unwrap();
        assert_eq!(value["where"], serde_json::json!({ "script": 1, "line": 3, "column": 5, "round": 2, "snippet": "d.offsetWidth;" }));
        assert_eq!(timeout_line_at("/t/a.html", 2, Some(&at)), "TIMEOUT /t/a.html after 2s at script 1 line 3:5 round 2: d.offsetWidth;\n");
        assert_eq!(timeout_line_at("/t/a.html", 2, None), "TIMEOUT /t/a.html after 2s\n");
    }

    #[test]
    fn fresh_replay_oracle_preserves_svg_hover_through_mixed_html_layout() {
        let runner = Runner::new(RunnerConfig::new(PathBuf::new()), Box::new(|_| {}));
        let mut renderer = runner.new_renderer();
        let base = "about:oracle-mixed-svg-hover";
        let html = concat!(
            "<!doctype html><title>Hover</title>",
            "<style>rect{width:100px;height:100px;fill:red} rect:hover{fill:green}</style>",
            "<p>You should see a green square, and no red.</p>\n",
            "<svg><defs><rect id='shape'></rect></defs><use href='#shape'></use></svg>",
        );
        let mut doc = renderer.load_html_with_base(html, base, 800.0, 600.0);
        let mut pixels = Pixmap::new(800, 600).unwrap();
        renderer.render(&mut doc, &mut pixels, 1.0);
        doc.process_pointer_motion((50.0, 100.0));
        renderer.render(&mut doc, &mut pixels, 1.0);
        let body = doc.body().unwrap();
        assert!(doc.find_webcore(body).unwrap().children.iter().any(crate::layout::preparation::anonymous));
        let state = oracle_state(&doc);
        assert!(state.svg_hover.as_ref().unwrap().is_ok());
        let markup = format!("<!doctype html>{}", oracle_markup(&doc, &state));
        assert!(!markup.contains("anonymous-block"));
        assert!(!doc.inner_html(body).contains("anonymous-block"));
        let oracle = runner.fresh(&markup, base, None, false, &state, None).unwrap();
        assert_eq!(pixels.data(), oracle.data());

        let literal = doc.create_element("anonymous-block");
        doc.set_text_content(literal, "real content");
        doc.append_child(body, literal);
        assert_eq!(doc.outer_html(literal), "<anonymous-block>real content</anonymous-block>");
        assert!(doc.inner_html(body).contains("<anonymous-block>real content</anonymous-block>"));
    }

    #[test]
    fn fresh_replay_oracle_carries_nested_svg_use_hover_without_events() {
        let runner = Runner::new(RunnerConfig::new(PathBuf::new()), Box::new(|_| {}));
        let base = "about:oracle-svg-use-hover";
        let html = concat!(
            "<!doctype html><style>body{margin:0} svg{display:block}",
            "rect{fill:red} rect:hover{fill:green}</style>",
            "<svg width='100' height='100'><defs><rect id='leaf' width='20' height='20'/>",
            "<g id='root'><use href='#leaf' x='4' y='4'/></g></defs>",
            "<use id='left' href='#root'/><use id='right' href='#root' x='40'/></svg>",
        );
        let mut renderer = runner.new_renderer();
        let mut doc = renderer.load_html_with_base(html, base, 800.0, 600.0);
        let mut pixels = Pixmap::new(800, 600).unwrap();
        renderer.render(&mut doc, &mut pixels, 1.0);
        doc.process_pointer_motion((50.0, 10.0));
        renderer.render(&mut doc, &mut pixels, 1.0);
        let source = doc.get_element_by_id("leaf");
        assert_eq!(doc.svg_use_hover_path().last().unwrap().corresponding, source);

        let state = oracle_state(&doc);
        assert_eq!(state.svg_hover.as_ref().unwrap().as_ref().unwrap().hosts.len(), 2);
        let markup = format!("<!doctype html>{}", oracle_markup(&doc, &state));
        let mut fresh = renderer.load_html_with_base(&markup, base, 800.0, 600.0);
        let host = fresh.get_element_by_id("right").unwrap();
        for event in ["pointerover", "pointermove", "mouseover", "mousemove"] {
            fresh.add_event_listener(host, event, Box::new(move |_, _| panic!("unexpected {event}")),
                crate::dom::events::ListenerOptions::default());
        }
        apply_oracle_state(&mut fresh, &state).unwrap();
        assert_eq!(fresh.hovered_box, host);
        assert_eq!(fresh.svg_use_hover_path().last().unwrap().corresponding,
            fresh.get_element_by_id("leaf"));
        let oracle = runner.fresh(&markup, base, None, false, &state, None).unwrap();
        assert_eq!(pixels.data(), oracle.data());
        let without_hover = runner.fresh(&markup, base, None, false, &OracleState { svg_hover: None, ..state }, None)
            .unwrap();
        assert_ne!(oracle.pixel(50, 10), without_hover.pixel(50, 10));
        assert_eq!(oracle.pixel(10, 10), without_hover.pixel(10, 10));
    }

    #[test]
    fn fresh_replay_oracle_restores_direct_html_root_text_in_source_order() {
        let runner = Runner::new(RunnerConfig::new(PathBuf::new()), Box::new(|_| {}));
        let mut renderer = runner.new_renderer();
        let base = "about:oracle-root-text";
        let mut doc = renderer.load_html_with_base(
            concat!(
                "<!doctype html><html><head><style>span{color:green}",
                "body{writing-mode:vertical-rl;width:0;height:0}",
                "html::after{content:'After';display:block}",
                "</style></head><body><span>Body</span></body></html>",
            ),
            base, 800.0, 600.0,
        );
        let root = doc.document_element().unwrap();
        let body = doc.body().unwrap();
        let before = doc.create_text_node(" before <Body> ");
        let after = doc.create_text_node(" end ");
        doc.insert_before(root, before, body);
        doc.append_child(root, after);
        renderer.layout_engine().layout(&mut doc, 800.0);
        let state = oracle_state(&doc);
        assert_eq!(state.root_text, [(1, " before <Body> ".to_owned()), (3, " end ".to_owned())]);
        let markup = format!("<!doctype html>{}", oracle_markup(&doc, &state));
        assert!(!markup.contains("before &lt;Body&gt;"));
        assert!(!markup.contains("<anonymous-block"));
        let mut pristine = renderer.load_html_with_base(&markup, base, 800.0, 600.0);
        apply_oracle_state(&mut pristine, &state).unwrap();
        let root = pristine.document_element().unwrap();
        let body = pristine.body().unwrap();
        let children = pristine.child_nodes(root);
        assert_eq!(children.len(), 4);
        assert_eq!(pristine.text_content(children[1]), " before <Body> ");
        assert_eq!(children[2], body);
        assert_eq!(pristine.text_content(children[3]), " end ");
        assert_eq!(pristine.text_content(body), "Body");

        renderer.layout_engine().layout(&mut doc, 800.0);
        let mut original = Pixmap::new(800, 600).unwrap();
        renderer.render(&mut doc, &mut original, 1.0);
        let restored = runner.fresh(&markup, base, None, false, &state, None).unwrap();
        assert_eq!(compare_pixmaps(&original, &restored).0, 0);
    }

    #[test]
    fn fresh_replay_oracle_restores_selection_without_focusing_the_editor() {
        let runner = Runner::new(RunnerConfig::new(PathBuf::new()), Box::new(|_| {}));
        let mut renderer = runner.new_renderer();
        let base = "about:oracle-selection";
        let mut document = renderer.load_html_with_base(
            "<!doctype html><body contenteditable><blockquote id=target>word</blockquote></body>",
            base, 800.0, 600.0,
        );
        let target = document.get_element_by_id("target").unwrap();
        let text = document.child_nodes(target)[0];
        assert!(document.selection_set_base_and_extent(text, 4, text, 0));
        assert!(document.active_element().is_none());
        let state = oracle_state(&document);
        let markup = format!("<!doctype html>{}", oracle_markup(&document, &state));
        let mut snapshot = renderer.load_html_with_base(&markup, base, 800.0, 600.0);
        apply_oracle_state(&mut snapshot, &state).unwrap();
        assert!(snapshot.active_element().is_none());
        assert_eq!(snapshot.selection_api_direction(), "backward");
        assert_eq!(snapshot.selection_to_string(), "word");

        let mut live = Pixmap::new(800, 600).unwrap();
        renderer.render(&mut document, &mut live, 1.0);
        let fresh = runner.fresh(&markup, base, None, false, &state, None).unwrap();
        assert_eq!(compare_pixmaps(&live, &fresh).0, 0);
    }

    #[test]
    fn fresh_replay_oracle_carries_native_caret_before_a_dom_selection_read() {
        let runner = Runner::new(RunnerConfig::new(PathBuf::new()), Box::new(|_| {}));
        let mut renderer = runner.new_renderer();
        let base = "about:oracle-native-caret";
        let mut document = renderer.load_html_with_base(
            "<!doctype html><body><div id=target contenteditable>word</div></body>",
            base, 800.0, 600.0,
        );
        let target = document.get_element_by_id("target").unwrap();
        document.editor.set_caret_from_hit(target, 2, false);
        assert!(document.dom_selection_range().is_none());
        let state = oracle_state(&document);
        assert!(matches!(state.selection, Some(Ok(_))));
        let markup = format!("<!doctype html>{}", oracle_markup(&document, &state));

        let mut live = Pixmap::new(800, 600).unwrap();
        renderer.render(&mut document, &mut live, 1.0);
        let fresh = runner.fresh(&markup, base, None, false, &state, None).unwrap();
        assert_eq!(compare_pixmaps(&live, &fresh).0, 0);
    }

    #[test]
    fn fresh_replay_oracle_repaints_worklets_with_script_registered_properties() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let runner = Runner::new(RunnerConfig::new(root), Box::new(|_| {}));
        let page = LoadedMarkup {
            path: root.join("examples/replay_tests/fresh-paint-worklet.html"),
            html: r#"<!doctype html><html class=reftest-wait><style>
                body { margin: 0 }
                div { width: 40px; height: 30px; background-image: paint(tint) }
                </style><body><div></div><script>
                CSS.registerProperty({
                    name: '--tint', syntax: '<color>', inherits: false, initialValue: 'lime'
                });
                const url = URL.createObjectURL(new Blob([`
                    registerPaint('tint', class {
                        static get inputProperties() { return ['--tint']; }
                        paint(ctx, size, properties) {
                            ctx.fillStyle = properties.get('--tint').toString();
                            ctx.fillRect(0, 0, size.width, size.height);
                        }
                    });
                `], { type: 'text/javascript' }));
                CSS.paintWorklet.addModule(url).then(() => {
                    URL.revokeObjectURL(url);
                    document.documentElement.classList.remove('reftest-wait');
                });
                </script></body></html>"#.into(),
            document_url: None,
        };
        let rendered = runner.render(&page, true, false).expect("painted page");
        let ScriptRun::Replayed(info, markup, state) = rendered.run else {
            panic!("paint worklet fixture did not finish replay");
        };
        assert_eq!(info.uncaught, 0);
        assert_eq!(state.properties[0].name, "--tint");
        assert_eq!(state.paint_modules.as_ref().map(|modules| modules.entries.len()), Some(1));
        let base = page.base_url().unwrap();
        let fresh = runner.fresh(&markup, &base, None, false, &state, None).unwrap();
        assert_eq!(rendered.pixmap.pixel(10, 10).unwrap(),
            tiny_skia::ColorU8::from_rgba(0, 255, 0, 255).premultiply());
        assert_eq!(compare_pixmaps(&rendered.pixmap, &fresh).0, 0);

        let changed_markup = markup.replacen("<div></div>", "<div style=\"--tint:red\"></div>", 1);
        let changed = runner.fresh(&changed_markup, &base, None, false, &state, None).unwrap();
        assert_eq!(changed.pixel(10, 10).unwrap(),
            tiny_skia::ColorU8::from_rgba(255, 0, 0, 255).premultiply());
    }

    /// Debug-build stand-in for `wcdriver run <list> --xml`: runs the files
    /// named in `REPLAY_PROBE_LIST` (testharness mode) and prints each report.
    #[test]
    #[ignore]
    fn replay_probe_list() {
        let Ok(list) = std::env::var("REPLAY_PROBE_LIST") else { return };
        let wpt = Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt")
            .canonicalize().expect("current WPT checkout");
        let mut config = RunnerConfig::new(&wpt);
        config.xml = true;
        config.parser_script_checkpoints = std::env::var_os("WC_REFTEST_PARSER_SCRIPTS").is_some();
        config.fail_on_error = std::env::var_os("REPLAY_PROBE_FAIL_ON_ERROR").is_some();
        if let Ok(origin) = std::env::var("WC_WPT_ORIGIN") {
            config.wpt_origin = Some(WptOrigin::parse(&origin).expect("valid WC_WPT_ORIGIN"));
        }
        if let Some(hosts) = std::env::var_os("WC_WPT_HOSTS_FILE") {
            configure_wpt_hosts(Path::new(&hosts)).expect("valid WC_WPT_HOSTS_FILE");
        }
        let runner = Runner::new(config, Box::new(|line: &str| {
            if line.starts_with("LOAD-ERROR ") || line.starts_with("SCRIPT-UNSUPPORTED ") {
                print!("{line}");
            }
        }));
        for path in std::fs::read_to_string(list).unwrap().lines().filter(|l| !l.is_empty()) {
            for line in report_file(&runner, path, false, None).lines {
                println!("{line}");
            }
        }
    }

    /// The worker side of `supervisor_reports_a_hanging_file_and_continues`
    /// (this test binary re-run as a child); a no-op on its own.
    #[test]
    #[ignore]
    fn replay_worker_entry() {
        let Ok(list) = std::env::var("REPLAY_WORKER_LIST") else { return };
        let start = std::env::var("REPLAY_WORKER_START").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
        let files: Vec<String> = std::fs::read_to_string(list).unwrap().lines().map(str::to_string).collect();
        let wpt = Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
        let runner = Runner::new(RunnerConfig::new(&wpt), Box::new(|_: &str| {}));
        run_worker(&runner, &files, start, false, None);
    }

    /// `--timeout`: a page whose script does not return in time (a forced
    /// relayout per iteration; the replay's 3M-step limit is far away) is
    /// reported `TIMEOUT` with its phase, and a new worker runs the file
    /// after it.
    #[test]
    fn supervisor_reports_a_hanging_file_and_continues() {
        let dir = std::env::temp_dir().join(format!("wc-replay-hang-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/replay_tests");
        std::fs::write(dir.join("hangs.html"), format!("<!DOCTYPE html><link rel=match href=\"{}\">\
            <div id=d></div><script>\nvar n = 0;\nfor (var i = 0; ; i++) {{\n  d.style.width = (i % 100) + \"px\";\n  d.offsetWidth;\n}}\n</script>", fixtures.join("blank-ref.html").display())).unwrap();
        // The file after the hang is one that needs no rendering (a missing
        // file), so a loaded machine cannot time it out too.
        let files = vec![dir.join("hangs.html").display().to_string(), dir.join("missing.html").display().to_string()];
        let list = dir.join("files.list");
        std::fs::write(&list, files.join("\n")).unwrap();
        let mut starts = Vec::new();
        let mut reports = Vec::new();
        supervise(&files, std::time::Duration::from_secs(2), false, &mut |start| {
            starts.push(start);
            std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "replay_runner::tests::replay_worker_entry", "--ignored", "--nocapture", "--test-threads=1"])
                .env("REPLAY_WORKER_LIST", &list).env("REPLAY_WORKER_START", start.to_string())
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null())
                .spawn()
        }, &mut |report| reports.push(report)).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(starts, vec![0, 1]);
        assert_eq!(reports.len(), 2, "{reports:?}");
        assert_eq!(reports[0].result, "TIMEOUT", "{reports:?}");
        // The phase is `script replay` unless a loaded machine spent the
        // 2 s before the script.
        let line = &reports[0].lines[0];
        assert!(line.starts_with(&format!("TIMEOUT {} after 2s in ", files[0])), "{reports:?}");
        // The hung statement: one of the loop body's two (the relayout in
        // `offsetWidth` is nearly all of an iteration); a loaded machine
        // that never reached the script reports no position.
        if line.contains("script replay") {
            let at = line.split(" at script ").nth(1).unwrap_or_else(|| panic!("no position: {reports:?}"));
            assert!(at.starts_with("0 line 5:3 round 0: d.offsetWidth;")
                || at.starts_with("0 line 4:3 round 0: d.style.width = (i % 100) + \"px\";"), "{at}");
        }
        assert!(line.contains("(hangs.html)"), "{reports:?}");
        assert_eq!(reports[1].result, "MISSING", "{reports:?}");
        assert_eq!(reports[1].lines, vec![format!("MISSING {}", files[1]), format!("RESULT MISSING {}", files[1])]);
    }

    struct UnsupportedEngine;

    impl PageScriptEngine for UnsupportedEngine {
        fn run_page(&self, page: PageScriptContext<'_, '_>) -> Result<Option<script_replay::ReplayInfo>, String> {
            assert!(page.html.contains("<script"));
            Err("custom backend".into())
        }
    }

    #[test]
    fn replay_runner_uses_the_selected_script_engine() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/replay_tests");
        let runner = Runner::with_script_engine(
            RunnerConfig::new(&dir),
            Box::new(|_| {}),
            Box::new(UnsupportedEngine),
        );
        let mut report = String::new();
        let path = dir.join("script-box.html");
        let outcome = runner.run_file(path.to_str().unwrap(), &mut report, &mut || {});
        assert!(outcome.unsupported.iter().any(|reason| reason.contains("custom backend")), "{report}");
        assert!(outcome.replayed.is_none(), "{report}");
    }

    /// The fixtures in `examples/replay_tests/` through the runner the
    /// `wcdriver` binary uses: matching and differing scripted reftests and
    /// testharness pages.
    #[test]
    fn replay_runner_fixtures() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/replay_tests");
        let wpt = Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
        let runner = Runner::new(RunnerConfig::new(&wpt), Box::new(|_: &str| {}));
        let run = |name: &str| {
            let mut report = String::new();
            let file = runner.run_file(&dir.join(name).display().to_string(), &mut report, &mut || {});
            (file, report)
        };

        let (file, report) = run("script-box.html");
        assert_eq!(file.result(), ("PASS", None), "{report}");
        assert_eq!(file.kind, TestKind::Reftest);
        assert!(file.replayed.is_some_and(|(frames, uncaught)| frames >= 2 && uncaught == 0), "{report}");
        assert!(report.contains("SCRIPT-REPLAYED ") && report.contains("PASS ") && report.contains(" == script-box-ref.html diff=0"),
            "{report}");

        let (file, report) = run("fails.html");
        assert_eq!(file.result().0, "FAIL", "{report}");
        assert!(file.diff().is_some_and(|diff| diff >= 10_000), "{report}");
        assert!(file.failure.is_some());

        let (file, report) = run("bails.html");
        assert_eq!(file.result(), ("FAIL", None), "{report}");
        assert_eq!(file.diff(), Some(10_000), "{report}");
        assert!(file.replayed.is_some_and(|(_, uncaught)| uncaught == 0), "{report}");

        let (file, report) = run("testharness.html");
        assert_eq!(file.kind, TestKind::Testharness);
        let names: Vec<(&str, &str)> = file.subtests.iter().map(|t| (t.name.as_str(), t.status.as_str())).collect();
        assert_eq!(names, vec![("layout is readable", "PASS"), ("numbers and arrays", "PASS"),
            ("async_test after a timeout", "PASS"), ("promise_test resolves", "PASS"),
            ("assert_implements and element.title", "PASS"), ("Promise.withResolvers and array element call", "PASS"),
            ("promise test waits for setup", "PASS"), ("setup and promise tests retain registration order", "PASS")],
            "{:?} {:?} {report}", file.subtests, file.unsupported);
        assert_eq!(file.result(), ("PASS", None));

        let (file, report) = run("testharness-fails.html");
        assert_eq!(file.result().0, "FAIL", "{report}");
        assert_eq!(file.subtests.len(), 2, "{:?} {:?}", file.subtests, file.unsupported);
        assert_eq!(file.subtests[0].status, "PASS");
        assert_eq!(file.subtests[1].status, "FAIL");
        assert_eq!(file.subtests[1].message, "assert_equals: letters expected \"b\" but got \"a\"");

        let (file, report) = run("testharness-setup-error.html");
        assert_eq!(file.result(), ("ERROR", Some("promise_setup failed (Error: setup rejected)".into())), "{report}");
        assert_eq!(file.subtests.len(), 1, "{report}");
        assert_eq!(file.subtests[0].name, "test queued after rejected setup", "{report}");
        assert_eq!(file.subtests[0].status, "NOTRUN", "{report}");
        assert!(file.replayed.is_some_and(|(_, uncaught)| uncaught == 0), "{report}");
    }

    #[test]
    fn replay_runner_assertion_contracts() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let runner = Runner::new(RunnerConfig::new(&root.join("data/wpt/wpt")), Box::new(|_| {}));
        let path = root.join("examples/replay_tests/assertion-contracts.html");
        let mut report = String::new();
        let file = runner.run_file(&path.display().to_string(), &mut report, &mut || {});
        let expected = [
            ("exact error constructor", None),
            ("wrong error constructor", Some("assert_throws_js:")),
            ("derived error constructor", Some("assert_throws_js:")),
            ("nested assertion propagates", Some("assert_unreached: nested assertion")),
            ("exact thrown values", None),
            ("signed zero mismatch", Some("assert_throws_exactly:")),
            ("own and inherited property keys", None),
            ("own property is not inherited", Some("assert_inherits:")),
            ("correct rejection constructor", None),
            ("wrong rejection constructor", Some("promise_rejects_js:")),
            ("fulfilled promise", Some("promise_rejects_js:")),
            ("exact rejection identity", None),
            ("wrong rejection identity", Some("promise_rejects_exactly:")),
            ("correct DOM rejection name", None),
            ("explicit DOM rejection constructor", None),
            ("legacy DOM rejection code name", None),
            ("wrong DOM rejection name", Some("promise_rejects_dom:")),
            ("same-name JavaScript error is rejected", Some("promise_rejects_dom:")),
            ("fulfilled DOM assertion promise", Some("promise_rejects_dom:")),
            ("nested DOM rejection assertion propagates", Some("assert_unreached: nested DOM rejection assertion")),
        ];
        assert_eq!(file.subtests.len(), expected.len(), "{report}");
        for (actual, (name, failure)) in file.subtests.iter().zip(expected) {
            assert_eq!(actual.name, name, "{report}");
            assert_eq!(actual.status, if failure.is_some() { "FAIL" } else { "PASS" }, "{report}");
            if let Some(prefix) = failure {
                assert!(actual.message.starts_with(prefix), "{name}: {}", actual.message);
            }
        }
    }

    #[test]
    fn fresh_oracle_carries_submitted_fields_and_visible_validation() {
        let markup = "<!doctype html><form id=form><input id=required required>\
            <input id=optional><button id=submit>Submit</button></form>";
        let mut renderer = Renderer::new();
        let mut document = renderer.load_html(markup, 800.0);
        let form = document.get_element_by_id("form").unwrap();
        let submit = document.get_element_by_id("submit").unwrap();
        assert!(!document.validate_user_form_submission(form, submit));
        let original = document.validation_report().unwrap();
        let state = oracle_state(&document);
        let mut fresh = renderer.load_html(markup, 800.0);
        apply_oracle_state(&mut fresh, &state).unwrap();
        let required = fresh.get_element_by_id("required").unwrap();
        let optional = fresh.get_element_by_id("optional").unwrap();
        let restored = fresh.validation_report().unwrap();
        assert_eq!(restored.node_id, required);
        assert_eq!(restored.message, original.message);
        assert_eq!(fresh.query_selector("input:user-invalid"), Some(required));
        assert_eq!(fresh.query_selector("input:user-valid"), Some(optional));
    }

    #[test]
    fn fresh_print_oracle_uses_carried_rules_and_selected_sheet() {
        let wpt = Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
        let runner = Runner::new(RunnerConfig::new(&wpt), Box::new(|_| {}));
        let print = PrintReftest {
            setup: crate::layout::paged::PageSetup::WPT_PRINT,
            viewport: (384.0, 192.0),
            pages: Some(vec![(2, 2)]),
        };
        let state = OracleState {
            sheets: vec![[
                "@page { size: 480px 288px; margin: 48px; }",
                "@page second { size: 360px 240px; margin: 30px; }",
                "html { print-color-adjust: exact; }",
                "body { margin: 0; }",
                "div { width: 40px; height: 40px; background: green; }",
                "#second { page: second; }",
            ].into_iter().map(str::to_string).collect()],
            ..OracleState::default()
        };
        let image = runner.fresh(
            "<!doctype html><style></style><div></div><div id=second></div>",
            "", None, false, &state, Some(&print),
        ).unwrap();
        assert_eq!((image.width(), image.height()), (360, 240));
        let block = image.pixel(30, 30).unwrap();
        assert_eq!((block.red(), block.green(), block.blue()), (0, 128, 0));
    }

    #[test]
    fn replay_runner_shadow_dom() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let runner = Runner::new(
            RunnerConfig::new(&root.join("data/wpt/wpt")),
            Box::new(|_: &str| {}),
        );
        for (fixture, subtests) in [
            ("shadow-root.html", 5),
            ("shadow-mutation-validation.html", 2),
            ("shadow-focus-stylesheets.html", 2),
        ] {
            let path = root.join("examples/replay_tests").join(fixture);
            let mut report = String::new();
            let file = runner.run_file(&path.display().to_string(), &mut report, &mut || {});
            assert_eq!(file.kind, TestKind::Testharness, "{fixture}: {report}");
            assert_eq!(file.subtests.len(), subtests, "{fixture}: {:?}", file.subtests);
            assert_eq!(
                file.result(), ("PASS", None),
                "{fixture}: {report} {:?} {:?}", file.subtests, file.errors,
            );
        }
    }

    #[test]
    fn replay_runner_same_origin_popup_replace_resolves_native_transition_ready() {
        let directory = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("examples/replay_tests").canonicalize().unwrap();
        let runner = Runner::new(RunnerConfig::new(&directory), Box::new(|_: &str| {}));
        let mut report = String::new();
        let path = directory.join("popup-view-transition.html");
        let file = runner.run_file(&path.display().to_string(), &mut report, &mut || {});
        assert_eq!(file.kind, TestKind::Testharness, "{report}");
        assert_eq!(file.subtests.len(), 2, "{report}");
        assert_eq!(file.result(), ("PASS", None), "{report}");
        assert!(file.errors.is_empty(), "{:?} {report}", file.errors);
    }

    /// `window.open`, `opener`, `location`, `history`, `postMessage` and
    /// `BroadcastChannel` (replay r10, OG-replay): `windows.html` opens
    /// itself with `?mode=` and every subtest passes.
    #[test]
    fn replay_runner_windows_navigation_and_messaging() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/replay_tests");
        let wpt = Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
        let runner = Runner::new(RunnerConfig::new(&wpt), Box::new(|_: &str| {}));
        let mut report = String::new();
        let file = runner.run_file(&dir.join("windows.html").display().to_string(), &mut report, &mut || {});
        let got: Vec<(&str, &str, &str)> = file.subtests.iter().map(|t| (t.name.as_str(), t.status.as_str(), t.message.as_str())).collect();
        assert_eq!(file.kind, TestKind::Testharness, "{report}");
        assert_eq!(got.len(), 6, "{got:?} {:?} {report}", file.unsupported);
        for (name, status, message) in &got {
            assert_eq!(*status, "PASS", "{name}: {message} {got:?} {:?} {report}", file.unsupported);
        }
        assert_eq!(file.result(), ("PASS", None), "{report}");
    }

    /// Replay r11 bindings: `bindings-r11.html` (CanvasFilter, CSSContainerRule,
    /// `in` on a style declaration, `removeAttributeNS`, `createDocument`,
    /// `adoptNode`, `DOMParser`) passes every subtest, and `svg-onload.svg`
    /// (an `onload` content attribute on the root `<svg>`) matches its reference.
    #[test]
    fn replay_runner_r11_bindings() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/replay_tests");
        let wpt = Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
        let runner = Runner::new(RunnerConfig::new(&wpt), Box::new(|_: &str| {}));
        let mut report = String::new();
        let file = runner.run_file(&dir.join("bindings-r11.html").display().to_string(), &mut report, &mut || {});
        let got: Vec<(&str, &str, &str)> = file.subtests.iter().map(|t| (t.name.as_str(), t.status.as_str(), t.message.as_str())).collect();
        assert_eq!(file.kind, TestKind::Testharness, "{report}");
        assert_eq!(got.len(), 5, "{got:?} {:?} {report}", file.unsupported);
        for (name, status, message) in &got {
            assert_eq!(*status, "PASS", "{name}: {message} {got:?} {:?} {report}", file.unsupported);
        }
        let mut report = String::new();
        let file = runner.run_file(&dir.join("svg-onload.svg").display().to_string(), &mut report, &mut || {});
        assert_eq!(file.result(), ("PASS", None), "{report}");
    }

    #[test]
    fn replay_runner_event_watcher() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let runner = Runner::new(
            RunnerConfig::new(&root.join("data/wpt/wpt")),
            Box::new(|_: &str| {}),
        );
        let path = root.join("examples/replay_tests/event-watcher.html");
        let mut report = String::new();
        let file = runner.run_file(&path.display().to_string(), &mut report, &mut || {});
        assert_eq!(file.kind, TestKind::Testharness, "{report}");
        assert_eq!(file.subtests.len(), 1, "{report}");
        assert_eq!(file.result(), ("PASS", None), "{report}");
    }

    /// Page errors and console calls: `js-errors.html` matches its
    /// reference, yet its script rejects a promise and throws in a timer.
    #[test]
    fn replay_runner_reports_page_errors_and_console_calls() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/replay_tests");
        let wpt = Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
        let seen = std::rc::Rc::new(RefCell::new(Vec::<String>::new()));
        let sink = seen.clone();
        let runner = Runner::new(RunnerConfig::new(&wpt), Box::new(move |line: &str| sink.borrow_mut().push(line.to_string())));
        let path = dir.join("js-errors.html").display().to_string();

        let report = report_file(&runner, &path, false, None);
        assert_eq!(report.result, "PASS", "{report:?}");
        let errors: Vec<&str> = report.lines.iter().map(String::as_str).filter(|line| line.starts_with("JSERROR")).collect();
        assert_eq!(errors, vec![
            format!("JSERROR {path} nope at script 0 line 4:3 (unhandled promise rejection)"),
            format!("JSERROR {path} TypeError: cannot read `x` of undefined at script 0 line 8:5 (timer)"),
        ]);
        assert_eq!(report.lines.last().unwrap(), &format!("RESULT PASS {path}"));
        // The console goes to the progress log, not to the report.
        let console: Vec<String> = seen.borrow().iter().filter(|line| line.starts_with("CONSOLE")).map(|line| line.trim_end().to_string()).collect();
        assert_eq!(console, vec![format!("CONSOLE {path} log loaded 2"), format!("CONSOLE {path} warn careful"),
            format!("CONSOLE {path} error about to fail")]);
        assert!(report.lines.iter().all(|line| !line.starts_with("CONSOLE")));

        let json = report_file(&runner, &path, true, None);
        let value: serde_json::Value = serde_json::from_str(&json.lines[0]).unwrap();
        assert_eq!(value["errors"].as_array().unwrap().len(), 2, "{value}");
        let timer = &value["errors"][1];
        assert_eq!((timer["type"].as_str(), timer["message"].as_str(), timer["task"].as_str()),
            (Some("TypeError"), Some("cannot read `x` of undefined"), Some("timer")));
        assert_eq!((timer["where"]["script"].as_u64(), timer["where"]["line"].as_u64(), timer["where"]["column"].as_u64(),
            timer["where"]["snippet"].as_str()), (Some(0), Some(8), Some(5), Some("missing.x;")));
        assert!(timer["where"]["round"].as_u64().unwrap() >= 1);
        assert_eq!(value["console"].as_array().unwrap().len(), 3);
        assert_eq!(value["console"][2]["level"], "error");
        assert_eq!(value["console"][2]["where"]["line"], 7);

        // `--fail-on-error`: a page error fails a file whose pixels match.
        let mut config = RunnerConfig::new(&wpt);
        config.fail_on_error = true;
        let strict = Runner::new(config, Box::new(|_: &str| {}));
        let failed = report_file(&strict, &path, false, None);
        assert_eq!(failed.result, "FAIL", "{failed:?}");
        assert_eq!(failed.lines.last().unwrap(), &format!("RESULT FAIL {path} js error"));
        let clean = dir.join("script-box.html").display().to_string();
        let report = report_file(&strict, &clean, false, None);
        assert_eq!(report.result, "PASS", "{report:?}");
        assert!(report.lines.iter().all(|line| !line.starts_with("JSERROR")));
    }

    /// A page that leaves the subset is `SCRIPT-UNSUPPORTED`, not a page error.
    #[test]
    fn a_bailing_page_reports_no_js_error() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/replay_tests");
        let wpt = Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
        let mut config = RunnerConfig::new(&wpt);
        config.fail_on_error = true;
        let runner = Runner::with_script_engine(config, Box::new(|_: &str| {}), Box::new(UnsupportedEngine));
        let path = dir.join("bails.html").display().to_string();
        let report = report_file(&runner, &path, false, None);
        assert_eq!(report.result, "HOLLOW", "{report:?}");
        assert!(report.lines.iter().any(|line| line.starts_with("SCRIPT-UNSUPPORTED")
            && line.contains("custom backend")), "{report:?}");
        assert!(report.lines.iter().all(|line| !line.starts_with("JSERROR")), "{report:?}");
    }
}
