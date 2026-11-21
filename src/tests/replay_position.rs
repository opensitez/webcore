//! Where the script replay is, for a watchdog (`replay --timeout`) and for
//! the error list: the statement being executed is one relaxed atomic store
//! (`note`), so a thread other than the replay's can read it while the
//! replay is stuck. A statement's position is `(script id, char offset)`;
//! `register` gives each page script its id and keeps its text, so the
//! position resolves to a script number, line, column and snippet.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

/// A parser that does not mark statements (event-handler attributes, module
/// files, helper scripts).
pub const NO_SCRIPT: u32 = u32::MAX;

const NO_POSITION: u64 = u64::MAX;
const MAX_SOURCES: usize = 4096;
const SNIPPET_CHARS: usize = 60;

static POSITION: AtomicU64 = AtomicU64::new(NO_POSITION);
static ROUND: AtomicU64 = AtomicU64::new(0);
static NEXT_ID: AtomicU32 = AtomicU32::new(0);
static SOURCES: Mutex<Vec<(u32, usize, Arc<str>)>> = Mutex::new(Vec::new());

pub fn pack(script: u32, offset: usize) -> u64 {
    (u64::from(script) << 32) | offset.min(u32::MAX as usize) as u64
}

/// Records the statement being executed.
#[inline]
pub fn note(position: u64) {
    POSITION.store(position, Relaxed);
}

/// The event-loop turn the replay is in (a timer, an animation frame, an event).
pub fn set_round(round: u64) {
    ROUND.store(round, Relaxed);
}

/// The position and round a new page starts from.
pub fn reset() {
    POSITION.store(NO_POSITION, Relaxed);
    ROUND.store(0, Relaxed);
}

/// The recorded position and round, unresolved.
pub fn raw() -> (u64, u64) {
    (POSITION.load(Relaxed), ROUND.load(Relaxed))
}

/// Puts back a position read with [`raw`] (a nested document's replay
/// returns to the page's statement).
pub fn restore(position: u64) {
    POSITION.store(position, Relaxed);
}

/// The id of a page script (`ordinal` is its number among the page's
/// `<script>` elements); the text stays registered until [`clear_sources`].
pub fn register(ordinal: usize, text: &str) -> (u32, Arc<str>) {
    let text: Arc<str> = text.into();
    let mut sources = SOURCES.lock().unwrap_or_else(|e| e.into_inner());
    if sources.len() >= MAX_SOURCES {
        return (NO_SCRIPT, text);
    }
    let id = NEXT_ID.fetch_add(1, Relaxed);
    sources.push((id, ordinal, text.clone()));
    (id, text)
}

/// Forgets the registered scripts (the runner does so before each file).
pub fn clear_sources() {
    SOURCES.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

fn registered(id: u32) -> Option<(usize, Arc<str>)> {
    let sources = SOURCES.lock().unwrap_or_else(|e| e.into_inner());
    sources.iter().find(|(known, ..)| *known == id).map(|(_, ordinal, text)| (*ordinal, text.clone()))
}

/// A resolved position: line and column count from 1, in characters of the
/// script's own text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Where {
    pub script: usize,
    pub line: usize,
    pub column: usize,
    pub round: u64,
    pub snippet: String,
}

impl Where {
    /// `script 2 line 5:3 round 0: d.offsetWidth;`
    pub fn describe(&self) -> String {
        format!("script {} line {}:{} round {}: {}", self.script, self.line, self.column, self.round, self.snippet)
    }

    /// One tab-separated line (the snippet has no tabs or line breaks).
    pub fn to_wire(&self) -> String {
        format!("{}\t{}\t{}\t{}\t{}", self.script, self.line, self.column, self.round, self.snippet)
    }

    pub fn from_wire(text: &str) -> Option<Where> {
        let mut parts = text.splitn(5, '\t');
        Some(Where { script: parts.next()?.parse().ok()?, line: parts.next()?.parse().ok()?,
            column: parts.next()?.parse().ok()?, round: parts.next()?.parse().ok()?,
            snippet: parts.next().unwrap_or_default().to_string() })
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({ "script": self.script, "line": self.line, "column": self.column,
            "round": self.round, "snippet": self.snippet })
    }
}

/// The line, column and snippet of the statement starting at char `offset`
/// of `text`. The snippet is whitespace-collapsed and ends with the
/// statement (a `;` or a closing `}` outside brackets and strings) or after
/// 60 characters (then `…`).
pub fn locate(text: &str, offset: usize) -> (usize, usize, String) {
    let (mut line, mut column) = (1, 1);
    let mut chars = text.chars().peekable();
    for _ in 0..offset {
        match chars.next() {
            Some('\n') => (line, column) = (line + 1, 1),
            Some(_) => column += 1,
            None => break,
        }
    }
    let (mut snippet, mut depth, mut quote) = (String::new(), 0usize, None);
    let mut count = 0;
    let mut pending_space = false;
    let mut escaped = false;
    while let Some(c) = chars.next() {
        if c.is_whitespace() && quote.is_none() {
            pending_space = !snippet.is_empty();
            continue;
        }
        if count + usize::from(pending_space) >= SNIPPET_CHARS {
            snippet.push('…');
            break;
        }
        if std::mem::take(&mut pending_space) {
            snippet.push(' ');
            count += 1;
        }
        snippet.push(c);
        count += 1;
        if let Some(q) = quote {
            if escaped { escaped = false; } else if c == '\\' { escaped = true; } else if c == q { quote = None; }
            continue;
        }
        match c {
            '"' | '\'' | '`' => quote = Some(c),
            '(' | '[' | '{' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            '}' if depth <= 1 => break,
            '}' => depth -= 1,
            ';' if depth == 0 => break,
            _ => {}
        }
    }
    (line, column, snippet)
}

/// Resolves a recorded position through `source` (script id → number and text).
pub fn resolve_with(position: u64, round: u64, source: impl Fn(u32) -> Option<(usize, Arc<str>)>) -> Option<Where> {
    if position == NO_POSITION { return None; }
    let (id, offset) = ((position >> 32) as u32, (position & 0xffff_ffff) as usize);
    let (script, text) = source(id)?;
    let (line, column, snippet) = locate(&text, offset);
    Some(Where { script, line, column, round, snippet })
}

/// The replay's current position, resolved through the registry; callable
/// from any thread.
pub fn current() -> Option<Where> {
    resolve_with(POSITION.load(Relaxed), ROUND.load(Relaxed), registered)
}

/// The most errors, and the most console entries, kept per file.
const MAX_ENTRIES: usize = 200;

/// An exception no script caught, or an unhandled promise rejection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsError {
    /// The error's type (`TypeError`) when the thrown value names one.
    pub kind: Option<String>,
    pub message: String,
    pub at: Option<Where>,
    /// What ran when it was thrown: `inline script`, `timer`, ...
    pub task: String,
}

impl JsError {
    /// `TypeError: x is undefined`, or the bare message.
    pub fn text(&self) -> String {
        match &self.kind {
            Some(kind) => format!("{kind}: {}", self.message),
            None => self.message.clone(),
        }
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({ "type": self.kind, "message": self.message, "text": self.text(), "task": self.task,
            "where": self.at.as_ref().map(Where::to_json) })
    }
}

/// One `console.log`/`info`/`warn`/`error`/`debug` call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsoleEntry {
    pub level: String,
    pub text: String,
    pub at: Option<Where>,
}

impl ConsoleEntry {
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({ "level": self.level, "text": self.text, "where": self.at.as_ref().map(Where::to_json) })
    }
}

/// The errors and console calls of the pages run on this thread, each list
/// capped at 200 entries (`*_dropped` counts the rest).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PageLog {
    pub errors: Vec<JsError>,
    pub errors_dropped: usize,
    pub console: Vec<ConsoleEntry>,
    pub console_dropped: usize,
}

thread_local! {
    static LOG: std::cell::RefCell<PageLog> = std::cell::RefCell::new(PageLog::default());
}

pub fn log_error(error: JsError) {
    LOG.with(|log| {
        let mut log = log.borrow_mut();
        if log.errors.len() < MAX_ENTRIES { log.errors.push(error); } else { log.errors_dropped += 1; }
    });
}

pub fn log_console(entry: ConsoleEntry) {
    LOG.with(|log| {
        let mut log = log.borrow_mut();
        if log.console.len() < MAX_ENTRIES { log.console.push(entry); } else { log.console_dropped += 1; }
    });
}

/// Takes the log (leaving it empty).
pub fn take_log() -> PageLog {
    LOG.with(|log| std::mem::take(&mut *log.borrow_mut()))
}

/// How many errors and console entries the log holds now.
pub fn log_mark() -> (usize, usize) {
    LOG.with(|log| (log.borrow().errors.len(), log.borrow().console.len()))
}

/// Drops what a page logged since `mark` (a page that could not be
/// replayed reported nothing of its own).
pub fn log_truncate(mark: (usize, usize)) {
    LOG.with(|log| {
        let mut log = log.borrow_mut();
        log.errors.truncate(mark.0);
        log.console.truncate(mark.1);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_resolve_to_line_column_and_a_statement_snippet() {
        let text = "var a = 1;\n  for (var i = 0; ; i++) {\n    d.offsetWidth;\n  }\nlast()";
        let at = |needle: &str| text.find(needle).unwrap();
        assert_eq!(locate(text, 0), (1, 1, "var a = 1;".to_string()));
        assert_eq!(locate(text, at("for")), (2, 3, "for (var i = 0; ; i++) { d.offsetWidth; }".to_string()));
        assert_eq!(locate(text, at("d.offsetWidth")), (3, 5, "d.offsetWidth;".to_string()));
        assert_eq!(locate(text, at("last")), (5, 1, "last()".to_string()));
        let long = format!("x = \"a;b\" + {};", "1 + ".repeat(40));
        let (_, _, snippet) = locate(&long, 0);
        assert!(snippet.starts_with("x = \"a;b\" + 1 + 1") && snippet.ends_with('…'), "{snippet}");
        assert!((60..=61).contains(&snippet.chars().count()), "{snippet}");
    }

    /// Replays `script` as the page's one script; the errors and console
    /// calls it logged.
    fn replayed(script: &str) -> (Result<super::super::ReplayInfo, String>, PageLog) {
        let mut renderer = crate::Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
        let mut doc = renderer.load_html_vp("<p id=o></p>", 200.0, 150.0);
        take_log();
        let info = super::super::replay_scripts(&mut doc, &mut renderer, &[script.to_string()], true);
        (info, take_log())
    }

    #[test]
    fn an_uncaught_error_in_a_timer_is_listed_with_its_statement_and_task() {
        let (info, log) = replayed("setTimeout(function () {\n  var o;\n  o.x;\n}, 0);");
        assert_eq!(info.unwrap().uncaught, 1);
        let [error] = log.errors.as_slice() else { panic!("{log:?}") };
        assert_eq!((error.kind.as_deref(), error.message.as_str()), (Some("TypeError"), "cannot read `x` of undefined"));
        assert_eq!(error.task, "timer");
        let at = error.at.as_ref().unwrap();
        assert_eq!((at.script, at.line, at.column, at.snippet.as_str()), (0, 3, 3, "o.x;"));
        assert!(at.round >= 1, "{at:?}");
    }

    #[test]
    fn an_error_in_the_script_itself_and_a_thrown_string_keep_what_they_have() {
        let (_, log) = replayed("var a = 1;\nb.c;");
        assert_eq!(log.errors[0].text(), "ReferenceError: b is not defined");
        assert_eq!((log.errors[0].task.as_str(), log.errors[0].at.as_ref().map(|at| (at.line, at.column))), ("script", Some((2, 1))));
        let (_, log) = replayed("throw 'plain text';");
        assert_eq!((log.errors[0].kind.clone(), log.errors[0].message.as_str()), (None, "plain text"));
        assert_eq!(log.errors[0].text(), "plain text");
    }

    #[test]
    fn an_unhandled_rejection_is_an_error_where_it_was_rejected() {
        let (info, log) = replayed("var p = 1;\nPromise.reject('nope');");
        assert_eq!(info.unwrap().uncaught, 1);
        let [error] = log.errors.as_slice() else { panic!("{log:?}") };
        assert_eq!((error.kind.clone(), error.message.as_str(), error.task.as_str()), (None, "nope", "unhandled promise rejection"));
        assert_eq!(error.at.as_ref().map(|at| (at.line, at.column, at.snippet.as_str())), Some((2, 1, "Promise.reject('nope');")));
        let (_, log) = replayed("Promise.reject('x').catch(function () {});");
        assert!(log.errors.is_empty(), "{log:?}");
    }

    #[test]
    fn a_replay_limitation_is_not_a_page_error() {
        let (info, log) = replayed("var f = new Intl.NumberFormat('en-US');");
        assert!(info.is_err());
        assert!(log.errors.is_empty(), "{log:?}");
    }

    #[test]
    fn console_calls_are_kept_with_their_level_and_position_up_to_a_cap() {
        let (_, log) = replayed("console.log('a', 1 + 1, null);\nconsole.warn('careful');\nconsole.table([1]);");
        let seen: Vec<(&str, &str, usize)> = log.console.iter().map(|c| (c.level.as_str(), c.text.as_str(), c.at.as_ref().unwrap().line)).collect();
        assert_eq!(seen, vec![("log", "a 2 null", 1), ("warn", "careful", 2)]);
        let (_, log) = replayed("for (var i = 0; i < 250; i++) { console.info('n' + i); }");
        assert_eq!((log.console.len(), log.console_dropped), (200, 50));
        assert_eq!(log.console[199].text, "n199");
    }

    #[test]
    fn positions_round_trip_and_resolve() {
        let (id, _) = register(3, "a;\nb.c();");
        let found = resolve_with(pack(id, 3), 7, registered).unwrap();
        assert_eq!(found, Where { script: 3, line: 2, column: 1, round: 7, snippet: "b.c();".into() });
        assert_eq!(Where::from_wire(&found.to_wire()), Some(found.clone()));
        assert_eq!(found.describe(), "script 3 line 2:1 round 7: b.c();");
        assert!(resolve_with(NO_POSITION, 0, registered).is_none());
        assert!(resolve_with(pack(NO_SCRIPT, 0), 0, registered).is_none());
    }
}
