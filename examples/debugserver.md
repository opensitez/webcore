# Phoenix Browser — Debug & Inspector Guide

## Quick Start

### Inline Multicolumn Fragmentation

`examples/html/multicol_inline.html` exercises measured BR lines, nested inline
fragments and atoms, RTL column progression, constrained overflow, mixed font
metrics, positioned markers and empty/trailing breaks. Open it in a visible
paired browser with `--cached --chrome`, then compare the same viewport:

```sh
python3 examples/debugclient.py compare 9890 --selector '#basic,#nested,#rtl,#overflow,#metrics,#positioned,#breaks' --sync-viewport --include-snapshots --out /tmp/inline-columns.json
```

Replace 9890 with the window's debug port. Check presented screenshots as well:
computed rectangles alone do not establish rule paint, clipping or text parity.
Repeat at narrow width and test text clicks in the second and overflow columns.
Logical line order remains unchanged even when physical columns run RTL.

`examples/html/multicol_inline_languages.html` retains the no-JavaScript
Wikipedia language-list structure: inline-block items inside a centered
`column-width` container. At a viewport wider than its 1040px owner, inspect
`#langs` and its items. Distinct item X positions are not a column count, because
centered inline items of different widths have different starting positions.
After changing fixture with `navigate`, send `chrome-sync` before comparing.

2026-10-20 status: 26 planner/inline integration tests, 50 hit-test tests,
755 CSS tests, 357 display-list tests and 222 advanced-layout tests pass,
including the language-list integration regression. Release Browser/Demo builds
pass. Visible comparisons at 1000px/360px match all seven multicol owner boxes;
presented screenshots confirm line/rule/marker placement. BR font-box rectangles
and native scrollbar policy differ. The language owner matches at 1366px/360px,
but fallback-script widths cause descendant differences and narrow wrapping.
This is not a completed Chrome-parity claim. Reports are documented in cssgaps.md.

### Line Breaking, RTL Tabs And Atomic Overflow

Open `examples/html/text_break_grammar.html` in a visible paired window. Compare
`.sample`, then explicitly read `hyphens,word-break,overflow-wrap,word-wrap`
with `css`; the legacy word-wrap alias must return the overflow-wrap value.
All samples should have matching line geometry; the feature-query sample is
green. Invalid later declarations must not remove the earlier valid keywords.
The initial/noninitial query samples beneath them should also be green in
Webcore. Their boolean conditions test all three retained keyword properties
and the word-wrap alias. The comparison Chrome currently leaves both samples
red: verify these against css-conditional-5 initial-value semantics and native
computed readback, not against Chrome's unsupported ordinary-property queries.
The streaming regression changes the named container's keywords after an
initial frame, verifies reset-to-initial query results, then restores them.

The eight `rtl-*` rows in `examples/html/tab_stops.html` expose before/after spans
for numeric, length and zero intervals, Latin neighbors, mixed scripts and
normal/nowrap collapsed-tab controls.
Use `lines` on the row, not only its spans: `char_x` is indexed by UTF-8 byte
offset relative to `text_start`, and `visual` identifies embedding levels and
run bounds. Shared bidi boundaries can have two affinities; merged same-level
runs need not correspond one-to-one with spans. Compare presented glyphs and
before/after rectangles as well as the resolved caret span across each tab.

The 2026-10-21 final visible run matches all 43 inspected elements at 1000px
and 360px. The font-backed paint matrix also checks glyph origins and measured
extents, because the earlier matching CSSOM boxes hid escaped Hebrew glyphs.
Preserved TABs must not appear as shaped Text paint commands: the painter skips
them and uses retained visual-run/caret advances for the neighboring glyphs.
Presented captures confirm the corrected glyph containment; this is not full
pixel parity or vertical/bidi conformance.

For marker baselines, inspect `#strut-mixed,#strut-nested,#strut-atom` in
`text_overflow_clusters.html`. The line's `ascent`/`descent` include the tall
inline items; `strut` holds the block's own used `ascent` and `height`. The
marker's document-space origin uses `line.y + line.ascent - strut.ascent` and
`strut.height`, not the line's aggregate height. Recorded commands subtract the
active scroll offset. `strut:null` denotes an unmeasured seed;
zero-height metrics are still present. Native and embedded debug paths expose
the same retained strut data. The streaming regression changes the root font
while a tall inline keeps line height/ascent unchanged, checking warm/cold paint.
The verified 2026-10-21 run matches all six strut-case elements and all 19
single-value elements at wide/narrow widths. Captures used matching 868px
content heights and a 147px scroll offset; the native presented capture also
includes browser chrome above the page. See cssgaps.md for reports and remaining
conformance work.

The four `atom-*` rows in `examples/html/text_overflow_clusters.html` exercise
fitting, boundary-crossing, first-item and atom-only content. Two-edge/custom
text-overflow is not supported by every comparison browser: inspect `@supports`
and computed values before treating a Chrome difference as a native failure.
Use `paint-dump` plus presented screenshots to verify that hidden atoms emit no
fill, the first atom is clipped and marker-only lines retain their marker.
The six `single-*` atomic/character rows use ordinary ellipsis. Compare
`#single,.single-atomic`: all 13 elements match at 1000px and 360px in the
2026-10-21 visible run. Presented screenshots are still necessary: an earlier
matching-box run exposed incorrect first-atom clipping. Keep the first item's
advance and place the marker after it, clipping the marker itself if needed.
The narrow first-character row checks the same rule. A styled trailing run
must not change the block-styled marker's font/color. Paint commands may carry
text and marker separately; do not require concatenation to prove truncation.
The current scoped tests do not establish full bidi/vertical, relative-position,
multicol or transformed-effect clipping conformance. See cssgaps.md for reports,
captures and the remaining baseline/metric limitations.

### Bidi Overflow Visibility

`examples/html/text_overflow_bidi.html` covers the CSS Overflow bidi examples,
mixed runs, Arabic joining, styled graphemes, very narrow first items and
physical marker edges. Open a visible cached GUI/Chrome pair and compare
`.case` with `--sync-viewport`. Inspect presented pixels as well as rectangles:
overflow affects paint, not layout or pointer dispatch.

`paint-dump` exposes `text_visibility` on `push-glyph-paint` in both native and
embedded inspection. `null` leaves the enclosing visibility policy unchanged;
an empty array hides every glyph. Entries contain UTF-8 `start`/`end` offsets
relative to the original Text command and `allow_partial_cluster`. The latter
permits the first-item clipping exception to retain its complete shaped glyph
under the container clip. A normal range only admits fully contained shaped
clusters. Commands retain their original text and origin so Arabic joining and
ligatures do not change when the visible range changes. Merely finding a
character in a Text command does not prove that it is painted.

Read `lines` for `visual` runs and byte-indexed `char_x`, then read both ordinary
and `retained:true` paint dumps. For an inner-scroll check, send
`{"cmd":"scroll-request","selector":"#plain-left","left":13,"behavior":"instant"}`
and mirror that offset in Chrome with `chrome-eval`. The fixture has no script
that initializes scrolling. Compare the start, an intermediate offset, the end
and the return to the start; a matching fresh dump alone cannot prove retained
pixels updated. Chrome may reject two-value text-overflow: check computed
support before treating those rows as parity tests. Relative-positioned,
vertical and multicol overflow remain separate implementation gaps.

2026-10-21 verification: all 28 inspected elements match at 1000px/360px; the
four inspected elements in the scrolled section and all 19 baseline-fixture
elements also match. Presented captures show a single-value scrolling paint
difference: Webcore keeps the permitted stable container-edge marker, while
Chrome retains fewer trailing digits. Native end-of-scroll removes that marker.
This is not full pixel parity. The source-visibility replay tests cover real
Arabic joining, cache reuse, empty/nested masks, DPR 1/2, transforms, effects,
decorations and replacement-text byte mapping. The BrowserView regression
checks changed masks, no relayout and restored pixels after scrolling back.

### Independent Whitespace Modes

`examples/html/text_wrap_balance_floats.html` is the float-aware balancing
regression fixture. Inspect `lines` on `#left-auto,#left-balance` and the right
float/RTL pairs, then compare `.sample` with a synchronized Chrome viewport.
The initial 2026-10-21 native run incorrectly had three balanced lines versus
two auto lines. The retained planner now keeps two with 9/19 text bytes for
left/right/RTL floats. Compare
`#left-auto,#left-balance,#right-auto,#right-balance,#rtl-auto,#rtl-balance`:
all 12 target elements match Chrome's computed properties/rectangles at 1000px
and 360px. Inspect presented pixels too; this is not a general paint-parity test.
The forced-break groups at the bottom separately track fixed
grouping behavior: `lines` on `#groups` now reports 6/9/13 text bytes instead of
13/2/13. `#atomic-groups` has eight 60px atoms before BR and six after it, with
expected used widths 240/240 then 180/180px. Current Chrome leaves the second
group at 300/60px. Use independently balanced groups as the regression oracle:
Text 4 requires separate groups but leaves the exact algorithm UA-defined.
The former propagated 60px Y difference from the three float pairs is gone. The demo
launcher includes this fixture under Layout.

Line trials use source-indexed immutable items, prepared float shapes and private,
width-keyed atomic geometry. Accepted decisions publish once through the normal
line path. The controller tests also cover clamp-first prefixes, physical versus
trial widths, failed speculation retaining earlier work, live-width restoration,
component constraints/baselines and retiring rejected geometry. Shadow/projected
subtrees and deep private trees remain outside speculative admission and use
ordinary owner preparation with the same line step. Taller-than-strut band
fixed-point behavior and safe retained whole/tail decision reuse remain audited
gaps; do not enable the old direct-return reuse guards as a shortcut.

`examples/html/whitespace_modes.html` compares the ten supported combinations
of `white-space-collapse` and `text-wrap-mode` against shorthand references.
Open it in a visible cached GUI/Chrome pair and compare `.sample` with
`--sync-viewport`. At narrow widths the comparison table has its own horizontal
overflow; the document itself should not gain that table's scroll range.

Read `white-space,white-space-collapse,text-wrap,text-wrap-mode,text-wrap-style`
through `css` on each sample. `white-space:pre;text-wrap:balance` retains
preserved spaces/breaks but enables wrapping; reversing those declarations
sets nowrap while retaining balance style. `text-wrap:nowrap` resets wrap style
to auto, without changing collapse. `white-space:initial` does not reset the
independent wrap style. Nonlegacy pairs serialize as `preserve-breaks nowrap`
and `break-spaces nowrap`, not as a lossy legacy keyword.

Use `lines` on `#nested-nowrap` and inspect the presented text: hyphens inside
the nonwrapping span must not create soft line breaks in its wrapping parent.
The tokenizer regression additionally covers soft hyphens, CJK boundaries,
tabs, forced breaks and emergency-wrap suppression. The streamed tests change
parent/child axes and keep their distinct local inheritance ownership.
Typed state participates in retained geometry keys and layout invalidation;
new CSS must not leave the prior wrapping policy cached. Trim, discard,
and avoid-short-last-line remain unsupported and must not be
advertised by feature queries. Broader balance/pretty/stable line-choice
conformance is separate from this state-model verification.

`preserve-spaces` retains sequences but converts tabs, LF and CR to ordinary
spaces. Compare its wrap/nowrap samples against the adjacent literal-space
references, not Chrome's unsupported-keyword fallback. Check support explicitly
with `CSS.supports('white-space-collapse','preserve-spaces')` through
`chrome-eval`; Chrome in the 2026-10-21 run reports false. `preserves_tabs()` is
separate from space preservation. The `cr-*` rows compare character-reference
CR against literal spaces, including pre and pre-line.

Use `setstyle` to change `#preserve-spaces-wrap` to normal and back, inspect
`lines`, then wait for matching `page_reuse` publication stamps before presented
captures. In the 2026-10-21 run the restored page pixels exactly matched the
initial page crop (excluding the animated browser chrome). This checks live
invalidation and restoration, not only cold-layout geometry.

`examples/html/text_overflow_bidi.html` includes `first-space-*`, `first-tab-*`
and `first-nbsp-*` narrow rows. Inspect both retained `lines` coordinates and
glyph visibility in `paint-dump`: preserved whitespace owns the first-item
clipping exception; collapsed source whitespace does not. Rectangle comparison
alone cannot establish correct glyph origins or marker placement.

2026-10-21 verification: debug and release comparisons match all 25 inspected
elements at 1000px/360px, with all five property values matching on 23 samples.
Check `page_reuse` current/published stamps after resizing before capturing
presented pixels. An early debug capture showed stale-looking unwrapped ink;
subsequent settled cold-navigation/resize cycles and release captures were
correct, without reproducing a persistent cache failure. Do not treat a fresh
offscreen screenshot or matching rectangles alone as proof of presented paint.
Release reports and captures are listed in cssgaps.md. Test pairs were closed.

### Page Context Menus

The standalone browser opens a page context menu on right-button release, only
after the bubbling, cancelable `contextmenu` event has run. Choose **Inspect**
to select that element and open developer tools. Right-click alone must not
enable inspection. The inspector's top-right close button restores the page
viewport; F12 and Escape remain available.

`BrowserOptions::default_context_menu` controls only that default menu (true
for a standalone browser). Set it to false for application-owned right-click
handling. Vybe's Webcore GUI launcher does this by default. `mousedown`,
`mouseup`, and the bubbling `contextmenu` event still reach registered app
listeners, including button 2 and pointer coordinates; disabling the menu does
not cancel those events or open the inspector. This policy is independent of
whether browser chrome is visible. With the default menu enabled, a page can
still suppress it for a particular event using `prevent_default()`.

Embedded `BrowserView` does not open menus or developer tools. An embedder can
handle `contextmenu` using ordinary DOM listeners and `prevent_default()`, or
consume `take_context_menu_request()` immediately after button delivery to show
its own default menu. The request contains the target and view-local logical
coordinates. Canceled events produce no default request. Embedded-frame
requests bubble up to the embedding view using the containing frame as the
host inspection target. Requests are consumed once and cleared by subsequent
button input or navigation.

Verification fixtures: `contextmenu_bubbles_and_prevent_default_suppresses_host_menu`,
`right_mouse_button_dispatches_contextmenu_with_button_two`, and
`context_menu_has_explicit_inspect_action_and_stays_in_viewport`.

For a visible browser check, `{"cmd":"click","x":100,"y":100,"button":2}`
uses page coordinates and dispatches the same page events/default-menu decision.
Use `browser-ui` to choose the menu's Inspect command or click the inspector
close button in window coordinates. Presented screenshots verify the popup
and close control; this debug path does not simulate OS mouse delivery.

2026-10-19 verification: the four context-menu/default-action tests and eleven
existing mouse-routing tests pass. The release-browser probe confirms menu first,
explicit Inspect, visible close control and restored content after close. An
immediate post-close capture can still show an intermediate blank resize frame;
the settled capture is correct. Resize continuity remains separate performance
work, not a reason to bypass event cancellation or open inspection on right-click.

### Image Selection, Availability And Alternative Paint

Use the visible cached pair on `http://localhost/websites/smashing.html`.
Inspect `image-states` before diagnosing a codec: the selected URL, current and
pending request states, decoded dimensions, fallback flag and load errors
distinguish a rejected source type from a missing file or stale paint.
Compare `.bio-image-image,.promo-box__image` with synchronized viewports and
capture both presented and fresh screenshots. A successful 200px AVIF decode
with a gray alternative overlay is a generated-box paint bug, not a decode
failure. The saved copy's selected logo and cat SVG URLs return HTTP 404 in
both engines; do not silently substitute other resources to hide that failure.

For terminal nonempty image alternatives, inspect the host and its generated
`::before`/`::after` boxes separately. In-flow pseudo content can affect wrapped
alternative-text height; absolutely positioned pseudo content cannot. Check
pending-to-failed-to-ready transitions and resize, not just a settled frame.
For family comparisons, inspect the retained family stack too: quote and
vendor-alias serialization differences alone do not demonstrate different
glyph metrics. Picture, preload and CSS `image-set()` type eligibility use
the same supported MIME-essence check.

Inspect `.bio-image-wrapper` as well as the image when diagnosing the red
portrait frame. The wrapper is 192px border-box with an 8px red border; the
inner image is 176px. If the wrapper's computed border is zero, inspect its
matched shorthand before blaming clipping: adjacent substituted dimension/hash
tokens need no whitespace. `border_component_tokens_` covers serial/compiled,
feature-query, CSSOM and streamed-variable parity. Compare transformed paint
separately from the underlying untransformed content/border dimensions.

### Grid Overflow Alignment

Open `examples/html/box_alignment_grammar.html` in the visible cached
browser/Chrome pair. Compare `.stage,.subject,.row-subgrid` with synchronized
viewports at 1000px and 600px. The expanded fixture matches all 60 inspected
elements at both widths. Capture presented pixels too: safe center/end must
keep the red origin visible, while explicit unsafe center clips it. The last
rows exercise auto block margins, column subgrids, inherited subgrid rows and
positioned static rectangles. Four `grid_block_safe_alignment_` tests include
warm safe/unsafe mutations and resize roundtrips against fresh layout. This
does not prove all logical alignment or automatic overflow-safety behavior.

### Fox Header And Image Admission

Use the visible cached pair on `http://localhost/websites/foxnews.html` and
compare `.primary-nav,.primary-nav>nav>ul,.primary-nav .menu-item` with a
synchronized viewport. At 1280px the menu occupies one 50px-high line in Chrome;
double-counting each link's own inline padding produces a 100px menu instead.
Inspect `.network-item .logo` with `image-states` separately from menu geometry.
The logos are CSS background SVGs, not ordinary `img` elements.

For the split hover above an opened dropdown, inspect
`.primary-nav>nav>ul>li:first-child>a`, not just the submenu. At the 1200px
checkpoint, `paint-dump` showed translucent fills ending at x=178.5 and
restarting at x=182.5: the chevron's 4px margin was missing from the ancestor's
background coverage. Compare presented and fresh screenshots; both exposed
the same geometry defect. Do not bridge all same-line fragments in the
renderer, since bidi runs can legitimately be disjoint.
`inline_margin_backgrounds.html` (also in Demo) isolates nested and generated
edges, hover, RTL, cloning and mixed bidi. The six fragment regressions pass,
including exact single-fill pixels at DPR 1/1.5/2 in direct/tiled replay. The
1200px Fox GUI now emits one continuous rounded hover fill. Leading owner edges
also precede generated `::before` content. Compare `#adjacent-rtl,#atomic-rtl`
for shared visual placement of Arabic/Hebrew links, spacing and atomic boxes.
Seven `rtl_inline_visual_` regressions cover geometry, carets, hit ownership,
single-fill pixels and bidi invariance of empty non-atomic inlines. Source
run identity is independent of paint-only spacing splits; do not merge real
bidi gaps to hide seams. Small Hebrew font-metric/Y differences and empty-inline
zero-width client-boundary placement remain separate open issues. This is not
whole bidi compliance.

`--profile` now reports `image_queue_wait`, with bounded `image-queue` resource
samples (`source:admission`). This measures enqueue-to-worker-start, not network
or decoding time. It is epoch-fenced and allocates no timer/sample when profiling
is disabled. `image_fetch` measures the actual network work separately. Queued
images with unknown bounds remain eligible for background admission; committed
viewport bounds promote them through the existing priority refresh. Unknown
bounds are not evidence that every speculative image is on screen. Keep cache,
viewport, resources and machine load comparable when measuring improvements.

### Gmail Search Paint And Tab Preview

Use the visible cached browser/Chrome pair on
`http://localhost/websites/gmailjs.html`. Read `fill,svg-paint-flags` on
`button[aria-label="Search mail"] path`: the full-size second path must be
`fill:none`, not the inherited gray search-icon fill. Check presented pixels,
not just the computed result. Compare `.aKv,.aKy,.aKs` with synchronized
viewports to inspect the floated tab headings and clipped preview line.
The empty BFC has zero width alongside the full-width float, and Updates keeps
its preview inside the fixed-height clipping box.

Reset `profile` with `input_timeline:true`, hover `.V6.su`, then read the profile
after the resulting update. Container settlement reports `container-normal-matches`
and `container-query-pass`. With profiling enabled, bounded
`container-geometry-change` and `container-style-change` resource samples identify
node ID, tag/class, trigger and normalized field differences. Their durations
are elapsed whole-pass time, not the cost of changing that property. These
diagnostics are disabled without profiling. Use release builds for meaningful
latency measurements. `image-states` and `resource-states` distinguish pending
external icon loads from CSS/pseudo paint defects; Gmail's saved HTML still
references remote images despite being served from localhost.

### Positioned Percentage Basis

`examples/html/positioned_percentage_basis.html` (also in Demo) isolates an
auto-width positioned box whose content is narrower than its percentage
maximum. Compare `.stage,.popup,.child` with `--sync-viewport`, then resize
and compare again. At a 600px containing block, the first three popups have
240px content widths, not 120px: shrink-to-fit must not turn the box's chosen
width into a new containing-block basis for its own `max-width`.
The padding cases retain 30px padding on each side at that containing width;
the border-box maximum includes those edges. Inspect computed widths as well
as presented pixels. Apple Store's `.rs-shop-chatstore-section` exposed the
same retry error: 105.7px instead of Chrome's 317px at a 1200px viewport.
The expanded debug GUI fixture matches all 22 inspected elements at 800px and
500px. Its narrow grid child overflows at 240px, not 226px: cyclic percentage
maxima must not constrain the automatic track's intrinsic contribution against
the whole container. The last two cases isolate nonzero insets/percentage
edges and opposing-inset stretch with a border-box maximum. Inspect those below
the fold too. Static-position sizing and the entire positioned-sizing algorithm
are not established by this fixture. Apple's independent head-noscript/body
offset has separate tree-construction regressions: the current cached GUI
matches all three `.rs-shop-chatstore-section` subtree elements, including Y,
at 800px and 1200px. This is not whole-page Apple compliance.

### Quoted Grid Template Grammar

`examples/html/grid_template_areas.html` (also in Demo) exercises quoted areas,
named row/column lines, compact null-cell dot runs, atomic fallback after a
nonrectangular declaration and a variable-substituted row calculation. Compare
`.sample` with `--sync-viewport` at 800px and 500px; all twelve inspected
elements match in the verified visible GUI pair. Wait for the native resize
layout to commit before interpreting differences: the resize response can still
describe the preceding viewport. Capture presented pixels separately. Static
templates are compiled once and shared through stylesheet fragment publication;
the warm/cold regression checks actual cascade/layout, not just payload identity.
This fixture does not establish `grid` auto-flow/reset semantics. Those have
separate `grid_shorthand_grammar_`, `grid_cssom_`, `grid_computed_`,
`grid_keyframe_` and `grid_animation_` regressions. Runtime CSS-wide animation
endpoints and full repeat/mixed-track interpolation remain open; subgrid repeat
grammar is not established by these cases.

`grid_track_grammar.html` also isolates column-subgrid stretch in its last row.
The subgrid and both empty children must have 30px height, not zero. Its current
visible debug/Chrome comparison matches all 38 inspected grid elements at
800px and 400px. Keep geometry and presented paint checks separate: an observed
blank middle auto-fit cell at 800px has correct computed background and a
retained red fill command, while fresh screenshot replay paints it correctly.
Use `screenshot` with `presented:true`, ordinary `screenshot`, `paint-dump` with
`retained:true`, and ordinary `paint-dump` to distinguish these states. A
matching `page_reuse` stamp alone does not prove the backing pixels are current.
The permanent `streamed_grid_auto_fit_offset_roundtrip_matches_fresh_pixels`
regression checks window, backing, committed and fresh pixels before the direct
screenshot path changes state. It passes the split/resize/reuse sequence at
DPR 1/2 with tiles and native-scroll flags on/off, but exports no native scroll
layer and does not reproduce the observed GUI discrepancy. Keep the actual
BrowserApp/platform presentation and capture path in the investigation.

### Filter Grammar

`examples/html/filter_grammar.html` (also in Demo) compares valid fallbacks
followed by malformed numbers, lengths and function boundaries against escaped
function/unit names and typed math. Compare `.sample` with `--sync-viewport`,
then capture both presented surfaces: matching DOM rectangles alone does not
prove that a filter was retained or painted. Invalid later declarations must
not erase the preceding effect. No remote resources are required.

### Text Stroke And Deferred Cards

`examples/html/text_stroke.html` (also in Demo) isolates inherited text fill,
outlined black-on-black text, transparent fill and transformed text. Inspect
`-webkit-text-stroke-width`, `-webkit-text-stroke-color`, and
`-webkit-text-fill-color` through `css`; `paint-dump` reports scoped
`push-text-stroke` / `pop-text-stroke` commands with resolved CSS width and RGBA.
The push command's `stroke_first` flag records the effective `paint-order`;
`false` paints fill before stroke, while `true` paints stroke before fill.
These are glyph outlines, not the CSS box `outline` property. Use a presented
screenshot as well as computed values to verify actual outline painting.
The `#shadow` sample separates a stroked shadow from its black-on-black main
glyph. Include fractional DPR and local clipping when checking shadow masks;
transparent strokes and translucent shadow colors must not acquire extra ink
or opacity from overlapping fill/stroke coverage. Compatibility text paint and
the unprefixed Fill and Stroke draft are distinct, not vendor aliases.
For a `text-shadow` command, its enclosing stroke scope describes the white
coverage mask and stroke alpha; the shadow command carries the final color.
Native value/placeholder text transports fill and stroke in its own typography
payload, independently of caret/selection colors and shaping-cache identity.
The file-selector button has independent typography from its filename; textual
list markers use their marker pseudo style without changing geometric bullets.
The fixture includes both marker-local and originating-list-item text paint.
Chrome currently ignores the local compatibility declarations while retaining
inherited ones. The current Lists draft permits declarations to compute on the
marker and inherit to its text; keep this interoperability difference separate
from glyph-paint defects instead of discarding arbitrary inherited properties.

`examples/html/html_text_paint.html` (also in Demo) pairs unprefixed solid
fill/stroke with compatibility references, followed by layered opacity,
transformed text, shadows and native controls. These are distinct CSS models:
an explicitly declared unprefixed color/image owns its channel, including
transparent/default and inherited values; compatibility paint remains for an
untouched channel. Geometry or opacity alone does not select a paint source.
The DASHED row pairs HTML glyph dashing with native SVG text as a reference.
Inspect `stroke-dasharray` and `stroke-dashoffset` through `css`: odd lists stay
odd in CSSOM but repeat twice for painting. All-zero arrays paint continuously;
mixed zero entries must still produce dots with round caps. Check fractional
DPR and cropped surfaces separately from DOM rectangles. A single prepared
pattern is shared by the stroke layers, including their shadow silhouettes.
Check the SVG reference too: its text outline path must carry the same dash,
cap, join and miter geometry as shape strokes. A continuous SVG reference next
to dashed HTML is a renderer defect, not evidence that HTML dashing is wrong.
The two text raster paths can differ in edge antialiasing, especially at 2x.
Chrome does not implement the whole unprefixed draft for HTML text, so compare
the compatibility column for actual painting, not an ignored declaration.
`paint-dump` exposes `push-glyph-paint` / `pop-glyph-paint`: the push includes
`fill`, `fill_opacity`, `stroke_layers`, `stroke_opacity`, `paint_order`,
`pending_fill` and `pending_stroke`. A null channel retains compatibility paint;
an empty stroke list explicitly suppresses it. Pending flags identify paint
that needs the general resource/geometry path, not a failed network request.
Solid fill-only text is folded into the ordinary text command without a scope.
Native control value/placeholder/file-button paint travels in its typography
payload. Use presented screenshots in addition to geometry/style comparison;
payload presence alone does not prove correct pixels or retained damage.
The bottom `#paint-container` case exercises generated BEFORE/AFTER text with
container-relative stroke and opacity at a fixed font size. Use `resize` and
wait for the committed `viewport`, then inspect `css` on `#context-owner` and
the retained `paint-dump`. At widths 1000/600 its stroke is 2.5px/1.5px;
pseudo fill opacity is .5/.3. Returning to the original size must restore paint
without losing generated text or retaining stale inline-run payloads.
The final `#animated-paint` row runs unprefixed color, width and dash-offset
keyframes; `#transition-paint` exercises hover transitions. `animations` reports
the browser-owned samples without advancing the clock. Capture successive
presented screenshots to check real paint, not just changing serialized values.
Text recording must use live paint while retaining layout-time typography;
otherwise correct samples can keep emitting the old glyph colors and dashes.
The two columns are labeled separately because Chrome ignores the draft-only
HTML paint properties. A Chrome comparison is not a paint reference for them.

`examples/html/text_paint_selection.html` (also in Demo) isolates selected
outlined text. Select all or part of `#outline` using the pointer commands;
the selected glyphs use the highlight foreground without retaining their
originating compatibility stroke. In Chrome, use `chrome-eval` with a DOM
Range on the same element to select identical text. Check presented screenshots
as well as `selection`; selection ranges alone do not prove correct painting.

`examples/html/deferred_scroll_cards.html` alternates positioned card contexts
inside a horizontal scroller. Change `#cards` with `scroll-request` at integer
and fractional offsets, then return to zero. Absolute pictures and captions
must move together, and content below must remain visible. The real-page
reproduction is `http://localhost/websites/blueorigin.html`, Our Programs.
Compare the same viewport and nested scroll offset in both engines; page
scroll synchronization does not synchronize an individual overflow container.
The saved Blue Origin cards use `overflow-x:auto`, a hidden scrollbar and
mandatory horizontal snapping. Test horizontal `wheel` input over the cards
separately from page scrolling, and inspect `scroll-metrics` before and after.
Its arrow buttons invoke JavaScript; a working native overflow test does not
establish that those buttons work. Match the nested scroll offsets explicitly
before interpreting horizontal geometry differences from `compare`.

### Native Gauge Defaults

`examples/html/form_controls.html` includes determinate/indeterminate progress
and a meter in the Buttons and status fieldset. Compare `progress,meter` with
`--sync-viewport`; inspect `appearance,font-size,inline-size,block-size` through
`css` as well as the presented fill. Native bars require UA `appearance:auto`;
`appearance:none` deliberately suppresses their native content. HTML defaults
are logical, font-relative sizes (progress 10em by 1em, meter 5em by 1em), so
check vertical writing and font changes rather than assuming fixed pixel sizes.
The static marker of an indeterminate bar does not prove animation scheduling.

`examples/html/native_progress.html` (also in Demo) isolates native animation
without CSS keyframes or JavaScript. It includes fractional placement, real
overflow clipping, transforms, opacity, RTL/vertical controls, determinate and
appearance-disabled controls, and viewport/nested-scroll re-entry.
`resource-states` includes a read-only `native_progress` object: `candidates`
counts discovered progress elements, `scheduled` reports an outstanding native
animation deadline, and `samples` contains `[node_id, phase]` pairs for currently
sampled controls. Phase is normalized to the UA animation period, not percent
completion. This query does not sample a clock, discover nodes, invalidate the
page or request paint. Read it twice without moving the mouse; visible
indeterminate phases should advance independently of input. Hidden/offscreen,
determinate and appearance-disabled controls must not keep their own timer
running. Use presented screenshots to check clipping separately from phase
changes; neither proves a particular frame rate.
For autonomous wake/sleep checks, run the visible GUI with `--app --profile`
so the animated browser toolbar cannot supply unrelated redraws. `--chrome`
can still launch a reference window alongside that content-only GUI.

### Background Attachment Spaces

`examples/html/background_attachment.html` (also in Demo) separates viewport-fixed,
local-scroll and ordinary box backgrounds, with both gradients and SVG images.
Run a visible cached GUI/Chrome pair and compare `.sample` with
`--sync-viewport`. Query `scroll-metrics` before and after `scroll-request` on
`#local-gradient` and `#local-image`; their image phase moves but the scrollport
clip stays stationary. Page-scroll the fixed cases separately. DOM rectangle
equality alone cannot establish image sampling or clipping correctness; capture
both presented surfaces too.

The quadrant SVGs also test object sizing: `#local-image` uses its scrollable
positioning area as the SVG viewport, while `#scroll-image` uses its box. The
default `preserveAspectRatio` must leave transparent bands when that viewport's
aspect ratio differs from the SVG viewBox. Do not compare against an intrinsic
bitmap stretched to fit. Resize and repeat at DPR 1/2: the logical viewport must
remain independent of rounded device-pixel dimensions. Static SVG backgrounds
retain their parsed source and use the viewport raster cache; they must not
keep an animation timer alive. Resource replacement must not reuse the previous
source's cached pixels.

The below-fold `#fixed-solid-ink` must remain colored at successive page scroll
positions. `#box-bottom-ink` uses `background-clip:text,border-box`: its bottom
color paints a rectangle. `#text-bottom-ink` reverses that list: only glyphs
receive the bottom color. Transparent image layers must not paint that color
again. These cases also have font-capable DPR 1/2 pixel-reference regressions.
The dedicated text-painting-area fixture below covers overflowing gradient text;
broader fractional/rounded clipping and URL-image glyph masking remain unclosed.
Canvas paint ignores root/source
transforms but still belongs inside the root effect group (Compositing 1);
an active root mask is not by itself a canvas-background bug.

### Text Background Painting Areas

`examples/html/background_text_clip.html` (also in Demo) separates the physical
text-background painting area from gradient image coordinates. Inspect
`#fixed-overflow`, `#solid-overflow` and `#foreground-overflow`: background
color/gradient must stop at the owner's border box, while the translucent
foreground remains visible outside it. The rotated owner exercises scratch
rasterization; the nested local case exercises a moving painting area inside
a stationary scrollport. The sliced/cloned cases retain per-fragment coverage.
Use presented native/Chrome captures as well as `compare --selector .sample
--sync-viewport`: identical computed rectangles do not establish paint parity.
The initial baseline matches all 12 target elements but visibly overpaints the
fixed gradient beyond its owner. The corrected presented result stops that
background at the border while preserving foreground outside; the cloned inline
case still has a color-distribution difference. This fixture does not establish full URL-image
glyph masking, rounded text-background corner or decoration/emphasis coverage.

### Replay Fill Profiling

With `--profile`, `profile` reports `replay_fill_*` routes alongside the existing
`raster_fill` timing. `aligned`, `fractional_mask`, `rounded`, `generic_rect` and
`generic_rounded` count executed fill routes and record their elapsed time.
`reject_alpha`, `reject_affine`, `reject_scale`, `reject_edges`, `reject_mask`,
`reject_interior`, `reject_path` and `reject_allocation` count failed fast-path
attempts; multiple attempts can belong to one fill, so do not sum these as
distinct commands.

`geometry_aabb_pixels`, `support_aabb_pixels`, `raster_aabb_pixels`, `target_pixels`
and `dirty_aabb_pixels` are device-space bounding-box areas, not counts of
nontransparent pixels or exact scan-converter visits. Compare these with
`mask_bytes_inspected`, `direct_write_pixels` and `corner_mask_bytes_copied` to
distinguish broad geometry, sparse damage and repeated mask work. A regional
replay count alone does not establish that little work occurred.
Mask-byte counters cover fill-helper inspections, not all clip-mask construction
or parent-mask multiplication elsewhere in replay.

Bounded `replay-fill` entries in `resources` include command index, route,
rectangle/transform, alpha/radii, target size and mask support. Reset after
loading using `{"cmd":"profile","reset":true}`, reproduce the interaction,
then read `profile` before taking screenshots. Counters are replay-local and
flushed together; they do not add per-pixel collector locks. Profiling remains
disabled by default. Timing includes scheduling stalls, so use repeated matched
intervals rather than treating one wall-clock maximum as CPU cost.

### Empty Editable Lines

`examples/html/empty_editable_lines.html` (also in Demo) separates ordinary
empty block and inline-block boxes from explicitly and implicitly editable
content, including `contenteditable="false"` boundaries, nested re-entry,
definite dimensions and vertical writing. Compare `.sample` with
`--sync-viewport`, then inspect presented carets after clicking each editable
case. Empty-box geometry alone does not verify caret placement or inherited
editability. The inherited-editability cases remain an audit fixture, not a
claim that the whole editing surface is implemented.

`memory-stats` includes retained SVG mask slot storage and shared external SVG
documents/images in its existing DOM and decoded-image estimates. Shared
resources are counted once within a measurement, and the query does not
initialize lazy SVG pixel caches. These are retained-storage estimates, not
allocator totals or a substitute for the reported process RSS.

### Contextual Opacity And Fixed Table Boxes

`examples/html/calculated_opacity_context.html` (also in Demo) compares computed
opacity for element/root font units, viewport units, typed percentages and query
container units. Compare `.sample` with `--sync-viewport`, then resize and hover
`#hover`; the font change must update the computed scalar without reparsing its
calculation. Inspect opacity as well as presented pixels, not geometry alone.

`examples/html/table_fixed_box_offsets.html` (also in Demo) separates content-box
length widths from border-box, percentage, colspan and affine-width controls.
Compare `table,td` and read the first cell's content/border widths. A declared
80px content width with 10px padding and 2px borders needs a 104px track. Tables 3
draft percentage-offset and affine virtual-track rules differ from the inspected
Chrome legacy results; record that distinction rather than treating every
reference-browser difference as proof of a parser failure. Short preferred cell
heights must not squeeze natural line/block content below its row minimum.

### Grid Intrinsic Row Floors

`examples/html/grid_intrinsic_row_floors.html` (also in Demo) checks an intrinsic
minimum larger than a fixed maximum and cyclic percentage rows containing a
subgrid. Compare `.grid,.subgrid,.marker` with `--sync-viewport`. The first
100px item must keep its intrinsic minimum above the 40px maximum. In the
cyclic examples, the zero-minimum row has a 55px used allocation while the
fit-content row retains a 100px minimum; the specified-height child may
overflow the smaller allocation. A fresh 1280x816 paired GUI matched all 11
inspected elements and both presented captures showed the same geometry.

### Control Length Context

`examples/html/control_length_context.html` (also in Demo) exercises viewport
and query-container lengths in value/placeholder tracking, word spacing,
leading, indentation and underline metrics. Resize the paired GUI and inspect
`#value,#placeholder,#nested,#rtl,#viewport` through `compare --sync-viewport`.
The nested inline-size container supplies inline/width units while the outer
size container still supplies block/height units. Without an eligible container,
logical query units follow the control's writing mode and live viewport.
Compare presented text/caret placement separately from the DOM rectangles.

Controls retain used length bases with geometry only when typography needs
viewport/container units; ordinary controls allocate no context. Paint, text
extents, pointer placement and keyboard/caret geometry share those bases.
`text-underline-offset` retains live viewport components internally while
freezing inherited font components; geometry-only resize must update its paint
without requiring a full cascade. This does not establish complete vertical
text controls or metric-unit fidelity in every legacy painter.

### CSS Image Failure States

`examples/html/generated_image_failures.html` (also in Demo) is a self-contained
comparison of ordinary HTML failure, CSS image replacement failure, empty URL
replacement, generated images, mixed generated content, and hover restoration.
Use the cached paired GUI to inspect each section. CSS replacements must not
paint the HTML broken-image indicator; explicit CSS width/height still sizes
the transparent box. Hovering the restoration example exposes the original
HTML alternative. The malformed data URL exercises the decoder failure path
without depending on a remote server. Generated boxes are not ordinary DOM
elements, so inspect native paint/line commands as well as the owner's style;
the generic element comparison alone does not prove pseudo-image paint parity.

The current paired failure fixture is not a full parity pass: native HTML
failure now paints styled alt text, with matching inspected ordinary-image
geometry at 1280x816, but its native failure icon differs. Chrome displays an alt fallback for failed
CSS img replacements, unlike the checked-in Content 3 transparent replacement
requirement. Generated before-image and mixed-list failures skip the invalid
anonymous image in both captures. Inspect resource state and owner geometry
alongside pixels; do not infer full image behavior from a supported declaration.
Terminal HTML alternatives still need normal non-replaced text wrapping,
selection and full decoration/shadow participation.

### Background Keyword Token Grammar

For minified adjacent-function backgrounds, compare generated pseudo styles
explicitly. On cached `https://www.lefigaro.fr/`, query
`.fig-video-widget__placeholder::before` with
`background-image,background-size,background-color` through `css`, and use
Chrome `getComputedStyle(element, '::before')`. The live-widget emblem is a
data-URL SVG in `background:rgb(var(...))url(...) center/35% no-repeat`, not a
video poster. The generic compare report excludes generated content, so check
presented paint as well. Native players and script-created custom players are
different surfaces; seeing the placeholder does not prove media compliance.

`examples/html/background_keywords.html` pairs plain and escaped background
shorthands, comment-separated repeat axes, invalid split-token fallback and
feature-query results. Compare `.sample` with `--sync-viewport` and read
`background-repeat,background-origin,background-clip,background-attachment`
through `css` and Chrome computed-style readback. The plain/escaped pairs must
paint alike; `re/**/peat` must not merge into `repeat`. The query sample keeps
its ordinary border because `repeat-x repeat-y` and background `no-clip` are
not supported values. This is a grammar fixture, not a throughput benchmark.

### Image Marker Resources

`examples/html/list_image_markers.html` covers inherited ordinary image markers,
RTL, inside/outside placement, terminal failure to decimal/literal fallback, authored marker content and
an oversized RTL replaced image. Compare `li,li > span,#oversized,#oversized img`
with `--sync-viewport`, and inspect presented screenshots: generic DOM geometry
does not include generated marker pixels. `image-states` distinguishes pending
resources from terminal failure. Color-only marker updates must retain image
identity and decoded content; an oversized RTL image must overflow to the left.
The current fixture retains small marker text-advance differences and an image
display serialization difference; do not treat its comparison as exact parity.

### Dense Gradient Repeat Modes

`examples/html/dense_gradient_tiling.html` covers `repeat`, `space`, `round`,
mixed axes, one non-repeating axis, tiny cells, transformed paint and blending.
Use a cached GUI/Chrome pair and compare `.case` with `--sync-viewport`.
Inspect presented screenshots separately: matched DOM rectangles do not test
gradient pixels or filtering. Dense backgrounds must not disappear because of
their tile count. The bounded-cell and viewport-sampling paths still require
filter-fidelity checks; the fixture is not a whole-page speed benchmark.

`examples/html/dense_raster_tiling.html` exercises the equivalent decoded-image
paths, including repeat/space/round, single-axis minification, transparency,
transforms and pixelated sampling. Seven raster regressions cover exact gap
integration, boundary roundoff, overlap/holes, clipping and COW. The periodic
sampler uses viewport-bounded work instead of drawing each microscopic copy.
Anisotropic filtering and fractional seams in ordinary low-copy paths remain
separate fidelity checks; passing these tests does not claim whole-page parity.

### Parent-Bound Quote Systems

Open `examples/html/quotes_match_parent.html` in the cached GUI/Chrome pair.
It uses no JavaScript. Read `css` for `.match` with `props:"quotes"`: the computed
keyword stays `match-parent`, independently of the resolved marks. Scroll to
the two bottom hover rows and `hover` `.hover-none` or `.hover-pairs`; inspect
`paint-dump` in their document rectangle. None leaves the text but no marks;
pairs produces `[Outer{Inner}]`, and leaving restores German marks. The focused
streaming regression exercises later rules and language updates without waiting
for document completion. Explicit pair inheritance shares immutable storage.

Chrome currently rejects the draft keyword; query
`CSS.supports("quotes","match-parent")` through `chrome-eval` before interpreting
comparison differences. Its automatic fallback is not an expected-output
reference for match-parent. Atomic pseudo text can live on a descendant text
node, and display-list command order need not equal visual order. Inspect actual
coordinates and exactly-one-paint coverage, not only concatenated commands.
The fixture does not prove general element image replacement or pixel conformance.
Ordinary-element text/quote content lists do not replace DOM contents; the
content-applicability regression checks retained source values and normal paint.

### Font Weight Audit

Open `examples/html/font_weight_audit.html` by its absolute `file://` URL in a
GUI/Chrome pair, then run `chrome-sync` after navigation. The fixture contains
installed Arial weights, a licensed regular-only webfont, descriptor ranges,
synthesis suppression, relative boundaries, mixed runs and light text on a
dark background. It is a diagnostic fixture, not a conformance-pass claim.
Use `fonts` for Chrome's actual selected faces and `font-info` for Webcore's
reconstructed shaping faces. Compare CSS numbers separately from glyph ink:
matching weights and DOM widths do not prove matching raster coverage.

The fixture also includes `#weightTransition` (400 to 700 on hover) and
`#weightAnimation` (normal to bold, alternating). Inspect `animations` and
computed weights independently from selected faces and presented pixels.
The shared rasterizer now offers typed `FontSynthesis`, effective
`GlyphRasterOptions`, and a caller-owned `GlyphRasterCache`; its resolved canvas
painting entry point has cache/pixel regressions. HTML/control/marker/shadow
transport now reaches resolved replay; selection and gradients use the same
image. The paired GUI verifies regular-only bold/italic versus suppression,
but synthetic-bold strength and ordinary coverage still differ from Chrome.
SVG synthesis has focused coverage and 178 passing paint regressions (one
existing ignored); kerning has nine passing focused tests. The saved Yahoo
directory also exercises progressive weight changes: compare computed CSS
against `paint-dump` weight, not merely the selected fallback face. Measured
inline runs must not become authored style on later layout passes. Synthetic
bold uses a separate conservative outline-dilation policy; normal and genuine
bold faces are unchanged. The fresh Yahoo GUI/Chrome pair confirms the actual
nested paragraph at 15px/600 in both engines, rather than its outer link's 450.
Both use Arial fallback because the saved webfonts fail to load. Reduced faux
bold improves its ink; the matched geometry report is not glyph-pixel parity.
Fractional weights/axes,
small-caps/position fallback synthesis and the broader glyph coverage/hinting
comparison remain open. The optional text-glyph trace now logs effective
synthesis and compares the actual resolved cache with a fresh resolved cache;
its deduplication includes shape identity so different weight policies are not
silently omitted.

### Transformed Select Popup Anchors

Use the exact cached `http://localhost/websites/myspace.html` URL at a physical
window width above 1200px to expose Profile Type, Genres and Gender. Compare
`#roles,#genres,#genders` with `--sync-viewport`, then open each native select.
Their form uses `transform:translate(0,-50%)`: the popup must attach to the
visible client rectangle, not the raw `inspect` layout rectangle. Repeat after
page scrolling and at narrower responsive widths. The saved `.more-categories`
list is empty; do not treat script-generated options as native select options.
Use `font-faces` and Chrome's `document.fonts` status separately when checking
text quality: this saved page's BentonSans font URLs currently fail in both.
`select_popup_anchors_to_transformed_client_geometry_after_scroll` covers the
coordinate conversion used by both popup paint and pointer picking.
`control-state` also reports `select_popup` for an open select, including its
document-space rectangle, row count, font size and scroll range. This separates
an input/open-state failure from stale overlay paint without adding probes.

### Native Font Variant Requests

`font_face_features.html` also includes `#variant-on`, `#variant-off`, numeric
and East Asian variant/reference pairs, and inherited variant controls. Compare
their `.sample` rectangles in the cached paired GUI, then query
`font-variant-ligatures,font-variant-numeric,font-variant-east-asian,font-feature-settings`
through `css` and Chrome readback. Logical feature-settings remain independent
of the high-level properties; `font-info` reports the merged shaping tags.
`none` must disable liga/clig/dlig/hlig/calt without adding an rlig override.
The numeric and East Asian references use the same underlying low-level tags.
Inspect presented paint and caret placement too: ordinary geometry comparison
does not compare glyph substitutions or native control text.
Some host fonts lack these features, in which case tags legitimately make no
visible change; the permanent Roboto fixture backs the native render tests.
Caps synthesis, named alternate resolution, position/emoji, feature-dependent
font metrics and letter-spacing-sensitive precedence remain separate gaps.

### UA Control Colors And Origin Rollback

`examples/html/ua_control_colors.html` (also in Demo) puts light and dark
controls together. Open the cached paired GUI, inspect the default, italic-only,
authored-red, inherited-blue and reverted placeholders, and select text in the
selection input. Chrome pseudo-style readback uses
`getComputedStyle(element, '::placeholder')` or `::selection`; ordinary element
comparison does not inspect those pseudo styles. Check presented paint as well.
Default fields use Field/FieldText and buttons use ButtonFace/ButtonText/
ButtonBorder. Hover and press a button to check the scheme-aware UA states.
These system-color fallback palettes are not claims of platform-native parity.
The focused native tests cover normal/important/variable author rollback after
UA declarations and author color overrides; broader control geometry remains
tracked separately in cssgaps.md.

### Font Variant Shorthand Groups

`font_shorthand_reset.html` now also includes `#variant-parent` and
`#variant-all`. Query all seven `font-variant-*` longhands through `css` and
Chrome `getComputedStyle` rather than relying on the generic geometry report.
The child reset/invalid rows must both use only lining-nums; the inherited row
keeps caps/numeric/emoji values, and the none row resets everything except
disabled ligatures. `#variant-all` exercises every group, including case-sensitive
alternate names. The escaped-keyword row must retain all-small-caps.
Native tests additionally feed later rules before EOF and exercise CSSOM
replacement, variables and inheritance. Matching computed properties does not
prove OpenType feature shaping or platform font/raster parity.
The fresh cached GUI matches 56 explicit variant values and all eight compared
element geometries. The East Asian keyword is `jis04`, not `jis2004`; the latter
must fail both the longhand and shorthand feature queries. Assign `none` to
`#variant-all` in both engines, then assign invalid `none small-caps`: the
computed shorthand stays `none`, with all other groups reset to normal.

The `#variant-escaped` and `#variant-escaped-reference` rows spell identical
alternate names differently; inspect `font-variant-alternates` directly.
Native readback is `styleset(Alpha, Beta) swash(A\ B)` for both, and
`#variant-digit-name` is `annotation(\31 Name)`. Identifier serialization must
round-trip without introducing a literal backslash into the name. Chrome's
current readback places swash before styleset and double-escapes the space/digit
names, despite matching geometry; do not treat the generic geometry result as
an alternate-value match. To test grammar-order serialization, assign
`swash(A) styleset(B) historical-forms stylistic(C)` through `setstyle`:
native CSSOM must return `stylistic(C) historical-forms styleset(B) swash(A)`.
This follows CSSOM's grammar-order rule, not Chrome's legacy swash-before-styleset
output. Font-feature-values lookup and glyph shaping remain separate gaps.

### Measured Font-Relative Geometry

`examples/html/font_relative_geometry.html` (also in Demo) checks ch/ex/cap,
root ch, mixed math and padding against actual font metrics. Launch the cached
paired GUI and compare `.bar` with `--sync-viewport`. At the verified 20px root
and 30px bars, native widths are 72.24609, 65.625, 87.48047, 48.164063,
96.328125, 96.328125 and 72.24609px (the last has 18.061523px side padding).
These values depend on the selected host font; compare both engines on the host.

Set html font-size to 40px in both engines and compare again. Root-dependent
widths must change even though the bars retain their 30px font. Then set `.bar`
font-size to 25px in both: current-font units and padding shrink while rch stays
rooted at 40px. The cached paired GUI matches all seven inspected rectangles in
all three states; presented captures were inspected separately. Native tests also
verify streamed changes before EOF, retained IDs, warm cache reuse and metric
revision invalidation. This does not establish every font-unit consumer or
variable/vertical font conformance; direct paint and other legacy resolvers remain
tracked in cssgaps.md.

The typography rows additionally expose `#spaced` (ch letter-spacing/ex
word-spacing), `#leading` (cap line-height) and `#root-spaced` (rch tracking).
Inspect `lines` for caret advances and `paint-dump` for the emitted spacing,
then change root and element font sizes separately. Compare those text spans
and the leading block against Chrome with the viewport synchronized. The
cached paired GUI matches all eight non-control typography elements initially
and after root font-size changes to 40px. Retained caret advances and presented
text were inspected separately; matching rectangles do not establish every
font/text pixel or inheritance behavior.

`#value-spacing` and `#placeholder-spacing` exercise native control typography
with different value/placeholder sizes. Compare the input rectangles, inspect
the presented text and click/type/select in the value field. Changing root
font size must update root-relative spacing without changing current-font
tracking. The control implementation shares metric resolution for paint,
textarea extents and caret operations; control paint alone does not prove
selection or editing conformance. The cached GUI exercised click placement and
keyboard selection in the spaced value input. The fixture also exposes separate
UA control padding/border differences and a black native placeholder versus
Chrome's gray. Those remain open; do not treat the matching typography rows as
full input-box or placeholder-style parity.

### Text-Overflow Cluster Boundaries

`examples/html/text_overflow_clusters.html` (also in Demo) covers styled text,
a combining accent, the first-character clipping exception and ordinary ellipsis.
Launch the cached paired GUI. First query Chrome `CSS.supports` for the actual
syntax: this Chrome reports false for two-value/custom-string text-overflow,
so its fallback paint is not a reference for those cases.

Read `lines` on `#styled` for retained `char_x` advances. At the verified font,
the advance is 12.041016px. Set `#styled` width to 78.2666px and `#accent` width
to 54.1846px, then send separate `scroll-request` commands with `left:27.1`.
`paint-dump` must retain `e` + red `fg` in the styled case and complete `é` in
the accent case, with separate physical-edge markers. Set `#first` width to
18.0615px: its first `a` remains in the text command and is clipped before `>`.
Use the current measured advance rather than assuming these pixels on all hosts.
Grow a scroller beyond its content: the markers disappear and its offset clamps
to zero. The native streaming regression verifies changes before EOF and stable IDs.

The fixture's authored `ch` box widths now use the measured zero glyph, so the
explicit width assignments are optional on the verified host. Other font-unit
consumers remain partial; use the dedicated geometry fixture above for readback.
Short auto-overflow boxes also show the separate overlay-scrollbar/text overlap;
changing overflow to hidden through `setstyle` helps inspect glyph clipping without
that overlay. These observations do not establish bidi/vertical, atomic-inline,
styled-grapheme shaping or general text-overflow pixel conformance.

### Streaming Table Structure

`examples/html/streaming_table_structure.html` (also in Demo) checks implied
tbody/tr/colgroup insertion, omitted closes, explicit groups and nested tables.
In the cached paired GUI, compare `table` and inspect `#rows > tbody > tr > td`.
The first two rows must share one implied tbody; bare cells share an implied
row; both cols share one colgroup. The malformed group example must have
separate thead/tbody/tfoot children, not nested row groups. Nested table rows
belong to the inner table's tbody. Native regressions also read IDs and selector
styles before EOF; a complete file GUI check alone cannot prove streaming timing.
These cases do not establish all HTML insertion modes or foster parenting.
Cached paired GUI at 1000x916 matches all 40 fixture elements. The earlier
table-width fixture now matches all 30 elements with no unmatched descendants
or geometry differences; its caption still reports native `center` versus
Chrome `-webkit-center`. Presented captures were inspected separately.

### Table Spacing

`examples/html/table_spacing.html` (also in Demo) exercises the two-axis
`border-spacing` grammar, computed inheritance, invalid declarations, clamped
math and animation. Open its absolute `file://` URL in the visible browser
with `--cached --chrome --profile`. Compare
`#pair,#single,#inherited,#invalid,#math,#sample` using `--sync-viewport`,
and read `border-spacing` explicitly with `css` and Chrome `getComputedStyle`.
Expected pairs are 8px/16px, 12px/12px, 20px/40px, 8px/16px, zero/a
viewport-dependent clamped value, and 12px/20px respectively. Equivalent
axes may serialize as one value. The inherited table has a different font
size and must not reinterpret its ancestor's `em` values.

Resize below 650px and back: the grid changes columns, and the math sample's
vertical spacing follows its `2vw` expression within the 4px/20px bounds.
Exclude `#moving` from static geometry comparisons; inspect successive
presented frames for the independently animated horizontal/vertical gaps.
The paused midpoint is the deterministic animation geometry reference.
The appended `#overlap` table exercises overlapping equal-length rowspans:
inspect all three row heights, both 100px spanning cells and the grid height,
not only the table's bounding rectangle. The `.alignment` paragraph checks
stylesheet admission of `-4px`, `-25%` and mixed length/percentage calculations;
read `vertical-align` on its three spans and compare their painted baselines.
For deterministic `.alignment` comparisons, set `#moving` to `animation:none`
and `border-spacing:12px 20px` in both engines. Hide `#overlap` in both to
isolate the known rowspan-height discrepancy; a common ancestor Y offset is
not an independent baseline error. This isolated comparison matches all four
paragraph/span rectangles and all three computed vertical-align values.
The overlapping-empty-row case remains unresolved: Chrome uses 0/90/0 rows
and a 130px table, while the rejected equal-division proposal produced
45/45/45 and 175px. That proposal was withdrawn, not declared conformant.
These are verification instructions, not evidence that all table layout,
CSS-wide animation endpoints or extreme aggregate table arithmetic conforms.

### Decoration And Caption Grammar

Open `examples/html/decoration_caption_grammar.html` by absolute `file://` URL
in the visible browser with `--cached --chrome --profile`. Compare `.decoration`
and `#caption-controls table` using `--sync-viewport`; query decoration line,
style, color, thickness and shorthand explicitly. Duplicate color/style/line
declarations must retain `none`. The reset case uses currentColor/auto, the
combined case has 3px wavy underline/overline, and the math case has 2px thickness.
Chrome shorthand readback omits initial components and orders an explicit
thickness before style/color; omitted authored longhands read as `initial`.

The 20 supported top/bottom caption controls use a 180x60px cell and 40x40px
caption across five writing modes and both directions, with caption direction
opposite the wrapper. Top/bottom map to the wrapper's block-start/end; inline
alignment follows its inline start, not the caption's own direction. Compare
caption-to-cell offsets as well as wrapper rectangles. The `#start-*`/`#end-*`
samples use `inline-start`/`inline-end`, which webcore (2026-10-29), like
Chrome and WPT, rejects (`caption-side` is `top | bottom`), so both engines
show the fallback `top` geometry there. Full vertical
table-track flow and side-caption intrinsic sizing need their own verification;
font-recommended decoration thickness has the separate paint verification below.

Release comparison at 1000px and 500px matches all 106 selected rectangles
and all six decoration shorthand/longhand readbacks. The comparison still
reports the caption `center`/`-webkit-center` spelling difference; this is not
a zero-difference full-tree or pixel-conformance result.

`examples/html/table_multiple_caption_axes.html` isolates multiple captions:
20 supported cases, each with a 180x60px cell and two captions (20x20px and
30x20px) in source order. Compare `table` and inspect caption-to-cell offsets.
Vertical top/bottom captions must consume 50px along the wrapper block axis,
not a shared 30px strip with captions stacked along physical Y. Reference
geometry has been captured in the visible Chrome pairing; implementation
verification now passes all 120 selected rectangles at 1000px and 500px.
Only the 40 caption alignment keyword spellings differ. Three focused tests
cover the captured geometry, unchanged inline-side stacking and warm mutation/
resize parity. This fixture has no external assets or scripts. Broader caption
margin collapse, orthogonal content and full vertical table tracks remain open.

`examples/html/from_font_decoration.html` uses the existing local Vera font to
exercise `text-decoration-thickness:from-font`, differently sized descendants,
all three decoration lines and native controls. Check `font-faces` and
`font-info` for `#ordinary` before inspecting pixels. Change `#late-face`'s
`font-family` to `"Decoration Vera",monospace` through `setstyle` (`prop`, not
`property`) and the corresponding Chrome style API. Computed thickness must
remain `from-font` while retained paint updates. All 12 selected rectangles
match at 500px/1000px and after mutation. The compare report retains the
`start`/`flex-start` spelling and input `visible`/`clip` overflow differences;
this is not full native-control parity. Four `from_font_decoration_` regressions
cover cache reuse/invalidation, late font arrival, owner provenance and control
pixels at DPR1/2. Chrome screenshots return its actual physical viewport after
comparison's temporary emulation ends; do not assume a narrow synchronized
pixel capture from a prior `--sync-viewport` comparison.

### Decoration Percentage Ownership

`examples/html/decoration_owner_percentage.html` isolates decorating-box ownership.
Query `font-size,text-decoration-thickness,text-decoration-line` on `#owner`,
`#large`, `#override`, `#inherited`, `#flex-child` and `#grid-child`, then inspect
presented pixels: the ordinary inline owner retains 2px through a 60px child,
the explicit inherited new origin uses 6px, and flex/grid receiving contexts
use 6px. A neutral vertical-align wrapper must not lose its carried line, and
the atomic inline barrier has no ancestor underline. The four
`decoration_owner_percentage_` tests additionally cover warm mutation and
direct/tiled exact reference pixels at DPR1/2. The visible comparison still
reports geometry/vertical-alignment differences; this is not full pixel parity.
The expanded declaring-context section covers mixed em/rem lengths: on a 20px
source, `calc(10% + 1em)` must compute to `calc(10% + 20px)`, so a 60px receiving
context uses 26px, not 66px. `#inherited-length` computes to 20px, not 60px;
`#inherited-mixed` retains the 20px component; `#inherited-rem` uses the root
font. Inspect `#state-owner` before/during hover/active and `#generated`'s
before/after computed styles in Chrome. Eight `decoration_owner_percentage_`
regressions now cover those declaring contexts, root/source-font mutation,
cached state changes, exact DPR1/2 paint and no-work default paths. Measured-font
and query-container ownership are not established by these em/rem tests.

Use `paint-dump` over the mixed section with and without `"retained":true`.
The `decoration.thickness` fields must read 26px for "Mixed receiving IFC",
22px for "Mixed inline owner", 20px for "Inherited absolute em", 26px for
"Inherited mixed value", 16px for the default-root `rem` case and 33px/44px
for Before/After. Values stay consistent after resizing to 500px, including
wrapped text. The release GUI verifies those values and matching Chrome CSSOM
readbacks; comparison still reports accumulated Y-position differences. The
`paint_dump_decoration_reports_used_width_and_provenance` regression checks the
structured metadata. Inspecting used widths does not establish full glyph or
decoration-position pixel parity.

### Decoration Measured And Container Owners

`examples/html/decoration_owner_units.html` isolates measured lengths and nested
query containers without network resources. Open it in a visible `--cached
--chrome` pair. Query `font-size,text-decoration-thickness` on `#ch-source`,
`#ch-inherited`, `#mixed-inherited`, `#container-source`, `#inner`,
`#container-inherited` and `#container-mixed-inherited`. Check the same values
with `chrome-eval`; the default comparison property set does not include
decoration thickness.

`#ch-inherited` must retain the source's measured `1ch`, not recompute it at
the child's 40px font. The `#ch-probe` width provides an independent used-length
reference in the source font. The mixed case keeps `10%` relative to the
decorating child. `#container-inherited` must compute to 30px from the outer
300px query container, despite the inner 100px container. The combined case
keeps `10%` plus the source's measured ch and 30px container contribution.
Changing `#outer` to `width:400px` must update the inherited container length
to 40px; changing the inner width alone must not change that declaring basis.
Use fresh and retained `paint-dump` to verify emitted used widths, not just
CSSOM strings. Root `rch` metrics belong to the root font, not necessarily the
body's monospace font. No full font/pixel parity follows from matching these
computed values.

### Container Style Viewport Axes

Open `examples/html/container_style_viewport_axes.html` in a visible browser
pair and compare `.panel,.stack,.probe` with `--sync-viewport`. All six probes
must compute to `rgb(19, 119, 90)` at wide and narrow viewport sizes. Horizontal
and vertical named containers intentionally contain horizontal-writing probes:
`vi`/`vb` range operands must use the container's axes, not the target's.
The mixed probes also exercise custom-property math and small/dynamic logical
viewport units. The `container_style_logical_viewport_` tests cover all eight
unit names, five writing modes, cache reuse, resize and axis mutation.

The vertical panel's horizontal stack must measure 124px, with the first
probe's 4px top margin contained inside it. The former 116px height and 4px
offset were a separate writing-mode formatting-context bug, now covered by
the fixture and the writing_mode_context tests. Matching query colors alone
does not establish full vertical-layout parity.

### Container Boolean Style Features

Open examples/html/container_style_boolean.html in a visible browser pair.
All five native .probe boxes must be green: noninitial display, initial static
position under not, padding/margin shorthand initials, unsupported features
under not/or, and an independent valid comma alternative. Compare .panel,.probe
and the #paint,#inherit-parent,#inherit-child color samples at two widths.
Plain ordinary-property style queries may not match in the comparison browser;
record actual background differences separately from matching geometry.

Read border-top-color and column-rule-color with css for the paint samples.
Public CSSOM must report resolved RGB colors, including the inherited child's
own color. Computed-only tests separately require currentcolor to stay a
keyword and a concrete equal RGB value to remain distinct. The boolean tests
also cover reset-only shorthand leaves, unavailable readers in either leaf
order, currentColor, schemes, logical mapping and computed overflow axes.
Unsupported features must not become matches through inner/outer not or a
true or operand; comma conditions remain independently eligible. The repeated
condition-cache test checks three evaluations for 100 repeated target queries.
The root-display and lossy/unaudited reader limits remain in cssgaps.md; this
fixture does not establish complete boolean property support.
The 2026-10-20 wide/narrow checks show five native green probes and matching
panel/probe geometry; Chrome differs on three ordinary-property query colors.
CDP readback of text, border-top-color and column-rule-color matches all three
paint/inheritance samples. Keep the full comparison too: the original #paint
height was 92.4px versus Chrome's 54px. The subsequent inline fragmentation
follow-up now measures 54px in both engines, with the rule and line placement
visible. BR font-box and query-color differences remain separate concerns.

### Multicolumn Rules

Open `examples/html/multicol_rules.html` in a visible Webcore/Chrome pair with
`--cached --chrome`. Compare `#solid,#spanner,#rtl,#unused,#overflow,#inset,#outset`
using `debugclient.py compare` and `--sync-viewport`. Capture presented paint as
well: matching CSSOM values does not prove that the separator was drawn.

Rules belong in the middle of column gaps, above the container border and below
its content. They stop at spanners, do not appear beside unused columns, and
scroll/clip with overflow columns. Hovering `#solid` changes currentColor and
rule width without changing child placement. Check wide/narrow windows and
return from the hover state to expose stale retained paint. Inset/outset use
ridge/groove interpretation; ordinary box borders retain their own shading.

The rule declarations share checked line-width/style/color grammar with
supports validation. Omitted shorthand channels reset to medium/none/currentColor.
None/hidden suppress used rule width but do not replace the retained computed
width. Focused `column_rule`, `column_fill` and `retained_multicol` tests cover
declaration and retained geometry/paint behavior. The later inline-only
fragmentation follow-up fixes the BR-separated `#paint` height/line placement;
mixed block/inline flows and tall-block splitting remain open.

The 2026-10-20 release GUI checks match all 41 selected elements at 1000px and
360px, including a wide hover comparison. Presented paint shows the separators,
spanner interruptions and hover change; explicit readback after hover exit
returns 3px/currentColor in both engines. Native scrollbar paint differs from
Chrome overlay behavior, so do not call these comparisons pixel-equivalent.

### Container Style Logical Declarations

Open examples/html/container_style_logical_values.html in a visible browser
pair. Compare .panel,.stack,.probe at wide and narrow sizes. All six native
probes should be green: padding-left, padding shorthand and percentage/length
border-radius comparisons must use the queried panel's writing mode, even
though every probe uses horizontal text. Inspect actual query support in the
comparison browser before treating a red plain-property probe as a geometry
mismatch; plain-property style queries are distinct from custom-property ranges.
The container_style_logical_viewport tests cover all eight logical units and
five writing modes, math/percentage preservation, nested filter/shadow lengths,
shorthands and cache invalidation/reuse across axes and viewport changes.
The document regression verifies unchanged descendant geometry and retained
style/line-cache identity; the ordinary idle root cache check is not a reflow.
The 2026-10-20 visible checks matched all ten selected rectangles at 1000px
and 500px. Native longhand/shorthand/radius probes were green at both widths;
Chrome left all six plain-property probes red. This is spec-based query
coverage with matching geometry, not full color/pixel parity. The logically
authored radius also checks canonical computed math after axis binding:
an equivalent compact percentage expression must not compare unequal merely
because the original declaration retained a calculation tree.

### Writing-Mode Formatting Contexts

Open examples/html/writing_mode_context.html in the visible browser pair.
Compare .parent,.stack,.row with --sync-viewport. The vertical parent's
horizontal stack must contain its children's margins (124px); a horizontal
parent with a vertical display:contents wrapper must not gain a spurious
boundary (116px). Hover #changing in both browsers, compare, then hover h1
to exit and repeat. Use the reusable hover command for Webcore and
debugclient.py chrome-hover PORT --selector '#changing' for Chrome.
Read back #changing's writing-mode before comparing so an unsettled hover
does not produce a false state mismatch. The stack changes 116px to 124px
and returns on exit. The writing_mode_context_hover_text_pixels_match_fresh_geometry
test separately checks retained text pixels against forced-fresh layout;
the compare endpoint checks DOM values/rectangles, not pixel equality.

After navigating through the debug API, call chrome-sync before comparing a
different fixture; navigate alone does not navigate the comparison browser.

### Pending Image Aspect Ratio

`#attribute-ratio` in `replaced_empty_ratio.html` additionally checks an
attribute-supplied `auto 400 / 200` ratio with `height:100%` inside an auto-height
container. Its box must remain 250x125 after null-source failure, not collapse
to zero. Definite containing heights and forced heights remain authoritative.
The matching advanced-layout tests also cover fractional intrinsic queries,
border/content-box sizing and min-width precedence over a forced flex width.
`#fractional-ratio` exposes the 151.95x101.3 max-height case, and
`#constrained-ratio` with `.brand` checks that both the image and its flex parent
retain the 900px minimum width. The latter still differs in failed-image height
(168.716px versus Chrome's 188.203px); matching widths is not full ratio parity.

`examples/html/replaced_empty_ratio.html` tests geometry before image metadata
is available. The no-alt `#missing` image must retain its 320x180 author-sized
box; query `width,height,aspect-ratio` and compare its rectangle with Chrome.
`pending_inline_image_uses_author_ratio_before_metadata` covers empty/pending
sources, empty alt and `auto <ratio>` fallback, while the metadata-arrival test
checks that a natural ratio replaces only the auto fallback. The fixture's
nonempty-alt `#alternative` now enters failed-image text flow; Webcore measures
105.828x17 versus Chrome's 121.828x24 including its optional icon reservation.
The no-alt wrapper also retains a 6.5px line-box difference. Matching the image's
320x180 box does not establish whole-fixture parity.

### Fixed Backdrop Retention

For a filter whose source lies outside a raster tile, run the
`tile_filter_halo_preserves_shadow_from_source_outside_tile` regression: it
checks actual upward drop-shadow pixels at DPR1/2 and nonzero tile origins,
not just the padding calculation. This verifies the tile path only; direct
viewport filter inputs and effects exceeding the tile-work budget remain
separate cases tracked in `cssgaps.md`.

For fixed-header paint cost, inspect `profile` with `--profile` enabled before
and after scrolling or allowing an animation to run. A stored
`backdrop-filter:blur(0)` remains a real computed filter and stacking context,
but must not require a destination snapshot or fixed direct replay by itself.
The `zero_blur_backdrop` tests cover translucent pixel preservation at DPR1/2
and fixed-surface retention when the document behind it changes. Nonzero blur
and blend modes still require the destination-dependent path. This optimization
does not establish general backdrop-root or complex filter-chain conformance.

### Grid-Line Integer Math

Open `examples/html/grid_line_math.html` in the visible cached Chrome pairing;
compare `.grid` using `--sync-viewport`. At 1000px/500px all 14 selected
rectangles/styles match, including negative end lines, balanced division,
numbered named references, invalid-declaration fallback and a variable endpoint.
Query `grid-column-start,grid-column-end,grid-row-start,grid-row-end` explicitly
with `css` or inspect `computed.grid_placement`. CSSOM now serializes calculated
line numbers rather than an empty string. Authored placement shorthand
expansion/reconstruction, priorities and pending variables have separate tests.

Use `grid_line_grammar_` for the ten grammar/application/CSSOM/cache regressions.
The range oracle is important: `span calc(-2)` and `span calc(0)` are accepted
and compute to `span 1`, but raw `span -2`, `calc(0)` and `calc(.1)` line numbers
are invalid.

The expanded `.abc` section isolates named placement. Its 26 selected elements
match the visible Chrome pairing at 1000px and 500px: forward/backward named
spans, occurrence exhaustion, absent names, startward search excluding endward
implicit lines, unanchored/two-span conflicts and both axes. Query grid longhands
and parent-relative rectangles, not just computed numeric legacy projections.
Tests under `grid_named` include warm mutation/resize DPR1/2 pixel checks with
and without tiles, end-only placement in both auto flows, and inherited-track
subgrid bounds. `grid_auto_spans_grow_past_individual_span_limits_without_overlap`
and the named occupancy regression verify that multiple items can extend past
one authored span's limit without truncated buffers, overlaps or failed searches.
The broad `grid` filter passes 337 tests (three ignored). Broader subgrid
auto-placement and implicit prefixes on its independent axis remain open.

The exact `http://localhost/websites/virgingalactic.html` source exposed the
negative-math defect: the heading computed columns `[2,0]` and width70.7px;
it now computes `[2,-2]` and width778.7px at a 1000px viewport. A small heading
height difference and many other full-page mismatches remain. Use the MP4
profiling section below for its independent unsupported POC-type-2 video.

### Table Width Constraints

`examples/html/table_width_constraints.html` (also in Demo) checks auto maxima,
specified minima, conflicting constraints, zero maximum, grid/caption minimum
floors and border-box edges. Launch the cached paired GUI and compare `table`.
Expected outer widths in source order are 80, 120, 120, 0, 140, 120 and 120px.
Set `#auto-max` min-width to 120px in both engines: minimum overrides its 80px
maximum. Inspect width and caption/grid boundaries separately from text pixels.
These cases do not establish full table-layout or caption conformance.
Paired GUI at 1000x916 agrees on all seven table rectangles in both states.
The full comparison still reports unmatched descendants because native tables
lack implicit `tbody` wrappers. Caption readback also distinguishes `center`
from Chrome's `-webkit-center`; both center this fixture's caption text. Do not
report a clean full-tree or pixel comparison from the matching outer rectangles.

### Authored Page-Break CSSOM

`examples/html/page_break_cssom.html` (also in Demo) exercises literal aliases,
important mixed spellings, a pending legacy variable and a mutable modern break.
In the cached paired GUI, compare `.columns,.columns > div`. Set `#mutable`
`page-break-before:always` through `setstyle` and Chrome's `style.setProperty`:
its B box must move from the second column into the first. Setting the legacy
value to empty removes the shared authored declaration. Query computed
`break-before,page-break-before` separately with `css` and `chrome-eval`.
Use Chrome's authored `getPropertyValue`, `getPropertyPriority`, `item` and
`removeProperty` for API reference; native regressions verify the same methods.
The pending legacy source is preserved natively to maintain correct substitution;
exact pending cssText serialization remains a separate gap.
Cached GUI comparison matches all 12 case rectangles before/after assignment
and removal. Native computed values are `page`/`always` for pending and assigned
aliases, then `auto` after removal. CSSOM specifies that removal returns the
pre-removal getter value; Chrome returned empty for a legacy alias despite its
nonempty getter. Native follows the specification, so that API return value is
not claimed to match Chrome. Full DOM/media tests are not implied by this check.

### Continuous Overflow Columns

`examples/html/overflow_columns.html` (also in Demo) covers LTR/RTL overflow
from height limits and explicit breaks. In paired `--cached --chrome` GUI mode,
compare `.columns,.columns > div` with `--sync-viewport`. Each row must place
four 100px-wide items at 110px intervals despite `column-count:2`; the RTL
rows advance left. The container retains its 30px height. Growing an auto-fill
row to 100px must put all four items in its first column. These cases test
distribution of unbreakable items, not splitting or painting a tall fragment.
Paired GUI comparison at 1000x766 matches all 20 container/item rectangles in
both states. Presented captures also show RTL overflow on the left. This does
not establish tall-box splitting or general text/pixel conformance.
The additional maximum/minimum rows verify constraints before distribution:
`#maximum` and `#clamped` retain 30px height with one item per column;
`#minimum` retains 50px with two items per column. `#border-box` retains 50px
including 20px vertical padding, leaving a 30px column budget. Removing the
maximum from the auto-height row must restore sequential single-column flow.
Paired GUI verification at 1000x916 matches all 40 container/item rectangles,
with the maximum applied and removed. Chrome readback confirms heights 30px
for maximum/clamped and 50px for minimum/border-box. This does not verify
single-box splitting or full fragmentation conformance.

### Hidden Programmatic Scroll Offsets

`examples/html/hidden_scroll_offsets.html` (also in Demo) covers block, inline,
columns, flex, grid and positioned inline overflow. Launch the paired GUI with
`--cached --chrome`. Send
`{"cmd":"scroll-request","selector":"#block","left":20,"top":15,"behavior":"instant"}`
and inspect `scroll-metrics` for `.pane`. Scroll requests target the first
matched element: repeat with each case ID, not one `.pane` request for all six.
For the positioned case, use
`left:140,top:100` to reveal the late-positioned rectangle.
Set matching offsets through Chrome's `scrollTo` using `chrome-eval`.
Mutating a pane's margin-left must preserve its valid offsets. Growing its
width/height beyond the content must clamp offsets to zero. Wheel input over a
hidden pane must not change its local offsets; an outer scroller may still chain.
These readbacks exercise final overflow bounds, not font or full pixel parity.
At 180x70, the column case still has different fragmentation: native extents
are 420x180 versus Chrome 600x70. Offset retention in that case is covered by
native regressions, but its vertical scroll range does not yet match Chrome.

### Scrollbar Keyword Grammar

`examples/html/scrollbar_keywords.html` (also in Demo) compares canonical,
reordered, escaped/commented, variable-substituted and invalid-later declarations.
Query `.pane` for `scrollbar-width,scrollbar-gutter`: the first five should all
compute `thin` and `stable both-edges`, while `#auto` computes `auto` for both.
Use the paired GUI and `chrome-eval` for explicit computed-style readback if the
generic comparator omits these properties. Inspect child widths and scroll
metrics separately: platform overlay/classic policy can differ, so matching
keyword values alone does not prove gutter geometry or pixel parity.
The block origin regression should keep `#canonical`'s outer position unchanged
while its child starts one thin-gutter width further right. In the 1000px native
GUI these content origins are x=25 and x=31; an ancestor flex layout must not
translate the child back over the left gutter.

The final row exercises text-only formatting. `#inline-stable` should retain
its outer width while line origins move inward by the left thin gutter.
`#inline-forced` always reserves its vertical scrollbar; `#inline-auto` has a
short first line followed by text that must rewrap on the measured-overflow
retry. Inspect `lines` and `scroll-metrics` as well as element boxes. Changing
the auto pane's contents to a short string must remove the gutter without
changing the box width. Root viewport scrollbars remain overlay-owned and must
not reserve a second width in HTML/body.
The verified GUI has stable line x=31 within a content box beginning at x=25,
168px thin two-sided line width and 170px ordinary single-sided line widths.
Wheel input over `#inline-auto` changes its scrollTop to 30 without changing
layout generation (3) or dirtying styles. The comparator matches the three pane
boxes but reports a separate `br` fragment mismatch; Chrome's overlay client
widths remain 180px, so wrapping/pixels are not identical.

The DOM-break follow-up fixes that misplaced fragment. Query `#inline-break`:
it has one zero-width rectangle at its terminating line's inline end. Changing
the break's own font, padding, border or relative offset must not move it;
changing the enclosing text context's font must update it. Paired GUI readback
verifies these mutations. Raw native/Chrome font heights still differ by 1px;
the comparison tolerance is not proof of exact glyph-metric parity.

### SVG Root Font Context

`examples/html/svg_length_context.html` compares standalone root-rem rectangles
with pixel references and inline rectangles rooted in HTML's 24px font. Query
the two `img` elements separately; their inspected values/geometry agree with
Chrome. Both native row pairs match pixel-for-pixel at device scale 2.
Set `html` font-size to `30px` through `setstyle` and Chrome's style API. Only
the inline relative rectangle should change; standalone images and the fixed
reference remain unchanged. Chrome's `getBBox()` returns `[10,30,70,30]` for
the changed inline rectangle and `[10,24,58,24]` for its fixed reference.
This checks that root-font context participates in retained-raster invalidation.
Chrome screenshot capture resets the synchronized viewport to its physical
height; this fixture has fixed-height geometry, but captures do not establish
general cross-browser pixel parity. The native cache regression also verifies
same-context reuse and changed-root misses without changing SVG source.

### SVG Font-Size Inheritance And Zero

Open `examples/html/svg_font_sizes.html` in the paired GUI. The first row uses
standalone SVG image documents; later rows exercise projected inline SVG,
zero-sized parents with sized descendants, positioned text and text paths.
The percentage/explicit-size and descendant/reference pairs should agree.
At 1000x616, all four native 280x80 row pairs agree pixel-for-pixel. Both empty
zero-size regions match Chrome; the six nonzero text regions each differ by
1,135 pixels, so this is not full text raster parity. Compare `img` separately:
both image elements match inspected properties/geometry. The general `section`
comparison still exposes projected SVG text geometry/display and textPath
tag-case discrepancies. Native tests also exercise malformed-value rejection,
math clamping and preservation of the inherited size across losing declarations.

### Variation Weight Readback And Backend Scope

Use the existing `font_shorthand_reset.html` paired GUI. `#inherit`, `#unset`
and `#inherit-reference` now compute font-weight 700 rather than replacing it
with their wght-axis value 650. Generic comparison still reports UA initial-
family differences, and is not a pixel oracle.

Set `#mutable`'s `font-variation-settings` to `"wght" 400, "wdth" 80, "wght" 650`
through `setstyle` and Chrome's style API, then query computed weight and
variation settings. Both return `400` and `"wdth" 80, "wght" 650`.
The same computed sorting/last-value rule applies to feature tags.
The frame regression
`streaming_variation_weight_updates_used_paint_without_mutating_font_weight`
checks a later rule updates command weight while retaining logical weight and ID.

The scalar backend still treats wght as a backend weight request without full
selected-font axis capabilities. Unsupported static axes, variable axis range
clamping, custom/fractional axes and fallback face selection remain gaps.
Command parity tests verify current integration, not variable-font conformance.

### Font Subproperty Reset And CSSOM

`examples/html/font_shorthand_reset.html` (also in Demo) checks `inherit`,
`unset`, initial reset and a relative-weight live assignment. Query the variant,
stretch, feature and variation longhands explicitly; the generic comparator
does not cover all of them. Nonempty `"kern" 0` and `"wght" 650` readbacks are
important: comparing two empty unsupported readbacks cannot verify inheritance.

Use `{"cmd":"setstyle","selector":"#mutable","prop":"font","value":"bolder calc(12px + 8px)/calc(1 + .5) serif"}`
and the same assignment through Chrome's `style.font`. It computes weight 400
under the fixture's weight-100 parent; CSSOM retains authored `bolder` and
unitless line height 1.5. Invalid assignments must preserve the prior style text.
The comparison still exposes independent variation-weight and UA initial-font
differences; neither is a successful full match. Glyph raster/small-caps gaps
also remain. The rebuilt paired GUI matches all 12 explicit caps/numeric/
features/variations readbacks across inherit, unset and initial. Shared native
tests cover the supported reset-only subproperties
and do not reset independently cascaded font-synthesis settings.

### Atomic Font Shorthand

`examples/html/font_shorthand.html` (also in Demo) pairs invalid line-height,
duplicate-style and trailing-family-comma shorthands with their earlier valid
font references. Separate math/comment rows compare shorthand with explicit
longhands. Open a paired GUI, compare `p` with `--sync-viewport`, and query
`font-size,font-weight,font-style,line-height,font-family,font-stretch`.
The verified 1000x616 GUI matches all 10 inspected paragraphs. Capture presented
pixels too: matching readbacks do not prove small-caps or oblique-angle painting.
Small-caps rendering still differs from Chrome in this fixture.

When changing this authored regression fixture, reload both engines. Native
`navigate` to the same URL need not reload Chrome's already loaded document;
`{"cmd":"chrome-eval","expression":"location.reload()"}` reloads that side.
Wait for loaded state before capturing a presented frame. The frame regression
`streaming_font_shorthand_rejects_partial_updates_and_accepts_complete_math`
tests invalid and valid later styles before document completion with stable IDs.

### Full-Bleed Overflow And Inline Geometry

`examples/html/full_bleed_inline_geometry.html` (also in Demo) isolates
negative-margin full-width bands, relative-plus-transform centering, a
separator after an atomic inline, and the content minimum of an aspect-ratio
figure. Inspect `scroll-metrics` on `html` and send `wheel` with `dx` in both
directions. A fitting band must not pan the viewport; genuinely wide content
must remain scrollable. Use `lines` to compare the separator's `text_x_offset`
and byte-carets against its painted position.

`#negative-inline-host` is 100px wide; its 120px inline-block has -10px side
margins. `inspect` must report a 100px margin rectangle and a 120px painted box;
`scroll-metrics` must report 110px, agreeing with Chrome. Horizontal wheel input
inside the host clamps to 10px without relayout. Compare horizontal values
separately: the earlier failed-image/alt-text fallback in this fixture still
produces a 200px downstream vertical difference between engines.

For Science & Vie, compare the same URL on both sides. `navigate` changes the
native page; send `chrome-sync` before comparison after changing URLs and
confirm that the comparison reports no URL mismatch. The locally saved page
contains a fixed-menu state which overlaps the logo in Chrome too. The live
page at 1280px has real menu overflow in both engines, so a nonzero root
`scrollWidth` alone is not a wheel bug. Test a fitting wider viewport as well.
Fresh cached GUI verification at 1000x866 on the live URL reports a 1000px
root extent in both engines. Horizontal wheel gestures of +200 and -200 over
the content leave native scrollLeft at zero without relayout (generation 7).
This does not close the header-layout differences: the paired `header,nav`
comparison still measures native header height 244.573px versus 230.562px in
Chrome, with a separate inherited 16px vertical offset on the Chrome side.
Inspect those independently rather than treating wheel-range agreement as
layout parity.

### Empty-Alternative Image Failure

`examples/html/broken_images.html` now includes `#empty-failed-auto` and
`#empty-failed-fixed`. Use `image-states` to confirm terminal failure rather
than pending work, then inspect layout rectangles and presented paint. The
automatic height becomes zero without an invented natural aspect ratio; the
fixed CSS box retains 96x48 content dimensions. Native omits its failure icon
for an empty alternative. Read Chrome's values explicitly: it collapses the
width-only case to zero content width too, whereas native still retains 96px.
Fixed border dimensions agree (98x50), but baseline and indicator appearance
remain different. These cases do not verify nonempty alternative-text layout.

### Fragmentation Keywords And Legacy Aliases

`examples/html/multicol_balance.html` now starts with page-only legacy,
column-specific and keep-together cases. Query `#legacy-break,#modern-break,
#typed-group` with `css` for `break-before,page-break-before,break-inside,
page-break-inside`, then use Chrome computed-style readback for the same values.
The legacy case computes modern `page` and legacy `always` without moving B
to another column. The modern case computes `column` and an empty legacy value,
moving B to the second column. The grouped case retains `avoid-column` and an
empty legacy inside value. Compare the three containers and their descendants:
The box-finalization follow-up matches all 30 column elements in the comparator;
the earlier rectangle drift and missing margin gap are corrected. Explicit
readback must show a 24px gap from `#typed-keywords` to `#uneven`.
These checks do not prove glyph/pixel parity, paginated, region or complete
nested fragmentation conformance.

For scroll finalization, set `#typed-keywords` to height 30px, overflow auto,
thin scrollbar width and stable both-edges gutter. Its classic native client
width is 188px with a 90px scroll height; the first child starts 6px inward.
Wheel inside the box changes its scrollTop without changing layout generation
or dirtying style. Setting `#typed-group` to display none reduces scrollHeight
to 30px and resets the obsolete offset to zero. Restore the fixture before
comparing base geometry with Chrome, whose overlay gutter policy differs.

### Font Family Tokens And Loading

`examples/html/font_family_tokens.html` (also in Demo) compares quoted and
escaped comma-bearing names, a plain-name reference, a named `"serif"` face,
generic serif and invalid-declaration preservation. Use a paired release GUI
with `--cached --chrome --profile`, then compare `section` with
`--sync-viewport`. Query `{"cmd":"font-faces"}` as well: matching computed
properties does not prove that a font was requested or decoded. All three
fixture aliases must be available, and the first four samples must display
the same icon glyphs rather than fallback squares.

Query `{"cmd":"css","selector":"#named","props":"font-family,font-size"}`:
the named face serializes as `"serif", monospace`, not generic `serif`.
Capture both presented and Chrome screenshots to check actual pixels. In the
verified 1000x616 content viewport, all 12 compared elements agree and aliases
are loaded; each 240x80 icon region still differs by 793 pixels. This is scoped
token/loading verification, not complete font matching or raster conformance.
The parser cache retains decoded syntax, not database-dependent availability;
entry/logical-byte limits are resource policies, not allocator measurements.
The first-family paint classifier now borrows from that same cache rather than
splitting raw CSS at quotes/commas. Native regressions cover escaped commas and
quotes, comments before quoted names and case-insensitive escaped generics.
The follow-up paired GUI again matches all 12 compared elements, with all three
font aliases available. SVG font diagnostics use the already resolved family;
they do not reinterpret a decoded named family as a generic CSS keyword.

### SVG foreignObject Alpha

`examples/html/svg_foreign_object_alpha.html` (also in Demo) separates an empty
HTML layer, a half-alpha HTML background with an SVG reference, group opacity
with its SVG reference, and an explicit white author background. Open a paired
GUI with `--cached --chrome --profile`, compare `section`, and inspect presented
pixels: matching outer boxes cannot prove alpha composition. The detached HTML
renderer uses the common transparent canvas backing and one renderer for parse,
layout and paint; ordinary top-level page backing is unchanged. Native tests
compare complete pixels against SVG reference shapes and repeat through the
retained foreignObject cache. Live HTML subtree, outer CSS/font inheritance and
events remain separate gaps.
In the verified six-region GUI fixture, five 240x100 regions match Chrome
exactly; the SVG half-alpha reference differs by one channel value within the
colored rectangle. Keep alpha quantization and projected geometry/casing/
opacity readback differences separate from the transparent-backing fix.

### SVG Whitespace And Retained Text

`examples/html/svg_text_whitespace.html` (also in Demo) provides source/reference
pairs for CSS collapse, cross-span collapse, XML preservation, CSS overriding
XML, addressable position-list indices and textPath. Launch the normal visible
browser with `--cached --chrome`, then use `compare` for computed geometry and
`screenshot`/`chrome-screenshot` for actual character placement. Matching computed
values alone cannot prove correct glyph advances or x-list consumption.

The painter prepares one source-mapped text stream and child paint states per
text subtree. Measurement, anchoring, textLength, position lists and textPath
consume that stream. Raw DOM/SVG text remains unchanged. Empty, non-positioning
spans do not interrupt shaping. The raster key tracks computed collapse policy,
explicit inherited-property ownership, kerning and font-feature requests.
The `svg_raster_cache` tests check warm pixel reuse and normal/pre/restoration;
`text_whitespace` checks source mapping and font-backed source/reference pixels.

This is not full SVG text conformance: multiline/inline-size layout, tab-size,
language-dependent segment breaks and normative XML namespace UA rules remain
open in `data/wcdoc/cssgaps.md`. Chrome currently rejects preserve-spaces in CSS
feature queries, so the fixture uses pre for its simple two-space reference;
do not mistake that for proof that the two policies are generally equivalent.

### Inline SVG Font Presentation

`examples/html/svg_font_presentation.html` (also in Demo) compares presentation
attributes with CSS, relative inheritance, author overrides, invalid attributes
and an HTML integration boundary. In the paired GUI, read
`#attrs,#reference,#relative,#override,#html,#invalid` with
`props:font-size,font-family,font-weight,font-style`, then query Chrome's
getComputedStyle. All 24 values agree. The attribute and CSS SVG regions paint
identically within Webcore; Chrome text raster/baseline pixels still differ.
Projected SVG geometry/casing and the detached foreignObject background/font
behavior remain gaps, not successfully matched regions.

`{"cmd":"setattr","selector":"#attrs","name":"font-size","value":"18"}`
changes both readback and presented glyphs without a source serialize/reparse.
Capture presented frames to verify retained-raster invalidation rather than
relying on readbacks alone. Common cascade tests cover negative literal size
rejection, unitless SVG lengths and HTML integration boundaries; a frame test
checks fonts and later CSS overrides before document completion. Numeric
font-weight readback alone is not proof of matching raster weight. The native
SVG painter now carries a numeric FontRequest; inspect resolved face/synthesis
traces and rendered glyphs as well as computed values.

### SVG Text-Path Calibration

`examples/html/svg_text_path_calibration.html` (also in Demo) compares calibrated
numbers/pixels, their absolute reference, percentages and negative offsets.
Open a paired GUI with `--cached --chrome --profile`, compare `section` with
`--sync-viewport`, then capture presented pixels. At 1000x616 the horizontal
placement agrees; text raster/baseline pixels and projected SVG geometry still
differ. The textPath/textpath casing mismatch also prevents confident matching
of those projected children. Do not report full pixel parity from box queries.

Use `{"cmd":"setattr","selector":"#a","name":"pathLength","value":"200"}`
and apply the same mutation with `chrome-eval`: the first text run moves left
from offset 40 to offset 4 without reparsing the SVG source. This uses the
existing retained image invalidation. Positive finite calibration shares the
shape-dash resolver and uses the text path's measured index length without a
second traversal. Zero/extreme calibration and full shaping remain open.

### Adaptive SVG Path Metrics

`examples/html/svg_path_metrics.html` (also in Demo) separates curved text,
loop text, calibrated curves, collinear backtracking, a tiny magnified path
and a straight cubic. Use a paired GUI with `--cached --chrome --profile` and
compare `section`; confirm the same viewport, then inspect presented frames.
Projected SVG geometry and textPath/textpath casing still produce comparison
differences and do not establish pixel parity.

In the verified 1000x616 fixture, adaptive sampling reduces pixel error in
the two text cases and backtracking; the straight case is unchanged. The
calibrated curve is slightly worse by this pixel measure, and tiny calibration
still differs substantially. Keep those gaps open. Independent analytic and
speed-integral tests verify lengths; screenshot similarity is not that oracle.
The relative error policy and depth guard are engine accuracy/safety choices,
not authored CSS defaults. Length-only traversal allocates no sampling index.
`svg_raster` profiler totals include browser chrome's animated W, so do not
attribute every raster call to the six static page SVGs or compare cold/warm
navigation timings as a controlled speedup benchmark.

### SVG Stroke Distances

`examples/html/svg_path_length.html` separates calibrated absolute distances,
their reference, percentage distances, mixed math, basic shapes and zero-length
edge cases. Compare `section`, then inspect the presented and Chrome frames:
the calibrated absolute path and rectangle match exactly. Chrome scales
percentage terms too, unlike the local SVG 2 `paths.html` requirement that
pathLength has no effect on percentages. Do not fit the implementation to
that difference or claim all nine cases match. The zero-positive case remains
an implementation gap. Generic projected SVG-child geometry is still absent.
Live set/remove tests check scalar attributes update the native node through
its DOM element path and invalidate retained pixels without serialization.
In the GUI, `{"cmd":"setattr","selector":"#calibrated","name":"pathLength","value":"100"}`
updates the visible pattern immediately. Apply the same attribute through
`chrome-eval` and capture both: the aligned 100x100 mutation region matches
exactly. This verifies the public mutation route, not merely native parser output.
Calibration uses the shared measurer's allocation-free length-only traversal;
adaptive measurement is documented above; full arc/tangent/raster accuracy
remains open.

`examples/html/svg_stroke_distances.html` (also in Demo) checks presentation
attributes, compiled CSS, font-relative and percentage units, variables,
computed inheritance, reset, odd-list repetition and zero-list solid paint.
Open a GUI pair with `--cached --chrome --profile`. Query `.case` with
`css` and `props:"stroke-dasharray,stroke-dashoffset,font-size,stroke-width"`;
read the same properties through `chrome-eval`. All nine dash/offset/font
readbacks agree in the verified 1000x616 content viewport. The nine aligned
100x100 image regions match exactly in presented/Chrome captures; the native
capture includes 84px of browser chrome at this size.

Generic comparison expands descendants and currently reports zero geometry
for projected path/group boxes. Do not mistake those differences for dash
pixel differences or claim complete SVG geometry support. Streamed-cascade
tests verify later CSS applies before document completion, and retained-raster
tests verify live changes refresh paint. Path-length calibration, text dashes,
full dash-list animation and standalone root-font context remain open.

### Text-Clipped Background Compositing

`examples/html/text_background_compositing.html` covers transparent,
half-transparent and opaque text over a text-clipped gradient, a translucent
solid background, an overflow clip, and translated/rotated text. Compare the
sample IDs (including `#translated,#rotated`) in the
paired GUI, then inspect presented Webcore and Chrome captures: matching
geometry is not proof of paint parity. The background is clipped by glyph
coverage independently of foreground alpha, then the foreground paints over
it. Neither a transparent text color nor an opaque override changes the
background's specified painting area. The pixel regression varies glyph
coverage, parent clip alpha and foreground alpha; ordinary glyph-mask replay
retains its existing fast path. Transformed sampling also has a 1x/2x
regression for translation, rotation and nonuniform scale. This does not close
transformed glyph filtering, decorations/emphasis clipping, nested background layers or the complete
background-clip:text surface.

`examples/html/logical_viewport_late_consumers.html` covers physical and logical
viewport units in border-image widths/outsets and gradient/bitmap mask sizes
and positions. Inspect the eight target IDs at wide and narrow viewports;
`#mask-inherited` freezes its horizontal parent's computed axes while
`#mask-variable` resolves inherited tokens in the vertical element's axes.
For mask-pixel screenshots, match the actual content viewport in both windows:
comparison's temporary emulation ends before a later `chrome-screenshot`.
The masked bitmap deliberately exposes alpha interpolation as well as sizing;
correct target rectangles alone do not establish mask-filter parity.
The default bitmap-mask sampler now filters premultiplied source pixels at
destination pixel centers, sharing the image-rendering policy with image paint.
The 97 mask-filtered regressions pass, including an independent all-pixel
luminance interpolation reference. A visible 1280x868 comparison matches all
eight target geometries and confirms smooth bitmap alpha transitions; border
seam/raster differences remain, so this is not whole-fixture pixel parity.
Reports: `/tmp/logical-mask-filtered-compare.json`,
`/tmp/logical-mask-filtered-native.png`, `/tmp/logical-mask-filtered-chrome.png`.

`examples/html/logical_viewport_context.html` additionally checks the physical
dimensions of vertical sideways text. At 1280x868 and a warm resize to 800x600,
the corrected `#font` geometry matches Chrome. The `#mixed` width discrepancy
remains separately documented against the local container-unit draft; do not
treat comparison output alone as authority to change query-container axes.

### Fragmented Decorations

`examples/html/inline_stacking_text.html` (also in Demo) checks paragraph-owned
text inside inline opacity/stacking contexts. Compare the rows in the
visible Chrome pair, then inspect paint order and presented pixels. Every
owner's background, text, shadow and selection must remain in the same
opacity group, with nested groups isolated and ancestor overflow clipping
preserved. CSS transforms on non-replaced ordinary inline boxes must not be
treated as inline-block transforms merely to make the fixture move. These
cases are an audit surface, not a recorded conformance pass. The final three
rows exercise solid clipped text and fixed/local attachment fallbacks. Their
fill lookup must not record an owner's display list or depend on mask resource
readiness; actual paint must still obey the owner's clipping/effect admission.
Root/body backgrounds transferred to the canvas are not local text fills;
an explicitly styled descendant remains eligible. The resolver regression checks
those cases independently of mask readiness and retained recording.
Fixed/local rows preserve the existing fallback geometry, not a claim of full
attachment or fragmentation parity.

The expanded 20-element GUI comparison matches inspected styles/rectangles.
Presented paint still differs in fixed-attachment gradient phase and shadow
rasterization. Compare actual content viewports: `chrome-eval` can request
`window.resizeTo(outerWidth, outerHeight + targetHeight - innerHeight)`, but
resize is asynchronous, so query `innerWidth/innerHeight` again before capture.
Native `presented:true` includes browser chrome above the content viewport.

`examples/html/canvas_text_background.html` (also in Demo) isolates body-to-canvas
propagation with transparent foreground text. The canvas remains a full-page
gradient; only the explicitly styled `#local` descendant should acquire a text
fill. `#inherited` must not get a duplicate body-background fill. Inspect paint
scopes and presented pixels as well as computed style: body CSSOM still reports
the specified background even though its used local background is initial.

Fragmented decoration checks live in `examples/html/fragment_decorations.html`
(also listed in Demo). In a visible paired GUI, inspect the span IDs and
their client rectangles, not just each span's union bounding box. The fixture
separates sliced/cloned padding and borders, text-clipped linear/radial
backgrounds, RTL, and length-based stops. `clone` must reserve decoration space
at every line break; sliced gradient stops resolve against the joined virtual
strip, not independently against each visible line. Geometry comparison alone
does not verify gradient phase or border seams. These cases are under
implementation and are not a recorded parity checkpoint yet.

Use `{"cmd":"client-rects","selector":"#slice-box,#clone-box,#slice-text,#clone-text"}`
for native fragment geometry. The paired Chrome equivalent is
`{"cmd":"chrome-eval","expression":"JSON.stringify(Array.from(document.querySelectorAll('#slice-box,#clone-box,#slice-text,#clone-text'),n=>({id:n.id,rects:Array.from(n.getClientRects(),r=>r.toJSON())})))"}`.
Capture both presented surfaces separately to inspect glyph clipping and the
gradient's continuation between lines.

The fixture also includes `#asymmetric-clone`, `#nested-clone`, `#nested-inner`,
`#float-clone` and `#rtl-asymmetric-clone`. These separate asymmetric physical
edges, nested continuations across a forced break, float-reduced line width and
an atomic inline. Compare each fragment, not just its union: every cloned
fragment must include both physical padding/border edges without spilling past
the line's available width. Sliced continuations must omit their missing edge
and its corner radii. The fresh paired GUI checkpoint matches 15 identities but
reports three geometry differences: `#clone-box`, `#asymmetric-clone` and
`#float-clone`. In the last case native CSSOM returns five fragments around the
atomic inline rather than Chrome's two, and presented borders overlap. Keep
that canonical-layout defect distinct from cold/warm reuse parity.
Evidence: `/tmp/clone-continuation-after-compare.json` and
`/tmp/clone-continuation-after-{native,chrome}.png`; lower cases also have
`/tmp/clone-continuation-after-bottom-{native,chrome}.png`. Native presentation
includes browser chrome; the captures are not a pixel-equality oracle.

### Explicit Gradient Interpolation

`examples/html/gradient_interpolation_spaces.html` separates explicit sRGB,
linear sRGB, Lab/Oklab and the four polar spaces, including hue direction,
transition hints, radial/conic geometry and partial alpha. Compare `.case` in
the paired GUI, query `background-image` explicitly, and inspect presented
captures: geometry comparison alone does not verify gradient pixels. With
`--profile`, `gradient_interpolation_prepare` reports typed-curve sampling during
display-list construction. It is included in display-list time, not an
additional raster operation. Endpoint conversion happens once per segment;
ordinary and explicit sRGB gradients reuse the existing paint path. This does
not establish wide-gamut source precision or all interpolation-space conformance.
The fixture also distinguishes one-stop solid paint from a same-color,
two-position longer-hue sweep, and includes XYZ D50/D65 (the latter authored
with the xyz alias). XYZ interpolation uses equivalent linear-sRGB coordinates
because the conversion and white-point adaptation matrices are linear.
Keep computed values and pixels separate: the 20% Oklab hint currently differs
from Chrome near its start even though the spec's exponential halfway-color
reference checks pass. Do not infer pixel parity from matching box rectangles.
It also covers display-p3, display-p3-linear, a98-rgb, prophoto-rgb and rec2020.
Query `#p3,#p3linear,#a98,#prophoto,#rec2020` explicitly for background-image;
the side-keyword/degree representation may differ while the method agrees.
The local CSS Color 4 spec defines Rec.2020 with gamma 2.40 (BT.1886).
Fixed-vector tests use that conversion, not a fitted browser pixel curve.
Current captures differ by up to 2-5 channel steps in these modes, so matching
geometry and method readback do not establish continuous shader precision.

### Gradient Descriptor Tokens And Math

`examples/html/gradient_function_tokens.html` includes unitless-zero and math
angles, escaped side/radial/conic keywords and colors, mixed angle/percentage
stops, contextual circle radii and invalid-declaration fallbacks. Compare `.case`
with `--sync-viewport`, then capture presented Webcore and Chrome frames. Query
`#zero-angle,#math-angle,#radial-invalid` with `props:"background-image"`: the
linear angles must be 0deg, 45deg and the retained 90deg fallback. Query
`#conic-math,#conic-escaped,#conic-percent,#conic-mixed-units,#conic-hint,#conic-two-position`
separately: mixed math retains degree stops (72deg/270deg), while pure percentage
math retains percentages (20%/75%). Hints and two-position stops retain their
types, and default conic geometry is omitted. These six readbacks agree with
Chrome. Generic comparison does not establish image-string or pixel equality;
query `background-image` explicitly and inspect presented captures. Angular math is
context-independent; context-dependent scalar angles remain a separate gap.

`math_integer_literals.html` checks supported-range clamping and invalid suffix
fallbacks. Read `order,z-index` for `.case`: positive/huge/inline literals clamp
to 2147483647, negative to -2147483648, and the exact near-limit case stays
2147483646. Decimal/exponent/junk forms keep 7. Chrome's large order strings use
scientific notation, so inspect exact z-index values separately. After a debug
`navigate`, call `chrome-sync` before comparing; confirm both reported URLs match.

### Transform Origin Depth

`examples/html/origin_value_tokens.html` includes `#depth` with a signed
mixed-unit z origin. Compare `.sample` using `--sync-viewport`, and query
`img[id]` with `css` and `props:"transform-origin,width,height"`. The depth
case must read `92px 0px -16px`; its ordinary 2D rotation remains the same as
`#math`. The origin percentages use the untransformed box, not the rotated
client rectangle. This verifies stored/read-back depth, not 3D projection.
Query `#perspective-math,#perspective-four` with `props:"perspective-origin"`
as well: the values must be resolved pixels rather than authored keywords or
expressions. Static origins are shared parsed declaration values; explicit
inheritance still resolves against the receiving element's dimensions.

The same fixture now includes paused, negative-delay midpoint animations.
Query `#animated-origin` with `props:"transform-origin"`: its 180-by-100px box
and 40px font give `155px 25px 20px`. Query `#animated-perspective` with
`props:"perspective-origin"`: its 306-by-186px border box gives `148px 83px`.
Use Chrome `getComputedStyle` through `chrome-eval` for the same properties;
the paused samples do not depend on request timing. These cover contextual
interpolation/readback, not full 3D projection or sustained frame-rate claims.

### SVG Filter Definition Colors

`examples/html/svg_filter_graph.html` includes CSS flood-color/flood-opacity,
multiplied color alpha, definition currentColor, explicit inheritance and CSS
drop-shadow color. Scroll to the second grid and hover `#live-filter` to repaint
the existing SVG with teal, half-opacity flood pixels. Query `#live-flood` with
`css` and `props:"flood-color,flood-opacity,color"`; the initial presentation
attribute must read blue, and hover must read rgb(8, 127, 140) with opacity 0.5.
Use presented screenshots to verify compositing, not only computed properties.
The paired comparison still has SVG descendant case/geometry limitations;
matching CSSOM values is not proof of full filter color-space conformance.

### Outline Components And Contextual Lengths

`examples/html/outline_shorthand.html` separates shorthand reset, omitted
components, relative/mixed-unit lengths, negative offsets and invalid duplicate
widths. Open the fixture in the paired GUI and compare `.sample` with
`--sync-viewport`. Read `outline-width,outline-offset,outline-style,outline-color`
before inspecting presented pixels: outlines do not affect box layout or
scrollable overflow. Hover `#hover` to exercise retained paint and transitions
of contextual outline lengths/currentColor without changing page geometry.
Automatic outlines and exact patterned/rounded paint remain separate gaps.

### Canvas Background Propagation

`examples/html/canvas_background_propagation.html` separates the root/body
CSS boxes from canvas paint. Inspect `html,body,h1,p` in a paired GUI and
compare presented pixels: the body's gradient paints only once, its translucent
color covers the canvas over the host surface, and the body's border stays
local. Background positioning still uses the root box, not the canvas size.
This fixture uses an explicit gradient size so it does not hide the remaining
root CSS-box height expansion in layout. Computed-style comparison alone
cannot verify alpha compositing or canvas coverage.

`canvas_background_containment.html` applies `contain:style` from the initial
stylesheet instead of toggling it later. Compare it separately: its body
background stays local and the canvas outside is white. In the paired test,
Chrome temporarily lost local body paint after a live containment toggle,
despite retaining the same computed background; a fresh static navigation
painted it correctly. Do not treat matching computed styles alone as pixel
verification of such a toggle.

### CSSOM Viewport And Local Scroll Metrics

`examples/html/quirks_body_filling.html` deliberately has no doctype. Compare
`body,h1,p`: the body uses the parent's content-box block size minus its
margins as a minimum border-box size. Its internal computed CSS height stays
auto; CSSOM resolved-value readback can report the used pixel height. The
root's actual CSS rectangle still has a known post-layout expansion, so do
not interpret the body fixture as verification of root rectangle sizing.

`examples/html/viewport_sticky_scrollports.html` separates normal and deferred
sticky elements from a genuine local overflow box. Scroll the page to Y=100:
the first two boxes stay at viewport Y=20 and Y=70. Compare `#normal,#deferred`
after matching actual viewport/scroll offsets. Then scroll `#local` independently
to check that local sticky positioning still uses its own scrollport. Public
client rectangles and pointer hits must agree with the presented paint; equal
CSS `top` values alone are not proof of agreement.

`examples/html/cssom_scroll_metrics.html` and
`cssom_scroll_metrics_quirks.html` isolate standards and quirks ownership.
Use `scroll-metrics` with `selector:"html,body,.local"` to read the public
CSSOM metrics without forcing layout or a redraw. The result includes the
committed layout generation and whether styles are dirty; dirty geometry is
not a claim about the next frame.

In standards mode the root's client size is the viewport, not its expanded
document box. In quirks mode the body's client size is the viewport; its
scrolling metrics depend on whether the body is potentially scrollable.
Ordinary `.local` metrics still describe its own scrolling box. Send
`scroll-request` to the root in standards mode or the body in quirks mode
to exercise the shared viewport scheduler, then read metrics again.

The equivalent Chrome readback is:
`Array.from(document.querySelectorAll('html,body,.local'),e=>({tag:e.tagName,clientWidth:e.clientWidth,clientHeight:e.clientHeight,scrollWidth:e.scrollWidth,scrollHeight:e.scrollHeight,scrollLeft:e.scrollLeft,scrollTop:e.scrollTop}))`.
Match both actual content viewports first; temporary comparison emulation
does not persist for a later `chrome-eval` session. These metrics do not
substitute for inspecting painted clipping and scrollbars.

To check paint-time clamping, widen this fixture's `main` beyond the viewport,
send a root (standards) or body (quirks) request with `left:50,top:100`, let the
GUI present, then re-read `scroll-metrics` and `viewport`. The offsets must
survive painting; readback before paint alone can miss a renderer reset.
`cssom_viewport_element_scroll_survives_paint_and_wakes_smooth_frames` guards
this in both modes, without relayout, and checks smooth request scheduling and
cancellation. `programmatic_scroll_reuses_retained_pixels_without_relayout`
separately guards ordinary local-scroll reuse. These tests are not FPS or
whole-page speedup benchmarks.

### Wheel Gestures And Carousel Snapping

`grid_positioned_scroll_extents.html` exercises responsive grid image bounds
and genuine local positioned overflow. Resize the actual GUI from a wide
viewport to a narrow one and back, then inspect `html,body,#responsive,#local`
with `scroll-metrics`. The page and responsive grid must retain viewport width;
the local grid must retain its 700px content range inside the 240px scrollport.
Use horizontal `wheel` input both outside and inside the local scrollport.
Grid overflow must be published after positioned children receive their final
geometry, not from a preceding layout's child bounds. Ubuntu's cached home page
exposed this stale-extent defect at 600px after a wide-to-narrow resize.

For `https://www.sky.com/`, use a cached paired GUI and inspect the horizontal
Sky Entertainment scroller, then send `scroll` with positive `dx` while the
pointer is over a card. Read both the element's `scrollLeft` and the document
viewport offset: the carousel must consume the movement without panning HTML
as a nested box. `scroll-request` is an absolute CSSOM request, not a wheel
gesture, and intentionally uses different snap selection.
Wheel deltas update offsets immediately. The browser-owned scroll task waits
for a quiet input interval before smooth snap settlement; no demo-side timer
is required. Tests `wheel_snap_gesture_accumulates_without_chaining_and_settles_on_browser_clock`,
`wheel_snap_reversal_and_absolute_scroll_cancel_previous_intent` and
`oversized_snap_areas_allow_panning_but_keep_nested_snap_positions` exercise
deterministic timing and snap selection. The frame regression
`wheel_snap_settlement_uses_paint_only_browser_frames` checks that settlement
uses paint updates without changing the layout generation.

### Sky News Header Background And Alignment

`examples/html/scroll_transform_extents.html` (listed in Demo) isolates
transformed overflow. Compare each `.port`'s `scrollWidth`, not just its border
rectangle. Translation and enlargement extend the range; shrinking a normal-flow
box retains its flow contribution, whereas an absolutely positioned box uses
its projected bounds. The centred pseudo-element case must not pan the viewport.
Use `tree` on its parent to inspect generated boxes, which are not ordinary DOM
elements in the comparison snapshots.

`viewport_transform_extents.html` isolates the corresponding document-height
case. Chrome's document height is 1200px: the centred hit area stays within
the final page edge. Compare `viewport.doc_height` and the root's retained
`computed` scroll height, not only the root border box, which layout expands
to the final document/viewport size. The collapse regression also checks that
this expanded border box cannot retain an obsolete scroll range.

`scroll_snap_far_extent.html` checks that a distant absolutely positioned box
still contributes its real 5100px document extent. Mandatory snapping reaches
the clamped end (`5100 - innerHeight` in Chrome), rather than excluding the box
with a distance heuristic. Overflow clipping is tested separately by
`viewport_rejects_snap_area_invisible_after_scroll_clamp`.

`examples/html/viewport_backgrounds.html` (also listed in Demo) covers the same
viewport-dependent math for layered gradients, background shorthand and a
gradient mask. Compare `.sample`, then inspect presented screenshots. Remember
that `--sync-viewport` emulation ends with the comparison CDP session; a later
`chrome-screenshot` uses Chrome's physical viewport again. For screenshot checks
of `vh` paint, match the native content height to Chrome's `innerHeight` using
`native-window`, accounting for the native toolbar, then compare without
emulation. Matching element rectangles alone does not validate background or
mask pixels. The focused bitmap/gradient background and mask viewport tests
check emitted size and position separately.

For `https://news.sky.com/`, compare `.ui-news-header-body`,
`.ui-news-header-watch-live` and the first `.ui-story-media` in a cached paired
GUI. At 1280px the Watch Live border starts around y=132.3px and the logo
around y=134.0px in document coordinates; a presented native screenshot also
includes the browser toolbar. Read `paint-dump` for background image positions,
not only computed CSS: viewport-dependent background math previously read
correctly through CSSOM but painted with zero viewport dimensions. The leading
header background now starts at x=258px; two additional copies remain offscreen.
`background_image_math_uses_viewport_for_primary_and_additional_layers` covers
the shared bitmap background size/position path. If live Chrome receives an
anti-bot challenge, use the unchanged cached-document comparison described
below; do not treat an empty Chrome snapshot as a passing comparison.

### Document Base And SVG Sprite Targets

For missing styles, inspect `stylesheet-slots` before changing CSS matching.
Compare its `base_url` and linked URLs with Chrome `document.baseURI` and
`document.styleSheets`. ICANN's Arabic announcements use `<base href="/">`:
`styles-4EFUO43W.css` belongs at the site root, not beside the announcement URL.
Streaming discovery publishes the accepted base before subsequent resource
hints; buffered resource hooks observe the same parser-owned base. Navigation
keeps the original page URL. `cargo test --lib document_base` covers split
input, first-base precedence, rejected schemes, inert content and hooks.

For downloaded but empty icons, inspect `image-states` and the computed
`background-image` in both engines. A URL ending in `#custom/facebook.svg`
may select a nested SVG through `svg:target`, not crop a bitmap or reference
an external `<use>`. The fragment belongs to the SVG image document and must
remain separate for each decoded-cache URL. `cargo test --lib svg_image_fragments`
covers target selectors, percent-encoded fragments and independent sprite views.
Use presented screenshots to verify pixels; geometry comparison alone cannot
prove the icon painted.

### Shopify Token Boundaries And Flex Image Minima

Open `http://localhost/websites/shopify.html` with `--cached --chrome --profile`.
Inspect the skip link `a[href="#main"]` and translated navigation panels: the
link should be offscreen until focused and the closed panels must not cover the
hero. The minified variables require preserved token boundaries, not text
concatenation or whitespace-only parsing. `individual_transforms_keep_substituted_token_boundaries`
checks the same behavior before EOF and after a later variable update.
For the wide background band, compare `img[src*="2cbd53cb"]`; read CSS width,
height and overflow and use `image-states` to distinguish decoded bitmap sizes
from layout dimensions. At 1280px the image measures about 1934px by 440px in
both engines; its remaining vertical offset is not fixed. The image's
`overflow:clip` automatic flex minimum must preserve its ratio-derived width;
hidden overflow or an explicit zero minimum can shrink it. The regression
`clipped_replaced_flex_items_keep_content_based_auto_minimum` tests both flex axes.
This is not a whole-page parity or performance benchmark.

To locate the remaining vertical drift, compare `[role=tablist]` immediately
after the hero, then `main > section:nth-of-type(2)`. At a 1280px CSS viewport
the category text currently takes four lines versus Chrome's three despite
equal width/font-size/line-height. Inspect `font-info` for selected versus
shaped faces; the selected face alone does not prove the letters use that face.
For actual page shaping use the existing opt-in
`WEBCORE_PROFILE_TEXT_GLYPHS='Devenez'` trace on a fresh GUI process. The
`font-info` endpoint reconstructs diagnostic runs rather than reporting retained
paint runs, so verify those separately. No page-specific offset should hide a
font-selection or line-breaking discrepancy.

### CSS Ratio Values

`examples/html/aspect_ratio_values.html` (Aspect Ratio Computed Values in Demo)
exposes ratio pairs, optional `auto`, omitted denominators, typed math and zero
components. Inspect `.sample` with the `css` command using
`"props":"aspect-ratio,width,height,background-color"`, and compare against
Chrome `getComputedStyle`. The auto image must use its natural 240/160 ratio;
the non-auto image must retain its specified 80/80 ratio. The escaped auto box
is blue only when the trailing-auto `@supports` query succeeds. Tests
`aspect_ratio_cssom_preserves_computed_components_and_auto`,
`aspect_ratio_cssom_survives_compiled_inline_variable_and_inherit_paths` and
`aspect_ratio_grammar_is_shared_by_declarations_and_supports` cover these paths.
Natural-ratio layout and computed ratio readback are distinct: a natural 3:2
image can still correctly report its specified fallback as `auto 80 / 80`.

### CSS Timing Tokens

`examples/html/easing_boundaries.html` (Discontinuous Easing Boundaries in
Demo) pauses animations at exact before/active/after phases. Compare `.sample`
and inspect `opacity` separately in both engines. It covers delayed step-start,
reversed and fractional step endings, and repeated first `linear()` inputs.
No sleeps or click timing are needed. The focused tests are
`discontinuous_easing_uses_before_flag_only_at_its_specified_boundaries` and
`animation_fill_separates_delay_endpoints_from_keyframe_easing`.
CSS keyframe easing is distinct from effect-level easing and its before flag.
The local CSS Animations 1 text excludes timing-function application during
delay; the tested Chrome build instead applies repeated-start linear easing
there. Keep that disagreement visible rather than applying the effect-level
flag wholesale to reversed CSS keyframes.
The generic `compare` snapshot currently reads base opacity, not animated
overrides. For this fixture verify the `css` command's `opacity` readback
against Chrome `getComputedStyle`, then use presented captures for paint.
The three `#bezier-flat-*` samples test the cubic solver at a nearly flat
start tangent and at exact cube-root midpoints. Compare computed `opacity`,
not only geometry. Out-of-range tangent extrapolation and a separately
bisected numerical reference are checked by `cubic_easing_extrapolates_using_normative_endpoint_tangents`
and `cubic_easing_flat_tangents_retain_precise_monotonic_progress`.
`animation_active_progress_does_not_snap_near_start_or_iteration_boundaries`
checks active modulo progress separately from final filled endpoints in all
four animation directions. The near-zero sample should stay near opacity
0.01, not jump to 1; the tested Chrome build approximates it as 0.0102461.
The paused `#iteration-start` and `#iteration-reverse` cases should report
opacity 0 and 1 respectively at the exact start of their second iteration.

`examples/html/time_units.html` (CSS Timing Tokens in Demo) covers escaped and
uppercase time units, whole-list rejection, negative/calculated delays, clamped
calculated durations, custom-property substitution and escaped-unit `@supports`.
The `#easing-omitted`, `#easing-expanded` and `#easing-fixed` cases also exercise
linear easing readback from shorthand expansion. Inspect both authored inline
style properties and computed timing functions: omitted percentages must not
be invented, two-position points expand, and explicit decreasing inputs are
fixed up. The focused regression is
`linear_easing_cssom_preserves_omitted_inputs_and_expands_double_positions`.
The tested Chrome build emits canonical percentages even for omitted inputs
in both inline and computed readback. Webcore follows the local Easing 2
serialization algorithm, which preserves that omission; distinguish this
readback difference from curve evaluation or layout regressions.
Run cached GUI/Chrome and compare `.case` with `--sync-viewport`. Read `css` with
`props: "transition-duration,transition-delay,animation-duration,animation-delay"`
and compare Chrome `getComputedStyle` via `chrome-eval`; normalize seconds and
milliseconds before comparing values. Six fixture elements match geometrically,
and their four timing longhands agree after normalization. Four further cases
cover shorthand keyword assignment, a disabled first animation slot, atomic
invalid-list rejection, and escaped/uppercase components. The expanded ten-case
geometry comparison matches; compare all eight Animations 1 longhands explicitly.
Four additional easing cases bring the fixture to fourteen elements. Query
`animation-timing-function,transition-timing-function` on `[id^=easing-]`.
`#easing-canonical` must read back
`linear(0 0%, 0.5 25%, 0.5 50%, 1 100%)` in both engines; bare input numbers
without percent signs are invalid serialization. `#easing-invalid` keeps the
earlier `ease-in, linear` list. Calculated Bezier and escaped step functions
agree semantically even if Chrome omits the default jump-end term.
The tested Chrome build rejects `#easing-linear`'s percentage-first syntax;
the local Easing 2 grammar uses `&&`, so this interoperability difference is
not a geometry failure and should not be concealed by changing the validator.
Fourteen-box GUI comparison matches, but this fixture has no actual keyframes
and does not measure animation frame rate.
Composition resets to one initial `replace` value, following the CSSWG reset-only
resolution; the tested Chrome build instead preserves an earlier composition
value. Do not report full shorthand interoperability from geometry alone.
No named keyframes
are defined, so this is parser/cascade coverage, not an animation-frame benchmark.
`streamed_timing_lists_preserve_valid_cascade_values` verifies later rules update
an existing element before EOF without invalid timing lists replacing valid ones.

### Direct Counter Overrides

`examples/html/counter_overrides.html` (Direct Counter Overrides in Demo) targets
direct Roman, alias and script-digit types, normative kana suffixes and explicit
`::marker` content. At a viewport of at least 700px the first three marker bodies
should be X, Y and Z with their authored wrappers. Below 700px they should revert
to IX, a and Arabic-indic 2. Resize wide/narrow/wide and compare `.case` using
`--sync-viewport`; explicit marker content should remain `!` throughout.
`streamed_direct_predefined_override_updates_clean_list_items` checks a later
rule updating an already-laid-out item before EOF. The expanded fixture also has
a Hebrew marker: its letters, period and separating space must paint once.
`retained_inside_markers_are_not_painted_again_as_children` verifies single paint,
and `explicit_marker_replay_preserves_unchanged_style_allocation` checks that
unchanged explicit marker content does not allocate a replacement style.
GUI comparisons match 12 elements at 900px and 500px, but wide Chrome keeps the
original lower-latin alias rather than following the lower-alpha override.
This is not pixel parity. Compare restores Chrome's viewport afterward; separate
chrome-screenshot commands therefore do not prove a narrow synchronized capture.
The logical-resize native screenshot also has a pending heading-clipping issue.

### Predefined Counter Inheritance

`examples/html/counter_predefined.html` (Predefined Counter Inheritance in Demo)
checks Roman/additive bases and range fallback, uppercase alphabetic aliases,
inherited padding, CJK fixed fallback and a standard symbolic base. Compare
`.case` with `--sync-viewport`: 13 elements match. Inspect screenshots separately:
marker bodies are CMXLIV, 4000, AA, 01, CJK digits for 13 and a bullet; generated
text is IX. `streamed_predefined_counter_base_override_updates_before_eof`
verifies a streamed author rule replacing the Roman base. The catalogue parses
once with UA initialization, not on navigation or repaint. Complex algorithms
and inherited directional disclosure glyphs are not covered by this fixture.

### Counter Inheritance

`examples/html/counter_inheritance.html` (Counter Inheritance in Demo) exercises
chains entering cycles, each cycle member's own descriptors, self-cycles,
undefined bases and explicit decimal inheritance. Compare `.case` with
`--sync-viewport`: 13 elements match. Inspect screenshots too: the six markers
are `[12]`, `[12]`, `{0012}`, `<-01>`, `(002)` and `2)`; generated text is `12`.
`streamed_counter_extends_cycle_replacement_updates_before_eof` verifies that
a later counter-style rule replaces the cyclic definition before HTML completes.
This fixture does not verify inheritance of every predefined counter style.

### Counter Padding

`examples/html/counter_padding.html` (Counter Padding in Demo) verifies
grapheme-based padding and negative-sign participation. Compare `.case` with
`--sync-viewport`: nine elements match. Inspect native and Chrome screenshots
too: expected marker bodies include `-01`, `(1)`, `000` followed by e plus its
combining accent, and an accented negative sign followed by `01`. The final
generated counter is `(1)`, without the list marker's prefix/suffix.
`counter_padding_counts_graphemes_and_negative_symbols` also checks inherited
descriptors and the separate bounded-output fallback.

### Counter Representation Limits

`examples/html/counter_limits.html` is also registered in Demo. Run the GUI
browser with `--cached --chrome` and compare `.case` with `--sync-viewport`:
11 elements match styles and geometry. Inspect both screenshots as well:
Chrome retains counter strings longer than 60 codepoints, while webcore uses
the fallback permitted by CSS Counter Styles beyond that threshold. The native
overflow cases show decimal 7, -3 and 14; exact-boundary cases retain their symbols.
Generated counter content must be inspected in the materialized `::before`
child after layout, not just the owner's pre-layout `before_content` field.
`streamed_counter_symbols_apply_bounded_fallback_before_html_completion`
checks replacement by a later inline stylesheet before HTML finishes, for
both the marker and the materialized generated counter.
The fixture does not yet cover anonymous `symbols()` or image counter symbols.

### Sizing Keyword And Dimension Regression

`examples/html/dimension_units.html` covers literal escaped units plus escaped
auto margins, intrinsic sizing keywords, sizing variables and feature queries.
Compare `.case` with `--sync-viewport`: 15 elements match identities, with one
width difference in `#fit-function`. Chrome reports both literal and escaped
`fit-content(200px)` unsupported for width; webcore follows the local CSS Sizing 4
function definition, so do not report that as full comparison parity. Query
width/margin/padding on the other added cases to verify their resolved values.
`sizing_length_keywords_and_functions_use_shared_css_tokens` checks cached and
applied values, supports, invalid preservation, padding's auto rejection and
safe rejection of 4,096 nested sizing wrappers.

Three property-grammar cases bring `.case` to 18 elements, still with only the
documented fit-content interoperability difference. Read `width,max-width` on
`#sizing-rule,#maximum-rule,#unitless-rule`: widths are 220px, 100px and 240px,
respectively, matching Chrome. These verify invalid important declarations do
not replace the prior values. The twelve-property sizing grammar regression
covers physical/logical raw, compiled and supports paths; the cascade regression
also verifies invalid variables use initial values and vertical logical mapping.

`#range-check` brings the fixture to 19 compared elements. Read width/min-width/
max-width: 90px/0px/90px agree with Chrome. Scroll to the last case for presented
pixel inspection. `sizing_computed_ranges_clamp_final_results_without_changing_offsets`
checks final-result clamping, deferred percentage expressions and preservation
of negative margin/inset readback through the common computed sizing serializer.

### Border Image Math Regression

`examples/html/border_image_math.html` (also **Border Image Math** in Demo)
covers number/length/percentage calculations, numeric outsets, font-relative
minimums, negative math clamping and shorthand components. Run the GUI browser
with `--cached --chrome` and compare `.case` with `--sync-viewport`; all 14
inspected elements match. Use `css` with
`props: "border-image-slice,border-image-width,border-image-outset,border-image-repeat"`
and Chrome's `getComputedStyle` through `chrome-eval` for explicit typed readbacks.
All seven cases agree. Inspect presented and Chrome screenshots separately:
element comparison does not prove border-image pixels.

`cargo test --lib border_image` covers parsing, feature queries, CSSOM and paint
geometry. `streamed_border_image_math_updates_before_html_completion` verifies
later CSS updates before EOF and rejection of an invalid subsequent declaration.
Each authored side is parsed once before four-side expansion. This fixture
also includes linear, radial, conic, repeating, currentColor/auto and filled-center
gradient sources; the expanded `.case` comparison matches 26 inspected elements.
The common nine-slice command now retains vector gradient descriptors rather than
sampled-color strips. `gradient_border_image_uses_nine_slices_and_keeps_the_center_empty`
and the separator-pixel regression check actual paint, not only command presence.
`streamed_gradient_border_image_reuses_paint_until_the_source_changes` checks
pre-EOF paint, idle/scroll display-list reuse and replacement by later streamed CSS.
Chrome's repeat case was absent and a later Chrome capture became blank; its
auto-width border also differs from the local spec's no-natural-dimension fallback.
Do not call that complete pixel parity. Broader image-function/natural-size
conformance remains open. No live-page performance improvement is claimed.

`#fractional-raster` adds a 25% slice of a six-pixel source. The full `.case`
comparison now matches 28 inspected elements. Raster replay borrows the original
buffer rather than allocating cropped tiles and preserves fractional source
coordinates. `raster_border_image_patch_keeps_fractional_source_coordinates`
checks a known pixel boundary; `raster_border_image_patch_matches_integer_crop_under_transforms_and_clip`
checks byte-for-byte integer-crop equivalence under scale, rotation, translation
and clipping. Filtering stays nearest-neighbor, as before; this is not full
image-rendering or interpolation conformance.

To profile retained scrolling, launch this fixture with `--profile`, reset the
`profile` window after loading, then scroll down/up/down and read `profile` before
taking screenshots. A debug GUI run at 900x938 measured three warm scroll paints
at 27.278ms total / 9.915ms max with no tile rerasterization. The first cold-tile
scroll was 103.444ms, including substantial text raster work. Report cold and warm
samples separately; these measurements do not establish release FPS or a
before/after page speedup. Chrome again omitted several scrolled border images,
so keep the screenshot comparison qualified.

`#source-list` checks invalid single-image lists and the matching `@supports`
rejection. `#source-one-stop` checks CSS Images 4 single-stop gradients (valid,
not a malformed two-stop gradient). The full `.case` comparison now matches 32
inspected elements. `border_image_source_uses_single_checked_image_grammar`
covers URLs/escapes, image-set syntax, invalid source/shorthand preservation and
recoverable unquoted-URL EOF; the rule/inline/variable regression distinguishes
ignored invalid literals from invalid-at-computed-value-time substitution.
The streaming regression now checks an invalid later source too.
`single_stop_gradients_paint_solid_color_for_all_gradient_kinds` verifies all six
kinds with positioned stops, fractional alpha and 1x/2x pixel checks.

`paint-dump` includes `kind: "border-image"` in both standalone and embedded
inspection. Entries expose `widths`, `slices`, `repeat_x_mode`, `repeat_y_mode`
(0 stretch, 1 repeat, 2 space, 3 round), `fill_center`, and a `source` object.
Raster sources reuse the image statistics fields; gradient sources include
width/height, type, angle/direction, radial center/radii and `resolved_stops`.
Query recorded paint coordinates: ordinary flow entries use document space,
not an automatically scroll-adjusted viewport rectangle. For this fixture,
`{"cmd":"paint-dump","x":40,"y":940,"w":568,"h":132,"limit":15}`
inspects the repeating and auto-width sources and confirms `fill_center:false`.
The raster-source serializer regression checks valid JSON and fractional slices.

Border-image computed source/shorthand readback now shares the ordinary image
serializer and the retained parsed gradient used by painting. Query
`#gradient-auto,#linear,#source-one-stop` with `props:"border-image-source"` to
check currentColor resolution and singleton colors against Chrome. The common
serializer currently returns `90deg` for `to right`; equivalent geometry is not
exact serialization parity. The retention/readback regression also checks direct
embedder field edits cannot accidentally reuse stale gradient metadata.

`#escaped-none` adds a CSS identifier-escape source reset. The full `.case`
comparison now matches 34 elements. Query its `border-image-source,background-image`
and compare Chrome readback: both are `none`, with the ordinary teal border and
white background visible after scrolling. `escaped_none_image_keyword_uses_shared_tokens_and_clears_retained_source`
also covers mask sources, CRLF terminators, feature queries and invalid split tokens.

`#escaped-components` adds escaped fill/auto/repeat shorthand components. The full
`.case` comparison now matches 36 elements. Query its slice/width/outset/repeat
longhands and compare Chrome: `20 fill`, `auto`, `0`, `round stretch` agree.
The component-keyword regression covers longhands, shorthand, feature queries,
duplicate fill and extra repeats, invalid function/split tokens and auto outsets.

### List Shorthand Regression

`examples/html/list_shorthand.html` (also **List Shorthand Grammar** in Demo)
covers `none` before/after the type, conflicting declarations, omitted-longhand
resets and escaped keywords. Compare
`#before,#after,#invalid,#reset,#escaped` with `--sync-viewport`: the original 15
inspected elements agree on styles and geometry. Inside text markers now use
retained generated inline boxes; presented screenshots confirm they no longer
overlap the first letter. Disc-marker spacing remains narrower than Chrome,
and ordinary `list-style-image` markers still need inline-box integration.
The added `#image,#rtl-image` cases exercise standalone authored marker URL
content through the shared generated-image resource path. Their two RTL span
width discrepancies exposed an atomic-box caret ordering defect; its correction
now passes the permanent RTL caret/fragment regression and the paired GUI
comparison (all 25 elements match when comparing `ul`). Use `lines` and `client-rects`
to compare caret order and fragment widths, not only the painted image.
`streamed_inside_marker_image_uses_the_element_resource_lifecycle` checks early
scheduling, intrinsic sizing, resource retention and content URL replacement.
The added `#literal,#literal-empty,#literal-keyword` cases check quoted marker
values, an empty marker and a quoted keyword outside the item. Comparing `ul`
now matches all 34 inspected elements. Inspect screenshots too: the outside
literal initially had an extra painter gap even with matching element geometry.
`streamed_literal_marker_preserves_exact_text_and_clears_for_empty_string`
verifies pre-EOF updates; `literal_list_style_strings_round_trip_through_inline_and_computed_cssom`
checks shared string serialization. Marker image/type/content precedence and
LTR/RTL outside literal anchors also have permanent painter regressions.
The `#numeric-small,#numeric-large,#numeric-rtl,#cjk,#custom-suffix` cases
exercise font-derived outside suffix gaps and exact inside suffixes. The full
`ul` comparison now matches 49 inspected elements. The 16px/32px font advance,
CJK outside anchor and inside authored-suffix regressions pass. Outside text
markers now reuse the common CSS-directed bidi resolver. The added Hebrew and
negative RTL cases bring the full `ul,ol` comparison to 55 matching elements.
Presented screenshots verify the numeric/negative punctuation order and Hebrew
special-15 form separately from computed rectangles. The negative case has a
larger authored margin so its three-glyph outside marker fits the viewport in
both engines. Disc spacing, directed glyph mirroring and broader marker bidi
conformance remain open; matching rectangles are not full pixel conformance.
Computed-element comparison
does not include generated marker pixels. The `inside_marker` regressions cover
retention, `::before` ordering, intrinsic invalidation and measured word wrapping.
`list_style_tests` also verifies URL
lexical boundaries and inherited marker changes from streamed styles before
EOF; `list_style_queries_compare_all_computed_longhands` covers ordinary style
queries, which follow the local Conditional draft rather than Chrome support.

### Filtered Sibling Layout Regression

`examples/html/filtered_nth_layout.html` (also **Filtered Sibling Layout** in
Demo) mixes inline and block children so layout creates anonymous wrappers.
Compare `section` with `--sync-viewport` in a paired GUI. The four sections cover
forward/reverse `:empty` filters, descendant `:has()` and nested type-position
filters. The normal-baseline follow-up resolves the earlier accumulated vertical
offsets of about 1.5-3px; all 20 inspected
elements now match with no reported style/geometry differences. This still does
not prove glyph/pixel conformance. `natural_line_metrics.html` (also **Natural
Line Metrics** in Demo) compares five ordinary font sizes and an atomic baseline
case with `.sample`; all seven inspected elements match. Use `font-info` for
raw face metrics and `lines` for the used strut/atomic line heights. At 16px
Arial the atomic line is 28px, rather than the earlier 27.5px.
`filtered_nth_keeps_live_siblings_through_anonymous_layout_wrappers` verifies
query consistency before/after repeated layout. The separate
`streamed_filtered_nth_positions_update_as_siblings_arrive` test checks that a
late sibling takes the last filtered position and the prior one loses its style
on the next frame. The completed-page comparison does not prove streaming.

The added attribute and checked-state rows bring this fixture to 28 matched
elements. Four elements still differ in native checkbox UA font/margins/sizing
and row height; do not report full comparison parity. Query outline fields on
`#states > input`, click the last checkbox, then query again: the green solid
outline moves from the third checkbox to the first, matching Chrome's live
filtered position. `raw_filtered_nth_uses_full_compiled_sibling_context` verifies
raw embedder pseudo parts use the same matcher as compiled attributes, checked
state, structural/relational and ancestor filters.

### Table Grid Height Regression

`examples/html/table_grid_heights.html` (also **Table Grid Heights** in Demo)
contains top/bottom captions, an empty definite-height grid, percentage rows,
percentage cell content, content exceeding the table height and percentage
children promoted through nested `display: contents` wrappers, inline/anonymous
flow, a real-block boundary control and positioned cell content. In paired GUI mode, compare `.case`
with `--sync-viewport`.
All 64 elements' geometry matches Chrome at native widths 1100px and 700px;
caption alignment serializes as `Center` versus Chrome's `-webkit-center`.
The ordinary grids remain 100px tall excluding captions; the content-minimum
grid grows to fit its 140px cell plus borders. The blue percentage child fills
half the allocated cell height. Use `native-window` to resize the actual GUI,
not only `resize` to change the inspected layout viewport.
Permanent `table_height_tests` verify early streamed caption/grid publication,
late row growth and promoted percentage children resolving before parent tags
close. A wrapper display toggle also checks that the percentage base is recomputed.
Inline/anonymous percentage bases are checked on initial and repeated layout;
ordinary block wrappers intentionally do not inherit that definite height base.
An auto-height positioned cell also resolves its absolute child's 50% height
against the final allocated padding box, while its ordinary flow child stays
auto. Streaming tests verify that late neighboring content and subsequent height
changes update the positioned child without changing the ordinary flow base.
The completed-page comparison alone does not prove streaming.

### Streamed Grouping-Rule Regression

Open `examples/html/streamed_group_rules.html` through the GUI browser with
`--chrome`, then compare `.case` using `--sync-viewport`. Demo also lists this
fixture as **Streamed Group Rules**. Its six cases exercise media/supports,
layer order, named containers, scope, disabled supports and following rules.
All should have green text and borders at a viewport wider than 700px.
The comparison checks final computed style and geometry, not streaming timing.
The permanent `stylesheet_loader_tests` prove early publication before an
enclosing block closes, split-point equivalence, anonymous-layer identity and
import/replacement ordering. A presented screenshot uses
`{"cmd":"screenshot","out":"/tmp/streamed-groups.png","presented":true}`.

### Conditional Metadata Regression

`examples/html/conditional_metadata.html` (also in Demo) links a stylesheet
containing only a property registration. Compare `.case` in paired GUI mode
with `--sync-viewport`: the two green blocks have content widths 113px and 73px,
and the disabled-supports case remains green. Their border-box widths include
the fixture's padding and borders. The second registration is global even
though its container/scope wrappers have no matching subjects. The final
comparison does not prove early publication; the permanent loader regressions
assert arrival before EOF and every-split disabled-metadata behavior.

### Anonymous Counter Symbols

Open `examples/html/anonymous_symbols.html` in the GUI browser with
`--cached --chrome --debug-port 9608 --chrome-port 9609`. Wait for
`resource-states` to report no loading/layout preparation, then compare `.case`
with `--sync-viewport`. Read native `css` with
`"props":"list-style-type,list-style-position"`; inspect `paint-dump` and a
presented screenshot as well, because light-DOM comparisons omit marker pixels.
The focused regression filter is `anonymous_symbols`; counter-style, marker
and list-style suites cover the shared algorithms and marker integration.
`anonymous_symbols_resolver_reuses_rules_across_markers_and_content` checks
one parse across 200 marker/content pairs and changed-style/fresh-state lifetime.
`anonymous_symbols_resolver_bounds_cache_and_preserves_evicted_outputs` checks
the per-counter-state 128-key/64KiB source cache and oversized uncached fallback.
No per-node rule or global cache is retained.

The tested Chrome 154 rejects `symbols()` (`CSS.supports` is false), drops the
declarations and paints ordinary decimal markers. Do not interpret its direct
comparison as a formatting reference or remove the native implementation to
match unsupported Chrome syntax. For a separate representation check, use CDP
to inject named `@counter-style` rules in Chrome with the same system and strings,
`suffix:" "`, and otherwise default descriptors. Replace the corresponding
Chrome list types and generated-counter arguments only, retaining the original
native function declarations. Label captures as **named reference**, not direct
anonymous-function parity. This diagnostic matched all 31 light-DOM elements;
the native empty-symbol inside marker retains a space advance that the Chrome
named reference collapses. Image-valued symbols remain unsupported. Close the
owned browser with `{"cmd":"quit"}` and poll its terminal session to exit.

## Library Ownership and In-Process Inspection

The native window, toolbar, navigation, inspector, comparison client, and debug
transport live in `webcore::browser`. The application in `crates/browser/src/main.rs`
parses options and opens the browser. Embedded `BrowserView` examples remain
supported and do not acquire a native toolbar.

```rust,no_run
use webcore::browser::{Browser, BrowserChrome, BrowserOptions};

fn main() -> Result<(), winit::error::EventLoopError> {
    let mut browser = Browser::open(BrowserOptions {
        chrome: BrowserChrome::NONE, // Content-only window; history still works.
        ..BrowserOptions::default()
    })?;
    browser.navigate("https://example.com");
    browser.show_inspector(true);
    let handle = browser.handle(); // Cloneable, for host tasks.
    browser.run()
}
```

`BrowserHandle` provides `navigate`, `back`, `forward`, `reload`, `close`, and
`show_inspector`, plus `new_tab`, `activate_tab(index)`, and `close_tab(index)`.
`handle.inspect(r#"{"cmd":"find","selector":"h1"}"#)`
returns an optional reply receiver. These requests use an in-process channel and
event-loop wakeup, not TCP. Poll or await the reply from a host task; **never block
the browser's GUI thread waiting for its own reply**. Before `run`, configure the
browser directly; queued handle requests are processed by its running event loop.

For an embedded view, call
`webcore::inspection::command(&mut view, request)` on the view's owner thread.
It accepts the same documented command payloads without opening a debug port.
Navigation starts asynchronously. `quit` cannot terminate an embedded host;
closing a standalone context is done through its handle.

Set `BrowserOptions.debug.port` to opt into the local TCP/HTTP inspector. Its
listener and client sockets close with the owning native browser context.
Persistent connections do not serialize all other clients behind them.

The Webcore inspector uses the **custom protocol documented below**, not CDP.
Chrome comparison uses a CDP client to inspect Chrome; that does not make Webcore
a CDP server. Native toolbar options are host configuration, not WHATWG DOM
properties. The page continues to use Webcore's existing Window/Document APIs;
this ownership change is not a claim of complete WHATWG or CDP conformance.

### Live Host Documents

`Browser::attach_document(BrowserDocument)` adopts a programmatically built DOM
and returns its Window context handle. Clones of `BrowserDocument` share the same
nodes, listeners and control values; they do not clone or reparse the HTML.
Use `read()` or `write()` for scoped bridge access. Drop these guards before
calling back into a browser/view or invoking guest code that accesses the DOM.
Document-table lookup releases the registry lock before accessing the DOM, so
one context does not hold the table lock while another is read or updated.

`BrowserGuest::context_ready`, `dispatch_pending`, `next_wakeup` and
`context_closed` are optional host callback boundaries. Native input, resource
polling, rendering, animation and wake scheduling remain browser-owned. The
browser runs guest callbacks without a DOM lock held. A callback turn reporting
changes is coalesced with the next browser frame. Resource-affecting DOM changes
call `BrowserDocument::resources_changed()` and are consumed at a frame boundary.
Vybe uses this path with `BrowserChrome::NONE`, rather than supplying its own
painting or native-input callbacks. This is a live-document integration, not a
claim that every Chrome API or multi-window behavior has been implemented.

For a Vybe GUI, `VYBE_BROWSER_DEBUG_PORT=9498` opts into the same inspector
service (disabled by default). For example, run Vybe with that environment value
and `--engine webcore examples/js/hello_form.js`, then use the documented
`find`, `css`, `click`, `screenshot`, and `quit` commands against port 9498.
The service belongs to the browser context, not a second Vybe rendering path.

Guest animation callbacks use Webcore's frame scheduler. Each frame snapshots
the pending callback handles: callbacks registered while that snapshot runs wait
for the next frame, and cancelling a callback that has not run removes it from
the snapshot. Finishing a batch returns control to input and painting, including
when a slow callback has already passed the next frame deadline. The guest
launcher does not supply a separate animation loop.

### Matching Snapshot Diagnostics

Selector probes preserve DOM, native control state, styles, and shadow trees,
but omit layout caches and rendering-only image, mask, SVG, and inspector
payloads from their temporary copies. Live rendering data is not changed.
For a same-binary performance comparison, launch with
`WEBCORE_RETAIN_MATCH_SNAPSHOT_PAYLOADS=1` to retain the rendering payloads.
The switch is read once per process; restart between runs and compare the same
viewport, loaded resources, and input sequence. Snapshot diagnostics label SVG
counts as `source_svg_documents`, since those counts describe the live source.

### Resource Viewers and Downloads

Top-level image responses open an image document through the normal image
pipeline. Audio/video responses open paused native media controls. Unsupported
binary responses show a download document; their bytes are never parsed as HTML.
An explicit HTML MIME type still uses the existing guarded HTML reader.

Native hosts can call `BrowserHandle::download(url, suggested_name)`, `save_as()`,
or `show_downloads()`. Cmd/Ctrl+S saves the current resource and Cmd/Ctrl+J opens
`about:downloads`. Real same-origin `<a download>` activation queues a download
separately from navigation, including embedded views subject to sandbox limits.

Save dialogs and HTTP/file transfers run off the browser thread. The manager
reports destination selection, transferred bytes, completion, cancellation of
the save dialog, and errors. It limits active jobs to four and retained history
to 1024 entries. Progress snapshots are coalesced, not an unbounded event queue.
Files are streamed to a temporary sibling and replaced only after successful
completion; failed reads do not truncate an existing destination.

### Page and Host Icons

Page icons are discovered from `<link rel="icon" href="...">`, including legacy
`shortcut icon`, sizes and media selection. Loading and image decoding run on the
background image queue; completed icons update browser chrome without relayout of
the page. HTTP(S) pages without a usable declaration try `/favicon.ico`.
ICO uses webmedia's ordinary bitmap decoder, as do the other bitmap formats; SVG
uses the existing SVG renderer. Failed candidates fall through to the next icon.

Embedders can configure host icons independently of page HTML:

```rust
use std::sync::Arc;
use webcore::browser::{BrowserIcon, BrowserOptions};

let icon = BrowserIcon::from_rgba(Arc::new([0, 120, 130, 255].repeat(4)), 2, 2).unwrap();
let options = BrowserOptions {
    window_icon: Some(icon.clone()),
    tab_icon: Some(icon),
    ..Default::default()
};
```

`BrowserIcon::from_rgba` accepts straight RGBA8 pixels and validates dimensions
and storage. `BrowserOptions.window_icon` overrides the native window icon;
`BrowserOptions.tab_icon` is the fallback for tabs without page icons.
`Browser::set_window_icon`, `BrowserHandle::set_window_icon`, and
`set_tab_icon(index, icon)` update running contexts. Passing `None` clears the
override and restores page discovery/fallback. Page icons follow HTML semantics;
native host/window configuration is not a WHATWG Window property. Native icon
display depends on the window manager: winit supports it on Windows/X11, not on
macOS/Wayland. Tab icons work on all three desktop platforms.

For a custom host using `BrowserView`, reuse `PageIconLoader`: call `refresh` when
document metadata changes, `poll` on wake/idle, and `reset` on navigation. Neither
call waits for network or decoding. Its result exposes straight `pixels()` and
premultiplied `paint_pixels()` so native and software consumers share the work.
The `tabs` inspector command reports loaded icon dimensions. The local fixture
`examples/page_icon.html` supplies an SVG icon without a network dependency.

### New-Tab Configuration

`about:newtab` serves Webcore's built-in search page; `about:blank` stays blank.
Configure a replacement through the host's `BrowserOptions`:

```rust
let options = webcore::browser::BrowserOptions {
    url_overrides: webcore::browser::BrowserUrlOverrides {
        newtab: Some("http://localhost/start.html".into()),
    },
    ..Default::default()
};
```

This mirrors the `newtab` key of Chrome's `chrome_url_overrides` extension
manifest concept, without claiming to load Chrome extensions. It is browser
configuration, not WHATWG page scripting. The override applies to startup without
an explicit URL, the new-tab button/shortcut, and resetting the last closed tab.
For the launcher, use `--new-tab-url URL`. Ordinary navigation is unaffected.

### Command-Line Launches

```bash
# GUI browser with debug port
cargo run --release -p browser -- --debug-port 9222 https://example.com

# Headless mode (no window, for CI/scripting)
cargo run --release -p browser -- --headless https://example.com

# With Chrome comparison (JavaScript disabled in the separate Chrome instance)
cargo run --release -p browser -- --debug-port 9222 --chrome https://example.com

# Opt-in loading and rendering profile in the GUI
cargo run --release -p browser -- --cached --profile --debug-port 9222 https://example.com

# Loading/rendering plus once-per-second audio/video delivery diagnostics
cargo run --release -p browser -- --cached --media-profile --debug-port 9222 https://example.com
```

`--media-profile` adds media-worker diagnostics to `--profile`: first decoded
PCM, device creation/submission/completion, volume changes, queued device frames,
buffer-starvation events, PCM timestamp gaps/overlaps, decoder delivery timing,
and video queue/reset/catch-up counts. Device completion is an OS consumption report, not
a microphone measurement. Starvation is reported separately from timestamp gaps;
it does not by itself prove samples were lost. Container timestamp quantization
can also produce small PCM timestamp gaps without sample loss. Per-frame logging
stays disabled.

On macOS, `audio native first enqueue_ms` and `audio native start_ms`
separate queue submission from hardware startup. Compare these with first PCM
and first device completion before attributing an audio delay to the decoder.
The `profile` command also reports `browser_idle` (inclusive event-loop idle
processing) and `browser_video_selection` (layer selection, composition setup,
and presentation). These overlap existing rendering phases; do not sum them.

`browser_page_paint` measures the page-view paint entry point, including retained
viewport reuse. `browser_chrome_render` measures rendering only when the browser
toolbar pixmap is dirty. Generic `render`, display-list and SVG phases can
include both page content and browser chrome (including the animated W); use
these role-specific phases to distinguish them. These are inclusive timings,
not disjoint totals, and must not be added together. Reset the profile after
loading before measuring idle animation, hover or scrolling. Profiling remains
disabled by default.

For layout-node attribution, set `WEBCORE_PROFILE_LAYOUT_SELF=1` before launching
the browser with `--profile`. The flag is cached on first use. Each layout flush
keeps the existing top 20 `source:"inclusive"` node samples and additionally
emits up to 20 `source:"self"` samples ranked by instrumented-exclusive time.
Self time subtracts immediate instrumented child spans once; it is not exclusive
of all descendant work, and instrumentation overhead can remain in the parent.
Node IDs, kinds, call counts and per-call maxima identify the next inspection
target. No layout or animation scheduling is changed.

Reset immediately before the operation being measured and request the largest
existing resource export:

```json
{"cmd":"profile","reset":true,"limit":128}
```

Read `{"cmd":"profile","limit":128}` after the operation. Global resource
retention still keeps only the longest 128 samples, so missing self rows are not
evidence of zero cost. Stale epochs, non-LIFO span destruction, and stack overflow
discard affected self attribution rather than guessing. The probe is off by
default; without both the environment flag and profiling it adds no timing
clocks, diagnostic-stack allocation, thread-local accesses, or epoch reads.

## Three Ways to Inspect

### 1. Web Inspector (open in Chrome)
Open `http://127.0.0.1:9222/` — visual dark-themed inspector with:
- **DOM tree** — auto-loaded, expand/collapse nodes by clicking ▶
- **6 tabs** when you click an element: Box Model, Computed, DOM, Layout, Attrs, Styles
- **Console** — type raw JSON commands at the bottom
- **Find** — CSS selector search
- **Screenshot** button

### 2. F12 Built-in Inspector (GUI mode only)
Press F12 in the browser window:
The top-level tools are **Elements**, **Console**, **Network**, and **Performance**.
Elements preserves the DOM tree above the selected element's details below.
The close button is at the top-right. DOM rows are virtualized; the tree and
details own separate cached renderer/document surfaces. Wheel input stays in
the pane under the pointer, and selection uses actual rendered control bounds.

**Record** starts collection, **Refresh** reads a snapshot, and **Stop** retains
the results. Performance uses the existing profiler. Network has an independent
opt-in request log, so recording requests does not turn on phase profiling.
Closing the inspector stops only recordings it started; an existing `--profile`
session is left running. Merely opening the inspector or selecting a tool does
not enable recording or add a timer.

Network keeps up to 4,096 requests in start order, including pending/failed
requests, final response status, MIME, URL, response bytes and header/completion
timing. The waterfall separates header wait and completion time. Click a request for
details. It paginates 100 rows per view; evictions are reported rather than
silently retaining only slow requests. Captured strings are bounded. Current
coverage is document HTTP/snapshot loads, linked CSS HTTP/cache loads, shared
byte-resource fetches (including fonts), and streamed image HTTP/cache loads.
Video/audio range fetches, redirect-hop details, raw header/body inspection and
wire-compressed byte counts still need coverage. Completion includes streaming
consumer work (including image decoding); it is not a wire-only download timer.
Document sizes can be decoded/serialized bytes, not transfer sizes. Network recording is global
to the process, not yet scoped to one tab. Inactive capture performs no log
allocation, clock reads or recorder locking.

Selecting an element paints a box-model overlay using CSSOM viewport bounds;
the highlight is not a page style mutation. The toolbar's **Select element in
page** button enables a pointer picker: hover previews the element, click selects
it without delivering the selection click to the page, and Escape cancels.
Collapsed ancestors are expanded when a newly selected element is revealed.
**Scroll into view** uses the DOM
scroll API. Click a matched declaration to edit an `element.style` override, or
use **+ Style** / **+ Attribute**. The editor uses ordinary HTML input controls;
Enter applies, Escape cancels, and Remove removes the override/attribute.
CSS validation and mutations use the same CSSOM/DOM setters as applications.
Invalid CSS leaves the existing declaration intact. Selection/edit state is
cleared on navigation/tab changes. Editing an authored rule in place, stylesheet
text editing and a page-mutation undo history are not implemented yet.

Console displays document image-resource errors and an interactive **JSON
command console** over the existing inspector protocol. It supports DOM/CSS
queries and `setstyle`/`setattr`, command history with Up/Down, and Clear.
Window/application commands such as `quit`, `navigate` and `browser-ui` are not
accepted there. Commands/results and rendered history are bounded; markup in
output is displayed as text. Typing uses retained HTML input state, not a page
mutation or console-document reparse. Examples:

```json
{"cmd":"find","selector":"h1"}
{"cmd":"setstyle","selector":"h1","prop":"color","value":"red"}
```

This is not a JavaScript REPL. JavaScript evaluation and general runtime-console
forwarding are not connected yet. No evaluator or independent DOM machinery was
added for these commands.

Regression coverage: `inspector_panes_are_independent_cached_and_hit_tested`
checks distinct rendered pane pixels, unchanged repaint cache reuse and control
hit testing at 1x/2x; `inspector_large_tree_is_virtualized_and_scroll_survives_paint`
checks 3,000 elements with viewport-bounded DOM rows; recording lifecycle and
deferred open/resize tests cover opt-in collection and preserved matched rules.

2026-10-19 release verification on `http://localhost/websites/gmailjs.html`:
presented captures show separate DOM/Styles and DOM/Computed panes, visible
top-right close, and the Console/Network/Performance tools. Debug-client control
delivery verifies selection, switching, recording, stopping and closing;
profiling remains disabled before Record and after Stop. These are native
presented-frame plus in-process-control checks, not OS mouse automation or an
input-to-present latency benchmark. Nine targeted inspector/context-menu tests
pass. A stylesheet aggregate rebuild now preserves inspector rule-capture mode,
including the resize caused by opening the docked panel.

Elements detail tabs:
- **Styles** — matched CSS rules with specificity, overridden properties struck through
- **Computed** — all computed CSS values + children summary
- **Box Model** — Chrome-style nested margin/border/padding/content
- **DOM** — ancestor chain + children tree
- **Layout** — geometry rects, resolved values, scroll, line cache, dirty flags
- **Attrs** — all HTML attributes, custom data, inline style

Click elements to inspect. Drag the panel divider to resize.

### 3. Python Client (scripting & automation)
```bash
# Interactive REPL
python3 examples/debugclient.py 9222

# One-shot command
python3 examples/debugclient.py send 9222 '{"cmd":"find","selector":"h1"}'
```

Library usage:
```python
from debugclient import DebugClient
c = DebugClient(9222)
c.find('h1')
c.screenshot('/tmp/page.png')
c.computed('.sidebar')
c.close()
```

`examples/html/cssom_snapshot.html` is a permanent inspector regression fixture.
Compare `#legal` and its links before and after a `css` query containing several
properties (for example `width,padding,border,line-height`). The query must not
change line wrapping or box positions. `#content` and `#border` both resolve to
`width:100px;height:60px` in CSSOM, despite different padding-box dimensions and
their transforms; screenshots and client rects still include those transforms.

`examples/html/grid_fractional_rows.html` covers fractional grid-track sizing.
Compare `#closed,#visible,#fixed-min,#partial,#unequal,#column,#partial-column,#row,#partial-row`
and their descendants. Hidden-overflow `0fr` retains the item's 2px padding;
visible overflow retains 102px of content plus padding. The auto-height `0.5fr`
case has a 50px intrinsic container but a 25px used row. Checking only container
rectangles misses that second sizing step. The column/row cases also exercise
minimum freezing and factor sums below one.

`examples/html/grid_fit_content_limits.html` exercises capped intrinsic rows and
spanning growth on both axes. Compare `.grid,.item,.next,.first,.second`: zero-
minimum and hidden-overflow rows use the 50px cap, while an 80px required minimum
can exceed it. A 200px spanning contribution across `fit-content(50px) auto`
produces 50px/150px tracks; reversing the track order reverses those sizes.
All-capped tracks can leave content overflow rather than violating their caps.
Compare both track-marker boxes and the containers, not just total grid size.

`examples/html/grid_intrinsic_functions.html` distinguishes automatic minimum
contributions from min-content and max-content contributions. Compare
`.grid,.first,.second,.span`: the six fixed-content spanning cases should produce
200/0, 200/0, 0/200, 200/0, 100/100 and 100/100 column widths respectively.
The zero item minimum does not zero its intrinsic content contribution.

`examples/html/grid_flexible_spans.html` constrains columns and rows to 100px
while an item spanning a 20px fixed track and two flexible tracks requires
200px. Compare `.grid,.span,.first,.second`. The `1fr 3fr` cases should assign
45px/135px to the flexible tracks. For `.1fr .3fr`, the current Grid specification
requires distributing the fractional share by factor and the remainder equally
(72px/108px); Chrome currently uses 45px/135px instead. Keep that discrepancy
visible rather than recording an all-elements Chrome match for the fixture.

`examples/html/grid_flexible_span_groups.html` checks flexible items with
different span lengths. Compare `.grid,.short,.long,.first,.second`: both axes
must plan the short and long item increases together. The flexible tracks are
80px/135px, not 105px/75px from committing the shorter span first.

`examples/html/grid_single_flexible_minimum.html` compares automatic versus
explicit zero minima for single-track items projected through display:contents.
Bare `1fr` tracks retain automatic content minima; setting min-width:0 permits
equal 376px tracks. The fixed-width child cases isolate track geometry from
font metrics: automatic minima yield 400px/352px; zero minima yield 376px/376px.
Anchors without href must inherit color rather than receiving UA link styling.

`examples/html/grid_finite_growth_limits.html` tests finite minmax maxima during
required spanning-minimum growth. Compare `.grid,.span,.first,.second`: a
200px minimum across minmax(auto,50px) auto yields 50px/150px, or 50px/130px
with a 20px gutter. When both intrinsic-minimum tracks have 50px maxima, the
required minimum can grow their bases beyond those limits to 100px/100px.

`examples/html/grid_nonaffected_growth.html` covers the specification's step
that distributes leftover base-size contributions to non-affected tracks before
exceeding affected-track limits. The automatic-maximum neighbor yields 50px/150px
(reversed: 150px/50px); with a 20px/50px minmax neighbor, both axes yield
150px/50px. Current Chrome omits that step: it returns 200px/0px for the first
case and 180px/20px columns or 180px/50px rows for the bounded neighbor. Keep
the mismatch explicit; this fixture must not be reported as a Chrome match.

## CLI Options

```
cargo run --release -p browser -- [OPTIONS] [URL]

  --debug-port <n>   Enable debug server (default: 9222 in headless)
  --headless         No window — debug server only
  --chrome           Launch Chrome side-by-side for comparison
  --chrome-port <n>  Chrome CDP port (default: 9223)
  --width <px>       Viewport width (default: 1280)
  --height <px>      Viewport height (default: 900)
  --cached           Use snapshot_cache/ for fetched resources (default)
  --cache-dir <dir>  Custom cache directory
  --no-images        Skip image loading
  --profile          Collect phase/resource timings and print a summary every 5s
  --chrome-srgb      Use sRGB for the GUI Chrome comparison (requires --chrome)
  --no-chrome        Content-only Webcore window (also: --app)
  --no-address-bar   Hide the address entry
  --no-tabs          Hide the tab strip
  --no-navigation-buttons Hide back/forward/reload buttons
```

GUI Chrome normally uses the display's color profile. On a wide-gamut monitor,
its screenshots can carry a Display-P3 ICC profile and blend translucent layers
in that space, while webcore currently paints sRGB surfaces. For sRGB blend/pixel
reference tests, launch `--chrome --chrome-srgb`; this passes Chrome's
`--force-color-profile=srgb` explicitly. Leave it off to inspect native-display
behavior. Match viewport and device scale before comparing pixels; screenshots
with different embedded ICC profiles cannot be compared as raw RGB bytes.

## Command Reference

All commands are JSON: `{"cmd":"name", ...}`. Responses include `"cmd_ms"` timing.

### Navigation
| Command | Example |
|---------|---------|
| `screenshot` | `{"cmd":"screenshot","out":"/tmp/page.png"}` repaints the browser content; add `"scale":2` for HiDPI. In GUI mode, `"presented":true` saves the last presented full-window frame without repainting, useful for transient stale-surface bugs. |
| `navigate` | `{"cmd":"navigate","url":"https://example.com"}` |
| `back` / `forward` | `{"cmd":"back"}` / `{"cmd":"forward"}` — GUI history, including cached page-state restoration |
| `tabs` | `{"cmd":"tabs"}` — list open demo-browser tabs |
| `switch-tab` | `{"cmd":"switch-tab","index":0}` — switch the active demo-browser tab |
| `scroll` | `{"cmd":"scroll","dy":200}` or `{"cmd":"scroll","dx":120}`; `hover` a nested scroller first to route the wheel there. |
| `wheel` | `{"cmd":"wheel","x":100,"y":200,"dy":100}` routes through `BrowserView::handle_wheel`, just like native wheel input. Optional `x,y` set the pointer in page-viewport CSS pixels, excluding browser chrome; omit both to retain its position. Positive deltas scroll down/right. It dispatches the wheel event and respects cancellation, nested scrollers and boundary chaining. |
| `scroll-request` | `{"cmd":"scroll-request","selector":".messages","top":300,"behavior":"smooth"}` invokes CSSOM View options through BrowserView. Omit selector for the viewport; optional `left`, `top`, `relative:true` (scrollBy) and `behavior:auto\|instant\|smooth`. Missing scrollTo axes retain offsets; missing scrollBy axes mean zero. Invalid behavior is rejected. Native and embedded inspection share the handler. Updates and smooth timing are owned by Webcore, and scroll notifications coalesce at its frame update. This is a custom debug command, not CDP or a DOM method. |
| `resize` | `{"cmd":"resize","width":800,"height":600}` requests the GUI's logical native-window size; either axis may be omitted. The normal resize event commits page and browser-chrome dimensions together. The response includes requested and currently committed sizes; re-query `viewport`/`native-window` after the event settles. |
| `native-window` | `{"cmd":"native-window"}` reports monitor indices, physical sizes/positions, display scales and the native window's physical size/scale. `{"cmd":"native-window","monitor":0,"width":900,"height":850}` moves this browser window to the queried monitor and requests a logical native-window size. Optional `fullscreen:true` enters borderless fullscreen on that monitor; `fullscreen:false` exits it. Host resize/scale events are asynchronous: re-query viewport/native-window before capturing. This controls only the inspected GUI window. |
| `native-window` | `{"cmd":"native-window"}` reports physical size, scale and monitors. Add `"monitor":0,"fullscreen":true` to place the native test window on a specific display, or `"width":1280,"height":900` to request a logical window size. Native resize events update layout; query again after they settle. Embedded views do not support this host-only command. |
| `viewport` | `{"cmd":"viewport"}` — returns width, height, scroll, doc_height |
| `scroll-metrics` | `{"cmd":"scroll-metrics","selector":"html,body,.scroller"}` — read public CSSOM `clientWidth`, `clientHeight`, `scrollWidth`, `scrollHeight`, `scrollLeft`, `scrollTop`. Includes layout generation and style-dirty status. Reads the last committed geometry without forcing cascade/layout or requesting a redraw; supported by GUI and embedded inspection. |
| `quit` | `{"cmd":"quit"}` — close the owning native browser context; does not terminate an embedded host. Embedded-view commands reject it. |

In GUI mode, `resize` changes the native window instead of overriding just the
page width, avoiding stale page/chrome pixels outside the smaller viewport.
Native resize events are asynchronous. For responsive comparisons, confirm
**both** viewport reports after settling; `compare --sync-viewport` adjusts
Chrome's emulated viewport, while `resize` controls only the Webcore window.
Also check device scales: a presented GUI screenshot includes browser chrome
and can be HiDPI, while the Chrome command captures its page viewport.

`computed` element records also expose `scroll.left`, `scroll.top`,
`scroll.width` and `scroll.height` in CSS pixels. For an overflow container,
use `hover` to place the pointer over its content, then `scroll` with `dy` to
exercise wheel routing into that container; `viewport.scroll_y` can remain zero
while the element's `scroll.top` changes. The `scroll` response reports `changed`,
viewport offsets, and `element_scroll` (the node ID of a nested scroller whose
offset changed, if any). The `scroll_paint` profiler includes
these nested wheel updates.

For false horizontal wheel ranges, compare `scroll-metrics` on `html,body`
and the suspected local container against Chrome's `scrollWidth/clientWidth`.
`examples/html/positioned_scroll_extents.html` covers final containing-block
placement through inline link ancestors: `#fitted` stays still, while
`#overflow` retains real horizontal wheel scrolling. Use `wheel` with explicit
page coordinates to distinguish local routing from viewport movement.
Repeat this check after navigation and responsive layout changes, not just
on a fresh launch. `tree` includes text nodes that `deep` omits: whitespace
nodes retained from an earlier paragraph layout can reveal phantom bounds
when a container becomes flex/grid. Such anonymous whitespace items do not
render and must not contribute to overflow. At 1280px Jeune Afrique's
`.hub-teaser__tags` fit; at 1000px the site intentionally makes them rows with
real horizontal overflow. Widening again must clamp the local offset to zero.

Wheel input uses the same painted pointer-hit target as clicks/hover, then
walks only its scrollable ancestor chain. An off-screen transformed drawer or
an occluded scrollbox must not consume the gesture. To check this on
`http://localhost/websites/jeunafrique.html`, send `wheel` at `x:300,y:600`
with `dy:160`: the viewport should advance while `computed` for
`.header-nav__list` retains zero `scroll.top`. Compare a right-column point
(`x:900,y:600`) and wheel back up over the left column. Coordinates exclude
browser chrome and should be rechecked against `viewport`/`hit` at other sizes.
The transformed-scroller/occlusion regressions also ensure real nested scrolling
and boundary chaining still work without synchronous page layout.

For column-flex wrapping, compare `.hub-teaser__tags` on the same Jeune Afrique
page at a confirmed 1400px viewport. Economie's long tags should wrap inside
220px border boxes rather than create horizontal overflow. The fit-content
regression retains overflow for genuinely unbreakable text, so do not remove
the authored `overflow:auto`. Compare broader teaser roots separately: article
text-wrap and height differences remain outside that corrected sizing case.
Comparison snapshots concatenate adjacent direct text nodes before normalizing
whitespace, matching textContent across streaming chunk boundaries; they must
not insert spaces inside words merely because parsing produced multiple nodes.

For float exclusions and anonymous inline rows, use cached GUI/Chrome at
`https://www.githubstatus.com/` with a confirmed 1280px viewport. Compare
`.components-container` and inspect `.component-inner-container,.component-status`.
The table border box should be 980px wide rather than about 680px, and the
status floats should start on their label rows instead of being clipped below.
The preceding `.components-uptime-link` has negative vertical margins: inspect
its authored margins, not just its clipped `margin` rectangle. Remaining upstream
page offsets and font/control differences must be reported separately from the
corrected float placement. Capture the presented frame to check actual clipping.

For `https://www.githubstatus.com/uptime`, inspect `.powered-by` and its
resolved `margin-right:-500px`. The signed outer width positions this right
float beyond the viewport; clamping that width before placement incorrectly
paints it over Current Status. Compare its border-box x coordinate, rather
than treating the clipped margin rectangle as the signed CSS outer width.
The `streaming_first_paint_keeps_ua_blocks_and_element_inline_styles` regression
checks a partial HTML stream: paragraphs already use UA block layout and
element inline font/color declarations before document completion. A completed
page screenshot alone cannot establish first-paint style timing.

### Finding & Querying

`control-state` reports live values and selection offsets, not just reset
attributes. Its `picker` field is null when no picker is open for that control;
otherwise it reports the popup kind and `x`, `y`, `width`, `height` in document
CSS pixels. Calendar/month popups also report the displayed `calendar.year` and
`calendar.month`, which can differ from the committed value while browsing.
Time popups report `time.value` (the uncommitted draft) and `time.active_part`
(0: hour, 1: minute, 2: second, 3: millisecond). Pointer actions and `key` use
the same engine input path as the GUI; arrows adjust/select fields, digits edit
the selected field, Enter commits an allowed draft, and Escape cancels it.
Subtract the viewport scroll offset for pointer commands. This is read-only
instrumentation shared by the GUI and embedded document inspector paths.

`browser-ui` inspects the native browser controls independently of the page DOM.
Its response includes active tab, tab URLs/titles/loading, current address entry,
`displayed_address` (the actual toolbar input value, or null when hidden),
focus, and control rectangles. With no `action` it is read-only. GUI-only actions:

```json
{"cmd":"browser-ui"}
{"cmd":"browser-ui","action":"click","selector":"#btn-new-tab"}
{"cmd":"browser-ui","action":"click","selector":"#tab-x-0"}
{"cmd":"browser-ui","action":"click","selector":"#url-input"}
{"cmd":"browser-ui","action":"select-all"}
{"cmd":"browser-ui","action":"key","key":"v","meta":true}
{"cmd":"browser-ui","action":"key","key":"c","meta":true}
{"cmd":"browser-ui","action":"type","text":"http://localhost/websites/chrome.html"}
{"cmd":"browser-ui","action":"submit"}
```

Clicks use the control's actual layout rectangle and the native toolbar's hit
handler. Address editing uses the HTML input selection/value APIs, not a separate
probe buffer. A click can instead supply logical window coordinates `x` and `y`.
The native address bar supports Cmd/Ctrl+L, selection replacement, caret movement,
Backspace/Delete, Enter, and Escape; Cmd/Ctrl+T/W add or close tabs.
The first pointer click focuses the address and selects all. Subsequent clicks
use the native input caret/drag-selection path without replacing the draft.
A double-click while already editing selects the entire address again; it does
not discard the current draft. Shift-click, keyboard selection, select-all and
copy/paste continue through the ordinary input path. When not editing, the bar
shows the address followed by the page title in parentheses and the page favicon.
Focusing it restores only the actual URL for editing and copying.
`browser-ui.selection` returns the address input's UTF-16 selection endpoints.
Visited URL/title completions are persisted by a background history worker.
Matching address prefixes rank first, then most-visited entries, then recency.
Suggestions include cached page favicons when available; otherwise they use
the tabs' colored domain-letter fallback. Bounded favicon thumbnails persist
with history. Tabs and the address bar reuse only the exact page URL's saved
icon after restart while the page icon loads. Icons from other paths, including
other saved sites on localhost, are never used as domain defaults.
The history worker's publication refreshes browser chrome.
Opening suggestions does not fetch their icons or block on disk/network access.
Only fetched page icons are persisted, not the application's fallback icon.
`BrowserOptions.history_path` selects the history file (`None` is session-only);
the default is Webcore/history.json in the platform's per-user data directory.
ArrowUp/ArrowDown select a completion, Enter navigates, Tab copies the selected
URL into the input, and Escape dismisses. `browser-ui.suggestions` lists the
visible candidates and their logical click points.
Hovering a page link displays its resolved destination at the bottom edge of
the browser window. This cached chrome overlay does not participate in page
layout or capture pointer events, and disappears on leaving the link.
Toolbar rebuilds request their own GUI redraw, independently of page painting.
The animated ribbon W (`#ext-btn`) opens Webcore's browser-owned command menu.
`browser-ui` also returns `menu`: null when closed, or its items with labels,
selectors and logical click points. Discover selectors from this response rather
than assuming command indices. ArrowUp/ArrowDown select, Enter/Space activate,
and Escape dismisses the menu; the debug `key` action uses the same menu commands.
`{"cmd":"browser-ui","action":"hover","selector":"#ext-btn"}` exercises
the toolbar's DOM pointer-motion and transition path without opening its menu.
The same action accepts logical `x`/`y` to leave a control or hover a menu item.
New Window (Cmd/Ctrl+N, or `BrowserHandle::new_window`) creates an independent
native window in the same event loop. Closing one window leaves others open.
`{"cmd":"browser-windows"}` lists stable window IDs, tab counts, addresses and
sizes. Add `"window_id":1` (using an ID from that response) to any GUI debug
command to inspect, capture, navigate or close that window. Without a target,
commands address the first remaining window. The debug server stays available
if the original window closes while another remains open.
Settings opens a normal `about:settings` tab, not a nested command menu. Its
Appearance, Browsing and New Tabs sections use ordinary HTML radio, select, checkbox,
URL-input and button controls with delegated DOM change/click events. Color modes
are one-click radio choices; schemes show swatches generated from the same palette
used by the chrome. Native select/checkbox/radio changes emit bubbling input/change
events, so committed appearance choices apply on the next browser event-loop turn,
without an Apply button or navigation. Preferences
apply throughout this browser session, including existing/new windows, and are
not persisted to disk.
Appearance provides System/Light/Dark color mode, Mint/Ocean/Rose/Gold/Graphite
schemes, opt-in **Page Glow**, toolbar density and animation. Color mode updates
the existing CSS media-preference environment so `prefers-color-scheme` rules and
supported page `color-scheme` styling react; it does not force author backgrounds.
Default page and overflow scrollbar colors follow the chosen mode/scheme;
author `scrollbar-color` overrides remain authoritative. Page Glow uses the first
matching `meta[name=theme-color]` (including `media`) or the page canvas background.
It chooses black/white chrome text by relative luminance and keeps active tabs
and address fields independently readable. Page Glow is off by default.
Compact mode updates page viewport and hit geometry together. Disabling motion
removes SVG animation and hover fades. The blue globe has an ivory/gold beveled W
and an opacity-only hover highlight, without scaling or rotating its raster.
System mode follows native theme-change events. Image/cache settings affect
subsequent loads and do not delete cached files. New-tab URL changes affect future
tabs; Use previous page captures the page from which Settings was opened.
With tabs enabled, macOS chrome shares the native titlebar area; content-only
windows retain their normal native titlebar. The ribbon animation is scheduled by
Webcore, not by the example application.
Page navigation updates the committed address without replacing an address edit
that currently has focus. Cmd/Ctrl+C, X and V use the system plain-text clipboard
through the same Document default actions as page inputs and textareas. The
`key` action accepts a character or Backspace/Delete/ArrowLeft/ArrowRight/Home/End,
with `ctrl`, `meta`, `shift` and `alt` modifiers; it exercises the normal address
editing path. On Windows/Linux use `ctrl:true` instead of `meta:true`.

| Command | Example |
|---------|---------|
| `find` | `{"cmd":"find","selector":"h1"}` — returns `node_id` plus geometry so follow-up commands can target the same node |
| `text` | `{"cmd":"text","selector":"h1"}` |
| `attr` | `{"cmd":"attr","selector":"a","name":"href"}` |
| `html` | `{"cmd":"html","selector":"main"}` — serialized HTML for a matched element |
| `dom-html` | `{"cmd":"dom-html"}` — serialized current document HTML |
| `search` | `{"cmd":"search","query":"hello"}` — search by text content |
| `hit` | `{"cmd":"hit","x":640,"y":200}` — hit test at coordinates |
| `dom-path` | `{"cmd":"dom-path","selector":"h1"}` — CSS selector path |
| `parent` | `{"cmd":"parent","selector":"td"}` — ancestor chain |

### Inspection
| Command | Example |
|---------|---------|
| `inspect` | `{"cmd":"inspect","selector":".sidebar"}` |
| `inspect-node` | `{"cmd":"inspect-node","nid":42}` — by node_id; image nodes include decoded `image` metadata (`src`, natural width/height, byte count) when available |
| `deep` | `{"cmd":"deep","selector":"td"}` — full dump |
| `computed` | `{"cmd":"computed","selector":"h1"}` — includes `node_id`, box geometry, display/flex fields, grid line placement and order, `direction`, `writing_mode`, resolved padding/margins |
| `css` | `{"cmd":"css","selector":"td","props":"display,width"}` — flushes dirty layout once with the page owner's font-aware engine, then reads one stable CSSOM snapshot for the batch. Also supports debug fields such as `svg-path`, `svg-fill-stored`, `svg-stroke-stored`, `svg-paint-flags`, and `matched-rule-count`. Used width/height respect `box-sizing`, without transform scaling. |
| `resolve-css` | `{"cmd":"resolve-css","value":"var(--brand)"}` — resolve CSS variable references against the active stylesheet |
| `stylesheet-vars` | `{"cmd":"stylesheet-vars","query":"--brand","limit":20}` — list active stylesheet custom properties after viewport-aware resolution |
| `rules` | `{"cmd":"rules","selector":"h1"}` — matched CSS rules |
| `inspect-mode` | `{"cmd":"inspect-mode","on":"true"}` — enable matched-rule capture for scripted `rules` inspection. In GUI mode it opens the library-owned inspector panel and resizes the page viewport to the remaining content area; responsive media queries can change. |
| `rule-search` | `{"cmd":"rule-search","query":"lg\\:flex","limit":10}` — search loaded stylesheet selectors while debugging cascade misses |
| `style-debug` | `{"cmd":"style-debug","selector":".box","query":"box"}` — returns `node_id`, selector-index candidates, and filtered candidates for cascade debugging |
| `match-debug` | `{"cmd":"match-debug","selector":".box","limit":3}` — runs the real cascade matcher against live nodes and reports candidate/matched rule indices and selectors |
| `node-id-stats` | `{"cmd":"node-id-stats"}` — counts duplicate `node_id` values in the current DOM/render tree |
| `keyframes` | `{"cmd":"keyframes","query":"ticker","limit":10}` — inspect parsed `@keyframes` stops and properties for animation debugging |
| `lines` | `{"cmd":"lines","selector":"p"}` — line-cache geometry including ascent/descent and nullable block `strut` metrics, source `text_start`/`text_length`, byte-indexed `char_x` caret advances and bidi visual segments (`s`, `len`, `x`, `w`, `level`) for RTL/LTR paint debugging |
| `paint-dump` | `{"cmd":"paint-dump","x":0,"y":0,"w":400,"h":200,"limit":80}` — display-list commands intersecting a document-space rectangle (add page scroll to viewport coordinates). Text entries include font metrics and the existing decoration flags plus a structured `decoration` object: used CSS-pixel `thickness`, `thickness_source` (`Length`, `FirstAvailableFont` or `OwnerFont`), RGBA `color`, recorded `style` code, `underline_offset` (null for auto), `underline_position` and `skip_ink`. Values are recorded before device-pixel rounding, not authored strings. Fill rectangles include color/radius, borders include per-side widths/colors/styles, and images include intrinsic dimensions, byte count, nontransparent count, content bounds and average RGB. Masks include image dimensions. Gradients retain `stops` count and expose `resolved_stops` as `{rgba:[r,g,b,a],position}`; positions are gradient-line fractions. Add `"retained":true` to inspect current retained commands without rerecording/copying; no retained list returns an error. Commands inside a viewport sticky subtree are recorded relative to the sticky box, inside a translation by its current displacement; they are matched against the rectangle in that frame and report box-relative coordinates. Default recording uses current layout/hover/active/visited state. Compare both modes and presented pixels to distinguish stale commands from stale pixels; the response identifies `retained`. |
| `display-list-stats` | `{"cmd":"display-list-stats"}` — command counts for the current viewport paint-band display list, including text, image, clip, transform, opacity/filter/blend layer, and mask commands plus `paint_top`/`paint_bottom` |
| `resource-states` | `{"cmd":"resource-states"}` reports loading, layout-preparation activity, pending CSS/images, image-worker count, stylesheet slots, document height and read-only native-progress candidates/scheduling/phases. Resource completion alone does not prove the viewport has been painted. |
| `page_reuse` | `{"cmd":"page_reuse"}` reads the current page-presentation proof without requesting a redraw. It reports owner blockers, committed viewport dimensions, renderer rejection reasons, embedded publication readiness and frame-private idle inputs. `frame.idle_inputs.settled_resize` lists the inputs that admit a resize into the background cascade/geometry lane (environment verdict, pending request, job state, listeners, focus, animations, stream completion); use it to find why a resize ran on the owner. Use it alongside `resource-states`, `paint-dump` and a presented screenshot when layout exists but the page is blank or stale. A valid command list does not prove committed pixels exist. This is a custom diagnostic, not a CDP method. |
| `image-states` | `{"cmd":"image-states","limit":80}` — DOM image/background/mask state, including source URLs, `srcset`, node IDs, element/background/mask decoded state, natural sizes, byte counts, layout rects, pending-channel/in-flight status, and load errors. `element_fallback` identifies fallback pixels; `element_failed` records terminal current-source failure, not a pending request; `buffer_size` reports the actual raster dimensions separately from intrinsic dimensions. Ordinary CSS image replacements are included and expose their independent `content_image` state. |
| `font-faces` | `{"cmd":"font-faces"}` — parsed `@font-face` families and sources, with exact-family availability in the renderer's font database |
| `stylesheet-slots` | `{"cmd":"stylesheet-slots"}` — document stylesheet order, linked/inline slots, resolved stylesheet URLs, and per-slot loaded rule counts for debugging cascade/resource ordering |
| `memory-stats` | `{"cmd":"memory-stats"}` — browser-owned memory accounting plus OS process RSS/VSZ; includes retained viewport/content surfaces, tile surfaces, display-list command count with inline/heap/text/image/vector byte estimates, raw resource cache, parsed CSS cache, decoded image cache, DOM node/image/style counts, estimated DOM/layout/computed-style/line-cache/matched-rule/stylesheet bytes, and unique decoded DOM image buffers |
| `animated-images` | `{"cmd":"animated-images"}` — list animated image nodes, frame counts, layout rects, clip band, and whether the engine currently considers them visible |
| `animations` | `{"cmd":"animations"}` — list active CSS keyframe animations, their target node IDs, duration, iteration count, and animated property names |
| `svg-metrics` | `{"cmd":"svg-metrics"}` — counts parsed SVG documents plus unsupported native SVG elements/attributes seen on the current page |
| `box-model` | `{"cmd":"box-model","selector":"div"}` — Chrome-style |
| `highlight` | `{"cmd":"highlight","selector":"h1","out":"/tmp/hl.png"}`; accepts `"scale":2` for HiDPI output |
| `dom-tree` | `{"cmd":"dom-tree","depth":2}` — structured JSON tree |
| `tree` | `{"cmd":"tree","depth":2}` — compact DOM/layout tree alias used by quick probes |
| `height-dump` | `{"cmd":"height-dump","limit":40}` — largest layout boxes by height for scroll/document-height debugging |
| `a11y` | `{"cmd":"a11y"}` — accessibility tree |

### Interaction
`quotes_languages.html` now includes `iw`/`he` and `mo-MD`/`ro-MD` alias/reference
pairs. Compare `section` geometry and inspect generated marks with `paint-dump`
and presented captures: the generic comparison does not inspect pseudo-element
paint, and the native css selector query does not expose these unmaterialized
quote pseudo boxes. Chrome's pseudo CSSOM content remains open-quote/close-quote,
not its resolved glyph string. `quotes` must remain `auto`; changing a live ancestor's language between
an alias and its preferred form must preserve marks and node identity. Registry
aliases are generated offline from the dated IANA snapshot and do not fetch
anything during page loading. The resolver is scoped to quotation language
selection, not a general Intl canonicalization API.
The verified Chrome run paints English marks for the deprecated aliases, while
native alias/reference pairs agree. The fixture's Japanese line-height and
mixed-language nesting differences remain open; geometry matching alone is not
proof of glyph parity.

`font_script_generics.html` (also in Demo) covers all four CSS Fonts 4
`generic()` families, escaped function/argument names, an invalid function,
a quoted look-alike and a native input. Compare `.case` at a synchronized
viewport, then use `font-info` to inspect actual selected and shaped faces.
An unavailable script-specific mapping must fall through to the author's next
family. `css` font-family readback must retain the function, while a quoted
`"generic(kai)"` must remain quoted. The tested Chrome build reports
`CSS.supports` false for all four functions and drops those declarations, so it
is not a reference for their script-specific matching. Installed Noto Nastaliq
Urdu is selected on the verified host; missing Kai falls through to Menlo.
Use the checked reference tests for grammar and known registered-face selection;
the synthetic font aliases in those tests verify routing, not script typeface
classification. Language-specific mapping and default-control geometry remain
separate conformance work.
The same fixture now includes `math` and all four `ui-*` families. Inspect
`font-info` for these rows: installed catalogue matches should be the same for
primary metrics and shaped spans. UI variants without a suitable installed
OS face continue the authored fallback; `math` retains a serif glyph fallback.
The installed-family catalogue belongs to `fonts/family_selection.rs`, not the
CSS parser. Quoted look-alikes must remain literal even when an OS mapping exists.

`math_exponential_edges.html` (also in Demo) exercises nested `pow()`/`log()`
special arguments in used widths. In a cached paired GUI, compare `.case` with
`--sync-viewport`: the first four bars should have zero width, followed by
160px, 80px and 80px. Invalid mathematical results are not invalid declarations:
NaN propagates inside a calculation and is censored only at its property boundary.
Use explicit `css` width readback as well as geometry to distinguish that behavior
from dropping a declaration and retaining the fixture's earlier 100px width.
The verified Chrome build computes six different special-value widths
(100/100/33554428/160/0/80/0px); the ordinary finite logarithm agrees. These are
recorded spec/interoperability differences, not a claim that the fixture has
Chrome pixel parity. Query Chrome CSSOM to confirm the calculation rather than
assuming a geometry difference is a layout error.

For a custom podcast player, compare its containing section as well as
`[data-testid=audio-player-controls-schoonhoven]` on cached Haaretz. Audio without
`controls` should not occupy a grid slot. Query the thumbnail's corner longhands
through `css` and inspect the recorded clip radii through `paint-dump`: a
viewport-dependent `clamp()` must use the same live viewport for paint as for
computed readback. `image-states` is not selector-filtered; filter its returned
image list by node ID or source. Crop query commas inside `srcset` URLs must
remain intact in the selected source, not split into separate candidates.

For native `<img>` requests, `image-states` includes `native_requests`:
`current_src`, `current_state`, `complete`, and nullable `pending` with its
`source`, `state`, and header/preview `dimensions`. The existing `src` field
is the selected URL and can differ from `current_src` during responsive
replacement. Current pixels and natural dimensions must survive pending
headers/previews; only a completed replacement promotes its pixels. Initial
current-request previews still paint progressively. These fields are null for
non-native image owners; ordinary CSS `content` images retain their separate
`content_image` state. `Document::image_current_src(id)` and
`Document::image_complete(id)` expose the native request readbacks in-process.
Inspect these alongside presented screenshots when resizing rather than
assuming a selected URL means its pixels have already replaced the current image.
The current state also covers sparse owners with no allocated request metadata:
an empty selected URL is terminal `broken`, with `complete:true` and no pending
request. Use `replaced_empty_ratio.html` to check the no-alt CSS-sized box and
the nonempty-alt text-flow transition separately. A selected srcset/picture
candidate must not be marked broken merely because the fallback `src` is empty.
Visible GUI verification also exercises `setattr` from an empty source to a
valid SVG and back: natural dimensions and failure state must reset with the
source, without stale pending work. See the dated entry in `cssgaps.md` for
remaining icon/line-box differences and unimplemented error-event task delivery;
these diagnostics do not establish complete image failure/event behavior.
If a decoded fallback is retained after the preferred candidate fails, `pending`
retains that candidate with `state: "broken"`. It is a terminal outcome, not an
in-flight request: `complete` is true and discovery does not retry it. The
fallback remains the current source with its pixels and natural dimensions.
The small red slash is a terminal broken-image indicator, not a loading marker;
it must not appear over a usable retained fallback.

`gradient_gamut_output.html` (also in Demo) checks final sRGB output mapping for
Oklch/Lab curves, longer hue and partial alpha against an ordinary sRGB control.
Compare `.case` at a synchronized viewport, then inspect presented paint:
matching geometry does not prove matching colors. The shared mapper follows
CSS Color 4 binary-search/local-MINDE; the tested Chrome Canvas midpoint matches
channel clipping instead, so the captures differ. The local spec conversion
reference is used for numerical regressions, not a claim of Chrome pixel parity.
With `--profile`, inspect `gradient_interpolation_prepare`; after loading the
static fixture, its count must not rise during unchanged redraws. The verified
release run prepared four curves in 0.791ms total, with no additional preparation
on a later idle read. Ordinary wide-gamut declarations still lose source
precision in byte storage, and are not claimed fixed by this output-only change.

For missing styling, inspect `resource-states`, `stylesheet-slots`, and
`rule-search` together. A page can have no linked stylesheets but still load its
framework with `@import` inside an inline `<style>` slot. Imported rules remain
in that inline slot rather than creating synthetic DOM links. Local rules are
available before the imports finish; later imported prefixes retain the slot's
document order. Compare computed values and screenshots after arrival rather
than treating `linked_stylesheets:0` as evidence that no external CSS is needed.
Complete cumulative replacements of the same inline source/base coalesce within
one stylesheet poll; ordinary linked fragments still append in source order.
`css_handoff_merge` counts consumed updates, while `css_handoff_prepare` includes
worker snapshot preparation. Neither count is the number of rendered frames.

`examples/html/transformed_scroll_snap.html` checks nested scale/translation
and scroll-margin outsets. Request `top:250` on `#vertical` and `left:250` on
`#horizontal` with `scroll-request`; expected snap offsets are 257px and 249px.
Mirror the requests in Chrome and compare `.port,.target`. Presented screenshots
must retain both text labels: matching geometry alone did not detect a local-
clip-space text-culling defect. The integration pixel regression covers direct
replay and retained rendering as well as the public scrolling tests.

`examples/html/resize_direction.html` isolates CSS resize handles: LTR uses the
bottom-right corner, RTL the bottom-left, and `overflow:clip` has no handle.
Compare their geometry with Chrome and inspect presented screenshots for grip
placement. RTL horizontal resizing grows when dragged left; logical resize
axes still follow writing mode. The scaled and nested-scroller examples exercise
the same CSSOM coordinate transform used by grip hit testing. Wheel-scroll the
container in both axes and mirror its offsets in Chrome before comparing.
Static scaling and rotation have local-CSS-pixel drag regressions; animated or
changing transforms during a drag remain a separate compliance gap.

`examples/html/sampled_transform_geometry.html` uses paused animation samples
for transform, individual translate/scale/rotate and replacement with none.
Compare `.box` to check sampled client rectangles and inspect presented/Chrome
screenshots to check painted placement. CSSOM, hit testing and retained paint
share the sampled-matrix helper. Transform-only samples do not require layout;
changing transforms during an active resize remain a separate gap.

| Command | Example |
|---------|---------|
| `click` | `{"cmd":"click","selector":"#btn"}` or `{"cmd":"click","x":100,"y":200}`; optional `ctrl`, `shift`, `alt`, `meta` booleans are carried on both press and release (for example Shift range selection or Command toggling). |
| `hover` | `{"cmd":"hover","selector":".menu"}` |
| `pointer` | `{"cmd":"pointer","phase":"down","x":100,"y":200}`; send `move` and `up` to reproduce real drags through `BrowserView`. Coordinates are page-viewport CSS pixels. Accepts `button` (default 0) and `ctrl`, `shift`, `alt`, `meta` modifiers on press/release. Returns the changed flag and selected rendered-text ranges (`node_id`, UTF-8 byte `start/end`, text). Native and embedded modes share the input path. Returned text can be sensitive; use only on a trusted debug connection. |
| `type` | `{"cmd":"type","text":"hello"}` |
| `control-state` | `{"cmd":"control-state","selector":"input,textarea"}` returns live values (not reset attributes), checked/indeterminate state, caret/anchor character offsets, UTF-16 selection start/end, focus, effective disabled state, caret visibility and element scroll offsets. Available in native and embedded modes. Values can include sensitive form data; use only on a trusted debug connection. |
| `key` | `{"cmd":"key","key":"Enter"}` sends a complete keydown/keyup press in native and embedded modes. Use `"phase":"down"` or `"phase":"up"` to inspect held-key state and release-only activation; default phase is `"press"`. Accepts `ctrl`, `shift`, `alt`, and `meta`, e.g. `{"cmd":"key","key":"ArrowLeft","shift":true}` to extend selection. |
| `force-state` | `{"cmd":"force-state","selector":".item","state":"hover"}` |
| `cancel-input` | `{"cmd":"cancel-input"}` disarms held keys, pointer activation, control/selection/scrollbar drags and child-view input without synthesizing a click or release. Native and embedded modes call `BrowserView::cancel_input`; native focus loss uses the same path automatically. Returns whether pending input changed. This is a host/debug operation, not a WHATWG DOM method. |
| `event-listeners` | `{"cmd":"event-listeners","selector":"button"}` — event listener summary for the matched node |
| `media` | `{"cmd":"media","selector":"video","action":"state"}`; actions: `play`, `pause`, `toggle`, `load`, `seek` with `"time":12.5`, `volume`/`muted`/`rate` with `"value"` |

For WebM playback with `--profile`, `media_open` measures source opening
(HTTP headers/connection or local file open), `media_read` measures network body reads,
`media_buffer_read` measures the demuxer's reads/waits on the growing spool,
`media_demux` measures container parsing, and `media_video_decode` /
`media_audio_decode` measure codec work. Reads exclude playback pacing and
queue backpressure; open/read times include network waiting and are not an
estimate of reqwest CPU overhead. Concurrent videos contribute overlapping
totals. Body-read errors retain their underlying error details.

Managed WebM/WAV HTTP sources download on an independent worker into a
disk-backed growing spool. Decoder pacing cannot stop the network reader;
each seek/loop opens an independent cursor over the same delivered bytes.
With caching enabled, complete responses are atomically published to the
ordinary URL cache and can be reused on subsequent navigation. Partial/error
bodies never become cache entries. Private temporary spools are removed when
their source and readers are released, without holding whole media files in RAM.
Transport reads retry up to three consecutive timed-out waits on the same
response; a successful read resets that count. Persistent failure remains a
terminal error, not an endless retry. Cancellation or a seek revision ends a
decoder wait; a seek does not restart the download. HTTP header acquisition
uses the shared client's timeout with up to three retries for transient
timeout/connect failures. At most four media downloads per origin are active;
waiting admission is cancellable and different origins are independent.
Terminal diagnostics retain the underlying transport's debug details.
MP4 URL/HLS paths remain separate.
Video decode admission prepares a
first preview even offscreen, then suspends continuous decoding outside the
retained viewport band; it does not pause audio or the media clock. On return
to view, WebM catch-up uses the current clock, including silent tracks.

Decoded pixels with `readyState:4` do not prove they are visible: inspect
`paint-dump` and covering elements' computed styles. On the DeepMind Gemini
page, a silent VP9 video was covered by a full-size button whose `all:unset`
reset was skipped; its UA background was above the video's image command.
Compare that button's background, border, appearance and padding with Chrome
before attributing a blank presentation to an unrelated audio codec error.

### Local WebM Decoder Profiling

The same profiler accepts supported Matroska tracks, including PCM integer
little-/big-endian and IEEE little-endian float samples. PCM requires the
container's BitDepth field. WAV and Matroska now share webmedia's PCM sample
converter. PCM decoding does not substitute for compressed Opus/Vorbis decoding.
Playback failure messages identify codec, sample rate, channels and bit depth;
they do not print codec-private payloads. Audio decode failure disables that
track independently of video; a supported video still needs browser-clock
wakeups and presentation rather than relying on pointer input.

For Opus, inspect packet framing separately from the codec's configuration.
Configuration 31 (fullband CELT, 20 ms per frame) supports multiple frames per
packet through the same persistent synthesis state, including all four RFC
6716 framing codes and the 120 ms packet limit. PCM support does not imply
support for other Opus configurations, SILK/hybrid or multistream.
The webmedia regression `multiframe_music_packets_preserve_sequential_synthesis_and_bounds`
checks framing/state continuity. Its ignored
`public_opus_webm_music_matches_whole_reference` test accepts
`WEBMEDIA_OPUS_WEBM` and `WEBMEDIA_OPUS_REFERENCE_F32` (48 kHz stereo f32le)
for a complete soundtrack comparison, including codec delay/discard padding.
That test also decodes the video track when present; debug builds can be slow.
A one-second non-silent 40 ms-packet stereo fixture passed with exact duration
and relative RMS error 0.00001038. These are decoder checks, not proof of GUI
playback timing or support for every Opus mode.
The cached Gemini soundtrack, isolated by remuxing its original audio packets
without re-encoding, completes 5,894,000 stereo frames at exact duration with
no Unsupported errors. Its relative RMS error 0.00104774 still fails the
existing 0.001 oracle limit. Do not treat successful packet decoding as proof
that the synthesis-accuracy check passes or relax the limit to hide it.

To isolate codecs from network delivery, frame queues and GUI/compositor work,
save the exact selected media URL locally and use the reusable decoder example:

```sh
cargo run --release --example media_profile -- /path/to/video.webm --iterations 3
```

For a local MP4, select the container explicitly (the profiler does not infer
it from a possibly incorrect filename):

```sh
cargo run --release --example media_profile -- /path/to/video.mp4 --container mp4 --iterations 1
cargo run --release --example media_profile -- /path/to/video.mp4 --container mp4 --iterations 1 --max-video-packets 24 --frame-output /tmp/last-frame.png
```

The MP4 mode uses the same incremental demuxer, AAC decoder and video packet
decoder as playback, without network, device-clock pacing or bounded playback
queues. It reports independent track decode times, packet counts, terminal
error sample numbers, EOF completion and whether video output was actually
observed. `--max-video-packets` stops at a positive video packet count and
reports `complete_input:false`; it is not a full-file success result. A frame
file is written only if a decoded frame exists (`frame_output_written`).
The incremental demuxer's existing input bounds still apply; this tool does
not reproduce the browser's seekable HTTP-range source implementation.

A null terminal error is not proof of successful video decoding: recovery may
skip unsupported reference pictures and all their dependants. Inspect frame
counts and `video_output_absent_at_eof`; use the existing
`WEBMEDIA_TRACE_RECOVERY=1` environment switch for the exact recovery reason.
The saved Virgin Galactic MP4 consumes all 479 video and 862 audio packets in
this tool, emits AAC PCM but zero video frames, and traces
`Unsupported("CABAC IDR header shape")` at reference sample 0. Its H.264 Main
SPS uses POC type 2, currently rejected by the CABAC header parser. These are
decoder diagnostics, not a claim that playback or this codec gap is fixed.

It uses webmedia's same incremental WebM demuxer and independent packet
decoders as playback, consumes the complete file, and emits JSON with file-read
and demux time, video/audio decode time, per-call median/p95/max, frame counts,
timestamp range, dimensions and terminal audio errors. Frames are released as
they are decoded; only the last video frame is retained. `--chunk-bytes N`
changes streaming chunk size and `--frame-output /path/to/last.png` saves that
last frame outside the measured decode interval for reference comparison.
`WEBMEDIA_VP9_PROFILE=1` additionally enables the existing decoder's entropy,
reconstruction and filter phase timings. This is an explicit diagnostic tool,
not a hidden browser probe or a substitute for GUI profiling. CPU call times
include scheduler preemption; repeat measurements on a busy machine. A decode
rate above the source frame rate does not prove smooth GUI presentation, and
an audio decode failure does not establish that the video track failed.

On 2026-10-13, the exact Gemini Chromium (1280x720) and Physical AI (1920x1080)
poster WebMs completed all 268/190 frames without errors across three release
runs. Decode-only throughput was 193-197/85-93 fps against 24 fps sources;
both files have no audio track. Independent FFmpeg counts agree. This isolates
these two files from the other page videos that report unsupported audio;
it does not certify all VP9 streams or establish smooth browser presentation.
A later 4 KiB-chunk run under heavier machine load fell to 39 fps with 58 ms
p95 and 99 ms max decode calls, still completing all frames. Compare repeated
runs under matching conditions; do not treat the higher numbers as guaranteed
frame deadlines or confuse a slow call with a codec's terminal failure.

A subsequent three-run measurement while the machine was building returned
69-71 fps for Chromium and 32-37 fps for Physical AI (4 KiB chunks). Physical
AI's p95 calls took 43-53 ms, exceeding its 24 fps source's 41.7 ms frame
budget, despite completing every frame. Chromium's maximum call reached
107 ms. These measurements identify decode/scheduling spikes as a possible
jitter contributor, but do not reproduce a permanent decoder stop. File
reading and demuxing together took under 6 ms per run; the local timings do
not measure HTTP performance.

`media` responses also expose `paintFrame` (`hasPixels`, stored `pixelWidth` /
`pixelHeight`, presentation dimensions and `externalOverlay`) and
`pendingVideoFrames`. These distinguish a running media clock from an image
actually available to paint, and software paint from a native overlay. Pixel
storage may contain a poster, so `hasPixels` alone is not proof of decoded video.
No pixel buffers are copied or serialized by this inspection.
`paint-dump` text commands also expose `color` as `[r,g,b,a]`, allowing
comparison of recorded paint colors with computed styles without reading pixels.

For video surrounds, inspect `css` on `video` with
`props:"background-color,border,object-fit,width,height"` separately from
`media ... action:"state"`. The native control rail is player painting, not
an authored CSS border. `currentTime` and `duration` are playback metadata;
a paused video need not advance its readout. An opaque image command covering
the video box prevents the player's fallback fill from showing through it.

For image sampling, open `examples/html/image_rendering.html` in a paired GUI.
Inspect `.case,img,.background,.border,svg,image` with
`props:"image-rendering,width,height"`. The pixelated section changes to `auto`
on hover; `hover` followed by a presented screenshot verifies retained repaint,
while `profile` distinguishes paint damage from layout. The fixture covers
fractional-size element/background images, raster border images and an SVG image.
Compare `.case` geometry, but inspect pixels separately: the SVG descendant's
inspection geometry remains different, and Chrome's interpretation of the
nonstandard WebKit compatibility value is not a standard pixel reference.
Source pixels are shared; sampling policy changes must not refetch or duplicate
the bitmap. Default auto keeps the ordinary optimized replay paths.

For filter-image cascade, use `examples/html/image_filter_sampling.html`.
Inspect `svg,defs,feImage` with `props:"image-rendering,width,height"`; the four
primitive values should be auto, pixelated, auto, pixelated. In Chrome, use
`chrome-eval` with `Array.from(document.querySelectorAll('feImage'),n=>getComputedStyle(n).imageRendering)`.
The first referencing shape is pixelated but its filter definition is not:
properties inherit down the filter definition tree, not from that shape.
Compare `.case` and inspect screenshots separately. Projected tag casing and
zero descendant geometry still create comparison mismatches, and Chrome's
filter resampling differs in this fixture; do not treat matching root boxes or
computed keywords as complete filter-pixel parity.

`svg_filter_graph.html` separates named-result branches, last consumers,
immutable SourceGraphic/SourceAlpha, omitted secondary inputs and empty merges.
It also includes a filtered child inside a filtered group: the child filter
must remain active while the parent's own filter is bypassed for source paint.
Use presented screenshots to inspect the actual filter outputs, not only SVG
root geometry. With `--profile`, `svg_filter_graph` measures graph evaluation;
`svg_filter_copy` measures copy-on-write input cloning and
`svg_filter_copied_bytes` counts bytes cloned by graph ownership (not kernel
output allocations). `svg_filter_alpha` measures lazy SourceAlpha construction.
`svg_filter_color_convert` measures color-space buffer conversion, while
`svg_filter_color_table_init` measures its one-time transfer-table setup.
These phases are disabled with the rest of profiling by default. Color-space
interpolation and primitive subregions remain separate conformance work.

`svg_filter_color_spaces.html` pairs filtered output with authored reference
colors: halving white in default linearRGB produces approximately 188, while
halving it in sRGB produces 128. A primitive override changes its operation
space independently of the inherited filter definition. Open a cached paired
GUI and inspect presented paint; comparing the SVG root rectangle alone cannot
verify filter colors. The current filter kernels use premultiplied RGBA8, so
linear-space quantization remains a fidelity limitation even with correct
transfer curves and alpha preservation.

For SVG image publication, open `examples/html/svg_resource_slots.html` in the
GUI with `--cached --chrome --profile`. Its cases cover inline `image`, `feImage`
and a decoded SVG image document containing another image. Compare `.case`
geometry, then inspect presented screenshots: DOM comparison alone cannot
verify SVG filter pixels. Remote references are fetched by resource workers,
not by native SVG paint. A preview/final image arrival replaces a retained slot
revision and repaints its owner's bounds. `image-states` reports owner requests
and failures, but zero bitmap bytes on a decoded SVG owner does not mean that
the native SVG document is missing. Inspect `paint-dump` and pixels as well.
The second square also checks filter-image geometry: its default primitive
subregion equals the filter region, not the loaded image's intrinsic dimensions.
At the fixture's 160px CSS size it must fill 160px, with the SVG viewBox transform
applied. Unit regressions additionally cover translated groups, explicit
user-space and object-bounding-box subregions at DPR 1/2. The third square remains
empty in secure SVG image mode because external file references are disabled;
this is distinct from a still-pending inline SVG resource.

### Mutation
`examples/html/tab_stops.html` (Demo: Tab Stop Layout) is the permanent fixture
for position-dependent tabs, preserved whitespace, and intrinsic sizing. Run
the GUI with `--chrome`, then compare `.probe,.marker` with `--sync-viewport`.
Inspect `lines` for `#wrap,#hang-right,#hang-forced,#hang-overflow,#minimum` and
capture native/Chrome screenshots too: matching element boxes does not prove
matching glyph positions. The wrapped C must start at byte 5 and line-local x=0;
the narrow right-aligned case retains its fitting width, and the min-content
case is as wide as its widest word (BB), not its 40px tab interval. Font-dependent
advances are fixture measurements, not universal constants. Repeat after live
`white-space` and width mutations to check that cached line geometry refreshes.

`examples/html/whitespace_boundaries.html` (Demo: Whitespace Boundaries) extends
these checks to closing inline borders/padding/margins and nested spans. Compare
`.probe,span`, then inspect screenshots and `lines`: a narrow trailing edge must
not create an empty second line; `#following` must wrap B, not the edge.
`#minimum-split` checks that preserved whitespace still separates intrinsic
segments across text nodes. The nested parent's content bounds must include
its child's border, while its own padding is added only once. Change and restore
`#nested-edges .border`'s `border-right-width` in both engines to check retained
fragment invalidation without reloading the document.

`table_caption_intrinsics.html` (Demo: Table Caption Intrinsics) checks floated
anonymous table cells with a bottom caption. Compare `.host,figure,figure a,img,figcaption`
and inspect used widths, line caches and screenshots; the collapsed table's
computed 1px borders contribute half-widths to used geometry. For this authored
fixture, both engines report a 259px used content width and 260px outer width.
Do not change expected content width without accounting for those used borders.
`line_box_metrics.html` (Demo: Line Box Metrics) checks atomic margin boxes at
zero/tight/normal/tall line heights and a 14px/1.4 fractional text block. Compare
`.row` and query `lines`; negative leading must not shrink the image's margin
box, and the four text lines remain 19.6px apart rather than rounding to 20px.
The comparison includes descendants, so image display/overflow and BR client
rectangles can still report independent differences even when row geometry
agrees. These are not pixel-equivalence checks.

`examples/html/empty_inline_metrics.html` isolates empty inline owner leading,
padding/borders, wrapped ancestor struts and phantom lines. Compare `.row` and
inspect `lines` to distinguish line-box heights from font-box fragments. An
empty span beside real text retains font-height geometry, including when its
children are hidden or positioned; an undecorated empty-only row stays zero
height. The fixture's `#out-of-flow-owner` covers that distinction. This does
not imply identical native/Chrome font metrics or vertical positions.

| Command | Example |
|---------|---------|
| `setstyle` | `{"cmd":"setstyle","selector":"h1","prop":"color","value":"red"}` |
| `setattr` | `{"cmd":"setattr","selector":"img","name":"src","value":"new.png"}` |
| `set-text` | `{"cmd":"set-text","selector":"h1","text":"New Title"}` |
| `add-class` | `{"cmd":"add-class","selector":"body","class":"dark"}` |
| `remove-class` | `{"cmd":"remove-class","selector":"body","class":"dark"}` |
| `toggle-class` | `{"cmd":"toggle-class","selector":"body","class":"dark"}` |

### Performance
| Command | Example |
|---------|---------|
| `perf` | `{"cmd":"perf"}` — current browser-view load state for the active tab |
| `profile` | `{"cmd":"profile","limit":20}` — cumulative phase count/total/max timings and slowest resources; add `"reset":true` to start a new measurement window. Standalone GUI: `"input_timeline":true` opts into the bounded input/paint timeline below. With `--profile`, `"group_raster_cache":false` selects canonical uncached group replay for same-build comparisons; `true` restores retention. `"group_raster_diagnostics":true` additionally attributes misses and actual evictions; its extra scans are off by default and must stay off for timing comparisons. The response reports both modes. These switches have no effect without profiling. |

`inline_text_collect` measures flattening a block's rendered text for line
positioning and paint. The inline formatter collects one lazy snapshot per
layout pass, not one complete block string per line. Other paint callers also
contribute to this phase. As with all profiling, it is disabled by default.
| `bench` | `{"cmd":"bench","n":5}` — cascade/layout benchmark |
| `bench-progressive` | `{"cmd":"bench-progressive"}` — above-fold vs full |
| `bench-render` | `{"cmd":"bench-render","dy":500}` — live BrowserView paint/scroll/cached-paint benchmark in the GUI path |
| `display-list-stats` | Paint command counts, including `fixed_boundaries` and whether fixed content can be `segmented` into retained compositor layers |
| `network` | `{"cmd":"network"}` — resource count |
| `measure` | `{"cmd":"measure","from":"#a","to":"#b"}` — distance |
| `step` / `tick` | `{"cmd":"tick","ms":100}` — advance debug timing/state in scripted sessions |

Environment flags for frame diagnostics:

```bash
WEBCORE_TRACE_IDLE=1 cargo run --release -p browser -- --cached https://example.com
WEBCORE_TRACE_RENDER=1 cargo run --release -p browser -- --cached https://example.com
```

`WEBCORE_TRACE_IDLE` reports why the engine requested work (`stylesheet`, `image-layout`, `image-paint`, `font`, `css-animation-paint`, `css-animation-layout`, `animated-image`, etc.) and whether more timed work is pending. `WEBCORE_TRACE_RENDER` splits each render into display-list build and replay time, reports whether the renderer-owned backing surface was reused, and counts paint segments retained across a display-list rebuild.

`--profile` is disabled by default. It enables the page-load timing lines on stderr, records timing across loader and rendering threads, prints a cumulative console summary every five seconds while the GUI draws, and enables the `profile` debug command:

When the GUI demo starts with a URL, it now begins `BrowserView` navigation before
creating the native window. Its webcore loader can fetch while the window and
toolbar are initialized. Navigation also starts the loader before rebuilding
the demo toolbar. This does not bypass the normal streaming loader or change
navigation on an already open tab.

```bash
cargo run --release -p browser -- --cached --profile --debug-port 9222 http://localhost/websites/foxnews.html
python3 examples/debugclient.py send 9222 '{"cmd":"profile","limit":10}'
python3 examples/debugclient.py send 9222 '{"cmd":"profile","reset":true}'
```

Within `frame_update`, `frame_animation_bounds` measures previous CSS effect
damage collection, `frame_css_animation_sample` measures CSS animation and
transition sampling, `frame_svg_animation_sample` measures SVG timing/sampling,
and `frame_media_tick` measures playback-control synchronization and media clock
ticking. These are inclusive timing splits, not additional scheduling or
decoding. They remain disabled when profiling is off. Use them when idle-frame
work is much larger than cascade, geometry or raster work.

`layout_grid`, `layout_flex`, and `layout_intrinsic` split out grid/flex layout
and paired intrinsic-size queries within `geometry_boxes`. They are inclusive
and can overlap through nested layout calls.
The `frame_paint_resource`, `frame_paint_animated_image`,
`frame_paint_css_animation`, `frame_paint_svg_animation`, and
`frame_paint_video` profile counts identify why streamed frames requested
paint; `frame_paint_other` counts paint requests without one of those sampled
causes (for example a host event). These are event counts, not elapsed time,
and multiple causes can be recorded for one frame.
The slowest per-node grid/flex totals appear as `layout-grid` and `layout-flex`
resources with node ID, call count, slowest call, and cumulative inclusive time.
`layout-box` reports the slowest general box layout calls, including block and
inline work, after the clean-layout skip check.
Locate the node ID in `dom-tree`, then inspect its selector with `computed`.

The profile reports HTML load and streamed parse, CSS load and parse, image load and decode, resource polling, cascade, geometry, frame updates, display-list recording, tile raster/composite, direct replay, full render, demo-browser draw, and `scroll_paint`. `css_math_parse` measures parsing math expressions, not context-dependent layout evaluation. `display_list_record`, `display_list_segments`, and `display_list_retain` break down the inclusive `display_list` phase. Parallel cascades similarly report `cascade_flatten`, `cascade_match`, and `cascade_apply` within `cascade`. `cascade_apply_style` measures per-element matching, inheritance, and computed-style work; `cascade_apply_counters` measures subsequent counter and pseudo-element work. The style phase is split into `cascade_apply_setup` (including `cascade_apply_init`, `cascade_apply_matches`, and `cascade_apply_variables`), `cascade_apply_color_scheme`, `cascade_apply_rules`, and `cascade_apply_finalize`. Variable work is split into `cascade_apply_var_scope`, `cascade_apply_var_resolve`, and `cascade_apply_var_checks`; `cascade_apply_inline_parse` measures inline declarations and `cascade_apply_var_clone` measures inherited-map copies within the scope phase. `cascade_apply_var_resolve` runs only for elements with local custom-property declarations; inherited computed values need no second resolution. These phases exclude child traversal and are recorded per element only when profiling is enabled, so their counts are element visits rather than cascade passes. Each phase has `count`, cumulative `total_ms`, and slowest `max_ms`. `scroll_paint` measures from the first wheel, scrollbar, or programmatic scroll change awaiting a frame through completion of the next viewport paint; it includes scheduling delay but not OS compositor presentation. Divide `total_ms` by `count` for the mean scroll latency, and use `max_ms` to spot freezes. Resource entries are the 128 slowest observed document, stylesheet, and image loads, with URL, bytes where known, source, and elapsed time. `network` means an actual HTTP request; `load` includes cache/local/document delivery; `network+consume` includes streaming CSS callbacks and parsing. Phase timers are inclusive and can overlap, so do not add their totals to infer page wall time. The profiler resets on navigation; `"reset":true` also clears the current window without navigating. Use a release GUI run for realistic scroll timings.

For streaming startup, `navigation_to_content_paint` measures from preparation
of the navigation to the first document render, excluding placeholders and OS
presentation. It is not a formal first-contentful-paint metric. `html_parse`
measures parser work; `html_apply` measures applying prepared mutations on the
GUI thread. `full_cascade` times actual full-cascade work, rather than only
counting layout decisions. `css_handoff_prepare` measures the worker-side
stylesheet copies, while `css_handoff_merge` and `css_handoff_index` expose GUI
installation and index rebuilding. `css_handoff_aggregate` separates actual
ordered/unordered aggregate reconstruction, `css_handoff_variables` measures
viewport variable finalization (including its index rebuild), and
`css_handoff_shadow` measures refresh of changed linked sheets in shadow roots.
These inclusive timers overlap; variable finalization is not pure custom-property
resolution, and must not be added to its enclosing merge total. Slow
`cascade-match` resource entries identify the document, node count, and rule
count of parallel matching passes.

With the existing `--profile` gate, stylesheet finalization also reports these
coarse stages; none places a timer inside a rule/declaration loop:

| Phase | Work included |
|-------|---------------|
| `css_finalize_definitions` | Registration and keyframe finalization at viewport variable-resolution entry. |
| `css_index_authenticate` | Active layer-order calculation/comparison and complete indexed-prefix source/storage authentication. Runs on clean-index hits too. |
| `css_index_rebuild` | Actual index reconstruction after the clean-index return: layer ranks, classifications, selector buckets, declaration compilation, source snapshots and aggregate flags. |
| `css_root_variable_match` | Root-candidate media matching and existing preparation/output authentication. Includes preparation hits. |
| `css_root_variable_capture` | On a preparation miss, bounded input capture, previous preparation retirement and variable-map clearing. |
| `css_root_variable_resolve` | On a preparation miss, both cascade sorts, declaration collection, canonical resolution and bounded output capture. |

The index phases cover every selector-index rebuild caller, and variable stages
cover worker as well as owner calls. Their global totals are not an exclusive
breakdown of one `css_handoff_variables` sample; compare counts and maxima and do
not add overlapping owner/worker or enclosing totals as page wall time. Disabled
profiling uses the existing `profile::span` path without clock reads.

With profiling enabled, `WEBCORE_PROFILE_CASCADE_RULES=1` adds bounded
`cascade-rule` resource entries for aggregate rule-match time and attempt count,
including the document, rule index and original selector. Leave it unset for
normal timing comparisons: per-match timers are diagnostic overhead.
`WEBCORE_DISABLE_HAS_CACHE=1` disables relational-result reuse for a cache-on/off
comparison with the same executable. The default cache lasts only for an
immutable parallel matching batch, retains both positive and negative `:has()`
results, and bounds each batch to 4,096 entries and 512 KiB of selector payload
(map/entry overhead is additional). No results survive DOM or interaction-state
updates. The ignored `benchmark_relational_cache_gmail` unit benchmark alternates
cache-on/off passes over the same saved Gmail DOM and asserts all match buckets
are identical; run it explicitly with `--ignored --nocapture`.
`WEBCORE_TRACE_FONTS=1` separately enables per-source font preparation messages.
Profiling alone does not print each font URL; a preparation message can describe
a shared-byte cache hit rather than a new download.

Streaming does not wait for HTML EOF before painting. Prepared head styles can
publish the root canvas background before the body arrives, without painting
head descendants or creating hit targets. Ready body content receives bounded
progressive layouts while more HTML downloads. Inline style blocks use the CSS
parse worker pool; their results retain document slot order, and stale source
or base-URL results are discarded. Inactive-media inline sheets defer parsing
until their media condition matches. Later resource arrivals still invalidate
the affected styles and layout; an early paint is not a frozen style snapshot.

Prepared HTML batches with no document mutations are coalesced on the parser
worker rather than filling the GUI queue. Closing-token notifications are
ignored by the absolute-path consumer; the parser still processes the tags.
Source-byte totals carry into the next real batch or completion, including
incomplete raw text at EOF. Byte-only progress does not request layout/redraw.
With profiling enabled, `html_empty_batches` counts coalesced batches and
`html_parsed_handoff` measures output-channel send time, including backpressure
but excluding wake callbacks. These do not measure network-read time.

`svg_raster` is nested in `display_list_record`. `svg_raster_key` measures
SVG raster-cache lookup key construction; `svg_raster_tree_key` and
`svg_raster_dom_key` separate SVG source hashing from computed DOM style hashing.
`svg_raster_paint` measures actual native SVG
painting (including text and `foreignObject`), and `svg_raster_hit` /
`svg_raster_bypass` count retained hits and dynamic content that skips caching.
### Retained Picture Comparisons

The standalone browser can compare the same bounded picture cache with native
and software composition. These paths remain opt-in:

- Original software path: `WEBCORE_DISABLE_GPU=1`.
- Shared retained software composition: `WEBCORE_DISABLE_GPU=1 WEBCORE_RETAINED_CPU_PICTURES=1`.
- Native picture composition: `WEBCORE_ENABLE_GPU=1 WEBCORE_RETAINED_PICTURES=1`.

Use `--profile` and the same viewport, DPR, loaded resources, and interaction
sequence. `WEBCORE_TRACE_RETAINED_PICTURES=1` emits at most eight eligibility or
reuse transitions, including unsupported-content fallbacks. Do not infer cache
activation from the GPU backend alone. Unsupported pictures use normal replay.
Inspector mode disables picture extraction. Neither switch changes the default
software path.

Both retained paths share eligibility, raster and prefix caches, font/content
invalidation, and fractional translation policy. Native composition reuses
immutable background and picture uploads. Font shaping and initial rasterization
remain CPU work; this is not GPU font shaping. The software path exports no native
pictures and composites through the shared picture primitive.

Sample `profile` before screenshots. Use `{"cmd":"screenshot","presented":true}`
to avoid changing render scale during a measurement. Compare cold startup and
steady-state work separately; counts and call-return times are not presentation
fences or measured display FPS.

For slow first paint, keep the startup profile (do not reset it before sampling).
`font_system_setup` measures local font-system construction and generic-family setup;
`font_system_prepare` measures background system-font discovery. It may overlap
document loading and painting; its elapsed time is not a window-thread stall.
GUI startup paints with a small real fallback font when discovery is pending;
the completed baseline is merged without discarding page fonts, followed by a
text-geometry update before the next paint.
`platform_software_setup` measures the fallback context/surface setup;
`platform_native_setup` measures optional native backend creation. Native setup
returns immediately when software is requested. First uploads and image creation
are separately reported by `platform_upload` and `platform_image_create`.
`platform_buffer_acquire` separates software buffer acquisition from pixel
conversion and presentation. These distinguish startup stalls from repeated
rasterization; they do not establish that a native context can move threads.

### Software Presentation Comparison

`examples/software_present_probe.py PORT OUTPUT.json` measures an already-open
release browser at verified 1280x900 DPR1 and 3200x2000 DPR2 window sizes. It
resets profiling only after resources settle, takes five-second samples, saves
presented-frame captures and quits that diagnostic window. Use `--pages` and
`--scales` to narrow a run. The active tab title and generated error heading are
checked: a connection-error page must not count as a successful site sample.
Run `python3 -m unittest discover -s examples -p test_software_present_probe.py`
to verify this admission check.

On macOS the software route presents through Core Animation by default. The
framebuffer is split into 64-row strip layers and only strips whose bytes
changed are replaced, so Core Animation colour-matches only changed rows instead
of the whole window each frame. It retains authenticated unchanged page pixels
under an opaque chrome picture, keeps page rasterization on the CPU and does not
enable native video or scroll extraction. `WEBCORE_SOFTWARE_FRAMEBUFFER_PRESENT=0`
selects the Softbuffer route for comparison; failures also fall back to it. Captures represent the application framebuffer,
not an independent OS compositor readback. Blank-page idle measurements are not
first-correct-page or input-latency results; animated browser chrome is real work.

### Font Selection Trace

To identify a slow uncached inline shaping request, launch a release browser
with `WEBCORE_PROFILE_LAYOUT_SELF=1` and `--profile`, then navigate from an
already-open window. Request `{"cmd":"profile","limit":128}` and filter resource entries by
`source == "slow-context"`. An `inline-shape-buffer-work` request taking at
least 10ms records bounded JSON containing text, requested family/attributes,
font scope and resolved spans. The context belongs to the originating profile
epoch; navigation or a profile reset must not relabel old work as new work.
With Cosmic 0.19, setters are lazy. `inline-shape-set-rich-text` includes the
explicit shaping flush before retained glyphs/carets enter the cache; a fast
setter alone is not proof that shaping was completed. Canvas paint also flushes
pending layout before reading runs. The RTL incompatible-font-span ordering
issue remains open in cssgaps.md; the dependency upgrade is not its fix.

`inline-shape-prepare-weight` and `inline-shape-set-rich-text` separate the
two stages. These are inclusive elapsed timings, not CPU attribution.

Text, family, feature and span counts are capped; original lengths and
truncation flags are retained. This is diagnostic input, not a complete replay
fixture. It can include page text, so review it before sharing. Neither normal
profiling without the self-profile flag nor disabled profiling formats these
contexts. Disabled child spans also avoid profiler and clock calls. Keep this
extra instrumentation off during ordinary performance comparisons.
The shared slowest-128 resource reservoir can evict contexts, so a missing
entry is not proof that no slow request occurred. The context's own duration
is sampled before serialization; enclosing span totals also include the
diagnostic serialization and recording overhead.

Shared composite-face regressions run with
`cargo test --lib fonts::selection_tests`. They use the existing licensed font
fixture with synthetic variable-axis and disjoint character-map tables, covering
same-family subsets, descriptor matching, unicode-range intersection, declaration
order and bounded generation-safe caches. No downloaded website font is needed.
For a trusted local variable Latin WOFF2 that contains `Devenez`, the opt-in
downloaded-font probe can be run separately:

```sh
WEBCORE_FONT_SELECTION_PROBE=/path/to/local-variable-latin.woff2 cargo test --lib downloaded_variable_font_selection_probe -- --ignored --nocapture
```

It validates decoded coverage and preferred-family weight selection, not layout
or font licensing. Do not commit the downloaded font as a regression asset.

`{"cmd":"font-info","selector":".autonym[lang=fr] a"}` is a read-only,
on-demand native GUI inspector. It reports the renderer's current generic-family
maps, CSS family stack and effective weight/style/stretch query, selected face
ID/PostScript name/source/collection index, and raw font metrics in font units
plus their unrounded CSS-pixel scaling. Binary sources report only byte counts,
never font bytes. No styles, generic maps, layout, selection, or page state are
changed; normal font/shaping caches may be populated. The debug server remains
opt-in and no font inspection runs unless the command is requested.

Each descendant text node is independently reshaped using its current computed
family and face attributes, reporting actual primary/fallback faces, glyph
counts, advances, and line-relative UTF-8 cluster ranges. These are diagnostic
reconstructions, not the page's cached inline runs: whitespace processing,
cross-node shaping, layout wrapping, and other shaping features can differ.
Reconstruction now uses the browser's shared CSS font-span builder, including
unicode-range face selection and registered `@font-face` feature defaults.
`shaping.feature_spans` reports each span's text and applied `{tag,value}` pairs,
bounded to 32 spans and 32 tags per span. `feature_spans_truncated` and each
span's `features_truncated` explicitly identify omitted data. Element-level
`font-feature-settings` now reaches these reconstructed attributes as well as
HTML measurement, caret and paint requests. Font-variant synthesis and other
font properties remain separate integration gaps; do not infer their support
from a feature tag or an ordinary geometry comparison.
Responses are bounded to 32 matching elements, 32 text nodes per element, 2048
characters per text node, and 256 glyph cluster records per text node; truncation
is explicit. Source paths and text can be sensitive: use a trusted connection.

`examples/html/font_face_features.html` (also in Demo) compares default,
disabled and enabled local Arial/Liberation Sans faces, plus an element-level
override and disabled-face value/placeholder/textarea controls. Compare `.sample`
in the cached paired GUI and inspect `lines` as well as `font-info`. At 48px on
the verified host, the disabled row is 192.09375px in both engines. Default and
enabled rows are 187.66406px native versus 185.015625px Chrome; the office word
is 113.859375px in both, but the following space differs (13.33594px native
versus 10.6875px Chrome). This boundary-kerning discrepancy remains open.
The element-level enable and disable rows now exercise CSS overrides of face
defaults. Compare their applied tags using `font-info`, including the inherited
control rows, rather than assuming matching boxes imply matching glyphs.
The boundary-kerning discrepancy above remains a separate issue.
The current five-span comparison matches the disabled and override-off rows;
default, enabled and override-on rows retain the same 2.64844px boundary-kerning
width difference. All nine controls match by ID, but native default padding,
height and overflow differences remain. The inherited override input reports
offset 9 and a visible caret after End; its presented capture puts that caret
after the final V. This is feature propagation verification, not full control
or pixel parity.
Click the value input and press End; `control-state` must report offset 9 and a
visible caret, and presented paint must put it after the final V. Face descriptor
defaults apply through the same builder to control value, placeholder and caret.

Set `WEBCORE_PROFILE_SVG_FONTS=1` when launching the GUI to log font selection
for CSS text spans (despite the historical SVG name, this includes HTML text).
The `[css-font-match]` entries identify the database, authored family stack,
selected family/face, requested and shaped weights, and whether the face is
monospaced. Output is deduplicated and bounded to 512 unique entries per thread.
It is disabled by default. Use it alongside computed properties and Chrome
comparison to distinguish a wrong font face from a layout-width discrepancy;
family serialization differences alone do not prove a font mismatch.

`WEBCORE_PROFILE_TEXT_GLYPHS='text substring'` additionally traces the glyphs
actually shaped for matching text runs. It reports the selected face, advances,
raster size, cached/fresh bitmap bounds and pixel equality. This can reveal
fallback after the preliminary fontdb query. The diagnostic is disabled by
default and bounded to 64 unique font-database/family/text identities per
thread, with at most 32 glyphs per run; fresh raster comparisons make it
unsuitable for performance measurements. Relaunch without it for timing runs.

### Bounded Native Input Timeline

For standalone GUI input-to-paint investigations, launch with `--profile` and
`WEBCORE_PROFILE_INPUT_TIMELINE=1`. The environment value must be exactly `1`.
Alternatively, enable it in a running profiled GUI through its debug server:

```json
{"cmd":"profile","input_timeline":true,"reset":true}
```

Read with `{"cmd":"profile"}`; disable with
`{"cmd":"profile","input_timeline":false}`. Profiling and the timeline are
disabled by default. There is no per-event console logging. At most 512 records
are retained; oldest records are discarded. Profile reset/navigation clears the
records, sequence numbers, and dropped count, without disabling the timeline.

The response adds `input_timeline_enabled`, `input_timeline_dropped`, and
`input_timeline`. Each record contains:

- `sequence`, `at_ms`: event order and milliseconds since profile reset.
- `kind`: `cursor_move`, `cursor_leave`, `wheel`, `debug_dispatch`,
  `synthetic_pointer`, `redraw_decision`, `redraw_request`, `paint_begin`, or
  `paint_end`.
- `source`: `native`, `synthetic_hover`, `synthetic_scroll`, `debug`,
  `debug_queue`, `idle`, or `frame`.
- `position`: optional logical `[x,y]`. Native positions are window-relative;
  synthetic hover positions are page-relative, excluding browser chrome.
- `redraw`: optional redraw decision/request flag, not a completed-frame flag.
- `physical_width`, `physical_height`, `dpr`: actual window dimensions and scale.
- `queue_ms`: socket-command enqueue-to-GUI-dispatch delay, otherwise null.

Native timestamps start when the GUI receives the event callback, not when the
OS or an external CGEvent probe posts it. Correlate external posting timestamps
and coordinates separately to investigate pre-callback queueing or coalescing.
`paint_end` means the browser draw/presentation call returned. It is **not** a
Core Animation visibility fence or proof that the screen displayed that frame.
Phase timings and timeline records are separate: use counts to detect extra
draws and the chronological records to inspect scheduling gaps. Unchanged
synthetic hover/scroll commands do not independently request a redraw; ongoing
animations or other idle work may still request one.

The profile's slowest-resource list also includes `svg-raster` entries labeled
with node ID and raster dimensions; `source` distinguishes cache misses from
dynamic paints.

Incremental hover cascades now report `cascade_apply` too, so its subtree walk
can be separated from selector matching and generated-content work.
`cascade_mark_dirty`, `animation_sync`, and `transition_sync` separate hover
invalidation from animation/transition processing inside the cascade interval.

`geometry_boxes` times the recursive box layout, while `geometry_finalize`
times the subsequent scroll-extent calculation, dirty-flag cleanup, and node
index rebuild. These also appear for layout passes that skip cascade, so their
counts can exceed the encompassing `geometry` phase count.
`geometry_container_queries` times the post-layout container-query cascade
within `geometry`, including any additional layout passes it triggers.
`cascade_generated_content` measures counter/generated-content replay after
the normal cascade; it is separate from `cascade_apply` on the parallel path.

`image_decode` also includes background expansion of animated GIF/WebP frames,
not just the initial preview. That work runs on image workers; its elapsed time
must not be interpreted as UI blocking time. Compare it with `frame_update`
and the responsiveness of the presented GUI. For HiDPI paint bugs, capture
`screenshot` with `presented:true`: the default 1x debug repaint can hide a
device-scale clipping error that is visible in the actual window.

Viewport rendering uses cached raster tiles by default. Set `WEBCORE_DISABLE_TILES=1` when comparing against the full-display-list replay path during scroll debugging.
The `fixed_replay` and `content_cache` phases break out fixed-position layer painting and retained-surface copying from `render`.
`raster_image`, `raster_text`, `raster_shadow`, and `raster_layer` break down
executed paint commands inside tile/direct replay. Culled commands are excluded;
`raster_layer` measures opacity/filter/blend/mask allocation and compositing;
`raster_clip` measures clip-mask construction, intersection and stack cleanup.
`raster_clip_mask_build` counts clip-cache misses and measures mask construction,
including parent-mask intersection and bounded cache insertion.
Immutable rectangular/rounded clip coverage is reused across replays on the
rendering thread, with at most 32 MiB retained per thread. Keys include physical
surface dimensions, transforms, both sets of corner radii and parent coverage
identity. Resize or changed coverage cannot reuse the old mask. Nested replay
uses a separate temporary cache rather than borrowing the active replay's cache.
`raster_opacity_push` and `raster_opacity_pop` separate opacity surface setup
and compositing from the inclusive `raster_layer` total; the remainder includes
CSS image-mask, filter, and blend work.
These nested timings must not be added to their enclosing raster/render totals.
Command timing is disabled unless `--profile` is enabled.
When comparing performance runs, also record `viewport`: its `scale` is page
zoom, while GUI `device_scale` is the display's physical-pixel scale. A 2x
display paints four times as many pixels at the same CSS viewport size.

### Chrome Comparison (requires `--chrome`)

`examples/html/relative_selector_anchors.html` checks adjacent/general sibling
relations with descendants, direct child chains, and negative cases that must
not escape their anchor. It is listed as Relative Selector Anchors in Demo.
Use `compare --selector '.anchor, section' --sync-viewport`: all six anchor
borders should be green, with matching inspected style and geometry. Capture
the presented native frame and Chrome separately; this is not a pixel-equality
test. Internal cursor/matcher regressions additionally cover boxes without DOM
IDs, compact sibling identity and cached/uncached matching. Those internal
identities cannot be exercised through Chrome's ordinary DOM query API.

`examples/html/class_tokens.html` checks ASCII class-token boundaries across
nonbreaking, em and narrow nonbreaking spaces, ordinary multi-class attributes,
ancestor matching and filtered siblings. Run `compare --selector .probe
--sync-viewport`: all six boxes should match and have green backgrounds.
Hover `#nbsp`: its border becomes dark without losing the joined class's green
background. Chrome `querySelectorAll('.alpha')` should return only `#ascii`;
the escaped class `.alpha\\a0 beta` matches the joined-token elements.
The `class_token` regressions additionally check streamed HTML, live mutations,
DOMTokenList/query agreement and serial/parallel candidate parity.

`examples/html/attribute_tokens.html` checks quoted operators, escaped strings,
attribute identifiers and modifiers, comment-contained brackets, and invalid
selector-list/feature-query rejection. Run `compare --selector .sample
--sync-viewport`: all five boxes should have green backgrounds/borders, with
matching inspected style and geometry. `~/**/=` must stay invalid after comment
normalization; do not silently merge it into `~=`. The selector streaming test
`selectors_attribute_rules_apply_to_streamed_html_before_completion` checks that
completed rules apply before the HTML document finishes.

`examples/html/mutability_states.html` checks `:read-write`/`:read-only`,
disabled-fieldset legend exceptions and inherited `contenteditable` barriers.
Compare `.probe`, then inspect `.probe:read-write` and `.probe:read-only` with
`css` and `props: "border-top-color,background-color"`. Each selector should
match eight IDs, with green editable and red read-only boxes. Hover `#child`
and inspect its outline without changing its inherited editing colors.
Chrome `chrome-eval` can independently query the two ID lists. The uppercase
input type is Checkbox; the whitespace-padded keyword defaults to Text.
Inspect selector results separately from the still-open UA control-font,
baseline and fieldset geometry differences reported by comparison.

`examples/html/table_spans.html` checks occupied-slot column growth, zero
rowspans and row-group boundaries. Use `compare --selector table --sync-viewport`
and inspect `#last-cell,#next-group`: the final cell must remain visible in the
fourth column, while the next row group's first cell returns to column one.
The `table_grid_streaming_zero_span_grows_when_later_rows_arrive` regression
checks the same behavior across HTML chunks without waiting for end-of-document.
Compare matched geometry separately from implied-tbody/body matching reports.

`examples/html/collapsed_table_origins.html` checks row/group and column/group
border winners, spanning-edge segmentation, ragged rows and RTL ties. Compare the table
IDs and take presented/Chrome screenshots: computed border properties retain
authored values and do not expose the conflict winner. The red row border must
cover the yellow cells, the spanning top edge must split red/blue, and the RTL
internal tie must be red. In `#ragged`, the red row edge and blue table edge
must extend through the unoccupied second column; a missing cell is not a
reason to discard row, column or table border candidates.
A normal two-cell row establishes two column tracks;
a span-only table can trigger browser track merging. Used half-border widths
now contribute to cell and table layout without rewriting computed CSS. The
group table measures 190x90 and the ragged table 180x88 in both engines. Six of
seven fixture tables match outer geometry; the rowspan case remains 186px wide
versus Chrome's 192px. Compare table IDs to avoid implied-tbody matching noise.
Broader geometry/pixel parity is not implied.

`examples/html/default_controls.html` verifies form-owner-aware `:default`.
Read `css` with selector `:default` and props `outline-width,outline-color`;
compare Chrome's `document.querySelectorAll(':default')`. The disabled external
submit, the second form's first submit, checked checkbox and selected option
must match; later submits, unowned buttons and a checked-attribute text input
must not. The focused `default_selector` tests also change form ownership and
verify recascade plus disabled-default implicit-submission behavior.

`examples/html/typed_registration_states.html` exercises registered values in
normal, hover and generated-pseudo cascades. Read `#small,#large` widths, font
sizes and backgrounds with `css` and Chrome's `getComputedStyle`; their shared
declarations must compute independently to 20px/red and 40px/blue. Hover
`.target` to check 7px width, 24px height, 60px left padding and blue background.
For pseudos, Chrome's `getComputedStyle(element, '::before')` exposes the
7px/60px/70px width/height/padding result. The bulk comparison does not compare
pseudo styles, so use the focused cascade tests and presented screenshots too.
The deliberately narrow boxes let text overflow; they are not a page-layout
pixel-parity fixture.

For sticky overflow panes, inspect both scroll offsets: scroll the viewport with
`scroll-request` without a selector, then scroll the pane using its selector.
`computed` reports its independent `scroll.top`; its layout box remains in
document coordinates, not its sticky painted position. Use a presented
screenshot to check the painted clip after scrolling down and back. Ancestor
`contain:paint` clips must not become the viewport origin, and the pane's own
overflow clip must follow its sticky painted position. A useful live case is
`https://en.wikipedia.org/wiki/History_of_cricket_to_1725`, with the pane selected
by `.vector-sticky-pinned-container`.

Input `hover`, `click` and `wheel` coordinates are relative to the page viewport,
not the document. Do not add `viewport.scroll_y` to their `y` values. For example,
after scrolling that Wikipedia article to 600px, `wheel` at `(100,200)` targets
the left pane at desktop widths; `(650,200)` targets the article. Read both
the pane's `scroll.top` and `viewport.scroll_y` after each event. Track clicks
also use viewport coordinates. At a pane's boundary, CSS
`overscroll-behavior:auto` permits the remaining gesture to chain to the page.

The `css` command reads standard properties through the shared CSSOM serializer
in both native and embedded inspection. Each element's property batch uses one
immutable snapshot of the last published animation samples; inspection does not
advance animation time or overwrite underlying cascaded styles. Standard
properties return CSS strings (for example `block` and `240px`), not Rust enum
debug output. Explicit raw diagnostics such as `content-rect`,
`background-loaded` and `svg-fill-stored` remain separate. The owner flushes a
dirty style/layout snapshot once before the batch, not once per property.

`background-image` readback includes stored linear/radial/repeating gradients,
their colors, stop positions and transition hints, and the ordered image list
(including explicit `none` layers). Relative lengths compute in the element's
font/root/viewport context; percentages remain percentages. Extra storage slots
from other background lists are not reported as extra images. No gradient
declaration reparse or layout mutation is needed for this serialization.
Equivalent directions can have different strings (`90deg` versus Chrome's
`to right`); exact authored spelling and legacy gradients still need broader
coverage. URL/string `image-set()` options serialize computed absolute URLs,
resolution descriptors in `dppx`, and MIME types in original candidate order,
including unsupported types. Resource selection separately skips unsupported
types; inspection neither selects by DPR nor mutates the canonical style.
Specified-value readback retains authored descriptors. Quoted image-set URLs in
external sheets resolve against the stylesheet URL, not the document URL.
Generated-image candidates remain a gap. The general comparison does not compare
gradient pixels: use `css`/`chrome-eval` for explicit image values and snapshots
for painting, and retain those limitations in a result report.

`mask-position` and `mask-size` readback computes relative lengths in the same
element/root/viewport context as background geometry. Position keywords become
percentage pairs and numeric zero lengths retain `px`; list order and percentages
are preserved. The computed `mask` shorthand uses those values too. Specified
declarations remain unchanged, and readback does not dirty style or layout.

Linear, radial and repeating gradient `mask-image` values use the same stored
gradient representation and sampling logic as other gradient paint. They do not
schedule an image fetch. Computed readback resolves relative stop lengths and
`currentColor`; specified readback retains the authored gradient. Mask size,
position, repetition, clipping and alpha/luminance conversion apply to these
generated images. `examples/html/gradient_masks.html` is a permanent GUI/Chrome
comparison fixture, including live hover color and repeated mask tiles. The
general comparison checks geometry and styles, not mask pixels; inspect a
presented screenshot for paint. SVG fragment mask references and full transformed
mask conformance still require separate verification.

`examples/html/logical_size_inheritance.html` compares logical size/corner
inheritance and later physical, important and inline winners. Use `css` and
`chrome-eval` for width/min/max and both elliptical radius components. The
cross-axis case intentionally retains the checked-in CSS Logical spec/browser
inheritance discrepancy. The shorter vertical RTL child's Y placement now
matches Chrome, with final used-height mapping and retained relative offsets;
this does not establish full vertical text/layout conformance.

Computed logical margin/padding/inset sides, border width/style/color sides,
inline/block/min/max sizes and corner radii map through the sampled element's
final writing mode and direction before using physical CSSOM serialization.
The same readback applies to generated pseudo-elements. `sideways-lr` maps LTR
inline-start to bottom and RTL to top, unlike `vertical-lr`.
The `writing-mode` readback serializes all five supported keyword values.
`examples/html/sideways_axes.html` compares these cases without depending on
sideways glyph shaping. Logical margin/padding/inset pairs and border-side/axis
shorthands serialize from that same sampled style; a border-axis shorthand is
empty when its two sides differ. `examples/html/logical_shorthand_readback.html`
compares these values, including pair compression and unequal borders. The
border-inline/block width/style/color pairs also parse and serialize, including
asymmetric values, math widths and currentColor. The fixture includes horizontal
and vertical RTL examples. This does not claim complete logical properties or
vertical typography.

#### Whole-page or subtree value comparison

`examples/html/flex_writing_axes.html` checks logical flex starts and reverse
directions. Compare `.box` and its children: each blue 20px square belongs on
the writing-mode/direction-defined edge of its 120px by 80px container. The
related containment fixture checks flexing against the used contained height,
not merely shrinking the container after its items have been sized.
The second section repeats these axes with absolutely positioned children.
Compare `.positioned,.positioned > .child`: static alignment belongs at the
content edges inside the 7px padding, not the padding-box or viewport edges.
Unit checks also cover an unpositioned flex parent, centered/end alignment and
cold/reused layout. This fixture does not cover mixed explicit/auto insets.
The margin section checks zero used `auto` margins for static flex alignment,
authored unequal margins and explicit `left`/`top` offsets. Compare these
containers and their children too; static alignment must not replace authored
insets or expand the margin box using absolute-layout auto-margin absorption.
The final section checks fixed and percentage gutters. Vertical rows use
`column-gap` between items and resolve it against content height; vertical
columns use `row-gap` against content width. Compare `.gaps,.percent-gaps` and
their children. The regression additionally checks gutters between wrapped
lines, where the other logical gap applies.

`examples/html/positioned_flex_axes.html` checks mixed explicit/auto insets.
Compare `.box,.box > .child`: an axis with an explicit inset retains its
containing-block position and resolved auto margins; an independently auto axis
uses flex content-edge alignment and zero auto margins. The second section
checks safe cross-axis overflow in horizontal/vertical/RTL flow. Parent
`align-items` safety does not alter abspos static positioning; explicit
`align-self` safety applies within the positioned containing block. Oversized blue boxes intentionally
overflow; inspect the start edges rather than assuming safe alignment clips.
The final two boxes change only the alignment safety on hover. Query their
child rectangles and capture a presented frame after native `hover` before
using legacy `compare` with its optional hover synchronization: that command
can explicitly request layout, which must not conceal a missed invalidation.
Enter/leave should move the oversized child between unsafe center and logical
start without changing the alignment enum or waiting for an unrelated layout.
Read the small containers' `computed` scroll extents too: positioned overflow
must be finalized after child placement, not grow by their document-space
offset during hover/reused layout. A 120px-wide container with a centered
160px child has 140px rightward content reach, independent of its page offset.

For viewport overflow propagation, use `wheel` as well as `scroll-request`.
The body's computed overflow may be `auto`, but when HTML/body propagation
applies, wheel input must change the viewport offset rather than the body's
internal offset. Nested scrollboxes still receive wheel input first. Compare
client rectangles and presented pixels before/after; an absolute image label
must move with its image even though its layout-space rectangle is unchanged.

`examples/html/containment_axes.html` checks physical-axis containment. Compare
`.box`: the horizontal inline-size control stays 60px tall, while the vertical
inline-size, vertical query-container and full-size-contained text cases use
the 23px intrinsic-height fallback. All have a definite 120px width. Descendant
overflow remains visible; containment sizing does not implicitly add a clip.
Inspect the outlines and content rectangles, not the overflowing child height.
The regression also checks cold/reused layout and ordinary definite/min/max
height constraints through block, flex, grid and inline sizing.

`examples/html/outline_styles.html` compares all eight outline line styles,
square/rounded contours and large negative offsets. Outline replay uses the
shared border painter with an outer-ink rectangle; width/offset must not be
added again during replay or bounded damage. The negative examples retain a
16px by 16px outer shape in the centre of each 100px by 40px box. Positive
offset outlines leave a 4px gap. Use presented/Chrome screenshots to inspect
dash/dot gaps, double stripes and relief bands, in addition to comparing the
box geometry/style values. Rounded side joins split the shared quarter-curves
according to adjacent border widths; check that one side does not overwrite
the whole corner. Exact dash phase and relief shades can still differ from
Chrome. The native-control outline focus/blur pixel oracle
also covers large negative offsets whose minimum outline height extends
outside a small control, so the old ink must be included in local damage.

`examples/html/hover_fragment_cache.html` mixes anonymous inline fragments
with block siblings. Hover `#paint` repeatedly: only its background/outline
changes, while prefix, footer and following boxes stay in place. Hover `#inline`
to check adjacent-sibling selector matching through its anonymous block.
Hover `#size` to verify that an actual width change still updates geometry.
The repeated enter/leave regression `paint_only_hover_reuses_geometry_but_size_hover_reflows`
asserts zero box-layout calls for paint-only changes; size changes still take
the geometry path. Text color changes can retain measured fragments when the
live source styles supply their paint. An active decoration whose cached color
changes still requires its runs to refresh; a dormant decoration color on
text-decoration:none does not. The selector-context regression compares
child/nth-child/adjacent-sibling results with a full cascade.
The custom heading at #heading exercises inherited text color through an
inline custom element and anonymous block fragments. Its hover must recolor
the headline without moving the footer/tail or replacing measured runs.
For opt-in cache diagnostics, launch the browser with
WEBCORE_PROFILE_HOVER_REUSE=1 (also usable with focused cargo tests).
The hover-reuse messages report admission and the first rejected node/style
or structure; fragment-reuse messages explain anonymous-fragment rejection.
When color-only reuse is allowed, the style diagnostic omits the permitted
text-color/ownership change so a later rejection is visible. This diagnostic
normalization never changes live styles or the cache-admission decision.
The `hit` command and `document.elementFromPoint` now resolve pointer identity
from the same cached inline fragment border boxes used by layout/paint, rather
than choosing the nearest caret offset. On this fixture, page points (65,123)
and (106.5,123) hit `#inline`, while (150,123) hits `#sibling`. Hovering `#inline`
paints its yellow background and the adjacent sibling's blue background.
Text-selection/caret hit testing keeps its separate owner-relative offsets.
The inline target regression repeats width-changing hover/leave before sampling
the fragment centre and both edges; wrapped LTR/RTL tests also reject the blank
area beside a short final line. Pointer-events exclusions, inert ancestry and
one-click leaf/ancestor bubbling have dedicated tests.

`examples/html/control_outline_repaint.html` checks focus/blur outline repaint.
Compare `#edit` before and after `click #edit`, then `click #blur`: its border
box stays fixed while the blue 2px/3px-offset outline changes to a red dashed
5px/8px-offset outline and back. Presented screenshots must not retain the
old ink outside the border box. The DPR 1/2 pixel regression
`native_control_outline_changes_reuse_geometry_and_clear_old_ink` compares
four focus/blur changes with full repaint and asserts zero geometry calls.

`examples/html/containment_grammar.html` checks intrinsic-size placeholders,
invalid-declaration preservation, grouped math, escaped tokens and feature queries.
Compare `.sample`, then inspect `contain-intrinsic-size` explicitly: both engines
should retain 80px by 60px boxes for negative-relative and unitless declarations.
The incomplete-auto case exposes a current discrepancy: the checked-in spec
requires `auto` before its axis, but the tested Chrome accepts trailing
`80px auto` as 80px on both axes; webcore preserves the earlier 80px/60px pair.
The variable and escaped cases retain their
`auto` flags. This fixture does not verify offscreen `content-visibility:auto`
skipping or remembered-size scheduling.

To check anonymous-line reconstruction, set `#incomplete` to `display:none`
in both engines and compare `.sample,.longhand,.context`. The remaining
inline placeholders must stay on one row; a boxless DOM child must not split
the anonymous inline context. Restore its display and repeat to check reuse.
The original trailing-auto grammar discrepancy above remains separate.

Its `.context` section checks layout/paint containment, visible
`content-visibility:auto`, and inline-size query containers. Each context
retains its child's 40px top and 30px bottom margins inside its own box;
compare both `.context` and `.context > div` geometry. This tests independent
formatting contexts, not offscreen scheduling or all containment effects.

The `.limit` section checks skipped-content min/max constraints, conflicting
minimum/maximum values, border-box deductions and percentage limits against a
definite `#percentage-parent`. Inspect content and border rectangles separately.
To isolate these cases in the visible GUI viewport, hide `.sample,.longhand,
.context` in both engines before comparing `.limit,#percentage-parent`.
This does not verify preferred-ratio transfer or offscreen auto scheduling.

The `.eligibility` section checks whether hidden contents are actually eligible
to be skipped: ordinary inline boxes, tables, internal table boxes and
`display:contents` are excluded by the local CSS Contain specification. CSSOM
still preserves the authored `hidden`. Chrome currently gives the table with
hidden internals a 16px height, versus 34px when their visibility is restored;
the descendant link retains a rectangle. Webcore follows the local eligibility
rule and keeps its contents contributing to height. Record this discrepancy
rather than treating the fixture as full Chrome parity.

The final `.intrinsic-case` and `.intrinsic-table` cases compare control boxes
against explicit `contain:size` and `contain:inline-size` on ordinary spans and
tables. Those declarations must not replace their intrinsic content widths with
the 5px placeholder. Hide preceding sections in both engines to inspect them in
the first viewport, then compare `[id^=intrinsic-]` and read `contain` on the
spans/tables themselves. The current comparison exposes implied `tbody` DOM
differences even when the matched boxes agree in values and geometry.

The `.longhand` section exercises all four intrinsic-size longhands, physical
versus logical source order, writing-mode changes after size declarations,
shorthand reset of `auto`, and rejection of invalid late physical writes.
Inspect `contain-intrinsic-width`, `contain-intrinsic-height`,
`contain-intrinsic-inline-size`, `contain-intrinsic-block-size` and the shorthand
in both engines. The first `.sample` section retains the trailing-auto
discrepancy above; compare `.longhand` separately to isolate longhand behavior.

`examples/html/accent_color.html` exercises native checkbox/radio/range/progress
accents, contrasting check glyphs, inherited `currentColor` and `appearance:none`.
Inspect `accent-color`, `color` and `appearance` on `input,progress` in both engines.
Inherited `currentColor` must resolve using each control's own color, not freeze
the parent's color. Native UA fonts, margins and control geometry can differ;
computed-value agreement is not a claim of pixel parity.

`examples/html/containment_positioning.html` compares explicit layout/paint
containment and visible `content-visibility:auto`. Compare `.case,.overflow-case`
including their descendants. Each blue absolute child belongs at its parent's
padding origin plus `(10,15)`; each red fixed child, nested through a relative
wrapper, belongs 10px from the padding right edge and 15px from the bottom.
All three red boxes must move with their containing inline box, not share a
preliminary location. The lower blue strips extend 5px beyond their 80px parent
and are clipped there by `overflow-clip-margin`, including the auto case.
Read both computed `contain` and `content-visibility`: implied containment is a
used-value effect and must not overwrite authored CSSOM values. A normal
viewport-fixed element must remain stationary when its ancestors move.
The `.baseline-row` cases compare layout/auto baseline suppression with an
empty inline-block and paint-only containment with an ordinary text baseline.
Compare `.baseline-box` geometry: the three boxes in the first row must have
equal top coordinates, including their bottom margins; the paint/control pair
must retain their text baselines. Compare `.edge-row` and descendants too:
the mixed top/bottom line is 80px tall, the short bottom-aligned box sits within
the 20px strut, and text beside an 80px top-aligned box does not add baseline
descent below it. Inspect screenshots as well as element boxes: text in
`#edge-text` belongs near the line's top, while `#edge-text-bottom` belongs
near its bottom. Element geometry alone cannot detect a wrong text paint
line-height. These cases do not verify flex/grid baseline synthesis,
offscreen auto scheduling or full
fragmentation/containment conformance. Viewport-height differences are reported
by the comparison tool; this fixture has no viewport-height-dependent sizing.

`examples/html/transformed_snap.html` checks transformed snap areas. Each
100px-high scrollport has a target translated 30px by its own transform, an
ancestor transform, or both. After a 105px downward wheel request, all three
must snap to `scrollTop: 105`: the transformed top at 130px, minus 15px
scroll-margin and 10px scroll-padding. Inspect the target rectangle and
scrollTop in both engines; the container's own transform is not part of its
local snap coordinate space. Nested scroll containers own their descendant
targets rather than exporting them to the outer container.
The final `#reference` box tests HTML `transform-box:fill-box`: it uses the
100px content width for `translate:100%`, not the 130px border width. Client
rectangle comparison must also subtract each ancestor scroll and compose
ancestor transforms; do not compare a stored document-space layout rectangle
directly with Chrome's viewport-space `getBoundingClientRect()` result.

`examples/html/overflow_clip_edges.html` exercises clip margins on hidden,
auto, scroll and non-scrollable clip boxes, plus rounded corners. Compare `.box`
and descendants for authored/computed style and geometry, and inspect presented
screenshots for the actual clip. The current local CSS Overflow 3 specification
allows negative offsets and lets scroll containers shrink their clipping edge,
but clamps that edge within padding; border-box ignores its offset on scroll
containers. Chrome versions may still implement the older clip-only behavior
and reject negative offsets. Record those differences explicitly rather than
treating computed geometry alone as proof of clipping parity. Test both 1x and
2x raster replay; scrolling the auto/scroll cases must keep the clip stationary.

`examples/html/underline_positions.html` compares explicit zero, negative,
percentage and calculated offsets, font-based origins and paired position
keywords. Use `--selector p --sync-viewport` for element geometry, then compare
presented screenshots: the comparison snapshot does not compare underline
pixels. Current automatic/font-based/under origins still have pixel differences
from Chrome even when all nine element rectangles match.

`examples/html/underline_inheritance.html` changes font size between parent and
child for `em`, `rem`, percentages and mixed/nonlinear offsets. Read `.child`
with `{"cmd":"css","selector":".child","props":"text-underline-offset,font-size"}`
and compare Chrome's `getComputedStyle` with `chrome-eval`; generic rectangle
comparison does not include the offset property. Hover `#em-parent` to change its
computed inherited length from 4px to 6px while its child remains 40px. Current
inline glyph-box heights differ by two pixels, despite matching offset readback.

`examples/html/color_mix_alpha.html` pairs each supported mix with an explicit
RGBA reference and checks invalid header preservation. Compare `.swatch` colors
and presented screenshots: matching RGB/alpha does not prove polar interpolation
or eliminate the fixture's small cumulative inline-row position differences.

`examples/html/svg_fallback_viewport.html` checks embedded SVGs with no root
viewBox. Compare `#fallback,#sized,#width,#height` to check the default 300x150
viewport and independently specified dimensions. Their root sizes match Chrome;
button and baseline offsets remain separate gaps. A referenced symbol's viewBox
does not supply the root SVG's intrinsic ratio. On the Google Project Suncatcher
article, inspect `.audio-player-tts__settings--current-voice-icon` and
`.audio-player-tts__settings--current-speed-icon` to distinguish zero-sized
consumer viewports from missing external sprite resources. Chrome comparison is
launched with scripts disabled; check its actual stylesheet inventory before
attributing JavaScript-dependent component styling to the CSS parser.

`examples/html/multilingual_link_spacing.html` preserves the styled NBSP/dot
separators used in Wikimedia's language lists, with Latin, Arabic, Myanmar and
Hebrew links plus RTL list markers. Compare `#languages,bdi,li,a` and capture
the rendered text as well as geometry: correctly sized link boxes alone do not
prove that whitespace advances or selection highlights paint at those boxes.

`examples/html/system_colors.html` exercises light/dark canvas and field colors,
system-color gradient stops and shadows, `light-dark()` and a nested light
context. Compare `section` descendants and screenshots. The snapshot compares
text/background colors but not every border/shadow color; UA fallback palettes
are not platform or forced-colors parity.

The final row animates an inherited accent on all four native controls. Launch
with `--profile`, reset using `{"cmd":"profile","reset":true}`, then inspect
`animations` and the profile after several seconds. Color samples should change
continuously through the browser-owned loop. Steady-state samples should record
paint-only CSS animation work, not fresh cascade/layout phases. Screenshot the
presented surface at two different times to check the actual control paint;
computed readback alone does not verify damage or repainting. Pause the animation
in both engines before comparing exact values, since independent clocks differ.

Run one GUI pair on the page, then compare their current live state:

`examples/html/shape_margin_math.html` (also in Demo) pairs block and inline
floats with mixed viewport/percentage shape margins. Use `--cached --chrome`
and compare `section` with `--sync-viewport`; the `.probe` spans expose actual
inline fragment bounds rather than only the unchanged paragraph rectangles.
At 1000px width the margin is 80px, so first-line text begins 100px inside each
section. Compare presented native and Chrome screenshots too: the initial
geometry comparison matched all 14 elements but did not detect the inline
float background painting over the first two letters of adjacent text.
The verified follow-up matches all 14 elements at both 1000x816 and 700x816;
inspected captures leave those letters visible. The paint phase preserves
ancestor clips and paints positioned children once in their deferred phase.
The targeted tests also check that flex/grid items are not moved into the
float phase and that nested floats keep their own text selection owner.

For the draft `slider-orientation` property, open
`examples/html/slider_orientation.html` (also in Demo) in a cached GUI/Chrome
pair. Read `slider-orientation` on `#targets input,#targets progress,#targets meter`
with `css`; all 12 targets retain their explicit keyword. Compare `#references`
with `--sync-viewport` and inspect both presented images. Chrome currently
reports `CSS.supports('slider-orientation','top-to-bottom')` as false, so its
explicit-target section is not a reference for this draft. The writing-mode
references independently check the same four axis/end combinations. The bulk
reference comparison matches all 17 elements' geometry but still reports UA
font/color and box-sizing differences. Raster tests also cover 1x/2x gauge
fills staying within rounded tracks; the rebuilt GUI confirms no fill escapes
the track. `streamed_slider_orientation_refreshes_retained_commands_before_html_eof`
checks that appended rules update the final styles and retained form commands
before document EOF, including the discrete midpoint switch. This is not
complete native-theme parity.
`hover_native_control_snapshot_admission_matches_cold_pixels_without_root_record`
also exercises orientation changes on range hover and hover exit at 1x/2x.
It checks cold-render pixel parity, zero geometry-layout calls and unchanged
root recording counts; this does not measure GUI input latency or frame rate.

For native range direction, open `examples/html/range_direction.html` (also
listed in Demo) in a cached GUI/Chrome pair. Compare `input` with
`--sync-viewport`, then inspect presented screenshots: geometry alone cannot
tell whether a native thumb and filled track reverse correctly. At value 25,
LTR places the thumb toward the left/top, while RTL places it toward the
right/bottom. Click each end with `click` and read the live value through
`control-state`; compare Chrome's input `.value` after the same pointer action. The
widget pointer/raster regressions additionally cover 1x/2x rendering and the
document regression covers all five writing modes. The cached GUI check at
1000x616 confirms the four orientations in presented screenshots and the
native start-endpoint values 0/100/0/100. The bulk compare still reports UA
font/color defaults and 2px range margins differing from Chrome; do not treat
the direction fix as complete control-style parity. This fixture does not
verify authored slider pseudo styling, tick marks or keyboard behavior.
For keyboard interaction, focus a range by clicking it, then use `key` with
Home/End and arrows; read `control-state` after each action. Independently focus
Chrome's corresponding input through `chrome-eval` and use `chrome-key` (not a
synthetic JavaScript KeyboardEvent, which cannot invoke native defaults).
Horizontal RTL Home/Left and vertical RTL Home/Up both produce value 1 in the
rebuilt native GUI; End moves the horizontal RTL thumb left. The dedicated
`range_keyboard` tests cover bounds, shared step sanitization and cancellation.

For Haaretz's custom podcast, use the exact cached URL `https://www.haaretz.com/`
and compare `article:has(audio)` with `--sync-viewport`. Read button/input
`text-align,font-weight,display` with `css` and `chrome-eval` separately to
distinguish UA defaults from shared ancestor offsets. At 1200x816, the verified
UA text-alignment fix removes all 14 alignment differences across the 35
matched elements. The follow-up UA control weight reset removes all 13
font-weight differences in the same 35-element comparison. Author-specified
bold text remains bold. That earlier comparison retained six independent
differences, including button display defaults and SVG bounds, plus the shared
vertical ancestor offset; the subsequent flow-layout correction is verified below.
SVG `use` diagnostic rectangles are not painted-icon
comparisons; inspect a presented screenshot as well.

The 2026-10-13 cached follow-up again matches all 35 podcast elements by
identity, not pixel parity. The latest 1200x816 comparison measures a shared
28px vertical offset inherited from the containing section.
Presented screenshots also reveal the missing authored seek-slider thumb,
which ordinary element geometry comparison cannot detect. Inspect the range
input's `appearance` and its slider pseudo styling separately; do not restore
native appearance as a site-specific workaround. The UA button flow-layout
correction has a regression, and its post-change cached GUI comparison removes
the button display, align-items and justify-content differences. Five
independent differences remain in the 35-element player comparison. Comparing
`section:has(audio),section:has(audio) > div` additionally exposes ancestor
geometry and styling differences. Keep the slider and section-offset gaps open;
matching element geometry alone cannot establish painted-control parity.

```sh
./target/release/browser --cached --chrome --debug-port 9222 --chrome-port 9223 http://localhost/websites/telquel.html
python3 examples/debugclient.py compare 9222 --out /tmp/page-differences.json
python3 examples/debugclient.py compare 9222 --selector '.article-important' --out /tmp/section-differences.json
python3 examples/debugclient.py compare 9222 --only missing --limit 10 --out /tmp/missing-elements.json
python3 examples/debugclient.py compare 9222 --only visibility
python3 examples/debugclient.py compare 9222 --sync-viewport --out /tmp/aligned-differences.json
python3 examples/debugclient.py compare 9222 --include-snapshots --out /tmp/raw-comparison.json
```

The client compares the **whole light DOM by default**, including offscreen
elements. A selector includes every matching element and its descendants.
`--include-snapshots` requires `--out` and saves the unfiltered engine snapshots
under `snapshots.webcore` and `snapshots.chrome`, including unchanged elements.
Use their computed boxes and ancestor paths to trace overflow and inherited
offsets; a differences-only report cannot reconstruct every ancestor's geometry.
The console remains limited to differences, and default reports retain no raw
snapshots. Captures still have the documented clipping/paint limitations.

`--tolerance 1` sets geometry tolerance in CSS pixels; `--limit 20` only limits
console output, never the complete JSON file. Repeat after hover or scroll-back
to compare those states. The command is read-only: it does not navigate, change
styles, synchronize scroll, or wait for a presumed final rendering state.
The explicit `--sync-viewport` option is the exception: it sets Chrome's emulated
CSS viewport to Webcore's width/height and reported device scale (desktop),
then synchronizes scroll and captures Chrome in the same CDP connection.
Emulation is session-scoped: closing its connection before capturing would
restore Chrome's original viewport and produce misleading responsive-layout
differences. The connection is closed after the snapshot. This does not reload
or modify the page DOM. The shared CDP transport matches response IDs, skips
unsolicited events, handles fragmented text and ping frames, and fails on EOF
instead of looping indefinitely. Tests live in `examples/test_cdp_transport.py`
and `examples/test_page_compare.py`. Chrome inspection uses the runtime CDP API;
Chromium source code is not used.

Reports include both property values, Webcore node IDs, full element paths,
matched/unmatched counts, property frequency counts, and environment warnings.
Position differences with the same displacement as a matched parent are annotated
`same_offset_as_parent` and excluded from the independent-difference count when
they are the element's only differences. They remain in the full report.
Matching reserves unique IDs first, then unique tag/direct-text/key-attribute
signatures, globally unique class/container signatures, paths relative to
unique-ID ancestors, paths below already matched parents, and DOM paths (not anonymous
layout wrappers). Content signatures tolerate inserted siblings; ambiguous
repeated content is not guessed. Class token order does not affect identity.
Unmatched means **no confident match**, not proof that the parser dropped a node.
Parser differences, different resources or DOM mutations can also cause it.
Ancestors are listed before descendants to
help locate upstream causes. `style-or-cascade` and `layout-or-resource` are
triage hints, not proven root causes. Follow up using `inspect-node`, `rules`,
`css`, and `chrome-eval` on the reported element.

The `triage` list groups unmatched descendants under their first unmatched
ancestor (with a descendant count), suppresses pure inherited offsets, and
prioritizes unmatched/visibility issues before style and layout differences.
Non-rendering metadata elements are lower priority in that list.
The complete `differences` list remains intact. `--only missing|visibility|styles|layout`
filters console output, not the saved file. Element descriptions include tag,
ID/classes, direct-text excerpts (160 Unicode characters), and selected attributes
(`href`, `src`, `alt`, `aria-label`, `role`, `name`, `type`). Reports can contain
page text and URLs; treat them like other page-debugging artifacts.

`visibility-mismatch` means matched elements differ in suppression by
`display:none`, zero opacity on an ancestor, or computed visibility; it is not
a hit-test, clipping or pixel-visibility verdict. Image decode differences carry
both resource URLs/dimensions so a failed reference image is distinguishable
from a Webcore decoder failure. Changes to text and selected attributes on
confidently matched nodes are reported separately from geometry.
Webcore currently exposes visibility as a boolean, losing the distinction between
`hidden` and `collapse`. Comparison checks visible/non-visible and emits a coverage
warning for Chrome `collapse` elements, rather than falsely claiming to verify
their collapse-specific layout behavior.

`examples/html/sticky_client_geometry.html` checks client geometry during scroll
without relayout. At a 300px page viewport, scroll the document to 150px: `#sticky`
and `#child` have client y=10px; at 390px, their containing-block limit moves them
to y=-20px. `#fixed` remains at y=7px. At document scroll 250px, scroll `#port` by
120px: `#nested` stays 8px below the port's padding edge and `#nested-child` adds
its authored 3px/4px translation. Use `compare --selector '#wrapper,#sticky,#child,#fixed,#port'`
to inspect the same viewport client rectangles in the paired engines. The rotated
box starts at y=45px after document scroll 150px; its child is at y=55px. Inspect
presented screenshots as well: a correct client query alone cannot detect a
paint transform still rotating around the old flow origin. Synchronize document
and element scroll offsets explicitly when Chrome is still starting up.

`examples/html/media_length_queries.html` is a no-script fixture for exact
media-length equality and invalid percentage calculations. At a synchronized
1440px CSS viewport, `#exact` has a green border; at 1439.75px or 1440.25px it
must not. `#viewport` and `#recovery` remain pale green at all widths, while
`#invalid` and `#negated` remain white. Inspect `border-color,background-color`
through `css` and Chrome computed readback after each resize. This tests
query evaluation independently of document content or grid sizing.

For CSS `content:url(...)` replacement, `content_image` is null when no
replacement is active. Otherwise it reports `source`, `source_resolved`,
`state` (pending/ready/failed), `natural_size`, `has_pixels`, `has_svg`,
`buffer_size` and `bytes`. The existing element fields describe the native
resource separately: an authored img/canvas/SVG resource can remain decoded
while a CSS replacement is loading or displayed. Do not interpret native
`element_loaded` as replacement readiness. Use
`examples/html/content_image_replacement.html` for ordinary-element suppression,
hover restoration/source changes and failure states. Its gradient replacement
case remains an implementation gap, not a passing reference.

For image format failures, use `image-states` to inspect the exact resource URL,
dimensions, decoded state and load error. A `.jpg` URL can negotiate AVIF via
the image Accept header; filename extensions are not decoder selection keys.
Cached and streamed decode failures retain the shared decoder's detailed error,
including unsupported AV1 tools, instead of replacing it with a generic
"unsupported cached image bytes" message. Check `load_errors`, `in_flight` and
`pending_channel` together to distinguish failed decoding from unfinished loads.
AVIF's metadata callback publishes oriented dimensions while loading, and its
first complete primary image publishes before unrelated trailing container
data. `avif_pixels_publish_before_trailing_metadata_and_preserve_cache_bytes`
checks early publication and intact cache bytes. Full codec coverage is tracked
in `wcdoc/avifplan.md`; a loaded image does not establish AVIF conformance.

`examples/html/client_box_fragments.html` distinguishes block border boxes from
wrapped inline fragments. Chrome `getClientRects()` returns one padded/bordered
box for `#block`, multiple fragments for `#inline`, empty lists for `#hidden`,
`#hidden-child` and `#contents`, and one zero-width rectangle for `#zero`.
`#contents-child` stays untransformed despite the boxless parent's translate.
Inspect `getBoundingClientRect()` as well: it bounds the inline border fragments,
ignores empty fragments when nonempty ones exist, and preserves the first empty
rectangle when all fragments are empty. Zero-area boxes are not absent boxes.

`examples/html/transform_applicability.html` checks CSS Transforms' generated-box
eligibility. `#inline` keeps its computed transform but stays at the same x as
`#plain`; `#atomic` translates by 100px. `#contents` neither translates its child
nor captures its fixed descendant. Compare `#plain,#inline,#atomic,#child,#fixed`
and inspect paint as well as client geometry; declaration presence alone does
not mean an element is transformable.

`examples/html/will_change_stacking.html` checks stacking-only hints and an
escaped opacity identifier, plus z-index and clip-path hints. The first six swatches should be blue; the no-hint
control is red because its high-z child escapes the ordinary parent. Compare
`#opacity,#isolation,#blend,#escaped,#zindex,#clip,#control`, inspect screenshots, and use
`hit` at each swatch to verify paint and hit-order agreement. A hint alone must
not apply opacity, blending, or a transform, and opacity must not capture fixed
descendants. Parsed hint flags are reused by paint/hit testing.

`examples/html/grid_item_contexts.html` checks grid/subgrid independent formatting
contexts against a flex control. Each two-paragraph item is 88px high, with 16px
between its content edge and the first/last paragraph. The float-only grid item
is 40px high. Compare `#grid-item,#subgrid-item,#flex-item,#float-item` and their
paragraphs, then inspect the corresponding screenshots. The associated cache
regression uses the existing per-thread layout profiler to prove a cache hit
for unchanged constraints and checks fresh geometry after forced-size/context
changes and restoration of auto sizing.

Compared values include border-box geometry, resolved margins/padding, display,
position, float, font size/weight/family, direction, writing mode, text alignment,
overflow, flex alignment, opacity, colors and image decode availability. Geometry
is omitted for Chrome elements without boxes. Native `compare-snapshot` entries
include `client_rect` in viewport coordinates, accounting for ancestor transforms
and nested scrolling; the comparison uses this against Chrome's client rectangle.
Raw document-space layout boxes remain available under `computed.box` for layout
debugging. Chrome snapshots likewise retain document-space `rect` and viewport
`client_rect` separately; document scrolling must not be added to a client
rectangle, including fixed and sticky elements. Legacy snapshots without
`client_rect` retain the old document-space comparison and transform skip.
Authored auto/percentage sizes are not compared directly against Chrome's used
pixel sizes. Viewport/scroll differences, loading state, font readiness, empty
selections and different URLs are explicitly reported. A snapshot is diagnostic,
not an atomic cross-process capture or a conformance verdict. With
`--sync-viewport`, the opt-in comparison uses instant scrolling and CDP
`Page.getLayoutMetrics` after resizing before reading its snapshot. This
avoids sampling a smooth-scroll intermediate state and works with page
scripting disabled: it does not wait for page timers, animation callbacks or
resource loads, and adds no work to normal browser frames.
Empty or non-finite Chrome numeric computed values (for example on `<source>`)
are retained as unavailable-value diagnostics rather than replaced with defaults
or allowed to abort the whole-page comparison.
Image decode availability includes native parsed SVG documents as well as
bitmap data; an SVG does not have to be rasterized before it is reported ready.
Both snapshot producers ignore zero opacity on `display:contents` ancestors:
those elements have no principal box to apply opacity to their descendants.
`hidden_by` still reports zero opacity on ordinary boxes, `display:none`
ancestry, and the element's non-visible computed visibility. This is snapshot
classification only, not a paint or clipping test. The Python comparison suite
executes the shared Chrome visibility helper with Node.js (without a browser)
and covers nested contents ancestors and real hiding ancestors.

Current limitations: no shadow-tree, pseudo-element, text-run/line-wrap, clipping,
or pixel comparison; property coverage is the explicit set above, not every CSS
property. Missing resources in Chrome can affect results. Resource/style changes
between the two snapshots can also produce transient differences. The existing
screenshot comparison remains separate.

Compositor-only animation overrides may not be reflected in Webcore's base
computed-style snapshot. For example, a paused opacity animation can paint at
0.75 while the comparison reports the underlying opacity of 1. Verify those
effects with the presented GUI screenshot and animation inspection; do not
interpret a base-style mismatch alone as an animation paint failure.

`compare-snapshot` is the GUI server's bulk Webcore snapshot endpoint:
`{"cmd":"compare-snapshot"}` or
`{"cmd":"compare-snapshot","selector":"main"}`. The Python client performs
matching and diffing outside the browser render loop; instrumentation has no
normal-frame cost when it is not requested.

| Command | Example |
|---------|---------|
| `chrome-screenshot` | `{"cmd":"chrome-screenshot","out":"/tmp/chrome.png"}` |
| `chrome-sync` | `{"cmd":"chrome-sync"}` — navigate Chrome to the active webcore URL for side-by-side inspection |
| `chrome-eval` | `{"cmd":"chrome-eval","expression":"getComputedStyle(document.querySelector('input')).color"}` — inspect Chrome's live page in GUI comparison mode |
| `chrome-type` | `{"cmd":"chrome-type","text":"hello"}` — send native text input to Chrome's focused control |
| `chrome-key` | `{"cmd":"chrome-key","key":"ArrowDown","shift":true}` — send key-down/key-up through CDP to Chrome's focused control. Accepts the same named/character keys, `phase` (`press`, `down`, `up`), and `ctrl`, `shift`, `alt`, `meta` modifiers as `key`. Held-key phases allow live `:active` comparisons before release. Use alongside `chrome-eval` to inspect selected options and scroll offsets after real keyboard handling. |

For large command payloads, `python3 examples/debugclient.py send PORT -` reads
one JSON command from standard input, avoiding shell argument-size limits.
This also allows loading an unchanged cached HTML response into the paired
Chrome document for an equivalent-content comparison when the live response
is an anti-bot challenge. Record this distinction; it is not live-site parity.
Computed-page comparison is a client command, not a `{"cmd":"compare"}`
server request. For example:
`python3 examples/debugclient.py compare 9584 --selector '.jl_fr19_inner' --sync-viewport --limit 4 --out /tmp/compare.json`.
It reports matched elements and computed-style/geometry differences, not pixel
parity. Use `screenshot` with `presented:true` and `chrome-screenshot` separately
to inspect actual paint, especially retained hover damage.

Both native and embedded `chrome-screenshot` handlers decode the CDP response's
`result.data` using structured JSON and strict base64 decoding. They return a
protocol error message when capture fails, rather than silently accepting a
missing or malformed image. Screenshots are requested on demand; this decoding
does not run during ordinary page rendering.

With a URL on the command line, GUI `--chrome` launches Chrome at that same
normalized URL automatically. `chrome-sync` is for resynchronizing it after
navigation, not a required startup step. Webcore navigation goes through
`BrowserView::navigate_history` (or `navigate` for an embedded view), which owns
the progressive loader; the example does not fetch the document itself.

### Back/Forward Consistency

Use `back` and `forward` to exercise the same history traversal as the toolbar.
On `http://localhost/websites/`, click a link, traverse back/forward repeatedly,
then return and choose a different link. Inspect the live DOM and capture
`screenshot` with `presented:true`: the URL alone is not proof of restoration.
Document-initiated navigation retires the departing entry before the browser
assigns the incoming document its own entry ID. Cached restoration requires
both that ID and its recorded URL; cache misses use the progressive loader.
Redirects replace the destination URL in the same entry, preserving the
previous page and avoiding intermediate redirect entries in either direction.
The history regressions cover repeated traversal, branching, redirect chains,
receiver cancellation, and cached-document identity. They do not establish
complete History API, popstate, or page-lifecycle compliance.

The 18 history-filtered regressions pass, including colored pixel checks on
repeated cached restores. The release GUI was exercised at the exact directory
URL through three 404 Media back/forward cycles, then a new Amazon branch and
three further cycles. Live DOM inspection and presented captures showed the
matching document; forward history from the old branch was discarded. One
Amazon traversal had not committed geometry at immediate inspection and later
completed normally. These runs do not prove every intermittent mismatch absent.

## Python REPL Shortcuts

To distinguish CSS family names from actual fallback faces, use the reusable
Chrome runtime diagnostic:
`python3 examples/debugclient.py fonts 9222 --selector '.autonym[lang=my] a'`.
It reports family, PostScript name, custom-font status and glyph count through
CDP `CSS.getPlatformFontsForNode`, keeping DOM/CSS node IDs in one session.
It does not access Chromium source or change the page. The optional existing
`WEBCORE_PROFILE_TEXT_GLYPHS` environment variable filters webcore's glyph trace
by a substring, logging selected faces, cluster advances and cached-versus-fresh
raster bounds/data equality. It is disabled by default, deduplicates 64 traces
per thread, and intentionally does extra rasterization when enabled.

`python3 examples/debugclient.py chrome-hover 9222 --selector '.menu a'`
moves Chrome's real pointer to the visible part of the first matching element
through CDP `Input.dispatchMouseEvent`. Pair it with Webcore's `hover` command,
then query computed styles or capture both windows. This does not force pseudo
classes or modify authored styles. Missing and fully offscreen elements fail
explicitly; scroll them into view before calling it.

```
python3 examples/debugclient.py 9222

dbg> ss                  screenshot
dbg> f h1                find elements
dbg> i .sidebar          inspect
dbg> deep .card          full inspection
dbg> computed h1         computed styles
dbg> rules h1            matched CSS rules
dbg> css h1 display,width  query specific props
dbg> bm .container       box model
dbg> path h1             CSS selector path
dbg> parent td           ancestor chain
dbg> dt                  DOM tree (JSON)
dbg> dt 42               subtree from node 42
dbg> tx h1               text content
dbg> a img src           get attribute
dbg> search hello        search by text
dbg> hit 640 200         hit test
dbg> a11y                accessibility tree
dbg> hl .card            highlight overlay
dbg> c #btn              click
dbg> c 100 200           click at coordinates
dbg> h .menu             hover
dbg> k Enter             send key
dbg> ty hello            type text
dbg> style h1 color red  set style
dbg> cls+ body dark      add class
dbg> cls- body dark      remove class
dbg> cls~ body dark      toggle class
dbg> force .item hover   force state
dbg> media video toggle  inspect/control media; seek with `media video seek 12.5`; set state with `media video volume 0.5`, `media video muted true`, `media video rate 1.25`
dbg> nav https://...     navigate
dbg> r 800               resize width
dbg> sc 200              scroll down
dbg> vp                  viewport info
dbg> net                 network info
dbg> perf                load timing
dbg> bench 3             benchmark
dbg> benchp              progressive benchmark
dbg> t                   text tree dump
dbg> q                   quit
dbg> {"cmd":"..."}       raw JSON command
```

## Typical Workflows

### Inspect element box fragments

Native and embedded inspectors accept:

```json
{"cmd":"client-rects","selector":"#caption-table,#caption"}
```

The response includes matching elements' stable `node_id`, `tag`, `id`, and
`rects` arrays of `{x,y,w,h}` viewport rectangles. It reads current layout
without forcing a relayout. Use `examples/html/client_box_fragments.html` to
inspect wrapped inline and captioned table boxes. In Chrome, inspect
`[...document.querySelector('#caption-table').getClientRects()]` with
`chrome-eval`. Current Chrome reports a single table wrapper rectangle, while
the CSSOM View draft requires table and caption boxes; a rectangle-count
difference here is not automatically a webcore regression. The fixture's table
grid border now paints separately from the caption, matching Chrome's grid and
caption geometry. General table sizing, implied table sections and grouped
effect ownership remain separate comparison targets.

### Debug a layout issue
```bash
cargo run --release -p browser -- --headless --debug-port 9222 file:///path/to/page.html
python3 examples/debugclient.py 9222
```
```
dbg> f .broken-element
dbg> bm .broken-element
dbg> path .broken-element
dbg> computed .broken-element
dbg> rules .broken-element
dbg> style .broken-element display flex
dbg> ss
```

### Compare with Chrome
```bash
cargo run --release -p browser -- --headless --chrome https://example.com
python3 examples/debugclient.py 9222
```
```
dbg> {"cmd":"compare","selector":"[id]"}     geometry diff, both engines
dbg> {"cmd":"compare","selector":".card"}    narrow it to one component
dbg> ss
dbg> {"cmd":"chrome-screenshot","out":"/tmp/chrome.png"}
```

`compare` is the first thing to reach for on a layout difference: it says
WHICH elements disagree and by how much, before any screenshot is opened.

### Performance profiling
```
dbg> perf
dbg> bench 5
dbg> benchp
```
# Root Boxes, Static Positions And Dense Gradient Tiles

`examples/html/will_change_filter_containing_blocks.html` checks filter and
backdrop-filter hints without applying either effect. Compare `.host,.absolute,
.fixed` before and after page scrolling. Inspect presented screenshots and
`hit` too: matching client rectangles can conceal captured fixed children
incorrectly painted in the viewport layer. Only truly viewport-fixed boxes
should retain that layer; captured fixed boxes scroll with their containing
block. Use CSSOM/style mutations to reset either hint to `auto` and verify
the child becomes viewport-fixed again.

`examples/html/root_canvas_geometry.html` separates the root CSS border box
from the viewport and distant positioned overflow. Inspect `html,body,#distant`:
the authored root height must not become the document scroll height, and its
50% width resolves once against the initial containing block.

`examples/html/absolute_static_flow.html` checks LTR/RTL full-width absolute
block controls after inline media. Their auto horizontal inset starts at the
hypothetical block position, not after the inline video's right edge. Hover
`#cursor` to change the absolute overlay between inline and block static flow.

`examples/html/repeated_gradient_grid.html` checks dense repeated CSS gradient
images under a radial overlay. Inspect `main::before` with `css` and use
`paint-dump`, then compare presented pixels with Chrome. Correct gradient
commands alone do not prove they survived raster tile-count limits.

