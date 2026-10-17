# HTML Controls Audit

This audit is part of the CSS gaps work. It is not a claim of complete HTML
forms conformance. Gmail footer behavior also occurs in Chrome; site behavior
must not be mistaken for an engine defect.

Use `html/form_controls.html` as the reusable GUI fixture. Inspect computed
properties and interaction in Webcore and Chrome with the comparison tools in
`debugserver.md`. Repeat at normal and HiDPI scale, in light/dark mode and RTL.
Do not alter a site's source to hide an engine discrepancy.

## Required Coverage

### Clipboard Follow-Up

The browser address bar and page controls share engine-owned Cmd/Ctrl+C, X and V
default actions backed by the operating-system plain-text clipboard. Paste is a
single selection-replacement transaction, not a keyboard/layout cycle per
character. Text inputs and textareas preserve their default values; textarea
newlines are normalized and supported text controls enforce UTF-16 maxlength.
Copy includes selectable page-text intervals and readonly inputs, while password
values are not exposed. Disabled/inert controls and readonly edits are rejected.
Paste/cut dispatch cancelable clipboard and beforeinput events, then one input
event after a successful edit. A failed clipboard write cannot delete a cut
selection; a beforeinput focus change cannot redirect the edit to another field.

Ten clipboard regressions pass. Release GUI verification confirms macOS
clipboard-to-address-bar paste and address-bar-to-system copy, text-input
maxlength enforcement, and a two-line textarea paste with a visible caret on the
second line. Inspector input action timings were 0.3-3.6 ms; these are command
timings, not a general end-to-end frame-rate claim. All 54 caret checks and 113
native-filtered checks pass (five explicit device tests skipped). The owned
window was closed and the pre-test clipboard restored. Windows/Linux native
clipboard verification remains open. This does not close rich clipboard formats, cross-container editable
DOM ranges, IME, context-menu clipboard actions or the remaining picker/control
audit below.

Anonymous inline text wrappers now inherit the real DOM selection context,
including explicit text/none/all descendants and real-owner offsets. Three
regressions failed before this repair; all 54 caret checks pass afterward.

| Surface | Audit requirements | Status |
| --- | --- | --- |
| Text, search, email, URL, telephone, password | Live value, masking, placeholder, selection, clipboard, horizontal scroll, composition, autocomplete, maxlength/minlength, readonly | Existing implementation; full GUI audit pending |
| Textarea | Rows/cols, wrap, resize, multiline selection, caret visibility, scrolling, placeholder | Values/placeholders, caret, hit testing, visual-row navigation, selection, decorations and shadows share width-sensitive shaping. Soft-wrap extents and caret reveal pass at 1x/2x; wrap-off horizontal reveal and content-sizing height limits pass. Advanced wrapping/soft-boundary affinity, selection drag, nested scrolling and latency remain open |
| Select, option, optgroup | Default/live selectedness, label/value, disabled groups, multiple selection, keyboard, typeahead, viewport-fitted scrollable popup | Plain-click replacement, Ctrl/Command toggling, stable Shift ranges, enabled-row arrows/Home/End and inner-scroll reveal covered. Modifier arrows preserve selection; modifier Space toggles the active row. Typeahead, active-row focus presentation, option styles and full scrollbar interaction remain open |
| Contenteditable | Explicit/inherited editing hosts, plaintext-only, multiline/RTL caret, selection, clipboard, IME, scrolling | Empty-line computed metrics and RTL origin covered; full editing, bidi and nested-host GUI audit remain open |
| Datalist | Association, suggestion filtering, keyboard/pointer acceptance, live updates | DOM support exists; suggestion UI gap open |
| Checkbox/radio | Checked/default/indeterminate, exclusive groups, labels, disabled fieldsets, accent-color, keyboard | Existing implementation; full GUI audit pending |
| Number/range | Min/max/step, keyboard, pointer capture, values, RTL, validation, output updates | Existing implementation; full GUI audit pending |
| Date/time/month/week/datetime-local | Value sanitization, picker, min/max/step, keyboard, locale display | Month grid and ISO-week calendar pointer UI verified in release GUI. Time picker provides an uncommitted hour/minute/second/millisecond draft, pointer adjustment, arrows/digits, Enter, Clear and Escape; release GUI verifies draft adjustment and Enter commit without form submission. Temporal label paint, hit test and caret share label bounds, verified for all five types at 1x/1.5x/2x. Datetime time UI, calendar keyboard navigation, segmented editing and locale display remain open |
| Color/file | Picker, cancellation, disabled, accept/multiple, value/events, labels | Color palette exists; native file chooser and accept/multiple/cancellation remain open |
| Buttons, submit/reset/image/hidden | Successful controls, submitter overrides, image coordinates, reset, hidden fields, form association | Activated submitter values and image coordinates covered; disabled/secondary-click navigation blocked. Image controls participate in early streamed resource discovery. Validation and the full submission matrix remain under audit |
| Label/fieldset/legend | Activation, disabled inheritance and first-legend exception, sizing and styling | Shared disabled predicate reused for select keyboard; remaining GUI audit pending |
| Output/progress/meter | Value/default, determinate/indeterminate, low/high/optimum, accessible text, styling | Existing paint paths; full state/style audit pending |
| Details/summary, dialog, popover | Activation, focus, dismissal, top layer, inertness, return value, keyboard | Modal focus/inertness, dialog commands and dialog-form closure implemented; queued events and full lifecycle audit remain open |

## Programmatic Scroll Requests (2026-10-06)

Document element/viewport scroll APIs accept `dom::api::ScrollToOptions` via
their `*_with_options` variants. Request behavior is separate from CSS:
`Auto` consults scroll-behavior, `Smooth` requests interpolation and `Instant`
bypasses it. scrollTo preserves omitted axes; scrollBy treats them as zero
displacement. A new request aborts the old smooth scroll for the same box,
including current-position requests, while preserving other boxes' motion.
All 69 scroll and 115 render tests pass; all examples compile. The options path
does not dirty CSS styles. This does not close pointer/wheel interruption,
scrollend/promise timing, or full CSSOM View/GUI conformance.

Wheel gestures now abort smooth motion only along their routed scroll chain;
contained boundary gestures do not interrupt the viewport, and canceled wheel
events leave motion intact. Scrollbar drags and direct host page scrolling stop
old motion before callbacks. A scroll listener can schedule fresh motion after
interruption. Scrollbar hit results carry the one changed offset directly,
removing two page-wide offset snapshots and an event-dispatch map allocation.
74 scroll and 86 BrowserView tests pass. Release GUI confirms independent nested
overflow scrolling; a sampled scroll used one render/draw at 6.014/9.320 ms with
no cascade/geometry phase. This is fixture-only performance evidence; gesture
phase/touch interruption and scroll completion semantics remain open.

### Queued Scroll Steps and Paint-Only Motion

Scroll producers queue one notification per target for the next browser update,
in first-target order. Element events do not bubble; viewport events target the
Document and bubble to Window. Notifications created inside a handler remain
pending for the next update. Pending and in-flight targets remain arena roots.
Standalone Document users can explicitly call `run_scroll_steps()`; the browser
frame/idle loops handle it automatically, not the example application.

Smooth samples report viewport and element paint changes separately. Inner
scrolling refreshes scroll-dependent display-list commands without relayout;
viewport scrolling uses retained composition. A regression test verifies both
paths actually change presented content without changing layout generation.
BrowserView exposes typed element/viewport scroll options; the permanent
`scroll-request` inspector command exercises those same APIs.

Verification: 176 scroll-filtered tests and all 17 demo tests pass; the release
browser builds. GUI inspection confirms the message container reaches 300px and
repaints, with no geometry/cascade phase. Four measured paints used 159.473ms
total rendering and 258.915ms total drawing: this is not a 60-fps result.
Chrome also reaches 300px, but comparison still reports geometry differences
and a viewport-height mismatch, so pixel parity is not claimed. Scrollend,
completion promises and broader event-phase/gesture semantics remain open.

Smooth samples retain their existing state buffer through completion instead of
allocating replacement and changed-target vectors each frame. Actual subpixel
offset changes now notify/repaint, and completion assigns the exact target even
after a large displacement. Three new regressions check these cases and buffer
pointer/capacity reuse; all 179 scroll-filtered and 115 render tests pass. This removes bounded
scheduler allocation, not the larger raster/presentation bottlenecks above.

## Cross-Control Checks

- Cascade and UA defaults: color/background, borders and all radii, font and
  line height, padding, dimensions, appearance, opacity, accent-color,
  color-scheme, placeholder and selection styles, caret-color, focus outlines.
- Interaction: pointer, keyboard, touch/scroll, label activation, event ordering
  and cancellation, focus traversal, disabled/readonly/inert states.
- Text: caret and selection use the same shaping and coordinate system as the
  displayed value, including scrolling, zoom, device scale and RTL.
- State: content attributes remain defaults; live values and selectedness are
  reflected through the DOM and used by validation, reset and submission.
- Performance: record input-to-present timings with profiling enabled. Paint-only
  changes must not trigger whole-document layout, and popup input must not
  activate or restyle the covered page.

## Verification Log

### Input Cancellation and Repeat Scheduling (2026-10-06)

- Native focus loss and embedded-host `BrowserView::cancel_input()` clear
  pending keyboard activation, pointer/selection/control drags and modifiers,
  including child views. They queue changed geometry rather than synchronously
  cascading and do not synthesize clicks or key releases.
- Pointer cancellation uses the last dispatched target and coordinates, clears
  pressed state before handlers, and is noncancelable. Canceling a range drag
  commits its existing live value once; later motion cannot continue the drag.
  Pointer cancellation preserves an independently held keyboard press.
- Repeated Space keydowns, including native KeyPress delivery, do not dirty
  style or request another layout/repaint for an already-held button. Tests
  span separate paint opportunities, not only a burst in one frame.
- Verification: 85 BrowserView, 35 focus, 279 form, 45 event and six inspector
  command tests pass. All examples compile. The permanent `cancel-input`
  inspector command uses the same host path; see debugserver.md.
- Release GUI verification restores 160px/yellow/dark pressed styling to
  100px/blue/white after cancellation; Chrome agrees on both style states.
  Repeated cancellation is a no-op and a canceled checkbox press cannot toggle
  on a later release. Presented output was inspected; owned windows closed.
  Native focus-loss routing is covered by tests, not an OS-focus GUI claim.
- Still open: full pointer capture/IDs and pen/touch payload, pointer-stream
  suppression/out/leave sequencing, broader flat-tree coverage, and heavy-page
  responsiveness. This is not a claim of complete Pointer Events conformance.

### Unified Active-State Cascade (2026-10-05)

- Pressed state now participates in normal serial/parallel selector matching,
  inheritance, pseudo-elements and layout, instead of a separately cloned style
  substituted during paint. Active container rules are no longer discarded.
  Hover-only incremental cascades retain held presses, and DOM queries inspect
  current focus/hover/active state. Queries without these selectors skip the
  interaction-chain walks. Explicit recascade preserves stable interaction IDs.
- Grouped active/hover selectors continue checking the group when its first
  state does not match. Secondary pointer buttons no longer start or release a
  primary press. Three repeated Space keydowns commit one geometry generation
  at paint, with release restoring normal dimensions and color.
- All 698 CSS, 83 BrowserView, 279 form, 31 focus, 69 container, 25 incremental
  cascade and 115 rendering tests pass, as do five debug-command tests. The
  horizontal scroll alignment expectation now uses actual client width instead
  of assuming overlay scrollbars; Chrome's 120px scrollport gives 83px, whereas
  a reserved gutter changes the scrollport and alignment together.
- Release GUI/Chrome verifies the held Space press and release: 160px/yellow/
  dark text while pressed, then 100px/blue/white text after release. The child
  label inherits the pressed color, and presented output is verified at device
  scale 2. Native and Chrome debug keys share explicit down/up phases, documented
  in debugserver.md. Fixture maximum render/draw were 42.288/59.298ms; this is not
  a universal latency or 60fps claim. Owned GUI processes were closed.
- Basic pointer cancellation is covered by the follow-up above. Still open:
  full pointer-stream/capture behavior, broader flat-tree state coverage,
  state-specific incremental invalidation and heavy-page input latency. The
  full CSS/control audit is not complete.

### Unified Focus Scheduling (2026-10-05)

- Tab, pointer focus and DOM focus/blur share state/event handling. The
  focus/blur/focusin/focusout sequence and related targets dispatch immediately;
  repeated focus does not duplicate events, and a blur listener can redirect
  focus without a stale focus event. Disabled/inert checks remain in place.
- Focus changes mark style dirty without rebuilding the rule index or applying
  a synchronous cascade inside Tab. Pointer hover is preserved, and keyboard
  press cancellation remains shared. Three queued Tabs commit one geometry
  generation at paint with correct author outline, hover and focus dimensions.
  CSSOM reads explicitly flush dirty style; outline/placeholder tests retain
  their original visual expectations at that boundary.
- All 82 BrowserView and 279 form tests pass, plus 64 focus-filtered tests.
  Release GUI/Chrome focuses the same text field with the same author outline
  (rgb(23,106,197), solid, 2px); presented caret/outline verified at device scale
  2. Maximum sampled render/draw were 22.721/32.176ms, not a universal latency
  claim. Owned GUI processes were closed.
- The active-state paint/cascade discrepancy is addressed in the follow-up
  above. Focus-order caching, focus scrolling and heavy-page responsiveness
  remain under audit.

### Same-Document Navigation (2026-10-05)

- Fragment links retain the active DOM, live values, checkedness, decoded
  resources and load generation. The document navigation URL is separate from
  the resource base, so a hash change cannot overwrite the resource base.
  `:target` uses the new document URL; percent-decoded IDs and named anchors are
  recognized. Ready geometry drives scrolling, including a target that arrives
  in a later HTML chunk, without waiting for document completion.
- Same-document history entries retain URL/scroll metadata alongside one
  document, not cloned document snapshots. Leaving the page caches that group;
  returning to any of its entries restores the same live state. History metadata
  contributes to the cache byte budget. Hashchange dispatch is queued for the
  browser loop with old/new URL payloads, and late load completions cannot undo
  the chosen fragment.
- All 81 BrowserView tests, 12 URL tests, 22 document-metadata tests and eight
  event-dispatch tests pass. Thirteen fragment-filtered tests pass, including
  the new streaming-target case. This does not claim complete History API,
  popstate/lifecycle events, text-fragment directives or all scroll alignment
  behavior. Active-style inspection and focus latency still need follow-up.
- Release GUI and paired Chrome retain `persistent` text and checked state
  after the fragment link. Webcore Back retains the same values and node IDs.
  The same profiler epoch has no HTML-fetch or HTML-parse phases before/after
  the repeated hash click; Back's reset profiler also records neither phase.
  Sample hash clicks took 0.14-0.36ms and Back 1.67ms in this fixture, not a
  universal latency guarantee. The presented GUI screenshot shows the retained
  values at device scale 2. All owned GUI processes were closed.

### Shared Keyboard Activation (2026-10-05)

- Focused links activate on Enter. Buttons and submit/reset/image inputs
  activate on Enter or Space release; checkbox/radio Space uses the same local
  default-action helper as pointer clicks. Repeated Space keydown only arms
  the press, and the active style clears on release. Key/click cancellation,
  disabled/inert controls and focus changes suppress activation.
- Browser navigation/submission consumes the accepted target directly rather
  than re-hit-testing a synthetic pointer coordinate. Keyboard image submitters
  send `(0, 0)`, preserving validation, submitter overrides and cancellation.
  Pointer image coordinates still use the content box.
- All 76 BrowserView, 279 form-element and 23 focus tests pass. The new
  focus-away-and-back regression exposed an armed Space press surviving
  `focus()`; focus changes now disarm it. `html/keyboard_activation.html` is the
  reusable GUI fixture. This does not close radio arrow navigation, summary
  keyboard activation, platform modifier differences or the full control audit.
- Release GUI/Chrome verification confirms checkbox Space release and identical
  image-submit navigation with `picture.x=0&picture.y=0`. Enter navigates the
  fixture link and submit button; a presented screenshot shows the yellow held
  button style. All 55 selector, eight event-dispatch and five debug-command
  tests also pass. The debug `key` command now defaults to a complete press and
  supports explicit down/up phases in native/embedded mode, documented in
  `debugserver.md`. `control-state` exposes checked/indeterminate state.
- Follow-ups exposed by this GUI pass remain open: the inspector's active-color
  snapshot reports the base color despite the correctly painted pressed color;
  fragment navigation needs form-state preservation verification. Small-fixture
  timing does not prove heavy-page responsiveness. Owned GUI windows were closed.

### Shared Textarea Wrapping (2026-10-05)

- Control typography records the available text width, alignment and wrapping
  policy. These participate in the existing bounded shaped-buffer cache key.
  Painting, caret/hit testing, visual Up/Down navigation, selection and extents
  reuse that buffer; wrapped text no longer needs an unbounded measurement on
  every native paint/caret pass. Scrollbar gutters use the same width/origin.
- UA CSS supplies `overflow-wrap:break-word` and `wrap="off"`'s `white-space:pre`
  default. Author `overflow-wrap:normal`, `word-break:break-all` and white-space
  overrides remain effective. Wrapped values and unstyled placeholders use the
  control font; text decorations and shadows follow each shaped visual row.
- Scroll extents and content-sized textarea height use those shaped rows rather
  than counting only explicit newlines. Content-sizing keeps min/max-height and
  forced-height constraints. Wrap-off controls reveal the caret horizontally.
- All 72 BrowserView tests, 279 form-element tests, 287 display-list tests, 45
  caret tests and 115 renderer tests pass. Focused tests cover wrapped LTR/RTL
  paint/cache reuse, pointer positions, selection, resize keys and navigation at
  1x/2x. Local wrapped/multiline blurred-shadow pixels match full-surface replay
  at 1x/1.5x/2x. These checks are not full control or CSS Text conformance.
- `html/textarea_wrap.html` is the reusable GUI/Chrome fixture. Still open:
  soft-wrap boundary affinity, advanced CJK/keep-all and whitespace behavior,
  placeholder intrinsic-metric parity, selection drag/autoscroll, IME and the
  wider controls/property/responsiveness audit. Geometry without a font-aware
  renderer still uses the layout engine's existing approximate fallback.
- Release GUI verification paints wrapped values, placeholders and per-row
  decorations/shadows. End reveals the final soft-wrapped row (24px vertical
  scroll in the fixture). The six textarea boxes match Chrome's compared
  geometry; the comparison exposed transparent UA backgrounds, now supplied
  through `Field`/`FieldText` with author overrides retained. Chrome screenshot
  capture returned no data, so pixel parity is not claimed. The viewport heights
  also differ. Sampled click/End commands took 0.20/0.03ms; maximum render/draw
  were 24.525/31.134ms. Those are small-fixture measurements, not a universal
  responsiveness or 60fps guarantee.
- The final rebuilt GUI comparison reports zero compared-property differences
  across all six textarea fixtures. End/Up move to the prior visual row;
  wrap-off End reveals the horizontal caret (385.27px scroll), and the presented
  screenshot shows the RTL caret on the last row. The comparison limitations
  above still apply. All owned GUI processes were closed after verification.

### Accepted Clicks and Pointer Callback Scheduling (2026-10-05)

- Links, submit buttons and image submitters now require an accepted primary
  click before BrowserView navigation/submission. Canceling the click prevents
  navigation and visited-link marking; releasing over a control after pressing
  elsewhere no longer activates it. The cancellation regression reproduced
  unwanted link navigation before the repair.
- Pointer listeners update DOM/control state immediately, but no longer run a
  synchronous layout inside the mouse handler. Click and mouse-move bursts queue
  the dirty state for one paint-boundary commit. Mouse-move listener mutations
  also queue that commit, rather than relying on a later resource/input event.
- Keyboard listeners now run once before Tab focus movement and Enter implicit
  submission. Canceling either key keeps focus/navigation unchanged; both native
  and embedded paths reuse the same dispatch/default-action stages.
- All 65 BrowserView tests, 279 form-element tests and eight event-dispatch tests
  pass. These verify cancellation, submission coordinates, disabled/secondary
  activation and deferred pointer updates; they do not establish universal
  frame-rate responsiveness or complete HTML control conformance.
- Still open: wrapped textarea paint/caret/scroll geometry, keyboard activation
  coverage, datalist suggestions, native file chooser, IME, remaining temporal
  picker UI and the full properties/latency matrix.
- The release GUI fixture shows the typed value/caret and both image submitters;
  disabled image activation does not focus it. Sampled click commands took
  0.49-0.65 ms, typing 0.13 ms and Shift-arrow 0.05 ms. Three scroll-to-paint samples
  peaked at 5.918 ms; maximum render was 17.578 ms and draw 21.481 ms. These are
  narrow fixture measurements, not a general responsiveness guarantee. Chrome
  comparison still finds input overflow and vertical-position differences and
  warns about different viewport heights; control styling parity remains open.
- After the keyboard-ordering repair, the rebuilt GUI also verifies Tab skips
  the disabled default button, Enter on its text field stays on the fixture,
  and external-default Enter reaches `form_controls.html` with the expected
  ordered query entries. Both owned GUI sessions were closed. The final heading
  comparison had different URLs because Chrome had not been submitted; it is
  not used as parity evidence.

### Submitters and Keyboard Scheduling (2026-10-05)

- Disabled submitters (including disabled fieldsets) cannot navigate, and secondary
  clicks do not activate links or submit buttons. Activated image submitters send
  CSS content-box `name.x`/`name.y` coordinates, or `x`/`y` when unnamed, rather
  than their value. Other submit buttons do not contribute to that submission.
- Image inputs use the existing image resource slots: discovery starts before
  document completion, and width/height hints reserve their size before decode.
  Both streaming regressions pass; this is not a complete progressive image audit.
- Text input and textarea key handlers update values immediately but queue layout
  once at the paint boundary. Caret reveal follows that committed layout. The
  regression verifies six key events without a handler layout, then one paint
  commit. All 45 caret tests pass. This does not establish universal 60 fps or
  eliminate all owner-thread layout work.
- Clicked and implicit submission now call the existing form validity API before
  dispatching submit, honoring form `novalidate` and submitter `formnovalidate`.
  Invalid fields are focused and queued for painting. Native validation bubbles,
  multipart/file submission, datalist UI,
  file pickers, IME and the remaining interaction/latency matrix remain open.
- Verification: all 58 BrowserView tests pass, including submission validation,
  no-validation overrides and textarea reveal at the paint boundary. The two
  image-streaming tests also pass after the source-selection correction: image
  inputs use `src`, not `<img>` responsive-source attributes.
- Release GUI verification paints the typed text and caret and both image
  submitters. Disabled image activation leaves the control unfocused and does
  not navigate. Measured inspector handlers took 0.06-1.53 ms; one fixture scroll
  took 27.2 ms through viewport paint. These are not general 60 fps claims.
  The Chrome comparison still reports font/overflow/geometry differences, and
  its viewport-height mismatch prevents exact geometry conclusions. Native file
  choosing and suggestions are visibly unfinished. The owned windows were closed.

### Implicit Submission and Ownership (2026-10-05)

- Enter resolves the first owned submit button in document order, including
  externally associated buttons and image inputs. A disabled first button blocks
  submission rather than falling through to another button. With no button,
  multiple blocking text-like inputs prevent implicit submission.
- The default button receives a cancelable trusted click before validation and
  submission. Its action/method/no-validation overrides and successful value are
  used; keyboard image submission contributes zero x/y coordinates. Form-only
  submission uses the form attributes, not invalid overrides on a text input.
- Associated submission entries now follow document order, rather than putting
  descendants before external controls. An explicit missing/non-form owner no
  longer falls back to an ancestor form. Existing malformed-form orphan handling
  remains separately implemented and needs further parser/ownership auditing.
- All 60 BrowserView regressions pass. This closes the specified Enter/default
  button cases, not multipart encoding, queued submission reentrancy, SubmitEvent
  interface coverage or the overall controls audit.
- All 279 shared form tests pass, including external-entry ordering and invalid
  explicit owners. `html/implicit_submission.html` is the reusable Enter fixture.
  Release GUI testing verifies disabled-default and multiple-field blocking,
  then matches Chrome's external-button destination and query entry order.
- That navigation exposed a loader issue: a file URL's query/fragment was treated
  as part of the filesystem path. Document, stylesheet and image loading now use
  the existing URL library's decoded file-path conversion while retaining the
  complete navigation URL and existing streaming readers. The corrected release
  GUI loads the destination and its heading matches the Chrome comparison;
  this is not whole-page pixel parity. The owned windows were closed.
- All 30 loader tests pass, including document, stylesheet and byte-resource
  file URL handling with retained query/fragment and decoded filenames.

### Click Scheduling and Immediate Caret Placement (2026-10-05)

- Pointer and hover handlers now queue dirty interaction layout for the next
  paint boundary, rather than cascading/layouting inside each event. Selection
  state and callbacks still update immediately. A repeated-click regression
  failed with two layout generations during one click before the fix; it now
  verifies five selections without a handler layout, followed by a frame commit.
  The hover-transition regression verifies the first paint consumes queued
  styles and starts the transition; hover styling is not skipped.
- Shaped native caret placement now runs on mouse-down as well as mouse-up,
  eliminating the initial focus/end-point frame before release. Multiline and
  RTL placement regressions assert the cursor after each phase at 1x/2x.
- Single-line keyboard navigation reveals the shaped caret through the existing
  horizontal content offset. End/Home regressions pass at 1x/2x without page
  scrolling or layout generation changes. Reveal and paint share the named
  native caret-width constant.
- All 22 public control regressions and 50 BrowserView tests pass; the release
  example builds. In the profiled GUI fixture, plain/Shift clicks updated the
  listbox; inspector click commands took 0.31/0.33 ms. Three sampled frames
  (including a scroll) reached 7.179 ms maximum render and 12.044 ms maximum
  browser draw. These fixture measurements do not establish end-to-end latency
  or 60-fps responsiveness on heavy documents.
- Still open: textarea Up/Down and wrapped-line navigation, preferred visual
  column, mixed-bidi editing, time/month/week and datetime time selectors,
  file/datalist UI, and the remaining control/property/responsiveness audit.

### Color Glyph Selection and Release Profile (2026-10-05)

- Selection foreground recoloring now applies to glyph coverage masks, not
  intrinsic color bitmap glyphs. The existing raster cache supplies the content
  kind; unselected glyphs avoid that extra lookup. A deterministic cached-image
  regression failed before the fix and now verifies preserved color pixels and
  recolored mask pixels without depending on an installed emoji font.
- All three shaped-control tests, the native selection pixel matrix and all 20
  public editing regressions pass. The release browser builds, and its presented
  2x GUI frame shows the selected joined emoji in color rather than a white blob.
  Chrome state inspection works; its screenshot command returned missing data,
  so this is not a screenshot parity claim.
- A release selection frame measured 2.752 ms in render and 21.661 ms in browser
  draw, including 16.343 ms platform presentation. A second window with two
  selection changes and one scroll measured 65.159 ms scroll-to-paint, a 59.832 ms
  maximum render and 138.689 ms maximum draw. These are narrow fixture samples,
  not proof of latency across arbitrary pages.
- The scroll sample spent 29.799 ms in opacity pop; conservative layer bounds
  currently expand glyph/control content to the full surface. Bounding that
  safely remains performance work, alongside platform presentation latency,
  wrapped/visual-bidi navigation and the broader controls audit. Owned windows
  were closed after profiling.

### Grapheme and Caret-only Updates (2026-10-05)

- Native input/textarea and contenteditable logical horizontal navigation share
  Unicode grapheme boundaries. Combining accents and joined emoji are no longer
  split by Left/Right; Shift now reaches the contenteditable editor and extends
  selection. The existing editor entry point remains available for callers
  without modifier state.
- Readonly character/Delete/Backspace/Enter handling returns before changing
  selection. Caret-only contenteditable arrows no longer detach/reappend the
  entire document arena, avoiding erroneous layout dirtiness and text cloning.
  A regression first failed on the dirty flag and now verifies unchanged arena
  children and clean layout state alongside actual caret movement.
- All 20 public editing, 44 edit-operation, 31 caret and 267 form tests pass;
  the browser example builds. Rebuilt paired GUI confirms UTF-16 selection
  endpoints 3 then 8 after navigating the accent and joined emoji in Chrome and
  Webcore. Readonly GUI typing leaves the full selection and value unchanged.
- Visual bidi arrows, vertical/wrapped movement, word navigation and deletion
  granularity remain open. The presented 2x screenshot also exposes selected
  color emoji losing their original colors. Inspector key handling takes under
  a millisecond for simple movement, but some requests wait seconds for GUI
  repaint; this does not close input-to-present responsiveness. Owned windows
  were closed after verification.

### Length Constraints Follow-up (2026-10-05)

- Native typing and Enter now enforce maxlength in UTF-16 units, matching DOM
  validation, while caret/selection state retains scalar indices internally.
  A replacement first deletes selected text, matching Chrome, even when the new
  character cannot fit; that deletion now commits to the live value. Input-state
  applicability is shared with validation and maxlength uses the existing HTML
  non-negative-integer parser rather than Rust's strict integer parser.
- Sixteen public editing regressions pass, including emoji insertion/replacement
  in inputs and textareas, integer grammar, ignored number-input maxlength and
  case-insensitive input states. All 267 form unit tests also pass.
- The reusable fixture includes two-unit input and textarea limits. These tests
  do not establish clipboard/IME handling, wrapped-text geometry or full editing
  conformance; those remain open.
- GUI inspection confirms a two-unit emoji is accepted after selecting the
  entire input, and exposes scalar versus UTF-16 selection offsets correctly.
  Chrome key injection showed selection deletion when a replacement emoji does
  not fit. The corrected deletion behavior passes integration tests; the final
  correction has not yet been rechecked in the rebuilt GUI. Both owned windows
  were closed, and browser/edit_demo compile after the correction.

### Keyboard and Retained Scroll Follow-up (2026-10-05)

- Fourteen public editing integration tests pass. Added regressions cover
  multiple-listbox enabled-row navigation, initial reverse-range anchoring,
  modifier navigation followed by Space toggling, and focused native inner-scroll
  repaint with unchanged layout generation. Existing editable-table growth,
  multiline/RTL pointer placement and selection regressions still pass.
- A rebuilt paired GUI confirms Chrome's Shift+Down skips a disabled option.
  On macOS, Command+Down preserves selected options and Command+Space toggles
  the active row. That comparison exposed the modifier-navigation gap now covered
  by the new regression; the post-fix behavior is integration-tested, not yet
  rechecked in the paired GUI. `chrome-key` documents repeatable CDP key gestures.
- Verification also passes 267 form, 31 caret and 48 select-related unit tests;
  the browser and edit_demo examples compile. This is not full controls
  conformance: visual active-row indication, typeahead, wrapped/mixed-bidi editing,
  selection drag, file/temporal/datalist UI and input latency remain open.

### Caret and Table Follow-up (2026-10-05)

- Ten public-library integration regressions pass in `tests/native_control_editing.rs`:
  multiline and RTL pointer placement at 1x/2x, Shift-click anchoring and Enter
  auto-scroll without page scrolling, empty contenteditable Enter line-start
  state, editable table growth after Enter/selection replacement and wider
  unbreakable text, keyboard selection replacement, and RTL contenteditable
  boundary round-tripping. These run
  without the unrelated macOS video capture unit-test code, which currently
  initially failed to compile and was left to its owner. Following the owner's
  repair, the full 31 caret tests, 50 BrowserView tests and 267 form-element tests
  also pass, as do shaped-control-hit and inspector live/UTF-16 state tests; the
  browser and edit_demo examples compile.
- GUI verification at 2x shows second-line clicks inserting on that line and
  Enter revealing the caret through the native textarea scrollbar. The reusable
  `control-state` inspector confirms that a right-edge RTL click places offset
  zero and typing inserts at that offset. The mixed Latin/Arabic value paints
  with a different bidi order than expected: paragraph-direction handling in
  native value paint remains open, despite correct insertion state.
- Additional fixes retain Shift keyboard selection, collapse ordinary arrow
  navigation to the selection boundary, make textarea Home/End line-relative,
  replace selected text on Enter even at maxlength, and synchronize native
  typing with painted caret blink state. The keyboard regression passes after
  the disk clean. A failing RTL regression also exposed reversed glyph-cluster
  boundary generation and a forced LTR line end; both are corrected, and the
  regression now passes. Mixed-bidi paint/GUI parity remains open.
- Native text selections now record their displayed character range and computed
  `::selection` colors. The UA stylesheet supplies Highlight/HighlightText defaults;
  author colors participate in the normal cascade. Shared shaped glyphs supply
  selection rectangles, and selected glyphs are recolored in the existing blit
  pass. Pixel checks cover inputs, explicit multiline text and Arabic at 1x/2x.
  GUI verification exposed stale retained selection commands after Ctrl+A;
  a repeated-render regression now verifies highlight appearance/removal without
  changing the layout generation. Key modifiers and viewport-relative selector
  clicks are supported by native/embedded inspection and covered by integration
  tests. The edit demo now forwards keyboard modifiers instead of discarding them.
  Rebuilt GUI verification confirms UA selection highlighting across two lines,
  clearing the highlight on ordinary ArrowRight with the caret on the second
  line, and Arabic input selection. The owned verification window was closed.
- Initial table layout, wrapped textarea geometry, selection drag, inactive
  selection appearance, selected shadows/decorations and empty-line selection,
  mixed-bidi editing, IME/clipboard, picker/file/datalist UI, full control
  properties and responsiveness remain part of the audit.

### Native Control Follow-up (2026-10-05)

#### Dialog Interaction

- Modal dialogs now block background focus/editing and confine Tab traversal
  through the shared effective-inert predicate. A modal escapes ancestor
  inertness without removing or rewriting any `inert` attributes. Opening moves
  focus to an enabled autofocus/first control, or the dialog; closing restores
  an eligible opener while leaving independently moved focus alone.
- Escape requests closure through the cancelable `cancel` event and respects
  `closedby=none`. Native pickers on the covered page are dismissed on modal open.
- Declarative dialog `commandfor` buttons support `show-modal`, `close` and
  `request-close` with cancelable command events carrying command/source data.
  Pointer activation and Enter/Space keyboard activation use the document path.
  `method=dialog` submissions close their containing dialog instead of navigating,
  and preserve the submitter's value as `returnValue`.
- Pointer targeting, hover, cursor and activation inspect top-layer order before
  the ordinary document. Covered high-z-index links cannot receive dialog clicks.
  The fixture now includes a real modal, cancel invoker and dialog-form accept.
- All 263 form tests pass. Seven tests matching `dialog_` pass, including existing
  modal layout/backdrop tests. Tab tests apply the pending cascade before reading
  rendered visibility, as the browser frame does; this does not prove immediate
  style-dependent focusing semantics before that frame.
- Still open: queued close/toggle events, full focus-event sequencing, dialog
  removal and direct `open` mutation cleanup, outside-click `closedby=any`,
  fullscreen/custom/popover command coverage and DOM exception reporting.
  These changes do not close the full dialog or standard-controls audit.

#### Gauge State and Paint

- Progress/meter now use HTML floating-point parsing rather than Rust's raw
  float parser. Progress ignores `min`, defaults invalid/non-positive `max` to
  one, clamps its value, and distinguishes absent value from invalid value.
- Meter boundaries resolve in the specified dependency order; low/high/optimum
  are clamped, and an optimum outside the middle band correctly reverses which
  region is good. Finite extreme ranges do not overflow the fraction calculation.
- `Document::progress_state`, `progress_position` and `meter_state` expose the
  same normalization used by paint. Live attribute-mutation tests cover updates
  and indeterminate state; this is not yet a complete gauge IDL setter API.
- Native gauge painting honors RTL fill, replay clipping and appearance:none.
  The pixel matrix passes at 1x/2x. All 253 form, 112 render and 47 BrowserView
  tests pass; the release example builds and GUI inspection confirms the fills.
  Chrome comparison reports a box-sizing difference. Its page clamps scroll
  differently, so the reported Y mismatch is not evidence of a specific cause.
- Still open: indeterminate animation, accent/color-scheme and full pseudo-part
  styling, vertical writing-mode presentation and complete reflected properties.

#### Editing, Focus and Selection

- Temporal inputs now share HTML date/month/ISO-week/time/local-datetime grammar
  across markup initialization, reset, DOM value assignment and default/type
  mutations. Invalid values become empty; local datetime uses `T` and the shortest
  time representation. Year validation uses the Gregorian 400-year cycle without
  imposing a machine-integer limit on valid year strings. The calendar's date
  parser reuses this grammar and rejects impossible dates and trailing junk.
- Corrected native label calls that passed control width as font-stretch.
  Date/time labels retain computed stretch, style, spacing and used line-height;
  their clip reserves picker-icon room using the existing bounded clip-mask cache.
  Listbox, image-input fallback and file-label calls no longer use width as stretch.
- This does not implement missing picker UI, segmented temporal editing,
  bad-input state, locale-specific display or a clock.
- Temporal min/max/step constraints now share the same conversion and validation
  helper between DOM validity and CSS selector matching. Dates and weeks use
  epoch milliseconds, months use months since January 1970, and times use
  milliseconds since midnight. Defaults, fractional-second steps, the original
  value attribute as step base, invalid boundaries, and overnight time ranges
  are covered. A step mismatch does not remove `:in-range` when the value is
  within the range. Numeric conversion uses the HTML floating-point domain;
  this does not add arbitrary-precision date arithmetic.
- Six focused temporal tests pass, including epochs, ISO year boundaries,
  24 constraint cases and live DOM/CSS state changes. GUI inspection verifies
  date/time labels and the visible local-datetime time component. The paired
  Chrome comparison still reports UA font, size, overflow and box-sizing
  differences; this is not a claim of full native-control equivalence.
- Follow-up verification after constraint/selector integration: all 258 form,
  696 CSS and 55 selector tests pass. The preceding label-paint verification
  passes all 113 render and 47 BrowserView tests. The browser example passes
  `cargo check --offline --example browser`; the release GUI used for label
  inspection was built before the subsequent constraint/selector integration.

- Textarea rows/cols now use the HTML positive-integer defaults (20 columns,
  two rows). Intrinsic dimensions use font advances, used line-height and
  scrollbar metrics; guessed CSS dimensions no longer override author sizing.
  Content sizing measures the widest shaped line and preserves a trailing newline.
- Native focus, Tab traversal, autofocus, pointer activation and editing use
  effective disabled state, including disabled fieldsets and the first-legend
  exception. Hidden inputs cannot enter the focus sequence; links inside a
  disabled fieldset remain eligible. Regressions cover number/range/listbox
  mutation and a queued key delivered after a control becomes disabled.
- Correction to the earlier audit: plain-click toggling in a multiple listbox
  was not standard desktop-browser behavior. Plain click now replaces the
  selection, Ctrl/Command toggles, and Shift extends from a stable anchor,
  skipping disabled options and disabled optgroups. Keyboard range navigation
  is still open. Narrow tests are not a full controls audit.
- Native listbox rows and explicit textarea lines now provide overflow extents
  to the existing element scrollbar path; painting and hit-testing consume the
  retained scroll offset. Pixel tests at 1x/2x verify track/thumb visibility and
  author `overflow:hidden`, without adding a spurious horizontal gutter bar.
  Wrapped textarea geometry, editing auto-scroll and full scrollbar interaction
  still require work. Time/week/month, file selection, datalist and full
  contenteditable/property coverage remain open.
- Current GUI verification: a trailing Enter shows the native textarea caret on
  the next line; overflowing listbox/textarea scrollbars appear. The check also
  exposed a spurious horizontal gutter scrollbar (corrected in layout) and missing
  editing auto-scroll (still open). Chrome inspector evaluation timed out, so no
  Chrome parity claim is made. Plain/modifier click, Shift ranges, disabled groups,
  scroll retention and fresh-thread caret shaping have targeted regressions.
- Empty contenteditable lines now use computed strut metrics and RTL inline-start
  positioning, including the empty block and trailing-break paths. Full bidi and
  wrapped editing/selection still require verification. Native listbox content no
  longer overlays the CSS background with a hardcoded white fill.
- `option:checked` now reads live selectedness, not reset attributes, including
  sibling queries. DOM queries supply live ancestor nodes to the shared matcher;
  selectedness also participates in style-sharing keys. Changing selection does
  not rewrite default `selected` attributes. These narrow regressions do not
  complete multiple-select keyboard or styling coverage.
- The native browser/view mouse path now forwards Ctrl/Shift/Alt/Command to the
  document; a direct document test had missed this dropped-modifier bug.
  An end-to-end view regression covers Shift ranges, Command toggles, wheel
  scrolling and selecting a later visible row. Row hit-testing separates the
  stationary viewport from scrolled content, including partially visible rows.
- Contenteditable eligibility now inherits enumerated state, supports
  `plaintext-only`, and respects nested `false` boundaries and re-enabled hosts.
  `edit_demo` explicitly opts into its existing document-wide editor; ordinary
  browser pages remain read-only unless marked editable. Caret paint respects
  that explicit opt-in. This is not full plaintext paste/formatting conformance.
- Typing/deleting invalidates the edited container's intrinsic geometry and
  propagates that invalidation through ancestors. A font-aware editable-table
  regression verifies row growth around newly wrapped text. Initial table
  layout, native click-to-caret positioning, RTL native input placement and
  editing auto-scroll still need further verification and fixes.
- Multiple-listbox intrinsic height uses the same row/padding model as paint
  and hit-testing. Author padding no longer consumes the fourth visible row.
  Disabled B remains unselected in the regression. The earlier plain-click
  A/C/D result exposed the incorrect toggle behavior, not a completed audit.
- Native caret painting now includes textarea and reads the painted shaped
  buffer's glyph clusters for bidi positions. Textarea value paint starts at
  the content top instead of being vertically centered. The shared shaped
  buffer retains explicit newline lines rather than a one-line height.
  Pixel regressions check second-line caret/text alignment and Arabic logical
  endpoints at 1x/2x. The later Enter report exposed a cross-thread cache miss
  and an omitted trailing empty line; the shared shaping path now covers those
  in a fresh-thread regression. Full GUI caret verification remains open.
- Verification: 250 form tests, 696 CSS tests, 47 BrowserView tests, 33 tests
  matching caret, and 111 render tests pass; final release example builds.
  The matched-viewport listbox Chrome comparison still reports option styling,
  overflow and width/position differences. Scoped tests do not close those gaps.
- Still open: wrapped/scrolling textarea caret and selection, mixed-bidi editing
  and pointer placement, caret blinking, multiple-selection keyboard/modifier
  behavior, datalist suggestions, time/month/week pickers, datetime time UI,
  native file selection, progress/meter state/appearance and modal-dialog audit.
  The fixture now also contains a modal; its coverage is recorded above.
  Complete property coverage and heavy-page interaction latency remain open.

- Added regressions for select arrows skipping disabled options/optgroups,
  Home/End selecting enabled endpoints, and disabled fieldset/legend behavior.
- The 236 form-element tests pass, including caret-only navigation avoiding
  input callbacks and style invalidation. Pixel checks pass at 1x and 2x for
  live select hover, transparent option text color, and value/placeholder indent.
- The shared popup model now drives painting, hit-testing and wheel scrolling.
  Tests cover upward placement, right-edge fitting, clipped rows at 1x/2x,
  disabled rows, keyboard selection visibility, and blocked covered-page input.
  The 238 form tests pass. A BrowserView regression proves wheel repaint leaves
  page layout generation unchanged. The release GUI shows a scrolling long list
  while the viewport stays fixed; the browser example supplies no popup logic.
- Inspection also found separate widget/HTML editing paths, incomplete textarea
  caret painting, raw-text password caret measurement, and missing value-text
  typography fields in retained paint commands. These remain open, not hidden
  behind the passing tests.
- Closed-select indicator geometry also disagrees with intrinsic sizing:
  intrinsic width reserves one em, while painting uses fixed indicator and
  label insets. The fix now shares font-relative metrics between intrinsic
  sizing and painting, clips the label region, and mirrors indicator placement
  for RTL. The indicator pixel regression passes at 1x/2x. The release GUI
  confirms the selected label no longer overlaps the arrow. All 232 tests
  matching `select` and 47 BrowserView tests pass, including popup close restoring
  retained pixels and popup picks not activating covered links/pointer listeners.
- Input caret measurement now uses password bullets rather than the raw value,
  follows text alignment and CSS-pixel indentation, and preserves author
  `caret-color`/`currentColor` instead of forcing contrasting colors. Two pixel
  regressions pass at 1x/2x. This does not close bidi caret placement, textarea
  selection, horizontal editing scroll, or the complete text-shaping audit.
  The release browser rebuild passes; the GUI at device scale 2 shows the caret
  after the password bullets. All 110 render tests and 238 form tests pass.
- Full control styling, popup behavior, caret/HiDPI correctness and latency are
  still open. Passing scoped tests will not close those items.

### Live Value Typography and Input Work

- Retained text-control value paint now preserves computed font style/stretch,
  letter/word spacing, text transform, shadow and decoration, using the same
  typography resolver as placeholder paint. Authored line-height is no longer
  clamped to a fixed em ratio; normal line-height uses font metrics at replay.
  Text transform does not change the live/submitted value. The typography pixel
  regression passes at 1x/2x. The additional retained data is boxed and counted
  in display-list heap accounting rather than enlarging every command.
- Removed obsolete whole-document form-attribute reconciliation. DOM accessors
  already read live state; the old sweep removed default checked attributes.
  Native typing and clicking now leave content attributes/reset defaults intact.
- Fixed-sized text input edits no longer mark geometry dirty unconditionally.
  Content-sized controls and textarea still invalidate geometry, and changes to
  value-dependent CSS selectors still request cascade updates.
- All 240 form tests, 110 render tests and 47 BrowserView tests pass. The 280
  non-media display-list tests pass. The two media duration-label tests fail
  independently of these control changes and remain with the video agent.
- The final release browser builds. The GUI at device scale 2 preserves the
  styled value while typing. Chrome comparison with matching viewport and scroll
  reports no compared typography differences for that control, but still finds
  UA box-sizing, overflow and size/position differences. Those remain open.
- Still open: select/file-button typography, small-caps and other font variants,
  textarea/bidi shaping and caret/selection, scrolling/IME/clipboard, datalist,
  and heavy-page input-to-present latency. This is not full controls conformance.

### Document Mode and Used Text Height (2026-10-05)

- UA defaults are parsed once into standards and quirks templates. Standards
  text inputs and textarea use content-box; search/button-like controls use
  border-box. Quirks input/textarea defaults use border-box. Author declarations
  still override these defaults.
- Streaming publishes the initial doctype/mode before element mutations, across
  split tokens, and ignores late doctypes. Frame-level tests verify mode selection
  and retained author control styles; serializers count the correct UA template.
- Removed the fixed input UA width/min-height and standards textarea box-sizing
  override. Single-line text input natural height uses font metrics. HTML's
  minimum-normal used line-height rule is shared by layout, value painting and
  caret painting; computed authored line-height is preserved unchanged.
- Verification: 242 form tests, 59 non-media streaming tests, 110 render tests,
  47 BrowserView tests, and the release browser build pass. The media playback
  streaming test fails separately and is left to the video agent.
- GUI typing/caret check passes. Targeted Chrome comparison at matched viewport
  and scroll no longer reports box-sizing/height differences, but still reports
  intrinsic width, vertical position and overflow differences. Actual font-based
  intrinsic sizing and the remaining controls audit are still open.

### Selection and Vertical Navigation (2026-10-05)

#### Page Text Follow-Up

- Selection now resolves CSS UI's `user-select` used values rather than treating
  every ancestor `none` as an unconditional veto. Explicit `text` descendants
  remain selectable, `auto` propagates used `none`/`all`, and nested atomic `all`
  selects its outer atomic owner unless a descendant explicitly opts out.
  Editing hosts and mutable textual controls resolve to `contain`; mutable
  controls reuse the actual-disabled predicate, including disabled fieldsets.
- Selection painting carries used values through one tree traversal instead of
  repeatedly searching ancestors for each text box. Three additional regressions
  cover restored descendants and atomic selection; all 38 caret tests and 29
  native-control integration tests pass. The release GUI visibly selects the
  label inside a `none` fieldset after an inspector-only `text` override. No
  saved website source was changed, and the owned window was closed.
- Still open: anonymous-fragment inline overrides, complete `contain` boundary enforcement,
  full DOM ranges, bidi painting and selection autoscroll. These used-value
  fixes do not make every selection interaction conformant.
- Inline runs now resolve their retained DOM paths for selection checks while
  retaining offsets in the line-owning container. Explicit selectable spans
  inside `none` can start a selection; excluded spans cannot. Highlight ranges
  split around excluded runs and merge adjacent selectable runs. Inline atomic
  `all` maps its full rendered interval to the same line owner. Single-container
  selection gathers text only for that container rather than every text box.
  The reusable fixture includes a page-text selection section for these cases.
  All 41 caret tests pass, including three inline regressions. Full DOM-source
  ranges, wrapped/bidi selection and the complete controls audit remain open.
- Release GUI verification shows separate highlights on `Selectable first` and
  `Selectable last`, with `Excluded middle` unhighlighted. Inspector click commands
  took 1.19 ms and 0.74 ms in this fixture; these are command timings, not general
  input-to-present latency claims. The release build and all 29 native-control
  integrations pass; the broader caret-filtered run passes all 51 checks,
  including control caret pixels and HiDPI alignment. The owned GUI was closed.

- Anonymous inline formatting blocks retain no DOM node ID. Text hits in those
  fragments now resolve to their real owner with rendered-text offsets shared
  with the selection painter. This fixes initially unselectable label text such
  as `UTF-16 length limit`; anonymous boxes are not exposed as fake DOM elements.
- Pointer selection retains separate anchor and focus containers. Painting
  derives local intervals across intervening text boxes in either direction.
  Shift-click extends selection, secondary clicks preserve it, and selection
  release is excluded from browser link activation.
- Cross-container mutation remains gated: rendered byte offsets must not be
  applied to a different DOM-source container. Full DOM Selection/Range API
  integration, cross-container editing, bidi range painting and selection
  autoscroll remain open. The change is not a full selection-conformance claim.
- The anonymous-label pixel regression confirms a visible highlight without a
  selection-only relayout after focus is committed. All 29 control integration
  tests and all 45 caret-related checks pass. The release GUI visibly selects
  `UTF-16 length limit`, with the hit resolving to real label node 24 rather
  than anonymous node 0. The release build passes and the owned GUI was closed.
  Caret-position pixel fixtures now use collapsed `setSelectionRange` endpoints;
  their expected geometry and color checks were not weakened.

- Native text controls retain a mouse-drag anchor through movement and release,
  including readonly values, explicit multiline text and RTL. Pointer selection
  uses the same shaped hit testing as caret placement, rather than character-width
  estimates. Disabled controls remain excluded from that path.
- Textarea Up/Down uses shaped line hit testing and retains the preferred visual
  x coordinate across short lines. Shift extends the existing anchor; readonly
  values cannot be mutated, and keydown cancellation prevents navigation.
- Ordinary readonly text can extend its existing selection with Shift+Left/Right
  without enabling document editing. Full cross-block DOM boundary integration,
  wrapped textarea navigation, ordinary-text vertical selection and complete bidi range painting
  remain open; this is not a completed selection audit.
- Button input UA alignment is baseline, and enabled buttons have UA pressed
  feedback. Active rules resolve alongside base rules; inline normal properties
  carry into the active snapshot without overriding matched important declarations.
- Verification: 28 native-control integration tests and 50 BrowserView tests pass;
  release browser builds. The GUI fixture visibly paints a selected character;
  inspector reports range 0..1. One local run measured click 1.28 ms and Shift+Right
  0.05 ms. These measurements do not close the broader responsiveness audit.

### Input Character-Width Sizing

- Text input intrinsic and normal layout widths share HTML's character-width
  conversion: `(size - 1) * average + maximum`, using primary-face font metrics.
  Missing/invalid `size` uses the HTML default of 20. Parsing uses the shared
  non-negative integer algorithm, and letter-spacing does not affect this size.
- Removed both cascade conversions of input `size` into guessed CSS widths.
  Author widths still override intrinsic sizing. Fontless layout uses the
  existing text-measurement fallback, not a fixed pixel width.
- Face metrics are cached as unscaled ratios by family, weight, style, stretch
  and font database face count. Font publication clears this bounded cache;
  font size/size-adjust changes rescale the metrics without repeated probes.
  Direct face lookup is used where the database has a family mapping, with a
  cached shaper fallback for missing platform generic mappings.
- The 244 form tests pass, including integer parsing, spacing independence,
  font-size scaling and the font-metric formula. The 696 CSS tests, 110 render
  tests and 47 BrowserView tests pass after removal of the cascade shortcuts.
  Remaining sizing work includes textarea rows/cols and other control types;
  this does not close the full controls audit.
- The final release build passes and the GUI fixture was inspected beside Chrome.
  The matched-viewport comparison still reports width, vertical position and
  overflow differences for the styled input; the font-metric sizing fix is not
  a claim of complete Chrome geometry parity. The owned test browser was closed.
