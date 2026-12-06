//! `wcdriver`: runs scripted HTML tests — WPT-style reftests and
//! testharness.js tests — using BabyJS with Webcore as its host.
//! Build from the Webcore workspace with `cargo build --release -p wcdriver`.

use std::cell::Cell;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use webcore::replay_runner::{is_testharness_page, reftest_links, report_file, run_worker, supervise, FileReport, Runner,
    RunnerConfig, WptOrigin, configure_wpt_hosts};
use webcore::script_replay::{ReplayException, with_exception_debugger};

const HELP: &str = "\
wcdriver — run scripted HTML tests (reftests and testharness.js tests) in webcore

USAGE:
    wcdriver run <file|dir|list.list>... [options]

OPTIONS:
    --wpt-root <dir>   WPT checkout for root-relative URLs (/resources/..., /fonts/Ahem.ttf).
                       Default: the nearest ancestor holding resources/testharness.js,
                       else data/wpt/wpt under a test or working directory ancestor.
    --wpt-origin <URL> Load the selected checkout's pages and resources through wptserve.
    --wpt-hosts-file <file>
                       WPT host mappings from `wpt make-hosts-file` for this process.
    --xml              XHTML parsing rules for .xht/.xhtml/.xml files (svg: prefixes, <div/>).
    --no-script        Render without replaying scripts.
    --timeout <secs>   Report a file still running after <secs> as TIMEOUT and go on
                       (tests run in a worker process, restarted after a timeout).
                       Also REPLAY_TIMEOUT=<secs>. Default: no limit.
    --fail-on-error    A file whose scripts threw an uncaught error or left an unhandled
                       rejection (a JSERROR line) is FAIL (\"js error\") even if its pixels match.
    --debug-on-exception  Pause on thrown JavaScript exceptions and inspect the page's stack.
    --out <dir>        Write <name>.test.png, .ref.png and .diff.png for failing reftests.
    --json             One JSON object per test on stdout (see the wcdriver README).
    -v, --verbose      Progress lines (START, SCRIPT-UNSUPPORTED, CONSOLE, ...) on stderr.
    -h, --help         This help.

A directory runs every .html/.htm/.xht/.xhtml/.svg file in it (recursively) that
links a reference or loads testharness.js. A .list file names one test per line.
Exit status: 0 when every test passes, 1 otherwise, 2 on bad usage.
";

struct Options {
    inputs: Vec<PathBuf>,
    wpt_root: Option<PathBuf>,
    wpt_origin: Option<(String, WptOrigin)>,
    wpt_hosts_file: Option<PathBuf>,
    xml: bool,
    script: bool,
    out: Option<PathBuf>,
    json: bool,
    verbose: bool,
    timeout: Option<u64>,
    fail_on_error: bool,
    debug_on_exception: bool,
    /// Hidden `worker` command: `(list file, first index)`.
    worker: Option<(PathBuf, usize)>,
}

fn parse_args() -> Result<Options, String> {
    let mut args = std::env::args().skip(1);
    let mut options = Options { inputs: Vec::new(), wpt_root: None, wpt_origin: None, wpt_hosts_file: None,
        xml: false, script: true, out: None, json: false,
        verbose: false, timeout: None, fail_on_error: false, debug_on_exception: false, worker: None };
    let worker = match args.next().as_deref() {
        Some("run") => false,
        Some("worker") => true,
        Some("-h" | "--help") | None => return Err(String::new()),
        Some(other) => return Err(format!("unknown command {other:?}")),
    };
    let mut start = 0;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--wpt-root" => options.wpt_root = Some(args.next().ok_or("--wpt-root needs a directory")?.into()),
            "--wpt-origin" => {
                let value = args.next().ok_or("--wpt-origin needs an HTTP or HTTPS origin")?;
                let origin = WptOrigin::parse(&value).map_err(|error| format!("--wpt-origin: {error}"))?;
                options.wpt_origin = Some((value, origin));
            }
            "--wpt-hosts-file" => options.wpt_hosts_file = Some(args.next().ok_or("--wpt-hosts-file needs a path")?.into()),
            "--out" => options.out = Some(args.next().ok_or("--out needs a directory")?.into()),
            "--timeout" => {
                let secs = args.next().ok_or("--timeout needs seconds")?;
                options.timeout = Some(secs.parse().map_err(|_| format!("bad --timeout {secs:?}"))?);
            }
            "--start" if worker => start = args.next().and_then(|s| s.parse().ok()).ok_or("--start needs an index")?,
            "--xml" => options.xml = true,
            "--no-script" => options.script = false,
            "--fail-on-error" => options.fail_on_error = true,
            "--debug-on-exception" => options.debug_on_exception = true,
            "--json" => options.json = true,
            "-v" | "--verbose" => options.verbose = true,
            "-h" | "--help" => return Err(String::new()),
            flag if flag.starts_with('-') => return Err(format!("unknown option {flag}")),
            path => options.inputs.push(path.into()),
        }
    }
    if options.wpt_hosts_file.is_some() && options.wpt_origin.is_none() {
        return Err("--wpt-hosts-file requires --wpt-origin".into());
    }
    if options.inputs.is_empty() {
        return Err("no test files given".into());
    }
    if worker {
        options.worker = Some((options.inputs[0].clone(), start));
    } else if options.timeout.is_none() && let Ok(secs) = std::env::var("REPLAY_TIMEOUT") {
        options.timeout = Some(secs.trim().parse().map_err(|_| format!("bad REPLAY_TIMEOUT {secs:?}"))?);
    }
    if options.timeout == Some(0) {
        return Err("--timeout must be at least 1 second".into());
    }
    if options.debug_on_exception && (options.timeout.is_some() || worker || !options.script) {
        return Err("--debug-on-exception requires scripts and a foreground run without a timeout".into());
    }
    Ok(options)
}

const EXTENSIONS: [&str; 6] = ["html", "htm", "xht", "xhtml", "svg", "xml"];

/// Whether a file found in a directory walk is a test.
fn is_test_file(path: &Path) -> bool {
    if !path.extension().and_then(|e| e.to_str()).is_some_and(|e| EXTENSIONS.contains(&e)) {
        return false;
    }
    std::fs::read_to_string(path).is_ok_and(|html| !reftest_links(&html).is_empty() || is_testharness_page(&html))
}

fn collect(input: &Path, out: &mut Vec<PathBuf>) {
    if input.is_dir() {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(input).map(|dir| dir.filter_map(|e| e.ok().map(|e| e.path())).collect())
            .unwrap_or_default();
        entries.sort();
        for entry in entries {
            if entry.is_dir() { collect(&entry, out) } else if is_test_file(&entry) { out.push(entry) }
        }
    } else if input.extension().is_some_and(|e| e == "list") {
        let list = std::fs::read_to_string(input).unwrap_or_default();
        out.extend(list.lines().map(str::trim).filter(|l| !l.is_empty()).map(PathBuf::from));
    } else {
        out.push(input.to_path_buf());
    }
}

/// Locate an enclosing WPT checkout, or a checkout under an ancestor’s data directory.
fn find_wpt_root(file: &Path) -> Option<PathBuf> {
    let file = std::fs::canonicalize(file).ok()?;
    if let Some(root) = file.ancestors().find(|dir| dir.join("resources/testharness.js").is_file()) {
        return Some(root.to_path_buf());
    }
    file.ancestors()
        .map(|dir| dir.join("data/wpt/wpt"))
        .find(|dir| dir.join("resources/testharness.js").is_file())
}

fn new_runner(options: &Options, wpt_root: PathBuf) -> Runner {
    let mut config = RunnerConfig::new(wpt_root);
    config.wpt_origin = options.wpt_origin.as_ref().map(|(_, origin)| origin.clone());
    config.xml = options.xml;
    config.script = options.script;
    config.fail_on_error = options.fail_on_error;
    let verbose = options.verbose;
    Runner::new(
        config,
        Box::new(move |line: &str| {
            if verbose {
                eprint!("{line}");
            }
        }),
    )
}

fn inspect_exception(stop: &ReplayException) -> bool {
    let show_frame = |index: usize| {
        let frame = &stop.frames[index];
        if let Some(at) = &frame.location {
            eprintln!("#{index} {}", at.describe().escape_debug());
        } else {
            eprintln!("#{index} source location unavailable");
        }
    };
    eprintln!("JavaScript exception in {}: {}", stop.task, stop.reason.escape_debug());
    let mut selected = 0;
    show_frame(selected);
    let mut input = String::new();
    loop {
        eprint!("(wcdriver exception) ");
        let _ = io::stderr().flush();
        input.clear();
        match io::stdin().read_line(&mut input) {
            Ok(0) | Err(_) => return false,
            Ok(_) => {}
        }
        let words: Vec<_> = input.split_whitespace().collect();
        match words.as_slice() {
            [] | ["continue" | "c"] => return true,
            ["detach"] => return false,
            ["stack" | "bt"] => (0..stop.frames.len()).for_each(show_frame),
            ["frame", index] => match index.parse::<usize>() {
                Ok(index) if index < stop.frames.len() => { selected = index; show_frame(selected); }
                _ => eprintln!("unknown frame {index:?}"),
            },
            ["vars"] => for (name, value) in &stop.frames[selected].variables {
                eprintln!("{} = {}", name.escape_debug(), value.as_deref().unwrap_or("<uninitialized>").escape_debug());
            },
            ["print" | "p", name] => match stop.frames[selected].variables.iter().find(|(binding, _)| &**binding == *name) {
                Some((_, value)) => eprintln!("{} = {}", name.escape_debug(), value.as_deref().unwrap_or("<uninitialized>").escape_debug()),
                None => eprintln!("{name:?} is not in scope"),
            },
            _ => eprintln!("Commands: stack, frame <number>, vars, print <name>, continue, detach"),
        }
    }
}

fn main() {
    let options = match parse_args() {
        Ok(options) => options,
        Err(why) if why.is_empty() => {
            print!("{HELP}");
            std::process::exit(if std::env::args().nth(1).is_some() { 0 } else { 2 });
        }
        Err(why) => {
            eprintln!("wcdriver: {why}\n\n{HELP}");
            std::process::exit(2);
        }
    };
    if let Some(path) = &options.wpt_hosts_file
        && let Err(error) = configure_wpt_hosts(path)
    {
        eprintln!("wcdriver: {}: {error}", path.display());
        std::process::exit(2);
    }
    // A worker of `--timeout` (`supervise`): its list is exact, already
    // collected, and its root resolved by the parent.
    if let Some((list, start)) = &options.worker {
        let files: Vec<String> = std::fs::read_to_string(list).unwrap_or_default().lines().map(str::to_string).collect();
        let runner = new_runner(&options, options.wpt_root.clone().unwrap_or_default());
        run_worker(&runner, &files, *start, options.json, options.out.as_deref());
        return;
    }
    let mut paths = Vec::new();
    for input in &options.inputs {
        collect(input, &mut paths);
    }
    let files: Vec<String> = paths.iter().map(|path| path.to_string_lossy().to_string()).collect();
    let wpt_root = options.wpt_root.clone()
        .or_else(|| paths.first().and_then(|f| find_wpt_root(f)))
        .or_else(|| std::env::current_dir().ok().and_then(|dir| find_wpt_root(&dir)))
        .unwrap_or_else(|| PathBuf::from("data/wpt/wpt"));
    let (mut passed, mut total) = (0usize, 0usize);
    let mut counts: std::collections::BTreeMap<String, usize> = Default::default();
    let mut emit = |report: FileReport| {
        let mut out = std::io::stdout().lock();
        for line in &report.lines {
            let _ = writeln!(out, "{line}");
        }
        let _ = out.flush();
        total += 1;
        if report.result == "PASS" { passed += 1; }
        *counts.entry(report.result).or_default() += 1;
    };
    match options.timeout {
        None => {
            let runner = new_runner(&options, wpt_root);
            let mut run = || {
                for file in &files {
                    emit(report_file(&runner, file, options.json, options.out.as_deref()));
                }
            };
            if options.debug_on_exception {
                let attached = Cell::new(true);
                with_exception_debugger(move |stop| {
                    if attached.get() { attached.set(inspect_exception(stop)); }
                }, run);
            } else {
                run();
            }
        }
        Some(secs) => {
            let list = std::env::temp_dir().join(format!("wcdriver-{}.list", std::process::id()));
            if let Err(err) = std::fs::write(&list, files.join("\n")) {
                eprintln!("wcdriver: cannot write {}: {err}", list.display());
                std::process::exit(2);
            }
            let exe = std::env::current_exe().expect("the wcdriver executable");
            let mut spawn = |start: usize| {
                let mut command = std::process::Command::new(&exe);
                command.arg("worker").arg(&list).arg("--start").arg(start.to_string()).arg("--wpt-root").arg(&wpt_root);
                if let Some((origin, _)) = &options.wpt_origin { command.arg("--wpt-origin").arg(origin); }
                if let Some(path) = &options.wpt_hosts_file { command.arg("--wpt-hosts-file").arg(path); }
                if options.xml { command.arg("--xml"); }
                if !options.script { command.arg("--no-script"); }
                if options.json { command.arg("--json"); }
                if options.verbose { command.arg("--verbose"); }
                if options.fail_on_error { command.arg("--fail-on-error"); }
                if let Some(dir) = &options.out { command.arg("--out").arg(dir); }
                // The worker answers `where` requests on its stdin when a file hangs.
                command.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn()
            };
            let result = supervise(&files, std::time::Duration::from_secs(secs), options.json, &mut spawn, &mut emit);
            let _ = std::fs::remove_file(&list);
            if let Err(err) = result {
                eprintln!("wcdriver: worker: {err}");
                std::process::exit(2);
            }
        }
    }
    let summary = counts.iter().map(|(k, v)| format!("{v} {k}")).collect::<Vec<_>>().join(", ");
    eprintln!("wcdriver: {passed}/{total} passed ({summary})");
    std::process::exit(if total > 0 && passed == total { 0 } else { 1 });
}
