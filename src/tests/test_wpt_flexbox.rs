//! Web Platform Tests — the `css-flexbox` suite, check-layout subset.
//!
//! These are the W3C's own tests, not fixtures written here, so they probe
//! behaviour nobody on this side thought to construct. A `check-layout` test
//! carries its expectations in the markup as `data-expected-width`,
//! `data-expected-height`, `data-offset-x` and `data-offset-y` — the values
//! WPT's `check-layout-th.js` would read from `offsetWidth`, `offsetHeight`,
//! `offsetLeft` and `offsetTop`. Most need no script engine: the numbers are
//! attributes, and the DOM already answers all four. A page that mutates the
//! DOM between `checkLayout()` calls replays through `script_replay`, which
//! checks at each call (`run_scripted`).
//!
//! The local corpus lives at `data/wpt/css-flexbox`. A checkout without the
//! corpus can still build and run the rest of the tests.

use std::path::PathBuf;

/// Where the corpus is expected, relative to this crate.
fn corpus_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data/wpt")
}

fn corpus_dir() -> PathBuf {
    corpus_root().join("css-flexbox")
}

/// Point WPT's root-relative URLs at the local corpus.
///
/// A test says `href="/fonts/ahem.css"`, meaning the WPT server's root. With a
/// `file://` base that resolves to the filesystem root and the font never
/// loads — and 62 of these 75 tests are written against Ahem, whose exact
/// metrics are the whole reason WPT uses it for baseline and sizing tests.
/// Without it they measure the fallback font and fail for a reason that has
/// nothing to do with layout.
fn resolve_wpt_roots(html: &str, root: &std::path::Path) -> String {
    let base = format!("file://{}", root.display());
    // The local Ahem stylesheet names its sibling font with a relative URL.
    let ahem = format!("file://{}/fonts/ahem.css", corpus_root().display());
    html.replace("href=\"/fonts/ahem.css\"", &format!("href=\"{ahem}\""))
        .replace("href='/fonts/ahem.css'", &format!("href='{ahem}'"))
        .replace("href=\"/", &format!("href=\"{base}/"))
        .replace("src=\"/", &format!("src=\"{base}/"))
        .replace("href='/", &format!("href='{base}/"))
        .replace("src='/", &format!("src='{base}/"))
}

/// The viewport WPT assumes.
const VIEWPORT_W: f32 = 800.0;
const VIEWPORT_H: f32 = 600.0;

/// One element's expectations, as the harness would read them.
struct Expect {
    id: u32,
    width: Option<f32>,
    height: Option<f32>,
    off_x: Option<f32>,
    off_y: Option<f32>,
}

fn num(doc: &crate::types::Document, id: u32, attr: &str) -> Option<f32> {
    doc.get_attribute(id, attr)?.trim().parse::<f32>().ok()
}

/// Run one test file. Returns (checks, failures).
fn run_one(path: &std::path::Path) -> (usize, Vec<String>) {
    run_one_in(path, &corpus_root())
}

/// Load one test file whose root-relative URLs resolve against `root` and
/// wait for its fonts and images, as `load` would.
fn load_test(html: &str, path: &std::path::Path) -> (crate::Renderer, crate::types::Document) {
    // The trailing slash makes `support/x.png` resolve inside the test's own
    // directory; without it the base's last segment was replaced and every
    // image item measured as a broken 0x0 image.
    let base = format!(
        "file://{}/",
        path.parent().unwrap_or(std::path::Path::new("")).display()
    );
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html_with_base(html, &base, VIEWPORT_W, VIEWPORT_H);
    // check-layout runs on `load`, after fonts and images arrive: wait.
    for _ in 0..200 {
        // Workers enqueue the result before decrementing. Read the count
        // first so a completion between the poll and the count cannot get lost.
        let images_idle = doc.images_in_flight.load(std::sync::atomic::Ordering::Acquire) == 0;
        let fonts = r.layout_engine().poll_pending_fonts_budgeted(64, std::time::Duration::from_millis(20));
        if fonts { crate::frame::mark_font_layout_dirty(&mut doc.root); }
        let changed = doc.poll_pending_images() | fonts;
        if changed {
            let engine = r.layout_engine();
            engine.viewport_h = VIEWPORT_H;
            engine.layout(&mut doc, VIEWPORT_W);
        }
        if images_idle && !changed && !r.layout_engine().has_pending_fonts() { break; }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    (r, doc)
}

/// Every element carrying an expectation, in document order, among `scope`
/// (`None`: the whole document).
fn expectations(doc: &crate::types::Document, scope: Option<&[u32]>) -> Vec<Expect> {
    let mut wanted: Vec<Expect> = Vec::new();
    for attr in [
        "[data-expected-width]",
        "[data-expected-height]",
        "[data-offset-x]",
        "[data-offset-y]",
    ] {
        for id in crate::dom::query_selector_all_ids(&doc.root, attr) {
            if wanted.iter().any(|e| e.id == id) || scope.is_some_and(|scope| !scope.contains(&id)) {
                continue;
            }
            wanted.push(Expect {
                id,
                width: num(doc, id, "data-expected-width"),
                height: num(doc, id, "data-expected-height"),
                off_x: num(doc, id, "data-offset-x"),
                off_y: num(doc, id, "data-offset-y"),
            });
        }
    }
    wanted
}

/// Compare `wanted` against the current layout; adds to `checks`/`fails`.
fn check_expectations(doc: &mut crate::types::Document, name: &str, wanted: &[Expect], checks: &mut usize,
    fails: &mut Vec<String>)
{
    // A whole pixel: WPT's expectations are integers and the harness itself
    // compares rounded values.
    const TOL: f32 = 1.0;
    for e in wanted {
        let label = doc.get_attribute(e.id, "id").map(|id| format!(" ({id})")).unwrap_or_default();
        let mut check = |what: &str, got: f32, want: Option<f32>, out: &mut Vec<String>| {
            let Some(want) = want else { return };
            *checks += 1;
            if (got - want).abs() > TOL {
                out.push(format!("{name}: {what} {} != {want}", got.round()));
                if std::env::var("WPT_FLEX_VERBOSE").or_else(|_| std::env::var("WPT_VERBOSE"))
                    .is_ok_and(|only| name.contains(&only)) {
                    eprintln!("  {name} #{}{} {what} {got} != {want}", e.id,
                        label);
                }
            }
        };
        check("width", doc.offset_width(e.id), e.width, fails);
        check("height", doc.offset_height(e.id), e.height, fails);
        let (ox, oy) = (doc.offset_left(e.id), doc.offset_top(e.id));
        check("offset-x", ox, e.off_x, fails);
        check("offset-y", oy, e.off_y, fails);
    }
}

/// The elements `checkLayout(selector)` reads (`check-layout-th.js`): each
/// match's parent and the match's subtree.
fn check_layout_scope(doc: &crate::types::Document, selector: &str) -> Vec<u32> {
    let mut scope = Vec::new();
    for node in doc.query_selector_all(selector) {
        if let Some(parent) = doc.parent_element(node) {
            scope.push(parent);
        }
        scope.push(node);
        scope.extend(doc.query_selector_all_within(node, "*"));
    }
    scope.sort_unstable();
    scope.dedup();
    scope
}

/// Drop the testharness scripts, which `checkLayout`, `setup` and `done`
/// stand in for natively; the rest of the page's script replays.
fn strip_harness_scripts(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(at) = rest.find("<script") {
        let Some(open_end) = rest[at..].find('>').map(|k| at + k) else { break };
        let open = &rest[at..=open_end];
        let harness = ["testharness.js", "testharnessreport.js", "check-layout-th.js"]
            .iter().any(|file| open.contains(file));
        let close = rest[open_end..].find("</script>").map(|k| open_end + k + "</script>".len());
        match close {
            Some(end) if harness => {
                out.push_str(&rest[..at]);
                rest = &rest[end..];
            }
            _ => {
                out.push_str(&rest[..=open_end]);
                rest = &rest[open_end + 1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Replay the page's script with `checkLayout` checking at each call.
/// `None` when the page cannot replay (outside the interpreter's subset, an
/// uncaught exception) or never calls `checkLayout`: the caller then checks
/// the unmutated document, as before scripts ran.
fn run_scripted(html: &str, path: &std::path::Path, root: &std::path::Path, name: &str)
    -> Option<(usize, Vec<String>)>
{
    if std::env::var("WPT_CHECK_NOSCRIPT").is_ok() {
        return None;
    }
    let dir = path.parent().unwrap_or(std::path::Path::new(""));
    let sources = crate::tests::script_replay::page_script_sources(&strip_harness_scripts(html), dir, root).ok()?;
    let (mut r, mut doc) = load_test(html, path);
    let state: std::rc::Rc<std::cell::RefCell<(usize, usize, Vec<String>)>> = Default::default();
    let sink = state.clone();
    let name_owned = name.to_string();
    let hook = Box::new(move |doc: &mut crate::types::Document, selector: &str| {
        let scope = check_layout_scope(doc, selector);
        let wanted = expectations(doc, Some(&scope));
        let mut sink = sink.borrow_mut();
        let (calls, checks, fails) = &mut *sink;
        *calls += 1;
        check_expectations(doc, &name_owned, &wanted, checks, fails);
    });
    let result = crate::tests::script_replay::with_check_layout(hook, || {
        crate::tests::script_replay::replay_scripts_indexed(&mut doc, &mut r, &sources, false, &mut Vec::new())
    });
    let verbose = std::env::var("WPT_VERBOSE").is_ok_and(|only| name.contains(&only));
    match result {
        Ok(info) if info.uncaught == 0 => {}
        Ok(info) => {
            if verbose { eprintln!("  {name}: script replay: {} uncaught", info.uncaught); }
            return None;
        }
        Err(why) => {
            if verbose { eprintln!("  {name}: script replay unsupported: {why}"); }
            return None;
        }
    }
    let (calls, checks, fails) = std::rc::Rc::try_unwrap(state).ok()?.into_inner();
    (calls > 0 && checks > 0).then_some((checks, fails))
}

/// Run one test file whose root-relative URLs resolve against `root`.
/// A page that calls `checkLayout` from its script is replayed
/// (`script_replay`), checking at each call; otherwise, or when the replay
/// fails, the expectations in the markup are checked after load.
fn run_one_in(path: &std::path::Path, root: &std::path::Path) -> (usize, Vec<String>) {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return (0, Vec::new());
    };
    let html = resolve_wpt_roots(&raw, root);
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    if raw.contains("checkLayout(") {
        if let Some(result) = run_scripted(&html, path, root, &name) {
            return result;
        }
    }
    let (_r, mut doc) = load_test(&html, path);
    let wanted = expectations(&doc, None);
    let mut checks = 0usize;
    let mut fails: Vec<String> = Vec::new();
    check_expectations(&mut doc, &name, &wanted, &mut checks, &mut fails);
    (checks, fails)
}

/// Report the suite's standing. This does NOT assert a pass rate — it records
/// one, so a change that moves it shows up as a number in the output rather
/// than as a red build nobody can act on. Tighten it to a ratchet once the
/// rate is known and stable.
#[test]
fn wpt_css_flexbox_check_layout() {
    let dir = corpus_dir();
    let Ok(entries) = std::fs::read_dir(&dir) else {
        eprintln!("WPT corpus absent at {} — skipping.", dir.display());
        return;
    };

    let mut files: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().map(|x| x == "html").unwrap_or(false))
        .collect();
    files.sort();

    let mut tests = 0usize;
    let mut passed = 0usize;
    let mut total_checks = 0usize;
    // Per test: how many assertions failed, and the first one, which is
    // usually enough to say WHY without drowning the report.
    let mut failing: Vec<(String, usize, String)> = Vec::new();

    for path in &files {
        let Ok(src) = std::fs::read_to_string(path) else {
            continue;
        };
        if !src.contains("data-expected-") && !src.contains("data-offset-") {
            continue;
        }
        let (checks, fails) = run_one(path);
        if checks == 0 {
            continue;
        }
        tests += 1;
        total_checks += checks;
        match fails.first() {
            None => passed += 1,
            Some(first) => {
                let name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string();
                failing.push((name, fails.len(), first.clone()));
            }
        }
    }

    let failed_checks: usize = failing.iter().map(|(_, n, _)| n).sum();
    let ok_checks = total_checks - failed_checks;
    eprintln!(
        "\nWPT css-flexbox (check-layout): {passed}/{tests} tests, \
               {ok_checks}/{total_checks} assertions ({:.1}%)",
        100.0 * ok_checks as f64 / total_checks.max(1) as f64
    );
    if !failing.is_empty() {
        // Fewest failures first: the tests closest to passing are the ones
        // whose cause is easiest to isolate.
        failing.sort_by_key(|(_, n, _)| *n);
        eprintln!("failing ({}), nearest first:", failing.len());
        for (name, n, first) in &failing {
            eprintln!(
                "  {n:>4} × {name}  — {}",
                first.split_once(": ").map(|(_, r)| r).unwrap_or(first)
            );
        }
    }

    assert!(
        tests > 0,
        "corpus present but no check-layout tests found in {}",
        dir.display()
    );

    // A ratchet, not a target. It only ever moves up: fixing a bug raises the
    // floor, and a regression that drops the count fails here with the tests
    // that broke listed above. Raise it whenever the number goes up.
    // Two ratchets, both floors that only move up. The assertion count is the
    // sensitive one: a test needs EVERY assertion to pass, so a real fix often
    // moves hundreds of assertions without flipping a single test.
    const TEST_FLOOR: usize = 59;
    const CHECK_FLOOR: usize = 3127;
    assert!(
        passed >= TEST_FLOOR,
        "WPT css-flexbox regressed: {passed}/{tests} tests pass, floor is {TEST_FLOOR}"
    );
    assert!(
        ok_checks >= CHECK_FLOOR,
        "WPT css-flexbox regressed: {ok_checks}/{total_checks} assertions, floor is {CHECK_FLOOR}"
    );
}

/// The full upstream checkout (`data/wpt/wpt`), when present.
fn full_wpt_root() -> PathBuf {
    corpus_root().join("wpt")
}

/// Every check-layout test under `dir`, recursively, sorted. Reference,
/// support and manual files are skipped.
fn check_layout_files(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = path.file_name().unwrap_or_default().to_string_lossy().to_string();
            if path.is_dir() {
                if !matches!(name.as_str(), "support" | "resources" | "reference") { stack.push(path); }
                continue;
            }
            if !name.ends_with(".html") || name.contains("-ref") || name.contains("-manual") { continue; }
            let Ok(src) = std::fs::read_to_string(&path) else { continue };
            if src.contains("check-layout") && (src.contains("data-expected-") || src.contains("data-offset-")) {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

/// Run a full-tree suite and enforce its two floors. Returns nothing: the
/// standing is printed, nearest failures first, like the flexbox ratchet.
/// Pages that call `checkLayout` from script replay it; a page whose script
/// falls outside the interpreter's subset measures the unmutated document.
/// `WPT_CHECK_LIST=1` prints every file's result, `WPT_CHECK_NOSCRIPT=1`
/// disables the replay (for comparisons).
fn run_full_suite(suite: &str, test_floor: usize, check_floor: usize) {
    let root = full_wpt_root();
    let dir = root.join("css").join(suite);
    let files = check_layout_files(&dir);
    if files.is_empty() {
        eprintln!("WPT corpus absent at {} — skipping.", dir.display());
        return;
    }
    let (mut tests, mut passed, mut total_checks) = (0usize, 0usize, 0usize);
    let mut failing: Vec<(String, usize, String)> = Vec::new();
    for path in &files {
        let (checks, fails) = run_one_in(path, &root);
        if std::env::var("WPT_CHECK_LIST").is_ok() {
            eprintln!("FILE {} {}/{checks}", path.strip_prefix(&dir).unwrap_or(path).display(), checks - fails.len());
        }
        if checks == 0 { continue; }
        tests += 1;
        total_checks += checks;
        match fails.first() {
            None => passed += 1,
            Some(first) => {
                let name = path.strip_prefix(&dir).unwrap_or(path).display().to_string();
                failing.push((name, fails.len(), first.clone()));
            }
        }
    }
    let failed_checks: usize = failing.iter().map(|(_, n, _)| n).sum();
    let ok_checks = total_checks - failed_checks;
    eprintln!("\nWPT {suite} (check-layout): {passed}/{tests} tests, {ok_checks}/{total_checks} assertions ({:.1}%)",
        100.0 * ok_checks as f64 / total_checks.max(1) as f64);
    failing.sort_by_key(|(_, n, _)| *n);
    for (name, n, first) in &failing {
        eprintln!("  {n:>4} × {name}  — {}", first.split_once(": ").map(|(_, r)| r).unwrap_or(first));
    }
    assert!(passed >= test_floor, "WPT {suite} regressed: {passed}/{tests} tests pass, floor is {test_floor}");
    assert!(ok_checks >= check_floor,
        "WPT {suite} regressed: {ok_checks}/{total_checks} assertions, floor is {check_floor}");
}

/// css-grid check-layout ratchet over the full checkout. Floors only rise.
#[test]
fn wpt_css_grid_check_layout() {
    run_full_suite("css-grid", 406, 27622);
}

/// css-tables check-layout ratchet over the full checkout. Floors only rise.
#[test]
fn wpt_css_tables_check_layout() {
    run_full_suite("css-tables", 23, 861);
}

/// css-multicol check-layout ratchet over the full checkout. Floors only rise.
#[test]
fn wpt_css_multicol_check_layout() {
    run_full_suite("css-multicol", 10, 137);
}

/// The full css-flexbox check-layout tree (a superset of the local corpus,
/// including subdirectories). Floors only rise.
#[test]
fn wpt_css_flexbox_full_check_layout() {
    run_full_suite("css-flexbox", 181, 11068);
}

/// Probe: run the check-layout files listed in `WPT_FILES` (whitespace
/// separated absolute paths; root-relative URLs resolve against the full
/// checkout) and print every failing check. Ignored; a debugging aid.
#[test]
#[ignore]
fn probe_wpt_check_layout_files() {
    let Ok(files) = std::env::var("WPT_FILES") else { return; };
    let root = full_wpt_root();
    for path in files.split_whitespace() {
        let (checks, fails) = run_one_in(std::path::Path::new(path), &root);
        eprintln!("{path}: {}/{checks} pass", checks - fails.len());
        for fail in fails { eprintln!("  {fail}"); }
    }
}
