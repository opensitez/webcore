# `wcdriver` — scripted HTML tests without recompiling

`wcdriver` runs HTML tests through webcore the way the WPT reftest probe does:
it renders a test with its scripts replayed, renders its reference, and
pixel-diffs them; or it runs a testharness.js page and reports its
subtests. Tests are plain files, so adding one needs no rebuild.

Page scripts run in `baby_js::Context`, the JavaScript runtime used by
the standalone `babyjs` executable. Webcore supplies browser bindings and
renders the page. A missing browser binding can produce a script error or
a `SCRIPT-UNSUPPORTED` verdict.

Contents: build · usage · reftests · page errors · testharness · JSON ·
writing tests · **architecture** · **browser bindings** · **extending it** · **working on it in this repo** ·
**status** · planned (scenarios, session mode).

## Build

```sh
cargo build --release -p wcdriver
```

Run this command from the Webcore workspace. The `wcdriver` dependency on
Webcore enables its BabyJS scripting adapter. In the shared multi-agent setup only the
coordinator builds release binaries (see "Working on it in this repo").

## Usage

```sh
wcdriver run <file|dir|list.list>... [--wpt-root <dir>] [--wpt-origin <URL>]
           [--wpt-hosts-file <file>] [--xml] [--no-script]
           [--timeout <secs>] [--fail-on-error] [--out <dir>] [--json] [-v]
```

- A **file** is run as given. A **directory** runs every
  `.html/.htm/.xht/.xhtml/.svg/.xml` file in it (recursively) that links a
  reference or loads testharness.js; references are skipped. A **`.list`**
  file names one test path per line (the probe's `WC_REFTESTS` format).
- `--wpt-root` is the WPT checkout that root-relative URLs resolve against
  (`/resources/testharness.js`, `/fonts/Ahem.ttf`). Default: the nearest
  ancestor of the first test that holds `resources/testharness.js`, else
  a `data/wpt/wpt` checkout under an ancestor of the test or working directory. Ahem and the CSSTest fonts load from it.
- `--xml`: XHTML parsing rules for `.xht/.xhtml/.xml` (the probe's
  `WC_REFTEST_XML`).
- `--no-script`: render without running scripts.
- `--timeout <secs>` (or `REPLAY_TIMEOUT=<secs>`; off by default): a file
  still running after `<secs>` is reported `TIMEOUT` and the run goes on.
  A Rust thread cannot be stopped, so with a timeout the tests run in one
  worker process (the same binary, `wcdriver worker`) that the parent reads
  line by line; after a timeout the parent kills it and starts a new
  worker on the files after the hung one. Startup (the font scan) is paid
  once, and again only after a timeout. A worker that dies mid-file
  (a stack overflow, an abort) reports that file `CRASH`. Output stays
  one ordered stream, each file reported once. A file that hangs in a
  script reports the statement it hung in (see below).
- `--fail-on-error`: a file whose scripts threw an uncaught error or left
  an unhandled promise rejection (it has a `JSERROR` line) is `FAIL` with
  the reason `js error`, even when its pixels match. Without it page errors
  are listed but do not change the verdict.
- `--out <dir>`: for each test that does not pass, write
  `<name>.test.png`, `<name>.ref.png` and `<name>.diff.png` (differing
  pixels red; pale red under the 48-per-channel threshold).
- `--json`: one JSON object per test on stdout.
- `--debug-on-exception`: pause when a page script throws. Use `stack`,
  `frame <number>`, `vars`, and `print <name>` to inspect the stop. Use
  `continue` to resume or `detach` to leave debugging. Run in the foreground
  with scripts enabled and without a worker timeout.
- `-v`: progress lines (`START`, `SCRIPT-UNSUPPORTED`, `CONSOLE`, …) on stderr.

Exit status: `0` when every test passes, `1` otherwise (`TIMEOUT` and
`CRASH` included), `2` on bad usage.
A summary (`wcdriver: 3/5 passed (...)`) goes to stderr.

Example fixtures: `examples/replay_tests/` (a scripted reftest that passes,
one that fails, one that bails, two testharness pages).

## Running served WPT cases

`--wpt-origin` maps paths in the checkout to the given wptserve origin.
The WPT server expands `.sub` bodies and handles queries. The runner uses
served URLs for frames, references and resources. `--wpt-hosts-file`
accepts the output of `wpt make-hosts-file` for local resolution in
wcdriver and its timeout workers.

This HTTP-only WPT config uses two local ports and the checkout's
standard primary and alternate browser hostnames.

```json
{
  "browser_host": "web-platform.test",
  "alternate_hosts": {"alt": "not-web-platform.test"},
  "server_host": "127.0.0.1",
  "bind_address": true,
  "check_subdomains": false,
  "ssl": {"type": "none"},
  "ports": {
    "http": [8976, 8977],
    "http-local": [null],
    "http-public": [null],
    "https-local": [null],
    "https-public": [null],
    "ws": [null]
  }
}
```

Save the config as `wpt-replay.json` and set `WPT` to the checkout's
absolute path. Generate the hosts file and start wptserve in one terminal.

```sh
python3 "$WPT/wpt" make-hosts-file 127.0.0.1 > /tmp/wpt-replay-hosts
python3 "$WPT/wpt" --venv /tmp/wpt-replay-venv \
  serve --config "$PWD/wpt-replay.json" --no-h2
```

In another terminal, point wcdriver at the server.

```sh
wcdriver run "$WPT/css/css-view-transitions/iframe-transition.sub.html" \
  --wpt-root "$WPT" --wpt-origin http://web-platform.test:8976 \
  --wpt-hosts-file /tmp/wpt-replay-hosts --fail-on-error -v
```

## Standalone JavaScript

The `baby-js` crate builds the standalone `babyjs` executable. It accepts
a JavaScript file, `-` for stdin, or an inline script with `-e`, and prints
the last top-level expression when it produces a value.

```sh
cargo run --manifest-path baby-js/Cargo.toml -- -e 'const double = x => x * 2; double(21)'
cargo run --manifest-path baby-js/Cargo.toml -- script.js
cargo run --manifest-path baby-js/Cargo.toml -- main.mjs
cargo run --manifest-path baby-js/Cargo.toml -- --trace script.js
cargo run --manifest-path baby-js/Cargo.toml -- --debug script.js
cargo run --manifest-path baby-js/Cargo.toml -- --coverage --profile script.js
```

Rust callers keep a `baby_js::Context` to evaluate setup code and call
functions repeatedly. Use `Script::parse` and `Context::run` to reuse parsed
source, `call_global` to call by name, or `get_global` and `call` to keep a
function handle. Calls preserve the context's globals and the function's
captured state. The standalone context supports classic scripts with
functions, arrays, objects, and classes. Class execution supports public
and private fields, methods and accessors, private `in` checks, prototype
inheritance, static initialization, `super`, and `new.target`.
The WPT example uses that same context for JavaScript values, built-ins,
modules, and execution. Webcore supplies the DOM and browser tasks.

The standalone `--trace` option prints executed statement locations and short
source snippets to stderr. `--debug` pauses at statements and accepts `step`,
`next`, `finish`, `continue`, `vars`, `print name.property`, and `quit`.
Use `step` to enter a call, `next` to step over it, and `finish` to resume
until the caller's next statement. `vars` lists visible bindings, including
bindings that have yet to initialize. `print items[0].name` follows array
indices and object properties in the paused scope.
Rust embedders can use `Context::set_statement_trace` or `Context::set_debugger`.
`--coverage` reports line hits and unreached marked statements.
`--branch-coverage` reports taken and skipped outcomes for classic loop and
`if` conditions, ternaries, and `&&`, `||`, and `??`. `--profile` reports call
counts, async resumes, and inclusive and self elapsed time. `--profile-graph`
also records caller edges. `--sample N` records the active BabyJS stack
every N marked statement entries. These reports go to stderr.
At a debugger stop, `async` lists the scheduling sites behind the current
job, including Promise registrations, microtasks, and `await`.
`--heap-snapshot` reports nodes and edges in the ordinary object and array
cycle graph, including globals. `--gc-timing` explicitly collects unreachable
cycles and reports elapsed time. Closures and promises can retain nodes as
outside references in this graph.
Enable the `heap-allocation-counts` Cargo feature to use `--heap-allocations`.
It counts object and array containers created during script execution and
job draining, including prototypes initialized on first use.
`HeapSnapshot::retention_path` returns a shortest path from an
outside reference to a node in the snapshot.
The standalone executable drains queued microtasks after script evaluation
with a 10,000-job limit. Embedders run queued Promise and microtask jobs with
`Context::run_jobs(limit)` and can reclaim unreachable ordinary object and
array cycles with `Context::collect_cycles()`.
In standalone async functions, `await` can suspend an expression statement,
a declaration initializer, a plain assignment, a return, or a throw. These
forms work within blocks, branches, loops, and `try`/`catch`/`finally`.
Ordinary `for ... of` and `for ... in` can suspend in their body or when
the iterable or object expression is a direct `await`.
Iterable objects can supply `Symbol.iterator` for loops, spread, and
destructuring. `for await ... of` prefers `Symbol.asyncIterator`, then falls
back to a synchronous iterator. It awaits iterator cleanup on early exit.
Array and object assignments support nested patterns, defaults, and rest.
Iteration heads accept those patterns and member targets. Object literals
support spread, and object declarations support rest bindings.
Labeled `break` and `continue` can cross nested loops and switches.
Standalone contexts have their own object, function, array, Promise, and
primitive prototypes. `Object.getPrototypeOf` and `Reflect.getPrototypeOf`
expose these links. Ordinary objects, arrays, promises, and functions support
prototype changes, including built-in constructors and methods. Async,
generator, and async-generator functions have distinct prototype identities.
Object and class methods resolve `super` through the current prototype of
their home object. Classes can extend Object, Array, Number, Boolean,
String, and Promise.
BigInt literals and arithmetic use exact integers. The standalone runtime
also supports `BigInt.asIntN` and `BigInt.asUintN`. Operations that would
allocate an oversized result stop at the interpreter's size limit.
Symbols have identity, a shared registry within the runtime thread, and
support for symbol-keyed properties and reflection.
Ordinary functions expose an `arguments` object when needed. In sloppy code,
eligible simple parameters and argument indices share their value.
`Function.prototype.bind` captures a receiver and leading arguments. Bound
functions preserve constructor behavior when their target is constructable.
The standalone `Math` object exposes `Math.pow` with JavaScript number coercion.
The Error constructors create branded objects with realm-specific prototypes.
`AggregateError` consumes an iterable and `SuppressedError` stores both errors.
Runtime faults throw instances of the corresponding Error subtype. A script's
explicit `throw` preserves the thrown value.
Synchronous generators resume with `next`, `throw`, and `return`. Direct
`yield` and `yield*` can suspend across loops and exception handlers.
Async generators queue requests in order and delegate through async iterators
or the synchronous iterator fallback.
Direct `eval` runs in the caller's lexical context and inherits its strictness.
Indirect eval runs in the global environment. Evaluated source reports its
statement completion value and can be traced with the debugger.
The `Function`, generator, and async function constructors parse their
parameter and body strings separately and capture the global environment.
`Function.prototype.toString` returns the original generated source for
these dynamic functions. `Reflect.construct` supports an explicit
`newTarget`. A `debugger` statement pauses an attached standalone debugger.
Each context has a global object exposed as `globalThis` and as top-level
`this`. Global `var` and function declarations use object properties.
Top-level lexical declarations remain separate from those properties.
In sloppy scripts, `with` resolves names through an object environment and
honors `Symbol.unscopables`. The standalone runtime disposes `using` and
`await using` resources in reverse order on scope exit, including after
suspension. `DisposableStack` and `AsyncDisposableStack` expose the same
cleanup ordering.
The standalone runtime includes ordered `Map` and `Set` collections, live
collection iterators, `Map.groupBy`, and Set algebra. `Array.from` accepts
iterables and array-like objects.
The job queue resumes execution with the active scopes and pending control
flow intact.

The Test262 probe reports positive-source parser acceptance by suite.
`--parse-negative` checks expected parse errors in the applicable source modes
and lists files BabyJS accepts unexpectedly. `--sloppy` and `--strict` execute
eligible synchronous classic cases with the upstream harness. `--async` and
`--async-strict` execute asynchronous classic cases and check `$DONE` after
draining queued jobs. Add `--runtime-negative` before `--sloppy` or `--strict`
to check the thrown error constructor for synchronous runtime-negative cases.
The probe selects ECMAScript grammar through `compile_ecmascript` and
`Context::eval_ecmascript`. Use `--parse-variants` to check every applicable
sloppy, strict, module, and raw parsing variant in the selected Test262 files.
Run these examples from the Webcore root with the checkout in `data/ecma/test262`.

```sh
cargo run --release --manifest-path baby-js/Cargo.toml --example test262_parse -- data/ecma/test262 language
cargo run --release --manifest-path baby-js/Cargo.toml --example test262_parse -- --parse-negative data/ecma/test262 language
cargo run --release --manifest-path baby-js/Cargo.toml --example test262_parse -- --sloppy data/ecma/test262 language/literals
```

## Reftests

A file with `<link rel=match|mismatch href=...>` is a reftest, judged
exactly like `tests::test_render::probe_wpt_reftests` (both call
`webcore::replay_runner::Runner::run_file`, so they cannot drift):

- 800×600 viewport; print reftests (`-print` names, `print/` folders) are
  paged with the WPT print settings.
- Links are alternatives: the test passes when one holds. A reference
  with references of its own must match one of them (a chain).
- A comparison holds when no pixel differs by more than 48 in a channel,
  or the page's `<meta name=fuzzy>` bounds (per reference when named) cover
  the exact differences.
- Pages wait for fonts and images; scripts run in event-loop order
  (scripts, `DOMContentLoaded`, `load`, timers and animation frames) until
  `reftest-wait` leaves the root, or nothing is queued.
- A replayed page is also laid out from scratch from its serialized DOM;
  a difference prints `INCR-DIFF` (an invalidation bug, whatever the
  reference says).

Text output per reftest, the probe's lines:

```
SCRIPT-UNSUPPORTED <page> <reason>        (a side that ran without its script)
SCRIPT-REPLAYED <path> frames=N uncaught=N
PASS|FAIL|HOLLOW <path> ==|!= <href> diff=N [unsupported=...]
RESULT <verdict> <path> [reason]
```

A file that runs out of time (`--timeout`), with the last phase it entered
(`load`, `settle`, `script replay`, `nested documents`, `paint`, and the
page's file name — a reference's name means the reference hung) and, when it
hung while a script was running (also in a layout or paint a script forced,
such as `offsetWidth` in a loop), the statement it was in:

```
TIMEOUT <path> after 30s in script replay (test.html) at script 0 line 5:3 round 0: d.offsetWidth;
RESULT TIMEOUT <path> after 30s in script replay (test.html)
```

The first line is the probe's watchdog line (`replay_runner::timeout_line`,
shared with `probe_wpt_reftests`) plus the phase and the position. The
position is the statement the interpreter last started (one relaxed atomic
store per statement): the script's number among the page's `<script>`
elements (0 is the first; the testharness page's replaced harness is its
script 0), the line and column **counted in the script's own text** (line 1
is the text right after `<script>`, so a script that starts on the line after
the tag is one line below the file's), the event-loop round (0 while the
scripts and load events run, then one per timer / animation frame / event
turn), and the statement's first ~60 characters. A hang in a statement the
interpreter does not mark (an event-handler attribute, a module imported by
file, an expression-bodied arrow function) reports the last marked one.
The parent asks the stuck worker (`where` on its stdin, answered by a
thread) and waits up to 500 ms before killing it. The WPT probe's
`TIMEOUT <file> after <s>s` line gets the same ` at script …` suffix.

## Page errors and console calls

Real JavaScript errors are separate from replay limitations: a page that
leaves the subset is `SCRIPT-UNSUPPORTED` (never a `JSERROR`); a page that
throws an error no script caught, or rejects a promise nobody handled, gets
one line per error before its `RESULT` line (`uncaught=N` of
`SCRIPT-REPLAYED` is their count):

```
JSERROR <path> TypeError: cannot read `x` of undefined at script 0 line 8:5 (timer)
JSERROR <path> nope at script 0 line 4:3 (unhandled promise rejection)
```

The text is what the page threw: the replay's own errors are strings
(`TypeError: …`) or `{name, message}` objects, which give the type; other
thrown values (`throw "text"`, `throw 3`) keep their text and have no type.
The position is the statement executing at the throw (for a rejection, at
the `reject`), as for a timeout. The task is `script`, `module script`,
`DOMContentLoaded event`, `frame load event`, `load event`, `timer`,
`animation frame`, `event listener` or `unhandled promise rejection`. There
is no call stack (the interpreter's functions carry no names). Errors in a
reference page are listed too; the pages a replay bailed on list nothing.
At most 200 errors per file (`JSERROR <path> N more errors not listed`).

`console.log/info/warn/error/debug` calls are kept (arguments joined with a
space; other `console` methods are ignored), at most 200 per file, and with
`-v` printed on stderr as `CONSOLE <path> <level> <text>` (and `CONSOLE
<path> (N more calls not kept)`).

`HOLLOW` is a match where a side bailed: its unscripted markup matched, so
the match proves nothing. It does not count as a pass.

## testharness.js tests

A page that loads `/resources/testharness.js` and links no reference is a
testharness test. The real harness is far outside the subset, so the runner
swaps it for `src/replay_testharness.js`, a small harness written in the
subset (testharnessreport.js becomes empty). It provides `test`,
`async_test` (`step`, `step_func`, `step_func_done`, `unreached_func`,
`step_timeout`, `add_cleanup`, `done`), `promise_test` (run one after the
other), `setup` (`explicit_done`), `done`, `generate_tests`,
`format_value`, `step_timeout`, and `assert_true/false`, `assert_equals`,
`assert_not_equals`, `assert_approx_equals`, `assert_less_than[_equal]`,
`assert_greater_than[_equal]`, `assert_between_inclusive`,
`assert_in_array`, `assert_array_equals`, `assert_array_approx_equals`,
`assert_unreached`, `assert_throws_js`, `promise_rejects_js` (the error
type is not checked). Completion and result callbacks are accepted but not
called. Timers advance until every test finished.

```
  PASS <subtest>
  FAIL <subtest>: assert_equals: expected "b" but got "a"
  TIMEOUT <subtest>
RESULT PASS|FAIL|ERROR|SCRIPT-UNSUPPORTED <path> [reason]
```

`ERROR`: no subtests, or an exception escaped outside any test.
`SCRIPT-UNSUPPORTED`: the page left the subset (the reason names what).

## JSON (`--json`)

One object per line:

```json
{"path": "/abs/test.html", "kind": "reftest|testharness|none|missing",
 "result": "PASS|FAIL|HOLLOW|ERROR|SCRIPT-UNSUPPORTED|MISSING|NOTEST|PANIC|TIMEOUT|CRASH",
 "diff": 0, "reason": null,
 "references": [{"href": "test-ref.html", "relation": "==", "diff": 0, "pass": true}],
 "subtests": [{"name": "...", "status": "PASS|FAIL|TIMEOUT|NOTRUN", "message": ""}],
 "unsupported": ["<page> <reason>"], "frames": 2, "uncaught": 0, "incr_diff": null,
  "errors": [{"type": "TypeError", "message": "cannot read `x` of undefined",
              "text": "TypeError: cannot read `x` of undefined", "task": "timer",
              "where": {"script": 0, "line": 8, "column": 5, "round": 1, "snippet": "missing.x;"}}],
  "errors_dropped": 0,
  "console": [{"level": "log", "text": "loaded 2",
               "where": {"script": 0, "line": 2, "column": 3, "round": 0, "snippet": "console.log(\"loaded\", 1 + 1);"}}],
  "console_dropped": 0}
```

`type` and `where` are `null` when unknown. A `TIMEOUT`, `CRASH` or
`PANIC` object has `"kind": "unknown"`, empty `references`/`subtests`, and
the reason (`"after 30s in script replay (test.html)"`); a `TIMEOUT` object
also has `"where"`: the hung statement (`{script, line, column, round,
snippet}`) or `null`.

`diff` is the first reported reference's count of pixels over the
threshold (`null` for testharness pages).

## Writing tests

Write tests in **standard WPT style** — `<link rel=match>` reftests with
`reftest-wait`/`takeScreenshot`, or testharness.js with the usual
`<script src="/resources/testharness.js">`. Both browsers and `wcdriver`
can run these fixtures. The adapter binds DOM construction, style edits,
layout reads (`offsetWidth`, `getBoundingClientRect`, `getComputedStyle`),
timers, and animation frames. BabyJS supplies the JavaScript runtime,
including promises, regular expressions, `eval`, and `Intl.Collator`.
The runner reports an unsupported operation when a script bails.

Not supported: the probe-only switches
`WC_REFTEST_SETPROPS`/`WC_REFTEST_FOCUS`/`WC_REFTEST_RAW_LINKS`.

## Architecture

| File | Role |
|---|---|
| `baby-js/` | JavaScript parser, evaluator, values, built-ins, module loader, microtasks, and debugger. |
| `src/replay_context_host.rs` | Runs page scripts in BabyJS and connects native DOM, layout, timers, and rendering. |
| `src/replay_context_bindings.js` | Installs page globals and browser wrappers in each BabyJS context. |
| `src/tests/script_replay.rs` | Discovers script sources and provides the script entry points used by Webcore tests. |
| `src/replay_runner.rs` | Loads and renders pages, compares references, and reports results. The WPT probe and `wcdriver` share `Runner::run_file`. |
| `src/replay_testharness.js` | Testharness shim that records subtests in the DOM. |
| `crates/wcdriver/src/main.rs` | Command-line options and worker supervision. |

Each test page, reference, and scripted frame gets its own BabyJS context.
Classic scripts run before deferred module scripts. The host drains BabyJS's
microtasks between tasks, dispatches page load callbacks, and advances
timers and animation-frame callbacks. All script entry points use the
shared runtime.

## Browser bindings

The adapter exposes native Webcore DOM lookup and mutation, attributes,
inline and computed styles, stylesheet and rule declarations, geometry,
focus, hit testing, scrolling, media queries, custom property registration,
and Range and Selection. It also binds selected canvas 2D operations,
media playback, SVG image load events, and CSS animation and transition
events. `Element.animate()` samples keyframes through Webcore and exposes
the resulting `Animation.finished` promise. `CSS.paintWorklet.addModule()`
loads local modules or text Blob URLs into a separate BabyJS context that
paints through the native canvas API. Browser bindings call Webcore through
the scoped host. BabyJS provides eval, template literals, imports, and
top-level await.

`Date` and `performance` use the virtual task clock. `Math.random()` uses a fixed
seed for repeatable tests. Native scroll steps deliver `scroll` and `scrollend`
events before animation frame callbacks. A top-level page and its locally
loaded scripted iframes share the task clock. The adapter updates each
child viewport after parent layout. It delivers `postMessage()` payloads
containing primitives, plain objects, and arrays as `MessageEvent` tasks. Frame
windows keep stable `parent`, `top`, and `iframe.contentWindow` references.
Assignments to `iframe.src` and `iframe.srcdoc` use the Runner's frame loader
and dispatch the iframe element's `load` event. The replacement document
joins the shared scheduler with a fresh BabyJS realm. The parent's cached
`contentWindow` can message that document, and callbacks queued in the
previous document are discarded. The child uses the frame element's color
scheme for media queries and rendering. The shared scheduler runs
nested animation frames and drains BabyJS Promise jobs. WPT pointer action
sequences use Webcore's native pointer input.

For print CSSOM, `CSSStyleSheet.rules` aliases the live `cssRules` collection.
Page rules expose native declarations through `CSSPageRule.style` and support
insertion and deletion of margin rules. Document View Transitions, including
iframe documents, expose the native lifecycle through `ready`,
`updateCallbackDone`, `finished`, `skipTransition()`, and `types`.
`document.documentElement.startViewTransition()` uses the document lifecycle.
Native activation and completion for scoped non-root elements are still open.

Remaining binding work includes cross-document DOM access, transferable
messages, advanced Web Animations controls, and additional canvas, worklet,
and WebDriver operations. See [OG-replay](../../data/wcdoc/opengaps.md#og-replay-reftests-the-script-replay-still-cannot-run)
for the original fixture results.

The DOM bindings expose the Node and Element hierarchy, native node identity
and tree comparisons, and Shadow DOM attachment, lookup, and mutation.
A shadow host can expose an open root while a closed root stays accessible
through the handle returned when it was attached. The original attachment
WPT passes all six assertions.

### Checking browser interface coverage

The Web IDL audit uses the WPT checkout's `interfaces/*.idl` and bundled
WebIDL2 parser. It generates HTML pages that inspect real `wcdriver` realms.
Run it from the Webcore directory with the path to the checkout in `WPT_ROOT`.

```sh
audit_dir=$(mktemp -d)
node crates/wcdriver/tools/webidl/audit.mjs generate "$WPT_ROOT" "$audit_dir"
wcdriver run "$audit_dir/files.list" --wpt-root "$WPT_ROOT" --json > "$audit_dir/worker.jsonl"
node crates/wcdriver/tools/webidl/audit.mjs summarize "$audit_dir" "$audit_dir/worker.jsonl"
```

The probe pages report their observations in testharness assertion messages,
so the audit run exits with status 1. The summarizer checks for missing or
duplicate observations and writes `coverage.tsv`. It distinguishes global
bindings, prototype members, members visible only on live instances, and
checks requiring a secure or isolated context. A member's presence measures
exposure. Use the corresponding WPT behavior tests to verify its semantics.

## Extending it

1. Find the first script error or unsupported operation in the test.
2. Implement ECMAScript behavior in `baby-js`. Bind browser operations to
   Webcore's native APIs through `src/replay_context_host.rs` and its bindings.
3. Run the relevant Webcore regression tests and WPT tests. The command-line
   runner and the WPT probe exercise the same script backend.

## Working on it in this repo

- Rules for agents: `data/wcdoc/agent-tools/agent_rules.txt` (no git, no
  cargo for agents, shared check/build loops, shared files need a hunk
  notice, one test process per lane, cleanup of own processes).
- **Shared release binary:** only the coordinator builds
  `target/release/wcdriver` and
  `target/release/browser`. Each successful build records its start time
  in `target/RELEASE_REPLAY_START` / `target/RELEASE_BROWSER_START`; if
  your last edit predates it, the binary has your change.
- **Speed:** the release binary runs ~15× faster than the debug probe
  (200 WPT files: 13 s vs 3 min 19 s), so use it for big lists; use the
  debug probe (`$(cat target/BUILDLOOP_BIN)`) for edits newer than the
  last release build.
- The shared check loop covers `--lib --tests` only: the `replay` feature
  and `crates/wcdriver/src/main.rs` are first compiled by the release build, so a
  cfg mistake there shows up only then.
- History and decisions: `data/wcdoc/agent-tools/RESUME.md` (lanes
  replay r7, replay r8, replay input r1, replaybin r1/r2), scratch
  folders `data/wcdoc/agent-tools/replay*`.

## Historical results before the shared-runtime cutover (2026-11-25)

- All 4,287 script-bearing reftests under `css/`, `svg/`,
  `web-animations/`: **3,747 PASS, 18 HOLLOW, 0 lost** against the
  2026-11-21 census (3,669 PASS). Distinct bail reasons: 146 → 104.
- The 160 tests that bailed on 2026-11-21: PASS 24 → 45, still bailing
  131 → 93.
- `wcdriver` binary and probe agree exactly (200-file sample: 188 PASS,
  identical sets, with and without `--timeout`).

## Planned (r2): site scenarios with baselines

For regression tests of real sites (the offline snapshots in
`data/wcdoc/agent-tools/sites/`), whose own JS is beyond the subset:

```sh
wcdriver scenario <scenario.js>... [--update-baseline] [--json] [--out <dir>]
```

A scenario is a script in the subset that drives a snapshot with the
page's own scripts **off**, through host helpers, and names checkpoints:

```js
load("sites/csstricks/index.html", { width: 1280, height: 900 });
waitFrames(2);
screenshot("top");                       // compared with the baseline PNG
click("nav a.menu"); hover("#search"); scroll(0, 1200); resize(800, 900);
setStyle("body", "zoom", "1.1");
geometry("header-boxes", "header, nav, main > *");  // rects as JSON
screenshot("after-scroll", { fuzzy: [8, 400] });
```

Checkpoints are compared with stored **baselines**, not a reference page:

```
<scenario dir>/baselines/<scenario name>/<checkpoint>.png
<scenario dir>/baselines/<scenario name>/<checkpoint>.json   (geometry)
```

- Pixels: `replay_runner::compare_pixmaps` + the fuzzy rule of
  `comparison_holds` (per-checkpoint `fuzzy: [maxDiff, totalPixels]`,
  default exact-within-48), `diff_pixmap` for `--out`.
- Geometry: rects compared with a px tolerance (default 0.5).
- A missing baseline is `NEW` (a failure unless `--update-baseline`, which
  writes it); `--update-baseline` rewrites only the checkpoints named.
- JSON: one object per scenario, `checkpoints: [{name, kind, result, diff,
  baseline}]`, the same `result`/`reason` vocabulary as above.

The library pieces exist in r1 (loading/settling/painting in
`Runner::render`, comparison helpers, the JSON shape); r2 adds the
`load_page` split described below, the host helpers in the replay, and
the baseline store.

## Planned: session mode

For agentic/MCP control, a `wcdriver session` command would read JSON lines
on stdin (`{"cmd":"load","path":...}`, `{"cmd":"run","script":...}`,
`{"cmd":"query","selector":...}`, `{"cmd":"screenshot","out":...}`) and
answer one JSON line each, keeping one `Runner` and one live page. The
seam is in `src/replay_runner.rs` (module docs): page loading is the first
half of `Runner::render`, scripts go through
`script_replay::replay_scripts`, and paint is `Renderer::render`.
